//! Panels: pages and sections, where the app shows them, the active object
//! sections adjust, and what they apply to.

use gw_core::Document;

use crate::{
    Answer, BarButton, EditorContext, OverlayContext, RequestId, Role, ToolContext, icons,
};

/// A panel: a page, a section of the active object or the outliner, in the
/// column beside the viewport, or a command, in its panel over the
/// viewport. Which one is its [`PanelAbout::kind`].
pub trait Panel {
    /// What the panel is, for the app to show it: its title, kind, icon and
    /// the rest, read whenever they're shown.
    fn about(&self) -> PanelAbout<'_>;

    /// For a section ([`PanelKind::Section`]): what its row shows besides
    /// its title and [`Self::row_ui`]'s controls. Asked every frame the
    /// section is drawn, so keep it cheap. Nothing by default.
    fn row(&self, _ctx: &EditorContext<'_>) -> SectionRow {
        SectionRow::default()
    }

    /// For a section whose row is [`SectionRow::resettable`]: puts what
    /// it's about back at the defaults [`SectionRow::edited`] compares
    /// with, as one undo step named "Reset" and its title. Called when its
    /// row's dot is clicked, while it's edited and edits can be made.
    fn reset(&mut self, _ctx: &mut EditorContext<'_>) {}

    /// For a section: small controls on its row, at its right end before
    /// the summary, shown whether it's open or not: on/off settings as icon
    /// toggles (`CheckboxLook::Toggle` of `gw_plugin_kit::form`, or
    /// `gw_plugin_kit::widgets::icon_toggle_default`; marked while
    /// one isn't at its default) named by their tooltips, changed without
    /// opening the section. Never a choice between modes, which goes inside
    /// the section, in words. The `ui`
    /// lays out right to left. Nothing by default.
    fn row_ui(&mut self, _ui: &mut egui::Ui, _ctx: &mut EditorContext<'_>) {}

    /// For a command ([`PanelKind::Command`]): its main action
    /// ("Decimate"), drawn as the button beside `Close  Esc`, disabled with
    /// [`CommandAction::why_not`], with [`CommandAction::outcome`] above.
    /// The button or Enter calls [`Self::run_action`]. After a run, while
    /// its result is the last undo step and the same layer is active, a
    /// changed setting ([`Self::save_settings`], or any time for a command
    /// that keeps none) offers Update, which undoes the result and runs
    /// again, unless this, asked again without the result, gives a reason
    /// it can't (`why_not` is ignored before that, as it judges the
    /// document with the result in it). `None` (the default): a live
    /// command, whose result follows its settings (Select by Attributes).
    /// Asked every frame the command is shown.
    fn action(&self, _ctx: &EditorContext<'_>) -> Option<CommandAction> {
        None
    }

    /// Does the command's main action ([`Self::action`]): its button was
    /// clicked, while it could run. Its result should be one undo step (one
    /// edit, or a job making one), which Update can replace.
    fn run_action(&mut self, _ctx: &mut EditorContext<'_>) {}

    /// Where the last [`Self::run_action`] is, for a command that works
    /// its result out elsewhere without a job the app sees (a sandboxed
    /// plugin's call runs on a thread of its own): the app waits for the
    /// result while it's [`RunState::Working`]. Asked every frame from a
    /// run until its result is in the history. [`RunState::Made`] by
    /// default: an edit or a job was asked for in the call.
    fn run_state(&self) -> RunState {
        RunState::Made
    }

    /// For a command that works on the selection (Decimate, Fill Holes): a
    /// button in the selection bar while the selection is one it works on
    /// (splats, say), after the menu items' buttons, which opens it. The
    /// app suggests it there as the next step. `None` (the default): not
    /// in the bar. Asked every frame the bar shows.
    fn selection_bar(&self, _ctx: &EditorContext<'_>) -> Option<BarButton<'_>> {
        None
    }

    /// Draws the panel. Only called while a document is loaded.
    fn ui(&mut self, ui: &mut egui::Ui, ctx: &mut EditorContext<'_>);

    /// The answer to what the panel asked with `id` ([`EditorContext::ask`]),
    /// open or not. It may edit and ask again through `ctx`.
    fn answered(&mut self, _id: RequestId, _answer: Answer, _ctx: &mut EditorContext<'_>) {}

    /// Draws over the viewport, every frame a document is shown, whether
    /// the panel is open or not (e.g. a capture's cameras): check
    /// [`OverlayContext::is_open`] to draw only while it is. Under the tools'
    /// overlays.
    fn viewport_overlay(&mut self, _ctx: &OverlayContext<'_>) {}

    /// For a section: the active object's handles in the viewport, while
    /// the section applies to it ([`Section::applies_to`]):
    /// what's changed by pointing at it, such as a crop volume's faces. Draw
    /// them and move them with the pointer, editing through `ctx`. Called
    /// every frame the object is active, whatever tool is active and
    /// whether the sections show, after the tool, so they're drawn over
    /// what it draws. Return whether the pointer is on a handle or dragging
    /// one: while it is, the tool sees the viewport as not hovered, so a
    /// press there is the handles' alone. `false` (the default): none.
    /// While [`EditorContext::can_edit`] is false (a job runs), draw them
    /// but start no drag and return `false`: their edits would be dropped.
    fn handles(&mut self, _ctx: &mut ToolContext<'_>) -> bool {
        false
    }

    /// Which of the panel's objects of the scene drawn in the viewport
    /// (by [`Self::viewport_overlay`]) is under `pos`, a point in the
    /// viewport: the object, and how far `pos` is from what's drawn of it,
    /// in points (0 on it). The app asks every panel while the pointer is
    /// over the viewport and not on the active object's handles; within
    /// [`PICK_REACH`], the nearest shows a pointing hand, and a click there,
    /// with any tool, makes it the active object rather than going to the
    /// tool (`docs/ux-grammar.md`, "Objects of the scene"). `None` (the
    /// default): nothing under it.
    fn pick(&mut self, _ctx: &OverlayContext<'_>, _pos: egui::Pos2) -> Option<(ActiveObject, f32)> {
        None
    }

    /// For a section with [`Section::bar`]: a bar of controls in the
    /// viewport while its object is active, at the bottom center (where the
    /// selection bar is while there's a selection, which there isn't while
    /// an object is picked), such as a camera path's timeline. Lay it out
    /// on one line, as wide as it needs up to `ui.available_width()`. Not
    /// called while another of the object's sections draws its bar: one
    /// bar at a time, the first section's.
    fn object_bar(&mut self, _ui: &mut egui::Ui, _ctx: &mut EditorContext<'_>) {}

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
}

/// What a section's row shows besides its title ([`Panel::row`]). Build
/// it with `..SectionRow::default()`, so a field added later keeps its
/// default: `SectionRow { edited: true, ..SectionRow::default() }`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SectionRow {
    /// A fact at the right end of the row, a word or a number ("8
    /// cameras", "None"), never a summary of its settings. `None`: no text.
    pub summary: Option<String>,
    /// Whether its settings for what it's about (the active object, the
    /// selection) aren't at their defaults: the app puts a dot on its row,
    /// so a glance finds what was changed.
    pub edited: bool,
    /// Whether [`Panel::reset`] puts it back at its defaults, which makes
    /// the dot a button that does. `false`: the dot only marks it.
    pub resettable: bool,
}

/// What a panel is ([`Panel::about`]): how the app names and shows it,
/// and where. Build it from [`PanelAbout::new`] with `..`, so a field added
/// later keeps its default:
/// `PanelAbout { kind: PanelKind::Command(Role::CleanUp), ..PanelAbout::new("fill", "Fill Holes") }`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PanelAbout<'a> {
    /// What it's known by among its plugin's panels: lowercase letters,
    /// digits, `-` and `_`, as "box-select". With the plugin's id before it
    /// ([`crate::Plugin::id`], "gausswerk.select/box-select") it names the
    /// panel to [`crate::EditorContext::show_panel`] and its saved settings, so it's the same in every version, whatever
    /// [`Self::name`] becomes.
    pub id: &'a str,
    /// Its title.
    pub name: &'a str,
    /// What it is, which says where the app shows it. A page by default.
    pub kind: PanelKind,
    /// Its place among the panels its [`Self::kind`] puts it with, lower
    /// first: its group of sections, its role's commands on the commands
    /// rail, or the pages in the View menu and the command palette. Panels
    /// of the same order go by name. After the panels that give one by
    /// default (`i32::MAX`): the built-in panels number theirs 0, 10, 20…,
    /// so one can go between them.
    pub order: i32,
    /// Shown before its title in the View menu and the command palette,
    /// and as a command's button on the commands rail: one of [`icons`]. A
    /// puzzle piece by default.
    pub icon: &'a str,
    /// What it is for, in a sentence with its full stop: its tooltip on the
    /// commands rail, and its description in the command palette (Ctrl+K).
    /// Empty (the default): none.
    pub description: &'a str,
    /// What it's for and how to get the most out of it, in a few plain
    /// sentences with full stops that stand on their own, for lists of
    /// features and help (`docs/features.md`, for the built-in plugins).
    /// Empty (the default): [`Self::description`] stands in.
    pub help: &'a str,
    /// Other words to find it by in the command palette, such as "reduce"
    /// for Decimate. Its title and description are always searched.
    pub keywords: &'a [&'a str],
}

impl<'a> PanelAbout<'a> {
    /// A page known by `id` and titled `name`, the rest at its defaults.
    pub const fn new(id: &'a str, name: &'a str) -> Self {
        Self {
            id,
            name,
            kind: PanelKind::Page,
            order: i32::MAX,
            icon: icons::PUZZLE_PIECE,
            description: "",
            help: "",
            keywords: &[],
        }
    }
}

/// What a panel is ([`PanelAbout::kind`]), which says where the app shows it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PanelKind {
    /// A page, for what's looked at or changed now and then on its own:
    /// opened from the View menu or the command palette, it takes the
    /// context area until it's closed.
    #[default]
    Page,
    /// A section of the active object, for what belongs to what's being
    /// worked on (a layer, a node, a crop volume, the scene) but not to the
    /// selection, which commands work on and the selection bar shows: rows
    /// that came and went with it would move the others under the pointer.
    /// So it's found in one place, a row among the active
    /// object's sections in the context area that opens it, one at a
    /// time. The row shows its title, a dot while it's [`SectionRow::edited`],
    /// then its [`Panel::row_ui`] and [`SectionRow::summary`], so a closed row
    /// can be read. Where it goes and which objects it's for: the
    /// [`Section`].
    Section(Section),
    /// A command, for an operation that's set up, run and closed
    /// (Decimate): its button on the commands rail, in the [`Role`]'s
    /// group, or the command palette opens it in the command panel at the
    /// viewport's lower left. One is open at a time: opening another
    /// closes it. It stays open after running, to show the job's progress
    /// and the result, and to update it; see [`Panel::action`].
    Command(Role),
    /// The outliner, the tree of the scene's objects at the column's top
    /// (the built-in Layers panel). The first panel that says so is; any
    /// other is a page.
    Outliner,
}

/// A command's main action, which the app draws as a button at the command
/// panel's bottom beside `Close  Esc` ([`Panel::action`],
/// [`crate::Tool::action`]). Made with [`CommandAction::new`], the rest filled
/// in with `..` from it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommandAction {
    /// The button's text: what it does, as a verb ("Decimate"). "Apply"
    /// when empty.
    pub label: String,
    /// What it does, in a sentence or two: the button's tooltip.
    pub hint: String,
    /// Why it can't run now, shown under the disabled button; `None` when
    /// it can.
    pub why_not: Option<String>,
    /// The result line: what running it now would make, in a few words,
    /// shown above the buttons ("80 000 → 40 000 splats"); nothing when
    /// empty. The place for the numbers the settings lead to, rather than a
    /// line in the command's own body.
    pub outcome: String,
}

impl CommandAction {
    /// An action labelled `label` that can run, without a tooltip.
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            ..Self::default()
        }
    }
}

/// Where a command's run is ([`Panel::run_state`], [`crate::Tool::run_state`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum RunState {
    /// What it makes has been asked of the app: an edit, a job, or nothing.
    #[default]
    Made,
    /// It's still being worked out: its button is disabled meanwhile.
    Working,
    /// It failed, changing nothing, for this reason, which its panel shows;
    /// its button then reads Try again.
    Failed(String),
}

/// Which group a section ([`PanelKind::Section`]) is drawn in and which
/// objects it's for; its place in the group is its [`PanelAbout::order`]. Build it from
/// [`Section::new`] or [`Section::default`] with `..`, so a field added
/// later keeps its default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Section {
    /// The group it's drawn in.
    pub group: SectionGroup,
    /// The active objects it's shown for. A section that doesn't apply has
    /// nothing to teach, so it isn't shown (unlike a command, shown
    /// disabled with why).
    pub applies_to: AppliesTo,
    /// Whether it has a bar in the viewport while its object is active
    /// ([`Panel::object_bar`]): `false` by default.
    pub bar: bool,
}

impl Section {
    /// A section in `group`, for every layer.
    pub const fn new(group: SectionGroup) -> Self {
        Self {
            group,
            applies_to: AppliesTo::LAYERS,
            bar: false,
        }
    }
}

impl Default for Section {
    /// An Information section for every layer.
    fn default() -> Self {
        Self::new(SectionGroup::Information)
    }
}

/// The groups of sections, drawn in this order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SectionGroup {
    /// Where it is: Placement.
    Placement,
    /// How it looks: Look, Light.
    Appearance,
    /// What's known about it: Capture, attributes, notes.
    Information,
}

impl SectionGroup {
    /// In the order they're drawn.
    pub const ALL: [SectionGroup; 3] = [Self::Placement, Self::Appearance, Self::Information];
}

/// Which active objects a section applies to ([`Section::applies_to`]):
/// a set of kinds of object, made from its constants joined with `|`
/// (`AppliesTo::LAYERS | AppliesTo::MESH_NODES`, or with
/// [`AppliesTo::union`] in a `const`). The set is private, so a kind of
/// object added later is a constant more, and sets already made stay as
/// they are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct AppliesTo(u32);

impl AppliesTo {
    /// Nothing (the default).
    pub const NONE: Self = Self(0);
    /// Splat layers.
    pub const SPLAT_LAYERS: Self = Self(1);
    /// Mesh layers.
    pub const MESH_LAYERS: Self = Self(1 << 1);
    /// The nodes of a mesh layer ([`ActiveObject::Node`]).
    pub const MESH_NODES: Self = Self(1 << 2);
    /// The scene as a whole ([`ActiveObject::Scene`]).
    pub const SCENE: Self = Self(1 << 3);
    /// A layer's crop volumes ([`ActiveObject::CropVolume`]).
    pub const CROP_VOLUMES: Self = Self(1 << 4);
    /// The kept measurements ([`ActiveObject::Measurement`]).
    pub const MEASUREMENTS: Self = Self(1 << 5);
    /// The saved views ([`ActiveObject::View`]).
    pub const VIEWS: Self = Self(1 << 6);
    /// The camera paths ([`ActiveObject::Path`]).
    pub const PATHS: Self = Self(1 << 7);
    /// Each kind of object, as a set of its own.
    pub const ALL: [Self; 8] = [
        Self::SCENE,
        Self::SPLAT_LAYERS,
        Self::MESH_LAYERS,
        Self::MESH_NODES,
        Self::CROP_VOLUMES,
        Self::MEASUREMENTS,
        Self::VIEWS,
        Self::PATHS,
    ];
    /// Every layer, splats and meshes.
    pub const LAYERS: Self = Self::SPLAT_LAYERS.union(Self::MESH_LAYERS);

    /// What either applies to: `self | other`, for a `const`.
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Whether it applies to everything `other` does.
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// Whether it applies to `object` of `doc`.
    pub fn object(self, object: ActiveObject, doc: &Document) -> bool {
        match object {
            ActiveObject::Scene => self.contains(Self::SCENE),
            ActiveObject::Layer(layer) => doc.layers().get(layer).is_some_and(|l| self.layer(l)),
            ActiveObject::Node { .. } => self.contains(Self::MESH_NODES),
            ActiveObject::CropVolume { .. } => self.contains(Self::CROP_VOLUMES),
            ActiveObject::Measurement(_) => self.contains(Self::MEASUREMENTS),
            ActiveObject::View(_) => self.contains(Self::VIEWS),
            ActiveObject::Path(_) => self.contains(Self::PATHS),
        }
    }

    /// Whether it applies to `layer`.
    pub fn layer(self, layer: &gw_core::Layer) -> bool {
        self.contains(if layer.is_mesh() {
            Self::MESH_LAYERS
        } else {
            Self::SPLAT_LAYERS
        })
    }
}

impl std::ops::BitOr for AppliesTo {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        self.union(other)
    }
}

impl std::ops::BitOrAssign for AppliesTo {
    fn bitor_assign(&mut self, other: Self) {
        *self = self.union(other);
    }
}

/// How near (in points) the pointer picks an object of the scene drawn in
/// the viewport ([`Panel::pick`]).
pub const PICK_REACH: f32 = 6.0;

/// What the sections in the context area adjust, picked in the outliner or
/// by clicking it in the viewport ([`EditorContext::active_object`]). It
/// isn't the selection, which is what's picked inside layers and what
/// commands work on.
///
/// It may gain kinds: a `match` on it needs a `_` arm.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ActiveObject {
    /// The scene as a whole: what applies to every layer.
    Scene,
    /// A layer, which is the document's active layer.
    Layer(usize),
    /// A node of a mesh layer, which is the active layer: indices into the
    /// document's layers and that layer's nodes.
    Node { layer: usize, node: usize },
    /// A volume of a layer's crop, which is the active layer: indices
    /// into the document's layers and that layer's crop volumes.
    CropVolume { layer: usize, volume: usize },
    /// A kept measurement: an index into the document's measurements
    /// ([`gw_core::Snapshot::measurements`]). It belongs to the scene, not
    /// a layer.
    Measurement(usize),
    /// A saved view: an index into the document's views
    /// ([`gw_core::Snapshot::views`]). It belongs to the scene.
    View(usize),
    /// A camera path: an index into the document's paths
    /// ([`gw_core::Snapshot::paths`]). It belongs to the scene.
    Path(usize),
}

impl ActiveObject {
    /// The layer it is or belongs to; `None` for the scene and its
    /// measurements, views and paths.
    pub fn layer(self) -> Option<usize> {
        match self {
            Self::Scene | Self::Measurement(_) | Self::View(_) | Self::Path(_) => None,
            Self::Layer(layer) | Self::Node { layer, .. } | Self::CropVolume { layer, .. } => {
                Some(layer)
            }
        }
    }

    /// What it is in `doc`: a layer, node or crop volume that's gone, or
    /// isn't of the active layer (an undo or another plugin changed it), or
    /// a measurement, view or path that's gone, is the active layer instead.
    pub fn in_document(self, doc: &Document) -> Self {
        let active = doc.active_layer();
        let has_node = |layer: usize, node: usize| {
            doc.layers()
                .get(layer)
                .filter(|l| !l.removed)
                .and_then(|l| l.mesh_scene())
                .is_some_and(|scene| node < scene.nodes.len())
        };
        let has_volume = |layer: usize, volume: usize| {
            doc.layers()
                .get(layer)
                .filter(|l| !l.removed)
                .and_then(|l| l.crop.as_ref())
                .is_some_and(|crop| volume < crop.volumes.len())
        };
        match self {
            Self::Scene => Self::Scene,
            Self::Node { layer, node } if layer == active && has_node(layer, node) => self,
            Self::CropVolume { layer, volume } if layer == active && has_volume(layer, volume) => {
                self
            }
            Self::Measurement(k) if k < doc.measurements().len() => self,
            Self::View(k) if k < doc.views().len() => self,
            Self::Path(k) if k < doc.paths().len() => self,
            Self::Layer(_)
            | Self::Node { .. }
            | Self::CropVolume { .. }
            | Self::Measurement(_)
            | Self::View(_)
            | Self::Path(_) => Self::Layer(active),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::AppliesTo;

    #[test]
    fn applies_to_is_a_set_of_kinds_of_object() {
        let set = AppliesTo::LAYERS | AppliesTo::MESH_NODES;
        assert!(set.contains(AppliesTo::SPLAT_LAYERS));
        assert!(set.contains(AppliesTo::MESH_LAYERS | AppliesTo::MESH_NODES));
        assert!(!set.contains(AppliesTo::SCENE));
        assert_eq!(AppliesTo::default(), AppliesTo::NONE);
        let mut grown = AppliesTo::SCENE;
        grown |= AppliesTo::MEASUREMENTS;
        assert_eq!(grown, AppliesTo::SCENE.union(AppliesTo::MEASUREMENTS));
        assert!(!grown.contains(AppliesTo::CROP_VOLUMES));
    }
}
