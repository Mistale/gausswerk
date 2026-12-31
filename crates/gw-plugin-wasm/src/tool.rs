//! Sandboxed tools: the host's side of the `tools` and `tool-control`
//! interfaces of `wit/gausswerk.wit`. While one is active, [`WasmTool`] sends the
//! plugin what the pointer does (`input`, only when something changed),
//! the keys it asked for (`key`), the surface points it asked for
//! (`picked`) and the drags of the gizmo it shows (`gizmo-moved`, see
//! `gizmo.rs`), and turns its answers into the same selection steps, picks
//! and commands a compiled-in tool would make. What it draws is data too
//! (`mark`s), kept and drawn every frame until its next answer.

use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Weak;

use gw_plugin_api::glam::Vec3;
use gw_plugin_api::gw_core::paint::PaintPreview;
use gw_plugin_api::gw_core::{Document, Named, SelectionMode};
use gw_plugin_api::{
    Answer, CommandAction, EditorContext, Orientation, RequestId, RunState, SelectionSettings,
    StrokeResult, Tool, ToolAbout, ToolContext, ToolKey, egui,
};
use gw_plugin_kit::plane::SurfaceFit;

use crate::answer::{Asking, Caller, Pending, Reply};
use crate::bindings::gausswerk::plugin::tool_control::ScreenShape;
use crate::bindings::gausswerk::plugin::viewport::InputKind;
use crate::engine::{HostResult, Resource, Store, format_err};
use crate::gizmo::{Moved, Request, Shown};
use crate::host::{self, State};
use crate::panel::kept_settings;
use crate::registry::{Command, ToolLook, ToolSpec};
use crate::viewport::{Camera, InputEvent, Mark, camera_of, draw_marks};
use crate::widget::{Hearing, Images, Typing};
use crate::{CallError, Instance, Owner, Widget, engine};

mod command;
mod control;
pub(crate) mod keys;
mod options;
mod stroke;

use self::command::MainAction;
use self::keys::Claimed;
pub(crate) use self::stroke::Hits;
use self::stroke::{indices, step};

/// A surface point a tool asked for (`pick-surface`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PickRequest {
    /// Viewport pixels.
    pub at: [f32; 2],
    pub tag: u32,
    /// Asked by a call that counted as a change (a press, a key, a
    /// command, not a move), so its answer counts as one too: what the tool
    /// does with a click shows in its options.
    pub change: bool,
}

/// A step of a selection stroke a tool asked for (`stroke`).
#[derive(Clone, Debug)]
pub(crate) struct StrokeRequest {
    pub shape: ScreenShape,
    pub mode: SelectionMode,
    pub begin: bool,
    pub finish: bool,
    pub rules: StrokeRules,
    /// For a click: how many splats before the one it takes.
    pub behind: u32,
}

/// What the step that begins a stroke decides for all of it.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct StrokeRules {
    /// Its hits go to the tool's `hits` rather than the selection.
    pub for_tool: bool,
    /// Its hits for the tool have faces of meshes too.
    pub with_faces: bool,
    /// It only reaches the surface seen, where nothing else limits it.
    pub on_surface: bool,
}

/// What a tool asked for with `tool-control` during one call.
#[derive(Default)]
pub(crate) struct Asked {
    pub pick: Option<PickRequest>,
    pub stroke: Option<StrokeRequest>,
    pub preview: Option<PaintPreview>,
    pub gizmo: Option<Request>,
    /// It asked for its marks again (`redraw`).
    pub redraw: bool,
}

/// What a tool's call gave: what only the tool can do while it's active
/// (its marks, the next step of its stroke, the pick, preview and gizmo it
/// asked for), and what it asked of the document (`reply`), which is done
/// even if it isn't active any more.
pub(crate) struct ToolReply {
    /// From `marks`: none keeps those drawn (`painter.keep`), or the
    /// call wasn't `marks`.
    pub marks: Option<Vec<Mark>>,
    pub asked: Asked,
    pub reply: Reply,
}

/// A tool's call's answer, checked, or why it can't be used.
pub(crate) type ToolAnswer = Result<ToolReply, String>;

/// A store's part in tools' requests, and what a tool's call is lent.
#[derive(Default)]
pub(crate) struct ToolState {
    /// The active tool's gizmo is being dragged: it can't be shown again
    /// or hidden until it's let go.
    pub gizmo_dragged: bool,
    /// A tool's call that may ask for picks, strokes and gizmos is
    /// running.
    open: bool,
    asked: Asked,
    /// Strokes asked for in this call, which tells the last one's handle.
    strokes: u32,
    /// The pick lent to `picked`: what was asked, and the point found.
    pub pick: Option<(PickRequest, Option<Vec3>)>,
    /// The camera when the pick lent to `picked` was answered.
    pub pick_camera: Option<Camera>,
    /// The hits lent to `hits`.
    pub hits: Option<Hits>,
    /// The drag lent to `gizmo-moved`.
    pub drag: Option<Moved>,
}

impl ToolState {
    /// Why the tool can't show or hide its gizmo now, if it can't.
    fn gizmo_refused(&self) -> Option<&'static str> {
        if !self.open {
            Some(NOT_NOW)
        } else if self.gizmo_dragged {
            Some("not while the gizmo is dragged: it follows the pointer until it's let go")
        } else {
            None
        }
    }

    /// The gizmo request of the running call.
    pub(crate) fn asked_gizmo(&mut self) -> engine::Result<Option<&mut Request>> {
        if !self.open {
            return Err(format_err!(
                "a `gizmo` is only valid during the call that showed it"
            ));
        }
        Ok(self.asked.gizmo.as_mut())
    }

    /// The stroke `handle` asked for, if it's still the call's last.
    fn stroke(
        &mut self,
        handle: &Resource<StrokeStep>,
    ) -> engine::Result<Option<&mut StrokeRequest>> {
        if !self.open {
            return Err(format_err!(
                "a `stroke-step` is only valid during the call that asked for it"
            ));
        }
        Ok(self
            .asked
            .stroke
            .as_mut()
            .filter(|_| handle.rep() == self.strokes))
    }

    /// The preview being set, during the call that asked for it.
    fn preview(&mut self) -> engine::Result<&mut PaintPreview> {
        if !self.open {
            return Err(format_err!(
                "a `hit-preview` is only valid during the call that asked for it"
            ));
        }
        self.asked
            .preview
            .as_mut()
            .ok_or_else(|| format_err!("the stroke's preview was asked for again since"))
    }
}

/// The host's side of a `stroke-step` handle: which of the call's
/// strokes it is.
#[expect(unreachable_pub, reason = "`bindgen!` re-exports it with `pub use`")]
pub struct StrokeStep;

/// The host's side of a `hit-preview` handle ([`Asked::preview`]).
#[expect(unreachable_pub, reason = "`bindgen!` re-exports it with `pub use`")]
pub struct HitPreview;

/// The host's side of a `surface-pick` handle ([`ToolState::pick`]).
#[expect(unreachable_pub, reason = "`bindgen!` re-exports it with `pub use`")]
pub struct LentPick;

/// The host's side of a `surface-fit` handle: the plane found.
#[expect(unreachable_pub, reason = "`bindgen!` re-exports it with `pub use`")]
pub struct SurfaceFitHandle(SurfaceFit);

/// The host's side of a `stroke-hits` handle ([`ToolState::hits`]).
#[expect(unreachable_pub, reason = "`bindgen!` re-exports it with `pub use`")]
pub struct LentHits;

const NOT_NOW: &str = concat!(
    "picks, strokes, gizmos and redraws can only be asked for during ",
    crate::tool_calls!()
);

/// Calls `f` (one of [`crate::tool_calls`]) with picks, strokes and
/// gizmos allowed. They're kept in the store for [`take`], unless the
/// call fails.
pub(crate) fn allowing<R>(
    store: &mut Store<State>,
    f: impl FnOnce(&mut Store<State>) -> HostResult<R>,
) -> HostResult<R> {
    let state = &mut store.data_mut().tool;
    state.open = true;
    state.asked = Asked::default();
    let result = f(store);
    let state = &mut store.data_mut().tool;
    state.open = false;
    if !matches!(result, Ok(Ok(_))) {
        state.asked = Asked::default();
    }
    result
}

/// What the last call asked for.
pub(crate) fn take(store: &mut Store<State>) -> Asked {
    std::mem::take(&mut store.data_mut().tool.asked)
}

/// One of a component's tools.
pub(crate) struct WasmTool {
    spec: ToolSpec,
    /// Its id, as what the instance keeps for it goes by.
    owner: Owner,
    /// Its number among the plugin's tools, which finds its look
    /// ([`Instance::with_tool_look`]).
    index: usize,
    /// Its key, if no one else has it.
    shortcut: Option<egui::Key>,
    /// Its key events this frame, taken from egui's input.
    claimed: Vec<Claimed>,
    /// Enter was pressed this frame while it takes "apply".
    apply_pressed: bool,
    instance: Rc<Instance>,
    /// Where the pointer was last sent, and with which keys; `None` while
    /// it's away (or `leave` was sent).
    last: Option<([f32; 2], egui::Modifiers)>,
    /// A press was sent, and its release not yet.
    pressed: bool,
    /// How hard a pen or finger presses, 0 to 1, if one does and it says.
    pressure: Option<f32>,
    /// A move (hover or drag) held back while an answer is to come, the
    /// latest one: moves don't queue up behind a busy plugin.
    held: Option<(InputKind, [f32; 2])>,
    /// "cancel" was sent for the drag Escape dropped (`cancel_drag`).
    drag_cancelled: bool,
    /// What the tool draws, from its last `marks`.
    marks: Vec<Mark>,
    /// The stroke under way's, from its first step.
    stroke_rules: StrokeRules,
    /// How the viewport saw the scene last frame: the camera of the marks
    /// a call that asks for a redraw gets with its answer.
    camera: Option<Camera>,
    /// The document's revision, the plugin's changes and the selection's
    /// color when its marks were last asked for: none since it was picked,
    /// or since it asked for a redraw.
    marks_asked: Option<(u64, u64, egui::Color32)>,
    /// Can be upgraded until the answer to its last stroke's hits is done
    /// ([`Instance::ask_hits`]).
    hits_until_done: Weak<()>,
    /// The answers to its calls still to be done, oldest first.
    answers: VecDeque<Pending<ToolAnswer>>,
    /// The options' widgets, or why they can't be shown.
    options: Result<Vec<Widget>, String>,
    /// `options`, asked for again after each of the plugin's
    /// [`Instance::changes`] and each change to the document.
    asking_options: Asking<(u64, u64), Result<Vec<Widget>, CallError>>,
    /// For a command with handles: its main action.
    action: MainAction,
    /// The pick the GPU is working on, and what the tool asked.
    pick: Option<(RequestId, PickRequest)>,
    /// What the GPU found for it, for the plugin to hear next frame.
    picked: Option<(PickRequest, Option<Vec3>)>,
    /// The pick asked for since, which waits for it: the app works on one
    /// at a time, and a newer request would replace one still waiting,
    /// which then never answers.
    next_pick: Option<PickRequest>,
    /// The gizmo it shows, if any.
    gizmo: Option<Shown>,
    /// The options' images on the GPU.
    images: Images,
    /// What of the user's doing to the options `set-option` is told, and when.
    hearing: Hearing,
    typing: Typing,
}

impl WasmTool {
    /// Tool number `index` of the plugin, as `spec` registered it, with
    /// `shortcut` if no one else has it.
    pub(crate) fn new(
        spec: ToolSpec,
        index: usize,
        shortcut: Option<egui::Key>,
        instance: Rc<Instance>,
    ) -> Self {
        Self {
            owner: Owner::Tool(spec.id.clone()),
            spec,
            index,
            shortcut,
            claimed: Vec::new(),
            apply_pressed: false,
            instance,
            last: None,
            pressed: false,
            pressure: None,
            held: None,
            drag_cancelled: false,
            marks: Vec::new(),
            camera: None,
            stroke_rules: StrokeRules::default(),
            marks_asked: None,
            hits_until_done: Weak::new(),
            answers: VecDeque::new(),
            options: Ok(Vec::new()),
            asking_options: Asking::default(),
            action: MainAction::default(),
            pick: None,
            picked: None,
            next_pick: None,
            gizmo: None,
            images: Images::default(),
            hearing: Hearing::default(),
            typing: Typing::default(),
        }
    }

    /// It, as the calls it makes name it.
    fn caller(&self) -> Caller {
        Caller::of(&self.owner, &self.spec.name)
    }

    /// `f` of what the plugin's calls have set of it so far.
    fn look<R>(&self, f: impl FnOnce(&ToolLook) -> R) -> R {
        self.instance.with_tool_look(self.index, f)
    }

    /// The shared selection options as they hold for it: the user's
    /// choice for those it shows, the others' defaults.
    fn selection(&self, ctx: &ToolContext<'_>) -> SelectionSettings {
        let shown = self.look(|look| look.shared);
        let (chosen, default) = (ctx.selection(), SelectionSettings::default());
        SelectionSettings {
            mode: match shown.selection_mode {
                true => chosen.mode,
                false => default.mode,
            },
            whole_gaussian: match shown.whole_gaussian {
                true => chosen.whole_gaussian,
                false => default.whole_gaussian,
            },
            depth: match shown.depth_limit {
                true => chosen.depth,
                false => default.depth,
            },
        }
    }

    /// The axes its gizmo follows by the shared orientation, if it shows
    /// that.
    fn shared_orientation(&self, ctx: &ToolContext<'_>) -> Option<Orientation> {
        let shown = self.look(|look| look.shared.orientation);
        shown.then_some(ctx.transform().orientation)
    }

    /// Whether it's a command with handles (`tool.set-command`).
    fn is_command(&self) -> bool {
        self.look(|look| look.command)
    }

    /// Whether `command` is sent to it now: one it takes, or Cancel to a
    /// command with handles.
    fn hears(&self, command: Command) -> bool {
        self.takes(command).is_some() || (command == Command::Cancel && self.is_command())
    }

    /// The label it takes `command` with, if it takes it now.
    fn takes(&self, command: Command) -> Option<String> {
        self.look(|look| look.takes.get(&command).cloned())
    }

    /// Its gizmo is being dragged: the pointer is the gizmo's.
    fn gizmo_dragged(&self) -> bool {
        self.gizmo.as_ref().is_some_and(Shown::dragged)
    }

    /// What the pointer did since it was last sent, if anything worth
    /// sending, and where it is.
    fn pointer_event(&mut self, ctx: &ToolContext<'_>) -> Option<(InputKind, [f32; 2])> {
        let (latest, pressed, down, modifiers) = ctx.ui().input(|i| {
            let p = &i.pointer;
            (
                p.latest_pos(),
                p.primary_pressed(),
                p.primary_down(),
                i.modifiers,
            )
        });
        let hover = ctx.response().hover_pos();
        let moved = |at: [f32; 2]| self.last != Some((at, modifiers));
        let (kind, at) = if self.pressed {
            // Followed outside the viewport too, until it's let go, and let
            // go where it last was if it's gone.
            let at = latest.or(hover).map(|p| ctx.to_viewport_px(p));
            let at = at.or(self.last.map(|(at, _)| at))?;
            match (down, moved(at)) {
                (false, _) => (InputKind::Release, at),
                (true, true) => (InputKind::Drag, at),
                (true, false) => return None,
            }
        } else if let (true, Some(pos)) = (self.hears_pointer(ctx), hover) {
            let at = ctx.to_viewport_px(pos);
            match (pressed && !modifiers.alt, moved(at)) {
                (true, _) => (InputKind::Press, at),
                (false, true) => (InputKind::Hover, at),
                (false, false) => return None,
            }
        } else {
            let (at, _) = self.last.take()?;
            return Some((InputKind::Leave, at));
        };
        self.last = Some((at, modifiers));
        self.pressed = matches!(kind, InputKind::Press | InputKind::Drag);
        Some((kind, at))
    }

    /// Reads how hard the pointer presses from this frame's touches, which a
    /// pen's strokes are too: a mouse has none.
    fn read_pressure(&mut self, ctx: &ToolContext<'_>) {
        ctx.ui().input(|i| {
            let p = &i.pointer;
            // Another press may be a mouse's; the release still has the
            // last of its own.
            if p.primary_pressed() || !(p.primary_down() || p.primary_released()) {
                self.pressure = None;
            }
            for event in &i.events {
                if let egui::Event::Touch { phase, force, .. } = event
                    && matches!(phase, egui::TouchPhase::Start | egui::TouchPhase::Move)
                {
                    // Browsers say 0 for a screen that can't tell.
                    self.pressure = force.filter(|f| *f > 0.0).map(|f| f.min(1.0));
                }
            }
        });
    }

    /// Whether presses, moves and keys reach it.
    fn hears_pointer(&self, ctx: &ToolContext<'_>) -> bool {
        self.instance.previews.hears(&self.owner, ctx)
    }

    /// The input event `kind` at `position` with `modifiers` held.
    fn input_event(
        &self,
        ctx: &ToolContext<'_>,
        kind: InputKind,
        position: Option<[f32; 2]>,
        modifiers: egui::Modifiers,
    ) -> InputEvent {
        InputEvent {
            kind,
            position: position.map(|[x, y]| (x, y)),
            key: None,
            repeat: false,
            shift: modifiers.shift,
            alt: modifiers.alt,
            ctrl: modifiers.ctrl,
            command: modifiers.command,
            mode: self.selection(ctx).mode_with(modifiers),
            pressure: self.pressure,
            camera: camera(ctx),
        }
    }

    /// Asks the plugin what to do about `kind` at `at`, and does it.
    fn send(&mut self, ctx: &mut ToolContext<'_>, kind: InputKind, at: [f32; 2]) {
        let modifiers = self.last.map_or_else(Default::default, |(_, m)| m);
        let input = self.input_event(ctx, kind, Some(at), modifiers);
        let dragged = self.gizmo_dragged();
        let answer = (self.instance).ask_input(&self.spec.id, input, dragged);
        self.take_answers(ctx, answer);
    }

    /// Asks the plugin what to do about `key`, and does it.
    fn send_key(&mut self, ctx: &mut ToolContext<'_>, key: Claimed) {
        let position = ctx.response().hover_pos().map(|p| ctx.to_viewport_px(p));
        let kind = match key.pressed {
            true => InputKind::KeyDown,
            false => InputKind::KeyUp,
        };
        let input = InputEvent {
            key: Some(key.name.into()),
            repeat: key.repeat,
            ..self.input_event(ctx, kind, position, key.modifiers)
        };
        let dragged = self.gizmo_dragged();
        let answer = (self.instance).ask_input(&self.spec.id, input, dragged);
        self.take_answers(ctx, answer);
    }

    /// Sends command `command` the tool takes, with the document as the
    /// frame leaves it; its answer is done with the others.
    fn send_command(&mut self, command: Command) {
        self.send_held_option();
        let dragged = self.gizmo_dragged();
        let answer = (self.instance).ask_command(&self.spec, command, self.camera.clone(), dragged);
        self.answers.push_back(answer);
    }

    /// Tells the plugin what the GPU found at the pixel it asked about,
    /// and does what it answers.
    fn send_pick(&mut self, ctx: &mut ToolContext<'_>, request: PickRequest, point: Option<Vec3>) {
        let dragged = self.gizmo_dragged();
        let answer =
            (self.instance).ask_picked(&self.spec.id, (request, point), Some(camera(ctx)), dragged);
        self.take_answers(ctx, answer);
    }

    /// Feeds the pointer to the gizmo, if one is shown, and tells the
    /// plugin where a drag took it.
    fn update_gizmo(&mut self, ctx: &mut ToolContext<'_>) {
        let shared = self.shared_orientation(ctx);
        // `as_mut` lends the gizmo in the `Option` (an `Option<&mut
        // Shown>`) rather than moving it out.
        let hears = self.hears_pointer(ctx);
        let moved = (self.gizmo.as_mut()).and_then(|g| g.update(ctx, shared, hears));
        let Some(moved) = moved else {
            return;
        };
        let dragged = self.gizmo_dragged();
        let answer =
            (self.instance).ask_gizmo_moved(&self.spec.id, moved, Some(camera(ctx)), dragged);
        self.take_answers(ctx, answer);
    }

    /// Queues `asked` (an answer to come) after those before it, and does
    /// those that have come, in order.
    fn take_answers(&mut self, ctx: &mut ToolContext<'_>, asked: Pending<ToolAnswer>) {
        self.answers.push_back(asked);
        self.do_answers(ctx);
    }

    /// Does the answers that have come, oldest first, up to the first
    /// still to come, or one that needs edits while the tool previews a
    /// filter: that ends the preview, and waits until the app has let go of
    /// the selection.
    fn do_answers(&mut self, ctx: &mut ToolContext<'_>) {
        while let Some(answer) = self.answers.front().and_then(Pending::try_take) {
            self.answers.pop_front();
            let previews = &self.instance.previews;
            let held = !ctx.can_edit() && previews.hears(&self.owner, ctx);
            let needs_edits = |a: &ToolReply| a.asked.stroke.is_some() || a.reply.needs_edits();
            if held && answer.as_ref().is_ok_and(needs_edits) {
                previews.end(&self.owner);
                self.answers.push_front(Pending::ready(answer));
                ctx.ui().ctx().request_repaint();
                return;
            }
            self.respond(ctx, answer);
        }
    }

    /// Asks the plugin for its marks once it's picked, again once the
    /// document, the plugin or the selection's color changed (what it shows
    /// may change with an `answered` or an undo, which aren't its calls),
    /// and when it asks (`redraw`). The answer queues with those to its calls.
    fn ask_marks(&mut self, ctx: &ToolContext<'_>) {
        let key = (
            host::revision(ctx.document()),
            self.instance.changes.get(),
            ctx.selection_color(),
        );
        if self.marks_asked == Some(key) {
            return;
        }
        self.marks_asked = Some(key);
        let marks = (self.instance).ask_marks(&self.spec.id, camera(ctx), ctx.document());
        self.answers.push_back(marks);
    }

    /// Hands a pick the GPU has answered to the plugin, then starts the
    /// one waiting, if any.
    fn poll_picks(&mut self, ctx: &mut ToolContext<'_>) {
        if let Some((request, point)) = self.picked.take() {
            self.send_pick(ctx, request, point);
        }
        if self.pick.is_none()
            && let Some(request) = self.next_pick.take()
        {
            let id = RequestId::new();
            ctx.ask(id, gw_plugin_api::Request::Pick { at: request.at });
            self.pick = Some((id, request));
        }
        if self.pick.is_some() {
            // Its answer is read at a later frame, which mustn't wait for
            // the pointer to move.
            ctx.ui().ctx().request_repaint();
        }
    }

    /// Does what the plugin answered to one of its calls: its edits,
    /// actions, job and stroke, and keeps its marks. An answer that failed
    /// the checks was dropped whole.
    fn respond(&mut self, ctx: &mut ToolContext<'_>, answer: ToolAnswer) {
        let ToolReply {
            marks,
            asked,
            mut reply,
        } = match answer {
            Ok(answer) => answer,
            Err(e) => {
                self.marks.clear();
                ctx.say(format!("{}: {e}", self.spec.name));
                return;
            }
        };
        if let Some(request) = asked.pick {
            // Replaces one still waiting: the tool wants the newer.
            self.next_pick = Some(request);
        }
        match asked.gizmo {
            Some(Request::Show(spec)) => match &mut self.gizmo {
                Some(shown) => shown.show(spec),
                None => self.gizmo = Some(Shown::new(spec)),
            },
            Some(Request::Hide) => self.gizmo = None,
            None => {}
        }
        if asked.redraw {
            self.marks_asked = None;
        }
        if let Some(marks) = marks {
            self.marks = marks;
        }
        if !reply.is_for(ctx.document()) {
            // Made on a document since closed: its edits and stroke would
            // land in another scene.
            return;
        }
        // Its GPU work is asked for by the frame hook, which hears the
        // answers whether or not the tool is still active.
        let from = self.caller();
        self.instance.keep_asks(&from, &mut reply);
        self.instance.hear_preview(&from, &mut reply);
        (self.instance).keep_tints(Some(&from), ctx.document(), &mut reply.actions);
        self.instance.finish(&from, reply, ctx);
        if let Some(mut stroke) = asked.stroke {
            match stroke.begin {
                true => self.stroke_rules = stroke.rules,
                false => stroke.rules = self.stroke_rules,
            }
            let settings = self.selection(ctx);
            ctx.select(step(stroke, &settings, asked.preview));
        }
    }

    /// Draws the marks of its last `marks`.
    fn draw_marks(&self, ctx: &ToolContext<'_>) {
        let at = (&ctx.view(), ctx.response().rect);
        draw_marks(&self.marks, ctx.painter(), ctx.scene(), at);
    }
}

impl Tool for WasmTool {
    fn about(&self) -> ToolAbout<'_> {
        ToolAbout {
            shortcut: self.shortcut,
            icon: self.spec.icon,
            role: self.spec.role,
            order: self.spec.order,
            description: &self.spec.description,
            help: &self.spec.help,
            keywords: self.spec.keywords.kept(),
            shared_options: self.look(|look| look.shared),
            ..ToolAbout::new(&self.spec.id, &self.spec.name)
        }
    }

    fn instructions(&self) -> Option<String> {
        match self.instance.broken() {
            Some(why) => Some(format!("The plugin stopped ({why})")),
            None => self.look(|look| look.instructions.clone()),
        }
    }

    fn receive(&mut self, result: StrokeResult<'_>, doc: &Document) -> Option<Named> {
        let StrokeResult::Hits { hits, faces } = result else {
            return None;
        };
        let hits = Hits {
            splats: indices(hits, doc.states().len()),
            faces: crate::host::numbered(doc, faces),
        };
        // Its edit is made by the plugin's frame hook, later in the frame.
        self.hits_until_done = self.instance.ask_hits(&self.caller(), &self.spec.id, hits);
        None
    }

    fn works_on_hits(&self) -> bool {
        self.hits_until_done.strong_count() > 0
    }

    fn options_ui(&mut self, ui: &mut egui::Ui, ctx: &mut EditorContext<'_>) {
        if self.instance.broken().is_some() {
            return;
        }
        if let Some(label) = self.takes(Command::Apply)
            && (ui.button(label).clicked() || std::mem::take(&mut self.apply_pressed))
        {
            self.send_command(Command::Apply);
        }
        self.show_options(ui, ctx);
    }

    fn action(&self, _ctx: &EditorContext<'_>) -> Option<CommandAction> {
        let shown = || self.action.shown(&self.spec.name, &self.instance);
        self.is_command().then(shown)
    }

    fn run_action(&mut self, _ctx: &mut EditorContext<'_>) {
        self.send_held_option();
        self.instance.ask_run(&self.caller(), &self.spec.id);
    }

    fn run_state(&self) -> RunState {
        self.instance.run_state(&self.owner)
    }

    fn save_settings(&self) -> Option<String> {
        let saved = self.instance.saved_settings(&self.owner)?;
        kept_settings(saved, &self.spec.name)
    }

    /// The keys it asked for, all claimed, with what they do; and the
    /// commands it takes in place of the app, with their labels.
    fn keys(&self) -> Vec<ToolKey> {
        let mut keys: Vec<ToolKey> = self
            .spec
            .keys
            .iter()
            .map(|(key, _, does)| ToolKey::new(*key, does.as_str()).claimed())
            .collect();
        let takes = self.look(|look| look.takes.clone());
        for (command, label) in takes {
            keys.push(match command {
                Command::Undo => ToolKey::undo(label),
                Command::Redo => ToolKey::shortcut(
                    egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::Y),
                    label,
                ),
                Command::Cancel => ToolKey::new(egui::Key::Escape, label),
                Command::Apply => ToolKey::new(egui::Key::Enter, label).claimed(),
            });
        }
        keys
    }

    /// Takes the events of the keys it asked for (and Enter while it takes
    /// "apply") out of egui's input, before the app's shortcuts see them,
    /// but not those with Ctrl (or Cmd) held: the app's combos stay the
    /// app's.
    fn claim_keys(&mut self, ctx: &egui::Context) {
        // Last frame's are stale if `update` wasn't called.
        self.claimed.clear();
        self.apply_pressed = false;
        if self.instance.broken().is_some() {
            return;
        }
        let applies = self.takes(Command::Apply).is_some();
        if self.spec.keys.is_empty() && !applies {
            return;
        }
        ctx.input_mut(|i| {
            // `retain` keeps the events the closure returns true for. The
            // closure reads `self.spec` and pushes to `self.claimed`: two
            // fields, which a closure borrows one by one, so reading one
            // while changing the other is fine.
            i.events.retain(|event| {
                let egui::Event::Key {
                    key,
                    pressed,
                    repeat,
                    modifiers,
                    ..
                } = event
                else {
                    return true;
                };
                let ctrl = modifiers.ctrl || modifiers.command || modifiers.mac_cmd;
                if ctrl {
                    return true;
                }
                if applies && *key == egui::Key::Enter {
                    self.apply_pressed |= *pressed && !*repeat;
                    return false;
                }
                match self.spec.keys.iter().find(|(k, ..)| k == key) {
                    Some(&(_, name, _)) => {
                        self.claimed.push(Claimed {
                            name,
                            pressed: *pressed,
                            repeat: *repeat,
                            modifiers: *modifiers,
                        });
                        false
                    }
                    None => true,
                }
            });
        });
    }

    fn load_settings(&mut self, saved: &str) {
        // Counts as a change, so the options shown are asked for again. A
        // trap is logged, and switches the plugin off.
        self.instance.load_tool_settings(&self.spec.id, saved);
    }

    fn update(&mut self, ctx: &mut ToolContext<'_>) {
        self.camera = Some(camera(ctx));
        self.drag_cancelled = false;
        self.instance.previews.tool_active(&self.owner);
        if self.is_command() {
            let key = (host::revision(ctx.document()), self.instance.changes.get());
            let ask = || self.instance.ask_action(&self.spec.id);
            self.action.refresh(key, ask);
        }
        // Those that came since the last frame, before what's sent now.
        self.do_answers(ctx);
        if self.instance.previews.has(&self.owner) {
            let ui = ctx.ui().ctx().clone();
            self.instance.do_answers(&ui, ctx);
        }
        // Taken by `claim_keys` this frame; dropped while edits can't be
        // made, as the pointer is.
        let claimed = std::mem::take(&mut self.claimed);
        if self.instance.broken().is_some() {
            return;
        }
        if self.hears_pointer(ctx) {
            for key in claimed {
                self.send_key(ctx, key);
            }
        }
        self.read_pressure(ctx);
        // Before the pointer: a press on one of its handles is the
        // gizmo's, and the tool hears nothing of it until it's let go, as
        // the app's gizmo tools pick nothing then.
        self.update_gizmo(ctx);
        if !self.gizmo_dragged()
            && let Some((kind, at)) = self.pointer_event(ctx)
        {
            if matches!(kind, InputKind::Hover | InputKind::Drag) && !self.answers.is_empty() {
                // Sent once the plugin has answered, unless a newer move
                // replaces it, or a press, release or leave makes it moot.
                self.held = Some((kind, at));
            } else {
                self.held = None;
                self.send(ctx, kind, at);
            }
        } else if self.answers.is_empty()
            && let Some((kind, at)) = self.held.take()
        {
            self.send(ctx, kind, at);
        }
        self.ask_marks(ctx);
        // After the pointer, so a pick it asked for starts this frame.
        self.poll_picks(ctx);
        // After the answers above: an edit one asked for ends it.
        self.instance.previews.show(&self.owner, ctx);
        self.draw_marks(ctx);
        let shared = self.shared_orientation(ctx);
        if let Some(gizmo) = &mut self.gizmo {
            gizmo.draw(ctx, shared);
        }
    }

    fn answered(&mut self, id: RequestId, answer: Answer, _ctx: &mut EditorContext<'_>) {
        if let (Some((asked, request)), Some(point)) = (self.pick, answer.pick())
            && asked == id
        {
            self.pick = None;
            self.picked = Some((request, point));
        }
    }

    /// While it hears "cancel": sends it once, for the drag Escape dropped,
    /// and keeps drawing its marks; otherwise deactivates, as the app's
    /// tools do.
    fn cancel_drag(&mut self, ctx: &mut ToolContext<'_>) {
        if !self.hears(Command::Cancel) {
            self.deactivate();
            return;
        }
        if !self.drag_cancelled {
            self.drag_cancelled = true;
            // The press is over for the tool: no release follows it.
            self.pressed = false;
            self.last = None;
            self.held = None;
            self.send_command(Command::Cancel);
        }
        self.do_answers(ctx);
        self.instance.previews.show(&self.owner, ctx);
        self.draw_marks(ctx);
    }

    fn cancel(&mut self) -> bool {
        self.queue_command(Command::Cancel)
    }

    fn undo(&mut self) -> bool {
        self.queue_command(Command::Undo)
    }

    fn redo(&mut self) -> bool {
        self.queue_command(Command::Redo)
    }

    fn deactivate(&mut self) {
        self.claimed.clear();
        self.apply_pressed = false;
        self.last = None;
        self.pressed = false;
        self.held = None;
        self.drag_cancelled = false;
        self.marks.clear();
        self.marks_asked = None;
        self.action = MainAction::default();
        // A drag under way ends without `done`: the tool drops what's half
        // done when deactivated.
        self.gizmo = None;
        self.instance.previews.tool_left(&self.owner);
        // The app drops the answer to a pick still to come, as the tool is
        // no longer active.
        self.pick = None;
        self.picked = None;
        self.next_pick = None;
        self.send_held_option();
        // The plugin's answers still to come are made by its frame hook:
        // their edits only, as the rest is the active tool's.
        let from = self.caller();
        let answers = self.answers.drain(..);
        self.instance.leave_answers(&from, answers);
        self.instance.deactivate(&from, &self.spec.id);
    }
}

impl WasmTool {
    /// Sends `command` if the tool hears it now, with the document as the
    /// frame leaves it; says whether it does. Its answer is done in the
    /// tool's next `update`.
    fn queue_command(&mut self, command: Command) -> bool {
        if !self.hears(command) || self.instance.broken().is_some() {
            return false;
        }
        self.send_command(command);
        true
    }
}

/// How the viewport sees the scene, as the plugin is told it.
fn camera(ctx: &ToolContext<'_>) -> Camera {
    camera_of(
        ctx.view(),
        ctx.response().rect,
        ctx.ui().ctx().pixels_per_point(),
        ctx.selection_color(),
    )
}
