//! The outliner's Measurements group, after the layers: a row per kept
//! measurement with its eye, and the active one's header. A measurement
//! belongs to the scene, not to a layer; its section (with its points and
//! lengths) and its handles are the Measure plugin's.

use gw_plugin_api::gw_core::Edit;
use gw_plugin_api::gw_core::measure::{MeasureKind, Measurement};
use gw_plugin_api::{ActiveObject, EditorContext, icons};
use gw_plugin_kit::form::Form;
use gw_plugin_kit::widgets;

use crate::rename::Row;
use crate::tree::{eye, group};
use crate::{LayersPanel, title_line};

impl LayersPanel {
    /// The Measurements group, if there are any.
    pub(crate) fn measurement_group(&mut self, form: &mut Form, ctx: &mut EditorContext<'_>) {
        let measurements = ctx.document().measurements();
        if measurements.is_empty() {
            return;
        }
        let active = ctx.active_object();
        let unfold = matches!(active, ActiveObject::Measurement(_)) && self.reveals(active);
        group(form, "Measurements", unfold, |form| {
            for (k, m) in measurements.iter().enumerate() {
                form.scope(k, |form| {
                    form.leaf(|form| self.measurement_line(form, ctx, k, m));
                });
            }
        });
    }

    /// What's on measurement `k`'s row: its eye and its name, which makes it
    /// the active object (a double-click renames it).
    fn measurement_line(
        &mut self,
        form: &mut Form,
        ctx: &mut EditorContext<'_>,
        k: usize,
        m: &Measurement,
    ) {
        if eye(form, m.visible, "Visible", "Show or hide the measurement") {
            let name = if m.visible {
                "Hide Measurement"
            } else {
                "Show Measurement"
            };
            Self::change_measurement(ctx, k, name, |m| m.visible = !m.visible);
        }
        if self.rename_line(form, ctx, Row::Measurement, k) {
            return;
        }
        let object = ActiveObject::Measurement(k);
        let active = ctx.active_object() == object;
        let row = form
            .item(&m.name, active)
            .reveal(active && self.reveals(object))
            .icon(icons::RULER)
            .dimmed(!m.visible)
            .hint("Double-click to rename, right-click for more.")
            .menu(|form| self.measurement_menu(form, ctx, k));
        if row.clicked() {
            ctx.set_active_object(object);
        }
        if row.double_clicked() {
            self.start_rename(ctx.document(), Row::Measurement, k);
        }
    }

    /// The commands for measurement `k`: in its row's context menu and in
    /// its header's ⋯.
    fn measurement_menu(&mut self, form: &mut Form, ctx: &mut EditorContext<'_>, k: usize) {
        if form.button("Rename").clicked() {
            self.start_rename(ctx.document(), Row::Measurement, k);
        }
        form.separator();
        let delete = form.button("Delete").hint("Delete the measurement.");
        if delete.clicked() {
            ctx.edit("Delete Measurement", Edit::RemoveMeasurement { index: k });
        }
    }

    /// The active measurement's header: its name, its menu, and what it
    /// measures.
    pub(crate) fn measurement_header(
        &mut self,
        form: &mut Form,
        ctx: &mut EditorContext<'_>,
        k: usize,
    ) {
        let doc = ctx.document();
        let Some(m) = doc.measurements().get(k) else {
            return;
        };
        let name = format!("{}  {}", icons::RULER, m.name);
        let commands = "Rename or delete the measurement.";
        let menu = |form: &mut Form| self.measurement_menu(form, ctx, k);
        if title_line(form, &name, true, commands, menu) {
            self.start_rename(doc, Row::Measurement, k);
        }
        form.reading(summary(m, doc.units_per_meter()));
    }

    /// Changes measurement `index` by `change`, as one edit.
    pub(crate) fn change_measurement(
        ctx: &mut EditorContext<'_>,
        index: usize,
        name: &str,
        change: impl FnOnce(&mut Measurement),
    ) {
        let Some(mut measurement) = ctx.document().measurements().get(index).cloned() else {
            return;
        };
        change(&mut measurement);
        ctx.edit(name, Edit::ChangeMeasurement { index, measurement });
    }
}

/// What a measurement measures, in a line: its kind, how many points, and
/// its length.
pub(crate) fn summary(m: &Measurement, units_per_meter: Option<f32>) -> String {
    let length = widgets::format_length(m.length().abs(), units_per_meter);
    match &m.kind {
        MeasureKind::Distance { points } if points.len() > 2 => {
            format!("Distance · {} points · total {length}", points.len())
        }
        MeasureKind::Distance { .. } => format!("Distance · {length}"),
        MeasureKind::FromPlane { targets, .. } if targets.len() > 1 => {
            format!("From plane · {} points · last {length}", targets.len())
        }
        MeasureKind::FromPlane { .. } => format!("From plane · {length}"),
    }
}
