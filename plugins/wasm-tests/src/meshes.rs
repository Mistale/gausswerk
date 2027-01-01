//! Layers of meshes: a layer's materials read, copied and changed, its faces
//! hidden and split off, and layers, nodes and faces that can't be.

use gausswerk_plugin::editing::{
    NewLayer, Paint, StateChange, add_mesh_layer, apply_crop, change_face_states, make_crop_volume,
    open_step, paint_faces, set_layer_crop, set_layer_node_visible, split_off_faces,
};
use gausswerk_plugin::host::SettingValue;
use gausswerk_plugin::mesh_io::{
    AlphaMode, Material, MeshBuilder, MeshScene, TextureRef, Vertices,
};
use gausswerk_plugin::names::{layer_setting, material_texture};
use gausswerk_plugin::prelude::*;
use gausswerk_plugin::selecting::select_faces;
use gausswerk_plugin::types::{FaceBits, FaceSet};

/// The active layer's scene.
fn active_meshes(doc: &Document) -> Result<MeshScene, String> {
    let scene = doc.layer(doc.active_layer()).and_then(|l| l.meshes());
    scene.ok_or("the active layer has no meshes to read".into())
}

/// Says how many nodes the active layer has.
pub(crate) fn count_nodes(doc: &Document) -> Result<(), String> {
    let nodes = active_meshes(doc)?.nodes();
    app_control::status(&format!("{} nodes", nodes.len()))
}

/// Adds a triangle to mesh `mesh`.
fn add_triangle(scene: &MeshBuilder, mesh: u32, material: Option<u32>) -> Result<(), String> {
    let part = scene.add_primitive(mesh, material)?;
    let vertices = Vertices {
        positions: vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
        ..Vertices::default()
    };
    scene.add_vertices(mesh, part, &vertices)?;
    scene.add_triangles(mesh, part, &[0, 1, 2])
}

/// Adds a layer of a triangle per material of the active layer, each as it is,
/// then one per material changed in all it can be.
pub(crate) fn copy_materials(doc: &Document) -> Result<(), String> {
    let scene = active_meshes(doc)?;
    let copy = MeshBuilder::new();
    // In the scene's order, so the materials' numbers name the same ones.
    for texture in (0..scene.texture_count()).filter_map(|t| scene.texture(t)) {
        copy.add_texture(&texture)?;
    }
    let mesh = copy.add_mesh("Materials")?;
    let add = |material: &Material| add_triangle(&copy, mesh, Some(copy.add_material(material)?));
    let materials = scene.materials();
    for material in &materials {
        add(material)?;
    }
    for material in &materials {
        change_material(material)?;
        add(material)?;
    }
    add_mesh_layer(&NewLayer::new("Materials"), copy, false, "Copy Materials")
}

/// Turns everything about `m` into something else, and has what its color's
/// texture was glow instead.
fn change_material(m: &Material) -> Result<(), String> {
    m.set_name(&format!("{} changed", m.name()));
    let (r, g, b, a) = m.base_color();
    m.set_base_color((b, g, r, a / 2.0))?;
    m.set_metallic(1.0 - m.metallic())?;
    m.set_roughness(1.0 - m.roughness())?;
    m.set_normal_scale(m.normal_scale() * 2.0)?;
    m.set_occlusion_strength(m.occlusion_strength() / 2.0)?;
    let (r, g, b) = m.emissive();
    m.set_emissive((r + 1.0, g + 2.0, b + 3.0))?;
    m.set_alpha_mode(match m.alpha_mode() {
        AlphaMode::Opaque => AlphaMode::Mask(0.25),
        AlphaMode::Mask(_) => AlphaMode::Blend,
        AlphaMode::Blend => AlphaMode::Opaque,
    })?;
    m.set_double_sided(!m.double_sided());
    m.set_unlit(!m.unlit());
    let Some(used) = m.texture(material_texture::BASE_COLOR) else {
        return Ok(());
    };
    m.clear_texture(material_texture::BASE_COLOR)?;
    let (u, v) = (used.wrap_u(), used.wrap_v());
    let changed = TextureRef::new(0);
    changed.set_texture(used.texture());
    changed.set_uv_set(1 - used.uv_set())?;
    changed.set_wrap(v, u);
    changed.set_nearest(!used.nearest());
    let transform: Vec<f32> = used.transform().iter().map(|v| v * 2.0).collect();
    changed.set_transform(&transform)?;
    m.set_texture(material_texture::EMISSIVE, &changed)
}

/// Adds a layer of a triangle with a crop that cuts it along x = 0.5, and
/// applies the same crop to layer 1, as one step.
pub(crate) fn crop_meshes() -> Result<(), String> {
    let unturned = (1.0, 0.0, 0.0, 0.0);
    let half = make_crop_volume("box", (0.0, 0.0, 0.0), unturned, (0.5, 2.0, 1.0))?;
    let step = open_step("Crop Meshes")?;
    set_layer_crop(1, &[&half], "Crop")?;
    apply_crop(1, "Apply Crop")?;
    let layer = NewLayer::new("Cropped");
    layer.set_crop(&[&half]);
    let scene = MeshBuilder::new();
    add_triangle(&scene, scene.add_mesh("Triangle")?, None)?;
    add_mesh_layer(&layer, scene, false, "Add Cropped")?;
    drop(step);
    Ok(())
}

/// Asks for layers and nodes that can't be: their errors are the status.
pub(crate) fn bad_layers(doc: &Document) -> Result<(), String> {
    let layer = NewLayer::new("Bad");
    let mut errors = vec![
        add_mesh_layer(&layer, MeshBuilder::new(), false, "Empty"),
        MeshBuilder::new().leave_out("its textures"),
        layer.set_transform((0.0, 0.0, 0.0), (1.0, 0.0, 0.0, 0.0), (1.0, 0.0, 1.0)),
        set_layer_node_visible(doc.active_layer(), 99, false, "Hide"),
    ];
    layer.set_setting(
        layer_setting::LIGHTING_CAPTURED_LIGHT,
        &SettingValue::Number(2.0),
    )?;
    let lit = MeshBuilder::new();
    add_triangle(&lit, lit.add_mesh("Triangle")?, None)?;
    errors.push(add_mesh_layer(&layer, lit, false, "Captured"));
    let said: Vec<String> = errors.into_iter().filter_map(Result::err).collect();
    app_control::status(&said.join("; "))
}

/// Hides the first face of layer 1 and splits off the others, then asks for
/// faces that aren't there: the errors are the status.
pub(crate) fn face_edits() -> Result<(), String> {
    let face = |layer, node| {
        // The first of them, and one past the last, which is left out.
        vec![FaceBits {
            layer,
            node,
            primitive: 0,
            bits: vec![1 | 1 << 31],
        }]
    };
    let first = FaceSet::Faces(face(1, 0));
    change_face_states(&first, StateChange::Hide, "Hide Face")?;
    split_off_faces(&FaceSet::Layer(1), "Split Off Faces")?;
    let paint = Paint::new();
    let errors = [
        select_faces(
            &FaceSet::Faces(face(1, 99)),
            SelectionMode::Set,
            "Select Faces",
        ),
        paint_faces(&face(0, 0), &paint, "Paint Faces"),
        split_off_faces(&FaceSet::Layer(9), "Split Off Faces"),
    ];
    let said: Vec<String> = errors.into_iter().filter_map(Result::err).collect();
    app_control::status(&said.join("; "))
}
