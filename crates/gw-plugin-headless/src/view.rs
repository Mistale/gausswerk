//! How the viewport shows the scene, which projects keep too.

use serde::{Deserialize, Serialize};

/// User-facing render options, set from the View menu. Saved between
/// sessions and in projects.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ViewSettings {
    /// Highest spherical-harmonic degree to render (0 = no view-dependent color).
    pub max_sh_degree: u32,
    /// The Mip-Splatting 2D filter, for scenes trained with it.
    pub mip_filter: bool,
    /// Rings at the splats' edges. A diagnostic view, so not saved: the app
    /// always starts without it.
    #[serde(skip)]
    pub rings: bool,
    /// Draw locked splats gray and darker, so they stand out.
    pub tint_locked: bool,
    /// While a crop volume is active, draw what its layer's crop cuts away
    /// too, as faint gray ghosts.
    pub ghost_cut: bool,
    /// Draw a grid on the ground plane.
    pub grid: bool,
    /// Draw the world axes at the origin.
    pub origin_axes: bool,
    /// Show the view cube in the viewport's corner.
    pub view_cube: bool,
}

impl ViewSettings {
    /// What [`Self::mip_filter`] is for, for its toggles' tooltips.
    pub const MIP_FILTER_HELP: &str = "For scenes trained with Mip-Splatting or gsplat's \
                                       antialiased mode. Standard 3DGS scenes look thin and \
                                       faint with it on.";

    /// What [`Self::rings`] shows, for its toggles' tooltips.
    pub const RINGS_HELP: &str = "Draws a ring at the edge of every splat, faint ones too: \
                                  shows where splats reach, e.g. those poking through a roof.";
}

impl Default for ViewSettings {
    fn default() -> Self {
        Self {
            max_sh_degree: 3,
            mip_filter: false,
            rings: false,
            tint_locked: true,
            ghost_cut: true,
            grid: true,
            origin_axes: true,
            view_cube: true,
        }
    }
}
