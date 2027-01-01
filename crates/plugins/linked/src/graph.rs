//! The neighbour graph: which splats touch which, for selections that
//! follow the surfaces splats make up rather than their colors.
//!
//! Two splats touch when their shadows on the line through their centers
//! overlap. Each splat's shadow there is as wide as the part of it at
//! least [`Touching::opacity`] opaque: a Gaussian of opacity `a` is
//! `a·exp(-x²/2)` at `x` standard deviations from its center, so that part
//! reaches `sqrt(2·ln(a / opacity))` of them, in every direction. So a faint
//! splat reaches less far than a solid one of its size, and one fainter than
//! the threshold not at all (it still touches a splat whose shadow covers
//! its center).
//!
//! Stricter tests, such as the visible parts meeting on that line or the
//! Gaussians overlapping by much, leave much of a trained surface's splats
//! touching none: thin splats lie stacked and staggered there, so they
//! cover each other seen from the cameras without meeting on the lines
//! between their centers. Selecting a scene's surface and inverting would
//! then take holes out of it too.
//!
//! Only drawn splats take part (deleted, hidden and cropped ones touch
//! nothing), and only splats in the same layer touch. The splats tested
//! against each one are its [`CANDIDATES`] nearest centers: a large splat
//! overlapping many small ones links to some of them, which is enough to
//! join them up.

use std::sync::Arc;

use glam::{Mat3, Mat4, Vec3};
use gw_core::Snapshot;
use gw_core::bits::bit;
use gw_core::kdtree::{KdTree, Nearest};
use gw_core::mesh::Id;
use gw_core::progress::{Cancelled, Span};
use gw_plugin_api::{glam, gw_core};
use rayon::prelude::*;

/// How many of a splat's nearest centers are tested for touching it.
pub const CANDIDATES: usize = 16;

/// When two splats count as touching.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Touching {
    /// A splat reaches as far as it is at least this opaque (0 to 1).
    /// Lower joins more: faint fringes then bridge small gaps.
    pub opacity: f32,
}

impl Default for Touching {
    fn default() -> Self {
        Self { opacity: 0.1 }
    }
}

/// Which splats touch which, as lists of neighbours per splat.
pub struct Graph {
    key: Key,
    /// Splat `i`'s neighbours are `targets[offsets[i]..offsets[i + 1]]`.
    offsets: Vec<u32>,
    targets: Vec<u32>,
}

/// What a graph was made from: the same key makes the same graph.
#[derive(Clone, PartialEq)]
pub struct Key {
    doc: Id,
    splats_revision: u64,
    /// Each layer's transform.
    matrices: Vec<Mat4>,
    /// Which splats are drawn, a bit each (bit `i % 32` of word `i / 32`).
    drawn: Vec<u32>,
    touching: Touching,
}

impl Key {
    /// The key of `doc` as it is, with `touching`.
    pub fn of(doc: &Snapshot, touching: Touching) -> Self {
        let n = doc.len();
        let drawn = (0..n.div_ceil(32))
            .into_par_iter()
            .map(|w| {
                (w * 32..(w * 32 + 32).min(n))
                    .filter(|&i| doc.is_drawn(i))
                    .fold(0u32, |word, i| word | 1 << (i % 32))
            })
            .collect();
        Self {
            doc: doc.id(),
            splats_revision: doc.splats_revision(),
            matrices: (0..doc.layers().len())
                .map(|l| doc.layer_matrix(l))
                .collect(),
            drawn,
            touching,
        }
    }

    fn is_drawn(&self, i: usize) -> bool {
        bit(&self.drawn, i)
    }
}

impl Graph {
    /// `cached` if it was made from `doc` as it is, otherwise a new graph.
    pub fn for_doc(
        doc: &Snapshot,
        touching: Touching,
        cached: Option<Arc<Graph>>,
        progress: Span,
    ) -> Result<Arc<Graph>, Cancelled> {
        let key = Key::of(doc, touching);
        match cached.filter(|g| g.key == key) {
            Some(graph) => Ok(graph),
            None => Ok(Arc::new(Self::build(doc, key, progress)?)),
        }
    }

    /// Finds which of `doc`'s splats touch, as `key` (made from `doc`) says.
    pub fn build(doc: &Snapshot, key: Key, progress: Span) -> Result<Self, Cancelled> {
        let n = doc.len();
        let footprints: Vec<Footprint> = (0..n)
            .into_par_iter()
            .map(|i| {
                if key.is_drawn(i) {
                    Footprint::of(doc, &key, i)
                } else {
                    Footprint::default()
                }
            })
            .collect();
        progress.set(0.1)?;

        let layer_of = doc.layer_of();
        let mut by_layer = vec![Vec::new(); key.matrices.len()];
        for i in (0..n).filter(|&i| key.is_drawn(i)) {
            by_layer[usize::from(layer_of[i])].push((footprints[i].center, i as u32));
        }
        let trees: Vec<KdTree> = by_layer.into_iter().map(KdTree::new).collect();
        progress.set(0.2)?;

        // Each splat's touching candidates, found from its side only.
        let mut found = vec![Found::default(); n];
        gw_core::parallel::for_each_chunk(&mut found, progress.span(0.2, 0.9), |first, items| {
            for (k, found) in items.iter_mut().enumerate() {
                let i = first + k;
                if !key.is_drawn(i) {
                    continue;
                }
                let own = &footprints[i];
                let mut nearest = Nearest::<CANDIDATES>::default();
                trees[usize::from(layer_of[i])].nearest(own.center, i as u32, &mut nearest);
                for j in nearest.ids() {
                    if own.touches(&footprints[j as usize]) {
                        found.push(j);
                    }
                }
            }
        })?;
        drop(footprints);
        drop(trees);

        // Both directions of each pair, once: a pair found from both sides
        // is added from the lower index's.
        let adds =
            |i: usize, j: u32| -> bool { !found[j as usize].has(i as u32) || (i as u32) < j };
        let mut degree = vec![0u32; n];
        for (i, f) in found.iter().enumerate() {
            for &j in f.ids() {
                if adds(i, j) {
                    degree[i] += 1;
                    degree[j as usize] += 1;
                }
            }
        }
        let mut offsets = Vec::with_capacity(n + 1);
        let mut total = 0u32;
        offsets.push(0);
        for d in &degree {
            total = total
                .checked_add(*d)
                .expect("more than 4 billion links between splats");
            offsets.push(total);
        }
        drop(degree);
        let mut cursor = offsets[..n].to_vec();
        let mut targets = vec![0u32; total as usize];
        for (i, f) in found.iter().enumerate() {
            for &j in f.ids() {
                if adds(i, j) {
                    targets[cursor[i] as usize] = j;
                    cursor[i] += 1;
                    targets[cursor[j as usize] as usize] = i as u32;
                    cursor[j as usize] += 1;
                }
            }
        }
        progress.set(1.0)?;
        Ok(Self {
            key,
            offsets,
            targets,
        })
    }

    /// The splats touching splat `i`.
    pub fn neighbours(&self, i: usize) -> &[u32] {
        match self.offsets.get(i..=i + 1) {
            Some(&[start, end]) => &self.targets[start as usize..end as usize],
            _ => &[],
        }
    }

    /// Number of splats the graph covers (drawn or not).
    pub fn len(&self) -> usize {
        self.offsets.len() - 1
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Number of touching pairs.
    pub fn links(&self) -> usize {
        self.targets.len() / 2
    }

    /// The splats linked to `seeds` through touching ones, `seeds`
    /// included, as a bitset over all splats (bit `i % 32` of word `i / 32`).
    pub fn linked(&self, seeds: impl IntoIterator<Item = u32>) -> Vec<u32> {
        let mut reached = vec![0u32; self.len().div_ceil(32)];
        let mut stack = Vec::new();
        for s in seeds {
            if (s as usize) < self.len() && !set_bit(&mut reached, s as usize) {
                stack.push(s);
            }
        }
        while let Some(i) = stack.pop() {
            for &j in self.neighbours(i as usize) {
                if !set_bit(&mut reached, j as usize) {
                    stack.push(j);
                }
            }
        }
        reached
    }

    /// Each splat's island (group of linked splats), numbered from 0 by
    /// their first splat, with each island's size; `u32::MAX` for splats
    /// that aren't drawn.
    pub fn islands(&self) -> (Vec<u32>, Vec<usize>) {
        let mut island = vec![u32::MAX; self.len()];
        let mut sizes = Vec::new();
        let mut stack = Vec::new();
        for i in (0..self.len()).filter(|&i| self.key.is_drawn(i)) {
            if island[i] != u32::MAX {
                continue;
            }
            let id = sizes.len() as u32;
            let mut size = 0;
            island[i] = id;
            stack.push(i as u32);
            while let Some(i) = stack.pop() {
                size += 1;
                for &j in self.neighbours(i as usize) {
                    if island[j as usize] == u32::MAX {
                        island[j as usize] = id;
                        stack.push(j);
                    }
                }
            }
            sizes.push(size);
        }
        (island, sizes)
    }

    /// Sizes of the groups of linked splats (drawn ones only), largest
    /// first.
    pub fn island_sizes(&self) -> Vec<usize> {
        let mut seen = vec![0u32; self.len().div_ceil(32)];
        let mut sizes = Vec::new();
        let mut stack = Vec::new();
        for i in (0..self.len()).filter(|&i| self.key.is_drawn(i)) {
            if set_bit(&mut seen, i) {
                continue;
            }
            let mut size = 0;
            stack.push(i as u32);
            while let Some(i) = stack.pop() {
                size += 1;
                for &j in self.neighbours(i as usize) {
                    if !set_bit(&mut seen, j as usize) {
                        stack.push(j);
                    }
                }
            }
            sizes.push(size);
        }
        sizes.sort_unstable_by(|a, b| b.cmp(a));
        sizes
    }
}

/// Sets bit `i`, returning whether it was set already.
fn set_bit(words: &mut [u32], i: usize) -> bool {
    let (word, mask) = (&mut words[i / 32], 1 << (i % 32));
    let was = *word & mask != 0;
    *word |= mask;
    was
}

/// A splat's center in the scene, and its extent: how far its shadow on a
/// line through its center reaches along unit direction `u`,
/// `(extent * u).length()`.
#[derive(Clone, Copy, Default)]
struct Footprint {
    center: Vec3,
    extent: Mat3,
}

impl Footprint {
    fn of(doc: &Snapshot, key: &Key, i: usize) -> Self {
        let splats = doc.splats();
        let m = key.matrices[usize::from(doc.layer_of()[i])];
        let center = m.transform_point3(Vec3::from(splats.positions[i]));
        let drawn = splats.gaussian(i);
        let alpha = drawn.opacity;
        let cutoff = key.touching.opacity.max(1e-4);
        if alpha <= cutoff {
            return Self {
                center,
                extent: Mat3::ZERO,
            };
        }
        // How many standard deviations it reaches.
        let sigmas = (2.0 * (alpha / cutoff).ln()).sqrt();
        // The splat's covariance in the scene is Σ = M R S² Rᵀ Mᵀ (M the
        // layer's linear part); its standard deviation along u is
        // sqrt(uᵀ Σ u) = |S Rᵀ Mᵀ u|.
        let extent = (Mat3::from_mat4(m) * drawn.axes() * sigmas).transpose();
        Self { center, extent }
    }

    fn touches(&self, other: &Footprint) -> bool {
        let d = other.center - self.center;
        let length = d.length();
        if length == 0.0 {
            return true;
        }
        let u = d / length;
        length <= (self.extent * u).length() + (other.extent * u).length()
    }
}

/// The candidates found touching one splat.
#[derive(Clone, Copy)]
struct Found {
    ids: [u32; CANDIDATES],
    len: u8,
}

impl Default for Found {
    fn default() -> Self {
        Self {
            ids: [0; CANDIDATES],
            len: 0,
        }
    }
}

impl Found {
    fn push(&mut self, id: u32) {
        self.ids[usize::from(self.len)] = id;
        self.len += 1;
    }

    fn ids(&self) -> &[u32] {
        &self.ids[..usize::from(self.len)]
    }

    fn has(&self, id: u32) -> bool {
        self.ids().contains(&id)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use gw_core::progress::Progress;
    use gw_core::{Document, Layer, SplatCloud, SplatState};

    use super::*;

    /// Splats at the given centers, each with the given linear scales and
    /// opacity, unrotated.
    pub(crate) fn cloud(splats: &[(Vec3, Vec3, f32)]) -> SplatCloud {
        let mut cloud = SplatCloud::with_capacity(splats.len(), 0);
        for &(center, scale, alpha) in splats {
            cloud.positions.push(center.into());
            cloud
                .scales
                .push([scale.x.ln(), scale.y.ln(), scale.z.ln()]);
            cloud.rotations.push([1.0, 0.0, 0.0, 0.0]);
            cloud.opacities.push((alpha / (1.0 - alpha)).ln());
            cloud.sh_dc.push([0.0; 3]);
        }
        cloud
    }

    /// `n` solid round splats a unit apart along x from `start`: each
    /// touches the next.
    pub(crate) fn row(start: Vec3, n: usize) -> Vec<(Vec3, Vec3, f32)> {
        (0..n)
            .map(|i| (start + Vec3::X * i as f32, Vec3::splat(0.3), 0.99))
            .collect()
    }

    fn graph(doc: &Snapshot) -> Graph {
        let progress = Progress::default();
        let key = Key::of(doc, Touching::default());
        Graph::build(doc, key, progress.span(0.0, 1.0)).unwrap()
    }

    #[test]
    fn a_floor_links_and_a_floater_well_above_it_does_not() {
        let mut splats: Vec<_> = (0..25)
            .map(|i| {
                let at = Vec3::new((i % 5) as f32, (i / 5) as f32, 0.0);
                (at, Vec3::new(0.6, 0.6, 0.01), 0.99)
            })
            .collect();
        splats.push((Vec3::new(2.0, 2.0, 2.0), Vec3::splat(0.05), 0.99));
        let doc = Document::new(cloud(&splats), "t");
        assert_eq!(graph(&doc).island_sizes(), [25, 1]);
    }

    #[test]
    fn faint_splats_reach_less() {
        // Two solid splats, then two as large but faint, as far apart.
        let mut splats = row(Vec3::ZERO, 2);
        splats.extend(
            row(Vec3::X * 10.0, 2)
                .into_iter()
                .map(|(p, s, _)| (p, s, 0.15)),
        );
        let doc = Document::new(cloud(&splats), "t");
        let graph = graph(&doc);
        assert_eq!(graph.neighbours(0), [1]);
        assert!(graph.neighbours(2).is_empty());
        assert_eq!(graph.island_sizes(), [2, 1, 1]);
    }

    #[test]
    fn hidden_splats_and_other_layers_link_nothing() {
        let mut doc = Document::new(cloud(&row(Vec3::ZERO, 3)), "t");
        assert_eq!(graph(&doc).island_sizes(), [3]);
        doc.set_flags(&[1], SplatState::HIDDEN, true);
        assert_eq!(graph(&doc).island_sizes(), [1, 1]);

        // A splat of another layer on top of the first.
        doc.set_flags(&[1], SplatState::HIDDEN, false);
        let other = cloud(&row(Vec3::X * 0.5, 1));
        doc.add_layer(Layer::new("other"), other, SplatState::default(), 1);
        let graph = graph(&doc);
        assert!(graph.neighbours(3).is_empty());
        assert_eq!(graph.island_sizes(), [3, 1]);
    }

    #[test]
    fn linked_reaches_every_touching_splat_and_no_other() {
        let mut splats = row(Vec3::ZERO, 3);
        splats.extend(row(Vec3::X * 5.0, 2));
        let doc = Document::new(cloud(&splats), "t");
        let reached = graph(&doc).linked([0]);
        let reached: Vec<_> = (0..5).filter(|&i| bit(&reached, i)).collect();
        assert_eq!(reached, [0, 1, 2]);
    }

    #[test]
    fn a_graph_is_kept_until_the_splats_or_what_is_drawn_change() {
        let mut doc = Document::new(cloud(&row(Vec3::ZERO, 3)), "t");
        let progress = Progress::default();
        let get = |doc: &Document, cached| {
            Graph::for_doc(doc, Touching::default(), cached, progress.span(0.0, 1.0)).unwrap()
        };
        let first = get(&doc, None);
        doc.set_flags(&[0], SplatState::SELECTED, true);
        doc.layer_mut(0).name = "renamed".into();
        let kept = get(&doc, Some(first.clone()));
        assert!(Arc::ptr_eq(&first, &kept), "selecting or renaming keeps it");

        doc.set_flags(&[2], SplatState::HIDDEN, true);
        let hidden = get(&doc, Some(kept.clone()));
        assert!(
            !Arc::ptr_eq(&kept, &hidden),
            "hiding a splat makes a new one"
        );

        doc.edit_splats(&[0]).splats.positions[0] = [-5.0, 0.0, 0.0];
        let moved = get(&doc, Some(hidden.clone()));
        assert!(
            !Arc::ptr_eq(&hidden, &moved),
            "moving a splat makes a new one"
        );
        assert_eq!(moved.island_sizes(), [1, 1]);

        doc.layer_mut(0).transform.translation = Vec3::Y;
        let placed = get(&doc, Some(moved.clone()));
        assert!(
            !Arc::ptr_eq(&moved, &placed),
            "moving the layer makes a new one"
        );
        assert!(!Arc::ptr_eq(&placed, &get(&doc, None)));
        assert!(Arc::ptr_eq(&placed, &get(&doc, Some(placed.clone()))));
    }
}
