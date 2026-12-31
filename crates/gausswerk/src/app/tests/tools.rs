//! Generate and process tools: primitives, Fill Holes, Decimate, paint, and
//! background jobs.

use gw_plugin_api::ActiveObject;

use super::*;

#[test]
fn primitives_are_fitted_to_the_selection_or_placed_in_view() {
    let mut harness = or_skip!(harness());
    // Select the left half of the grid: a flat patch in the z = 0 plane.
    rail_pick(&mut harness, "Box Select (Q)");
    harness.step();
    let view = harness.state().viewport.rect;
    drag(
        &mut harness,
        pos2(view.left() + 5.0, view.top() + 5.0),
        pos2(view.center().x, view.bottom() - 5.0),
    );
    let half = selected(&harness);
    let (min, max) = doc(&harness).selection_bounds().unwrap();

    open_panel(&mut harness, "Primitives");
    harness.get_by_label("Create Plane Enter").click();
    settle_plugins(&mut harness);
    let d = doc(&harness);
    assert_eq!(d.layers().len(), 2);
    assert_eq!(d.layers()[1].name, "Plane");
    assert_eq!(d.active_layer(), 1);
    // Deselected, so the transform tools move the new layer.
    assert_eq!(selected(&harness), 0);
    let added = d.splats().len() - 10_000;
    assert!(added > 100, "{added}");
    // It lies in the selection: in the z = 0 plane, facing along Z, and
    // covering the selected patch.
    let layer = &d.layers()[1];
    let normal = layer.transform.rotation * glam::Vec3::Y;
    assert!(normal.z.abs() > 0.999, "{normal}");
    let world =
        gw_core::layer::extract_world(d, &(10_000..d.splats().len() as u32).collect::<Vec<_>>());
    let (lo, hi) = gw_core::bounds::points_box(world.positions.iter().copied());
    assert!(lo.z.abs() < 1e-3 && hi.z.abs() < 1e-3, "{lo} {hi}");
    let tolerance = (max - min).max_element() * 0.05;
    assert!(
        lo.x > min.x - tolerance && hi.x < max.x + tolerance,
        "{lo} {hi} vs {min} {max}"
    );
    assert!(
        hi.x - lo.x > (max.x - min.x) * 0.9,
        "{lo} {hi} vs {min} {max}"
    );
    // Its texture comes from the gray grid.
    let color = gw_core::encoding::sh_dc_to_rgb(world.sh_dc[0]);
    assert!(
        (color - glam::Vec3::splat(0.5)).abs().max_element() < 0.05,
        "{color}"
    );
    assert_eq!(gpu_size(&harness).0, d.splats().len());
    shot(&mut harness, "40_plane");

    // With nothing selected, a box goes to the camera's target. (The
    // command opened again makes another rather than updating the plane.)
    harness
        .state_mut()
        .show_panel("gausswerk.primitives/primitives");
    settle_plugins(&mut harness);
    harness.get_by_label("Box").click();
    settle_plugins(&mut harness);
    harness.get_by_label("Create Box Enter").click();
    settle_plugins(&mut harness);
    let d = doc(&harness);
    assert_eq!(d.layers().len(), 3);
    let target = harness.state().camera.target;
    assert!(
        d.layers()[2]
            .transform
            .translation
            .abs_diff_eq(target, 1e-5)
    );
    shot(&mut harness, "41_box");

    // One undo step each.
    key(&mut harness, Key::Z, Modifiers::COMMAND);
    key(&mut harness, Key::Z, Modifiers::COMMAND);
    let d = doc(&harness);
    assert_eq!(d.splats().len(), 10_000);
    assert_eq!(d.layers().len(), 1);
    // The selection the plane was fitted to is back.
    assert_eq!(selected(&harness), half);

    // A mesh plane: a mesh layer of triangles, fitted to the selection too.
    // (The panel's buttons move as its options change: let it settle.)
    harness.get_by_label("Mesh").click();
    settle_plugins(&mut harness);
    harness.get_by_label("Plane").click();
    settle_plugins(&mut harness);
    harness.get_by_label("Create Plane Enter").click();
    settle_plugins(&mut harness);
    let d = doc(&harness);
    assert_eq!(d.layers().len(), 2);
    let scene = d.layers()[1].mesh_scene().expect("a mesh layer");
    assert_eq!(scene.stats().triangles, 2);
    assert_eq!(d.splats().len(), 10_000);
    let (lo, hi) = d.mesh_bounds(Some(1)).unwrap();
    assert!(lo.z.abs() < 1e-3 && hi.z.abs() < 1e-3, "{lo} {hi}");
    assert!(
        hi.x - lo.x > (max.x - min.x) * 0.9 && hi.x < max.x + tolerance,
        "{lo} {hi} vs {min} {max}"
    );
    shot(&mut harness, "42_mesh_plane");
}

#[test]
fn fill_holes_patches_the_selected_surface() {
    let mut harness = or_skip!(harness_with(holed_surface()));
    let before = doc(&harness).splats().len();
    let contact = gw_core::ContactShadowSettings {
        casts: false,
        ..Default::default()
    };
    let light = [
        LayerChange::Relit(false),
        LayerChange::CapturedLight(2.0),
        LayerChange::LightBaked(true),
        LayerChange::ContactShadows(contact),
    ];
    let change = |change| Edit::ChangeLayer { layer: 0, change };
    let light = Edit::Batch(light.into_iter().map(change).collect());
    make_edit(&mut harness, "Light", light);
    key(&mut harness, Key::A, Modifiers::COMMAND);
    harness.step();
    open_panel(&mut harness, "Fill Holes");
    shot(&mut harness, "50_hole");
    harness.get_by_label("Fill holes Enter").click();
    harness.step();
    harness.step();
    finish_job(&mut harness);
    harness.step();
    // How it went is in a toast; the panel's header says it's applied.
    assert_eq!(harness.query_all_by_label_contains("Filled").count(), 1);
    let applied = format!("{} Fill Holes", gw_plugin_api::icons::CHECK);
    assert!(harness.query_by_label(&applied).is_some());

    let d = doc(&harness);
    assert_eq!(d.layers().len(), 2);
    let (surface, patch) = (&d.layers()[0], &d.layers()[1]);
    assert_eq!(patch.name, "Fill");
    // The patch takes the light as the surface does.
    assert_eq!(
        (patch.relit, patch.captured_light, patch.light_baked),
        (surface.relit, surface.captured_light, surface.light_baked)
    );
    assert_eq!(patch.contact_shadows, surface.contact_shadows);
    assert_eq!(surface.contact_shadows, contact);
    let added: Vec<u32> = (before as u32..d.splats().len() as u32).collect();
    assert!(added.len() > 50, "{}", added.len());
    // Everything new is in the hole, on the surface, in the surface's color.
    let world = gw_core::layer::extract_world(d, &added);
    for (p, dc) in world.positions.iter().zip(&world.sh_dc) {
        assert!(
            p[0].abs() < 0.35 && p[1].abs() < 0.35 && p[2].abs() < 1e-3,
            "{p:?}"
        );
        let c = gw_core::encoding::sh_dc_to_rgb(*dc);
        assert!(
            (c - glam::Vec3::new(0.7, 0.5, 0.3)).abs().max_element() < 0.1,
            "{c}"
        );
    }
    // The surface is deselected, as the patch's layer is the active one.
    assert_eq!((selected(&harness), d.active_layer()), (0, 1));
    assert_eq!(gpu_size(&harness).0, d.splats().len());
    shot(&mut harness, "51_filled");

    // Undone, it's selected again for another try.
    key(&mut harness, Key::Z, Modifiers::COMMAND);
    assert_eq!(doc(&harness).splats().len(), before);
    assert_eq!(
        (selected(&harness), doc(&harness).active_layer()),
        (before, 0)
    );
}

/// A job that's done but left something out says so in a warning beside
/// what it made, which has its Undo.
#[test]
fn a_jobs_warning_is_a_toast_of_its_own() {
    let mut harness = or_skip!(harness());
    let work = |_: &gw_plugin_api::Progress| {
        let all = Edit::Select {
            splats: Splats::All,
            mode: SelectionMode::Set,
        };
        Ok(JobOutput {
            message: "Done!".into(),
            warning: Some(gw_plugin_api::Message::new("2 files didn't read.").with_details("a, b")),
            ..JobOutput::edit("Select All", all)
        })
    };
    let actions = &mut harness.state_mut().frame_actions;
    actions.push(ToolAction::RunJob(Job {
        name: "Test Job".into(),
        handle: JobHandle::default(),
        work: Box::new(work),
    }));
    harness.step();
    finish_job(&mut harness);
    harness.run_steps(2);
    let toasts = &harness.state().toasts;
    assert_eq!(toasts.texts(), ["Done!", "2 files didn't read."]);
    let [(gw_plugin_api::Notice::Warning, kept)] = toasts.messages() else {
        panic!("one warning kept, not {:?}", toasts.messages());
    };
    assert_eq!(kept.details.as_deref(), Some("a, b"));
    harness.get_by_label("Details");
    let undo = harness.query_all_by_label("Undo").count();
    assert!(undo >= 1, "the edit's Undo");
}

#[test]
fn background_jobs_block_edits_and_can_be_cancelled() {
    let mut harness = or_skip!(harness());
    let gate = std::sync::Arc::new(std::sync::Barrier::new(2));
    let run = |harness: &mut Harness<'_, GausswerkApp>,
               gate: std::sync::Arc<std::sync::Barrier>| {
        let handle = JobHandle::default();
        let work = move |progress: &gw_plugin_api::Progress| {
            let _ = progress.set(0.5);
            // Wait until the test has looked at the running job.
            gate.wait();
            progress.check()?;
            let all = Edit::Select {
                splats: Splats::All,
                mode: SelectionMode::Set,
            };
            Ok(JobOutput {
                message: "Done!".into(),
                ..JobOutput::edit("Select All", all)
            })
        };
        harness
            .state_mut()
            .frame_actions
            .push(ToolAction::RunJob(Job {
                name: "Test Job".into(),
                handle: handle.clone(),
                work: Box::new(work),
            }));
        // Started at the end of this frame, shown in the next.
        harness.step();
        harness.step();
        handle
    };
    // While it runs, edits wait and the top bar shows it.
    let handle = run(&mut harness, gate.clone());
    assert!(handle.is_running());
    harness.get_by_label("Test Job…");
    key(&mut harness, Key::A, Modifiers::COMMAND);
    assert_eq!(selected(&harness), 0);
    // A second job is refused.
    let second = run(
        &mut harness,
        std::sync::Arc::new(std::sync::Barrier::new(1)),
    );
    assert!(matches!(second.outcome(), Some(JobOutcome::Failed(_))));
    gate.wait();
    finish_job(&mut harness);
    assert_eq!(handle.outcome(), Some(JobOutcome::Done("Done!".into())));
    assert_eq!(selected(&harness), doc(&harness).splats().len());
    assert_eq!(harness.state().toasts.status, "Done!");
    // And as a toast.
    harness.step();
    harness.get_by_label("Done!");

    // Cancelled: no edit.
    harness.state_mut().undo_document();
    let handle = run(&mut harness, gate.clone());
    harness.get_by_label("Cancel").click();
    harness.step();
    gate.wait();
    finish_job(&mut harness);
    assert_eq!(handle.outcome(), Some(JobOutcome::Cancelled));
    assert_eq!(selected(&harness), 0);
    assert_eq!(
        harness.state().toasts.texts(),
        ["Done!", "Test Job cancelled."]
    );
    shot(&mut harness, "toasts");
    // Each can be dismissed (nothing is selected, so these are the only ✕);
    // the oldest is on top.
    harness
        .get_all_by_label(icons::X)
        .min_by(|a, b| a.rect().top().total_cmp(&b.rect().top()))
        .unwrap()
        .click();
    harness.run_steps(2);
    assert_eq!(harness.state().toasts.texts(), ["Test Job cancelled."]);
}

/// With nothing selected, Decimate works on the active layer, which its
/// result line names; with the Scene active it waits for a layer.
#[test]
fn decimate_works_on_the_active_layer() {
    let mut harness = or_skip!(harness_with(splat_sphere(0.8, 2_000)));
    let mut far = SplatCloud::with_capacity(4, 0);
    for k in 0..4 {
        far.positions.push([5.0 + k as f32 * 0.1, 5.0, 5.0]);
        far.scales.push([0.05f32.ln(); 3]);
        far.rotations.push([1.0, 0.0, 0.0, 0.0]);
        far.opacities.push(6.0);
        far.sh_dc.push([0.0; 3]);
    }
    let add = Edit::AddLayer {
        name: "Far".into(),
        content: NewLayer::Splats(far),
        settings: Vec::new(),
        select: false,
    };
    make_edit(&mut harness, "Add", add);
    harness.state_mut().set_active_layer(0);
    open_panel(&mut harness, "Decimate");
    let count = gw_plugin_kit::widgets::format_count;
    harness.get_by_label_contains(&format!(": {} splats → {}", count(2_000), count(1_000)));
    harness.state_mut().set_active_layer(1);
    harness.run_steps(2);
    harness.get_by_label("“Far”: 4 splats → 2");
    harness
        .state_mut()
        .frame_actions
        .push(ToolAction::SetActiveObject(ActiveObject::Scene));
    harness.run_steps(2);
    let button = harness.get_by_role_and_label(egui::accesskit::Role::Button, "Decimate Enter");
    use egui_kittest::kittest::NodeT as _;
    assert!(button.accesskit_node().is_disabled());
}

#[test]
fn decimate_panel_merges_splats_and_undo_restores_them() {
    let mut harness = or_skip!(harness_with(splat_sphere(0.8, 20_000)));
    open_panel(&mut harness, "Decimate");
    shot(&mut harness, "decimate_panel");
    let center = screen_pos(&harness, glam::Vec3::ZERO);
    harness
        .get_by_role_and_label(egui::accesskit::Role::Button, "Decimate Enter")
        .click();
    harness.step();
    harness.step();
    // Its settings can't change the run: disabled while it goes on.
    assert!(harness.state().jobs.running().is_some());
    let sliders = egui_kittest::kittest::By::new().role(egui::accesskit::Role::Slider);
    let sliders: Vec<_> = harness.query_all(sliders).collect();
    assert!(!sliders.is_empty());
    assert!(sliders.iter().all(|s| {
        use egui_kittest::kittest::NodeT as _;
        s.accesskit_node().is_disabled()
    }));
    // Its progress shows once: in the panel's header, where it was
    // started, not the top bar.
    let bars = egui_kittest::kittest::By::new().role(egui::accesskit::Role::ProgressIndicator);
    let bars: Vec<_> = harness.query_all(bars).map(|bar| bar.rect()).collect();
    let panel = harness.state().viewport.command_panel().expect("the panel");
    assert_eq!(bars.len(), 1);
    assert!(panel.contains_rect(bars[0]), "{bars:?} {panel:?}");
    shot(&mut harness, "decimate_running");
    // The header, by its icon and title (the instructions name the job too).
    let icon = harness
        .state_mut()
        .registry
        .panels_mut()
        .iter()
        .find(|p| p.about().name == "Decimate")
        .map(|p| p.about().icon.to_owned())
        .expect("the Decimate panel");
    let header_label = format!("{icon} Decimate");
    // Folded, its header keeps the progress and takes the footer's Cancel,
    // which says what Escape does.
    harness.get_by_label(&header_label).click();
    harness.step();
    let header = harness.get_by_label(&header_label).rect();
    let bars = egui_kittest::kittest::By::new().role(egui::accesskit::Role::ProgressIndicator);
    let bars: Vec<_> = harness.query_all(bars).map(|bar| bar.rect()).collect();
    assert_eq!(bars.len(), 1);
    assert!(header.contains_rect(bars[0]), "{bars:?} {header:?}");
    let cancel = harness.get_by_label("Cancel Esc").rect();
    assert!(header.contains_rect(cancel), "{cancel:?} {header:?}");
    shot(&mut harness, "decimate_running_folded");
    finish_job(&mut harness);
    harness.step();
    let status = harness.state().toasts.status.clone();
    eprintln!("{status}");
    assert!(status.starts_with("Merged"), "{status}");
    // Refined by default, closer to the splats before merging after than
    // before: "Refined: a → b dB on views it wasn't trained on."
    let psnr: Vec<f64> = status
        .split_once("Refined: ")
        .map(|(_, r)| r.split(" dB").next().unwrap_or(""))
        .unwrap_or_else(|| panic!("not refined: {status}"))
        .split(" → ")
        .map(|v| v.parse().expect("a PSNR"))
        .collect();
    assert!(psnr[1] > psnr[0] + 1.0, "{status}");
    // Half the splats by default (fewer if training turned some
    // see-through), and the sphere still covers the middle.
    let live = doc(&harness).live_count();
    assert!((9_900..=10_000).contains(&live), "{live}");
    shot(&mut harness, "70_decimated_sphere");
    assert!(is_red(pixel_at(&mut harness, center)));

    harness.state_mut().undo_document();
    harness.step();
    assert_eq!(doc(&harness).live_count(), 20_000);
}

/// Decimates a real splat scene and compares views before and after:
/// `GAUSSWERK_TEST_SPLATS=scene.spz cargo test --release -p gausswerk -- --ignored real_splats_decimate --nocapture`.
/// Optional: `GAUSSWERK_TEST_SHARE` (0.1), `GAUSSWERK_TEST_COLOR` (color detail, 2),
/// `GAUSSWERK_TEST_ZOOM` (camera distance factor, 1), `GAUSSWERK_TEST_TARGET`
/// (`x,y,z`, the point the views orbit), `GAUSSWERK_TEST_PITCH` (radians, 0),
/// `GAUSSWERK_TEST_YAWS` (`a,b,..` in radians: the views, `0,1.6,3.14` by default),
/// `GAUSSWERK_TEST_SHOTS=<dir>` saves the views, `GAUSSWERK_TEST_REFINE=1`
/// decimates through the panel, refining (its default), rather than merging
/// alone.
///
/// PSNR is over the pixels either image shows splats in, so empty background
/// doesn't count.
#[test]
#[ignore = "needs GAUSSWERK_TEST_SPLATS"]
fn real_splats_decimate() {
    let path = scene_var!("GAUSSWERK_TEST_SPLATS");
    let list = |name: &str| -> Option<Vec<f32>> {
        let v = std::env::var(name).ok()?;
        Some(
            v.split(',')
                .map(|x| x.trim().parse().expect(name))
                .collect(),
        )
    };
    let imported = gw_io::read_any(&path, &std::fs::read(&path).unwrap()).unwrap();
    // The background (a gradient), from a view of nothing.
    let background = {
        let mut empty = or_skip!(harness_with(SplatCloud::default()));
        empty.render().expect("render")
    };
    let mut harness = or_skip!(harness_with(imported.cloud));
    let camera = &mut harness.state_mut().camera;
    camera.distance *= scene_number("GAUSSWERK_TEST_ZOOM", 1.0);
    camera.pitch = scene_number("GAUSSWERK_TEST_PITCH", 0.0);
    if let Some(t) = list("GAUSSWERK_TEST_TARGET") {
        camera.target = glam::Vec3::new(t[0], t[1], t[2]);
    }
    eprintln!("target {}, distance {}", camera.target, camera.distance);
    let views = list("GAUSSWERK_TEST_YAWS").unwrap_or(vec![0.0, 1.6, std::f32::consts::PI]);
    let shoot = |harness: &mut Harness<'_, GausswerkApp>, what: &str| {
        let mut images = Vec::new();
        for (k, yaw) in views.iter().enumerate() {
            harness.state_mut().camera.yaw = *yaw;
            harness.step();
            shot(harness, &format!("decimate_{k}_{what}"));
            images.push(harness.render().expect("render"));
        }
        images
    };
    let before = shoot(&mut harness, "before");

    let share = scene_number("GAUSSWERK_TEST_SHARE", 0.1);
    let settings = gw_op_decimate::DecimateSettings {
        budget: gw_op_decimate::Budget::Share(share),
        color_detail: scene_number("GAUSSWERK_TEST_COLOR", 2.0),
    };
    let t = std::time::Instant::now();
    if std::env::var("GAUSSWERK_TEST_REFINE").is_ok_and(|v| v == "1") {
        open_panel(&mut harness, "Decimate");
        set_drag_value(&mut harness, 50.0, share * 100.0);
        set_drag_value(&mut harness, 2.0, settings.color_detail);
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "Decimate Enter")
            .click();
        harness.run_steps(2);
        // Without a bound: a real scene's refine is long.
        while harness.state().jobs.running().is_some() {
            harness.step();
        }
        harness.step();
        eprintln!("{:.2?}: {}", t.elapsed(), harness.state().toasts.status);
        close_command(&mut harness, "gausswerk.decimate/decimate");
        // The job's notice lies over the viewport the views are measured in.
        let notices: Vec<String> = harness
            .state()
            .toasts
            .texts()
            .into_iter()
            .map(String::from)
            .collect();
        for notice in notices {
            harness.state_mut().toasts.dismiss(&notice);
        }
        harness.step();
    } else {
        let source = gw_op_decimate::DecimateSource::gather(doc(&harness)).unwrap();
        let command = source.decimate(&settings, &Default::default()).unwrap();
        eprintln!(
            "{:.2?}: {} → {} splats",
            t.elapsed(),
            command.decimated(),
            command.kept()
        );
        let named = gw_core::Named::new("Decimate", command.edit(), doc(&harness));
        assert!(harness.state_mut().apply_edit(named));
    }
    let after = shoot(&mut harness, "after");

    // PSNR over the viewport's scene pixels, per view and over all.
    let view = harness.state().viewport.rect * harness.ctx.pixels_per_point();
    let empty = |p: [u8; 4], x, y| {
        let b = background.get_pixel(x, y).0;
        (0..3).all(|c| p[c].abs_diff(b[c]) <= 2)
    };
    let psnr = |sum: f64, n: usize| 10.0 * (255.0f64.powi(2) / (sum / n as f64)).log10();
    let (mut total, mut count) = (0.0f64, 0usize);
    for (k, (a, b)) in before.iter().zip(&after).enumerate() {
        let (mut sum, mut n) = (0.0f64, 0usize);
        for (x, y, p) in a.enumerate_pixels() {
            let q = b.get_pixel(x, y);
            if !view.contains(pos2(x as f32 + 0.5, y as f32 + 0.5))
                || empty(p.0, x, y) && empty(q.0, x, y)
            {
                continue;
            }
            for c in 0..3 {
                let d = f64::from(p.0[c]) - f64::from(q.0[c]);
                sum += d * d;
            }
            n += 3;
        }
        eprintln!("view {k}: {:.2} dB over {} pixels", psnr(sum, n), n / 3);
        total += sum;
        count += n;
    }
    eprintln!("all views: {:.2} dB", psnr(total, count));
}

/// Display color (view-independent) of the grid splat nearest (x, y).
fn grid_color(harness: &Harness<'_, GausswerkApp>, x: f32, y: f32) -> glam::Vec3 {
    let index = |v: f32| ((v + 1.0) * 0.5 * 99.0).round() as usize;
    let i = index(y) * 100 + index(x);
    gw_core::encoding::sh_dc_to_rgb(doc(harness).splats().sh_dc[i])
}

/// Viewport pixels that differ by more than a few levels between `a` and
/// `b`, two renders of `harness`.
fn differing_pixels(
    harness: &Harness<'_, GausswerkApp>,
    a: &image::RgbaImage,
    b: &image::RgbaImage,
) -> usize {
    let in_view = view_pixel(harness);
    (a.enumerate_pixels().zip(b.pixels()))
        .filter(|&((x, y, p), q)| {
            in_view(x, y) && p.0.iter().zip(q.0).any(|(&u, v)| u.abs_diff(v) > 3)
        })
        .count()
}

/// Viewport pixels clearly greener than they are red.
fn green_pixels(harness: &mut Harness<'_, GausswerkApp>) -> usize {
    let image = harness.render().expect("render");
    let in_view = view_pixel(harness);
    image
        .enumerate_pixels()
        .filter(|&(x, y, p)| in_view(x, y) && i32::from(p.0[1]) > i32::from(p.0[0]) + 15)
        .count()
}

#[test]
fn paint_brush_recolors_previews_and_picks_up_colors() {
    let mut harness = or_skip!(harness());
    let gray = glam::Vec3::splat(0.5);
    let paint = gw_core::paint::Paint::default();
    harness.get_by_label("Paint (P)").click();
    harness.step();
    assert_eq!(green_pixels(&mut harness), 0);

    // While the stroke is drawn, the hit splats are shown painted; the
    // document changes when it ends.
    let a = screen_pos(&harness, glam::Vec3::new(-0.6, 0.0, 0.0));
    let b = screen_pos(&harness, glam::Vec3::new(0.6, 0.0, 0.0));
    let expected = gray.lerp(paint.color, paint.strength);
    press_and_move(&mut harness, a, b);
    for _ in 0..4 {
        harness.step();
    }
    assert!(green_pixels(&mut harness) > 100);
    assert_eq!(grid_color(&harness, 0.0, 0.0), gray, "not painted yet");
    let previewed = harness.render().expect("render");
    release(&mut harness, b);
    settle(&mut harness);
    shot(&mut harness, "paint_1_stroke");
    assert_eq!(harness.state().session.history().undo_name(), Some("Paint"));
    // The preview showed what the stroke made, its soft edge included.
    let painted = harness.render().expect("render");
    let off = differing_pixels(&harness, &previewed, &painted);
    assert!(off < 50, "{off} pixels differ");

    // On the stroke: at full brush weight; far off it: untouched.
    let center = grid_color(&harness, 0.0, 0.0);
    assert!(center.abs_diff_eq(expected, 1e-3), "{center}");
    assert_eq!(grid_color(&harness, 0.0, 0.8), gray);
    assert_eq!(grid_color(&harness, 0.9, 0.0), gray);
    // The soft edge: some splats painted part way.
    let column: Vec<f32> = (0..20)
        .map(|k| grid_color(&harness, 0.0, k as f32 * 0.01).x)
        .collect();
    assert!(
        column.iter().any(|&r| r > expected.x + 0.01 && r < 0.49),
        "{column:?}"
    );
    assert!(green_pixels(&mut harness) > 100);

    // With a selection, only selected splats get paint. (The box takes the
    // half with x > 0: the camera looks at the grid from behind.)
    rail_pick(&mut harness, "Box Select (Q)");
    harness.step();
    let view = harness.state().viewport.rect;
    drag(
        &mut harness,
        pos2(view.left() + 5.0, view.top() + 5.0),
        pos2(view.center().x, view.bottom() - 5.0),
    );
    assert!(selected(&harness) > 1000);
    harness.get_by_label("Paint (P)").click();
    harness.step();
    let painted = grid_color(&harness, 0.3, 0.0);
    let unselected = grid_color(&harness, -0.3, 0.0);
    drag(&mut harness, a, b);
    assert!(
        grid_color(&harness, 0.3, 0.0).abs_diff_eq(painted.lerp(paint.color, paint.strength), 1e-3)
    );
    assert_eq!(grid_color(&harness, -0.3, 0.0), unselected);
    key(&mut harness, Key::Z, Modifiers::COMMAND);
    key(&mut harness, Key::Z, Modifiers::COMMAND);
    assert_eq!(selected(&harness), 0);

    // Ctrl + click picks up the gray far from the stroke; painting with it
    // takes the stroke back toward gray.
    set_modifiers(&mut harness, Modifiers::COMMAND);
    let far = screen_pos(&harness, glam::Vec3::new(0.0, 0.8, 0.0));
    click_and_pick(&mut harness, far, Modifiers::COMMAND);
    set_modifiers(&mut harness, Modifiers::NONE);
    assert_eq!(
        grid_color(&harness, 0.0, 0.8),
        gray,
        "picking up paints nothing"
    );
    drag(&mut harness, a, b);
    let center = grid_color(&harness, 0.0, 0.0);
    let regrayed = expected.lerp(gray, paint.strength);
    assert!(center.abs_diff_eq(regrayed, 1e-3), "{center}");

    // Undo takes both strokes back exactly, a step each.
    key(&mut harness, Key::Z, Modifiers::COMMAND);
    key(&mut harness, Key::Z, Modifiers::COMMAND);
    assert!(
        doc(&harness)
            .splats()
            .sh_dc
            .iter()
            .all(|&dc| dc == [0.0; 3])
    );
}

#[test]
fn paint_changes_the_active_layer_only() {
    let mut harness = or_skip!(harness());
    make_edit(&mut harness, "Duplicate", Edit::DuplicateLayer { layer: 0 });
    harness.state_mut().set_active_layer(0);
    harness.run_steps(2);
    harness.get_by_label("Paint (P)").click();
    harness.step();
    let painted_in = |harness: &Harness<'_, GausswerkApp>, layer: usize| {
        let doc = doc(harness);
        let dc = &doc.splats().sh_dc;
        dc.iter()
            .zip(doc.layer_of())
            .filter(|&(dc, &l)| usize::from(l) == layer && *dc != [0.0; 3])
            .count()
    };
    // The copy lies on the original: a stroke over both paints the active one.
    let a = screen_pos(&harness, glam::Vec3::new(-0.6, 0.0, 0.0));
    let b = screen_pos(&harness, glam::Vec3::new(0.6, 0.0, 0.0));
    drag(&mut harness, a, b);
    assert!(painted_in(&harness, 0) > 100);
    assert_eq!(painted_in(&harness, 1), 0);

    harness.state_mut().set_active_layer(1);
    harness.run_steps(2);
    drag(&mut harness, a, b);
    assert!(painted_in(&harness, 1) > 100);
}

#[test]
fn paint_blend_smooths_an_edge_and_previews_what_it_makes() {
    let mut harness = or_skip!(harness());
    let gray = glam::Vec3::splat(0.5);
    harness.get_by_label("Paint (P)").click();
    harness.step();
    // A green stripe along the x axis, with a soft edge.
    let at = |harness: &Harness<'_, GausswerkApp>, x: f32, y: f32| {
        screen_pos(harness, glam::Vec3::new(x, y, 0.0))
    };
    let (a, b) = (at(&harness, -0.6, 0.0), at(&harness, 0.6, 0.0));
    drag(&mut harness, a, b);
    let stripe = grid_color(&harness, 0.0, 0.0);
    assert_ne!(stripe, gray);
    let before = doc(&harness).splats().sh_dc.clone();

    // Blend along its edge: the preview shows the blend as it goes.
    harness.get_by_label("Blend").click();
    harness.step();
    let (a, b) = (at(&harness, -0.4, 0.12), at(&harness, 0.4, 0.12));
    press_and_move(&mut harness, a, b);
    for _ in 0..6 {
        harness.step();
    }
    assert_eq!(doc(&harness).splats().sh_dc, before, "not blended yet");
    let previewed = harness.render().expect("render");
    release(&mut harness, b);
    settle(&mut harness);
    shot(&mut harness, "paint_blend");
    assert_eq!(harness.state().session.history().undo_name(), Some("Blend"));
    let blended = harness.render().expect("render");
    let off = differing_pixels(&harness, &previewed, &blended);
    assert!(off < 50, "{off} pixels differ");

    // The edge's splats took colors from either side, and no others: each
    // stays between the stripe's color and the gray.
    let after = &doc(&harness).splats().sh_dc;
    let rgb = |dc: [f32; 3]| gw_core::encoding::sh_dc_to_rgb(dc);
    let (lo, hi) = (stripe.min(gray) - 1e-3, stripe.max(gray) + 1e-3);
    let changed: Vec<usize> = (0..after.len())
        .filter(|&i| after[i] != before[i])
        .collect();
    assert!(changed.len() > 50, "{} changed", changed.len());
    for &i in &changed {
        let c = rgb(after[i]);
        assert!(c.cmpge(lo).all() && c.cmple(hi).all(), "{c}");
    }
    // Far from the stroke, as it was.
    assert_eq!(grid_color(&harness, 0.0, 0.8), gray);
    assert_eq!(grid_color(&harness, 0.0, 0.0), stripe);
    key(&mut harness, Key::Z, Modifiers::COMMAND);
    assert_eq!(doc(&harness).splats().sh_dc, before);
}

/// Stamp copies only what the view shows: a stroke that would start copying
/// from outside it is refused, with why.
#[test]
fn paint_stamp_refuses_a_source_outside_the_view() {
    let mut harness = or_skip!(harness());
    harness.get_by_label("Paint (P)").click();
    harness.step();
    harness.get_by_label("Stamp").click();
    harness.step();
    let source = screen_pos(&harness, glam::Vec3::new(-0.6, 0.0, 0.0));
    set_modifiers(&mut harness, Modifiers::COMMAND);
    click_and_pick(&mut harness, source, Modifiers::COMMAND);
    set_modifiers(&mut harness, Modifiers::NONE);

    // Closer in on the far side: the source is off the view, in front.
    let camera = &mut harness.state_mut().camera;
    camera.target = glam::Vec3::new(0.6, 0.0, 0.0);
    camera.distance *= 0.4;
    harness.step();
    let rect = harness.state().viewport.rect;
    let source = screen_pos(&harness, glam::Vec3::new(-0.6, 0.0, 0.0));
    assert!(!rect.contains(source), "{source:?} in {rect:?}");
    let before = doc(&harness).splats().sh_dc.clone();
    let (a, b) = (
        screen_pos(&harness, glam::Vec3::new(0.55, 0.0, 0.0)),
        screen_pos(&harness, glam::Vec3::new(0.65, 0.0, 0.0)),
    );
    drag(&mut harness, a, b);
    settle(&mut harness);
    assert_eq!(doc(&harness).splats().sh_dc, before);
    assert_eq!(
        harness.state().toasts.status,
        "Where Stamp would copy from is outside the view"
    );
}

/// A Stamp stroke whose source leaves the view while it's dragged says so
/// as it leaves.
#[test]
fn paint_stamp_says_when_its_source_leaves_the_view() {
    let mut harness = or_skip!(harness());
    harness.get_by_label("Paint (P)").click();
    harness.step();
    harness.get_by_label("Stamp").click();
    harness.step();
    let at = |harness: &Harness<'_, GausswerkApp>, x: f32| {
        screen_pos(harness, glam::Vec3::new(x, 0.0, 0.0))
    };
    let source = at(&harness, 0.0);
    set_modifiers(&mut harness, Modifiers::COMMAND);
    click_and_pick(&mut harness, source, Modifiers::COMMAND);
    set_modifiers(&mut harness, Modifiers::NONE);

    // From 0.6, copying from 0.0; dragged to the view's edge on the
    // source's side, where what it copies is past the edge.
    let rect = harness.state().viewport.rect;
    let a = at(&harness, 0.6);
    let offset = source - a;
    let b = rect.shrink(8.0).clamp(source + offset * 100.0);
    assert!(!rect.contains(b + offset), "{b:?} + {offset:?} in {rect:?}");
    press_and_move(&mut harness, a, b);
    harness.step();
    assert_eq!(
        harness.state().toasts.status,
        "Stamp's source left the view: nothing is copied there."
    );
    // An arrow at the view's edge, white, points toward it.
    let tip = rect.shrink(14.0).clamp(b + offset);
    let inside = tip - (b + offset - tip).normalized() * 2.0;
    let white = |p: [u8; 4]| p[..3].iter().all(|&c| c > 230);
    let p = pixel_at(&mut harness, inside);
    assert!(white(p), "{p:?}");
    // (And not the view's own color there.)
    let side = (b + offset - tip).normalized().rot90() * 20.0;
    let p = pixel_at(&mut harness, inside + side);
    assert!(!white(p), "{p:?}");
    release(&mut harness, b);
    settle(&mut harness);
}

/// Paint starts at the surface seen, and keeps a depth limit apart from the
/// selection tools', which start through the whole depth.
#[test]
fn paint_stays_on_the_surface_unless_told_otherwise() {
    let mut harness = or_skip!(harness_with(two_grids()));
    let depth = |h: &Harness<'_, GausswerkApp>| h.state().session.shared.selection_settings.depth;
    // The depths of the splats a stroke across the grids paints.
    let stroke = |harness: &mut Harness<'_, GausswerkApp>| {
        let before = doc(harness).splats().sh_dc.clone();
        let a = screen_pos(harness, glam::Vec3::new(-0.5, 0.1, 0.0));
        let b = screen_pos(harness, glam::Vec3::new(0.5, 0.1, 0.0));
        drag(harness, a, b);
        settle(harness);
        let splats = doc(harness).splats();
        let mut painted: Vec<f32> = (0..before.len())
            .filter(|&i| splats.sh_dc[i] != before[i])
            .map(|i| splats.positions[i][2])
            .collect();
        painted.sort_by(f32::total_cmp);
        painted.dedup();
        painted
    };
    rail_pick(&mut harness, "Brush Select (Q)");
    harness.step();
    assert_eq!(depth(&harness), DepthLimit::Off);
    harness.get_by_label("Paint (P)").click();
    harness.step();
    assert_eq!(depth(&harness), DepthLimit::SURFACE);
    // The camera looks at the grids from +Z or -Z: the front one is nearer.
    let eye_z = harness.state().camera.view_matrix().inverse().w_axis.z;
    let front = if eye_z > 0.0 { 0.0 } else { -0.3 };
    assert_eq!(stroke(&mut harness), [front]);
    key(&mut harness, Key::Z, Modifiers::COMMAND);

    scroll_into_view(&mut harness, |h| h.get_by_label("Off"));
    harness.get_by_label("Off").click();
    harness.step();
    assert_eq!(stroke(&mut harness), [-0.3, 0.0]);

    // Each kind of tool finds its own again.
    rail_pick(&mut harness, "Brush Select (Q)");
    harness.step();
    harness.state_mut().session.shared.selection_settings.depth = DepthLimit::SURFACE;
    harness.get_by_label("Paint (P)").click();
    harness.step();
    assert_eq!(depth(&harness), DepthLimit::Off);
    rail_pick(&mut harness, "Brush Select (Q)");
    harness.step();
    assert_eq!(depth(&harness), DepthLimit::SURFACE);
}

/// Blend looks at the surface, as Stamp does: with the depth limit off, the
/// grid behind the one in front keeps its colors.
#[test]
fn paint_blend_leaves_what_is_behind_the_surface_alone() {
    let mut cloud = two_grids();
    // Stripes, a splat wide, for the blend to smooth.
    for (k, dc) in cloud.sh_dc.iter_mut().enumerate() {
        *dc = if k % 2 == 0 { [1.0; 3] } else { [-1.0; 3] };
    }
    let mut harness = or_skip!(harness_with(cloud));
    harness.get_by_label("Paint (P)").click();
    harness.step();
    harness.get_by_label("Blend").click();
    harness.step();
    harness.state_mut().session.shared.selection_settings.depth = DepthLimit::Off;
    let before = doc(&harness).splats().sh_dc.clone();
    let a = screen_pos(&harness, glam::Vec3::new(-0.5, 0.1, 0.0));
    let b = screen_pos(&harness, glam::Vec3::new(0.5, 0.1, 0.0));
    press_and_move(&mut harness, a, b);
    for _ in 0..6 {
        harness.step();
    }
    release(&mut harness, b);
    settle(&mut harness);

    let d = doc(&harness);
    let changed: Vec<f32> = (0..before.len())
        .filter(|&i| d.splats().sh_dc[i] != before[i])
        .map(|i| d.splats().positions[i][2])
        .collect();
    assert!(changed.len() > 50, "{} changed", changed.len());
    // The camera looks at the grids from +Z or -Z: the front one is nearer.
    let eye_z = harness.state().camera.view_matrix().inverse().w_axis.z;
    let front = if eye_z > 0.0 { 0.0 } else { -0.3 };
    assert!(changed.iter().all(|&z| z == front), "{changed:?}");
}

#[test]
fn paint_stamp_copies_from_its_source_and_previews_what_it_makes() {
    let mut harness = or_skip!(harness());
    let gray = glam::Vec3::splat(0.5);
    harness.get_by_label("Paint (P)").click();
    harness.step();
    let at = |harness: &Harness<'_, GausswerkApp>, x: f32, y: f32| {
        screen_pos(harness, glam::Vec3::new(x, y, 0.0))
    };
    // A green stripe along the x axis, from -0.6 to 0.6.
    let (a, b) = (at(&harness, -0.6, 0.0), at(&harness, 0.6, 0.0));
    drag(&mut harness, a, b);
    let stripe = grid_color(&harness, 0.0, 0.0);
    assert_ne!(stripe, gray);
    harness.get_by_label("Stamp").click();
    harness.step();

    // Without a source, a stroke stamps nothing.
    let before = doc(&harness).splats().sh_dc.clone();
    let (a, b) = (at(&harness, -0.3, 0.6), at(&harness, 0.3, 0.6));
    drag(&mut harness, a, b);
    settle(&mut harness);
    assert_eq!(doc(&harness).splats().sh_dc, before);

    // Ctrl + click sets it on the stripe; a stroke above the stripe then
    // copies it, as the preview showed.
    let source = at(&harness, -0.3, 0.0);
    set_modifiers(&mut harness, Modifiers::COMMAND);
    click_and_pick(&mut harness, source, Modifiers::COMMAND);
    set_modifiers(&mut harness, Modifiers::NONE);
    assert_eq!(doc(&harness).splats().sh_dc, before);
    let unstamped = harness.render().expect("render");
    press_and_move(&mut harness, a, b);
    for _ in 0..6 {
        harness.step();
    }
    assert_eq!(doc(&harness).splats().sh_dc, before, "not stamped yet");
    let previewed = harness.render().expect("render");
    release(&mut harness, b);
    settle(&mut harness);
    shot(&mut harness, "paint_stamp");
    assert_eq!(harness.state().session.history().undo_name(), Some("Stamp"));
    let mut stamped = harness.render().expect("render");
    assert!(differing_pixels(&harness, &unstamped, &stamped) > 1000);
    // The crosshair moves from what the stroke copied last to the source,
    // both on the stripe: compare the stroke's side of the view.
    let ppp = harness.ctx.pixels_per_point();
    let (band, middle) = (a.y * ppp, (a.y + source.y) / 2.0 * ppp);
    for (x, y, p) in stamped.enumerate_pixels_mut() {
        if (y as f32 - middle) * (band - middle) < 0.0 {
            *p = *previewed.get_pixel(x, y);
        }
    }
    let off = differing_pixels(&harness, &previewed, &stamped);
    assert!(off < 50, "{off} pixels differ");
    let copied = grid_color(&harness, 0.0, 0.6);
    assert!(copied.abs_diff_eq(stripe, 0.05), "{copied} vs {stripe}");
    assert_eq!(grid_color(&harness, 0.0, -0.6), gray);
    assert_eq!(grid_color(&harness, 0.9, 0.6), gray);

    // Aligned, the next stroke copies from as far off as the first: past
    // the stripe's end, gray. Not aligned, from the source: the stripe.
    let (a, b) = (at(&harness, 0.75, 0.6), at(&harness, 0.95, 0.6));
    drag(&mut harness, a, b);
    settle(&mut harness);
    assert_eq!(grid_color(&harness, 0.85, 0.6), gray);
    scroll_into_view(&mut harness, |h| h.get_by_label("Aligned"));
    harness.get_by_label("Aligned").click();
    harness.step();
    let (a, b) = (at(&harness, 0.75, -0.6), at(&harness, 0.95, -0.6));
    drag(&mut harness, a, b);
    settle(&mut harness);
    let copied = grid_color(&harness, 0.85, -0.6);
    assert!(copied.abs_diff_eq(stripe, 0.05), "{copied} vs {stripe}");
}

#[test]
fn paint_previews_what_it_makes_on_relit_splats_with_sh() {
    // The grid with a view-dependent color that varies along it, relit by
    // a sun: the preview has to paint the base color the light falls on.
    let mut cloud = grid_cloud();
    cloud.set_sh_rest_count(9);
    for i in 0..cloud.len() {
        let t = (i % 7) as f32 / 7.0;
        let row = [0.3 * t, -0.2, 0.1, 0.0, 0.2 * t, -0.1, 0.15, 0.0, -0.2 * t];
        cloud.sh_rest.row_mut(i).copy_from_slice(&row);
    }
    let mut harness = or_skip!(harness_with(cloud));
    light(harness.state_mut(), |lighting| {
        lighting.relight = true;
        lighting.sun = true;
        lighting.sun_elevation = 30.0;
    });
    harness.get_by_label("Paint (P)").click();
    harness.step();
    // Paint is the mode the tool starts in.
    for (mode, y) in [("Paint", 0.0), ("Tint", 0.5), ("Blend", 0.25)] {
        if mode != "Paint" {
            harness.get_by_label(mode).click();
            harness.step();
        }
        let a = screen_pos(&harness, glam::Vec3::new(-0.6, y, 0.0));
        let b = screen_pos(&harness, glam::Vec3::new(0.6, y, 0.0));
        let before = harness.render().expect("render");
        press_and_move(&mut harness, a, b);
        for _ in 0..4 {
            harness.step();
        }
        let previewed = harness.render().expect("render");
        release(&mut harness, b);
        settle(&mut harness);
        let painted = harness.render().expect("render");
        let changed = differing_pixels(&harness, &before, &painted);
        assert!(changed > 1000, "{mode}: {changed} pixels painted");
        let off = differing_pixels(&harness, &previewed, &painted);
        assert!(off < 50, "{mode}: {off} pixels differ");
    }
}

/// Each brush shows its own options, and the ones they share stay in their place.
#[test]
fn paint_shows_the_options_of_the_brush_picked() {
    let mut harness = or_skip!(harness());
    harness.set_size(egui::vec2(1500.0, 800.0));
    harness.get_by_label("Paint (P)").click();
    harness.run_steps(3);
    let shows = |harness: &Harness<'_, GausswerkApp>, label| {
        let strength = harness.get_by_label("Strength").rect();
        let shown = harness.query_by_label(label).is_some();
        (shown, strength.min.x)
    };
    let (aligned, strength) = shows(&harness, "Aligned");
    assert!(!aligned);
    assert!(!shows(&harness, "Paint Selection").0, "nothing is selected");
    for (brush, aligned, whole_selection) in [
        ("Stamp", true, false),
        ("Blend", false, false),
        ("Tint", false, true),
    ] {
        harness.get_by_label(brush).click();
        key(&mut harness, Key::A, Modifiers::COMMAND);
        harness.run_steps(3);
        assert_eq!(shows(&harness, "Aligned"), (aligned, strength), "{brush}");
        let paints = shows(&harness, "Paint Selection");
        assert_eq!(paints, (whole_selection, strength), "{brush}");
        shot(
            &mut harness,
            &format!("paint_options_{}", brush.to_lowercase()),
        );
    }
}

#[test]
fn paint_brush_fades_and_escape_takes_a_stroke_back() {
    let mut harness = or_skip!(harness());
    let gray = glam::Vec3::splat(0.5);
    let paint = gw_core::paint::Paint::default();
    harness.get_by_label("Paint (P)").click();
    harness.step();
    let a = screen_pos(&harness, glam::Vec3::new(-0.6, 0.0, 0.0));
    let b = screen_pos(&harness, glam::Vec3::new(0.6, 0.0, 0.0));

    // Opacity alone, toward 0: a soft eraser. The preview fades the stroke.
    // Both are in the options bar's popup; the button opens and closes it.
    // The test window is narrow: the bar has to be scrolled to the button.
    // Scrolling is animated.
    scroll_into_view(&mut harness, |h| h.get_by_label("More options"));
    harness.get_by_label("More options").click();
    // A popup's first frame only sizes it.
    harness.step();
    harness.step();
    // Color can't be turned off before there's something else to paint.
    harness.get_by_label("Change color").click();
    harness.step();
    harness.get_by_label("Change opacity").click();
    harness.step();
    harness.get_by_label("Change color").click();
    harness.step();
    harness.get_by_label("More options").click();
    harness.step();
    let shown = lit_pixels(&mut harness);
    press_and_move(&mut harness, a, b);
    let fading = lit_pixels(&mut harness);
    assert!(fading < shown - 100, "{fading} of {shown}");
    let previewed = harness.render().expect("render");
    release(&mut harness, b);
    settle(&mut harness);
    shot(&mut harness, "paint_2_fade");
    let faded = harness.render().expect("render");
    let off = differing_pixels(&harness, &previewed, &faded);
    assert!(off < 50, "{off} pixels differ");
    assert_eq!(harness.state().session.history().undo_name(), Some("Fade"));
    let opacity = |harness: &Harness<'_, GausswerkApp>, x: f32, y: f32| {
        let index = |v: f32| ((v + 1.0) * 0.5 * 99.0).round() as usize;
        let o = doc(harness).splats().opacities[index(y) * 100 + index(x)];
        1.0 / (1.0 + (-o).exp())
    };
    let full = 1.0 / (1.0 + (-3.0f32).exp());
    assert!((opacity(&harness, 0.0, 0.0) - full * (1.0 - paint.strength)).abs() < 1e-4);
    assert_eq!(opacity(&harness, 0.0, 0.8), full);
    assert_eq!(grid_color(&harness, 0.0, 0.0), gray, "color untouched");
    assert!(lit_pixels(&mut harness) < shown - 100);
    key(&mut harness, Key::Z, Modifiers::COMMAND);
    assert!((opacity(&harness, 0.0, 0.0) - full).abs() < 1e-6);

    // Escape mid-stroke leaves the document as it was, with no undo step,
    // and the view unfaded.
    let before = doc(&harness).splats().opacities.clone();
    let undo = harness
        .state()
        .session
        .history()
        .undo_name()
        .map(str::to_owned);
    press_and_move(&mut harness, a, b);
    for _ in 0..4 {
        harness.step();
    }
    let faded = lit_pixels(&mut harness);
    assert!(faded < shown - 100, "{faded} of {shown}");
    key(&mut harness, Key::Escape, Modifiers::NONE);
    release(&mut harness, b);
    settle(&mut harness);
    assert_eq!(doc(&harness).splats().opacities, before);
    assert_eq!(
        harness.state().session.history().undo_name(),
        undo.as_deref()
    );
    let after = lit_pixels(&mut harness);
    assert!(after > faded + 100, "{after}, faded {faded}");
}

/// Paint timing on a real scene: a slow stroke across the view as a brush
/// selection, then as a Paint stroke and as Blend strokes (the brush as it
/// is, then at its biggest), frame by frame, and the frames from its
/// release until its edit is made.
/// `GAUSSWERK_TEST_PLY=scene.ply cargo test --release -p gausswerk -- --ignored --nocapture large_scene_paint_timing`
#[test]
#[ignore = "needs GAUSSWERK_TEST_PLY"]
fn large_scene_paint_timing() {
    let path = scene_var!("GAUSSWERK_TEST_PLY");
    let mut cloud = scene_ply(&path);
    eprintln!("{} splats", cloud.len());
    // In Morton order, as the app opens files.
    let order = cloud.morton_order();
    cloud.permute(&order);
    let mut harness = or_skip!(harness_with(cloud));
    let view = harness.state().viewport.rect;
    let y = view.center().y;
    let (a, b) = (pos2(view.left() + 50.0, y), pos2(view.right() - 50.0, y));
    let stroke = |harness: &mut Harness<'_, GausswerkApp>, label: &str| {
        harness.event(Event::PointerMoved(a));
        harness.step();
        harness.event(Event::PointerButton {
            pos: a,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        });
        harness.step();
        let mut frames = Vec::new();
        for k in 1..=60 {
            harness.event(Event::PointerMoved(a + (b - a) * (k as f32 / 60.0)));
            let t = std::time::Instant::now();
            harness.step();
            frames.push(t.elapsed());
        }
        let t = std::time::Instant::now();
        release(harness, b);
        settle(harness);
        let end = t.elapsed();
        let total: std::time::Duration = frames.iter().sum();
        frames.sort();
        eprintln!(
            "{label}: 60 frames in {total:?}: median {:?}, 90th percentile {:?}, max {:?}; release to edit {end:?}",
            frames[30], frames[54], frames[59]
        );
    };
    rail_pick(&mut harness, "Brush Select (Q)");
    harness.step();
    stroke(&mut harness, "brush select");
    key(&mut harness, Key::Z, Modifiers::COMMAND);
    harness.get_by_label("Paint (P)").click();
    harness.step();
    stroke(&mut harness, "paint");
    key(&mut harness, Key::Z, Modifiers::COMMAND);
    harness.get_by_label("Blend").click();
    harness.step();
    stroke(&mut harness, "blend");
    key(&mut harness, Key::Z, Modifiers::COMMAND);
    // The biggest brush ([ and ] scale it by 1.25).
    for _ in 0..11 {
        key(&mut harness, Key::CloseBracket, Modifiers::NONE);
    }
    stroke(&mut harness, "blend, biggest brush");
}
