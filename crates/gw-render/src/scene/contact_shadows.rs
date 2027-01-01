//! Contact shadows: soft occlusion of the sky between meshes and splats, so
//! modeled parts sit in a captured scene (a porch darkens the ground under
//! it, the house darkens the porch's side facing it). Splat layers added to
//! the capture, or moved within it, take part as meshes do ("casters" below:
//! both).
//!
//! The sky is sampled in [`DIRECTIONS`] directions over the upper hemisphere.
//! For each, the meshes and the splats (as solid where they're at least
//! `SURFACE_ALPHA` opaque) are drawn into orthographic depth maps looking
//! down from that direction, over a region around the casters. Casters that
//! stand apart form [`clusters`], worked through one after the other, each with
//! maps of its own; a splat or a mesh's surface is shaded by those of the
//! cluster it's nearest to, which show everything within reach. Then:
//!
//! - Splats get the occlusion that what they weren't captured with adds
//!   (`contact_shadows.wgsl`): a direction counts if the sky is open past
//!   what they were captured with (the captured layers, or an added layer
//!   itself), whose occlusion is in their colors already, and is lost if
//!   anything else is in the way.
//! - Meshes get the occlusion by everything: their shader (`sky_blocked` in
//!   `pbr.wgsl`) samples the maps of meshes and splats merged, which are
//!   kept in a texture array, and darkens the environment light.
//!
//! Directions are worked through [`BATCH`] per frame, and the result only
//! replaces the shown one once all clusters are done (the maps are there
//! twice), so edits don't make the shadows flicker. For meshes, more [`SETS`]
//! of directions then refine what's shown. Anything that moves what's drawn
//! starts over, and none is worked on while it keeps moving or the user is at
//! it ([`SceneFrame::interacting`]).

use bytemuck::Zeroable;
use glam::{Mat4, Vec3};
use gw_core::mesh::Id;

use super::clusters::{CasterBox, clusters};
use super::depth_maps::{Maps, depth_pass, depth_pass_with, merge_group, merge_pipeline};
use super::draws::DrawUniform;
use super::frame::FrameBindings;
use super::shadows::draw_casters;
use super::sky_views::{
    Cluster, DIRECTIONS, GpuSky, MAX_CLUSTERS, SETS, TILES, cluster_boxes, set_directions,
    sky_views,
};
use super::sun::SplatKey;
use super::{MeshDraw, SceneFrame, SceneRenderer};
use crate::selection::SURFACE_IDS_FORMAT;
use crate::splat::contact_shadows::OccluderTargets;
use crate::splat::{self, ContactShadowBatch, FrameParams, GpuSplats, SkyView, SplatRenderer};

/// Directions worked out per frame.
const BATCH: usize = splat::contact_shadows::MAX_BATCH;

/// Width and height of each direction's depth map as splats are shaded by it,
/// with so many clusters, and of the kept maps, where [`SETS`] share one. Each
/// cluster has its own, which are there twice (shown and worked on): with many,
/// they'd take too much memory at the larger size.
fn map_size(clusters: usize) -> u32 {
    if clusters <= 2 { 512 } else { 384 }
}

/// The kept maps. Their range is a few dozen meters at most, which 16 bits
/// resolve to about a millimeter.
const MAP_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth16Unorm;
/// The per-batch maps of meshes, captured splats and added splats, each alone.
const TEMP_FORMAT: wgpu::TextureFormat = splat::OCCLUDER_FORMAT;

/// Contact shadow settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ContactShadows {
    /// How much of the blocked light is taken away (0–1).
    pub strength: f32,
    /// How far around a cluster of casters things still block its sky, as a
    /// multiple of its size (the radius of its bounds).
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

/// Everything a run's result depends on: when it changes, start over.
#[derive(PartialEq)]
struct ContactShadowKey {
    casters: Vec<(Id, Mat4)>,
    /// The added splat layers' boxes.
    added: Vec<(Vec3, Vec3)>,
    up: Vec3,
    reach: f32,
    splats: Option<SplatKey>,
}

/// What a run works with, made when contact shadows are first used, and again
/// for maps of another size.
struct ContactShadowGpu {
    mesh_temp: Maps,
    splat_temp: Maps,
    added_temp: Maps,
    /// The splat at each texel of `added_temp`.
    added_ids: Maps,
    /// The kept maps of the run in progress; shown once it's done.
    work: Option<Maps>,
    /// A light matrix per direction of a batch (`shadow.wgsl`'s group 0).
    lights: Vec<(wgpu::Buffer, wgpu::BindGroup)>,
    draws: wgpu::Buffer,
    draw_group: wgpu::BindGroup,
    merge_pipeline: wgpu::RenderPipeline,
    /// Per direction of a batch: its maps, to merge.
    merge_groups: Vec<[wgpu::BindGroup; 3]>,
}

impl ContactShadowGpu {
    /// Merges the batch's maps into set `set`'s tiles of `targets`, a direction
    /// each. The first set clears them for all.
    fn merge(&self, encoder: &mut wgpu::CommandEncoder, set: usize, targets: &[wgpu::TextureView]) {
        let load = match set {
            0 => wgpu::LoadOp::Clear(1.0),
            _ => wgpu::LoadOp::Load,
        };
        let size = self.mesh_temp.size / TILES;
        let x = set as u32 % TILES * size;
        let y = set as u32 / TILES * size;
        for (target, groups) in targets.iter().zip(&self.merge_groups) {
            let mut pass = depth_pass_with(encoder, "contact shadow merge", target, load);
            pass.set_viewport(x as f32, y as f32, size as f32, size as f32, 0.0, 1.0);
            pass.set_pipeline(&self.merge_pipeline);
            for group in groups {
                pass.set_bind_group(0, group, &[]);
                pass.draw(0..3, 0..1);
            }
        }
    }
}

/// State of the contact shadows; part of [`SceneRenderer`].
pub(super) struct ContactShadowState {
    /// Bound for the maps while none are shown.
    off_maps: wgpu::TextureView,
    /// What the mesh shader reads ([`GpuSky`]); rewritten every frame.
    pub(super) sky_buffer: wgpu::Buffer,
    gpu: Option<ContactShadowGpu>,
    key: Option<ContactShadowKey>,
    /// The run in progress: its clusters and how many of all their views are
    /// done.
    clusters: Vec<Cluster>,
    pub(super) done: usize,
    /// The key changed on the last call. If it changes again, something keeps
    /// changing it (a drag, a plugin): a batch done then would be thrown away
    /// by the next frame's restart, so none is done until it holds still.
    moving: bool,
    shown: Option<Shown>,
}

/// A finished run's result.
struct Shown {
    sky: GpuSky,
    /// The splats it was made for.
    splats: Option<u64>,
    maps: Maps,
}

impl ContactShadowState {
    /// Whether meshes look contact shadows up.
    pub(super) fn is_shown(&self) -> bool {
        self.shown.is_some()
    }

    pub(super) fn new(device: &wgpu::Device) -> Self {
        let sky_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("contact shadows"),
            size: size_of::<GpuSky>() as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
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
            sky_buffer,
            gpu: None,
            key: None,
            clusters: Vec::new(),
            done: 0,
            moving: false,
            shown: None,
        }
    }

    /// The views of the run in progress, of all clusters.
    pub(super) fn total(&self) -> usize {
        self.clusters.len() * DIRECTIONS * SETS
    }

    /// The maps the mesh shader samples.
    pub(super) fn shown_maps(&self) -> &wgpu::TextureView {
        self.shown
            .as_ref()
            .map_or(&self.off_maps, |s| &s.maps.array)
    }
}

/// The opaque mesh draws that block the sky, with their uniforms.
pub(super) struct Casters {
    pub(super) uniforms: Vec<u8>,
    /// Primitive and offset of its uniforms.
    pub(super) items: Vec<(Id, u32)>,
    pub(super) key: Vec<(Id, Mat4)>,
    /// World box of each draw.
    boxes: Vec<CasterBox>,
    /// World bounds of the draws.
    pub(super) lo: Vec3,
    pub(super) hi: Vec3,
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
    /// Whether the splats' contact shadows are worked out for what was last
    /// drawn, or aren't worked out at all: what waits for them to settle asks.
    /// (The first set is theirs; the others only refine the meshes'.)
    pub fn splat_contact_shadows_settled(&self) -> bool {
        let s = &self.contact_shadows;
        s.key.is_none() || (s.done >= s.clusters.len() * DIRECTIONS && !s.moving)
    }

    /// Works on the contact shadows ([`super::Lighting::contact_shadows`])
    /// for `frame`'s meshes and, if given, the splats as `splat_frame` draws
    /// them, around the meshes and [`super::Lighting::added_splats`]: one batch
    /// of directions per call. Call once a frame before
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
        let casters = self.sky_casters(&frame.draws);
        let added = match splats {
            Some(_) => frame.lighting.added_splats.as_slice(),
            None => &[],
        };
        let Some(settings) = frame
            .lighting
            .contact_shadows
            .filter(|_| !casters.items.is_empty() || !added.is_empty())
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
            added: added.to_vec(),
            up,
            reach: settings.reach,
            splats: splats
                .as_ref()
                .map(|(_, gpu)| SplatKey::new(gpu, splat_frame)),
        };
        let changed = self.contact_shadows.key.as_ref() != Some(&key);
        let wait = frame.interacting || (changed && self.contact_shadows.moving);
        self.contact_shadows.moving = changed;
        if changed {
            self.contact_shadows.key = Some(key);
            self.start_contact_shadows(&casters, added, up, settings.reach);
        }
        if self.contact_shadows.done < self.contact_shadows.total() && !wait {
            self.contact_shadow_batch(device, queue, encoder, &casters, &mut splats, splat_frame);
        }

        let splat_id = splats.as_ref().map(|(_, gpu)| gpu.id());
        let mut sky = GpuSky::zeroed();
        let mut splat_strength = 0.0;
        if let Some(shown) = &self.contact_shadows.shown {
            sky = shown.sky;
            sky.params[1] = settings.strength;
            if shown.splats == splat_id {
                splat_strength = settings.strength;
            }
        }
        queue.write_buffer(
            &self.contact_shadows.sky_buffer,
            0,
            bytemuck::bytes_of(&sky),
        );
        if let Some((_, gpu)) = splats {
            gpu.contact_strength = splat_strength;
        }
        self.contact_shadows.done < self.contact_shadows.total()
    }

    /// Drops the contact shadows and their GPU memory.
    fn clear_contact_shadows(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        self.contact_shadows.key = None;
        self.contact_shadows.done = 0;
        self.contact_shadows.moving = false;
        self.contact_shadows.gpu = None;
        if self.contact_shadows.shown.take().is_some() {
            queue.write_buffer(
                &self.contact_shadows.sky_buffer,
                0,
                bytemuck::bytes_of(&GpuSky::zeroed()),
            );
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
            sky_buffer: &self.contact_shadows.sky_buffer,
            sky_maps: self.contact_shadows.shown_maps(),
        }
        .bind_group(device, &self.frame.layout);
    }

    /// Sets up a run: the clusters of the `casters` and `added` splat layers,
    /// and the views of the region around each.
    fn start_contact_shadows(
        &mut self,
        casters: &Casters,
        added: &[(Vec3, Vec3)],
        up: Vec3,
        reach: f32,
    ) {
        let added = added.iter().map(|&(lo, hi)| CasterBox { lo, hi });
        let boxes = clusters(casters.boxes.iter().copied().chain(added), MAX_CLUSTERS);
        let map_size = map_size(boxes.len());
        self.contact_shadows.clusters = boxes
            .into_iter()
            .map(|casters| {
                let reach = casters.size() * reach;
                let views = sky_views(&casters.grown(), up, reach, set_directions(up), map_size);
                Cluster { casters, views }
            })
            .collect();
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
        let done = self.contact_shadows.done;
        let size = map_size(self.contact_shadows.clusters.len());
        if self
            .contact_shadows
            .gpu
            .as_ref()
            .is_none_or(|g| g.mesh_temp.size != size)
        {
            self.contact_shadows.gpu = Some(self.contact_shadow_gpu(device, size));
        }
        let gpu = self.contact_shadows.gpu.as_mut().expect("made above");
        // The set, the cluster, and the first of its directions.
        let count = self.contact_shadows.clusters.len();
        let maps = count * DIRECTIONS;
        let (set, done_of_set) = (done / maps, done % maps);
        let (index, first) = (done_of_set / DIRECTIONS, done_of_set % DIRECTIONS);
        gpu.work = (gpu.work.take())
            .filter(|work| work.size == size && work.layers.len() == maps)
            .or_else(|| {
                Some(Maps::new(
                    device,
                    "contact shadow maps",
                    MAP_FORMAT,
                    size,
                    maps,
                ))
            });
        let clusters = &self.contact_shadows.clusters;
        let set_views = &clusters[index].views[set * DIRECTIONS..(set + 1) * DIRECTIONS];
        let n = BATCH.min(DIRECTIONS - first);
        let views = &set_views[first..first + n];
        let stride = self.draws.stride;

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

        // The splats alone: those any of the cluster's maps sees, listed once.
        if first == 0
            && let Some((renderer, splats)) = splats
        {
            renderer.cull_contact_shadows(device, queue, encoder, splats, splat_frame, set_views);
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
                    views,
                    &targets,
                    size,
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

        // All of them, kept for the mesh shader: the first set's in maps that
        // aren't shown yet, the others' next to it in those that are.
        let kept = match (set, &self.contact_shadows.shown) {
            (1.., Some(shown)) => &shown.maps,
            _ => gpu.work.as_ref().expect("made above"),
        };
        gpu.merge(encoder, set, &kept.layers[done_of_set..done_of_set + n]);

        let finished = done_of_set + n == maps;
        let up = self.contact_shadows.key.as_ref().map_or(Vec3::Z, |k| k.up);
        // Splats even out over their neighbours: one set is enough.
        if set == 0
            && let Some((renderer, splats)) = splats
        {
            let batch = ContactShadowBatch {
                views,
                up,
                cell: pool_cell(set_views),
                clusters: cluster_boxes(clusters),
                cluster: (index, count),
                first: first == 0,
                last: first + n == DIRECTIONS,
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
        self.contact_shadows.done = done + n;

        if finished && set > 0 {
            if let Some(shown) = &mut self.contact_shadows.shown {
                shown.sky.params[3] = (set + 1) as f32;
            }
        } else if finished && let Some(maps) = gpu.work.take() {
            let before = self.contact_shadows.shown.replace(Shown {
                // The strength is set each frame.
                sky: GpuSky::with_sets(&self.contact_shadows.clusters, up, DIRECTIONS, SETS),
                splats: splats.as_ref().map(|(_, gpu)| gpu.id()),
                maps,
            });
            // The next run's, if they fit.
            gpu.work = before.map(|shown| shown.maps);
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
            boxes: Vec::new(),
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
            casters.boxes.push(CasterBox { lo, hi });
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

    fn contact_shadow_gpu(&self, device: &wgpu::Device, size: u32) -> ContactShadowGpu {
        let temp = |label, format| Maps::new(device, label, format, size, BATCH);
        let mesh_temp = temp("contact shadow meshes", TEMP_FORMAT);
        let splat_temp = temp("contact shadow splats", TEMP_FORMAT);
        let added_temp = temp("contact shadow added splats", TEMP_FORMAT);
        let added_ids = temp("contact shadow added splat ids", SURFACE_IDS_FORMAT);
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
            work: None,
            lights,
            draws,
            draw_group,
            merge_pipeline,
            merge_groups,
        }
    }
}
