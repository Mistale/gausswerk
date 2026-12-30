//! Sandboxed plugins: WebAssembly components that export the `plugin` world
//! of `wit/gausswerk.wit` (or more of `full-plugin`), run with wasmtime on
//! the desktop and wcmp on the web (see `engine.rs`).
//!
//! A component can only call the functions the host links in: the `host`
//! interface (reading the document it's lent, logging) and the parts of WASI
//! that Rust's std and other languages' runtimes need (clocks, random
//! numbers, stderr, a filesystem with no folders; see `wasi.rs`), with no
//! files, network or environment variables granted. It asks for edits by calling
//! the `editing` interface, which the host turns into the same kind of
//! commands a compiled-in plugin would make (see `edit.rs`).
//! Each call has a time limit and each plugin a memory limit; a plugin that
//! traps (crashes, overruns either) is switched off, and the app carries on.
//! Its calls run on a thread of its own (on the web a Web Worker) and the
//! app never waits for them: their answers are used when they come (see
//! `calls.rs` and `answer.rs`).
//!
//! Each loaded component becomes an ordinary [`gw_plugin_api::Plugin`]
//! ([`WasmPlugin`]) whose menu items and panels forward to it, so the rest
//! of the app doesn't know it's sandboxed. A panel's UI is data: the plugin
//! lists its widgets, the host draws them (see `panel.rs` and `widget.rs`).
//! So is a tool's: the host sends it what the pointer does (and the keys
//! and surface points it asked for, and the drags of a gizmo it shows), and
//! it answers with selection strokes and marks to draw (see `tool.rs` and
//! `gizmo.rs`). Its file formats and background jobs run on worker
//! threads, each call in a fresh instance (see `format.rs`,
//! `mesh.rs` and `job.rs`; on the web on a worker for them, `lane.rs`); a mesh format may fetch the files a file refers
//! to, from its folder only (see `files.rs`). Compiled code can be kept
//! between runs (see `cache.rs`). Loading and starting a component is
//! `loading.rs`; the started instance its parts call through, `instance.rs`.
//!
//! What a plugin can do (its [`Right`]s) is read from what it imports,
//! before it starts ([`PluginHost::prepare`]), so the app can ask the user
//! first (see `rights.rs`), with what it says about itself in its
//! [`Manifest`] (see `manifest.rs`).
//!
//! Why components: a native library (`libloading`) would run with all of
//! the app's rights and needs a stable ABI, which Rust doesn't have; a
//! scripting language (Rhai, Lua) would tie authors to one language, while
//! a component can be written in any language with WIT tooling. And unlike
//! `gw-plugin-api`'s Rust traits, the WIT file is a contract both sides
//! generate bindings from, versioned on its own (`tests/compat.rs`).
//!
//! What the contract keeps to:
//! - Data crosses by copy, so calls are coarse: splats are read a chunk at
//!   a time, and what's too big to copy stays in the host behind a
//!   `resource`.
//! - What the host must know within a frame (the keys a tool takes) the
//!   plugin declares up front; only what can wait is asked for, and
//!   answered later.
//! - Asking for work (`start-job`, `editing`, `requests`, a tool's picks
//!   and gizmo) is a call into the host, recorded during the call and acted
//!   on once it returns, as a variant can't gain a case within a minor
//!   version.
//! - Nothing that comes back is trusted: views, indices, labels and shaders
//!   are checked as a compiled-in plugin's are, and a bad view shows why in
//!   place of the panel.
//! - Edits find what they touch when they're applied, in order, so a
//!   `select` after a delete leaves the deleted splats out, and an answer
//!   worked out on an older revision still applies.
//! - A tool hears events, not frames: it's called on pointer and key
//!   events, and asked for its marks after the document or the plugin
//!   changes, so an idle tool costs nothing.
//!
//! What it costs:
//! - wasmtime with Cranelift makes the build bigger and slower (hence the
//!   feature); compiled components are cached on disk, several times their
//!   size.
//! - A slow call holds up only its plugin. On the web one is stopped by
//!   ending its worker (`guard.rs`), a second or more after its limit.
//! - An edit made while a call or job holds its snapshot copies the blocks of
//!   splats it changes (`gw_core::Column`).
//! - Edits are held twice while they're checked, and `set-splats` keeps
//!   every touched splat's old data for undo; a mesh being read and a
//!   fetched file are held twice at their peak.
//! - A dragged slider calls `update` and `view` every frame, and a view's
//!   images cross with every view. An active tool is called on every
//!   pointer move, keeping only the latest while an answer is to come, so a
//!   slow hover lags rather than queues.
//! - A plugin that isn't allowed is still compiled at start-up, to read
//!   its imports.
//! - On the web each plugin has a worker, and one with
//!   formats or jobs another, which each compile it.

mod answer;
mod app_control;
mod cache;
#[cfg(wcmp)]
mod call;
mod calls;
mod cause;
mod cloud_builder;
mod command;
mod edit;
mod engine;
mod files;
mod format;
mod gizmo;
#[cfg(target_arch = "wasm32")]
mod guard;
mod host;
mod instance;
mod job;
#[cfg(target_arch = "wasm32")]
mod lane;
mod loading;
mod manifest;
mod measure;
#[cfg_attr(
    not(wcmp),
    allow(dead_code, reason = "used on wcmp only; its tests run everywhere")
)]
mod memory;
mod mesh;
#[cfg(test)]
mod names;
mod object;
mod panel;
mod preview;
mod registry;
mod requests;
mod rights;
mod room;
mod sample;
mod seen;
mod settings;
#[cfg(wcmp)]
mod side;
mod stderr;
mod tint;
mod tool;
mod viewport;
mod views;
mod wasi;
mod widget;

use std::cell::Cell;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gw_plugin_api::gw_core::{Document, SelectionMode, ShaderColors, ShaderFilter};
use gw_plugin_api::names::shortcut_named;
use gw_plugin_api::{BarButton, EditorContext, MenuAbout, MenuItem, Plugin, Registry, egui};

use self::answer::WasmFrameHook;
use self::bindings::gausswerk::plugin::types;
#[cfg(not(target_arch = "wasm32"))]
pub use self::calls::wait_for_calls;
pub use self::engine::{Error, why};
use self::engine::{HostResult, Store};
pub use self::files::MAX_FILES;
use self::host::State;
pub use self::instance::CallError;
use self::instance::{Instance, Owner, Running, Template, wait};
pub use self::loading::{Limits, PluginHost, Prepared};
pub use self::manifest::Manifest;
pub use self::rights::{INTERFACES, Right};
pub use self::viewport::{
    Camera, Circle, InputEvent, Line, Mark, Marker, Path as PathMark, Pixel, Point, Rgba, SceneText,
};
pub use self::widget::{
    Branch, Checkbox, Choice, Dropped, Event, Fold, Image, Item, MAX_IMAGE_SIDE, MAX_PLOT_POINTS,
    MAX_WIDGETS, Number, Place, Plot, Pointed, Rgb, Series, Slider, TextArea, TextInput, Value,
    Widget, WidgetKind, WidgetMenu, check,
};

/// The version of `wit/gausswerk.wit` this host implements. Guests built
/// for it or an earlier 0.3 version load; others (0.1, 0.2, a later 0.3)
/// are refused with a message saying so.
pub const WIT_VERSION: &str = "0.3.1";

mod bindings {
    // Generates Rust types for the WIT records and variants, a `Host` trait
    // per imported interface (implemented in `host.rs`, `edit.rs`, ...), and
    // for each exported interface a `Guest` whose methods call it (and,
    // with wasmtime, a `GuestIndices` that finds it in a component). The
    // world's own struct (`FullPlugin`) is only used to link the imports: it
    // would refuse a component without every export, and the host looks for
    // each export on its own instead.
    crate::engine::bindgen!({
        path: "wit",
        world: "full-plugin",
        // Every host function may trap (fail the call), e.g. when a
        // document handle is used outside its call.
        imports: { default: trappable },
        // The host's types behind the resources it lends.
        with: {
            "gausswerk:plugin/types.shader": crate::Shader,
            "gausswerk:plugin/types.tint-look": crate::tint::LookDraft,
            "gausswerk:plugin/host.document": crate::host::LentDocument,
            "gausswerk:plugin/host.layer": crate::host::LentLayer,
            "gausswerk:plugin/host.app-event": crate::host::LentAppEvent,
            "gausswerk:plugin/host.measurement": crate::measure::MeasurementCopy,
            "gausswerk:plugin/host.crop-volume": crate::edit::crop::CropVolumeCopy,
            "gausswerk:plugin/registry.registrar": crate::registry::Registrar,
            "gausswerk:plugin/registry.menu-item": crate::registry::MenuItemHandle,
            "gausswerk:plugin/registry.panel": crate::registry::PanelHandle,
            "gausswerk:plugin/registry.tool": crate::registry::ToolHandle,
            "gausswerk:plugin/registry.format": crate::registry::FormatHandle,
            "gausswerk:plugin/registry.command": crate::registry::CommandHandle,
            "gausswerk:plugin/registry.param": crate::registry::ParamHandle,
            "gausswerk:plugin/registry.command-values": crate::registry::LentValues,
            "gausswerk:plugin/widgets.ui": crate::widget::LentUi,
            "gausswerk:plugin/widgets.widget": crate::widget::WidgetHandle,
            "gausswerk:plugin/widgets.picture": crate::widget::Picture,
            "gausswerk:plugin/widgets.event": crate::widget::LentEvent,
            "gausswerk:plugin/widgets.section-row": crate::widget::LentRow,
            "gausswerk:plugin/widgets.command-action": crate::widget::LentAction,
            "gausswerk:plugin/viewport.camera": crate::viewport::LentCamera,
            "gausswerk:plugin/viewport.input-event": crate::viewport::LentInput,
            "gausswerk:plugin/viewport.painter": crate::viewport::LentPainter,
            "gausswerk:plugin/viewport.mark": crate::viewport::MarkHandle,
            "gausswerk:plugin/viewport.handle-drag": crate::viewport::LentHandleDrag,
            "gausswerk:plugin/app-control.camera-focus": crate::seen::Focus,
            "gausswerk:plugin/app-control.transform-target": crate::seen::Target,
            "gausswerk:plugin/tool-control.surface-fit": crate::tool::SurfaceFitHandle,
            "gausswerk:plugin/splat-io.source": crate::format::Source,
            "gausswerk:plugin/job-control.job": crate::job::AskedJob,
            "gausswerk:plugin/tool-control.surface-pick": crate::tool::LentPick,
            "gausswerk:plugin/tool-control.stroke-step": crate::tool::StrokeStep,
            "gausswerk:plugin/tool-control.hit-preview": crate::tool::HitPreview,
            "gausswerk:plugin/tool-control.stroke-hits": crate::tool::LentHits,
            "gausswerk:plugin/tool-control.gizmo": crate::gizmo::GizmoHandle,
            "gausswerk:plugin/tool-control.gizmo-drag": crate::gizmo::LentDrag,
            "gausswerk:plugin/host.selection-sample": gw_plugin_api::gw_core::primitive::SelectionSample,
            "gausswerk:plugin/splat-io.cloud-builder": crate::cloud_builder::CloudBuilder,
            "gausswerk:plugin/splat-io.cloud": crate::format::Writing,
            "gausswerk:plugin/splat-io.output": crate::format::Output,
            "gausswerk:plugin/job-control.progress": crate::job::LentProgress,
            "gausswerk:plugin/mesh-io.texture-ref": crate::mesh::material::TextureUse,
            "gausswerk:plugin/mesh-io.material": crate::mesh::material::MaterialCopy,
            "gausswerk:plugin/mesh-io.mesh-builder": crate::mesh::builder::Builder,
            "gausswerk:plugin/mesh-io.mesh-scene": crate::mesh::scene::Catalog,
            "gausswerk:plugin/files.resolver": crate::files::Lent,
            "gausswerk:plugin/files.picked-files": gw_plugin_api::PickedFiles,
            "gausswerk:plugin/files.save-target": crate::files::Saving,
            "gausswerk:plugin/requests.job-end": crate::requests::EndedJob,
            "gausswerk:plugin/views.view-request": crate::views::ViewDraft,
            "gausswerk:plugin/views.drawn-views": crate::views::DrawnViews,
            "gausswerk:plugin/editing.new-layer": crate::edit::new_layer::LayerDraft,
            "gausswerk:plugin/editing.paint": crate::edit::paint::PaintSettings,
            "gausswerk:plugin/editing.step": crate::edit::state::Step,
        },
    });
}

/// Per-splat WGSL a plugin hands the host (the `shader` resource): copied
/// when it's handed over.
#[derive(Clone, Debug, PartialEq)]
pub struct Shader {
    pub source: String,
    /// Up to [`ShaderFilter::MAX_PARAMS`].
    pub params: Vec<(f32, f32, f32, f32)>,
}

/// What a call made directly on a [`WasmPlugin`] asked for: the actions,
/// and the edits (selections among them) with their labels, as the app
/// would make them.
#[derive(Debug)]
pub struct Ran {
    pub actions: Vec<Action>,
    pub edits: Vec<(String, gw_plugin_api::gw_core::Edit)>,
}

impl From<answer::Reply> for Ran {
    fn from(reply: answer::Reply) -> Self {
        let edits = reply.edits.into_iter().map(|e| (e.label, e.edit));
        Self {
            actions: reply.actions,
            edits: edits.collect(),
        }
    }
}

/// What a call asked for that needs the app's editor context, done once
/// its edits are made: GPU work, the message it said in passing, and a job's
/// warning.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    SelectByFilter {
        shader: Shader,
        mode: SelectionMode,
        label: String,
        /// The key of the `replace-step` it is.
        replaces: Option<u64>,
        /// It answers an edit, and joins its undo step.
        joins: bool,
    },
    /// None draws the splats as they are again.
    SetSplatColors(Option<Shader>),
    /// Faces of meshes drawn in a display color; none draws them as they are
    /// again. The host's to do ([`Instance::keep_tints`]), not the app's.
    SetFaceTint(Option<gw_plugin_api::FaceTint>),
    /// Splats marked by the plugin's name for the mark; none ends it. The
    /// host's to do too.
    SetSplatTint(String, Option<gw_plugin_api::SplatTint>),
    Status(String),
    /// What a job left out (`job-control.warn`).
    Warn(gw_plugin_api::Message),
}

impl Action {
    /// It changes only what's shown and said, so it can be done while edits
    /// can't be made.
    fn only_shows(&self) -> bool {
        matches!(
            self,
            Self::SetSplatColors(_)
                | Self::SetFaceTint(_)
                | Self::SetSplatTint(..)
                | Self::Status(_)
                | Self::Warn(_)
        )
    }
}

impl types::HostShader for State {
    fn new(&mut self, source: String) -> engine::Result<engine::Resource<Shader>> {
        let shader = Shader {
            source,
            params: Vec::new(),
        };
        Ok(self.table.push(shader)?)
    }

    fn set_params(
        &mut self,
        shader: engine::Resource<Shader>,
        params: Vec<(f32, f32, f32, f32)>,
    ) -> HostResult {
        if params.len() > ShaderFilter::MAX_PARAMS {
            let max = ShaderFilter::MAX_PARAMS;
            return Ok(Err(format!("{} params (at most {max})", params.len())));
        }
        self.table.get_mut(&shader)?.params = params;
        Ok(Ok(()))
    }

    fn drop(&mut self, shader: engine::Resource<Shader>) -> engine::Result<()> {
        self.table.delete(shader)?;
        Ok(())
    }
}

// `types` has only a resource, but every imported interface gets a trait.
impl types::Host for State {}

/// How often the engine's clock ticks: the time limits' granularity.
const TICK: Duration = Duration::from_millis(10);

/// Clock ticks in `time`.
fn ticks(time: Duration) -> u64 {
    time.as_millis().div_ceil(TICK.as_millis()) as u64
}

/// The time `ticks` of the clock make.
#[cfg(wcmp)]
fn time_of(ticks: u64) -> Duration {
    TICK.saturating_mul(ticks.try_into().unwrap_or(u32::MAX))
}

/// Gives the store's next call `ticks` of the clock to run (wcmp has no
/// clock: `calls.rs`).
fn deadline(store: &mut Store<State>, ticks: u64) {
    // One tick more: the clock's next tick may come right after the call
    // starts, so `ticks` of them could make up to a tick less than the
    // limit. With one more, a call is never stopped before its limit, and at
    // most a tick after it.
    #[cfg(not(wcmp))]
    store.set_epoch_deadline(ticks.saturating_add(1));
    #[cfg(wcmp)]
    let _ = (store, ticks);
}

/// A component loaded by [`PluginHost::load`] or [`Prepared::start`].
pub struct WasmPlugin {
    path: PathBuf,
    /// Its compiled code came from the cache.
    cached: bool,
    rights: BTreeSet<Right>,
    manifest: Manifest,
    instance: Rc<Instance>,
    /// What it registered.
    registered: registry::Registered,
}

impl WasmPlugin {
    /// The file it was loaded from.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether its compiled code came from the cache rather than being
    /// compiled now.
    pub fn cached(&self) -> bool {
        self.cached
    }

    /// What it can do, from what it imports.
    pub fn rights(&self) -> &BTreeSet<Right> {
        &self.rights
    }

    /// What it says about itself.
    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// Runs menu item `id` on `doc`, for the actions it returns (the
    /// edits and job it asks for are dropped: its menu items make them).
    /// Waits for the answer, unlike the app's calls: for tests and tools
    /// that drive a plugin.
    pub fn run_menu_item(&self, id: &str, doc: &Document) -> Result<Ran, CallError> {
        let (deliver, pending) = answer::pending();
        let mut items = self.registered.menu_items.iter();
        let view_only = items.any(|m| m.id == id && m.view_only);
        self.instance.run_menu_item(id, view_only, None, deliver);
        self.instance.send(Some(doc));
        Ok(Ran::from(wait::<answer::Reply>(pending)?))
    }

    /// Its panels' ids and titles.
    pub fn panels(&self) -> impl Iterator<Item = (&str, &str)> {
        self.registered
            .panels
            .iter()
            .map(|p| (p.id.as_str(), p.title.as_str()))
    }

    /// An error if the plugin has no panel `panel`.
    fn has_panel(&self, panel: &str) -> Result<(), CallError> {
        match self.registered.panels.iter().any(|p| p.id == panel) {
            true => Ok(()),
            false => Err(CallError::Plugin(format!("no panel {panel}"))),
        }
    }

    /// Panel `panel`'s widgets for `doc`, as the plugin drew them,
    /// [`check`]ed.
    pub fn view(&self, panel: &str, doc: &Document) -> Result<Vec<Widget>, CallError> {
        self.has_panel(panel)?;
        let pending = self.instance.ask_view(panel);
        self.instance.send(Some(doc));
        wait(pending)
    }

    /// Panel `panel`'s marks in the viewport as `camera` sees the scene,
    /// as the plugin drew them (none: it keeps those drawn).
    pub fn overlay(
        &self,
        panel: &str,
        camera: Camera,
        doc: &Document,
    ) -> Result<Option<Vec<Mark>>, CallError> {
        self.has_panel(panel)?;
        let pending = self.instance.ask_overlay(panel, camera);
        self.instance.send(Some(doc));
        wait(pending)
    }

    /// Tells panel `panel` what the user did, for the actions it returns
    /// (the edits and job it asks for are dropped: its panel makes them).
    pub fn update(&self, panel: &str, event: &Event, doc: &Document) -> Result<Ran, CallError> {
        self.has_panel(panel)?;
        let (deliver, pending) = answer::pending();
        self.instance.update(panel, event, deliver);
        self.instance.send(Some(doc));
        Ok(Ran::from(wait::<answer::Reply>(pending)?))
    }

    /// `title`, with the plugin's name after it if a panel has it already
    /// (the app's or another plugin's): lists show a panel's title alone.
    fn free_title(&self, registry: &mut Registry, title: &str) -> String {
        let mut free = title.to_owned();
        let mut n = 1;
        while (registry.panels_mut().iter()).any(|p| p.about().name == free) {
            free = match n {
                1 => format!("{title} ({})", self.name()),
                n => format!("{title} ({} {n})", self.name()),
            };
            n += 1;
        }
        free
    }

    /// Why it was switched off, if it was.
    pub fn broken(&self) -> Option<&str> {
        self.instance.broken()
    }
}

impl Plugin for WasmPlugin {
    fn id(&self) -> &str {
        &self.manifest.id
    }

    fn name(&self) -> &str {
        &self.manifest.name
    }

    fn register(&self, registry: &mut Registry) {
        registry.register_frame_hook(WasmFrameHook::new(Rc::clone(&self.instance)));
        let registered = &self.registered;
        for (index, item) in registered.menu_items.iter().enumerate() {
            let mut spec = item.clone();
            spec.shortcuts.retain(|&keys| {
                let taken = taken(registry, keys);
                if taken {
                    let (plugin, item) = (self.name(), &item.look.label);
                    log::warn!("{plugin}: a shortcut of {item} is taken ({keys:?})");
                }
                !taken
            });
            registry.register_menu_item(WasmMenuItem {
                spec,
                index,
                seen: 0,
                nothing_selected: Cell::new(false),
                instance: Rc::clone(&self.instance),
            });
        }
        for info in &registered.panels {
            let title = self.free_title(registry, &info.title);
            let instance = Rc::clone(&self.instance);
            let panel = panel::WasmPanel::new(info, title, instance);
            registry.register_panel(panel);
        }
        for command in &registered.commands {
            let mut spec = command.clone();
            spec.shortcuts.retain(|name| {
                let free = shortcut_named(name).is_ok_and(|keys| !taken(registry, keys));
                if !free {
                    let (plugin, command) = (self.name(), &command.name);
                    log::warn!("{plugin}: a shortcut of {command} is taken ({name})");
                }
                free
            });
            // The app shows it as a panel.
            if matches!(spec.place, registry::Place::Rail(_)) {
                spec.name = self.free_title(registry, &spec.name);
            }
            let template = Arc::clone(&self.instance.template);
            registry.register_command(command::WasmCommand::new(spec, template));
        }
        // Before any of them is registered, as they may share a letter.
        let alone = |key| egui::KeyboardShortcut::new(egui::Modifiers::NONE, key);
        let free = |spec: &registry::ToolSpec| {
            let free = |&key: &egui::Key| !taken(registry, alone(key));
            spec.shortcut.filter(free)
        };
        let shortcuts: Vec<_> = registered.tools.iter().map(free).collect();
        for (index, (spec, shortcut)) in registered.tools.iter().zip(shortcuts).enumerate() {
            if spec.shortcut.is_some() && shortcut.is_none() {
                log::warn!("{}: the shortcut of {} is taken", self.name(), spec.name);
            }
            let instance = Rc::clone(&self.instance);
            let tool = tool::WasmTool::new(spec.clone(), index, shortcut, instance);
            registry.register_tool(tool);
        }
        for info in &registered.formats {
            if let Some(format) =
                format::WasmFormat::new(info.clone(), Arc::clone(&self.instance.template))
            {
                registry.register_format(format);
            }
        }
        for info in &registered.mesh_formats {
            if let Some(format) =
                mesh::WasmMeshFormat::new(info.clone(), Arc::clone(&self.instance.template))
            {
                registry.register_mesh_format(format);
            }
        }
    }
}

/// Whether the app or another tool or menu item already has `keys`. The
/// app's combos (Ctrl+S) aren't known here: it acts on them first.
fn taken(registry: &mut Registry, keys: egui::KeyboardShortcut) -> bool {
    let alone = (keys.modifiers == egui::Modifiers::NONE).then_some(keys.logical_key);
    // Held to edit the selection's axes.
    alone == Some(egui::Key::D)
        || registry
            .tools_mut()
            .iter()
            .any(|t| alone.is_some() && t.about().shortcut == alone)
        || registry
            .menu_items_mut()
            .iter()
            .any(|m| m.about().shortcut == Some(keys) || m.about().alt_shortcuts.contains(&keys))
}

/// One of a component's menu items.
struct WasmMenuItem {
    spec: registry::MenuItemSpec,
    /// Its number among the plugin's menu items, which finds its look.
    index: usize,
    /// The plugin's [`Instance::looks_changed`] when it last took its look.
    seen: u64,
    /// Nothing was selected when `enabled` last looked, for
    /// `disabled_hint`, which isn't given the context. A `Cell` because
    /// `enabled` only gets `&self`.
    nothing_selected: Cell<bool>,
    instance: Rc<Instance>,
}

impl MenuItem for WasmMenuItem {
    fn about(&self) -> MenuAbout<'_> {
        MenuAbout {
            group: &self.spec.group,
            submenu: self.spec.submenu.as_deref(),
            shortcut: self.spec.shortcuts.first().copied(),
            alt_shortcuts: self.spec.shortcuts.get(1..).unwrap_or_default(),
            clipboard: self.spec.clipboard,
            selection_bar: self.spec.bar.as_ref().map(|(label, order)| BarButton {
                label,
                order: *order,
                ..BarButton::new(self.spec.icon)
            }),
            role: self.spec.rail,
            icon: self.spec.icon,
            order: self.spec.order,
            description: &self.spec.look.description,
            help: &self.spec.help,
            keywords: self.spec.keywords.kept(),
            why_disabled: {
                let look = &self.spec.look;
                let why = if !look.enabled {
                    look.why.as_deref()
                } else if self.nothing_selected.get() {
                    look.needs_selection.as_deref()
                } else {
                    None
                };
                self.instance.broken().or(why)
            }
            .unwrap_or_default(),
            ..MenuAbout::new(&self.spec.id, &self.spec.look.label, self.spec.menu)
        }
    }

    fn checked(&self, ctx: &EditorContext<'_>) -> Option<bool> {
        match &self.spec.checked_by {
            Some(setting) => settings::view::View::of(ctx).flag(setting),
            None => self.spec.look.checked,
        }
    }

    fn enabled(&self, ctx: &EditorContext<'_>) -> bool {
        let nothing_selected = ctx.counts().selected == 0;
        self.nothing_selected.set(nothing_selected);
        let waits = self.spec.look.needs_selection.is_some() && nothing_selected;
        (ctx.can_edit() || self.spec.view_only)
            && self.spec.look.enabled
            && !waits
            && self.instance.broken().is_none()
    }

    /// Takes what the plugin's calls changed of it since the last frame.
    fn refresh(&mut self) {
        if let Some(look) = self.instance.menu_look(self.index, &mut self.seen) {
            self.spec.look = look;
        }
    }

    /// Its edits are made by the plugin's frame hook, later in the frame.
    fn run(&mut self, ctx: &mut EditorContext<'_>) {
        let (label, id) = (&self.spec.look.label, &self.spec.id);
        let pasted = ctx.pasted().map(str::to_owned);
        (self.instance).ask_menu_item(label, id, self.spec.view_only, pasted);
    }
}

/// The calls [`allowing`] wraps, as the errors of what they allow name
/// them.
macro_rules! asking_calls {
    () => {
        "`run-menu-item`, `update`, a command's `run-action`, `on-event`, `answered`"
    };
}
pub(crate) use asking_calls;

/// The calls [`allowing_tool`] wraps, as the errors name them.
macro_rules! tool_calls {
    () => {
        "a tool's `input`, `picked`, `gizmo-moved`, `command`, `set-option` or `deactivate`"
    };
}
pub(crate) use tool_calls;

/// Calls `f` (`run-menu-item`, a panel's `update`, `on-event` or `answered`) with
/// `start-job`, edits and requests of the GPU allowed.
fn allowing<R>(
    store: &mut Store<State>,
    f: impl FnOnce(&mut Store<State>) -> HostResult<R>,
) -> HostResult<R> {
    job::allowing(store, |store| {
        edit::allowing(store, |store| {
            app_control::allowing(store, |store| requests::allowing(store, f))
        })
    })
}

/// Calls `f` (a view-only item's `run-menu-item`) with what only shows
/// allowed: requests of the app, what it says, the splats' colors.
fn allowing_shows<R>(
    store: &mut Store<State>,
    f: impl FnOnce(&mut Store<State>) -> HostResult<R>,
) -> HostResult<R> {
    edit::allowing_shows(store, |store| app_control::allowing(store, f))
}

/// Calls `f` (a tool's `input`, `key`, `picked` or `gizmo-moved`) with
/// `start-job`, edits, requests of the GPU, picks, previews and gizmos
/// allowed.
fn allowing_tool<R>(
    store: &mut Store<State>,
    f: impl FnOnce(&mut Store<State>) -> HostResult<R>,
) -> HostResult<R> {
    allowing(store, |store| tool::allowing(store, f))
}

fn shader_colors(shader: Shader) -> ShaderColors {
    let (source, params) = shader_parts(shader);
    ShaderColors { source, params }
}

fn shader_parts(shader: Shader) -> (Arc<str>, Vec<[f32; 4]>) {
    let params = shader
        .params
        .into_iter()
        .take(ShaderFilter::MAX_PARAMS)
        .map(|(x, y, z, w)| [x, y, z, w])
        .collect();
    (shader.source.into(), params)
}

impl From<types::SelectionMode> for SelectionMode {
    fn from(mode: types::SelectionMode) -> Self {
        match mode {
            types::SelectionMode::Set => Self::Set,
            types::SelectionMode::Add => Self::Add,
            types::SelectionMode::Subtract => Self::Subtract,
            types::SelectionMode::Intersect => Self::Intersect,
        }
    }
}

impl From<SelectionMode> for types::SelectionMode {
    fn from(mode: SelectionMode) -> Self {
        match mode {
            SelectionMode::Set => Self::Set,
            SelectionMode::Add => Self::Add,
            SelectionMode::Subtract => Self::Subtract,
            SelectionMode::Intersect => Self::Intersect,
        }
    }
}
