# Tools

[← Plugin guide](../plugins.md) · Compiled-in plugins

A tool works in the viewport, and has the left mouse button while it's active. Read `probe_tool.rs`
beside this page.

## The basics

**`update`** is called every frame while the tool is active. Its `ToolContext` has what you need:

| Call | Gives |
|---|---|
| `response()` | The mouse over the viewport: clicks, drags, where it is |
| `view()` | The camera's matrices |
| `painter()` | Drawing flat over the viewport |
| `scene()` | [Drawing in the 3D scene](toolbox.md#drawing-in-the-scene) |
| `ui()` | The egui `Ui` |
| `to_viewport_px`, `points_to_px` | Positions and lengths in the viewport pixels a `SelectionShape` is in |

It's an `EditorContext` too, so `ctx.document()` and `ctx.edit(..)` work as [anywhere](context.md).

**`deactivate`** is called when another tool is picked. Drop what's half done there.

## Its place on the rail

Give it an `icon` and a `role`. The role is the group its button goes in: `Select`, `Transform`,
`CleanUp`, `Color`, `Measure`, `Create` or `Output`, or `More` for what fits none.

## Telling the user how it works

`instructions` and `keys` show at the viewport's lower right, a line for each gesture or key.

**Gestures** go in `instructions`, as `gesture: what it does`, joined by ` · `:

```text
Drag: select in a box · Click: select the splat seen there
```

Keep the gesture short, and start the rest with a verb. A part without `: ` says what state the tool is
in, such as "Next, point 2 on the reference".

**Keys** go in `keys`, every one the tool reads. They show in the Controls window too:

```rust
ToolKey::new(Key::Backspace, "remove the point")
ToolKey::undo("last point") // what Ctrl+Z does in it
```

## Options

`options_ui` draws the tool's options, in the bar beside the rail. Write them as [a form](forms.md).

`shared_options` says which of the options all tools share yours has: `SharedOptions::SELECTION` or
`::TRANSFORM`. `shows_selection` can turn off the selection's highlight, for a tool that shows colors.

## Habits every tool keeps

**Leave the camera alone.** Middle drag orbits, right drag flies, and Alt + left stands in for the
middle button, so start nothing on Alt + left. The kit's `SurfacePicker` and `gizmo::interact` take care
of this.

**Mind the bars over the viewport.** Draw what follows the pointer only while
`response().contains_pointer()`, or while a stroke that began in the view goes on.

**Escape undoes one layer at a time:**

1. With the button held, it cancels the drag: `cancel_drag`.
2. Otherwise it drops a pending edit: `cancel`.

It doesn't leave the tool, unless it's [a command with handles](#a-tool-that-ends-in-one-action).

**Read keys in `update`**, after the app's own shortcuts. If one must win over the app's, take it in
`claim_keys`, and mark it `claimed()` in `keys`.

**Shortcut letters are few.** Look for a free one in the Controls window (F1), or go without. Tools may
share one: Q goes through Box, Brush and Lasso Select.

## A tool that ends in one action

Some tools have an end: place points, then align. Such a tool is a **command with handles**. Return its
main action from `action()`, as a `CommandAction`, and the app shows a panel with your options, Cancel
and the action's button.

| When | The app calls |
|---|---|
| Enter, or the button | `run_action()`: make the edit, and say what it did with `Notice::Done` |
| Escape, or Cancel | `cancel` |
| Another tool is picked | `take_pending`, which keeps the work |

After the first two, the tool used before comes back.

If the action can fail, or is worked out elsewhere, say so with `run_state()`. The tool stays while it's
`Working`, and its panel shows why it `Failed`.

Read `crates/plugins/align`, `crates/plugins/level` and `crates/plugins/lattice`.

## Going further

### Getting a stroke's hits

To do something with splats other than select them, give a selection step
`purpose: StrokeUse::Tool`. `Tool::receive` then gets a `StrokeResult::Hits`, and returns the edit to
make: `Named::new(name, edit, doc)`. The hits are in the active layer, as a selection's are.

Read `crates/plugins/paint` and `crates/plugins/similar`.

### Showing a stroke while it's painted

A step's `PaintPreview` draws the splats hit so far as painted, by the brush's falloff and a
`hardness`. A later step's preview replaces it. It ends when `receive` returns; if your tool works on the
hits for longer, say so with `Tool::works_on_hits`.

With `live: true`, the tool also gets the hits so far every few frames, as `StrokeResult::LiveHits`.
Its edit still comes with `Hits`.

<details>
<summary>Blend and stamp previews</summary>

**`blend`** moves each hit splat toward the average color of those around it in 3D, over a radius.

- A `falloff_span` below 1 also hits the splats around the brush, at weight 0, for the averages.
- When the stroke ends, `StrokeResult::BlendCells` hands over the cells the averages came from, before
  `Hits`, unless the renderer had no room for them all.

**`stamp`** gives each hit splat the color of the one seen an offset away on screen: at each pixel, the
nearest fairly opaque splat, if it's in the stroke's layer.

- `StrokeResult::StampCells` hands those over, and its `source_at` gives a splat's source, unless the
  renderer had no room for a cell per pixel.

Paint uses both.

</details>

### Previewing a selection by a filter

Ask for the filter's step with `finish: false` at each frame, then once with `finish: true`. The preview
goes away when a frame doesn't ask for it.

### Changing the last selection

`SelectionStep::amend`, with a `StepKey`, replaces the last selection instead of adding an undo step, as
when a tolerance changes in Select Similar. `ctx.replace_edit(key, named)` does it
[for other edits](editing.md#replacing-the-last-edit).

### Undo within the tool

A tool can undo its own steps before they're applied, with `undo` and `redo`. Read
`crates/plugins/lattice`.

### Drawing while another tool is active

`viewport_overlay` is called whichever tool is active. The example's Probe keeps its pins in sight with
it.
