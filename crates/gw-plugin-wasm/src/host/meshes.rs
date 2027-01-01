//! What a plugin reads of the document's meshes: a layer's scene, the
//! primitives its nodes place, by the app's ids, and what's true of their
//! faces.

use gw_plugin_api::gw_core::Snapshot;
use gw_plugin_api::gw_core::faces::{FaceFlag, FaceHits, PlacedPrimitive};
use gw_plugin_api::gw_core::mesh::{Id, MeshScene, Primitive};

use crate::bindings::gausswerk::plugin::host::FaceState;
use crate::bindings::gausswerk::plugin::types::FaceBits;

/// A primitive of a node's mesh.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Part {
    /// The app's id for it.
    pub id: Id,
    pub triangles: u32,
}

/// The faces of a placed primitive with each flag, as
/// [`FaceBits::words`](gw_plugin_api::gw_core::faces::FaceBits::words);
/// empty for none.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Flags<'a> {
    pub selected: &'a [u32],
    pub hidden: &'a [u32],
    pub locked: &'a [u32],
}

impl<'a> Flags<'a> {
    pub(super) fn of(doc: &'a Snapshot, key: &PlacedPrimitive) -> Self {
        let words = |flag| {
            let bits = doc.faces().get(flag).get(key);
            bits.map_or(&[][..], |bits| &bits.words)
        };
        Self {
            selected: words(FaceFlag::Selected),
            hidden: words(FaceFlag::Hidden),
            locked: words(FaceFlag::Locked),
        }
    }

    /// What's true of triangle `t`.
    pub(super) fn state(&self, t: usize) -> FaceState {
        let mut state = FaceState::empty();
        for (words, flag) in [
            (self.selected, FaceState::SELECTED),
            (self.hidden, FaceState::HIDDEN),
            (self.locked, FaceState::LOCKED),
        ] {
            if words.get(t / 32).is_some_and(|w| w >> (t % 32) & 1 != 0) {
                state |= flag;
            }
        }
        state
    }
}

/// Primitive `primitive` of node `node`'s mesh in layer `layer`, and where
/// it's placed.
pub(crate) fn placed(
    doc: &Snapshot,
    layer: u32,
    node: u32,
    primitive: u32,
) -> Option<(PlacedPrimitive, Part)> {
    let (layer, node) = (layer as usize, node as usize);
    let part = Part::of(doc, layer, node, primitive as usize)?;
    let key = PlacedPrimitive {
        layer,
        node,
        primitive: part.id,
    };
    Some((key, part))
}

/// The number of `key`'s primitive in its node's mesh, if it's still there.
pub(crate) fn number_of(doc: &Snapshot, key: &PlacedPrimitive) -> Option<u32> {
    let at = |p: &Primitive| p.id == key.primitive;
    Some(primitives_of(doc, key)?.iter().position(at)? as u32)
}

/// `key`'s primitive, if it's still there.
pub(crate) fn primitive_of<'a>(doc: &'a Snapshot, key: &PlacedPrimitive) -> Option<&'a Primitive> {
    let mut primitives = primitives_of(doc, key)?.iter();
    primitives.find(|p| p.id == key.primitive)
}

/// Those of the mesh of `key`'s node.
fn primitives_of<'a>(doc: &'a Snapshot, key: &PlacedPrimitive) -> Option<&'a [Primitive]> {
    let node = scene_of(doc, key.layer)?.nodes.get(key.node)?;
    Some(&node.mesh.as_ref()?.primitives)
}

/// `hits` by the numbers a plugin knows them by.
pub(crate) fn numbered(doc: &Snapshot, hits: &FaceHits) -> Vec<FaceBits> {
    let mut faces: Vec<FaceBits> = hits
        .iter()
        .filter_map(|(key, words)| {
            Some(FaceBits {
                layer: key.layer as u32,
                node: key.node as u32,
                primitive: number_of(doc, key)?,
                bits: words.clone(),
            })
        })
        .collect();
    faces.sort_unstable_by_key(|f| (f.layer, f.node, f.primitive));
    faces
}

/// Layer `layer`'s scene, if it holds meshes.
pub(super) fn scene_of(doc: &Snapshot, layer: usize) -> Option<&MeshScene> {
    doc.layers().get(layer).filter(|l| !l.removed)?.mesh_scene()
}

impl Part {
    fn of(doc: &Snapshot, layer: usize, node: usize, primitive: usize) -> Option<Self> {
        let mesh = scene_of(doc, layer)?.nodes.get(node)?.mesh.as_ref()?;
        mesh.primitives.get(primitive).map(|p| Self {
            id: p.id,
            triangles: p.triangle_count() as u32,
        })
    }
}
