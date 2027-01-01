//! Separate: splits the splats into an object and its surroundings, from
//! strokes on each.
//!
//! Each splat goes to whichever stroke reaches it more cheaply along the
//! neighbour graph ([`crate::graph`]): one Dijkstra pass from all the
//! strokes' splats at once, each splat taking the side of the stroke that
//! reaches it first. A link between touching splats costs its length times
//! the fourth power ([`link_cost`]) of one plus its differences, each weighed
//! ([`Cues`]) and squared.
//!
//! The power is what makes edges count rather than distance. Costs add up
//! along a path, so without it the many small differences across a crumpled
//! object cost as much as the one edge around it, and the smooth floor's
//! stroke reaches the object's far parts first. The length stays out of it:
//! raised too, it charges more for crossing the same distance over sparse
//! splats, such as a plain floor's, than over dense ones.
//!
//! Each difference is measured in units of its median over the scene's
//! links ([`units`]), so a weight means the same whatever the scene's scale
//! or colors.
//!
//! No single difference finds the edge everywhere. A floor's gaps and
//! shadows are as sharp a change of color as where an object stands on it,
//! but the floor goes on flat across them, while the surface turns where
//! the object stands: orientation and creases tell those apart where color
//! doesn't. They're fitted to the neighbourhood (and colors are its median),
//! as single splats' differences are mostly noise.
//!
//! Height, or how steeply a link climbs, isn't a cue: it charges as much for
//! going down an object's own sides from a stroke on its top as for
//! climbing onto it from the floor, so the floor's stroke takes the lower
//! sides.
//!
//! An object's own sharp edges are creases too, but they bend away from the
//! viewer where the crease it stands in bends towards them, so they cost less
//! ([`CONVEX`]). Which way a surface faces isn't in the splats: a stroke's
//! splats face the eye that saw them, and each splat reached faces the way
//! the one it was reached from does.
//!
//! How much a splat's color is like either side's strokes isn't a cue: light
//! and shadow vary it as much within the floor as between it and the object.
//!
//! A least cut between the strokes, with the same costs, parts a strap from
//! the floor it lies flat on about as well, for many times the work. Neither
//! finds a part that joins the object only where no camera saw it: the links
//! to it lead over the floor, so it takes a stroke of its own.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::sync::Arc;

use glam::{DMat3, DVec3, Mat3, Vec3, Vec4};
use gw_core::Snapshot;
use gw_core::attributes::oklab;
use gw_core::bits::words_where;
use gw_core::encoding::sh_dc_to_rgb;
use gw_core::maths::{median, symmetric_eigenvalues};
use gw_core::progress::{Cancelled, Span};
use gw_plugin_api::serde::{Deserialize, Serialize};
use gw_plugin_api::{glam, gw_core};
use rayon::prelude::*;

use crate::graph::Graph;

/// How much each difference between touching splats counts against linking
/// them (0 leaves it out).
///
/// (The serde derives come through the plugin API, so `crate` tells them
/// where serde is.)
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(crate = "gw_plugin_api::serde", default)]
pub struct Cues {
    /// Hue and colorfulness (Oklab a and b).
    pub color: f32,
    /// Lightness (Oklab L): shadows differ mostly in this.
    pub lightness: f32,
    /// The angle between flat splats' surfaces, which turns where one
    /// surface meets another.
    pub orientation: f32,
    /// How sharply the surface bends around the splats (its curvature):
    /// high along creases, such as where an object stands on a floor.
    pub crease: f32,
    /// The ratio of the splats' sizes.
    pub size: f32,
    pub opacity: f32,
}

impl Default for Cues {
    fn default() -> Self {
        Self {
            color: 1.0,
            lightness: 0.3,
            orientation: 1.0,
            crease: 1.0,
            size: 0.3,
            opacity: 0.3,
        }
    }
}

/// How much of a crease counts where the surface bends away from the side
/// it's seen from, as along an object's own edges. Not 0: rounded parts and
/// noise bend that way too, next to the edge to be found.
const CONVEX: f32 = 0.3;

/// Which side a stroke paints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Object,
    Surroundings,
}

/// What of a splat the differences compare.
#[derive(Clone, Copy, Default)]
struct Features {
    center: Vec3,
    /// Oklab, the median of its own and the touching splats': single splats'
    /// colors vary too much for their differences to show where surfaces
    /// meet, and an average smears the edge over several links, which is
    /// all there is to part a strap from the floor it lies flat on.
    lab: Vec3,
    /// The surface's normal around the splat, and how far its neighbours
    /// stray from that plane (0 flat to 1/3 scattered): fitted to the
    /// centers of the splats within two links, so it's the surface's, not
    /// the splat's own.
    normal: Vec3,
    curvature: f32,
    /// How far the splats two links away lie along the normal past those one
    /// link away: positive where the surface bends towards the normal.
    bend: f32,
    /// Log of its largest scale.
    size: f32,
    opacity: f32,
}

/// A splat's own color, size and opacity, and its center in the scene.
#[derive(Clone, Copy, Default)]
struct Own {
    center: Vec3,
    lab: Vec3,
    size: f32,
    opacity: f32,
}

impl Own {
    fn of(doc: &Snapshot, linear: &[Mat3], translation: &[Vec3], i: usize) -> Self {
        let splats = doc.splats();
        let layer = usize::from(doc.layer_of()[i]);
        let m = linear[layer];
        let drawn = splats.gaussian(i);
        // An evenly scaling layer scales every size by the cube root of its
        // determinant.
        let layer_scale = m.determinant().abs().cbrt().max(1e-12);
        Self {
            center: m * Vec3::from(splats.positions[i]) + translation[layer],
            lab: oklab(sh_dc_to_rgb(splats.sh_dc[i]).clamp(Vec3::ZERO, Vec3::ONE)),
            size: (drawn.scale.max_element() * layer_scale).max(1e-12).ln(),
            opacity: drawn.opacity,
        }
    }
}

impl Features {
    /// Its curvature, less where the surface bends away from `out`, the way
    /// it faces.
    fn crease(&self, out: Vec3) -> f32 {
        if self.bend * self.normal.dot(out) < 0.0 {
            self.curvature * CONVEX
        } else {
            self.curvature
        }
    }

    fn of(graph: &Graph, own: &[Own], i: usize) -> Self {
        let near = graph.neighbours(i);
        let mut channel = Vec::with_capacity(near.len() + 1);
        let lab = Vec3::from_array(std::array::from_fn(|k| {
            channel.clear();
            channel.push(own[i].lab[k]);
            channel.extend(near.iter().map(|&j| own[j as usize].lab[k]));
            median(&mut channel).unwrap_or_default()
        }));
        let (normal, curvature, bend) = surface(graph, own, i);
        Self {
            center: own[i].center,
            lab,
            normal,
            curvature,
            bend,
            size: own[i].size,
            opacity: own[i].opacity,
        }
    }
}

/// The plane fitted to the centers within two links of splat `i`: its
/// normal, the share of the spread across it (the surface variation of
/// point-cloud processing, a measure of curvature), and which way it bends
/// ([`Features::bend`]).
fn surface(graph: &Graph, own: &[Own], i: usize) -> (Vec3, f32, f32) {
    let origin = own[i].center.as_dvec3();
    let mut sum = DVec3::ZERO;
    let mut outer = DMat3::ZERO;
    let mut count = 0.0;
    let mut add = |j: usize| {
        let d = own[j].center.as_dvec3() - origin;
        sum += d;
        outer += DMat3::from_cols(d * d.x, d * d.y, d * d.z);
        count += 1.0;
    };
    add(i);
    let mut close = DVec3::ZERO;
    for &j in graph.neighbours(i) {
        add(j as usize);
        close += own[j as usize].center.as_dvec3() - origin;
        for &k in graph.neighbours(j as usize) {
            add(k as usize);
        }
    }
    if count < 4.0 {
        return (Vec3::ZERO, 0.0, 0.0);
    }
    let mean = sum / count;
    let cov = outer / count - DMat3::from_cols(mean * mean.x, mean * mean.y, mean * mean.z);
    let (x, y, z) = (cov.x_axis, cov.y_axis, cov.z_axis);
    let [l1, l2, l3] = symmetric_eigenvalues([x.x, x.y, x.z, y.y, y.z, z.z]);
    let total = l1 + l2 + l3;
    if total <= 0.0 {
        return (Vec3::ZERO, 0.0, 0.0);
    }
    // (C - l1)(C - l2) = (l3 - l1)(l3 - l2) v vᵀ for the smallest one's
    // eigenvector v: its longest column points along v.
    let p = (cov - DMat3::from_diagonal(DVec3::splat(l1)))
        * (cov - DMat3::from_diagonal(DVec3::splat(l2)));
    let normal = [p.x_axis, p.y_axis, p.z_axis]
        .into_iter()
        .max_by(|a, b| a.length_squared().total_cmp(&b.length_squared()))
        .unwrap_or(DVec3::ZERO)
        .normalize_or_zero();
    let close = close / (graph.neighbours(i).len() + 1) as f64;
    let bend = (mean - close).dot(normal);
    (normal.as_vec3(), (l3 / total) as f32, bend as f32)
}

/// The creases' place among the [`differences`].
const CREASE: usize = 3;

/// The differences between two touching splats, in the order of
/// [`Cues::weights`], and the distance between them.
fn differences(a: &Features, b: &Features) -> ([f32; 6], f32) {
    let length = a.center.distance(b.center);
    let lab = b.lab - a.lab;
    let facing = a.normal.dot(b.normal).abs().min(1.0);
    (
        [
            lab.y.hypot(lab.z),
            lab.x.abs(),
            1.0 - facing,
            a.curvature.max(b.curvature),
            (a.size - b.size).abs(),
            (a.opacity - b.opacity).abs(),
        ],
        length,
    )
}

impl Cues {
    fn weights(&self) -> [f32; 6] {
        [
            self.color,
            self.lightness,
            self.orientation,
            self.crease,
            self.size,
            self.opacity,
        ]
    }
}

/// What the link between two touching splats costs, facing along `out_a` and
/// `out_b` (their normals, turned out of the surface).
fn link_cost(
    (a, out_a): (&Features, Vec3),
    (b, out_b): (&Features, Vec3),
    weights: &[f32; 6],
    units: &[f32; 6],
) -> f32 {
    let (mut diffs, length) = differences(a, b);
    diffs[CREASE] = a.crease(out_a).max(b.crease(out_b));
    let penalty: f32 = (0..6)
        .map(|k| {
            let d = diffs[k] / units[k];
            weights[k] * d * d
        })
        .sum();
    let squared = (1.0 + penalty) * (1.0 + penalty);
    length * squared * squared
}

/// A stroke: the splats it painted, for one side.
#[derive(Clone)]
pub struct Stroke {
    pub side: Side,
    /// Where it was painted from: the eye's position and 1, or, where the
    /// view has no perspective, the direction to the eye and 0.
    pub eye: Vec4,
    pub splats: Arc<[u32]>,
}

/// The split between the strokes taken in so far, kept to take more in.
///
/// Each splat goes to the side whose strokes reach it most cheaply. A new
/// stroke only adds places to start from, so it can only lower what
/// reaching a splat costs: the pass goes on from the new stroke alone, over
/// the splats it now reaches first, rather than over the whole scene again.
/// (The way a splat faces comes from the path to it, so a stroke added can
/// leave a few splats otherwise than all the strokes at once would.)
/// The splats' features are kept too, as they change only with the scene.
pub struct Split {
    /// The graph the features were measured on.
    graph: Arc<Graph>,
    features: Vec<Features>,
    units: [f32; 6],
    /// The cues and strokes the sides were found with.
    cues: Cues,
    strokes: Vec<Stroke>,
    /// Each splat's cheapest cost from a stroke, and the side that stroke
    /// paints (0 for none, else `Side as u8 + 1`).
    best: Vec<f32>,
    side: Vec<u8>,
    /// Whether each splat's normal points into the surface rather than out
    /// of it, as far as the strokes reached.
    flipped: Vec<bool>,
}

impl Split {
    /// Measures the features of `doc`'s splats, with no stroke taken in.
    pub fn new(doc: &Snapshot, graph: Arc<Graph>, progress: Span) -> Result<Self, Cancelled> {
        let n = doc.len().min(graph.len());
        let layers = doc.layers().len();
        let matrices: Vec<_> = (0..layers).map(|l| doc.layer_matrix(l)).collect();
        let linear: Vec<Mat3> = matrices.iter().copied().map(Mat3::from_mat4).collect();
        let translation: Vec<Vec3> = matrices.iter().map(|m| m.w_axis.truncate()).collect();
        let own: Vec<Own> = (0..n)
            .into_par_iter()
            .map(|i| {
                if graph.neighbours(i).is_empty() {
                    Own::default()
                } else {
                    Own::of(doc, &linear, &translation, i)
                }
            })
            .collect();
        progress.set(0.3)?;
        let features: Vec<Features> = (0..n)
            .into_par_iter()
            .map(|i| Features::of(&graph, &own, i))
            .collect();
        drop(own);
        progress.set(0.9)?;
        let units = units(&graph, &features);
        Ok(Self {
            graph,
            features,
            units,
            cues: Cues::default(),
            strokes: Vec::new(),
            best: vec![f32::INFINITY; n],
            side: vec![0; n],
            flipped: vec![false; n],
        })
    }

    /// Whether the features are `graph`'s, that is the scene's as it is
    /// (a graph is made for the splats as they were).
    pub fn is_on(&self, graph: &Arc<Graph>) -> bool {
        Arc::ptr_eq(&self.graph, graph)
    }

    /// Splits by `strokes` (where they overlap, the later one's side
    /// counts) and `cues`. Strokes that follow those taken in last time,
    /// with the same cues, are added to that split; anything else starts
    /// over.
    pub fn take_in(
        &mut self,
        strokes: &[Stroke],
        cues: &Cues,
        progress: Span,
    ) -> Result<(), Cancelled> {
        let kept = self.strokes.len();
        let follows = self.cues == *cues
            && strokes.len() >= kept
            && self
                .strokes
                .iter()
                .zip(strokes)
                .all(|(a, b)| a.side == b.side && Arc::ptr_eq(&a.splats, &b.splats));
        let new = strokes.get(kept..).unwrap_or(&[]);
        // A new stroke on a splat an earlier one painted for the other side
        // hands it over, with every splat that reached first through it:
        // costs don't drop there, so going on from the new stroke alone
        // wouldn't find them.
        let hands_over = || {
            new.iter().any(|s| {
                s.splats.iter().any(|&i| {
                    let i = i as usize;
                    i < self.best.len() && self.best[i] == 0.0 && self.side[i] != s.side as u8 + 1
                })
            })
        };
        let from = if follows && !hands_over() {
            new
        } else {
            self.best.fill(f32::INFINITY);
            self.side.fill(0);
            strokes
        };
        self.cues = *cues;
        self.strokes = strokes.to_vec();
        let n = self.best.len();
        let mut heap = BinaryHeap::new();
        for stroke in from {
            for i in stroke.splats.iter().map(|&i| i as usize).filter(|&i| i < n) {
                let f = &self.features[i];
                let to_eye = stroke.eye.truncate() - f.center * stroke.eye.w;
                self.best[i] = 0.0;
                self.side[i] = stroke.side as u8 + 1;
                self.flipped[i] = f.normal.dot(to_eye) < 0.0;
                heap.push(Reverse((0u32, i as u32)));
            }
        }
        self.spread(heap, progress)
    }

    /// Goes on from the splats in `heap` (each with its cost's bits): one
    /// pass from them all at once, each splat it reaches more cheaply than
    /// before taking the side that got there. Costs are non-negative, so
    /// their bits sort as they do.
    ///
    /// Stopping once the object has nowhere left to go saves nothing: some
    /// splat in a nook always costs it more to reach than most of the scene
    /// costs its surroundings.
    fn spread(
        &mut self,
        mut heap: BinaryHeap<Reverse<(u32, u32)>>,
        progress: Span,
    ) -> Result<(), Cancelled> {
        let n = self.best.len();
        let weights = self.cues.weights();
        let mut settled = 0usize;
        while let Some(Reverse((bits, i))) = heap.pop() {
            let (cost, i) = (f32::from_bits(bits), i as usize);
            // A splat reached more cheaply since this entry was pushed.
            if cost > self.best[i] {
                continue;
            }
            settled += 1;
            if settled.is_multiple_of(65_536) {
                progress.set(settled as f32 / n as f32)?;
            }
            let a = &self.features[i];
            let out_a = if self.flipped[i] { -a.normal } else { a.normal };
            for &j in self.graph.neighbours(i) {
                let j = j as usize;
                // Most links lead back to splats reached for less, whose
                // costs needn't be worked out.
                if self.best[j] <= cost {
                    continue;
                }
                let b = &self.features[j];
                let flip = out_a.dot(b.normal) < 0.0;
                let out_b = if flip { -b.normal } else { b.normal };
                let reach = cost + link_cost((a, out_a), (b, out_b), &weights, &self.units);
                if reach < self.best[j] {
                    self.best[j] = reach;
                    self.side[j] = self.side[i];
                    self.flipped[j] = flip;
                    heap.push(Reverse((reach.to_bits(), j as u32)));
                }
            }
        }
        Ok(())
    }

    /// The splats on the object's side: a bitset over all splats (bit
    /// `i % 32` of word `i / 32`). Splats no stroke reaches are left out.
    pub fn object(&self) -> Vec<u32> {
        let object = Side::Object as u8 + 1;
        words_where(self.side.len(), |i| self.side[i] == object)
    }
}

/// The least [`units`]: about what can't be seen. Where most of a scene has
/// no noise (a plain wall, a made-up scene) the medians are next to nothing,
/// and links' costs would overflow.
const LEAST_UNITS: [f32; 6] = [0.002, 0.005, 0.001, 0.001, 0.05, 0.02];

/// What each difference is measured in: its median over a sample of the
/// links, or its least unit.
fn units(graph: &Graph, features: &[Features]) -> [f32; 6] {
    const SAMPLE: usize = 20_000;
    let n = graph.len().min(features.len());
    let step = (n / SAMPLE).max(1);
    let mut columns: [Vec<f32>; 6] = Default::default();
    for i in (0..n).step_by(step) {
        if let Some(&j) = graph.neighbours(i).first() {
            let (diffs, _) = differences(&features[i], &features[j as usize]);
            for (column, d) in columns.iter_mut().zip(diffs) {
                column.push(d);
            }
        }
    }
    let mut units = LEAST_UNITS;
    for (unit, mut column) in units.iter_mut().zip(columns) {
        *unit = median(&mut column).map_or(*unit, |m| m.max(*unit));
    }
    units
}

#[cfg(test)]
pub(crate) mod tests {
    use glam::Quat;
    use gw_core::bits::bit;
    use gw_core::progress::Progress;
    use gw_core::{Document, SplatCloud};

    use super::*;
    use crate::graph::Touching;

    /// A floor of flat splats a twentieth apart in z = 0, from -1 to 1, and a
    /// box of side 0.6 standing on its middle, made of flat splats on its
    /// top and sides, colored `floor` and `object` (sRGB). The box's
    /// splats come after the floor's; returns how many the floor has.
    pub(crate) fn box_on_floor(floor: Vec3, object: Vec3) -> (SplatCloud, usize) {
        let mut cloud = SplatCloud::with_capacity(0, 0);
        let add = |cloud: &mut SplatCloud, at: Vec3, normal: Vec3, color: Vec3| {
            let q = Quat::from_rotation_arc(Vec3::Z, normal);
            cloud.positions.push(at.into());
            cloud
                .scales
                .push([0.04f32.ln(), 0.04f32.ln(), 0.002f32.ln()]);
            cloud.rotations.push([q.w, q.x, q.y, q.z]);
            cloud.opacities.push(4.0);
            cloud.sh_dc.push(gw_core::encoding::rgb_to_sh_dc(color));
        };
        let steps = |from: f32, to: f32| {
            let n = ((to - from) / 0.05).round() as i32;
            (0..=n).map(move |k| from + k as f32 * 0.05)
        };
        for x in steps(-1.0, 1.0) {
            for y in steps(-1.0, 1.0) {
                add(&mut cloud, Vec3::new(x, y, 0.0), Vec3::Z, floor);
            }
        }
        let floor_count = cloud.len();
        for a in steps(-0.3, 0.3) {
            for b in steps(-0.3, 0.3) {
                add(&mut cloud, Vec3::new(a, b, 0.6), Vec3::Z, object);
            }
            for h in steps(0.05, 0.55) {
                add(&mut cloud, Vec3::new(a, -0.3, h), Vec3::NEG_Y, object);
                add(&mut cloud, Vec3::new(a, 0.3, h), Vec3::Y, object);
                add(&mut cloud, Vec3::new(-0.3, a, h), Vec3::NEG_X, object);
                add(&mut cloud, Vec3::new(0.3, a, h), Vec3::X, object);
            }
        }
        (cloud, floor_count)
    }

    /// The share of the box's splats and of the floor's on the object's
    /// side, split from strokes on the faces of the box `on_object` keeps
    /// (by center) and on the floor around it.
    fn shares(
        cloud: SplatCloud,
        floor: usize,
        on_object: impl Fn(Vec3) -> bool,
        cues: &Cues,
    ) -> (f32, f32) {
        let doc = Document::new(cloud, "t");
        let progress = Progress::default();
        let graph = Graph::for_doc(&doc, Touching::default(), None, progress.span(0.0, 1.0))
            .expect("not cancelled");
        let strokes = [
            stroke(&doc, Side::Object, |i, p| i >= floor && on_object(p)),
            stroke(&doc, Side::Surroundings, |i, p| {
                i < floor && (0.6..0.9).contains(&p.x.abs().max(p.y.abs()))
            }),
        ];
        let mut split = Split::new(&doc, graph, progress.span(0.0, 1.0)).expect("not cancelled");
        split
            .take_in(&strokes, cues, progress.span(0.0, 1.0))
            .expect("not cancelled");
        let object = split.object();
        let on = |range: std::ops::Range<usize>| {
            let len = range.len() as f32;
            range.filter(|&i| bit(&object, i)).count() as f32 / len
        };
        (on(floor..doc.len()), on(0..floor))
    }

    /// A stroke across the box as seen from above one corner: over its top
    /// and the two sides facing that way.
    fn seen_from_a_corner(p: Vec3) -> bool {
        let line = (p.x - p.y).abs() < 0.1;
        line && (p.z > 0.55 || p.x < -0.25 || p.y < -0.25)
    }

    #[test]
    fn a_box_splits_from_the_floor_it_stands_on() {
        let (cloud, floor) = box_on_floor(Vec3::new(0.7, 0.6, 0.45), Vec3::splat(0.2));
        let (object, ground) = shares(cloud, floor, seen_from_a_corner, &Cues::default());
        assert!(object > 0.95, "{object} of the box");
        assert!(ground < 0.05, "{ground} of the floor");
    }

    /// Where the box is the floor's color, its shape still parts them.
    #[test]
    fn the_shape_parts_what_the_color_doesnt() {
        let color = Vec3::new(0.5, 0.45, 0.4);
        let (cloud, floor) = box_on_floor(color, color);
        let every_face = |p: Vec3| p.x.abs() < 0.1 || p.y.abs() < 0.1;
        let (object, ground) = shares(cloud, floor, every_face, &Cues::default());
        assert!(object > 0.95, "{object} of the box");
        assert!(ground < 0.05, "{ground} of the floor");
    }

    /// The box's own edges don't stop its stroke, even where the floor's
    /// is nearer the sides.
    #[test]
    fn a_stroke_on_top_takes_the_sides_too() {
        let color = Vec3::new(0.5, 0.45, 0.4);
        let (cloud, floor) = box_on_floor(color, color);
        let doc = Document::new(cloud, "t");
        let strokes = [
            stroke(&doc, Side::Object, |i, p| {
                i >= floor && p.z > 0.55 && p.x.abs().max(p.y.abs()) < 0.08
            }),
            stroke(&doc, Side::Surroundings, |i, p| {
                i < floor && (0.33..0.42).contains(&p.x) && p.y.abs() < 0.3
            }),
        ];
        let (object, _) = at_once_and_added(&doc, &strokes, 1);
        let on = |range: std::ops::Range<usize>| {
            let len = range.len() as f32;
            range.filter(|&i| bit(&object, i)).count() as f32 / len
        };
        let (on_box, on_floor) = (on(floor..doc.len()), on(0..floor));
        assert!(on_box > 0.95, "{on_box} of the box");
        assert!(on_floor < 0.01, "{on_floor} of the floor");
    }

    /// Something flat on the floor has only its color to part it: a stroke on
    /// it takes it without the floor beside it, though the floor's stroke is
    /// farther off.
    #[test]
    fn a_strap_flat_on_the_floor_splits_by_its_color() {
        let floor = Vec3::new(0.5, 0.45, 0.4);
        let (mut cloud, floor_count) = box_on_floor(floor, floor);
        cloud.truncate(floor_count);
        let on_strap = |p: Vec3| p.x.abs() < 0.13 && p.y.abs() < 0.52;
        let (contrast, noise) = (0.1, 0.1);
        let mut state = 1u32;
        for i in 0..cloud.len() {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let vary = ((state >> 16) as f32 / 65_536.0 - 0.5) * 2.0 * noise;
            let darker = if on_strap(cloud.positions[i].into()) {
                contrast
            } else {
                0.0
            };
            let color = floor * (1.0 + vary) - Vec3::new(1.0, 0.8, 0.5) * darker;
            cloud.sh_dc[i] = gw_core::encoding::rgb_to_sh_dc(color);
        }
        let doc = Document::new(cloud, "t");
        let strokes = [
            stroke(&doc, Side::Object, |_, p| on_strap(p) && p.y.abs() < 0.13),
            stroke(&doc, Side::Surroundings, |_, p| {
                p.x.abs().max(p.y.abs()) > 0.88
            }),
        ];
        let (object, _) = at_once_and_added(&doc, &strokes, 1);
        let (mut got, mut strap, mut wrong) = (0, 0, 0);
        for (i, &p) in doc.splats().positions.iter().enumerate() {
            let on = usize::from(bit(&object, i));
            if on_strap(p.into()) {
                strap += 1;
                got += on;
            } else {
                wrong += on;
            }
        }
        assert!(got * 100 > strap * 90, "{got} of the strap's {strap}");
        assert!(wrong * 100 < strap * 5, "{wrong} of the floor's");
    }

    /// The object's side split from `strokes` all at once, and taking in
    /// all but the first `first` after those.
    fn at_once_and_added(doc: &Document, strokes: &[Stroke], first: usize) -> (Vec<u32>, Vec<u32>) {
        let progress = Progress::default();
        let graph = Graph::for_doc(doc, Touching::default(), None, progress.span(0.0, 1.0))
            .expect("not cancelled");
        let cues = Cues::default();
        let span = || progress.span(0.0, 1.0);
        let mut once = Split::new(doc, Arc::clone(&graph), span()).expect("not cancelled");
        once.take_in(strokes, &cues, span()).expect("not cancelled");
        let mut added = Split::new(doc, graph, span()).expect("not cancelled");
        added
            .take_in(&strokes[..first], &cues, span())
            .expect("not cancelled");
        added
            .take_in(strokes, &cues, span())
            .expect("not cancelled");
        (once.object(), added.object())
    }

    /// A stroke for `side` on the splats `on` keeps (by index and center).
    fn stroke(doc: &Document, side: Side, on: impl Fn(usize, Vec3) -> bool) -> Stroke {
        let positions = &doc.splats().positions;
        Stroke {
            side,
            // From above.
            eye: Vec4::Z,
            splats: (0..doc.len())
                .filter(|&i| on(i, Vec3::from(positions[i])))
                .map(|i| i as u32)
                .collect(),
        }
    }

    /// A stroke added to a split, even one on a splat an earlier stroke
    /// painted for the other side, splits as all the strokes at once do.
    #[test]
    fn a_stroke_added_splits_as_all_at_once() {
        let (cloud, floor) = box_on_floor(Vec3::new(0.7, 0.6, 0.45), Vec3::splat(0.2));
        let doc = Document::new(cloud, "t");
        let ring = |i: usize, p: Vec3| i < floor && (0.6..0.9).contains(&p.x.abs().max(p.y.abs()));
        let base = [
            stroke(&doc, Side::Object, |i, p| i >= floor && p.z > 0.55),
            stroke(&doc, Side::Surroundings, ring),
        ];
        // On a corner of the floor, past the ring: it takes the corner.
        let corner = stroke(&doc, Side::Object, |i, p| {
            i < floor && p.x > 0.8 && p.y > 0.8
        });
        // Over part of the floor's ring: it hands those over.
        let over = stroke(&doc, Side::Object, |i, p| ring(i, p) && p.x > 0.6);
        let before = at_once_and_added(&doc, &base, base.len()).0;
        for added in [corner, over] {
            let strokes = [base[0].clone(), base[1].clone(), added];
            let (once, added) = at_once_and_added(&doc, &strokes, 2);
            let differ = (0..doc.len())
                .filter(|&i| bit(&once, i) != bit(&added, i))
                .count();
            assert_eq!(differ, 0, "{differ} splats on another side");
            assert!(once != before, "the stroke changes the split");
        }
    }
}
