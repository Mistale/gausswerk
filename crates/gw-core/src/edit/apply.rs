//! Making an edit into the commands that carry it out, against the document
//! as it is when it's applied.

use std::sync::Arc;

use super::change_states::{ChangeStates, change_face_states};
use super::members::Members;
use super::value::set_value;
use super::{Edit, EditError, Faces, LayerChange, Made, NewLayer, lists};
use crate::camera_path::CameraPath;
use crate::crop::ApplyCrop;
use crate::faces::{self, FaceChange, Placed};
use crate::lattice::DeformSplats;
use crate::measure::Measurement;
use crate::merge::MergeSplats;
use crate::paint::{self, PaintSplats};
use crate::plugin_data::{DataOwner, SetPluginData};
use crate::saved_view::SavedView;
use crate::scene_setup::{SceneMove, SetLayerTransforms};
use crate::set_splats::SetSplats;
use crate::sh_bands::ReduceShBands;
use crate::soft::SoftField;
use crate::split_off::split_off_splats_where;
use crate::transform::transform_command_soft;
use crate::{
    AddLayer, Batch, Command, Document, Layer, MergeLayer, RemoveLayer, SelectionChange,
    SelectionMode, SetLayerOrder, Snapshot, boxed,
};

/// Makes and applies the commands for `edit`, named `name`: `Ok(None)` if it
/// changes nothing. On an error `doc` is left as it was.
pub(crate) fn apply(doc: &mut Document, name: &str, edit: Edit) -> Made {
    match edit {
        Edit::Batch(parts) => {
            let mut done: Vec<Box<dyn Command>> = Vec::new();
            for part in parts {
                match apply(doc, name, part) {
                    Ok(command) => done.extend(command),
                    Err(e) => {
                        done.iter_mut().rev().for_each(|c| c.revert(doc));
                        return Err(e);
                    }
                }
            }
            Ok(Batch::of(name, done))
        }
        // A mesh comes in without selected faces: they're selected once
        // its primitives are placed.
        Edit::AddLayer {
            name: layer_name,
            content: content @ NewLayer::Mesh(_),
            settings,
            select: true,
        } => {
            let index = doc.layers().len();
            let add = Edit::AddLayer {
                name: layer_name,
                content,
                settings,
                select: false,
            };
            let select = Edit::SelectFaces {
                faces: Faces::Layer(index),
                mode: SelectionMode::Add,
            };
            apply(doc, name, Edit::Batch(vec![add, select]))
        }
        edit => {
            let command = make(doc, name, edit)?;
            Ok(command.map(|mut c| {
                c.apply(doc);
                c
            }))
        }
    }
}

/// The command for one edit (not a batch), made against `doc`; `None` if it
/// changes nothing.
#[expect(
    clippy::too_many_lines,
    reason = "one arm per kind of edit, each a few lines: split, they'd only move apart"
)]
fn make(doc: &Document, name: &str, edit: Edit) -> Made {
    edit.check()?;
    Ok(match edit {
        Edit::Select { splats, mode } => {
            let members = Members::of(doc, &splats)?;
            let active = doc.active_layer();
            let layer_of = doc.layer_of();
            boxed(SelectionChange::from_fn(name, doc, |i, selected| {
                let named = usize::from(layer_of[i]) == active && members.contains(doc, i);
                mode.combine(selected, named)
            }))
        }
        Edit::SelectFaces { faces, mode } => {
            faces.check(doc)?;
            let active = doc.active_layer();
            boxed(FaceChange::select(name, doc, |placed, old| {
                let hit = if placed.key.layer == active {
                    faces.words(doc, placed)
                } else {
                    Vec::new()
                };
                old.iter()
                    .enumerate()
                    .map(|(i, &s)| mode.combine_bits(s, hit.get(i).copied().unwrap_or(0)))
                    .collect()
            }))
        }
        Edit::SetStates { splats, change } => {
            let members = Members::of(doc, &splats)?;
            boxed(ChangeStates::new(name, doc, &members, change))
        }
        Edit::SetFaceStates { faces, change } => {
            faces.check(doc)?;
            let target = |placed: &Placed<'_>| faces.words(doc, placed);
            change_face_states(name, doc, target, change)
        }
        Edit::SplitOffFaces { faces } => {
            faces.check(doc)?;
            let target = |placed: &Placed<'_>| faces.words(doc, placed);
            boxed(faces::split_off_faces_where(name, doc, target))
        }
        Edit::SplitOffSplats { splats } => {
            let members = Members::of(doc, &splats)?;
            split_off_splats_where(name, doc, |i| members.contains(doc, i))?
        }
        Edit::SetSplats { splats, values } => boxed(SetSplats::new(name, doc, &splats, values)?),
        Edit::RewriteSplats { splats, values } => {
            boxed(SetSplats::rewrite(name, doc, &splats, values)?)
        }
        Edit::MoveSelection { delta, soft } => {
            let field = soft
                .and_then(|radius| SoftField::around_selection(doc, radius))
                .map(Arc::new);
            transform_command_soft(doc, delta, name, field.as_ref())
        }
        Edit::AddLayer {
            name: layer_name,
            content,
            settings,
            select,
        } => Some(Box::new(add_layer(
            doc, name, layer_name, content, settings, select,
        )?)),
        Edit::DuplicateLayer { layer } => {
            check_layer(doc, layer)?;
            Some(Box::new(AddLayer::copy_of(name, doc, layer)))
        }
        Edit::RemoveLayer { layer } => {
            check_layer(doc, layer)?;
            Some(Box::new(RemoveLayer::new(layer)))
        }
        Edit::MoveLayer {
            layer,
            target,
            above,
        } => {
            check_layer(doc, layer)?;
            check_layer(doc, target)?;
            boxed(SetLayerOrder::moving(doc, layer, target, above))
        }
        Edit::MergeLayer { src, dst } => {
            check_layer(doc, src)?;
            check_layer(doc, dst)?;
            if !doc.layers()[src].same_kind(&doc.layers()[dst]) {
                return Err(EditError::Invalid(
                    "a splat layer and a mesh layer can't be merged",
                ));
            }
            boxed(MergeLayer::new(doc, src, dst))
        }
        Edit::ChangeLayer { layer, change } => {
            check_layer(doc, layer)?;
            change.command(doc, name, layer)?
        }
        Edit::MoveScene { scene_move } => move_scene(doc, name, &scene_move)?,
        Edit::AddMeasurement { measurement } => lists::add(doc, name, measurement),
        Edit::ChangeMeasurement { index, measurement } => {
            lists::change(doc, name, index, measurement)?
        }
        Edit::RemoveMeasurement { index } => lists::remove::<Measurement>(doc, name, index)?,
        Edit::AddView { view } => lists::add(doc, name, view),
        Edit::ChangeView { index, view } => lists::change(doc, name, index, view)?,
        Edit::RemoveView { index } => lists::remove::<SavedView>(doc, name, index)?,
        Edit::AddPath { path } => lists::add(doc, name, path),
        Edit::ChangePath { index, path } => lists::change(doc, name, index, path)?,
        Edit::RemovePath { index } => lists::remove::<CameraPath>(doc, name, index)?,
        Edit::SetLighting { lighting } => set_value(
            name,
            doc.lighting().clone(),
            lighting,
            Document::set_lighting,
        ),
        Edit::SetEnvironment { environment } => set_value(
            name,
            doc.environment().cloned(),
            environment,
            Document::set_environment,
        ),
        Edit::SetUnits { per_meter } => {
            let old = doc.units_per_meter();
            set_value(name, old, per_meter, Document::set_units_per_meter)
        }
        Edit::SetUpAxis { up } => set_value(name, doc.up_axis(), up, Document::set_up_axis),
        Edit::SetPluginData { key, layer, value } => {
            let owner = match layer {
                Some(l) => {
                    check_layer(doc, l)?;
                    DataOwner::Layer(l)
                }
                None => DataOwner::Document,
            };
            boxed(SetPluginData::new(name, doc, owner, key, value))
        }
        Edit::Paint {
            splats,
            weights,
            paint,
        } => {
            if let Some(&bad) = splats.iter().find(|&&i| i as usize >= doc.splats().len()) {
                return Err(EditError::NoSplat(bad));
            }
            boxed(PaintSplats::new(name, paint, splats, weights))
        }
        Edit::PaintFaces { faces, paint } => {
            for f in &faces {
                check_layer(doc, f.key.layer)?;
            }
            boxed(paint::paint_faces(name, doc, &paint, &faces))
        }
        Edit::MergeSplats {
            splats,
            sizes,
            weights,
            merged,
        } => boxed(MergeSplats::new(
            name, doc, splats, &sizes, &weights, merged,
        )?),
        Edit::Deform { lattice } => {
            let selected = doc.states().iter().any(|s| s.is_selected());
            boxed((selected && !lattice.is_rest()).then(|| DeformSplats::new(name, lattice)))
        }
        Edit::ApplyCrop { layer } => {
            check_layer(doc, layer)?;
            if doc.layers()[layer].is_mesh() {
                crate::faces::apply_crop(doc, name, layer)
            } else {
                boxed(ApplyCrop::new(doc, layer))
            }
        }
        Edit::ReduceSh { layer, keep } => {
            check_layer(doc, layer)?;
            if doc.layers()[layer].is_mesh() {
                return Err(EditError::NotSplats(layer));
            }
            Some(Box::new(ReduceShBands::new(layer, keep)))
        }
        Edit::Batch(_) => unreachable!("apply makes a batch's parts one at a time"),
    })
}

/// `Err` unless layer `layer` exists and isn't removed.
fn check_layer(doc: &Snapshot, layer: usize) -> Result<(), EditError> {
    match doc.layers().get(layer) {
        Some(l) if !l.removed => Ok(()),
        _ => Err(EditError::NoLayer(layer)),
    }
}

/// The command that adds a layer named `layer_name` holding `content`, with
/// `settings`.
fn add_layer(
    doc: &Snapshot,
    name: &str,
    layer_name: String,
    content: NewLayer,
    settings: Vec<LayerChange>,
    select: bool,
) -> Result<AddLayer, EditError> {
    let index = doc.layers().len();
    if u16::try_from(index).is_err() {
        return Err(EditError::Invalid(
            "there are as many layers as there can be",
        ));
    }
    let (mut layer, splats) = match content {
        NewLayer::Splats(cloud) => (Layer::new(layer_name), Some(cloud)),
        NewLayer::Mesh(scene) => (Layer::mesh(layer_name, scene), None),
    };
    for change in settings {
        change.set(&mut layer, index)?;
    }
    Ok(match splats {
        Some(cloud) => AddLayer::new(name, cloud, layer, select),
        None => AddLayer::mesh(name, layer),
    })
}

/// The command that moves the whole scene by `scene_move`: its layers,
/// measurements, saved views and camera paths.
fn move_scene(doc: &Document, name: &str, scene_move: &SceneMove) -> Made {
    let layers = SetLayerTransforms::moving(doc, scene_move, name);
    if layers.changes.iter().any(|(_, _, t)| !t.is_valid()) {
        return Err(EditError::Invalid(
            "a scene's move must leave every layer's transform invertible",
        ));
    }
    let moved = layers.changes.iter().any(|(_, old, new)| old != new);
    let commands = [
        boxed(moved.then_some(layers)),
        lists::move_all::<Measurement>(doc, name, scene_move),
        lists::move_all::<SavedView>(doc, name, scene_move),
        lists::move_all::<CameraPath>(doc, name, scene_move),
    ];
    Ok(Batch::of(name, commands.into_iter().flatten().collect()))
}
