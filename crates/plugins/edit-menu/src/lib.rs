//! The Edit menu's selection, deletion, hiding and locking commands, with
//! their shortcuts (as in Blender). Each acts on the selected splats and
//! mesh faces both, as one undo step; those that act on more than the
//! selection, on the active layer's (`Splats::All` and `Unselected` are
//! its).

use gw_core::faces::FaceFlag;
use gw_core::{Edit, Faces, SelectionMode, SplatState, Splats, StateChange};
use gw_plugin_headless::{
    BarButton, Check, Command, CommandAbout, CommandInput, CommandPlace, HeadlessPlugin,
    HeadlessRegistry, Menu, Message, ParamValues, Run, gw_core,
};

/// The Edit Menu plugin.
pub struct EditMenuPlugin;

/// The plugin, as the app and `gwcli` register it: the app's build script
/// calls `plugin()` of each plugin crate whose feature is on.
pub fn plugin() -> impl HeadlessPlugin {
    EditMenuPlugin
}

impl HeadlessPlugin for EditMenuPlugin {
    fn id(&self) -> &str {
        "gausswerk.edit-menu"
    }

    fn name(&self) -> &str {
        "Edit Menu"
    }

    fn register(&self, registry: &mut HeadlessRegistry) {
        let groups = [
            select_commands(),
            delete_commands(),
            hide_commands(),
            lock_commands(),
        ];
        for command in groups.into_iter().flatten() {
            registry.register_command(command);
        }
    }
}

/// A command that makes one edit, without parameters.
struct EditCommand {
    id: &'static str,
    name: &'static str,
    description: &'static str,
    /// Its group in the menu.
    group: &'static str,
    /// Its place in the menu.
    order: i32,
    shortcuts: &'static [&'static str],
    /// Its button in the selection bar, if it has one.
    bar: Option<BarButton<'static>>,
    /// Whether there's anything to act on; `why_not` says what's missing.
    applies: fn(&CommandInput<'_>) -> bool,
    why_not: &'static str,
    /// The edit's name in the history, and the edit.
    edit: fn() -> (&'static str, Edit),
}

impl EditCommand {
    /// A command that always applies, without keys or a button.
    fn new(
        (id, name): (&'static str, &'static str),
        description: &'static str,
        (group, order): (&'static str, i32),
        edit: fn() -> (&'static str, Edit),
    ) -> Self {
        Self {
            id,
            name,
            description,
            group,
            order,
            shortcuts: &[],
            bar: None,
            applies: |_| true,
            why_not: "",
            edit,
        }
    }
}

impl Command for EditCommand {
    fn about(&self) -> CommandAbout<'_> {
        CommandAbout {
            order: self.order,
            shortcuts: self.shortcuts,
            selection_bar: self.bar,
            description: self.description,
            ..CommandAbout::new(
                self.id,
                self.name,
                CommandPlace::Menu(Menu::Edit, self.group),
            )
        }
    }

    fn check(&self, input: &CommandInput<'_>, _values: &ParamValues) -> Check {
        Check::unless((self.applies)(input), self.why_not)
    }

    fn run(&self, _input: &CommandInput<'_>, _values: &ParamValues) -> Result<Run, Message> {
        let (name, edit) = (self.edit)();
        Ok(Run::edit(name, edit))
    }
}

/// What a command for the selection says without one.
const NO_SELECTION: &str = "Select some splats or faces first.";

fn has_selection(input: &CommandInput<'_>) -> bool {
    input.counts().selected > 0 || input.face_counts().selected > 0
}

fn has_hidden(input: &CommandInput<'_>) -> bool {
    let (splats, faces) = (input.counts().hidden, input.face_counts().hidden);
    active_layer_has(
        input,
        splats,
        faces,
        SplatState::is_hidden,
        FaceFlag::Hidden,
    )
}

fn has_locked(input: &CommandInput<'_>) -> bool {
    let (splats, faces) = (input.counts().locked, input.face_counts().locked);
    active_layer_has(
        input,
        splats,
        faces,
        SplatState::is_locked,
        FaceFlag::Locked,
    )
}

/// Whether the active layer has splats (`splat_has`) or faces (`flag`)
/// that are hidden or locked, given how many the whole document has. The
/// document's counts rule most cases out at once, and the look through the
/// splats stops at the first one.
fn active_layer_has(
    input: &CommandInput<'_>,
    splats: usize,
    faces: usize,
    splat_has: fn(SplatState) -> bool,
    flag: FaceFlag,
) -> bool {
    let doc = input.document();
    let active = doc.active_layer();
    let splat = || {
        doc.states()
            .iter()
            .zip(doc.layer_of())
            .any(|(&s, &l)| usize::from(l) == active && splat_has(s) && !s.is_deleted())
    };
    let face = || {
        doc.flagged_faces(flag)
            .iter()
            .any(|(p, bits)| p.key.layer == active && bits.count() > 0)
    };
    (splats > 0 && splat()) || (faces > 0 && face())
}

/// Selects `splats` and `faces`, combined with what's selected by `mode`.
fn select_both(splats: Splats, faces: Faces, mode: SelectionMode) -> Edit {
    Edit::Batch(vec![
        Edit::Select { splats, mode },
        Edit::SelectFaces { faces, mode },
    ])
}

/// Changes the states of `splats` and `faces`.
fn states_of(splats: Splats, faces: Faces, change: StateChange) -> Edit {
    Edit::Batch(vec![
        Edit::SetStates { splats, change },
        Edit::SetFaceStates { faces, change },
    ])
}

/// A selection bar button. They come in this order, before other plugins'
/// (order 0): hide, lock and delete, then as icons alone, which keeps the bar
/// narrow enough for a small window, split off, invert and select none.
fn bar(icon: &'static str, label: &'static str, order: i32) -> Option<BarButton<'static>> {
    Some(BarButton {
        label,
        order,
        ..BarButton::new(icon)
    })
}

fn select_commands() -> Vec<EditCommand> {
    vec![
        EditCommand {
            shortcuts: &["ctrl+a"],
            ..EditCommand::new(
                ("select-all", "Select All"),
                "Selects every splat and face of the active layer.",
                ("select", 100),
                || {
                    (
                        "Select All",
                        select_both(Splats::All, Faces::All, SelectionMode::Set),
                    )
                },
            )
        },
        // Alt+A is Blender's, next to Alt+H and Alt+L. (Ctrl+D, Photoshop's, duplicates.)
        EditCommand {
            shortcuts: &["ctrl+shift+a", "alt+a"],
            bar: bar("x", "", -1),
            ..EditCommand::new(
                ("select-none", "Select None"),
                "Deselects everything.",
                ("select", 110),
                || ("Select None", Edit::deselect_all()),
            )
        },
        EditCommand {
            shortcuts: &["ctrl+i"],
            bar: bar("selection-inverse", "", -2),
            ..EditCommand::new(
                ("invert-selection", "Invert Selection"),
                "Selects what isn't selected in the active layer, in place of what is.",
                ("select", 120),
                || {
                    (
                        "Invert Selection",
                        select_both(Splats::Unselected, Faces::Unselected, SelectionMode::Set),
                    )
                },
            )
        },
    ]
}

fn delete_commands() -> Vec<EditCommand> {
    vec![
        // Backspace is what a Mac's delete key sends.
        EditCommand {
            shortcuts: &["delete", "backspace"],
            bar: bar("trash", "Delete", -4),
            applies: has_selection,
            why_not: NO_SELECTION,
            ..EditCommand::new(
                ("delete-selected", "Delete Selected"),
                "Deletes the selected splats and faces.",
                ("delete", 200),
                || {
                    (
                        "Delete",
                        states_of(Splats::Selected, Faces::Selected, StateChange::Delete),
                    )
                },
            )
        },
        // J as in Photoshop, whose Ctrl+Shift+J cuts the selection to a new layer: browsers
        // keep that one for themselves. The id says faces only, but recipes name it.
        EditCommand {
            shortcuts: &["j"],
            bar: bar("stack-plus", "", -3),
            applies: has_selection,
            why_not: NO_SELECTION,
            ..EditCommand::new(
                ("split-off-selected-faces", "Split Off Selected"),
                "Moves the selected splats and faces to a new layer of their own.",
                ("delete", 210),
                || {
                    (
                        "Split Off",
                        Edit::Batch(vec![
                            Edit::SplitOffSplats {
                                splats: Splats::Selected,
                            },
                            Edit::SplitOffFaces {
                                faces: Faces::Selected,
                            },
                        ]),
                    )
                },
            )
        },
    ]
}

fn hide_commands() -> Vec<EditCommand> {
    vec![
        EditCommand {
            shortcuts: &["h"],
            bar: bar("eye-slash", "Hide", -6),
            applies: has_selection,
            why_not: NO_SELECTION,
            ..EditCommand::new(
                ("hide-selected", "Hide Selected"),
                "Hides the selected splats and faces.",
                ("hide", 300),
                || {
                    (
                        "Hide",
                        states_of(Splats::Selected, Faces::Selected, StateChange::Hide),
                    )
                },
            )
        },
        EditCommand {
            shortcuts: &["shift+h"],
            ..EditCommand::new(
                ("hide-unselected", "Hide Unselected"),
                "Hides the active layer's splats and faces that aren't selected.",
                ("hide", 310),
                || {
                    (
                        "Hide Unselected",
                        states_of(Splats::Unselected, Faces::Unselected, StateChange::Hide),
                    )
                },
            )
        },
        EditCommand {
            shortcuts: &["alt+h"],
            applies: has_hidden,
            why_not: "Nothing in the active layer is hidden.",
            ..EditCommand::new(
                ("unhide-all", "Unhide All"),
                "Shows the active layer's hidden splats and faces again.",
                ("hide", 320),
                || {
                    (
                        "Unhide All",
                        states_of(Splats::All, Faces::All, StateChange::Unhide),
                    )
                },
            )
        },
    ]
}

fn lock_commands() -> Vec<EditCommand> {
    vec![
        EditCommand {
            shortcuts: &["l"],
            bar: bar("lock-simple", "Lock", -5),
            applies: has_selection,
            why_not: NO_SELECTION,
            ..EditCommand::new(
                ("lock-selected", "Lock Selected"),
                "Locks the selected splats and faces, so that they can't be selected or changed.",
                ("lock", 400),
                || {
                    (
                        "Lock",
                        states_of(Splats::Selected, Faces::Selected, StateChange::Lock),
                    )
                },
            )
        },
        EditCommand {
            shortcuts: &["alt+l"],
            applies: has_locked,
            why_not: "Nothing in the active layer is locked.",
            ..EditCommand::new(
                ("unlock-all", "Unlock All"),
                "Unlocks the active layer's locked splats and faces.",
                ("lock", 410),
                || {
                    (
                        "Unlock All",
                        states_of(Splats::All, Faces::All, StateChange::Unlock),
                    )
                },
            )
        },
    ]
}
