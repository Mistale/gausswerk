//! The layers and splats an edit names, for finding one that an undo made
//! stale ([`Base`](super::Base)).

use super::{Edit, Faces, Splats};

impl Edit {
    /// The highest layer index and splat index it names, if it names any:
    /// what [`History::apply`](crate::History::apply) checks against undos made
    /// since the edit's base.
    pub(crate) fn highest(&self) -> (Option<usize>, Option<u32>) {
        let mut layer = None;
        let mut splat = None;
        self.collect_highest(&mut layer, &mut splat);
        (layer, splat)
    }

    fn collect_highest(&self, layer: &mut Option<usize>, splat: &mut Option<u32>) {
        let mut name_layer = |l: usize| *layer = Some(layer.map_or(l, |h: usize| h.max(l)));
        match self {
            Self::Select { splats, .. }
            | Self::SetStates { splats, .. }
            | Self::SplitOffSplats { splats } => match splats {
                Splats::Indices(indices) => {
                    if let Some(&max) = indices.iter().max() {
                        *splat = Some(splat.map_or(max, |h| h.max(max)));
                    }
                }
                Splats::Mask(words) => {
                    if let Some((w, word)) = words.iter().enumerate().rev().find(|(_, w)| **w != 0)
                    {
                        let max = (w * 32 + 31 - word.leading_zeros() as usize) as u32;
                        *splat = Some(splat.map_or(max, |h| h.max(max)));
                    }
                }
                Splats::Layer(l) => name_layer(*l),
                Splats::All | Splats::Selected | Splats::Unselected => {}
            },
            Self::SelectFaces { faces, .. }
            | Self::SetFaceStates { faces, .. }
            | Self::SplitOffFaces { faces } => match faces {
                Faces::Hits(hits) => hits.keys().for_each(|k| name_layer(k.layer)),
                Faces::Layer(l) => name_layer(*l),
                Faces::All | Faces::Selected | Faces::Unselected => {}
            },
            Self::Paint { splats, .. }
            | Self::MergeSplats { splats, .. }
            | Self::SetSplats { splats, .. }
            | Self::RewriteSplats { splats, .. } => {
                if let Some(&max) = splats.iter().max() {
                    *splat = Some(splat.map_or(max, |h| h.max(max)));
                }
            }
            Self::PaintFaces { faces, .. } => faces.iter().for_each(|f| name_layer(f.key.layer)),
            Self::DuplicateLayer { layer: l }
            | Self::RemoveLayer { layer: l }
            | Self::ChangeLayer { layer: l, .. }
            | Self::ApplyCrop { layer: l }
            | Self::ReduceSh { layer: l, .. }
            | Self::SetPluginData { layer: Some(l), .. } => name_layer(*l),
            Self::MoveLayer {
                layer: a,
                target: b,
                ..
            }
            | Self::MergeLayer { src: a, dst: b } => {
                name_layer(*a);
                name_layer(*b);
            }
            Self::Batch(parts) => parts.iter().for_each(|p| p.collect_highest(layer, splat)),
            Self::MoveSelection { .. }
            | Self::AddLayer { .. }
            | Self::MoveScene { .. }
            | Self::SetUnits { .. }
            | Self::SetUpAxis { .. }
            | Self::AddMeasurement { .. }
            | Self::ChangeMeasurement { .. }
            | Self::RemoveMeasurement { .. }
            | Self::AddView { .. }
            | Self::ChangeView { .. }
            | Self::RemoveView { .. }
            | Self::AddPath { .. }
            | Self::ChangePath { .. }
            | Self::RemovePath { .. }
            | Self::SetLighting { .. }
            | Self::SetEnvironment { .. }
            | Self::SetPluginData { layer: None, .. }
            | Self::Deform { .. } => {}
        }
    }
}
