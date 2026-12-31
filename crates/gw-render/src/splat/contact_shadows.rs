//! The splats' part of the contact shadows (`scene::contact_shadows`
//! runs them): drawing the splats into sky directions' depth maps, and
//! adding those directions up per splat (`contact_shadows.wgsl`).

use glam::Vec3;
use gw_gpu::compute::{buffer_entry, dispatch_size};

use super::layouts::{SplatBuffers, splat_group};
use super::{FrameParams, GpuSplats, SkyView, SplatRenderer, Uniforms};
use crate::placement::{LatticePoints, Placement};
use crate::relight::RelightGpu;

/// The WGSL of the contact shadow passes.
pub(crate) const SOURCE: &str = concat!(
    include_str!("../project.wgsl"),
    include_str!("../contact_shadows.wgsl")
);

/// What [`SplatRenderer::draw_contact_occluders`] draws a view into.
pub(crate) struct OccluderTargets<'a> {
    /// Depth of the captured layers.
    pub captured: &'a wgpu::TextureView,
    /// Depth of the added ones, and the splat at each texel.
    pub added: &'a wgpu::TextureView,
    pub added_ids: &'a wgpu::TextureView,
}

/// Most clusters of casters (`cluster_lo` in the shaders).
pub(crate) const MAX_CLUSTERS: usize = 4;

/// Most directions [`SplatRenderer::accumulate_contact_shadows`] takes at once.
pub(crate) const MAX_BATCH: usize = 4;

/// A batch of directions to add to the splats' sums.
pub(crate) struct ContactShadowBatch<'a> {
    pub views: &'a [SkyView],
    /// The scene's up: the sky's directions are around it.
    pub up: Vec3,
    /// Splats take the darkening of the cells this size around them; 0:
    /// each keeps its own. The same for every batch of a run.
    pub cell: f32,
    /// All clusters' boxes, which one this is for, and how many there are.
    pub clusters: ClusterBoxes,
    pub cluster: (usize, usize),
    /// The cluster's first: starts the sums from zero.
    pub first: bool,
    /// The cluster's last: turns the sums into the darkening of the splats it
    /// shades. After the last cluster's, that's what is drawn.
    pub last: bool,
    /// Depth arrays (a layer per view) of the meshes, of captured splat
    /// layers and of added ones, each alone.
    pub mesh_maps: &'a wgpu::TextureView,
    pub splat_maps: &'a wgpu::TextureView,
    pub added_maps: &'a wgpu::TextureView,
    /// The splat at each texel of `added_maps`.
    pub added_ids: &'a wgpu::TextureView,
    /// A comparison sampler (`LessEqual`).
    pub sampler: &'a wgpu::Sampler,
}

/// The box around each cluster's casters, as the shaders have them; `lo`'s
/// last is its size.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct ClusterBoxes {
    pub lo: [[f32; 4]; MAX_CLUSTERS],
    pub hi: [[f32; 4]; MAX_CLUSTERS],
}

/// Mirrors `ContactShadowParams` in `contact_shadows.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct ContactShadowParams {
    matrices: [[[f32; 4]; 4]; MAX_BATCH],
    dirs: [[f32; 4]; MAX_BATCH],
    counts: [u32; 4],
    texels: [f32; MAX_BATCH],
    /// The scene's up (xyz); only batches set it.
    up: [f32; 4],
    /// The neighbourhood cells' size (x); only batches set it.
    pool: [f32; 4],
    /// Only batches set these.
    clusters: ClusterBoxes,
    cluster: [u32; 4],
    place: Placement,
    lattice: LatticePoints,
}

/// Most maps a cluster has (`CullParams` in `contact_shadows.wgsl`).
const MAX_VIEWS: usize = 64;

/// Mirrors `CullParams` in `contact_shadows.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct CullParams {
    matrices: [[[f32; 4]; 4]; MAX_VIEWS],
    lo: [f32; 4],
    hi: [f32; 4],
}

/// The entry points of `contact_shadows.wgsl`.
pub(super) struct ContactShadowPipelines {
    cull: wgpu::ComputePipeline,
    args: wgpu::ComputePipeline,
    main: wgpu::ComputePipeline,
    pool: wgpu::ComputePipeline,
}

/// Slots in the neighbourhood cells' hash table (`POOL_SLOTS` in
/// `contact_shadows.wgsl`), three words each.
const POOL_SLOTS: u64 = 1 << 21;

impl ContactShadowPipelines {
    pub(super) fn new(device: &wgpu::Device) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("contact_shadows.wgsl"),
            source: wgpu::ShaderSource::Wgsl(SOURCE.into()),
        });
        // Each gets a layout of just the bindings its entry point uses.
        let pipeline = |entry| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: None,
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        Self {
            cull: pipeline("cull"),
            args: pipeline("args"),
            main: pipeline("main"),
            pool: pipeline("pool"),
        }
    }
}

/// Buffers for one [`GpuSplats`], made the first time contact shadows run.
pub(super) struct SplatContactShadows {
    /// Per listed splat: the running sums of `contact_shadows.wgsl`.
    sums: wgpu::Buffer,
    params: wgpu::Buffer,
    cull_params: wgpu::Buffer,
    /// The darkening worked out so far; copied to
    /// `GpuSplats::contact_shade` once all clusters are done.
    shade: wgpu::Buffer,
    /// The splats the cluster's maps see, and how many.
    candidates: wgpu::Buffer,
    candidate_count: wgpu::Buffer,
    /// Indirect draw (bytes 0–15) and dispatch (16–27) arguments.
    indirect: wgpu::Buffer,
    /// The neighbourhood cells (`cells` in `contact_shadows.wgsl`, 24 MB).
    cells: wgpu::Buffer,
    /// Uniforms and bind group for each of a batch's occluder passes (two
    /// per view: captured and added layers): all are written before the
    /// passes run, so each needs its own.
    occluders: Vec<(wgpu::Buffer, wgpu::BindGroup)>,
}

impl SplatRenderer {
    /// Makes `splats`' contact shadow buffers if they don't exist yet. (Returning a
    /// reference to them would keep all of `splats` borrowed while it's
    /// used; callers borrow `splats.contact_shadows` and the other fields separately.)
    fn make_contact_shadow_buffers(&self, device: &wgpu::Device, splats: &mut GpuSplats) {
        let GpuSplats {
            contact_shadows,
            capacity,
            centers,
            covs,
            sh,
            state,
            selection,
            layers,
            contact_shade,
            ..
        } = splats;
        contact_shadows.get_or_insert_with(|| {
            let buffer = |label, size: u64, usage| {
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(label),
                    size,
                    usage,
                    mapped_at_creation: false,
                })
            };
            use wgpu::BufferUsages as U;
            let candidates = super::storage_buffer(
                device,
                "splat contact shadow candidates",
                u64::from(*capacity) * 4,
            );
            let occluders = (0..2 * MAX_BATCH)
                .map(|_| {
                    let uniforms = buffer(
                        "splat contact shadow occluder uniforms",
                        size_of::<Uniforms>() as u64,
                        U::UNIFORM | U::COPY_DST,
                    );
                    // The listed splats take the place of the depth order.
                    let bind_group = splat_group(
                        device,
                        "splat contact shadow occluder",
                        &self.bind_group_layout,
                        &SplatBuffers {
                            uniforms: &uniforms,
                            centers,
                            covs,
                            order: &candidates,
                            sh: sh.any(),
                            state,
                            hits: &selection.hits,
                            layers,
                            contact_shade,
                        },
                    );
                    (uniforms, bind_group)
                })
                .collect();
            SplatContactShadows {
                sums: super::storage_buffer(
                    device,
                    "splat contact shadow sums",
                    u64::from(*capacity) * 8,
                ),
                shade: super::storage_buffer(
                    device,
                    "splat contact shadow work",
                    contact_shade.size(),
                ),
                params: buffer(
                    "splat contact shadow params",
                    size_of::<ContactShadowParams>() as u64,
                    U::UNIFORM | U::COPY_DST,
                ),
                cull_params: buffer(
                    "splat contact shadow cull params",
                    size_of::<CullParams>() as u64,
                    U::UNIFORM | U::COPY_DST,
                ),
                candidates,
                candidate_count: buffer(
                    "splat contact shadow candidate count",
                    16,
                    U::STORAGE | U::COPY_DST,
                ),
                indirect: buffer(
                    "splat contact shadow indirect",
                    32,
                    U::STORAGE | U::INDIRECT,
                ),
                cells: super::storage_buffer(device, "splat contact shadow cells", POOL_SLOTS * 12),
                occluders,
            }
        });
    }

    /// The batch-independent parts of `ContactShadowParams` for `splats`. Every pass
    /// of a frame reads the same buffer (the last write before the frame's
    /// commands run), so `cull`'s parts must not change between batches.
    fn contact_shadow_params(
        &self,
        splats: &GpuSplats,
        frame: &FrameParams,
    ) -> ContactShadowParams {
        let (place, lattice) = Placement::new(
            frame.selection_transform,
            frame.selection_lattice.as_ref(),
            frame.selection_soft.as_deref(),
        );
        let (groups_x, _) = dispatch_size(splats.count.div_ceil(256));
        ContactShadowParams {
            matrices: [[[0.0; 4]; 4]; MAX_BATCH],
            dirs: [[0.0; 4]; MAX_BATCH],
            counts: [0, 0, splats.count, groups_x],
            texels: [0.0; MAX_BATCH],
            up: [0.0; 4],
            pool: [0.0; 4],
            clusters: bytemuck::Zeroable::zeroed(),
            cluster: [0; 4],
            place,
            lattice,
        }
    }

    /// Records listing the splats that any of `views` (a cluster's maps, at
    /// most 64) sees: only those are drawn into the maps and shaded. Run it
    /// before the cluster's first batch.
    pub(crate) fn cull_contact_shadows(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        splats: &mut GpuSplats,
        frame: &FrameParams,
        views: &[SkyView],
    ) {
        super::write_layers(queue, splats, frame);
        self.make_contact_shadow_buffers(device, splats);
        let buffers = splats.contact_shadows.as_ref().expect("made above");
        let params = self.contact_shadow_params(splats, frame);
        queue.write_buffer(&buffers.params, 0, bytemuck::bytes_of(&params));

        let mut cull = CullParams {
            matrices: [[[0.0; 4]; 4]; MAX_VIEWS],
            lo: [f32::INFINITY; 4],
            hi: [f32::NEG_INFINITY; 4],
        };
        let (mut lo, mut hi) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
        for (k, view) in views.iter().take(MAX_VIEWS).enumerate() {
            let matrix = view.matrix();
            cull.matrices[k] = matrix.to_cols_array_2d();
            // The box each map sees, as the corners of its clip volume.
            let inverse = matrix.inverse();
            for ndc in gw_core::bounds::box_corners(Vec3::new(-1.0, -1.0, 0.0), Vec3::ONE) {
                let world = inverse.project_point3(ndc);
                lo = lo.min(world);
                hi = hi.max(world);
            }
        }
        if views.len() < MAX_VIEWS {
            // Unused maps repeat the first, so they list nothing new.
            for k in views.len()..MAX_VIEWS {
                cull.matrices[k] = cull.matrices[0];
            }
        }
        cull.lo = lo.extend(0.0).to_array();
        cull.hi = hi.extend(0.0).to_array();
        queue.write_buffer(&buffers.cull_params, 0, bytemuck::bytes_of(&cull));
        encoder.clear_buffer(&buffers.candidate_count, 0, None);

        let cull_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("splat contact shadow cull"),
            layout: &self.contact_shadows.cull.get_bind_group_layout(0),
            entries: &[
                buffer_entry(0, &buffers.params),
                buffer_entry(1, &splats.centers),
                buffer_entry(2, &splats.covs),
                buffer_entry(3, &splats.state),
                buffer_entry(4, &splats.layers),
                buffer_entry(10, &buffers.candidates),
                buffer_entry(11, &buffers.candidate_count),
                buffer_entry(12, &buffers.cull_params),
            ],
        });
        let args_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("splat contact shadow args"),
            layout: &self.contact_shadows.args.get_bind_group_layout(0),
            entries: &[
                buffer_entry(11, &buffers.candidate_count),
                buffer_entry(13, &buffers.indirect),
            ],
        });
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("splat contact shadow cull"),
            timestamp_writes: None,
        });
        if splats.count > 0 {
            let (groups_x, groups_y) = dispatch_size(splats.count.div_ceil(256));
            pass.set_pipeline(&self.contact_shadows.cull);
            pass.set_bind_group(0, &cull_group, &[]);
            pass.dispatch_workgroups(groups_x, groups_y, 1);
        }
        pass.set_pipeline(&self.contact_shadows.args);
        pass.set_bind_group(0, &args_group, &[]);
        pass.dispatch_workgroups(1, 1, 1);
    }

    /// Records the listed splats' depth maps for `views` (at most
    /// [`MAX_BATCH`]), placed as `frame` places them, into `targets` (one
    /// each, `size` × `size`, cleared first).
    #[expect(
        clippy::too_many_arguments,
        reason = "the GPU handles, the splats and their frame, then the maps' views and targets"
    )]
    pub(crate) fn draw_contact_occluders(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        splats: &mut GpuSplats,
        frame: &FrameParams,
        views: &[SkyView],
        targets: &[OccluderTargets<'_>],
        size: u32,
    ) {
        let sh_words = splats.sh_words;
        // Normally written by `prepare` later this frame, which may not run.
        super::write_layers(queue, splats, frame);
        self.make_contact_shadow_buffers(device, splats);
        let buffers = splats.contact_shadows.as_ref().expect("made above");
        let (place, lattice) = Placement::new(
            frame.selection_transform,
            frame.selection_lattice.as_ref(),
            frame.selection_soft.as_deref(),
        );
        let added = frame
            .layers
            .iter()
            .any(|l| l.visible && l.contact_shadows.casts && !l.contact_shadows.captured);
        // Which layers (`shade_as` in `splat.wgsl`), the view, the depth
        // target and the one for the splats' indices.
        let passes = views.iter().zip(targets).flat_map(|(view, t)| {
            [
                (1.0, view, t.captured, None),
                (2.0, view, t.added, Some(t.added_ids)),
            ]
        });
        for ((group, view, depth, ids), (uniforms_buffer, bind_group)) in
            passes.zip(&buffers.occluders)
        {
            let uniforms = Uniforms {
                view: view.view.to_cols_array_2d(),
                proj: view.proj.to_cols_array_2d(),
                eye: view.view.inverse().w_axis.to_array(),
                viewport: [size as f32; 2],
                occlusion: [0.0; 2],
                // Linear output (none is written), SH degree 0 (only alpha matters).
                flags: [0, 0, sh_words, frame.mip_filter as u32],
                selection: [0, 0, 0, 1],
                range: [0.0; 4],
                recolor: [0.0; 4],
                recolor_goal: [0.0; 4],
                selection_color: [0.0; 4],
                sky: [0.0, 1.0 / view.far, group, view.seed as f32],
                prepass: [0; 4],
                grid_plane: [0.0; 4],
                tints: Default::default(),
                relight: RelightGpu::new(None, None, None),
                place,
                lattice,
            };
            queue.write_buffer(uniforms_buffer, 0, bytemuck::bytes_of(&uniforms));
            let with_ids = ids.is_some();
            let ids = ids.map(|view| {
                Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })
            });
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("splat contact shadow occluders"),
                color_attachments: ids.as_slice(),
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            if with_ids && !added {
                continue;
            }
            pass.set_pipeline(match with_ids {
                true => &self.occluder_ids_pipeline,
                false => &self.occluder_pipeline,
            });
            pass.set_bind_group(0, bind_group, &[]);
            pass.set_bind_group(1, &self.no_occluder, &[]);
            pass.set_bind_group(2, &self.no_sun, &[]);
            pass.set_bind_group(3, &self.no_soft, &[]);
            pass.draw_indirect(&buffers.indirect, 0);
        }
    }

    /// Records adding `batch`'s directions to each listed splat's contact
    /// shadow; after the last batch, the shadows drawn are replaced.
    pub(crate) fn accumulate_contact_shadows(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        splats: &mut GpuSplats,
        frame: &FrameParams,
        batch: &ContactShadowBatch<'_>,
    ) {
        let mut params = self.contact_shadow_params(splats, frame);
        params.counts[0] = batch.views.len().min(MAX_BATCH) as u32;
        params.counts[1] = batch.first as u32 | (batch.last as u32) << 1;
        params.up = batch.up.extend(0.0).to_array();
        params.pool = [batch.cell, 0.0, 0.0, 0.0];
        params.clusters = batch.clusters;
        let (cluster, clusters) = batch.cluster;
        params.cluster = [cluster as u32, clusters as u32, 0, 0];
        for (j, view) in batch.views.iter().take(MAX_BATCH).enumerate() {
            params.matrices[j] = view.matrix().to_cols_array_2d();
            params.dirs[j] = view.dir.extend(1.0 / view.far).to_array();
            params.texels[j] = view.texel;
        }
        self.make_contact_shadow_buffers(device, splats);
        let buffers = splats.contact_shadows.as_ref().expect("made above");
        queue.write_buffer(&buffers.params, 0, bytemuck::bytes_of(&params));
        if batch.first && cluster == 0 {
            // Splats that no cluster lists get no shadow; the listed ones are
            // ORed in below.
            encoder.clear_buffer(&buffers.shade, 0, None);
        }
        if batch.last {
            encoder.clear_buffer(&buffers.cells, 0, None);
        }
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("splat contact shadows"),
            layout: &self.contact_shadows.main.get_bind_group_layout(0),
            entries: &[
                buffer_entry(0, &buffers.params),
                buffer_entry(1, &splats.centers),
                buffer_entry(2, &splats.covs),
                buffer_entry(3, &splats.state),
                buffer_entry(4, &splats.layers),
                buffer_entry(5, &buffers.sums),
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::TextureView(batch.mesh_maps),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: wgpu::BindingResource::TextureView(batch.splat_maps),
                },
                wgpu::BindGroupEntry {
                    binding: 9,
                    resource: wgpu::BindingResource::Sampler(batch.sampler),
                },
                buffer_entry(10, &buffers.candidates),
                buffer_entry(11, &buffers.candidate_count),
                buffer_entry(14, &buffers.cells),
                wgpu::BindGroupEntry {
                    binding: 15,
                    resource: wgpu::BindingResource::TextureView(batch.added_maps),
                },
                wgpu::BindGroupEntry {
                    binding: 16,
                    resource: wgpu::BindingResource::TextureView(batch.added_ids),
                },
            ],
        });
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("splat contact shadows"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.contact_shadows.main);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.dispatch_workgroups_indirect(&buffers.indirect, 16);
        if batch.last {
            let pool_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("splat contact shadow pool"),
                layout: &self.contact_shadows.pool.get_bind_group_layout(0),
                entries: &[
                    buffer_entry(0, &buffers.params),
                    buffer_entry(1, &splats.centers),
                    buffer_entry(3, &splats.state),
                    buffer_entry(4, &splats.layers),
                    buffer_entry(5, &buffers.sums),
                    buffer_entry(6, &buffers.shade),
                    buffer_entry(10, &buffers.candidates),
                    buffer_entry(11, &buffers.candidate_count),
                    buffer_entry(14, &buffers.cells),
                ],
            });
            pass.set_pipeline(&self.contact_shadows.pool);
            pass.set_bind_group(0, &pool_group, &[]);
            pass.dispatch_workgroups_indirect(&buffers.indirect, 16);
            drop(pass);
            if cluster + 1 == clusters {
                let size = buffers.shade.size();
                encoder.copy_buffer_to_buffer(&buffers.shade, 0, &splats.contact_shade, 0, size);
                // The splats look different now.
                splats.projected_for = None;
            }
        }
    }
}
