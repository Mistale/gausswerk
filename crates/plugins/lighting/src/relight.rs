//! What relighting can't do well, measured on the splats so the UI can say
//! so. Relighting treats every splat as a matte surface: splats whose color
//! changes with the viewing angle (reflections, shiny materials) keep their
//! captured highlights where they were, as bright as the light on the splat.

use gw_core::attributes::view_dependence;
use gw_core::encoding::sigmoid;
use gw_core::{Document, SplatState};
use gw_plugin_api::gw_core;

/// RMS change of a display color (0–1) with the viewing angle above which a
/// splat counts as view-dependent. Trained SH vary even on matte surfaces
/// (they are free in directions no camera saw), so the threshold sits
/// above that.
pub const VIEW_DEPENDENT: f32 = 0.15;

/// Share of a layer's opacity in view-dependent splats above which the UI
/// warns that relighting will look off.
pub const WARN_SHARE: f32 = 0.05;

/// Splats sampled per layer at most.
const SAMPLES: usize = 50_000;

/// How relighting suits one splat layer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayerReport {
    /// Share of the layer's opacity in view-dependent splats (0–1).
    pub view_dependent: f32,
}

/// Measures every layer on up to [`SAMPLES`] of its shown splats: `None`
/// for layers without any (meshes, empty or hidden ones). Two passes over
/// the splats.
pub fn layer_reports(doc: &Document) -> Vec<Option<LayerReport>> {
    let cloud = doc.splats();
    let n = cloud.sh_rest_count();
    let skip = SplatState::HIDDEN | SplatState::DELETED;
    let shown = |i: usize| !doc.states()[i].has(skip);
    let mut counts = vec![0usize; doc.layers().len()];
    for i in (0..cloud.len()).filter(|&i| shown(i)) {
        if let Some(c) = counts.get_mut(doc.layer_of()[i] as usize) {
            *c += 1;
        }
    }
    // Per layer: take every `stride`th splat; how many to skip until the next.
    let strides: Vec<usize> = counts.iter().map(|c| c.div_ceil(SAMPLES).max(1)).collect();
    let mut wait = vec![0usize; doc.layers().len()];
    let colors: Vec<_> = doc.layers().iter().map(|l| l.adjust.matrix()).collect();
    // Opacity in view-dependent splats, and in all.
    let mut sums = vec![(0.0f32, 0.0f32); doc.layers().len()];
    if n > 0 {
        for i in (0..cloud.len()).filter(|&i| shown(i)) {
            let layer = doc.layer_of()[i] as usize;
            let Some(w) = wait.get_mut(layer) else {
                continue;
            };
            if *w > 0 {
                *w -= 1;
                continue;
            }
            *w = strides[layer] - 1;
            let alpha = sigmoid(cloud.opacities[i]);
            let rest = cloud.sh_rest.row(i);
            if view_dependence(rest.iter().copied(), colors[layer]) > VIEW_DEPENDENT {
                sums[layer].0 += alpha;
            }
            sums[layer].1 += alpha;
        }
    }
    counts
        .iter()
        .zip(sums)
        .map(|(&count, (shiny, total))| {
            (count > 0).then_some(LayerReport {
                view_dependent: if total > 0.0 { shiny / total } else { 0.0 },
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use gw_core::SplatCloud;

    use super::*;

    #[test]
    fn counts_the_opacity_in_view_dependent_splats() {
        let mut cloud = SplatCloud::with_capacity(4, 9);
        for i in 0..4 {
            cloud.positions.push([i as f32, 0.0, 0.0]);
            cloud.scales.push([0.0; 3]);
            cloud.rotations.push([1.0, 0.0, 0.0, 0.0]);
            // Splat 3 is nearly transparent.
            cloud.opacities.push(if i == 3 { -10.0 } else { 10.0 });
            cloud.sh_dc.push([0.0; 3]);
            // Splats 0 and 3 change color strongly with the view.
            let rest = if i % 3 == 0 { 0.5 } else { 0.01 };
            cloud.sh_rest.extend([rest; 9]);
        }
        let mut doc = Document::new(cloud, "shiny");
        let report = layer_reports(&doc)[0].unwrap();
        assert!(
            (report.view_dependent - 1.0 / 3.0).abs() < 1e-3,
            "{report:?}"
        );
        // Hidden splats don't count.
        doc.set_flags(&[0], SplatState::HIDDEN, true);
        assert!(layer_reports(&doc)[0].unwrap().view_dependent < 1e-4);
    }
}
