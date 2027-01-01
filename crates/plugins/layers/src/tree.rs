//! The Layers panel's tree: the Scene on top, then the layers grouped by
//! kind, splats then meshes (then the measurements, saved views and camera
//! paths: `measurements.rs`, `views.rs`, `paths.rs`), each group in the
//! order the user gave it, a mesh layer of more than one node unfolding to
//! its nodes, and a cropped layer to its crop volumes. Layer order
//! doesn't matter to the picture, and only layers of the same kind can be merged, so a drag
//! moves or merges a layer within its group.

use gw_plugin_api::gw_core::crop::{Crop, CropShape};
use gw_plugin_api::gw_core::mesh::MeshScene;
use gw_plugin_api::gw_core::{Edit, LayerChange};
use gw_plugin_api::{ActiveObject, EditorContext, icons};
use gw_plugin_kit::form::{CheckboxLook, Fold, Form, Place};
use gw_plugin_kit::widgets;

use crate::rename::Row;
use crate::{LayersPanel, triangles};

/// What every row of a frame's tree reads.
struct Shown {
    /// Live splat (or triangle) count per layer.
    counts: Vec<usize>,
    /// The highest SH band the document stores.
    stored_band: u8,
    object: ActiveObject,
    /// Whether `object` became active since the tree was last drawn: what
    /// it's under unfolds, and its row is scrolled to.
    reveal: bool,
    /// The nodes above `object`, if it's a node.
    above: Vec<usize>,
}

impl Shown {
    /// Whether `object` is what's to be seen now.
    fn reveals(&self, object: ActiveObject) -> bool {
        self.reveal && self.object == object
    }

    /// Whether what's to be seen is layer `layer` or under it.
    fn reveals_in(&self, layer: usize) -> bool {
        self.reveal && self.object.layer() == Some(layer)
    }

    /// Whether what's to be seen is under layer `layer`.
    fn reveals_under(&self, layer: usize) -> bool {
        self.reveals_in(layer) && self.object != ActiveObject::Layer(layer)
    }

    /// Whether what's to be seen is under node `node` of layer `layer`.
    fn reveals_under_node(&self, layer: usize, node: usize) -> bool {
        self.reveals_in(layer) && self.above.contains(&node)
    }
}

/// How a line folds: unfolded now if `now`, else as it is, open at first if
/// `open`.
fn fold(now: bool, open: bool) -> Fold {
    match (now, open) {
        (true, _) => Fold::Unfold,
        (false, true) => Fold::Open,
        (false, false) => Fold::Closed,
    }
}

/// The group `title` of the tree, with the rows `under` writes; `unfold` opens
/// it.
pub(crate) fn group(form: &mut Form, title: &str, unfold: bool, under: impl FnOnce(&mut Form)) {
    form.scope(title, |form| {
        let line = |form: &mut Form| {
            form.dim(title);
        };
        form.branch(fold(unfold, true), line, under);
    });
}

impl LayersPanel {
    pub(crate) fn list(&mut self, form: &mut Form, ctx: &mut EditorContext<'_>) {
        let doc = ctx.document();
        let object = ctx.active_object();
        let scene_of = |layer: usize| doc.layers()[layer].mesh_scene();
        let above = match object {
            ActiveObject::Node { layer, node } => scene_of(layer).map_or(Vec::new(), |scene| {
                let parent = |&n: &usize| scene.nodes[n].parent;
                std::iter::successors(parent(&node), parent).collect()
            }),
            _ => Vec::new(),
        };
        let shown = Shown {
            counts: self.counts(ctx),
            stored_band: Self::stored_band(ctx),
            object,
            reveal: self.reveals(object),
            above,
        };
        let scene = form
            .item("Scene", object == ActiveObject::Scene)
            .icon(icons::GLOBE_HEMISPHERE_WEST)
            .reveal(shown.reveals(ActiveObject::Scene))
            .hint("What every layer shares: the environment, the sun, relighting, exposure.");
        if scene.clicked() {
            ctx.set_active_object(ActiveObject::Scene);
        }
        for (mesh, title) in [(false, "Splats"), (true, "Meshes")] {
            // Top of the list = top of the order.
            let layers: Vec<usize> = doc
                .layer_order()
                .iter()
                .rev()
                .copied()
                .filter(|&i| !doc.layers()[i].removed && doc.layers()[i].is_mesh() == mesh)
                .collect();
            if layers.is_empty() {
                continue;
            }
            let unfold = layers.iter().any(|&layer| shown.reveals_in(layer));
            group(form, title, unfold, |form| {
                for index in layers {
                    form.scope(index, |form| self.layer_row(form, ctx, index, &shown));
                }
            });
        }
        self.measurement_group(form, ctx);
        self.view_group(form, ctx);
        self.path_group(form, ctx);
    }

    /// Layer `index`'s row, which unfolds to its crop volumes, and its nodes
    /// if it's a mesh layer of more than one.
    fn layer_row(
        &mut self,
        form: &mut Form,
        ctx: &mut EditorContext<'_>,
        index: usize,
        shown: &Shown,
    ) {
        let layer = &ctx.document().layers()[index];
        let volumes = layer.crop.as_ref().filter(|c| !c.volumes.is_empty());
        let nodes = layer.mesh_scene().filter(|s| s.nodes.len() > 1);
        // Both the row and what's under it make edits.
        let ctx = std::cell::RefCell::new(ctx);
        let line = |form: &mut Form| self.layer_line(form, &mut ctx.borrow_mut(), index, shown);
        if volumes.is_none() && nodes.is_none() {
            form.leaf(line);
            return;
        }
        // Unfolded at first with volumes, so they're seen to be there.
        let fold = fold(shown.reveals_under(index), volumes.is_some());
        form.branch(fold, line, |form| {
            let ctx = &mut ctx.borrow_mut();
            if let Some(crop) = volumes {
                for volume in 0..crop.volumes.len() {
                    // Not by the number alone, which is a node's too.
                    form.scope(format!("volume {volume}"), |form| {
                        volume_row(form, ctx, crop, (index, volume), shown);
                    });
                }
            }
            if let Some(scene) = nodes {
                for root in scene.children(None) {
                    node_row(form, ctx, scene, (index, root), shown);
                }
            }
        });
    }

    /// What's on layer `index`'s row: its eye, and its name with its
    /// count, or the field it's being renamed in.
    fn layer_line(
        &mut self,
        form: &mut Form,
        ctx: &mut EditorContext<'_>,
        index: usize,
        shown: &Shown,
    ) {
        let doc = ctx.document();
        let layer = &doc.layers()[index];
        if eye(form, layer.visible, "Visible", "Show or hide this layer") {
            let visible = !layer.visible;
            let name = if visible { "Show Layer" } else { "Hide Layer" };
            Self::change_layer(ctx, index, name, LayerChange::Visible(visible));
        }
        if self.rename_line(form, ctx, Row::Layer, index) {
            return;
        }
        let count = shown.counts[index];
        let count = match layer.is_mesh() {
            true => triangles(count),
            false => widgets::format_count(count),
        };
        let (sh, sh_hint) = Self::sh_detail(ctx, index, shown.stored_band);
        // Only layers of a kind move among and merge into each other.
        let kind = if layer.is_mesh() { "meshes" } else { "splats" };
        let object = ActiveObject::Layer(index);
        let row = form
            .item(&layer.name, shown.object == object)
            .reveal(shown.reveals(object))
            .detail(format!("{sh}{count}"))
            .dimmed(!layer.visible)
            .key(index)
            .drag(kind)
            .takes_beside(kind)
            .takes_onto(kind, format!("Merge into {}", layer.name))
            .hint(format!(
                "Double-click to rename, right-click for more. Drag to reorder, or onto \
                 another layer of the same kind to merge into it.{sh_hint}"
            ))
            .menu(|form| self.layer_menu(form, ctx, index));
        if row.clicked() {
            ctx.set_active_layer(index);
        }
        if row.double_clicked() {
            self.start_rename(doc, Row::Layer, index);
        }
        match row.dropped() {
            Some((target, Place::Onto)) => Self::merge(ctx, index, target),
            Some((target, place)) => {
                let edit = Edit::MoveLayer {
                    layer: index,
                    target,
                    above: place == Place::Above,
                };
                ctx.edit("Move Layer", edit);
            }
            None => {}
        }
    }

    /// The SH bands layer `index` uses, before its count and in its tooltip:
    /// nothing if the scene stores none.
    fn sh_detail(ctx: &EditorContext<'_>, index: usize, stored_band: u8) -> (String, String) {
        if ctx.document().layers()[index].is_mesh() || stored_band == 0 {
            return (String::new(), String::new());
        }
        let Some(bands) = Self::layer_bands(ctx, index) else {
            return ("SH… · ".to_owned(), String::new());
        };
        let hint = format!(
            "\n\nSH {}: {} of {} splats ({:.1} %) have view-dependent color \
             (the scene stores SH {stored_band}).",
            bands.highest(),
            widgets::format_count(bands.view_dependent() as usize),
            widgets::format_count(bands.total() as usize),
            100.0 * bands.view_dependent() as f64 / bands.total().max(1) as f64,
        );
        (format!("SH{} · ", bands.highest()), hint)
    }
}

/// Node `node` of layer `layer`'s row, and under it the rows of its
/// children while it's unfolded.
fn node_row(
    form: &mut Form,
    ctx: &mut EditorContext<'_>,
    scene: &MeshScene,
    (layer, node): (usize, usize),
    shown: &Shown,
) {
    form.scope(node, |form| {
        let children: Vec<usize> = scene.children(Some(node)).collect();
        if children.is_empty() {
            form.leaf(|form| node_line(form, ctx, scene, (layer, node), shown));
            return;
        }
        let ctx = std::cell::RefCell::new(ctx);
        form.branch(
            fold(shown.reveals_under_node(layer, node), false),
            |form| node_line(form, &mut ctx.borrow_mut(), scene, (layer, node), shown),
            |form| {
                for child in children {
                    node_row(form, &mut ctx.borrow_mut(), scene, (layer, child), shown);
                }
            },
        );
    });
}

/// What's on a node's row: its eye, and its name with its triangles.
fn node_line(
    form: &mut Form,
    ctx: &mut EditorContext<'_>,
    scene: &MeshScene,
    (layer, node): (usize, usize),
    shown: &Shown,
) {
    let n = &scene.nodes[node];
    let hint = "Show or hide this node and the nodes under it";
    if eye(form, n.visible, "Visible", hint) {
        let name = if n.visible { "Hide Node" } else { "Show Node" };
        LayersPanel::set_nodes_visible(ctx, layer, name, [node], !n.visible);
    }
    let (mut count, mut hover) = (String::new(), String::new());
    if let Some(mesh) = &n.mesh {
        count = triangles(mesh.primitives.iter().map(|p| p.triangle_count()).sum());
        let materials: Vec<&str> = mesh
            .primitives
            .iter()
            .map(|p| p.material.name.as_str())
            .filter(|m| !m.is_empty())
            .collect();
        hover = format!("Mesh {:?}: {count}", mesh.name);
        if !materials.is_empty() {
            hover += &format!("\nMaterials: {}", materials.join(", "));
        }
    }
    let object = ActiveObject::Node { layer, node };
    let row = form
        .item(&n.name, shown.object == object)
        .detail(count)
        .dimmed(!n.visible)
        .reveal(shown.reveals(object))
        .hint(hover)
        .menu(|form| LayersPanel::node_menu(form, ctx, layer, node));
    if row.clicked() {
        ctx.set_active_object(object);
    }
}

/// The name of volume `k` of `crop`: what it does and its shape ("Crop
/// box", "Cut sphere"), numbered when there are several.
pub(crate) fn volume_name(crop: &Crop, k: usize) -> String {
    let v = &crop.volumes[k];
    let what = if v.cut { "Cut" } else { "Crop" };
    let shape = match v.shape {
        CropShape::Box => "box",
        CropShape::Sphere => "sphere",
    };
    if crop.volumes.len() > 1 {
        format!("{what} {shape} {}", k + 1)
    } else {
        format!("{what} {shape}")
    }
}

/// The icon of a volume that keeps what's inside it, or cuts it away.
pub(crate) fn volume_icon(cut: bool) -> &'static str {
    if cut { icons::SCISSORS } else { icons::CROP }
}

/// Crop volume `volume` of layer `layer`'s row: its eye, which turns it
/// off without losing it, and its name, which makes it the active object.
fn volume_row(
    form: &mut Form,
    ctx: &mut EditorContext<'_>,
    crop: &Crop,
    (layer, volume): (usize, usize),
    shown: &Shown,
) {
    let v = &crop.volumes[volume];
    let object = ActiveObject::CropVolume { layer, volume };
    form.leaf(|form| {
        let hint = "Turn the volume on or off: off, it cuts nothing but stays";
        if eye(form, v.enabled, "On", hint) {
            LayersPanel::set_volume_enabled(ctx, layer, volume, !v.enabled);
        }
        let row = form
            .item(volume_name(crop, volume), shown.object == object)
            .reveal(shown.reveals(object))
            .icon(volume_icon(v.cut))
            .dimmed(!v.enabled)
            .hint(if v.cut {
                "Cuts away what's inside it of the layer."
            } else {
                "Keeps what's inside it of the layer (with several, inside any of them)."
            })
            .menu(|form| LayersPanel::volume_menu(form, ctx, crop, (layer, volume)));
        if row.clicked() {
            ctx.set_active_object(object);
        }
    });
}

/// An eye that shows or hides what its row is (or turns it on and off);
/// returns whether it was clicked. Named `name` for assistive technology
/// and tests, and checked while shown.
pub(crate) fn eye(form: &mut Form, visible: bool, name: &str, hint: &str) -> bool {
    let mut on = visible;
    let look = CheckboxLook::Icons(icons::EYE, icons::EYE_SLASH);
    form.checkbox(name, &mut on).look(look).hint(hint).changed()
}
