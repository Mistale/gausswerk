//! What can be told of an edit without a document: that its values are finite
//! and in range, and its lists as long as they should be.

use super::{Edit, EditError, LayerChange, lists};
use crate::crop::CropVolume;
use crate::merge;
use crate::scene_setup::SceneMove;

impl Edit {
    /// `Err` if a value it holds is out of range or its lists don't go
    /// together, which no document could make right. Applying an edit checks
    /// this too, along with the layers and splats it names: checking first
    /// tells whoever asks for an edit that's applied later.
    pub fn check(&self) -> Result<(), EditError> {
        match self {
            Self::SetSplats { splats, values } | Self::RewriteSplats { splats, values } => {
                values.check(splats.len())
            }
            Self::MoveSelection { delta, soft } => {
                ensure(delta.is_finite(), "a move must be finite")?;
                let positive = soft.is_none_or(|r| r.is_finite() && r > 0.0);
                ensure(positive, "a soft radius must be positive")
            }
            Self::AddLayer { name, settings, .. } => {
                check_name(name)?;
                settings.iter().try_for_each(LayerChange::check)
            }
            Self::ChangeLayer { change, .. } => change.check(),
            Self::MoveScene { scene_move } => {
                let SceneMove {
                    rotation,
                    scale,
                    translation,
                } = scene_move;
                ensure(
                    rotation.is_finite()
                        && translation.is_finite()
                        && scale.is_finite()
                        && *scale > 0.0,
                    "a scene's move must be finite, its scale positive",
                )
            }
            Self::SetUnits { per_meter } => ensure(
                per_meter.is_none_or(|u| u.is_finite() && u > 0.0),
                "units per meter must be positive",
            ),
            Self::AddMeasurement { measurement } | Self::ChangeMeasurement { measurement, .. } => {
                lists::check(measurement)
            }
            Self::AddView { view } | Self::ChangeView { view, .. } => lists::check(view),
            Self::AddPath { path } | Self::ChangePath { path, .. } => lists::check(path),
            Self::Paint {
                splats, weights, ..
            } => ensure(
                splats.len() == weights.len(),
                "painting needs a weight per splat",
            ),
            Self::MergeSplats {
                splats,
                sizes,
                weights,
                merged,
            } => merge::check(splats, sizes, weights, merged),
            Self::ReduceSh { keep, .. } => ensure(*keep <= 3, "there are 4 SH bands, 0 to 3"),
            Self::Batch(parts) => parts.iter().try_for_each(Self::check),
            Self::Select { .. }
            | Self::SelectFaces { .. }
            | Self::SetStates { .. }
            | Self::SetFaceStates { .. }
            | Self::SplitOffFaces { .. }
            | Self::SplitOffSplats { .. }
            | Self::DuplicateLayer { .. }
            | Self::RemoveLayer { .. }
            | Self::MoveLayer { .. }
            | Self::MergeLayer { .. }
            | Self::SetUpAxis { .. }
            | Self::RemoveMeasurement { .. }
            | Self::RemoveView { .. }
            | Self::RemovePath { .. }
            | Self::SetLighting { .. }
            | Self::SetEnvironment { .. }
            | Self::SetPluginData { .. }
            | Self::PaintFaces { .. }
            | Self::Deform { .. }
            | Self::ApplyCrop { .. } => Ok(()),
        }
    }
}

impl LayerChange {
    /// As [`Edit::check`].
    fn check(&self) -> Result<(), EditError> {
        match self {
            Self::Name(name) => check_name(name),
            Self::Transform(t) => ensure(t.is_valid(), "a layer's transform must be invertible"),
            Self::CapturedLight(light) => ensure(
                light.is_finite() && *light > 0.0,
                "a layer's captured light must be above 0",
            ),
            Self::Crop(crop) => ensure(
                crop.iter()
                    .flat_map(|c| &c.volumes)
                    .all(CropVolume::is_valid),
                "a crop volume must be finite, with no scale of zero",
            ),
            Self::NodeTransform { local, .. } => {
                ensure(local.is_finite(), "a node's transform must be finite")
            }
            Self::Visible(_)
            | Self::Adjust(_)
            | Self::ContactShadows(_)
            | Self::Relit(_)
            | Self::LightBaked(_)
            | Self::Capture(_)
            | Self::LostCapture(_)
            | Self::NodeVisible { .. } => Ok(()),
        }
    }
}

fn check_name(name: &str) -> Result<(), EditError> {
    ensure(!name.trim().is_empty(), "a layer's name can't be empty")
}

/// `Err` with `why` unless `holds`.
pub(crate) fn ensure(holds: bool, why: &'static str) -> Result<(), EditError> {
    if holds {
        Ok(())
    } else {
        Err(EditError::Invalid(why))
    }
}
