//! How the Scene's lighting settings ([`LightingSettings`], the
//! document's) become the renderer's lights, and the lighting data worked out from
//! the scene: the environment's irradiance, and where the sun casts shadows
//! and layers added to a capture do.

use glam::{Mat3, Vec3};
use gw_core::bounds::{bulk_box, transformed_box};
use gw_core::environment::HdrImage;
use gw_core::lighting::LightingSettings;
use gw_core::mesh::Id;
use gw_render::relight::{IrradianceSh, irradiance_sh};
use gw_render::{Background, ContactShadows, LayerParams, Lighting, Relight, Sun, UpAxis};
use rayon::prelude::*;

/// Color behind everything when no environment is shown, in renders other
/// than the viewport's (which takes the theme's, [`Theme::viewport_background`]).
///
/// [`Theme::viewport_background`]: crate::theme::Theme::viewport_background
pub(crate) const BACKGROUND_GRAY: u8 = 20;

/// World direction → environment direction: the scene's up axis turned
/// to +Y, then the map's turn.
fn environment_rotation(settings: &LightingSettings, up: UpAxis) -> Mat3 {
    Mat3::from_rotation_y(-settings.environment_rotation.to_radians())
        * Mat3::from_quat(up.to_y_up())
}

/// The settings as the renderer takes them, for a scene whose up axis is `up`.
pub(crate) fn to_render(settings: &LightingSettings, up: UpAxis) -> Lighting {
    let rotation = environment_rotation(settings, up);
    Lighting {
        environment_intensity: settings.environment_intensity,
        environment_rotation: rotation,
        background: if settings.show_environment {
            Background::Environment {
                blur: settings.background_blur,
            }
        } else {
            Background::Solid
        },
        background_color: [f32::from(BACKGROUND_GRAY) / 255.0; 3],
        background_top: [f32::from(BACKGROUND_GRAY) / 255.0; 3],
        sun: settings.sun.then(|| Sun {
            // `to_y_up` turns the scene's up axis to +Y; its inverse +Y to it.
            direction: settings.sun_direction(up.to_y_up().inverse()),
            color: Vec3::from(settings.sun_color),
            intensity: settings.sun_intensity,
            shadows: settings.shadows,
        }),
        exposure: settings.exposure,
        tone_mapping: settings.tone_mapping(),
        contact_shadows: settings.contact_shadows.then_some(ContactShadows {
            strength: settings.contact_strength,
            reach: settings.contact_reach,
        }),
        // The app sets them from the document (`AddedSplats`, `ShadowRegion`).
        added_splats: Vec::new(),
        splat_shadow_region: None,
        unlit: false,
    }
}

/// The light to relight splats with, if they are relit. `environment` is
/// the environment map's irradiance; `region` (center, radius) is where sun
/// shadows and sky occlusion are worked out.
pub(crate) fn relight(
    settings: &LightingSettings,
    up: UpAxis,
    environment: &IrradianceSh,
    region: Option<(Vec3, f32)>,
) -> Option<Relight> {
    settings.relight.then(|| Relight {
        region,
        sun_shadows: settings.sun && settings.shadows,
        sky_occlusion: settings.sky_occlusion,
        ..Relight::new(&to_render(settings, up), environment)
    })
}

/// The environment map's irradiance, worked out again only when the map
/// changes.
#[derive(Default)]
pub(crate) struct IrradianceCache {
    /// For which map (`None`: the default sky), once worked out.
    cached: Option<(Option<Id>, IrradianceSh)>,
}

impl IrradianceCache {
    /// The irradiance of `env` (`None`: the default sky).
    pub(crate) fn get(&mut self, env: Option<&HdrImage>) -> &IrradianceSh {
        let id = env.map(|e| e.id);
        if self.cached.as_ref().is_none_or(|(cached, _)| *cached != id) {
            let sh = match env {
                Some(env) => irradiance_sh(env),
                None => irradiance_sh(&gw_render::scene::default_sky()),
            };
            self.cached = Some((id, sh));
        }
        // Just filled in if it was empty.
        &self.cached.as_ref().unwrap().1
    }
}

/// Where splats take part in the sun's shadows (cast on meshes, or on each
/// other while relit): a sphere around the bulk of
/// the scene (`framing::scene_sphere`), found again only when the document
/// changes.
#[derive(Default)]
pub(crate) struct ShadowRegion {
    key: Option<(Id, u64)>,
    sphere: Option<(Vec3, f32)>,
}

impl ShadowRegion {
    pub(crate) fn get(
        &mut self,
        doc: &gw_core::Document,
        sphere: impl FnOnce() -> Option<(Vec3, f32)>,
    ) -> Option<(Vec3, f32)> {
        let key = (doc.id(), doc.revision());
        if self.key != Some(key) {
            self.key = Some(key);
            self.sphere = sphere();
        }
        self.sphere
    }
}

/// Where splat layers cast contact shadows on the capture they were added to
/// ([`Lighting::added_splats`]). Finding out where a layer's splats lie goes
/// over all of them, so it's done only when the document changes; where the
/// layer stands is asked every frame, as it moves while it's dragged.
#[derive(Default)]
pub(crate) struct AddedSplats {
    key: Option<(Id, u64, Vec<usize>)>,
    /// Added layers, and the box around the bulk of each one's splats in its
    /// own space.
    boxes: Vec<(usize, (Vec3, Vec3))>,
}

impl AddedSplats {
    /// The world box around each of the layers of `doc` that are drawn as
    /// `layers` say and cast contact shadows as added ones; none while those
    /// are off.
    pub(crate) fn get(
        &mut self,
        doc: &gw_core::Document,
        layers: &[LayerParams],
        settings: &LightingSettings,
    ) -> Vec<(Vec3, Vec3)> {
        let casts =
            |l: &LayerParams| l.visible && l.contact_shadows.casts && !l.contact_shadows.captured;
        let added: Vec<usize> = (0..layers.len())
            .filter(|&i| casts(&layers[i]) && !doc.layers()[i].is_mesh())
            .collect();
        if added.is_empty() || !settings.contact_shadows {
            return Vec::new();
        }
        let key = (doc.id(), doc.revision(), added);
        if self.key.as_ref() != Some(&key) {
            self.boxes = splat_boxes(doc, &key.2);
            self.key = Some(key);
        }
        self.boxes
            .iter()
            .map(|&(layer, (lo, hi))| transformed_box(layers[layer].model, lo, hi))
            .collect()
    }
}

/// The box around the bulk of the drawn splats of each of `layers` that has
/// any, in the layer's space.
fn splat_boxes(doc: &gw_core::Document, layers: &[usize]) -> Vec<(usize, (Vec3, Vec3))> {
    let mut slots = vec![None; doc.layers().len()];
    for (slot, &layer) in layers.iter().enumerate() {
        slots[layer] = Some(slot);
    }
    let of_layers: Vec<(usize, Vec3)> = (0..doc.splats().len())
        .into_par_iter()
        .filter_map(|i| {
            let slot = slots[usize::from(doc.layer_of()[i])]?;
            doc.is_drawn(i)
                .then(|| (slot, doc.splats().positions[i].into()))
        })
        .collect();
    let mut points = vec![Vec::new(); layers.len()];
    for (slot, p) in of_layers {
        points[slot].push(p);
    }
    layers
        .iter()
        .zip(&points)
        .filter_map(|(&layer, points)| Some((layer, bulk_box(points)?)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sun_follows_up_axis() {
        let settings = LightingSettings {
            sun: true,
            sun_elevation: 90.0,
            ..Default::default()
        };
        // Straight up in the scene, whichever axis that is.
        for up in UpAxis::ALL {
            let sun = to_render(&settings, up).sun.unwrap();
            let scene_up = up.to_y_up().inverse() * Vec3::Y;
            assert!(sun.direction.abs_diff_eq(scene_up, 1e-5), "{up:?}");
        }
    }

    #[test]
    fn contact_shadow_defaults_are_the_renderers() {
        let defaults = ContactShadows::default();
        assert_eq!(LightingSettings::CONTACT_STRENGTH, defaults.strength);
        assert_eq!(LightingSettings::CONTACT_REACH, defaults.reach);
    }
}
