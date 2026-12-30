//! The Separate tool: strokes on an object and on its surroundings, and
//! the split between them ([`crate::separate`]) as the selection.
//!
//! Each split the strokes make is one selection edit, so the selection
//! shows it and undo steps back through it: undoing a split also drops the
//! strokes it was the first to take in, and redo brings them back, as long
//! as nothing else was edited in between (then the strokes stay and undo is
//! the document's).
//!
//! Strokes go on while a split runs: the next split takes in all those
//! made meanwhile, adding them to the last one's ([`Split`]) rather than
//! splitting the scene over.

use std::sync::Arc;

use gw_plugin_api::egui::{self, Color32, Key, Stroke};
use gw_plugin_api::glam::Vec4;
use gw_plugin_api::gw_core::mesh::Id;
use gw_plugin_api::gw_core::paint::PaintPreview;
use gw_plugin_api::gw_core::{
    DepthLimit, Document, Edit, Named, SelectionMode, SelectionShape, Splats, TintLook, TintPattern,
};
use gw_plugin_api::serde::{Deserialize, Serialize};
use gw_plugin_api::{
    EditorContext, JobHandle, JobOutput, Role, SelectionStep, SplatTint, StrokeResult, StrokeUse,
    Tool, ToolAbout, ToolContext, ToolKey, ViewInfo, icons, serde_json,
};
use gw_plugin_kit::Slot;
use gw_plugin_kit::form::{self, Form};
use gw_plugin_kit::widgets::{format_count, from_color32};

use crate::graph::{Graph, Touching};
use crate::separate::{self, Cues, Side, Split};

const OBJECT: Color32 = Color32::from_rgb(60, 200, 90);
const SURROUNDINGS: Color32 = Color32::from_rgb(230, 70, 60);

/// The color `side`'s strokes are shown in.
fn color_of(side: Side) -> Color32 {
    match side {
        Side::Object => OBJECT,
        Side::Surroundings => SURROUNDINGS,
    }
}

/// How the splats `side`'s strokes painted are marked, while a stroke goes
/// on and after: striped, as a flat color of the user's choice is a selection,
/// the split's too. The sides' stripes lean opposite ways, as red and green
/// look alike to some.
fn look_of(side: Side) -> TintLook {
    let stripes = match side {
        Side::Object => TintPattern::RisingStripes,
        Side::Surroundings => TintPattern::FallingStripes,
    };
    TintLook::patterned(from_color32(color_of(side)), stripes)
}

/// One stroke: the splats it painted (those seen under it), which the split
/// starts from.
struct Painted {
    side: Side,
    /// Where it was painted from ([`separate::Stroke::eye`]).
    eye: Vec4,
    splats: Arc<[u32]>,
    /// All of them, marked for the side.
    tint: Arc<SplatTint>,
}

/// A split made through the undo history: the strokes it took in, and the
/// document's revision once it was made.
#[derive(Clone, Copy)]
struct Applied {
    strokes: usize,
    revision: u64,
}

/// What undo took back, for redo: strokes, and, if they had been split, the
/// revision undo left (redo then remakes the split itself).
struct Undone {
    strokes: Vec<Painted>,
    split: Option<u64>,
}

/// A job splitting: the strokes it takes in and the revision before it.
struct Splitting {
    handle: JobHandle,
    strokes: usize,
    revision: u64,
}

pub(crate) struct SeparateTool {
    /// Brush radius in points.
    pub radius: f32,
    pub cues: Cues,
    graph: Slot<Arc<Graph>>,
    /// The last split, to add strokes to. A job splitting has it.
    kept: Slot<Split>,
    strokes: Vec<Painted>,
    applied: Vec<Applied>,
    undone: Vec<Undone>,
    /// The stroke being painted: its side and last position (viewport
    /// pixels), and its side and eye while its hits are read back.
    painting: Option<(Side, [f32; 2])>,
    reading: Option<(Side, Vec4)>,
    splitting: Option<Splitting>,
    /// Strokes or settings changed since the last split.
    stale: bool,
    /// A cue is being dragged: split once it's let go.
    dragging: bool,
    /// An undo or redo was passed on to the document: note the revision it
    /// leaves.
    awaiting: Option<Awaiting>,
    /// The document the strokes are on, and its revision last frame.
    doc: Option<Id>,
    revision: u64,
}

#[derive(Clone, Copy)]
enum Awaiting {
    Undo,
    Redo { strokes: usize },
}

impl SeparateTool {
    pub(crate) fn new(graph: Slot<Arc<Graph>>) -> Self {
        Self {
            radius: 20.0,
            cues: Cues::default(),
            graph,
            kept: Slot::default(),
            strokes: Vec::new(),
            applied: Vec::new(),
            undone: Vec::new(),
            painting: None,
            reading: None,
            splitting: None,
            stale: false,
            dragging: false,
            awaiting: None,
            doc: None,
            revision: 0,
        }
    }

    fn has(&self, side: Side) -> bool {
        self.strokes.iter().any(|s| s.side == side)
    }

    /// Drops the strokes and what's kept to undo them.
    fn clear(&mut self) {
        self.strokes.clear();
        self.applied.clear();
        self.undone.clear();
        self.stale = false;
    }

    /// The strokes the last split took in.
    fn split_strokes(&self) -> usize {
        self.applied.last().map_or(0, |a| a.strokes)
    }

    /// Splits in a background job, whose edit selects the object's side.
    fn start_split(&mut self, ctx: &mut EditorContext<'_>) {
        let doc = ctx.document().snapshot();
        let strokes: Vec<separate::Stroke> = self
            .strokes
            .iter()
            .map(|s| separate::Stroke {
                side: s.side,
                eye: s.eye,
                splats: Arc::clone(&s.splats),
            })
            .collect();
        let cues = self.cues;
        let cached = self.graph.with(|g| g.cloned());
        // Taken here and put back by the hand-back, both on this thread:
        // the job never locks the slots.
        let kept = self.kept.take();
        let slots = (self.graph.clone(), self.kept.clone());
        let handle = ctx.run_job("Separate", move |progress| {
            let graph = Graph::for_doc(&doc, Touching::default(), cached, progress.span(0.0, 0.4))?;
            let mut split = match kept.filter(|s| s.is_on(&graph)) {
                Some(split) => split,
                None => Split::new(&doc, Arc::clone(&graph), progress.span(0.4, 0.6))?,
            };
            split.take_in(&strokes, &cues, progress.span(0.6, 1.0))?;
            let object = split.object();
            let count: usize = object.iter().map(|w| w.count_ones() as usize).sum();
            let splats = Splats::mask_within(object, doc.len());
            let edit = Edit::Select {
                splats,
                mode: SelectionMode::Set,
            };
            Ok(JobOutput {
                message: format!("{} splats on the object's side.", format_count(count)),
                ..JobOutput::edit("Separate", edit)
            }
            .hand_back(move || {
                slots.0.put(graph);
                slots.1.put(split);
            }))
        });
        self.splitting = Some(Splitting {
            handle,
            strokes: self.strokes.len(),
            revision: ctx.document().revision(),
        });
        self.stale = false;
    }

    /// Follows the document: another one drops the strokes; a split, or an
    /// undo or redo passed on, is noted once it's made; any other edit
    /// leaves the undo history to the document.
    fn follow(&mut self, doc: &Document) {
        if self.doc != Some(doc.id()) {
            self.clear();
            self.doc = Some(doc.id());
            self.revision = doc.revision();
        }
        let mut ours = false;
        if let Some(splitting) = &self.splitting
            && !splitting.handle.is_running()
        {
            // A split that changed nothing (or failed) adds no undo step.
            if doc.revision() != splitting.revision {
                self.applied.push(Applied {
                    strokes: splitting.strokes,
                    revision: doc.revision(),
                });
                ours = true;
            }
            self.splitting = None;
        }
        match self.awaiting.take() {
            // The document is as the split before was, if there was one.
            Some(Awaiting::Undo) => {
                if let Some(applied) = self.applied.last_mut() {
                    applied.revision = doc.revision();
                }
                if let Some(undone) = self.undone.last_mut() {
                    undone.split = Some(doc.revision());
                }
                ours = true;
            }
            Some(Awaiting::Redo { strokes }) => {
                self.applied.push(Applied {
                    strokes,
                    revision: doc.revision(),
                });
                ours = true;
            }
            None => {}
        }
        if !ours && self.splitting.is_none() && doc.revision() != self.revision {
            self.applied.clear();
            self.undone.clear();
        }
        self.revision = doc.revision();
    }

    fn cue(&mut self, form: &mut Form, label: &str, tip: &str, get: fn(&mut Cues) -> &mut f32) {
        let slider = form.slider(label, get(&mut self.cues), 0.0..=5.0).hint(tip);
        self.dragging |= slider.dragging();
        self.stale |= slider.changed();
    }

    fn options(&mut self, form: &mut Form) {
        form.number_within("Radius", &mut self.radius, 2.0..=300.0)
            .hint("In screen points. [ and ] change it.");
        let count = |side| self.strokes.iter().filter(|s| s.side == side).count();
        form.swatch(&count(Side::Object).to_string(), from_color32(OBJECT))
            .hint("Strokes on the object.");
        let surroundings = count(Side::Surroundings).to_string();
        form.swatch(&surroundings, from_color32(SURROUNDINGS))
            .hint("Strokes on its surroundings.");
        let clear = form
            .button("Clear")
            .hint("Drops the strokes (Escape); the selection stays.")
            .enabled(!self.strokes.is_empty());
        if clear.clicked() {
            self.clear();
        }
        form.more_options(|form| {
            form.text("Edges by")
                .hint("What counts as an edge between the object and its surroundings.");
            self.cue(form, "Color", "Hue and colorfulness.", |c| &mut c.color);
            self.cue(
                form,
                "Lightness",
                "Shadows and gaps differ mostly in this, so it counts less by default.",
                |c| &mut c.lightness,
            );
            self.cue(
                form,
                "Orientation",
                "The angle between the surfaces on either side.",
                |c| &mut c.orientation,
            );
            self.cue(
                form,
                "Creases",
                "How sharply the surface bends, as where an object stands on a floor.",
                |c| &mut c.crease,
            );
            self.cue(form, "Size", "How much the splats' sizes differ.", |c| {
                &mut c.size
            });
            self.cue(
                form,
                "Opacity",
                "How much the splats' opacities differ.",
                |c| &mut c.opacity,
            );
            if form.button("Reset").clicked() {
                self.cues = Cues::default();
                self.stale = true;
            }
        });
    }
}

/// The eye of `view`, as [`separate::Stroke::eye`] has it.
fn eye_of(view: &ViewInfo) -> Vec4 {
    let to_scene = view.view.inverse();
    // Only a perspective projection's w depends on the depth.
    if view.proj.w_axis.w == 0.0 {
        to_scene.w_axis
    } else {
        // The view looks down its -Z.
        to_scene.z_axis
    }
}

/// Settings kept between sessions.
#[derive(Serialize, Deserialize)]
#[serde(crate = "gw_plugin_api::serde", default)]
struct Settings {
    radius: f32,
    cues: Cues,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            radius: 20.0,
            cues: Cues::default(),
        }
    }
}

impl Tool for SeparateTool {
    fn about(&self) -> ToolAbout<'_> {
        ToolAbout {
            icon: icons::SELECTION_FOREGROUND,
            role: Role::Select,
            description: "Selects an object apart from what it rests on: paint a stroke on it and one \
                          on its surroundings.",
            help: "Selects an object apart from what it rests on, such as a chair on its \
                  floor. Paint a stroke on the object, then one on its surroundings with \
                  Ctrl held. More strokes correct what was missed or taken wrongly.",
            keywords: &[
                "segment",
                "isolate",
                "object",
                "cut out",
                "floor",
                "foreground",
            ],
            order: 40,
            ..ToolAbout::new("separate", "Separate")
        }
    }

    fn instructions(&self) -> Option<String> {
        let next = if !self.has(Side::Object) {
            "First mark the object"
        } else if !self.has(Side::Surroundings) {
            "Now mark its surroundings"
        } else {
            "Mark what's missed or taken wrongly"
        };
        Some(format!(
            "{next} · Drag: mark the object · Ctrl+drag: mark its surroundings"
        ))
    }

    fn keys(&self) -> Vec<ToolKey> {
        vec![
            ToolKey::new(Key::OpenBracket, "radius").or(Key::CloseBracket),
            ToolKey::undo("last stroke"),
            ToolKey::new(Key::Escape, "drop the strokes"),
        ]
    }

    fn save_settings(&self) -> Option<String> {
        let settings = Settings {
            radius: self.radius,
            cues: self.cues,
        };
        serde_json::to_string(&settings).ok()
    }

    fn load_settings(&mut self, saved: &str) {
        if let Ok(settings) = serde_json::from_str::<Settings>(saved) {
            if settings.radius.is_finite() && settings.radius > 0.0 {
                self.radius = settings.radius;
            }
            self.cues = settings.cues;
        }
    }

    fn options_ui(&mut self, ui: &mut egui::Ui, _ctx: &mut EditorContext<'_>) {
        self.dragging = false;
        form::show(ui, |form| self.options(form));
    }

    fn update(&mut self, ctx: &mut ToolContext<'_>) {
        self.follow(ctx.document());
        let (pointer, primary_down, pressed, modifiers, smaller, larger) = ctx.ui().input(|i| {
            (
                i.pointer.latest_pos(),
                i.pointer.primary_down(),
                i.pointer.primary_pressed(),
                i.modifiers,
                i.key_pressed(Key::OpenBracket),
                i.key_pressed(Key::CloseBracket),
            )
        });
        if smaller {
            self.radius = (self.radius / 1.25).max(2.0);
        }
        if larger {
            self.radius = (self.radius * 1.25).min(300.0);
        }

        // What the strokes painted, and the brush.
        for stroke in &self.strokes {
            ctx.tint_splats(Arc::clone(&stroke.tint));
        }
        let side_now = |modifiers: egui::Modifiers| {
            if modifiers.command {
                Side::Surroundings
            } else {
                Side::Object
            }
        };
        if let Some(pos) =
            pointer.filter(|_| ctx.response().contains_pointer() || self.painting.is_some())
        {
            let side = self
                .painting
                .map_or_else(|| side_now(modifiers), |(s, _)| s);
            ctx.painter()
                .circle_stroke(pos, self.radius, Stroke::new(1.5, color_of(side)));
        }

        // Painting: a brush stroke whose hits come back to `receive`.
        let radius = ctx.points_to_px(self.radius);
        let step = |side, shape, begin, finish| SelectionStep {
            depth: DepthLimit::SURFACE,
            begin,
            finish,
            purpose: StrokeUse::Tool {
                preview: Some(PaintPreview::marked(look_of(side))),
                faces: false,
            },
            ..SelectionStep::new(shape)
        };
        // Painting only reads which splats are under the stroke, so it
        // goes on while this tool's split runs.
        if self.painting.is_none()
            && self.reading.is_none()
            && pressed
            && !modifiers.alt
            && ctx.response().hovered()
            && (ctx.can_edit() || self.splitting.is_some())
            && let Some(pos) = pointer
        {
            let p = ctx.to_viewport_px(pos);
            let side = side_now(modifiers);
            ctx.select(step(
                side,
                SelectionShape::Capsule { a: p, b: p, radius },
                true,
                false,
            ));
            self.painting = Some((side, p));
        } else if let Some((side, last)) = self.painting {
            let p = pointer.map_or(last, |pos| ctx.to_viewport_px(pos));
            let finish = !primary_down;
            if finish || p != last {
                let shape = SelectionShape::Capsule {
                    a: last,
                    b: p,
                    radius,
                };
                ctx.select(step(side, shape, false, finish));
            }
            if finish {
                self.painting = None;
                self.reading = Some((side, eye_of(&ctx.view())));
            } else {
                self.painting = Some((side, p));
            }
        }

        // Split again once both sides have strokes and nothing else runs,
        // nor a stroke is being painted (it's taken in with the others).
        if self.stale
            && !self.dragging
            && self.painting.is_none()
            && self.reading.is_none()
            && self.splitting.is_none()
            && self.has(Side::Object)
            && self.has(Side::Surroundings)
            && ctx.can_edit()
            && ctx.why_no_job().is_none()
        {
            self.start_split(ctx);
        }
    }

    fn receive(&mut self, result: StrokeResult<'_>, doc: &Document) -> Option<Named> {
        let StrokeResult::Hits { hits, .. } = result else {
            return None;
        };
        let (side, eye) = self.reading.take()?;
        let mut splats = Vec::new();
        for (w, &word) in hits.iter().enumerate() {
            let mut bits = word;
            while bits != 0 {
                let i = w * 32 + bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if i < doc.len() && doc.is_selectable(i) {
                    splats.push(i as u32);
                }
            }
        }
        if splats.is_empty() {
            return None;
        }
        let tint = SplatTint::new(Splats::Indices(splats.clone()), look_of(side));
        self.strokes.push(Painted {
            side,
            eye,
            splats: splats.into(),
            tint: Arc::new(tint),
        });
        self.undone.clear();
        self.stale = true;
        None
    }

    fn cancel(&mut self) -> bool {
        let had = !self.strokes.is_empty();
        self.clear();
        had
    }

    fn undo(&mut self) -> bool {
        // Strokes no split has taken in yet go one at a time, also those
        // made while one runs.
        let taken = self
            .splitting
            .as_ref()
            .map_or_else(|| self.split_strokes(), |s| s.strokes);
        if self.strokes.len() > taken {
            let stroke = self.strokes.pop().expect("checked above");
            self.undone.push(Undone {
                strokes: vec![stroke],
                split: None,
            });
            self.stale = self.strokes.len() > taken;
            return true;
        }
        if self.splitting.is_some() {
            // Wait for the split to land.
            return true;
        }
        // The last split, if it's the last edit: the document undoes it,
        // and its strokes go with it.
        if self
            .applied
            .last()
            .is_some_and(|a| a.revision == self.revision)
        {
            self.applied.pop();
            let keep = self.split_strokes();
            let strokes = self.strokes.split_off(keep);
            self.undone.push(Undone {
                strokes,
                split: None,
            });
            self.awaiting = Some(Awaiting::Undo);
        }
        false
    }

    fn redo(&mut self) -> bool {
        let Some(undone) = self.undone.last() else {
            return false;
        };
        match undone.split {
            // A stroke not split yet: put it back.
            None if self.awaiting.is_none() => {
                let undone = self.undone.pop().expect("checked above");
                self.strokes.extend(undone.strokes);
                self.stale = true;
                true
            }
            // A split, if undoing it was the last change: the document
            // makes it again.
            Some(revision) if revision == self.revision => {
                let undone = self.undone.pop().expect("checked above");
                self.strokes.extend(undone.strokes);
                self.awaiting = Some(Awaiting::Redo {
                    strokes: self.strokes.len(),
                });
                false
            }
            _ => false,
        }
    }

    fn deactivate(&mut self) {
        // Its features are as large as the graph; a split running puts it
        // back when it lands.
        self.kept.take();
        self.painting = None;
        self.reading = None;
        self.dragging = false;
    }
}
