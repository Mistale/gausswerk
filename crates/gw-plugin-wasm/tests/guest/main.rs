//! Runs two components in the host, built here: the example
//! (`plugins/wasm-example`), for what plugins do, and the tests' own
//! (`plugins/wasm-tests`), for what the host stops, refuses or answers that no
//! example would show. Skipped when the
//! `wasm32-wasip2` target isn't installed (`rustup target add
//! wasm32-wasip2`). Panels are drawn with egui_kittest, without a GPU.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use gw_plugin_api::glam::camera::rh::proj::directx::perspective;
use gw_plugin_api::glam::camera::rh::view::look_at_mat4;
use gw_plugin_api::glam::{Mat4, Quat, Vec3};
use gw_plugin_api::gw_core::crop::{Crop, CropShape};
use gw_plugin_api::gw_core::faces::FaceHits;
use gw_plugin_api::gw_core::lighting::LightingSettings;
use gw_plugin_api::gw_core::measure::MeasureKind;
use gw_plugin_api::gw_core::mesh::{Material, Mesh, MeshNode, MeshScene, Primitive};
use gw_plugin_api::gw_core::primitive::SelectionSample;
use gw_plugin_api::gw_core::scene_geometry::SceneGeometry;
use gw_plugin_api::gw_core::{
    Document, Edit, History, Named, Rows, SelectionMode, SelectionShape, SplatCloud, SplatState,
    Splats, Touch, Trs,
};
use gw_plugin_api::{
    Answer, Asker, Busy, CameraFocus, CameraMove, EditorContext, FileFormat, Job, JobError,
    JobOutcome, JobOutput, Menu, MeshFormat, Message, Notice, Orientation, OverlayContext,
    PanelKind, Registry, Request, RequestId, Role, ScenePainter, SelectionSettings, SelectionStep,
    SharedOptions, SourceFile, SplatFormat, StepKey, StrokeUse, Tool, ToolAction, ToolContext,
    TransformSettings, TransformTarget, ViewInfo, ViewSettings, egui, format_for, icons,
};
use gw_plugin_wasm::{
    Action, CallError, Event, Image, Item, Limits, MAX_FILES, Number, Plot, PluginHost, Pointed,
    Right, Series, TextArea, Value, WasmPlugin, Widget, WidgetKind, check, wait_for_calls,
};

mod cache;
mod clipboard;
mod commands;
mod contract;
mod dialogs;
mod edits;
mod events;
mod formats;
mod host;
mod jobs;
mod limits;
mod lists;
mod loading;
mod looking;
mod menus;
mod mesh_faces;
mod mesh_layers;
mod meshes;
mod panels;
mod previews;
mod ranges;
mod seen_color;
mod tints;
mod tools;
mod views;

const SPLATS: usize = 150_000;

/// The example component, built once per test run; `None` without the
/// target.
fn component() -> Option<&'static Path> {
    static BUILT: OnceLock<Option<PathBuf>> = OnceLock::new();
    BUILT.get_or_init(|| built("wasm-example")).as_deref()
}

/// The tests' own component, as [`component`].
fn tests_component() -> Option<&'static Path> {
    static BUILT: OnceLock<Option<PathBuf>> = OnceLock::new();
    BUILT.get_or_init(|| built("wasm-tests")).as_deref()
}

/// Builds the plugin in `plugins/<name>`: its component.
fn built(name: &str) -> Option<PathBuf> {
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
    let sysroot = Command::new(rustc)
        .args(["--print", "sysroot"])
        .output()
        .ok()?;
    let sysroot = String::from_utf8(sysroot.stdout).ok()?;
    let target = Path::new(sysroot.trim()).join("lib/rustlib/wasm32-wasip2");
    if !target.exists() {
        eprintln!("skipped: the wasm32-wasip2 target isn't installed");
        return None;
    }
    let plugins = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
    let target_dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let status = Command::new(env!("CARGO"))
        .args(["build", "--release", "--target", "wasm32-wasip2"])
        .arg("--manifest-path")
        .arg(plugins.join(name).join("Cargo.toml"))
        .arg("--target-dir")
        .arg(&target_dir)
        .status()
        .expect("cargo runs");
    assert!(status.success(), "{name} builds");
    let file = format!("gw_{}.wasm", name.replace('-', "_"));
    Some(target_dir.join("wasm32-wasip2/release").join(file))
}

/// The file at `path`, written to hold `text`.
fn file_at(path: &Path, text: &str) -> SourceFile {
    std::fs::write(path, text).unwrap();
    SourceFile::at(path).unwrap()
}

/// The app's limits, but with more time for calls than a stalled machine
/// takes: a limit counts time by the clock, and with many tests at once a
/// call of a millisecond may wait seconds for a processor. A test of a limit
/// sets its own.
fn limits() -> Limits {
    Limits {
        time: Duration::from_secs(60),
        ..Limits::default()
    }
}

/// The example, started.
fn load(limits: Limits) -> Option<WasmPlugin> {
    start(component()?, limits)
}

/// The tests' own plugin, started.
fn load_tests(limits: Limits) -> Option<WasmPlugin> {
    start(tests_component()?, limits)
}

fn start(component: &Path, limits: Limits) -> Option<WasmPlugin> {
    let host = PluginHost::new(limits).expect("the host starts");
    Some(host.load(component).expect("the component loads"))
}

/// Every third splat faint, the first of them hidden.
fn document() -> Document {
    let mut cloud = SplatCloud::with_capacity(SPLATS, 0);
    for i in 0..SPLATS {
        cloud.positions.push([i as f32, 0.0, 0.0]);
        cloud.scales.push([-3.0; 3]);
        cloud.rotations.push([1.0, 0.0, 0.0, 0.0]);
        cloud.opacities.push(if i % 3 == 0 { -5.0 } else { 2.0 });
        // Splat 1 white, the rest mid grey.
        cloud.sh_dc.push([if i == 1 { 1.8 } else { 0.0 }; 3]);
    }
    let mut doc = Document::new(cloud, "test");
    doc.set_flags(&[0], SplatState::HIDDEN, true);
    doc
}

/// The one edit among `actions`.
fn the_edit(actions: Vec<ToolAction>) -> Named {
    let mut edits = actions.into_iter().filter_map(|a| match a {
        ToolAction::Edit(named) => Some(named),
        _ => None,
    });
    let edit = edits.next().expect("an edit");
    assert!(edits.next().is_none(), "one edit");
    edit
}

/// Makes the edits among `actions` on `doc`, as the app would.
fn make_edits(actions: &mut Vec<ToolAction>, doc: &mut Document) {
    for action in std::mem::take(actions) {
        match action {
            ToolAction::Edit(named) => {
                make(named, doc);
            }
            other => actions.push(other),
        }
    }
}

/// Makes `named` on `doc` as the app would, in a history of its own,
/// which is returned to undo it with.
fn make(named: Named, doc: &mut Document) -> History {
    let mut history = History::default();
    let name = named.name.clone();
    history
        .apply(doc, named)
        .unwrap_or_else(|e| panic!("{name}: {e}"));
    history
}

/// The edit a job's output asks for, made on `doc`: its history.
fn make_output(output: &mut JobOutput, doc: &mut Document) -> History {
    let (name, edit) = output.edit.take().expect("an edit");
    make(Named::new(name, edit, doc), doc)
}

/// `f` with an editor context like the app's, whose actions go to
/// `actions`.
fn with_context<R>(
    doc: &Document,
    actions: &mut Vec<ToolAction>,
    f: impl FnOnce(EditorContext<'_>) -> R,
) -> R {
    with_busy_context(doc, Busy::default(), actions, f)
}

/// As [`with_context`], with `busy` keeping edits from being made, or not.
fn with_busy_context<R>(
    doc: &Document,
    busy: Busy,
    actions: &mut Vec<ToolAction>,
    f: impl FnOnce(EditorContext<'_>) -> R,
) -> R {
    let looking = Looking {
        busy,
        ..Looking::default()
    };
    with_view_context(doc, looking, &mut ViewSettings::default(), actions, f)
}

/// What a context says of the app besides the document and the settings.
#[derive(Clone)]
struct Looking {
    busy: Busy,
    target: TransformTarget,
    camera: CameraFocus,
    orientation: Orientation,
    selection: SelectionSettings,
}

impl Default for Looking {
    fn default() -> Self {
        Self {
            busy: Busy::default(),
            target: TransformTarget {
                pivot: Vec3::ZERO,
                orientation: Quat::IDENTITY,
                selected: 0,
                faces: 0,
                soft: None,
            },
            camera: CameraFocus {
                // +Z up, as many scans are: a frame whose +Y is +Z.
                up_frame: Quat::from_rotation_x(std::f32::consts::FRAC_PI_2),
                ..CameraFocus::default()
            },
            orientation: Orientation::default(),
            selection: SelectionSettings::default(),
        }
    }
}

/// As [`with_busy_context`], as `looking` has it and with the view's settings
/// in `view`.
fn with_view_context<R>(
    doc: &Document,
    looking: Looking,
    view: &mut ViewSettings,
    actions: &mut Vec<ToolAction>,
    f: impl FnOnce(EditorContext<'_>) -> R,
) -> R {
    let mut selection = looking.selection;
    let mut transform = TransformSettings {
        orientation: looking.orientation,
        ..TransformSettings::default()
    };
    let ctx = EditorContext::new(
        doc,
        &mut selection,
        &mut transform,
        view,
        looking.busy,
        looking.target,
        looking.camera,
        actions,
    )
    .with_counts(doc.state_counts(), doc.face_counts());
    f(ctx)
}

/// Runs the menu item labelled `label` the way the app does (then the
/// frame hooks, which make its edits), for the actions it leaves.
fn run_in_app(registry: &mut Registry, label: &str, doc: &Document) -> Option<Vec<ToolAction>> {
    let mut actions = Vec::new();
    // As every frame does: the items take what the plugin changed.
    for item in registry.menu_items_mut() {
        item.refresh();
    }
    let item = registry
        .menu_items_mut()
        .iter_mut()
        .find(|m| m.about().name == label)?;
    let ran = with_context(doc, &mut actions, |mut ctx| {
        item.enabled(&ctx).then(|| item.run(&mut ctx)).is_some()
    });
    // The frame that sends its call, and the next, which does its answer.
    for _ in 0..2 {
        with_context(doc, &mut actions, |mut ctx| {
            frame_hooks_alone(registry, &mut ctx)
        });
    }
    ran.then_some(actions)
}

/// Runs the menu item `label` as `looking` has it, for what it leaves. The
/// frame before has the plugin told of it, as in the app.
fn run_looking(label: &str, doc: &Document, looking: &Looking) -> Option<Vec<ToolAction>> {
    let mut registry = Registry::default();
    registry.register(load(limits())?);
    let mut actions = Vec::new();
    let mut view = ViewSettings::default();
    for run in [false, true, false] {
        with_view_context(doc, looking.clone(), &mut view, &mut actions, |mut ctx| {
            if run {
                menus::menu_item(&mut registry, label).run(&mut ctx);
            }
            frame_hooks_alone(&mut registry, &mut ctx);
        });
    }
    Some(actions)
}

/// Ends a frame as the app does: calls the frame hooks (which do the
/// answers that have come), each the asker of what it asks, then, once the
/// frame's edits would be made, has them send the calls asked for this
/// frame, and waits for those to be answered (on the plugins' threads), so
/// the next frame finds them. `ui` is woken by answers.
fn frame_hooks(registry: &mut Registry, ui: &egui::Context, ctx: &mut EditorContext<'_>) {
    for (i, hook) in registry.frame_hooks_mut().iter_mut().enumerate() {
        ctx.set_asker(Some(Asker::Hook(i)));
        hook.frame(ui, ctx);
    }
    send_calls(registry, ui, Some(ctx.document()));
}

/// Has the frame hooks send the calls asked for since the last time, with
/// `doc` (as the app does at the end of a frame), and waits for their
/// answers.
fn send_calls(registry: &mut Registry, ui: &egui::Context, doc: Option<&Document>) {
    for hook in registry.frame_hooks_mut() {
        hook.after_frame(ui, doc);
    }
    wait_for_calls();
}

/// [`frame_hooks`] outside a UI, which no answer needs to wake.
fn frame_hooks_alone(registry: &mut Registry, ctx: &mut EditorContext<'_>) {
    frame_hooks(registry, &egui::Context::default(), ctx);
}

/// A plugin's panel in a window of its own, as the app's dock would show
/// it: the state of an egui_kittest harness.
struct App {
    registry: Registry,
    doc: Document,
    /// What the panel asked for, every frame's.
    actions: Vec<ToolAction>,
    /// What the panels drew in the scene last frame.
    scene: SceneGeometry,
    panel: &'static str,
    /// What keeps edits from being made.
    busy: Busy,
}

impl App {
    fn new(plugin: WasmPlugin, panel: &'static str) -> Self {
        let mut registry = Registry::default();
        registry.register(plugin);
        Self {
            registry,
            doc: document(),
            actions: Vec::new(),
            scene: SceneGeometry::default(),
            panel,
            busy: Busy::default(),
        }
    }

    fn draw(&mut self, ui: &mut egui::Ui) {
        let panel = self
            .registry
            .panels_mut()
            .iter_mut()
            .find(|p| p.about().name == self.panel)
            .expect("the panel is registered");
        let busy = self.busy.clone();
        with_busy_context(&self.doc, busy, &mut self.actions, |mut ctx| {
            ctx.set_asker(Some(Asker::Panel(0)));
            // A section's own row is the app's, with what the section adds to it.
            if matches!(panel.about().kind, PanelKind::Section(_)) {
                ui.horizontal(|ui| panel.row_ui(ui, &mut ctx));
            }
            panel.ui(ui, &mut ctx)
        });
        // Every panel's overlay, open or not, as the viewport does.
        let scene = ScenePainter::new(1.0);
        let view = ViewInfo {
            view: Mat4::IDENTITY,
            proj: Mat4::IDENTITY,
        };
        let camera = CameraFocus::default();
        let rect = ui.max_rect();
        let ctx = OverlayContext::new(&self.doc, ui.painter(), &scene, rect, (view, camera));
        for panel in self.registry.panels_mut() {
            panel.viewport_overlay(&ctx);
        }
        self.scene = scene.take();
        // Last, as in the app. Its wait means what was asked this frame
        // has its answer, and its wake-up, before the harness decides
        // whether to step another frame.
        let registry = &mut self.registry;
        let busy = self.busy.clone();
        with_busy_context(&self.doc, busy, &mut self.actions, |mut ctx| {
            frame_hooks(registry, ui.ctx(), &mut ctx)
        });
    }

    /// What the plugin's frame hook asked the app for so far, taken.
    fn hook_asked(&mut self) -> Vec<(RequestId, Request)> {
        let mut asked = Vec::new();
        for action in std::mem::take(&mut self.actions) {
            match action {
                ToolAction::Ask {
                    asker: Asker::Hook(0),
                    id,
                    request,
                } => asked.push((id, request)),
                other => self.actions.push(other),
            }
        }
        asked
    }

    /// Hands the plugin's frame hook the answer to its request `id`, as
    /// the app does.
    fn answer_hook(&mut self, id: RequestId, answer: Answer) {
        let hook = &mut self.registry.frame_hooks_mut()[0];
        with_context(&self.doc, &mut self.actions, |mut ctx| {
            ctx.set_asker(Some(Asker::Hook(0)));
            hook.answered(id, answer, &mut ctx);
        });
    }

    /// The edits asked for so far, applied to the document.
    fn apply_edits(&mut self) {
        for action in self.actions.drain(..) {
            if let ToolAction::Edit(named) = action {
                make(named, &mut self.doc);
            }
        }
    }
}

fn harness(app: App) -> Harness<'static, App> {
    Harness::new_ui_state(|ui, app: &mut App| app.draw(ui), app)
}

/// The minimal guest (`plugins/wasm-minimal`) as built for 0.3.0: a menu
/// item, which selects.
fn minimal() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/minimal-0.3.0.wasm")
}

/// The job a menu item or panel asked the app for, if any.
fn take_job(actions: &mut Vec<ToolAction>) -> Option<Job> {
    let k = actions
        .iter()
        .position(|a| matches!(a, ToolAction::RunJob(_)))?;
    match actions.remove(k) {
        ToolAction::RunJob(job) => Some(job),
        _ => unreachable!(),
    }
}

/// Runs `job` on a thread of its own, as the app does, cancelling it after
/// `cancel` if given. On wcmp, on this one, where the plugin started
/// (`side/slots.rs`): nothing can cancel it there while it runs.
fn run_job(job: Job, cancel: Option<Duration>) -> Result<JobOutput, JobError> {
    let progress = job.handle.progress().clone();
    #[cfg(wcmp)]
    {
        assert!(cancel.is_none(), "jobs can't be cancelled on wcmp");
        (job.work)(&progress)
    }
    #[cfg(not(wcmp))]
    {
        #[expect(std_thread, reason = "wasmtime runs on the desktop only")]
        let worker = std::thread::spawn(move || (job.work)(&progress));
        if let Some(after) = cancel {
            std::thread::sleep(after);
            job.handle.cancel();
        }
        worker.join().expect("the job doesn't panic")
    }
}

/// `f`'s result, run on a thread of its own as the app's loader does. On
/// wcmp, on this one: the plugin's formats run where it started there
/// (`side/slots.rs`).
#[cfg_attr(
    not(wcmp),
    expect(std_thread, reason = "wasmtime runs on the desktop only")
)]
fn elsewhere<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    #[cfg(wcmp)]
    return f();
    #[cfg(not(wcmp))]
    std::thread::spawn(f).join().unwrap()
}

/// The selection by GPU filter among `actions`: its shader's first
/// parameter and its label.
fn filter_selection(actions: &[ToolAction]) -> Option<(f32, &str)> {
    actions.iter().find_map(|a| match a {
        ToolAction::Select(SelectionStep {
            shape: SelectionShape::Shader(filter),
            label,
            ..
        }) => Some((filter.params[0][0], label.as_deref()?)),
        _ => None,
    })
}

fn undo(mut history: History, doc: &mut Document) {
    while history.undo(doc) {}
}

/// An empty folder of its own for a test's cache, `name`d after it.
fn cache_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("plugin-cache-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}
