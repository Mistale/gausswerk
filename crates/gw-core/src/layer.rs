//! Layers: groups of splats (or a mesh scene) with their own transform,
//! visibility and color adjustment, plus copying splats out of the document
//! and merging layers.

use glam::{Mat3, Mat4, Vec3};

use crate::capture::{CaptureRef, LostCapture};
use crate::crop::Crop;
use crate::encoding::{SH_C0, logit, sigmoid};
use crate::mesh::{FlatMesh, MeshNode, MeshScene, PlacedSplats};
use crate::plugin_data::PluginData;
use crate::transform::transform_splats;
use crate::{AddedLayer, Command, Document, Snapshot, SplatCloud, SplatState, SplatsMut, Trs};

/// A per-layer color adjustment. Hue, saturation and brightness are all
/// linear in RGB, so the whole adjustment is a 3×3 matrix ([`ColorAdjust::matrix`])
/// that can be baked into SH coefficients exactly, view-dependent color included.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColorAdjust {
    /// Rotation around the gray axis, in degrees.
    pub hue_deg: f32,
    /// 0 = grayscale, 1 = unchanged.
    pub saturation: f32,
    /// Color multiplier.
    pub brightness: f32,
    /// Opacity multiplier.
    pub opacity: f32,
}

impl ColorAdjust {
    pub const IDENTITY: Self = Self {
        hue_deg: 0.0,
        saturation: 1.0,
        brightness: 1.0,
        opacity: 1.0,
    };

    /// The adjustment as a matrix applied to linear RGB:
    /// brightness × saturation × hue rotation.
    pub fn matrix(&self) -> Mat3 {
        // Rodrigues rotation about the gray axis keeps grays gray.
        let u = Vec3::ONE.normalize();
        let (s, c) = self.hue_deg.to_radians().sin_cos();
        let cross = Mat3::from_cols(
            Vec3::new(0.0, u.z, -u.y),
            Vec3::new(-u.z, 0.0, u.x),
            Vec3::new(u.y, -u.x, 0.0),
        );
        let outer = Mat3::from_cols(u * u.x, u * u.y, u * u.z);
        let hue = Mat3::IDENTITY * c + outer * (1.0 - c) + cross * s;
        // Mixing towards luminance (Rec. 709 weights) also keeps grays gray.
        let luma = Vec3::new(0.2126, 0.7152, 0.0722);
        let to_luma = Mat3::from_cols(
            Vec3::splat(luma.x),
            Vec3::splat(luma.y),
            Vec3::splat(luma.z),
        );
        let saturation = Mat3::IDENTITY * self.saturation + to_luma * (1.0 - self.saturation);
        saturation * hue * self.brightness
    }
}

impl Default for ColorAdjust {
    fn default() -> Self {
        Self::IDENTITY
    }
}

/// How a layer takes part in contact shadows: soft shadows from the sky
/// between meshes and splats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContactShadowSettings {
    /// Blocks the sky for other layers (a mesh layer: for itself too).
    pub casts: bool,
    /// Gets darker where something blocks its sky.
    pub receives: bool,
    /// Splat layers: captured together with what's around them, so how they
    /// shade each other is in their colors already and isn't added again.
    /// Turned off, the layer counts as added to the capture (like a mesh):
    /// it shades captured splats, and is shaded by everything but itself.
    pub captured: bool,
}

impl Default for ContactShadowSettings {
    fn default() -> Self {
        Self {
            casts: true,
            receives: true,
            captured: true,
        }
    }
}

/// What a layer holds.
#[derive(Clone, Debug, PartialEq)]
pub enum LayerContent {
    /// The splats in [`Snapshot::splats`](crate::Snapshot::splats) whose
    /// [`Snapshot::layer_of`](crate::Snapshot::layer_of) entry points at this
    /// layer.
    Splats,
    /// A mesh scene; the layer has no splats.
    Mesh(MeshScene),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    pub name: String,
    /// Local-to-world transform of the layer's splats or meshes.
    pub transform: Trs,
    pub visible: bool,
    pub adjust: ColorAdjust,
    pub contact_shadows: ContactShadowSettings,
    /// Splat layers: follow the scene's lights when splats are relit
    /// (the Scene's Relight). Off for layers that aren't lit surfaces, like a sky.
    pub relit: bool,
    /// Splat layers: how bright the light was when the splats were captured,
    /// relative to the environment map (above 0), which relighting divides
    /// out. The layer's rather than the scene's, as scans taken at different
    /// times lie side by side in one.
    pub captured_light: f32,
    /// Splat layers: the scene's light is in their colors already (Splats
    /// from Mesh, Bake Lighting), so they're shown as they are, without the
    /// exposure and contact shadows that would light them a second time.
    pub light_baked: bool,
    /// Splat layers: the capture (COLMAP cameras, priors) the splats were
    /// trained from, in the layer's local space, if one is attached.
    pub capture: Option<CaptureRef>,
    /// Splat layers: the capture the layer had where it was saved, if it
    /// wasn't read again (and `capture` is `None`).
    pub lost_capture: Option<LostCapture>,
    /// Splat layers: crop volumes that hide the splats outside them (or
    /// inside cutting ones), see [`crate::crop`].
    pub crop: Option<Crop>,
    /// Deleted layers stay in [`Snapshot::layers`](crate::Snapshot::layers) so indices stay stable.
    pub removed: bool,
    pub content: LayerContent,
    /// Plugins' own data about the layer, saved in projects: see
    /// [`crate::plugin_data`].
    pub plugin_data: PluginData,
}

impl Layer {
    /// A splat layer.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            transform: Trs::IDENTITY,
            visible: true,
            adjust: ColorAdjust::IDENTITY,
            contact_shadows: ContactShadowSettings::default(),
            relit: true,
            captured_light: 1.0,
            light_baked: false,
            capture: None,
            lost_capture: None,
            crop: None,
            removed: false,
            content: LayerContent::Splats,
            plugin_data: PluginData::new(),
        }
    }

    /// A mesh layer.
    pub fn mesh(name: impl Into<String>, scene: MeshScene) -> Self {
        Self {
            content: LayerContent::Mesh(scene),
            ..Self::new(name)
        }
    }

    /// Whether a splat of this layer centered at `local` (layer space) is
    /// left by its crop, if it has one.
    pub fn keeps(&self, local: glam::Vec3) -> bool {
        self.crop.as_ref().is_none_or(|c| c.keeps(local))
    }

    /// Exists and is visible.
    pub fn is_shown(&self) -> bool {
        self.visible && !self.removed
    }

    /// The mesh scene, if this is a mesh layer.
    pub fn mesh_scene(&self) -> Option<&MeshScene> {
        match &self.content {
            LayerContent::Mesh(scene) => Some(scene),
            LayerContent::Splats => None,
        }
    }

    pub fn is_mesh(&self) -> bool {
        self.mesh_scene().is_some()
    }

    /// Whether the two layers hold the same kind of content, so they can be
    /// merged.
    pub fn same_kind(&self, other: &Layer) -> bool {
        self.is_mesh() == other.is_mesh()
    }
}

/// Bakes a color matrix and opacity factor into the splats at `indices`.
pub(crate) fn bake_color(cloud: &mut SplatsMut<'_>, indices: &[u32], color: Mat3, opacity: f32) {
    let n = cloud.sh_rest_count();
    let per_channel = n / 3;
    let gray = Vec3::splat(0.5);
    for &i in indices {
        let i = i as usize;
        // Color = 0.5 + C0·dc + Σ Y_k·rest_k, so: dc' = (M(0.5 + C0·dc) − 0.5) / C0
        // and every higher coefficient (an RGB triple) simply gets M.
        let base = gray + Vec3::from(cloud.sh_dc[i]) * SH_C0;
        cloud.sh_dc[i] = ((color * base - gray) / SH_C0).into();
        let rest = cloud.sh_rest.row_mut(i);
        for k in 0..per_channel {
            let v = Vec3::new(rest[k], rest[per_channel + k], rest[2 * per_channel + k]);
            let v = color * v;
            rest[k] = v.x;
            rest[per_channel + k] = v.y;
            rest[2 * per_channel + k] = v.z;
        }
        if opacity != 1.0 {
            cloud.opacities[i] = logit(sigmoid(cloud.opacities[i]) * opacity);
        }
    }
}

/// Copies the splats at `indices` with their layers' transforms and color
/// adjustments baked in, so they look the same without any layer.
pub fn extract_world(doc: &Snapshot, indices: &[u32]) -> SplatCloud {
    let mut out = doc.splats().subset(indices);
    for (layer_index, layer) in doc.layers().iter().enumerate() {
        let members: Vec<u32> = indices
            .iter()
            .enumerate()
            .filter(|&(_, &i)| doc.layer_of()[i as usize] as usize == layer_index)
            .map(|(j, _)| j as u32)
            .collect();
        if members.is_empty() {
            continue;
        }
        if layer.adjust != ColorAdjust::IDENTITY {
            bake_color(
                &mut out.columns_mut(),
                &members,
                layer.adjust.matrix(),
                layer.adjust.opacity,
            );
        }
        if layer.transform != Trs::IDENTITY {
            transform_splats(&mut out.columns_mut(), &members, layer.transform.matrix());
        }
    }
    out
}

/// Everything that is visible, flattened to one cloud for export: deleted,
/// hidden and cropped splats and hidden or removed layers are left out.
pub fn flatten(doc: &Document) -> SplatCloud {
    let indices: Vec<u32> = (0..doc.states().len() as u32)
        .filter(|&i| doc.is_drawn(i as usize))
        .collect();
    extract_world(doc, &indices)
}

/// The visible mesh layers as one list of triangles, in world space, for
/// export (hidden faces left out).
pub fn flatten_meshes(doc: &Document) -> FlatMesh {
    let mut out = FlatMesh::default();
    for (i, layer) in doc.layers().iter().enumerate() {
        if let (Some(scene), true) = (doc.scene_as_shown(i), layer.is_shown()) {
            scene.flatten_into(
                doc.layer_matrix(i),
                layer.adjust.matrix(),
                layer.adjust.opacity,
                &mut out,
            );
        }
    }
    out
}

/// The visible mesh layers as one scene, for export: a root node per layer
/// holding `root × ` its transform (`root` can turn the scene's up axis to
/// +Y, say), under it the layer's visible nodes. Color adjustments and node
/// tints are baked into the meshes (see [`crate::tint`]). Hidden faces are
/// left out.
pub fn export_meshes(doc: &Document, root: Mat4) -> MeshScene {
    let mut out = MeshScene::default();
    let mut baker = crate::tint::TintBaker::default();
    for (i, layer) in doc.layers().iter().enumerate() {
        let (Some(scene), true) = (doc.scene_as_shown(i), layer.is_shown()) else {
            continue;
        };

        let layer_node = out.nodes.len();
        out.nodes.push(MeshNode::new(
            layer.name.clone(),
            None,
            root * doc.layer_matrix(i),
        ));
        let resolved = scene.resolve();
        // Where each node went; hidden ones (and so their children) are left out.
        let mut moved_to = vec![None; scene.nodes.len()];
        for (j, (node, r)) in scene.nodes.iter().zip(&resolved).enumerate() {
            if !r.visible {
                continue;
            }
            let parent = match node.parent {
                Some(p) => moved_to[p],
                None => Some(layer_node),
            };
            let mut copy = MeshNode::new(node.name.clone(), parent, node.local);
            copy.mesh = node.mesh.as_ref().map(|mesh| {
                baker.mesh(
                    mesh,
                    layer.adjust.matrix() * r.tint,
                    layer.adjust.opacity * r.opacity,
                )
            });
            moved_to[j] = Some(out.nodes.len());
            out.nodes.push(copy);
        }
    }
    out
}

/// The visible splat layers, for export: a cloud per layer, its drawn splats
/// in the layer's own space with its color adjustment baked in, placed by
/// `root × ` its transform (as in [`export_meshes`]). Layers with no splat
/// drawn are left out.
pub fn export_splats(doc: &Document, root: Mat4) -> Vec<PlacedSplats> {
    let mut out = Vec::new();
    for (i, layer) in doc.layers().iter().enumerate() {
        let drawn: Vec<u32> = doc
            .layer_indices(i)
            .into_iter()
            .filter(|&s| doc.is_drawn(s as usize))
            .collect();
        if drawn.is_empty() {
            continue;
        }
        let mut cloud = doc.splats().subset(&drawn);
        if layer.adjust != ColorAdjust::IDENTITY {
            let all: Vec<u32> = (0..cloud.len() as u32).collect();
            bake_color(
                &mut cloud.columns_mut(),
                &all,
                layer.adjust.matrix(),
                layer.adjust.opacity,
            );
        }
        out.push(PlacedSplats {
            name: layer.name.clone(),
            transform: root * doc.layer_matrix(i),
            cloud,
        });
    }
    out
}

/// Several commands as one undo step.
pub(crate) struct Batch {
    pub name: String,
    pub commands: Vec<Box<dyn Command>>,
}

impl Batch {
    /// `commands` as one: alone if there's one, `None` if there are none.
    pub(crate) fn of(name: &str, mut commands: Vec<Box<dyn Command>>) -> Option<Box<dyn Command>> {
        match commands.len() {
            0 | 1 => commands.pop(),
            _ => Some(Box::new(Self {
                name: name.into(),
                commands,
            })),
        }
    }
}

/// A command as a boxed one (a trait object), if there is one.
pub(crate) fn boxed(command: Option<impl Command + 'static>) -> Option<Box<dyn Command>> {
    command.map(|c| Box::new(c) as Box<dyn Command>)
}

impl Command for Batch {
    fn name(&self) -> &str {
        &self.name
    }

    fn apply(&mut self, doc: &mut Document) {
        for c in &mut self.commands {
            c.apply(doc);
        }
    }

    fn revert(&mut self, doc: &mut Document) {
        for c in self.commands.iter_mut().rev() {
            c.revert(doc);
        }
    }
}

/// Adds splats as a new layer (paste, duplicate, import), shown right
/// above the active layer. The new layer becomes active.
pub(crate) struct AddLayer {
    name: String,
    /// The splats to add while the command isn't applied. Applying hands them
    /// to the document and reverting takes them back, so the history holds no
    /// second copy of them (gigabytes when duplicating a big scene).
    data: SplatCloud,
    layer: Layer,
    select: bool,
    /// While applied: what the document needs to take the layer back, and
    /// the layer that was active before.
    added: Option<(AddedLayer, usize)>,
}

impl AddLayer {
    /// `data` is in world space (the new layer starts with no transform).
    /// With `select`, the new splats come in selected.
    ///
    /// The splats go in in Morton order of their positions, whatever order
    /// `data` has them in, so they draw as fast as a file's
    /// ([`SplatCloud::morton_order`]): refer to the new splats as a layer,
    /// not by where they were in `data`.
    pub(crate) fn new(
        name: impl Into<String>,
        mut data: SplatCloud,
        layer: Layer,
        select: bool,
    ) -> Self {
        // Here rather than in `apply`, so that a redo doesn't do it again.
        let order = data.morton_order();
        data.permute(&order);
        Self {
            name: name.into(),
            data,
            layer,
            select,
            added: None,
        }
    }

    /// Adds a mesh layer (`layer` holds the scene).
    pub(crate) fn mesh(name: impl Into<String>, layer: Layer) -> Self {
        Self::new(name, SplatCloud::with_capacity(0, 0), layer, false)
    }

    /// Adds a copy of layer `index`, named after it.
    pub(crate) fn copy_of(name: impl Into<String>, doc: &Document, index: usize) -> Self {
        let mut copy = doc.layers()[index].clone();
        copy.name = format!("{} copy", copy.name);
        if copy.is_mesh() {
            return Self::mesh(name, copy);
        }
        // The splats as they are in the layer's own space, so the copy
        // keeps the same transform and color settings.
        let members = doc.indices_where(|i| {
            usize::from(doc.layer_of()[i]) == index && !doc.states()[i].is_deleted()
        });
        Self::new(name, doc.splats().subset(&members), copy, false)
    }
}

impl Command for AddLayer {
    fn name(&self) -> &str {
        &self.name
    }

    fn apply(&mut self, doc: &mut Document) {
        let old_active = doc.active_layer();
        // Shown right above the active layer.
        let above = doc
            .layer_order()
            .iter()
            .position(|&l| l == old_active)
            .map_or(usize::MAX, |p| p + 1);
        let mut state = SplatState::default();
        state.set(SplatState::SELECTED, self.select);
        // Taken (leaving an empty cloud): the document drops it once copied.
        let data = std::mem::take(&mut self.data);
        let added = doc.add_layer(self.layer.clone(), data, state, above);
        doc.set_active_layer(added.index());
        self.added = Some((added, old_active));
    }

    fn revert(&mut self, doc: &mut Document) {
        let Some((added, old_active)) = self.added.take() else {
            return;
        };
        // Later commands are undone already, so the layer is the last one.
        let (_, data) = doc.undo_add_layer(added);
        self.data = data;
        doc.set_active_layer(old_active);
    }
}

/// Changes the order layers are shown in ([`Snapshot::layer_order`](crate::Snapshot::layer_order)).
pub(crate) struct SetLayerOrder {
    old: Vec<usize>,
    new: Vec<usize>,
}

impl SetLayerOrder {
    /// Moves `layer` right above (or below) layer `target` in the shown
    /// order; `None` if that changes nothing.
    pub(crate) fn moving(doc: &Document, layer: usize, target: usize, above: bool) -> Option<Self> {
        let old = doc.layer_order().to_vec();
        if layer == target || !old.contains(&target) {
            return None;
        }
        let mut new = old.clone();
        new.retain(|&l| l != layer);
        let at = new.iter().position(|&l| l == target)? + usize::from(above);
        new.insert(at, layer);
        (new != old).then_some(Self { old, new })
    }
}

impl Command for SetLayerOrder {
    fn name(&self) -> &str {
        "Move Layer"
    }

    fn apply(&mut self, doc: &mut Document) {
        doc.set_layer_order(self.new.clone());
    }

    fn revert(&mut self, doc: &mut Document) {
        doc.set_layer_order(self.old.clone());
    }
}

/// Changes a layer's settings (name, visibility, transform, color).
pub(crate) struct SetLayer {
    pub name: String,
    pub index: usize,
    pub old: Layer,
    pub new: Layer,
}

impl Command for SetLayer {
    fn name(&self) -> &str {
        &self.name
    }

    fn apply(&mut self, doc: &mut Document) {
        *doc.layer_mut(self.index) = self.new.clone();
    }

    fn revert(&mut self, doc: &mut Document) {
        *doc.layer_mut(self.index) = self.old.clone();
    }
}

/// Removes a layer (its splats stay in the data, hidden with it).
pub(crate) struct RemoveLayer {
    index: usize,
    old_active: usize,
}

impl RemoveLayer {
    pub(crate) fn new(index: usize) -> Self {
        Self {
            index,
            old_active: 0,
        }
    }
}

impl Command for RemoveLayer {
    fn name(&self) -> &str {
        "Delete Layer"
    }

    fn apply(&mut self, doc: &mut Document) {
        self.old_active = doc.active_layer();
        doc.layer_mut(self.index).removed = true;
        if doc.active_layer() == self.index {
            doc.set_active_layer(doc.fallback_layer(self.index));
        }
    }

    fn revert(&mut self, doc: &mut Document) {
        doc.layer_mut(self.index).removed = false;
        doc.set_active_layer(self.old_active);
    }
}

/// Moves all splats (or mesh nodes) of layer `src` into layer `dst`, baking
/// the difference in transform and color so they look the same, then
/// removes `src`.
pub(crate) struct MergeLayer {
    src: usize,
    dst: usize,
    kind: MergeKind,
    old_active: usize,
}

enum MergeKind {
    Splats {
        indices: Vec<u32>,
        /// Transform from `src`'s local space into `dst`'s.
        local: Mat4,
        color: Mat3,
        opacity: f32,
    },
    /// The difference goes into the moved root nodes' transforms and tints,
    /// so nothing is baked into vertices. Mesh nodes are cheap to copy, so
    /// the scene is simply kept from before and after.
    Meshes { old: MeshScene, merged: MeshScene },
}

impl MergeLayer {
    /// Returns `None` if `src` and `dst` are the same layer or hold
    /// different kinds of content (splats and meshes don't mix).
    pub(crate) fn new(doc: &Document, src: usize, dst: usize) -> Option<Self> {
        let (s, d) = (&doc.layers()[src], &doc.layers()[dst]);
        if src == dst || !s.same_kind(d) {
            return None;
        }
        // dst's adjustment is still applied when rendering, so bake
        // dst⁻¹ · src: the merged content then looks exactly as before.
        let color = d.adjust.matrix().inverse() * s.adjust.matrix();
        let local = d.transform.matrix().inverse() * s.transform.matrix();
        let opacity = s.adjust.opacity / d.adjust.opacity.max(1e-3);
        let kind = match (&s.content, &d.content) {
            (LayerContent::Mesh(from), LayerContent::Mesh(into)) => {
                let mut merged = into.clone();
                merged.append(from, local, color, opacity);
                MergeKind::Meshes {
                    old: into.clone(),
                    merged,
                }
            }
            _ => MergeKind::Splats {
                indices: (0..doc.layer_of().len() as u32)
                    .filter(|&i| doc.layer_of()[i as usize] as usize == src)
                    .collect(),
                local,
                color,
                opacity,
            },
        };
        Some(Self {
            src,
            dst,
            kind,
            old_active: doc.active_layer(),
        })
    }
}

impl Command for MergeLayer {
    fn name(&self) -> &str {
        "Merge Layers"
    }

    fn apply(&mut self, doc: &mut Document) {
        match &self.kind {
            MergeKind::Splats {
                indices,
                local,
                color,
                opacity,
            } => {
                let splats = &mut doc.edit_splats(indices).splats;
                bake_color(splats, indices, *color, *opacity);
                transform_splats(splats, indices, *local);
                doc.move_to_layer(indices, self.dst);
            }
            MergeKind::Meshes { merged, .. } => {
                doc.layer_mut(self.dst).content = LayerContent::Mesh(merged.clone());
            }
        }
        doc.layer_mut(self.src).removed = true;
        doc.set_active_layer(self.dst);
    }

    fn revert(&mut self, doc: &mut Document) {
        match &self.kind {
            MergeKind::Splats {
                indices,
                local,
                color,
                opacity,
            } => {
                doc.move_to_layer(indices, self.src);
                let splats = &mut doc.edit_splats(indices).splats;
                transform_splats(splats, indices, local.inverse());
                bake_color(splats, indices, color.inverse(), 1.0 / opacity);
            }
            MergeKind::Meshes { old, .. } => {
                doc.layer_mut(self.dst).content = LayerContent::Mesh(old.clone());
            }
        }
        doc.layer_mut(self.src).removed = false;
        doc.set_active_layer(self.old_active);
    }
}

#[cfg(test)]
mod tests;
