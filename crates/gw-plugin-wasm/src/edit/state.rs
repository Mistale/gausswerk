//! The edits a call asks for, kept in its store until it returns: open only
//! while a call that may edit runs, gathered into steps, and no larger
//! together than the host holds for a plugin.

use std::collections::HashSet;
use std::mem::discriminant;

use gw_plugin_api::gw_core::crop::CropVolume;
use gw_plugin_api::gw_core::lighting::LightingSettings;
use gw_plugin_api::gw_core::mesh::MeshScene;
use gw_plugin_api::gw_core::{
    Edit, Faces, LayerChange, NewLayer, Preview, SelectionMode, SplatCloud, Splats as Which,
};

use crate::bindings::gausswerk::plugin::editing::HostStep;
use crate::engine::{self, HostResult, Resource, Store};
use crate::format::too_large;
use crate::host::{DOCUMENT, Doc as _, State, with_document};
use crate::settings::layer::{LayerSettings, is_setting};
use crate::{Action, Shader, measure};

/// An edit a call asked for, with its undo step's name.
#[derive(Debug, PartialEq)]
pub(crate) struct Labeled {
    pub label: String,
    pub edit: Edit,
    /// The key of the `replace-step` it is: it's made in place of the last one
    /// with it.
    pub replaces: Option<u64>,
    /// It answers an edit, and joins its undo step
    /// ([`gw_plugin_api::gw_core::Named::joins`]).
    pub joins: bool,
}

impl Labeled {
    /// The bytes it holds, as the room for a call's edits counts them.
    fn bytes(&self) -> usize {
        self.label.len() + bytes(&self.edit)
    }
}

/// The bytes `edit`'s lists and text hold.
fn bytes(edit: &Edit) -> usize {
    match edit {
        Edit::Select { splats, .. }
        | Edit::SetStates { splats, .. }
        | Edit::SplitOffSplats { splats } => splats_bytes(splats),
        Edit::SetSplats { splats, values } => {
            let lists = [
                optional(&values.positions),
                optional(&values.scales),
                optional(&values.rotations),
                optional(&values.opacities),
                optional(&values.sh_dc),
                optional(&values.sh_rest),
            ];
            size_of_val(&splats[..]) + lists.iter().sum::<usize>()
        }
        Edit::AddLayer {
            name,
            content,
            settings,
            ..
        } => {
            let content = match content {
                NewLayer::Splats(cloud) => cloud_bytes(cloud),
                NewLayer::Mesh(scene) => scene_bytes(scene),
            };
            name.len() + settings.iter().map(change_bytes).sum::<usize>() + content
        }
        Edit::ChangeLayer { change, .. } => change_bytes(change),
        Edit::AddMeasurement { measurement } | Edit::ChangeMeasurement { measurement, .. } => {
            measure::bytes(measurement)
        }
        Edit::SetLighting { .. } => size_of::<LightingSettings>(),
        Edit::SetPluginData { key, value, .. } => key.len() + value.as_ref().map_or(0, String::len),
        Edit::Paint {
            splats, weights, ..
        } => size_of_val(&splats[..]) + size_of_val(&weights[..]),
        Edit::SelectFaces { faces, .. }
        | Edit::SetFaceStates { faces, .. }
        | Edit::SplitOffFaces { faces } => faces_bytes(faces),
        Edit::PaintFaces { faces, .. } => {
            let paints = faces.iter();
            paints
                .map(|f| size_of_val(&f.weights[..]) + optional(&f.only))
                .sum()
        }
        Edit::MergeSplats {
            splats,
            sizes,
            weights,
            merged,
        } => {
            size_of_val(&splats[..])
                + size_of_val(&sizes[..])
                + size_of_val(&weights[..])
                + cloud_bytes(merged)
        }
        Edit::Deform { lattice } => size_of_val(&lattice.points[..]),
        Edit::Batch(parts) => parts.iter().map(bytes).sum(),
        // The other kinds `editing` makes are a few numbers.
        _ => 0,
    }
}

pub(crate) fn splats_bytes(splats: &Which) -> usize {
    match splats {
        Which::Indices(list) | Which::Mask(list) => size_of_val(&list[..]),
        _ => 0,
    }
}

pub(crate) fn faces_bytes(faces: &Faces) -> usize {
    match faces {
        Faces::Hits(hits) => hits.values().map(|words| size_of_val(&words[..])).sum(),
        _ => 0,
    }
}

fn optional<T>(list: &Option<Vec<T>>) -> usize {
    list.as_ref().map_or(0, |l| size_of_val(&l[..]))
}

fn change_bytes(change: &LayerChange) -> usize {
    match change {
        LayerChange::Name(name) => name.len(),
        LayerChange::Crop(Some(crop)) => crop.volumes.len() * size_of::<CropVolume>(),
        _ => 0,
    }
}

/// Each mesh and texture once, however many use it.
fn scene_bytes(scene: &MeshScene) -> usize {
    let mut counted = HashSet::new();
    let mut bytes = 0;
    for mesh in scene.nodes.iter().filter_map(|n| n.mesh.as_ref()) {
        if !counted.insert(mesh.id) {
            continue;
        }
        for p in &mesh.primitives {
            bytes += size_of_val(&p.positions[..])
                + size_of_val(&p.normals[..])
                + p.uvs.iter().map(optional).sum::<usize>()
                + optional(&p.colors)
                + size_of_val(&p.indices[..]);
            for (used, _) in p.material.textures() {
                if counted.insert(used.texture.id) {
                    bytes += used.texture.pixels.len();
                }
            }
        }
    }
    bytes
}

fn cloud_bytes(cloud: &SplatCloud) -> usize {
    // Its floats: 14 a splat before the higher SH.
    (cloud.len() * 14 + cloud.sh_rest.value_count()) * size_of::<f32>()
}

/// The host's side of a `step` handle: which step it opened. Public
/// because the bindings name it in their public types.
#[expect(unreachable_pub, reason = "`bindgen!` re-exports it with `pub use`")]
pub struct Step {
    pub(super) id: u64,
}

/// The step open in the call under way: its edits are `edits[start..]`.
struct OpenStep {
    id: u64,
    start: usize,
    kind: StepKind,
}

/// Why a `replace-step` or a preview refuses more.
pub(crate) const EDITS_OR_FILTER: &str =
    "a `replace-step` or a preview holds edits or one `select-by-filter`";

/// What a preview shows: that of a tool's or panel's last call that opened one.
#[derive(Debug, PartialEq)]
pub(crate) struct Shown {
    pub what: What,
    /// The key of the `replace-preview` it is: the last step made with it is
    /// taken back.
    pub replaces: Option<u64>,
}

#[derive(Debug, PartialEq)]
pub(crate) enum What {
    Edits(Vec<Edit>),
    Filter(ShownFilter),
}

/// A `select-by-filter` previewed.
#[derive(Debug, PartialEq)]
pub(crate) struct ShownFilter {
    pub shader: Shader,
    pub mode: SelectionMode,
    pub label: String,
}

/// What becomes of a step's edits when it closes.
enum StepKind {
    /// They're one edit, with this label.
    Made(String),
    /// They're one edit, in place of the last one with this key.
    Replacing {
        key: u64,
        label: String,
        /// The `select-by-filter` that is the step instead: where it is among
        /// the actions, and the bytes it holds.
        filter: Option<(usize, usize)>,
    },
    /// They're the preview.
    Shown {
        /// The key of the step it's shown in place of.
        replaces: Option<u64>,
        /// The `select-by-filter` that is the preview instead, and the bytes
        /// it holds.
        filter: Option<(ShownFilter, usize)>,
    },
}

/// A store's part in edits.
pub(crate) struct EditState {
    /// A call that may edit is running.
    open: bool,
    /// One that may only change how the scene is shown is running, and why
    /// it can't edit.
    shows_only: Option<&'static str>,
    /// The call is a command's run, which may have no app to do anything but
    /// edits: its GPU work fails.
    pub(crate) document_only: bool,
    /// What the call edits joins the last undo step.
    joins: bool,
    pub(super) edits: Vec<Labeled>,
    /// The GPU work and status asked for, in order: done once the edits
    /// are made.
    actions: Vec<Action>,
    step: Option<OpenStep>,
    /// The call is one of a tool's or panel's that may open a preview; set
    /// with what it's lent (`crate::instance`'s `lending`).
    pub(crate) may_preview: bool,
    /// What the call's last preview shows, if it opened one.
    pub(super) preview: Option<Shown>,
    /// Steps opened so far, which numbers the next.
    steps: u64,
    /// Splats the call's `add-layer`s add: indices up to the lent
    /// document's splats and these name splats.
    added: usize,
    /// Bytes the edits hold, and how many they may.
    held: usize,
    room: usize,
}

impl EditState {
    pub(crate) fn new(room: usize) -> Self {
        Self {
            open: false,
            shows_only: None,
            document_only: false,
            joins: false,
            edits: Vec::new(),
            actions: Vec::new(),
            step: None,
            may_preview: false,
            preview: None,
            steps: 0,
            added: 0,
            held: 0,
            room,
        }
    }

    /// One as in a call that may edit.
    #[cfg(test)]
    pub(super) fn open_with(room: usize) -> Self {
        Self {
            open: true,
            ..Self::new(room)
        }
    }

    /// Keeps `edit`, if its values are right ([`Edit::check`]): the plugin
    /// hears what's wrong from the call that asked, rather than the user once
    /// the edit is made.
    pub(super) fn push(&mut self, label: String, edit: Edit) -> Result<(), String> {
        self.check_open()?;
        edit.check().map_err(|e| e.to_string())?;
        if self.previewing() {
            check_shown(&edit)?;
        }
        if let Some(OpenStep {
            kind:
                StepKind::Replacing {
                    filter: Some(_), ..
                }
                | StepKind::Shown {
                    filter: Some(_), ..
                },
            ..
        }) = &self.step
        {
            return Err(EDITS_OR_FILTER.into());
        }
        let edit = Labeled {
            label,
            edit,
            replaces: None,
            joins: self.joins,
        };
        self.hold(edit.bytes())?;
        if let Edit::AddLayer {
            content: NewLayer::Splats(cloud),
            ..
        } = &edit.edit
        {
            self.added += cloud.len();
        }
        self.edits.push(edit);
        Ok(())
    }

    /// Keeps `action`, which holds `bytes`.
    pub(crate) fn push_action(&mut self, action: Action, bytes: usize) -> Result<(), String> {
        if !(self.shows_only.is_some() && action.only_shows()) {
            self.check_open()?;
        }
        if self.document_only && !matches!(action, Action::Status(_) | Action::Warn(_)) {
            return Err("a command's run can't use the GPU or change what's shown".into());
        }
        self.hold(bytes)?;
        self.actions.push(action);
        Ok(())
    }

    /// Keeps a `select-by-filter`, which is the open step if that's a
    /// `replace-step`, with its label, or a preview.
    pub(super) fn push_filter(
        &mut self,
        shader: Shader,
        mode: SelectionMode,
        mut label: String,
    ) -> Result<(), String> {
        if self.previewing() {
            return self.show_filter(ShownFilter {
                shader,
                mode,
                label,
            });
        }
        let mut replaces = None;
        if let Some(step) = &self.step
            && let StepKind::Replacing {
                key,
                label: of_step,
                filter,
            } = &step.kind
        {
            if filter.is_some() || self.edits.len() > step.start {
                return Err(EDITS_OR_FILTER.into());
            }
            label.clone_from(of_step);
            replaces = Some(*key);
        }
        let at = self.actions.len();
        let bytes = shader.source.len() + label.len();
        let action = Action::SelectByFilter {
            shader,
            mode,
            label,
            replaces,
            joins: self.joins,
        };
        self.push_action(action, bytes)?;
        if let Some(OpenStep {
            kind: StepKind::Replacing { filter, .. },
            ..
        }) = &mut self.step
        {
            *filter = Some((at, bytes));
        }
        Ok(())
    }

    /// Makes `filter` the open preview.
    fn show_filter(&mut self, shown: ShownFilter) -> Result<(), String> {
        let bytes = shown.shader.source.len() + shown.label.len();
        let edits = self.edits.len();
        let Some(OpenStep {
            start,
            kind: StepKind::Shown { filter, .. },
            ..
        }) = &mut self.step
        else {
            return Ok(());
        };
        if filter.is_some() || edits > *start {
            return Err(EDITS_OR_FILTER.into());
        }
        // Not `hold`, which would borrow all of `self` while `filter` is.
        if self.held + bytes > self.room {
            return Err(too_large(self.room));
        }
        self.held += bytes;
        *filter = Some((shown, bytes));
        Ok(())
    }

    /// Counts `bytes` more, if there's room for them.
    fn hold(&mut self, bytes: usize) -> Result<(), String> {
        if self.held + bytes > self.room {
            return Err(too_large(self.room));
        }
        self.held += bytes;
        Ok(())
    }

    pub(crate) fn check_open(&self) -> Result<(), String> {
        if self.open {
            return Ok(());
        }
        if let Some(why) = self.shows_only {
            return Err(why.into());
        }
        Err(concat!(
            "edits can only be made during ",
            crate::asking_calls!(),
            ", ",
            crate::tool_calls!(),
            ", `hits`, `run-job` and `commands.run`"
        )
        .into())
    }

    /// Opens a step named `label`: the edits from here on are one.
    pub(super) fn open_step(&mut self, label: String) -> Result<u64, String> {
        self.open(StepKind::Made(label))
    }

    #[cfg(test)]
    pub(super) fn actions(&self) -> &[Action] {
        &self.actions
    }

    /// Opens a step as [`Self::open_step`], in place of the last one with
    /// `key`.
    pub(super) fn replace_step(&mut self, key: u64, label: String) -> Result<u64, String> {
        if self.joins {
            return Err("a `replace-step` can't answer an edit, whose step edits join".into());
        }
        self.open(StepKind::Replacing {
            key,
            label,
            filter: None,
        })
    }

    /// Opens a preview: the edits from here on are shown, not made; with
    /// `replaces`, in place of the last step with that key.
    pub(super) fn open_preview(&mut self, replaces: Option<u64>) -> Result<u64, String> {
        self.check_open()?;
        if !self.may_preview {
            return Err(concat!(
                "a preview can only be opened during a panel's `update` or `handle-moved`, ",
                "a tool's `input`, `picked`, `gizmo-moved`, `command` or `set-option`, ",
                "or `answered` for what one of these asked"
            )
            .into());
        }
        self.open(StepKind::Shown {
            replaces,
            filter: None,
        })
    }

    /// Whether the open step is a preview.
    fn previewing(&self) -> bool {
        matches!(&self.step, Some(step) if matches!(step.kind, StepKind::Shown { .. }))
    }

    /// `Err` while a preview or a `replace-step` is open, for `what`, which the
    /// app does itself and so can't show or replace a step with.
    pub(crate) fn check_made(&self, what: &str) -> Result<(), String> {
        match self.step.as_ref().map(|step| &step.kind) {
            Some(StepKind::Shown { .. }) => Err(format!("`{what}` can't be previewed")),
            Some(StepKind::Replacing { .. }) => {
                Err(format!("`{what}` can't be in a `replace-step`"))
            }
            Some(StepKind::Made(_)) | None => Ok(()),
        }
    }

    fn open(&mut self, kind: StepKind) -> Result<u64, String> {
        self.check_open()?;
        if self.step.is_some() {
            return Err("a step is open already: steps don't nest".into());
        }
        self.steps += 1;
        self.step = Some(OpenStep {
            id: self.steps,
            start: self.edits.len(),
            kind,
        });
        Ok(self.steps)
    }

    /// Makes the open step's edits one, named its label, or the preview,
    /// and closes it.
    pub(super) fn close_step(&mut self) {
        let Some(step) = self.step.take() else {
            return;
        };
        let parts: Vec<Edit> = self.edits.drain(step.start..).map(|e| e.edit).collect();
        let (label, replaces) = match step.kind {
            StepKind::Made(label) => (label, None),
            // The filter, among the actions, has its key.
            StepKind::Replacing {
                filter: Some(_), ..
            } => return,
            StepKind::Replacing { key, label, .. } => (label, Some(key)),
            StepKind::Shown { replaces, filter } => {
                let what = match filter {
                    Some((filter, _)) => What::Filter(filter),
                    None => What::Edits(parts),
                };
                self.preview = Some(Shown { what, replaces });
                return;
            }
        };
        let edit = match <[Edit; 1]>::try_from(parts) {
            Ok([one]) => one,
            Err(parts) if parts.is_empty() && replaces.is_none() => return,
            // Without parts, it takes back what it replaces.
            Err(parts) => Edit::Batch(parts),
        };
        self.edits.push(Labeled {
            label,
            edit,
            replaces,
            joins: self.joins,
        });
    }

    /// Takes back step `id`'s edits and closes it, if it's the one open.
    pub(super) fn cancel_step(&mut self, id: u64) -> Result<(), String> {
        match &self.step {
            Some(step) if step.id == id => {
                match step.kind {
                    StepKind::Replacing {
                        filter: Some((at, bytes)),
                        ..
                    } => {
                        self.actions.remove(at);
                        self.held -= bytes;
                    }
                    StepKind::Shown {
                        filter: Some((_, bytes)),
                        ..
                    } => self.held -= bytes,
                    _ => {}
                }
                let taken_back = self.edits.drain(step.start..);
                self.held -= taken_back.map(|e| e.bytes()).sum::<usize>();
                self.added = added(&self.edits);
                self.step = None;
                Ok(())
            }
            _ => Err("the step is closed".into()),
        }
    }

    /// How many splats the call's edits may name.
    pub(super) fn splats(&self) -> engine::Result<usize> {
        Ok(with_document(|doc| doc.splats().len())? + self.added)
    }

    /// The lighting as the call's edits leave it: its last `set-setting`'s,
    /// else the lent document's.
    pub(super) fn lighting(&self) -> engine::Result<LightingSettings> {
        let set = flat(&self.edits).into_iter().rev().find_map(|e| match e {
            Edit::SetLighting { lighting } => Some(lighting.clone()),
            _ => None,
        });
        match set {
            Some(lighting) => Ok(lighting),
            None => with_document(|doc| doc.lighting().clone()),
        }
    }

    /// Keeps `lighting`: in the last edit if that sets the lighting with
    /// `label` too (and is in the open step, if one is), so that settings
    /// in a row are one undo step.
    pub(super) fn push_lighting(
        &mut self,
        label: String,
        lighting: LightingSettings,
    ) -> Result<(), String> {
        let start = self.step.as_ref().map_or(0, |s| s.start);
        if self.open
            && self.edits.len() > start
            && let Some(Labeled {
                label: last,
                edit: Edit::SetLighting { lighting: kept },
                ..
            }) = self.edits.last_mut()
            && *last == label
        {
            *kept = lighting;
            return Ok(());
        }
        self.push(label, Edit::SetLighting { lighting })
    }

    /// Layer `layer`'s settings as the call's edits leave them, and whether
    /// it holds meshes. The lent document has the layer.
    pub(super) fn layer_settings(&self, layer: usize) -> engine::Result<(LayerSettings, bool)> {
        let facts = with_document(|doc| doc.layer_facts().into_iter().nth(layer))?;
        let facts = facts.ok_or_else(|| engine::format_err!("no layer {layer}"))?;
        let mut settings = facts.settings;
        for edit in flat(&self.edits) {
            if let Edit::ChangeLayer { layer: of, change } = edit
                && *of == layer
            {
                settings.make(change);
            }
        }
        Ok((settings, facts.meshes))
    }

    /// Keeps `change`, a setting's, of layer `layer`: with the last edit if
    /// that's layers' settings with `label` too (and in the open step, if
    /// one is), so that settings in a row are one undo step.
    pub(super) fn push_layer_setting(
        &mut self,
        label: String,
        layer: usize,
        change: LayerChange,
    ) -> Result<(), String> {
        let edit = Edit::ChangeLayer { layer, change };
        let start = self.step.as_ref().map_or(0, |s| s.start);
        if self.open
            && self.edits.len() > start
            && let Some(last) = self.edits.last_mut()
            && last.label == label
            && sets_layers(&last.edit)
        {
            edit.check().map_err(|e| e.to_string())?;
            let kept = std::mem::replace(&mut last.edit, Edit::Batch(Vec::new()));
            last.edit = with_setting(kept, edit);
            return Ok(());
        }
        self.push(label, edit)
    }

    /// Measurement `index`, if the scene has it once the call's edits
    /// before are made.
    pub(super) fn measurement(&self, index: u32) -> HostResult<usize> {
        let kept = with_document(|doc| doc.measurements().len())?;
        let count = flat(&self.edits).into_iter().fold(kept, |n, e| match e {
            Edit::AddMeasurement { .. } => n + 1,
            Edit::RemoveMeasurement { .. } => n.saturating_sub(1),
            _ => n,
        });
        let index = index as usize;
        Ok((index < count)
            .then_some(index)
            .ok_or_else(|| format!("no measurement {index}")))
    }
}

impl HostStep for State {
    fn cancel(&mut self, step: Resource<Step>) -> HostResult {
        let id = self.table.get(&step)?.id;
        Ok(self.edit.cancel_step(id))
    }

    // Dropping the handle closes its step, if it's still open.
    fn drop(&mut self, step: Resource<Step>) -> engine::Result<()> {
        let id = self.table.delete(step)?.id;
        if self.edit.step.as_ref().is_some_and(|s| s.id == id) {
            self.edit.close_step();
        }
        Ok(())
    }
}

/// Calls `f` (one of [`crate::asking_calls`] or [`crate::tool_calls`], a
/// tool's `hits`, `run-job` or `commands.run`) with edits allowed.
/// They're kept in the store for [`take`], unless the call fails. What had
/// the call made may keep it from editing ([`crate::cause`]).
pub(crate) fn allowing<R>(
    store: &mut Store<State>,
    f: impl FnOnce(&mut Store<State>) -> HostResult<R>,
) -> HostResult<R> {
    let why_not = store.data().seen.cause.why_no_edits();
    keeping(store, why_not, f)
}

/// Calls `f`, a view-only menu item's, with what it says and the splats'
/// colors kept for [`take_actions`], unless it fails. Edits fail.
pub(crate) fn allowing_shows<R>(
    store: &mut Store<State>,
    f: impl FnOnce(&mut Store<State>) -> HostResult<R>,
) -> HostResult<R> {
    let why = "a view-only menu item (`set-view-only`) can't edit";
    keeping(store, Some(why), f)
}

/// Calls `f` with nothing asked for yet, and keeps what it asks for: edits
/// unless it `shows_only`, for the reason that gives, then only what shows.
fn keeping<R>(
    store: &mut Store<State>,
    shows_only: Option<&'static str>,
    f: impl FnOnce(&mut Store<State>) -> HostResult<R>,
) -> HostResult<R> {
    let joins = store.data().seen.cause.joins();
    let state = &mut store.data_mut().edit;
    (state.open, state.shows_only) = (shows_only.is_none(), shows_only);
    state.joins = joins;
    state.edits.clear();
    state.actions.clear();
    state.preview = None;
    state.step = None;
    state.held = 0;
    state.added = 0;
    let result = f(store);
    let state = &mut store.data_mut().edit;
    // A step still open closes with its call.
    state.close_step();
    (state.open, state.shows_only, state.joins) = (false, None, false);
    if !matches!(result, Ok(Ok(_))) {
        state.edits.clear();
        state.actions.clear();
        state.preview = None;
    }
    result
}

/// The GPU work and status the last call asked for.
pub(crate) fn take_actions(store: &mut Store<State>) -> Vec<Action> {
    std::mem::take(&mut store.data_mut().edit.actions)
}

/// What the last call's preview shows: none if it opened none, which
/// leaves the one before.
pub(crate) fn take_preview(store: &mut Store<State>) -> Option<Shown> {
    store.data_mut().edit.preview.take()
}

/// The edits the last call asked for.
pub(crate) fn take(store: &mut Store<State>) -> Vec<Labeled> {
    let state = &mut store.data_mut().edit;
    state.held = 0;
    state.added = 0;
    std::mem::take(&mut state.edits)
}

/// `Err` if the lent document can't be shown with `edit` made.
fn check_shown(edit: &Edit) -> Result<(), String> {
    if !DOCUMENT.is_set() {
        return Err("the document is only lent during a call".into());
    }
    DOCUMENT
        .with(|doc| Preview::default().add(doc, edit.clone()))
        .map_err(|e| e.to_string())
}

/// `edit` is layers' settings alone, one or several.
fn sets_layers(edit: &Edit) -> bool {
    match edit {
        Edit::ChangeLayer { change, .. } => is_setting(change),
        Edit::Batch(parts) => parts.iter().all(sets_layers),
        _ => false,
    }
}

/// `kept`, layers' settings, with `edit` after them, or in place of the
/// change it has of the same part of the same layer: a change holds its
/// whole part.
fn with_setting(kept: Edit, edit: Edit) -> Edit {
    let mut parts = match kept {
        Edit::Batch(parts) => parts,
        one => vec![one],
    };
    let same = |a: &Edit, b: &Edit| match (a, b) {
        (
            Edit::ChangeLayer { layer, change },
            Edit::ChangeLayer {
                layer: of,
                change: to,
            },
        ) => layer == of && discriminant(change) == discriminant(to),
        _ => false,
    };
    match parts.iter().position(|part| same(part, &edit)) {
        Some(_) if parts.len() == 1 => return edit,
        Some(i) => parts[i] = edit,
        None => parts.push(edit),
    }
    Edit::Batch(parts)
}

/// How many splats `edits` add.
pub(crate) fn added(edits: &[Labeled]) -> usize {
    let added = |e: &Edit| match e {
        Edit::AddLayer {
            content: NewLayer::Splats(cloud),
            ..
        } => cloud.len(),
        _ => 0,
    };
    flat(edits).into_iter().map(added).sum()
}

/// `edits`, with a step's batch as its parts, in order.
fn flat(edits: &[Labeled]) -> Vec<&Edit> {
    // `'a` ties the edits gathered to the one they're borrowed from.
    fn gather<'a>(edit: &'a Edit, into: &mut Vec<&'a Edit>) {
        match edit {
            Edit::Batch(parts) => parts.iter().for_each(|p| gather(p, into)),
            edit => into.push(edit),
        }
    }
    let mut all = Vec::new();
    edits.iter().for_each(|e| gather(&e.edit, &mut all));
    all
}
