use super::*;
use crate::crop::{Crop, CropShape, CropVolume};
use crate::{LayerChange, assert_edit_undoes};

/// Keeps what's in a box around the middle, `half` to each side in x and y.
fn middle(half: f32) -> Crop {
    let half = Vec3::new(half, half, 9.0);
    Crop::around(CropShape::Box, -half, half)
}

fn crop_layer(crop: &Crop) -> Edit {
    Edit::ChangeLayer {
        layer: 0,
        change: LayerChange::Crop(Some(crop.clone())),
    }
}

fn shown_area(doc: &Document) -> f32 {
    let scene = doc.scene_as_shown(0).expect("a mesh layer");
    let meshes = scene.nodes.iter().filter_map(|n| n.mesh.as_ref());
    let corners = |p: &Primitive, t: &[u32; 3]| t.map(|i| Vec3::from(p.positions[i as usize]));
    meshes
        .flat_map(|m| &m.primitives)
        .flat_map(|p| p.indices.as_chunks::<3>().0.iter().map(|t| corners(p, t)))
        .map(|[a, b, c]| (b - a).cross(c - a).length() * 0.5)
        .sum()
}

#[test]
fn applying_a_crop_leaves_what_it_showed_with_its_flags() {
    // Quads 0.5 wide, cut through their middle.
    let mut doc = doc(vec![grid(4, 0.0), grid(1, 1.0)]);
    let mut history = History::default();
    let [key, _] = [0, 1].map(|i| doc.placed_primitives()[i].key);
    // The quad from (0, 0) to (0.5, 0.5) hidden, the one left of it locked.
    let at = |quad: usize| FaceHits::from([(key, vec![0b11 << (2 * quad)])]);
    edit(
        &mut history,
        &mut doc,
        set(Faces::Hits(at(10)), StateChange::Hide),
    );
    edit(
        &mut history,
        &mut doc,
        set(Faces::Hits(at(9)), StateChange::Lock),
    );
    edit(&mut history, &mut doc, crop_layer(&middle(0.75)));
    let shown = 2.0 * 1.5 * 1.5 - 0.25;
    assert!((shown_area(&doc) - shown).abs() < 1e-5);
    assert_eq!(doc.faces_cut(0, &middle(0.75)), 24 + 2);
    let stats = doc.scene_as_shown(0).unwrap().stats().triangles;

    assert_eq!(
        assert_edit_undoes(&mut doc, Edit::ApplyCrop { layer: 0 }),
        Ok(true)
    );
    assert!(doc.layers()[0].crop.is_none());
    assert!((shown_area(&doc) - shown).abs() < 1e-5, "hidden still");
    assert_eq!(doc.scene_as_shown(0).unwrap().stats().triangles, stats);
    let counts = doc.face_counts();
    assert_eq!((counts.hidden, counts.locked), (2, 2));
}

#[test]
fn a_crops_volumes_that_are_off_stay_once_its_applied() {
    let mut doc = doc(vec![grid(2, 0.0)]);
    let mut history = History::default();
    let mut crop = middle(0.5);
    let off = CropVolume {
        enabled: false,
        ..crop.volumes[0]
    };
    crop.volumes.push(off);
    edit(&mut history, &mut doc, crop_layer(&crop));
    edit(&mut history, &mut doc, Edit::ApplyCrop { layer: 0 });
    assert_eq!(doc.layers()[0].crop, Some(Crop::new(off)));
    assert!((shown_area(&doc) - 1.0).abs() < 1e-5);
    assert_eq!(
        history.edit(&mut doc, Edit::ApplyCrop { layer: 0 }),
        Ok(false)
    );
}

#[test]
fn faces_cut_away_cant_be_selected_nor_clicked() {
    // In front, a face that's cut but for its middle; behind, a grid whose
    // outer quads the crop cuts away.
    let mut doc = doc(vec![grid(4, 0.0), grid(1, 1.0)]);
    let mut history = History::default();
    let all = || Edit::SelectFaces {
        faces: Faces::All,
        mode: SelectionMode::Set,
    };
    edit(&mut history, &mut doc, all());
    assert_eq!(doc.selected_face_count(), 32 + 2);
    edit(&mut history, &mut doc, crop_layer(&middle(0.5)));
    assert_eq!(doc.selected_face_count(), 8 + 2, "deselected");
    assert_eq!(history.edit(&mut doc, all()), Ok(false));

    // Only the back keeps anything left of x = 0.1: seen past the cut front.
    let front = CropVolume {
        cut: true,
        ..CropVolume::around(
            CropShape::Box,
            Vec3::new(-2.0, -2.0, 0.5),
            Vec3::new(0.1, 2.0, 2.0),
        )
    };
    edit(&mut history, &mut doc, crop_layer(&Crop::new(front)));
    let (back_key, front_key) = (
        doc.placed_primitives()[0].key,
        doc.placed_primitives()[1].key,
    );
    let hit = |doc: &Document, x: f32| {
        let mut s = stroke(doc);
        let click = SelectionShape::Rect {
            min: [x, 50.5],
            max: [x, 50.5],
        };
        s.step(doc, &click, DepthLimit::Off, true);
        s.hits().into_keys().collect::<Vec<_>>()
    };
    assert_eq!(hit(&doc, 40.5), [back_key]);
    assert_eq!(hit(&doc, 65.5), [front_key]);
}

/// How long a cut takes, as on each frame of a volume's drag:
/// `cargo test --release -p gw-core -- --ignored --nocapture mesh_crop_timing`.
#[test]
#[ignore = "prints timings"]
fn mesh_crop_timing() {
    for n in [300, 700, 1500] {
        let doc = doc(vec![grid(n, 0.0)]);
        for shape in CropShape::ALL {
            let crop = Crop::around(shape, Vec3::splat(-0.7), Vec3::splat(0.7));
            let start = std::time::Instant::now();
            let parts = doc.cropped_faces(0, &crop);
            let time = start.elapsed();
            let cut = doc.faces_cut(0, &crop);
            println!("{} faces, {shape:?}: {time:?}, {cut} cut", 2 * n * n);
            assert_eq!(parts.len(), 1);
        }
    }
}

#[test]
fn a_crop_fitted_to_a_mesh_cuts_nothing() {
    let mut doc = doc(vec![grid(3, 0.0), grid(3, 1.0)]);
    for shape in CropShape::ALL {
        let (lo, hi) = crate::crop::fit_box(&doc, 0, false).expect("faces");
        let crop = Crop::around(shape, lo, hi);
        assert_eq!(doc.faces_cut(0, &crop), 0, "{shape:?}");
        assert!(doc.cropped_faces(0, &crop).is_empty());
    }
    // Square to the scene in a turned layer, and around all of it there too.
    let turn = glam::Quat::from_rotation_z(0.3) * glam::Quat::from_rotation_x(0.2);
    doc.layer_mut(0).transform.rotation = turn;
    for shape in CropShape::ALL {
        let v = crate::crop::fit_volume(&doc, 0, shape, false).expect("faces");
        assert!((turn * v.volume.rotation).abs_diff_eq(glam::Quat::IDENTITY, 1e-5));
        assert_eq!(doc.faces_cut(0, &Crop::new(v)), 0, "{shape:?}");
    }
    assert!(
        crate::crop::fit_box(&doc, 0, true).is_none(),
        "none selected"
    );
}

#[test]
fn the_parts_drawn_are_what_the_crop_leaves() {
    let mut doc = doc(vec![grid(4, 0.0)]);
    let mut history = History::default();
    let key = doc.placed_primitives()[0].key;
    let first = Faces::Hits(FaceHits::from([(key, vec![0b11 << 20])]));
    edit(&mut history, &mut doc, set(first, StateChange::Hide));
    let parts = doc.cropped_faces(0, &middle(0.75));
    let [part] = &parts[..] else {
        panic!("one primitive, not {parts:?}");
    };
    // The middle four quads whole but the hidden one, those around cut (and
    // at two of the corners, a triangle cut away).
    assert_eq!(part.kept.as_ref().unwrap().indices.len(), 3 * 6);
    assert!(part.moved.is_none());
    let faces: std::collections::HashSet<u32> = part.patch_faces.iter().copied().collect();
    assert_eq!(faces.len(), 22);
    assert_eq!(
        part.patch.as_ref().unwrap().triangle_count(),
        part.patch_faces.len()
    );
}
