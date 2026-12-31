//! Contact shadows: soft occlusion of the sky between meshes and splats, so
//! modeled parts sit in a captured scene (a porch darkens the ground under
//! it, the house darkens the porch's side facing it). Splat layers added to
//! the capture, or moved within it, take part as meshes do ("casters" below:
//! both).
//!
//! The sky is sampled in [`DIRECTIONS`] directions over the upper hemisphere.
//! For each, the meshes and the splats (as solid where they're at least
//! `SURFACE_ALPHA` opaque) are drawn into orthographic depth maps looking
//! down from that direction, over a region around the casters. Then:
//!
//! - Splats get the occlusion that what they weren't captured with adds
//!   (`contact_shadows.wgsl`): a direction counts if the sky is open past
//!   what they were captured with (the captured layers, or an added layer
//!   itself), whose occlusion is in their colors already, and is lost if
//!   anything else is in the way.
//! - Meshes get the occlusion by everything: their shader (`sky_visibility`
//!   in `pbr.wgsl`) samples the maps of meshes and splats merged, which are
//!   kept in a texture array, and darkens the environment light.
//!
//! Directions are worked through [`BATCH`] per frame, and the result only
//! replaces the shown one once all are done (two sets of maps), so edits
//! don't make the shadows flicker. Anything that moves what's drawn starts
//! over, and while it keeps moving (a drag) none is worked on.

use bytemuck::Zeroable;
use glam::{Mat4, Vec3};
use gw_core::bounds::box_corners;
use gw_core::mesh::Id;
use gw_core::sampling::GOLDEN_ANGLE;

use super::draws::DrawUniform;
use super::frame::FrameBindings;
use super::shadows::draw_casters;
use super::sun::SplatKey;
use super::{MeshDraw, SceneFrame, SceneRenderer};
use crate::selection::SURFACE_IDS_FORMAT;
use crate::splat::contact_shadows::OccluderTargets;
use crate::splat::{self, ContactShadowBatch, FrameParams, GpuSplats, SkyView, SplatRenderer};

/// Sky directions sampled.
pub(super) const DIRECTIONS: usize = 64;
/// Sky directions the mesh shader's `sky_visibility` takes at most (the
/// maps other crates ask for have more than the viewport's).
pub(super) const MAX_DIRECTIONS: usize = 128;
/// Directions worked out per frame.
const BATCH: usize = splat::contact_shadows::MAX_BATCH;
/// Width and height of each direction's depth map.
const MAP_SIZE: u32 = 512;
/// The kept maps. Their range is a few dozen meters at most, which 16 bits
/// resolve to about a millimeter.
const MAP_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth16Unorm;
/// The per-batch maps of meshes, captured splats and added splats, each alone.
const TEMP_FORMAT: wgpu::TextureFormat = splat::OCCLUDER_FORMAT;
/// The maps cover the casters' bounds grown by this many times their size
/// (the radius around them) on every side, so the ground around them gets
/// their shadow.
const REGION_MARGIN: f32 = 0.5;

/// Contact shadow settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ContactShadows {
    /// How much of the blocked light is taken away (0–1).
    pub strength: f32,
    /// How far away things still block the sky, as a multiple of the
    /// casters' size (the radius of their bounds).
    pub reach: f32,
}

impl Default for ContactShadows {
    fn default() -> Self {
        Self {
            strength: 1.0,
            reach: 4.0,
        }
    }
}

/// Mirrors `Sky` in `frame.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct SkyUniform {
    matrices: [[[f32; 4]; 4]; MAX_DIRECTIONS],
    dirs: [[f32; 4]; MAX_DIRECTIONS],
    /// Directions (0 = off), strength, unused, unused.
    params: [f32; 4],
    up: [f32; 4],
}

impl SkyUniform {
    /// The maps of `views` (at most [`MAX_DIRECTIONS`]) at full strength,
    /// around the up axis `up`.
    pub(super) fn new(views: &[SkyView], up: Vec3) -> Self {
        let mut uniform = Self::zeroed();
        for (k, view) in views.iter().take(MAX_DIRECTIONS).enumerate() {
            uniform.matrices[k] = view.matrix().to_cols_array_2d();
            uniform.dirs[k] = view.dir.extend(view.texel).to_array();
        }
        uniform.params = [views.len().min(MAX_DIRECTIONS) as f32, 1.0, 0.0, 0.0];
        uniform.up = up.extend(0.0).to_array();
        uniform
    }
}

/// Everything a run's result depends on: when it changes, start over.
#[derive(PartialEq)]
struct ContactShadowKey {
    casters: Vec<(Id, Mat4)>,
    /// The box around the casters.
    bounds: (Vec3, Vec3),
    up: Vec3,
    reach: f32,
    splats: Option<SplatKey>,
}

/// A texture array, with a view of each layer and of all of them.
struct Maps {
    layers: Vec<wgpu::TextureView>,
    array: wgpu::TextureView,
}

impl Maps {
    fn new(device: &wgpu::Device, label: &str, format: wgpu::TextureFormat, count: u32) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: MAP_SIZE,
                height: MAP_SIZE,
                depth_or_array_layers: count,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let layers = (0..count)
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
        Self { layers, array }
    }
}

/// The GPU side, made when contact shadows are first used (about 80 MB).
struct ContactShadowGpu {
    mesh_temp: Maps,
    splat_temp: Maps,
    added_temp: Maps,
    /// The splat at each texel of `added_temp`.
    added_ids: Maps,
    /// One set is shown, the other worked on.
    maps: [Maps; 2],
    shown: usize,
    /// A light matrix per direction of a batch (`shadow.wgsl`'s group 0).
    lights: Vec<(wgpu::Buffer, wgpu::BindGroup)>,
    draws: wgpu::Buffer,
    draw_group: wgpu::BindGroup,
    merge_pipeline: wgpu::RenderPipeline,
    /// Per direction of a batch: its maps, to merge.
    merge_groups: Vec<[wgpu::BindGroup; 3]>,
}

/// State of the contact shadows; part of [`SceneRenderer`].
pub(super) struct ContactShadowState {
    /// Bound for the maps while none are shown.
    off_maps: wgpu::TextureView,
    /// What the mesh shader reads; rewritten every frame.
    pub(super) uniform: wgpu::Buffer,
    gpu: Option<ContactShadowGpu>,
    key: Option<ContactShadowKey>,
    /// The run in progress: its views and how many are done.
    views: Vec<SkyView>,
    pub(super) done: usize,
    /// The key changed on the last call. If it changes again, something is
    /// being dragged (a gizmo moving splats, a mesh), which changes it every
    /// frame: a batch done then would be thrown away by the next frame's
    /// restart, so none is done until it holds still.
    moving: bool,
    /// The shown result, if any, and the splats it was made for.
    shown: Option<(SkyUniform, Option<u64>)>,
}

impl ContactShadowState {
    pub(super) fn new(device: &wgpu::Device) -> Self {
        let uniform = |label| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: size_of::<SkyUniform>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let off_maps = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("no contact shadows"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: MAP_FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2Array),
                ..Default::default()
            });
        Self {
            off_maps,
            uniform: uniform("contact shadows"),
            gpu: None,
            key: None,
            views: Vec::new(),
            done: 0,
            moving: false,
            shown: None,
        }
    }

    /// The maps the mesh shader samples.
    pub(super) fn shown_maps(&self) -> &wgpu::TextureView {
        match (&self.gpu, &self.shown) {
            (Some(gpu), Some(_)) => &gpu.maps[gpu.shown].array,
            _ => &self.off_maps,
        }
    }
}

/// The opaque mesh draws that block the sky, with their uniforms.
pub(super) struct Casters {
    pub(super) uniforms: Vec<u8>,
    /// Primitive and offset of its uniforms.
    pub(super) items: Vec<(Id, u32)>,
    pub(super) key: Vec<(Id, Mat4)>,
    /// World bounds of the draws.
    pub(super) lo: Vec3,
    pub(super) hi: Vec3,
}

/// Direction `k` of `n`, spread evenly over the hemisphere around `up`
/// (a Fibonacci spiral: equal heights cut equal areas of a sphere).
pub(super) fn hemisphere_direction(k: usize, n: usize, up: Vec3) -> Vec3 {
    let (a, b) = up.any_orthonormal_pair();
    let z = (k as f32 + 0.5) / n as f32;
    let phi = k as f32 * GOLDEN_ANGLE;
    let r = (1.0 - z * z).max(0.0).sqrt();
    (up * z + (a * phi.cos() + b * phi.sin()) * r).normalize()
}

/// The views of a run over casters in the box `lo`..`hi`: that box grown
/// by `margin` times its size (the radius around it) on every side (so the
/// ground around them gets their shadow), seen from each of `count`
/// directions from far enough away to see what's within `reach` sizes, in
/// maps `map_size` texels wide.
pub(super) fn sky_views(
    lo: Vec3,
    hi: Vec3,
    up: Vec3,
    margin: f32,
    reach: f32,
    count: usize,
    map_size: u32,
) -> Vec<SkyView> {
    let size = ((hi - lo).length() * 0.5).max(1e-3);
    let margin = Vec3::splat(size * margin);
    let (lo, hi) = (lo - margin, hi + margin);
    let center = (lo + hi) * 0.5;
    let radius = ((hi - lo).length() * 0.5).max(1e-3);
    let reach = size * reach.max(0.0);
    let far = reach + 2.0 * radius;
    (0..count)
        .map(|k| {
            let dir = hemisphere_direction(k, count, up);
            let hint = if dir.dot(up).abs() > 0.99 {
                up.any_orthonormal_vector()
            } else {
                up
            };
            let eye = center + dir * (radius + reach);
            let view = glam::camera::rh::view::look_to_mat4(eye, -dir, hint);
            // Each map covers the box as seen from its direction, which is
            // tighter than the sphere around it for flat or long boxes.
            let (mut min, mut max) = (glam::Vec2::INFINITY, glam::Vec2::NEG_INFINITY);
            for c in box_corners(lo, hi) {
                let p = view.transform_point3(c).truncate();
                min = min.min(p);
                max = max.max(p);
            }
            SkyView {
                view,
                proj: glam::camera::rh::proj::directx::orthographic(
                    min.x, max.x, min.y, max.y, 0.0, far,
                ),
                dir,
                far,
                texel: (max - min).max_element() / map_size as f32,
                seed: k as u32,
            }
        })
        .collect()
}

/// Splats' contact shadows are evened out over cells this many map texels
/// wide.
const POOL_TEXELS: f32 = 4.0;

/// The size of the cells splats' contact shadows are evened out over, for a
/// run of `views`.
fn pool_cell(views: &[SkyView]) -> f32 {
    let mean = views.iter().map(|v| v.texel).sum::<f32>() / views.len().max(1) as f32;
    mean * POOL_TEXELS
}

impl SceneRenderer {
    /// Works on the contact shadows ([`super::Lighting::contact_shadows`])
    /// for `frame`'s meshes and, if given, the splats as `splat_frame` draws
    /// them, around the meshes and [`super::Lighting::added_splats`]: one batch of directions per call. Call once a frame before
    /// [`SceneRenderer::prepare`] and [`SplatRenderer::prepare`]. Returns
    /// whether more frames are needed to finish.
    pub fn update_contact_shadows(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        frame: &SceneFrame,
        mut splats: Option<(&SplatRenderer, &mut GpuSplats)>,
        splat_frame: &FrameParams,
    ) -> bool {
        let mut casters = self.sky_casters(&frame.draws);
        let added = frame.lighting.added_splats.filter(|_| splats.is_some());
        if let Some((lo, hi)) = added {
            casters.lo = casters.lo.min(lo);
            casters.hi = casters.hi.max(hi);
        }
        let Some(settings) = frame
            .lighting
            .contact_shadows
            .filter(|_| !casters.items.is_empty() || added.is_some())
        else {
            self.clear_contact_shadows(device, queue);
            if let Some((_, gpu)) = splats {
                gpu.contact_strength = 0.0;
            }
            return false;
        };
        let up = (frame.lighting.environment_rotation.transpose() * Vec3::Y).normalize();
        let key = ContactShadowKey {
            casters: casters.key.clone(),
            bounds: (casters.lo, casters.hi),
            up,
            reach: settings.reach,
            splats: splats
                .as_ref()
                .map(|(_, gpu)| SplatKey::new(gpu, splat_frame)),
        };
        let changed = self.contact_shadows.key.as_ref() != Some(&key);
        let dragged = changed && self.contact_shadows.moving;
        self.contact_shadows.moving = changed;
        if changed {
            self.contact_shadows.key = Some(key);
            self.start_contact_shadows(&casters, up, settings.reach);
        }
        if self.contact_shadows.done < DIRECTIONS && !dragged {
            self.contact_shadow_batch(device, queue, encoder, &casters, &mut splats, splat_frame);
        }

        let splat_id = splats.as_ref().map(|(_, gpu)| gpu.id());
        let mut uniform = SkyUniform::zeroed();
        let mut splat_strength = 0.0;
        if let Some((shown, shown_splats)) = &self.contact_shadows.shown {
            uniform = *shown;
            uniform.params[1] = settings.strength;
            if *shown_splats == splat_id {
                splat_strength = settings.strength;
            }
        }
        queue.write_buffer(
            &self.contact_shadows.uniform,
            0,
            bytemuck::bytes_of(&uniform),
        );
        if let Some((_, gpu)) = splats {
            gpu.contact_strength = splat_strength;
        }
        self.contact_shadows.done < DIRECTIONS
    }

    /// Drops the contact shadows and their GPU memory.
    fn clear_contact_shadows(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        self.contact_shadows.key = None;
        self.contact_shadows.done = 0;
        self.contact_shadows.moving = false;
        let had_maps = self.contact_shadows.gpu.is_some();
        self.contact_shadows.gpu = None;
        if self.contact_shadows.shown.take().is_some() {
            queue.write_buffer(
                &self.contact_shadows.uniform,
                0,
                bytemuck::bytes_of(&SkyUniform::zeroed()),
            );
        }
        if had_maps {
            self.rebind_frame(device);
        }
    }

    pub(super) fn rebind_frame(&mut self, device: &wgpu::Device) {
        self.frame.bind_group = FrameBindings {
            buffer: &self.frame.buffer,
            environment: &self.environment.gpu,
            env_sampler: &self.environment.sampler,
            shadow_view: self.shown_shadow_view(),
            shadow_sampler: &self.shadow.sampler,
            sky_uniform: &self.contact_shadows.uniform,
            sky_maps: self.contact_shadows.shown_maps(),
        }
        .bind_group(device, &self.frame.layout);
    }

    /// Sets up a run's views: a region around the casters, seen from each
    /// direction from far enough away to see what's within `reach` sizes.
    fn start_contact_shadows(&mut self, casters: &Casters, up: Vec3, reach: f32) {
        self.contact_shadows.views = sky_views(
            casters.lo,
            casters.hi,
            up,
            REGION_MARGIN,
            reach,
            DIRECTIONS,
            MAP_SIZE,
        );
        self.contact_shadows.done = 0;
    }

    fn contact_shadow_batch(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        casters: &Casters,
        splats: &mut Option<(&SplatRenderer, &mut GpuSplats)>,
        splat_frame: &FrameParams,
    ) {
        if self.contact_shadows.gpu.is_none() {
            self.contact_shadows.gpu = Some(self.contact_shadow_gpu(device));
        }
        let first = self.contact_shadows.done;
        let n = BATCH.min(DIRECTIONS - first);
        let views = self.contact_shadows.views[first..first + n].to_vec();
        let stride = self.draws.stride;
        let gpu = self.contact_shadows.gpu.as_mut().expect("made above");

        // The meshes alone.
        if casters.uniforms.len() as u64 > gpu.draws.size() {
            let count = (casters.uniforms.len() as u64 / stride).next_power_of_two();
            (gpu.draws, gpu.draw_group) = self.draws.buffer_for(device, count);
        }
        queue.write_buffer(&gpu.draws, 0, &casters.uniforms);
        for (j, view) in views.iter().enumerate() {
            let (light, light_group) = &gpu.lights[j];
            queue.write_buffer(
                light,
                0,
                bytemuck::bytes_of(&view.matrix().to_cols_array_2d()),
            );
            let mut pass = depth_pass(encoder, "contact shadow meshes", &gpu.mesh_temp.layers[j]);
            draw_casters(
                &mut pass,
                &self.cache,
                &self.shadow.pipelines,
                light_group,
                &gpu.draw_group,
                &casters.items,
            );
        }

        // The splats alone: those any of the run's maps sees, listed once.
        if first == 0
            && let Some((renderer, splats)) = splats
        {
            renderer.cull_contact_shadows(
                device,
                queue,
                encoder,
                splats,
                splat_frame,
                &self.contact_shadows.views,
            );
        }
        match splats {
            Some((renderer, splats)) => {
                let targets: Vec<_> = (0..n)
                    .map(|j| OccluderTargets {
                        captured: &gpu.splat_temp.layers[j],
                        added: &gpu.added_temp.layers[j],
                        added_ids: &gpu.added_ids.layers[j],
                    })
                    .collect();
                renderer.draw_contact_occluders(
                    device,
                    queue,
                    encoder,
                    splats,
                    splat_frame,
                    &views,
                    &targets,
                    MAP_SIZE,
                )
            }
            None => {
                for maps in [&gpu.splat_temp, &gpu.added_temp] {
                    for target in &maps.layers[..n] {
                        depth_pass(encoder, "contact shadow splats", target);
                    }
                }
            }
        }

        // All of them, kept for the mesh shader.
        let work = &gpu.maps[1 - gpu.shown];
        for j in 0..n {
            let mut pass = depth_pass(encoder, "contact shadow merge", &work.layers[first + j]);
            pass.set_pipeline(&gpu.merge_pipeline);
            for group in &gpu.merge_groups[j] {
                pass.set_bind_group(0, group, &[]);
                pass.draw(0..3, 0..1);
            }
        }

        let last = first + n == DIRECTIONS;
        if let Some((renderer, splats)) = splats {
            let up = self.contact_shadows.key.as_ref().map_or(Vec3::Z, |k| k.up);
            let batch = ContactShadowBatch {
                views: &views,
                up,
                cell: pool_cell(&self.contact_shadows.views),
                first: first == 0,
                last,
                mesh_maps: &gpu.mesh_temp.array,
                splat_maps: &gpu.splat_temp.array,
                added_maps: &gpu.added_temp.array,
                added_ids: &gpu.added_ids.array,
                sampler: &self.shadow.sampler,
            };
            renderer.accumulate_contact_shadows(
                device,
                queue,
                encoder,
                splats,
                splat_frame,
                &batch,
            );
        }
        self.contact_shadows.done = first + n;

        if last {
            gpu.shown = 1 - gpu.shown;
            let up = self.contact_shadows.key.as_ref().map_or(Vec3::Z, |k| k.up);
            // The strength is set each frame.
            let uniform = SkyUniform::new(&self.contact_shadows.views, up);
            let splat_id = splats.as_ref().map(|(_, gpu)| gpu.id());
            self.contact_shadows.shown = Some((uniform, splat_id));
            self.rebind_frame(device);
        }
    }

    /// The opaque draws of `draws` that cast contact shadows and whose
    /// meshes are uploaded.
    pub(super) fn sky_casters(&self, draws: &[MeshDraw]) -> Casters {
        let mut casters = Casters {
            uniforms: Vec::new(),
            items: Vec::new(),
            key: Vec::new(),
            lo: Vec3::INFINITY,
            hi: Vec3::NEG_INFINITY,
        };
        for draw in draws {
            let Some(p) = self.cache.primitives.get(&draw.primitive) else {
                continue;
            };
            let Some(material) = self.cache.materials.get(&p.material) else {
                continue;
            };
            if !draw.casts || material.blend || draw.opacity < 0.999 {
                continue;
            }
            let (lo, hi) = gw_core::bounds::transformed_box(draw.model, p.min, p.max);
            casters.lo = casters.lo.min(lo);
            casters.hi = casters.hi.max(hi);
            let offset = casters.uniforms.len() as u32;
            casters
                .uniforms
                .extend_from_slice(bytemuck::bytes_of(&DrawUniform::new(draw)));
            casters
                .uniforms
                .resize(offset as usize + self.draws.stride as usize, 0);
            casters.items.push((draw.primitive, offset));
            casters.key.push((draw.primitive, draw.model));
        }
        casters
    }

    fn contact_shadow_gpu(&self, device: &wgpu::Device) -> ContactShadowGpu {
        let mesh_temp = Maps::new(device, "contact shadow meshes", TEMP_FORMAT, BATCH as u32);
        let splat_temp = Maps::new(device, "contact shadow splats", TEMP_FORMAT, BATCH as u32);
        let added_temp = Maps::new(
            device,
            "contact shadow added splats",
            TEMP_FORMAT,
            BATCH as u32,
        );
        let added_ids = Maps::new(
            device,
            "contact shadow added splat ids",
            SURFACE_IDS_FORMAT,
            BATCH as u32,
        );
        let maps =
            [0, 1].map(|_| Maps::new(device, "contact shadow maps", MAP_FORMAT, DIRECTIONS as u32));
        let lights = (0..BATCH)
            .map(|_| {
                let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("contact shadow light"),
                    size: 64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("contact shadow light"),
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

        let merge_pipeline = merge_pipeline(device, MAP_FORMAT);
        let merge_groups = (0..BATCH)
            .map(|j| {
                [&mesh_temp, &splat_temp, &added_temp]
                    .map(|maps| merge_group(device, &merge_pipeline, &maps.layers[j]))
            })
            .collect();
        ContactShadowGpu {
            mesh_temp,
            splat_temp,
            added_temp,
            added_ids,
            maps,
            shown: 0,
            lights,
            draws,
            draw_group,
            merge_pipeline,
            merge_groups,
        }
    }
}

/// Merges depth maps into a cleared `format` target (`sky_merge.wgsl`): a
/// draw per map ([`merge_group`]), each texel keeping the nearest.
pub(super) fn merge_pipeline(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("sky_merge.wgsl"),
        source: wgpu::ShaderSource::Wgsl(include_str!("sky_merge.wgsl").into()),
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("depth merge"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: Default::default(),
        depth_stencil: Some(wgpu::DepthStencilState {
            format,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Less),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[],
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// What a draw of [`merge_pipeline`]'s `pipeline` adds: `map`.
pub(super) fn merge_group(
    device: &wgpu::Device,
    pipeline: &wgpu::RenderPipeline,
    map: &wgpu::TextureView,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("depth merge"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(map),
        }],
    })
}

/// Begins a pass that clears depth `target` to the far plane.
pub(super) fn depth_pass<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    label: &str,
    target: &wgpu::TextureView,
) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: target,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Clear(1.0),
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: None,
        }),
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directions_cover_the_hemisphere_evenly() {
        let up = Vec3::new(0.0, 0.0, 1.0);
        let dirs: Vec<Vec3> = (0..DIRECTIONS)
            .map(|k| hemisphere_direction(k, DIRECTIONS, up))
            .collect();
        assert!(dirs.iter().all(|d| d.dot(up) > 0.0 && d.is_normalized()));
        // Even in solid angle: the mean height is ½, and they balance out
        // sideways.
        let mean = dirs.iter().sum::<Vec3>() / DIRECTIONS as f32;
        assert!((mean.z - 0.5).abs() < 0.01, "{mean}");
        assert!(mean.truncate().length() < 0.05, "{mean}");
    }

    #[test]
    fn maps_fit_the_box_seen_from_each_direction() {
        // A flat 10 × 10 × 0.2 deck (Z up): its size is ~7.07, so the box is
        // grown by ~3.54 on every side, to 17.1 × 17.1 × 7.3. The sphere
        // around that would need maps 24.6 wide. From the top direction (7°
        // off vertical, so the box's height adds a little) ~18 is enough.
        let (lo, hi) = (Vec3::new(-5.0, -5.0, 0.0), Vec3::new(5.0, 5.0, 0.2));
        let views = sky_views(lo, hi, Vec3::Z, REGION_MARGIN, 4.0, DIRECTIONS, MAP_SIZE);
        let top = &views[DIRECTIONS - 1];
        assert!(top.dir.z > 0.99);
        let width = top.texel * MAP_SIZE as f32;
        assert!(width > 17.0 && width < 19.0, "{width}");
        // Every corner of the grown box is inside every map, in depth too.
        let m = Vec3::splat(0.5 * (hi - lo).length() * 0.5);
        for view in &views {
            for c in box_corners(lo - m, hi + m) {
                let p = view.matrix().project_point3(c);
                assert!(p.abs().max_element() <= 1.0 + 1e-4, "{p}");
            }
        }
    }
}
