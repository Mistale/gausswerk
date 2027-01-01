use std::io::Cursor;

use glam::{Mat4, Quat, Vec3};
use gw_core::camera_path::{CameraPath, KeyMotion, PathKey};
use gw_core::crop::{Crop, CropShape, CropVolume};
use gw_core::environment::HdrImage;
use gw_core::measure::{MeasureKind, Measurement};
use gw_core::mesh::{Material, Mesh, MeshScene, Primitive};
use gw_core::saved_view::{SavedView, ViewPose};
use gw_core::{Touch, Trs};

use super::*;

fn cloud(n: usize) -> SplatCloud {
    let mut c = SplatCloud::with_capacity(n, 9);
    for i in 0..n {
        c.positions.push([i as f32, 0.0, 0.0]);
        c.scales.push([-1.0; 3]);
        c.rotations.push([1.0, 0.0, 0.0, 0.0]);
        c.opacities.push(i as f32 * 0.1);
        c.sh_dc.push([0.1, 0.2, i as f32]);
        c.sh_rest.extend((0..9).map(|k| (i * 10 + k) as f32));
    }
    c
}

fn mesh_scene() -> MeshScene {
    let p = Primitive::new(
        vec![[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
        None,
        vec![0, 1, 2],
        Arc::new(Material::default()),
    );
    let mut scene = MeshScene::single(Mesh::new("tri", vec![p]));
    scene.nodes[0].visible = false;
    scene
}

/// Layers: 0 splats (moved, tinted, added: not captured, not receiving
/// contact shadows, not relit, captured in brighter light, light baked in), 1 mesh (hidden), 2 removed splats,
/// 3 splats (active). Splat 1 is deleted, splat 2 hidden + selected.
fn document() -> Document {
    let mut doc = Document::new(cloud(6), "first");
    doc.layer_mut(0).transform.translation = Vec3::new(1.0, 2.0, 3.0);
    doc.layer_mut(0).transform.rotation = Quat::from_rotation_y(0.5);
    doc.layer_mut(0).adjust.hue_deg = 30.0;
    doc.layer_mut(0).contact_shadows.captured = false;
    doc.layer_mut(0).contact_shadows.receives = false;
    doc.layer_mut(0).relit = false;
    doc.layer_mut(0).captured_light = 1.5;
    doc.layer_mut(0).light_baked = true;
    let mut crop = Crop::around(CropShape::Sphere, Vec3::ZERO, Vec3::ONE);
    crop.volumes.push(CropVolume {
        cut: true,
        enabled: false,
        ..CropVolume::around(CropShape::Box, Vec3::ZERO, Vec3::splat(0.5))
    });
    doc.layer_mut(0).crop = Some(crop);
    let mut mesh = Layer::mesh("mesh", mesh_scene());
    mesh.visible = false;
    mesh.transform.scale = Vec3::splat(2.0);
    mesh.crop = Some(Crop::around(CropShape::Box, Vec3::ZERO, Vec3::ONE));
    doc.add_layer(
        mesh,
        SplatCloud::default(),
        SplatState::default(),
        usize::MAX,
    );
    let mut removed = Layer::new("removed");
    removed.removed = true;
    doc.add_layer(
        removed,
        SplatCloud::default(),
        SplatState::default(),
        usize::MAX,
    );
    doc.add_layer(
        Layer::new("last"),
        SplatCloud::default(),
        SplatState::default(),
        usize::MAX,
    );
    doc.move_to_layer(&[3], 2);
    doc.move_to_layer(&[4, 5], 3);
    doc.set_flags(&[1], SplatState::DELETED, true);
    doc.set_flags(&[2], SplatState::HIDDEN | SplatState::SELECTED, true);
    doc.set_active_layer(3);
    doc.set_units_per_meter(Some(0.25));
    doc.set_up_axis(gw_core::UpAxis::PosZ);
    doc.layer_mut(0)
        .plugin_data
        .insert("example/note".into(), "the porch".into());
    doc.plugin_data_mut()
        .insert("example/n".into(), "{\"a\":1}".into());
    *doc.measurements_mut() = vec![
        Measurement {
            name: "Doorway".into(),
            visible: false,
            kind: MeasureKind::Distance {
                points: vec![Vec3::ZERO, Vec3::new(0.0, 2.1, 0.0)],
            },
        },
        Measurement {
            name: "Counter height".into(),
            visible: true,
            kind: MeasureKind::FromPlane {
                point: Vec3::new(1.0, 0.0, 1.0),
                normal: Vec3::Y,
                targets: vec![Vec3::new(1.5, 0.9, 1.0)],
            },
        },
    ];
    *doc.views_mut() = vec![
        SavedView {
            name: "Porch".into(),
            visible: true,
            pose: ViewPose {
                eye: Vec3::new(4.0, 1.6, 3.0),
                target: Vec3::new(0.0, 1.0, 0.0),
                fov_y: 0.8,
                orthographic: false,
            },
        },
        SavedView {
            name: "Plan".into(),
            visible: false,
            pose: ViewPose {
                eye: Vec3::new(0.0, 10.0, 0.0),
                target: Vec3::ZERO,
                fov_y: 0.5,
                orthographic: true,
            },
        },
    ];
    let porch = doc.views()[0].pose;
    *doc.paths_mut() = vec![CameraPath {
        name: "Fly-through".into(),
        visible: true,
        duration: 4.0,
        keys: vec![
            PathKey::new(0.0, porch),
            PathKey {
                motion: KeyMotion::Linear,
                ..PathKey::new(2.5, doc.views()[1].pose)
            },
        ],
    }];
    doc
}

fn round_trip(doc: &Arc<Document>) -> Project {
    let settings = serde_json::json!({ "camera": { "fov": 50 } });
    let mut bytes = Cursor::new(Vec::new());
    let save = ProjectSave {
        document: doc.clone(),
        settings,
    };
    save.write(&mut bytes).unwrap();
    let bytes = bytes.into_inner();
    assert!(is_project(Cursor::new(&bytes)));
    read_project(Cursor::new(&bytes)).unwrap()
}

#[test]
fn captures_are_read_again_from_their_folder() {
    let dir = std::env::temp_dir().join(format!("gw_project_capture_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    crate::capture::tests::write_dataset(&dir);
    let progress = gw_core::progress::Progress::default();
    let capture = crate::capture::read_capture(&dir, progress.span(0.0, 1.0))
        .unwrap()
        .0;
    let mut doc = document();
    doc.layer_mut(3).capture = Some(gw_core::capture::CaptureRef::new(capture));
    let doc = Arc::new(doc);

    // Removed layers aren't saved, so the layer comes back as index 2.
    let last = |p: &Project| {
        p.document
            .layers()
            .iter()
            .find(|l| l.name == "last")
            .unwrap()
            .clone()
    };
    let read = round_trip(&doc);
    let layer = last(&read);
    let capture = layer.capture.as_ref().expect("capture re-read");
    assert_eq!(capture.root, dir.to_string_lossy());
    assert_eq!(capture.views.len(), 12);
    // Checked against the layer's splats, which aren't where its points are.
    assert!(capture.alignment.is_some_and(|a| !a.is_good()));
    assert!(read.document.layers()[0].capture.is_none());
    assert_eq!(capture.frame, gw_core::capture::Similarity::IDENTITY);

    // A capture moved into another frame comes back moved.
    let frame = gw_core::capture::Similarity {
        scale: 2.0,
        rotation: glam::DQuat::from_rotation_x(std::f64::consts::FRAC_PI_2),
        translation: glam::DVec3::new(1.0, 2.0, 3.0),
    };
    let mut moved = document();
    let original = layer.capture.clone().unwrap();
    moved.layer_mut(3).capture = Some(gw_core::capture::CaptureRef::new(original.moved(&frame)));
    let moved = Arc::new(moved);
    let read = round_trip(&moved);
    let capture = last(&read).capture.unwrap();
    assert!(capture.frame.abs_diff_eq(&frame, 1e-12, 1e-12, 1e-12));
    let want = original.moved(&frame);
    // (JSON may round the frame's last bit.)
    let (got, wanted) = (capture.views[3].pose, want.views[3].pose);
    assert!(got.rotation.abs_diff_eq(wanted.rotation, 1e-12));
    assert!((got.translation - wanted.translation).length() < 1e-9);
    for (a, b) in capture.points.positions.iter().zip(&want.points.positions) {
        assert!((*a - *b).length() < 1e-5);
    }

    // A capture that's gone leaves the layer without one, but not the
    // project: saved again, it's found once its folder is back.
    std::fs::remove_dir_all(&dir).unwrap();
    let read = round_trip(&moved);
    assert!(last(&read).capture.is_none());
    let lost = last(&read).lost_capture.expect("kept");
    assert_eq!(lost.root, dir.to_string_lossy());
    assert!(lost.frame.abs_diff_eq(&frame, 1e-12, 1e-12, 1e-12));
    let [said] = &read.left_out[..] else {
        panic!("{:?}", read.left_out);
    };
    assert!(said.contains(&lost.root), "{said}");
    let again = Arc::new(read.document);
    crate::capture::tests::write_dataset(&dir);
    let read = round_trip(&again);
    std::fs::remove_dir_all(&dir).unwrap();
    let capture = last(&read).capture.expect("found again");
    assert!(capture.frame.abs_diff_eq(&frame, 1e-12, 1e-12, 1e-12));
    assert!(last(&read).lost_capture.is_none() && read.left_out.is_empty());
}

#[test]
fn a_capture_on_another_computer_waits_for_the_user() {
    let dir = std::env::temp_dir().join(format!("gw_project_network_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    crate::capture::tests::write_dataset(&dir);
    let root = crate::named::tests::as_network_path(&dir);
    assert!(std::path::Path::new(&root).is_dir(), "{root} opens");
    let mut doc = document();
    doc.layer_mut(0).lost_capture = Some(LostCapture {
        root: root.clone(),
        frame: gw_core::capture::Similarity::IDENTITY,
    });
    let read = round_trip(&Arc::new(doc));
    std::fs::remove_dir_all(&dir).unwrap();
    let layer = &read.document.layers()[0];
    assert!(layer.capture.is_none());
    assert_eq!(layer.lost_capture.as_ref().expect("kept").root, root);
    let [said] = &read.left_out[..] else {
        panic!("{:?}", read.left_out);
    };
    assert!(said.contains("another computer"), "{said}");
}

#[test]
fn a_crop_from_before_crops_had_several_volumes_reads() {
    let json = r#"{"shape": "sphere", "invert": true,
            "volume": {"translation": [1, 2, 3], "rotation": [0, 0, 0, 1], "scale": [2, 2, 2]}}"#;
    let entry: CropEntry = serde_json::from_str(json).unwrap();
    let crop = entry.to_crop().unwrap();
    assert!(crop.is_on());
    assert_eq!(crop.volumes.len(), 1);
    let v = crop.volumes[0];
    assert!(v.cut && v.shape == CropShape::Sphere);
    assert_eq!(v.volume.translation, Vec3::new(1.0, 2.0, 3.0));
    // And a crop of one volume is written as before.
    let written = serde_json::to_value(CropEntry::new(&crop).unwrap()).unwrap();
    assert!(written.get("more").is_none() && written["invert"] == true);
    // A crop turned off as a whole has every volume off.
    let json = r#"{"shape": "box", "enabled": false,
            "volume": {"translation": [0, 0, 0], "rotation": [0, 0, 0, 1], "scale": [1, 1, 1]},
            "more": [{"shape": "sphere",
                "volume": {"translation": [0, 0, 0], "rotation": [0, 0, 0, 1], "scale": [1, 1, 1]}}]}"#;
    let entry: CropEntry = serde_json::from_str(json).unwrap();
    let crop = entry.to_crop().unwrap();
    assert_eq!(crop.volumes.len(), 2);
    assert!(!crop.is_on());
}

#[test]
fn document_round_trips_without_deleted_splats_and_removed_layers() {
    let mut doc = document();
    doc.set_environment(Some(Arc::new(HdrImage::new(
        "sky.exr",
        2,
        1,
        vec![[1.0, 0.5, 0.25], [2.0; 3]],
    ))));
    let doc = Arc::new(doc);
    let project = round_trip(&doc);
    let back = &project.document;

    assert_eq!(back.layers().len(), 3);
    assert_eq!(back.layers()[0], doc.layers()[0]);
    assert_eq!(back.layers()[2], doc.layers()[3]);
    assert_eq!(back.active_layer(), 2);
    assert_eq!(back.units_per_meter(), Some(0.25));
    assert_eq!(back.up_axis(), gw_core::UpAxis::PosZ);
    assert_eq!(back.plugin_data(), doc.plugin_data());
    assert_eq!(back.measurements(), doc.measurements());
    let mesh = &back.layers()[1];
    assert_eq!((mesh.name.as_str(), mesh.visible), ("mesh", false));
    assert_eq!(mesh.transform, doc.layers()[1].transform);
    assert!(mesh.crop.is_some() && mesh.crop == doc.layers()[1].crop);
    let scene = mesh.mesh_scene().unwrap();
    assert!(!scene.nodes[0].visible);
    assert_eq!(scene.stats().triangles, 1);

    // Splats 0, 2, 4, 5 are kept: 1 is deleted, 3 is in the removed layer.
    let kept = [0, 2, 4, 5];
    assert_eq!(back.splats().len(), 4);
    assert_eq!(back.splats().sh_rest_count(), 9);
    assert_eq!(back.layer_of(), [0, 0, 2, 2]);
    for (j, &i) in kept.iter().enumerate() {
        assert_eq!(back.splats().positions[j], doc.splats().positions[i]);
        assert_eq!(back.splats().sh_dc[j], doc.splats().sh_dc[i]);
        assert_eq!(back.splats().sh_rest.row(j), doc.splats().sh_rest.row(i));
        assert_eq!(back.states()[j], doc.states()[i]);
    }

    let env = back.environment().unwrap();
    assert_eq!(
        (env.name.as_str(), env.width, env.height),
        ("sky.exr", 2, 1)
    );
    // Radiance HDR keeps about 1 % precision.
    assert!((env.pixels[0][1] - 0.5).abs() < 0.01 && (env.pixels[1][0] - 2.0).abs() < 0.02);
    assert_eq!(project.settings["camera"]["fov"], 50);
}

#[test]
fn saved_views_and_camera_paths_round_trip() {
    let doc = Arc::new(document());
    let back = round_trip(&doc).document;
    assert_eq!(back.views().len(), 2);
    for (a, b) in back.views().iter().zip(doc.views()) {
        assert_eq!(
            (&a.name, a.visible, a.pose.orthographic),
            (&b.name, b.visible, b.pose.orthographic)
        );
        assert!(a.pose.eye == b.pose.eye && a.pose.target == b.pose.target);
        // Kept in degrees in the file.
        assert!((a.pose.fov_y - b.pose.fov_y).abs() < 1e-6);
    }
    assert_eq!(back.paths().len(), 1);
    let (a, b) = (&back.paths()[0], &doc.paths()[0]);
    assert_eq!((&a.name, a.keys.len(), a.duration), (&b.name, 2, 4.0));
    for (a, b) in a.keys.iter().zip(&b.keys) {
        assert_eq!((a.time, a.motion), (b.time, b.motion));
        assert_eq!(
            (a.pose.eye, a.pose.orthographic),
            (b.pose.eye, b.pose.orthographic)
        );
        assert!((a.pose.fov_y - b.pose.fov_y).abs() < 1e-6);
    }
}

#[test]
fn layers_are_saved_in_the_order_shown() {
    // Shown bottom to top: last, first, mesh (and the removed one).
    let mut doc = document();
    doc.set_layer_order(vec![3, 0, 2, 1]);
    let doc = Arc::new(doc);
    let back = round_trip(&doc).document;
    let names: Vec<&str> = back.layers().iter().map(|l| l.name.as_str()).collect();
    assert_eq!(names, ["last", "first", "mesh"]);
    assert_eq!(back.layer_order(), [0, 1, 2]);
    // Splats follow their layers, and the active one stays active.
    assert_eq!(back.layer_of(), [0, 0, 1, 1]);
    assert_eq!(back.layers()[back.active_layer()].name, "last");
}

fn written(doc: &Arc<Document>) -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    let save = ProjectSave {
        document: doc.clone(),
        settings: Value::Null,
    };
    save.write(&mut bytes).unwrap();
    bytes.into_inner()
}

/// The SH rest coefficients per splat of a project's splat file.
fn file_sh_rest_count(bytes: &[u8], file: &str) -> usize {
    let mut zip = Zip {
        archive: ZipArchive::new(Cursor::new(bytes)).unwrap(),
        file_size: bytes.len() as u64,
    };
    let ply = zip.entry(file).unwrap();
    SplatPly::parse(&ply).unwrap().sh_rest_count()
}

#[test]
fn layers_keep_only_the_sh_bands_they_use() {
    // Layer 0 is SH 1, but its splat with SH 3 is deleted; layer 1 is
    // SH 0, layer 2 SH 3. They share an SH-3 layout.
    let mut c = cloud(5);
    c.set_sh_rest_count(45);
    c.sh_rest.row_mut(1)[44] = 7.0;
    for i in [2, 3] {
        c.sh_rest.row_mut(i).fill(0.0);
    }
    c.sh_rest.row_mut(4)[14] = 5.0;
    let mut doc = Document::new(c, "sh1");
    doc.add_layer(
        Layer::new("sh0"),
        SplatCloud::default(),
        SplatState::default(),
        usize::MAX,
    );
    doc.add_layer(
        Layer::new("sh3"),
        SplatCloud::default(),
        SplatState::default(),
        usize::MAX,
    );
    doc.move_to_layer(&[2, 3], 1);
    doc.move_to_layer(&[4], 2);
    doc.set_flags(&[1], SplatState::DELETED, true);
    let doc = Arc::new(doc);
    let bytes = written(&doc);
    assert_eq!(file_sh_rest_count(&bytes, "splats/0.ply"), 9);
    assert_eq!(file_sh_rest_count(&bytes, "splats/1.ply"), 0);
    assert_eq!(file_sh_rest_count(&bytes, "splats/2.ply"), 45);

    // Read back into the widest layout, padded with zeros.
    let back = read_project(Cursor::new(&bytes)).unwrap().document;
    assert_eq!(back.splats().sh_rest_count(), 45);
    assert_eq!(back.layer_of(), [0, 1, 1, 2]);
    for (j, i) in [0, 2, 3, 4].into_iter().enumerate() {
        assert_eq!(back.splats().positions[j], doc.splats().positions[i]);
        assert_eq!(
            back.splats().sh_rest.row(j),
            doc.splats().sh_rest.row(i),
            "splat {i}"
        );
    }

    // Without the SH-3 layer, the layout shrinks to SH 1.
    let mut doc = Arc::into_inner(doc).unwrap();
    doc.layer_mut(2).removed = true;
    let back = read_project(Cursor::new(written(&Arc::new(doc))))
        .unwrap()
        .document;
    assert_eq!(back.splats().sh_rest_count(), 9);
    let first: Vec<f32> = (0..9).map(|k| k as f32).collect();
    assert_eq!(back.splats().sh_rest.row(0), first);
}

#[test]
fn version_1_projects_with_one_splat_file_still_read() {
    // Splats 0 and 2 in layer 1, 1 in layer 0 (hidden).
    let c = cloud(3);
    let layer = |i: usize| [1.0, 0.0, 1.0][i];
    let state = |i: usize| [0.0, f32::from(SplatState::HIDDEN.bits()), 0.0][i];
    let mut bytes = Cursor::new(Vec::new());
    let mut zip = ZipWriter::new(&mut bytes);
    zip.start_file(MANIFEST, SimpleFileOptions::default())
        .unwrap();
    zip.write_all(
        br#"{"format": "gausswerk-project", "version": 1, "splats": "splats.ply",
                "layers": [{"name": "a", "kind": "splats"}, {"name": "b", "kind": "splats"}],
                "active_layer": 1}"#,
    )
    .unwrap();
    zip.start_file("splats.ply", SimpleFileOptions::default())
        .unwrap();
    write_splat_ply_rows(
        &c,
        0..3,
        9,
        &[(STATE_PROPERTY, &state), (LAYER_PROPERTY, &layer)],
        &mut zip,
    )
    .unwrap();
    zip.finish().unwrap();

    let back = read_project(bytes).unwrap().document;
    assert_eq!(back.layers().len(), 2);
    assert_eq!(back.active_layer(), 1);
    assert_eq!(back.layer_of(), [1, 0, 1]);
    assert_eq!(
        back.states().iter().map(|s| s.bits()).collect::<Vec<_>>(),
        [0, SplatState::HIDDEN.bits(), 0]
    );
    assert_eq!(back.splats().sh_rest, c.sh_rest);
}

#[test]
fn mesh_only_project() {
    let mut layer = Layer::mesh("only", mesh_scene());
    layer.transform = Trs::from_matrix(Mat4::from_translation(Vec3::X));
    let doc = Arc::new(Document::with_layer(layer));
    let project = round_trip(&doc);
    assert!(project.document.splats().is_empty());
    assert_eq!(project.document.layers().len(), 1);
    assert!(project.document.layers()[0].is_mesh());
    assert!(project.document.environment().is_none());
    let bytes = written(&doc);
    let zip = ZipArchive::new(Cursor::new(&bytes[..])).unwrap();
    assert!(zip.index_for_name("meshes/0.faces").is_none(), "no flags");
}

/// `n` separate triangles at height `z`.
fn strip(n: usize, z: f32) -> Primitive {
    let positions = (0..n)
        .flat_map(|i| {
            let x = i as f32;
            [[x, 0.0, z], [x + 1.0, 0.0, z], [x, 1.0, z]]
        })
        .collect();
    let indices = (0..3 * n as u32).collect();
    Primitive::new(positions, None, indices, Arc::new(Material::default()))
}

/// The triangles of `words` (one bit each).
fn triangles(words: &[u32]) -> Vec<usize> {
    (0..words.len() * 32)
        .filter(|t| words[t / 32] >> (t % 32) & 1 != 0)
        .collect()
}

/// A scene whose nodes aren't in the order the GLB reads them back in
/// (depth first: `a`, `c`, `b`), with a primitive left out of it for
/// having no triangles: its faces' flags come back on the same faces.
#[test]
fn face_flags_round_trip() {
    use gw_core::faces::{FaceFlag, PlacedPrimitive};
    use gw_core::mesh::MeshNode;
    let mut scene = MeshScene::default();
    let node = |name, parent, primitives| {
        let mut node = MeshNode::new(name, parent, Mat4::IDENTITY);
        node.mesh = Some(Arc::new(Mesh::new(name, primitives)));
        node
    };
    scene.nodes.push(node("a", None, vec![strip(40, 0.0)]));
    scene
        .nodes
        .push(node("b", None, vec![strip(0, 1.0), strip(3, 1.0)]));
    scene.nodes.push(node("c", Some(0), vec![strip(5, 2.0)]));
    let id = |node: usize, p: usize| scene.nodes[node].mesh.as_ref().unwrap().primitives[p].id;
    let key = |node, p| PlacedPrimitive {
        layer: 0,
        node,
        primitive: id(node, p),
    };
    // By node name, primitive and flag: the triangles flagged.
    let flagged = [
        ("a", 0, FaceFlag::Selected, vec![1, 33]),
        ("b", 1, FaceFlag::Locked, vec![2]),
        ("c", 0, FaceFlag::Hidden, vec![0, 4]),
    ];
    let mut doc = Document::with_layer(Layer::mesh("mesh", scene.clone()));
    for (name, p, flag, tris) in &flagged {
        let node = scene.nodes.iter().position(|n| n.name == *name).unwrap();
        let mut words = vec![0u32; 2];
        tris.iter().for_each(|&t| words[t / 32] |= 1 << (t % 32));
        doc.faces_mut().set(*flag, key(node, *p), words);
    }
    let doc = Arc::new(doc);

    let back = round_trip(&doc).document;
    let scene = back.layers()[0].mesh_scene().unwrap();
    let names: Vec<&str> = scene.nodes.iter().map(|n| n.name.as_str()).collect();
    assert_eq!(names, ["a", "c", "b"], "read back depth first");
    let mut found = 0;
    for (node, n) in scene.nodes.iter().enumerate() {
        for (p, primitive) in n.mesh.as_ref().unwrap().primitives.iter().enumerate() {
            for flag in [FaceFlag::Selected, FaceFlag::Hidden, FaceFlag::Locked] {
                let key = PlacedPrimitive {
                    layer: 0,
                    node,
                    primitive: primitive.id,
                };
                let Some(bits) = back.faces().get(flag).get(&key) else {
                    continue;
                };
                // "b" lost its empty primitive: its second is now its first.
                let saved_p = if n.name == "b" { p + 1 } else { p };
                let expected = flagged
                    .iter()
                    .find(|(name, sp, f, _)| *name == n.name && *sp == saved_p && *f == flag);
                assert_eq!(
                    Some(triangles(&bits.words)),
                    expected.map(|e| e.3.clone()),
                    "{} {p} {flag:?}",
                    n.name
                );
                found += 1;
            }
        }
    }
    assert_eq!(found, flagged.len());
}

#[test]
fn broken_face_flags_are_refused() {
    use gw_core::faces::{FaceFlag, FaceStates, PlacedPrimitive};
    let scene = MeshScene::single(Mesh::new("m", vec![strip(4, 0.0)]));
    let mut states = FaceStates::default();
    let key = PlacedPrimitive {
        layer: 0,
        node: 0,
        primitive: scene.nodes[0].mesh.as_ref().unwrap().primitives[0].id,
    };
    states.set(FaceFlag::Hidden, key, vec![0b10]);
    let bytes = faces::write(&states, 0, &scene).unwrap();
    let read = |bytes: &[u8], scene: &MeshScene| {
        faces::read(bytes, "f", 0, scene, &mut FaceStates::default())
    };
    assert!(read(&bytes, &scene).is_ok());
    assert!(matches!(
        read(&bytes[..bytes.len() - 4], &scene),
        Err(IoError::Truncated)
    ));
    let other = MeshScene::single(Mesh::new("m", vec![strip(5, 0.0)]));
    assert!(matches!(read(&bytes, &other), Err(IoError::Invalid(_))));
}

/// Times saving and reopening a real scene as a project. A `.gwproj`
/// (any version) is opened and saved again as it is; another splat file
/// becomes one layer with every tenth splat deleted, so saving compacts:
/// `GAUSSWERK_TEST_SPLATS=scene.ply cargo test --release -p gw-io -- --ignored real_project --nocapture`
#[test]
#[ignore]
fn real_project_round_trip() {
    let Ok(path) = std::env::var("GAUSSWERK_TEST_SPLATS") else {
        return;
    };
    let data = std::fs::read(&path).unwrap();
    let (doc, settings) = if is_project(Cursor::new(&data)) {
        let t = std::time::Instant::now();
        let project = read_project(Cursor::new(&data)).unwrap();
        eprintln!(
            "opened {path} ({:.2} GB) in {:.2?}",
            data.len() as f64 / 1e9,
            t.elapsed()
        );
        (project.document, project.settings)
    } else {
        let cloud = crate::read_any(&path, &data).unwrap().cloud;
        let mut doc = Document::new(cloud, "scene");
        for s in doc.edit_states(Touch::All).iter_mut().step_by(10) {
            s.set(SplatState::DELETED, true);
        }
        (doc, Value::Null)
    };
    drop(data);
    let mut doc = doc;
    // `GAUSSWERK_TEST_SH3_LAYER=n`: layer n gets SH 3 and pads the rest.
    if let Some(layer) = std::env::var("GAUSSWERK_TEST_SH3_LAYER")
        .ok()
        .and_then(|l| l.parse::<u16>().ok())
    {
        doc.set_sh_rest_count(45);
        let rows: Vec<u32> = (0..doc.len() as u32)
            .filter(|&i| doc.layer_of()[i as usize] == layer)
            .collect();
        let mut splats = doc.edit_splats(&rows).splats;
        for &i in &rows {
            splats.sh_rest.row_mut(i as usize).fill(0.01);
        }
    }
    let live = doc.live_count();
    let t = std::time::Instant::now();
    let bands = sh_bands::layer_bands(&doc);
    eprintln!(
        "{live} splats, SH rest {}, layer bands {bands:?} in {:.2?}",
        doc.splats().sh_rest_count(),
        t.elapsed()
    );

    let file = std::env::temp_dir().join("gausswerk_real_project.gwproj");
    let t = std::time::Instant::now();
    let save = ProjectSave {
        document: Arc::new(doc),
        settings,
    };
    let out = std::io::BufWriter::new(std::fs::File::create(&file).unwrap());
    save.write(out).unwrap();
    let saved = t.elapsed();
    drop(save);
    let size = std::fs::metadata(&file).unwrap().len();
    let t = std::time::Instant::now();
    let written = std::fs::File::open(&file).unwrap();
    let project = read_project(BufReader::new(written)).unwrap();
    let opened = t.elapsed();
    std::fs::remove_file(&file).ok();
    eprintln!(
        "{} splats: saved {saved:.2?} ({:.2} GB), opened {opened:.2?}",
        project.document.splats().len(),
        size as f64 / 1e9
    );
    assert_eq!(project.document.splats().len(), live);
}

#[test]
fn newer_versions_are_refused() {
    let mut bytes = Cursor::new(Vec::new());
    let mut zip = ZipWriter::new(&mut bytes);
    zip.start_file(MANIFEST, SimpleFileOptions::default())
        .unwrap();
    zip.write_all(br#"{"format": "gausswerk-project", "version": 99, "layers": []}"#)
        .unwrap();
    zip.finish().unwrap();
    let err = read_project(bytes).err().unwrap();
    assert!(err.to_string().contains("newer"), "{err}");
}

/// A file that fails if more than a part of it is read at once.
struct InPieces(Cursor<Vec<u8>>);

impl Read for InPieces {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let most = self.0.get_ref().len() / 2;
        assert!(buf.len() < most, "{} bytes at once", buf.len());
        self.0.read(buf)
    }
}

impl Seek for InPieces {
    fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
        self.0.seek(to)
    }
}

#[test]
fn splats_are_read_without_holding_the_project() {
    let n = 200_000;
    let mut cloud = SplatCloud::with_capacity(n, 0);
    for i in 0..n {
        cloud.positions.push([i as f32; 3]);
        cloud.scales.push([0.0; 3]);
        cloud.rotations.push([1.0, 0.0, 0.0, 0.0]);
        cloud.opacities.push(0.0);
        cloud.sh_dc.push([0.0; 3]);
    }
    let bytes = written(&Arc::new(Document::new(cloud, "Splats")));
    let file = BufReader::new(InPieces(Cursor::new(bytes)));
    let back = read_project(file).unwrap().document;
    assert_eq!(back.splats().positions[n - 1], [(n - 1) as f32; 3]);
}
