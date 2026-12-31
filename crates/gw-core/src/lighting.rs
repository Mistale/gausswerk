//! The scene's lighting and background settings ([`LightingSettings`]) and
//! its environment map: part of the document ([`crate::Snapshot::lighting`],
//! [`crate::Snapshot::environment`]), changed by [`crate::Edit::SetLighting`]
//! and [`crate::Edit::SetEnvironment`] like the rest of it, so undo, the
//! unsaved mark and the locks of jobs cover them. They light meshes, and
//! splats where they're relit; contact shadows darken splats too.

use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::environment::{HdrImage, ToneMapping};

/// The scene's lighting and background ([`crate::Snapshot::lighting`]),
/// saved in projects. The environment map is kept apart
/// ([`crate::Snapshot::environment`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LightingSettings {
    pub environment_intensity: f32,
    /// Turn of the environment map around the up axis, in degrees.
    pub environment_rotation: f32,
    /// Show the environment map behind everything (else a solid color).
    pub show_environment: bool,
    /// Blur of the shown environment (0–1).
    pub background_blur: f32,
    pub sun: bool,
    /// Direction of the sun relative to the environment map, in degrees:
    /// azimuth 0 = the map's center, elevation 90 = straight up.
    pub sun_azimuth: f32,
    pub sun_elevation: f32,
    pub sun_intensity: f32,
    /// Linear RGB.
    pub sun_color: [f32; 3],
    pub shadows: bool,
    /// Exposure in stops (EV).
    pub exposure: f32,
    /// Index into [`ToneMapping::ALL`].
    pub tone_mapping: usize,
    /// The exposure applies to splats too, so both brighten together.
    pub exposure_splats: bool,
    /// Soft shadows from the sky between meshes and splats.
    pub contact_shadows: bool,
    /// How dark contact shadows get (0–1).
    pub contact_strength: f32,
    /// How far around the meshes and added splat layers things still block
    /// their sky, in their sizes (those that stand apart each count alone).
    pub contact_reach: f32,
    /// Relight the splats of relit layers with the environment and sun.
    pub relight: bool,
    /// Relit splats find how much of the sky they see.
    pub sky_occlusion: bool,
}

impl Default for LightingSettings {
    fn default() -> Self {
        Self {
            environment_intensity: 1.0,
            environment_rotation: 0.0,
            show_environment: false,
            background_blur: 0.0,
            sun: false,
            sun_azimuth: 45.0,
            sun_elevation: 50.0,
            sun_intensity: 3.0,
            sun_color: [1.0, 0.96, 0.9],
            shadows: true,
            exposure: 0.0,
            tone_mapping: 0,
            exposure_splats: true,
            contact_shadows: false,
            contact_strength: Self::CONTACT_STRENGTH,
            contact_reach: Self::CONTACT_REACH,
            relight: false,
            sky_occlusion: true,
        }
    }
}

impl LightingSettings {
    /// Contact shadows' default strength and reach (the renderer's defaults).
    pub const CONTACT_STRENGTH: f32 = 1.0;
    pub const CONTACT_REACH: f32 = 4.0;

    /// The tone mapping chosen.
    pub fn tone_mapping(&self) -> ToneMapping {
        ToneMapping::ALL
            .get(self.tone_mapping)
            .copied()
            .unwrap_or_default()
    }

    /// The splats' share of the exposure (a multiplier of linear light).
    pub fn splat_exposure(&self) -> f32 {
        if self.exposure_splats {
            self.exposure.exp2()
        } else {
            1.0
        }
    }

    /// Points the sun at the brightest part of `env` (usually its sun).
    pub fn match_sun_to(&mut self, env: &HdrImage) {
        let (azimuth, elevation) = env.brightest_direction();
        self.sun_azimuth = azimuth;
        self.sun_elevation = elevation;
        self.sun = true;
    }

    /// The direction towards the sun in world space, for a scene whose up
    /// direction is `up_frame`'s +Y (`gw_plugin_api::CameraFocus::up_frame`).
    pub fn sun_direction(&self, up_frame: Quat) -> Vec3 {
        let (azimuth, elevation) = (
            self.sun_azimuth.to_radians(),
            self.sun_elevation.to_radians(),
        );
        // In the environment map's frame: +Y up, azimuth 0 down -Z (the
        // map's center, as the renderer maps it).
        let in_map = Vec3::new(
            elevation.cos() * azimuth.sin(),
            elevation.sin(),
            -elevation.cos() * azimuth.cos(),
        );
        up_frame * Quat::from_rotation_y(self.environment_rotation.to_radians()) * in_map
    }

    /// Points the sun towards `direction` (world space, any length but
    /// zero): the azimuth and elevation that [`Self::sun_direction`] turns
    /// back into it.
    pub fn point_sun(&mut self, direction: Vec3, up_frame: Quat) {
        let to_map =
            Quat::from_rotation_y(-self.environment_rotation.to_radians()) * up_frame.inverse();
        let d = (to_map * direction).normalize_or_zero();
        if d == Vec3::ZERO {
            return;
        }
        self.sun_elevation = d.y.clamp(-1.0, 1.0).asin().to_degrees();
        // Straight up or down, any azimuth is right: keep the one there is.
        if d.x.hypot(d.z) > 1e-6 {
            self.sun_azimuth = d.x.atan2(-d.z).to_degrees();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pointing_the_sun_gives_back_its_direction() {
        let up_frame = Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
        let mut settings = LightingSettings {
            environment_rotation: 30.0,
            ..LightingSettings::default()
        };
        // Elevation 90: straight along the scene's up, which is +Z here.
        settings.sun_elevation = 90.0;
        assert!(settings.sun_direction(up_frame).abs_diff_eq(Vec3::Z, 1e-5));
        for direction in [Vec3::X, Vec3::new(1.0, -2.0, 0.5), Vec3::NEG_Y, Vec3::Z] {
            settings.point_sun(direction, up_frame);
            let back = settings.sun_direction(up_frame);
            assert!(
                back.abs_diff_eq(direction.normalize(), 1e-5),
                "{direction} {back}"
            );
        }
    }

    #[test]
    fn the_sun_matches_the_brightest_spot() {
        let mut settings = LightingSettings::default();
        let mut pixels = vec![[0.1; 3]; 64 * 32];
        // Row 8 of 32 is 45° up; column 48 of 64 is 90° to the right.
        pixels[8 * 64 + 48] = [100.0; 3];
        settings.match_sun_to(&HdrImage::new("sun", 64, 32, pixels));
        assert!(settings.sun);
        assert!(
            (settings.sun_azimuth - 92.8).abs() < 1.0,
            "{}",
            settings.sun_azimuth
        );
        assert!(
            (settings.sun_elevation - 42.2).abs() < 1.0,
            "{}",
            settings.sun_elevation
        );
    }
}
