//! The 3D viewport: camera input (`navigation.rs`, `scrolling.rs`) and the egui paint callback
//! that draws the meshes, background, plugin geometry and splats.

use eframe::egui;
use eframe::egui_wgpu::{self, CallbackResources, CallbackTrait, ScreenDescriptor};
use gw_core::SelectionMode;
use gw_core::attributes::HistogramRequest;
use gw_core::paint::PaintPreview;
use gw_gpu_bake::mesh::Baker;
use gw_gpu_paint::PaintPreviews;
use gw_render::{
    FrameParams, FrameTints, GridFrame, GridRenderer, LayerParams, Lighting, MeshDraw, OrbitCamera,
    SceneFrame, SceneRenderer, SelectionRequest, SplatRenderer, ViewportDraw, ViewportTarget, wgpu,
};

use crate::app::SceneSplats;

mod held_keys;
mod navigation;
mod scrolling;
use self::navigation::GRID_REACH;
pub(crate) use self::navigation::{Navigation, NavigationSettings, approach, navigate};
pub(crate) use self::scrolling::ScrollWith;
#[cfg(target_arch = "wasm32")]
pub(crate) use self::scrolling::even_out_notches;

/// GPU state stored in egui-wgpu's `callback_resources` type map, which is the
/// only place a paint callback can reach long-lived GPU objects.
pub(crate) struct ViewportResources {
    pub renderer: SplatRenderer,
    pub splats: Option<SceneSplats>,
    /// Meshes, environment lighting and the background.
    pub scene: SceneRenderer,
    pub grid: GridRenderer,
    /// Bakes meshes of `scene` into splats.
    pub baker: Baker,
    /// What a paint stroke in progress makes of `splats`.
    pub paints: PaintPreviews,
    /// What the renderers above draw into, drawn onto the window.
    pub target: ViewportTarget,
    /// To ask for more frames while contact shadows are worked out. Kept
    /// here rather than in the callback, which must be `Send`: a `Context`
    /// isn't on the web.
    pub ctx: egui::Context,
}

/// User-facing render options, set from the View menu (rendered with
/// [`FrameParams::mip_filter`], [`FrameParams::rings`] and so on). In the
/// plugin API, so View menu items can change them.
pub(crate) use gw_plugin_api::ViewSettings;

/// One frame's draw request. egui runs `prepare`/`paint` later, during rendering.
struct ViewportCallback {
    frame: FrameParams,
    /// What `frame.recolor` is of.
    paint: Option<PaintPreview>,
    scene: SceneFrame,
    grid: Option<GridFrame>,
    histograms: Option<(HistogramRequest, Option<u16>)>,
    values: Option<gw_core::ShaderValues>,
}

impl ViewportCallback {
    /// Asks for a frame to go on with work that takes many: the next one, or
    /// while it waits for the user, one now and then to see if it still has to.
    fn go_on(&self, ctx: &egui::Context) {
        if self.scene.interacting {
            ctx.request_repaint_after(PAUSE);
        } else {
            ctx.request_repaint();
        }
    }
}

/// How long after the last turn of the wheel the user counts as done with it:
/// longer than between its notches.
const PAUSE: std::time::Duration = std::time::Duration::from_millis(250);

/// Whether the user is at it, if only holding still for a moment: a button,
/// finger or key is down, or the wheel was just turned.
fn interacting(ctx: &egui::Context) -> bool {
    ctx.input(|i| {
        i.pointer.any_down()
            || i.any_touches()
            || !i.keys_down.is_empty()
            || i.time_since_last_scroll() < PAUSE.as_secs_f32()
    })
}

impl CallbackTrait for ViewportCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        _screen: &ScreenDescriptor,
        encoder: &mut wgpu::CommandEncoder,
        resources: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        if let Some(res) = resources.get_mut::<ViewportResources>() {
            // Destructuring borrows each field on its own, so the scene can
            // be mutated while the splat renderer is read.
            let ViewportResources {
                renderer,
                splats,
                scene,
                baker: _,
                paints,
                grid,
                target,
                ctx,
            } = res;
            let mut splats = splats.as_mut().map(SceneSplats::sent_so_far);
            let busy = scene.update_contact_shadows(
                device,
                queue,
                encoder,
                &self.scene,
                splats.as_deref_mut().map(|s| (&*renderer, s)),
                &self.frame,
            );
            if busy {
                self.go_on(ctx);
            }
            scene.update_sun_shadows(
                device,
                queue,
                encoder,
                &self.scene,
                splats.as_deref_mut().map(|s| (&*renderer, s)),
                &self.frame,
            );
            let busy = scene.update_sky_light(
                device,
                queue,
                encoder,
                &self.scene,
                splats.as_deref_mut().map(|s| (&*renderer, s)),
                &self.frame,
            );
            if busy {
                self.go_on(ctx);
            }
            scene.prepare(
                device,
                queue,
                encoder,
                &self.scene,
                renderer.occluder_layout(),
            );
            if let Some(frame) = &self.grid {
                grid.prepare(queue, frame);
            }
            if let Some(splats) = &mut splats {
                let mut preview = paints.of(self.paint);
                let frame = &self.frame;
                renderer.prepare_previewed(device, queue, encoder, splats, frame, &mut preview);
                if let Some((request, layer)) = &self.histograms {
                    renderer.histograms(queue, encoder, splats, request, *layer);
                }
                if let Some(shader) = &self.values {
                    // The app asks for one at a time, so it isn't refused.
                    renderer.values(device, queue, encoder, splats, shader);
                }
            }
            // Everything is drawn here, into the float target; `paint` only
            // draws that onto the window.
            let size = target_size(self.frame.viewport_px);
            target.start(device, size);
            let draw = ViewportDraw {
                renderer,
                splats: splats.as_deref(),
                scene,
                grid: self.grid.is_some().then_some(&*grid),
            };
            draw.paint(encoder, target);
        }
        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        resources: &CallbackResources,
    ) {
        if let Some(res) = resources.get::<ViewportResources>() {
            res.target.paint(pass);
        }
    }
}

/// Reserves the rest of `ui` for the viewport.
pub(crate) fn allocate(ui: &mut egui::Ui) -> egui::Response {
    let rect = ui.available_rect_before_wrap();
    ui.allocate_rect(rect, egui::Sense::click_and_drag())
}

/// Everything the renderers need for one frame besides the camera.
#[derive(Default)]
pub(crate) struct FrameExtras {
    pub selection: Option<SelectionRequest>,
    pub selection_preview: Option<SelectionMode>,
    /// How the stroke in progress paints the splats it hit so far.
    pub paint_preview: Option<PaintPreview>,
    /// Don't highlight selected splats (see [`FrameParams::tint_selected`]).
    pub hide_selection: bool,
    /// See [`FrameTints::looks`].
    pub tints: Vec<gw_core::TintLook>,
    /// See [`FrameParams::selection_color`].
    pub selection_color: egui::Color32,
    pub layers: Vec<LayerParams>,
    /// See [`FrameParams::ghost_cut`].
    pub ghost_cut: Option<usize>,
    pub selection_transform: Option<glam::Mat4>,
    pub selection_lattice: Option<gw_core::lattice::Lattice>,
    /// See [`FrameParams::selection_soft`].
    pub selection_soft: Option<std::sync::Arc<gw_core::soft::SoftField>>,
    /// Pixel to find the depth at; see [`FrameParams::pick`].
    pub pick: Option<[f32; 2]>,
    /// See [`FrameParams::depth_range`].
    pub depth_range: Option<[f32; 2]>,
    pub mesh_draws: Vec<MeshDraw>,
    /// See [`SceneFrame::highlights`].
    pub face_highlights: Vec<gw_render::FaceHighlight>,
    pub lighting: Lighting,
    /// See [`FrameParams::exposure`].
    pub splat_exposure: f32,
    /// See [`FrameParams::relight`].
    pub relight: Option<gw_render::Relight>,
    /// Histograms of the splats' attributes to count this frame, over the
    /// splats of the layer given (the active one, where the selection lies).
    pub histograms: Option<(HistogramRequest, Option<u16>)>,
    /// A plugin's per-splat values to work out this frame.
    pub values: Option<gw_core::ShaderValues>,
    /// A plugin's colors for the splats (see [`FrameParams::colors`]).
    pub splat_colors: Option<gw_core::ShaderColors>,
    /// Plugins' lines, markers and meshes (see [`SceneFrame::geometry`]).
    pub geometry: gw_core::scene_geometry::SceneGeometry,
}

/// The view of the viewport `rect` as it's drawn into `render_rect`
/// ([`viewport_shape`]).
pub(crate) struct DrawnView {
    view: glam::Mat4,
    proj: glam::Mat4,
    viewport_px: [f32; 2],
    /// Pixel positions the GPU is given are the viewport's (`rect`'s): this
    /// moves them to where `rect` is in what's drawn.
    pub offset: [f32; 2],
}

impl DrawnView {
    /// Its camera, for a view of its own at the same size.
    pub(crate) fn camera(&self) -> gw_plugin_api::ViewCamera {
        let [width, height] = target_size(self.viewport_px);
        gw_plugin_api::ViewCamera {
            view: self.view,
            proj: self.proj,
            width,
            height,
        }
    }
}

/// The size of the target a view of `viewport_px` pixels is drawn into.
fn target_size(viewport_px: [f32; 2]) -> [u32; 2] {
    viewport_px.map(|v| v.round() as u32)
}

pub(crate) fn drawn_view(
    ppp: f32,
    rect: egui::Rect,
    render_rect: egui::Rect,
    camera: &OrbitCamera,
) -> DrawnView {
    let render_rect = drawn_rect(rect, render_rect);
    let proj = camera.projection_matrix(rect.width() / rect.height().max(1.0));
    let offset = (rect.min - render_rect.min) * ppp;
    DrawnView {
        view: camera.view_matrix(),
        proj: widen_projection(proj, rect, render_rect),
        viewport_px: [render_rect.width() * ppp, render_rect.height() * ppp],
        offset: [offset.x, offset.y],
    }
}

/// The paint callback that renders the meshes, background and splats of the
/// viewport `rect` into `render_rect`, which holds it: the same view drawn
/// past the viewport's edges (under the Floating theme's see-through
/// panels), what's in `rect` landing on the same pixels as it would drawn
/// into `rect` alone. The camera, tools and picking stay in `rect`'s terms.
pub(crate) fn viewport_shape(
    ctx: &egui::Context,
    rect: egui::Rect,
    render_rect: egui::Rect,
    camera: &OrbitCamera,
    settings: &ViewSettings,
    extras: FrameExtras,
) -> egui::Shape {
    let render_rect = drawn_rect(rect, render_rect);
    let DrawnView {
        view,
        proj,
        viewport_px,
        offset,
    } = drawn_view(ctx.pixels_per_point(), rect, render_rect, camera);
    let pick = extras.pick.map(|p| offset_px(p, offset));
    let selection = extras.selection.map(|request| SelectionRequest {
        shape: offset_shape(request.shape, offset),
        ..request
    });
    let [r, g, b, _] = extras.selection_color.to_array();
    let selection_color = glam::Vec3::from([r, g, b].map(f32::from)) / 255.0;
    let scene = SceneFrame {
        view,
        proj,
        viewport_px,
        draws: extras.mesh_draws,
        lighting: extras.lighting,
        pick,
        highlights: extras.face_highlights,
        selection_color,
        depth_range: extras.depth_range,
        geometry: extras.geometry,
        interacting: interacting(ctx),
    };
    let histograms = extras.histograms;
    let values = extras.values;
    let grid = settings.grid.then(|| GridFrame {
        view,
        proj,
        up: camera.up,
        mesh_occlusion: scene.is_active(),
        // A few times the view's distance: zooming out shows more of it.
        focus: Some((camera.target, camera.distance * GRID_REACH)),
    });
    let frame = FrameParams {
        view,
        proj,
        viewport_px,
        max_sh_degree: settings.max_sh_degree,
        mip_filter: settings.mip_filter,
        selection,
        selection_preview: extras.selection_preview,
        recolor: (extras.paint_preview.as_ref())
            .filter(|p| p.look.is_none())
            .map(gw_gpu_paint::recolor),
        tint_selected: !extras.hide_selection,
        selection_color,
        only_selected: false,
        rings: settings.rings,
        tint_locked: settings.tint_locked,
        ghost_cut: extras.ghost_cut,
        tints: FrameTints {
            looks: extras.tints,
            stroke: extras.paint_preview.and_then(|p| p.look),
            pixels_per_point: ctx.pixels_per_point(),
        },
        layers: extras.layers,
        selection_transform: extras.selection_transform,
        selection_lattice: extras.selection_lattice,
        selection_soft: extras.selection_soft,
        pick,
        depth_range: extras.depth_range,
        mesh_occlusion: scene.is_active(),
        exposure: extras.splat_exposure,
        relight: extras.relight,
        grid_plane: grid.as_ref().map(GridFrame::plane),
        colors: extras.splat_colors,
    };
    egui_wgpu::Callback::new_paint_callback(
        render_rect,
        ViewportCallback {
            frame,
            paint: extras.paint_preview,
            scene,
            grid,
            histograms,
            values,
        },
    )
    .into()
}

/// `proj`, the camera's projection for the viewport `rect`, widened to
/// draw all of `render_rect` (which holds `rect`): an off-center frustum
/// with the same focal length, so what's in `rect` lands on the same pixels
/// as with `proj` drawn into `rect` alone. `proj` itself if they're the same.
fn widen_projection(proj: glam::Mat4, rect: egui::Rect, render_rect: egui::Rect) -> glam::Mat4 {
    if render_rect == rect {
        return proj;
    }
    let center = rect.center();
    let half = (rect.size() * 0.5).max(egui::vec2(0.5, 0.5));
    // `render_rect`'s edges in `rect`'s normalized device coordinates (y up).
    let (left, right) = (
        (render_rect.left() - center.x) / half.x,
        (render_rect.right() - center.x) / half.x,
    );
    let (bottom, top) = (
        (center.y - render_rect.bottom()) / half.y,
        (center.y - render_rect.top()) / half.y,
    );
    // Maps [left, right] × [bottom, top] onto [-1, 1]², in clip space
    // (so times w): x' = (2x − (right + left)·w) / (right − left).
    let squeeze = glam::Mat4::from_cols(
        glam::Vec4::new(2.0 / (right - left), 0.0, 0.0, 0.0),
        glam::Vec4::new(0.0, 2.0 / (top - bottom), 0.0, 0.0),
        glam::Vec4::Z,
        glam::Vec4::new(
            -(right + left) / (right - left),
            -(top + bottom) / (top - bottom),
            0.0,
            1.0,
        ),
    );
    squeeze * proj
}

/// Where the view of the viewport `rect` is drawn: `render_rect` if it
/// holds all of it, else `rect` itself.
pub(crate) fn drawn_rect(rect: egui::Rect, render_rect: egui::Rect) -> egui::Rect {
    if render_rect.contains_rect(rect) {
        render_rect
    } else {
        rect
    }
}

fn offset_px(p: [f32; 2], offset: [f32; 2]) -> [f32; 2] {
    [p[0] + offset[0], p[1] + offset[1]]
}

/// `shape`, in viewport pixels, moved by `offset` pixels.
fn offset_shape(shape: gw_core::SelectionShape, offset: [f32; 2]) -> gw_core::SelectionShape {
    use gw_core::SelectionShape as S;
    if offset == [0.0, 0.0] {
        return shape;
    }
    let at = |p| offset_px(p, offset);
    match shape {
        S::Lasso(points) => S::Lasso(points.iter().map(|&p| at(p)).collect()),
        S::Rect { min, max } => S::Rect {
            min: at(min),
            max: at(max),
        },
        S::Capsule { a, b, radius } => S::Capsule {
            a: at(a),
            b: at(b),
            radius,
        },
        S::Click { at: p, behind } => S::Click { at: at(p), behind },
        // Not in the view: wherever the splats are.
        S::Attributes(_) | S::Shader(_) => shape,
    }
}

#[cfg(test)]
mod tests {
    use glam::{Mat4, Vec3, Vec4};

    use super::*;

    /// Pixel position (from `rect`'s or `render_rect`'s top left) of a
    /// view-space point.
    fn pixel(proj: Mat4, p: Vec3, size: egui::Vec2) -> egui::Vec2 {
        let clip = proj * Vec4::new(p.x, p.y, p.z, 1.0);
        let ndc = clip.truncate() / clip.w;
        egui::vec2((ndc.x + 1.0) * 0.5 * size.x, (1.0 - ndc.y) * 0.5 * size.y)
    }

    #[test]
    fn widened_projection_keeps_the_viewport_s_pixels() {
        let rect = egui::Rect::from_min_size(egui::pos2(300.0, 60.0), egui::vec2(800.0, 500.0));
        let render_rect =
            egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1400.0, 900.0));
        let points = [
            Vec3::new(0.0, 0.0, -5.0),
            Vec3::new(1.5, -0.7, -3.0),
            Vec3::new(-4.0, 2.0, -9.0),
        ];
        for proj in [
            glam::camera::rh::proj::directx::perspective(0.9, 1.6, 0.1, 100.0),
            glam::camera::rh::proj::directx::orthographic(-4.0, 4.0, -2.5, 2.5, 0.1, 100.0),
        ] {
            let wide = widen_projection(proj, rect, render_rect);
            for p in points {
                let inside = pixel(proj, p, rect.size()) + (rect.min - render_rect.min);
                let drawn = pixel(wide, p, render_rect.size());
                assert!((inside - drawn).length() < 1e-2, "{inside:?} vs {drawn:?}");
                // Depth doesn't change.
                let (a, b) = (proj * p.extend(1.0), wide * p.extend(1.0));
                assert!((a.z / a.w - b.z / b.w).abs() < 1e-6);
            }
        }
        assert_eq!(widen_projection(Mat4::IDENTITY, rect, rect), Mat4::IDENTITY);
    }
}
