//! The settings `paint-splats` paints with: the `paint` resource.

use gw_plugin_api::gw_core::paint::{Paint, PaintMode};

use super::checks::color_from;
use crate::bindings::gausswerk::plugin::editing::HostPaint;
use crate::engine::{self, HostResult, Resource};
use crate::host::State;
use crate::registry::named;

/// The paint modes by name (see `paint.set-mode` in the WIT file).
pub(crate) fn paint_modes() -> [(&'static str, PaintMode); 2] {
    PaintMode::ALL.map(|mode| {
        let name = match mode {
            PaintMode::Paint => "paint",
            PaintMode::Tint => "tint",
        };
        (name, mode)
    })
}

/// The paint mode named `name`, for `paint` and `hit-preview`, or why
/// there's none.
pub(crate) fn paint_mode_named(name: &str) -> Result<PaintMode, String> {
    named(&paint_modes(), name).ok_or_else(|| format!("no paint mode `{name}`"))
}

/// The host's side of a `paint` handle: the settings it's been given.
#[expect(unreachable_pub, reason = "`bindgen!` re-exports it with `pub use`")]
pub struct PaintSettings(pub(super) Paint);

impl PaintSettings {
    /// Sets `value` if it's 0 to 1, with `set`.
    fn unit(
        &mut self,
        name: &str,
        value: f32,
        set: impl FnOnce(&mut Paint, f32),
    ) -> Result<(), String> {
        super::checks::unit(name, value).map(|value| set(&mut self.0, value))
    }
}

impl HostPaint for State {
    fn new(&mut self) -> engine::Result<Resource<PaintSettings>> {
        Ok(self.table.push(PaintSettings(Paint::default()))?)
    }

    fn set_color(
        &mut self,
        paint: Resource<PaintSettings>,
        color: Option<(f32, f32, f32)>,
    ) -> HostResult {
        let settings = self.table.get_mut(&paint)?;
        let Some(color) = color else {
            settings.0.recolor = false;
            return Ok(Ok(()));
        };
        Ok(color_from(color).map(|color| {
            settings.0.recolor = true;
            settings.0.color = color;
        }))
    }

    fn set_mode(&mut self, paint: Resource<PaintSettings>, mode: String) -> HostResult {
        let settings = self.table.get_mut(&paint)?;
        Ok(paint_mode_named(&mode).map(|mode| settings.0.mode = mode))
    }

    fn set_strength(&mut self, paint: Resource<PaintSettings>, strength: f32) -> HostResult {
        let settings = self.table.get_mut(&paint)?;
        Ok(settings.unit("strength", strength, |p, v| p.strength = v))
    }

    fn set_flatten(&mut self, paint: Resource<PaintSettings>, flatten: f32) -> HostResult {
        let settings = self.table.get_mut(&paint)?;
        Ok(settings.unit("flatten", flatten, |p, v| p.flatten = v))
    }

    fn set_opacity(&mut self, paint: Resource<PaintSettings>, opacity: Option<f32>) -> HostResult {
        let settings = self.table.get_mut(&paint)?;
        let Some(opacity) = opacity else {
            settings.0.set_opacity = false;
            return Ok(Ok(()));
        };
        Ok(settings.unit("opacity", opacity, |p, v| {
            p.set_opacity = true;
            p.opacity = v;
        }))
    }

    fn drop(&mut self, paint: Resource<PaintSettings>) -> engine::Result<()> {
        self.table.delete(paint)?;
        Ok(())
    }
}
