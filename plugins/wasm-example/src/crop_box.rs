//! Crop to Box: a command whose result is previewed until it's applied. A
//! click places a box on the surface, and a gizmo moves, turns and sizes it, or
//! the tool's options do by numbers (`ui.xyz`); each step shows the active layer cropped to it (`open-preview`) without
//! changing the document, and the main action makes the crop, one undo step.
//! The same function asks for the edit both times. The volumes the layer's
//! crop has already (`layer.crop`) are kept, the box added after them
//! (`make-crop-volume`, `set-layer-crop`).

use std::sync::Mutex;

use gausswerk_plugin::glam::{Mat4, Quat, Vec3};
use gausswerk_plugin::prelude::*;

use crate::box_select::draw_box;
use crate::gausswerk::plugin::editing::{make_crop_volume, open_preview, set_layer_crop};
use crate::gausswerk::plugin::tool_control::{
    GizmoDrag, GizmoTransform, SurfacePick, hide_gizmo, pick_surface, redraw, show_gizmo,
};

pub const ID: &str = "crop-box";

/// A new box's half size, as a part of its distance from the camera.
const SIZE: f32 = 0.1;

/// The smallest a side is made: a crop's box has an inside.
const MIN_SIZE: f64 = 0.001;

struct CropBox {
    /// The layer it crops, and where it is in the scene: the cube from -1 to
    /// 1, placed by this.
    placed: Option<(u32, GizmoTransform)>,
    /// Cuts away what's inside instead of keeping it.
    cut: bool,
}

static BOX: Mutex<CropBox> = Mutex::new(CropBox {
    placed: None,
    cut: false,
});

pub fn register(app: &Registrar) -> Result<(), String> {
    let tool = app.add_tool(ID, "Crop to Box")?;
    tool.set_role(names::role::CLEAN_UP)?;
    tool.set_icon(names::icon::CROP)?;
    tool.set_description("Hides what's outside a box, or inside it.")?;
    tool.set_instructions(
        "Click the surface: place the box · Drag the gizmo: move, turn or size it",
    );
    tool.set_command()
}

pub fn input(input: &InputEvent) -> Result<(), String> {
    match (input.kind(), input.position()) {
        (InputKind::Press, Some(at)) => pick_surface(at, 0),
        _ => Ok(()),
    }
}

pub fn picked(pick: &SurfacePick, doc: &Document) -> Result<(), String> {
    let Some(point) = pick.point() else {
        return app_control::status("Nothing solid there");
    };
    let layer = doc.active_layer();
    let half = Vec3::from(point).distance(Vec3::from(pick.eye())) * SIZE;
    let transform = GizmoTransform {
        translation: point,
        rotation: (1.0, 0.0, 0.0, 0.0),
        scale: (half, half, half),
    };
    show_handles(transform)?;
    let mut tool = BOX.lock().unwrap();
    tool.placed = Some((layer, transform));
    tool.preview(doc)
}

fn show_handles(placed: GizmoTransform) -> Result<(), String> {
    let gizmo = show_gizmo(placed)?;
    gizmo.set_handles(&[
        names::gizmo_handle::TRANSLATE.into(),
        names::gizmo_handle::ROTATE.into(),
        names::gizmo_handle::SCALE.into(),
    ])?;
    // Along the box's own axes, as the crop is.
    gizmo.set_orientation(names::orientation::LOCAL)
}

pub fn gizmo_moved(drag: &GizmoDrag, doc: &Document) -> Result<(), String> {
    let mut tool = BOX.lock().unwrap();
    if let Some((_, placed)) = &mut tool.placed {
        *placed = drag.transform();
    }
    tool.preview(doc)
}

pub fn options(ui: &Ui) -> Result<(), String> {
    let tool = BOX.lock().unwrap();
    ui.checkbox("cut", "Cut away the inside", tool.cut);
    if let Some((_, placed)) = &tool.placed {
        ui.xyz("position", "Position", placed.translation);
        // The gizmo's scale is of half the box.
        let size = 2.0 * Vec3::from(placed.scale);
        let size = ui.xyz("size", "Size", size.into());
        size.set_range(Some(MIN_SIZE), None)?;
    }
    Ok(())
}

pub fn set_option(event: &Event, doc: &Document) -> Result<(), String> {
    let mut tool = BOX.lock().unwrap();
    if let Some(cut) = event.on() {
        tool.cut = cut;
        return tool.preview(doc);
    }
    let xyz = event.xyz().ok_or("neither a toggle nor X, Y and Z")?;
    let Some((_, placed)) = &mut tool.placed else {
        return Ok(());
    };
    match event.id().as_str() {
        "position" => placed.translation = xyz,
        _ => placed.scale = (0.5 * Vec3::from(xyz)).into(),
    }
    show_handles(*placed)?;
    tool.preview(doc)
}

/// "cancel": takes the box away, and its preview with it.
pub fn cancel(doc: &Document) -> Result<(), String> {
    let mut tool = BOX.lock().unwrap();
    tool.placed = None;
    hide_gizmo()?;
    tool.preview(doc)
}

/// The app takes the gizmo and the preview away with the tool.
pub fn deactivate() {
    BOX.lock().unwrap().placed = None;
}

pub fn marks(painter: &Painter) -> Result<(), String> {
    match &BOX.lock().unwrap().placed {
        Some((_, placed)) => draw_box(painter, placed, painter.selection_color()),
        None => Ok(()),
    }
}

pub fn action(action: &CommandAction) {
    action.set_label("Crop");
    action.set_hint("Hides the splats left out until the crop is changed or applied.");
    if BOX.lock().unwrap().placed.is_none() {
        action.set_why_not("Click where the box goes first.");
    }
}

pub fn run(doc: &Document) -> Result<(), String> {
    let mut tool = BOX.lock().unwrap();
    if tool.placed.is_none() {
        return Err("Click where the box goes first.".into());
    }
    tool.crop(doc)?;
    tool.placed = None;
    Ok(())
}

impl CropBox {
    /// Shows the layer cropped to the box, or as it is with none placed.
    fn preview(&self, doc: &Document) -> Result<(), String> {
        // Closed when it's dropped, at the end.
        let _shown = open_preview()?;
        self.crop(doc)?;
        redraw()
    }

    /// Asks for the crop: shown in a preview, made outside one.
    fn crop(&self, doc: &Document) -> Result<(), String> {
        let Some((index, placed)) = self.placed else {
            return Ok(());
        };
        let layer = doc.layer(index).ok_or("the layer is gone")?;
        // A crop is in its layer's space, so that it moves with the layer.
        let to_scene = Mat4::from_cols_slice(&layer.transform());
        let (w, x, y, z) = placed.rotation;
        let in_scene = Mat4::from_scale_rotation_translation(
            placed.scale.into(),
            Quat::from_xyzw(x, y, z, w),
            placed.translation.into(),
        );
        let (scale, q, at) = (to_scene.inverse() * in_scene).to_scale_rotation_translation();
        let shape = names::crop_shape::BOX;
        let volume = make_crop_volume(shape, at.into(), (q.w, q.x, q.y, q.z), scale.into())?;
        volume.set_cut(self.cut);
        let mut volumes = layer.crop();
        volumes.push(volume);
        set_layer_crop(index, &volumes.iter().collect::<Vec<_>>(), "Crop to Box")
    }
}
