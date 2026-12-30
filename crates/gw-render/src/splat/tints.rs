//! The looks splats are marked in ([`FrameTints`]), for the shader.

use gw_core::TintLook;

/// How many looks a frame has for splats marked ahead of it
/// ([`super::GpuSplats::write_tints`]): what fits, beside none and the
/// stroke's, in the bits a drawn splat's record has for them (`MARK` in
/// `splat.wgsl`).
pub const MAX_TINTS: usize = 14;

/// The looks marked splats are drawn in this frame.
#[derive(Debug, Clone)]
pub struct FrameTints {
    /// Those of the marks [`super::GpuSplats::write_tints`] made, [`MAX_TINTS`]
    /// at most. Marks of looks it hasn't don't show.
    pub looks: Vec<TintLook>,
    /// The look of the splats the stroke in progress hit so far, in place of
    /// what they're marked with.
    pub stroke: Option<TintLook>,
    /// Physical pixels per screen point, which patterns are measured in.
    pub pixels_per_point: f32,
}

impl Default for FrameTints {
    fn default() -> Self {
        Self {
            looks: Vec::new(),
            stroke: None,
            pixels_per_point: 1.0,
        }
    }
}

/// Mirrors `Tint` in `splat.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct TintGpu {
    /// sRGB, and how far the splats' own go toward it.
    color: [f32; 4],
    /// Which pattern (0: none), pixels per point, unused.
    pattern: [f32; 4],
}

/// By a mark's number: none, the frame's looks, the stroke's.
pub(super) type TintTable = [TintGpu; MAX_TINTS + 2];

impl FrameTints {
    pub(super) fn table(&self) -> TintTable {
        let gpu = |look: &TintLook| TintGpu {
            color: look
                .color
                .extend(look.fill)
                .clamp(glam::Vec4::ZERO, glam::Vec4::ONE)
                .to_array(),
            pattern: [
                look.pattern.map_or(0, |p| p as u32) as f32,
                self.pixels_per_point.max(0.1),
                0.0,
                0.0,
            ],
        };
        let mut table = TintTable::default();
        for (entry, look) in table[1..=MAX_TINTS].iter_mut().zip(&self.looks) {
            *entry = gpu(look);
        }
        table[MAX_TINTS + 1] = self.stroke.as_ref().map(gpu).unwrap_or_default();
        table
    }
}
