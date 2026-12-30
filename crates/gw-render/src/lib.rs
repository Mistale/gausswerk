//! wgpu renderer: the splat pipeline and GPU depth sort, meshes and lighting
//! (`scene`), relighting and views from other cameras.
//!
//! The renderer knows nothing about egui: from its paint callback, the app
//! calls [`SplatRenderer::prepare`] and [`SplatRenderer::paint`] into a
//! [`ViewportTarget`], which it then draws onto the window.

mod attributes;
pub mod camera;
mod filter;
#[cfg(all(test, windows))]
mod fxc_tests;
pub mod grid;
mod pick;
mod placement;
pub mod relight;
pub mod sample;
pub mod scene;
mod selection;
pub mod splat;
mod target;
mod values;
pub mod views;

/// Re-exported so dependents use exactly the wgpu version this crate was built against.
pub use wgpu;

pub use self::camera::{OrbitCamera, Projection, UpAxis};
pub use self::grid::{GridFrame, GridRenderer};
pub use self::placement::LayerParams;
pub use self::relight::Relight;
pub use self::scene::{
    Background, ContactShadows, FaceHighlight, FaceIdDraw, FaceSubset, HighlightFaces,
    HighlightLook, Lighting, MeshDraw, SceneFrame, SceneRenderer, Sun, ToneMapping,
};
pub use self::selection::{Falloff, SelectionRequest};
pub use self::splat::{
    DEFAULT_SELECTION_COLOR, FrameParams, FrameTints, GpuSplats, MAX_TINTS, SplatRenderer,
    UploadError,
};
pub use self::target::{ViewportDraw, ViewportTarget};
