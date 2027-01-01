//! Changes to one part of a layer ([`LayerChange`]), as the edits that
//! change or add a layer hold them.

use glam::{Mat4, Vec3};

use super::{EditError, Made};
use crate::capture::{CaptureRef, LostCapture};
use crate::crop::Crop;
use crate::{
    Batch, ColorAdjust, ContactShadowSettings, Layer, LayerContent, SelectionChange, SetLayer,
    Snapshot, Trs, boxed,
};

/// One part of a layer to set ([`ChangeLayer`](super::Edit::ChangeLayer),
/// [`AddLayer`](super::Edit::AddLayer)). A part at a time, so that two edits
/// made from the same document, a rename and
/// a color, don't undo each other's change, and so that a new part of
/// [`Layer`] is a new kind of change rather than a change to every one.
#[derive(Clone, Debug, PartialEq)]
pub enum LayerChange {
    Name(String),
    Visible(bool),
    Transform(Trs),
    Adjust(ColorAdjust),
    ContactShadows(ContactShadowSettings),
    Relit(bool),
    /// Splat layers only: [`Layer::captured_light`], above 0.
    CapturedLight(f32),
    /// Splat layers only: [`Layer::light_baked`].
    LightBaked(bool),
    Crop(Option<Crop>),
    /// Splat layers only. The layer's lost capture ([`Layer::lost_capture`])
    /// goes, whether this puts another in its place or none.
    Capture(Option<CaptureRef>),
    /// Splat layers only: [`Layer::lost_capture`].
    LostCapture(LostCapture),
    /// Mesh layers only: a node of its scene shown or hidden.
    NodeVisible {
        node: usize,
        visible: bool,
    },
    /// Mesh layers only: a node's transform relative to its parent.
    NodeTransform {
        node: usize,
        local: Mat4,
    },
}

impl LayerChange {
    /// The command that sets the part on layer `index`. A new crop deselects
    /// the splats and faces it cuts away, as hiding does: left selected, they'd
    /// show up selected again once the crop changes.
    pub(super) fn command(self, doc: &Snapshot, name: &str, index: usize) -> Made {
        let old = doc.layers()[index].clone();
        let mut new = old.clone();
        self.set(&mut new, index)?;
        if new == old {
            return Ok(None);
        }
        let new_crop = new.crop.as_ref().filter(|_| new.crop != old.crop);
        let deselect = new_crop.and_then(|crop| {
            let (layer_of, positions) = (doc.layer_of(), &doc.splats().positions);
            SelectionChange::from_fn(name, doc, |i, selected| {
                let in_layer = usize::from(layer_of[i]) == index;
                selected && !(in_layer && !crop.keeps(Vec3::from(positions[i])))
            })
        });
        let deselect_faces =
            new_crop.and_then(|crop| crate::faces::deselect_cut(doc, name, index, crop));
        let set = SetLayer {
            name: name.into(),
            index,
            old,
            new,
        };
        let commands = [boxed(deselect), boxed(deselect_faces), boxed(Some(set))];
        Ok(Batch::of(name, commands.into_iter().flatten().collect()))
    }

    /// Sets the part, checked with its edit, on `layer`, which is (or will
    /// be) layer `index`.
    pub(super) fn set(self, layer: &mut Layer, index: usize) -> Result<(), EditError> {
        let splats_only = |layer: &Layer| {
            if layer.is_mesh() {
                Err(EditError::NotSplats(index))
            } else {
                Ok(())
            }
        };
        match self {
            Self::Name(name) => layer.name = name,
            Self::Visible(visible) => layer.visible = visible,
            Self::Transform(t) => layer.transform = t,
            Self::Adjust(adjust) => layer.adjust = adjust,
            Self::ContactShadows(settings) => layer.contact_shadows = settings,
            Self::Relit(relit) => layer.relit = relit,
            Self::CapturedLight(light) => {
                splats_only(layer)?;
                layer.captured_light = light;
            }
            Self::LightBaked(baked) => {
                splats_only(layer)?;
                layer.light_baked = baked;
            }
            Self::Crop(crop) => layer.crop = crop,
            Self::Capture(capture) => {
                splats_only(layer)?;
                layer.capture = capture;
                layer.lost_capture = None;
            }
            Self::LostCapture(lost) => {
                splats_only(layer)?;
                layer.capture = None;
                layer.lost_capture = Some(lost);
            }
            Self::NodeVisible { node, visible } => {
                scene_node(layer, index, node)?.visible = visible
            }
            Self::NodeTransform { node, local } => scene_node(layer, index, node)?.local = local,
        }
        Ok(())
    }
}

impl LayerChange {
    /// The parts of `layer` other than its name, content and plugin data,
    /// as changes: the `settings` of an [`AddLayer`](super::Edit::AddLayer) of a layer like it.
    pub fn settings_of(layer: &Layer) -> Vec<Self> {
        // Taken apart, so that a part added to `Layer` is added here too.
        let Layer {
            name: _,
            transform,
            visible,
            adjust,
            contact_shadows,
            relit,
            captured_light,
            light_baked,
            capture,
            lost_capture,
            crop,
            removed: _,
            content,
            plugin_data: _,
        } = layer;
        let mut parts = vec![
            Self::Visible(*visible),
            Self::Transform(*transform),
            Self::Adjust(*adjust),
            Self::ContactShadows(*contact_shadows),
            Self::Relit(*relit),
            Self::Crop(crop.clone()),
        ];
        if matches!(content, LayerContent::Splats) {
            parts.push(Self::CapturedLight(*captured_light));
            parts.push(Self::LightBaked(*light_baked));
            parts.push(match lost_capture {
                Some(lost) => Self::LostCapture(lost.clone()),
                None => Self::Capture(capture.clone()),
            });
        }
        parts
    }
}

fn scene_node(
    layer: &mut Layer,
    index: usize,
    node: usize,
) -> Result<&mut crate::mesh::MeshNode, EditError> {
    let LayerContent::Mesh(scene) = &mut layer.content else {
        return Err(EditError::NotMesh(index));
    };
    scene
        .nodes
        .get_mut(node)
        .ok_or(EditError::NoNode { layer: index, node })
}
