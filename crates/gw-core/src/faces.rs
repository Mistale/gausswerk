//! Selected, hidden and locked faces of mesh layers: the mesh counterpart of
//! the splats' state flags, so the same tools and modes select triangles too.
//!
//! Meshes are shared and never changed in place, so the flags live next to
//! them, in [`Snapshot::faces`]: a bitset per flag and primitive as a node of
//! a layer places it ([`PlacedPrimitive`]; a mesh two nodes use is selected
//! in each on its own). Edits that change geometry make new primitives, which
//! start unselected (hidden and locked faces they keep carry their flags
//! over); the old entries stay, so undoing the edit brings their flags back.
//!
//! As with splats, hidden faces aren't drawn, and neither hidden nor locked
//! ones can be selected (so no edit touches them), nor those a crop cuts
//! away (`crop.rs`).
//!
//! Which faces a selection hits is worked out on the CPU ([`FaceStroke`],
//! `stroke.rs`); the edits that change geometry are in `geometry.rs`.

use std::collections::HashMap;
use std::sync::Arc;

use glam::Mat4;

use crate::mesh::{Id, Mesh, MeshScene, Primitive};
use crate::{Batch, Command, Document, Snapshot};

mod crop;
mod geometry;
mod stroke;
pub use self::crop::cropped_scene;
pub(crate) use self::crop::{apply_crop, deselect_cut, fit_box};
pub use self::geometry::{Replaced, copy_selected_faces};
pub(crate) use self::geometry::{
    carry_flags, delete_faces_where, split_off_faces_where, transform_selected_faces,
};
pub use self::stroke::{FaceStroke, NO_FACE, render_faces, triangle_distance};
mod parts;
pub(crate) use self::parts::triangles_where;
pub use self::parts::{FaceMove, PreviewParts, Triangles};

/// A primitive where a node of a mesh layer places it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PlacedPrimitive {
    pub layer: usize,
    pub node: usize,
    pub primitive: Id,
}

/// One placed primitive's triangles with a flag: bit `t % 32` of word
/// `t / 32` is set if triangle `t` has it.
#[derive(Debug, PartialEq)]
pub struct FaceBits {
    /// New for every set, so a renderer can cache what it makes of one.
    pub id: Id,
    pub words: Vec<u32>,
}

impl FaceBits {
    fn new(words: Vec<u32>) -> Self {
        Self {
            id: Id::new(),
            words,
        }
    }

    pub fn contains(&self, triangle: usize) -> bool {
        bit(&self.words, triangle)
    }

    pub fn count(&self) -> usize {
        self.words.iter().map(|w| w.count_ones() as usize).sum()
    }
}

/// A per-face state, like the splats' [`crate::SplatState`] flags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FaceFlag {
    Selected,
    /// Not drawn, and can't be selected.
    Hidden,
    /// Drawn, but can't be selected.
    Locked,
}

/// The triangles of every mesh layer that have one flag (see the module
/// documentation).
#[derive(Clone, Debug, Default)]
pub struct FaceSet {
    sets: HashMap<PlacedPrimitive, Arc<FaceBits>>,
}

impl FaceSet {
    /// The flagged triangles of `key`, if it has any (whether or not a
    /// layer still places it).
    pub fn get(&self, key: &PlacedPrimitive) -> Option<&Arc<FaceBits>> {
        self.sets.get(key)
    }

    /// Every placed primitive with a set, in no particular order.
    pub fn iter(&self) -> impl Iterator<Item = (&PlacedPrimitive, &Arc<FaceBits>)> {
        self.sets.iter()
    }

    /// The flags of `key`'s `triangles` triangles as words, all clear if
    /// it has none.
    pub(crate) fn words(&self, key: &PlacedPrimitive, triangles: usize) -> Vec<u32> {
        let mut words = self.get(key).map_or_else(Vec::new, |b| b.words.clone());
        words.resize(triangles.div_ceil(32), 0);
        words
    }

    fn replace(
        &mut self,
        key: PlacedPrimitive,
        bits: Option<Arc<FaceBits>>,
    ) -> Option<Arc<FaceBits>> {
        match bits {
            Some(bits) => self.sets.insert(key, bits),
            None => self.sets.remove(&key),
        }
    }
}

/// The flags of every mesh layer's faces, a [`FaceSet`] each.
#[derive(Clone, Debug, Default)]
pub struct FaceStates {
    pub selected: FaceSet,
    pub hidden: FaceSet,
    pub locked: FaceSet,
}

impl FaceStates {
    pub fn get(&self, flag: FaceFlag) -> &FaceSet {
        match flag {
            FaceFlag::Selected => &self.selected,
            FaceFlag::Hidden => &self.hidden,
            FaceFlag::Locked => &self.locked,
        }
    }

    /// Gives `key` the `flag` bits `words` (one per triangle, as in
    /// [`FaceBits::words`]), or none if all are clear. For building a
    /// document's flags, as a project is read: edits go through
    /// [`Edit`](crate::Edit)s, for undo.
    pub fn set(&mut self, flag: FaceFlag, key: PlacedPrimitive, words: Vec<u32>) {
        let bits = words
            .iter()
            .any(|&w| w != 0)
            .then(|| Arc::new(FaceBits::new(words)));
        self.get_mut(flag).replace(key, bits);
    }

    fn get_mut(&mut self, flag: FaceFlag) -> &mut FaceSet {
        match flag {
            FaceFlag::Selected => &mut self.selected,
            FaceFlag::Hidden => &mut self.hidden,
            FaceFlag::Locked => &mut self.locked,
        }
    }

    /// `key`'s hidden or locked faces (which can't be selected) as words;
    /// `None` if it has none.
    pub fn blocked(&self, key: &PlacedPrimitive) -> Option<Vec<u32>> {
        let (hidden, locked) = (self.hidden.get(key), self.locked.get(key));
        if hidden.is_none() && locked.is_none() {
            return None;
        }
        // A `fn` rather than a closure: its signature ties the returned
        // slice's lifetime to the argument's, which closures can't spell.
        fn words(b: Option<&Arc<FaceBits>>) -> &[u32] {
            b.map_or(&[], |b| &b.words)
        }
        let (h, l) = (words(hidden), words(locked));
        Some(
            (0..h.len().max(l.len()))
                .map(|i| h.get(i).copied().unwrap_or(0) | l.get(i).copied().unwrap_or(0))
                .collect(),
        )
    }
}

/// Face counts by flag (see [`Snapshot::face_counts`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FaceCounts {
    pub selected: usize,
    pub hidden: usize,
    pub locked: usize,
}

/// The faces of a placed primitive left to draw while some are hidden.
#[derive(Clone, Debug)]
pub struct DrawnFaces {
    pub key: PlacedPrimitive,
    /// The hidden set's [`FaceBits::id`]: new whenever it changes.
    pub id: Id,
    /// The shown triangles' vertex indices into the primitive (empty if
    /// all are hidden).
    pub indices: Vec<u32>,
}

/// A primitive as a layer places it, see [`Snapshot::placed_primitives`].
#[derive(Clone, Copy)]
pub struct Placed<'a> {
    pub key: PlacedPrimitive,
    pub primitive: &'a Primitive,
    /// Its local-to-world transform: the layer's and the nodes'.
    pub matrix: Mat4,
}

impl Snapshot {
    /// The primitives of the visible nodes of shown mesh layers: the faces
    /// that can be selected.
    pub fn placed_primitives(&self) -> Vec<Placed<'_>> {
        let mut out = Vec::new();
        for (layer, l) in self.layers().iter().enumerate() {
            let Some(scene) = l.mesh_scene().filter(|_| l.is_shown()) else {
                continue;
            };
            let model = self.layer_matrix(layer);
            for (node, (n, r)) in scene.nodes.iter().zip(scene.resolve()).enumerate() {
                let Some(mesh) = n.mesh.as_ref().filter(|_| r.visible) else {
                    continue;
                };
                for p in &mesh.primitives {
                    out.push(Placed {
                        key: PlacedPrimitive {
                            layer,
                            node,
                            primitive: p.id,
                        },
                        primitive: p,
                        matrix: model * r.matrix,
                    });
                }
            }
        }
        out
    }

    /// The placed primitives with selected faces, and their selection.
    pub fn selected_faces(&self) -> Vec<(Placed<'_>, &Arc<FaceBits>)> {
        self.flagged_faces(FaceFlag::Selected)
    }

    /// The placed primitives with faces flagged `flag`, and those faces.
    pub fn flagged_faces(&self, flag: FaceFlag) -> Vec<(Placed<'_>, &Arc<FaceBits>)> {
        let set = self.faces().get(flag);
        self.placed_primitives()
            .into_iter()
            .filter_map(|p| Some((p, set.get(&p.key)?)))
            .collect()
    }

    pub fn selected_face_count(&self) -> usize {
        self.selected_faces().iter().map(|(_, b)| b.count()).sum()
    }

    /// Placed faces counted by flag.
    pub fn face_counts(&self) -> FaceCounts {
        let count = |flag| {
            self.flagged_faces(flag)
                .iter()
                .map(|(_, b)| b.count())
                .sum()
        };
        FaceCounts {
            selected: count(FaceFlag::Selected),
            hidden: count(FaceFlag::Hidden),
            locked: count(FaceFlag::Locked),
        }
    }

    /// The faces left to draw of each placed primitive with hidden faces.
    pub fn drawn_faces(&self) -> Vec<DrawnFaces> {
        self.flagged_faces(FaceFlag::Hidden)
            .into_iter()
            .map(|(placed, hidden)| {
                let shown: Vec<u32> = hidden.words.iter().map(|w| !w).collect();
                DrawnFaces {
                    key: placed.key,
                    id: hidden.id,
                    indices: marked_indices(placed.primitive, &shown),
                }
            })
            .collect()
    }

    /// Mesh layer `layer`'s scene without its hidden faces, and cut by its
    /// crop (as drawn and exported); the scene itself if that's all of it.
    pub fn scene_as_shown(&self, layer: usize) -> Option<std::borrow::Cow<'_, MeshScene>> {
        let scene = self.scene_unhidden(layer)?;
        let crop = self.layers()[layer].crop.as_ref();
        Some(match crop.and_then(|crop| cropped_scene(&scene, crop)) {
            Some(cropped) => std::borrow::Cow::Owned(cropped),
            None => scene,
        })
    }

    /// Mesh layer `layer`'s scene without its hidden faces.
    fn scene_unhidden(&self, layer: usize) -> Option<std::borrow::Cow<'_, MeshScene>> {
        let scene = self.layers().get(layer)?.mesh_scene()?;
        let hidden: HashMap<(usize, Id), &FaceBits> = self
            .flagged_faces(FaceFlag::Hidden)
            .into_iter()
            .filter(|(p, _)| p.key.layer == layer)
            .map(|(p, bits)| ((p.key.node, p.key.primitive), bits.as_ref()))
            .collect();
        if hidden.is_empty() {
            return Some(std::borrow::Cow::Borrowed(scene));
        }
        let mut out = scene.clone();
        for (n, node) in scene.nodes.iter().enumerate() {
            let Some(mesh) = &node.mesh else {
                continue;
            };
            if !mesh
                .primitives
                .iter()
                .any(|p| hidden.contains_key(&(n, p.id)))
            {
                continue;
            }
            let primitives: Vec<Primitive> = mesh
                .primitives
                .iter()
                .filter_map(|p| match hidden.get(&(n, p.id)) {
                    Some(bits) => {
                        let shown: Vec<bool> =
                            (0..p.triangle_count()).map(|t| !bits.contains(t)).collect();
                        p.subset(&shown)
                    }
                    None => Some(p.clone()),
                })
                .collect();
            out.nodes[n].mesh = (!primitives.is_empty())
                .then(|| Arc::new(Mesh::new(mesh.name.clone(), primitives)));
        }
        Some(std::borrow::Cow::Owned(out))
    }
}

/// Hit triangles per placed primitive, as bitsets like [`FaceBits::words`].
pub type FaceHits = HashMap<PlacedPrimitive, Vec<u32>>;

/// Changes which faces have a flag. Swapping is its own inverse, so apply
/// and revert are the same operation.
pub(crate) struct FaceChange {
    name: String,
    flag: FaceFlag,
    changes: Vec<(PlacedPrimitive, Option<Arc<FaceBits>>)>,
}

impl FaceChange {
    /// Gives each placed primitive the `flag` bits `new_words(placed, old)`
    /// makes of its current ones (one bit per triangle, as in
    /// [`FaceBits::words`]). Returns `None` if nothing changes.
    pub(crate) fn from_fn(
        name: impl Into<String>,
        doc: &Snapshot,
        flag: FaceFlag,
        new_words: impl Fn(&Placed<'_>, &[u32]) -> Vec<u32>,
    ) -> Option<Self> {
        let mut changes = Vec::new();
        let set = doc.faces().get(flag);
        for placed in doc.placed_primitives() {
            let triangles = placed.primitive.triangle_count();
            let none = vec![0; triangles.div_ceil(32)];
            let old = set.get(&placed.key).map_or(&none, |b| &b.words);
            let mut words = new_words(&placed, old);
            words.resize(none.len(), 0);
            if triangles % 32 != 0
                && let Some(last) = words.last_mut()
            {
                *last &= (1 << (triangles % 32)) - 1;
            }
            if words != *old {
                let bits = words.iter().any(|&w| w != 0);
                changes.push((placed.key, bits.then(|| Arc::new(FaceBits::new(words)))));
            }
        }
        (!changes.is_empty()).then(|| Self {
            name: name.into(),
            flag,
            changes,
        })
    }

    /// Gives primitives no layer places yet (made by the same edit) these
    /// `flag` bits; `None` if none are set.
    fn new_primitives(
        name: impl Into<String>,
        flag: FaceFlag,
        entries: impl IntoIterator<Item = (PlacedPrimitive, Vec<u32>)>,
    ) -> Option<Self> {
        let changes: Vec<_> = entries
            .into_iter()
            .filter(|(_, words)| words.iter().any(|&w| w != 0))
            .map(|(key, words)| (key, Some(Arc::new(FaceBits::new(words)))))
            .collect();
        (!changes.is_empty()).then(|| Self {
            name: name.into(),
            flag,
            changes,
        })
    }

    /// Changes the selection to `new_words(placed, old)`, except of hidden
    /// and locked faces, which keep theirs.
    pub(crate) fn select(
        name: impl Into<String>,
        doc: &Document,
        new_words: impl Fn(&Placed<'_>, &[u32]) -> Vec<u32>,
    ) -> Option<Self> {
        Self::from_fn(name, doc, FaceFlag::Selected, |placed, old| {
            let mut words = new_words(placed, old);
            if let Some(blocked) = doc.blocked_faces(placed) {
                for (i, w) in words.iter_mut().enumerate() {
                    let b = blocked.get(i).copied().unwrap_or(0);
                    let o = old.get(i).copied().unwrap_or(0);
                    *w = (*w & !b) | (o & b);
                }
            }
            words
        })
    }

    fn swap(&mut self, doc: &mut Document) {
        let set = doc.faces_mut().get_mut(self.flag);
        for (key, bits) in &mut self.changes {
            *bits = set.replace(*key, bits.take());
        }
    }
}

impl Command for FaceChange {
    fn name(&self) -> &str {
        &self.name
    }

    fn apply(&mut self, doc: &mut Document) {
        self.swap(doc);
    }

    fn revert(&mut self, doc: &mut Document) {
        self.swap(doc);
    }
}

/// Flags `flag` (hidden or locked) on the selectable faces among those
/// `target` gives for each placed primitive (bits as in
/// [`FaceBits::words`]), and deselects them; `None` if there are none.
pub(crate) fn flag_faces_where(
    name: &str,
    doc: &Document,
    flag: FaceFlag,
    target: impl Fn(&Placed<'_>) -> Vec<u32>,
) -> Option<Batch> {
    let targets = selectable_targets(doc, target);
    if targets.is_empty() {
        return None;
    }
    let target = |p: &Placed<'_>| targets.get(&p.key);
    let commands: Vec<Box<dyn Command>> = [
        FaceChange::from_fn(name, doc, flag, |p, old| match target(p) {
            Some(t) => old.iter().zip(t).map(|(o, t)| o | t).collect(),
            None => old.to_vec(),
        }),
        FaceChange::from_fn(name, doc, FaceFlag::Selected, |p, old| match target(p) {
            Some(t) => old.iter().zip(t).map(|(o, t)| o & !t).collect(),
            None => old.to_vec(),
        }),
    ]
    .into_iter()
    .flatten()
    .map(|c| Box::new(c) as Box<dyn Command>)
    .collect();
    Some(Batch {
        name: name.into(),
        commands,
    })
}

/// The faces `target` gives for each placed primitive that aren't hidden or
/// locked, cut to its triangles: only primitives with some.
fn selectable_targets(
    doc: &Document,
    target: impl Fn(&Placed<'_>) -> Vec<u32>,
) -> HashMap<PlacedPrimitive, Vec<u32>> {
    doc.placed_primitives()
        .iter()
        .map(|p| {
            let triangles = p.primitive.triangle_count();
            let blocked = doc.blocked_faces(p).unwrap_or_default();
            let mut words = target(p);
            words.resize(triangles.div_ceil(32), 0);
            for (i, w) in words.iter_mut().enumerate() {
                *w &= !blocked.get(i).copied().unwrap_or(0);
            }
            if triangles % 32 != 0
                && let Some(last) = words.last_mut()
            {
                *last &= (1 << (triangles % 32)) - 1;
            }
            (p.key, words)
        })
        .filter(|(_, words)| words.iter().any(|&w| w != 0))
        .collect()
}

/// Clears `flag` (hidden or locked) on the faces `target` gives for each
/// placed primitive; `None` if none has it.
pub(crate) fn clear_faces_where(
    name: &str,
    doc: &Document,
    flag: FaceFlag,
    target: impl Fn(&Placed<'_>) -> Vec<u32>,
) -> Option<FaceChange> {
    FaceChange::from_fn(name, doc, flag, |p, old| {
        let t = target(p);
        old.iter()
            .enumerate()
            .map(|(i, &o)| o & !t.get(i).copied().unwrap_or(0))
            .collect()
    })
}

/// The vertex indices of the triangles of `primitive` that `words` marks
/// (one bit per triangle), for drawing them.
pub fn marked_indices(primitive: &Primitive, words: &[u32]) -> Vec<u32> {
    let triangles = primitive.indices.as_chunks::<3>().0;
    let mut out = Vec::new();
    for (w, &word) in words.iter().enumerate() {
        let mut rest = word;
        while rest != 0 {
            let t = w * 32 + rest.trailing_zeros() as usize;
            rest &= rest - 1;
            if let Some(tri) = triangles.get(t) {
                out.extend_from_slice(tri);
            }
        }
    }
    out
}

fn bit(words: &[u32], i: usize) -> bool {
    words.get(i / 32).is_some_and(|w| w & (1 << (i % 32)) != 0)
}

#[cfg(test)]
mod tests;
