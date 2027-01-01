//! What a layer to add is besides its contents: the `new-layer` resource
//! that `add-layer` and `add-mesh-layer` take.

use std::mem::discriminant;

use gw_plugin_api::gw_core::crop::{Crop, CropVolume};
use gw_plugin_api::gw_core::{Edit, Layer, LayerChange, NewLayer};

use super::checks::placement;
use super::crop::CropVolumeCopy;
use crate::bindings::gausswerk::plugin::editing::HostNewLayer;
use crate::bindings::gausswerk::plugin::host::SettingValue;
use crate::bindings::gausswerk::plugin::types::{Quaternion, Vector};
use crate::engine::{self, HostResult, Resource};
use crate::host::State;
use crate::settings::layer::{self, LayerSettings};

/// The host's side of a `new-layer` handle.
#[expect(unreachable_pub, reason = "`bindgen!` re-exports it with `pub use`")]
pub struct LayerDraft {
    name: String,
    /// What's set, each part once.
    parts: Vec<LayerChange>,
    /// The parts with settings, as set so far.
    settings: LayerSettings,
    /// The first thing set that only splat layers have, if any: whether the
    /// layer is one is known once it's added.
    splats_only: Option<String>,
}

impl LayerDraft {
    fn new(name: String) -> Self {
        Self {
            name,
            parts: Vec::new(),
            settings: LayerSettings::of(&Layer::new("")),
            splats_only: None,
        }
    }

    /// Sets a part, in place of what it was set to before.
    fn set(&mut self, part: LayerChange) {
        self.parts
            .retain(|p| discriminant(p) != discriminant(&part));
        self.parts.push(part);
    }

    fn set_setting(&mut self, name: String, value: SettingValue) -> Result<(), String> {
        let part = layer::set(&mut self.settings, false, &name, value)?;
        self.set(part);
        if layer::splats_only(&name) {
            self.splats_only.get_or_insert(name);
        }
        Ok(())
    }

    fn set_crop(&mut self, volumes: Vec<CropVolume>) {
        let crop = (!volumes.is_empty()).then_some(Crop { volumes });
        self.set(LayerChange::Crop(crop));
    }

    /// The edit that adds the layer holding `content`, or why it can't be one
    /// of that.
    pub(super) fn holding(&self, content: NewLayer, select: bool) -> Result<Edit, String> {
        let meshes = matches!(content, NewLayer::Mesh(_));
        if let (true, Some(what)) = (meshes, &self.splats_only) {
            return Err(format!("a layer of meshes can't have {what}"));
        }
        Ok(Edit::AddLayer {
            name: self.name.clone(),
            content,
            settings: self.parts.clone(),
            select,
        })
    }
}

impl State {
    pub(super) fn layer_draft(
        &mut self,
        layer: &Resource<LayerDraft>,
    ) -> engine::Result<&mut LayerDraft> {
        Ok(self.table.get_mut(layer)?)
    }

    /// Copies of `volumes`.
    pub(super) fn crop_volumes(
        &self,
        volumes: &[Resource<CropVolumeCopy>],
    ) -> engine::Result<Vec<CropVolume>> {
        let copy = |volume: &Resource<CropVolumeCopy>| Ok(self.table.get(volume)?.0);
        volumes.iter().map(copy).collect()
    }
}

impl HostNewLayer for State {
    fn new(&mut self, name: String) -> engine::Result<Resource<LayerDraft>> {
        Ok(self.table.push(LayerDraft::new(name))?)
    }

    fn set_transform(
        &mut self,
        layer: Resource<LayerDraft>,
        translation: Vector,
        rotation: Quaternion,
        scale: Vector,
    ) -> HostResult {
        let layer = self.layer_draft(&layer)?;
        Ok(placement(translation, rotation, scale)
            .map(|placement| layer.set(LayerChange::Transform(placement))))
    }

    fn set_visible(&mut self, layer: Resource<LayerDraft>, visible: bool) -> engine::Result<()> {
        self.layer_draft(&layer)?.set(LayerChange::Visible(visible));
        Ok(())
    }

    fn set_setting(
        &mut self,
        layer: Resource<LayerDraft>,
        name: String,
        value: SettingValue,
    ) -> HostResult {
        Ok(self.layer_draft(&layer)?.set_setting(name, value))
    }

    fn set_crop(
        &mut self,
        layer: Resource<LayerDraft>,
        volumes: Vec<Resource<CropVolumeCopy>>,
    ) -> engine::Result<()> {
        let volumes = self.crop_volumes(&volumes)?;
        self.layer_draft(&layer)?.set_crop(volumes);
        Ok(())
    }

    fn drop(&mut self, layer: Resource<LayerDraft>) -> engine::Result<()> {
        self.table.delete(layer)?;
        Ok(())
    }
}
