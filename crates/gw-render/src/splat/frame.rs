//! What a frame of splats is drawn with ([`FrameParams`]).

use std::sync::Arc;

use glam::{Mat4, Vec3, Vec4};
use gw_core::lattice::Lattice;
use gw_core::soft::SoftField;
use gw_core::{SelectionMode, ShaderColors};

use super::preview::Recolor;
use super::tints::FrameTints;
use crate::placement::LayerParams;
use crate::relight::Relight;
use crate::selection::SelectionRequest;

/// What selections are highlighted in where nothing else is chosen (sRGB).
pub const DEFAULT_SELECTION_COLOR: Vec3 = Vec3::new(1.0, 0.78, 0.1);

/// Per-frame camera data for [`super::SplatRenderer::prepare`].
#[derive(Debug, Clone)]
pub struct FrameParams {
    pub view: Mat4,
    pub proj: Mat4,
    /// Viewport size in physical pixels.
    pub viewport_px: [f32; 2],
    /// Highest spherical-harmonic degree to evaluate (0 = base color only).
    pub max_sh_degree: u32,
    /// Apply the Mip-Splatting 2D filter. Use for scenes trained with Mip-Splatting
    /// (or gsplat's antialiased mode); standard 3DGS scenes look thin with it.
    pub mip_filter: bool,
    /// Selection shape to evaluate this frame, if a selection tool is active.
    pub selection: Option<SelectionRequest>,
    /// While a selection is in progress, show its result live by combining the
    /// current hit set with the selection in this mode.
    pub selection_preview: Option<SelectionMode>,
    /// Draw locked splats gray and darker.
    pub tint_locked: bool,
    /// How marked splats are drawn.
    pub tints: FrameTints,
    /// How each layer is drawn, indexed by the layer ids in the splat state.
    pub layers: Vec<LayerParams>,
    /// A world-space transform to preview on the selected splats (while a
    /// transform gizmo is dragged), before it is baked into the data.
    pub selection_transform: Option<Mat4>,
    /// A lattice deformation (in world space) to preview on the selected
    /// splats, before it is baked into the data.
    pub selection_lattice: Option<Lattice>,
    /// Soft selection for [`FrameParams::selection_transform`]: the field
    /// around the selection, by which the splats near it follow the
    /// transform too (see `gw_core::soft`). Uploaded when it changes (a
    /// different `Arc`).
    pub selection_soft: Option<Arc<SoftField>>,
    /// Find the depth of what's seen at this pixel (viewport pixels, origin
    /// top-left); read it back with [`super::GpuSplats::poll_pick`].
    pub pick: Option<[f32; 2]>,
    /// Show this view-depth range (near, far) of a Range selection: splats
    /// in front of it are drawn cool gray, those beyond it warm gray.
    pub depth_range: Option<[f32; 2]>,
    /// While a stroke is in progress, draw the splats it hit so far (the hit
    /// set of [`FrameParams::selection`]) with another color or opacity.
    pub recolor: Option<Recolor>,
    /// Draw selected splats highlighted.
    pub tint_selected: bool,
    /// The color selected splats are highlighted in, and those a selection in
    /// progress would select or drop (sRGB, 0–1).
    pub selection_color: Vec3,
    /// Draw only the selected splats (depth maps of what's meshed).
    pub only_selected: bool,
    /// Draw a ring at each splat's edge, opaque enough to see whatever the
    /// splat's opacity: shows where faint splats reach (e.g. through a roof).
    pub rings: bool,
    /// Draw what this layer's crop cuts away too, as faint gray ghosts. Only
    /// drawn: they aren't picked or selected, and cast no shadows. The rings
    /// view leaves them out.
    pub ghost_cut: Option<usize>,
    /// Hide splats behind meshes, using the depth given to
    /// [`super::SplatRenderer::paint`] (see `SceneRenderer::occluder`).
    pub mesh_occlusion: bool,
    /// Multiplies the splats' light (in linear light, clipped at white), as
    /// the exposure does the meshes'. 1 leaves them as captured.
    pub exposure: f32,
    /// Relight the splats of relit layers with these lights (see
    /// [`crate::relight`]); `None` shows them as captured.
    pub relight: Option<Relight>,
    /// The ground grid's plane (normal xyz, offset w: `dot(n, p) + w = 0`), if
    /// it's shown: [`super::SplatRenderer::paint_cover`] draws the splats whose
    /// centers are on the camera's side of it.
    pub grid_plane: Option<Vec4>,
    /// A plugin's colors for the drawn splats, mixed into theirs after
    /// they're shaded.
    pub colors: Option<ShaderColors>,
}

impl FrameParams {
    /// The splats in `layers` shown as they are, without the viewport's
    /// previews or highlights, for drawing them away from the viewport.
    /// The camera is the identity: set `view`, `proj` and `viewport_px`.
    pub fn still(
        layers: Vec<LayerParams>,
        max_sh_degree: u32,
        mip_filter: bool,
        only_selected: bool,
    ) -> Self {
        Self {
            view: Mat4::IDENTITY,
            proj: Mat4::IDENTITY,
            viewport_px: [1.0; 2],
            max_sh_degree,
            mip_filter,
            selection: None,
            selection_preview: None,
            tints: FrameTints::default(),
            tint_locked: false,
            layers,
            selection_transform: None,
            selection_lattice: None,
            selection_soft: None,
            pick: None,
            depth_range: None,
            recolor: None,
            tint_selected: false,
            selection_color: DEFAULT_SELECTION_COLOR,
            only_selected,
            rings: false,
            ghost_cut: None,
            mesh_occlusion: false,
            exposure: 1.0,
            relight: None,
            grid_plane: None,
            colors: None,
        }
    }
}
