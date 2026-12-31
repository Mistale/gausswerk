//! The Fill Holes panel: patches holes in a selected, roughly flat surface
//! (see [`fill`]), as a new layer.

pub mod fill;

use gw_core::primitive::SelectionSample;
use gw_core::{Edit, Layer, LayerChange, NewLayer};
use gw_plugin_api::{
    CommandAction, EditorContext, JobOutput, Panel, PanelAbout, PanelKind, Role, egui, gw_core,
};
use gw_plugin_kit::form::{self, Decimals, Form};
use gw_plugin_kit::widgets::PanelJob;

use crate::fill::{FillSettings, FillSource};

/// The Fill Holes plugin.
pub struct FillPlugin;

/// The plugin, as the app registers it: its build script calls
/// `plugin()` of each plugin crate whose feature is on.
pub fn plugin() -> impl gw_plugin_api::Plugin {
    FillPlugin
}

impl gw_plugin_api::Plugin for FillPlugin {
    fn id(&self) -> &str {
        "gausswerk.fill"
    }

    fn name(&self) -> &str {
        "Fill Holes"
    }

    fn register(&self, registry: &mut gw_plugin_api::Registry) {
        registry.register_panel(FillPanel::default());
    }
}

pub struct FillPanel {
    settings: FillSettings,
    /// Set the cell size from the selected splats' size when filling.
    match_cell: bool,
    job: PanelJob,
}

impl Default for FillPanel {
    fn default() -> Self {
        Self {
            settings: FillSettings {
                variation: 0.03,
                ..FillSettings::default()
            },
            match_cell: true,
            job: PanelJob::default(),
        }
    }
}

impl FillPanel {
    /// Gathers the selection here (that needs the document) and fills in a
    /// background job.
    fn fill(&mut self, ctx: &mut EditorContext<'_>) {
        let doc = ctx.document();
        if self.match_cell
            && let Some(sample) = SelectionSample::new(doc, 4096, self.settings.seed)
        {
            self.settings.cell = sample.median_size / self.settings.style.size.max(0.1);
        }
        // The selection's axes: Y is the normal of a flat selection (or the
        // scene's up), which is the direction the surface is a height field in.
        let Some(source) = FillSource::gather(doc, ctx.target().orientation) else {
            return;
        };
        // `FillSettings` is `Copy`, so the job gets its own copy and the
        // panel's settings can change while it runs.
        let settings = self.settings;
        // The selection lies in the active layer.
        let light = light_of(&doc.layers()[doc.active_layer()]);
        self.settings.seed = self.settings.seed.wrapping_add(1);
        let handle = ctx.run_job("Fill Holes", move |progress| {
            let Some(fill) = source.fill(&settings, progress)? else {
                return Err("The selection is too small to fill.".into());
            };
            if fill.holes == 0 {
                return Ok(JobOutput {
                    message: "No holes found. Try a higher threshold or smaller cells.".into(),
                    ..Default::default()
                });
            }
            let message = format!(
                "Filled {} cells ({} × {} grid, cells {:.4} wide).",
                fill.holes, fill.grid[0], fill.grid[1], fill.cell
            );
            let mut layer = vec![LayerChange::Transform(fill.frame)];
            layer.extend(light);
            // Undoing it brings the selection back, to fill again with other
            // settings straight away.
            let edit = Edit::AddLayer {
                name: "Fill".into(),
                content: NewLayer::Splats(fill.splats),
                settings: layer,
                select: false,
            };
            Ok(JobOutput {
                message,
                ..JobOutput::edit("Fill Holes", edit)
            })
        });
        self.job.start(handle);
    }
}

/// How `layer` takes the scene's light, for the patch to be lit as the surface
/// around it is. Its color adjustment is in the patch's colors already
/// ([`FillSource::gather`]).
fn light_of(layer: &Layer) -> [LayerChange; 4] {
    [
        LayerChange::Relit(layer.relit),
        LayerChange::CapturedLight(layer.captured_light),
        LayerChange::LightBaked(layer.light_baked),
        LayerChange::ContactShadows(layer.contact_shadows),
    ]
}

impl Panel for FillPanel {
    fn about(&self) -> PanelAbout<'_> {
        PanelAbout {
            kind: PanelKind::Command(Role::CleanUp),
            icon: gw_plugin_api::icons::BANDAIDS,
            description: "Patches holes in a selected, roughly flat surface.",
            help: "Patches holes in a selected, roughly flat surface, such as a floor or a \
                  wall, as a new layer. Only holes with surface all around them are \
                  filled, unless you choose to fill along the edges too.",
            keywords: &["gaps", "patch", "repair", "inpaint"],
            order: 0,
            ..PanelAbout::new("fill-holes", "Fill Holes")
        }
    }

    /// Suggested for selected splats: the surface it fills.
    fn selection_bar(&self, ctx: &EditorContext<'_>) -> Option<gw_plugin_api::BarButton<'_>> {
        (ctx.target().selected > 0).then(|| gw_plugin_api::BarButton {
            order: 10,
            ..gw_plugin_api::BarButton::new(self.about().icon)
        })
    }

    fn action(&self, ctx: &EditorContext<'_>) -> Option<CommandAction> {
        let why_not = ctx
            .why_no_job()
            .or(self
                .job
                .is_running()
                .then(|| "Filling. Wait for it to finish.".into()))
            .or((ctx.target().selected == 0)
                .then(|| "Select the area around the holes first.".into()));
        Some(CommandAction {
            hint: "Adds splats where the selected surface is see-through, as a new layer. \
                   Undo, change settings and fill again to tweak."
                .into(),
            why_not,
            ..CommandAction::new("Fill holes")
        })
    }

    fn run_action(&mut self, ctx: &mut EditorContext<'_>) {
        self.fill(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _ctx: &mut EditorContext<'_>) {
        // Why it can't fill is the button's (`CommandAction::why_not`), what
        // it made the panel's header.
        self.job.poll();
        form::show(ui, |form| self.lines(form));
    }
}

impl FillPanel {
    fn lines(&mut self, form: &mut Form) {
        let d = Self::default();
        let s = &mut self.settings;
        // The cell size has no default worth going back to (it's the scene's
        // scale); matching it to the splats has.
        let matched = &mut self.match_cell;
        form.labeled_row("Cell size", |form| {
            let speed = f64::from(s.cell * 0.01).max(1e-5);
            form.number("", &mut s.cell)
                .speed(speed)
                .limits(1e-5..=f32::MAX.into())
                .decimals(Decimals::AtMost(5))
                .enabled(!*matched)
                .hint(match *matched {
                    true => "Set by Match splats.",
                    false => "Holes are found on a grid of cells; each gets one splat.",
                });
            form.checkbox("Match splats", (matched, d.match_cell))
                .hint("Set the cell size from the size of the selected splats.");
        });
        let ds = d.settings;
        form.slider("Hole below", (&mut s.threshold, ds.threshold), 0.05..=0.95)
            .hint(
                "Cells less opaque than this (seen straight on) are holes. Raise it to fill thin \
                 spots too.",
            );
        let enclosed = (&mut s.enclosed_only, ds.enclosed_only);
        form.checkbox("Only enclosed holes", enclosed).hint(
            "Leave gaps that reach the edge of the selected area alone; untick to also fill along \
             the edges, e.g. where the scan ends.",
        );
        form.collapsing("Advanced", false, |form| {
            form.slider("Surface depth", (&mut s.band, ds.band), 0.5..=10.0)
                .unit(" cells")
                .hint(
                    "How far splats may lie above or below the surface and still count as part of \
                     it. Floaters further away are ignored.",
                );
            form.splat_style((&mut s.style, ds.style), Some((&mut s.jitter, ds.jitter)));
            form.slider("Variation", (&mut s.variation, ds.variation), 0.0..=0.5)
                .hint("Random brightness changes per splat.");
        });
    }
}
