//! Which faces of a mesh can be seen from outside it: from the sky, or from
//! a place the sky reaches. Each triangle gets the share of a set of
//! directions (spread evenly over the sphere) in which it's seen that way.
//! Outer walls get about half of them; surfaces inside a scanned building,
//! seen at most through a window or a gap, few. Splitting at a share in
//! between ([`FaceVisibility::split`]) separates a scan's outer shell from
//! the clutter inside.
//!
//! Two passes of orthographic views, drawn on the CPU:
//!
//! - From the sky (directions above the horizon): what a view shows is seen
//!   from outside. Each face side counts the views it's seen in, and so does
//!   each texel of a ground plane at the mesh's lowest point (the views'
//!   depth decides whether the mesh covers it).
//! - From below the horizon, rays come out of the ground, so they only count
//!   where they leave from somewhere outside: a face counts a view if what's
//!   in front of it (towards the viewer) sees the sky. That's the side of
//!   the surface in front facing it, or the ground plane where nothing is.
//!   So an eave looking down at the patio is seen, but a ceiling looking down
//!   through a scan's open underside, at ground under the roof, isn't. These
//!   views keep the [`LAYERS`] nearest surfaces per pixel to know what's in
//!   front of each.
//!
//! Triangles too small to cover a pixel center are drawn as a point at their
//! centroid, so fine detail isn't taken for hidden. Other meshes can take
//! part as blockers: drawn in every view, but not measured.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use glam::{Mat4, Vec2, Vec3};
use gw_core::bits::words_where;
use gw_core::bounds::points_box;
use gw_core::faces::{FaceHits, PlacedPrimitive};
use gw_core::mesh::{Mesh, MeshScene};
use gw_core::progress::{Cancelled, Span};
use gw_core::sampling::sphere_directions;
use gw_plugin_api::{glam, gw_core};
use rayon::prelude::*;

/// How [`face_visibility`] looks at the mesh.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VisibilitySettings {
    /// How many directions to look from, all around.
    pub directions: usize,
    /// Pixels across each sky view (of the scene's bounding sphere); the
    /// views from below have half as many.
    pub resolution: usize,
}

impl Default for VisibilitySettings {
    fn default() -> Self {
        Self {
            directions: 256,
            resolution: 2048,
        }
    }
}

/// Each triangle's share (0..=1) of the directions it's seen from.
#[derive(Clone, Debug, Default)]
pub struct FaceVisibility {
    /// Per node of the scene (empty for nodes without a mesh), per primitive
    /// of its mesh, per triangle. Hidden nodes aren't looked at and count as
    /// seen from everywhere.
    pub nodes: Vec<Vec<Vec<f32>>>,
}

/// A mesh scene split in two by [`FaceVisibility::split`]. Both keep every
/// node, so their transforms match the original's.
pub struct Split {
    /// The faces seen from at least the threshold's share of directions.
    pub seen: MeshScene,
    /// The others.
    pub hidden: MeshScene,
}

/// A surface (or ground) seeing this share of the sky directions counts as
/// fully outside, one seeing less in proportion down to [`CLOSED_SKY`]. An
/// outer wall sees about half of them, open ground all.
const OPEN_SKY: f32 = 0.25;

/// A surface seeing at most this share of the sky directions doesn't count
/// as outside at all. Views of a wall's inside slip through at the edges of
/// a building's outline now and then; otherwise everything looking at that
/// inside would count a little.
const CLOSED_SKY: f32 = 0.02;

/// The sky only counts for a side seen at more than this cosine (3°): edge
/// on, slivers of a wall's inside show at the edges of the outline.
const GRAZING: f32 = 0.05;

/// Surfaces per pixel the views from below keep.
const LAYERS: usize = 4;

/// Texels per side of the ground map.
const GROUND_TEXELS: usize = 512;

/// Measures how much of the outside each triangle of `scene` sees.
/// `to_world` is the layer's transform, `up` the world's up direction.
/// `blockers` (scenes and their transforms) block views like `scene` does,
/// such as stand-ins closing a window, but aren't measured; the views and
/// the ground are fitted to `scene` alone.
pub fn face_visibility(
    scene: &MeshScene,
    to_world: Mat4,
    blockers: &[(MeshScene, Mat4)],
    up: Vec3,
    settings: &VisibilitySettings,
    progress: Span<'_>,
) -> Result<FaceVisibility, Cancelled> {
    // Every shown triangle in world space, and where each primitive's start.
    let (mut positions, mut triangles) = (Vec::new(), Vec::new());
    let starts = append_shown(scene, to_world, &mut positions, &mut triangles);
    let measured = positions.len();
    for (blocker, to_world) in blockers {
        append_shown(blocker, *to_world, &mut positions, &mut triangles);
    }
    let mesh = Triangles::new(positions, triangles, measured);
    let shares = measure(&mesh, up.normalize(), settings, progress)?;
    let nodes = scene
        .nodes
        .iter()
        .zip(&starts)
        .map(|(node, prims)| {
            let Some(mesh) = &node.mesh else {
                return Vec::new();
            };
            mesh.primitives
                .iter()
                .zip(prims)
                .map(|(p, start)| match start {
                    Some(s) => shares[*s..*s + p.triangle_count()].to_vec(),
                    None => vec![1.0; p.triangle_count()],
                })
                .collect()
        })
        .collect();
    Ok(FaceVisibility { nodes })
}

/// Appends the shown triangles of `scene` in world space, and returns where
/// each primitive's start in `triangles` (per node, per primitive; `None`
/// for hidden ones).
fn append_shown(
    scene: &MeshScene,
    to_world: Mat4,
    positions: &mut Vec<Vec3>,
    triangles: &mut Vec<[u32; 3]>,
) -> Vec<Vec<Option<usize>>> {
    let resolved = scene.resolve();
    let mut starts = Vec::with_capacity(scene.nodes.len());
    for (node, r) in scene.nodes.iter().zip(&resolved) {
        let mut prims = Vec::new();
        if let Some(mesh) = &node.mesh {
            let m = to_world * r.matrix;
            for p in &mesh.primitives {
                if !r.visible {
                    prims.push(None);
                    continue;
                }
                let base = positions.len() as u32;
                positions.extend(p.positions.iter().map(|&v| m.transform_point3(v.into())));
                prims.push(Some(triangles.len()));
                triangles.extend(
                    p.indices
                        .as_chunks::<3>()
                        .0
                        .iter()
                        .map(|t| t.map(|i| base + i)),
                );
            }
        }
        starts.push(prims);
    }
    starts
}

impl FaceVisibility {
    /// Every triangle's share, in no particular order.
    pub fn all(&self) -> impl Iterator<Item = f32> + '_ {
        self.nodes.iter().flatten().flatten().copied()
    }

    /// The faces of mesh layer `layer` (whose scene was measured) seen from
    /// less than `threshold` of the directions, as selection hits.
    pub fn hidden_faces(&self, scene: &MeshScene, layer: usize, threshold: f32) -> FaceHits {
        let mut hits = FaceHits::new();
        for (node, (n, shares)) in scene.nodes.iter().zip(&self.nodes).enumerate() {
            let Some(mesh) = &n.mesh else {
                continue;
            };
            for (p, shares) in mesh.primitives.iter().zip(shares) {
                let words = words_where(shares.len(), |t| shares[t] < threshold);
                if words.iter().any(|&w| w != 0) {
                    let key = PlacedPrimitive {
                        layer,
                        node,
                        primitive: p.id,
                    };
                    hits.insert(key, words);
                }
            }
        }
        hits
    }

    /// Splits `scene` (the one measured) into the faces seen from at least
    /// `threshold` of the directions and the others. Meshes left whole are
    /// shared with `scene`, not copied.
    pub fn split(&self, scene: &MeshScene, threshold: f32) -> Split {
        let mut seen = scene.clone();
        let mut hidden = scene.clone();
        for (i, node) in scene.nodes.iter().enumerate() {
            let Some(mesh) = &node.mesh else {
                continue;
            };
            let shares = &self.nodes[i];
            if shares.iter().flatten().all(|&s| s >= threshold) {
                hidden.nodes[i].mesh = None;
                continue;
            }
            let (mut kept, mut dropped) = (Vec::new(), Vec::new());
            for (p, shares) in mesh.primitives.iter().zip(shares) {
                let keep: Vec<bool> = shares.iter().map(|&s| s >= threshold).collect();
                let drop: Vec<bool> = keep.iter().map(|k| !k).collect();
                kept.extend(p.subset(&keep));
                dropped.extend(p.subset(&drop));
            }
            let part = |primitives: Vec<_>| {
                (!primitives.is_empty()).then(|| Arc::new(Mesh::new(mesh.name.clone(), primitives)))
            };
            seen.nodes[i].mesh = part(kept);
            hidden.nodes[i].mesh = part(dropped);
        }
        Split { seen, hidden }
    }
}

/// `count` directions (from the scene towards the viewer) spread evenly
/// over the sphere: heights spaced evenly along `up` (which spaces them
/// evenly by area), turning by the golden angle from one to the next.
pub fn view_directions(up: Vec3, count: usize) -> Vec<Vec3> {
    let up = up.normalize();
    let (a, b) = up.any_orthonormal_pair();
    sphere_directions(count)
        .map(|d| up * d.y + a * d.x + b * d.z)
        .collect()
}

/// How outside a surface or ground point seeing `sky` of the sky directions
/// is (0..=1).
fn outside(sky: f32) -> f32 {
    ((sky - CLOSED_SKY) / (OPEN_SKY - CLOSED_SKY)).clamp(0.0, 1.0)
}

/// The triangles to measure, then the blockers', in world space.
struct Triangles {
    positions: Vec<Vec3>,
    triangles: Vec<[u32; 3]>,
    /// Not normalized: only their sign along a direction matters.
    normals: Vec<Vec3>,
    /// The first this many positions are the measured triangles'.
    measured: usize,
}

impl Triangles {
    fn new(positions: Vec<Vec3>, triangles: Vec<[u32; 3]>, measured: usize) -> Self {
        let normals = triangles
            .iter()
            .map(|t| {
                let [a, b, c] = t.map(|i| positions[i as usize]);
                (b - a).cross(c - a)
            })
            .collect();
        Self {
            positions,
            triangles,
            normals,
            measured,
        }
    }

    /// The measured triangles' corners.
    fn measured_positions(&self) -> &[Vec3] {
        &self.positions[..self.measured]
    }

    /// The side of triangle `id` a viewer in direction `dir` sees: 0 for
    /// its front (where its normal points), 1 for its back.
    fn side(&self, id: u32, dir: Vec3) -> usize {
        usize::from(self.normals[id as usize].dot(dir) < 0.0)
    }

    /// [`Triangles::side`], `None` if the triangle is seen at a grazing
    /// angle ([`GRAZING`]).
    fn facing(&self, id: u32, dir: Vec3) -> Option<usize> {
        let n = self.normals[id as usize];
        (n.dot(dir).abs() > GRAZING * n.length()).then(|| self.side(id, dir))
    }
}

/// Each triangle's share of `settings.directions` it's seen from (see the
/// module documentation).
fn measure(
    mesh: &Triangles,
    up: Vec3,
    settings: &VisibilitySettings,
    progress: Span<'_>,
) -> Result<Vec<f32>, Cancelled> {
    let n = mesh.triangles.len();
    if mesh.measured == 0 {
        return Ok(vec![0.0; n]);
    }
    let directions = view_directions(up, settings.directions.clamp(2, 4096));
    let (sky, below): (Vec<Vec3>, Vec<Vec3>) = directions.iter().partition(|d| d.dot(up) > 0.0);
    // Orthographic views have no near or far plane, so blockers beyond the
    // frame still block the rays through it.
    let (min, max) = points_box(mesh.measured_positions().iter().copied());
    let frame = Frame {
        center: (min + max) * 0.5,
        radius: ((max - min).length() * 0.5).max(1e-6),
    };
    let ground = Ground::new(mesh, &frame, up);
    let resolution = settings.resolution.clamp(16, 8192);
    let done = AtomicUsize::new(0);
    let step = || {
        let d = done.fetch_add(1, Ordering::Relaxed) + 1;
        progress.set(d as f32 / directions.len() as f32)
    };
    let (sky_seen, ground_seen) = count_from_sky(mesh, &sky, &frame, &ground, resolution, &step)?;
    let per_sky = 1.0 / sky.len().max(1) as f32;
    let open_ground: Vec<f32> = ground_seen
        .iter()
        .map(|&c| outside(c as f32 * per_sky))
        .collect();
    // Rays from below can slip out under the foot of a wall, between
    // pixels, onto ground that sampling made look a little open too: the
    // ground within a pixel of the views from below of anything closed
    // counts as closed.
    let low_resolution = (resolution / 2).max(16);
    let pixel = 2.0 * frame.radius / low_resolution as f32;
    let reach = (pixel / ground.texel()).ceil() as usize + 1;
    let open_ground = erode(&open_ground, GROUND_TEXELS, reach);
    let open_side = |id: u32, side: usize| outside(sky_seen[id as usize][side] as f32 * per_sky);

    // From below: each face side gets how outside what's in front of it is,
    // in 1/255ths, the most it gets anywhere in a view.
    let k = workers(&below);
    let mut parts: Vec<(usize, Vec<[u32; 2]>)> = (0..k).map(|w| (w, Vec::new())).collect();
    parts.par_iter_mut().try_for_each(|(first, sides)| {
        let mut raster = Raster::new(low_resolution, LAYERS);
        *sides = vec![[0; 2]; n];
        let mut best = vec![[0u8; 2]; n];
        for &dir in below.iter().skip(*first).step_by(k) {
            let view = View::new(&frame, dir, low_resolution);
            raster.draw(mesh, &view);
            // Fragments closer than this are one surface (at a shared edge).
            let same = 1.0 / view.scale;
            for pixel in 0..low_resolution * low_resolution {
                let layers = pixel * LAYERS..(pixel + 1) * LAYERS;
                let (ids, depths) = (&raster.ids[layers.clone()], &raster.depth[layers]);
                if ids[0] == NO_TRIANGLE {
                    continue;
                }
                // The nearest surface sees the ground where the pixel's ray
                // meets it, or open land if it never does.
                let (x, y) = (pixel % low_resolution, pixel / low_resolution);
                let ray = view.point(x as f32 + 0.5, y as f32 + 0.5);
                let mut in_front = ground.open_at(ray, dir, &open_ground);
                let mut sees = in_front;
                let mut last = f32::NEG_INFINITY;
                for (&id, &z) in ids.iter().zip(depths) {
                    if id == NO_TRIANGLE {
                        break;
                    }
                    if z - last >= same {
                        sees = in_front;
                        last = z;
                    }
                    let s = mesh.side(id, dir);
                    let b = &mut best[id as usize][s];
                    *b = (*b).max((sees * 255.0).round() as u8);
                    // The next surface sees this one's side facing away.
                    in_front = open_side(id, 1 - s);
                }
            }
            for &id in &raster.ids {
                if id != NO_TRIANGLE {
                    let (b, s) = (&mut best[id as usize], &mut sides[id as usize]);
                    s[0] += u32::from(b[0]);
                    s[1] += u32::from(b[1]);
                    *b = [0; 2];
                }
            }
            step()?;
        }
        Ok(())
    })?;
    let mut shares: Vec<f32> = sky_seen.iter().map(|s| (s[0] + s[1]) as f32).collect();
    for (_, sides) in parts {
        for (share, s) in shares.iter_mut().zip(sides) {
            *share += (s[0] + s[1]) as f32 / 255.0;
        }
    }
    let per = 1.0 / directions.len() as f32;
    Ok(shares.into_iter().map(|s| s * per).collect())
}

/// How many workers take `dirs`, each every `workers`-th direction with
/// views and counts of its own: at most 8, as each holds 8 bytes per pixel
/// and layer and 8 to 16 per triangle.
fn workers(dirs: &[Vec3]) -> usize {
    rayon::current_num_threads()
        .clamp(1, 8)
        .min(dirs.len().max(1))
}

/// The views from the `sky` directions: per face side the views that show
/// it, and per ground texel those that see it open.
fn count_from_sky(
    mesh: &Triangles,
    sky: &[Vec3],
    frame: &Frame,
    ground: &Ground,
    resolution: usize,
    step: &(dyn Fn() -> Result<(), Cancelled> + Sync),
) -> Result<(Vec<[u32; 2]>, Vec<u32>), Cancelled> {
    let n = mesh.triangles.len();
    let k = workers(sky);
    let mut parts: Vec<(usize, Vec<[u32; 2]>, Vec<u32>)> =
        (0..k).map(|w| (w, Vec::new(), Vec::new())).collect();
    parts
        .par_iter_mut()
        .try_for_each(|(first, sides, texels)| {
            let mut raster = Raster::new(resolution, 1);
            *sides = vec![[0; 2]; n];
            *texels = vec![0; GROUND_TEXELS * GROUND_TEXELS];
            // Bit `side` is set once a face side is counted in this view.
            let mut counted = vec![0u8; n];
            for &dir in sky.iter().skip(*first).step_by(k) {
                let view = View::new(frame, dir, resolution);
                raster.draw(mesh, &view);
                for &id in &raster.ids {
                    // Seen (nearly) edge on, neither side counts.
                    if id != NO_TRIANGLE
                        && let Some(s) = mesh.facing(id, dir)
                    {
                        let bit = 1 << s;
                        if counted[id as usize] & bit == 0 {
                            counted[id as usize] |= bit;
                            sides[id as usize][s] += 1;
                        }
                    }
                }
                for &id in &raster.ids {
                    if id != NO_TRIANGLE {
                        counted[id as usize] = 0;
                    }
                }
                // A ground texel is open if no mesh is in front of it at or
                // next to its pixel (seen at a grazing angle, a pixel row
                // spans a wide strip of ground, and one past the foot of a
                // wall would see through it), with a couple of pixels'
                // leeway for meshed ground right on it.
                let leeway = 2.0 / view.scale;
                for (t, count) in texels.iter_mut().enumerate() {
                    let p = view.project(ground.point(t));
                    if raster.nearest_around(p) > p.z - leeway {
                        *count += 1;
                    }
                }
                step()?;
            }
            Ok(())
        })?;
    let mut sky_seen = vec![[0u32; 2]; n];
    let mut ground_seen = vec![0u32; GROUND_TEXELS * GROUND_TEXELS];
    for (_, sides, texels) in parts {
        for (a, b) in sky_seen.iter_mut().zip(sides) {
            a[0] += b[0];
            a[1] += b[1];
        }
        for (a, b) in ground_seen.iter_mut().zip(texels) {
            *a += b;
        }
    }
    Ok((sky_seen, ground_seen))
}

/// What every view frames: the scene's bounding sphere.
struct Frame {
    center: Vec3,
    radius: f32,
}

/// An orthographic view of the frame from a direction.
struct View {
    center: Vec3,
    /// Towards the viewer.
    dir: Vec3,
    right: Vec3,
    up: Vec3,
    /// Pixels per world unit.
    scale: f32,
    half: f32,
}

impl View {
    fn new(frame: &Frame, dir: Vec3, resolution: usize) -> Self {
        let (right, up) = dir.any_orthonormal_pair();
        let half = resolution as f32 * 0.5;
        Self {
            center: frame.center,
            dir,
            right,
            up,
            scale: half / frame.radius,
            half,
        }
    }

    /// Pixel coordinates, and the distance away from the viewer.
    fn project(&self, p: Vec3) -> Vec3 {
        let d = p - self.center;
        Vec3::new(
            d.dot(self.right) * self.scale + self.half,
            d.dot(self.up) * self.scale + self.half,
            -d.dot(self.dir),
        )
    }

    /// A point on the ray through pixel coordinates (`x`, `y`).
    fn point(&self, x: f32, y: f32) -> Vec3 {
        self.center
            + self.right * ((x - self.half) / self.scale)
            + self.up * ((y - self.half) / self.scale)
    }
}

/// A square of ground at the mesh's lowest point, twice the frame's
/// diameter across: how open to the sky its texels are decides whether
/// views from below came from outside. Beyond it, the land is open.
struct Ground {
    up: Vec3,
    height: f32,
    /// The square's center and axes.
    center: Vec3,
    a: Vec3,
    b: Vec3,
    half: f32,
}

impl Ground {
    fn new(mesh: &Triangles, frame: &Frame, up: Vec3) -> Self {
        let height = mesh
            .measured_positions()
            .iter()
            .map(|p| p.dot(up))
            .fold(f32::INFINITY, f32::min);
        let (a, b) = up.any_orthonormal_pair();
        Self {
            up,
            height,
            center: frame.center - up * (frame.center.dot(up) - height),
            a,
            b,
            half: 2.0 * frame.radius,
        }
    }

    /// A texel's width.
    fn texel(&self) -> f32 {
        2.0 * self.half / GROUND_TEXELS as f32
    }

    /// The center of texel `t`.
    fn point(&self, t: usize) -> Vec3 {
        let n = GROUND_TEXELS as f32;
        let at = |i: usize| ((i as f32 + 0.5) / n * 2.0 - 1.0) * self.half;
        self.center + self.a * at(t % GROUND_TEXELS) + self.b * at(t / GROUND_TEXELS)
    }

    /// How open (`open`, per texel) the ground is where the line through
    /// `point` along `dir` meets it: 1 beyond the square, or if the line
    /// never comes down to it.
    fn open_at(&self, point: Vec3, dir: Vec3, open: &[f32]) -> f32 {
        let along = dir.dot(self.up);
        if along > -1e-6 {
            return 1.0;
        }
        let hit = point + dir * ((self.height - point.dot(self.up)) / along);
        let d = hit - self.center;
        let n = GROUND_TEXELS as f32;
        let texel = |x: f32| ((x / self.half + 1.0) * 0.5 * n).floor();
        let (i, j) = (texel(d.dot(self.a)), texel(d.dot(self.b)));
        if i < 0.0 || j < 0.0 || i >= n || j >= n {
            return 1.0;
        }
        open[j as usize * GROUND_TEXELS + i as usize]
    }
}

const NO_TRIANGLE: u32 = u32::MAX;

/// One view's nearest `layers` depths and triangle ids per pixel, nearest
/// first.
struct Raster {
    resolution: usize,
    layers: usize,
    depth: Vec<f32>,
    ids: Vec<u32>,
}

impl Raster {
    fn new(resolution: usize, layers: usize) -> Self {
        let n = resolution * resolution * layers;
        Self {
            resolution,
            layers,
            depth: vec![f32::INFINITY; n],
            ids: vec![NO_TRIANGLE; n],
        }
    }

    fn draw(&mut self, mesh: &Triangles, view: &View) {
        self.depth.fill(f32::INFINITY);
        self.ids.fill(NO_TRIANGLE);
        for (id, t) in mesh.triangles.iter().enumerate() {
            let [a, b, c] = t.map(|i| view.project(mesh.positions[i as usize]));
            self.triangle(id as u32, a, b, c);
        }
    }

    /// The nearest depth at the pixel of `p` (pixel coordinates) and the
    /// eight around it, infinite outside the view.
    fn nearest_around(&self, p: Vec3) -> f32 {
        let r = self.resolution as isize;
        let (x, y) = (p.x.floor() as isize, p.y.floor() as isize);
        let mut nearest = f32::INFINITY;
        for v in (y - 1).max(0)..=(y + 1).min(r - 1) {
            for u in (x - 1).max(0)..=(x + 1).min(r - 1) {
                let i = (v as usize * self.resolution + u as usize) * self.layers;
                nearest = nearest.min(self.depth[i]);
            }
        }
        nearest
    }

    fn triangle(&mut self, id: u32, a: Vec3, b: Vec3, c: Vec3) {
        let last = self.resolution as f32 - 1.0;
        let area = edge(a.truncate(), b.truncate(), c.truncate());
        let mut covered = false;
        if area.abs() > 1e-12 {
            // The pixel centers (x + ½, y + ½) in the triangle's box.
            let lo = a.min(b).min(c);
            let hi = a.max(b).max(c);
            let x0 = (lo.x - 0.5).ceil().max(0.0);
            let x1 = (hi.x - 0.5).floor().min(last);
            let y0 = (lo.y - 0.5).ceil().max(0.0);
            let y1 = (hi.y - 0.5).floor().min(last);
            let inv = 1.0 / area;
            let mut y = y0;
            while y <= y1 {
                let mut x = x0;
                while x <= x1 {
                    let p = Vec2::new(x + 0.5, y + 0.5);
                    // Barycentric weights; all ≥ 0 inside, whichever way
                    // the triangle winds.
                    let wa = edge(b.truncate(), c.truncate(), p) * inv;
                    let wb = edge(c.truncate(), a.truncate(), p) * inv;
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
            if m.x >= 0.0 && m.y >= 0.0 && m.x <= last + 1.0 && m.y <= last + 1.0 {
                self.test(m.x.min(last) as usize, m.y.min(last) as usize, m.z, id);
            }
        }
    }

    /// Inserts a fragment among the pixel's nearest ones.
    fn test(&mut self, x: usize, y: usize, depth: f32, id: u32) {
        let start = (y * self.resolution + x) * self.layers;
        let depths = &mut self.depth[start..start + self.layers];
        let Some(at) = depths.iter().position(|&d| depth < d) else {
            return;
        };
        let ids = &mut self.ids[start..start + self.layers];
        depths.copy_within(at..self.layers - 1, at + 1);
        ids.copy_within(at..self.layers - 1, at + 1);
        depths[at] = depth;
        ids[at] = id;
    }
}

/// The least of `values` (rows of `side`) within `reach` of each, along
/// rows and columns (a square around it).
fn erode(values: &[f32], side: usize, reach: usize) -> Vec<f32> {
    let pass = |values: &[f32], at: &dyn Fn(usize, usize) -> usize| {
        let mut out = vec![0.0; values.len()];
        for row in 0..side {
            for i in 0..side {
                let lo = i.saturating_sub(reach);
                let hi = (i + reach).min(side - 1);
                out[at(row, i)] = (lo..=hi)
                    .map(|j| values[at(row, j)])
                    .fold(f32::INFINITY, f32::min);
            }
        }
        out
    };
    let rows = pass(values, &|row, i| row * side + i);
    pass(&rows, &|column, i| i * side + column)
}

/// Twice the signed area of triangle (a, b, p).
fn edge(a: Vec2, b: Vec2, p: Vec2) -> f32 {
    (b - a).perp_dot(p - a)
}

#[cfg(test)]
mod tests {
    use gw_core::mesh::{Material, MeshNode, Primitive};
    use gw_core::progress::Progress;

    use super::*;

    /// Two triangles spanning corner `p` and edges `u` and `v`.
    fn quad(positions: &mut Vec<[f32; 3]>, indices: &mut Vec<u32>, p: Vec3, u: Vec3, v: Vec3) {
        let base = positions.len() as u32;
        positions.extend([p, p + u, p + u + v, p + v].map(|c| c.to_array()));
        indices.extend([0, 1, 2, 0, 2, 3].map(|i| base + i));
    }

    /// The faces of the box `min..max`, without its bottom if `open`: 10
    /// triangles open, 12 closed, the bottom ones first.
    fn boxed(min: Vec3, max: Vec3, open: bool) -> Primitive {
        let (mut positions, mut indices) = (Vec::new(), Vec::new());
        let s = max - min;
        let (x, y, z) = (Vec3::X * s.x, Vec3::Y * s.y, Vec3::Z * s.z);
        let q = &mut |p, u, v| quad(&mut positions, &mut indices, p, u, v);
        q(min, x, z);
        q(min + y, x, z);
        q(min, x, y);
        q(min + z, x, y);
        q(min, y, z);
        q(min + x, y, z);
        if open {
            positions.drain(..4);
            indices.drain(..6);
            for i in &mut indices {
                *i -= 4;
            }
        }
        Primitive::new(positions, None, indices, Arc::new(Material::default()))
    }

    /// A house open underneath (as scans are) with a box inside, and an
    /// eave: a slab sticking out of a wall below the roof.
    fn house() -> MeshScene {
        let shell = boxed(Vec3::new(-1.0, 0.0, -1.0), Vec3::new(1.0, 2.0, 1.0), true);
        let inside = boxed(Vec3::new(-0.3, 0.7, -0.3), Vec3::new(0.3, 1.3, 0.3), false);
        let eave = boxed(Vec3::new(1.0, 1.4, -0.8), Vec3::new(1.8, 1.5, 0.8), false);
        MeshScene::single(Mesh::new("house", vec![shell, inside, eave]))
    }

    fn measure(scene: &MeshScene) -> FaceVisibility {
        measure_blocked(scene, &[])
    }

    fn measure_blocked(scene: &MeshScene, blockers: &[(MeshScene, Mat4)]) -> FaceVisibility {
        let settings = VisibilitySettings {
            directions: 256,
            resolution: 256,
        };
        let progress = Progress::default();
        face_visibility(
            scene,
            Mat4::IDENTITY,
            blockers,
            Vec3::Y,
            &settings,
            progress.span(0.0, 1.0),
        )
        .unwrap()
    }

    #[test]
    fn directions_cover_the_sphere_evenly() {
        let dirs = view_directions(Vec3::Z, 1000);
        assert_eq!(dirs.len(), 1000);
        assert!(dirs.iter().all(|d| d.is_normalized()));
        let sum: Vec3 = dirs.iter().sum();
        assert!(sum.length() < 5.0, "{sum}");
        assert_eq!(dirs.iter().filter(|d| d.z > 0.0).count(), 500);
    }

    #[test]
    fn the_inside_of_a_house_open_underneath_is_hidden() {
        let vis = measure(&house());
        let [shell, inside, eave] = &vis.nodes[0][..] else {
            panic!()
        };
        // Walls and roof are seen from about half the directions, the box
        // inside from none, though views from below would see it through the
        // open underside: they come from ground under the roof.
        assert!(shell.iter().all(|&s| s > 0.3), "{shell:?}");
        assert!(inside.iter().all(|&s| s == 0.0), "{inside:?}");
        // The eave's underside sees no sky, but the open ground under it.
        assert!(eave[..2].iter().all(|&s| s > 0.15), "{eave:?}");
    }

    #[test]
    fn eaves_see_meshed_ground_that_sees_the_sky() {
        // The same, standing on a patio (meshed ground all around).
        let mut scene = house();
        let mut node = MeshNode::new("patio", None, Mat4::IDENTITY);
        let (mut positions, mut indices) = (Vec::new(), Vec::new());
        quad(
            &mut positions,
            &mut indices,
            Vec3::new(1.0, 0.0, -3.0),
            Vec3::Z * 6.0,
            Vec3::X * 2.0,
        );
        let patio = Primitive::new(positions, None, indices, Arc::new(Material::default()));
        node.mesh = Some(Arc::new(Mesh::new("patio", vec![patio])));
        scene.nodes.push(node);
        let vis = measure(&scene);
        let [_, inside, eave] = &vis.nodes[0][..] else {
            panic!()
        };
        assert!(inside.iter().all(|&s| s == 0.0), "{inside:?}");
        assert!(eave[..2].iter().all(|&s| s > 0.15), "{eave:?}");
        assert!(
            vis.nodes[1][0].iter().all(|&s| s > 0.3),
            "{:?}",
            vis.nodes[1]
        );
    }

    #[test]
    fn blockers_close_openings_without_being_measured() {
        // Walls without a roof, with a box inside that sees the sky.
        let (mut positions, mut indices) = (Vec::new(), Vec::new());
        let (x, y, z) = (Vec3::X * 2.0, Vec3::Y * 2.0, Vec3::Z * 2.0);
        let min = Vec3::new(-1.0, 0.0, -1.0);
        quad(&mut positions, &mut indices, min, x, y);
        quad(&mut positions, &mut indices, min + z, x, y);
        quad(&mut positions, &mut indices, min, y, z);
        quad(&mut positions, &mut indices, min + x, y, z);
        let walls = Primitive::new(positions, None, indices, Arc::new(Material::default()));
        let inside = boxed(Vec3::new(-0.3, 0.7, -0.3), Vec3::new(0.3, 1.3, 0.3), false);
        let scene = MeshScene::single(Mesh::new("ruin", vec![walls, inside]));
        let open = measure(&scene);
        assert!(
            open.nodes[0][1].iter().any(|&s| s > 0.1),
            "{:?}",
            open.nodes
        );

        // A lid on another layer, turned and moved into place by its transform.
        let (mut positions, mut indices) = (Vec::new(), Vec::new());
        quad(&mut positions, &mut indices, Vec3::ZERO, x, z);
        let lid = Primitive::new(positions, None, indices, Arc::new(Material::default()));
        let lid = MeshScene::single(Mesh::new("lid", vec![lid]));
        let place = Mat4::from_translation(Vec3::new(-1.0, 2.0, -1.0));
        let closed = measure_blocked(&scene, &[(lid, place)]);
        assert_eq!(closed.nodes.len(), 1, "blockers get no shares");
        let [walls, inside] = &closed.nodes[0][..] else {
            panic!()
        };
        assert!(inside.iter().all(|&s| s == 0.0), "{inside:?}");
        assert!(walls.iter().all(|&s| s > 0.2), "{walls:?}");
    }

    #[test]
    fn tiny_triangles_count_as_seen() {
        // A speck far smaller than a pixel on the roof.
        let mut scene = house();
        let mut node = MeshNode::new("speck", None, Mat4::IDENTITY);
        let speck = Primitive::new(
            vec![[0.0, 2.01, 0.0], [1e-4, 2.01, 0.0], [0.0, 2.01, 1e-4]],
            None,
            vec![0, 1, 2],
            Arc::new(Material::default()),
        );
        node.mesh = Some(Arc::new(Mesh::new("speck", vec![speck])));
        scene.nodes.push(node);
        let vis = measure(&scene);
        assert!(vis.nodes[1][0][0] > 0.25, "{:?}", vis.nodes[1]);
    }

    #[test]
    fn split_separates_the_inside() {
        let scene = house();
        let vis = measure(&scene);
        let split = vis.split(&scene, 0.05);
        let stats = |s: &MeshScene| s.stats().triangles;
        assert_eq!(stats(&split.seen), 10 + 12);
        assert_eq!(stats(&split.hidden), 12);
        assert_eq!(split.seen.nodes.len(), 1);

        // Nothing hidden: the mesh is shared, and the other part is empty.
        let split = vis.split(&scene, 0.0);
        let (a, b) = (&scene.nodes[0].mesh, &split.seen.nodes[0].mesh);
        assert!(Arc::ptr_eq(a.as_ref().unwrap(), b.as_ref().unwrap()));
        assert!(split.hidden.nodes[0].mesh.is_none());
    }
}
