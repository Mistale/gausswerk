//! The Bake Lighting command: keeps the relit look of the active splat layer
//! in its splats' colors, for other splat viewers and for export. The app
//! shades the splats on the GPU ([`BakeLightRequest`]).

use gw_plugin_api::{
    BakeLightRequest, CommandAction, EditorContext, Panel, PanelAbout, PanelKind, Role, egui, icons,
};
use gw_plugin_kit::widgets::PanelJob;
use gw_plugin_kit::{active_splat_layer, form};

/// Baking the relit look of the active layer into its splats.
#[derive(Default)]
pub struct BakeLightingPanel {
    job: PanelJob,
}

impl Panel for BakeLightingPanel {
    fn about(&self) -> PanelAbout<'_> {
        PanelAbout {
            kind: PanelKind::Command(Role::Color),
            icon: icons::OVEN,
            description: "Keeps a layer's relit look in its splats' colors.",
            help: "Bakes the active splat layer's relit look (the Scene's Relight) into its \
                  splats' colors, so it looks the same in other splat viewers and in what \
                  you export.",
            keywords: &["relight", "light", "sun", "shadows", "lighting", "export"],
            order: 10,
            ..PanelAbout::new("bake-lighting", "Bake Lighting")
        }
    }

    fn action(&self, ctx: &EditorContext<'_>) -> Option<CommandAction> {
        let layer = active_splat_layer(ctx).map(|index| &ctx.document().layers()[index]);
        let why_not = ctx
            .why_no_job()
            .or(self
                .job
                .is_running()
                .then(|| "Baking. Wait for it to finish.".into()))
            .or_else(|| match layer {
                None => Some("Pick a splat layer.".into()),
                Some(_) if !ctx.lighting().relight => {
                    Some("Turn on Relight splats in the Scene's Relight section first.".into())
                }
                Some(layer) if !layer.relit => {
                    Some("Turn on Relit in the layer's Light section first.".into())
                }
                // The maps the bake shades with hold the shown layers only.
                Some(layer) if !layer.is_shown() => Some("Show the layer first.".into()),
                Some(_) => None,
            });
        Some(CommandAction {
            hint: "Waits for sky occlusion and contact shadows to be worked out, then shades \
                   every splat of the active layer from all around and fits its colors."
                .into(),
            why_not,
            outcome: layer.map_or(String::new(), |layer| {
                format!("“{}”, colors as relit now", layer.name)
            }),
            ..CommandAction::new("Bake lighting")
        })
    }

    fn run_action(&mut self, ctx: &mut EditorContext<'_>) {
        if let Some(layer) = active_splat_layer(ctx) {
            let handle = ctx.bake_light(BakeLightRequest::new(vec![layer]));
            self.job.start(handle);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, ctx: &mut EditorContext<'_>) {
        // Why it can't bake is the button's (`CommandAction::why_not`), what
        // it made the panel's header.
        self.job.poll();
        form::show(ui, |form| {
            form.note(
                "The layer's Light section then has Relit off and Light baked in on, and its \
                 color adjustment is reset, as that's baked in too (opacity stays).",
            );
            if ctx.lighting().relight && !ctx.lighting().sky_occlusion {
                form.warning(
                    "Turn on Sky occlusion (Scene, Relight) for a closer bake: it tells which \
                     side of each splat faces out.",
                );
            }
        });
    }
}
