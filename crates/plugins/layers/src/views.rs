//! The outliner's Views group, after the measurements: a row per saved view
//! with its eye and a button that goes there, and the active one's header.
//! A view belongs to the scene, not to a layer; its Viewpoint section (its camera,
//! for exact input) and its drawing in the viewport are the Output
//! plugin's, which also saves new ones (View → Save View).

use gw_plugin_api::gw_core::Edit;
use gw_plugin_api::gw_core::saved_view::SavedView;
use gw_plugin_api::{ActiveObject, CameraMove, EditorContext, icons};
use gw_plugin_kit::form::Form;
use gw_plugin_kit::widgets;

use crate::rename::Row;
use crate::tree::{eye, group};
use crate::{LayersPanel, title_line};

impl LayersPanel {
    /// The Views group, if there are any.
    pub(crate) fn view_group(&mut self, form: &mut Form, ctx: &mut EditorContext<'_>) {
        let views = ctx.document().views();
        if views.is_empty() {
            return;
        }
        let active = ctx.active_object();
        let unfold = matches!(active, ActiveObject::View(_)) && self.reveals(active);
        group(form, "Views", unfold, |form| {
            for (k, view) in views.iter().enumerate() {
                form.scope(k, |form| {
                    form.leaf(|form| self.view_line(form, ctx, k, view));
                });
            }
        });
    }

    /// What's on view `k`'s row: its eye, its name, which makes it the active
    /// object (a double-click renames it), and a button that goes there.
    fn view_line(
        &mut self,
        form: &mut Form,
        ctx: &mut EditorContext<'_>,
        k: usize,
        view: &SavedView,
    ) {
        let hint = "Show or hide the view's camera";
        if eye(form, view.visible, "Visible", hint) {
            let name = if view.visible {
                "Hide View"
            } else {
                "Show View"
            };
            Self::change_view(ctx, k, name, |v| v.visible = !v.visible);
        }
        if self.rename_line(form, ctx, Row::View, k) {
            return;
        }
        form.at_end(|form| {
            if form
                .icon_button(icons::SIGN_IN, "Go to the view.")
                .clicked()
            {
                ctx.move_camera(CameraMove::Go(view.pose));
            }
            let object = ActiveObject::View(k);
            let active = ctx.active_object() == object;
            let row = form
                .item(&view.name, active)
                .reveal(active && self.reveals(object))
                .icon(icons::VIDEO_CAMERA)
                .dimmed(!view.visible)
                .hint("Double-click to rename, right-click for more.")
                .menu(|form| self.view_menu(form, ctx, k, view));
            if row.clicked() {
                ctx.set_active_object(object);
            }
            if row.double_clicked() {
                self.start_rename(ctx.document(), Row::View, k);
            }
        });
    }

    /// The commands for view `k`: in its row's context menu and in its
    /// header's ⋯.
    fn view_menu(
        &mut self,
        form: &mut Form,
        ctx: &mut EditorContext<'_>,
        k: usize,
        view: &SavedView,
    ) {
        let go = form.button("Go to View");
        if go.hint("Look from the view's camera.").clicked() {
            ctx.move_camera(CameraMove::Go(view.pose));
        }
        let set = form.button("Set from Viewport");
        if (set.hint("Make the view the viewport's camera as it is now.")).clicked() {
            let pose = ctx.camera().pose();
            Self::change_view(ctx, k, "Set View from Viewport", |v| v.pose = pose);
        }
        if form.button("Rename").clicked() {
            self.start_rename(ctx.document(), Row::View, k);
        }
        form.separator();
        if form.button("Delete").hint("Delete the view.").clicked() {
            ctx.edit("Delete View", Edit::RemoveView { index: k });
        }
    }

    /// The active view's header: its name, its menu, and its camera.
    pub(crate) fn view_header(&mut self, form: &mut Form, ctx: &mut EditorContext<'_>, k: usize) {
        let doc = ctx.document();
        let Some(view) = doc.views().get(k) else {
            return;
        };
        let name = format!("{}  {}", icons::VIDEO_CAMERA, view.name);
        let commands = "Go to, set, rename or delete the view.";
        let menu = |form: &mut Form| self.view_menu(form, ctx, k, view);
        if title_line(form, &name, true, commands, menu) {
            self.start_rename(doc, Row::View, k);
        }
        form.reading(summary(view, doc.units_per_meter()));
    }

    /// Changes view `index` by `change`, as one edit.
    pub(crate) fn change_view(
        ctx: &mut EditorContext<'_>,
        index: usize,
        name: &str,
        change: impl FnOnce(&mut SavedView),
    ) {
        let Some(mut view) = ctx.document().views().get(index).cloned() else {
            return;
        };
        change(&mut view);
        ctx.edit(name, Edit::ChangeView { index, view });
    }
}

/// A view's camera in a line: its projection, field of view (or height,
/// for an orthographic one) and distance to what it looks at.
pub(crate) fn summary(view: &SavedView, units_per_meter: Option<f32>) -> String {
    let pose = &view.pose;
    let distance = widgets::format_length(pose.distance(), units_per_meter);
    if pose.orthographic {
        let height = 2.0 * pose.distance() * (pose.fov_y * 0.5).tan();
        let height = widgets::format_length(height, units_per_meter);
        format!("Orthographic · {height} high · {distance} away")
    } else {
        let fov = pose.fov_y.to_degrees();
        format!("Perspective · {fov:.0}° · {distance} away")
    }
}
