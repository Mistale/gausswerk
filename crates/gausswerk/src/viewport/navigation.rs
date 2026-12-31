//! Moving the camera: orbiting, panning and zooming with drags, the wheel and
//! a trackpad, flying and walking with the keys, and the settings for them.

use eframe::egui;
use gw_render::OrbitCamera;

use super::held_keys::HeldKeys;
use super::scrolling::{Scroll, ScrollWith};
use crate::walk::{Walk, WalkInput};

/// What a drag in the viewport, or two fingers on a trackpad, does to the
/// camera.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CameraDrag {
    Orbit,
    Pan,
    Zoom,
}

impl CameraDrag {
    /// What the held keys make of it: `None` without one, which orbits.
    pub(super) fn with(modifiers: egui::Modifiers) -> Option<Self> {
        if modifiers.shift {
            Some(Self::Pan)
        } else if modifiers.command {
            Some(Self::Zoom)
        } else {
            None
        }
    }
}

/// What dragging with these buttons held does to the camera, if anything.
/// The middle button orbits whatever tool is active, Shift pans and Ctrl
/// zooms. Alt + left acts as the middle button (Blender's "emulate 3 button
/// mouse"), as does the plain left button in a build without any tool.
fn camera_drag(
    left: bool,
    middle: bool,
    modifiers: egui::Modifiers,
    tool_active: bool,
) -> Option<CameraDrag> {
    (middle || (left && (modifiers.alt || !tool_active)))
        .then(|| CameraDrag::with(modifiers).unwrap_or(CameraDrag::Orbit))
}

/// How much a drag over the viewport's whole height zooms, as a power of e.
const ZOOM_PER_HEIGHT: f32 = 3.0;

/// Mouse and movement preferences, saved between sessions.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(crate) struct NavigationSettings {
    /// Mouse-look speed (right drag), as a multiple of the default.
    pub look_speed: f32,
    /// Orbit speed (middle drag, two fingers on a trackpad), as a multiple of
    /// the default.
    pub orbit_speed: f32,
    /// Zoom speed (the wheel, a pinch, drags with Ctrl), as a multiple of the
    /// default.
    pub zoom_speed: f32,
    /// How long mouse look lags behind the mouse, in seconds (0 = off). A
    /// little lag evens out uneven frames and mouse reports.
    pub look_smoothing: f32,
    /// Moving the mouse up turns the view the other way: looking and orbiting.
    pub invert_y: bool,
    /// Zoom towards the point under the cursor rather than the orbit target.
    pub zoom_to_cursor: bool,
    /// Whether scrolling zooms, as a wheel does, or orbits, as a trackpad does.
    pub scroll_with: ScrollWith,
}

impl Default for NavigationSettings {
    fn default() -> Self {
        Self {
            look_speed: 1.0,
            orbit_speed: 1.0,
            zoom_speed: 1.0,
            look_smoothing: 0.03,
            invert_y: false,
            zoom_to_cursor: false,
            scroll_with: ScrollWith::default(),
        }
    }
}

impl NavigationSettings {
    pub(crate) const MIN_SPEED: f32 = 0.1;
    pub(crate) const MAX_SPEED: f32 = 10.0;
    pub(crate) const MAX_SMOOTHING: f32 = 0.2;

    /// The yaw and pitch a drag of `delta` orbits by, in a view `height`
    /// points tall.
    pub(crate) fn orbit_angles(&self, delta: egui::Vec2, height: f32) -> (f32, f32) {
        let speed = std::f32::consts::PI / height * self.orbit_speed;
        let dy = if self.invert_y { -delta.y } else { delta.y };
        (delta.x * speed, dy * speed)
    }
}

/// Radians turned per mouse count (raw motion) at look speed 1.
const LOOK_PER_COUNT: f32 = 0.003;
/// Mouse counts a right-button press can move before it's a look rather
/// than a click: the cursor is locked, so egui sees no movement itself.
const CLICK_COUNTS: f32 = 6.0;
/// How quickly flying and walking reach the speed asked for (and stop), per
/// second: about 0.1 s to full speed instead of jumping to it.
const MOVE_RESPONSE: f32 = 25.0;
/// How far the grid reaches from the orbit target, in orbit distances.
pub(super) const GRID_REACH: f32 = 6.0;

/// Navigation state between frames.
#[derive(Default)]
pub(crate) struct Navigation {
    pub settings: NavigationSettings,
    pub scroll: Scroll,
    pub held_keys: HeldKeys,
    /// `None` without a window (in tests), and where Windows doesn't let it.
    #[cfg(windows)]
    pub trackpad: Option<crate::trackpad::Trackpad>,
    /// Mouse look still to turn by (yaw, pitch in radians), eased in over
    /// [`NavigationSettings::look_smoothing`].
    pending_look: egui::Vec2,
    /// Flying velocity in camera space (as passed to [`OrbitCamera::fly`]),
    /// eased toward what the keys ask for.
    fly_velocity: glam::Vec3,
    /// The cursor is locked and hidden for mouse look.
    cursor_locked: bool,
    /// Mouse counts turned by since the right button went down.
    held_motion: f32,
    /// The camera moved while the right button was held: letting it go
    /// ends a flight rather than being a right click.
    flew: bool,
}

impl Navigation {
    pub(crate) fn new(
        #[cfg_attr(not(windows), expect(unused_variables, reason = "for the trackpad"))]
        cc: &eframe::CreationContext<'_>,
    ) -> Self {
        Self {
            #[cfg(windows)]
            trackpad: crate::trackpad::Trackpad::new(cc),
            ..Self::default()
        }
    }

    /// Gestures are the camera's while the pointer is over the viewport.
    fn follow_trackpad(
        &self,
        #[cfg_attr(
            not(any(windows, target_arch = "wasm32")),
            expect(unused_variables, reason = "for the trackpad")
        )]
        viewport: &egui::Response,
    ) {
        #[cfg(target_arch = "wasm32")]
        crate::wheel_momentum::over_viewport(viewport.hovered());
        #[cfg(windows)]
        if let Some(trackpad) = &self.trackpad {
            trackpad.follow(&viewport.ctx, viewport.hovered());
        }
    }

    /// Whether the last right-button press moved the camera (looked, flew
    /// or walked), so its release isn't a click to open the context menu.
    pub(crate) fn flew(&self) -> bool {
        self.flew
    }

    /// Whether scrolling is a trackpad's ([`Scroll::on_trackpad`]).
    pub(crate) fn on_trackpad(&self) -> bool {
        self.scroll.on_trackpad(self.settings.scroll_with)
    }

    /// The factor by which a pinch, or scrolling with Ctrl, zooms in. With
    /// Shift two fingers pan, also where the platform takes their swipe for a
    /// pinch.
    fn pinched(&self, ui: &egui::Ui) -> f32 {
        ui.input(|i| {
            if self.on_trackpad() && i.modifiers.shift {
                1.0
            } else {
                i.zoom_delta()
            }
        })
    }

    /// Locks the cursor in place and hides it while right-dragging, so mouse
    /// look turns as far as the mouse moves (raw motion keeps coming), and
    /// shows it again afterwards where it was.
    fn lock_cursor(&mut self, ctx: &egui::Context, lock: bool) {
        if lock == self.cursor_locked {
            return;
        }
        self.cursor_locked = lock;
        // eframe's web backend ignores (and logs) cursor commands.
        #[cfg(target_arch = "wasm32")]
        {
            let _ = ctx;
            crate::pointer_lock::set_locked(lock);
        }
        #[cfg(not(target_arch = "wasm32"))]
        Self::grab_cursor(ctx, lock);
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn grab_cursor(ctx: &egui::Context, lock: bool) {
        use egui::ViewportCommand;
        use egui::viewport::CursorGrab;
        if lock {
            // Locked isn't available everywhere (X11): Confined then stays,
            // which at least keeps the cursor in the window.
            ctx.send_viewport_cmd(ViewportCommand::CursorGrab(CursorGrab::Confined));
            ctx.send_viewport_cmd(ViewportCommand::CursorGrab(CursorGrab::Locked));
            ctx.send_viewport_cmd(ViewportCommand::CursorVisible(false));
        } else {
            ctx.send_viewport_cmd(ViewportCommand::CursorGrab(CursorGrab::None));
            ctx.send_viewport_cmd(ViewportCommand::CursorVisible(true));
        }
    }

    /// Turns the camera by part of the pending look, so it eases in.
    fn apply_look(&mut self, ctx: &egui::Context, camera: &mut OrbitCamera, dt: f32) {
        let smoothing = self.settings.look_smoothing;
        let share = if smoothing > 0.0 {
            1.0 - (-dt / smoothing).exp()
        } else {
            1.0
        };
        let mut turn = self.pending_look * share;
        // Finish once what's left is too small to see.
        if (self.pending_look - turn).length() < 1e-5 {
            turn = self.pending_look;
        } else {
            ctx.request_repaint();
        }
        self.pending_look -= turn;
        if turn != egui::Vec2::ZERO {
            camera.look(turn.x, turn.y);
        }
    }
}

/// Eases a velocity toward `target` over a frame of `dt` seconds, so moving
/// starts and stops smoothly.
pub(crate) fn approach(current: glam::Vec3, target: glam::Vec3, dt: f32) -> glam::Vec3 {
    let next = current.lerp(target, 1.0 - (-MOVE_RESPONSE * dt).exp());
    // Settle instead of creeping toward the target forever.
    if next.distance(target) < 1e-3 * current.length().max(target.length()) {
        target
    } else {
        next
    }
}

/// Camera controls. Right button held: fly (mouse look, WASD to move, Q/E down/up,
/// Shift faster, Ctrl slower, scroll changes speed), or with Tab walk (gravity
/// and collisions; Space jumps, Ctrl crouches, E takes off, scroll scales the player).
/// The wheel and a pinch zoom, and middle drag and two fingers on a trackpad
/// orbit, pan or zoom (see [`camera_drag`]).
pub(crate) fn navigate(
    ui: &egui::Ui,
    response: &egui::Response,
    camera: &mut OrbitCamera,
    tool_active: bool,
    nav: &mut Navigation,
    walk: &mut Walk,
    doc: Option<&gw_core::Document>,
) {
    nav.follow_trackpad(response);
    let height = response.rect.height().max(1.0);
    let points_per_line = ui
        .ctx()
        .options(|options| options.input_options.line_scroll_speed);
    let with = nav.settings.scroll_with;
    let swiped = ui.input(|i| nav.scroll.swiped(with, &i.events, i.time, points_per_line));
    let (secondary_down, motion, pointer_delta, modifiers, scroll, dt, focused, ppp) =
        ui.input(|i| {
            (
                i.pointer.secondary_down(),
                i.pointer.motion(),
                i.pointer.delta(),
                i.modifiers,
                i.smooth_scroll_delta.y,
                i.stable_dt.min(0.1),
                i.focused,
                i.pixels_per_point,
            )
        });

    // Losing focus (Alt+Tab) ends it too, so the cursor isn't left locked.
    let navigating = secondary_down && response.is_pointer_button_down_on() && focused;
    if !navigating {
        nav.fly_velocity = glam::Vec3::ZERO;
    }
    walk.navigating = navigating;
    if navigating && !nav.cursor_locked {
        // Just pressed.
        nav.held_motion = 0.0;
        nav.flew = false;
    }
    nav.lock_cursor(ui.ctx(), navigating);
    if navigating {
        // Raw mouse motion: unaccelerated, and it keeps coming while the
        // cursor is locked. Integrations without it (the web, tests) give
        // the cursor's movement, in pixels to roughly match.
        let counts = motion.unwrap_or(pointer_delta * ppp);
        nav.held_motion += counts.length();
        let keys_down = ui.input(|i| !i.keys_down.is_empty());
        nav.flew |= nav.held_motion > CLICK_COUNTS || keys_down || scroll != 0.0;
        let mut turn = counts * LOOK_PER_COUNT * nav.settings.look_speed;
        if nav.settings.invert_y {
            turn.y = -turn.y;
        }
        nav.pending_look += turn;
    }
    // What's left of a look eases out after the button is let go.
    nav.apply_look(ui.ctx(), camera, dt);

    if navigating {
        let key = |k| ui.input(|i| i.key_down(k)) as i32 as f32;
        use egui::Key;
        let pressed = |k| ui.input(|i| i.key_pressed(k));
        // Tab normally arrives through `walk::intercept_tab`; tests that
        // drive `ui` directly bypass it.
        if std::mem::take(&mut walk.tab_pressed) || pressed(Key::Tab) {
            walk.toggle();
        }
        if walk.enabled && pressed(Key::E) {
            walk.take_off();
        }
        if walk.enabled {
            let input = WalkInput {
                direction: glam::Vec3::new(
                    key(Key::D) - key(Key::A),
                    0.0,
                    key(Key::W) - key(Key::S),
                ),
                run: modifiers.shift,
                crouch: modifiers.command,
                jump: pressed(Key::Space),
                dt,
            };
            walk.update(ui.ctx(), camera, doc, &input);
            if scroll != 0.0 {
                walk.settings.scale((scroll * 0.002).exp());
                walk.rescaled = true;
            }
            ui.ctx().request_repaint();
            return;
        }
        let dir = glam::Vec3::new(
            key(Key::D) - key(Key::A),
            key(Key::E) - key(Key::Q),
            key(Key::W) - key(Key::S),
        );
        let boost = if modifiers.shift {
            4.0
        } else if modifiers.command {
            0.25
        } else {
            1.0
        };
        nav.fly_velocity = approach(nav.fly_velocity, dir.normalize_or_zero() * boost, dt);
        if nav.fly_velocity != glam::Vec3::ZERO {
            camera.fly(nav.fly_velocity, dt);
        }
        if scroll != 0.0 {
            camera.fly_speed = (camera.fly_speed * (scroll * 0.002).exp()).clamp(0.01, 100.0);
        }
        // Keep frames coming while keys are held, even without mouse movement.
        ui.ctx().request_repaint();
        return;
    }

    let delta = response.drag_delta();
    let left = response.dragged_by(egui::PointerButton::Primary);
    let middle = response.dragged_by(egui::PointerButton::Middle);
    match camera_drag(left, middle, modifiers, tool_active) {
        Some(CameraDrag::Pan) => camera.pan(delta.x / height, delta.y / height),
        Some(CameraDrag::Orbit) => {
            let (yaw, pitch) = nav.settings.orbit_angles(delta, height);
            camera.orbit(yaw, pitch);
        }
        // Dragging up (a negative `delta.y`) moves in, towards where the
        // drag started.
        Some(CameraDrag::Zoom) => {
            let factor = (delta.y / height * ZOOM_PER_HEIGHT).exp();
            let origin = ui.input(|i| i.pointer.press_origin());
            zoom(camera, factor, &nav.settings, response.rect, origin);
        }
        None => {}
    }
    if !response.hovered() {
        return;
    }
    match swiped {
        Some((CameraDrag::Orbit, delta)) => {
            let (yaw, pitch) = nav.settings.orbit_angles(delta, height);
            camera.orbit(yaw, pitch);
        }
        Some((CameraDrag::Pan, delta)) => camera.pan(delta.x / height, delta.y / height),
        // Scrolling with Ctrl is a pinch to egui.
        Some((CameraDrag::Zoom, _)) | None => {}
    }
    // The wheel's zoom eases in over some frames, past its event's.
    let wheel = if nav.on_trackpad() { 0.0 } else { scroll };
    let factor = (-wheel * 0.002).exp() / nav.pinched(ui);
    if factor != 1.0 {
        let cursor = response.hover_pos();
        zoom(camera, factor, &nav.settings, response.rect, cursor);
    }
}

/// Zooms by `factor` at the speed `settings` has, towards the point under
/// `cursor` (in the viewport `rect`) if they say so, else towards the orbit
/// target.
fn zoom(
    camera: &mut OrbitCamera,
    factor: f32,
    settings: &NavigationSettings,
    rect: egui::Rect,
    cursor: Option<egui::Pos2>,
) {
    // A power, as zooming multiplies: twice the speed is the same zoom twice.
    let factor = factor.powf(settings.zoom_speed);
    match cursor.filter(|_| settings.zoom_to_cursor && rect.height() > 0.0) {
        Some(cursor) => {
            let at = (cursor - rect.min) / rect.size();
            let ndc = glam::Vec2::new(at.x * 2.0 - 1.0, 1.0 - at.y * 2.0);
            let point = camera.point_at_target_depth(ndc, rect.aspect_ratio());
            camera.zoom_about(factor, point);
        }
        None => camera.zoom(factor),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_camera_moves_the_same_with_or_without_a_tool() {
        use egui::Modifiers as M;
        for tool in [false, true] {
            let drag = |left, middle, modifiers| camera_drag(left, middle, modifiers, tool);
            assert_eq!(drag(false, true, M::NONE), Some(CameraDrag::Orbit));
            assert_eq!(drag(false, true, M::SHIFT), Some(CameraDrag::Pan));
            assert_eq!(drag(false, true, M::COMMAND), Some(CameraDrag::Zoom));
            assert_eq!(drag(true, false, M::ALT), Some(CameraDrag::Orbit));
            assert_eq!(drag(true, false, M::ALT | M::SHIFT), Some(CameraDrag::Pan));
            assert_eq!(
                drag(true, false, M::ALT | M::COMMAND),
                Some(CameraDrag::Zoom)
            );
            assert_eq!(drag(false, false, M::NONE), None);
        }
        // With a tool active the left button is the tool's, modifiers and all.
        for modifiers in [M::NONE, M::SHIFT, M::COMMAND, M::SHIFT | M::COMMAND] {
            assert_eq!(camera_drag(true, false, modifiers, true), None);
        }
    }

    #[test]
    fn inverting_the_mouse_reverses_only_the_vertical_orbit() {
        let delta = egui::vec2(10.0, 20.0);
        let mut settings = NavigationSettings::default();
        let (yaw, pitch) = settings.orbit_angles(delta, 100.0);
        settings.invert_y = true;
        assert_eq!(settings.orbit_angles(delta, 100.0), (yaw, -pitch));
    }
}
