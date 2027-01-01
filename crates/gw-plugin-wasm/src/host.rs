//! What a plugin's store holds, and the functions the plugin may call back
//! into: the `host` interface of `wit/gausswerk.wit`.

mod meshes;

use gw_plugin_api::glam;
use gw_plugin_api::gw_core::bits::words_where;
use gw_plugin_api::gw_core::crop::Crop;
use gw_plugin_api::gw_core::encoding::{sh_dc_to_rgb, sigmoid};
use gw_plugin_api::gw_core::faces::PlacedPrimitive;
use gw_plugin_api::gw_core::mesh::MeshScene;
use gw_plugin_api::gw_core::plugin_data::PluginData;
use gw_plugin_api::gw_core::primitive::SelectionSample;
use gw_plugin_api::gw_core::{Base, LayerContent, Snapshot, SplatState};
#[cfg(not(wcmp))]
use wasmtime::StoreLimits;

pub(crate) use self::meshes::{Flags, number_of, numbered, placed, primitive_of};
use crate::bindings::gausswerk::plugin::host::{
    FaceState, Host, HostAppEvent, HostDocument, HostLayer, LayerKind, SettingValue,
    SplatState as States,
};
use crate::bindings::gausswerk::plugin::types::ObjectRef;
use crate::edit::EditState;
use crate::edit::crop::CropVolumeCopy;
use crate::engine;
use crate::engine::{Resource, ResourceTable, format_err};
use crate::files::Files;
use crate::format::FileState;
use crate::job::JobState;
use crate::measure::MeasurementCopy;
use crate::mesh::scene::Catalog;
use crate::room::Room;
use crate::seen::Seen;
use crate::settings::layer::LayerSettings;
use crate::tool::ToolState;

// The document lent to the plugin while one of its functions runs.
//
// A `Store<T>` must own its data (`T: 'static`), so it can't hold a borrowed
// document. Instead the call is made inside `DOCUMENT.set(doc, ..)`, which
// lends the reference to this thread until the closure returns; the host
// functions below, which run on the same thread during the call, read it with
// `DOCUMENT.with`. Outside a call there is no document, and the borrow checker
// still sees the reference end with `set`.
//
// It's a `Snapshot`: each call and job lends the one it took.
scoped_tls::scoped_thread_local!(pub(crate) static DOCUMENT: Snapshot);

/// The document lent to a call, with what the app says about the scene
/// besides.
#[derive(Clone)]
pub(crate) struct Lent {
    pub doc: Snapshot,
    pub seen: Seen,
}

/// What a plugin reads of the document lent to it, beyond what a
/// [`Snapshot`] says itself.
pub(crate) trait Doc {
    /// See [`revision`].
    fn tag(&self) -> u64;
    /// Splat `i`'s state flags, as [`SplatState::bits`].
    fn state_bits(&self, i: usize) -> u8;
    fn layer_facts(&self) -> Vec<LayerFacts>;
    /// The scene's plugin data (`None`), or layer `layer`'s.
    fn plugin_data_of(&self, layer: Option<usize>) -> Option<&PluginData>;
    /// Layer `layer`'s scene, if it holds meshes.
    fn mesh_scene(&self, layer: usize) -> Option<MeshScene>;
    /// How many nodes layer `layer`'s scene has, if it holds meshes.
    fn node_count(&self, layer: usize) -> Option<usize>;
    fn face_flags(&self, key: &PlacedPrimitive) -> Flags<'_>;
}

/// What a plugin reads of a layer besides its transform.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LayerFacts {
    pub name: String,
    pub meshes: bool,
    pub visible: bool,
    pub removed: bool,
    pub crop: Option<Crop>,
    pub settings: LayerSettings,
    pub plugin_data: PluginData,
}

impl Doc for Snapshot {
    fn tag(&self) -> u64 {
        revision(self)
    }

    fn state_bits(&self, i: usize) -> u8 {
        self.states()[i].bits()
    }

    fn layer_facts(&self) -> Vec<LayerFacts> {
        self.layers()
            .iter()
            .map(|l| LayerFacts {
                name: l.name.clone(),
                meshes: matches!(l.content, LayerContent::Mesh(_)),
                visible: l.visible,
                removed: l.removed,
                crop: l.crop.clone(),
                settings: LayerSettings::of(l),
                plugin_data: l.plugin_data.clone(),
            })
            .collect()
    }

    fn plugin_data_of(&self, layer: Option<usize>) -> Option<&PluginData> {
        match layer {
            None => Some(self.plugin_data()),
            Some(l) => self.layers().get(l).map(|l| &l.plugin_data),
        }
    }

    fn mesh_scene(&self, layer: usize) -> Option<MeshScene> {
        meshes::scene_of(self, layer).cloned()
    }

    fn node_count(&self, layer: usize) -> Option<usize> {
        Some(meshes::scene_of(self, layer)?.nodes.len())
    }

    fn face_flags(&self, key: &PlacedPrimitive) -> Flags<'_> {
        Flags::of(self, key)
    }
}

/// The host's side of a `document` handle. Plugins only ever get borrowed
/// handles (`borrow<document>`), which name whatever [`DOCUMENT`] is lent.
#[expect(unreachable_pub, reason = "`bindgen!` re-exports it with `pub use`")]
pub struct LentDocument;

/// A plugin's store data: everything its calls into the host can reach.
pub(crate) struct State {
    /// The plugin's file name, to tag its log lines.
    pub name: String,
    /// The plugin's id ([`crate::Manifest::id`]).
    pub id: String,
    /// Its stderr, logged a line at a time (`wasi.rs` writes it).
    pub stderr: crate::stderr::StderrLines,
    pub table: ResourceTable,
    /// The memory limit; on wcmp it's written into the component instead
    /// (`memory.rs`).
    #[cfg(not(wcmp))]
    pub limits: StoreLimits,
    /// What a format's call reads into or writes (see `format.rs`).
    pub file: FileState,
    /// The room for the splats and the scenes of meshes it builds.
    pub builders: Room,
    /// The files a mesh format's read may fetch (see `files.rs`).
    pub files: Files,
    /// A job asked for, or the one running (see `job.rs`).
    pub job: JobState,
    /// The edits asked for in this call (see `edit.rs`).
    pub edit: EditState,
    /// The picks and preview a tool asked for in this call (see `tool.rs`).
    pub tool: ToolState,
    /// What the call asked of the app (see `app_control.rs`).
    pub app: crate::app_control::AppState,
    /// The GPU work a panel's call asked for, and the answer lent to
    /// `answered` (see `requests.rs`).
    pub requests: crate::requests::RequestState,
    /// What `register` adds, and the changes made through its handles
    /// since (see `registry.rs`).
    pub registry: crate::registry::Registering,
    /// The widgets a view draws, the event lent, the pictures kept (see
    /// `widget.rs`).
    pub ui: crate::widget::Building,
    /// The camera, input and painter lent (see `viewport.rs`).
    pub view: crate::viewport::Lent,
    /// How many of the picked files the plugin has open (see `files.rs`).
    pub open_files: usize,
    /// The app event lent to `on-event`.
    pub event: Option<(String, Option<String>)>,
    /// What the app says about the scene during the call (see [`Lent`]).
    pub seen: Seen,
}

/// The host's side of a `layer` handle: its layer's index in the lent
/// document, valid as long as the document is.
#[expect(unreachable_pub, reason = "`bindgen!` re-exports it with `pub use`")]
pub struct LentLayer;

/// The host's side of an `app-event` handle: plugins only get the borrowed
/// one lent to `on-event`, which names [`State::event`].
#[expect(unreachable_pub, reason = "`bindgen!` re-exports it with `pub use`")]
pub struct LentAppEvent;

// The web's page may drop what a worker's store holds (`guard.rs`), so it has
// to be fit for another thread. Checked here, natively: wasmtime's table takes
// only what's `Send`, and wcmp's doesn't say.
#[cfg(not(wcmp))]
const _: () = {
    const fn sent<T: Send>() {}
    sent::<State>();
};

impl State {
    /// The full id of what `id` names within the plugin: a tool, or a key
    /// of its data in the document. Others' names start with their ids, so
    /// no two plugins' meet.
    pub(crate) fn own(&self, id: &str) -> String {
        format!("{}/{id}", self.id)
    }

    fn app_event(&self) -> engine::Result<&(String, Option<String>)> {
        self.event
            .as_ref()
            .ok_or_else(|| format_err!("an `app-event` is only lent during `on-event`"))
    }
}

/// `f` with layer `layer`'s facts and index in the lent document.
fn with_layer<R>(
    layer: &Resource<LentLayer>,
    f: impl FnOnce(&Snapshot, LayerFacts, usize) -> R,
) -> engine::Result<R> {
    let i = layer.rep() as usize;
    with_document(|doc| {
        let facts = doc.layer_facts().into_iter().nth(i);
        facts.map(|facts| f(doc, facts, i))
    })?
    .ok_or_else(|| format_err!("no layer {i}"))
}

impl HostLayer for State {
    fn name(&mut self, layer: Resource<LentLayer>) -> engine::Result<String> {
        with_layer(&layer, |_, facts, _| facts.name)
    }

    fn kind(&mut self, layer: Resource<LentLayer>) -> engine::Result<LayerKind> {
        with_layer(&layer, |_, facts, _| match facts.meshes {
            true => LayerKind::Meshes,
            false => LayerKind::Splats,
        })
    }

    fn kind_name(&mut self, layer: Resource<LentLayer>) -> engine::Result<String> {
        let name = with_layer(&layer, |_, facts, _| layer_kind_name(facts.meshes))?;
        Ok(name.into())
    }

    fn visible(&mut self, layer: Resource<LentLayer>) -> engine::Result<bool> {
        with_layer(&layer, |_, facts, _| facts.visible)
    }

    fn removed(&mut self, layer: Resource<LentLayer>) -> engine::Result<bool> {
        with_layer(&layer, |_, facts, _| facts.removed)
    }

    fn transform(&mut self, layer: Resource<LentLayer>) -> engine::Result<Vec<f32>> {
        with_layer(&layer, |doc, _, i| {
            doc.layer_matrix(i).to_cols_array().to_vec()
        })
    }

    fn cropped(&mut self, layer: Resource<LentLayer>) -> engine::Result<bool> {
        with_layer(&layer, |_, facts, _| facts.crop.is_some_and(|c| c.is_on()))
    }

    fn crop(
        &mut self,
        layer: Resource<LentLayer>,
    ) -> engine::Result<Vec<Resource<CropVolumeCopy>>> {
        let crop = with_layer(&layer, |_, facts, _| facts.crop)?;
        let volumes = crop.into_iter().flat_map(|c| c.volumes);
        volumes
            .map(|v| Ok(self.table.push(CropVolumeCopy(v))?))
            .collect()
    }

    fn setting(
        &mut self,
        layer: Resource<LentLayer>,
        name: String,
    ) -> engine::Result<Option<SettingValue>> {
        with_layer(&layer, |_, facts, _| {
            crate::settings::layer::get(&facts.settings, facts.meshes, &name)
        })
    }

    fn meshes(&mut self, layer: Resource<LentLayer>) -> engine::Result<Option<Resource<Catalog>>> {
        if !self.job.reads().meshes {
            return Ok(None);
        }
        let Some(scene) = with_layer(&layer, |doc, _, i| doc.mesh_scene(i))? else {
            return Ok(None);
        };
        Ok(Some(self.table.push(Catalog::new(&scene))?))
    }

    // A layer handle names a layer of the lent document: nothing to free.
    fn drop(&mut self, _: Resource<LentLayer>) -> engine::Result<()> {
        Ok(())
    }
}

impl HostAppEvent for State {
    fn kind(&mut self, _: Resource<LentAppEvent>) -> engine::Result<String> {
        Ok(self.app_event()?.0.clone())
    }

    fn name(&mut self, _: Resource<LentAppEvent>) -> engine::Result<Option<String>> {
        Ok(self.app_event()?.1.clone())
    }

    fn drop(&mut self, _: Resource<LentAppEvent>) -> engine::Result<()> {
        Ok(())
    }
}

/// `f` with the lent document, or a trap if there is none (a handle used
/// outside the call it was lent for).
pub(crate) fn with_document<R>(f: impl FnOnce(&Snapshot) -> R) -> engine::Result<R> {
    #[cfg(target_arch = "wasm32")]
    crate::calls::worker::wanted()?;
    if DOCUMENT.is_set() {
        return Ok(DOCUMENT.with(|doc| f(doc)));
    }
    Err(format_err!("the document is only lent during a call"))
}

/// The lent document as it is, which the call's edits are made against.
pub(crate) fn base() -> engine::Result<Base> {
    if DOCUMENT.is_set() {
        return Ok(DOCUMENT.with(Base::of));
    }
    Err(format_err!("the document is only lent during a call"))
}

/// One number for a state of the document: its id (a small counter, one
/// per document opened) in the top bits, so it also changes with the file.
pub(crate) fn revision(doc: &Snapshot) -> u64 {
    (doc.id().0 << 40) ^ doc.revision()
}

/// `start..start + count`, clamped to `len`.
pub(crate) fn span(start: u32, count: u32, len: usize) -> std::ops::Range<usize> {
    let start = (start as usize).min(len);
    start..start.saturating_add(count as usize).min(len)
}

/// Which of `span` are `on`: bit `k % 32` of word `k / 32` for its `k`th.
fn mask(span: std::ops::Range<usize>, on: impl Fn(usize) -> bool) -> Vec<u32> {
    words_where(span.len(), |k| on(span.start + k))
}

impl Host for State {
    fn log(&mut self, message: String) -> engine::Result<()> {
        log::info!("[{}] {message}", self.name);
        Ok(())
    }
}

impl HostDocument for State {
    fn splat_count(&mut self, _: Resource<LentDocument>) -> engine::Result<u32> {
        with_document(|doc| doc.splats().len() as u32)
    }

    fn positions(
        &mut self,
        _: Resource<LentDocument>,
        start: u32,
        count: u32,
    ) -> engine::Result<Vec<f32>> {
        with_document(|doc| {
            let positions = &doc.splats().positions;
            positions
                .copy_of(span(start, count, positions.len()))
                .into_flattened()
        })
    }

    fn sample_selection(
        &mut self,
        _: Resource<LentDocument>,
        count: u32,
        seed: u64,
    ) -> engine::Result<Option<Resource<SelectionSample>>> {
        let count = count.min(crate::sample::MAX_POINTS) as usize;
        let sample = with_document(|doc| SelectionSample::new(doc, count, seed))?;
        Ok(sample.map(|sample| self.table.push(sample)).transpose()?)
    }

    fn world_positions(
        &mut self,
        _: Resource<LentDocument>,
        start: u32,
        count: u32,
    ) -> engine::Result<Vec<f32>> {
        with_document(|doc| {
            let positions = &doc.splats().positions;
            let span = span(start, count, positions.len());
            // Splats come in runs of one layer: its matrix is kept until the
            // layer changes.
            let mut layer = None;
            let mut matrix = glam::Mat4::IDENTITY;
            let mut out = Vec::with_capacity(span.len() * 3);
            for i in span {
                let l = doc.layer_of()[i] as usize;
                if layer != Some(l) {
                    layer = Some(l);
                    matrix = doc.layer_matrix(l);
                }
                let p = matrix.transform_point3(positions[i].into());
                out.extend(p.to_array());
            }
            out
        })
    }

    fn opacities(
        &mut self,
        _: Resource<LentDocument>,
        start: u32,
        count: u32,
    ) -> engine::Result<Vec<f32>> {
        with_document(|doc| {
            let opacities = &doc.splats().opacities;
            opacities.copy_of(span(start, count, opacities.len()))
        })
    }

    fn colors(
        &mut self,
        _: Resource<LentDocument>,
        start: u32,
        count: u32,
    ) -> engine::Result<Vec<f32>> {
        with_document(|doc| {
            let dc = &doc.splats().sh_dc;
            dc.copy_of(span(start, count, dc.len())).into_flattened()
        })
    }

    fn shown_opacities(
        &mut self,
        _: Resource<LentDocument>,
        start: u32,
        count: u32,
    ) -> engine::Result<Vec<f32>> {
        with_document(|doc| {
            let layers = looks(doc);
            let opacities = &doc.splats().opacities;
            span(start, count, opacities.len())
                .map(|i| sigmoid(opacities[i]) * layers[doc.layer_of()[i] as usize].1)
                .collect()
        })
    }

    fn shown_colors(
        &mut self,
        _: Resource<LentDocument>,
        start: u32,
        count: u32,
    ) -> engine::Result<Vec<f32>> {
        with_document(|doc| {
            let layers = looks(doc);
            let dc = &doc.splats().sh_dc;
            span(start, count, dc.len())
                .flat_map(|i| {
                    let (color, _) = layers[doc.layer_of()[i] as usize];
                    (color * sh_dc_to_rgb(dc[i])).to_array()
                })
                .collect()
        })
    }

    fn selectable(
        &mut self,
        _: Resource<LentDocument>,
        start: u32,
        count: u32,
    ) -> engine::Result<Vec<u32>> {
        with_document(|doc| {
            let span = span(start, count, doc.splats().len());
            mask(span, |i| doc.is_selectable(i))
        })
    }

    fn selected_count(&mut self, _: Resource<LentDocument>) -> engine::Result<u32> {
        with_document(|doc| doc.selected_count() as u32)
    }

    fn revision(&mut self, _: Resource<LentDocument>) -> engine::Result<u64> {
        with_document(|doc| doc.tag())
    }

    fn selected(
        &mut self,
        _: Resource<LentDocument>,
        start: u32,
        count: u32,
    ) -> engine::Result<Vec<u32>> {
        with_document(|doc| {
            let span = span(start, count, doc.splats().len());
            mask(span, |i| doc.is_selected(i))
        })
    }

    fn scales(
        &mut self,
        _: Resource<LentDocument>,
        start: u32,
        count: u32,
    ) -> engine::Result<Vec<f32>> {
        with_document(|doc| {
            let scales = &doc.splats().scales;
            scales
                .copy_of(span(start, count, scales.len()))
                .into_flattened()
        })
    }

    fn rotations(
        &mut self,
        _: Resource<LentDocument>,
        start: u32,
        count: u32,
    ) -> engine::Result<Vec<f32>> {
        with_document(|doc| {
            let rotations = &doc.splats().rotations;
            rotations
                .copy_of(span(start, count, rotations.len()))
                .into_flattened()
        })
    }

    fn sh_rest_count(&mut self, _: Resource<LentDocument>) -> engine::Result<u32> {
        with_document(|doc| doc.splats().sh_rest_count() as u32)
    }

    fn sh_rest(
        &mut self,
        _: Resource<LentDocument>,
        start: u32,
        count: u32,
    ) -> engine::Result<Vec<f32>> {
        if !self.job.reads().sh_rest {
            return Ok(Vec::new());
        }
        with_document(|doc| {
            let cloud = doc.splats();
            let n = cloud.sh_rest_count();
            // A job's copy made without them keeps the count but no values
            // (see `job::snapshot`): there are none to read.
            if cloud.sh_rest.value_count() != cloud.len() * n {
                return Vec::new();
            }
            // Each splat's are together, as `set-splats` takes them.
            let span = span(start, count, cloud.len());
            cloud.sh_rest.copy_of(span)
        })
    }

    fn layer_count(&mut self, _: Resource<LentDocument>) -> engine::Result<u32> {
        with_document(|doc| doc.layer_facts().len() as u32)
    }

    fn layer(
        &mut self,
        _: Resource<LentDocument>,
        index: u32,
    ) -> engine::Result<Option<Resource<LentLayer>>> {
        with_document(|doc| {
            (index < doc.layer_facts().len() as u32).then(|| Resource::new_own(index))
        })
    }

    fn active_layer(&mut self, _: Resource<LentDocument>) -> engine::Result<u32> {
        with_document(|doc| doc.active_layer() as u32)
    }

    fn layer_order(&mut self, _: Resource<LentDocument>) -> engine::Result<Vec<u32>> {
        with_document(|doc| doc.layer_order().iter().map(|&l| l as u32).collect())
    }

    fn layer_of(
        &mut self,
        _: Resource<LentDocument>,
        start: u32,
        count: u32,
    ) -> engine::Result<Vec<u32>> {
        with_document(|doc| {
            let layer_of = doc.layer_of();
            layer_of[span(start, count, layer_of.len())]
                .iter()
                .map(|&l| u32::from(l))
                .collect()
        })
    }

    fn states(
        &mut self,
        _: Resource<LentDocument>,
        start: u32,
        count: u32,
    ) -> engine::Result<Vec<States>> {
        with_document(|doc| {
            span(start, count, doc.splats().len())
                .map(|i| states_of(doc.state_bits(i)))
                .collect()
        })
    }

    fn face_states(
        &mut self,
        _: Resource<LentDocument>,
        layer: u32,
        node: u32,
        primitive: u32,
        start: u32,
        count: u32,
    ) -> engine::Result<Vec<FaceState>> {
        with_document(|doc| {
            let Some((key, part)) = placed(doc, layer, node, primitive) else {
                return Vec::new();
            };
            let flags = doc.face_flags(&key);
            span(start, count, part.triangles as usize)
                .map(|t| flags.state(t))
                .collect()
        })
    }

    fn units_per_meter(&mut self, _: Resource<LentDocument>) -> engine::Result<Option<f32>> {
        with_document(|doc| doc.units_per_meter())
    }

    fn up(&mut self, _: Resource<LentDocument>) -> engine::Result<(f32, f32, f32)> {
        with_document(|doc| doc.up_axis().direction().into())
    }

    fn active_object(&mut self, _: Resource<LentDocument>) -> engine::Result<ObjectRef> {
        with_document(|_| crate::object::to_wit(self.seen.active))
    }

    fn plugin_data(
        &mut self,
        _: Resource<LentDocument>,
        key: String,
        layer: Option<u32>,
    ) -> engine::Result<Option<String>> {
        let key = self.own(&key);
        with_document(|doc| {
            doc.plugin_data_of(layer.map(|l| l as usize))
                .and_then(|data| data.get(&key).cloned())
        })
    }

    fn measurements(
        &mut self,
        _: Resource<LentDocument>,
    ) -> engine::Result<Vec<Resource<MeasurementCopy>>> {
        let kept = with_document(|doc| doc.measurements().to_vec())?;
        kept.into_iter()
            .map(|m| Ok(self.table.push(MeasurementCopy(m))?))
            .collect()
    }

    fn setting(
        &mut self,
        _: Resource<LentDocument>,
        name: String,
    ) -> engine::Result<Option<SettingValue>> {
        with_document(|doc| crate::settings::get(doc.lighting(), &name))
    }

    // Only called for owned handles, which plugins never get.
    fn drop(&mut self, _: Resource<LentDocument>) -> engine::Result<()> {
        Ok(())
    }
}

/// What each layer's color adjustment does to its splats: a matrix for
/// their colors, and a factor for their opacities.
fn looks(doc: &Snapshot) -> Vec<(glam::Mat3, f32)> {
    let layers = doc.layer_facts().into_iter();
    layers
        .map(|l| (l.settings.adjust.matrix(), l.settings.adjust.opacity))
        .collect()
}

/// The WIT flags for a splat's state `bits`.
fn states_of(bits: u8) -> States {
    let state = SplatState::from_bits(bits);
    let mut flags = States::empty();
    for (flag, wit) in [
        (SplatState::SELECTED, States::SELECTED),
        (SplatState::HIDDEN, States::HIDDEN),
        (SplatState::LOCKED, States::LOCKED),
        (SplatState::DELETED, States::DELETED),
    ] {
        if state.has(flag) {
            flags |= wit;
        }
    }
    flags
}

/// The name of what a layer holds (`layer.kind-name`).
pub(crate) fn layer_kind_name(meshes: bool) -> &'static str {
    match meshes {
        true => "meshes",
        false => "splats",
    }
}

#[cfg(test)]
mod tests {
    use gw_plugin_api::gw_core::bits::bit;

    use super::*;

    #[test]
    fn a_mask_counts_from_the_span_s_start() {
        // Each multiple of 5 from 5 to 39: every fifth from the first.
        let words = mask(5..40, |i| i % 5 == 0);
        assert_eq!(words.len(), 2);
        assert!((0..64).all(|k| bit(&words, k) == (k < 35 && k % 5 == 0)));
        assert!(mask(7..7, |_| true).is_empty());
    }
}
