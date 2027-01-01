//! The active crop volume's Volume section: its shape, what it keeps, and
//! its size, position and rotation as fields (Fit to selection is in the
//! volume's menu in the outliner, which leaves the selection be); and
//! its handles in the viewport, whatever tool is active: a dot on each face
//! resizes it (a dot of another of the layer's volumes makes that one
//! active). Moving and turning it as a whole is Move and Rotate's.

use glam::{Mat4, Vec3};
use gw_core::crop::{Crop, CropShape, CropVolume};
use gw_core::{Edit, LayerChange, Trs};
use gw_plugin_api::egui::{self, Color32, Pos2, Stroke};
use gw_plugin_api::{
    ActiveObject, AppliesTo, EditorContext, Panel, PanelAbout, PanelKind, Section, SectionGroup,
    ToolContext, glam, gw_core, icons,
};
use gw_plugin_kit::form::{self, Draft, Form};
use gw_plugin_kit::overlay::{HANDLE_REACH, to_screen};
use gw_plugin_kit::widgets;

/// Outlines of cutting volumes; keeping ones are in the selection's color.
const CUT: Color32 = Color32::from_rgb(235, 70, 90);
/// Segments per circle of a drawn sphere.
const CIRCLE_SEGMENTS: usize = 48;
/// The smallest half size the fields go down to.
const MIN_HALF: f32 = 1e-4;

/// A face's dot being dragged.
struct FaceDrag {
    /// The volume it's on.
    volume: usize,
    axis: usize,
    /// Which face: the one at +1 or −1 along `axis`.
    sign: f32,
    start: CropVolume,
    start_pointer: Pos2,
}

/// The volume's fields as edited: its position and rotation (Euler XYZ,
/// degrees) in its layer, and its size (twice its half size).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Fields {
    position: Vec3,
    rotation_deg: Vec3,
    size: Vec3,
}

impl Fields {
    fn of(v: &CropVolume) -> Self {
        Self {
            position: v.volume.translation,
            rotation_deg: widgets::euler_degrees(v.volume.rotation),
            size: v.volume.scale * 2.0,
        }
    }

    /// `v` with these fields.
    fn apply(&self, v: CropVolume) -> CropVolume {
        CropVolume {
            volume: Trs {
                translation: self.position,
                rotation: widgets::from_euler_degrees(self.rotation_deg),
                scale: (self.size * 0.5).abs().max(Vec3::splat(MIN_HALF)),
            },
            ..v
        }
    }
}

/// The Volume section, and the active volume's handles.
#[derive(Default)]
pub(crate) struct VolumeSection {
    face_drag: Option<FaceDrag>,
}

/// `crop` with volume `k` replaced by `volume`.
fn with_volume(crop: &Crop, k: usize, volume: CropVolume) -> Crop {
    let mut crop = crop.clone();
    crop.volumes[k] = volume;
    crop
}

/// Gives layer `layer` the crop `crop`, as one edit named `name`.
fn set_crop(ctx: &mut EditorContext<'_>, layer: usize, crop: Crop, name: &str) {
    let change = LayerChange::Crop(Some(crop));
    ctx.edit(name, Edit::ChangeLayer { layer, change });
}

/// Draws layer `layer` with `crop` this frame.
fn preview(ctx: &mut EditorContext<'_>, layer: usize, crop: Crop) {
    let change = LayerChange::Crop(Some(crop));
    ctx.preview(Edit::ChangeLayer { layer, change });
}

/// The active object, if it's a crop volume of a layer that has it: its
/// layer, its index and the layer's crop.
fn active_volume(ctx: &EditorContext<'_>) -> Option<(usize, usize, Crop)> {
    let ActiveObject::CropVolume { layer, volume } = ctx.active_object() else {
        return None;
    };
    let crop = ctx.document().layers()[layer].crop.clone()?;
    (volume < crop.volumes.len()).then_some((layer, volume, crop))
}

impl VolumeSection {
    /// Resizes a volume by dragging a face's dot (a press on another
    /// volume's dot makes it active); returns the crop as dragged, while a
    /// dot is being dragged.
    fn face_handles(
        &mut self,
        ctx: &mut ToolContext<'_>,
        layer: usize,
        active: usize,
        crop: &Crop,
    ) -> Option<Crop> {
        let (pointer, pressed, down) = ctx.ui().input(|i| {
            (
                i.pointer.latest_pos(),
                i.pointer.primary_pressed() && !i.modifiers.alt,
                i.pointer.primary_down(),
            )
        });
        // Edits held back (a job runs): the dots show, but don't move.
        if self.face_drag.is_none()
            && pressed
            && ctx.can_edit()
            && ctx.response().hovered()
            && let Some(pos) = pointer
            && let Some((d, volume, axis, sign)) = nearest_dot(ctx, layer, active, crop, pos)
            && d <= HANDLE_REACH
        {
            if volume != active {
                ctx.set_active_object(ActiveObject::CropVolume { layer, volume });
            }
            self.face_drag = Some(FaceDrag {
                volume,
                axis,
                sign,
                start: crop.volumes[volume],
                start_pointer: pos,
            });
        }
        let drag = self.face_drag.as_ref()?;
        let world = ctx.document().layers()[layer].transform.matrix() * drag.start.volume.matrix();
        let screen =
            |p: Vec3| to_screen(&ctx.view(), ctx.response().rect, world.transform_point3(p));
        let face = screen(Vec3::AXES[drag.axis] * drag.sign);
        let center = screen(Vec3::ZERO);
        let dragged = match (face, center, pointer) {
            (Some(face), Some(center), Some(pos)) => {
                // How far along the axis, as a fraction of the half size,
                // the pointer moved the face.
                let axis_px = face - center;
                let length = axis_px.length().max(1.0);
                let t = (pos - drag.start_pointer).dot(axis_px / length) / length;
                resized(&drag.start, drag.axis, drag.sign, t)
            }
            _ => drag.start,
        };
        let volume = drag.volume;
        let dragged_crop = with_volume(crop, volume, dragged);
        if down {
            return Some(dragged_crop);
        }
        let start = drag.start;
        self.face_drag = None;
        if dragged != start {
            set_crop(ctx, layer, dragged_crop, "Resize Crop Volume");
        }
        None
    }
}

/// The face dot of `crop`'s volumes (on layer `layer`) nearest `pos`:
/// its distance in points, volume, axis and sign. The active volume's wins
/// a tie, as its dots are on top.
fn nearest_dot(
    ctx: &ToolContext<'_>,
    layer: usize,
    active: usize,
    crop: &Crop,
    pos: Pos2,
) -> Option<(f32, usize, usize, f32)> {
    let placed = ctx.document().layers()[layer].transform.matrix();
    (0..crop.volumes.len())
        .flat_map(|k| (0..6).map(move |h| (k, h)))
        .filter_map(|(k, h)| {
            let (axis, sign) = (h / 2, if h % 2 == 0 { 1.0 } else { -1.0 });
            let world = placed * crop.volumes[k].volume.matrix();
            let p = to_screen(
                &ctx.view(),
                ctx.response().rect,
                world.transform_point3(Vec3::AXES[axis] * sign),
            )?;
            let d = p.distance(pos) - if k == active { 0.5 } else { 0.0 };
            Some((d, k, axis, sign))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
}

/// `v` with the face at `sign` along `axis` moved out by `t` half sizes
/// (in by a negative `t`), the opposite face staying put.
fn resized(v: &CropVolume, axis: usize, sign: f32, t: f32) -> CropVolume {
    let trs = v.volume;
    // Not past the opposite face.
    let t = t.max(-1.98);
    let mut scale = trs.scale;
    scale[axis] *= 1.0 + t * 0.5;
    let shift = trs.rotation * (Vec3::AXES[axis] * trs.scale[axis] * sign * t * 0.5);
    CropVolume {
        volume: Trs {
            translation: trs.translation + shift,
            scale,
            ..trs
        },
        ..*v
    }
}

/// Draws volume `v` placed by `world` (unit volume to world), with its
/// face dots; the active one stands out, one turned off is faint.
fn draw(ctx: &ToolContext<'_>, v: &CropVolume, world: Mat4, active: bool) {
    let screen = |p: Vec3| to_screen(&ctx.view(), ctx.response().rect, world.transform_point3(p));
    let color = if v.cut { CUT } else { ctx.selection_color() };
    let alpha = match (v.enabled, active) {
        (true, true) => 1.0,
        (true, false) => 0.55,
        (false, _) => 0.35,
    };
    let width = if active { 1.5 } else { 1.0 };
    let stroke = Stroke::new(width, color.gamma_multiply(alpha));
    let line = |a: Vec3, b: Vec3| {
        if let (Some(a), Some(b)) = (screen(a), screen(b)) {
            ctx.painter().line_segment([a, b], stroke);
        }
    };
    match v.shape {
        CropShape::Box => {
            for axis in 0..3 {
                let (u, w) = (Vec3::AXES[(axis + 1) % 3], Vec3::AXES[(axis + 2) % 3]);
                for (su, sw) in [(1.0, 1.0), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)] {
                    let base = u * su + w * sw;
                    line(base - Vec3::AXES[axis], base + Vec3::AXES[axis]);
                }
            }
        }
        CropShape::Sphere => {
            for axis in 0..3 {
                let (u, w) = (Vec3::AXES[(axis + 1) % 3], Vec3::AXES[(axis + 2) % 3]);
                let at = |k: usize| {
                    let a = k as f32 / CIRCLE_SEGMENTS as f32 * std::f32::consts::TAU;
                    u * a.cos() + w * a.sin()
                };
                for k in 0..CIRCLE_SEGMENTS {
                    line(at(k), at(k + 1));
                }
            }
        }
    }
    let radius = if active { 4.5 } else { 3.5 };
    for axis in Vec3::AXES {
        for p in [axis, -axis].into_iter().filter_map(screen) {
            ctx.painter()
                .circle_filled(p, radius, color.gamma_multiply(alpha.max(0.7)));
        }
    }
}

/// Writes volume `volume` of `crop`, layer `layer`'s: each change is an edit, its
/// numbers' as they're let go.
fn volume_lines(
    form: &mut Form,
    ctx: &mut EditorContext<'_>,
    (layer, volume): (usize, usize),
    crop: &Crop,
) {
    let v = crop.volumes[volume];
    let mut picked = v;
    let shapes = [
        (
            CropShape::Box,
            "Box",
            "A box, resized by the dots on its faces",
        ),
        (
            CropShape::Sphere,
            "Sphere",
            "A sphere, or an ellipsoid once a dot is dragged",
        ),
    ];
    if form.choice("Shape", &mut picked.shape, shapes).changed() {
        let crop = with_volume(crop, volume, picked);
        set_crop(ctx, layer, crop, "Crop Volume Shape");
    }
    let keeps = [
        (
            false,
            "Inside",
            "Keep what's inside it (with several, inside any of them)",
        ),
        (true, "Outside", "Cut away what's inside it"),
    ];
    if form.choice("Keep", &mut picked.cut, keeps).changed() {
        let crop = with_volume(crop, volume, picked);
        set_crop(ctx, layer, crop, "Crop Volume Keep");
    }
    // Only splats have ghosts.
    if !ctx.document().layers()[layer].is_mesh() {
        let mut ghosts = ctx.view_settings().ghost_cut;
        let checkbox = form.checkbox("Show the cut part", &mut ghosts);
        let hint = "Shows what the crop cuts away as faint gray ghosts, while a volume is active";
        if checkbox.hint(hint).changed() {
            ctx.view_settings_mut().ghost_cut = ghosts;
        }
    }
    // No defaults: a volume is placed where it's needed.
    let placed = form.draft(&Fields::of(&v), |form, fields| {
        form.xyz("Position", &mut fields.position).headed();
        form.xyz("Rotation", &mut fields.rotation_deg)
            .unit("°")
            .speed(0.5);
        form.xyz("Size", &mut fields.size);
    });
    match placed {
        Draft::Same => {}
        Draft::Held(fields) => {
            preview(ctx, layer, with_volume(crop, volume, fields.apply(v)));
        }
        Draft::Made(fields) => {
            let crop = with_volume(crop, volume, fields.apply(v));
            set_crop(ctx, layer, crop, "Edit Crop Volume");
        }
    }
}

impl Panel for VolumeSection {
    fn about(&self) -> PanelAbout<'_> {
        PanelAbout {
            kind: PanelKind::Section(Section {
                applies_to: AppliesTo::CROP_VOLUMES,
                ..Section::new(SectionGroup::Placement)
            }),
            icon: icons::CROP,
            description: "The active crop volume: its shape, what it keeps, its size, position and rotation.",
            keywords: &["crop", "box", "sphere", "keep", "cut"],
            order: 0,
            ..PanelAbout::new("volume", "Volume")
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, ctx: &mut EditorContext<'_>) {
        let Some((layer, volume, crop)) = active_volume(ctx) else {
            return;
        };
        form::show(ui, |form| {
            form.scope(format!("{layer}/{volume}"), |form| {
                volume_lines(form, ctx, (layer, volume), &crop);
            });
        });
    }

    fn handles(&mut self, ctx: &mut ToolContext<'_>) -> bool {
        let Some((layer, active, crop)) = active_volume(ctx) else {
            self.face_drag = None;
            return false;
        };
        let dragged = self.face_handles(ctx, layer, active, &crop);
        if let Some(shown) = &dragged {
            preview(ctx, layer, shown.clone());
        }
        // Else as the tool previews it (Move dragging the volume).
        let shown = dragged.unwrap_or_else(|| {
            ctx.layer_preview(layer)
                .and_then(|l| l.crop)
                .filter(|c| c.volumes.len() == crop.volumes.len())
                .unwrap_or(crop)
        });
        let placed = ctx.document().layers()[layer].transform.matrix();
        // The active volume last, on top.
        let order = (0..shown.volumes.len())
            .filter(|&k| k != active)
            .chain([active]);
        for k in order {
            let v = &shown.volumes[k];
            draw(ctx, v, placed * v.volume.matrix(), k == active);
        }
        let near = ctx
            .ui()
            .input(|i| i.pointer.hover_pos())
            .is_some_and(|pos| {
                nearest_dot(ctx, layer, active, &shown, pos)
                    .is_some_and(|(d, ..)| d <= HANDLE_REACH)
            });
        let hovered = ctx.response().hovered();
        self.face_drag.is_some() || (hovered && near && ctx.can_edit())
    }
}

#[cfg(test)]
mod tests {
    use glam::Quat;

    use super::*;

    #[test]
    fn dragging_a_face_keeps_the_opposite_one() {
        let v = CropVolume::around(CropShape::Box, Vec3::ZERO, Vec3::new(2.0, 4.0, 2.0));
        // The +Y face out by half its half size: 4 → 5.
        let r = resized(&v, 1, 1.0, 0.5);
        assert!(r.contains(Vec3::new(1.0, 4.9, 1.0)) && !r.contains(Vec3::new(1.0, 5.1, 1.0)));
        assert!(r.contains(Vec3::new(1.0, 0.1, 1.0)) && !r.contains(Vec3::new(1.0, -0.1, 1.0)));
        // The −X face in: 0 → 1.
        let r = resized(&v, 0, -1.0, -1.0);
        assert!(!r.contains(Vec3::new(0.9, 2.0, 1.0)) && r.contains(Vec3::new(1.1, 2.0, 1.0)));
    }

    #[test]
    fn the_fields_give_back_the_volume() {
        let mut v = CropVolume::around(CropShape::Sphere, Vec3::ZERO, Vec3::new(2.0, 4.0, 6.0));
        v.volume.rotation = Quat::from_rotation_y(0.5);
        let back = Fields::of(&v).apply(v);
        assert!(
            back.volume
                .translation
                .abs_diff_eq(v.volume.translation, 1e-5)
        );
        assert!(back.volume.scale.abs_diff_eq(v.volume.scale, 1e-5));
        assert!(back.volume.rotation.abs_diff_eq(v.volume.rotation, 1e-5));
        // A size of zero keeps the volume from collapsing.
        let flat = Fields {
            size: Vec3::new(0.0, 1.0, 1.0),
            ..Fields::of(&v)
        };
        assert!(flat.apply(v).volume.scale.min_element() >= MIN_HALF);
    }
}
