//! Cutting a mesh's triangles along a crop's volumes.
//!
//! Each triangle is cut by itself, in its own plane, where a volume is a
//! convex region: points are weights of the triangle's corners, which place
//! their texture coordinates, normals and colors too. What's left of a
//! triangle outside a volume is filled in between the two outlines without
//! a new vertex on the triangle's own edges, other than where the volume
//! crosses them. Both triangles at an edge work out that crossing from the
//! same numbers, so they get the same vertex and no crack opens between them.

use std::collections::HashMap;
use std::f64::consts::TAU;

use glam::{DMat4, DVec2, DVec3, Mat4, Vec3};
use rayon::prelude::*;

use super::{Crop, CropShape, CropVolume};
use crate::Trs;
use crate::bounds::points_box;
use crate::mesh::{Id, Primitive};

/// A point of a triangle: how much of each of its corners it is.
type Weights = DVec3;
/// A triangle's part, counterclockwise where the triangle is.
type Piece = [Weights; 3];

const WHOLE: Piece = [DVec3::X, DVec3::Y, DVec3::Z];
/// The angle between the vertices along a sphere's cut.
const ARC_STEP: f64 = TAU / 128.0;
/// Points on an edge closer than this share of its length are one: about what
/// 32-bit floats tell apart.
const SAME: f64 = 1e-7;

/// What a crop leaves of a primitive's triangle.
#[derive(Clone, Debug, PartialEq)]
enum Left {
    Whole,
    /// Its parts inside the crop: none if it's cut away.
    Parts(Vec<Piece>),
}

/// What a crop leaves of a primitive's triangles.
pub(crate) struct CutTriangles<'a> {
    primitive: &'a Primitive,
    left: Vec<Left>,
}

impl<'a> CutTriangles<'a> {
    /// `p`, placed in the layer by `to_layer`, cut by the layer's `crop`;
    /// `None` if it cuts nothing off it.
    pub(crate) fn new(p: &'a Primitive, to_layer: Mat4, crop: &Crop) -> Option<Self> {
        let of = |cut: bool| -> Vec<Volume> {
            let volumes = crop.volumes_on().filter(|v| v.cut == cut);
            volumes.map(|v| Volume::new(v, to_layer)).collect()
        };
        let (keeping, cutting) = (of(false), of(true));
        if keeping.is_empty() && cutting.is_empty() {
            return None;
        }
        let triangles = p.indices.as_chunks::<3>().0;
        let left: Vec<Left> = triangles
            .par_iter()
            .with_min_len(1024)
            .map(|t| {
                let corners = t.map(|i| Vec3::from(p.positions[i as usize]).as_dvec3());
                cut_triangle(corners, &keeping, &cutting)
            })
            .collect();
        let cuts = left.iter().any(|l| *l != Left::Whole);
        cuts.then_some(Self { primitive: p, left })
    }

    /// Whether triangle `t` is left as it is.
    pub(crate) fn is_whole(&self, t: usize) -> bool {
        self.left[t] == Left::Whole
    }

    /// Whether nothing of triangle `t` is left.
    pub(crate) fn is_gone(&self, t: usize) -> bool {
        matches!(&self.left[t], Left::Parts(parts) if parts.is_empty())
    }

    /// How many triangles lose something.
    pub(crate) fn count(&self) -> usize {
        self.left.iter().filter(|l| **l != Left::Whole).count()
    }

    /// What's left of the triangles `pick` picks, as a primitive with only
    /// the vertices it uses, and for each of its triangles the one it's (a
    /// part) of. `None` if nothing is left.
    pub(crate) fn primitive_of(
        &self,
        pick: impl Fn(usize) -> bool,
    ) -> Option<(Primitive, Vec<u32>)> {
        let mut vertices = Vertices::new(self.primitive);
        let (mut indices, mut faces) = (Vec::new(), Vec::new());
        let triangles = self.primitive.indices.as_chunks::<3>().0;
        for (t, (corners, left)) in triangles.iter().zip(&self.left).enumerate() {
            if !pick(t) {
                continue;
            }
            let parts = match left {
                Left::Whole => &[WHOLE][..],
                Left::Parts(parts) => parts,
            };
            for part in parts {
                indices.extend(part.map(|weights| vertices.index(*corners, weights)));
                faces.push(t as u32);
            }
        }
        (!indices.is_empty()).then(|| (vertices.primitive(indices), faces))
    }
}

/// The vertices of a cut primitive: the corners it keeps, and new ones
/// where it's cut, each once.
struct Vertices<'a> {
    from: &'a Primitive,
    /// The index of each corner of `from` that's used, `u32::MAX` for the
    /// others.
    corners: Vec<u32>,
    /// The new ones' indices, by the corners they're between and the bits
    /// of their weights.
    cuts: HashMap<[(u32, u64); 3], u32>,
    /// The corners each vertex is between, and how much of each it is.
    used: Vec<([u32; 3], Weights)>,
}

impl<'a> Vertices<'a> {
    fn new(from: &'a Primitive) -> Self {
        Self {
            from,
            corners: vec![u32::MAX; from.positions.len()],
            cuts: HashMap::new(),
            used: Vec::new(),
        }
    }

    /// The index of the vertex at `weights` of the triangle with `corners`.
    fn index(&mut self, corners: [u32; 3], weights: Weights) -> u32 {
        let next = self.used.len() as u32;
        let slot = match WHOLE.iter().position(|corner| *corner == weights) {
            Some(k) => &mut self.corners[corners[k] as usize],
            None => {
                // The same from either of the triangles at an edge: without
                // the corner it's no part of, in the order of the corners.
                let mut key = [0, 1, 2].map(|k| match weights[k] {
                    0.0 => (u32::MAX, 0),
                    w => (corners[k], w.to_bits()),
                });
                key.sort_unstable();
                self.cuts.entry(key).or_insert(u32::MAX)
            }
        };
        if *slot == u32::MAX {
            *slot = next;
            self.used.push((corners, weights));
        }
        *slot
    }

    /// The triangles `indices` of these vertices.
    fn primitive(&self, indices: Vec<u32>) -> Primitive {
        let p = self.from;
        let positions = self.blend(&p.positions);
        let (min, max) = points_box(positions.iter().copied());
        let unit = |v: [f32; 3]| Vec3::from(v).normalize_or(Vec3::Y).to_array();
        Primitive {
            id: Id::new(),
            positions,
            normals: self.blend_by(&p.normals, |n, _| unit(n)),
            uvs: p
                .uvs
                .each_ref()
                .map(|uv| uv.as_ref().map(|uv| self.blend(uv))),
            colors: p.colors.as_ref().map(|c| self.blend(c)),
            tangents: p.tangents.as_ref().map(|t| {
                self.blend_by(t, |[x, y, z, _], corner| {
                    let [x, y, z] = unit([x, y, z]);
                    // The bitangent's sign, which is a triangle's own.
                    [x, y, z, corner[3]]
                })
            }),
            indices,
            material: p.material.clone(),
            min,
            max,
        }
    }

    /// Each vertex's value of an attribute with `values` at `from`'s.
    fn blend<const N: usize>(&self, values: &[[f32; N]]) -> Vec<[f32; N]> {
        self.blend_by(values, |v, _| v)
    }

    /// [`Self::blend`], the new vertices' values put right by `fix`, which
    /// also gets that of one of the corners they're between. The corners
    /// keep theirs to the bit.
    fn blend_by<const N: usize>(
        &self,
        values: &[[f32; N]],
        fix: impl Fn([f32; N], [f32; N]) -> [f32; N],
    ) -> Vec<[f32; N]> {
        let blended = |(corners, weights): &([u32; 3], Weights)| {
            let at = corners.map(|i| values[i as usize]);
            if let Some(k) = WHOLE.iter().position(|corner| corner == weights) {
                return at[k];
            }
            let mix = |n: usize| {
                let [a, b, c] = at.map(|v| f64::from(v[n]));
                (a * weights.x + b * weights.y + c * weights.z) as f32
            };
            fix(std::array::from_fn(mix), at[0])
        };
        self.used.iter().map(blended).collect()
    }
}

/// What the `keeping` and `cutting` volumes leave of the triangle with
/// these corners (see [`Crop::keeps`]).
fn cut_triangle(corners: [DVec3; 3], keeping: &[Volume], cutting: &[Volume]) -> Left {
    let mut crossed = Vec::new();
    for v in cutting {
        let placed = v.place(corners);
        match placed.side() {
            Side::Inside => return Left::Parts(Vec::new()),
            Side::Outside => {}
            Side::Across => crossed.push(placed),
        }
    }
    let mut keeps = Vec::new();
    let mut kept_whole = keeping.is_empty();
    for v in keeping {
        let placed = v.place(corners);
        match placed.side() {
            Side::Inside => kept_whole = true,
            Side::Outside => {}
            Side::Across => keeps.push(placed),
        }
    }
    if !kept_whole && keeps.is_empty() {
        return Left::Parts(Vec::new());
    }
    let mut parts = vec![WHOLE];
    for v in &crossed {
        parts = parts.iter().flat_map(|p| v.split(p).outside).collect();
    }
    if !kept_whole {
        // What's in the first, then what's in the next of the rest, and so
        // on: where they overlap, it's kept once.
        let (mut kept, mut rest) = (Vec::new(), parts);
        for v in &keeps {
            let mut left = Vec::new();
            for part in &rest {
                let split = v.split(part);
                kept.extend(split.inside);
                left.extend(split.outside);
            }
            rest = left;
        }
        parts = kept;
    }
    if parts == [WHOLE] {
        Left::Whole
    } else {
        Left::Parts(parts)
    }
}

/// A crop volume, and how it's placed from where a primitive's vertices are.
struct Volume {
    shape: CropShape,
    to_unit: DMat4,
}

impl Volume {
    fn new(v: &CropVolume, to_layer: Mat4) -> Self {
        let Trs {
            translation,
            rotation,
            scale,
        } = v.volume;
        let volume = DMat4::from_scale_rotation_translation(
            scale.as_dvec3(),
            rotation.as_dquat().normalize(),
            translation.as_dvec3(),
        );
        Self {
            shape: v.shape,
            to_unit: volume.inverse() * to_layer.as_dmat4(),
        }
    }

    fn place(&self, corners: [DVec3; 3]) -> PlacedTriangle {
        PlacedTriangle {
            shape: self.shape,
            corners: corners.map(|c| self.to_unit.transform_point3(c)),
        }
    }
}

/// Where a triangle is to a volume.
enum Side {
    Inside,
    Outside,
    /// It may be partly inside.
    Across,
}

/// What's inside and outside a volume of a part of a triangle.
#[derive(Default)]
struct Split {
    inside: Vec<Piece>,
    outside: Vec<Piece>,
}

/// A triangle where a volume is the unit cube or sphere.
struct PlacedTriangle {
    shape: CropShape,
    corners: [DVec3; 3],
}

impl PlacedTriangle {
    fn at(&self, w: Weights) -> DVec3 {
        let [a, b, c] = self.corners;
        a * w.x + b * w.y + c * w.z
    }

    fn contains(&self, p: DVec3) -> bool {
        match self.shape {
            CropShape::Box => p.abs().max_element() <= 1.0,
            CropShape::Sphere => p.length_squared() <= 1.0,
        }
    }

    fn side(&self) -> Side {
        let [a, b, c] = self.corners;
        if self.corners.iter().all(|&p| self.contains(p)) {
            return Side::Inside;
        }
        let apart = a.min(b).min(c).cmpge(DVec3::ONE) | a.max(b).max(c).cmple(DVec3::NEG_ONE);
        if apart.any() {
            Side::Outside
        } else {
            Side::Across
        }
    }

    /// Splits a part of the triangle along the volume's surface.
    fn split(&self, part: &Piece) -> Split {
        // Both shapes are convex: with its corners, all of it is inside.
        if part.iter().all(|&w| self.contains(self.at(w))) {
            return Split {
                inside: vec![*part],
                ..Split::default()
            };
        }
        let mut region = match self.shape {
            CropShape::Box => self.in_box(part),
            CropShape::Sphere => self.in_sphere(part),
        };
        region.dedup();
        if region.len() > 1 && region.first() == region.last() {
            region.pop();
        }
        let inside = fan(&region);
        if inside.is_empty() {
            return Split {
                outside: vec![*part],
                ..Split::default()
            };
        }
        Split {
            outside: between(part, &region),
            inside,
        }
    }

    /// The outline of what's inside the unit cube of `part`: clipped to one
    /// face's side after the other's (Sutherland and Hodgman).
    fn in_box(&self, part: &Piece) -> Vec<Weights> {
        let mut outline = part.to_vec();
        for axis in 0..3 {
            for sign in [1.0, -1.0] {
                let depth = |w: Weights| 1.0 - sign * self.at(w)[axis];
                let mut clipped = Vec::with_capacity(outline.len() + 1);
                for (k, &a) in outline.iter().enumerate() {
                    let b = outline[(k + 1) % outline.len()];
                    let (da, db) = (depth(a), depth(b));
                    if da >= 0.0 {
                        clipped.push(a);
                    }
                    // From the point inside, whichever way the edge is gone
                    // along.
                    if da > 0.0 && db < 0.0 {
                        clipped.push(mix(a, b, da / (da - db)));
                    } else if da < 0.0 && db > 0.0 {
                        clipped.push(mix(b, a, db / (db - da)));
                    }
                }
                outline = clipped;
            }
        }
        outline
    }

    /// The outline of what's inside the unit sphere of `part`: the stretches
    /// of its edges inside, with arcs from one to the next.
    fn in_sphere(&self, part: &Piece) -> Vec<Weights> {
        let circle = Circle::new(part.map(|w| self.at(w)));
        let stretches: Vec<[Weights; 2]> = (0..3)
            .filter_map(|k| self.edge_in_sphere(part[k], part[(k + 1) % 3]))
            .collect();
        let Some(circle) = circle else {
            return Vec::new();
        };
        if stretches.is_empty() {
            // The circle the triangle's plane cuts is in the triangle, or
            // not at all.
            let start = circle.center + circle.any_radius();
            let inside = circle.weights(circle.center).min_element() >= 0.0;
            let ring = if inside {
                circle.arc(start, start)
            } else {
                Vec::new()
            };
            return ring.into_iter().map(|w| of_part(part, w)).collect();
        }
        let mut outline = Vec::new();
        for (k, &[enter, leave]) in stretches.iter().enumerate() {
            outline.extend([enter, leave]);
            let [next, _] = stretches[(k + 1) % stretches.len()];
            if next != leave {
                let arc = circle.arc(self.at(leave), self.at(next));
                // (Its first point is `leave`.)
                outline.extend(arc.into_iter().skip(1).map(|w| of_part(part, w)));
            }
        }
        outline
    }

    /// The ends of the stretch of the edge `a`–`b` inside the unit sphere.
    fn edge_in_sphere(&self, a: Weights, b: Weights) -> Option<[Weights; 2]> {
        let (pa, pb) = (self.at(a), self.at(b));
        // Worked out in the same direction whichever way it's gone along.
        if pb.to_array() < pa.to_array() {
            return self.edge_in_sphere(b, a).map(|[from, to]| [to, from]);
        }
        let along = pb - pa;
        // |pa + t · along|² = 1.
        let (qa, qb) = (along.length_squared(), pa.dot(along));
        let qc = pa.length_squared() - 1.0;
        let root = (qb * qb - qa * qc).sqrt();
        // (NAN where the line misses the sphere.)
        if qa == 0.0 || root.is_nan() {
            return None;
        }
        let (from, to) = ((-qb - root) / qa, (-qb + root) / qa);
        // To the bit what [`Self::contains`] says of the corners.
        let from = if self.contains(pa) {
            0.0
        } else {
            from.max(0.0)
        };
        let to = if self.contains(pb) { 1.0 } else { to.min(1.0) };
        let ends = (from < to).then(|| [mix(a, b, from), mix(a, b, to)]);
        ends.filter(|[from, to]| from != to)
    }
}

/// The circle a triangle's plane cuts out of the unit sphere.
struct Circle {
    corners: [DVec3; 3],
    /// The plane's, the way the triangle's corners go around
    /// counterclockwise; not of unit length.
    normal: DVec3,
    center: DVec3,
    radius: f64,
}

impl Circle {
    /// `None` if the plane misses the sphere, or the triangle has no area.
    fn new(corners: [DVec3; 3]) -> Option<Self> {
        let [a, b, c] = corners;
        let normal = (b - a).cross(c - a);
        let unit = normal.try_normalize()?;
        let center = unit * unit.dot(a);
        let radius = (1.0 - center.length_squared()).sqrt();
        (radius > 0.0).then_some(Self {
            corners,
            normal,
            center,
            radius,
        })
    }

    fn any_radius(&self) -> DVec3 {
        (self.corners[1] - self.corners[0]).normalize() * self.radius
    }

    /// Point `p` of the plane as weights of the triangle's corners.
    fn weights(&self, p: DVec3) -> Weights {
        let [a, b, c] = self.corners;
        let area = |a: DVec3, b: DVec3| (a - p).cross(b - p).dot(self.normal);
        let weights = DVec3::new(area(b, c), area(c, a), area(a, b));
        weights / self.normal.length_squared()
    }

    /// Points along the circle from `from`, counterclockwise, up to but
    /// without `to`; all the way around if that's the same point.
    fn arc(&self, from: DVec3, to: DVec3) -> Vec<Weights> {
        let x = (from - self.center).normalize_or_zero();
        let y = self.normal.normalize_or_zero().cross(x);
        let end = to - self.center;
        let angle = match end.dot(y).atan2(end.dot(x)) {
            angle if angle <= 0.0 => angle + TAU,
            angle => angle,
        };
        let steps = (angle / ARC_STEP).ceil().max(1.0);
        (0..steps as usize)
            .map(|k| {
                let (sin, cos) = (angle * k as f64 / steps).sin_cos();
                let on = self.center + (x * cos + y * sin) * self.radius;
                // Inside the triangle, but for rounding.
                let weights = self.weights(on).max(DVec3::ZERO);
                weights / weights.element_sum()
            })
            .collect()
    }
}

/// The point `t` of the way from `a` to `b`; either of them if it's closer
/// to it than the vertices of a mesh tell apart. On an edge of the triangle,
/// the third corner's weight stays 0.
fn mix(a: Weights, b: Weights, t: f64) -> Weights {
    match t {
        t if t < SAME => a,
        t if t > 1.0 - SAME => b,
        t => a * (1.0 - t) + b * t,
    }
}

/// Weights of `part`'s corners as weights of its triangle's.
fn of_part(part: &Piece, w: Weights) -> Weights {
    part[0] * w.x + part[1] * w.y + part[2] * w.z
}

/// Weights as a point in the triangle's plane, where the triangle's corners
/// are (0, 0), (1, 0) and (0, 1).
fn flat(w: Weights) -> DVec2 {
    DVec2::new(w.y, w.z)
}

/// Whether a piece is one: counterclockwise, and not just a stretch of an
/// edge. However small it is: left out, its triangle's neighbour would have
/// a vertex it hasn't.
fn has_area(p: &Piece) -> bool {
    let [a, b, c] = *p;
    let on_edge = (a.max(b).max(c)).cmpeq(DVec3::ZERO).any();
    let [a, b, c] = p.map(flat);
    !on_edge && (b - a).perp_dot(c - a) > 0.0
}

/// The inside of a convex outline.
fn fan(outline: &[Weights]) -> Vec<Piece> {
    let Some((&first, rest)) = outline.split_first() else {
        return Vec::new();
    };
    let pieces = rest.windows(2).map(|e| [first, e[0], e[1]]);
    pieces.filter(has_area).collect()
}

/// What of `part` is outside the convex outline `hole` in it, which may
/// touch its edges.
///
/// Each edge, of either, makes a triangle with the corner of the other that's
/// furthest the way it faces. Going around both by the direction of their
/// edges, that's the corner the other has got to. None overlap, and together
/// they fill the space between.
fn between(part: &Piece, hole: &[Weights]) -> Vec<Piece> {
    let (outer, inner) = (edges(part), edges(hole));
    let (mut o, mut i) = (0, 0);
    let mut out = Vec::new();
    // The edge at `k`, past the last one the first again.
    let at = |edges: &[Edge], k: usize| edges[k % edges.len()];
    while o < outer.len() || i < inner.len() {
        let (a, b) = (at(&outer, o), at(&inner, i));
        let takes_outer = i == inner.len() || (o < outer.len() && a.angle <= b.angle);
        if takes_outer {
            out.push([a.from, a.to, b.from]);
            o += 1;
        } else {
            out.push([b.to, b.from, a.from]);
            i += 1;
        }
    }
    out.retain(has_area);
    out
}

/// An edge of a convex outline, and its direction.
#[derive(Clone, Copy)]
struct Edge {
    from: Weights,
    to: Weights,
    angle: f64,
}

/// The edges of a convex outline gone around counterclockwise, from the one
/// with the smallest angle: so, in the order of their angles.
fn edges(outline: &[Weights]) -> Vec<Edge> {
    let next = outline.iter().cycle().skip(1);
    let mut edges: Vec<Edge> = outline
        .iter()
        .zip(next)
        .filter(|(from, to)| from != to)
        .map(|(&from, &to)| {
            let along = flat(to) - flat(from);
            let angle = along.y.atan2(along.x);
            Edge { from, to, angle }
        })
        .collect();
    let first = (0..edges.len()).min_by(|&a, &b| edges[a].angle.total_cmp(&edges[b].angle));
    edges.rotate_left(first.unwrap_or(0));
    edges
}

#[cfg(test)]
mod tests;
