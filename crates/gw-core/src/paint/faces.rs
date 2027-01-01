//! Painting mesh faces: the brush recolors vertices, as it does splats.
//!
//! Meshes are shared and never changed in place, so a painted primitive is
//! replaced by a copy with new vertex colors (its triangles in the same
//! order, so the faces keep their flags). The first paint bakes the
//! material's base color into the vertex colors and gives the primitive a
//! white copy of the material, so paint can reach any color (textures still
//! multiply it). Painting changes color only: opacity is the material's.

use std::collections::HashMap;
use std::sync::Arc;

use glam::{Mat3, Vec3};
use rayon::prelude::*;

use super::Paint;
use crate::faces::{
    FaceFlag, FaceHits, Placed, PlacedPrimitive, PreviewParts, Replaced, carry_flags,
    triangles_where,
};
use crate::mesh::{Id, Material, Mesh, Primitive};
use crate::{Batch, Command, Document, LayerContent, SetLayer, Snapshot, color};

/// Paint for one placed primitive.
#[derive(Clone, Debug, PartialEq)]
pub struct FacePaint {
    pub key: PlacedPrimitive,
    /// Brush weight per vertex, 0..1.
    pub weights: Vec<f32>,
    /// Only the vertices of these triangles get paint (bits as in
    /// [`crate::faces::FaceBits::words`]); vertices they share with other
    /// triangles are split off first, so paint stops sharply at their
    /// edge. `None`: every vertex.
    pub only: Option<Vec<u32>>,
}

/// The color matrix (linear RGB, stored → shown) of where `key` is placed:
/// its layer's adjustment and its node's tint; `None` if no shown layer
/// places it.
fn shown_color(doc: &Snapshot, key: &PlacedPrimitive) -> Option<Mat3> {
    let layer = doc.layers().get(key.layer).filter(|l| l.is_shown())?;
    let node = layer.mesh_scene()?.resolve().get(key.node)?.tint;
    Some(layer.adjust.matrix() * node)
}

/// Paints placed primitives' vertices with `paint` as one undoable edit;
/// `None` if nothing would change.
pub(crate) fn paint_faces(
    name: &str,
    doc: &Document,
    paint: &Paint,
    faces: &[FacePaint],
) -> Option<Batch> {
    if !paint.is_active() || !paint.recolor {
        return None;
    }
    let placed: HashMap<PlacedPrimitive, &Primitive> = doc
        .placed_primitives()
        .into_iter()
        .map(|p| (p.key, p.primitive))
        .collect();
    let mut by_layer: HashMap<usize, Vec<&FacePaint>> = HashMap::new();
    for f in faces.iter().filter(|f| f.weights.iter().any(|&w| w > 0.0)) {
        by_layer.entry(f.key.layer).or_default().push(f);
    }
    let mut commands: Vec<Box<dyn Command>> = Vec::new();
    let mut layers: Vec<_> = by_layer.into_iter().collect();
    layers.sort_by_key(|(l, _)| *l);
    for (index, paints) in layers {
        let layer = &doc.layers()[index];
        let Some(scene) = layer.mesh_scene() else {
            continue;
        };
        let mut scene = scene.clone();
        let mut replaced = Vec::new();
        for f in paints {
            let (Some(&p), Some(color)) = (placed.get(&f.key), shown_color(doc, &f.key)) else {
                continue;
            };
            let Some(mesh) = scene.nodes[f.key.node].mesh.clone() else {
                continue;
            };
            let painted = paint_primitive(p, f, paint, color);
            replaced.push(Replaced {
                node: f.key.node,
                old: p.id,
                new: painted.id,
                kept: None,
            });
            let primitives = mesh
                .primitives
                .iter()
                .map(|q| {
                    if q.id == p.id {
                        painted.clone()
                    } else {
                        q.clone()
                    }
                })
                .collect();
            scene.nodes[f.key.node].mesh = Some(Arc::new(Mesh::new(mesh.name.clone(), primitives)));
        }
        if replaced.is_empty() {
            continue;
        }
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
    (!commands.is_empty()).then(|| Batch {
        name: name.into(),
        commands,
    })
}

/// What a stroke in progress paints of the faces it hit so far (`hits`), as
/// its preview shows it: every corner of a face hit at full weight (as the
/// splats' preview, without the brush's falloff), and with
/// `only_selected`, of the selected faces alone.
pub fn stroke_face_paints(doc: &Document, hits: &FaceHits, only_selected: bool) -> Vec<FacePaint> {
    let selected = doc.faces().get(FaceFlag::Selected);
    let mut out = Vec::new();
    for placed in doc.placed_primitives() {
        let Some(hit) = hits.get(&placed.key) else {
            continue;
        };
        let only = match (only_selected, selected.get(&placed.key)) {
            (false, _) => None,
            (true, Some(s)) => Some(s.words.clone()),
            (true, None) => continue,
        };
        let painted = |t: usize| {
            let bit = |words: &[u32]| words.get(t / 32).is_some_and(|w| w >> (t % 32) & 1 != 0);
            bit(hit) && only.as_deref().is_none_or(bit)
        };
        let p = placed.primitive;
        let mut weights = vec![0.0f32; p.positions.len()];
        for (t, tri) in p.indices.as_chunks::<3>().0.iter().enumerate() {
            if painted(t) {
                tri.iter().for_each(|&v| weights[v as usize] = 1.0);
            }
        }
        out.push(FacePaint {
            key: placed.key,
            weights,
            only,
        });
    }
    out
}

/// The placed primitives `faces` paints, as `paint` would leave them, for
/// showing a stroke in progress: each in parts, the faces on a painted
/// corner made anew, the rest kept. Empty if the paint changes no color.
pub fn preview_paint(doc: &Document, paint: &Paint, faces: &[FacePaint]) -> Vec<PreviewParts> {
    if !paint.is_active() || !paint.recolor {
        return Vec::new();
    }
    let placed: HashMap<PlacedPrimitive, Placed<'_>> = doc
        .placed_primitives()
        .into_iter()
        .map(|p| (p.key, p))
        .collect();
    faces
        .par_iter()
        .filter_map(|f| {
            let (placed, color) = (placed.get(&f.key)?, shown_color(doc, &f.key)?);
            let p = placed.primitive;
            let unshown = doc.unshown_faces(placed);
            let shown = |t: usize| {
                let words = unshown.as_ref();
                words.is_none_or(|w| w.get(t / 32).is_none_or(|w| w >> (t % 32) & 1 == 0))
            };
            let painted = |v: u32| f.weights.get(v as usize).is_some_and(|&w| w > 0.0);
            let triangles = p.indices.as_chunks::<3>().0;
            // Faces on a painted corner change color, if only part way.
            let in_patch: Vec<bool> = triangles
                .iter()
                .enumerate()
                .map(|(t, tri)| shown(t) && tri.iter().any(|&v| painted(v)))
                .collect();
            let (patch, used) = p.subset_with_vertices(&in_patch)?;
            let kept = triangles_where(p, |t| !in_patch[t] && shown(t));
            // The paint, by the patch's vertices and triangles.
            let weights = used
                .iter()
                .map(|&v| f.weights.get(v).copied().unwrap_or(0.0))
                .collect();
            let only = f.only.as_ref().map(|words| {
                let marked = (0..triangles.len())
                    .filter(|&t| in_patch[t])
                    .map(|t| words.get(t / 32).is_some_and(|w| w >> (t % 32) & 1 != 0));
                let mut out = vec![0u32; patch.triangle_count().div_ceil(32)];
                for (t, _) in marked.enumerate().filter(|(_, m)| *m) {
                    out[t / 32] |= 1 << (t % 32);
                }
                out
            });
            let paint_patch = FacePaint {
                key: f.key,
                weights,
                only,
            };
            Some(PreviewParts {
                key: f.key,
                kept,
                moved: None,
                patch: Some(paint_primitive(&patch, &paint_patch, paint, color)),
                patch_faces: (0..triangles.len() as u32)
                    .filter(|&t| in_patch[t as usize])
                    .collect(),
            })
        })
        .collect()
}

/// A copy of `p` painted as `f` says; `color` maps its stored colors to
/// the shown ones.
fn paint_primitive(p: &Primitive, f: &FacePaint, paint: &Paint, color: Mat3) -> Primitive {
    let mut q = p.clone();
    q.id = Id::new();
    let mut weights = f.weights.clone();
    weights.resize(p.positions.len(), 0.0);
    if let Some(only) = &f.only {
        weights = split_off(&mut q, only, weights);
    }
    // Bake the base color into the vertex colors, once.
    let base = q.material.base_color;
    let mut colors = q
        .colors
        .take()
        .unwrap_or_else(|| vec![[1.0; 4]; q.positions.len()]);
    if base[..3] != [1.0; 3] {
        for c in &mut colors {
            for k in 0..3 {
                c[k] *= base[k];
            }
        }
        q.material = Arc::new(Material {
            id: Id::new(),
            base_color: [1.0, 1.0, 1.0, base[3]],
            ..(*q.material).clone()
        });
    }
    let inverse = if color.determinant().abs() < 1e-6 {
        // A fully desaturated layer can't be inverted: paint the stored
        // colors as they are (as with splats).
        None
    } else {
        Some(color.inverse())
    };
    let shown = |c: Vec3| match inverse {
        Some(_) => color * c,
        None => c,
    };
    for (c, &w) in colors.iter_mut().zip(&weights) {
        if w <= 0.0 {
            continue;
        }
        let display = linear_to_srgb(shown(Vec3::new(c[0], c[1], c[2])));
        let painted = srgb_to_linear(paint.apply(display, w));
        let stored = inverse.map_or(painted, |i| i * painted).max(Vec3::ZERO);
        c[..3].copy_from_slice(&stored.to_array());
    }
    q.colors = Some(colors);
    q
}

/// Gives the triangles `only` marks their own copies of the vertices they
/// share with other triangles. Returns the weights for the new vertex
/// list: the marked triangles' vertices keep theirs, the others get none.
fn split_off(q: &mut Primitive, only: &[u32], weights: Vec<f32>) -> Vec<f32> {
    let marked = |t: usize| only.get(t / 32).is_some_and(|w| w & (1 << (t % 32)) != 0);
    let n = q.positions.len();
    let (mut inside, mut outside) = (vec![false; n], vec![false; n]);
    for (t, tri) in q.indices.as_chunks::<3>().0.iter().enumerate() {
        let used = if marked(t) { &mut inside } else { &mut outside };
        tri.iter().for_each(|&i| used[i as usize] = true);
    }
    // The copy of each shared vertex, for the marked triangles.
    let mut copy = vec![u32::MAX; n];
    for v in (0..n).filter(|&v| inside[v] && outside[v]) {
        copy[v] = q.positions.len() as u32;
        q.positions.push(q.positions[v]);
        q.normals.push(q.normals[v]);
        for uv in q.uvs.iter_mut().flatten() {
            uv.push(uv[v]);
        }
        if let Some(c) = &mut q.colors {
            c.push(c[v]);
        }
        if let Some(t) = &mut q.tangents {
            t.push(t[v]);
        }
    }
    for (t, tri) in q.indices.as_chunks_mut::<3>().0.iter_mut().enumerate() {
        if marked(t) {
            for i in tri.iter_mut().filter(|i| copy[**i as usize] != u32::MAX) {
                *i = copy[*i as usize];
            }
        }
    }
    let mut out: Vec<f32> = (0..n)
        .map(|v| {
            if inside[v] && !outside[v] {
                weights[v]
            } else {
                0.0
            }
        })
        .collect();
    out.extend((0..n).filter(|&v| copy[v] != u32::MAX).map(|v| weights[v]));
    out
}

/// A selected face in world space, with its corners' shown colors.
#[derive(Clone, Copy, Debug)]
pub struct SurfaceTriangle {
    pub corners: [Vec3; 3],
    /// Display colors (0..1) as shown: material, vertex colors, layer
    /// adjustment and node tint (textures left out).
    pub colors: [Vec3; 3],
}

impl SurfaceTriangle {
    pub fn area(&self) -> f32 {
        let [a, b, c] = self.corners;
        (b - a).cross(c - a).length() * 0.5
    }
}

/// The selected faces of shown mesh layers, in world space.
pub(crate) fn selected_face_surface(doc: &Snapshot) -> Vec<SurfaceTriangle> {
    let mut out = Vec::new();
    for (placed, bits) in doc.selected_faces() {
        let Some(color) = shown_color(doc, &placed.key) else {
            continue;
        };
        let p = placed.primitive;
        let base = Vec3::from_slice(&p.material.base_color[..3]);
        let shown = |v: u32| {
            let vertex = p
                .colors
                .as_ref()
                .map_or(Vec3::ONE, |c| Vec3::from_slice(&c[v as usize][..3]));
            linear_to_srgb(color * (base * vertex))
        };
        for (t, tri) in p.indices.as_chunks::<3>().0.iter().enumerate() {
            if bits.contains(t) {
                out.push(SurfaceTriangle {
                    corners: tri.map(|v| {
                        placed
                            .matrix
                            .transform_point3(p.positions[v as usize].into())
                    }),
                    colors: tri.map(shown),
                });
            }
        }
    }
    out
}

fn srgb_to_linear(c: Vec3) -> Vec3 {
    c.to_array().map(color::srgb_to_linear).into()
}

fn linear_to_srgb(c: Vec3) -> Vec3 {
    c.to_array().map(color::linear_to_srgb).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::MeshScene;
    use crate::{Edit, Faces, History, Layer, SelectionMode};

    /// Two triangles sharing an edge (vertices 0 and 2), in a dark red
    /// material.
    fn doc() -> Document {
        let material = Material {
            base_color: [0.5, 0.0, 0.0, 1.0],
            ..Material::default()
        };
        let p = Primitive::new(
            vec![[0.0; 3], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]],
            None,
            vec![0, 1, 2, 0, 2, 3],
            Arc::new(material),
        );
        Document::with_layer(Layer::mesh("m", MeshScene::single(Mesh::new("m", vec![p]))))
    }

    fn primitive(doc: &Document) -> &Primitive {
        doc.placed_primitives()[0].primitive
    }

    fn green() -> Paint {
        Paint {
            color: Vec3::new(0.0, 1.0, 0.0),
            strength: 1.0,
            ..Paint::default()
        }
    }

    #[test]
    fn painting_recolors_vertices_and_bakes_the_base_color() {
        let mut doc = doc();
        let key = doc.placed_primitives()[0].key;
        let h = &mut History::default();
        // Half strength on vertex 1 only.
        let f = FacePaint {
            key,
            weights: vec![0.0, 0.5, 0.0, 0.0],
            only: None,
        };
        let batch = paint_faces("Paint", &doc, &green(), &[f]).unwrap();
        h.execute(&mut doc, Box::new(batch));
        let p = primitive(&doc);
        assert_eq!(p.material.base_color, [1.0; 4]);
        let colors = p.colors.as_ref().unwrap();
        // The others keep the material's color.
        assert_eq!(colors[0], [0.5, 0.0, 0.0, 1.0]);
        // Halfway, in display colors.
        let shown = linear_to_srgb(Vec3::from_slice(&colors[1][..3]));
        let expected = linear_to_srgb(Vec3::new(0.5, 0.0, 0.0)).lerp(Vec3::Y, 0.5);
        assert!((shown - expected).length() < 1e-4, "{shown} vs {expected}");
        h.undo(&mut doc);
        assert!(primitive(&doc).colors.is_none());
    }

    /// A triangle as shown: its corners' positions and colors (material
    /// and vertex colors), from its smallest corner.
    type Shown = Vec<[f32; 6]>;

    fn shown_triangles(indices: &[u32], p: &Primitive) -> Vec<Shown> {
        let base = Vec3::from_slice(&p.material.base_color[..3]);
        let tris = indices.as_chunks::<3>().0;
        tris.iter()
            .map(|tri| {
                let mut out: Shown = tri
                    .iter()
                    .map(|&v| {
                        let vertex = p
                            .colors
                            .as_ref()
                            .map_or(Vec3::ONE, |c| Vec3::from_slice(&c[v as usize][..3]));
                        let [x, y, z] = p.positions[v as usize];
                        let c = base * vertex;
                        [x, y, z, c.x, c.y, c.z]
                    })
                    .collect();
                let first = (0..3)
                    .min_by(|&a, &b| out[a].partial_cmp(&out[b]).unwrap())
                    .unwrap();
                out.rotate_left(first);
                out
            })
            .collect()
    }

    /// Paints `f` on `doc`, checking that the preview showed what it leaves.
    fn preview_matches_the_paint(doc: &mut Document, f: FacePaint) {
        let parts = preview_paint(doc, &green(), std::slice::from_ref(&f));
        assert_eq!(parts.len(), 1);
        let before = primitive(doc).clone();
        let mut previewed = Vec::new();
        if let Some(kept) = &parts[0].kept {
            previewed.extend(shown_triangles(&kept.indices, &before));
        }
        let patch = parts[0].patch.as_ref().unwrap();
        previewed.extend(shown_triangles(&patch.indices, patch));
        let batch = paint_faces("Paint", doc, &green(), &[f]).unwrap();
        History::default().execute(doc, Box::new(batch));
        let after = primitive(doc);
        let mut painted = shown_triangles(&after.indices, after);
        let order = |a: &Shown, b: &Shown| a.partial_cmp(b).unwrap();
        previewed.sort_by(order);
        painted.sort_by(order);
        assert_eq!(previewed.len(), painted.len());
        for (a, b) in previewed.iter().zip(&painted) {
            let close = a.iter().flatten().zip(b.iter().flatten());
            assert!(
                close.into_iter().all(|(x, y)| (x - y).abs() < 1e-5),
                "{a:?} vs {b:?}"
            );
        }
    }

    #[test]
    fn previews_show_what_painting_leaves() {
        // A corner of the first face: the second one is kept as it is.
        let mut d = doc();
        let key = d.placed_primitives()[0].key;
        let f = FacePaint {
            key,
            weights: vec![0.0, 0.5, 0.0, 0.0],
            only: None,
        };
        let parts = preview_paint(&d, &green(), std::slice::from_ref(&f));
        assert_eq!(parts[0].kept.as_ref().unwrap().indices.len(), 3);
        assert_eq!(parts[0].patch.as_ref().unwrap().triangle_count(), 1);
        preview_matches_the_paint(&mut d, f);

        // A stroke over the first face of a selection of it, painting only
        // the selected faces: they stop at its edge.
        let mut d = doc();
        let key = d.placed_primitives()[0].key;
        let hits = |words| crate::faces::FaceHits::from([(key, words)]);
        let select = Edit::SelectFaces {
            faces: Faces::Hits(hits(vec![0b01])),
            mode: SelectionMode::Set,
        };
        History::default().edit(&mut d, select).unwrap();
        let paints = stroke_face_paints(&d, &hits(vec![0b11]), true);
        assert_eq!(paints[0].weights, [1.0, 1.0, 1.0, 0.0]);
        preview_matches_the_paint(&mut d, paints.into_iter().next().unwrap());
    }

    #[test]
    fn painting_selected_faces_stops_at_their_edge() {
        let mut doc = doc();
        let key = doc.placed_primitives()[0].key;
        let h = &mut History::default();
        let hits = crate::faces::FaceHits::from([(key, vec![0b01])]);
        let select = Edit::SelectFaces {
            faces: Faces::Hits(hits),
            mode: SelectionMode::Set,
        };
        h.edit(&mut doc, select).unwrap();
        let f = FacePaint {
            key,
            weights: vec![1.0; 4],
            only: Some(vec![0b01]),
        };
        let batch = paint_faces("Paint", &doc, &green(), &[f]).unwrap();
        h.execute(&mut doc, Box::new(batch));
        let p = primitive(&doc);
        // The shared edge's two vertices were split off for the first face.
        assert_eq!(p.positions.len(), 6);
        let colors = p.colors.as_ref().unwrap();
        let green_at = |v: u32| colors[v as usize][1] > 0.9;
        assert!(p.indices[..3].iter().all(|&v| green_at(v)));
        assert!(p.indices[3..].iter().all(|&v| !green_at(v)));
        // Still selected.
        assert_eq!(doc.selected_face_count(), 1);
    }
}
