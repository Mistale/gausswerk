# Reading and editing the scene

[← Plugin guide](../plugins.md) · Sandboxed plugins

The app lends your plugin the document for one call. You read it, and ask for changes. The app makes
them **once the call returns**, each as an undo step.

Files named here are in `plugins/wasm-example/src`.

## Reading

**Splats are read in chunks**, by range: `positions`, `scales`, `opacities`, `colors`, `states` and
more.

```rust
for (start, count) in chunks(doc.splat_count()) {
    let opacities = doc.opacities(start, count); // as stored, before the sigmoid
    // ...
}
```

- `shown-opacities` and `shown-colors` are as the user sees them.
- `layer-of` says which layer each splat is in.
- `selectable` and `selected` are masks, a bit per splat. The SDK's `bits` goes through one, and
  `mask` makes one.

**The rest is read whole:** each `layer`, the `active-layer`, the `active-object`, `units-per-meter`
and which way is `up`.

**To fit something to the selection**, you needn't read it all: `sample-selection` gives some of its
points, with their colors and the splats' size (Add Beads, in `edits.rs`).

## Selecting

`selecting.select` takes a `splat-set`: indices, a mask, or a set the app works out, such as all of the
active layer or the selected ones.

**For a rule over every splat, use the GPU.** `select-by-filter` takes a few lines of WGSL, and is far
quicker than reading the splats. [Running a rule on the GPU](gpu.md#running-a-rule-on-the-gpu) shows
how to write one.

## Editing

The `editing` functions make the same edits a compiled-in plugin can (`edits.rs`):

| To change | Use |
|---|---|
| Which splats are hidden, locked or deleted | `change-states` |
| Splats' values | `set-splats`, `merge-splats`, `paint-splats` |
| Where the selection is | `move-selection`, `commit-transform` (with the user's soft selection), `deform` |
| Which layer splats are in | `split-off-splats`, to one of their own |
| Layers | `add-layer`, `duplicate-layer`, `move-layer`, `merge-layer`, `remove-layer` |
| A layer's settings | `set-layer-visible`, `set-layer-name`, `set-layer-transform`, `set-layer-setting` |
| A layer's crop | `set-layer-crop` (made with `make-crop-volume`), `apply-crop` |
| Its view-dependent color | `reduce-sh` |
| The scene | `move-scene`, `set-units`, `set-up-axis`, `set-setting` (its lighting) |
| Measurements | `add-measurement`, `change-measurement`, `remove-measurement` (made with `make-measurement`) |
| Data of your own | `set-plugin-data`, read back with `plugin-data` |

Settings go by name. The SDK's `names::setting` and `names::layer_setting` have them, so a misspelled
one doesn't build.

### Several edits as one undo step

Open a step with `editing.open-step`, and what you ask for goes in it:

```rust
let step = open_step("Scale to Meters")?;
// ... edits
drop(step); // or let the call return
```

`cancel` takes a step's edits back. See Scale to Meters, in `scene.rs`.

### Sliders: one step, made again

A slider that selects at each move shouldn't leave fifty undo steps. `replace-step`, with a number you
choose, replaces the last step with that number, if nothing else has changed since. Use another
number to start afresh.

The edits are made on the document as it was before that last step (`brightness.rs`).

### Previews

To show an edit before it's made, ask for it inside `open-preview`. The app shows it until the tool or
panel opens another preview, or makes an edit (`crop_box.rs`).

So a drag can be one function:

- **while it lasts** (`event.done` is false), ask for the edits in a preview;
- **once it's done**, ask for the same ones in a step.

A preview can show moves and bends of the selection, layers' settings and crops, and the lighting.
Any other edit fails in one. A preview closed without edits shows nothing.

**A filter can be previewed too:** a lone `select-by-filter` draws the splats as it would select them.
`replace-preview`, with your `replace-step`'s number, leaves the last result out. Nothing else can
change the scene while it shows, so use it only during a drag.

## New layers

- **Splats:** fill a `cloud-builder`, in chunks if there are many, and hand it to `add-layer`.
- **Meshes:** build them in a `mesh-builder`, and hand it to `add-mesh-layer`.

A `new-layer` says the layer's name and place and, if you like, its settings and crop. Add Pyramid, in
`mesh_layers.rs`, puts one where the camera looks.

## Meshes and their faces

**`layer.meshes`** gives a layer's meshes. `set-layer-node-visible` and `set-layer-node-transform` change
a node by its number there.

**A `face-set`** names faces: by bits for one primitive, or all, the selected, the unselected or a
layer's. The functions mirror those for splats (`faces.rs`):

| To | Use |
|---|---|
| Read what's true of each | `face-states` |
| Select | `selecting.select-faces` |
| Hide, lock or delete | `change-face-states` |
| Move to a new layer | `split-off-faces` |
| Paint | `paint-faces` |
| Mark in a color, without editing | `app-control.show-face-tint`, `clear-face-tint` |

A tool finds faces with a stroke (`stroke-step.with-faces`, then `stroke-hits.faces`) or a pick
(`surface-pick.face`, in `face_tool.rs`).

## Asking the app

`app-control` is for what isn't an edit (`scene.rs`, `looking.rs`):

| To | Use |
|---|---|
| Tell the user something | `status`, `notify`, `notify-with-details` |
| Color the splats, without editing | `show-splat-colors`, `clear-splat-colors` |
| Mark some splats, in a color or in stripes | `show-splat-tint`, `clear-splat-tint`, with a `tint-look` |
| Pick a tool, panel, layer or object | `set-tool`, `show-panel`, `set-active-layer`, `set-active-object` |
| Move the camera | `move-camera` |
| Read or change how the scene is shown | `view-setting`, `set-view-setting` |
| Read or change the options tools share | `shared-setting`, `set-shared-setting`, `set-local-axes` |
| Know where the camera looks | `focus`, for placing new things in view |
| Know what a transform would act on | `target`: its middle, its axes, what's selected |

`set-tool` and `show-panel` take the id of one of yours, or another plugin's id and the item's. The
built-in tools have constants: `names::tool::GAUSSWERK_SELECT_BOX_SELECT`.

## Hearing what happens

Export `events`, and `on-event` is called when a scene is opened or closed, an edit is made, undone,
redone or replaced, the scene is saved, or another tool is picked. `tidy.rs` uses it to keep faint
splats out of every selection.

You can start jobs, ask the GPU and ask the app there, but not open file dialogs or previews. **Keep
it short**, as it's called for each step of a dragged slider too.

What your edits do depends on the event:

| After | Your edits |
|---|---|
| `opened` | Are undo steps of their own |
| `edited` | Join the step they answer: they're undone with it, and told to nobody, so plugins can't answer each other forever |
| Anything else | Fail |

After `tool-changed`, `set-tool` fails too. All this goes for a job you start there as well, and for
its `answered`.

### Undo and your settings

An undo takes back the result, not the settings in your panel that made it. The built-in commands work
that way too. Read what's there now from the document, such as `selected-count`. `view` gets it again
after every change.

If the settings should go back as well, note them at each `edited`, and restore them at `undone` and
`redone`.
