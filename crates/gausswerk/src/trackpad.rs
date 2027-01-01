//! Two fingers on a Windows trackpad over the viewport, read from Windows'
//! Direct Manipulation.
//!
//! The wheel messages Windows sends otherwise don't do for the camera: they go
//! on after the fingers are lifted, without saying so, and a swipe taken for a
//! pinch says nothing of where the fingers went. Direct Manipulation leaves
//! out the glide, and looks for a pinch only when asked to. It means to scroll
//! and scale a window's content, so there's one here that nobody sees, whose
//! moves become egui's events.
//!
//! Elsewhere in the window the wheel messages stay, for lists to glide.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use eframe::egui::{self, Vec2, vec2};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::DirectManipulation::{
    DIRECTMANIPULATION_CONFIGURATION, DIRECTMANIPULATION_CONFIGURATION_INTERACTION,
    DIRECTMANIPULATION_CONFIGURATION_SCALING, DIRECTMANIPULATION_CONFIGURATION_TRANSLATION_X,
    DIRECTMANIPULATION_CONFIGURATION_TRANSLATION_Y, DIRECTMANIPULATION_INTERACTION_BEGIN,
    DIRECTMANIPULATION_INTERACTION_END, DIRECTMANIPULATION_INTERACTION_TYPE,
    DIRECTMANIPULATION_READY, DIRECTMANIPULATION_STATUS,
    DIRECTMANIPULATION_VIEWPORT_OPTIONS_MANUALUPDATE, DirectManipulationManager,
    IDirectManipulationContent, IDirectManipulationInteractionEventHandler,
    IDirectManipulationInteractionEventHandler_Impl, IDirectManipulationManager,
    IDirectManipulationUpdateManager, IDirectManipulationViewport, IDirectManipulationViewport2,
    IDirectManipulationViewportEventHandler, IDirectManipulationViewportEventHandler_Impl,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VIRTUAL_KEY, VK_CONTROL, VK_SHIFT};
use windows::Win32::UI::Input::Pointer::GetPointerType;
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{DM_POINTERHITTEST, POINTER_INPUT_TYPE, PT_TOUCHPAD};
use windows::core::{Ref, implement};

/// How wide and high the unseen content is. Any size does: it has no bounds.
const SIZE: i32 = 1000;

/// Tells this window hook from others of the same window.
const HOOK_ID: usize = 1;

/// Follows the trackpad for as long as it lives.
pub(crate) struct Trackpad {
    window: HWND,
    manager: IDirectManipulationManager,
    updates: IDirectManipulationUpdateManager,
    /// The window's hook points at it.
    hook: Rc<Hook>,
}

impl Trackpad {
    /// Follows the trackpad over the app's window. `None` where that fails:
    /// the app then gets the trackpad's gestures as wheel messages.
    pub(crate) fn new(cc: &eframe::CreationContext<'_>) -> Option<Self> {
        // Tests have no window.
        let RawWindowHandle::Win32(handle) = cc.window_handle().ok()?.as_raw() else {
            return None;
        };
        let window = HWND(handle.hwnd.get() as *mut _);
        Self::attach(window, &cc.egui_ctx)
            .inspect_err(|error| log::warn!("Trackpad gestures come as wheel messages: {error}"))
            .ok()
    }

    fn attach(window: HWND, ctx: &egui::Context) -> windows::core::Result<Self> {
        let gestures = Rc::new(Gestures {
            ctx: ctx.clone(),
            gesture: Cell::default(),
            steps: RefCell::default(),
            touched: Cell::default(),
        });
        // SAFETY: COM calls on the thread the window belongs to, where winit
        // has initialized COM, with arguments that outlive them.
        unsafe {
            let manager: IDirectManipulationManager =
                CoCreateInstance(&DirectManipulationManager, None, CLSCTX_INPROC_SERVER)?;
            let updates = manager.GetUpdateManager()?;
            let viewport: IDirectManipulationViewport2 = manager.CreateViewport(None, window)?;
            // Those to choose from when a gesture starts.
            viewport.AddConfiguration(configuration(true))?;
            viewport.AddConfiguration(configuration(false))?;
            viewport.ActivateConfiguration(configuration(false))?;
            // It draws nothing, so it has no frames of its own to update by.
            viewport.SetViewportOptions(DIRECTMANIPULATION_VIEWPORT_OPTIONS_MANUALUPDATE)?;
            viewport.SetViewportRect(&RECT {
                left: 0,
                top: 0,
                right: SIZE,
                bottom: SIZE,
            })?;
            let handler: IDirectManipulationViewportEventHandler = Handler(gestures.clone()).into();
            viewport.AddEventHandler(Some(window), &handler)?;
            // From here on dropping it undoes what was done.
            let trackpad = Self {
                window,
                manager,
                updates,
                hook: Rc::new(Hook {
                    viewport,
                    gestures,
                    over_viewport: Cell::new(false),
                }),
            };
            trackpad.manager.Activate(window)?;
            trackpad.hook.viewport.Enable()?;
            let hook = Rc::as_ptr(&trackpad.hook) as usize;
            // In the window's procedure rather than winit's hook on the
            // queue, which messages sent straight to the window don't pass.
            SetWindowSubclass(window, Some(window_proc), HOOK_ID, hook).ok()?;
            Ok(trackpad)
        }
    }

    /// Adds what the fingers did since the last frame to its events: a swipe
    /// as scrolling in points, which a wheel's never is on Windows.
    pub(crate) fn push_events(&self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        // SAFETY: a COM call on the thread it was made on. It calls the
        // [`Handler`], and can handle messages, so nothing is borrowed here.
        if let Err(error) = unsafe { self.updates.Update(None) } {
            log::debug!("Updating the trackpad's gesture: {error}");
        }
        // Until `follow` says so again: with no scene open, nothing does.
        self.hook.over_viewport.set(false);
        let modifiers = raw_input
            .events
            .iter()
            .rev()
            .find_map(|event| match event {
                egui::Event::ModifiersChanged(modifiers) => Some(*modifiers),
                _ => None,
            })
            .unwrap_or_else(|| ctx.input(|i| i.modifiers));
        let steps = self.hook.gestures.steps.take();
        let events = steps
            .into_iter()
            .filter_map(|step| step.event(modifiers, ctx.pixels_per_point()));
        raw_input.events.extend(events);
    }

    /// Whether the pointer is over the viewport, where gestures are the
    /// camera's. Asks for the next frame while fingers are down, as a gesture
    /// only goes on with [`Self::push_events`].
    pub(crate) fn follow(&self, ctx: &egui::Context, over_viewport: bool) {
        self.hook.over_viewport.set(over_viewport);
        if self.hook.gestures.touched.get() {
            ctx.request_repaint();
        }
    }
}

impl Drop for Trackpad {
    fn drop(&mut self) {
        // SAFETY: as in `attach`. The hook goes first, as it points at what's
        // dropped after this. Each fails harmlessly if the window is gone.
        unsafe {
            let _ = RemoveWindowSubclass(self.window, Some(window_proc), HOOK_ID);
            let _ = self.hook.viewport.Abandon();
            let _ = self.manager.Deactivate(self.window);
        }
    }
}

/// What Direct Manipulation looks for in a gesture. With Shift or Ctrl
/// (`swipe_only`) the key says what two fingers do, so no pinch, which it
/// takes a swipe for when the fingers don't keep their distance.
fn configuration(swipe_only: bool) -> DIRECTMANIPULATION_CONFIGURATION {
    // Without TRANSLATION_INERTIA nothing moves once the fingers are lifted.
    let swipe = DIRECTMANIPULATION_CONFIGURATION_INTERACTION
        | DIRECTMANIPULATION_CONFIGURATION_TRANSLATION_X
        | DIRECTMANIPULATION_CONFIGURATION_TRANSLATION_Y;
    if swipe_only {
        swipe
    } else {
        swipe | DIRECTMANIPULATION_CONFIGURATION_SCALING
    }
}

/// What the window's procedure needs.
struct Hook {
    viewport: IDirectManipulationViewport2,
    gestures: Rc<Gestures>,
    over_viewport: Cell<bool>,
}

impl Hook {
    /// Fingers were put down: has Direct Manipulation follow them, if they're
    /// a trackpad's and over the viewport. Else they turn the wheel.
    fn pointer_down(&self, id: u32) {
        let mut kind = POINTER_INPUT_TYPE::default();
        // SAFETY: writes to `kind`, which outlives the call.
        let known = unsafe { GetPointerType(id, &mut kind) };
        if known.is_err() || kind != PT_TOUCHPAD || !self.over_viewport.get() {
            return;
        }
        // SAFETY: takes any key.
        let held = |key: VIRTUAL_KEY| unsafe { GetKeyState(key.0.into()) } < 0;
        let swipe_only = held(VK_SHIFT) || held(VK_CONTROL);
        // SAFETY: COM calls on the thread the viewport was made on.
        let followed = unsafe {
            self.viewport
                .ActivateConfiguration(configuration(swipe_only))
                .and_then(|()| self.viewport.SetContact(id))
        };
        if let Err(error) = followed {
            log::debug!("Following the trackpad's gesture: {error}");
        }
    }
}

/// Sees the window's messages before winit does, and passes all of them on.
unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    hook: usize,
) -> LRESULT {
    if message == DM_POINTERHITTEST {
        // SAFETY: the `Hook` of a `Trackpad`, which takes this procedure off
        // the window before it drops it.
        let hook = unsafe { &*(hook as *const Hook) };
        // The low word is the pointer's id.
        hook.pointer_down((wparam.0 & 0xffff) as u32);
    }
    // SAFETY: the message as it came.
    unsafe { DefSubclassProc(window, message, wparam, lparam) }
}

/// What the fingers did, for the next frame. Its cells aren't borrowed across
/// a call to Windows, which can call back.
struct Gestures {
    ctx: egui::Context,
    gesture: Cell<Gesture>,
    steps: RefCell<Vec<Step>>,
    /// Fingers are on the trackpad.
    touched: Cell<bool>,
}

/// Direct Manipulation's calls, all on the UI's thread.
#[implement(
    IDirectManipulationViewportEventHandler,
    IDirectManipulationInteractionEventHandler
)]
struct Handler(Rc<Gestures>);

impl IDirectManipulationViewportEventHandler_Impl for Handler_Impl {
    fn OnViewportStatusChanged(
        &self,
        viewport: Ref<'_, IDirectManipulationViewport>,
        current: DIRECTMANIPULATION_STATUS,
        _previous: DIRECTMANIPULATION_STATUS,
    ) -> windows::core::Result<()> {
        self.0.ctx.request_repaint();
        if current != DIRECTMANIPULATION_READY {
            return Ok(());
        }
        let mut gesture = self.0.gesture.get();
        let moved = gesture.end();
        self.0.gesture.set(gesture);
        if moved {
            let size = SIZE as f32;
            // SAFETY: a COM call on the thread that Windows called.
            unsafe { viewport.ok()?.ZoomToRect(0.0, 0.0, size, size, false)? };
        }
        Ok(())
    }

    fn OnViewportUpdated(
        &self,
        _viewport: Ref<'_, IDirectManipulationViewport>,
    ) -> windows::core::Result<()> {
        Ok(())
    }

    fn OnContentUpdated(
        &self,
        _viewport: Ref<'_, IDirectManipulationViewport>,
        content: Ref<'_, IDirectManipulationContent>,
    ) -> windows::core::Result<()> {
        // A 3x2 matrix, of a scale and an offset.
        let mut transform = [0.0; 6];
        // SAFETY: writes to `transform`, which outlives the call.
        unsafe { content.ok()?.GetContentTransform(&mut transform)? };
        let [scale, _, _, _, x, y] = transform;
        let mut gesture = self.0.gesture.get();
        self.0
            .steps
            .borrow_mut()
            .extend(gesture.moved_to(scale, vec2(x, y)));
        self.0.gesture.set(gesture);
        Ok(())
    }
}

impl IDirectManipulationInteractionEventHandler_Impl for Handler_Impl {
    fn OnInteraction(
        &self,
        _viewport: Ref<'_, IDirectManipulationViewport2>,
        interaction: DIRECTMANIPULATION_INTERACTION_TYPE,
    ) -> windows::core::Result<()> {
        if interaction == DIRECTMANIPULATION_INTERACTION_BEGIN {
            self.0.touched.set(true);
        } else if interaction == DIRECTMANIPULATION_INTERACTION_END {
            self.0.touched.set(false);
        }
        self.0.ctx.request_repaint();
        Ok(())
    }
}

/// What a gesture did between two updates.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    /// The fingers went this far, in pixels.
    Swipe(Vec2),
    /// Their distance grew by this factor.
    Pinch(f32),
}

impl Step {
    fn event(self, modifiers: egui::Modifiers, pixels_per_point: f32) -> Option<egui::Event> {
        match self {
            Self::Swipe(pixels) => Some(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: pixels / pixels_per_point,
                phase: egui::TouchPhase::Move,
                modifiers,
            }),
            // The key was pressed after the fingers were put down.
            Self::Pinch(_) if modifiers.shift || modifiers.command => None,
            Self::Pinch(factor) => Some(egui::Event::Zoom(factor)),
        }
    }
}

/// Where the unseen content is during a gesture.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Gesture {
    scale: f32,
    offset: Vec2,
    pinching: bool,
    /// The content is on its way back to where it starts from, which isn't
    /// the fingers' doing.
    returning: bool,
}

impl Default for Gesture {
    fn default() -> Self {
        Self {
            scale: 1.0,
            offset: Vec2::ZERO,
            pinching: false,
            returning: false,
        }
    }
}

impl Gesture {
    /// The content was moved to `scale` and `offset`: what the fingers did.
    fn moved_to(&mut self, scale: f32, offset: Vec2) -> Option<Step> {
        // Windows has been seen to say 0 (Chromium's notes).
        if scale <= 0.0 {
            return None;
        }
        let at_rest = (scale - 1.0).abs() < 1e-4;
        if self.returning {
            self.returning = !(at_rest && offset.length() < 0.5);
            return None;
        }
        // A pinch can start as a swipe, until it's seen for what it is. From
        // then on the offset only keeps the point between the fingers in place.
        self.pinching |= !at_rest;
        let step = if self.pinching {
            Step::Pinch(scale / self.scale)
        } else {
            Step::Swipe(offset - self.offset)
        };
        (self.scale, self.offset) = (scale, offset);
        (step != Step::Swipe(Vec2::ZERO) && step != Step::Pinch(1.0)).then_some(step)
    }

    /// The fingers were lifted: whether the content has to go back.
    fn end(&mut self) -> bool {
        let moved = (self.scale, self.offset) != (1.0, Vec2::ZERO);
        *self = Self {
            returning: self.returning || moved,
            ..Self::default()
        };
        moved
    }
}

#[cfg(test)]
mod tests {
    use egui::Modifiers;

    use super::*;

    #[test]
    fn a_swipe_goes_as_far_as_the_fingers_and_the_next_starts_anew() {
        let mut gesture = Gesture::default();
        let first = gesture.moved_to(1.0, vec2(3.0, 4.0));
        assert_eq!(first, Some(Step::Swipe(vec2(3.0, 4.0))));
        let second = gesture.moved_to(1.0, vec2(3.0, 10.0));
        assert_eq!(second, Some(Step::Swipe(vec2(0.0, 6.0))));
        assert_eq!(gesture.moved_to(1.0, vec2(3.0, 10.0)), None);
        // Going back isn't a swipe, nor does it end a second time.
        assert!(gesture.end());
        assert_eq!(gesture.moved_to(1.0, vec2(1.0, 5.0)), None);
        assert_eq!(gesture.moved_to(1.0, Vec2::ZERO), None);
        assert!(!gesture.end());
        let next = gesture.moved_to(1.0, vec2(0.0, 2.0));
        assert_eq!(next, Some(Step::Swipe(vec2(0.0, 2.0))));
    }

    #[test]
    fn a_pinch_stays_one_until_the_fingers_are_lifted() {
        let mut gesture = Gesture::default();
        assert!(gesture.moved_to(1.0, vec2(1.0, 0.0)).is_some());
        let pinched = gesture.moved_to(2.0, vec2(-300.0, -200.0));
        assert_eq!(pinched, Some(Step::Pinch(2.0)));
        assert_eq!(gesture.moved_to(0.0, Vec2::ZERO), None);
        let back = gesture.moved_to(1.0, vec2(5.0, 0.0));
        assert_eq!(back, Some(Step::Pinch(0.5)));
        assert!(gesture.end());
        assert_eq!(gesture.moved_to(1.0, Vec2::ZERO), None);
        let swiped = gesture.moved_to(1.0, vec2(1.0, 0.0));
        assert_eq!(swiped, Some(Step::Swipe(vec2(1.0, 0.0))));
    }

    #[test]
    fn a_held_key_swipes_whatever_the_fingers_distance() {
        let zoom = Step::Pinch(1.5).event(Modifiers::NONE, 2.0);
        assert_eq!(zoom, Some(egui::Event::Zoom(1.5)));
        for modifiers in [Modifiers::SHIFT, Modifiers::COMMAND] {
            assert_eq!(Step::Pinch(1.5).event(modifiers, 2.0), None);
            let swipe = Step::Swipe(vec2(10.0, 20.0)).event(modifiers, 2.0);
            let points = egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(5.0, 10.0),
                phase: egui::TouchPhase::Move,
                modifiers,
            };
            assert_eq!(swipe, Some(points));
        }
    }
}
