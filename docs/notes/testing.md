# Testing

How the tests are set up, and how to run those that CI doesn't.

| You want to | Read |
|---|---|
| Know what runs where | [The tests at a glance](#the-tests-at-a-glance), [CI](#ci) |
| Write or run a GPU test | [GPU tests](#gpu-tests), [Shaders on DX12](#shaders-on-dx12) |
| Test the interface | [End-to-end tests](#end-to-end-tests) |
| Try a change on a real scan | [Real scenes](#real-scenes), [Benchmarks](#benchmarks) |
| Drive the web app from a script | [Driving the web app](#driving-the-web-app) |

## The tests at a glance

| Tests | Where | GPU |
|---|---|---|
| An algorithm's | Next to its code | No |
| The interface, end to end | `gausswerk/src/app/tests/` | Yes |
| Sandboxed plugins' host | `cargo test -p gw-plugin-wasm` | No |
| Broken files | `gw-io/tests/malformed_files.rs` | No |
| The project's conventions | `gausswerk/src/app/conventions.rs` | No |
| Shaders on DX12 | `fxc_tests` | No, but Windows |

## GPU tests

They run on a test-only device (gw-gpu's feature `testing`, which turns on wgpu's default backends), and
skip when there's no adapter.

- `GW_TEST_FALLBACK_ADAPTER=1` runs them on WARP, Windows' software renderer.
- `WGPU_BACKEND=dx12` and the like pick a backend.

**Never create a device in a test.** Use `gw_gpu::testing::device()`, or `shared_gpu()` in the app's tests.
Each test binary shares one, as creating a Vulkan device while other threads create or use theirs
sometimes deadlocks on NVIDIA, even with creation behind a mutex.

## CI

`.github/workflows/ci.yml` runs on pull requests and on pushes to main. On Linux:

1. formatting, and `cargo deny` (advisories only warn);
2. clippy with `-D warnings`: the workspace, the app with its optional features, the web build;
3. Gausswerk's own lints, for the desktop and the web, and the lints' tests;
4. the app without its default features;
5. the workspace's tests, with `gausswerk/wasm-plugins`.

On Windows, clippy and the workspace's tests, with the Windows-only ones.

**It has no GPU**, so run the GPU tests yourself. `WGPU_BACKEND=metal` makes sure no software renderer is
found there either.

Most of a run is the cold build. Later ones reuse main's cache (`Swatinem/rust-cache`).

## End-to-end tests

`gausswerk/src/app/tests/` runs the real app with `egui_kittest`: simulated input, real wgpu, and checks of the
rendered pixels. There's a module per area, and helpers that several use are in `app/tests.rs`.

- **The window is 1200 × 800**, in the default theme. In a smaller one, buttons scroll out of sight, and a
  click there lands on what covers them.
- **With `--features wasm-plugins`**, the example sandboxed plugin is tested too, built into
  `target/wasm-example-tests`.

> Don't drive the native app with OS-level input (SendInput or PostMessage). It can hit other windows, and
> posted messages don't work anyway, as winit sees the real cursor leave.

## Sandboxed plugins

`cargo test -p gw-plugin-wasm` draws plugins' panels with egui_kittest alone, reads and writes files with
their formats, runs their jobs, applies and undoes their edits, and drives their tools.

It builds two plugins, and skips without the `wasm32-wasip2` target:

- `plugins/wasm-example`, for what plugins do;
- `plugins/wasm-tests`, for what the host has to stop, refuse or answer. **The panics it prints are meant.**

The Go and TypeScript examples are tested from their builds, kept in `tests/fixtures/`.

## Broken files

`gw-io/tests/malformed_files.rs` gives every reader some 2,000 broken copies of a small valid file: cut
short, bytes changed, huge counts in headers, numbers in text replaced.

A reader may refuse them. It may never panic, nor ask for more than 256 MB at once: a capped allocator
names the case and prints a backtrace before the binary aborts. The seed is fixed.

## Shaders on DX12

Without `dxcompiler.dll`, the usual case, DX12 compiles shaders with FXC. It refuses some HLSL that other
compilers take: writing to a dynamically indexed array inside a struct fails with `X3500`.

`gw_gpu::testing::fxc` (Windows only, no GPU) translates every entry point as wgpu does, and compiles it with
`d3dcompiler_47.dll`. **Add a new shader module to its crate's test of them**, such as gw-render's
`fxc_tests`.

## Real scenes

Tests on real scans, and timings, are `#[ignore]`d. Run one with the variables it needs:

```sh
GAUSSWERK_TEST_SPLATS=scan.ply cargo test --release -p gausswerk -- --ignored --nocapture real_splats_decimate
```

- A test's `ignore` reason names what it needs. What's optional is read at its top.
- `GAUSSWERK_TEST_SHOTS=<dir>` saves the frames it draws, if any.

**Mind the memory** before you run one beside other work. The house scene (19.8M splats) peaks at about:

| Test | Memory |
|---|---|
| `large_scene_selection_timing` | 9.6 GB |
| `real_project_pick_latency` | 5 GB |
| `real_project_contact_shadows` | 3 GB |

### Their variables

`_X` is short for `GAUSSWERK_TEST_X`.

**gausswerk**

| Test | Variables |
|---|---|
| `large_scene_selection_timing` (selection, transforms, duplicate, hide) | `_PLY` |
| `large_scene_paint_timing` (brush selection, Paint and Blend strokes) | `_PLY` |
| `real_scene_walk`, `real_scene_relit`, `real_scene_crop_ghosts` | `_PLY`, `_UP` (+z for the house), `_UNITS` |
| `real_project_pick_latency`, `real_project_contact_shadows` | `_PROJECT` |
| `real_mesh_renders` (DamagedHelmet works) | `_MESH`, `_HDRI`, `_UP`, `_YAW`, `_PITCH`, `_ZOOM` |
| `real_splats_to_mesh` | `_SPLATS`, `_RES`, `_MODE`, `_FIT`, `_SIMPLIFY`, `_ZOOM`, `_PITCH` |
| `real_splats_decimate` (PSNR over the pixels showing splats) | `_SPLATS`, `_SHARE`, `_COLOR`, `_ZOOM`, `_TARGET`, `_PITCH`, `_YAWS`, `_REFINE` (`1`: through the panel, refining) |
| `face_image_timing` | None |

**gw-core and gw-io**

| Test | Variables |
|---|---|
| `selection_edit_timing` (`--test edit_timing`, CPU only) | `_TIMING_SPLATS` (20M, ~1.2 GB) |
| `face_selection_timing` | None |
| `real_capture`, `real_export` | `_CAPTURE`, `_EXPORT` (an empty folder) |
| `real_project_round_trip` | `_SPLATS`, `_SH3_LAYER` |

**gw-render and gw-gpu-train**

| Test | Variables |
|---|---|
| `real_view_depth` | `_SPLATS`, `_CAPTURE`, `_SIZE`, `_VIEWS` |
| `real_mesh_with_views` | `_PROJECT` or `_SPLATS`, `_CAPTURE`, `_LAYER`, `_CELLS`, `_REFERENCE`, `_OUT` |
| `real_mesh_shots`, `real_mesh_diff` | `_MESHES` (`a.ply;b.ply`), `_CAPTURE`, `_VIEW`, `_BACK`, `_DIFF`, `_OUT` |
| `histogram_timing`, `contact_shadow_timing` | `_SPLATS_N` |
| `timing_a_step_at_a_million_splats` (Refine's kernels, stage by stage) | None |

**Plugins**

| Crate | Test | Variables |
|---|---|---|
| `gw-plugin-capture` | `real_frame` | `_SPLATS`, `_CAPTURE` |
| `gw-plugin-mesh-to-splats` | `refining_at_a_chosen_size` | [Below](#refining-at-a-chosen-size) |
| `gw-plugin-fill` | `large_fill_timing` | None |
| `gw-plugin-paint` | `long_stroke_timing` | None |

For the two paint timings, `RAYON_NUM_THREADS=1` measures one thread.

### Refining at a chosen size

`refining_at_a_chosen_size` refines a bake against its views. It then measures it on views it never trains on:
32 from all around, and 32 from closer. It says how far behind the surface the splats are, and how much of
the mesh those on its visible surface cover alone. Real meshes take 8–12 GB at the defaults.

| Variable | Sets |
|---|---|
| `_REFINE_MESH` | A mesh file, instead of the box |
| `_REFINE_SPLATS`, `_REFINE_SIZE` | How many splats, and the views' size |
| `_REFINE_OVERSAMPLE`, `_REFINE_STEPS` | How it trains |
| `_REFINE_VIEWS`, `_REFINE_CLOSE` | How many views, and close-ups besides. Both follow `_REFINE_STEPS` otherwise |
| `_SHOTS` | Where to save frames |

## Benchmarks

| Example | Measures |
|---|---|
| `gw-render/examples/render_bench.rs` | A `.gwproj`'s saved camera, with GPU timestamps (`RELIGHT=1`, `UNCHUNKED=1`, `FILE_ORDER=1`) |
| `gw-render/examples/edit_bench.rs` | Edits, undo, and what the history keeps and uploads, on a `.gwproj` or a scene of its own (`REPEATS`) |
| `ops/collision/examples/collision.rs` | Walk tiles around a file's middle (`ALL=1` for every tile) |
| `gw-io`'s `inspect`, `convert`, `sh_bands` | Files |

## Driving the web app

A build with the `automation` feature has `window.gausswerk`, which reads the interface and works it from the
browser's console:

```sh
cargo xtask web serve --features automation
```

```js
gausswerk.nodes({ role: "button" });      // what's there
await gausswerk.click("Decimate");        // by its label
await gausswerk.key("Escape");
```

It goes by egui's AccessKit tree, as the egui_kittest tests do (`automation.rs`). Coordinates are in points:
CSS pixels, at zoom 1.

### Finding things

`gausswerk.nodes(filter?)` gives the matching nodes, as
`{role, label, value, rect, disabled, focused, toggled, selected}`.

| A filter has | Which is |
|---|---|
| `label` | The exact label |
| `contains` | A part of it |
| `value` | The value |
| `role` | AccessKit's, in camelCase: `"button"` (menu entries and selectable labels too), `"checkBox"`, `"slider"`, `"spinButton"` (drag values), `"textInput"`, `"comboBox"`, `"window"` |

### Acting

| Call | Does |
|---|---|
| `click(target, {button, modifiers}?)` | Clicks |
| `drag([from, to], ..)` | Drags, over 10 frames |
| `key("Enter", {modifiers}?)` | Presses a key, by egui's name: `"A"`, `"Escape"`, `"F2"` |
| `type("text")` | Types into the focused field, so click it first |
| `events([...])` | Sends raw `egui::Event`s, as JSON |

- **A target** is a label, a filter that matches one node, or `[x, y]`. If several match, it throws, and says
  how many.
- **Buttons** are `"primary"`, `"secondary"` and `"middle"`.
- **Modifiers** are `"alt"`, `"ctrl"`, `"shift"` and `"command"`.

A turn of the wheel, as a raw event:

```js
gausswerk.events([{ MouseWheel: {
  unit: "Line", delta: { x: 0, y: -3 }, phase: "Move",
  modifiers: { alt: false, ctrl: false, shift: false, mac_cmd: false, command: false },
} }]);
```

### Waiting

Each action returns a promise that resolves two frames after its last input, as a menu's first frame only
sizes it. `gausswerk.frames(n)` waits for more.

To wait for a job, poll until no progress shows:

```js
while (gausswerk.nodes({ role: "progressIndicator" }).length) await gausswerk.frames(10);
```
