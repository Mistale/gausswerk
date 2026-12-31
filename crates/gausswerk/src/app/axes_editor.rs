//! Turning the selection's local axes without moving the selection, for when
//! the automatic ones don't match what the user has in mind.

use glam::{Mat4, Quat, Vec3};
use gw_plugin_api::egui::{self, Color32, Stroke};
use gw_plugin_api::transform_gizmo_egui::config::GizmoModeKind;
use gw_plugin_api::transform_gizmo_egui::math::Transform;
use gw_plugin_api::transform_gizmo_egui::{
    Gizmo, GizmoConfig, GizmoMode, GizmoOrientation, GizmoVisuals,
};
use gw_plugin_api::{Orientation, Tool, ToolAbout, ToolContext};
use gw_plugin_kit::gizmo::{gizmo_transform, matrix, row_matrix};
use gw_plugin_kit::overlay;

use super::GausswerkApp;

/// Angle steps while Ctrl is held.
const SNAP_DEGREES: f32 = 15.0;
/// Length of the drawn axes, in points.
const AXIS_LENGTH: f32 = 110.0;

/// Turning the selection's local axes by hand.
#[derive(Default)]
pub(super) struct Axes {
    /// They're being turned (Edit axes on, or D held) this frame.
    pub(super) editing: bool,
    pub(super) editor: AxesEditor,
}

impl GausswerkApp {
    /// Whether the selection's local axes are being edited this frame: the
    /// Edit toggle is on, or D is held. Only with a selection.
    pub(super) fn update_axes_editing(&mut self, ctx: &egui::Context) {
        let has_selection =
            self.session.shared.counts.selected > 0 || self.session.shared.face_counts.selected > 0;
        if !has_selection {
            self.session.shared.transform_settings.edit_axes = false;
        }
        let hold_d = !ctx.egui_wants_keyboard_input()
            && !self.navigation.held_keys.contains(egui::Key::D)
            && ctx.input(|i| {
                i.key_down(egui::Key::D) && i.modifiers.is_none() && !i.pointer.secondary_down()
            });
        self.axes.editing = self.session.document().is_some()
            && has_selection
            && (self.session.shared.transform_settings.edit_axes || hold_d);
        if self.axes.editing {
            // Editing them only makes sense if they're used.
            self.session.shared.transform_settings.orientation = Orientation::Local;
        }
    }
}

/// A rotation gizmo that turns the selection's local axes. The app runs it
/// instead of the active tool while axes are being edited.
#[derive(Default)]
pub(super) struct AxesEditor {
    gizmo: Gizmo,
    /// The gizmo transform as the drag in progress left it.
    drag: Option<Transform>,
    /// The axes before that drag, to put back if it's cancelled.
    start: Option<Quat>,
}

impl Tool for AxesEditor {
    fn about(&self) -> ToolAbout<'_> {
        ToolAbout::new("edit-axes", "Edit Axes")
    }

    fn update(&mut self, ctx: &mut ToolContext<'_>) {
        let target = ctx.target();
        let rect = ctx.response().rect;
        if !target.is_selection() {
            self.drag = None;
            ctx.painter().text(
                rect.center_top() + egui::vec2(0.0, 24.0),
                egui::Align2::CENTER_TOP,
                "Select splats or faces to edit their axes (a layer's axes are its rotation)",
                egui::FontId::proportional(14.0),
                Color32::from_gray(220),
            );
            return;
        }
        let (snap, down) = ctx
            .ui()
            .input(|i| (i.modifiers.command, i.pointer.primary_down()));
        self.gizmo.update_config(GizmoConfig {
            view_matrix: row_matrix(ctx.view().view),
            projection_matrix: row_matrix(ctx.view().proj),
            viewport: rect,
            modes: GizmoMode::all_from_kind(GizmoModeKind::Rotate),
            orientation: GizmoOrientation::Local,
            snapping: snap,
            snap_angle: SNAP_DEGREES.to_radians(),
            pixels_per_point: ctx.ui().ctx().pixels_per_point(),
            visuals: GizmoVisuals {
                gizmo_size: 90.0,
                ..Default::default()
            },
            ..Default::default()
        });

        let current = self
            .drag
            .unwrap_or_else(|| gizmo_transform(target.pivot, target.orientation));
        let mut axes = target.orientation;
        match gw_plugin_kit::gizmo::interact(&mut self.gizmo, ctx, &[current]) {
            Some((_, new)) => {
                if self.drag.is_none() {
                    self.start = Some(target.orientation);
                }
                self.drag = Some(new[0]);
                axes = matrix(&new[0]).to_scale_rotation_translation().1;
                ctx.set_local_axes(Some(axes));
            }
            None if down && self.drag.is_some() => {}
            None => {
                self.drag = None;
                self.start = None;
            }
        }
        draw_axes(ctx, target.pivot, axes);
    }

    fn cancel_drag(&mut self, ctx: &mut ToolContext<'_>) {
        self.drag = None;
        self.gizmo = Gizmo::default();
        let target = ctx.target();
        if !target.is_selection() {
            self.start = None;
            return;
        }
        // The axes turn as the gizmo does: turn them back. (`target` still
        // has the turned ones this frame.)
        let axes = self.start.unwrap_or(target.orientation);
        if self.start.take().is_some() {
            ctx.set_local_axes(Some(axes));
        }
        draw_axes(ctx, target.pivot, axes);
    }

    fn deactivate(&mut self) {
        self.drag = None;
        self.start = None;
    }
}

/// Draws the axes of `axes` from `pivot`, labelled, so the frame is visible
/// while it's being turned.
fn draw_axes(ctx: &ToolContext<'_>, pivot: Vec3, axes: glam::Quat) {
    let rect = ctx.response().rect;
    let to_screen = |p: Vec3| overlay::to_screen(&ctx.view(), rect, p);
    let Some(center) = to_screen(pivot) else {
        return;
    };
    // World length that shows as `AXIS_LENGTH` across the view at the pivot.
    let right = Mat4::inverse(&ctx.view().view).x_axis.truncate();
    let Some(side) = to_screen(pivot + right) else {
        return;
    };
    let length = AXIS_LENGTH / center.distance(side).max(1e-3);
    let colors = [
        Color32::from_rgb(235, 70, 70),
        Color32::from_rgb(90, 210, 90),
        Color32::from_rgb(80, 140, 255),
    ];
    for (k, (label, color)) in ["X", "Y", "Z"].into_iter().zip(colors).enumerate() {
        let tip = pivot + axes * (Vec3::AXES[k] * length);
        if let Some(end) = to_screen(tip) {
            ctx.painter()
                .line_segment([center, end], Stroke::new(2.0, color));
            ctx.painter().text(
                end + (end - center).normalized() * 9.0,
                egui::Align2::CENTER_CENTER,
                label,
                egui::FontId::proportional(13.0),
                color,
            );
        }
    }
}
