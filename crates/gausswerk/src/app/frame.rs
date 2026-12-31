//! A frame, from start to end: the phases `GausswerkApp::ui` calls, in the
//! order they're in here.
//!
//! 1. [`receive`](GausswerkApp::receive): what came in since the last frame.
//! 2. [`app_keys`](GausswerkApp::app_keys): the active tool's keys and the
//!    app's own.
//! 3. [`settle`](GausswerkApp::settle): a finished job's edit, then the
//!    counts and the GPU's copy follow the document.
//! 4. [`tell_plugins`](GausswerkApp::tell_plugins): what happened.
//! 5. [`command_keys`](GausswerkApp::command_keys): menu items' shortcuts
//!    and the command palette.
//! 6. [`draw`](GausswerkApp::draw): the panels, the viewport, the windows.
//!    Tools, panels and menu items run here, and ask for what they want done
//!    ([`ToolAction`]s).
//! 7. [`finish_frame`](GausswerkApp::finish_frame): what they asked for is
//!    done, and the viewport's paint is queued with everything the renderer
//!    needs: the selection step, previews, mesh draws and face highlights
//!    (`meshes.rs`), lighting and the GPU requests going out with it.
//!
//! What plugins ask for waits for the last phase, so that one's edit doesn't
//! change the document under the next one drawn. The app's own buttons (Undo,
//! a step of the history) act at once, while drawing: the counts and the
//! GPU's copy follow in the last phase.

use std::sync::Arc;

use eframe::egui;
use glam::Mat4;
use gw_core::mesh::MeshScene;
use gw_core::{Preview, SelectionShape};
use gw_plugin_api::{
    ActiveObject, Answer, Asker, FaceTint, OpenMode, Request, RequestId, SelectionStep, SplatTint,
    ToolAction,
};
use gw_render::SelectionRequest;
use gw_session::framing;

use super::sampling::Wanted;
use super::selecting::masks_faces;
use super::viewport_area::ViewportSlot;
use super::{GausswerkApp, gpu_sync, toasts};
use crate::lighting;
use crate::loader::LoadMode;
use crate::viewport::{self, FrameExtras};
mod meshes;
use self::meshes::ShownParts;
pub(super) use self::meshes::{DrawnParts, MeshCaches};

/// What this frame's actions ask the viewport to show, without changing the
/// document.
#[derive(Default)]
struct Previews {
    /// The selection step for the GPU.
    selection: Option<SelectionRequest>,
    /// What edits not made yet would change.
    shown: Preview,
    /// Mesh layers drawn with another scene, by their index
    /// ([`gw_plugin_api::EditorContext::draw_mesh_as`]).
    meshes: Vec<(usize, MeshScene)>,
    /// Faces marked in a color ([`gw_plugin_api::EditorContext::tint_faces`]).
    face_tints: Vec<Arc<FaceTint>>,
    /// Splats marked ([`gw_plugin_api::EditorContext::tint_splats`]).
    splat_tints: Vec<Arc<SplatTint>>,
}

impl GausswerkApp {
    /// Takes what came in since the last frame: files dropped or loaded, and
    /// what the GPU worked out. First, so the whole frame shows it.
    pub(super) fn receive(&mut self, ctx: &egui::Context) {
        #[cfg(all(feature = "wasm-plugins", target_arch = "wasm32"))]
        self.receive_sandboxed();
        // Before the loader, which takes every file dropped that's left.
        #[cfg(feature = "wasm-plugins")]
        self.install_dropped_plugins(ctx);
        // Dropping files onto an open scene adds them as layers.
        let drop_mode = if self.session.document().is_some() {
            LoadMode::Import
        } else {
            LoadMode::Open
        };
        self.loader.handle_dropped_files(ctx, drop_mode);
        self.receive_files();
        if self.loader.is_loading() {
            // One a frame, which the spinner asks for.
            self.with_viewport(|viewport, rs| viewport.scene.warm_up(&rs.device));
        }
        self.receive_selection();
        self.receive_filter_error();
        self.receive_histograms(ctx);
        self.receive_values(ctx);
        self.receive_pick(ctx.pixels_per_point());
        self.receive_sample();
        // After the pick, which may start it.
        self.animate_focus(ctx);
    }

    /// Acts on the active tool's keys and the app's own (undo, save, tools'
    /// letters). Before [`Self::settle`], so what they change is counted and
    /// on the GPU when the frame is drawn, and before any widget, so that a
    /// key acts once.
    pub(super) fn app_keys(&mut self, ctx: &egui::Context) {
        ctx.input_mut(|i| self.navigation.held_keys.withhold(i));
        if self.keys_free() {
            self.handle_shortcuts(ctx);
        }
        self.update_axes_editing(ctx);
    }

    /// Whether shortcuts work: the unsaved-changes dialog and the command
    /// palette take the keyboard (Escape, Enter).
    fn keys_free(&self) -> bool {
        self.project.unsaved_prompt.is_none() && !self.palette.is_open()
    }

    /// Makes a finished job's edit, then brings what's worked out from the
    /// document (the counts, the GPU's copy) up to date with it.
    pub(super) fn settle(&mut self, ctx: &egui::Context) {
        // After the keys: Undo pressed as a job ends would otherwise undo an
        // edit that was never shown.
        let job_end = self.poll_job(ctx);
        self.answer_ended_jobs();
        self.advance_recipe(ctx);
        #[cfg(target_arch = "wasm32")]
        self.answer_picks();
        self.sync_gpu();
        if self.send_splats(false) || self.session.count_sh_usage() {
            ctx.request_repaint();
        }
        // After the sync, which shows the scene summary when splats change.
        if let Some(end) = job_end {
            self.report_job(end);
        }
    }

    /// Tells plugins what this frame opened or edited so far, before their
    /// tools, panels and menu items run.
    pub(super) fn tell_plugins(&mut self, ctx: &egui::Context) {
        self.deliver_events(ctx);
        for item in self.registry.menu_items_mut() {
            item.refresh();
        }
        self.session.shared.tool_preview = self.tool.next_preview.take();
        let tool = self.tool.active.filter(|_| !self.axes.editing);
        self.session.shared.takes_soft = tool.is_some_and(|i| {
            let options = self.registry.tools_mut()[i].about().shared_options;
            options.soft_selection
        });
    }

    /// Runs the menu items whose shortcuts were pressed, and the command
    /// palette. After [`Self::settle`], as whether an item is enabled goes by
    /// the counts; before the panels, so the keys the palette takes (arrows,
    /// Enter) don't reach them, and what it runs shows this frame.
    pub(super) fn command_keys(&mut self, ctx: &egui::Context) {
        if self.keys_free() {
            self.menu_shortcuts(ctx);
        }
        if self.project.unsaved_prompt.is_none() {
            self.palette_ui(ctx);
        }
    }

    /// Lays out the window: the panels around the viewport, then what floats
    /// over them. What tools, panels and menu items ask for waits in
    /// `frame_actions` for [`Self::finish_frame`].
    pub(super) fn draw(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        // Before any panel, so they draw over it.
        self.viewport
            .reserve_backdrop(ui, self.appearance.theme.floating());
        if self.panels_hidden {
            // The viewport alone, to the window's edges: what floats over it
            // keeps its own gap.
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ui, |ui| self.viewport_ui(ui));
        } else {
            self.panels_ui(ui, ctx);
        }

        self.page_window_ui(ctx);
        self.jobs_tray(ctx);
        let revision = self.session.document().map(|doc| doc.revision());
        let anchor = self.viewport.toasts_anchor(toasts::WIDTH);
        match self.toasts.ui(ctx, anchor, self.viewport.rect, revision) {
            Some(toasts::Clicked::Undo) => self.undo_document(),
            Some(toasts::Clicked::Adjust(id)) => self.show_panel(&id),
            None => {}
        }
        self.controls_window(ctx);
        self.messages_window(ctx);
        self.licenses_window(ctx);
        self.about_window(ctx);
        self.plugins_window(ctx);
        self.preferences_window(ctx);
        #[cfg(feature = "wasm-plugins")]
        self.plugin_rights_ui(ctx);
        self.unsaved_prompt_ui(ctx);
        self.close_after_saves_ui(ctx);
    }

    /// Does what was asked for while drawing, and queues the viewport's
    /// paint.
    pub(super) fn finish_frame(&mut self, ctx: &egui::Context) {
        // After the dialogs, whose answer may be to quit.
        self.check_close(ctx);
        self.update_title(ctx);
        // After everything that runs tools, panels and menu items, so what
        // they asked of their plugins this frame can be finished this frame.
        self.run_frame_hooks(ctx);
        self.act_and_paint(ctx);
        let doc = self.session.document();
        for hook in self.registry.frame_hooks_mut() {
            hook.after_frame(ctx, doc);
        }
        if !self.session.events.is_empty() {
            // For the next frame to tell the plugins.
            ctx.request_repaint();
        }
        // After everything that edits.
        #[cfg(target_arch = "wasm32")]
        crate::leaving::ask_first(
            self.session.has_unsaved_changes()
                || !self.loader.saves().is_empty()
                || self.walk.navigating
                || self.navigation.held_keys.any(),
        );
    }

    /// Applies what tools and panels asked for this frame, then queues the
    /// splat rendering into the viewport's reserved slot.
    fn act_and_paint(&mut self, ctx: &egui::Context) {
        let tint_selected = self.axes.editing
            || self
                .tool
                .active
                .is_none_or(|i| self.registry.tools_mut()[i].about().shows_selection);
        let mut previews = self.apply_actions(ctx);
        // After the frame hooks, which do what sandboxed tools answer.
        self.drop_answered_stroke();
        self.sync_gpu();
        self.sync_environment();
        if self.selecting.pending.is_some()
            || self.picking.pending.is_some()
            || self.sampling.is_busy()
        {
            // Keep polling the GPU readback even if the mouse is still.
            ctx.request_repaint();
        }
        // GPU work goes out with the viewport's paint callback, and egui
        // drops a discarded pass's paint (a pass laid out again at once, as
        // when a toast appears): it waits for the next pass, the selection
        // step here and the pick, histograms and values left in their
        // fields. Without that, a stroke whose step was lost would keep the
        // selection busy for good. The step left from before goes first,
        // and one made now waits a pass behind it.
        if ctx.will_discard() {
            if let Some(step) = previews.selection {
                self.selecting.unsent = Some(step);
            }
            self.viewport.slot = None;
            return;
        }
        if let Some(unsent) = self.selecting.unsent.take() {
            self.selecting.unsent = previews.selection.replace(unsent);
        }
        if previews.selection.is_some() || self.picking.request.is_some() {
            // What's under the pointer is to be found among all the splats.
            self.send_splats(true);
        }
        self.start_sample(ctx.pixels_per_point());
        self.paint_viewport(ctx, previews, tint_selected);
    }

    /// Does what tools, panels and menu items asked for this frame, in the
    /// order they asked, and returns what they want previewed.
    fn apply_actions(&mut self, ctx: &egui::Context) -> Previews {
        let tool_name = self.active_tool_name();
        let mut previews = Previews::default();
        let before = self.drawn_state();
        for action in std::mem::take(&mut self.frame_actions) {
            match action {
                ToolAction::Edit(named) => {
                    if self.tool_can_edit() {
                        self.apply_edit(named);
                    } else {
                        self.refused_edit();
                    }
                }
                ToolAction::ReplaceEdit { key, named } => {
                    if self.tool_can_edit() {
                        self.replace_edit(key, named);
                    } else {
                        self.refused_edit();
                    }
                }
                ToolAction::Select(step) => {
                    if let Some(step) = self.select_step(ctx, step, &tool_name, None) {
                        previews.selection = Some(step);
                    }
                }
                ToolAction::Preview(edit) => {
                    if let Some(doc) = self.session.document()
                        && let Err(why) = previews.shown.add(doc, edit)
                    {
                        // Not a warning: a value typed on its way to
                        // another (a scale of 0) comes here each frame.
                        log::debug!("a preview not shown: {why}");
                    }
                }
                ToolAction::DrawMeshAs { layer, scene } => previews.meshes.push((layer, scene)),
                ToolAction::TintFaces(tint) => previews.face_tints.push(tint),
                ToolAction::TintSplats(tint) => previews.splat_tints.push(tint),
                ToolAction::CommitTransform { delta, name } => {
                    previews.shown.motion = None;
                    self.commit_transform(delta, &name);
                }
                ToolAction::SetActiveLayer(layer) => {
                    self.set_active_layer(layer);
                }
                ToolAction::SetActiveObject(object) => self.set_active_object(object),
                ToolAction::SetLocalAxes(axes) => self.session.set_local_axes(axes),
                ToolAction::BakeMesh(request, finish, handle) => {
                    self.bake_mesh(ctx, &request, finish, handle)
                }
                ToolAction::BakeLight(request, handle) => self.bake_light(&request, handle),
                ToolAction::RequestHistograms(request) => self.readbacks.ask_histograms(request),
                ToolAction::Ask { asker, id, request } => {
                    if let Some(step) = self.ask(ctx, asker, id, request, &tool_name) {
                        previews.selection = Some(step);
                    }
                }
                ToolAction::SetSplatColors { colors, by } => {
                    self.session.shared.splat_colors_panel = match by {
                        Some(Asker::Panel(i)) if colors.is_some() => Some(i),
                        _ => None,
                    };
                    self.session.shared.splat_colors = colors;
                }
                ToolAction::ShowPanel(id) => self.show_panel(&id),
                ToolAction::OpenDialog(mode) => self.loader.open_dialog(ctx, load_mode(mode)),
                ToolAction::RunFolderJob(job) => self.run_folder_job(ctx, job),
                ToolAction::Say(message) => self.say(message),
                ToolAction::Notify(notice, message) => self.notify(notice, message),
                ToolAction::SetTool(id) => self.set_tool_with_id(id.as_deref()),
                ToolAction::MoveCamera(camera_move) => self.move_camera(camera_move),
                ToolAction::CopyText(text) => ctx.copy_text(text),
                ToolAction::RunJob(job) => self.run_job(ctx, job),
                ToolAction::RunViewJob(job) => self.run_view_job(job),
            }
        }
        self.selecting.drop_left_preview();
        // Shown while a section asks for it each frame.
        self.session.shared.lighting_preview = previews.shown.lighting.take();
        self.drop_closed_panels_colors();
        // This pass drew the document and the active object as they were
        // before these actions: shown, a handle let go would jump back to
        // where its drag started for a frame. The next pass draws them as
        // they are now.
        if self.drawn_state() != before {
            ctx.request_discard("an action changed the document");
        }
        previews
    }

    /// What a pass draws from, past the selection: when it changes, what
    /// the pass drew is out of date.
    fn drawn_state(&self) -> (Option<u64>, Option<ActiveObject>) {
        let revision = self.session.document().map(|doc| doc.revision());
        (revision, self.session.shared.active_object)
    }

    /// Starts the work a tool or panel asked for (see
    /// [`gw_plugin_api::EditorContext::ask`]), whose answer goes to it once
    /// it's done. Returns a filter's step for the GPU.
    fn ask(
        &mut self,
        ctx: &egui::Context,
        asker: Asker,
        id: RequestId,
        request: Request,
        tool_name: &Option<String>,
    ) -> Option<SelectionRequest> {
        match request {
            Request::Pick { at } => {
                self.request_tool_pick(at, (asker, id), ctx.pixels_per_point());
                None
            }
            Request::Color { at, radius, lit } => {
                self.sampling.waiting.push_back(Wanted {
                    at,
                    radius,
                    lit,
                    asker,
                    id,
                });
                None
            }
            Request::Hits(filter) => {
                // Filters pick splats wherever they are: whole Gaussian and
                // depth don't matter.
                let step = SelectionStep::new(SelectionShape::Shader(Arc::new(filter)));
                self.select_step(ctx, step, tool_name, Some((asker, id)))
            }
            Request::Values(shader) => {
                let replaced = self.readbacks.ask_values(shader, asker, id);
                if let Some((asker, id)) = replaced {
                    let replaced = Err("Replaced by a newer request.".into());
                    self.answer(asker, id, Answer::Values(replaced));
                }
                None
            }
            Request::JobEnded(handle) => {
                self.jobs.waiting.push((handle, asker, id));
                None
            }
            Request::SaveFile {
                name,
                description,
                extension,
            } => {
                let file = self.file_target(&name, (&description, &extension));
                self.answer(asker, id, Answer::SaveFile(file));
                None
            }
            Request::OpenFiles {
                description,
                extensions,
                several,
            } => {
                let filter = super::pickers::FileFilter {
                    description,
                    extensions,
                    several,
                };
                self.open_files(ctx, (asker, id), &filter);
                None
            }
            Request::OpenFolder { title } => {
                self.open_folder(ctx, (asker, id), &title);
                None
            }
        }
    }

    /// Queues the viewport's drawing into its reserved slot, with this
    /// frame's previews.
    fn paint_viewport(&mut self, ctx: &egui::Context, previews: Previews, tint_selected: bool) {
        let Some(ViewportSlot {
            painter,
            slot,
            rect,
            render_rect,
        }) = self.viewport.slot.take()
        else {
            return;
        };
        let Previews {
            selection,
            shown,
            meshes,
            face_tints,
            splat_tints,
        } = previews;
        let preview = shown.motion.map(|m| m.delta);
        let soft = shown.motion.and_then(|m| self.soft_field(m.soft));
        let Some(doc) = self.session.document() else {
            return;
        };
        let faces_selected = self.session.shared.face_counts.selected > 0;
        let mut parts = Vec::new();
        let moved = self
            .meshes
            .moved_faces(doc, preview, soft.as_ref(), faces_selected);
        if let (Some(moved), Some(delta)) = (moved, preview) {
            parts.push(ShownParts {
                parts: moved,
                delta,
            });
        }
        if let Some(painted) = self.selecting.painted_faces() {
            parts.push(ShownParts {
                parts: painted,
                delta: Mat4::IDENTITY,
            });
        }
        // A layer being previewed with a different node tree (a node
        // dragged) shows that tree, and one drawn as another scene, that:
        // the first here of a layer shows.
        let layers_scenes = shown
            .layers
            .iter()
            .filter_map(|(i, l)| Some((*i, l.mesh_scene()?.clone())));
        let preview_scenes: Vec<_> = meshes.into_iter().rev().chain(layers_scenes).collect();
        self.meshes
            .sync_previews(self.render_state.as_ref(), doc, &preview_scenes, &parts);
        let mut layers = gpu_sync::layer_params(doc, &shown.layers);
        let mut selection_transform = None;
        if let Some(delta) = preview {
            // (Soft selection moves splats near selected faces too.)
            if self.session.shared.counts.selected > 0 || soft.is_some() {
                selection_transform = Some(delta);
            } else if faces_selected {
                // Only the faces move (shown above).
            } else if let Some(active) = layers.get_mut(doc.active_layer()) {
                // Nothing selected: the whole active layer moves.
                active.model = delta * active.model;
            }
        }
        let (mesh_draws, placed) = self.meshes.draws(doc, &layers, &preview_scenes, &parts);
        let masks = masks_faces(self.render_state.as_ref());
        self.meshes.sync_tints(doc, &face_tints, masks);
        let tints = gpu_sync::sync_tints(
            self.render_state.as_ref(),
            doc,
            splat_tints,
            &mut self.synced.tints,
        );
        let face_highlights = self.meshes.highlights(
            self.selecting.pending.as_ref(),
            doc,
            [tint_selected, self.session.shared.view_settings.tint_locked],
            masks,
            &placed,
            &parts,
        );
        let shadow_region = self
            .environment
            .shadow_region
            .get(doc, || framing::scene_sphere(doc, None));
        let settings = self.lighting().clone();
        let added_splats = (self.environment.added_splats).get(doc, &layers, &settings);
        let environment = self.scene_environment().cloned();
        let relight = lighting::relight(
            &settings,
            self.camera.up,
            self.environment.irradiance.get(environment.as_deref()),
            shadow_region,
        );
        // Of all the splats, so they wait until those are on the GPU.
        let (histograms, values) = if self.splats_sent() {
            let histograms = self.readbacks.take_histograms().map(|request| {
                let layer = self.session.document().map(|d| d.active_layer());
                (request, layer.and_then(|l| u16::try_from(l).ok()))
            });
            (histograms, self.readbacks.next_values())
        } else {
            (None, None)
        };
        let extras = FrameExtras {
            selection,
            selection_preview: self
                .selecting
                .pending
                .as_ref()
                .filter(|p| p.tool.is_none() && p.answer_to.is_none())
                .map(|p| p.mode),
            paint_preview: self.selecting.paint(),
            hide_selection: !tint_selected,
            tints,
            selection_color: self.appearance.selection_color(),
            layers,
            ghost_cut: self.ghosted_layer(),
            selection_transform,
            selection_lattice: shown
                .lattice
                .filter(|_| self.session.shared.counts.selected > 0),
            selection_soft: soft.filter(|_| selection_transform.is_some()),
            pick: self.picking.request.take(),
            depth_range: self.shown_depth_range(),
            mesh_draws,
            face_highlights,
            lighting: gw_render::Lighting {
                added_splats,
                splat_shadow_region: shadow_region,
                ..self.viewport_lighting()
            },
            splat_exposure: settings.splat_exposure(),
            relight,
            histograms,
            values,
            splat_colors: self.session.shared.splat_colors.clone(),
            geometry: self.viewport.scene_painter.take(),
        };
        let shape = viewport::viewport_shape(
            ctx,
            rect,
            render_rect,
            &self.camera,
            &self.session.shared.view_settings,
            extras,
        );
        painter.set(slot, shape);
    }
}

impl GausswerkApp {
    /// The layer whose cut splats show as ghosts: the active crop volume's.
    fn ghosted_layer(&self) -> Option<usize> {
        match self.session.active_object() {
            Some(ActiveObject::CropVolume { layer, .. }) => Some(layer),
            _ => None,
        }
        .filter(|_| self.session.shared.view_settings.ghost_cut)
    }

    /// Where a plugin's file goes ([`Request::SaveFile`]): natively where
    /// the user picks (`None` if they cancel), on the web a download.
    fn file_target(
        &mut self,
        name: &str,
        filter: (&str, &str),
    ) -> Option<gw_plugin_api::FileTarget> {
        #[cfg(not(target_arch = "wasm32"))]
        return (self.pickers.save)(name, filter).map(crate::loader::disk_file);
        #[cfg(target_arch = "wasm32")]
        {
            let _ = filter;
            Some(self.loader.download_file(name))
        }
    }

    /// How a view job of the scene as shown
    /// ([`gw_plugin_api::ViewOutput::Shown`]) draws it: lit and exposed as
    /// the viewport draws it now, with the meshes, but without previews,
    /// the selection's tint, picks, plugins' geometry or the grid, and the
    /// background left out if `transparent`; the request's layers, Mip
    /// filter and SH degree (`super::jobs::view_frame`). The cameras are
    /// set per view. The layers and meshes are the viewport's own (when no
    /// preview shows), so the contact shadows and sky light worked out for
    /// it hold for the views too.
    pub(super) fn shown_frames(
        &mut self,
        request: &gw_plugin_api::ViewRequest,
        transparent: bool,
    ) -> (gw_render::FrameParams, gw_render::SceneFrame) {
        let Some(doc) = self.session.document() else {
            let frame = gw_render::FrameParams::still(Vec::new(), 0, false, false);
            let scene = gw_render::SceneFrame {
                view: Mat4::IDENTITY,
                proj: Mat4::IDENTITY,
                viewport_px: [1.0; 2],
                draws: Vec::new(),
                lighting: gw_render::Lighting::default(),
                pick: None,
                highlights: Vec::new(),
                selection_color: gw_render::DEFAULT_SELECTION_COLOR,
                depth_range: None,
                geometry: Default::default(),
                interacting: false,
            };
            return (frame, scene);
        };
        let mut frame = super::jobs::view_frame(doc, request);
        let (draws, _) = self.meshes.draws(doc, &frame.layers, &[], &[]);
        let shadow_region = self
            .environment
            .shadow_region
            .get(doc, || framing::scene_sphere(doc, None));
        let settings = self.lighting().clone();
        let added_splats = (self.environment.added_splats).get(doc, &frame.layers, &settings);
        let environment = self.scene_environment().cloned();
        frame.relight = lighting::relight(
            &settings,
            self.camera.up,
            self.environment.irradiance.get(environment.as_deref()),
            shadow_region,
        );
        frame.exposure = settings.splat_exposure();
        let mut lighting = gw_render::Lighting {
            added_splats,
            splat_shadow_region: shadow_region,
            ..self.viewport_lighting()
        };
        if transparent {
            lighting.background = gw_render::Background::None;
        }
        let scene = gw_render::SceneFrame {
            view: Mat4::IDENTITY,
            proj: Mat4::IDENTITY,
            viewport_px: [1.0; 2],
            draws,
            lighting,
            pick: None,
            highlights: Vec::new(),
            selection_color: gw_render::DEFAULT_SELECTION_COLOR,
            depth_range: None,
            geometry: Default::default(),
            interacting: false,
        };
        frame.mesh_occlusion = scene.is_active();
        (frame, scene)
    }
}

/// What the loader does with the file a plugin's dialog opens.
fn load_mode(mode: OpenMode) -> LoadMode {
    match mode {
        OpenMode::Open => LoadMode::Open,
        OpenMode::Import => LoadMode::Import,
        OpenMode::Environment => LoadMode::Environment,
    }
}
