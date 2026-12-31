//! Keys pressed while flying or walking are the camera's until they're let go,
//! also when the right button is let go first. The system repeats a held key,
//! and egui's `key_pressed` and `consume_shortcut` count the repeats: W would
//! pick Move, and with Ctrl held (flying slowly) close the scene.

use std::collections::HashSet;

use eframe::egui::{self, Event, Key, PointerButton};

/// The keys that went down, or were down, while the right button was held.
#[derive(Default)]
pub(crate) struct HeldKeys {
    /// The right button was down at the end of the last frame.
    flying: bool,
    keys: HashSet<Key>,
}

impl HeldKeys {
    /// Takes presses of these keys out of `input` once the right button is up,
    /// so that nothing acts on them. Call once a frame, before anything reads
    /// the keys. `InputState::keys_down` still has them.
    pub(crate) fn withhold(&mut self, input: &mut egui::InputState) {
        let still_flying = input.pointer.secondary_down();
        let Self { flying, keys } = self;
        // In the order they came: a key and the button may change in one frame.
        input.events.retain(|event| match *event {
            Event::PointerButton {
                button: PointerButton::Secondary,
                pressed,
                ..
            } => {
                *flying = pressed;
                true
            }
            Event::Key {
                key, pressed: true, ..
            } => {
                if *flying {
                    keys.insert(key);
                }
                still_flying || !keys.contains(&key)
            }
            Event::Key {
                key,
                pressed: false,
                ..
            } => {
                keys.remove(&key);
                true
            }
            _ => true,
        });
        *flying = still_flying;
        if still_flying {
            keys.extend(&input.keys_down);
        }
        // A key let go while the window has no focus sends no release: egui
        // forgets all keys then.
        keys.retain(|key| input.keys_down.contains(key));
    }

    /// Whether `key` is down for the camera's sake, not for a shortcut's.
    pub(crate) fn contains(&self, key: Key) -> bool {
        self.keys.contains(&key)
    }

    /// Whether any key is.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn any(&self) -> bool {
        !self.keys.is_empty()
    }
}
