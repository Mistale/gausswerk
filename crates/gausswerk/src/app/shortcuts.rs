//! The app's own keyboard shortcuts.

use eframe::egui;

use super::{GausswerkApp, command_panel, menus, rail, tool_keys};
use crate::loader::LoadMode;

pub(super) const OPEN: egui::KeyboardShortcut =
    egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::O);
pub(super) const SAVE_PROJECT: egui::KeyboardShortcut =
    egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::S);
pub(super) const SAVE_PROJECT_AS: egui::KeyboardShortcut = egui::KeyboardShortcut::new(
    egui::Modifiers::COMMAND.plus(egui::Modifiers::SHIFT),
    egui::Key::S,
);
pub(super) const UNDO: egui::KeyboardShortcut =
    egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::Z);
pub(super) const REDO: egui::KeyboardShortcut =
    egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::Y);
/// Redo's other key, which the menu doesn't show.
pub(super) const REDO_TOO: egui::KeyboardShortcut = egui::KeyboardShortcut::new(
    egui::Modifiers::COMMAND.plus(egui::Modifiers::SHIFT),
    egui::Key::Z,
);
/// Opens the controls' help (Help → Controls).
pub(super) const CONTROLS: egui::KeyboardShortcut =
    egui::KeyboardShortcut::new(egui::Modifiers::NONE, egui::Key::F1);
/// Hides the panels, leaving the viewport, or shows them again.
pub(super) const HIDE_PANELS: egui::KeyboardShortcut =
    egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::Space);
/// Opens Preferences (Edit → Preferences).
pub(super) const PREFERENCES: egui::KeyboardShortcut =
    egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::Comma);

/// Closes the scene (File → Close). None on the web: browsers keep Ctrl+W
/// to close the tab, and the page never sees it.
pub(super) fn close_shortcut() -> Option<egui::KeyboardShortcut> {
    #[cfg(target_arch = "wasm32")]
    return None;
    #[cfg(not(target_arch = "wasm32"))]
    Some(egui::KeyboardShortcut::new(
        egui::Modifiers::COMMAND,
        egui::Key::W,
    ))
}

impl GausswerkApp {
    /// The app's own keys that mean something else while flying: S and W move
    /// the camera, Space jumps, and Ctrl slows it down.
    fn keys_flying_takes(&mut self, ctx: &egui::Context) {
        let pressed = |s| ctx.input_mut(|i| i.consume_shortcut(&s));
        // `consume_shortcut` ignores extra Shift: the Shift variant first.
        if pressed(SAVE_PROJECT_AS) {
            self.save_project(ctx, true);
        } else if pressed(SAVE_PROJECT) {
            self.save_project(ctx, false);
        }
        if pressed(HIDE_PANELS) {
            self.toggle_panels(ctx);
        }
        if close_shortcut().is_some_and(pressed) {
            self.close_scene();
        }
    }

    pub(super) fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        use egui::{Key, KeyboardShortcut as S, Modifiers as M};

        // The active tool's own keys first, so the app doesn't act on them
        // too. Not while flying, where the letters move the camera, nor
        // while the axes editor has the tool's place.
        let flying = ctx.input(|i| i.pointer.secondary_down());
        if self.session.document().is_some()
            && !flying
            && !self.axes.editing
            && let Some(tool) = self.active_tool_mut()
        {
            tool_keys::claim(ctx, tool);
        }

        // Copy, paste and the view keys are menu items
        // (the Clipboard and View Menu plugins), run by `menu_shortcuts`.
        // `consume_shortcut` ignores extra Shift, so check the Shift variants first.
        let pressed = |s: S| ctx.input_mut(|i| i.consume_shortcut(&s));
        if pressed(REDO_TOO) || pressed(REDO) {
            self.redo();
        } else if pressed(UNDO) {
            self.undo();
        }
        if !flying {
            self.keys_flying_takes(ctx);
        }
        if pressed(CONTROLS) {
            self.windows.controls ^= true;
        }
        if pressed(PREFERENCES) {
            self.windows.preferences ^= true;
        }
        if pressed(command_panel::REPEAT) {
            self.repeat_command();
        }
        if pressed(OPEN) {
            self.loader.open_dialog(ctx, LoadMode::Open);
        }
        // The folded commands rail's flyout, shown, takes Escape, to close.
        if !rail::flyout_shown(ctx) && pressed(S::new(M::NONE, Key::Escape)) {
            // One layer per press: the drag in progress, then the tool's
            // pending edit (or the axes editor). The tool stays active, as in
            // Blender or Photoshop.
            let has_tool = self.axes.editing || self.tool.active.is_some();
            if self.viewport.press && has_tool {
                // The tool hears of it in `viewport_ui`, which has its context.
                self.viewport.press_cancelled = true;
                // A stroke the tool won't finish would keep the selection busy.
                self.selecting.drop_unfinished();
            } else if self.session.shared.transform_settings.edit_axes {
                self.session.shared.transform_settings.edit_axes = false;
            } else if self.command_panel.tool_command().is_some() {
                // A command with handles: as its Cancel, unless a field
                // being typed in takes it to stop editing.
                if ctx.memory(|m| m.focused().is_none()) {
                    self.escape_command_or_page();
                    ctx.request_repaint();
                }
            } else if !self.active_tool_mut().is_some_and(|tool| tool.cancel())
                // A field being typed in takes it to stop editing.
                && ctx.memory(|m| m.focused().is_none())
                && self.escape_command_or_page()
            {
                // What the command drew over the viewport goes.
                ctx.request_repaint();
            }
        }
        // Enter runs the open command, one with a panel or with handles. The
        // active tool's keys were claimed above: Crop applies with Enter.
        if self.command_panel.has_command() && pressed(S::new(M::NONE, Key::Enter)) {
            self.command_panel.apply_key = true;
        }

        // Letter shortcuts, but not while flying (WASD/QE are movement keys,
        // Shift and Ctrl change speed), nor with no scene, where the rails
        // that would show the tool picked are hidden.
        if flying || self.session.document().is_none() {
            return;
        }
        // Each key with the tools on it, in rail order.
        let tools = self.registry.tools_mut();
        let mut keys: Vec<(egui::Key, Vec<usize>)> = Vec::new();
        for i in rail::tool_order(tools) {
            let Some(key) = tools[i].about().shortcut else {
                continue;
            };
            match keys.iter_mut().find(|(k, _)| *k == key) {
                Some((_, sharing)) => sharing.push(i),
                None => keys.push((key, vec![i])),
            }
        }
        for (key, sharing) in keys {
            let back = if menus::consume_exact(ctx, S::new(M::NONE, key)) {
                false
            } else if sharing.len() > 1 && menus::consume_exact(ctx, S::new(M::SHIFT, key)) {
                true
            } else {
                continue;
            };
            let tool = self.tool_on_key(key, &sharing, back);
            self.set_tool(Some(tool));
        }
    }
}
