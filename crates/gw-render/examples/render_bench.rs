//! Times the splat renderer's GPU work per frame on a real scene, with GPU
//! timestamps: shading, listing and sorting the splats (`prepare`, each
//! stage apart) and the draw (`paint_chunked`).
//!
//! `cargo run --release -p gw-render --example render_bench -- scene.gwproj [width height]`
//!
//! Uses the project's saved camera and layer visibility. Runs each case twice:
//! with every splat on the GPU (as the app does: hidden layers included) and
//! with only the shown splats uploaded. `RELIGHT=1` relights the splats.
//! The splats are drawn into a [`gw_render::ViewportTarget`] as the app
//! draws them, in chunks that leave out the pixels already opaque, or with
//! `UNCHUNKED=1` in one pass, to compare what that saves. The splats are put
//! in Morton order, as the app opens files, or with `FILE_ORDER=1` kept in
//! the file's, to compare what their order in memory costs. Where the GPU
//! counts them, the draw's pipeline statistics are printed after each view,
//! for the draw in one pass: triangles drawn, those left after clipping and
//! culling, and fragments shaded.

use glam::Vec3;
use gw_core::{Document, SplatState};
use gw_render::{
    FrameParams, GpuSplats, LayerParams, OrbitCamera, SplatRenderer, UpAxis, ViewportTarget, wgpu,
};

const FRAMES: u32 = 40;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let path = args
        .first()
        .expect("usage: render_bench <scene.gwproj> [width height]");
    let width: u32 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(2560);
    let height: u32 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(1440);

    let project = open(path);
    let mut doc = project.document;
    // As the app opens it, unless `FILE_ORDER` is set.
    if std::env::var_os("FILE_ORDER").is_none() {
        morton_order(&mut doc);
    }
    let settings = &project.settings;
    let camera = camera_from(settings);
    let max_sh_degree = settings["view"]["max_sh_degree"].as_u64().unwrap_or(3) as u32;
    let mip_filter = settings["view"]["mip_filter"].as_bool().unwrap_or(false);
    let layers: Vec<LayerParams> = doc.layers().iter().map(LayerParams::from_layer).collect();

    let (device, queue) = device();
    let renderer = SplatRenderer::new(&device, ViewportTarget::FORMAT);
    let mut view = Target::new(&device, [width, height]);
    let timer = Timer::new(&device, &queue);

    let shown = shown(&doc);
    println!(
        "{path}: {} splats, {} shown, SH rest {}, {width}×{height}, SH ≤ {max_sh_degree}, mip {mip_filter}, {}",
        doc.splats().len(),
        shown.len(),
        doc.splats().sh_rest_count(),
        view.how()
    );

    for compact in [false, true] {
        let mut gpu = upload(
            &renderer,
            &device,
            &queue,
            &doc,
            compact.then_some(&shown[..]),
        );
        println!(
            "\n{} ({} splats on the GPU, SH degree {})",
            if compact {
                "shown splats only"
            } else {
                "all splats (as the app)"
            },
            gpu.len(),
            gpu.sh_degree()
        );
        let mut up = camera.clone();
        up.look(0.0, -1.4);
        let mut down = camera.clone();
        down.look(0.0, 1.4);
        let mut close = camera.clone();
        close.distance *= 0.1;
        let relight = relight_from_env(&doc, &shown);
        if let Some((lighting, relight)) = &relight {
            time_relight_maps(
                &device, &queue, &renderer, &mut gpu, &layers, lighting, relight,
            );
        }
        let relight = relight.map(|(_, r)| r);
        for (label, start) in [
            ("saved view", &camera),
            ("close up (a tenth of the distance)", &close),
            ("look 80° one way", &up),
            ("look 80° the other way", &down),
        ] {
            let frame = |cam: &OrbitCamera| FrameParams {
                view: cam.view_matrix(),
                proj: cam.projection_matrix(width as f32 / height as f32),
                viewport_px: [width as f32, height as f32],
                max_sh_degree,
                mip_filter,
                selection: None,
                selection_preview: None,
                tints: Default::default(),
                recolor: None,
                tint_selected: true,
                selection_color: gw_render::DEFAULT_SELECTION_COLOR,
                only_selected: false,
                rings: false,
                ghost_cut: None,
                tint_locked: true,
                layers: layers.clone(),
                selection_transform: None,
                selection_lattice: None,
                selection_soft: None,
                pick: None,
                depth_range: None,
                mesh_occlusion: false,
                exposure: 1.0,
                relight,
                grid_plane: None,
                colors: None,
            };
            let mut cam = start.clone();
            // Warm up (pipelines, first sort). Orbiting turns the view a little
            // each frame, so every frame shades and sorts; still frames repeat
            // the last one, which only draws.
            for _ in 0..3 {
                cam.orbit(0.01, 0.0);
                timer.frame(
                    &device,
                    &queue,
                    &renderer,
                    &mut gpu,
                    &frame(&cam),
                    &mut view,
                );
            }
            let mut orbit = Stats::default();
            for _ in 0..FRAMES {
                cam.orbit(0.01, 0.0);
                orbit.add(timer.frame(
                    &device,
                    &queue,
                    &renderer,
                    &mut gpu,
                    &frame(&cam),
                    &mut view,
                ));
            }
            let mut still = Stats::default();
            for _ in 0..FRAMES {
                still.add(timer.frame(
                    &device,
                    &queue,
                    &renderer,
                    &mut gpu,
                    &frame(&cam),
                    &mut view,
                ));
            }
            println!("  {label}:");
            orbit.print("orbiting:");
            still.print("still:   ");
            if let Some(stats) = timer.draw_stats(&device, &queue, &renderer, &gpu, &mut view) {
                stats.print(width * height);
            }
        }
    }
}

/// The splats `doc` shows.
fn shown(doc: &Document) -> Vec<u32> {
    (0..doc.splats().len() as u32)
        .filter(|&i| {
            let s = doc.states()[i as usize];
            !s.has(SplatState::HIDDEN | SplatState::DELETED)
                && doc.layers()[doc.layer_of()[i as usize] as usize].is_shown()
        })
        .collect()
}

/// The project at `path`.
fn open(path: &str) -> Box<gw_io::project::Project> {
    let data = std::fs::read(path).expect("read file");
    match gw_io::read_file(path, &data, &|_| None).expect("parse") {
        gw_io::Content::Project(p) => p,
        _ => panic!("expected a .gwproj"),
    }
}

/// Puts `doc`'s splats in Morton order, as the app does on opening, timed.
fn morton_order(doc: &mut Document) {
    let t = std::time::Instant::now();
    let order = doc.morton_order();
    println!("order {:.0} ms", t.elapsed().as_secs_f64() * 1e3);
    doc.permute_splats(&order);
    println!(
        "put in Morton order in {:.0} ms",
        t.elapsed().as_secs_f64() * 1e3
    );
}

/// What the frames are drawn into, and how.
struct Target {
    target: ViewportTarget,
    size: [u32; 2],
    /// Drawn as the app draws: see the module docs.
    chunked: bool,
}

impl Target {
    fn new(device: &wgpu::Device, size: [u32; 2]) -> Self {
        Self {
            target: ViewportTarget::new(device, wgpu::TextureFormat::Rgba8Unorm),
            size,
            chunked: std::env::var_os("UNCHUNKED").is_none(),
        }
    }

    fn how(&self) -> &'static str {
        if self.chunked {
            "chunked"
        } else {
            "in one pass"
        }
    }

    /// Draws the splats into the target, chunked or not.
    fn paint(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        renderer: &SplatRenderer,
        splats: &GpuSplats,
    ) {
        self.target.start(device, self.size);
        if self.chunked {
            renderer.paint_chunked(encoder, &mut self.target, splats, None);
        } else {
            renderer.paint(&mut self.target.pass(encoder), splats, None);
        }
    }
}

/// With `RELIGHT=1`, relighting with the default sky and a sun, with sun
/// shadows and sky occlusion (made and timed first) over the `shown` splats.
fn relight_from_env(
    doc: &Document,
    shown: &[u32],
) -> Option<(gw_render::Lighting, gw_render::Relight)> {
    std::env::var_os("RELIGHT")?;
    let lighting = gw_render::Lighting {
        sun: Some(gw_render::Sun {
            direction: Vec3::new(0.3, 0.5, 0.8).normalize(),
            color: Vec3::ONE,
            intensity: 3.0,
            shadows: true,
        }),
        ..Default::default()
    };
    let sky = gw_render::relight::irradiance_sh(&gw_render::scene::default_sky());
    let sample: Vec<[f32; 3]> = shown
        .iter()
        .step_by(100)
        .map(|&i| {
            let i = i as usize;
            let m = doc.layers()[doc.layer_of()[i] as usize].transform.matrix();
            m.transform_point3(doc.splats().positions[i].into()).into()
        })
        .collect();
    let relight = gw_render::Relight {
        region: gw_core::bounds::robust_bounds(&sample),
        sun_shadows: true,
        sky_occlusion: true,
        ..gw_render::Relight::new(&lighting, &sky)
    };
    Some((lighting, relight))
}

fn camera_from(settings: &serde_json::Value) -> OrbitCamera {
    let c = &settings["camera"];
    let f = |v: &serde_json::Value| v.as_f64().unwrap_or(0.0) as f32;
    OrbitCamera {
        target: Vec3::new(f(&c["target"][0]), f(&c["target"][1]), f(&c["target"][2])),
        yaw: f(&c["yaw"]),
        pitch: f(&c["pitch"]),
        distance: f(&c["distance"]).max(0.01),
        fov_y: f(&c["fov_degrees"]).max(1.0).to_radians(),
        up: UpAxis::ALL
            .get(c["up_axis"].as_u64().unwrap_or(0) as usize)
            .copied()
            .unwrap_or_default(),
        ..Default::default()
    }
}

fn upload(
    renderer: &SplatRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    doc: &Document,
    only: Option<&[u32]>,
) -> GpuSplats {
    let (cloud, state, layer_of) = match only {
        None => (
            doc.splats().clone(),
            doc.states().to_vec(),
            doc.layer_of().to_vec(),
        ),
        Some(indices) => (
            doc.splats().subset(indices),
            indices.iter().map(|&i| doc.states()[i as usize]).collect(),
            indices
                .iter()
                .map(|&i| doc.layer_of()[i as usize])
                .collect(),
        ),
    };
    let mut gpu = renderer.upload(device, queue, &cloud).expect("upload");
    gpu.write_state(
        queue,
        &state,
        &layer_of,
        std::slice::from_ref(&(0..cloud.len())),
    );
    gpu
}

/// The stages [`Timer::frame`] times: shading, listing and sorting the
/// splats (`prepare`), then the draw.
const STAGES: usize = 4;

/// Per-frame GPU times in ms, summed per stage ([`STAGES`]).
#[derive(Default)]
struct Stats {
    sums: [f64; STAGES],
    n: u32,
}

impl Stats {
    fn add(&mut self, t: [f64; STAGES]) {
        for (sum, t) in self.sums.iter_mut().zip(t) {
            *sum += t;
        }
        self.n += 1;
    }
    /// What `prepare` took in all.
    fn prepare(&self) -> f64 {
        (0..STAGES - 1).map(|i| self.mean(i)).sum()
    }
    fn print(&self, label: &str) {
        println!(
            "    {label} shade {:6.2} ms  list {:6.2} ms  sort {:6.2} ms  draw {:6.2} ms  total {:6.2} ms",
            self.mean(0),
            self.mean(1),
            self.mean(2),
            self.mean(3),
            self.prepare() + self.mean(3)
        );
    }
    fn mean(&self, i: usize) -> f64 {
        self.sums[i] / self.n.max(1) as f64
    }
}

/// The bytes of [`Timer::frame`]'s timestamps, one before the first stage
/// and one after each.
const TIMESTAMPS_BYTES: u64 = (STAGES as u64 + 1) * 8;

/// The draw's pipeline statistics, in the order of [`PIPELINE_STATISTICS`].
struct DrawStats([u64; 4]);

const PIPELINE_STATISTICS: wgpu::PipelineStatisticsTypes =
    wgpu::PipelineStatisticsTypes::VERTEX_SHADER_INVOCATIONS
        .union(wgpu::PipelineStatisticsTypes::CLIPPER_INVOCATIONS)
        .union(wgpu::PipelineStatisticsTypes::CLIPPER_PRIMITIVES_OUT)
        .union(wgpu::PipelineStatisticsTypes::FRAGMENT_SHADER_INVOCATIONS);

impl DrawStats {
    fn print(&self, pixels: u32) {
        let [vertices, triangles, kept, fragments] = self.0;
        println!(
            "    draw:     {:.2} M triangles ({:.2} M vertices), {:.2} M kept after clipping and culling, {:.1} M fragments ({:.1} a pixel, {:.1} a kept triangle)",
            triangles as f64 / 1e6,
            vertices as f64 / 1e6,
            kept as f64 / 1e6,
            fragments as f64 / 1e6,
            fragments as f64 / pixels as f64,
            fragments as f64 / kept.max(1) as f64,
        );
    }
}

struct Timer {
    /// Counts the draw's [`PIPELINE_STATISTICS`], if the GPU can.
    statistics: Option<wgpu::QuerySet>,
    queries: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    read: wgpu::Buffer,
    period_ns: f64,
}

impl Timer {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let queries = device.create_query_set(&wgpu::QuerySetDescriptor {
            label: None,
            ty: wgpu::QueryType::Timestamp,
            count: STAGES as u32 + 1,
        });
        let buffer = |usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: TIMESTAMPS_BYTES,
                usage,
                mapped_at_creation: false,
            })
        };
        let statistics = device
            .features()
            .contains(wgpu::Features::PIPELINE_STATISTICS_QUERY)
            .then(|| {
                device.create_query_set(&wgpu::QuerySetDescriptor {
                    label: None,
                    ty: wgpu::QueryType::PipelineStatistics(PIPELINE_STATISTICS),
                    count: 1,
                })
            });
        Self {
            statistics,
            queries,
            resolve: buffer(wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC),
            read: buffer(wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST),
            period_ns: queue.get_timestamp_period() as f64,
        }
    }

    /// Draws the splats `prepare` last listed once more, and returns the
    /// draw's pipeline statistics, if the GPU counts them.
    fn draw_stats(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        renderer: &SplatRenderer,
        splats: &GpuSplats,
        target: &mut Target,
    ) -> Option<DrawStats> {
        let set = self.statistics.as_ref()?;
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            // A query counts within one pass.
            target.target.start(device, target.size);
            let mut pass = target.target.pass(&mut encoder);
            pass.begin_pipeline_statistics_query(set, 0);
            renderer.paint(&mut pass, splats, None);
            pass.end_pipeline_statistics_query();
        }
        // Four counters, as many bytes as the timestamps' buffers hold.
        const BYTES: u64 = 4 * 8;
        encoder.resolve_query_set(set, 0..1, &self.resolve, 0);
        encoder.copy_buffer_to_buffer(&self.resolve, 0, &self.read, 0, BYTES);
        queue.submit([encoder.finish()]);
        self.read.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let counts: [u64; 4] = {
            let view = self.read.get_mapped_range(..).unwrap();
            *bytemuck::from_bytes(&view[..BYTES as usize])
        };
        self.read.unmap();
        Some(DrawStats(counts))
    }

    /// Renders one frame and returns its GPU times in ms, per stage
    /// ([`STAGES`]).
    fn frame(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        renderer: &SplatRenderer,
        splats: &mut GpuSplats,
        frame: &FrameParams,
        target: &mut Target,
    ) -> [f64; STAGES] {
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.write_timestamp(&self.queries, 0);
        let mut next = 1;
        renderer.prepare_staged(device, queue, &mut encoder, splats, frame, |encoder| {
            encoder.write_timestamp(&self.queries, next);
            next += 1;
        });
        // Still frames skip the stages, which then take no time.
        while next <= 3 {
            encoder.write_timestamp(&self.queries, next);
            next += 1;
        }
        target.paint(device, &mut encoder, renderer, splats);
        encoder.write_timestamp(&self.queries, next);
        encoder.resolve_query_set(&self.queries, 0..next + 1, &self.resolve, 0);
        encoder.copy_buffer_to_buffer(&self.resolve, 0, &self.read, 0, TIMESTAMPS_BYTES);
        queue.submit([encoder.finish()]);
        self.read.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let t: [u64; STAGES + 1] = {
            let view = self.read.get_mapped_range(..).unwrap();
            *bytemuck::from_bytes(&view[..TIMESTAMPS_BYTES as usize])
        };
        self.read.unmap();
        std::array::from_fn(|i| t[i + 1].saturating_sub(t[i]) as f64 * self.period_ns / 1e6)
    }
}

#[expect(
    own_gpu_device,
    reason = "a benchmark of its own, with no tests beside it"
)]
fn device() -> (wgpu::Device, wgpu::Queue) {
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let adapter =
        pollster::block_on(instance.request_adapter(&Default::default())).expect("no GPU adapter");
    let info = adapter.get_info();
    println!("adapter: {} ({:?})", info.name, info.backend);
    let available = adapter.limits();
    let desc = wgpu::DeviceDescriptor {
        required_features: (adapter.features() & wgpu::Features::FLOAT32_BLENDABLE)
            | (adapter.features() & wgpu::Features::PIPELINE_STATISTICS_QUERY)
            | wgpu::Features::TIMESTAMP_QUERY
            | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS,
        // As the app asks for (see its `request_device_capabilities`).
        required_limits: wgpu::Limits {
            max_buffer_size: available.max_buffer_size,
            max_storage_buffer_binding_size: available.max_storage_buffer_binding_size,
            ..Default::default()
        },
        ..Default::default()
    };
    pollster::block_on(adapter.request_device(&desc)).expect("device")
}

/// Times making the relit splats' sun shadow map and a full sky occlusion
/// run (wall clock, waiting for the GPU after each frame's work), leaving
/// both on `gpu` for the frames timed after.
fn time_relight_maps(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    renderer: &SplatRenderer,
    gpu: &mut GpuSplats,
    layers: &[LayerParams],
    lighting: &gw_render::Lighting,
    relight: &gw_render::Relight,
) {
    let mut scene = gw_render::SceneRenderer::new(device, queue, ViewportTarget::FORMAT);
    let scene_frame = gw_render::SceneFrame {
        view: glam::Mat4::IDENTITY,
        proj: glam::Mat4::IDENTITY,
        viewport_px: [1.0; 2],
        draws: Vec::new(),
        lighting: lighting.clone(),
        pick: None,
        highlights: Vec::new(),
        selection_color: gw_render::DEFAULT_SELECTION_COLOR,
        depth_range: None,
        geometry: Default::default(),
        interacting: false,
    };
    let frame = FrameParams {
        view: glam::Mat4::IDENTITY,
        proj: glam::Mat4::IDENTITY,
        viewport_px: [1.0; 2],
        max_sh_degree: 0,
        mip_filter: false,
        selection: None,
        selection_preview: None,
        tints: Default::default(),
        recolor: None,
        tint_selected: true,
        selection_color: gw_render::DEFAULT_SELECTION_COLOR,
        only_selected: false,
        rings: false,
        ghost_cut: None,
        tint_locked: true,
        layers: layers.to_vec(),
        selection_transform: None,
        selection_lattice: None,
        selection_soft: None,
        pick: None,
        depth_range: None,
        mesh_occlusion: false,
        exposure: 1.0,
        relight: Some(*relight),
        grid_plane: None,
        colors: None,
    };
    let wait = || {
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    };
    wait();
    let t = std::time::Instant::now();
    let mut encoder = device.create_command_encoder(&Default::default());
    scene.update_sun_shadows(
        device,
        queue,
        &mut encoder,
        &scene_frame,
        Some((renderer, gpu)),
        &frame,
    );
    queue.submit([encoder.finish()]);
    wait();
    println!(
        "  sun shadow map (splats, 4096²): {:.1} ms",
        t.elapsed().as_secs_f64() * 1e3
    );

    let mut batches = Vec::new();
    let run = std::time::Instant::now();
    loop {
        let t = std::time::Instant::now();
        let mut encoder = device.create_command_encoder(&Default::default());
        let busy = scene.update_sky_light(
            device,
            queue,
            &mut encoder,
            &scene_frame,
            Some((renderer, gpu)),
            &frame,
        );
        queue.submit([encoder.finish()]);
        wait();
        batches.push(t.elapsed().as_secs_f64() * 1e3);
        if !busy {
            break;
        }
    }
    let rest = &batches[1..];
    println!(
        "  sky occlusion: {} frames in {:.0} ms; first {:.1} ms (pipelines), then {:.1}–{:.1} ms, mean {:.1} ms",
        batches.len(),
        run.elapsed().as_secs_f64() * 1e3,
        batches[0],
        rest.iter().copied().fold(f64::INFINITY, f64::min),
        rest.iter().copied().fold(0.0, f64::max),
        rest.iter().sum::<f64>() / rest.len().max(1) as f64,
    );
}
