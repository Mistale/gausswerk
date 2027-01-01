//! The sky as seen from directions all over it: the directions, the views
//! that depth maps of what blocks it are drawn with, and what the mesh shader
//! needs to look those maps up ([`GpuSky`]). Contact shadows
//! (`contact_shadows.rs`) and other passes' sky maps (`light_maps.rs`) have
//! them in common.

use bytemuck::Zeroable;
use glam::Vec3;
use gw_core::bounds::box_corners;
use gw_core::sampling::GOLDEN_ANGLE;

use super::clusters::CasterBox;
use crate::splat::contact_shadows::ClusterBoxes;
use crate::splat::{self, SkyView};

/// Sky directions sampled at once: for splats, and by each pixel of a mesh.
pub(super) const DIRECTIONS: usize = 64;
/// Sets of so many directions, each between the others'. A mesh's pixel takes
/// one of the sets, and averages with those next to it, which take the others
/// (`quad_average` in `mesh.wgsl`): under a roof few directions see the sky,
/// and with one set each of those draws an outline of its own on the floor.
pub(super) const SETS: usize = 4;
/// A kept map holds a direction of each set, side by side in so many rows.
pub(super) const TILES: u32 = 2;
/// How far the sets are turned from one another, which puts their directions
/// about as far apart as as many spread evenly.
const SET_TURN: f32 = 1.728;
/// Most clusters: texture arrays have at most 256 layers in WebGPU.
pub(super) const MAX_CLUSTERS: usize = splat::contact_shadows::MAX_CLUSTERS;
/// The most maps the mesh shader takes (`Sky` in `frame.wgsl`), of all clusters.
const MAX_MAPS: usize = DIRECTIONS * SETS * MAX_CLUSTERS;
/// The most sky directions it takes of a cluster in a set (the maps other
/// crates ask for have more than the viewport's).
pub(super) const MAX_DIRECTIONS: usize = 128;

/// Mirrors `SkyView` in `frame.wgsl`: a view's matrix, without what the others
/// say already: each pixel of a mesh reads one per direction.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct GpuSkyView {
    x: [f32; 4],
    y: [f32; 4],
    dir: [f32; 4],
}

impl GpuSkyView {
    fn new(view: &SkyView) -> Self {
        let matrix = view.matrix();
        // Depth is (eye − p) · dir / far: its row's offset is eye · dir / far.
        let eye = matrix.row(2).w * view.far;
        Self {
            x: matrix.row(0).to_array(),
            y: matrix.row(1).to_array(),
            dir: view.dir.extend(eye).to_array(),
        }
    }
}

/// Mirrors `Sky` in `frame.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct GpuSky {
    /// A cluster's maps after the other's, a set's after the other's.
    views: [GpuSkyView; MAX_MAPS],
    /// Directions of each cluster in a set (0 = off), strength, clusters, and
    /// sets that are done.
    pub(super) params: [f32; 4],
    /// The up axis, and rows of tiles in a map.
    up: [f32; 4],
    /// `hi`'s last: the depth range of the cluster's maps.
    clusters: ClusterBoxes,
}

impl GpuSky {
    /// The maps of `clusters` (as many views each, at most [`MAX_DIRECTIONS`])
    /// at `strength`, around the up axis `up`: a direction in each.
    pub(super) fn new(clusters: &[Cluster], up: Vec3, strength: f32) -> Self {
        let views = clusters.first().map_or(0, |c| c.views.len());
        let mut sky = Self::with_sets(clusters, up, views, 1);
        sky.params[1] = strength;
        sky
    }

    /// The same at full strength, for `sets` of so many `directions` tiled in
    /// the maps, the first of which is done.
    pub(super) fn with_sets(
        clusters: &[Cluster],
        up: Vec3,
        directions: usize,
        sets: usize,
    ) -> Self {
        let mut sky = Self::zeroed();
        let of_set = |set| {
            let range = set * directions..(set + 1) * directions;
            clusters.iter().flat_map(move |c| &c.views[range.clone()])
        };
        for (slot, view) in sky.views.iter_mut().zip((0..sets).flat_map(of_set)) {
            *slot = GpuSkyView::new(view);
        }
        let tiles = if sets > 1 { TILES } else { 1 };
        sky.params = [directions as f32, 1.0, clusters.len() as f32, 1.0];
        sky.up = up.extend(tiles as f32).to_array();
        sky.clusters = cluster_boxes(clusters);
        sky
    }
}

/// Casters that stand together, and the sky's views of them.
pub(super) struct Cluster {
    /// The box around the casters.
    pub(super) casters: CasterBox,
    /// A set's after the other's, all with the same depth range.
    pub(super) views: Vec<SkyView>,
}

/// The casters' boxes, as the shaders find what's nearest to which.
pub(super) fn cluster_boxes(clusters: &[Cluster]) -> ClusterBoxes {
    let mut boxes = ClusterBoxes::zeroed();
    for (i, c) in clusters.iter().take(MAX_CLUSTERS).enumerate() {
        boxes.lo[i] = c.casters.lo.extend(c.casters.size()).to_array();
        let far = c.views.first().map_or(1.0, |v| v.far);
        boxes.hi[i] = c.casters.hi.extend(far).to_array();
    }
    boxes
}

/// Contact shadows' directions, a set after the other: each is a spiral as
/// [`hemisphere_direction`]'s, a bit higher than the last one and turned.
pub(super) fn set_directions(up: Vec3) -> impl Iterator<Item = Vec3> {
    (0..SETS * DIRECTIONS).map(move |i| {
        let (set, k) = (i / DIRECTIONS, i % DIRECTIONS);
        let height = (k as f32 + (set as f32 + 0.5) / SETS as f32) / DIRECTIONS as f32;
        spiral(height, k as f32 * GOLDEN_ANGLE + set as f32 * SET_TURN, up)
    })
}

/// Direction `k` of `n`, spread evenly over the hemisphere around `up`
/// (a Fibonacci spiral: equal heights cut equal areas of a sphere).
pub(super) fn hemisphere_direction(k: usize, n: usize, up: Vec3) -> Vec3 {
    spiral((k as f32 + 0.5) / n as f32, k as f32 * GOLDEN_ANGLE, up)
}

/// The direction `z` up the `up` axis, turned `phi` around it.
fn spiral(z: f32, phi: f32, up: Vec3) -> Vec3 {
    let (a, b) = up.any_orthonormal_pair();
    let r = (1.0 - z * z).max(0.0).sqrt();
    (up * z + (a * phi.cos() + b * phi.sin()) * r).normalize()
}

/// The views of the box `region` from each of `directions`, in maps
/// `map_size` texels wide. They see what's up to `reach` outside the box
/// towards the sky, and nothing farther out.
pub(super) fn sky_views(
    region: &CasterBox,
    up: Vec3,
    reach: f32,
    directions: impl IntoIterator<Item = Vec3>,
    map_size: u32,
) -> Vec<SkyView> {
    let (lo, hi) = (region.lo, region.hi);
    let center = (lo + hi) * 0.5;
    let reach = reach.max(0.0);
    // The other way there's room for the ground the box shades: twice the
    // sphere around it at least, the same for all.
    let far = reach + 2.0 * region.size();
    (directions.into_iter().enumerate())
        .map(|(k, dir)| {
            // How far the box extends towards the sky.
            let extent = ((hi - lo) * 0.5).dot(dir.abs()).max(1e-3);
            let hint = if dir.dot(up).abs() > 0.99 {
                up.any_orthonormal_vector()
            } else {
                up
            };
            let eye = center + dir * (extent + reach);
            let view = glam::camera::rh::view::look_to_mat4(eye, -dir, hint);
            // Each map covers the box as seen from its direction, which is
            // tighter than the sphere around it for flat or long boxes.
            let (mut min, mut max) = (glam::Vec2::INFINITY, glam::Vec2::NEG_INFINITY);
            for c in box_corners(lo, hi) {
                let p = view.transform_point3(c).truncate();
                min = min.min(p);
                max = max.max(p);
            }
            SkyView {
                view,
                proj: glam::camera::rh::proj::directx::orthographic(
                    min.x, max.x, min.y, max.y, 0.0, far,
                ),
                dir,
                far,
                texel: (max - min).max_element() / map_size as f32,
                seed: k as u32,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directions_cover_the_hemisphere_evenly() {
        let up = Vec3::new(0.0, 0.0, 1.0);
        let dirs: Vec<Vec3> = (0..DIRECTIONS)
            .map(|k| hemisphere_direction(k, DIRECTIONS, up))
            .collect();
        assert!(dirs.iter().all(|d| d.dot(up) > 0.0 && d.is_normalized()));
        // Even in solid angle: the mean height is ½, and they balance out
        // sideways.
        let mean = dirs.iter().sum::<Vec3>() / DIRECTIONS as f32;
        assert!((mean.z - 0.5).abs() < 0.01, "{mean}");
        assert!(mean.truncate().length() < 0.05, "{mean}");
    }

    #[test]
    fn sets_of_directions_lie_between_each_other() {
        let dirs: Vec<Vec3> = set_directions(Vec3::Z).collect();
        assert!(dirs.iter().all(|d| d.z > 0.0 && d.is_normalized()));
        let mean = dirs.iter().sum::<Vec3>() / dirs.len() as f32;
        assert!((mean.z - 0.5).abs() < 0.01, "{mean}");
        // The nearest other is about as far as in one spiral of them all.
        let nearest = |dirs: &[Vec3]| {
            let of = |i: usize| {
                let others = (0..dirs.len()).filter(move |&j| j != i);
                others.map(move |j| dirs[i].angle_between(dirs[j]))
            };
            let least = (0..dirs.len()).map(|i| of(i).fold(f32::INFINITY, f32::min));
            least.sum::<f32>() / dirs.len() as f32
        };
        let n = dirs.len();
        let spiral: Vec<Vec3> = (0..n)
            .map(|k| hemisphere_direction(k, n, Vec3::Z))
            .collect();
        let (sets, spiral) = (nearest(&dirs), nearest(&spiral));
        assert!(sets > 0.8 * spiral, "{sets} vs {spiral}");
    }

    /// The shader's version of a view's matrix (`sky_lookup` in `pbr.wgsl`).
    #[test]
    fn a_gpu_view_says_what_its_matrix_does() {
        let region = CasterBox {
            lo: Vec3::new(-3.0, 1.0, -2.0),
            hi: Vec3::new(4.0, 3.0, 9.0),
        };
        for view in sky_views(&region, Vec3::Y, 5.0, set_directions(Vec3::Y), 512) {
            let gpu = GpuSkyView::new(&view);
            for p in box_corners(region.lo, region.hi) {
                let row = |r: [f32; 4]| glam::Vec4::from(r).dot(p.extend(1.0));
                let depth = (gpu.dir[3] - view.dir.dot(p)) / view.far;
                let found = Vec3::new(row(gpu.x), row(gpu.y), depth);
                let expected = view.matrix().project_point3(p);
                assert!(found.abs_diff_eq(expected, 1e-4), "{found} vs {expected}");
            }
        }
    }

    #[test]
    fn maps_fit_the_box_seen_from_each_direction() {
        // A flat 10 × 10 × 0.2 deck (Z up): its size is ~7.07, so the box is
        // grown by ~3.54 on every side, to 17.1 × 17.1 × 7.3. The sphere
        // around that would need maps 24.6 wide. From the top direction (7°
        // off vertical, so the box's height adds a little) ~18 is enough.
        let deck = CasterBox {
            lo: Vec3::new(-5.0, -5.0, 0.0),
            hi: Vec3::new(5.0, 5.0, 0.2),
        };
        let region = deck.grown();
        let dirs = (0..DIRECTIONS).map(|k| hemisphere_direction(k, DIRECTIONS, Vec3::Z));
        let views = sky_views(&region, Vec3::Z, 4.0 * deck.size(), dirs, 512);
        let top = &views[DIRECTIONS - 1];
        assert!(top.dir.z > 0.99);
        let width = top.texel * 512.0;
        assert!(width > 17.0 && width < 19.0, "{width}");
        // Every corner of the grown box is inside every map, in depth too.
        for view in &views {
            for c in box_corners(region.lo, region.hi) {
                let p = view.matrix().project_point3(c);
                assert!(p.abs().max_element() <= 1.0 + 1e-4, "{p}");
            }
        }
    }
}
