//! Placed primitives drawn in parts while an edit of some of their faces is
//! previewed, so that each change of the preview makes anew only the faces
//! it reshapes or recolors: the faces it leaves as they are, and those it
//! moves whole, are index lists into the primitive's own vertices (which a
//! renderer already holds), the rest a patch with just the vertices they use.
//!
//! A patch takes every face on a vertex the edit changes, so whatever the
//! edit works out per vertex from the faces around it (normals of
//! stretched faces) comes out as it does on the whole primitive.

use std::collections::HashMap;
use std::sync::Arc;

use glam::Mat4;
use rayon::prelude::*;

use super::geometry::{MoveClasses, Moves, moved_primitive, overlaps};
use super::{FaceBits, PlacedPrimitive, bit};
use crate::Document;
use crate::mesh::{Id, Primitive};
use crate::soft::SoftField;

/// Some triangles of a placed primitive.
#[derive(Clone, Debug)]
pub struct Triangles {
    /// New for every list, so a renderer can cache what it makes of one.
    pub id: Id,
    /// Vertex indices into the primitive, three per triangle (not empty).
    pub indices: Arc<[u32]>,
    /// Which of the primitive's triangles they are: a bit each, as in
    /// [`super::FaceBits::words`].
    pub faces: Arc<[u32]>,
}

/// A placed primitive as a preview draws it: together, the parts show each
/// of its triangles that isn't hidden once.
#[derive(Clone, Debug)]
pub struct PreviewParts {
    pub key: PlacedPrimitive,
    /// Triangles drawn as they are.
    pub kept: Option<Triangles>,
    /// Triangles drawn moved whole by the previewed world-space transform
    /// (on top of where the primitive is placed).
    pub moved: Option<Triangles>,
    /// The other triangles as the edit leaves them, placed as the primitive
    /// is.
    pub patch: Option<Primitive>,
    /// For each triangle of `patch`, the primitive's triangle it is (so
    /// their flags can be shown on it).
    pub patch_faces: Vec<u32>,
}

/// The triangles of `p` that `pick` picks (by index).
pub(crate) fn triangles_where(
    p: &Primitive,
    pick: impl Fn(usize) -> bool + Sync,
) -> Option<Triangles> {
    let indices: Vec<u32> = p
        .indices
        .par_chunks_exact(3)
        .enumerate()
        .filter(|(t, _)| pick(*t))
        .flat_map_iter(|(_, tri)| tri.iter().copied())
        .collect();
    if indices.is_empty() {
        return None;
    }
    let mut faces = vec![0u32; p.triangle_count().div_ceil(32)];
    for t in (0..p.triangle_count()).filter(|&t| pick(t)) {
        faces[t / 32] |= 1 << (t % 32);
    }
    Some(Triangles {
        id: Id::new(),
        indices: indices.into(),
        faces: faces.into(),
    })
}

/// `p` (with a new id) with only the triangles `shown` marks (all with
/// `None`), and which triangles of the primitive those are (`faces` says
/// for each of `p`'s); `None` if it marks none.
fn only_shown(
    mut p: Primitive,
    faces: &[u32],
    shown: Option<&[bool]>,
) -> Option<(Primitive, Vec<u32>)> {
    p.id = Id::new();
    let Some(shown) = shown else {
        return Some((p, faces.to_vec()));
    };
    let tris = p.indices.as_chunks::<3>().0.iter().zip(shown);
    p.indices = tris
        .filter(|(_, s)| **s)
        .flat_map(|(tri, _)| *tri)
        .collect();
    let faces = faces.iter().zip(shown).filter(|(_, s)| **s);
    let faces = faces.map(|(&t, _)| t).collect();
    (!p.indices.is_empty()).then_some((p, faces))
}

/// A move of the selected faces (with soft selection, of those near them
/// too), worked out once for a preview that tries many: what each move
/// leaves and takes along whole is known before it, so [`FaceMove::parts`]
/// remakes only the faces it stretches or bends.
pub struct FaceMove {
    soft: Option<Arc<SoftField>>,
    primitives: Vec<MovingPrimitive>,
}

/// A placed primitive with faces a [`FaceMove`] moves.
struct MovingPrimitive {
    key: PlacedPrimitive,
    /// Where it is in the world.
    matrix: Mat4,
    kept: Option<Triangles>,
    moved: Option<Triangles>,
    patch: Option<Patch>,
}

/// The faces a move may stretch or bend, with only the vertices they use.
struct Patch {
    primitive: Primitive,
    /// For each triangle, the primitive's it is.
    faces: Vec<u32>,
    classes: MoveClasses,
    /// Per triangle: not hidden; `None` if none is. (Hidden faces are in
    /// the patch for the normals of the faces beside them.)
    shown: Option<Vec<bool>>,
}

impl FaceMove {
    /// The move of what is selected in `doc`, with `soft` (the field around
    /// the selection) if soft selection is on.
    pub fn new(doc: &Document, soft: Option<Arc<SoftField>>) -> Self {
        let selected: HashMap<PlacedPrimitive, &FaceBits> = doc
            .selected_faces()
            .into_iter()
            .map(|(p, bits)| (p.key, bits.as_ref()))
            .collect();
        let primitives = doc
            .placed_primitives()
            .into_iter()
            .filter_map(|placed| {
                let bits = selected.get(&placed.key).copied();
                // Soft selection also reaches primitives near the selection,
                // in its layer.
                let field = soft.as_deref().filter(|f| {
                    f.layer == placed.key.layer && overlaps(f, placed.primitive, placed.matrix)
                });
                if bits.is_none() && field.is_none() {
                    return None;
                }
                MovingPrimitive::new(doc, placed, bits, field)
            })
            .collect();
        Self { soft, primitives }
    }

    /// Nothing moves.
    pub fn is_empty(&self) -> bool {
        self.primitives.is_empty()
    }

    /// The primitives with faces the move moves, as `world_delta` (a
    /// world-space transform) moves them: as [`super::transform_selected_faces`]
    /// would leave them.
    pub fn parts(&self, world_delta: Mat4) -> Vec<PreviewParts> {
        self.primitives
            .par_iter()
            .map(|m| {
                let patch = m.patch.as_ref().and_then(|patch| {
                    let moves = Moves {
                        matrix: m.matrix,
                        world_delta,
                        soft: self.soft.as_deref(),
                    };
                    let moved = moved_primitive(&patch.primitive, &patch.classes, moves);
                    let p = moved.unwrap_or_else(|| patch.primitive.clone());
                    only_shown(p, &patch.faces, patch.shown.as_deref())
                });
                let (patch, patch_faces) = patch.unzip();
                PreviewParts {
                    key: m.key,
                    kept: m.kept.clone(),
                    moved: m.moved.clone(),
                    patch,
                    patch_faces: patch_faces.unwrap_or_default(),
                }
            })
            .collect()
    }
}

impl MovingPrimitive {
    /// What a move of the faces `bits` marks of `placed` (and with
    /// `field`, of those near the selection) changes; `None` if none.
    fn new(
        doc: &Document,
        placed: super::Placed<'_>,
        bits: Option<&FaceBits>,
        field: Option<&SoftField>,
    ) -> Option<Self> {
        let p = placed.primitive;
        let blocked = doc.blocked_faces(&placed);
        let classes = MoveClasses::new(p, bits, blocked.as_deref(), field.is_some());
        // Vertices soft selection may move: by any move, the same ones.
        let reach: Vec<bool> = match field {
            Some(field) => p
                .positions
                .par_iter()
                .zip(classes.moved.par_iter().zip(&classes.held))
                .map(|(&v, (&moved, &held))| {
                    let world = placed.matrix.transform_point3(v.into());
                    !moved && !held && field.weight(world).0 > 0.0
                })
                .collect(),
            None => vec![false; p.positions.len()],
        };
        if !classes.moved.contains(&true) && !reach.contains(&true) {
            return None;
        }
        let triangles = p.indices.as_chunks::<3>().0;
        // The corners of the faces a move may stretch (some corners moved
        // whole, not all) or bend (some moved by soft selection): those
        // whose normals it may make anew.
        let mut reshaped = vec![false; p.positions.len()];
        for tri in triangles {
            let whole = tri.iter().filter(|&&i| classes.moved[i as usize]).count();
            if (whole > 0 && whole < 3) || tri.iter().any(|&i| reach[i as usize]) {
                tri.iter().for_each(|&i| reshaped[i as usize] = true);
            }
        }
        let in_patch: Vec<bool> = triangles
            .iter()
            .map(|tri| tri.iter().any(|&i| reshaped[i as usize]))
            .collect();
        let unshown = doc.unshown_faces(&placed);
        let shown = |t: usize| unshown.as_ref().is_none_or(|u| !bit(u, t));
        // A face outside the patch moves whole or not at all: its first
        // corner tells which.
        let moves_whole = |t: usize| classes.moved[p.indices[3 * t] as usize];
        let kept = triangles_where(p, |t| !in_patch[t] && shown(t) && !moves_whole(t));
        let moved = triangles_where(p, |t| !in_patch[t] && shown(t) && moves_whole(t));
        let patch = p
            .subset_with_vertices(&in_patch)
            .map(|(primitive, used)| Patch {
                primitive,
                faces: (0..triangles.len() as u32)
                    .filter(|&t| in_patch[t as usize])
                    .collect(),
                classes: classes.pick(&used),
                shown: unshown.as_ref().map(|_| {
                    (0..triangles.len())
                        .filter(|&t| in_patch[t])
                        .map(shown)
                        .collect()
                }),
            });
        Some(Self {
            key: placed.key,
            matrix: placed.matrix,
            kept,
            moved,
            patch,
        })
    }
}

#[cfg(test)]
mod tests {
    use glam::{Mat3, Vec3};

    use super::*;
    use crate::faces::tests::{doc, edit, grid, select_only, set};
    use crate::faces::transform_selected_faces;
    use crate::{Faces, History, StateChange};

    /// A triangle as seen in the world: its corners' positions and
    /// normals, wound as it faces, from its smallest corner.
    type Seen = [[f32; 6]; 3];

    fn seen(corners: [u32; 3], p: &Primitive, matrix: Mat4) -> Seen {
        let normals = Mat3::from_mat4(matrix).inverse().transpose();
        let mut out = corners.map(|i| {
            let v = matrix.transform_point3(p.positions[i as usize].into());
            let n = (normals * Vec3::from(p.normals[i as usize])).normalize();
            [v.x, v.y, v.z, n.x, n.y, n.z]
        });
        if matrix.determinant() < 0.0 {
            out.swap(1, 2);
        }
        let first = (0..3)
            .min_by(|&a, &b| out[a].partial_cmp(&out[b]).unwrap())
            .unwrap();
        out.rotate_left(first);
        out
    }

    fn seen_all(indices: &[u32], p: &Primitive, matrix: Mat4) -> Vec<Seen> {
        let tris = indices.as_chunks::<3>().0;
        tris.iter().map(|tri| seen(*tri, p, matrix)).collect()
    }

    /// The shown faces of `doc`, as seen.
    fn shown(doc: &Document) -> Vec<Seen> {
        let mut out = Vec::new();
        for placed in doc.placed_primitives() {
            let hidden = doc.faces().hidden.get(&placed.key);
            let p = placed.primitive;
            for (t, tri) in p.indices.as_chunks::<3>().0.iter().enumerate() {
                if hidden.is_none_or(|h| !h.contains(t)) {
                    out.push(seen(*tri, p, placed.matrix));
                }
            }
        }
        out
    }

    /// The faces of `doc` as `parts` show them moved by `delta`.
    fn previewed(doc: &Document, parts: &[PreviewParts], delta: Mat4) -> Vec<Seen> {
        let mut out = Vec::new();
        for placed in doc.placed_primitives() {
            let (p, matrix) = (placed.primitive, placed.matrix);
            let Some(parts) = parts.iter().find(|x| x.key == placed.key) else {
                let hidden = doc.faces().hidden.get(&placed.key);
                for (t, tri) in p.indices.as_chunks::<3>().0.iter().enumerate() {
                    if hidden.is_none_or(|h| !h.contains(t)) {
                        out.push(seen(*tri, p, matrix));
                    }
                }
                continue;
            };
            if let Some(kept) = &parts.kept {
                out.extend(seen_all(&kept.indices, p, matrix));
            }
            if let Some(moved) = &parts.moved {
                out.extend(seen_all(&moved.indices, p, delta * matrix));
            }
            if let Some(patch) = &parts.patch {
                out.extend(seen_all(&patch.indices, patch, matrix));
            }
        }
        out
    }

    /// Whether `a` and `b` hold the same triangles, in any order.
    fn same(mut a: Vec<Seen>, b: Vec<Seen>) {
        assert_eq!(a.len(), b.len());
        for t in &b {
            let close = |s: &Seen| {
                s.iter()
                    .flatten()
                    .zip(t.iter().flatten())
                    .all(|(x, y)| (x - y).abs() < 1e-4)
            };
            let i = a.iter().position(close);
            assert!(i.is_some(), "{t:?} not in the preview");
            a.swap_remove(i.unwrap());
        }
    }

    /// Previews `delta` on `doc`'s selection, then checks that moving it
    /// leaves what the preview showed.
    fn preview_matches_the_move(doc: &mut Document, delta: Mat4, soft: Option<Arc<SoftField>>) {
        let plan = FaceMove::new(doc, soft.clone());
        assert!(!plan.is_empty());
        let parts = plan.parts(delta);
        let shown_before = previewed(doc, &parts, delta);
        let commands = transform_selected_faces(doc, delta, "Move", soft.as_deref());
        let h = &mut History::default();
        h.execute(
            doc,
            Box::new(crate::Batch {
                name: "Move".into(),
                commands,
            }),
        );
        same(shown_before, shown(doc));
    }

    /// A 16 × 16 grid with the 4 × 4 quads in its middle (columns and rows
    /// 6..10) selected, a face beside them hidden and its last row locked.
    fn selected_grid() -> Document {
        let mut doc = doc(vec![grid(16, 0.0)]);
        let key = doc.placed_primitives()[0].key;
        let h = &mut History::default();
        // A word per row of quads (two triangles each).
        let mark = |rows: &[(usize, u32)]| {
            let mut words = vec![0; 16];
            rows.iter().for_each(|&(row, bits)| words[row] = bits);
            select_only(key, words)
        };
        edit(h, &mut doc, mark(&[(15, u32::MAX)]));
        edit(h, &mut doc, set(Faces::Selected, StateChange::Lock));
        // The first triangle of the quad at column 5, row 6.
        edit(h, &mut doc, mark(&[(6, 1 << 10)]));
        edit(h, &mut doc, set(Faces::Selected, StateChange::Hide));
        let block = 0xff << 12;
        edit(
            h,
            &mut doc,
            mark(&[(6, block), (7, block), (8, block), (9, block)]),
        );
        assert_eq!(doc.selected_face_count(), 32);
        doc
    }

    #[test]
    fn previewed_moves_show_what_the_move_leaves() {
        let turn = Mat4::from_rotation_z(0.4) * Mat4::from_translation(Vec3::new(0.1, 0.0, 0.5));
        let mirror = Mat4::from_scale(Vec3::new(-1.0, 1.0, 1.0));
        for delta in [Mat4::from_translation(Vec3::Z), turn, mirror] {
            let mut doc = selected_grid();
            let plan = FaceMove::new(&doc, None);
            let parts = plan.parts(delta);
            // Only the faces near the selection's edge are made anew (some
            // of the 8 × 8 quads around the 2 × 2 in the middle of it), the
            // 2 × 2 are moved whole.
            let patch = parts[0].patch.as_ref().unwrap();
            assert!(patch.triangle_count() < 120, "{}", patch.triangle_count());
            assert_eq!(parts[0].moved.as_ref().unwrap().indices.len(), 8 * 3);
            // Each part says which faces it shows.
            for t in [&parts[0].kept, &parts[0].moved].into_iter().flatten() {
                let count: u32 = t.faces.iter().map(|w| w.count_ones()).sum();
                assert_eq!(count as usize * 3, t.indices.len());
            }
            assert_eq!(parts[0].patch_faces.len(), patch.triangle_count());
            preview_matches_the_move(&mut doc, delta, None);
        }
    }

    #[test]
    fn previewed_soft_moves_show_what_the_move_leaves() {
        let mut doc = selected_grid();
        let field = Arc::new(SoftField::around_selection(&doc, 0.6).unwrap());
        preview_matches_the_move(&mut doc, Mat4::from_translation(Vec3::Z), Some(field));
    }
}
