//! The Scene's lighting sections: environment map, sun, relighting, contact
//! shadows and exposure ([`LightingSettings`], which the app renders with),
//! and the Bake Lighting command.
//! They light meshes; splats keep the light they were captured in unless
//! relit, though contact shadows darken them either way.

pub mod bake;
pub mod capture;
pub mod relight;
mod sun;

use std::sync::Arc;

use gw_core::environment::{HdrImage, ToneMapping};
use gw_core::{Document, Edit};
use gw_plugin_api::glam::Mat3;
use gw_plugin_api::{
    Answer, AppliesTo, EditorContext, JobOutcome, JobOutput, LightingSettings, OpenMode, Panel,
    PanelAbout, PanelKind, Request, RequestId, Section, SectionGroup, SectionRow, ViewOutput,
    ViewRequest, egui, gw_core, icons,
};
use gw_plugin_kit::form::{self, CheckboxLook, Draft, Form};
use gw_plugin_kit::widgets::PanelJob;
use gw_plugin_kit::{PerEdit, Slot};

/// The Lighting plugin.
pub struct LightingPlugin;

/// The plugin, as the app registers it: its build script calls
/// `plugin()` of each plugin crate whose feature is on.
pub fn plugin() -> impl gw_plugin_api::Plugin {
    LightingPlugin
}

impl gw_plugin_api::Plugin for LightingPlugin {
    fn id(&self) -> &str {
        "gausswerk.lighting"
    }

    fn name(&self) -> &str {
        "Lighting"
    }

    fn register(&self, registry: &mut gw_plugin_api::Registry) {
        registry.register_panel(EnvironmentSection::default());
        registry.register_panel(SunSection::default());
        registry.register_panel(RelightSection::default());
        registry.register_panel(ContactShadowsSection::default());
        registry.register_panel(ExposureSection::default());
        registry.register_panel(bake::BakeLightingPanel::default());
    }
}

/// Size of each cube face of an environment capture, in pixels.
const FACE_SIZE: u32 = 256;
/// Width of a captured environment.
const IMAGE_WIDTH: u32 = 1024;
/// A captured environment's name.
const CAPTURED: &str = "Captured from the splats";

/// Where the Scene's lighting sections go: among its Appearance sections,
/// numbered in the order the light reaches the picture.
fn scene_section() -> Section {
    Section {
        applies_to: AppliesTo::SCENE,
        ..Section::new(SectionGroup::Appearance)
    }
}

/// A section's change to the lighting: previewed while a widget is held, then
/// one undo step.
#[derive(Default)]
struct LightingEdit {
    /// What the user made of it while no edit could be made (a selection
    /// being worked out): shown until one can.
    waiting: Option<LightingSettings>,
}

impl LightingEdit {
    /// The settings `lines` are written for.
    fn settings(&self, ctx: &EditorContext<'_>) -> LightingSettings {
        let waiting = self.waiting.as_ref();
        waiting.unwrap_or(ctx.document().lighting()).clone()
    }

    /// Shows `lines` for the lighting, and edits the document with what
    /// they changed, as `name`.
    fn show(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &mut EditorContext<'_>,
        name: &str,
        lines: impl Fn(&mut Form, &mut LightingSettings),
    ) {
        let settings = self.settings(ctx);
        let mut draft = Draft::Same;
        form::show(ui, |form| draft = form.draft(&settings, &lines));
        self.settle(ui, ctx, name, draft);
    }

    /// Previews or edits what a form made of [`Self::settings`], once the form
    /// is shown: its last run has the answer.
    fn settle(
        &mut self,
        ui: &egui::Ui,
        ctx: &mut EditorContext<'_>,
        name: &str,
        draft: Draft<LightingSettings>,
    ) {
        let (lighting, done) = match draft {
            Draft::Same => match self.waiting.take() {
                Some(waiting) => (waiting, true),
                None => return,
            },
            Draft::Held(lighting) => (lighting, false),
            Draft::Made(lighting) => (lighting, true),
        };
        if done && ctx.can_edit() {
            self.waiting = None;
            set_lighting(ctx, name, lighting);
            return;
        }
        if done {
            self.waiting = Some(lighting.clone());
            // Nothing else may draw the frame the edit is made in.
            ui.ctx().request_repaint();
        }
        ctx.preview(Edit::SetLighting { lighting });
    }
}

/// Edits the document's lighting to `lighting`, one undo step.
fn set_lighting(ctx: &mut EditorContext<'_>, name: &str, lighting: LightingSettings) {
    ctx.edit(name, Edit::SetLighting { lighting });
}

/// Whether `s` differs from what `to_defaults` (a section's) makes of it:
/// whether that section isn't at its defaults.
fn differs(s: &LightingSettings, to_defaults: fn(&mut LightingSettings)) -> bool {
    let mut defaults = s.clone();
    to_defaults(&mut defaults);
    defaults != *s
}

/// Puts a section's settings back at their defaults (`to_defaults`), one
/// undo step named `name`.
fn reset_lighting(ctx: &mut EditorContext<'_>, name: &str, to_defaults: fn(&mut LightingSettings)) {
    let mut settings = ctx.lighting().clone();
    to_defaults(&mut settings);
    set_lighting(ctx, name, settings);
}

/// The Environment section's settings at their defaults.
fn environment_defaults(s: &mut LightingSettings) {
    let d = LightingSettings::default();
    s.environment_intensity = d.environment_intensity;
    s.environment_rotation = d.environment_rotation;
    s.show_environment = d.show_environment;
    s.background_blur = d.background_blur;
}

/// The Sun section's settings at their defaults, the sun off.
fn sun_defaults(s: &mut LightingSettings) {
    let d = LightingSettings::default();
    s.sun = d.sun;
    s.sun_azimuth = d.sun_azimuth;
    s.sun_elevation = d.sun_elevation;
    s.sun_intensity = d.sun_intensity;
    s.sun_color = d.sun_color;
    s.shadows = d.shadows;
}

/// The Relight section's settings at their defaults, relighting off.
fn relight_defaults(s: &mut LightingSettings) {
    let d = LightingSettings::default();
    s.relight = d.relight;
    s.sky_occlusion = d.sky_occlusion;
}

/// The Contact Shadows section's settings at their defaults, off.
fn contact_defaults(s: &mut LightingSettings) {
    let d = LightingSettings::default();
    s.contact_shadows = d.contact_shadows;
    s.contact_strength = d.contact_strength;
    s.contact_reach = d.contact_reach;
}

/// The Exposure section's settings at their defaults.
fn exposure_defaults(s: &mut LightingSettings) {
    let d = LightingSettings::default();
    s.exposure = d.exposure;
    s.tone_mapping = d.tone_mapping;
    s.exposure_splats = d.exposure_splats;
}

/// A row's toggle of one of the lighting's switches: `on` picks it from
/// the settings; a click flips it, one undo step named for `what`. Marked
/// while it isn't at its default.
fn toggle(
    ui: &mut egui::Ui,
    ctx: &mut EditorContext<'_>,
    (icon, label, hint): (&'static str, &str, &str),
    what: &str,
    on: fn(&mut LightingSettings) -> &mut bool,
) {
    let lighting = ctx.document().lighting().clone();
    let default = *on(&mut LightingSettings::default());
    form::show(ui, |form| {
        let mut settings = lighting.clone();
        let flipped = form
            .checkbox(label, (on(&mut settings), default))
            .look(CheckboxLook::Toggle(icon))
            .hint(hint)
            .changed();
        if flipped {
            let verb = if *on(&mut settings) { "On" } else { "Off" };
            set_lighting(ctx, &format!("Turn {what} {verb}"), settings);
        }
    });
}

/// The environment map: loaded, captured from the splats or the default
/// sky, and how it lights and shows.
#[derive(Default)]
pub struct EnvironmentSection {
    /// Capturing an environment from the splats.
    capture: PanelJob,
    /// The last environment captured and the one it was captured over
    /// (`None`: the default sky). Set from the UI thread only (a job's
    /// `hand_back`), which reads it too, so the lock is never contended.
    captured: Slot<Captured>,
    /// The capture whose end is waited for, to light the scene with it.
    capturing: Option<RequestId>,
    edit: LightingEdit,
}

/// An environment captured from the splats, and the one under it.
struct Captured {
    image: Arc<HdrImage>,
    base: Option<Arc<HdrImage>>,
}

impl Panel for EnvironmentSection {
    fn about(&self) -> PanelAbout<'_> {
        PanelAbout {
            kind: PanelKind::Section(scene_section()),
            icon: icons::GLOBE_HEMISPHERE_WEST,
            description: "The sky and surroundings that light the meshes: an HDRI, the splats or \
                          the default sky.",
            keywords: &["sky", "hdri", "background", "lighting", "capture"],
            order: 0,
            ..PanelAbout::new("environment", "Environment")
        }
    }

    fn row(&self, ctx: &EditorContext<'_>) -> SectionRow {
        SectionRow {
            // The environment's name.
            summary: Some(
                ctx.environment()
                    .map_or("Default sky", |e| e.name.as_str())
                    .to_owned(),
            ),
            edited: ctx.environment().is_some() || differs(ctx.lighting(), environment_defaults),
            resettable: true,
        }
    }

    /// The default sky, and its settings at their defaults.
    fn reset(&mut self, ctx: &mut EditorContext<'_>) {
        let mut lighting = ctx.lighting().clone();
        environment_defaults(&mut lighting);
        let mut edits = vec![Edit::SetLighting { lighting }];
        if ctx.environment().is_some() {
            edits.push(Edit::SetEnvironment { environment: None });
        }
        ctx.edit("Reset Environment", Edit::Batch(edits));
    }

    fn answered(&mut self, id: RequestId, answer: Answer, ctx: &mut EditorContext<'_>) {
        if self.capturing != Some(id) {
            return;
        }
        self.capturing = None;
        if !matches!(answer.job(), Some(JobOutcome::Done(_))) {
            return;
        }
        if let Some(image) = self.captured.with(|c| c.map(|c| Arc::clone(&c.image))) {
            // The capture is stored the scene's way round.
            let lighting = LightingSettings {
                environment_rotation: 0.0,
                ..ctx.document().lighting().clone()
            };
            let edits = vec![
                Edit::SetEnvironment {
                    environment: Some(image),
                },
                Edit::SetLighting { lighting },
            ];
            ctx.edit("Light with Captured Environment", Edit::Batch(edits));
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, ctx: &mut EditorContext<'_>) {
        // A job's progress is the top bar's.
        let capturing = self.capture.poll();
        let settings = self.edit.settings(ctx);
        let mut draft = Draft::Same;
        form::show(ui, |form| {
            self.source_lines(form, ctx, capturing);
            draft = form.draft(&settings, environment_lines);
        });
        self.edit.settle(ui, ctx, "Change Environment", draft);
    }
}

/// The sun: its direction, strength and color, and its hard shadows. Its
/// handle in the viewport is the sun on a dome around the orbit point.
#[derive(Default)]
pub struct SunSection {
    handle: sun::SunHandle,
    edit: LightingEdit,
}

impl Panel for SunSection {
    fn about(&self) -> PanelAbout<'_> {
        PanelAbout {
            kind: PanelKind::Section(scene_section()),
            icon: icons::SUN,
            description: "The sun's direction, strength and color, and its shadows.",
            keywords: &["light", "shadows", "azimuth", "elevation", "lighting"],
            order: 10,
            ..PanelAbout::new("sun", "Sun")
        }
    }

    fn row(&self, ctx: &EditorContext<'_>) -> SectionRow {
        let s = ctx.lighting();
        SectionRow {
            // How high it stands, while it shines. Adding 0 turns a -0 (from
            // rounding a little under the horizon) into 0.
            summary: s
                .sun
                .then(|| format!("{:.0}° up", s.sun_elevation.round() + 0.0)),
            edited: differs(s, sun_defaults),
            resettable: true,
        }
    }

    fn reset(&mut self, ctx: &mut EditorContext<'_>) {
        reset_lighting(ctx, "Reset Sun", sun_defaults);
    }

    fn row_ui(&mut self, ui: &mut egui::Ui, ctx: &mut EditorContext<'_>) {
        let hint = "The sun lights the meshes, and relit splats";
        toggle(ui, ctx, (icons::SUN, "Sun", hint), "Sun", |s| &mut s.sun);
    }

    fn ui(&mut self, ui: &mut egui::Ui, ctx: &mut EditorContext<'_>) {
        let environment = ctx.environment();
        self.edit.show(ui, ctx, "Change Sun", |form, settings| {
            sun_lines(form, environment, settings);
        });
    }

    fn handles(&mut self, ctx: &mut gw_plugin_api::ToolContext<'_>) -> bool {
        self.handle.update(ctx)
    }
}

/// Relighting the splats.
#[derive(Default)]
pub struct RelightSection {
    warnings: RelightWarnings,
    edit: LightingEdit,
}

impl Panel for RelightSection {
    fn about(&self) -> PanelAbout<'_> {
        PanelAbout {
            kind: PanelKind::Section(scene_section()),
            icon: icons::SPARKLE,
            description: "Splats follow the environment and the sun, like the meshes.",
            help: "Lights splats by the environment and the sun, as the meshes are, instead \
                  of keeping the light they were captured in. Bake Lighting then keeps the \
                  result in their colors.",
            keywords: &["relight", "splats", "sky occlusion", "lighting"],
            order: 20,
            ..PanelAbout::new("relight", "Relight")
        }
    }

    fn row(&self, ctx: &EditorContext<'_>) -> SectionRow {
        SectionRow {
            edited: differs(ctx.lighting(), relight_defaults),
            resettable: true,
            ..SectionRow::default()
        }
    }

    fn reset(&mut self, ctx: &mut EditorContext<'_>) {
        reset_lighting(ctx, "Reset Relight", relight_defaults);
    }

    fn row_ui(&mut self, ui: &mut egui::Ui, ctx: &mut EditorContext<'_>) {
        let toggled = (icons::SPARKLE, "Relight splats", RELIGHT);
        toggle(ui, ctx, toggled, "Relighting", |s| &mut s.relight);
    }

    fn ui(&mut self, ui: &mut egui::Ui, ctx: &mut EditorContext<'_>) {
        let warnings = if ctx.lighting().relight {
            self.warnings.get(ctx.document())
        } else {
            &[]
        };
        self.edit
            .show(ui, ctx, "Change Relighting", |form, settings| {
                relight_lines(form, settings, warnings);
            });
    }
}

/// What relighting does, for its toggle and its section.
const RELIGHT: &str = "Splats follow the environment and the sun, like the meshes: each \
                       splat's color is scaled by the light a surface facing its flat side gets \
                       now, over the light it got from an overcast sky when captured. Layers \
                       can opt out (their Light section: Relit).";

/// Contact shadows between meshes and splats.
#[derive(Default)]
pub struct ContactShadowsSection {
    edit: LightingEdit,
}

/// What contact shadows are, for their toggle and their section.
const CONTACT: &str = "Soft shadows from the sky between meshes and splats, so meshes sit in a \
                       captured scene: meshes darken the splats under and around them, and \
                       splats and meshes darken meshes. Splats don't darken each other, as the \
                       capture already has that, unless they're in a layer that was added or \
                       moved: turn off Part of the capture in its Light section. Best with \
                       splats captured under an overcast sky.";

impl Panel for ContactShadowsSection {
    fn about(&self) -> PanelAbout<'_> {
        PanelAbout {
            kind: PanelKind::Section(scene_section()),
            icon: icons::CIRCLE_HALF,
            description: "Soft shadows from the sky between meshes and splats.",
            keywords: &["ambient occlusion", "ao", "shadows", "lighting"],
            order: 30,
            ..PanelAbout::new("contact-shadows", "Contact Shadows")
        }
    }

    fn row(&self, ctx: &EditorContext<'_>) -> SectionRow {
        SectionRow {
            edited: differs(ctx.lighting(), contact_defaults),
            resettable: true,
            ..SectionRow::default()
        }
    }

    fn reset(&mut self, ctx: &mut EditorContext<'_>) {
        reset_lighting(ctx, "Reset Contact Shadows", contact_defaults);
    }

    fn row_ui(&mut self, ui: &mut egui::Ui, ctx: &mut EditorContext<'_>) {
        let toggled = (icons::CIRCLE_HALF, "Contact shadows", CONTACT);
        toggle(ui, ctx, toggled, "Contact Shadows", |s| {
            &mut s.contact_shadows
        });
    }

    fn ui(&mut self, ui: &mut egui::Ui, ctx: &mut EditorContext<'_>) {
        self.edit
            .show(ui, ctx, "Change Contact Shadows", contact_shadows_lines);
    }
}

/// Exposure and tone mapping.
#[derive(Default)]
pub struct ExposureSection {
    edit: LightingEdit,
}

impl Panel for ExposureSection {
    fn about(&self) -> PanelAbout<'_> {
        PanelAbout {
            kind: PanelKind::Section(scene_section()),
            icon: icons::APERTURE,
            description: "How bright the lit picture is, and its tone mapping.",
            keywords: &["brightness", "ev", "tone mapping", "output", "lighting"],
            order: 40,
            ..PanelAbout::new("exposure", "Exposure")
        }
    }

    fn row(&self, ctx: &EditorContext<'_>) -> SectionRow {
        SectionRow {
            summary: Some(format!("{:+.1} EV", ctx.lighting().exposure)),
            edited: differs(ctx.lighting(), exposure_defaults),
            resettable: true,
        }
    }

    fn reset(&mut self, ctx: &mut EditorContext<'_>) {
        reset_lighting(ctx, "Reset Exposure", exposure_defaults);
    }

    fn ui(&mut self, ui: &mut egui::Ui, ctx: &mut EditorContext<'_>) {
        self.edit.show(ui, ctx, "Change Exposure", output_lines);
    }
}

impl EnvironmentSection {
    /// Where the environment comes from.
    fn source_lines(&mut self, form: &mut Form, ctx: &mut EditorContext<'_>, capturing: bool) {
        form.wrapped_row(|form| {
            let load = form
                .button("Load HDRI…")
                .hint("An equirectangular .hdr or .exr panorama (also .png/.jpg)");
            if load.clicked() {
                ctx.open_dialog(OpenMode::Environment);
            }
            let loaded = ctx.environment().is_some();
            let default = form
                .button("Default sky")
                .enabled(loaded)
                .hint(match loaded {
                    true => "Go back to the built-in sky.",
                    false => "The default sky is in use.",
                });
            if default.clicked() {
                let environment = None;
                ctx.edit("Use Default Sky", Edit::SetEnvironment { environment });
            }
        });
        if capturing {
            return;
        }
        let has_splats = !ctx.document().splats().is_empty();
        let capture = form.button("Capture from splats").enabled(has_splats).hint(
            match has_splats {
                true => {
                    "Light the meshes with the captured scene itself, as seen from the middle of \
                     the meshes (or the view's target without any). The HDRI or default sky loaded \
                     before shows where there are no splats, usually the sky. Splat layers that \
                     aren't part of the capture (Layers panel) are left out."
                }
                false => "There are no splats to capture.",
            },
        );
        if capture.clicked() {
            self.capture_environment(ctx);
        }
        if !self.capture.status.is_empty() {
            form.note(&self.capture.status);
        }
    }

    /// Captures an environment from the splats, seen from the middle of the
    /// meshes (or the camera's target without any), and lights with it.
    fn capture_environment(&mut self, ctx: &mut EditorContext<'_>) {
        let doc = ctx.document();
        let center = doc
            .mesh_bounds(None)
            .map_or(ctx.camera().target, |(lo, hi)| (lo + hi) * 0.5);
        // What shows where the splats don't: the environment the last
        // capture was made over if it's still in use, else the one in use.
        let base = {
            self.captured
                .with(|captured| match (ctx.environment(), captured) {
                    (Some(env), Some(last)) if Arc::ptr_eq(env, &last.image) => last.base.clone(),
                    (env, _) => env.cloned(),
                })
        };
        let to_y_up = Mat3::from_quat(ctx.camera().up_frame.inverse());
        let base_rotation =
            Mat3::from_rotation_y(-ctx.lighting().environment_rotation.to_radians()) * to_y_up;
        // Only the captured splat layers: not ones added to the scene.
        let layers = (0..doc.layers().len())
            .filter(|&i| {
                let layer = &doc.layers()[i];
                layer.is_shown() && !layer.is_mesh() && layer.contact_shadows.captured
            })
            .collect();
        let request = ViewRequest {
            layers: Some(layers),
            mip_filter: ctx.view_settings().mip_filter,
            max_sh_degree: ctx.view_settings().max_sh_degree,
            progress_share: 0.8,
            ..ViewRequest::new(capture::face_cameras(center, FACE_SIZE), ViewOutput::Color)
        };
        let slot = self.captured.clone();
        let handle = ctx.run_view_job(
            "Capture Environment",
            request,
            |_, view| view.into_color().expect("views drawn in color"),
            move |faces, progress| {
                progress.check()?;
                let sky = || Arc::new(gw_core::environment::default_sky());
                let under = base.clone().unwrap_or_else(sky);
                // Stored with the scene's up axis as +Y and no turn of its own.
                let image = Arc::new(capture::panorama(
                    &faces,
                    CAPTURED,
                    IMAGE_WIDTH,
                    to_y_up,
                    &under,
                    base_rotation,
                ));
                Ok(JobOutput {
                    message: "Captured the environment from the splats.".into(),
                    ..Default::default()
                }
                .hand_back(move || slot.put(Captured { image, base })))
            },
        );
        // Lit with once it has ended (`answered`).
        let id = RequestId::new();
        ctx.ask(id, Request::JobEnded(handle.clone()));
        self.capturing = Some(id);
        self.capture.start(handle);
    }
}

/// How the environment lights and shows.
fn environment_lines(form: &mut Form, settings: &mut LightingSettings) {
    let d = LightingSettings::default();
    let intensity = (&mut settings.environment_intensity, d.environment_intensity);
    form.slider("Intensity", intensity, 0.0..=4.0);
    let rotation = (&mut settings.environment_rotation, d.environment_rotation);
    form.slider("Rotation", rotation, -180.0..=180.0).unit("°");
    let show = (&mut settings.show_environment, d.show_environment);
    form.checkbox("Show as background", show);
    let blur = (&mut settings.background_blur, d.background_blur);
    let blur = form
        .slider("Blur", blur, 0.0..=1.0)
        .enabled(settings.show_environment);
    if !settings.show_environment {
        blur.hint("Only when shown as background.");
    }
}

fn sun_lines(form: &mut Form, environment: Option<&Arc<HdrImage>>, s: &mut LightingSettings) {
    let d = LightingSettings::default();
    let on = s.sun;
    form.together(|form| {
        if let Some(env) = environment {
            let matched = form
                .button("Match environment")
                .hint("Point the sun at the brightest spot of the environment map.")
                .clicked();
            if matched {
                s.match_sun_to(env);
            }
        }
        let azimuth = (&mut s.sun_azimuth, d.sun_azimuth);
        form.slider("Azimuth", azimuth, -180.0..=180.0).unit("°");
        let elevation = (&mut s.sun_elevation, d.sun_elevation);
        form.slider("Elevation", elevation, -90.0..=90.0).unit("°");
        form.slider(
            "Intensity",
            (&mut s.sun_intensity, d.sun_intensity),
            0.0..=20.0,
        )
        .logarithmic(true);
        form.light_color("Color", (&mut s.sun_color, d.sun_color));
        form.checkbox("Hard shadows", (&mut s.shadows, d.shadows))
            .hint(
                "Meshes cast shadows in the sunlight, and so do splat layers that cast contact \
                 shadows (their Light section: Casts). With relit splats, splats and meshes shade \
                 each other.",
            );
    })
    .enabled(on);
}

/// The Relight section's settings, off while relighting is.
fn relight_lines(form: &mut Form, settings: &mut LightingSettings, warnings: &[RelightWarning]) {
    let on = settings.relight;
    if !on {
        form.note(RELIGHT);
    }
    let d = LightingSettings::default();
    form.together(|form| {
        let occlusion = (&mut settings.sky_occlusion, d.sky_occlusion);
        form.checkbox("Sky occlusion", occlusion).hint(
            "Work out how much of the sky each splat sees (worked out over a few frames after \
             changes), so places that saw little of the captured sky, like under eaves and trees, \
             still get the sun's full light.",
        );
        form.note(
            "Works best on matte surfaces captured under an overcast sky. Reflections and \
             highlights stay where they were captured, and shadows of a sunny capture stay in. If \
             a layer looks too bright or too dark, set its Captured light (in its Light section). \
             Layers block the sun if they cast contact shadows (their Light section: Casts). Bake \
             Lighting, on the commands rail, keeps the result in a layer's colors.",
        );
        for w in warnings {
            form.warning(format!(
                "{}: {:.0} % view-dependent (reflections, shiny surfaces): relit as matte, \
                 highlights stay in place",
                w.layer,
                w.view_dependent * 100.0
            ))
            .hint(
                "Select these splats with Select by Attributes → Shiny to look at them, or turn \
                 Relit off in the layer's Light section.",
            );
        }
    })
    .enabled(on);
}

fn contact_shadows_lines(form: &mut Form, settings: &mut LightingSettings) {
    let on = settings.contact_shadows;
    if !on {
        form.note(CONTACT);
    }
    let d = LightingSettings::default();
    form.together(|form| {
        let strength = (&mut settings.contact_strength, d.contact_strength);
        form.slider("Strength", strength, 0.0..=1.0);
        form.slider(
            "Reach",
            (&mut settings.contact_reach, d.contact_reach),
            0.0..=20.0,
        )
        .unit("×")
        .hint(
            "How far away other things still shade the meshes and added splat layers and the \
             ground around them, in sizes of what they shade. Those that stand apart go by their \
             own size.",
        );
    })
    .enabled(on);
}

fn output_lines(form: &mut Form, settings: &mut LightingSettings) {
    let d = LightingSettings::default();
    form.slider("Exposure", (&mut settings.exposure, d.exposure), -6.0..=6.0)
        .unit(" EV");
    let mappings = ToneMapping::ALL.iter().enumerate();
    let mappings = mappings.map(|(i, mapping)| (i, mapping.label(), ""));
    form.choice(
        "Tone mapping",
        (&mut settings.tone_mapping, d.tone_mapping),
        mappings,
    )
    .hint(
        "For meshes and relit splats; other splats keep the look they were captured with. PBR \
         Neutral leaves all but the brightest colors nearly unchanged, so meshes match unrelit \
         splats best.",
    );
    form.checkbox(
        "Exposure applies to splats too",
        (&mut settings.exposure_splats, d.exposure_splats),
    )
    .hint(
        "Brighten or darken the splats with the meshes, so they keep matching. Splats have nothing \
         above white, so brightening them clips their highlights.",
    );
}

/// A relit splat layer that relighting won't suit well.
struct RelightWarning {
    layer: String,
    /// Share of its opacity in view-dependent splats (0–1).
    view_dependent: f32,
}

/// Measures the relit layers ([`relight`]) again only when the
/// document changes, and only while asked (relighting is on).
#[derive(Default)]
struct RelightWarnings {
    warnings: PerEdit<Vec<RelightWarning>>,
}

impl RelightWarnings {
    fn get(&mut self, doc: &Document) -> &[RelightWarning] {
        self.warnings.get(doc, (), || {
            let reports = crate::relight::layer_reports(doc);
            doc.layers()
                .iter()
                .zip(reports)
                .filter(|(layer, _)| layer.relit)
                .filter_map(|(layer, report)| {
                    let share = report?.view_dependent;
                    (share > crate::relight::WARN_SHARE).then(|| RelightWarning {
                        layer: layer.name.clone(),
                        view_dependent: share,
                    })
                })
                .collect()
        })
    }
}
