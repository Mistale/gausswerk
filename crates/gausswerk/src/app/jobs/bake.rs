//! Mesh bakes: a mesh layer's surface sampled into splats on the GPU, sent
//! in batches and read back frame by frame, then finished by its plugin and
//! refined if it asks.

use eframe::{egui, egui_wgpu};
use gw_core::bake::Placement;
use gw_core::progress::Progress;
use gw_core::{ContactShadowSettings, Document, Edit, Layer, LayerChange, NewLayer, SplatCloud};
use gw_gpu_bake::mesh::{BakeInput, BakeJob, BakeSettings, MeshViews};
use gw_gpu_train::{TrainJob, TrainReport, TrainSettings};
use gw_plugin_api::{BakeFinish, BakeRequest, JobError, JobHandle, JobOutput, Message};
use gw_plugin_kit::widgets::format_count;
use gw_render::scene::light_maps::ShownSplats;
use gw_render::{FrameParams, LayerParams, Lighting, MeshDraw};

use super::Background;
use crate::app::SceneSplats;
use crate::app::frame::MeshCaches;
use crate::app::gpu_sync::layer_params;
use crate::viewport::ViewportResources;

/// Where a bake is.
enum BakePhase {
    /// Placing samples on the mesh, on the CPU.
    Placing(Background<Placement>),
    /// Shading them on the GPU.
    Baking(Box<BakeJob>),
    /// The plugin's [`BakeFinish`] at work on the splats, in the background.
    Finishing(Box<Finishing>),
    /// Training them against the views, on the GPU.
    Refining(Box<Refining>),
}

/// A bake's splats being trained, and what draws the views they're trained
/// against, a step's at a time.
struct Refining {
    job: TrainJob,
    views: MeshViews,
}

/// A bake's splats in the plugin's [`BakeFinish`].
struct Finishing {
    work: Background<Result<SplatCloud, JobError>>,
    /// The finish's own progress, 0 to 1: the job's shows it as the last
    /// part of the bake.
    progress: Progress,
    /// What draws the views of the mesh, for the refine after.
    views: Option<MeshViews>,
}

impl Drop for Finishing {
    fn drop(&mut self) {
        // A cancelled bake is dropped: the finish stops at its next check.
        self.progress.cancel();
    }
}

/// What a bake takes from the open scene: the document, its lighting, and
/// the meshes on the GPU (for the faces left to draw where some are hidden).
pub(crate) struct BakeScene<'a> {
    pub doc: &'a Document,
    pub lighting: Lighting,
    pub meshes: &'a MeshCaches,
}

/// A mesh layer being baked into splats, with what's needed to start the GPU
/// part and to build the edit at the end, taken from the document up front.
pub(super) struct BakeTask {
    phase: BakePhase,
    /// The mesh layer and its index.
    layer: Layer,
    index: usize,
    params: gw_render::LayerParams,
    casters: Vec<MeshDraw>,
    /// The baked layer's own draws, for the finish's views.
    drawn: Vec<MeshDraw>,
    lighting: Lighting,
    /// How the scene's splats are shown, for the light they block.
    splat_frame: FrameParams,
    settings: BakeSettings,
    /// What the plugin does with the splats, taken when it starts.
    finish: Option<BakeFinish>,
    /// The refine's settings, taken from `finish`.
    refine: Option<TrainSettings>,
    /// The number of splats baked, once they are.
    baked: usize,
}

/// The share of a bake's progress that placing samples counts for.
const PLACING: f32 = 0.1;
/// The share that placing and shading count for, when a finish follows,
/// and when a refine follows that.
const SHADED: f32 = 0.6;
const SHADED_BEFORE_REFINE: f32 = 0.15;
/// The share up to the end of the finish, when a refine follows it.
const FINISHED: f32 = 0.35;

impl BakeTask {
    pub(crate) fn new(
        ctx: &egui::Context,
        open: BakeScene<'_>,
        request: &BakeRequest,
        finish: Option<BakeFinish>,
    ) -> Result<Self, String> {
        let BakeScene {
            doc,
            lighting,
            meshes,
        } = open;
        let layer = doc
            .layers()
            .get(request.layer)
            .filter(|l| !l.removed)
            .ok_or("That layer is gone.")?;
        // Hidden faces are neither baked nor drawn: the samples are placed
        // on the faces shown, and the draws name the subsets the viewport
        // draws in their primitives' place. (With none hidden, the scene is
        // cloned, which only clones `Arc`s to its meshes.)
        let scene = doc
            .scene_as_shown(request.layer)
            .ok_or("Only mesh layers can be baked.")?
            .into_owned();
        let mut all = layer_params(doc, &[]);
        // The baked layer casts shadows on itself even while it's hidden.
        all[request.layer].visible = true;
        let draws_of = |index: usize, l: &gw_core::Layer, params: &LayerParams| {
            let mut draws = Vec::new();
            if let Some(s) = l.mesh_scene() {
                gw_render::scene::collect_draws(s, params, &mut draws);
            }
            draws
                .into_iter()
                .filter_map(move |d| meshes.shown_draw(index, d))
        };
        let casters: Vec<MeshDraw> = (doc.layers().iter().zip(&all).enumerate())
            .flat_map(|(i, (l, p))| draws_of(i, l, p))
            .collect();
        let params = all[request.layer].clone();
        let drawn: Vec<MeshDraw> = draws_of(request.layer, layer, &params).collect();
        let spacing = request.spacing;
        let model = params.model;
        let placing = Background::spawn(ctx, move || gw_core::bake::place(&scene, model, spacing));
        Ok(Self {
            phase: BakePhase::Placing(placing),
            layer: layer.clone(),
            index: request.layer,
            params,
            casters,
            drawn,
            lighting,
            splat_frame: FrameParams::still(all, 0, false, false),
            settings: BakeSettings {
                min_roughness: request.min_roughness,
                sky_occlusion: request.sky_occlusion,
                sun_size: request.sun_size,
                style: request.style,
            },
            refine: finish
                .as_ref()
                .and_then(|f| f.refine.as_ref())
                .map(|r| TrainSettings { steps: r.steps }),
            finish,
            baked: 0,
        })
    }

    /// Where the shading ends and the finish ends, in the bake's progress.
    fn shares(&self) -> (f32, f32) {
        let finished = self.finish.is_some() || self.baked > 0;
        match (finished, self.refine.is_some()) {
            (_, true) => (SHADED_BEFORE_REFINE, FINISHED),
            (true, false) => (SHADED, 1.0),
            (false, false) => (1.0, 1.0),
        }
    }

    pub(crate) fn poll(
        &mut self,
        ctx: &egui::Context,
        render_state: Option<&egui_wgpu::RenderState>,
        handle: &JobHandle,
    ) -> Option<Result<JobOutput, JobError>> {
        let result = self.advance(ctx, render_state, handle);
        // `transpose` turns Result<Option<_>> into Option<Result<_>>.
        result.transpose().map(|r| r.map_err(JobError::Failed))
    }

    fn advance(
        &mut self,
        ctx: &egui::Context,
        render_state: Option<&egui_wgpu::RenderState>,
        handle: &JobHandle,
    ) -> Result<Option<JobOutput>, Message> {
        let (shaded, finished) = self.shares();
        if let BakePhase::Finishing(finishing) = &mut self.phase {
            let _ = handle
                .progress()
                .span(shaded, finished)
                .set(finishing.progress.fraction());
            let Some(done) = finishing.work.poll() else {
                return Ok(None);
            };
            let cloud = done?.map_err(|e| match e {
                JobError::Failed(message) => message,
                // Only a cancelled bake cancels the finish, and that isn't
                // polled any more.
                JobError::Cancelled => "Cancelled.".into(),
            })?;
            if cloud.is_empty() {
                return Err("No splats were left to add.".into());
            }
            let views = finishing.views.take();
            let Some(settings) = self.refine else {
                return Ok(Some(self.output(cloud, None)));
            };
            let rs = render_state.ok_or("Refining needs the GPU renderer.")?;
            let views = views.ok_or("The bake drew no views to refine against.")?;
            let job = TrainJob::new(&rs.device, &cloud, views.cameras(), &settings)?;
            self.phase = BakePhase::Refining(Box::new(Refining { job, views }));
            return Ok(None);
        }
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
            baker,
            ..
        } = res;
        if let BakePhase::Refining(refining) = &mut self.phase {
            let Refining { job, views } = &mut **refining;
            // The views are drawn by the renderer that baked them, as the
            // steps need them.
            let done = job.step(&rs.device, &rs.queue, &mut views.with(scene))?;
            let Some(gw_gpu_train::Trained { cloud, report, .. }) = done else {
                let _ = handle.progress().span(finished, 1.0).set(job.fraction());
                return Ok(None);
            };
            if cloud.is_empty() {
                return Err("No splats were left to add.".into());
            }
            return Ok(Some(self.output(cloud, Some(report))));
        }
        match &mut self.phase {
            // A scene just opened is still on its way to the GPU.
            BakePhase::Placing(_) if splats.as_ref().is_some_and(|s| !s.is_whole()) => Ok(None),
            BakePhase::Placing(placing) => {
                let Some(placement) = placing.poll() else {
                    return Ok(None);
                };
                let placement = placement?;
                if placement.samples.is_empty() {
                    return Err("Nothing to bake: the layer shows no surfaces.".into());
                }
                let _ = handle.progress().set(PLACING);
                let views = self
                    .finish
                    .as_ref()
                    .and_then(|f| f.refine.as_ref())
                    .map_or(&[][..], |r| &r.cameras);
                let job = baker.start(
                    &rs.device,
                    &rs.queue,
                    scene,
                    BakeInput {
                        placement,
                        layer: &self.params,
                        shadow_casters: &self.casters,
                        lighting: &self.lighting,
                        settings: &self.settings,
                        views,
                        drawn: &self.drawn,
                        splats: splats.as_mut().and_then(SceneSplats::whole).map(|splats| {
                            ShownSplats {
                                renderer: splat_renderer,
                                splats,
                                frame: &self.splat_frame,
                            }
                        }),
                    },
                );
                self.phase = BakePhase::Baking(Box::new(job));
                Ok(None)
            }
            BakePhase::Baking(job) => {
                let Some(baked) = job.step(&rs.device, &rs.queue, scene)? else {
                    let _ = handle.progress().span(PLACING, shaded).set(job.fraction());
                    return Ok(None);
                };
                if baked.cloud.is_empty() {
                    return Err("The bake made no splats (are the materials cut out?).".into());
                }
                self.baked = baked.cloud.len();
                match self.finish.take() {
                    Some(BakeFinish { then, .. }) => {
                        let progress = Progress::default();
                        let report = progress.clone();
                        let cloud = baked.cloud;
                        let work = Background::spawn(ctx, move || then(cloud, &report));
                        self.phase = BakePhase::Finishing(Box::new(Finishing {
                            work,
                            progress,
                            views: baked.views,
                        }));
                        Ok(None)
                    }
                    None => Ok(Some(self.output(baked.cloud, None))),
                }
            }
            BakePhase::Finishing(_) | BakePhase::Refining(_) => unreachable!("handled above"),
        }
    }

    /// The edit: a new splat layer, the mesh layer hidden, with what the
    /// refine made of it if there was one.
    fn output(&self, cloud: SplatCloud, refined: Option<TrainReport>) -> JobOutput {
        let layer = &self.layer;
        let merged = Some(self.baked)
            .filter(|&n| n != 0 && n != cloud.len())
            .map_or(String::new(), |n| format!(", from {}", format_count(n)));
        let refined = refined
            .filter(|r| r.held_out > 0 && r.before.is_finite() && r.after.is_finite())
            .map_or(String::new(), |r| {
                format!(
                    " Refined: {:.1} → {:.1} dB on views it wasn't trained on.",
                    r.before, r.after
                )
            });
        let message = format!(
            "Baked “{}” into {} splats{merged}.{refined}",
            layer.name,
            format_count(cloud.len())
        );
        let edit = Edit::Batch(vec![
            Edit::ChangeLayer {
                layer: self.index,
                change: LayerChange::Visible(false),
            },
            Edit::AddLayer {
                name: format!("{} splats", layer.name),
                content: NewLayer::Splats(cloud),
                settings: vec![
                    // Lit by the scene's lights already.
                    LayerChange::Relit(false),
                    LayerChange::LightBaked(true),
                    // Added to the capture, as the mesh is: it keeps shading
                    // the captured splats around it.
                    LayerChange::ContactShadows(ContactShadowSettings {
                        captured: false,
                        ..layer.contact_shadows
                    }),
                ],
                select: false,
            },
        ]);
        JobOutput {
            message,
            ..JobOutput::edit("Convert to Splats", edit)
        }
    }
}
