//! Which faces a selection stroke hits, worked out on the CPU from the
//! camera it's made with ([`FaceStroke`]), and the face image
//! ([`render_faces`]) that says which ones are seen.

use glam::{Mat4, Vec2, Vec3};
use gw_maths::segment_distance;
use rayon::prelude::*;

use super::{FaceHits, FaceSet, PlacedPrimitive};
use crate::bits::bit;
use crate::crop::Crop;
use crate::mesh::{Id, Primitive};
use crate::selection::rasterize_polygon;
use crate::{DepthLimit, Document, SelectionMode, SelectionShape};

/// No face seen at a pixel of a [`render_faces`] image.
pub const NO_FACE: u32 = u32::MAX;

/// Which faces a selection stroke hits, worked out on the CPU from the
/// camera the stroke is made with:
///
/// - A face is hit if its centroid is inside the shape, or with `whole`, if
///   the shape touches it anywhere (like whole Gaussians); and, with the
///   Range depth limit, if its centroid is in that range.
/// - With the Surface limit, only faces seen are: a face is hit if the shape
///   covers a pixel where it's the nearest face.
/// - A click (a box of no size) hits the face seen under it.
///
/// Attribute filters select splats only.
pub struct FaceStroke {
    whole: bool,
    view_proj: Mat4,
    size: [usize; 2],
    primitives: Vec<StrokePrimitive>,
    /// What the stroke's geometry was made from, to tell whether another
    /// stroke can reuse it ([`FaceStroke::reusable`]).
    key: StrokeKey,
    /// The nearest face per pixel, made when first needed.
    seen: Option<Vec<u32>>,
}

/// The camera and placed geometry a [`FaceStroke`] was made for.
#[derive(Clone, Debug, PartialEq)]
struct StrokeKey {
    view: Mat4,
    proj: Mat4,
    size: [usize; 2],
    whole: bool,
    /// Per placed primitive: its key, transform, and the ids of its hidden
    /// and locked sets (hidden faces aren't seen, neither can be hit).
    placed: Vec<(PlacedPrimitive, Mat4, Option<Id>, Option<Id>)>,
    /// The mesh layers' crops.
    crops: Vec<(usize, Crop)>,
}

impl StrokeKey {
    fn new(doc: &Document, view: Mat4, proj: Mat4, size: [usize; 2], whole: bool) -> Self {
        let id = |set: &FaceSet, key| set.get(key).map(|b| b.id);
        let placed = doc
            .placed_primitives()
            .iter()
            .map(|p| {
                let (hidden, locked) = (
                    id(&doc.faces().hidden, &p.key),
                    id(&doc.faces().locked, &p.key),
                );
                (p.key, p.matrix, hidden, locked)
            })
            .collect();
        let crops = doc.layers().iter().enumerate();
        let crops = crops.filter(|(_, l)| l.is_mesh());
        Self {
            view,
            proj,
            size,
            whole,
            placed,
            crops: crops
                .filter_map(|(i, l)| Some((i, l.crop.clone()?)))
                .collect(),
        }
    }
}

/// Triangles one worker of a [`FaceStroke::step`] tests: from `first`, as
/// many as `hits` has bits for.
struct StepChunk<'a> {
    first: usize,
    centroids: &'a [Vec3],
    corners: &'a [[Vec2; 3]],
    blocked: &'a [u32],
    hits: &'a mut [u32],
}

/// Triangles per [`StepChunk`] (whole words of hits).
const CHUNK_TRIANGLES: usize = 32 * 1024;

/// `f(i)` for every `i` in `0..n`, worked out on several threads.
fn par_map<T: Send + Clone + Default>(n: usize, f: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let mut out = vec![T::default(); n];
    let mut chunks: Vec<(usize, &mut [T])> = out
        .chunks_mut(CHUNK_TRIANGLES)
        .enumerate()
        .map(|(i, c)| (i * CHUNK_TRIANGLES, c))
        .collect();
    chunks.par_iter_mut().for_each(|(start, chunk)| {
        for (k, v) in chunk.iter_mut().enumerate() {
            *v = f(*start + k);
        }
    });
    out
}

struct StrokePrimitive {
    key: PlacedPrimitive,
    /// The index of its first triangle among all the stroke's triangles.
    first: u32,
    /// Each triangle's centroid in viewport pixels, and its view depth
    /// (`NAN` behind a perspective camera).
    centroids: Vec<Vec3>,
    /// Each triangle's corners in viewport pixels (`NAN` behind a
    /// perspective camera), for `whole`.
    corners: Vec<[Vec2; 3]>,
    /// Hidden, locked or cut away triangles, which can't be hit (empty if none
    /// are).
    blocked: Vec<u32>,
    hits: Vec<u32>,
}

impl StrokePrimitive {
    fn hit(&mut self, t: usize) {
        if !bit(&self.blocked, t) {
            self.hits[t / 32] |= 1 << (t % 32);
        }
    }
}

/// A selection shape as a test of viewport points.
enum Region {
    Rect {
        min: Vec2,
        max: Vec2,
    },
    Capsule {
        a: Vec2,
        b: Vec2,
        radius: f32,
    },
    /// One byte per pixel, 1 inside.
    Mask(Vec<u8>),
    Nothing,
}

impl FaceStroke {
    /// For the faces `doc` places, seen through `view` and `proj` in a
    /// viewport of `viewport_px` pixels; with `whole`, faces the shape
    /// touches anywhere are hit.
    pub fn new(doc: &Document, view: Mat4, proj: Mat4, viewport_px: [f32; 2], whole: bool) -> Self {
        let view_proj = proj * view;
        let size = viewport_px.map(|v| (v.round() as usize).max(1));
        let mut first = 0;
        let primitives = doc
            .placed_primitives()
            .iter()
            .map(|placed| {
                let p = placed.primitive;
                let to_clip = view_proj * placed.matrix;
                let to_view = view * placed.matrix;
                let triangles = p.indices.as_chunks::<3>().0;
                let centroids = par_map(triangles.len(), |t| {
                    let c = triangles[t]
                        .iter()
                        .map(|&i| Vec3::from(p.positions[i as usize]))
                        .sum::<Vec3>()
                        / 3.0;
                    let [x, y] = to_pixels(to_clip, c, size);
                    let depth = -to_view.transform_point3(c).z;
                    Vec3::new(x, y, depth)
                });
                let corners = if whole {
                    let pixels: Vec<Vec2> = par_map(p.positions.len(), |v| {
                        to_pixels(to_clip, p.positions[v].into(), size).into()
                    });
                    par_map(triangles.len(), |t| {
                        triangles[t].map(|i| pixels[i as usize])
                    })
                } else {
                    Vec::new()
                };
                let triangles = triangles.len();
                let primitive = StrokePrimitive {
                    key: placed.key,
                    first,
                    centroids,
                    corners,
                    blocked: doc.blocked_faces(placed).unwrap_or_default(),
                    hits: vec![0; triangles.div_ceil(32)],
                };
                first += triangles as u32;
                primitive
            })
            .collect();
        Self {
            whole,
            view_proj,
            size,
            primitives,
            key: StrokeKey::new(doc, view, proj, size, whole),
            seen: None,
        }
    }

    /// Whether this stroke's geometry serves a new stroke with these
    /// arguments (as for [`FaceStroke::new`]): the camera, the placed meshes
    /// and their hidden and locked faces are the same. Making it again
    /// takes a while on heavy meshes, and the Surface depth limit's image
    /// of faces even longer.
    pub fn reusable(
        &self,
        doc: &Document,
        view: Mat4,
        proj: Mat4,
        viewport_px: [f32; 2],
        whole: bool,
    ) -> bool {
        let size = viewport_px.map(|v| (v.round() as usize).max(1));
        self.key == StrokeKey::new(doc, view, proj, size, whole)
    }

    /// Adds the faces `shape` hits (after clearing earlier hits, with `begin`).
    pub fn step(&mut self, doc: &Document, shape: &SelectionShape, depth: DepthLimit, begin: bool) {
        if begin {
            for p in &mut self.primitives {
                p.hits.fill(0);
            }
        }
        let [w, h] = self.size;
        let region = match shape {
            SelectionShape::Rect { min, max } => {
                let (min, max) = (Vec2::from(*min), Vec2::from(*max));
                let size = max - min;
                if size.x * size.y < 1.0 {
                    // A click: the face under it.
                    if let Some(face) = self.seen_at(doc, min) {
                        self.hit(face);
                    }
                    return;
                }
                Region::Rect { min, max }
            }
            SelectionShape::Capsule { a, b, radius } => Region::Capsule {
                a: (*a).into(),
                b: (*b).into(),
                radius: *radius,
            },
            SelectionShape::Lasso(points) => {
                Region::Mask(rasterize_polygon(points, w as u32, h as u32).0)
            }
            SelectionShape::Click { at, behind } => {
                if *behind == 0
                    && let Some(face) = self.seen_at(doc, Vec2::from(*at))
                {
                    self.hit(face);
                }
                return;
            }
            SelectionShape::Attributes(_) | SelectionShape::Shader(_) => Region::Nothing,
        };
        if matches!(region, Region::Nothing) {
            return;
        }
        if let DepthLimit::Surface { .. } = depth {
            // Every pixel the shape covers hits the face seen there.
            let (x0, y0, x1, y1) = region.pixels([w, h]);
            let seen = self.seen(doc);
            let faces: Vec<u32> = (y0..y1)
                .flat_map(|y| (x0..x1).map(move |x| (x, y)))
                .filter_map(|(x, y)| {
                    let face = seen[y * w + x];
                    let center = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
                    (face != NO_FACE && region.contains(center, w)).then_some(face)
                })
                .collect();
            faces.into_iter().for_each(|f| self.hit(f));
            return;
        }
        let range = match depth {
            DepthLimit::Range { near, far } => near..=far,
            _ => f32::NEG_INFINITY..=f32::INFINITY,
        };
        let whole = self.whole;
        // Chunks of triangles (whole words of hits each) on several threads.
        let mut chunks = Vec::new();
        for p in &mut self.primitives {
            let StrokePrimitive {
                centroids,
                corners,
                blocked,
                hits,
                ..
            } = p;
            for (c, hits) in hits.chunks_mut(CHUNK_TRIANGLES / 32).enumerate() {
                chunks.push(StepChunk {
                    first: c * CHUNK_TRIANGLES,
                    centroids,
                    corners,
                    blocked,
                    hits,
                });
            }
        }
        let region = &region;
        chunks.par_iter_mut().for_each(|chunk| {
            let end = (chunk.first + chunk.hits.len() * 32).min(chunk.centroids.len());
            for t in chunk.first..end {
                let c = chunk.centroids[t];
                // NAN (behind the camera) is in no range.
                if !range.contains(&c.z) || bit(chunk.blocked, t) {
                    continue;
                }
                let hit = match chunk.corners.get(t) {
                    // Reaching behind the camera: by its centroid.
                    Some(corners) if whole && corners.iter().all(|c| c.is_finite()) => {
                        region.touches(*corners, w)
                    }
                    _ => region.contains(c.truncate(), w),
                };
                if hit {
                    let i = t - chunk.first;
                    chunk.hits[i / 32] |= 1 << (i % 32);
                }
            }
        });
    }

    /// Whether a step with `shape` and `depth` needs the image of the faces
    /// seen ([`render_faces`]) and it isn't made yet: one can then be made
    /// faster elsewhere (on the GPU) and handed over with
    /// [`FaceStroke::set_seen`].
    pub fn needs_seen(&self, shape: &SelectionShape, depth: DepthLimit) -> bool {
        let click = match shape {
            SelectionShape::Rect { min, max } => (max[0] - min[0]) * (max[1] - min[1]) < 1.0,
            SelectionShape::Click { .. } => true,
            SelectionShape::Attributes(_) | SelectionShape::Shader(_) => return false,
            _ => false,
        };
        self.seen.is_none() && (click || matches!(depth, DepthLimit::Surface { .. }))
    }

    /// The camera (view-projection) and image size the stroke's image of
    /// faces seen is drawn with.
    pub fn seen_view(&self) -> (Mat4, [usize; 2]) {
        (self.view_proj, self.size)
    }

    /// Takes `seen` as the image of the faces seen, as [`render_faces`]
    /// would make it (from [`FaceStroke::seen_view`]); ignored if it's not
    /// the size.
    pub fn set_seen(&mut self, seen: Vec<u32>) {
        if seen.len() == self.size[0] * self.size[1] {
            self.seen = Some(seen);
        }
    }

    /// Clears the hits, for a new stroke made with the same geometry.
    pub fn reset(&mut self) {
        for p in &mut self.primitives {
            p.hits.fill(0);
        }
    }

    /// The hits so far.
    pub fn hits(&self) -> FaceHits {
        self.primitives
            .iter()
            .filter(|p| p.hits.iter().any(|&w| w != 0))
            .map(|p| (p.key, p.hits.clone()))
            .collect()
    }

    /// The selection the hits so far would make with `mode`: per placed
    /// primitive with selected faces, its bits.
    pub fn preview(&self, doc: &Document, mode: SelectionMode) -> Vec<(PlacedPrimitive, Vec<u32>)> {
        self.primitives
            .iter()
            .filter_map(|p| {
                let old = doc.faces().selected.get(&p.key);
                let words: Vec<u32> = p
                    .hits
                    .iter()
                    .enumerate()
                    .map(|(i, &h)| {
                        let s = old.and_then(|b| b.words.get(i)).map_or(0, |&s| s);
                        mode.combine_bits(s, h)
                    })
                    .collect();
                words.iter().any(|&w| w != 0).then_some((p.key, words))
            })
            .collect()
    }

    fn hit(&mut self, face: u32) {
        let at = self.primitives.partition_point(|p| p.first <= face) - 1;
        let p = &mut self.primitives[at];
        let t = (face - p.first) as usize;
        p.hit(t);
    }

    /// The view depth at which viewport pixel `at` sees triangle
    /// `triangle` of `key` (where a click there hits it), to weigh it
    /// against splats seen there; `None` if `key` isn't placed, or the
    /// triangle is edge-on or partly behind the camera.
    pub fn depth_at(
        &self,
        doc: &Document,
        key: &PlacedPrimitive,
        triangle: usize,
        at: [f32; 2],
    ) -> Option<f32> {
        let placed = doc
            .placed_primitives()
            .into_iter()
            .find(|p| p.key == *key)?;
        let p = placed.primitive;
        let corners = p.indices.as_chunks::<3>().0.get(triangle)?;
        let to_clip = self.view_proj * placed.matrix;
        let [w, h] = self.size.map(|v| v as f32);
        // Pixels, and NDC depth: a plane's NDC depth is affine in screen
        // space, under perspective and orthographic projections alike.
        let mut screen = [Vec3::ZERO; 3];
        for (s, &i) in screen.iter_mut().zip(corners) {
            let clip = to_clip * Vec3::from(p.positions[i as usize]).extend(1.0);
            if clip.w <= 0.0 {
                return None;
            }
            let ndc = clip.truncate() / clip.w;
            *s = Vec3::new((ndc.x * 0.5 + 0.5) * w, (0.5 - ndc.y * 0.5) * h, ndc.z);
        }
        let [a, b, c] = screen;
        let (ab, ac, ap) = (
            b.truncate() - a.truncate(),
            c.truncate() - a.truncate(),
            Vec2::from(at) - a.truncate(),
        );
        let area = ab.perp_dot(ac);
        if area.abs() < 1e-9 {
            return None;
        }
        let (s, t) = (ap.perp_dot(ac) / area, ab.perp_dot(ap) / area);
        let z = a.z + s * (b.z - a.z) + t * (c.z - a.z);
        let ndc = Vec3::new(at[0] / w * 2.0 - 1.0, 1.0 - at[1] / h * 2.0, z);
        let world = self.view_proj.inverse().project_point3(ndc);
        Some(-self.key.view.transform_point3(world).z)
    }

    /// The camera's view matrix the stroke was made for.
    pub fn view(&self) -> Mat4 {
        self.key.view
    }

    fn seen_at(&mut self, doc: &Document, point: Vec2) -> Option<u32> {
        let [w, h] = self.size;
        let (x, y) = (point.x.floor(), point.y.floor());
        if x < 0.0 || y < 0.0 || x >= w as f32 || y >= h as f32 {
            return None;
        }
        let face = self.seen(doc)[y as usize * w + x as usize];
        (face != NO_FACE).then_some(face)
    }

    /// The nearest face per pixel (rows top to bottom), by its index among
    /// the stroke's triangles.
    fn seen(&mut self, doc: &Document) -> &[u32] {
        if self.seen.is_none() {
            let seen = render_faces(doc, self.view_proj, self.size);
            self.seen = Some(seen);
        }
        self.seen.as_deref().unwrap_or_default()
    }
}

impl Region {
    /// The pixels (first and past-the-last column and row) of a viewport of
    /// `size` it can cover.
    fn pixels(&self, size: [usize; 2]) -> (usize, usize, usize, usize) {
        let (min, max) = match self {
            Self::Rect { min, max } => (*min, *max),
            Self::Capsule { a, b, radius } => (a.min(*b) - *radius, a.max(*b) + *radius),
            Self::Mask(_) => (Vec2::ZERO, Vec2::new(size[0] as f32, size[1] as f32)),
            Self::Nothing => (Vec2::ZERO, Vec2::ZERO),
        };
        let clamp = |v: f32, n: usize| (v.max(0.0) as usize).min(n);
        (
            clamp(min.x.floor(), size[0]),
            clamp(min.y.floor(), size[1]),
            clamp(max.x.ceil(), size[0]),
            clamp(max.y.ceil(), size[1]),
        )
    }

    /// Whether viewport point `p` is inside; `width`: the viewport's, for masks.
    fn contains(&self, p: Vec2, width: usize) -> bool {
        match self {
            Self::Rect { min, max } => p.cmpge(*min).all() && p.cmple(*max).all(),
            Self::Capsule { a, b, radius } => {
                let ab = *b - *a;
                let t = if ab.length_squared() > 0.0 {
                    ((p - *a).dot(ab) / ab.length_squared()).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                p.distance_squared(*a + ab * t) <= radius * radius
            }
            Self::Mask(mask) => {
                // Also false for NAN (behind the camera).
                if !(p.x >= 0.0 && p.y >= 0.0) {
                    return false;
                }
                let (x, y) = (p.x as usize, p.y as usize);
                x < width && mask.get(y * width + x).is_some_and(|&m| m != 0)
            }
            Self::Nothing => false,
        }
    }

    /// Whether it touches the triangle with corners `t` (viewport pixels)
    /// anywhere; `width`: the viewport's, for masks.
    fn touches(&self, t: [Vec2; 3], width: usize) -> bool {
        match self {
            Self::Rect { min, max } => triangle_meets_box(t, *min, *max),
            Self::Capsule { a, b, radius } => triangle_distance(t, *a, *b) <= *radius,
            Self::Mask(mask) => {
                if t.iter().any(|&c| self.contains(c, width)) {
                    return true;
                }
                // A pixel center of the mask inside the triangle.
                let height = mask.len() / width.max(1);
                let lo = t[0].min(t[1]).min(t[2]);
                let hi = t[0].max(t[1]).max(t[2]);
                let x0 = (lo.x - 0.5).ceil().max(0.0) as usize;
                let y0 = (lo.y - 0.5).ceil().max(0.0) as usize;
                let x1 = ((hi.x - 0.5).floor().max(-1.0) + 1.0).min(width as f32) as usize;
                let y1 = ((hi.y - 0.5).floor().max(-1.0) + 1.0).min(height as f32) as usize;
                (y0..y1).any(|y| {
                    (x0..x1).any(|x| {
                        mask[y * width + x] != 0
                            && inside_triangle(t, Vec2::new(x as f32 + 0.5, y as f32 + 0.5))
                    })
                })
            }
            Self::Nothing => false,
        }
    }
}

/// Whether point `p` is in triangle `t` (either winding, edges included).
fn inside_triangle(t: [Vec2; 3], p: Vec2) -> bool {
    // A triangle without area holds nothing: all of `d` would be 0 for any
    // point when its corners meet (its edges still measure distances to it).
    if (t[1] - t[0]).perp_dot(t[2] - t[0]) == 0.0 {
        return false;
    }
    let d = [0, 1, 2].map(|i| (t[(i + 1) % 3] - t[i]).perp_dot(p - t[i]));
    d.iter().all(|&v| v >= 0.0) || d.iter().all(|&v| v <= 0.0)
}

/// Whether triangle `t` overlaps the box `min..max`: no axis separates them
/// (the box's, or one square to an edge of the triangle).
pub(super) fn triangle_meets_box(t: [Vec2; 3], min: Vec2, max: Vec2) -> bool {
    let lo = t[0].min(t[1]).min(t[2]);
    let hi = t[0].max(t[1]).max(t[2]);
    if lo.cmpgt(max).any() || hi.cmplt(min).any() {
        return false;
    }
    let corners = [min, Vec2::new(max.x, min.y), max, Vec2::new(min.x, max.y)];
    (0..3).all(|i| {
        let (a, b, c) = (t[i], t[(i + 1) % 3], t[(i + 2) % 3]);
        let normal = (b - a).perp();
        // The triangle is on the side of `c`; the box mustn't be all on
        // the other.
        let side = normal.dot(c - a);
        side == 0.0 || corners.iter().any(|&q| normal.dot(q - a) * side >= 0.0)
    })
}

/// The distance between triangle `t` and the segment `a`–`b` (0 where they
/// overlap).
pub fn triangle_distance(t: [Vec2; 3], a: Vec2, b: Vec2) -> f32 {
    if inside_triangle(t, a) {
        return 0.0;
    }
    (0..3)
        .map(|i| between_segments(a, b, t[i], t[(i + 1) % 3]))
        .fold(f32::INFINITY, f32::min)
}

/// The distance between the segments `a`–`b` and `c`–`d`.
fn between_segments(a: Vec2, b: Vec2, c: Vec2, d: Vec2) -> f32 {
    let (ab, cd) = (b - a, d - c);
    let (o1, o2) = (ab.perp_dot(c - a), ab.perp_dot(d - a));
    let (o3, o4) = (cd.perp_dot(a - c), cd.perp_dot(b - c));
    // Crossing (collinear ones are left to the distances below).
    if o1 * o2 <= 0.0 && o3 * o4 <= 0.0 && !(o1 == 0.0 && o2 == 0.0) {
        return 0.0;
    }
    segment_distance(a, c, d)
        .min(segment_distance(b, c, d))
        .min(segment_distance(c, a, b))
        .min(segment_distance(d, a, b))
}

/// `point` (in the space `to_clip` maps from) in viewport pixels; NAN if
/// it's behind a perspective camera.
fn to_pixels(to_clip: Mat4, point: Vec3, size: [usize; 2]) -> [f32; 2] {
    let clip = to_clip * point.extend(1.0);
    if clip.w <= 0.0 {
        return [f32::NAN; 2];
    }
    let ndc = clip.truncate() / clip.w;
    [
        (ndc.x * 0.5 + 0.5) * size[0] as f32,
        (0.5 - ndc.y * 0.5) * size[1] as f32,
    ]
}

/// Draws the faces `doc` places through `view_proj` into a `size` image of
/// the nearest face's index per pixel (rows top to bottom; [`NO_FACE`]
/// where none is): numbered across [`crate::Snapshot::placed_primitives`] in
/// order, each primitive's triangles after the last's. Faces too small to
/// cover a pixel center are drawn as a point at their centroid, so they
/// can still be picked. Hidden faces, what a crop cuts away, and faces
/// reaching behind a perspective camera, are left out.
pub fn render_faces(doc: &Document, view_proj: Mat4, size: [usize; 2]) -> Vec<u32> {
    let [w, h] = size;
    // Every vertex in pixels, with its depth (0 at the near plane, 1 at the
    // far one: it's linear across a triangle on screen).
    let mut vertices = Vec::new();
    let mut add_vertices = |p: &Primitive, to_clip: Mat4| {
        let base = vertices.len() as u32;
        vertices.extend(par_map(p.positions.len(), |v| {
            let clip = to_clip * Vec3::from(p.positions[v]).extend(1.0);
            if clip.w <= 0.0 {
                return Vec3::NAN;
            }
            let ndc = clip.truncate() / clip.w;
            Vec3::new(
                (ndc.x * 0.5 + 0.5) * w as f32,
                (0.5 - ndc.y * 0.5) * h as f32,
                ndc.z,
            )
        }));
        base
    };
    // Each face's corners, by its index, then those of the parts of faces
    // that are left, whose faces `part_of` has.
    let mut triangles = Vec::new();
    let (mut parts, mut part_of) = (Vec::new(), Vec::new());
    for placed in doc.placed_primitives() {
        let p = placed.primitive;
        let to_clip = view_proj * placed.matrix;
        let base = add_vertices(p, to_clip);
        let hidden = doc.faces().hidden.get(&placed.key);
        let cut = doc.cut_by_layer(&placed);
        let shown = |t: usize| hidden.is_none_or(|h| !h.contains(t));
        let whole = |t: usize| cut.as_ref().is_none_or(|c| c.is_whole(t));
        let left = cut
            .as_ref()
            .and_then(|c| c.primitive_of(|t| shown(t) && !whole(t)));
        if let Some((left, faces)) = left {
            let base = add_vertices(&left, to_clip);
            let corners = left.indices.as_chunks::<3>().0.iter();
            parts.extend(corners.map(|t| Some(t.map(|i| base + i))));
            part_of.extend(faces.iter().map(|t| triangles.len() as u32 + t));
        }
        let tris = p.indices.as_chunks::<3>().0;
        triangles.extend(par_map(tris.len(), |t| {
            (shown(t) && whole(t)).then(|| tris[t].map(|i| base + i))
        }));
    }
    let faces = triangles.len();
    triangles.extend(parts);
    let face_of = |id: u32| match (id as usize).checked_sub(faces) {
        Some(part) => part_of[part],
        None => id,
    };
    // Bands of rows, one worker each, each drawing only the triangles that
    // reach into it: sorted into bands first, in chunks on several threads
    // (keeping their order, so the nearer of two faces at the same depth is
    // always the same one).
    let rows = h.div_ceil(rayon::current_num_threads() * 2).max(1);
    let mut bands: Vec<Band> = (0..h)
        .step_by(rows)
        .map(|y0| Band::new(y0, (y0 + rows).min(h), w))
        .collect();
    let band_count = bands.len();
    let mut binned: Vec<(usize, Vec<Vec<u32>>)> = (0..triangles.len())
        .step_by(CHUNK_TRIANGLES)
        .map(|first| (first, Vec::new()))
        .collect();
    binned.par_iter_mut().for_each(|(first, lists)| {
        *lists = vec![Vec::new(); band_count];
        let end = (*first + CHUNK_TRIANGLES).min(triangles.len());
        for (id, t) in triangles.iter().enumerate().take(end).skip(*first) {
            let Some(t) = t else {
                continue;
            };
            let [a, b, c] = t.map(|i| vertices[i as usize]);
            if !(a.is_finite() && b.is_finite() && c.is_finite()) {
                continue;
            }
            // A row past each end: `Band::triangle` looks that far.
            let lo = (a.y.min(b.y).min(c.y) - 1.0).max(0.0) as usize / rows;
            let hi = ((a.y.max(b.y).max(c.y) + 1.0).max(0.0) as usize / rows).min(band_count - 1);
            for list in lists.iter_mut().take(hi + 1).skip(lo) {
                list.push(id as u32);
            }
        }
    });
    bands.par_iter_mut().for_each(|band| {
        let index = band.y0 / rows;
        for (_, lists) in &binned {
            for &id in &lists[index] {
                let Some(t) = triangles[id as usize] else {
                    continue;
                };
                let [a, b, c] = t.map(|i| vertices[i as usize]);
                band.triangle(face_of(id), a, b, c);
            }
        }
    });
    bands.into_iter().flat_map(|b| b.ids).collect()
}

/// Rows `y0..y1` of a face image: depth and face per pixel.
struct Band {
    y0: usize,
    y1: usize,
    width: usize,
    depth: Vec<f32>,
    ids: Vec<u32>,
}

impl Band {
    fn new(y0: usize, y1: usize, width: usize) -> Self {
        let n = (y1 - y0) * width;
        Self {
            y0,
            y1,
            width,
            depth: vec![f32::INFINITY; n],
            ids: vec![NO_FACE; n],
        }
    }

    fn triangle(&mut self, id: u32, a: Vec3, b: Vec3, c: Vec3) {
        let lo = a.min(b).min(c);
        let hi = a.max(b).max(c);
        if hi.y < self.y0 as f32 - 1.0 || lo.y > self.y1 as f32 + 1.0 {
            return;
        }
        let edge = |a: Vec3, b: Vec3, p: Vec2| (b - a).truncate().perp_dot(p - a.truncate());
        let area = edge(a, b, c.truncate());
        let last_x = self.width as f32 - 1.0;
        let mut covered = false;
        if area.abs() > 1e-12 {
            // The pixel centers (x + ½, y + ½) in the triangle's box.
            let x0 = (lo.x - 0.5).ceil().max(0.0);
            let x1 = (hi.x - 0.5).floor().min(last_x);
            let y0 = (lo.y - 0.5).ceil().max(self.y0 as f32);
            let y1 = (hi.y - 0.5).floor().min(self.y1 as f32 - 1.0);
            let inv = 1.0 / area;
            let mut y = y0;
            while y <= y1 {
                let mut x = x0;
                while x <= x1 {
                    let p = Vec2::new(x + 0.5, y + 0.5);
                    // Barycentric weights; all ≥ 0 inside, whichever way
                    // the triangle winds.
                    let wa = edge(b, c, p) * inv;
                    let wb = edge(c, a, p) * inv;
                    let wc = 1.0 - wa - wb;
                    if wa >= 0.0 && wb >= 0.0 && wc >= 0.0 {
                        covered = true;
                        self.test(x as usize, y as usize, wa * a.z + wb * b.z + wc * c.z, id);
                    }
                    x += 1.0;
                }
                y += 1.0;
            }
        }
        if !covered {
            // Smaller than a pixel, or seen edge on: a point at its centroid.
            let m = (a + b + c) / 3.0;
            let (x, y) = (m.x.floor(), m.y.floor());
            if x >= 0.0 && x <= last_x && y >= self.y0 as f32 && y < self.y1 as f32 {
                self.test(x as usize, y as usize, m.z, id);
            }
        }
    }

    fn test(&mut self, x: usize, y: usize, depth: f32, id: u32) {
        let i = (y - self.y0) * self.width + x;
        if depth < self.depth[i] {
            self.depth[i] = depth;
            self.ids[i] = id;
        }
    }
}
