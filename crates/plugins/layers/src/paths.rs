//! The outliner's Paths group, after the views: a row per camera path with
//! its eye, and the active one's header. A path belongs to the scene, not
//! to a layer; its Keys section, its timeline and its drawing in the
//! viewport are the Output plugin's, which also starts new ones (View →
//! New Camera Path).

use gw_plugin_api::gw_core::Edit;
use gw_plugin_api::gw_core::camera_path::CameraPath;
use gw_plugin_api::{ActiveObject, EditorContext, icons};
use gw_plugin_kit::form::Form;

use crate::rename::Row;
use crate::tree::{eye, group};
use crate::{LayersPanel, title_line};

impl LayersPanel {
    /// The Paths group, if there are any.
    pub(crate) fn path_group(&mut self, form: &mut Form, ctx: &mut EditorContext<'_>) {
        let paths = ctx.document().paths();
        if paths.is_empty() {
            return;
        }
        let active = ctx.active_object();
        let unfold = matches!(active, ActiveObject::Path(_)) && self.reveals(active);
        group(form, "Paths", unfold, |form| {
            for (k, path) in paths.iter().enumerate() {
                form.scope(k, |form| {
                    form.leaf(|form| self.path_line(form, ctx, k, path));
                });
            }
        });
    }

    /// What's on path `k`'s row: its eye, and its name, which makes it the
    /// active object (a double-click renames it).
    fn path_line(
        &mut self,
        form: &mut Form,
        ctx: &mut EditorContext<'_>,
        k: usize,
        path: &CameraPath,
    ) {
        let hint = "Show or hide the path in the viewport";
        if eye(form, path.visible, "Visible", hint) {
            let name = if path.visible {
                "Hide Path"
            } else {
                "Show Path"
            };
            Self::change_path(ctx, k, name, |p| p.visible = !p.visible);
        }
        if self.rename_line(form, ctx, Row::Path, k) {
            return;
        }
        let object = ActiveObject::Path(k);
        let active = ctx.active_object() == object;
        let row = form
            .item(&path.name, active)
            .reveal(active && self.reveals(object))
            .icon(icons::PATH)
            .dimmed(!path.visible)
            .hint("Double-click to rename, right-click for more.")
            .menu(|form| self.path_menu(form, ctx, k));
        if row.clicked() {
            ctx.set_active_object(object);
        }
        if row.double_clicked() {
            self.start_rename(ctx.document(), Row::Path, k);
        }
    }

    /// The commands for path `k`: in its row's context menu and in its
    /// header's ⋯.
    fn path_menu(&mut self, form: &mut Form, ctx: &mut EditorContext<'_>, k: usize) {
        if form.button("Rename").clicked() {
            self.start_rename(ctx.document(), Row::Path, k);
        }
        form.separator();
        let delete = form.button("Delete").hint("Delete the path and its keys.");
        if delete.clicked() {
            ctx.edit("Delete Path", Edit::RemovePath { index: k });
        }
    }

    /// The active path's header: its name, its menu, and its keys.
    pub(crate) fn path_header(&mut self, form: &mut Form, ctx: &mut EditorContext<'_>, k: usize) {
        let doc = ctx.document();
        let Some(path) = doc.paths().get(k) else {
            return;
        };
        let name = format!("{}  {}", icons::PATH, path.name);
        let menu = |form: &mut Form| self.path_menu(form, ctx, k);
        if title_line(form, &name, true, "Rename or delete the path.", menu) {
            self.start_rename(doc, Row::Path, k);
        }
        form.reading(summary(path));
    }

    /// Changes path `index` by `change`, as one edit.
    pub(crate) fn change_path(
        ctx: &mut EditorContext<'_>,
        index: usize,
        name: &str,
        change: impl FnOnce(&mut CameraPath),
    ) {
        let Some(mut path) = ctx.document().paths().get(index).cloned() else {
            return;
        };
        change(&mut path);
        ctx.edit(name, Edit::ChangePath { index, path });
    }
}

/// A path in a line: how many keys, and how long it takes.
fn summary(path: &CameraPath) -> String {
    let keys = path.keys.len();
    let s = if keys == 1 { "" } else { "s" };
    format!("{keys} key{s} · {:.1} s", path.duration)
}
