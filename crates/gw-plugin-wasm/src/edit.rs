//! Edits to the document from plugins: the `editing` interface. A plugin
//! asks for them while a menu item, panel event, tool's call or job runs;
//! the host checks each at once and keeps it in the store as a
//! [`gw_core::Edit`](Edit), the same edits compiled-in plugins make, with
//! the call's `label`. Once the call returns they're handed to the app, in
//! the order asked and before the selections the call returned, each made
//! against the document as the ones before it left it (a selection after a
//! delete then leaves out the deleted splats).
//!
//! They name the document the call ran on as their base, so one that an
//! undo made since has made stale is refused rather than landing on what
//! took the index (`History::apply`). Indices past the end of the document
//! the call saw (and the layers it added) are left out here, as the WIT
//! says; an edit of a layer removed since it was asked for fails when it's
//! made, and the app says why.

pub(crate) mod checks;
pub(crate) mod crop;
pub(crate) mod faces;
pub(crate) mod new_layer;
pub(crate) mod paint;
pub(crate) mod state;

use gw_plugin_api::Message;
use gw_plugin_api::glam::Mat4;
use gw_plugin_api::gw_core::crop::Crop;
use gw_plugin_api::gw_core::lattice::{Interpolation, Lattice};
use gw_plugin_api::gw_core::scene_setup::SceneMove;
use gw_plugin_api::gw_core::{Edit, LayerChange, NewLayer, Splats as Which, UpAxis};

use self::checks::{
    check_sh, checked, floats, into_cloud, placement, rotation_from, rows_within, vector, within,
};
use self::crop::CropVolumeCopy;
use self::new_layer::LayerDraft;
use self::paint::PaintSettings;
use self::state::Step;
pub(crate) use self::state::{
    EditState, Labeled, Shown, ShownFilter, What, allowing, allowing_shows, take, take_actions,
    take_preview,
};
use crate::bindings::gausswerk::plugin::editing::{Host, StateChange};
use crate::bindings::gausswerk::plugin::host::SettingValue;
use crate::bindings::gausswerk::plugin::selecting;
use crate::bindings::gausswerk::plugin::splat_io::Splats;
use crate::bindings::gausswerk::plugin::types::{
    FaceBits, FaceSet, Point, Quaternion, SelectionMode as WitMode, SplatSet, Vector,
};
use crate::cloud_builder::CloudBuilder;
use crate::engine::{HostResult, Resource};
use crate::host::{Doc as _, State, with_document};
use crate::measure::MeasurementCopy;
use crate::mesh::builder::Builder;
use crate::registry::named;
use crate::{Action, Shader};

/// How `deform` bends a lattice, by name.
pub(crate) fn interpolations() -> [(&'static str, Interpolation); 2] {
    Interpolation::ALL.map(|interpolation| {
        let name = match interpolation {
            Interpolation::Smooth => "smooth",
            Interpolation::Linear => "linear",
        };
        (name, interpolation)
    })
}

impl Host for State {
    fn open_step(&mut self, label: String) -> HostResult<Resource<Step>> {
        Ok(match self.edit.open_step(label) {
            Ok(id) => Ok(self.table.push(Step { id })?),
            Err(e) => Err(e),
        })
    }

    fn replace_step(&mut self, key: u64, label: String) -> HostResult<Resource<Step>> {
        if self.job.progress.is_some() {
            return Ok(Err("a job's edits can't replace a step".into()));
        }
        Ok(match self.edit.replace_step(key, label) {
            Ok(id) => Ok(self.table.push(Step { id })?),
            Err(e) => Err(e),
        })
    }

    fn open_preview(&mut self) -> HostResult<Resource<Step>> {
        Ok(match self.edit.open_preview(None) {
            Ok(id) => Ok(self.table.push(Step { id })?),
            Err(e) => Err(e),
        })
    }

    fn replace_preview(&mut self, key: u64) -> HostResult<Resource<Step>> {
        Ok(match self.edit.open_preview(Some(key)) {
            Ok(id) => Ok(self.table.push(Step { id })?),
            Err(e) => Err(e),
        })
    }

    fn set_setting(&mut self, name: String, value: SettingValue, label: String) -> HostResult {
        let mut lighting = self.edit.lighting()?;
        Ok(crate::settings::set(&mut lighting, &name, value)
            .and_then(|()| self.edit.push_lighting(label, lighting)))
    }

    fn make_measurement(
        &mut self,
        name: String,
        kind: String,
        points: Vec<Point>,
    ) -> HostResult<Resource<MeasurementCopy>> {
        Ok(match crate::measure::make(name, &kind, points) {
            Ok(measurement) => Ok(self.table.push(MeasurementCopy(measurement))?),
            Err(e) => Err(e),
        })
    }

    fn add_measurement(
        &mut self,
        measurement: Resource<MeasurementCopy>,
        label: String,
    ) -> HostResult {
        let measurement = self.table.get(&measurement)?.0.clone();
        self.keep(label, Ok(Edit::AddMeasurement { measurement }))
    }

    fn change_measurement(
        &mut self,
        index: u32,
        measurement: Resource<MeasurementCopy>,
        label: String,
    ) -> HostResult {
        let measurement = self.table.get(&measurement)?.0.clone();
        let index = self.edit.measurement(index)?;
        let edit = index.map(|index| Edit::ChangeMeasurement { index, measurement });
        self.keep(label, edit)
    }

    fn remove_measurement(&mut self, index: u32, label: String) -> HostResult {
        let index = self.edit.measurement(index)?;
        self.keep(label, index.map(|index| Edit::RemoveMeasurement { index }))
    }

    fn change_states(
        &mut self,
        splats: SplatSet,
        change: StateChange,
        label: String,
    ) -> HostResult {
        let edit = self.which(splats)?.map(|splats| Edit::SetStates {
            splats,
            change: change.into(),
        });
        self.keep(label, edit)
    }

    fn change_face_states(
        &mut self,
        faces: FaceSet,
        change: StateChange,
        label: String,
    ) -> HostResult {
        let change = change.into();
        let edit = faces::which(faces)?.map(|faces| Edit::SetFaceStates { faces, change });
        self.keep(label, edit)
    }

    fn split_off_faces(&mut self, faces: FaceSet, label: String) -> HostResult {
        let edit = faces::which(faces)?.map(|faces| Edit::SplitOffFaces { faces });
        self.keep(label, edit)
    }

    fn split_off_splats(&mut self, splats: SplatSet, label: String) -> HostResult {
        let edit = self
            .which(splats)?
            .map(|splats| Edit::SplitOffSplats { splats });
        self.keep(label, edit)
    }

    fn paint_faces(
        &mut self,
        faces: Vec<FaceBits>,
        paint: Resource<PaintSettings>,
        label: String,
    ) -> HostResult {
        self.paint_named_faces(faces, &paint, label)
    }

    fn set_splats(&mut self, indices: Vec<u32>, values: Splats, label: String) -> HostResult {
        let sh = with_document(|doc| doc.splats().sh_rest_count())?;
        let len = self.edit.splats()?;
        let edit = checked(values, indices.len(), sh, false).map(|values| {
            let (splats, values) = rows_within(indices, values, len);
            Edit::SetSplats { splats, values }
        });
        self.keep(label, edit)
    }

    fn add_layer(
        &mut self,
        layer: Resource<LayerDraft>,
        splats: Resource<CloudBuilder>,
        select: bool,
        label: String,
    ) -> HostResult {
        let cloud = self.table.delete(splats)?.finish().cloud;
        if cloud.is_empty() {
            return Ok(Err("no splats to add".into()));
        }
        let layer = self.layer_draft(&layer)?;
        let edit = layer.holding(NewLayer::Splats(cloud), select);
        self.keep(label, edit)
    }

    fn add_mesh_layer(
        &mut self,
        layer: Resource<LayerDraft>,
        mesh: Resource<Builder>,
        select: bool,
        label: String,
    ) -> HostResult {
        let scene = self.table.delete(mesh)?.finish().scene;
        if scene.stats().triangles == 0 {
            return Ok(Err("no triangles to add".into()));
        }
        let layer = self.layer_draft(&layer)?;
        let edit = layer.holding(NewLayer::Mesh(scene), select);
        self.keep(label, edit)
    }

    fn set_layer_visible(&mut self, layer: u32, visible: bool, label: String) -> HostResult {
        self.change_layer(layer, label, LayerChange::Visible(visible))
    }

    fn commit_transform(&mut self, delta: Vec<f32>, label: String) -> HostResult {
        Ok(crate::app_control::commit_transform(self, &delta, label))
    }

    fn set_plugin_data(
        &mut self,
        key: String,
        layer: Option<u32>,
        value: Option<String>,
        label: String,
    ) -> HostResult {
        if key.is_empty() {
            return Ok(Err("an empty key".into()));
        }
        let layer = match layer.map(crate::app_control::live_layer).transpose()? {
            Some(Err(why)) => return Ok(Err(why)),
            Some(Ok(layer)) => Some(layer),
            None => None,
        };
        let key = self.own(&key);
        self.keep(label, Ok(Edit::SetPluginData { key, layer, value }))
    }

    fn remove_layer(&mut self, layer: u32, label: String) -> HostResult {
        self.layer_edit(layer, label, |layer| Ok(Edit::RemoveLayer { layer }))
    }

    fn duplicate_layer(&mut self, layer: u32, label: String) -> HostResult {
        self.layer_edit(layer, label, |layer| Ok(Edit::DuplicateLayer { layer }))
    }

    fn move_layer(&mut self, layer: u32, target: u32, above: bool, label: String) -> HostResult {
        let target = crate::app_control::live_layer(target)?;
        self.layer_edit(layer, label, |layer| {
            Ok(Edit::MoveLayer {
                layer,
                target: target?,
                above,
            })
        })
    }

    fn merge_layer(&mut self, src: u32, dst: u32, label: String) -> HostResult {
        let dst = crate::app_control::live_layer(dst)?;
        self.layer_edit(src, label, |src| Ok(Edit::MergeLayer { src, dst: dst? }))
    }

    fn set_layer_name(&mut self, layer: u32, name: String, label: String) -> HostResult {
        self.change_layer(layer, label, LayerChange::Name(name))
    }

    fn set_layer_transform(
        &mut self,
        layer: u32,
        translation: Vector,
        rotation: Quaternion,
        scale: Vector,
        label: String,
    ) -> HostResult {
        self.layer_edit(layer, label, |layer| {
            let placement = placement(translation, rotation, scale)?;
            Ok(Edit::ChangeLayer {
                layer,
                change: LayerChange::Transform(placement),
            })
        })
    }

    fn set_layer_setting(
        &mut self,
        layer: u32,
        name: String,
        value: SettingValue,
        label: String,
    ) -> HostResult {
        let layer = match crate::app_control::live_layer(layer)? {
            Ok(layer) => layer,
            Err(e) => return Ok(Err(e)),
        };
        let (mut settings, meshes) = self.edit.layer_settings(layer)?;
        let change = crate::settings::layer::set(&mut settings, meshes, &name, value);
        Ok(change.and_then(|change| self.edit.push_layer_setting(label, layer, change)))
    }

    fn set_layer_node_visible(
        &mut self,
        layer: u32,
        node: u32,
        visible: bool,
        label: String,
    ) -> HostResult {
        self.node_edit(layer, node, label, |node| {
            Ok(LayerChange::NodeVisible { node, visible })
        })
    }

    fn set_layer_node_transform(
        &mut self,
        layer: u32,
        node: u32,
        transform: Vec<f32>,
        label: String,
    ) -> HostResult {
        self.node_edit(layer, node, label, |node| {
            let local = Mat4::from_cols_array(&floats::<16>("transform", &transform)?);
            Ok(LayerChange::NodeTransform { node, local })
        })
    }

    fn make_crop_volume(
        &mut self,
        shape: String,
        translation: Vector,
        rotation: Quaternion,
        scale: Vector,
    ) -> HostResult<Resource<CropVolumeCopy>> {
        Ok(match crop::volume(&shape, translation, rotation, scale) {
            Ok(volume) => Ok(self.table.push(CropVolumeCopy(volume))?),
            Err(e) => Err(e),
        })
    }

    fn set_layer_crop(
        &mut self,
        layer: u32,
        volumes: Vec<Resource<CropVolumeCopy>>,
        label: String,
    ) -> HostResult {
        let volumes = self.crop_volumes(&volumes)?;
        if with_document(|doc| {
            doc.layer_facts()
                .get(layer as usize)
                .is_some_and(|l| l.meshes)
        })? {
            return Ok(Err(format!(
                "layer {layer} holds meshes, which have no crop"
            )));
        }
        let crop = (!volumes.is_empty()).then_some(Crop { volumes });
        self.change_layer(layer, label, LayerChange::Crop(crop))
    }

    fn apply_crop(&mut self, layer: u32, label: String) -> HostResult {
        self.layer_edit(layer, label, |layer| Ok(Edit::ApplyCrop { layer }))
    }

    fn reduce_sh(&mut self, layer: u32, keep: u8, label: String) -> HostResult {
        self.layer_edit(layer, label, |layer| Ok(Edit::ReduceSh { layer, keep }))
    }

    fn move_scene(
        &mut self,
        rotation: Quaternion,
        scale: f32,
        translation: Vector,
        label: String,
    ) -> HostResult {
        let edit = || -> Result<Edit, String> {
            Ok(Edit::MoveScene {
                scene_move: SceneMove {
                    rotation: rotation_from(rotation)?,
                    scale,
                    translation: vector("translation", translation)?,
                },
            })
        };
        self.keep(label, edit())
    }

    fn set_units(&mut self, per_meter: Option<f32>, label: String) -> HostResult {
        self.keep(label, Ok(Edit::SetUnits { per_meter }))
    }

    fn set_up_axis(&mut self, up: (f32, f32, f32), label: String) -> HostResult {
        let Some(up) = UpAxis::from_direction(up.into()) else {
            return Ok(Err(format!(
                "the up axis must be +Y, -Y, +Z or -Z as a unit vector, not {up:?}"
            )));
        };
        self.keep(label, Ok(Edit::SetUpAxis { up }))
    }

    fn move_selection(&mut self, delta: Vec<f32>, soft: Option<f32>, label: String) -> HostResult {
        let edit = || -> Result<Edit, String> {
            let delta = Mat4::from_cols_array(&floats::<16>("delta", &delta)?);
            Ok(Edit::MoveSelection { delta, soft })
        };
        self.keep(label, edit())
    }

    fn merge_splats(
        &mut self,
        splats: Vec<u32>,
        sizes: Vec<u32>,
        weights: Vec<f32>,
        merged: Splats,
        label: String,
    ) -> HostResult {
        let len = self.edit.splats()?;
        let groups = sizes.len();
        let edit = || -> Result<Edit, String> {
            if let Some(past) = splats.iter().find(|&&i| i as usize >= len) {
                return Err(format!("no splat {past}"));
            }
            let sh = merged.sh_rest.len() / groups.max(1);
            check_sh(sh)?;
            let merged = into_cloud(checked(merged, groups, sh, true)?, groups);
            Ok(Edit::MergeSplats {
                splats,
                sizes,
                weights,
                merged,
            })
        };
        self.keep(label, edit())
    }

    fn paint_splats(
        &mut self,
        splats: Vec<u32>,
        weights: Vec<f32>,
        paint: Resource<PaintSettings>,
        label: String,
    ) -> HostResult {
        let paint = self.table.get(&paint)?.0;
        if weights.len() != splats.len() || !weights.iter().all(|w| (0.0..=1.0).contains(w)) {
            return Ok(Err("`weights` needs a weight, 0 to 1, per splat".into()));
        }
        let len = self.edit.splats()?;
        let (splats, weights) = splats
            .into_iter()
            .zip(weights)
            .filter(|&(i, _)| (i as usize) < len)
            .unzip();
        let edit = Edit::Paint {
            splats,
            weights,
            paint,
        };
        self.keep(label, Ok(edit))
    }

    fn deform(
        &mut self,
        origin: Vector,
        rotation: Quaternion,
        size: Vector,
        (x, y, z): (u32, u32, u32),
        points: Vec<Vector>,
        interpolation: String,
        label: String,
    ) -> HostResult {
        let edit = || -> Result<Edit, String> {
            let points = points
                .iter()
                .map(|&p| vector("points", p))
                .collect::<Result<_, _>>()?;
            let interpolation = named(&interpolations(), &interpolation)
                .ok_or_else(|| format!("no interpolation `{interpolation}`"))?;
            let lattice = Lattice::from_parts(
                vector("origin", origin)?,
                rotation_from(rotation)?,
                vector("size", size)?,
                [x, y, z].map(|n| n as usize),
                interpolation,
                points,
            )?;
            Ok(Edit::Deform { lattice })
        };
        self.keep(label, edit())
    }
}

impl selecting::Host for State {
    fn select(&mut self, splats: SplatSet, mode: WitMode, label: String) -> HostResult {
        let edit = self.which(splats)?.map(|splats| Edit::Select {
            splats,
            mode: mode.into(),
        });
        self.keep(label, edit)
    }

    fn select_faces(&mut self, faces: FaceSet, mode: WitMode, label: String) -> HostResult {
        let mode = mode.into();
        let edit = faces::which(faces)?.map(|faces| Edit::SelectFaces { faces, mode });
        self.keep(label, edit)
    }

    fn select_by_filter(
        &mut self,
        filter: Resource<Shader>,
        mode: WitMode,
        label: String,
    ) -> HostResult {
        let shader = self.table.get(&filter)?.clone();
        Ok(self.edit.push_filter(shader, mode.into(), label))
    }
}

impl State {
    /// The splats `set` names, but those past the end of the document.
    pub(crate) fn which(&self, set: SplatSet) -> HostResult<Which> {
        Ok(Ok(match set {
            SplatSet::Indices(indices) => Which::Indices(within(indices, self.edit.splats()?)),
            SplatSet::All => Which::All,
            SplatSet::Selected => Which::Selected,
            SplatSet::Unselected => Which::Unselected,
            SplatSet::Layer(layer) => match crate::app_control::live_layer(layer)? {
                Ok(layer) => Which::Layer(layer),
                Err(why) => return Ok(Err(why)),
            },
            SplatSet::Mask(words) => Which::mask_within(words, self.edit.splats()?),
        }))
    }

    /// Keeps the edit `make` makes of layer `layer`, if it's there.
    fn layer_edit(
        &mut self,
        layer: u32,
        label: String,
        make: impl FnOnce(usize) -> Result<Edit, String>,
    ) -> HostResult {
        let layer = crate::app_control::live_layer(layer)?;
        self.keep(label, layer.and_then(make))
    }

    /// Keeps the edit that sets a part of layer `layer`, if it's there.
    fn change_layer(&mut self, layer: u32, label: String, change: LayerChange) -> HostResult {
        self.layer_edit(layer, label, |layer| {
            Ok(Edit::ChangeLayer { layer, change })
        })
    }

    /// Keeps the edit that sets a part, which `make` makes, of node `node`
    /// of layer `layer`, if it's there.
    fn node_edit(
        &mut self,
        layer: u32,
        node: u32,
        label: String,
        make: impl FnOnce(usize) -> Result<LayerChange, String>,
    ) -> HostResult {
        let nodes = with_document(|doc| doc.node_count(layer as usize))?;
        self.layer_edit(layer, label, |layer| {
            let nodes = nodes.ok_or_else(|| format!("layer {layer} holds no meshes"))?;
            let node = node as usize;
            if node >= nodes {
                return Err(format!("layer {layer} has no node {node}"));
            }
            let change = make(node)?;
            Ok(Edit::ChangeLayer { layer, change })
        })
    }

    /// Keeps `edit`, or says why there's none.
    fn keep(&mut self, label: String, edit: Result<Edit, String>) -> HostResult {
        Ok(edit.and_then(|edit| self.edit.push(label, edit)))
    }
}

/// What a finished job or a tool's hits come to: `edits` as one undoable
/// edit, and the GPU work to do after it.
pub(crate) struct Outcome {
    /// Named by its one part's label, or else by the call.
    pub edit: Option<Labeled>,
    /// The `select-by-filter`s and `set-splat-colors` among the actions,
    /// in order: they need the app's editor context, which the call that
    /// asked for them didn't have, so they're done after `edit`
    /// (`crate::apply_gpu`).
    pub gpu: Vec<Action>,
    /// The last status asked for.
    pub status: Option<String>,
    /// The last warning given, which only a job can.
    pub warning: Option<Message>,
}

/// The [`Outcome`] of `edits` and `actions` asked for by a call named
/// `name`.
pub(crate) fn outcome(name: &str, actions: Vec<Action>, edits: Vec<Labeled>) -> Outcome {
    let (mut gpu, mut status, mut warning) = (Vec::new(), None, None);
    for action in actions {
        match action {
            Action::Status(message) => status = Some(message),
            Action::Warn(message) => warning = Some(message),
            gpu_work => gpu.push(gpu_work),
        }
    }
    Outcome {
        edit: together(name, edits),
        gpu,
        status,
        warning,
    }
}

/// `edits` as one, named by its one part's label, or else `name`. With a
/// `replace-step` among them, it replaces what that would.
pub(crate) fn together(name: &str, mut edits: Vec<Labeled>) -> Option<Labeled> {
    if edits.len() <= 1 {
        return edits.pop();
    }
    Some(Labeled {
        label: name.into(),
        replaces: edits.iter().find_map(|e| e.replaces),
        joins: edits.iter().any(|e| e.joins),
        edit: Edit::Batch(edits.into_iter().map(|e| e.edit).collect()),
    })
}

#[cfg(test)]
mod tests;
