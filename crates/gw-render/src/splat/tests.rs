//! GPU tests of drawing splat clouds.
//!
//! The tests are in a module per area (`tests/*.rs`); this file holds the
//! helpers more than one area uses, which the areas see through
//! `use super::*`. A helper one area uses stays there.

use glam::{Mat3, Vec3};
use gw_core::encoding::SH_C0;
use gw_core::lattice::Lattice;
use gw_core::{SelectionMode, SelectionShape, SplatCloud, SplatState, TintLook, TintPattern};
use gw_gpu::testing::{device, read_u32s};

use super::preview::Recolor;
use super::*;
use crate::placement::LayerParams;
use crate::relight::Relight;
use crate::selection::SelectionRequest;

mod drawing;
mod selection;
mod sh_parts;
mod sorting;

/// An opaque, mid-gray splat.
fn push_gray_splat(cloud: &mut SplatCloud, position: [f32; 3]) {
    cloud.positions.push(position);
    cloud.scales.push([0.0; 3]);
    cloud.rotations.push([1.0, 0.0, 0.0, 0.0]);
    cloud.opacities.push(10.0);
    cloud.sh_dc.push([0.0; 3]);
    cloud
        .sh_rest
        .extend(std::iter::repeat_n(0.0, cloud.sh_rest_count()));
}
