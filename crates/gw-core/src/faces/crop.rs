//! Crops of mesh layers ([`crate::crop`]). Unlike a splat, a face can be
//! partly inside one, and is cut there: until the crop is applied, what's
//! left of it stands in for it where faces are drawn, exported and clicked,
//! and it's selected and edited as the whole face. A face a crop leaves
//! nothing of is like a hidden one.

use std::collections::HashMap;
use std::sync::Arc;

use glam::{Mat4, Quat, Vec3};
use rayon::prelude::*;

use super::parts::{PreviewParts, triangles_where};
use super::{FaceChange, FaceFlag, Placed, PlacedPrimitive, bit};
use crate::bounds::points_box;
use crate::crop::Crop;
use crate::crop::triangles::CutTriangles;
use crate::mesh::{Id, Mesh, MeshScene, Primitive};
use crate::{Batch, Command, Document, LayerContent, SetLayer, Snapshot, boxed};

impl Snapshot {
    /// What `crop` leaves of mesh layer `layer`'s faces, in parts, for
    /// drawing it: the primitives it cuts something off, without their
    /// hidden faces. The others are drawn as they are. Whether the layer
    /// and its nodes are shown doesn't matter.
    pub fn cropped_faces(&self, layer: usize, crop: &Crop) -> Vec<PreviewParts> {
        let Some(scene) = self.layers()[layer].mesh_scene() else {
            return Vec::new();
        };
        primitives(scene)
            .par_iter()
            .filter_map(|(node, p, to_layer)| {
                let cut = CutTriangles::new(p, *to_layer, crop)?;
                let key = PlacedPrimitive {
                    layer,
                    node: *node,
                    primitive: p.id,
                };
                let hidden = self.faces().hidden.get(&key);
                let shown = |t: usize| hidden.is_none_or(|h| !h.contains(t));
                let patch = cut.primitive_of(|t| shown(t) && !cut.is_whole(t));
                let (patch, patch_faces) = patch.unzip();
                Some(PreviewParts {
                    key,
                    kept: triangles_where(p, |t| shown(t) && cut.is_whole(t)),
                    moved: None,
                    patch,
                    patch_faces: patch_faces.unwrap_or_default(),
                })
            })
            .collect()
    }

    /// `placed`'s faces that aren't shown, as words
    /// ([`FaceBits::words`](super::FaceBits::words)): hidden, or cut away by
    /// its layer's crop. `None` if there are none.
    pub fn unshown_faces(&self, placed: &Placed<'_>) -> Option<Vec<u32>> {
        let hidden = self.faces().hidden.get(&placed.key);
        either(hidden.map(|h| h.words.clone()), self.cut_away(placed))
    }

    /// `placed`'s faces that can't be selected, as words: those not shown,
    /// and the locked ones. `None` if there are none.
    pub fn blocked_faces(&self, placed: &Placed<'_>) -> Option<Vec<u32>> {
        either(self.faces().blocked(&placed.key), self.cut_away(placed))
    }

    /// How many faces of mesh layer `layer` applying `crop` cuts or deletes.
    pub fn faces_cut(&self, layer: usize, crop: &Crop) -> usize {
        let Some(scene) = self.layers()[layer].mesh_scene() else {
            return 0;
        };
        primitives(scene)
            .par_iter()
            .filter_map(|(_, p, to_layer)| CutTriangles::new(p, *to_layer, crop))
            .map(|cut| cut.count())
            .sum()
    }

    /// What `crop` cuts off `placed`, if anything.
    pub(super) fn cut<'a>(&self, placed: &Placed<'a>, crop: &Crop) -> Option<CutTriangles<'a>> {
        let to_layer = self.layer_matrix(placed.key.layer).inverse() * placed.matrix;
        CutTriangles::new(placed.primitive, to_layer, crop)
    }

    /// What its layer's crop cuts off `placed`, if anything.
    pub(super) fn cut_by_layer<'a>(&self, placed: &Placed<'a>) -> Option<CutTriangles<'a>> {
        let crop = self.layers()[placed.key.layer].crop.as_ref();
        self.cut(placed, crop.filter(|c| c.is_on())?)
    }

    /// The faces its layer's crop leaves nothing of, as words.
    fn cut_away(&self, placed: &Placed<'_>) -> Option<Vec<u32>> {
        self.cut_by_layer(placed).map(|cut| gone(&cut, placed))
    }
}

/// The faces of `placed` that `cut` leaves nothing of, as words.
fn gone(cut: &CutTriangles<'_>, placed: &Placed<'_>) -> Vec<u32> {
    let triangles = placed.primitive.triangle_count();
    let mut words = vec![0u32; triangles.div_ceil(32)];
    for t in (0..triangles).filter(|&t| cut.is_gone(t)) {
        words[t / 32] |= 1 << (t % 32);
    }
    words
}

/// The bits set in either.
fn either(a: Option<Vec<u32>>, b: Option<Vec<u32>>) -> Option<Vec<u32>> {
    let (Some(a), Some(b)) = (&a, &b) else {
        return a.or(b);
    };
    let word = |words: &[u32], i: usize| words.get(i).copied().unwrap_or(0);
    let words = 0..a.len().max(b.len());
    Some(words.map(|i| word(a, i) | word(b, i)).collect())
}

/// Every primitive of `scene`, hidden nodes' too, with its node and where
/// that puts it in the layer.
fn primitives(scene: &MeshScene) -> Vec<(usize, &Primitive, Mat4)> {
    let nodes = scene.nodes.iter().zip(scene.resolve()).enumerate();
    nodes
        .filter_map(|(n, (node, r))| Some((n, node.mesh.as_ref()?, r.matrix)))
        .flat_map(|(n, mesh, matrix)| mesh.primitives.iter().map(move |p| (n, p, matrix)))
        .collect()
}

/// A mesh layer's `scene` as `crop` leaves it, its faces cut along the
/// volumes; `None` if it cuts nothing. What it doesn't touch stays shared
/// with `scene`.
pub fn cropped_scene(scene: &MeshScene, crop: &Crop) -> Option<MeshScene> {
    cut_scene(scene, crop).map(|(scene, _)| scene)
}

/// A primitive that took a cut one's place.
struct Replacement {
    node: usize,
    old: Id,
    new: Id,
    /// For each triangle, the old one's it's (a part) of.
    faces: Vec<u32>,
}

/// What a crop leaves of a primitive, if anything, and for each triangle the
/// one it's (a part) of.
type Left = Option<(Primitive, Vec<u32>)>;

/// [`cropped_scene`], and the primitives in it that took cut ones' places.
fn cut_scene(scene: &MeshScene, crop: &Crop) -> Option<(MeshScene, Vec<Replacement>)> {
    // By node and id, what's left of each primitive cut.
    let mut cuts: HashMap<(usize, Id), Left> = primitives(scene)
        .par_iter()
        .filter_map(|(n, p, to_layer)| {
            let cut = CutTriangles::new(p, *to_layer, crop)?;
            Some(((*n, p.id), cut.primitive_of(|_| true)))
        })
        .collect();
    if cuts.is_empty() {
        return None;
    }
    let mut out = scene.clone();
    let mut replaced = Vec::new();
    for (node, n) in out.nodes.iter_mut().enumerate() {
        let Some(mesh) = &n.mesh else {
            continue;
        };
        if !mesh
            .primitives
            .iter()
            .any(|p| cuts.contains_key(&(node, p.id)))
        {
            continue;
        }
        let mut left = Vec::new();
        for p in &mesh.primitives {
            match cuts.remove(&(node, p.id)) {
                Some(Some((cut, faces))) => {
                    replaced.push(Replacement {
                        node,
                        old: p.id,
                        new: cut.id,
                        faces,
                    });
                    left.push(cut);
                }
                Some(None) => {}
                None => left.push(p.clone()),
            }
        }
        n.mesh = (!left.is_empty()).then(|| Arc::new(Mesh::new(mesh.name.clone(), left)));
    }
    Some((out, replaced))
}

/// Applies mesh layer `layer`'s crop: its faces are cut along the volumes
/// that are on, which go; those turned off stay. What's left of a selected,
/// hidden or locked face is so too. `None` if no volume is on.
pub(crate) fn apply_crop(doc: &Document, name: &str, layer: usize) -> Option<Box<dyn Command>> {
    let old = doc.layers()[layer].clone();
    let crop = old.crop.as_ref().filter(|c| c.is_on())?;
    let mut new = old.clone();
    new.crop = crop.turned_off();
    let mut flags = Vec::new();
    if let Some((scene, replaced)) = cut_scene(old.mesh_scene()?, crop) {
        new.content = LayerContent::Mesh(scene);
        for flag in [FaceFlag::Selected, FaceFlag::Hidden, FaceFlag::Locked] {
            let entries = replaced.iter().filter_map(|r| {
                let key = |primitive| PlacedPrimitive {
                    layer,
                    node: r.node,
                    primitive,
                };
                let bits = doc.faces().get(flag).get(&key(r.old))?;
                let mut words = vec![0u32; r.faces.len().div_ceil(32)];
                for (t, _) in r
                    .faces
                    .iter()
                    .enumerate()
                    .filter(|(_, f)| bits.contains(**f as usize))
                {
                    words[t / 32] |= 1 << (t % 32);
                }
                Some((key(r.new), words))
            });
            flags.extend(boxed(FaceChange::new_primitives(name, flag, entries)));
        }
    }
    let set = SetLayer {
        name: name.into(),
        index: layer,
        old,
        new,
    };
    let commands = boxed(Some(set)).into_iter().chain(flags);
    Batch::of(name, commands.collect())
}

/// Deselects the faces of mesh layer `layer` that `crop` leaves nothing of;
/// `None` if none is selected.
pub(crate) fn deselect_cut(
    doc: &Snapshot,
    name: &str,
    layer: usize,
    crop: &Crop,
) -> Option<impl Command + 'static> {
    FaceChange::from_fn(name, doc, FaceFlag::Selected, |placed, old| {
        let selected = old.iter().any(|&w| w != 0);
        let cut = (placed.key.layer == layer && selected)
            .then(|| doc.cut(placed, crop))
            .flatten();
        match cut {
            Some(cut) => (old.iter().zip(gone(&cut, placed)))
                .map(|(o, gone)| o & !gone)
                .collect(),
            None => old.to_vec(),
        }
    })
}

/// The box around the shown faces of mesh layer `layer` (or only the selected
/// ones), with a little room, so that a crop to it doesn't cut the faces that
/// lie in its sides: along the layer's axes turned by `turn`, in that frame.
pub(crate) fn fit_box(
    doc: &Snapshot,
    layer: usize,
    selected_only: bool,
    turn: Quat,
) -> Option<(Vec3, Vec3)> {
    let to_turned = Mat4::from_quat(turn.inverse()) * doc.layer_matrix(layer).inverse();
    let mut points = Vec::new();
    for placed in doc.placed_primitives() {
        if placed.key.layer != layer {
            continue;
        }
        let selected = doc.faces().selected.get(&placed.key);
        let unshown = doc.unshown_faces(&placed).unwrap_or_default();
        let m = to_turned * placed.matrix;
        let p = placed.primitive;
        for (t, corners) in p.indices.as_chunks::<3>().0.iter().enumerate() {
            let picked = !selected_only || selected.is_some_and(|s| s.contains(t));
            if picked && !bit(&unshown, t) {
                points.extend(corners.map(|i| m.transform_point3(p.positions[i as usize].into())));
            }
        }
    }
    let (lo, hi) = points_box(points);
    let room = Vec3::splat((hi - lo).max_element() * 1e-3);
    (lo.x <= hi.x).then(|| (lo - room, hi + room))
}
