//! What a plugin asks of the app that isn't an edit of the document (the
//! `app-control` interface: a notice, another tool, a panel, the active layer, a
//! camera move, how the view shows the scene, the options tools share, text for the clipboard), and `editing`'s
//! `commit-transform`, which the app's editor context makes rather than an
//! edit of the plugin's. Kept in the store while a call runs, and done once it
//! returns, after its edits and actions ([`apply`]).

use gw_plugin_api::glam::{Mat4, Quat};
use gw_plugin_api::{
    ActiveObject, CameraMove, EditorContext, FaceTint, Message, Notice, SplatTint, StandardView,
};

use crate::bindings::gausswerk::plugin::app_control::Host;
use crate::bindings::gausswerk::plugin::host::SettingValue;
use crate::bindings::gausswerk::plugin::types::{FaceSet, ObjectRef, Quaternion, SplatSet};
use crate::cause::Cause;
use crate::edit::checks::{color_from, rotation_from};
use crate::engine::{HostResult, Resource, Store};
use crate::host::{Doc as _, State, with_document};
use crate::registry::named;
use crate::seen::{Focus, Target};
use crate::settings::Changed;
use crate::settings::shared::{self, Shared};
use crate::settings::view::{self, View};
use crate::tint::LookDraft;
use crate::{Action, Shader, engine};

/// The most one call may ask for.
const MAX_REQUESTS: usize = 64;
/// The longest notice, in characters.
pub(crate) const MAX_NOTICE: usize = 1000;
/// The longest details of a notice, in characters.
pub(crate) const MAX_DETAILS: usize = 10_000;
/// The longest text put on the clipboard, in characters.
const MAX_COPIED: usize = 10_000_000;

const NOT_NOW: &str = concat!(
    "notices, tools, panels, layers, camera moves, view and shared settings, local axes, copies and transforms can only be asked for during ",
    crate::asking_calls!(),
    ", ",
    crate::tool_calls!(),
    " and `hits` (not in a job)"
);

/// The kinds of notice by name (see `app-control.notify`).
pub(crate) fn notices() -> [(&'static str, Notice); 4] {
    Notice::ALL.map(|notice| {
        let name = match notice {
            Notice::Done => "done",
            Notice::Info => "info",
            Notice::Warning => "warning",
            Notice::Error => "error",
        };
        (name, notice)
    })
}

/// Something asked of the app, checked.
#[derive(Debug, PartialEq)]
pub(crate) enum Request {
    Notify(Notice, Message),
    SetTool(Option<String>),
    ShowPanel(String),
    CopyText(String),
    SetActiveLayer(usize),
    SetActiveObject(ActiveObject),
    MoveCamera(CameraMove),
    SetView(Changed<View>),
    SetShared(Changed<Shared>),
    SetLocalAxes(Option<Quat>),
    CommitTransform(Mat4, String),
}

impl Request {
    /// Whether the app turns it away while edits can't be made.
    pub(crate) fn needs_edits(&self) -> bool {
        match self {
            Self::SetActiveLayer(_) | Self::SetActiveObject(_) | Self::CommitTransform(..) => true,
            Self::Notify(..)
            | Self::SetTool(_)
            | Self::ShowPanel(_)
            | Self::CopyText(_)
            | Self::MoveCamera(_)
            | Self::SetView(_)
            | Self::SetShared(_)
            | Self::SetLocalAxes(_) => false,
        }
    }
}

/// A store's part in requests.
#[derive(Default)]
pub(crate) struct AppState {
    /// A call that may ask is running.
    open: bool,
    asked: Vec<Request>,
    /// The text pasted, while a menu item runs for a paste.
    pub(crate) pasted: Option<String>,
}

impl AppState {
    /// Keeps `request`, if a call that may ask is running.
    pub(crate) fn push(&mut self, request: Request) -> Result<(), String> {
        if !self.open {
            return Err(NOT_NOW.into());
        }
        if self.asked.len() >= MAX_REQUESTS {
            return Err(format!("more than {MAX_REQUESTS} requests in one call"));
        }
        self.asked.push(request);
        Ok(())
    }

    /// The view's settings as the call's requests leave them, `seen` before
    /// it.
    fn view(&self, seen: View) -> View {
        let set = self.asked.iter().find_map(|r| match r {
            Request::SetView(changed) => Some(changed.to()),
            _ => None,
        });
        set.unwrap_or(seen)
    }

    /// Keeps that setting `name` is as `to` has it: one request for all of
    /// the call's, as a projection toggled for each would go by a camera
    /// not moved yet.
    fn set_view(&mut self, name: String, to: View) -> Result<(), String> {
        let set = self.asked.iter_mut().find_map(|r| match r {
            Request::SetView(changed) => Some(changed),
            _ => None,
        });
        match set {
            Some(changed) if self.open => {
                changed.add(name, to);
                Ok(())
            }
            _ => self.push(Request::SetView(Changed::new(name, to))),
        }
    }

    /// The options tools share as the call's requests leave them, `seen`
    /// before it.
    fn shared(&self, seen: Shared) -> Shared {
        let set = self.asked.iter().find_map(|r| match r {
            Request::SetShared(changed) => Some(changed.to()),
            _ => None,
        });
        set.unwrap_or(seen)
    }

    /// Keeps that shared option `name` is as `to` has it, with the call's
    /// others.
    fn set_shared(&mut self, name: String, to: Shared) -> Result<(), String> {
        let set = self.asked.iter_mut().find_map(|r| match r {
            Request::SetShared(changed) => Some(changed),
            _ => None,
        });
        match set {
            Some(changed) if self.open => {
                changed.add(name, to);
                Ok(())
            }
            _ => self.push(Request::SetShared(Changed::new(name, to))),
        }
    }
}

impl Host for State {
    fn notify(&mut self, kind: String, message: String) -> HostResult {
        let Some(notice) = named(&notices(), &kind) else {
            return Ok(Err(format!("no kind of notice {kind:?}")));
        };
        if message.chars().count() > MAX_NOTICE {
            return Ok(Err(format!("a notice over {MAX_NOTICE} characters")));
        }
        Ok(self.app.push(Request::Notify(notice, message.into())))
    }

    fn notify_with_details(
        &mut self,
        kind: String,
        message: String,
        details: String,
    ) -> HostResult {
        if details.chars().count() > MAX_DETAILS {
            return Ok(Err(format!(
                "a notice's details over {MAX_DETAILS} characters"
            )));
        }
        let asked = self.notify(kind, message)?;
        if asked.is_ok()
            && let Some(Request::Notify(_, message)) = self.app.asked.last_mut()
        {
            message.details = Some(details);
        }
        Ok(asked)
    }

    fn status(&mut self, message: String) -> HostResult {
        if message.chars().count() > MAX_NOTICE {
            return Ok(Err(format!("a message over {MAX_NOTICE} characters")));
        }
        let bytes = message.len();
        Ok(self.edit.push_action(Action::Status(message), bytes))
    }

    fn show_splat_colors(&mut self, shader: Resource<Shader>) -> HostResult {
        let shader = self.table.get(&shader)?.clone();
        let bytes = shader.source.len();
        Ok(self
            .edit
            .push_action(Action::SetSplatColors(Some(shader)), bytes))
    }

    fn clear_splat_colors(&mut self) -> HostResult {
        Ok(self.edit.push_action(Action::SetSplatColors(None), 0))
    }

    fn show_face_tint(&mut self, faces: FaceSet, color: (f32, f32, f32)) -> HostResult {
        let color = match color_from(color) {
            Ok(color) => color,
            Err(why) => return Ok(Err(why)),
        };
        Ok(crate::edit::faces::which(faces)?.and_then(|faces| {
            let bytes = crate::edit::state::faces_bytes(&faces);
            let tint = Action::SetFaceTint(Some(FaceTint::new(faces, color)));
            self.edit.push_action(tint, bytes)
        }))
    }

    fn clear_face_tint(&mut self) -> HostResult {
        Ok(self.edit.push_action(Action::SetFaceTint(None), 0))
    }

    fn show_splat_tint(
        &mut self,
        name: String,
        splats: SplatSet,
        look: Resource<LookDraft>,
    ) -> HostResult {
        let look = match self.table.get(&look)?.look() {
            Ok(look) => look,
            Err(why) => return Ok(Err(why)),
        };
        Ok(self.which(splats)?.and_then(|splats| {
            let bytes = name.len() + crate::edit::state::splats_bytes(&splats);
            let tint = Action::SetSplatTint(name, Some(SplatTint::new(splats, look)));
            self.edit.push_action(tint, bytes)
        }))
    }

    fn clear_splat_tint(&mut self, name: String) -> HostResult {
        let bytes = name.len();
        Ok(self
            .edit
            .push_action(Action::SetSplatTint(name, None), bytes))
    }

    fn set_tool(&mut self, id: Option<String>) -> HostResult {
        if self.seen.cause == Cause::Tool {
            return Ok(Err(
                "`tool-changed` can't be answered with `set-tool`".into()
            ));
        }
        let id = id.map(|id| self.full_id(id));
        Ok(self.app.push(Request::SetTool(id)))
    }

    fn show_panel(&mut self, id: String) -> HostResult {
        let id = self.full_id(id);
        Ok(self.app.push(Request::ShowPanel(id)))
    }

    fn copy_text(&mut self, text: String) -> HostResult {
        if text.chars().count() > MAX_COPIED {
            return Ok(Err(format!("a text over {MAX_COPIED} characters to copy")));
        }
        Ok(self.app.push(Request::CopyText(text)))
    }

    fn pasted(&mut self) -> engine::Result<Option<String>> {
        Ok(self.app.pasted.clone())
    }

    fn set_active_layer(&mut self, layer: u32) -> HostResult {
        let layer = live_layer(layer)?;
        Ok(layer.and_then(|layer| self.app.push(Request::SetActiveLayer(layer))))
    }

    fn set_active_object(&mut self, object: ObjectRef) -> HostResult {
        let object = crate::object::from_wit(&object);
        Ok(object.and_then(|object| self.app.push(Request::SetActiveObject(object))))
    }

    fn move_camera(&mut self, camera_move: String) -> HostResult {
        let request = named(&camera_moves(), &camera_move)
            .ok_or_else(|| format!("no camera move {camera_move:?}"))
            .map(Request::MoveCamera);
        Ok(request.and_then(|request| self.app.push(request)))
    }

    fn view_setting(&mut self, name: String) -> engine::Result<Option<SettingValue>> {
        // The view is told with the document.
        if with_document(|_| ()).is_err() {
            return Ok(None);
        }
        Ok(view::get(&self.app.view(self.seen.view), &name))
    }

    fn focus(&mut self) -> engine::Result<Option<Resource<Focus>>> {
        // The camera is told with the document.
        match self.seen.focus.filter(|_| with_document(|_| ()).is_ok()) {
            Some(focus) => Ok(Some(self.table.push(focus)?)),
            None => Ok(None),
        }
    }

    fn target(&mut self) -> engine::Result<Option<Resource<Target>>> {
        match self.seen.target.filter(|_| with_document(|_| ()).is_ok()) {
            Some(target) => Ok(Some(self.table.push(target)?)),
            None => Ok(None),
        }
    }

    fn set_view_setting(&mut self, name: String, value: SettingValue) -> HostResult {
        let mut to = self.app.view(self.seen.view);
        let set = view::set(&mut to, &name, value);
        Ok(set.and_then(|()| self.app.set_view(name, to)))
    }

    fn shared_setting(&mut self, name: String) -> engine::Result<Option<SettingValue>> {
        // They're told with the document.
        if with_document(|_| ()).is_err() {
            return Ok(None);
        }
        Ok(shared::get(&self.app.shared(self.seen.shared), &name))
    }

    fn set_shared_setting(&mut self, name: String, value: SettingValue) -> HostResult {
        let mut to = self.app.shared(self.seen.shared);
        let set = shared::set(&mut to, &name, value);
        Ok(set.and_then(|()| self.app.set_shared(name, to)))
    }

    fn set_local_axes(&mut self, axes: Option<Quaternion>) -> HostResult {
        let axes = axes.map(rotation_from).transpose();
        Ok(axes.and_then(|axes| self.app.push(Request::SetLocalAxes(axes))))
    }
}

impl State {
    /// `id` as the app knows a tool or panel: the plugin's own by the id it was
    /// added with, which has no slash (`check_item_id`), or any plugin's, whole.
    fn full_id(&self, id: String) -> String {
        if id.contains('/') { id } else { self.own(&id) }
    }
}

/// `editing.commit-transform`: kept with the requests, as the app makes it.
pub(crate) fn commit_transform(
    state: &mut State,
    delta: &[f32],
    label: String,
) -> Result<(), String> {
    state.edit.check_open()?;
    state.edit.check_made("commit-transform")?;
    if state.seen.cause.joins() {
        return Err(concat!(
            "`commit-transform` can't answer an edit: ",
            "`move-selection` and `set-layer-transform` can"
        )
        .into());
    }
    let finite = delta.iter().all(|v| v.is_finite());
    if delta.len() != 16 || !finite {
        return Err("a transform that isn't 16 finite numbers".into());
    }
    let delta = Mat4::from_cols_slice(delta);
    state.app.push(Request::CommitTransform(delta, label))
}

/// Layer `layer` of the lent document, or why it can't be used.
pub(crate) fn live_layer(layer: u32) -> HostResult<usize> {
    with_document(|doc| match doc.layer_facts().get(layer as usize) {
        Some(facts) if !facts.removed => Ok(layer as usize),
        Some(_) => Err(format!("layer {layer} was removed")),
        None => Err(format!("no layer {layer}")),
    })
}

/// The camera moves by name (see `move-camera` in the WIT file).
pub(crate) fn camera_moves() -> Vec<(&'static str, CameraMove)> {
    use CameraMove::{FrameScene, FrameSelection, Look, ToggleProjection};
    [FrameScene, FrameSelection, ToggleProjection]
        .into_iter()
        .chain(StandardView::ALL.map(Look))
        .filter_map(|camera_move| Some((camera_move_name(camera_move)?, camera_move)))
        .collect()
}

/// The name of `camera_move`, for [`camera_moves`], which lists the moves; `None`
/// for one that takes more than a name.
fn camera_move_name(camera_move: CameraMove) -> Option<&'static str> {
    Some(match camera_move {
        CameraMove::FrameScene => "frame-scene",
        CameraMove::FrameSelection => "frame-selection",
        CameraMove::ToggleProjection => "toggle-projection",
        CameraMove::Look(view) => match view {
            StandardView::Front => "look-front",
            StandardView::Back => "look-back",
            StandardView::Left => "look-left",
            StandardView::Right => "look-right",
            StandardView::Top => "look-top",
            StandardView::Bottom => "look-bottom",
        },
        CameraMove::Go(_) => return None,
    })
}

/// Calls `f` with requests allowed. They're kept in the store for
/// [`take`], unless the call fails.
pub(crate) fn allowing<R>(
    store: &mut Store<State>,
    f: impl FnOnce(&mut Store<State>) -> HostResult<R>,
) -> HostResult<R> {
    let state = &mut store.data_mut().app;
    state.open = true;
    state.asked.clear();
    let result = f(store);
    let state = &mut store.data_mut().app;
    state.open = false;
    if !matches!(result, Ok(Ok(_))) {
        state.asked.clear();
    }
    result
}

/// What the last call asked for.
pub(crate) fn take(store: &mut Store<State>) -> Vec<Request> {
    std::mem::take(&mut store.data_mut().app.asked)
}

/// Does what `request` asks, as a compiled-in plugin would.
pub(crate) fn apply(request: Request, ctx: &mut EditorContext<'_>) {
    match request {
        Request::Notify(notice, message) => ctx.notify(notice, message),
        Request::SetTool(id) => ctx.set_tool(id.as_deref()),
        Request::ShowPanel(id) => ctx.show_panel(id),
        Request::CopyText(text) => ctx.copy_text(text),
        Request::SetActiveLayer(layer) => ctx.set_active_layer(layer),
        Request::SetActiveObject(object) => ctx.set_active_object(object),
        Request::MoveCamera(camera_move) => ctx.move_camera(camera_move),
        Request::SetView(changed) => view::show(ctx, &changed),
        Request::SetShared(changed) => shared::apply(ctx, &changed),
        Request::SetLocalAxes(axes) => ctx.set_local_axes(axes),
        Request::CommitTransform(delta, label) => ctx.commit_transform(delta, label),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instance::new_state;

    #[test]
    fn a_tool_or_panel_is_the_plugins_own_unless_its_id_names_another_plugin() {
        let mut state = new_state("trees.wasm", "you.trees", Default::default(), false);
        state.app.open = true;
        for id in [Some("find"), Some("gausswerk.paint/paint"), None] {
            state.set_tool(id.map(str::to_owned)).unwrap().unwrap();
        }
        for id in ["filter", "gausswerk.fill/fill"] {
            state.show_panel(id.into()).unwrap().unwrap();
        }
        let tool = |id: &str| Request::SetTool(Some(id.into()));
        assert_eq!(
            state.app.asked,
            [
                tool("you.trees/find"),
                tool("gausswerk.paint/paint"),
                Request::SetTool(None),
                Request::ShowPanel("you.trees/filter".into()),
                Request::ShowPanel("gausswerk.fill/fill".into()),
            ]
        );
    }
}
