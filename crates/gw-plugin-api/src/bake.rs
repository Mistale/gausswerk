//! Bakes: turning meshes into splats, refining splats against views, and
//! baking relit light into splat colors, as tools and panels ask for them.

use gw_core::SplatCloud;
use gw_core::primitive::SplatStyle;

use crate::{JobError, Progress, RefineRequest};

/// What [`crate::ToolAction::BakeMesh`] bakes, and how. Build it from
/// [`BakeRequest::new`] with the struct update syntax,
/// `BakeRequest { sun_size: 0.0, ..BakeRequest::new(layer, spacing) }`,
/// so that fields added later get their defaults. The light is the scene's, as
/// the viewport shows it, contact shadows included.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BakeRequest {
    /// Index of a mesh layer.
    pub layer: usize,
    /// Distance between splats (`gw_core::bake::place`).
    pub spacing: f32,
    /// Materials are lit at least this rough: degree-3 SH can't hold
    /// sharper highlights.
    pub min_roughness: f32,
    /// The sun's angular diameter in degrees, for soft shadow edges.
    pub sun_size: f32,
    pub style: SplatStyle,
}

/// What a plugin does with a bake's splats before they become a layer
/// ([`crate::EditorContext::bake_mesh_then`], [`crate::EditorContext::bake_mesh_with`]):
/// `then` runs in the background like a [`crate::Job`]'s work, reporting to its
/// own [`Progress`] (0 to 1, a part of the bake's), and returns the splats
/// to add. With a [`RefineRequest`], the app then trains those against
/// views of the mesh on the GPU. The Splats from Mesh plugin merges the
/// splats down to its budget, and refines them.
///
/// `#[non_exhaustive]`: build it with [`BakeFinish::new`], and
/// [`BakeFinish::refined`] for a refine.
#[non_exhaustive]
pub struct BakeFinish {
    pub then: BakeThen,
    /// Training the splats `then` returns against views of the mesh.
    pub refine: Option<RefineRequest>,
}

/// The work of a [`BakeFinish`].
pub type BakeThen =
    Box<dyn FnOnce(SplatCloud, &Progress) -> Result<SplatCloud, JobError> + Send + 'static>;

impl BakeFinish {
    /// `then`, and no refine.
    pub fn new(
        then: impl FnOnce(SplatCloud, &Progress) -> Result<SplatCloud, JobError> + Send + 'static,
    ) -> Self {
        Self {
            then: Box::new(then),
            refine: None,
        }
    }

    /// This, then `refine`.
    #[must_use]
    pub fn refined(self, refine: RefineRequest) -> Self {
        Self {
            refine: Some(refine),
            ..self
        }
    }
}

/// What [`crate::ToolAction::BakeLight`] bakes. Build it from
/// [`BakeLightRequest::new`] with the struct update syntax, so that fields
/// added later get their defaults.
#[derive(Clone, Debug, PartialEq)]
pub struct BakeLightRequest {
    /// Indices of shown, relit splat layers.
    pub layers: Vec<usize>,
}

impl BakeLightRequest {
    /// The light of splat layers `layers`, as relighting shows it now.
    pub fn new(layers: Vec<usize>) -> Self {
        Self { layers }
    }
}

impl BakeRequest {
    /// Mesh layer `layer` baked with splats `spacing` apart: materials at
    /// least half rough, the real sun's size (0.53°) and the default splat
    /// style.
    pub fn new(layer: usize, spacing: f32) -> Self {
        Self {
            layer,
            spacing,
            min_roughness: 0.5,
            sun_size: 0.53,
            style: SplatStyle::default(),
        }
    }
}
