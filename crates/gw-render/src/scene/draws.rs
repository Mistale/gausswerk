//! Mesh draws: their pipelines (`mesh.wgsl`, one per [`PipelineKey`]),
//! their per-draw uniforms, and the order they're recorded in.

use std::collections::HashMap;

use glam::{Mat3, Vec3};
use gw_core::mesh::Id;

use super::cache::Vertex;
use super::{
    COLOR_FORMAT, DEPTH_FORMAT, MeshDraw, SAMPLES, SceneRenderer, mat3_padded, mesh_shader_source,
    uniform_entry,
};

/// Mirrors `Draw` in `mesh.wgsl` (and the shadow shaders).
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct DrawUniform {
    model: [[f32; 4]; 4],
    normal: [[f32; 4]; 3],
    color: [[f32; 4]; 3],
    params: [f32; 4],
}

impl DrawUniform {
    pub(super) fn new(draw: &MeshDraw) -> Self {
        let model3 = Mat3::from_mat4(draw.model);
        Self {
            model: draw.model.to_cols_array_2d(),
            normal: mat3_padded(model3.inverse().transpose()),
            color: mat3_padded(draw.color),
            params: [draw.opacity, draw.receives as u32 as f32, 0.0, 0.0],
        }
    }
}

/// A mesh pipeline variant.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct PipelineKey {
    pub(super) blend: bool,
    /// Alpha-masked: opaque ones are drawn by a shader that can't discard
    /// (`fs_opaque` in `mesh.wgsl`).
    masked: bool,
    pub(super) double_sided: bool,
    /// The model matrix mirrors (negative determinant), which flips the
    /// winding of front faces.
    pub(super) mirrored: bool,
}

/// The mesh pipelines (`mesh.wgsl`), one per [`PipelineKey`] draws need.
pub(super) struct MeshPipelines {
    pub(super) module: wgpu::ShaderModule,
    /// The frame, material and draw bind groups.
    pub(super) layout: wgpu::PipelineLayout,
    /// Drawing meshes.
    pub(super) color: HashMap<PipelineKey, wgpu::RenderPipeline>,
    /// Writing meshes' depth alone, by their pipelines' keys: see-through
    /// ones' after their colors, opaque ones' before (not alpha-masked ones',
    /// whose depth takes their texture).
    pub(super) depth: HashMap<PipelineKey, wgpu::RenderPipeline>,
}

impl MeshPipelines {
    pub(super) fn new(device: &wgpu::Device, layouts: [&wgpu::BindGroupLayout; 3]) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("mesh.wgsl"),
            source: wgpu::ShaderSource::Wgsl(mesh_shader_source().into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mesh"),
            bind_group_layouts: &layouts.map(Some),
            immediate_size: 0,
        });
        Self {
            module,
            layout,
            color: HashMap::new(),
            depth: HashMap::new(),
        }
    }

    /// Makes the pipelines `items` need that aren't made yet.
    pub(super) fn make(&mut self, device: &wgpu::Device, items: &[Item]) {
        for item in items {
            self.make_for(device, item.key);
        }
    }

    /// Makes one of the pipelines most meshes need that isn't made yet (a
    /// blended one with its depth's): whether it did.
    pub(super) fn make_usual(&mut self, device: &wgpu::Device) -> bool {
        // The compiler's work is each entry point's, which the variants of
        // culling and winding share.
        let usual = [false, true].map(|blend| PipelineKey {
            blend,
            masked: false,
            double_sided: false,
            mirrored: false,
        });
        let Some(&key) = usual.iter().find(|&key| !self.color.contains_key(key)) else {
            return false;
        };
        self.make_for(device, key);
        true
    }

    /// Makes the pipelines meshes of `key` need that aren't made yet.
    fn make_for(&mut self, device: &wgpu::Device, key: PipelineKey) {
        if !self.color.contains_key(&key) {
            let pipeline = self.create(device, key, false);
            self.color.insert(key, pipeline);
        }
        if !key.masked && !self.depth.contains_key(&key) {
            let pipeline = self.create(device, key, true);
            self.depth.insert(key, pipeline);
        }
    }

    /// A pipeline drawing meshes, or with `depth_only` writing their depth and
    /// nothing else.
    fn create(
        &self,
        device: &wgpu::Device,
        key: PipelineKey,
        depth_only: bool,
    ) -> wgpu::RenderPipeline {
        let blend =
            (key.blend && !depth_only).then_some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING);
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("mesh"),
            layout: Some(&self.layout),
            vertex: wgpu::VertexState {
                module: &self.module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(Vertex::layout())],
            },
            primitive: wgpu::PrimitiveState {
                front_face: if key.mirrored {
                    wgpu::FrontFace::Cw
                } else {
                    wgpu::FrontFace::Ccw
                },
                cull_mode: (!key.double_sided).then_some(wgpu::Face::Back),
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                // Blended surfaces don't hide what's behind them.
                depth_write_enabled: Some(!key.blend || depth_only),
                // Opaque meshes' own depth may be there already.
                depth_compare: Some(if key.blend || key.masked || depth_only {
                    wgpu::CompareFunction::Greater
                } else {
                    wgpu::CompareFunction::GreaterEqual
                }),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: SAMPLES,
                ..Default::default()
            },
            fragment: Some(wgpu::FragmentState {
                module: &self.module,
                entry_point: Some(match (depth_only, key.blend, key.masked) {
                    (true, _, _) => "fs_depth_only",
                    (false, true, _) => "fs_blend",
                    (false, false, true) => "fs_masked",
                    (false, false, false) => "fs_opaque",
                }),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: COLOR_FORMAT,
                    blend,
                    write_mask: if depth_only {
                        wgpu::ColorWrites::empty()
                    } else {
                        wgpu::ColorWrites::ALL
                    },
                })],
            }),
            multiview_mask: None,
            cache: None,
        })
    }
}

/// The per-draw uniforms ([`DrawUniform`]), one every `stride` bytes of
/// `buffer`, bound at each draw's offset: group 2 of the mesh shaders.
pub(super) struct DrawGroup {
    pub(super) layout: wgpu::BindGroupLayout,
    buffer: wgpu::Buffer,
    pub(super) bind_group: wgpu::BindGroup,
    /// Bytes between per-draw uniforms (the device's offset alignment).
    pub(super) stride: u64,
}

impl DrawGroup {
    pub(super) fn new(device: &wgpu::Device) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("mesh draw"),
            entries: &[uniform_entry(
                0,
                wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                true,
            )],
        });
        let stride = u64::from(device.limits().min_uniform_buffer_offset_alignment)
            .max(size_of::<DrawUniform>() as u64);
        let (buffer, bind_group) = draw_buffer(device, &layout, stride, 64);
        Self {
            layout,
            buffer,
            bind_group,
            stride,
        }
    }

    /// A buffer of `count` draws' uniforms, in this layout and stride, and
    /// its bind group: for the passes that draw meshes with draws of their
    /// own (the sun's and the sky's maps, other crates' passes).
    pub(super) fn buffer_for(
        &self,
        device: &wgpu::Device,
        count: u64,
    ) -> (wgpu::Buffer, wgpu::BindGroup) {
        draw_buffer(device, &self.layout, self.stride, count)
    }
}

/// A mesh draw whose uniforms are written: [`SceneRenderer::write_draws`].
pub(super) struct Item {
    pub(super) key: PipelineKey,
    pub(super) primitive: Id,
    /// Index into [`super::SceneFrame::draws`].
    pub(super) draw: usize,
    /// Of its uniforms in the draw buffer.
    pub(super) offset: u32,
    /// Distance of the bounds' center from the eye, for sorting.
    distance: f32,
}

/// Draws ready to record, and their world bounds.
pub(super) struct Draws {
    pub(super) items: Vec<Item>,
    pub(super) lo: Vec3,
    pub(super) hi: Vec3,
}

pub(super) fn draw_buffer(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    stride: u64,
    count: u64,
) -> (wgpu::Buffer, wgpu::BindGroup) {
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("mesh draws"),
        size: stride * count.max(1),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("mesh draws"),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: &buffer,
                offset: 0,
                size: wgpu::BufferSize::new(size_of::<DrawUniform>() as u64),
            }),
        }],
    });
    (buffer, bind_group)
}

/// The items of `opaque` that aren't alpha-masked: masked ones are last.
pub(super) fn solid(opaque: &[Item]) -> &[Item] {
    &opaque[..opaque.partition_point(|i| !i.key.masked)]
}

impl SceneRenderer {
    /// Records `items` with their pipelines from `pipelines`.
    pub(super) fn draw_items(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        items: &[Item],
        pipelines: &HashMap<PipelineKey, wgpu::RenderPipeline>,
    ) {
        let mut current = None;
        for item in items {
            if current != Some(item.key) {
                pass.set_pipeline(&pipelines[&item.key]);
                current = Some(item.key);
            }
            let p = &self.cache.primitives[&item.primitive];
            let material = &self.cache.materials[&p.material];
            pass.set_bind_group(1, &material.bind_group, &[]);
            pass.set_bind_group(2, &self.draws.bind_group, &[item.offset]);
            pass.set_vertex_buffer(0, p.vertices.slice(..));
            pass.set_index_buffer(p.indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..p.index_count, 0, 0..1);
        }
    }

    /// Writes the per-draw uniforms of `draws` (those whose meshes are
    /// uploaded) and orders them for drawing: opaque ones grouped by
    /// pipeline, then blended ones far to near from `eye`.
    pub(super) fn write_draws(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        draws: &[MeshDraw],
        eye: Vec3,
    ) -> Draws {
        let mut items = Vec::with_capacity(draws.len());
        let mut uniforms: Vec<u8> = Vec::with_capacity(draws.len() * self.draws.stride as usize);
        let (mut lo, mut hi) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
        for (index, draw) in draws.iter().enumerate() {
            let Some(p) = self.cache.primitives.get(&draw.primitive) else {
                continue;
            };
            let Some(material) = self.cache.materials.get(&p.material) else {
                continue;
            };
            let center = draw.model.transform_point3((p.min + p.max) * 0.5);
            let (draw_lo, draw_hi) = gw_core::bounds::transformed_box(draw.model, p.min, p.max);
            lo = lo.min(draw_lo);
            hi = hi.max(draw_hi);
            let model3 = Mat3::from_mat4(draw.model);
            let uniform = DrawUniform::new(draw);
            let offset = uniforms.len() as u32;
            uniforms.extend_from_slice(bytemuck::bytes_of(&uniform));
            uniforms.resize(offset as usize + self.draws.stride as usize, 0);
            items.push(Item {
                key: PipelineKey {
                    blend: material.blend || draw.opacity < 0.999,
                    masked: material.masked,
                    double_sided: material.double_sided,
                    mirrored: model3.determinant() < 0.0,
                },
                primitive: draw.primitive,
                draw: index,
                offset,
                distance: (center - eye).length(),
            });
        }
        if uniforms.len() as u64 > self.draws.buffer.size() {
            let count = (uniforms.len() as u64 / self.draws.stride).next_power_of_two();
            (self.draws.buffer, self.draws.bind_group) =
                draw_buffer(device, &self.draws.layout, self.draws.stride, count);
        }
        if !uniforms.is_empty() {
            queue.write_buffer(&self.draws.buffer, 0, &uniforms);
        }
        items.sort_by(|a, b| {
            a.key.blend.cmp(&b.key.blend).then_with(|| {
                if a.key.blend {
                    b.distance.total_cmp(&a.distance)
                } else {
                    // Masked ones last, and near to far within a pipeline,
                    // so the depth test drops hidden fragments before
                    // they're shaded (see `surface_cut` in `mesh.wgsl`).
                    let order = |k: &PipelineKey| (k.masked, k.double_sided, k.mirrored);
                    order(&a.key)
                        .cmp(&order(&b.key))
                        .then(a.distance.total_cmp(&b.distance))
                }
            })
        });
        Draws { items, lo, hi }
    }
}
