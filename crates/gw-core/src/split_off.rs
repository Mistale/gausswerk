//! Moving some of a layer's splats to a layer of their own
//! ([`Edit::SplitOffSplats`](crate::Edit::SplitOffSplats)).

use std::collections::BTreeMap;

use crate::edit::ensure;
use crate::{
    AddLayer, Batch, Command, Document, EditError, Layer, SelectionChange, Snapshot, SplatCloud,
};

/// Moves the selectable splats `target` holds for to a new layer per layer
/// that has some, deselected; `None` if there are none.
///
/// Only the number of the layer each is in changes. A copy, with the
/// originals deleted, would take their memory twice, and leave the light and
/// color settings to be carried over.
pub(crate) fn split_off_splats_where(
    name: &str,
    doc: &Snapshot,
    target: impl Fn(usize) -> bool + Sync,
) -> Result<Option<Box<dyn Command>>, EditError> {
    let moves = |i: usize| target(i) && doc.is_selectable(i);
    let mut by_layer: BTreeMap<u16, Vec<u32>> = BTreeMap::new();
    for i in doc.indices_where(moves) {
        let layer = doc.layer_of()[i as usize];
        by_layer.entry(layer).or_default().push(i);
    }
    let first = doc.layers().len();
    ensure(
        first + by_layer.len() <= usize::from(u16::MAX) + 1,
        "there are as many layers as there can be",
    )?;
    let mut commands: Vec<Box<dyn Command>> = Vec::new();
    if let Some(deselect) = SelectionChange::from_fn(name, doc, |i, on| on && !moves(i)) {
        commands.push(Box::new(deselect));
    }
    for (new, (old, indices)) in (first..).zip(by_layer) {
        let old = usize::from(old);
        let layer = &doc.layers()[old];
        let part = Layer {
            name: format!("{} part", layer.name),
            // Its splats are all inside the crop, which would cut away
            // nothing and be one more thing to remove.
            crop: None,
            ..layer.clone()
        };
        let empty = SplatCloud::with_capacity(0, 0);
        commands.push(Box::new(AddLayer::new(name, empty, part, false)));
        commands.push(Box::new(MoveToLayer {
            name: name.into(),
            indices,
            old,
            new,
        }));
    }
    Ok(Batch::of(name, commands))
}

/// Puts splats of layer `old` in layer `new`, their values as they are.
struct MoveToLayer {
    name: String,
    indices: Vec<u32>,
    old: usize,
    new: usize,
}

impl Command for MoveToLayer {
    fn name(&self) -> &str {
        &self.name
    }

    fn apply(&mut self, doc: &mut Document) {
        doc.move_to_layer(&self.indices, self.new);
    }

    fn revert(&mut self, doc: &mut Document) {
        doc.move_to_layer(&self.indices, self.old);
    }
}

#[cfg(test)]
mod tests {
    use glam::Vec3;

    use crate::crop::{Crop, CropShape};
    use crate::{Document, Edit, SplatCloud, SplatState, Splats, assert_edit_undoes};

    fn doc(n: usize) -> Document {
        let mut cloud = SplatCloud::with_capacity(n, 0);
        for i in 0..n {
            cloud.positions.push([i as f32, 0.0, 0.0]);
            cloud.scales.push([-2.0; 3]);
            cloud.rotations.push([1.0, 0.0, 0.0, 0.0]);
            cloud.opacities.push(1.0);
            cloud.sh_dc.push([0.0; 3]);
        }
        Document::new(cloud, "scan")
    }

    fn split_off(splats: Splats) -> Edit {
        Edit::SplitOffSplats { splats }
    }

    /// The selection goes to a layer that looks the same, which becomes the
    /// active one with nothing selected. The splats keep their indices.
    #[test]
    fn the_selection_gets_a_layer_like_the_one_it_was_in() {
        let mut doc = doc(6);
        let crop = Crop::around(CropShape::Box, Vec3::splat(-1.0), Vec3::splat(4.5));
        let layer = doc.layer_mut(0);
        layer.transform.scale = Vec3::splat(2.0);
        layer.adjust.hue_deg = 30.0;
        layer.crop = Some(crop.clone());
        doc.set_flags(&[1, 2], SplatState::SELECTED, true);
        let before = doc.splats().positions.copy_of(0..6);

        assert_eq!(
            assert_edit_undoes(&mut doc, split_off(Splats::Selected)),
            Ok(true)
        );
        let [scan, part] = doc.layers() else {
            panic!("two layers");
        };
        assert_eq!(doc.layer_of().to_vec(), [0, 1, 1, 0, 0, 0]);
        assert_eq!(doc.splats().positions.copy_of(0..6), before);
        assert_eq!(part.name, "scan part");
        assert_eq!((part.transform, part.adjust), (scan.transform, scan.adjust));
        assert_eq!((&scan.crop, &part.crop), (&Some(crop), &None));
        assert_eq!((doc.active_layer(), doc.selected_count()), (1, 0));
        assert_eq!(doc.layer_order(), [0, 1]);
    }

    /// Hidden, locked, deleted and cropped away splats stay where they are,
    /// and with none to move there's no new layer.
    #[test]
    fn only_selectable_splats_go() {
        let mut doc = doc(6);
        let (min, max) = (Vec3::splat(-1.0), Vec3::splat(4.5));
        doc.layer_mut(0).crop = Some(Crop::around(CropShape::Box, min, max));
        doc.set_flags(&[0], SplatState::HIDDEN, true);
        doc.set_flags(&[1], SplatState::LOCKED, true);
        doc.set_flags(&[2], SplatState::DELETED, true);
        for none in [Splats::Selected, Splats::Indices(vec![0, 1, 2, 5])] {
            assert_eq!(assert_edit_undoes(&mut doc, split_off(none)), Ok(false));
        }
        assert_eq!(
            assert_edit_undoes(&mut doc, split_off(Splats::All)),
            Ok(true)
        );
        assert_eq!(doc.layer_of().to_vec(), [0, 0, 0, 1, 1, 0]);
    }
}
