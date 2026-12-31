# Editing the document

[← Plugin guide](../plugins.md) · Compiled-in plugins

A plugin reads the document, and asks for changes. Each is an undo step.

```rust
use gw_plugin_api::gw_core::{Edit, SelectionMode, Splats, StateChange};

ctx.set_active_layer(1); // the selection lies in the active layer
ctx.edit("Select Layer", Edit::Select { splats: Splats::Layer(1), mode: SelectionMode::Set });
ctx.edit("Hide", Edit::SetStates { splats: Splats::Selected, change: StateChange::Hide });
```

The name is what the history shows. An `Edit` is plain data that says what to change, and the app applies
it at the end of the frame.

## Reading

`ctx.document()` gives a `Document`:

- `splats()`: every splat, a `Column` for each kind of value. Index one, or go over it in `runs()`.
- `states()`: whether each is selected, hidden, locked or deleted.
- `layers()`: the layers.

## When editing is possible

Check `ctx.can_edit()` first. It's false while a job runs, a project is saved, or a command with handles
shows its preview.

Grey out your buttons with it, and give the reason from `why_no_edit()`, or `why_no_job()` for a job.

## Which splats?

`Splats` says what an edit touches:

| | |
|---|---|
| `Indices` | These ones |
| `Mask` | These ones, as a bit per splat |
| `Selected`, `Unselected`, `All` | Those of the **active layer** |
| `Layer(i)` | All of a layer |

`Faces` does the same for mesh faces.

**The selection lies in the active layer.** `Select` works there, and making another layer active clears
the selection first.

## The edits

Each is documented on `Edit`.

### Selection and states

| Edit | Does |
|---|---|
| `Select`, `SelectFaces` | Selects |
| `SetStates`, `SetFaceStates` | Hides, locks, deletes, and back |
| `SplitOffSplats`, `SplitOffFaces` | Moves them to a layer of their own |

Deleting only sets a flag. Deleted splats are dropped when the file is saved, which keeps undo cheap.

### Splats

| Edit | Does |
|---|---|
| `SetSplats` | Sets values, in a `SplatValues` built with `..Default::default()`. It skips hidden and locked splats |
| `RewriteSplats` | The same for all splats, for edits that make a layer over |
| `MergeSplats` | Merges groups of splats into one each |
| `MoveSelection` | Moves the selection |
| `Paint`, `PaintFaces` | Paints |
| `Deform` | Bends, by a lattice |
| `ApplyCrop` | Deletes what a crop cuts away |
| `ReduceSh` | Drops view-dependent color |

To move the selection with the user's soft selection, call `ctx.commit_transform` instead.

### Layers

| Edit | Does |
|---|---|
| `AddLayer` | Adds splats or a mesh. `LayerChange::settings_of` copies another layer's settings |
| `ChangeLayer` | Changes one thing: name, visibility, transform, color, crop and so on |
| `DuplicateLayer`, `RemoveLayer`, `MoveLayer`, `MergeLayer` | What they say |

### The scene

| Edit | Does |
|---|---|
| `MoveScene` | Levels or rescales it all: layers, measurements, views and paths |
| `SetUnits`, `SetUpAxis` | Sets its size and which way is up |
| `SetLighting`, `SetEnvironment` | Lights it |
| `AddMeasurement`, `ChangeMeasurement`, `RemoveMeasurement` | Measurements, in world space |
| `AddView`, `ChangeView`, `RemoveView` | Saved views |
| `AddPath`, `ChangePath`, `RemovePath` | Camera paths |
| `SetPluginData` | [Data of your own](toolbox.md#data-in-the-document) |

## Several as one undo step

`Batch` makes several edits as one. Each part sees what those before it left, and it fails as a whole.

```rust
ctx.edit("Cut", Edit::Batch(vec![/* parts, applied in order */]));
```

A layer that a batch adds is named by the index it gets: the number of layers before it.

## What if there's no edit for it?

You can't add a kind of edit, but these cover most things:

| You want to | Make |
|---|---|
| Work out new values for splats | `SetSplats` |
| Add splats to a layer | `AddLayer`, then `MergeLayer`, in a `Batch` |
| Change a mesh's geometry | A `Batch` that removes the layer and adds the new mesh, with `LayerChange::settings_of` the old one, then `MoveLayer` |
| Keep things of your own in the scene, such as pins | `SetPluginData`, drawn in `viewport_overlay` |

Anything else needs a new kind in `gw-core`, which sandboxed plugins should get as well. Open an issue.

## Replacing the last edit

As a slider moves, the same edit is made again with another value. To keep that one undo step:

```rust
ctx.replace_edit(self.key, named); // the key: a StepKey::new(), kept
```

The last edit made with that key is undone first, if it's still the last step. Take a new `StepKey` for the
next operation.

The document you read has the last edit in it, but the new one is made without it. So name only what was
there before.

## Edits worked out earlier

An edit names splats and layers by number, so it has to fit the document it's applied to. One made in the
same frame does.

If yours took a while, hand over the document it was made from as well:

```rust
ctx.edit_named(Named::new(name, edit, &earlier));
```

If an undo has changed things since, the app turns the edit away, rather than apply it to the wrong
splats.

## Good to know

- An edit that changes nothing adds no undo step.
- One that doesn't fit, such as for a layer that isn't there, does nothing, and the user is told.
- `gw_core::assert_edit_undoes(&mut doc, edit)` tests one.
