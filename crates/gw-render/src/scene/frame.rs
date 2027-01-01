//! The frame uniform (`Frame` in `frame.wgsl`) and what's bound with it:
//! group 0 of the shaders that shade mesh surfaces.

use glam::Vec3;

use super::contact_shadows::ContactShadowState;
use super::environment::{self, Environment, GpuEnvironment};
use super::shading::{FrameCamera, mat3_padded};
use super::shadows::{ShadowMap, Shadows};
use super::{Background, Lighting, SHADING, SceneRenderer, uniform_entry};

/// Mirrors `Frame` in `frame.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct FrameUniform {
    view_proj: [[f32; 4]; 4],
    inv_view_proj: [[f32; 4]; 4],
    shadow_matrix: [[f32; 4]; 4],
    env_rotation: [[f32; 4]; 3],
    eye: [f32; 4],
    forward: [f32; 4],
    sun_dir: [f32; 4],
    sun_color: [f32; 4],
    env: [f32; 4],
    shadow: [f32; 4],
    range: [f32; 4],
    selection_color: [f32; 4],
    sh: [[f32; 4]; 9],
}

/// The frame uniform ([`FrameUniform`]) and what's bound with it
/// ([`FrameBindings`]): group 0 of the mesh shaders.
pub(super) struct FrameGroup {
    pub(super) layout: wgpu::BindGroupLayout,
    pub(super) buffer: wgpu::Buffer,
    pub(super) bind_group: wgpu::BindGroup,
}

impl FrameGroup {
    pub(super) fn new(
        device: &wgpu::Device,
        environment: &Environment,
        shadow: &Shadows,
        contact_shadows: &ContactShadowState,
    ) -> Self {
        let layout = frame_layout(device);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("scene frame"),
            size: size_of::<FrameUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = FrameBindings {
            buffer: &buffer,
            environment: &environment.gpu,
            env_sampler: &environment.sampler,
            shadow_view: &shadow.view,
            shadow_sampler: &shadow.sampler,
            sky_buffer: &contact_shadows.sky_buffer,
            sky_maps: contact_shadows.shown_maps(),
        }
        .bind_group(device, &layout);
        Self {
            layout,
            buffer,
            bind_group,
        }
    }
}

/// The layout of the frame's bind group, which [`FrameBindings`] fills.
fn frame_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let shading_texture = |binding, sample_type| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: SHADING,
        ty: wgpu::BindingType::Texture {
            sample_type,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    };
    let float = wgpu::TextureSampleType::Float { filterable: true };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("scene frame"),
        entries: &[
            uniform_entry(0, wgpu::ShaderStages::VERTEX | SHADING, false),
            shading_texture(1, float),
            shading_texture(2, float),
            wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: SHADING,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
            shading_texture(4, wgpu::TextureSampleType::Depth),
            wgpu::BindGroupLayoutEntry {
                binding: 5,
                visibility: SHADING,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 6,
                visibility: SHADING,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 7,
                visibility: SHADING,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Depth,
                    view_dimension: wgpu::TextureViewDimension::D2Array,
                    multisampled: false,
                },
                count: None,
            },
        ],
    })
}

/// What the frame bind group (`frame.wgsl`'s group 0) binds, by name:
/// several are of one type, so a slip in their order would still build.
pub(super) struct FrameBindings<'a> {
    pub(super) buffer: &'a wgpu::Buffer,
    pub(super) environment: &'a GpuEnvironment,
    pub(super) env_sampler: &'a wgpu::Sampler,
    pub(super) shadow_view: &'a wgpu::TextureView,
    pub(super) shadow_sampler: &'a wgpu::Sampler,
    pub(super) sky_buffer: &'a wgpu::Buffer,
    pub(super) sky_maps: &'a wgpu::TextureView,
}

impl FrameBindings<'_> {
    pub(super) fn bind_group(
        &self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
    ) -> wgpu::BindGroup {
        let Self {
            buffer,
            environment,
            env_sampler,
            shadow_view,
            shadow_sampler,
            sky_buffer,
            sky_maps,
        } = *self;
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("scene frame"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&environment.source),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&environment.specular),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(env_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(shadow_view),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::Sampler(shadow_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: sky_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::TextureView(sky_maps),
                },
            ],
        })
    }
}

impl SceneRenderer {
    /// `selection_color` is sRGB ([`super::SceneFrame::selection_color`]).
    pub(super) fn frame_uniform(
        &self,
        lighting: &Lighting,
        shadow: &ShadowMap,
        camera: &FrameCamera,
        depth_range: Option<[f32; 2]>,
        selection_color: Vec3,
    ) -> FrameUniform {
        let sun = lighting
            .sun
            .map(|s| (s.direction.normalize(), s.color * s.intensity));
        FrameUniform {
            view_proj: camera.view_proj.to_cols_array_2d(),
            inv_view_proj: camera.view_proj.inverse().to_cols_array_2d(),
            shadow_matrix: shadow.matrix.to_cols_array_2d(),
            env_rotation: mat3_padded(lighting.environment_rotation),
            eye: camera
                .eye
                .extend(camera.orthographic as u32 as f32)
                .to_array(),
            forward: camera
                .forward
                .extend(lighting.unlit as u32 as f32)
                .to_array(),
            sun_dir: sun.map_or([0.0; 4], |(d, _)| d.extend(1.0).to_array()),
            sun_color: sun.map_or([0.0; 4], |(_, c)| {
                c.extend(shadow.enabled as u32 as f32).to_array()
            }),
            env: [
                lighting.environment_intensity,
                environment::SPECULAR_LEVELS as f32,
                match lighting.background {
                    Background::Environment { blur } => blur.clamp(0.0, 1.0),
                    Background::Solid | Background::None => 0.0,
                },
                matches!(lighting.background, Background::Environment { .. }) as u32 as f32,
            ],
            shadow: [shadow.texel, 0.0, 0.0, 0.0],
            range: depth_range.map_or([0.0; 4], |[near, far]| [near, far, 1.0, 0.0]),
            // sRGB is taken as gamma 2.2, as `splat.wgsl` does.
            selection_color: selection_color.powf(2.2).extend(0.0).to_array(),
            sh: self.environment.gpu.sh,
        }
    }
}
