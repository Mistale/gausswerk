# Menus, panels and tools

[← Plugin guide](../plugins.md) · Sandboxed plugins

A plugin adds each part of its interface in `register`, and answers in a method of its own:

| You add | With | You answer in |
|---|---|---|
| [A menu item](#menu-items) | `add-menu-item` | `run-menu-item` |
| [A panel](#panels) | `add-panel` | `view` and `update` |
| [A command](#commands) | `add-command` | `commands.run` |
| [A tool](#tools) | `add-tool` | `input` |

Names here are as in the contract, `crates/gw-plugin-wasm/wit/gausswerk.wit`. In Rust,
`add-menu-item` is `add_menu_item`. Files named here are in `plugins/wasm-example/src`.

## Setting an item up

Each `add-` returns a handle, which you set the item up with: a description, keywords, an icon, a
place on the rail.

- **Drop the handle** and the item stays as you registered it.
- **Keep it**, in a static, to change the item later, with `set-enabled` or `set-checked`.

**The id** you give is the item's own within the plugin: 1 to 64 lowercase letters, digits, `-` and
`_`. Settings are saved by it, so keep it when the name changes.

**Names from a list**, such as menus, roles, icons and keys, are constants in the SDK's `names`
module: `names::role::CLEAN_UP`. A misspelled constant doesn't compile, while a misspelled string
fails only when the plugin loads. `wit/names.txt` lists them all.

> The app may send names newer than your plugin, such as a new kind of event. Keep a `_` arm in a
> `match` on them.

## Menu items

A menu item names its menu: `"file"`, `"edit"` or `"view"`. See `menu.rs` for these:

| To | Use |
|---|---|
| Put it in a submenu | A path, such as `"view/standard-views"`, or your own submenu, from `add-submenu` |
| Grey it until something is selected | `set-needs-selection`, with why |
| Give it a check mark | `set-checked`, or `set-checked-by` to follow one of the view's settings |
| Give it a key | `add-shortcut`, such as `"shift+o"`; call it again for more keys |
| Set it apart in its menu | `set-group` |
| Put it on the rail too | `set-role` and `set-icon` |
| Put it in the selection bar | `set-selection-bar` |
| Open your panel from it | `app-control.show-panel` |

**An item that only changes the view**, such as the camera or the splats' colors, should say so with
`set-view-only`. It can then run while a job does, but it can't edit.

### The clipboard

`app-control.copy-text` puts text on the clipboard. To answer Ctrl+C, X or V, use `set-clipboard`: they
aren't ordinary keys, so `add-shortcut` doesn't take them. While your item runs for a paste,
`app-control.pasted` has the text.

Every item that answers runs, the app's own among them, so leave text that isn't yours alone
(`clipboard.rs`).

## Panels

A panel works in a loop:

1. **`view`** lists the widgets, with the values your plugin keeps.
2. The user changes something.
3. **`update`** hears it as an `event`, and changes your values.
4. **`view`** is asked again.

You can't draw with egui. In return, the app lays your panel out just as it does the built-in ones.

**Keep `view` quick**, as the panel shows its last widgets until it returns. Do slow work in `update`,
or in [a job](sandboxed-background.md#jobs).

### Widgets

Each call on `ui` adds a widget, and returns a handle to set it up with, such as `set-step`,
`set-decimals`, `set-suffix` or `set-hint`.

| For | Use | See |
|---|---|---|
| A number | `slider` | `opacity_filter.rs` |
| On or off | `checkbox` | `opacity_filter.rs` |
| A place, size or turn | `xyz` | `crop_box.rs` |
| A range, picked on a histogram | `histogram` | `range.rs` |
| A chart or a picture | `plot`, `image` | `opacity_filter.rs` |
| Lists and trees | `item`, `begin-branch` | `layers.rs` |
| What should stay in sight below a list | `begin-footer` | `layers.rs` |

Some habits of the built-in panels are worth copying:

- **Offer the way back.** `set-reset` shows a ↺ by a value that isn't at its default. Clicking it
  sends `event.reset`.
- **Say why something is grey.** A widget you grey out with `set-enabled` still shows its hint.
  `begin-together` greys several out, with their labels.
- **Follow the keys held.** `event.shift` and `event.mode` let a button add to the selection with
  Shift.

### While the user drags

`event.done` is false while a drag goes on. Preview on each event, then make one edit once it's true.

If your plugin is slower than the drag, it isn't sent every step: it hears the newest one when it's
ready, and always the last. `histogram` goes further, as the app moves the range itself, so it never
lags.

While the user types in a field, the field shows what they type, whatever `view` says.

### Pictures and plots

Make a picture once with `make-picture`, show it by its handle, and make it again only when the
document changes.

An image or a plot can hear the pointer (`set-hears-pointer`): its events say where it is
(`event.at`) and where it was pressed (`event.pressed-at`). With `set-full-width`, an image can be a
widget of your own.

### Lists and trees

The Layers (Example) panel, in `layers.rs`, has it all:

- **Pick:** an `item` is clicked and double-clicked.
- **Drag:** `set-drag` gives it a kind. `take-beside` and `take-onto` say which kinds may be dropped,
  and `event.dropped` hears it.
- **Right-click:** `begin-menu`, with buttons and checkboxes.
- **Show and hide:** a checkbox before the item, with `set-icons` for its eye.
- **Rename in place:** a text input with `set-focused`. Keep the old name if `event.cancelled`.
- **Bring into view:** `fold.unfold` opens the branch, and `set-reveal` scrolls to the item. Each acts
  once, so the user can scroll away again.

### Drawing over the viewport

`overlay` gets the `camera` and a `painter`, for lines and markers in the scene, and for paths, circles
and text on the screen.

## Commands

A command does something to the scene, with parameters. The app draws its panel, checks the values,
and lets recipes run it. **Prefer one to a panel of your own when its parameters say it all.** See
`commands.rs`.

1. `add-command` in `register`, then `set-role` for the commands rail, or `set-menu`.
2. Add its parameters: `add-switch`, `add-number`, `add-count`, `add-choice`, `add-color`,
   `add-point`.
3. Say what it needs with `add-need`, such as a selection. The app checks that for you.
4. Do the work in `commands.run` (`Plugin::run_command` in the SDK), which gets the values.

It runs as a job in a fresh copy of your plugin, on the document alone: no GPU, panels or camera. If
it can't go on, return an error that says why.

Recipes know it as `<plugin id>/<command id>`. `gwcli` doesn't load sandboxed plugins.

## A panel as a command

When a command needs a panel of its own, turn the panel into one with `panel.set-command`. It opens
over the viewport, like Decimate does (`opacity_filter.rs`).

- **`action`** sets the main button's label, and may say why it can't run now, or what it would make.
  The app asks again whenever the document or your plugin changes.
- **`run-action`** does it, as one undo step or a job.

`view` then draws only the settings. The app shows the result, offers Update when a setting changes,
and shows why a run failed.

Give no label, and it's a **live** command, whose result follows its settings (`range.rs`). If it
works on selected splats, `panel.set-selection-bar` gives it a button there.

## A section of the active object

`panel.set-section` shows your panel among the settings of a layer or another object, instead of as a
page. You choose its group, and the kinds of objects it's for (`notes.rs`).

While it's closed, it's one row. `row` says what's on it:

- a summary, of a word or a number;
- a dot, when something isn't at its default, and whether it offers Reset, which calls `reset`;
- a switch, from `section-row.add-switch`, which `update` hears as it does a checkbox.

`ui.link` leads to another panel.

**Handles in the scene:** those your overlay draws with `painter.scene-handle` can be dragged, whatever
tool is active. `handle-moved` hears the press, the moves and the let-go, where you make one edit.

## Tools

A tool hears the pointer and the keys in `input`, and answers by calling the app. It isn't called
every frame. Start with the Click Select tool in `plugins/starter`, then `tools.rs`.

### Registering one

| Say | With |
|---|---|
| What it does | `set-description`, and `set-help` for more |
| How to use it | `set-instructions` |
| Where it goes on the rail | `set-role`, `set-icon` |
| The keys it reads | `add-key` |
| Its shortcut, which your tools may share | `set-shortcut` |
| Which of the options all tools share it has | `set-shared-options`, by `names::shared_option` |

The shared options are the selection mode, whole Gaussian, the depth limit, Global / Local and soft
selection. The tool's strokes and gizmo follow them by themselves.

### What it can do

- **Select with a stroke** (`stroke`). A `stroke-step` can keep to the surface (`on-surface`), or take
  the splat behind the one clicked (`set-behind`).
- **Get a stroke's hits** instead, to do something else with them, as the Erase Brush does. A pen's
  `pressure` comes with the pointer.
- **Show what a stroke hits** while it's drawn (`stroke-step.preview`): painted, or marked with
  `set-look`. Stripes can't be taken for a selection. It shows until your `hits` has returned. To keep
  the marks after, call `app-control.show-splat-tint` there.
- **Pick a point** on the surface.
- **Show a gizmo**, which can snap (`gizmo.set-snap`), as in `box_select.rs`.

### Drawing its marks

The app asks for them with `marks`: when the tool is picked, after each change to the document or your
plugin, and when you call `redraw`.

- `painter.keep()` keeps those already drawn.
- `painter.selection-color()` is the color to draw a selection in.
- `painter.scene-text` follows a point in the scene. `text` stays put on the screen.

### Work in progress

Say a tool collects points before it's done, as the Tape Measure does. With `set-takes` on its handle,
it gets the app's undo, redo, Escape and Enter while it has some, and hears them in `command`.
`deactivate` is called when another tool is picked, the place to keep what's pending.

### A tool as a command

A tool that ends in one action, like Set Floor in `floor.rs`, is made a command with `tool.set-command`.
It gets the command panel with your options and Cancel, and the same `action` and `run-action` as
[a panel](#a-panel-as-a-command).

- **Enter** runs the action. Then the tool used before comes back.
- **Cancel or Escape** sends `"cancel"` to `command`: drop what was placed.
- **If it fails**, the tool stays, and its panel says why.
