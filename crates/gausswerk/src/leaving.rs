//! Leaving the web app with work that would be lost, or by accident: closing
//! its tab, reloading, or going to another page. Only the browser can ask then,
//! in its own words and without a Save button, and it doesn't say what was
//! answered. Natively the app asks itself (`GausswerkApp::check_close`).
//!
//! By accident is Ctrl+W while flying slowly forward: the browser closes the
//! tab, and the page can't keep the key from it, only have it ask.

use std::cell::Cell;

use eframe::wasm_bindgen::JsCast as _;
use eframe::wasm_bindgen::closure::Closure;

thread_local! {
    // The listener runs on the page's thread, as the app does.
    /// Whether the browser is to ask.
    static ASK_FIRST: Cell<bool> = const { Cell::new(false) };
}

/// Whether the browser is to ask before the page goes. It may go between two
/// frames, so each frame says.
pub(crate) fn ask_first(ask: bool) {
    ASK_FIRST.set(ask);
}

/// Has the browser ask when it's needed. Call once at start-up.
pub(crate) fn install() {
    let Some(window) = web_sys::window() else {
        return;
    };
    let on_leave = Closure::<dyn FnMut(web_sys::Event)>::new(|event: web_sys::Event| {
        if ASK_FIRST.get() {
            // What makes the browser ask.
            event.prevent_default();
        }
    });
    let listening =
        window.add_event_listener_with_callback("beforeunload", on_leave.as_ref().unchecked_ref());
    if let Err(e) = listening {
        log::warn!("can't listen to beforeunload: {e:?}");
    }
    // The listener lives as long as the page: hand the closure to JS for good.
    on_leave.forget();
}
