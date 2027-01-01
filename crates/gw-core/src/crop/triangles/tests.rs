use std::sync::Arc;

use glam::{Quat, Vec2, Vec3Swizzles};

use super::*;
use crate::mesh::Material;

/// A floor of `n` × `n` quads on y = 0, from -1 to 1, facing up, with
/// texture coordinates from 0 to 1.
fn floor(n: usize) -> Primitive {
    let (mut positions, mut uvs) = (Vec::new(), Vec::new());
    for (j, i) in (0..=n).flat_map(|j| (0..=n).map(move |i| (j, i))) {
        let uv = Vec2::new(i as f32, j as f32) / n as f32;
        positions.push([uv.x * 2.0 - 1.0, 0.0, 1.0 - uv.y * 2.0]);
        uvs.push(uv.to_array());
    }
    let at = |i: usize, j: usize| (j * (n + 1) + i) as u32;
    let quads = (0..n).flat_map(|j| (0..n).map(move |i| (i, j)));
    let indices = quads.flat_map(|(i, j)| {
        let (a, b, c, d) = (at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1));
        [a, b, c, a, c, d]
    });
    let mut p = Primitive::new(positions, None, indices.collect(), Arc::default());
    p.uvs[0] = Some(uvs);
    p
}

fn volume(shape: CropShape, at: Vec3, half: Vec3, cut: bool) -> CropVolume {
    CropVolume {
        cut,
        ..CropVolume::around(shape, at - half, at + half)
    }
}

/// A sphere of radius `r`.
fn ball(at: Vec3, r: f32, cut: bool) -> CropVolume {
    let mut v = volume(CropShape::Sphere, at, Vec3::ONE, cut);
    v.volume.scale = Vec3::splat(r);
    v
}

fn left_of(p: &Primitive, volumes: &[CropVolume]) -> Option<(Primitive, Vec<u32>)> {
    let crop = Crop {
        volumes: volumes.to_vec(),
    };
    match CutTriangles::new(p, Mat4::IDENTITY, &crop) {
        Some(cut) => cut.primitive_of(|_| true),
        None => Some((p.clone(), (0..p.triangle_count() as u32).collect())),
    }
}

fn corners(p: &Primitive) -> impl Iterator<Item = [Vec3; 3]> + '_ {
    let triangles = p.indices.as_chunks::<3>().0.iter();
    triangles.map(|t| t.map(|i| Vec3::from(p.positions[i as usize])))
}

fn area(p: &Primitive) -> f32 {
    corners(p)
        .map(|[a, b, c]| (b - a).cross(c - a).length() * 0.5)
        .sum()
}

/// What holds of any cut: the triangles are on the side of the crop that's
/// kept and face as they did, the texture stays where it was, and where two
/// triangles met, what's left of them still does, corner to corner.
fn check(before: &Primitive, after: &Primitive, volumes: &[CropVolume]) {
    let crop = Crop {
        volumes: volumes.to_vec(),
    };
    let uvs = after.uvs[0].as_ref().unwrap();
    for (v, uv) in after.positions.iter().zip(uvs) {
        let expected = [(v[0] + 1.0) / 2.0, (1.0 - v[2]) / 2.0];
        assert!(Vec2::from(*uv).abs_diff_eq(expected.into(), 1e-5));
    }
    let mut edges: HashMap<[u32; 2], usize> = HashMap::new();
    for (t, [a, b, c]) in after.indices.as_chunks::<3>().0.iter().zip(corners(after)) {
        assert!((b - a).cross(c - a).y >= 0.0, "turned over");
        if (b - a).cross(c - a).length() > 1e-4 {
            assert!(crop.keeps((a + b + c) / 3.0), "{a} {b} {c}");
        }
        for k in 0..3 {
            let mut edge = [t[k], t[(k + 1) % 3]];
            edge.sort_unstable();
            *edges.entry(edge).or_default() += 1;
        }
    }
    // An edge of one triangle only is on the outline: of the floor, or of
    // the cut. Elsewhere, it's a crack.
    for ([a, b], n) in edges {
        assert!(n <= 2);
        let middle = Vec3::from(after.positions[a as usize])
            .midpoint(Vec3::from(after.positions[b as usize]));
        let on_edge = middle.xz().abs().max_element() > 1.0 - 1e-4;
        let on_cut = crop.volumes_on().any(|v| {
            let u = v.to_unit(middle);
            let from_surface = match v.shape {
                CropShape::Box => 1.0 - u.abs().max_element(),
                CropShape::Sphere => 1.0 - u.length(),
            };
            from_surface.abs() < 1e-3
        });
        assert!(
            n == 2 || on_edge || on_cut,
            "a crack at {middle} of {before:?}"
        );
    }
    assert!(after.triangle_count() >= before.triangle_count() / 1000);
}

#[test]
fn a_box_cuts_at_its_faces() {
    for n in [1, 7] {
        let p = floor(n);
        // Turned in the floor's plane, so that it crosses edges at angles.
        let mut keep = volume(CropShape::Box, Vec3::ZERO, Vec3::new(0.6, 1.0, 0.3), false);
        keep.volume.rotation = Quat::from_rotation_y(0.4);
        let (kept, _) = left_of(&p, &[keep]).unwrap();
        check(&p, &kept, &[keep]);
        assert!((area(&kept) - 1.2 * 0.6).abs() < 1e-5, "{}", area(&kept));

        let hole = CropVolume { cut: true, ..keep };
        let (rest, _) = left_of(&p, &[hole]).unwrap();
        check(&p, &rest, &[hole]);
        assert!((area(&rest) - (4.0 - 1.2 * 0.6)).abs() < 1e-5);
    }
}

#[test]
fn a_sphere_cuts_along_its_surface() {
    let disc = std::f32::consts::PI * 0.25;
    for n in [1, 2, 7, 40] {
        let p = floor(n);
        // In the floor's middle, and off it, over its edge.
        for (at, r) in [(Vec3::new(0.05, 0.0, 0.1), 0.5), (Vec3::X, 0.5)] {
            let keep = ball(at, r, false);
            let (kept, _) = left_of(&p, &[keep]).unwrap();
            check(&p, &kept, &[keep]);
            let expected = if at == Vec3::X { disc / 2.0 } else { disc };
            assert!(
                (area(&kept) - expected).abs() < 2e-3,
                "{n}: {}",
                area(&kept)
            );
            let hole = ball(at, r, true);
            let (rest, _) = left_of(&p, &[hole]).unwrap();
            check(&p, &rest, &[hole]);
            assert!((area(&rest) - (4.0 - expected)).abs() < 2e-3);
        }
    }
}

#[test]
fn volumes_add_up_as_they_do_for_splats() {
    let flat = |x: f32| Vec3::new(x, 0.0, 0.0);
    let half = Vec3::new(0.4, 1.0, 0.4);
    for n in [1, 5] {
        let p = floor(n);
        // Two that overlap, and a ball out of both.
        let volumes = [
            volume(CropShape::Box, flat(-0.3), half, false),
            volume(CropShape::Box, flat(0.3), half, false),
            ball(Vec3::ZERO, 0.2, true),
        ];
        let (kept, _) = left_of(&p, &volumes).unwrap();
        let expected = 1.4 * 0.8 - std::f32::consts::PI * 0.04;
        assert!((area(&kept) - expected).abs() < 1e-3, "{}", area(&kept));
        for [a, b, c] in corners(&kept) {
            // (Pieces that are only rounding may go either way.)
            assert!((b - a).cross(c - a).y > -1e-6);
        }
    }
}

#[test]
fn what_isnt_cut_stays_as_it_is() {
    let p = floor(4);
    let around = volume(CropShape::Box, Vec3::ZERO, Vec3::splat(1.5), false);
    let crop = Crop::new(around);
    assert!(CutTriangles::new(&p, Mat4::IDENTITY, &crop).is_none());
    // Nothing is left beside it, and all of it with the volume off.
    let beside = volume(CropShape::Sphere, Vec3::Y * 9.0, Vec3::ONE, false);
    assert!(left_of(&p, &[beside]).is_none());
    let off = CropVolume {
        enabled: false,
        ..beside
    };
    assert!(CutTriangles::new(&p, Mat4::IDENTITY, &Crop::new(off)).is_none());

    // Whole triangles keep their vertices, shared with the cut ones: a half
    // of the floor has no more than it takes.
    let right = volume(CropShape::Box, Vec3::X, Vec3::new(0.9, 1.0, 2.0), false);
    let (kept, faces) = left_of(&p, &[right]).unwrap();
    check(&p, &kept, &[right]);
    assert!(kept.positions.len() <= 5 * 2 + 5 + 4, "{kept:?}");
    assert_eq!(faces.len(), kept.triangle_count());
    assert!(faces.is_sorted());
}

#[test]
fn a_nodes_place_counts() {
    // A floor a tenth as big, a node puts at x = 5 at full size.
    let mut p = floor(3);
    for v in &mut p.positions {
        *v = (Vec3::from(*v) * 0.1).to_array();
    }
    let to_layer = Mat4::from_translation(Vec3::X * 5.0) * Mat4::from_scale(Vec3::splat(10.0));
    let keep = volume(CropShape::Box, Vec3::X * 4.0, Vec3::ONE, false);
    let cut = CutTriangles::new(&p, to_layer, &Crop::new(keep)).unwrap();
    let (kept, _) = cut.primitive_of(|_| true).unwrap();
    assert!((area(&kept) - 0.02).abs() < 1e-6, "{}", area(&kept));
    assert!(kept.max.x.abs() < 1e-6, "{}", kept.max);
}

#[test]
fn triangles_without_area_do_no_harm() {
    let line = vec![[0.0; 3], [0.5, 0.0, 0.0], [2.0, 0.0, 0.0]];
    let p = Primitive::new(
        line,
        None,
        vec![0, 1, 2, 0, 0, 2],
        Arc::new(Material::default()),
    );
    for shape in CropShape::ALL {
        for cut in [false, true] {
            let v = volume(shape, Vec3::ZERO, Vec3::splat(0.7), cut);
            if let Some(cut) = CutTriangles::new(&p, Mat4::IDENTITY, &Crop::new(v)) {
                let _ = cut.primitive_of(|_| true);
            }
        }
    }
}
