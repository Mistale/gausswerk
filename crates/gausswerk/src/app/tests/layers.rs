//! Layers and files: duplicating, pasting, merging, hiding and locking, SH bands, importing,
//! opening, projects, unsaved changes.

use super::*;

#[test]
fn duplicate_paste_and_layer_operations() {
    let mut harness = or_skip!(harness());
    // Select the left half and duplicate it into a new layer.
    rail_pick(&mut harness, "Box Select (Q)");
    harness.step();
    let view = harness.state().viewport.rect;
    drag(
        &mut harness,
        pos2(view.left() + 5.0, view.top() + 5.0),
        pos2(view.center().x, view.bottom() - 5.0),
    );
    let half = selected(&harness);
    key(&mut harness, Key::D, Modifiers::COMMAND);
    harness.step();
    assert_eq!(doc(&harness).splats().len(), 10_000 + half);
    assert_eq!(doc(&harness).layers().len(), 2);
    assert_eq!(doc(&harness).active_layer(), 1);
    // The copies are selected, the originals not.
    assert_eq!(selected(&harness), half);
    assert!(
        doc(&harness)
            .selected_indices()
            .iter()
            .all(|&i| i >= 10_000)
    );
    shot(&mut harness, "10_duplicated");

    // Moving them leaves the originals alone.
    key(&mut harness, Key::W, Modifiers::NONE);
    harness.step();
    let center = pivot(&mut harness);
    let center = screen_pos(&harness, center);
    drag(
        &mut harness,
        center + egui::vec2(-50.0, 0.0),
        center + egui::vec2(-150.0, 0.0),
    );
    let original = grid_cloud();
    let d = doc(&harness);
    assert!((0..10_000).all(|i| d.splats().positions[i] == original.positions[i]));
    assert!(d.splats().positions[10_000][0] > original.positions[0][0] + 0.1);
    shot(&mut harness, "11_moved_duplicate");

    // Copy + paste (egui turns Ctrl+C / Ctrl+V into these events).
    harness.event(Event::Copy);
    harness.step();
    let marker = harness.state().toasts.status.clone();
    assert!(marker.starts_with("Copied"), "{marker}");
    harness.event(Event::Paste("Gausswerk selection (copied)".into()));
    harness.step();
    harness.step();
    assert_eq!(doc(&harness).layers().len(), 3);
    assert_eq!(doc(&harness).splats().len(), 10_000 + 2 * half);
    // Text that isn't ours doesn't paste splats.
    harness.event(Event::Paste("some other text".into()));
    harness.step();
    assert_eq!(doc(&harness).layers().len(), 3);

    // Delete the pasted layer from the Layers panel's menu, then merge the
    // duplicate into the base layer.
    open_layer_menu(&mut harness);
    harness.get_by_label("Delete").click();
    harness.step();
    harness.step();
    assert!(doc(&harness).layers()[2].removed);
    assert_eq!(doc(&harness).active_layer(), 1);
    open_layer_menu(&mut harness);
    harness.get_by_label("Merge into ⏵").click();
    harness.step();
    harness.step();
    let base = doc(&harness).layers()[0].name.clone();
    // The menu's entry is the last button with that name (the list has one).
    harness.get_all_by_label(&base).last().unwrap().click();
    harness.step();
    harness.step();
    let d = doc(&harness);
    assert!(d.layers()[1].removed);
    assert!(d.layer_of().iter().take(10_000 + half).all(|&l| l == 0));
    assert_eq!(gw_core::layer::flatten(d).len(), 10_000 + half);
    shot(&mut harness, "12_merged");

    // Undo everything back to the original scene.
    for _ in 0..10 {
        key(&mut harness, Key::Z, Modifiers::COMMAND);
    }
    let d = doc(&harness);
    assert_eq!(d.splats().len(), 10_000);
    assert_eq!(d.layers().len(), 1);
}

/// What becomes active elsewhere than in the outliner (by a click in the
/// viewport, say) is unfolded to and scrolled to there.
#[test]
fn the_outliner_shows_what_becomes_active() {
    let mut harness = or_skip!(harness());
    // More layers than the outliner has room for, off to the side of the
    // first one's splats.
    for k in 1..=30 {
        let mut one = grid_cloud();
        one.truncate(1);
        one.positions[0] = [9.0, k as f32, 0.0];
        harness
            .state_mut()
            .import_layer(format!("far {k}.spz"), one);
    }
    harness.run_steps(30);
    let row = |h: &Harness<'_, GausswerkApp>, name: &str| {
        let by = egui_kittest::kittest::By::new()
            .role(egui::accesskit::Role::Button)
            .label_contains(name);
        h.query(by).map(|row| row.rect())
    };
    let click_at = |h: &mut Harness<'_, GausswerkApp>, pos: Pos2| {
        h.event(Event::PointerMoved(pos));
        h.step();
        for pressed in [true, false] {
            h.event(Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            });
        }
    };
    // The active object's header is under the list, its ⋯ at the right.
    let end = |h: &Harness<'_, GausswerkApp>| {
        h.get_by_label(gw_plugin_api::icons::DOTS_THREE)
            .rect()
            .top()
    };
    let first = row(&harness, "test").expect("listed");
    assert!(
        first.top() > end(&harness),
        "the first layer is last, out of view"
    );

    let middle = screen_pos(&harness, glam::Vec3::ZERO);
    click_and_pick(&mut harness, middle, Modifiers::NONE);
    harness.run_steps(30);
    assert_eq!(doc(&harness).active_layer(), 0);
    let first = row(&harness, "test").expect("listed");
    assert!(first.bottom() <= end(&harness), "scrolled to");
    shot(&mut harness, "outliner_scrolled");

    // A row half out of view stays where it is when it's clicked, so that a
    // double click hits it twice.
    let above = row(&harness, "far 1 ").expect("listed");
    let line = first.top() - above.top();
    harness.event(Event::PointerMoved(above.center()));
    harness.step();
    harness.event(Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, 1.5 * line),
        phase: egui::TouchPhase::Move,
        modifiers: Modifiers::NONE,
    });
    harness.run_steps(30);
    let above = row(&harness, "far 1 ").expect("listed");
    assert!(
        above.top() < first.bottom() && above.bottom() > first.bottom(),
        "half out of view: {above} in a list down to {first}"
    );
    let at = egui::pos2(above.center().x, above.top() + 3.0);
    click_at(&mut harness, at);
    harness.run_steps(30);
    assert_eq!(doc(&harness).active_layer(), 1);
    assert_eq!(row(&harness, "far 1 "), Some(above));

    // A folded group unfolds.
    scroll_into_view(&mut harness, |h| h.get_by_label("Splats"));
    let arrow = harness.get_by_label("Splats").rect().left_center() - egui::vec2(10.0, 0.0);
    click_at(&mut harness, arrow);
    harness.run_steps(10);
    assert_eq!(row(&harness, "test"), None, "folded");
    click_and_pick(&mut harness, middle, Modifiers::NONE);
    harness.run_steps(30);
    assert_eq!(doc(&harness).active_layer(), 0);
    let first = row(&harness, "test").expect("unfolded to");
    assert!(first.bottom() <= end(&harness), "scrolled to");
}

/// A layer is outlined for a moment when it becomes active, as long as
/// another one shows too. (A step is a quarter of a second of the app's
/// time, however long it takes.)
#[test]
fn a_layer_that_becomes_active_is_outlined_for_a_moment() {
    let mut harness = or_skip!(harness());
    let [r, g, b, _] = harness.state().appearance.selection_color().to_array();
    let color = [r, g, b].map(|c| f32::from(c) / 255.0);
    let outlined = |h: &mut Harness<'_, GausswerkApp>| pixels_near(h, color) > 100;
    let activate = |h: &mut Harness<'_, GausswerkApp>, layer: usize| {
        h.state_mut().set_active_layer(layer);
        h.run_steps(2);
    };
    harness.run_steps(2);
    assert!(!outlined(&mut harness), "the scene as it opened");

    let mut extra = grid_cloud();
    extra.truncate(2_000);
    harness.state_mut().import_layer("extra.spz".into(), extra);
    harness.run_steps(2);
    assert!(outlined(&mut harness), "the layer added");
    harness.run_steps(8);
    assert!(!outlined(&mut harness), "faded");

    activate(&mut harness, 0);
    shot(&mut harness, "layer_outlined");
    assert!(outlined(&mut harness), "the layer switched to");
    harness.run_steps(8);
    assert!(!outlined(&mut harness), "faded");

    // The only layer that shows can't be mistaken for another.
    activate(&mut harness, 1);
    harness.run_steps(8);
    let hide = Edit::ChangeLayer {
        layer: 1,
        change: gw_core::LayerChange::Visible(false),
    };
    make_edit(&mut harness, "Hide Layer", hide);
    activate(&mut harness, 0);
    assert!(!outlined(&mut harness), "the only layer that shows");
}

#[test]
fn import_adds_a_layer() {
    let mut harness = or_skip!(harness());
    let mut extra = grid_cloud();
    extra.truncate(100);
    harness.state_mut().import_layer("extra.spz".into(), extra);
    harness.step();
    let d = doc(&harness);
    assert_eq!(d.splats().len(), 10_100);
    assert_eq!(d.layers()[1].name, "extra");
    assert_eq!(d.active_layer(), 1);
    // Listed in the Layers panel with its splat count.
    assert!(harness.query_by_label("extra 100").is_some());
}

#[test]
fn hide_lock_and_incremental_gpu_updates() {
    let mut harness = or_skip!(harness());
    // Once the instructions have their size.
    harness.run_steps(2);
    let shown = lit_pixels(&mut harness);
    assert!(shown > 1000, "{shown}");
    assert_eq!(gpu_size(&harness), (10_000, 10_000));

    // Hide everything, then unhide it: the GPU state follows.
    key(&mut harness, Key::A, Modifiers::COMMAND);
    key(&mut harness, Key::H, Modifiers::NONE);
    assert_eq!(harness.state().session.shared.counts.hidden, 10_000);
    assert_eq!(selected(&harness), 0);
    assert_eq!(lit_pixels(&mut harness), 0);
    key(&mut harness, Key::H, Modifiers::ALT);
    assert_eq!(harness.state().session.shared.counts.hidden, 0);
    assert_eq!(lit_pixels(&mut harness), shown);

    // Lock the left half: Select All then skips it.
    rail_pick(&mut harness, "Box Select (Q)");
    harness.step();
    let view = harness.state().viewport.rect;
    drag(
        &mut harness,
        pos2(view.left() + 5.0, view.top() + 5.0),
        pos2(view.center().x, view.bottom() - 5.0),
    );
    let half = selected(&harness);
    assert!(half > 1000 && half < 9000, "{half}");
    key(&mut harness, Key::L, Modifiers::NONE);
    assert_eq!(harness.state().session.shared.counts.locked, half);
    shot(&mut harness, "20_locked_left_half");
    // Locked splats are still drawn, if darker: their faint edges don't
    // count as lit. Without them it would be about half.
    let lit = lit_pixels(&mut harness);
    assert!(lit > shown * 3 / 4, "{lit} of {shown}");
    key(&mut harness, Key::A, Modifiers::COMMAND);
    assert_eq!(selected(&harness), 10_000 - half);

    // Locked splats can't be hidden either; unlocked, Hide Unselected hides
    // the left half again.
    key(&mut harness, Key::H, Modifiers::SHIFT);
    assert_eq!(harness.state().session.shared.counts.hidden, 0);
    key(&mut harness, Key::L, Modifiers::ALT);
    assert_eq!(harness.state().session.shared.counts.locked, 0);
    key(&mut harness, Key::H, Modifiers::SHIFT);
    assert_eq!(harness.state().session.shared.counts.hidden, half);
    let right_only = lit_pixels(&mut harness);
    assert!(right_only < shown * 3 / 4, "{right_only} of {shown}");
    key(&mut harness, Key::Z, Modifiers::COMMAND);
    assert_eq!(harness.state().session.shared.counts.hidden, 0);

    // Duplicating grows the GPU buffers with headroom; undo and redo keep them.
    key(&mut harness, Key::D, Modifiers::COMMAND);
    let n = 10_000 + (10_000 - half);
    let (len, capacity) = gpu_size(&harness);
    assert_eq!(len, n);
    assert!(capacity > n, "no headroom: {capacity}");
    key(&mut harness, Key::Z, Modifiers::COMMAND);
    assert_eq!(gpu_size(&harness), (10_000, capacity));
    key(&mut harness, Key::Y, Modifiers::COMMAND);
    assert_eq!(gpu_size(&harness), (n, capacity));
    assert_eq!(doc(&harness).splats().len(), n);
}

#[test]
fn layers_reorder_merge_and_rename_in_the_list() {
    let mut harness = or_skip!(harness());
    for name in ["alpha.glb", "beta.glb"] {
        let layer = harness
            .state()
            .mesh_layer(name, red_quad(-0.1, 0.1, -0.1, 0.1, 0.5));
        harness.state_mut().import_mesh_layer(name.into(), layer);
        harness.step();
    }
    // Shown top to bottom: test under Splats, then beta and alpha under
    // Meshes.
    assert_eq!(doc(&harness).layer_order(), [0, 1, 2]);
    // A layer's row: the button with its name (the header has it too).
    let row = |h: &Harness<'_, GausswerkApp>, name: &str| {
        let by = egui_kittest::kittest::By::new()
            .role(egui::accesskit::Role::Button)
            .label_contains(name);
        h.get(by).rect()
    };

    // Dropping alpha on beta's top edge moves it above beta.
    let (alpha, beta) = (row(&harness, "alpha"), row(&harness, "beta"));
    drag(
        &mut harness,
        alpha.center(),
        egui::pos2(beta.center().x, beta.top() + 2.0),
    );
    harness.step();
    assert_eq!(doc(&harness).layer_order(), [0, 2, 1]);
    assert!(doc(&harness).layers().iter().all(|l| !l.removed));
    key(&mut harness, Key::Z, Modifiers::COMMAND);
    assert_eq!(doc(&harness).layer_order(), [0, 1, 2]);

    // Dropping it on the middle of beta merges it into beta; on the splat
    // layer, of another kind and in the tree's other group, it does nothing.
    let (alpha, beta) = (row(&harness, "alpha"), row(&harness, "beta"));
    drag(&mut harness, alpha.center(), beta.center());
    harness.step();
    let d = doc(&harness);
    assert!(d.layers()[1].removed && !d.layers()[2].removed);
    assert_eq!(d.layers()[2].mesh_scene().map(|s| s.nodes.len()), Some(2));
    key(&mut harness, Key::Z, Modifiers::COMMAND);
    let (alpha, test) = (row(&harness, "alpha"), row(&harness, "test"));
    drag(
        &mut harness,
        alpha.center(),
        test.center() + egui::vec2(0.0, 4.0),
    );
    harness.step();
    assert_eq!(doc(&harness).layer_order(), [0, 1, 2]);
    assert!(doc(&harness).layers().iter().all(|l| !l.removed));

    // Double-clicking a name edits it in place; Enter keeps the new name.
    let test = row(&harness, "test");
    double_click(&mut harness, test.center());
    harness.step();
    key(&mut harness, Key::A, Modifiers::COMMAND);
    harness.event(Event::Text("ground".into()));
    harness.step();
    key(&mut harness, Key::Enter, Modifiers::NONE);
    harness.step();
    assert_eq!(doc(&harness).layers()[0].name, "ground");

    // Mid-drag: the merge outline (alpha over beta), for the screenshot.
    let (alpha, beta) = (row(&harness, "alpha"), row(&harness, "beta"));
    harness.event(Event::PointerMoved(alpha.center()));
    harness.step();
    harness.event(Event::PointerButton {
        pos: alpha.center(),
        button: PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::NONE,
    });
    harness.step();
    for k in 1..=4 {
        let t = k as f32 / 4.0;
        harness.event(Event::PointerMoved(alpha.center().lerp(beta.center(), t)));
        harness.step();
    }
    shot(&mut harness, "layers_panel_drag");
}

#[test]
fn opening_a_mesh_file_replaces_the_scene() {
    let mut harness = or_skip!(harness());
    let obj = "o Tri\nv 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n";
    let gw_io::Content::Mesh(scene) =
        gw_io::read_file("tri.obj", obj.as_bytes(), &gw_io::mesh::no_files).unwrap()
    else {
        panic!("not a mesh");
    };
    let layer = harness.state().mesh_layer("tri.obj", scene);
    harness
        .state_mut()
        .set_document("tri.obj".into(), Document::with_layer(layer));
    harness.step();
    let app = harness.state();
    let d = app.session.document().unwrap();
    assert_eq!((d.splats().len(), d.layers().len()), (0, 1));
    assert!(
        app.toasts.status.contains("1 triangles"),
        "{}",
        app.toasts.status
    );
    // The Layers panel counts the new document's layer, not the old one's.
    assert!(harness.query_by_label("tri 1 triangle").is_some());
    let app = harness.state();
    let d = app.session.document().unwrap();
    // Framed: the triangle's center is the camera's target, wherever the
    // scene's up axis turned it.
    let (lo, hi) = d.mesh_bounds(None).unwrap();
    assert!((app.camera.target - (lo + hi) * 0.5).length() < 1e-4);
    // It's drawn (lit by the default sky).
    assert!(lit_pixels(&mut harness) > 100);
    shot(&mut harness, "mesh_only");

    // Box selection finds no splats, but finishes (editing isn't blocked).
    pick_tool(&mut harness, "Box Select");
    let view = harness.state().viewport.rect;
    drag(
        &mut harness,
        view.left_top() + egui::vec2(20.0, 20.0),
        view.center(),
    );
    assert!(harness.state().can_edit());
    assert_eq!(selected(&harness), 0);
}

#[test]
fn project_saves_and_reopens_with_layers_states_and_camera() {
    let mut harness = or_skip!(harness());
    let path = temp_path(&format!("project.{}", gw_io::project::EXTENSION));
    let ctx = harness.ctx.clone();
    let obj = "o Tri\nv 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n";
    let gw_io::Content::Mesh(scene) =
        gw_io::read_file("tri.obj", obj.as_bytes(), &gw_io::mesh::no_files).unwrap()
    else {
        panic!("not a mesh");
    };
    let app = harness.state_mut();
    let mut layer = app.mesh_layer("tri.obj", scene);
    layer.visible = false;
    app.import_mesh_layer("tri.obj".into(), layer);
    let doc = app.session.document_mut().unwrap();
    let states = doc.edit_states(0..5100);
    for s in &mut states[..5000] {
        s.set(gw_core::SplatState::DELETED, true);
    }
    for s in &mut states[5000..5100] {
        s.set(gw_core::SplatState::HIDDEN, true);
    }
    app.camera.distance = 7.5;
    app.camera.yaw = 0.25;
    light(app, |l| l.exposure = 1.5);
    app.project.path = Some(path.clone());
    assert!(app.session.has_unsaved_changes());
    // A save shares the document: no edits until it has let go of it.
    let held = app.session.share();
    assert!(app.session.is_saving() && !app.can_edit() && !app.save_project(&ctx, false));
    drop(held);
    assert!(app.can_edit());
    assert!(app.save_project(&ctx, false));
    finish_files(&mut harness);
    let status = &harness.state().toasts.status;
    assert!(status.starts_with("Saved"), "{status}");
    assert!(!harness.state().session.has_unsaved_changes() && !harness.state().session.is_saving());

    // Something else, then the project again.
    let app = harness.state_mut();
    app.set_cloud("other".into(), grid_cloud());
    app.camera.distance = 1.0;
    light(app, |l| l.exposure = 0.0);
    app.loader.load_path(&ctx, path.clone(), LoadMode::Open);
    finish_files(&mut harness);
    std::fs::remove_file(&path).ok();

    let app = harness.state();
    let doc = app.session.document().unwrap();
    // The deleted splats are gone for good; the hidden ones are still hidden.
    assert_eq!(doc.splats().len(), 5000);
    assert_eq!(app.session.shared.counts.hidden, 100);
    assert_eq!(doc.layers().len(), 2);
    assert!(doc.layers()[1].is_mesh() && !doc.layers()[1].visible);
    assert_eq!(doc.active_layer(), 1);
    assert_eq!(app.camera.distance, 7.5);
    assert_eq!(app.camera.yaw, 0.25);
    assert_eq!(app.lighting().exposure, 1.5);
    assert_eq!(app.project.path.as_ref(), Some(&path));
    assert!(app.session.history().undo_name().is_none());
    // The splats made it to the GPU.
    assert!(lit_pixels(&mut harness) > 1000);
}

/// A project save that ends once another scene is open leaves that scene's
/// file alone: Save Project would write it over the project saved.
#[test]
fn a_save_that_ends_after_another_scene_opened_is_not_its_file() {
    let mut harness = or_skip!(harness());
    let path = temp_path(&format!("behind.{}", gw_io::project::EXTENSION));
    let ctx = harness.ctx.clone();
    let app = harness.state_mut();
    app.project.path = Some(path.clone());
    assert!(app.save_project(&ctx, false));
    app.set_cloud("other".into(), grid_cloud());
    app.session.events.clear();
    finish_files(&mut harness);
    std::fs::remove_file(&path).ok();

    let app = harness.state();
    assert!(app.toasts.status.starts_with("Saved"));
    assert_eq!(app.project.path, None);
    assert_eq!(app.project.file_name, "other");
    assert!(!app.session.has_unsaved_changes());
}

/// An opened splat file sets the mip filter as it says it was trained; an
/// imported one turns it on if it needs it, and leaves it on otherwise.
#[test]
fn the_mip_filter_follows_the_opened_file() {
    let mut harness = or_skip!(harness());
    let app = harness.state_mut();
    let loaded = |antialiased: bool, mode: LoadMode| Loaded {
        name: "splats.ply".into(),
        path: None,
        content: Content::Splats {
            cloud: grid_cloud(),
            antialiased,
        },
        mode,
    };
    app.session.shared.view_settings.mip_filter = true;
    app.apply_loaded(loaded(false, LoadMode::Open));
    assert!(!app.session.shared.view_settings.mip_filter);
    app.apply_loaded(loaded(true, LoadMode::Import));
    assert!(app.session.shared.view_settings.mip_filter);
    app.apply_loaded(loaded(false, LoadMode::Import));
    assert!(app.session.shared.view_settings.mip_filter);
    app.apply_loaded(loaded(true, LoadMode::Open));
    assert!(app.session.shared.view_settings.mip_filter);
}

#[test]
fn closing_the_scene_asks_about_unsaved_changes_and_drops_then_open() {
    let mut harness = or_skip!(harness());
    let closed = |h: &Harness<'_, GausswerkApp>| {
        let app = h.state();
        app.session.document().is_none() && app.project.unsaved_prompt.is_none()
    };
    // Unchanged: it closes at once, back to the welcome screen.
    key(&mut harness, Key::W, Modifiers::COMMAND);
    harness.step();
    assert!(closed(&harness));
    harness.get_by_label_contains("Open a File");
    assert_eq!(
        harness.state().project.title,
        format!("Gausswerk {}", env!("CARGO_PKG_VERSION"))
    );

    // A file dropped on the empty window opens, rather than being imported.
    let file = grid_file("dropped.ply");
    harness
        .input_mut()
        .dropped_files
        .push(DroppedPath::handle(&file));
    finish_files(&mut harness);
    assert!(harness.state().project.file_name.ends_with("dropped.ply"));
    assert_eq!(doc(&harness).layers().len(), 1);
    std::fs::remove_file(&file).ok();

    // Changed: File → Close asks, and Cancel keeps the scene.
    harness.state_mut().run_menu_item("Select All");
    harness.step();
    assert!(harness.state().session.has_unsaved_changes());
    harness.get_by_label("File").click();
    harness.run_steps(2);
    // Its label ends with the shortcut.
    harness.get_by_label_contains("Close").click();
    harness.step();
    assert!(harness.state().project.unsaved_prompt.is_some());
    harness.get_by_label("Cancel").click();
    harness.step();
    assert!(harness.state().session.document().is_some());
    assert!(harness.state().project.unsaved_prompt.is_none());

    // Don't save closes it, and its undo history goes with it.
    key(&mut harness, Key::W, Modifiers::COMMAND);
    harness.step();
    harness.get_by_label("Don't save").click();
    harness.step();
    assert!(closed(&harness));
    assert_eq!(harness.state().session.history().undo_name(), None);
}

/// Writes the grid as a PLY in the temp folder, for opening.
fn grid_file(name: &str) -> std::path::PathBuf {
    let path = temp_path(name);
    let mut bytes = Vec::new();
    gw_io::write(gw_io::Format::Ply, &grid_cloud(), false, &mut bytes).unwrap();
    std::fs::write(&path, bytes).unwrap();
    path
}

#[test]
fn opening_over_unsaved_changes_asks_first() {
    let mut harness = or_skip!(harness());
    let ctx = harness.ctx.clone();
    let other = grid_file("other.ply");
    // Unchanged: opening just replaces.
    assert!(!harness.state().session.has_unsaved_changes());
    harness
        .state_mut()
        .loader
        .load_path(&ctx, other.clone(), LoadMode::Open);
    finish_files(&mut harness);
    assert!(harness.state().project.file_name.ends_with("other.ply"));
    assert!(harness.state().project.unsaved_prompt.is_none());

    // Changed: the prompt comes up, and the scene stays until it's answered.
    harness.state_mut().run_menu_item("Select All");
    harness.step();
    assert!(harness.state().session.has_unsaved_changes());
    harness.state_mut().set_cloud("edited".into(), grid_cloud());
    harness.state_mut().run_menu_item("Select All");
    harness.step();
    harness
        .state_mut()
        .loader
        .load_path(&ctx, other.clone(), LoadMode::Open);
    finish_files(&mut harness);
    assert!(harness.state().project.unsaved_prompt.is_some());
    assert_eq!(harness.state().project.file_name, "edited");
    // The title marks the unsaved changes.
    assert_eq!(
        harness.state().project.title,
        format!("edited • — Gausswerk {}", env!("CARGO_PKG_VERSION"))
    );

    harness.get_by_label("Cancel").click();
    harness.step();
    assert!(harness.state().project.unsaved_prompt.is_none());
    assert_eq!(harness.state().project.file_name, "edited");

    harness
        .state_mut()
        .loader
        .load_path(&ctx, other.clone(), LoadMode::Open);
    finish_files(&mut harness);
    harness.get_by_label("Don't save").click();
    harness.step();
    assert!(harness.state().project.unsaved_prompt.is_none());
    assert!(harness.state().project.file_name.ends_with("other.ply"));
    assert!(!harness.state().session.has_unsaved_changes());

    // Save: the project is written first, then the file opens.
    let project = temp_path(&format!("prompt.{}", gw_io::project::EXTENSION));
    let app = harness.state_mut();
    app.run_menu_item("Select All");
    app.project.path = Some(project.clone());
    harness.step();
    harness
        .state_mut()
        .loader
        .load_path(&ctx, other.clone(), LoadMode::Open);
    finish_files(&mut harness);
    harness.get_by_label("Save").click();
    finish_files(&mut harness);
    harness.step();
    let app = harness.state();
    assert!(
        app.project.unsaved_prompt.is_none(),
        "{}",
        app.toasts.status
    );
    assert!(app.project.file_name.ends_with("other.ply"));
    assert!(project.exists());
    std::fs::remove_file(&project).ok();
    std::fs::remove_file(&other).ok();
}

#[test]
fn quitting_with_unsaved_changes_asks_first() {
    let mut harness = or_skip!(harness());
    let close = |harness: &mut Harness<'_, GausswerkApp>| {
        harness
            .input_mut()
            .viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .events
            .push(egui::ViewportEvent::Close);
        harness.step();
    };
    // Nothing changed: no question.
    close(&mut harness);
    assert!(harness.state().project.unsaved_prompt.is_none());

    harness.state_mut().run_menu_item("Select All");
    harness.step();
    close(&mut harness);
    assert!(harness.state().project.unsaved_prompt.is_some());
    assert!(!harness.state().project.close_confirmed);
    // The dialog is laid out on its first frame and placed on the next.
    harness.step();
    harness.step();
    harness.get_by_label("Don't save").click();
    harness.step();
    let app = harness.state();
    assert!(app.project.close_confirmed && app.project.unsaved_prompt.is_none());
}

#[test]
fn quitting_while_a_file_is_saved_waits_for_it() {
    let mut harness = or_skip!(harness());
    let close = |harness: &mut Harness<'_, GausswerkApp>| {
        harness
            .input_mut()
            .viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .events
            .push(egui::ViewportEvent::Close);
        harness.step();
    };
    let target = temp_path("quit_save.ply");
    std::fs::write(&target, b"good").unwrap();
    let ctx = harness.ctx.clone();
    // A save that waits to be let go.
    let slow_save = |harness: &mut Harness<'_, GausswerkApp>| {
        let (go, wait_for_go) = std::sync::mpsc::channel::<()>();
        let save = move |_: &str, out: &mut dyn gw_plugin_api::WriteSeek| {
            out.write_all(b"partial").map_err(|e| e.to_string())?;
            let _ = wait_for_go.recv();
            out.write_all(b" and the rest").map_err(|e| e.to_string())
        };
        let app = harness.state_mut();
        app.loader
            .write_to(&ctx, target.clone(), crate::loader::SaveOf::Export, save);
        go
    };

    // Waits, then closes by itself.
    let go = slow_save(&mut harness);
    harness.step();
    assert!(harness.state().project.title.contains("Saving "));
    close(&mut harness);
    let app = harness.state();
    assert!(app.project.close_after_saves && !app.project.close_confirmed);
    harness.step();
    harness.step();
    assert!(harness.query_by_label("Close anyway").is_some());
    go.send(()).unwrap();
    finish_files(&mut harness);
    harness.step();
    assert!(harness.state().project.close_confirmed);
    assert_eq!(std::fs::read(&target).unwrap(), b"partial and the rest");

    // Close anyway: the file stays as it was.
    harness.state_mut().project.close_confirmed = false;
    std::fs::write(&target, b"good").unwrap();
    let go = slow_save(&mut harness);
    close(&mut harness);
    harness.step();
    harness.step();
    harness.get_by_label("Close anyway").click();
    harness.step();
    assert!(harness.state().project.close_confirmed);
    drop(go);
    finish_files(&mut harness);
    assert_eq!(std::fs::read(&target).unwrap(), b"good");
    std::fs::remove_file(&target).ok();
}

#[test]
fn layers_show_their_sh_bands_and_reduce_them() {
    let mut harness = or_skip!(harness());
    // An SH-3 layer pads the SH-0 grid to SH 3; half its splats use band 3.
    let mut sh3 = SplatCloud::with_capacity(100, 45);
    for i in 0..100 {
        sh3.positions.push([i as f32 * 0.01, 0.5, 0.0]);
        sh3.scales.push([0.01f32.ln(); 3]);
        sh3.rotations.push([1.0, 0.0, 0.0, 0.0]);
        sh3.opacities.push(3.0);
        sh3.sh_dc.push([0.0; 3]);
        sh3.sh_rest
            .extend((0..45).map(|_| if i % 2 == 0 { 0.1 } else { 0.0 }));
    }
    let add = Edit::AddLayer {
        name: "sh3".into(),
        content: NewLayer::Splats(sh3),
        settings: Vec::new(),
        select: false,
    };
    make_edit(&mut harness, "Paste", add);
    harness.step();
    harness.step();
    assert_eq!(doc(&harness).splats().sh_rest_count(), 45);
    let usage = &harness.state().session.shared.sh_usage;
    assert_eq!(usage.layer(0).map(|b| b.highest()), Some(0));
    let bands = usage.layer(1).expect("counted");
    assert_eq!((bands.highest(), bands.view_dependent()), (3, 50));

    // ⋯ → Reduce SH → Keep SH 0 (menus measure themselves first).
    open_layer_menu(&mut harness);
    harness.get_by_label("Reduce SH ⏵").click();
    harness.step();
    harness.step();
    harness
        .get_by_label("Keep SH 0 (no view-dependent color)")
        .click();
    harness.step();
    harness.step();
    // No layer uses SH any more, so none is stored (or uploaded).
    assert_eq!(doc(&harness).splats().sh_rest_count(), 0);
    assert_eq!(harness.state().synced.sh_degree, 0);
    assert_eq!(
        harness
            .state()
            .session
            .shared
            .sh_usage
            .layer(1)
            .map(|b| b.highest()),
        Some(0)
    );

    key(&mut harness, Key::Z, Modifiers::COMMAND);
    harness.step();
    assert_eq!(doc(&harness).splats().sh_rest_count(), 45);
    assert_eq!(harness.state().synced.sh_degree, 3);
    assert_eq!(
        harness
            .state()
            .session
            .shared
            .sh_usage
            .layer(1)
            .map(|b| b.highest()),
        Some(3)
    );
}
