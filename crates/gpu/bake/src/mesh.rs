//! Baking lit meshes into splat colors on the GPU (`bake.wgsl`): each
//! sample placed by `gw_core::bake::place` is shaded with the mesh pass's own
//! lighting from many directions and fitted with degree-3 spherical
//! harmonics. The baked splats can then be trained against [`MeshViews`].

mod maps;
#[cfg(test)]
mod tests;
mod views;

use std::ops::Range;

use gw_core::SplatCloud;
use gw_core::bake::{BAKED_FLOATS, Placement, Sample, to_cloud};
use gw_core::mesh::Id;
use gw_core::primitive::SplatStyle;
use gw_core::views::ViewCamera;
use gw_gpu::readback::Mapping;
use gw_render::LayerParams;
use gw_render::scene::light_maps::ShownSplats;
use gw_render::scene::shading::{
    FrameCamera, TONE_MAPPING_SOURCE, lighting_source, mat3_padded, tone_mapping_mode,
};
use gw_render::scene::{Lighting, MeshDraw, SceneRenderer};

use self::maps::{SUN_SAMPLES, SunMaps, sky_maps, sun_maps};
pub use self::views::MeshViews;
#[cfg(all(test, windows))]
pub(crate) use self::views::shader_source as view_shader_source;
use self::views::{ViewLight, ViewPipelines};
use crate::fit::{directions, fit_table};

/// Samples per dispatch batch (and the size of the batch buffers).
const BATCH: usize = 1 << 16;
/// Dispatches (parts) per batch.
const MAX_JOBS: usize = 64;

/// What [`Baker::start`] bakes, and the light it bakes in.
pub struct BakeInput<'a> {
    /// The surface samples to bake, from `gw_core::bake::place` on a layer
    /// drawn with `layer`.
    pub placement: Placement,
    pub layer: &'a LayerParams,
    /// The meshes casting the sun's shadows.
    pub shadow_casters: &'a [MeshDraw],
    /// The light, as the mesh pass lights the meshes. Its contact shadows are
    /// baked in as strong as they're shown, from more directions than the
    /// viewport's; `layer` has to receive them.
    pub lighting: &'a Lighting,
    pub settings: &'a BakeSettings,
    /// Cameras to draw `drawn` from, lit as the splats are baked
    /// ([`Baked::views`]): for training the splats against.
    pub views: &'a [ViewCamera],
    /// The baked layer's meshes, for `views`.
    pub drawn: &'a [MeshDraw],
    /// The scene's splats, to block the sun and the sky as they do for
    /// meshes in the viewport: those of shown layers casting contact
    /// shadows. The sun's maps reach out to `lighting`'s
    /// [`Lighting::splat_shadow_region`], the sky's as far as its
    /// [`Lighting::contact_shadows`] reach.
    pub splats: Option<ShownSplats<'a>>,
}

/// How a bake turns light into splats.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BakeSettings {
    /// Materials are shaded at least this rough: sharper highlights than
    /// degree-3 SH can hold ring, so they're blurred instead.
    pub min_roughness: f32,
    /// The sun's angular diameter in degrees: its shadows' edges get as soft
    /// as a disc that size makes them (0 = a point, hard edges). The real
    /// sun is 0.53°; haze makes it look bigger.
    pub sun_size: f32,
    pub style: SplatStyle,
}

impl Default for BakeSettings {
    fn default() -> Self {
        Self {
            min_roughness: 0.5,
            sun_size: 0.53,
            style: SplatStyle::default(),
        }
    }
}

/// Mirrors `BakeSample` in `bake.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct GpuSample {
    position: [f32; 4],
    rotation: [f32; 4],
    normal: [f32; 4],
    tangent: [f32; 4],
    uv: [f32; 4],
    footprint0: [f32; 4],
    footprint1: [f32; 4],
    color: [f32; 4],
}

impl From<&Sample> for GpuSample {
    fn from(s: &Sample) -> Self {
        let pair = |a: glam::Vec2, b: glam::Vec2| [a.x, a.y, b.x, b.y];
        Self {
            position: s
                .position
                .extend(f32::from(u8::from(s.two_sided)))
                .to_array(),
            rotation: s.rotation.to_array(),
            normal: s.normal.extend(0.0).to_array(),
            tangent: s.tangent.to_array(),
            uv: pair(s.uv[0], s.uv[1]),
            footprint0: pair(s.uv_footprint[0][0], s.uv_footprint[0][1]),
            footprint1: pair(s.uv_footprint[1][0], s.uv_footprint[1][1]),
            color: s.color.to_array(),
        }
    }
}

/// Mirrors `Bake` in `bake.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct BakeUniform {
    color: [[f32; 4]; 3],
    params: [f32; 4],
    range: [u32; 4],
}

/// Mirrors `BakeSun` in `bake_sun.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct SunUniform {
    matrices: [[[f32; 4]; 4]; SUN_SAMPLES],
    params: [f32; 4],
}

/// Bakes meshes into splats: what every bake shares, made on the first one.
/// It works with the one renderer it's first used with.
#[derive(Default)]
pub struct Baker {
    pipeline: Option<BakePipeline>,
    /// Draws the views, made on the first bake that asks for them.
    views: Option<ViewPipelines>,
}

/// The bake's pipeline and its fixed buffers. (Its fields are handles, which
/// a job keeps clones of.)
struct BakePipeline {
    pipeline: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
    directions: wgpu::Buffer,
    direction_count: u32,
}

/// `bake_sun.wgsl` with its bindings in group `group`.
fn bake_sun_source(group: u32) -> String {
    include_str!("mesh/bake_sun.wgsl").replace("BAKE_GROUP", &group.to_string())
}

/// The full source of `bake.wgsl`.
pub(crate) fn shader_source() -> String {
    lighting_source() + TONE_MAPPING_SOURCE + &bake_sun_source(2) + include_str!("mesh/bake.wgsl")
}

impl BakePipeline {
    fn new(device: &wgpu::Device, renderer: &SceneRenderer) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("bake.wgsl"),
            source: wgpu::ShaderSource::Wgsl(shader_source().into()),
        });
        let storage = |binding, read_only| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("bake"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: wgpu::BufferSize::new(size_of::<BakeUniform>() as u64),
                    },
                    count: None,
                },
                storage(1, true),
                storage(2, true),
                storage(3, false),
                storage(6, true),
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(size_of::<SunUniform>() as u64),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let [frame, material, _] = renderer.shading_layouts();
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("bake"),
            bind_group_layouts: &[Some(frame), Some(material), Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("bake"),
            layout: Some(&pipeline_layout),
            module: &module,
            entry_point: Some("bake_main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let table = directions();
        let directions = wgpu::util::DeviceExt::create_buffer_init(
            device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("bake directions"),
                contents: bytemuck::cast_slice(&table),
                usage: wgpu::BufferUsages::STORAGE,
            },
        );
        Self {
            pipeline,
            layout,
            directions,
            direction_count: table.len() as u32,
        }
    }
}

/// One dispatch: a run of a part's samples.
struct Dispatch {
    /// Index into `Placement::parts`.
    part: usize,
    /// Samples in `Placement::samples`.
    start: usize,
    end: usize,
}

/// Dispatches sent to the GPU together: they cover `samples`, which fit in
/// the batch buffers.
struct Batch {
    samples: Range<usize>,
    dispatches: Vec<Dispatch>,
}

/// Splits the parts with uploaded materials into batches of dispatches.
fn batches(placement: &Placement, materials: impl Fn(Id) -> bool) -> Vec<Batch> {
    let mut dispatches = Vec::new();
    for (i, part) in placement.parts.iter().enumerate() {
        if !materials(part.material.id) {
            continue;
        }
        let mut start = part.samples.start;
        while start < part.samples.end {
            let end = (start + BATCH).min(part.samples.end);
            dispatches.push(Dispatch {
                part: i,
                start,
                end,
            });
            start = end;
        }
    }
    let mut batches = Vec::new();
    let mut dispatches = dispatches.into_iter().peekable();
    // `next_if` takes as many consecutive dispatches as fit.
    while let Some(first) = dispatches.next() {
        let start = first.start;
        let mut batch = vec![first];
        while batch.len() < MAX_JOBS
            && let Some(next) = dispatches.next_if(|d| d.end - start <= BATCH)
        {
            batch.push(next);
        }
        batches.push(Batch {
            samples: start..batch[batch.len() - 1].end,
            dispatches: batch,
        });
    }
    batches
}

/// A bake in progress, from [`Baker::start`]. Each
/// [`BakeJob::step`] reads back a finished batch and sends the next one, so
/// the UI keeps running while the GPU works; it also works on the web, where
/// waiting for the GPU isn't possible.
pub struct BakeJob {
    pipeline: wgpu::ComputePipeline,
    direction_count: u32,
    placement: Placement,
    layer: LayerParams,
    settings: BakeSettings,
    /// Exposure factor and tone mapping mode, as `bake.wgsl` takes them.
    exposure: f32,
    tone: f32,
    batches: Vec<Batch>,
    /// The next batch to send.
    next: usize,
    /// The batch on the GPU and the status of mapping its output.
    in_flight: Option<(usize, Mapping)>,
    /// Samples read back so far, for progress.
    done: usize,
    total: usize,
    /// `BAKED_FLOATS` per sample, filled in as batches come back.
    baked: Vec<f32>,
    frame_group: wgpu::BindGroup,
    gpu: BakeBuffers,
    /// What draws the views asked for.
    views: Option<MeshViews>,
}

/// A bake job's buffers and the bind group of them, with its parameters
/// one every `stride` bytes of `uniforms`, a batch's samples in, and its
/// output read back through `staging`.
struct BakeBuffers {
    stride: u64,
    bind_group: wgpu::BindGroup,
    uniforms: wgpu::Buffer,
    samples: wgpu::Buffer,
    output: wgpu::Buffer,
    staging: wgpu::Buffer,
}

impl BakeBuffers {
    /// Bound with `bake`'s directions and the sun's maps a bake lights by,
    /// for `settings`' style.
    fn new(
        device: &wgpu::Device,
        bake: &BakePipeline,
        settings: &BakeSettings,
        sun: &SunMaps,
    ) -> Self {
        let stride = u64::from(device.limits().min_uniform_buffer_offset_alignment)
            .max(size_of::<BakeUniform>() as u64);
        let buffer = |label, size: u64, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        use wgpu::BufferUsages as U;
        let uniforms = buffer(
            "bake params",
            stride * MAX_JOBS as u64,
            U::UNIFORM | U::COPY_DST,
        );
        let samples = buffer(
            "bake samples",
            (BATCH * size_of::<GpuSample>()) as u64,
            U::STORAGE | U::COPY_DST,
        );
        let out_size = (BATCH * BAKED_FLOATS * 4) as u64;
        let output = buffer("bake output", out_size, U::STORAGE | U::COPY_SRC);
        let staging = buffer("bake staging", out_size, U::MAP_READ | U::COPY_DST);
        let fit = wgpu::util::DeviceExt::create_buffer_init(
            device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("bake fit"),
                contents: bytemuck::cast_slice(&fit_table(settings.style.thickness)),
                usage: U::STORAGE,
            },
        );
        let bake_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("bake"),
            layout: &bake.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &uniforms,
                        offset: 0,
                        size: wgpu::BufferSize::new(size_of::<BakeUniform>() as u64),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: samples.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: bake.directions.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: output.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: sun.uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(&sun.maps),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: fit.as_entire_binding(),
                },
            ],
        });
        Self {
            stride,
            bind_group: bake_group,
            uniforms,
            samples,
            output,
            staging,
        }
    }
}

/// What a bake makes: its splats, and what draws the views of the mesh
/// asked for with it ([`BakeInput::views`]), if any were.
pub struct Baked {
    pub cloud: SplatCloud,
    pub views: Option<MeshViews>,
}

impl Baker {
    /// Starts baking the meshes under `input`'s placement into splats. The
    /// meshes must have been uploaded to `renderer`
    /// ([`SceneRenderer::sync_meshes`]); parts whose material isn't are left
    /// out. Run it with [`BakeJob::step`].
    pub fn start(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        renderer: &mut SceneRenderer,
        mut input: BakeInput<'_>,
    ) -> BakeJob {
        input.splats = input.splats.filter(ShownSplats::cast);
        let sun = sun_maps(device, queue, renderer, &mut input);
        let sky = sky_maps(device, queue, renderer, &mut input);
        let BakeInput {
            placement,
            layer,
            lighting,
            settings,
            views,
            drawn,
            ..
        } = input;
        let exposure = lighting.exposure.exp2();
        let tone = tone_mapping_mode(lighting.tone_mapping) as f32;
        let views = (!views.is_empty()).then(|| {
            let light = ViewLight {
                lighting,
                sun: &sun,
                sky: &sky,
                params: [exposure, tone, settings.min_roughness],
            };
            let pipelines = self
                .views
                .get_or_insert_with(|| ViewPipelines::new(device, renderer));
            MeshViews::new(device, queue, renderer, pipelines, views, drawn, &light)
        });
        let bake = self
            .pipeline
            .get_or_insert_with(|| BakePipeline::new(device, renderer));
        // The frame's sun has no shadows: the bake's own maps have them.
        let frame_group = renderer.frame_group(device, lighting, &FrameCamera::NONE, &sky);
        let gpu = BakeBuffers::new(device, bake, settings, &sun);

        let batches = batches(&placement, |id| renderer.material_group(id).is_some());
        let total = batches.iter().map(|b| b.samples.len()).sum();
        BakeJob {
            pipeline: bake.pipeline.clone(),
            direction_count: bake.direction_count,
            baked: vec![0.0; placement.samples.len() * BAKED_FLOATS],
            placement,
            layer: layer.clone(),
            settings: *settings,
            exposure,
            tone,
            batches,
            next: 0,
            in_flight: None,
            done: 0,
            total,
            frame_group,
            gpu,
            views,
        }
    }

    /// Bakes as [`Baker::start`] does, waiting for the GPU. Not for the web,
    /// where waiting isn't possible.
    pub fn bake(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        renderer: &mut SceneRenderer,
        input: BakeInput<'_>,
    ) -> Result<Baked, String> {
        let mut job = self.start(device, queue, renderer, input);
        loop {
            if let Some(baked) = job.step(device, queue, renderer)? {
                return Ok(baked);
            }
            device
                .poll(wgpu::PollType::wait_indefinitely())
                .map_err(|e| e.to_string())?;
        }
    }
}

impl BakeJob {
    /// The fraction of the bake's samples read back.
    pub fn fraction(&self) -> f32 {
        self.done as f32 / self.total.max(1) as f32
    }

    /// Advances the bake without waiting: reads back the batch on the GPU if
    /// it's done and sends the next one. Returns the splats once all batches
    /// are back, and what draws the views asked for. `renderer` must be the
    /// one that started the bake.
    pub fn step(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        renderer: &SceneRenderer,
    ) -> Result<Option<Baked>, String> {
        if let Some((index, mapping)) = &self.in_flight {
            match mapping.poll(device) {
                None => return Ok(None),
                Some(false) => return Err("Reading the bake back from the GPU failed.".into()),
                Some(true) => {}
            }
            let range = self.batches[*index].samples.clone();
            let bytes = (range.len() * BAKED_FLOATS * 4) as u64;
            {
                let view = self
                    .gpu
                    .staging
                    .get_mapped_range(..bytes)
                    .map_err(|e| e.to_string())?;
                self.baked[range.start * BAKED_FLOATS..range.end * BAKED_FLOATS]
                    .copy_from_slice(bytemuck::cast_slice(&view));
            }
            self.gpu.staging.unmap();
            self.done += range.len();
            self.in_flight = None;
        }
        if self.next < self.batches.len() {
            self.send(device, queue, renderer)?;
            return Ok(None);
        }
        let cloud = to_cloud(&self.placement, &self.baked, &self.settings.style);
        Ok(Some(Baked {
            cloud,
            views: self.views.take(),
        }))
    }

    /// Sends batch `next` to the GPU and starts mapping its output.
    fn send(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        renderer: &SceneRenderer,
    ) -> Result<(), String> {
        let index = self.next;
        self.next += 1;
        let batch = &self.batches[index];
        let first = batch.samples.start;
        let gpu: Vec<GpuSample> = self.placement.samples[batch.samples.clone()]
            .iter()
            .map(GpuSample::from)
            .collect();
        queue.write_buffer(&self.gpu.samples, 0, bytemuck::cast_slice(&gpu));
        let stride = self.gpu.stride as usize;
        let mut params = vec![0u8; stride * batch.dispatches.len()];
        for (k, d) in batch.dispatches.iter().enumerate() {
            let part = &self.placement.parts[d.part];
            let uniform = BakeUniform {
                color: mat3_padded(self.layer.color * part.tint),
                params: [
                    self.layer.opacity * part.opacity,
                    self.exposure,
                    self.tone,
                    self.settings.min_roughness,
                ],
                range: [
                    (d.start - first) as u32,
                    (d.end - d.start) as u32,
                    self.direction_count,
                    0,
                ],
            };
            params[k * stride..k * stride + size_of::<BakeUniform>()]
                .copy_from_slice(bytemuck::bytes_of(&uniform));
        }
        queue.write_buffer(&self.gpu.uniforms, 0, &params);

        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.frame_group, &[]);
            for (k, d) in batch.dispatches.iter().enumerate() {
                let id = self.placement.parts[d.part].material.id;
                let material = renderer
                    .material_group(id)
                    .ok_or("A material of the mesh was removed during the bake.")?;
                pass.set_bind_group(1, material, &[]);
                pass.set_bind_group(2, &self.gpu.bind_group, &[(k * stride) as u32]);
                pass.dispatch_workgroups((d.end - d.start).div_ceil(64) as u32, 1, 1);
            }
        }
        let bytes = (batch.samples.len() * BAKED_FLOATS * 4) as u64;
        encoder.copy_buffer_to_buffer(&self.gpu.output, 0, &self.gpu.staging, 0, bytes);
        queue.submit([encoder.finish()]);
        self.in_flight = Some((index, Mapping::read(&self.gpu.staging, ..bytes)));
        Ok(())
    }
}
