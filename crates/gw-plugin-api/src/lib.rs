//! The extension surface of Gausswerk. Every feature, built-in or third-party,
//! registers itself here instead of being wired into the app directly.
//!
//! A plugin is a crate that depends on this one only: [`gw_core`] (the
//! document, commands and undo), [`glam`], [`egui`] and the gizmo crate are
//! re-exported, so it builds against the same versions as the app. It
//! implements [`Plugin`] and registers its tools and panels in
//! [`Plugin::register`]. `crates/gw-plugin-example` is a small one to start
//! from; see `docs/plugins.md`.
//!
//! This crate is the contract: only what a plugin can't do without the app.
//! Helpers written on top of it (widgets, surface pickers, gizmo and overlay
//! helpers) are in `gw-plugin-kit`, and new shared code goes there too.
//!
//! GPU work goes through requests, not the device: a plugin says what it
//! wants (WGSL against the renderer's helpers, a request of plain data),
//! and the renderer runs it, checks it and hands back plain data. A
//! callback with wgpu's device and the splat buffers wouldn't move
//! features out of the renderer (they need its passes: the sort and
//! projection, the scene's lights and shadow maps), would tie every plugin
//! to wgpu's version, whose API breaks often, and couldn't be offered to
//! sandboxed plugins; a plugin's mistake there (a shader not checked, a
//! buffer too big) would lose the device for the whole app.

use gw_core::Document;

mod bake;
mod context;
mod file;
mod job;
mod menu;
pub mod names;
pub mod overlay;
mod panel;
mod picked;
mod registry;
mod request;
mod settings;
mod tool;
mod view;
/// Re-exported, as are `glam`, `gw_core`, `serde`, `serde_json` and
/// `transform_gizmo_egui`, so plugins build against exactly the versions
/// the app uses.
pub use egui;
/// The Phosphor icon font's glyphs (<https://phosphoricons.com>), for tool
/// icons and compact buttons. The app installs the font ([`add_icons`]),
/// so these work in any text.
pub use egui_phosphor::regular as icons;
pub use glam;
pub use gw_core;
pub use gw_core::lighting::LightingSettings;
pub use gw_core::progress::{Cancelled, Progress, Span};
pub use gw_core::views::{ColorView, ShownView, ViewCamera, ViewImage, ViewOutput};
/// The part of the contract that needs no window.
pub use gw_plugin_headless::{
    BarButton, Check, Command, CommandAbout, CommandInput, CommandPlace, Commands, FileFormat,
    FileFormats, HandBack, HeadlessPlugin, HeadlessRegistry, JobError, JobOutput, JobWork, Menu,
    MeshFormat, Message, Param, ParamChoice, ParamKind, ParamRange, ParamValues, ProjectFormat,
    ReadSeek, ReadyStep, Recipe, RecipeStep, RefinePart, RefineRequest, RefineThen, Refined,
    Resolver, Role, Run, Scene, SceneCamera, SourceFile, SourceReader, SplatFile, SplatFormat,
    SplatRefine, StepDone, ViewSettings, When, WriteSeek, command_problems, command_values,
    format_for, from_values, has_effect, mesh_file_document, mesh_file_edit, mesh_layer,
    saved_values, splats_to_write, to_values, values_from_text, views,
};
pub use serde;
pub use serde_json;
pub use transform_gizmo_egui;

pub use self::bake::{BakeFinish, BakeLightRequest, BakeRequest, BakeThen};
pub use self::context::{
    Busy, EditorContext, FaceTint, Notice, OpenMode, OverlayContext, SplatTint, ToolAction,
    ToolContext, ViewInfo,
};
pub use self::file::{FileSink, FileTarget};
pub use self::job::{
    FolderJob, FolderWork, Job, JobHandle, JobOutcome, ViewJob, ViewRequest, ViewSink, ViewStream,
    ViewWork, ViewsOnUi,
};
pub use self::menu::{ClipboardCommand, MenuAbout, MenuItem};
pub use self::overlay::ScenePainter;
pub use self::panel::{
    ActiveObject, AppliesTo, CommandAction, PICK_REACH, Panel, PanelAbout, PanelKind, RunState,
    Section, SectionGroup, SectionRow,
};
pub use self::picked::{FileSource, PickedFile, PickedFiles};
pub use self::registry::{PluginInfo, PluginKey, Registry, Unregistered};
pub use self::request::{
    Answer, Asker, Request, RequestId, SelectionStep, StepKey, StrokeUse, Values,
};
pub use self::settings::{
    CameraFocus, Orientation, SelectionSettings, TransformSettings, TransformTarget, modifier_mode,
};
pub use self::tool::{SharedOptions, StrokeResult, Tool, ToolAbout, ToolKey};
pub use self::view::{CameraMove, StandardView};

/// Adds the icon font to `fonts`, as a fallback for proportional text.
pub fn add_icons(fonts: &mut egui::FontDefinitions) {
    egui_phosphor::add_to_fonts(fonts, egui_phosphor::Variant::Regular);
}

/// A bundle of features: the unit the app loads (each one behind a Cargo
/// feature of the `gausswerk` crate) and lists in Help → Plugins.
pub trait Plugin {
    /// What it's known by, as `author.plugin`: lowercase letters, digits,
    /// `-` and `_`, in two or more parts joined by dots (the built-in
    /// plugins' are `gausswerk.crop` and so on). The ids of what it
    /// registers start with it (`gausswerk.crop/volume`), and its settings
    /// and its data in projects are kept by it, so it's the same in every
    /// version of the plugin and no other plugin's.
    fn id(&self) -> &str;

    /// Human-readable name shown in the UI. It may change between versions.
    fn name(&self) -> &str;

    /// Adds the plugin's tools, panels, menu items and formats to `registry`.
    fn register(&self, registry: &mut Registry);
}

/// A headless plugin is a plugin that registers only what needs no window.
impl<P: HeadlessPlugin> Plugin for P {
    fn id(&self) -> &str {
        HeadlessPlugin::id(self)
    }

    fn name(&self) -> &str {
        HeadlessPlugin::name(self)
    }

    fn register(&self, registry: &mut Registry) {
        registry.headless_mut().add(self);
    }
}

/// Work a plugin does every frame, outside its tools, panels and menu
/// items: finishing what one of them started, such as the edits of an
/// answer that came after the frame that asked for it. Registered with
/// [`Registry::register_frame_hook`].
pub trait FrameHook {
    /// Called every frame while a document is loaded, after the tools,
    /// panels and menu items, before the frame's edits are made: what it
    /// asks for through `ctx` is done this frame, after theirs. `ui` is
    /// egui's context, for work on another thread to wake the app with
    /// (`request_repaint`) once its result is ready, as the app draws
    /// frames only when something happens.
    fn frame(&mut self, ui: &egui::Context, ctx: &mut EditorContext<'_>);

    /// The answer to what the hook asked with `id` in `frame` or here
    /// ([`EditorContext::ask`]): for work no tool or panel waits for, such
    /// as the end of a job a menu item started. Called when the answer
    /// comes, early in a frame, with an editor context like `frame`'s. It may edit and
    /// ask again through `ctx`.
    fn answered(&mut self, _id: RequestId, _answer: Answer, _ctx: &mut EditorContext<'_>) {}

    /// Called at the end of every frame, after its edits are made, whether
    /// or not a document is loaded (`doc`): for work to hand to another
    /// thread with the document as the frame left it, so that a snapshot
    /// of it (`doc.snapshot()`) isn't held while the frame's edits are made,
    /// which would make them copy what they change.
    fn after_frame(&mut self, _ui: &egui::Context, _doc: Option<&Document>) {}

    /// Called at the start of a frame with what happened since the last
    /// call (see [`AppEvent`]), whether or not a document is loaded. There's no
    /// document to edit here (after [`AppEvent::Closed`] there's none at
    /// all): note what's needed and act on it in the next call that has one.
    fn on_events(&mut self, _events: &[AppEvent]) {}
}

/// What happened in the app, handed to every frame hook through
/// [`FrameHook::on_events`] at the start of the frame after it: for acting
/// on what happened, such as dropping what a plugin
/// keeps about a document once it's closed. For a value worked out from
/// the document, the kit's `PerEdit` is simpler: it's worked out again
/// once the document has changed, however it did.
///
/// It may gain kinds: a plugin's `match` needs a `_` arm.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppEvent {
    /// A scene became the document, in place of the one before if any: a
    /// file or project opened, or a new scene. `name`: its file's.
    Opened { name: String },
    /// The scene was closed: there's no document now.
    Closed,
    /// An edit was made, named as the History panel names it. One in answer
    /// to it joins its step ([`gw_core::Named::joins`]), and isn't told as
    /// an event itself.
    Edited { name: String },
    /// The edit named `name` was undone.
    Undone { name: String },
    /// The edit named `name` was taken back for another in its place
    /// ([`EditorContext::replace_edit`], [`SelectionStep::amend`]), which is told
    /// as `Edited` once it's made. None may be: it can come to change nothing.
    Replaced { name: String },
    /// The edit named `name` was made again.
    Redone { name: String },
    /// The scene was saved as a project. `path`: natively its full path,
    /// on the web its file name. (An export leaves it unsaved, so it isn't
    /// one of these.)
    Saved { path: String },
    /// Another tool became the active one, or none: `tool`, its id, as
    /// [`EditorContext::set_tool`] takes it.
    ToolChanged { tool: Option<String> },
}

impl AppEvent {
    /// Whether the document is another one, or gone: what a plugin keeps
    /// about the one before is for a document no longer there.
    pub fn replaces_document(&self) -> bool {
        matches!(self, Self::Opened { .. } | Self::Closed)
    }

    /// Whether the document was changed: an edit made, undone, redone or
    /// taken back for another.
    pub fn changes_document(&self) -> bool {
        matches!(
            self,
            Self::Edited { .. } | Self::Undone { .. } | Self::Replaced { .. } | Self::Redone { .. }
        )
    }
}
