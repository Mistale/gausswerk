//! The command/undo system. Every edit is made into [`Command`]s, which keep
//! what undo needs, so every tool and plugin gets undo and redo for free.
//! Plugins ask for edits as data ([`Edit`](crate::Edit)), which
//! [`History::apply`] makes into commands.

use crate::{Batch, Document, Edit, EditError, Named};

/// A reversible edit of a [`Document`].
///
/// `apply` and `revert` take `&mut self` so a command can cache data it only
/// learns while applying (for example, which splats it actually changed).
pub(crate) trait Command {
    /// Short label for menus, e.g. "Undo Box Select".
    fn name(&self) -> &str;
    fn apply(&mut self, doc: &mut Document);
    fn revert(&mut self, doc: &mut Document);
}

/// A boxed command is a command too, so code that builds one of several
/// kinds (a `Box<dyn Command>`) can pass it on where any command goes.
/// `?Sized` lets `C` be `dyn Command` itself.
impl<C: Command + ?Sized> Command for Box<C> {
    fn name(&self) -> &str {
        (**self).name()
    }

    fn apply(&mut self, doc: &mut Document) {
        (**self).apply(doc);
    }

    fn revert(&mut self, doc: &mut Document) {
        (**self).revert(doc);
    }
}

/// Undo/redo stacks.
#[derive(Default)]
pub struct History {
    done: Vec<Step>,
    undone: Vec<Step>,
    /// The [`StepId`] the next new step gets.
    next: StepId,
    /// The undos and redos that shortened the layers or the splats, oldest
    /// first: an edit made before one may name what's at those indices
    /// now, which is something else (see [`Base`](crate::Base)).
    shrinks: Vec<Shrink>,
}

/// One undo step: a command, and the id it got when it was first applied.
struct Step {
    id: StepId,
    command: Box<dyn Command>,
}

impl Step {
    /// The step with `command`, just applied, as its last part.
    fn joined_by(self, command: Box<dyn Command>) -> Self {
        let name = self.command.name().to_owned();
        let commands = vec![self.command, command];
        Self {
            id: self.id,
            command: Box::new(Batch { name, commands }),
        }
    }
}

/// Which step of a [`History`] a step is: each new step gets the next one,
/// kept through undo and redo, never given to another step.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StepId(u64);

/// The document after a step that shortened its layers or splats.
struct Shrink {
    revision: u64,
    layers: usize,
    splats: usize,
}

impl History {
    /// Applies `command` and records it. Clears the redo stack.
    #[cfg(test)]
    pub(crate) fn execute(&mut self, doc: &mut Document, mut command: Box<dyn Command>) {
        let before = Lengths::of(doc);
        command.apply(doc);
        self.note_shrink(before, doc);
        self.push_new(command);
    }

    /// [`Self::apply`] for `edit`, made against `doc` as it is now: for
    /// tests, which edit as plugins and the app do.
    #[cfg(test)]
    pub(crate) fn edit(&mut self, doc: &mut Document, edit: Edit) -> Result<bool, EditError> {
        let named = Named::new("Edit", edit, doc);
        self.apply(doc, named)
    }

    /// Applies `named`'s edit, made against the document as it is now,
    /// and records it as one undo step named `named.name`, or as part of the
    /// last one ([`Named::joins`]). Clears the redo stack. `Ok(false)` if it
    /// changes nothing, or has no step to join: then nothing is recorded.
    ///
    /// Refuses it, leaving `doc` as it was, if it doesn't fit `doc` (a
    /// layer or splat that isn't there, a value out of range), was made for
    /// another document, or names a layer or splat an undo took away since
    /// it was made ([`Named::base`]).
    ///
    /// An edit that leaves another layer active (one it added, say) deselects
    /// what's selected outside it, in the same step: the selection lies in the
    /// active layer, and nothing could change it elsewhere.
    pub fn apply(&mut self, doc: &mut Document, named: Named) -> Result<bool, EditError> {
        let Named {
            name,
            edit,
            base,
            joins,
        } = named;
        if base.document != doc.id() {
            return Err(EditError::OtherDocument);
        }
        if joins && (self.done.is_empty() || !self.undone.is_empty()) {
            return Ok(false);
        }
        let (layer, splat) = edit.highest();
        let cut = self.shrinks.iter().filter(|s| s.revision > base.revision);
        if cut.into_iter().any(|s| {
            layer.is_some_and(|l| l >= s.layers) || splat.is_some_and(|i| i as usize >= s.splats)
        }) {
            return Err(EditError::Stale);
        }
        let before = Lengths::of(doc);
        let active = doc.active_layer();
        let Some(mut command) = crate::edit::apply(doc, &name, edit)? else {
            return Ok(false);
        };
        // After the whole edit, whose later parts may be about what was
        // selected (hiding it, say).
        if doc.active_layer() != active
            && let Some(deselect) = crate::edit::apply(doc, &name, Edit::keep_active_selection())?
        {
            let commands = vec![command, deselect];
            command = Box::new(Batch {
                name: name.clone(),
                commands,
            });
        }
        self.note_shrink(before, doc);
        if joins && let Some(step) = self.done.pop() {
            self.done.push(step.joined_by(command));
            return Ok(true);
        }
        // Named as asked, whatever its commands call themselves.
        let command = if command.name() == name {
            command
        } else {
            Box::new(Batch {
                name,
                commands: vec![command],
            })
        };
        self.push_new(command);
        Ok(true)
    }

    /// Records `command`, just applied, as a new step: the redo stack goes.
    fn push_new(&mut self, command: Box<dyn Command>) {
        self.done.push(Step {
            id: self.next,
            command,
        });
        self.next.0 += 1;
        self.undone.clear();
    }

    /// The step undo would revert next, if any.
    pub fn last_step(&self) -> Option<StepId> {
        self.done.last().map(|s| s.id)
    }

    /// Whether `step` is made and not undone.
    pub fn is_done(&self, step: StepId) -> bool {
        // Sorted: a new step gets a higher id than those it goes on top of,
        // and undo and redo keep the order.
        self.done.binary_search_by_key(&step, |s| s.id).is_ok()
    }

    /// The id the next new step will get: a step made from now on has it or
    /// a later one.
    pub fn next_step(&self) -> StepId {
        self.next
    }

    /// Reverts the most recent command. Returns `false` if there was none.
    pub fn undo(&mut self, doc: &mut Document) -> bool {
        let Some(mut step) = self.done.pop() else {
            return false;
        };
        let before = Lengths::of(doc);
        step.command.revert(doc);
        self.note_shrink(before, doc);
        self.undone.push(step);
        true
    }

    /// Re-applies the most recently undone command. Returns `false` if there was none.
    pub fn redo(&mut self, doc: &mut Document) -> bool {
        let Some(mut step) = self.undone.pop() else {
            return false;
        };
        let before = Lengths::of(doc);
        step.command.apply(doc);
        self.note_shrink(before, doc);
        self.done.push(step);
        true
    }

    fn note_shrink(&mut self, before: Lengths, doc: &Document) {
        let after = Lengths::of(doc);
        if after.layers < before.layers || after.splats < before.splats {
            self.shrinks.push(Shrink {
                revision: doc.revision(),
                layers: after.layers,
                splats: after.splats,
            });
        }
    }

    pub fn undo_name(&self) -> Option<&str> {
        self.done.last().map(|s| s.command.name())
    }

    pub fn redo_name(&self) -> Option<&str> {
        self.undone.last().map(|s| s.command.name())
    }

    /// Names of the applied commands, oldest first.
    pub fn done_names(&self) -> impl Iterator<Item = &str> {
        self.done.iter().map(|s| s.command.name())
    }

    /// Names of the undone commands, the next one to redo first.
    pub fn undone_names(&self) -> impl Iterator<Item = &str> {
        self.undone.iter().rev().map(|s| s.command.name())
    }

    pub fn clear(&mut self) {
        self.done.clear();
        self.undone.clear();
        self.shrinks.clear();
    }
}

/// How many layers and splats a document has.
#[derive(Clone, Copy)]
struct Lengths {
    layers: usize,
    splats: usize,
}

impl Lengths {
    fn of(doc: &Document) -> Self {
        Self {
            layers: doc.layers().len(),
            splats: doc.splats().len(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SplatCloud;
    use crate::plugin_data::{DataOwner, SetPluginData};

    /// Sets the document's value "k" to `v` as a step of its own.
    fn set(history: &mut History, doc: &mut Document, v: &str) {
        let set = SetPluginData::new("Set", doc, DataOwner::Document, "k", Some(v.to_owned()));
        history.execute(doc, Box::new(set.unwrap()));
    }

    /// The document's value "k".
    fn value(doc: &Document) -> Option<&str> {
        doc.plugin_data().get("k").map(String::as_str)
    }

    #[test]
    fn an_edit_that_joins_is_undone_and_redone_with_the_step_it_joined() {
        let mut doc = Document::new(SplatCloud::with_capacity(0, 0), "a");
        let mut history = History::default();
        let joining = |doc: &Document, v: &str| Named {
            joins: true,
            ..Named::new(
                "Answer",
                Edit::SetPluginData {
                    key: "k".into(),
                    layer: None,
                    value: Some(v.to_owned()),
                },
                doc,
            )
        };
        let alone = joining(&doc, "0");
        assert_eq!(history.apply(&mut doc, alone), Ok(false), "nothing to join");

        set(&mut history, &mut doc, "1");
        let step = history.last_step();
        for v in ["2", "3"] {
            let answer = joining(&doc, v);
            assert_eq!(history.apply(&mut doc, answer), Ok(true));
        }
        assert_eq!(value(&doc), Some("3"));
        assert_eq!(history.last_step(), step);
        assert_eq!(history.done_names().collect::<Vec<_>>(), ["Set"]);

        let late = joining(&doc, "4");
        assert!(history.undo(&mut doc));
        assert_eq!(value(&doc), None);
        assert_eq!(history.apply(&mut doc, late), Ok(false), "it was undone");
        assert!(history.redo(&mut doc), "the redo is still there");
        assert_eq!(value(&doc), Some("3"));
    }

    #[test]
    fn a_step_keeps_its_id_through_undo_and_redo_and_no_other_step_gets_it() {
        let mut doc = Document::new(SplatCloud::with_capacity(0, 0), "a");
        let mut history = History::default();
        assert_eq!(history.last_step(), None);
        let first = history.next_step();
        set(&mut history, &mut doc, "1");
        assert_eq!(history.last_step(), Some(first));
        let second = history.next_step();
        set(&mut history, &mut doc, "2");
        assert_eq!(history.last_step(), Some(second));
        assert_ne!(first, second);

        history.undo(&mut doc);
        assert_eq!(history.last_step(), Some(first));
        assert!(history.is_done(first) && !history.is_done(second));
        history.redo(&mut doc);
        assert_eq!(history.last_step(), Some(second));
        assert!(history.is_done(first) && history.is_done(second));

        // A step made after an undo is new, though it takes the undone one's
        // place.
        history.undo(&mut doc);
        let third = history.next_step();
        set(&mut history, &mut doc, "3");
        assert_eq!(history.last_step(), Some(third));
        assert!(third != second && third != first);
    }
}
