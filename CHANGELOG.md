# Changelog

What changed in each release. The release workflow (`.github/workflows/release.yml`) uses
the section for the tagged version as the GitHub release's notes, so write it before
tagging. Versions follow [semantic versioning](https://semver.org): while at 0.x, the
minor number goes up for new features or plugin API changes, the patch number for fixes
only.

## Unreleased

### Added

- **Crops work on mesh layers**: a crop volume cuts a mesh's triangles right at its surface, with no jagged
  edge, and only for show until you apply it, as with splats. What's cut away isn't drawn, selected, exported
  or walked on.
- **The splats a crop cuts away show as a faint gray ghost** while one of its volumes is active, so you see what
  you're cutting. Show the cut part, in the volume's section, turns it off.

### Fixed

- **Relit splats go dark with the light**: their view-dependent color stayed as captured, so with the lights turned
  down, parts of a scene glowed in odd colors. It follows the light now, in Bake Lighting too.
- **A mesh baked into splats keeps its contact shadow**: Splats from Mesh turns Part of the capture off for
  the layer it makes, so that it shades the captured splats around it as the mesh did. Meshes and relit
  splats can be baked in either order.
- **Splats from Mesh bakes the contact shadows you see**: as strong as the scene's Strength, and none if they're
  off or the mesh doesn't receive them. They were always baked in at full strength, so the splats came out darker
  than the mesh. The panel's Sky occlusion checkbox is gone: turn contact shadows off to bake without them.
- **Bake Lighting waits for contact shadows**: started right after a change, it left them out.
- **Hidden faces of a mesh aren't solid** any more when you walk.
- **New crop volumes are square to the scene's axes**, also in a layer that's been turned, as by Level. They were
  square to the layer's own axes, so in a levelled scene they were as tilted as the capture had been. Fit to
  selection squares a volume the same way.

### Plugin API

- `LayerChange::Crop` and `Edit::ApplyCrop` take mesh layers, and so do `set-layer-crop`, `apply-crop` and
  `new-layer.set-crop` of sandboxed plugins. `Snapshot::unshown_faces` has the faces hidden or cut away.
- `gw_core::crop::fit_volume` makes a crop volume around a layer or what's selected of it, square to the scene's
  axes. `fit_box` goes along the layer's own.
- `gw_core::bits` has what the sets of splats and faces that are bits in words (hits, masks, flags) are asked and
  made with: `bit` and `words_where`.
- **Breaking: `BakeRequest` has no `sky_occlusion` any more**: a bake has the contact shadows the scene shows.
  Remove the field where you set it. Sandboxed plugins aren't affected.
- **Breaking: `ViewSettings` has a new field, `ghost_cut`** (what a crop cuts away shows as ghosts): build one
  with `..Default::default()`. Sandboxed plugins read and set it as `view.ghost-cut` (contract 0.3.2). Plugins
  built for 0.3.0 and 0.3.1 load as before.

## 0.10.0 (2027-01-01)

### Added

- **Split Off Selected** (J) moves the selected splats to a layer of their own, as it did mesh faces, in
  one step instead of Cut and Paste. The new layer keeps the old one's placement, color and light
  settings. It's in the selection bar, the Edit menu and the right-click menu.

### Changed

- **Contact shadows work between splat layers**, with no mesh in the scene: a layer with Part of the
  capture turned off (in its Light section), like a car split off and moved, shades the splats around it.
  Such a layer is shaded by what's around it, but no longer by itself, which its colors have already.
- **Contact shadows stay sharp when things stand far apart**: meshes and added splat layers form up to four
  groups, each with shadow maps of its own, so a second car down the street no longer blurs the shadow
  under the first.
- **Contact shadows on meshes are smooth**: a floor under a roof had dark blotches, outlines of the posts
  and railings around it. Four times as many directions of the sky are looked at, at the same memory: the
  shadows show as soon as before, and refine over the next second. Hidden parts of meshes no longer take
  time to shade with them.
- **Contact shadows wait until you let go**: they, and relighting's sky occlusion, aren't worked out while a
  mouse button or key is held, also when you pause in the middle of a drag, nor while you scroll.
- **Contact shadows' Reach does what it says**: things farther than that from a group don't shade it. Low
  values did nothing before, and it goes down to 0 now.
- **The Layers list scrolls to what becomes active**, and unfolds to it: the layer of a splat you click
  in the viewport, a new layer, a measurement or a crop volume.
- **Separate shows what a stroke takes in**, while you paint it and after: the splats it uses are
  striped green for the object and red for its surroundings.

### Fixed

- **Keys still held when you stop flying or walking do nothing more**: letting go of the right button before
  W picked Move, and with Ctrl held closed the scene. Ctrl with S or Space no longer saves or hides the
  panels in mid-flight, and holding Tab switches between flying and walking once.
- On the web, Ctrl+W while flying closes the browser's tab, which a page can't prevent: the browser now
  asks first, also with nothing to save.
- What a sandboxed tool's stroke hit no longer flickers as the stroke ends.
- **Fill Holes' patch is lit as the surface around it**: its layer gets the light settings of the one it
  fills (Relit, captured light, light baked in and contact shadows).
- Adding a layer (Fill Holes, Mesh from Splats, Duplicate, Import, a plugin's) deselects what was
  selected in the layer you were in, where nothing could deselect it any more. Undo brings it back.

### Plugin API

- `ctx.tint_splats` marks splats for a frame, as `tint_faces` does faces: in a color, or with stripes,
  which no selection has. `PaintPreview::marked` shows what a stroke hits the same way.
- Sandboxed plugins (contract 0.3.1) mark splats too: `app-control.show-splat-tint` with a `tint-look`,
  and `hit-preview.set-look` for a stroke. Plugins built for 0.3.0 load as before.
- `Edit::SplitOffSplats` moves splats to a layer of their own, and `editing.split-off-splats` does for
  sandboxed plugins (contract 0.3.1).
- `Tool::works_on_hits` keeps a finished stroke's preview shown while the tool works on its hits.
- **Breaking: `gw_core::paint::PaintPreview` has a new field, `look`**: build one with
  `..PaintPreview::new(paint)`, as its docs say, and it's `None`.
- **Breaking: `ToolAction` gains `TintSplats`, and `Edit` `SplitOffSplats`**: only code that matches on
  them needs a new arm.

## 0.9.0 (2026-12-30)

The first public release. [Try it in the browser](https://mistale.github.io/gausswerk/), or download it
below: [the README](https://github.com/Mistale/gausswerk#readme) says how to open it the first time on
Windows and macOS. [The list of features](https://github.com/Mistale/gausswerk/blob/v0.9.0/docs/features.md)
says what it can do. New since 0.8.0:

### Added

- **Commands and recipes**: Decimate, Select by Attributes and the Edit menu's items run with their
  settings from the command line, as
  `gwcli run scan.ply --command "decimate percent=25 refine=false" -o small.ply`, or several from a
  file, with `--recipe` or the app's File → Run Recipe…. `gwcli commands` lists them. They take the
  place of gwcli's `--decimate` and `--color-detail`.
- **Trackpad gestures**: two fingers orbit, with Shift they pan and with Ctrl they zoom, and a pinch
  zooms (not on Linux). On X11 and the web, choose Trackpad under Scroll with in Preferences first.
- **Warnings**: opening a file says which textures, material libraries, glTF extensions, and depth
  and normal maps it goes without. Which files and why is under Details, and in Help → Messages.
- **A capture whose folder moved** stays with its project: Find folder… in the layer's Capture
  section attaches it again. Projects saved in the web app keep their captures too.
- **What's selected and active is easier to see**: the selection has the theme's accent color, or one
  of your own (Preferences → Selection color), a layer that becomes active is outlined for a moment,
  and locked splats and faces are gray.
- **Paint can pick colors with lighting**: Ctrl + click takes the color as it is on screen, with Pick
  colors with lighting on under More options.
- **The web app asks before unsaved changes are lost** when its tab is closed or reloaded, or goes to
  another page, and while a file is being saved.
- View → Walk Mode has right-drag walk on the ground rather than fly.
- Preferences → Zoom speed, for the wheel, a pinch and Ctrl + middle drag.
- Preferences → Panel opacity: how much of the scene shows through the Floating theme's panels.

### Changed

- **Big scenes are faster, and keep their color.** Moving, turning and painting many splats, and
  undoing it, takes a fraction of the time. The web app opens a scene of 12 million splats some three
  times faster, in little more than half the memory. Scenes too big for one GPU buffer keep all their
  view-dependent color.
- **The web app keeps up with the pointer** where the GPU is slower than the screen.
- **Paint stays on the surface**: a stroke on a wall leaves what's behind it alone, unless its Depth is
  Off. Ctrl + click takes the average color under the brush, from every layer and from textures. The
  options bar shows only what the picked brush uses.
- **Separate needs fewer strokes**: a short one on the object and one on its surroundings usually take
  most of it.
- **Help → Plugins** has a card per plugin, with a switch, its rights and what it adds, and a search
  field. Allowing, updating or removing a plugin takes effect at once.
- **Settings are with what they're about**: captured light is each layer's, so scans taken in
  different light can be relit side by side, and the up axis is the scene's, saved with the project.
  Older projects open with theirs.
- **Commands**: Splats to Mesh and Mesh to Splats are now Mesh from Splats and Splats from Mesh, by
  what they make. Bake Lighting is a command of its own, under Color. Decimate can work on all shown
  layers.
- **The Edit menu**: Hide Unselected, Unhide All and Unlock All work in the active layer, as the other
  commands do, and a command that can't run says what it needs.
- Every tool, command and menu item has a tooltip saying what it does.
- **Hosting the web app takes https** (or localhost): there's one build, with threads.
- The tools' and panels' own settings, such as brush sizes, start at their defaults once.

### Fixed

- **Opening a file doesn't connect to other computers**: a texture, material library or photo named by
  a network path (`\\server\share\wood.png`) is looked for next to the file only, as Windows would
  sign in to that server with your account. For a capture at such a path, use Find folder….
- A project save that ends after another scene was opened no longer makes the project's file the new
  scene's, which File → Save Project would then have written over it.
- Showing the grid leaves the splats as they are: where something stood on a floor at the grid's
  height, the floor showed through its foot in streaks.
- The wheel zooms about as fast in the web app as on the desktop, rather than over twice as fast in
  Chrome.
- The web app no longer goes blank when it's resized or goes fullscreen with a big scene open.
- `gwcli` turns glTF splats as the app does, Y-up in the file: leave out a `--up` step that made up
  for it.
- PLY files say when the Mip-Splatting filter was on, so it's on again when they're opened.
- Filling holes and walking go by splats as they're drawn where the file has Mip-Splatting's 3D
  filter, and a splat with a rotation of all zeros can't spoil a fill, a mesh or a decimation.
- Soft selection moves only the selection's layer, not every layer near it.
- Select by Attributes and Select Similar, changed after an undo and a redo, replace their selection
  rather than add to it.
- Paint's and Select by Attributes' swatches show the color as it is, where they were too light and a
  color picked there came out darker.
- Applying a crop says how many splats it deleted.

### Plugin API

Plugins compiled into the app for 0.8.0 need changes.
[The plugin guide](https://github.com/Mistale/gausswerk/blob/v0.9.0/docs/plugins.md) has everything as
it is now; what changed:

- **Breaking: plugins and what they add have ids**, which stay when a name changes. A `Plugin` has an
  `id` (`author.plugin`), and `set_tool`, `active_tool`, `show_panel` and `AppEvent::ToolChanged` go
  by ids. The crate is named `gw-plugin-<name>`, as is the app's Cargo feature for it, and has a
  `plugin()` at its root.
- **Breaking: a tool, panel or menu item describes itself in one `about()`** (`ToolAbout`,
  `PanelAbout`, `MenuAbout`), in place of a method for each thing.
- **Breaking: a splat cloud's arrays are `Column`s**, in blocks that clones share, so a copy costs next
  to nothing. They index and iterate as before, but hand out no slice of everything: go over
  `runs()`, or copy with `to_vec()`. Higher SH is `Rows`, a row per splat.
- **Breaking: every preview is an edit**, shown with `ctx.preview(edit)` and made with `ctx.edit`. It
  replaces `preview_transform`, `preview_lattice`, `preview_lighting` and `preview_layer`.
- **Breaking: edits and events.** `Splats::All` and `Unselected`, and `Faces`' too, are the active
  layer's in every edit. A tool gets what the GPU read back of its stroke in one
  `Tool::receive`. Only a `FrameHook` hears `on_events`, where a step replaced is
  `AppEvent::Replaced`. `SelectionKey` is `StepKey`.
- **Breaking: scene and layer settings.** Captured light is `Layer::captured_light`, and the up axis is
  the document's (`Document::set_up_axis`).
- **Breaking: notices and failed jobs hold a `Message`**, which can have details, and a notice can be a
  `Warning`.
- **Breaking: plugins' shaders see only the documented helpers.** `splat_layer(i)` is gone: use
  `splat_transform(i)`.
- **Breaking: file formats read a `SourceFile`**, a part at a time if they like, rather than a
  `&[u8]`, and say what they left out of a file.
- **Breaking: `gw_core` and the kit have fewer public items**, and several of the kit's widgets are
  methods of a `form`.

What's new:

- **Panels written as data**: with the kit's `form::show`, a panel is a list of widgets, which the kit
  lays out as the built-in ones.
- **Commands** (`registry.register_command`): operations with typed parameters. The app makes a menu
  item or a panel of each, and recipes and `gwcli` run them.
- **A plugin can live in a repository of its own, without a fork**: the app is a library too, which
  `Gausswerk::default().plugin(my_plugin::plugin()).run()` runs with yours.
- **Tests without the app**, on a `gw_session::Session`.
- **`gw-plugin-headless`** has the part of the API that needs no window, for plugins of formats and
  commands alone.
- Requests for files and folders the user picks (`Request::OpenFiles`, `OpenFolder`) and for the
  color seen at a point (`Request::Color`), and results made again in one undo step
  (`ctx.replace_edit`).

### Sandboxed plugins

- **Breaking: the plugin contract is version 0.3**, which can grow without breaking plugins built for
  it. Those built for 0.2 no longer load: rebuild them against the new `wit/gausswerk.wit` and
  `gausswerk-plugin` 0.3, going by `plugins/starter` and the plugin guide.
- **They can do most of what the built-in features do**: panels with the same widgets, sections of the
  active object, commands with parameters, tools with gizmos and handles, menu items with keys, file
  formats, previews, jobs, and work on the GPU. Measure, Primitives, Scene and the View menu are
  sandboxed plugins themselves.
- **New to ask the app for**: files, folders and places to save, views of the splats from cameras of
  their own, the color seen at a point, and the view's and tools' settings. They can also answer an
  edit with one of their own.
- **Every plugin has a manifest** (`gausswerk.json`) with its `id`, `version` and `name`. Its settings
  and data are kept by the id; those saved before aren't read.
- **On the web they run on workers of their own**: a slow one doesn't hold up the page, and a call that
  hangs is stopped.
- **Easier to start**: `plugins/starter` is a small plugin to copy, with a test, and
  `plugins/wasm-js` one in TypeScript.
- Fixed: an edit or a selection by a mask takes in all of it, where it could leave out up to 31
  splats; a text field keeps what's being typed however slow the plugin; and a panel has 5 seconds to
  answer, where a plugin was switched off after 50 ms.

## 0.8.0 (2026-12-18)

### Added

- **Splats to Mesh: Fill what no camera saw** (with a capture's views, on by default): space none of the
  photos saw counts as inside, so the backs of things (under a deck, behind where the splats
  were cropped, inside walls) aren't meshed. Where that space meets space the photos saw,
  the mesh is left open, as where other splats block.
- **Mirroring**: Placement's Mirror row (X, Y and Z buttons) mirrors the layer or the
  selection along an axis, through its center, and a scale field taken past zero (typed or
  dragged) mirrors too. Mirrored splats' view-dependent color is mirrored
  with them, here and when a mirrored layer is saved, and a mirrored layer moved with the
  gizmos keeps its mirror on the axis it was given.
- **Compressed PLY** (PlayCanvas's, as SuperSplat and splat-transform write it): opened like
  any PLY, and offered when saving splats ("Compressed PLY (PlayCanvas)"). It quantizes
  splats in chunks of 256, about a quarter the size of a 3DGS PLY. Saved files say when the viewport's anti-aliasing filter is on, and have
  Mip-Splatting's 3D filter baked in. gwcli writes it for outputs named `.compressed.ply`.
- **`.ksplat`** (GaussianSplats3D's format) opens, at any of its three compression levels
  and with its SH, in the app and in gwcli.
- **glTF splats** (`KHR_gaussian_splatting`, Khronos's standard for splats in glTF) open
  and import: each splat primitive becomes a splat layer, placed by its node as the file's
  meshes are, which come in as a mesh layer beside them. Quantized attributes are read too.
  Saving splats offers "glTF splats (.glb)", stood Y-up as glTF expects, with plain colors
  for viewers that show it as points. File → Export scene as → "glTF scene (.glb)" writes
  the visible mesh and splat layers in one file, each layer a node with its transform, and
  it opens again as those layers. gwcli reads and writes `.glb` splats.
- **Render Image** (Output, on the commands rail and in the palette) saves the view as a PNG
  or JPEG file, as the viewport shows it (lit, with meshes, the background and the
  environment) but without the grid, the selection's tint or handles. Its size is the
  viewport's, HD, Full HD, 4K, square or any; a frame in the viewport shows what a picture
  of another shape holds. A PNG can leave the background out, see-through. On the web the
  file downloads.
- **Saved views**: Save View (View menu, and the tools rail's Output group) keeps the camera
  as an object of the scene, listed under Views in the outliner, with an eye that shows or
  hides its camera in the viewport and a button that goes there. Its Viewpoint section
  holds where it is, what it looks at, its field of view and projection, and Set from viewport makes it the camera as it is now.
  Views are saved with the project, and move with the scene when it's levelled or rescaled.
  Clicking a view's camera in the viewport picks it, with any tool, as do a camera path's
  line and cameras. While a view is active,
  a dot at its camera's eye moves it (still looking at what it did), and a ring where it
  looks aims it at the surface under the pointer.
- **Camera paths**: New Camera Path (View menu, and the tools rail's Output group) starts a
  fly-through at the camera, listed under Paths in the outliner and drawn in the viewport as
  the line its camera takes. While it's active its timeline shows at the viewport's bottom:
  Play, Loop, its length, a ruler that moves the playhead anywhere along it, Follow (the camera moves with the playhead; moving
  the camera turns it off, so a shot framed for a new key stays while the playhead goes to
  its time), the keys under the ruler to drag in time (the wheel zooms in around the
  pointer, and a strip under the keys shows and scrolls the part shown), and a button that
  adds the viewport's camera as a key at the playhead, or updates the key the playhead is
  on. The camera eases out of the first key and into the last, goes through the others
  without stopping, and holds still after the last; a key can instead be a stop (the camera
  slows to rest there) or linear (straight on at a steady speed), set in its row or by
  right-clicking it on the timeline, which draws each kind in its own shape. In the
  viewport, a dot at each key's camera moves it (still looking at what it did) or, clicked,
  puts the playhead on its key, and a ring where the key at the playhead looks aims it at
  the surface under the pointer. Its Keys section sets each key's time, goes to it or sets
  it from the viewport, spreads the keys over the path's length, and makes a saved view the
  key at the playhead. While a path
  plays, the viewport is a clean preview of its shot: the paths' and saved views' cameras
  aren't drawn. Paths are saved with the project. Their and saved views' cameras are cut at
  the viewport's near plane, so none shoots out across the viewport when it passes the eye.
- **Render Video** (Output, on the commands rail and in the palette) flies a camera path
  (the active one, or one picked in the command) and saves it as an MP4 video in AV1: HD,
  Full HD, 4K, square, portrait or any size, at 24, 30 or 60 frames a second, with a
  quality from smaller files to sharper ones. Each frame is drawn as the viewport shows the
  scene and encoded as it comes, so a long video needs no more memory than a short one.
  In the web app the browser's own encoder makes it (WebCodecs: AV1, or H.264 where the
  browser has no AV1 encoder), and the file downloads.
- **Paint: Blend** (beside Paint and Tint) moves each splat under the brush toward the
  colors around it, in 3D within the brush radius (so a leaf doesn't take the wall's color
  behind it), its view-dependent color too: it smooths blotches and seams. With the depth
  limit off, it works on the surface, as Stamp does: what's hidden behind keeps its colors. The splats just
  outside the brush count, so no edge shows where it stops. The view shows the blend as the
  stroke goes, and the stroke is one undo step. Splats only: mesh faces keep their colors.
- **Paint: Stamp** copies colors from elsewhere in the view: Ctrl + click sets the source,
  and a stroke takes on the colors seen as far from the brush as the source was from where
  it started, each splat those of the splat seen there, its view-dependent color too (to
  cover a blemish with texture from beside it). **Aligned** (on by default) keeps that
  offset for the strokes after; off, each stroke starts copying at the source. A crosshair
  shows the source, and what a stroke copies while it goes; off the view, an arrow at its
  edge points to it. The source stays put when the
  view moves; strokes copy what's in view, from the active layer: a stroke that would start
  copying from outside the view is refused, and one whose source leaves the view says so.
  Splats only.

### Changed

- **The Floating theme's top bar** runs along the window's top edge, from side to side,
  rather than floating a gap below it.
- **Choices look like one control**: options to pick one of (the selection tools' modes and
  Depth, Placement's Axes, Decimate's Keep, Primitives' and Splats to Mesh's choices, and
  others) sit side by side on one track. Primitives' shapes are icons, so they fit on one
  line, and Placement's Edit axes button reads Edit (D is in its tooltip).
- **Level from a selection is the Level tool's**: with nothing clicked, a flat selection is
  the floor it levels (its result line says so), with the tool's Floor at height 0. The
  Placement section no longer has Level Scene, nor lines repeating the selection's count, the
  layer's transform or the pivot.
- **Paint changes the active layer only**, as selecting does: a stroke over another
  layer leaves it alone, and Ctrl+click picks up a color from the active layer. Other tools'
  strokes (Similar's sample, Separate's, sandboxed plugins' brushes) hit the active layer
  only too.
- **Paint's preview shows the brush's soft edge**: while a stroke is drawn, each splat it
  hits is shown painted as the finished stroke leaves it, by the brush's falloff, rather
  than at full strength. On relit layers, under contact shadows and at another exposure it
  shows the painted colors lit and shaded, as the finished stroke does, and with SH its
  view-dependent color fading as Flatten has it.
- Placement's fields for a selection apply when a field's edit ends, each edit one undo
  step, as the layer's do: there's no Apply button, and the gizmo moves with the selection.
- A splat or mesh file opened as a new scene starts looking as captured: it takes the last
  scene's environment map and how it's shown (intensity, rotation, background, blur, tone
  mapping), but not its relighting, sun, exposure or contact shadows. A project keeps its
  own lighting.
- Opening a splat file sets the Mip-Splatting filter as the file says it was trained (off
  when it doesn't say); importing one that needs it turns it on.
- **Separate** takes strokes while it splits: those made meanwhile are taken in together
  by the next split. Strokes after the first split are added to it rather than splitting
  the whole scene again, so a correction lands in a fraction of the time on a large scene.
- While a layer is dragged in the outliner, what it can't be dropped on dims: the layers
  of the other kind (a splat layer merges with splat layers only, a mesh layer with mesh
  layers), the Scene, and the rows that aren't layers.

### Plugin API

- **`widgets::choice`** draws options to pick one of (`selectable_value`s or `icon_value`s)
  side by side on one track, so they read as one control.
- **Live strokes**: a stroke with `SelectionStep::live` hands its tool the hits so far
  every few frames while it goes on (`Tool::receive_live_hits`), for what the tool
  previews (Paint's Blend takes its radius from them); its edit still comes from the
  stroke's last hits. `gw_core::paint::Paint::paint_splat`
  (with `layer_looks`) gives what painting makes of one splat, as the Paint tool does.
- **Breaking: `SelectionStep` has a new field, `live`**: build one with
  `..SelectionStep::new(shape)`, as the docs say, and it's `false`.
- **Breaking: `gw_core::paint::PaintPreview` has new fields, `hardness`, `falloff_span`,
  `blend` and `stamp`**: build one with `..PaintPreview::new(paint)`. With `Some(hardness)`,
  a brush stroke's hit splats are previewed at the weight `paint::falloff` gives their
  center's distance from the stroke, as the Paint tool weighs them; `None` keeps every hit
  at full weight. A `falloff_span` below 1 spans the falloff over that fraction of the
  stroke's radius, so the splats around the brush are hit too, at weight 0. With
  `blend: Some(radius)`, each hit splat is previewed moving toward the opacity-weighted
  average of the SH coefficients of the hit splats within about that radius in 3D, as
  Paint's Blend works it out. When the stroke ends, `Tool::receive_blend_cells` hands the
  tool the cells those averages came from (`gw_core::paint::BlendCells`), read back from
  the GPU with its hits, so its edit needn't sum every splat again. With
  `stamp: Some(offset)`, each hit splat is previewed taking on the SH coefficients of the
  splat seen that many pixels away on screen (the nearest fairly opaque one at that pixel, if
  it's of the stroke's layer; `gw_core::paint::StampCells::source_at` says which), as Paint's
  Stamp copies them; when the stroke ends, `Tool::receive_stamp_cells` hands the tool the
  splat seen at each pixel (`StampCells::origin` places the viewport in them).
- A tool's stroke takes the preview of each of its steps, not only its first's.
- `widgets::xyz_buttons`: a line of X, Y and Z buttons lined up with `xyz_line`'s fields.
- **Breaking: file-format dispatch moved to the kit**: `FileFormats`, `Reader` and
  `format_for` are `gw_plugin_kit::formats`'s: change the `use` paths.
- **Breaking: splats' value helpers left `gw_core::primitive`**: `logit`, `sigmoid`,
  `rgb_to_sh_dc` and `sh_dc_to_rgb` are in `gw_core::encoding` (with `SH_C0`), `Rng` in
  `gw_core::sampling`: change the `use` paths. `logit` keeps opacities within 1e-6 of 0
  and 1, as the file formats do. Beside them: `gw_core::color` (the sRGB transfer),
  `sampling::{mix, sphere_directions, GOLDEN_ANGLE}` and `bounds::{box_corners,
  transformed_box}`.
- **Breaking: `MeshFormat::read` and `read_from` return a `MeshFile`** (`gw_core::mesh`),
  the meshes and any splats placed among them (`PlacedSplats`, a splat layer each): wrap
  what they returned in `MeshFile::new(scene)`.
- For handles and fields plugins draw alike: `overlay::HANDLE_REACH` (how near a press
  grabs a handle) and `overlay::across_screen` (a point dragged across the screen at its
  depth); `widgets::euler_degrees` and `from_euler_degrees` (rotation fields); and
  `views::RefineSettings` (steps and view size, with the built-in commands' defaults) with
  `views::view_counts`. `Edit::deselect_all` clears the selection, splats and faces.
- `SplatFormat::writes_y_up`: the app turns the scene Y-up before the format writes, as it
  does for mesh formats.
- `Request::SaveFile` asks where to save a file (the save dialog, a download on the web),
  answered with a `FileTarget` a job writes once.
- `ViewOutput::Shown { transparent }` draws the whole scene as the viewport shows it, into a
  `ShownView` (`ViewImage::into_shown`).
- `Role::Output`, for commands that make pictures of the scene.
- Saved views in the document (`gw_core::saved_view`, `Snapshot::views`), changed with
  `Edit::AddView`, `ChangeView` and `RemoveView`; `ActiveObject::View` and
  `AppliesTo::VIEWS` for their sections. `CameraFocus::pose` is the camera as a
  `ViewPose`, and `CameraMove::Go` goes to one. `OverlayContext::camera` gives overlays
  the camera, and the scene's up with it.
- Camera paths in the document (`gw_core::camera_path`, `Snapshot::paths`: a duration and
  keys of a time, a `ViewPose` and a `KeyMotion` each, built with `PathKey::new`), changed with
  `Edit::AddPath`, `ChangePath` and `RemovePath`; `ActiveObject::Path` and
  `AppliesTo::PATHS` for their sections.
- `Panel::pick`: what of the panel's objects of the scene drawn in the viewport is under the
  pointer, and how near; a click within `PICK_REACH` picks the nearest, with any tool.
- `EditorContext::run_view_stream` hands a job's work its views one at a time, in the
  cameras' order (a `ViewStream`), for more views than fit in memory, such as a video's
  frames: where there are threads the work starts at once, and the views are drawn as it
  takes them. `ViewSink` has `start` and `ready` for it, with defaults.
- `EditorContext::run_view_job_on_ui` hands the views to work on the UI thread (a
  `ViewsOnUi`) as they come, and polls it once a frame until it ends the job: for what only
  that thread may touch, such as the browser's video encoder. `ViewSink` has `on_ui` and
  `poll_finish` for it, with defaults.
- `gw_io::video` encodes RGBA frames into an MP4 file: AV1 with rav1e on the desktop, in
  the background; with the browser's encoder on the web, on the UI thread
  (`video::ON_UI_THREAD`).
- `Section::bar` and `Panel::object_bar`: a section's bar in the viewport while its object
  is active, where the selection bar goes (a camera path's timeline).
- **Breaking: `install_icons` is gone**: call `add_icons` on the fonts you set.
- **Breaking: the kit's `widgets::icon_toggle`, `widgets::soft_selection_row` and
  `widgets::TOOLTIP_WIDTH` are gone**: call `icon_toggle_help` with an empty `help`; the
  soft selection row is the app's.
- **Breaking: `gw_core`'s `lattice::deform_splats`, `transform::deform_splats_by`,
  `bake::Sample::surfel` and `sh_bands::ShUsage::is_counting` are gone**: deform with
  `Edit::Deform`, and build a `Surfel` from the sample's fields.
- **Breaking: `Role` has a new kind, `Output`**: a `match` on it needs an arm for it.
- **Breaking: `ViewOutput` has a new kind, `Shown`**: a `match` on it needs an arm for it.
- **Breaking: `Request` has a new kind, `SaveFile`**: a `match` on it needs an arm for it.
- **Breaking: `Edit` has new kinds, `AddView`, `ChangeView`, `RemoveView`, `AddPath`,
  `ChangePath` and `RemovePath`**: a `match` on it needs arms for them.
- **Breaking: `Section` has a new field, `bar`**: build one with `..Section::new(group)`
  (or `..Section::default()`), as the docs say, and it's `false`.
- **Breaking: `CameraFocus` has a new field, `fov_y`** (the vertical field of view, in
  radians): a test that builds one sets it.
- **Breaking: `CameraMove` has a new kind, `Go`, and is no longer `Eq`** (it holds a
  pose's floats): a `match` on it needs an arm for it; compare with `==` as before.
- **Breaking: `OverlayContext::new` takes the view and the camera as a pair,
  `(view, camera)`**: a test that builds one passes a `CameraFocus` too.
- **Breaking: `DocumentParts` has new fields, `views` and `paths`**: whoever builds a
  document from parts sets them (`Vec::new()` for none).

### Fixed

- The command palette lists the app's commands as their menus do, with the same names,
  keys and hints, Preferences among them; the File and View menus name them in Title Case
  ("Environment Map…", "Origin Axes", "View Cube").
- The command palette says where each tool and command is on the rails, by rail and group
  ("Tools · Clean up"), and shows a rail button's own icon: Crop there didn't look like the
  rail's. A rail button's tooltip names its group above its name.
- A file whose reader crashes is reported as an error, instead of loading forever.
- Splats to Mesh keeps its capture options (the views, the priors) after converting a whole
  layer, which the mesh hides, so they can be changed for Update.
- Sandboxed plugins: the errors saying when edits, jobs and the app's actions can be asked
  for name every call that allows them (`answered`, and a tool's `key`, `picked` and
  `gizmo-moved`).

## 0.7.0 (2026-12-07)

### Added

- **A macOS app, for Macs with Apple silicon** (M1 and later), attached to the release
  as `gausswerk-vX.Y.Z-macos-arm64.zip`: `Gausswerk.app` with the logo as its icon, and
  `gwcli`. It isn't signed by an Apple developer account, so macOS stops it the first
  time: open it once, then in System Settings → Privacy & Security choose Open Anyway
  (on macOS 14 and earlier, Control-click the app and choose Open). On macOS, sandboxed
  plugins live in `~/Library/Application Support/Gausswerk/plugins`.

### Changed

- **A new application icon**: a ball of Gaussian splats on a rounded navy square, lit warm
  from the upper left with a teal rim light. At 32 px and below (a browser tab, the title
  bar, the taskbar) the ball is drawn larger, from fewer and bigger splats, so they still
  show.
- **The welcome screen shows the logo**: the icon's ball of splats, large, above the name,
  and under the buttons the version, linked to its release notes. Until a file is open, only
  the menus and the search show around it: the rails, the options and view bars, the
  column, and undo and redo come with the scene, as do the tools' keys.
- **The selection bar suggests the commands that fit the selection**: with splats selected,
  Decimate, Fill Holes and Splats to Mesh follow Hide, Lock and Delete as icons, and a
  click opens the command's panel.
- **A failed job says so in a red toast that stays until closed**: what failed, that
  nothing was changed, and why. A command's failed run shows in its panel too, whose
  button reads Try again; failed after its panel was closed, the toast's Adjust opens it
  again. **Help → Messages** keeps the errors said, closed ones too.
- **While a job runs or a project is saved, the instructions say editing is paused**, and a
  key or click that would change the scene (Delete, Undo, a selection) makes them flash
  rather than doing nothing without a word.
- **Commands work on the selection, otherwise on the active layer.** With nothing
  selected, Decimate and Splats to Mesh take the active layer's visible splats, not every
  layer's (Splats to Mesh then hides that layer), and their result line names it. With the
  Scene or a measurement active they're disabled and say to pick a splat layer; Mesh to
  Splats and Outer Shell likewise take the active object's layer.
- **Picking the Scene clears the selection**, as picking a part does, and selecting lets go
  of it, making the layer active again.
- **Select by Attributes previews and charts the active layer's splats only**, the ones it
  selects.
- **A command with handles keeps the scene still while its preview shows.** With a
  lattice bent or an alignment placed, sections, undo, Delete, picking another layer or
  a part and the other edits wait until it's applied or cancelled, and say so. The active object's handles don't show
  while such a command is open.
- **The Scene's lighting is part of the scene**, its environment map too. Its changes (the
  sections' settings, the sun's handle, loading an HDRI, a capture from the splats, going
  back to the default sky) are undo steps, a dragged slider one step, and mark the scene
  unsaved; jobs and previews hold them back like other edits. A file opened as a new scene
  starts with the last scene's lighting and environment map.
- **While a job runs or a project is saved, the sections are disabled and say why**, and the
  active object's handles (crop volume faces, measurement points, the sun) show but don't
  move.
- **The sun has a handle in the viewport.** With the Scene picked and the sun on, the sun
  sits on a dome around the orbit point: dragged, it stays under the pointer, and past the
  dome's outline it slides along the edge and comes back on the far half, drawn fainter.
  The Sun section's azimuth and elevation follow it.
- **Measurements are objects.** Keep, in the Measure tool's bar, keeps the measurement
  (a chain of points, or points' distances from a plane): it's listed under Measurements
  in the outliner, with an eye, drawn in the viewport whatever tool is active, saved with
  the project, and moved along by Set length and Level. Picked, its Measurement section
  lists its lengths and its points for exact input, and its points are handles: dragged,
  one follows the surface under the pointer. Its ⋯ and its row's context menu rename and
  delete it. Like a crop volume, it's picked instead of splats: picking one clears the
  selection, and selecting makes the active layer the active object again.

- **The selection lies in the active layer**, as in SuperSplat: box, lasso and brush
  strokes and the Edit menu's Select items select there only, and making another layer
  active clears the selection (undo brings it back, with its layer). A click selects what
  it sees, the nearer of the splat and the mesh face under it, and on another layer's
  makes that layer active and selects it there. Picking a crop volume or a
  mesh node (in the outliner, or the node from the selection bar, which names the node of
  the selected faces) selects it instead of the splats or faces, so Move moves it;
  selecting splats or faces, or nothing, lets go of it. A layer's Select contents makes the
  layer active. What a crop cuts away is deselected, so a cut around the selection no longer
  shows those splats selected again once the volume changes.
- **Crop volumes are objects**, listed under their layer in the outliner, each with an eye
  that turns it off without losing it. Crop (C, in Clean up on the rail and in Edit) adds
  one, around the selection or the layer, and makes it the active object: its Volume
  section holds its shape, what it keeps (inside or outside), its position, rotation and
  size, and its handles show whatever tool is active: dots on its
  faces resize it, a press on them going to them and not the tool; Move, Rotate and
  Scale move, turn and scale it. "Fit to selection" in its ⋯ (and its row's context menu) fits it to the splats selected
  in its layer, leaving the selection; "Apply this volume" there deletes what it cuts and removes it, leaving the
  layer's other volumes; "Apply all volumes" (there and in the layer's ⋯) applies every
  volume that is on. The Crop tool and its options bar are gone.
- **A mesh node's ⋯ and its row's context menu have Select contents**: its faces and those
  of the nodes under it, with Shift, Ctrl and Shift+Ctrl to add, subtract and intersect.
- **Commands open in a panel at the viewport's lower left**, beside the commands rail: Decimate, Fill
  Holes, Primitives, Splats to Mesh, Mesh to Splats, Outer Shell and the other dialogs, the
  same way for each. At its bottom, `Close  Esc` and the command's button with `Enter`,
  with why it can't run under it. While its job runs, its progress is in the panel's header
  and nowhere else, and Close becomes Cancel, which cancels it, changing nothing. After a run the panel folds to its header, which reads the result in place of a
  toast; unfolded, `Close  Esc`, and once a setting changes Update, which replaces the
  result with one made from the settings as they are now (cancelling an Update keeps the
  result it was replacing). After an undo or another edit it's set up again. It stays until
  another command opens or it's closed; a click on its header folds it, the arrow at its end
  saying which way, and folded, the header holds `Close  Esc` (or Cancel) so Escape's
  meaning stays in sight. Its settings are disabled while its job runs. The sections stay beside
  it in the column.
- **Align, Level and Lattice open the command panel too**, with their settings, while
  their handles are worked in the viewport: `Cancel  Esc` drops what was placed and the
  action's button (`Align  Enter`, `Level`, `Deform`) applies it, then the tool used
  before comes back. Enter and Escape are always the open command's buttons, and are no
  longer listed in the instructions. Picking another tool keeps the work, as before.
- **No Flip after levelling**, in Level or the Placement section's Level Scene: the floor's
  up side is the one facing the camera, so it comes out right unless it was seen from below
  or edge-on, which Ctrl+Z and levelling again from above puts right.
- **Sections and the command panel open and fold over a moment** rather than at once
  (none with the style's animations off).
- **F4 opens the last command again**, with its settings. With nothing typed, the command
  palette lists it first as Repeat, then the commands opened last under Recent.
- **An object's sections are rows** that can be read closed: a
  dot while a section isn't at its defaults, on/off settings as icons on the row (Light's
  casts shadows, receives shadows and relit), and a fact at the end (Capture's "8
  cameras" or "None"). One opens at a time, the first until another is picked, and splat
  and mesh layers each keep theirs; only the sections that apply to the layer show. The
  Layer section is now Look (color and opacity) and Light. The active tool's keys are no
  longer repeated at the top: they're in the instructions.
- **The active layer's header under the layer list**: its name (double-click renames),
  its commands under ⋯ (Merge into among them), its splat or triangle count with its SH
  degree, and its hidden, locked and deleted splats when there are any.
- **One tree for layers and mesh nodes.** The outliner groups the layers by kind,
  splats then meshes, and a mesh layer unfolds to its nodes, each with an eye to show or
  hide it; the Outliner panel is gone. A layer moves or merges within its group. Picking a
  node in the tree makes it the active object: the header names it, Placement shows its
  transform, relative to its parent, and the viewport outlines it. "Show all nodes" is in
  a mesh layer's ⋯ menu. The `plugin-outliner` feature is gone.
- **Move, Rotate and Scale move the selection, or else the active object**: a layer, a
  mesh node (with the nodes under it) or a crop volume. The Transform Nodes tool is gone:
  its Pivot (the node's middle or its origin) is in the node's Placement section.
- **The selection bar names the object the selection lies in** ("2 faces selected in
  Seat"), when one holds all of it: a click on the name makes it the active object and
  clears the selection, so Move then moves it. Crop fitted to the selection clears it too,
  in the same undo step. Selecting splats or faces, or nothing, while a node or a crop
  volume is active makes its layer the active object, so its outline and handles go
  rather than stay on screen while Move moves the selection.
- **One column instead of docked panels.** Beside the viewport, one card: the layer tree
  and the active object's header on top, then its sections. A page from the Edit or View
  menu or the palette (History, a plugin's panel) opens in the sections' place; × or
  Escape brings the sections back. The divider between the two parts resizes the tree, and a
  double-click fits it to the tree again; the column's edge sets its width. While the
  panels are hidden (Ctrl+Space), the open page floats as a window. Workspaces, Reset
  Layout, Ctrl+Page Up/Down and the Scene panel are gone: its camera and render options
  are in the View menu. The Transform section is now Placement.
- **The Scene object**, the tree's first row: its header says what the scene holds, and
  its sections are the lighting, which was the Lighting panel: Environment, Sun, Relight
  (with Bake Lighting), Contact Shadows and Exposure. The sun, relighting and contact
  shadows switch on and off from their rows; the environment's name and the exposure read
  at the rows' ends. Asking for a section from the palette picks an object that has it
  ("sun" picks the Scene), and a layer's Light section has a link to the Scene's light.
  Units per meter moved from the View menu to the Scene's Units section, which says what a
  unit is ("1 unit = 50.0 cm") and clears it.
- **Enter runs the open command**, unless a field is being typed in or the
  active tool takes Enter.
- **Two rails at the viewport's left edge, every tool and command with a button in
  sight.** The tools rail at the top, with the active tool's options beside it; the
  commands rail at the bottom, with the open command's panel beside it, so the active
  tool (filled) and the open command (outlined) aren't side by side. Both are two buttons
  wide and grouped by role: Select, Transform, Clean up, Color, Measure and Create (and
  More, for plugins that pick none). Crop is in Clean up; Outer Shell and Select by
  Attributes are in Select; Lattice, Align and Level are commands. In a window too short
  for both, the commands rail folds into one button whose flyout holds it. The command
  palette says which role a command is in. Select by Attributes is no longer in the Edit
  menu: the menus hold no commands with a panel.
- **The top bar** has File, Edit, View and Help, folded into ☰ in a narrow window; the
  Splats and Window menus are gone. Commands are on the rail and in the palette, the
  history is in Edit and in Undo's dropdown, Hide Panels and plugins' pages are in View.
  Undo and Redo sit beside the file's name, which has a dot while there are unsaved
  changes; at the right are what's being saved or loaded, the running job with Cancel,
  and the search.
- **The instructions replace the status bar**: in the viewport's lower right corner, as
  shadowed text without a card, the active tool's name, then a row per gesture or key, the
  gesture first in a column ("Drag  select in a box", "Ctrl+Z  step back"; while flying or
  walking, the camera's keys). The selection bar is on the viewport's
  bottom edge, centered or beside the open command's panel (above it in a narrow window),
  over the instructions where they meet, with toasts above it. Plugins' messages in passing (`say`:
  "Copied 3 splats") show in one toast that the next replaces.
- **The bars float over the viewport**: the options bar beside the tools rail, as wide as the
  active tool's options (Whole Gaussian among them as an icon); the view bar at its top
  right, over the view cube, with the splat rings, Mip filter, view cube, axes, grid and
  projection, which the View menu has too. The rail's Controls, Frame Scene and camera buttons are gone:
  Controls is in Help (F1), framing and the standard views are in View, the fly speed is
  in Preferences.
- **Preferences** (Edit ▸ Preferences, Ctrl+,) holds the theme and the navigation
  settings: fly speed, eye height, look and orbit speed, zoom to the cursor, smoothing
  and inverted look.
- **A changed value in a section has ↺ at its line's end** (the Scene's lighting and Units,
  a layer's Placement, Look and Light): its tooltip says the default, and a click sets it
  back as one undo step. **The dot on a section's row resets the whole section**, as ↺
  under the pointer. They replace Placement's Reset transform, Look's Reset color and
  Units' Clear. **An on/off toggle on a section's row has a badge while it isn't at its
  default** (Sun, Relight, Contact Shadows, a layer's casts, receives and relit), and its
  tooltip says the default. **Commands' settings have ↺ too**, against the
  command's defaults (their checkboxes and choices included), and lay out as sections' values do, so they fit a narrow column; so do
  a crop volume's shape, a kept measurement's points and its readout.

- **The sections fit a narrow column**: sliders take the room their line has, a section's
  labels take the width the widest needs, a slider or X, Y and Z fields go under their
  label when the column is too narrow for them beside it, and nothing is drawn past the
  column's edge over the viewport.

- **Splats to Mesh's Other shown splats block works on a whole layer too**: with nothing
  selected, the active layer is meshed with the other shown layers' splats blocking, so
  the checkbox no longer needs a selection.
- **Update works after a command's result changed what it ran on**: after Splats to Mesh,
  whose mesh becomes the active layer and hides the splats, Update was disabled, as
  nothing was selected. It now asks the command again once the result is undone, and
  runs on the selection the result was made from. Splats to Mesh keeps its settings for
  those splats (the capture's views) while its mesh is active, and its last mesh's cell size is an icon on the Cells line rather than a button that
  squeezed the Count slider.

### Plugin API

- **`Panel::action`'s reason it can't run is asked again for Update** after the result is
  undone, on the document without it; with the result there it's left out.
- **Breaking: `ToolAction::SetSplatColors` is `SetSplatColors { colors, by }`**, `by`
  the context's `Asker`: **a panel's splat colors go once it isn't open**
  (`OverlayContext::is_open`), as a preview, since undo can't take them back. A tool's, a
  menu item's or a frame hook's stay. The example's Height Filter colors the splats again
  when it opens with "Color by height" ticked; a sandboxed panel's colors (from its
  `update` or the answers to what it asked) come back when it opens.
- **`widgets::value_line`** lays out one value of a section: its label, its widget as wide
  as the line allows, and ↺ while it isn't at its default. **`widgets::xyz_line`** and
  **`xyz_header`** do X, Y and Z fields the same way, with ↺ when given a default.
- **`Panel::can_reset` and `Panel::reset`**: a section that can reset has its row's dot
  reset it.
- **`widgets::labeled_line`** lays out a line as `value_line` does for what has no default
  (a readout, a size taken from the scene), and **`widgets::on_off`** says a switch's
  default for a value line's tooltip. **`widgets::checkbox_line`** puts a checkbox on a
  line of its own with ↺, named for the checkbox ("Reset Unlit").
- **Breaking: the kit's `splat_style_ui` and `variation_ui` take the panel's defaults**,
  with each value as a `(value, default)` pair, and show ↺ against them:
  `splat_style_ui(ui, (&mut style, default_style), (&mut jitter, default_jitter))`;
  `splat_style_ui` takes no id any more.
- **`widgets::icon_toggle_default`**: a row's on/off toggle with a default, marked while it
  isn't at it.
- **Breaking: `Busy` has a `preview` field**: the command with handles whose preview
  shows. Edits (`ctx.edit`, `edit_named`, `commit_transform`) asked meanwhile from any
  context but that command's are dropped, and `can_edit()` is false there. Build a `Busy`
  with `..Busy::default()`.
- **Breaking: the lighting is the document's** (`Snapshot::lighting`, `gw_core::lighting`;
  `gw_plugin_api::LightingSettings` re-exports it). `EditorContext::lighting_mut` is gone:
  change it with `Edit::SetLighting`, previewed with `EditorContext::preview_lighting`
  while dragged. `Scene::lighting` is gone: a project reader calls
  `Document::set_lighting`. `EditorContext::new` takes no lighting.
- **`widgets::icon_toggle_help` and `icon_value_help`**: an icon toggle whose tooltip says
  what it does under its name, in one card, like the rails' (a further `on_hover_text`
  shows as a second card under the first); `widgets::help_tooltip(title, help)` draws
  such a tooltip for other widgets.
- **`Panel::selection_bar(ctx)`**: a dialog that works on the selection gives a `BarButton`
  while it fits, and the selection bar suggests it, opening its panel.
- **Breaking: the environment map is the document's too** (`Snapshot::environment`).
  `EditorContext::set_environment` and `ToolAction::SetEnvironment` are gone: set it with
  `Edit::SetEnvironment`. `Scene::environment` is gone: a project reader calls
  `Document::set_environment`. `EditorContext::with_environment` is gone (the context reads
  the document's). `HdrImage`s are equal when their ids are.
- **`Panel::handles` starts no drag while `can_edit()` is false** (a job runs, a project is
  saved): draw the handles, but return `false`, as the built-in ones do.
- **`LightingSettings::sun_direction` and `point_sun`**: the sun's world direction from its
  azimuth and elevation, and back, for the scene's up (`CameraFocus::up_frame`). The kit's
  **`overlay::pointer_ray`** is the line through the scene under a point of the viewport.
- **`ActiveObject::Measurement`**, a kept measurement, with `AppliesTo::MEASUREMENTS`
  for its sections. The document keeps them
  (`Snapshot::measurements`, `gw_core::measure`), changed by `Edit::AddMeasurement`,
  `ChangeMeasurement` and `RemoveMeasurement` (not yet for sandboxed plugins);
  `Edit::MoveScene` moves them, and `DocumentParts` has a `measurements` field.
- **Breaking: the selection lies in the active layer only.** `Edit::Select` and
  `Edit::SelectFaces` act there (with `Set`, what's selected elsewhere is deselected):
  to select in another layer, `ctx.set_active_layer(layer)` first, which clears the
  selection as an undo step of its own. A crop change (`LayerChange::Crop`) deselects
  the splats it cuts away. `gw_render::SelectionRequest` has a `layer` the GPU hits only,
  filters (`SelectionShape::Attributes`, `Shader`) too, and `ctx.request_histograms`
  counts the active layer's splats.
- **`gw_plugin_kit::active_splat_layer` and `active_mesh_layer`**: the layer a command
  works on when nothing is selected, the active object's; `None` with the Scene or a
  measurement active, which have none, or a layer of the other kind.
- **Breaking: the kit's `widgets::active_mesh_layer(ui, doc, hint)` is
  `widgets::mesh_layer(ui, doc, index, hint)`**: pass `active_mesh_layer(ctx)` as `index`.
- **Breaking: the kit's `Flip` and `SceneMove::flip` are gone**, with the Flip buttons
  they drew: level again instead.
- **`Panel::handles`**: a section gives the active object handles in the viewport,
  drawn and dragged whatever tool is active; while the pointer is on one, the tool sees the
  viewport as not hovered. **`ActiveObject::CropVolume`** is a splat layer's crop volume,
  and **`AppliesTo::CROP_VOLUMES`** a section's for it.
- **`EditorContext::layer_preview`**: a layer as previewed so far this frame, for
  handles that follow what the tool drags.
- **`MenuItem::role`** puts a menu item on the tools rail, in its role's group after the tools,
  as a one-click action with **`MenuItem::icon`**.
- **Breaking: a crop's volumes are turned on and off one by one**: `Crop::enabled` is
  `CropVolume::enabled`, `Crop::is_on` says whether any is on and `Crop::volumes_on`
  lists them. `Edit::ApplyCrop` deletes what the volumes that are on cut and keeps the
  ones turned off. Build a `CropVolume` with `..CropVolume::around(..)`.
- **Breaking: `EditorContext::set_status` is `EditorContext::say`**, and
  `ToolAction::Status` is `ToolAction::Say`: it (and a sandboxed plugin's `status`) says
  its message in a toast that the next one replaces, as there's no status bar; `Tool::hint` and `Tool::keys`
  show in the instructions at the viewport's lower right, under the tool's name, a row
  each for the hint's parts written `gesture: what it does` (a part without `: ` says
  the tool's state, under its name).
- The bars float over the viewport, within a tool's `ToolContext::response` rect: a tool
  that draws under the pointer (a brush's ring) checks `response().contains_pointer()`,
  which is false over them.
- **Breaking: `Menu::Splats` is gone**, with the Splats menu: use `Menu::Edit`, or a
  command panel for an item with settings. Sandboxed plugins' `splats` menu items are
  listed in the Edit menu.
- `Panel::action` and `Panel::run_action`: a command's main action as a `CommandAction`
  (label, hint, why it can't run, result line), which the app draws at the bottom of the
  command panel beside `Close  Esc`, then Update once a setting changes (the app compares
  `Panel::save_settings` with its value at the run). A live command, whose result follows
  its settings, has none and draws what else it needs, above the panel's Close.
- **Breaking: `Panel::is_dialog` and `Panel::in_properties` are gone**: a panel says what
  it is with `Panel::kind`, a `PanelKind`: `Page` (the default), `Section(Section)`,
  `Command(Role)` or `Outliner`. Commands open in the command panel at the viewport's
  lower left, beside the sections, and don't float while the panels are hidden.
- `PanelJob::is_running`, for an action's `why_not` while its job runs.
- **Breaking: `PanelJob::ui` is gone**: call `PanelJob::poll`, which follows the job
  without drawing it. The app shows a job's progress and Cancel in one place, a command's
  in its panel, any other in the top bar.
- What a command's run says it made (its job's message, `say` or a
  `Notice::Done`) shows in the command panel's header rather than a toast.
- `Tool::action` and `Tool::run_action` make a tool a command with handles: its main
  action as a `CommandAction`, drawn in the command panel with the tool's `options_ui`,
  `Cancel  Esc` and the action's button with `Enter`; either leaves the tool for the one
  before. `CommandAction::why_not` shows under the disabled button.
- Sections: `Panel::summary` (a fact at the row's end), `Panel::edited` (a
  dot while not at its defaults), `Panel::row_ui` (icon toggles on the row) and
  the `Section` in `PanelKind::Section`: its `SectionGroup`, its order in it, and the
  objects it `AppliesTo`, a set of kinds of object joined with `|`
  (`AppliesTo::LAYERS | AppliesTo::MESH_NODES`), whose field is private so that kinds
  added later are only new constants. `Section::default()` is Information, after the
  built-in ones, for every layer, with nothing on its row.
- The active object: `ActiveObject` (the scene, a layer or a node of a mesh layer),
  `EditorContext::active_object` and `set_active_object`, with `AppliesTo::MESH_NODES`
  and `AppliesTo::SCENE` for their sections.
- **Breaking: `ToolAction::SetActiveObject`**: only code that matches on `ToolAction`
  needs a new arm.
- Panels show in the app's column: a section among the active object's sections, a
  dialog or any other panel opened in their place. `OverlayContext::is_open` follows:
  a section is open while the sections show. `EditorContext::show_panel` on a section
  the active object doesn't have makes the active layer, or else the Scene, active.
- Roles: `Role` (Select, Transform, CleanUp, Color, Measure, Create, and More for what
  fits none), given by `Tool::role` and `PanelKind::Command`, places tools and commands
  on the rails; `PanelKind::Outliner` marks the panel at the column's top. Sandboxed plugins'
  `tool-group` and `category` give their roles, or for a tool the new `roles` export
  (WIT 0.2.3): `tool-roles` lists a role by tool id, any of the seven
  (`Plugin::tool_roles` in the SDK), and `menu-item-roles` puts menu items on the rail
  too, each with a role and an icon (`Plugin::menu_item_roles`). The example's Erase Brush
  is Clean up, its Tape Measure Measure, and its Delete Faint Splats is on the rail in
  Clean up.
- **Sandboxed plugins set the lighting and keep measurements** (WIT 0.2.3): the
  document's `setting` reads the lighting a value at a time by name
  (`lighting.sun-elevation`, ...; the WIT file lists them), and `editing.set-setting`
  sets one, the settings with one label in a row one undo step. `measurements` reads
  the kept measurements, `add-measurement`, `change-measurement` and
  `remove-measurement` edit them (a record with its kind by name). The example's Golden
  Hour lights the scene with a low, warm sun, and its Tape Measure keeps what it
  measured on Enter.
- **Sandboxed plugins make several edits one undo step** (WIT 0.2.3): the edits asked
  for while a step is open (`editing.open-step`, named by its label) are one undoable
  edit; the step closes when its handle is dropped or the call returns, and `cancel`
  takes its edits back. The example's Scale to Meters moves the scene and sets its
  units in one step, as Set length does.
- **Breaking: `Tool::group`, `ToolGroup`, `Panel::category` and `PanelCategory` are
  gone**: give `Tool::role` and `PanelKind::Command` instead, `PanelKind::Outliner`
  for the outliner and `Panel::icon` for a panel's icon.
- **Breaking: `gw_plugin_kit::trs` is gone**: its Position, Rotation and Scale fields
  are the Transform plugin's own, as no other plugin shows them. A plugin that used them
  keeps a copy of `crates/plugins/transform/src/trs.rs`.

## 0.6.0 (2026-12-02)

### Added

- **Bake Lighting** (Lighting panel, under Relight splats) bakes the relit look of the
  shown relit splat layers into their splats' colors: the new light, sun shadows, sky
  occlusion and contact shadows, exposure and tone mapping, so the scene looks the same
  in other splat viewers and in what's exported, as meshes baked with Mesh to Splats do.
  Each splat gets colors from all around (as many SH bands as the scene has), fitted
  closest on the side facing the open sky where sky occlusion tells which that is. The
  layers then have Relit off, Light baked in on and their color adjustment reset (it's
  baked in too); the panel says so before, and one undo takes it all back. Hidden and
  locked splats of those layers are baked too.
- **Nodes of mesh layers can be picked and moved.** The Transform Nodes tool picks the
  node seen where it's clicked (a part of a glTF scene, say a car's wheel) and moves,
  rotates or scales it, with the nodes under it, with a gizmo at the middle of what moves
  or at the node's origin (the tool's Pivot, remembered between sessions). The Outliner
  highlights the picked node, unfolding the tree to it, and picks one when its row is
  clicked; under the tree, it edits the picked node's position, rotation and scale
  relative to its parent. Each change is one undo step. The default layout gives the
  Layers and Outliner card more of the right column.
- **The environment map is remembered between sessions** (on the desktop): one read
  from a file lights the scene again at the next start, unless a file is opened from the
  command line. Projects keep embedding their own.
- **Separate**, a selection tool that selects an object apart from what it rests on (a
  bag on a floor), where color alone can't. Drag over the object, Ctrl+drag over its
  surroundings, and the object's side becomes the selection, split where the surface
  turns, creases or changes color. More strokes fix what's missed; each split is one
  undo step, which takes its strokes back with it. How much each kind of difference
  counts (color, lightness, orientation, creases, size, opacity) is set under the
  tool's options.
- **Select Linked, Grow Selection and Shrink Selection** (Edit menu, or Ctrl+L, + and
  −; Ctrl with + and − still zoom the interface, and in a browser the page): selections that follow which splats touch, rather than their colors.
  Select Linked adds every splat linked to the selection through touching splats: a
  floater's whole island, or the whole scene, which inverted is every floater apart
  from it. Grow adds the splats touching the selection; Shrink deselects the selected
  splats touching unselected ones. The first of them finds which splats touch in the
  background; the others reuse that until the splats change.
- **Painting mesh faces shows the stroke while it's made**, as painting splats does:
  the faces it has touched so far take the paint at the brush's strength (the falloff
  shows once the stroke ends).

### Changed

- **Levelling takes the side the floor is seen from as up**, in the Level tool and the
  Transform panel's Level Scene, rather than the side nearer the scene's up axis: a
  scene whose up axis is set wrong (a Z-up scan with −Y up, say) no longer comes out
  upside down half the time. A **Flip** button after levelling turns the scene over
  about the floor, for a floor seen from below.
- **Alpha-masked meshes cast their cut-out shapes**: leaves, fences and grilles shadow
  as the mesh pass draws them, in the sun's shadows, contact shadows, the relit splats'
  maps and the mesh-to-splat bake, rather than as solid quads.
- **Softer sun shadow edges on meshes**: the shadow map is filtered over a few texels,
  so edges fade instead of stepping along its texels.
- **Moving faces of big meshes previews smoothly.** While the gizmo is dragged, only the
  faces along the selection's edge (and those soft selection bends) are made anew each
  frame; the rest are drawn from the mesh already on the GPU, the selected ones moved
  with the gizmo's transform.

### Fixed

- **Splats baked from meshes no longer take the exposure twice.** Mesh to Splats bakes
  the exposure into the splats' colors, and the viewport then exposed them again, as
  it does captured splats: with the exposure off 0 EV, they came out too bright or too
  dark next to the mesh they were baked from. Their layer now says the light is baked
  in (Layers panel: **Light baked in**), and such layers show as they are, without
  exposure or contact shadows. Projects keep the setting.
- Selected mesh faces lost their highlight while a move of them was previewed: while
  the gizmo was dragged, and until the Transform panel's values were applied.
- Normal-mapped meshes in mirrored nodes (a negative scale) were lit as if their
  bumps were turned inside out.

### Plugin API

- **Breaking: `ToolAction::BakeLight`** (`EditorContext::bake_light`, with a
  `BakeLightRequest`) bakes relit splat layers' look into their colors: add it to
  exhaustive matches on `ToolAction`.
- **Breaking: `Edit::RewriteSplats`** is `SetSplats` for every splat named that isn't
  deleted, hidden, locked or cropped ones too: add it to exhaustive matches on `Edit`.
- **Breaking: `LayerChange::LightBaked`** sets the new `Layer::light_baked`: add it to
  exhaustive matches on `LayerChange`, and the field to `Layer` literals that don't
  end in `..`.
- **Breaking: `SceneMove::level` takes the normal's sign as given**, turning a normal
  that points down the scene over, rather than picking the sign nearer up: pick the
  floor's up side first, with `scene_setup::floor_up` (toward the eye it was seen from).
  `SceneMove::flip` turns a level scene over about its floor, and the kit's `Flip` is
  the button for it after a levelling.
- **`Snapshot::splats_revision`**: like `revision`, but changed only by changes to
  the splats themselves or the layers they're in, not by selecting, hiding or layer
  settings: data derived from the splats alone can be kept until it changes.
- **Edits as data**: `gw_core::Edit`, plain data saying what to change (select, hide,
  lock, delete, move the selection, add, change, order and merge layers, paint, deform,
  crop, ...), handed to the app with `ctx.edit(name, edit)` and applied to the document
  as it is then (`History::apply`). An edit made against a document that an undo has
  since shortened is refused. `gw_core::assert_edit_undoes` tests one. See
  `docs/plugins.md`, "Editing the document".
- **Breaking: `ToolAction` has an `Edit` variant** (what `ctx.edit` hands the app): a
  plugin that matches on `ToolAction` needs an arm for it.
- **Breaking: `Tool::take_pending` hands over an edit**: it's given the document and
  returns `Option<Named>` (`Named::new(name, edit, doc)`) instead of a command.
- **Jobs hand over edits**: `JobOutput::edit(name, edit)`, made against the document as
  it was when the job started. `JobOutput` has a new
  field, so build it with `..Default::default()` or `..JobOutput::edit(..)`, as its
  docs say.
- `Edit::MergeSplats` merges groups of splats into one each (Decimate makes one), and
  `SplatCloud::sh_rest_means` averages groups' higher SH. `gw_op_decimate::DecimateSplats`
  is no longer a command: `edit()` makes its edit.
- The built-in plugins make their edits as `Edit`s, which gained `SplitOffFaces`,
  `PaintFaces` and `SetSplats` (with `SplatValues`), and `LayerChange::settings_of`.
  `ctx.edit_named` hands over an edit made against an earlier document.
- **Breaking: `Tool::receive_hits` returns the edit to make** as `Option<Named>`
  (`Named::new(name, edit, doc)`), not a command.
- **Breaking: `gw_core::selection` is private**: its items are at `gw_core`'s root
  (`gw_core::rasterize_polygon`, `gw_core::SelectionMode`).
- Sandboxed plugins' edits are `Edit`s too, made against the document their call
  saw: one that an undo since made stale is refused, as a compiled-in plugin's is.
- **Sandboxed plugins edit layers and the scene** (WIT 0.2.2): `editing` gains
  `remove-layer`, `duplicate-layer`, `move-layer`, `merge-layer`, `set-layer-name`,
  `set-layer-transform`, `set-layer-relit`, `apply-crop`, `reduce-sh`, `move-scene`,
  `set-units`, `move-selection` (an edit, so it works in a job), `merge-splats`,
  `paint-splats` (with a `paint` resource, a setter per setting of the Paint brush),
  `deform` (by a lattice, as the Lattice tool does), and `select-set` and
  `change-set-states` (all splats, the selected or unselected ones, a layer's, or a
  mask). Plugins built for 0.2.0 and 0.2.1 still load. `Lattice::from_parts` builds a
  lattice from what it reads back. `scene_setup::set_length` returns an
  `Edit`, and `crop::cut` says which splats applying a crop deletes.
- **Sandboxed panels ask the GPU** (WIT 0.2.2): `requests.ask-hits` (the splats a
  filter keeps, without selecting them) and `ask-values` (a number per splat), asked
  for from a panel's `update`, return an id; the answer comes to the new `answering`
  export's `answered`, which reads it with `requests.hits` and `values` and answers as
  `update` does. The SDK has `Plugin::answered`, `read_hits` and `read_values`.
- **Sandboxed plugins hear when their jobs end** (WIT 0.2.2): `requests.ask-job-ended`,
  called after `start-job` from a menu item, panel or tool, returns an id that
  `answered` gets once the job's edit and GPU work are made; it reads how the job ended
  with `requests.job-ended` and what the job handed back with `job-control.hand-back`
  through `requests.job-result` (`read_job_result` in the SDK).
- **Sandboxed menu items and tools ask the GPU** (WIT 0.2.2): `requests.ask-hits` and
  `ask-values` work from `run-menu-item` and a tool's `input`, `key`, `picked` and
  `gizmo-moved` too. Every answer comes to `answered` whether or not the panel that
  asked is still shown, or the tool still active.
- **Sandboxed plugins read the layers' order and crops** (WIT 0.2.2): the document's
  `layer-order` (bottom to top, what `move-layer` means by above and below) and
  `layer-cropped` (whether `apply-crop` has a crop to apply).
- **Sandboxed tools redraw their marks without a call of their own** (WIT 0.2.2): a
  plugin that exports the new `tool-marks` interface is asked for the active tool's
  marks (`marks`, with the camera) when it's picked and after each change to the
  document or the plugin, such as `answered`; `Plugin::marks` in the SDK. Box Select
  3D shows its count by the box.
- **Sandboxed plugins in Go**: `plugins/wasm-go` is a menu item and a panel written in
  Go and built with componentize-go, on the desktop and the web. `docs/plugins.md`,
  "Other languages", says what a plugin in another language needs: a world of its own,
  the lent document dropped before a call returns, errors as results, and the manifest
  added after the build.
- `gw_plugin_kit::trs`: the Transform panel's Position, Rotation and Scale fields
  (`trs_fields`, `gizmo_fields`, `TrsFields`), for plugins' own transform sections.
- **Breaking: edits are the only way to change the document.** `ctx.execute`,
  `ToolAction::Execute` and `JobOutput::command` are gone, and `gw_core::Command` and
  the commands (`SelectionChange`, `AddLayer`, `SetLayer`, `Batch`, `TransformSplats`,
  `transform_command`, `FaceChange`, `ReduceShBands`, `plugin_data::DataOwner`, ...)
  are private to `gw-core`, which makes them from edits: hand over an `Edit` with
  `ctx.edit` or `JobOutput::edit` instead (`SetLayer` is `Edit::ChangeLayer` with the
  part that changes, `Batch` is `Edit::Batch`), and test it with
  `gw_core::assert_edit_undoes` rather than `assert_undoes`. `History::execute` is gone
  too: `History::apply` takes a `Named` edit. `Splats::mask_within` leaves out hits
  past the last splat.
- **Breaking: plugins ask the GPU with `ctx.ask` and get the answer in `answered`.**
  `ctx.ask(id, request)` takes a `RequestId::new()` and a `Request` (`Pick { at }`,
  `Hits(filter)`, `Values(shader)`); the app calls the asking tool's or panel's
  `answered(id, answer, ctx)` with an `Answer` (`pick()`, `into_hits()`,
  `into_values()`) and an editor context. `ctx.pick`, `ctx.run_filter`,
  `ctx.compute_values`, `PickHandle`, `HitsHandle`, `ValuesHandle`,
  `StrokeUse::Handle`, `ToolAction::Pick` and `ToolAction::ComputeValues` are gone:
  ask instead of keeping a handle, and move the polling of it into `answered`. The kit's
  `SurfacePicker` and `PlanePicker` have an `answered` to forward to. Menu items get no
  answers; frame hooks get theirs in `FrameHook::answered` (`Asker::Hook`), for work
  no tool or panel waits for, such as the end of a job a menu item started.
- **Breaking: `JobOutput::then` is `JobOutput::hand_back`**, whose closure gets no
  editor context (`FollowUp` is `HandBack`, the field `follow_up` is `hand_back`):
  put the job's result in a kit `Slot` there, and do what needs the context (GPU work,
  the environment) in `answered`, asked for with `ctx.ask(id, Request::JobEnded(handle))`
  on the handle `run_job` returned; `Answer::Job` says how the job ended.
- **Breaking: sandboxed plugins get the same WASI on the desktop as on the web**:
  stderr (to the log), clocks, random numbers (secure ones from the system, the
  browser's on the web) and a filesystem with no folders, nothing else. On the desktop
  too, a wait (`std::thread::sleep`) returns at once, opening a file (`std::fs`)
  fails, and a plugin that imports `wasi:sockets` (`std::net`) no longer loads. A
  plugin that runs on the web needs no change; one that doesn't should drop what it
  uses of those.

## 0.5.0 (2026-11-27)

### Added

- **File → Close** (Ctrl+W on the desktop; the browser keeps it for its tab) closes the
  scene, back to the welcome screen, asking first if there are unsaved changes. Files
  dropped on the window then open rather than being added as layers.
- **Cut, Copy, Paste and Duplicate work on mesh faces.** The selected faces of each
  mesh layer are pasted as a layer of their own, with the settings and transform of the
  layer they came from, and selected, ready to move; selected splats and faces are
  copied together.
- **Decimate refines what it merged** (Refine, on by default): after merging, the splats
  kept are trained on the GPU against views of the splats before merging, so that
  colors (a merged splat's were an average), opacities and shapes settle where splats
  overlap, as Mesh to Splats refines its bake. The views are from all around, closer in,
  and from the cameras of the layer's capture that still see its splats; the message
  says how close the result came on views held out of the training. Steps and view size
  are under Advanced.
- **The Controls window (F1) lists the active tool's keys**, and which of the app's
  shortcuts a key takes the place of while the tool is active. The status bar and the
  tool strip's tooltips name them after the tool's hint.

### Changed

- **Splats draw faster.** The viewport draws them front to back, and leaves out the
  splats behind pixels those in front have already made opaque: on a 12-million-splat
  scan at 2560×1440, the draw takes about a third less time, and close up, where splats
  pile up, two fifths less, for the same image. While the view moves, they're sorted
  in half the passes, by depths fitted to the range in view, and faint splats are drawn
  only as far out as they show (a splat fades under a 255th of its color well inside its
  outline).
- **Decimate keeps small details.** Merges are chosen by how much detail they lose: the
  colors merged away and how much larger the merged splat is than the ones it replaces,
  counted per splat rather than by how much each covers. Small splats, which a trained
  scene has where it has detail, are no longer merged first for being small, and flat,
  even areas give up more of theirs: on a scanned porch decimated to a quarter, close-ups
  of small objects come out about 2 dB closer to the original, and whole views about
  1 dB. Mesh to Splats merges its oversampled bake the same way.
- **Mesh to Splats bakes the shade of the scene's splats.** Splat layers that cast
  contact shadows block the sun and the sky in the bake as they do for meshes in the
  viewport: an object baked under a captured tree or inside a captured room comes out
  as dark as the mesh is shown there, rather than lit as if in the open.
- **Mesh to Splats lights both sides of leaves, sheets and signs.** On open surfaces
  with a double-sided material, the splats' backs are lit as the viewport lights back
  faces, rather than mirroring the front: a leaf in the sun is dark underneath. Closed
  surfaces keep the mirror, as their insides are never seen.
- **Baked splat colors are fitted closest where the splats are seen face on.** A flat
  splat hardly shows edge on, so the fit to its view-dependent colors weighs each
  direction by how large the splat shows from it: highlights and the turn from a lit
  front to a shaded back come out closer to the mesh.
- **Mesh to Splats refines by default, against a fresh view every step.** Refine
  (training the splats against views of the mesh) is on, for 1000 steps, and each step
  sees a view of its own, half of them from all around and half from closer in: trained
  against more views, the splats look right from more places than those views, above
  all from close up. Views are drawn as they're needed, so more of them take no longer.
  The Refine views and Close-up views settings are gone, as the views follow the steps.
- **A refine's reported result counts every splat.** Its last measurement could run out
  of room for the splats' overlaps after training had grown them, leaving some out and
  reporting less than it gained.
- **Splats draw much faster in scenes whose files keep them in no spatial order.** Files
  and projects are put in Morton order as they open (neighbours in space are neighbours
  in memory), so the draw, which reads the splats in depth order, reads far less memory:
  about half the time on a 12-million-splat scene. Splats added to an open scene (baked,
  pasted, filled, made by a primitive or a plugin) go in in that order too. A splat's
  drawn record also holds its depth, read in the same place.
- **Relighting and contact shadows work out their maps faster.** Splats are drawn into
  the sun's shadow map, the sky directions' maps and the surface image of depth-limited
  selection as one triangle each, only as far out as they count, rather than as an
  instanced quad (much slower on AMD GPUs): sky occlusion takes about 40 % less time a
  frame. While something is dragged (a gizmo moving splats, a mesh), contact shadows and
  sky occlusion wait for it to stop instead of starting over every frame.
- **Meshes with contact shadows draw faster.** Opaque meshes are drawn near to far, by a
  shader of their own apart from alpha-masked ones: a shader that can cut pixels away
  keeps the GPU from skipping hidden ones, so each hidden pixel took all of contact
  shadows' sky lookups too. With a few meshes over each other, the mesh pass takes less
  than half the time.

### Fixed

- **A long Paint stroke over a big scene no longer stalls the app.** Ending it weighed
  every splat it hit against every segment of the stroke, one after another: on millions
  of splats, seconds natively and longer on the web. Each splat is now measured against
  the segments near it, on all cores.
- **Faces collapsed to a point are no longer painted or brush-selected from anywhere.**
  A face whose corners meet counted as under the brush wherever the stroke was.
- **Projects keep which mesh faces are hidden, locked and selected**, as they do for
  splats: hidden faces showed again when a project was reopened. Older versions open
  these projects with every face shown.
- **Mesh to Splats leaves hidden faces out.** It baked a mesh layer's hidden faces too,
  and they cast shadows in the bake; the splat count was also worked out from their area.

### Plugin API

- **Breaking: `Tool::options_ui` takes an `EditorContext`**, as a panel's `ui` does, so
  a button in the options bar can make its edit there rather than leave a flag for
  `update`: add `ctx: &mut EditorContext<'_>` (or `_ctx`) to your `options_ui`.
- **Breaking: `EditorContext`'s state is read through methods**, so it can change
  inside without breaking plugins: write `ctx.document()`, `ctx.counts()`,
  `ctx.camera()` and so on for the fields of the same names, and `ctx.selection_mut()`,
  `transform_mut()`, `lighting_mut()` or `view_settings_mut()` to change those settings.
  A `_mut` borrows the whole context, so read what else you need before it. Code that
  makes a context in the app's place (tests) lends the rest with `with_environment`,
  `with_counts` and the other `with_*` methods.
- **Breaking: `ToolContext` and `OverlayContext` are read through methods too**:
  `ctx.ui()`, `response()`, `painter()`, `scene()`, `view()` and, on an `OverlayContext`,
  `document()`, `rect()` and `is_open()` (for `open`). Code that makes one in the app's
  place builds it with `ToolContext::new` or `OverlayContext::new` (then `with_open`).
- **`EditorContext::notify(notice, message)`** shows a notice (`Notice::Done`, `Info`,
  `Error`) at the viewport's corner and in the status bar, as the app's own are.
- **`EditorContext::set_tool(name)` and `EditorContext::active_tool()`** pick a tool by
  name and say which one is active, so a panel can start a tool and a tool hand off to
  another.
- **Breaking: `ToolAction` gains `Notify` and `SetTool`**: only code that matches on
  `ToolAction` needs new arms.
- **Plugins hear what happens: `on_events(events)`** on `Tool`, `Panel`, `MenuItem` and
  `FrameHook` is called at the start of a frame with the `AppEvent`s since the last
  one (a scene opened or closed; an edit made, undone or redone, by name; a project
  saved; another tool picked), whether or not the part is shown or active.
- **The kit's `Slot<T>`** hands a job's result back to the panel that started it (put in
  `JobOutput::then`, read in `ui`), and **`PerEdit<V, K>`** keeps a value worked out from
  the document until the document changes.
- **`Tool::keys` lists the keys a tool reads**, each a `ToolKey` saying what it does:
  the app names them after the tool's `hint` in the status bar and the tool strip's
  tooltip, and in the Controls window (F1), where a key the tool claims also says which
  of the app's commands it takes the place of. Leave keys out of `hint`. `claim_keys`
  can take only the keys `keys` marks `claimed()`: the app gives others back to its
  shortcuts and logs a warning. Sandboxed tools' keys are listed in the Controls window.
- **`RefineRequest::cameras` takes any number of views** (at most 128 before), so
  that each step can have a fresh one; one in eight, at most 32, is held out.
- **`SplatCloud::morton_order` and `permute`, `Document::morton_order` and
  `permute_splats`** put splats in Morton order of their positions. The app does so
  with every file it opens, so splat indices hold only while a document is open: don't
  save them in plugin data.
- **`AddLayer` puts the splats it adds in Morton order**: the new layer's splats aren't
  in the order of the cloud handed to it.
- **Sandboxed plugins read layers, states and the scale** (WIT 0.2.1): the document's
  `layers` (name, splats or meshes, shown, removed, transform), its `active-layer`, each
  splat's `layer-of` and `states` (selected, hidden, locked, deleted), and
  `units-per-meter`. Plugins built for 0.2.0 still load.
- **Sandboxed plugins ask the app and hear events** (WIT 0.2.1): `app-control` (`notify`,
  `set-tool`, `set-active-layer`, `move-camera`), `editing`'s `set-layer-visible`,
  `commit-transform` and `set-plugin-data` (with `document.plugin-data`), and an `events`
  export (`on-events`) that hears what the app's `AppEvent`s say, by kind names. The SDK
  adds `Plugin::on_events` and `AppEvent::happened`.
- **A sandboxed plugin's stderr goes to the log on the desktop too**, as on the web: a
  warning a line, tagged with the plugin's file name, rather than straight to the
  console. The desktop app shows the plugin host's warnings by default.
- **Jobs can train splats to look like others: `JobOutput::refine(SplatRefine::new(parts,
  then))`.** The app trains each `RefinePart`'s splats on the GPU against views of its
  target splats from the part's `RefineRequest`, then `then` makes the job's output from
  what came of them (`Refined`).
- **Breaking: `JobOutput` gains `refine`**: only code that builds a `JobOutput` without
  `..Default::default()` needs it (`refine: None`).
- **The kit's `views`** places a refine's cameras: `cameras_around` a box and
  `cameras_closer` in, keeping out of a `Surface` of a mesh or of points such as splat
  centers.

## 0.4.0 (2026-11-23)

### Added

- **Splats to Mesh: Close openings** (in Advanced), by count of cells or by size in scene
  units. Openings into a closed-off space, such as the gaps around a house's windows,
  stay closed up to about twice this wide, so the inside is filled, without joining
  surfaces elsewhere the way a wider Close gaps does (a railing's bars). Until now, how
  wide such openings could be depended on the cell count and on the size of what was
  meshed, so fine cells or a small part (a porch at 7 mm) left the inside hollow.
- **Splats to Mesh: Simplify by size**, in scene units, besides in cells. In cells, the
  fine cells thin parts such as railings need kept flat areas just as finely cut (twice
  the cells, about 4 × the triangles); by size, finer cells keep more triangles only
  where they show more shape. The simplifier also places merged vertices where they
  change the surface least, rather than at an end or the middle of the edge.
- **Splats to Mesh: Other shown splats block.** With a selection, it meshes the selected
  splats while the other shown ones shape the surface without being meshed themselves:
  splats plugging a window keep the inside from being carved out, and a part meshed with
  the rest of the scene shown matches the whole scene's mesh, cut open at the part's edge.
- **Splats to Mesh simplifies the rim** where other shown splats blocking cut the mesh
  open: smoothed and simplified along itself, rather than kept with every vertex of its
  zigzag. "Keep the cut exact" keeps it as before, so a part meets a mesh of the rest
  made the same way.
- **Mesh to Splats: Oversample** (4× by default) bakes that many times as many splats,
  then merges neighbouring ones down to the count asked for, as Decimate does, in the
  same job and undo step: flat, even areas end up with fewer, larger splats, and edges
  and texture detail keep more, smaller ones.
- **Mesh to Splats: Refine** (experimental) trains the baked (and merged) splats against
  views of the mesh lit as baked, on the GPU, in the same job and undo step, so that
  drawn together they match the mesh more closely: where splats overlap, their colors
  and opacities settle, and edges and silhouettes sharpen. When it's done, the job's
  message says how close it came. Steps, views and their size are under Advanced. The
  views are sized to the splat count, up to View size: lowering it makes refining
  faster, but at high splat counts the result gets worse and can turn see-through. Besides
  views from all around, it trains on close-up views spread over the surface (Close-up
  views), which keep the splats from looking shrunk from close by: trained only from a
  distance, they sink into the surface to look sharp from there. It needs about 1 GB of
  GPU memory per million splats.

### Fixed

- **Splats to Mesh fills a closed-off inside in every tile.** At fine cell counts (around
  900 and up), an object whose inside is closed off apart from small gaps, such as a
  house with gaps around its windows, could keep an inner shell in some parts and not in
  others, split along straight lines. The tiles a mesh is made in each carved out the
  inside through gaps the rest treated as closed.
- **Capture views no longer open up a closed-off inside.** With "Use the capture's
  views", what the photos saw through such gaps (the rooms behind a house's windows)
  was carved out, giving the inside a surface. The inside now comes out the same with
  the views or without; they still place the surface, remove floaters and fill thin
  spots.
- **Mesh to Splats no longer bakes curved or finely tessellated meshes see-through.**
  Where triangles were small next to the splats' spacing (low splat counts, dense
  meshes), the splats were scattered at random, and about an eighth of the surface let
  10 % or more through. They're now spread evenly (by sample elimination), both sides
  of thin walls kept.

### Plugin API

- **`EditorContext::bake_mesh_then(request, then)`** bakes a mesh layer as `bake_mesh`
  does, then passes the splats to `then`, which runs in the background and returns the
  splats the new layer gets.
- **`EditorContext::bake_mesh_with(request, finish)`** bakes with a `BakeFinish`, which
  can also refine the splats `then` returns:
  `BakeFinish::new(then).refined(RefineRequest::new(cameras))` trains them on the GPU
  against views of the layer from `cameras`, lit as baked.
- **Breaking: `ToolAction::BakeMesh` takes a `BakeFinish` as its second field**:
  `BakeFinish::new(then)`, or `None` for none. Plugins that call `bake_mesh` or
  `bake_mesh_then` don't need to change.
- **`MenuItem::selection_bar`** gives a menu item a button in the selection bar (a
  `BarButton`: an icon, a label, an order), and the viewport's right-click menu lists
  it. The bar's buttons come from the Edit Menu and View Menu plugins this way now,
  rather than from names the app knew.
- **`gw_plugin_kit::widgets::active_mesh_layer`** gives a panel that works on mesh
  layers the active one, or shows a hint saying what to make active and why.

## 0.3.1 (2026-11-20)

### Changed

- **Lower memory peaks** when big edits add splats: duplicating 17.8M of a 19.8M-splat
  scene peaks at 8.0 GB instead of 8.7.

### Fixed

- **No more banding in skies and other soft areas of splat scenes.** The viewport blended
  the splats in 8 bits per channel, rounding after every one, so many faint overlapping
  splats (a sky dome, say) showed swirls and steps; it now blends them in 16-bit floats,
  as SuperSplat does. Views drawn for plugins are blended the same way.
- **A brush click over a gap selects again.** With the Surface depth limit, a click of
  Brush Select or Paint (and Paint's Ctrl+click pick-up) over a gap between splats or a
  hole in the scan selected nothing, even with splats all around under the brush. It
  now takes the surface nearest the click within the brush.
- **Splats to Mesh no longer loses whole tiles at fine cell counts.** At around 4096
  cells and up, parts of a scene near the top of a tile (a lawn, say) could come out
  missing, filled in solid. Open mode wasn't affected.
- PLY files whose header says `comment SplatRenderMode: mip` (trained with anti-aliasing,
  without Mip-Splatting's `filter_3D` column) now turn on the anti-aliasing filter when
  opened.
- Sandboxed plugins run on wasmtime 50.0.3, which fixes nine security advisories
  (RUSTSEC-2026-0566 to -0573, and -0587), among them ways a plugin could crash the app.
  Plugins get no file access, so the Windows filesystem escape (-0587) didn't apply.

## 0.3.0 (2026-11-16)

### Added

- **Floating theme, the new default**: the scene fills the whole window, with the panels,
  bars and tabs as see-through rounded cards over it, and the part of the scene no card
  covers works as the viewport. It has its own fonts (Manrope, JetBrains Mono). An app
  that ran before keeps the theme it had: Window → Theme → Floating switches to it.
- **Hide Panels** (Window menu, Ctrl+Space) leaves only the viewport with its tool strip
  and options bar; a toast says how to get the panels back.
- In the Floating theme, and while the panels are hidden, the running job shows in a
  **tray card** at the viewport's bottom-left.
- A finished job's toast offers **Undo** while its edit is still the latest.
- X, Y and Z number fields (Transform, Lattice) have a stripe of their axis's color.
- The web app shows a **loading screen** while it downloads, and says why if it can't
  start.
- **Zoom to the cursor** (Scene panel, off by default): the wheel and Ctrl + middle drag
  zoom towards what's under the cursor instead of the orbit point, which moves along.
- **Measure from a plane.** The Measure tool has a From plane mode: click a flat surface
  and it fits the plane of the surface around the click (splats or mesh faces), then
  measures later clicks square to it, e.g. the height between two floors wherever you
  click on them. Each reading also says how far the second surface is from parallel.
  Shift+click three or more points to fit the plane through them instead.
- Measure's Distance mode shows the last segment's **ΔX, ΔY and ΔZ**, and can draw each
  segment's legs along the axes (Axis legs, in the ⋯ menu).
- **Help → About Gausswerk** shows the version, which also ends the window title.
- **Soft selection** for Move, Rotate and Scale: turn on Soft in the options bar and the
  splats and mesh vertices near the selection follow it, less the farther they are (out
  to the Radius; `[` and `]` change it), so a moved patch bends the ground around it
  instead of tearing away. The live preview shows the result as it will be.
- **Align heading**: the Level tool's Wall mode turns the scene about the up axis only, so a
  levelled floor stays level, until a clicked wall faces along an axis (the nearest one,
  or +X, −Z and so on). Click the wall once, or two points along it, or three or more on it.

### Changed

- **Camera controls are the same whatever tool is active**, as in Blender: middle drag
  orbits, Shift + middle drag pans, Ctrl + middle drag zooms, and a middle click focuses on
  the point under the cursor (it was a double-click, Alt + double-click with a tool).
  Alt + left does what the middle button does, for mice without one and laptops. Invert
  mouse look now turns the orbit around too.
- **No more Navigate tool.** The app starts on Box Select, and Esc cancels a drag or a
  tool's pending edit but no longer leaves the tool. The camera's options (FOV, standard
  views, fly speed) are in the Camera options button at the bottom of the tool strip, and
  the status bar says how to move the camera after the tool's hint.
- **Q picks the selection tools in turn**: from another tool it brings back the selection
  tool used last, then each press moves on (Box, Brush, Lasso) and Shift+Q goes back.
  Brush Select no longer has B, nor Lasso Select G.
- **F frames the selection** (the whole scene when nothing is selected); Home or Shift+F
  frames the scene.
- **Enter applies the crop**, as it applies Level, Lattice and Align, and **Ctrl+Z takes
  back Measure's last point** before undoing edits to the scene.
- The **Level tool** levels from a single click on the floor (it fits the floor around
  the click); three or more clicks still fit a plane through the points.
- Every built-in tool, panel, menu and file format is now a **plugin of its own**: a crate
  each in `crates/plugins/`, built only against the plugin API, as yours would be. Help →
  Plugins lists them one by one, and `--no-default-features` builds the app without them
  (`--features plugin-crop,...` adds some back).
- In the threaded web build, edits on big scenes **use every core**: the work after each
  selection or edit, GPU uploads and SH band counts no longer run on the page's main
  thread alone.
- **Smaller downloads**: the Windows app is about a fifth smaller (51 → 40 MB) and the web
  app's download about 14% smaller, and decimating is a little faster.
- **Lower memory peaks** when big edits add splats: duplicating 17.8M of a 19.8M-splat
  scene peaks at 9.6 GB instead of 11.1, and loading it at 4.3 GB instead of 4.9.

### Plugin API

- **Breaking: the helpers moved to a crate of their own, `gw-plugin-kit`**, and
  `gw-plugin-api` keeps only the contract (traits, registry, contexts, requests). Add
  `gw-plugin-kit` to your plugin's dependencies and import `widgets`, `gizmo`, `overlay`
  (`to_screen`, `label`) and the surface pickers (`SurfacePicker`, `PlanePicker`) from
  `gw_plugin_kit` instead.
- **Breaking: `Document`'s fields are private.** Read through its methods (`splats()`,
  `states()`, `layers()`, `layer_order()`, `layer_of()` …) and edit through those that mark
  what they change and bump the revision themselves: `edit_splats` / `edit_states` (the
  arrays as slices, marking the splats named), `set_flags`, `move_to_layer`, `layer_mut`,
  `add_layer` and others. A command no longer marks dirty chunks itself.
- **Breaking: `EditorContext::can_edit()`, `why_no_edit()` and `why_no_job()`** replace
  its `selection_busy`, `running_job` and `can_edit` fields, and also count a project
  being saved.
- **Breaking: `Tool::shared_options`** replaces `uses_selection_settings`,
  `uses_whole_gaussian`, `uses_depth_limit`, `uses_orientation` and
  `uses_soft_selection`: return a `SharedOptions`, built from its `SELECTION` or
  `TRANSFORM` preset (`SharedOptions { whole_gaussian: false, ..SharedOptions::SELECTION }`).
- **Breaking: splat state flags are typed.** `SplatState`'s byte is private and its flags
  are `StateFlags` (`has()`, `is_hidden()`, `is_locked()`, `toggle()`, `bits()` /
  `from_bits()`); `set_flags`, `FlagSelected` and `ClearFlag` take `StateFlags`.
- In `widgets`: `format_length` (lengths in m/cm when the scene's scale is known),
  `splat_style_ui` and `variation_ui` (how generated splats look), and `orientation_row`
  (the Global / Local axes switch).
- `StandardView::shortcut` (1, 3, 7, with Ctrl the opposite side); `StandardView::ALL` is
  in menu order (Front, Back, Right, Left, Top, Bottom).
- `ViewSettings::MIP_FILTER_HELP` and `RINGS_HELP`, for toggles of those settings.
- In the threaded web build, parallel loops run from the UI thread (in a panel, tool or
  menu item) now run on workers too: they must not lock a `std::sync::Mutex` or wait on a
  `OnceLock`, which traps the browser's main thread (`docs/plugins.md`).
- `FrameHook` (`Registry::register_frame_hook`): work a plugin does every frame outside its
  tools, panels and menu items (`frame`), and at the very end of it, after its edits
  (`after_frame`), for finishing what a call started when its result comes later.
- `Document::snapshot`: the document as it is, read-only, for another thread to keep while
  it changes on, copying nothing (an edit copies what it changes while one is kept).
  Read-only code can take a `&Snapshot` and be handed `&doc`.
- `JobOutcome` and `Orientation` are `#[non_exhaustive]`: a `match` on one needs a `_`
  arm. `JobOutcome::message` and `Orientation::description` give what the kit's widgets
  showed for each.
- `SelectionStep::new`, `ViewRequest::new`, `BakeRequest::new` and `SplatFile::new`,
  to build them from with `..` so that fields added later get their defaults. "Across
  releases" in `docs/plugins.md` says how to write a plugin that keeps building as the
  API grows.
- **Features' algorithms left `gw_core`**, which keeps the data model and what several
  crates share. Those that more than their plugin runs are crates of their own in
  `crates/ops/`: `gw_core::meshing` is `gw_op_meshing`, `decimate` is `gw_op_decimate`,
  `collision` is `gw_op_collision`. The others moved into their plugin: `fill` to
  `gw_plugin_fill::fill`, `visibility` to `gw_plugin_outer_shell::visibility`, `relight`
  to `gw_plugin_lighting::relight`, `capture::frame` to `gw_plugin_capture::frame`, and
  `plane` to `gw_plugin_kit::plane`. New in
  `gw_core`: `kdtree` and `parallel` (k-d tree and parallel loops reporting progress), and
  public `primitive::{logit, sigmoid, Rng}`, `transform::decompose_covariance` and
  `attributes::view_dependence`.
- **Plugins can have the splats drawn from cameras of their own**, in color or as depth:
  `run_view_job` takes a `ViewRequest` (`ViewCamera`s, `ViewOutput`, which layers) and two
  closures, one for each view as it comes back and the job's work on them all
  ("Drawing the splats from a camera" in `docs/plugins.md`). It replaces the request for a
  capture's depth maps: `ViewDepthRequest`, `MapSize` and `ViewPick` are gone, and
  `gw_io::capture::CaptureViews` makes a capture's views into such a request and its maps
  into `ViewMaps`. `capture_environment` is gone too: the Lighting plugin captures on
  `run_view_job` itself. `EditorContext::environment` is an `Option<&Arc<HdrImage>>`, and the
  default sky is `gw_core::environment::default_sky`.

### Sandboxed plugins

- **The released app loads sandboxed plugins**, on Windows and Linux from `plugins/` next
  to the executable.
- **Plugins on the web.** The web app loads sandboxed plugins too, installed the same way
  (Help → Plugins → Install plugin…, or dropped on the window) and kept in the browser's
  storage for the site. In the threaded build a plugin's file formats and jobs run on a
  worker of its own, so the page stays responsive, a format over its time limit is
  stopped and a job can be cancelled. In the single-threaded build they run on the page,
  which waits for them. `?safe` in the address starts without plugins.
- **Plugins run on a thread of their own**: the app never waits for one, even one that
  runs until its time limit. Their panels, overlays and tools show an answer from the
  frame after the one that asked, and a tool's pointer moves don't queue up while the
  plugin is busy. Jobs no longer copy the document.
- **Manifests**: a plugin can say who it is (an id such as `you.trees`, a version, a name,
  what it does, a homepage) and why it wants each right, in a `gausswerk:manifest` section
  read without running it, and shown when the app asks about its rights. The SDK's
  `manifest!` adds one from a JSON file (`docs/plugins.md`, "Manifest").
- **What you allow a plugin is kept by its id**, with a hash of the file: renamed, it
  loads as before, but any other file (an update, or one that only claims the id) is
  asked about again, with what changed ("Updated from 1.0.0 to 1.1.0"). Plugins you
  allowed before are asked about once more.
- **Install plugins** with Help → Plugins → Install plugin…, or by dropping `.wasm` files
  on the window: each is checked, copied into the plugins folder and asked about. An
  update of an installed plugin replaces it, from the next start if it's running.
- **Remove plugins** in Help → Plugins: its file is deleted (from the plugins folder, or
  the browser's storage on the web) and what you allowed it forgotten. One that's running
  stays loaded until the app restarts.

- **Breaking: the plugin contract is now version 0.2.** Plugins built for 0.1 no longer
  load (the log says which version they were built for); rebuild them against the new
  `wit/gausswerk.wit`. Its exports are one interface per area: `about` (the name),
  `menus`, `panels` (all widgets, overlays and settings), `tools` (keys, picks, gizmo
  drags and settings with the rest), `formats` (splat and mesh) and `jobs`.
  `start-job` takes the job's options. Tools' options can use every panel widget.
- **`gausswerk-plugin`**, a crate for writing sandboxed plugins in Rust (`plugins/sdk`):
  implement its `Plugin` trait for what your plugin adds (every method but `name` has a
  default) and call `export!`. `plugins/wasm-minimal` shows a plugin without it.
- From 0.2 on, the contract only changes in ways older plugins don't notice within a
  minor version, and a test checks each release against the current file.

### Fixed

- **Broken files no longer crash the app.** A PLY whose header claims more points than it
  holds, a SOG or project whose zip claims a huge entry, a glTF naming an accessor that
  isn't there, or an OBJ material with a short color line is refused with an error (or,
  for the color, read as MTL defines it: `Kd 0.8` is a gray).
- Saved UI state that partly no longer reads (after an update changed one part, say the
  panel layout) keeps the rest: before, the layout, theme, view options, recent files and
  the rights allowed sandboxed plugins were all reset to their defaults.
- A dozen tooltips and hints (Mip-Splatting filter, splat rings, soft selection, local
  axes, Align, Lasso Select and others) had a long run of spaces in the middle.
- **Splats show on DX12** without `dxcompiler.dll`: splat drawing, picking, selection and
  sky light didn't build with DX12's FXC shader compiler (Vulkan, the default, was fine).
- Highlighting selected or locked mesh faces on DX12 no longer fails to build its pipeline.
- Sandboxed plugins run on wasmtime 50.0.1, which fixes four security advisories
  (RUSTSEC-2026-0420, -0422, -0423 and -0424).
- A sandboxed plugin's call is no longer stopped up to 10 ms before its time limit.
- Selecting, Select Similar, Select by Attributes and painting wait while a project is
  being saved, as other edits do: started during a save, their edit was dropped.
- A job whose result is applied on the GPU, such as a selection, could wait for it forever
  when its toast appeared (seen with Select Brightest 10%, in the Edit menu of the example
  sandboxed plugin `plugins/wasm-example`, which isn't part of the app).

## 0.2.0 (2026-11-01)

### Added

- **Threaded web build.** Background jobs, file reading and saving, and walk collision run
  on Web Workers, so the page stays responsive and jobs can be cancelled. Hosts that can't
  serve the cross-origin isolation headers get them from a service worker, or fall back to
  the single-threaded build (in `single-thread/` in the web zip).
- **`window.gausswerk`**, a JavaScript API to drive the web app (query widgets, click,
  drag, type, wait for frames), in builds with the `automation` feature.
- **Select contents for mesh layers** in the Layers panel. It replaces the selection by
  default; Shift adds, Ctrl subtracts, both intersect.
- **Escape cancels a drag** in progress (lattice, align, axes, crop, transform) before it
  cancels the tool's pending edit, then leaves the tool.
- **Backspace** deletes the selection too (a Mac's delete key), and **Alt+A** selects none.
- glTF glass: `KHR_materials_transmission` is drawn as see-through (more opaque the
  rougher it is) instead of solid white, and the import warns about extensions it ignores.

### Changed

- **Select by Attributes** opens as a floating dialog (Edit → Select by Attributes…)
  instead of a dock tab, as other operations do. **Capture** is a section of Properties.
- See-through meshes are drawn between the splats behind and in front of them, so glass
  no longer disappears under the splats behind it.
- Contact shadows on splats are evened out over small neighbourhoods, so tilted or
  half-hidden splats are no darker than the surface around them, and they count bounce
  light from below the horizon (walls under eaves no longer go black).
- Shadow maps are kept when the selection changes, and splat layers cast sun shadows on
  meshes with Hard shadows on, without relighting.
- Background job workers are reused between jobs on the web.

### Plugin API

- `OverlayContext::open`: whether the panel is open, for overlays that belong to a dialog's
  settings. Code that builds an `OverlayContext` itself must set it.
- `Tool::cancel_drag`, called instead of `update` when Escape cancels a drag.
- `MenuItem::alt_shortcuts`: more keys for a command.
- `modifier_mode` (and `SelectionSettings::mode_with`): a selection mode from the
  Shift/Ctrl modifiers.
- The example plugin's Thin Out and Height Filter are dialogs and Notes a section of
  Properties, showing which kind of panel to use when (see `docs/plugins.md`).

## 0.1.0 (2026-10-30)

First release.
