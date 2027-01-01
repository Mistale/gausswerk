//! Layers of meshes, through `editing` with undo.

use gw_plugin_api::glam::Mat4;
use gw_plugin_api::gw_core::mesh::{
    AlphaMode, Filter, Mesh, MeshScene, Primitive, Texture, TextureRef, Wrap,
};
use gw_plugin_api::gw_core::{Edit, NewLayer};

use super::*;

#[test]
fn a_plugin_adds_a_layer_of_meshes_where_the_camera_looks() {
    let camera = CameraFocus {
        target: Vec3::new(1.0, 2.0, 3.0),
        distance: 20.0,
        ..CameraFocus::default()
    };
    let looking = Looking {
        camera,
        ..Looking::default()
    };
    let mut doc = document();
    let Some(actions) = run_looking("Add Pyramid", &doc, &looking) else {
        return;
    };
    let done = make(the_edit(actions), &mut doc);
    let layer = &doc.layers()[1];
    assert_eq!(layer.name, "Pyramid");
    assert!(!layer.relit, "the setting given");
    assert_eq!(doc.active_layer(), 1);
    assert_eq!(layer.mesh_scene().expect("meshes").stats().triangles, 6);
    assert_eq!(doc.selected_face_count(), 6);
    // Upright on the point looked at: a tenth of the distance high.
    let model = doc.layer_matrix(1);
    let up = doc.up_axis().direction();
    let (foot, top) = (
        model.transform_point3(Vec3::ZERO),
        model.transform_point3(Vec3::Y),
    );
    assert!(foot.abs_diff_eq(camera.target, 1e-5), "{foot}");
    assert!(top.abs_diff_eq(camera.target + 2.0 * up, 1e-5), "{top}");
    undo(done, &mut doc);
    assert_eq!(doc.layers().len(), 1);
}

#[test]
fn layers_of_meshes_that_cant_be_are_refused() {
    let Some(plugin) = load_tests(limits()) else {
        return;
    };
    let mut registry = Registry::default();
    registry.register(plugin);
    let actions = run_in_app(&mut registry, "Bad Layers", &document()).expect("it runs");
    let edits = actions.iter().filter(|a| match a {
        ToolAction::Edit(named) => matches!(named.edit, Edit::AddLayer { .. }),
        _ => false,
    });
    assert_eq!(edits.count(), 0);
    let said = actions.iter().find_map(|a| match a {
        ToolAction::Say(said) => Some(said.as_str()),
        _ => None,
    });
    assert_eq!(
        said,
        Some(
            "no triangles to add; only a file's scene leaves things out: say it with `notify`; a \
             scale of zero; layer 0 holds no meshes; a layer of meshes can't have \
             lighting.captured-light"
        )
    );
    let actions = run_in_app(&mut registry, "Bad Layers", &with_parts()).expect("it runs");
    let said = actions.iter().any(|a| match a {
        ToolAction::Say(said) => said.contains("layer 1 has no node 99"),
        _ => false,
    });
    assert!(said, "a node that isn't there");
}

/// [`document`] with a layer of meshes, active: a triangle, and the same a
/// hundredth its size in a group 4 along x.
fn with_parts() -> Document {
    let corners = vec![[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    let primitive = Primitive::new(corners, None, vec![0, 1, 2], Arc::default());
    let mut scene = MeshScene::single(Mesh::new("Triangle", vec![primitive]));
    let big = scene.nodes[0].clone();
    let (mut group, mut small) = (big.clone(), big);
    group.mesh = None;
    group.local = Mat4::from_translation(Vec3::X * 4.0);
    small.parent = Some(1);
    small.local = Mat4::from_scale(Vec3::splat(0.01));
    scene.nodes.extend([group, small]);
    let mut doc = document();
    let edit = Edit::AddLayer {
        name: "Parts".into(),
        content: NewLayer::Mesh(scene),
        settings: Vec::new(),
        select: true,
    };
    let named = Named::new("Add", edit, &doc);
    make(named, &mut doc);
    doc
}

/// A crop's volume cuts the triangles it goes through: of the layer it's
/// applied to, and, until it is, of the layer added with it.
#[test]
fn a_plugin_crops_layers_of_meshes() {
    let Some(plugin) = load_tests(limits()) else {
        return;
    };
    let mut registry = Registry::default();
    registry.register(plugin);
    let mut doc = with_parts();
    let actions = run_in_app(&mut registry, "Crop Meshes", &doc).expect("it runs");
    make(the_edit(actions), &mut doc);
    let right = |scene: &MeshScene| {
        let primitives = scene.nodes.iter().filter_map(|n| n.mesh.as_ref());
        let positions = primitives.flat_map(|m| m.primitives.iter().flat_map(|p| &p.positions));
        positions.map(|p| p[0]).fold(f32::MIN, f32::max)
    };
    let applied = doc.layers()[1].mesh_scene().expect("meshes");
    assert!(doc.layers()[1].crop.is_none());
    // Of the corner at (1, 0) a triangle is gone, and the part at x = 4.
    assert_eq!(right(applied), 0.5);
    let added = &doc.layers()[2];
    assert!(added.crop.as_ref().is_some_and(|c| c.is_on()));
    assert_eq!(right(added.mesh_scene().expect("meshes")), 1.0);
    assert_eq!(right(&doc.scene_as_shown(2).expect("meshes")), 0.5);
}

/// The nodes of [`with_parts`]' layer.
fn nodes(doc: &Document) -> Vec<gw_plugin_api::gw_core::mesh::MeshNode> {
    doc.layers()[1].mesh_scene().expect("meshes").nodes.clone()
}

/// A material read and handed back is the one it was, what the contract has
/// no method for (the filter between a texture's sizes) included, and all it
/// has methods for can be changed.
#[test]
fn a_plugin_copies_and_changes_materials() {
    let Some(plugin) = load_tests(limits()) else {
        return;
    };
    let mut registry = Registry::default();
    registry.register(plugin);
    let mut used = TextureRef::new(Arc::new(Texture::new("wood", 1, 1, vec![9; 4])));
    used.sampler.wrap_u = Wrap::ClampToEdge;
    used.sampler.mip = Filter::Nearest;
    used.transform = [[2.0, 0.0], [0.0, 3.0], [0.25, 0.5]];
    let material = Material {
        name: "oak".into(),
        base_color: [1.0, 0.5, 0.25, 1.0],
        base_color_texture: Some(used.clone()),
        metallic: 0.25,
        roughness: 0.75,
        ..Material::default()
    };
    let corners = vec![[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    let primitive = Primitive::new(corners, None, vec![0, 1, 2], Arc::new(material));
    let mut doc = document();
    let edit = Edit::AddLayer {
        name: "Oak".into(),
        content: NewLayer::Mesh(MeshScene::single(Mesh::new("Plank", vec![primitive]))),
        settings: Vec::new(),
        select: true,
    };
    let named = Named::new("Add", edit, &doc);
    make(named, &mut doc);
    let actions = run_in_app(&mut registry, "Copy Materials", &doc).expect("it runs");
    make(the_edit(actions), &mut doc);
    let scene = doc.layers()[2].mesh_scene().expect("meshes");
    let mesh = scene.nodes[0].mesh.as_ref().expect("a mesh");
    let [same, changed] = &mesh.primitives[..] else {
        panic!("{} parts", mesh.primitives.len());
    };

    let same = &same.material;
    assert_eq!(
        (same.name.as_str(), same.base_color),
        ("oak", [1.0, 0.5, 0.25, 1.0])
    );
    assert_eq!((same.metallic, same.roughness), (0.25, 0.75));
    let kept = same.base_color_texture.as_ref().expect("its texture");
    assert_eq!(kept.texture.name, "wood");
    assert_eq!(
        (kept.sampler, kept.transform),
        (used.sampler, used.transform)
    );

    let changed = &changed.material;
    assert_eq!(changed.name, "oak changed");
    assert_eq!(changed.base_color, [0.25, 0.5, 1.0, 0.5]);
    assert_eq!((changed.metallic, changed.roughness), (0.75, 0.25));
    assert_eq!(
        (changed.normal_scale, changed.occlusion_strength),
        (2.0, 0.5)
    );
    assert_eq!(changed.emissive, [1.0, 2.0, 3.0]);
    assert_eq!(changed.alpha_mode, AlphaMode::Mask(0.25));
    assert!(changed.double_sided && changed.unlit);
    assert!(changed.base_color_texture.is_none());
    let glow = changed
        .emissive_texture
        .as_ref()
        .expect("the texture moved");
    assert_eq!((glow.texture.name.as_str(), glow.uv_set), ("wood", 1));
    assert_eq!(
        (glow.sampler.wrap_u, glow.sampler.wrap_v),
        (Wrap::Repeat, Wrap::ClampToEdge)
    );
    assert_eq!(glow.sampler.mag, Filter::Nearest);
    assert_eq!(glow.transform, [[4.0, 0.0], [0.0, 6.0], [0.5, 1.0]]);
}

#[test]
fn a_plugin_measures_a_layers_parts_and_hides_the_small_ones() {
    let Some(plugin) = load(limits()) else {
        return;
    };
    let mut registry = Registry::default();
    registry.register(plugin);
    let mut doc = with_parts();
    let before = nodes(&doc);
    let actions = run_in_app(&mut registry, "Hide Small Parts", &doc).expect("it runs");
    let done = make(the_edit(actions), &mut doc);
    let visible: Vec<bool> = nodes(&doc).iter().map(|n| n.visible).collect();
    assert_eq!(visible, [true, true, false]);
    undo(done, &mut doc);
    assert_eq!(nodes(&doc), before);
}

#[test]
fn a_job_reads_a_layers_meshes_only_if_it_asks_for_them() {
    let Some(plugin) = load(limits()) else {
        return;
    };
    let mut registry = Registry::default();
    registry.register(plugin);
    registry.register(load_tests(limits()).unwrap());
    let mut doc = with_parts();
    let before = nodes(&doc);
    let mut job = |label: &str, doc: &Document| {
        let mut actions = run_in_app(&mut registry, label, doc).expect("it runs");
        take_job(&mut actions).expect("a job asked for")
    };
    let mut output =
        run_job(job("Spread Parts", &doc), None).unwrap_or_else(|e| panic!("the job fails: {e:?}"));
    assert_eq!(output.message, "2 parts moved");
    let mut history = make_output(&mut output, &mut doc);
    // Each half its distance from the center, (2.005, 0.5), further: the
    // small one within its group, which stays.
    let at: Vec<Vec3> = nodes(&doc)
        .iter()
        .map(|n| n.local.w_axis.truncate())
        .collect();
    let expected = [
        Vec3::new(-0.7525, 0.0, 0.0),
        Vec3::new(4.0, 0.0, 0.0),
        Vec3::new(1.0, -0.2475, 0.0),
    ];
    for (at, expected) in at.iter().zip(expected) {
        assert!(at.abs_diff_eq(expected, 1e-4), "{at} for {expected}");
    }
    history.undo(&mut doc);
    assert_eq!(nodes(&doc), before);

    let without = run_job(job("Read Without Meshes", &doc), None).err();
    assert!(
        matches!(&without, Some(JobError::Failed(m)) if m.text.contains("no meshes to read")),
        "{without:?}"
    );
}
