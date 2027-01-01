//! The menu items, by what the tests call them. Those here never end, crash,
//! take too much memory or change their own name; the rest are in the other
//! modules.

use std::sync::Mutex;

use gausswerk_plugin::job_control::start_job;
use gausswerk_plugin::names::menu::{EDIT, VIEW};
use gausswerk_plugin::prelude::*;

use crate::{edits, meshes, requests, scene};

/// The item that's given another name once it's run.
static RELABEL_ITEM: Mutex<Option<MenuItem>> = Mutex::new(None);

/// Every menu item: id, label, menu and tooltip.
const ITEMS: &[(&str, &str, &str, &str)] = &[
    (
        "select",
        "Select Splat 1",
        EDIT,
        "Goes as it should, while the plugin runs.",
    ),
    ("loop", "Loop Forever", EDIT, "Never returns."),
    ("panic", "Panic", EDIT, "Crashes."),
    ("hog", "Grab Memory", EDIT, "Asks for 1.5 GB."),
    ("endless", "Endless Job", EDIT, "A job that never ends."),
    (
        "gpu",
        "GPU Job",
        EDIT,
        "A job that deletes splat 3, then colors by opacity and selects on the GPU.",
    ),
    ("bad-edit", "Bad Edit", EDIT, "An edit that can't be made."),
    (
        "delete-select",
        "Delete and Select",
        EDIT,
        "Deletes splats 3 and 4, then selects 3 to 5.",
    ),
    (
        "split-off",
        "Split Off Two",
        EDIT,
        "Moves splats 1 and 2 to a layer of their own.",
    ),
    (
        "layer-edits",
        "Edit Layers",
        EDIT,
        "Renames, moves, relights, copies and reduces layer 0, and doubles the scene.",
    ),
    (
        "add-cropped",
        "Add Cropped Layer",
        EDIT,
        "Adds a hidden layer with a crop.",
    ),
    (
        "relabel",
        "Name Me",
        EDIT,
        "Gets another name once it's run.",
    ),
    (
        "step-edits",
        "Edits in Steps",
        EDIT,
        "Hides and locks a splat as one step, and deletes one in a step it cancels.",
    ),
    (
        "light-measure",
        "Light and Measure",
        EDIT,
        "Keeps two measurements, changes and removes them, and brightens by a stop.",
    ),
    (
        "copy-materials",
        "Copy Materials",
        EDIT,
        "Adds a triangle for each of the layer's materials, as it is and changed.",
    ),
    (
        "crop-meshes",
        "Crop Meshes",
        EDIT,
        "Applies a crop to a layer of meshes, and adds one with the crop.",
    ),
    (
        "bad-layers",
        "Bad Layers",
        EDIT,
        "Layers of meshes that can't be added.",
    ),
    (
        "face-edits",
        "Face Edits",
        EDIT,
        "Hides a face, splits the others off, and asks for faces that aren't there.",
    ),
    (
        "paint-without",
        "Paint Without Meshes",
        EDIT,
        "Paints a face in a job that didn't ask for the meshes.",
    ),
    (
        "merge-two",
        "Merge Two",
        EDIT,
        "Merges splats 1 and 2 into one.",
    ),
    (
        "count-brighter",
        "Count Brighter than Grey",
        EDIT,
        "Counts the splats brighter than grey on the GPU, and says how many.",
    ),
    (
        "answer-events",
        "Answer Events",
        EDIT,
        "Has every event answered with one of each thing, turned away or not.",
    ),
    (
        "ask-badly",
        "Ask Badly",
        EDIT,
        "Asks for two file dialogs, and misuses the answer of the first.",
    ),
    (
        "view-badly",
        "View Badly",
        EDIT,
        "Asks for views that can't be drawn, and misuses those that can.",
    ),
    (
        "paint-bend",
        "Paint and Bend",
        EDIT,
        "Selects everything, paints splats 1 and 2, lifts the selection and locks splat 1.",
    ),
    (
        "soften-here",
        "Soften Here",
        EDIT,
        "Halves the selected splats' higher SH.",
    ),
    (
        "ask-app",
        "Ask the App",
        VIEW,
        "Asks for a layer, a tool, a camera move, a transform and a notice.",
    ),
    (
        "heard",
        "Events Heard",
        VIEW,
        "Says what the plugin heard happen.",
    ),
    (
        "describe-job",
        "Describe the Scene in a Job",
        VIEW,
        "Says what a job's copy of the document says of its layers and splats.",
    ),
    (
        "read-without",
        "Read Without Meshes",
        EDIT,
        "Reads the active layer's meshes in a job that didn't ask for them.",
    ),
    (
        "soften-without",
        "Soften Without SH",
        EDIT,
        "Soften Here in a job that didn't ask for the higher SH.",
    ),
    (
        "view-only-edit",
        "Edit in Passing",
        VIEW,
        "Selects from an item that said it only changes the view.",
    ),
];

pub(crate) fn register(app: &Registrar) -> Result<(), String> {
    for &(id, label, menu, description) in ITEMS {
        let item = app.add_menu_item(id, label, menu)?;
        item.set_description(description);
        match id {
            "view-only-edit" => item.set_view_only()?,
            "relabel" => {
                item.set_help("For the host's tests: run it to see its name change.")?;
                *RELABEL_ITEM.lock().unwrap() = Some(item);
            }
            _ => {}
        }
    }
    Ok(())
}

/// Runs menu item `id`.
pub(crate) fn run(id: &str, doc: &Document) -> Result<(), String> {
    // A job with the item's name, which asks for nothing of the document.
    let job = |job: &str| start_job(id, job, &[]).map(drop);
    match id {
        "select" => selecting::select(
            &SplatSet::Indices(vec![1]),
            SelectionMode::Set,
            "Select Splat 1",
        ),
        "loop" => loop {
            std::hint::black_box(());
        },
        "panic" => panic!("on purpose"),
        "hog" => {
            let hog = vec![1u8; 3 << 29];
            app_control::status(&format!("{}", hog.len()))
        }
        "relabel" => {
            if let Some(item) = &*RELABEL_ITEM.lock().unwrap() {
                item.set_label("Named");
            }
            Ok(())
        }
        "view-only-edit" => selecting::select(&SplatSet::All, SelectionMode::Set, "Select All"),
        "endless" | "gpu" => job(id),
        "describe-job" => job("describe"),
        "paint-without" => job("face-edits"),
        "read-without" => job("read-meshes"),
        "soften-without" => job("soften"),
        "soften-here" => edits::soften(doc),
        "bad-edit" => edits::bad_edit(),
        "delete-select" => edits::delete_then_select(),
        "split-off" => edits::split_off(),
        "layer-edits" => edits::layer_edits(doc),
        "merge-two" => edits::merge_two(doc),
        "add-cropped" => edits::add_cropped(doc),
        "step-edits" => edits::step_edits(),
        "paint-bend" => edits::paint_and_bend(doc),
        "crop-meshes" => meshes::crop_meshes(),
        "bad-layers" => meshes::bad_layers(doc),
        "copy-materials" => meshes::copy_materials(doc),
        "face-edits" => meshes::face_edits(),
        "light-measure" => scene::light_and_measure(doc),
        "ask-app" => scene::ask_app(),
        "heard" => scene::heard(),
        "count-brighter" => requests::count_brighter(),
        "answer-events" => requests::answer_events(),
        "ask-badly" => requests::ask_badly(),
        "view-badly" => requests::view_badly(),
        _ => Err(format!("no menu item {id}")),
    }
}
