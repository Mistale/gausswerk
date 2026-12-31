//! What the app keeps about the environment the scene is lit with, beyond
//! the map itself (the document's, `Snapshot::environment`; the Lighting
//! plugin captures one from the splats through `EditorContext::run_view_job`),
//! and how a new scene starts.

use std::path::PathBuf;
use std::sync::Arc;

use gw_core::environment::HdrImage;
use gw_core::lighting::LightingSettings;
use gw_core::mesh::Id;
use gw_core::{Document, UpAxis};

use super::GausswerkApp;

/// What the app works out from the environment map, kept between frames.
#[derive(Default)]
pub(super) struct EnvironmentState {
    /// The environment map's irradiance, for relighting splats.
    pub(super) irradiance: crate::lighting::IrradianceCache,
    pub(super) shadow_region: crate::lighting::ShadowRegion,
    pub(super) added_splats: crate::lighting::AddedSplats,
    /// The file a map was read from (natively), by the map's id: saved
    /// between sessions while the scene is lit with that map, and read again
    /// at start-up. Maps without a file of their own (the default sky, a
    /// capture from the splats, a project's, which the project keeps) have
    /// none.
    pub(super) file: Option<(Id, PathBuf)>,
    /// The last session's map's file, until it's read again at start-up.
    pub(super) reloading: Option<PathBuf>,
    /// The map the renderer has (`Some(None)`: the default sky; `None`:
    /// none handed over yet).
    pub(super) uploaded: Option<Option<Id>>,
}

/// How a file opened as a new scene starts: with the last scene's
/// environment and up axis, kept between sessions (a project has its own),
/// or as read without a scene; [`new_file_lighting`] says what of its
/// lighting.
#[derive(Default)]
pub(super) struct NewScene {
    /// The last scene's lighting, all of it.
    pub(super) lighting: LightingSettings,
    /// `None`: the default sky.
    pub(super) environment: Option<Arc<HdrImage>>,
    /// Which way was up. Files that aren't projects don't say, and one
    /// user's scans mostly come from the same tools.
    pub(super) up_axis: UpAxis,
}

impl NewScene {
    /// Starts new scenes lit as `doc` is, with the same axis up.
    pub(super) fn keep_from(&mut self, doc: &Document) {
        self.lighting = doc.lighting().clone();
        self.environment = doc.environment().cloned();
        self.up_axis = doc.up_axis();
    }
}

/// The lighting a file opened as a new scene starts with, after `last`:
/// the environment and how it's shown, which are the user's way of looking
/// at captures, carry over; what changes how the splats themselves look
/// (relighting, the sun, exposure, contact shadows) starts as the defaults,
/// so a capture opens looking as captured.
pub(super) fn new_file_lighting(last: &LightingSettings) -> LightingSettings {
    // Taken apart in full, so a new setting can't be left out of the choice.
    let LightingSettings {
        environment_intensity,
        environment_rotation,
        show_environment,
        background_blur,
        tone_mapping,
        sun: _,
        sun_azimuth: _,
        sun_elevation: _,
        sun_intensity: _,
        sun_color: _,
        shadows: _,
        exposure: _,
        exposure_splats: _,
        contact_shadows: _,
        contact_strength: _,
        contact_reach: _,
        relight: _,
        sky_occlusion: _,
    } = *last;
    LightingSettings {
        environment_intensity,
        environment_rotation,
        show_environment,
        background_blur,
        tone_mapping,
        ..LightingSettings::default()
    }
}

impl GausswerkApp {
    /// Reads the environment map the last session was lit with again, if
    /// its file is still there; forgets the file otherwise.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn reload_environment(&mut self, ctx: &eframe::egui::Context) {
        match self.environment.reloading.clone() {
            Some(path) if path.is_file() => {
                self.loader
                    .load_path(ctx, path, crate::loader::LoadMode::Environment);
            }
            _ => self.environment.reloading = None,
        }
    }

    /// The file to read the environment map from next session: the scene's
    /// map's, if it was read from one.
    pub(super) fn environment_file(&self) -> Option<PathBuf> {
        let id = self.scene_environment().map(|e| e.id);
        match &self.environment.file {
            Some((read, path)) if Some(*read) == id => Some(path.clone()),
            // Not read again yet: still the one to read.
            _ => self.environment.reloading.clone(),
        }
    }
}
