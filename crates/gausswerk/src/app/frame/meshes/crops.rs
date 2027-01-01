//! What crops leave of mesh layers, as the viewport draws it: in parts of
//! their primitives, as edits' previews are. Cut again only when what it's
//! cut from or by changes, so on each frame of a crop volume's drag.

use std::sync::Arc;

use glam::Mat4;
use gw_core::crop::Crop;
use gw_core::faces::{PlacedPrimitive, cropped_scene};
use gw_core::mesh::{Id, MeshScene};
use gw_core::{Document, Layer};

use super::{DrawnParts, ShownParts};

#[derive(Default)]
pub(crate) struct MeshCrops {
    /// The cropped mesh layers of the document.
    document: Vec<CroppedLayer>,
    /// Those a preview crops in another way, which show instead.
    previewed: Vec<CroppedLayer>,
    /// Scenes drawn in the place of a cropped layer's.
    scenes: Vec<CroppedScene>,
}

struct CroppedLayer {
    layer: usize,
    from: CutFrom,
    parts: Arc<DrawnParts>,
}

/// What a layer's parts are made from.
#[derive(PartialEq)]
struct CutFrom {
    /// `None` if none of its volumes is on.
    crop: Option<Crop>,
    scene: MeshScene,
    /// Its hidden faces, which the parts leave out.
    hidden: Vec<Id>,
}

struct CroppedScene {
    crop: Crop,
    scene: MeshScene,
    cropped: MeshScene,
}

impl CutFrom {
    /// For mesh layer `layer` of `doc`, cropped by `crop`.
    fn new(doc: &Document, layer: usize, crop: Option<&Crop>) -> Option<Self> {
        let scene = doc.layers()[layer].mesh_scene()?;
        let mut hidden = Vec::new();
        for (node, n) in scene.nodes.iter().enumerate() {
            let primitives = n.mesh.iter().flat_map(|m| &m.primitives);
            hidden.extend(primitives.filter_map(|p| {
                let key = PlacedPrimitive {
                    layer,
                    node,
                    primitive: p.id,
                };
                doc.faces().hidden.get(&key).map(|bits| bits.id)
            }));
        }
        Some(Self {
            crop: crop.filter(|c| c.is_on()).cloned(),
            scene: scene.clone(),
            hidden,
        })
    }
}

impl MeshCrops {
    /// Works out what the crops of `doc`'s mesh layers leave, and those of
    /// `previews`, layers as they show instead.
    pub(crate) fn sync(&mut self, doc: &Document, previews: &[(usize, Layer)]) {
        let mut before = std::mem::take(&mut self.document);
        before.append(&mut self.previewed);
        let mut cropped = |layer: usize, crop: Option<&Crop>| {
            let from = CutFrom::new(doc, layer, crop)?;
            let same = |c: &CroppedLayer| c.layer == layer && c.from == from;
            if let Some(at) = before.iter().position(same) {
                return Some(before.swap_remove(at));
            }
            let crop = from.crop.as_ref();
            let parts = crop.map_or_else(Vec::new, |crop| doc.cropped_faces(layer, crop));
            Some(CroppedLayer {
                layer,
                from,
                parts: Arc::new(DrawnParts::new(parts)),
            })
        };
        let layers = doc.layers().iter().enumerate();
        let layers = layers.filter(|(_, l)| !l.removed);
        self.document = layers
            .filter_map(|(i, l)| cropped(i, Some(l.crop.as_ref().filter(|c| c.is_on())?)))
            .collect();
        let previews = previews.iter().filter(|(i, l)| {
            let layer = &doc.layers()[*i];
            l.crop != layer.crop && l.mesh_scene() == layer.mesh_scene()
        });
        self.previewed = previews
            .filter_map(|(i, l)| cropped(*i, l.crop.as_ref()))
            .collect();
    }

    /// The cropped layers' parts, as previewed.
    pub(crate) fn shown(&self) -> Vec<ShownParts> {
        let previewed = |layer| self.previewed.iter().any(|p| p.layer == layer);
        let document = self.document.iter().filter(|c| !previewed(c.layer));
        document.chain(&self.previewed).map(in_place).collect()
    }

    /// The cropped layers' parts, as the document has them.
    pub(crate) fn of_document(&self) -> Vec<ShownParts> {
        self.document.iter().map(in_place).collect()
    }

    /// `scenes`, drawn in the place of their layers', as the layers' crops
    /// leave them: `crop_of` gives a layer's.
    pub(crate) fn crop_scenes<'a>(
        &mut self,
        scenes: Vec<(usize, MeshScene)>,
        crop_of: impl Fn(usize) -> Option<&'a Crop>,
    ) -> Vec<(usize, MeshScene)> {
        let mut before = std::mem::take(&mut self.scenes);
        let crop_scene = |(layer, scene): (usize, MeshScene)| {
            let Some(crop) = crop_of(layer).filter(|c| c.is_on()) else {
                return (layer, scene);
            };
            let same = |c: &CroppedScene| c.scene == scene && c.crop == *crop;
            let made = match before.iter().position(same) {
                Some(at) => before.swap_remove(at),
                None => CroppedScene {
                    cropped: cropped_scene(&scene, crop).unwrap_or_else(|| scene.clone()),
                    crop: crop.clone(),
                    scene,
                },
            };
            let cropped = made.cropped.clone();
            self.scenes.push(made);
            (layer, cropped)
        };
        scenes.into_iter().map(crop_scene).collect()
    }
}

fn in_place(layer: &CroppedLayer) -> ShownParts {
    ShownParts {
        parts: Arc::clone(&layer.parts),
        delta: Mat4::IDENTITY,
    }
}
