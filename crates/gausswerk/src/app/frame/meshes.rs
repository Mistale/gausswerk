//! The frame's mesh draws: the GPU's mesh cache kept in step with the
//! document, edits' previews drawn as parts of their primitives, and the
//! face highlights.

use std::collections::HashMap;
use std::sync::Arc;

use eframe::egui_wgpu;
use glam::Mat4;
use gw_core::faces::{FaceFlag, FaceMove, PlacedPrimitive, PreviewParts};
use gw_core::mesh::{Id, Mesh, MeshScene, Primitive};
use gw_core::soft::SoftField;
use gw_core::{Document, Layer};
use gw_plugin_api::FaceTint;
use gw_render::{FaceHighlight, FaceSubset, HighlightFaces, HighlightLook, LayerParams, MeshDraw};

mod crops;

use self::crops::MeshCrops;
use crate::app::gpu_sync;
use crate::app::selecting::{PendingSelection, highlight_faces, shown_faces};

/// What the GPU's mesh cache and the face highlights were last made from.
#[derive(Default)]
pub(crate) struct MeshCaches {
    /// The document revision and previewed meshes (their primitives) the
    /// GPU's mesh cache last held (synced in the viewport paint).
    pub(crate) previews: Option<(u64, Vec<Id>)>,
    /// The vertex indices of the selected (and locked) faces, by
    /// `FaceBits::id`, to highlight them.
    pub(crate) highlights: HashMap<Id, HighlightFaces>,
    /// The faces left to draw of placed primitives with hidden faces, as
    /// last synced to the GPU: their draws name the subset instead.
    pub(crate) drawn_faces: HashMap<PlacedPrimitive, FaceSubset>,
    /// What crops leave of mesh layers.
    pub(crate) crops: MeshCrops,
    /// The move of the selected faces a transform preview tries, and the
    /// document revision and soft field (by address) it's for.
    pub(crate) face_move: Option<((u64, usize), FaceMove)>,
    /// The faces as the transform being previewed moves them, and the
    /// transform.
    pub(crate) moved_faces: Option<(Mat4, Arc<DrawnParts>)>,
    /// The flagged faces of parts drawn while an edit is previewed, by the
    /// part's id and the flag's `FaceBits::id`: an id for them and the
    /// faces, to highlight them.
    /// (`None`: the part shows none of them.)
    pub(crate) part_highlights: HashMap<(Id, Id), Option<(Id, HighlightFaces)>>,
    /// The tints drawn last frame, in order.
    tints: Vec<ShownTint>,
}

/// A tint, and the faces it marks in the document at `revision`.
struct ShownTint {
    tint: Arc<FaceTint>,
    revision: u64,
    faces: HashMap<PlacedPrimitive, TintedFaces>,
}

/// The shown faces of a placed primitive that a tint marks.
struct TintedFaces {
    /// Identifies them.
    id: Id,
    /// A bit each ([`gw_core::faces::FaceBits::words`]).
    words: Vec<u32>,
    faces: HighlightFaces,
}

impl ShownTint {
    fn new(doc: &Document, tint: Arc<FaceTint>, masks: bool) -> Self {
        let mut faces = HashMap::new();
        for placed in doc.placed_primitives() {
            let mut words = tint.faces.words(doc, &placed);
            words.resize(placed.primitive.triangle_count().div_ceil(32), 0);
            // A highlight draws the faces it marks whether the mesh's draw
            // did or not.
            if let Some(hidden) = doc.faces().hidden.get(&placed.key) {
                for (word, hidden) in words.iter_mut().zip(&hidden.words) {
                    *word &= !hidden;
                }
            }
            if words.iter().all(|&word| word == 0) {
                continue;
            }
            let marked = TintedFaces {
                id: Id::new(),
                faces: highlight_faces(placed.primitive, &words, masks),
                words,
            };
            faces.insert(placed.key, marked);
        }
        Self {
            tint,
            revision: doc.revision(),
            faces,
        }
    }

    fn look(&self) -> HighlightLook {
        HighlightLook::Tint(self.tint.color)
    }
}

/// Placed primitives drawn in parts while an edit is previewed
/// ([`PreviewParts`]): what their draws name, their kept and moved
/// triangles as subsets of their primitives (sharing their vertices on the
/// GPU), and their patches in a scene of their own, to upload them.
pub(crate) struct DrawnParts {
    draws: HashMap<PlacedPrimitive, Vec<PartDraw>>,
    subsets: Vec<FaceSubset>,
    patches: MeshScene,
}

/// A part of a placed primitive (see [`PreviewParts`]), as it's drawn.
struct PartDraw {
    /// What its draw names: a subset of the primitive, or a patch.
    id: Id,
    /// Moved by the previewed transform.
    moved: bool,
    faces: PartFaces,
}

/// Which of a primitive's triangles a part shows, for highlighting those
/// flagged with the part's own vertices: a highlight lands on the faces
/// drawn only if it draws the very vertices they were drawn with.
enum PartFaces {
    /// Some of the primitive's own, a bit each ([`gw_core::faces::Triangles::faces`]).
    Subset(Arc<[u32]>),
    /// A patch's: for each of its triangles, the primitive's it is.
    Patch(Vec<u32>),
}

impl DrawnParts {
    pub(crate) fn new(parts: Vec<PreviewParts>) -> Self {
        let mut draws = HashMap::new();
        let mut subsets = Vec::new();
        let mut patches = Vec::new();
        for p in parts {
            let primitive = p.key.primitive;
            let mut part_draws = Vec::new();
            for (t, moved) in [(p.kept, false), (p.moved, true)] {
                let Some(t) = t else {
                    continue;
                };
                subsets.push(FaceSubset {
                    id: t.id,
                    primitive,
                    indices: t.indices,
                });
                part_draws.push(PartDraw {
                    id: t.id,
                    moved,
                    faces: PartFaces::Subset(t.faces),
                });
            }
            if let Some(patch) = p.patch {
                part_draws.push(PartDraw {
                    id: patch.id,
                    moved: false,
                    faces: PartFaces::Patch(p.patch_faces),
                });
                patches.push(patch);
            }
            draws.insert(p.key, part_draws);
        }
        Self {
            draws,
            subsets,
            patches: MeshScene::single(Mesh::new("preview", patches)),
        }
    }

    /// The patch named `id`.
    fn patch(&self, id: Id) -> Option<&Primitive> {
        let mesh = self.patches.nodes.first()?.mesh.as_ref()?;
        mesh.primitives.iter().find(|p| p.id == id)
    }
}

/// Parts drawn this frame, and the transform their moved triangles take.
pub(crate) struct ShownParts {
    pub(crate) parts: Arc<DrawnParts>,
    pub(crate) delta: Mat4,
}

/// The document's faces a draw shows where they are, for highlighting them.
#[derive(Clone, Copy)]
pub(crate) enum DrawnFaces {
    /// A placed primitive's (those not hidden).
    Whole(PlacedPrimitive),
    /// Part `part` of the placed primitive `key` in `parts[shown]`.
    Part {
        key: PlacedPrimitive,
        shown: usize,
        part: usize,
    },
}

impl MeshCaches {
    /// Forgets the document's meshes, for a new one.
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    /// The selected faces (or, with soft selection's field, those near the
    /// selection) as the transform `delta` being previewed moves them. What
    /// the move leaves and takes along whole is worked out again only when
    /// the document or the field changes, the rest when the move does.
    pub(crate) fn moved_faces(
        &mut self,
        doc: &Document,
        delta: Option<Mat4>,
        soft: Option<&Arc<SoftField>>,
        faces_selected: bool,
    ) -> Option<Arc<DrawnParts>> {
        let Some(delta) = delta.filter(|_| faces_selected || soft.is_some()) else {
            self.face_move = None;
            self.moved_faces = None;
            return None;
        };
        let key = (doc.revision(), soft.map_or(0, |f| Arc::as_ptr(f) as usize));
        if self.face_move.as_ref().is_none_or(|(k, _)| *k != key) {
            self.face_move = Some((key, FaceMove::new(doc, soft.cloned())));
            self.moved_faces = None;
        }
        let (_, face_move) = self.face_move.as_ref()?;
        if self.moved_faces.as_ref().is_none_or(|(d, _)| *d != delta) {
            let parts = DrawnParts::new(face_move.parts(delta));
            self.moved_faces = Some((delta, Arc::new(parts)));
        }
        self.moved_faces.as_ref().map(|(_, parts)| parts.clone())
    }

    /// The faces left to draw of `doc`, and its meshes, after an edit: works
    /// them out and uploads what's new.
    pub(crate) fn sync_document(
        &mut self,
        render_state: Option<&egui_wgpu::RenderState>,
        doc: &Document,
    ) {
        let drawn = doc.drawn_faces().into_iter().map(|d| {
            let subset = FaceSubset {
                id: d.id,
                primitive: d.key.primitive,
                indices: d.indices.into(),
            };
            (d.key, subset)
        });
        self.drawn_faces = drawn.collect();
        self.crops.sync(doc, &[]);
        let crops = self.crops.of_document();
        let of_crops = crops.iter().flat_map(|p| &p.parts.subsets);
        let subsets: Vec<FaceSubset> = self.drawn_faces.values().chain(of_crops).cloned().collect();
        let patches = crops.iter().map(|p| &p.parts.patches);
        gpu_sync::sync_meshes(render_state, doc, patches, &subsets);
    }

    /// The scenes drawn in the place of layers' own, cropped as the layers
    /// are: those plugins draw them as (`drawn_as`, the last of a layer's
    /// shows), and those of `previews` with a different node tree (a node
    /// dragged). The first of a layer shows.
    pub(crate) fn preview_scenes(
        &mut self,
        doc: &Document,
        drawn_as: Vec<(usize, MeshScene)>,
        previews: &[(usize, Layer)],
    ) -> Vec<(usize, MeshScene)> {
        let layer = |i: usize| doc.layers().get(i);
        let moved = previews.iter().filter_map(|(i, l)| {
            let scene = l.mesh_scene()?;
            (layer(*i)?.mesh_scene() != Some(scene)).then(|| (*i, scene.clone()))
        });
        let scenes = drawn_as.into_iter().rev().chain(moved).collect();
        self.crops.crop_scenes(scenes, |i| {
            let previewed = previews.iter().find(|(of, _)| *of == i).map(|(_, l)| l);
            previewed.or(layer(i))?.crop.as_ref()
        })
    }

    /// Uploads the meshes and parts the previews show that the document
    /// doesn't have (like the Outer Shell panel's tinted faces): again after
    /// edits, as syncing with the document alone drops them, and drops them
    /// after.
    pub(crate) fn sync_previews(
        &mut self,
        render_state: Option<&egui_wgpu::RenderState>,
        doc: &Document,
        scenes: &[(usize, MeshScene)],
        parts: &[ShownParts],
    ) {
        // The document's own crops stay for what draws it without previews.
        let crops = self.crops.of_document();
        let parts = || parts.iter().chain(&crops);
        let scenes: Vec<&MeshScene> = scenes
            .iter()
            .map(|(_, s)| s)
            .chain(parts().map(|p| &p.parts.patches))
            .collect();
        let part_subsets = || parts().flat_map(|p| p.parts.subsets.iter());
        let ids: Vec<Id> = scenes
            .iter()
            .flat_map(|s| s.nodes.iter().filter_map(|n| n.mesh.as_ref()))
            .flat_map(|m| m.primitives.iter().map(|p| p.id))
            .chain(part_subsets().map(|s| s.id))
            .collect();
        let had_previews = self
            .previews
            .as_ref()
            .is_some_and(|(_, ids)| !ids.is_empty());
        if ids.is_empty() && !had_previews {
            return;
        }
        let key = (doc.revision(), ids);
        if self.previews.as_ref() != Some(&key) {
            let subsets: Vec<FaceSubset> = self
                .drawn_faces
                .values()
                .chain(part_subsets())
                .cloned()
                .collect();
            gpu_sync::sync_meshes(render_state, doc, scenes.into_iter(), &subsets);
            self.previews = Some(key);
        }
    }

    /// `draw`, of the document's own scene of layer `layer`, as it's shown:
    /// naming the subset of its faces left to draw if some are hidden;
    /// `None` if all are.
    fn shown_draw(&self, layer: usize, mut draw: MeshDraw) -> Option<MeshDraw> {
        let key = PlacedPrimitive {
            layer,
            node: draw.node,
            primitive: draw.primitive,
        };
        if let Some(drawn) = self.drawn_faces.get(&key) {
            if drawn.indices.is_empty() {
                return None;
            }
            draw.primitive = drawn.id;
        }
        Some(draw)
    }

    /// The mesh draws of the layers, placed as `layers` says, a preview's
    /// scene (in `previews`) instead of its layer's, a primitive in `parts`
    /// as its parts, and which of the document's faces each draw shows, if
    /// it shows them (to highlight them). A primitive with hidden faces
    /// draws the rest, if any are left.
    #[expect(
        clippy::excessive_nesting,
        reason = "a layer's draws, and their parts, in the order they're drawn"
    )]
    pub(crate) fn draws(
        &self,
        doc: &Document,
        layers: &[LayerParams],
        previews: &[(usize, MeshScene)],
        parts: &[ShownParts],
    ) -> (Vec<MeshDraw>, Vec<Option<DrawnFaces>>) {
        let mut mesh_draws = Vec::new();
        let mut placed = Vec::new();
        for (i, layer) in doc.layers().iter().enumerate() {
            let preview = previews.iter().find(|(index, _)| *index == i);
            let scene = preview.map_or_else(|| layer.mesh_scene(), |(_, scene)| Some(scene));
            let Some(scene) = scene else {
                continue;
            };
            let mut draws = Vec::new();
            gw_render::scene::collect_draws(scene, &layers[i], &mut draws);
            for draw in draws {
                if preview.is_some() {
                    mesh_draws.push(draw);
                    placed.push(None);
                    continue;
                }
                let key = PlacedPrimitive {
                    layer: i,
                    node: draw.node,
                    primitive: draw.primitive,
                };
                let shown = parts
                    .iter()
                    .enumerate()
                    .find_map(|(s, p)| Some((s, p, p.parts.draws.get(&key)?)));
                if let Some((shown, p, part_draws)) = shown {
                    for (part, d) in part_draws.iter().enumerate() {
                        let model = if d.moved {
                            p.delta * draw.model
                        } else {
                            draw.model
                        };
                        mesh_draws.push(MeshDraw {
                            primitive: d.id,
                            model,
                            ..draw
                        });
                        placed.push(Some(DrawnFaces::Part { key, shown, part }));
                    }
                    continue;
                }
                if let Some(draw) = self.shown_draw(i, draw) {
                    mesh_draws.push(draw);
                    placed.push(Some(DrawnFaces::Whole(key)));
                }
            }
        }
        (mesh_draws, placed)
    }

    /// Works out what this frame's `tints` mark, for [`Self::highlights`]:
    /// again only for new ones and once the document changed.
    pub(crate) fn sync_tints(&mut self, doc: &Document, tints: &[Arc<FaceTint>], masks: bool) {
        let mut before = std::mem::take(&mut self.tints);
        let shown = tints.iter().map(|tint| {
            let same = |s: &ShownTint| Arc::ptr_eq(&s.tint, tint) && s.revision == doc.revision();
            match before.iter().position(same) {
                Some(at) => before.swap_remove(at),
                None => ShownTint::new(doc, Arc::clone(tint), masks),
            }
        });
        self.tints = shown.collect();
    }

    /// The faces to highlight on the draws showing `placed` (see
    /// [`shown_faces`] for `show` and `masks`), `parts` those drawn in
    /// parts. The tints come last, over the rest.
    pub(crate) fn highlights(
        &mut self,
        pending: Option<&PendingSelection>,
        doc: &Document,
        show: [bool; 2],
        masks: bool,
        placed: &[Option<DrawnFaces>],
        parts: &[ShownParts],
    ) -> Vec<FaceHighlight> {
        let shown = shown_faces(pending, doc, &mut self.highlights, show, masks);
        let mut out = Vec::new();
        let mut used = Vec::new();
        for (draw, faces) in placed.iter().enumerate() {
            match faces {
                Some(DrawnFaces::Whole(key)) => {
                    let faces = shown.get(key).into_iter().flatten();
                    out.extend(faces.map(|f| FaceHighlight {
                        draw,
                        primitive: key.primitive,
                        look: if f.locked {
                            HighlightLook::Locked
                        } else {
                            HighlightLook::Selected
                        },
                        faces: f.faces.clone(),
                        key: f.key,
                    }));
                    out.extend(self.tints.iter().filter_map(|tint| {
                        let marked = tint.faces.get(key)?;
                        Some(FaceHighlight {
                            draw,
                            primitive: key.primitive,
                            look: tint.look(),
                            faces: marked.faces.clone(),
                            key: marked.id,
                        })
                    }));
                }
                Some(DrawnFaces::Part { key, shown, part }) => {
                    let part = &parts[*shown].parts.draws[key][*part];
                    let primitive = match part.faces {
                        PartFaces::Subset(_) => key.primitive,
                        PartFaces::Patch(_) => part.id,
                    };
                    for (look, faces) in
                        self.part_faces(doc, show, masks, key, &parts[*shown].parts, part)
                    {
                        used.push((part.id, faces.0));
                        out.push(FaceHighlight {
                            draw,
                            primitive,
                            look,
                            faces: faces.2,
                            key: faces.1,
                        });
                    }
                }
                None => {}
            }
        }
        self.part_highlights.retain(|k, _| used.contains(k));
        out
    }

    /// The flagged faces `part` of placed primitive `key` shows, as
    /// [`shown_faces`] picks them, then the tinted ones: their look, and
    /// the id of what marks them (`FaceBits::id`, [`TintedFaces::id`]), an id
    /// and the faces in the numbering of the part's own draw.
    fn part_faces(
        &mut self,
        doc: &Document,
        [selected, locked]: [bool; 2],
        masks: bool,
        key: &PlacedPrimitive,
        parts: &DrawnParts,
        part: &PartDraw,
    ) -> Vec<(HighlightLook, (Id, Id, HighlightFaces))> {
        let flags = [
            (FaceFlag::Selected, HighlightLook::Selected, selected),
            (FaceFlag::Locked, HighlightLook::Locked, locked),
        ];
        let flagged = flags
            .into_iter()
            .filter(|(.., show)| *show)
            .filter_map(|(flag, look, _)| {
                let bits = doc.faces().get(flag).get(key)?;
                Some((look, bits.id, &bits.words))
            });
        let tinted = self.tints.iter().filter_map(|tint| {
            let marked = tint.faces.get(key)?;
            Some((tint.look(), marked.id, &marked.words))
        });
        let mut out = Vec::new();
        for (look, marks, words) in flagged.chain(tinted) {
            let cached = self
                .part_highlights
                .entry((part.id, marks))
                .or_insert_with(|| {
                    let faces = part_highlight(doc, key, parts, part, words, masks);
                    faces.map(|f| (Id::new(), f))
                });
            if let Some((id, faces)) = cached {
                out.push((look, (marks, *id, faces.clone())));
            }
        }
        out
    }
}

/// The faces `words` marks (a bit per triangle of placed primitive `key`)
/// that `part` shows, in its own draw's numbering; `None` if none are.
fn part_highlight(
    doc: &Document,
    key: &PlacedPrimitive,
    parts: &DrawnParts,
    part: &PartDraw,
    words: &[u32],
    masks: bool,
) -> Option<HighlightFaces> {
    let marked = |t: usize| words.get(t / 32).is_some_and(|w| w >> (t % 32) & 1 != 0);
    let (primitive, words): (&Primitive, Vec<u32>) = match &part.faces {
        PartFaces::Subset(of) => {
            let placed = doc.placed_primitives();
            let p = placed.iter().find(|p| p.key == *key)?.primitive;
            let words = words.iter().zip(of.iter()).map(|(w, o)| w & o).collect();
            // (`placed` borrows the document, which outlives it.)
            (p, words)
        }
        PartFaces::Patch(faces) => {
            let mut out = vec![0u32; faces.len().div_ceil(32)];
            for (j, _) in faces
                .iter()
                .enumerate()
                .filter(|(_, t)| marked(**t as usize))
            {
                out[j / 32] |= 1 << (j % 32);
            }
            (parts.patch(part.id)?, out)
        }
    };
    words
        .iter()
        .any(|&w| w != 0)
        .then(|| highlight_faces(primitive, &words, masks))
}
