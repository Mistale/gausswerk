//! Edits as data: what plugins, jobs and the app ask to change in a
//! document, as plain values ([`Edit`]), applied with
//! [`History::apply`](crate::History::apply). Applying one makes the
//! commands that carry it out and keep what undo needs, against the
//! document as it is then: an edit says what to change, not how to put it
//! back, so it can be made on one revision of the document and applied on
//! a later one.
//!
//! Every value an edit holds is one that sandboxed plugins' WIT can carry
//! too (indices and value buffers, plain maths, enums that won't grow, and
//! types with a counterpart there that can grow), so that any edit a
//! compiled-in plugin makes is one a sandboxed plugin can ask for. The
//! app's conventions test lists each type with its counterpart.

mod apply;
mod change_states;
mod check;
mod highest;
mod layer_change;
mod lists;
mod members;
mod preview;
mod value;

use std::fmt;
use std::sync::Arc;

use glam::Mat4;

pub(crate) use self::apply::apply;
pub(crate) use self::check::ensure;
pub use self::layer_change::LayerChange;
pub use self::preview::{Motion, Preview};
use crate::camera_path::CameraPath;
use crate::environment::HdrImage;
use crate::faces::FaceHits;
use crate::lattice::Lattice;
use crate::lighting::LightingSettings;
use crate::measure::Measurement;
use crate::mesh::{Id, MeshScene};
use crate::paint::{FacePaint, Paint};
use crate::saved_view::SavedView;
use crate::scene_setup::SceneMove;
use crate::set_splats::SplatValues;
use crate::{Command, SelectionMode, Snapshot, SplatCloud, SplatState, StateFlags, UpAxis};

/// The command an edit makes: `None` if it changes nothing.
type Made = Result<Option<Box<dyn Command>>, EditError>;

/// A change to a document, as plain data. Each kind says what to change;
/// what it touches is worked out when it's applied, against the document
/// as it is then (see [`History::apply`](crate::History::apply)). Layers are
/// named by their index in [`Snapshot::layers`], splats by theirs in
/// [`Snapshot::splats`].
///
/// Unmarked (not `#[non_exhaustive]`): plugins build edits and the app takes
/// them apart, so its matches stay exhaustive. No kind carries a plugin's
/// own command: whatever is awkward to model would go through it, and each
/// use would be an edit sandboxed plugins can't make.
#[derive(Clone, Debug, PartialEq)]
pub enum Edit {
    /// Combines `splats` with the selection as `mode` says, in the active
    /// layer ([`Snapshot::active_layer`]): the selection lies in that layer
    /// only, so `splats` of other layers count as not named (with `Set`,
    /// what's selected elsewhere is deselected). Hidden and locked splats,
    /// and those of hidden layers, keep their selection:
    /// `Select { splats: All, mode: Set }` selects everything there is to
    /// select in the active layer, `mode: Subtract` nothing, and
    /// `Select { splats: Unselected, mode: Set }` inverts the selection.
    Select { splats: Splats, mode: SelectionMode },
    /// [`Edit::Select`] for mesh faces: also in the active layer only.
    SelectFaces { faces: Faces, mode: SelectionMode },
    /// Hides, locks or deletes the selectable splats among `splats` (and
    /// deselects them), or unhides or unlocks those that are hidden or
    /// locked. Deleted splats stay deleted. `Splats::All` and
    /// `Splats::Unselected` are the active layer's.
    SetStates { splats: Splats, change: StateChange },
    /// [`Edit::SetStates`] for mesh faces. Deleting faces takes them out of
    /// their layers' meshes.
    SetFaceStates { faces: Faces, change: StateChange },
    /// Moves the selectable faces among `faces` to a new mesh layer per
    /// layer that has some, named `"<name> part"`, with the same transform and
    /// settings, shown above the active layer.
    SplitOffFaces { faces: Faces },
    /// [`Edit::SplitOffFaces`] for splats: the new layers come without the
    /// crop, which their splats are all inside.
    SplitOffSplats { splats: Splats },
    /// Sets values of the selectable splats among `splats`: each list in
    /// `values` holds one per splat of `splats`, in that order (a splat
    /// named twice gets the later ones).
    SetSplats {
        splats: Vec<u32>,
        values: SplatValues,
    },
    /// [`Edit::SetSplats`] for every splat among `splats` that isn't
    /// deleted, whatever else its state: hidden, locked, cropped away or in
    /// a hidden layer. For edits that make whole layers over, such as baking
    /// their light, which splats shown later need too.
    RewriteSplats {
        splats: Vec<u32>,
        values: SplatValues,
    },
    /// Moves what's selected (splats and mesh faces) by the world-space
    /// transform `delta`, or the active layer if nothing is. With `soft`,
    /// what's within that distance of the selection moves too, less the
    /// farther it is (soft selection).
    MoveSelection { delta: Mat4, soft: Option<f32> },
    /// Adds a layer named `name` holding `content`, shown right above the
    /// active layer, which it becomes. `settings` are the parts set differently
    /// from [`Layer::new`](crate::Layer::new)'s. With `select`, its splats or
    /// faces come in selected; what's selected in other layers is deselected, as
    /// it is whenever an edit makes another layer active
    /// ([`History::apply`](crate::History::apply)). It gets the next index,
    /// [`Snapshot::layers`]' length.
    AddLayer {
        name: String,
        content: NewLayer,
        settings: Vec<LayerChange>,
        select: bool,
    },
    /// Adds a copy of a layer, every part of it included, named after it.
    DuplicateLayer { layer: usize },
    /// Removes a layer. It keeps its index (the layer is marked removed), so
    /// no other layer's changes.
    RemoveLayer { layer: usize },
    /// Moves `layer` right above (or below) `target` in the order layers are
    /// shown in.
    MoveLayer {
        layer: usize,
        target: usize,
        above: bool,
    },
    /// Moves layer `src`'s splats or meshes into `dst`, looking as before, and
    /// removes `src`. Both are splat layers or both mesh layers.
    MergeLayer { src: usize, dst: usize },
    /// Sets one part of a layer. A crop deselects the splats it newly cuts
    /// away, as hiding does.
    ChangeLayer { layer: usize, change: LayerChange },
    /// Moves the whole scene: every layer's transform, removed ones included,
    /// the measurements, the saved views and the camera paths.
    MoveScene { scene_move: SceneMove },
    /// Sets the scene's units per meter (`None`: unknown).
    SetUnits { per_meter: Option<f32> },
    /// Sets which world axis points up ([`Snapshot::up_axis`]). Nothing in
    /// the scene moves: the camera and what's measured by height follow.
    SetUpAxis { up: UpAxis },
    /// Keeps `measurement` in the document, after the others
    /// ([`Snapshot::measurements`]).
    AddMeasurement { measurement: Measurement },
    /// Replaces measurement `index`.
    ChangeMeasurement {
        index: usize,
        measurement: Measurement,
    },
    /// Removes measurement `index`; those after it move down one.
    RemoveMeasurement { index: usize },
    /// Keeps `view` in the document, after the others
    /// ([`Snapshot::views`]).
    AddView { view: SavedView },
    /// Replaces saved view `index`.
    ChangeView { index: usize, view: SavedView },
    /// Removes saved view `index`; those after it move down one.
    RemoveView { index: usize },
    /// Keeps `path` in the document, after the others
    /// ([`Snapshot::paths`]).
    AddPath { path: CameraPath },
    /// Replaces camera path `index` (a key added, moved or removed).
    ChangePath { index: usize, path: CameraPath },
    /// Removes camera path `index`; those after it move down one.
    RemovePath { index: usize },
    /// Sets the scene's lighting ([`Snapshot::lighting`]).
    SetLighting { lighting: LightingSettings },
    /// Sets the environment map the scene is lit with
    /// ([`Snapshot::environment`]; `None`: the default sky).
    SetEnvironment { environment: Option<Arc<HdrImage>> },
    /// Sets (or with `None`, removes) the value a plugin keeps under `key`,
    /// for the scene or for a layer.
    SetPluginData {
        key: String,
        layer: Option<usize>,
        value: Option<String>,
    },
    /// Paints splats, each by its weight (0 to 1) in `weights`: the colors are
    /// worked out from each splat's own as it's applied.
    Paint {
        splats: Vec<u32>,
        weights: Vec<f32>,
        paint: Paint,
    },
    /// Paints placed primitives' vertices, each by its weight: the colors are
    /// worked out from each vertex's own as it's applied. Only a `paint`
    /// that recolors changes faces.
    PaintFaces { faces: Vec<FacePaint>, paint: Paint },
    /// Merges groups of splats into one each: a group's first splat takes
    /// its row of `merged`, and the others are deleted. Group `g` is the
    /// next `sizes[g]` of `splats`, each splat with a weight (not negative)
    /// in `weights`. If `merged` has another number of higher SH coefficients
    /// than the document (none, say), each group's own are averaged by
    /// weight; without a 3D filter where the document has one, the merged
    /// splats get none (0).
    MergeSplats {
        splats: Vec<u32>,
        sizes: Vec<u32>,
        weights: Vec<f32>,
        merged: SplatCloud,
    },
    /// Bends the selected splats by a lattice moved from its rest shape.
    Deform { lattice: Lattice },
    /// Deletes the splats a layer's crop leaves out, or cuts its meshes along
    /// the crop, whatever is there when it's applied.
    ApplyCrop { layer: usize },
    /// Keeps the first `keep` SH bands (0 to 3) of a layer's splats.
    ReduceSh { layer: usize, keep: u8 },
    /// These edits as one undo step, applied in order: each sees the
    /// document the ones before it left. If one fails, none is made.
    Batch(Vec<Edit>),
}

/// Which splats an edit is about, worked out when it's applied.
#[derive(Clone, Debug, PartialEq)]
pub enum Splats {
    /// These, by index.
    Indices(Vec<u32>),
    /// Those whose bit is set, as GPU hits come back: bit `i % 32` of word
    /// `i / 32` for splat `i`. Words past the end count as unset.
    Mask(Vec<u32>),
    /// Every splat of the active layer ([`Snapshot::active_layer`]): the
    /// kinds that name splats by what they are across the scene (`All`,
    /// `Unselected`) are the active layer's, as commands work there
    /// (`docs/ux-grammar.md`). The others name splats wherever they are.
    All,
    Selected,
    /// The active layer's unselected splats.
    Unselected,
    /// Those of this layer.
    Layer(usize),
}

impl Splats {
    /// [`Splats::Mask`] of `words` without the bits of splats past `len`,
    /// for hits that may have been made for a document with more splats
    /// (an edit names only splats there are).
    pub fn mask_within(mut words: Vec<u32>, len: usize) -> Self {
        words.truncate(len.div_ceil(32));
        // The word the splats end in, if the mask doesn't end before it.
        if let (Some(last), rest @ 1..) = (words.get_mut(len / 32), len % 32) {
            *last &= (1 << rest) - 1;
        }
        Self::Mask(words)
    }
}

/// Which mesh faces an edit is about, worked out when it's applied.
#[derive(Clone, Debug, PartialEq)]
pub enum Faces {
    /// Triangles per placed primitive, as bitsets like
    /// [`FaceBits::words`](crate::faces::FaceBits::words).
    Hits(FaceHits),
    /// Every face of the active layer, as [`Splats::All`].
    All,
    Selected,
    /// The active layer's unselected faces.
    Unselected,
    /// Those of this layer.
    Layer(usize),
}

/// What [`Edit::SetStates`] and [`Edit::SetFaceStates`] do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StateChange {
    Delete,
    Hide,
    Unhide,
    Lock,
    Unlock,
}

impl StateChange {
    /// The splat flag it sets (`true`) or clears.
    fn splat_flag(self) -> (StateFlags, bool) {
        match self {
            Self::Delete => (SplatState::DELETED, true),
            Self::Hide => (SplatState::HIDDEN, true),
            Self::Unhide => (SplatState::HIDDEN, false),
            Self::Lock => (SplatState::LOCKED, true),
            Self::Unlock => (SplatState::LOCKED, false),
        }
    }
}

/// What a new layer holds ([`Edit::AddLayer`]).
#[derive(Clone, Debug, PartialEq)]
pub enum NewLayer {
    /// Splats in the new layer's own space, which starts as world space.
    /// They go in in Morton order of their positions, whatever order they
    /// have here, so they draw as fast as a file's
    /// ([`SplatCloud::morton_order`]): refer to them as the layer's, not by
    /// where they are in the cloud.
    Splats(SplatCloud),
    Mesh(MeshScene),
}

/// The document and revision an edit was made against. An edit names layers
/// and splats by index, and an undo can take away the last ones, so that
/// the next ones added get their indices: [`History::apply`](crate::History::apply)
/// refuses an edit that names one taken away after its base.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Base {
    pub document: Id,
    pub revision: u64,
}

impl Base {
    /// `doc` as it is now.
    pub fn of(doc: &Snapshot) -> Self {
        Self {
            document: doc.id(),
            revision: doc.revision(),
        }
    }
}

/// An edit with the name it has in the history ("Crop", "Paste") and the
/// document it was made against.
#[derive(Clone, Debug, PartialEq)]
pub struct Named {
    pub name: String,
    pub edit: Edit,
    pub base: Base,
    /// It's part of the last undo step, whose name that keeps, rather than
    /// one of its own: for an edit made in answer to the one before it,
    /// which is undone, redone and replaced with it. It isn't made if there's
    /// no step to join, or one to redo: what it answers was undone.
    pub joins: bool,
}

impl Named {
    /// `edit`, made against `doc` as it is now.
    pub fn new(name: impl Into<String>, edit: Edit, doc: &Snapshot) -> Self {
        Self {
            name: name.into(),
            edit,
            base: Base::of(doc),
            joins: false,
        }
    }
}

/// Why an edit couldn't be applied. Nothing of it is made then.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum EditError {
    /// It was made against another document.
    OtherDocument,
    /// It names a layer or splat that an undo took away after it was made
    /// (and that may since be another one).
    Stale,
    /// No such layer, or a removed one.
    NoLayer(usize),
    NoSplat(u32),
    NoNode {
        layer: usize,
        node: usize,
    },
    /// The layer holds splats, and the edit is for a mesh layer.
    NotMesh(usize),
    /// The layer is a mesh layer, and the edit is for splats.
    NotSplats(usize),
    /// A value out of range, or edits that don't go together.
    Invalid(&'static str),
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OtherDocument => write!(f, "it was made for another document"),
            Self::Stale => write!(f, "an undo took away what it changes"),
            Self::NoLayer(layer) => write!(f, "there's no layer {layer}"),
            Self::NoSplat(splat) => write!(f, "there's no splat {splat}"),
            Self::NoNode { layer, node } => write!(f, "layer {layer} has no node {node}"),
            Self::NotMesh(layer) => write!(f, "layer {layer} isn't a mesh layer"),
            Self::NotSplats(layer) => write!(f, "layer {layer} isn't a splat layer"),
            Self::Invalid(why) => write!(f, "{why}"),
        }
    }
}

impl std::error::Error for EditError {}

impl Edit {
    /// Clears the selection, splats and faces: a part of the edits that
    /// add or pick an object, which the selection would otherwise act on
    /// instead.
    pub fn deselect_all() -> Self {
        let mode = SelectionMode::Subtract;
        Self::Batch(vec![
            Self::Select {
                splats: Splats::All,
                mode,
            },
            Self::SelectFaces {
                faces: Faces::All,
                mode,
            },
        ])
    }

    /// Deselects what's selected outside the active layer: `Set` takes in
    /// that layer's part of what's selected only.
    pub(crate) fn keep_active_selection() -> Self {
        let mode = SelectionMode::Set;
        Self::Batch(vec![
            Self::Select {
                splats: Splats::Selected,
                mode,
            },
            Self::SelectFaces {
                faces: Faces::Selected,
                mode,
            },
        ])
    }
}

#[cfg(test)]
mod tests;
