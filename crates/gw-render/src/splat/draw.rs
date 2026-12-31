//! Drawing the projected, sorted splats: over the viewport, whole or in
//! chunks, and as images of the nearest surface, with the pipelines and the
//! indirect draws' arguments that takes.

use super::{GpuSplats, OCCLUDER_FORMAT, SplatRenderer};
use crate::selection::{
    NO_SURFACE, SURFACE_DEPTH_FORMAT, SURFACE_FORMAT, SURFACE_IDS_FORMAT, SelectFrame, SurfaceKey,
};
use crate::target::ViewportTarget;

/// The pipelines keeping the nearest fragment: the surface image (the
/// trainer's views), it with the splat at each pixel (depth-limited
/// selection and previews), and a sky direction's depth map of the
/// splats, alone and with the splat at each texel.
pub(super) fn nearest_pipelines(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
) -> [wgpu::RenderPipeline; 4] {
    let surface = [SURFACE_FORMAT];
    let surface_ids = [SURFACE_FORMAT, SURFACE_IDS_FORMAT];
    let ids = [SURFACE_IDS_FORMAT];
    [
        (
            "splat surface pipeline",
            "fs_surface",
            SURFACE_DEPTH_FORMAT,
            &surface[..],
        ),
        (
            "splat surface and ids pipeline",
            "fs_surface_ids",
            SURFACE_DEPTH_FORMAT,
            &surface_ids,
        ),
        (
            "splat sky occluder pipeline",
            "fs_occluder",
            OCCLUDER_FORMAT,
            &[],
        ),
        (
            "splat sky occluder and ids pipeline",
            "fs_occluder_ids",
            OCCLUDER_FORMAT,
            &ids,
        ),
    ]
    .map(|(label, entry, depth, colors)| {
        nearest_pipeline(device, layout, shader, (label, entry), depth, colors)
    })
}

/// A pipeline drawing the splats with `entry` (named `label`) into depth
/// of `depth_format` and into targets of `colors`, unblended: the depth
/// test keeps the nearest opaque-enough fragment.
fn nearest_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    (label, entry): (&str, &str),
    depth_format: wgpu::TextureFormat,
    colors: &[wgpu::TextureFormat],
) -> wgpu::RenderPipeline {
    let targets: Vec<_> = colors
        .iter()
        .map(|&format| Some(wgpu::ColorTargetState::from(format)))
        .collect();
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        // A triangle per splat (`vs_main`).
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: depth_format,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Less),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            targets: &targets,
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// The chunks [`SplatRenderer::paint_chunked`] draws the splats in
/// (`DRAW_CHUNKS` in `splat.wgsl`). Each but the last is followed by a pass
/// over the target ([`ViewportTarget::mark`]); the fewer there are, the
/// more of each is drawn over pixels already opaque.
pub(super) const DRAW_CHUNKS: u64 = 8;

/// Byte offset in `draw_args` of the draw of a chunk of the splats (that of
/// all of them is at 0).
pub(super) fn chunk_offset(chunk: u64) -> u64 {
    16 * (1 + chunk)
}

/// The arguments of the splats' indirect draws (`draw_args` in
/// `splat.wgsl`): of all of them, then of each chunk.
pub(super) fn draw_args_buffer(device: &wgpu::Device) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("splat draw args"),
        size: 16 * (1 + DRAW_CHUNKS),
        // COPY_SRC: tests read it back.
        usage: wgpu::BufferUsages::INDIRECT
            | wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    })
}

impl SplatRenderer {
    /// Draws the surface image (see `selection.rs`) for depth-limited
    /// selection and previews (`PreviewStage::seen`), with the splat each pixel shows,
    /// unless it was drawn for `key` already. Uses the uniforms
    /// [`SplatRenderer::prepare`] wrote this frame.
    pub(super) fn draw_surface(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        splats: &mut GpuSplats,
        frame: &SelectFrame<'_>,
        key: SurfaceKey,
    ) {
        let targets = splats.selection.targets(device, &self.select, frame.size());
        if targets.surface_for.as_ref() == Some(&key) {
            return;
        }
        targets.surface_for = Some(key);
        let ids = targets.ids.create_view(&Default::default());
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("splat surface"),
            color_attachments: &[
                Some(wgpu::RenderPassColorAttachment {
                    view: &targets.surface,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: NO_SURFACE,
                            g: 0.0,
                            b: 0.0,
                            a: 0.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                }),
                Some(wgpu::RenderPassColorAttachment {
                    view: &ids,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                }),
            ],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &targets.surface_depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        self.draw_nearest(&mut pass, splats, &self.surface_ids_pipeline);
    }

    /// Draws the nearest surface the splats show (`fs_surface`: the view
    /// depth of the nearest fragment at least `SURFACE_ALPHA` opaque) into
    /// a pass with a [`SURFACE_FORMAT`] target cleared to [`NO_SURFACE`] and a
    /// [`SURFACE_DEPTH_FORMAT`] depth cleared to 1. Uses the uniforms
    /// [`SplatRenderer::prepare`] wrote.
    pub fn paint_surface(&self, pass: &mut wgpu::RenderPass<'_>, splats: &GpuSplats) {
        self.draw_nearest(pass, splats, &self.surface_pipeline);
    }

    /// Draws every splat with `pipeline`, one of the depth-tested
    /// `nearest_pipeline`s that keep the nearest fragment.
    fn draw_nearest(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        splats: &GpuSplats,
        pipeline: &wgpu::RenderPipeline,
    ) {
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &splats.groups.splats, &[]);
        pass.set_bind_group(1, &self.no_occluder, &[]);
        pass.set_bind_group(2, &self.no_sun, &[]);
        pass.set_bind_group(3, &self.no_soft, &[]);
        pass.draw(0..3 * splats.count, 0..1);
    }

    /// Records the draw into `pass`, front to back, each splat blended under
    /// what's there (so cleared to transparent, or holding only what's in
    /// front of the splats). The viewport must already be set to the area the
    /// splats should cover. `occluder` holds the view depth of meshes drawn
    /// with the splats (with
    /// [`FrameParams::mesh_occlusion`](super::FrameParams::mesh_occlusion)).
    pub fn paint(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        splats: &GpuSplats,
        occluder: Option<&wgpu::BindGroup>,
    ) {
        if splats.count == 0 {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &splats.groups.draw, &[]);
        pass.set_bind_group(1, occluder.unwrap_or(&self.no_occluder), &[]);
        // A triangle per splat `prepare` listed as visible.
        pass.draw_indirect(&splats.draw_args, 0);
    }

    /// Dims what `pass` (one of [`ViewportTarget::paint_layer`]) holds by the
    /// splats covering it: those in front of
    /// [`FrameParams::grid_plane`](super::FrameParams::grid_plane). Each lets
    /// through its share of what's there, so their order doesn't matter; drawn in
    /// memory order rather than the sort's, they're no faster.
    pub fn paint_cover(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        splats: &GpuSplats,
        occluder: Option<&wgpu::BindGroup>,
    ) {
        if splats.count == 0 {
            return;
        }
        pass.set_pipeline(&self.cover_pipeline);
        pass.set_bind_group(0, &splats.groups.draw, &[]);
        pass.set_bind_group(1, occluder.unwrap_or(&self.no_occluder), &[]);
        pass.draw_indirect(&splats.draw_args, 0);
    }

    /// [`SplatRenderer::paint`] into `target`, in chunks, between which the
    /// pixels already opaque are marked ([`ViewportTarget::mark`]) and left out
    /// of the chunks after them.
    pub fn paint_chunked(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target: &mut ViewportTarget,
        splats: &GpuSplats,
        occluder: Option<&wgpu::BindGroup>,
    ) {
        if splats.count == 0 {
            return;
        }
        for k in 0..DRAW_CHUNKS {
            if k > 0 {
                target.mark(encoder);
            }
            let mut pass = target.marked_pass(encoder);
            pass.set_pipeline(&self.marked_pipeline);
            pass.set_bind_group(0, &splats.groups.draw, &[]);
            pass.set_bind_group(1, occluder.unwrap_or(&self.no_occluder), &[]);
            pass.draw_indirect(&splats.draw_args, chunk_offset(k));
        }
    }

    /// A pipeline drawing the splats' view depth and coverage into `format`
    /// targets (`fs_depth`: premultiplied, r = α-weighted depth, g =
    /// coverage), for [`SplatRenderer::paint_with`]. `format` must be
    /// blendable, and may have two channels: the splats are drawn back to
    /// front, each blended over those before it.
    pub(crate) fn depth_pipeline(
        &self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
    ) -> wgpu::RenderPipeline {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("splat depth pipeline"),
            layout: Some(&self.draw_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &self.shader,
                entry_point: Some("vs_projected"),
                compilation_options: wgpu::PipelineCompilationOptions {
                    constants: &[("BACK_TO_FRONT", 1.0)],
                    ..Default::default()
                },
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &self.shader,
                entry_point: Some("fs_depth"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        })
    }

    /// [`SplatRenderer::paint`] with another pipeline made for the main
    /// draw's layout (such as [`SplatRenderer::depth_pipeline`]).
    pub(crate) fn paint_with(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        splats: &GpuSplats,
        pipeline: &wgpu::RenderPipeline,
    ) {
        if splats.count == 0 {
            return;
        }
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &splats.groups.draw, &[]);
        pass.set_bind_group(1, &self.no_occluder, &[]);
        pass.draw_indirect(&splats.draw_args, 0);
    }
}
