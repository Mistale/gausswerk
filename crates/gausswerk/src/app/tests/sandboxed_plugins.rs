//! Sandboxed plugins in the app, on the example's (`plugins/wasm-example`): panels, formats,
//! jobs, tools, keys, settings, installing.

use super::*;

/// Steps `frames` frames, each once the sandboxed plugins have answered
/// what the frames before asked: their calls run on threads of their own,
/// and an answer is used in the frame after it comes.
fn step_answered(harness: &mut Harness<'_, GausswerkApp>, frames: usize) {
    for _ in 0..frames {
        gw_plugin_wasm::wait_for_calls();
        harness.step();
    }
}

/// A sandboxed plugin's panel in the real app: drawn in the column (with an
/// image of its own), its preview (colors and a box in the scene)
/// rendered, its selection undone.
#[test]
fn a_sandboxed_plugins_panel_previews_and_selects_in_the_app() {
    let Some(component) = wasm_example() else {
        return;
    };
    // The left half of the grid faint (2% opaque).
    let mut cloud = grid_cloud();
    for (p, o) in cloud.positions.iter().zip(&mut cloud.opacities) {
        if p[0] < 0.0 {
            *o = -4.0;
        }
    }
    let mut harness = or_skip!(harness_with(cloud));
    let host = gw_plugin_wasm::PluginHost::new(Default::default()).expect("the host starts");
    let app = harness.state_mut();
    app.registry
        .register(host.load(component).expect("it loads"));
    app.show_panel("gausswerk.example/filter");
    step_answered(&mut harness, 2);
    harness.get_by_label("5,000 of 10,000 splats below");
    // An image the plugin made, uploaded through the app's renderer.
    harness.get_by_label("Where the splats below are");

    // The preview's red: the faint splats hardly show, but the box around
    // them does.
    let red = [1.0, 0.15, 0.1];
    let before = pixels_near(&mut harness, red);
    harness.get_by_label("Show").click();
    step_answered(&mut harness, 3);
    assert!(harness.state().session.shared.splat_colors.is_some());
    let after = pixels_near(&mut harness, red);
    assert!(after > before + 200, "{before} → {after} red pixels");
    shot(&mut harness, "sandboxed_panel_preview");
    // A sandboxed panel's colors go when it closes too, and come back when
    // it opens.
    harness.state_mut().command_panel.close_command();
    harness.run_steps(2);
    assert!(harness.state().session.shared.splat_colors.is_none());
    harness.state_mut().show_panel("gausswerk.example/filter");
    step_answered(&mut harness, 2);
    assert!(harness.state().session.shared.splat_colors.is_some());

    // Its main action is the app's button; once its answer has come, the
    // panel folds to its result.
    harness.get_by_label("Select Enter").click();
    step_answered(&mut harness, 4);
    assert_eq!(doc(&harness).selected_count(), 5_000);
    let applied = format!("{} Opacity Filter", gw_plugin_api::icons::CHECK);
    harness.get_by_label(&applied).click();
    step_answered(&mut harness, 12);
    // A changed setting offers Update, which replaces the result.
    harness.get_by_label("Show").click();
    step_answered(&mut harness, 3);
    let steps = |harness: &Harness<'_, GausswerkApp>| {
        harness.state().session.history().done_names().count()
    };
    let before = steps(&harness);
    harness.get_by_label("Update Enter").click();
    step_answered(&mut harness, 4);
    assert_eq!(doc(&harness).selected_count(), 5_000);
    assert_eq!(steps(&harness), before);
    harness.get_by_label(&applied);
    key(&mut harness, Key::Z, Modifiers::COMMAND);
    harness.step();
    assert_eq!(doc(&harness).selected_count(), 0);
    assert!(harness.state().session.shared.splat_colors.is_none());
    assert!(pixels_near(&mut harness, red) <= before + 20);
}

/// A sandboxed panel's sliders that make a selection again
/// (`editing.replace-step`): one undo step however often they move, by the
/// plugin's own edits and by a GPU filter, adding to what was selected
/// before, until something else changes the document.
#[test]
fn a_sandboxed_panels_sliders_replace_their_selection_in_the_app() {
    let Some(component) = wasm_example() else {
        return;
    };
    // Brighter from the first splat to the last, by a gray level each.
    let mut cloud = grid_cloud();
    let total = cloud.len();
    for (i, dc) in cloud.sh_dc.iter_mut().enumerate() {
        *dc = [(i as f32 / total as f32 - 0.5) * 3.0; 3];
    }
    let mut harness = or_skip!(harness_with(cloud));
    register_wasm_example(harness.state_mut(), component);
    // The brightest splat, selected before.
    let brightest = total - 1;
    let select = Edit::Select {
        splats: gw_core::Splats::Indices(vec![brightest as u32]),
        mode: SelectionMode::Set,
    };
    harness.state_mut().edit("Select One", select);
    harness
        .state_mut()
        .show_panel("gausswerk.example/brightness");
    step_answered(&mut harness, 2);
    harness.get_by_label("Measure").click();
    step_answered(&mut harness, 12);

    // The slider on the line below its label.
    let slide = |harness: &mut Harness<'_, GausswerkApp>, label: &str, to: f32| {
        let below = harness.get_by_label(label).rect().bottom();
        let sliders = harness.get_all_by_role(egui::accesskit::Role::Slider);
        let rect = sliders
            .map(|s| s.rect())
            .filter(|r| r.center().y > below - 12.0)
            .min_by(|a, b| a.top().total_cmp(&b.top()))
            .expect("a slider");
        let at = |t: f32| pos2(rect.left() + t * rect.width(), rect.center().y);
        drag(harness, at(0.5), at(to));
        step_answered(harness, 4);
        settle(harness);
        step_answered(harness, 2);
    };
    let names = |harness: &Harness<'_, GausswerkApp>| -> Vec<String> {
        let names = harness.state().session.history().done_names();
        names.map(str::to_owned).collect()
    };
    let by_slider = "Select by Brightness";
    slide(&mut harness, "Darkest %", 0.2);
    let few = doc(&harness).selected_count();
    assert!((1..total / 2).contains(&few), "{few}");
    assert!(doc(&harness).is_selected(0) && doc(&harness).is_selected(brightest));
    assert_eq!(names(&harness), ["Select One", by_slider]);
    slide(&mut harness, "Darkest %", 0.4);
    let more = doc(&harness).selected_count();
    assert!(more > few, "{more} after {few}");
    slide(&mut harness, "Darkest %", 0.2);
    assert!(
        doc(&harness).selected_count() < more,
        "not added to the last"
    );

    // The filter replaces the other slider's, and that the filter's.
    slide(&mut harness, "Brighter than", 0.8);
    assert!(!doc(&harness).is_selected(0) && doc(&harness).is_selected(brightest));
    assert_eq!(names(&harness), ["Select One", by_slider]);
    slide(&mut harness, "Darkest %", 0.2);
    assert!(doc(&harness).is_selected(0) && !doc(&harness).is_selected(brightest - 1));
    assert_eq!(names(&harness), ["Select One", by_slider]);

    // After another edit, or once it's kept, a step of its own.
    key(&mut harness, Key::H, Modifiers::NONE);
    harness.step();
    let hidden = names(&harness);
    assert_eq!(hidden.len(), 3, "{hidden:?}");
    slide(&mut harness, "Darkest %", 0.4);
    assert_eq!(names(&harness).len(), 4);
    harness.get_by_label("Keep").click();
    step_answered(&mut harness, 3);
    slide(&mut harness, "Brighter than", 0.8);
    assert_eq!(names(&harness).len(), 5);
}

/// The example's Select by Range in a scene of two layers: what it shows and
/// selects are the active layer's splats, whatever its histogram was measured of,
/// and as many as it says, with frames drawn while the plugin still works.
#[test]
fn a_sandboxed_panels_range_selects_in_the_active_layer() {
    let Some(component) = wasm_example() else {
        return;
    };
    // Brighter from the first splat to the last, in both layers.
    let mut cloud = grid_cloud();
    let total = cloud.len();
    for (i, dc) in cloud.sh_dc.iter_mut().enumerate() {
        *dc = [(i as f32 / total as f32 - 0.5) * 3.0; 3];
    }
    let mut harness = or_skip!(harness_with(cloud));
    register_wasm_example(harness.state_mut(), component);
    // As bright as its copy: counting both would show as twice as many.
    let copy = Edit::DuplicateLayer { layer: 0 };
    harness.state_mut().edit("Duplicate", copy);
    harness.state_mut().set_active_layer(0);
    harness.state_mut().show_panel("gausswerk.example/range");
    step_answered(&mut harness, 2);
    harness.get_by_role(egui::accesskit::Role::ComboBox).click();
    step_answered(&mut harness, 3);
    harness.get_by_label("Brightness").click();
    step_answered(&mut harness, 12);
    harness.get_by_label("10,000 of 10,000 in range");

    let steps = harness.state().session.history().done_names().count();
    for (from, to) in [(0.4, 0.6), (0.6, 0.8)] {
        let rect = harness.get_by_label("Brightness").rect();
        let at = |t: f32| pos2(rect.left() + t * rect.width(), rect.center().y);
        // Without waiting for the plugin between the moves.
        drag(&mut harness, at(from), at(to));
        step_answered(&mut harness, 6);
        settle(&mut harness);
        step_answered(&mut harness, 2);
        let doc = doc(&harness);
        let selected = doc.selected_count();
        assert!((1..total / 2).contains(&selected), "{selected}");
        let mut layers = (doc.layer_of().iter().zip(doc.states())).filter(|(_, s)| s.is_selected());
        assert!(layers.all(|(layer, _)| *layer == 0));
        let count = format!("{},{:03}", selected / 1000, selected % 1000);
        for said in [
            format!("{count} selected"),
            format!("{count} of 10,000 in range"),
        ] {
            let shown = harness
                .get_all_by(|node| node.label().or(node.value()).unwrap_or_default() == said);
            assert!(shown.count() > 0, "the panel doesn't say {said}");
        }
        let now = harness.state().session.history().done_names().count();
        assert_eq!(now, steps + 1, "one undo step");
    }
}

/// A sandboxed panel's filter previewed while its slider is dragged
/// (`editing.replace-preview`): shown on the selection without the last
/// result, which it replaces once the slider is let go.
#[test]
fn a_sandboxed_panels_filter_is_previewed_while_its_slider_is_dragged() {
    let Some(component) = wasm_example() else {
        return;
    };
    // Brighter from the first splat to the last.
    let mut cloud = grid_cloud();
    let total = cloud.len();
    for (i, dc) in cloud.sh_dc.iter_mut().enumerate() {
        *dc = [(i as f32 / total as f32 - 0.5) * 3.0; 3];
    }
    let mut harness = or_skip!(harness_with(cloud));
    register_wasm_example(harness.state_mut(), component);
    harness
        .state_mut()
        .show_panel("gausswerk.example/brightness");
    step_answered(&mut harness, 2);
    let slider = harness.get_by_role(egui::accesskit::Role::Slider).rect();
    let at = |t: f32| pos2(slider.left() + t * slider.width(), slider.center().y);
    let press = |harness: &mut Harness<'_, GausswerkApp>, pos, pressed| {
        harness.event(Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
        step_answered(harness, 3);
    };
    let slide = |harness: &mut Harness<'_, GausswerkApp>, from: f32, to: f32| {
        harness.event(Event::PointerMoved(at(from)));
        harness.step();
        press(harness, at(from), true);
        for t in [(from + to) / 2.0, to] {
            harness.event(Event::PointerMoved(at(t)));
            step_answered(harness, 3);
            // Shown, still dragged, and nothing selected yet.
            let app = harness.state();
            let pending = app.selecting.pending.as_ref().expect("a preview");
            assert!(!pending.finished);
            assert_eq!(pending.mode, SelectionMode::Add);
            assert_eq!(doc(harness).selected_count(), 0);
        }
        press(harness, at(to), false);
        settle(harness);
        step_answered(harness, 2);
        doc(harness).selected_count()
    };
    let few = slide(&mut harness, 0.5, 0.7);
    assert!((1..total).contains(&few), "{few}");
    let steps = |h: &Harness<'_, GausswerkApp>| h.state().session.history().done_names().count();
    assert_eq!(steps(&harness), 1);
    // The last result is taken back while it's dragged again.
    let fewer = slide(&mut harness, 0.7, 0.75);
    assert!((1..few).contains(&fewer), "{fewer} after {few}");
    assert_eq!(steps(&harness), 1);
    // As it is once undone and redone.
    harness.state_mut().undo();
    step_answered(&mut harness, 2);
    assert_eq!(doc(&harness).selected_count(), 0);
    harness.state_mut().redo();
    step_answered(&mut harness, 2);
    assert_eq!(doc(&harness).selected_count(), fewer);
    let fewest = slide(&mut harness, 0.75, 0.8);
    assert!((1..fewer).contains(&fewest), "{fewest} after {fewer}");
    assert_eq!(steps(&harness), 1);

    // Closed while it's dragged, it lets go of the scene.
    harness.event(Event::PointerMoved(at(0.8)));
    harness.step();
    press(&mut harness, at(0.8), true);
    harness.event(Event::PointerMoved(at(0.6)));
    step_answered(&mut harness, 3);
    assert!(!harness.state().can_edit());
    harness.state_mut().command_panel.close_page();
    step_answered(&mut harness, 3);
    assert!(harness.state().can_edit());
}

/// A plugin dropped on the window is installed: copied into the plugins
/// folder and asked about, and once allowed, registered at once.
#[test]
fn a_plugin_dropped_on_the_window_is_installed_and_asked_about() {
    let Some(component) = wasm_example() else {
        return;
    };
    let mut harness = or_skip!(harness());
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/sandboxed-tests/dropped-in-app");
    let _ = std::fs::remove_dir_all(&dir);
    let host = gw_plugin_wasm::PluginHost::new(Default::default()).expect("the host starts");
    let app = harness.state_mut();
    app.plugins.sandboxed = super::sandboxed::SandboxedPlugins::load(
        host,
        &[],
        Some(dir.clone()),
        &mut app.registry,
        &mut app.plugins.approvals,
    );
    let name = "WebAssembly Example";
    let registered = |app: &GausswerkApp| app.registry.plugins().any(|p| p.name == name);
    assert!(!registered(harness.state()));

    let dropped = DroppedPath::handle(component);
    harness.input_mut().dropped_files.push(dropped);
    harness.run_steps(2);
    assert!(dir.join("gw_wasm_example.wasm").is_file(), "copied");
    // Not taken for a file to open as well.
    assert_eq!(
        harness.state().toasts.status,
        format!("Installed the plugin {name}: it loads once you allow it.")
    );
    harness.get_by_label("Plugins asking for rights");
    assert!(!registered(harness.state()), "not before it's allowed");
    harness.get_by_label("Allow").click();
    step_answered(&mut harness, 2);
    assert!(registered(harness.state()));
    assert!(
        harness
            .query_by_label("Plugins asking for rights")
            .is_none()
    );
    // Its pages open when asked for.
    assert_eq!(harness.state().command_panel.page(), None);
}

/// A plugin registered once the app runs, as on the web at every start,
/// opens none of its pages: the welcome screen keeps the column's room.
#[test]
fn a_plugin_of_an_earlier_session_opens_no_page_at_start_up() {
    let Some(component) = wasm_example() else {
        return;
    };
    let mut harness = or_skip!(empty_harness());
    let host = gw_plugin_wasm::PluginHost::new(Default::default()).expect("the host starts");
    let app = harness.state_mut();
    app.register_late(host.load(component).expect("it loads"));
    step_answered(&mut harness, 2);
    let app = harness.state_mut();
    assert!(
        app.registry
            .panel_with_id("gausswerk.example/isolated")
            .is_some()
    );
    assert_eq!(app.command_panel.page(), None);
    assert!(!app.column_shown());
}

/// A sandboxed plugin under another id, as the app registers no two with the
/// same one.
struct Copy(gw_plugin_wasm::WasmPlugin);

impl gw_plugin_api::Plugin for Copy {
    fn id(&self) -> &str {
        "gausswerk.example-copy"
    }

    fn name(&self) -> &str {
        self.0.name()
    }

    fn register(&self, registry: &mut gw_plugin_api::Registry) {
        self.0.register(registry);
    }
}

/// A sandboxed plugin removed, or no longer allowed, in the Plugins window
/// is taken out of the app at once: the tools after it in the registry
/// keep working at their new places, and its own tool, active, gives way
/// to the app's.
#[test]
fn a_plugin_removed_or_no_longer_allowed_is_taken_out_at_once() {
    use super::sandboxed::Decision;
    let Some(component) = wasm_example() else {
        return;
    };
    let mut harness = or_skip!(harness());
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/sandboxed-tests/removed-in-app");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(component, dir.join("example.wasm")).unwrap();
    let host = gw_plugin_wasm::PluginHost::new(Default::default()).expect("the host starts");
    let app = harness.state_mut();
    app.plugins.sandboxed = super::sandboxed::SandboxedPlugins::load(
        host,
        &[],
        Some(dir.clone()),
        &mut app.registry,
        &mut app.plugins.approvals,
    );
    app.decide_plugin(Decision::Allow(0));
    // Another copy registered after it, natively, whose tool is active.
    let host = gw_plugin_wasm::PluginHost::new(Default::default()).expect("the host starts");
    let copy = host.load(component).expect("it loads");
    app.registry.register(Copy(copy));
    let name = "WebAssembly Example";
    let copies = |app: &GausswerkApp| app.registry.plugins().filter(|p| p.name == name).count();
    assert_eq!(copies(app), 2);
    let brushes = |app: &mut GausswerkApp| -> Vec<usize> {
        let tools = app.registry.tools_mut().iter().enumerate();
        tools
            .filter(|(_, t)| t.about().name == "Erase Brush")
            .map(|(i, _)| i)
            .collect()
    };
    let last = brushes(app).last().copied();
    app.set_tool(last);
    step_answered(&mut harness, 2);

    harness.state_mut().decide_plugin(Decision::Remove(0));
    step_answered(&mut harness, 2);
    let app = harness.state_mut();
    assert_eq!(copies(app), 1);
    let first = brushes(app).first().copied();
    assert_eq!(app.tool.active, first, "moved down");
    assert_eq!(app.active_tool_name().as_deref(), Some("Erase Brush"));
    assert_eq!(app.toasts.status, format!("Removed the plugin {name}."));

    // Installed and allowed again, after the other copy: its brush, active,
    // gives way to the app's selection tool once it's no longer allowed.
    app.install_plugin(component);
    app.decide_plugin(Decision::Allow(1));
    assert_eq!(copies(app), 2);
    let last = brushes(app).last().copied();
    app.set_tool(last);
    step_answered(&mut harness, 2);
    harness.state_mut().decide_plugin(Decision::Revoke(1));
    step_answered(&mut harness, 2);
    let app = harness.state_mut();
    assert_eq!(copies(app), 1);
    let rest = app.rest_tool();
    assert_eq!(app.tool.active, rest);
    assert_ne!(app.active_tool_name().as_deref(), Some("Erase Brush"));
    std::fs::remove_dir_all(&dir).ok();
}

/// A sandboxed plugin reloaded in the Plugins window takes the running
/// one's place at once: its tool, active, stays active, and its page stays
/// open if it was.
#[test]
fn a_plugin_reloaded_takes_the_running_ones_place_at_once() {
    use super::sandboxed::Decision;
    let Some(component) = wasm_example() else {
        return;
    };
    let mut harness = or_skip!(harness());
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/sandboxed-tests/reloaded-in-app");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(component, dir.join("example.wasm")).unwrap();
    let host = gw_plugin_wasm::PluginHost::new(Default::default()).expect("the host starts");
    let app = harness.state_mut();
    app.plugins.sandboxed = super::sandboxed::SandboxedPlugins::load(
        host,
        &[],
        Some(dir.clone()),
        &mut app.registry,
        &mut app.plugins.approvals,
    );
    app.decide_plugin(Decision::Allow(0));
    let name = "WebAssembly Example";
    let keys = |app: &GausswerkApp| -> Vec<_> {
        let plugins = app.registry.plugins().filter(|p| p.name == name);
        plugins.map(|p| p.key).collect()
    };
    let before = keys(app);
    assert_eq!(before.len(), 1);
    let brush = (app.registry.tools_mut().iter()).position(|t| t.about().name == "Erase Brush");
    app.set_tool(brush);
    app.show_panel("gausswerk.example/isolated");
    step_answered(&mut harness, 2);

    harness.state_mut().decide_plugin(Decision::Reload(0));
    step_answered(&mut harness, 2);
    let app = harness.state_mut();
    let after = keys(app);
    assert_eq!(after.len(), 1);
    assert_ne!(after, before, "another instance");
    assert_eq!(app.active_tool_name().as_deref(), Some("Erase Brush"));
    assert_eq!(app.toasts.status, format!("Reloaded the plugin {name}."));
    let isolated = super::column::Page::Panel("gausswerk.example/isolated".into());
    assert_eq!(app.command_panel.page(), Some(&isolated));

    app.command_panel.close_page();
    app.decide_plugin(Decision::Reload(0));
    step_answered(&mut harness, 2);
    let app = harness.state_mut();
    assert_ne!(keys(app), after, "another instance");
    assert_eq!(app.command_panel.page(), None);
    std::fs::remove_dir_all(&dir).ok();
}

/// The example sandboxed plugin, registered in the app as one installed while
/// it runs.
pub(super) fn register_wasm_example(app: &mut GausswerkApp, component: &std::path::Path) {
    let host = gw_plugin_wasm::PluginHost::new(Default::default()).expect("the host starts");
    app.register_late(host.load(component).expect("it loads"));
}

/// The example's Layers panel makes a crop volume the active object, with its
/// layer, and follows one made active elsewhere. The two volumes are in the same
/// place, so what transforms act on doesn't tell them apart.
#[test]
fn a_sandboxed_panel_picks_a_crop_volume_and_follows_the_active_object() {
    use egui_kittest::kittest::NodeT as _;
    use gw_core::crop::{Crop, CropShape};
    use gw_plugin_api::ActiveObject;
    let Some(component) = wasm_example() else {
        return;
    };
    let mut harness = or_skip!(harness());
    let app = harness.state_mut();
    register_wasm_example(app, component);
    let mut crop = Crop::around(CropShape::Box, Vec3::splat(-1.0), Vec3::splat(1.0));
    crop.volumes.push(crop.volumes[0]);
    let crop = Edit::ChangeLayer {
        layer: 0,
        change: LayerChange::Crop(Some(crop)),
    };
    assert!(app.edit("Crop", crop));
    assert!(app.edit("Duplicate Layer", Edit::DuplicateLayer { layer: 0 }));
    app.set_active_layer(1);
    app.show_panel("gausswerk.example/layers");
    step_answered(&mut harness, 4);

    let volume = |volume| ActiveObject::CropVolume { layer: 0, volume };
    // Layer 0's: under layer 1, which is on top.
    let picked = |harness: &Harness<'_, GausswerkApp>| {
        ["Crop box 1", "Crop box 2"].map(|label| {
            let lines = harness.get_all_by_label(label);
            let line = lines.max_by(|a, b| a.rect().top().total_cmp(&b.rect().top()));
            let line = line.expect("layer 0's volume");
            line.accesskit_node().toggled() == Some(egui::accesskit::Toggled::True)
        })
    };
    assert_eq!(picked(&harness), [false, false]);
    let first = harness
        .get_all_by_label("Crop box 1")
        .max_by(|a, b| a.rect().top().total_cmp(&b.rect().top()))
        .expect("layer 0's volume");
    first.click();
    step_answered(&mut harness, 4);
    let session = &harness.state().session;
    assert_eq!(session.active_object(), Some(volume(0)));
    assert_eq!(doc(&harness).active_layer(), 0);
    assert_eq!(picked(&harness), [true, false]);

    harness.state_mut().set_active_object(volume(1));
    step_answered(&mut harness, 4);
    assert_eq!(picked(&harness), [false, true]);
}

/// A sandboxed plugin's file format opens a file in the real app: read on
/// the loader's worker thread, in an instance of its own.
#[test]
fn a_sandboxed_plugins_format_opens_a_file_in_the_app() {
    let Some(component) = wasm_example() else {
        return;
    };
    let mut harness = or_skip!(harness());
    register_wasm_example(harness.state_mut(), component);
    let path = temp_path("square.xyz");
    let square = "# a red square\n0 0 0 255 0 0\n1 0 0 255 0 0\n0 1 0 255 0 0\n1 1 0 255 0 0\n";
    std::fs::write(&path, square).unwrap();
    let ctx = harness.ctx.clone();
    harness
        .state_mut()
        .loader
        .load_path(&ctx, path.clone(), LoadMode::Open);
    finish_files(&mut harness);
    std::fs::remove_file(&path).ok();

    let doc = doc(&harness);
    assert_eq!(doc.splats().len(), 4);
    assert_eq!(doc.splats().positions[3], [1.0, 1.0, 0.0]);
    let red = 0.5 + gw_core::encoding::SH_C0 * doc.splats().sh_dc[0][0];
    assert!((red - 1.0).abs() < 1e-5, "{red}");
}

/// A sandboxed plugin's mesh format imports a mesh list in the real app:
/// the STL files it names fetched from the list's folder (the loader hands
/// the format the file's path), but not from the folder above.
#[test]
fn a_sandboxed_plugins_mesh_format_imports_a_mesh_with_its_files() {
    let Some(component) = wasm_example() else {
        return;
    };
    let mut harness = or_skip!(harness());
    register_wasm_example(harness.state_mut(), component);
    let root = temp_path("mesh");
    let dir = root.join("model");
    std::fs::create_dir_all(dir.join("parts")).unwrap();
    let triangle = "solid tri\nfacet normal 0 0 1\nouter loop\n\
        vertex 0 0 0\nvertex 1 0 0\nvertex 0 1 0\nendloop\nendfacet\nendsolid\n";
    std::fs::write(dir.join("parts/tri.stl"), triangle).unwrap();
    std::fs::write(root.join("outside.stl"), triangle).unwrap();
    let list = dir.join("scene.gwlist");
    std::fs::write(
        &list,
        "gwlist\ncolor 0 255 0\nstl parts/tri.stl\nstl parts/tri.stl 2 0 0\n",
    )
    .unwrap();
    let escape = dir.join("escape.gwlist");
    std::fs::write(&escape, "gwlist\nstl ../outside.stl\n").unwrap();
    let ctx = harness.ctx.clone();
    harness
        .state_mut()
        .loader
        .load_path(&ctx, list, LoadMode::Open);
    finish_files(&mut harness);

    let d = doc(&harness);
    let scene = d.layers()[0].mesh_scene().expect("a mesh layer");
    assert_eq!(scene.nodes.len(), 2);
    assert_eq!(scene.stats().triangles, 2);
    let mesh = scene.nodes[0].mesh.as_ref().unwrap();
    assert_eq!(mesh.primitives[0].material.base_color, [0.0, 1.0, 0.0, 1.0]);

    harness
        .state_mut()
        .loader
        .load_path(&ctx, escape, LoadMode::Open);
    finish_files(&mut harness);
    std::fs::remove_dir_all(&root).ok();
    let status = &harness.state().toasts.status;
    assert!(status.contains("`..` leads out of the folder"), "{status}");
    assert_eq!(
        doc(&harness).layers()[0].mesh_scene().unwrap().nodes.len(),
        2
    );
}

/// A sandboxed plugin's panel chains what it hears back in the real app:
/// its job runs in the background and hands back what it found, its
/// `answered` asks the GPU how bright that is, and its buttons select and
/// delete it, each one undoable edit.
#[test]
fn a_sandboxed_plugins_job_and_gpu_work_chain_in_the_app() {
    let Some(component) = wasm_example() else {
        return;
    };
    // The grid's splats are 0.02 apart, within the panel's 0.05, but for
    // the one moved away.
    let mut cloud = grid_cloud();
    cloud.positions[0] = [0.0, 0.0, 5.0];
    let mut harness = or_skip!(harness_with(cloud));
    let app = harness.state_mut();
    register_wasm_example(app, component);
    app.show_panel("gausswerk.example/isolated");
    // The panel draws once the plugin has answered, on its thread.
    step_answered(&mut harness, 2);
    harness.get_by_label("Find Isolated").click();
    // The click's frame, which sends the call at its end, and the next,
    // which starts the job its answer asks for.
    step_answered(&mut harness, 2);
    assert!(
        harness.state().jobs.running().is_some(),
        "running in the background"
    );
    finish_job(&mut harness);
    // Its end, then the brightness the GPU reads back, each heard a frame
    // or more after it's asked.
    for _ in 0..200 {
        if harness.query_by_label("Found 1.").is_some() {
            break;
        }
        step_answered(&mut harness, 1);
    }
    harness.get_by_label("Found 1.");
    harness.get_by_label("Their brightness");
    assert_eq!(doc(&harness).selected_count(), 0, "found, not selected");

    harness.get_by_label("Select Them").click();
    step_answered(&mut harness, 2);
    assert_eq!(doc(&harness).selected_count(), 1);
    assert!(doc(&harness).states()[0].is_selected());
    harness.get_by_label("Delete Them").click();
    step_answered(&mut harness, 2);
    assert!(doc(&harness).states()[0].is_deleted());
    assert_eq!(doc(&harness).state_counts().deleted, 1);
    assert_eq!(
        harness.state().session.history().undo_name(),
        Some("Delete Isolated Splats")
    );
    key(&mut harness, Key::Z, Modifiers::COMMAND);
    harness.step();
    assert_eq!(doc(&harness).state_counts().deleted, 0);
    key(&mut harness, Key::Z, Modifiers::COMMAND);
    harness.step();
    assert_eq!(doc(&harness).selected_count(), 0);
}

/// A sandboxed plugin's job that asked for the higher SH coefficients
/// reads them and sets them back halved, as one undo step.
#[test]
fn a_sandboxed_plugins_job_softens_view_dependent_color_in_the_app() {
    let Some(component) = wasm_example() else {
        return;
    };
    let mut cloud = grid_cloud();
    cloud.set_sh_rest_count(9);
    for i in 0..cloud.len() {
        for (k, v) in cloud.sh_rest.row_mut(i).iter_mut().enumerate() {
            *v = k as f32 * 0.1;
        }
    }
    let before = cloud.sh_rest.clone();
    let mut harness = or_skip!(harness_with(cloud));
    register_wasm_example(harness.state_mut(), component);
    key(&mut harness, Key::A, Modifiers::COMMAND);
    harness.step();
    // Run as the menu would: with the example plugin's items too, the Edit
    // menu runs past the test window's bottom.
    harness
        .state_mut()
        .run_menu_item("Soften View-Dependent Color");
    harness.step();
    finish_job(&mut harness);
    harness.step();

    assert_eq!(harness.state().toasts.status, "10,000 splats softened");
    let softened = doc(&harness).splats().sh_rest.values();
    assert!(softened.eq(before.values().map(|v| v * 0.5).collect::<Vec<_>>().iter()));
    key(&mut harness, Key::Z, Modifiers::COMMAND);
    harness.step();
    assert_eq!(doc(&harness).splats().sh_rest, before);
}

/// A sandboxed plugin's job that ends in GPU work: it finds how bright the
/// brightest tenth of the splats is, and the app selects them with the
/// filter it hands back, once the job's done, as an undo step.
#[test]
fn a_sandboxed_plugins_job_ends_in_a_gpu_selection_in_the_app() {
    let Some(component) = wasm_example() else {
        return;
    };
    // Every tenth splat white, the rest grey.
    let mut cloud = grid_cloud();
    for (i, dc) in cloud.sh_dc.iter_mut().enumerate() {
        *dc = [if i % 10 == 1 { 1.8 } else { 0.0 }; 3];
    }
    let mut harness = or_skip!(harness_with(cloud));
    register_wasm_example(harness.state_mut(), component);
    harness.step();
    harness.state_mut().run_menu_item("Select Brightest 10%");
    // The frame that sends the call, and the next, which starts the job
    // its answer asks for.
    step_answered(&mut harness, 2);
    assert!(
        harness.state().jobs.running().is_some(),
        "running in the background"
    );
    finish_job(&mut harness);
    settle(&mut harness);

    assert_eq!(doc(&harness).selected_count(), 1_000);
    assert!(doc(&harness).states()[1].is_selected() && !doc(&harness).states()[2].is_selected());
    assert_eq!(
        harness.state().session.history().undo_name(),
        Some("Select Brightest 10%")
    );
    key(&mut harness, Key::Z, Modifiers::COMMAND);
    harness.step();
    assert_eq!(doc(&harness).selected_count(), 0);
}

/// A sandboxed plugin adds the point lists in a folder the user picks, those
/// deep in it too, and saves the selection where they say, each in a job.
#[test]
fn a_sandboxed_plugin_reads_and_saves_what_the_user_picks_in_the_app() {
    let Some(component) = wasm_example() else {
        return;
    };
    let mut harness = or_skip!(harness_with(grid_cloud()));
    register_wasm_example(harness.state_mut(), component);
    let dir = temp_path("sandbox-picks");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("rooms/attic")).unwrap();
    std::fs::write(dir.join("rooms/hall.xyz"), "1 0 0\n").unwrap();
    std::fs::write(dir.join("rooms/attic/box.xyz"), "2 0 0\n3 0 0\n").unwrap();
    let saved = dir.join("saved.xyz");
    let (folder, to) = (dir.join("rooms"), saved.clone());
    let pickers = &mut harness.state_mut().pickers;
    pickers.folder = Box::new(move |_| Some(folder.clone()));
    pickers.save = Box::new(move |_, _| Some(to.clone()));
    harness.step();

    harness.state_mut().run_menu_item("Add Folder of Points…");
    // The frames that send the call, ask for the dialog, hand its answer over
    // and start the job.
    step_answered(&mut harness, 5);
    finish_job(&mut harness);
    settle(&mut harness);
    assert_eq!(harness.state().toasts.status, "2 point lists added");
    let layers = doc(&harness).layers();
    assert_eq!(layers.len(), 2);
    assert_eq!(layers[1].name, "rooms");
    assert_eq!(doc(&harness).splats().len(), 10_003);

    // The new layer's splats are selected.
    harness
        .state_mut()
        .run_menu_item("Save Selection as Points…");
    step_answered(&mut harness, 5);
    finish_job(&mut harness);
    settle(&mut harness);
    let text = std::fs::read_to_string(&saved).unwrap();
    let points: Vec<_> = text.lines().map(|line| &line[..5]).collect();
    assert_eq!(points, ["1 0 0", "2 0 0", "3 0 0"]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A sandboxed plugin has the app draw views from its own camera, in depth and
/// in color, and gives them to a job, which makes points of them: on the grid,
/// in its colors, with perspective and without.
#[test]
fn a_sandboxed_plugins_job_makes_points_of_views_it_asked_for_in_the_app() {
    let Some(component) = wasm_example() else {
        return;
    };
    // Without gaps between the splats, red on the right and grey on the left.
    let mut cloud = grid_cloud();
    for (i, p) in cloud.positions.iter().enumerate() {
        cloud.scales[i] = [0.03f32.ln(), 0.03f32.ln(), 0.001f32.ln()];
        if p[0] > 0.0 {
            cloud.sh_dc[i] = [1.0, -1.0, -1.0];
        }
    }
    let mut harness = or_skip!(harness_with(cloud));
    register_wasm_example(harness.state_mut(), component);
    harness.step();
    for projection in [
        gw_render::Projection::Perspective,
        gw_render::Projection::Orthographic,
    ] {
        harness.state_mut().camera.projection = projection;
        // A frame that tells the plugin how the scene is seen.
        step_answered(&mut harness, 2);
        harness
            .state_mut()
            .run_menu_item("Add Points Seen from Here");
        // Two views and the job, each started a few frames after the last.
        for _ in 0..200 {
            if doc(&harness).splats().len() > 10_000 {
                break;
            }
            step_answered(&mut harness, 1);
            finish_job(&mut harness);
        }
        let toasts = &harness.state().toasts;
        let status = &toasts.status;
        assert!(
            !toasts.texts().contains(&""),
            "the views end without a notice"
        );
        let d = doc(&harness);
        assert_eq!(d.layers().len(), 2, "{projection:?}: {status}");
        let (positions, colors) = (&d.splats().positions, &d.splats().sh_dc);
        let points = 10_000..positions.len();
        assert!(points.len() > 5_000, "{projection:?}: {status}");
        let (mut red, mut grey) = (0, 0);
        for i in points {
            let [x, y, z] = positions[i];
            assert!(z.abs() < 0.01, "{projection:?}: {:?}", positions[i]);
            assert!(x.abs() < 1.1 && y.abs() < 1.1, "{:?}", positions[i]);
            let near = |to: [f32; 3]| (0..3).all(|c| (colors[i][c] - to[c]).abs() < 0.1);
            // Away from where the two halves blend.
            if x > 0.1 {
                assert!(near([1.0, -1.0, -1.0]), "{x}: {:?}", colors[i]);
                red += 1;
            } else if x < -0.1 {
                assert!(near([0.0; 3]), "{x}: {:?}", colors[i]);
                grey += 1;
            }
        }
        assert!(red > 1_000 && grey > 1_000, "{red} red, {grey} grey");
        let name = harness.state().session.history().undo_name();
        assert_eq!(name, Some("Add Points Seen from Here"));
        harness.state_mut().undo();
        harness.step();
    }
}

/// A sandboxed plugin's tools in the real app: the Erase Brush's strokes
/// are found on the GPU and handed back to the plugin, which deletes what
/// they hit; Band Select's box is selected as the app's own tools' are.
#[test]
fn a_sandboxed_plugins_tools_erase_and_select_in_the_app() {
    let Some(component) = wasm_example() else {
        return;
    };
    let mut harness = or_skip!(harness());
    register_wasm_example(harness.state_mut(), component);
    harness.step();
    let total = doc(&harness).splats().len();

    // By its shortcut: the rail scrolls, and its button is past the end.
    key(&mut harness, Key::X, Modifiers::NONE);
    assert_eq!(
        harness.state_mut().active_tool_name().as_deref(),
        Some("Erase Brush")
    );
    let view = harness.state().viewport.rect;
    let y = view.center().y;
    drag(
        &mut harness,
        pos2(view.left() + 5.0, y),
        pos2(view.right() - 5.0, y),
    );
    // The hits go to the plugin, whose answer is made a frame later.
    step_answered(&mut harness, 2);
    let erased = doc(&harness).state_counts().deleted;
    assert!(erased > 100 && erased < total / 2, "{erased} of {total}");
    // With a thousands separator from the plugin.
    let status = harness.state().toasts.status.replace(',', "");
    assert_eq!(status, format!("{erased} splats erased"));
    assert_eq!(harness.state().session.history().undo_name(), Some("Erase"));
    key(&mut harness, Key::Z, Modifiers::COMMAND);
    harness.step();
    assert_eq!(doc(&harness).state_counts().deleted, 0);

    let app = harness.state_mut();
    let tools = app.registry.tools_mut();
    let band = tools.iter().position(|t| t.about().name == "Band Select");
    app.set_tool(band);
    harness.step();
    drag(
        &mut harness,
        pos2(view.center().x, y - 20.0),
        pos2(view.center().x, y + 20.0),
    );
    // The release's answer (the stroke's last step) comes a frame later,
    // then the selection is worked out.
    step_answered(&mut harness, 2);
    settle(&mut harness);
    let band = selected(&harness);
    assert!(band > 100 && band < total / 2, "{band} of {total}");
    assert_eq!(
        harness.state().session.history().undo_name(),
        Some("Band Select")
    );
}

/// A sandboxed plugin's tool settings are saved with the UI state, as the
/// app's own tools' are.
#[test]
fn a_sandboxed_plugins_tool_settings_are_saved_with_the_ui_state() {
    let Some(component) = wasm_example() else {
        return;
    };
    let mut harness = or_skip!(harness());
    let app = harness.state_mut();
    register_wasm_example(app, component);
    let brush = app
        .registry
        .tools_mut()
        .iter_mut()
        .find(|t| t.about().name == "Erase Brush")
        .expect("the plugin's brush");
    brush.load_settings("1 50 1");
    // A frame, whose frame hook asks the plugin for its settings once
    // loaded (on its thread), and their answer.
    harness.step();
    gw_plugin_wasm::wait_for_calls();
    let mut storage = MemoryStorage::default();
    eframe::App::save(harness.state_mut(), &mut storage);
    let saved: Persisted = eframe::get_value(&storage, STORAGE_KEY).expect("saved");
    let settings = saved.item_settings.0.expect("settings");
    assert_eq!(settings["tool/gausswerk.example/erase"], "1 50 1");
}

/// A sandboxed tool's keys in the real app: ] grows the Erase Brush, while
/// keys it didn't ask for stay the app's (Delete deletes the selection,
/// Ctrl+Z undoes, Escape cancels, which keeps the tool).
#[test]
fn a_sandboxed_tools_keys_reach_it_and_leave_the_apps_alone() {
    let Some(component) = wasm_example() else {
        return;
    };
    let mut harness = or_skip!(harness());
    register_wasm_example(harness.state_mut(), component);
    harness.step();
    key(&mut harness, Key::X, Modifiers::NONE);
    let center = harness.state().viewport.rect.center();
    harness.event(Event::PointerMoved(center));
    harness.step();
    let brush = |harness: &mut Harness<'_, GausswerkApp>| {
        let app = harness.state_mut();
        let tools = app.registry.tools_mut();
        let brush = tools
            .iter()
            .find(|t| t.about().name == "Erase Brush")
            .unwrap();
        brush.save_settings()
    };
    key(&mut harness, Key::CloseBracket, Modifiers::NONE);
    assert_eq!(brush(&mut harness).as_deref(), Some("1 25 0"));

    key(&mut harness, Key::A, Modifiers::COMMAND);
    let all = selected(&harness);
    key(&mut harness, Key::Delete, Modifiers::NONE);
    assert_eq!(doc(&harness).state_counts().deleted, all);
    key(&mut harness, Key::Z, Modifiers::COMMAND);
    harness.step();
    assert_eq!(doc(&harness).state_counts().deleted, 0);
    assert_eq!(
        harness.state_mut().active_tool_name().as_deref(),
        Some("Erase Brush")
    );
    // With nothing to cancel, Escape changes nothing: the tool stays
    // active, and it doesn't hear of the key either (Escape can't be one of
    // its keys), so its settings are as they were.
    key(&mut harness, Key::Escape, Modifiers::NONE);
    assert_eq!(
        harness.state_mut().active_tool_name().as_deref(),
        Some("Erase Brush")
    );
    assert_eq!(brush(&mut harness).as_deref(), Some("1 25 0"));
}

/// A sandboxed tool's picks and previews in the real app: the Tape
/// Measure gets the surface points the GPU finds under the pointer (and
/// measures between two clicks), and the Erase Brush's stroke shows what
/// it hits, red, until it's let go.
#[test]
fn a_sandboxed_tool_picks_the_surface_and_previews_its_hits_in_the_app() {
    let Some(component) = wasm_example() else {
        return;
    };
    let mut harness = or_skip!(harness());
    register_wasm_example(harness.state_mut(), component);
    harness.step();
    let app = harness.state_mut();
    let tape = app
        .registry
        .tools_mut()
        .iter()
        .position(|t| t.about().name == "Tape Measure");
    app.set_tool(tape);
    harness.step();

    // Half a unit across the grid. Each click's pick waits for the hover
    // pick before it, and the tool reads the answer at its next frame, so
    // the steps go on until the plugin has answered.
    let a = screen_pos(&harness, glam::Vec3::new(-0.25, 0.0, 0.0));
    let b = screen_pos(&harness, glam::Vec3::new(0.25, 0.0, 0.0));
    click_and_pick(&mut harness, a, Modifiers::NONE);
    click_and_pick(&mut harness, b, Modifiers::NONE);
    for _ in 0..200 {
        if harness.state().toasts.status.starts_with("Length") {
            break;
        }
        harness.step();
    }
    let status = harness.state().toasts.status.clone();
    let distance: f32 = status
        .strip_prefix("Length: ")
        .and_then(|d| d.parse().ok())
        .unwrap_or_else(|| panic!("a length, not {status:?}"));
    assert!((distance - 0.5).abs() < 0.02, "{distance}");

    // The paint shown on the hits: red, where the grid is grey.
    let red_pixels = |harness: &mut Harness<'_, GausswerkApp>| {
        let image = harness.render().expect("render");
        let in_view = view_pixel(harness);
        image
            .enumerate_pixels()
            .filter(|&(x, y, p)| in_view(x, y) && i32::from(p.0[0]) > i32::from(p.0[1]) + 80)
            .count()
    };
    key(&mut harness, Key::X, Modifiers::NONE);
    let before = red_pixels(&mut harness);
    let a = screen_pos(&harness, glam::Vec3::new(-0.6, 0.0, 0.0));
    let b = screen_pos(&harness, glam::Vec3::new(0.6, 0.0, 0.0));
    press_and_move(&mut harness, a, b);
    let during = red_pixels(&mut harness);
    assert!(during > before + 100, "{before} → {during} red pixels");
    assert_eq!(doc(&harness).state_counts().deleted, 0, "not erased yet");
    shot(&mut harness, "sandboxed_tool_preview");
    release(&mut harness, b);
    settle(&mut harness);
    // The hits' answer, made a frame later.
    step_answered(&mut harness, 2);
    assert!(doc(&harness).state_counts().deleted > 100);
    assert!(
        red_pixels(&mut harness) <= before + 20,
        "gone with the hits"
    );
}

/// What a sandboxed tool's stroke hit goes on being shown until the plugin has
/// answered, a frame or more after the app hands it the hits: at every frame it's red,
/// or erased.
#[test]
fn a_sandboxed_tools_stroke_is_shown_until_the_plugin_has_answered() {
    let Some(component) = wasm_example() else {
        return;
    };
    let mut harness = or_skip!(harness());
    register_wasm_example(harness.state_mut(), component);
    harness.step();
    pick_tool(&mut harness, "Erase Brush");
    let a = screen_pos(&harness, Vec3::new(-0.6, 0.0, 0.0));
    let b = screen_pos(&harness, Vec3::new(0.6, 0.0, 0.0));
    // Red halfway, clear of the brush's circle at the end.
    let red = |harness: &mut Harness<'_, GausswerkApp>| {
        let at = (a + (b - a) * 0.5) * harness.ctx.pixels_per_point();
        let image = harness.render().expect("render");
        let (x, y) = (at.x as u32, at.y as u32);
        (y - 4..y + 4)
            .flat_map(|y| (x - 4..x + 4).map(move |x| (x, y)))
            .map(|(x, y)| image.get_pixel(x, y).0)
            .any(|[r, g, ..]| i32::from(r) > i32::from(g) + 80)
    };
    press_and_move(&mut harness, a, b);
    step_answered(&mut harness, 2);
    assert!(red(&mut harness), "during the stroke");
    harness.event(Event::PointerButton {
        pos: b,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    });
    let mut frames = 0;
    loop {
        harness.step();
        let erased = doc(&harness).state_counts().deleted > 0;
        assert_ne!(red(&mut harness), erased, "frame {frames} after the stroke");
        if erased {
            break;
        }
        frames += 1;
        assert!(frames < 1000, "the plugin never answered");
    }
}

/// The example's Layer Note, typed as a user does: kept once the field is left, in one
/// step, and shown at its pin, which stays at its place in the scene as the camera
/// moves.
#[test]
fn a_note_typed_in_a_sandboxed_section_is_kept_and_shown_in_the_scene() {
    let Some(component) = wasm_example() else {
        return;
    };
    let mut harness = or_skip!(harness());
    register_wasm_example(harness.state_mut(), component);
    open_panel(&mut harness, "Layer Note");
    step_answered(&mut harness, 4);
    // The pin's color (`PIN_COLOR`) at the scene's origin.
    let pinned = |h: &mut Harness<'_, GausswerkApp>| {
        let at = screen_pos(h, Vec3::ZERO) * h.ctx.pixels_per_point();
        let image = h.render().expect("render");
        let [r, g, b, _] = image.get_pixel(at.x as u32, at.y as u32).0;
        r > 200 && g > 170 && b < 150
    };
    assert!(!pinned(&mut harness), "no note yet");

    let field = egui::accesskit::Role::TextInput;
    scroll_into_view(&mut harness, |h| h.get_by_role(field));
    harness.get_by_role(field).click();
    step_answered(&mut harness, 2);
    for part in ["North", " bank"] {
        harness.event(Event::Text(part.into()));
        step_answered(&mut harness, 3);
    }
    key(&mut harness, Key::Enter, Modifiers::NONE);
    step_answered(&mut harness, 6);
    let note = doc(&harness).layers()[0]
        .plugin_data
        .get("gausswerk.example/note");
    assert_eq!(note.map(String::as_str), Some("North bank"));
    let steps: Vec<_> = harness.state().session.history().done_names().collect();
    assert_eq!(steps, ["Layer Note"]);

    assert!(pinned(&mut harness), "shown");
    harness.state_mut().camera.yaw += 0.5;
    harness.state_mut().camera.target += Vec3::new(0.6, 0.3, 0.0);
    step_answered(&mut harness, 2);
    assert!(pinned(&mut harness), "still at the origin");
}
