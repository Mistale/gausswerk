use glam::{Mat4, Quat, Vec3};
use gw_core::attributes::{self, OPEN, Rule};
use gw_core::{ColorAdjust, Document, SelectionShape, SplatCloud, SplatState, Trs};
use gw_gpu::testing::device;

use super::*;
use crate::{FrameParams, GpuSplats, LayerParams, SelectionRequest, SplatRenderer};

/// A small random number generator (xorshift), so tests need no crate.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }

    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.next()
    }
}

/// Random splats with SH degree 1 in two layers (the second moved,
/// scaled and recolored), some hidden, locked or selected.
pub(crate) fn random_doc(n: usize) -> Document {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let mut cloud = SplatCloud::with_capacity(n, 9);
    for _ in 0..n {
        cloud.positions.push([0; 3].map(|_| rng.range(-10.0, 10.0)));
        cloud.scales.push([0; 3].map(|_| rng.range(-6.0, 0.5)));
        let q = Quat::from_xyzw(
            rng.range(-1.0, 1.0),
            rng.range(-1.0, 1.0),
            rng.range(-1.0, 1.0),
            rng.range(-1.0, 1.0),
        )
        .normalize();
        cloud.rotations.push([q.w, q.x, q.y, q.z]);
        cloud.opacities.push(rng.range(-5.0, 5.0));
        cloud.sh_dc.push([0; 3].map(|_| rng.range(-1.7, 1.7)));
        cloud.sh_rest.extend((0..9).map(|_| rng.range(-0.2, 0.2)));
    }
    let mut doc = Document::new(cloud, "a");
    doc.add_layer(
        gw_core::Layer::new("b"),
        SplatCloud::default(),
        SplatState::default(),
        usize::MAX,
    );
    doc.layer_mut(1).transform = Trs {
        translation: Vec3::new(3.0, -2.0, 1.0),
        rotation: Quat::from_rotation_y(0.7),
        scale: Vec3::splat(2.5),
    };
    doc.layer_mut(1).adjust = ColorAdjust {
        hue_deg: 40.0,
        saturation: 0.7,
        brightness: 1.2,
        opacity: 0.8,
    };
    let odd: Vec<u32> = (1..n as u32).step_by(2).collect();
    doc.move_to_layer(&odd, 1);
    let states = doc.edit_states(gw_core::Touch::All);
    for (i, state) in states.iter_mut().enumerate() {
        let flag = match i % 17 {
            0 => SplatState::HIDDEN,
            1 => SplatState::LOCKED,
            2..=5 => SplatState::SELECTED,
            _ => gw_core::StateFlags::NONE,
        };
        state.set(flag, true);
    }
    doc
}

fn upload(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    doc: &Document,
) -> (SplatRenderer, GpuSplats) {
    let renderer = SplatRenderer::new(device, wgpu::TextureFormat::Rgba8Unorm);
    let mut splats = renderer.upload(device, queue, doc.splats()).unwrap();
    let n = doc.splats().len();
    splats.write_state(queue, doc.states(), doc.layer_of(), &[0..n]);
    (renderer, splats)
}

fn frame(doc: &Document) -> FrameParams {
    FrameParams {
        view: Mat4::IDENTITY,
        proj: Mat4::IDENTITY,
        viewport_px: [100.0, 100.0],
        max_sh_degree: 1,
        mip_filter: false,
        selection: None,
        selection_preview: None,
        tints: Default::default(),
        ghost_cut: None,
        tint_locked: true,
        layers: doc.layers().iter().map(LayerParams::from_layer).collect(),
        selection_transform: None,
        selection_lattice: None,
        selection_soft: None,
        pick: None,
        depth_range: None,
        recolor: None,
        tint_selected: true,
        selection_color: crate::DEFAULT_SELECTION_COLOR,
        only_selected: false,
        rings: false,
        mesh_occlusion: false,
        exposure: 1.0,
        relight: None,
        grid_plane: None,
        colors: None,
    }
}

fn gpu_hits(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    doc: &Document,
    filter: AttributeFilter,
) -> Vec<u32> {
    hits_of(
        device,
        queue,
        doc,
        SelectionShape::Attributes(filter.into()),
    )
    .0
}

/// The hits of a selection of `shape` over all of `doc`, and the
/// renderer that made them.
pub(crate) fn hits_of(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    doc: &Document,
    shape: SelectionShape,
) -> (Vec<u32>, SplatRenderer) {
    hits_in(device, queue, doc, shape, None)
}

/// The hits of a selection of `shape` over the splats of `layer` (every
/// layer's for `None`), and the renderer that made them.
pub(crate) fn hits_in(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    doc: &Document,
    shape: SelectionShape,
    layer: Option<u16>,
) -> (Vec<u32>, SplatRenderer) {
    let (renderer, mut splats) = upload(device, queue, doc);
    let mut frame = frame(doc);
    frame.selection = Some(SelectionRequest {
        shape,
        whole_gaussian: false,
        depth: gw_core::DepthLimit::Off,
        begin: true,
        finish: true,
        live: false,
        layer,
        falloff: None,
    });
    for _ in 0..2 {
        let mut encoder = device.create_command_encoder(&Default::default());
        renderer.prepare(device, queue, &mut encoder, &mut splats, &frame);
        queue.submit([encoder.finish()]);
        frame.selection = None;
    }
    loop {
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        if let Some(hits) = splats.poll_selection(device) {
            return (hits, renderer);
        }
    }
}

/// What `shader` works out for every splat of `doc`.
pub(crate) fn values_of(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    doc: &Document,
    shader: &gw_core::ShaderValues,
) -> Result<Vec<f32>, String> {
    let (renderer, mut splats) = upload(device, queue, doc);
    let frame = frame(doc);
    for i in 0..2 {
        let mut encoder = device.create_command_encoder(&Default::default());
        renderer.prepare(device, queue, &mut encoder, &mut splats, &frame);
        if i == 0 {
            assert!(renderer.values(device, queue, &mut encoder, &mut splats, shader));
        }
        queue.submit([encoder.finish()]);
    }
    loop {
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        if let Some(values) = splats.poll_values(device) {
            assert!(!splats.values_pending());
            return values;
        }
    }
}

pub(crate) fn differing(a: &[u32], b: &[u32]) -> u32 {
    a.iter().zip(b).map(|(x, y)| (x ^ y).count_ones()).sum()
}

#[test]
fn gpu_filter_matches_the_cpu_reference() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let doc = random_doc(4000);
    let references = References {
        up: Vec3::new(0.0, 0.6, 0.8),
        center: Vec3::new(1.0, 2.0, -1.0),
        color: Vec3::new(0.3, 0.5, 0.2),
        lightness: 0.5,
    };
    use Attribute as A;
    let filters = [
        vec![Rule::new(A::Hue, 300.0, 60.0)],
        vec![
            Rule::new(A::Size, 0.05, OPEN),
            Rule::new(A::Saturation, 0.2, 0.8),
        ],
        vec![Rule {
            invert: true,
            ..Rule::new(A::Opacity, 0.2, 0.9)
        }],
        vec![
            Rule::new(A::ColorDifference, 0.0, 0.3),
            Rule::new(A::Elongation, 2.0, OPEN),
        ],
        vec![
            Rule::new(A::Height, -2.0, 5.0),
            Rule::new(A::Distance, 3.0, 12.0),
            Rule::new(A::Area, 1e-4, 0.1),
        ],
        vec![Rule::new(A::ViewDependence, 0.05, OPEN)],
        vec![
            Rule::new(A::Red, 0.3, 1.0),
            Rule::new(A::Brightness, 0.5, 1.0),
        ],
    ];
    for rules in filters {
        let filter = AttributeFilter { rules, references };
        let cpu = filter.hits(&doc);
        let gpu = gpu_hits(&device, &queue, &doc, filter.clone());
        let count: u32 = cpu.iter().map(|w| w.count_ones()).sum();
        assert!(count > 50, "{filter:?} hits too few to tell: {count}");
        // Colors are f16 on the GPU: splats right at a boundary may differ.
        let diff = differing(&cpu, &gpu);
        assert!(diff <= 4, "{diff} of {count} differ for {filter:?}");
    }
}

/// The selectable splats of `layer` in `doc`, as a hit bitset.
pub(crate) fn selectable_in(doc: &Document, layer: u16) -> Vec<u32> {
    let mut bits = vec![0u32; doc.splats().len().div_ceil(32)];
    for i in 0..doc.splats().len() {
        if doc.is_selectable(i) && doc.layer_of()[i] == layer {
            bits[i / 32] |= 1 << (i % 32);
        }
    }
    bits
}

#[test]
fn the_filter_and_histograms_keep_to_the_layer_asked() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let doc = random_doc(4000);
    let every = AttributeFilter {
        rules: vec![Rule::new(Attribute::Opacity, 0.0, OPEN)],
        references: References::default(),
    };
    let shape = SelectionShape::Attributes(every.into());
    let (hits, _) = hits_in(&device, &queue, &doc, shape, Some(1));
    let expected = selectable_in(&doc, 1);
    assert!(expected.iter().map(|w| w.count_ones()).sum::<u32>() > 100);
    assert_eq!(differing(&hits, &expected), 0);

    let (renderer, mut splats) = upload(&device, &queue, &doc);
    let request = HistogramRequest::new(References::default(), 7);
    let frame = frame(&doc);
    for k in 0..2 {
        let mut encoder = device.create_command_encoder(&Default::default());
        renderer.prepare(&device, &queue, &mut encoder, &mut splats, &frame);
        if k == 0 {
            renderer.histograms(&queue, &mut encoder, &mut splats, &request, Some(0));
        }
        queue.submit([encoder.finish()]);
    }
    let gpu = loop {
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        if let Some(h) = splats.poll_histograms(&device) {
            break h;
        }
    };
    let in_layer: u32 = selectable_in(&doc, 0).iter().map(|w| w.count_ones()).sum();
    let total = gpu.get(Attribute::Opacity).unwrap().total();
    assert_eq!(total, u64::from(in_layer));
}

#[test]
fn gpu_histograms_match_the_cpu_reference() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let doc = random_doc(5000);
    let (renderer, mut splats) = upload(&device, &queue, &doc);
    let mut request = HistogramRequest::new(References::default(), 42);
    // Bins are compared over the same domains: the GPU's own ranges
    // differ a little (f16 colors), which shifts every bin edge. The
    // ranges are compared below.
    let auto = attributes::histograms(&doc, &request);
    for (domain, h) in request.domains.iter_mut().zip(&auto.histograms) {
        domain.get_or_insert(h.range.unwrap());
    }
    request.domains[Attribute::Height.index()] = Some([-5.0, 5.0]);
    let frame = frame(&doc);
    for k in 0..2 {
        let mut encoder = device.create_command_encoder(&Default::default());
        renderer.prepare(&device, &queue, &mut encoder, &mut splats, &frame);
        if k == 0 {
            renderer.histograms(&queue, &mut encoder, &mut splats, &request, None);
        }
        queue.submit([encoder.finish()]);
    }
    let gpu = loop {
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        if let Some(h) = splats.poll_histograms(&device) {
            break h;
        }
    };
    let cpu = attributes::histograms(&doc, &request);
    assert_eq!(gpu.tag, 42);
    for attribute in Attribute::ALL {
        let (g, c) = (gpu.get(attribute).unwrap(), cpu.get(attribute).unwrap());
        assert_eq!(g.total(), c.total(), "{attribute:?}");
        let selected =
            |h: &Histogram| -> u32 { h.selected.iter().chain(&h.outside_selected).sum() };
        assert_eq!(selected(g), selected(c), "{attribute:?}");
        let ([g0, g1], [c0, c1]) = (g.range.unwrap(), c.range.unwrap());
        let tolerance = 1e-2 * (c1 - c0).abs().max(1e-3);
        assert!(
            (g0 - c0).abs() <= tolerance && (g1 - c1).abs() <= tolerance,
            "{attribute:?}: range {:?} vs {:?}",
            g.range,
            c.range
        );
        // Values right at a bin edge may land in the next bin (colors are
        // f16 on the GPU: low-saturation hues move by degrees).
        let moved: u32 = g.all.iter().zip(&c.all).map(|(a, b)| a.abs_diff(*b)).sum();
        assert!(
            u64::from(moved) <= c.total() / 50,
            "{attribute:?}: {moved} splats in other bins"
        );
    }
    let h = gpu.get(Attribute::Height).unwrap();
    assert_eq!(h.domain, [-5.0, 5.0]);
    assert!(h.outside[0] > 0 && h.outside[1] > 0);
}

/// Times counting the histograms (two passes over all splats, every
/// attribute; a filter is one pass) on a big random cloud.
#[test]
#[ignore = "timing; run with --ignored --nocapture"]
fn histogram_timing() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let n = 4_000_000;
    let doc = random_doc(n);
    let (renderer, mut splats) = upload(&device, &queue, &doc);
    let frame = frame(&doc);
    let request = HistogramRequest::new(References::default(), 1);
    let mut times = Vec::new();
    for _ in 0..6 {
        let mut encoder = device.create_command_encoder(&Default::default());
        renderer.prepare(&device, &queue, &mut encoder, &mut splats, &frame);
        queue.submit([encoder.finish()]);
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let start = std::time::Instant::now();
        let mut encoder = device.create_command_encoder(&Default::default());
        renderer.histograms(&queue, &mut encoder, &mut splats, &request, None);
        queue.submit([encoder.finish()]);
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        times.push(start.elapsed().as_secs_f64() * 1e3);
        loop {
            let mut encoder = device.create_command_encoder(&Default::default());
            renderer.prepare(&device, &queue, &mut encoder, &mut splats, &frame);
            queue.submit([encoder.finish()]);
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            if splats.poll_histograms(&device).is_some() {
                break;
            }
        }
    }
    eprintln!("{n} splats: histograms {times:.2?} ms");
}
