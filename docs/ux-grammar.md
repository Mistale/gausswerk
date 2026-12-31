# UX grammar

How Gausswerk's interface is structured and the rules it follows, so that a user can guess the
next step and a contributor knows where a new feature goes and how it behaves. The shell and every
plugin follow it.

- **Guidelines, not a specification.** Where the app has something this document doesn't mention,
  apply its principles. Where they don't fit, adapt, and record the rule here.
- **A deliberate exception is written down.** A change that breaks a rule on purpose updates the
  rule in the same change, so the document stays true.
- **No feature lists.** The rules name kinds of things (a tool, a command, a section, an object),
  not particular ones, so they hold as features come and go. Examples are illustrative.

## Principle

**The shell owns the visual language; plugins declare what they contribute.** A plugin says what
kind of thing it adds and a few facts about it (its role, what it needs, its summary); the shell
places it, draws its frame and keeps every plugin's contribution looking and behaving alike. A
plugin draws only the inside: its settings, as the kit's forms.

The audience is first-time and occasional users as much as experts: everything a user can do is
in sight or one step away, and nothing is taken away to keep the interface simple.

## The user's model

Four things a user does, each with a fixed place, plus the objects they do them to.

| The user wants to | Concept | Where | At once |
|---|---|---|---|
| Point at something | Tool | The tools rail; its options in the options bar beside it | One active |
| Change something | Command | The commands rail; its panel beside it | One open |
| Adjust what they're working on | Section | The context area | One open |
| See it differently | View | The View menu; the view bar for the common toggles | Any |

**Objects** are what the outliner lists: the Scene, layers, and the parts of layers (a mesh
layer's nodes, the volumes that crop a layer) and of the scene (measurements, saved views, camera
paths). The
active object
is what the sections adjust. A result meant to outlast a command becomes an object: it's listed,
adjusted in its sections, saved with the project and undone like anything else.

### Where a setting belongs

1. **Is it a way of looking?** A view setting, in the View menu (or the view bar). When it's the
   user's own habit rather than this view's, a preference.
2. **Is it started and finished to get a result?** A command.
3. **Otherwise it describes something saved with the project and part of the result** (an
   export, a bake, a render): a section of the object it describes, or of the Scene for what
   applies to the whole scene. If it lasts and has a place in the scene, it may be a new kind of
   object.

### Commands: set up and run, with handles, or live

- **Set up and run.** The panel holds the settings and a result line ("1 200 000 → 600 000
  splats") that says what running now would do.
- **With handles.** A tool with a command panel: the command's handles show in the viewport,
  where the pointer places and drags them, and the change is previewed there before it's
  applied.
- **Live.** The result follows the settings as they change (selecting by rules). There's no main
  button, since every change runs it again, in place of its last result. The panel says what the
  settings have made ("12 480 selected"), and `Close  Esc` leaves it, keeping the result.

A live command's **settings** say what was asked for, and stay as they are when the result is undone.
**What they've made** is read from the document, so it's always true. A control that goes back with
undo shows a value the document holds, as a section's do.

All three open the same way, show in the same panel and end with the same key.

### No modes

There are no workspaces or modes. What the context area shows follows the active object; the
Scene object at the top of the outliner holds what applies to the whole scene. Hiding the panels
(Ctrl+Space) is a view setting: the panels go, the viewport stays, with the open command's panel
if there is one.

Scene and layer settings never share the context area: one object is active at a time. A layer's
section that depends on a Scene setting says how the layer takes it and links to the Scene's
section, which makes the Scene active.

### Handles of the active object

An object can have handles in the viewport, shown while it's active. Handles change an object's
shape or direction; moving, turning and scaling it as a whole is the transform tools'.

An active object without handles is outlined, with its name, so it can be found in the viewport. A
layer's outline shows only for a moment, when the layer becomes active while others show: one layer
is nearly always active, and a box that stayed would be round the scene all the time.

- Handles work with any tool: a drag that starts on a handle moves the handle, anything else goes
  to the tool. Settings that are positions or directions are changed by pointing at them, without
  a tool or a mode of their own.
- Handles are drawn over the scene, so one behind something can still be grabbed.
- A handle for a point on the scene (what a camera looks at) goes onto the surface under the
  pointer, and across the view where there's none; one for a place in open space (a camera's
  eye) moves across the view, as far away as it was.
- A handle's values are also in its object's sections, for exact input.

### Objects of the scene

Objects drawn in the viewport rather than seen in it (a saved view's camera, a camera path) are
picked by clicking them, with any tool, as in the outliner: over one, the pointer is a pointing
hand, and a click there is the object's, not the tool's. A drag that starts elsewhere and passes
over one stays the tool's.

## The outliner

One tree lists every object, grouped by type, under the Scene:

```text
Scene
├─ Splats
│   └─ Kitchen_scan
│       └─ Crop box     a part, under its layer
├─ Meshes
│   └─ Chair.glb        expands to its nodes
├─ Measurements
├─ Views                a saved camera each, with a button that goes there
└─ Paths                a camera path each: its timeline is its object bar
```

- Rows have a visibility toggle; a row's own commands (rename, duplicate, merge into,
  delete) are in its ⋯ and right-click menu, and act on the row without selecting it.
- What becomes active elsewhere (a click in the viewport, a command that adds a layer) is unfolded to
  and scrolled to.
- Within a group the user decides the order. Groups fold; an empty group isn't shown.
- While dragging, valid targets highlight and the rest dim. Dropping a layer on another of the
  same type merges them.

### The active layer and the selection

One thing at a time is what the user works on: highlighted, with the gizmo, Delete and the
sections all about it.

- **Layers are where you work.** One layer is active, highlighted in the outliner: its sections
  are in the context area, and what adds parts adds them to it.
- **The selection lies in the active layer:** its splats, or its faces. Selection tools, the
  Edit menu's selection, hiding and locking items and brushes that change splats or faces work there only.
  Making another layer active clears the selection, as an undo step of its own. A command that adds
  a layer, which becomes the active one, clears it as part of its step.
- **A click selects what it sees,** the nearest splat or face under the pointer. A plain click on
  another layer's makes that layer active and selects there; a click that adds or takes away
  leaves other layers alone.
- **Parts and the Scene are picked instead of splats or faces.** Picking one (in the outliner, the
  viewport or the selection bar) makes it the active object and clears the selection. Selecting
  splats or faces, or nothing, lets go of it, and its layer is active again (for the Scene or
  an object of the scene, the layer that was). A part just made is selected.
- **The transform tools move the selection, otherwise the active object.** Their gizmo sits on
  what moves, and the placement section says when the selection is what moves. With nothing
  they could move (the Scene active, nothing selected) they show no gizmo and the instructions say
  why, rather than falling back to something that isn't picked.
- **Commands work on the selection, otherwise on the active layer** (a part's layer, for a part).
  With no layer active (the Scene or an object of the scene) and nothing selected, a command that works on
  a layer is disabled and says to pick one, as the transform tools show no gizmo. None works on
  every layer at once.
- **What is cut away or hidden is deselected.**

## The context area

Below the outliner and the active object's header, in the same card, the context area holds one
thing at a time: a page opened from a menu or the palette, or else the active object's sections.
× or Escape closes the page and brings the sections back. Asking for a section the active object
doesn't have makes an object that has it active.

### The object header

Under the tree: the active object's name (double-click renames), its ⋯ menu, and one line of
counts in the monospace face. A second line appears only when it says something.

### Sections

An ordinary layer shows no more than 7–8 section rows; more means something belongs in a command
or on the Scene.

1. **Only what applies is shown.** A section declares the objects it applies to. Commands, unlike
   sections, show disabled with the reason, because that teaches what they need; a section that
   doesn't apply has nothing to teach.
2. **A fixed order.** Sections declare a group and an order within it, and the shell sorts them:
   placement first, then appearance, then information. A third-party section lands in its group,
   not last.
3. **A closed row can be read.** It has, besides its title:
   - a dot, when the section isn't at its defaults. Under the pointer it's ↺, and a click resets the
     whole section, as one undo step;
   - on/off settings, as icon toggles, each with a badge while it isn't at its default. A choice
     between modes goes inside, as words;
   - at most a summary: a plain fact, a word or a number ("8 cameras", "None"). It never describes
     settings in prose or says what changed.
4. **Two levels inside.** The common settings show; the rest is under an "Advanced" fold that the
   shell draws the same way everywhere.
5. **A value is a line.** Its label is in a column the section's lines share, and the value is as wide
   as the rest.
   - While it isn't at its default, ↺ is at the end: its tooltip says the default, and a click resets
     the value, as one undo step. ↺ and the row's dot are the only resets: there's no "Reset color".
   - In a narrow column, a slider and X, Y and Z fields go under their label. What still doesn't fit is
     cut at the column's edge, never drawn past it.
6. **One open at a time.** Opening a section closes the other. The open section is remembered per
   kind of object.

## Commands

### The command panel

The open command shows in a panel beside the commands rail, at the viewport's lower left: its
icon and title, the plugin's settings, the result line, and two buttons with their keys:
`Close  Esc` and the main button named by its verb (`Decimate  Enter`). The first says Cancel
only while leaving drops something (a running job, placed handles), Close when it drops nothing.
The shell draws all but the settings.

- The settings are lines, as a section's values are (Sections, rule 5): ↺ on one not at the
  command's default. What only changes the view (Preview) isn't a setting, and what the user
  builds up (a rule, a list's entries) has no default: neither has ↺.
- A disabled main button says why under it, and only there.
- The keys are on the buttons, so the instructions don't repeat them.
- A click anywhere on the header folds the panel to that one line, with the same arrow as a
  section's row. Folded, the header takes the footer's `Close  Esc` (or `Cancel  Esc`), so
  what Escape does stays in sight.

### Lifecycle

1. **Open.** From its rail button, the palette (Ctrl+K), the selection bar, or F4 (the last
   command again, with its settings). Opening another command closes the open one.
2. **Set up.** Close (Esc) closes the panel: nothing has happened, and the settings stay for next
   time. The main button (Enter) runs the command.
3. **Run.** The job shows in the panel's header, and nowhere else. The settings and the main
   button are disabled while it runs; Close becomes Cancel, which cancels the job and sets the
   panel up again, with nothing changed. A command without a job goes straight on.
4. **Applied.** The panel folds to its header, which reads the result: it's said there rather
   than in a toast.
   - Changing a setting brings **Update** (Enter), which replaces the result with one made with the
     settings as they are now, leaving one step in the history. Cancelling an Update keeps the
     result it was replacing.
   - When the result stops being the history's last step (another edit, an undo), the panel is set up
     again.
   - To run again on top of the result, the user opens the command again.

A command whose result is outside the scene (a saved file) has no Applied state: when its run
ends the panel is set up again, ready to run once more, and a Done toast says what it made.

Enter is the open command's. Escape ends what the tool or the handles have in hand first (a shape
being drawn, a point being dragged), then the open command.

### Commands with handles

Picking one opens its panel and shows its handles; navigation and the view work as usual. The
footer is the same: Cancel discards what was placed, the main button applies it, and either way
the panel closes and the tool used before comes back. Leaving any other way (picking a tool,
opening another command) keeps the work for when it's picked again, or applies a preview that
can't wait, which can be undone.

## Concurrency

Two promises: **no work is lost, and nothing changes behind the user's back.**

1. **One command at a time.**
2. **Set-up-and-run commands lock nothing.** Tools, the outliner, the sections and the selection
   work while the panel is open; the result line follows.
3. **A command with handles holds the scene while its preview shows.** Nothing else changes the
   scene until it's applied or cancelled: the edits elsewhere are disabled or wait, saying why.
   The active object's handles don't show meanwhile.
4. **Jobs lock the scene while they run.** Navigation, the view and picking in the outliner keep
   working. A key or click that would change the scene makes the instructions, which say editing is
   paused, flash.
   - A job shows its progress in one place: the open command's in its panel's header, any other in the
     top bar (or, while the panels are hidden, in a tray at the viewport's lower left).
5. **Sections change data directly**, each change one undo step (a drag is one step). Whenever
   edits are held back, they're disabled, saying why, and handles show but don't move.
6. **The view can always change.**

The user is always in one of three visible states: *working freely* (the sections show), *in a
command* (its panel shows and its rail button has the accent outline), or *job running* (its
command's panel header shows it, or else the top bar).

## Feedback

Every message shows where the user is already looking, for as long as it's needed. Modal dialogs
are only for decisions that can't be undone and must be answered, such as unsaved changes. The
same information is never shown in two places at once.

| Kind | Where | How long |
|---|---|---|
| Done | A toast above the selection bar, with Undo; for a command whose panel is open, its header instead | A few seconds |
| A passing remark | One toast, which the next replaces | A few seconds |
| Warning | A toast with Details | Until closed |
| Can't run | The disabled main button, with the reason under it | While it holds |
| A job failed | A red toast: what happened, that nothing was changed, what to do; in the open panel too, whose button reads Try again; from a closed panel the toast offers to open it | Until closed |
| Other errors | A red toast with Details | Until closed |

Closed warnings and errors stay in Help ▸ Messages.

**Writing a message:** what happened, why, what to do, in that order ("Not enough GPU memory for
1 200 000 splats. Lower Keep, or decimate a selection first."). Say whether anything changed. No
error codes in the headline: they go under Details. Numbers in the monospace face.

## Interaction grammar

1. **Object first, then verb.** Select, then act. A command that lacks its input is disabled and
   says why.
2. **State shows where it belongs.** There is no status bar. The active tool is its filled rail
   button and the instructions. The selection is the selection bar. The active object is
   highlighted in the outliner. The open command is its panel and its rail button's accent
   outline. A job is in its command's panel, or else the top bar. Unsaved changes are the dot
   after the file's name.
3. **Every command has the same lifecycle** (a live one runs at each change instead of at its
   main button).
4. **One way to each command, plus shortcuts.** Commands with a panel: the commands rail and the
   palette, and the selection bar when they fit a selection. Quick commands without settings: the
   Edit menu, the selection bar and their keys. The menus hold the document, editing, the view and
   help, not commands with a panel.
5. **The app suggests the next step.** The selection bar offers the commands that fit the
   selection. The palette lists the recently used first.
6. **Fixed zones with a fixed meaning.**
7. **Color and shape mean one thing each.** None of these is decoration:
   - filled: the active tool;
   - accent outline and tint: the open command;
   - red: destructive or failed;
   - a dot on a row: not at its defaults; ↺ at a value's end: not at its default;
   - the selection's color, in the viewport: what's selected or active (the theme's, or the user's own);
   - stripes, in the viewport: what a tool's strokes marked, as a flat color would read as selected;
   - a look of its own: the preview.
8. **Words are short; icons carry the rest.**
   - An option is a recognisable icon or a word or two, never a sentence and never on two lines.
   - Options to pick one of sit side by side on one track, so they read as one control.
   - Every icon has a tooltip, one card, that starts with its name and key and then says what it does.
   - Values are shown as values, never described in prose.
   - Names and labels have no full stop. Descriptions (what something does, why it's disabled) are
     sentences that end with one.

## Screen zones

The shell places each contribution by its kind and role; no plugin picks its own place.

- **Top bar:** the File, Edit, View and Help menus (folded into ☰ in a narrow window); the file's
  name with its unsaved dot; Undo and Redo, with the history in Undo's dropdown; at the right, a
  running job with Cancel, and the search (Ctrl+K).
- **Column, right:** one card with the outliner on top and the context area below, split by a
  divider the user can drag.
- **Viewport:** the rest floats over it, each piece in a place of its own:
  - *Top left,* the tools rail.
  - *Top, right of the tools rail,* [the options bar](#the-options-bar).
  - *Top right,* the view bar: the view toggles used most, all in the View menu too, with the
    view cube under it.
  - *Lower left,* the commands rail, and beside it the open command's panel, bottom-aligned.
  - *Lower right,* the instructions.
  - *Bottom center,* [the selection bar](#the-selection-bar), with toasts above it.

Until a scene is open, the viewport holds the welcome screen, and around it shows only what works
without a scene: the top bar's menus and search. The rails, the options bar, the view bar, the
column, undo and redo come with the scene, and tools' keys work from then on; a page opened before
then brings the column.

Panels are rounded surfaces over the viewport. Numbers (counts, values, results, shortcuts) use
the monospace face.

### The options bar

The active tool's options, on one line, as icons and short values, as wide as they are. Nothing else
lives there: a command with handles has its options in its panel.

- **Only what applies shows:** a button for the selection only while there's one, and an option of one
  of the tool's modes only in that mode. Those come after the ones the modes share, which so keep
  their place.
- **What's rarely changed** is in the popup at its end.

### The selection bar

It shows while there's a selection. While nothing is selected, the active object's bar is in its
place, if it has one (a camera path's timeline).

- **It stays on the bottom edge,** as near the center as fits beside the command panel. Only in a
  window too narrow for that does it go above the panel, lined up with it.
- **It doesn't dodge the instructions:** where they meet, it covers them.

### The instructions

What the active tool (or command with handles) does with the mouse and keys, in its current
state only: the one place a tool explains how it's used. Shadowed text without a card, since
they're hints the selection bar may cover.

1. **The heading** is the tool's name; with no tool, what the mouse does in its place (the
   camera, flying, walking).
2. **A line for its state**, only while it has one ("Next, point 2 on the reference").
3. **A row per gesture or key:** the gesture first, short, in the monospace face, in a column, at
   the top of its row; what it does after it, starting with a verb ("Drag  select in a box",
   "Ctrl+Z  step back"). Last, "F1  all controls", which opens Controls with every key.

No row is a sentence of its own: what a tool is for is its tooltip's, and what a setting does is
the setting's tooltip's.

### Menus

| Menu | Holds |
|---|---|
| File | The document: new, open, import, save, export, and what attaches to the project |
| Edit | Undo and history; the clipboard; selecting; hiding, locking and deleting; preferences |
| View | Framing, standard views and projection; overlays and how splats are drawn; whether right-drag flies or walks; plugins' pages; Hide Panels |
| Help | Finding a command, Controls, messages, plugins, licenses, about |

## Tools, commands and the rails

### Two rails

Every tool and every command has a button of its own, in sight all the time: a user finds one by
looking, not by remembering where it was put. They're on two rails at the left edge, both two
buttons wide:

- **The tools rail,** at the top, holds the tools and one-click actions (which add an object for
  the handles and sections to work on). The active tool's button is filled, and its options are in
  the options bar beside the rail.
- **The commands rail,** at the bottom, holds the commands, those with handles included. The open
  command's button has the accent outline, and its panel opens beside the rail.

**Why two?** Each rail's place says where its result shows: options at the top, a panel at the bottom.
And a tool and a command are often in use at once, so separate rails keep the filled button and the
outlined one from reading as the same kind of state.

Each rail has a small caption, and a button's tooltip gives its role, its name, key and what it does.
A button never changes size with its state or the pointer.

When the window is too short for both, the commands rail folds into one button whose flyout holds
the same grid; the tools rail never folds.

### Roles

Buttons are grouped on both rails by one fixed set of roles, by the user's task: Select,
Transform, Clean up, Color, Measure, Create, Output. A role's buttons start a new row, and a thin line
divides the roles. A plugin picks a role rather than getting a group of its own; one that picks
none lands in More, the last group.

Roles follow the task, not what a feature makes: something that adds an object to trim the scene
with is Clean up, because that's what the user reaches for it to do. Create is for what makes a
new layer, named by what it makes. Output is for what makes something to show elsewhere (an
image, a video) from the scene, which it leaves as it is. Navigation isn't a role: it works with every tool and command.

**Keys.** A tool's key activates it; keys show in tooltips and Controls. Escape doesn't switch
tools.

## Plugin contract

| A plugin contributes | It declares | The shell |
|---|---|---|
| Tool | name, icon, role, key, keys and instruction text, options | Tools rail, options bar, instructions, Controls |
| Command | title, icon, role, needs, main action (verb, why not, result line), fits a selection, handles | Commands rail, palette, selection bar, the command panel, enabling |
| Quick command | menu, key, fits a selection | Menus, selection bar, palette |
| Section | applies to, group and order, summary, edited, row toggles, Advanced | Shows, orders and draws the row and the fold |
| Object's handles | the handles of the active object a section belongs to | Draws them over the scene, gives them the pointer |
| Objects of the scene | what of them is under the pointer, how near | Picks the nearest on a click, shows the hand |

## Testing the grammar

A first-run flow is the yardstick: open a file, look around, straighten the scene, trim it, remove
junk, export. A new user should get through it without searching, using only patterns that hold
in the rest of the app.
