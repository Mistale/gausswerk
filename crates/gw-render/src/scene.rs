//! Meshes, the background and lighting: everything drawn under the splats.
//!
//! Meshes are rendered into an offscreen HDR target (4× MSAA, reversed
//! depth) in [`SceneRenderer::prepare`]: the background (the environment map,
//! or transparent where a solid color goes), opaque meshes near to far, then
//! blended ones far to near. Lighting is image-based (a GGX-prefiltered
//! environment map plus spherical-harmonic irradiance) with an optional sun
//! that can cast shadows. Then the depth is resolved to linear view depth,
//! which the splat shader tests against so meshes hide the splats behind
//! them. [`SceneRenderer::paint`] tone-maps and composites the result into
//! the viewport, blended under the splats drawn there first.
//!
//! With no meshes and a solid background, nothing of this runs.

mod cache;
mod clusters;
mod contact_shadows;
mod depth_maps;
mod draws;
pub(crate) mod environment;
mod face_ids;
mod frame;
mod geometry;
pub(crate) mod highlight;
pub mod light_maps;
mod mipmap;
mod post;
pub mod shading;
mod shadows;
mod sky_light;
mod sky_views;
mod sun;
#[cfg(any(test, feature = "testing"))]
pub mod testing;

use glam::{Mat3, Mat4, Vec3};
use gw_core::environment::HdrImage;
/// How HDR mesh colors are mapped to the screen (defined in `gw-core`, so
/// the editor's settings can name it).
pub use gw_core::environment::ToneMapping;
use gw_core::mesh::{Id, MeshScene};
use gw_core::scene_geometry::SceneGeometry;
use gw_gpu::readback::Readback;

pub use self::cache::FaceSubset;
use self::cache::MeshCache;
use self::contact_shadows::ContactShadowState;
pub use self::contact_shadows::ContactShadows;
use self::draws::{DrawGroup, MeshPipelines};
use self::environment::Environment;
pub use self::environment::default_sky;
pub use self::face_ids::FaceIdDraw;
use self::frame::FrameGroup;
use self::geometry::GeometryRenderer;
use self::highlight::Highlights;
pub use self::highlight::{FaceHighlight, HighlightFaces, HighlightLook};
use self::mipmap::MipGenerator;
// For `fxc_tests`, which runs on Windows only.
#[cfg(all(test, windows))]
pub(crate) use self::post::POST_SOURCE;
use self::post::{PostPasses, Targets};
// For `fxc_tests`, which runs on Windows only.
use self::shading::{FrameCamera, lighting_source, mat3_padded};
#[cfg(all(test, windows))]
pub(crate) use self::shadows::SHADOW_MASKED_SOURCE;
use self::shadows::Shadows;
use crate::placement::LayerParams;

/// What's behind everything.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Background {
    /// [`Lighting::background_color`].
    Solid,
    /// The environment map, blurred by `blur` (0–1, as a roughness).
    Environment { blur: f32 },
    /// Nothing: where nothing is drawn stays see-through, for stills with
    /// a transparent background.
    None,
}

/// A directional light.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sun {
    /// Unit vector towards the sun, in world space.
    pub direction: Vec3,
    /// Linear RGB color.
    pub color: Vec3,
    /// Irradiance on a surface facing the sun (1 ≈ as bright as a white
    /// sky of intensity 1 on a surface facing up).
    pub intensity: f32,
    /// Casts shadows: meshes', and splats' where relighting's region or
    /// [`Lighting::splat_shadow_region`] covers them.
    pub shadows: bool,
}

/// Lighting and background settings.
#[derive(Clone, Debug, PartialEq)]
pub struct Lighting {
    /// Multiplier for the environment's light.
    pub environment_intensity: f32,
    /// Turns world directions into environment-map directions (whose +Y
    /// is up): the scene's up axis and a turn of the map.
    pub environment_rotation: Mat3,
    pub background: Background,
    /// sRGB-encoded color (0–1) of a solid background, at the bottom of the
    /// view.
    pub background_color: [f32; 3],
    /// The solid background's color at the top of the view, which it
    /// blends to from the bottom's: a soft gradient, as in most 3D tools.
    pub background_top: [f32; 3],
    pub sun: Option<Sun>,
    /// Exposure in stops (EV): each step doubles the brightness.
    pub exposure: f32,
    pub tone_mapping: ToneMapping,
    /// Soft shadows from the sky between meshes and splats; see
    /// [`SceneRenderer::update_contact_shadows`].
    pub contact_shadows: Option<ContactShadows>,
    /// The world box around the splats of each shown layer that casts contact
    /// shadows and wasn't captured with the others
    /// ([`gw_core::ContactShadowSettings::captured`]): contact shadows are
    /// worked out around them, as they are around meshes.
    pub added_splats: Vec<(Vec3, Vec3)>,
    /// The sphere (center, radius) around the scene that the sun's shadow
    /// map of splats covers when splats aren't relit: casting splat layers
    /// in it shade meshes. `None`: only meshes cast the sun's shadows,
    /// unless relighting's own region ([`crate::Relight::region`]) is set.
    pub splat_shadow_region: Option<(Vec3, f32)>,
    /// Draws meshes in their own colors (base color and emission), as if all
    /// their materials were unlit. Splats are lit by what's in
    /// [`crate::FrameParams`]; exposure and tone mapping still apply.
    pub unlit: bool,
}

impl Default for Lighting {
    fn default() -> Self {
        Self {
            environment_intensity: 1.0,
            environment_rotation: Mat3::IDENTITY,
            background: Background::Solid,
            background_color: [20.0 / 255.0; 3],
            background_top: [20.0 / 255.0; 3],
            sun: None,
            exposure: 0.0,
            tone_mapping: ToneMapping::Neutral,
            contact_shadows: None,
            added_splats: Vec::new(),
            splat_shadow_region: None,
            unlit: false,
        }
    }
}

/// One mesh primitive to draw.
#[derive(Clone, Copy, Debug)]
pub struct MeshDraw {
    pub primitive: Id,
    /// The node of the layer's scene that places it.
    pub node: usize,
    /// Local-to-world transform.
    pub model: Mat4,
    /// Color adjustment (linear RGB) and opacity factor.
    pub color: Mat3,
    pub opacity: f32,
    /// The layer's contact shadow settings: blocks the sky / is shaded.
    pub casts: bool,
    pub receives: bool,
}

/// Appends the draws for the visible nodes of `scene`, placed by `layer`.
pub fn collect_draws(scene: &MeshScene, layer: &LayerParams, out: &mut Vec<MeshDraw>) {
    if !layer.visible {
        return;
    }
    for (index, (node, r)) in scene.nodes.iter().zip(scene.resolve()).enumerate() {
        let Some(mesh) = node.mesh.as_ref().filter(|_| r.visible) else {
            continue;
        };
        let model = layer.model * r.matrix;
        for p in &mesh.primitives {
            out.push(MeshDraw {
                primitive: p.id,
                node: index,
                model,
                color: layer.color * r.tint,
                opacity: layer.opacity * r.opacity,
                casts: layer.contact_shadows.casts,
                receives: layer.contact_shadows.receives,
            });
        }
    }
}

/// One frame of the scene.
#[derive(Clone, Debug)]
pub struct SceneFrame {
    pub view: Mat4,
    /// The camera's projection (with depth 0 at the near plane, as
    /// `glam::camera::rh::proj::directx` makes them).
    pub proj: Mat4,
    /// Viewport size in physical pixels.
    pub viewport_px: [f32; 2],
    pub draws: Vec<MeshDraw>,
    pub lighting: Lighting,
    /// Find the view depth of the mesh at this pixel (viewport pixels,
    /// origin top-left); read it back with [`SceneRenderer::poll_pick`].
    pub pick: Option<[f32; 2]>,
    /// Faces drawn over in the selection's color.
    pub highlights: Vec<FaceHighlight>,
    /// That color (sRGB, 0–1), as [`crate::FrameParams::selection_color`].
    pub selection_color: Vec3,
    /// Show this view-depth range (near, far) of a Range selection: mesh
    /// surfaces in front of it are drawn cool gray, those beyond it warm
    /// gray (as `FrameParams::depth_range` does for splats).
    pub depth_range: Option<[f32; 2]>,
    /// Plugins' lines, markers and meshes: depth tested against the meshes,
    /// and (opaque ones) hiding the splats behind them like meshes, but left
    /// out of picks (so a marker at the cursor doesn't pick itself).
    /// See-through ones are drawn by [`SceneRenderer::paint_over`].
    pub geometry: SceneGeometry,
    /// The user is at it (dragging, navigating): what's worked out over many
    /// frames, the contact shadows and the splats' sky occlusion, waits.
    pub interacting: bool,
}

impl SceneFrame {
    /// Whether anything is drawn: meshes, plugin geometry, or an
    /// environment background.
    pub fn is_active(&self) -> bool {
        !self.draws.is_empty()
            || !self.geometry.is_empty()
            || matches!(self.lighting.background, Background::Environment { .. })
    }
}

/// The WGSL of the mesh pass.
pub(crate) fn mesh_shader_source() -> String {
    lighting_source() + include_str!("scene/mesh.wgsl")
}

/// The WGSL of the background pass.
pub(crate) const BACKGROUND_SOURCE: &str = concat!(
    include_str!("scene/frame.wgsl"),
    include_str!("scene/background.wgsl")
);

const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// The depth of the passes that draw meshes, reversed ([`FrameCamera`]).
pub const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const LINEAR_DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;
/// Samples a pixel of the mesh pass.
pub const SAMPLES: u32 = 4;

/// Stages that shade mesh surfaces and so see the frame and material
/// bindings: the mesh pass's fragments, and compute passes of other crates.
const SHADING: wgpu::ShaderStages = wgpu::ShaderStages::FRAGMENT.union(wgpu::ShaderStages::COMPUTE);

/// Turns a projection with depth 0 at the near plane into one with depth 1
/// there and 0 at the far plane. Floats are densest near 0, so reversed
/// depth spreads precision evenly over distance.
fn reverse_depth(proj: Mat4) -> Mat4 {
    // z' = w - z.
    let flip = Mat4::from_cols_array(&[
        1.0, 0.0, 0.0, 0.0, //
        0.0, 1.0, 0.0, 0.0, //
        0.0, 0.0, -1.0, 0.0, //
        0.0, 0.0, 1.0, 1.0,
    ]);
    flip * proj
}

/// What [`SceneRenderer::prepare`] drew.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Drawn {
    Nothing,
    /// Something, with no see-through meshes.
    Opaque,
    /// See-through meshes among it, drawn in a pass of their own.
    Glass,
}

pub struct SceneRenderer {
    /// The mesh pipelines, made as draws need them.
    pipelines: MeshPipelines,
    /// Drawing selected (or locked) faces over.
    highlights: Highlights,
    background_pipeline: wgpu::RenderPipeline,
    post: PostPasses,
    frame: FrameGroup,
    draws: DrawGroup,
    shadow: Shadows,
    environment: Environment,
    targets: Option<Targets>,
    cache: MeshCache,
    /// Makes the mipmaps of mesh textures and environment maps.
    mips: MipGenerator,
    pick: Pick,
    /// What the last [`SceneRenderer::prepare`] drew.
    drawn: Drawn,
    /// What draws other crates' maps of the scene, made on first use.
    map_pipelines: Option<light_maps::MapPipelines>,
    /// Images of the face seen per pixel, made on first use.
    face_ids: Option<face_ids::FaceIdRenderer>,
    contact_shadows: ContactShadowState,
    relight: Relighting,
    /// [`SceneFrame::geometry`].
    geometry: GeometryRenderer,
}

/// Reading back the mesh depth at a pixel ([`SceneFrame::pick`]).
struct Pick {
    readback: Readback,
    /// A pick was asked for while nothing was drawn: answer "nothing" once.
    empty: bool,
}

impl Pick {
    /// The pixel to read `frame`'s pick at, in a viewport `size` big: none
    /// if it asks for none, or while the last one is read back.
    fn pixel(&self, frame: &SceneFrame, size: [u32; 2]) -> Option<[u32; 2]> {
        let [x, y] = frame.pick.filter(|_| !self.readback.busy())?;
        Some([
            (x.max(0.0) as u32).min(size[0] - 1),
            (y.max(0.0) as u32).min(size[1] - 1),
        ])
    }

    /// Answers `frame`'s pick, if it asks for one, with nothing, when nothing
    /// is drawn.
    fn answer_nothing(&mut self, frame: &SceneFrame) {
        if frame.pick.is_some() && !self.readback.busy() {
            self.empty = true;
        }
    }

    /// Records copying the linear depth at `px` to read back.
    fn copy(&mut self, encoder: &mut wgpu::CommandEncoder, targets: &Targets, px: [u32; 2]) {
        self.readback.copy_texel(encoder, &targets.linear_depth, px);
    }

    /// See [`SceneRenderer::poll_pick`].
    fn poll(&mut self, device: &wgpu::Device) -> Option<Option<f32>> {
        if self.empty {
            self.empty = false;
            return Some(None);
        }
        let bytes = self.readback.poll(device)?;
        let depth = f32::from_le_bytes(bytes[..4].try_into().ok()?);
        Some((depth.is_finite() && depth < 1e30).then_some(depth))
    }
}

/// The sun's and the sky's maps of splats and meshes, for relit splats and
/// for splats shading meshes.
#[derive(Default)]
struct Relighting {
    /// The sun's shadow map of splats and meshes, while splats are relit or
    /// shade meshes.
    sun: sun::SunShadows,
    /// The relit splats' sky occlusion.
    sky_light: sky_light::SkyLight,
    /// What the splats the maps draw were listed for.
    listed: Option<sun::SplatKey>,
}

impl SceneRenderer {
    /// `target_format` is the format of the viewport [`SceneRenderer::paint`]
    /// draws into.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target_format: wgpu::TextureFormat,
    ) -> Self {
        let draws = DrawGroup::new(device);
        let cache = MeshCache::new(device, queue);
        let shadow = Shadows::new(device, &draws.layout, &cache.material_layout);
        let contact_shadows = ContactShadowState::new(device);
        let mut mips = MipGenerator::new(device);
        let environment = Environment::new(device, queue, &mut mips);
        let frame = FrameGroup::new(device, &environment, &shadow, &contact_shadows);
        let layouts = [&frame.layout, &cache.material_layout, &draws.layout];
        let pipelines = MeshPipelines::new(device, layouts);
        let highlights = Highlights::new(device, &pipelines.module, &pipelines.layout, layouts);
        Self {
            background_pipeline: background_pipeline(device, &frame.layout),
            pipelines,
            highlights,
            post: PostPasses::new(device, target_format),
            frame,
            draws,
            shadow,
            environment,
            targets: None,
            cache,
            mips,
            pick: Pick {
                readback: Readback::new(device, "mesh pick readback", 256),
                empty: false,
            },
            drawn: Drawn::Nothing,
            map_pipelines: None,
            face_ids: None,
            contact_shadows,
            relight: Relighting::default(),
            geometry: GeometryRenderer::new(device, target_format),
        }
    }

    /// Uses `image` for lighting and the background; `None` goes back to
    /// the default sky.
    pub fn set_environment(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        image: Option<&HdrImage>,
    ) {
        if self.environment.set(device, queue, image, &mut self.mips) {
            self.rebind_frame(device);
        }
    }

    /// Uploads the meshes `scenes` use (and frees those no longer used).
    /// Call after edits, before drawing their draws. Draws may name the
    /// `subsets` in place of their primitives.
    pub fn sync_meshes<'a>(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scenes: impl Iterator<Item = &'a MeshScene>,
        subsets: &[FaceSubset],
    ) {
        self.cache
            .sync(device, queue, &mut self.mips, scenes, subsets);
    }

    /// Makes a pipeline that most meshes are drawn with ahead of the first
    /// one drawn, and says whether there was one left to make: called over
    /// some frames, while a file is read, it spares the first frame of the
    /// scene from compiling them all.
    pub fn warm_up(&mut self, device: &wgpu::Device) -> bool {
        self.pipelines.make_usual(device)
    }

    /// Records the scene's passes into `encoder`. `occluder_layout` is the
    /// splat renderer's [`crate::SplatRenderer::occluder_layout`].
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        frame: &SceneFrame,
        occluder_layout: &wgpu::BindGroupLayout,
    ) {
        self.pick.readback.start();
        if !frame.is_active() {
            self.drawn = Drawn::Nothing;
            self.pick.answer_nothing(frame);
            return;
        }
        let size = frame.viewport_px.map(|v| (v.round() as u32).max(1));
        if self.targets.as_ref().is_none_or(|t| t.size != size) {
            if let Some(old) = self.targets.take() {
                old.free();
            }
            self.targets = Some(Targets::new(device, size, occluder_layout, &self.post));
        }

        let eye = frame.view.inverse().w_axis.truncate();
        let draws = self.write_draws(device, queue, &frame.draws, eye);
        self.pipelines.make(device, &draws.items);
        self.highlights.prepare(device, frame, &draws.items);
        // See-through draws (last) go in a pass of their own, so the
        // splats behind them can be drawn before them.
        let (opaque, glass) = draws
            .items
            .split_at(draws.items.partition_point(|i| !i.key.blend));
        self.drawn = if glass.is_empty() {
            Drawn::Opaque
        } else {
            Drawn::Glass
        };
        let lighting = &frame.lighting;
        // The sun's map of splats and meshes, if `update_sun_shadows` keeps one.
        let shadow = match self.relight.sun.shown() {
            Some((_, shown)) => shown.clone(),
            None => self.render_shadow_map(queue, encoder, &draws, lighting.sun, &self.shadow.view),
        };

        let proj = reverse_depth(frame.proj);
        let camera = FrameCamera::new(frame.view, frame.proj);
        let uniform = self.frame_uniform(
            lighting,
            &shadow,
            &camera,
            frame.depth_range,
            frame.selection_color,
        );
        queue.write_buffer(&self.frame.buffer, 0, bytemuck::bytes_of(&uniform));
        self.post.write(queue, lighting, proj);

        let Some(targets) = &self.targets else {
            return;
        };
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("meshes"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &targets.color_ms,
                    depth_slice: None,
                    resolve_target: Some(&targets.color),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Discard,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &targets.depth_ms,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(0.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, &self.frame.bind_group, &[]);
            if frame.lighting.background != Background::None {
                pass.set_pipeline(&self.background_pipeline);
                pass.draw(0..3, 0..1);
            }
            // Contact shadows take many lookups a pixel: with the depth there
            // first, only for the surfaces seen.
            if self.contact_shadows.is_shown() {
                self.draw_items(&mut pass, draws::solid(opaque), &self.pipelines.depth);
            }
            self.draw_items(&mut pass, opaque, &self.pipelines.color);
            let draws = &self.draws.bind_group;
            self.highlights
                .draw(&mut pass, frame, opaque, &self.cache, draws);
        }
        let pick = self.pick.pixel(frame, size);
        let geometry = &frame.geometry;
        // Picks see the meshes alone: with geometry, the pixel is resolved
        // before it's drawn over.
        if !geometry.is_empty()
            && let Some(px) = pick
        {
            let linear = &targets.linear_view;
            self.post.resolve_depth(encoder, targets, linear, Some(px));
            self.pick.copy(encoder, targets, px);
        }
        let depth = &targets.depth_ms;
        self.geometry.prepare(
            device, queue, encoder, geometry, frame.view, proj, size, depth,
        );
        self.post
            .resolve_depth(encoder, targets, &targets.linear_view, None);
        if geometry.is_empty()
            && let Some(px) = pick
        {
            self.pick.copy(encoder, targets, px);
        }
        if glass.is_empty() {
            return;
        }
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("see-through meshes"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &targets.glass_ms,
                    depth_slice: None,
                    resolve_target: Some(&targets.glass),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Discard,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &targets.depth_ms,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, &self.frame.bind_group, &[]);
            self.draw_items(&mut pass, glass, &self.pipelines.color);
            self.highlights
                .draw(&mut pass, frame, glass, &self.cache, &self.draws.bind_group);
            // Then their depth, for the splats in front of them.
            self.draw_items(&mut pass, glass, &self.pipelines.depth);
        }
        self.post
            .resolve_depth(encoder, targets, &targets.glass_depth, None);
    }

    /// Draws the meshes and background into the viewport (whose area the
    /// pass's viewport must cover), if [`SceneRenderer::prepare`] drew any,
    /// under what it holds: after the splats.
    pub fn paint(&self, pass: &mut wgpu::RenderPass<'_>) {
        let Some(targets) = self
            .targets
            .as_ref()
            .filter(|_| self.drawn != Drawn::Nothing)
        else {
            return;
        };
        // The geometry is in front of the meshes and background: under the
        // splats, but over them.
        self.geometry.paint(pass);
        pass.set_pipeline(&self.post.composite);
        pass.set_bind_group(0, &targets.composite_bind_group, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Draws see-through plugin geometry ([`SceneFrame::geometry`]) over
    /// the splats: call last. Splats have no depth to test against,
    /// so it shows over all of them, hidden only by meshes and opaque
    /// geometry in front.
    pub fn paint_over(&self, pass: &mut wgpu::RenderPass<'_>) {
        if self.drawn != Drawn::Nothing {
            self.geometry.paint_over(pass);
        }
    }

    /// The mesh depth for the splat shader to test against, if meshes
    /// were drawn this frame. With see-through meshes
    /// ([`SceneRenderer::behind_glass`]), it keeps only the splats in front
    /// of them.
    pub fn occluder(&self) -> Option<&wgpu::BindGroup> {
        let targets = self
            .targets
            .as_ref()
            .filter(|_| self.drawn != Drawn::Nothing)?;
        Some(if self.drawn == Drawn::Glass {
            &targets.before_glass
        } else {
            &targets.occluder
        })
    }

    /// If see-through meshes were drawn this frame: an occluder keeping the
    /// splats between them and the surfaces behind them. Paint the splats
    /// with [`SceneRenderer::occluder`], then [`SceneRenderer::paint_glass`],
    /// then the splats again with this, so the meshes go between the two.
    /// Exact with one see-through surface in front of a pixel's splats;
    /// splats between two of them count as behind both.
    pub fn behind_glass(&self) -> Option<&wgpu::BindGroup> {
        self.targets
            .as_ref()
            .filter(|_| self.drawn == Drawn::Glass)
            .map(|t| &t.behind_glass)
    }

    /// Blends the see-through meshes under what the viewport holds: see
    /// [`SceneRenderer::behind_glass`].
    pub fn paint_glass(&self, pass: &mut wgpu::RenderPass<'_>) {
        let Some(targets) = self.targets.as_ref().filter(|_| self.drawn == Drawn::Glass) else {
            return;
        };
        pass.set_pipeline(&self.post.glass_composite);
        pass.set_bind_group(0, &targets.glass_composite_bind_group, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Once a pick ([`SceneFrame::pick`]) has been read back: the view depth
    /// of the mesh at that pixel, or `Some(None)` if there is none. Call
    /// every frame.
    pub fn poll_pick(&mut self, device: &wgpu::Device) -> Option<Option<f32>> {
        self.pick.poll(device)
    }

    /// Whether highlights can mark faces by bitset
    /// ([`HighlightFaces::Bits`]); else they need index lists.
    pub fn masks_faces(&self) -> bool {
        self.highlights.masks_faces()
    }

    /// The nearest face per pixel of `draws` (synced with
    /// [`SceneRenderer::sync_meshes`]) seen through `view_proj`: an image
    /// `size` pixels big, rows top to bottom, of [`FaceIdDraw::first`] plus
    /// the face's index in its primitive, or `u32::MAX` where none is seen,
    /// as `gw_core::faces::render_faces` makes it. Waits for the GPU, so
    /// `None` on the web; also if a primitive isn't synced, or is too big.
    pub fn render_face_ids(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        view_proj: Mat4,
        size: [u32; 2],
        draws: &[FaceIdDraw],
    ) -> Option<Vec<u32>> {
        if cfg!(target_arch = "wasm32") {
            return None;
        }
        self.face_ids
            .get_or_insert_with(|| face_ids::FaceIdRenderer::new(device))
            .render(device, queue, &self.cache, view_proj, size, draws)
    }
}

/// One uniform buffer's entry in a bind group layout.
fn uniform_entry(
    binding: u32,
    visibility: wgpu::ShaderStages,
    dynamic: bool,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: dynamic,
            min_binding_size: None,
        },
        count: None,
    }
}

/// Draws the environment behind the meshes, bound with the frame's group.
fn background_pipeline(
    device: &wgpu::Device,
    frame_layout: &wgpu::BindGroupLayout,
) -> wgpu::RenderPipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("background.wgsl"),
        source: wgpu::ShaderSource::Wgsl(BACKGROUND_SOURCE.into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("background"),
        bind_group_layouts: &[Some(frame_layout)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("background"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: Default::default(),
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::Always),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: wgpu::MultisampleState {
            count: SAMPLES,
            ..Default::default()
        },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(COLOR_FORMAT.into())],
        }),
        multiview_mask: None,
        cache: None,
    })
}

#[cfg(test)]
mod tests;
