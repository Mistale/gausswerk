//! What an edit would change in how the scene is drawn ([`Preview`]), for
//! showing it before it's made.

use glam::Mat4;

use super::{Edit, EditError};
use crate::lattice::Lattice;
use crate::lighting::LightingSettings;
use crate::{Layer, Snapshot, transform};

/// A document as some edits would leave it, as far as the renderer can draw
/// that without the document changing: the parts drawn differently. Edits
/// add up in it ([`Self::add`]) as they do in the document, but for moves
/// and bends of the selection, of which the last shows.
///
/// The edits it takes are those that change a few numbers the renderer
/// reads: a move of the selection, a bend of it, layers' settings and the
/// lighting. Showing any other by making it and undoing it each frame would
/// copy the splats it changes, too slow for a preview.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct Preview {
    /// The selection moved, or the active layer with nothing selected.
    pub motion: Option<Motion>,
    /// The selected splats bent.
    pub lattice: Option<Lattice>,
    pub lighting: Option<LightingSettings>,
    /// The layers changed, by their index, each once.
    pub layers: Vec<(usize, Layer)>,
}

/// An [`Edit::MoveSelection`]'s move.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Motion {
    pub delta: Mat4,
    pub soft: Option<f32>,
}

impl Preview {
    /// What `edits` show on `doc`, in order, without those that can't be
    /// shown.
    pub fn of(doc: &Snapshot, edits: impl IntoIterator<Item = Edit>) -> Self {
        let mut preview = Self::default();
        for edit in edits {
            // One that fails changes nothing.
            let _ = preview.add(doc, edit);
        }
        preview
    }

    /// Shows `edit` too, after those before it.
    ///
    /// # Errors
    ///
    /// If `edit` is of a kind that can't be shown, or couldn't be made (a
    /// value out of range, a layer that isn't there): it shows nothing then,
    /// nor does any part of a batch.
    pub fn add(&mut self, doc: &Snapshot, edit: Edit) -> Result<(), EditError> {
        edit.check()?;
        match edit {
            Edit::MoveSelection { delta, soft } => {
                if !transform::is_invertible(delta) {
                    return Err(EditError::Invalid("a move can't flatten what it moves"));
                }
                self.motion = Some(Motion { delta, soft });
            }
            Edit::Deform { lattice } => self.lattice = Some(lattice),
            Edit::SetLighting { lighting } => self.lighting = Some(lighting),
            Edit::ChangeLayer {
                layer: index,
                change,
            } => {
                let shown = self.layers.iter().position(|(i, _)| *i == index);
                let mut layer = match shown {
                    Some(at) => self.layers[at].1.clone(),
                    None => doc
                        .layers()
                        .get(index)
                        .filter(|l| !l.removed)
                        .ok_or(EditError::NoLayer(index))?
                        .clone(),
                };
                change.set(&mut layer, index)?;
                match shown {
                    Some(at) => self.layers[at].1 = layer,
                    None => self.layers.push((index, layer)),
                }
            }
            Edit::Batch(parts) => {
                let mut all = self.clone();
                for part in parts {
                    all.add(doc, part)?;
                }
                *self = all;
            }
            // Listed, so that a new kind says which it is.
            Edit::Select { .. }
            | Edit::SelectFaces { .. }
            | Edit::SetStates { .. }
            | Edit::SetFaceStates { .. }
            | Edit::SplitOffFaces { .. }
            | Edit::SplitOffSplats { .. }
            | Edit::SetSplats { .. }
            | Edit::RewriteSplats { .. }
            | Edit::AddLayer { .. }
            | Edit::DuplicateLayer { .. }
            | Edit::RemoveLayer { .. }
            | Edit::MoveLayer { .. }
            | Edit::MergeLayer { .. }
            | Edit::MoveScene { .. }
            | Edit::SetUnits { .. }
            | Edit::SetUpAxis { .. }
            | Edit::AddMeasurement { .. }
            | Edit::ChangeMeasurement { .. }
            | Edit::RemoveMeasurement { .. }
            | Edit::AddView { .. }
            | Edit::ChangeView { .. }
            | Edit::RemoveView { .. }
            | Edit::AddPath { .. }
            | Edit::ChangePath { .. }
            | Edit::RemovePath { .. }
            | Edit::SetEnvironment { .. }
            | Edit::SetPluginData { .. }
            | Edit::Paint { .. }
            | Edit::PaintFaces { .. }
            | Edit::MergeSplats { .. }
            | Edit::ReduceSh { .. }
            | Edit::ApplyCrop { .. } => {
                return Err(EditError::Invalid(
                    "only moves and bends of the selection, layers' settings and the lighting \
                     can be previewed",
                ));
            }
        }
        Ok(())
    }

    /// Layer `index` as it's shown, if it's one of those changed.
    pub fn layer(&self, index: usize) -> Option<&Layer> {
        let shown = self.layers.iter().find(|(i, _)| *i == index);
        shown.map(|(_, layer)| layer)
    }
}

#[cfg(test)]
mod tests {
    use glam::Vec3;

    use super::*;
    use crate::crop::{Crop, CropShape};
    use crate::{Document, LayerChange, SplatCloud};

    fn change(layer: usize, change: LayerChange) -> Edit {
        Edit::ChangeLayer { layer, change }
    }

    fn moved(delta: Mat4) -> Edit {
        Edit::MoveSelection { delta, soft: None }
    }

    /// Changes to different parts of a layer add up, as the edits would;
    /// of the same part, the last shows.
    #[test]
    fn changes_to_a_layer_add_up() {
        let doc = Document::new(SplatCloud::default(), "a");
        let crop = Crop::around(CropShape::Box, Vec3::ZERO, Vec3::ONE);
        let preview = Preview::of(
            &doc,
            [
                change(0, LayerChange::Crop(Some(crop.clone()))),
                change(0, LayerChange::CapturedLight(2.0)),
                change(0, LayerChange::CapturedLight(3.0)),
            ],
        );
        assert_eq!(preview.layers.len(), 1);
        let shown = preview.layer(0).expect("the layer");
        assert_eq!(shown.crop, Some(crop));
        assert_eq!(shown.captured_light, 3.0);
        assert_eq!(doc.layers()[0].crop, None, "the document stays");
    }

    /// What can't be shown changes nothing, a batch as a whole.
    #[test]
    fn what_cant_be_shown_leaves_the_preview_as_it_was() {
        let doc = Document::new(SplatCloud::default(), "a");
        let mut preview = Preview::default();
        let up = Mat4::from_translation(Vec3::Y);
        preview.add(&doc, moved(up)).unwrap();
        let before = preview.clone();
        let hide = || change(0, LayerChange::Visible(false));
        for refused in [
            moved(Mat4::from_scale(Vec3::new(1.0, 0.0, 1.0))),
            moved(Mat4::from_scale(Vec3::splat(f32::NAN))),
            change(1, LayerChange::Visible(false)),
            change(0, LayerChange::CapturedLight(0.0)),
            Edit::RemoveLayer { layer: 0 },
            Edit::Batch(vec![hide(), Edit::RemoveLayer { layer: 0 }]),
        ] {
            assert!(preview.add(&doc, refused.clone()).is_err(), "{refused:?}");
            assert_eq!(preview, before, "{refused:?}");
        }
        preview.add(&doc, Edit::Batch(vec![hide()])).unwrap();
        assert!(!preview.layer(0).unwrap().visible);
        assert_eq!(preview.motion, before.motion);
    }
}
