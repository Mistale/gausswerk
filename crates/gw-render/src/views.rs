//! Views of the scene from cameras other than the viewport's
//! (`gw_core::views`, asked for by plugins through
//! `gw_plugin_api::EditorContext::run_view_job`). The splats alone are drawn
//! with the normal splat pipeline's sort and projection, in color or as
//! depth (a fragment shader that blends view depth instead of color,
//! `fs_depth`); the scene as the viewport shows it
//! ([`ViewOutput::Shown`]) is drawn as the viewport draws it, into a
//! [`ViewportTarget`] of its own ([`ViewRenders::step_shown`]). Each view is
//! then read back without waiting and decoded. Several views are drawn per
//! step, each submitted at once so its uniforms aren't overwritten by the
//! next view's before they're used.

use gw_core::capture::depth::ViewDepth;
use gw_core::color::srgb_to_linear;
use gw_core::views::{ColorView, ShownView, ViewCamera, ViewImage, ViewOutput};
use gw_gpu::readback::{Readback, padded_row};

use crate::scene::{SceneFrame, SceneRenderer};
use crate::splat::{FrameParams, GpuSplats, SplatRenderer};
use crate::target::{ViewportDraw, ViewportTarget};

/// Texture rows are copied in multiples of this many bytes.
const ROW_BYTES: u32 = 256;

/// How many steps [`ViewRenders::step_shown`] waits for the contact
/// shadows and sky light to be worked out before drawing anyway: they take
/// a few dozen at most, so more means something keeps them from settling.
const MOST_SETTLING_STEPS: u32 = 600;

/// One readback and the view it's reading.
struct Slot {
    readback: Readback,
    /// The view's index, and its rows' length in texels as copied.
    reading: Option<(usize, u32)>,
}

/// What the views are drawn into, and how.
enum Drawing {
    /// The splats alone, into a texture as wide as a whole number of
    /// copied rows; `pipeline` is depth's (color draws with the renderer's
    /// own).
    Splats {
        target: wgpu::Texture,
        pipeline: Option<wgpu::RenderPipeline>,
    },
    /// The scene as the viewport draws it.
    Shown {
        target: Box<ViewportTarget>,
        /// The solid background's bottom and top colors, put under what's
        /// drawn when the background isn't left out (the viewport has the
        /// window's gradient there, `gw_render::Lighting::background_color`).
        background: Option<[[f32; 3]; 2]>,
        /// Steps spent waiting for the contact shadows and sky light.
        settling: u32,
    },
}

/// Views of a list of cameras in progress; see [`ViewRenders::step`] and
/// [`ViewRenders::step_shown`].
pub struct ViewRenders {
    cameras: Vec<ViewCamera>,
    output: ViewOutput,
    format: wgpu::TextureFormat,
    drawing: Drawing,
    slots: Vec<Slot>,
    /// The next view to draw.
    next: usize,
    images: Vec<Option<ViewImage>>,
    finished: usize,
}

/// What [`ViewRenders::step_shown`] draws: the scene as the viewport has
/// it, with `frame` and `scene_frame` saying how (their cameras ignored).
pub struct ShownScene<'a> {
    pub renderer: &'a SplatRenderer,
    pub splats: Option<&'a mut GpuSplats>,
    pub scene: &'a mut SceneRenderer,
    pub frame: &'a FrameParams,
    pub scene_frame: &'a SceneFrame,
}

impl ShownScene<'_> {
    /// Draws the scene seen from `camera` into `target`, with the shadows
    /// and sky light worked out last.
    pub(crate) fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        camera: ViewCamera,
        target: &mut ViewportTarget,
    ) {
        let (frame, scene_frame) = seen_from(self, camera);
        let Self {
            renderer,
            splats,
            scene,
            ..
        } = self;
        scene.prepare(
            device,
            queue,
            encoder,
            &scene_frame,
            renderer.occluder_layout(),
        );
        if let Some(splats) = splats.as_deref_mut() {
            renderer.prepare(device, queue, encoder, splats, &frame);
        }
        target.start(device, [camera.width, camera.height]);
        let draw = ViewportDraw {
            renderer,
            splats: splats.as_deref(),
            scene,
            grid: None,
        };
        draw.paint(encoder, target);
    }
}

impl ViewRenders {
    /// Views of `cameras` drawn as `output`, up to `in_flight` read back at
    /// once. Fails if a camera is empty or larger than the device's
    /// textures, or (for color) if the renderer's target format isn't 8-bit
    /// RGBA or BGRA, or `Rgba16Float` (the viewport's,
    /// [`crate::ViewportTarget::FORMAT`]; for the scene as shown, only that).
    pub fn new(
        device: &wgpu::Device,
        renderer: &SplatRenderer,
        cameras: Vec<ViewCamera>,
        output: ViewOutput,
        in_flight: usize,
    ) -> Result<Self, String> {
        use wgpu::TextureFormat as F;
        let format = match output {
            ViewOutput::Color => {
                let format = renderer.target_format();
                if !matches!(
                    format,
                    F::Rgba8Unorm
                        | F::Rgba8UnormSrgb
                        | F::Bgra8Unorm
                        | F::Bgra8UnormSrgb
                        | F::Rgba16Float
                ) {
                    return Err(format!(
                        "can't draw views with the {format:?} viewport format"
                    ));
                }
                format
            }
            // Depth blended in 16-bit floats is off by 0.1–0.4 % (a sum of
            // tens of rounded fragments, rounded as the GPU's blender does);
            // 32-bit floats need a feature to blend.
            ViewOutput::Depth
                if device
                    .features()
                    .contains(wgpu::Features::FLOAT32_BLENDABLE) =>
            {
                F::Rg32Float
            }
            ViewOutput::Depth => F::Rgba16Float,
            ViewOutput::Shown { .. } => {
                if renderer.target_format() != ViewportTarget::FORMAT {
                    return Err(format!(
                        "can't draw the scene with the {:?} splat format",
                        renderer.target_format()
                    ));
                }
                ViewportTarget::FORMAT
            }
        };
        Self::with_format(device, renderer, cameras, output, in_flight, format)
    }

    /// [`ViewRenders::new`] into `format` targets: for depth, `Rg32Float`
    /// (needs `FLOAT32_BLENDABLE`) or `Rgba16Float`; for color, the
    /// renderer's target format.
    fn with_format(
        device: &wgpu::Device,
        renderer: &SplatRenderer,
        cameras: Vec<ViewCamera>,
        output: ViewOutput,
        in_flight: usize,
        format: wgpu::TextureFormat,
    ) -> Result<Self, String> {
        let largest = device.limits().max_texture_dimension_2d;
        if let Some(c) = cameras
            .iter()
            .find(|c| c.width == 0 || c.height == 0 || c.width > largest || c.height > largest)
        {
            return Err(format!(
                "Can't draw a view of {} × {} pixels: each side must be 1 to {largest}.",
                c.width, c.height
            ));
        }
        let texel = texel_bytes(format);
        let row_texels = ROW_BYTES / texel;
        let width = cameras.iter().map(|c| c.width).max().unwrap_or(1);
        let height = cameras.iter().map(|c| c.height).max().unwrap_or(1);
        let (drawing, bytes) = if let ViewOutput::Shown { transparent } = output {
            // The target is made at each view's size; its rows are copied
            // into rows padded to whole multiples of 256 bytes.
            let target = Box::new(ViewportTarget::new(device, wgpu::TextureFormat::Rgba8Unorm));
            let drawing = Drawing::Shown {
                target,
                background: (!transparent).then_some([[0.0; 3]; 2]),
                settling: 0,
            };
            (
                drawing,
                u64::from(padded_row(width, texel)) * u64::from(height),
            )
        } else {
            // Rows are copied whole multiples of 256 bytes wide, so the
            // target is that wide; within the limit, as the limit is a
            // multiple of 256.
            let width = (width.div_ceil(row_texels) * row_texels).min(largest);
            let target = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("views"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let pipeline =
                (output == ViewOutput::Depth).then(|| renderer.depth_pipeline(device, format));
            let bytes = u64::from(width) * u64::from(height) * u64::from(texel);
            (Drawing::Splats { target, pipeline }, bytes)
        };
        let slots = (0..in_flight.max(1))
            .map(|_| Slot {
                readback: Readback::new(device, "views readback", bytes),
                reading: None,
            })
            .collect();
        let images = vec![None; cameras.len()];
        Ok(Self {
            cameras,
            output,
            format,
            drawing,
            slots,
            next: 0,
            images,
            finished: 0,
        })
    }

    /// Fraction done (0–1).
    pub fn progress(&self) -> f32 {
        if self.cameras.is_empty() {
            1.0
        } else {
            self.finished as f32 / self.cameras.len() as f32
        }
    }

    /// Call once a frame: collects the views read back since the last
    /// call and draws the next ones (of `splats`, placed and drawn as
    /// `frame` says, its camera ignored), as many as there are free
    /// readbacks. Returns whether every view is in. For
    /// [`ViewOutput::Shown`], [`ViewRenders::step_shown`] instead: this
    /// draws nothing then.
    pub fn step(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        renderer: &SplatRenderer,
        splats: &mut GpuSplats,
        frame: &FrameParams,
    ) -> bool {
        self.collect(device);
        if matches!(self.drawing, Drawing::Splats { .. }) {
            // The splats as captured: without contact shadows from the meshes.
            let strength = std::mem::replace(&mut splats.contact_strength, 0.0);
            while let Some((view, slot)) = self.next_free() {
                let row = self.draw(device, queue, renderer, splats, frame, view, slot);
                self.slots[slot].reading = Some((view, row));
            }
            splats.contact_strength = strength;
        }
        self.finished == self.cameras.len()
    }

    /// [`ViewRenders::step`] for [`ViewOutput::Shown`]: draws the scene
    /// as the viewport does, but for the grid. The contact shadows and the
    /// sky light are worked out over several frames (as in the viewport,
    /// whose camera they don't depend on), and the views wait for them.
    pub fn step_shown(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        mut scene: ShownScene<'_>,
    ) -> bool {
        self.collect(device);
        let Drawing::Shown {
            background,
            settling,
            ..
        } = &mut self.drawing
        else {
            return self.finished == self.cameras.len();
        };
        if let Some(colors) = background {
            let lighting = &scene.scene_frame.lighting;
            *colors = [lighting.background_color, lighting.background_top];
        }
        let Some(&first) = self.cameras.get(self.next) else {
            return self.finished == self.cameras.len();
        };
        let (frame, scene_frame) = seen_from(&scene, first);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("views settling"),
        });
        // Destructured, so the scene can be changed while the splats are
        // lent to it.
        let ShownScene {
            renderer,
            splats,
            scene: scene_renderer,
            ..
        } = &mut scene;
        let on = &scene_frame;
        scene_renderer.update_sun_shadows(
            device,
            queue,
            &mut encoder,
            on,
            splats.as_deref_mut().map(|g| (*renderer, g)),
            &frame,
        );
        let mut busy = scene_renderer.update_contact_shadows(
            device,
            queue,
            &mut encoder,
            on,
            splats.as_deref_mut().map(|g| (*renderer, g)),
            &frame,
        );
        busy |= scene_renderer.update_sky_light(
            device,
            queue,
            &mut encoder,
            on,
            splats.as_deref_mut().map(|g| (*renderer, g)),
            &frame,
        );
        queue.submit([encoder.finish()]);
        if busy && *settling < MOST_SETTLING_STEPS {
            *settling += 1;
            return false;
        }
        while let Some((view, slot)) = self.next_free() {
            let row = self.draw_shown(device, queue, &mut scene, view, slot);
            self.slots[slot].reading = Some((view, row));
        }
        self.finished == self.cameras.len()
    }

    /// Collects the views read back since the last call.
    fn collect(&mut self, device: &wgpu::Device) {
        for s in 0..self.slots.len() {
            let slot = &mut self.slots[s];
            if let Some((view, row)) = slot.reading
                && let Some(bytes) = slot.readback.poll(device)
            {
                slot.reading = None;
                let image = self.decode(view, row, &bytes);
                self.images[view] = Some(image);
                self.finished += 1;
            }
        }
    }

    /// The next view to draw and a readback slot that's free for it, if
    /// there are both; the view counts as drawn from then on.
    fn next_free(&mut self) -> Option<(usize, usize)> {
        if self.next == self.cameras.len() {
            return None;
        }
        let slot = self.slots.iter().position(|s| !s.readback.busy())?;
        self.next += 1;
        Some((self.next - 1, slot))
    }

    /// Draws view `view` and starts reading it back into slot `slot`;
    /// returns the copied rows' length in texels.
    #[expect(
        clippy::too_many_arguments,
        reason = "the GPU handles, the splats and their frame, then the view and its slot"
    )]
    fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        renderer: &SplatRenderer,
        splats: &mut GpuSplats,
        frame: &FrameParams,
        view: usize,
        slot: usize,
    ) -> u32 {
        let Drawing::Splats { target, pipeline } = &self.drawing else {
            unreachable!("only splats are drawn here");
        };
        let camera = self.cameras[view];
        let (w, h) = (camera.width, camera.height);
        let params = FrameParams {
            view: camera.view,
            proj: camera.proj,
            viewport_px: [w as f32, h as f32],
            ..frame.clone()
        };
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("views"),
        });
        renderer.prepare(device, queue, &mut encoder, splats, &params);
        {
            let target = target.create_view(&Default::default());
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("views"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_viewport(0.0, 0.0, w as f32, h as f32, 0.0, 1.0);
            match pipeline {
                Some(depth) => renderer.paint_with(&mut pass, splats, depth),
                None => renderer.paint(&mut pass, splats, None),
            }
        }
        let texel = texel_bytes(self.format);
        let row_texels = ROW_BYTES / texel;
        let row = (w.div_ceil(row_texels) * row_texels).min(target.width());
        let readback = &mut self.slots[slot].readback;
        readback.copy_texture_corner(&mut encoder, target, [row, h], texel);
        queue.submit([encoder.finish()]);
        readback.start();
        row
    }

    /// [`ViewRenders::draw`] for the scene as shown.
    fn draw_shown(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &mut ShownScene<'_>,
        view: usize,
        slot: usize,
    ) -> u32 {
        let Drawing::Shown { target, .. } = &mut self.drawing else {
            unreachable!("only the scene as shown is drawn here");
        };
        let camera = self.cameras[view];
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("shown view"),
        });
        scene.draw(device, queue, &mut encoder, camera, target);
        let texture = target.texture().expect("started above");
        let texel = texel_bytes(self.format);
        let readback = &mut self.slots[slot].readback;
        readback.copy_texture_rows(&mut encoder, texture, [camera.width, camera.height], texel);
        queue.submit([encoder.finish()]);
        readback.start();
        padded_row(camera.width, texel) / texel
    }

    /// A read-back view, decoded.
    fn decode(&self, view: usize, row: u32, bytes: &[u8]) -> ViewImage {
        let camera = &self.cameras[view];
        let (w, h) = (camera.width, camera.height);
        let texel = texel_bytes(self.format) as usize;
        let at = |x: u32, y: u32| {
            let i = (y * row + x) as usize * texel;
            &bytes[i..i + texel]
        };
        match self.output {
            ViewOutput::Depth => {
                let n = (w * h) as usize;
                let mut map = ViewDepth {
                    width: w,
                    height: h,
                    weighted: Vec::with_capacity(n),
                    alpha: Vec::with_capacity(n),
                };
                for y in 0..h {
                    for x in 0..w {
                        let (weighted, alpha) = depth_texel(self.format, at(x, y));
                        map.weighted.push(weighted);
                        map.alpha.push(alpha);
                    }
                }
                ViewImage::Depth(map)
            }
            ViewOutput::Color => {
                let mut pixels = Vec::with_capacity((w * h) as usize);
                for y in 0..h {
                    for x in 0..w {
                        pixels.push(linear_color(self.format, at(x, y)));
                    }
                }
                ViewImage::Color(ColorView {
                    width: w,
                    height: h,
                    pixels,
                })
            }
            ViewOutput::Shown { .. } => {
                let background = match &self.drawing {
                    Drawing::Shown { background, .. } => *background,
                    Drawing::Splats { .. } => None,
                };
                let mut pixels = Vec::with_capacity((w * h) as usize);
                for y in 0..h {
                    // The gradient's color at the row's middle.
                    let under = background.map(|[bottom, top]| {
                        let t = (y as f32 + 0.5) / h as f32;
                        std::array::from_fn(|k| top[k] + (bottom[k] - top[k]) * t)
                    });
                    for x in 0..w {
                        pixels.push(shown_texel(at(x, y), under));
                    }
                }
                ViewImage::Shown(ShownView {
                    width: w,
                    height: h,
                    pixels,
                })
            }
        }
    }

    /// The views read back since the last call, with their camera's index
    /// (so they needn't all be held at once).
    pub fn take_finished(&mut self) -> Vec<(usize, ViewImage)> {
        self.images
            .iter_mut()
            .enumerate()
            .filter_map(|(i, m)| m.take().map(|m| (i, m)))
            .collect()
    }
}

/// The splats' and the scene's frames of `scene` seen from `camera`.
fn seen_from(scene: &ShownScene<'_>, camera: ViewCamera) -> (FrameParams, SceneFrame) {
    let viewport_px = [camera.width as f32, camera.height as f32];
    let frame = FrameParams {
        view: camera.view,
        proj: camera.proj,
        viewport_px,
        ..scene.frame.clone()
    };
    let scene_frame = SceneFrame {
        view: camera.view,
        proj: camera.proj,
        viewport_px,
        interacting: false,
        ..scene.scene_frame.clone()
    };
    (frame, scene_frame)
}

/// Bytes per texel of the formats views are drawn into.
fn texel_bytes(format: wgpu::TextureFormat) -> u32 {
    match format {
        wgpu::TextureFormat::Rg32Float | wgpu::TextureFormat::Rgba16Float => 8,
        _ => 4,
    }
}

/// A texel of an `Rg32Float` or `Rgba16Float` depth target: the
/// coverage-weighted depth and the coverage (its first two channels).
fn depth_texel(format: wgpu::TextureFormat, texel: &[u8]) -> (f32, f32) {
    if format == wgpu::TextureFormat::Rg32Float {
        let f = |k: usize| f32::from_le_bytes(texel[k..k + 4].try_into().unwrap());
        (f(0), f(4))
    } else {
        let f = |k: usize| half::f16::from_le_bytes(texel[k..k + 2].try_into().unwrap()).to_f32();
        (f(0), f(2))
    }
}

/// A texel of an 8-bit RGBA or BGRA target, or an `Rgba16Float` one, as
/// linear color premultiplied by coverage, and the coverage.
fn linear_color(format: wgpu::TextureFormat, b: &[u8]) -> [f32; 4] {
    use wgpu::TextureFormat as F;
    let byte = |k: usize| f32::from(b[k]) / 255.0;
    let half = |k: usize| half::f16::from_le_bytes([b[2 * k], b[2 * k + 1]]).to_f32();
    let [r, g, bl, alpha] = match format {
        F::Rgba16Float => [half(0), half(1), half(2), half(3).clamp(0.0, 1.0)],
        F::Bgra8Unorm | F::Bgra8UnormSrgb => [byte(2), byte(1), byte(0), byte(3)],
        _ => [byte(0), byte(1), byte(2), byte(3)],
    };
    let encoded = [r, g, bl];
    let [r, g, b] = if format.is_srgb() {
        // The shader blended linear colors; the target stored them encoded.
        encoded.map(srgb_to_linear)
    } else if alpha > 0.0 {
        // The shader blended the splats' sRGB-encoded colors as they are
        // (clamped as an 8-bit target does: exposure can pass 1).
        encoded.map(|c| (c / alpha).clamp(0.0, 1.0).powf(2.2) * alpha)
    } else {
        [0.0; 3]
    };
    [r, g, b, alpha]
}

/// A texel of the viewport's `Rgba16Float` target (colors sRGB-encoded,
/// premultiplied by coverage, [`ViewportTarget::texture`]) as 8-bit sRGB
/// with straight alpha: over `under` (the background's color there,
/// opaque) if given, else with the coverage as its alpha. As
/// `target.wgsl` puts it on the window, colors are clamped to 0–1, and the
/// background is blended under them encoded.
fn shown_texel(texel: &[u8], under: Option<[f32; 3]>) -> [u8; 4] {
    let half = |k: usize| half::f16::from_le_bytes([texel[2 * k], texel[2 * k + 1]]).to_f32();
    let alpha = half(3).clamp(0.0, 1.0);
    let color = |k: usize| {
        if alpha > 0.0 {
            (half(k) / alpha).clamp(0.0, 1.0)
        } else {
            0.0
        }
    };
    let byte = |v: f32| (v * 255.0).round() as u8;
    match under {
        Some(under) => {
            let rgb: [u8; 3] =
                std::array::from_fn(|k| byte(color(k) * alpha + under[k] * (1.0 - alpha)));
            [rgb[0], rgb[1], rgb[2], 255]
        }
        None => [byte(color(0)), byte(color(1)), byte(color(2)), byte(alpha)],
    }
}

#[cfg(test)]
mod tests;
