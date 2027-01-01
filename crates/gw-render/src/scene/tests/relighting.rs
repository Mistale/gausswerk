//! Relit splats: the sun's shadows between splats and meshes, and
//! sky occlusion.

use super::*;

/// The sun straight above (casting shadows), and splats relit by it with
/// shadows over the test scenes.
fn relit_under_sun(shadows: bool) -> (Lighting, TestLayers) {
    relit_with(Vec3::Y, shadows, false)
}

#[test]
fn relit_splats_shadow_splats_from_the_sun() {
    let mut cloud = SplatCloud::with_capacity(0, 0);
    splat_sheet(&mut cloud, 1, -2.0, [-6.0, 6.0], [-14.0, -2.0], 0.1);
    splat_roof(&mut cloud);
    let render = |shadows| {
        let (lighting, layers) = relit_under_sun(shadows);
        render_layers(&[], Some(&cloud), &layers, lighting, 1.2, 0)
    };
    let Some(on) = render(true) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let off = render(false).unwrap();
    let (under, aside) = (luma(pixel(&on, 32, 45)), luma(pixel(&on, 12, 45)));
    // The sun is three times the sky's light: in shadow, about half as
    // bright in sRGB-encoded values.
    assert!(under < aside * 0.7, "under the roof {under}, aside {aside}");
    let (under_off, aside_off) = (luma(pixel(&off, 32, 45)), luma(pixel(&off, 12, 45)));
    assert!(
        (under_off - aside_off).abs() < 3.0,
        "without shadows: {under_off} vs {aside_off}"
    );
    assert!((aside - aside_off).abs() < 3.0, "{aside} vs {aside_off}");
}

#[test]
fn sky_occlusion_lets_the_sun_reach_what_saw_little_sky() {
    // Ground under the roof saw little of the overcast sky, so it was
    // captured dark; a low sun from the side still reaches it fully.
    // Knowing how little sky it saw, relighting gives it the sun's whole
    // light relative to that, instead of a share of it.
    let mut cloud = SplatCloud::with_capacity(0, 0);
    splat_sheet(&mut cloud, 1, -2.0, [-6.0, 6.0], [-14.0, -2.0], 0.1);
    // A low roof (0.8 above the ground, still above the camera's view of
    // it): the ground under it sees about a third of the sky.
    splat_sheet(&mut cloud, 1, -1.2, [-1.5, 1.5], [-8.5, -5.5], 0.05);
    let sun = Vec3::new(1.0, 0.3, 0.0);
    let render = |sky_occlusion| {
        let (lighting, layers) = relit_with(sun, true, sky_occlusion);
        render_layers(&[], Some(&cloud), &layers, lighting, 1.2, 0)
    };
    let Some(on) = render(true) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let off = render(false).unwrap();
    let (under, under_off) = (luma(pixel(&on, 32, 45)), luma(pixel(&off, 32, 45)));
    assert!(
        under > under_off + 20.0,
        "under the roof {under}, without {under_off}"
    );
    let (aside, aside_off) = (luma(pixel(&on, 12, 45)), luma(pixel(&off, 12, 45)));
    assert!(
        (aside - aside_off).abs() < 6.0,
        "aside {aside}, without {aside_off}"
    );
}

#[test]
fn relit_splats_match_meshes_into_the_highlights() {
    // A gray mesh quad (left) and a splat wall (right), both facing the
    // camera. Matched once in linear light with "Captured light", they
    // stay matched as the light gets brighter, highlights included:
    // relit splats are tone mapped as meshes are.
    let gray = Material {
        roughness: 1.0,
        base_color: [0.3, 0.3, 0.3, 1.0],
        ..Default::default()
    };
    let quad = quad(-2.0, -0.2, -1.0, 1.0, -6.0, gray);
    let mut cloud = SplatCloud::with_capacity(0, 0);
    splat_sheet(&mut cloud, 2, -6.0, [0.2, 2.0], [-1.0, 1.0], 0.05);
    let sky = environment::irradiance_sh(&default_sky());
    let render = |intensity, tone_mapping, captured_light| {
        let lighting = Lighting {
            environment_intensity: intensity,
            tone_mapping,
            ..Default::default()
        };
        let relight = crate::Relight::new(&lighting, &sky);
        let layers = TestLayers {
            relight: Some(relight),
            splats: vec![LayerParams {
                captured_light,
                ..Default::default()
            }],
            ..Default::default()
        };
        let px = render_layers(&[&quad], Some(&cloud), &layers, lighting, 1.2, 0)?;
        Some((pixel(&px, 20, 32), pixel(&px, 44, 32)))
    };
    let decode = |c: u8| ((f32::from(c) / 255.0 + 0.055) / 1.055).powf(2.4);
    let Some((mesh, splat)) = render(1.0, ToneMapping::None, 1.0) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    // The splat is 99 % opaque over black.
    let captured_light = decode(splat[0]) / 0.99 / decode(mesh[0]);
    for intensity in [1.0, 4.0, 8.0] {
        let (mesh, splat) = render(intensity, ToneMapping::Neutral, captured_light).unwrap();
        assert!(
            (f32::from(mesh[0]) - f32::from(splat[0]) / 0.99).abs() < 4.0,
            "intensity {intensity}: mesh {mesh:?}, splat {splat:?}"
        );
    }
}

#[test]
fn relit_splats_are_black_without_light() {
    // Dark splats with a strong first SH band, as training leaves shadows.
    let mut cloud = SplatCloud::with_capacity(0, 9);
    splat_sheet(&mut cloud, 2, -6.0, [-2.0, 2.0], [-1.0, 1.0], 0.05);
    cloud.sh_rest = gw_core::Rows::with_capacity(9, cloud.len());
    for _ in 0..cloud.len() {
        cloud
            .sh_rest
            .extend([0.0, -0.5, 0.0, 0.0, 0.3, 0.0, 0.0, -0.2, 0.0]);
    }
    let sky = environment::irradiance_sh(&default_sky());
    let render = |intensity| {
        let lighting = Lighting {
            environment_intensity: intensity,
            ..Default::default()
        };
        let layers = TestLayers {
            relight: Some(crate::Relight::new(&lighting, &sky)),
            ..Default::default()
        };
        let px = render_layers(&[], Some(&cloud), &layers, lighting, 1.2, 3)?;
        Some(pixel(&px, 32, 32))
    };
    let Some(lit) = render(1.0) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    assert!(luma(lit) > 40.0, "lit {lit:?}");
    let dark = render(0.0).unwrap();
    assert!(luma(dark) < 1.0, "without light {dark:?}");
}

#[test]
fn relit_splats_shadow_meshes_from_the_sun() {
    let floor = floor(-6.0, 6.0, -14.0, -2.0, -2.0);
    let mut roof = SplatCloud::with_capacity(0, 0);
    splat_roof(&mut roof);
    let render = |shadows| {
        let (lighting, layers) = relit_under_sun(shadows);
        render_layers(&[&floor], Some(&roof), &layers, lighting, 1.2, 0)
    };
    let Some(on) = render(true) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let (under, aside) = (luma(pixel(&on, 32, 45)), luma(pixel(&on, 12, 45)));
    // The white floor is bright enough in the sun for tone mapping to
    // compress it, and the shadow with it.
    assert!(
        under < aside - 15.0,
        "under the roof {under}, aside {aside}"
    );
    // Without relighting or a splat shadow region, meshes keep their own
    // map, of meshes alone.
    let lighting = relit_under_sun(true).0;
    let plain = |lighting| {
        render_layers(
            &[&floor],
            Some(&roof),
            &TestLayers::default(),
            lighting,
            1.2,
            0,
        )
        .unwrap()
    };
    let meshes_only = plain(lighting.clone());
    let (under, aside) = (
        luma(pixel(&meshes_only, 32, 45)),
        luma(pixel(&meshes_only, 12, 45)),
    );
    assert!((under - aside).abs() < 3.0, "{under} vs {aside}");
    // With one, unrelit splats shade meshes too.
    let shaded = plain(Lighting {
        splat_shadow_region: Some((Vec3::new(0.0, -1.0, -8.0), 10.0)),
        ..lighting
    });
    let (under, aside) = (luma(pixel(&shaded, 32, 45)), luma(pixel(&shaded, 12, 45)));
    assert!(
        under < aside - 15.0,
        "unrelit: under the roof {under}, aside {aside}"
    );
}
