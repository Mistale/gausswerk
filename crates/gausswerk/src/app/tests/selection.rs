//! Selecting splats: box, brush, lasso, clicks, depth limits, the selection bar, Similar,
//! by attributes, linked splats, the outer shell, shader filters.

use super::*;

/// Left-drags along `path`, one point per frame.
fn drag_path(harness: &mut Harness<'_, GausswerkApp>, path: &[Pos2]) {
    let modifiers = harness.ctx.input(|i| i.modifiers);
    let press = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers,
    };
    harness.event(Event::PointerMoved(path[0]));
    harness.step();
    harness.event(press(path[0], true));
    harness.step();
    for &p in &path[1..] {
        harness.event(Event::PointerMoved(p));
        harness.step();
    }
    harness.event(press(path[path.len() - 1], false));
    harness.step();
    settle(harness);
}

#[test]
fn box_and_brush_selection_with_modes_and_undo() {
    let mut harness = or_skip!(harness());
    let view = harness.state().viewport.rect;
    assert!(view.width() > 100.0, "viewport not laid out: {view:?}");
    shot(&mut harness, "0_loaded");

    // Box-select the left half of the viewport. The grid is framed in the
    // middle, so this takes roughly the half with x < 0.
    rail_pick(&mut harness, "Box Select (Q)");
    harness.step();
    let mid_x = view.center().x;
    drag(
        &mut harness,
        pos2(view.left() + 5.0, view.top() + 5.0),
        pos2(mid_x, view.bottom() - 5.0),
    );
    let half = selected(&harness);
    assert!((4500..=5600).contains(&half), "left half selected {half}");
    shot(&mut harness, "1_box_left_half");

    // Shift adds the top half: three quarters.
    set_modifiers(&mut harness, Modifiers::SHIFT);
    drag(
        &mut harness,
        pos2(view.left() + 5.0, view.top() + 5.0),
        pos2(view.right() - 5.0, view.center().y),
    );
    set_modifiers(&mut harness, Modifiers::NONE);
    let three_quarters = selected(&harness);
    assert!(
        (7000..=8000).contains(&three_quarters),
        "after adding top half {three_quarters}"
    );
    shot(&mut harness, "2_box_add_top");

    // Undo and redo step through the history.
    key(&mut harness, Key::Z, Modifiers::COMMAND);
    assert_eq!(selected(&harness), half);
    key(&mut harness, Key::Y, Modifiers::COMMAND);
    assert_eq!(selected(&harness), three_quarters);

    // Ctrl + brush stroke across the middle subtracts a horizontal band.
    rail_pick(&mut harness, "Brush Select (Q)");
    harness.step();
    let view = harness.state().viewport.rect;
    set_modifiers(&mut harness, Modifiers::COMMAND);
    let y = view.center().y - 40.0;
    drag(
        &mut harness,
        pos2(view.left() + 5.0, y),
        pos2(view.right() - 5.0, y),
    );
    set_modifiers(&mut harness, Modifiers::NONE);
    let after_brush = selected(&harness);
    assert!(
        after_brush < three_quarters - 500,
        "brush subtract {three_quarters} -> {after_brush}"
    );
    shot(&mut harness, "3_brush_subtract");

    // Intersect mode from the panel: keep only the selection inside a box.
    rail_pick(&mut harness, "Box Select (Q)");
    harness.get_by_label("Intersect").click();
    harness.step();
    let view = harness.state().viewport.rect;
    let c = view.center();
    drag(
        &mut harness,
        c - egui::vec2(60.0, 60.0),
        c + egui::vec2(60.0, 60.0),
    );
    let intersected = selected(&harness);
    assert!(
        intersected > 0 && intersected < after_brush / 4,
        "intersect {after_brush} -> {intersected}"
    );
    shot(&mut harness, "4_box_intersect");

    // Delete removes the selection; undo restores it.
    key(&mut harness, Key::Delete, Modifiers::NONE);
    let doc = harness.state().session.document().unwrap();
    assert_eq!(doc.live_count(), 10_000 - intersected);
    assert_eq!(selected(&harness), 0);
    shot(&mut harness, "5_deleted");
    key(&mut harness, Key::Z, Modifiers::COMMAND);
    assert_eq!(selected(&harness), intersected);
}

/// Escape during a drag cancels just the drag; the next one leaves the tool.
/// Backspace deletes (a Mac's delete key) and Alt+A selects nothing.
#[test]
fn escape_cancels_the_drag_first_and_alternative_keys() {
    let mut harness = or_skip!(harness());
    // On Box Select, where the app starts (Q would move on to Brush).
    let view = harness.state().viewport.rect;
    let (a, b) = (view.left_top() + egui::vec2(5.0, 5.0), view.center());
    let press = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    harness.event(Event::PointerMoved(a));
    harness.step();
    harness.event(press(a, true));
    harness.step();
    for k in 1..=4 {
        harness.event(Event::PointerMoved(a + (b - a) * (k as f32 / 4.0)));
        harness.step();
    }
    key(&mut harness, Key::Escape, Modifiers::NONE);
    // The rest of the press does nothing, its release included.
    harness.event(Event::PointerMoved(
        view.right_bottom() - egui::vec2(5.0, 5.0),
    ));
    harness.step();
    harness.event(press(b, false));
    harness.step();
    settle(&mut harness);
    assert_eq!(selected(&harness), 0, "the cancelled box selected");
    assert_eq!(
        harness.state_mut().active_tool_name().as_deref(),
        Some("Box Select")
    );
    // The next drag works as usual.
    drag(&mut harness, a, b);
    assert!(selected(&harness) > 0);
    // With nothing to cancel, Escape leaves the tool and the selection be.
    key(&mut harness, Key::Escape, Modifiers::NONE);
    assert_eq!(
        harness.state_mut().active_tool_name().as_deref(),
        Some("Box Select")
    );
    assert!(selected(&harness) > 0, "Escape cleared the selection");

    key(&mut harness, Key::A, Modifiers::ALT);
    assert_eq!(selected(&harness), 0);
    key(&mut harness, Key::A, Modifiers::COMMAND);
    key(&mut harness, Key::Backspace, Modifiers::NONE);
    assert_eq!(harness.state().session.document().unwrap().live_count(), 0);
}

/// A layer's "Select contents" replaces the selection, splats and mesh
/// faces alike, in the layer it makes active.
#[test]
fn select_contents_of_mesh_and_splat_layers() {
    let mut harness = or_skip!(harness());
    let triangle = gw_core::mesh::Primitive::new(
        vec![[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
        None,
        vec![0, 1, 2],
        Default::default(),
    );
    let scene = gw_core::mesh::MeshScene::single(gw_core::mesh::Mesh::new("m", vec![triangle]));
    let add = Edit::AddLayer {
        name: "Mesh".into(),
        content: NewLayer::Mesh(scene),
        settings: Vec::new(),
        select: false,
    };
    make_edit(&mut harness, "Import", add);
    harness.step();
    let faces =
        |h: &Harness<'_, GausswerkApp>| h.state().session.document().unwrap().selected_face_count();
    // The ⋯ menu acts on the active layer.
    let select_contents = |h: &mut Harness<'_, GausswerkApp>| {
        open_layer_menu(h);
        h.get_by_label("Select contents").click();
        h.step();
        settle(h);
    };

    // The mesh layer, just added, is the active one: Select All selects
    // its faces, and no splats.
    key(&mut harness, Key::A, Modifiers::COMMAND);
    assert_eq!((selected(&harness), faces(&harness)), (0, 1));
    key(&mut harness, Key::A, Modifiers::COMMAND | Modifiers::SHIFT);
    assert_eq!(faces(&harness), 0);
    select_contents(&mut harness);
    assert_eq!((selected(&harness), faces(&harness)), (0, 1));

    // The splat layer, made active as its row does: the faces selected
    // in the mesh layer are cleared, in a step of their own.
    harness.state_mut().set_active_layer(0);
    harness.step();
    assert_eq!(faces(&harness), 0);
    select_contents(&mut harness);
    assert_eq!((selected(&harness), faces(&harness)), (10_000, 0));
    // Undo takes the selection back to the mesh layer, made active again.
    key(&mut harness, Key::Z, Modifiers::COMMAND);
    key(&mut harness, Key::Z, Modifiers::COMMAND);
    assert_eq!((selected(&harness), faces(&harness)), (0, 1));
    assert_eq!(doc(&harness).active_layer(), 1);
}

/// A plugin's WGSL that doesn't compile selects nothing, and a notice
/// says why (rather than wgpu taking the app down).
/// A selection the GPU makes in answer to an edit joins its undo step.
#[test]
fn a_selection_by_a_shader_can_join_the_last_step() {
    let mut harness = or_skip!(harness());
    let filter = gw_core::ShaderFilter {
        source: "fn keep(i: u32) -> bool { return true; }".into(),
        params: Vec::new(),
    };
    let app = harness.state_mut();
    let units = Edit::SetUnits {
        per_meter: Some(2.0),
    };
    assert!(app.edit("Set Units", units));
    let steps = app.session.history().done_names().count();
    let shape = SelectionShape::Shader(Arc::new(filter));
    app.frame_actions
        .push(ToolAction::Select(gw_plugin_api::SelectionStep {
            joins: true,
            ..gw_plugin_api::SelectionStep::new(shape)
        }));
    settle(&mut harness);
    assert!(selected(&harness) > 0);
    let history = harness.state().session.history();
    assert_eq!(history.done_names().count(), steps);
    assert_eq!(history.undo_name(), Some("Set Units"));
}

#[test]
fn a_shader_filter_that_does_not_compile_selects_nothing() {
    let mut harness = or_skip!(harness_with(grid_cloud()));
    let filter = gw_core::ShaderFilter {
        source: "fn keep(i: u32) -> bool { return nope; }".into(),
        params: Vec::new(),
    };
    harness
        .state_mut()
        .frame_actions
        .push(ToolAction::Select(gw_plugin_api::SelectionStep {
            shape: SelectionShape::Shader(Arc::new(filter)),
            mode: SelectionMode::Set,
            whole_gaussian: false,
            depth: DepthLimit::Off,
            begin: true,
            finish: true,
            purpose: StrokeUse::Select,
            label: Some("Broken".into()),
            amend: None,
            joins: false,
            live: false,
        }));
    settle(&mut harness);
    harness.step();
    assert_eq!(selected(&harness), 0);
    let status = &harness.state().toasts.status;
    assert!(
        status.contains("doesn't compile") && status.contains("nope"),
        "{status}"
    );
}

/// A filter's preview, asked for at each frame, changes nothing until it's
/// finished, as its last step says; one no longer asked for goes, and
/// lets go of the scene.
#[test]
fn a_filters_preview_goes_unless_its_asked_for_or_finished() {
    let mut harness = or_skip!(harness_with(grid_cloud()));
    let step = |mode, finish, label: &str| {
        let filter = gw_core::ShaderFilter {
            source: "fn keep(i: u32) -> bool { return i < 100u; }".into(),
            params: Vec::new(),
        };
        let shape = SelectionShape::Shader(Arc::new(filter));
        ToolAction::Select(gw_plugin_api::SelectionStep {
            mode,
            finish,
            label: Some(label.into()),
            ..gw_plugin_api::SelectionStep::new(shape)
        })
    };
    let ask = |harness: &mut Harness<'_, GausswerkApp>, action| {
        harness.state_mut().frame_actions.push(action);
        harness.step();
    };
    key(&mut harness, Key::A, Modifiers::COMMAND);
    for _ in 0..3 {
        ask(&mut harness, step(SelectionMode::Set, false, "Shown"));
        assert!(harness.state().selecting.pending.is_some());
        assert_eq!(selected(&harness), 10_000);
    }
    harness.step();
    assert!(harness.state().selecting.pending.is_none());
    assert!(harness.state().can_edit());

    ask(&mut harness, step(SelectionMode::Set, false, "Shown"));
    ask(
        &mut harness,
        step(SelectionMode::Subtract, true, "Taken Out"),
    );
    settle(&mut harness);
    assert_eq!(selected(&harness), 9_900);
    let history = harness.state().session.history();
    assert_eq!(history.undo_name(), Some("Taken Out"));
}

/// The selection bar suggests the commands that fit the selection (those
/// working on selected splats), after the Edit menu's: a click opens one's
/// panel.
#[test]
fn the_selection_bar_suggests_the_commands_that_fit() {
    let mut harness = or_skip!(harness_with(grid_cloud()));
    // Icons, named in their tooltips.
    let decimate = icons::ARROWS_IN;
    assert!(harness.query_by_label(decimate).is_none());
    key(&mut harness, Key::A, Modifiers::COMMAND);
    harness.run_steps(2);
    let hide = harness
        .get_by_label(&format!("{} Hide", icons::EYE_SLASH))
        .rect();
    let button = harness.get_by_label(decimate).rect();
    assert!(button.left() > hide.right(), "{button:?} after {hide:?}");
    harness.get_by_label(icons::BANDAIDS);
    assert!(harness.query_by_label(icons::ARROWS_IN).is_some());
    shot(&mut harness, "selection_bar_commands");
    harness.get_by_label(decimate).click();
    harness.run_steps(2);
    assert!(
        harness
            .state()
            .command_panel
            .is_open("gausswerk.decimate/decimate")
    );
    // Nothing selected: no bar, no suggestions.
    key(&mut harness, Key::A, Modifiers::COMMAND | Modifiers::SHIFT);
    harness.run_steps(2);
    assert_eq!(selected(&harness), 0);
    assert!(harness.query_by_label(icons::BANDAIDS).is_none());
}

/// The selection bar shows while something is selected and runs the Edit
/// menu's commands; a right click (but not a right drag, which flies) opens
/// the Edit menu in the viewport.
#[test]
fn selection_bar_and_right_click_menu() {
    let mut harness = or_skip!(harness_with(grid_cloud()));
    // By its Hide button: the Placement section says "… splats selected" too.
    let hide_label = format!("{} Hide", icons::EYE_SLASH);
    let bar_shown =
        |harness: &Harness<'_, GausswerkApp>| harness.query_by_label(&hide_label).is_some();
    let menu_open = |harness: &Harness<'_, GausswerkApp>| {
        harness
            .query_all_by_label_contains("Find a Command")
            .next()
            .is_some()
    };
    assert!(!bar_shown(&harness));

    // Box-select a patch off-centre, and frame it.
    run_from_palette(&mut harness, "bs");
    let (a, b) = (glam::vec3(0.2, 0.2, 0.0), glam::vec3(0.9, 0.9, 0.0));
    let (pa, pb) = (screen_pos(&harness, a), screen_pos(&harness, b));
    drag(&mut harness, pa.min(pb), pa.max(pb));
    let patch = selected(&harness);
    assert!((1000..3000).contains(&patch), "selected {patch}");
    harness.run_steps(2);
    assert!(bar_shown(&harness));
    shot(&mut harness, "selection_bar");
    run_from_palette(&mut harness, "frame selection");
    let target = harness.state().camera.target;
    let middle = (a + b) * 0.5;
    assert!(
        target.distance(middle) < 0.1,
        "framed {target}, patch around {middle}"
    );

    // A right drag turns the camera, and opens nothing.
    let center = harness.state().viewport.rect.center();
    harness.event(Event::PointerMoved(center));
    harness.step();
    drag_with(
        &mut harness,
        PointerButton::Secondary,
        center,
        center + egui::vec2(40.0, 0.0),
    );
    harness.run_steps(2);
    assert!(!menu_open(&harness));

    // A right click opens the Edit menu where it was clicked.
    let right_button = |pressed| Event::PointerButton {
        pos: center,
        button: PointerButton::Secondary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    harness.event(Event::PointerMoved(center));
    harness.step();
    harness.event(right_button(true));
    harness.step();
    harness.event(right_button(false));
    harness.run_steps(3);
    assert!(menu_open(&harness));
    shot(&mut harness, "viewport_menu");
    harness.get_by_label_contains("Invert Selection").click();
    harness.run_steps(2);
    assert!(!menu_open(&harness));
    assert_eq!(selected(&harness), 10_000 - patch);

    // The bar's buttons are the menu's items.
    harness.get_by_label(&hide_label).click();
    harness.run_steps(2);
    assert_eq!(hidden(&harness), 10_000 - patch);
    assert_eq!(bar_shown(&harness), selected(&harness) > 0);
}

/// The selection bar's Split Off moves the selected splats to a layer of
/// their own, the active one then, with nothing selected.
#[test]
fn the_selection_bar_splits_the_selection_off() {
    let mut harness = or_skip!(harness_with(grid_cloud()));
    run_from_palette(&mut harness, "bs");
    let (a, b) = (glam::vec3(0.2, 0.2, 0.0), glam::vec3(0.9, 0.9, 0.0));
    let (pa, pb) = (screen_pos(&harness, a), screen_pos(&harness, b));
    drag(&mut harness, pa.min(pb), pa.max(pb));
    harness.run_steps(2);
    let patch = selected(&harness);
    assert!(patch > 0);
    shot(&mut harness, "selection_bar_split_off");
    harness.get_by_label(icons::STACK_PLUS).click();
    harness.run_steps(2);
    let doc = harness.state().session.document().expect("a scene");
    let moved = doc.layer_of().iter().filter(|&&l| l == 1).count();
    assert_eq!((doc.layers().len(), doc.active_layer()), (2, 1));
    assert_eq!((moved, doc.state_counts().deleted), (patch, 0));
    assert_eq!(selected(&harness), 0);
    assert!(
        harness.query_by_label(icons::STACK_PLUS).is_none(),
        "no bar"
    );
}

/// Selection timing on a real scene:
/// `GAUSSWERK_TEST_PLY=scene.ply cargo test --release -p gausswerk -- --ignored --nocapture large_scene_selection_timing`
#[test]
#[ignore = "needs GAUSSWERK_TEST_PLY"]
fn large_scene_selection_timing() {
    let path = scene_var!("GAUSSWERK_TEST_PLY");
    let t = std::time::Instant::now();
    let cloud = scene_ply(&path);
    let n = cloud.len();
    eprintln!("loaded {n} splats in {:?}", t.elapsed());
    let mut harness = or_skip!(harness_with(cloud));
    eprintln!("status: {}", harness.state().toasts.status);
    let view = harness.state().viewport.rect;

    rail_pick(&mut harness, "Box Select (Q)");
    harness.step();
    let t = std::time::Instant::now();
    drag(
        &mut harness,
        view.min + egui::vec2(2.0, 2.0),
        view.max - egui::vec2(2.0, 2.0),
    );
    eprintln!(
        "box select of the whole view: {} selected, {:?} for 10 frames + readback",
        selected(&harness),
        t.elapsed()
    );
    let t = std::time::Instant::now();
    key(&mut harness, Key::Z, Modifiers::COMMAND);
    eprintln!("undo: {:?}", t.elapsed());

    rail_pick(&mut harness, "Brush Select (Q)");
    harness.step();
    let t = std::time::Instant::now();
    let y = view.center().y;
    drag(
        &mut harness,
        pos2(view.left() + 50.0, y),
        pos2(view.right() - 50.0, y),
    );
    eprintln!(
        "brush stroke: {} selected, {:?}",
        selected(&harness),
        t.elapsed()
    );
    assert!(selected(&harness) > 0);

    // Move the selection: committing bakes it into the data and re-uploads.
    key(&mut harness, Key::W, Modifiers::NONE);
    harness.step();
    let center = pivot(&mut harness);
    let center = screen_pos(&harness, center);
    let t = std::time::Instant::now();
    drag(
        &mut harness,
        center + egui::vec2(-50.0, 0.0),
        center + egui::vec2(-90.0, 0.0),
    );
    eprintln!("move selection (drag + commit): {:?}", t.elapsed());
    let t = std::time::Instant::now();
    key(&mut harness, Key::Z, Modifiers::COMMAND);
    eprintln!("undo move: {:?}", t.elapsed());

    // Appending splats and undoing that, with buffers that grow with headroom.
    let mut time = |name: &str, k: Key, modifiers: Modifiers| {
        let t = std::time::Instant::now();
        key(&mut harness, k, modifiers);
        eprintln!("{name}: {:?}", t.elapsed());
    };
    time("duplicate", Key::D, Modifiers::COMMAND);
    time("undo duplicate", Key::Z, Modifiers::COMMAND);
    time("redo duplicate", Key::Y, Modifiers::COMMAND);
    time("hide", Key::H, Modifiers::NONE);
    time("unhide all", Key::H, Modifiers::ALT);
    drop(time);

    // Small edits on a big scene.
    rail_pick(&mut harness, "Box Select (Q)");
    harness.step();
    let c = view.center();
    drag(
        &mut harness,
        c - egui::vec2(10.0, 10.0),
        c + egui::vec2(10.0, 10.0),
    );
    eprintln!("small selection: {} selected", selected(&harness));
    let mut time = |name: &str, k: Key, modifiers: Modifiers| {
        let t = std::time::Instant::now();
        key(&mut harness, k, modifiers);
        eprintln!("{name}: {:?}", t.elapsed());
    };
    time("duplicate small", Key::D, Modifiers::COMMAND);
    time("undo duplicate small", Key::Z, Modifiers::COMMAND);
    time("redo duplicate small", Key::Y, Modifiers::COMMAND);
    time("hide small", Key::H, Modifiers::NONE);
    // For comparison: a frame with nothing to do (no splat is selected now).
    time("no-op (hide nothing)", Key::H, Modifiers::NONE);
}

/// Tools sharing a key take turns on it: Q goes back to the selection tool
/// used last, then on to the next one; Shift+Q back.
#[test]
fn q_cycles_the_selection_tools_and_brings_back_the_last_one() {
    let mut harness = or_skip!(harness());
    let mut press = |key_: Key, modifiers| {
        key(&mut harness, key_, modifiers);
        harness.state_mut().active_tool_name().unwrap()
    };
    // In the rail's order, from Box Select (where the app starts).
    assert_eq!(press(Key::Q, Modifiers::NONE), "Brush Select");
    assert_eq!(press(Key::Q, Modifiers::NONE), "Lasso Select");
    assert_eq!(press(Key::Q, Modifiers::NONE), "Box Select");
    assert_eq!(press(Key::Q, Modifiers::SHIFT), "Lasso Select");
    // From another tool, Q brings back the last one.
    assert_eq!(press(Key::W, Modifiers::NONE), "Move");
    assert_eq!(press(Key::Q, Modifiers::NONE), "Lasso Select");
    // Keys no tool shares still just pick theirs.
    assert_eq!(press(Key::E, Modifiers::NONE), "Rotate");
    assert_eq!(press(Key::E, Modifiers::NONE), "Rotate");
}

#[test]
fn lasso_selects_what_it_encloses() {
    let mut harness = or_skip!(harness());
    rail_pick(&mut harness, "Lasso Select (Q)");
    harness.step();
    // Around the grid's left half (x < 0), in a few strokes.
    let corners = [
        glam::Vec3::new(-1.2, 1.2, 0.0),
        glam::Vec3::new(0.0, 1.2, 0.0),
        glam::Vec3::new(0.0, -1.2, 0.0),
        glam::Vec3::new(-1.2, -1.2, 0.0),
    ];
    let mut path = Vec::new();
    for k in 0..4 {
        let (a, b) = (corners[k], corners[(k + 1) % 4]);
        for t in 0..6 {
            path.push(screen_pos(&harness, a.lerp(b, t as f32 / 6.0)));
        }
    }
    drag_path(&mut harness, &path);
    shot(&mut harness, "60_lasso_left_half");
    let d = doc(&harness);
    let picked = d.selected_indices();
    assert!((4800..=5200).contains(&picked.len()), "{}", picked.len());
    assert!(
        picked
            .iter()
            .all(|&i| d.splats().positions[i as usize][0] < 0.02)
    );
}

#[test]
fn surface_depth_limit_keeps_the_brush_on_the_front_grid() {
    let mut harness = or_skip!(harness_with(two_grids()));
    rail_pick(&mut harness, "Brush Select (Q)");
    harness.step();
    let stroke = |harness: &mut Harness<'_, GausswerkApp>| {
        let a = screen_pos(harness, glam::Vec3::new(-0.6, 0.1, 0.0));
        let b = screen_pos(harness, glam::Vec3::new(0.6, 0.1, 0.0));
        drag(harness, a, b);
        let d = doc(harness);
        let mut depths: Vec<f32> = d
            .selected_indices()
            .iter()
            .map(|&i| d.splats().positions[i as usize][2])
            .collect();
        let count = depths.len();
        depths.dedup();
        (count, depths)
    };

    // Through the whole depth, the stroke takes both grids.
    let (through, depths) = stroke(&mut harness);
    assert!(through > 100, "{through}");
    assert_eq!(depths.len(), 2, "{depths:?}");
    key(&mut harness, Key::Z, Modifiers::COMMAND);

    // On the surface, only the grid in front, under the stroke. (The test
    // window is narrow: scroll the options bar to the button first.)
    scroll_into_view(&mut harness, |h| h.get_by_label("Surface"));
    harness.get_by_label("Surface").click();
    harness.step();
    assert!(matches!(
        harness.state().session.shared.selection_settings.depth,
        DepthLimit::Surface { .. }
    ));
    let (count, depths) = stroke(&mut harness);
    shot(&mut harness, "61_surface_brush");
    assert!(count > 50, "{count}");
    assert_eq!(depths.len(), 1, "{depths:?}");
    // The camera looks at the grids from +Z or -Z: the front one is nearer.
    let eye_z = harness.state().camera.view_matrix().inverse().w_axis.z;
    let front = if eye_z > 0.0 { 0.0 } else { -0.3 };
    assert_eq!(depths[0], front);
}

#[test]
fn range_depth_limit_grays_out_what_it_cannot_reach() {
    let mut harness = or_skip!(harness_with(two_grids()));
    select_in_yellow(&mut harness);
    rail_pick(&mut harness, "Brush Select (Q)");
    harness.step();
    let view = harness.state().camera.view_matrix();
    let depth = |z: f32| -view.transform_point3(glam::Vec3::new(0.0, 0.0, z)).z;
    let front_z = if depth(0.0) < depth(-0.3) { 0.0 } else { -0.3 };
    let front = depth(front_z);
    let center = screen_pos(&harness, glam::Vec3::new(0.0, 0.0, front_z));
    let plain = pixel_at(&mut harness, center);
    let set_range = |harness: &mut Harness<'_, GausswerkApp>, near: f32, far: f32| {
        harness.state_mut().session.shared.selection_settings.depth =
            DepthLimit::Range { near, far };
        harness.step();
        harness.step();
    };
    let same = |a: [u8; 4], b: [u8; 4]| a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 3);

    // In range: as before.
    set_range(&mut harness, front * 0.5, front * 1.5);
    assert!(same(pixel_at(&mut harness, center), plain));
    // In front of the range: cool gray.
    set_range(&mut harness, front * 1.1, front * 1.5);
    shot(&mut harness, "62_range_near");
    let near = pixel_at(&mut harness, center);
    assert!(!same(near, plain) && near[2] > near[0] + 15, "{near:?}");
    // Beyond it: warm gray.
    set_range(&mut harness, front * 0.2, front * 0.5);
    let far = pixel_at(&mut harness, center);
    assert!(far[0] > far[2] + 15, "{far:?}");

    // Selected splats outside the range stay yellow.
    harness.state_mut().run_menu_item("Select All");
    settle(&mut harness);
    let selected = pixel_at(&mut harness, center);
    assert!(
        selected[0] > selected[2] + 80 && selected[1] > selected[2] + 60,
        "{selected:?}"
    );
    harness.state_mut().run_menu_item("Select None");
    harness.step();

    // Only shown while a selection tool is active.
    key(&mut harness, Key::W, Modifiers::NONE);
    harness.step();
    assert!(same(pixel_at(&mut harness, center), plain));
}

/// The faces of the box `min..max`, without its bottom: a scanned house,
/// open underneath.
fn open_box(min: glam::Vec3, max: glam::Vec3) -> gw_core::mesh::Primitive {
    use glam::Vec3;
    let (mut positions, mut indices) = (Vec::new(), Vec::new());
    let s = max - min;
    let (x, y, z) = (Vec3::X * s.x, Vec3::Y * s.y, Vec3::Z * s.z);
    for (p, u, v) in [
        (min + y, x, z),
        (min, x, y),
        (min + z, x, y),
        (min, y, z),
        (min + x, y, z),
    ] {
        let base = positions.len() as u32;
        positions.extend([p, p + u, p + u + v, p + v].map(|c| c.to_array()));
        indices.extend([0, 1, 2, 0, 2, 3].map(|i| base + i));
    }
    let material = gw_core::mesh::Material::default();
    gw_core::mesh::Primitive::new(positions, None, indices, std::sync::Arc::new(material))
}

/// Whether a pixel shows the selection's amber over a mesh.
fn is_amber(p: [u8; 4]) -> bool {
    p[0] > 150 && p[0] as i32 > p[1] as i32 + 30 && p[1] as i32 > p[2] as i32 + 30
}

#[test]
fn outer_shell_selects_the_inside() {
    use glam::Vec3;
    use gw_core::mesh::{Mesh, MeshScene};
    let mut harness = or_skip!(harness());
    select_in_yellow(&mut harness);
    // A house with a box inside, both open underneath (10 triangles each).
    let house = open_box(Vec3::new(-1.0, 0.0, -1.0), Vec3::new(1.0, 2.0, 1.0));
    let inside = open_box(Vec3::new(-0.3, 0.7, -0.3), Vec3::new(0.3, 1.3, 0.3));
    let scene = MeshScene::single(Mesh::new("house", vec![house, inside]));
    let layer = harness.state().mesh_layer("house.glb", scene);
    harness
        .state_mut()
        .set_document("house.glb".into(), Document::with_layer(layer));
    harness.step();
    open_panel(&mut harness, "Outer Shell");
    harness.get_by_label("Measure").click();
    harness.step();
    finish_job(&mut harness);
    harness.step();
    harness.get_by_label_contains("10 of 20 faces hidden");

    // The preview shows the hidden faces in red: look up into the house
    // from below, at the box inside.
    let target = doc(&harness).layer_matrix(0).transform_point3(Vec3::Y);
    {
        let camera = &mut harness.state_mut().camera;
        camera.target = target;
        camera.distance = 1.5;
        camera.pitch = 1.3;
        let up = camera.up.to_y_up().inverse() * Vec3::Y;
        if (camera.eye() - target).dot(up) > 0.0 {
            camera.pitch = -1.3;
        }
    }
    harness.step();
    let center = screen_pos(&harness, target);
    // The preview shows while the panel does.
    shot(&mut harness, "outer_shell_preview");
    assert!(is_red(pixel_at(&mut harness, center)), "the preview shows");
    // The panel is small in the test window: scroll to the checkbox (animated).
    scroll_into_view(&mut harness, |h| h.get_by_label("Preview"));
    harness.get_by_label("Preview").click();
    harness.step();
    assert!(
        !is_red(pixel_at(&mut harness, center)),
        "the preview is off"
    );
    harness.get_by_label("Preview").click();
    harness.step();

    scroll_into_view(&mut harness, |h| {
        h.get_by_label("Select hidden faces Enter")
    });
    harness.get_by_label("Select hidden faces Enter").click();
    harness.step();
    harness.step();
    assert_eq!(doc(&harness).selected_face_count(), 10);
    assert_eq!(harness.state().session.shared.face_counts.selected, 10);
    // The preview made way for the selection's highlight.
    shot(&mut harness, "outer_shell_selected");
    let p = pixel_at(&mut harness, center);
    assert!(is_amber(p), "the selection shows: {p:?}");

    // Ctrl + click with the box tool takes the face under the cursor away.
    rail_pick(&mut harness, "Box Select (Q)");
    harness.step();
    set_modifiers(&mut harness, Modifiers::COMMAND);
    drag(&mut harness, center, center);
    set_modifiers(&mut harness, Modifiers::NONE);
    assert_eq!(doc(&harness).selected_face_count(), 9);

    scroll_into_view(&mut harness, |h| h.get_by_label("Split off selected faces"));
    harness.get_by_label("Split off selected faces").click();
    harness.step();
    harness.step();
    let d = doc(&harness);
    assert_eq!(d.layers().len(), 2);
    let triangles = |i: usize| d.layers()[i].mesh_scene().unwrap().stats().triangles;
    assert_eq!((triangles(0), triangles(1)), (11, 9));
    assert_eq!(d.layers()[1].name, "house part");
    assert_eq!(d.layers()[1].transform, d.layers()[0].transform);
    assert_eq!(d.active_layer(), 0, "the shell stays active");
    assert_eq!(d.selected_face_count(), 0);

    // One undo puts the faces back, selected; Delete removes them.
    harness.state_mut().undo_document();
    harness.step();
    let d = doc(&harness);
    assert_eq!(d.layers().len(), 1);
    assert_eq!(d.layers()[0].mesh_scene().unwrap().stats().triangles, 20);
    assert_eq!(d.selected_face_count(), 9);
    key(&mut harness, Key::Delete, Modifiers::NONE);
    let d = doc(&harness);
    assert_eq!(d.layers()[0].mesh_scene().unwrap().stats().triangles, 11);
}

/// Steps until no selection is pending and the selected count passes
/// `what` (some take a pick, then a selection), or panics after a while.
fn wait_for_selection(harness: &mut Harness<'_, GausswerkApp>, what: impl Fn(usize) -> bool) {
    for _ in 0..60 {
        harness.step();
        if harness.state().selecting.pending.is_none() && what(selected(harness)) {
            return;
        }
    }
    panic!("no such selection: {} selected", selected(harness));
}

/// How many selected splats match `test` (by index).
fn selected_where(harness: &Harness<'_, GausswerkApp>, test: impl Fn(usize) -> bool) -> usize {
    let d = doc(harness);
    (0..d.splats().len())
        .filter(|&i| d.is_selected(i) && test(i))
        .count()
}

#[test]
fn select_similar_takes_the_color_clicked_and_adjusts_in_place() {
    use gw_core::attributes::{lab_distance, oklab};
    // The grid's left half in two close reds (bottom and top), the right
    // half green.
    let (red, orange) = (
        glam::Vec3::new(0.8, 0.2, 0.2),
        glam::Vec3::new(0.8, 0.3, 0.2),
    );
    let green = glam::Vec3::new(0.2, 0.7, 0.3);
    let close = lab_distance(oklab(red), oklab(orange), 1.0);
    assert!(close > 0.03 && close < 0.07, "{close}");
    let mut cloud = grid_cloud();
    for (p, dc) in cloud.positions.iter().zip(&mut cloud.sh_dc) {
        let color = match (p[0] < 0.0, p[1] < 0.0) {
            (false, _) => green,
            (true, true) => red,
            (true, false) => orange,
        };
        *dc = gw_core::encoding::rgb_to_sh_dc(color);
    }
    let mut harness = or_skip!(harness_with(cloud));
    let is_left = |i: usize| i % 100 < 50;
    let is_bottom = |i: usize| i / 100 < 50;

    rail_pick(&mut harness, "Select Similar (K)");
    harness.step();
    let at = screen_pos(&harness, glam::Vec3::new(-0.5, -0.5, 0.0));
    harness.event(Event::PointerMoved(at));
    harness.step();
    for pressed in [true, false] {
        harness.event(Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
        harness.step();
    }
    // The default tolerance takes both reds, and no green.
    wait_for_selection(&mut harness, |n| n > 0);
    shot(&mut harness, "similar_1_reds");
    assert_eq!(selected(&harness), 5000);
    assert_eq!(selected_where(&harness, |i| !is_left(i)), 0);
    assert_eq!(
        harness.state().session.history().undo_name(),
        Some("Select Similar")
    );
    let steps = |h: &Harness<'_, GausswerkApp>| h.state().session.history().done_names().count();
    assert_eq!(steps(&harness), 1);

    // A tighter tolerance (dragging the options bar's field left) keeps
    // only the clicked red, replacing the selection rather than adding a step.
    let field = || {
        egui_kittest::kittest::By::new()
            .role(egui::accesskit::Role::SpinButton)
            .label("Color")
    };
    // The test window is narrow: scroll the bar to the field (animated).
    scroll_into_view(&mut harness, |h| h.get(field()));
    let at = harness.get(field()).rect().center();
    // 0.5 per 300 points: 36 points take 0.08 to 0.02.
    drag(&mut harness, at, at + egui::vec2(-36.0, 0.0));
    wait_for_selection(&mut harness, |n| n < 5000);
    shot(&mut harness, "similar_2_tighter");
    assert_eq!(selected(&harness), 2500);
    assert_eq!(
        selected_where(&harness, |i| is_left(i) && is_bottom(i)),
        2500
    );
    assert_eq!(steps(&harness), 1, "the selection was replaced");

    // Shift + click adds what's like the green.
    let at = screen_pos(&harness, glam::Vec3::new(0.5, 0.0, 0.0));
    harness.event(Event::PointerMoved(at));
    set_modifiers(&mut harness, Modifiers::SHIFT);
    for pressed in [true, false] {
        harness.event(Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::SHIFT,
        });
        harness.step();
    }
    set_modifiers(&mut harness, Modifiers::NONE);
    wait_for_selection(&mut harness, |n| n > 2500);
    assert_eq!(selected(&harness), 7500);
    assert_eq!(steps(&harness), 2);

    // Each undo takes one selection back.
    key(&mut harness, Key::Z, Modifiers::COMMAND);
    assert_eq!(selected(&harness), 2500);
    key(&mut harness, Key::Z, Modifiers::COMMAND);
    assert_eq!(selected(&harness), 0);
}

#[test]
fn select_by_attributes_combines_rules_live() {
    // Splats grow from left to right (by column).
    let mut cloud = grid_cloud();
    for (i, s) in cloud.scales.iter_mut().enumerate() {
        let column = (i % 100) as f32 / 99.0;
        *s = [(0.002 + 0.01 * column).ln(); 3];
    }
    let mut harness = or_skip!(harness_with(cloud));
    let panels = panel_infos(&mut harness.state_mut().registry);
    assert!(column::is_command(
        &panels,
        "gausswerk.attributes/attributes"
    ));
    open_panel(&mut harness, "Select by Attributes");
    // The histograms are counted on the GPU and narrowed in a few rounds.
    for _ in 0..20 {
        harness.step();
    }
    assert!(harness.state().session.shared.histograms.is_some());

    // The "Large splats" preset: the largest 5 %, the rightmost columns.
    harness
        .get_by_label(&format!("{} Presets", icons::FUNNEL))
        .click();
    harness.step();
    harness.step();
    harness.get_by_label("Large splats").click();
    wait_for_selection(&mut harness, |n| n > 0);
    let large = selected(&harness);
    assert!((400..=600).contains(&large), "{large}");
    assert_eq!(selected_where(&harness, |i| i % 100 < 90), 0);
    let steps = |h: &Harness<'_, GausswerkApp>| h.state().session.history().done_names().count();
    assert_eq!(steps(&harness), 1);
    assert_eq!(
        harness.state().session.history().undo_name(),
        Some("Select by Attributes")
    );

    // And in the upper half: a Height rule, dragged on its histogram from
    // the middle past the right edge (no upper limit). The panel is small in
    // the test window: widgets are scrolled into view first (it animates).
    // Leaked: the node `scroll_into_view`'s finder returns borrows the label
    // for as long as it borrows the harness, which a local string doesn't live.
    let add: &'static str = format!("{} Add rule", icons::PLUS).leak();
    scroll_into_view(&mut harness, |h| h.get_by_label(add));
    harness.get_by_label(add).click();
    harness.step();
    harness.step();
    harness.get_by_label("Height").click();
    for _ in 0..5 {
        harness.step();
    }
    scroll_into_view(&mut harness, |h| h.get_by_label("Height histogram"));
    let histogram = harness.get_by_label("Height histogram").rect();
    drag(
        &mut harness,
        histogram.center(),
        histogram.right_center() + egui::vec2(20.0, 0.0),
    );
    wait_for_selection(&mut harness, |n| n < large);
    shot(&mut harness, "attributes_1_large_and_high");
    let upper = selected(&harness);
    assert!(
        upper.abs_diff(large / 2) <= large / 10,
        "{upper} of {large}"
    );
    // Height is along the scene's up axis, whichever way that is.
    let up = harness.state().camera.up.to_y_up().inverse() * glam::Vec3::Y;
    let height = |i: usize| glam::Vec3::from(doc(&harness).splats().positions[i]).dot(up);
    assert_eq!(selected_where(&harness, |i| height(i) < -0.1), 0);
    assert_eq!(steps(&harness), 1, "each change replaced the selection");

    // One undo takes it all back.
    key(&mut harness, Key::Z, Modifiers::COMMAND);
    assert_eq!(selected(&harness), 0);
}

#[test]
fn clicking_selects_the_splat_seen_then_the_ones_behind() {
    // Three splats on the view axis (the camera looks at the XY plane): a
    // faint one nearest the camera, then two opaque ones.
    let mut cloud = SplatCloud::with_capacity(3, 0);
    for z in [-0.5f32, 0.0, 0.5] {
        cloud.positions.push([0.0, 0.0, z]);
        cloud.scales.push([0.05f32.ln(); 3]);
        cloud.rotations.push([1.0, 0.0, 0.0, 0.0]);
        cloud.opacities.push(6.0);
        cloud.sh_dc.push([0.0; 3]);
    }
    let mut harness = or_skip!(harness_with(cloud.clone()));
    // Nearest first.
    let eye_z = harness.state().camera.eye().z;
    let order: Vec<usize> = if eye_z > 0.0 {
        vec![2, 1, 0]
    } else {
        vec![0, 1, 2]
    };
    cloud.opacities[order[0]] = (0.05f32 / 0.95).ln();
    harness.state_mut().set_cloud("test".into(), cloud);
    let camera = &mut harness.state_mut().camera;
    camera.pitch = 0.0;
    camera.yaw = std::f32::consts::PI;
    harness.step();
    assert_eq!(harness.state().camera.eye().z.signum(), eye_z.signum());

    // On Box Select, where the app starts.
    let at = screen_pos(&harness, glam::Vec3::ZERO);
    let only = |harness: &Harness<'_, GausswerkApp>, i: usize| {
        selected(harness) == 1 && doc(harness).is_selected(i)
    };
    // The first opaque splat is what's seen; clicking again goes back.
    click_at(&mut harness, at);
    assert!(only(&harness, order[1]), "{} selected", selected(&harness));
    click_at(&mut harness, at);
    assert!(only(&harness, order[0]));
    click_at(&mut harness, at);
    assert!(only(&harness, order[2]));
    // Somewhere else: nothing there, so Set clears the selection.
    let corner = at + egui::vec2(200.0, 100.0);
    click_at(&mut harness, corner);
    assert_eq!(selected(&harness), 0);
    // With rings, the nearest ring around the click comes first.
    key(&mut harness, Key::O, Modifiers::NONE);
    settle_plugins(&mut harness);
    click_at(&mut harness, at);
    assert!(only(&harness, order[0]));
    // A drag is a box again: all three.
    drag(
        &mut harness,
        at - egui::vec2(20.0, 20.0),
        at + egui::vec2(20.0, 20.0),
    );
    assert_eq!(selected(&harness), 3);
}

/// The selection lies in the active layer: a box selects there only, a
/// click on another layer's splat makes that layer active and selects it
/// there (undone, the selection goes back to the first layer), and a
/// Shift+click on one adds nothing.
#[test]
fn a_click_selects_in_the_layer_it_hits_and_a_box_in_the_active_one() {
    // Two splats, at x = -0.5 (layer 0) and x = 0.5 (moved to layer 1).
    let splat = |x: f32| {
        let mut cloud = SplatCloud::with_capacity(1, 0);
        cloud.positions.push([x, 0.0, 0.0]);
        cloud.scales.push([0.05f32.ln(); 3]);
        cloud.rotations.push([1.0, 0.0, 0.0, 0.0]);
        cloud.opacities.push(6.0);
        cloud.sh_dc.push([0.0; 3]);
        cloud
    };
    let mut both = splat(-0.5);
    both.append(&splat(0.5));
    let mut harness = or_skip!(harness_with(both));
    let hide = Edit::SetStates {
        splats: Splats::Indices(vec![1]),
        change: gw_core::StateChange::Delete,
    };
    make_edit(&mut harness, "Delete", hide);
    let add = Edit::AddLayer {
        name: "Right".into(),
        content: NewLayer::Splats(splat(0.5)),
        settings: Vec::new(),
        select: false,
    };
    make_edit(&mut harness, "Add", add);
    harness.step();
    assert_eq!(doc(&harness).active_layer(), 1);
    let (left, right) = (
        screen_pos(&harness, glam::Vec3::new(-0.5, 0.0, 0.0)),
        screen_pos(&harness, glam::Vec3::new(0.5, 0.0, 0.0)),
    );
    let only = |harness: &Harness<'_, GausswerkApp>, i: usize| {
        selected(harness) == 1 && doc(harness).is_selected(i)
    };

    // A box over both selects the active layer's splat.
    drag(
        &mut harness,
        left - egui::vec2(30.0, 30.0),
        right + egui::vec2(30.0, 30.0),
    );
    settle(&mut harness);
    assert!(only(&harness, 2), "{} selected", selected(&harness));
    // Shift+click on the other layer's splat: nothing added.
    set_modifiers(&mut harness, Modifiers::SHIFT);
    click_at(&mut harness, left);
    set_modifiers(&mut harness, Modifiers::NONE);
    assert!(only(&harness, 2));
    // A click on it: its layer is active, and it's selected.
    click_at(&mut harness, left);
    assert_eq!(doc(&harness).active_layer(), 0);
    assert!(only(&harness, 0));
    // Undone (the click, then clearing the first layer's selection).
    key(&mut harness, Key::Z, Modifiers::COMMAND);
    key(&mut harness, Key::Z, Modifiers::COMMAND);
    assert!(only(&harness, 2));
    assert_eq!(doc(&harness).active_layer(), 1);
}

/// Select Linked (Ctrl+L), Grow (+) and Shrink Selection (-) walk the
/// splats that touch, in a background job.
#[test]
fn linked_selection_follows_touching_splats() {
    // A row of five splats each touching the next, and two more far away.
    let mut cloud = SplatCloud::with_capacity(7, 0);
    for x in [0.0, 1.0, 2.0, 3.0, 4.0, 20.0, 21.0] {
        cloud.positions.push([x, 0.0, 0.0]);
        cloud.scales.push([0.3f32.ln(); 3]);
        cloud.rotations.push([1.0, 0.0, 0.0, 0.0]);
        cloud.opacities.push(4.0);
        cloud.sh_dc.push([0.0; 3]);
    }
    let mut harness = or_skip!(harness_with(cloud));
    let select = Edit::Select {
        splats: Splats::Indices(vec![0]),
        mode: SelectionMode::Set,
    };
    make_edit(&mut harness, "t", select);
    key(&mut harness, Key::L, Modifiers::COMMAND);
    finish_job(&mut harness);
    assert_eq!(selected(&harness), 5, "the row, not the pair");

    // A whole island has no edge to shrink from: leave out its end.
    let deselect = Edit::Select {
        splats: Splats::Indices(vec![4]),
        mode: SelectionMode::Subtract,
    };
    make_edit(&mut harness, "t", deselect);
    run_from_palette(&mut harness, "Shrink Selection");
    finish_job(&mut harness);
    assert_eq!(doc(&harness).selected_indices(), [0, 1, 2]);
    run_from_palette(&mut harness, "Grow Selection");
    finish_job(&mut harness);
    assert_eq!(doc(&harness).selected_indices(), [0, 1, 2, 3]);

    // Their keys: - and +, and for + also = and Shift with + (layouts
    // where + is Shift with =).
    key(&mut harness, Key::Minus, Modifiers::NONE);
    finish_job(&mut harness);
    assert_eq!(doc(&harness).selected_indices(), [0, 1, 2]);
    key(&mut harness, Key::Plus, Modifiers::NONE);
    finish_job(&mut harness);
    assert_eq!(doc(&harness).selected_indices(), [0, 1, 2, 3]);
    key(&mut harness, Key::Minus, Modifiers::NONE);
    finish_job(&mut harness);
    key(&mut harness, Key::Equals, Modifiers::NONE);
    finish_job(&mut harness);
    assert_eq!(doc(&harness).selected_indices(), [0, 1, 2, 3]);
    key(&mut harness, Key::Plus, Modifiers::SHIFT);
    finish_job(&mut harness);
    assert_eq!(doc(&harness).selected_indices(), [0, 1, 2, 3, 4]);
    // The interface's zoom keeps Ctrl with + and -.
    let zoom = harness.ctx.zoom_factor();
    key(&mut harness, Key::Plus, Modifiers::COMMAND);
    finish_job(&mut harness);
    assert_eq!(doc(&harness).selected_indices(), [0, 1, 2, 3, 4]);
    assert!(harness.ctx.zoom_factor() > zoom);

    key(&mut harness, Key::Z, Modifiers::COMMAND);
    assert_eq!(
        doc(&harness).selected_indices(),
        [0, 1, 2, 3],
        "one undo step each"
    );
}

/// A floor of flat splats in z = 0 from -1 to 1, then a box of side 0.6
/// standing on it, made of flat splats on its top and sides, darker:
/// returns the splats and how many are the floor's.
fn box_on_floor() -> (SplatCloud, usize) {
    let mut cloud = SplatCloud::with_capacity(0, 0);
    let add = |cloud: &mut SplatCloud, at: Vec3, normal: Vec3, gray: f32| {
        let q = glam::Quat::from_rotation_arc(Vec3::Z, normal);
        cloud.positions.push(at.into());
        cloud
            .scales
            .push([0.08f32.ln(), 0.08f32.ln(), 0.004f32.ln()]);
        cloud.rotations.push([q.w, q.x, q.y, q.z]);
        cloud.opacities.push(4.0);
        cloud
            .sh_dc
            .push([(gray - 0.5) / gw_core::encoding::SH_C0; 3]);
    };
    let steps = |from: f32, to: f32| {
        let n = ((to - from) / 0.1).round() as i32;
        (0..=n).map(move |k| from + k as f32 * 0.1)
    };
    for x in steps(-1.0, 1.0) {
        for y in steps(-1.0, 1.0) {
            add(&mut cloud, Vec3::new(x, y, 0.0), Vec3::Z, 0.7);
        }
    }
    let floor = cloud.len();
    for a in steps(-0.3, 0.3) {
        for b in steps(-0.3, 0.3) {
            add(&mut cloud, Vec3::new(a, b, 0.6), Vec3::Z, 0.2);
        }
        for h in steps(0.1, 0.5) {
            add(&mut cloud, Vec3::new(a, -0.3, h), Vec3::NEG_Y, 0.2);
            add(&mut cloud, Vec3::new(a, 0.3, h), Vec3::Y, 0.2);
            add(&mut cloud, Vec3::new(-0.3, a, h), Vec3::NEG_X, 0.2);
            add(&mut cloud, Vec3::new(0.3, a, h), Vec3::X, 0.2);
        }
    }
    (cloud, floor)
}

/// Separate: the splats under a stroke are striped in its color while it's
/// painted and after, selected ones too.
#[test]
fn separate_marks_what_a_stroke_paints() {
    let (cloud, _) = box_on_floor();
    let mut harness = or_skip!(harness_with(cloud));
    select_in_yellow(&mut harness);
    {
        let camera = &mut harness.state_mut().camera;
        camera.target = Vec3::new(0.0, 0.0, 0.3);
        camera.distance = 4.0;
        if camera.eye().z < 0.0 {
            camera.yaw = 0.0;
        }
    }
    harness.step();
    pick_tool(&mut harness, "Separate");
    // How much greener than red the pixels around a point are.
    let greens = |harness: &mut Harness<'_, GausswerkApp>, at: Pos2| -> Vec<i32> {
        let image = harness.render().expect("render");
        let p = at * harness.ctx.pixels_per_point();
        let (x, y) = (p.x as u32, p.y as u32);
        (y - 8..y + 8)
            .flat_map(|y| (x - 8..x + 8).map(move |x| (x, y)))
            .map(|(x, y)| {
                let [r, g, ..] = image.get_pixel(x, y).0;
                i32::from(g) - i32::from(r)
            })
            .collect()
    };
    let mean = |greens: &[i32]| greens.iter().sum::<i32>() / greens.len() as i32;
    // Along the floor beside the box: looked at halfway, clear of the brush's
    // circle at the end.
    let a = screen_pos(&harness, Vec3::new(0.7, -0.8, 0.0));
    let b = screen_pos(&harness, Vec3::new(0.7, 0.8, 0.0));
    let halfway = a + (b - a) * 0.5;
    for all_selected in [false, true] {
        if all_selected {
            // Drops the first stroke and its tint.
            key(&mut harness, Key::Escape, Modifiers::NONE);
            key(&mut harness, Key::A, Modifiers::COMMAND);
            settle(&mut harness);
            assert_eq!(selected(&harness), doc(&harness).len());
        }
        let before = mean(&greens(&mut harness, halfway));
        press_and_move(&mut harness, a, b);
        for _ in 0..4 {
            harness.step();
        }
        let during = greens(&mut harness, halfway);
        shot(&mut harness, &format!("separate_tint_{all_selected}"));
        let (greener, spread) = (
            mean(&during) - before,
            during.iter().max().unwrap() - during.iter().min().unwrap(),
        );
        assert!(greener > 25, "{greener} greener");
        assert!(spread > 60, "stripes, not a flat color: {spread} apart");
        release(&mut harness, b);
        settle(&mut harness);
        harness.step();
        let after = greens(&mut harness, halfway);
        let off = after.iter().zip(&during).map(|(a, d)| (a - d).abs()).max();
        assert!(off <= Some(4), "{off:?} off what it was during the stroke");
    }
}

/// Separate: a stroke on a box and one (Ctrl) on the floor around it
/// select the box, as one undo step.
#[test]
fn separate_selects_a_box_apart_from_its_floor() {
    let (cloud, floor) = box_on_floor();
    let mut harness = or_skip!(harness_with(cloud));
    {
        // Looking down at the box's top.
        let camera = &mut harness.state_mut().camera;
        camera.target = Vec3::new(0.0, 0.0, 0.3);
        camera.distance = 4.0;
        if camera.eye().z < 0.0 {
            camera.yaw = 0.0;
        }
        assert!(camera.eye().z > 0.0, "the camera looks at the top");
    }
    harness.step();
    pick_tool(&mut harness, "Separate");
    let at = |harness: &Harness<'_, GausswerkApp>, x, y, z| screen_pos(harness, Vec3::new(x, y, z));
    let (a, b) = (at(&harness, -0.2, -0.2, 0.6), at(&harness, 0.2, 0.2, 0.6));
    drag(&mut harness, a, b);
    assert_eq!(selected(&harness), 0, "one side alone splits nothing");

    set_modifiers(&mut harness, Modifiers::COMMAND);
    let (a, b) = (at(&harness, 0.8, -0.8, 0.0), at(&harness, 0.8, 0.8, 0.0));
    drag(&mut harness, a, b);
    set_modifiers(&mut harness, Modifiers::NONE);
    harness.step();
    finish_job(&mut harness);
    harness.step();
    shot(&mut harness, "separate");

    let d = doc(&harness);
    let on_box = (floor..d.len()).filter(|&i| d.is_selected(i)).count();
    let on_floor = (0..floor).filter(|&i| d.is_selected(i)).count();
    let top = (floor..d.len()).filter(|&i| d.splats().positions[i][2] > 0.55);
    assert!(
        top.clone().all(|i| d.is_selected(i)),
        "the top, where the stroke was"
    );
    assert!(
        on_box * 10 >= (d.len() - floor) * 8,
        "{on_box} of {} box splats",
        d.len() - floor
    );
    assert!(on_floor * 20 <= floor, "{on_floor} of {floor} floor splats");

    // An object stroke on the floor's far side takes that side in too: a
    // second split, a second undo step.
    let first = selected(&harness);
    let (a, b) = (at(&harness, -0.8, -0.8, 0.0), at(&harness, -0.8, 0.8, 0.0));
    drag(&mut harness, a, b);
    harness.step();
    finish_job(&mut harness);
    harness.step();
    let second = selected(&harness);
    assert!(second > first, "{second} after {first}");

    // Undo steps back through the splits, taking their strokes with them,
    // and redo forward again.
    let mut press = |key_pressed, expected, what: &str| {
        key(&mut harness, key_pressed, Modifiers::COMMAND);
        harness.step();
        assert_eq!(selected(&harness), expected, "{what}");
    };
    press(Key::Z, first, "undo the second split");
    press(Key::Z, 0, "undo the first");
    press(Key::Y, first, "redo the first");
    press(Key::Y, second, "redo the second");
}
