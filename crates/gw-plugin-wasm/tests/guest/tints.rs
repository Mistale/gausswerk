//! Faces of meshes from a tool's strokes and picks, and the tints that mark
//! them and splats (`app-control.show-face-tint`, `show-splat-tint`).

use gw_plugin_api::StrokeUse;
use gw_plugin_api::gw_core::faces::{FaceFlag, PlacedPrimitive};
use gw_plugin_api::gw_core::{Faces, Splats, TintLook, TintPattern};

use super::mesh_faces::{flagged, with_faces};
use super::tools::{ToolApp, step_answered, tool_harness};
use super::*;

/// The faces tinted in the last frame, and the color.
fn tinted(actions: &mut Vec<ToolAction>) -> Option<(Faces, Vec3)> {
    let mut tints = actions.drain(..).filter_map(|a| match a {
        ToolAction::TintFaces(tint) => Some((tint.faces.clone(), tint.color)),
        _ => None,
    });
    let tint = tints.next_back();
    assert!(tints.next().is_none(), "one a frame");
    tint
}

fn harness_of(tool: &'static str) -> Option<Harness<'static, ToolApp>> {
    let mut registry = Registry::default();
    registry.register(load(limits())?);
    let mut app = ToolApp::new(registry, tool);
    app.doc = with_faces();
    let mut harness = tool_harness(app);
    harness.run();
    Some(harness)
}

/// Hands the tool `point` for the one pick it has out.
fn answer(harness: &mut Harness<'_, ToolApp>, point: Option<Vec3>) {
    let picks = harness.state_mut().picks();
    let [(_, pick)] = &picks[..] else {
        panic!("a pick, not {picks:?}");
    };
    harness.state_mut().answer_pick(*pick, point);
    step_answered(harness);
}

#[test]
fn a_tool_tints_the_face_under_the_pointer_and_selects_it() {
    let Some(mut harness) = harness_of("Pick Face") else {
        return;
    };
    let on_mesh = Some(Vec3::new(0.2, 0.2, 0.0));
    let at = harness.state().at(100.0, 100.0);
    harness.hover_at(at);
    step_answered(&mut harness);
    answer(&mut harness, on_mesh);
    // Every frame from then on, though the plugin is asked nothing.
    for _ in 0..3 {
        harness.state_mut().actions.clear();
        harness.step();
        let state = harness.state_mut();
        let (faces, color) = tinted(&mut state.actions).expect("a tint");
        assert_eq!(faces, Faces::Hits(first_face(&state.doc)));
        assert_eq!(color, Vec3::new(1.0, 0.5, 0.0));
    }

    // Off the mesh it goes.
    harness.state_mut().picks();
    harness.hover_at(at + egui::vec2(9.0, 0.0));
    step_answered(&mut harness);
    answer(&mut harness, Some(Vec3::new(0.2, 0.2, 0.5)));
    harness.state_mut().actions.clear();
    harness.step();
    assert_eq!(tinted(&mut harness.state_mut().actions), None);

    harness.drag_at(at);
    step_answered(&mut harness);
    harness.drop_at(at);
    step_answered(&mut harness);
    answer(&mut harness, on_mesh);
    let state = harness.state_mut();
    make_edits(&mut state.actions, &mut state.doc);
    assert_eq!(flagged(&state.doc, 1, FaceFlag::Selected), 0b001);
}

/// The first face of layer 1.
fn first_face(doc: &Document) -> FaceHits {
    let scene = doc.layers()[1].mesh_scene().expect("meshes");
    let mesh = scene.nodes[0].mesh.as_ref().expect("a mesh");
    let key = PlacedPrimitive {
        layer: 1,
        node: 0,
        primitive: mesh.primitives[0].id,
    };
    FaceHits::from_iter([(key, vec![0b001])])
}

#[test]
fn a_tools_stroke_hits_faces_when_it_asks_for_them() {
    let Some(mut harness) = harness_of("Erase Brush") else {
        return;
    };
    let (a, b) = (
        harness.state().at(100.0, 100.0),
        harness.state().at(150.0, 100.0),
    );
    harness.drag_at(a);
    harness.run();
    let faces = |step: SelectionStep| matches!(step.purpose, StrokeUse::Tool { faces: true, .. });
    assert!(faces(harness.state_mut().step().expect("a stroke begins")));
    // As its first step decided.
    harness.hover_at(b);
    harness.run();
    assert!(faces(harness.state_mut().step().expect("it goes on")));
    harness.drop_at(b);
    harness.run();

    let app = harness.state_mut();
    let mut hit = first_face(&app.doc);
    // Of a primitive changed since: left out.
    let gone = PlacedPrimitive {
        layer: 1,
        node: 0,
        primitive: Primitive::new(Vec::new(), None, Vec::new(), Arc::default()).id,
    };
    hit.insert(gone, vec![1]);
    let named = app.hits_with(&[], &hit).expect("an edit");
    make(named, &mut app.doc);
    let scene = app.doc.layers()[1].mesh_scene().expect("meshes");
    assert_eq!(scene.stats().triangles, 2);
    harness.run();
    let status = harness.state_mut().status();
    assert_eq!(status.as_deref(), Some("1 faces erased"));
}

#[test]
fn a_panels_tint_shows_while_its_open() {
    let Some(plugin) = load_tests(limits()) else {
        return;
    };
    let mut app = App::new(plugin, "Tint Test");
    app.registry.register(load(limits()).unwrap());
    app.doc = with_faces();
    let mut harness = harness(app);
    harness.run();
    let named = |harness: &mut Harness<'_, App>| {
        harness.state_mut().actions.clear();
        harness.step();
        tinted(&mut harness.state_mut().actions).map(|(faces, _)| faces)
    };
    harness.get_by_label("Tint").click();
    harness.run();
    let said = harness.state().actions.iter().find_map(|a| match a {
        ToolAction::Say(said) => Some(said.clone()),
        _ => None,
    });
    let said = said.expect("why the others were refused");
    assert!(
        said.starts_with("a color of 2, 0, 0 (0 to 1 each expected); ") && said.contains('7'),
        "{said}"
    );
    // By name: what's selected when it's drawn.
    assert_eq!(named(&mut harness), Some(Faces::Selected));

    harness.state_mut().panel = "Brightness";
    assert_eq!(named(&mut harness), None, "another panel is open");
    harness.state_mut().panel = "Tint Test";
    assert_eq!(named(&mut harness), Some(Faces::Selected));

    harness.get_by_label("Clear").click();
    harness.run();
    assert_eq!(named(&mut harness), None);

    // Another scene has none of its faces.
    harness.get_by_label("Tint").click();
    harness.run();
    assert_eq!(named(&mut harness), Some(Faces::Selected));
    harness.state_mut().doc = with_faces();
    assert_eq!(named(&mut harness), None);
}

#[test]
fn a_panels_marks_on_splats_go_by_their_names() {
    let Some(plugin) = load_tests(limits()) else {
        return;
    };
    let mut app = App::new(plugin, "Tint Test");
    app.registry.register(load(limits()).unwrap());
    let mut harness = harness(app);
    harness.run();
    // Each mark's splats and look, in the order they're drawn.
    let marked = |harness: &mut Harness<'_, App>| -> Vec<(Splats, TintLook)> {
        harness.state_mut().actions.clear();
        harness.step();
        (harness.state().actions.iter())
            .filter_map(|a| match a {
                ToolAction::TintSplats(tint) => Some((tint.splats.clone(), tint.look)),
                _ => None,
            })
            .collect()
    };
    harness.get_by_label("Mark").click();
    harness.run();
    let said = harness.state().actions.iter().find_map(|a| match a {
        ToolAction::Say(said) => Some(said.clone()),
        _ => None,
    });
    let said = said.expect("why the others were refused");
    for why in [
        "a fill of 2 (0 to 1 expected)",
        "no pattern `plaid`",
        "a color of 2, 0, 0",
        "77",
    ] {
        assert!(said.contains(why), "{why} in {said}");
    }
    let mut flat = TintLook::new(Vec3::Z);
    flat.fill = 0.25;
    let object = (
        Splats::Indices(vec![0, 1]),
        TintLook::patterned(Vec3::X, TintPattern::RisingStripes),
    );
    let rest = (Splats::Unselected, flat);
    assert_eq!(marked(&mut harness), [object, rest.clone()]);

    // Three more are one too many: the one set longest ago goes.
    harness.get_by_label("Mark More").click();
    harness.run();
    let more = (Splats::Selected, TintLook::new(Vec3::new(0.0, 1.0, 1.0)));
    let expected = [rest, more.clone(), more.clone(), more.clone()];
    assert_eq!(marked(&mut harness), expected);

    harness.state_mut().panel = "Brightness";
    assert_eq!(marked(&mut harness), [], "another panel is open");
    harness.state_mut().panel = "Tint Test";
    assert_eq!(marked(&mut harness), expected);

    harness.get_by_label("Unmark").click();
    harness.run();
    assert_eq!(marked(&mut harness), [more.clone(), more.clone(), more]);

    // Another scene has none of its splats.
    harness.state_mut().doc = document();
    assert_eq!(marked(&mut harness), []);
}
