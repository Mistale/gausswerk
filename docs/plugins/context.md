# The editor context

[← Plugin guide](../plugins.md) · Compiled-in plugins

Tools, panels, menu items and frame hooks are handed an `EditorContext`, as `ctx`. This page lists what
it offers, to look things up in.

## Changing the scene

| Call | Does |
|---|---|
| `edit(name, edit)` | Makes [an edit](editing.md) |
| `edit_named(named)`, `replace_edit(key, named)` | The same, [checked against an earlier document](editing.md#edits-worked-out-earlier), or [in the last one's place](editing.md#replacing-the-last-edit) |
| `select(step)` | Selects by a shape, an attribute filter or a click |
| `select_by_filter(filter, mode, label)` | Selects by [a rule on the GPU](gpu.md#running-a-rule-on-the-gpu) |
| `commit_transform(delta, name)` | Moves the selection, or the active layer |

## Showing something for a frame

Call these at every frame you want them to show.

| Call | Shows |
|---|---|
| `preview(edit)` | The scene as the edit would leave it: a move (`target().moved(delta)`), a bend (`Edit::Deform`), a layer's settings (`Edit::ChangeLayer`), the lighting (`Edit::SetLighting`), or a batch of them |
| `tint_splats(tint)` | Splats marked in a `TintLook`: a color, a pattern in one, or both. Keep the `SplatTint` in an `Arc` from frame to frame |
| `tint_faces(tint)` | Faces covered in a color. Keep the `FaceTint` in an `Arc` from frame to frame |
| `draw_mesh_as(layer, scene)` | A mesh layer drawn as another scene, as Outer Shell does |

`set_splat_colors(colors)` [colors splats by a rule](gpu.md#a-color-per-splat), and lasts longer.

## Work in the background

| Call | Runs |
|---|---|
| `run_job(name, work)` | [A job](background.md#jobs) |
| `run_folder_job(name, title, work)` | One that first asks for a folder, and gets its path, to write into, say. Desktop only |
| `run_view_job`, `run_view_stream`, `run_view_job_on_ui` | One on [images of the splats](gpu.md#drawing-the-splats-from-a-camera) |
| `ask(id, request)` | Asks for [an answer that comes later](background.md#asking-and-hearing-back) |
| `request_histograms(request)` | Counts the active layer's attributes on the GPU |

### Baking

| Call | Does |
|---|---|
| `bake_mesh(request)` | Bakes a mesh layer into splats |
| `bake_mesh_then(request, then)` | Hands you the splats first, in the background |
| `bake_mesh_with(request, finish)` | Finishes as a `BakeFinish` says. With `.refined(RefineRequest::new(cameras))`, it trains them against views of the layer |
| `bake_light(request)` | Bakes relit layers' light into their colors, for a `BakeLightRequest::new(layers)`, as one undo step |

## Talking to the user

| Call | Does |
|---|---|
| `say(text)` | Says something in passing. The next one replaces it |
| `notify(notice, message)` | Shows a notice: `Notice::Done`, `Info`, `Warning` or `Error`. The last two stay until closed |
| `open_dialog(mode)` | Shows the open dialog, to open a scene, import a layer or light the scene with an HDRI |
| `copy_text(text)` | Puts text on the clipboard |

Put what the headline should leave out, such as a path or an error's code, under Details:
`Message::new("..").with_details("..")`.

## Moving around the app

| Call | Does |
|---|---|
| `set_tool(Some(id))` | Picks a tool, any plugin's: `"gausswerk.select/box-select"`. `None` puts it down |
| `show_panel(id)` | Opens a panel. For a section, picks an object it applies to |
| `set_active_layer`, `set_active_object` | Picks what the user works on |
| `set_local_axes` | Switches Global / Local |
| `move_camera(CameraMove::..)` | `FrameScene`, `FrameSelection`, `Look` from a side, `ToggleProjection`, or `Go(pose)` to a view |

`camera().pose()` is the pose to go back to later.

## Reading the editor's state

| Call | Gives |
|---|---|
| `document()` | [The document](editing.md#reading) |
| `can_edit()`, `why_no_edit()`, `why_no_job()` | Whether edits can be made now, and why not |
| `active_object()`, `active_tool()` | What's active |
| `counts()`, `face_counts()` | How many are selected, hidden, locked and deleted |
| `target()` | What transforms act on: its pivot, its axes, how much is selected |
| `camera()` | Where the camera looks |
| `selection()`, `transform()` | The options tools share. `selection_mut()` and `transform_mut()` change them |
| `view_settings()` | How the scene is shown. `view_settings_mut()` changes it |
| `lighting()`, `environment()` | The scene's lights and its environment map. `Edit::SetLighting` and `Edit::SetEnvironment` change them |
| `selection_color()` | The color to draw a selection in, the user's own if they chose one |
| `histograms()`, `sh_usage()` | The last histograms counted (check their `tag`), and the SH bands each layer uses |
| `splat_colors()` | The colors a plugin has set |
| `tool_preview()` | The transform a tool previewed last frame |
| `pasted()` | The text pasted, while a menu item runs for a paste |

The sun's `sun_direction` and `point_sun`, on `LightingSettings`, turn its angles into a direction and back,
for the scene's up (`camera().up_frame`).

## When the borrow checker complains

What the reading calls return lasts for the whole frame, and leaves `ctx` free:

```rust
let doc = ctx.document();
ctx.edit(name, edit_from(doc)); // fine, though `doc` is still in use
```

A `_mut` call borrows all of `ctx` for as long as you use its result. Read what else you need first.
