//! Selecting splats on the GPU, and picking the depth of what's seen.

use super::*;

/// Camera at the origin looking down -Z; 90° FOV on a 100 px viewport
/// puts the point (x, y, -10) at pixel (50 + 5x, 50 - 5y).
fn test_perspective() -> Mat4 {
    glam::camera::rh::proj::directx::perspective(std::f32::consts::FRAC_PI_2, 1.0, 0.1, 100.0)
}

/// Runs one finished selection on the GPU and returns the hit indices.
#[expect(
    clippy::too_many_arguments,
    reason = "a test helper, taking what a selection pass does"
)]
fn select(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    renderer: &SplatRenderer,
    splats: &mut GpuSplats,
    proj: Mat4,
    shape: &gw_core::SelectionShape,
    whole_gaussian: bool,
    mip_filter: bool,
) -> Vec<usize> {
    let request = SelectionRequest {
        shape: shape.clone(),
        whole_gaussian,
        depth: DepthLimit::Off,
        begin: true,
        finish: true,
        live: false,
        layer: None,
        falloff: None,
    };
    select_request(
        device, queue, renderer, splats, proj, request, mip_filter, false,
    )
}

/// Runs `request` (which must finish) on the GPU and returns the hit
/// indices, in the rings view if `rings`.
#[expect(
    clippy::too_many_arguments,
    reason = "a test helper, taking what a selection pass does"
)]
fn select_request(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    renderer: &SplatRenderer,
    splats: &mut GpuSplats,
    proj: Mat4,
    request: SelectionRequest,
    mip_filter: bool,
    rings: bool,
) -> Vec<usize> {
    let mut frame = FrameParams {
        view: Mat4::IDENTITY,
        proj,
        viewport_px: [100.0, 100.0],
        max_sh_degree: 0,
        mip_filter,
        selection: Some(request),
        selection_preview: None,
        tints: Default::default(),
        ghost_cut: None,
        tint_locked: true,
        layers: vec![LayerParams::default()],
        selection_transform: None,
        selection_lattice: None,
        selection_soft: None,
        pick: None,
        depth_range: None,
        recolor: None,
        tint_selected: true,
        selection_color: crate::DEFAULT_SELECTION_COLOR,
        only_selected: false,
        rings,
        mesh_occlusion: false,
        exposure: 1.0,
        relight: None,
        grid_plane: None,
        colors: None,
    };
    // Frame 1 selects and copies; frame 2 starts the readback.
    for _ in 0..2 {
        let mut encoder = device.create_command_encoder(&Default::default());
        renderer.prepare(device, queue, &mut encoder, splats, &frame);
        queue.submit([encoder.finish()]);
        frame.selection = None;
    }
    let hits = loop {
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        if let Some(hits) = splats.poll_selection(device) {
            break hits;
        }
    };
    (0..splats.len())
        .filter(|&i| hits[i / 32] & (1 << (i % 32)) != 0)
        .collect()
}

#[test]
fn pick_finds_the_depth_of_what_is_seen() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    // On the view axis: a faint splat at depth 3, a solid one at depth 8,
    // another solid one behind it at 12. Off to the side: a solid one at 2.
    let mut cloud = SplatCloud::with_capacity(4, 0);
    for (pos, opacity) in [
        ([0.0, 0.0, -3.0], -3.0),
        ([0.0, 0.0, -8.0], 5.0),
        ([0.0, 0.0, -12.0], 5.0),
        ([2.0, 0.0, -2.0], 5.0),
    ] {
        cloud.positions.push(pos);
        cloud.scales.push([-1.5; 3]);
        cloud.rotations.push([1.0, 0.0, 0.0, 0.0]);
        cloud.opacities.push(opacity);
        cloud.sh_dc.push([0.0; 3]);
    }
    let renderer = SplatRenderer::new(&device, wgpu::TextureFormat::Rgba8Unorm);
    let mut splats = renderer.upload(&device, &queue, &cloud).unwrap();
    splats.write_state(&queue, &[SplatState::default(); 4], &[0; 4], &[0..4]);
    let pick = |splats: &mut GpuSplats, pixel: [f32; 2]| {
        let mut frame = FrameParams {
            view: Mat4::IDENTITY,
            proj: glam::camera::rh::proj::directx::perspective(1.0, 1.0, 0.1, 100.0),
            viewport_px: [100.0, 100.0],
            max_sh_degree: 0,
            mip_filter: false,
            selection: None,
            selection_preview: None,
            tints: Default::default(),
            ghost_cut: None,
            tint_locked: true,
            layers: vec![LayerParams::default()],
            selection_transform: None,
            selection_lattice: None,
            selection_soft: None,
            pick: Some(pixel),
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
        };
        // Frame 1 picks and copies; frame 2 starts the readback.
        for _ in 0..2 {
            let mut encoder = device.create_command_encoder(&Default::default());
            renderer.prepare(&device, &queue, &mut encoder, splats, &frame);
            queue.submit([encoder.finish()]);
            frame.pick = None;
        }
        loop {
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            if let Some(depth) = splats.poll_pick(&device) {
                break depth;
            }
        }
    };
    let depth = pick(&mut splats, [50.0, 50.0]).expect("something solid");
    assert!((depth - 8.0).abs() < 1e-3, "{depth}");
    // A corner of the view with nothing in it.
    assert_eq!(pick(&mut splats, [2.0, 2.0]), None);
}

#[test]
fn gpu_selection_center_vs_whole_gaussian() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    // 0: tiny splat at pixel (50, 50). 1: tiny at (65, 50).
    // 2: big splat at (65, 50), about 5 px sigma, visible out to ~14 px.
    // 3: tiny at (50, 50) but locked, so never selectable.
    let mut cloud = SplatCloud::with_capacity(4, 0);
    for (x, log_scale) in [(0.0, -5.0), (3.0, -5.0), (3.0, 0.0), (0.0, -5.0)] {
        cloud.positions.push([x, 0.0, -10.0]);
        cloud.scales.push([log_scale; 3]);
        cloud.rotations.push([1.0, 0.0, 0.0, 0.0]);
        cloud.opacities.push(5.0);
        cloud.sh_dc.push([0.0; 3]);
    }
    let renderer = SplatRenderer::new(&device, wgpu::TextureFormat::Rgba8Unorm);
    let mut splats = renderer.upload(&device, &queue, &cloud).unwrap();
    let mut state = vec![SplatState::default(); 4];
    state[3].set(SplatState::LOCKED, true);
    splats.write_state(&queue, &state, &[0; 4], &[0..4]);

    let rect = gw_core::SelectionShape::Rect {
        min: [40.0, 40.0],
        max: [55.0, 60.0],
    };
    let proj = test_perspective();
    let mut run = |shape, whole| {
        select(
            &device,
            &queue,
            &renderer,
            &mut splats,
            proj,
            shape,
            whole,
            false,
        )
    };
    assert_eq!(run(&rect, false), [0]);
    // The big splat reaches into the rect; the tiny one at the same spot doesn't.
    assert_eq!(run(&rect, true), [0, 2]);

    let line = gw_core::SelectionShape::Capsule {
        a: [65.0, 30.0],
        b: [65.0, 70.0],
        radius: 1.0,
    };
    assert_eq!(run(&line, false), [1, 2]);
    let near = gw_core::SelectionShape::Capsule {
        a: [75.0, 50.0],
        b: [75.0, 50.0],
        radius: 2.0,
    };
    assert_eq!(run(&near, false), Vec::<usize>::new());
    assert_eq!(run(&near, true), [2]);
}

/// An opaque wall of 41 × 41 small splats at depth 5, 1 px apart and a
/// quarter pixel off the pixel grid (pixel (50 + i, 49 - j) for splat
/// (i, j), i and j in -20..=20), then: two splats hidden behind it (depth
/// 8, pixels 50 and 56 across), a faint floater in front (depth 3) and an
/// opaque splat seen beside it (depth 10).
fn wall_scene() -> SplatCloud {
    let mut cloud = SplatCloud::with_capacity(41 * 41 + 4, 0);
    let mut push = |p: [f32; 3], log_scale: f32, opacity: f32| {
        cloud.positions.push(p);
        cloud.scales.push([log_scale; 3]);
        cloud.rotations.push([1.0, 0.0, 0.0, 0.0]);
        cloud.opacities.push(opacity);
        cloud.sh_dc.push([0.0; 3]);
    };
    for i in -20..=20 {
        for j in -20..=20 {
            let (x, y) = (0.1 * i as f32 + 0.025, 0.1 * j as f32 + 0.025);
            push([x, y, -5.0], 0.08f32.ln(), 5.0);
        }
    }
    push([0.0, 0.0, -8.0], 0.05f32.ln(), 5.0);
    push([1.0, 0.0, -8.0], 0.05f32.ln(), 5.0);
    push([0.5, 0.5, -3.0], 0.05f32.ln(), -2.5);
    push([6.0, 0.0, -10.0], 0.2f32.ln(), 5.0);
    cloud
}

#[test]
fn depth_limits_keep_selections_off_what_is_behind() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let cloud = wall_scene();
    let wall = 41 * 41;
    let [behind1, behind2, floater, beside] = [wall, wall + 1, wall + 2, wall + 3];
    let renderer = SplatRenderer::new(&device, wgpu::TextureFormat::Rgba8Unorm);
    let mut splats = renderer.upload(&device, &queue, &cloud).unwrap();
    let n = cloud.len();
    splats.write_state(
        &queue,
        &vec![SplatState::default(); n],
        &vec![0; n],
        &[0..n],
    );
    let mut run = |shape: SelectionShape, depth| {
        let request = SelectionRequest {
            shape,
            whole_gaussian: false,
            depth,
            begin: true,
            finish: true,
            live: false,
            layer: None,
            falloff: None,
        };
        let proj = test_perspective();
        select_request(
            &device,
            &queue,
            &renderer,
            &mut splats,
            proj,
            request,
            false,
            false,
        )
    };
    let all = SelectionShape::Rect {
        min: [0.0, 0.0],
        max: [100.0, 100.0],
    };
    let surface = DepthLimit::Surface { tolerance: 0.05 };

    assert_eq!(run(all.clone(), DepthLimit::Off).len(), n);
    // What's behind the wall is out of reach; the faint floater in front
    // and the splat seen beside the wall aren't.
    let hits = run(all.clone(), surface);
    assert_eq!(hits.len(), n - 2);
    assert!(!hits.contains(&behind1) && !hits.contains(&behind2));
    assert!(hits.contains(&floater) && hits.contains(&beside));
    let range = DepthLimit::Range {
        near: 4.0,
        far: 6.0,
    };
    assert_eq!(run(all, range), (0..wall).collect::<Vec<_>>());

    // The brush on the surface: a ball of 5.5 px (0.55 at depth 5) around
    // the wall's middle. Without a depth limit it also hits the splat
    // behind the wall at that pixel.
    let brush = SelectionShape::Capsule {
        a: [50.0, 50.0],
        b: [50.0, 50.0],
        radius: 5.5,
    };
    let in_ball: Vec<usize> = (0..wall)
        .filter(|&k| {
            let p = cloud.positions[k];
            p[0] * p[0] + p[1] * p[1] <= 0.55 * 0.55
        })
        .collect();
    assert!(in_ball.len() > 50, "{}", in_ball.len());
    assert_eq!(run(brush.clone(), surface), in_ball);
    let hits = run(brush, DepthLimit::Off);
    assert!(hits.contains(&behind1) && hits.len() == in_ball.len() + 1);

    // A lasso around the pixel columns left of 48: the wall's i ≤ -3.
    let lasso =
        SelectionShape::Lasso(vec![[0.0, 0.0], [48.0, 0.0], [48.0, 100.0], [0.0, 100.0]].into());
    let left: Vec<usize> = (0..wall).filter(|k| k / 41 <= 17).collect();
    assert_eq!(run(lasso.clone(), DepthLimit::Off), left);
    assert_eq!(run(lasso, surface), left);
}

/// A brush click over a hole in the surface, whose pixel sees nothing,
/// takes the surface around the hole within the brush.
#[test]
fn surface_brush_over_a_hole_selects_around_it() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    // `wall_scene`'s wall (depth 5, 0.1 per pixel) with a hole of 4.5 px
    // around pixel (50, 50), and nothing behind it.
    let mut cloud = SplatCloud::with_capacity(41 * 41, 0);
    for i in -20..=20 {
        for j in -20..=20 {
            let (x, y) = (0.1 * i as f32 + 0.025, 0.1 * j as f32 + 0.025);
            if x * x + y * y < 0.45 * 0.45 {
                continue;
            }
            cloud.positions.push([x, y, -5.0]);
            cloud.scales.push([0.08f32.ln(); 3]);
            cloud.rotations.push([1.0, 0.0, 0.0, 0.0]);
            cloud.opacities.push(5.0);
            cloud.sh_dc.push([0.0; 3]);
        }
    }
    let n = cloud.len();
    let renderer = SplatRenderer::new(&device, wgpu::TextureFormat::Rgba8Unorm);
    let mut splats = renderer.upload(&device, &queue, &cloud).unwrap();
    splats.write_state(
        &queue,
        &vec![SplatState::default(); n],
        &vec![0; n],
        &[0..n],
    );
    let mut brush = |radius: f32| {
        let request = SelectionRequest {
            shape: SelectionShape::Capsule {
                a: [50.0, 50.0],
                b: [50.0, 50.0],
                radius,
            },
            whole_gaussian: false,
            depth: DepthLimit::Surface { tolerance: 0.05 },
            begin: true,
            finish: true,
            live: false,
            layer: None,
            falloff: None,
        };
        select_request(
            &device,
            &queue,
            &renderer,
            &mut splats,
            test_perspective(),
            request,
            false,
            false,
        )
    };
    // No surface within a pixel of the click: nothing to select.
    assert_eq!(brush(1.0), Vec::<usize>::new());
    // A brush of 8 px (0.8 at depth 5) reaches the wall around the hole.
    let around: Vec<usize> = (0..n)
        .filter(|&k| {
            let p = cloud.positions[k];
            p[0] * p[0] + p[1] * p[1] <= 0.8 * 0.8
        })
        .collect();
    assert!(around.len() > 20, "{}", around.len());
    assert_eq!(brush(8.0), around);
}

#[test]
fn orthographic_selection_ignores_depth() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    // 20 units across 100 px: (x, y, any z) lands at pixel (50 + 5x, 50 - 5y),
    // as at depth 10 in `test_perspective`. 0: tiny splat behind the eye,
    // at (50, 50). 1: big splat far away at (65, 50), still 5 px sigma.
    let mut cloud = SplatCloud::with_capacity(2, 0);
    for (pos, log_scale) in [([0.0, 0.0, 5.0], -5.0), ([3.0, 0.0, -40.0], 0.0)] {
        cloud.positions.push(pos);
        cloud.scales.push([log_scale; 3]);
        cloud.rotations.push([1.0, 0.0, 0.0, 0.0]);
        cloud.opacities.push(5.0);
        cloud.sh_dc.push([0.0; 3]);
    }
    let renderer = SplatRenderer::new(&device, wgpu::TextureFormat::Rgba8Unorm);
    let mut splats = renderer.upload(&device, &queue, &cloud).unwrap();
    splats.write_state(&queue, &[SplatState::default(); 2], &[0; 2], &[0..2]);
    let proj =
        glam::camera::rh::proj::directx::orthographic(-10.0, 10.0, -10.0, 10.0, -100.0, 100.0);
    let mut run = |shape, whole| {
        select(
            &device,
            &queue,
            &renderer,
            &mut splats,
            proj,
            shape,
            whole,
            false,
        )
    };
    let rect = gw_core::SelectionShape::Rect {
        min: [40.0, 40.0],
        max: [55.0, 60.0],
    };
    assert_eq!(run(&rect, false), [0]);
    // Only reaches into the rect if it keeps its size at depth 40.
    assert_eq!(run(&rect, true), [0, 1]);
}

/// With the Mip-Splatting filter, a far-away (sub-pixel) splat is drawn so
/// faintly it's invisible, but it must still be selected when its center
/// is inside the shape: zoomed in, it becomes visible again.
#[test]
fn whole_gaussian_selects_faint_splats_by_center() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let mut cloud = SplatCloud::with_capacity(1, 0);
    cloud.positions.push([0.0, 0.0, -10.0]);
    // ~0.03 px wide; the filter scales its 12 % opacity down to ~0.1 %.
    cloud.scales.push([-6.0; 3]);
    cloud.rotations.push([1.0, 0.0, 0.0, 0.0]);
    cloud.opacities.push(-2.0);
    cloud.sh_dc.push([0.0; 3]);
    let renderer = SplatRenderer::new(&device, wgpu::TextureFormat::Rgba8Unorm);
    let mut splats = renderer.upload(&device, &queue, &cloud).unwrap();
    splats.write_state(&queue, &[SplatState::default()], &[0], &[0..1]);
    let rect = gw_core::SelectionShape::Rect {
        min: [40.0, 40.0],
        max: [60.0, 60.0],
    };
    let line = gw_core::SelectionShape::Capsule {
        a: [50.0, 30.0],
        b: [50.0, 70.0],
        radius: 2.0,
    };
    for shape in [rect, line] {
        for (whole, mip) in [(false, true), (true, false), (true, true)] {
            let hits = select(
                &device,
                &queue,
                &renderer,
                &mut splats,
                test_perspective(),
                &shape,
                whole,
                mip,
            );
            assert_eq!(hits, [0], "whole {whole}, mip {mip}, {shape:?}");
        }
    }
}

#[test]
fn rings_make_faint_splats_selectable_to_their_edge() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let mut cloud = SplatCloud::with_capacity(1, 0);
    // σ = 1 at 10 units: 5 px, so its ring is about 14 px from the center.
    // Opacity 0.25 %: too faint to draw, except as a ring.
    push_gray_splat(&mut cloud, [0.0, 0.0, -10.0]);
    cloud.opacities[0] = -6.0;
    let renderer = SplatRenderer::new(&device, wgpu::TextureFormat::Rgba8Unorm);
    let mut splats = renderer.upload(&device, &queue, &cloud).unwrap();
    splats.write_state(&queue, &[SplatState::default()], &[0], &[0..1]);
    let center = gw_core::SelectionShape::Rect {
        min: [45.0, 45.0],
        max: [55.0, 55.0],
    };
    // Over the ring, not the center.
    let ring = gw_core::SelectionShape::Rect {
        min: [60.0, 40.0],
        max: [70.0, 60.0],
    };
    for (shape, whole, rings, hit) in [
        (&center, false, false, false),
        (&center, false, true, true),
        (&ring, true, false, false),
        (&ring, true, true, true),
        (&ring, false, true, false),
    ] {
        let request = SelectionRequest {
            shape: shape.clone(),
            whole_gaussian: whole,
            depth: DepthLimit::Off,
            begin: true,
            finish: true,
            live: false,
            layer: None,
            falloff: None,
        };
        let proj = test_perspective();
        let hits = select_request(
            &device,
            &queue,
            &renderer,
            &mut splats,
            proj,
            request,
            false,
            rings,
        );
        assert_eq!(
            !hits.is_empty(),
            hit,
            "whole {whole}, rings {rings}, {shape:?}"
        );
    }
}

#[test]
fn a_click_selects_the_splat_seen_or_the_one_behind() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    // Along the view axis: a faint splat (5 %) in front of two opaque ones.
    let mut cloud = SplatCloud::with_capacity(3, 0);
    for z in [-5.0, -10.0, -15.0] {
        push_gray_splat(&mut cloud, [0.0, 0.0, z]);
    }
    cloud.opacities[0] = (0.05f32 / 0.95).ln();
    let renderer = SplatRenderer::new(&device, wgpu::TextureFormat::Rgba8Unorm);
    let mut splats = renderer.upload(&device, &queue, &cloud).unwrap();
    let states = [SplatState::default(); 3];
    splats.write_state(&queue, &states, &[0; 3], &[0..3]);
    let mut click = |behind, rings, depth| {
        let request = SelectionRequest {
            shape: SelectionShape::Click {
                at: [50.0, 50.0],
                behind,
            },
            whole_gaussian: false,
            depth,
            begin: true,
            finish: true,
            live: false,
            layer: None,
            falloff: None,
        };
        let proj = test_perspective();
        select_request(
            &device,
            &queue,
            &renderer,
            &mut splats,
            proj,
            request,
            false,
            rings,
        )
    };
    let surface = DepthLimit::Surface { tolerance: 0.0 };
    // As drawn: the first opaque splat shows most, then the faint one in
    // front of it; the last is hidden behind both.
    assert_eq!(click(0, false, DepthLimit::Off), [1]);
    assert_eq!(click(0, false, surface), [1]);
    assert_eq!(click(1, false, DepthLimit::Off), [0]);
    assert_eq!(click(2, false, DepthLimit::Off), [2]);
    // Rings: front to back, wrapping around.
    assert_eq!(click(0, true, DepthLimit::Off), [0]);
    assert_eq!(click(1, true, DepthLimit::Off), [1]);
    assert_eq!(click(2, true, DepthLimit::Off), [2]);
    assert_eq!(click(3, true, DepthLimit::Off), [0]);
    // A range keeps the others out.
    let range = DepthLimit::Range {
        near: 12.0,
        far: 20.0,
    };
    assert_eq!(click(0, false, range), [2]);
    // Nothing there: nothing selected.
    let request = SelectionRequest {
        shape: SelectionShape::Click {
            at: [2.0, 2.0],
            behind: 0,
        },
        whole_gaussian: false,
        depth: DepthLimit::Off,
        begin: true,
        finish: true,
        live: false,
        layer: None,
        falloff: None,
    };
    let proj = test_perspective();
    let hits = select_request(
        &device,
        &queue,
        &renderer,
        &mut splats,
        proj,
        request,
        false,
        false,
    );
    assert!(hits.is_empty(), "{hits:?}");
}

/// A live stroke's hits so far are read back while it goes on, each copy
/// holding all its hits up to then; once it has finished, only the final
/// readback has them.
#[test]
fn a_live_stroke_reads_its_hits_back_as_it_goes() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    // At pixels (25, 50) and (75, 50).
    let mut cloud = SplatCloud::with_capacity(2, 0);
    for x in [-5.0, 5.0] {
        push_gray_splat(&mut cloud, [x, 0.0, -10.0]);
    }
    let renderer = SplatRenderer::new(&device, wgpu::TextureFormat::Rgba8Unorm);
    let mut splats = renderer.upload(&device, &queue, &cloud).unwrap();
    splats.write_state(&queue, &[SplatState::default(); 2], &[0; 2], &[0..2]);
    let step = |x: f32, begin, finish| SelectionRequest {
        shape: SelectionShape::Capsule {
            a: [x, 50.0],
            b: [x, 50.0],
            radius: 5.0,
        },
        whole_gaussian: false,
        depth: DepthLimit::Off,
        begin,
        finish,
        live: true,
        layer: None,
        falloff: None,
    };
    let mut frame = FrameParams {
        view: Mat4::IDENTITY,
        proj: test_perspective(),
        viewport_px: [100.0, 100.0],
        max_sh_degree: 0,
        mip_filter: false,
        selection: None,
        selection_preview: None,
        tints: Default::default(),
        ghost_cut: None,
        tint_locked: true,
        layers: vec![LayerParams::default()],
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
    };
    // Sends `request`, in the first of `frames` (two start the readbacks).
    let mut send = |splats: &mut GpuSplats, request: SelectionRequest, frames: usize| {
        frame.selection = Some(request);
        for _ in 0..frames {
            let mut encoder = device.create_command_encoder(&Default::default());
            renderer.prepare(&device, &queue, &mut encoder, splats, &frame);
            queue.submit([encoder.finish()]);
            frame.selection = None;
        }
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    };
    let hit = |hits: Vec<u32>| {
        (0..2)
            .filter(|&i| hits[0] & 1 << i != 0)
            .collect::<Vec<_>>()
    };

    send(&mut splats, step(25.0, true, false), 2);
    assert_eq!(splats.poll_live_selection(&device).map(hit), Some(vec![0]));
    send(&mut splats, step(75.0, false, false), 2);
    assert_eq!(
        splats.poll_live_selection(&device).map(hit),
        Some(vec![0, 1])
    );
    // A live copy in flight as the stroke finishes is dropped.
    send(&mut splats, step(75.0, false, false), 1);
    send(&mut splats, step(75.0, false, true), 2);
    assert_eq!(splats.poll_live_selection(&device), None);
    assert_eq!(splats.poll_selection(&device).map(hit), Some(vec![0, 1]));
}

/// A stroke's capsules with a falloff weigh the splats they hit by the brush falloff
/// at their center's distance from the stroke, the highest over its steps.
#[test]
fn a_stroke_weighs_its_hits_by_the_falloff() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    // Below pixel (50, 50) by 0, 1.9, .., 9.5 pixels, and one at (60, 54).
    let mut cloud = SplatCloud::with_capacity(7, 0);
    for k in 0..6 {
        push_gray_splat(&mut cloud, [0.0, -0.38 * k as f32, -10.0]);
    }
    push_gray_splat(&mut cloud, [2.0, -0.8, -10.0]);
    let renderer = SplatRenderer::new(&device, wgpu::TextureFormat::Rgba8Unorm);
    let mut splats = renderer.upload(&device, &queue, &cloud).unwrap();
    splats.write_state(&queue, &[SplatState::default(); 7], &[0; 7], &[0..7]);
    let (radius, hardness) = (10.0, 0.5);
    let step = |a: [f32; 2], b: [f32; 2], begin, finish| SelectionRequest {
        shape: SelectionShape::Capsule { a, b, radius },
        whole_gaussian: false,
        depth: DepthLimit::Off,
        begin,
        finish,
        live: false,
        layer: None,
        falloff: Some(crate::Falloff {
            hardness,
            span: 1.0,
        }),
    };
    let mut frame = FrameParams {
        view: Mat4::IDENTITY,
        proj: test_perspective(),
        viewport_px: [100.0, 100.0],
        max_sh_degree: 0,
        mip_filter: false,
        selection: None,
        selection_preview: None,
        tints: Default::default(),
        ghost_cut: None,
        tint_locked: true,
        layers: vec![LayerParams::default()],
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
    };
    // The nearer step to (60, 54) first: the farther one mustn't lower
    // the weight it gave.
    let steps = [
        step([50.0, 50.0], [70.0, 50.0], true, false),
        step([30.0, 50.0], [55.0, 50.0], false, true),
    ];
    for request in steps {
        frame.selection = Some(request);
        let mut encoder = device.create_command_encoder(&Default::default());
        renderer.prepare(&device, &queue, &mut encoder, &mut splats, &frame);
        queue.submit([encoder.finish()]);
    }

    let hits = &splats.selection.hits;
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: hits.size(),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_buffer_to_buffer(hits, 0, &readback, 0, hits.size());
    queue.submit([encoder.finish()]);
    readback.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let words: Vec<u32> = bytemuck::cast_slice(&readback.get_mapped_range(..).unwrap()).to_vec();
    assert_eq!(words[0], 0b111_1111, "all hit");
    let at = splats.capacity.div_ceil(32).max(1) as usize;
    let weight = |i: usize| (words[at + i / 4] >> (i % 4 * 8) & 255) as f32 / 255.0;
    for k in 0..6 {
        let expected = gw_core::paint::falloff(1.9 * k as f32 / radius, hardness);
        let w = weight(k);
        assert!(
            (w - expected).abs() < 1.5 / 255.0,
            "{k}: {w}, not {expected}"
        );
    }
    assert_eq!(weight(6), 1.0);
}
