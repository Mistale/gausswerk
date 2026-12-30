//! How splats marked in a color are drawn ([`TintLook`]).

use glam::Vec3;

/// What marked splats look like: their own colors moved toward one, a
/// pattern in it drawn over them, or both. Selections are a flat color, any
/// the user likes, so what's marked beside them is told apart by a pattern.
///
/// Make one with [`Self::new`] or [`Self::patterned`], and change its fields.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct TintLook {
    /// sRGB, 0 to 1.
    pub color: Vec3,
    /// How far the splats go from their own color to this one, 0 to 1.
    pub fill: f32,
    /// Drawn over them in the color, nearly opaque.
    pub pattern: Option<TintPattern>,
}

impl TintLook {
    /// All of each splat toward `color`, enough to stand out with their own
    /// still showing.
    pub fn new(color: Vec3) -> Self {
        Self {
            color,
            fill: 0.6,
            pattern: None,
        }
    }

    /// `pattern` in `color`, over splats that are only faintly tinted, so
    /// that small marks show between the pattern's lines too.
    pub fn patterned(color: Vec3, pattern: TintPattern) -> Self {
        Self {
            color,
            fill: 0.15,
            pattern: Some(pattern),
        }
    }
}

/// A pattern over marked splats. It's of a size in screen points and stays
/// put on the screen, so that it runs on from splat to splat.
///
/// The numbers are what `pattern_cover` in gw-render's `splat.wgsl` knows
/// them by: a new one gets a case there, and a place in [`Self::ALL`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
#[repr(u32)]
pub enum TintPattern {
    /// Diagonal stripes, up to the right: /
    RisingStripes = 1,
    /// Diagonal stripes, down to the right: \
    FallingStripes = 2,
}

impl TintPattern {
    pub const ALL: [Self; 2] = [Self::RisingStripes, Self::FallingStripes];

    /// What sandboxed plugins ask for it by.
    pub const fn name(self) -> &'static str {
        match self {
            Self::RisingStripes => "rising-stripes",
            Self::FallingStripes => "falling-stripes",
        }
    }
}
