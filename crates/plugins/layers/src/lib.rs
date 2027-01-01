//! The Layers panel: the outliner, one tree of the layers by kind and the
//! nodes of mesh layers and the layers' crop volumes (`tree.rs`),
//! then the kept measurements (`measurements.rs`), the saved views
//! (`views.rs`) and the camera paths (`paths.rs`),
//! with visibility, renaming in place (`rename.rs`), reordering and merging
//! by drag and drop and a menu per layer (a crop volume's in `volumes.rs`); and under it the active object's header. Picking a
//! layer, a node or a volume there makes it the active object, whose
//! sections Properties shows: a layer's Look and Light are here
//! (`layer_properties.rs`).

mod layer_properties;
mod measurements;
mod paths;
mod rename;
mod tree;
mod views;
mod volumes;

use gw_core::faces::FaceHits;
use gw_core::sh_bands::{self, BandCounts};
use gw_core::{Edit, Faces, LayerChange, SelectionMode, Splats};
use gw_plugin_api::{
    ActiveObject, EditorContext, Panel, PanelAbout, PanelKind, egui, gw_core, icons, modifier_mode,
};
use gw_plugin_kit::form::{self, Form};
use gw_plugin_kit::{PerEdit, widgets};

use self::rename::{Renaming, Row};

/// The Layers plugin.
pub struct LayersPlugin;

/// The plugin, as the app registers it: its build script calls
/// `plugin()` of each plugin crate whose feature is on.
pub fn plugin() -> impl gw_plugin_api::Plugin {
    LayersPlugin
}

impl gw_plugin_api::Plugin for LayersPlugin {
    fn id(&self) -> &str {
        "gausswerk.layers"
    }

    fn name(&self) -> &str {
        "Layers"
    }

    fn register(&self, registry: &mut gw_plugin_api::Registry) {
        registry.register_panel(LayersPanel::default());
        registry.register_panel(layer_properties::LookSection);
        registry.register_panel(layer_properties::LightSection);
    }
}

#[derive(Default)]
pub struct LayersPanel {
    /// The row being renamed in its place, and the name typed so far.
    renaming: Option<Renaming>,
    /// Live splat (or triangle) count per layer.
    counts: PerEdit<Vec<usize>>,
    /// Hidden, locked and deleted splats per layer.
    states: PerEdit<Vec<[usize; 3]>>,
    /// How many splats or faces a layer's crop volume cuts by itself.
    cuts: PerEdit<usize, (usize, usize)>,
    /// The active object when the tree was last drawn: one made active since
    /// is unfolded to and scrolled to.
    shown: Option<ActiveObject>,
}

impl LayersPanel {
    /// Whether `object` became the active one since the tree was last drawn.
    fn reveals(&self, object: ActiveObject) -> bool {
        self.shown != Some(object)
    }

    fn counts(&mut self, ctx: &EditorContext<'_>) -> Vec<usize> {
        let doc = ctx.document();
        let counts = self.counts.get(doc, (), || {
            let mut counts = doc.layer_counts();
            // Mesh layers count triangles.
            for (count, layer) in counts.iter_mut().zip(doc.layers()) {
                if let Some(scene) = layer.mesh_scene() {
                    *count = scene.stats().triangles;
                }
            }
            counts
        });
        counts.clone()
    }

    pub(crate) fn change_layer(
        ctx: &mut EditorContext<'_>,
        layer: usize,
        name: &str,
        change: LayerChange,
    ) {
        ctx.edit(name, Edit::ChangeLayer { layer, change });
    }

    /// Shows or hides nodes of layer `layer`, as one edit.
    fn set_nodes_visible(
        ctx: &mut EditorContext<'_>,
        layer: usize,
        name: &str,
        nodes: impl IntoIterator<Item = usize>,
        visible: bool,
    ) {
        let parts = nodes
            .into_iter()
            .map(|node| Edit::ChangeLayer {
                layer,
                change: LayerChange::NodeVisible { node, visible },
            })
            .collect();
        ctx.edit(name, Edit::Batch(parts));
    }

    /// The live layers `layer` can be merged into (of the same kind), top
    /// to bottom as shown.
    fn merge_targets(ctx: &EditorContext<'_>, layer: usize) -> Vec<usize> {
        let doc = ctx.document();
        doc.layer_order()
            .iter()
            .rev()
            .copied()
            .filter(|&l| {
                l != layer
                    && !doc.layers()[l].removed
                    && doc.layers()[l].same_kind(&doc.layers()[layer])
            })
            .collect()
    }

    /// How many of each layer's splats are hidden, locked and deleted
    /// (hidden and locked ones not counting deleted ones).
    fn state_counts(&mut self, ctx: &EditorContext<'_>) -> Vec<[usize; 3]> {
        let doc = ctx.document();
        let counts = self.states.get(doc, (), || {
            let mut counts = vec![[0; 3]; doc.layers().len()];
            for (state, &layer) in doc.states().iter().zip(doc.layer_of()) {
                let count = &mut counts[usize::from(layer)];
                if state.is_deleted() {
                    count[2] += 1;
                } else {
                    count[0] += usize::from(state.is_hidden());
                    count[1] += usize::from(state.is_locked());
                }
            }
            counts
        });
        counts.clone()
    }

    /// The active object's header, under the list.
    fn header(&mut self, form: &mut Form, ctx: &mut EditorContext<'_>) {
        match ctx.active_object() {
            ActiveObject::Scene => self.scene_header(form, ctx),
            ActiveObject::Node { layer, node } => Self::node_header(form, ctx, layer, node),
            ActiveObject::CropVolume { layer, volume } => {
                self.volume_header(form, ctx, layer, volume);
            }
            ActiveObject::Measurement(k) => self.measurement_header(form, ctx, k),
            ActiveObject::View(k) => self.view_header(form, ctx, k),
            ActiveObject::Path(k) => self.path_header(form, ctx, k),
            object => {
                if let Some(layer) = object.layer() {
                    self.layer_header(form, ctx, layer);
                }
            }
        }
    }

    /// Layer `active`'s header: its name, which a double-click renames, with
    /// its commands in ⋯ at the right; under it one line of counts, and how many
    /// of its splats are hidden, locked and deleted only when any are.
    fn layer_header(&mut self, form: &mut Form, ctx: &mut EditorContext<'_>, active: usize) {
        let doc = ctx.document();
        let layer = &doc.layers()[active];
        let commands = "Rename, duplicate, merge, delete… Copy (Ctrl+C) / Paste (Ctrl+V) / \
                        Duplicate (Ctrl+D) put splats in a new layer.";
        let menu = |form: &mut Form| self.layer_menu(form, ctx, active);
        if title_line(form, &layer.name, true, commands, menu) {
            self.start_rename(doc, Row::Layer, active);
        }
        let count = self.counts(ctx).get(active).copied().unwrap_or(0);
        let mut line = if layer.is_mesh() {
            triangles(count)
        } else {
            format!("{} splats", widgets::format_count(count))
        };
        if !layer.is_mesh()
            && Self::stored_band(ctx) > 0
            && let Some(bands) = Self::layer_bands(ctx, active)
        {
            line += &format!(" · SH {}", bands.highest());
        }
        form.reading(line);
        let states = self.state_counts(ctx);
        let [hidden, locked, deleted] = states.get(active).copied().unwrap_or_default();
        let parts: Vec<String> = [(hidden, "hidden"), (locked, "locked"), (deleted, "deleted")]
            .into_iter()
            .filter(|&(n, _)| n > 0)
            .map(|(n, what)| format!("{} {what}", widgets::format_count(n)))
            .collect();
        if !parts.is_empty() {
            form.reading(parts.join(" · "));
        }
    }

    /// The Scene's header: what it holds.
    fn scene_header(&mut self, form: &mut Form, ctx: &EditorContext<'_>) {
        form.title("Scene");
        let doc = ctx.document();
        let counts = self.counts(ctx);
        let (mut layers, mut splats, mut triangles) = (0, 0, 0);
        for (layer, count) in doc.layers().iter().zip(counts) {
            if layer.removed {
                continue;
            }
            layers += 1;
            if layer.is_mesh() {
                triangles += count;
            } else {
                splats += count;
            }
        }
        let mut parts = vec![match layers {
            1 => "1 layer".to_owned(),
            n => format!("{n} layers"),
        }];
        if splats > 0 {
            parts.push(format!("{} splats", widgets::format_count(splats)));
        }
        if triangles > 0 {
            parts.push(format!("{} triangles", widgets::format_count(triangles)));
        }
        form.reading(parts.join(" · "));
    }

    /// The active node's header: its name, with its commands in ⋯ at the
    /// right, and a line with its triangles and how many nodes are right
    /// under it.
    fn node_header(form: &mut Form, ctx: &mut EditorContext<'_>, layer: usize, node: usize) {
        let Some(scene) = ctx.document().layers()[layer].mesh_scene() else {
            return;
        };
        let n = &scene.nodes[node];
        title_line(form, &n.name, false, "Select its faces.", |form| {
            Self::node_menu(form, ctx, layer, node);
        });
        let mut parts = Vec::new();
        if let Some(mesh) = &n.mesh {
            parts.push(triangles(
                mesh.primitives.iter().map(|p| p.triangle_count()).sum(),
            ));
        }
        match scene.children(Some(node)).count() {
            0 => {}
            1 => parts.push("1 child node".to_owned()),
            c => parts.push(format!("{c} child nodes")),
        }
        form.reading(parts.join(" · "));
    }

    /// The commands for node `node` of mesh layer `layer`: in its row's
    /// context menu and in its header's ⋯.
    fn node_menu(form: &mut Form, ctx: &mut EditorContext<'_>, layer: usize, node: usize) {
        let doc = ctx.document();
        let resolved = doc.layers()[layer].mesh_scene().map(|s| s.resolve());
        let shown = resolved.is_some_and(|nodes| nodes.get(node).is_some_and(|n| n.visible));
        let hint = match shown {
            true => {
                "Select every face of the node and the nodes under it, instead of what was \
                 selected · Shift: add · Ctrl: subtract · Shift+Ctrl: intersect"
            }
            false => "The node is hidden: show it first.",
        };
        let select = form.button("Select contents").enabled(shown).hint(hint);
        if !select.clicked() {
            return;
        }
        let mode = modifier_mode(select.held()).unwrap_or(SelectionMode::Set);
        let name = match mode {
            SelectionMode::Set => "Select Node",
            SelectionMode::Add => "Add Node to Selection",
            SelectionMode::Subtract => "Deselect Node",
            SelectionMode::Intersect => "Intersect Selection with Node",
        };
        // The selection lies in the active layer.
        ctx.set_active_layer(layer);
        let faces = Faces::Hits(node_faces(doc, layer, node));
        ctx.edit(name, Edit::SelectFaces { faces, mode });
    }

    /// The commands for layer `index`: in its row's context menu and in
    /// the active layer's ⋯ under the list.
    fn layer_menu(&mut self, form: &mut Form, ctx: &mut EditorContext<'_>, index: usize) {
        let doc = ctx.document();
        let layer = &doc.layers()[index];
        if form.button("Rename").clicked() {
            self.start_rename(doc, Row::Layer, index);
        }
        let duplicate = form.button("Duplicate");
        if (duplicate.hint("Copy the layer into a new layer above it.")).clicked() {
            ctx.set_active_layer(index);
            ctx.edit("Duplicate Layer", Edit::DuplicateLayer { layer: index });
        }
        let what = if layer.is_mesh() { "face" } else { "splat" };
        let hint = match layer.is_shown() {
            true => format!("Make the layer active and select every {what} in it"),
            false => "The layer is hidden: show it first.".to_owned(),
        };
        let select = form.button("Select contents").enabled(layer.is_shown());
        if select.hint(hint).clicked() {
            Self::select_layer(ctx, index);
        }
        if let Some(crop) = &layer.crop {
            Self::apply_all_button(form, ctx, crop, index);
        }
        Self::merge_menu(form, ctx, index);
        if let Some(scene) = layer.mesh_scene() {
            let nodes = 0..scene.nodes.len();
            let hidden: Vec<usize> = nodes.filter(|&n| !scene.nodes[n].visible).collect();
            let show = form.button("Show all nodes").enabled(!hidden.is_empty());
            let why_not = if hidden.is_empty() {
                "No node is hidden."
            } else {
                ""
            };
            if show.hint(why_not).clicked() {
                Self::set_nodes_visible(ctx, index, "Show All Nodes", hidden, true);
            }
        } else {
            Self::sh_menu(form, ctx, index);
        }
        form.separator();
        let last = doc.layers().iter().filter(|l| !l.removed).count() <= 1;
        let why_not = if last {
            "The last layer can't be deleted."
        } else {
            ""
        };
        if (form.button("Delete").enabled(!last).hint(why_not)).clicked() {
            ctx.edit("Delete Layer", Edit::RemoveLayer { layer: index });
        }
    }

    /// Makes the layer active and selects its contents.
    fn select_layer(ctx: &mut EditorContext<'_>, layer: usize) {
        // The selection lies in the active layer.
        ctx.set_active_layer(layer);
        let mode = SelectionMode::Set;
        // A layer holds splats or faces; the other edit changes nothing.
        let splats = Edit::Select {
            splats: Splats::Layer(layer),
            mode,
        };
        let faces = Edit::SelectFaces {
            faces: Faces::Layer(layer),
            mode,
        };
        ctx.edit("Select Layer", Edit::Batch(vec![splats, faces]));
    }

    /// "Merge into" with the layers `index` can be merged into.
    fn merge_menu(form: &mut Form, ctx: &mut EditorContext<'_>, index: usize) {
        let targets = Self::merge_targets(ctx, index);
        let any = !targets.is_empty();
        let menu = form.submenu("Merge into", |form| {
            for target in targets {
                form.scope(target, |form| {
                    let into = form.button(&ctx.document().layers()[target].name).hint(
                        "Move this layer's content into that layer, keeping its look \
                         (transform and color are baked in)",
                    );
                    if into.clicked() {
                        Self::merge(ctx, index, target);
                    }
                });
            }
        });
        menu.enabled(any).hint(match any {
            true => "",
            false => "No other layer of the same kind (splats or meshes).",
        });
    }

    fn merge(ctx: &mut EditorContext<'_>, src: usize, dst: usize) {
        ctx.edit("Merge Layers", Edit::MergeLayer { src, dst });
    }

    /// The highest SH band the document stores, for every splat.
    fn stored_band(ctx: &EditorContext<'_>) -> u8 {
        let per = ctx.document().splats().sh_rest_count() / 3;
        (0..=sh_bands::MAX_BAND)
            .rev()
            .find(|&b| sh_bands::coefficients(b) <= per)
            .unwrap_or(0)
    }

    /// The SH bands splat layer `index` uses, once counted.
    fn layer_bands(ctx: &EditorContext<'_>, index: usize) -> Option<BandCounts> {
        ctx.sh_usage()?.layer(index)
    }

    /// "Reduce SH": clear the layer's view-dependent color above a band.
    fn sh_menu(form: &mut Form, ctx: &mut EditorContext<'_>, index: usize) {
        let stored = Self::stored_band(ctx);
        let uses = match Self::layer_bands(ctx, index) {
            Some(bands) => format!("This layer uses SH {}", bands.highest()),
            None => "This layer's SH bands are still being counted".to_owned(),
        };
        let menu = form.submenu("Reduce SH", |form| {
            for keep in (0..stored).rev() {
                let label = match keep {
                    0 => "Keep SH 0 (no view-dependent color)".to_owned(),
                    k => format!("Keep up to SH {k}"),
                };
                if form.button(label).clicked() {
                    let name = format!("Reduce Layer to SH {keep}");
                    ctx.edit(name, Edit::ReduceSh { layer: index, keep });
                }
            }
        });
        menu.enabled(stored > 0).hint(match stored {
            0 => "The scene has no view-dependent color (SH 0).".to_owned(),
            _ => format!(
                "{uses}; the scene stores SH {stored} for every splat. Clearing the higher \
                 bands (view-dependent color) of the layers that use them lets the scene \
                 store fewer: less memory and smaller files."
            ),
        });
    }
}

impl Panel for LayersPanel {
    fn about(&self) -> PanelAbout<'_> {
        PanelAbout {
            kind: PanelKind::Outliner,
            icon: icons::STACK,
            description: "The scene's splat and mesh layers and the meshes' nodes: visibility, \
                          order, merging, SH bands.",
            help: "Lists the scene's layers and what belongs to them: mesh nodes, crop \
                  volumes, measurements, saved views and camera paths. Show, hide, rename, \
                  reorder and merge layers here, or reduce how much a splat layer's color \
                  depends on the view (its SH bands).",
            keywords: &[
                "visibility",
                "hide",
                "merge",
                "rename",
                "spherical harmonics",
                "sh",
                "outliner",
                "nodes",
                "tree",
            ],
            ..PanelAbout::new("layers", "Layers")
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, ctx: &mut EditorContext<'_>) {
        form::show(ui, |form| {
            self.list(form, ctx);
            form.footer(|form| {
                form.separator();
                form.scope("header", |form| self.header(form, ctx));
            });
        });
        self.shown = Some(ctx.active_object());
    }
}

/// A header's first line: `name`, and at the right ⋯ with the commands `menu`
/// writes, which `commands` names. Returns whether it was double-clicked, which
/// `renames` says does something.
fn title_line(
    form: &mut Form,
    name: &str,
    renames: bool,
    commands: &str,
    menu: impl FnOnce(&mut Form),
) -> bool {
    let mut twice = false;
    form.row(|form| {
        let hint = if renames {
            "Double-click to rename."
        } else {
            ""
        };
        twice = form.title(name).hint(hint).double_clicked();
        form.at_end(|form| {
            form.menu_button(icons::DOTS_THREE, menu).hint(commands);
        });
    });
    twice
}

/// `count` triangles, as text.
pub(crate) fn triangles(count: usize) -> String {
    match count {
        1 => "1 triangle".to_owned(),
        n => format!("{} triangles", widgets::format_count(n)),
    }
}

/// Every face of node `node` of layer `layer` and the nodes under it that
/// can be selected (shown), as selection hits.
fn node_faces(doc: &gw_core::Document, layer: usize, node: usize) -> FaceHits {
    let Some(scene) = doc.layers()[layer].mesh_scene() else {
        return FaceHits::new();
    };
    let mut under = vec![false; scene.nodes.len()];
    let mut stack = vec![node];
    while let Some(n) = stack.pop() {
        under[n] = true;
        stack.extend(scene.children(Some(n)));
    }
    doc.placed_primitives()
        .into_iter()
        .filter(|p| p.key.layer == layer && under[p.key.node])
        .map(|p| (p.key, vec![!0; p.primitive.triangle_count().div_ceil(32)]))
        .collect()
}
