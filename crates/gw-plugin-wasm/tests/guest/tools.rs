//! Tools: strokes, boxes, keys, bad answers, picking the surface, gizmos,
//! nudges and settings.

use gw_plugin_api::gw_core::paint::{Paint, PaintMode};
use gw_plugin_api::gw_core::{DepthLimit, TintLook, TintPattern};
use gw_plugin_api::{RunState, StrokeResult, ToolAbout};

use super::*;

/// A plugin's tool, active in a viewport of its own under its options, as
/// the app would show it: the state of an egui_kittest harness.
pub(super) struct ToolApp {
    pub(super) registry: Registry,
    pub(super) doc: Document,
    /// What the tool asked for, every frame's.
    pub(super) actions: Vec<ToolAction>,
    /// What it drew in the scene last frame.
    scene: SceneGeometry,
    tool: &'static str,
    /// How the viewport sees the scene: identity matrices unless a test
    /// says otherwise.
    pub(super) view: ViewInfo,
    /// The shared selection options, as the user set them.
    selection: SelectionSettings,
    /// What's selected shows in this color.
    selection_color: egui::Color32,
    /// The viewport, in points.
    pub(super) viewport: egui::Rect,
    /// The keys pressed that the tool left for the app, every frame's.
    unclaimed: Vec<egui::Key>,
    /// A text field above the options, to take the keyboard.
    text: String,
    /// Deactivates the tool at the end of the next frame Enter is pressed
    /// in, after its call is sent, before its answer is taken.
    deactivate_after_enter: bool,
}

impl ToolApp {
    pub(super) fn new(registry: Registry, tool: &'static str) -> Self {
        Self {
            registry,
            doc: document(),
            actions: Vec::new(),
            scene: SceneGeometry::default(),
            tool,
            view: ViewInfo {
                view: Mat4::IDENTITY,
                proj: Mat4::IDENTITY,
            },
            selection: SelectionSettings::default(),
            selection_color: egui::Color32::from_rgb(200, 100, 250),
            viewport: egui::Rect::NOTHING,
            unclaimed: Vec::new(),
            text: String::new(),
            deactivate_after_enter: false,
        }
    }

    pub(super) fn tool(&mut self) -> &mut Box<dyn Tool> {
        let name = self.tool;
        self.registry
            .tools_mut()
            .iter_mut()
            .find(|t| t.about().name == name)
            .expect("the tool is registered")
    }

    fn draw(&mut self, ui: &mut egui::Ui) {
        let name = self.tool;
        let tool = self
            .registry
            .tools_mut()
            .iter_mut()
            .find(|t| t.about().name == name)
            .expect("the tool is registered");
        // As the app does before its shortcuts: the tool takes its keys
        // first, unless a widget has the keyboard. What's left is the app's.
        let ctx = ui.ctx().clone();
        // Before the tool claims it.
        let enter = ctx.input(|i| i.key_pressed(egui::Key::Enter));
        if !ctx.egui_wants_keyboard_input() {
            tool.claim_keys(&ctx);
        }
        ctx.input(|i| {
            let pressed = i.events.iter().filter_map(|e| match e {
                egui::Event::Key {
                    key, pressed: true, ..
                } => Some(*key),
                _ => None,
            });
            self.unclaimed.extend(pressed);
        });
        ui.text_edit_singleline(&mut self.text);
        with_context(&self.doc, &mut self.actions, |mut editor| {
            ui.horizontal_wrapped(|ui| tool.options_ui(ui, &mut editor));
        });
        let sense = egui::Sense::click_and_drag();
        let (rect, response) = ui.allocate_exact_size(ui.available_size(), sense);
        self.viewport = rect;
        let painter = ui.painter_at(rect);
        let scene = ScenePainter::new(1.0);
        let (view, color) = (self.view, self.selection_color);
        let before = self.actions.len();
        let looking = Looking {
            selection: self.selection,
            ..Looking::default()
        };
        let settings = &mut ViewSettings::default();
        with_view_context(&self.doc, looking, settings, &mut self.actions, |editor| {
            let mut editor = editor.with_selection_color(color);
            editor.set_asker(Some(Asker::Tool(0)));
            let mut ctx = ToolContext::new(ui, &response, &painter, &scene, view, editor);
            tool.update(&mut ctx);
        });
        // A command's preview keeps everyone else's edits from being made.
        let previews = self.actions[before..]
            .iter()
            .any(|a| matches!(a, ToolAction::Preview(_)));
        let command = with_context(&self.doc, &mut self.actions, |ctx| {
            tool.action(&ctx).is_some()
        });
        let busy = Busy {
            preview: (previews && command).then(|| name.to_owned()),
            ..Busy::default()
        };
        // As the app does at the end of the frame.
        let registry = &mut self.registry;
        with_busy_context(&self.doc, busy, &mut self.actions, |mut ctx| {
            frame_hooks(registry, ui.ctx(), &mut ctx)
        });
        self.scene = scene.take();
        if self.deactivate_after_enter && enter {
            self.deactivate_after_enter = false;
            self.tool().deactivate();
        }
    }

    /// A position in the viewport, from viewport pixels (a point each, in
    /// these tests).
    pub(super) fn at(&self, x: f32, y: f32) -> egui::Pos2 {
        self.viewport.min + egui::vec2(x, y)
    }

    /// The selection step asked for since the last call, if any.
    pub(super) fn step(&mut self) -> Option<SelectionStep> {
        let k = self
            .actions
            .iter()
            .position(|a| matches!(a, ToolAction::Select(_)))?;
        match self.actions.remove(k) {
            ToolAction::Select(step) => Some(step),
            _ => unreachable!(),
        }
    }

    /// The filters whose hits the plugin's frame hook asked for since the
    /// last call, and their ids, to answer as the GPU would
    /// ([`Self::answer_hook`]).
    fn hook_hits(&mut self) -> Vec<(RequestId, f32)> {
        let mut asked = Vec::new();
        self.actions.retain(|a| match a {
            ToolAction::Ask {
                asker: Asker::Hook(0),
                id,
                request: Request::Hits(filter),
            } => {
                asked.push((*id, filter.params[0][0]));
                false
            }
            _ => true,
        });
        asked
    }

    /// Hands the plugin's frame hook the answer to its request `id`, as
    /// the app does.
    pub(super) fn answer_hook(&mut self, id: RequestId, answer: Answer) {
        let hook = &mut self.registry.frame_hooks_mut()[0];
        with_context(&self.doc, &mut self.actions, |mut ctx| {
            ctx.set_asker(Some(Asker::Hook(0)));
            hook.answered(id, answer, &mut ctx);
        });
    }

    /// The surface points asked for since the last call, and their ids,
    /// to answer as the GPU would ([`Self::answer_pick`]).
    pub(super) fn picks(&mut self) -> Vec<([f32; 2], RequestId)> {
        let mut picks = Vec::new();
        self.actions.retain(|a| match a {
            ToolAction::Ask {
                id,
                request: Request::Pick { at },
                ..
            } => {
                picks.push((*at, *id));
                false
            }
            _ => true,
        });
        picks
    }

    /// Hands the tool the point the GPU found for its pick `id`, as the
    /// app does.
    pub(super) fn answer_pick(&mut self, id: RequestId, point: Option<Vec3>) {
        // The registry and the document borrowed apart.
        let name = self.tool;
        let mut tools = self.registry.tools_mut().iter_mut();
        let tool = tools.find(|t| t.about().name == name).expect("the tool");
        with_context(&self.doc, &mut self.actions, |mut ctx| {
            tool.answered(id, Answer::Pick(point), &mut ctx);
        });
    }

    /// The last status message asked for since the last call; drops the
    /// rest of what was asked for.
    pub(super) fn status(&mut self) -> Option<String> {
        self.actions
            .drain(..)
            .filter_map(|a| match a {
                ToolAction::Say(s) => Some(s),
                _ => None,
            })
            .next_back()
    }

    /// What the tool makes of a stroke that hit `splats`, as the app hands
    /// them over (bit `i % 32` of word `i / 32` for splat `i`): the edit
    /// its plugin's frame hook makes then, as the app's would later in the
    /// frame. What else the plugin asks for stays in `actions`.
    fn hits(&mut self, splats: &[usize]) -> Option<Named> {
        self.hits_with(splats, &FaceHits::default())
    }

    /// [`Self::hits`], for a stroke that hit `faces` too.
    pub(super) fn hits_with(&mut self, splats: &[usize], faces: &FaceHits) -> Option<Named> {
        let mut bits = vec![0u32; SPLATS.div_ceil(32)];
        for &i in splats {
            bits[i / 32] |= 1 << (i % 32);
        }
        // The registry and the document borrowed apart (`self.tool()`
        // would borrow all of `self`).
        let name = self.tool;
        let tools = self.registry.tools_mut().iter_mut();
        let tool = tools.into_iter().find(|t| t.about().name == name)?;
        let hits = StrokeResult::Hits { hits: &bits, faces };
        let edit = tool.receive(hits, &self.doc);
        assert!(edit.is_none(), "made by the frame hook");
        // The frame that sends the call, and the next, which does its
        // answer.
        let registry = &mut self.registry;
        for _ in 0..2 {
            with_context(&self.doc, &mut self.actions, |mut ctx| {
                frame_hooks_alone(registry, &mut ctx)
            });
        }
        let k = self
            .actions
            .iter()
            .position(|a| matches!(a, ToolAction::Edit(_)))?;
        match self.actions.remove(k) {
            ToolAction::Edit(named) => Some(named),
            _ => unreachable!(),
        }
    }
}

pub(super) fn tool_harness(app: ToolApp) -> Harness<'static, ToolApp> {
    Harness::new_ui_state(|ui, app: &mut ToolApp| app.draw(ui), app)
}

/// Steps a frame, then the next, which does the answers to what the first
/// asked of the plugin (they're there once a frame ends: see
/// [`ToolApp::draw`]). For tests that step frames one by one, as `run`
/// never settles while a pick is out.
pub(super) fn step_answered<S>(harness: &mut Harness<'_, S>) {
    harness.step();
    harness.step();
}

/// Presses and lets go of `key` with `modifiers`, in one frame, after
/// forgetting the keys left for the app so far.
fn press_key(harness: &mut Harness<'_, ToolApp>, modifiers: egui::Modifiers, key: egui::Key) {
    harness.state_mut().unclaimed.clear();
    for pressed in [true, false] {
        harness.event(egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        });
    }
    harness.run();
}

/// The circles drawn last frame in the selection's color: centers and
/// radii.
fn selection_circles(harness: &Harness<'_, ToolApp>) -> Vec<(egui::Pos2, f32)> {
    let color = harness.state().selection_color;
    let shapes = &harness.output().shapes;
    shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            egui::Shape::Circle(c) if c.stroke.color == color => Some((c.center, c.radius)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_tool_brushes_strokes_and_erases_the_splats_they_hit() {
    let Some(plugin) = load(limits()) else {
        return;
    };
    let mut registry = Registry::default();
    registry.register(plugin);
    let mut harness = tool_harness(ToolApp::new(registry, "Erase Brush"));
    harness.run();
    let tool = harness.state_mut().tool();
    assert_eq!(tool.about().icon, icons::ERASER);
    assert_eq!(
        tool.about().description,
        "Deletes the splats and faces painted over with a round brush."
    );
    assert!(tool.about().help.starts_with("Paint over splats"));
    assert_eq!(tool.about().shortcut, Some(egui::Key::X));
    // From `roles`: its group, paint, would make it Color.
    assert_eq!(tool.about().role, Role::CleanUp);
    let shared = SharedOptions {
        depth_limit: true,
        ..SharedOptions::NONE
    };
    assert_eq!(tool.about().shared_options, shared);

    let (a, b) = (
        harness.state().at(100.0, 100.0),
        harness.state().at(150.0, 100.0),
    );
    harness.hover_at(a);
    harness.run();
    // A circle of the brush's size (20 points) follows the pointer.
    assert_eq!(selection_circles(&harness), [(a, 20.0)]);
    assert!(harness.state_mut().step().is_none());
    // The user picks another color for the selection: drawn again in it.
    harness.state_mut().selection_color = egui::Color32::from_rgb(20, 220, 90);
    harness.run();
    assert_eq!(selection_circles(&harness), [(a, 20.0)]);

    // A capsule per move, its hits handed to the tool.
    let capsule = |step: SelectionStep| match step.shape {
        SelectionShape::Capsule { a, b, radius } => {
            assert!(matches!(step.purpose, StrokeUse::Tool { .. }));
            (a, b, radius, step.begin, step.finish)
        }
        shape => panic!("not a capsule: {shape:?}"),
    };
    harness.drag_at(a);
    harness.run();
    let step = harness.state_mut().step().expect("a stroke begins");
    // Its hits are shown red until it's let go (the app keeps the first
    // step's paint for the stroke).
    let StrokeUse::Tool {
        preview: Some(preview),
        ..
    } = step.purpose
    else {
        panic!("a preview, not {:?}", step.purpose);
    };
    assert!(preview.paint.recolor && !preview.paint.set_opacity);
    assert_eq!(preview.paint.color, Vec3::new(1.0, 0.15, 0.1));
    assert_eq!(capsule(step), ([100.0; 2], [100.0; 2], 20.0, true, false));
    harness.hover_at(b);
    harness.run();
    let step = harness.state_mut().step().expect("it goes on");
    assert_eq!(
        capsule(step),
        ([100.0; 2], [150.0, 100.0], 20.0, false, false)
    );
    assert_eq!(selection_circles(&harness), [(b, 20.0)]);
    harness.drop_at(b);
    harness.run();
    let step = harness.state_mut().step().expect("it ends");
    assert_eq!(
        capsule(step),
        ([150.0, 100.0], [150.0, 100.0], 20.0, false, true)
    );
    assert!(
        selection_circles(&harness).is_empty(),
        "gone with the pointer"
    );

    // The GPU found splats 5 and 6.
    let app = harness.state_mut();
    let named = app.hits(&[5, 6]).expect("an edit");
    // One edit keeps its label; several would be named after the tool.
    assert_eq!(named.name, "Erase");
    let mut history = make(named, &mut app.doc);
    assert!(app.doc.states()[5].is_deleted() && app.doc.states()[6].is_deleted());
    assert_eq!(app.doc.state_counts().deleted, 2);
    history.undo(&mut app.doc);
    harness.run();
    let status = harness.state_mut().status();
    assert_eq!(status.as_deref(), Some("2 splats erased"));

    // Its options.
    harness.get_by_label("Hide instead").click();
    harness.run();
    let app = harness.state_mut();
    make(app.hits(&[7]).expect("an edit"), &mut app.doc);
    assert_eq!(app.doc.states()[7], SplatState::new(SplatState::HIDDEN));
}

#[test]
fn a_tool_selects_with_a_box_in_the_mode_the_keys_pick() {
    let Some(plugin) = load(limits()) else {
        return;
    };
    let mut registry = Registry::default();
    registry.register(plugin);
    let mut harness = tool_harness(ToolApp::new(registry, "Band Select"));
    harness.run();
    let shared = harness.state_mut().tool().about().shared_options;
    assert_eq!(shared, SharedOptions::SELECTION);
    let width = harness.state().viewport.width();

    let (a, b) = (
        harness.state().at(10.0, 50.0),
        harness.state().at(30.0, 80.0),
    );
    harness.hover_at(a);
    harness.run();
    harness.event(egui::Event::ModifiersChanged(egui::Modifiers::SHIFT));
    harness.drag_at(a);
    harness.run();
    assert!(harness.state_mut().step().is_none(), "no band yet");
    harness.hover_at(b);
    harness.run();
    let step = harness.state_mut().step().expect("a box");
    let band = SelectionShape::Rect {
        min: [0.0, 50.0],
        max: [width, 80.0],
    };
    assert_eq!(step.shape, band);
    assert_eq!(step.mode, SelectionMode::Add, "Shift adds");
    assert!(step.begin && !step.finish && step.purpose == StrokeUse::Select);
    harness.drop_at(b);
    harness.run();
    let step = harness.state_mut().step().expect("the last box");
    assert_eq!(step.shape, band);
    assert!(step.begin && step.finish);
}

/// The user's choice holds for the shared options a tool shows, and the
/// default for the others.
#[test]
fn a_tools_strokes_go_by_the_shared_options_it_shows() {
    let Some(plugin) = load(limits()) else {
        return;
    };
    let mut registry = Registry::default();
    registry.register(plugin);
    let mut harness = tool_harness(ToolApp::new(registry, "Erase Brush"));
    harness.run();
    let at = harness.state().at(100.0, 100.0);
    harness.hover_at(at);
    harness.run();
    let range = DepthLimit::Range {
        near: 1.0,
        far: 2.0,
    };
    // The step a press makes with `depth` set, and the one letting go does
    // with nothing held any more.
    let mut stroke = |depth, held| {
        harness.state_mut().selection = SelectionSettings {
            whole_gaussian: false,
            depth,
            ..SelectionSettings::default()
        };
        harness.event(egui::Event::ModifiersChanged(held));
        harness.drag_at(at);
        harness.run();
        let begun = harness.state_mut().step().expect("a stroke begins");
        assert!(begun.whole_gaussian, "not shown: its default");
        harness.event(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
        harness.drop_at(at);
        harness.run();
        let ended = harness.state_mut().step().expect("it ends");
        harness.hover_at(at);
        harness.run();
        (begun.depth, ended.depth)
    };
    let (none, shift) = (egui::Modifiers::NONE, egui::Modifiers::SHIFT);
    assert_eq!(
        stroke(DepthLimit::Off, none),
        (DepthLimit::Off, DepthLimit::Off)
    );
    assert_eq!(stroke(range, none), (range, range));
    // Shift keeps all of the stroke to the surface, but for the user's limit.
    let surface = DepthLimit::SURFACE;
    assert_eq!(stroke(DepthLimit::Off, shift), (surface, surface));
    assert_eq!(stroke(range, shift), (range, range));
}

#[test]
fn a_tool_clicks_through_to_the_splats_behind() {
    let Some(plugin) = load(limits()) else {
        return;
    };
    let mut registry = Registry::default();
    registry.register(plugin);
    let mut harness = tool_harness(ToolApp::new(registry, "Band Select"));
    harness.run();
    let mut click = |x: f32| {
        let pos = harness.state().at(x, 50.0);
        harness.hover_at(pos);
        harness.run();
        harness.drag_at(pos);
        harness.run();
        assert!(harness.state_mut().step().is_none(), "not a drag");
        harness.drop_at(pos);
        harness.run();
        let step = harness.state_mut().step().expect("a click");
        assert!(step.begin && step.finish);
        match step.shape {
            SelectionShape::Click { at, behind } => (at, behind),
            shape => panic!("not a click: {shape:?}"),
        }
    };
    assert_eq!(click(10.0), ([10.0, 50.0], 0));
    assert_eq!(click(11.0), ([11.0, 50.0], 1));
    assert_eq!(click(90.0), ([90.0, 50.0], 0), "elsewhere: from the front");
}

#[test]
fn a_plugins_tools_share_a_letter_no_one_else_has() {
    /// A tool of the app's that has B.
    struct Taken;

    impl Tool for Taken {
        fn about(&self) -> ToolAbout<'_> {
            ToolAbout {
                shortcut: Some(egui::Key::B),
                ..ToolAbout::new("taken", "Taken")
            }
        }

        fn update(&mut self, _ctx: &mut ToolContext<'_>) {}
    }

    for taken in [false, true] {
        let Some(plugin) = load(limits()) else {
            return;
        };
        let mut registry = Registry::default();
        if taken {
            registry.register_tool(Taken);
        }
        registry.register(plugin);
        for name in ["Band Select", "Box Select 3D"] {
            let mut tools = registry.tools_mut().iter();
            let tool = tools.find(|t| t.about().name == name).expect("the tool");
            let expected = (!taken).then_some(egui::Key::B);
            assert_eq!(tool.about().shortcut, expected, "{name}, taken: {taken}");
        }
    }
}

#[test]
fn a_tool_hears_the_keys_it_asks_for_and_no_others() {
    let Some(plugin) = load(limits()) else {
        return;
    };
    let mut registry = Registry::default();
    registry.register(plugin);
    let mut harness = tool_harness(ToolApp::new(registry, "Erase Brush"));
    harness.run();
    let a = harness.state().at(100.0, 100.0);
    harness.hover_at(a);
    harness.run();
    assert_eq!(selection_circles(&harness), [(a, 20.0)]);
    let size = |harness: &mut Harness<'_, ToolApp>| harness.state_mut().tool().save_settings();

    // ] grows the brush, its circle at once and its options with it; the
    // app doesn't see the key.
    press_key(&mut harness, egui::Modifiers::NONE, egui::Key::CloseBracket);
    assert_eq!(selection_circles(&harness), [(a, 25.0)]);
    assert!(harness.state().unclaimed.is_empty());
    assert_eq!(size(&mut harness).as_deref(), Some("1 25 0"));
    harness.run();
    let value = harness.get_by_role_and_label(egui::accesskit::Role::SpinButton, "Size");
    assert_eq!(value.accesskit_node().numeric_value(), Some(25.0));
    press_key(&mut harness, egui::Modifiers::SHIFT, egui::Key::OpenBracket);
    assert_eq!(
        size(&mut harness).as_deref(),
        Some("1 20 0"),
        "with Shift too"
    );

    // Keys it didn't ask for, and its own with Ctrl, are the app's.
    press_key(&mut harness, egui::Modifiers::NONE, egui::Key::Delete);
    assert_eq!(harness.state().unclaimed, [egui::Key::Delete]);
    press_key(
        &mut harness,
        egui::Modifiers::COMMAND,
        egui::Key::CloseBracket,
    );
    assert_eq!(harness.state().unclaimed, [egui::Key::CloseBracket]);
    assert_eq!(size(&mut harness).as_deref(), Some("1 20 0"));

    // Nor does it hear them while a text field has the keyboard.
    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .focus();
    harness.run();
    press_key(&mut harness, egui::Modifiers::NONE, egui::Key::CloseBracket);
    assert_eq!(size(&mut harness).as_deref(), Some("1 20 0"));
}

#[test]
fn a_tool_takes_the_apps_keys_it_asks_for_and_edits_with_them() {
    let Some(plugin) = load_tests(limits()) else {
        return;
    };
    let mut registry = Registry::default();
    registry.register(plugin);
    let mut harness = tool_harness(ToolApp::new(registry, "Mark Test"));
    harness.run();
    harness.state_mut().actions.clear();

    // Delete is the app's (it deletes the selection), but the tool asked
    // for it: it gets the press and the release, and its edit is made.
    press_key(&mut harness, egui::Modifiers::NONE, egui::Key::Delete);
    assert!(harness.state().unclaimed.is_empty());
    let app = harness.state_mut();
    let edits: Vec<_> = app
        .actions
        .drain(..)
        .filter_map(|a| match a {
            ToolAction::Edit(named) => Some(named),
            ToolAction::Say(s) => {
                assert!(s == "delete down" || s == "delete up", "{s}");
                None
            }
            _ => None,
        })
        .collect();
    assert_eq!(edits.len(), 1);
    for named in edits {
        make(named, &mut app.doc);
    }
    assert!(app.doc.states()[2].is_deleted());

    // Its letter, with Alt (Alt+H unhides in the app) as without.
    press_key(&mut harness, egui::Modifiers::ALT, egui::Key::H);
    assert!(harness.state().unclaimed.is_empty());
    let status = harness.state_mut().status();
    assert_eq!(status.as_deref(), Some("h up with alt"));

    // Held, the keyboard repeats it.
    for repeat in [false, true] {
        harness.event(egui::Event::Key {
            key: egui::Key::H,
            physical_key: None,
            pressed: true,
            repeat,
            modifiers: egui::Modifiers::NONE,
        });
    }
    harness.run();
    let status = harness.state_mut().status();
    assert_eq!(status.as_deref(), Some("h down again"));

    // Escape (the app's, to leave the tool) and D (the app's, held) can't
    // be asked for, nor the F keys.
    for key in [egui::Key::Escape, egui::Key::D, egui::Key::F5] {
        press_key(&mut harness, egui::Modifiers::NONE, key);
        assert_eq!(harness.state().unclaimed, [key]);
        assert_eq!(harness.state_mut().status(), None);
    }
}

/// A tool of the app's that has Q, as Box Select does.
struct BoxSelect;

impl Tool for BoxSelect {
    fn about(&self) -> ToolAbout<'_> {
        ToolAbout {
            shortcut: Some(egui::Key::Q),
            ..ToolAbout::new("box-select", "Box Select")
        }
    }

    fn update(&mut self, _ctx: &mut ToolContext<'_>) {}
}

#[test]
fn a_tools_bad_answers_are_turned_away_with_what_they_asked_for() {
    let Some(plugin) = load_tests(limits()) else {
        return;
    };
    let mut registry = Registry::default();
    registry.register_tool(BoxSelect);
    registry.register(plugin);
    let mut harness = tool_harness(ToolApp::new(registry, "Mark Test"));
    harness.run();
    let tool = harness.state_mut().tool();
    assert_eq!(tool.about().shortcut, None, "Box Select has Q");
    assert_eq!(tool.about().icon, icons::PUZZLE_PIECE);
    // Those it set first: a name the app doesn't have changed nothing.
    let shared = SharedOptions {
        soft_selection: true,
        ..SharedOptions::NONE
    };
    assert_eq!(tool.about().shared_options, shared);

    let (a, b) = (
        harness.state().at(100.0, 100.0),
        harness.state().at(150.0, 100.0),
    );
    harness.hover_at(a);
    harness.run();
    // The one preview it set right, as it set it.
    let mut previews = harness.state().actions.iter().filter_map(|a| match a {
        ToolAction::Select(step) => match &step.purpose {
            StrokeUse::Tool { preview, .. } => preview.as_ref(),
            StrokeUse::Select => None,
        },
        _ => None,
    });
    let preview = previews.next().expect("a preview");
    let paint = Paint {
        recolor: true,
        color: Vec3::Z,
        mode: PaintMode::Tint,
        strength: 0.5,
        flatten: 0.25,
        set_opacity: true,
        opacity: 0.75,
    };
    assert_eq!((preview.paint, preview.only_selected), (paint, true));
    let look = TintLook::patterned(Vec3::Y, TintPattern::FallingStripes);
    assert_eq!(preview.look, Some(look));
    let status = harness.state_mut().status().unwrap();
    assert!(status.starts_with("hover; "), "{status}");
    // It asked for a box behind another, a preview outside a stroke's first
    // step, and a paint that isn't a number, which were refused.
    for why in [
        "only a click takes a splat behind another",
        "only the step that begins a stroke for the tool is previewed",
        "a strength of NaN",
        "a color of 0.5, 0, 9",
    ] {
        assert!(status.contains(why), "{why} in {status}");
    }
    // So were gizmos that can't be shown, each with its reason.
    for why in [
        "a gizmo with a number that isn't one",
        "a gizmo with a zero rotation",
        "a gizmo scaled to zero",
    ] {
        assert!(status.contains(why), "{why} in {status}");
    }
    assert_eq!(gizmo_bounds(&harness), None);
    // The keys held come with it, all but on a press with Alt, which the
    // viewport's navigation has.
    let keys = egui::Modifiers {
        alt: true,
        ctrl: true,
        command: true,
        ..egui::Modifiers::NONE
    };
    harness.event(egui::Event::ModifiersChanged(keys));
    harness.run();
    let status = harness.state_mut().status().unwrap();
    assert!(
        status.starts_with("hover with alt ctrl command; "),
        "{status}"
    );
    harness.event(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
    harness.drag_at(a);
    harness.run();
    let status = harness.state_mut().status().unwrap();
    assert!(status.starts_with("press; "), "{status}");
    // Handles and axes the gizmo can't have, refused with why.
    for why in [
        "a gizmo with no handles",
        "no gizmo handles \"spin\"",
        "no orientation \"sideways\"",
    ] {
        assert!(status.contains(why), "{why} in {status}");
    }
    let scene = &harness.state().scene;
    assert_eq!((scene.lines.len(), scene.markers.len()), (1, 1));
    assert_eq!(selection_circles(&harness), [(a, 5.0)]);

    // A mark that isn't a number: nothing it asked for is done, not even
    // the edit it asked for first.
    harness.hover_at(b);
    harness.run();
    let app = harness.state_mut();
    let edits = app.actions.iter();
    assert!(!edits.clone().any(|a| matches!(a, ToolAction::Edit(_))));
    let status = app.status().unwrap();
    assert!(status.contains("isn't a number"), "{status}");
    assert!(harness.state().scene.is_empty() && selection_circles(&harness).is_empty());

    // Let go, but still over the viewport.
    harness.event(egui::Event::PointerButton {
        pos: b,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    harness.run();
    let status = harness.state_mut().status();
    assert_eq!(status.as_deref(), Some("Mark Test: released"));
}

#[test]
fn a_tools_hits_can_ask_for_gpu_work_done_after_their_edit() {
    let Some(plugin) = load_tests(limits()) else {
        return;
    };
    let mut registry = Registry::default();
    registry.register(plugin);
    let mut harness = tool_harness(ToolApp::new(registry, "Mark Test"));
    harness.run();
    let app = harness.state_mut();
    app.actions.clear();
    assert!(app.hits(&[5, 6]).is_none(), "no edit");
    let actions = &harness.state().actions;
    assert!(matches!(
        &actions[..],
        [
            ToolAction::Say(_),
            ToolAction::SetSplatColors { colors: None, .. },
            ToolAction::Select(_)
        ]
    ));
    assert_eq!(
        filter_selection(actions),
        Some((0.5, "Select Brighter than Grey"))
    );
    let status = harness.state_mut().status().unwrap();
    // It asked for a pick too, which `hits` can't.
    assert_eq!(
        status,
        "2 hits (picks, strokes, gizmos and redraws can only be asked for during a tool's \
         `input`, `picked`, `gizmo-moved`, `command`, `set-option` or `deactivate`)"
    );
}

/// A floor of splats around the origin, 0.01 apart, level with +Z up.
fn floor() -> Document {
    let mut cloud = SplatCloud::with_capacity(41 * 41, 0);
    for i in -20..=20 {
        for k in -20..=20 {
            cloud
                .positions
                .push([i as f32 * 0.01, k as f32 * 0.01, 0.0]);
            cloud.scales.push([-5.0; 3]);
            cloud.rotations.push([1.0, 0.0, 0.0, 0.0]);
            cloud.opacities.push(2.0);
            cloud.sh_dc.push([0.0; 3]);
        }
    }
    let mut doc = Document::new(cloud, "floor");
    doc.set_up_axis(gw_plugin_api::gw_core::UpAxis::PosZ);
    doc
}

/// A tool's click finds the plane of the surface around it: the Tape
/// Measure says how far from level it is, which side the camera saw, and
/// what it was fitted to.
#[test]
fn a_tool_fits_the_plane_of_the_surface_it_picks() {
    let Some(plugin) = load(limits()) else {
        return;
    };
    let mut registry = Registry::default();
    registry.register(plugin);
    let mut app = ToolApp::new(registry, "Tape Measure");
    app.doc = floor();
    let mut harness = tool_harness(app);
    harness.run();
    let at = harness.state().at(100.0, 100.0);
    harness.hover_at(at);
    step_answered(&mut harness);
    let picks = harness.state_mut().picks();
    let [(_, hover)] = &picks[..] else {
        panic!("a pick at the pointer, not {picks:?}");
    };
    harness.state_mut().answer_pick(*hover, None);
    step_answered(&mut harness);
    harness.drag_at(at);
    step_answered(&mut harness);
    harness.drop_at(at);
    step_answered(&mut harness);
    let picks = harness.state_mut().picks();
    let [(_, click)] = &picks[..] else {
        panic!("a pick for the press, not {picks:?}");
    };
    harness.state_mut().answer_pick(*click, Some(Vec3::ZERO));
    step_answered(&mut harness);
    let status = harness.state_mut().status().expect("a status");
    let level = "On a surface 0.0° from level, seen from above: ";
    assert!(
        status.starts_with(level) && status.contains(" splats within "),
        "{status}"
    );
}

#[test]
fn a_tool_picks_the_surface_under_the_pointer_and_measures_between_clicks() {
    let Some(plugin) = load(limits()) else {
        return;
    };
    let mut registry = Registry::default();
    registry.register(plugin);
    let mut harness = tool_harness(ToolApp::new(registry, "Tape Measure"));
    harness.run();
    let about = harness.state_mut().tool().about();
    assert_eq!((about.icon, about.order), (icons::RULER, 1000));
    let (a, b) = (
        harness.state().at(100.0, 100.0),
        harness.state().at(150.0, 120.0),
    );
    // `step`, not `run`: a frame with a pick out asks for the next, to
    // read the answer, so `run` would never see the frames settle.
    harness.hover_at(a);
    step_answered(&mut harness);
    let picks = harness.state_mut().picks();
    let [([100.0, 100.0], hover)] = &picks[..] else {
        panic!("a pick at the pointer, not {picks:?}");
    };

    // A move while it's out: asked for, but it waits for the answer.
    harness.hover_at(b);
    step_answered(&mut harness);
    assert!(harness.state_mut().picks().is_empty());
    // The GPU answers: the tool shows the surface, and the waiting pick
    // starts.
    harness
        .state_mut()
        .answer_pick(*hover, Some(Vec3::new(1.0, 0.0, 0.0)));
    step_answered(&mut harness);
    assert_eq!(harness.state().scene.markers.len(), 1);
    let picks = harness.state_mut().picks();
    let [([150.0, 120.0], hover)] = &picks[..] else {
        panic!("the waiting pick, not {picks:?}");
    };
    harness.state_mut().answer_pick(*hover, None);
    step_answered(&mut harness);
    assert!(harness.state().scene.is_empty(), "nothing solid there");

    // A click at each end: the press picks, and the answers become the
    // tape's ends.
    let click = |harness: &mut Harness<'_, ToolApp>, pos, point: Option<Vec3>| {
        harness.drag_at(pos);
        step_answered(harness);
        harness.drop_at(pos);
        step_answered(harness);
        let picks = harness.state_mut().picks();
        let [(_, click)] = &picks[..] else {
            panic!("a pick for the press, not {picks:?}");
        };
        harness.state_mut().answer_pick(*click, point);
        step_answered(harness);
        harness.state_mut().status()
    };
    let status = click(&mut harness, a, None);
    assert_eq!(status.as_deref(), Some("Nothing solid at 100, 100"));
    assert_eq!(click(&mut harness, a, Some(Vec3::X)), None);
    assert_eq!(harness.state().scene.markers.len(), 1);
    let status = click(&mut harness, b, Some(Vec3::new(4.0, 0.0, 0.0)));
    assert_eq!(status.as_deref(), Some("Length: 3.000"));
    let scene = &harness.state().scene;
    assert_eq!((scene.lines.len(), scene.markers.len()), (1, 2));
    // Its length by the line.
    assert!(
        texts(&harness).contains(&"3.000".to_owned()),
        "{:?}",
        texts(&harness)
    );

    // Ctrl+Z takes the last point back and Ctrl+Y puts it back: the
    // tool's own while it has points (`set-takes`).
    assert!(harness.state_mut().tool().undo(), "the tool's");
    step_answered(&mut harness);
    let scene = &harness.state().scene;
    assert_eq!((scene.lines.len(), scene.markers.len()), (0, 1));
    assert!(harness.state_mut().tool().redo(), "the tool's");
    step_answered(&mut harness);
    let scene = &harness.state().scene;
    assert_eq!((scene.lines.len(), scene.markers.len()), (1, 2));

    // Enter keeps the tape in the scene: one undoable edit.
    press_key(&mut harness, egui::Modifiers::NONE, egui::Key::Enter);
    let state = harness.state_mut();
    let kept = state.actions.drain(..).find_map(|a| match a {
        ToolAction::Edit(named) => Some(named),
        _ => None,
    });
    let applied = History::default().apply(&mut state.doc, kept.expect("an edit"));
    assert_eq!(applied, Ok(true));
    let [kept] = state.doc.measurements() else {
        panic!("one measurement, not {:?}", state.doc.measurements());
    };
    assert_eq!(kept.name, "Tape 3.000");
    let ends = vec![Vec3::X, Vec3::new(4.0, 0.0, 0.0)];
    assert_eq!(kept.kind, MeasureKind::Distance { points: ends });

    // Another tool picked: a pick still out is dropped with it.
    harness.hover_at(a);
    step_answered(&mut harness);
    assert_eq!(harness.state_mut().picks().len(), 1);
    harness.state_mut().tool().deactivate();
    step_answered(&mut harness);
    assert!(harness.state().scene.is_empty());
}

/// The tool `app` shows, and a context for it.
pub(super) fn with_tool<R>(
    app: &mut ToolApp,
    f: impl FnOnce(&mut dyn Tool, &mut EditorContext<'_>) -> R,
) -> R {
    let name = app.tool;
    let mut tools = app.registry.tools_mut().iter_mut();
    let tool = tools.find(|t| t.about().name == name).expect("the tool");
    with_context(&app.doc, &mut app.actions, |mut ctx| {
        f(tool.as_mut(), &mut ctx)
    })
}

/// A tool made a command (`tool.set-command`): the app shows its action,
/// runs it, and tells it of Cancel though it doesn't take it. A run that
/// fails keeps what was placed.
#[test]
fn a_tool_made_a_command_says_its_action_runs_it_and_is_cancelled() {
    let Some(plugin) = load(limits()) else {
        return;
    };
    let mut registry = Registry::default();
    registry.register(plugin);
    let mut harness = tool_harness(ToolApp::new(registry, "Set Floor"));
    // Before the plugin has said it, there's one already: it's what tells
    // the app that the tool is a command.
    let action = |harness: &mut Harness<'_, ToolApp>| {
        with_tool(harness.state_mut(), |tool, ctx| tool.action(ctx)).expect("an action")
    };
    assert!(action(&mut harness).why_not.is_some());
    harness.run();
    let empty = action(&mut harness);
    assert_eq!(empty.label, "Set Floor");
    assert_eq!(empty.why_not.as_deref(), Some("Click the floor first."));

    let place = |harness: &mut Harness<'_, ToolApp>, point: Vec3| {
        let at = harness.state().at(100.0, 100.0);
        harness.drag_at(at);
        step_answered(harness);
        harness.drop_at(at);
        step_answered(harness);
        let picks = harness.state_mut().picks();
        let [(_, pick)] = &picks[..] else {
            panic!("a pick for the press, not {picks:?}");
        };
        harness.state_mut().answer_pick(*pick, Some(point));
        // The answer to the pick, then to the action asked for since.
        step_answered(harness);
        step_answered(harness);
        harness.state_mut().actions.clear();
    };
    // Up is -Y until the user says otherwise.
    place(&mut harness, Vec3::new(1.0, 2.5, 0.0));
    assert_eq!(harness.state().scene.markers.len(), 1);
    let placed = action(&mut harness);
    assert_eq!(
        (&placed.why_not, placed.outcome.as_str()),
        (&None, "Moves the scene 2.50 up")
    );

    // Cancel, as the app calls it: the tool hears it, and drops the point.
    assert!(harness.state_mut().tool().cancel(), "a command hears it");
    step_answered(&mut harness);
    step_answered(&mut harness);
    assert!(harness.state().scene.markers.is_empty());
    assert_eq!(action(&mut harness), empty);

    // Run without a point, which the app wouldn't: it fails, saying why.
    let run = |harness: &mut Harness<'_, ToolApp>| {
        let app = harness.state_mut();
        with_tool(app, |tool, ctx| tool.run_action(ctx));
        assert_eq!(app.tool().run_state(), RunState::Working);
        step_answered(harness);
        harness.state_mut().tool().run_state()
    };
    let RunState::Failed(why) = run(&mut harness) else {
        panic!("nothing to run on");
    };
    assert!(why.ends_with("Click the floor first."), "{why}");

    place(&mut harness, Vec3::new(1.0, 2.5, 0.0));
    assert_eq!(run(&mut harness), RunState::Made);
    let app = harness.state_mut();
    let moved = the_edit(std::mem::take(&mut app.actions));
    assert_eq!(moved.name, "Set Floor");
    make(moved, &mut app.doc);
    let transform = app.doc.layers()[0].transform;
    assert_eq!(transform.translation, Vec3::new(0.0, -2.5, 0.0));
}

/// Where the gizmo was drawn last frame: the bounds of the triangles drawn
/// over the viewport (marks and widgets are lines, circles and text).
pub(super) fn gizmo_bounds<S>(harness: &Harness<'_, S>) -> Option<egui::Rect> {
    let mut bounds: Option<egui::Rect> = None;
    for clipped in &harness.output().shapes {
        if let egui::Shape::Mesh(mesh) = &clipped.shape {
            for v in &mesh.vertices {
                let b = bounds.get_or_insert(egui::Rect::from_min_max(v.pos, v.pos));
                b.extend_with(v.pos);
            }
        }
    }
    bounds
}

/// The text drawn over the viewport last frame, a string per mark.
fn texts<S>(harness: &Harness<'_, S>) -> Vec<String> {
    let shapes = &harness.output().shapes;
    shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
            _ => None,
        })
        .collect()
}

/// The middle of the lines drawn in the scene last frame.
fn lines_center(app: &ToolApp) -> Vec3 {
    let lines = &app.scene.lines;
    let sum: Vec3 = lines.iter().map(|l| l.a + l.b).sum();
    sum / (2 * lines.len()) as f32
}

/// A pen's pressure, which egui has as a touch's beside the pointer, narrows
/// the Erase Brush; a mouse has none.
#[test]
fn a_tool_hears_how_hard_a_pen_presses() {
    let Some(plugin) = load(limits()) else {
        return;
    };
    let mut registry = Registry::default();
    registry.register(plugin);
    let mut harness = tool_harness(ToolApp::new(registry, "Erase Brush"));
    harness.run();
    let radius = |harness: &mut Harness<'_, ToolApp>| {
        let step = harness.state_mut().step().expect("a step");
        let SelectionShape::Capsule { radius, .. } = step.shape else {
            panic!("not a capsule");
        };
        radius
    };
    let at = harness.state().at(100.0, 100.0);
    let on = at + egui::vec2(10.0, 0.0);
    // The touch and the pointer's event it makes come in one frame, as
    // egui-winit and the web's eframe send them.
    let pen = |harness: &mut Harness<'_, ToolApp>, phase, force, pos| {
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let pointer = match phase {
            egui::TouchPhase::Start => button(true),
            egui::TouchPhase::Move => egui::Event::PointerMoved(pos),
            _ => button(false),
        };
        let touch = egui::Event::Touch {
            device_id: egui::TouchDeviceId(0),
            id: egui::TouchId(0),
            phase,
            pos,
            force: Some(force),
        };
        harness.input_mut().events.extend([touch, pointer]);
        harness.run();
        radius(harness)
    };
    harness.hover_at(at);
    harness.run();
    use egui::TouchPhase::{End, Move, Start};
    assert_eq!(pen(&mut harness, Start, 0.5, at), 15.0);
    assert_eq!(pen(&mut harness, Move, 1.0, on), 20.0);
    assert_eq!(pen(&mut harness, Move, 0.2, at), 12.0);
    // The release has the last of the press.
    assert_eq!(pen(&mut harness, End, 0.0, at), 12.0);

    harness.hover_at(on);
    harness.run();
    harness.drag_at(on);
    harness.run();
    assert_eq!(radius(&mut harness), 20.0, "a mouse's");
}

/// A choice shown as icons fits in the options bar, each named by its option.
#[test]
fn a_choice_shows_its_options_as_icons() {
    let Some(plugin) = load(limits()) else {
        return;
    };
    let mut registry = Registry::default();
    registry.register(plugin);
    let mut harness = tool_harness(ToolApp::new(registry, "Box Select 3D"));
    harness.run();
    let options = ["Move", "Rotate", "Scale"].map(|o| harness.get_by_label(o).rect());
    for (left, right) in [(0, 1), (1, 2)] {
        assert!(options[left].right() <= options[right].left() + 0.5);
        assert_eq!(options[left].width(), options[right].width());
    }
    let picked = |harness: &Harness<'_, ToolApp>, option| {
        harness.get_by_label(option).accesskit_node().toggled()
            == Some(egui::accesskit::Toggled::True)
    };
    assert!(picked(&harness, "Move") && !picked(&harness, "Rotate"));
    harness.get_by_label("Rotate").click();
    harness.run();
    step_answered(&mut harness);
    assert!(picked(&harness, "Rotate") && !picked(&harness, "Move"));
}

#[test]
fn a_tool_shows_a_gizmo_and_hears_where_its_drags_take_it() {
    let Some(plugin) = load(limits()) else {
        return;
    };
    let mut registry = Registry::default();
    registry.register(plugin);
    let mut app = ToolApp::new(registry, "Box Select 3D");
    // Seen from 5 along z, so the gizmo has a perspective to work in.
    app.view = ViewInfo {
        view: look_at_mat4(Vec3::new(0.0, 0.0, 5.0), Vec3::ZERO, Vec3::Y),
        proj: perspective(0.8, 1.0, 0.1, 100.0),
    };
    let mut harness = tool_harness(app);
    harness.run();
    assert_eq!(harness.state_mut().tool().about().icon, icons::CUBE);
    assert_eq!(gizmo_bounds(&harness), None);

    // A click asks for the surface under it, and the box goes there, with
    // its gizmo.
    let center = harness.state().viewport.center();
    let click = |harness: &mut Harness<'_, ToolApp>, pos| {
        harness.drag_at(pos);
        step_answered(harness);
        harness.drop_at(pos);
        step_answered(harness);
        harness.state_mut().picks()
    };
    let picks = click(&mut harness, center);
    let [(_, place)] = &picks[..] else {
        panic!("a pick for the click, not {picks:?}");
    };
    harness.state_mut().answer_pick(*place, Some(Vec3::ZERO));
    step_answered(&mut harness);
    assert_eq!(harness.state().scene.lines.len(), 12);
    // A tenth of the distance from the camera across.
    let corner = harness.state().scene.lines[0].a;
    assert!(
        corner.abs().abs_diff_eq(Vec3::splat(0.25), 1e-5),
        "{corner}"
    );
    let bounds = gizmo_bounds(&harness).expect("the gizmo is drawn");
    assert!(bounds.contains(center), "{bounds:?} around {center:?}");

    // Its X arrow dragged to the right: the press and the moves are the
    // gizmo's, so the tool asks for no pick; the box follows each move.
    let grab = center + egui::vec2(60.0, 0.0);
    harness.hover_at(grab);
    step_answered(&mut harness);
    harness.state_mut().actions.clear();
    harness.drag_at(grab);
    step_answered(&mut harness);
    harness.hover_at(grab + egui::vec2(40.0, 0.0));
    step_answered(&mut harness);
    let app = harness.state_mut();
    assert!(app.picks().is_empty(), "the press didn't reach `input`");
    assert_eq!(app.status(), None, "not done");
    let moved = lines_center(harness.state());
    assert!(moved.x > 0.1 && moved.y.abs() < 1e-4, "{moved}");
    // Let go: done, and the box stays there, with the gizmo.
    harness.drop_at(grab + egui::vec2(40.0, 0.0));
    step_answered(&mut harness);
    let status = harness.state_mut().status().expect("done");
    let x = moved.x;
    assert_eq!(
        status,
        format!("Box moved {x:.2}: at ({x:.2}, 0.00, 0.00), 0.50 × 0.50 × 0.50")
    );
    let bounds = gizmo_bounds(&harness).unwrap();
    assert!(!bounds.contains(center), "the gizmo moved with it");
    // Dragged back with Ctrl held, it goes in steps of a fifth of its half
    // size (`gizmo.set-snap`) from where it was.
    harness.event(egui::Event::ModifiersChanged(egui::Modifiers::COMMAND));
    let grab = grab + egui::vec2(40.0, 0.0);
    harness.hover_at(grab);
    step_answered(&mut harness);
    harness.drag_at(grab);
    step_answered(&mut harness);
    harness.hover_at(grab - egui::vec2(33.0, 0.0));
    step_answered(&mut harness);
    let steps = (moved.x - lines_center(harness.state()).x) / 0.05;
    assert!(
        steps > 0.9 && (steps - steps.round()).abs() < 1e-3,
        "{steps}"
    );
    harness.drop_at(grab - egui::vec2(33.0, 0.0));
    harness.event(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
    step_answered(&mut harness);
    harness.state_mut().actions.clear();
    // The next press, off the gizmo, is the tool's again.
    let picks = click(&mut harness, center + egui::vec2(-150.0, 0.0));
    let [(_, place)] = &picks[..] else {
        panic!("a pick for the click, not {picks:?}");
    };
    harness.state_mut().answer_pick(*place, None);
    step_answered(&mut harness);
    let status = harness.state_mut().status();
    assert_eq!(status.as_deref(), Some("Nothing solid there"));

    // Enter selects what's inside, on the GPU: the box's inverse is the
    // filter's parameters (1 / its half size along x first).
    press_key(&mut harness, egui::Modifiers::NONE, egui::Key::Enter);
    let selection = filter_selection(&harness.state().actions);
    assert_eq!(selection, Some((4.0, "Box Select 3D")));

    // Delete hides the gizmo and takes the box away.
    press_key(&mut harness, egui::Modifiers::NONE, egui::Key::Delete);
    assert_eq!(gizmo_bounds(&harness), None);
    assert!(harness.state().scene.is_empty());

    // Another tool picked: the gizmo goes with the box.
    let picks = click(&mut harness, center);
    harness
        .state_mut()
        .answer_pick(picks[0].1, Some(Vec3::ZERO));
    step_answered(&mut harness);
    assert!(gizmo_bounds(&harness).is_some());
    // C counts what's inside with the same filter, asked for by the frame
    // hook. Once the plugin has heard the answer, the tool's marks are
    // asked for again (`tool-marks`): the count shows by the box without a
    // call of the tool's.
    press_key(&mut harness, egui::Modifiers::NONE, egui::Key::C);
    let asked = harness.state_mut().hook_hits();
    let [(count, 4.0)] = asked[..] else {
        panic!("asked for {asked:?}");
    };
    assert!(!texts(&harness).contains(&"3 splats".into()));
    // Splats 1, 2 and 33.
    let mask = vec![0b110, 0b10];
    harness.state_mut().answer_hook(count, Answer::Hits(mask));
    step_answered(&mut harness);
    assert!(
        texts(&harness).contains(&"3 splats".into()),
        "{:?}",
        texts(&harness)
    );
    assert_eq!(harness.state().scene.lines.len(), 12, "the box still");
    // Asked again, whose answer the plugin hears even once the tool is left.
    press_key(&mut harness, egui::Modifiers::NONE, egui::Key::C);
    let asked = harness.state_mut().hook_hits();
    let [(count, 4.0)] = asked[..] else {
        panic!("asked for {asked:?}");
    };
    harness.state_mut().tool().deactivate();
    step_answered(&mut harness);
    assert_eq!(gizmo_bounds(&harness), None);
    // Splats 1, 2 and 33.
    let mask = vec![0b110, 0b10];
    harness.state_mut().answer_hook(count, Answer::Hits(mask));
    step_answered(&mut harness);
    let status = harness.state_mut().status();
    assert_eq!(status.as_deref(), Some("3 splats in the box"));
}

#[test]
fn a_tools_arrow_keys_nudge_the_selection_and_its_box() {
    let Some(plugin) = load(limits()) else {
        return;
    };
    let mut registry = Registry::default();
    registry.register(plugin);
    let mut app = ToolApp::new(registry, "Box Select 3D");
    app.view = ViewInfo {
        view: look_at_mat4(Vec3::new(0.0, 0.0, 5.0), Vec3::ZERO, Vec3::Y),
        proj: perspective(0.8, 1.0, 0.1, 100.0),
    };
    let mut harness = tool_harness(app);
    harness.run();
    // A box at the origin, sized from the camera 5 away: half a size of
    // 0.25, so a nudge is 0.05.
    let center = harness.state().viewport.center();
    harness.drag_at(center);
    step_answered(&mut harness);
    harness.drop_at(center);
    step_answered(&mut harness);
    let picks = harness.state_mut().picks();
    harness
        .state_mut()
        .answer_pick(picks[0].1, Some(Vec3::ZERO));
    step_answered(&mut harness);

    // Nothing selected: the whole layer would move, so nothing does.
    press_key(&mut harness, egui::Modifiers::NONE, egui::Key::ArrowRight);
    let status = harness.state_mut().status();
    assert_eq!(status.as_deref(), Some("Select something to nudge first"));

    // Splats 1 and 2 move along the box's x, and the box with them.
    let app = harness.state_mut();
    app.doc.set_flags(&[1, 2], SplatState::SELECTED, true);
    press_key(&mut harness, egui::Modifiers::NONE, egui::Key::ArrowRight);
    let app = harness.state_mut();
    make_edits(&mut app.actions, &mut app.doc);
    let moved = app.doc.splats().positions[1];
    assert!(
        (Vec3::from(moved) - Vec3::new(1.05, 0.0, 0.0)).length() < 1e-5,
        "{moved:?}"
    );
    assert_eq!(app.doc.splats().positions[3], [3.0, 0.0, 0.0]);
    step_answered(&mut harness);
    let middle = lines_center(harness.state());
    assert!(
        (middle - Vec3::new(0.05, 0.0, 0.0)).length() < 1e-5,
        "{middle:?}"
    );

    // With Shift, what's near the selection follows, less the farther it
    // is: splat 3, a whole unit from splat 2, is out of reach of a box
    // half as wide.
    press_key(&mut harness, egui::Modifiers::SHIFT, egui::Key::ArrowUp);
    let app = harness.state_mut();
    let soft = app.actions.iter().find_map(|a| match a {
        ToolAction::Edit(named) => Some(named.name.clone()),
        _ => None,
    });
    assert_eq!(soft.as_deref(), Some("Nudge Softly"));
    make_edits(&mut app.actions, &mut app.doc);
    assert!((app.doc.splats().positions[2][1] - 0.05).abs() < 1e-5);
    assert_eq!(app.doc.splats().positions[3], [3.0, 0.0, 0.0]);
}

#[test]
fn a_tool_deactivated_before_its_answer_comes_still_has_its_edits_made() {
    let Some(plugin) = load(limits()) else {
        return;
    };
    let mut registry = Registry::default();
    registry.register(plugin);
    let mut app = ToolApp::new(registry, "Box Select 3D");
    app.view = ViewInfo {
        view: look_at_mat4(Vec3::new(0.0, 0.0, 5.0), Vec3::ZERO, Vec3::Y),
        proj: perspective(0.8, 1.0, 0.1, 100.0),
    };
    let mut harness = tool_harness(app);
    harness.run();
    // A box placed where a click finds the surface.
    let center = harness.state().viewport.center();
    harness.drag_at(center);
    step_answered(&mut harness);
    harness.drop_at(center);
    step_answered(&mut harness);
    let picks = harness.state_mut().picks();
    harness
        .state_mut()
        .answer_pick(picks[0].1, Some(Vec3::ZERO));
    step_answered(&mut harness);
    assert_eq!(harness.state().scene.lines.len(), 12, "the box");
    harness.state_mut().actions.clear();

    // Enter: the call is sent as the frame ends, and its answer (select
    // what's inside, with the box's marks) is for the tool to take in the
    // next. Deactivated in between, the tool leaves it to the frame hook,
    // which makes its edit (the selection), once; its marks are the active
    // tool's, and dropped.
    harness.state_mut().deactivate_after_enter = true;
    press_key(&mut harness, egui::Modifiers::NONE, egui::Key::Enter);
    assert!(!harness.state().deactivate_after_enter, "deactivated");
    let selection = filter_selection(&harness.state().actions);
    assert_eq!(selection, Some((4.0, "Box Select 3D")));
    assert!(harness.state().scene.is_empty(), "no marks");
    harness.state_mut().actions.clear();
    step_answered(&mut harness);
    assert_eq!(filter_selection(&harness.state().actions), None, "once");
}

#[test]
fn a_gizmo_cant_be_shown_again_or_hidden_while_its_dragged() {
    let Some(plugin) = load_tests(limits()) else {
        return;
    };
    let mut registry = Registry::default();
    registry.register(plugin);
    let mut app = ToolApp::new(registry, "Mark Test");
    app.view = ViewInfo {
        view: look_at_mat4(Vec3::new(0.0, 0.0, 5.0), Vec3::ZERO, Vec3::Y),
        proj: perspective(0.8, 1.0, 0.1, 100.0),
    };
    let mut harness = tool_harness(app);
    step_answered(&mut harness);
    // Let go, but still over the viewport: `drop_at` also takes the
    // pointer away, which the Mark Test would answer. The statuses asked
    // for, in order.
    let release = |harness: &mut Harness<'_, ToolApp>, pos| {
        harness.event(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        });
        step_answered(harness);
        // And one more: a move made while an answer is to come (the end
        // of a drag's) is held back until it's there, then sent.
        harness.step();
        let actions = std::mem::take(&mut harness.state_mut().actions);
        let statuses = actions.into_iter().filter_map(|a| match a {
            ToolAction::Say(s) => Some(s),
            _ => None,
        });
        statuses.collect::<Vec<_>>()
    };
    // A click away from the origin shows a gizmo there (its release
    // fails, which the gizmo stays through).
    let center = harness.state().viewport.center();
    let away = center + egui::vec2(-150.0, -100.0);
    harness.drag_at(away);
    step_answered(&mut harness);
    let statuses = release(&mut harness, away);
    assert_eq!(statuses.last().unwrap(), "Mark Test: released");
    assert!(gizmo_bounds(&harness).is_some_and(|b| b.contains(center)));

    // Dragged: both are refused, with why.
    let grab = center + egui::vec2(60.0, 0.0);
    harness.hover_at(grab);
    step_answered(&mut harness);
    harness.drag_at(grab);
    step_answered(&mut harness);
    harness.hover_at(grab + egui::vec2(30.0, 0.0));
    step_answered(&mut harness);
    let status = harness.state_mut().status().unwrap();
    let why = "not while the gizmo is dragged: it follows the pointer until it's let go";
    assert_eq!(status, format!("dragged; {why}; {why}"));
    assert!(gizmo_bounds(&harness).is_some());
    // Let go, it hides it, and the tool hears the pointer again.
    let statuses = release(&mut harness, grab + egui::vec2(30.0, 0.0));
    assert_eq!(statuses[0], "let go");
    assert!(statuses[1].starts_with("hover; "), "{statuses:?}");
    assert_eq!(gizmo_bounds(&harness), None);
}

#[test]
fn a_tools_settings_are_kept_between_sessions() {
    let Some(plugin) = load(limits()) else {
        return;
    };
    let mut registry = Registry::default();
    registry.register(plugin);
    let mut first = tool_harness(ToolApp::new(registry, "Erase Brush"));
    first.run();
    first.get_by_label("Hide instead").click();
    first.run();
    let mut saved = first.state().registry.save_settings();
    assert_eq!(saved["tool/gausswerk.example/erase"], "1 20 1");

    // The next session: a new instance of the plugin, with the settings
    // (and a larger brush).
    saved.insert("tool/gausswerk.example/erase".into(), "1 50 1".into());
    let mut registry = Registry::default();
    registry.register(load(limits()).unwrap());
    registry.load_settings(&saved);
    let mut next = tool_harness(ToolApp::new(registry, "Erase Brush"));
    next.run();
    let a = next.state().at(100.0, 100.0);
    next.hover_at(a);
    next.run();
    assert_eq!(selection_circles(&next), [(a, 50.0)]);
    let app = next.state_mut();
    make(app.hits(&[7]).expect("an edit"), &mut app.doc);
    assert_eq!(app.doc.states()[7], SplatState::new(SplatState::HIDDEN));

    // Loaded while its options are shown (and kept from the last frame):
    // they're asked for again, so the checkbox (off now) turns Hide back
    // on rather than off.
    next.run();
    next.state_mut().tool().load_settings("1 20 0");
    next.run();
    next.get_by_label("Hide instead").click();
    next.run();
    let app = next.state_mut();
    make(app.hits(&[8]).expect("an edit"), &mut app.doc);
    assert_eq!(app.doc.states()[8], SplatState::new(SplatState::HIDDEN));

    // Settings it doesn't understand are left alone.
    let mut registry = Registry::default();
    registry.register(load(limits()).unwrap());
    let garbled = [("tool/gausswerk.example/erase".to_owned(), "9 x".to_owned())].into();
    registry.load_settings(&garbled);
    let brush = |registry: &mut Registry| {
        let tools = registry.tools_mut();
        let brush = tools.iter().find(|t| t.about().name == "Erase Brush");
        brush.unwrap().save_settings()
    };
    // Asked for, then read once answered (no frame hook runs here).
    brush(&mut registry);
    send_calls(&mut registry, &egui::Context::default(), None);
    assert_eq!(brush(&mut registry).as_deref(), Some("1 20 0"));
}

/// Settings too large to keep aren't, and ones a plugin crashes on switch it
/// off.
#[test]
fn a_tools_bad_settings_arent_kept_or_switch_the_plugin_off() {
    let Some(plugin) = load_tests(limits()) else {
        return;
    };
    let mut registry = Registry::default();
    registry.register(plugin);
    let mut harness = tool_harness(ToolApp::new(registry, "Mark Test"));
    harness.run();
    let registry = &mut harness.state_mut().registry;
    let saved = registry.save_settings();
    assert!(
        !saved.contains_key("tool/gausswerk.tests/marks"),
        "too large to keep"
    );

    let crashing = [("tool/gausswerk.tests/marks".to_owned(), String::new())].into();
    registry.load_settings(&crashing);
    send_calls(registry, &egui::Context::default(), None);
    let tools = registry.tools_mut();
    let marks = tools
        .iter()
        .find(|t| t.about().name == "Mark Test")
        .unwrap();
    let hint = marks.instructions().unwrap_or_default();
    assert!(hint.starts_with("The plugin stopped"), "{hint}");
    assert!(run_in_app(registry, "Select Splat 1", &document()).is_none());
}
