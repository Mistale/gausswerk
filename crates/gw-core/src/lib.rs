//! Core data model for Gausswerk. Deliberately free of any GPU or UI dependency.

// The document and what it holds.
pub mod camera_path;
pub mod capture;
mod cloud;
mod column;
pub mod crop;
mod dirty;
mod document;
pub mod environment;
pub mod layer;
pub mod lighting;
pub mod measure;
pub mod mesh;
pub mod plugin_data;
pub mod saved_view;
mod state;
mod up_axis;

// Changing it: edits as data, and the commands that make and undo them.
mod command;
mod edit;
pub mod lattice;
mod merge;
pub mod paint;
pub mod scene_setup;
mod set_splats;
pub mod sh_bands;
pub mod soft;
mod split_off;
mod tint;
mod tint_look;
pub mod transform;
mod undo_check;

// Selecting splats and faces.
pub mod attributes;
pub mod faces;
mod selection;

// Making splats, and what the renderer and jobs are handed.
pub mod bake;
pub mod primitive;
pub mod scene_geometry;
pub mod views;

// Maths, encodings and loops the rest builds on.
pub mod align;
pub mod bits;
pub mod bounds;
pub mod cells;
pub mod color;
pub mod kdtree;
mod morton;
pub mod parallel;
pub mod progress;
mod sh;

/// The maths this crate shares with sandboxed plugins (medians, planes,
/// covariances, ...).
pub use gw_maths as maths;
pub use gw_maths::{encoding, sampling};

pub use self::cloud::{Gaussian, SplatCloud, SplatsMut, apply_filter_3d, convert_sh_rest};
pub use self::column::{Column, ColumnMut, Iter, Rows, RowsMut};
pub(crate) use self::command::Command;
pub use self::command::{History, StepId};
pub use self::dirty::{Dirty, DirtyChunks};
pub use self::document::{
    AddedLayer, Document, DocumentParts, InvalidDocument, SelectionStats, Snapshot, SplatsEdit,
    StateCounts, Touch,
};
pub use self::edit::{
    Base, Edit, EditError, Faces, LayerChange, Motion, Named, NewLayer, Preview, Splats,
    StateChange,
};
pub(crate) use self::layer::{
    AddLayer, Batch, MergeLayer, RemoveLayer, SetLayer, SetLayerOrder, boxed,
};
pub use self::layer::{ColorAdjust, ContactShadowSettings, Layer, LayerContent};
pub(crate) use self::selection::SelectionChange;
pub use self::selection::{
    DepthLimit, PixelBounds, SelectionMode, SelectionShape, ShaderColors, ShaderFilter,
    ShaderValues, rasterize_polygon,
};
pub use self::set_splats::SplatValues;
pub use self::state::{SplatState, StateFlags};
pub use self::tint_look::{TintLook, TintPattern};
pub use self::transform::Trs;
pub use self::undo_check::assert_edit_undoes;
#[cfg(test)]
pub(crate) use self::undo_check::assert_undoes;
pub use self::up_axis::UpAxis;
