//! Mesh layers: rendering, faces (hiding, locking, painting, moving, the GPU face image),
//! baking into splats, splats to meshes.

use gw_plugin_api::ActiveObject;

use super::*;

/// Renders a real mesh file, lit by the default sky and a sun, into
/// `GAUSSWERK_TEST_SHOTS`: `GAUSSWERK_TEST_MESH=model.glb
/// GAUSSWERK_TEST_SHOTS=dir cargo test -p gausswerk -- --ignored real_mesh`
#[test]
#[ignore = "needs GAUSSWERK_TEST_MESH"]
fn real_mesh_renders() {
    let path = scene_var!("GAUSSWERK_TEST_MESH");
    let path = std::path::PathBuf::from(path);
    let dir = path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    let resolve = |rel: &str| std::fs::read(dir.join(rel)).ok();
    let name = path.file_name().unwrap().to_string_lossy().into_owned();
    let t = std::time::Instant::now();
    let data = std::fs::read(&path).unwrap();
    let gw_io::Content::Mesh(scene) = gw_io::read_file(&name, &data, &resolve).unwrap() else {
        panic!("not a mesh");
    };
    eprintln!("loaded in {:?}: {:?}", t.elapsed(), scene.stats());
    let mut harness = or_skip!(harness());
    let app = harness.state_mut();
    app.edit("Set Up Axis", Edit::SetUpAxis { up: UpAxis::PosY });
    let layer = app.mesh_layer(&name, scene);
    app.new_scene(name.clone(), Document::with_layer(layer));
    app.camera.yaw = 0.6;
    app.camera.pitch = 0.3;
    // Meshes made from splats keep the capture's axes: view them with its up
    // (`GAUSSWERK_TEST_UP`), from `_YAW`/`_PITCH` (radians), `_ZOOM` × closer.
    let env = |name: &str| std::env::var(name).ok();
    scene_up(&mut harness);
    let app = harness.state_mut();
    if let Some(yaw) = env("GAUSSWERK_TEST_YAW") {
        app.camera.yaw = yaw.parse().unwrap();
    }
    if let Some(pitch) = env("GAUSSWERK_TEST_PITCH") {
        app.camera.pitch = pitch.parse().unwrap();
    }
    if let Some(zoom) = env("GAUSSWERK_TEST_ZOOM") {
        app.camera.distance /= zoom.parse::<f32>().unwrap();
    }
    light(app, |l| l.show_environment = true);
    light(app, |l| l.sun = true);
    // Optionally an environment map too, with the sun matched to it.
    if let Ok(hdri) = std::env::var("GAUSSWERK_TEST_HDRI") {
        let image = gw_io::read_environment(&hdri, &std::fs::read(&hdri).unwrap()).unwrap();
        light(app, |l| l.match_sun_to(&image));
        eprintln!(
            "sun at azimuth {:.0}°, elevation {:.0}°",
            app.lighting().sun_azimuth,
            app.lighting().sun_elevation
        );
        let environment = Some(Arc::new(image));
        app.edit(
            "Load Environment",
            gw_core::Edit::SetEnvironment { environment },
        );
    }
    harness.step();
    harness.step();
    shot(&mut harness, "real_mesh");
    assert!(lit_pixels(&mut harness) > 1000);
}

#[test]
fn mesh_layers_hide_splats_merge_and_take_focus() {
    let mut harness = or_skip!(harness());
    // A red square between the camera and the left half of the grid.
    let z = harness.state().camera.eye().z * 0.5;
    let mut layer = harness
        .state()
        .mesh_layer("quad.glb", red_quad(-1.2, 0.0, -1.2, 1.2, z));
    layer.transform = gw_core::Trs::IDENTITY;
    harness
        .state_mut()
        .import_mesh_layer("quad.glb".into(), layer);
    harness.step();
    let d = doc(&harness);
    assert_eq!((d.layers().len(), d.active_layer()), (2, 1));
    assert!(d.layers()[1].is_mesh());
    assert!(harness.query_by_label("quad 2 triangles").is_some());
    let status = &harness.state().toasts.status;
    assert!(status.contains("2 triangles in 2 layers"), "{status}");

    // Behind the square, the grid is hidden; beside it, it shows.
    let behind = screen_pos(&harness, glam::Vec3::new(-0.5, 0.3, 0.0));
    let beside = screen_pos(&harness, glam::Vec3::new(0.5, 0.3, 0.0));
    let (hidden, shown) = (
        pixel_at(&mut harness, behind),
        pixel_at(&mut harness, beside),
    );
    shot(&mut harness, "mesh_over_splats");
    assert!(is_red(hidden), "{hidden:?}");
    assert!(!is_red(shown) && shown[0] > 40, "{shown:?}");

    // A middle click on the square focuses on it, not on the grid behind.
    click_with(&mut harness, PointerButton::Middle, behind, Modifiers::NONE);
    let target = harness.state().camera.target;
    assert!((target.z - z).abs() < 0.02 * z.abs(), "{target} vs z = {z}");
    // The camera turned (from where it stood), so the spot moved on screen.
    let behind = screen_pos(&harness, glam::Vec3::new(-0.5, 0.3, 0.0));
    assert!(is_red(pixel_at(&mut harness, behind)));

    // Hiding its only node (as the Outliner does) reveals the grid.
    let change = LayerChange::NodeVisible {
        node: 0,
        visible: false,
    };
    make_edit(
        &mut harness,
        "Hide Node",
        Edit::ChangeLayer { layer: 1, change },
    );
    harness.step();
    assert!(!is_red(pixel_at(&mut harness, behind)));
    harness.state_mut().undo_document();
    harness.step();
    assert!(is_red(pixel_at(&mut harness, behind)));

    // Mesh layers merge with mesh layers only, and the merge is undoable.
    let second = harness
        .state()
        .mesh_layer("b.obj", red_quad(0.0, 1.0, 0.0, 1.0, z));
    harness
        .state_mut()
        .import_mesh_layer("b.obj".into(), second);
    harness.step();
    let with_splats = Edit::MergeLayer { src: 2, dst: 0 };
    assert!(!harness.state_mut().edit("Merge", with_splats));
    make_edit(&mut harness, "Merge", Edit::MergeLayer { src: 2, dst: 1 });
    harness.step();
    let nodes =
        |h: &Harness<'_, GausswerkApp>| doc(h).layers()[1].mesh_scene().map(|s| s.nodes.len());
    assert_eq!(nodes(&harness), Some(2));
    assert!(doc(&harness).layers()[2].removed);
    harness.state_mut().undo_document();
    harness.step();
    assert_eq!(nodes(&harness), Some(1));
}

/// A face clicked in the viewport is selected, and the selection bar names
/// its node: a click there makes it the active object (the tree unfolds to
/// its row, the header names it, the viewport outlines it) and clears the
/// selection. Move's gizmo (at the node's middle or its origin) then moves
/// that node alone, as one undo step.
#[test]
fn nodes_are_picked_from_the_selection_and_moved_with_the_gizmo() {
    let mut harness = or_skip!(harness());
    // The right node's middle shows near the viewport's left edge, where
    // the rails are: a wider window moves it, and its gizmo, clear of them
    // however many tools and commands they hold.
    harness.set_size(egui::vec2(1400.0, 800.0));
    harness.run_steps(3);
    // Two squares side by side between the camera and the grid, a node each.
    let z = harness.state().camera.eye().z * 0.5;
    let mut scene = red_quad(-1.2, -0.2, -0.5, 0.5, z);
    scene.append(
        &red_quad(0.2, 1.2, -0.5, 0.5, z),
        glam::Mat4::IDENTITY,
        glam::Mat3::IDENTITY,
        1.0,
    );
    scene.nodes[0].name = "left".into();
    scene.nodes[1].name = "right".into();
    let mut layer = harness.state().mesh_layer("pair.glb", scene);
    layer.transform = gw_core::Trs::IDENTITY;
    harness
        .state_mut()
        .import_mesh_layer("pair.glb".into(), layer);
    harness.step();
    // Its row ("right 2 triangles"), the header's name and the selection
    // bar's.
    let shown = |h: &Harness<'_, GausswerkApp>| h.query_all_by_label_contains("right").count();
    assert_eq!(shown(&harness), 0, "folded under its layer");

    // A click on the right square selects a face of it, and the selection
    // bar names its node.
    let right = glam::Vec3::new(0.7, 0.0, z);
    let at = screen_pos(&harness, right);
    click_and_pick(&mut harness, at, Modifiers::NONE);
    harness.run_steps(2);
    assert_eq!(doc(&harness).selected_faces().len(), 1);
    harness.get_by_label("right").click();
    // The rows above it unfold over a few frames.
    harness.run_steps(10);
    assert_eq!(
        harness.state().session.shared.active_object,
        Some(ActiveObject::Node { layer: 1, node: 1 })
    );
    assert!(doc(&harness).selected_faces().is_empty());
    shot(&mut harness, "node_picked");
    assert_eq!(shown(&harness), 2, "its row, and the header");
    key(&mut harness, Key::W, Modifiers::NONE);
    harness.run_steps(2);

    // The gizmo's Y arrow moves it. (Off the middle of the view and near
    // the camera, its X and Z arrows both point sideways on screen.)
    let center = screen_pos(&harness, right);
    let up = (screen_pos(&harness, right + glam::Vec3::Y * 0.1) - center).normalized();
    drag(&mut harness, center + up * 50.0, center + up * 110.0);
    shot(&mut harness, "node_moved");
    let local = |h: &Harness<'_, GausswerkApp>, node: usize| {
        doc(h).layers()[1].mesh_scene().unwrap().nodes[node].local
    };
    let moved = local(&harness, 1).w_axis.truncate();
    assert!(
        moved.y > 0.1 && moved.x.abs() < 1e-4 && moved.z.abs() < 1e-4,
        "expected a move along +Y: {moved}"
    );
    assert_eq!(
        local(&harness, 0),
        glam::Mat4::IDENTITY,
        "the other node stays"
    );
    assert_eq!(doc(&harness).layers()[1].transform, gw_core::Trs::IDENTITY);
    assert_eq!(
        harness.state().session.history().undo_name(),
        Some("Move Node")
    );

    // Undo puts it back, redo moves it again.
    harness.state_mut().undo_document();
    harness.step();
    assert_eq!(local(&harness, 1), glam::Mat4::IDENTITY);
    harness.state_mut().redo_document();
    harness.step();
    let raised = local(&harness, 1).w_axis.y;
    assert!(raised > 0.1);

    // At its origin, the gizmo moves it from there: the view's middle,
    // between the squares.
    harness.get_by_label("Origin").click();
    harness.run_steps(2);
    let origin = local(&harness, 1).w_axis.truncate();
    let center = screen_pos(&harness, origin);
    let up = (screen_pos(&harness, origin + glam::Vec3::Y * 0.1) - center).normalized();
    drag(&mut harness, center + up * 50.0, center + up * 110.0);
    shot(&mut harness, "node_moved_from_origin");
    assert!(local(&harness, 1).w_axis.y > raised + 0.1);
    assert_eq!(local(&harness, 0), glam::Mat4::IDENTITY);

    // The fields are the active node's: with a layer active they're gone,
    // and back once its row is picked in the tree.
    let fields = |h: &Harness<'_, GausswerkApp>| h.query_by_label("Origin").is_some();
    assert!(fields(&harness));
    harness.state_mut().set_active_layer(0);
    harness.run_steps(2);
    assert!(!fields(&harness));
    harness.get_by_label("right 2 triangles").click();
    harness.run_steps(2);
    assert!(fields(&harness));
    assert_eq!(doc(&harness).active_layer(), 1);
}

/// A node's ⋯ (and its row's context menu) selects its faces, and only
/// its, replacing the selection.
#[test]
fn a_nodes_menu_selects_its_faces() {
    let mut harness = or_skip!(harness());
    let z = harness.state().camera.eye().z * 0.5;
    let mut scene = red_quad(-1.2, -0.2, -0.5, 0.5, z);
    scene.append(
        &red_quad(0.2, 1.2, -0.5, 0.5, z),
        glam::Mat4::IDENTITY,
        glam::Mat3::IDENTITY,
        1.0,
    );
    let layer = harness.state().mesh_layer("pair.glb", scene);
    harness
        .state_mut()
        .import_mesh_layer("pair.glb".into(), layer);
    harness.step();
    key(&mut harness, Key::A, Modifiers::COMMAND);
    harness.step();
    harness.state_mut().session.shared.active_object =
        Some(ActiveObject::Node { layer: 1, node: 1 });
    harness.step();
    open_layer_menu(&mut harness);
    harness.get_by_label("Select contents").click();
    harness.run_steps(2);
    let d = doc(&harness);
    let selected: Vec<(usize, usize)> = d
        .selected_faces()
        .iter()
        .map(|(p, bits)| (p.key.node, bits.count()))
        .collect();
    assert_eq!(selected, [(1, 2)]);
    assert_eq!(d.selected_count(), 0, "the splats selected before are not");
    assert_eq!(
        harness.state().session.history().undo_name(),
        Some("Select Node")
    );
}

#[test]
fn mesh_layers_bake_into_splats() {
    let mut harness = or_skip!(harness());
    let layer = harness
        .state()
        .mesh_layer("quad.glb", red_quad(-1.2, 1.2, -1.2, 1.2, 0.0));
    harness
        .state_mut()
        .set_document("quad.glb".into(), Document::with_layer(layer));
    harness.step();
    let (lo, hi) = doc(&harness).mesh_bounds(None).unwrap();
    let center = screen_pos(&harness, (lo + hi) * 0.5);
    assert!(is_red(pixel_at(&mut harness, center)));

    // A request with the defaults, without merging.
    let request = gw_plugin_api::BakeRequest::new(0, 0.02);
    harness.state_mut().frame_actions.push(ToolAction::BakeMesh(
        request,
        None,
        JobHandle::default(),
    ));
    finish_job(&mut harness);
    finish_job(&mut harness);
    let d = doc(&harness);
    assert_eq!(d.layers().len(), 2);
    assert!(!d.layers()[0].visible, "the mesh layer is hidden");
    assert!(!d.layers()[1].is_mesh() && d.layers()[1].visible);
    // Lit by the scene already: neither relit nor exposed again.
    assert!(!d.layers()[1].relit && d.layers()[1].light_baked);
    assert_eq!(d.active_layer(), 1);
    // 2.4 × 2.4 at 0.02 apart.
    let n = d.splats().len();
    assert!((n as f32 / 14_400.0 - 1.0).abs() < 0.02, "{n}");
    assert_eq!(d.splats().sh_rest_count(), 45);
    let status = harness.state().toasts.status.clone();
    assert!(
        status.starts_with("Baked")
            && status.contains(&format!(
                "{} splats",
                gw_plugin_kit::widgets::format_count(n)
            )),
        "{status}"
    );
    // The splats look like the mesh did.
    shot(&mut harness, "baked_quad");
    assert!(is_red(pixel_at(&mut harness, center)));

    // One undo brings the mesh back.
    harness.state_mut().undo_document();
    harness.step();
    let d = doc(&harness);
    assert_eq!((d.layers().len(), d.splats().len()), (1, 0));
    assert!(d.layers()[0].visible);

    // Baked as densely, then merged down to a fifth by the plugin's finish,
    // as Splats from Mesh does: still one undo step, and the quad still covered.
    let request = gw_plugin_api::BakeRequest::new(0, 0.02);
    let merge = gw_plugin_api::BakeFinish::new(|cloud, progress| {
        let settings = gw_op_decimate::DecimateSettings {
            budget: gw_op_decimate::Budget::Count(3_000),
            ..Default::default()
        };
        let span = progress.span(0.0, 1.0);
        Ok(gw_op_decimate::decimate_cloud(cloud, &settings, span)?)
    });
    harness.state_mut().frame_actions.push(ToolAction::BakeMesh(
        request,
        Some(merge),
        JobHandle::default(),
    ));
    finish_job(&mut harness);
    finish_job(&mut harness);
    let d = doc(&harness);
    assert_eq!(d.layers().len(), 2);
    assert_eq!(d.splats().len(), 3_000);
    assert_eq!(d.splats().sh_rest_count(), 45);
    let status = harness.state().toasts.status.clone();
    let merged = format!(
        "{} splats, from",
        gw_plugin_kit::widgets::format_count(3_000)
    );
    assert!(status.contains(&merged), "{status}");
    assert!(is_red(pixel_at(&mut harness, center)));
    harness.state_mut().undo_document();
    harness.step();
    assert_eq!(doc(&harness).layers().len(), 1);
}

/// Hidden faces are left out of a bake: no splats are placed on them.
#[test]
fn baking_leaves_hidden_faces_out() {
    let mut harness = or_skip!(harness());
    let layer = harness
        .state()
        .mesh_layer("quad.glb", red_quad(-1.2, 1.2, -1.2, 1.2, 0.0));
    harness
        .state_mut()
        .set_document("quad.glb".into(), Document::with_layer(layer));
    harness.step();
    // Triangle 1 is the quad's half above the diagonal (y > x).
    let hide = Edit::SetFaceStates {
        faces: every_primitive(&harness, &[0b10]),
        change: gw_core::StateChange::Hide,
    };
    make_edit(&mut harness, "Hide", hide);
    harness.step();
    assert_eq!(doc(&harness).face_counts().hidden, 1);

    let request = gw_plugin_api::BakeRequest::new(0, 0.02);
    harness.state_mut().frame_actions.push(ToolAction::BakeMesh(
        request,
        None,
        JobHandle::default(),
    ));
    finish_job(&mut harness);
    finish_job(&mut harness);
    let d = doc(&harness);
    assert_eq!(d.layers().len(), 2);
    // Half of 2.4 × 2.4 at 0.02 apart.
    let n = d.splats().len();
    assert!((n as f32 / 7_200.0 - 1.0).abs() < 0.03, "{n}");
    // In the quad's own space (the splats are placed in the world).
    let to_quad = d.layer_matrix(0).inverse();
    let above = d.splats().positions.iter().filter(|&&p| {
        let p = to_quad.transform_point3(p.into());
        p.y > p.x + 0.05
    });
    assert_eq!(above.count(), 0, "splats on the hidden face");
}

/// Copy, paste, duplicate and cut work on selected faces as on splats.
#[test]
fn faces_copy_paste_duplicate_and_cut() {
    let mut harness = or_skip!(harness());
    let mut layer = harness
        .state()
        .mesh_layer("quad.glb", red_quad(-1.2, 1.2, -1.2, 1.2, 0.0));
    layer.transform.translation = Vec3::X;
    harness
        .state_mut()
        .set_document("quad.glb".into(), Document::with_layer(layer));
    harness.step();
    let select = Edit::SelectFaces {
        faces: every_primitive(&harness, &[0b1]),
        mode: SelectionMode::Set,
    };
    make_edit(&mut harness, "Select", select);
    harness.step();
    let triangles = |h: &Harness<'_, GausswerkApp>, i: usize| {
        doc(h).layers()[i].mesh_scene().unwrap().stats().triangles
    };

    harness.event(Event::Copy);
    harness.step();
    let status = harness.state().toasts.status.clone();
    assert_eq!(status, "Copied 1 face");
    harness.event(Event::Paste("Gausswerk selection (1 face)".into()));
    harness.step();
    harness.step();
    let d = doc(&harness);
    assert_eq!(d.layers().len(), 2);
    assert_eq!(d.layers()[1].name, "Paste 1");
    assert_eq!(d.layers()[1].transform, d.layers()[0].transform);
    assert_eq!(d.active_layer(), 1);
    assert_eq!((triangles(&harness, 0), triangles(&harness, 1)), (2, 1));
    // The pasted face is selected, the original not.
    let selected = d.selected_faces();
    assert_eq!(d.selected_face_count(), 1);
    assert_eq!(selected[0].0.key.layer, 1);

    key(&mut harness, Key::D, Modifiers::COMMAND);
    harness.step();
    assert_eq!(doc(&harness).layers().len(), 3);
    assert_eq!(triangles(&harness, 2), 1);

    // Cut takes the selected face out of the duplicate.
    harness.event(Event::Cut);
    harness.step();
    assert_eq!(triangles(&harness, 2), 0);
    assert_eq!(doc(&harness).selected_face_count(), 0);
    harness.state_mut().undo_document();
    harness.step();
    assert_eq!(triangles(&harness, 2), 1);
}

#[test]
fn splats_convert_to_a_mesh_layer() {
    let mut harness = or_skip!(harness_with(splat_sphere(0.8, 20_000)));
    open_panel(&mut harness, "Mesh from Splats");
    let center = screen_pos(&harness, glam::Vec3::ZERO);
    shot(&mut harness, "60_splat_sphere");
    harness.get_by_label("Convert to mesh Enter").click();
    harness.step();
    harness.step();
    finish_job(&mut harness);
    harness.step();
    let status = harness.state().toasts.status.clone();
    assert!(status.starts_with("Made"), "{status}");

    let d = doc(&harness);
    assert_eq!(d.layers().len(), 2);
    assert!(!d.layers()[0].visible, "the splats are hidden");
    let scene = d.layers()[1].mesh_scene().expect("a mesh layer");
    let stats = scene.stats();
    assert!(stats.triangles > 1000, "{stats:?}");
    // The mesh covers the sphere, in the splats' color.
    close_command(&mut harness, "gausswerk.splats-to-mesh/splats-to-mesh");
    shot(&mut harness, "61_mesh_sphere");
    assert!(is_red(pixel_at(&mut harness, center)));

    // One undo brings the splats back.
    harness.state_mut().undo_document();
    harness.step();
    let d = doc(&harness);
    assert_eq!(d.layers().len(), 1);
    assert!(d.layers()[0].visible);
}

/// Once a mesh of the selected splats is made, it's the active layer and
/// they're hidden, but Update still runs, on them: it undoes the mesh first.
#[test]
fn a_mesh_of_the_selection_updates() {
    let mut harness = or_skip!(harness_with(splat_sphere(0.8, 2_000)));
    key(&mut harness, Key::A, Modifiers::COMMAND);
    harness.run_steps(2);
    open_panel(&mut harness, "Mesh from Splats");
    harness.get_by_label("Convert to mesh Enter").click();
    harness.run_steps(2);
    finish_job(&mut harness);
    harness.run_steps(3);
    let made = |harness: &Harness<'_, GausswerkApp>| {
        let d = doc(harness);
        assert_eq!(d.layers().len(), 2);
        assert!(
            d.layers()[0].visible,
            "the selected splats are hidden, not the layer"
        );
        assert_eq!(d.selected_count(), 0, "the mesh is active");
        harness.state().session.history().last_step()
    };
    let before = made(&harness);

    // Unfolded, a setting changed: Update replaces the mesh.
    let applied = format!("{} Mesh from Splats", icons::CHECK);
    let header = harness.get_by_label(&applied).rect();
    let close = harness.get_by_label("Close Esc").rect();
    click_with(
        &mut harness,
        PointerButton::Primary,
        egui::pos2(close.left() - 6.0, header.center().y),
        Modifiers::NONE,
    );
    harness.run_steps(3);
    harness.get_by_label("Unlit").click();
    harness.run_steps(2);
    harness.get_by_label("Update Enter").click();
    harness.run_steps(2);
    finish_job(&mut harness);
    harness.run_steps(3);
    assert_ne!(made(&harness), before, "updated");
    let status = harness.state().toasts.status.clone();
    assert!(status.starts_with("Made"), "{status}");
}

#[test]
fn mesh_faces_hide_and_lock() {
    let mut harness = or_skip!(harness());
    // A red square between the camera and the left half of the grid.
    let z = harness.state().camera.eye().z * 0.5;
    let mut layer = harness
        .state()
        .mesh_layer("quad.glb", red_quad(-1.2, 0.0, -1.2, 1.2, z));
    layer.transform = gw_core::Trs::IDENTITY;
    harness
        .state_mut()
        .import_mesh_layer("quad.glb".into(), layer);
    harness.step();
    let behind = screen_pos(&harness, glam::Vec3::new(-0.5, 0.3, 0.0));
    let counts = |harness: &Harness<'_, GausswerkApp>| harness.state().session.shared.face_counts;

    // Hide: its faces (with the splats) aren't drawn; unhide brings them back.
    key(&mut harness, Key::A, Modifiers::COMMAND);
    assert_eq!(counts(&harness).selected, 2);
    key(&mut harness, Key::H, Modifiers::NONE);
    assert_eq!((counts(&harness).selected, counts(&harness).hidden), (0, 2));
    shot(&mut harness, "faces_hidden");
    assert!(!is_red(pixel_at(&mut harness, behind)));
    key(&mut harness, Key::A, Modifiers::COMMAND);
    assert_eq!(
        counts(&harness).selected,
        0,
        "hidden faces can't be selected"
    );
    key(&mut harness, Key::H, Modifiers::ALT);
    assert_eq!(counts(&harness).hidden, 0);
    key(&mut harness, Key::A, Modifiers::SHIFT | Modifiers::COMMAND);
    assert!(is_red(pixel_at(&mut harness, behind)));

    // Lock: drawn gray, and can't be selected.
    key(&mut harness, Key::A, Modifiers::COMMAND);
    key(&mut harness, Key::L, Modifiers::NONE);
    assert_eq!((counts(&harness).selected, counts(&harness).locked), (0, 2));
    shot(&mut harness, "faces_locked");
    let p = pixel_at(&mut harness, behind);
    let spread = p[0].max(p[1]).max(p[2]) - p[0].min(p[1]).min(p[2]);
    assert!(spread < 10 && p[0] > 15, "gray: {p:?}");
    key(&mut harness, Key::A, Modifiers::COMMAND);
    assert_eq!(counts(&harness).selected, 0);
    key(&mut harness, Key::L, Modifiers::ALT);
    assert_eq!(counts(&harness).locked, 0);
    key(&mut harness, Key::A, Modifiers::COMMAND);
    assert_eq!(counts(&harness).selected, 2);
    // Undo takes back the selection, then the unlock.
    key(&mut harness, Key::Z, Modifiers::COMMAND);
    key(&mut harness, Key::Z, Modifiers::COMMAND);
    assert_eq!(counts(&harness).locked, 2);
}

/// The faces seen per pixel of `harness`'s view (with `width` pixels, if
/// given), drawn on the GPU and on the CPU, and how long each took. `None`
/// if the GPU can't.
fn face_images(
    harness: &Harness<'_, GausswerkApp>,
    width: Option<f32>,
) -> Option<(Vec<u32>, Vec<u32>, std::time::Duration, std::time::Duration)> {
    let app = harness.state();
    let doc = app.session.document().unwrap();
    let rect = app.viewport.rect;
    let size = match width {
        Some(w) => rect.size() * (w / rect.width()),
        None => rect.size() * harness.ctx.pixels_per_point(),
    };
    let (view, proj) = (
        app.camera.view_matrix(),
        app.camera.projection_matrix(rect.width() / rect.height()),
    );
    let stroke = faces::FaceStroke::new(doc, view, proj, [size.x, size.y], false);
    let (view_proj, size) = stroke.seen_view();
    let start = std::time::Instant::now();
    let gpu = gpu_sync::render_face_ids(app.render_state.as_ref(), doc, &stroke)?;
    let gpu_time = start.elapsed();
    let start = std::time::Instant::now();
    let cpu = faces::render_faces(doc, view_proj, size);
    Some((gpu, cpu, gpu_time, start.elapsed()))
}

/// Adds a mesh layer of `shape` (untransformed) with `detail`.
fn add_shape(
    harness: &mut Harness<'_, GausswerkApp>,
    shape: gw_core::primitive::Shape,
    detail: gw_core::primitive::MeshDetail,
) {
    use gw_core::mesh::{Material, Mesh, MeshScene};
    let material = std::sync::Arc::new(Material::default());
    let p = gw_core::primitive::to_mesh(shape.triangles(detail), material);
    let scene = MeshScene::single(Mesh::new("shape", vec![p]));
    let mut layer = harness.state().mesh_layer("shape.glb", scene);
    layer.transform = gw_core::Trs::IDENTITY;
    harness
        .state_mut()
        .import_mesh_layer("shape.glb".into(), layer);
    harness.step();
}

#[test]
fn faces_seen_drawn_on_the_gpu_match_the_cpu() {
    let mut harness = or_skip!(harness());
    // A box partly hiding a sphere, both in view.
    let detail = gw_core::primitive::MeshDetail {
        subdivisions: 24,
        segments: 64,
    };
    let sphere = gw_core::primitive::Shape::Sphere { radius: 0.6 };
    add_shape(&mut harness, sphere, detail);
    let cube = gw_core::primitive::Shape::Box {
        size: glam::Vec3::splat(0.5),
    };
    add_shape(&mut harness, cube, detail);
    let Some((gpu, cpu, ..)) = face_images(&harness, None) else {
        eprintln!("no face images on this GPU; skipping");
        return;
    };
    let seen = |image: &[u32]| image.iter().filter(|&&f| f != faces::NO_FACE).count();
    let differing = gpu.iter().zip(&cpu).filter(|(a, b)| a != b).count();
    assert!(
        seen(&cpu) > 10_000,
        "the meshes are in view: {}",
        seen(&cpu)
    );
    // Only where the CPU and GPU part ways on a pixel center right on an
    // edge, or on which of two tiny faces a pixel gets.
    assert!(
        differing * 100 < seen(&cpu),
        "{differing} of {} pixels differ",
        seen(&cpu)
    );
    assert_eq!(gpu.len(), cpu.len());
}

#[test]
#[ignore = "timing: cargo test --release -p gausswerk face_image_timing -- --ignored --nocapture"]
fn face_image_timing() {
    let mut harness = or_skip!(harness());
    // About 2M triangles.
    let detail = gw_core::primitive::MeshDetail {
        subdivisions: 400,
        segments: 64,
    };
    let cube = gw_core::primitive::Shape::Box {
        size: glam::Vec3::splat(1.0),
    };
    add_shape(&mut harness, cube, detail);
    for _ in 0..6 {
        let (gpu, cpu, gpu_time, cpu_time) = face_images(&harness, Some(1600.0)).unwrap();
        let pairs = || gpu.iter().zip(&cpu);
        let differing = pairs().filter(|(a, b)| a != b).count();
        let seen = |f: u32| f != faces::NO_FACE;
        let coverage = pairs().filter(|(a, b)| seen(**a) != seen(**b)).count();
        eprintln!(
            "{} px seen: GPU {gpu_time:.1?}, CPU {cpu_time:.1?}; another face at {differing}, seen by one only at {coverage}",
            cpu.iter().filter(|&&f| seen(f)).count(),
        );
    }
}

/// What the Primitives panel is set to is what it makes: another shape, its
/// own color, and as fine as asked.
#[test]
fn a_mesh_primitive_is_made_as_its_panel_says() {
    let mut harness = or_skip!(harness());
    open_panel(&mut harness, "Primitives");
    for label in ["Mesh", "Sphere", "Solid"] {
        harness.get_by_label(label).click();
        settle_plugins(&mut harness);
    }
    harness.get_by_label("Diameter");
    harness.get_by_label("Segments");
    harness.get_by_label("Solid color");
    harness.get_by_label("Reset Color");
    let shape = gw_core::primitive::Shape::Sphere { radius: 1.0 };
    let count = shape.triangle_count(gw_core::primitive::MeshDetail::default());
    harness.get_by_label(&format!("{count} triangles"));

    harness.get_by_label("Create Sphere Enter").click();
    settle_plugins(&mut harness);
    let d = doc(&harness);
    assert_eq!(d.layers()[1].name, "Sphere");
    let scene = d.layers()[1].mesh_scene().expect("a mesh layer");
    assert_eq!(scene.stats().triangles, count);
    let mesh = scene.nodes[0].mesh.as_ref().expect("the sphere");
    let material = &mesh.primitives[0].material;
    let grey = gw_core::color::srgb_to_linear(128.0 / 255.0);
    let expected = glam::Vec4::new(grey, grey, grey, 1.0);
    assert!(glam::Vec4::from(material.base_color).abs_diff_eq(expected, 1e-5));
    assert!(!material.double_sided, "it has an inside");
}

#[test]
fn primitives_fit_selected_faces() {
    let mut harness = or_skip!(harness());
    // Only a mesh: a quad in the z = 0.5 plane.
    let mut layer = harness
        .state()
        .mesh_layer("quad.glb", red_quad(-1.2, 0.0, -1.0, 1.0, 0.5));
    layer.transform = gw_core::Trs::IDENTITY;
    harness
        .state_mut()
        .set_document("quad.glb".into(), Document::with_layer(layer));
    harness.step();
    key(&mut harness, Key::A, Modifiers::COMMAND);
    assert_eq!(harness.state().session.shared.face_counts.selected, 2);

    open_panel(&mut harness, "Primitives");
    // The panel is anchored at the viewport's bottom, so its buttons move
    // as its options change: let it settle before the next click.
    harness.get_by_label("Mesh").click();
    settle_plugins(&mut harness);
    harness.get_by_label("Plane").click();
    settle_plugins(&mut harness);
    harness.get_by_label("Create Plane Enter").click();
    settle_plugins(&mut harness);
    let d = doc(&harness);
    assert_eq!(d.layers().len(), 2);
    // Lying in the quad, covering it, and the faces deselected.
    let normal = d.layers()[1].transform.rotation * glam::Vec3::Y;
    assert!(normal.z.abs() > 0.999, "{normal}");
    let (lo, hi) = d.mesh_bounds(Some(1)).unwrap();
    let expected = (
        glam::Vec3::new(-1.2, -1.0, 0.5),
        glam::Vec3::new(0.0, 1.0, 0.5),
    );
    assert!(lo.abs_diff_eq(expected.0, 0.05), "{lo}");
    assert!(hi.abs_diff_eq(expected.1, 0.05), "{hi}");
    assert_eq!(harness.state().session.shared.face_counts.selected, 0);
}

#[test]
fn paint_brush_paints_mesh_faces() {
    let mut harness = or_skip!(harness());
    let z = harness.state().camera.eye().z * 0.5;
    let mut layer = harness
        .state()
        .mesh_layer("quad.glb", red_quad(-1.2, 0.0, -1.2, 1.2, z));
    layer.transform = gw_core::Trs::IDENTITY;
    harness
        .state_mut()
        .import_mesh_layer("quad.glb".into(), layer);
    harness.step();
    let on_quad = screen_pos(&harness, glam::Vec3::new(-0.6, 0.0, z));
    // Away from the brush cursor drawn there.
    let beside = on_quad + egui::vec2(0.0, 60.0);
    // Toward the paint color (0.25, 0.4, 0.2) from red.
    let is_paint = |p: [u8; 4]| p[0] < 150 && p[1] > 50 && p[1] > p[2];

    // A dab in the middle paints both triangles, which are bigger than the
    // brush, toward the (green) paint color.
    key(&mut harness, Key::P, Modifiers::NONE);
    harness.step();
    // Shown while the stroke is made, before it paints anything.
    press_and_move(&mut harness, on_quad, on_quad);
    let p = pixel_at(&mut harness, beside);
    assert!(is_paint(p), "the stroke's preview: {p:?}");
    assert!(
        doc(&harness).layers()[1].mesh_scene().unwrap().nodes[0]
            .mesh
            .as_ref()
            .unwrap()
            .primitives[0]
            .colors
            .is_none()
    );
    release(&mut harness, on_quad);
    settle(&mut harness);
    harness.step();
    shot(&mut harness, "painted_faces");
    let p = pixel_at(&mut harness, beside);
    assert!(is_paint(p), "{p:?}");
    let d = doc(&harness);
    let primitive = &d.layers()[1].mesh_scene().unwrap().nodes[0]
        .mesh
        .as_ref()
        .unwrap()
        .primitives[0];
    assert!(primitive.colors.is_some());
    assert_eq!(primitive.material.base_color, [1.0; 4]);

    // One undo step; Paint Selection paints selected faces whole.
    key(&mut harness, Key::Z, Modifiers::COMMAND);
    assert!(is_red(pixel_at(&mut harness, beside)));
    key(&mut harness, Key::A, Modifiers::COMMAND);
    // The options bar is wider than the test window: scroll to the button.
    scroll_into_view(&mut harness, |h| h.get_by_label("Paint Selection"));
    harness.get_by_label("Paint Selection").click();
    for _ in 0..3 {
        harness.step();
    }
    let p = pixel_at(&mut harness, beside);
    assert!(is_paint(p), "{p:?}");
    assert_eq!(harness.state().session.shared.face_counts.selected, 2);
}

/// The color Paint paints with after a Ctrl + click at `at`.
fn picked_color(harness: &mut Harness<'_, GausswerkApp>, at: Pos2) -> Vec3 {
    set_modifiers(harness, Modifiers::COMMAND);
    click_and_pick(harness, at, Modifiers::COMMAND);
    set_modifiers(harness, Modifiers::NONE);
    let app = harness.state_mut();
    let paint = app.tool.active.expect("Paint is active");
    let saved = app.registry.tools_mut()[paint].save_settings().unwrap();
    let saved: serde_json::Value = serde_json::from_str(&saved).unwrap();
    Vec3::from_array(std::array::from_fn(|k| {
        saved["color"][k].as_f64().unwrap() as f32
    }))
}

/// Paint's Ctrl + click takes the color seen, whatever it's of: a texture of
/// a mesh that isn't the active layer, locked splats. The surface's own, or
/// as lit with Pick colors with lighting.
#[test]
fn paint_picks_up_the_color_seen_in_any_layer() {
    use gw_core::mesh::{Material, Mesh, MeshScene, Primitive, Texture, TextureRef};
    let gray = Vec3::splat(0.5);
    let mut harness = or_skip!(harness());
    let z = harness.state().camera.eye().z * 0.5;
    let texel = [51, 102, 204, 255];
    let texture = Texture::new("blue", 2, 2, texel.repeat(4));
    let material = Material {
        base_color_texture: Some(TextureRef::new(Arc::new(texture))),
        roughness: 1.0,
        double_sided: true,
        ..Default::default()
    };
    let mut primitive = Primitive::new(
        vec![
            [-1.2, -1.2, z],
            [0.0, -1.2, z],
            [0.0, 1.2, z],
            [-1.2, 1.2, z],
        ],
        None,
        vec![0, 1, 2, 0, 2, 3],
        Arc::new(material),
    );
    primitive.uvs[0] = Some(vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]);
    let scene = MeshScene::single(Mesh::new("quad", vec![primitive]));
    let mut layer = harness.state().mesh_layer("quad.glb", scene);
    layer.transform = gw_core::Trs::IDENTITY;
    let app = harness.state_mut();
    app.import_mesh_layer("quad.glb".into(), layer);
    app.set_active_layer(0);
    light(app, |l| {
        l.exposure = -1.0;
        l.relight = true;
        l.contact_shadows = true;
    });
    let lock = Edit::SetStates {
        splats: Splats::All,
        change: gw_core::StateChange::Lock,
    };
    make_edit(&mut harness, "Lock", lock);
    key(&mut harness, Key::P, Modifiers::NONE);
    // The contact shadows and the sky's light take some frames.
    harness.run_steps(80);

    let on_mesh = screen_pos(&harness, Vec3::new(-0.6, 0.0, z));
    let on_splats = screen_pos(&harness, Vec3::new(0.5, 0.0, 0.0));
    let own = Vec3::new(51.0, 102.0, 204.0) / 255.0;
    let beside = on_mesh + egui::vec2(0.0, 60.0);
    let shown = pixel_at(&mut harness, beside);
    let undo = harness
        .state()
        .session
        .history()
        .undo_name()
        .map(str::to_owned);
    let picked = picked_color(&mut harness, on_mesh);
    assert!(picked.abs_diff_eq(own, 0.005), "{picked} for {own}");
    let picked = picked_color(&mut harness, on_splats);
    assert!(picked.abs_diff_eq(gray, 0.005), "{picked}");
    // The viewport's own light is as it was, in the first frame after.
    assert_eq!(pixel_at(&mut harness, beside), shown);

    scroll_into_view(&mut harness, |h| h.get_by_label("More options"));
    harness.get_by_label("More options").click();
    // A popup's first frame only sizes it.
    harness.run_steps(2);
    harness.get_by_label("Pick colors with lighting").click();
    harness.step();
    harness.get_by_label("More options").click();
    harness.step();
    let picked = picked_color(&mut harness, on_mesh);
    let [r, g, b, _] = shown.map(|c| f32::from(c) / 255.0);
    let shown = Vec3::new(r, g, b);
    assert!(picked.distance(own) > 0.05, "{picked}, unlit {own}");
    assert!(picked.abs_diff_eq(shown, 0.02), "{picked}, shown {shown}");
    // (On screen, locked splats are tinted and let the background through.)
    let picked = picked_color(&mut harness, on_splats);
    assert!(
        picked.max_element() < 0.45,
        "at half the exposure: {picked}"
    );

    // Past both, there's nothing to pick, and the color stays.
    let before = picked_color(&mut harness, on_mesh);
    let past = screen_pos(&harness, Vec3::new(1.3, 0.0, 0.0));
    assert!(harness.state().viewport.rect.contains(past));
    assert_eq!(picked_color(&mut harness, past), before);
    assert_eq!(
        harness.state().toasts.status,
        "Nothing there to pick a color from"
    );
    let app = harness.state();
    assert_eq!(app.session.history().undo_name(), undo.as_deref());
}

/// A click selects what it sees, the nearer of a face and a splat: a
/// mesh in front of the active splat layer gets the click, and its layer
/// becomes active; beside it, the splats behind do.
#[test]
fn a_click_selects_the_mesh_in_front_of_the_splats() {
    let mut harness = or_skip!(harness());
    let z = harness.state().camera.eye().z * 0.5;
    let mut layer = harness
        .state()
        .mesh_layer("quad.glb", red_quad(-1.2, 0.0, -1.2, 1.2, z));
    layer.transform = gw_core::Trs::IDENTITY;
    harness
        .state_mut()
        .import_mesh_layer("quad.glb".into(), layer);
    harness.state_mut().set_active_layer(0);
    harness.step();
    let faces =
        |harness: &Harness<'_, GausswerkApp>| harness.state().session.shared.face_counts.selected;

    // On the quad, the grid's splats behind it.
    let on_quad = screen_pos(&harness, glam::Vec3::new(-0.5, 0.1, z));
    click_at(&mut harness, on_quad);
    assert_eq!(doc(&harness).active_layer(), 1);
    assert_eq!((selected(&harness), faces(&harness)), (0, 1));
    // Beside it, only splats.
    let beside = screen_pos(&harness, glam::Vec3::new(0.5, 0.1, 0.0));
    click_at(&mut harness, beside);
    assert_eq!(doc(&harness).active_layer(), 0);
    assert_eq!((selected(&harness), faces(&harness)), (1, 0));
}

#[test]
fn gizmo_moves_selected_faces() {
    let mut harness = or_skip!(harness());
    select_in_yellow(&mut harness);
    let z = harness.state().camera.eye().z * 0.5;
    let mut layer = harness
        .state()
        .mesh_layer("quad.glb", red_quad(-1.2, 0.0, -1.2, 1.2, z));
    layer.transform = gw_core::Trs::IDENTITY;
    harness
        .state_mut()
        .import_mesh_layer("quad.glb".into(), layer);
    harness.step();
    let corners = |harness: &Harness<'_, GausswerkApp>| {
        let scene = doc(harness).layers()[1].mesh_scene().unwrap().clone();
        scene.nodes[0].mesh.as_ref().unwrap().primitives[0]
            .positions
            .clone()
    };
    let before = corners(&harness);

    // Everything selected, in the quad's layer (the active one): its faces
    // move, its layer stays where it is, and the splat layer's splats too.
    key(&mut harness, Key::A, Modifiers::COMMAND);
    assert_eq!(harness.state().session.shared.face_counts.selected, 2);
    key(&mut harness, Key::W, Modifiers::NONE);
    harness.step();
    let center = pivot(&mut harness);
    let center = screen_pos(&harness, center);
    let (from, to) = (
        center + egui::vec2(-50.0, 0.0),
        center + egui::vec2(-100.0, 0.0),
    );
    // Red (and selected, orange) faces.
    let is_quad = |p: [u8; 4]| p[0] > 180 && p[2] < 60;
    let is_selected = |p: [u8; 4]| is_quad(p) && p[1] > 100;
    // While dragged, the faces show moved (whole, by the draw's transform).
    // (Panels see the move a frame late: one more for it.)
    press_and_move(&mut harness, from, to);
    harness.step();
    let delta = harness
        .state()
        .session
        .shared
        .tool_preview
        .expect("a move previewed");
    let corner = glam::Vec3::new(-0.05, -0.4, z);
    let at = screen_pos(&harness, delta.transform_point3(corner));
    assert!(at.distance(center) > 120.0, "away from the gizmo");
    let p = pixel_at(&mut harness, at);
    assert!(
        is_selected(p),
        "the preview shows the faces moved, selected: {p:?}"
    );
    assert_eq!(corners(&harness), before, "only previewed");
    release(&mut harness, to);
    settle(&mut harness);
    shot(&mut harness, "moved_faces");
    assert!(
        is_quad(pixel_at(&mut harness, at)),
        "where the preview showed them"
    );
    let d = doc(&harness);
    assert_eq!(d.layers()[1].transform, gw_core::Trs::IDENTITY);
    let after = corners(&harness);
    let shift = after[0][0] - before[0][0];
    assert!(shift > 0.05, "moved along +X: {shift}");
    for (a, b) in after.iter().zip(&before) {
        assert!((a[0] - b[0] - shift).abs() < 1e-4 && a[1] == b[1] && a[2] == b[2]);
    }
    assert_eq!(d.splats().positions[0], grid_cloud().positions[0]);
    // Still selected, and the gizmo follows them.
    assert_eq!(harness.state().session.shared.face_counts.selected, 2);

    key(&mut harness, Key::Z, Modifiers::COMMAND);
    assert_eq!(corners(&harness), before);
    assert_eq!(harness.state().session.shared.face_counts.selected, 2);

    // One face of the two (below the diagonal, y < x) selected: its
    // corners move, the other face stretches after them.
    harness.state_mut().run_menu_item("Select None");
    harness.step();
    let select = Edit::SelectFaces {
        faces: every_primitive(&harness, &[0b1]),
        mode: SelectionMode::Set,
    };
    make_edit(&mut harness, "Select", select);
    harness.step();
    assert_eq!(harness.state().session.shared.face_counts.selected, 1);
    let center = pivot(&mut harness);
    let center = screen_pos(&harness, center);
    let (from, to) = (
        center + egui::vec2(-50.0, 0.0),
        center + egui::vec2(-110.0, 0.0),
    );
    press_and_move(&mut harness, from, to);
    harness.step();
    let delta = harness
        .state()
        .session
        .shared
        .tool_preview
        .expect("a move previewed");
    assert!(delta.w_axis.x > 0.1, "{delta}");
    // Inside the moved face, past where the quad's right edge was (and
    // above the selection bar).
    let inside = glam::Vec3::new(-0.05, 0.28, z);
    let at = screen_pos(&harness, delta.transform_point3(inside));
    assert!(at.distance(center) > 120.0, "away from the gizmo");
    shot(&mut harness, "moving_a_face");
    let p = pixel_at(&mut harness, at);
    assert!(
        is_selected(p),
        "the preview shows the face moved, selected: {p:?}"
    );
    release(&mut harness, to);
    settle(&mut harness);
    assert!(
        is_quad(pixel_at(&mut harness, at)),
        "where the preview showed it"
    );
    let after = corners(&harness);
    assert!((after[1][0] - before[1][0] - delta.w_axis.x).abs() < 1e-3);
    assert_eq!(after[3], before[3], "the other face's own corner stays");
}

/// A transform previewed on selected faces (as the Placement section
/// previews its values until Apply) shows them moved and still selected.
#[test]
fn previewed_transforms_keep_faces_highlighted() {
    let mut harness = or_skip!(harness());
    select_in_yellow(&mut harness);
    let z = harness.state().camera.eye().z * 0.5;
    let mut layer = harness
        .state()
        .mesh_layer("quad.glb", red_quad(-1.2, 0.0, -1.2, 1.2, z));
    layer.transform = gw_core::Trs::IDENTITY;
    harness
        .state_mut()
        .import_mesh_layer("quad.glb".into(), layer);
    harness.step();
    // The face below the diagonal (y < x).
    let select = Edit::SelectFaces {
        faces: every_primitive(&harness, &[0b1]),
        mode: SelectionMode::Set,
    };
    make_edit(&mut harness, "Select", select);
    harness.step();
    let is_selected = |p: [u8; 4]| p[0] > 180 && p[1] > 100 && p[2] < 60;
    let inside = glam::Vec3::new(-0.1, -0.3, z);
    let other = screen_pos(&harness, glam::Vec3::new(-0.3, 0.25, z));
    let at = screen_pos(&harness, inside);
    assert!(is_selected(pixel_at(&mut harness, at)));

    let delta = glam::Mat4::from_translation(glam::Vec3::new(0.3, 0.0, 0.0));
    for _ in 0..3 {
        harness
            .state_mut()
            .frame_actions
            .push(ToolAction::Preview(Edit::MoveSelection {
                delta,
                soft: None,
            }));
        harness.step();
    }
    let moved = screen_pos(&harness, delta.transform_point3(inside));
    let p = pixel_at(&mut harness, moved);
    assert!(is_selected(p), "moved and selected: {p:?}");
    // The face beside it stretches, unselected.
    let p = pixel_at(&mut harness, other);
    assert!(is_red(p), "{p:?}");
}

/// Faces tinted ([`gw_plugin_api::EditorContext::tint_faces`]) are drawn in the
/// color beside the selection's highlight, hidden ones not at all, and
/// follow a preview.
#[test]
fn tinted_faces_show_beside_the_selected_ones() {
    let mut harness = or_skip!(harness());
    select_in_yellow(&mut harness);
    let z = harness.state().camera.eye().z * 0.5;
    let mut layer = harness
        .state()
        .mesh_layer("quad.glb", red_quad(-1.2, 0.0, -1.2, 1.2, z));
    layer.transform = gw_core::Trs::IDENTITY;
    harness
        .state_mut()
        .import_mesh_layer("quad.glb".into(), layer);
    harness.step();
    let select = Edit::SelectFaces {
        faces: every_primitive(&harness, &[0b01]),
        mode: SelectionMode::Set,
    };
    make_edit(&mut harness, "Select", select);
    harness.step();

    let faces = every_primitive(&harness, &[0b10]);
    let tint = Arc::new(gw_plugin_api::FaceTint::new(faces.clone(), glam::Vec3::Z));
    let show = |harness: &mut Harness<'_, GausswerkApp>, preview: Option<Edit>| {
        for _ in 0..3 {
            let actions = &mut harness.state_mut().frame_actions;
            actions.push(ToolAction::TintFaces(tint.clone()));
            actions.extend(preview.clone().map(ToolAction::Preview));
            harness.step();
        }
    };
    let is_selected = |p: [u8; 4]| p[0] > 180 && p[1] > 100 && p[2] < 60;
    let is_blue = |p: [u8; 4]| p[2] > 150 && p[2] > p[0];
    let selected = screen_pos(&harness, glam::Vec3::new(-0.1, -0.3, z));
    let marked = screen_pos(&harness, glam::Vec3::new(-0.7, 0.25, z));
    show(&mut harness, None);
    let (a, b) = (
        pixel_at(&mut harness, selected),
        pixel_at(&mut harness, marked),
    );
    assert!(is_selected(a) && is_blue(b), "{a:?} {b:?}");

    // The selected face dragged off: the other stretches after it, still
    // tinted.
    let delta = glam::Mat4::from_translation(glam::Vec3::new(0.3, 0.0, 0.0));
    show(
        &mut harness,
        Some(Edit::MoveSelection { delta, soft: None }),
    );
    let p = pixel_at(&mut harness, marked);
    assert!(is_blue(p), "previewed: {p:?}");

    // Hidden: what's behind shows, not the tint.
    let hide = Edit::SetFaceStates {
        faces,
        change: gw_core::StateChange::Hide,
    };
    make_edit(&mut harness, "Hide", hide);
    show(&mut harness, None);
    let p = pixel_at(&mut harness, marked);
    assert!(!is_blue(p), "hidden: {p:?}");
}

/// Meshes a real splat scene and saves matching views of the splats and the
/// (lit) mesh:
/// `GAUSSWERK_TEST_SPLATS=scene.spz GAUSSWERK_TEST_SHOTS=<dir> cargo test --release -p gausswerk -- --ignored real_splats_to_mesh --nocapture`.
/// Optional: `GAUSSWERK_TEST_RES` (cells, 256), `GAUSSWERK_TEST_MODE` (object / open),
/// `GAUSSWERK_TEST_FIT` (1 fits), `GAUSSWERK_TEST_SIMPLIFY` (cells, 0.3),
/// `GAUSSWERK_TEST_ZOOM` (camera distance factor, 1), `GAUSSWERK_TEST_PITCH` (radians).
#[test]
#[ignore = "needs GAUSSWERK_TEST_SPLATS"]
fn real_splats_to_mesh() {
    let path = scene_var!("GAUSSWERK_TEST_SPLATS");
    let imported = gw_io::read_any(&path, &std::fs::read(&path).unwrap()).unwrap();
    let mut harness = or_skip!(harness_with(imported.cloud));
    {
        let camera = &mut harness.state_mut().camera;
        camera.distance *= scene_number("GAUSSWERK_TEST_ZOOM", 1.0);
        camera.pitch = scene_number("GAUSSWERK_TEST_PITCH", 0.0);
    }
    let views = [0.0f32, 1.6, std::f32::consts::PI];
    let shoot = |harness: &mut Harness<'_, GausswerkApp>, what: &str| {
        for (k, yaw) in views.iter().enumerate() {
            harness.state_mut().camera.yaw = *yaw;
            harness.step();
            shot(harness, &format!("real_{k}_{what}"));
        }
    };
    shoot(&mut harness, "splats");

    let settings = gw_op_meshing::MeshSettings {
        cells: gw_op_meshing::Cells::Count(scene_number("GAUSSWERK_TEST_RES", 256.0) as usize),
        fit: scene_number("GAUSSWERK_TEST_FIT", 0.0) != 0.0,
        simplify: gw_op_meshing::Width::Cells(scene_number("GAUSSWERK_TEST_SIMPLIFY", 0.3)),
        ..Default::default()
    };
    let empty = match std::env::var("GAUSSWERK_TEST_MODE").as_deref() {
        Ok("open") => gw_op_meshing::EmptySpace::Off,
        _ => gw_op_meshing::EmptySpace::Outside,
    };
    let t = std::time::Instant::now();
    let source = gw_op_meshing::MeshSource::gather(doc(&harness)).unwrap();
    let mesh = source
        .mesh(
            &settings,
            empty,
            gw_core::progress::Progress::default().span(0.0, 1.0),
        )
        .unwrap()
        .unwrap();
    eprintln!(
        "{:.2?}: {} triangles, grid {:?}, cell {:.5}",
        t.elapsed(),
        mesh.indices.len() / 3,
        mesh.grid,
        mesh.cell
    );
    let material = gw_core::mesh::Material {
        roughness: 0.9,
        double_sided: true,
        ..Default::default()
    };
    let mut primitive =
        gw_core::mesh::Primitive::new(mesh.positions, None, mesh.indices, material.into());
    primitive.colors = Some(mesh.colors);
    let scene = gw_core::mesh::MeshScene::single(gw_core::mesh::Mesh::new("m", vec![primitive]));
    let mesh = Edit::Batch(vec![
        Edit::AddLayer {
            name: "Mesh".into(),
            content: NewLayer::Mesh(scene),
            settings: Vec::new(),
            select: false,
        },
        Edit::ChangeLayer {
            layer: 0,
            change: LayerChange::Visible(false),
        },
    ]);
    make_edit(&mut harness, "Mesh", mesh);
    light(harness.state_mut(), |l| l.sun = true);
    harness.step();
    shoot(&mut harness, "mesh");
}

#[test]
fn baked_meshes_are_shaded_by_the_scene_splats() {
    // A gray floor under a roof of splats: baked, the floor is darker under
    // the roof, which takes much of the sky from it, than off to the side.
    let mut roof = SplatCloud::with_capacity(0, 0);
    let mut harness = or_skip!(harness_with(roof.clone()));
    // The scene's up, which the layer below is turned to.
    let up_frame = harness.state().camera.up.to_y_up().inverse();
    for i in 0..=40 {
        for j in 0..=40 {
            let p = glam::Vec3::new(-1.0 + i as f32 * 0.05, 0.5, -1.0 + j as f32 * 0.05);
            roof.positions.push((up_frame * p).to_array());
            roof.scales.push([0.05f32.ln(), 0.01f32.ln(), 0.05f32.ln()]);
            let q = up_frame;
            roof.rotations.push([q.w, q.x, q.y, q.z]);
            roof.opacities.push(5.0);
            roof.sh_dc.push([0.0; 3]);
        }
    }
    let gray = gw_core::mesh::Material {
        roughness: 1.0,
        ..Default::default()
    };
    let p = gw_core::mesh::Primitive::new(
        vec![
            [-3.0, 0.0, 3.0],
            [3.0, 0.0, 3.0],
            [3.0, 0.0, -3.0],
            [-3.0, 0.0, -3.0],
        ],
        None,
        vec![0, 1, 2, 0, 2, 3],
        Arc::new(gray),
    );
    let floor = gw_core::mesh::MeshScene::single(gw_core::mesh::Mesh::new("floor", vec![p]));
    let layer = harness.state().mesh_layer("floor.glb", floor);
    harness
        .state_mut()
        .set_document("roof.ply".into(), Document::new(roof, "roof"));
    harness
        .state_mut()
        .import_mesh_layer("floor.glb".into(), layer);
    light(harness.state_mut(), |l| l.contact_shadows = true);
    harness.step();

    let request = gw_plugin_api::BakeRequest::new(1, 0.05);
    harness.state_mut().frame_actions.push(ToolAction::BakeMesh(
        request,
        None,
        JobHandle::default(),
    ));
    finish_job(&mut harness);
    finish_job(&mut harness);
    let d = doc(&harness);
    assert_eq!(d.layers().len(), 3);
    let baked = d.layer_indices(2);
    // The green of the baked splat nearest `p` (in the floor's frame).
    let green = |p: glam::Vec3| {
        let p = up_frame * p;
        let splats = d.splats();
        let i = baked
            .iter()
            .min_by(|&&a, &&b| {
                let d = |i: u32| glam::Vec3::from(splats.positions[i as usize]).distance(p);
                d(a).total_cmp(&d(b))
            })
            .unwrap();
        splats.sh_dc[*i as usize][1]
    };
    let (under, aside) = (
        green(glam::Vec3::ZERO),
        green(glam::Vec3::new(2.7, 0.0, 2.7)),
    );
    assert!(under < aside - 0.3, "under the roof {under}, aside {aside}");
}

/// A mesh file's splats come in as splat layers beside its mesh layer,
/// stood upright and placed as its meshes are, in one undo step; one with
/// a shear has it baked in. Opened, they're the scene.
#[test]
fn a_mesh_files_splats_open_and_import_as_layers() {
    use glam::Mat4;
    use gw_core::mesh::{MeshFile, PlacedSplats};
    let mut harness = or_skip!(harness_with(grid_cloud()));
    let app = harness.state_mut();
    assert_eq!(app.up_axis(), UpAxis::NegY);
    let shear = Mat4::from_scale(Vec3::new(1.0, 3.0, 1.0)) * Mat4::from_rotation_z(0.5);
    let placed = |name: &str, transform| PlacedSplats {
        name: name.into(),
        transform,
        cloud: splat_sphere(0.1, 50),
    };
    let file = MeshFile {
        splats: vec![
            placed("moved", Mat4::from_translation(Vec3::X)),
            placed("", shear),
        ],
        ..MeshFile::new(red_quad(-0.1, 0.1, -0.1, 0.1, 0.0))
    };
    app.load_mesh_file("scene.glb".into(), file.clone(), true);
    let d = doc(&harness);
    let names: Vec<&str> = d.layers().iter().map(|l| l.name.as_str()).collect();
    assert_eq!(names[1..], ["scene", "moved", "scene"]);
    let upright = UpAxis::NegY.to_y_up().inverse();
    let [mesh, moved, sheared] = [1, 2, 3].map(|l| d.layers()[l].transform);
    // q and -q are the same rotation.
    let upright_is = |q: glam::Quat| q.dot(upright).abs() > 1.0 - 1e-6;
    assert!(upright_is(mesh.rotation) && upright_is(moved.rotation));
    assert!(moved.translation.abs_diff_eq(upright * Vec3::X, 1e-6));
    assert!(upright_is(sheared.rotation) && sheared.scale == Vec3::ONE);
    let sphere = splat_sphere(0.1, 50);
    let baked: Vec<Vec3> = (0..d.splats().len())
        .filter(|&i| d.layer_of()[i] == 3)
        .map(|i| Vec3::from(d.splats().positions[i]))
        .collect();
    let first = shear.transform_point3(sphere.positions[0].into());
    assert!(
        baked.iter().any(|p| p.abs_diff_eq(first, 1e-5)),
        "the shear is in the splats"
    );
    harness.state_mut().undo_document();
    assert_eq!(
        doc(&harness).layers().iter().filter(|l| !l.removed).count(),
        1
    );

    harness
        .state_mut()
        .load_mesh_file("scene.glb".into(), file, false);
    let d = doc(&harness);
    assert_eq!(d.layers().len(), 3);
    assert_eq!(d.splats().len(), 100);
    assert!(d.layers()[0].mesh_scene().is_some());
}

/// File → Export scene as → glTF scene: the visible mesh and splat layers,
/// each placed by its transform, open again as the layers they were.
#[test]
fn a_scene_exported_as_gltf_opens_as_its_layers() {
    use glam::{Mat4, Quat};
    use gw_core::mesh::{MeshFile, PlacedSplats};
    use gw_plugin_api::{Scene, SceneCamera};
    let mut harness = or_skip!(harness_with(grid_cloud()));
    let app = harness.state_mut();
    assert_eq!(app.up_axis(), UpAxis::NegY);
    let turned = Mat4::from_scale_rotation_translation(
        Vec3::splat(2.0),
        Quat::from_rotation_y(0.5),
        Vec3::X,
    );
    let file = MeshFile {
        splats: vec![PlacedSplats {
            name: "turned".into(),
            transform: turned,
            cloud: splat_sphere(0.1, 50),
        }],
        ..MeshFile::new(red_quad(-0.1, 0.1, -0.1, 0.1, 0.0))
    };
    app.load_mesh_file("scene.glb".into(), file, true);
    let d = doc(&harness);
    // Per splat layer: its name, transform and splats; and the mesh's bounds.
    let splat_layers = |d: &Document| -> Vec<(String, gw_core::Trs, usize)> {
        (0..d.layers().len())
            .filter(|&i| d.layers()[i].mesh_scene().is_none())
            .map(|i| {
                let layer = &d.layers()[i];
                (
                    layer.name.clone(),
                    layer.transform,
                    d.layer_indices(i).len(),
                )
            })
            .collect()
    };
    let mesh_bounds = |d: &Document| {
        (0..d.layers().len())
            .find_map(|i| d.layers()[i].mesh_scene()?.bounds(d.layer_matrix(i)))
            .unwrap()
    };
    let (layers, bounds) = (splat_layers(d), mesh_bounds(d));

    let format = super::super::plugins::registry()
        .project_formats()
        .iter()
        .find(|f| f.name() == "glTF scene (.glb)")
        .expect("the File Formats plugin registers it")
        .clone();
    let scene = Scene {
        document: harness.state().session.share().unwrap(),
        camera: Some(SceneCamera {
            target: Vec3::ZERO,
            yaw: 0.0,
            pitch: 0.0,
            distance: 1.0,
            fov_y: 1.0,
            orthographic: false,
            fly_speed: 1.0,
        }),
        view: None,
        left_out: Vec::new(),
    };
    let mut glb = std::io::Cursor::new(Vec::new());
    format.write(&scene, &mut glb).unwrap();
    let file = gw_io::mesh::gltf::read_gltf_file(glb.get_ref(), &gw_io::mesh::no_files).unwrap();
    harness
        .state_mut()
        .load_mesh_file("export.glb".into(), file, false);

    let d = doc(&harness);
    let back = splat_layers(d);
    assert_eq!(back.len(), layers.len());
    for ((name, trs, count), (name_back, trs_back, count_back)) in layers.iter().zip(&back) {
        assert_eq!((name, count), (name_back, count_back));
        assert!(
            trs.matrix().abs_diff_eq(trs_back.matrix(), 1e-5),
            "{name}: {trs:?} came back as {trs_back:?}"
        );
    }
    let (min, max) = mesh_bounds(d);
    assert!(min.abs_diff_eq(bounds.0, 1e-5) && max.abs_diff_eq(bounds.1, 1e-5));
}
