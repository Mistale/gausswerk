//! The host's side of `tool-control`: the resources a tool's calls are
//! lent (a stroke's step, its hit preview and hits, the surface pick and
//! the plane fitted around it), which the plugin reads and answers through.

use gw_plugin_api::glam::{self, Mat4, Vec3};
use gw_plugin_api::gw_core::paint::{Paint, PaintPreview};
use gw_plugin_kit::plane::{FitError, face_at, fit_surface};

use super::stroke::check_shape;
use super::{
    HitPreview, Hits, LentHits, LentPick, NOT_NOW, PickRequest, StrokeRequest, StrokeRules,
    StrokeStep, SurfaceFitHandle,
};
use crate::bindings::gausswerk::plugin::tool_control::{self, GizmoTransform, ScreenShape};
use crate::bindings::gausswerk::plugin::types::{FaceBits, FaceRef, SelectionMode as WitMode};
use crate::bindings::gausswerk::plugin::viewport::InputKind;
use crate::edit::checks::{color_from, unit};
use crate::engine;
use crate::engine::{HostResult, Resource, format_err};
use crate::gizmo::{self, GizmoHandle, Request};
use crate::host::{self, State};
use crate::tint::LookDraft;
use crate::viewport::Camera;

impl tool_control::Host for State {
    fn pick_surface(&mut self, (x, y): (f32, f32), tag: u32) -> HostResult {
        let change = match (&self.view.input, &self.tool.pick) {
            (Some(input), _) => !matches!(
                input.kind,
                InputKind::Hover | InputKind::Drag | InputKind::Leave
            ),
            // Asked while hearing another pick: as that one was.
            (None, Some((asked, _))) => asked.change,
            (None, None) => true,
        };
        let state = &mut self.tool;
        Ok(if !state.open {
            Err(NOT_NOW.into())
        } else if !(x.is_finite() && y.is_finite()) {
            Err("a pixel that isn't a number".into())
        } else {
            state.asked.pick = Some(PickRequest {
                at: [x, y],
                tag,
                change,
            });
            Ok(())
        })
    }

    fn stroke(&mut self, shape: ScreenShape, mode: WitMode) -> HostResult<Resource<StrokeStep>> {
        let state = &mut self.tool;
        if !state.open {
            return Ok(Err(NOT_NOW.into()));
        }
        if let Err(why) = check_shape(&shape) {
            return Ok(Err(why));
        }
        state.strokes += 1;
        state.asked.stroke = Some(StrokeRequest {
            shape,
            mode: mode.into(),
            begin: false,
            finish: false,
            rules: StrokeRules::default(),
            behind: 0,
        });
        // A new stroke's preview is asked for with it.
        state.asked.preview = None;
        Ok(Ok(Resource::new_own(state.strokes)))
    }

    fn show_gizmo(&mut self, transform: GizmoTransform) -> HostResult<Resource<GizmoHandle>> {
        let state = &mut self.tool;
        Ok(match state.gizmo_refused() {
            Some(why) => Err(why.into()),
            None => gizmo::check(&transform).map(|spec| {
                state.asked.gizmo = Some(Request::Show(spec));
                Resource::new_own(0)
            }),
        })
    }

    fn hide_gizmo(&mut self) -> HostResult {
        let state = &mut self.tool;
        Ok(match state.gizmo_refused() {
            Some(why) => Err(why.into()),
            None => {
                state.asked.gizmo = Some(Request::Hide);
                Ok(())
            }
        })
    }

    fn redraw(&mut self) -> HostResult {
        let state = &mut self.tool;
        Ok(match state.open {
            true => {
                state.asked.redraw = true;
                Ok(())
            }
            false => Err(NOT_NOW.into()),
        })
    }
}

impl tool_control::HostStrokeStep for State {
    fn begin(&mut self, step: Resource<StrokeStep>) -> engine::Result<()> {
        if let Some(stroke) = self.tool.stroke(&step)? {
            stroke.begin = true;
        }
        Ok(())
    }

    fn finish(&mut self, step: Resource<StrokeStep>) -> engine::Result<()> {
        if let Some(stroke) = self.tool.stroke(&step)? {
            stroke.finish = true;
        }
        Ok(())
    }

    fn for_tool(&mut self, step: Resource<StrokeStep>) -> engine::Result<()> {
        if let Some(stroke) = self.tool.stroke(&step)? {
            stroke.rules.for_tool = true;
        }
        Ok(())
    }

    fn with_faces(&mut self, step: Resource<StrokeStep>) -> engine::Result<()> {
        if let Some(stroke) = self.tool.stroke(&step)? {
            stroke.rules.with_faces = true;
        }
        Ok(())
    }

    fn on_surface(&mut self, step: Resource<StrokeStep>) -> engine::Result<()> {
        if let Some(stroke) = self.tool.stroke(&step)? {
            stroke.rules.on_surface = true;
        }
        Ok(())
    }

    fn set_behind(&mut self, step: Resource<StrokeStep>, count: u32) -> HostResult {
        let Some(stroke) = self.tool.stroke(&step)? else {
            return Ok(Err("another stroke was asked for since".into()));
        };
        if !matches!(stroke.shape, ScreenShape::Click(_)) {
            return Ok(Err("only a click takes a splat behind another".into()));
        }
        stroke.behind = count;
        Ok(Ok(()))
    }

    fn preview(&mut self, step: Resource<StrokeStep>) -> HostResult<Resource<HitPreview>> {
        let Some(stroke) = self.tool.stroke(&step)? else {
            return Ok(Err("another stroke was asked for since".into()));
        };
        if !(stroke.begin && stroke.rules.for_tool) {
            return Ok(Err(
                "only the step that begins a stroke for the tool is previewed".into(),
            ));
        }
        self.tool.asked.preview = Some(PaintPreview::new(Paint::default()));
        Ok(Ok(Resource::new_own(0)))
    }

    fn drop(&mut self, _: Resource<StrokeStep>) -> engine::Result<()> {
        Ok(())
    }
}

impl tool_control::HostHitPreview for State {
    fn set_color(&mut self, _: Resource<HitPreview>, color: Option<(f32, f32, f32)>) -> HostResult {
        let paint = &mut self.tool.preview()?.paint;
        let Some(color) = color else {
            paint.recolor = false;
            return Ok(Ok(()));
        };
        Ok(color_from(color).map(|color| {
            paint.recolor = true;
            paint.color = color;
        }))
    }

    fn set_mode(&mut self, _: Resource<HitPreview>, mode: String) -> HostResult {
        let paint = &mut self.tool.preview()?.paint;
        Ok(crate::edit::paint::paint_mode_named(&mode).map(|mode| paint.mode = mode))
    }

    fn set_strength(&mut self, _: Resource<HitPreview>, strength: f32) -> HostResult {
        let paint = &mut self.tool.preview()?.paint;
        Ok(unit("strength", strength).map(|v| paint.strength = v))
    }

    fn set_flatten(&mut self, _: Resource<HitPreview>, flatten: f32) -> HostResult {
        let paint = &mut self.tool.preview()?.paint;
        Ok(unit("flatten", flatten).map(|v| paint.flatten = v))
    }

    fn set_opacity(&mut self, _: Resource<HitPreview>, opacity: Option<f32>) -> HostResult {
        let paint = &mut self.tool.preview()?.paint;
        let Some(opacity) = opacity else {
            paint.set_opacity = false;
            return Ok(Ok(()));
        };
        Ok(unit("opacity", opacity).map(|v| {
            paint.set_opacity = true;
            paint.opacity = v;
        }))
    }

    fn set_only_selected(&mut self, _: Resource<HitPreview>, on: bool) -> engine::Result<()> {
        self.tool.preview()?.only_selected = on;
        Ok(())
    }

    fn set_look(&mut self, _: Resource<HitPreview>, look: Resource<LookDraft>) -> HostResult {
        let look = self.table.get(&look)?.look();
        let preview = self.tool.preview()?;
        Ok(look.map(|look| preview.look = Some(look)))
    }

    fn drop(&mut self, _: Resource<HitPreview>) -> engine::Result<()> {
        Ok(())
    }
}

impl tool_control::HostSurfacePick for State {
    fn tag(&mut self, _: Resource<LentPick>) -> engine::Result<u32> {
        Ok(lent_pick(self)?.0.tag)
    }

    fn at(&mut self, _: Resource<LentPick>) -> engine::Result<(f32, f32)> {
        let [x, y] = lent_pick(self)?.0.at;
        Ok((x, y))
    }

    fn point(&mut self, _: Resource<LentPick>) -> engine::Result<Option<(f32, f32, f32)>> {
        Ok(lent_pick(self)?.1.map(|p| (p.x, p.y, p.z)))
    }

    fn face(&mut self, _: Resource<LentPick>) -> engine::Result<Option<FaceRef>> {
        let Some(at) = lent_pick(self)?.1 else {
            return Ok(None);
        };
        let camera = self.tool.pick_camera.as_ref();
        let Some(within) = camera.and_then(|camera| world_radius(camera, at, FACE_REACH)) else {
            return Ok(None);
        };
        // As in `fit`: a tool's calls are lent the app's document.
        Ok(host::DOCUMENT.with(|doc| {
            let (key, triangle) = face_at(doc, at, within)?;
            Some(FaceRef {
                layer: key.layer as u32,
                node: key.node as u32,
                primitive: host::number_of(doc, &key)?,
                triangle: triangle as u32,
            })
        }))
    }

    fn eye(&mut self, _: Resource<LentPick>) -> engine::Result<(f32, f32, f32)> {
        lent_pick(self)?;
        let camera = self.tool.pick_camera.as_ref();
        let view = camera.map_or(Mat4::IDENTITY, |c| Mat4::from_cols_array(&c.view));
        Ok(view.inverse().w_axis.truncate().into())
    }

    fn fit(
        &mut self,
        _: Resource<LentPick>,
        radius: f32,
    ) -> HostResult<Resource<SurfaceFitHandle>> {
        let Some(at) = lent_pick(self)?.1 else {
            return Ok(Err("Nothing solid there".into()));
        };
        if !(radius.is_finite() && radius > 0.0) {
            return Ok(Err(format!("a radius of {radius}")));
        }
        let world = self
            .tool
            .pick_camera
            .as_ref()
            .and_then(|camera| world_radius(camera, at, radius));
        let Some(world) = world else {
            return Ok(Err(FitError::TooFew.message().into()));
        };
        // Picks are answered in tools' calls, which are lent the app's
        // document, never a job's copy.
        let fit = host::DOCUMENT.with(|doc| fit_surface(doc, at, world));
        Ok(match fit {
            Ok(fit) => Ok(self.table.push(SurfaceFitHandle(fit))?),
            Err(why) => Err(why.message().into()),
        })
    }

    fn drop(&mut self, _: Resource<LentPick>) -> engine::Result<()> {
        Ok(())
    }
}

/// The `radius` ([`face_at`]) a picked point's face is looked for with, in
/// points on screen: as the built-in tools fit a plane around a click.
const FACE_REACH: f32 = 25.0;

fn lent_pick(state: &State) -> engine::Result<&(PickRequest, Option<Vec3>)> {
    state
        .tool
        .pick
        .as_ref()
        .ok_or_else(|| format_err!("a `surface-pick` is only lent during `picked`"))
}

impl tool_control::HostSurfaceFit for State {
    fn point(&mut self, fit: Resource<SurfaceFitHandle>) -> engine::Result<(f32, f32, f32)> {
        Ok(self.table.get(&fit)?.0.plane.point.into())
    }

    fn normal(&mut self, fit: Resource<SurfaceFitHandle>) -> engine::Result<(f32, f32, f32)> {
        Ok(self
            .table
            .get(&fit)?
            .0
            .plane
            .normal
            .normalize_or_zero()
            .into())
    }

    fn radius(&mut self, fit: Resource<SurfaceFitHandle>) -> engine::Result<f32> {
        Ok(self.table.get(&fit)?.0.radius)
    }

    fn samples(&mut self, fit: Resource<SurfaceFitHandle>) -> engine::Result<u32> {
        Ok(self.table.get(&fit)?.0.samples as u32)
    }

    fn on_mesh(&mut self, fit: Resource<SurfaceFitHandle>) -> engine::Result<bool> {
        Ok(self.table.get(&fit)?.0.mesh)
    }

    fn drop(&mut self, fit: Resource<SurfaceFitHandle>) -> engine::Result<()> {
        self.table.delete(fit)?;
        Ok(())
    }
}

/// `points` on screen as a length in the scene at `at`, as `camera` sees
/// it; `None` if it can't see `at`.
fn world_radius(camera: &Camera, at: Vec3, points: f32) -> Option<f32> {
    let view = Mat4::from_cols_array(&camera.view);
    let clip = Mat4::from_cols_array(&camera.proj) * view;
    let (width, height) = camera.size;
    let pixel = |p: Vec3| {
        let c = clip * p.extend(1.0);
        (c.w > 0.0).then(|| glam::Vec2::new(c.x / c.w * width, c.y / c.w * height) * 0.5)
    };
    // A short step along the camera's right, measured on screen.
    let to_camera = view.inverse();
    let right = to_camera.x_axis.truncate().normalize_or_zero();
    let step = at.distance(to_camera.w_axis.truncate()).max(1e-6) * 0.01;
    let per_unit = pixel(at)?.distance(pixel(at + right * step)?) / step;
    (per_unit > 1e-9).then_some(points * camera.pixels_per_point / per_unit)
}

impl tool_control::HostStrokeHits for State {
    fn count(&mut self, _: Resource<LentHits>) -> engine::Result<u32> {
        Ok(lent_hits(self)?.splats.len() as u32)
    }

    fn indices(
        &mut self,
        _: Resource<LentHits>,
        start: u32,
        count: u32,
    ) -> engine::Result<Vec<u32>> {
        let hits = &lent_hits(self)?.splats;
        Ok(hits[host::span(start, count, hits.len())].to_vec())
    }

    fn faces(&mut self, _: Resource<LentHits>) -> engine::Result<Vec<FaceBits>> {
        Ok(lent_hits(self)?.faces.clone())
    }

    fn drop(&mut self, _: Resource<LentHits>) -> engine::Result<()> {
        Ok(())
    }
}

fn lent_hits(state: &State) -> engine::Result<&Hits> {
    state
        .tool
        .hits
        .as_ref()
        .ok_or_else(|| format_err!("a `stroke-hits` is only lent during `hits`"))
}
