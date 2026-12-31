use glam::{DQuat, DVec2, DVec3, Mat4, Quat, Vec3};
use gw_core::capture::depth::{self, RenderCamera, ViewRender};
use gw_core::capture::{Capture, Distortion, Lens, LensModel, Pose, View};
use gw_core::transform::Trs;
use gw_core::{SplatCloud, SplatState};
use gw_gpu::testing::device;

use super::*;
use crate::LayerParams;

/// Steps `job` until every view is in; the views in the cameras' order.
fn run(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    renderer: &SplatRenderer,
    splats: &mut GpuSplats,
    frame: &FrameParams,
    mut job: ViewRenders,
) -> Vec<ViewImage> {
    let mut images = Vec::new();
    loop {
        let done = job.step(device, queue, renderer, splats, frame);
        images.extend(job.take_finished());
        if done {
            break;
        }
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    }
    images.sort_by_key(|(i, _)| *i);
    images.into_iter().map(|(_, image)| image).collect()
}

fn depth_of(image: ViewImage) -> ViewDepth {
    image.into_depth().expect("a depth view")
}

/// An opaque red wall 2 units along +X, much wider than it is far.
fn red_wall() -> SplatCloud {
    let mut wall = SplatCloud::with_capacity(0, 0);
    for i in 0..=60 {
        for j in 0..=60 {
            let (y, z) = (i as f32 * 0.2 - 6.0, j as f32 * 0.2 - 6.0);
            wall.positions.push([2.0, y, z]);
            wall.scales.push([0.01f32.ln(), 0.2f32.ln(), 0.2f32.ln()]);
            wall.rotations.push([1.0, 0.0, 0.0, 0.0]);
            wall.opacities.push(8.0);
            // 0.5 + C0 × dc = (1, 0, 0).
            let c = 0.5 / gw_core::encoding::SH_C0;
            wall.sh_dc.push([c, -c, -c]);
        }
    }
    wall
}

#[test]
fn color_views_see_the_wall_they_face_in_linear_color() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let wall = red_wall();
    for format in [
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureFormat::Bgra8UnormSrgb,
        crate::ViewportTarget::FORMAT,
    ] {
        let renderer = SplatRenderer::new(&device, format);
        let mut splats = renderer.upload(&device, &queue, &wall).unwrap();
        let n = wall.len();
        splats.write_state(
            &queue,
            &vec![SplatState::default(); n],
            &vec![0; n],
            &[0..n],
        );
        // Toward the wall and away from it, of two sizes (one not a
        // whole row of texels wide).
        let cameras = vec![
            ViewCamera::look_to(Vec3::ZERO, Vec3::X, Vec3::Y, 1.5, 64, 48),
            ViewCamera::look_to(Vec3::ZERO, Vec3::NEG_X, Vec3::Y, 1.5, 70, 30),
        ];
        let job = ViewRenders::new(&device, &renderer, cameras, ViewOutput::Color, 1).unwrap();
        let views: Vec<ColorView> = run(&device, &queue, &renderer, &mut splats, &frame(), job)
            .into_iter()
            .map(|v| v.into_color().unwrap())
            .collect();
        assert_eq!([views[0].width, views[0].height], [64, 48]);
        assert_eq!([views[1].width, views[1].height], [70, 30]);
        let [r, g, b, a] = views[0].pixel(32, 24);
        assert!(
            (r - 1.0).abs() < 0.05 && g < 0.02 && b < 0.02 && a > 0.98,
            "{format:?}: {:?}",
            views[0].pixel(32, 24)
        );
        assert!(views[1].pixels.iter().all(|p| p[3] == 0.0), "{format:?}");
    }
}

#[test]
fn views_too_large_or_empty_are_refused() {
    let Some((device, _queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let renderer = SplatRenderer::new(&device, wgpu::TextureFormat::Rgba8Unorm);
    let largest = device.limits().max_texture_dimension_2d;
    for size in [[0, 10], [largest + 1, 10]] {
        let camera = ViewCamera::look_to(Vec3::ZERO, Vec3::X, Vec3::Y, 1.0, size[0], size[1]);
        let job = ViewRenders::new(&device, &renderer, vec![camera], ViewOutput::Depth, 1);
        assert!(job.is_err(), "{size:?}");
    }
    let renderer = SplatRenderer::new(&device, wgpu::TextureFormat::Rgb10a2Unorm);
    let camera = ViewCamera::look_to(Vec3::ZERO, Vec3::X, Vec3::Y, 1.0, 8, 8);
    assert!(ViewRenders::new(&device, &renderer, vec![camera], ViewOutput::Color, 1).is_err());
}

/// An opaque wall of flat splats: the plane z = 5 (layer space) over
/// x, y in −4..4, except a square hole at x, y in 1..2.
fn wall() -> SplatCloud {
    let mut cloud = SplatCloud::with_capacity(0, 0);
    let step = 0.05;
    for i in 0..=160 {
        for j in 0..=160 {
            let (x, y) = (i as f32 * step - 4.0, j as f32 * step - 4.0);
            if (1.0..2.0).contains(&x) && (1.0..2.0).contains(&y) {
                continue;
            }
            cloud.positions.push([x, y, 5.0]);
            cloud.scales.push([step.ln(), step.ln(), 0.002f32.ln()]);
            cloud.rotations.push([1.0, 0.0, 0.0, 0.0]);
            cloud.opacities.push(8.0);
            cloud.sh_dc.push([0.0; 3]);
        }
    }
    cloud
}

/// The scene as shown: the red wall where it's seen, and where it
/// isn't, the background's gradient, or nothing where that's left out.
#[test]
fn shown_views_draw_the_scene_over_its_background() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let wall = red_wall();
    let renderer = SplatRenderer::new(&device, ViewportTarget::FORMAT);
    let mut splats = renderer.upload(&device, &queue, &wall).unwrap();
    let n = wall.len();
    splats.write_state(
        &queue,
        &vec![SplatState::default(); n],
        &vec![0; n],
        &[0..n],
    );
    let mut scene = SceneRenderer::new(&device, &queue, ViewportTarget::FORMAT);
    let scene_frame = SceneFrame {
        view: Mat4::IDENTITY,
        proj: Mat4::IDENTITY,
        viewport_px: [1.0; 2],
        draws: Vec::new(),
        lighting: crate::Lighting {
            background_color: [0.2; 3],
            background_top: [0.6; 3],
            ..Default::default()
        },
        pick: None,
        highlights: Vec::new(),
        selection_color: crate::DEFAULT_SELECTION_COLOR,
        depth_range: None,
        geometry: Default::default(),
        interacting: false,
    };
    let cameras = vec![
        ViewCamera::look_to(Vec3::ZERO, Vec3::X, Vec3::Y, 1.5, 64, 48),
        ViewCamera::look_to(Vec3::ZERO, Vec3::NEG_X, Vec3::Y, 1.5, 70, 30),
    ];
    for transparent in [false, true] {
        let output = ViewOutput::Shown { transparent };
        let mut job = ViewRenders::new(&device, &renderer, cameras.clone(), output, 2).unwrap();
        let mut views = Vec::new();
        loop {
            let shown = ShownScene {
                renderer: &renderer,
                splats: Some(&mut splats),
                scene: &mut scene,
                frame: &frame(),
                scene_frame: &scene_frame,
            };
            let done = job.step_shown(&device, &queue, shown);
            views.extend(job.take_finished());
            if done {
                break;
            }
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        }
        views.sort_by_key(|(i, _)| *i);
        let views: Vec<ShownView> = views
            .into_iter()
            .map(|(_, v)| v.into_shown().unwrap())
            .collect();
        assert_eq!([views[0].width, views[0].height], [64, 48]);
        assert_eq!([views[1].width, views[1].height], [70, 30]);
        let [r, g, b, a] = views[0].pixel(32, 24);
        assert!(r > 250 && g < 5 && b < 5 && a > 250, "{:?}", [r, g, b, a]);
        let (top, bottom) = (views[1].pixel(35, 0), views[1].pixel(35, 29));
        if transparent {
            assert!(views[1].pixels.iter().all(|p| p[3] == 0));
        } else {
            // At the rows' middles: 0.6 + (0.2 − 0.6) × 0.5/30, and
            // 0.6 + (0.2 − 0.6) × 29.5/30.
            assert!(top[0].abs_diff(151) <= 1 && top[3] == 255, "{top:?}");
            assert!(
                bottom[0].abs_diff(53) <= 1 && bottom[3] == 255,
                "{bottom:?}"
            );
        }
    }
}

fn frame() -> FrameParams {
    FrameParams {
        view: Mat4::IDENTITY,
        proj: Mat4::IDENTITY,
        viewport_px: [1.0; 2],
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
    }
}

/// A view from the layer origin, turned a little about y, looking
/// along +z at the wall.
fn capture(lens: Lens) -> (Capture, View) {
    let view = View {
        name: "v.jpg".into(),
        lens: 0,
        pose: Pose {
            rotation: DQuat::from_rotation_y(0.1),
            translation: DVec3::new(0.2, -0.1, 0.3),
        },
        observed: Vec::new(),
        depth: None,
        normal: None,
        anchor: None,
    };
    let capture = Capture {
        lenses: vec![lens],
        views: vec![view.clone()],
        ..Default::default()
    };
    (capture, view)
}

#[test]
fn views_see_the_wall_at_its_depth_and_its_hole_where_it_is() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let cloud = wall();
    // The layer is moved and scaled in the world; maps stay in layer
    // units.
    let trs = Trs {
        translation: Vec3::new(3.0, 1.0, -2.0),
        rotation: Quat::from_rotation_z(0.7),
        scale: Vec3::splat(2.0),
    };
    let mut frame = frame();
    frame.layers = vec![LayerParams {
        model: trs.matrix(),
        ..Default::default()
    }];
    let renderer = SplatRenderer::new(&device, wgpu::TextureFormat::Rgba8Unorm);
    let mut splats = renderer.upload(&device, &queue, &cloud).unwrap();
    let n = cloud.len();
    splats.write_state(
        &queue,
        &vec![SplatState::default(); n],
        &vec![0; n],
        &[0..n],
    );

    let pinhole = Lens::pinhole(800, 600, DVec2::new(700.0, 700.0), DVec2::new(430.0, 280.0));
    let opencv = Lens::new(
        LensModel::OpenCv,
        800,
        600,
        DVec2::new(700.0, 700.0),
        DVec2::new(430.0, 280.0),
        Distortion {
            radial: [-0.15, 0.03, 0.0],
            tangential: [0.001, -0.0005],
            ..Default::default()
        },
    );
    let mut formats = vec![wgpu::TextureFormat::Rgba16Float];
    if device
        .features()
        .contains(wgpu::Features::FLOAT32_BLENDABLE)
    {
        formats.push(wgpu::TextureFormat::Rg32Float);
    }
    let cases = formats
        .iter()
        .flat_map(|&f| [(f, pinhole.clone()), (f, opencv.clone())]);
    for (format, lens) in cases {
        // Half floats round each blend, and GPUs round them differently:
        // AMD's RADV comes out up to 0.35 % off across the wall.
        let tolerance = if format == wgpu::TextureFormat::Rgba16Float {
            0.005
        } else {
            0.003
        };
        let (capture, view) = capture(lens.clone());
        let render: ViewRender = depth::view_render(&capture, &view, 200);
        let job = ViewRenders::with_format(
            &device,
            &renderer,
            vec![render.camera.view_camera(trs.matrix())],
            ViewOutput::Depth,
            2,
            format,
        )
        .unwrap();
        let rendered = run(&device, &queue, &renderer, &mut splats, &frame, job);
        let map = render.finish(depth_of(rendered.into_iter().next().unwrap()));
        let (mut checked, mut holes) = (0, 0);
        // Every third pixel, away from the edges.
        let every_third = |n: u32| (2..n - 2).step_by(3);
        let pixels =
            every_third(map.height).flat_map(|y| every_third(map.width).map(move |x| (x, y)));
        for (x, y) in pixels {
            let pixel = DVec2::new(x as f64 + 0.5, y as f64 + 0.5);
            // Where the pixel's ray meets the wall's plane.
            let ray = render.lens.ray(pixel).unwrap();
            let o = view.pose.center();
            let dir = view.pose.to_world_direction(ray);
            let t = (5.0 - o.z) / dir.z;
            let hit = o + dir * t;
            let z = view.pose.to_camera(hit).z as f32;
            // Well inside the wall or well inside the hole: the
            // edge splats reach 2√2 σ ≈ 0.14 past their centers.
            let inside = |lo: f64, hi: f64, m: f64| {
                (lo + m..hi - m).contains(&hit.x) && (lo + m..hi - m).contains(&hit.y)
            };
            if inside(1.0, 2.0, 0.2) {
                holes += 1;
                assert!(
                    map.alpha[(y * map.width + x) as usize] < 0.1,
                    "hole at {x}, {y}"
                );
            } else if inside(-4.0, 4.0, 0.3) && !inside(1.0, 2.0, -0.3) {
                checked += 1;
                let got = map.solid(x, y).unwrap_or_else(|| {
                    panic!("{format:?} {:?}: no surface at {x}, {y}", lens.model)
                });
                assert!(
                    (got - z).abs() < tolerance * z,
                    "{format:?} {:?} at {x}, {y}: {got} vs {z}",
                    lens.model
                );
            }
        }
        assert!(checked > 500 && holes > 10, "{checked} {holes}");
    }
}

/// `GAUSSWERK_TEST_SPLATS=<splats trained from it> GAUSSWERK_TEST_CAPTURE=<COLMAP
/// dataset> [GAUSSWERK_TEST_VIEWS=48] [GAUSSWERK_TEST_SIZE=256]
/// [GAUSSWERK_TEST_SHOTS=<dir>] cargo test --release -p gw-render --
/// --ignored --nocapture real_view_depth` renders the splats' depth from
/// evenly picked views and compares it with the depth priors; the shots
/// are, side by side, splat depth, prior depth (same gray scale) and
/// where they differ by over 5 % (red: prior nearer, blue: further).
#[test]
#[ignore = "needs GAUSSWERK_TEST_SPLATS and GAUSSWERK_TEST_CAPTURE"]
fn real_view_depth() {
    let (Ok(splats_path), Ok(capture_path)) = (
        std::env::var("GAUSSWERK_TEST_SPLATS"),
        std::env::var("GAUSSWERK_TEST_CAPTURE"),
    ) else {
        panic!("set GAUSSWERK_TEST_SPLATS and GAUSSWERK_TEST_CAPTURE");
    };
    let env = |name: &str, default: usize| {
        std::env::var(name)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(default)
    };
    let (count, size) = (
        env("GAUSSWERK_TEST_VIEWS", 48),
        env("GAUSSWERK_TEST_SIZE", 256),
    );
    let shots = std::env::var_os("GAUSSWERK_TEST_SHOTS").map(std::path::PathBuf::from);
    let Some((device, queue)) = device() else {
        panic!("no GPU adapter");
    };
    let start = std::time::Instant::now();
    let data = std::fs::read(&splats_path).unwrap();
    let cloud = match gw_io::read_file(&splats_path, &data, &|_| None).unwrap() {
        gw_io::Content::Splats(s) => s.cloud,
        _ => panic!("not a splat file"),
    };
    drop(data);
    let progress = gw_core::progress::Progress::default();
    let capture = gw_io::capture::read_capture(capture_path.as_ref(), progress.span(0.0, 1.0))
        .unwrap()
        .0;
    eprintln!(
        "{} splats, {} views, read in {:.1?}; alignment {:?}",
        cloud.len(),
        capture.views.len(),
        start.elapsed(),
        capture.alignment(&cloud.positions.to_vec())
    );
    let renderer = SplatRenderer::new(&device, wgpu::TextureFormat::Rgba8Unorm);
    let mut splats = renderer.upload(&device, &queue, &cloud).unwrap();
    let n = cloud.len();
    splats.write_state(
        &queue,
        &vec![SplatState::default(); n],
        &vec![0; n],
        &[0..n],
    );
    drop(cloud);

    let pool: Vec<usize> = (0..capture.views.len())
        .filter(|&i| capture.views[i].anchor.is_some())
        .collect();
    let count = count.min(pool.len());
    let views: Vec<usize> = (0..count).map(|k| pool[k * pool.len() / count]).collect();
    let renders: Vec<ViewRender> = views
        .iter()
        .map(|&v| depth::view_render(&capture, &capture.views[v], size as u32))
        .collect();
    let cameras = renders
        .iter()
        .map(|r| r.camera.view_camera(Mat4::IDENTITY))
        .collect();
    let start = std::time::Instant::now();
    let job = ViewRenders::new(&device, &renderer, cameras, ViewOutput::Depth, 4).unwrap();
    let maps: Vec<ViewDepth> = run(&device, &queue, &renderer, &mut splats, &frame(), job)
        .into_iter()
        .map(depth_of)
        .collect();
    let elapsed = start.elapsed();
    eprintln!(
        "rendered {count} views at {size} px in {elapsed:.1?} ({:.1?} per view)",
        elapsed / count.max(1) as u32
    );

    let mut comparisons = Vec::new();
    for ((map, render), &v) in maps.into_iter().zip(&renders).zip(&views) {
        let view = &capture.views[v];
        let map = render.finish(map);
        let prior = gw_io::capture::prior_depth(&capture, view, &render.lens)
            .unwrap()
            .unwrap();
        let c = depth::compare(&map, &prior);
        eprintln!(
            "{:>24}: surface {:>3.0} %, compared {:>6}, within 5 % {:>3.0} %, median {:.1} %",
            view.name,
            c.solid as f32 / c.pixels as f32 * 100.0,
            c.compared,
            c.within as f32 / c.compared.max(1) as f32 * 100.0,
            c.median * 100.0
        );
        comparisons.push(c);
        if let Some(dir) = &shots {
            save_comparison(dir, &view.name, &map, &prior);
        }
    }
    let s = depth::summarize(&comparisons);
    eprintln!("{s:?}");
}

/// Splat depth | prior depth | where they disagree, as a PNG.
fn save_comparison(dir: &std::path::Path, name: &str, map: &ViewDepth, prior: &[f32]) {
    let (w, h) = (map.width, map.height);
    let mut depths: Vec<f32> = (0..(w * h) as usize).filter_map(|i| map.depth(i)).collect();
    if depths.is_empty() {
        return;
    }
    depths.sort_by(f32::total_cmp);
    let lo = depths[depths.len() / 50];
    let hi = depths[depths.len() * 49 / 50].max(lo + 1e-6);
    let gray = |d: f32| (255.0 * (1.0 - ((d - lo) / (hi - lo)).clamp(0.0, 1.0))) as u8;
    let mut image = image::RgbImage::new(w * 3, h);
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) as usize;
            let solid = map.solid(x, y);
            let splat = map.depth(i).map_or([40, 0, 40], |d| {
                let g = (f32::from(gray(d)) * map.alpha[i].min(1.0)) as u8;
                [g; 3]
            });
            let p = prior[i];
            let prior_px = if p.is_finite() {
                [gray(p); 3]
            } else {
                [40, 0, 40]
            };
            let diff = match solid {
                Some(d) if p.is_finite() => {
                    let e = (p - d) / d;
                    if e < -0.05 {
                        [255, 60, 40]
                    } else if e > 0.05 {
                        [40, 90, 255]
                    } else {
                        [gray(d) / 2; 3]
                    }
                }
                _ => [0, 0, 0],
            };
            image.put_pixel(x, y, image::Rgb(splat));
            image.put_pixel(x + w, y, image::Rgb(prior_px));
            image.put_pixel(x + 2 * w, y, image::Rgb(diff));
        }
    }
    std::fs::create_dir_all(dir).unwrap();
    let stem = name.replace(['/', '\\'], "_");
    image.save(dir.join(format!("depth_{stem}.png"))).unwrap();
}

/// Meshes a real scene with and without its capture's views and compares
/// both with a reference mesh (e.g. photogrammetry from the same photos):
/// `GAUSSWERK_TEST_PROJECT=<.gwproj> [GAUSSWERK_TEST_LAYER=house]` (or
/// `GAUSSWERK_TEST_SPLATS=<file>`) `GAUSSWERK_TEST_CAPTURE=<dataset>
/// [GAUSSWERK_TEST_REFERENCE=<mesh>] [GAUSSWERK_TEST_CELLS=512]
/// [GAUSSWERK_TEST_OUT=<dir>] cargo test --release -p gw-render --
/// --ignored --nocapture real_mesh_with_views`. Distances are from each
/// mesh's vertices to the nearest reference vertex, and back (reference
/// vertices within the mesh's bounds), cut off at 0.5 scene units.
#[test]
#[ignore = "needs GAUSSWERK_TEST_PROJECT or _SPLATS, and GAUSSWERK_TEST_CAPTURE"]
#[expect(
    clippy::too_many_lines,
    reason = "a real-scene test, its steps in order"
)]
fn real_mesh_with_views() {
    use gw_core::Document;
    use gw_core::capture::depth::{ViewMap, ViewMaps};
    use gw_core::progress::Progress;
    use gw_op_meshing::{Cells, EmptySpace, MeshSettings, MeshSource, SplatMesh};

    let var = |name: &str| std::env::var(name).ok();
    let capture_path = var("GAUSSWERK_TEST_CAPTURE").expect("set GAUSSWERK_TEST_CAPTURE");
    let cells: usize = var("GAUSSWERK_TEST_CELLS").map_or(512, |v| v.parse().unwrap());
    let Some((device, queue)) = device() else {
        panic!("no GPU adapter");
    };
    let start = std::time::Instant::now();
    let (mut doc, layer) = if let Some(path) = var("GAUSSWERK_TEST_PROJECT") {
        let data = std::fs::read(&path).unwrap();
        let project = gw_io::project::read_project(std::io::Cursor::new(&data)).unwrap();
        let mut doc = project.document;
        let name = var("GAUSSWERK_TEST_LAYER").unwrap_or_else(|| "house".into());
        let layer = doc
            .layers()
            .iter()
            .position(|l| l.name == name && !l.removed)
            .unwrap_or_else(|| panic!("no layer {name}"));
        for i in 0..doc.layers().len() {
            doc.layer_mut(i).visible = i == layer;
        }
        (doc, layer)
    } else {
        let path = var("GAUSSWERK_TEST_SPLATS").expect("set _PROJECT or _SPLATS");
        let data = std::fs::read(&path).unwrap();
        let cloud = match gw_io::read_file(&path, &data, &|_| None).unwrap() {
            gw_io::Content::Splats(s) => s.cloud,
            _ => panic!("not a splat file"),
        };
        (Document::new(cloud, "splats"), 0)
    };
    let progress = Progress::default();
    let capture = gw_io::capture::read_capture(capture_path.as_ref(), progress.span(0.0, 1.0))
        .unwrap()
        .0;
    let centers = gw_core::capture::layer_centers(&doc, layer, 4_000_000);
    eprintln!(
        "layer {:?}: {} splats; capture {} views, alignment {:?}; read in {:.1?}",
        doc.layers()[layer].name,
        doc.layer_of()
            .iter()
            .filter(|&&l| l as usize == layer)
            .count(),
        capture.views.len(),
        capture.alignment(&centers),
        start.elapsed()
    );
    drop(centers);
    doc.layer_mut(layer).capture = Some(gw_core::capture::CaptureRef::new(capture));
    let capture = doc.layers()[layer].capture.clone().unwrap();

    let settings = MeshSettings {
        cells: Cells::Count(cells),
        ..MeshSettings::default()
    };
    let mut source = MeshSource::gather(&doc).unwrap();
    let cell = source.cell(&settings).unwrap();
    let mesh = |source: &MeshSource| -> (SplatMesh, std::time::Duration) {
        let start = std::time::Instant::now();
        let m = source
            .mesh(
                &settings,
                EmptySpace::Outside,
                Progress::default().span(0.0, 1.0),
            )
            .unwrap()
            .unwrap();
        (m, start.elapsed())
    };
    let (plain, plain_time) = mesh(&source);
    eprintln!(
        "opacity field: {} triangles in {plain_time:.1?} (cell {cell:.4})",
        plain.indices.len() / 3
    );

    // The views, as the app renders them for meshing.
    let start = std::time::Instant::now();
    let renderer = SplatRenderer::new(&device, wgpu::TextureFormat::Rgba8Unorm);
    let mut splats = renderer.upload(&device, &queue, doc.splats()).unwrap();
    let n = doc.splats().len();
    splats.write_state(&queue, doc.states(), doc.layer_of(), &[0..n]);
    // No Mip filter, as the app renders views for meshing.
    let mut frame = frame();
    frame.layers = doc
        .layers()
        .iter()
        .map(|l| LayerParams {
            model: l.transform.matrix(),
            visible: l.is_shown(),
            crop: l.crop.clone(),
            ..Default::default()
        })
        .collect();
    let world_from_layer = doc.layers()[layer].transform.matrix();
    let scale = doc.layers()[layer].transform.scale.abs().element_sum() / 3.0;
    let sizes = depth::map_sizes(&capture, cell / scale);
    let renders: Vec<ViewRender> = capture
        .views
        .iter()
        .zip(&sizes)
        .map(|(v, &s)| depth::view_render(&capture, v, s))
        .collect();
    let cameras = renders
        .iter()
        .map(|r| r.camera.view_camera(world_from_layer))
        .collect();
    let mut job = ViewRenders::new(&device, &renderer, cameras, ViewOutput::Depth, 8).unwrap();
    let mut maps: Vec<Option<ViewMap>> = vec![None; renders.len()];
    loop {
        let done = job.step(&device, &queue, &renderer, &mut splats, &frame);
        for (i, rendered) in job.take_finished() {
            let rendered = depth_of(rendered);
            maps[i] = Some(ViewMap::new(&renders[i], capture.views[i].pose, rendered));
        }
        if done {
            break;
        }
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    }
    drop(splats);
    assert!(maps.iter().all(Option::is_some), "every view rendered");
    let maps = ViewMaps {
        world_from_layer,
        views: maps.into_iter().flatten().collect(),
        priors_dropped: 0,
        normals_dropped: 0,
        view_indices: Vec::new(),
    };
    let pixels: usize = maps.views.iter().map(|m| m.depth.len()).sum();
    let solid: usize = maps.views.iter().map(|m| m.solid_pixels()).sum();
    let mut sorted = sizes.clone();
    sorted.sort_unstable();
    eprintln!(
        "rendered {} views ({} px median side, {pixels} px, {solid} surface) in {:.1?}",
        maps.views.len(),
        sorted[sorted.len() / 2],
        start.elapsed()
    );
    source.views = Some(maps);
    let (seen, seen_time) = mesh(&source);
    eprintln!(
        "with views: {} triangles in {seen_time:.1?}, {} floater cells carved",
        seen.indices.len() / 3,
        seen.floaters
    );

    // And with the depth priors where the splats are thin.
    let mut maps: Vec<Option<ViewMap>> = source
        .views
        .take()
        .unwrap()
        .views
        .into_iter()
        .map(Some)
        .collect();
    let start = std::time::Instant::now();
    let kinds = |depth, normals| gw_io::capture::PriorKinds { depth, normals };
    let dropped = gw_io::capture::add_priors(
        &capture,
        &mut maps,
        kinds(true, false),
        Progress::default().span(0.0, 1.0),
    )
    .unwrap()
    .depth;
    let maps = ViewMaps {
        world_from_layer,
        views: maps.into_iter().flatten().collect(),
        priors_dropped: dropped,
        normals_dropped: 0,
        view_indices: Vec::new(),
    };
    let prior_pixels: usize = maps.views.iter().map(|m| m.prior.len()).sum();
    let mut errors: Vec<f32> = maps
        .views
        .iter()
        .filter(|m| !m.prior.is_empty())
        .map(|m| m.prior_error)
        .collect();
    errors.sort_by(f32::total_cmp);
    eprintln!(
        "priors: {prior_pixels} px from {} views ({dropped} dropped), refit error median \
         {:.2} %, 90th percentile {:.2} %, in {:.1?}",
        errors.len(),
        100.0 * errors.get(errors.len() / 2).copied().unwrap_or(0.0),
        100.0 * errors.get(errors.len() * 9 / 10).copied().unwrap_or(0.0),
        start.elapsed()
    );
    source.views = Some(maps);
    let (prior, prior_time) = mesh(&source);
    eprintln!(
        "with views and priors: {} triangles in {prior_time:.1?}, {} floater cells carved",
        prior.indices.len() / 3,
        prior.floaters
    );

    // And with the normal priors too.
    let mut views = source.views.take().unwrap();
    let mut maps: Vec<Option<ViewMap>> = views.views.drain(..).map(Some).collect();
    let start = std::time::Instant::now();
    views.normals_dropped = gw_io::capture::add_priors(
        &capture,
        &mut maps,
        kinds(false, true),
        Progress::default().span(0.0, 1.0),
    )
    .unwrap()
    .normals;
    views.views = maps.into_iter().flatten().collect();
    let with_normals = views.views.iter().filter(|m| !m.normals.is_empty()).count();
    eprintln!(
        "normal priors: {with_normals} views ({} dropped) in {:.1?}",
        views.normals_dropped,
        start.elapsed()
    );
    source.views = Some(views);
    let (normals, normals_time) = mesh(&source);
    eprintln!(
        "with views, priors and normals: {} triangles in {normals_time:.1?}",
        normals.indices.len() / 3,
    );
    drop(source);
    let results = [
        ("opacity field", "opacity", plain),
        ("with views", "views", seen),
        ("views + priors", "priors", prior),
        ("+ normals", "normals", normals),
    ];

    if let Some(path) = var("GAUSSWERK_TEST_REFERENCE") {
        let data = std::fs::read(&path).unwrap();
        let scene = match gw_io::read_file(&path, &data, &|_| None).unwrap() {
            gw_io::Content::Mesh(scene) => scene,
            _ => panic!("not a mesh"),
        };
        drop(data);
        let flat = gw_core::layer::flatten_meshes(&Document::with_layer(gw_core::Layer::mesh(
            "reference",
            scene,
        )));
        let mut reference: Vec<Vec3> = flat.positions.iter().map(|&p| Vec3::from(p)).collect();
        drop(flat);
        // Photogrammetry exports often have other axes (Z up vs the
        // capture's Y down): turn the reference by whichever of the 24
        // axis rotations fits the mesh best.
        {
            let points: Vec<Vec3> = results[1]
                .2
                .positions
                .iter()
                .map(|&p| Vec3::from(p))
                .collect();
            let index = PointIndex::new(&points, 0.5);
            let stride = (reference.len() / 20_000).max(1);
            let sample: Vec<Vec3> = reference.iter().step_by(stride).copied().collect();
            let best = axis_rotations()
                .into_iter()
                .map(|r| {
                    let turned: Vec<Vec3> = sample.iter().map(|&p| r * p).collect();
                    let mut d = index.distances(&turned);
                    d.sort_by(f32::total_cmp);
                    (d[d.len() / 2], r)
                })
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .unwrap();
            eprintln!("reference turned by {:?} (median {:.4})", best.1, best.0);
            for p in &mut reference {
                *p = best.1 * *p;
            }
        }
        let index = PointIndex::new(&reference, 0.5);
        for (name, _, m) in &results {
            // Points on the triangles (simplified meshes have big flat
            // ones), every ~2 cm.
            let points = surface_points(&m.positions, &m.indices, 0.02);
            let to_ref = index.distances(&points);
            // Where the reference has nothing near, the mesh isn't judged.
            let near: Vec<f32> = to_ref.iter().copied().filter(|&d| d < 0.5).collect();
            let back = PointIndex::new(&points, 0.5).distances(&reference);
            eprintln!(
                "{name}: mesh → reference {} ({:.0} % of the mesh is near it)",
                stats(near),
                100.0 * to_ref.iter().filter(|&&d| d < 0.5).count() as f32 / to_ref.len() as f32
            );
            eprintln!("{name}: reference → mesh {}", stats(back));
        }
    }
    if let Some(dir) = var("GAUSSWERK_TEST_OUT") {
        std::fs::create_dir_all(&dir).unwrap();
        for (_, name, m) in results {
            let mut primitive = gw_core::mesh::Primitive::new(
                m.positions,
                None,
                m.indices,
                gw_core::mesh::Material::default().into(),
            );
            primitive.colors = Some(m.colors);
            let scene =
                gw_core::mesh::MeshScene::single(gw_core::mesh::Mesh::new(name, vec![primitive]));
            let flat = gw_core::layer::flatten_meshes(&Document::with_layer(gw_core::Layer::mesh(
                name, scene,
            )));
            let path = std::path::Path::new(&dir).join(format!("mesh_{name}_{cells}.ply"));
            let mut out = std::io::BufWriter::new(std::fs::File::create(&path).unwrap());
            gw_io::mesh::write_mesh(gw_io::mesh::MeshFormat::Ply, &flat, &mut out).unwrap();
            eprintln!("wrote {}", path.display());
        }
    }
}

/// Draws meshes (e.g. `real_mesh_with_views`'s) as a capture photo's
/// camera sees them, moved back: `GAUSSWERK_TEST_MESHES=<a.ply;b.ply>
/// GAUSSWERK_TEST_CAPTURE=<dataset> GAUSSWERK_TEST_VIEW=<image name>
/// [GAUSSWERK_TEST_BACK=0] [GAUSSWERK_TEST_PROJECT=<gwproj>
/// GAUSSWERK_TEST_LAYER=house] GAUSSWERK_TEST_OUT=<dir>`. The project's
/// layer gives the capture's transform.
#[test]
#[ignore = "needs GAUSSWERK_TEST_MESHES, _CAPTURE, _VIEW and _OUT"]
fn real_mesh_shots() {
    let var = |name: &str| std::env::var(name).ok();
    let meshes = var("GAUSSWERK_TEST_MESHES").expect("set GAUSSWERK_TEST_MESHES");
    let capture_path = var("GAUSSWERK_TEST_CAPTURE").expect("set GAUSSWERK_TEST_CAPTURE");
    let name = var("GAUSSWERK_TEST_VIEW").expect("set GAUSSWERK_TEST_VIEW");
    let dir = var("GAUSSWERK_TEST_OUT").expect("set GAUSSWERK_TEST_OUT");
    let back: f64 = var("GAUSSWERK_TEST_BACK").map_or(0.0, |v| v.parse().unwrap());
    let world_from_layer = test_layer_transform();
    let progress = gw_core::progress::Progress::default();
    let capture = gw_io::capture::read_capture(capture_path.as_ref(), progress.span(0.0, 1.0))
        .unwrap()
        .0;
    let view = capture
        .views
        .iter()
        .find(|v| v.name.ends_with(&name))
        .unwrap_or_else(|| panic!("no view {name}"));
    let camera = depth::view_render(&capture, view, 960).camera;
    std::fs::create_dir_all(&dir).unwrap();
    for path in meshes.split(';') {
        let flat = read_flat_mesh(path);
        let image = shade_mesh(&flat, &camera, world_from_layer.inverse(), back);
        // Named after the mesh's folder and file.
        let path = std::path::Path::new(path);
        let folder = path
            .parent()
            .and_then(|p| p.file_name())
            .unwrap_or_default();
        let stem = path.file_stem().unwrap();
        let out = std::path::Path::new(&dir).join(format!(
            "{}_{}_{name}_{back}.png",
            folder.to_string_lossy(),
            stem.to_string_lossy()
        ));
        image.save(&out).unwrap();
        eprintln!("wrote {}", out.display());
    }
}

/// Where mesh `b` has surface that mesh `a` lacks:
/// `GAUSSWERK_TEST_MESHES=<a.ply;b.ply> GAUSSWERK_TEST_CAPTURE=<dataset>
/// [GAUSSWERK_TEST_PROJECT=<gwproj> GAUSSWERK_TEST_LAYER=house]
/// [GAUSSWERK_TEST_DIFF=0.15]`. Points on `b` further than the
/// threshold (world units) from `a`, in 0.5-unit clusters, the largest
/// first, each with the capture view that sees it best (for
/// `real_mesh_shots`).
#[test]
#[ignore = "needs GAUSSWERK_TEST_MESHES and _CAPTURE"]
fn real_mesh_diff() {
    let var = |name: &str| std::env::var(name).ok();
    let meshes = var("GAUSSWERK_TEST_MESHES").expect("set GAUSSWERK_TEST_MESHES");
    let capture_path = var("GAUSSWERK_TEST_CAPTURE").expect("set GAUSSWERK_TEST_CAPTURE");
    let threshold: f32 = var("GAUSSWERK_TEST_DIFF").map_or(0.15, |v| v.parse().unwrap());
    let (a, b) = meshes.split_once(';').expect("two meshes");
    let (a, b) = (read_flat_mesh(a), read_flat_mesh(b));
    let spacing = 0.02;
    let on_a = surface_points(&a.positions, &a.indices, spacing);
    let on_b = surface_points(&b.positions, &b.indices, spacing);
    // Distances are capped at the index's reach.
    let d = PointIndex::new(&on_a, 2.0 * threshold).distances(&on_b);
    let extra: Vec<Vec3> = on_b
        .iter()
        .zip(&d)
        .filter(|&(_, &d)| d > threshold)
        .map(|(&p, _)| p)
        .collect();
    eprintln!(
        "{} of {} points on b ({:.1} %, ~{:.1} square units) are over {threshold} from a",
        extra.len(),
        on_b.len(),
        100.0 * extra.len() as f32 / on_b.len().max(1) as f32,
        extra.len() as f32 * spacing * spacing
    );
    let mut clusters: std::collections::HashMap<glam::IVec3, (usize, Vec3)> = Default::default();
    for &p in &extra {
        let c = clusters
            .entry((p / 0.5).floor().as_ivec3())
            .or_insert((0, Vec3::ZERO));
        c.0 += 1;
        c.1 += p;
    }
    let mut clusters: Vec<(usize, Vec3)> = clusters
        .into_values()
        .map(|(n, sum)| (n, sum / n as f32))
        .collect();
    clusters.sort_by_key(|c| std::cmp::Reverse(c.0));
    let progress = gw_core::progress::Progress::default();
    let capture = gw_io::capture::read_capture(capture_path.as_ref(), progress.span(0.0, 1.0))
        .unwrap()
        .0;
    let layer_from_world = test_layer_transform().inverse();
    for &(n, center) in clusters.iter().take(12) {
        // The nearest view that has the cluster well inside its frame.
        let p = layer_from_world.transform_point3(center).as_dvec3();
        let best = capture
            .views
            .iter()
            .filter_map(|v| {
                let c = v.pose.to_camera(p);
                let lens = capture.lens(v);
                let px = lens.project(c).filter(|_| c.z > 0.0)?;
                let size = glam::DVec2::new(lens.width as f64, lens.height as f64);
                let off = ((px / size) - 0.5).abs().max_element();
                (off < 0.35).then_some((c.z * (1.0 + 2.0 * off), &v.name))
            })
            .min_by(|x, y| x.0.total_cmp(&y.0));
        eprintln!(
            "{n:>8} points (~{:.2} sq) around {center:.2}: {}",
            n as f32 * spacing * spacing,
            best.map_or("no view".into(), |(z, name)| format!("{name} at {z:.2}"))
        );
    }
}

/// The transform of the project's layer (`GAUSSWERK_TEST_PROJECT`,
/// `GAUSSWERK_TEST_LAYER`, default "house"), or the identity.
fn test_layer_transform() -> Mat4 {
    let var = |name: &str| std::env::var(name).ok();
    let Some(path) = var("GAUSSWERK_TEST_PROJECT") else {
        return Mat4::IDENTITY;
    };
    let project =
        gw_io::project::read_project(std::io::Cursor::new(std::fs::read(&path).unwrap())).unwrap();
    let layer = var("GAUSSWERK_TEST_LAYER").unwrap_or_else(|| "house".into());
    project
        .document
        .layers()
        .iter()
        .find(|l| l.name == layer && !l.removed)
        .unwrap_or_else(|| panic!("no layer {layer}"))
        .transform
        .matrix()
}

fn read_flat_mesh(path: &str) -> gw_core::mesh::FlatMesh {
    let data = std::fs::read(path).unwrap();
    let gw_io::Content::Mesh(scene) = gw_io::read_file(path, &data, &|_| None).unwrap() else {
        panic!("not a mesh: {path}");
    };
    gw_core::layer::flatten_meshes(&gw_core::Document::with_layer(gw_core::Layer::mesh(
        "mesh", scene,
    )))
}

/// A mesh drawn from `camera` on the CPU: vertex colors (sRGB), shaded by
/// how squarely each triangle faces the camera, which is moved `back`
/// (layer units) behind where it is.
fn shade_mesh(
    m: &gw_core::mesh::FlatMesh,
    camera: &RenderCamera,
    layer_from_world: Mat4,
    back: f64,
) -> image::RgbImage {
    let (w, h) = (camera.width as usize, camera.height as usize);
    let to_camera = |p: [f32; 3]| {
        let layer = layer_from_world.transform_point3(Vec3::from(p)).as_dvec3();
        camera.pose.to_camera(layer) + DVec3::new(0.0, 0.0, back)
    };
    let projected: Vec<DVec3> = m
        .positions
        .iter()
        .map(|&p| {
            let c = to_camera(p);
            let xy = camera.focal * c.truncate() / c.z + camera.center;
            DVec3::new(xy.x, xy.y, c.z)
        })
        .collect();
    let mut depth = vec![f64::INFINITY; w * h];
    let mut image = image::RgbImage::from_pixel(w as u32, h as u32, image::Rgb([40, 40, 48]));
    let to_srgb = |v: f32| (v.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0) as u8;
    for t in m.indices.as_chunks::<3>().0 {
        let [a, b, c] = t.map(|i| projected[i as usize]);
        if a.z < 0.05 || b.z < 0.05 || c.z < 0.05 {
            continue;
        }
        let area = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
        if area.abs() < 1e-12 {
            continue;
        }
        // Facing from the camera-space normal.
        let world = t.map(|i| to_camera(m.positions[i as usize]));
        let n = (world[1] - world[0])
            .cross(world[2] - world[0])
            .normalize_or_zero();
        let facing = n.dot(world[0].normalize_or_zero()).abs() as f32;
        let color = m.colors[t[0] as usize];
        let shade = 0.35 + 0.65 * facing;
        let rgb = image::Rgb([0, 1, 2].map(|k| to_srgb(color[k] * shade)));
        let x0 = a.x.min(b.x).min(c.x).floor().max(0.0) as usize;
        let y0 = a.y.min(b.y).min(c.y).floor().max(0.0) as usize;
        let x1 = (a.x.max(b.x).max(c.x).ceil() as i64).clamp(0, w as i64) as usize;
        let y1 = (a.y.max(b.y).max(c.y).ceil() as i64).clamp(0, h as i64) as usize;
        for y in y0..y1 {
            for x in x0..x1 {
                let (px, py) = (x as f64 + 0.5, y as f64 + 0.5);
                let wa = ((b.x - px) * (c.y - py) - (b.y - py) * (c.x - px)) / area;
                let wb = ((c.x - px) * (a.y - py) - (c.y - py) * (a.x - px)) / area;
                let wc = 1.0 - wa - wb;
                if wa < 0.0 || wb < 0.0 || wc < 0.0 {
                    continue;
                }
                let z = wa * a.z + wb * b.z + wc * c.z;
                let i = y * w + x;
                if z < depth[i] {
                    depth[i] = z;
                    image.put_pixel(x as u32, y as u32, rgb);
                }
            }
        }
    }
    image
}

/// Points spread over a mesh's triangles, about `spacing` apart.
fn surface_points(positions: &[[f32; 3]], indices: &[u32], spacing: f32) -> Vec<Vec3> {
    let p = |i: u32| Vec3::from(positions[i as usize]);
    let mut out = Vec::new();
    let mut seed = 0x9e37_79b9_u32;
    let mut random = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as f32 / u32::MAX as f32
    };
    for t in indices.as_chunks::<3>().0 {
        let (a, b, c) = (p(t[0]), p(t[1]), p(t[2]));
        let area = 0.5 * (b - a).cross(c - a).length();
        let n = (area / (spacing * spacing)).ceil().max(1.0) as usize;
        for _ in 0..n {
            let (mut u, mut v) = (random(), random());
            if u + v > 1.0 {
                (u, v) = (1.0 - u, 1.0 - v);
            }
            out.push(a + (b - a) * u + (c - a) * v);
        }
    }
    out
}
/// The 24 rotations that map axes onto (signed) axes.
fn axis_rotations() -> Vec<glam::Mat3> {
    let mut out = Vec::new();
    for perm in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        for signs in 0..8 {
            let col = |k: usize| {
                let mut v = Vec3::ZERO;
                v[perm[k]] = if signs & (1 << k) == 0 { 1.0 } else { -1.0 };
                v
            };
            let m = glam::Mat3::from_cols(col(0), col(1), col(2));
            if m.determinant() > 0.0 {
                out.push(m);
            }
        }
    }
    out
}

/// Mean, median, 95th percentile and share over 0.1 of distances.
fn stats(mut d: Vec<f32>) -> String {
    if d.is_empty() {
        return "(none)".into();
    }
    d.sort_by(f32::total_cmp);
    let mean = d.iter().sum::<f32>() / d.len() as f32;
    let far = d.iter().filter(|&&v| v > 0.1).count() as f32 / d.len() as f32;
    format!(
        "mean {mean:.4}, median {:.4}, 95 % {:.4}, over 0.1: {:.1} % ({} points)",
        d[d.len() / 2],
        d[d.len() * 95 / 100],
        far * 100.0,
        d.len()
    )
}

/// Points sorted by grid cell, for nearest-point queries within `reach`.
struct PointIndex<'a> {
    points: &'a [Vec3],
    cell: f32,
    /// (cell key, point index), sorted.
    keys: Vec<(u64, u32)>,
}

impl<'a> PointIndex<'a> {
    fn key(c: glam::IVec3) -> u64 {
        let k = |v: i32| (v + (1 << 20)) as u64 & 0x1f_ffff;
        k(c.x) | k(c.y) << 21 | k(c.z) << 42
    }

    fn new(points: &'a [Vec3], reach: f32) -> Self {
        let mut keys: Vec<(u64, u32)> = points
            .iter()
            .enumerate()
            .map(|(i, &p)| (Self::key((p / reach).floor().as_ivec3()), i as u32))
            .collect();
        keys.sort_unstable();
        Self {
            points,
            cell: reach,
            keys,
        }
    }

    /// Each query's distance to the nearest point, at most the reach.
    #[expect(std_thread, reason = "a native test")]
    fn distances(&self, queries: &[Vec3]) -> Vec<f32> {
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
        let chunk = queries.len().div_ceil(threads).max(1);
        std::thread::scope(|scope| {
            let handles: Vec<_> = queries
                .chunks(chunk)
                .map(|part| {
                    scope.spawn(move || part.iter().map(|&q| self.nearest(q)).collect::<Vec<f32>>())
                })
                .collect();
            handles
                .into_iter()
                .flat_map(|h| h.join().unwrap())
                .collect()
        })
    }

    fn nearest(&self, q: Vec3) -> f32 {
        let c = (q / self.cell).floor().as_ivec3();
        let mut best = self.cell;
        for d in gw_core::cells::AROUND {
            let key = Self::key(c + d);
            let from = self.keys.partition_point(|&(k, _)| k < key);
            for &(k, i) in &self.keys[from..] {
                if k != key {
                    break;
                }
                best = best.min(self.points[i as usize].distance(q));
            }
        }
        best
    }
}
