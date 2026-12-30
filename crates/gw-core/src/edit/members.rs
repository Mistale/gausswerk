//! Which splats and faces an edit works on: a [`Splats`] or [`Faces`]
//! checked against the document and ready to ask of each one.

use std::borrow::Cow;

use super::{EditError, Faces, Splats};
use crate::Snapshot;
use crate::faces::Placed;

/// [`Splats`] checked against a document, for asking which splats it holds.
pub(super) enum Members<'a> {
    Bits(Cow<'a, [u32]>),
    Selected,
    /// The unselected splats of this layer.
    UnselectedIn(u16),
    Layer(u16),
}

impl<'a> Members<'a> {
    pub(super) fn of(doc: &Snapshot, splats: &'a Splats) -> Result<Self, EditError> {
        let n = doc.splats().len();
        Ok(match splats {
            Splats::Indices(indices) => {
                let mut words = vec![0u32; n.div_ceil(32)];
                for &i in indices {
                    if i as usize >= n {
                        return Err(EditError::NoSplat(i));
                    }
                    words[i as usize / 32] |= 1 << (i % 32);
                }
                Self::Bits(Cow::Owned(words))
            }
            Splats::Mask(words) => {
                let past = |w: usize, word: u32| {
                    let first = w * 32;
                    (0..32)
                        .find(|b| word & (1 << b) != 0 && first + b >= n)
                        .map(|b| (first + b) as u32)
                };
                if let Some(bad) = words
                    .iter()
                    .enumerate()
                    .find_map(|(w, &word)| past(w, word))
                {
                    return Err(EditError::NoSplat(bad));
                }
                Self::Bits(Cow::Borrowed(words))
            }
            Splats::All => Self::Layer(active_index(doc)?),
            Splats::Selected => Self::Selected,
            Splats::Unselected => Self::UnselectedIn(active_index(doc)?),
            Splats::Layer(layer) => {
                if *layer >= doc.layers().len() {
                    return Err(EditError::NoLayer(*layer));
                }
                // Layers are counted in a u16 (`Snapshot::layer_of`).
                Self::Layer(u16::try_from(*layer).map_err(|_| EditError::NoLayer(*layer))?)
            }
        })
    }

    pub(super) fn contains(&self, doc: &Snapshot, i: usize) -> bool {
        match self {
            Self::Bits(words) => words.get(i / 32).is_some_and(|w| w & (1 << (i % 32)) != 0),
            Self::Selected => doc.states()[i].is_selected(),
            Self::UnselectedIn(layer) => {
                doc.layer_of()[i] == *layer && !doc.states()[i].is_selected()
            }
            Self::Layer(layer) => doc.layer_of()[i] == *layer,
        }
    }
}

impl Splats {
    /// The splats of `doc` it holds, a bit each as in [`Splats::Mask`].
    /// Those the document hasn't (past its end, in a layer that isn't there)
    /// are left out.
    pub fn words(&self, doc: &Snapshot) -> Vec<u32> {
        let n = doc.len();
        let mut words = vec![0u32; n.div_ceil(32)];
        match self {
            Self::Indices(indices) => {
                for i in indices.iter().map(|&i| i as usize).filter(|&i| i < n) {
                    words[i / 32] |= 1 << (i % 32);
                }
            }
            Self::Mask(mask) => {
                for (word, mask) in words.iter_mut().zip(mask) {
                    *word = *mask;
                }
                if let (Some(last), rest @ 1..) = (words.last_mut(), n % 32) {
                    *last &= (1 << rest) - 1;
                }
            }
            Self::All | Self::Selected | Self::Unselected | Self::Layer(_) => {
                if let Ok(members) = Members::of(doc, self) {
                    for i in (0..n).filter(|&i| members.contains(doc, i)) {
                        words[i / 32] |= 1 << (i % 32);
                    }
                }
            }
        }
        words
    }
}

impl Faces {
    pub(super) fn check(&self, doc: &Snapshot) -> Result<(), EditError> {
        let layers = doc.layers().len();
        let bad = match self {
            Self::Hits(hits) => hits.keys().map(|k| k.layer).find(|&l| l >= layers),
            Self::Layer(l) => (*l >= layers).then_some(*l),
            Self::All | Self::Selected | Self::Unselected => None,
        };
        bad.map_or(Ok(()), |l| Err(EditError::NoLayer(l)))
    }

    /// The triangles of `placed` it holds, a bit each as in
    /// [`FaceBits::words`](crate::faces::FaceBits::words).
    pub fn words(&self, doc: &Snapshot, placed: &Placed<'_>) -> Vec<u32> {
        let triangles = placed.primitive.triangle_count();
        let selected = || doc.faces().selected.words(&placed.key, triangles);
        let all = || vec![!0; triangles.div_ceil(32)];
        let active = placed.key.layer == doc.active_layer();
        match self {
            Self::Hits(hits) => hits.get(&placed.key).cloned().unwrap_or_default(),
            Self::All if active => all(),
            Self::Selected => selected(),
            Self::Unselected if active => selected().iter().map(|w| !w).collect(),
            Self::All | Self::Unselected => Vec::new(),
            Self::Layer(layer) if placed.key.layer == *layer => all(),
            Self::Layer(_) => Vec::new(),
        }
    }
}

/// The active layer's index as [`Snapshot::layer_of`] counts layers.
fn active_index(doc: &Snapshot) -> Result<u16, EditError> {
    let active = doc.active_layer();
    u16::try_from(active).map_err(|_| EditError::NoLayer(active))
}
