//! Selections that follow which splats touch, rather than their colors:
//! Edit → Select Linked, Grow Selection and Shrink Selection, and the
//! Separate tool, which splits an object from what it rests on from strokes
//! on each ([`separate`]). They walk the neighbour graph ([`graph`]),
//! which a background job builds the first time and they share until the
//! splats change.

pub mod graph;
pub mod separate;
mod tool;

use std::sync::Arc;

use gw_plugin_api::egui::{Key, KeyboardShortcut, Modifiers};
use gw_plugin_api::gw_core::bits::bit;
use gw_plugin_api::gw_core::{Edit, SelectionMode, Snapshot, Splats};
use gw_plugin_api::{EditorContext, JobOutput, Menu, MenuAbout, MenuItem, Registry};
use gw_plugin_kit::Slot;
use gw_plugin_kit::widgets::format_count;

use crate::graph::{Graph, Touching};

/// The Linked Selection plugin.
pub struct LinkedPlugin;

/// The plugin, as the app registers it: its build script calls
/// `plugin()` of each plugin crate whose feature is on.
pub fn plugin() -> impl gw_plugin_api::Plugin {
    LinkedPlugin
}

impl gw_plugin_api::Plugin for LinkedPlugin {
    fn id(&self) -> &str {
        "gausswerk.linked"
    }

    fn name(&self) -> &str {
        "Linked Selection"
    }

    fn register(&self, registry: &mut Registry) {
        // The last graph built, shared by the commands.
        let graph = Slot::default();
        for walk in [Walk::Linked, Walk::Grow, Walk::Shrink] {
            registry.register_menu_item(WalkCommand {
                walk,
                graph: graph.clone(),
            });
        }
        registry.register_tool(tool::SeparateTool::new(graph));
    }
}

/// How a command changes the selection along the graph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Walk {
    /// Adds every splat linked to a selected one, however far.
    Linked,
    /// Adds the splats touching a selected one.
    Grow,
    /// Deselects the selected splats touching an unselected one. A
    /// selection of whole islands has none: splats have no surface
    /// boundary to shrink from, as a mesh's open edges are.
    Shrink,
}

impl Walk {
    /// Its menu item's id.
    fn id(self) -> &'static str {
        match self {
            Self::Linked => "select-linked",
            Self::Grow => "grow-selection",
            Self::Shrink => "shrink-selection",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Linked => "Select Linked",
            Self::Grow => "Grow Selection",
            Self::Shrink => "Shrink Selection",
        }
    }

    /// The splats to add or take away, a bit each, which it is, and what
    /// to say about it; or what to say if there are none.
    fn change(self, doc: &Snapshot, graph: &Graph) -> Result<Change, String> {
        let selected = doc.selected_indices();
        let mut marked = Marked::new(doc.len());
        let mode = match self {
            Self::Linked => {
                let reached = graph.linked(selected.iter().copied());
                (0..doc.len())
                    .filter(|&i| bit(&reached, i) && doc.is_selectable(i) && !doc.is_selected(i))
                    .for_each(|i| marked.mark(i));
                SelectionMode::Add
            }
            Self::Grow => {
                for &i in &selected {
                    for &j in graph.neighbours(i as usize) {
                        let j = j as usize;
                        if doc.is_selectable(j) && !doc.is_selected(j) {
                            marked.mark(j);
                        }
                    }
                }
                SelectionMode::Add
            }
            Self::Shrink => {
                for &i in &selected {
                    let at_edge = graph
                        .neighbours(i as usize)
                        .iter()
                        .any(|&j| !doc.is_selected(j as usize));
                    if at_edge {
                        marked.mark(i as usize);
                    }
                }
                SelectionMode::Subtract
            }
        };
        let count = format_count(marked.count);
        let message = match (self, marked.count) {
            (Self::Linked, 0) => return Err("No more splats are linked to the selection.".into()),
            (Self::Grow, 0) => return Err("No unselected splats touch the selection.".into()),
            (Self::Shrink, 0) => return Err("No selected splats touch unselected ones.".into()),
            (Self::Linked, _) => format!("Added {count} linked splats."),
            (Self::Grow, _) => format!("Added {count} splats."),
            (Self::Shrink, _) => format!("Deselected {count} splats."),
        };
        Ok(Change {
            words: marked.words,
            mode,
            message,
        })
    }
}

/// What a command changes.
struct Change {
    /// The splats, a bit each (bit `i % 32` of word `i / 32`).
    words: Vec<u32>,
    mode: SelectionMode,
    message: String,
}

/// Splats marked, as a bitset, and how many.
struct Marked {
    words: Vec<u32>,
    count: usize,
}

impl Marked {
    fn new(len: usize) -> Self {
        Self {
            words: vec![0; len.div_ceil(32)],
            count: 0,
        }
    }

    fn mark(&mut self, i: usize) {
        let (word, mask) = (&mut self.words[i / 32], 1 << (i % 32));
        if *word & mask == 0 {
            *word |= mask;
            self.count += 1;
        }
    }
}

/// Grow's other keys, for layouts where + is Shift with =: = alone (as
/// browsers take Ctrl with = for Ctrl with +), and + typed with Shift, which
/// the menus' exact match of modifiers doesn't take for + alone.
const GROW_KEYS: [KeyboardShortcut; 2] = [
    KeyboardShortcut::new(Modifiers::NONE, Key::Equals),
    KeyboardShortcut::new(Modifiers::SHIFT, Key::Plus),
];

/// One of the commands.
struct WalkCommand {
    walk: Walk,
    graph: Slot<Arc<Graph>>,
}

impl MenuItem for WalkCommand {
    fn about(&self) -> MenuAbout<'_> {
        MenuAbout {
            // With Select All, None and Invert.
            group: "select",
            // Linked is Blender's. Grow and Shrink are + and - without Ctrl:
            // Ctrl with them zooms the interface, and in the web app the
            // browser's page, which the page can't stop (eframe doesn't keep the
            // browser from its own action for those keys).
            shortcut: Some(match self.walk {
                Walk::Linked => KeyboardShortcut::new(Modifiers::COMMAND, Key::L),
                Walk::Grow => KeyboardShortcut::new(Modifiers::NONE, Key::Plus),
                Walk::Shrink => KeyboardShortcut::new(Modifiers::NONE, Key::Minus),
            }),
            alt_shortcuts: match self.walk {
                Walk::Grow => &GROW_KEYS,
                Walk::Linked | Walk::Shrink => &[],
            },
            description: match self.walk {
                Walk::Linked => {
                    "Adds every splat linked to the selection through splats that touch."
                }
                Walk::Grow => "Adds the splats touching the selection.",
                Walk::Shrink => "Deselects the selected splats that touch unselected ones.",
            },
            help: match self.walk {
                Walk::Linked => {
                    "Adds every splat that touches the selection, directly or through others. \
                     Select a floater to get its whole island, or select the scene and invert \
                     to get every floater apart from it."
                }
                Walk::Grow | Walk::Shrink => "",
            },
            keywords: match self.walk {
                Walk::Linked => &["connected", "island", "floaters", "flood"],
                Walk::Grow => &["more", "expand", "dilate"],
                Walk::Shrink => &["less", "contract", "erode"],
            },
            why_disabled: "Select some splats first.",
            order: match self.walk {
                Walk::Linked => 130,
                Walk::Grow => 140,
                Walk::Shrink => 150,
            },
            ..MenuAbout::new(self.walk.id(), self.walk.name(), Menu::Edit)
        }
    }

    fn enabled(&self, ctx: &EditorContext<'_>) -> bool {
        ctx.can_edit() && ctx.counts().selected > 0
    }

    fn run(&mut self, ctx: &mut EditorContext<'_>) {
        let walk = self.walk;
        let doc = ctx.document().snapshot();
        let cached = self.graph.with(|g| g.cloned());
        let slot = self.graph.clone();
        // The handle isn't kept: the app shows the job's progress, and its
        // message when it ends.
        let _ = ctx.run_job(walk.name(), move |progress| {
            let graph = Graph::for_doc(&doc, Touching::default(), cached, progress.span(0.0, 0.9))?;
            let output = match walk.change(&doc, &graph) {
                Ok(Change {
                    words,
                    mode,
                    message,
                }) => {
                    let splats = Splats::mask_within(words, doc.len());
                    JobOutput {
                        message,
                        ..JobOutput::edit(walk.name(), Edit::Select { splats, mode })
                    }
                }
                Err(message) => JobOutput {
                    message,
                    ..JobOutput::default()
                },
            };
            Ok(output.hand_back(move || slot.put(graph)))
        });
    }
}

#[cfg(test)]
mod tests {
    use gw_plugin_api::Progress;
    use gw_plugin_api::glam::Vec3;
    use gw_plugin_api::gw_core::{Document, SplatState};

    use super::*;
    use crate::graph::tests::{cloud, row};

    /// What `walk` changes in a row of five splats each touching the
    /// next, with `selected` selected.
    fn change(walk: Walk, selected: &[u32]) -> Result<(Vec<usize>, SelectionMode), String> {
        let mut doc = Document::new(cloud(&row(Vec3::ZERO, 5)), "t");
        doc.set_flags(selected, SplatState::SELECTED, true);
        let progress = Progress::default();
        let graph = Graph::for_doc(&doc, Touching::default(), None, progress.span(0.0, 1.0))
            .expect("not cancelled");
        let change = walk.change(&doc, &graph)?;
        let marked = (0..5).filter(|&i| bit(&change.words, i)).collect();
        Ok((marked, change.mode))
    }

    #[test]
    fn grow_adds_the_touching_splats() {
        assert_eq!(
            change(Walk::Grow, &[2]),
            Ok((vec![1, 3], SelectionMode::Add))
        );
    }

    #[test]
    fn linked_adds_everything_reached() {
        assert_eq!(
            change(Walk::Linked, &[0]),
            Ok((vec![1, 2, 3, 4], SelectionMode::Add))
        );
    }

    #[test]
    fn shrink_deselects_the_edge() {
        let edge = change(Walk::Shrink, &[0, 1, 2]);
        assert_eq!(edge, Ok((vec![2], SelectionMode::Subtract)));
    }

    #[test]
    fn nothing_to_change_is_said() {
        let all = [0, 1, 2, 3, 4];
        assert!(change(Walk::Linked, &all).is_err());
        assert!(change(Walk::Grow, &all).is_err());
        assert!(change(Walk::Shrink, &all).is_err());
    }
}
