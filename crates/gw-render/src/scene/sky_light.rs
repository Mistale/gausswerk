//! Sky occlusion of relit splats:
//! how much of the sky each splat sees, and where, so the new light reaches
//! it as the captured light did. A splat under eaves saw half the overcast
//! sky; under a new sky it still sees half, but the sun reaches it fully.
//!
//! The sky is sampled in [`DIRECTIONS`] directions over the upper
//! hemisphere; for each, every shown casting splat and mesh is drawn into a
//! depth map over the scene (`Relight::region`), and the splats add up the
//! directions open past everything (`sky_light.wgsl`). [`BATCH`] directions
//! per frame; the result replaces the shown one when a run is done, and any
//! change to what's drawn starts a new run (none is worked on while it keeps
//! changing or the user is at it: [`SceneFrame::interacting`]).

use glam::{Mat4, Vec3};
use gw_core::mesh::Id;

use super::contact_shadows::hemisphere_direction;
use super::shadows::draw_casters;
use super::sun::{SUN_SLOT, SplatKey};
use super::{SceneFrame, SceneRenderer};
use crate::splat::sky_light::{MAX_BATCH, SkyLightBatch};
use crate::splat::sun::LightView;
use crate::splat::{FrameParams, GpuSplats, OCCLUDER_FORMAT, SkyView, SplatRenderer};

/// Sky directions sampled.
const DIRECTIONS: usize = 64;
/// Directions worked out per frame: a run takes 32 frames rather than
/// [`MAX_BATCH`]'s 16, but each costs half as much.
const BATCH: usize = 2;
const _: () = assert!(BATCH <= MAX_BATCH);
/// Width and height of each direction's map: a texel is 1/512 of the
/// region's radius, fine enough for eaves, trees and walls, which is what
/// sky occlusion is about.
const MAP_SIZE: u32 = 1024;

/// Everything a run's result depends on: when it changes, start over.
#[derive(PartialEq)]
struct SkyLightKey {
    up: Vec3,
    region: (Vec3, f32),
    splats: SplatKey,
    casters: Vec<(Id, Mat4)>,
}

/// The GPU side, made on first use ([`BATCH`] depth maps of [`MAP_SIZE`]²).
struct SkyLightGpu {
    /// A view of each map, to draw into.
    layers: Vec<wgpu::TextureView>,
    /// All of them, to sample.
    array: wgpu::TextureView,
    /// A light matrix per map of a batch (`shadow.wgsl`'s group 0).
    lights: Vec<(wgpu::Buffer, wgpu::BindGroup)>,
    draws: wgpu::Buffer,
    draw_group: wgpu::BindGroup,
}

/// State of the splats' sky occlusion; part of [`SceneRenderer`].
#[derive(Default)]
pub(super) struct SkyLight {
    gpu: Option<SkyLightGpu>,
    key: Option<SkyLightKey>,
    /// The run in progress: its views and how many are done.
    views: Vec<SkyView>,
    done: usize,
    /// The key changed on the last call (as in `contact_shadows.rs`, a batch is
    /// done only when it doesn't change on two in a row).
    moving: bool,
}

impl SceneRenderer {
    /// Whether the relit splats' sky occlusion is worked out for what was
    /// last drawn, or isn't worked out at all: what waits for it to settle asks.
    pub fn sky_light_settled(&self) -> bool {
        let s = &self.relight.sky_light;
        s.key.is_none() || (s.done >= DIRECTIONS && !s.moving)
    }

    /// Works on the relit splats' sky occlusion while
    /// [`crate::Relight::sky_occlusion`] is on (over `Relight::region`): one
    /// batch of directions per call. Call once a frame before
    /// [`SplatRenderer::prepare`]. Returns whether more frames are needed.
    pub fn update_sky_light(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        frame: &SceneFrame,
        splats: Option<(&SplatRenderer, &mut GpuSplats)>,
        splat_frame: &FrameParams,
    ) -> bool {
        let region = splat_frame
            .relight
            .filter(|r| r.sky_occlusion)
            .and_then(|r| r.region);
        let Some((renderer, splats)) = splats else {
            self.relight.sky_light = Default::default();
            return false;
        };
        let Some((center, radius)) = region else {
            renderer.drop_sky_light(device, splats);
            self.relight.sky_light = Default::default();
            return false;
        };
        let radius = radius.max(1e-3);
        let up = (frame.lighting.environment_rotation.transpose() * Vec3::Y).normalize();
        let casters = self.sky_casters(&frame.draws);
        let key = SkyLightKey {
            up,
            region: (center, radius),
            splats: SplatKey::new(splats, splat_frame),
            casters: casters.key.clone(),
        };
        let changed = self.relight.sky_light.key.as_ref() != Some(&key);
        let wait = frame.interacting || (changed && self.relight.sky_light.moving);
        self.relight.sky_light.moving = changed;
        if changed {
            self.relight.sky_light.key = Some(key);
            self.relight.sky_light.views = (0..DIRECTIONS)
                .map(|k| {
                    let dir = hemisphere_direction(k, DIRECTIONS, up);
                    let v = LightView::of_sphere(center, radius, 0.0, dir, MAP_SIZE, k as u32);
                    SkyView {
                        view: v.view,
                        proj: v.proj,
                        dir,
                        far: v.far,
                        texel: 2.0 * radius / MAP_SIZE as f32,
                        seed: k as u32,
                    }
                })
                .collect();
            self.relight.sky_light.done = 0;
        }
        if self.relight.sky_light.done >= DIRECTIONS {
            return false;
        }
        if wait {
            // Changed again soon, most likely: wait for it to stop.
            return true;
        }
        if self.relight.sky_light.gpu.is_none() {
            self.relight.sky_light.gpu = Some(self.sky_light_gpu(device));
        }
        self.list_relight_splats(device, queue, encoder, renderer, splats, splat_frame);

        let first = self.relight.sky_light.done;
        let n = BATCH.min(DIRECTIONS - first);
        let views = self.relight.sky_light.views[first..first + n].to_vec();
        let stride = self.draws.stride;
        let gpu = self.relight.sky_light.gpu.as_mut().expect("made above");
        if casters.uniforms.len() as u64 > gpu.draws.size() {
            let count = (casters.uniforms.len() as u64 / stride).next_power_of_two();
            (gpu.draws, gpu.draw_group) = self.draws.buffer_for(device, count);
        }
        queue.write_buffer(&gpu.draws, 0, &casters.uniforms);
        for (j, view) in views.iter().enumerate() {
            // The splats (clearing the map), then the meshes on top.
            let occluders = LightView {
                view: view.view,
                proj: view.proj,
                far: view.far,
                size: MAP_SIZE,
                seed: view.seed,
            };
            renderer.draw_casting_occluders(
                device,
                queue,
                encoder,
                splats,
                splat_frame,
                SUN_SLOT + 1 + j,
                &occluders,
                &gpu.layers[j],
            );
            let (light, light_group) = &gpu.lights[j];
            queue.write_buffer(
                light,
                0,
                bytemuck::bytes_of(&view.matrix().to_cols_array_2d()),
            );
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("sky light meshes"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &gpu.layers[j],
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            draw_casters(
                &mut pass,
                &self.cache,
                &self.shadow.pipelines,
                light_group,
                &gpu.draw_group,
                &casters.items,
            );
        }

        let last = first + n == DIRECTIONS;
        let batch = SkyLightBatch {
            views: &views,
            first: first == 0,
            last,
            run: DIRECTIONS as u32,
            up,
            maps: &gpu.array,
            sampler: &self.shadow.sampler,
        };
        if !renderer.accumulate_sky_light(device, queue, encoder, splats, splat_frame, &batch) {
            // Too many splats for this device: no sky occlusion.
            self.relight.sky_light.done = DIRECTIONS;
            return false;
        }
        self.relight.sky_light.done = first + n;
        !last
    }

    fn sky_light_gpu(&self, device: &wgpu::Device) -> SkyLightGpu {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("sky light maps"),
            size: wgpu::Extent3d {
                width: MAP_SIZE,
                height: MAP_SIZE,
                depth_or_array_layers: BATCH as u32,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: OCCLUDER_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let layers = (0..BATCH as u32)
            .map(|i| {
                texture.create_view(&wgpu::TextureViewDescriptor {
                    dimension: Some(wgpu::TextureViewDimension::D2),
                    base_array_layer: i,
                    array_layer_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        let array = texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let lights = (0..BATCH)
            .map(|_| {
                let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("sky light light"),
                    size: 64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("sky light light"),
                    layout: &self.shadow.frame_layout,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: buffer.as_entire_binding(),
                    }],
                });
                (buffer, group)
            })
            .collect();
        let (draws, draw_group) = self.draws.buffer_for(device, 16);
        SkyLightGpu {
            layers,
            array,
            lights,
            draws,
            draw_group,
        }
    }
}
