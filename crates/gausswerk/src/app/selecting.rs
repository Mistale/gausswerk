//! The selection pipeline: a stroke's steps sent to the GPU, its hits read
//! back and turned into one undoable edit (or handed to the tool or plugin
//! that asked), the mesh faces it touches, and the faces highlighted
//! meanwhile; and soft selection's field around the selection.

use std::collections::HashMap;
use std::sync::Arc;

use eframe::{egui, egui_wgpu};
use glam::{Vec2, Vec3};
use gw_core::faces::{self, FaceFlag, FaceHits, FaceStroke, PlacedPrimitive};
use gw_core::mesh::Id;
use gw_core::paint::{self, PaintPreview, StampCells};
use gw_core::soft::SoftField;
use gw_core::{Document, Edit, Faces, Named, SelectionMode, SelectionShape, Splats};
use gw_gpu_paint::FinishedStroke;
use gw_plugin_api::{Answer, Asker, RequestId, SelectionStep, StepKey, StrokeResult, StrokeUse};
use gw_render::{Falloff, HighlightFaces, SelectionRequest};

use super::frame::DrawnParts;
use super::{GausswerkApp, gpu_sync};

/// A stroke being made or read back, and what's kept between strokes.
#[derive(Default)]
pub(super) struct Selecting {
    /// The selection stroke being gathered on the GPU or read back from it.
    pub(super) pending: Option<PendingSelection>,
    /// A step of it that a discarded pass couldn't send, for the next pass
    /// (see `act_and_paint`).
    pub(super) unsent: Option<SelectionRequest>,
    /// The last stroke, while its tool works on its hits.
    pub(super) handed_over: Option<HandedOver>,
    /// The faces of the last selection stroke, for the next one to reuse.
    pub(super) last_face_stroke: Option<FaceStroke>,
    /// Soft selection's field around the selection, and what it was made
    /// for.
    soft_field: Option<(SoftFieldKey, Arc<SoftField>)>,
}

/// What a soft selection field was made for: it's made again when any of
/// it changes.
#[derive(Clone, Copy, PartialEq, Eq)]
struct SoftFieldKey {
    document: Id,
    revision: u64,
    /// The radius's bits, so that equal means the same radius exactly.
    radius_bits: u32,
}

impl Selecting {
    /// Forgets everything about the document's selections, for a new one.
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    /// Drops the preview of a filter ([`PendingSelection::filter`]) that no
    /// one asked for this frame: the panel that did closed, or shows
    /// something else now. Left, it would keep the selection busy for good.
    pub(super) fn drop_left_preview(&mut self) {
        let Some(pending) = &mut self.pending else {
            return;
        };
        let asked = std::mem::take(&mut pending.asked);
        if pending.filter && !asked {
            self.drop_unfinished();
        }
    }

    /// How the splats that the stroke being made or read back hit are drawn,
    /// or those of one its tool still works on.
    pub(super) fn paint(&self) -> Option<PaintPreview> {
        match &self.pending {
            Some(pending) => pending.paint,
            None => self.handed_over.as_ref().map(|stroke| stroke.paint),
        }
    }

    /// The faces as [`Self::paint`] leaves them.
    pub(super) fn painted_faces(&self) -> Option<Arc<DrawnParts>> {
        match &self.pending {
            Some(pending) => pending.painted_faces.clone(),
            None => self.handed_over.as_ref()?.painted_faces.clone(),
        }
    }

    /// Drops a stroke that won't be finished (its tool went, or Escape
    /// cancelled it), which would keep the selection busy for good. A
    /// finished one is still read back and applied.
    pub(super) fn drop_unfinished(&mut self) {
        if self.pending.as_ref().is_some_and(|p| !p.finished) {
            self.pending = None;
            self.unsent = None;
        }
    }

    /// Moves who the stroke being made hands its hits to, once a plugin is
    /// taken out ([`gw_plugin_api::Unregistered`]): one for the plugin's
    /// tool or asker is dropped if unfinished, else its hits go to no one
    /// once read back.
    #[cfg(feature = "wasm-plugins")]
    pub(super) fn forget(&mut self, gone: &gw_plugin_api::Unregistered) {
        self.handed_over = (self.handed_over.take()).and_then(|stroke| {
            Some(HandedOver {
                tool: gone.tool(stroke.tool)?,
                ..stroke
            })
        });
        let Some(pending) = &mut self.pending else {
            return;
        };
        let orphaned = pending.tool.is_some_and(|i| gone.tool(i).is_none())
            || (pending.answer_to).is_some_and(|(asker, _)| gone.asker(asker).is_none());
        if orphaned {
            pending.orphaned = true;
            self.drop_unfinished();
        } else {
            pending.tool = pending.tool.and_then(|i| gone.tool(i));
            pending.answer_to =
                (pending.answer_to).and_then(|(asker, id)| Some((gone.asker(asker)?, id)));
        }
    }
}

pub(super) struct PendingSelection {
    pub(super) mode: SelectionMode,
    pub(super) label: String,
    /// Who gets the hits instead of the selection, for a filter they asked
    /// to run ([`gw_plugin_api::Request::Hits`]).
    pub(super) answer_to: Option<(Asker, RequestId)>,
    /// The tool to hand the hits to ([`StrokeUse::Tool`]), by index; `None`
    /// changes the selection.
    pub(super) tool: Option<usize>,
    /// Shown on the hit splats meanwhile.
    pub(super) paint: Option<PaintPreview>,
    /// Its tool gets its hits so far while it goes on
    /// ([`SelectionStep::live`]).
    pub(super) live: bool,
    pub(super) amend: Option<StepKey>,
    /// [`SelectionStep::joins`].
    pub(super) joins: bool,
    /// Its last step was sent: the hits are being read back.
    pub(super) finished: bool,
    /// It selects by a filter, of attributes or a shader's, rather than by
    /// what's drawn over the viewport. Until its last step it's a preview,
    /// asked for again at each frame.
    pub(super) filter: bool,
    /// A step of it was asked for this frame.
    pub(super) asked: bool,
    /// The mesh faces it hits, for a selection (not a tool).
    pub(super) faces: Option<FaceStroke>,
    /// The face selection it would make so far.
    pub(super) face_preview: Option<FacePreview>,
    /// The faces as its paint would leave them so far ([`Self::paint`]).
    pub(super) painted_faces: Option<Arc<DrawnParts>>,
    /// The layer it hits in, the active one (the GPU hits no other's
    /// splats, and other layers' faces are left out); `None` for a click,
    /// which hits any layer's (see [`clicked_layer`]), and for hits a
    /// plugin asks for.
    pub(super) layer: Option<usize>,
    /// Where it clicked, for a click ([`SelectionShape::Click`]).
    pub(super) click: Option<[f32; 2]>,
    /// Where the viewport's top left is in the pixels the renderer draws
    /// (past the viewport's edges in the Floating theme): what it reads
    /// back in those pixels is moved by this for the tool.
    pub(super) render_offset: Vec2,
    /// Its tool or asker was a plugin's that was taken out since: its hits
    /// go to no one.
    pub(super) orphaned: bool,
}

/// A finished stroke whose tool has its hits but still works on them
/// ([`gw_plugin_api::Tool::works_on_hits`]), as a sandboxed plugin does on a
/// thread of its own: it goes on being shown as it was. The renderer has its
/// hits until the next stroke begins.
pub(super) struct HandedOver {
    /// By index.
    tool: usize,
    paint: PaintPreview,
    painted_faces: Option<Arc<DrawnParts>>,
    /// The document it was made on and its revision: after an edit, the
    /// hits may be of other splats.
    made_on: (Id, u64),
}

/// Faces to highlight: per placed primitive, a key for their vertex
/// indices, and the indices.
pub(super) type FacePreview = Vec<(PlacedPrimitive, Id, HighlightFaces)>;

impl GausswerkApp {
    /// Soft selection's field within `radius` of the selection, `None`
    /// without one or with nothing selected. Kept, and made again when the
    /// document or the radius changes.
    pub(super) fn soft_field(&mut self, radius: Option<f32>) -> Option<Arc<SoftField>> {
        let (Some(radius), Some(doc)) = (radius, self.session.document()) else {
            self.selecting.soft_field = None;
            return None;
        };
        let key = SoftFieldKey {
            document: doc.id(),
            revision: doc.revision(),
            radius_bits: radius.to_bits(),
        };
        if let Some((k, field)) = &self.selecting.soft_field
            && *k == key
        {
            return Some(Arc::clone(field));
        }
        let field = Arc::new(SoftField::around_selection(doc, radius)?);
        self.selecting.soft_field = Some((key, Arc::clone(&field)));
        Some(field)
    }

    /// Takes one step of a selection stroke (a tool's, a panel's or a
    /// filter's, [`gw_plugin_api::ToolAction::Select`]): starts the stroke
    /// on its first, works out the faces it touches, and returns the step
    /// for the GPU, unless another stroke is still being read back.
    pub(super) fn select_step(
        &mut self,
        ctx: &egui::Context,
        step: SelectionStep,
        tool_name: &Option<String>,
        answer_to: Option<(Asker, RequestId)>,
    ) -> Option<SelectionRequest> {
        // Attribute and shader filters select splats only, and leave the
        // faces' selection as it is.
        let filter = matches!(
            step.shape,
            SelectionShape::Attributes(_) | SelectionShape::Shader(_)
        );
        // Each step of a filter's preview is the whole of it, so the mode,
        // the label and the step it replaces are the last one's.
        let previewed = |p: &PendingSelection| p.filter && !p.finished;
        if step.begin && filter && self.selecting.pending.as_ref().is_some_and(previewed) {
            self.selecting.pending = None;
        }
        if step.begin && self.selecting.pending.is_none() {
            let (tool, paint) = match &step.purpose {
                StrokeUse::Select => (None, None),
                StrokeUse::Tool { preview, .. } => (self.tool.active, *preview),
            };
            // A selection made again with other settings replaces it.
            if let Some(key) = step.amend
                && self.can_edit()
            {
                self.session.take_back(key);
            }
            // Tools that take faces get every face touched.
            let whole = match &step.purpose {
                StrokeUse::Select => Some(step.whole_gaussian),
                StrokeUse::Tool { faces, .. } => faces.then_some(true),
            };
            let faces = match (self.session.document(), whole) {
                (Some(doc), Some(whole)) if !filter && !doc.placed_primitives().is_empty() => {
                    let rect = self.viewport.rect;
                    let size = rect.size() * ctx.pixels_per_point();
                    let aspect = rect.width() / rect.height().max(1.0);
                    let view = self.camera.view_matrix();
                    let proj = self.camera.projection_matrix(aspect);
                    let size = [size.x, size.y];
                    // The last stroke's, if nothing it was made
                    // from changed: heavy meshes take a while.
                    match self.selecting.last_face_stroke.take() {
                        Some(mut last) if last.reusable(doc, view, proj, size, whole) => {
                            last.reset();
                            Some(last)
                        }
                        _ => Some(FaceStroke::new(doc, view, proj, size, whole)),
                    }
                }
                _ => None,
            };
            let click = match step.shape {
                SelectionShape::Click { at, .. } => Some(at),
                _ => None,
            };
            // Selections and tools' strokes (a brush painting) work in the
            // active layer, as commands do.
            let layer = match self.session.document() {
                Some(doc) if answer_to.is_none() && click.is_none() => Some(doc.active_layer()),
                _ => None,
            };
            let rect = self.viewport.rect;
            let drawn = crate::viewport::drawn_rect(rect, self.viewport.render_rect());
            let render_offset = (rect.min - drawn.min) * ctx.pixels_per_point();
            // Its hits are gone once this one begins.
            self.selecting.handed_over = None;
            self.selecting.pending = Some(PendingSelection {
                mode: step.mode,
                label: step
                    .label
                    .or_else(|| tool_name.clone())
                    .unwrap_or_else(|| "Select".into()),
                tool,
                answer_to,
                paint,
                live: false,
                amend: step.amend,
                joins: step.joins,
                finished: false,
                filter,
                asked: false,
                faces,
                face_preview: None,
                painted_faces: None,
                layer,
                click,
                render_offset: Vec2::new(render_offset.x, render_offset.y),
                orphaned: false,
            });
        }
        if let Some(pending) = &mut self.selecting.pending {
            pending.finished |= step.finish;
            pending.asked = true;
            pending.live = step.live && pending.tool.is_some();
            // A tool's later steps may change how its stroke is previewed
            // (a blend's radius comes once its first hits are read back).
            if !step.begin
                && pending.tool.is_some()
                && let StrokeUse::Tool {
                    preview: Some(preview),
                    ..
                } = &step.purpose
            {
                pending.paint = Some(*preview);
            }
            if let (Some(faces), Some(doc)) = (&mut pending.faces, self.session.document()) {
                if faces.needs_seen(&step.shape, step.depth)
                    && let Some(seen) =
                        gpu_sync::render_face_ids(self.render_state.as_ref(), doc, faces)
                {
                    faces.set_seen(seen);
                }
                faces.step(doc, &step.shape, step.depth, step.begin);
                // (A tool's hits aren't a selection to show.)
                if pending.tool.is_none() {
                    let masks = masks_faces(self.render_state.as_ref());
                    let preview = face_preview(doc, faces, pending.mode, masks, pending.layer);
                    pending.face_preview = Some(preview);
                }
                if let Some(paint) = &pending.paint
                    && paint.look.is_none()
                {
                    let hits = layer_face_hits(faces, pending.layer);
                    let paints = paint::stroke_face_paints(doc, &hits, paint.only_selected);
                    let parts = paint::preview_paint(doc, &paint.paint, &paints);
                    pending.painted_faces = Some(Arc::new(DrawnParts::new(parts)));
                }
            }
            return Some(SelectionRequest {
                shape: step.shape,
                whole_gaussian: step.whole_gaussian,
                depth: step.depth,
                begin: step.begin,
                finish: step.finish,
                live: pending.live,
                layer: pending.layer.and_then(|l| u16::try_from(l).ok()),
                falloff: pending.paint.and_then(|p| {
                    p.hardness.map(|hardness| Falloff {
                        hardness,
                        span: p.falloff_span,
                    })
                }),
            });
        }
        None
    }

    /// Applies a finished selection once the GPU has read its hits back.
    pub(super) fn receive_selection(&mut self) {
        // It's applied once a project save has let go of the document.
        if self.session.is_saving() {
            return;
        }
        self.receive_live_hits();
        let finished = self.with_viewport(|viewport, rs| {
            let splats = viewport.splats.as_mut()?.sent_so_far();
            viewport.paints.poll_finished_stroke(&rs.device, splats)
        });
        let Some(FinishedStroke { hits, blend, stamp }) = finished.flatten() else {
            return;
        };
        let Some(pending) = self.selecting.pending.take() else {
            return;
        };
        if pending.orphaned {
            return;
        }
        if let Some((asker, id)) = pending.answer_to {
            self.answer(asker, id, Answer::Hits(hits));
            return;
        }
        let Some(doc) = self.session.document() else {
            return;
        };
        let made = match pending.tool {
            Some(tool) => {
                let made_on = (doc.id(), doc.revision());
                let named = self.registry.tools_mut().get_mut(tool).and_then(|t| {
                    if let Some(cells) = blend {
                        t.receive(StrokeResult::BlendCells(cells), doc);
                    }
                    if let Some(cells) = stamp {
                        let origin = pending.render_offset;
                        let cells = StampCells { origin, ..cells };
                        t.receive(StrokeResult::StampCells(cells), doc);
                    }
                    let faces = pending.faces.as_ref();
                    let faces = faces.map(|f| layer_face_hits(f, pending.layer));
                    let faces = &faces.unwrap_or_default();
                    t.receive(StrokeResult::Hits { hits: &hits, faces }, doc)
                });
                self.selecting.handed_over = pending.paint.map(|paint| HandedOver {
                    tool,
                    paint,
                    painted_faces: pending.painted_faces,
                    made_on,
                });
                named.is_some_and(|named| self.edit_if_free(named))
            }
            None => {
                let mode = pending.mode;
                // Hits read back for splats an undo has taken away since
                // are left out.
                let splats = Splats::mask_within(hits, doc.splats().len());
                // A click selects what it sees, the nearer of the splat
                // and the face it hit. In another layer, a plain click
                // makes that layer active and selects there; one that adds
                // or takes away changes nothing.
                let elsewhere = pending
                    .click
                    .and_then(|at| clicked_layer(doc, &splats, pending.faces.as_ref(), at))
                    .filter(|&layer| layer != doc.active_layer());
                let faces = pending.faces.as_ref().map(FaceStroke::hits);
                let mut edits = vec![Edit::Select { splats, mode }];
                if let Some(faces) = faces {
                    let faces = Faces::Hits(faces);
                    edits.push(Edit::SelectFaces { faces, mode });
                }
                match elsewhere {
                    // Selecting there would leave the selection outside
                    // the active layer.
                    Some(layer) if mode == SelectionMode::Set => {
                        if !self.set_active_layer(layer) {
                            edits.clear();
                        }
                    }
                    Some(_) => edits.clear(),
                    None => {}
                }
                if edits.is_empty() {
                    false
                } else if self.can_edit()
                    && let Some(doc) = self.session.document()
                {
                    let named = Named {
                        joins: pending.joins,
                        ..Named::new(&*pending.label, Edit::Batch(edits), doc)
                    };
                    self.apply_edit(named)
                } else {
                    self.refused_edit();
                    false
                }
            }
        };
        if made && let Some(key) = pending.amend {
            self.session.mark_replaceable(key);
        }
        // The next stroke may take its geometry (see `FaceStroke::reusable`).
        self.selecting.last_face_stroke = pending.faces;
    }

    /// Ends showing the stroke whose hits a tool got, once the tool is done
    /// with them or the document has changed.
    pub(super) fn drop_answered_stroke(&mut self) {
        let made_on = self.session.document().map(|d| (d.id(), d.revision()));
        let tools = self.registry.tools_mut();
        self.selecting.handed_over.take_if(|stroke| {
            let works = tools.get(stroke.tool).is_some_and(|t| t.works_on_hits());
            !works || made_on != Some(stroke.made_on)
        });
    }

    /// Hands a live stroke's hits so far to its tool, once they've been
    /// read back.
    fn receive_live_hits(&mut self) {
        let live = self
            .selecting
            .pending
            .as_ref()
            .and_then(|p| p.tool.filter(|_| p.live && !p.orphaned));
        let Some(tool) = live else {
            return;
        };
        let Some(hits) = self
            .with_gpu_splats(|splats, rs| splats.poll_live_selection(&rs.device))
            .flatten()
        else {
            return;
        };
        let (Some(pending), Some(doc)) = (&self.selecting.pending, self.session.document()) else {
            return;
        };
        let faces = pending.faces.as_ref();
        let faces = faces.map(|f| layer_face_hits(f, pending.layer));
        if let Some(t) = self.registry.tools_mut().get_mut(tool) {
            let faces = &faces.unwrap_or_default();
            t.receive(StrokeResult::LiveHits { hits: &hits, faces }, doc);
        }
    }
}

/// Whether the renderer highlights faces by bitset
/// (`SceneRenderer::masks_faces`, which needs this feature).
pub(super) fn masks_faces(render_state: Option<&egui_wgpu::RenderState>) -> bool {
    render_state.is_some_and(|rs| {
        rs.device
            .features()
            .contains(eframe::wgpu::Features::PRIMITIVE_INDEX)
    })
}

/// `primitive`'s triangles that `words` marks, as the renderer takes them:
/// the bitset itself with `masks`, else their vertex indices.
pub(super) fn highlight_faces(
    primitive: &gw_core::mesh::Primitive,
    words: &[u32],
    masks: bool,
) -> HighlightFaces {
    if masks {
        HighlightFaces::Bits(words.into())
    } else {
        HighlightFaces::Indices(faces::marked_indices(primitive, words).into())
    }
}

/// The faces `stroke` hit so far, in `layer` only if given.
fn layer_face_hits(stroke: &FaceStroke, layer: Option<usize>) -> FaceHits {
    let mut hits = stroke.hits();
    if let Some(layer) = layer {
        hits.retain(|key, _| key.layer == layer);
    }
    hits
}

/// The layer of what a click at `at` (viewport pixels) sees: of the splat
/// and the face it hit, the nearer one. The GPU weighs splats alone, and
/// `stroke` faces alone. `None` if it hit nothing.
fn clicked_layer(
    doc: &Document,
    splats: &Splats,
    stroke: Option<&FaceStroke>,
    at: [f32; 2],
) -> Option<usize> {
    let first = |words: &[u32]| {
        let (w, bits) = words.iter().enumerate().find(|(_, w)| **w != 0)?;
        Some(w * 32 + bits.trailing_zeros() as usize)
    };
    let splat = match splats {
        Splats::Mask(words) => first(words),
        _ => None,
    };
    let hits = stroke.map(FaceStroke::hits).unwrap_or_default();
    let face = hits
        .iter()
        .find_map(|(key, words)| first(words).map(|t| (*key, t)));
    match (splat, face, stroke) {
        (Some(i), Some((key, triangle)), Some(stroke)) => {
            let layer = usize::from(doc.layer_of()[i]);
            let center = Vec3::from(doc.splats().positions[i]);
            let world = doc.layer_matrix(layer).transform_point3(center);
            let splat_depth = -stroke.view().transform_point3(world).z;
            // Seen there by the face image, so the face counts when its depth
            // can't be worked out.
            let face_depth = stroke.depth_at(doc, &key, triangle, at);
            Some(if face_depth.is_none_or(|d| d <= splat_depth) {
                key.layer
            } else {
                layer
            })
        }
        (Some(i), _, _) => Some(usize::from(doc.layer_of()[i])),
        (None, Some((key, _)), _) => Some(key.layer),
        (None, None, _) => None,
    }
}

/// The face selection `stroke` would make with `mode`, for highlighting;
/// with `layer`, in that layer only, as the edit makes it.
fn face_preview(
    doc: &Document,
    stroke: &FaceStroke,
    mode: SelectionMode,
    masks: bool,
    layer: Option<usize>,
) -> FacePreview {
    let preview = stroke.preview(doc, mode);
    let placed = doc.placed_primitives();
    preview
        .iter()
        .filter(|(key, _)| layer.is_none_or(|l| key.layer == l))
        .filter_map(|(key, words)| {
            let p = placed.iter().find(|p| p.key == *key)?;
            Some((*key, Id::new(), highlight_faces(p.primitive, words, masks)))
        })
        .collect()
}

/// Faces of a placed primitive to highlight.
pub(super) struct ShownFaces {
    /// Tinted as locked rather than selected.
    pub(super) locked: bool,
    /// Identifies `faces`.
    pub(super) key: Id,
    pub(super) faces: HighlightFaces,
}

/// The faces to highlight, per placed primitive: with `show[0]`, the
/// selection a stroke would make while one is made, else the document's;
/// with `show[1]`, the locked ones. They're cached in `cache`, by
/// `FaceBits::id`; `masks`: as bitsets (see [`highlight_faces`]).
pub(super) fn shown_faces(
    pending: Option<&PendingSelection>,
    doc: &Document,
    cache: &mut HashMap<Id, HighlightFaces>,
    [selected, locked]: [bool; 2],
    masks: bool,
) -> HashMap<PlacedPrimitive, Vec<ShownFaces>> {
    let mut out: HashMap<PlacedPrimitive, Vec<ShownFaces>> = HashMap::new();
    let preview = pending.and_then(|p| p.face_preview.as_ref());
    if let (true, Some(preview)) = (selected, preview) {
        for (key, id, faces) in preview {
            out.entry(*key).or_default().push(ShownFaces {
                locked: false,
                key: *id,
                faces: faces.clone(),
            });
        }
    }
    let mut flagged = Vec::new();
    if selected && preview.is_none() {
        flagged.extend(doc.selected_faces().into_iter().map(|f| (f, false)));
    }
    if locked {
        flagged.extend(
            doc.flagged_faces(FaceFlag::Locked)
                .into_iter()
                .map(|f| (f, true)),
        );
    }
    cache.retain(|id, _| flagged.iter().any(|((_, bits), _)| bits.id == *id));
    for ((placed, bits), locked) in flagged {
        let faces = cache
            .entry(bits.id)
            .or_insert_with(|| highlight_faces(placed.primitive, &bits.words, masks));
        out.entry(placed.key).or_default().push(ShownFaces {
            locked,
            key: bits.id,
            faces: faces.clone(),
        });
    }
    out
}
