//! Helpers of GPU tests that draw a scene: test meshes and splats, drawn as
//! the viewport draws them, and the pixels that come out. For this crate's
//! tests and, with the feature `testing`, those of the crates built on it.

use std::sync::Arc;

use glam::{Mat4, Vec3};
use gw_core::encoding::SH_C0;
use gw_core::environment::HdrImage;
use gw_core::mesh::{Material, Mesh, MeshScene, Primitive};
use gw_core::scene_geometry::SceneGeometry;
use gw_core::{SplatCloud, SplatState};
use gw_gpu::testing::device;

use super::{
    ContactShadows, FaceHighlight, Lighting, SceneFrame, SceneRenderer, Sun, collect_draws,
};
use crate::{FrameParams, GpuSplats, LayerParams, SplatRenderer, ViewportDraw, ViewportTarget};

pub const SIZE: u32 = 64;
pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// A rectangle in the plane z = `z`, facing +Z, spanning `x0..x1` × `y0..y1`.
pub fn quad(x0: f32, x1: f32, y0: f32, y1: f32, z: f32, material: Material) -> MeshScene {
    let p = Primitive::new(
        vec![[x0, y0, z], [x1, y0, z], [x1, y1, z], [x0, y1, z]],
        None,
        vec![0, 1, 2, 0, 2, 3],
        Arc::new(material),
    );
    MeshScene::single(Mesh::new("quad", vec![p]))
}

/// Renders the scene, then `splats` (if any) on top as the app does, from
/// a camera at the origin looking down -Z; returns the RGBA8 pixels, row
/// by row. Without splats, the splat pipeline isn't built at all.
pub fn render(
    scenes: &[&MeshScene],
    splats: Option<&SplatCloud>,
    lighting: Lighting,
    fov: f32,
) -> Option<Vec<[u8; 4]>> {
    render_sh(scenes, splats, lighting, fov, 0)
}

/// [`render`] with splat SH up to `sh_degree`.
pub fn render_sh(
    scenes: &[&MeshScene],
    splats: Option<&SplatCloud>,
    lighting: Lighting,
    fov: f32,
    sh_degree: u32,
) -> Option<Vec<[u8; 4]>> {
    let layers = TestLayers::default();
    render_layers(scenes, splats, &layers, lighting, fov, sh_degree)
}

/// Layer settings for [`render_layers`].
#[derive(Default)]
pub struct TestLayers {
    /// For every mesh.
    pub mesh: LayerParams,
    /// The splats' layers (one with defaults if empty)...
    pub splats: Vec<LayerParams>,
    /// ... and each splat's (all in the first if empty).
    pub layer_of: Vec<u16>,
    /// [`FrameParams::exposure`] (1 if `None`).
    pub splat_exposure: Option<f32>,
    /// [`FrameParams::relight`].
    pub relight: Option<crate::Relight>,
    /// Instead of the default sky.
    pub environment: Option<Arc<HdrImage>>,
    /// [`SceneFrame::highlights`].
    pub highlights: Vec<FaceHighlight>,
    /// [`SceneFrame::selection_color`] (the default if `None`).
    pub selection_color: Option<Vec3>,
    /// Leave out highlights by bitset if the device can't draw them.
    pub needs_masks: bool,
    /// [`SceneFrame::depth_range`].
    pub depth_range: Option<[f32; 2]>,
    /// [`SceneFrame::geometry`].
    pub geometry: SceneGeometry,
}

/// The splat renderer's occluder layout, for scenes without splats.
pub fn occluder_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &[0, 1].map(|binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        }),
    })
}

/// What [`render_layers`] draws the splats with.
pub fn splat_frame(
    proj: Mat4,
    layers: &TestLayers,
    sh_degree: u32,
    mesh_occlusion: bool,
) -> FrameParams {
    let splat_layers = match layers.splats.len() {
        0 => vec![LayerParams::default()],
        _ => layers.splats.clone(),
    };
    FrameParams {
        view: Mat4::IDENTITY,
        proj,
        viewport_px: [SIZE as f32; 2],
        max_sh_degree: sh_degree,
        mip_filter: false,
        selection: None,
        selection_preview: None,
        tints: Default::default(),
        ghost_cut: None,
        tint_locked: false,
        layers: splat_layers,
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
        mesh_occlusion,
        exposure: layers.splat_exposure.unwrap_or(1.0),
        relight: layers.relight,
        grid_plane: None,
        colors: None,
    }
}

/// [`render_sh`] with the meshes and splats in layers set up by `layers`.
pub fn render_layers(
    scenes: &[&MeshScene],
    splats: Option<&SplatCloud>,
    layers: &TestLayers,
    lighting: Lighting,
    fov: f32,
    sh_degree: u32,
) -> Option<Vec<[u8; 4]>> {
    let none = |_: Drawn<'_>| {};
    render_layers_then(scenes, splats, layers, lighting, fov, sh_degree, none)
}

/// What [`render_layers_then`] drew the splats with.
pub struct Drawn<'a> {
    pub device: &'a wgpu::Device,
    pub queue: &'a wgpu::Queue,
    pub renderer: &'a SplatRenderer,
    pub splats: &'a GpuSplats,
    pub frame: &'a FrameParams,
}

/// [`render_layers`], then `then` with what drew the splats (if any),
/// their sun shadow and sky occlusion worked out.
pub fn render_layers_then(
    scenes: &[&MeshScene],
    splats: Option<&SplatCloud>,
    layers: &TestLayers,
    lighting: Lighting,
    fov: f32,
    sh_degree: u32,
    then: impl FnOnce(Drawn<'_>),
) -> Option<Vec<[u8; 4]>> {
    let (device, queue) = device()?;
    // Drawn as the viewport draws, into its target, then onto a FORMAT
    // surface.
    let format = ViewportTarget::FORMAT;
    let mut scene = SceneRenderer::new(&device, &queue, format);
    if layers.needs_masks && !scene.masks_faces() {
        return None;
    }
    if let Some(environment) = &layers.environment {
        scene.set_environment(&device, &queue, Some(environment));
    }
    scene.sync_meshes(&device, &queue, scenes.iter().copied(), &[]);
    let splat_renderer = splats.map(|_| SplatRenderer::new(&device, format));
    let mut gpu_splats = splat_renderer.as_ref().zip(splats).map(|(r, cloud)| {
        let mut gpu = r.upload(&device, &queue, cloud).unwrap();
        let n = cloud.len();
        let state = vec![SplatState::default(); n];
        let layer_of = match layers.layer_of.len() {
            0 => vec![0; n],
            _ => layers.layer_of.clone(),
        };
        gpu.write_state(&queue, &state, &layer_of, &[0..n]);
        gpu
    });
    let own_layout;
    let occluder_layout = match &splat_renderer {
        Some(r) => r.occluder_layout(),
        None => {
            own_layout = occluder_layout(&device);
            &own_layout
        }
    };

    let proj = glam::camera::rh::proj::directx::perspective(fov, 1.0, 0.1, 100.0);
    let mut draws = Vec::new();
    for s in scenes {
        collect_draws(s, &layers.mesh, &mut draws);
    }
    let frame = SceneFrame {
        view: Mat4::IDENTITY,
        proj,
        viewport_px: [SIZE as f32; 2],
        draws,
        lighting,
        pick: None,
        highlights: layers.highlights.clone(),
        selection_color: layers
            .selection_color
            .unwrap_or(crate::DEFAULT_SELECTION_COLOR),
        depth_range: layers.depth_range,
        geometry: layers.geometry.clone(),
        interacting: false,
    };
    let splat_frame = splat_frame(proj, layers, sh_degree, frame.is_active());
    // Contact shadows and sky occlusion take a few frames to work out.
    loop {
        let mut encoder = device.create_command_encoder(&Default::default());
        let splats = splat_renderer.as_ref().zip(gpu_splats.as_mut());
        let mut busy = scene.update_contact_shadows(
            &device,
            &queue,
            &mut encoder,
            &frame,
            splats,
            &splat_frame,
        );
        let splats = splat_renderer.as_ref().zip(gpu_splats.as_mut());
        busy |= scene.update_sky_light(&device, &queue, &mut encoder, &frame, splats, &splat_frame);
        queue.submit([encoder.finish()]);
        if !busy {
            break;
        }
    }
    let mut encoder = device.create_command_encoder(&Default::default());
    let splats = splat_renderer.as_ref().zip(gpu_splats.as_mut());
    scene.update_sun_shadows(&device, &queue, &mut encoder, &frame, splats, &splat_frame);
    scene.prepare(&device, &queue, &mut encoder, &frame, occluder_layout);
    if let (Some(r), Some(gpu)) = (&splat_renderer, &mut gpu_splats) {
        r.prepare(&device, &queue, &mut encoder, gpu, &splat_frame);
    }
    let splats = splat_renderer.as_ref().zip(gpu_splats.as_ref());
    let image = show(&device, &queue, encoder, &scene, splats);
    if let (Some(renderer), Some(splats)) = (&splat_renderer, &gpu_splats) {
        then(Drawn {
            device: &device,
            queue: &queue,
            renderer,
            splats,
            frame: &splat_frame,
        });
    }
    Some(image)
}

/// Draws what `scene` and `splats` prepared (with `encoder`) as the
/// viewport does, onto a black FORMAT surface, and reads it back.
pub fn show(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    mut encoder: wgpu::CommandEncoder,
    scene: &SceneRenderer,
    splats: Option<(&SplatRenderer, &GpuSplats)>,
) -> Vec<[u8; 4]> {
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: SIZE,
            height: SIZE,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&Default::default());
    let mut viewport = ViewportTarget::new(device, FORMAT);
    viewport.start(device, [SIZE; 2]);
    // Without splats, a renderer only for its occluder stand-in.
    let no_splats;
    let (renderer, splats) = match splats {
        Some((r, gpu)) => (r, Some(gpu)),
        None => {
            no_splats = SplatRenderer::new(device, ViewportTarget::FORMAT);
            (&no_splats, None)
        }
    };
    let draw = ViewportDraw {
        renderer,
        splats,
        scene,
        grid: None,
    };
    draw.paint(&mut encoder, &mut viewport);
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        viewport.paint(&mut pass);
    }
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(SIZE * SIZE * 4),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        target.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                // 64 px × 4 bytes: rows are 256-byte aligned as required.
                bytes_per_row: Some(SIZE * 4),
                rows_per_image: None,
            },
        },
        target.size(),
    );
    queue.submit([encoder.finish()]);
    readback.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let bytes = readback.get_mapped_range(..).unwrap().to_vec();
    bytemuck::cast_slice(&bytes).to_vec()
}

pub fn pixel(pixels: &[[u8; 4]], x: u32, y: u32) -> [u8; 4] {
    pixels[(y * SIZE + x) as usize]
}

pub fn luma(p: [u8; 4]) -> f32 {
    0.2126 * f32::from(p[0]) + 0.7152 * f32::from(p[1]) + 0.0722 * f32::from(p[2])
}

/// A rectangle in the plane y = `y`, facing up, spanning `x0..x1` × `z0..z1`.
pub fn floor(x0: f32, x1: f32, z0: f32, z1: f32, y: f32) -> MeshScene {
    let material = Material {
        roughness: 1.0,
        ..Default::default()
    };
    let p = Primitive::new(
        vec![[x0, y, z1], [x1, y, z1], [x1, y, z0], [x0, y, z0]],
        None,
        vec![0, 1, 2, 0, 2, 3],
        Arc::new(material),
    );
    MeshScene::single(Mesh::new("floor", vec![p]))
}

/// Flat gray splats `spacing` apart filling a rectangle: `plane` picks the
/// axis they're thin along (1 = y: a floor, 2 = z: a wall facing the
/// camera) at `at` on it; the other two axes span `a` and `b`.
pub fn splat_sheet(
    cloud: &mut SplatCloud,
    plane: usize,
    at: f32,
    a: [f32; 2],
    b: [f32; 2],
    spacing: f32,
) {
    let steps = |r: [f32; 2]| ((r[1] - r[0]) / spacing).round() as usize + 1;
    let (others, size) = match plane {
        1 => ([0, 2], [spacing, 0.01, spacing]),
        _ => ([0, 1], [spacing, spacing, 0.01]),
    };
    for i in 0..steps(a) {
        for j in 0..steps(b) {
            let mut p = [0.0; 3];
            p[plane] = at;
            p[others[0]] = a[0] + i as f32 * spacing;
            p[others[1]] = b[0] + j as f32 * spacing;
            cloud.positions.push(p);
            cloud.scales.push(size.map(f32::ln));
            cloud.rotations.push([1.0, 0.0, 0.0, 0.0]);
            cloud.opacities.push(5.0);
            // 0.5 + C0 × dc = 0.6.
            cloud.sh_dc.push([0.1 / SH_C0; 3]);
        }
    }
}

pub fn contact_lighting(on: bool) -> Lighting {
    Lighting {
        contact_shadows: on.then(ContactShadows::default),
        ..Default::default()
    }
}

/// A roof of splats floating over (0, -2, -7), out of the camera's way.
pub fn splat_roof(cloud: &mut SplatCloud) {
    splat_sheet(cloud, 1, 0.0, [-1.5, 1.5], [-8.5, -5.5], 0.05);
}

/// An environment of `bright` towards +X and `dim` towards -X.
pub fn split_sky(bright: f32, dim: f32) -> Arc<HdrImage> {
    let (w, h) = (64, 32);
    let pixels = (0..h)
        .flat_map(|_| (0..w).map(move |x| [if x >= w / 2 { bright } else { dim }; 3]))
        .collect();
    Arc::new(HdrImage::new("split", w, h, pixels))
}

/// Direction `k` of `n` spread evenly over the hemisphere around `up`, as sky
/// occlusion samples it.
pub fn sky_direction(k: usize, n: usize, up: Vec3) -> Vec3 {
    super::contact_shadows::hemisphere_direction(k, n, up)
}

/// The sun towards `sun` (casting shadows if `shadows`), and splats relit
/// by it over the test scenes, with sky occlusion if `sky_occlusion`.
pub fn relit_with(sun: Vec3, shadows: bool, sky_occlusion: bool) -> (Lighting, TestLayers) {
    let lighting = Lighting {
        sun: Some(Sun {
            direction: sun.normalize(),
            color: Vec3::ONE,
            intensity: 3.0,
            shadows,
        }),
        ..Default::default()
    };
    let mut relight = crate::Relight::new(&lighting, crate::relight::overcast_sh());
    relight.region = Some((Vec3::new(0.0, -1.0, -8.0), 10.0));
    relight.sun_shadows = shadows;
    relight.sky_occlusion = sky_occlusion;
    let layers = TestLayers {
        relight: Some(relight),
        ..Default::default()
    };
    (lighting, layers)
}
