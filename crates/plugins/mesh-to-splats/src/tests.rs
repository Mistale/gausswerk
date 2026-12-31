//! The training pass on a real bake: a lit, textured box (or the mesh file
//! `GAUSSWERK_TEST_REFINE_MESH` names) baked on the GPU with views, merged
//! and trained as the panel does it, then drawn by the splat renderer from
//! the views it wasn't trained on, before and after: as they are, from
//! closer, and with only the splats on the surface each view sees (where
//! see-through splats show as holes).

use std::sync::Arc;

use gw_gpu_bake::mesh::{BakeInput, BakeSettings, Baker};
use gw_gpu_train::{MeshView, TrainJob, TrainReport, TrainSettings, held_out};
use gw_plugin_api::glam::{Mat3, Mat4, Vec3};
use gw_plugin_api::gw_core::bake::{place, spacing_for_budget, surface_area};
use gw_plugin_api::gw_core::mesh::{
    Filter, Material, Mesh, MeshScene, Primitive, Sampler, Texture, TextureRef,
};
use gw_plugin_api::gw_core::progress::Progress;
use gw_plugin_api::gw_core::views::{ViewCamera, ViewOutput};
use gw_plugin_api::gw_core::{SplatCloud, SplatState};
use gw_plugin_kit::views::{Surface, cameras_around, cameras_closer, close_distance};
use gw_render::scene::{Lighting, SceneRenderer, Sun, collect_draws};
use gw_render::views::ViewRenders;
use gw_render::{FrameParams, LayerParams, SplatRenderer};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

#[expect(
    own_gpu_device,
    reason = "the plugin's only GPU tests, run one at a time (`gpu` below): no other device \
              is made beside this one"
)]
fn device() -> Option<(wgpu::Device, wgpu::Queue)> {
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let options = wgpu::RequestAdapterOptions {
        force_fallback_adapter: std::env::var_os("GW_TEST_FALLBACK_ADAPTER").is_some(),
        ..Default::default()
    };
    let adapter = pollster::block_on(instance.request_adapter(&options)).ok()?;
    let available = adapter.limits();
    let descriptor = wgpu::DeviceDescriptor {
        required_limits: wgpu::Limits {
            max_buffer_size: available.max_buffer_size,
            max_storage_buffer_binding_size: available.max_storage_buffer_binding_size,
            ..Default::default()
        },
        ..Default::default()
    };
    pollster::block_on(adapter.request_device(&descriptor)).ok()
}

/// The shared device, made once: tests run in parallel, and NVIDIA's
/// Vulkan driver can deadlock when devices are made side by side.
fn gpu() -> Option<(wgpu::Device, wgpu::Queue)> {
    static DEVICE: std::sync::OnceLock<Option<(wgpu::Device, wgpu::Queue)>> =
        std::sync::OnceLock::new();
    DEVICE.get_or_init(device).clone()
}

/// A checker of `n` × `n` squares in two colors, unfiltered.
fn checker(n: usize, a: [u8; 4], b: [u8; 4]) -> TextureRef {
    let pixels = (0..n * n)
        .flat_map(|i| {
            if (i / n + i % n).is_multiple_of(2) {
                a
            } else {
                b
            }
        })
        .collect();
    let mut t = TextureRef::new(Arc::new(Texture::new(
        "checker", n as u32, n as u32, pixels,
    )));
    t.sampler = Sampler {
        mag: Filter::Nearest,
        min: Filter::Nearest,
        mip: Filter::Nearest,
        ..Default::default()
    };
    t
}

/// A unit box standing on y = 0, turned 30° about y, each face a checker.
fn checkered_box() -> MeshScene {
    let material = Material {
        base_color_texture: Some(checker(6, [230, 60, 40, 255], [240, 230, 210, 255])),
        metallic: 0.0,
        roughness: 0.8,
        ..Default::default()
    };
    let turn = Mat3::from_rotation_y(30f32.to_radians());
    let mut positions = Vec::new();
    let mut normals = Vec::new();
    let mut uvs = Vec::new();
    let mut indices = Vec::new();
    for axis in 0..3 {
        for side in [-1.0f32, 1.0] {
            let mut n = Vec3::ZERO;
            n[axis] = side;
            let (u, v) = n.any_orthonormal_pair();
            let first = positions.len() as u32;
            for (du, dv) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                let p = (n + u * du + v * dv) * 0.5 + Vec3::Y * 0.5;
                positions.push((turn * p).to_array());
                normals.push((turn * n).to_array());
                uvs.push([(du + 1.0) * 0.5, (dv + 1.0) * 0.5]);
            }
            // Counter-clockwise seen from outside.
            let ccw = u.cross(v).dot(n) > 0.0;
            let quad = if ccw {
                [0, 1, 2, 0, 2, 3]
            } else {
                [0, 2, 1, 0, 3, 2]
            };
            indices.extend(quad.map(|i| first + i));
        }
    }
    let mut p = Primitive::new(positions, Some(normals), indices, Arc::new(material));
    p.uvs[0] = Some(uvs);
    MeshScene::single(Mesh::new("box", vec![p]))
}

/// How big a run is.
struct Size {
    splats: usize,
    oversample: usize,
    steps: usize,
    views: usize,
    /// Close-up views besides `views`.
    close: usize,
    view_size: u32,
}

impl Size {
    /// `fallback` with what `GAUSSWERK_TEST_REFINE_*` overrides.
    fn from_env(fallback: Self) -> Self {
        let var = |name: &str, default: usize| {
            std::env::var(format!("GAUSSWERK_TEST_REFINE_{name}"))
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(default)
        };
        Self {
            splats: var("SPLATS", fallback.splats),
            oversample: var("OVERSAMPLE", fallback.oversample),
            steps: var("STEPS", fallback.steps),
            views: var("VIEWS", fallback.views),
            close: var("CLOSE", fallback.close),
            view_size: var("SIZE", fallback.view_size as usize) as u32,
        }
    }
}

/// What a run measured: the trainer's report, and the splat renderer's
/// PSNR against the held-out views before and after.
struct Measured {
    report: TrainReport,
    viewer_before: f64,
    viewer_after: f64,
}

fn lighting() -> Lighting {
    Lighting {
        sun: Some(Sun {
            direction: Vec3::new(0.5, 0.8, 0.3).normalize(),
            color: Vec3::ONE,
            intensity: 2.0,
            shadows: true,
        }),
        ..Default::default()
    }
}

/// The mesh file `GAUSSWERK_TEST_REFINE_MESH` names, or the checkered box.
fn scene() -> MeshScene {
    let Ok(path) = std::env::var("GAUSSWERK_TEST_REFINE_MESH") else {
        return checkered_box();
    };
    let path = std::path::PathBuf::from(path);
    let data = std::fs::read(&path).expect("the mesh file");
    let dir = path.parent().map(std::path::Path::to_path_buf);
    let resolve = |name: &str| std::fs::read(dir.as_ref()?.join(name)).ok();
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("mesh");
    match gw_io::read_file(name, &data, &resolve).expect("a mesh") {
        gw_io::Content::Mesh(scene) => scene,
        _ => panic!("not a mesh"),
    }
}

/// Opacities in buckets of a tenth, as a share of all splats.
fn opacities(cloud: &SplatCloud) -> String {
    let mut buckets = [0usize; 10];
    for &o in &cloud.opacities {
        let a = 1.0 / (1.0 + (-o).exp());
        buckets[((a * 10.0) as usize).min(9)] += 1;
    }
    let n = cloud.len().max(1) as f64;
    buckets
        .iter()
        .map(|&b| format!("{:.1}", 100.0 * b as f64 / n))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Views measured on from all around, and as many closer in.
const MEASURED: usize = 32;

/// The views trained on (the panel's, from all around and closer in) and
/// those measured on, from all around and closer, for `scene` (`area` in
/// all, `lo`..`hi` its bounds) with pixels `pixel` wide at its center.
fn cameras(
    scene: &MeshScene,
    area: f32,
    (lo, hi): (Vec3, Vec3),
    size: &Size,
    pixel: f32,
) -> (Vec<ViewCamera>, Vec<ViewCamera>, Vec<ViewCamera>) {
    let start = std::time::Instant::now();
    let cameras = cameras_around(lo, hi, Vec3::Y, size.views, pixel, size.view_size);
    let pixels: u64 = cameras.iter().map(|c| u64::from(c.width * c.height)).sum();
    eprintln!(
        "views of {:.1} Mpx in all, the first {}×{}",
        pixels as f64 / 1e6,
        cameras[0].width,
        cameras[0].height
    );
    // Measured on and never trained on, the same however many views are:
    // from all around, and closer than any training view, as the viewport
    // often is.
    let measured = cameras_around(lo, hi, Vec3::Y, MEASURED, pixel, size.view_size);
    let close: Vec<ViewCamera> = measured
        .iter()
        .map(|c| {
            let eye = c.view.inverse().w_axis.truncate();
            let center = (lo + hi) * 0.5;
            let eye = center + (eye - center) * 0.35;
            let side = c.width.max(c.height);
            ViewCamera::look_to(eye, (center - eye).normalize(), Vec3::Y, 0.698, side, side)
        })
        .collect();
    // Trained on: the panel's views, from all around and closer in.
    let far = cameras.len();
    let mut trained_on = cameras.clone();
    let distance = close_distance(&cameras, pixel).expect("far cameras");
    let surface = Surface::of_mesh(scene, Mat4::IDENTITY, area, distance).expect("area");
    trained_on.extend(cameras_closer(
        &surface,
        (lo, hi),
        &cameras,
        size.close,
        distance,
    ));
    eprintln!(
        "{} views, {} of them close, found in {:.2} s",
        trained_on.len(),
        trained_on.len() - far,
        start.elapsed().as_secs_f64()
    );
    (trained_on, measured, close)
}

fn run(size: &Size) -> Option<Measured> {
    let (device, queue) = gpu()?;
    let scene = scene();
    let lighting = lighting();
    let mut renderer = SceneRenderer::new(&device, &queue, FORMAT);
    renderer.sync_meshes(&device, &queue, std::iter::once(&scene), &[]);
    let layer = LayerParams::default();
    let mut draws = Vec::new();
    collect_draws(&scene, &layer, &mut draws);
    let area = surface_area(&scene, Mat4::IDENTITY);
    let spacing = spacing_for_budget(area, size.splats * size.oversample);
    let bounds = scene.bounds(Mat4::IDENTITY)?;
    let pixel = 0.5 * spacing_for_budget(area, size.splats);
    let (trained_on, measured, close) = cameras(&scene, area, bounds, size, pixel);
    let all: Vec<ViewCamera> = trained_on
        .iter()
        .chain(&measured)
        .chain(&close)
        .copied()
        .collect();

    let start = std::time::Instant::now();
    let mut baked = Baker::default()
        .bake(
            &device,
            &queue,
            &mut renderer,
            BakeInput {
                placement: place(&scene, Mat4::IDENTITY, spacing),
                layer: &layer,
                shadow_casters: &draws,
                lighting: &lighting,
                settings: &BakeSettings::default(),
                views: &all,
                drawn: &draws,
                splats: None,
            },
        )
        .expect("bake");
    eprintln!(
        "baked {} splats in {:.1} s",
        baked.cloud.len(),
        start.elapsed().as_secs_f64()
    );
    let mut views = baked.views.take().expect("views");
    let progress = Progress::default();
    let unmerged = baked.cloud.clone();
    let cloud = if size.oversample > 1 {
        let settings = gw_op_decimate::DecimateSettings {
            budget: gw_op_decimate::Budget::Count(size.splats),
            ..Default::default()
        };
        gw_op_decimate::decimate_cloud(baked.cloud, &settings, progress.span(0.0, 1.0)).ok()?
    } else {
        baked.cloud
    };
    let start = std::time::Instant::now();
    let settings = TrainSettings { steps: size.steps };
    // The first views are the training ones: the close-ups measured on
    // come after.
    let mut job = TrainJob::new(&device, &cloud, &trained_on, &settings).expect("job");
    let (trained, report) = loop {
        let mut drawn = views.with(&renderer);
        if let Some(done) = job.step(&device, &queue, &mut drawn).expect("training") {
            break (done.cloud, done.report);
        }
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("poll");
    };
    let seconds = start.elapsed().as_secs_f64();
    eprintln!(
        "trained {} splats ({} left) for {} steps in {seconds:.1} s ({:.0} ms a step)",
        cloud.len(),
        trained.len(),
        size.steps,
        seconds * 1e3 / size.steps as f64
    );

    let mut read = |i| views.read(&device, &queue, &renderer, i).expect("a view");
    let count = trained_on.len();
    let held_views: Vec<MeshView> = (0..count)
        .filter(|&i| held_out(i, count))
        .map(&mut read)
        .collect();
    let first = count + measured.len();
    let far_views: Vec<MeshView> = (count..first).map(&mut read).collect();
    let close_views: Vec<MeshView> = (first..all.len()).map(&mut read).collect();
    let held: Vec<&MeshView> = held_views.iter().collect();
    let viewer_before = viewer_psnr(&device, &queue, &cloud, &held, "before");
    let viewer_after = viewer_psnr(&device, &queue, &trained, &held, "after");
    let held: Vec<&MeshView> = far_views.iter().collect();
    let far_before = viewer_psnr(&device, &queue, &cloud, &held, "far_before");
    let far_after = viewer_psnr(&device, &queue, &trained, &held, "far_after");
    eprintln!("views from all around: viewer {far_before:.2} → {far_after:.2} dB");
    let close: Vec<&MeshView> = close_views.iter().collect();
    let close_before = viewer_psnr(&device, &queue, &cloud, &close, "close_before");
    let close_after = viewer_psnr(&device, &queue, &trained, &close, "close_after");
    eprintln!("close views: viewer {close_before:.2} → {close_after:.2} dB");
    for (k, view) in held.iter().enumerate() {
        let before = front_coverage(&device, &queue, &cloud, view, &format!("{k}_front_before"));
        let after = front_coverage(&device, &queue, &trained, view, &format!("{k}_front_after"));
        eprintln!("held-out view {k}: the front alone covers {before:.4} → {after:.4} of the mesh");
    }
    let budget_spacing = spacing_for_budget(area, size.splats);
    for (name, c) in [
        ("baked", &unmerged),
        ("merged", &cloud),
        ("trained", &trained),
    ] {
        let (median, mean) = surface_offset(c, &held, budget_spacing);
        eprintln!(
            "{name}: splats behind the surface by {median:.3} (median), {mean:.3} (mean) \
             spacings of the budget"
        );
    }
    eprintln!("opacity by tenths, % before: {}", opacities(&cloud));
    eprintln!("opacity by tenths, % after:  {}", opacities(&trained));
    Some(Measured {
        report,
        viewer_before,
        viewer_after,
    })
}

/// PSNR of `cloud` drawn by the splat renderer against `views` (as the
/// trainer measures it: premultiplied display color and coverage, over the
/// pixels either covers).
fn viewer_psnr(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    cloud: &SplatCloud,
    views: &[&MeshView],
    name: &str,
) -> f64 {
    let renderer = SplatRenderer::new(device, FORMAT);
    let mut gpu = renderer.upload(device, queue, cloud).expect("upload");
    let n = cloud.len();
    gpu.write_state(queue, &vec![SplatState::default(); n], &vec![0; n], &[0..n]);
    let cameras: Vec<ViewCamera> = views.iter().map(|v| v.camera).collect();
    let frame = frame_params();
    let mut job =
        ViewRenders::new(device, &renderer, cameras, ViewOutput::Color, 4).expect("views");
    let mut images = Vec::new();
    loop {
        let done = job.step(device, queue, &renderer, &mut gpu, &frame);
        images.extend(job.take_finished());
        if done {
            break;
        }
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("poll");
    }
    images.sort_by_key(|(i, _)| *i);
    let (mut sum, mut count) = (0.0f64, 0usize);
    for (k, ((_, image), view)) in images.into_iter().zip(views).enumerate() {
        let color = image.into_color().expect("color");
        shot(&format!("refine_{k}_{name}"), view.camera, |i| {
            let [r, g, b, a] = color.pixels[i];
            let display = |c: f32| {
                if a > 0.0 {
                    (c / a).clamp(0.0, 1.0).powf(1.0 / 2.2) * a
                } else {
                    0.0
                }
            };
            [display(r), display(g), display(b), a]
        });
        shot(&format!("refine_{k}_{name}_mesh"), view.camera, |i| {
            view.pixels[i].map(|c| f32::from(c) / 255.0)
        });
        let half = |a: f32| u32::from(a >= 0.5);
        let ours: u32 = color.pixels.iter().map(|p| half(p[3])).sum();
        let theirs: u32 = view
            .pixels
            .iter()
            .map(|p| half(f32::from(p[3]) / 255.0))
            .sum();
        eprintln!(
            "{name} {k}: the splats' silhouette is {:.4} of the mesh's",
            f64::from(ours) / f64::from(theirs.max(1))
        );
        for (drawn, mesh) in color.pixels.iter().zip(&view.pixels) {
            let alpha = drawn[3];
            if mesh[3] == 0 && alpha < 1.0 / 255.0 {
                continue;
            }
            // `ColorView` holds linear color; the views display color.
            let display = |c: f32| {
                if alpha > 0.0 {
                    (c / alpha).clamp(0.0, 1.0).powf(1.0 / 2.2) * alpha
                } else {
                    0.0
                }
            };
            let ours = [
                display(drawn[0]),
                display(drawn[1]),
                display(drawn[2]),
                alpha,
            ];
            for (a, b) in ours.iter().zip(mesh) {
                sum += f64::from(a - f32::from(*b) / 255.0).powi(2);
                count += 1;
            }
        }
    }
    10.0 * (1.0 / (sum / count.max(1) as f64).max(1e-12)).log10()
}

/// The splats of `cloud` on the surface `view` sees, drawn alone (as if
/// the rest were hidden): the share of the mesh's coverage they cover.
fn front_coverage(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    cloud: &SplatCloud,
    view: &MeshView,
    name: &str,
) -> f64 {
    let camera = view.camera;
    let focal = 0.5 * camera.height as f32 * camera.proj.y_axis.y;
    let mut kept = Vec::new();
    for i in 0..cloud.len() {
        let p = camera.view.transform_point3(Vec3::from(cloud.positions[i]));
        let depth = -p.z;
        let clip = camera.proj * p.extend(1.0);
        if clip.w <= 0.0 {
            continue;
        }
        let x = ((clip.x / clip.w + 1.0) * 0.5 * camera.width as f32) as i64;
        let y = ((1.0 - clip.y / clip.w) * 0.5 * camera.height as f32) as i64;
        let (w, h) = (i64::from(camera.width), i64::from(camera.height));
        let surface = if (0..w).contains(&x) && (0..h).contains(&y) {
            view.depth[(y * w + x) as usize]
        } else {
            f32::INFINITY
        };
        let reach = cloud.scales[i]
            .iter()
            .fold(f32::MIN, |m, s| m.max(*s))
            .exp();
        if depth <= surface + 3.0 * reach + 2.0 * depth / focal {
            kept.push(i as u32);
        }
    }
    let front = cloud.subset(&kept);
    let renderer = SplatRenderer::new(device, FORMAT);
    let mut gpu = renderer.upload(device, queue, &front).expect("upload");
    let n = front.len();
    gpu.write_state(queue, &vec![SplatState::default(); n], &vec![0; n], &[0..n]);
    let frame = frame_params();
    let mut job =
        ViewRenders::new(device, &renderer, vec![camera], ViewOutput::Color, 4).expect("views");
    let mut images = Vec::new();
    loop {
        let done = job.step(device, queue, &renderer, &mut gpu, &frame);
        images.extend(job.take_finished());
        if done {
            break;
        }
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("poll");
    }
    let color = images.pop().expect("a view").1.into_color().expect("color");
    shot(name, camera, |i| {
        let a = color.pixels[i][3];
        [a, a, a, 1.0]
    });
    let (mut covered, mut wanted) = (0.0f64, 0.0f64);
    for (drawn, mesh) in color.pixels.iter().zip(&view.pixels) {
        let m = f64::from(mesh[3]) / 255.0;
        covered += f64::from(drawn[3]).min(m);
        wanted += m;
    }
    covered / wanted.max(1e-9)
}

/// How far behind the surface `views` see the splats near it are, along
/// each view's direction, in `spacing`s: the median and the mean over the
/// splats within four spacings of it (negative: in front of it).
fn surface_offset(cloud: &SplatCloud, views: &[&MeshView], spacing: f32) -> (f32, f32) {
    let mut offsets = Vec::new();
    for view in views {
        let camera = view.camera;
        let (w, h) = (i64::from(camera.width), i64::from(camera.height));
        for p in &cloud.positions {
            let p = camera.view.transform_point3(Vec3::from(*p));
            let clip = camera.proj * p.extend(1.0);
            if clip.w <= 0.0 {
                continue;
            }
            let x = ((clip.x / clip.w + 1.0) * 0.5 * camera.width as f32) as i64;
            let y = ((1.0 - clip.y / clip.w) * 0.5 * camera.height as f32) as i64;
            if !(0..w).contains(&x) || !(0..h).contains(&y) {
                continue;
            }
            let d = (-p.z - view.depth[(y * w + x) as usize]) / spacing;
            if d.abs() < 4.0 {
                offsets.push(d);
            }
        }
    }
    if offsets.is_empty() {
        return (f32::NAN, f32::NAN);
    }
    let mean = offsets.iter().sum::<f32>() / offsets.len() as f32;
    offsets.sort_by(f32::total_cmp);
    (offsets[offsets.len() / 2], mean)
}

/// Saves a picture of premultiplied display colors over gray, if
/// `GAUSSWERK_TEST_SHOTS` names a folder.
fn shot(name: &str, camera: ViewCamera, pixel: impl Fn(usize) -> [f32; 4]) {
    let Ok(dir) = std::env::var("GAUSSWERK_TEST_SHOTS") else {
        return;
    };
    let mut image = image::RgbImage::new(camera.width, camera.height);
    for (i, out) in image.pixels_mut().enumerate() {
        let [r, g, b, a] = pixel(i);
        let over = |c: f32| ((c + 0.5 * (1.0 - a)).clamp(0.0, 1.0) * 255.0).round() as u8;
        *out = image::Rgb([over(r), over(g), over(b)]);
    }
    image
        .save(std::path::Path::new(&dir).join(format!("{name}.png")))
        .expect("save");
}

fn frame_params() -> FrameParams {
    FrameParams {
        view: Mat4::IDENTITY,
        proj: Mat4::IDENTITY,
        viewport_px: [1.0, 1.0],
        max_sh_degree: 3,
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
        selection_color: gw_render::DEFAULT_SELECTION_COLOR,
        only_selected: false,
        rings: false,
        mesh_occlusion: false,
        exposure: 1.0,
        relight: None,
        grid_plane: None,
        colors: None,
    }
}

fn print(measured: &Measured) {
    let r = &measured.report;
    eprintln!(
        "held-out views ({} of {}): trainer {:.2} → {:.2} dB, viewer {:.2} → {:.2} dB",
        r.held_out,
        r.held_out + r.trained,
        r.before,
        r.after,
        measured.viewer_before,
        measured.viewer_after
    );
}

#[test]
fn refining_a_bake_brings_it_closer_to_the_mesh() {
    let size = Size {
        splats: 20_000,
        oversample: 4,
        steps: 200,
        views: 16,
        close: 8,
        view_size: 256,
    };
    let Some(measured) = run(&size) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    print(&measured);
    // The trainer draws as the viewer does: they agree on the result.
    let r = &measured.report;
    assert!(
        (r.before - measured.viewer_before).abs() < 1.0,
        "{}",
        r.before
    );
    assert!(measured.viewer_after > measured.viewer_before + 1.0);
}

/// The same at the size `GAUSSWERK_TEST_REFINE_*` set (`SPLATS`,
/// `OVERSAMPLE`, `STEPS`, `VIEWS`, `CLOSE`, `SIZE`; the panel's defaults
/// otherwise, its views as many as `STEPS` makes them), for measuring
/// what training gains and costs, on views never trained on.
#[test]
#[ignore = "a real-size bake and refine; set GAUSSWERK_TEST_REFINE_*"]
fn refining_at_a_chosen_size() {
    let panel = crate::BakePanel::default();
    let steps = std::env::var("GAUSSWERK_TEST_REFINE_STEPS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(panel.refine_settings.steps);
    let [views, close] = gw_plugin_kit::views::view_counts(steps);
    let size = Size::from_env(Size {
        splats: panel.budget,
        oversample: panel.oversample,
        steps,
        views,
        close,
        view_size: panel.refine_settings.view_size,
    });
    let measured = run(&size).expect("a GPU adapter");
    print(&measured);
}
