use glam::{Mat4, Vec3};
use gw_core::SplatCloud;
use gw_gpu::testing::device;

use super::*;
use crate::{FrameParams, GridFrame, LayerParams, SplatRenderer, UpAxis};

const SIZE: u32 = 64;
const SURFACE: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// The faint layers: how many, their opacity and color.
const LAYERS: usize = 25;
const OPACITY: f32 = 0.02;
const TOP: [f32; 3] = [0.6, 0.65, 0.7];
const BASE: [f32; 3] = [0.5; 3];

/// An opaque gray splat with many faint ones in front of it, all facing
/// the camera at the image's center.
fn layered() -> SplatCloud {
    let mut cloud = SplatCloud::with_capacity(LAYERS + 1, 0);
    let mut push = |z: f32, opacity: f32, color: [f32; 3]| {
        cloud.positions.push([0.0, 0.0, z]);
        cloud.scales.push([2.0f32.ln(); 3]);
        cloud.rotations.push([1.0, 0.0, 0.0, 0.0]);
        cloud.opacities.push((opacity / (1.0 - opacity)).ln());
        cloud
            .sh_dc
            .push(color.map(|c| (c - 0.5) / gw_core::encoding::SH_C0));
    };
    push(-12.0, 0.9999, BASE);
    for i in 0..LAYERS {
        push(-10.0 - i as f32 * 0.001, OPACITY, TOP);
    }
    cloud
}

/// The center pixel of [`layered`] blended in floats (0–255): the base
/// (its opacity capped at 0.99, as the shader does), then the layers.
fn blended_in_floats() -> [f32; 3] {
    let mut c = BASE.map(|b| b * 0.99);
    for _ in 0..LAYERS {
        c = std::array::from_fn(|k| TOP[k] * OPACITY + c[k] * (1.0 - OPACITY));
    }
    c.map(|v| v * 255.0)
}

/// How [`render`] draws the splats onto its 8-bit surface.
#[derive(Clone, Copy, PartialEq)]
enum Draw {
    /// Into the surface itself.
    Direct,
    /// Into a [`ViewportTarget`] that is then drawn onto it, in one pass.
    Target,
    /// As [`Draw::Target`], but chunked as the viewport draws them.
    Chunked,
}

/// The center pixel of [`layered`] on an 8-bit surface, drawn into it
/// directly or through a [`ViewportTarget`].
fn center(device: &wgpu::Device, queue: &wgpu::Queue, via_target: bool) -> [u8; 4] {
    let draw = if via_target {
        Draw::Target
    } else {
        Draw::Direct
    };
    render(device, queue, &layered(), draw)[(SIZE / 2 * SIZE + SIZE / 2) as usize]
}

/// `cloud` seen down -z from the origin on an 8-bit surface, drawn as
/// `draw` says: its pixels, row by row.
fn render(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    cloud: &SplatCloud,
    draw: Draw,
) -> Vec<[u8; 4]> {
    let via_target = draw != Draw::Direct;
    let format = if via_target {
        ViewportTarget::FORMAT
    } else {
        SURFACE
    };
    let renderer = SplatRenderer::new(device, format);
    let mut splats = renderer.upload(device, queue, cloud).unwrap();
    let frame = FrameParams {
        view: Mat4::IDENTITY,
        proj: glam::camera::rh::proj::directx::perspective(1.0, 1.0, 0.1, 100.0),
        viewport_px: [SIZE as f32; 2],
        max_sh_degree: 0,
        mip_filter: false,
        selection: None,
        selection_preview: None,
        tints: Default::default(),
        ghost_cut: None,
        tint_locked: false,
        layers: vec![LayerParams::default()],
        selection_transform: None,
        selection_lattice: None,
        selection_soft: None,
        pick: None,
        depth_range: None,
        recolor: None,
        tint_selected: false,
        selection_color: crate::DEFAULT_SELECTION_COLOR,
        only_selected: false,
        rings: false,
        mesh_occlusion: false,
        exposure: 1.0,
        relight: None,
        grid_plane: None,
        colors: None,
    };
    let mut target = ViewportTarget::new(device, SURFACE);
    let mut encoder = device.create_command_encoder(&Default::default());
    renderer.prepare(device, queue, &mut encoder, &mut splats, &frame);
    target.start(device, [SIZE; 2]);
    match draw {
        Draw::Direct => {}
        Draw::Target => renderer.paint(&mut target.pass(&mut encoder), &splats, None),
        Draw::Chunked => renderer.paint_chunked(&mut encoder, &mut target, &splats, None),
    }
    on_surface(device, queue, encoder, |pass| {
        if via_target {
            target.paint(pass);
        } else {
            renderer.paint(pass, &splats, None);
        }
    })
}

/// The pixels, row by row, of what `paint` draws onto a clear 8-bit surface,
/// after what `encoder` has.
fn on_surface(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    mut encoder: wgpu::CommandEncoder,
    paint: impl FnOnce(&mut wgpu::RenderPass<'_>),
) -> Vec<[u8; 4]> {
    let surface = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: SIZE,
            height: SIZE,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: SURFACE,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let surface_view = surface.create_view(&Default::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &surface_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    // Splats are blended under what's there: over
                    // transparent black, as over black.
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        paint(&mut pass);
    }
    // 64 px × 4 bytes: rows are already 256-byte aligned.
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(SIZE * SIZE * 4),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        surface.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(SIZE * 4),
                rows_per_image: None,
            },
        },
        surface.size(),
    );
    queue.submit([encoder.finish()]);
    readback.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let bytes = readback.get_mapped_range(..).unwrap().to_vec();
    bytemuck::cast_slice(&bytes).to_vec()
}

/// The chunked draw leaves out only what pixels already opaque hide:
/// a pile of splats of all opacities, in front of each other, comes out
/// as drawn in one pass.
#[test]
fn chunked_draw_matches_one_pass() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let mut seed = 1u32;
    let mut random = move || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 8) as f32 / (1u32 << 24) as f32
    };
    let n = 4000;
    let mut cloud = SplatCloud::with_capacity(n, 0);
    for _ in 0..n {
        let z = -6.0 - 6.0 * random();
        cloud
            .positions
            .push([6.0 * random() - 3.0, 6.0 * random() - 3.0, z]);
        cloud.scales.push([(0.1 + 0.4 * random()).ln(); 3]);
        cloud.rotations.push([1.0, 0.0, 0.0, 0.0]);
        let opacity = 0.02 + 0.97 * random();
        cloud.opacities.push((opacity / (1.0 - opacity)).ln());
        let color = [random(), random(), random()];
        cloud
            .sh_dc
            .push(color.map(|c| (c - 0.5) / gw_core::encoding::SH_C0));
    }
    let whole = render(&device, &queue, &cloud, Draw::Target);
    let chunked = render(&device, &queue, &cloud, Draw::Chunked);
    // Most pixels are opaque, so the chunks after the first leave them out.
    let opaque = whole.iter().filter(|p| p[3] == 255).count();
    assert!(
        opaque > whole.len() / 2,
        "{opaque} of {} opaque",
        whole.len()
    );
    for (i, (a, b)) in whole.iter().zip(&chunked).enumerate() {
        let off = (0..4).map(|k| a[k].abs_diff(b[k])).max().unwrap();
        assert!(off <= 1, "pixel {i}: {a:?} in one pass, {b:?} chunked");
    }
}

#[test]
fn faint_layers_add_up_as_in_floats() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let expected = blended_in_floats();
    let error = |pixel: [u8; 4]| {
        (0..3)
            .map(|k| (f32::from(pixel[k]) - expected[k]).abs())
            .fold(0.0, f32::max)
    };
    // Each layer changes the pixel by under half a step of 8 bits, so
    // blended straight into them, the layers barely show. By how much
    // depends on how the GPU rounds 8-bit blends (AMD's RADV: 9 steps
    // short in red, of the 11 the layers add), so this asks for half.
    let direct = center(&device, &queue, false);
    assert!(error(direct) > 5.0, "{direct:?} vs {expected:?}");
    // 16-bit floats aren't exact either: WARP's blends lose a little
    // each, so these come out up to 2 steps low there.
    let via_target = center(&device, &queue, true);
    assert!(error(via_target) < 3.0, "{via_target:?} vs {expected:?}");
}

/// A target of another size frees the one before it at once, rather than
/// when its last handle goes: the browser holds on to handles for a while.
#[test]
fn a_resized_target_frees_the_old_one() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    // Whether a pass drawing into `view` can be submitted.
    let usable = |view: &wgpu::TextureView| {
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: Default::default(),
            })],
            ..Default::default()
        });
        queue.submit([encoder.finish()]);
        pollster::block_on(scope.pop()).is_none()
    };
    let view = |target: &ViewportTarget| target.target.as_ref().unwrap().view.clone();

    let mut target = ViewportTarget::new(&device, SURFACE);
    target.start(&device, [SIZE; 2]);
    let first = view(&target);
    target.start(&device, [SIZE; 2]);
    assert!(usable(&first), "the same size keeps it");
    target.start(&device, [SIZE * 2; 2]);
    assert!(!usable(&first), "another size frees it");
    assert!(usable(&view(&target)));
}

/// A splat of radius 0.4 for [`on_ground`]: its center, opacity and gray level.
type Ball = (Vec3, f32, f32);

/// `balls` seen from above the ground at an angle, drawn as the viewport draws
/// them, with the grid or without.
fn on_ground(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    balls: &[Ball],
    with_grid: bool,
) -> Vec<[u8; 4]> {
    let mut cloud = SplatCloud::with_capacity(balls.len(), 0);
    for &(center, opacity, gray) in balls {
        cloud.positions.push(center.to_array());
        cloud.scales.push([0.2f32.ln(); 3]);
        cloud.rotations.push([1.0, 0.0, 0.0, 0.0]);
        cloud.opacities.push((opacity / (1.0 - opacity)).ln());
        cloud
            .sh_dc
            .push([(gray - 0.5) / gw_core::encoding::SH_C0; 3]);
    }
    let renderer = SplatRenderer::new(device, ViewportTarget::FORMAT);
    let scene = SceneRenderer::new(device, queue, ViewportTarget::FORMAT);
    let grid = GridRenderer::new(device, ViewportTarget::FORMAT, renderer.occluder_layout());
    let view = glam::camera::rh::view::look_at_mat4(Vec3::new(0.3, 2.0, 4.0), Vec3::ZERO, Vec3::Y);
    let proj = glam::camera::rh::proj::directx::perspective(0.6, 1.0, 0.1, 100.0);
    let grid_frame = GridFrame {
        view,
        proj,
        up: UpAxis::PosY,
        mesh_occlusion: false,
        focus: None,
    };
    grid.prepare(queue, &grid_frame);
    let frame = FrameParams {
        view,
        proj,
        viewport_px: [SIZE as f32; 2],
        grid_plane: with_grid.then(|| grid_frame.plane()),
        ..FrameParams::still(vec![LayerParams::default()], 0, false, false)
    };
    let mut splats = renderer.upload(device, queue, &cloud).unwrap();
    let mut encoder = device.create_command_encoder(&Default::default());
    renderer.prepare(device, queue, &mut encoder, &mut splats, &frame);
    let mut target = ViewportTarget::new(device, SURFACE);
    target.start(device, [SIZE; 2]);
    let draw = ViewportDraw {
        renderer: &renderer,
        splats: (!splats.is_empty()).then_some(&splats),
        scene: &scene,
        grid: with_grid.then_some(&grid),
    };
    draw.paint(&mut encoder, &mut target);
    on_surface(device, queue, encoder, |pass| target.paint(pass))
}

/// The most two pixels' channels differ.
fn difference(a: [u8; 4], b: [u8; 4]) -> u8 {
    (0..4).map(|k| a[k].abs_diff(b[k])).max().unwrap()
}

/// Showing the grid changes the pixels its lines are on and no others, though
/// splats centered on either side of the ground overlap: here a dark one just
/// below it, in front of a light one just above.
#[test]
fn the_grid_leaves_splats_in_depth_order() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let balls = [
        (Vec3::new(0.0, -0.05, 0.4), 0.9, 0.1),
        (Vec3::new(0.0, 0.05, 0.0), 0.9, 0.9),
    ];
    let lines = on_ground(&device, &queue, &[], true);
    let without = on_ground(&device, &queue, &balls, false);
    let with = on_ground(&device, &queue, &balls, true);
    let covered = |i: usize| without[i][3] > 100;
    let mut beside = 0;
    for i in (0..lines.len()).filter(|&i| lines[i][3] == 0) {
        let off = difference(without[i], with[i]);
        assert!(off <= 1, "pixel {i}: {:?} became {:?}", without[i], with[i]);
        beside += usize::from(covered(i));
    }
    assert!(beside > 50, "only {beside} splat pixels beside the lines");
}

/// Splats in front of the ground cover the grid, those beyond it don't.
#[test]
fn splats_in_front_of_the_ground_cover_the_grid() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let lines = on_ground(&device, &queue, &[], true);
    // The most the grid changes a pixel its lines are on, where three splats
    // at `height` over each other let nothing through.
    let shows = |height: f32| {
        let balls = [(Vec3::new(0.0, height, 0.0), 0.99, 0.1); 3];
        let without = on_ground(&device, &queue, &balls, false);
        let with = on_ground(&device, &queue, &balls, true);
        (0..lines.len())
            .filter(|&i| lines[i][3] > 60 && without[i][3] >= 254)
            .map(|i| difference(without[i], with[i]))
            .max()
            .expect("lines behind the splats")
    };
    assert!(shows(0.1) <= 1, "covered by what's in front");
    assert!(shows(-0.1) > 30, "over what's beyond");
}
