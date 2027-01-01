//! Edits that change mesh layers' geometry through their faces: deleting,
//! splitting off, copying and moving the selected ones, with the flags of the
//! faces they keep carried over to the primitives that replace theirs.

use std::collections::HashMap;
use std::sync::Arc;

use glam::{Mat3, Mat4, Vec3};
use rayon::prelude::*;

use super::{FaceBits, FaceChange, FaceFlag, Placed, PlacedPrimitive, bit, selectable_targets};
use crate::bounds::points_box;
use crate::mesh::{Id, Mesh, MeshScene, Primitive};
use crate::soft::SoftField;
use crate::{AddLayer, Batch, Command, Document, Layer, LayerContent, SetLayer};

/// A primitive an edit replaced by another in the same node: which of its
/// triangles the new one keeps, in order (`None`: all of them).
pub struct Replaced {
    pub node: usize,
    pub old: Id,
    pub new: Id,
    pub kept: Option<Vec<bool>>,
}

/// Commands giving the primitives that replace others in layer `layer` the
/// `flags` of the triangles they keep, so hidden or locked faces (or the
/// selection, for edits that keep it) stay so through geometry edits.
pub(crate) fn carry_flags(
    name: &str,
    doc: &Document,
    layer: usize,
    replaced: &[Replaced],
    flags: &[FaceFlag],
) -> Vec<Box<dyn Command>> {
    let mut commands: Vec<Box<dyn Command>> = Vec::new();
    for &flag in flags {
        let set = doc.faces().get(flag);
        let entries = replaced.iter().filter_map(|r| {
            let old = PlacedPrimitive {
                layer,
                node: r.node,
                primitive: r.old,
            };
            let bits = set.get(&old)?;
            let words = match &r.kept {
                None => bits.words.clone(),
                Some(kept) => {
                    let mut words = vec![0u32; kept.iter().filter(|&&k| k).count().div_ceil(32)];
                    let kept_triangles = (0..kept.len()).filter(|&old_t| kept[old_t]);
                    for (t, old_t) in kept_triangles.enumerate() {
                        if bits.contains(old_t) {
                            words[t / 32] |= 1 << (t % 32);
                        }
                    }
                    words
                }
            };
            let new = PlacedPrimitive {
                primitive: r.new,
                ..old
            };
            Some((new, words))
        });
        if let Some(change) = FaceChange::new_primitives(name, flag, entries) {
            commands.push(Box::new(change));
        }
    }
    commands
}

/// Mesh layer `layer`'s scene split into its unselected faces and its
/// selected ones; `None` if none are selected. Meshes without selected
/// faces stay shared with the layer's scene (in the first part). Also
/// returns the primitives of the first part that replace others. Without
/// `with_rest`, the first part is the layer's scene as it is (and none
/// replace others): copying the selection needs no copy of the rest.
fn split_layer(
    doc: &Document,
    layer: usize,
    with_rest: bool,
) -> Option<(MeshScene, MeshScene, Vec<Replaced>)> {
    let selected: HashMap<(usize, Id), &[u32]> = doc
        .selected_faces()
        .into_iter()
        .filter(|(p, _)| p.key.layer == layer)
        .map(|(p, bits)| ((p.key.node, p.key.primitive), bits.words.as_slice()))
        .collect();
    split_layer_by(doc, layer, with_rest, &selected)
}

/// [`split_layer`], into the faces not `chosen` and those that are (bits
/// as in [`FaceBits::words`], by node and primitive).
fn split_layer_by(
    doc: &Document,
    layer: usize,
    with_rest: bool,
    chosen: &HashMap<(usize, Id), &[u32]>,
) -> Option<(MeshScene, MeshScene, Vec<Replaced>)> {
    let scene = doc.layers().get(layer)?.mesh_scene()?;
    let selected = chosen;
    if selected.is_empty() {
        return None;
    }
    let mut rest = scene.clone();
    let mut part = scene.clone();
    let mut replaced = Vec::new();
    for (n, node) in scene.nodes.iter().enumerate() {
        let Some(mesh) = &node.mesh else {
            continue;
        };
        if !mesh
            .primitives
            .iter()
            .any(|p| selected.contains_key(&(n, p.id)))
        {
            part.nodes[n].mesh = None;
            continue;
        }
        let (mut kept, mut taken) = (Vec::new(), Vec::new());
        for p in &mesh.primitives {
            let Some(bits) = selected.get(&(n, p.id)) else {
                if with_rest {
                    kept.push(p.clone());
                }
                continue;
            };
            let chosen: Vec<bool> = (0..p.triangle_count())
                .map(|t| bits.get(t / 32).is_some_and(|w| w & (1 << (t % 32)) != 0))
                .collect();
            taken.extend(p.subset(&chosen));
            if !with_rest {
                continue;
            }
            let others: Vec<bool> = chosen.iter().map(|c| !c).collect();
            if let Some(subset) = p.subset(&others) {
                replaced.push(Replaced {
                    node: n,
                    old: p.id,
                    new: subset.id,
                    kept: Some(others),
                });
                kept.push(subset);
            }
        }
        let mesh_of = |primitives: Vec<Primitive>| {
            (!primitives.is_empty()).then(|| Arc::new(Mesh::new(mesh.name.clone(), primitives)))
        };
        if with_rest {
            rest.nodes[n].mesh = mesh_of(kept);
        }
        part.nodes[n].mesh = mesh_of(taken);
    }
    Some((rest, part, replaced))
}

/// Removes the selectable faces among those `target` gives for each
/// placed primitive (bits as in [`FaceBits::words`]) from their layers'
/// meshes; `None` if there are none.
pub(crate) fn delete_faces_where(
    name: &str,
    doc: &Document,
    target: impl Fn(&Placed<'_>) -> Vec<u32>,
) -> Option<Batch> {
    let targets = selectable_targets(doc, target);
    let mut commands: Vec<Box<dyn Command>> = Vec::new();
    for (index, layer) in doc.layers().iter().enumerate() {
        let chosen: HashMap<(usize, Id), &[u32]> = targets
            .iter()
            .filter(|(k, _)| k.layer == index)
            .map(|(k, words)| ((k.node, k.primitive), words.as_slice()))
            .collect();
        let Some((rest, _, replaced)) = split_layer_by(doc, index, true, &chosen) else {
            continue;
        };
        let mut new = layer.clone();
        new.content = LayerContent::Mesh(rest);
        commands.push(Box::new(SetLayer {
            name: name.into(),
            index,
            old: layer.clone(),
            new,
        }));
        // What's left of a split primitive keeps its selection too: the
        // faces deleted needn't be the selected ones.
        commands.extend(carry_flags(
            name,
            doc,
            index,
            &replaced,
            &[FaceFlag::Hidden, FaceFlag::Locked, FaceFlag::Selected],
        ));
    }
    (!commands.is_empty()).then(|| Batch {
        name: name.into(),
        commands,
    })
}

/// Moves the selectable faces among those `target` gives for each placed
/// primitive (bits as in [`FaceBits::words`]) to a new layer per mesh layer
/// that has some (`"<name> part"`, with the same transform and settings);
/// `None` if there are none.
pub(crate) fn split_off_faces_where(
    name: &str,
    doc: &Document,
    target: impl Fn(&Placed<'_>) -> Vec<u32>,
) -> Option<Batch> {
    let targets = selectable_targets(doc, target);
    let mut commands: Vec<Box<dyn Command>> = Vec::new();
    for (index, layer) in doc.layers().iter().enumerate() {
        let chosen: HashMap<(usize, Id), &[u32]> = targets
            .iter()
            .filter(|(k, _)| k.layer == index)
            .map(|(k, words)| ((k.node, k.primitive), words.as_slice()))
            .collect();
        let Some((rest, part, replaced)) = split_layer_by(doc, index, true, &chosen) else {
            continue;
        };
        let mut new = layer.clone();
        new.content = LayerContent::Mesh(rest);
        commands.push(Box::new(SetLayer {
            name: name.into(),
            index,
            old: layer.clone(),
            new,
        }));
        // The faces left keep their selection: those split off needn't be
        // the selected ones.
        commands.extend(carry_flags(
            name,
            doc,
            index,
            &replaced,
            &[FaceFlag::Hidden, FaceFlag::Locked, FaceFlag::Selected],
        ));
        let mut split = layer.clone();
        split.name = format!("{} part", layer.name);
        split.content = LayerContent::Mesh(part);
        commands.push(Box::new(AddLayer::mesh(name, split)));
    }
    (!commands.is_empty()).then(|| Batch {
        name: name.into(),
        commands,
    })
}

/// The selected faces of each mesh layer that has some, as a layer of their
/// own: the layer (its name, transform and settings) holding only those
/// faces, leaving the document as it is. For copying: an
/// [`Edit::AddLayer`](crate::Edit::AddLayer) with `select` selects them once pasted.
pub fn copy_selected_faces(doc: &Document) -> Vec<Layer> {
    (0..doc.layers().len())
        .filter_map(|index| {
            let (_, part, _) = split_layer(doc, index, false)?;
            Some(Layer {
                content: LayerContent::Mesh(part),
                ..doc.layers()[index].clone()
            })
        })
        .collect()
}

/// Mesh layer `layer`'s scene with its selected faces moved by
/// `world_delta` (and with `soft`, the vertices near the selection too),
/// and the primitives that replace others for it (keeping all their
/// triangles); `None` if nothing in it moves.
fn move_layer_faces(
    doc: &Document,
    layer: usize,
    world_delta: Mat4,
    soft: Option<&SoftField>,
) -> Option<(MeshScene, Vec<Replaced>)> {
    let scene = doc.layers().get(layer)?.mesh_scene()?;
    let selected: HashMap<(usize, Id), &FaceBits> = doc
        .selected_faces()
        .into_iter()
        .filter(|(p, _)| p.key.layer == layer)
        .map(|(p, bits)| ((p.key.node, p.key.primitive), bits.as_ref()))
        .collect();
    // Soft selection moves only the selection's layer.
    let soft = soft.filter(|f| f.layer == layer);
    if selected.is_empty() && soft.is_none() {
        return None;
    }
    // Where each primitive of a visible node is in the world.
    let placed: HashMap<(usize, Id), Mat4> = doc
        .placed_primitives()
        .into_iter()
        .filter(|p| p.key.layer == layer)
        .map(|p| ((p.key.node, p.key.primitive), p.matrix))
        .collect();
    let mut out = scene.clone();
    let mut replaced = Vec::new();
    for (n, node) in scene.nodes.iter().enumerate() {
        let Some(mesh) = &node.mesh else {
            continue;
        };
        let mut changed = false;
        let primitives = mesh
            .primitives
            .iter()
            .map(|p| {
                let key = (n, p.id);
                let Some(&matrix) = placed.get(&key) else {
                    return p.clone();
                };
                let bits = selected.get(&key).copied();
                // Soft selection also reaches primitives near the selection.
                let soft = soft.filter(|f| overlaps(f, p, matrix));
                if bits.is_none() && soft.is_none() {
                    return p.clone();
                }
                let blocked = doc.blocked_faces(&Placed {
                    key: PlacedPrimitive {
                        layer,
                        node: n,
                        primitive: p.id,
                    },
                    primitive: p,
                    matrix,
                });
                let moves = Moves {
                    matrix,
                    world_delta,
                    soft,
                };
                let Some(moved) = move_faces(p, bits, blocked.as_deref(), moves) else {
                    return p.clone();
                };
                changed = true;
                replaced.push(Replaced {
                    node: n,
                    old: p.id,
                    new: moved.id,
                    kept: None,
                });
                moved
            })
            .collect();
        if changed {
            out.nodes[n].mesh = Some(Arc::new(Mesh::new(mesh.name.clone(), primitives)));
        }
    }
    (!replaced.is_empty()).then_some((out, replaced))
}

/// Whether primitive `p`, placed in the world by `matrix`, is (partly)
/// inside `field`'s box.
pub(super) fn overlaps(field: &SoftField, p: &Primitive, matrix: Mat4) -> bool {
    let (lo, hi) = field.bounds();
    let (a, b) = crate::bounds::transformed_box(matrix, p.min, p.max);
    a.cmple(hi).all() && b.cmpge(lo).all()
}

/// How [`move_faces`] moves a primitive.
#[derive(Clone, Copy)]
pub(super) struct Moves<'a> {
    /// Where the primitive is in the world: world = matrix · local.
    pub(super) matrix: Mat4,
    /// The move, in world space.
    pub(super) world_delta: Mat4,
    /// Soft selection's weights, if it's on.
    pub(super) soft: Option<&'a SoftField>,
}

/// A copy of `p` (with a new id) with the triangles `bits` marks moved by
/// the move. Every vertex where a moved one is moves too, so surfaces split
/// there (a box's sharp edges, texture seams) stay closed and the faces
/// beside the moved ones stretch. With soft selection, the other vertices
/// move by its weights ([`crate::soft`]), except where a `blocked` face
/// (hidden or locked; words of bits) holds them. Moved vertices' normals
/// and tangents turn along; stretched faces' vertices get normals from
/// their faces. `None` if no vertex moves.
fn move_faces(
    p: &Primitive,
    bits: Option<&FaceBits>,
    blocked: Option<&[u32]>,
    moves: Moves<'_>,
) -> Option<Primitive> {
    let classes = MoveClasses::new(p, bits, blocked, moves.soft.is_some());
    moved_primitive(p, &classes, moves)
}

/// Which vertices of a primitive a move of some of its faces takes along
/// whole, and which soft selection may not move (see [`move_faces`]).
pub(super) struct MoveClasses {
    /// Per vertex: where a moved face's corner is.
    pub(super) moved: Vec<bool>,
    /// Per vertex: where a blocked face's corner is (with soft selection).
    pub(super) held: Vec<bool>,
}

impl MoveClasses {
    pub(super) fn new(
        p: &Primitive,
        bits: Option<&FaceBits>,
        blocked: Option<&[u32]>,
        soft: bool,
    ) -> Self {
        let triangles = p.indices.as_chunks::<3>().0;
        // Positions by their bits (with -0 as 0, so they compare like floats).
        let key = |v: [f32; 3]| v.map(|c| (c + 0.0).to_bits());
        // Per vertex, whether a corner of the triangles `marked` picks is
        // where it is.
        let corners = |marked: &dyn Fn(usize) -> bool| {
            let mut at = std::collections::HashSet::new();
            for (t, tri) in triangles.iter().enumerate() {
                if marked(t) {
                    at.extend(tri.iter().map(|&i| key(p.positions[i as usize])));
                }
            }
            p.positions.iter().map(|&v| at.contains(&key(v))).collect()
        };
        let moved = match bits {
            Some(bits) => corners(&|t| bits.contains(t)),
            None => vec![false; p.positions.len()],
        };
        let held = match (soft, blocked) {
            (true, Some(words)) => corners(&|t| bit(words, t)),
            _ => vec![false; p.positions.len()],
        };
        Self { moved, held }
    }

    /// The classes of the vertices `used` names, in its order.
    pub(super) fn pick(&self, used: &[usize]) -> Self {
        Self {
            moved: used.iter().map(|&v| self.moved[v]).collect(),
            held: used.iter().map(|&v| self.held[v]).collect(),
        }
    }
}

/// A copy of `p` (with a new id) as `moves` moves the vertices `classes`
/// sorts (see [`move_faces`]); `None` if no vertex moves.
pub(super) fn moved_primitive(
    p: &Primitive,
    classes: &MoveClasses,
    moves: Moves<'_>,
) -> Option<Primitive> {
    let Moves {
        matrix,
        world_delta,
        soft,
    } = moves;
    let MoveClasses { moved, held } = classes;
    let inverse = matrix.inverse();
    let m = inverse * world_delta * matrix;
    // Soft: each other vertex's new place and the Jacobian there, both in
    // the primitive's space.
    let (to_world, to_local) = (Mat3::from_mat4(matrix), Mat3::from_mat4(inverse));
    let softened: Vec<Option<(Vec3, Mat3)>> = match soft {
        Some(field) => p
            .positions
            .par_iter()
            .zip(moved.par_iter().zip(held))
            .map(|(&v, (&rigid, &held))| {
                if rigid || held {
                    return None;
                }
                let world = matrix.transform_point3(v.into());
                let (to, jacobian) = field.deform(world_delta, world);
                (to != world).then(|| {
                    let local = inverse.transform_point3(to);
                    (local, to_local * jacobian * to_world)
                })
            })
            .collect(),
        None => vec![None; p.positions.len()],
    };
    if !moved.contains(&true) && softened.iter().all(Option::is_none) {
        return None;
    }

    let mut q = p.clone();
    q.id = Id::new();
    let linear = Mat3::from_mat4(m);
    let normal_matrix = linear.inverse().transpose();
    let mirrors = linear.determinant() < 0.0;
    for (v, _) in q.positions.iter_mut().zip(moved).filter(|(_, m)| **m) {
        *v = m.transform_point3((*v).into()).into();
    }
    for (v, s) in q.positions.iter_mut().zip(&softened) {
        if let Some((to, _)) = s {
            *v = (*to).into();
        }
    }
    // Faces moved whole by a mirroring transform would turn inside out.
    let mut stretched = vec![false; p.positions.len()];
    for tri in q.indices.as_chunks_mut::<3>().0 {
        let count = tri.iter().filter(|&&i| moved[i as usize]).count();
        let bent = tri.iter().any(|&i| softened[i as usize].is_some());
        if count == 3 && mirrors && !bent {
            tri.swap(1, 2);
        } else if bent || (count > 0 && count < 3) {
            tri.iter().for_each(|&i| stretched[i as usize] = true);
        }
    }
    let mut sums = vec![Vec3::ZERO; p.positions.len()];
    for tri in q.indices.as_chunks::<3>().0 {
        if tri.iter().any(|&i| stretched[i as usize]) {
            let [a, b, c] = tri.map(|i| Vec3::from(q.positions[i as usize]));
            // Area-weighted: the cross product's length is twice the area.
            let normal = (b - a).cross(c - a);
            tri.iter().for_each(|&i| sums[i as usize] += normal);
        }
    }
    for i in 0..q.positions.len() {
        let n = &mut q.normals[i];
        if stretched[i] {
            *n = sums[i].try_normalize().map_or(*n, Vec3::into);
        } else if moved[i] {
            *n = (normal_matrix * Vec3::from(*n))
                .normalize_or(Vec3::Y)
                .into();
        }
    }
    if let Some(tangents) = &mut q.tangents {
        for (i, t) in tangents.iter_mut().enumerate() {
            let a = match softened[i] {
                Some((_, jacobian)) => jacobian,
                None if moved[i] => linear,
                None => continue,
            };
            let xyz = (a * Vec3::new(t[0], t[1], t[2])).normalize_or(Vec3::X);
            let w = if a.determinant() < 0.0 { -t[3] } else { t[3] };
            *t = [xyz.x, xyz.y, xyz.z, w];
        }
    }
    (q.min, q.max) = points_box(q.positions.iter().copied());
    Some(q)
}

/// Moves the selected faces by `world_delta` (a world-space transform):
/// per mesh layer with selected faces, a [`SetLayer`] with new primitives,
/// which keep the old ones' flags (so the faces stay selected). With
/// `soft` (the field around the selection), the vertices near the
/// selection move too. Empty if no vertex moves.
pub(crate) fn transform_selected_faces(
    doc: &Document,
    world_delta: Mat4,
    name: &str,
    soft: Option<&SoftField>,
) -> Vec<Box<dyn Command>> {
    let mut commands: Vec<Box<dyn Command>> = Vec::new();
    for (index, layer) in doc.layers().iter().enumerate() {
        let Some((scene, replaced)) = move_layer_faces(doc, index, world_delta, soft) else {
            continue;
        };
        let mut new = layer.clone();
        new.content = LayerContent::Mesh(scene);
        commands.push(Box::new(SetLayer {
            name: name.into(),
            index,
            old: layer.clone(),
            new,
        }));
        let flags = [FaceFlag::Selected, FaceFlag::Hidden, FaceFlag::Locked];
        commands.extend(carry_flags(name, doc, index, &replaced, &flags));
    }
    commands
}
