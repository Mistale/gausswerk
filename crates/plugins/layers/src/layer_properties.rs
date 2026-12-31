//! The active layer's sections: Look (its color and opacity) and Light
//! (how it takes part in the Scene's lighting).

use gw_core::{ColorAdjust, ContactShadowSettings, Edit, Layer, LayerChange};
use gw_plugin_api::{
    ActiveObject, EditorContext, Panel, PanelAbout, PanelKind, Section, SectionGroup, SectionRow,
    egui, gw_core, icons,
};
use gw_plugin_kit::form::{self, CheckboxLook, Draft, Form};

use crate::LayersPanel;

/// Shows what a section's widgets made of a setting of layer `layer` while the
/// user is at one, and then makes it an edit named `name`.
fn apply<T>(
    ctx: &mut EditorContext<'_>,
    (layer, name): (usize, &str),
    draft: Draft<T>,
    change: fn(T) -> LayerChange,
) {
    match draft {
        Draft::Same => {}
        Draft::Held(value) => {
            let change = change(value);
            ctx.preview(Edit::ChangeLayer { layer, change });
        }
        Draft::Made(value) => LayersPanel::change_layer(ctx, layer, name, change(value)),
    }
}

/// The Look section: the active layer's hue, saturation, brightness and
/// opacity.
pub(crate) struct LookSection;

impl Panel for LookSection {
    fn about(&self) -> PanelAbout<'_> {
        PanelAbout {
            kind: PanelKind::Section(Section::new(SectionGroup::Appearance)),
            icon: icons::PAINT_BUCKET,
            description: "The active layer's hue, saturation, brightness and opacity.",
            keywords: &["color", "hue", "saturation", "brightness", "opacity"],
            order: 0,
            ..PanelAbout::new("look", "Look")
        }
    }

    fn row(&self, ctx: &EditorContext<'_>) -> SectionRow {
        let doc = ctx.document();
        let layer = doc.layers().get(doc.active_layer());
        SectionRow {
            edited: layer.is_some_and(|layer| layer.adjust != ColorAdjust::IDENTITY),
            resettable: true,
            ..SectionRow::default()
        }
    }

    fn reset(&mut self, ctx: &mut EditorContext<'_>) {
        let index = ctx.document().active_layer();
        let change = LayerChange::Adjust(ColorAdjust::IDENTITY);
        LayersPanel::change_layer(ctx, index, "Reset Look", change);
    }

    fn ui(&mut self, ui: &mut egui::Ui, ctx: &mut EditorContext<'_>) {
        let index = ctx.document().active_layer();
        let adjust = ctx.document().layers()[index].adjust;
        form::show(ui, |form| {
            let draft = form.scope(index, |form| form.draft(&adjust, adjust_lines));
            apply(
                ctx,
                (index, "Adjust Layer Color"),
                draft,
                LayerChange::Adjust,
            );
        });
    }
}

fn adjust_lines(form: &mut Form, adjust: &mut ColorAdjust) {
    let d = ColorAdjust::IDENTITY;
    form.slider("Hue", (&mut adjust.hue_deg, d.hue_deg), -180.0..=180.0)
        .unit("°");
    let saturation = (&mut adjust.saturation, d.saturation);
    form.slider("Saturation", saturation, 0.0..=2.0);
    let brightness = (&mut adjust.brightness, d.brightness);
    form.slider("Brightness", brightness, 0.0..=2.0);
    form.slider("Opacity", (&mut adjust.opacity, d.opacity), 0.0..=1.0);
    // Keep the matrix invertible, so merging layers can be undone.
    adjust.saturation = adjust.saturation.max(0.01);
    adjust.brightness = adjust.brightness.max(0.01);
    adjust.opacity = adjust.opacity.max(0.01);
}

/// The Light section: whether the active layer casts and receives contact
/// shadows and is relit, as icon toggles on its row; in it, the settings
/// that need their explanation at hand.
pub(crate) struct LightSection;

/// What contact shadows are, for the toggles' tooltips.
const CONTACT: &str = "Contact shadows: soft shadows from the sky between meshes and splats \
                       (turned on in the Scene's Contact Shadows).";

impl Panel for LightSection {
    fn about(&self) -> PanelAbout<'_> {
        PanelAbout {
            kind: PanelKind::Section(Section::new(SectionGroup::Appearance)),
            order: 10,
            icon: icons::LIGHTBULB,
            description: "How the active layer takes part in lighting: contact shadows and relighting.",
            keywords: &[
                "shadows",
                "relit",
                "relight",
                "captured light",
                "baked",
                "contact shadows",
            ],
            ..PanelAbout::new("light", "Light")
        }
    }

    fn row(&self, ctx: &EditorContext<'_>) -> SectionRow {
        let doc = ctx.document();
        let edited = doc.layers().get(doc.active_layer()).is_some_and(|layer| {
            // What a new layer starts with.
            let default = Layer::new("");
            layer.contact_shadows != ContactShadowSettings::default()
                || layer.relit != default.relit
                || layer.captured_light != default.captured_light
                || layer.light_baked != default.light_baked
        });
        SectionRow {
            edited,
            resettable: true,
            ..SectionRow::default()
        }
    }

    /// The settings as a new layer has them.
    fn reset(&mut self, ctx: &mut EditorContext<'_>) {
        let layer = ctx.document().active_layer();
        let default = Layer::new("");
        let mut changes = vec![
            LayerChange::ContactShadows(ContactShadowSettings::default()),
            LayerChange::Relit(default.relit),
        ];
        if !ctx.document().layers()[layer].is_mesh() {
            changes.push(LayerChange::CapturedLight(default.captured_light));
            changes.push(LayerChange::LightBaked(default.light_baked));
        }
        let edits = changes
            .into_iter()
            .map(|change| Edit::ChangeLayer { layer, change })
            .collect();
        ctx.edit("Reset Light", Edit::Batch(edits));
    }

    /// Casts, receives and (splats) relit: the settings a glance should
    /// tell, so they're on the row.
    fn row_ui(&mut self, ui: &mut egui::Ui, ctx: &mut EditorContext<'_>) {
        let index = ctx.document().active_layer();
        let layer = &ctx.document().layers()[index];
        let default = Layer::new("");
        form::show(ui, |form| {
            // Right to left: the last one first.
            if !layer.is_mesh() {
                let relit = form.draft(&layer.relit, |form, relit| {
                    form.checkbox("Relit", (relit, default.relit))
                        .look(CheckboxLook::Toggle(icons::SUN))
                        .hint(
                            "Follows the environment and the sun when splats are relit (the \
                             Scene's Relight). Turn it off for splats that aren't lit surfaces, \
                             like a sky, or that already have the scene's light (like a mesh \
                             baked to splats).",
                        );
                });
                apply(ctx, (index, "Relit"), relit, LayerChange::Relit);
            }
            let contact = form.draft(&layer.contact_shadows, |form, contact| {
                let d = default.contact_shadows;
                form.checkbox("Receives shadows", (&mut contact.receives, d.receives))
                    .look(CheckboxLook::Toggle(icons::SQUARE_HALF_BOTTOM))
                    .hint(format!(
                        "{CONTACT}\n\nGets darker where something blocks its sky."
                    ));
                form.checkbox("Casts shadows", (&mut contact.casts, d.casts))
                    .look(CheckboxLook::Toggle(icons::CIRCLE_HALF_TILT))
                    .hint(format!(
                        "{CONTACT}\n\nBlocks the sky for the layers around it. Turning this off \
                         for big or far-away layers (like the rest of a neighborhood) also makes \
                         contact shadows faster, and for meshes keeps the shadow maps sharp."
                    ));
            });
            let named = (index, "Contact Shadow Settings");
            apply(ctx, named, contact, LayerChange::ContactShadows);
        });
    }

    fn ui(&mut self, ui: &mut egui::Ui, ctx: &mut EditorContext<'_>) {
        let index = ctx.document().active_layer();
        let layer = &ctx.document().layers()[index];
        form::show(ui, |form| {
            if layer.is_mesh() {
                form.dim("A mesh casts and receives shadows as set on the row.");
            } else {
                form.scope(index, |form| splat_light(form, ctx, (index, layer)));
            }
            let scene_light = form
                .link(format!("Scene light {}", icons::CARET_RIGHT))
                .hint("The environment, the sun and relighting: the Scene's, for every layer.");
            // The way from a layer's Light to the light itself.
            if scene_light.clicked() {
                ctx.set_active_object(ActiveObject::Scene);
            }
        });
    }
}

/// The settings of splat layer `index` that need their explanation at hand.
fn splat_light(form: &mut Form, ctx: &mut EditorContext<'_>, (index, layer): (usize, &Layer)) {
    let default = Layer::new("");
    let relit = ctx.lighting().relight && layer.relit;
    let light = form.draft(&layer.captured_light, |form, light| {
        form.slider(
            "Captured light",
            (light, default.captured_light),
            0.25..=4.0,
        )
        .logarithmic(true)
        .unit("×")
        .enabled(relit)
        .hint(match relit {
            true => {
                "How bright the sky was when this layer was captured, relative to the \
                     environment map. Raise it if the layer looks too bright relit, lower it if \
                     it looks too dark."
            }
            false => {
                "Only for relit layers: turn on the Scene's Relight, and Relit on this \
                     section's row."
            }
        });
    });
    let named = (index, "Captured Light");
    apply(ctx, named, light, LayerChange::CapturedLight);
    let contact = form.draft(&layer.contact_shadows, |form, contact| {
        let captured = (&mut contact.captured, default.contact_shadows.captured);
        form.checkbox("Part of the capture", captured).hint(
            "Captured together with what's around it, so how those splats shade each other is in \
             their colors already and isn't added again. Turn it off for splats added to the \
             scene (like another scan's) or moved in it (like a car split off): they then shade \
             the captured splats, and are shaded by everything around them. Splats from Mesh \
             turns it off for the layer it makes.",
        );
    });
    let named = (index, "Contact Shadow Settings");
    apply(ctx, named, contact, LayerChange::ContactShadows);
    let baked = form.draft(&layer.light_baked, |form, baked| {
        form.checkbox("Light baked in", (baked, default.light_baked))
            .hint(
                "The scene's light is in the splats' colors already (Splats from Mesh, Bake \
                 Lighting): they're shown as they are, without the exposure and contact shadows \
                 that would light them a second time.",
            );
    });
    let named = (index, "Light Baked In");
    apply(ctx, named, baked, LayerChange::LightBaked);
}
