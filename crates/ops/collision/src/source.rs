//! What collision needs from a document, binned by place, and building one
//! tile of the grid from it.
//!
//! A [`CollisionSource`] is a compact copy of the visible splats' footprints
//! (28 bytes each) and the meshes' triangles, in the grid frame, in bins of
//! `BIN`² cell columns. It doesn't borrow the document, so tiles can be
//! built on another thread while the document is edited, and a tile only
//! reads the bins that reach it: memory and time grow with the area around
//! the walker, not with the scene.

use glam::{IVec2, IVec3, Mat3, Mat4, Quat, Vec2, Vec3, Vec3Swizzles};
use gw_core::{Document, SplatState};

use super::{
    BRICK, Brick, CellMap, CollisionParams, Coverage, MAX_SAMPLES, MIN_ALPHA, TileKey, TileMap,
    parallel_chunks, remove_small_clusters,
};

/// Tiles are columns of `TILE` × `TILE` cells, as high as the scene.
pub const TILE: i32 = 64;
/// Bricks along a tile's side.
pub(super) const TILE_BRICKS: i32 = TILE / BRICK;
/// Cells around a tile that are built too and then dropped, so a floater can
/// be told from the end of something bigger reaching in from a neighbour.
/// One brick, so the region stays brick-aligned.
const MARGIN: i32 = BRICK;
/// Footprints are binned by their center into columns of `BIN`² cells.
const BIN: i32 = 16;

/// One splat as collision sees it: a disc along its two longest axes.
#[derive(Clone, Copy)]
struct Footprint {
    /// In the grid frame, world units.
    center: Vec3,
    /// The two longest 1σ axes, in cells × [`CollisionSource::axis_scale`]
    /// (they are at most `max_splat_cells` long, so they fit in `i16`).
    a: [i16; 3],
    b: [i16; 3],
    /// Opacity (with the layer's), in 65535ths.
    alpha: u16,
}

/// The footprints whose centers are in one bin.
struct Bin {
    /// How far the farthest-reaching one reaches beyond its center, in
    /// world units (3σ plus a cell).
    reach: f32,
    footprints: Box<[Footprint]>,
}

/// See the module docs.
pub struct CollisionSource {
    params: CollisionParams,
    frame: Quat,
    /// Fixed-point steps per cell of [`Footprint::a`] and `b`.
    axis_scale: f32,
    bins: TileMap<Bin>,
    triangles: Vec<[Vec3; 3]>,
    /// Indices into `triangles` of those touching each tile or its margin.
    tile_triangles: TileMap<Vec<u32>>,
    footprints: usize,
}

impl CollisionSource {
    /// Gathers the visible splats and meshes of `doc`, turned by `frame`
    /// into a frame whose +Y points up.
    pub fn new(doc: &Document, frame: Quat, params: &CollisionParams) -> Self {
        let to_grid = Mat4::from_quat(frame);
        // Hidden layers get `None`: their splats are skipped.
        let layers: Vec<Option<(Mat4, f32)>> = doc
            .layers()
            .iter()
            .enumerate()
            .map(|(i, l)| {
                l.is_shown()
                    .then(|| (to_grid * doc.layer_matrix(i), l.adjust.opacity))
            })
            .collect();
        let axis_scale = (i16::MAX - 1) as f32 / params.max_splat_cells.max(1e-3);
        let bin_size = BIN as f32 * params.cell;

        let mut parts = parallel_chunks(doc.splats().len(), 100_000, |range| {
            let mut map = TileMap::<(f32, Vec<Footprint>)>::default();
            for i in range {
                if let Some((f, reach)) = footprint(doc, i, &layers, params, axis_scale) {
                    let key = (f.center.xz() / bin_size).floor().as_ivec2();
                    let (bin_reach, list) = map.entry(key).or_default();
                    *bin_reach = bin_reach.max(reach);
                    list.push(f);
                }
            }
            map
        });
        // Each thread found some of each bin's footprints: join them, a bin
        // at a time so there's never a second copy of them all.
        let mut sizes = TileMap::<usize>::default();
        for part in &parts {
            for (&key, (_, list)) in part {
                *sizes.entry(key).or_default() += list.len();
            }
        }
        let footprints = sizes.values().sum();
        let mut bins = TileMap::<Bin>::default();
        for (key, size) in sizes {
            let mut joined = Vec::with_capacity(size);
            let mut reach: f32 = 0.0;
            for part in &mut parts {
                if let Some((r, list)) = part.remove(&key) {
                    reach = reach.max(r);
                    joined.extend(list);
                }
            }
            let footprints = joined.into_boxed_slice();
            bins.insert(key, Bin { reach, footprints });
        }

        let tile_size = TILE as f32 * params.cell;
        let triangles = mesh_triangles(doc, to_grid);
        let mut tile_triangles = TileMap::<Vec<u32>>::default();
        let margin = MARGIN as f32 * params.cell;
        for (i, tri) in triangles.iter().enumerate() {
            let lo = tri[0].min(tri[1]).min(tri[2]).xz() - margin;
            let hi = tri[0].max(tri[1]).max(tri[2]).xz() + margin;
            let lo = (lo / tile_size).floor().as_ivec2();
            let hi = (hi / tile_size).floor().as_ivec2();
            for x in lo.x..=hi.x {
                for z in lo.y..=hi.y {
                    tile_triangles
                        .entry(IVec2::new(x, z))
                        .or_default()
                        .push(i as u32);
                }
            }
        }

        Self {
            params: *params,
            frame,
            axis_scale,
            bins,
            triangles,
            tile_triangles,
            footprints,
        }
    }

    pub fn params(&self) -> &CollisionParams {
        &self.params
    }

    /// Rotation from world space into the grid's frame.
    pub fn frame(&self) -> Quat {
        self.frame
    }

    /// Splats kept (visible, not too faint, not huge).
    pub fn footprints(&self) -> usize {
        self.footprints
    }

    /// Roughly the memory this holds, in bytes.
    pub fn memory(&self) -> usize {
        self.footprints * size_of::<Footprint>()
            + self.bins.len() * (size_of::<Bin>() + size_of::<IVec2>())
            + self.triangles.len() * size_of::<[Vec3; 3]>()
            + self
                .tile_triangles
                .values()
                .map(|t| t.len() * 4)
                .sum::<usize>()
    }

    /// Where bin `key`'s footprints can reach, in world units along X and Z,
    /// plus a tile margin (so a tile whose margin they reach counts).
    fn bin_bounds(&self, key: IVec2, bin: &Bin) -> (Vec2, Vec2) {
        let size = BIN as f32 * self.params.cell;
        let grow = bin.reach + MARGIN as f32 * self.params.cell;
        (
            key.as_vec2() * size - grow,
            (key + 1).as_vec2() * size + grow,
        )
    }

    /// Tiles that can hold something solid: those splats or triangles reach.
    pub fn tiles(&self) -> Vec<TileKey> {
        let tile_size = TILE as f32 * self.params.cell;
        let mut keys = TileMap::<()>::default();
        for (&key, bin) in &self.bins {
            let (lo, hi) = self.bin_bounds(key, bin);
            let lo = (lo / tile_size).floor().as_ivec2();
            let hi = (hi / tile_size).floor().as_ivec2();
            for x in lo.x..=hi.x {
                for z in lo.y..=hi.y {
                    keys.insert(IVec2::new(x, z), ());
                }
            }
        }
        keys.extend(self.tile_triangles.keys().map(|&k| (k, ())));
        keys.into_keys().collect()
    }

    /// Builds the solid cells of tile `key`.
    pub fn build_tile(&self, key: TileKey) -> Tile {
        let cell = self.params.cell;
        let lo = key * TILE - MARGIN;
        let hi = (key + 1) * TILE + MARGIN;
        let (lo_w, hi_w) = (lo.as_vec2() * cell, hi.as_vec2() * cell);

        let mut coverage = Coverage::new(cell, lo, hi);
        // Bins far enough out to hold the widest splat that could reach in.
        let farthest = (3.0 * self.params.max_splat_cells + 1.0) * cell;
        let bin_size = BIN as f32 * cell;
        let first = ((lo_w - farthest) / bin_size).floor().as_ivec2();
        let last = ((hi_w + farthest) / bin_size).floor().as_ivec2();
        for z in first.y..=last.y {
            for x in first.x..=last.x {
                let bin_key = IVec2::new(x, z);
                let Some(bin) = self.bins.get(&bin_key) else {
                    continue;
                };
                let (b_lo, b_hi) = self.bin_bounds(bin_key, bin);
                if b_hi.x < lo_w.x || b_lo.x > hi_w.x || b_hi.y < lo_w.y || b_lo.y > hi_w.y {
                    continue;
                }
                for f in &bin.footprints {
                    self.spread(f, lo_w, hi_w, &mut coverage);
                }
            }
        }
        let mut bricks = coverage.solid(self.params.coverage);
        remove_small_clusters(&mut bricks, self.params.min_cluster, (lo, hi));

        // Meshes are solid wherever they are, however small; where they
        // share a cell with splats, their height wins (it's exact).
        if let Some(list) = self.tile_triangles.get(&key) {
            let mut meshes = Coverage::new(cell, lo, hi);
            for &i in list {
                triangle_coverage(&self.triangles[i as usize], cell, &mut meshes);
            }
            for (key, mesh) in meshes.solid(0.5) {
                match bricks.get_mut(&key) {
                    Some(brick) => brick.add_mesh(&mesh),
                    None => {
                        bricks.insert(key, mesh);
                    }
                }
            }
        }

        // Keep the tile itself; the margin was only there for the clusters.
        let first = key * TILE_BRICKS;
        let last = first + TILE_BRICKS;
        bricks.retain(|b, brick| {
            b.x >= first.x
                && b.x < last.x
                && b.z >= first.y
                && b.z < last.y
                && brick.bits.iter().any(|&w| w != 0)
        });
        Tile { key, bricks }
    }

    /// Spreads `f` over the cells it covers in `coverage`'s region (whose
    /// corners in world units are `lo`, `hi`). An opaque Gaussian disc of 1σ
    /// radii `a`, `b` hides an area of 2π·|a × b|.
    fn spread(&self, f: &Footprint, lo: Vec2, hi: Vec2, coverage: &mut Coverage) {
        let cell = self.params.cell;
        let half = 0.5 * cell;
        let unit = cell / self.axis_scale;
        let a = Vec3::from(f.a.map(f32::from)) * unit;
        let b = Vec3::from(f.b.map(f32::from)) * unit;
        let (la, lb) = (a.length(), b.length());
        // Nothing of it reaches the region.
        let reach = 3.0 * la + cell;
        let c = f.center;
        if c.x + reach < lo.x || c.x - reach > hi.x || c.z + reach < lo.y || c.z - reach > hi.y {
            return;
        }
        let alpha = f32::from(f.alpha) / 65535.0;
        let total = alpha * std::f32::consts::TAU * a.cross(b).length() / (cell * cell);
        // Splats within about a cell go to the cell of their center: cells
        // are what the walker resolves anyway, and most splats are this small.
        if 3.0 * la <= cell {
            coverage.add(c, total);
            return;
        }
        // Sample ±3σ on a grid about 1σ apart, but at least half a cell and
        // at most a cell (6 samples across: enough for coverage, which is
        // only compared to a threshold); the weights of the separable
        // Gaussian are normalized so the samples add up to `total`.
        let samples = |l: f32| {
            let spacing = l.clamp(half, cell);
            ((6.0 * l / spacing).ceil() as usize).clamp(1, MAX_SAMPLES)
        };
        let (nu, nv) = (samples(la), samples(lb));
        let mut wu = [0.0f32; MAX_SAMPLES];
        let mut wv = [0.0f32; MAX_SAMPLES];
        let fill = |w: &mut [f32], n: usize| {
            let mut sum = 0.0;
            for (k, w) in w[..n].iter_mut().enumerate() {
                let u = -3.0 + (k as f32 + 0.5) * 6.0 / n as f32;
                *w = (-0.5 * u * u).exp();
                sum += *w;
            }
            sum
        };
        let norm = total / (fill(&mut wu, nu) * fill(&mut wv, nv));
        for (ku, &wu) in wu[..nu].iter().enumerate() {
            let u = -3.0 + (ku as f32 + 0.5) * 6.0 / nu as f32;
            for (kv, &wv) in wv[..nv].iter().enumerate() {
                let v = -3.0 + (kv as f32 + 0.5) * 6.0 / nv as f32;
                let amount = wu * wv * norm;
                if amount > 1e-3 {
                    coverage.add(c + a * u + b * v, amount);
                }
            }
        }
    }
}

/// The solid cells of one tile, made by [`CollisionSource::build_tile`] and
/// added to a grid with [`super::CollisionGrid::insert`].
pub struct Tile {
    pub(super) key: TileKey,
    pub(super) bricks: CellMap<Brick>,
}

impl Tile {
    pub fn key(&self) -> TileKey {
        self.key
    }
}

/// Splat `i` as collision sees it and how far it reaches from its center
/// (see [`Bin::reach`]), or `None` if it doesn't count: hidden, deleted, too
/// faint, or so large it's mostly sky and background haze.
fn footprint(
    doc: &Document,
    i: usize,
    layers: &[Option<(Mat4, f32)>],
    params: &CollisionParams,
    axis_scale: f32,
) -> Option<(Footprint, f32)> {
    let splats = doc.splats();
    if doc.states()[i].has(SplatState::HIDDEN | SplatState::DELETED) {
        return None;
    }
    let (model, layer_opacity) = layers[doc.layer_of()[i] as usize]?;
    if !doc.is_kept(i) {
        return None;
    }
    let drawn = splats.gaussian(i);
    let alpha = drawn.opacity * layer_opacity;
    if alpha < MIN_ALPHA {
        return None;
    }
    let placed = Mat3::from_mat4(model) * drawn.axes();
    let mut axes = [placed.x_axis, placed.y_axis, placed.z_axis];
    axes.sort_by(|p, q| q.length_squared().total_cmp(&p.length_squared()));
    let [a, b, _] = axes;
    let la = a.length();
    if la.is_nan() || la > params.max_splat_cells * params.cell {
        return None;
    }
    let fixed = |v: Vec3| {
        (v / params.cell * axis_scale)
            .round()
            .to_array()
            .map(|c| c as i16)
    };
    let footprint = Footprint {
        center: model.transform_point3(Vec3::from(splats.positions[i])),
        a: fixed(a),
        b: fixed(b),
        alpha: (alpha.min(1.0) * 65535.0).round() as u16,
    };
    Some((footprint, 3.0 * la + params.cell))
}

/// The triangles of visible meshes, as shown (without hidden faces, and cut
/// by their crops), in the grid frame.
fn mesh_triangles(doc: &Document, to_grid: Mat4) -> Vec<[Vec3; 3]> {
    let mut triangles = Vec::new();
    for (layer_index, layer) in doc.layers().iter().enumerate() {
        if !layer.is_shown() {
            continue;
        }
        let Some(scene) = doc.scene_as_shown(layer_index) else {
            continue;
        };
        let layer_matrix = to_grid * doc.layer_matrix(layer_index);
        for (node, resolved) in scene.nodes.iter().zip(scene.resolve()) {
            let Some(mesh) = node.mesh.as_ref().filter(|_| resolved.visible) else {
                continue;
            };
            let m = layer_matrix * resolved.matrix;
            for prim in &mesh.primitives {
                let p = |i: u32| m.transform_point3(Vec3::from(prim.positions[i as usize]));
                for tri in prim.indices.as_chunks::<3>().0 {
                    triangles.push([p(tri[0]), p(tri[1]), p(tri[2])]);
                }
            }
        }
    }
    triangles
}

/// Marks the cells `tri` crosses (in `coverage`'s region).
fn triangle_coverage(tri: &[Vec3; 3], cell: f32, coverage: &mut Coverage) {
    let [a, b, c] = *tri;
    // Barycentric samples at most half a cell apart.
    let longest = (b - a).length().max((c - a).length()).max((c - b).length());
    let n = ((longest / (0.5 * cell)).ceil() as usize).clamp(1, 4096);
    for i in 0..=n {
        for j in 0..=n - i {
            let (s, t) = (i as f32 / n as f32, j as f32 / n as f32);
            coverage.add(a + (b - a) * s + (c - a) * t, 1.0);
        }
    }
}

/// The tiles touching the square of half-width `radius` around `p` (in the
/// grid frame; heights don't matter), for cells of edge `cell`.
pub fn tiles_around(p: Vec3, radius: f32, cell: f32) -> impl Iterator<Item = TileKey> {
    let size = TILE as f32 * cell;
    let lo = ((p.xz() - radius) / size).floor().as_ivec2();
    let hi = ((p.xz() + radius) / size).floor().as_ivec2();
    (lo.y..=hi.y).flat_map(move |z| (lo.x..=hi.x).map(move |x| IVec2::new(x, z)))
}

/// The tile holding brick `key`.
pub(super) fn tile_of_brick(key: IVec3) -> TileKey {
    IVec2::new(key.x.div_euclid(TILE_BRICKS), key.z.div_euclid(TILE_BRICKS))
}
