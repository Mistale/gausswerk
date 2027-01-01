//! [`GausswerkApp`]: the editing session (gw-session), the plugins, the
//! renderers, and the frame that lays the panels out around the viewport.
//! Each module below holds one part of it.

mod about;
mod axes_editor;
mod column;
mod command_panel;
mod commands;
#[cfg(test)]
mod conventions;
mod editing;
mod environment;
#[cfg(all(test, feature = "builtin-plugins"))]
mod feature_list;
mod files;
mod folding;
mod frame;
mod gpu_sync;
pub(crate) use gpu_sync::SceneSplats;
mod job_end;
mod jobs;
mod licenses;
mod menu_bar;
mod menus;
mod orientation;
mod palette;
mod persisted;
mod pickers;
mod picking;
pub(crate) mod plugin_commands;
pub(crate) mod plugins;
mod preferences;
mod project;
mod properties;
mod rail;
mod readbacks;
mod recipes;
mod sampling;
#[cfg(feature = "wasm-plugins")]
mod sandboxed;
mod scene;
mod selecting;
mod selection_ui;
mod shortcuts;
mod toasts;
mod tool_commands;
mod tool_keys;
mod toolbar;
mod tools;
#[cfg(feature = "wasm-plugins")]
mod unload;
mod viewport_area;
mod welcome;

use std::collections::{BTreeMap, HashMap};

use eframe::{egui, egui_wgpu};
use glam::Mat4;
use gw_core::DepthLimit;
use gw_plugin_api::{Answer, Asker, CameraMove, Message, Registry, RequestId, ToolAction};
use gw_render::{
    GpuSplats, GridRenderer, OrbitCamera, SceneRenderer, SplatRenderer, ViewportTarget,
};
use gw_session::{Session, framing};

use self::shortcuts::HIDE_PANELS;
use self::toasts::Notice;
use crate::loader::Loader;
use crate::theme::{Appearance, Theme};
use crate::viewport::{Navigation, ViewportResources};
use crate::walk::Walk;

pub(crate) struct GausswerkApp {
    registry: gw_plugin_api::Registry,
    /// What the app keeps about plugins beyond the registry.
    plugins: plugins::PluginState,
    /// `None` if wgpu is unavailable or can't run the splat pipeline (e.g. WebGL).
    render_state: Option<egui_wgpu::RenderState>,
    loader: Loader,
    /// The background job (filling holes, baking a mesh), if one runs.
    jobs: jobs::Jobs,
    /// The recipe running, if one is.
    recipe: Option<recipes::Running>,
    /// The document open, its history, and what happened to it since the
    /// plugins were last told ([`Self::deliver_events`]).
    session: Session,
    camera: OrbitCamera,
    /// Right-drag walking (Tab): its options and its collision grid.
    walk: Walk,
    /// Mouse look smoothing, cursor locking and speed preferences.
    navigation: Navigation,
    /// The environment loaded, one being captured from the splats, and what
    /// relighting with it needs.
    environment: environment::EnvironmentState,
    /// How a file opened as a new scene starts lit.
    new_scene: environment::NewScene,
    appearance: Appearance,
    /// The column beside the viewport.
    column: column::Column,
    /// The files opened lately and the logo, for the welcome screen.
    welcome: welcome::Welcome,
    /// The tool in use, and the ones picked last.
    tool: ToolChoice,
    /// The section open in the context area, per kind of object, and one
    /// asked for.
    open_sections: properties::OpenSections,
    /// The selection stroke being made, and what's kept between strokes.
    selecting: selecting::Selecting,
    /// Histograms and per-splat values plugins asked for, going out to the
    /// GPU or read back.
    readbacks: readbacks::Readbacks,
    /// Finding the surface point at a pixel, for focus or a tool, and the
    /// camera turning to a focused point.
    picking: picking::Picking,
    sampling: sampling::Sampling,
    /// Actions from tools and panels, applied once all panels have been drawn.
    frame_actions: Vec<ToolAction>,
    axes: axes_editor::Axes,
    /// The viewport's rectangle, the press held in it, and where the view
    /// and what plugins draw in the scene go this frame.
    viewport: viewport_area::ViewportArea,
    /// What [`Self::sync_gpu`] last worked out from the document.
    synced: gpu_sync::Synced,
    /// What the GPU's mesh cache and the face highlights were last made
    /// from.
    meshes: frame::MeshCaches,
    /// The scene's file and whether it's saved, and quitting with unsaved
    /// work.
    project: project::ProjectState,
    /// Only the viewport is shown: the top bar and column are hidden (View →
    /// Hide Panels, Ctrl+Space).
    panels_hidden: bool,
    /// Which of the Help menu's windows are open.
    windows: about::HelpWindows,
    /// The command palette (Ctrl+K or Ctrl+Shift+P).
    palette: palette::Palette,
    /// The command or page open in the column's context area.
    command_panel: command_panel::CommandPanel,
    /// Notices at the viewport's corner, and the last thing said.
    toasts: toasts::Toasts,
    /// Asks the user for places in the file system; tests answer
    /// themselves.
    pickers: pickers::Pickers,
}

/// The tool in use, as the app tracks it (plugins see its name,
/// `shared.active_tool`).
#[derive(Default)]
struct ToolChoice {
    /// Index into `registry.tools_mut()`; `None` = plain navigation.
    active: Option<usize>,
    /// For each tool key, the tool picked with it (or otherwise) last.
    last_on_key: HashMap<egui::Key, usize>,
    /// What the active tool previews this frame (`shared.tool_preview`
    /// next frame).
    next_preview: Option<Mat4>,
}

/// Range of the field-of-view setting, in degrees (vertical).
const MIN_FOV_DEGREES: f32 = 10.0;
const MAX_FOV_DEGREES: f32 = 120.0;

impl GausswerkApp {
    /// The app with `registry`'s plugins, and the sandboxed ones it finds.
    pub(crate) fn new(
        cc: &eframe::CreationContext<'_>,
        #[cfg_attr(
            not(all(feature = "wasm-plugins", not(target_arch = "wasm32"))),
            expect(
                unused_mut,
                reason = "only the native app registers sandboxed plugins before it starts"
            )
        )]
        mut registry: Registry,
    ) -> Self {
        // The welcome screen says how to open one.
        let mut status = String::from("No file open.");

        let render_state = cc.wgpu_render_state.clone().filter(|rs| {
            let info = rs.adapter.get_info();
            log::info!("wgpu backend: {:?} on {}", info.backend, info.name);
            let supported = SplatRenderer::is_supported(&rs.device);
            if !supported {
                status = "This GPU backend lacks storage buffers; splats can't be shown. \
                          In a browser, use one with WebGPU support."
                    .into();
            }
            supported
        });
        if let Some(rs) = &render_state {
            // Drawn into a float target, then onto the surface: see
            // `ViewportTarget` for why.
            let format = ViewportTarget::FORMAT;
            let renderer = SplatRenderer::new(&rs.device, format);
            let scene = SceneRenderer::new(&rs.device, &rs.queue, format);
            let grid = GridRenderer::new(&rs.device, format, renderer.occluder_layout());
            let target = ViewportTarget::new(&rs.device, rs.target_format);
            let paints = gw_gpu_paint::PaintPreviews::new(&rs.device, &renderer);
            rs.renderer
                .write()
                .callback_resources
                .insert(ViewportResources {
                    renderer,
                    splats: None,
                    scene,
                    baker: gw_gpu_bake::mesh::Baker::default(),
                    paints,
                    grid,
                    target,
                    ctx: cc.egui_ctx.clone(),
                });
        }

        // Read first: sandboxed plugins start only with the rights the user
        // allowed them.
        let mut saved = persisted::load(cc.storage);
        #[cfg_attr(
            not(all(feature = "wasm-plugins", not(target_arch = "wasm32"))),
            expect(unused_mut, reason = "only native sandboxed plugins add approvals")
        )]
        let mut plugin_approvals = saved
            .as_mut()
            .and_then(|s| s.plugin_approvals.0.take())
            .unwrap_or_default();
        #[cfg(all(feature = "wasm-plugins", not(target_arch = "wasm32")))]
        let sandboxed = sandboxed::SandboxedPlugins::load_from_folder(
            &plugins::built_in_sandboxed(),
            &mut registry,
            &mut plugin_approvals,
        );
        // On the web they're read from storage in the background, and
        // registered as they start.
        #[cfg(all(feature = "wasm-plugins", target_arch = "wasm32"))]
        let sandboxed = sandboxed::SandboxedPlugins::load_from_storage(
            &cc.egui_ctx,
            plugins::built_in_sandboxed(),
        );

        // Not in tests, whose arguments are the test runner's.
        #[cfg_attr(
            any(target_arch = "wasm32", test),
            expect(
                unused_mut,
                reason = "only the native app opens a file named on its command line"
            )
        )]
        let mut loader = Loader::new(registry.file_formats().clone());
        #[cfg(not(any(target_arch = "wasm32", test)))]
        let opening = std::env::args_os().nth(1);
        #[cfg(not(any(target_arch = "wasm32", test)))]
        if let Some(path) = &opening {
            loader.load_path(&cc.egui_ctx, path.into(), crate::loader::LoadMode::Open);
        }

        let mut app = Self {
            registry,
            plugins: plugins::PluginState {
                settings: BTreeMap::new(),
                approvals: plugin_approvals,
                window: plugins::PluginsWindow::default(),
                #[cfg(feature = "wasm-plugins")]
                sandboxed,
            },
            render_state,
            loader,
            jobs: jobs::Jobs::default(),
            recipe: None,
            session: Session::default(),
            camera: OrbitCamera::default(),
            walk: Walk::default(),
            navigation: Navigation::new(cc),
            environment: environment::EnvironmentState::default(),
            new_scene: environment::NewScene::default(),
            appearance: Appearance::default(),
            column: column::Column::default(),
            welcome: welcome::Welcome::default(),
            tool: ToolChoice::default(),
            open_sections: Default::default(),
            selecting: selecting::Selecting::default(),
            readbacks: readbacks::Readbacks::default(),
            picking: picking::Picking::default(),
            sampling: sampling::Sampling::default(),
            frame_actions: Vec::new(),
            axes: axes_editor::Axes::default(),
            viewport: viewport_area::ViewportArea::default(),
            synced: gpu_sync::Synced::default(),
            meshes: frame::MeshCaches::default(),
            project: project::ProjectState::default(),
            windows: about::HelpWindows::default(),
            panels_hidden: false,
            palette: palette::Palette::default(),
            command_panel: command_panel::CommandPanel::default(),
            toasts: toasts::Toasts::new(status),
            pickers: pickers::Pickers::default(),
        };
        if let Some(saved) = saved {
            app.restore(saved);
        }
        // The last session's environment map, unless a file is opening: a
        // project's own map would race it.
        #[cfg(not(any(target_arch = "wasm32", test)))]
        if opening.is_none() {
            app.reload_environment(&cc.egui_ctx);
        }
        app.tool.active = app.rest_tool();
        // Sets the fonts too, the icon font among them.
        app.appearance.apply(&cc.egui_ctx);
        app
    }

    /// Runs `f` on the uploaded splats, if any.
    fn with_gpu_splats<R>(
        &self,
        f: impl FnOnce(&mut GpuSplats, &egui_wgpu::RenderState) -> R,
    ) -> Option<R> {
        self.with_viewport(|viewport, rs| Some(f(viewport.splats.as_mut()?.sent_so_far(), rs)))?
    }

    /// Runs `f` on what the viewport is drawn with, if there's a GPU.
    fn with_viewport<R>(
        &self,
        f: impl FnOnce(&mut ViewportResources, &egui_wgpu::RenderState) -> R,
    ) -> Option<R> {
        let rs = self.render_state.as_ref()?;
        let mut renderer = rs.renderer.write();
        let viewport = renderer.callback_resources.get_mut()?;
        Some(f(viewport, rs))
    }

    /// The top bar, the column and the viewport.
    fn panels_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let mut menu = egui::Panel::top("menu");
        if let Some(frame) = self.appearance.theme.bar_frame(ui.style()) {
            menu = menu.frame(frame);
        }
        menu.show(ui, |ui| self.menu_bar(ui, ctx));

        if self.column_shown() {
            self.column_panel(ui);
        }
        // The rest, up to the column's card: what floats over it keeps
        // `EDGE_MARGIN` from its edges, the same gap as the column's.
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| self.viewport_ui(ui));
    }

    /// The column, at the right. In the Floating theme it's a card a gap
    /// from the window's edge and the bars, over the viewport's backdrop; in
    /// the others it sits against them, a line from the viewport.
    fn column_panel(&mut self, ui: &mut egui::Ui) {
        let gap = if self.appearance.theme.floating() {
            Theme::floating_gap()
        } else {
            0
        };
        egui::Panel::right("column")
            .resizable(true)
            .show_separator_line(!self.appearance.theme.floating())
            .default_size(300.0)
            .size_range(240.0..=640.0)
            .frame(egui::Frame::NONE.inner_margin(egui::Margin {
                top: gap,
                bottom: gap,
                right: gap,
                left: 0,
            }))
            .show(ui, |ui| self.column_ui(ui));
    }

    /// Hides the top bar and column, leaving the viewport (with its rail and
    /// options bar), or shows them again.
    pub(super) fn toggle_panels(&mut self, ctx: &egui::Context) {
        self.panels_hidden ^= true;
        // Say how to get them back (the top bar is gone too), in a toast
        // that goes once they're back.
        let keys = ctx.format_shortcut(&HIDE_PANELS);
        let message = format!("Panels hidden. {keys} shows them again.");
        if self.panels_hidden {
            self.toasts.push(Notice::Info, message);
        } else {
            self.toasts.dismiss(&message);
        }
    }

    /// Shows `message` as a toast, and keeps it as the last thing said.
    /// What a command's run made goes in its panel's header instead.
    pub(super) fn notify(&mut self, notice: Notice, message: impl Into<Message>) {
        self.toast(notice, message);
    }

    /// [`Self::notify`], true if a toast says it (not the header of a
    /// command's panel, [`command_panel::CommandPanel::claim_result`]).
    fn toast(&mut self, notice: Notice, message: impl Into<Message>) -> bool {
        let message = message.into();
        self.toasts.status.clone_from(&message.text);
        if notice == Notice::Done && self.command_panel.claim_result(&self.toasts.status) {
            return false;
        }
        self.toasts.push(notice, message);
        true
    }

    /// Says `message` in passing (a plugin's remark, what a click found),
    /// in the one toast for remarks, and keeps it as the last thing said;
    /// what a command's run made goes in its panel's header instead.
    pub(super) fn say(&mut self, message: impl Into<String>) {
        self.toasts.status = message.into();
        if !self.command_panel.claim_result(&self.toasts.status) {
            self.toasts.remark(self.toasts.status.clone());
        }
    }

    /// Hands `answer` to the tool or panel that asked for it, with an editor
    /// context like a panel's. One for a tool that's no longer active is
    /// dropped ([`gw_plugin_api::Tool::answered`]).
    fn answer(&mut self, asker: Asker, id: RequestId, answer: Answer) {
        let camera = self.camera_focus();
        let busy = self.busy();
        let active = self.tool.active;
        let Some(mut ctx) = self.session.context(busy, camera, &mut self.frame_actions) else {
            return;
        };
        ctx.set_asker(Some(asker));
        match asker {
            Asker::Tool(i) if active == Some(i) => {
                if let Some(tool) = self.registry.tools_mut().get_mut(i) {
                    tool.answered(id, answer, &mut ctx);
                }
            }
            Asker::Tool(_) => {}
            Asker::Panel(i) => {
                if let Some(panel) = self.registry.panels_mut().get_mut(i) {
                    panel.answered(id, answer, &mut ctx);
                }
            }
            Asker::Hook(i) => {
                if let Some(hook) = self.registry.frame_hooks_mut().get_mut(i) {
                    hook.answered(id, answer, &mut ctx);
                }
            }
        }
    }

    /// Calls the plugins' frame hooks with an editor context like a menu
    /// item's, if a document is loaded.
    fn run_frame_hooks(&mut self, ui: &egui::Context) {
        let camera = self.camera_focus();
        let busy = self.busy();
        let Some(mut editor) = self.session.context(busy, camera, &mut self.frame_actions) else {
            return;
        };
        for (i, hook) in self.registry.frame_hooks_mut().iter_mut().enumerate() {
            editor.set_asker(Some(Asker::Hook(i)));
            hook.frame(ui, &mut editor);
        }
    }

    /// Tells every frame hook what happened since the last call
    /// ([`AppEvent`](gw_plugin_api::AppEvent)).
    fn deliver_events(&mut self, ctx: &egui::Context) {
        if self.session.events.is_empty() {
            return;
        }
        let events = std::mem::take(&mut self.session.events);
        for hook in self.registry.frame_hooks_mut() {
            hook.on_events(&events);
        }
        // What they do about them is in the next frame's `frame`s and the
        // `ui`s and `update`s they share state with, which wouldn't come
        // without input otherwise.
        ctx.request_repaint();
    }

    fn frame_scene(&mut self) {
        if let Some(doc) = self.session.document()
            && let Some((center, radius)) = framing::scene_sphere(doc, None)
        {
            self.camera.frame_sphere(center, radius);
        }
    }

    fn move_camera(&mut self, camera_move: CameraMove) {
        match camera_move {
            CameraMove::FrameScene => self.frame_scene(),
            CameraMove::FrameSelection => self.frame_selection(),
            CameraMove::ToggleProjection => self.camera.toggle_projection(),
            CameraMove::Look(side) => self.camera.look_from(orientation::direction(side)),
            CameraMove::Go(pose) => self.camera.set_pose(&pose),
        }
    }

    /// The Range depth limit to show in the viewport: while a selection tool
    /// that would use it is active (not while editing axes).
    fn shown_depth_range(&mut self) -> Option<[f32; 2]> {
        let DepthLimit::Range { near, far } = self.session.shared.selection_settings.depth else {
            return None;
        };
        let i = self.tool.active.filter(|_| !self.axes.editing)?;
        self.registry.tools_mut()[i]
            .about()
            .shared_options
            .depth_limit
            .then_some([near, far])
    }

    /// Mirrors edited document data to the GPU.
    fn sync_gpu(&mut self) {
        self.camera.up = self.up_axis();
        let Some(dirty) = self.session.take_dirty() else {
            return;
        };
        let Some(doc) = self.session.document() else {
            return;
        };
        // Every edit bumps the revision; some (like undoing a paste) change
        // the splat count, or only layers, without marking any splat.
        let edited = self.synced.revision != Some(doc.revision());
        // Edits that only set splats' values (each revision since the last
        // sync bumped the splats' too, and no state, layer or splat came or
        // went: adding a mesh layer bumps both) leave counts and faces as
        // they were. A Paint stroke ends in one: recounting every splat
        // after it would cost as much as the edit.
        let splats = (
            doc.layers().len(),
            doc.splats().len(),
            doc.splats_revision(),
        );
        let values_only = dirty.state.is_empty()
            && self.synced.revision.is_some_and(|r| {
                let (layers, len, set) = self.synced.splats;
                (layers, len) == (splats.0, splats.1)
                    && doc.revision().checked_sub(r) == splats.2.checked_sub(set)
            });
        self.synced.splats = splats;
        if !edited && dirty.state.is_empty() && dirty.splats.is_empty() {
            return;
        }
        self.synced.revision = Some(doc.revision());
        let recount = edited && !values_only;
        if recount {
            self.session.count_states();
        }
        // Borrowed again: counting takes the session whole.
        let Some(doc) = self.session.document() else {
            return;
        };
        if recount {
            // Mesh layers changed maybe: upload new meshes, free unused ones.
            self.meshes.sync_document(self.render_state.as_ref(), doc);
        }
        match gpu_sync::sync(self.render_state.as_ref(), doc, &dirty) {
            Ok(Some(sh_degree)) => {
                self.synced.sh_degree = sh_degree;
                self.synced.summary = gpu_sync::scene_summary(doc, sh_degree);
                self.toasts.status = self.synced.summary.clone();
                self.warn_of_lost_color(sh_degree);
            }
            // The splats on the GPU didn't change, but layers may have (a
            // mesh imported, layers merged): show that, but don't overwrite
            // other messages otherwise.
            Ok(None) if edited => {
                let summary = gpu_sync::scene_summary(doc, self.synced.sh_degree);
                if summary != self.synced.summary {
                    self.toasts.status = summary.clone();
                    self.synced.summary = summary;
                }
            }
            Ok(None) => {}
            Err(e) => self.notify(Notice::Error, e),
        }
    }
}

impl GausswerkApp {
    /// Sends the GPU more of a newly opened scene's splats, or (`all`) those
    /// that are left. Whether there are more to send.
    fn send_splats(&self, all: bool) -> bool {
        self.session
            .document()
            .is_some_and(|doc| gpu_sync::send_splats(self.render_state.as_ref(), doc, all))
    }

    /// Whether the GPU has all of the scene's splats (or there are none).
    fn splats_sent(&self) -> bool {
        self.with_viewport(|viewport, _| viewport.splats.as_ref().is_none_or(SceneSplats::is_whole))
            .unwrap_or(true)
    }
}

fn panel_infos(registry: &mut gw_plugin_api::Registry) -> Vec<column::PanelInfo> {
    let ids: Vec<String> = (0..registry.panels_mut().len())
        .map(|i| registry.panel_id(i))
        .collect();
    (registry.panels_mut().iter().zip(ids))
        .map(|(p, id)| column::PanelInfo {
            id,
            title: p.about().name.to_owned(),
            kind: p.about().kind,
            order: p.about().order,
            icon: p.about().icon.to_owned(),
        })
        .collect()
}

impl eframe::App for GausswerkApp {
    /// The phases of a frame. `app/frame.rs` has each, and why it comes where
    /// it does.
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.session.shared.selection_color = Some(self.appearance.selection_color());
        self.receive(&ctx);
        self.app_keys(&ctx);
        self.settle(&ctx);
        self.tell_plugins(&ctx);
        self.command_keys(&ctx);
        self.draw(ui, &ctx);
        self.finish_frame(&ctx);
    }

    fn raw_input_hook(
        &mut self,
        #[cfg_attr(not(windows), expect(unused_variables, reason = "for the trackpad"))]
        ctx: &egui::Context,
        raw_input: &mut egui::RawInput,
    ) {
        crate::walk::intercept_tab(&mut self.walk, raw_input);
        #[cfg(target_arch = "wasm32")]
        {
            crate::pointer_lock::push_motion(raw_input);
            // Lists and panels scroll as pages do, and a trackpad's two fingers
            // move the camera as far as they go.
            if crate::wheel_momentum::is_over_viewport() && !self.navigation.on_trackpad() {
                crate::viewport::even_out_notches(&mut raw_input.events);
            }
            // Until the viewport says so again: with no scene open, it doesn't.
            crate::wheel_momentum::over_viewport(false);
        }
        #[cfg(windows)]
        {
            crate::wheel_ctrl::restore(raw_input);
            if let Some(trackpad) = &self.navigation.trackpad {
                trackpad.push_events(ctx, raw_input);
            }
        }
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, persisted::STORAGE_KEY, &self.persisted());
    }
}

#[cfg(test)]
mod tests;
