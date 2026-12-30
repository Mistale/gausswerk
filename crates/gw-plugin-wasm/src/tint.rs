//! The faces and splats a plugin marks (`app-control.show-face-tint`,
//! `show-splat-tint`). A native plugin tints them at each frame
//! ([`EditorContext::tint_faces`], [`EditorContext::tint_splats`]); the host
//! does that in the place of a sandboxed one, which is only called when
//! something happens.

use std::cell::RefCell;
use std::sync::Arc;

use gw_plugin_api::gw_core::{Document, TintLook, TintPattern};
use gw_plugin_api::{EditorContext, FaceTint, SplatTint};

use crate::answer::Caller;
use crate::bindings::gausswerk::plugin::types::HostTintLook;
use crate::edit::checks::{color_from, unit};
use crate::engine::{self, HostResult, Resource};
use crate::host::State;
use crate::registry::named;
use crate::{Action, Instance};

/// How many marks on splats a plugin has at most: the looks a frame shows
/// ([`EditorContext::tint_splats`]) are for all plugins.
const MAX_SPLAT_TINTS: usize = 4;

/// The patterns by name (see `tint-look.set-pattern`).
pub(crate) fn patterns() -> [(&'static str, TintPattern); TintPattern::ALL.len()] {
    TintPattern::ALL.map(|pattern| (pattern.name(), pattern))
}

/// A plugin's tints, whichever of its calls asked for them.
#[derive(Default)]
pub(crate) struct Tints {
    /// The last of faces.
    faces: RefCell<Option<Kept<FaceTint>>>,
    /// Those of splats by the plugin's names for them, the one set longest
    /// ago first.
    splats: RefCell<Vec<(String, Kept<SplatTint>)>>,
}

struct Kept<T> {
    tint: Arc<T>,
    /// The id of the panel whose call asked for it, which it's shown
    /// with; none shows it until it's set again.
    panel: Option<String>,
    /// The document (its id) it's of.
    document: u64,
}

impl<T> Kept<T> {
    fn new(tint: T, from: Option<&Caller>, doc: &Document) -> Self {
        Self {
            tint: Arc::new(tint),
            panel: from.and_then(Caller::panel_id).map(str::to_owned),
            document: doc.id().0,
        }
    }

    fn is_of(&self, doc: &Document) -> bool {
        self.document == doc.id().0
    }

    /// Its tint, unless it's a panel's that isn't among those shown.
    fn shown(&self, panel_shown: impl Fn(&str) -> bool) -> Option<Arc<T>> {
        (self.panel.as_deref())
            .is_none_or(panel_shown)
            .then(|| Arc::clone(&self.tint))
    }
}

impl Instance {
    /// Takes the tints out of `actions`, asked for by a call of `from`'s, or
    /// by a job.
    pub(crate) fn keep_tints(
        &self,
        from: Option<&Caller>,
        doc: &Document,
        actions: &mut Vec<Action>,
    ) {
        actions.retain_mut(|action| {
            match action {
                Action::SetFaceTint(asked) => {
                    let kept = asked.take().map(|tint| Kept::new(tint, from, doc));
                    *self.tints.faces.borrow_mut() = kept;
                }
                Action::SetSplatTint(name, asked) => {
                    let mut splats = self.tints.splats.borrow_mut();
                    splats.retain(|(of, _)| of != name);
                    if let Some(tint) = asked.take() {
                        if splats.len() == MAX_SPLAT_TINTS {
                            splats.remove(0);
                        }
                        splats.push((std::mem::take(name), Kept::new(tint, from, doc)));
                    }
                }
                _ => return true,
            }
            false
        });
    }
}

impl Tints {
    /// Tints the faces and splats for this frame, but for the panels' that
    /// aren't among those shown. Those of another document are dropped.
    pub(crate) fn show(&self, ctx: &mut EditorContext<'_>, panel_shown: impl Fn(&str) -> bool) {
        let doc = ctx.document();
        let mut faces = self.faces.borrow_mut();
        faces.take_if(|kept| !kept.is_of(doc));
        let mut splats = self.splats.borrow_mut();
        splats.retain(|(_, kept)| kept.is_of(doc));
        if let Some(tint) = faces.as_ref().and_then(|kept| kept.shown(&panel_shown)) {
            ctx.tint_faces(tint);
        }
        for (_, kept) in &*splats {
            if let Some(tint) = kept.shown(&panel_shown) {
                ctx.tint_splats(tint);
            }
        }
    }
}

/// The host's side of a `tint-look` handle: the look as it's set so far.
#[expect(unreachable_pub, reason = "`bindgen!` re-exports it with `pub use`")]
pub struct LookDraft {
    /// As given: a constructor can't refuse it, so [`Self::look`] does.
    color: (f32, f32, f32),
    fill: Option<f32>,
    pattern: Option<TintPattern>,
}

impl LookDraft {
    pub(crate) fn look(&self) -> Result<TintLook, String> {
        let color = color_from(self.color)?;
        let mut look = match self.pattern {
            Some(pattern) => TintLook::patterned(color, pattern),
            None => TintLook::new(color),
        };
        look.fill = self.fill.unwrap_or(look.fill);
        Ok(look)
    }
}

impl HostTintLook for State {
    fn new(&mut self, color: (f32, f32, f32)) -> engine::Result<Resource<LookDraft>> {
        let draft = LookDraft {
            color,
            fill: None,
            pattern: None,
        };
        Ok(self.table.push(draft)?)
    }

    fn set_fill(&mut self, look: Resource<LookDraft>, fill: f32) -> HostResult {
        let look = self.table.get_mut(&look)?;
        Ok(unit("fill", fill).map(|fill| look.fill = Some(fill)))
    }

    fn set_pattern(&mut self, look: Resource<LookDraft>, pattern: Option<String>) -> HostResult {
        let look = self.table.get_mut(&look)?;
        let Some(name) = pattern else {
            look.pattern = None;
            return Ok(Ok(()));
        };
        Ok(named(&patterns(), &name)
            .ok_or_else(|| format!("no pattern `{name}`"))
            .map(|pattern| look.pattern = Some(pattern)))
    }

    fn drop(&mut self, look: Resource<LookDraft>) -> engine::Result<()> {
        self.table.delete(look)?;
        Ok(())
    }
}
