//! Color touch-ups: painting splats toward a color, e.g. to fix leaves or
//! roof tiles that picked up the sky's color.
//!
//! Colors here are display colors (0..1, sRGB-encoded as 3DGS stores them),
//! after the splat's layer color adjustment. An edit changes the
//! view-independent color (SH DC) and can fade the view-dependent rest,
//! which is often where stray sky reflections live. It can also fade splats
//! out (a soft eraser) or make them more opaque. Mesh faces are painted
//! through their vertex colors ([`paint_faces`]).

use glam::{IVec3, Mat3, Vec2, Vec3};

use crate::encoding::{logit, rgb_to_sh_dc, sh_dc_to_rgb, sigmoid};
use crate::{Command, Document, SplatState, SplatsEdit, TintLook};

mod faces;

pub use self::faces::{FacePaint, SurfaceTriangle, preview_paint, stroke_face_paints};
pub(crate) use self::faces::{paint_faces, selected_face_surface};

/// Rec. 709 luma weights.
const LUMA: Vec3 = Vec3::new(0.2126, 0.7152, 0.0722);

/// How a painted splat's color moves toward the paint color.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PaintMode {
    /// Toward the paint color itself.
    #[default]
    Paint,
    /// Toward the paint color's hue and saturation at the splat's own
    /// brightness, so shading and texture stay.
    Tint,
}

impl PaintMode {
    pub const ALL: [Self; 2] = [Self::Paint, Self::Tint];

    pub fn label(self) -> &'static str {
        match self {
            Self::Paint => "Paint",
            Self::Tint => "Tint",
        }
    }
}

/// What a stroke paints with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Paint {
    /// Change the color.
    pub recolor: bool,
    /// Display color, 0..1.
    pub color: Vec3,
    pub mode: PaintMode,
    /// How far a fully painted splat moves toward the targets, 0..1.
    pub strength: f32,
    /// How much of the view-dependent color a fully painted splat loses, 0..1.
    pub flatten: f32,
    /// Change the opacity.
    pub set_opacity: bool,
    /// Target opacity as seen (after the layer's opacity), 0..1. 0 fades
    /// splats out; ones that end up invisible are deleted.
    pub opacity: f32,
}

impl Default for Paint {
    fn default() -> Self {
        Self {
            recolor: true,
            color: Vec3::new(0.25, 0.4, 0.2),
            mode: PaintMode::Paint,
            strength: 0.8,
            flatten: 1.0,
            set_opacity: false,
            opacity: 0.0,
        }
    }
}

/// Splats painted below this opacity (as seen) are deleted: they'd be
/// invisible, yet still sorted, drawn and selectable.
pub const MIN_OPACITY: f32 = 1.0 / 255.0;

impl Paint {
    /// Whether painting changes anything at all.
    pub fn is_active(&self) -> bool {
        self.strength > 0.0 && (self.recolor || self.set_opacity)
    }

    /// The opacity `alpha` (as seen) becomes when painted with weight `w`.
    pub fn apply_opacity(&self, alpha: f32, w: f32) -> f32 {
        alpha + (self.opacity - alpha) * (w * self.strength).clamp(0.0, 1.0)
    }

    /// The display color `base` becomes when painted with weight `w` (0..1,
    /// the brush falloff; [`Paint::strength`] is applied on top).
    pub fn apply(&self, base: Vec3, w: f32) -> Vec3 {
        let target = match self.mode {
            PaintMode::Paint => self.color,
            PaintMode::Tint => tint(base, self.color),
        };
        base.lerp(target, (w * self.strength).clamp(0.0, 1.0))
    }

    /// Factor for the view-dependent SH coefficients at weight `w`.
    pub fn rest_factor(&self, w: f32) -> f32 {
        1.0 - (w * self.strength * self.flatten).clamp(0.0, 1.0)
    }

    /// What painting with weight `w` makes of a splat whose stored SH DC
    /// and opacity are `sh_dc` and `opacity`, in a layer that shows it as
    /// `look` has it. What painting doesn't change stays as it is.
    pub fn paint_splat(&self, look: &LayerLook, sh_dc: [f32; 3], opacity: f32, w: f32) -> Painted {
        let mut out = Painted {
            sh_dc,
            rest_factor: 1.0,
            opacity,
            faded: false,
        };
        if self.recolor {
            let painted = self.apply(look.matrix * sh_dc_to_rgb(sh_dc), w);
            out.sh_dc = rgb_to_sh_dc(look.inverse * painted);
            out.rest_factor = self.rest_factor(w);
        }
        // A layer faded out completely shows nothing to paint against.
        if self.set_opacity && look.opacity > 1e-4 {
            let painted = self.apply_opacity(sigmoid(opacity) * look.opacity, w);
            out.faded = painted < MIN_OPACITY;
            out.opacity = logit(painted.max(MIN_OPACITY) / look.opacity);
        }
        out
    }
}

/// How the renderer shows a paint stroke in progress: the splats it hit so
/// far, drawn painted. Build one with `..PaintPreview::new(paint)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaintPreview {
    pub paint: Paint,
    /// Only selected splats get paint.
    pub only_selected: bool,
    /// The brush's [`falloff`] hardness: each splat a brush stroke hit is
    /// drawn painted at the weight the falloff gives its center's distance
    /// from the stroke on screen (over the brush radius). `None`: every hit
    /// splat at full weight.
    pub hardness: Option<f32>,
    /// With a `hardness`: the fraction of the stroke's radius the falloff
    /// spans, 1 by default. Splats hit farther out are hit all the same,
    /// at weight 0, drawn as they are: a tool that reads the splats around
    /// its brush (Paint's Blend averages them) reaches past it.
    pub falloff_span: f32,
    /// Blend instead of paint: each hit splat with a weight moves toward
    /// the opacity-weighted average of the SH coefficients of the hit
    /// splats around it in 3D, over about this radius (world units), as
    /// the Paint tool's Blend works it out (`paint.color`, `paint.mode`
    /// and `paint.recolor` aren't used). 0: the radius isn't known yet,
    /// and the hit splats are drawn as they are.
    pub blend: Option<f32>,
    /// Stamp instead of paint: each hit splat with a weight moves toward
    /// the SH coefficients of the splat seen this far away on screen
    /// (viewport pixels), its source: [`StampCells::source_at`] where it's
    /// seen plus this offset, of the splats of the layer the stroke hits
    /// that the renderer finds seen at each pixel. As the Paint tool's Stamp
    /// copies them (`paint.color`, `paint.mode` and `paint.recolor`
    /// aren't used); a splat with no source is drawn as it is.
    pub stamp: Option<Vec2>,
    /// Mark instead of paint: each hit splat is drawn in this look, whatever
    /// the other fields say, as a tool shows what its stroke took in
    /// ([`Self::marked`]). Faces aren't marked.
    pub look: Option<TintLook>,
}

impl PaintPreview {
    /// Every hit splat marked in `look` rather than painted.
    pub fn marked(look: TintLook) -> Self {
        Self {
            look: Some(look),
            ..Self::new(Paint::default())
        }
    }

    /// `paint` on every hit splat, at full weight.
    pub fn new(paint: Paint) -> Self {
        Self {
            paint,
            only_selected: false,
            hardness: None,
            falloff_span: 1.0,
            blend: None,
            stamp: None,
            look: None,
        }
    }
}

/// The averages a Blend preview ([`PaintPreview::blend`]) drew from, as the
/// renderer reads them back when the stroke ends: the cells of a grid
/// `cell` world units wide ([`Self::CELLS_PER_RADIUS`] across the blend
/// radius) that it filled,
/// each with the opacity-weighted sums of the splats' SH coefficients
/// around it, blurred over the cells around it, as the Paint tool's Blend
/// works them out.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BlendCells {
    /// World units.
    pub cell: f32,
    /// SH floats per splat after the base color the sums hold
    /// (`SplatCloud::sh_rest_count`): those the GPU holds.
    pub sh_rest_count: usize,
    /// Each cell: its world position divided by `cell`, floored.
    pub cells: Vec<IVec3>,
    /// Per cell, `4 + sh_rest_count` floats: the summed opacity, then the
    /// sums of the base color's three coefficients and of the rest, laid
    /// out as `SplatCloud::sh_rest`.
    pub sums: Vec<f32>,
}

impl BlendCells {
    /// Cells across the blend radius: a cell is this fraction of it wide.
    pub const CELLS_PER_RADIUS: f32 = 4.0;

    /// How far a cell's sums are blurred, in cells: with the interpolation's
    /// cell, a splat's average reaches about `3.5 / CELLS_PER_RADIUS` of the
    /// blend radius. `blend.wgsl`'s `BLUR` in gw-gpu-paint mirrors it.
    pub const BLUR: f32 = 2.5;
}

/// The splats a Stamp preview ([`PaintPreview::stamp`]) copies from, as
/// the renderer reads them back when the stroke ends: a cell per viewport
/// pixel, holding the splat seen there (of the splats' fragments at the
/// pixel at least [`StampCells::MIN_ALPHA`] opaque, the nearest one's), if
/// it's of the stroke's layer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StampCells {
    /// Where the viewport's top left is in the cells' pixels: the renderer
    /// may draw past the viewport's edges (the app sets it).
    pub origin: Vec2,
    /// Cells (pixels) across and down.
    pub size: [u32; 2],
    /// Per cell, a row at a time from the viewport's top left: its splat,
    /// or `u32::MAX` for none.
    pub splats: Vec<u32>,
}

impl StampCells {
    /// How many rings of cells around an empty one [`Self::source_at`]
    /// looks in: enough to bridge a gap between splats, without reaching
    /// across empty space.
    pub const REACH: i32 = 2;
    /// The opacity (as seen) a source needs: the renderer's surface depth
    /// takes fragments this opaque, so faint floaters aren't copied.
    pub const MIN_ALPHA: f32 = 0.35;

    /// The splat a stamp copies to one seen at viewport pixel `px` minus
    /// the offset (the source's pixel `px`): the one seen there,
    /// else of the nearest ring of cells around it that holds any, the one
    /// whose cell's center is nearest `px` (the first, a row at a time,
    /// on a tie), up to [`Self::REACH`] rings out. `None` off the
    /// viewport or with none in reach. gw-gpu-paint's `stamp.wgsl`
    /// mirrors this.
    pub fn source_at(&self, px: Vec2) -> Option<u32> {
        let px = px + self.origin;
        let [w, h] = self.size.map(|s| s as i32);
        let c = px.floor();
        if !(c.x >= 0.0 && c.y >= 0.0 && c.x < w as f32 && c.y < h as f32) {
            return None;
        }
        let (cx, cy) = (c.x as i32, c.y as i32);
        let at = |x: i32, y: i32| self.splats[(y * w + x) as usize];
        if at(cx, cy) != u32::MAX {
            return Some(at(cx, cy));
        }
        for r in 1..=Self::REACH {
            let mut best: Option<(f32, u32)> = None;
            for y in (cy - r).max(0)..=(cy + r).min(h - 1) {
                for x in (cx - r).max(0)..=(cx + r).min(w - 1) {
                    let splat = at(x, y);
                    if (x - cx).abs().max((y - cy).abs()) != r || splat == u32::MAX {
                        continue;
                    }
                    let center = Vec2::new(x as f32, y as f32) + 0.5;
                    let d2 = center.distance_squared(px);
                    if best.is_none_or(|(b, _)| d2 < b) {
                        best = Some((d2, splat));
                    }
                }
            }
            if let Some((_, splat)) = best {
                return Some(splat);
            }
        }
        None
    }
}

/// `color`'s hue and saturation at `base`'s luma, desaturated as needed to
/// stay displayable.
pub fn tint(base: Vec3, color: Vec3) -> Vec3 {
    let luma = base.dot(LUMA).clamp(0.0, 1.0);
    let color_luma = color.dot(LUMA);
    if color_luma < 1e-4 {
        return Vec3::splat(luma);
    }
    let t = color * (luma / color_luma);
    let max = t.max_element();
    if max <= 1.0 {
        return t;
    }
    // Pull toward gray until the brightest channel fits.
    let gray = Vec3::splat(luma);
    gray + (t - gray) * ((1.0 - luma) / (max - luma).max(1e-6))
}

/// Brush falloff: 1 within `hardness` of the radius, easing to 0 at `d = 1`
/// (`d` = distance from the stroke / brush radius).
pub fn falloff(d: f32, hardness: f32) -> f32 {
    let h = hardness.clamp(0.0, 1.0);
    if d <= h {
        return 1.0;
    }
    if d >= 1.0 {
        return 0.0;
    }
    let t = (d - h) / (1.0 - h);
    // Smoothstep from 1 down to 0.
    1.0 - t * t * (3.0 - 2.0 * t)
}

/// How a layer shows its splats, which paint works against: colors and
/// opacity as seen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayerLook {
    /// The layer's color adjustment, stored color to display color.
    pub matrix: Mat3,
    pub inverse: Mat3,
    /// The layer's opacity, which multiplies its splats'.
    pub opacity: f32,
}

/// Each layer's [`LayerLook`].
pub(crate) fn layer_looks(doc: &Document) -> Vec<LayerLook> {
    doc.layers()
        .iter()
        .map(|l| {
            let m = l.adjust.matrix();
            // A fully desaturated layer can't be inverted: paint its stored
            // colors as they are.
            let (matrix, inverse) = if m.determinant().abs() < 1e-6 {
                (Mat3::IDENTITY, Mat3::IDENTITY)
            } else {
                (m, m.inverse())
            };
            LayerLook {
                matrix,
                inverse,
                opacity: l.adjust.opacity,
            }
        })
        .collect()
}

/// What painting makes of a splat's stored values ([`Paint::paint_splat`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Painted {
    pub sh_dc: [f32; 3],
    /// What its view-dependent coefficients are multiplied by.
    pub rest_factor: f32,
    /// Stored opacity; at least [`MIN_OPACITY`] as seen.
    pub opacity: f32,
    /// Painted below [`MIN_OPACITY`] as seen: to be deleted.
    pub faded: bool,
}

/// The opacity-weighted average display color of splats `indices` (each
/// also weighted by `weights`), view-independent part only. `None` if they
/// have no weight at all.
pub fn average_color(doc: &Document, indices: &[u32], weights: &[f32]) -> Option<Vec3> {
    let looks = layer_looks(doc);
    let (mut sum, mut total) = (Vec3::ZERO, 0.0);
    for (&i, &w) in indices.iter().zip(weights) {
        let i = i as usize;
        let alpha = 1.0 / (1.0 + (-doc.splats().opacities[i]).exp());
        let m = looks[doc.layer_of()[i] as usize].matrix;
        let rgb = (m * sh_dc_to_rgb(doc.splats().sh_dc[i])).clamp(Vec3::ZERO, Vec3::ONE);
        sum += rgb * alpha * w;
        total += alpha * w;
    }
    (total > 1e-6).then(|| sum / total)
}

/// Paints splats `indices` with weights `weights` (0..1 each), as one
/// undoable edit.
pub(crate) struct PaintSplats {
    name: String,
    paint: Paint,
    indices: Vec<u32>,
    weights: Vec<f32>,
    /// The painted splats' data from before, while the edit is applied.
    before: Option<Before>,
}

struct Before {
    dc: Vec<[f32; 3]>,
    rest: Vec<f32>,
    opacities: Vec<f32>,
    /// The splats that faded out (and were deleted), with their state
    /// from before.
    faded: Vec<(u32, SplatState)>,
}

impl PaintSplats {
    /// Returns `None` if nothing would change (no splat with any weight).
    pub(crate) fn new(
        name: impl Into<String>,
        paint: Paint,
        indices: Vec<u32>,
        weights: Vec<f32>,
    ) -> Option<Self> {
        assert_eq!(indices.len(), weights.len());
        let (indices, weights): (Vec<u32>, Vec<f32>) = indices
            .into_iter()
            .zip(weights)
            .filter(|&(_, w)| w > 0.0)
            .unzip();
        (!indices.is_empty() && paint.is_active()).then(|| Self {
            name: name.into(),
            paint,
            indices,
            weights,
            before: None,
        })
    }
}

impl Command for PaintSplats {
    fn name(&self) -> &str {
        &self.name
    }

    fn apply(&mut self, doc: &mut Document) {
        let looks = layer_looks(doc);
        let count = self.indices.len();
        let SplatsEdit {
            splats: mut cloud,
            states,
            layer_of,
            ..
        } = doc.edit_splats(&self.indices);
        let n = cloud.sh_rest_count();
        let mut before = Before {
            dc: Vec::with_capacity(count),
            rest: Vec::with_capacity(count * n),
            opacities: Vec::with_capacity(count),
            faded: Vec::new(),
        };
        for &i in &self.indices {
            let i = i as usize;
            before.dc.push(cloud.sh_dc[i]);
            before.opacities.push(cloud.opacities[i]);
            before.rest.extend_from_slice(cloud.sh_rest.row(i));
        }
        let faded = cloud.par_change(&self.indices, |cloud, range| {
            let mut faded = Vec::new();
            for (&i, &w) in self.indices[range.clone()].iter().zip(&self.weights[range]) {
                let i = i as usize;
                let look = &looks[layer_of[i] as usize];
                let painted = self
                    .paint
                    .paint_splat(look, cloud.sh_dc[i], cloud.opacities[i], w);
                cloud.sh_dc[i] = painted.sh_dc;
                if painted.rest_factor != 1.0 {
                    let coeffs = cloud.sh_rest.row_mut(i);
                    coeffs.iter_mut().for_each(|c| *c *= painted.rest_factor);
                }
                if painted.faded {
                    faded.push((i as u32, states[i]));
                } else {
                    cloud.opacities[i] = painted.opacity;
                }
            }
            faded
        });
        before.faded = faded.concat();
        // Faded-out splats get deleted (and so deselected).
        let faded: Vec<u32> = before.faded.iter().map(|&(i, _)| i).collect();
        if !faded.is_empty() {
            let states = doc.edit_states(&faded);
            for &i in &faded {
                let state = &mut states[i as usize];
                state.set(SplatState::DELETED, true);
                state.set(SplatState::SELECTED, false);
            }
        }
        self.before = Some(before);
    }

    fn revert(&mut self, doc: &mut Document) {
        let Some(before) = self.before.take() else {
            return;
        };
        let mut cloud = doc.edit_splats(&self.indices).splats;
        let n = cloud.sh_rest_count();
        cloud.par_change(&self.indices, |cloud, range| {
            for k in range {
                let i = self.indices[k] as usize;
                cloud.sh_dc[i] = before.dc[k];
                cloud
                    .sh_rest
                    .row_mut(i)
                    .copy_from_slice(&before.rest[k * n..(k + 1) * n]);
                cloud.opacities[i] = before.opacities[k];
            }
        });
        let faded: Vec<u32> = before.faded.iter().map(|&(i, _)| i).collect();
        if !faded.is_empty() {
            let states = doc.edit_states(&faded);
            for &(i, state) in &before.faded {
                states[i as usize] = state;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ColorAdjust, History, SplatCloud};

    fn doc(colors: &[Vec3]) -> Document {
        let mut cloud = SplatCloud::with_capacity(colors.len(), 9);
        for &c in colors {
            cloud.positions.push([0.0; 3]);
            cloud.scales.push([0.0; 3]);
            cloud.rotations.push([1.0, 0.0, 0.0, 0.0]);
            cloud.opacities.push(0.0);
            cloud.sh_dc.push(rgb_to_sh_dc(c));
            cloud.sh_rest.extend([0.1; 9]);
        }
        Document::new(cloud, "test")
    }

    fn rgb(doc: &Document, i: usize) -> Vec3 {
        sh_dc_to_rgb(doc.splats().sh_dc[i])
    }

    #[test]
    fn paints_with_weights_and_undoes_exactly() {
        let sky = Vec3::new(0.9, 0.95, 1.0);
        let mut doc = doc(&[sky, sky, sky]);
        let before = (doc.splats().sh_dc.clone(), doc.splats().sh_rest.clone());
        let paint = Paint {
            color: Vec3::new(0.2, 0.5, 0.1),
            mode: PaintMode::Paint,
            strength: 1.0,
            ..Default::default()
        };
        let cmd = PaintSplats::new("Paint", paint, vec![0, 2], vec![1.0, 0.5]).unwrap();
        let mut history = History::default();
        history.execute(&mut doc, Box::new(cmd));
        assert!(rgb(&doc, 0).abs_diff_eq(paint.color, 1e-5));
        assert!(rgb(&doc, 1).abs_diff_eq(sky, 1e-5));
        assert!(rgb(&doc, 2).abs_diff_eq(sky.lerp(paint.color, 0.5), 1e-5));
        // Fully painted: no view-dependent color left; half: half of it.
        assert!(doc.splats().sh_rest.row(0).iter().all(|&c| c == 0.0));
        assert!((doc.splats().sh_rest.row(2)[0] - 0.05).abs() < 1e-6);
        assert!(!doc.dirty().splats.is_empty());

        history.undo(&mut doc);
        assert_eq!(doc.splats().sh_dc, before.0);
        assert_eq!(doc.splats().sh_rest, before.1);
    }

    #[test]
    fn zero_weights_change_nothing() {
        let paint = Paint::default();
        assert!(PaintSplats::new("Paint", paint, vec![0, 1], vec![0.0, 0.0]).is_none());
    }

    #[test]
    fn tint_keeps_brightness() {
        let base = Vec3::new(0.3, 0.3, 0.3);
        let t = tint(base, Vec3::new(1.0, 0.0, 0.0));
        assert!((t.dot(LUMA) - 0.3).abs() < 1e-5);
        assert!(t.x > t.y && t.y == t.z);
        // Too bright for the hue: desaturated, never above 1.
        let t = tint(Vec3::splat(0.9), Vec3::new(0.0, 0.0, 1.0));
        assert!(t.max_element() <= 1.0 + 1e-6);
        assert!((t.dot(LUMA) - 0.9).abs() < 1e-5);
        assert_eq!(tint(base, Vec3::ZERO), base);
    }

    #[test]
    fn paints_display_colors_through_the_layer_adjustment() {
        let mut doc = doc(&[Vec3::splat(0.5)]);
        doc.layer_mut(0).adjust = ColorAdjust {
            brightness: 0.5,
            ..Default::default()
        };
        let m = doc.layers()[0].adjust.matrix();
        let paint = Paint {
            color: Vec3::new(0.2, 0.4, 0.3),
            strength: 1.0,
            ..Default::default()
        };
        let mut cmd = PaintSplats::new("Paint", paint, vec![0], vec![1.0]).unwrap();
        cmd.apply(&mut doc);
        // Shown through the layer's adjustment, it's the paint color.
        assert!((m * rgb(&doc, 0)).abs_diff_eq(paint.color, 1e-4));
        let avg = average_color(&doc, &[0], &[1.0]).unwrap();
        assert!(avg.abs_diff_eq(paint.color, 1e-4));
    }

    fn seen_opacity(doc: &Document, i: usize) -> f32 {
        sigmoid(doc.splats().opacities[i]) * doc.layer(i).adjust.opacity
    }

    #[test]
    fn paints_opacity_alone_and_deletes_what_fades_out() {
        let gray = Vec3::splat(0.5);
        let mut doc = doc(&[gray, gray, gray]);
        // Seen through a half-transparent layer: each splat shows 0.25.
        doc.layer_mut(0).adjust.opacity = 0.5;
        doc.set_flags(&[0], SplatState::SELECTED, true);
        let before = (doc.splats().opacities.clone(), doc.states().to_vec());
        let paint = Paint {
            recolor: false,
            set_opacity: true,
            opacity: 0.0,
            strength: 1.0,
            ..Default::default()
        };
        let cmd = PaintSplats::new("Fade", paint, vec![0, 1], vec![1.0, 0.5]).unwrap();
        let mut history = History::default();
        history.execute(&mut doc, Box::new(cmd));
        // Fully faded: deleted (and no longer selected); half: half as opaque.
        assert!(doc.states()[0].is_deleted() && !doc.states()[0].is_selected());
        assert!(!doc.states()[1].is_deleted());
        assert!((seen_opacity(&doc, 1) - 0.125).abs() < 1e-5);
        assert_eq!(seen_opacity(&doc, 2), 0.25);
        // The color is left alone.
        assert_eq!(rgb(&doc, 1), gray);
        assert!(doc.splats().sh_rest.values().all(|&c| c == 0.1));
        history.undo(&mut doc);
        assert_eq!(
            (doc.splats().opacities.clone(), doc.states().to_vec()),
            before
        );

        // Toward a higher target, as seen through the layer.
        let paint = Paint {
            opacity: 0.4,
            ..paint
        };
        let mut cmd = PaintSplats::new("Opacity", paint, vec![2], vec![1.0]).unwrap();
        cmd.apply(&mut doc);
        assert!((seen_opacity(&doc, 2) - 0.4).abs() < 1e-5);
    }

    #[test]
    fn nothing_to_paint_without_color_or_opacity() {
        let paint = Paint {
            recolor: false,
            ..Default::default()
        };
        assert!(PaintSplats::new("Paint", paint, vec![0], vec![1.0]).is_none());
    }

    #[test]
    fn a_stamp_takes_the_splat_seen_at_its_pixel_or_the_nearest_around() {
        // 10 × 6 pixels: splat 7 at cell (2, 1), splat 9 at (4, 1) and
        // splat 4 at (6, 4).
        let mut splats = vec![u32::MAX; 60];
        splats[12] = 7;
        splats[14] = 9;
        splats[46] = 4;
        let mut cells = StampCells {
            size: [10, 6],
            splats,
            ..Default::default()
        };
        let px = Vec2::new;
        assert_eq!(cells.source_at(px(2.5, 1.5)), Some(7));
        assert_eq!(cells.source_at(px(6.5, 4.5)), Some(4));
        // Both in the ring around: the nearer cell center.
        assert_eq!(cells.source_at(px(3.1, 1.5)), Some(7));
        assert_eq!(cells.source_at(px(3.9, 1.5)), Some(9));
        // The nearer ring wins over a nearer center in the next.
        assert_eq!(cells.source_at(px(5.9, 2.99)), Some(9));
        // Off the viewport, and out of reach.
        assert_eq!(cells.source_at(px(-0.1, 1.0)), None);
        assert_eq!(cells.source_at(px(10.0, 1.0)), None);
        // A viewport within the cells: its pixels from its top left.
        cells.origin = px(2.0, 1.0);
        assert_eq!(cells.source_at(px(0.5, 0.5)), Some(7));
        let far = StampCells {
            size: [20, 1],
            splats: (0..20).map(|x| if x == 0 { 3 } else { u32::MAX }).collect(),
            ..Default::default()
        };
        assert_eq!(far.source_at(px(2.5, 0.5)), Some(3));
        assert_eq!(far.source_at(px(3.5, 0.5)), None);
    }

    #[test]
    fn falloff_is_smooth() {
        assert_eq!(falloff(0.2, 0.5), 1.0);
        assert_eq!(falloff(1.0, 0.5), 0.0);
        assert!((falloff(0.75, 0.5) - 0.5).abs() < 1e-6);
        assert_eq!(falloff(0.5, 1.0), 1.0);
        assert_eq!(falloff(1.2, 1.0), 0.0);
    }
}
