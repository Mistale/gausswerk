//! Crops: boxes and spheres per layer that hide some of its splats or meshes
//! everywhere (drawing, picking, selecting, export, collision), until the
//! crop is applied (the cut splats become deleted) or removed. A splat is
//! cut or kept as a whole, by its center; a mesh's faces are cut along the
//! volumes (`triangles.rs`, and `faces/crop.rs` for the layer's). A crop is a
//! list of volumes, each keeping what's inside it or cutting it away, so
//! several boxes can trim a layer that no single box fits. Each volume can
//! be turned off without losing it.

use glam::Vec3;

use crate::{Command, Document, SplatState, Trs};

pub(crate) mod triangles;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CropShape {
    #[default]
    Box,
    Sphere,
}

impl CropShape {
    pub const ALL: [Self; 2] = [Self::Box, Self::Sphere];

    pub fn label(self) -> &'static str {
        match self {
            Self::Box => "Box",
            Self::Sphere => "Sphere",
        }
    }
}

/// One box or sphere of a crop.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CropVolume {
    pub shape: CropShape,
    /// The unit volume (the cube from −1 to 1, or the unit sphere) to layer
    /// space: its scale is the half size. In layer space, so the crop moves
    /// with the layer.
    pub volume: Trs,
    /// Cuts away what's inside instead of keeping it.
    pub cut: bool,
    /// Turned off, it's kept but cuts nothing.
    pub enabled: bool,
}

impl CropVolume {
    /// A keeping volume of `shape` around the layer-space box `min`..`max`.
    pub fn around(shape: CropShape, min: Vec3, max: Vec3) -> Self {
        let half = ((max - min) * 0.5).max(Vec3::splat(1e-6));
        // A sphere round the box reaches its corners.
        let half = match shape {
            CropShape::Box => half,
            CropShape::Sphere => Vec3::splat(half.length()),
        };
        Self {
            shape,
            volume: Trs {
                translation: (min + max) * 0.5,
                rotation: glam::Quat::IDENTITY,
                scale: half,
            },
            cut: false,
            enabled: true,
        }
    }

    /// Whether an edit can keep it: finite, with a scale it can be divided by.
    /// That may be under a transform's least
    /// ([`crate::transform::MIN_SCALE`]): one around a flat layer is as
    /// thin as that, and half its size is a volume too.
    pub fn is_valid(&self) -> bool {
        let Trs {
            translation,
            rotation,
            scale,
        } = self.volume;
        translation.is_finite()
            && rotation.is_finite()
            && scale.is_finite()
            && scale.recip().is_finite()
    }

    /// Where the layer-space point `local` is in the unit volume.
    pub fn to_unit(&self, local: Vec3) -> Vec3 {
        let v = &self.volume;
        (v.rotation.inverse() * (local - v.translation)) / v.scale
    }

    /// Whether the layer-space point `local` is inside.
    pub fn contains(&self, local: Vec3) -> bool {
        let u = self.to_unit(local);
        match self.shape {
            CropShape::Box => u.abs().max_element() <= 1.0,
            CropShape::Sphere => u.length_squared() <= 1.0,
        }
    }
}

/// A layer's crop: a splat is kept if it's inside one of the keeping
/// volumes that are on (or none are) and inside none of the cutting ones
/// that are on.
#[derive(Clone, Debug, PartialEq)]
pub struct Crop {
    pub volumes: Vec<CropVolume>,
}

impl Crop {
    /// A crop of one volume.
    pub fn new(volume: CropVolume) -> Self {
        Self {
            volumes: vec![volume],
        }
    }

    /// A crop keeping what's in a `shape` around the layer-space box
    /// `min`..`max`.
    pub fn around(shape: CropShape, min: Vec3, max: Vec3) -> Self {
        Self::new(CropVolume::around(shape, min, max))
    }

    /// Whether any of its volumes is on: whether it cuts anything.
    pub fn is_on(&self) -> bool {
        self.volumes.iter().any(|v| v.enabled)
    }

    /// The volumes that are on.
    pub fn volumes_on(&self) -> impl Iterator<Item = &CropVolume> {
        self.volumes.iter().filter(|v| v.enabled)
    }

    /// What's left of it once it's applied: the volumes that are off.
    pub(crate) fn turned_off(&self) -> Option<Self> {
        let off = self.volumes.iter().filter(|v| !v.enabled);
        let volumes: Vec<CropVolume> = off.copied().collect();
        (!volumes.is_empty()).then_some(Self { volumes })
    }

    /// Whether a splat centered at `local` (layer space) is kept.
    pub fn keeps(&self, local: Vec3) -> bool {
        let mut any_keep = false;
        let mut kept = false;
        for v in self.volumes_on() {
            let inside = v.contains(local);
            if v.cut {
                if inside {
                    return false;
                }
            } else {
                any_keep = true;
                kept |= inside;
            }
        }
        kept || !any_keep
    }
}

/// The layer-space box around the bulk of layer `layer`'s splats (or only
/// its selected ones), leaving out far-off floaters (see
/// [`crate::bounds::bulk_box`]), or around all of a mesh layer's shown (or
/// selected) faces: where a new crop starts.
pub fn fit_box(doc: &Document, layer: usize, selected_only: bool) -> Option<(Vec3, Vec3)> {
    if doc.layers()[layer].is_mesh() {
        return crate::faces::fit_box(doc, layer, selected_only);
    }
    let points: Vec<Vec3> = (0..doc.states().len())
        .filter(|&i| {
            doc.layer_of()[i] as usize == layer
                && !doc.states()[i].is_deleted()
                && (!selected_only || doc.is_selected(i))
        })
        .map(|i| Vec3::from(doc.splats().positions[i]))
        .collect();
    crate::bounds::bulk_box(&points)
}

/// The splats applying layer `layer`'s crop deletes: those of the layer
/// (not deleted already) it doesn't keep. `None` if none of its crop's
/// volumes is on.
pub fn cut(doc: &Document, layer: usize) -> Option<Vec<u32>> {
    let crop = doc.layers()[layer].crop.as_ref().filter(|c| c.is_on())?;
    Some(
        doc.layer_indices(layer)
            .into_iter()
            .filter(|&i| !crop.keeps(Vec3::from(doc.splats().positions[i as usize])))
            .collect(),
    )
}

/// Applies a splat layer's crop: the splats its volumes that are on cut become
/// deleted, and those volumes are removed; the ones turned off stay. Undo
/// brings both back.
pub(crate) struct ApplyCrop {
    layer: usize,
    crop: Crop,
    /// The splats it deleted (not deleted before).
    cut: Vec<u32>,
}

impl ApplyCrop {
    /// `None` if none of layer `layer`'s crop volumes is on.
    pub(crate) fn new(doc: &Document, layer: usize) -> Option<Self> {
        let crop = doc.layers()[layer].crop.clone()?;
        Some(Self {
            layer,
            cut: cut(doc, layer)?,
            crop,
        })
    }
}

impl Command for ApplyCrop {
    fn name(&self) -> &str {
        "Apply Crop"
    }

    fn apply(&mut self, doc: &mut Document) {
        doc.set_flags(&self.cut, SplatState::DELETED, true);
        doc.layer_mut(self.layer).crop = self.crop.turned_off();
    }

    fn revert(&mut self, doc: &mut Document) {
        doc.set_flags(&self.cut, SplatState::DELETED, false);
        doc.layer_mut(self.layer).crop = Some(self.crop.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SplatCloud;

    fn volume(shape: CropShape) -> CropVolume {
        CropVolume {
            shape,
            volume: Trs {
                translation: Vec3::new(1.0, 0.0, 0.0),
                rotation: glam::Quat::from_rotation_z(std::f32::consts::FRAC_PI_4),
                scale: Vec3::new(2.0, 1.0, 1.0),
            },
            cut: false,
            enabled: true,
        }
    }

    #[test]
    fn a_turned_box_keeps_what_is_inside() {
        let c = Crop::new(volume(CropShape::Box));
        // Along the box's long axis (turned 45°), 1.9 from its center.
        let along = Vec3::new(1.0, 1.0, 0.0).normalize() * 1.9;
        assert!(c.keeps(Vec3::new(1.0, 0.0, 0.0) + along));
        // Not as far across it.
        let across = Vec3::new(-1.0, 1.0, 0.0).normalize() * 1.1;
        assert!(!c.keeps(Vec3::new(1.0, 0.0, 0.0) + across));
        let cut = Crop::new(CropVolume {
            cut: true,
            ..volume(CropShape::Box)
        });
        assert!(!cut.keeps(Vec3::new(1.0, 0.0, 0.0)));
        assert!(cut.keeps(Vec3::splat(100.0)));
        let mut off = c;
        off.volumes[0].enabled = false;
        assert!(off.keeps(Vec3::splat(100.0)) && !off.is_on());
    }

    #[test]
    fn a_flat_layers_volume_can_be_halved_but_not_flattened() {
        let mut v = CropVolume::around(CropShape::Box, Vec3::ZERO, Vec3::new(2.0, 2.0, 0.0));
        v.volume.scale *= 0.5;
        assert!(v.is_valid());
        for z in [0.0, f32::NAN] {
            v.volume.scale.z = z;
            assert!(!v.is_valid(), "{z}");
        }
    }

    #[test]
    fn a_sphere_round_a_box_reaches_its_corners() {
        let c = Crop::around(CropShape::Sphere, Vec3::ZERO, Vec3::new(2.0, 2.0, 2.0));
        assert!(c.keeps(Vec3::new(1.99, 1.99, 1.99)));
        assert!(!c.keeps(Vec3::new(2.8, 2.8, 2.8)));
        let b = Crop::around(CropShape::Box, Vec3::ZERO, Vec3::new(2.0, 2.0, 2.0));
        assert!(b.keeps(Vec3::new(1.99, 0.01, 1.0)));
        assert!(!b.keeps(Vec3::new(2.01, 1.0, 1.0)));
    }

    #[test]
    fn keeping_volumes_add_up_and_cutting_ones_take_away() {
        let unit = |x: f32, cut| CropVolume {
            cut,
            ..CropVolume::around(
                CropShape::Box,
                Vec3::new(x, 0.0, 0.0),
                Vec3::new(x + 1.0, 1.0, 1.0),
            )
        };
        // Keep 0..1 and 2..3 along x, cut 2.5..3.5.
        let mut crop = Crop {
            volumes: vec![unit(0.0, false), unit(2.0, false), unit(2.5, true)],
        };
        let at = |x| crop.keeps(Vec3::new(x, 0.5, 0.5));
        assert!(at(0.5) && at(2.2));
        assert!(!at(1.5) && !at(2.7) && !at(3.2) && !at(5.0));
        // Only cuts: everything else stays.
        // A volume turned off counts for nothing.
        crop.volumes[2].enabled = false;
        assert!(crop.keeps(Vec3::new(2.7, 0.5, 0.5)));
        let holes = Crop {
            volumes: vec![unit(0.0, true), unit(2.0, true)],
        };
        assert!(!holes.keeps(Vec3::new(0.5, 0.5, 0.5)));
        assert!(holes.keeps(Vec3::new(1.5, 0.5, 0.5)) && holes.keeps(Vec3::splat(-9.0)));
        // No volumes cut nothing.
        let empty = Crop { volumes: vec![] };
        assert!(empty.keeps(Vec3::ZERO));
    }

    #[test]
    fn applying_a_crop_deletes_what_it_cuts_and_undoes() {
        let mut cloud = SplatCloud::with_capacity(4, 0);
        for x in [0.0, 1.0, 5.0, 9.0] {
            cloud.positions.push([x, 0.0, 0.0]);
            cloud.scales.push([0.0; 3]);
            cloud.rotations.push([1.0, 0.0, 0.0, 0.0]);
            cloud.opacities.push(0.0);
            cloud.sh_dc.push([0.0; 3]);
        }
        let mut doc = Document::new(cloud, "a");
        doc.set_flags(&[3], SplatState::DELETED, true);
        doc.layer_mut(0).crop = Some(Crop::around(
            CropShape::Box,
            Vec3::splat(-1.0),
            Vec3::splat(2.0),
        ));
        // Splat 2 is cut; 3 was deleted already.
        assert_eq!(cut(&doc, 0), Some(vec![2]));
        let mut apply = ApplyCrop::new(&doc, 0).unwrap();
        apply.apply(&mut doc);
        assert!(doc.states()[2].is_deleted() && doc.layers()[0].crop.is_none());
        apply.revert(&mut doc);
        assert!(!doc.states()[2].is_deleted() && doc.states()[3].is_deleted());
        assert!(doc.layers()[0].crop.is_some());

        // A volume turned off stays, and cuts nothing.
        let mut off = CropVolume::around(CropShape::Box, Vec3::splat(-1.0), Vec3::splat(0.5));
        off.enabled = false;
        doc.layer_mut(0).crop.as_mut().unwrap().volumes.push(off);
        assert_eq!(cut(&doc, 0), Some(vec![2]));
        let mut apply = ApplyCrop::new(&doc, 0).unwrap();
        apply.apply(&mut doc);
        assert_eq!(doc.layers()[0].crop, Some(Crop::new(off)));
        assert!(ApplyCrop::new(&doc, 0).is_none());
    }
}
