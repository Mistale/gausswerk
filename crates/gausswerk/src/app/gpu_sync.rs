//! Mirroring the document to the renderer: its splats and meshes
//! uploaded as they change, how each layer is drawn, the image of the
//! faces seen for face strokes, and the summary of what's mirrored.

use std::ops::Range;
use std::sync::Arc;

use eframe::egui_wgpu;
use gw_core::crop::Crop;
use gw_core::mesh::{Id, MeshScene};
use gw_core::{Dirty, DirtyChunks, Document, Layer, TintLook, sh_bands};
use gw_plugin_api::{Notice, SplatTint};
use gw_plugin_kit::widgets::format_count;
use gw_render::{GpuSplats, LayerParams, MAX_TINTS, wgpu};

use crate::viewport::ViewportResources;

/// What [`super::GausswerkApp::sync_gpu`] last worked out from the document.
#[derive(Default)]
pub(super) struct Synced {
    /// The document revision `shared.counts` and `meshes.drawn_faces` were
    /// taken at.
    pub(super) revision: Option<u64>,
    /// The document's layer and splat counts and
    /// [`gw_core::Snapshot::splats_revision`] then.
    pub(super) splats: (usize, usize, u64),
    /// The SH degree of the splats on the GPU.
    pub(super) sh_degree: u32,
    /// What the scene holds, as last shown in the status.
    pub(super) summary: String,
    /// The document and SH degree the user was last warned of
    /// ([`super::GausswerkApp::warn_of_lost_color`]).
    warned: Option<(Id, u32)>,
    /// The marked splats.
    pub(super) tints: ShownTints,
}

/// The splat tints the GPU has ([`sync_tints`]).
#[derive(Default)]
pub(super) struct ShownTints {
    tints: Vec<Arc<SplatTint>>,
    /// What they were worked out for: the upload ([`GpuSplats::id`]), the
    /// document and its revision.
    made_for: Option<(u64, Id, u64)>,
    /// [`gw_render::FrameTints::looks`].
    looks: Vec<TintLook>,
}

/// How much of a newly opened scene's splats goes to the GPU in a frame. More
/// at once is hardly faster and holds the frame up: on the web, the browser's
/// GPU process takes longer over the bytes than the app does.
const SENT_PER_FRAME: usize = 32 << 20;

/// The scene's splats on the GPU. A newly opened scene's are sent over some
/// frames, so the interface doesn't freeze for all of them.
pub(crate) struct SceneSplats {
    gpu: GpuSplats,
    /// The first splat not sent yet, while there are any.
    unsent: Option<usize>,
}

impl SceneSplats {
    fn new(gpu: GpuSplats) -> Self {
        let unsent = (!gpu.is_empty()).then_some(0);
        Self { gpu, unsent }
    }

    /// To draw the viewport with, or to read back what was asked of
    /// [`Self::whole`]: the splats not sent yet aren't drawn.
    pub(crate) fn sent_so_far(&mut self) -> &mut GpuSplats {
        &mut self.gpu
    }

    /// All of the scene's splats, for what has to have them all (what's
    /// rendered, baked or counted): `None` until they're sent.
    pub(crate) fn whole(&mut self) -> Option<&mut GpuSplats> {
        self.is_whole().then_some(&mut self.gpu)
    }

    pub(crate) fn is_whole(&self) -> bool {
        self.unsent.is_none()
    }

    /// Sends the next splats, `bytes` of them or a little less.
    fn send(&mut self, queue: &wgpu::Queue, doc: &Document, bytes: usize) {
        let Some(first) = self.unsent else {
            return;
        };
        let n = self.gpu.len();
        // Whole chunks, which `write_state` can compare with later writes.
        let chunks = bytes / self.gpu.bytes_per_splat() / DirtyChunks::CHUNK;
        let end = (first.saturating_add(chunks.max(1) * DirtyChunks::CHUNK)).min(n);
        self.write(queue, doc, &[first..end], &[first..end]);
        self.unsent = (end < n).then_some(end);
    }

    fn write(
        &mut self,
        queue: &wgpu::Queue,
        doc: &Document,
        splats: &[Range<usize>],
        state: &[Range<usize>],
    ) {
        self.gpu.write_splats(queue, doc.splats(), splats);
        self.gpu
            .write_state(queue, doc.states(), doc.layer_of(), state);
    }
}

/// Frees the GPU copy of the document (its splats and meshes), so the next
/// [`sync`] uploads afresh.
pub(super) fn drop_gpu_copy(render_state: Option<&egui_wgpu::RenderState>) {
    if let Some(rs) = render_state
        && let Some(res) = rs
            .renderer
            .write()
            .callback_resources
            .get_mut::<ViewportResources>()
    {
        res.splats = None;
        // Syncing with no meshes frees them all.
        res.scene
            .sync_meshes(&rs.device, &rs.queue, std::iter::empty(), &[]);
    }
}

/// Mirrors the `dirty` parts of `doc` to the GPU, or all of it if there is no
/// GPU copy yet: then the splats follow over the next frames
/// ([`send_splats`]). Returns the uploaded SH degree if the number of splats on
/// the GPU changed (or everything was uploaded), `None` if not.
pub(super) fn sync(
    render_state: Option<&egui_wgpu::RenderState>,
    doc: &Document,
    dirty: &Dirty,
) -> Result<Option<u32>, String> {
    let rs = render_state.ok_or("no GPU")?;
    let mut renderer = rs.renderer.write();
    let res = renderer
        .callback_resources
        .get_mut::<ViewportResources>()
        .ok_or("renderer missing")?;
    let n = doc.splats().len();
    // `res.renderer` and `res.splats` are different fields, so borrowing one
    // mutably and the other at the same time is fine.
    let Some(splats) = &mut res.splats else {
        let gpu = res
            .renderer
            .begin_upload(&rs.device, doc.splats())
            .map_err(|e| e.to_string())?;
        let degree = gpu.sh_degree();
        res.splats = Some(SceneSplats::new(gpu));
        return Ok(Some(degree));
    };
    let old_len = splats.gpu.len();
    let uploaded = res
        .renderer
        .resize(&rs.device, &rs.queue, &mut splats.gpu, doc.splats())
        .map_err(|e| e.to_string())?;
    if uploaded {
        splats.unsent = None;
        splats.write(&rs.queue, doc, &[], &[0..n]);
    } else if old_len != n && !splats.is_whole() {
        // Splats came or went before all were sent: which of them the GPU
        // has isn't worth telling apart.
        splats.unsent = None;
        splats.write(&rs.queue, doc, &[0..n], &[0..n]);
    } else {
        // Those not sent yet go out as they are then.
        let sent = splats.unsent.unwrap_or(n);
        let sent = |ranges: Vec<Range<usize>>| -> Vec<_> {
            (ranges.into_iter())
                .map(|r| r.start.min(sent)..r.end.min(sent))
                .collect()
        };
        let (values, state) = (dirty.splats.ranges(n), dirty.state.ranges(n));
        splats.write(&rs.queue, doc, &sent(values), &sent(state));
    }
    Ok((uploaded || old_len != n).then(|| splats.gpu.sh_degree()))
}

/// Sends the GPU splats of a newly opened `doc` that it hasn't yet, some of
/// them or (`all`) every one. Whether there are more to send.
pub(super) fn send_splats(
    render_state: Option<&egui_wgpu::RenderState>,
    doc: &Document,
    all: bool,
) -> bool {
    let Some(rs) = render_state else {
        return false;
    };
    let mut renderer = rs.renderer.write();
    let Some(splats) = renderer
        .callback_resources
        .get_mut::<ViewportResources>()
        .and_then(|res| res.splats.as_mut())
    else {
        return false;
    };
    let bytes = if all { usize::MAX } else { SENT_PER_FRAME };
    splats.send(&rs.queue, doc, bytes);
    !splats.is_whole()
}

/// Marks this frame's `tints` on the GPU's splats, if they or the document
/// changed since `shown`, and returns their looks
/// ([`gw_render::FrameTints::looks`]). While the GPU hasn't all of `doc`'s
/// splats, the marks stay as they were.
pub(super) fn sync_tints(
    render_state: Option<&egui_wgpu::RenderState>,
    doc: &Document,
    tints: Vec<Arc<SplatTint>>,
    shown: &mut ShownTints,
) -> Vec<TintLook> {
    if tints.is_empty() && shown.tints.is_empty() {
        return Vec::new();
    }
    let Some(rs) = render_state else {
        return Vec::new();
    };
    let mut renderer = rs.renderer.write();
    let Some(gpu) = renderer
        .callback_resources
        .get_mut::<ViewportResources>()
        .and_then(|res| res.splats.as_mut())
        .and_then(SceneSplats::whole)
        .filter(|gpu| gpu.len() == doc.len())
    else {
        return shown.looks.clone();
    };
    let made_for = Some((gpu.id(), doc.id(), doc.revision()));
    let same = shown.tints.len() == tints.len()
        && (shown.tints.iter().zip(&tints)).all(|(a, b)| Arc::ptr_eq(a, b));
    if same && shown.made_for == made_for {
        return shown.looks.clone();
    }
    let mut looks: Vec<TintLook> = Vec::new();
    let mut marks = vec![0u8; if tints.is_empty() { 0 } else { doc.len() }];
    for tint in &tints {
        let k = match looks.iter().position(|look| *look == tint.look) {
            Some(k) => k,
            None if looks.len() < MAX_TINTS => {
                looks.push(tint.look);
                looks.len() - 1
            }
            None => {
                log::debug!("a tint not shown: over {MAX_TINTS} looks");
                continue;
            }
        };
        for (w, mut bits) in tint.splats.words(doc).into_iter().enumerate() {
            while bits != 0 {
                marks[w * 32 + bits.trailing_zeros() as usize] = k as u8 + 1;
                bits &= bits - 1;
            }
        }
    }
    gpu.write_tints(&rs.queue, doc.states(), doc.layer_of(), marks);
    *shown = ShownTints {
        tints,
        made_for,
        looks,
    };
    shown.looks.clone()
}

/// The highest SH degree a layout of `sh_rest_count` floats per splat holds.
fn stored_degree(sh_rest_count: usize) -> u32 {
    let held = |band: &u8| 3 * sh_bands::coefficients(*band) <= sh_rest_count;
    (0..=sh_bands::MAX_BAND)
        .rev()
        .find(held)
        .unwrap_or(0)
        .into()
}

impl super::GausswerkApp {
    /// Warns that the GPU holds the splats' color up to SH degree `shown`
    /// only, if they have more: once for a scene, and again when it drops
    /// further.
    pub(super) fn warn_of_lost_color(&mut self, shown: u32) {
        let Some(doc) = self.session.document() else {
            return;
        };
        let stored = stored_degree(doc.splats().sh_rest_count());
        let lost = (shown < stored).then(|| (doc.id(), shown));
        if lost.is_some() && lost != self.synced.warned {
            self.toasts.push(
                Notice::Warning,
                format!(
                    "This GPU can't hold all of the splats' view-dependent color: it's shown \
                     at SH degree {shown} of {stored}. The scene keeps it all."
                ),
            );
        }
        self.synced.warned = lost;
    }
}

/// How each layer is drawn, with `previews` (layers being edited) applied.
pub(super) fn layer_params(doc: &Document, previews: &[(usize, Layer)]) -> Vec<LayerParams> {
    doc.layers()
        .iter()
        .enumerate()
        .map(|(i, layer)| {
            let layer = previews
                .iter()
                .find(|(index, _)| *index == i)
                .map_or(layer, |(_, preview)| preview);
            LayerParams::from_layer(layer)
        })
        .collect()
}

/// Uploads the meshes of every layer (removed ones too, so undoing a
/// removal is instant) and frees those no layer uses.
pub(super) fn sync_meshes<'a>(
    render_state: Option<&egui_wgpu::RenderState>,
    doc: &'a Document,
    previews: impl Iterator<Item = &'a MeshScene>,
    subsets: &[gw_render::FaceSubset],
) {
    let Some(rs) = render_state else {
        return;
    };
    let mut renderer = rs.renderer.write();
    if let Some(res) = renderer.callback_resources.get_mut::<ViewportResources>() {
        let scenes = doc
            .layers()
            .iter()
            .filter_map(|l| l.mesh_scene())
            .chain(previews);
        res.scene
            .sync_meshes(&rs.device, &rs.queue, scenes, subsets);
    }
}

/// The image of the faces seen that `stroke` tests against (see
/// `FaceStroke::needs_seen`), drawn on the GPU: far faster than the stroke
/// draws it itself on heavy meshes. `None` where it can't be (on the web,
/// before the meshes are synced, or with one cropped, whose faces are drawn
/// in parts that aren't numbered as the faces are).
pub(super) fn render_face_ids(
    render_state: Option<&egui_wgpu::RenderState>,
    doc: &Document,
    stroke: &gw_core::faces::FaceStroke,
) -> Option<Vec<u32>> {
    let rs = render_state?;
    let cropped =
        |l: &Layer| l.is_mesh() && l.is_shown() && l.crop.as_ref().is_some_and(Crop::is_on);
    if doc.layers().iter().any(cropped) {
        return None;
    }
    let (view_proj, size) = stroke.seen_view();
    let placed = doc.placed_primitives();
    // Numbered as the stroke numbers them: in order, one after another.
    let mut first = 0;
    let draws: Vec<gw_render::FaceIdDraw> = placed
        .iter()
        .map(|p| {
            let draw = gw_render::FaceIdDraw {
                primitive: p.primitive,
                matrix: p.matrix,
                first,
                hidden: doc.faces().hidden.get(&p.key).map(|b| &b.words[..]),
            };
            first += (p.primitive.indices.len() / 3) as u32;
            draw
        })
        .collect();
    let mut renderer = rs.renderer.write();
    let res = renderer.callback_resources.get_mut::<ViewportResources>()?;
    let size = size.map(|v| v as u32);
    res.scene
        .render_face_ids(&rs.device, &rs.queue, view_proj, size, &draws)
}

/// "N splats, M triangles in K layer(s)", for `GausswerkApp::status`.
pub(super) fn scene_summary(doc: &Document, sh_degree: u32) -> String {
    let live = doc.layers().iter().filter(|l| !l.removed);
    let triangles: usize = live
        .clone()
        .filter_map(|l| l.mesh_scene())
        .map(|s| s.stats().triangles)
        .sum();
    let layers = live.count();
    let splats = doc.splats().len();
    let (n_splats, n_triangles) = (splats, triangles);
    let (splats, triangles) = (format_count(splats), format_count(triangles));
    match (n_splats, n_triangles) {
        (_, 0) => format!("{splats} splats in {layers} layer(s), SH degree {sh_degree}"),
        (0, _) => format!("{triangles} triangles in {layers} layer(s)"),
        _ => format!("{splats} splats and {triangles} triangles in {layers} layers"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_layout_holds_whole_degrees() {
        for (floats, degree) in [(0, 0), (8, 0), (9, 1), (24, 2), (45, 3), (72, 3)] {
            assert_eq!(stored_degree(floats), degree, "{floats} floats");
        }
    }
}
