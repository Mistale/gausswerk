//! Lighting: the sun and sky, environment maps and captures from the splats, relighting,
//! contact shadows.

use super::*;

/// Renders a real scene as captured and relit (sky only, then the sun from
/// a few directions, with shadows) into `GAUSSWERK_TEST_SHOTS`:
/// `GAUSSWERK_TEST_PLY=scene.ply [GAUSSWERK_TEST_UP=+z] GAUSSWERK_TEST_SHOTS=dir
/// cargo test --release -p gausswerk -- --ignored --nocapture real_scene_relit`
#[test]
#[ignore = "needs GAUSSWERK_TEST_PLY"]
fn real_scene_relit() {
    let path = scene_var!("GAUSSWERK_TEST_PLY");
    let cloud = scene_ply(&path);
    let mut harness = or_skip!(harness_with(cloud));
    scene_up(&mut harness);
    // From above at an angle, the whole scene in view.
    let (middle, radius) = framing::scene_sphere(doc(&harness), None).unwrap();
    let camera = &mut harness.state_mut().camera;
    camera.pitch = -0.6;
    camera.yaw = 0.6;
    camera.frame_sphere(middle, radius * 0.7);
    harness.step();
    shot(&mut harness, "relit_0_captured");
    eprintln!("captured: luma {:.1}", mean_luma(&mut harness));
    // Relit by the sky alone; sky occlusion takes a few frames.
    light(harness.state_mut(), |lighting| {
        lighting.relight = true;
        lighting.sun = false;
    });
    let t = std::time::Instant::now();
    for _ in 0..20 {
        harness.step();
    }
    eprintln!("sky occlusion: 20 frames in {:.0?}", t.elapsed());
    shot(&mut harness, "relit_1_sky");
    eprintln!("sky: luma {:.1}", mean_luma(&mut harness));
    for (k, azimuth) in [-120.0, 0.0, 120.0].into_iter().enumerate() {
        light(harness.state_mut(), |lighting| {
            lighting.sun = true;
            lighting.shadows = true;
            lighting.sun_azimuth = azimuth;
            lighting.sun_elevation = 35.0;
        });
        let t = std::time::Instant::now();
        harness.step();
        eprintln!(
            "sun at {azimuth}°: frame {:.0?}, luma {:.1}",
            t.elapsed(),
            mean_luma(&mut harness)
        );
        shot(&mut harness, &format!("relit_{}_sun_{azimuth}", k + 2));
    }
    // Close up: as captured, relit without and with sky occlusion.
    harness
        .state_mut()
        .camera
        .frame_sphere(middle, radius * 0.2);
    light(harness.state_mut(), |l| l.relight = false);
    harness.step();
    shot(&mut harness, "relit_5_close_captured");
    light(harness.state_mut(), |lighting| {
        lighting.relight = true;
        lighting.sky_occlusion = false;
    });
    harness.step();
    shot(&mut harness, "relit_6_close_no_sky_occlusion");
    light(harness.state_mut(), |l| l.sky_occlusion = true);
    for _ in 0..20 {
        harness.step();
    }
    shot(&mut harness, "relit_7_close");
    // The sun's light alone shows its shadows plainly.
    light(harness.state_mut(), |l| l.environment_intensity = 0.0);
    harness.step();
    shot(&mut harness, "relit_8_close_sun_only");
    harness
        .state_mut()
        .camera
        .frame_sphere(middle, radius * 0.7);
    harness.step();
    shot(&mut harness, "relit_9_sun_only");
}

/// Mean luma of the viewport.
fn mean_luma(harness: &mut Harness<'_, GausswerkApp>) -> f32 {
    let rect = harness.state().viewport.rect;
    let image = harness.render().expect("render");
    let ppp = harness.ctx.pixels_per_point();
    let (mut sum, mut n) = (0.0f32, 0.0f32);
    for y in (rect.top() * ppp) as u32..(rect.bottom() * ppp) as u32 {
        for x in (rect.left() * ppp) as u32..(rect.right() * ppp) as u32 {
            let [r, g, b, _] = image.get_pixel(x, y).0;
            sum += 0.2126 * f32::from(r) + 0.7152 * f32::from(g) + 0.0722 * f32::from(b);
            n += 1.0;
        }
    }
    sum / n.max(1.0)
}

#[test]
fn environment_captured_from_the_splats_lights_meshes() {
    let mut harness = or_skip!(harness());
    // A mesh square halfway between the camera and the gray grid: the
    // capture is taken from its middle, looking at the grid one way.
    let z = harness.state().camera.eye().z * 0.5;
    let mut layer = harness
        .state()
        .mesh_layer("quad.glb", red_quad(-0.1, 0.1, -0.1, 0.1, z));
    layer.transform = gw_core::Trs::IDENTITY;
    harness
        .state_mut()
        .import_mesh_layer("quad.glb".into(), layer);
    light(harness.state_mut(), |l| l.environment_rotation = 30.0);
    open_panel(&mut harness, "Environment");
    harness.get_by_label("Capture from splats").click();
    harness.run_steps(2);
    finish_job(&mut harness);
    // The panel hears that the job ended, and sets the environment.
    harness.step();
    let app = harness.state();
    let env = app.scene_environment().cloned().expect("captured");
    assert_eq!(env.name, "Captured from the splats");
    // It's stored without a turn of its own.
    assert_eq!(app.lighting().environment_rotation, 0.0);
    let world_to_env = glam::Mat3::from_quat(app.camera.up.to_y_up());
    let toward = env.sample(world_to_env * glam::Vec3::new(0.0, 0.0, -z.signum()));
    let away = env.sample(world_to_env * glam::Vec3::new(0.0, 0.0, z.signum()));
    // Away from the grid: the default sky, as it was turned (30°).
    let sky = gw_render::scene::default_sky();
    let turned = glam::Mat3::from_rotation_y(-30f32.to_radians()) * world_to_env;
    let sky_away = sky.sample(turned * glam::Vec3::new(0.0, 0.0, z.signum()));
    assert!(away.abs_diff_eq(sky_away, 0.05), "{away} vs {sky_away}");
    // Towards it: the grid's gray (0.5 as stored, ~0.22 in linear light)
    // over the sky that shows between its small splats: much darker.
    let sky_toward = sky.sample(turned * glam::Vec3::new(0.0, 0.0, -z.signum()));
    assert!(
        toward.x < sky_toward.x * 0.6,
        "{toward} vs sky {sky_toward}"
    );
}

/// Mean luma of the 9 × 9 points around `pos`.
fn luma_around(harness: &mut Harness<'_, GausswerkApp>, pos: Pos2) -> f32 {
    let image = harness.render().expect("render");
    let p = pos * harness.ctx.pixels_per_point();
    let mut sum = 0.0;
    for dy in -4..=4 {
        for dx in -4..=4 {
            let [r, g, b, _] = image
                .get_pixel((p.x as i32 + dx) as u32, (p.y as i32 + dy) as u32)
                .0;
            sum += 0.2126 * f32::from(r) + 0.7152 * f32::from(g) + 0.0722 * f32::from(b);
        }
    }
    sum / 81.0
}

#[test]
fn contact_shadows_darken_splats_around_meshes() {
    // A dense gray splat wall seen face-on, and a mesh square floating just
    // in front of it: it blocks some of the sky of the wall right under it
    // (the scene is −Y up).
    let n = 200;
    let mut wall = SplatCloud::with_capacity(n * n, 0);
    for j in 0..n {
        for i in 0..n {
            let s = |k: usize| k as f32 / (n - 1) as f32 * 2.0 - 1.0;
            wall.positions.push([s(i), s(j), 0.0]);
            wall.scales
                .push([0.008f32.ln(), 0.008f32.ln(), 0.002f32.ln()]);
            wall.rotations.push([1.0, 0.0, 0.0, 0.0]);
            wall.opacities.push(5.0);
            wall.sh_dc.push([0.0; 3]);
        }
    }
    let mut harness = or_skip!(harness_with(wall));
    let z = harness.state().camera.eye().z.signum() * 0.08;
    let mut layer = harness
        .state()
        .mesh_layer("quad.glb", red_quad(-0.3, 0.3, -0.3, 0.3, z));
    layer.transform = gw_core::Trs::IDENTITY;
    harness
        .state_mut()
        .import_mesh_layer("quad.glb".into(), layer);
    harness.step();
    let below = screen_pos(&harness, glam::Vec3::new(0.0, 0.33, 0.0));
    let far = screen_pos(&harness, glam::Vec3::new(0.7, 0.6, 0.0));
    let (below_off, far_off) = (
        luma_around(&mut harness, below),
        luma_around(&mut harness, far),
    );

    // The directions are worked through over a few frames.
    light(harness.state_mut(), |l| l.contact_shadows = true);
    for _ in 0..20 {
        harness.step();
    }
    shot(&mut harness, "contact_shadows");
    let (below_on, far_on) = (
        luma_around(&mut harness, below),
        luma_around(&mut harness, far),
    );
    assert!(
        below_on < below_off * 0.95,
        "below {below_on} vs {below_off}"
    );
    assert!((far_on - far_off).abs() < 1.0, "far {far_on} vs {far_off}");

    // Strength 0 turns them off at once.
    light(harness.state_mut(), |l| l.contact_strength = 0.0);
    harness.step();
    let below_none = luma_around(&mut harness, below);
    assert!(
        (below_none - below_off).abs() < 1.0,
        "{below_none} vs {below_off}"
    );
}

/// A dense square of gray splats at `z`, facing along Z and reaching `half`
/// to each side.
fn gray_sheet(half: f32, z: f32) -> SplatCloud {
    let n = (half * 200.0) as usize;
    let mut cloud = SplatCloud::with_capacity(n * n, 0);
    for k in 0..n * n {
        let s = |k: usize| (k as f32 / (n - 1) as f32 * 2.0 - 1.0) * half;
        cloud.positions.push([s(k % n), s(k / n), z]);
        cloud
            .scales
            .push([0.008f32.ln(), 0.008f32.ln(), 0.002f32.ln()]);
        cloud.rotations.push([1.0, 0.0, 0.0, 0.0]);
        cloud.opacities.push(5.0);
        cloud.sh_dc.push([0.0; 3]);
    }
    cloud
}

/// Adds a mesh layer: a gray square at `z`, reaching `h` to each side.
fn add_gray_square(harness: &mut Harness<'_, GausswerkApp>, h: f32, z: f32) {
    let gray = gw_core::mesh::Material {
        roughness: 1.0,
        double_sided: true,
        ..Default::default()
    };
    let square = gw_core::mesh::Primitive::new(
        vec![[-h, -h, z], [h, -h, z], [h, h, z], [-h, h, z]],
        None,
        vec![0, 1, 2, 0, 2, 3],
        std::sync::Arc::new(gray),
    );
    let square = gw_core::mesh::Mesh::new("square", vec![square]);
    let square = gw_core::mesh::MeshScene::single(square);
    let mut layer = harness.state().mesh_layer("square.glb", square);
    layer.transform = gw_core::Trs::IDENTITY;
    harness
        .state_mut()
        .import_mesh_layer("square.glb".into(), layer);
}

/// A gray splat wall with a gray mesh square floating just in front of it,
/// and contact shadows on; where on the screen the square shades the wall,
/// and where it doesn't.
fn wall_behind_a_mesh() -> Option<(Harness<'static, GausswerkApp>, [Pos2; 2])> {
    // The wall is two sheets, so that the sky is open on their outer sides
    // only: the light bake can't tell which side of a lone one faces out.
    let mut wall = gray_sheet(1.0, 0.05);
    wall.append(&gray_sheet(1.0, -0.05));
    let mut harness = harness_with(wall)?;
    let side = harness.state().camera.eye().z.signum();
    add_gray_square(&mut harness, 0.2, side * 0.13);
    light(harness.state_mut(), |l| l.contact_shadows = true);
    // Long enough for the outline of the layer added to fade, too.
    harness.run_steps(40);
    let at = [0.0, -0.6].map(|x| screen_pos(&harness, glam::vec3(x, 0.23, side * 0.05)));
    Some((harness, at))
}

/// Bakes the mesh layer `layer` into splats.
fn bake_mesh(harness: &mut Harness<'_, GausswerkApp>, layer: usize) {
    let request = gw_plugin_api::BakeRequest::new(layer, 0.01);
    let action = ToolAction::BakeMesh(request, None, JobHandle::default());
    harness.state_mut().frame_actions.push(action);
    // The first starts the job.
    finish_job(harness);
    finish_job(harness);
    harness.run_steps(40);
}

/// Bakes the relit light of the wall, layer 0, into its splats.
fn bake_wall(harness: &mut Harness<'_, GausswerkApp>) {
    let request = gw_plugin_api::BakeLightRequest::new(vec![0]);
    let action = ToolAction::BakeLight(request, JobHandle::default());
    harness.state_mut().frame_actions.push(action);
    // The first starts the job.
    finish_job(harness);
    finish_job(harness);
}

/// Contact shadows turned on just before the light is baked are in the bake,
/// which waits for them as it does for sky occlusion.
#[test]
fn baking_the_light_waits_for_contact_shadows() {
    let (mut harness, at) = or_skip!(wall_behind_a_mesh());
    light(harness.state_mut(), |l| l.relight = true);
    harness.run_steps(60);
    let relit = luma_around(&mut harness, at[0]);
    light(harness.state_mut(), |l| l.contact_shadows = false);
    harness.run_steps(20);
    let without = luma_around(&mut harness, at[0]);
    assert!(relit < without * 0.95, "{relit} vs {without}");
    light(harness.state_mut(), |l| l.contact_shadows = true);
    harness.step();
    bake_wall(&mut harness);
    harness.step();
    let baked = luma_around(&mut harness, at[0]);
    assert!(
        (baked - relit).abs() < 3.0,
        "{baked} vs {relit}, {without} without"
    );
}

/// A light bake takes the contact shadows at the strength they're shown with.
#[test]
fn baking_the_light_keeps_the_contact_shadows_strength() {
    let (mut harness, at) = or_skip!(wall_behind_a_mesh());
    light(harness.state_mut(), |l| {
        l.relight = true;
        l.contact_strength = 0.3;
    });
    harness.run_steps(60);
    let relit = luma_around(&mut harness, at[0]);
    bake_wall(&mut harness);
    harness.step();
    let baked = luma_around(&mut harness, at[0]);
    assert!((baked - relit).abs() < 3.0, "{baked} vs {relit}");
}

/// A mesh is baked with the contact shadows it's shown with: as strong, and
/// none if the scene has them off or its layer doesn't receive them.
#[test]
fn a_baked_mesh_has_the_contact_shadows_it_showed() {
    let shown_and_baked = |on: bool, strength: f32, receives: bool| {
        // A mesh wall right in front of the splats, and a square in front of that.
        let mut harness = harness_with(gray_sheet(1.0, 0.0))?;
        let side = harness.state().camera.eye().z.signum();
        add_gray_square(&mut harness, 0.8, side * 0.1);
        add_gray_square(&mut harness, 0.2, side * 0.18);
        light(harness.state_mut(), |l| {
            l.contact_shadows = on;
            l.contact_strength = strength;
        });
        let contact = gw_core::ContactShadowSettings {
            receives,
            ..doc(&harness).layers()[1].contact_shadows
        };
        let edit = gw_core::Edit::ChangeLayer {
            layer: 1,
            change: gw_core::LayerChange::ContactShadows(contact),
        };
        let named = gw_core::Named::new("Contact shadows", edit, doc(&harness));
        assert!(receives || harness.state_mut().apply_edit(named));
        harness.run_steps(100);
        let at = [0.0, -0.6].map(|x| screen_pos(&harness, glam::vec3(x, 0.23, side * 0.1)));
        // How much darker the wall is by the square than away from it.
        let shade = |h: &mut Harness<'_, GausswerkApp>| {
            let [near, far] = at.map(|at| luma_around(h, at));
            near / far
        };
        let shown = shade(&mut harness);
        bake_mesh(&mut harness, 1);
        Some((shown, shade(&mut harness)))
    };
    let full = or_skip!(shown_and_baked(true, 1.0, true));
    let cases = [
        ("full", full),
        ("weak", shown_and_baked(true, 0.3, true).unwrap()),
        ("off", shown_and_baked(false, 1.0, true).unwrap()),
        ("not received", shown_and_baked(true, 1.0, false).unwrap()),
    ];
    eprintln!("{cases:?}");
    assert!(full.0 < 0.9, "{full:?}");
    for (name, (shown, baked)) in cases {
        assert!((baked - shown).abs() < 0.04, "{name}: {baked} vs {shown}");
    }
}

/// A mesh baked into splats shades the captured ones around it as the mesh did.
#[test]
fn a_baked_mesh_keeps_its_contact_shadow() {
    let (mut harness, at) = or_skip!(wall_behind_a_mesh());
    let lumas = |h: &mut Harness<'_, GausswerkApp>| at.map(|at| luma_around(h, at));
    let mesh = lumas(&mut harness);
    assert!(mesh[0] < mesh[1] * 0.95, "{mesh:?}");
    bake_mesh(&mut harness, 1);
    let baked = lumas(&mut harness);
    let contact = doc(&harness).layers()[2].contact_shadows;
    assert!(contact.casts && !contact.captured, "{contact:?}");
    for (baked, mesh) in baked.iter().zip(mesh) {
        assert!((baked - mesh).abs() < 3.0, "{baked} vs {mesh}");
    }
}

/// The relit wall and the mesh in front of it come out alike whichever is
/// baked first.
#[test]
fn the_order_of_the_bakes_hardly_matters() {
    let bake = |mesh_first: bool| {
        let (mut harness, at) = wall_behind_a_mesh()?;
        light(harness.state_mut(), |l| l.relight = true);
        harness.run_steps(60);
        if mesh_first {
            bake_mesh(&mut harness, 1);
        }
        bake_wall(&mut harness);
        if !mesh_first {
            bake_mesh(&mut harness, 1);
        }
        let d = doc(&harness);
        assert!(d.layers()[0].light_baked && d.layers()[2].light_baked);
        let middle = screen_pos(&harness, glam::Vec3::ZERO);
        Some([at[0], at[1], middle].map(|at| luma_around(&mut harness, at)))
    };
    let mesh_first = or_skip!(bake(true));
    let splats_first = or_skip!(bake(false));
    assert!(mesh_first[0] < mesh_first[1] * 0.95, "{mesh_first:?}");
    for (a, b) in mesh_first.iter().zip(splats_first) {
        assert!((a - b).abs() < 4.0, "{mesh_first:?} vs {splats_first:?}");
    }
}

/// A splat layer that isn't part of the capture shades it where it stands,
/// with no mesh in the scene, and takes its shadow along when it's moved.
#[test]
fn a_layer_added_to_a_capture_shades_it() {
    // A dense gray splat wall seen face-on, and a square of splats floating
    // just in front of it (the scene is −Y up).
    let mut harness = or_skip!(harness_with(gray_sheet(1.0, 0.0)));
    let z = harness.state().camera.eye().z.signum() * 0.08;
    harness
        .state_mut()
        .import_layer("square.ply".into(), gray_sheet(0.2, z));
    light(harness.state_mut(), |l| l.contact_shadows = true);
    // Long enough for the outline of the layer added to fade, too.
    harness.run_steps(20);
    let below = |h: &Harness<'_, GausswerkApp>, x: f32| screen_pos(h, glam::vec3(x, 0.23, 0.0));
    let (left, right) = (below(&harness, -0.5), below(&harness, 0.0));
    let lumas = |h: &mut Harness<'_, GausswerkApp>| {
        h.run_steps(20);
        [left, right].map(|at| luma_around(h, at))
    };
    let captured = lumas(&mut harness);

    let added = gw_core::ContactShadowSettings {
        captured: false,
        ..Default::default()
    };
    let change = |change| Edit::ChangeLayer { layer: 1, change };
    let edit = change(gw_core::LayerChange::ContactShadows(added));
    make_edit(&mut harness, "Contact Shadow Settings", edit);
    let shaded = lumas(&mut harness);
    shot(&mut harness, "added_layer_shades");
    assert!(shaded[1] < captured[1] * 0.95, "{shaded:?} vs {captured:?}");
    assert!(
        (shaded[0] - captured[0]).abs() < 1.5,
        "{shaded:?} vs {captured:?}"
    );

    let moved = gw_core::Trs {
        translation: glam::Vec3::X * -0.5,
        ..doc(&harness).layers()[1].transform
    };
    // While a button is held, if only still, the shadow stays as it was. The
    // pointer is away from what's measured, as tools draw at it.
    let aside = below(&harness, 0.6);
    let hold = |h: &mut Harness<'_, GausswerkApp>, pressed| {
        h.event(egui::Event::PointerButton {
            pos: aside,
            button: egui::PointerButton::Middle,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
    };
    harness.event(egui::Event::PointerMoved(aside));
    hold(&mut harness, true);
    let edit = change(gw_core::LayerChange::Transform(moved));
    make_edit(&mut harness, "Move Layer", edit);
    let held = lumas(&mut harness);
    assert!(
        held[0] > captured[0] * 0.97 && held[1] < captured[1] * 0.95,
        "{held:?} vs {captured:?}"
    );
    hold(&mut harness, false);
    let shaded = lumas(&mut harness);
    shot(&mut harness, "added_layer_moved");
    assert!(shaded[0] < captured[0] * 0.95, "{shaded:?} vs {captured:?}");
    assert!(
        (shaded[1] - captured[1]).abs() < 1.5,
        "{shaded:?} vs {captured:?}"
    );
}

#[test]
fn relighting_follows_the_sun_and_the_layer_setting() {
    // A gray splat wall seen face-on.
    let n = 100;
    let mut wall = SplatCloud::with_capacity(n * n, 0);
    for j in 0..n {
        for i in 0..n {
            let s = |k: usize| k as f32 / (n - 1) as f32 * 2.0 - 1.0;
            wall.positions.push([s(i), s(j), 0.0]);
            wall.scales
                .push([0.016f32.ln(), 0.016f32.ln(), 0.002f32.ln()]);
            wall.rotations.push([1.0, 0.0, 0.0, 0.0]);
            wall.opacities.push(5.0);
            wall.sh_dc.push([-0.5; 3]);
        }
    }
    let mut harness = or_skip!(harness_with(wall));
    let center = screen_pos(&harness, glam::Vec3::ZERO);
    let captured = luma_around(&mut harness, center);

    light(harness.state_mut(), |lighting| {
        lighting.relight = true;
        lighting.sun = false;
    });
    harness.step();
    let sky_only = luma_around(&mut harness, center);
    // The sun on the horizon, from either side of the wall: the side seen
    // gets brighter, the other changes nothing.
    let mut with_sun = Vec::new();
    for azimuth in [0.0, 180.0] {
        light(harness.state_mut(), |lighting| {
            lighting.sun = true;
            lighting.sun_elevation = 0.0;
            lighting.sun_azimuth = azimuth;
        });
        harness.step();
        with_sun.push(luma_around(&mut harness, center));
    }
    shot(&mut harness, "relit");
    let (back, front) = (with_sun[0].min(with_sun[1]), with_sun[0].max(with_sun[1]));
    assert!(front > sky_only + 20.0, "{front} vs sky {sky_only}");
    // (Nearly: splats this flat still take 3 % of the sun as round ones.)
    assert!((back - sky_only).abs() < 4.0, "{back} vs sky {sky_only}");
    // Captured in a brighter light: darker (the sun is behind now).
    let change = LayerChange::CapturedLight(2.0);
    make_edit(
        &mut harness,
        "Captured Light",
        Edit::ChangeLayer { layer: 0, change },
    );
    harness.step();
    let dimmer = luma_around(&mut harness, center);
    assert!(dimmer < with_sun[1] - 10.0, "{dimmer} vs {}", with_sun[1]);

    // A layer that isn't relit shows as captured.
    let change = LayerChange::Relit(false);
    make_edit(
        &mut harness,
        "Relit",
        Edit::ChangeLayer { layer: 0, change },
    );
    harness.step();
    let opted_out = luma_around(&mut harness, center);
    assert!(
        (opted_out - captured).abs() < 1.0,
        "{opted_out} vs {captured}"
    );
}

#[test]
fn baking_the_light_keeps_the_relit_look_in_one_undo_step() {
    // A gray splat wall seen face-on, with room for SH 3, a few of its
    // splats locked, relit by a sun in front.
    let n = 100;
    let mut wall = SplatCloud::with_capacity(n * n, 45);
    for j in 0..n {
        for i in 0..n {
            let s = |k: usize| k as f32 / (n - 1) as f32 * 2.0 - 1.0;
            wall.positions.push([s(i), s(j), 0.0]);
            wall.scales
                .push([0.016f32.ln(), 0.016f32.ln(), 0.002f32.ln()]);
            wall.rotations.push([1.0, 0.0, 0.0, 0.0]);
            wall.opacities.push(5.0);
            wall.sh_dc.push([-0.5; 3]);
            wall.sh_rest.extend([0.0; 45]);
        }
    }
    let mut harness = or_skip!(harness_with(wall));
    let locked = Splats::Indices(vec![0, 1, 2]);
    let change = gw_core::StateChange::Lock;
    make_edit(
        &mut harness,
        "Lock",
        Edit::SetStates {
            splats: locked,
            change,
        },
    );
    let center = screen_pos(&harness, glam::Vec3::ZERO);
    let captured = luma_around(&mut harness, center);
    // Nothing is relit yet, so there's nothing to bake, and it says why.
    open_panel(&mut harness, "Bake Lighting");
    harness.get_by_label_contains("Turn on Relight splats");
    close_command(&mut harness, "gausswerk.lighting/bake-lighting");
    light(harness.state_mut(), |lighting| {
        lighting.relight = true;
        lighting.sun = true;
        lighting.sun_elevation = 30.0;
    });
    // The side the camera sees: whichever of the two is brighter.
    let (mut relit, mut toward) = (0.0f32, 0.0);
    for azimuth in [0.0, 180.0] {
        light(harness.state_mut(), |l| l.sun_azimuth = azimuth);
        harness.step();
        let luma = luma_around(&mut harness, center);
        if luma > relit {
            (relit, toward) = (luma, azimuth);
        }
    }
    light(harness.state_mut(), |l| l.sun_azimuth = toward);
    // Sky occlusion takes a few frames to work out, and the bake waits for it.
    for _ in 0..40 {
        harness.step();
    }
    let relit = luma_around(&mut harness, center);
    assert!(relit > captured + 20.0, "{relit} vs {captured}");

    open_panel(&mut harness, "Bake Lighting");
    harness.get_by_label("Bake lighting Enter").click();
    harness.run_steps(2);
    finish_job(&mut harness);
    harness.step();
    close_command(&mut harness, "gausswerk.lighting/bake-lighting");
    let d = doc(&harness);
    let layer = &d.layers()[0];
    assert!(!layer.relit && layer.light_baked, "{layer:?}");
    // The locked splats are baked too.
    assert!(d.splats().sh_dc[0][0] > -0.4, "{:?}", d.splats().sh_dc[0]);
    let status = harness.state().toasts.status.clone();
    let count = gw_plugin_kit::widgets::format_count(n * n);
    assert!(
        status.starts_with(&format!("Baked the light of {count} splats")),
        "{status}"
    );
    // It looks as it did relit, and stays so with relighting off.
    let baked = luma_around(&mut harness, center);
    assert!((baked - relit).abs() < 6.0, "{baked} vs relit {relit}");
    light(harness.state_mut(), |l| l.relight = false);
    harness.step();
    let unrelit = luma_around(&mut harness, center);
    assert!((unrelit - baked).abs() < 1.0, "{unrelit} vs {baked}");

    // One undo takes it all back.
    harness.state_mut().undo_document();
    harness.step();
    let d = doc(&harness);
    assert!(d.layers()[0].relit && !d.layers()[0].light_baked);
    assert_eq!(d.splats().sh_dc[0], [-0.5; 3]);
    let back = luma_around(&mut harness, center);
    assert!((back - captured).abs() < 1.0, "{back} vs {captured}");
}

#[test]
fn environment_background_fills_the_view() {
    let mut harness = or_skip!(harness());
    let before = lit_pixels(&mut harness);
    // The view's pixels, off what floats over it.
    let in_view = view_pixel(&harness);
    let (width, height) = harness.render().expect("render").dimensions();
    let area = (0..width)
        .flat_map(|x| (0..height).map(move |y| (x, y)))
        .filter(|&(x, y)| in_view(x, y))
        .count();
    light(harness.state_mut(), |l| l.show_environment = true);
    harness.step();
    // The default sky is bright everywhere, also between the splats.
    let after = lit_pixels(&mut harness);
    assert!(
        after > before && after > area * 9 / 10,
        "{before} → {after} of {area}"
    );
    shot(&mut harness, "environment_background");
}

#[test]
fn spheres_are_lit_by_sun_and_sky() {
    use gw_core::mesh::{Material, MeshNode, MeshScene};
    let mut harness = or_skip!(harness());
    // Five spheres from rough plastic to polished metal, and a floor.
    let mut scene = MeshScene::default();
    for k in 0..5 {
        let t = k as f32 / 4.0;
        let material = Material {
            base_color: [0.9, 0.5, 0.2, 1.0],
            metallic: t,
            roughness: 1.0 - 0.9 * t,
            ..Default::default()
        };
        let mut node = MeshNode::new(format!("sphere {k}"), None, Mat4::IDENTITY);
        let center = glam::Vec3::new(-1.0 + 0.5 * k as f32, 0.0, 0.0);
        node.mesh = Some(std::sync::Arc::new(sphere(center, 0.2, material)));
        scene.nodes.push(node);
    }
    let gray = Material {
        base_color: [0.5, 0.5, 0.5, 1.0],
        roughness: 0.9,
        ..Default::default()
    };
    let floor = gw_core::mesh::Primitive::new(
        vec![
            [-3.0, -0.2, -3.0],
            [-3.0, -0.2, 3.0],
            [3.0, -0.2, 3.0],
            [3.0, -0.2, -3.0],
        ],
        None,
        vec![0, 1, 2, 0, 2, 3],
        std::sync::Arc::new(gray),
    );
    let mut floor_node = MeshNode::new("floor", None, Mat4::IDENTITY);
    floor_node.mesh = Some(std::sync::Arc::new(gw_core::mesh::Mesh::new(
        "floor",
        vec![floor],
    )));
    scene.nodes.push(floor_node);
    let app = harness.state_mut();
    app.edit("Set Up Axis", Edit::SetUpAxis { up: UpAxis::PosY });
    let layer = app.mesh_layer("spheres.glb", scene);
    app.new_scene("spheres.glb".into(), Document::with_layer(layer));
    // Frame the spheres, from a little above.
    app.camera.target = glam::Vec3::ZERO;
    app.camera.distance = 3.0;
    app.camera.yaw = 0.0;
    app.camera.pitch = 0.35;
    light(app, |l| l.show_environment = true);
    light(app, |l| l.sun = true);
    light(app, |l| l.sun_azimuth = 90.0);
    light(app, |l| l.sun_elevation = 40.0);
    harness.step();
    harness.step();
    shot(&mut harness, "pbr_spheres");
    // The rough sphere's side facing the sun (+X) is brighter than the far side.
    let lum = |p: [u8; 4]| u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2]);
    let lit = screen_pos(&harness, glam::Vec3::new(-0.85, 0.05, 0.0));
    let dark = screen_pos(&harness, glam::Vec3::new(-1.15, 0.05, 0.0));
    let (lit, dark) = (pixel_at(&mut harness, lit), pixel_at(&mut harness, dark));
    assert!(lum(lit) > lum(dark) + 60, "{lit:?} vs {dark:?}");
}

#[test]
fn the_environment_section_captures_from_the_splats() {
    let mut harness = or_skip!(harness());
    open_panel(&mut harness, "Environment");
    shot(&mut harness, "environment_section");
    harness.get_by_label("Capture from splats").click();
    harness.run_steps(2);
    finish_job(&mut harness);
    harness.step();
    let env = harness
        .state()
        .scene_environment()
        .cloned()
        .expect("captured");
    assert_eq!(env.name, "Captured from the splats");
    // A job like any other: in the section, and as a toast.
    let shown = harness.query_all_by_label("Captured the environment from the splats.");
    assert!(shown.count() >= 2);
    // Lit with it in one undo step, which marks the scene unsaved.
    let app = harness.state_mut();
    assert_eq!(
        app.session.history().undo_name(),
        Some("Light with Captured Environment")
    );
    assert!(app.session.has_unsaved_changes());
    app.undo_document();
    assert!(app.scene_environment().is_none());
    app.redo_document();
    assert!(app.scene_environment().is_some_and(|e| e.id == env.id));
    // Back to the default sky, from the section too.
    harness.get_by_label("Default sky").click();
    harness.run_steps(2);
    let app = harness.state();
    assert!(app.scene_environment().is_none());
    assert_eq!(app.session.history().undo_name(), Some("Use Default Sky"));
}

/// A 2 × 1 Radiance file named `name`, in a folder of the test's own.
fn sky_file(name: &str) -> std::path::PathBuf {
    let dir = temp_path("environment");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    // Flat RGBE pixels (narrower than 8 isn't run-length encoded).
    let mut hdr = b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 1 +X 2\n".to_vec();
    hdr.extend_from_slice(&[128, 128, 128, 129, 64, 64, 64, 129]);
    std::fs::write(&path, hdr).unwrap();
    path
}

/// An environment map read into an open scene is an undo step of it, which
/// the renderer follows; read while a job runs, it's left out.
#[test]
fn a_loaded_environment_map_is_an_undo_step() {
    let mut harness = or_skip!(harness());
    let path = sky_file("undo.hdr");
    let ctx = harness.ctx.clone();
    harness
        .state_mut()
        .loader
        .load_path(&ctx, path.clone(), LoadMode::Environment);
    finish_files(&mut harness);
    harness.step();
    let app = harness.state_mut();
    let env = app.scene_environment().cloned().expect("loaded");
    assert_eq!(env.name, "undo.hdr");
    assert_eq!(app.session.history().undo_name(), Some("Load Environment"));
    assert!(app.session.has_unsaved_changes());
    assert_eq!(app.environment.uploaded, Some(Some(env.id)));
    app.undo_document();
    harness.step();
    let app = harness.state_mut();
    assert!(app.scene_environment().is_none());
    assert_eq!(app.environment.uploaded, Some(None));
    // Not saved with this map any more: nothing to read next session.
    assert_eq!(app.environment_file(), None);
    app.redo_document();
    assert_eq!(app.environment_file(), Some(path.clone()));

    // While a job runs, the scene keeps its map.
    app.edit(
        "Use Default Sky",
        Edit::SetEnvironment { environment: None },
    );
    let gate = std::sync::Arc::new(std::sync::Barrier::new(2));
    let waits = gate.clone();
    let app = harness.state_mut();
    app.frame_actions.push(ToolAction::RunJob(Job {
        name: "Test Job".into(),
        handle: JobHandle::default(),
        work: Box::new(move |_: &gw_plugin_api::Progress| {
            waits.wait();
            Ok(JobOutput::default())
        }),
    }));
    harness.run_steps(2);
    harness
        .state_mut()
        .loader
        .load_path(&ctx, path, LoadMode::Environment);
    finish_files(&mut harness);
    assert!(harness.state().scene_environment().is_none());
    gate.wait();
    finish_job(&mut harness);
}

/// A real project's contact shadows, from its saved camera, into
/// `GAUSSWERK_TEST_SHOTS`: with them (`contact_on`), without
/// (`contact_off`), and how much they darken each viewport pixel
/// (`contact_dark`, black = untouched, white = 50 % darker or more):
/// `GAUSSWERK_TEST_PROJECT=scene.gwproj GAUSSWERK_TEST_SHOTS=dir cargo test
/// --release -p gausswerk -- --ignored real_project_contact_shadows --nocapture`.
#[test]
#[ignore = "needs GAUSSWERK_TEST_PROJECT"]
fn real_project_contact_shadows() {
    let path = scene_var!("GAUSSWERK_TEST_PROJECT");
    let mut harness = or_skip!(project_harness(&path));
    let lighting = harness.state().lighting();
    eprintln!(
        "contact shadows {}, strength {}, reach {}",
        lighting.contact_shadows, lighting.contact_strength, lighting.contact_reach
    );
    light(harness.state_mut(), |l| l.contact_shadows = true);
    // A run is 64 directions, 4 a frame.
    for _ in 0..40 {
        harness.step();
    }
    let on = harness.render().expect("render");
    shot(&mut harness, "contact_on");
    light(harness.state_mut(), |l| l.contact_shadows = false);
    for _ in 0..3 {
        harness.step();
    }
    let off = harness.render().expect("render");
    shot(&mut harness, "contact_off");

    let rect = harness.state().viewport.rect;
    let ppp = harness.ctx.pixels_per_point();
    let (x0, y0) = ((rect.left() * ppp) as u32, (rect.top() * ppp) as u32);
    let (w, h) = ((rect.width() * ppp) as u32, (rect.height() * ppp) as u32);
    let luma = |p: &image::Rgba<u8>| {
        0.2126 * f32::from(p[0]) + 0.7152 * f32::from(p[1]) + 0.0722 * f32::from(p[2])
    };
    let dark = image::GrayImage::from_fn(w, h, |x, y| {
        let (a, b) = (on.get_pixel(x0 + x, y0 + y), off.get_pixel(x0 + x, y0 + y));
        let d = 1.0 - luma(a) / luma(b).max(1.0);
        image::Luma([(d.clamp(0.0, 0.5) * 2.0 * 255.0) as u8])
    });
    if let Ok(dir) = std::env::var("GAUSSWERK_TEST_SHOTS") {
        dark.save(std::path::Path::new(&dir).join("contact_dark.png"))
            .unwrap();
    }
}

/// An environment map read from a file lights the next session too; one
/// whose file is gone by then is forgotten, as is one set without a file.
#[test]
fn the_environment_map_is_read_again_next_session() {
    let mut harness = or_skip!(empty_harness());
    let path = sky_file("sky.hdr");
    let ctx = harness.ctx.clone();
    let app = harness.state_mut();
    app.loader
        .load_path(&ctx, path.clone(), LoadMode::Environment);
    finish_files(&mut harness);
    let mut storage = MemoryStorage::default();
    eframe::App::save(harness.state_mut(), &mut storage);
    let saved: Persisted = eframe::get_value(&storage, STORAGE_KEY).expect("saved");
    assert_eq!(saved.environment_file.0, Some(Some(path.clone())));

    // The next session.
    let mut next = empty_harness().unwrap();
    let app = next.state_mut();
    app.restore(saved);
    app.reload_environment(&ctx);
    finish_files(&mut next);
    let app = next.state_mut();
    let name = app.scene_environment().map(|e| e.name.clone());
    assert_eq!(name.as_deref(), Some("sky.hdr"));
    assert_eq!(app.environment_file(), Some(path.clone()));
    // A file opened as a new scene is lit with it, with nothing to undo.
    app.set_cloud("splats.ply".into(), gw_core::SplatCloud::default());
    let doc = app.session.document().unwrap();
    assert!(doc.environment().is_some_and(|e| e.name == "sky.hdr"));
    assert!(!app.session.has_unsaved_changes());

    // Lit without a file (the default sky, a capture), it's forgotten.
    app.edit(
        "Use Default Sky",
        Edit::SetEnvironment { environment: None },
    );
    assert_eq!(app.environment_file(), None);

    // Gone by the next session.
    app.environment.reloading = Some(path.clone());
    std::fs::remove_file(&path).unwrap();
    app.reload_environment(&ctx);
    assert!(app.environment.reloading.is_none() && !app.loader.is_busy());
}

/// A file opened as a new scene keeps the last scene's environment and how
/// it's shown, but starts with the splats as captured: not relit, lit by
/// no sun, at the default exposure.
#[test]
fn a_new_file_starts_as_captured() {
    let mut harness = or_skip!(harness());
    let app = harness.state_mut();
    light(app, |l| {
        l.relight = true;
        l.sun = true;
        l.exposure = 1.5;
        l.environment_rotation = 30.0;
        l.show_environment = true;
        l.tone_mapping = 1;
    });
    app.set_cloud("next.ply".into(), grid_cloud());
    let lighting = app.scene_lighting();
    assert!(!lighting.relight && !lighting.sun);
    assert_eq!(lighting.exposure, 0.0);
    assert_eq!(lighting.environment_rotation, 30.0);
    assert!(lighting.show_environment);
    assert_eq!(lighting.tone_mapping, 1);
}

/// A section's slider previews the lighting while it's dragged, and makes
/// one undo step when let go.
#[test]
fn a_dragged_lighting_slider_is_one_undo_step() {
    let mut harness = or_skip!(harness());
    harness.state_mut().session.shared.active_object = Some(gw_plugin_api::ActiveObject::Scene);
    open_panel(&mut harness, "Exposure");
    let slider = egui_kittest::kittest::By::new().role(egui::accesskit::Role::Slider);
    let rect = harness.get(slider).rect();
    let at = rect.center();
    press_and_move(&mut harness, at, at + egui::vec2(20.0, 0.0));
    let app = harness.state();
    let shown = app.lighting().exposure;
    assert!(shown > 0.0, "{shown}");
    assert_eq!(app.scene_lighting().exposure, 0.0, "not an edit yet");
    for k in 1..=3 {
        harness.event(Event::PointerMoved(
            at + egui::vec2(20.0 + 5.0 * k as f32, 0.0),
        ));
        harness.step();
    }
    release(&mut harness, at + egui::vec2(35.0, 0.0));
    harness.run_steps(2);
    let app = harness.state_mut();
    let edited = app.scene_lighting().exposure;
    assert!(edited > shown, "{edited} vs {shown}");
    assert_eq!(
        app.session.history().done_names().collect::<Vec<_>>(),
        ["Change Exposure"]
    );
    app.undo_document();
    assert_eq!(app.scene_lighting().exposure, 0.0);
}

/// The sun's dome direction for `harness`'s camera, and where on screen
/// it heads from the orbit point.
fn sun_on_screen(harness: &Harness<'_, GausswerkApp>) -> (glam::Vec3, egui::Vec2) {
    let focus = harness.state().camera_focus();
    let sun = harness.state().lighting().sun_direction(focus.up_frame);
    let center = screen_pos(harness, focus.target);
    let step = screen_pos(harness, focus.target + sun * focus.distance * 0.01);
    (sun, step - center)
}

#[test]
fn the_sun_is_dragged_on_its_dome() {
    let mut harness = or_skip!(harness());
    let focus = harness.state().camera_focus();
    let toward_camera = (focus.eye - focus.target).normalize();
    {
        let app = harness.state_mut();
        light(app, |l| l.sun = true);
        app.session.shared.active_object = Some(gw_plugin_api::ActiveObject::Scene);
        // Pointed at the camera, the sun shows over the orbit point.
        light(app, |l| l.point_sun(toward_camera, focus.up_frame));
    }
    harness.step();
    assert!(!harness.state().session.has_unsaved_changes());
    let center = screen_pos(&harness, focus.target);
    let right = center + egui::vec2(60.0, 0.0);
    let pointed = harness.state().lighting().clone();
    drag(&mut harness, center, right);
    let (sun, heading) = sun_on_screen(&harness);
    assert!(sun.dot(toward_camera) > 0.0, "on the near half: {sun}");
    assert!(
        heading.x > 0.0 && heading.y.abs() < heading.x * 0.05,
        "{heading}"
    );
    // The drag is one undo step, which marks the scene unsaved.
    let app = harness.state_mut();
    assert_eq!(app.session.history().undo_name(), Some("Move Sun"));
    assert!(app.session.has_unsaved_changes());
    app.undo_document();
    assert_eq!(*app.lighting(), pointed);
    app.redo_document();
    harness.step();
    shot(&mut harness, "sun_handle");

    // It stays under the pointer: grabbed there again, dragged past the
    // dome's outline and back, it comes back on the far half.
    let view = harness.state().viewport.rect;
    let past = pos2(view.right() - 5.0, right.y);
    press_and_move(&mut harness, right, past);
    for k in 1..=6 {
        harness.event(Event::PointerMoved(
            past + (right - past) * (k as f32 / 6.0),
        ));
        harness.step();
    }
    release(&mut harness, right);
    let (sun, heading) = sun_on_screen(&harness);
    assert!(sun.dot(toward_camera) < 0.0, "on the far half: {sun}");
    assert!(heading.x > 0.0, "{heading}");
    // The tool never saw the drags: nothing was selected.
    assert_eq!(selected(&harness), 0);

    // While a job runs, the sun shows but doesn't move, and the Scene's
    // sections are disabled.
    let gate = std::sync::Arc::new(std::sync::Barrier::new(2));
    let waits = gate.clone();
    harness
        .state_mut()
        .frame_actions
        .push(ToolAction::RunJob(Job {
            name: "Test Job".into(),
            handle: JobHandle::default(),
            work: Box::new(move |_: &gw_plugin_api::Progress| {
                waits.wait();
                Ok(JobOutput::default())
            }),
        }));
    harness.run_steps(2);
    let before = harness.state().lighting().clone();
    // The sun stayed under the pointer, at `right`.
    drag(&mut harness, right, right + egui::vec2(0.0, 40.0));
    assert_eq!(*harness.state().lighting(), before);
    use egui_kittest::kittest::NodeT as _;
    let toggle = harness.get_by_label("Relight splats");
    assert!(toggle.accesskit_node().is_disabled());
    gate.wait();
    finish_job(&mut harness);
}

/// A Sun value changed from its default has a reset button at its line's
/// end, which sets the default back as one undo step.
#[test]
fn a_changed_value_resets_to_its_default() {
    let mut harness = or_skip!(harness());
    light(harness.state_mut(), |l| {
        l.sun = true;
        l.sun_elevation = 20.0;
    });
    run_from_palette(&mut harness, "sun");
    harness.run_steps(2);
    assert!(harness.query_by_label("Reset Azimuth").is_none());
    harness.get_by_label("Reset Elevation").click();
    harness.run_steps(2);
    assert_eq!(doc(&harness).lighting().sun_elevation, 50.0);
    assert!(harness.query_by_label("Reset Elevation").is_none());
    key(&mut harness, Key::Z, Modifiers::COMMAND);
    harness.run_steps(2);
    assert_eq!(doc(&harness).lighting().sun_elevation, 20.0);
}

/// A section's dot resets the whole section as one undo step, and leaves
/// the other sections' settings alone.
#[test]
fn a_section_resets_from_its_dot() {
    let mut harness = or_skip!(harness());
    light(harness.state_mut(), |l| {
        l.sun = true;
        l.sun_elevation = 20.0;
        l.sun_intensity = 1.0;
        l.exposure = 1.0;
    });
    run_from_palette(&mut harness, "sun");
    harness.run_steps(2);
    harness.get_by_label("Reset Sun section").click();
    harness.run_steps(2);
    let lighting = doc(&harness).lighting().clone();
    let defaults = gw_plugin_api::LightingSettings::default();
    assert!(!lighting.sun);
    assert_eq!(lighting.sun_elevation, defaults.sun_elevation);
    assert_eq!(lighting.sun_intensity, defaults.sun_intensity);
    assert_eq!(lighting.exposure, 1.0, "Exposure isn't the Sun's");
    assert_eq!(
        harness.state().session.history().done_names().last(),
        Some("Reset Sun")
    );
    // At its defaults, the dot is gone.
    assert!(harness.query_by_label("Reset Sun section").is_none());
    key(&mut harness, Key::Z, Modifiers::COMMAND);
    harness.run_steps(2);
    assert_eq!(doc(&harness).lighting().sun_elevation, 20.0);
    assert!(doc(&harness).lighting().sun);
}
