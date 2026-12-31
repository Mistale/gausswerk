//! Baking relit splat layers' light into their colors
//! ([`gw_plugin_api::ToolAction::BakeLight`]): once relighting's sky
//! occlusion and the contact shadows are worked out, the splats are shaded
//! on the GPU a batch a frame ([`LightBakeJob`]), and their new colors made
//! into one edit in the background, with the layers' settings that would
//! light them again.

use eframe::{egui, egui_wgpu};
use gw_core::{ColorAdjust, Document, Edit, LayerChange, SplatValues};
use gw_gpu_bake::light::{LIGHT_BAKED_FLOATS, LightBakeJob};
use gw_plugin_api::{BakeLightRequest, JobError, JobHandle, JobOutput};
use gw_plugin_kit::widgets::format_count;
use gw_render::FrameParams;

use super::Background;
use crate::viewport::ViewportResources;

pub(super) struct LightTask {
    phase: LightPhase,
    /// How the splats are relit, as the viewport relights them.
    frame: FrameParams,
    /// The layers baked, with their names and color adjustments.
    layers: Vec<(usize, String, ColorAdjust)>,
    /// The document's higher SH floats per splat.
    sh_rest_count: usize,
}

enum LightPhase {
    /// Waiting for relighting's sky occlusion and the contact shadows to be
    /// worked out.
    Waiting,
    /// Shading the splats on the GPU.
    Baking(Box<LightBakeJob>),
    /// Making the edit, in the background.
    Building(Background<Result<JobOutput, JobError>>),
}

/// The share of the job's progress that shading counts for.
const SHADED: f32 = 0.9;

impl LightTask {
    /// Bakes `request.layers` of `doc`, relit as `frame` relights them.
    pub(super) fn new(
        doc: &Document,
        request: &BakeLightRequest,
        frame: FrameParams,
    ) -> Result<Self, String> {
        if frame.relight.is_none() {
            return Err("Turn on the Scene's Relight to bake its light.".into());
        }
        let mut layers = Vec::new();
        for &index in &request.layers {
            let layer = doc
                .layers()
                .get(index)
                .filter(|l| !l.removed)
                .ok_or("That layer is gone.")?;
            if layer.is_mesh() || !layer.relit || !layer.is_shown() {
                return Err(format!(
                    "“{}” isn't a shown, relit splat layer: only those can be baked.",
                    layer.name
                ));
            }
            layers.push((index, layer.name.clone(), layer.adjust));
        }
        if layers.is_empty() {
            return Err("There are no relit splat layers to bake.".into());
        }
        Ok(Self {
            phase: LightPhase::Waiting,
            frame,
            layers,
            sh_rest_count: doc.splats().sh_rest_count(),
        })
    }

    pub(super) fn poll(
        &mut self,
        ctx: &egui::Context,
        render_state: Option<&egui_wgpu::RenderState>,
        handle: &JobHandle,
    ) -> Option<Result<JobOutput, JobError>> {
        if let LightPhase::Building(work) = &mut self.phase {
            return work.poll().map(|r| r.unwrap_or_else(|e| Err(e.into())));
        }
        match self.shade(render_state, handle) {
            Ok(None) => None,
            Ok(Some(baked)) => {
                let layers = std::mem::take(&mut self.layers);
                let sh_rest_count = self.sh_rest_count;
                self.phase = LightPhase::Building(Background::spawn(ctx, move || {
                    Ok(light_edit(&baked, sh_rest_count, &layers)?)
                }));
                None
            }
            Err(e) => Some(Err(e.into())),
        }
    }

    /// Starts the GPU part once what shades the splats is worked out, and steps it:
    /// the baked colors once all are back.
    fn shade(
        &mut self,
        render_state: Option<&egui_wgpu::RenderState>,
        handle: &JobHandle,
    ) -> Result<Option<Vec<f32>>, String> {
        let rs = render_state.ok_or("Baking needs the GPU renderer.")?;
        let mut renderer = rs.renderer.write();
        let res = renderer
            .callback_resources
            .get_mut::<ViewportResources>()
            .ok_or("The viewport isn't set up yet.")?;
        let ViewportResources {
            renderer: splat_renderer,
            splats,
            scene,
            ..
        } = res;
        let splats = splats.as_mut().ok_or("There are no splats to bake.")?;
        // A scene just opened is still on its way to the GPU.
        let Some(splats) = splats.whole() else {
            return Ok(None);
        };
        match &mut self.phase {
            LightPhase::Waiting => {
                // The viewport works sky occlusion and contact shadows out a
                // few directions a frame; the bake takes what's there, so it
                // waits for all.
                if scene.sky_light_settled() && scene.splat_contact_shadows_settled() {
                    let layers: Vec<usize> = self.layers.iter().map(|(i, ..)| *i).collect();
                    let job =
                        LightBakeJob::new(&rs.device, splat_renderer, splats, &self.frame, &layers);
                    self.phase = LightPhase::Baking(Box::new(job));
                }
                Ok(None)
            }
            LightPhase::Baking(job) => {
                let baked = job.step(&rs.device, &rs.queue)?;
                let _ = handle.progress().span(0.0, SHADED).set(job.fraction());
                Ok(baked)
            }
            LightPhase::Building(_) => unreachable!("polled in `poll`"),
        }
    }
}

/// The edit: the baked splats' new colors (as many higher SH as the
/// document holds), and each layer's relighting off, its light marked baked
/// in and its color adjustment reset, as those are in the colors now. Its
/// opacity stays: the bake doesn't change the splats' opacity.
fn light_edit(
    baked: &[f32],
    sh_rest_count: usize,
    layers: &[(usize, String, ColorAdjust)],
) -> Result<JobOutput, String> {
    let per_channel = sh_rest_count / 3;
    let mut splats = Vec::new();
    let mut dc = Vec::new();
    let mut rest = Vec::new();
    for (i, b) in baked.as_chunks::<LIGHT_BAKED_FLOATS>().0.iter().enumerate() {
        if b[LIGHT_BAKED_FLOATS - 1] != 1.0 {
            continue;
        }
        splats.push(i as u32);
        dc.push([b[0], b[1], b[2]]);
        // Channel-major, as `SplatCloud::sh_rest` is.
        for c in 0..3 {
            rest.extend((1..=per_channel).map(|k| b[3 * k + c]));
        }
    }
    if splats.is_empty() {
        return Err("Those layers have no splats to bake.".into());
    }
    let count = splats.len();
    let values = SplatValues {
        sh_dc: Some(dc),
        sh_rest: (per_channel > 0).then_some(rest),
        sh_rest_count,
        ..SplatValues::default()
    };
    let mut parts = vec![Edit::RewriteSplats { splats, values }];
    for (layer, _, adjust) in layers {
        let colorless = ColorAdjust {
            opacity: adjust.opacity,
            ..ColorAdjust::IDENTITY
        };
        for change in [
            LayerChange::Relit(false),
            LayerChange::LightBaked(true),
            LayerChange::Adjust(colorless),
        ] {
            parts.push(Edit::ChangeLayer {
                layer: *layer,
                change,
            });
        }
    }
    let names: Vec<_> = layers
        .iter()
        .map(|(_, name, _)| format!("“{name}”"))
        .collect();
    Ok(JobOutput {
        message: format!(
            "Baked the light of {} splats into {}.",
            format_count(count),
            names.join(", ")
        ),
        ..JobOutput::edit("Bake Light", Edit::Batch(parts))
    })
}
