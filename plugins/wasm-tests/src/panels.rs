//! Panels: one with each of the widgets that need the most of the host, which
//! says what it last heard from them; two whose picture and plot the host
//! turns away; one that counts how often it's viewed, one whose view never
//! ends, one whose row isn't closed, one that tints the selected faces and one
//! that says why its setters are refused.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use gausswerk_plugin::editing::{StateChange, change_states};
use gausswerk_plugin::job_control::{hand_back, start_job, warn};
use gausswerk_plugin::prelude::*;
use gausswerk_plugin::requests::job_ended;
use gausswerk_plugin::types::{FaceBits, FaceSet};

/// Every panel: id and title.
const PANELS: [(&str, &str); 8] = [
    ("widgets", "New Widgets"),
    ("bad-image", "Bad Image"),
    ("bad-plot", "Bad Plot"),
    ("views", "Views"),
    ("slow", "Slow View"),
    ("unclosed", "Unclosed Row"),
    ("tint", "Tint Test"),
    ("refused", "Refused Setters"),
];

/// How often the Views panel was asked for its widgets.
static VIEWS: AtomicU32 = AtomicU32::new(0);

pub(crate) fn register(app: &Registrar) -> Result<(), String> {
    for (id, title) in PANELS {
        let panel = app.add_panel(id, title)?;
        // The selection bar has commands, and this is a page.
        if panel.set_selection_bar("", 0).is_ok() {
            return Err(format!("{title} has a button in the selection bar"));
        }
    }
    Ok(())
}

/// The New Widgets panel's state.
struct Widgets {
    amount: f64,
    steps: f64,
    notes: String,
    /// Which way round the checkerboard is.
    flipped: bool,
    /// The checkerboard both ways round, made once each and kept.
    checkers: [Option<Picture>; 2],
    /// What the panel last heard.
    last: String,
}

static WIDGETS: Mutex<Widgets> = Mutex::new(Widgets {
    amount: 2.5,
    steps: 0.5,
    notes: String::new(),
    flipped: false,
    checkers: [None, None],
    last: String::new(),
});

/// A 4 by 4 checkerboard of red and clear pixels.
fn checkerboard(flipped: bool) -> Vec<u8> {
    (0..16)
        .flat_map(|k| {
            let on = (k % 4 + k / 4) % 2 == flipped as usize;
            if on { [255, 0, 0, 255] } else { [0, 0, 0, 0] }
        })
        .collect()
}

/// A plot of `points`.
fn plot(ui: &Ui, id: &str, label: &str, points: &[(f64, f64)]) -> Result<(), String> {
    let plot = ui.plot(id, label);
    plot.add_series("Squares", points, Some((0.2, 0.8, 0.3)))?;
    plot.set_axes("x", "x²")?;
    plot.set_height(80.0)
}

pub(crate) fn view(panel: &str, ui: &Ui) -> Result<(), String> {
    let mut w = WIDGETS.lock().unwrap();
    match panel {
        // How often the host asks: it should keep the last view until
        // something changes. And a job and an edit asked for at the wrong
        // time, a job's end that was never asked for, and a result and a
        // warning outside a job.
        "views" => {
            let n = VIEWS.fetch_add(1, Ordering::Relaxed) + 1;
            let job = start_job("Job", "endless", &[]).err().unwrap_or_default();
            let edit = change_states(&SplatSet::Indices(vec![1]), StateChange::Delete, "Delete")
                .err()
                .unwrap_or_default();
            let ended = job_ended(12345).err().unwrap_or_default();
            let handed = hand_back(&[1]).err().unwrap_or_default();
            let warned = warn("Late", None).err().unwrap_or_default();
            ui.text(&format!("Viewed {n} times"));
            ui.button("again", "Again");
            for refused in [job, edit, ended, handed, warned] {
                ui.text(&refused);
            }
        }
        "slow" => loop {
            std::hint::black_box(());
        },
        "unclosed" => ui.begin_row(),
        "tint" => {
            ui.button("tint", "Tint");
            ui.button("clear", "Clear");
            ui.button("mark", "Mark");
            ui.button("more", "Mark More");
            ui.button("unmark", "Unmark");
        }
        "widgets" => {
            let amount = ui.number("amount", "Amount", w.amount);
            amount.set_range(Some(0.0), Some(10.0))?;
            amount.set_speed(0.1)?;
            amount.set_decimals(2)?;
            amount.set_suffix(" m")?;
            let steps = ui.slider("steps", "Steps", w.steps, 0.0, 1.0);
            steps.set_step(0.25)?;
            steps.set_decimals(2)?;
            ui.text_input("notes", "Notes", &w.notes).set_rows(3)?;
            let flipped = w.flipped as usize;
            if w.checkers[flipped].is_none() {
                w.checkers[flipped] = Some(make_picture(4, 4, &checkerboard(w.flipped))?);
            }
            if let Some(checker) = &w.checkers[flipped] {
                let (width, height) = (checker.width(), checker.height());
                ui.heading(&format!("{width} by {height} pixels"));
                let image = ui.image("checker", "Checkerboard", checker, 32.0, 32.0);
                image.set_full_width()?;
                image.set_hears_pointer()?;
            }
            ui.button("again", "Again");
            ui.button("flip", "Flip");
            let squares: Vec<_> = (0..5).map(|x| (x as f64, (x * x) as f64)).collect();
            plot(ui, "curve", "Curve", &squares)?;
            ui.progress(0.25, "");
            ui.text(&w.last);
        }
        // Setters with what they can't take, or of another kind of widget.
        "refused" => {
            let number = ui.number("number", "", 1.0);
            let choice = ui.choice("choice", "", &["A".into(), "B".into()], 0);
            let histogram = ui.histogram("histogram", "", &[(1.0, 0.0)], 0.0, 1.0);
            let refused = [
                number.set_digits(0),
                number.set_max_decimals(16),
                number.set_pressed(),
                choice.set_option_headings(&[(2, "C".into())]),
                histogram.set_bar_hints(&["1".into(), "2".into()]),
                histogram.set_height(0.0),
                choice.set_wraps(),
                ui.text("").set_reveal(),
            ];
            for refused in refused {
                ui.text(&refused.err().unwrap_or_else(|| "done".into()));
            }
        }
        // 3 bytes for 4 pixels.
        "bad-image" => {
            let picture = make_picture(4, 4, &[0; 3])?;
            ui.image("image", "", &picture, 32.0, 32.0);
        }
        "bad-plot" => plot(ui, "plot", "", &[(0.0, 0.0), (1.0, f64::NAN)])?,
        _ => return Err(format!("no panel {panel}")),
    }
    Ok(())
}

pub(crate) fn update(panel: &str, event: &Event) -> Result<(), String> {
    match panel {
        "widgets" => update_widgets(event),
        "tint" => update_tint(event),
        "views" => Ok(()),
        _ => Err(format!("no panel {panel}")),
    }
}

/// The Tint Test's buttons: Tint asks for one with no color and one of a
/// primitive that isn't there too, and says why they're refused.
fn update_tint(event: &Event) -> Result<(), String> {
    match event.id().as_str() {
        "clear" => return app_control::clear_face_tint(),
        "mark" => return mark_splats(),
        "more" => {
            let look = TintLook::new((0.0, 1.0, 1.0));
            return ["a", "b", "c"].iter().try_for_each(|name| {
                app_control::show_splat_tint(name, &SplatSet::Selected, &look)
            });
        }
        "unmark" => return app_control::clear_splat_tint("rest"),
        _ => {}
    }
    app_control::show_face_tint(&FaceSet::Selected, (0.0, 1.0, 0.0))?;
    let nowhere = FaceSet::Faces(vec![FaceBits {
        layer: 1,
        node: 0,
        primitive: 7,
        bits: vec![1],
    }]);
    let refused = [
        app_control::show_face_tint(&FaceSet::Selected, (2.0, 0.0, 0.0)),
        app_control::show_face_tint(&nowhere, (1.0, 0.0, 0.0)),
    ]
    .map(|r| r.err().unwrap_or_default());
    app_control::status(&refused.join("; "))
}

/// Marks two splats and one that isn't there in stripes, and the rest in a
/// color; and says why looks and marks that can't be had are refused.
fn mark_splats() -> Result<(), String> {
    let stripes = TintLook::new((1.0, 0.0, 0.0));
    stripes.set_pattern(Some(names::tint_pattern::RISING_STRIPES))?;
    let two = SplatSet::Indices(vec![0, 1, 1_000_000]);
    app_control::show_splat_tint("object", &two, &stripes)?;
    let flat = TintLook::new((0.0, 0.0, 1.0));
    flat.set_pattern(Some(names::tint_pattern::FALLING_STRIPES))?;
    flat.set_pattern(None)?;
    flat.set_fill(0.25)?;
    let refused = [
        flat.set_fill(2.0),
        flat.set_pattern(Some("plaid")),
        app_control::show_splat_tint("rest", &two, &TintLook::new((2.0, 0.0, 0.0))),
        app_control::show_splat_tint("rest", &SplatSet::Layer(77), &flat),
    ]
    .map(|r| r.err().unwrap_or_default());
    app_control::show_splat_tint("rest", &SplatSet::Unselected, &flat)?;
    app_control::status(&refused.join("; "))
}

/// The keys held for `event` and the mode they pick, or nothing for none.
fn held(event: &Event) -> String {
    let keys = [
        ("shift", event.shift()),
        ("alt", event.alt()),
        ("ctrl", event.ctrl()),
        ("command", event.command()),
    ];
    let held: Vec<&str> = (keys.iter().filter(|(_, on)| *on))
        .map(|(key, _)| *key)
        .collect();
    match &held[..] {
        [] => String::new(),
        held => format!(" with {}: {:?}", held.join(" "), event.mode()),
    }
}

/// Keeps what the New Widgets panel heard, for it to say.
fn update_widgets(event: &Event) -> Result<(), String> {
    let mut w = WIDGETS.lock().unwrap();
    let done = if event.done() { "done" } else { "not done" };
    let id = event.id();
    w.last = match (id.as_str(), event.number(), event.text()) {
        ("amount", Some(v), _) => {
            w.amount = v;
            format!("amount {v}, {done}")
        }
        ("steps", Some(v), _) => {
            w.steps = v;
            format!("steps {v}, {done}")
        }
        ("notes", _, Some(text)) => {
            let last = format!("notes {text:?}, {done}");
            w.notes = text;
            last
        }
        ("checker", ..) => {
            let (x, y) = event.at().ok_or("nowhere")?;
            let (from_x, from_y) = event.pressed_at().ok_or("not pressed")?;
            let clicks = u32::from(event.clicked()) + u32::from(event.double_clicked());
            format!("checker {x:.2} {y:.2} from {from_x:.2} {from_y:.2}, {clicks} clicks, {done}")
        }
        ("again", ..) => format!("again{}", held(event)),
        ("flip", ..) => {
            w.flipped = !w.flipped;
            "flipped".into()
        }
        _ => return Err(format!("no widget {id}")),
    };
    Ok(())
}
