//! Drawing splat clouds: [`SplatRenderer`], the pipelines every cloud
//! shares (projection, the depth sort, the draw, selection and picking), and
//! [`GpuSplats`], one cloud's buffers on the GPU.

use glam::{Mat4, Vec3};
use gw_core::{DepthLimit, SelectionShape, ShaderColors};
use gw_gpu::compute::dispatch_size;
use gw_gpu::radix_sort::{RadixSorter, SortBuffers};

use self::draw::nearest_pipelines;
pub use self::frame::{DEFAULT_SELECTION_COLOR, FrameParams};
use crate::attributes::{AttributeBuffers, AttributePipelines, SplatLayout};
use crate::filter::{ColorDraw, FilterInputs, FilterPipelines};
use crate::pick::{PickBuffers, PickPipeline};
use crate::placement::{LatticePoints, LayerGpu, Placement, layer_table};
use crate::relight::RelightGpu;
use crate::selection::{SelectFrame, SelectPipeline, SelectionBuffers, SurfaceKey};
use crate::target::{COVER, UNDER, ViewportTarget};
use crate::values::SplatValues;

pub(crate) mod contact_shadows;
mod draw;
mod frame;
mod layouts;
pub mod preview;
mod queries;
pub(crate) mod sh_parts;
pub mod shading;
pub(crate) mod sky_light;
mod soft;
pub(crate) mod sun;
mod tints;
mod upload;

pub(crate) use self::contact_shadows::ContactShadowBatch;
use self::layouts::{PassGroups, draw_layout, no_occluder, splat_layout};
use self::preview::{PreviewInputs, PreviewStage, RecolorGpu, SplatPreview};
use self::sh_parts::ShParts;
pub(crate) use self::sun::SUN_MAP_SIZE;
use self::tints::TintTable;
pub use self::tints::{FrameTints, MAX_TINTS};
use self::upload::StateHashes;
pub use self::upload::UploadError;
pub use crate::selection::{NO_SURFACE, SURFACE_DEPTH_FORMAT, SURFACE_FORMAT};

/// The WGSL of the splat passes.
pub(crate) const SOURCE: &str = concat!(
    include_str!("project.wgsl"),
    include_str!("scene/tonemap.wgsl"),
    include_str!("splat.wgsl")
);

/// Format of the splats' depth maps.
pub(crate) const OCCLUDER_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// One sky direction's depth map: an orthographic view looking down from
/// that direction.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SkyView {
    pub view: Mat4,
    pub proj: Mat4,
    /// Unit vector towards the sky.
    pub dir: Vec3,
    /// Depth range of the map: depth 1 is this far from the eye.
    pub far: f32,
    /// Texel size in world units (the larger side, if they aren't square).
    pub texel: f32,
    /// Seeds the random choices of its occluder pass (`fs_occluder`), so
    /// each direction makes different ones.
    pub seed: u32,
}

impl SkyView {
    pub(crate) fn matrix(&self) -> Mat4 {
        self.proj * self.view
    }
}

impl GpuSplats {
    /// Identifies this upload: unique among all of them, and another one
    /// once the buffers are replaced.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Bumped by every change of the splats or their state.
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    /// Bumped by changes that move, show or hide splats, but not by
    /// selecting or locking them.
    pub(crate) fn placement(&self) -> u64 {
        self.placement
    }
}

/// Mirrors `Uniforms` in `splat.wgsl`. `#[repr(C)]` fixes the field layout and
/// `Pod` lets bytemuck view the struct as plain bytes for upload.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Uniforms {
    view: [[f32; 4]; 4],
    proj: [[f32; 4]; 4],
    eye: [f32; 4],
    viewport: [f32; 2],
    occlusion: [f32; 2],
    flags: [u32; 4],
    selection: [u32; 4],
    // Depth range to show: near, far, 1 = on, unused.
    range: [f32; 4],
    // The stroke's color, strength (`RecolorGpu`).
    recolor: [f32; 4],
    // Its opacity, kind of color, 1 = weighted, flatten.
    recolor_goal: [f32; 4],
    // The selection's color (sRGB), unused.
    selection_color: [f32; 4],
    // Contact shadow strength; depth-map units per world unit (occluder pass).
    sky: [f32; 4],
    // Splat count, workgroups per row of a dispatch over them, where the
    // projected records start, workgroups the splats take.
    prepass: [u32; 4],
    // The ground grid's plane, positive on the camera's side (or 0).
    grid_plane: [f32; 4],
    tints: TintTable,
    relight: RelightGpu,
    place: Placement,
    lattice: LatticePoints,
}

/// GPU pipeline state shared by every splat cloud.
pub struct SplatRenderer {
    pipeline: wgpu::RenderPipeline,
    /// `pipeline` depth-tested against a [`ViewportTarget`]'s marks.
    marked_pipeline: wgpu::RenderPipeline,
    /// Dims a layer by the splats covering it ([`Self::paint_cover`]).
    cover_pipeline: wgpu::RenderPipeline,
    /// Draws a surface image ([`Self::paint_surface`]).
    surface_pipeline: wgpu::RenderPipeline,
    /// Draws the selection's surface image and the splat each pixel shows.
    surface_ids_pipeline: wgpu::RenderPipeline,
    /// Draws splats into a sky direction's depth map (contact shadows).
    occluder_pipeline: wgpu::RenderPipeline,
    /// The same, and which splat each texel shows.
    occluder_ids_pipeline: wgpu::RenderPipeline,
    /// Lists and shades splats for the contact shadows.
    contact_shadows: contact_shadows::ContactShadowPipelines,
    bind_group_layout: wgpu::BindGroupLayout,
    /// Group 1: the meshes' view depth, which hides splats behind them.
    occluder_layout: wgpu::BindGroupLayout,
    /// Bound when there are no meshes.
    no_occluder: wgpu::BindGroup,
    /// Group 2 without the sun's shadow map (`splat/sun.rs`): for the
    /// render pipelines and for `cs_project`.
    no_sun: wgpu::BindGroup,
    no_sun_project: wgpu::BindGroup,
    /// Group 3 without soft selection's field (`splat/soft.rs`): for the
    /// render pipelines and for `cs_project`.
    no_soft: wgpu::BindGroup,
    no_soft_project: wgpu::BindGroup,
    sun_sampler: wgpu::Sampler,
    /// Bound in group 2 for maps the splats don't have.
    stand_ins: sun::StandIns,
    /// Works out the splats' sky occlusion for relighting.
    sky_light: sky_light::SkyLightPipeline,
    uniforms: wgpu::Buffer,
    srgb_target: bool,
    /// The format of the targets [`SplatRenderer::paint`] draws into.
    target_format: wgpu::TextureFormat,
    /// The main draw's group 0 (`vs_projected`).
    draw_layout: wgpu::BindGroupLayout,
    /// Kept for pipelines made on demand ([`SplatRenderer::depth_pipeline`]).
    shader: wgpu::ShaderModule,
    draw_pipeline_layout: wgpu::PipelineLayout,
    /// Shade the splats and list the drawn ones (`cs_project`,
    /// `cs_offsets`, `cs_compact`).
    project_pipeline: wgpu::ComputePipeline,
    offsets_pipeline: wgpu::ComputePipeline,
    compact_pipeline: wgpu::ComputePipeline,
    sorter: RadixSorter,
    select: SelectPipeline,
    pick: PickPipeline,
    attributes: AttributePipelines,
    /// Plugins' WGSL filters.
    filters: FilterPipelines,
    /// Group 0 of previews' passes.
    preview_layout: wgpu::BindGroupLayout,
    /// Most bytes of SH in one buffer, below what the device can bind.
    sh_part_bytes: u64,
}

/// A splat cloud uploaded to the GPU, plus what's needed to keep it sorted.
///
/// Buffers may hold more splats than are drawn (`capacity` ≥ `count`), so
/// splats can be appended, and appends undone, without new buffers.
pub struct GpuSplats {
    /// Unique among all uploads, so results computed for another one (or
    /// for these buffers before they were replaced) aren't mistaken for
    /// this one's.
    id: u64,
    count: u32,
    capacity: u32,
    /// The cloud's `sh_rest_count` when uploaded. If it changes, the SH data
    /// has a different layout and everything is uploaded again.
    sh_rest_count: usize,
    sh_degree: u32,
    sh_words: u32,
    centers: wgpu::Buffer,
    covs: wgpu::Buffer,
    sh: ShParts,
    /// Of shading and listing the drawn splats (`cs_project`, `cs_offsets`,
    /// `cs_compact`) and drawing them. The working buffer `group_counts` in
    /// `splat.wgsl` lives only in these, which keep it alive.
    groups: PassGroups,
    /// Mirror of `gw_core::Document::state`, four splats per word.
    state: wgpu::Buffer,
    selection: SelectionBuffers,
    pick: PickBuffers,
    /// Selecting by attributes, and histograms of them.
    attributes: AttributeBuffers,
    /// A plugin's per-splat values being worked out or read back.
    values: Option<SplatValues>,
    /// Sorts the drawn splats back to front (keys and indices from `cs_compact`).
    sort: SortBuffers,
    /// The main draw's arguments, written by `cs_offsets`.
    draw_args: wgpu::Buffer,
    /// `projected_out`, for plugins' colors ([`FrameParams::colors`]).
    projected: wgpu::Buffer,
    /// What `projected` and the sort were made for; `None` makes them again.
    projected_for: Option<ProjectKey>,
    /// Bumped by every change of the splats or their state.
    generation: u64,
    /// Bumped by changes that can move, show or hide splats, but not by
    /// selecting or locking: what shadow maps of the splats depend on.
    placement: u64,
    /// Tells [`GpuSplats::write_state`] whether a write changed more than
    /// the selection.
    state_hashes: StateHashes,
    /// Which tint marks each splat ([`GpuSplats::write_tints`]): none those
    /// past its end.
    tints: Vec<u8>,
    /// Per-layer settings, rewritten every frame.
    layers: wgpu::Buffer,
    /// Contact shadows: per splat, four to a word, how much meshes darken
    /// it (0–255). Written by the contact shadows; drawn with `contact_strength`.
    pub(crate) contact_shade: wgpu::Buffer,
    pub(crate) contact_strength: f32,
    /// The contact shadows' working buffers, made on first use.
    contact_shadows: Option<contact_shadows::SplatContactShadows>,
    /// The sun's shadow map for relighting, if there is one.
    sun: Option<sun::SplatSun>,
    /// Each relit splat's sky occlusion, if it was worked out.
    sky_light: Option<sky_light::SplatSkyLight>,
    /// `cs_project`'s group 2 with the maps above (`None`: neither).
    relight_group: Option<wgpu::BindGroup>,
    /// Soft selection's field while a soft transform is previewed.
    soft: Option<soft::SplatSoft>,
    /// The splats relighting's maps draw, made on first use.
    relight_list: Option<sky_light::RelightList>,
    /// What previews' passes read, made on first use.
    preview: Option<PreviewInputs>,
}

/// What others do within [`SplatRenderer::prepare`].
struct Hooks<'a> {
    preview: Option<&'a mut dyn SplatPreview>,
    /// See [`SplatRenderer::prepare_staged`].
    between: &'a mut dyn FnMut(&mut wgpu::CommandEncoder),
}

/// Everything a frame's shading of the splats depends on: when the next
/// frame's is the same, last frame's list and sort are drawn again.
#[derive(PartialEq)]
struct ProjectKey {
    /// The [`Uniforms`]' bytes (camera, settings, previews, ...).
    uniforms: Vec<u8>,
    layers: Vec<LayerGpu>,
    generation: u64,
    colors: Option<ShaderColors>,
}

/// Entries in the layer table (layers and their crop volumes): layers
/// beyond this many share the last one's settings when drawn. Must match
/// `MAX_LAYERS` in `splat.wgsl`, which binds them as a uniform (at most
/// 64 KiB).
const MAX_LAYERS: usize = 256;

fn storage_buffer(device: &wgpu::Device, label: &str, bytes: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        // An empty buffer can't be bound, and shaders read at least one vec4.
        size: bytes.max(16).next_multiple_of(4),
        // COPY_SRC: growing copies the contents into bigger buffers.
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_DST
            | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    })
}

impl SplatRenderer {
    /// Whether `device` can run the splat pipeline. WebGL2 has no storage
    /// buffers or compute shaders; the vertex shader binds 8 storage buffers.
    pub fn is_supported(device: &wgpu::Device) -> bool {
        device.limits().max_storage_buffers_per_shader_stage >= 8
    }

    pub fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("splat.wgsl"),
            source: wgpu::ShaderSource::Wgsl(SOURCE.into()),
        });

        let bind_group_layout = splat_layout(device);
        let draw_layout = draw_layout(device);
        let (occluder_layout, no_occluder) = no_occluder(device);
        let sun_layout = sun::layout(device);
        let soft_layout = soft::layout(device);

        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("splat pipeline layout"),
            bind_group_layouts: &[
                Some(&bind_group_layout),
                Some(&occluder_layout),
                Some(&sun_layout),
                Some(&soft_layout),
            ],
            immediate_size: 0,
        });

        let draw_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("splat draw pipeline layout"),
            bind_group_layouts: &[Some(&draw_layout), Some(&occluder_layout)],
            immediate_size: 0,
        });
        let draw_pipeline = |label, depth_stencil, constants: &[(&str, f64)], blend| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&draw_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_projected"),
                    compilation_options: wgpu::PipelineCompilationOptions {
                        constants,
                        ..Default::default()
                    },
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    ..Default::default()
                },
                depth_stencil,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_main"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: target_format,
                        blend: Some(blend),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let pipeline = draw_pipeline("splat pipeline", None, &[], UNDER);
        let marked_pipeline = draw_pipeline(
            "splat pipeline (marked)",
            Some(ViewportTarget::marks_test(false)),
            &[],
            UNDER,
        );
        let cover_pipeline = draw_pipeline(
            "splat pipeline (cover)",
            Some(ViewportTarget::marks_test(false)),
            &[("FRONT_ONLY", 1.0)],
            COVER,
        );

        let [
            surface_pipeline,
            surface_ids_pipeline,
            occluder_pipeline,
            occluder_ids_pipeline,
        ] = nearest_pipelines(device, &layout, &shader);

        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("splat uniforms"),
            size: size_of::<Uniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // `layout: None`: each gets the layout of just the bindings its entry
        // point uses.
        let compute = |label, entry| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(label),
                layout: None,
                module: &shader,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let project_pipeline = compute("splat projection", "cs_project");
        let offsets_pipeline = compute("splat list offsets", "cs_offsets");
        let compact_pipeline = compute("splat list", "cs_compact");
        let sun_sampler = sun::sampler(device);
        let stand_ins = sun::StandIns::new(device);
        let (no_sun, no_sun_project) =
            stand_ins.groups(device, &sun_layout, &project_pipeline, &sun_sampler);
        let (no_soft, no_soft_project) = soft::stand_ins(device, &soft_layout, &project_pipeline);

        Self {
            pipeline,
            marked_pipeline,
            cover_pipeline,
            surface_pipeline,
            surface_ids_pipeline,
            occluder_pipeline,
            occluder_ids_pipeline,
            contact_shadows: contact_shadows::ContactShadowPipelines::new(device),
            bind_group_layout,
            occluder_layout,
            no_occluder,
            no_sun,
            no_sun_project,
            no_soft,
            no_soft_project,
            sun_sampler,
            stand_ins,
            sky_light: sky_light::SkyLightPipeline::new(device),
            uniforms,
            srgb_target: target_format.is_srgb(),
            target_format,
            draw_layout,
            shader,
            draw_pipeline_layout,
            project_pipeline,
            offsets_pipeline,
            compact_pipeline,
            sorter: RadixSorter::new(device),
            select: SelectPipeline::new(device),
            pick: PickPipeline::new(device),
            attributes: AttributePipelines::new(device),
            filters: FilterPipelines::new(device),
            preview_layout: preview::layout(device),
            sh_part_bytes: u64::MAX,
        }
    }

    /// Uploads clouds with their SH in buffers of at most `bytes` each (but
    /// at least 256 splats), as on a device that binds no more.
    #[cfg(any(test, feature = "testing"))]
    pub fn limit_sh_parts(&mut self, bytes: u64) {
        self.sh_part_bytes = bytes;
    }

    /// Updates uniforms and records shading the splats and sorting the visible
    /// ones into `encoder`, unless nothing they depend on changed since the
    /// last call. Call once per frame before [`SplatRenderer::paint`].
    pub fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        splats: &mut GpuSplats,
        frame: &FrameParams,
    ) {
        let hooks = Hooks {
            preview: None,
            between: &mut |_| {},
        };
        self.prepare_hooked(device, queue, encoder, splats, frame, hooks);
    }

    /// [`SplatRenderer::prepare`], with a feature's passes that change how
    /// the splats are drawn. `frame.recolor` says what's made of what they write.
    pub fn prepare_previewed(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        splats: &mut GpuSplats,
        frame: &FrameParams,
        preview: &mut dyn SplatPreview,
    ) {
        let hooks = Hooks {
            preview: Some(preview),
            between: &mut |_| {},
        };
        self.prepare_hooked(device, queue, encoder, splats, frame, hooks);
    }

    /// [`SplatRenderer::prepare`], calling `between` with the encoder after
    /// shading the splats and again after listing the drawn ones, before
    /// sorting them: to time each stage (`examples/render_bench.rs` writes
    /// timestamps there). Not called on frames that skip that work, nothing
    /// having changed.
    pub fn prepare_staged(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        splats: &mut GpuSplats,
        frame: &FrameParams,
        mut between: impl FnMut(&mut wgpu::CommandEncoder),
    ) {
        let hooks = Hooks {
            preview: None,
            between: &mut between,
        };
        self.prepare_hooked(device, queue, encoder, splats, frame, hooks);
    }

    fn prepare_hooked(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        splats: &mut GpuSplats,
        frame: &FrameParams,
        hooks: Hooks<'_>,
    ) {
        let Hooks { preview, between } = hooks;
        let (place, lattice) = Placement::new(
            frame.selection_transform,
            frame.selection_lattice.as_ref(),
            frame.selection_soft.as_deref(),
        );
        let soft = frame.selection_soft.as_ref();
        let soft = soft.filter(|_| frame.selection_transform.is_some());
        splats.update_soft(device, queue, &self.project_pipeline, soft);
        let layers = write_layers(queue, splats, frame);
        let groups = dispatch_size(splats.count.div_ceil(256));
        let uniforms = self.frame_uniforms(splats, frame, place, lattice, groups);
        queue.write_buffer(&self.uniforms, 0, bytemuck::bytes_of(&uniforms));

        splats.selection.start_readback();
        splats.selection.copy_live(encoder);
        splats.pick.start_readback();
        splats.attributes.start_readback();
        if let Some(values) = &mut splats.values {
            values.start_readback();
        }
        let select_frame = SelectFrame {
            view: &frame.view,
            proj: &frame.proj,
            viewport_px: frame.viewport_px,
            mip: frame.mip_filter,
            rings: frame.rings,
            place,
            lattice: &lattice,
            count: splats.count,
            groups,
        };
        // What the surface image is drawn for, when a selection or a preview
        // needs it.
        let generation = splats.generation;
        let surface_key = || SurfaceKey {
            view: frame.view,
            proj: frame.proj,
            place,
            lattice,
            layers: layers.clone(),
            generation,
        };
        if let Some(cursor) = frame.pick {
            if splats.count > 0 {
                splats
                    .pick
                    .encode(queue, encoder, &self.pick, &select_frame, cursor);
            } else {
                splats.pick.answer_nothing();
            }
        }
        if let Some(request) = &frame.selection {
            if splats.count > 0
                && let SelectionShape::Shader(filter) = &request.shape
            {
                if splats.selection.begin(encoder, request) {
                    let layout = splats.layout();
                    let inputs = FilterInputs {
                        centers: &splats.centers,
                        covs: &splats.covs,
                        sh: &splats.sh,
                        state: &splats.state,
                        layers: &splats.layers,
                        output: &splats.selection.hits,
                    };
                    let filter = (&**filter, request.layer, request.finish);
                    self.filters
                        .encode(device, queue, encoder, filter, inputs, layout);
                    splats.selection.end(encoder, request);
                }
            } else if splats.count > 0
                && let SelectionShape::Attributes(filter) = &request.shape
            {
                if splats.selection.begin(encoder, request) {
                    let layout = splats.layout();
                    splats.attributes.encode_filter(
                        queue,
                        encoder,
                        &self.attributes,
                        (filter, request.layer),
                        layout,
                    );
                    splats.selection.end(encoder, request);
                }
            } else if splats.count > 0 {
                // A click takes what's seen anyway.
                let click = matches!(request.shape, SelectionShape::Click { .. });
                if matches!(request.depth, DepthLimit::Surface { .. }) && !click {
                    self.draw_surface(device, encoder, splats, &select_frame, surface_key());
                }
                splats.selection.encode(
                    device,
                    queue,
                    encoder,
                    &self.select,
                    &select_frame,
                    request,
                );
            } else if request.finish {
                // Nothing to select (e.g. only meshes), but the app waits
                // for an answer.
                splats.selection.answer_empty();
            }
        }

        if splats.count == 0 {
            return;
        }
        let previewed = preview.is_some_and(|preview| {
            preview.encode(&mut PreviewStage {
                device,
                queue,
                encoder,
                frame,
                renderer: self,
                splats,
                select_frame: &select_frame,
                surface_key: &surface_key,
            })
        });
        // A selection made this frame changes the hits, which the colors show.
        let key = ProjectKey {
            uniforms: bytemuck::bytes_of(&uniforms).to_vec(),
            layers,
            generation: splats.generation,
            colors: frame.colors.clone(),
        };
        if frame.selection.is_none() && !previewed && splats.projected_for.as_ref() == Some(&key) {
            return;
        }
        splats.projected_for = Some(key);

        self.encode_projection(device, queue, encoder, splats, frame);
        between(encoder);
        self.encode_list(encoder, splats, groups);
        between(encoder);
        self.sorter.encode(encoder, &splats.sort);
    }

    /// The frame's uniforms, for `frame` of `splats`: `groups` are the
    /// workgroups (x, y) a pass over every splat dispatches.
    fn frame_uniforms(
        &self,
        splats: &GpuSplats,
        frame: &FrameParams,
        place: Placement,
        lattice: LatticePoints,
        groups: (u32, u32),
    ) -> Uniforms {
        let eye = frame.view.inverse().w_axis;
        let recolor = frame.recolor.as_ref().map(RecolorGpu::from);
        let recolor = recolor.unwrap_or_default();
        Uniforms {
            view: frame.view.to_cols_array_2d(),
            proj: frame.proj.to_cols_array_2d(),
            eye: eye.to_array(),
            viewport: frame.viewport_px,
            occlusion: [frame.mesh_occlusion as u32 as f32, frame.exposure],
            flags: [
                self.srgb_target as u32,
                frame.max_sh_degree.min(splats.sh_degree),
                splats.sh_words,
                frame.mip_filter as u32,
            ],
            // 0 = no preview, else 1 + the mode (`as u32` gives the variant index).
            selection: [
                frame.selection_preview.map_or(0, |m| m as u32 + 1),
                frame.tint_locked as u32,
                recolor.on as u32,
                (!frame.tint_selected) as u32
                    | (recolor.only_selected as u32) << 1
                    | (frame.only_selected as u32) << 2
                    | (frame.rings as u32) << 3
                    | (frame.tints.stroke.is_some() as u32) << 4
                    | frame.ghost_cut.map_or(0, |layer| layer as u32 + 1) << 8,
            ],
            range: frame
                .depth_range
                .map_or([0.0; 4], |[near, far]| [near, far, 1.0, 0.0]),
            recolor: recolor.color,
            recolor_goal: recolor.goal,
            selection_color: frame.selection_color.extend(0.0).to_array(),
            sky: [splats.contact_strength, 0.0, 0.0, 0.0],
            prepass: [
                splats.count,
                groups.0,
                splats.capacity,
                splats.count.div_ceil(256),
            ],
            grid_plane: frame.grid_plane.map_or([0.0; 4], |plane| {
                // Flipped to be positive on the camera's side.
                let side = if plane.dot(eye) < 0.0 { -1.0 } else { 1.0 };
                (plane * side).to_array()
            }),
            tints: frame.tints.table(),
            relight: RelightGpu::new(
                frame.relight.as_ref(),
                splats.sun.as_ref().map(|s| &s.params),
                splats.sky_light.as_ref().and_then(|s| s.version),
            ),
            place,
            lattice,
        }
    }

    /// Records shading the splats (`cs_project`, then the plugins' colors).
    fn encode_projection(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        splats: &GpuSplats,
        frame: &FrameParams,
    ) {
        let layout = splats.layout();
        {
            // The pass borrows `encoder` mutably; the block ends that borrow
            // before the colors need the encoder again. wgpu orders the
            // dispatches (each sees the previous one's writes).
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("splat projection"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.project_pipeline);
            let relight = splats.relight_group.as_ref();
            pass.set_bind_group(2, relight.unwrap_or(&self.no_sun_project), &[]);
            let soft = splats.soft.as_ref().map(|s| &s.group);
            pass.set_bind_group(3, soft.unwrap_or(&self.no_soft_project), &[]);
            layout.dispatch(&mut pass, &splats.groups.project);
        }
        if let Some(colors) = &frame.colors {
            let inputs = FilterInputs {
                centers: &splats.centers,
                covs: &splats.covs,
                sh: &splats.sh,
                state: &splats.state,
                layers: &splats.layers,
                output: &splats.projected,
            };
            let draw = ColorDraw {
                records: splats.capacity,
                srgb_target: self.srgb_target,
                tint_selected: frame.tint_selected,
                selection_color: frame.selection_color,
            };
            self.filters
                .encode_colors(device, queue, encoder, colors, inputs, layout, draw);
        }
    }

    /// Records listing the drawn splats with their depth keys for the sort
    /// (`cs_offsets`, `cs_compact`).
    fn encode_list(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        splats: &GpuSplats,
        groups: (u32, u32),
    ) {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("splat list"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.offsets_pipeline);
        pass.set_bind_group(0, &splats.groups.offsets, &[]);
        pass.dispatch_workgroups(1, 1, 1);
        pass.set_pipeline(&self.compact_pipeline);
        pass.set_bind_group(0, &splats.groups.compact, &[]);
        pass.dispatch_workgroups(groups.0, groups.1, 1);
    }

    /// Why the last plugin filter ([`SelectionShape::Shader`]) didn't
    /// compile, once: it hit nothing.
    pub fn take_filter_error(&self) -> Option<String> {
        self.filters.take_error()
    }

    /// The layout of the bind group given to [`SplatRenderer::paint`] as
    /// `occluder`: bindings 0 and 1 are `R32Float` textures of view depths
    /// at the viewport's pixels (of any size: they're scaled to it). Splats
    /// beyond the first are hidden, and so are those at or in front of the
    /// second (zero to keep them all).
    pub fn occluder_layout(&self) -> &wgpu::BindGroupLayout {
        &self.occluder_layout
    }

    /// An `occluder` bind group with no meshes in it (a 1 × 1 stand-in).
    pub fn no_occluder(&self) -> &wgpu::BindGroup {
        &self.no_occluder
    }

    /// The layout of [`PreviewStage::inputs`], group 0 of a preview's
    /// pipelines.
    pub fn preview_layout(&self) -> &wgpu::BindGroupLayout {
        &self.preview_layout
    }

    /// The format of the targets [`SplatRenderer::paint`] draws into.
    pub fn target_format(&self) -> wgpu::TextureFormat {
        self.target_format
    }
}

impl GpuSplats {
    pub fn len(&self) -> usize {
        self.count as usize
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Highest SH degree uploaded (lower than the file's if the GPU hadn't the
    /// memory for it).
    pub fn sh_degree(&self) -> u32 {
        self.sh_degree
    }

    /// How many splats the buffers hold before they must grow.
    pub fn capacity(&self) -> usize {
        self.capacity as usize
    }

    /// Splats or their state changed: shade and sort again, and redraw the
    /// selection surface.
    fn changed(&mut self) {
        self.projected_for = None;
        self.generation += 1;
    }

    /// Splats moved, appeared or vanished: [`GpuSplats::changed`], and
    /// shadow maps of them are out of date too.
    fn moved(&mut self) {
        self.changed();
        self.placement += 1;
    }

    fn layout(&self) -> SplatLayout {
        SplatLayout {
            count: self.count,
            groups: dispatch_size(self.count.div_ceil(256)),
            sh_split: self.sh.split(),
            sh_words: self.sh_words,
            sh_degree: self.sh_degree,
        }
    }
}

/// Writes `frame`'s layer table for `splats`, and returns it.
fn write_layers(queue: &wgpu::Queue, splats: &GpuSplats, frame: &FrameParams) -> Vec<LayerGpu> {
    let layers = layer_table(&frame.layers, MAX_LAYERS);
    if !layers.is_empty() {
        queue.write_buffer(&splats.layers, 0, bytemuck::cast_slice(&layers));
    }
    layers
}

#[cfg(test)]
mod tests;
