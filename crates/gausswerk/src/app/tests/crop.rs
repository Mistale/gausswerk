//! Crop volumes: cutting, applying, fitting and moving them.

use gw_plugin_api::ActiveObject;

use super::*;

#[test]
fn crop_volumes_hide_cut_splats_everywhere_and_apply_deletes_them() {
    let mut harness = or_skip!(harness());
    let all_lit = lit_pixels(&mut harness);
    // Crop (C) adds a box around the layer and makes it the active object,
    // listed under its layer, with its Volume section; the tool stays.
    key(&mut harness, Key::C, Modifiers::NONE);
    harness.step();
    harness.step();
    let crop = doc(&harness).layers()[0].crop.clone().expect("a crop");
    assert_eq!(
        harness.state().session.shared.active_object,
        Some(ActiveObject::CropVolume {
            layer: 0,
            volume: 0
        })
    );
    assert_eq!(
        harness.state_mut().active_tool_name().as_deref(),
        Some("Box Select")
    );
    // Its row under the layer, and its header under the outliner.
    assert_eq!(harness.query_all_by_label_contains("Crop box").count(), 2);
    harness.get_by_label("Volume");
    // Around the whole grid: nothing cut yet.
    assert_eq!(gw_core::layer::flatten(doc(&harness)).len(), 10_000);

    // Drag the +X face's dot to the middle: the half with x > 0 is cut. The
    // press is the handle's, not Box Select's.
    let face = crop.volumes[0]
        .volume
        .matrix()
        .transform_point3(glam::Vec3::X);
    let middle = glam::Vec3::new(0.0, face.y, face.z);
    let (from, to) = (screen_pos(&harness, face), screen_pos(&harness, middle));
    drag(&mut harness, from, to);
    harness.step();
    assert_eq!(selected(&harness), 0);
    let crop = doc(&harness).layers()[0]
        .crop
        .clone()
        .expect("still a crop");
    assert!(crop.keeps(glam::Vec3::new(-0.5, 0.0, 0.0)));
    assert!(!crop.keeps(glam::Vec3::new(0.5, 0.0, 0.0)));
    let kept = gw_core::layer::flatten(doc(&harness)).len();
    assert!((4500..=5500).contains(&kept), "export keeps {kept}");
    shot(&mut harness, "crop_volume");

    // Drawn: about half the pixels.
    let lit = lit_pixels(&mut harness);
    assert!(
        lit * 10 > all_lit * 4 && lit * 10 < all_lit * 6,
        "{lit} of {all_lit} lit"
    );
    // Select all (CPU) and a box over the whole view (GPU) both skip the cut.
    key(&mut harness, Key::A, Modifiers::COMMAND);
    harness.step();
    assert_eq!(selected(&harness), kept);
    key(&mut harness, Key::Escape, Modifiers::NONE);
    let boxed = box_select_view(&mut harness);
    assert!(boxed.abs_diff(kept) < 100, "box selected {boxed} of {kept}");
    // Picking (focus) finds nothing on the cut half.
    let cut = screen_pos(&harness, glam::Vec3::new(0.5, 0.2, 0.0));
    click_with(&mut harness, PointerButton::Primary, cut, Modifiers::ALT);
    assert!(
        harness.state().toasts.status.contains("Nothing solid"),
        "{}",
        harness.state().toasts.status
    );

    // Its eye turns it off without losing it.
    harness.get_by_label("On").click();
    harness.step();
    assert_eq!(gw_core::layer::flatten(doc(&harness)).len(), 10_000);
    harness.get_by_label("On").click();
    harness.step();
    assert_eq!(gw_core::layer::flatten(doc(&harness)).len(), kept);

    // Selecting handed the active object back to the layer: the volume's
    // row picks it again. Apply this volume, in its ⋯: the cut splats are
    // deleted, the volume is gone and its layer is the active object; undo
    // restores both.
    harness.get_by_label_contains("Crop box").click();
    harness.run_steps(2);
    open_layer_menu(&mut harness);
    harness.get_by_label("Apply this volume").click();
    harness.step();
    harness.step();
    let d = doc(&harness);
    assert!(d.layers()[0].crop.is_none());
    assert_eq!(d.live_count(), kept);
    assert!(matches!(
        harness.state().session.shared.active_object,
        None | Some(ActiveObject::Layer(0))
    ));
    let deleted = gw_plugin_kit::widgets::format_count(10_000 - kept);
    harness.get_by_label_contains(&format!("Deleted {deleted} splats"));
    key(&mut harness, Key::Z, Modifiers::COMMAND);
    harness.step();
    let d = doc(&harness);
    assert!(d.layers()[0].crop.is_some());
    assert_eq!(d.live_count(), 10_000);

    a_second_volume_cuts_a_hole(&mut harness, kept, lit);
}

/// Crop fitted to the selection clears it, so Move's gizmo then moves the
/// new volume, not the splats; the volume has no gizmo of its own.
#[test]
fn crop_uses_up_the_selection_and_move_moves_the_volume() {
    let mut harness = or_skip!(harness());
    key(&mut harness, Key::A, Modifiers::COMMAND);
    harness.step();
    assert_eq!(selected(&harness), 10_000);
    key(&mut harness, Key::C, Modifiers::NONE);
    harness.run_steps(2);
    assert_eq!(selected(&harness), 0);
    assert_eq!(
        harness.state().session.history().undo_name(),
        Some("Add Crop Volume")
    );

    key(&mut harness, Key::W, Modifiers::NONE);
    harness.run_steps(2);
    let before = doc(&harness).layers()[0]
        .crop
        .clone()
        .expect("a crop")
        .volumes[0]
        .volume;
    let placed = doc(&harness).layers()[0].transform.matrix();
    let center = placed.transform_point3(before.translation);
    let at = screen_pos(&harness, center);
    let up = (screen_pos(&harness, center + glam::Vec3::Y * 0.1) - at).normalized();
    // Mid-drag, the volume's outline and dots follow the gizmo.
    let press = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    harness.event(egui::Event::PointerMoved(at + up * 50.0));
    harness.step();
    harness.event(press(at + up * 50.0, true));
    harness.step();
    for k in 1..=4 {
        harness.event(egui::Event::PointerMoved(
            at + up * (50.0 + 15.0 * k as f32),
        ));
        harness.step();
    }
    shot(&mut harness, "crop_volume_moving");
    harness.event(press(at + up * 110.0, false));
    settle(&mut harness);
    shot(&mut harness, "crop_volume_moved");
    let after = doc(&harness).layers()[0]
        .crop
        .clone()
        .expect("a crop")
        .volumes[0]
        .volume;
    let moved = after.translation - before.translation;
    assert!(
        moved.y > 0.05 && moved.x.abs() < 1e-4 && moved.z.abs() < 1e-4,
        "expected a move along +Y: {moved}"
    );
    assert!(after.scale.abs_diff_eq(before.scale, 1e-4));
    assert_eq!(
        harness.state().session.history().undo_name(),
        Some("Move Crop Volume")
    );
    assert_eq!(doc(&harness).live_count(), 10_000);

    // Selecting splats lets go of the volume, for its layer: Move then
    // moves the selection, and the volume's handles go.
    key(&mut harness, Key::A, Modifiers::COMMAND);
    harness.step();
    assert_eq!(
        harness.state().session.shared.active_object,
        Some(ActiveObject::Layer(0))
    );
    // Picking the volume selects it instead of the splats; undo brings
    // them back, and lets go of it again.
    harness.get_by_label_contains("Crop box").click();
    harness.run_steps(2);
    assert_eq!(
        harness.state().session.shared.active_object,
        Some(ActiveObject::CropVolume {
            layer: 0,
            volume: 0
        })
    );
    assert_eq!(selected(&harness), 0, "picking it clears the selection");
    key(&mut harness, Key::Z, Modifiers::COMMAND);
    harness.step();
    assert!(selected(&harness) > 0);
    assert_eq!(
        harness.state().session.shared.active_object,
        Some(ActiveObject::Layer(0))
    );
    // So does selecting nothing.
    harness.step();
    harness.get_by_label_contains("Crop box").click();
    harness.run_steps(2);
    key(&mut harness, Key::A, Modifiers::COMMAND | Modifiers::SHIFT);
    harness.step();
    assert_eq!(
        harness.state().session.shared.active_object,
        Some(ActiveObject::Layer(0))
    );
}

/// A cutting volume added around the selection clears it before it cuts:
/// changing the volume later shows nothing selected. Fit to selection, in
/// a volume's menu in the outliner, leaves the selection and the active
/// layer be.
#[test]
fn a_cut_volume_fits_from_its_menu_and_hides_no_selection() {
    let mut harness = or_skip!(harness());
    let select_box = |harness: &mut Harness<'_, GausswerkApp>, lo: f32, hi: f32| {
        let a = screen_pos(harness, glam::Vec3::new(lo, lo, 0.0));
        let b = screen_pos(harness, glam::Vec3::new(hi, hi, 0.0));
        drag(harness, a, b);
        settle(harness);
        selected(harness)
    };
    // A box keeping the layer, then a cut around a patch in the middle.
    key(&mut harness, Key::C, Modifiers::NONE);
    harness.run_steps(2);
    assert!(select_box(&mut harness, -0.3, 0.3) > 0);
    key(&mut harness, Key::C, Modifiers::NONE);
    harness.run_steps(2);
    assert_eq!(selected(&harness), 0);
    assert_eq!(
        harness.state().session.shared.active_object,
        Some(ActiveObject::CropVolume {
            layer: 0,
            volume: 1
        })
    );
    // As a sphere it cuts less: the corners it gives back aren't selected.
    harness.get_by_label("Sphere").click();
    harness.run_steps(2);
    assert_eq!(selected(&harness), 0);

    // Splats selected in a corner; the keeping box fits them from its
    // row's menu.
    let n = select_box(&mut harness, 0.5, 0.9);
    assert!(n > 0);
    let row = harness.get_by_label_contains("Crop box 1").rect().center();
    let right_button = |pressed| egui::Event::PointerButton {
        pos: row,
        button: PointerButton::Secondary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    harness.event(egui::Event::PointerMoved(row));
    harness.step();
    harness.event(right_button(true));
    harness.step();
    harness.event(right_button(false));
    harness.run_steps(3);
    harness.get_by_label("Fit to selection").click();
    harness.run_steps(2);
    assert_eq!(
        harness.state().session.history().undo_name(),
        Some("Fit Crop Volume")
    );
    let (lo, hi) = gw_core::crop::fit_box(doc(&harness), 0, true).expect("a selection");
    let crop = doc(&harness).layers()[0].crop.clone().expect("a crop");
    let center = crop.volumes[0].volume.translation;
    assert!(
        center.abs_diff_eq((lo + hi) * 0.5, 1e-4),
        "{center} around {lo}..{hi}"
    );
    assert_eq!(selected(&harness), n, "the selection stays");
    assert_eq!(
        harness.state().session.shared.active_object,
        Some(ActiveObject::Layer(0))
    );
}

/// In a levelled scene, a new volume is square to the scene's axes, not to the
/// tilted capture's own, and so is one fitted to the selection; a second one
/// follows the first.
#[test]
fn volumes_are_square_to_the_scene_once_its_levelled() {
    let mut harness = or_skip!(harness());
    let floor = glam::Vec3::new(0.3, 1.0, 0.2).normalize();
    let scene_move =
        gw_core::scene_setup::SceneMove::level(floor, glam::Vec3::ZERO, glam::Vec3::Y, false);
    make_edit(&mut harness, "Level", Edit::MoveScene { scene_move });
    harness.run_steps(2);
    let tilts = |harness: &Harness<'_, GausswerkApp>| -> Vec<f32> {
        let layer = &doc(harness).layers()[0];
        let volumes = &layer.crop.as_ref().expect("a crop").volumes;
        let turned = |v: &gw_core::crop::CropVolume| layer.transform.rotation * v.volume.rotation;
        volumes
            .iter()
            .map(|v| turned(v).angle_between(glam::Quat::IDENTITY))
            .collect()
    };
    let square = |tilts: &[f32]| tilts.iter().all(|t| *t < 1e-2);
    for count in 1..=2 {
        key(&mut harness, Key::C, Modifiers::NONE);
        harness.run_steps(2);
        let tilts = tilts(&harness);
        assert!(tilts.len() == count && square(&tilts), "{tilts:?}");
    }
    key(&mut harness, Key::A, Modifiers::COMMAND);
    harness.step();
    key(&mut harness, Key::C, Modifiers::NONE);
    harness.run_steps(2);
    let tilts = tilts(&harness);
    assert!(tilts.len() == 3 && square(&tilts), "{tilts:?}");
}

/// While a volume is active, what the crop cuts away shows as ghosts, unless
/// that's turned off in its section; with the layer active it's gone.
#[test]
fn the_cut_part_shows_while_a_volume_is_active() {
    let mut harness = or_skip!(harness());
    // Brightness of a patch in the half that will be cut, clear of the
    // volume's outline.
    let patch = |harness: &mut Harness<'_, GausswerkApp>| -> u64 {
        harness.run_steps(2);
        let ppp = harness.ctx.pixels_per_point();
        let a = screen_pos(harness, glam::Vec3::new(0.3, 0.3, 0.0)) * ppp;
        let b = screen_pos(harness, glam::Vec3::new(0.7, 0.7, 0.0)) * ppp;
        let patch = egui::Rect::from_two_pos(a, b);
        let image = harness.render().expect("render");
        image
            .enumerate_pixels()
            .filter(|&(x, y, _)| patch.contains(egui::pos2(x as f32, y as f32)))
            .map(|(_, _, p)| p.0[..3].iter().map(|&c| u64::from(c)).sum::<u64>())
            .sum()
    };
    let whole = patch(&mut harness);
    key(&mut harness, Key::C, Modifiers::NONE);
    harness.run_steps(2);
    let mut crop = doc(&harness).layers()[0].crop.clone().expect("a crop");
    let volume = &mut crop.volumes[0].volume;
    volume.scale.x *= 0.5;
    volume.translation.x -= volume.scale.x;
    let change = gw_core::LayerChange::Crop(Some(crop));
    (harness.state_mut()).edit("Crop", Edit::ChangeLayer { layer: 0, change });
    let ghosts = patch(&mut harness);
    harness.get_by_label("Show the cut part").click();
    let cut = patch(&mut harness);
    assert!(
        cut < ghosts && ghosts < whole,
        "cut {cut}, ghosts {ghosts}, whole {whole}"
    );
    harness.get_by_label("Show the cut part").click();
    assert_eq!(patch(&mut harness), ghosts);
    (harness.state_mut()).set_active_object(ActiveObject::Layer(0));
    assert_eq!(patch(&mut harness), cut);
}

/// A mesh layer's faces are cut along a volume's sides: where they're drawn,
/// during a drag of it too, clicked, and once the crop is applied.
#[test]
fn a_mesh_layer_is_cropped_along_its_volumes() {
    let mut harness = or_skip!(harness());
    // Two triangles, in front of the whole grid.
    let z = harness.state().camera.eye().z * 0.25;
    let mut layer = harness
        .state()
        .mesh_layer("quad.glb", red_quad(-1.2, 1.2, -1.2, 1.2, z));
    layer.transform = gw_core::Trs::IDENTITY;
    (harness.state_mut()).import_mesh_layer("quad.glb".into(), layer);
    harness.step();
    key(&mut harness, Key::C, Modifiers::NONE);
    harness.run_steps(2);
    let object = ActiveObject::CropVolume {
        layer: 1,
        volume: 0,
    };
    assert_eq!(harness.state().session.shared.active_object, Some(object));
    let at = |harness: &Harness<'_, GausswerkApp>, x: f32| {
        screen_pos(harness, glam::Vec3::new(x, 0.3, z))
    };
    let red = |harness: &mut Harness<'_, GausswerkApp>| {
        [-0.3, 0.05, 0.4].map(|x| {
            let at = at(harness, x);
            is_red(pixel_at(harness, at))
        })
    };
    assert_eq!(red(&mut harness), [true; 3], "fitted: nothing cut");
    assert_eq!(
        doc(&harness).faces_cut(1, doc(&harness).layers()[1].crop.as_ref().unwrap()),
        0
    );

    // A preview shows the cut, and leaves the document as it is.
    let mut crop = doc(&harness).layers()[1].crop.clone().expect("a crop");
    let whole = crop.clone();
    let volume = &mut crop.volumes[0].volume;
    volume.translation.x -= 1.0;
    let change = gw_core::LayerChange::Crop(Some(crop.clone()));
    let crop_it = Edit::ChangeLayer { layer: 1, change };
    (harness.state_mut()).edit("Crop", crop_it);
    harness.run_steps(2);
    shot(&mut harness, "mesh_crop");
    let side = crop.volumes[0]
        .volume
        .matrix()
        .transform_point3(glam::Vec3::X)
        .x;
    assert!((0.15..0.25).contains(&side), "{side}");
    assert_eq!(red(&mut harness), [true, true, false]);
    let scene = doc(&harness).scene_as_shown(1).unwrap().stats().triangles;
    assert!(scene > 2, "cut, not dropped: {scene}");
    assert_eq!(
        doc(&harness).layers()[1]
            .mesh_scene()
            .unwrap()
            .stats()
            .triangles,
        2
    );

    // Dragging its +X dot back out shows it before the button is let go.
    let dot = |harness: &Harness<'_, GausswerkApp>, x: f32| {
        let v = &crop.volumes[0].volume;
        screen_pos(
            harness,
            glam::Vec3::new(x, v.translation.y, v.translation.z),
        )
    };
    let press = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    let (from, to) = (dot(&harness, side), dot(&harness, side + 0.5));
    harness.event(egui::Event::PointerMoved(from));
    harness.step();
    harness.event(press(from, true));
    harness.step();
    harness.event(egui::Event::PointerMoved(to));
    harness.run_steps(2);
    assert_eq!(red(&mut harness), [true; 3], "as dragged");
    assert_eq!(doc(&harness).layers()[1].crop, Some(crop.clone()));
    harness.event(egui::Event::PointerMoved(from));
    harness.step();
    harness.event(press(from, false));
    harness.run_steps(2);
    assert_eq!(red(&mut harness), [true, true, false]);

    // A click where it's cut goes to the splats behind; where it isn't,
    // selects its faces.
    let click = |harness: &mut Harness<'_, GausswerkApp>, x: f32| {
        let at = at(harness, x);
        click_with(harness, PointerButton::Primary, at, Modifiers::NONE);
        settle(harness);
        harness.step();
        (
            selected(harness),
            harness.state().session.shared.face_counts.selected,
        )
    };
    assert_eq!(click(&mut harness, 0.4).1, 0);
    assert!(click(&mut harness, 0.05).1 > 0);
    shot(&mut harness, "mesh_crop_selected");

    harness.get_by_label_contains("Crop box").click();
    harness.run_steps(2);
    open_layer_menu(&mut harness);
    harness.get_by_label("Apply this volume").click();
    harness.run_steps(2);
    harness.get_by_label_contains("Cut 2 faces");
    let layer = &doc(&harness).layers()[1];
    assert!(layer.crop.is_none());
    assert_eq!(layer.mesh_scene().unwrap().stats().triangles, scene);
    assert_eq!(red(&mut harness), [true, true, false]);
    key(&mut harness, Key::Z, Modifiers::COMMAND);
    harness.run_steps(2);
    let layer = &doc(&harness).layers()[1];
    assert_eq!(layer.mesh_scene().unwrap().stats().triangles, 2);
    assert_ne!(layer.crop, Some(whole));
}

/// A cropped mesh layer of several nodes unfolds to its volumes and its nodes.
#[test]
fn a_cropped_mesh_layers_row_has_its_volumes_and_nodes() {
    let mut harness = or_skip!(harness());
    let mut scene = red_quad(-1.2, -0.2, -0.5, 0.5, 0.5);
    scene.append(
        &red_quad(0.2, 1.2, -0.5, 0.5, 0.5),
        glam::Mat4::IDENTITY,
        glam::Mat3::IDENTITY,
        1.0,
    );
    scene.nodes[0].name = "left".into();
    scene.nodes[1].name = "right".into();
    let layer = harness.state().mesh_layer("pair.glb", scene);
    (harness.state_mut()).import_mesh_layer("pair.glb".into(), layer);
    harness.step();
    // Two volumes, as many as there are nodes.
    for _ in 0..2 {
        key(&mut harness, Key::C, Modifiers::NONE);
        harness.run_steps(10);
    }
    let rows = [
        "Crop box 1",
        "Cut box 2",
        "left 2 triangles",
        "right 2 triangles",
    ];
    for row in rows {
        assert!(
            harness.query_all_by_label_contains(row).count() > 0,
            "{row}"
        );
    }
    harness.get_by_label("right 2 triangles").click();
    harness.run_steps(2);
    assert_eq!(
        harness.state().session.shared.active_object,
        Some(ActiveObject::Node { layer: 1, node: 1 })
    );
}

/// Box-selects over the whole view; returns how many splats are selected.
fn box_select_view(harness: &mut Harness<'_, GausswerkApp>) -> usize {
    let view = harness.state().viewport.rect;
    drag(
        harness,
        view.left_top() + egui::vec2(5.0, 5.0),
        view.right_bottom() - egui::vec2(5.0, 5.0),
    );
    settle(harness);
    selected(harness)
}

/// For the crop test, after a box keeping `kept` splats, drawn as `lit`
/// pixels: a second volume, with nothing selected, half the size of the
/// box, in its middle, cutting. As a sphere, the kept half loses about π/16
/// of itself. Removing it deletes nothing.
fn a_second_volume_cuts_a_hole(harness: &mut Harness<'_, GausswerkApp>, kept: usize, lit: usize) {
    key(harness, Key::A, Modifiers::COMMAND | Modifiers::SHIFT);
    harness.step();
    key(harness, Key::C, Modifiers::NONE);
    harness.step();
    harness.step();
    harness.get_by_label("Sphere").click();
    harness.step();
    harness.step();
    let crop = doc(harness).layers()[0].crop.clone().expect("a crop");
    assert_eq!(crop.volumes.len(), 2);
    assert!(crop.volumes[1].cut && crop.volumes[1].shape == gw_core::crop::CropShape::Sphere);
    assert_eq!(
        harness.query_all_by_label_contains("Cut sphere 2").count(),
        2
    );
    let holed = gw_core::layer::flatten(doc(harness)).len();
    let expected = kept as f32 * (1.0 - std::f32::consts::PI / 16.0);
    assert!(
        (holed as f32 - expected).abs() < 200.0,
        "export keeps {holed}, about {expected} expected"
    );
    // The GPU agrees: drawn pixels and a box selection over the view.
    let lit_holed = lit_pixels(harness);
    let ratio = lit_holed as f32 / lit as f32;
    assert!((0.7..0.9).contains(&ratio), "{lit_holed} of {lit} lit");
    let boxed = box_select_view(harness);
    assert!(
        boxed.abs_diff(holed) < 100,
        "box selected {boxed} of {holed}"
    );

    // Applied alone, the sphere deletes what it cuts and goes; the box
    // stays, and cuts what it did. (The box selection handed the active
    // object back to the layer: its row picks it again.)
    harness.get_by_label_contains("Cut sphere 2").click();
    harness.run_steps(2);
    open_layer_menu(harness);
    harness.get_by_label("Apply this volume").click();
    harness.run_steps(2);
    let d = doc(harness);
    let crop = d.layers()[0].crop.clone().expect("the box stays");
    assert_eq!(crop.volumes.len(), 1);
    assert!(!crop.volumes[0].cut && crop.volumes[0].enabled);
    assert_eq!(d.live_count(), 10_000 - (kept - holed));
    assert_eq!(gw_core::layer::flatten(d).len(), holed);
    key(harness, Key::Z, Modifiers::COMMAND);
    harness.step();
    harness.get_by_label_contains("Cut sphere 2").click();
    harness.run_steps(2);

    open_layer_menu(harness);
    harness.get_by_label("Remove").click();
    harness.step();
    harness.step();
    let d = doc(harness);
    assert_eq!(
        d.layers()[0].crop.as_ref().map(|c| c.volumes.len()),
        Some(1)
    );
    assert_eq!(d.live_count(), 10_000);
}

/// A real scan cropped to its middle, with and without the cut part's ghosts:
/// `GAUSSWERK_TEST_PLY=scan.ply GAUSSWERK_TEST_SHOTS=dir cargo test
/// --release -p gausswerk -- --ignored real_scene_crop_ghosts`.
#[test]
#[ignore = "needs GAUSSWERK_TEST_PLY"]
fn real_scene_crop_ghosts() {
    let path = scene_var!("GAUSSWERK_TEST_PLY");
    let mut harness = or_skip!(harness_with(scene_ply(&path)));
    harness.set_size(egui::vec2(1600.0, 1000.0));
    scene_up(&mut harness);
    let (middle, radius) = framing::scene_sphere(doc(&harness), None).unwrap();
    let camera = &mut harness.state_mut().camera;
    camera.pitch = -0.4;
    camera.yaw = 0.6;
    camera.frame_sphere(middle, radius * 0.7);
    key(&mut harness, Key::C, Modifiers::NONE);
    harness.run_steps(2);
    let mut crop = doc(&harness).layers()[0].crop.clone().expect("a crop");
    crop.volumes[0].volume.scale *= 0.4;
    let change = gw_core::LayerChange::Crop(Some(crop));
    (harness.state_mut()).edit("Crop", Edit::ChangeLayer { layer: 0, change });
    harness.run_steps(3);
    shot(&mut harness, "crop_ghosts");
    (harness.state_mut().session.shared.view_settings).ghost_cut = false;
    harness.run_steps(3);
    shot(&mut harness, "crop_no_ghosts");
}
