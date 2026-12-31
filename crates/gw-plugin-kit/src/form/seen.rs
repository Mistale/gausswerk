//! What a view's widgets looked like as they were last drawn, kept in egui's
//! memory from one frame to the next.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use gw_plugin_api::egui;

use super::item::{Dragged, takes};
use super::{Event, Fold, Images, Widget, WidgetKind};

/// The most frames an item to be seen is scrolled to: one in a list too short
/// to show it whole never comes into full view.
const MAX_REVEAL_FRAMES: u32 = 30;

/// What a view remembers of its last frame.
#[derive(Clone, Default)]
pub(super) struct Seen {
    /// Whether each branch showed what's under it, by its id.
    pub(super) branches: HashMap<String, bool>,
    /// The branches that asked to unfold.
    pub(super) asked_to_unfold: HashSet<String>,
    /// Those that haven't yet, as they weren't drawn since they asked.
    pub(super) unfold: HashSet<String>,
    /// The widget whose menu was open.
    pub(super) menu: Option<String>,
    /// The widget the pointer was on.
    pub(super) hovered: Option<String>,
    /// How high the footer was.
    pub(super) footer: Option<f32>,
    /// The item that asked to be seen.
    pub(super) asked: Option<String>,
    /// The item being scrolled to, and for how many frames it has been.
    pub(super) reveal: Option<(String, u32)>,
    /// What the user is in the middle of, in a [`Form`](super::Form).
    pub(super) held: Vec<Event>,
}

impl Seen {
    fn key(view: egui::Id) -> egui::Id {
        view.with("seen")
    }

    /// Takes view `view`'s out of egui's memory, to be [kept](Self::keep) again.
    pub(super) fn take(ctx: &egui::Context, view: egui::Id) -> Self {
        let seen = ctx.data_mut(|data| data.remove_temp(Self::key(view)));
        seen.unwrap_or_default()
    }

    pub(super) fn keep(self, ctx: &egui::Context, view: egui::Id) {
        ctx.data_mut(|data| data.insert_temp(Self::key(view), self));
    }

    /// Starts scrolling to the item of `widgets` that asks to be seen, and
    /// unfolding the branches that ask to be, unless they asked in the last frame
    /// too: a sandboxed plugin's view is drawn for as long as nothing changes.
    fn look_for(&mut self, widgets: &[Widget]) {
        let unfolds = |widget: &&Widget| matches!(&widget.kind, WidgetKind::Branch(branch) if branch.fold == Fold::Unfold);
        let ask = widgets.iter().filter(unfolds).map(|w| w.id.clone());
        let ask: HashSet<String> = ask.collect();
        let new = ask.difference(&self.asked_to_unfold).cloned();
        self.unfold.extend(new);
        self.asked_to_unfold = ask;
        if !self.unfold.is_empty() {
            let there: HashSet<&str> = widgets.iter().map(|w| w.id.as_str()).collect();
            self.unfold.retain(|id| there.contains(id.as_str()));
        }
        let asks = |widget: &&Widget| matches!(&widget.kind, WidgetKind::Item(item) if item.reveal);
        let id = widgets.iter().find(asks).map(|widget| widget.id.clone());
        if id.is_some() && id != self.asked {
            self.reveal = id.clone().map(|id| (id, 0));
        }
        self.asked = id;
    }
}

/// A menu that opened in this frame and isn't written yet.
pub(super) struct Opened {
    pub(super) id: String,
    pub(super) response: egui::Response,
    /// Whether a click opens it, not only a right click.
    pub(super) at_click: bool,
}

/// What the widgets of a view share as they're drawn.
pub(super) struct View<'a> {
    pub(super) images: &'a Images,
    /// Names the view: an item is dragged within it.
    pub(super) id: egui::Id,
    /// From its left edge to its right one.
    pub(super) across: egui::Rangef,
    /// The item being dragged, if it's one of this view.
    pub(super) carried: Option<std::sync::Arc<Dragged>>,
    /// The item being scrolled to.
    reveal: Option<String>,
    /// The branches to unfold.
    unfold: HashSet<String>,
    /// What drawing it finds out.
    pub(super) now: RefCell<Now>,
}

/// What drawing a view found out.
#[derive(Default)]
pub(super) struct Now {
    /// The branches drawn, and whether they show what's under them.
    pub(super) branches: Vec<(String, bool)>,
    pub(super) menu: Option<String>,
    /// The widget the pointer is on, the innermost of nested ones.
    pub(super) hovered: Option<String>,
    pub(super) opened: Option<Opened>,
    /// The item being scrolled to is in full view.
    revealed: bool,
}

impl<'a> View<'a> {
    /// The view `id` of `widgets`, about to be drawn in `ui`.
    pub(super) fn new(
        ui: &egui::Ui,
        id: egui::Id,
        images: &'a Images,
        widgets: &[Widget],
        seen: &mut Seen,
    ) -> Self {
        seen.look_for(widgets);
        let carried = egui::DragAndDrop::payload::<Dragged>(ui.ctx());
        Self {
            images,
            id,
            across: ui.max_rect().x_range(),
            carried: carried.filter(|dragged| dragged.view == id),
            reveal: seen.reveal.as_ref().map(|(id, _)| id.clone()),
            unfold: seen.unfold.clone(),
            now: RefCell::default(),
        }
    }

    /// Whether `widgets`, a line or a group, are dimmed so that what the dragged
    /// item can be dropped on stands out: they hold items, and none takes it.
    pub(super) fn dims(&self, widgets: &[Widget]) -> bool {
        let Some(dragged) = &self.carried else {
            return false;
        };
        let mut items = widgets.iter().filter_map(|widget| match &widget.kind {
            WidgetKind::Item(item) => Some(takes(item, &dragged.kind)),
            _ => None,
        });
        items
            .next()
            .is_some_and(|first| !first && !items.any(|takes| takes))
    }

    /// Whether the branch `id` is to unfold now.
    pub(super) fn unfolds(&self, id: &str) -> bool {
        self.unfold.contains(id)
    }

    /// Scrolls to the item `id`, just drawn, if it's to be seen and isn't yet.
    /// One under the pointer is seen, if only in part: it was probably
    /// clicked, and mustn't move away before a second click.
    pub(super) fn show_item(&self, ui: &egui::Ui, id: &str, response: &egui::Response) {
        if self.reveal.as_deref() != Some(id) {
            return;
        }
        if ui.clip_rect().contains_rect(response.rect) || response.contains_pointer() {
            self.now.borrow_mut().revealed = true;
        } else {
            response.scroll_to_me(Some(egui::Align::Center));
        }
    }

    /// Ends the drawing: `seen` is as the view is now.
    pub(super) fn end(self, ctx: &egui::Context, seen: &mut Seen) {
        let now = self.now.into_inner();
        for (id, shows) in now.branches {
            seen.unfold.remove(&id);
            // One that opened gets what's under it in the next frame.
            if seen.branches.insert(id, shows) != Some(shows) {
                ctx.request_repaint();
            }
        }
        seen.menu = now.menu;
        seen.hovered = now.hovered;
        // The lines above it may unfold over a few frames, and the list grows
        // with them.
        if let Some((_, frames)) = &mut seen.reveal {
            *frames += 1;
            if now.revealed || *frames >= MAX_REVEAL_FRAMES {
                seen.reveal = None;
            } else {
                ctx.request_repaint();
            }
        }
    }
}
