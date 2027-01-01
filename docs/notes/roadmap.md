# Roadmap

Open work, roughly by area. Move items out as they land.

What others can act on is an [issue](https://github.com/Mistale/gausswerk/issues) instead, and not here:
what's ready for a contributor, needs a device to try it on, or was asked for by a user.

## Lighting

### Environment capture

- A movable probe point.
- Re-capture automatically after edits.
- Captures that blend several probes, for big meshes.

### Contact shadows

- Light bounced between surfaces: a floor under a roof gets nearly black at full strength, as only light
  straight from the sky counts there. Walls and splats have some (light from below the horizon).
- A small mesh on a big mesh ground shares the ground's maps, and is as coarse as those: maps of its own
  within them, picked by size.
- Only work out the clusters again that a change can reach: all are now, a second or so with four, and
  four until meshes are refined.
- A high-quality stills mode.

### Relighting

- Sunny captures keep their shadows when relit. Two ways of taking them out were tried on a rendered
  villa and dropped, as shadows stayed or came out overbright and tinted: dividing by one sun to sky
  ratio per layer (the real one goes from a few times to over a hundred), and matching the colors of
  the splats a sun's shadow map leaves dark to the sunlit ones around them. A next try would need the
  captured light itself, such as training with a sun and a sky.
- A sky dome of splats blocks the Scene's sun, and is in the bulk `scene_sphere` finds, so the sun's
  shadow map spans it and is far too coarse: leave out splats far from everything.
- Relit splats in "Capture from splats".
- Bake Lighting: which side of a splat faces out where sky occlusion can't tell (a
  free-standing wall, a fence) costs a few percent where the sides are lit differently,
  and with SH 0 the two sides' average: the capture's cameras (`Layer::capture`) saw
  the outer side. Hidden layers aren't baked (their splats aren't in the maps).
- One Bake Scene that bakes the relit splats and the meshes (Splats from Mesh) in one undo
  step: only a convenience, as baking them one by one looks the same in either order.
- Cache the light bake's pipeline (`LightBakeJob` builds it for every bake).

## Layers

- Groups (deferred).

## Scene setup

- Align: refine with ICP after the point pairs, or isolate a selection subject.
- Kept measurements: Set length from one (its section), fitting a kept plane again where its
  point is dragged (it keeps its normal), and adding and removing a chain's points.
- Crops on mesh layers: ghosts of the cut part, as splats have. While faces of a cropped mesh are
  moved or painted, those a crop goes through show whole until it's done. Selecting faces while a
  cropped mesh is shown works out on the CPU which are seen, slow on heavy meshes, as the GPU's image
  of them (`gpu_sync::render_face_ids`) can't number a cropped mesh's parts.
- Reference planes kept in the document (named, shown, saved in `.gwproj`, in world or
  layer space), made with `PlanePicker` and shared by tools: a plane crop (a half-space),
  select by side, a section view, mirroring, aligning scans by matching planes, snapping,
  Measure from a saved plane. Worth designing once a second of those is wanted; until
  then a plane lives in the tool that made it.

## Walk

- A better scale guess (it's often far off on metric scans). By hand, Measure → Set
  length (units only) sets it.
- Build the walk source off the UI thread too, on a
  `Document::snapshot`, with `CollisionSource::new` taking a `&Snapshot`.
  Selections bump the revision, so a selection made while walking costs one rebuild.
- Faster tiles (cluster removal is a big part of a tile).
- Smoother voxel-staircase walls.

## Plugin API

Docs: `docs/plugins/`.

- Sandboxed plugins, what's left:
  - The gaps between what they and compiled-in plugins can do
    (`docs/design/sandboxed-plugin-gaps.md`, "Where to start" first).
  - CI runs the web's engine (wcmp) natively, never in a browser: the workers
    (`lane.rs`, `guard.rs`) are only tried by hand.
  - Finding plugins: from a URL (`?plugin=https://…`), a `plugins.json` next to the web
    app, repositories (a catalog, after Blender's extensions: an index URL listing id,
    version, contract version, download URL, SHA-256, size and rights; a default one and
    others users add). Ids are global (`author.plugin`), whatever the repository. Open: who
    keeps the default repository. Installing from a file works everywhere.
  - Web: a plugin is compiled once for each of its workers.
  - Not checked in Safari: ending the worker of a call that hangs (`guard.rs`), and whether a
    click still counts for a plugin's file dialog (`app/pickers.rs`) once its answer has come.
  - Web: a worker ended in a call that hangs leaves its stack and the engine's data in the app's
    memory. wasm-bindgen's `__wbindgen_thread_destroy` takes a stack to free, so another thread
    could perhaps do it (not tried).
  - Drop `engine.rs`'s `without_jspi` for an option in wcmp's backend, once it has one.
  - Plugins in JavaScript or TypeScript carry a QuickJS engine each. If many come to be
    written, the app could ship one engine for all: `jco componentize --script-only` builds
    an engine component and one of a few kB per script. Each plugin needs an instance of
    its own (scripts in one share their globals), and rights of its own to declare and the
    host to enforce, as the engine imports the whole contract.
- Events don't say what an edit changed (splats, states, layers, meshes): the app takes
  the document's dirty marks for the GPU, so it would keep a copy for plugins.
- See-through geometry (`ScenePainter`) is drawn over all splats, which have no depth to test it
  against. See-through meshes go between the splats behind and in front of them
  (`SceneRenderer::behind_glass`), which it could do too.
- The lattice preview (`ctx.preview` of an `Edit::Deform`, its WGSL in `project.wgsl`) moves into the
  lattice plugin once a second feature previews a deformation (a bend, twist or warp
  tool), which shows which seam fits: a WGSL snippet `fn deform(i: u32, p: vec3<f32>) ->
  vec3<f32>`, with the Jacobian by finite differences (`place_splat` runs in three
  pipeline families, so each source is three variants, checked with naga and FXC, and
  cached), or a displacement field the plugin works out on the CPU (no variants, any
  deformation, but only as fine as its grid, and one more binding in those passes).
- Panels written as data (the kit's `form`): leaving out a tree's rows that are out of view, if a big
  mesh's nodes make the Layers panel slow.
- Tools' strokes as commands, which recipes could run.
- Sandboxed plugins' commands (`registrar.add-command`) say what they need (`add-need`), but not
  what they'd make with the values shown (`Check::outcome`): the app asks at once, and a plugin
  answers a frame later.
- Compute passes of a plugin's own (its buffers and dispatch size), for what per-splat
  snippets can't do (neighbour searches, iterative solvers, image processing), once a
  feature needs one: buffers the app allocates within the device's limits, WGSL against
  helpers, checked with naga, results read back as plain data.

## Selection

- The selection lies in the active layer (`ux-grammar.md`, the outliner). Left: Delete with a
  part selected (a crop volume, a node) removes it; each layer keeping its own selection while
  another is active (every reader of the flags would then need the active layer: counts,
  commands, the GPU's highlight and filters).

### Attribute selection

- An isolation / local density attribute for floaters (CPU job, grid neighbour counts).
- "Edit in panel": hand the Similar tool's filter to the panel.
- Rules combined with Any as well as All.

### Linked selection

- Attributes from the neighbour graph in Select by Attributes: island size (floaters are
  small islands) and distance from the selection through touching splats. The graph
  then moves from `gw-plugin-linked` to a crate in `crates/ops/`.
- Select Linked under the cursor: a click picks a splat's island, as Blender's L does.
- A floater closer to a surface than the surface's splats are wide touches it (their
  shadows on the line between their centers overlap). Stricter tests leave trained
  surfaces in pieces (see `graph.rs`); something between, or settings for it in a panel
  (`Touching` has only its opacity threshold, at its default).
- Linked, Grow and Shrink for mesh faces: they act on splats only.

### Depth limit

- Translucent surfaces have no opaque fragment, so nothing limits there.
- Meshes don't count as surface yet.

## Generate and process

### Decimate

- The merge cost leaves out view-dependent color (SH rest): highlights merge as readily
  as flat color.
- A splat's weight in the merge cost is a compromise between counting splats and
  counting area (`AREA_POWER`). Weighting by how large each shows in the views it's seen
  from (a capture's cameras, where there is one) would judge close-ups and far views each
  by their own.
- Refine: the trainer projects as plain 3DGS, without the Mip filter, so the views of
  the original are drawn without it too: a scene viewed with the filter on is fitted to
  a slightly different look than it shows.
- Refine: gwcli runs Decimate with `refine=false` only (the training is on the GPU, in the app).
- Refine: the capture's cameras are drawn at their photo's size (up to View size), not
  at a size tied to the splats', and every one that sees enough of the splats is used,
  however many there are beside the steps.
- Refine: a decimation over several layers trains them one after another, each for the
  steps set: the steps could be shared out by their splats.

### Fill

- Multithreaded.
- A coverage preview overlay.

## Output

Pictures of the scene to show elsewhere (`crates/plugins/output`). Render Image saves stills,
saved views (View → Save View) keep cameras to go back to, camera paths (View → New
Camera Path) fly through the scene, and Render Video saves a path's flight; what's left:

- Render Image from a saved view, without going there, and a view's own picture size.
- Saved views' frames drawn at the shape they're rendered at rather than the viewport's.
- Render Video's encoding: rav1e is built without its assembly (which needs NASM to build),
  several times slower than with it. The frames are drawn at their own size, which
  reallocates the scene's multisampled targets for each and back for the viewport: a
  target of their own would save that.
- Render Image's views drawn in tiles past the GPU's largest texture, and with more samples
  (supersampled) for smoother edges.

## File formats

- SPZ, SOG and `.splat` have no room for Mip-Splatting's 3D filter, and are written without it:
  bake it into the scales and opacities (`SplatCloud::gaussian`), as compressed PLY and glTF do.
- glTF splats: the SPZ compression (`KHR_gaussian_splatting_compression_spz_2`), once
  it's ratified: files that require it are refused.
- SOG: smaller files. Needs a better lossless WebP encoder: ours come out bigger than
  splat-transform's, by far on near-constant images.
- Projects: keep a texture's or HDRI's original bytes, so saving again doesn't re-encode it.

## Rendering and performance

### Splat frame time

The draw is the biggest part (`render_bench` prints its triangles and fragments;
`UNCHUNKED=1` draws without leaving out the pixels already opaque): at high resolutions
the blending of the fragments in front, at low ones taking in the triangles.

- The main draw's vertex output carries what only the other passes use (`screen`, `id`
  in `VsOut`), and interpolates the color and depth, which are the same over a triangle
  (`@interpolate(flat)`): a few percent of the draw in a trial.
- Fused count/scatter (onesweep) and subgroups where available, for the sort.
- The draw might move to a compute rasterizer like Brush's.

### Other

- DX12 (only machines without Vulkan land on it) is slow to start: FXC takes long on the big
  shaders. Ship a `dxcompiler.dll` (v1.8.2502+, 22 MB) next to the exe, which wgpu picks up,
  or use its `static-dxc`; check first which files DXC's `LICENSE-MS.txt` covers.
- Fewer full CPU passes per edit on huge scenes: they run in parallel now.
  Next: counts kept up to date by the commands, and caches keyed by a content revision that
  selection changes don't bump (scene sphere, walk grid, layer counts).
- `Edit::SetSplats`, soft moves and the lattice write on one thread: `SplatsMut::par_change` has
  moving and painting go over their blocks on all of them.
- Lower memory peaks when big edits add splats. Duplicating most of a big scene peaks at
  several times the memory it started with. What's left is mostly GPU buffers, which
  Windows charges commit for: they're sized for 1.25× the splats, and
  `SplatRenderer::resize` keeps the old data buffers alive next to the new until its copy is
  done (it frees the working buffers first). Ideas:
  - Less headroom when the growth itself is big (the 25 % is for repeated pastes).
  - Writing the added splats (`GpuSplats::write_splats`) stages them all before one
    submission: submitting every so many chunks would cap the staging memory.
- Buffers beyond the per-binding limit. The SH is in parts (`splat/sh_parts.rs`); the others are
  bound whole, and the biggest (`projected`, 32 B per splat) reaches the limit at ~67M splats on
  a 2 GiB binding, where the upload fails. Few cards have the memory for that many anyway.
- On the web the SH degree isn't lowered when the GPU is out of memory: the browser says so too
  late to try fewer (`SplatRenderer::allocate_sh`).

## Command line

- Cleanup steps: apply a project's crops, delete by attribute rules (opacity, scale, …),
  crop by box/sphere.
- Sandboxed plugins' formats and commands: a host without egui, and how the user says which
  plugins may run.
- Recording a recipe from the app's history.
- Mesh inputs and mesh outputs (glTF/PLY) for projects with mesh layers.

## Web

- Threads (jobs, file reading and saving, walk tiles on Web Workers, their
  parallel loops on a rayon pool of workers, the UI thread's loops on a pool of it and
  workers) are in place. Open:
  - Work the UI thread still waits for, though on every core now: the walk source
    (`CollisionSource::new` reads the document; a `Snapshot` can go to a worker), applying and undoing big commands, `sync_gpu`.
  - Time the UI pool's gain on a big scene (not measured yet).
- Memory: wasm memory never shrinks, so the tab keeps its largest size for good, out of the 4 GB there
  are. PLYs and projects are read a part at a time (`SourceFile::open`); the other formats' files are
  held whole while they're read.
- Plugins' own file and folder pickers read files a part at a time too, as opening and dropping one
  do, but haven't been tried in a browser that way.
- Opening a big scene still ends in two long frames, of about a quarter of a second each: in the
  app, counting states, the Layers panel's first frame and the environment's upload; then the
  browser's GPU process, taking in the scene's new buffers and textures.
- Splats added to an open scene (pasted, duplicated, imported) go to the GPU in one frame, where an
  opened scene's are sent over several (`SceneSplats`).

## Editing tools

- Gizmo snapping, and orientations beyond Global and Local (view, surface normal).
- Trackpads: a pinch on Wayland and X11, for which winit 0.30 has no event.
- A key-remapping UI: the default bindings in one table that the Controls window and the
  hints read from.
- Lattice: view-aligned cages, soft falloff into unselected neighbours (soft selection's
  field, `gw_core::soft`, as Move/Rotate/Scale use it), multithreaded apply.
- Paint: Blend and Stamp on mesh faces (their vertex colors); a Smudge mode; Stamp from
  another layer, and a preview of the SH flattening Paint's Remove view-dependent color
  does (the preview mixes the color seen). Blend's preview weighs splats by the opacity
  the GPU holds, which includes Mip-Splatting's 3D filter, and its edit by the stored
  opacity: on Mip scenes they differ slightly. Faces get paint at full weight, without the
  brush's falloff. Stamp needs a cell per pixel in one binding, so a view past about 33M
  pixels at WebGPU's default limits gets no Stamp (tiles of cells would lift that); no test
  covers the refusal, which needs a device with smaller limits than the shared test one.

## Meshes

### Import and rendering

- More glTF extensions: `KHR_materials_*` (transmission, clearcoat, sheen, specular, ior),
  `KHR_lights_punctual`, `KHR_mesh_quantization`, Draco/meshopt.
- Nodes: more than one active at once, renaming and reparenting them in the Layers tree.
- Cascades for large scenes (one map now covers all the meshes, or the relit splats'
  region); shadows softer with the sun's size, as the bake's are.
- Remember the HDRI between sessions on the web too: there's no path to read again, and
  local storage is too small for most maps (IndexedDB would hold them).

### Mesh editing

Goal: simple stand-ins (like Outer Shell blockers) need no other app.

- More mesh tools (extrude, merge vertices).
- Outer Shell's preview hides the highlight of the layer's selected faces, as it draws the
  layer as another scene (`ctx.draw_mesh_as`). `ctx.tint_faces` keeps it, but doesn't cover a
  one-sided face's back, which the preview shows red too.
- An edit that sets a mesh layer's geometry in place (`LayerChange`), for mesh tools: a
  plugin now removes the layer and adds another, at a new index.

### Mesh-to-splat

- More than one GPU batch in flight, if the frame-paced bake is slow.
- Spacing from the scene's splat size.
- Bounce light: depth-peeled sky maps for "outdoors with cover", or a BVH for interiors.
- Sky map clusters for big scenes (a texel is 1/512 of the region's radius).
- Refine (`crates/gpu/train`) faster: the backward pass's per-tile sums (36 threads
  summing 64 values while the rest wait) with subgroup operations where the device has
  them, `timing_a_step_at_a_million_splats` to measure. Less GPU memory (about 1 GB at a
  million splats, most of it Adam's moments): f16 moments, or SH rest in f16.
- Refine: close-ups at more than one distance (the kit's `views::CLOSER`), and from where the
  scene's camera has been. With a fresh view every step, steps past 1000 still gain,
  slowly for their time: faster steps (above) would buy more of them.
- Refine: densify where an edge map of the views is strong (edge-aware densification,
  arXiv 2508.12313), and prune; add a D-SSIM term to the L1 loss. Neither more views
  (now a fresh one a step) nor doubling the splats gains much on a statue, so where
  they go and what the loss asks of them is what's left to try.
- Large flat parts (a car's underbody) merge into splats wide enough to show past the
  outline from above, as a dark haze the refine thins to streaks but doesn't remove.
- Refine: say in the panel when View size caps the views below two pixels a splat, as
  splats smaller than a pixel train poorly.
- Seams between large planes' lattices (each plane has its own offset) can leave a row
  of thinner cover along non-coplanar edges; sample elimination across the seam, with the
  lattice points away from it kept, would close it.
- Weighting sample elimination by curvature or texture contrast, so more splats go where
  detail is without baking denser and merging.
- Shadows from the object onto the scene: darken nearby scene splats by a visibility
  ratio, as an undoable command.

## Splats to mesh

- Thin sheets seen from one side by noisy views (a lawn) lose their surface where they lie
  half a cell or more above a plane of samples: the sample under the surface is then the
  only solid one, and the blur takes it under the level (the lawn test shows it with its
  lawn on a plane, not at 0.1–0.3 cells above one). A deeper TSDF behind the surface
  (1.5 cells) didn't help and broke the railing and sharpening tests.
- Tiles on multiples of the tile size too, so parts meshed one by one (without blockers)
  also simplify alike, not only share their samples.

- Depth-derived normals for captures without priors.
- Priors past a crop cut.
- Harsh color transitions in some meshes (simplifier color weight? surfaces between
  differently colored splat layers?).
- Textures baked from the splats instead of vertex colors, or from the capture's photos
  (the best view per face, seam levelling as in Waechter et al. 2014, exposure evened out
  across photos).
- Fisheye captures: render several pinhole faces (as LichtFeld does) or a cube.
- Can free-space carving remove what users want kept (thin glass, net curtains)? Maybe a
  per-layer opt-out.
- The weight of priors against splat depth: one number now; from each view's anchor fit?
- A sparse field (only bricks near splats), so empty tiles cost nothing.
- The seams' simplify pass works out the whole mesh's quadrics and collapses one at a time;
  the tiles simplified all but the seams, so a pass over a band around them would do.
- Color detail in scene units or per tolerance: it counts a color change as so many
  cells of distance, so with Simplify by size, finer cells let colors hold back less.
- A preview of the grid bounds.

## Packaging

- macOS: sign with a Developer ID and notarize (Apple's developer program, its
  certificate and an app password as the release workflow's secrets), so the app opens
  without Open Anyway. Intel Macs, as a universal binary (`lipo` of an `x86_64` build
  beside the `aarch64` one), if anyone asks for them.

## Code health

- `clippy.toml`'s complexity thresholds hold the code where it stands; lower one once the
  functions over it are split (clippy with `CLIPPY_CONF_DIR` set to a folder holding a
  copy of it, lowered, lists them).

- Kept by hand still, against AGENTS.md's rule: the shaders `fxc_tests` lists (a glob over
  `gw-render`'s `.wgsl` files could find them).
