//! Edits through the `editing` interface, with undo: splats, layers, the
//! scene, lighting, steps, measurements and the higher SH.

use super::*;

/// `document()` with two more layers of two splats each, at x 0 and 10:
/// "b" (splats `SPLATS` and `SPLATS + 1`) with a crop that keeps the
/// first, and "c". Each goes right above the active layer, the first, so
/// b is on top.
pub(crate) fn three_layers() -> Document {
    let mut doc = document();
    for (name, crop) in [("b", true), ("c", false)] {
        let mut cloud = SplatCloud::with_capacity(2, 0);
        for x in [0.0, 10.0] {
            cloud.positions.push([x, 0.0, 0.0]);
            cloud.scales.push([-3.0; 3]);
            cloud.rotations.push([1.0, 0.0, 0.0, 0.0]);
            cloud.opacities.push(2.0);
            cloud.sh_dc.push([0.0; 3]);
        }
        let mut layer = gw_plugin_api::gw_core::Layer::new(name);
        if crop {
            let (min, max) = (Vec3::splat(-1.0), Vec3::splat(1.0));
            layer.crop = Some(Crop::around(CropShape::Box, min, max));
        }
        doc.add_layer(layer, cloud, SplatState::default(), 1);
    }
    doc
}

/// Opens the menu of the item `label` with a right click.
pub(crate) fn open_menu(harness: &mut Harness<'_, App>, label: &str) {
    harness.get_by_label(label).click_secondary();
    harness.run();
}

#[test]
fn a_panel_moves_merges_crops_and_removes_layers() {
    let Some(plugin) = load(limits()) else {
        return;
    };
    let mut app = App::new(plugin, "Layers (Example)");
    app.doc = three_layers();
    let mut harness = harness(app);
    harness.run();
    assert_eq!(harness.state().doc.layer_order(), [0, 2, 1]);
    // Top first: b, c, then the first layer. Each click's edit is made,
    // and the view, asked for again after it, shows the new order.
    let click = |harness: &mut Harness<'_, App>, layer: &str, label: &str| {
        open_menu(harness, layer);
        harness.get_by_label(label).click();
        harness.run();
        harness.state_mut().apply_edits();
        harness.run();
    };
    click(&mut harness, "b cropped", "Down");
    assert_eq!(harness.state().doc.layer_order(), [0, 1, 2]);
    // Only b's crop is on: its splat outside it is deleted.
    open_menu(&mut harness, "c");
    assert!(harness.query_by_label("Apply Crop").is_none());
    harness.key_press(egui::Key::Escape);
    harness.run();
    click(&mut harness, "b cropped", "Apply Crop");
    let states = harness.state().doc.states();
    assert!(states[SPLATS + 1].is_deleted());
    assert!(!states[SPLATS].is_deleted());
    // c, now on top, goes into b below it.
    click(&mut harness, "c", "Merge Down");
    let doc = &harness.state().doc;
    assert!(doc.layers()[2].removed);
    assert_eq!(doc.layer_of()[SPLATS + 2], 1);
    click(&mut harness, "b", "Remove");
    assert!(harness.state().doc.layers()[1].removed);
    // One layer left, which can't go up, down or into another.
    let left = harness.state().doc.layers()[0].name.clone();
    open_menu(&mut harness, &left);
    for label in ["Up", "Down", "Merge Down"] {
        let button = harness.get_by_label(label);
        assert!(button.accesskit_node().is_disabled(), "{label}");
    }
}

/// Runs the menu item labelled `label` the way the app does, and makes
/// the edits it asks for on `doc`, in order, as the app would. Returns
/// the history they're in, to be undone, and the status it leaves.
fn edit_in_app(
    registry: &mut Registry,
    label: &str,
    doc: &mut Document,
) -> (History, Option<String>) {
    let actions = run_in_app(registry, label, doc).expect("it runs");
    apply_actions(actions, doc)
}

/// Makes the edits among `actions` on `doc`, as the app would: the history
/// they make, and the status said, if any.
fn apply_actions(actions: Vec<ToolAction>, doc: &mut Document) -> (History, Option<String>) {
    let (mut history, mut status) = (History::default(), None);
    for action in actions {
        match action {
            ToolAction::Edit(named) => {
                let name = named.name.clone();
                history
                    .apply(doc, named)
                    .unwrap_or_else(|e| panic!("{name}: {e}"));
            }
            ToolAction::Say(s) => status = Some(s),
            _ => {}
        }
    }
    (history, status)
}

#[test]
fn a_plugin_deletes_recolors_and_adds_splats_with_undo() {
    let Some(plugin) = load(limits()) else {
        return;
    };
    let mut registry = Registry::default();
    registry.register(plugin);
    let mut doc = document();

    // Every third splat is faint, but the hidden splat 0 is left alone.
    let (done, status) = edit_in_app(&mut registry, "Delete Faint Splats", &mut doc);
    let faint = SPLATS / 3 - 1;
    assert_eq!(status.as_deref(), Some("49,999 faint splats deleted"));
    assert_eq!(doc.state_counts().deleted, faint);
    assert!(doc.states()[3].is_deleted() && !doc.states()[0].is_deleted());
    assert_eq!(done.undo_name(), Some("Delete Faint Splats"));
    undo(done, &mut doc);
    assert_eq!(doc.state_counts().deleted, 0);

    // Greyed out until something is selected, with why.
    assert!(run_in_app(&mut registry, "Grey Out Selection", &doc).is_none());
    let grey = registry
        .menu_items_mut()
        .iter()
        .find(|m| m.about().name == "Grey Out Selection")
        .expect("the item");
    assert_eq!(grey.about().why_disabled, "Select some splats first.");

    // Splat 1 is white, 2 grey; both selected.
    doc.set_sh_rest_count(9);
    doc.edit_splats(&[1]).splats.sh_rest.row_mut(1).fill(0.5);
    doc.set_flags(&[1, 2], SplatState::SELECTED, true);
    let (done, _) = edit_in_app(&mut registry, "Grey Out Selection", &mut doc);
    assert_eq!(doc.splats().sh_dc[1], [0.0; 3]);
    assert_eq!(doc.splats().sh_rest.row(1), [0.0; 9]);
    assert_eq!(doc.splats().sh_dc[4], [0.0; 3], "the rest as they were");
    undo(done, &mut doc);
    assert_eq!(doc.splats().sh_dc[1], [1.8; 3]);
    assert_eq!(doc.splats().sh_rest.row(1), [0.5; 9]);

    let (done, _) = edit_in_app(&mut registry, "Add Axis Splats", &mut doc);
    assert_eq!(doc.splats().len(), SPLATS + 60);
    assert_eq!(doc.layers().len(), 2);
    assert_eq!(doc.layers()[1].name, "Axes");
    assert_eq!(doc.active_layer(), 1);
    // The red row: along x, with red's coefficient up. Found by position,
    // since `AddLayer` puts the layer's splats in Morton order.
    let red = (SPLATS..doc.splats().len())
        .find(|&i| doc.splats().positions[i] == [0.1, 0.0, 0.0])
        .expect("a splat at x = 0.1");
    assert!(doc.splats().sh_dc[red][0] > 0.0 && doc.splats().sh_dc[red][1] < 0.0);
    undo(done, &mut doc);
    assert_eq!(doc.splats().len(), SPLATS);
}

/// `document.sample-selection`: what it says of the splats selected is what
/// the new layer is made of.
#[test]
fn a_plugin_makes_a_layer_from_a_sample_of_the_selection() {
    let Some(plugin) = load(limits()) else {
        return;
    };
    let mut registry = Registry::default();
    registry.register(plugin);
    let mut doc = document();
    let (_, status) = edit_in_app(&mut registry, "Add Beads", &mut doc);
    assert_eq!(status.as_deref(), Some("Add Beads: nothing selected"));

    doc.set_flags(&[1, 2], SplatState::SELECTED, true);
    let sample = SelectionSample::new(&doc, 200, 1).expect("two are selected");
    let (_, status) = edit_in_app(&mut registry, "Add Beads", &mut doc);
    let n = sample.positions.len();
    let size = 2.0 * sample.median_size;
    let c = sample.mean_color;
    let said = format!(
        "{n} beads {size:.3} wide, {:.2} {:.2} {:.2} on average",
        c.x, c.y, c.z
    );
    assert_eq!(status, Some(said));
    assert_eq!(doc.layers()[1].name, "Beads");
    let beads = doc.splats().positions.copy_of(SPLATS..doc.splats().len());
    assert_eq!(beads.len(), n);
    let selected = |p: &[f32; 3]| [1, 2].iter().any(|&i| doc.splats().positions[i] == *p);
    assert!(beads.iter().all(selected));
}

#[test]
fn edits_are_made_in_order_and_checked_first() {
    let Some(plugin) = load_tests(limits()) else {
        return;
    };
    let mut registry = Registry::default();
    registry.register(plugin);
    let mut doc = document();

    // The selection is worked out after the delete.
    let (done, _) = edit_in_app(&mut registry, "Delete and Select", &mut doc);
    assert!(doc.states()[3].is_deleted() && doc.states()[4].is_deleted());
    assert_eq!(doc.selected_indices(), [5]);
    undo(done, &mut doc);
    assert_eq!(doc.state_counts().deleted, 0);
    assert_eq!(doc.selected_count(), 0);

    let (done, status) = edit_in_app(&mut registry, "Split Off Two", &mut doc);
    assert_eq!(status.as_deref(), Some("no layer 9"));
    assert_eq!(doc.layer_of()[..4], [0, 1, 1, 0]);
    undo(done, &mut doc);
    assert_eq!(doc.layers().len(), 1);

    let (done, status) = edit_in_app(&mut registry, "Bad Edit", &mut doc);
    assert_eq!(done.done_names().count(), 0);
    let status = status.unwrap();
    assert!(
        status.contains("2 values in `opacities` for 3 splats"),
        "{status}"
    );
}

#[test]
fn a_plugin_edits_layers_and_the_scene_with_undo() {
    let Some(plugin) = load_tests(limits()) else {
        return;
    };
    let mut registry = Registry::default();
    registry.register(plugin);
    let mut doc = document();
    let (done, status) = edit_in_app(&mut registry, "Edit Layers", &mut doc);
    assert_eq!(
        status.as_deref(),
        Some("no layer 99; no setting color.tint")
    );
    let names: Vec<&str> = doc.layers().iter().map(|l| l.name.as_str()).collect();
    assert_eq!(names, ["Renamed", "Renamed copy"], "copied once renamed");
    for layer in doc.layers() {
        assert_eq!(layer.transform.translation, Vec3::new(2.0, 0.0, 0.0));
        assert_eq!(layer.transform.scale, Vec3::splat(2.0));
        assert_eq!(layer.adjust.hue_deg, 30.0);
        assert!(!layer.contact_shadows.casts && layer.contact_shadows.receives);
    }
    assert_eq!(doc.units_per_meter(), Some(1.0));
    assert_eq!(doc.up_axis(), gw_plugin_api::gw_core::UpAxis::PosZ);
    let steps = [
        "Rename Layer",
        "Move Layer",
        "Layer Look",
        "Duplicate Layer",
        "Reduce SH",
        "Double the Scene",
        "Set Units",
        "Set Up Axis",
    ];
    assert_eq!(done.done_names().collect::<Vec<_>>(), steps);
    undo(done, &mut doc);
    let fresh = document();
    assert_eq!(doc.layers(), fresh.layers());
    assert_eq!(doc.units_per_meter(), None);
    assert_eq!(doc.up_axis(), fresh.up_axis());
}

/// A layer added hidden and cropped comes in so. A crop volume says what
/// it's set to, and what the app doesn't have leaves it as it was.
#[test]
fn a_plugin_adds_a_hidden_layer_with_a_crop() {
    let Some(plugin) = load_tests(limits()) else {
        return;
    };
    let mut registry = Registry::default();
    registry.register(plugin);
    let mut doc = document();
    let (done, status) = edit_in_app(&mut registry, "Add Cropped Layer", &mut doc);
    let status = status.unwrap();
    let (volume, refused) = status.split_once("; ").unwrap();
    assert_eq!(
        volume,
        "sphere (1.0, 2.0, 3.0) (0.0, 1.0, 0.0, 0.0) (4.0, 5.0, 6.0)"
    );
    assert!(
        refused.contains("cone") && refused.contains("zero"),
        "{refused}"
    );
    let layer = doc.layers().iter().find(|l| l.name == "Cropped").unwrap();
    assert!(!layer.visible);
    let [volume] = &layer.crop.as_ref().unwrap().volumes[..] else {
        panic!("a volume, not {:?}", layer.crop);
    };
    assert_eq!(volume.shape, CropShape::Sphere);
    assert_eq!(volume.volume.translation, Vec3::new(1.0, 2.0, 3.0));
    assert_eq!(volume.volume.rotation, Quat::from_xyzw(1.0, 0.0, 0.0, 0.0));
    assert_eq!(volume.volume.scale, Vec3::new(4.0, 5.0, 6.0));
    undo(done, &mut doc);
    assert_eq!(doc.layers(), document().layers());
}

/// Edits asked for in a step are one undo step; a cancelled step's are
/// gone. Steps don't nest, and a closed one can't be cancelled.
#[test]
fn a_plugin_groups_edits_in_steps() {
    let Some(plugin) = load_tests(limits()) else {
        return;
    };
    let mut registry = Registry::default();
    registry.register(plugin);
    let mut doc = document();
    let before = doc.state_counts();
    let (done, status) = edit_in_app(&mut registry, "Edits in Steps", &mut doc);
    assert_eq!(
        status.as_deref(),
        Some("a step is open already: steps don't nest; the step is closed")
    );
    assert_eq!(done.done_names().collect::<Vec<_>>(), ["Hide and Lock"]);
    let states = doc.states();
    assert!(states[1].is_hidden() && states[2].is_locked());
    assert!(!states[3].is_deleted(), "cancelled");
    undo(done, &mut doc);
    assert_eq!(doc.state_counts(), before);
}

/// Scale to Meters moves the scene and sets its units as one undo step.
#[test]
fn a_plugin_scales_the_scene_to_meters_in_one_step() {
    let Some(plugin) = load(limits()) else {
        return;
    };
    let mut registry = Registry::default();
    registry.register(plugin);
    let mut doc = document();
    doc.set_units_per_meter(Some(2.0));
    let (done, status) = edit_in_app(&mut registry, "Scale to Meters", &mut doc);
    assert_eq!(status, None);
    assert_eq!(done.done_names().collect::<Vec<_>>(), ["Scale to Meters"]);
    assert_eq!(doc.units_per_meter(), Some(1.0));
    assert_eq!(doc.layers()[0].transform.scale, Vec3::splat(0.5));
    undo(done, &mut doc);
    assert_eq!(doc.units_per_meter(), Some(2.0));
    assert_eq!(doc.layers()[0].transform.scale, Vec3::ONE);
}

/// Golden Hour sets four of the lighting's settings by name, as one undo
/// step.
#[test]
fn a_plugin_sets_the_lighting_by_name() {
    let Some(plugin) = load(limits()) else {
        return;
    };
    let mut registry = Registry::default();
    registry.register(plugin);
    let mut doc = document();
    let (done, status) = edit_in_app(&mut registry, "Golden Hour", &mut doc);
    assert_eq!(status, None);
    assert_eq!(done.done_names().collect::<Vec<_>>(), ["Golden Hour"]);
    let lighting = doc.lighting();
    assert!(lighting.sun && lighting.shadows);
    assert_eq!(lighting.sun_elevation, 8.0);
    assert_eq!(lighting.sun_color, [1.0, 0.55, 0.25]);
    undo(done, &mut doc);
    assert_eq!(*doc.lighting(), LightingSettings::default());
}

/// A plugin reads a setting, the measurements and the active object, keeps
/// measurements, changes and removes them, each its own undo step, and
/// makes one the active object; a setting the app hasn't fails.
#[test]
fn a_plugin_keeps_measurements_and_reads_settings() {
    let Some(plugin) = load_tests(limits()) else {
        return;
    };
    let mut registry = Registry::default();
    registry.register(plugin);
    let mut doc = document();
    let actions = run_in_app(&mut registry, "Light and Measure", &doc).expect("it runs");
    let activated = actions.iter().any(|a| {
        matches!(
            a,
            ToolAction::SetActiveObject(gw_plugin_api::ActiveObject::Measurement(0))
        )
    });
    assert!(activated, "the line is made the active object");
    let (done, status) = apply_actions(actions, &mut doc);
    assert_eq!(
        status.as_deref(),
        Some("exposure 0, 0 kept, layer active; no setting lighting.fog")
    );
    assert_eq!(done.done_names().count(), 5);
    let [line] = doc.measurements() else {
        panic!("one measurement, not {:?}", doc.measurements());
    };
    assert_eq!(line.name, "Renamed");
    let ends = vec![Vec3::ZERO, Vec3::X];
    assert_eq!(line.kind, MeasureKind::Distance { points: ends });
    assert_eq!(doc.lighting().exposure, 1.0);
    undo(done, &mut doc);
    assert!(doc.measurements().is_empty());
    assert_eq!(doc.lighting().exposure, 0.0);
}

#[test]
fn a_plugin_merges_splats() {
    let Some(plugin) = load_tests(limits()) else {
        return;
    };
    let mut registry = Registry::default();
    registry.register(plugin);
    let mut doc = document();
    let before = doc.splats().positions.copy_of(1..3);
    let (done, _) = edit_in_app(&mut registry, "Merge Two", &mut doc);
    let mid = (Vec3::from(before[0]) + Vec3::from(before[1])) / 2.0;
    assert_eq!(Vec3::from(doc.splats().positions[1]), mid);
    assert!(doc.states()[2].is_deleted());
    undo(done, &mut doc);
    assert_eq!(doc.splats().positions.copy_of(1..3), before);
    assert!(!doc.states()[2].is_deleted());
}

#[test]
fn a_plugin_paints_bends_and_edits_sets_of_splats() {
    let Some(plugin) = load_tests(limits()) else {
        return;
    };
    let mut registry = Registry::default();
    registry.register(plugin);
    let mut doc = document();
    let before = doc.splats().clone();
    let (done, status) = edit_in_app(&mut registry, "Paint and Bend", &mut doc);
    assert_eq!(status.as_deref(), Some("no paint mode `smudge`"));
    assert_eq!(done.done_names().count(), 5);
    let splats = doc.splats();
    for i in [1, 2] {
        let [r, g, b] = splats.sh_dc[i];
        assert!(
            r > g && g == b,
            "splat {i} painted red: {:?}",
            splats.sh_dc[i]
        );
    }
    assert_eq!(splats.sh_dc[3], before.sh_dc[3]);
    // The hidden splat 0 wasn't selected, so stayed; the others were lifted.
    assert_eq!(splats.positions[0], before.positions[0]);
    for i in 1..SPLATS {
        let lifted = Vec3::from(before.positions[i]) + Vec3::Y;
        let at = Vec3::from(splats.positions[i]);
        // As near as f32 holds coordinates that big.
        let near = 1e-6 * lifted.length() + 1e-4;
        assert!(
            at.abs_diff_eq(lifted, near),
            "splat {i} at {at}, not {lifted}"
        );
    }
    let states = doc.states();
    assert!(states[1].is_locked() && !states[1].is_selected());
    assert!(states[2].is_selected() && !states[2].is_locked());
    assert!(!states[0].is_locked(), "hidden, so not unselected");
    undo(done, &mut doc);
    assert_eq!(doc.splats(), &before);
    assert_eq!(doc.states(), document().states());
}

/// [`document`] with 9 higher SH coefficients per splat, each a different
/// number (so a mix-up of their order shows), and splats 4, 5 and 9
/// selected.
fn document_with_sh() -> Document {
    let mut doc = document();
    doc.set_sh_rest_count(9);
    let mut splats = doc.edit_splats(Touch::All).splats;
    for i in 0..splats.len() {
        for (k, v) in splats.sh_rest.row_mut(i).iter_mut().enumerate() {
            *v = (i * 9 + k) as f32;
        }
    }
    doc.set_flags(&[4, 5, 9], SplatState::SELECTED, true);
    doc
}

/// `sh_rest` of [`document_with_sh`] with the selected splats' halved.
fn softened(sh_rest: &Rows<f32>) -> Rows<f32> {
    let mut out = sh_rest.clone();
    for i in [4, 5, 9] {
        out.row_mut(i).iter_mut().for_each(|v| *v *= 0.5);
    }
    out
}

#[test]
fn a_plugin_reads_the_higher_sh_and_sets_them_back() {
    let Some(plugin) = load_tests(limits()) else {
        return;
    };
    let mut registry = Registry::default();
    registry.register(plugin);
    let mut doc = document_with_sh();
    let before = doc.splats().sh_rest.clone();

    let (done, status) = edit_in_app(&mut registry, "Soften Here", &mut doc);
    assert_eq!(status.as_deref(), Some("3 splats softened"));
    // Read and set in the same order: each value back in its place, halved.
    assert_eq!(doc.splats().sh_rest, softened(&before));
    undo(done, &mut doc);
    assert_eq!(doc.splats().sh_rest, before);
}

#[test]
fn a_job_reads_the_higher_sh_only_if_it_asks_for_them() {
    let Some(plugin) = load(limits()) else {
        return;
    };
    let mut registry = Registry::default();
    registry.register(plugin);
    registry.register(load_tests(limits()).unwrap());
    let mut doc = document_with_sh();
    let before = doc.splats().sh_rest.clone();
    let mut job = |label: &str, doc: &Document| {
        let mut actions = run_in_app(&mut registry, label, doc).expect("it runs");
        take_job(&mut actions).expect("a job asked for")
    };

    // `start-job`, asking for them.
    let mut output = run_job(job("Soften View-Dependent Color", &doc), None)
        .unwrap_or_else(|e| panic!("the job fails: {e:?}"));
    assert_eq!(output.message, "3 splats softened");
    let mut history = make_output(&mut output, &mut doc);
    assert_eq!(doc.splats().sh_rest, softened(&before));
    history.undo(&mut doc);
    assert_eq!(doc.splats().sh_rest, before);

    // Without asking: the copy has their count but no values.
    let without = run_job(job("Soften Without SH", &doc), None).err();
    assert!(
        matches!(&without, Some(JobError::Failed(m)) if m.text.contains("weren't copied")),
        "{without:?}"
    );
}
