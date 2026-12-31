//! Tools: the interactive viewport tools plugins add, the options and keys
//! they show, and the roles tools and commands are grouped by.

use gw_core::faces::FaceHits;
use gw_core::paint::{BlendCells, StampCells};
use gw_core::{Document, Named};

use crate::{
    Answer, CommandAction, EditorContext, OverlayContext, RequestId, Role, RunState, ToolContext,
    icons,
};

/// An interactive viewport tool, such as box selection or the move gizmo.
///
/// While a tool is active it owns the left mouse button in the viewport; the
/// camera stays on the other buttons (right = fly, middle = orbit, pan and
/// zoom, Alt + left = as middle), which the tool must leave alone: start
/// nothing on an Alt + left press or click (the kit's pickers and gizmo do so).
pub trait Tool {
    /// What the tool is, for the app to show it: its name, icon, role,
    /// key and the rest, read whenever they're shown.
    fn about(&self) -> ToolAbout<'_>;

    /// How to use the tool with the mouse, shown in the instructions at the
    /// viewport's lower right while it is active, under its name and
    /// followed by its [`Tool::keys`]: leave the keys out here. Its parts
    /// are joined by ` · `. Write each `gesture: what it does`, the
    /// gesture short and first ("Drag: select in a box", "Ctrl+click: pick
    /// up the color"), for a row of its own; a part without a `: ` is a
    /// line about the tool's state, under its name ("Now mark its
    /// surroundings"), for while it has one.
    fn instructions(&self) -> Option<String> {
        None
    }

    /// The keys the tool reads while it's active, each with what it does,
    /// for the instructions (after [`Tool::instructions`]), the rail's tooltip
    /// and the Controls window. List the app's keys that do something of
    /// the tool's too, such as Escape for [`Tool::cancel`] and Ctrl+Z for
    /// [`Tool::undo`]. Called every frame, so the list can follow the
    /// tool's state (a mode with keys of its own).
    ///
    /// A key [`Tool::claim_keys`] takes must be in the list, marked
    /// [`ToolKey::claimed`], whenever it's taken: the app gives the key
    /// events it takes that aren't back to its own shortcuts (and logs a
    /// warning). Keys read in [`Tool::update`] aren't checked; list them all
    /// the same.
    fn keys(&self) -> Vec<ToolKey> {
        Vec::new()
    }

    /// What the GPU read back of a stroke this tool made with
    /// [`crate::StrokeUse::Tool`] (see [`StrokeResult`] for when each kind
    /// comes), with the document the stroke was made on. Returns the edit to
    /// make, made against `doc` ([`Named::new`]), for
    /// [`StrokeResult::Hits`] alone: the app drops what the others return.
    fn receive(&mut self, _result: StrokeResult<'_>, _doc: &Document) -> Option<Named> {
        None
    }

    /// Whether it's still working on the hits of its last stroke, which it got
    /// in [`Self::receive`] ([`StrokeResult::Hits`]). The app shows the
    /// stroke's preview until it isn't, so that what comes of the hits (an
    /// edit, a mark) takes the preview's place with no frame between. Asked
    /// every frame after a stroke. `false` by default, for a tool that's done
    /// with them when `receive` returns.
    fn works_on_hits(&self) -> bool {
        false
    }

    /// The answer to what the tool asked with `id` ([`EditorContext::ask`]),
    /// while it's still the active tool (one that comes after is dropped).
    /// It may edit and ask again through `ctx`.
    fn answered(&mut self, _id: RequestId, _answer: Answer, _ctx: &mut EditorContext<'_>) {}

    /// Tool-specific options, shown in the options bar at the viewport's top
    /// left while the tool is active and a document is loaded. Write them with
    /// `gw_plugin_kit::form::show`, as a panel's. `ui` lays them out in a row,
    /// so keep them compact (toggles, `number_within` rather than sliders) and
    /// put rarely changed ones in the form's `more_options`. A button there can edit
    /// through `ctx`, as a panel's can; the edit is made at the end of the
    /// frame. A tool with an [`Self::action`] draws them in its command
    /// panel instead, top to bottom, and its main action isn't among them.
    fn options_ui(&mut self, _ui: &mut egui::Ui, _ctx: &mut EditorContext<'_>) {}

    /// The tool's main action ("Align", "Level"), which makes it a command
    /// with handles: picked, it opens the command panel at the viewport's
    /// lower left, as a command panel's does ([`crate::Panel::action`]),
    /// with its name, its [`Self::options_ui`], and at the bottom
    /// `Cancel  Esc` and this button with `Enter`, disabled with
    /// [`CommandAction::why_not`] under it, [`CommandAction::outcome`]
    /// above. The pointer works on its handles in the viewport. The button
    /// or Enter calls [`Self::run_action`]; Cancel or Escape calls
    /// [`Self::cancel`]; either way the tool used before comes back. Leaving
    /// it any other way keeps the work ([`Self::take_pending`],
    /// [`Self::deactivate`]). So list neither Enter nor Escape in
    /// [`Self::keys`]: they're on the buttons. `None` (the default): an
    /// ordinary tool. Asked every frame it's active.
    fn action(&self, _ctx: &EditorContext<'_>) -> Option<CommandAction> {
        None
    }

    /// Does the tool's main action ([`Self::action`]): its button was
    /// clicked, or Enter pressed, while it could run. Its edit should be one
    /// undo step. The tool is left once it's made ([`Self::run_state`]):
    /// right after, for most.
    fn run_action(&mut self, _ctx: &mut EditorContext<'_>) {}

    /// Where the last [`Self::run_action`] is, for a tool that works it out
    /// elsewhere (as a sandboxed plugin does), or that can fail. The tool
    /// stays active, its button disabled, while it's
    /// [`RunState::Working`], and stays, its panel showing why, once it's
    /// [`RunState::Failed`].
    fn run_state(&self) -> RunState {
        RunState::Made
    }

    /// Settings to keep between sessions, if any, encoded as the plugin
    /// likes (JSON with the re-exported [`serde_json`] is easiest). The app
    /// saves them when it quits and hands them back to
    /// [`Self::load_settings`] on the next start.
    fn save_settings(&self) -> Option<String> {
        None
    }

    /// Settings saved by [`Self::save_settings`] in an earlier session.
    /// They may be from an older version: ignore what doesn't parse.
    fn load_settings(&mut self, _saved: &str) {}

    /// Called every frame while the tool is active and a document is
    /// loaded, before the app's own shortcuts run, unless a widget has the
    /// keyboard or the camera is flying: the tool can take key presses out
    /// of `ctx`'s input (`ctx.input_mut(|i| i.consume_key(..))`) that it
    /// handles itself, so the app doesn't act on them too, and keep them
    /// for [`Tool::update`]. Most tools read keys in `update` instead, after
    /// the app has taken its own (Delete, Escape, the shortcuts); this is
    /// for one whose keys must win over the app's. Only the keys
    /// [`Tool::keys`] lists as claimed can be taken.
    fn claim_keys(&mut self, _ctx: &egui::Context) {}

    /// Called every frame while the tool is active and a document is loaded.
    fn update(&mut self, ctx: &mut ToolContext<'_>);

    /// Draws over the viewport every frame a document is shown while the
    /// tool is *not* active (e.g. points it placed earlier); while active it
    /// draws in [`Tool::update`]. Over the panels' overlays.
    fn viewport_overlay(&mut self, _ctx: &OverlayContext<'_>) {}

    /// Called when another tool is chosen; drop any half-finished interaction.
    fn deactivate(&mut self) {}

    /// Called before [`Tool::deactivate`]: a pending edit to apply rather than
    /// lose, such as a lattice that was bent but not applied yet, made
    /// against `doc` ([`Named::new`]).
    fn take_pending(&mut self, _doc: &Document) -> Option<Named> {
        None
    }

    /// Escape was pressed while no drag was in progress: drop the pending
    /// edit, if any, and return `true` if there was one. The tool stays
    /// active either way (only picking another tool leaves it), unless it's
    /// a command with handles ([`Self::action`]), which Escape (or its
    /// Cancel) leaves after this.
    fn cancel(&mut self) -> bool {
        false
    }

    /// Escape was pressed while the left button was held down in the
    /// viewport: drop the drag in progress (a box, a stroke, a gizmo drag)
    /// and put back what it changed, but stay active. From then until the
    /// frame the button goes up, the app calls this instead of
    /// [`Tool::update`], so the rest of the press (and its release, which
    /// would be a click) never reaches the tool. Called every frame, so it
    /// must not mind being called again; a tool that previews or draws
    /// something (a bent lattice) keeps doing so here, without reading the
    /// pointer. By default [`Tool::deactivate`], which draws nothing.
    fn cancel_drag(&mut self, _ctx: &mut ToolContext<'_>) {
        self.deactivate();
    }

    /// Undo was asked for. A tool with a pending edit of several steps can
    /// undo its last step and return `true`; otherwise the app undoes the
    /// last document edit.
    fn undo(&mut self) -> bool {
        false
    }

    /// Like [`Tool::undo`], for redo.
    fn redo(&mut self) -> bool {
        false
    }
}

/// What the GPU reads back of a stroke a tool made with
/// [`crate::StrokeUse::Tool`], handed to [`Tool::receive`]. When a stroke
/// ends, its tool gets the cells its preview used, if any, then its hits.
#[non_exhaustive]
pub enum StrokeResult<'a> {
    /// The hits of the finished stroke: bit `i % 32` of word `i / 32` is
    /// set if splat `i` was hit; `faces`: the mesh faces it touched, if
    /// the stroke asked for them. The one kind whose edit the app makes.
    Hits {
        hits: &'a [u32],
        faces: &'a FaceHits,
    },
    /// The hits so far of a live stroke ([`crate::SelectionStep::live`]),
    /// as [`Self::Hits`] has them: every few frames while it lasts, each
    /// read back a frame or two behind the pointer, each holding all of the
    /// stroke's hits up to then. It can't edit then: what it shows
    /// meanwhile goes in its preview, and its edit comes with
    /// [`Self::Hits`], which has the last hits once the stroke has
    /// finished (this doesn't come then).
    LiveHits {
        hits: &'a [u32],
        faces: &'a FaceHits,
    },
    /// The cells the averages of a finished stroke's Blend preview
    /// ([`gw_core::paint::PaintPreview::blend`]) came from, just before
    /// its [`Self::Hits`]: its edit can take the averages from them rather
    /// than work them out again. Doesn't come if the renderer's table had
    /// no room for all of them.
    BlendCells(BlendCells),
    /// The cells a finished stroke's Stamp preview
    /// ([`gw_core::paint::PaintPreview::stamp`]) copied from, just before
    /// its [`Self::Hits`]: its edit takes each splat's source from them
    /// ([`StampCells::source_at`]), as the preview did. Doesn't come if the
    /// renderer had no room for a cell per pixel of the view, which leaves
    /// the stroke without a preview too.
    StampCells(StampCells),
}

/// What a tool is ([`Tool::about`]): how the app names and shows it.
/// Build it from [`ToolAbout::new`] with `..`, so a field added later
/// keeps its default:
/// `ToolAbout { icon: icons::LASSO, role: Role::Select, ..ToolAbout::new("lasso-select", "Lasso Select") }`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ToolAbout<'a> {
    /// What it's known by among its plugin's tools: lowercase letters,
    /// digits, `-` and `_`, as "box-select". With the plugin's id before it
    /// ([`crate::Plugin::id`], "gausswerk.select/box-select") it names the
    /// tool to [`crate::EditorContext::set_tool`] and its saved settings, so it's the same in every version, whatever
    /// [`Self::name`] becomes.
    pub id: &'a str,
    /// Its name, shown in the UI and used as the undo label of its edits.
    pub name: &'a str,
    /// Its button's icon on the rail: one of [`icons`]. A wrench by
    /// default.
    pub icon: &'a str,
    /// What it does, in one sentence with its full stop, for its tooltip on
    /// the tools rail (under its name) and the command palette. Empty (the
    /// default): none.
    pub description: &'a str,
    /// What it's for and how to get the most out of it, in a few plain
    /// sentences with full stops that stand on their own, for lists of
    /// features and help (`docs/features.md`, for the built-in plugins).
    /// Empty (the default): [`Self::description`] stands in.
    pub help: &'a str,
    /// Other words to find it by in the command palette (Ctrl+K), such as
    /// "trim" for Crop. Its name is always searched.
    pub keywords: &'a [&'a str],
    /// Key that activates it. Tools may share one (Box, Brush and Lasso
    /// Select share Q): it first brings back the one of them used last,
    /// then each press moves on to the next in the strip, Shift + the key
    /// back to the previous one. None by default.
    pub shortcut: Option<egui::Key>,
    /// Its role: the group its button is in on the tools rail (the commands
    /// rail for a command with handles, [`Tool::action`]). More by default.
    pub role: Role,
    /// Its place among its role's tools on the rail, lower first, and so
    /// among the tools sharing its [`Self::shortcut`]; tools of the same
    /// order go by name. After the tools that give one by default
    /// (`i32::MAX`): the built-in tools number theirs 0, 10, 20… in each
    /// role, so one can go between them.
    pub order: i32,
    /// Which of the options all tools share the app shows in the options
    /// bar while it's active (before its own [`Tool::options_ui`]). None by
    /// default; [`SharedOptions::SELECTION`] for a tool that selects with
    /// screen shapes, [`SharedOptions::TRANSFORM`] for one that moves
    /// splats.
    pub shared_options: SharedOptions,
    /// Whether selected splats are drawn highlighted while it's active.
    /// `true` by default; a tool that shows colors (like painting) can turn
    /// that off.
    pub shows_selection: bool,
}

impl<'a> ToolAbout<'a> {
    /// A tool known by `id` and named `name`, the rest at its defaults.
    pub const fn new(id: &'a str, name: &'a str) -> Self {
        Self {
            id,
            name,
            icon: icons::WRENCH,
            description: "",
            help: "",
            keywords: &[],
            shortcut: None,
            role: Role::More,
            order: i32::MAX,
            shared_options: SharedOptions::NONE,
            shows_selection: true,
        }
    }
}

/// The options shared by all tools that [`ToolAbout::shared_options`] can show,
/// one `bool` each. Start from a preset and change what differs:
/// `SharedOptions { whole_gaussian: false, ..SharedOptions::SELECTION }`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SharedOptions {
    /// The selection mode: Set, Add, Subtract, Intersect
    /// ([`crate::SelectionSettings::mode`]).
    pub selection_mode: bool,
    /// "Whole Gaussian": select every splat a shape touches, not only those
    /// whose center is inside ([`crate::SelectionSettings::whole_gaussian`]).
    pub whole_gaussian: bool,
    /// The depth limit ([`crate::SelectionSettings::depth`]). Tools that show
    /// the selection mode too share one, off at first; the others, which
    /// change what they touch, share another, at the surface at first.
    pub depth_limit: bool,
    /// Global / Local orientation ([`crate::TransformSettings::orientation`]).
    pub orientation: bool,
    /// Soft selection ([`crate::TransformSettings::soft`]): while the tool is
    /// active, the transforms it (or a panel) commits move what's near the
    /// selection too.
    pub soft_selection: bool,
}

impl SharedOptions {
    /// None of them.
    pub const NONE: Self = Self {
        selection_mode: false,
        whole_gaussian: false,
        depth_limit: false,
        orientation: false,
        soft_selection: false,
    };
    /// Those of a tool selecting with screen shapes: mode, whole Gaussian
    /// and depth limit.
    pub const SELECTION: Self = Self {
        selection_mode: true,
        whole_gaussian: true,
        depth_limit: true,
        ..Self::NONE
    };
    /// Those of a tool moving splats: orientation and soft selection.
    pub const TRANSFORM: Self = Self {
        orientation: true,
        soft_selection: true,
        ..Self::NONE
    };
}

/// A key a tool reads while it's active ([`Tool::keys`]), shown as
/// `Enter  apply` in the instructions. Start from [`ToolKey::new`] or
/// [`ToolKey::shortcut`]:
/// `ToolKey::new(Key::OpenBracket, "radius").or(Key::CloseBracket)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolKey {
    /// The keys, with the modifiers they're read with, matched as egui's
    /// `consume_key` matches them: extra Shift and Alt are ignored, a
    /// missing Ctrl (Cmd on a Mac) isn't. More than one for keys that go
    /// together, shown as `[ / ]`.
    pub shortcuts: Vec<egui::KeyboardShortcut>,
    /// What it does, short and lower case but for names: "apply",
    /// "radius", "Align". Empty if the tool doesn't say (a sandboxed
    /// plugin's keys): then the key is in the Controls window only.
    pub action: String,
    /// Taken in [`Tool::claim_keys`], ahead of the app's shortcuts. The
    /// Controls window says which of the app's commands it stands in for.
    pub claimed: bool,
}

impl ToolKey {
    /// `key` without modifiers, read in [`Tool::update`].
    pub fn new(key: egui::Key, action: impl Into<String>) -> Self {
        Self::shortcut(
            egui::KeyboardShortcut::new(egui::Modifiers::NONE, key),
            action,
        )
    }

    /// A key with modifiers, such as Ctrl+Z.
    pub fn shortcut(shortcut: egui::KeyboardShortcut, action: impl Into<String>) -> Self {
        Self {
            shortcuts: vec![shortcut],
            action: action.into(),
            claimed: false,
        }
    }

    /// Ctrl+Z (Cmd+Z on a Mac), the app's undo, for what the tool's
    /// [`Tool::undo`] does ("last point").
    pub fn undo(action: impl Into<String>) -> Self {
        Self::shortcut(
            egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::Z),
            action,
        )
    }

    /// Another key, without modifiers, for the same action.
    #[must_use]
    pub fn or(mut self, key: egui::Key) -> Self {
        self.shortcuts
            .push(egui::KeyboardShortcut::new(egui::Modifiers::NONE, key));
        self
    }

    /// Taken in [`Tool::claim_keys`] ([`Self::claimed`]).
    #[must_use]
    pub fn claimed(mut self) -> Self {
        self.claimed = true;
        self
    }

    /// Whether a key pressed with `modifiers` is this one, as
    /// [`Self::shortcuts`] says they match.
    pub fn matches(&self, key: egui::Key, modifiers: egui::Modifiers) -> bool {
        self.shortcuts
            .iter()
            .any(|s| s.logical_key == key && modifiers.matches_logically(s.modifiers))
    }
}
