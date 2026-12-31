//! The camera and viewport: flying, walking, framing, focus, zoom, projections and standard
//! views, the view cube, grid and axes, picking.

use super::*;
use crate::viewport::ScrollWith;

#[test]
fn right_drag_flies_with_wasd() {
    let mut harness = or_skip!(harness());
    let center = harness.state().viewport.rect.center();
    let start_eye = harness.state().camera.eye();
    let forward = (harness.state().camera.target - start_eye).normalize();

    let right_button = |pressed| Event::PointerButton {
        pos: center,
        button: PointerButton::Secondary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    let w_key = |pressed| Event::Key {
        key: Key::W,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    harness.event(Event::PointerMoved(center));
    harness.step();
    harness.event(right_button(true));
    harness.step();
    harness.event(w_key(true));
    for _ in 0..10 {
        harness.step();
    }
    harness.event(w_key(false));
    harness.event(right_button(false));
    harness.step();

    let moved = harness.state().camera.eye() - start_eye;
    assert!(moved.length() > 0.1, "camera didn't move: {moved}");
    // Straight ahead, without turning: the mouse didn't move.
    assert!(
        moved.normalize().dot(forward) > 0.99,
        "moved {moved}, forward {forward}"
    );
}

/// A key pressed while flying is the camera's until it's let go: held on
/// after the right button, its repeats run no shortcut.
#[test]
fn keys_held_past_a_flight_run_no_shortcuts() {
    let mut harness = or_skip!(harness());
    let center = harness.state().viewport.rect.center();
    let right_button = |pressed| Event::PointerButton {
        pos: center,
        button: PointerButton::Secondary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    let key_event = |key, pressed, modifiers| Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers,
    };
    // Something selected, which holding D would edit the axes of.
    key(&mut harness, Key::A, Modifiers::COMMAND);
    assert!(selected(&harness) > 0);
    harness.event(Event::PointerMoved(center));
    harness.step();
    let tool = harness.state_mut().active_tool_name();
    assert_ne!(tool.as_deref(), Some("Move"));

    for (held, modifiers) in [
        (Key::W, Modifiers::NONE),
        (Key::W, Modifiers::COMMAND),
        (Key::D, Modifiers::NONE),
        (Key::Space, Modifiers::COMMAND),
    ] {
        // Pressed in a frame of its own, or in the one the button is let go in.
        for last_moment in [false, true] {
            harness.event(right_button(true));
            harness.step();
            harness.event(key_event(held, true, modifiers));
            if !last_moment {
                harness.step();
            }
            harness.event(right_button(false));
            harness.step();
            for _ in 0..3 {
                harness.event(key_event(held, true, modifiers));
                harness.step();
                let app = harness.state_mut();
                assert_eq!(app.active_tool_name(), tool, "{held:?} {modifiers:?}");
                assert!(app.session.document().is_some(), "closed the scene");
                assert!(!app.axes.editing && !app.panels_hidden);
            }
            harness.event(key_event(held, false, modifiers));
            harness.step();
        }
    }

    // Pressed anew, they do what they're bound to.
    harness.event(key_event(Key::D, true, Modifiers::NONE));
    harness.step();
    assert!(harness.state().axes.editing);
    harness.event(key_event(Key::D, false, Modifiers::NONE));
    harness.step();
    key(&mut harness, Key::W, Modifiers::NONE);
    assert_eq!(
        harness.state_mut().active_tool_name().as_deref(),
        Some("Move")
    );
}

#[test]
fn tab_while_right_dragging_walks_on_the_floor() {
    // A 10 × 10 floor in the y = 0 plane; the scene is −Y up (the default).
    let floor = gw_core::primitive::Shape::Plane {
        width: 10.0,
        depth: 10.0,
    };
    let surfels = floor.surfels(0.05, 0.3, 1);
    let colors = vec![glam::Vec3::splat(0.6); surfels.len()];
    let style = gw_core::primitive::SplatStyle::default();
    let cloud = gw_core::primitive::surfels_to_cloud(&surfels, &colors, &style);
    let mut harness = or_skip!(harness_with(cloud));
    // Eye 3 m above the floor, looking along the horizon.
    let camera = &mut harness.state_mut().camera;
    camera.pitch = 0.0;
    camera.target += glam::Vec3::new(0.0, -3.0, 0.0) - camera.eye();
    let center = harness.state().viewport.rect.center();
    let right_button = |pressed| Event::PointerButton {
        pos: center,
        button: PointerButton::Secondary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    let hold = |harness: &mut Harness<'_, GausswerkApp>, key, pressed| {
        harness.event(Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        });
    };
    harness.event(Event::PointerMoved(center));
    harness.step();
    harness.event(right_button(true));
    harness.step();
    key(&mut harness, Key::Tab, Modifiers::NONE);
    assert!(harness.state().walk.enabled);
    for _ in 0..60 {
        harness.step();
    }
    // The scale is guessed from the scene's size when walking starts.
    let settings = &harness.state().walk.settings;
    let u = settings.units_per_meter;
    assert!(u > 0.2 && u < 1.0, "{u} units per meter");
    let eye_height = settings.eye_height * u;
    let eye = harness.state().camera.eye();
    // Up is −Y: standing on the floor puts the eye at y = −eye height.
    assert!((eye.y + eye_height).abs() < 0.01 * u, "eye at {eye}");

    // Walking keeps the height.
    hold(&mut harness, Key::W, true);
    for _ in 0..10 {
        harness.step();
    }
    hold(&mut harness, Key::W, false);
    harness.step();
    let walked = harness.state().camera.eye() - eye;
    assert!(walked.length() > 0.3, "walked {walked}");
    assert!(walked.y.abs() < 0.02, "walked {walked}");

    // Ctrl crouches (the eye eases down to 60 %), and letting go stands up.
    let eye_y = |harness: &Harness<'_, GausswerkApp>| harness.state().camera.eye().y;
    set_modifiers(&mut harness, Modifiers::COMMAND);
    for _ in 0..20 {
        harness.step();
    }
    assert!(harness.state().walk.crouching);
    let crouched = eye_y(&harness);
    assert!(
        (crouched + 0.6 * eye_height).abs() < 0.01 * u,
        "eye at {crouched}"
    );
    set_modifiers(&mut harness, Modifiers::NONE);
    for _ in 0..20 {
        harness.step();
    }
    assert!(!harness.state().walk.crouching);
    let standing = eye_y(&harness);
    assert!(
        (standing + eye_height).abs() < 0.01 * u,
        "eye at {standing}"
    );

    // E takes off into flight, which stays on for the next drag.
    key(&mut harness, Key::E, Modifiers::NONE);
    assert!(!harness.state().walk.enabled);
    harness.event(right_button(false));
    harness.step();
    harness.event(right_button(true));
    harness.step();
    assert!(!harness.state().walk.enabled);
    harness.event(right_button(false));
    harness.step();
}

/// View → Walk Mode has right-drag walk without Tab, and needs a scene.
#[test]
fn the_view_menu_has_walk_mode() {
    let mut harness = or_skip!(harness());
    let walk_mode = |harness: &mut Harness<'_, GausswerkApp>| {
        harness.get_by_label("View").click();
        // The menu's first frame is a sizing pass, its items disabled.
        harness.run_steps(2);
        harness.get_by_label("Walk Mode").click();
        harness.run_steps(2);
        key(harness, Key::Escape, Modifiers::NONE);
        harness.step();
    };
    walk_mode(&mut harness);
    assert!(harness.state().walk.enabled);

    let center = harness.state().viewport.rect.center();
    let right_button = |pressed| Event::PointerButton {
        pos: center,
        button: PointerButton::Secondary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    harness.event(Event::PointerMoved(center));
    harness.step();
    harness.event(right_button(true));
    harness.run_steps(2);
    assert_eq!(harness.state_mut().instruction_heading(), "Walk");
    harness.event(right_button(false));
    harness.step();

    walk_mode(&mut harness);
    assert!(!harness.state().walk.enabled);

    let empty = or_skip!(empty_harness());
    let listing = empty.state().listing(commands::AppCommand::WalkMode);
    assert_eq!(listing.why_not.as_deref(), Some(commands::NO_DOC));
}

/// Walks through a real scene, printing where the walker goes and saving
/// frames: `GAUSSWERK_TEST_PLY=scene.ply [GAUSSWERK_TEST_UP=+z]
/// [GAUSSWERK_TEST_UNITS=<units per meter>] GAUSSWERK_TEST_SHOTS=dir cargo test --release -p gausswerk -- --ignored
/// --nocapture real_scene_walk`
#[test]
#[ignore = "needs GAUSSWERK_TEST_PLY"]
fn real_scene_walk() {
    let path = scene_var!("GAUSSWERK_TEST_PLY");
    let cloud = scene_ply(&path);
    let mut harness = or_skip!(harness_with(cloud));
    scene_up(&mut harness);
    // Start a little above the middle of the scene, looking along the horizon.
    let positions = &doc(&harness).splats().positions;
    let sample: Vec<[f32; 3]> = positions.iter().step_by(100).copied().collect();
    let (middle, radius) = gw_core::bounds::robust_bounds(&sample).unwrap();
    let camera = &mut harness.state_mut().camera;
    let up = camera.up.to_y_up().inverse() * glam::Vec3::Y;
    camera.pitch = 0.0;
    camera.target += middle + up * radius * 0.3 - camera.eye();
    let center = harness.state().viewport.rect.center();
    let right_button = |pressed| Event::PointerButton {
        pos: center,
        button: PointerButton::Secondary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    let report = |harness: &Harness<'_, GausswerkApp>, what: &str| {
        let app = harness.state();
        eprintln!(
            "{what}: eye {:.3}, {:.3} units per meter, {:?}",
            app.camera.eye(),
            app.walk.settings.units_per_meter,
            app.walk.note()
        );
    };
    harness.event(Event::PointerMoved(center));
    harness.step();
    harness.event(right_button(true));
    harness.step();
    report(&harness, "start");
    key(&mut harness, Key::Tab, Modifiers::NONE);
    let t = std::time::Instant::now();
    harness.step();
    eprintln!("collision grid built in {:?}", t.elapsed());
    for _ in 0..40 {
        harness.step();
    }
    report(&harness, "landed");
    // `GAUSSWERK_TEST_UNITS` overrides the guessed scale (units per meter).
    if let Ok(units) = std::env::var("GAUSSWERK_TEST_UNITS") {
        harness.state_mut().walk.settings.units_per_meter = units.parse().unwrap();
        for _ in 0..20 {
            harness.step();
        }
        report(&harness, "rescaled");
    }
    shot(&mut harness, "walk_0_landed");
    for (i, turn) in [0.0, 200.0, 200.0].into_iter().enumerate() {
        // 0.004 rad per point: 200 points turn about 46°.
        harness.event(Event::PointerMoved(center + egui::vec2(turn, 0.0)));
        harness.step();
        harness.event(Event::Key {
            key: Key::W,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        });
        for _ in 0..30 {
            harness.step();
        }
        harness.event(Event::Key {
            key: Key::W,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: Modifiers::NONE,
        });
        harness.step();
        report(&harness, &format!("walked {i}"));
        shot(&mut harness, &format!("walk_{}_walked", i + 1));
    }
    harness.event(right_button(false));
    harness.step();
}

/// Presses a key of the View menu's, and waits for what its plugin, a
/// sandboxed one, does of it.
fn view_key(harness: &mut Harness<'_, GausswerkApp>, pressed: Key, modifiers: Modifiers) {
    key(harness, pressed, modifiers);
    settle_plugins(harness);
}

/// F frames the selection, or the scene when nothing is selected; Home and
/// Shift+F always the scene.
#[test]
fn f_frames_the_selection_and_home_the_scene() {
    let mut harness = or_skip!(harness());
    let framed = |harness: &mut Harness<'_, GausswerkApp>, key_: Key, modifiers| {
        // Look from elsewhere first, so framing has something to do.
        harness.state_mut().camera.distance *= 3.0;
        harness.state_mut().camera.target += glam::Vec3::X;
        view_key(harness, key_, modifiers);
        let camera = &harness.state().camera;
        (camera.target, camera.distance)
    };
    let (scene_target, scene_distance) = framed(&mut harness, Key::Home, Modifiers::NONE);
    let same = |(t, d): (glam::Vec3, f32)| {
        (t - scene_target).length() < 1e-4 && (d - scene_distance).abs() < 1e-4
    };
    assert!(
        same(framed(&mut harness, Key::F, Modifiers::NONE)),
        "nothing selected"
    );
    assert!(same(framed(&mut harness, Key::F, Modifiers::SHIFT)));

    // A small corner of the grid, selected.
    let view = harness.state().viewport.rect;
    let corner = view.center() + egui::vec2(view.width() * 0.05, view.height() * 0.05);
    drag(&mut harness, view.center(), corner);
    settle(&mut harness);
    assert!(selected(&harness) > 0);
    let (target, distance) = framed(&mut harness, Key::F, Modifiers::NONE);
    assert!(
        distance < scene_distance * 0.5,
        "{distance} vs {scene_distance}"
    );
    assert!((target - scene_target).length() > 1e-3);
    assert!(same(framed(&mut harness, Key::Home, Modifiers::NONE)));
}

/// A picked depth turns back into the point it came from, from any camera.
/// Unprojecting the far plane instead gives NaN for some of these, which a
/// double-click would put into the camera angles, blanking the view.
#[test]
fn pick_point_matches_the_pixel_and_depth() {
    use glam::Vec3;
    let mut seed = 12345u32;
    let mut rnd = move || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 8) as f32 / (1u32 << 24) as f32
    };
    for i in 0..20000 {
        let camera = OrbitCamera {
            distance: 10f32.powf(rnd() * 4.0 - 2.0),
            yaw: rnd() * std::f32::consts::TAU,
            pitch: rnd() * 3.0 - 1.5,
            target: (Vec3::new(rnd(), rnd(), rnd()) - 0.5) * 10f32.powf(rnd() * 3.0),
            projection: if i % 4 == 0 {
                Projection::Orthographic
            } else {
                Projection::Perspective
            },
            ..Default::default()
        };
        let pick = Pick {
            view: camera.view_matrix(),
            proj: camera.projection_matrix(1.6),
            ndc: glam::Vec2::new(rnd(), rnd()) * 2.0 - 1.0,
            splat_depth: None,
            mesh_depth: None,
            purpose: PickUse::Focus,
        };
        let depth = camera.distance * (0.01 + rnd() * 3.0);
        let point = pick.point_at(depth);
        // In f64 the far-plane unprojection is exact enough to compare with.
        let inv = (pick.proj.as_dmat4() * pick.view.as_dmat4()).inverse();
        let near = inv.project_point3(pick.ndc.as_dvec2().extend(0.0));
        let far = inv.project_point3(pick.ndc.as_dvec2().extend(1.0));
        let forward = -pick.view.as_dmat4().row(2).truncate();
        let eye = pick.view.as_dmat4().inverse().w_axis.truncate();
        let t = (f64::from(depth) - (near - eye).dot(forward)) / (far - near).dot(forward);
        let expected = near + (far - near) * t;
        // f32 resolves world positions to ~1e-7 of their size.
        let tolerance = 1e-4 * f64::from(depth) + 1e-6 * expected.length();
        assert!(
            point.as_dvec3().distance(expected) <= tolerance,
            "{camera:?} at {} depth {depth}: {point}, expected {expected}",
            pick.ndc
        );
    }
}

#[test]
fn a_middle_click_focuses_on_the_point_under_the_cursor() {
    let mut harness = or_skip!(harness());
    let eye = harness.state().camera.eye();
    // A point on the grid (the z = 0 plane), off the view's center.
    let spot = glam::Vec3::new(0.5, 0.3, 0.0);
    let at = screen_pos(&harness, spot);
    click_with(&mut harness, PointerButton::Middle, at, Modifiers::NONE);
    let camera = &harness.state().camera;
    assert!(
        (camera.target - spot).length() < 0.03,
        "target {} vs {spot}",
        camera.target
    );
    assert!(
        (camera.eye() - eye).length() < 1e-3,
        "the eye must stay put"
    );
    // The point is now in the middle of the view.
    let view = harness.state().viewport.rect;
    assert!(screen_pos(&harness, spot).distance(view.center()) < 2.0);

    // With a tool active, a plain click (even a double one) belongs to the
    // tool...
    key(&mut harness, Key::Q, Modifiers::NONE);
    let other = glam::Vec3::new(-0.6, -0.4, 0.0);
    let at = screen_pos(&harness, other);
    harness
        .ctx
        .options_mut(|o| o.input_options.max_double_click_delay = 3.0);
    for _ in 0..2 {
        click_with(&mut harness, PointerButton::Primary, at, Modifiers::NONE);
    }
    settle(&mut harness);
    assert!((harness.state().camera.target - spot).length() < 0.03);
    // ...while a middle click still focuses, and so does Alt + click, its
    // stand-in.
    click_with(&mut harness, PointerButton::Middle, at, Modifiers::NONE);
    assert!((harness.state().camera.target - other).length() < 0.03);
    click_with(&mut harness, PointerButton::Primary, at, Modifiers::ALT);
    assert!((harness.state().camera.target - other).length() < 0.03);
    let back = screen_pos(&harness, spot);
    click_with(&mut harness, PointerButton::Primary, back, Modifiers::ALT);
    assert!((harness.state().camera.target - spot).length() < 0.03);

    // Nothing there: the camera stays.
    let corner = view.left_top() + egui::vec2(3.0, 3.0);
    click_with(&mut harness, PointerButton::Middle, corner, Modifiers::NONE);
    assert!((harness.state().camera.target - spot).length() < 0.03);
    assert!(harness.state().toasts.status.contains("Nothing solid"));
}

#[test]
fn the_wheel_zooms_towards_the_cursor_when_asked() {
    let mut harness = or_skip!(harness());
    let spot = glam::Vec3::new(0.5, 0.3, 0.0);
    let at = screen_pos(&harness, spot);
    // By default towards the orbit target, which stays put.
    let before = harness.state().camera.clone();
    wheel(&mut harness, at);
    let camera = &harness.state().camera;
    assert!(camera.distance < before.distance * 0.99, "didn't zoom in");
    assert!((camera.target - before.target).length() < 1e-5);

    // Towards the cursor: what's under it stays there, and the target moves
    // towards it.
    harness.state_mut().navigation.settings.zoom_to_cursor = true;
    let at = screen_pos(&harness, spot);
    let before = harness.state().camera.clone();
    wheel(&mut harness, at);
    let camera = &harness.state().camera;
    assert!(camera.distance < before.distance * 0.99, "didn't zoom in");
    let moved = screen_pos(&harness, spot).distance(at);
    assert!(moved < 0.5, "the spot moved {moved} points");
    assert!(
        (camera.target - spot).length() < (before.target - spot).length() * 0.99,
        "the target didn't move towards the spot"
    );
}

#[test]
fn zoom_speed_scales_the_wheel_the_pinch_and_the_drag() {
    let mut harness = or_skip!(harness());
    let at = harness.state().viewport.rect.center();
    // How far each zooms at `speed`, as a power of e.
    let zooms = |harness: &mut Harness<'_, GausswerkApp>, speed: f32| {
        harness.state_mut().navigation.settings.zoom_speed = speed;
        let start = harness.state().camera.clone();
        let mut zoomed = |by: &dyn Fn(&mut Harness<'_, GausswerkApp>)| {
            harness.state_mut().camera = start.clone();
            by(harness);
            (start.distance / harness.state().camera.distance).ln()
        };
        let all = [
            zoomed(&|harness| wheel(harness, at)),
            zoomed(&|harness| {
                harness.event(egui::Event::Zoom(1.2));
                harness.run_steps(20);
            }),
            zoomed(&|harness| {
                set_modifiers(harness, Modifiers::COMMAND);
                drag_with(
                    harness,
                    PointerButton::Middle,
                    at,
                    at - egui::vec2(0.0, 40.0),
                );
                set_modifiers(harness, Modifiers::NONE);
            }),
        ];
        harness.state_mut().camera = start;
        all
    };
    let one = zooms(&mut harness, 1.0);
    let two = zooms(&mut harness, 2.0);
    for (i, (one, two)) in one.into_iter().zip(two).enumerate() {
        assert!(one > 0.05, "{i} zoomed {one}");
        assert!(
            (two / one - 2.0).abs() < 1e-2,
            "{i} zoomed {one} then {two}"
        );
    }
}

/// With Trackpad chosen, two fingers orbit, pan with Shift, and zoom only
/// with Ctrl. A pinch zooms either way.
#[test]
fn a_trackpad_orbits_pans_and_pinches() {
    let mut harness = or_skip!(harness());
    let at = harness.state().viewport.rect.center();
    harness.event(egui::Event::PointerMoved(at));
    harness.step();
    // The camera before and after a scroll with `modifiers`.
    let swipe = |harness: &mut Harness<'_, GausswerkApp>, modifiers| {
        let before = harness.state().camera.clone();
        set_modifiers(harness, modifiers);
        harness.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: egui::vec2(0.5, 1.0),
            modifiers,
            phase: egui::TouchPhase::Move,
        });
        harness.run_steps(20);
        set_modifiers(harness, Modifiers::NONE);
        harness.run_steps(20);
        (before, harness.state().camera.clone())
    };
    let turned = |a: &OrbitCamera, b: &OrbitCamera| a.yaw != b.yaw && a.pitch != b.pitch;

    let (before, after) = swipe(&mut harness, Modifiers::NONE);
    assert!(after.distance < before.distance && !turned(&before, &after));

    harness.state_mut().navigation.settings.scroll_with = ScrollWith::Trackpad;
    let (before, after) = swipe(&mut harness, Modifiers::NONE);
    assert!(turned(&before, &after));
    assert_eq!(
        (after.distance, after.target),
        (before.distance, before.target)
    );

    let (before, after) = swipe(&mut harness, Modifiers::SHIFT);
    assert!(!turned(&before, &after));
    let moved = after
        .view_matrix()
        .transform_vector3(after.target - before.target);
    assert!(moved.x.abs() > 1e-4 && moved.y.abs() > 1e-4, "{moved}");

    let (before, after) = swipe(&mut harness, Modifiers::COMMAND);
    assert!(after.distance < before.distance && !turned(&before, &after));

    // A swipe with Shift that the platform takes for a pinch.
    let before = harness.state().camera.distance;
    set_modifiers(&mut harness, Modifiers::SHIFT);
    harness.event(egui::Event::Zoom(1.25));
    harness.step();
    set_modifiers(&mut harness, Modifiers::NONE);
    assert_eq!(harness.state().camera.distance, before);

    for with in [ScrollWith::Trackpad, ScrollWith::Mouse] {
        harness.state_mut().navigation.settings.scroll_with = with;
        let before = harness.state().camera.distance;
        harness.event(egui::Event::Zoom(1.25));
        harness.step();
        let after = harness.state().camera.distance;
        assert!((before / after - 1.25).abs() < 1e-3, "{before} to {after}");
    }
}

#[test]
fn orthographic_views_and_standard_views() {
    let mut harness = or_skip!(harness());
    // The grid faces the camera in the target's plane, so switching keeps it
    // the same size on screen.
    let perspective = lit_pixels(&mut harness);
    view_key(&mut harness, Key::Num5, Modifiers::NONE);
    assert_eq!(harness.state().camera.projection, Projection::Orthographic);
    let ortho = lit_pixels(&mut harness);
    shot(&mut harness, "ortho");
    assert!(
        (ortho as f32 / perspective as f32 - 1.0).abs() < 0.1,
        "{ortho} vs {perspective} lit pixels"
    );

    // Move the eye past the grid: an orthographic view still shows it.
    let camera = &mut harness.state_mut().camera;
    let forward = (camera.target - camera.eye()).normalize();
    camera.target += forward * (camera.distance + 1.0);
    harness.step();
    let behind = lit_pixels(&mut harness);
    assert!(behind as f32 > ortho as f32 * 0.9, "{behind} vs {ortho}");
    let camera = &mut harness.state_mut().camera;
    camera.target -= forward * (camera.distance + 1.0);
    harness.step();

    // Focusing slides over to the point instead of turning.
    let (yaw, pitch) = (harness.state().camera.yaw, harness.state().camera.pitch);
    let spot = glam::Vec3::new(0.5, 0.3, 0.0);
    let at = screen_pos(&harness, spot);
    click_with(&mut harness, PointerButton::Middle, at, Modifiers::NONE);
    let camera = &harness.state().camera;
    assert!((camera.target - spot).length() < 0.03, "{}", camera.target);
    assert_eq!((camera.yaw, camera.pitch), (yaw, pitch));

    // Blender's number keys: 7 = top, Ctrl+1 = back; 5 switches back.
    view_key(&mut harness, Key::Num7, Modifiers::NONE);
    let camera = &harness.state().camera;
    assert_eq!(camera.pitch, std::f32::consts::FRAC_PI_2);
    view_key(&mut harness, Key::Num1, Modifiers::COMMAND);
    let camera = &harness.state().camera;
    assert_eq!((camera.yaw, camera.pitch), (std::f32::consts::PI, 0.0));
    view_key(&mut harness, Key::Num5, Modifiers::NONE);
    assert_eq!(harness.state().camera.projection, Projection::Perspective);
}

/// The View menu's toggles say what the view bar's do: its plugin is
/// sandboxed, so it can't share the texts.
#[test]
fn the_view_menus_toggles_say_what_the_view_bars_do() {
    use gw_plugin_api::ViewSettings;
    let mut harness = or_skip!(harness());
    let registry = &mut harness.state_mut().registry;
    for (name, help) in [
        ("Mip-Splatting Filter", ViewSettings::MIP_FILTER_HELP),
        ("Splat Rings", ViewSettings::RINGS_HELP),
    ] {
        let items = registry.menu_items_mut().iter();
        let said: Vec<_> = (items.map(|m| m.about()))
            .filter(|about| about.name == name)
            .map(|about| about.description)
            .collect();
        assert_eq!(said, [help]);
    }
}

/// The view keys and toggles are View menu items (the View Menu plugin):
/// checkboxes and a submenu in the menu, run by their keys, but not while
/// flying.
#[test]
fn view_menu_items_and_their_keys() {
    let mut harness = or_skip!(harness());
    // F frames the scene (the grid, around the origin).
    harness.state_mut().camera.target += glam::Vec3::new(5.0, 0.0, 0.0);
    harness.step();
    view_key(&mut harness, Key::F, Modifiers::NONE);
    let target = harness.state().camera.target;
    assert!(target.length() < 0.1, "{target}");

    // An on/off setting is a checkbox, with its key in the label.
    harness.get_by_label("View").click();
    harness.run_steps(2);
    harness.get_by_label("Mip-Splatting Filter (M)").click();
    settle_plugins(&mut harness);
    assert!(harness.state().session.shared.view_settings.mip_filter);
    // (Like any click in a menu, it closes the menu.)
    harness.get_by_label("View").click();
    harness.run_steps(2);
    // In the menu, drawn after the view bar.
    harness
        .get_all_by_label("Orthographic (5)")
        .last()
        .unwrap()
        .click();
    settle_plugins(&mut harness);
    assert_eq!(harness.state().camera.projection, Projection::Orthographic);

    // The standard views are in a submenu.
    harness.get_by_label("View").click();
    harness.run_steps(2);
    // (egui adds an arrow to a submenu button.)
    harness.get_by_label_contains("Standard Views").click();
    harness.run_steps(2);
    // (A button's label includes its shortcut.)
    harness.get_by_label_contains("Top").click();
    settle_plugins(&mut harness);
    assert_eq!(harness.state().camera.pitch, std::f32::consts::FRAC_PI_2);
    key(&mut harness, Key::Escape, Modifiers::NONE);

    // Digits don't turn the camera while flying (right drag).
    let center = harness.state().viewport.rect.center();
    let right = |pressed| Event::PointerButton {
        pos: center,
        button: PointerButton::Secondary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    harness.event(Event::PointerMoved(center));
    harness.event(right(true));
    harness.step();
    view_key(&mut harness, Key::Num1, Modifiers::NONE);
    assert_eq!(harness.state().camera.pitch, std::f32::consts::FRAC_PI_2);
    harness.event(right(false));
    harness.step();
    view_key(&mut harness, Key::Num1, Modifiers::NONE);
    assert_eq!(harness.state().camera.pitch, 0.0, "front, once landed");
}

#[test]
fn look_speed_scales_mouse_look_and_smoothing_finishes_the_turn() {
    let mut harness = or_skip!(harness());
    let center = harness.state().viewport.rect.center();
    let (a, b) = (center, center + egui::vec2(40.0, 0.0));
    let turn = |harness: &mut Harness<'_, GausswerkApp>, speed: f32| {
        harness.state_mut().navigation.settings.look_speed = speed;
        harness.event(Event::PointerMoved(a));
        harness.step();
        let before = harness.state().camera.yaw;
        drag_with(harness, PointerButton::Secondary, a, b);
        // Smoothing eases out the rest of the turn after the drag.
        for _ in 0..30 {
            harness.step();
        }
        harness.state().camera.yaw - before
    };
    let one = turn(&mut harness, 1.0);
    let two = turn(&mut harness, 2.0);
    assert!(one.abs() > 1e-2, "turned {one}");
    assert!((two / one - 2.0).abs() < 1e-3, "turned {one} then {two}");
}

#[test]
fn camera_buttons_work_while_a_gizmo_tool_is_active() {
    let mut harness = or_skip!(harness());
    for tool in [Key::W, Key::T] {
        key(&mut harness, tool, Modifiers::NONE);
        harness.step();
        // Rest the pointer in the viewport, away from the gizmo and the
        // command panel at the lower left.
        let view = harness.state().viewport.rect;
        let a = view.center() + egui::vec2(view.width() * 0.25, view.height() * 0.2);
        let b = a + egui::vec2(60.0, -30.0);
        harness.event(Event::PointerMoved(a));
        harness.step();
        harness.step();

        let before = harness.state().camera.clone();
        drag_with(&mut harness, PointerButton::Middle, a, b);
        let after = harness.state().camera.clone();
        assert!(
            (after.yaw - before.yaw).abs() > 1e-3,
            "{tool:?}: middle drag didn't orbit"
        );

        harness.event(Event::PointerMoved(a));
        harness.step();
        harness.step();
        set_modifiers(&mut harness, Modifiers::SHIFT);
        let before = harness.state().camera.clone();
        drag_with(&mut harness, PointerButton::Middle, a, b);
        set_modifiers(&mut harness, Modifiers::NONE);
        let after = harness.state().camera.clone();
        assert!(
            (after.target - before.target).length() > 1e-3,
            "{tool:?}: Shift + middle drag didn't pan"
        );

        harness.event(Event::PointerMoved(a));
        harness.step();
        harness.step();
        set_modifiers(&mut harness, Modifiers::ALT);
        let before = harness.state().camera.clone();
        drag_with(&mut harness, PointerButton::Primary, a, b);
        set_modifiers(&mut harness, Modifiers::NONE);
        let after = harness.state().camera.clone();
        assert!(
            (after.yaw - before.yaw).abs() > 1e-3,
            "{tool:?}: Alt + left drag didn't orbit"
        );
        // ...and didn't edit anything.
        assert!(
            harness
                .state()
                .session
                .history()
                .done_names()
                .next()
                .is_none()
        );

        harness.event(Event::PointerMoved(a));
        harness.step();
        harness.step();
        let before = harness.state().camera.clone();
        drag_with(&mut harness, PointerButton::Secondary, a, b);
        let after = harness.state().camera.clone();
        assert!(
            (after.yaw - before.yaw).abs() > 1e-3,
            "{tool:?}: right drag didn't look around"
        );
    }
}

/// How long the Measure tool's hover pick takes on a real project:
/// `GAUSSWERK_TEST_PROJECT=scene.gwproj cargo test --release -p gausswerk -- --ignored real_project_pick_latency --nocapture`.
#[test]
#[ignore = "needs GAUSSWERK_TEST_PROJECT"]
fn real_project_pick_latency() {
    let path = scene_var!("GAUSSWERK_TEST_PROJECT");
    let mut harness = or_skip!(project_harness(&path));
    for _ in 0..20 {
        harness.step();
    }
    let t = std::time::Instant::now();
    for _ in 0..10 {
        harness.step();
    }
    eprintln!("frame: {:.1} ms", t.elapsed().as_secs_f64() * 100.0);

    key(&mut harness, Key::U, Modifiers::NONE);
    let rect = harness.state().viewport.rect;
    let idle = |h: &Harness<'_, GausswerkApp>| {
        let app = h.state();
        app.picking.pending.is_none()
            && app.picking.queued.is_none()
            && app.picking.request.is_none()
    };
    let wait = |h: &mut Harness<'_, GausswerkApp>| {
        let t = std::time::Instant::now();
        let mut frames = 0;
        while !idle(h) && frames < 1000 {
            h.step();
            frames += 1;
        }
        (frames, t.elapsed().as_secs_f64() * 1000.0)
    };
    // One still hover at a time.
    for (fx, fy) in [(0.3, 0.6), (0.5, 0.7), (0.7, 0.5)] {
        let pos = rect.lerp_inside(egui::vec2(fx, fy));
        harness.event(Event::PointerMoved(pos));
        harness.step();
        let (frames, ms) = wait(&mut harness);
        eprintln!("hover at ({fx}, {fy}): {frames} frames, {ms:.0} ms");
    }
    // A sweep, one move per frame, then stop: how long until the last
    // position is picked.
    for k in 0..30 {
        let pos = rect.lerp_inside(egui::vec2(0.2 + 0.02 * k as f32, 0.6));
        harness.event(Event::PointerMoved(pos));
        harness.step();
    }
    let (frames, ms) = wait(&mut harness);
    eprintln!("after a sweep: {frames} frames, {ms:.0} ms");
}

#[test]
fn grid_and_origin_axes_toggle() {
    let mut harness = or_skip!(harness());
    use gw_render::grid::AXIS_COLORS;
    let [red, _, blue] = AXIS_COLORS;
    // Looking down at the ground from the front, the grid fills the lower half.
    let camera = &mut harness.state_mut().camera;
    camera.pitch = 0.5;
    camera.yaw = 0.3;
    harness.step();
    let plain = (lit_pixels(&mut harness), pixels_near(&mut harness, red));

    harness.state_mut().session.shared.view_settings.grid = true;
    harness.step();
    shot(&mut harness, "grid");
    let lit = lit_pixels(&mut harness);
    assert!(
        lit > plain.0 + 2000,
        "grid lit {lit} pixels, {} without",
        plain.0
    );
    // The X axis runs along the ground in red.
    let reds = pixels_near(&mut harness, red);
    assert!(
        reds > plain.1 + 50,
        "{reds} red pixels, {} without",
        plain.1
    );

    // The origin axes add Z in blue (the grid shows X and Z, so turn it off).
    harness.state_mut().session.shared.view_settings.grid = false;
    harness.step();
    let before = pixels_near(&mut harness, blue);
    harness.state_mut().session.shared.view_settings.origin_axes = true;
    harness.step();
    shot(&mut harness, "origin_axes");
    let blues = pixels_near(&mut harness, blue);
    assert!(blues > before + 40, "{blues} blue pixels, {before} without");
}

#[test]
fn each_standard_view_looks_from_its_own_side() {
    use gw_plugin_api::StandardView;
    let sides = StandardView::ALL.map(orientation::direction);
    for (i, side) in sides.iter().enumerate() {
        assert_eq!(side.abs().max_element(), 1.0, "an axis");
        assert_eq!(sides.iter().filter(|other| *other == side).count(), 1);
        // ALL lists each side, then its opposite.
        let opposite = sides[i ^ 1];
        assert_eq!(*side, -opposite, "{:?}", StandardView::ALL[i]);
    }
}

/// Where the view cube is: in the viewport's corner, under the view bar.
fn cube_area(harness: &Harness<'_, GausswerkApp>) -> egui::Rect {
    let bar = area(harness, "view bar");
    orientation::view_cube_area(harness.state().viewport.rect.with_min_y(bar.bottom()))
}

#[test]
fn view_cube_click_picks_a_side_and_drag_orbits() {
    let mut harness = or_skip!(harness());
    harness.state_mut().session.shared.view_settings.view_cube = true;
    let camera = &mut harness.state_mut().camera;
    camera.yaw = 0.3;
    camera.pitch = 0.3;
    harness.step();
    shot(&mut harness, "view_cube");
    let area = cube_area(&harness);
    // Seen mostly from the front, the cube's middle is on its Front face.
    let middle = area.center();
    harness.event(Event::PointerMoved(middle));
    harness.step();
    for pressed in [true, false] {
        harness.event(Event::PointerButton {
            pos: middle,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
        harness.step();
    }
    let camera = &harness.state().camera;
    assert!(camera.yaw.abs() < 1e-5 && camera.pitch.abs() < 1e-5);

    // Dragging the cube orbits without moving the target (as the viewport
    // would with no tool), and selects nothing.
    let target = camera.target;
    drag(&mut harness, middle, middle + egui::vec2(30.0, 0.0));
    let camera = &harness.state().camera;
    assert!(camera.yaw.abs() > 0.05, "yaw {}", camera.yaw);
    assert_eq!(camera.target, target);
    assert_eq!(selected(&harness), 0);
}

#[test]
fn view_cube_faces_seen_edge_on_stay_inside_it() {
    let mut harness = or_skip!(harness());
    // Square to the front but looking down, or level and turned: a side or
    // the top face is a slanted sliver, with corners of nearly 180° that
    // egui's outline (a miter join with no limit) would stretch into lines.
    let views = [0.002, 0.005, 0.01, 0.02, 0.04]
        .into_iter()
        .flat_map(|turn| [(turn, 0.45), (0.6, turn)]);
    for theme in [crate::theme::Theme::Light, crate::theme::Theme::Graphite] {
        set_theme(&mut harness, theme);
        // Fonts set now take effect next frame (Floating's differ), and
        // the layout moves once they do.
        harness.step();
        harness.step();
        for (yaw, pitch) in views.clone() {
            let camera = &mut harness.state_mut().camera;
            camera.yaw = yaw;
            camera.pitch = pitch;
            harness.state_mut().session.shared.view_settings.view_cube = false;
            harness.step();
            let without = harness.render().expect("render");
            harness.state_mut().session.shared.view_settings.view_cube = true;
            harness.step();
            shot(
                &mut harness,
                &format!("view_cube_edge_on_{}_{yaw}_{pitch}", theme.label()),
            );
            let with = harness.render().expect("render");
            let ppp = harness.ctx.pixels_per_point();
            let in_view = view_pixel(&harness);
            let cube = cube_area(&harness).expand(2.0) * ppp;
            // In the viewport, but not on the cube (nor the view bar, whose
            // toggle lights up too).
            let changed = with
                .enumerate_pixels()
                .filter(|&(x, y, p)| {
                    let at = pos2(x as f32 + 0.5, y as f32 + 0.5);
                    in_view(x, y) && !cube.contains(at) && *p != *without.get_pixel(x, y)
                })
                .count();
            assert_eq!(
                changed,
                0,
                "{} theme, yaw {yaw}, pitch {pitch}: the cube changed {changed} pixels outside its area",
                theme.label()
            );
        }
    }
}

/// The Scene's Up Axis section sets which way is up, as an undo step the
/// camera follows, and a file opened next starts with it.
#[test]
fn the_scenes_up_axis_is_an_edit_the_camera_follows() {
    use gw_render::UpAxis;
    let mut harness = or_skip!(harness());
    let up = |harness: &Harness<'_, GausswerkApp>| {
        assert_eq!(doc(harness).up_axis(), harness.state().camera.up);
        doc(harness).up_axis()
    };
    open_panel(&mut harness, "Up Axis");
    assert_eq!(up(&harness), UpAxis::NegY);
    harness.get_by_label("+Z").click();
    harness.run_steps(2);
    assert_eq!(up(&harness), UpAxis::PosZ);
    assert!(harness.state().session.has_unsaved_changes());

    key(&mut harness, Key::Z, Modifiers::COMMAND);
    harness.step();
    assert_eq!(up(&harness), UpAxis::NegY);
    key(&mut harness, Key::Z, Modifiers::COMMAND | Modifiers::SHIFT);
    harness.step();
    assert_eq!(up(&harness), UpAxis::PosZ);

    let app = harness.state_mut();
    app.set_cloud("next.ply".into(), grid_cloud());
    assert_eq!(app.persisted().up_axis.0, Some(2));
    harness.step();
    assert_eq!(up(&harness), UpAxis::PosZ);
    // A project has its own.
    let scene = gw_plugin_api::Scene::new(Document::new(grid_cloud(), "own"));
    harness
        .state_mut()
        .open_project("own.gwproj".into(), None, scene);
    harness.step();
    assert_eq!(up(&harness), UpAxis::NegY);
}
