//! What's drawn: colors, previews and tints, rings, relighting, plugins'
//! colors, layers, how far faint splats reach, and what resizing keeps.

use super::preview::ColorGoal;
use super::*;

/// Draws one big splat at the center of a 64 px target and returns the
/// center pixel, with the splat selected or not.
fn render_center_pixel(selected: bool) -> Option<[u8; 4]> {
    render_center_pixel_placed(selected, Mat4::IDENTITY, None)
}

fn render_center_pixel_placed(
    selected: bool,
    model: Mat4,
    selection_transform: Option<Mat4>,
) -> Option<[u8; 4]> {
    let layer = LayerParams {
        model,
        ..Default::default()
    };
    render_center_pixel_layer(selected, layer, selection_transform)
}

fn render_center_pixel_layer(
    selected: bool,
    layer: LayerParams,
    selection_transform: Option<Mat4>,
) -> Option<[u8; 4]> {
    let (device, queue) = device()?;
    let mut cloud = SplatCloud::with_capacity(1, 0);
    push_gray_splat(&mut cloud, [0.0, 0.0, -10.0]);
    let renderer = SplatRenderer::new(&device, TEST_FORMAT);
    let mut splats = renderer.upload(&device, &queue, &cloud).unwrap();
    let mut state = SplatState::default();
    state.set(SplatState::SELECTED, selected);
    splats.write_state(&queue, &[state], &[0], &[0..1]);
    Some(render_center(
        &device,
        &queue,
        &renderer,
        &mut splats,
        layer,
        selection_transform,
    ))
}

pub(super) const TEST_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// Renders `splats` with an identity camera looking down -Z, and returns
/// the center pixel.
fn render_center(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    renderer: &SplatRenderer,
    splats: &mut GpuSplats,
    layer: LayerParams,
    selection_transform: Option<Mat4>,
) -> [u8; 4] {
    let previews = Previews {
        transform: selection_transform,
        ..Default::default()
    };
    render_center_with(device, queue, renderer, splats, layer, previews)
}

/// What a frame previews, for [`render_center_with`].
#[derive(Default)]
pub(super) struct Previews<'a> {
    /// Moves the selected splats.
    pub(super) transform: Option<Mat4>,
    /// Bends the selected splats.
    pub(super) lattice: Option<Lattice>,
    /// A selection stroke in progress: its shape and mode.
    pub(super) stroke: Option<(SelectionRequest, SelectionMode)>,
    /// Relights the splats.
    pub(super) relight: Option<Relight>,
    /// Draws rings at the splats' edges.
    pub(super) rings: bool,
    /// Draws what the layer's crop cuts away as ghosts.
    pub(super) ghosts: bool,
    /// A plugin's colors.
    pub(super) colors: Option<ShaderColors>,
    /// The selection's color (the default if `None`).
    pub(super) selection_color: Option<Vec3>,
    /// The SH degree drawn (0 unless set).
    pub(super) sh_degree: u32,
    /// Recolors `stroke`'s hits (which then aren't a selection to show).
    pub(super) recolor: Option<Recolor>,
    /// The looks splats are marked in.
    pub(super) tints: Vec<TintLook>,
    /// A feature's passes.
    pub(super) preview: Option<&'a mut dyn SplatPreview>,
}

/// Side of the image [`render_image`] draws, in pixels.
const TEST_SIZE: u32 = 64;

/// [`render_center`], with any of the [`Previews`].
fn render_center_with(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    renderer: &SplatRenderer,
    splats: &mut GpuSplats,
    layer: LayerParams,
    previews: Previews<'_>,
) -> [u8; 4] {
    let pixels = render_image(device, queue, renderer, splats, layer, previews);
    let i = ((TEST_SIZE / 2 * TEST_SIZE + TEST_SIZE / 2) * 4) as usize;
    pixels[i..i + 4].try_into().unwrap()
}

/// Renders `splats` like [`render_center_with`], and returns the whole
/// `TEST_SIZE`² image (RGBA, row by row).
pub(super) fn render_image(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    renderer: &SplatRenderer,
    splats: &mut GpuSplats,
    layer: LayerParams,
    previews: Previews<'_>,
) -> Vec<u8> {
    let Previews {
        transform: selection_transform,
        lattice: selection_lattice,
        stroke,
        relight,
        rings,
        ghosts,
        colors,
        selection_color,
        sh_degree,
        recolor,
        tints,
        preview,
    } = previews;
    let format = TEST_FORMAT;
    let size = TEST_SIZE;
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&Default::default());
    let frame = FrameParams {
        view: Mat4::IDENTITY,
        proj: glam::camera::rh::proj::directx::perspective(1.0, 1.0, 0.1, 100.0),
        viewport_px: [size as f32; 2],
        max_sh_degree: sh_degree,
        mip_filter: false,
        selection_preview: stroke
            .as_ref()
            .filter(|_| recolor.is_none())
            .map(|(_, mode)| *mode),
        selection: stroke.map(|(request, _)| request),
        ghost_cut: ghosts.then_some(0),
        tint_locked: true,
        tints: FrameTints {
            looks: tints,
            ..Default::default()
        },
        layers: vec![layer],
        selection_transform,
        selection_lattice,
        selection_soft: None,
        pick: None,
        depth_range: None,
        recolor,
        tint_selected: true,
        selection_color: selection_color.unwrap_or(crate::DEFAULT_SELECTION_COLOR),
        only_selected: false,
        rings,
        mesh_occlusion: false,
        exposure: 1.0,
        relight,
        grid_plane: None,
        colors,
    };
    let mut encoder = device.create_command_encoder(&Default::default());
    match preview {
        Some(preview) => {
            renderer.prepare_previewed(device, queue, &mut encoder, splats, &frame, preview);
        }
        None => renderer.prepare(device, queue, &mut encoder, splats, &frame),
    }
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        renderer.paint(&mut pass, splats, None);
    }
    // Rows of a texture copy must be 256-byte aligned: 64 px * 4 bytes = 256.
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(size * size * 4),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        target.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(size * 4),
                rows_per_image: None,
            },
        },
        target.size(),
    );
    queue.submit([encoder.finish()]);
    readback.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    readback.get_mapped_range(..).unwrap().to_vec()
}

/// What a crop cuts away is drawn only when asked for, faint and gray, and
/// what it keeps is drawn as ever.
#[test]
fn cut_splats_show_as_ghosts() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let mut cloud = SplatCloud::with_capacity(1, 0);
    push_gray_splat(&mut cloud, [0.0, 0.0, -10.0]);
    // Red.
    cloud.sh_dc[0] = [1.5, -1.5, -1.5];
    let renderer = SplatRenderer::new(&device, TEST_FORMAT);
    let mut splats = renderer.upload(&device, &queue, &cloud).unwrap();
    let mut center = |cut, visible, ghosts, rings| {
        let around = Vec3::new(0.0, 0.0, -10.0);
        let volume = gw_core::crop::CropVolume {
            cut,
            ..gw_core::crop::CropVolume::around(
                gw_core::crop::CropShape::Box,
                around - Vec3::ONE,
                around + Vec3::ONE,
            )
        };
        let layer = LayerParams {
            visible,
            crop: Some(gw_core::crop::Crop::new(volume)),
            ..Default::default()
        };
        let previews = Previews {
            ghosts,
            rings,
            ..Default::default()
        };
        render_center_with(&device, &queue, &renderer, &mut splats, layer, previews)
    };
    assert_eq!(center(true, true, false, false), [0; 4]);
    let [r, g, b, a] = center(true, true, true, false);
    assert!((1..40).contains(&a) && r > 0, "faint: {:?}", [r, g, b, a]);
    assert!(r == g && g == b, "gray: {:?}", [r, g, b, a]);
    // Not of a hidden layer, nor in the rings view.
    assert_eq!(center(true, false, true, false), [0; 4]);
    assert_eq!(center(true, true, true, true), [0; 4]);
    let kept = center(false, true, false, false);
    assert!(kept[0] > kept[1] && kept[3] > 100, "{kept:?}");
    assert_eq!(center(false, true, true, false), kept);
}

#[test]
fn rings_show_the_edges_of_faint_splats() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let mut cloud = SplatCloud::with_capacity(1, 0);
    push_gray_splat(&mut cloud, [0.0, 0.0, -10.0]);
    // Opacity 0.25 %: below what a pixel can show anywhere.
    cloud.opacities[0] = -6.0;
    let renderer = SplatRenderer::new(&device, TEST_FORMAT);
    let mut splats = renderer.upload(&device, &queue, &cloud).unwrap();
    // The red channel of the middle row.
    let mut middle_row = |rings| {
        let previews = Previews {
            rings,
            ..Default::default()
        };
        let image = render_image(
            &device,
            &queue,
            &renderer,
            &mut splats,
            LayerParams::default(),
            previews,
        );
        let row = (TEST_SIZE / 2 * TEST_SIZE * 4) as usize;
        (0..TEST_SIZE as usize)
            .map(|x| image[row + 4 * x])
            .collect::<Vec<_>>()
    };
    let plain = middle_row(false);
    assert!(plain.iter().all(|&r| r == 0), "{plain:?}");
    let ringed = middle_row(true);
    let mid = TEST_SIZE as usize / 2;
    // σ = 1 at 10 units with a 1 rad field of view is about 5.9 px, so
    // the edge (|local| = 2, 2√2 σ) is about 16.6 px from the center.
    assert_eq!(ringed[mid], 0, "{ringed:?}");
    let (x, &peak) = ringed.iter().enumerate().max_by_key(|&(_, r)| *r).unwrap();
    assert!(peak > 40, "{ringed:?}");
    assert!(
        (13..=18).contains(&x.abs_diff(mid)),
        "ring at {x}: {ringed:?}"
    );
}

#[test]
fn model_matrix_and_selection_preview_move_splats() {
    let away = Mat4::from_translation(Vec3::new(50.0, 0.0, 0.0));
    let (Some(moved), Some(previewed_back), Some(unselected)) = (
        render_center_pixel_placed(false, away, None),
        // The preview transform only applies to selected splats.
        render_center_pixel_placed(true, away, Some(away.inverse())),
        render_center_pixel_placed(false, away, Some(away.inverse())),
    ) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    assert_eq!(
        moved[..3],
        [0, 0, 0],
        "model matrix should move the splat away"
    );
    assert!(
        previewed_back[0] > 100,
        "preview should bring the selected splat back"
    );
    assert_eq!(
        unselected[..3],
        [0, 0, 0],
        "preview must not move unselected splats"
    );
}

/// The center pixel of a flat gray splat facing the camera, relit.
fn render_relit(relight: Option<Relight>, layer: LayerParams) -> Option<[u8; 4]> {
    let (device, queue) = device()?;
    let mut cloud = SplatCloud::with_capacity(1, 0);
    push_gray_splat(&mut cloud, [0.0, 0.0, -10.0]);
    // Thin along Z: it faces the camera.
    cloud.scales[0] = [0.0, 0.0, -5.0];
    let renderer = SplatRenderer::new(&device, TEST_FORMAT);
    let mut splats = renderer.upload(&device, &queue, &cloud).unwrap();
    splats.write_state(&queue, &[SplatState::default()], &[0], &[0..1]);
    let previews = Previews {
        relight,
        ..Default::default()
    };
    Some(render_center_with(
        &device,
        &queue,
        &renderer,
        &mut splats,
        layer,
        previews,
    ))
}

#[test]
fn relighting_scales_the_diffuse_color_by_the_new_light() {
    use crate::relight::{eval, overcast_sh};
    use crate::scene::{Lighting, Sun, ToneMapping};
    // Tone mapping None unless said otherwise: then relit colors are
    // just the light, sRGB-encoded.
    let lighting = |sun_toward: Option<Vec3>, intensity: f32, tone_mapping| Lighting {
        sun: sun_toward.map(|direction| Sun {
            direction,
            color: Vec3::ONE,
            intensity,
            shadows: false,
        }),
        tone_mapping,
        ..Default::default()
    };
    let sun = |direction: Vec3| lighting(Some(direction), std::f32::consts::PI, ToneMapping::None);
    let relight = |l: &Lighting| Some(Relight::new(l, overcast_sh()));
    let not_relit = LayerParams {
        relit: false,
        ..Default::default()
    };
    let front = sun(Vec3::Z);
    // About 1.2 in linear light: past white, but not far.
    let bright = lighting(Some(Vec3::Z), 6.5, ToneMapping::None);
    let bright_neutral = lighting(Some(Vec3::Z), 6.5, ToneMapping::Neutral);
    let (Some(plain), Some(overcast), Some(lit), Some(behind), Some(opted_out)) = (
        render_relit(None, LayerParams::default()),
        render_relit(
            relight(&lighting(None, 0.0, ToneMapping::None)),
            LayerParams::default(),
        ),
        render_relit(relight(&front), LayerParams::default()),
        render_relit(relight(&sun(-Vec3::Z)), LayerParams::default()),
        render_relit(relight(&front), not_relit),
    ) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let near = |a: [u8; 4], b: [u8; 4]| a.iter().zip(&b).all(|(x, y)| x.abs_diff(*y) <= 2);
    // The capture's own light gives the capture back.
    assert!(near(plain, overcast), "{plain:?} vs {overcast:?}");
    // The sun behind it lights its back, which isn't seen.
    assert!(near(plain, behind), "{plain:?} vs {behind:?}");
    assert!(near(plain, opted_out), "{plain:?} vs {opted_out:?}");
    // The sun in front adds its light to the sky's, in linear light.
    let decode = |c: f32| ((c + 0.055) / 1.055).powf(2.4);
    let encode = |c: f32| 1.055 * c.min(1.0).powf(1.0 / 2.4) - 0.055;
    let r = relight(&front).unwrap();
    let gain = (eval(&r.sky, Vec3::Z).x + 1.0) / eval(&r.captured, Vec3::Z).x;
    assert!(gain > 2.0, "{gain}");
    // The splat is 99 % opaque over black: 0.5 shows as 0.495.
    let expected = 0.99 * 255.0 * encode(decode(0.5) * gain);
    assert!(
        (f32::from(lit[0]) - expected).abs() < 3.0,
        "{lit:?}, expected {expected}"
    );
    // A layer captured in twice the light takes half of that.
    let captured_brighter = LayerParams {
        captured_light: 2.0,
        ..Default::default()
    };
    let halved = render_relit(relight(&front), captured_brighter).unwrap();
    let expected = 0.99 * 255.0 * encode(decode(0.5) * gain / 2.0);
    assert!(
        (f32::from(halved[0]) - expected).abs() < 3.0,
        "{halved:?}, expected {expected}"
    );
    // Tone mapped as meshes are: PBR Neutral takes 0.04 off mid tones...
    let neutral = render_relit(
        relight(&lighting(None, 0.0, ToneMapping::Neutral)),
        LayerParams::default(),
    )
    .unwrap();
    let expected = 0.99 * 255.0 * encode(decode(0.5) - 0.04);
    assert!(
        (f32::from(neutral[0]) - expected).abs() < 3.0,
        "{neutral:?}, expected {expected}"
    );
    // ... and rolls highlights off where None clips them.
    let clipped = render_relit(relight(&bright), LayerParams::default()).unwrap();
    let rolled = render_relit(relight(&bright_neutral), LayerParams::default()).unwrap();
    assert!(clipped[0] >= 250, "{clipped:?}");
    assert!(rolled[0] < clipped[0] - 5, "{rolled:?} vs {clipped:?}");
}

#[test]
fn layer_visibility_and_color() {
    let hidden = LayerParams {
        visible: false,
        ..Default::default()
    };
    let darker = LayerParams {
        color: Mat3::from_diagonal(Vec3::splat(0.5)),
        ..Default::default()
    };
    let (Some(plain), Some(hidden), Some(darker)) = (
        render_center_pixel_layer(false, LayerParams::default(), None),
        render_center_pixel_layer(false, hidden, None),
        render_center_pixel_layer(false, darker, None),
    ) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    assert_eq!(hidden[..3], [0, 0, 0]);
    let ratio = darker[0] as f32 / plain[0] as f32;
    assert!((ratio - 0.5).abs() < 0.03, "{plain:?} vs {darker:?}");
}

#[test]
fn plugin_colors_replace_the_drawn_color_and_keep_the_selection_tint() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let renderer = SplatRenderer::new(&device, TEST_FORMAT);
    let mut cloud = SplatCloud::with_capacity(1, 0);
    push_gray_splat(&mut cloud, [0.0, 0.0, -10.0]);
    let mut splats = renderer.upload(&device, &queue, &cloud).unwrap();
    let mut draw = |selected: bool, colors: Option<ShaderColors>| {
        let mut state = SplatState::default();
        state.set(SplatState::SELECTED, selected);
        splats.write_state(&queue, &[state], &[0], &[0..1]);
        let previews = Previews {
            colors,
            ..Default::default()
        };
        let layer = LayerParams::default();
        render_center_with(&device, &queue, &renderer, &mut splats, layer, previews)
    };
    // param(0): the color, and how much of it.
    let source: std::sync::Arc<str> = "fn color(i: u32) -> vec4<f32> { return param(0u); }".into();
    let colors = |c: [f32; 4]| {
        Some(ShaderColors {
            source: source.clone(),
            params: vec![c],
        })
    };
    let plain = draw(false, None);
    let red = draw(false, colors([1.0, 0.0, 0.0, 1.0]));
    assert!(red[0] > 240 && red[1] < 10 && red[2] < 10, "{red:?}");
    let half = draw(false, colors([1.0, 0.0, 0.0, 0.5]));
    assert!(
        half[0] > plain[0] && half[1] < plain[1],
        "{half:?} vs {plain:?}"
    );
    let kept = draw(false, colors([1.0, 0.0, 0.0, 0.0]));
    assert!(
        kept[..3]
            .iter()
            .zip(&plain)
            .all(|(a, b)| a.abs_diff(*b) <= 1)
    );
    // Blue, but still tinted towards yellow when selected.
    let selected = draw(true, colors([0.0, 0.0, 1.0, 1.0]));
    assert!(
        selected[0] > 120 && selected[0] > selected[2],
        "{selected:?}"
    );
    assert!(renderer.take_filter_error().is_none());

    // One that doesn't compile draws the splats as they are, and says
    // why once, though it's shaded again.
    let broken = Some(ShaderColors {
        source: "fn color(i: u32) -> vec4<f32> { return nope; }".into(),
        params: vec![],
    });
    assert_eq!(draw(false, broken.clone()), plain);
    let error = renderer.take_filter_error().expect("an error");
    assert!(error.contains("nope"), "{error}");
    draw(true, broken);
    assert!(renderer.take_filter_error().is_none());
}

/// A preview whose pass gives every splat hit a color of its own: green for
/// even ones, and none for odd ones.
struct EvenGreen {
    pipeline: wgpu::ComputePipeline,
}

impl EvenGreen {
    fn new(device: &wgpu::Device, renderer: &SplatRenderer) -> Self {
        let source = [
            preview::SOURCE,
            "@compute @workgroup_size(256)
            fn paint(
                @builtin(local_invocation_index) lid: u32,
                @builtin(workgroup_id) wg: vec3<u32>,
                @builtin(num_workgroups) groups: vec3<u32>,
            ) {
                let i = invocation(lid, wg, groups);
                if i >= stage.splats.x || i % 2u == 1u || !is_target(i) {
                    return;
                }
                let green = pack_color(vec3<f32>(0.0, 1.0, 0.0));
                hits[stage.hits_at.y + i] = green;
                hits[stage.hits_at.z + i] = green;
            }",
        ]
        .concat();
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: None,
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(renderer.preview_layout())],
            immediate_size: 0,
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: None,
            layout: Some(&layout),
            module: &module,
            entry_point: Some("paint"),
            compilation_options: Default::default(),
            cache: None,
        });
        Self { pipeline }
    }
}

impl SplatPreview for EvenGreen {
    fn encode(&mut self, stage: &mut PreviewStage<'_>) -> bool {
        let inputs = stage.inputs();
        let mut pass = stage.encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, inputs.any(), &[]);
        pass.dispatch_workgroups(1, 1, 1);
        true
    }
}

/// The splats a stroke hit are drawn recolored, and only those: toward one
/// color, a tint, another opacity, or colors a preview's pass gives each.
#[test]
fn a_stroke_recolors_the_splats_it_hit() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    // Three gray splats side by side, 16 pixels apart; the stroke takes the
    // left two.
    let pixel = 2.0 * 10.0 * 0.5f32.tan() / TEST_SIZE as f32;
    let mut cloud = SplatCloud::with_capacity(3, 0);
    for k in 0..3 {
        push_gray_splat(&mut cloud, [(k as f32 - 1.0) * 16.0 * pixel, 0.0, -10.0]);
        cloud.scales[k] = [(4.0 * pixel).ln(); 3];
    }
    let renderer = SplatRenderer::new(&device, TEST_FORMAT);
    let mut splats = renderer.upload(&device, &queue, &cloud).unwrap();
    splats.write_state(&queue, &[SplatState::default(); 3], &[0; 3], &[0..3]);
    let mut even_green = EvenGreen::new(&device, &renderer);
    let middle = TEST_SIZE as f32 / 2.0;
    let stroke = SelectionRequest {
        shape: SelectionShape::Capsule {
            a: [middle - 16.0, middle],
            b: [middle, middle],
            radius: 6.0,
        },
        whole_gaussian: false,
        depth: DepthLimit::Off,
        begin: true,
        finish: false,
        live: false,
        layer: None,
        falloff: Some(crate::Falloff {
            hardness: 1.0,
            span: 1.0,
        }),
    };
    // The splats' centers, from the left.
    let mut draw = |recolor: Recolor, preview: Option<&mut dyn SplatPreview>| {
        let previews = Previews {
            stroke: Some((stroke.clone(), SelectionMode::Set)),
            recolor: Some(recolor),
            preview,
            ..Default::default()
        };
        let layer = LayerParams::default();
        let image = render_image(&device, &queue, &renderer, &mut splats, layer, previews);
        [16, 32, 48].map(|x| {
            let i = ((TEST_SIZE / 2 * TEST_SIZE + x) * 4) as usize;
            [image[i], image[i + 1], image[i + 2], image[i + 3]]
        })
    };
    let none = Recolor {
        strength: 1.0,
        weighted: true,
        only_selected: false,
        color: None,
        opacity: None,
    };
    let [plain, middle, right] = draw(none, None);
    assert!(
        plain == middle && plain == right,
        "{plain:?}, {middle:?}, {right:?}"
    );
    assert!(
        plain[0].abs_diff(plain[1]) < 2 && plain[0] > 90,
        "{plain:?}"
    );

    let red = Vec3::new(1.0, 0.0, 0.0);
    let goal = |color| Recolor {
        color: Some(color),
        ..none
    };
    let flatten = 0.0;
    let color = goal(ColorGoal::Color {
        color: red,
        flatten,
    });
    let [a, b, c] = draw(color, None);
    assert!(a[0] > 200 && a[1] < 30 && a == b, "{a:?}, {b:?}");
    assert_eq!(c, plain);

    // A tint keeps the brightness: a paler red.
    let tint = goal(ColorGoal::Tint {
        color: red,
        flatten,
    });
    let [a, b, c] = draw(tint, None);
    assert!(a[0] > 200 && a[1] > 60 && a == b, "{a:?}, {b:?}");
    assert_eq!(c, plain);

    let faint = Recolor {
        opacity: Some(0.25),
        ..none
    };
    let [a, _, c] = draw(faint, None);
    assert!(a[3].abs_diff(64) < 12, "{a:?}");
    assert_eq!(c, plain);

    // Splat 1 is given no color, and splat 2 isn't hit.
    let [a, b, c] = draw(goal(ColorGoal::PerSplat), Some(&mut even_green));
    assert!(a[1] > 200 && a[0] < 30, "{a:?}");
    assert_eq!([b, c], [plain; 2]);
}

#[test]
fn draws_splats_and_tints_selected_ones() {
    let (Some(plain), Some(selected)) = (render_center_pixel(false), render_center_pixel(true))
    else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    // An opaque gray splat covers the center.
    assert!(
        plain[0] > 100 && plain[0] == plain[1] && plain[1] == plain[2],
        "{plain:?}"
    );
    // Selected splats are tinted towards yellow: more red than blue.
    assert!(selected[0] > selected[2] + 50, "{selected:?}");
}

#[test]
fn selected_splats_take_the_selection_color() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let renderer = SplatRenderer::new(&device, TEST_FORMAT);
    let mut cloud = SplatCloud::with_capacity(1, 0);
    push_gray_splat(&mut cloud, [0.0, 0.0, -10.0]);
    let mut splats = renderer.upload(&device, &queue, &cloud).unwrap();
    let mut selected = SplatState::default();
    selected.set(SplatState::SELECTED, true);
    splats.write_state(&queue, &[selected], &[0], &[0..1]);
    let mut draw = |color: Vec3, colors: Option<ShaderColors>| {
        let previews = Previews {
            colors,
            selection_color: Some(color),
            ..Default::default()
        };
        let layer = LayerParams::default();
        render_center_with(&device, &queue, &renderer, &mut splats, layer, previews)
    };
    // The gray splat, drawn as it is and by a plugin's colors of the same
    // gray: tinted alike. Nothing else changes between the draws, so the
    // color alone has to shade the splats again.
    let gray = ShaderColors {
        source: "fn color(i: u32) -> vec4<f32> { return vec4<f32>(0.5, 0.5, 0.5, 1.0); }".into(),
        params: vec![],
    };
    for colors in [None, Some(gray)] {
        let green = draw(Vec3::Y, colors.clone());
        let blue = draw(Vec3::Z, colors);
        assert!(green[1] > green[0].max(green[2]) + 100, "{green:?}");
        assert!(blue[2] > blue[0].max(blue[1]) + 100, "{blue:?}");
    }
    assert!(renderer.take_filter_error().is_none());
}

/// A marked splat is drawn in its tint, selected or not, for as long as
/// it's marked and the frame has the tint.
#[test]
fn marked_splats_are_tinted() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let renderer = SplatRenderer::new(&device, TEST_FORMAT);
    let mut cloud = SplatCloud::with_capacity(1, 0);
    push_gray_splat(&mut cloud, [0.0, 0.0, -10.0]);
    let mut splats = renderer.upload(&device, &queue, &cloud).unwrap();
    let plain = SplatState::default();
    let mut selected = plain;
    selected.set(SplatState::SELECTED, true);
    splats.write_state(&queue, &[plain], &[0], &[0..1]);
    let red_green = [TintLook::new(Vec3::X), TintLook::new(Vec3::Y)];
    let draw = |splats: &mut GpuSplats, tints: &[TintLook]| {
        let previews = Previews {
            tints: tints.to_vec(),
            ..Default::default()
        };
        let layer = LayerParams::default();
        render_center_with(&device, &queue, &renderer, splats, layer, previews)
    };
    let is_green = |p: [u8; 4]| p[1] > p[0].max(p[2]) + 40;
    let gray = draw(&mut splats, &red_green);
    assert!(!is_green(gray), "{gray:?}");

    splats.write_tints(&queue, &[plain], &[0], vec![2]);
    let p = draw(&mut splats, &red_green);
    assert!(is_green(p), "marked: {p:?}");
    assert_eq!(draw(&mut splats, &[]), gray, "in a frame without tints");

    // Its state written again keeps the mark, which shows over the
    // selection's yellow.
    splats.write_state(&queue, &[selected], &[0], &[0..1]);
    let p = draw(&mut splats, &red_green);
    assert!(is_green(p), "marked and selected: {p:?}");

    splats.write_state(&queue, &[plain], &[0], &[0..1]);
    splats.write_tints(&queue, &[plain], &[0], Vec::new());
    assert_eq!(draw(&mut splats, &red_green), gray, "no longer marked");
}

/// Each pattern is drawn, in the look's color with the splat's own beside
/// it, and none looks like another.
#[test]
fn every_pattern_is_drawn_over_marked_splats() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let renderer = SplatRenderer::new(&device, TEST_FORMAT);
    let mut cloud = SplatCloud::with_capacity(1, 0);
    push_gray_splat(&mut cloud, [0.0, 0.0, -10.0]);
    let mut splats = renderer.upload(&device, &queue, &cloud).unwrap();
    splats.write_state(&queue, &[SplatState::default()], &[0], &[0..1]);
    splats.write_tints(&queue, &[SplatState::default()], &[0], vec![1]);
    let mut images = Vec::new();
    for pattern in TintPattern::ALL {
        let mut look = TintLook::patterned(Vec3::Y, pattern);
        look.fill = 0.0;
        let previews = Previews {
            tints: vec![look],
            ..Default::default()
        };
        let layer = LayerParams::default();
        let image = render_image(&device, &queue, &renderer, &mut splats, layer, previews);
        // Over the splat's middle.
        let middle = || {
            let side = TEST_SIZE / 2 - 8..TEST_SIZE / 2 + 8;
            side.clone().flat_map(move |y| {
                side.clone()
                    .map(move |x| ((y * TEST_SIZE + x) * 4) as usize)
            })
        };
        let green = |i: &usize| i32::from(image[i + 1]) - i32::from(image[*i]);
        let (lines, between) = (
            middle().filter(|i| green(i) > 60).count(),
            middle().filter(|i| green(i) < 5).count(),
        );
        assert!(
            lines > 30 && between > 60,
            "{pattern:?}: {lines} and {between} of 256"
        );
        assert!(!images.contains(&image), "{pattern:?} looks like another");
        images.push(image);
    }
}

#[test]
fn subtract_and_intersect_strokes_show_what_they_would_drop() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let mut cloud = SplatCloud::with_capacity(1, 0);
    push_gray_splat(&mut cloud, [0.0, 0.0, -10.0]);
    let renderer = SplatRenderer::new(&device, TEST_FORMAT);
    let mut splats = renderer.upload(&device, &queue, &cloud).unwrap();
    let mut selected = SplatState::default();
    selected.set(SplatState::SELECTED, true);
    splats.write_state(&queue, &[selected], &[0], &[0..1]);
    // A box in the corner of the 64 px view: it misses the splat, or
    // one over the middle that hits it.
    let stroke = |hit: bool, mode: SelectionMode| {
        let (min, max) = if hit {
            ([24.0, 24.0], [40.0, 40.0])
        } else {
            ([0.0, 0.0], [4.0, 4.0])
        };
        let request = SelectionRequest {
            shape: gw_core::SelectionShape::Rect { min, max },
            whole_gaussian: false,
            depth: DepthLimit::Off,
            begin: true,
            finish: false,
            live: false,
            layer: None,
            falloff: None,
        };
        Some((request, mode))
    };
    let mut render = |stroke| {
        let layer = LayerParams::default();
        render_center_with(
            &device,
            &queue,
            &renderer,
            &mut splats,
            layer,
            Previews {
                stroke,
                ..Default::default()
            },
        )
    };
    let tinted = render(None);
    let kept = render(stroke(true, SelectionMode::Intersect));
    let dropped = render(stroke(false, SelectionMode::Intersect));
    let subtracted = render(stroke(true, SelectionMode::Subtract));
    let replaced = render(stroke(false, SelectionMode::Set));
    // Kept by the intersection: the full selection tint.
    assert_eq!(kept, tinted);
    // Dropped: still warm, but much less than the selection.
    let warmth = |p: [u8; 4]| i32::from(p[0]) - i32::from(p[2]);
    for p in [dropped, subtracted] {
        assert!(
            warmth(p) > 10 && warmth(p) < warmth(tinted) - 30,
            "{p:?} vs {tinted:?}"
        );
    }
    // Set mode doesn't show what it replaces: plain gray.
    assert_eq!(warmth(replaced), 0, "{replaced:?}");
}

#[test]
fn draws_locked_splats_gray_and_darker() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let mut cloud = SplatCloud::with_capacity(1, 0);
    push_gray_splat(&mut cloud, [0.0, 0.0, -10.0]);
    // Orange.
    cloud.sh_dc[0] = [1.0, 0.0, -1.0];
    let renderer = SplatRenderer::new(&device, TEST_FORMAT);
    let mut splats = renderer.upload(&device, &queue, &cloud).unwrap();
    let plain = {
        let layer = LayerParams::default();
        render_center(&device, &queue, &renderer, &mut splats, layer, None)
    };
    let mut locked = SplatState::default();
    locked.set(SplatState::LOCKED, true);
    splats.write_state(&queue, &[locked], &[0], &[0..1]);
    let layer = LayerParams::default();
    let pixel = render_center(&device, &queue, &renderer, &mut splats, layer, None);
    assert!(plain[0] > plain[2] + 50, "{plain:?}");
    assert!(pixel[0] == pixel[1] && pixel[1] == pixel[2], "{pixel:?}");
    assert!(
        pixel[1] > 40 && pixel[1] + 30 < plain[1],
        "{pixel:?} vs {plain:?}"
    );
}

#[test]
fn lattice_preview_bends_only_selected_splats() {
    use gw_core::lattice::Interpolation;
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    // The layer moves the splat out of view; a lattice around it, shifted
    // back, brings it into view again, but only if it's selected.
    let away = Vec3::new(50.0, 0.0, 0.0);
    let layer = LayerParams {
        model: Mat4::from_translation(away),
        ..Default::default()
    };
    let mut cloud = SplatCloud::with_capacity(1, 0);
    push_gray_splat(&mut cloud, [0.0, 0.0, -10.0]);
    let renderer = SplatRenderer::new(&device, TEST_FORMAT);
    let mut splats = renderer.upload(&device, &queue, &cloud).unwrap();
    for interpolation in Interpolation::ALL {
        let center = away + Vec3::new(0.0, 0.0, -10.0);
        // A turned lattice: its bounds are in its own frame.
        let turn = glam::Quat::from_euler(glam::EulerRot::XYZ, 0.4, 0.9, -0.3);
        let c = turn.inverse() * center;
        let mut lattice = Lattice::around(c, c, turn, [3, 2, 4], interpolation);
        for p in &mut lattice.points {
            *p -= away;
        }
        for selected in [true, false] {
            let mut state = SplatState::default();
            state.set(SplatState::SELECTED, selected);
            splats.write_state(&queue, &[state], &[0], &[0..1]);
            let pixel = render_center_with(
                &device,
                &queue,
                &renderer,
                &mut splats,
                layer.clone(),
                Previews {
                    lattice: Some(lattice.clone()),
                    ..Default::default()
                },
            );
            if selected {
                assert!(pixel[0] > 100, "{interpolation:?}: {pixel:?}");
            } else {
                assert_eq!(pixel[..3], [0, 0, 0], "{interpolation:?}");
            }
        }
    }
}

/// A faint splat's triangle, fitted to its opacity, still covers every
/// pixel the splat shows in: the image is the Gaussian, out to where it
/// falls under 1/255.
#[test]
fn faint_splats_cover_all_they_show() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let (opacity, scale, depth) = (0.05f32, 2.0f32, 10.0f32);
    let mut cloud = SplatCloud::with_capacity(1, 0);
    cloud.positions.push([0.0, 0.0, -depth]);
    cloud.scales.push([scale.ln(); 3]);
    cloud.rotations.push([1.0, 0.0, 0.0, 0.0]);
    cloud.opacities.push((opacity / (1.0 - opacity)).ln());
    // White: 0.5 + SH_C0 * dc = 1.
    cloud.sh_dc.push([0.5 / SH_C0; 3]);
    let renderer = SplatRenderer::new(&device, TEST_FORMAT);
    let mut splats = renderer.upload(&device, &queue, &cloud).unwrap();
    let layer = LayerParams::default();
    let pixels = render_image(
        &device,
        &queue,
        &renderer,
        &mut splats,
        layer,
        Previews::default(),
    );

    // `render_image`'s camera: a 1 rad field of view over TEST_SIZE px.
    let half = TEST_SIZE as f32 / 2.0;
    let px_per_unit = half / 0.5f32.tan() / depth;
    // The splat's variance in px², with the 0.3 px² low-pass dilation.
    let variance = (scale * px_per_unit).powi(2) + 0.3;
    let mut drawn = 0;
    for y in 0..TEST_SIZE {
        for x in 0..TEST_SIZE {
            let dx = x as f32 + 0.5 - half;
            let dy = y as f32 + 0.5 - half;
            let alpha = opacity * (-(dx * dx + dy * dy) / (2.0 * variance)).exp();
            let red = pixels[((y * TEST_SIZE + x) * 4) as usize];
            // Clear of the cut-off, where rounding could go either way.
            if alpha > 1.5 / 255.0 {
                assert!(red > 0, "({x}, {y}) not drawn, alpha {alpha}");
                drawn += 1;
            } else if alpha < 0.5 / 255.0 {
                assert_eq!(red, 0, "({x}, {y}) drawn, alpha {alpha}");
            }
            assert!(
                (f32::from(red) - alpha * 255.0).abs() < 3.0,
                "({x}, {y}): {red}, not {}",
                alpha * 255.0
            );
        }
    }
    // Most of the image: the splat reaches about 26 px from the center.
    assert!(drawn > 1500, "only {drawn} pixels drawn");
}

#[test]
fn resize_keeps_uploaded_splats() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let renderer = SplatRenderer::new(&device, TEST_FORMAT);
    let draw = |splats: &mut GpuSplats, shift_x: f32| {
        let layer = LayerParams {
            model: Mat4::from_translation(Vec3::new(shift_x, 0.0, 0.0)),
            ..Default::default()
        };
        render_center(&device, &queue, &renderer, splats, layer, None)[0]
    };
    // One splat off to the side.
    let mut cloud = SplatCloud::with_capacity(1, 0);
    push_gray_splat(&mut cloud, [5.0, 0.0, -10.0]);
    let mut splats = renderer.upload(&device, &queue, &cloud).unwrap();
    splats.write_state(&queue, &[SplatState::default()], &[0], &[0..1]);
    assert_eq!(draw(&mut splats, 0.0), 0);

    // Append one in the middle: the buffers grow.
    push_gray_splat(&mut cloud, [0.0, 0.0, -10.0]);
    let state = [SplatState::default(); 2];
    assert!(
        !renderer
            .resize(&device, &queue, &mut splats, &cloud)
            .unwrap()
    );
    splats.write_splats(&queue, &cloud, &[1..2]);
    splats.write_state(&queue, &state, &[0, 0], &[1..2]);
    assert_eq!(splats.len(), 2);
    assert!(draw(&mut splats, 0.0) > 50);
    // The first splat was copied over (shifted into the middle here).
    assert!(draw(&mut splats, -5.0) > 50);

    // Undoing the append only lowers the count.
    let capacity = splats.capacity();
    cloud.truncate(1);
    assert!(
        !renderer
            .resize(&device, &queue, &mut splats, &cloud)
            .unwrap()
    );
    assert_eq!((splats.len(), splats.capacity()), (1, capacity));
    assert_eq!(draw(&mut splats, 0.0), 0);
    push_gray_splat(&mut cloud, [0.0, 0.0, -10.0]);
    assert!(
        !renderer
            .resize(&device, &queue, &mut splats, &cloud)
            .unwrap()
    );
    splats.write_splats(&queue, &cloud, &[1..2]);
    splats.write_state(&queue, &state, &[0, 0], &[1..2]);
    assert!(draw(&mut splats, 0.0) > 50);

    // An upload that's begun shows the splats written so far.
    let mut begun = renderer.begin_upload(&device, &cloud).unwrap();
    begun.write_state(&queue, &state, &[0, 0], &[0..2]);
    assert_eq!(draw(&mut begun, 0.0), 0);
    begun.write_splats(&queue, &cloud, &[1..2]);
    assert!(draw(&mut begun, 0.0) > 50);
    assert_eq!(draw(&mut begun, -5.0), 0);
    begun.write_splats(&queue, &cloud, &[0..1]);
    assert!(draw(&mut begun, -5.0) > 50);

    // A different SH layout needs a full upload.
    cloud.set_sh_rest_count(9);
    assert!(
        renderer
            .resize(&device, &queue, &mut splats, &cloud)
            .unwrap()
    );
    assert_eq!((splats.len(), splats.sh_degree()), (2, 1));
}
