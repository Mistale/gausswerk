//! Baking lit meshes into splats, and the bake's views of the meshes, against
//! the mesh pass.

use std::sync::Arc;

use glam::{Mat4, Vec3};
use gw_core::color::srgb_to_linear;
use gw_core::encoding::SH_C0;
use gw_core::environment::HdrImage;
use gw_core::mesh::{Material, Mesh, MeshScene, Primitive};
use gw_core::{SplatCloud, SplatState};
use gw_gpu::testing::device;
use gw_gpu_train::MeshView;
use gw_render::scene::testing::*;
use gw_render::scene::{Sun, collect_draws};
use gw_render::{ContactShadows, LayerParams, SplatRenderer};

use super::*;

/// Peak signal-to-noise ratio of RGB over the pixels at least `margin`
/// from the edge, in dB.
fn psnr(a: &[[u8; 4]], b: &[[u8; 4]], margin: u32) -> f64 {
    let (mut sum, mut n) = (0.0f64, 0usize);
    for y in margin..SIZE - margin {
        for x in margin..SIZE - margin {
            let (p, q) = (pixel(a, x, y), pixel(b, x, y));
            for c in 0..3 {
                sum += (f64::from(p[c]) - f64::from(q[c])).powi(2);
                n += 1;
            }
        }
    }
    10.0 * (255.0f64.powi(2) / (sum / n as f64).max(1e-9)).log10()
}

/// Bakes `scene` with the default settings; it and `others` cast shadows.
fn bake(
    scene: &MeshScene,
    others: &[&MeshScene],
    lighting: &Lighting,
    spacing: f32,
) -> Option<SplatCloud> {
    bake_with(
        scene,
        others,
        lighting,
        spacing,
        &BakeSettings::default(),
        None,
        None,
    )
}

/// [`bake`] with `settings`, lit by `environment` instead of the default
/// sky, among `splats` (in one layer, casting contact shadows) if given.
fn bake_with(
    scene: &MeshScene,
    others: &[&MeshScene],
    lighting: &Lighting,
    spacing: f32,
    settings: &BakeSettings,
    environment: Option<&HdrImage>,
    splats: Option<&SplatCloud>,
) -> Option<SplatCloud> {
    let (device, queue) = device()?;
    let mut renderer = SceneRenderer::new(&device, &queue, FORMAT);
    if environment.is_some() {
        renderer.set_environment(&device, &queue, environment);
    }
    let all: Vec<&MeshScene> = std::iter::once(scene)
        .chain(others.iter().copied())
        .collect();
    renderer.sync_meshes(&device, &queue, all.iter().copied(), &[]);
    let mut draws = Vec::new();
    let layer = LayerParams::default();
    for s in &all {
        collect_draws(s, &layer, &mut draws);
    }
    let placement = gw_core::bake::place(scene, layer.model, spacing);
    let splat_renderer = SplatRenderer::new(&device, FORMAT);
    let mut gpu_splats = splats.map(|cloud| {
        let mut gpu = splat_renderer.upload(&device, &queue, cloud).unwrap();
        let n = cloud.len();
        gpu.write_state(
            &queue,
            &vec![SplatState::default(); n],
            &vec![0; n],
            &[0..n],
        );
        gpu
    });
    let frame = splat_frame(Mat4::IDENTITY, &TestLayers::default(), 0, false);
    let cloud = Baker::default().bake(
        &device,
        &queue,
        &mut renderer,
        BakeInput {
            placement,
            layer: &layer,
            shadow_casters: &draws,
            lighting,
            settings,
            views: &[],
            drawn: &[],
            splats: gpu_splats.as_mut().map(|splats| ShownSplats {
                renderer: &splat_renderer,
                splats,
                frame: &frame,
            }),
        },
    );
    Some(cloud.expect("bake").cloud)
}

/// A wall filling the test camera's view (z = -5), with a smooth colored
/// texture.
fn noise_wall(metallic: f32, roughness: f32) -> MeshScene {
    use gw_core::mesh::{Texture, TextureRef};
    let mut rng = 0x1234_5678u32;
    let mut pixels = Vec::new();
    for _ in 0..16 {
        for _ in 0..3 {
            rng = rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            pixels.push((rng >> 24) as u8);
        }
        pixels.push(255);
    }
    let material = Material {
        base_color_texture: Some(TextureRef::new(Arc::new(Texture::new(
            "noise", 4, 4, pixels,
        )))),
        metallic,
        roughness,
        ..Default::default()
    };
    let mut wall = quad(-6.0, 6.0, -6.0, 6.0, -5.0, material);
    {
        let mesh = Arc::get_mut(wall.nodes[0].mesh.as_mut().unwrap()).unwrap();
        mesh.primitives[0].uvs[0] = Some(vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]]);
    }
    wall
}

/// PSNR of baked splats against the mesh they were baked from, rendered
/// from the same camera, with SH up to degree 3 and DC only. The mesh is
/// a wall filling the view with a smooth colored texture.
fn bake_psnr(metallic: f32, roughness: f32, lighting: Lighting) -> Option<(f64, f64)> {
    let wall = noise_wall(metallic, roughness);
    let mesh = render(&[&wall], None, lighting.clone(), 1.0)?;
    // About 3 splats per pixel across.
    let cloud = bake(&wall, &[], &lighting, 0.03)?;
    assert!(cloud.len() > 150_000, "{}", cloud.len());
    let splats = render_sh(&[], Some(&cloud), lighting.clone(), 1.0, 3)?;
    let dc_only = render_sh(&[], Some(&cloud), lighting, 1.0, 0)?;
    Some((psnr(&mesh, &splats, 2), psnr(&mesh, &dc_only, 2)))
}

#[test]
fn baked_diffuse_splats_match_the_mesh() {
    // Sky light only on a fully rough dielectric: what's left is
    // placement, coverage, texture filtering and color encoding.
    let Some((full, dc)) = bake_psnr(0.0, 1.0, Lighting::default()) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    eprintln!("PSNR: SH 3 {full:.1} dB, DC only {dc:.1} dB");
    assert!(full > 38.0, "{full}");
}

/// Bakes `scene` lit by `lighting`, and reads back its views from
/// `cameras`.
fn bake_views(
    scene: &MeshScene,
    lighting: &Lighting,
    spacing: f32,
    cameras: &[gw_core::views::ViewCamera],
) -> Option<Vec<MeshView>> {
    let (device, queue) = device()?;
    let mut renderer = SceneRenderer::new(&device, &queue, FORMAT);
    renderer.sync_meshes(&device, &queue, std::iter::once(scene), &[]);
    let layer = LayerParams::default();
    let mut draws = Vec::new();
    collect_draws(scene, &layer, &mut draws);
    let placement = gw_core::bake::place(scene, layer.model, spacing);
    let baked = Baker::default().bake(
        &device,
        &queue,
        &mut renderer,
        BakeInput {
            placement,
            layer: &layer,
            shadow_casters: &draws,
            lighting,
            settings: &BakeSettings::default(),
            views: cameras,
            drawn: &draws,
            splats: None,
        },
    );
    let mut views = baked.expect("bake").views.expect("views");
    let read = (0..cameras.len())
        .map(|i| views.read(&device, &queue, &renderer, i).expect("read"))
        .collect();
    Some(read)
}

/// The camera of [`render`], `fov` radians high.
fn test_camera(fov: f32) -> gw_core::views::ViewCamera {
    gw_core::views::ViewCamera {
        view: Mat4::IDENTITY,
        proj: glam::camera::rh::proj::directx::perspective(fov, 1.0, 0.1, 100.0),
        width: SIZE,
        height: SIZE,
    }
}

#[test]
fn bake_views_show_the_mesh_as_the_viewport_does() {
    let wall = noise_wall(0.0, 1.0);
    let lighting = Lighting::default();
    let Some(mesh) = render(&[&wall], None, lighting.clone(), 1.0) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let views = bake_views(&wall, &lighting, 0.1, &[test_camera(1.0)]).unwrap();
    assert_eq!(views.len(), 1);
    let view = &views[0];
    assert_eq!(view.pixels.len(), (SIZE * SIZE) as usize);
    assert!(view.pixels.iter().all(|p| p[3] == 255));
    let db = psnr(&mesh, &view.pixels, 2);
    eprintln!("bake view against the mesh pass: {db:.1} dB");
    assert!(db > 35.0, "{db}");
}

#[test]
fn bake_views_cover_only_the_mesh() {
    // A square in the middle third of the view, seen from behind too.
    let white = Material::default();
    let square = quad(-1.0, 1.0, -1.0, 1.0, -5.0, white);
    let lighting = Lighting::default();
    let behind = gw_core::views::ViewCamera {
        view: glam::camera::rh::view::look_to_mat4(Vec3::new(0.0, 0.0, -10.0), Vec3::Z, Vec3::Y),
        ..test_camera(0.6)
    };
    let Some(views) = bake_views(&square, &lighting, 0.1, &[test_camera(0.6), behind]) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    for view in &views {
        let at = |x: u32, y: u32| view.pixels[(y * SIZE + x) as usize];
        assert_eq!(at(2, 2), [0; 4]);
        assert_eq!(at(32, 32)[3], 255);
        assert!(at(32, 32)[0] > 100, "{:?}", at(32, 32));
        // The square is 5 ahead, from either side; past it, nothing.
        let depth = |x: u32, y: u32| view.depth[(y * SIZE + x) as usize];
        assert!((depth(32, 32) - 5.0).abs() < 1e-3, "{}", depth(32, 32));
        assert_eq!(depth(2, 2), f32::INFINITY);
        // Antialiased: some pixels along the edge are partly covered.
        let partial = view
            .pixels
            .iter()
            .filter(|p| p[3] > 0 && p[3] < 255)
            .count();
        assert!(partial > 8, "{partial}");
    }
    // From behind, the front's mirror image: as bright.
    let (front, back) = (views[0].pixels[32 * 65], views[1].pixels[32 * 65]);
    assert!(front[0].abs_diff(back[0]) < 8, "{front:?} {back:?}");
}

#[test]
fn baked_splats_keep_view_dependent_highlights() {
    // A sun highlight on a fairly rough metal-ish surface, which SH 3
    // holds well: much below roughness 0.6 it falls well short, and by
    // 0.8 it comes close to a diffuse surface's match. The fit weighs
    // the views that see the splats face on most, as these do.
    let lighting = Lighting {
        sun: Some(Sun {
            direction: Vec3::new(0.4, 0.5, 1.0).normalize(),
            color: Vec3::ONE,
            intensity: 2.0,
            shadows: false,
        }),
        ..Default::default()
    };
    let Some((full, dc)) = bake_psnr(0.3, 0.6, lighting) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    eprintln!("PSNR: SH 3 {full:.1} dB, DC only {dc:.1} dB");
    assert!(full > 35.5, "{full}");
    // The highlight moves with the view, and the fit follows it.
    assert!(full > dc + 4.0, "{full} vs {dc}");
}

#[test]
fn baked_open_double_sided_surfaces_show_their_lit_back() {
    // A sheet facing away from the camera, lit by a sun behind the
    // camera: the mesh pass lights the back the camera sees, which the
    // bake shades apart, open and double-sided as the sheet is. Mirrored
    // from its front, which the sun doesn't reach, it would be dark.
    let sheet = |double_sided| {
        let material = Material {
            roughness: 1.0,
            double_sided,
            ..Default::default()
        };
        let p = Primitive::new(
            vec![
                [-6.0, -6.0, -5.0],
                [-6.0, 6.0, -5.0],
                [6.0, 6.0, -5.0],
                [6.0, -6.0, -5.0],
            ],
            Some(vec![[0.0, 0.0, -1.0]; 4]),
            vec![0, 1, 2, 0, 2, 3],
            Arc::new(material),
        );
        MeshScene::single(Mesh::new("sheet", vec![p]))
    };
    let lighting = Lighting {
        environment_intensity: 0.2,
        sun: Some(Sun {
            direction: Vec3::new(0.3, 0.4, 1.0).normalize(),
            color: Vec3::ONE,
            intensity: 2.0,
            shadows: true,
        }),
        ..Default::default()
    };
    let sheet = sheet(true);
    let Some(mesh) = render(&[&sheet], None, lighting.clone(), 1.0) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let cloud = bake(&sheet, &[], &lighting, 0.03).unwrap();
    let splats = render_sh(&[], Some(&cloud), lighting.clone(), 1.0, 3).unwrap();
    let (shown, baked) = (luma(pixel(&mesh, 32, 32)), luma(pixel(&splats, 32, 32)));
    let psnr = psnr(&mesh, &splats, 2);
    eprintln!("the back: mesh {shown}, baked {baked}, PSNR {psnr:.1} dB");
    assert!(shown > 100.0, "the mesh's back is lit: {shown}");
    // SH 3 can't turn from the front's shade to the back's light at
    // once, and falls a little short of both.
    assert!((baked - shown).abs() < 0.1 * shown, "{baked} vs {shown}");
    assert!(psnr > 28.0, "{psnr}");
}

#[test]
fn baked_splats_are_shadowed_by_other_meshes() {
    // As in `the_sun_casts_shadows`, but only the wall is baked: the
    // square in front of it only casts its shadow.
    let white = || Material {
        roughness: 1.0,
        ..Default::default()
    };
    let wall = quad(-20.0, 20.0, -20.0, 20.0, -6.0, white());
    let blocker = quad(-1.0, 1.0, -1.0, 1.0, -3.0, white());
    let lighting = Lighting {
        environment_intensity: 0.1,
        sun: Some(Sun {
            direction: Vec3::new(1.0, 0.0, 1.0).normalize(),
            color: Vec3::ONE,
            intensity: 3.0,
            shadows: true,
        }),
        ..Default::default()
    };
    let Some(cloud) = bake(&wall, &[&blocker], &lighting, 0.1) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let pixels = render_sh(&[], Some(&cloud), lighting.clone(), 1.5, 3).unwrap();
    let (shadow, lit) = (luma(pixel(&pixels, 15, 32)), luma(pixel(&pixels, 49, 32)));
    assert!(shadow < lit * 0.5, "shadow {shadow}, lit {lit}");
    // Without the blocker, the same spot is lit.
    let open = bake(&wall, &[], &lighting, 0.1).unwrap();
    let pixels = render_sh(&[], Some(&open), lighting, 1.5, 3).unwrap();
    let unshadowed = luma(pixel(&pixels, 15, 32));
    assert!(
        (unshadowed - lit).abs() < lit * 0.15,
        "{unshadowed} vs {lit}"
    );
}

#[test]
fn baked_splats_are_shadowed_by_scene_splats() {
    // `baked_splats_are_shadowed_by_other_meshes` with a blocker of
    // splats, far enough sunwards that only the splats' region reaches
    // it: the sun's maps of the wall alone end 2 radii out.
    let white = || Material {
        roughness: 1.0,
        ..Default::default()
    };
    let wall = quad(-4.0, 4.0, -4.0, 4.0, -26.0, white());
    let mut blocker = SplatCloud::with_capacity(0, 0);
    splat_sheet(&mut blocker, 2, -3.0, [-1.0, 1.0], [-1.0, 1.0], 0.05);
    let lighting = Lighting {
        environment_intensity: 0.1,
        sun: Some(Sun {
            direction: Vec3::Z,
            color: Vec3::ONE,
            intensity: 3.0,
            shadows: true,
        }),
        splat_shadow_region: Some((Vec3::new(0.0, 0.0, -14.0), 12.0)),
        ..Default::default()
    };
    let settings = BakeSettings::default();
    let bake = |splats| bake_with(&wall, &[], &lighting, 0.05, &settings, None, splats);
    let Some(shaded) = bake(Some(&blocker)) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let open = bake(None).unwrap();
    // The baked display color (green) of the splat nearest `p`.
    let color = |cloud: &SplatCloud, p: Vec3| {
        let i = (0..cloud.len())
            .min_by(|&a, &b| {
                let d = |i: usize| Vec3::from(cloud.positions[i]).distance(p);
                d(a).total_cmp(&d(b))
            })
            .unwrap();
        0.5 + SH_C0 * cloud.sh_dc[i][1]
    };
    let (under, aside) = (Vec3::new(0.0, 0.0, -26.0), Vec3::new(3.0, 0.0, -26.0));
    let (shadow, lit) = (color(&shaded, under), color(&shaded, aside));
    assert!(shadow < lit * 0.5, "shadow {shadow}, lit {lit}");
    assert!((color(&open, under) - lit).abs() < lit * 0.05);
    // Without a region the maps don't reach the blocker.
    let unreached = Lighting {
        splat_shadow_region: None,
        ..lighting.clone()
    };
    let cloud = bake_with(
        &wall,
        &[],
        &unreached,
        0.05,
        &settings,
        None,
        Some(&blocker),
    );
    assert!((color(&cloud.unwrap(), under) - lit).abs() < lit * 0.05);
}

#[test]
fn baked_splats_lose_the_sky_where_scene_splats_block_it() {
    // A mesh floor under the contact shadow tests' roof of splats loses
    // the sky about as it does under a mesh roof the same size, under an
    // even white sky; off to the side, it loses next to none.
    let floor = floor(-6.0, 6.0, -14.0, -2.0, -2.0);
    let mut roof = SplatCloud::with_capacity(0, 0);
    splat_roof(&mut roof);
    let mesh_roof = self::floor(-1.5, 1.5, -8.5, -5.5, 0.0);
    let white = split_sky(0.5, 0.5);
    let lighting = contact_lighting(true);
    let settings = BakeSettings::default();
    let bake = |meshes: &[&MeshScene], splats| {
        bake_with(
            &floor,
            meshes,
            &lighting,
            0.1,
            &settings,
            Some(&white),
            splats,
        )
    };
    let Some(splat_roofed) = bake(&[], Some(&roof)) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let mesh_roofed = bake(&[&mesh_roof], None).unwrap();
    let open = bake(&[], None).unwrap();
    let color = |cloud: &SplatCloud, p: Vec3| {
        let i = (0..cloud.len())
            .min_by(|&a, &b| {
                let d = |i: usize| Vec3::from(cloud.positions[i]).distance(p);
                d(a).total_cmp(&d(b))
            })
            .unwrap();
        srgb_to_linear(0.5 + SH_C0 * cloud.sh_dc[i][1])
    };
    for x in [0.0, 1.0, 2.0, 3.0] {
        let p = Vec3::new(x, -2.0, -7.0);
        let (splats, mesh) = (
            color(&splat_roofed, p) / color(&open, p),
            color(&mesh_roofed, p) / color(&open, p),
        );
        eprintln!("x {x}: under splats {splats:.3}, under a mesh {mesh:.3}");
        // The splats' soft edges reach a little past the mesh's.
        assert!(splats <= mesh && splats > mesh - 0.06, "at x {x}");
    }
    let aside = Vec3::new(-5.0, -2.0, -12.0);
    let aside = color(&splat_roofed, aside) / color(&open, aside);
    assert!(aside > 0.98, "{aside}");
}

/// The contact shadow tests' wall, as a mesh standing on the ground.
fn small_wall() -> MeshScene {
    let white = Material {
        roughness: 1.0,
        ..Default::default()
    };
    quad(-1.0, 1.0, -2.0, 0.0, -8.0, white)
}

/// The share of the cosine-weighted sky light that `small_wall` leaves
/// to a point on the floor (y = -2) facing up, ray cast on the CPU.
fn small_wall_visibility(p: Vec3) -> f32 {
    let n = 4096;
    let (mut total, mut blocked) = (0.0, 0.0);
    for k in 0..n {
        let d = sky_direction(k, n, Vec3::Y);
        total += d.y;
        if d.z < 0.0 {
            let hit = p + d * ((-8.0 - p.z) / d.z);
            if hit.x.abs() <= 1.0 && hit.y <= 0.0 {
                blocked += d.y;
            }
        }
    }
    1.0 - blocked / total
}

#[test]
fn baked_splats_lose_the_sky_where_meshes_block_it() {
    // The floor of `contact_shadows_darken_meshes_next_to_splats`, baked
    // next to a mesh wall: in front of the wall it loses the sky the wall
    // blocks, and off to the side nothing. Under an even white sky the
    // bent normal changes nothing, so what's left is the share lost.
    let floor = floor(-6.0, 6.0, -14.0, -2.0, -2.0);
    let wall = small_wall();
    let white = split_sky(0.5, 0.5);
    let bake = |contact_shadows| {
        let lighting = Lighting {
            contact_shadows,
            ..Default::default()
        };
        bake_with(
            &floor,
            &[&wall],
            &lighting,
            0.05,
            &BakeSettings::default(),
            Some(&white),
            None,
        )
    };
    let full = ContactShadows::default();
    let Some(on) = bake(Some(full)) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let weak = ContactShadows {
        strength: 0.3,
        ..full
    };
    let weak = bake(Some(weak)).unwrap();
    let off = bake(None).unwrap();
    // The baked display color (green) of the splat nearest `p`, in linear
    // light: the floor's light is well below where tone mapping bends.
    let color = |cloud: &SplatCloud, p: Vec3| {
        let i = (0..cloud.len())
            .min_by(|&a, &b| {
                let d = |i: usize| Vec3::from(cloud.positions[i]).distance(p);
                d(a).total_cmp(&d(b))
            })
            .unwrap();
        srgb_to_linear(0.5 + SH_C0 * cloud.sh_dc[i][1])
    };
    for z in [-7.8, -7.5, -7.0, -6.0, -4.0] {
        let p = Vec3::new(0.0, -2.0, z);
        let ratio = color(&on, p) / color(&off, p);
        let expected = small_wall_visibility(p);
        eprintln!("z {z}: baked {ratio:.3}, ray cast {expected:.3}");
        // Within what the nearest splat being up to 0.035 off `p` makes
        // of the steep change by the wall.
        assert!(
            (ratio - expected).abs() < 0.04,
            "at z {z}: {ratio} vs {expected}"
        );
        // At less strength, that much less is lost.
        let weak = color(&weak, p) / color(&off, p);
        let expected = 1.0 - 0.3 * (1.0 - ratio);
        assert!((weak - expected).abs() < 0.01, "{weak} vs {expected}");
    }
    let aside = Vec3::new(-5.0, -2.0, -7.0);
    assert!((color(&on, aside) / color(&off, aside) - 1.0).abs() < 0.01);

    // The viewport's contact shadows on the mesh floor agree. They're averaged
    // over 2 × 2 pixels, here rows 44 and 45. Row r's center sees the floor at
    // z = -2 / ((r - 31.5) / 32 · tan 0.6).
    let layers = TestLayers {
        environment: Some(white.clone()),
        ..Default::default()
    };
    let shown = render_layers(
        &[&floor, &wall],
        None,
        &layers,
        contact_lighting(true),
        1.2,
        0,
    )
    .unwrap();
    let linear = |x| srgb_to_linear(luma(pixel(&shown, x, 45)) / 255.0);
    let ratio = linear(32) / linear(12);
    let rows = [12.5, 13.5].map(|r| {
        let z = -2.0 / (r / 32.0 * 0.6f32.tan());
        small_wall_visibility(Vec3::new(0.0, -2.0, z))
    });
    let expected = 0.5 * (rows[0] + rows[1]);
    eprintln!("viewport {ratio:.3}, ray cast {rows:?}: {expected:.3}");
    assert!((ratio - expected).abs() < 0.03, "{ratio} vs {expected}");
}

#[test]
fn a_big_sun_softens_baked_shadow_edges() {
    // `baked_splats_are_shadowed_by_other_meshes` with a point sun and
    // one 10° across: the blocker's shadow edge (x = -2 on the wall, at
    // pixel 20) goes from shadow to light within a pixel or two, or over
    // several (the penumbra is ~1 wide there: ~6 pixels).
    let white = || Material {
        roughness: 1.0,
        ..Default::default()
    };
    let wall = quad(-20.0, 20.0, -20.0, 20.0, -6.0, white());
    let blocker = quad(-1.0, 1.0, -1.0, 1.0, -3.0, white());
    let lighting = Lighting {
        environment_intensity: 0.1,
        sun: Some(Sun {
            direction: Vec3::new(1.0, 0.0, 1.0).normalize(),
            color: Vec3::ONE,
            intensity: 3.0,
            shadows: true,
        }),
        ..Default::default()
    };
    // Pixels across the edge that are neither shadow nor light.
    let between = |size: f32| -> Option<usize> {
        let settings = BakeSettings {
            sun_size: size,
            ..Default::default()
        };
        let cloud = bake_with(&wall, &[&blocker], &lighting, 0.05, &settings, None, None)?;
        let pixels = render_sh(&[], Some(&cloud), lighting.clone(), 1.5, 3).unwrap();
        let (shadow, lit) = (luma(pixel(&pixels, 15, 32)), luma(pixel(&pixels, 28, 32)));
        assert!(shadow < lit * 0.5, "shadow {shadow}, lit {lit}");
        let (lo, hi) = (shadow + 0.15 * (lit - shadow), lit - 0.15 * (lit - shadow));
        let row: Vec<f32> = (15..=28).map(|x| luma(pixel(&pixels, x, 32))).collect();
        eprintln!("sun {size}°: {row:.0?}");
        Some(row.iter().filter(|&&l| l > lo && l < hi).count())
    };
    let Some(hard) = between(0.0) else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let soft = between(10.0).unwrap();
    assert!(hard <= 2, "{hard}");
    assert!(soft >= 4, "{soft}");
}
