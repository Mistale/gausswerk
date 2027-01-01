//! Which faces of meshes an edit is about, from the numbers a plugin knows
//! them by: the app names a primitive by its id, so an edit made after the
//! mesh changed misses it rather than landing on what took its number.

use std::collections::hash_map::Entry;

use gw_plugin_api::gw_core::bits::bit;
use gw_plugin_api::gw_core::faces::FaceHits;
use gw_plugin_api::gw_core::mesh::Primitive;
use gw_plugin_api::gw_core::paint::FacePaint;
use gw_plugin_api::gw_core::{Edit, Faces, Snapshot};

use super::paint::PaintSettings;
use crate::bindings::gausswerk::plugin::types::{FaceBits, FaceSet};
use crate::engine::{HostResult, Resource};
use crate::host::{State, placed, primitive_of, with_document};

/// The faces `set` names.
pub(crate) fn which(set: FaceSet) -> HostResult<Faces> {
    Ok(Ok(match set {
        FaceSet::Faces(faces) => match with_document(|doc| hits(doc, faces))? {
            Ok(hits) => Faces::Hits(hits),
            Err(why) => return Ok(Err(why)),
        },
        FaceSet::All => Faces::All,
        FaceSet::Selected => Faces::Selected,
        FaceSet::Unselected => Faces::Unselected,
        FaceSet::Layer(layer) => match crate::app_control::live_layer(layer)? {
            Ok(layer) => Faces::Layer(layer),
            Err(why) => return Ok(Err(why)),
        },
    }))
}

/// `faces` by the app's ids, without the bits past the last triangle.
fn hits(doc: &Snapshot, faces: Vec<FaceBits>) -> Result<FaceHits, String> {
    let mut hits = FaceHits::new();
    for face in faces {
        let (key, part) =
            placed(doc, face.layer, face.node, face.primitive).ok_or_else(|| missing(&face))?;
        let triangles = part.triangles as usize;
        let mut words = face.bits;
        words.resize(triangles.div_ceil(32), 0);
        if let (Some(last), rest @ 1..) = (words.last_mut(), triangles % 32) {
            *last &= (1 << rest) - 1;
        }
        match hits.entry(key) {
            Entry::Vacant(entry) => drop(entry.insert(words)),
            Entry::Occupied(mut entry) => {
                let known = entry.get_mut().iter_mut();
                known.zip(words).for_each(|(known, word)| *known |= word);
            }
        }
    }
    Ok(hits)
}

fn missing(face: &FaceBits) -> String {
    let FaceBits {
        layer,
        node,
        primitive,
        ..
    } = face;
    format!("layer {layer} has no node {node} with a primitive {primitive}")
}

/// Paint all over the faces of `faces` that can be selected, for the
/// vertices of `doc`'s primitives.
fn paints(doc: &Snapshot, faces: Vec<FaceBits>) -> Result<Vec<FacePaint>, String> {
    let mut paints = Vec::new();
    let placed = doc.placed_primitives();
    for (key, mut words) in hits(doc, faces)? {
        let blocked = placed
            .iter()
            .find(|p| p.key == key)
            .and_then(|p| doc.blocked_faces(p));
        for (word, blocked) in words.iter_mut().zip(blocked.iter().flatten()) {
            *word &= !blocked;
        }
        let primitive = primitive_of(doc, &key).ok_or("the primitive is gone")?;
        paints.push(FacePaint {
            key,
            weights: weights(primitive, &words),
            only: Some(words),
        });
    }
    Ok(paints)
}

/// Full weight for the corners of the triangles in `words`, none elsewhere.
fn weights(primitive: &Primitive, words: &[u32]) -> Vec<f32> {
    let mut weights = vec![0.0; primitive.positions.len()];
    let triangles = primitive.indices.as_chunks::<3>().0;
    for (t, corners) in triangles.iter().enumerate() {
        if bit(words, t) {
            corners.iter().for_each(|&v| weights[v as usize] = 1.0);
        }
    }
    weights
}

impl State {
    pub(super) fn paint_named_faces(
        &mut self,
        faces: Vec<FaceBits>,
        paint: &Resource<PaintSettings>,
        label: String,
    ) -> HostResult {
        let paint = self.table.get(paint)?.0;
        if !self.job.reads().meshes {
            return Ok(Err(
                "a job paints faces only if it asked for the meshes (`job.set-meshes`)".into(),
            ));
        }
        let faces = with_document(|doc| paints(doc, faces))?;
        self.keep(label, faces.map(|faces| Edit::PaintFaces { faces, paint }))
    }
}
