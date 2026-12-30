//! The Mark Test, a tool: it says which keys and pointer events it hears, asks
//! for handles, previews and gizmos it can't have, and draws a mark of each
//! kind.

use std::sync::Mutex;

use gausswerk_plugin::editing::{StateChange, change_states};
use gausswerk_plugin::prelude::*;
use gausswerk_plugin::read_stroke_hits;
use gausswerk_plugin::tool_control::{
    GizmoTransform, ScreenShape, StrokeHits, hide_gizmo, pick_surface, redraw, show_gizmo, stroke,
};

use crate::select_above;

const YELLOW: Rgba = (1.0, 0.8, 0.1, 1.0);

/// What the Mark Test's last pointer event left for `marks` to draw.
static MARK_TEST: Mutex<Option<MarkTest>> = Mutex::new(None);

#[derive(Clone, Copy)]
enum MarkTest {
    /// After a press: a mark of each kind.
    Every(Pixel),
    /// After a drag: a mark that isn't a number, which the app turns away.
    NotANumber,
}

/// The Mark Test's gizmo: at the origin, unturned, unscaled.
const UNMOVED: GizmoTransform = GizmoTransform {
    translation: (0.0, 0.0, 0.0),
    rotation: (1.0, 0.0, 0.0, 0.0),
    scale: (1.0, 1.0, 1.0),
};

/// Adds the Mark Test with a shortcut the app has (Box Select's), which it
/// goes without, asking on the way for keys and a shared option a tool can't
/// have, which fail, as the log says: a plugin that `?`s them isn't loaded.
pub(crate) fn register(app: &Registrar) -> Result<(), String> {
    let test = app.add_tool("marks", "Mark Test")?;
    test.set_shortcut("q")?;
    let mut refused = Vec::new();
    for key in ["delete", "h", "escape", "d", "f5"] {
        refused.push(test.add_key(key, "").err().unwrap_or_default());
    }
    // A name the app doesn't have leaves those shown as they were.
    test.set_shared_options(&[names::shared_option::SOFT_SELECTION.into()])?;
    let sideways = test.set_shared_options(&["sideways".into()]);
    refused.push(sideways.err().unwrap_or_default());
    log(&format!("Mark Test: {}", refused.join("; ")));
    Ok(())
}

/// A press asks for a mark of each kind and shows a gizmo at the origin, asking
/// for handles it can't have too; a drag deletes splat 1 and asks for a mark
/// that isn't a number; a release fails, so its edit isn't made. A hover asks
/// for previews and gizmos that can't be shown. Delete deletes splat 2; each
/// key says whether it went down or up.
pub(crate) fn input(input: &InputEvent) -> Result<(), String> {
    let kind = input.kind();
    if let (InputKind::KeyDown | InputKind::KeyUp, Some(key)) = (kind, input.key()) {
        if key == "delete" && kind == InputKind::KeyDown {
            change_states(&SplatSet::Indices(vec![2]), StateChange::Delete, "Delete")?;
        }
        let way = if kind == InputKind::KeyDown {
            "down"
        } else {
            "up"
        };
        let again = if input.repeat() { " again" } else { "" };
        return app_control::status(&format!("{key} {way}{again}{}", held(input)));
    }
    let mut refused = Vec::new();
    match kind {
        InputKind::Press => {
            // Handles it can't have are refused, and leave those it has.
            let gizmo = show_gizmo(UNMOVED)?;
            gizmo.set_handles(&["translate".to_string()])?;
            refused.push(gizmo.set_handles(&[]).err().unwrap_or_default());
            let spin = gizmo.set_handles(&["spin".to_string()]);
            refused.push(spin.err().unwrap_or_default());
            let sideways = gizmo.set_orientation("sideways");
            refused.push(sideways.err().unwrap_or_default());
            *MARK_TEST.lock().unwrap() =
                Some(MarkTest::Every(input.position().unwrap_or_default()));
        }
        InputKind::Drag => {
            change_states(&SplatSet::Indices(vec![1]), StateChange::Delete, "Delete")?;
            *MARK_TEST.lock().unwrap() = Some(MarkTest::NotANumber);
        }
        InputKind::Release => {
            *MARK_TEST.lock().unwrap() = None;
            change_states(&SplatSet::Indices(vec![3]), StateChange::Delete, "Delete")?;
            return Err("released".into());
        }
        InputKind::Hover => {
            // Refused, and the call carries on: a box behind another, a
            // preview outside a stroke's first step, and one that isn't a
            // number.
            let corners = ((0.0, 0.0), (1.0, 1.0));
            let rect = stroke(&ScreenShape::Rect(corners), SelectionMode::Set)?;
            refused.push(rect.set_behind(1).err().unwrap_or_default());
            let step = stroke(&ScreenShape::Click((0.0, 0.0)), SelectionMode::Set)?;
            refused.push(step.preview().err().unwrap_or_default());
            step.begin();
            step.for_tool();
            let preview = step.preview()?;
            refused.push(preview.set_strength(f32::NAN).err().unwrap_or_default());
            preview.set_color(Some((0.0, 0.0, 1.0)))?;
            preview.set_mode(names::paint_mode::TINT)?;
            preview.set_strength(0.5)?;
            preview.set_flatten(0.25)?;
            preview.set_opacity(Some(0.75))?;
            preview.set_only_selected(true);
            let purple = preview.set_look(&TintLook::new((0.5, 0.0, 9.0)));
            refused.push(purple.err().unwrap_or_default());
            let look = TintLook::new((0.0, 1.0, 0.0));
            look.set_pattern(Some(names::tint_pattern::FALLING_STRIPES))?;
            preview.set_look(&look)?;
            // So are gizmos that can't be shown, each with its reason.
            let bad = [
                GizmoTransform {
                    translation: (f32::NAN, 0.0, 0.0),
                    ..UNMOVED
                },
                GizmoTransform {
                    rotation: (0.0, 0.0, 0.0, 0.0),
                    ..UNMOVED
                },
                GizmoTransform {
                    scale: (1.0, 0.0, 1.0),
                    ..UNMOVED
                },
            ];
            for transform in bad {
                refused.push(show_gizmo(transform).err().unwrap_or_default());
            }
        }
        _ => {}
    }
    redraw()?;
    app_control::status(&format!(
        "{}{}; {}",
        input.kind_name(),
        held(input),
        refused.join("; ")
    ))
}

/// Asks for GPU work, and for a pick, which `hits` can't: there's no pointer
/// to pick under.
pub(crate) fn hits(hits: &StrokeHits) -> Result<(), String> {
    let hits = read_stroke_hits(hits);
    let refused = pick_surface((0.0, 0.0), 0).err().unwrap_or_default();
    app_control::clear_splat_colors()?;
    select_above(0.5, "Select Brighter than Grey")?;
    app_control::status(&format!("{} hits ({refused})", hits.len()))
}

/// The keys held for `input` besides Shift, or nothing for none.
fn held(input: &InputEvent) -> String {
    let keys = [
        ("alt", input.alt()),
        ("ctrl", input.ctrl()),
        ("command", input.command()),
    ];
    let held: Vec<&str> = (keys.iter().filter(|(_, on)| *on))
        .map(|(key, _)| *key)
        .collect();
    match &held[..] {
        [] => String::new(),
        held => format!(" with {}", held.join(" ")),
    }
}

/// The Mark Test's marks, as its last pointer event left them.
pub(crate) fn marks(painter: &Painter) -> Result<(), String> {
    match *MARK_TEST.lock().unwrap() {
        Some(MarkTest::Every(at)) => {
            let path = painter.path(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)], true);
            path.set_color(YELLOW);
            path.set_fill(YELLOW)?;
            let circle = painter.circle(at, 5.0);
            circle.set_color(painter.selection_color());
            circle.set_width(1.5)?;
            painter.text((20.0, 20.0), "text").set_color(YELLOW);
            let line = painter.scene_line((0.0, 0.0, 0.0), (1.0, 0.0, 0.0));
            line.set_width(2.0)?;
            line.set_color(YELLOW);
            painter.scene_marker((0.0, 1.0, 0.0), 4.0).set_color(YELLOW);
        }
        Some(MarkTest::NotANumber) => {
            painter.circle((f32::NAN, 0.0), 5.0);
        }
        None => painter.keep(),
    }
    Ok(())
}

/// The Mark Test's gizmo can't be shown again or hidden while it's dragged,
/// which it says; once let go it hides it.
pub(crate) fn gizmo_moved(done: bool) -> Result<(), String> {
    let status = if done {
        hide_gizmo()?;
        "let go".to_owned()
    } else {
        let shown = show_gizmo(UNMOVED).err().unwrap_or_default();
        let hidden = hide_gizmo().err().unwrap_or_default();
        format!("dragged; {shown}; {hidden}")
    };
    app_control::status(&status)
}
