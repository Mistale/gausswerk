//! Selecting splats by what they are rather than where they are on screen:
//! color, opacity, size, shape and position.
//!
//! A filter ([`AttributeFilter`]) is a list of rules, each a range of one
//! attribute, that a splat must all pass. The GPU evaluates filters and
//! histograms (`attributes.wgsl` in gw-render, which mirrors
//! [`Evaluator::values`]); the CPU versions here are the reference, used for
//! tests and for the few splats a "select similar" click samples
//! ([`Sample`], [`Similarity`]).
//!
//! Values are as seen: colors are display colors (0..1, sRGB-encoded as 3DGS
//! stores them) after the layer's color adjustment, opacity includes the
//! layer's, and sizes and positions are in world space.

mod colors;
mod histograms;
mod similar;
mod values;

use glam::Vec3;

pub(crate) use self::colors::hsv;
pub use self::colors::{from_hsv, lab_distance, oklab};
pub use self::histograms::{BINS, Histogram, HistogramRequest, Histograms, histograms, widen};
pub use self::similar::{Sample, Similarity};
pub(crate) use self::values::Evaluator;
pub use self::values::{SplatValues, view_dependence};
use crate::Snapshot;
use crate::bits::words_where;

/// Rules a filter can hold (the GPU's uniform has room for this many).
pub const MAX_RULES: usize = 16;

/// Stands in for an open end of a range ("and above"), since shaders may
/// assume there are no infinities.
pub const OPEN: f32 = 3.0e38;

/// A per-splat quantity a filter can test.
///
/// The order is the GPU's (`attributes.wgsl`): don't reorder.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Attribute {
    /// HSV hue of the base color, in degrees (0 = red, 120 = green, 240 = blue).
    Hue,
    /// HSV saturation, 0..1.
    Saturation,
    /// HSV value: the brightest channel, 0..1.
    Brightness,
    Red,
    Green,
    Blue,
    /// Perceptual distance (Oklab) from [`References::color`].
    ColorDifference,
    /// 0..1, as seen.
    Opacity,
    /// Standard deviation along the splat's longest axis, in world units.
    Size,
    /// Product of the two longest standard deviations: how much surface it covers.
    Area,
    /// Longest over second-longest axis: 1 for discs and balls, large for needles.
    Elongation,
    /// Position along [`References::up`].
    Height,
    /// Distance from [`References::center`].
    Distance,
    /// How much the color changes with the viewing angle (RMS over all
    /// directions of the higher SH bands, in display color units).
    ViewDependence,
}

/// What an attribute describes, for grouping them in menus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttributeGroup {
    Color,
    Shape,
    Position,
}

impl AttributeGroup {
    pub const ALL: [Self; 3] = [Self::Color, Self::Shape, Self::Position];

    pub fn label(self) -> &'static str {
        match self {
            Self::Color => "Color",
            Self::Shape => "Opacity and shape",
            Self::Position => "Position",
        }
    }
}

/// How an attribute's histogram axis is spaced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scale {
    Linear,
    /// Base 10: sizes span orders of magnitude.
    Log,
}

impl Attribute {
    pub const COUNT: usize = 14;
    pub const ALL: [Attribute; Self::COUNT] = [
        Self::Hue,
        Self::Saturation,
        Self::Brightness,
        Self::Red,
        Self::Green,
        Self::Blue,
        Self::ColorDifference,
        Self::Opacity,
        Self::Size,
        Self::Area,
        Self::Elongation,
        Self::Height,
        Self::Distance,
        Self::ViewDependence,
    ];

    pub fn index(self) -> usize {
        self as usize
    }

    /// What files and recipes call it.
    pub const fn id(self) -> &'static str {
        match self {
            Self::Hue => "hue",
            Self::Saturation => "saturation",
            Self::Brightness => "brightness",
            Self::Red => "red",
            Self::Green => "green",
            Self::Blue => "blue",
            Self::ColorDifference => "color_difference",
            Self::Opacity => "opacity",
            Self::Size => "size",
            Self::Area => "area",
            Self::Elongation => "elongation",
            Self::Height => "height",
            Self::Distance => "distance",
            Self::ViewDependence => "view_dependence",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Hue => "Hue",
            Self::Saturation => "Saturation",
            Self::Brightness => "Brightness",
            Self::Red => "Red",
            Self::Green => "Green",
            Self::Blue => "Blue",
            Self::ColorDifference => "Color difference",
            Self::Opacity => "Opacity",
            Self::Size => "Size",
            Self::Area => "Area",
            Self::Elongation => "Elongation",
            Self::Height => "Height",
            Self::Distance => "Distance",
            Self::ViewDependence => "View-dependent color",
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::Hue => {
                "Hue of the base color in degrees: 0 red, 60 yellow, 120 green, \
                          180 cyan, 240 blue, 300 magenta. A range may wrap around 0."
            }
            Self::Saturation => "How colorful the base color is: 0 gray, 1 pure color.",
            Self::Brightness => "The base color's brightest channel: 0 black, 1 full.",
            Self::Red | Self::Green | Self::Blue => "One channel of the base color, 0..1.",
            Self::ColorDifference => {
                "How different the base color is from a reference color, perceptually \
                 (Oklab): about 0.02 is barely visible, 0.1 clearly different, 1 black \
                 against white."
            }
            Self::Opacity => "Opacity as seen, layer opacity included.",
            Self::Size => {
                "Standard deviation along the splat's longest axis, in scene \
                           units. Large splats are often sky or blurry background."
            }
            Self::Area => {
                "The two longest standard deviations multiplied: how much \
                           surface a splat covers."
            }
            Self::Elongation => {
                "Longest axis over the second longest: 1 for discs and \
                                 balls, large for needles and streaks."
            }
            Self::Height => "Position along the scene's up axis.",
            Self::Distance => {
                "Distance from a center point (the orbit point when the \
                               rule was added). Far-away splats are often floaters."
            }
            Self::ViewDependence => {
                "How much the color changes with the viewing angle. \
                                     Reflections and floaters that fake them are high."
            }
        }
    }

    pub fn group(self) -> AttributeGroup {
        match self {
            Self::Hue
            | Self::Saturation
            | Self::Brightness
            | Self::Red
            | Self::Green
            | Self::Blue
            | Self::ColorDifference
            | Self::ViewDependence => AttributeGroup::Color,
            Self::Opacity | Self::Size | Self::Area | Self::Elongation => AttributeGroup::Shape,
            Self::Height | Self::Distance => AttributeGroup::Position,
        }
    }

    pub fn scale(self) -> Scale {
        match self {
            Self::Size | Self::Area | Self::Elongation => Scale::Log,
            _ => Scale::Linear,
        }
    }

    /// The histogram range for attributes whose values always lie in it,
    /// in axis units.
    pub fn fixed_domain(self) -> Option<[f32; 2]> {
        match self {
            Self::Hue => Some([0.0, 360.0]),
            Self::Saturation
            | Self::Brightness
            | Self::Red
            | Self::Green
            | Self::Blue
            | Self::Opacity => Some([0.0, 1.0]),
            _ => None,
        }
    }

    /// The smallest and largest value the attribute can take ([`OPEN`] if unbounded).
    pub fn limits(self) -> [f32; 2] {
        match self {
            Self::Hue => [0.0, 360.0],
            Self::Saturation
            | Self::Brightness
            | Self::Red
            | Self::Green
            | Self::Blue
            | Self::Opacity => [0.0, 1.0],
            Self::ColorDifference | Self::Size | Self::Area | Self::Distance => [0.0, OPEN],
            Self::ViewDependence => [0.0, OPEN],
            Self::Elongation => [1.0, OPEN],
            Self::Height => [-OPEN, OPEN],
        }
    }

    /// Whether a range may wrap around (hue: 330..30 is reds).
    pub fn wraps(self) -> bool {
        self == Self::Hue
    }

    /// A value's position on the histogram axis.
    pub fn to_axis(self, value: f32) -> f32 {
        match self.scale() {
            Scale::Linear => value,
            Scale::Log => value.max(1e-30).log10(),
        }
    }

    /// The value at a position on the histogram axis.
    pub fn from_axis(self, axis: f32) -> f32 {
        match self.scale() {
            Scale::Linear => axis,
            Scale::Log => 10f32.powf(axis),
        }
    }

    /// A value for showing, e.g. "123°" or "0.0042".
    pub fn format(self, value: f32) -> String {
        if value >= OPEN {
            return "∞".into();
        }
        if value <= -OPEN {
            return "−∞".into();
        }
        match self {
            Self::Hue => format!("{value:.0}°"),
            _ if self.fixed_domain().is_some() => format!("{value:.2}"),
            Self::Elongation => format!("{value:.1}×"),
            _ => format_significant(value, 3),
        }
    }
}

/// `value` with about `digits` significant digits, without an exponent for
/// everyday magnitudes.
pub fn format_significant(value: f32, digits: i32) -> String {
    if value == 0.0 || !value.is_finite() {
        return format!("{value}");
    }
    let magnitude = value.abs().log10().floor() as i32;
    if !(-4..=6).contains(&magnitude) {
        return format!("{value:.*e}", (digits - 1).max(0) as usize);
    }
    let decimals = (digits - 1 - magnitude).max(0) as usize;
    format!("{value:.decimals$}")
}

/// What position- and color-relative attributes are measured against.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct References {
    /// The scene's up direction (unit length), for [`Attribute::Height`].
    pub up: Vec3,
    /// For [`Attribute::Distance`], in world space.
    pub center: Vec3,
    /// Display color (0..1) for [`Attribute::ColorDifference`].
    pub color: Vec3,
    /// How much lightness counts in the color difference: 1 = Oklab's ΔE,
    /// 0 = only hue and chroma (shading doesn't matter).
    pub lightness: f32,
}

impl Default for References {
    fn default() -> Self {
        Self {
            up: Vec3::Y,
            center: Vec3::ZERO,
            color: Vec3::splat(0.5),
            lightness: 1.0,
        }
    }
}

/// One condition of a filter: the attribute's value lies in `min..=max`
/// (or outside it, if `invert`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rule {
    pub attribute: Attribute,
    pub min: f32,
    pub max: f32,
    pub invert: bool,
}

impl Rule {
    /// A rule that lets every value through, to be narrowed.
    pub fn open(attribute: Attribute) -> Self {
        let [min, max] = attribute.limits();
        Self {
            attribute,
            min,
            max,
            invert: false,
        }
    }

    pub fn new(attribute: Attribute, min: f32, max: f32) -> Self {
        Self {
            attribute,
            min,
            max,
            invert: false,
        }
    }

    /// Whether the range wraps around (a hue range from 330 to 30).
    pub fn wrapped(&self) -> bool {
        self.attribute.wraps() && self.min > self.max
    }

    pub fn matches(&self, value: f32) -> bool {
        let inside = if self.wrapped() {
            value >= self.min || value <= self.max
        } else {
            value >= self.min && value <= self.max
        };
        inside != self.invert
    }

    /// Whether the rule lets every possible value through (so it doesn't
    /// narrow anything down yet).
    pub fn passes_all(&self) -> bool {
        let [lo, hi] = self.attribute.limits();
        !self.invert && !self.wrapped() && self.min <= lo && self.max >= hi
    }
}

/// Splats whose attributes pass all of `rules`.
#[derive(Clone, Debug, PartialEq)]
pub struct AttributeFilter {
    /// At most [`MAX_RULES`]; further ones are ignored.
    pub rules: Vec<Rule>,
    pub references: References,
}

impl AttributeFilter {
    pub fn matches(&self, values: &SplatValues) -> bool {
        self.rules
            .iter()
            .take(MAX_RULES)
            .all(|r| r.matches(values.get(r.attribute)))
    }

    /// Whether any rule narrows the selection down.
    pub fn is_active(&self) -> bool {
        self.rules.iter().any(|r| !r.passes_all())
    }

    /// The selectable splats that pass, as a bitset (bit `i % 32` of word
    /// `i / 32`), computed on the CPU.
    pub fn hits(&self, doc: &Snapshot) -> Vec<u32> {
        let eval = Evaluator::new(doc, self.references);
        words_where(doc.states().len(), |i| {
            doc.is_selectable(i) && self.matches(&eval.values(i))
        })
    }
}

#[cfg(test)]
mod tests;
