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
//! - Meshes get the occlusion by everything: their shader (`sky_visibility`
//!   in `pbr.wgsl`) samples the maps of meshes and splats merged, which are
//!   kept in a texture array, and darkens the environment light.
//!
//! Directions are worked through [`BATCH`] per frame, and the result only
//! replaces the shown one once all clusters are done (the maps are there
//! twice), so edits don't make the shadows flicker. For meshes, more [`SETS`]
//! of directions then refine what's shown. Anything that moves what's drawn starts
//! over, and none is worked on while it keeps moving or the user is at it
//! ([`SceneFrame::interacting`]).

use bytemuck::Zeroable;
use glam::{Mat4, Vec3};
use gw_core::bounds::box_corners;
use gw_core::mesh::Id;
use gw_core::sampling::GOLDEN_ANGLE;

use super::clusters::{CasterBox, clusters};
use super::draws::DrawUniform;
use super::frame::FrameBindings;
use super::shadows::draw_casters;
use super::sun::SplatKey;
use super::{MeshDraw, SceneFrame, SceneRenderer};
use crate::selection::SURFACE_IDS_FORMAT;
use crate::splat::contact_shadows::{ClusterBoxes, OccluderTargets};
use crate::splat::{self, ContactShadowBatch, FrameParams, GpuSplats, SkyView, SplatRenderer};

/// Sky directions sampled at once: for splats, and by each pixel of a mesh.
pub(super) const DIRECTIONS: usize = 64;
/// Sets of so many directions, each between the others'. A mesh's pixel takes
/// one of the sets, and averages with those next to it, which take the others
/// (`quad_average` in `mesh.wgsl`): under a roof few directions see the sky,
/// and with one set each of those draws an outline of its own on the floor.
const SETS: usize = 4;
/// A kept map holds a direction of each set, side by side in so many rows.
const TILES: u32 = 2;
/// How far the sets are turned from one another, which puts their directions
/// about as far apart as as many spread evenly.
const SET_TURN: f32 = 1.728;
/// Most clusters: texture arrays have at most 256 layers in WebGPU.
const MAX_CLUSTERS: usize = splat::contact_shadows::MAX_CLUSTERS;
/// The most maps the mesh shader's `sky_visibility` takes, of all clusters.
const MAX_MAPS: usize = DIRECTIONS * SETS * MAX_CLUSTERS;
/// Sky directions it takes at most (the maps other crates ask for have more
/// than the viewport's).
pub(super) const MAX_DIRECTIONS: usize = 128;
/// Directions worked out per frame.
const BATCH: usize = splat::contact_shadows::MAX_BATCH;

/// Width and height of each direction's depth map as splats are shaded by it,
/// with so many clusters, and of the kept maps, where [`SETS`] share one. The
/// kept maps, twice (shown and worked on), take 67 MB for one cluster, 134 for two, and at the
/// smaller size 113 for three and 151 for four.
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

/// Mirrors `SkyView` in `frame.wgsl`: a view's matrix, without what the others
/// say already: each pixel of a mesh reads one per direction.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct GpuSkyView {
    x: [f32; 4],
    y: [f32; 4],
    dir: [f32; 4],
}

impl GpuSkyView {
    fn new(view: &SkyView) -> Self {
        let matrix = view.matrix();
        // Depth is (eye − p) · dir / far: its row's offset is eye · dir / far.
        let eye = matrix.row(2).w * view.far;
        Self {
            x: matrix.row(0).to_array(),
            y: matrix.row(1).to_array(),
            dir: view.dir.extend(eye).to_array(),
        }
    }
}

/// Mirrors `Sky` in `frame.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct GpuSky {
    /// A cluster's maps after the other's, a set's after the other's.
    views: [GpuSkyView; MAX_MAPS],
    /// Directions of each cluster in a set (0 = off), strength, clusters, and
    /// sets that are done.
    params: [f32; 4],
    /// The up axis, and rows of tiles in a map.
    up: [f32; 4],
    /// `hi`'s last: the depth range of the cluster's maps.
    clusters: ClusterBoxes,
}

impl GpuSky {
    /// The maps of `clusters` (as many views each, at most [`MAX_DIRECTIONS`])
    /// at `strength`, around the up axis `up`: a direction in each.
    pub(super) fn new(clusters: &[Cluster], up: Vec3, strength: f32) -> Self {
        let views = clusters.first().map_or(0, |c| c.views.len());
        let mut uniform = Self::with_sets(clusters, up, views, 1);
        uniform.params[1] = strength;
        uniform
    }

    /// The same at full strength, for `sets` of so many `directions` tiled in the maps, the
    /// first of which is done.
    fn with_sets(clusters: &[Cluster], up: Vec3, directions: usize, sets: usize) -> Self {
        let mut uniform = Self::zeroed();
        let of_set = |set| {
            let range = set * directions..(set + 1) * directions;
            clusters.iter().flat_map(move |c| &c.views[range.clone()])
        };
        for (slot, view) in uniform.views.iter_mut().zip((0..sets).flat_map(of_set)) {
            *slot = GpuSkyView::new(view);
        }
        let tiles = if sets > 1 { TILES } else { 1 };
        uniform.params = [directions as f32, 1.0, clusters.len() as f32, 1.0];
        uniform.up = up.extend(tiles as f32).to_array();
        uniform.clusters = cluster_boxes(clusters);
        uniform
    }
}

/// Casters that stand together, and the sky's views of them.
pub(super) struct Cluster {
    /// The box around the casters.
    pub(super) casters: CasterBox,
    /// A set's after the other's, all with the same depth range.
    pub(super) views: Vec<SkyView>,
}

/// The casters' boxes, as the shaders find what's nearest to which.
fn cluster_boxes(clusters: &[Cluster]) -> ClusterBoxes {
    let mut boxes = ClusterBoxes::zeroed();
    for (i, c) in clusters.iter().take(MAX_CLUSTERS).enumerate() {
        boxes.lo[i] = c.casters.lo.extend(c.casters.size()).to_array();
        let far = c.views.first().map_or(1.0, |v| v.far);
        boxes.hi[i] = c.casters.hi.extend(far).to_array();
    }
    boxes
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

/// A texture array, with a view of each layer and of all of them.
struct Maps {
    layers: Vec<wgpu::TextureView>,
    array: wgpu::TextureView,
    size: u32,
}

impl Maps {
    /// `count` maps of `size` × `size`.
    fn new(
        device: &wgpu::Device,
        label: &str,
        format: wgpu::TextureFormat,
        size: u32,
        count: usize,
    ) -> Self {
        let count = count as u32;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: size,
                height: size,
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
        Self {
            layers,
            array,
            size,
        }
    }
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
    /// What the mesh shader reads; rewritten every frame.
    pub(super) uniform: wgpu::Buffer,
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
    uniform: GpuSky,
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
        let uniform = |label| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: size_of::<GpuSky>() as u64,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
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

/// Contact shadows' directions, a set after the other: each is a spiral as
/// [`hemisphere_direction`]'s, a bit higher than the last one and turned.
fn set_directions(up: Vec3) -> impl Iterator<Item = Vec3> {
    (0..SETS * DIRECTIONS).map(move |i| {
        let (set, k) = (i / DIRECTIONS, i % DIRECTIONS);
        let height = (k as f32 + (set as f32 + 0.5) / SETS as f32) / DIRECTIONS as f32;
        spiral(height, k as f32 * GOLDEN_ANGLE + set as f32 * SET_TURN, up)
    })
}

/// Direction `k` of `n`, spread evenly over the hemisphere around `up`
/// (a Fibonacci spiral: equal heights cut equal areas of a sphere).
pub(super) fn hemisphere_direction(k: usize, n: usize, up: Vec3) -> Vec3 {
    spiral((k as f32 + 0.5) / n as f32, k as f32 * GOLDEN_ANGLE, up)
}

/// The direction `z` up the `up` axis, turned `phi` around it.
fn spiral(z: f32, phi: f32, up: Vec3) -> Vec3 {
    let (a, b) = up.any_orthonormal_pair();
    let r = (1.0 - z * z).max(0.0).sqrt();
    (up * z + (a * phi.cos() + b * phi.sin()) * r).normalize()
}

/// The views of the box `region` from each of `directions`, in maps
/// `map_size` texels wide. They see what's up to `reach` outside the box
/// towards the sky, and nothing farther out.
pub(super) fn sky_views(
    region: &CasterBox,
    up: Vec3,
    reach: f32,
    directions: impl IntoIterator<Item = Vec3>,
    map_size: u32,
) -> Vec<SkyView> {
    let (lo, hi) = (region.lo, region.hi);
    let center = (lo + hi) * 0.5;
    let reach = reach.max(0.0);
    // The other way there's room for the ground the box shades: twice the
    // sphere around it at least, the same for all.
    let far = reach + 2.0 * region.size();
    (directions.into_iter().enumerate())
        .map(|(k, dir)| {
            // How far the box extends towards the sky.
            let extent = ((hi - lo) * 0.5).dot(dir.abs()).max(1e-3);
            let hint = if dir.dot(up).abs() > 0.99 {
                up.any_orthonormal_vector()
            } else {
                up
            };
            let eye = center + dir * (extent + reach);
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
    /// Whether the splats' contact shadows are worked out for what was last
    /// drawn, or aren't worked out at all: what waits for them to settle asks.
    /// (The first set is theirs; the others only refine the meshes'.)
    pub fn splat_contact_shadows_settled(&self) -> bool {
        let s = &self.contact_shadows;
        s.key.is_none() || (s.done >= s.clusters.len() * DIRECTIONS && !s.moving)
    }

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
        let mut uniform = GpuSky::zeroed();
        let mut splat_strength = 0.0;
        if let Some(shown) = &self.contact_shadows.shown {
            uniform = shown.uniform;
            uniform.params[1] = settings.strength;
            if shown.splats == splat_id {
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
                &self.contact_shadows.uniform,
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
            sky_buffer: &self.contact_shadows.uniform,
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

        // All of them, kept for the mesh shader.
        // The first set's go in maps that aren't shown yet, the others' next to
        // it in those that are.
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
                shown.uniform.params[3] = (set + 1) as f32;
            }
        } else if finished && let Some(maps) = gpu.work.take() {
            let before = self.contact_shadows.shown.replace(Shown {
                // The strength is set each frame.
                uniform: GpuSky::with_sets(&self.contact_shadows.clusters, up, DIRECTIONS, SETS),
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
    depth_pass_with(encoder, label, target, wgpu::LoadOp::Clear(1.0))
}

fn depth_pass_with<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    label: &str,
    target: &wgpu::TextureView,
    load: wgpu::LoadOp<f32>,
) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: target,
            depth_ops: Some(wgpu::Operations {
                load,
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
    fn sets_of_directions_lie_between_each_other() {
        let dirs: Vec<Vec3> = set_directions(Vec3::Z).collect();
        assert!(dirs.iter().all(|d| d.z > 0.0 && d.is_normalized()));
        let mean = dirs.iter().sum::<Vec3>() / dirs.len() as f32;
        assert!((mean.z - 0.5).abs() < 0.01, "{mean}");
        // The nearest other is about as far as in one spiral of them all.
        let nearest = |dirs: &[Vec3]| {
            let of = |i: usize| {
                let others = (0..dirs.len()).filter(move |&j| j != i);
                others.map(move |j| dirs[i].angle_between(dirs[j]))
            };
            let least = (0..dirs.len()).map(|i| of(i).fold(f32::INFINITY, f32::min));
            least.sum::<f32>() / dirs.len() as f32
        };
        let n = dirs.len();
        let spiral: Vec<Vec3> = (0..n)
            .map(|k| hemisphere_direction(k, n, Vec3::Z))
            .collect();
        let (sets, spiral) = (nearest(&dirs), nearest(&spiral));
        assert!(sets > 0.8 * spiral, "{sets} vs {spiral}");
    }

    /// The shader's version of a view's matrix (`sky_lookup` in `pbr.wgsl`).
    #[test]
    fn a_gpu_view_says_what_its_matrix_does() {
        let region = CasterBox {
            lo: Vec3::new(-3.0, 1.0, -2.0),
            hi: Vec3::new(4.0, 3.0, 9.0),
        };
        for view in sky_views(&region, Vec3::Y, 5.0, set_directions(Vec3::Y), 512) {
            let gpu = GpuSkyView::new(&view);
            for p in box_corners(region.lo, region.hi) {
                let row = |r: [f32; 4]| glam::Vec4::from(r).dot(p.extend(1.0));
                let depth = (gpu.dir[3] - view.dir.dot(p)) / view.far;
                let found = Vec3::new(row(gpu.x), row(gpu.y), depth);
                let expected = view.matrix().project_point3(p);
                assert!(found.abs_diff_eq(expected, 1e-4), "{found} vs {expected}");
            }
        }
    }

    #[test]
    fn maps_fit_the_box_seen_from_each_direction() {
        // A flat 10 × 10 × 0.2 deck (Z up): its size is ~7.07, so the box is
        // grown by ~3.54 on every side, to 17.1 × 17.1 × 7.3. The sphere
        // around that would need maps 24.6 wide. From the top direction (7°
        // off vertical, so the box's height adds a little) ~18 is enough.
        let deck = CasterBox {
            lo: Vec3::new(-5.0, -5.0, 0.0),
            hi: Vec3::new(5.0, 5.0, 0.2),
        };
        let region = deck.grown();
        let dirs = (0..DIRECTIONS).map(|k| hemisphere_direction(k, DIRECTIONS, Vec3::Z));
        let views = sky_views(&region, Vec3::Z, 4.0 * deck.size(), dirs, 512);
        let top = &views[DIRECTIONS - 1];
        assert!(top.dir.z > 0.99);
        let width = top.texel * 512.0;
        assert!(width > 17.0 && width < 19.0, "{width}");
        // Every corner of the grown box is inside every map, in depth too.
        for view in &views {
            for c in box_corners(region.lo, region.hi) {
                let p = view.matrix().project_point3(c);
                assert!(p.abs().max_element() <= 1.0 + 1e-4, "{p}");
            }
        }
    }
}
