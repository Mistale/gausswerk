//! Listing and sorting the drawn splats: back to front, close depths kept
//! apart, whatever the grid's plane, and equal depths in index order.

use glam::Vec4;

use super::*;
use crate::splat::draw::{DRAW_CHUNKS, chunk_offset};

/// Uploads splats along a line and checks the GPU order is back to front.
#[test]
fn gpu_sort_orders_back_to_front() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let n = 5000;
    let mut cloud = SplatCloud::with_capacity(n, 0);
    for i in 0..n {
        // Scrambled depths along +Z, including negative ones.
        let z = ((i * 7919) % n) as f32 - 1000.0;
        cloud.positions.push([0.0, 0.0, z]);
        cloud.scales.push([0.0; 3]);
        cloud.rotations.push([1.0, 0.0, 0.0, 0.0]);
        cloud.opacities.push(0.0);
        cloud.sh_dc.push([0.0; 3]);
    }
    let renderer = SplatRenderer::new(&device, wgpu::TextureFormat::Rgba8Unorm);
    let mut splats = renderer.upload(&device, &queue, &cloud).unwrap();

    // Camera at the origin looking down +Z (glam's look_to wants a direction).
    let view = glam::camera::rh::view::look_to_mat4(Vec3::ZERO, Vec3::Z, Vec3::Y);
    let frame = FrameParams {
        view,
        proj: Mat4::IDENTITY,
        viewport_px: [100.0, 100.0],
        max_sh_degree: 0,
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
        mip_filter: false,
    };
    let mut encoder = device.create_command_encoder(&Default::default());
    renderer.prepare(&device, &queue, &mut encoder, &mut splats, &frame);
    queue.submit([encoder.finish()]);

    // All are in view (the identity projection is orthographic).
    let listed = read_u32s(&device, &queue, &splats.sort.len, 1)[0];
    assert_eq!(listed as usize, n, "not all listed");
    let order = read_u32s(&device, &queue, &splats.sort.values, n);
    // Looking down +Z, the view depth is z.
    let depths: Vec<f32> = order
        .iter()
        .map(|&i| cloud.positions[i as usize][2])
        .collect();
    assert!(depths.windows(2).all(|w| w[0] >= w[1]), "not back to front");
    let mut seen = order.clone();
    seen.sort_unstable();
    assert!(seen.iter().copied().eq(0..n as u32), "not a permutation");
}

/// In a perspective view, splats whose depths are a factor 1.001 apart,
/// over 0.5 to 200 units, still sort back to front with the keys fitted
/// into 16 bits.
#[test]
fn perspective_keys_keep_close_depths_apart() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let n = (400.0f32.ln() / 1.001f32.ln()) as usize;
    let mut cloud = SplatCloud::with_capacity(n, 0);
    for i in 0..n {
        // Scrambled, so index order isn't depth order.
        let step = (i * 7919) % n;
        let z = 0.5 * 1.001f32.powi(step as i32);
        cloud.positions.push([0.0, 0.0, z]);
        cloud.scales.push([-5.0; 3]);
        cloud.rotations.push([1.0, 0.0, 0.0, 0.0]);
        cloud.opacities.push(0.0);
        cloud.sh_dc.push([0.0; 3]);
    }
    let renderer = SplatRenderer::new(&device, wgpu::TextureFormat::Rgba8Unorm);
    let mut splats = renderer.upload(&device, &queue, &cloud).unwrap();
    let frame = FrameParams {
        view: glam::camera::rh::view::look_to_mat4(Vec3::ZERO, Vec3::Z, Vec3::Y),
        proj: glam::camera::rh::proj::directx::perspective(1.0, 1.0, 0.01, 1000.0),
        viewport_px: [100.0, 100.0],
        max_sh_degree: 0,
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
        mip_filter: false,
    };
    let mut encoder = device.create_command_encoder(&Default::default());
    renderer.prepare(&device, &queue, &mut encoder, &mut splats, &frame);
    queue.submit([encoder.finish()]);

    let listed = read_u32s(&device, &queue, &splats.sort.len, 1)[0];
    assert_eq!(listed as usize, n, "not all listed");
    let order = read_u32s(&device, &queue, &splats.sort.values, n);
    let depths: Vec<f32> = order
        .iter()
        .map(|&i| cloud.positions[i as usize][2])
        .collect();
    assert!(depths.windows(2).all(|w| w[0] > w[1]), "not back to front");
}

/// The grid's plane leaves the splats in one run back to front, whichever side
/// of it they're on, and the draw arguments cover it, whole and in chunks.
#[test]
fn a_grid_plane_keeps_the_depth_order() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let n = 5000;
    let mut cloud = SplatCloud::with_capacity(n, 0);
    for i in 0..n {
        // Scrambled depths along +Z, including negative ones.
        let z = ((i * 7919) % n) as f32 - 1000.0;
        cloud.positions.push([0.0, 0.0, z]);
        cloud.scales.push([0.0; 3]);
        cloud.rotations.push([1.0, 0.0, 0.0, 0.0]);
        cloud.opacities.push(0.0);
        cloud.sh_dc.push([0.0; 3]);
    }
    let renderer = SplatRenderer::new(&device, wgpu::TextureFormat::Rgba8Unorm);
    let mut splats = renderer.upload(&device, &queue, &cloud).unwrap();

    // Camera at the origin looking down +Z; the plane is z = 1500.5, its
    // normal facing away from the camera (`prepare` flips it).
    let view = glam::camera::rh::view::look_to_mat4(Vec3::ZERO, Vec3::Z, Vec3::Y);
    let plane = 1500.5;
    let frame = FrameParams {
        view,
        proj: Mat4::IDENTITY,
        viewport_px: [100.0, 100.0],
        max_sh_degree: 0,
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
        grid_plane: Some(Vec4::new(0.0, 0.0, 1.0, -plane)),
        colors: None,
        mip_filter: false,
    };
    let mut encoder = device.create_command_encoder(&Default::default());
    renderer.prepare(&device, &queue, &mut encoder, &mut splats, &frame);
    queue.submit([encoder.finish()]);

    let order = read_u32s(&device, &queue, &splats.sort.values, n);
    let depths: Vec<f32> = order
        .iter()
        .map(|&i| cloud.positions[i as usize][2])
        .collect();
    assert!(depths.windows(2).all(|w| w[0] >= w[1]), "not back to front");

    let words = (chunk_offset(DRAW_CHUNKS) / 4) as usize;
    let args = read_u32s(&device, &queue, &splats.draw_args, words);
    let count = n as u32;
    assert_eq!(args[..4], [3 * count, 1, 0, 0]);
    // The chunks follow each other, as near equal as can be.
    let mut next = 0;
    for k in 0..DRAW_CHUNKS {
        let at = (chunk_offset(k) / 4) as usize;
        let [vertices, instances, start, _] = <[u32; 4]>::try_from(&args[at..at + 4]).unwrap();
        assert_eq!((instances, start), (1, next), "chunk {k}");
        assert!(
            vertices / 3 >= count / DRAW_CHUNKS as u32
                && vertices / 3 <= count.div_ceil(DRAW_CHUNKS as u32),
            "chunk {k}: {vertices} vertices of {count} splats"
        );
        next += vertices;
    }
    assert_eq!(next, 3 * count);
}

/// Splats at the same depth are drawn in index order, whatever order the
/// GPU happened to shade them in, so they don't flicker between frames.
#[test]
fn equal_depths_keep_index_order() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    // Enough splats for many workgroups, every other one hidden (so the
    // list has gaps), all at one depth.
    let n = 100_000;
    let mut cloud = SplatCloud::with_capacity(n, 0);
    for i in 0..n {
        cloud.positions.push([(i % 300) as f32 * 0.001, 0.0, 5.0]);
        cloud.scales.push([0.0; 3]);
        cloud.rotations.push([1.0, 0.0, 0.0, 0.0]);
        cloud.opacities.push(0.0);
        cloud.sh_dc.push([0.0; 3]);
    }
    let renderer = SplatRenderer::new(&device, wgpu::TextureFormat::Rgba8Unorm);
    let mut splats = renderer.upload(&device, &queue, &cloud).unwrap();
    let mut state = vec![SplatState::default(); n];
    for s in state.iter_mut().step_by(2) {
        s.set(SplatState::HIDDEN, true);
    }
    splats.write_state(&queue, &state, &vec![0; n], &[0..n]);
    let view = glam::camera::rh::view::look_to_mat4(Vec3::ZERO, Vec3::Z, Vec3::Y);
    let mut frame = FrameParams {
        view,
        proj: Mat4::IDENTITY,
        viewport_px: [100.0, 100.0],
        max_sh_degree: 0,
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
        mip_filter: false,
    };
    for exposure in [1.0, 2.0] {
        // A different exposure makes it shade again.
        frame.exposure = exposure;
        let mut encoder = device.create_command_encoder(&Default::default());
        renderer.prepare(&device, &queue, &mut encoder, &mut splats, &frame);
        queue.submit([encoder.finish()]);
        let order = read_u32s(&device, &queue, &splats.sort.values, n / 2);
        let expected: Vec<u32> = (1..n as u32).step_by(2).collect();
        assert!(order == expected, "not in index order");
    }
}
