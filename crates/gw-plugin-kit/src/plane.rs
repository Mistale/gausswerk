//! Planes in the scene, and finding the plane of the surface around a point:
//! from the splats drawn near it, or the mesh faces there. Measure (From
//! plane) and Level use them through `gw_plugin_kit::PlanePicker`.

use glam::{Mat3, Vec3};
use gw_core::Snapshot;
use gw_core::faces::PlacedPrimitive;
use gw_core::scene_setup::flat_normal;
pub use gw_maths::Plane;
use gw_maths::median;
use rayon::prelude::*;

/// The plane of the surface around a point ([`fit_surface`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceFit {
    /// Through the point (moved onto the fitted surface), sign arbitrary.
    pub plane: Plane,
    /// How far around the point the surface was looked at.
    pub radius: f32,
    /// How many splats, or mesh faces, it was fitted to.
    pub samples: usize,
    /// Fitted to mesh faces rather than splats.
    pub mesh: bool,
}

/// Why [`fit_surface`] found no plane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FitError {
    /// Too few splats (or no faces) near the point.
    TooFew,
    /// The surface there isn't flat: a corner, an edge or clutter.
    NotFlat,
}

impl FitError {
    pub fn message(self) -> &'static str {
        match self {
            Self::TooFew => "Too few splats there: make the fit area bigger",
            Self::NotFlat => {
                "Not flat there: click the middle of a flat patch, or make the fit area smaller"
            }
        }
    }
}

/// At least this many splats make a fit.
const MIN_SPLATS: usize = 12;

/// Mesh faces this close to the point (as a share of the radius) mean the
/// point is on the mesh, so the faces decide the plane rather than splats.
const ON_MESH: f32 = 0.05;

/// The plane of the surface within `radius` of `at` (a point on it, e.g.
/// picked): the faces of the mesh `at` lies on, or else the splats drawn
/// near it. Splats are weighted by opacity, and after a first fit those far
/// off the plane (floaters, a wall's edge) are dropped and the plane fitted
/// again. The plane passes through `at` moved onto the fitted surface.
pub fn fit_surface(doc: &Snapshot, at: Vec3, radius: f32) -> Result<SurfaceFit, FitError> {
    if let Some(fit) = fit_mesh(doc, at, radius) {
        return fit;
    }
    fit_splats(doc, at, radius)
}

fn fit_splats(doc: &Snapshot, at: Vec3, radius: f32) -> Result<SurfaceFit, FitError> {
    let matrices: Vec<_> = (0..doc.layers().len())
        .map(|l| doc.layer_matrix(l))
        .collect();
    let r2 = radius * radius;
    // The distance first: `is_drawn` checks the crop, which costs more.
    let near: Vec<(Vec3, f32)> = (0..doc.splats().positions.len())
        .into_par_iter()
        .filter_map(|i| {
            let m = &matrices[doc.layer_of()[i] as usize];
            let p = m.transform_point3(doc.splats().positions[i].into());
            (p.distance_squared(at) <= r2 && doc.is_drawn(i)).then(|| {
                (
                    p,
                    gw_plugin_api::gw_core::encoding::sigmoid(doc.splats().opacities[i]),
                )
            })
        })
        .collect();
    let (mut centroid, mut normal) = weighted_fit(&near)?;
    // Fitted again without the outliers, a few times: those farther off
    // the plane than three (robust) standard deviations, from the median
    // distance, which floaters can't pull up as they do the mean.
    let mut kept = near;
    for _ in 0..3 {
        let plane = Plane::new(centroid, normal);
        let mut off: Vec<f32> = kept.iter().map(|(p, _)| plane.distance(*p).abs()).collect();
        let typical = median(&mut off).unwrap_or(0.0);
        let limit = 3.0 * 1.4826 * typical + radius * 1e-4;
        let before = kept.len();
        kept.retain(|(p, _)| plane.distance(*p).abs() <= limit);
        if kept.len() == before {
            break;
        }
        match weighted_fit(&kept) {
            Ok(fit) => (centroid, normal) = fit,
            // Too few left: keep the last plane.
            Err(_) => break,
        }
    }
    let plane = Plane::new(centroid, normal);
    Ok(SurfaceFit {
        plane: Plane::new(plane.project(at), normal),
        radius,
        samples: kept.len(),
        mesh: false,
    })
}

/// The weighted centroid and normal of `points`.
fn weighted_fit(points: &[(Vec3, f32)]) -> Result<(Vec3, Vec3), FitError> {
    let weight: f32 = points.iter().map(|(_, w)| w).sum();
    if points.len() < MIN_SPLATS || weight <= 1e-6 {
        return Err(FitError::TooFew);
    }
    let centroid = points.iter().map(|(p, w)| *p * *w).sum::<Vec3>() / weight;
    let mut covariance = Mat3::ZERO;
    for (p, w) in points {
        let d = *p - centroid;
        covariance += Mat3::from_cols(d * d.x, d * d.y, d * d.z) * *w;
    }
    covariance *= 1.0 / weight;
    let normal = flat_normal(covariance).ok_or(FitError::NotFlat)?;
    Ok((centroid, normal))
}

/// A mesh's face near a point.
struct Face {
    key: PlacedPrimitive,
    triangle: usize,
    distance: f32,
    /// The normal times twice the area.
    normal: Vec3,
}

/// The shown faces within `radius` of `at`.
fn faces_within(doc: &Snapshot, at: Vec3, radius: f32) -> Vec<Face> {
    let mut faces = Vec::new();
    for placed in doc.placed_primitives() {
        let p = placed.primitive;
        let (lo, hi) = gw_core::bounds::transformed_box(placed.matrix, p.min, p.max);
        if (at.clamp(lo, hi) - at).length() > radius {
            continue;
        }
        let unshown = doc.unshown_faces(&placed).unwrap_or_default();
        let shown = |t: usize| unshown.get(t / 32).is_none_or(|w| w >> (t % 32) & 1 == 0);
        // The box around the sphere, in the mesh's own space: most
        // triangles are ruled out there, before they're moved to the world's.
        let reach = Vec3::splat(radius);
        let to_mesh = placed.matrix.inverse();
        let (lo, hi) = gw_core::bounds::transformed_box(to_mesh, at - reach, at + reach);
        let near = |(t, tri): (usize, &[u32; 3])| {
            let [a, b, c] = tri.map(|i| Vec3::from(p.positions[i as usize]));
            let apart = a.max(b).max(c).cmplt(lo) | a.min(b).min(c).cmpgt(hi);
            if apart.any() || !shown(t) {
                return None;
            }
            let [a, b, c] = [a, b, c].map(|v| placed.matrix.transform_point3(v));
            let distance = closest_on_triangle(at, a, b, c).distance(at);
            (distance <= radius).then(|| Face {
                key: placed.key,
                triangle: t,
                distance,
                normal: (b - a).cross(c - a),
            })
        };
        let triangles = p.indices.as_chunks::<3>().0;
        faces.par_extend(
            triangles
                .par_iter()
                .with_min_len(4096)
                .enumerate()
                .filter_map(near),
        );
    }
    faces
}

/// The nearest of `faces`, those within `radius` of a point, if the point is
/// on it.
fn nearest_on_mesh(faces: &[Face], radius: f32) -> Option<&Face> {
    let nearest = faces
        .iter()
        .min_by(|a, b| a.distance.total_cmp(&b.distance))?;
    (nearest.distance <= radius * ON_MESH).then_some(nearest)
}

/// The face of a mesh `at` (a point on a surface, e.g. picked) is on, by its
/// primitive and its triangle there: `None` where [`fit_surface`], with the
/// same `radius`, goes by the splats.
pub fn face_at(doc: &Snapshot, at: Vec3, radius: f32) -> Option<(PlacedPrimitive, usize)> {
    let faces = faces_within(doc, at, radius);
    nearest_on_mesh(&faces, radius).map(|face| (face.key, face.triangle))
}

/// The plane of the mesh faces within `radius` of `at`, if `at` is on one
/// (`None`: it isn't, so the splats decide). The faces' normals, weighted
/// by area, must agree within about 18°.
fn fit_mesh(doc: &Snapshot, at: Vec3, radius: f32) -> Option<Result<SurfaceFit, FitError>> {
    let faces = faces_within(doc, at, radius);
    let nearest = nearest_on_mesh(&faces, radius)?;
    let side = nearest.normal;
    let (sum, area) = faces.iter().fold((Vec3::ZERO, 0.0), |(s, a), f| {
        let n = if f.normal.dot(side) < 0.0 {
            -f.normal
        } else {
            f.normal
        };
        (s + n, a + f.normal.length())
    });
    if area <= 0.0 {
        // Only zero-area faces: no direction to go by.
        return Some(Err(FitError::NotFlat));
    }
    // Faces around that disagree (the fit area reaches past an edge, or a
    // rough scanned mesh): the clicked face's own plane. Unlike a splat's,
    // a face's normal is exact, so one face is enough.
    let (normal, samples) = if sum.length() >= area * 0.95 {
        (sum, faces.len())
    } else if nearest.normal.length_squared() > 0.0 {
        (nearest.normal, 1)
    } else {
        return Some(Err(FitError::NotFlat));
    };
    Some(Ok(SurfaceFit {
        // On the mesh already: the plane goes through the point.
        plane: Plane::new(at, normal),
        radius,
        samples,
        mesh: true,
    }))
}

/// The point of triangle `abc` nearest `p` (Ericson, Real-Time Collision
/// Detection, 5.1.5).
fn closest_on_triangle(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Vec3 {
    let (ab, ac, ap) = (b - a, c - a, p - a);
    let (d1, d2) = (ab.dot(ap), ac.dot(ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return a;
    }
    let bp = p - b;
    let (d3, d4) = (ab.dot(bp), ac.dot(bp));
    if d3 >= 0.0 && d4 <= d3 {
        return b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return a + ab * (d1 / (d1 - d3));
    }
    let cp = p - c;
    let (d5, d6) = (ab.dot(cp), ac.dot(cp));
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return a + ac * (d2 / (d2 - d6));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        return b + (c - b) * ((d4 - d3) / ((d4 - d3) + (d5 - d6)));
    }
    let denom = va + vb + vc;
    if denom.abs() < 1e-30 {
        // A degenerate (zero-area) triangle.
        return a;
    }
    a + ab * (vb / denom) + ac * (vc / denom)
}

#[cfg(test)]
mod tests {
    use gw_core::{Document, SplatCloud};

    use super::*;

    /// A noisy patch of floor at height `y` (a 41 × 41 grid 2 wide, jittered
    /// by `noise` up and down), turned by `tilt` about the x axis.
    fn floor(y: f32, noise: f32, tilt: f32) -> Vec<Vec3> {
        let turn = glam::Quat::from_rotation_x(tilt.to_radians());
        let mut out = Vec::new();
        for i in 0..41 {
            for j in 0..41 {
                let jitter = noise * (((i * 7 + j * 13) % 11) as f32 / 5.0 - 1.0);
                let p = Vec3::new(i as f32 / 20.0 - 1.0, y + jitter, j as f32 / 20.0 - 1.0);
                out.push(turn * p);
            }
        }
        out
    }

    fn document(points: &[Vec3]) -> Document {
        let mut cloud = SplatCloud::with_capacity(points.len(), 0);
        for p in points {
            cloud.positions.push(p.to_array());
            cloud.scales.push([0.01f32.ln(); 3]);
            cloud.rotations.push([1.0, 0.0, 0.0, 0.0]);
            cloud.opacities.push(3.0);
            cloud.sh_dc.push([0.5; 3]);
        }
        Document::new(cloud, "test")
    }

    #[test]
    fn a_noisy_floor_gives_its_plane_through_the_point() {
        let doc = document(&floor(0.0, 0.01, 4.0));
        let at = glam::Quat::from_rotation_x(4f32.to_radians()) * Vec3::new(0.1, 0.02, 0.2);
        let fit = fit_surface(&doc, at, 0.3).unwrap();
        let want = glam::Quat::from_rotation_x(4f32.to_radians()) * Vec3::Y;
        assert!(
            fit.plane.normal.dot(want).abs() > 0.9995,
            "{}",
            fit.plane.normal
        );
        // Moved onto the floor: the jitter averages out.
        assert!(fit.plane.distance(at).abs() < 0.03);
        assert!(Plane::new(Vec3::ZERO, want).distance(fit.plane.point).abs() < 0.003);
        assert!(!fit.mesh && fit.samples > 50, "{}", fit.samples);
    }

    #[test]
    fn floaters_are_left_out() {
        let mut points = floor(0.0, 0.0, 0.0);
        // A clump above the floor, inside the radius.
        points.extend((0..20).map(|k| Vec3::new(0.01 * k as f32, 0.12, 0.0)));
        let doc = document(&points);
        let fit = fit_surface(&doc, Vec3::ZERO, 0.3).unwrap();
        assert!(fit.plane.normal.dot(Vec3::Y).abs() > 0.9999);
        assert!(fit.plane.point.y.abs() < 1e-3, "{}", fit.plane.point);
    }

    #[test]
    fn corners_and_empty_space_give_no_plane() {
        let mut points = floor(0.0, 0.0, 0.0);
        // A wall along x = 0, standing on the floor.
        points.extend(floor(0.0, 0.0, 90.0).into_iter().map(|p| {
            let p = glam::Quat::from_rotation_z(90f32.to_radians()) * p;
            Vec3::new(p.x, p.y.abs(), p.z)
        }));
        let doc = document(&points);
        assert_eq!(fit_surface(&doc, Vec3::ZERO, 0.3), Err(FitError::NotFlat));
        assert_eq!(
            fit_surface(&doc, Vec3::new(5.0, 5.0, 5.0), 0.3),
            Err(FitError::TooFew)
        );
    }

    /// A mesh layer holding one primitive: two quads meeting at x = 0 in
    /// a 90° fold (the floor z = 0 for x < 0, a wall x = 0 above it), the
    /// floor split into small triangles.
    fn folded_mesh() -> Document {
        use std::sync::Arc;

        use gw_core::Layer;
        use gw_core::mesh::{Material, Mesh, MeshNode, MeshScene, Primitive};
        let mut positions = Vec::new();
        let mut indices = Vec::new();
        for (k, corners) in [
            [
                [-1.0, -1.0, 0.0],
                [0.0, -1.0, 0.0],
                [0.0, 1.0, 0.0],
                [-1.0, 1.0, 0.0],
            ],
            [
                [0.0, -1.0, 0.0],
                [0.0, -1.0, 1.0],
                [0.0, 1.0, 1.0],
                [0.0, 1.0, 0.0],
            ],
        ]
        .into_iter()
        .enumerate()
        {
            positions.extend(corners);
            let o = 4 * k as u32;
            indices.extend([o, o + 1, o + 2, o, o + 2, o + 3]);
        }
        let primitive = Primitive::new(positions, None, indices, Arc::new(Material::default()));
        let mut node = MeshNode::new("node", None, glam::Mat4::IDENTITY);
        node.mesh = Some(Arc::new(Mesh::new("mesh", vec![primitive])));
        let mut scene = MeshScene::default();
        scene.nodes.push(node);
        Document::with_layer(Layer::mesh("mesh", scene))
    }

    #[test]
    fn mesh_faces_give_their_plane() {
        let doc = folded_mesh();
        let fit = fit_surface(&doc, Vec3::new(-0.5, 0.2, 0.0), 0.2).unwrap();
        assert!(fit.mesh);
        assert!(fit.plane.normal.dot(Vec3::Z).abs() > 0.9999);
        // Near the fold, floor and wall disagree: the clicked face decides.
        let fit = fit_surface(&doc, Vec3::new(-0.05, 0.3, 0.0), 0.2).unwrap();
        assert_eq!(fit.samples, 1);
        assert!(fit.plane.normal.dot(Vec3::Z).abs() > 0.9999);
        let fit = fit_surface(&doc, Vec3::new(0.0, 0.3, 0.05), 0.2).unwrap();
        assert!(fit.plane.normal.dot(Vec3::X).abs() > 0.9999);
        // Off the mesh, it's the splats' turn (there are none).
        assert_eq!(
            fit_surface(&doc, Vec3::new(-0.5, 0.0, 0.5), 0.2),
            Err(FitError::TooFew)
        );
    }

    #[test]
    fn the_face_a_point_is_on() {
        let mut doc = folded_mesh();
        let triangle = |doc: &Document, at| face_at(doc, at, 0.2).map(|(_, t)| t);
        assert_eq!(triangle(&doc, Vec3::new(-0.2, -0.5, 0.0)), Some(0));
        assert_eq!(triangle(&doc, Vec3::new(-0.8, 0.5, 0.0)), Some(1));
        assert_eq!(triangle(&doc, Vec3::new(0.0, 0.5, 0.2)), Some(3));
        assert_eq!(triangle(&doc, Vec3::new(-0.5, 0.0, 0.5)), None, "off it");
        doc.layer_mut(0).visible = false;
        assert_eq!(triangle(&doc, Vec3::new(-0.2, -0.5, 0.0)), None);
    }

    #[test]
    fn distances_and_angles_between_planes() {
        let floor = Plane::new(Vec3::ZERO, Vec3::Y * 3.0);
        assert_eq!(floor.distance(Vec3::new(4.0, 2.5, -1.0)), 2.5);
        assert_eq!(
            floor.project(Vec3::new(4.0, 2.5, -1.0)),
            Vec3::new(4.0, 0.0, -1.0)
        );
        assert_eq!(floor.facing(-Vec3::Y).distance(Vec3::Y), -1.0);
        let tilted = Plane::new(Vec3::Y, Vec3::new(0.0, -1.0, 1.0));
        assert!((floor.angle_degrees(&tilted) - 45.0).abs() < 1e-4);
    }

    #[test]
    fn the_nearest_point_on_a_triangle() {
        let (a, b, c) = (Vec3::ZERO, Vec3::X, Vec3::Y);
        let near = |p| closest_on_triangle(p, a, b, c);
        assert!(near(Vec3::new(0.2, 0.2, 1.0)).abs_diff_eq(Vec3::new(0.2, 0.2, 0.0), 1e-6));
        assert_eq!(near(Vec3::new(-1.0, -1.0, 0.0)), a);
        assert_eq!(near(Vec3::new(0.5, -1.0, 0.0)), Vec3::new(0.5, 0.0, 0.0));
        assert_eq!(near(Vec3::new(1.0, 1.0, 0.0)), Vec3::new(0.5, 0.5, 0.0));
    }
}
