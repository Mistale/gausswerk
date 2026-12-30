//! The contexts the app hands tools, panels and overlays each frame, and
//! what they ask of it through them: actions, notices, file dialogs.

mod viewport;

use std::sync::Arc;

use glam::{Mat4, Quat, Vec3};
use gw_core::attributes::{HistogramRequest, Histograms};
use gw_core::environment::HdrImage;
use gw_core::faces::FaceCounts;
use gw_core::mesh::MeshScene;
use gw_core::sh_bands::ShUsage;
use gw_core::{
    Document, Edit, Faces, Layer, Named, Preview, SelectionMode, SelectionShape, ShaderColors,
    ShaderFilter, SplatCloud, Splats, StateCounts, TintLook,
};

use self::viewport::NO_SELECTION_COLOR;
pub use self::viewport::{OverlayContext, ToolContext, ViewInfo};
use crate::egui::Color32;
use crate::{
    ActiveObject, Asker, BakeFinish, BakeLightRequest, BakeRequest, CameraFocus, CameraMove,
    FolderJob, Job, JobError, JobHandle, JobOutput, LightingSettings, Message, Progress, Request,
    RequestId, SelectionSettings, SelectionStep, Span, StepKey, StrokeUse, TransformSettings,
    TransformTarget, ViewImage, ViewJob, ViewRequest, ViewSettings, ViewStream, ViewsOnUi,
};

/// What a file dialog opened by [`EditorContext::open_dialog`] does with
/// the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenMode {
    /// Replaces the scene.
    Open,
    /// Adds it to the scene as a layer.
    Import,
    /// Lights the scene with it (an HDRI).
    Environment,
}

/// What a notice ([`EditorContext::notify`]) is about, which sets its icon,
/// color and how long it stays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notice {
    /// Something finished as asked (a save, a job).
    Done,
    /// Worth knowing, nothing went wrong (a job cancelled).
    Info,
    /// It went on, but not all as asked (a color detail left out to fit
    /// the GPU). Stays until closed.
    Warning,
    /// Something failed or couldn't be done. Stays until closed.
    Error,
}

impl Notice {
    pub const ALL: [Notice; 4] = [Self::Done, Self::Info, Self::Warning, Self::Error];
}

/// Faces of meshes to mark in a color ([`EditorContext::tint_faces`]).
#[derive(Clone, Debug, PartialEq)]
pub struct FaceTint {
    /// Sets by name ([`Faces::Selected`], ...) are what they name when it's
    /// drawn.
    pub faces: Faces,
    /// sRGB, 0 to 1.
    pub color: Vec3,
}

impl FaceTint {
    pub fn new(faces: Faces, color: Vec3) -> Self {
        Self { faces, color }
    }
}

/// Splats to mark ([`EditorContext::tint_splats`]).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct SplatTint {
    /// Sets by name ([`Splats::Selected`], ...) are what they name when it's
    /// drawn. Splats the document hasn't are left out.
    pub splats: Splats,
    /// A color, a pattern in one, or both.
    pub look: TintLook,
}

impl SplatTint {
    pub fn new(splats: Splats, look: TintLook) -> Self {
        Self { splats, look }
    }
}

/// What a tool or panel asks the app to do.
pub enum ToolAction {
    /// Apply an edit through the undo history (see [`EditorContext::edit`]).
    Edit(Named),
    /// Apply an edit in place of the last one made with `key` (see
    /// [`EditorContext::replace_edit`]).
    ReplaceEdit {
        key: StepKey,
        named: Named,
    },
    Select(SelectionStep),
    /// Show what this edit would change this frame, without making it
    /// ([`EditorContext::preview`]).
    Preview(Edit),
    /// Draw mesh layer `layer` with `scene` this frame
    /// ([`EditorContext::draw_mesh_as`]).
    DrawMeshAs {
        layer: usize,
        scene: MeshScene,
    },
    /// Mark faces in a color this frame ([`EditorContext::tint_faces`]).
    TintFaces(Arc<FaceTint>),
    /// Mark splats this frame ([`EditorContext::tint_splats`]).
    TintSplats(Arc<SplatTint>),
    /// Apply a world-space transform to the target as one undoable edit.
    CommitTransform {
        delta: Mat4,
        name: String,
    },
    /// Use these as the selection's local axes ([`TransformTarget::orientation`]),
    /// or go back to the ones worked out from its shape (`None`). Not an edit
    /// of the document, so not undoable.
    SetLocalAxes(Option<Quat>),
    /// Make a layer the active one (not an edit, so not undoable).
    SetActiveLayer(usize),
    /// Make this the active object, and its layer the active layer (not an
    /// edit, so not undoable).
    SetActiveObject(ActiveObject),
    /// Bake mesh layer `layer` into splats (a GPU job the app runs), hand
    /// them to the [`BakeFinish`] if there is one, and add them as a new
    /// layer, hiding the mesh layer; one undoable edit. The handle reports
    /// its progress like a [`Job`]'s. The bake is the renderer's, as picking
    /// is: shading points with the scene's lights and fitting their SH run
    /// side by side, as a value per point per direction is too much to hand
    /// back. Its sample placement (`gw_core::bake`) is shared.
    BakeMesh(BakeRequest, Option<BakeFinish>, JobHandle),
    /// Bake the relit look of splat layers into their colors (a GPU job the
    /// app runs once relighting's sky occlusion is worked out), so they look
    /// the same unrelit; then turn their relighting off, mark their light
    /// baked in and reset their color adjustment (baked in too); one
    /// undoable edit. The handle reports its progress like a [`Job`]'s.
    BakeLight(BakeLightRequest, JobHandle),
    /// Run a long edit in the background (see [`Job`]).
    RunJob(Job),
    /// Draw views of the splats, then run a job with them (see
    /// [`EditorContext::run_view_job`]).
    RunViewJob(ViewJob),
    /// Count histograms of the splats' attributes; they arrive in
    /// [`EditorContext::histograms`] a few frames later.
    RequestHistograms(HistogramRequest),
    /// Work out what a tool or panel asked for, and hand it the answer (see
    /// [`EditorContext::ask`]).
    Ask {
        asker: Asker,
        id: RequestId,
        request: Request,
    },
    /// Draw the splats with `colors`, or as they are (`None`); see
    /// [`EditorContext::set_splat_colors`]. `by`: the context's asker,
    /// which tells a panel's colors (gone once it closes) from others'.
    SetSplatColors {
        colors: Option<ShaderColors>,
        by: Option<Asker>,
    },
    /// Open the panel with this id ([`EditorContext::show_panel`]) and bring
    /// it to the front.
    ShowPanel(String),
    /// Show a file dialog and open the file chosen.
    OpenDialog(OpenMode),
    /// Ask for a folder, then run a job on it (see [`FolderJob`]).
    RunFolderJob(FolderJob),
    /// Say a message in passing, in a notice at the viewport's bottom that
    /// the next one replaces ([`EditorContext::say`]).
    Say(String),
    /// Show a notice at the viewport's bottom (a toast).
    Notify(Notice, Message),
    /// Make the tool with this id ([`EditorContext::set_tool`]) the active
    /// one (`None`: no tool), as picking it on the tools rail does.
    SetTool(Option<String>),
    /// Move the camera.
    MoveCamera(CameraMove),
    /// Put this text on the system clipboard.
    CopyText(String),
}

/// What keeps edits from running now. The app fills it in; tools and panels
/// ask [`EditorContext::can_edit`] and [`EditorContext::why_no_edit`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Busy {
    /// A selection is still being worked out or read back from the GPU.
    pub selection: bool,
    /// The name of the background job running, if any.
    pub job: Option<String>,
    /// A project save is writing the document.
    pub saving: bool,
    /// The command with handles whose preview shows (a bent lattice, an
    /// alignment placed), if any: the scene keeps still under it, so
    /// everything but that command waits. The command's own context
    /// doesn't have it.
    pub preview: Option<String>,
}

impl Busy {
    /// Whether nothing keeps edits from running.
    pub fn allows_edits(&self) -> bool {
        !self.selection && self.job.is_none() && !self.saving && self.preview.is_none()
    }

    /// Why edits don't run now (`None` when they do).
    pub fn why_no_edit(&self) -> Option<String> {
        if self.job.is_some() {
            self.why_no_job()
        } else if let Some(command) = &self.preview {
            Some(format!("Apply or cancel {command} first."))
        } else if self.selection {
            Some("Wait for the selection to finish.".into())
        } else if self.saving {
            Some("Wait for the project to be saved.".into())
        } else {
            None
        }
    }

    /// Why no background job can start now: another one runs.
    pub fn why_no_job(&self) -> Option<String> {
        self.job
            .as_ref()
            .map(|job| format!("{job} is running. Wait for it to finish."))
    }
}

/// The editor as seen by tools and panels for one frame.
///
/// Its state is read through methods rather than public fields, so it can be
/// kept differently (counted when asked, say) without breaking plugins.
pub struct EditorContext<'a> {
    document: &'a Document,
    selection: &'a mut SelectionSettings,
    transform: &'a mut TransformSettings,
    view_settings: &'a mut ViewSettings,
    lighting_preview: Option<&'a LightingSettings>,
    target: TransformTarget,
    camera: CameraFocus,
    tool_preview: Option<Mat4>,
    histograms: Option<&'a Histograms>,
    sh_usage: Option<&'a ShUsage>,
    counts: StateCounts,
    face_counts: FaceCounts,
    splat_colors: Option<&'a ShaderColors>,
    pasted: Option<&'a str>,
    active_tool: Option<&'a str>,
    active_object: ActiveObject,
    selection_color: Color32,
    asker: Option<Asker>,
    // Private, so that plugins ask `can_edit()` and can't each work out
    // their own (incomplete) answer from the parts.
    busy: Busy,
    actions: &'a mut Vec<ToolAction>,
}

// The getters that hand out what the context borrows for `'a` return it with
// that lifetime rather than one tied to `&self`: `let doc = ctx.document();`
// then leaves `ctx` free for a `selection_mut()` or an `edit` while `doc`
// is in use.

impl<'a> EditorContext<'a> {
    /// Called by the app, which then lends what else it has with the
    /// `with_*` methods (`with_counts`, `with_histograms` and so on).
    #[expect(
        clippy::too_many_arguments,
        reason = "what the context borrows from the app, field by field; only the app (and tests in its place) calls it"
    )]
    pub fn new(
        document: &'a Document,
        selection: &'a mut SelectionSettings,
        transform: &'a mut TransformSettings,
        view_settings: &'a mut ViewSettings,
        busy: Busy,
        target: TransformTarget,
        camera: CameraFocus,
        actions: &'a mut Vec<ToolAction>,
    ) -> Self {
        Self {
            document,
            selection,
            transform,
            view_settings,
            lighting_preview: None,
            target,
            camera,
            tool_preview: None,
            histograms: None,
            sh_usage: None,
            counts: StateCounts::default(),
            face_counts: FaceCounts::default(),
            splat_colors: None,
            pasted: None,
            active_tool: None,
            active_object: ActiveObject::Layer(document.active_layer()),
            selection_color: NO_SELECTION_COLOR,
            asker: None,
            busy,
            actions,
        }
    }

    // What the app lends besides `new`'s arguments. They take the context by
    // value, so a plugin, which is handed `&mut EditorContext`, can't call
    // them on its own.

    /// For the app: the lighting previewed last frame ([`Self::lighting`]).
    #[must_use]
    pub fn with_lighting_preview(mut self, preview: Option<&'a LightingSettings>) -> Self {
        self.lighting_preview = preview;
        self
    }

    /// For the app: the previewed transform ([`Self::tool_preview`]).
    #[must_use]
    pub fn with_tool_preview(mut self, preview: Option<Mat4>) -> Self {
        self.tool_preview = preview;
        self
    }

    /// For the app: the last histograms ([`Self::histograms`]).
    #[must_use]
    pub fn with_histograms(mut self, histograms: Option<&'a Histograms>) -> Self {
        self.histograms = histograms;
        self
    }

    /// For the app: the SH bands in use ([`Self::sh_usage`]).
    #[must_use]
    pub fn with_sh_usage(mut self, usage: Option<&'a ShUsage>) -> Self {
        self.sh_usage = usage;
        self
    }

    /// For the app: the splat and face counts ([`Self::counts`],
    /// [`Self::face_counts`]).
    #[must_use]
    pub fn with_counts(mut self, counts: StateCounts, face_counts: FaceCounts) -> Self {
        self.counts = counts;
        self.face_counts = face_counts;
        self
    }

    /// For the app: the splats' colors ([`Self::splat_colors`]).
    #[must_use]
    pub fn with_splat_colors(mut self, colors: Option<&'a ShaderColors>) -> Self {
        self.splat_colors = colors;
        self
    }

    /// For the app: the text pasted ([`Self::pasted`]).
    #[must_use]
    pub fn with_pasted(mut self, pasted: Option<&'a str>) -> Self {
        self.pasted = pasted;
        self
    }

    /// For the app: the active tool's id ([`Self::active_tool`]).
    #[must_use]
    pub fn with_active_tool(mut self, id: Option<&'a str>) -> Self {
        self.active_tool = id;
        self
    }

    /// For the app: the active object ([`Self::active_object`]), as it is
    /// in the document.
    #[must_use]
    pub fn with_active_object(mut self, object: ActiveObject) -> Self {
        self.active_object = object.in_document(self.document);
        self
    }

    /// For the app: the selection's color ([`Self::selection_color`]).
    #[must_use]
    pub fn with_selection_color(mut self, color: Color32) -> Self {
        self.selection_color = color;
        self
    }

    /// The document: read it here, change it with [`Self::edit`].
    pub fn document(&self) -> &'a Document {
        self.document
    }

    /// The selection tools' shared options (mode, whole Gaussians, depth).
    pub fn selection(&self) -> &SelectionSettings {
        self.selection
    }

    /// The selection tools' shared options, to change.
    pub fn selection_mut(&mut self) -> &mut SelectionSettings {
        self.selection
    }

    /// The transform tools' shared options (orientation, soft selection, ...).
    pub fn transform(&self) -> &TransformSettings {
        self.transform
    }

    /// The transform tools' shared options, to change.
    pub fn transform_mut(&mut self) -> &mut TransformSettings {
        self.transform
    }

    /// The scene's lights: the document's ([`gw_core::Snapshot::lighting`]),
    /// or while a section drags one of its settings, as it previewed them
    /// last frame ([`Self::preview`]). Change them with an
    /// [`Edit::SetLighting`].
    pub fn lighting(&self) -> &'a LightingSettings {
        self.lighting_preview
            .unwrap_or_else(|| self.document.lighting())
    }

    /// How the viewport shows the scene (View menu).
    pub fn view_settings(&self) -> &ViewSettings {
        self.view_settings
    }

    /// How the viewport shows the scene, to change: changes show from the
    /// next frame.
    pub fn view_settings_mut(&mut self) -> &mut ViewSettings {
        self.view_settings
    }

    /// The color of what's selected or active in the viewport, opaque: the
    /// theme's, or the user's own (Preferences). Draw a selection's shape
    /// and what it picks in it, so they go with the selected splats.
    pub fn selection_color(&self) -> Color32 {
        self.selection_color
    }

    /// The environment map lighting the scene, the document's
    /// ([`gw_core::Snapshot::environment`], changed with
    /// `Edit::SetEnvironment`); `None`: the default sky
    /// (`gw_core::environment::default_sky`).
    pub fn environment(&self) -> Option<&'a Arc<HdrImage>> {
        let document: &'a Document = self.document;
        document.environment()
    }

    /// What transform tools and panels act on.
    pub fn target(&self) -> TransformTarget {
        self.target
    }

    /// Where the camera looks.
    pub fn camera(&self) -> CameraFocus {
        self.camera
    }

    /// The transform a tool (e.g. a gizmo drag) was previewing last frame, so
    /// panels can show it live. `None` when no tool is mid-edit.
    pub fn tool_preview(&self) -> Option<Mat4> {
        self.tool_preview
    }

    /// Layer `index` as previewed so far this frame ([`Self::preview`]), if
    /// anyone has: the active tool runs before [`crate::Panel::handles`], so
    /// handles drawn there follow what the tool is dragging (Move dragging a
    /// crop volume).
    pub fn layer_preview(&self, index: usize) -> Option<Layer> {
        let edits = self.actions.iter().filter_map(|action| match action {
            ToolAction::Preview(edit) => Some(edit.clone()),
            _ => None,
        });
        Preview::of(self.document, edits).layer(index).cloned()
    }

    /// The last histograms counted for anyone's request
    /// ([`Self::request_histograms`]); check their `tag`.
    pub fn histograms(&self) -> Option<&'a Histograms> {
        self.histograms
    }

    /// The SH bands each layer uses, counted in the background.
    pub fn sh_usage(&self) -> Option<&'a ShUsage> {
        self.sh_usage
    }

    /// Selected, hidden, locked and deleted splats (counted once per edit).
    pub fn counts(&self) -> StateCounts {
        self.counts
    }

    /// Selected, hidden and locked mesh faces.
    pub fn face_counts(&self) -> FaceCounts {
        self.face_counts
    }

    /// The colors the splats are drawn with ([`Self::set_splat_colors`]),
    /// whoever set them.
    pub fn splat_colors(&self) -> Option<&'a ShaderColors> {
        self.splat_colors
    }

    /// The text pasted, while a [`crate::MenuItem`] runs for a paste
    /// ([`crate::MenuAbout::clipboard`]); `None` otherwise, as when it's clicked in
    /// the menu. Check it's yours before pasting (it may come from another
    /// program).
    pub fn pasted(&self) -> Option<&'a str> {
        self.pasted
    }

    /// The id of the active tool, if any, as [`Self::set_tool`] takes it.
    pub fn active_tool(&self) -> Option<&'a str> {
        self.active_tool
    }

    /// What the sections adjust: the scene, the active layer, one of its
    /// nodes or crop volumes, or a measurement, saved view or camera path
    /// of the scene ([`Self::set_active_object`]).
    pub fn active_object(&self) -> ActiveObject {
        self.active_object
    }

    /// Whether edits run now: no selection is being worked out, no job runs,
    /// no project is being saved and no other command's preview shows
    /// ([`Busy::preview`]). Edits asked for meanwhile are dropped, and so
    /// are selections: check this before starting one too.
    pub fn can_edit(&self) -> bool {
        self.busy.allows_edits()
    }

    /// Why edits don't run now (`None` when [`Self::can_edit`]), for the
    /// tooltip of a disabled button: see `gw_plugin_kit::widgets::add_unless`.
    pub fn why_no_edit(&self) -> Option<String> {
        self.busy.why_no_edit()
    }

    /// Why no background job can start now: another one runs (`None`: one
    /// can start).
    pub fn why_no_job(&self) -> Option<String> {
        self.busy.why_no_job()
    }

    /// Asks for `edit` as one undo step named `name` ("Crop", "Paste"),
    /// made against the document as it is now. The app applies it once the
    /// frame's plugins have run, in the order edits were asked for, each
    /// seeing what the ones before it changed; if it can't, it says why in
    /// a notice and changes nothing. An edit that would change nothing
    /// adds no undo step.
    pub fn edit(&mut self, name: impl Into<String>, edit: Edit) {
        let named = Named::new(name, edit, self.document);
        self.edit_named(named);
    }

    /// Asks for an edit made earlier, against the document as it was then
    /// (`named.base`): an answer that comes a few frames after it was asked
    /// for, say. Applied as [`Self::edit`]'s are; refused, and said why, if
    /// an undo has since taken away what it names, or it's for another
    /// document.
    pub fn edit_named(&mut self, named: Named) {
        // Another command's preview shows: the edit would change the scene
        // under it.
        if self.busy.preview.is_none() {
            self.actions.push(ToolAction::Edit(named));
        }
    }

    /// Asks for an edit, as [`Self::edit_named`], in place of the last one made
    /// with `key`: if that's the last step made (one undone since doesn't
    /// count, and one redone does), it's undone first, so an edit made again
    /// with other settings stays one undo step. It's made on the document
    /// without the last one, so what it names has to be there without it. If
    /// it can't be made, the last one stays. A selection made on the GPU does
    /// the same with [`SelectionStep::amend`], and the two can share a key.
    pub fn replace_edit(&mut self, key: StepKey, named: Named) {
        if self.busy.preview.is_none() {
            self.actions.push(ToolAction::ReplaceEdit { key, named });
        }
    }

    /// Queues a GPU selection step. At most one is evaluated per frame; later
    /// calls in the same frame replace earlier ones.
    pub fn select(&mut self, step: SelectionStep) {
        self.actions.retain(|a| !matches!(a, ToolAction::Select(_)));
        self.actions.push(ToolAction::Select(step));
    }

    /// Selects the splats `filter` keeps (combined with the selection as
    /// `mode` says), as one undoable edit named `label`. See
    /// [`gw_core::ShaderFilter`] for writing one.
    pub fn select_by_filter(
        &mut self,
        filter: ShaderFilter,
        mode: SelectionMode,
        label: impl Into<String>,
    ) {
        self.select(filter_step(
            filter,
            mode,
            StrokeUse::Select,
            Some(label.into()),
        ));
    }

    /// Asks the app to work out `request` (a pick, a filter's hits, values
    /// per splat): the answer comes to the tool's, panel's or frame hook's
    /// `answered` with `id` a few frames later ([`crate::Tool::answered`],
    /// [`crate::Panel::answered`], [`crate::FrameHook::answered`]). A menu item gets no
    /// answers, so asks nothing: ask from a panel or a frame hook, which
    /// keep what they're waiting for. Within a frame, a later pick replaces
    /// an earlier one.
    pub fn ask(&mut self, id: RequestId, request: Request) {
        let Some(asker) = self.asker else {
            return;
        };
        if matches!(request, Request::Pick { .. }) {
            self.actions.retain(|a| {
                !matches!(a, ToolAction::Ask { asker: by, request: Request::Pick { .. }, .. } if *by == asker)
            });
        }
        self.actions.push(ToolAction::Ask { asker, id, request });
    }

    /// Who gets the answers to what this context asks. Called by the app.
    pub fn set_asker(&mut self, asker: Option<Asker>) {
        self.asker = asker;
    }

    /// Draws the splats with `colors` (see [`gw_core::ShaderColors`]) from
    /// the next frame until they're set again: by anyone, so check
    /// [`EditorContext::splat_colors`] before taking them back. `None`
    /// draws the splats as they are. Only the drawing changes; the colors
    /// aren't saved, and undo doesn't see them. A panel's colors are a
    /// preview: they go once it isn't open ([`OverlayContext::is_open`]),
    /// so set them again when it opens if they're still wanted. A tool's,
    /// a menu item's or a frame hook's stay.
    pub fn set_splat_colors(&mut self, colors: Option<ShaderColors>) {
        self.actions
            .retain(|a| !matches!(a, ToolAction::SetSplatColors { .. }));
        self.actions.push(ToolAction::SetSplatColors {
            colors,
            by: self.asker,
        });
    }

    /// Shows the scene for this frame as `edit` would leave it, without
    /// changing the document: ask at each frame of a drag, then for the
    /// edit itself ([`Self::edit`]) once it ends, one undo step.
    ///
    /// Only edits the renderer can show at once: a move of the target
    /// ([`TransformTarget::moved`]), a bend of the selection
    /// ([`Edit::Deform`]), layers' settings ([`Edit::ChangeLayer`]), the
    /// lighting ([`Edit::SetLighting`]) and batches of them. Any other, or
    /// one that couldn't be made, shows nothing (and the debug log says
    /// why). Previews in one frame add up, as [`gw_core::Preview`] says.
    pub fn preview(&mut self, edit: Edit) {
        self.actions.push(ToolAction::Preview(edit));
    }

    /// Covers the shown faces among `tint`'s in its color for this frame, over
    /// what highlights the selected ones: later tints over earlier ones. Keep
    /// the `Arc` and pass it at each frame: what it marks is worked out
    /// again only for another one, or once the document changes.
    pub fn tint_faces(&mut self, tint: Arc<FaceTint>) {
        self.actions.push(ToolAction::TintFaces(tint));
    }

    /// Marks `tint`'s splats in its look for this frame, over the selection's
    /// highlight: later tints over earlier ones, and a stroke's preview over
    /// them all. Selections are flat colors, so a look with a
    /// [`gw_core::TintPattern`] can't be taken for one. Keep the `Arc` and
    /// pass it at each frame: what it marks is worked out again only for
    /// other tints, or once the document changes. A frame shows 14 looks at
    /// most, and only their patterns where [`Self::set_splat_colors`] covers
    /// the splats' colors.
    pub fn tint_splats(&mut self, tint: Arc<SplatTint>) {
        self.actions.push(ToolAction::TintSplats(tint));
    }

    /// Draws mesh layer `layer` with `scene` in place of its own for this
    /// frame, as Outer Shell shows the faces it would delete from both sides.
    /// Nothing else sees it: what's clicked is the layer's own mesh, and its
    /// selected faces aren't highlighted, so mark faces with
    /// [`Self::tint_faces`] where that will do.
    pub fn draw_mesh_as(&mut self, layer: usize, scene: MeshScene) {
        self.actions.push(ToolAction::DrawMeshAs { layer, scene });
    }

    /// Applies a world-space transform to the target (the selection, or the
    /// whole cloud if nothing is selected).
    pub fn commit_transform(&mut self, delta: Mat4, name: impl Into<String>) {
        if self.busy.preview.is_some() {
            return;
        }
        self.actions.push(ToolAction::CommitTransform {
            delta,
            name: name.into(),
        });
    }

    /// Sets the selection's local axes; `None` goes back to automatic ones.
    pub fn set_local_axes(&mut self, axes: Option<Quat>) {
        self.actions
            .retain(|a| !matches!(a, ToolAction::SetLocalAxes(_)));
        self.actions.push(ToolAction::SetLocalAxes(axes));
    }

    /// Asks for histograms of the attributes of the active layer's splats,
    /// where the selection lies (counted on the GPU); they show up in
    /// [`EditorContext::histograms`] with the request's tag.
    /// The last request in a frame wins; one is counted at a time.
    pub fn request_histograms(&mut self, request: HistogramRequest) {
        self.actions
            .retain(|a| !matches!(a, ToolAction::RequestHistograms(_)));
        self.actions.push(ToolAction::RequestHistograms(request));
    }

    /// Opens the panel `id` (any plugin's), or brings it to the front: its
    /// plugin's id and its own, as "gausswerk.fill/fill". One no panel
    /// has is ignored (and logged).
    pub fn show_panel(&mut self, id: impl Into<String>) {
        self.actions.push(ToolAction::ShowPanel(id.into()));
    }

    /// Shows a file dialog; the file chosen is opened as `mode` says.
    pub fn open_dialog(&mut self, mode: OpenMode) {
        self.actions.push(ToolAction::OpenDialog(mode));
    }

    /// Asks the user for a folder (titled `title`), then runs `work` on it
    /// in the background like [`EditorContext::run_job`]. If no folder is
    /// chosen the job ends cancelled. The web gives no folder's path: there
    /// it fails at once (see [`Request::OpenFolder`] for one to read).
    pub fn run_folder_job(
        &mut self,
        name: impl Into<String>,
        title: impl Into<String>,
        work: impl FnOnce(std::path::PathBuf, &Progress) -> Result<JobOutput, JobError> + Send + 'static,
    ) -> JobHandle {
        let handle = JobHandle::default();
        self.actions.push(ToolAction::RunFolderJob(FolderJob {
            name: name.into(),
            title: title.into(),
            handle: handle.clone(),
            work: Box::new(work),
        }));
        handle
    }

    /// Says `message` in passing, in a notice at the viewport's bottom that
    /// the next one replaces, and that fades out by itself: for what a click
    /// or a command found ("Copied 3 splats"). Saying the same again changes
    /// nothing.
    pub fn say(&mut self, message: impl Into<String>) {
        self.actions.push(ToolAction::Say(message.into()));
    }

    /// Shows `message` as a notice at the viewport's bottom for a few
    /// seconds (a warning or an error until it's closed): for what the
    /// user should see even when looking elsewhere, such as a menu item's
    /// failure. A job's message is shown so already. A [`Message`] can have
    /// details, which a button on the notice shows.
    pub fn notify(&mut self, notice: Notice, message: impl Into<Message>) {
        self.actions
            .push(ToolAction::Notify(notice, message.into()));
    }

    /// Makes the tool `id` (any plugin's) the active one (`None`: no tool) at
    /// the end of the frame, as picking it on the tools rail does: the tool
    /// that was active applies what it had pending and is deactivated. The
    /// id is its plugin's and its own, as "gausswerk.select/box-select";
    /// one no tool has is ignored (and logged).
    pub fn set_tool(&mut self, id: Option<&str>) {
        self.actions
            .push(ToolAction::SetTool(id.map(str::to_owned)));
    }

    /// Moves the camera (at the end of the frame).
    pub fn move_camera(&mut self, camera_move: CameraMove) {
        self.actions.push(ToolAction::MoveCamera(camera_move));
    }

    /// Puts `text` on the system clipboard.
    pub fn copy_text(&mut self, text: impl Into<String>) {
        self.actions.push(ToolAction::CopyText(text.into()));
    }

    /// Makes `layer` the active layer, and the active object.
    pub fn set_active_layer(&mut self, layer: usize) {
        self.actions.push(ToolAction::SetActiveLayer(layer));
    }

    /// Makes `object` the active object, and its layer the active layer.
    pub fn set_active_object(&mut self, object: ActiveObject) {
        self.actions.push(ToolAction::SetActiveObject(object));
    }

    /// Bakes a mesh layer into splats ([`ToolAction::BakeMesh`]); the handle
    /// follows the bake.
    pub fn bake_mesh(&mut self, request: BakeRequest) -> JobHandle {
        let handle = JobHandle::default();
        self.actions
            .push(ToolAction::BakeMesh(request, None, handle.clone()));
        handle
    }

    /// Bakes a mesh layer into splats as [`Self::bake_mesh`] does, then
    /// hands them to `then` in the background ([`BakeFinish`]), which
    /// returns the splats the new layer gets: e.g. fewer, merged ones.
    pub fn bake_mesh_then(
        &mut self,
        request: BakeRequest,
        then: impl FnOnce(SplatCloud, &Progress) -> Result<SplatCloud, JobError> + Send + 'static,
    ) -> JobHandle {
        self.bake_mesh_with(request, BakeFinish::new(then))
    }

    /// Bakes a mesh layer into splats as [`Self::bake_mesh`] does, then
    /// finishes them as `finish` says: its `then`, and its refine if it
    /// has one.
    pub fn bake_mesh_with(&mut self, request: BakeRequest, finish: BakeFinish) -> JobHandle {
        let handle = JobHandle::default();
        self.actions
            .push(ToolAction::BakeMesh(request, Some(finish), handle.clone()));
        handle
    }

    /// Bakes the relit look of splat layers into their colors
    /// ([`ToolAction::BakeLight`]); the handle follows the bake.
    pub fn bake_light(&mut self, request: BakeLightRequest) -> JobHandle {
        let handle = JobHandle::default();
        self.actions
            .push(ToolAction::BakeLight(request, handle.clone()));
        handle
    }

    /// Runs `work` in the background (see [`Job`]): it gets a [`Progress`]
    /// to report to and check for cancellation, and returns the edit to make.
    /// The handle follows the job. If another job is running, this one fails
    /// at once (check [`EditorContext::why_no_job`] first).
    pub fn run_job(
        &mut self,
        name: impl Into<String>,
        work: impl FnOnce(&Progress) -> Result<JobOutput, JobError> + Send + 'static,
    ) -> JobHandle {
        let handle = JobHandle::default();
        self.actions.push(ToolAction::RunJob(Job {
            name: name.into(),
            handle: handle.clone(),
            work: Box::new(work),
        }));
        handle
    }

    /// Like [`EditorContext::run_job`], but the app first draws the splats
    /// (or the scene, [`crate::ViewOutput::Shown`]) from the request's cameras
    /// ([`ViewRequest`]), a few views a frame.
    /// `each` turns each view into what the job keeps, on the UI thread as
    /// the view comes back, so keep it cheap (cut a depth map down, convert
    /// a color view); it lets a job of many views hold less than every full
    /// image at once. `work` then gets what `each` made, in the cameras'
    /// order, in the background like a job's work. Fails at once if a camera
    /// is empty or too large, or if another job runs.
    pub fn run_view_job<T: Send + 'static>(
        &mut self,
        name: impl Into<String>,
        request: ViewRequest,
        each: impl FnMut(usize, ViewImage) -> T + Send + 'static,
        work: impl FnOnce(Vec<T>, Span<'_>) -> Result<JobOutput, JobError> + Send + 'static,
    ) -> JobHandle {
        let handle = JobHandle::default();
        let sink = crate::job::view_sink(request.cameras.len(), each, work);
        self.actions.push(ToolAction::RunViewJob(ViewJob {
            name: name.into(),
            handle: handle.clone(),
            request,
            sink,
        }));
        handle
    }

    /// [`EditorContext::run_view_job`] for views too many to hold at once,
    /// such as a video's frames: `work` gets them one by one, in the
    /// cameras' order, from a [`ViewStream`]. It starts at once, and the views
    /// are drawn as it takes them, a few ahead of it. Its [`Span`] covers what [`ViewRequest::progress_share`] leaves:
    /// give drawing none of it when the work keeps pace with the views.
    pub fn run_view_stream(
        &mut self,
        name: impl Into<String>,
        request: ViewRequest,
        work: impl FnOnce(ViewStream, Span<'_>) -> Result<JobOutput, JobError> + Send + 'static,
    ) -> JobHandle {
        let handle = JobHandle::default();
        let sink = crate::job::stream_sink(request.cameras.len(), work);
        self.actions.push(ToolAction::RunViewJob(ViewJob {
            name: name.into(),
            handle: handle.clone(),
            request,
            sink,
        }));
        handle
    }

    /// [`EditorContext::run_view_job`] for work that must be done on the UI
    /// thread and ends in its own time, such as feeding the browser's video
    /// encoder and waiting for its last frames: `work` gets the views one
    /// by one in the cameras' order, and is polled once a frame after the
    /// last until it ends the job ([`ViewsOnUi`]). Drawing counts for
    /// [`ViewRequest::progress_share`] of the progress, the rest jumps
    /// when it ends: give drawing all of it when the work keeps pace.
    pub fn run_view_job_on_ui(
        &mut self,
        name: impl Into<String>,
        request: ViewRequest,
        work: impl ViewsOnUi,
    ) -> JobHandle {
        let handle = JobHandle::default();
        let sink = crate::job::ui_sink(request.cameras.len(), work);
        self.actions.push(ToolAction::RunViewJob(ViewJob {
            name: name.into(),
            handle: handle.clone(),
            request,
            sink,
        }));
        handle
    }
}

/// A one-step selection by `filter`.
fn filter_step(
    filter: ShaderFilter,
    mode: SelectionMode,
    purpose: StrokeUse,
    label: Option<String>,
) -> SelectionStep {
    // Filters pick splats wherever they are: whole Gaussian and depth
    // don't matter.
    SelectionStep {
        mode,
        purpose,
        label,
        ..SelectionStep::new(SelectionShape::Shader(Arc::new(filter)))
    }
}
