//! What a pass of another crate shades the scene's meshes with, so that they
//! look as the viewport shows them: the WGSL that lights a surface, the bind
//! groups it reads, and meshes to draw. ([`super::light_maps`] has what
//! blocks the light.)
//!
//! Such a pass's shader starts with [`lighting_source`], which binds group 0
//! ([`SceneRenderer::frame_group`]) and group 1 (a material,
//! [`SceneRenderer::material_group`]). One that draws meshes goes on with
//! [`MESH_SOURCE`], whose vertex shader takes [`vertex_layout`] and binds
//! group 2, which [`SceneRenderer::draw_listed`] sets for each mesh.

use glam::{Mat3, Mat4, Vec3};
use gw_core::mesh::Id;

use super::cache::Vertex;
use super::draws::DrawUniform;
use super::frame::{FrameBindings, FrameUniform};
use super::light_maps::SkyMaps;
pub use super::post::tone_mapping_mode;
use super::shadows::ShadowMap;
use super::{Lighting, MeshDraw, SceneRenderer, reverse_depth};

/// The WGSL that maps lit colors to display ones: `display_color`, which
/// takes the exposure as a factor and [`tone_mapping_mode`].
pub const TONE_MAPPING_SOURCE: &str = include_str!("tonemap.wgsl");

/// The WGSL of the mesh pass after [`lighting_source`]: its vertex shader
/// (`vs_main`) and what a fragment of a mesh is made of.
pub const MESH_SOURCE: &str = include_str!("mesh.wgsl");

/// The WGSL that lights a surface point: frame data, material bindings and the
/// BRDF (`frame.wgsl`, `material.wgsl`, `pbr.wgsl`). Shaders that shade mesh
/// surfaces start with it.
pub fn lighting_source() -> String {
    [
        include_str!("frame.wgsl"),
        include_str!("material.wgsl"),
        include_str!("pbr.wgsl"),
    ]
    .concat()
}

/// The vertices of the meshes [`SceneRenderer::draw_listed`] draws.
pub fn vertex_layout() -> wgpu::VertexBufferLayout<'static> {
    Vertex::layout()
}

/// `m` as WGSL lays a `mat3x3` out in a uniform, its columns padded.
pub fn mat3_padded(m: Mat3) -> [[f32; 4]; 3] {
    [m.x_axis, m.y_axis, m.z_axis].map(|c| c.extend(0.0).to_array())
}

/// The camera, as the frame's uniform needs it.
pub struct FrameCamera {
    /// With reversed depth: 1 at the near plane, 0 at the far one.
    pub(super) view_proj: Mat4,
    pub(super) eye: Vec3,
    pub(super) forward: Vec3,
    pub(super) orthographic: bool,
}

impl FrameCamera {
    /// For passes that shade points rather than what a camera sees.
    pub const NONE: Self = Self {
        view_proj: Mat4::IDENTITY,
        eye: Vec3::ZERO,
        forward: Vec3::NEG_Z,
        orthographic: false,
    };

    /// The camera of `view` and `proj` (depth 0 at the near plane, which is
    /// reversed: the pass clears its depth to 0 and keeps what's greater).
    pub fn new(view: Mat4, proj: Mat4) -> Self {
        Self {
            view_proj: reverse_depth(proj) * view,
            eye: view.inverse().w_axis.truncate(),
            forward: -view.row(2).truncate(),
            orthographic: proj.w_axis.w == 1.0,
        }
    }
}

/// Meshes to draw, with uniforms of their own: the viewport's are rewritten
/// every frame, so what's drawn over many frames can't use those.
pub struct DrawList {
    /// The primitives and the offsets of their uniforms: the opaque ones,
    /// then the see-through ones, so that these blend over them.
    items: Vec<(Id, u32)>,
    opaque: usize,
    pub(super) bind_group: wgpu::BindGroup,
    bounds: Option<[Vec3; 2]>,
}

impl DrawList {
    /// The world box around the meshes; `None` without any.
    pub fn bounds(&self) -> Option<[Vec3; 2]> {
        self.bounds
    }

    pub(super) fn opaque(&self) -> &[(Id, u32)] {
        &self.items[..self.opaque]
    }
}

impl SceneRenderer {
    /// The layouts of groups 0 (frame), 1 (material) and 2 (draw).
    pub fn shading_layouts(&self) -> [&wgpu::BindGroupLayout; 3] {
        [
            &self.frame.layout,
            &self.cache.material_layout,
            &self.draws.layout,
        ]
    }

    /// Group 0: the scene's environment and `lighting`, seen by `camera`,
    /// with the sky blocked as `sky`'s maps say. Nothing blocks the sun: its
    /// shadows, from [`SceneRenderer::light_maps`], are the pass's own.
    pub fn frame_group(
        &self,
        device: &wgpu::Device,
        lighting: &Lighting,
        camera: &FrameCamera,
        sky: &SkyMaps,
    ) -> wgpu::BindGroup {
        let uniform: FrameUniform =
            self.frame_uniform(lighting, &ShadowMap::NONE, camera, None, Vec3::ZERO);
        // The bind group keeps the buffer alive.
        let buffer = wgpu::util::DeviceExt::create_buffer_init(
            device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("frame of another pass"),
                contents: bytemuck::bytes_of(&uniform),
                usage: wgpu::BufferUsages::UNIFORM,
            },
        );
        FrameBindings {
            buffer: &buffer,
            environment: &self.environment.gpu,
            env_sampler: &self.environment.sampler,
            shadow_view: &self.shadow.none,
            shadow_sampler: &self.shadow.sampler,
            sky_buffer: &sky.sky_buffer,
            sky_maps: &sky.maps,
        }
        .bind_group(device, &self.frame.layout)
    }

    /// Group 1: the material `id`, if it's uploaded
    /// ([`SceneRenderer::sync_meshes`]).
    pub fn material_group(&self, id: Id) -> Option<&wgpu::BindGroup> {
        self.cache.materials.get(&id).map(|m| &m.bind_group)
    }

    /// Those of `draws` whose meshes are uploaded, ready to draw.
    pub fn list_draws(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        draws: &[MeshDraw],
    ) -> DrawList {
        let stride = self.draws.stride;
        let mut uniforms: Vec<u8> = Vec::with_capacity(draws.len() * stride as usize);
        let (mut opaque, mut blended) = (Vec::new(), Vec::new());
        let mut bounds: Option<[Vec3; 2]> = None;
        for draw in draws {
            let Some(p) = self.cache.primitives.get(&draw.primitive) else {
                continue;
            };
            let Some(material) = self.cache.materials.get(&p.material) else {
                continue;
            };
            let (lo, hi) = gw_core::bounds::transformed_box(draw.model, p.min, p.max);
            bounds = Some(bounds.map_or([lo, hi], |[a, b]| [a.min(lo), b.max(hi)]));
            let offset = uniforms.len() as u32;
            uniforms.extend_from_slice(bytemuck::bytes_of(&DrawUniform::new(draw)));
            uniforms.resize(offset as usize + stride as usize, 0);
            let list = if material.blend || draw.opacity < 0.999 {
                &mut blended
            } else {
                &mut opaque
            };
            list.push((draw.primitive, offset));
        }
        let count = uniforms.len() as u64 / stride;
        let (buffer, bind_group) = self.draws.buffer_for(device, count);
        if !uniforms.is_empty() {
            queue.write_buffer(&buffer, 0, &uniforms);
        }
        let opaque_count = opaque.len();
        opaque.extend(blended);
        DrawList {
            items: opaque,
            opaque: opaque_count,
            bind_group,
            bounds,
        }
    }

    /// Records drawing `list` (but for meshes removed since) with the
    /// pipeline set in `pass`, setting groups 1 and 2 for each mesh.
    pub fn draw_listed(&self, pass: &mut wgpu::RenderPass<'_>, list: &DrawList) {
        for &(primitive, offset) in &list.items {
            let Some(p) = self.cache.primitives.get(&primitive) else {
                continue;
            };
            let Some(material) = self.cache.materials.get(&p.material) else {
                continue;
            };
            pass.set_bind_group(1, &material.bind_group, &[]);
            pass.set_bind_group(2, &list.bind_group, &[offset]);
            pass.set_vertex_buffer(0, p.vertices.slice(..));
            pass.set_index_buffer(p.indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..p.index_count, 0, 0..1);
        }
    }
}
