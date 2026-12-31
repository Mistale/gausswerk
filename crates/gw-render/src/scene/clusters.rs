//! Groups of casters that stand apart: contact shadows give each its own maps,
//! as one set over all of them would be spread over the empty space between.

use glam::Vec3;

/// A cluster reaches this many times its size (the radius around it) past its
/// casters on every side: the ground there gets their shadow. Casters whose
/// clusters would overlap share one.
pub(super) const MARGIN: f32 = 0.5;

/// Most clusters kept while going over the casters. Merging looks at every
/// pair, which this bounds for scenes of thousands of scattered meshes.
const MOST_KEPT: usize = 32;

/// A world box around some casters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct CasterBox {
    pub lo: Vec3,
    pub hi: Vec3,
}

impl CasterBox {
    /// The radius of the sphere around it.
    pub(super) fn size(&self) -> f32 {
        ((self.hi - self.lo).length() * 0.5).max(1e-3)
    }

    pub(super) fn join(&self, other: &Self) -> Self {
        Self {
            lo: self.lo.min(other.lo),
            hi: self.hi.max(other.hi),
        }
    }

    /// It with [`MARGIN`] around it.
    pub(super) fn grown(&self) -> Self {
        let margin = Vec3::splat(self.size() * MARGIN);
        Self {
            lo: self.lo - margin,
            hi: self.hi + margin,
        }
    }

    fn is_near(&self, other: &Self) -> bool {
        let (a, b) = (self.grown(), other.grown());
        a.lo.cmple(b.hi).all() && b.lo.cmple(a.hi).all()
    }
}

/// The boxes of at most `most` clusters that `casters` form. With more groups
/// than that, those that make the smallest cluster together share one.
pub(super) fn clusters(
    casters: impl IntoIterator<Item = CasterBox>,
    most: usize,
) -> Vec<CasterBox> {
    let mut clusters = Vec::new();
    for caster in casters {
        add(&mut clusters, caster);
        limit(&mut clusters, MOST_KEPT);
    }
    limit(&mut clusters, most);
    clusters
}

/// Adds `new`, joined with the clusters near it, and those near the result.
fn add(clusters: &mut Vec<CasterBox>, mut new: CasterBox) {
    while let Some(i) = clusters.iter().position(|c| c.is_near(&new)) {
        new = new.join(&clusters.swap_remove(i));
    }
    clusters.push(new);
}

fn limit(clusters: &mut Vec<CasterBox>, most: usize) {
    while clusters.len() > most.max(1) {
        let pairs = (0..clusters.len()).flat_map(|j| (0..j).map(move |i| (i, j)));
        let size = |&(i, j): &(usize, usize)| clusters[i].join(&clusters[j]).size();
        let Some((i, j)) = pairs.min_by(|a, b| size(a).total_cmp(&size(b))) else {
            return;
        };
        // The later one first: `i` stays where it is.
        let b = clusters.swap_remove(j);
        let a = clusters.swap_remove(i);
        // Not joined with what's near it now: regions that overlap work, and
        // one that spans empty space would take in all its neighbours.
        clusters.push(a.join(&b));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube(x: f32, half: f32) -> CasterBox {
        CasterBox {
            lo: Vec3::new(x - half, -half, -half),
            hi: Vec3::new(x + half, half, half),
        }
    }

    #[test]
    fn casters_far_apart_get_clusters_of_their_own() {
        // Two parts of a house, a car across the street, a lamp by the car.
        let boxes = [
            cube(0.0, 5.0),
            cube(40.0, 1.0),
            cube(8.0, 3.0),
            cube(42.0, 0.2),
        ];
        let mut found = clusters(boxes, 4);
        found.sort_by(|a, b| a.lo.x.total_cmp(&b.lo.x));
        assert_eq!(found.len(), 2, "{found:?}");
        assert_eq!(found[0], boxes[0].join(&boxes[2]));
        assert_eq!(found[1], boxes[1].join(&boxes[3]));
    }

    #[test]
    fn a_caster_between_two_clusters_joins_them() {
        let boxes = [cube(0.0, 1.0), cube(8.0, 1.0), cube(4.0, 1.5)];
        assert_eq!(clusters(boxes[..2].to_vec(), 4).len(), 2);
        assert_eq!(clusters(boxes, 4).len(), 1);
    }

    #[test]
    fn beyond_the_limit_the_closest_share_one() {
        let at = [0.0, 100.0, 220.0, 230.0, 400.0];
        let mut found = clusters(at.map(|x| cube(x, 1.0)), 4);
        found.sort_by(|a, b| a.lo.x.total_cmp(&b.lo.x));
        assert_eq!(found.len(), 4);
        assert_eq!(found[2], cube(220.0, 1.0).join(&cube(230.0, 1.0)));
        // Evenly spaced ones pair up.
        let row = (0..8).map(|i| cube(i as f32 * 50.0, 1.0));
        assert_eq!(clusters(row, 4).len(), 4);
        // Many more than are kept while going over them: all are in one.
        let scattered = (0..200).map(|i| cube(i as f32 * 50.0, 1.0));
        let found = clusters(scattered, 4);
        assert!(found.len() <= 4, "{found:?}");
        let all = found.iter().copied().reduce(|a, b| a.join(&b)).unwrap();
        assert_eq!(all, cube(0.0, 1.0).join(&cube(199.0 * 50.0, 1.0)));
    }
}
