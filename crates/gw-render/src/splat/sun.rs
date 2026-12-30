//! The splats' part of relighting's maps (`scene::sun` and
//! `scene::sky_light` run them): drawing every casting splat into a depth
//! map seen from the sun or a sky direction, and binding what relit splats
//! read while they're shaded (`cs_project`'s group 2): the sun's shadow map
//! (`sun_visibility` in `splat.wgsl`) and their sky occlusion
//! (`splat/sky_light.rs`).

use glam::{Mat4, Vec3};

use super::layouts::{SplatBuffers, splat_group};
use super::{FrameParams, GpuSplats, SplatRenderer, Uniforms};
use crate::placement::Placement;
use crate::relight::{RelightGpu, SunShadowParams};

/// Width and height of the sun's shadow map.
pub(crate) const SUN_MAP_SIZE: u32 = 4096;

/// The sun's shadow map as `cs_project` reads it.
pub(super) struct SplatSun {
    pub params: SunShadowParams,
    pub view: wgpu::TextureView,
}

/// An orthographic depth map's view of the scene, from the sun or a sky
/// direction.
pub struct LightView {
    pub view: Mat4,
    pub proj: Mat4,
    /// Depth 1 is this far from the eye.
    pub far: f32,
    /// Width and height of the map in texels.
    pub size: u32,
    /// Seeds the random choices of which fragments are kept, so maps of
    /// different directions make different ones.
    pub seed: u32,
}

impl LightView {
    /// A `size`² view of the sphere `center`, `radius`, from direction `dir`
    /// (a unit vector towards the viewer), seeing what's up to `reach`
    /// farther out that way too.
    pub fn of_sphere(
        center: Vec3,
        radius: f32,
        reach: f32,
        dir: Vec3,
        size: u32,
        seed: u32,
    ) -> Self {
        let up = if dir.y.abs() > 0.99 { Vec3::Z } else { Vec3::Y };
        let reach = reach.max(0.0);
        let far = radius * 4.0 + reach;
        Self {
            view: glam::camera::rh::view::look_to_mat4(
                center + dir * (radius * 2.0 + reach),
                -dir,
                up,
            ),
            proj: glam::camera::rh::proj::directx::orthographic(
                -radius, radius, -radius, radius, 0.0, far,
            ),
            far,
            size,
            seed,
        }
    }

    /// World space to the map: xy in NDC, z the depth (0–1).
    pub fn matrix(&self) -> Mat4 {
        self.proj * self.view
    }
}

/// Group 2 of the splat render pipelines: the sun's shadow map, its
/// comparison sampler and the splats' sky occlusion.
pub(super) fn layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let texture = |binding, sample_type| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::VERTEX,
        ty: wgpu::BindingType::Texture {
            sample_type,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("splat relight layout"),
        entries: &[
            texture(0, wgpu::TextureSampleType::Depth),
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                count: None,
            },
            texture(2, wgpu::TextureSampleType::Uint),
        ],
    })
}

/// Filters the comparisons (2 × 2 texels each).
pub(super) fn sampler(device: &wgpu::Device) -> wgpu::Sampler {
    device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("splat sun"),
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        compare: Some(wgpu::CompareFunction::LessEqual),
        ..Default::default()
    })
}

/// 1 × 1 textures bound in group 2 in place of maps the splats don't have.
pub(super) struct StandIns {
    pub sun: wgpu::TextureView,
    pub sky: wgpu::TextureView,
}

impl StandIns {
    pub(super) fn new(device: &wgpu::Device) -> Self {
        let view = |label, format| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d {
                        width: 1,
                        height: 1,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        Self {
            sun: view("no sun shadow", super::OCCLUDER_FORMAT),
            sky: view("no sky occlusion", wgpu::TextureFormat::R32Uint),
        }
    }

    /// Group 2 with neither map: for the render pipelines and for
    /// `cs_project`, whose layout is its own.
    pub(super) fn groups(
        &self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        project: &wgpu::ComputePipeline,
        sampler: &wgpu::Sampler,
    ) -> (wgpu::BindGroup, wgpu::BindGroup) {
        (
            relight_group(device, layout, &self.sun, sampler, &self.sky),
            relight_group(
                device,
                &project.get_bind_group_layout(2),
                &self.sun,
                sampler,
                &self.sky,
            ),
        )
    }
}

pub(super) fn relight_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    sun: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
    sky: &wgpu::TextureView,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("splat relight"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(sun),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(sky),
            },
        ],
    })
}

impl SplatRenderer {
    /// Relit splats look themselves up in `map` (a [`SUN_MAP_SIZE`]² depth
    /// map, as `params` says) from now on; `None`: no sun shadows.
    pub(crate) fn set_sun_shadow(
        &self,
        device: &wgpu::Device,
        splats: &mut GpuSplats,
        map: Option<(&wgpu::TextureView, SunShadowParams)>,
    ) {
        let same = match (&splats.sun, &map) {
            (None, None) => true,
            // The map's version is in the uniforms, so a new one shades
            // the splats again.
            (Some(s), Some((_, params))) => s.params == *params,
            _ => false,
        };
        if same {
            return;
        }
        splats.sun = map.map(|(view, params)| SplatSun {
            params,
            view: view.clone(),
        });
        self.rebind_relight(device, splats);
    }

    /// Makes `cs_project`'s group 2 again, with the maps `splats` has now.
    pub(super) fn rebind_relight(&self, device: &wgpu::Device, splats: &mut GpuSplats) {
        let sky = splats.sky_light.as_ref().and_then(|s| s.shown());
        splats.relight_group = (splats.sun.is_some() || sky.is_some()).then(|| {
            relight_group(
                device,
                &self.project_pipeline.get_bind_group_layout(2),
                splats.sun.as_ref().map_or(&self.stand_ins.sun, |s| &s.view),
                &self.sun_sampler,
                sky.unwrap_or(&self.stand_ins.sky),
            )
        });
    }

    /// Records the listed splats (`list_relight_splats`) of casting layers,
    /// placed as `frame` places them, into `target` (cleared first;
    /// `view.size`², `OCCLUDER_FORMAT`), as `view` sees them. Each `slot`
    /// has its own uniforms: use a different one for each map drawn in the
    /// same submission.
    #[expect(
        clippy::too_many_arguments,
        reason = "the GPU handles, the splats and their frame, then the map's view and target"
    )]
    pub(crate) fn draw_casting_occluders(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        splats: &mut GpuSplats,
        frame: &FrameParams,
        slot: usize,
        view: &LightView,
        target: &wgpu::TextureView,
    ) {
        // Normally written by `prepare` later this frame, which may not run.
        super::write_layers(queue, splats, frame);
        let sh_words = splats.sh_words;
        // (Destructured so the list can be borrowed mutably while the
        // other buffers are bound.)
        let GpuSplats {
            relight_list,
            centers,
            covs,
            sh,
            state,
            selection,
            layers,
            contact_shade,
            ..
        } = splats;
        let mut list = relight_list.as_mut();
        if let Some(list) = &mut list {
            // Its own uniforms: `prepare` writes the main ones later, and
            // every pass of a submission sees the last write.
            while list.occluders.len() <= slot {
                let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("splat occluder uniforms"),
                    size: size_of::<Uniforms>() as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                // The listed splats take the place of the depth order.
                let bind_group = splat_group(
                    device,
                    "splat occluders",
                    &self.bind_group_layout,
                    &SplatBuffers {
                        uniforms: &uniforms,
                        centers,
                        covs,
                        order: &list.listed,
                        sh: sh.any(),
                        state,
                        hits: &selection.hits,
                        layers,
                        contact_shade,
                    },
                );
                list.occluders.push((uniforms, bind_group));
            }
        }
        let Some(list) = list else {
            // Nothing listed: just clear the map.
            drop(clear_pass(encoder, target));
            return;
        };
        let (uniforms_buffer, bind_group) = &list.occluders[slot];
        let (place, lattice) = Placement::new(
            frame.selection_transform,
            frame.selection_lattice.as_ref(),
            frame.selection_soft.as_deref(),
        );
        let uniforms = Uniforms {
            view: view.view.to_cols_array_2d(),
            proj: view.proj.to_cols_array_2d(),
            eye: view.view.inverse().w_axis.to_array(),
            viewport: [view.size as f32; 2],
            occlusion: [0.0; 2],
            // Linear output (none is written), SH degree 0 (only alpha matters).
            flags: [0, 0, sh_words, frame.mip_filter as u32],
            selection: [0, 0, 0, 1],
            range: [0.0; 4],
            recolor: [0.0; 4],
            recolor_goal: [0.0; 4],
            selection_color: [0.0; 4],
            // All casting layers.
            sky: [0.0, 1.0 / view.far, 3.0, view.seed as f32],
            prepass: [0; 4],
            grid_plane: [0.0; 4],
            tints: Default::default(),
            relight: RelightGpu::new(None, None, None),
            place,
            lattice,
        };
        queue.write_buffer(uniforms_buffer, 0, bytemuck::bytes_of(&uniforms));
        let mut pass = clear_pass(encoder, target);
        pass.set_pipeline(&self.occluder_pipeline);
        pass.set_bind_group(0, bind_group, &[]);
        pass.set_bind_group(1, &self.no_occluder, &[]);
        pass.set_bind_group(2, &self.no_sun, &[]);
        pass.set_bind_group(3, &self.no_soft, &[]);
        pass.draw_indirect(&list.indirect, 0);
    }
}

/// A render pass into the depth map `target`, cleared to the far plane.
fn clear_pass<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("splat occluders"),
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
