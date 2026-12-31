//! Contact shadows: the sky's soft shadows between meshes and splats, the
//! layers' settings for them, and when they're worked out.

use super::*;

// In the contact shadow tests the camera looks down -Z with 1.2 rad FOV
// and the ground is at y = -2: (x, -2, -7) is at pixel (32 + 4.7x, 45).

#[test]
fn contact_shadows_darken_splats_next_to_meshes() {
    // A mesh wall stands on splat ground; the ground just in front of it
    // loses part of its sky, the ground off to the side doesn't.
    let white = Material {
        roughness: 1.0,
        ..Default::default()
    };
    let wall = quad(-1.0, 1.0, -2.0, 0.0, -8.0, white);
    let mut ground = SplatCloud::with_capacity(0, 0);
    splat_sheet(&mut ground, 1, -2.0, [-6.0, 6.0], [-14.0, -2.0], 0.1);
    let Some(on) = render(&[&wall], Some(&ground), contact_lighting(true), 1.2) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let off = render(&[&wall], Some(&ground), contact_lighting(false), 1.2).unwrap();
    // About 15 % less light there: ~7 % in sRGB-encoded values.
    let (near, near_off) = (luma(pixel(&on, 32, 45)), luma(pixel(&off, 32, 45)));
    assert!(
        near < near_off * 0.96,
        "near the wall {near}, without {near_off}"
    );
    let (aside, aside_off) = (luma(pixel(&on, 12, 45)), luma(pixel(&off, 12, 45)));
    assert!(
        (aside - aside_off).abs() < 2.0,
        "aside {aside}, without {aside_off}"
    );
}

#[test]
fn walls_under_eaves_keep_their_bounce_light() {
    // A splat wall under a splat eave, with a mesh porch roof below the
    // eave in front: the wall under the eave saw little sky, and the roof
    // blocks most of that, but its light from below (ground, bounce) is
    // left. It darkens some, not to black.
    let roof = floor(-6.0, 6.0, -7.5, -3.0, 0.9);
    // Front and back walls, and a roof over them that sticks out 1.5 at
    // the front.
    let mut house = SplatCloud::with_capacity(0, 0);
    splat_sheet(&mut house, 2, -9.0, [-8.0, 8.0], [-2.0, 1.0], 0.1);
    splat_sheet(&mut house, 2, -13.0, [-8.0, 8.0], [-2.0, 1.0], 0.1);
    splat_sheet(&mut house, 1, 1.0, [-8.0, 8.0], [-13.0, -7.5], 0.1);
    let Some(on) = render(&[&roof], Some(&house), contact_lighting(true), 1.2) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let off = render(&[&roof], Some(&house), contact_lighting(false), 1.2).unwrap();
    // (0, 0.5, -9), under the eave.
    let (under, under_off) = (luma(pixel(&on, 32, 29)), luma(pixel(&off, 32, 29)));
    assert!(
        under < under_off * 0.97 && under > under_off * 0.7,
        "under the eave {under}, without {under_off}"
    );
    // Lower down, (0, -0.5, -9), the wall saw more sky, which the roof
    // blocks: no darker under the eave than there.
    let lower = luma(pixel(&on, 32, 34));
    assert!(under >= lower, "under the eave {under}, lower {lower}");
}

/// Each splat's contact shadow darkening (0–255) once a run over
/// `scenes` (seen as the contact shadow tests see them) is done.
fn contact_shade(
    scenes: &[&MeshScene],
    cloud: &SplatCloud,
    layers: &TestLayers,
    lighting: Lighting,
) -> Option<Vec<u8>> {
    let (device, queue) = device()?;
    let mut scene = SceneRenderer::new(&device, &queue, FORMAT);
    scene.sync_meshes(&device, &queue, scenes.iter().copied(), &[]);
    let renderer = SplatRenderer::new(&device, FORMAT);
    let mut gpu = renderer.upload(&device, &queue, cloud).unwrap();
    let n = cloud.len();
    let layer_of = match layers.layer_of.is_empty() {
        true => vec![0; n],
        false => layers.layer_of.clone(),
    };
    gpu.write_state(&queue, &vec![SplatState::default(); n], &layer_of, &[0..n]);
    let mut draws = Vec::new();
    for s in scenes {
        collect_draws(s, &layers.mesh, &mut draws);
    }
    let proj = glam::camera::rh::proj::directx::perspective(1.2, 1.0, 0.1, 100.0);
    let frame = SceneFrame {
        view: Mat4::IDENTITY,
        proj,
        viewport_px: [SIZE as f32; 2],
        draws,
        lighting,
        pick: None,
        highlights: Vec::new(),
        selection_color: crate::DEFAULT_SELECTION_COLOR,
        depth_range: None,
        geometry: Default::default(),
        interacting: false,
    };
    let splat_frame = splat_frame(proj, layers, 0, true);
    loop {
        let mut encoder = device.create_command_encoder(&Default::default());
        let busy = scene.update_contact_shadows(
            &device,
            &queue,
            &mut encoder,
            &frame,
            Some((&renderer, &mut gpu)),
            &splat_frame,
        );
        queue.submit([encoder.finish()]);
        if !busy {
            break;
        }
    }
    let words = gw_gpu::testing::read_u32s(&device, &queue, &gpu.contact_shade, n.div_ceil(4));
    Some(
        (0..n)
            .map(|i| (words[i / 4] >> (8 * (i % 4))) as u8)
            .collect(),
    )
}

#[test]
fn contact_shadows_even_out_over_neighbours() {
    // Ground splats in front of a mesh wall, every other one tilted 60°
    // (a capture's splats face every which way): the tilted ones weigh
    // the low directions the wall blocks more, but they and their flat
    // neighbours get the same darkening.
    let white = Material {
        roughness: 1.0,
        ..Default::default()
    };
    let wall = quad(-1.0, 1.0, -2.0, 0.0, -8.0, white);
    let mut ground = SplatCloud::with_capacity(0, 0);
    // Denser than the maps' texels, as captures are.
    splat_sheet(&mut ground, 1, -2.0, [-1.0, 1.0], [-7.98, -6.5], 0.02);
    let half = 30f32.to_radians();
    for r in ground.rotations.iter_mut().skip(1).step_by(2) {
        *r = [half.cos(), half.sin(), 0.0, 0.0];
    }
    let Some(shade) = contact_shade(
        &[&wall],
        &ground,
        &TestLayers::default(),
        contact_lighting(true),
    ) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    // Within 1 in front of the wall.
    let (mut flat, mut tilted) = (Vec::new(), Vec::new());
    for (k, p) in ground.positions.iter().enumerate() {
        if p[0].abs() < 0.8 && p[2] > -7.95 && p[2] < -7.0 {
            let side = if k % 2 == 0 { &mut flat } else { &mut tilted };
            side.push(f32::from(shade[k]));
        }
    }
    let mean = |v: &[f32]| v.iter().sum::<f32>() / v.len() as f32;
    let (flat, tilted) = (mean(&flat), mean(&tilted));
    assert!(flat > 10.0, "flat {flat}");
    assert!(
        (tilted - flat).abs() < 0.1 * flat,
        "flat {flat}, tilted {tilted}"
    );
}

#[test]
fn translucent_splats_cast_shadows_together() {
    // A wall of splats that are each only 30 % opaque, but overlap into
    // a nearly opaque surface (as captured walls often are): it shades the
    // floor about as much as a wall of opaque splats does.
    let floor = floor(-6.0, 6.0, -14.0, -2.0, -2.0);
    let darkening = |opacity: f32| {
        let mut wall = SplatCloud::with_capacity(0, 0);
        splat_sheet(&mut wall, 2, -8.0, [-1.0, 1.0], [-2.0, 0.0], 0.05);
        // Stored before the sigmoid.
        wall.opacities.fill((opacity / (1.0 - opacity)).ln());
        let on = render(&[&floor], Some(&wall), contact_lighting(true), 1.2)?;
        let off = render(&[&floor], Some(&wall), contact_lighting(false), 1.2)?;
        Some(luma(pixel(&off, 32, 45)) - luma(pixel(&on, 32, 45)))
    };
    let Some(opaque) = darkening(0.99) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let translucent = darkening(0.3).unwrap();
    assert!(opaque > 5.0, "{opaque}");
    assert!(translucent > 0.7 * opaque, "{translucent} vs {opaque}");
}

#[test]
fn contact_shadows_darken_meshes_next_to_splats() {
    // A splat wall stands on a mesh floor: the floor in front of it is
    // darker than off to the side, which isn't changed.
    let floor = floor(-6.0, 6.0, -14.0, -2.0, -2.0);
    let mut wall = SplatCloud::with_capacity(0, 0);
    splat_sheet(&mut wall, 2, -8.0, [-1.0, 1.0], [-2.0, 0.0], 0.05);
    let Some(on) = render(&[&floor], Some(&wall), contact_lighting(true), 1.2) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let off = render(&[&floor], Some(&wall), contact_lighting(false), 1.2).unwrap();
    let (near, aside) = (luma(pixel(&on, 32, 45)), luma(pixel(&on, 12, 45)));
    assert!(near < aside * 0.93, "near the wall {near}, aside {aside}");
    let aside_off = luma(pixel(&off, 12, 45));
    assert!(
        (aside - aside_off).abs() < aside * 0.05,
        "{aside} vs {aside_off}"
    );
}

#[test]
fn contact_shadows_leave_occlusion_by_splats_alone() {
    // Splat ground with a splat wall on it: the capture has their
    // occlusion already, so contact shadows don't add any. A mesh floor
    // under the ground (hidden by it, blocking nothing above) makes them run.
    let floor = floor(-6.0, 6.0, -14.0, -2.0, -2.5);
    let mut splats = SplatCloud::with_capacity(0, 0);
    splat_sheet(&mut splats, 1, -2.0, [-6.0, 6.0], [-14.0, -2.0], 0.1);
    splat_sheet(&mut splats, 2, -8.0, [-1.0, 1.0], [-2.0, 0.0], 0.05);
    let Some(on) = render(&[&floor], Some(&splats), contact_lighting(true), 1.2) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let off = render(&[&floor], Some(&splats), contact_lighting(false), 1.2).unwrap();
    for x in [12, 32] {
        let (a, b) = (luma(pixel(&on, x, 45)), luma(pixel(&off, x, 45)));
        assert!((a - b).abs() < 2.0, "at {x}: {a} vs {b}");
    }
}

/// A layer with these contact shadow settings.
fn contact_layer(casts: bool, receives: bool, captured: bool) -> LayerParams {
    LayerParams {
        contact_shadows: gw_core::ContactShadowSettings {
            casts,
            receives,
            captured,
        },
        ..Default::default()
    }
}

#[test]
fn contact_shadow_layer_settings() {
    // Luma in front of the wall, with contact shadows on and off.
    let near = |scenes: &[&MeshScene], splats: &SplatCloud, layers: &TestLayers| {
        let on = render_layers(scenes, Some(splats), layers, contact_lighting(true), 1.2, 0)?;
        let off = render_layers(
            scenes,
            Some(splats),
            layers,
            contact_lighting(false),
            1.2,
            0,
        )?;
        Some((luma(pixel(&on, 32, 45)), luma(pixel(&off, 32, 45))))
    };
    let mut ground = SplatCloud::with_capacity(0, 0);
    splat_sheet(&mut ground, 1, -2.0, [-6.0, 6.0], [-14.0, -2.0], 0.1);
    let ground_count = ground.len();

    // A splat wall added to the capture (not captured with it) shades
    // the captured ground like a mesh wall would. A mesh floor under the
    // ground makes contact shadows run.
    let below = floor(-6.0, 6.0, -14.0, -2.0, -2.5);
    let mut splats = ground.clone();
    splat_sheet(&mut splats, 2, -8.0, [-1.0, 1.0], [-2.0, 0.0], 0.05);
    let mut layers = TestLayers {
        splats: vec![LayerParams::default(), contact_layer(true, true, false)],
        layer_of: (0..splats.len())
            .map(|i| (i >= ground_count) as u16)
            .collect(),
        ..Default::default()
    };
    let Some((on, off)) = near(&[&below], &splats, &layers) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    assert!(on < off * 0.96, "added wall: {on} vs {off}");
    // Ground that doesn't receive stays as it is.
    layers.splats[0] = contact_layer(true, false, true);
    let (on, off) = near(&[&below], &splats, &layers).unwrap();
    assert!((on - off).abs() < 2.0, "not receiving: {on} vs {off}");
    // Nor does a wall that doesn't cast shade it.
    layers.splats = vec![LayerParams::default(), contact_layer(false, true, false)];
    let (on, off) = near(&[&below], &splats, &layers).unwrap();
    assert!((on - off).abs() < 2.0, "not casting: {on} vs {off}");

    // A mesh wall that doesn't cast leaves the ground alone too.
    let wall = quad(-1.0, 1.0, -2.0, 0.0, -8.0, Material::default());
    let layers = TestLayers {
        mesh: contact_layer(false, true, true),
        ..Default::default()
    };
    let (on, off) = near(&[&wall, &below], &ground, &layers).unwrap();
    assert!((on - off).abs() < 2.0, "mesh not casting: {on} vs {off}");

    // A mesh floor that doesn't receive keeps its light by a splat wall.
    let mesh_floor = floor(-6.0, 6.0, -14.0, -2.0, -2.0);
    let mut wall = SplatCloud::with_capacity(0, 0);
    splat_sheet(&mut wall, 2, -8.0, [-1.0, 1.0], [-2.0, 0.0], 0.05);
    let layers = TestLayers {
        mesh: contact_layer(true, false, true),
        ..Default::default()
    };
    let (on, off) = near(&[&mesh_floor], &wall, &layers).unwrap();
    assert!((on - off).abs() < 2.0, "mesh not receiving: {on} vs {off}");
}

#[test]
fn added_splats_shade_a_capture_without_meshes() {
    // A splat wall added to captured splat ground, and no mesh: the ground in
    // front of it gets darker, off to the side it doesn't.
    let mut splats = SplatCloud::with_capacity(0, 0);
    splat_sheet(&mut splats, 1, -2.0, [-6.0, 6.0], [-14.0, -2.0], 0.1);
    let ground_count = splats.len();
    splat_sheet(&mut splats, 2, -8.0, [-1.0, 1.0], [-2.0, 0.0], 0.05);
    let layers = TestLayers {
        splats: vec![LayerParams::default(), contact_layer(true, true, false)],
        layer_of: (0..splats.len())
            .map(|i| (i >= ground_count) as u16)
            .collect(),
        ..Default::default()
    };
    let lit = |added_splats| {
        let lighting = Lighting {
            added_splats,
            ..contact_lighting(true)
        };
        render_layers(&[], Some(&splats), &layers, lighting, 1.2, 0)
    };
    let wall = (Vec3::new(-1.0, -2.0, -8.0), Vec3::new(1.0, 0.0, -8.0));
    let Some(on) = lit(vec![wall]) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let off = lit(Vec::new()).unwrap();
    let (near, near_off) = (luma(pixel(&on, 32, 45)), luma(pixel(&off, 32, 45)));
    assert!(near < near_off * 0.96, "near {near}, without {near_off}");
    let (aside, aside_off) = (luma(pixel(&on, 12, 45)), luma(pixel(&off, 12, 45)));
    assert!(
        (aside - aside_off).abs() < 2.0,
        "aside {aside}, without {aside_off}"
    );
}

#[test]
fn an_added_layer_does_not_shade_itself() {
    // A splat shed (front, back and roof) added to captured ground. Half the
    // sky above its front is behind it, but its colors have that already:
    // only what stands around it darkens it.
    let mut splats = SplatCloud::with_capacity(0, 0);
    splat_sheet(&mut splats, 1, -2.0, [-3.0, 3.0], [-11.0, -5.0], 0.05);
    let ground = 0..splats.len();
    splat_sheet(&mut splats, 2, -7.0, [-1.0, 1.0], [-2.0, 0.0], 0.05);
    let front = ground.end..splats.len();
    splat_sheet(&mut splats, 2, -9.0, [-1.0, 1.0], [-2.0, 0.0], 0.05);
    splat_sheet(&mut splats, 1, 0.0, [-1.0, 1.0], [-9.0, -7.0], 0.05);
    let shed = ground.end..splats.len();
    // A wall close to its front, of a layer to choose.
    splat_sheet(&mut splats, 2, -6.5, [-1.0, 1.0], [-2.0, 1.0], 0.05);
    let wall = shed.end..splats.len();

    let added = contact_layer(true, true, false);
    let shade = |scenes: &[&MeshScene], wall_layer: LayerParams| {
        let layers = TestLayers {
            splats: vec![LayerParams::default(), added.clone(), wall_layer],
            layer_of: (0..splats.len())
                .map(|i| (i >= shed.start) as u16 + (i >= wall.start) as u16)
                .collect(),
            ..Default::default()
        };
        let lighting = Lighting {
            added_splats: vec![(Vec3::new(-1.0, -2.0, -9.0), Vec3::new(1.0, 1.0, -6.5))],
            ..contact_lighting(true)
        };
        contact_shade(scenes, &splats, &layers, lighting)
    };
    let mean = |shade: &[u8], of: &std::ops::Range<usize>| {
        let sum: f32 = shade[of.clone()].iter().map(|&s| f32::from(s)).sum();
        sum / of.len() as f32
    };
    let hidden = LayerParams {
        visible: false,
        ..Default::default()
    };
    let Some(alone) = shade(&[], hidden.clone()) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let by_captured = shade(&[], LayerParams::default()).unwrap();
    let by_added = shade(&[], added.clone()).unwrap();
    let mesh_wall = quad(-1.0, 1.0, -2.0, 1.0, -6.5, Material::default());
    let by_mesh = shade(&[&mesh_wall], hidden).unwrap();
    let of_front = [&alone, &by_captured, &by_added, &by_mesh].map(|s| mean(s, &front));
    let (of_shed, of_ground) = (mean(&alone, &shed), mean(&alone, &ground));
    eprintln!("front {of_front:?}, shed alone {of_shed}, ground {of_ground}");
    assert!(of_shed < 2.0, "the shed darkens itself: {of_shed}");
    assert!(of_ground > 5.0, "the shed leaves the ground: {of_ground}");
    // The wall shades it as much whatever it's made of.
    let [_, others @ ..] = of_front;
    assert!(others.iter().all(|&s| s > 40.0), "{of_front:?}");
    assert!(
        others
            .iter()
            .all(|&s| (s - others[2]).abs() < 0.15 * others[2]),
        "{of_front:?}"
    );
}

#[test]
fn casters_far_apart_are_shaded_as_finely_as_alone() {
    // A splat shed added to captured ground, then with others far away, of
    // which one more than there can be clusters.
    let mut splats = SplatCloud::with_capacity(0, 0);
    splat_sheet(&mut splats, 1, -2.0, [-3.0, 3.0], [-11.0, -5.0], 0.05);
    let ground = splats.len();
    let shed = |splats: &mut SplatCloud, x: f32| {
        splat_sheet(splats, 2, -7.0, [x - 1.0, x + 1.0], [-2.0, 0.0], 0.05);
        splat_sheet(splats, 1, 0.0, [x - 1.0, x + 1.0], [-9.0, -7.0], 0.05);
        let lo = Vec3::new(x - 1.0, -2.0, -9.0);
        (lo, lo + Vec3::new(2.0, 2.0, 2.0))
    };
    let boxes = [0.0, 60.0, -150.0, 400.0, 420.0].map(|x| shed(&mut splats, x));
    let layers = TestLayers {
        splats: vec![LayerParams::default(), contact_layer(true, true, false)],
        layer_of: (0..splats.len()).map(|i| (i >= ground) as u16).collect(),
        ..Default::default()
    };
    let shade = |count: usize| {
        let lighting = Lighting {
            added_splats: boxes[..count].to_vec(),
            ..contact_lighting(true)
        };
        contact_shade(&[], &splats, &layers, lighting)
    };
    let Some(alone) = shade(1) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let mean =
        |shade: &[u8]| shade[..ground].iter().map(|&s| f32::from(s)).sum::<f32>() / ground as f32;
    assert!(mean(&alone) > 10.0, "{}", mean(&alone));
    for count in 2..=boxes.len() {
        let together = shade(count).unwrap();
        // Splat by splat: a coarser map smears the shadow's edges.
        let off = (alone.iter().zip(&together).take(ground))
            .map(|(&a, &b)| f32::from(a.abs_diff(b)))
            .sum::<f32>()
            / ground as f32;
        eprintln!("{count} sheds: {off} off, of {}", mean(&alone));
        // From three on, the maps are smaller.
        assert!(off < 0.1 * mean(&alone), "{count} sheds: {off} off");
    }
}

#[test]
fn meshes_far_apart_are_shaded_as_finely_as_alone() {
    // A mesh porch over a mesh floor, alone and with another far away.
    let ground = floor(-3.0, 3.0, -11.0, -5.0, -2.0);
    let porch = floor(-1.0, 1.0, -9.0, -7.0, -1.0);
    let far = floor(200.0, 202.0, -9.0, -7.0, -1.0);
    let shot = |scenes: &[&MeshScene], on| render(scenes, None, contact_lighting(on), 1.2);
    let Some(alone) = shot(&[&ground, &porch], true) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let off = shot(&[&ground, &porch], false).unwrap();
    let both = shot(&[&ground, &porch, &far], true).unwrap();
    let difference = |a: &[[u8; 4]], b: &[[u8; 4]]| {
        let pairs = a.iter().zip(b);
        pairs.map(|(&a, &b)| (luma(a) - luma(b)).abs()).sum::<f32>() / a.len() as f32
    };
    let (shadow, change) = (difference(&alone, &off), difference(&alone, &both));
    eprintln!("the shadow changes pixels by {shadow}, the far porch by {change}");
    assert!(shadow > 0.5, "{shadow}");
    assert!(change < 0.05 * shadow, "{change} of {shadow}");
}

#[test]
fn reach_limits_what_shades() {
    // An added deck, and a tall captured wall 4 behind it (about 3 of its
    // sizes): only a reach that gets there lets the wall shade the deck.
    let mut splats = SplatCloud::with_capacity(0, 0);
    splat_sheet(&mut splats, 2, -13.0, [-6.0, 6.0], [-2.0, 6.0], 0.1);
    let wall = splats.len();
    splat_sheet(&mut splats, 1, -1.0, [-1.0, 1.0], [-9.0, -7.0], 0.05);
    let layers = TestLayers {
        splats: vec![LayerParams::default(), contact_layer(true, true, false)],
        layer_of: (0..splats.len()).map(|i| (i >= wall) as u16).collect(),
        ..Default::default()
    };
    let deck = |reach| {
        let lighting = Lighting {
            added_splats: vec![(Vec3::new(-1.0, -1.0, -9.0), Vec3::new(1.0, -1.0, -7.0))],
            contact_shadows: Some(ContactShadows {
                reach,
                ..Default::default()
            }),
            ..Default::default()
        };
        let shade = contact_shade(&[], &splats, &layers, lighting)?;
        let of = &shade[wall..];
        Some(of.iter().map(|&s| f32::from(s)).sum::<f32>() / of.len() as f32)
    };
    let reaches = [0.0, 1.0, 2.0, 3.0, 4.0, 6.0, 8.0, 16.0];
    let Some(shades) = reaches.map(deck).into_iter().collect::<Option<Vec<f32>>>() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    eprintln!("{reaches:?}: {shades:?}");
    assert!(shades[1] < 2.0, "{shades:?}");
    assert!(shades[6] > 20.0, "{shades:?}");
    assert!(shades.windows(2).all(|w| w[1] >= w[0] - 0.5), "{shades:?}");
}

#[test]
fn floors_under_a_roof_are_shaded_evenly() {
    // A mesh porch: a floor that sees the sky only low between a roof and a
    // fence of slats. Few of the sky's directions get in, and none of them may
    // draw the slats' outline on the floor.
    let floor_mesh = floor(-5.0, 5.0, -13.0, -3.0, -2.0);
    let roof = floor(-5.0, 5.0, -13.0, -3.0, 1.0);
    let slats: Vec<MeshScene> = (0..13)
        .map(|i| -4.8 + i as f32 * 0.8)
        .map(|x| quad(x, x + 0.4, -2.0, -0.5, -13.0, Material::default()))
        .collect();
    let mut scenes = vec![&floor_mesh, &roof];
    scenes.extend(&slats);
    let Some(on) = render(&scenes, None, contact_lighting(true), 1.2) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let off = render(&scenes, None, contact_lighting(false), 1.2).unwrap();
    // The share of light left, on the floor inside its edges.
    let left = |x, y| luma(pixel(&on, x, y)) / luma(pixel(&off, x, y));
    let (mut rough, mut mean, mut count) = (0.0, 0.0, 0.0);
    for y in 42..50 {
        for x in 18..46 {
            // What it's off by from halfway between those three pixels away.
            rough += (left(x, y) - 0.5 * (left(x - 3, y) + left(x + 3, y))).abs();
            mean += left(x, y);
            count += 1.0;
        }
    }
    let (rough, mean) = (rough / count, mean / count);
    eprintln!("light left {mean}, uneven by {rough}");
    assert!(mean < 0.8, "the roof shades the floor: {mean}");
    // 0.007; with one set of directions 0.010.
    assert!(rough < 0.0085, "{rough}");
}

/// Times contact shadow frames on a big scene: a porch-sized box on a
/// 1 km square of ground splats (`GAUSSWERK_TEST_SPLATS_N`, default 4M).
/// `cargo test --release -p gw-render -- --ignored --nocapture contact_shadow_timing`
#[test]
#[ignore]
fn contact_shadow_timing() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let n: usize = std::env::var("GAUSSWERK_TEST_SPLATS_N")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(4_000_000);
    let side = (n as f32).sqrt() as usize;
    let spacing = 1000.0 / side as f32;
    let mut cloud = SplatCloud::with_capacity(side * side, 0);
    splat_sheet(
        &mut cloud,
        1,
        0.0,
        [-500.0, -500.0 + spacing * (side - 1) as f32],
        [-500.0, -500.0 + spacing * (side - 1) as f32],
        spacing,
    );
    let porch = floor(-3.0, 3.0, -2.0, 2.0, 3.0);
    let renderer = SplatRenderer::new(&device, FORMAT);
    let mut gpu = renderer.upload(&device, &queue, &cloud).unwrap();
    let count = cloud.len();
    gpu.write_state(
        &queue,
        &vec![SplatState::default(); count],
        &vec![0; count],
        &[0..count],
    );
    let mut scene = SceneRenderer::new(&device, &queue, FORMAT);
    scene.sync_meshes(&device, &queue, [&porch].into_iter(), &[]);
    let mut draws = Vec::new();
    collect_draws(&porch, &LayerParams::default(), &mut draws);
    let frame = SceneFrame {
        view: Mat4::IDENTITY,
        proj: glam::camera::rh::proj::directx::perspective(1.0, 1.0, 0.1, 100.0),
        viewport_px: [SIZE as f32; 2],
        draws,
        lighting: contact_lighting(true),
        pick: None,
        highlights: Vec::new(),
        selection_color: crate::DEFAULT_SELECTION_COLOR,
        depth_range: None,
        geometry: Default::default(),
        interacting: false,
    };
    let splat_frame = FrameParams {
        view: frame.view,
        proj: frame.proj,
        viewport_px: frame.viewport_px,
        max_sh_degree: 0,
        mip_filter: false,
        selection: None,
        selection_preview: None,
        tints: Default::default(),
        ghost_cut: None,
        tint_locked: false,
        layers: vec![LayerParams::default()],
        selection_transform: None,
        selection_lattice: None,
        selection_soft: None,
        pick: None,
        depth_range: None,
        recolor: None,
        tint_selected: true,
        selection_color: crate::DEFAULT_SELECTION_COLOR,
        only_selected: false,
        rings: false,
        mesh_occlusion: true,
        exposure: 1.0,
        relight: None,
        grid_plane: None,
        colors: None,
    };
    // Taking `scene` and `gpu` as arguments (not capturing them) leaves them
    // free to use between runs.
    let run = |scene: &mut SceneRenderer, gpu: &mut crate::GpuSplats| {
        let mut times = Vec::new();
        loop {
            let start = std::time::Instant::now();
            let mut encoder = device.create_command_encoder(&Default::default());
            let busy = scene.update_contact_shadows(
                &device,
                &queue,
                &mut encoder,
                &frame,
                Some((&renderer, &mut *gpu)),
                &splat_frame,
            );
            queue.submit([encoder.finish()]);
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            times.push(start.elapsed().as_secs_f64() * 1e3);
            if !busy {
                break times;
            }
        }
    };
    // The first run also compiles and allocates.
    run(&mut scene, &mut gpu);
    // What a frame costs anyway (high if other programs use the GPU).
    let mut empty: Vec<f64> = (0..9)
        .map(|_| {
            let start = std::time::Instant::now();
            let encoder = device.create_command_encoder(&Default::default());
            queue.submit([encoder.finish()]);
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            start.elapsed().as_secs_f64() * 1e3
        })
        .collect();
    empty.sort_by(f64::total_cmp);
    eprintln!("an empty submission: median {:.1} ms", empty[4]);
    // An edit of the splats starts over (selecting them doesn't).
    gpu.write_splats(&queue, &cloud, &[0..count]);
    let times = run(&mut scene, &mut gpu);
    let total: f64 = times.iter().sum();
    eprintln!(
        "{count} splats: {} frames, first {:.1} ms, then {:.1}–{:.1} ms, {total:.0} ms in all",
        times.len(),
        times[0],
        times[1..].iter().copied().fold(f64::INFINITY, f64::min),
        times[1..].iter().copied().fold(0.0, f64::max),
    );
}

#[test]
fn contact_shadows_light_meshes_from_the_open_sky() {
    // A tall mesh wall along the floor's +X side blocks the sky there.
    // Under a sky bright towards +X the floor next to it loses more than
    // under the same sky turned around: the light it still gets comes
    // from the open side (bent normals), not evenly from everywhere.
    let floor = floor(-6.0, 6.0, -14.0, -2.0, -2.0);
    let white = Material {
        roughness: 1.0,
        double_sided: true,
        ..Default::default()
    };
    let p = Primitive::new(
        vec![
            [1.0, -2.0, -2.0],
            [1.0, -2.0, -14.0],
            [1.0, 4.0, -14.0],
            [1.0, 4.0, -2.0],
        ],
        None,
        vec![0, 1, 2, 0, 2, 3],
        Arc::new(white),
    );
    let wall = MeshScene::single(Mesh::new("wall", vec![p]));
    let shot = |environment, on| {
        let layers = TestLayers {
            environment: Some(environment),
            ..Default::default()
        };
        render_layers(
            &[&floor, &wall],
            None,
            &layers,
            contact_lighting(on),
            1.2,
            0,
        )
    };
    // At x = 0.4, by the wall.
    let at = |pixels: &[[u8; 4]]| luma(pixel(pixels, 34, 45));
    let Some(blocked_bright) = shot(split_sky(0.8, 0.08), true) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let open_bright = shot(split_sky(0.08, 0.8), true).unwrap();
    let (blocked_bright, open_bright) = (at(&blocked_bright), at(&open_bright));
    // Without contact shadows the floor can't tell the skies apart.
    let a = at(&shot(split_sky(0.8, 0.08), false).unwrap());
    let b = at(&shot(split_sky(0.08, 0.8), false).unwrap());
    eprintln!("bright side blocked {blocked_bright}, open {open_bright}; off {a} / {b}");
    assert!((a - b).abs() < 2.0, "{a} vs {b}");
    assert!(
        open_bright > blocked_bright * 1.15,
        "{open_bright} vs {blocked_bright}"
    );
}

#[test]
fn contact_shadows_wait_for_a_drag_to_stop() {
    let Some((device, queue)) = device() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let ground = floor(-6.0, 6.0, -14.0, -2.0, -2.0);
    let porch = floor(-1.0, 1.0, -9.0, -7.0, -1.0);
    let mut scene = SceneRenderer::new(&device, &queue, FORMAT);
    scene.sync_meshes(&device, &queue, [&ground, &porch].into_iter(), &[]);
    let mut draws = Vec::new();
    collect_draws(&ground, &LayerParams::default(), &mut draws);
    collect_draws(&porch, &LayerParams::default(), &mut draws);
    let proj = glam::camera::rh::proj::directx::perspective(1.2, 1.0, 0.1, 100.0);
    let mut frame = SceneFrame {
        view: Mat4::IDENTITY,
        proj,
        viewport_px: [SIZE as f32; 2],
        draws,
        lighting: contact_lighting(true),
        pick: None,
        highlights: Vec::new(),
        selection_color: crate::DEFAULT_SELECTION_COLOR,
        depth_range: None,
        geometry: Default::default(),
        interacting: false,
    };
    let splat_frame = splat_frame(proj, &TestLayers::default(), 0, true);
    let batch = crate::splat::contact_shadows::MAX_BATCH;
    let step = |scene: &mut SceneRenderer, frame: &SceneFrame| {
        let mut encoder = device.create_command_encoder(&Default::default());
        let busy =
            scene.update_contact_shadows(&device, &queue, &mut encoder, frame, None, &splat_frame);
        queue.submit([encoder.finish()]);
        busy
    };
    // The porch is dragged: it moves every frame. The first frame starts
    // a run; the others only start it over, without working on it.
    for k in 0..5 {
        frame.draws[1].model = Mat4::from_translation(Vec3::X * 0.1 * k as f32);
        assert!(step(&mut scene, &frame));
        assert_eq!(
            scene.contact_shadows.done,
            if k == 0 { batch } else { 0 },
            "frame {k}"
        );
    }
    // Held still, but not let go of: it waits, and asks to be called again.
    frame.interacting = true;
    for _ in 0..5 {
        assert!(step(&mut scene, &frame));
        assert_eq!(scene.contact_shadows.done, 0);
    }
    // Let go: the run goes through.
    frame.interacting = false;
    let mut frames = 1;
    while step(&mut scene, &frame) {
        frames += 1;
    }
    let directions = scene.contact_shadows.total();
    assert_eq!(frames, directions.div_ceil(batch));
    assert_eq!(scene.contact_shadows.done, directions);
}
