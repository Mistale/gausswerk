//! The depth maps a bake looks its light up in: the sun's, from points over
//! its disc, and the sky's, from all around. The renderer draws them; the
//! viewport redraws its own every frame.

use bytemuck::Zeroable;
use glam::Vec3;
use gw_core::sampling::GOLDEN_ANGLE;
use gw_render::scene::SceneRenderer;
use gw_render::scene::light_maps::{
    LightMaps, LightView, MAX_SKY_DIRECTIONS, SkyMaps, SkyMapsInput,
};

use super::{BakeInput, SunUniform};

/// Sky directions of the bake's contact shadows, more than the viewport's
/// take: they leave finer steps in soft shadows, as each
/// direction's shadow has a hard edge.
const SKY_DIRECTIONS: usize = MAX_SKY_DIRECTIONS;

/// Width and height of each sky direction's map.
const SKY_MAP_SIZE: u32 = 1024;

/// Points of the sun's disc with a shadow map each (`BakeSun` in `bake_sun.wgsl`).
pub(super) const SUN_SAMPLES: usize = 16;

/// Width and height of each of the sun's maps.
const SUN_MAP_SIZE: u32 = 2048;

/// The sun's maps, and the uniform that says where they are.
pub(super) struct SunMaps {
    pub(super) maps: wgpu::TextureView,
    pub(super) uniform: wgpu::Buffer,
}

/// Directions to [`SUN_SAMPLES`] points spread evenly over the sun's disc
/// around `dir` (a Vogel spiral), `size` degrees across; just `dir` if it
/// has no size.
fn sun_directions(dir: Vec3, size: f32) -> Vec<Vec3> {
    let dir = dir.normalize();
    let radius = (size.max(0.0) * 0.5).to_radians();
    if radius <= 0.0 {
        return vec![dir];
    }
    let (a, b) = dir.any_orthonormal_pair();
    (0..SUN_SAMPLES)
        .map(|j| {
            let r = radius * ((j as f32 + 0.5) / SUN_SAMPLES as f32).sqrt();
            let phi = j as f32 * GOLDEN_ANGLE;
            (dir * r.cos() + (a * phi.cos() + b * phi.sin()) * r.sin()).normalize()
        })
        .collect()
}

/// The sun's maps for a bake: a shadow map per point of its disc, of the
/// opaque meshes that cast shadows and `input`'s splats.
pub(super) fn sun_maps(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    renderer: &mut SceneRenderer,
    input: &mut BakeInput<'_>,
) -> SunMaps {
    let casters = renderer.list_draws(device, queue, input.shadow_casters);
    let mut uniform = SunUniform::zeroed();
    let mut views = Vec::new();
    let sun = input.lighting.sun.filter(|s| s.shadows);
    if let Some((sun, [lo, hi])) = sun.zip(casters.bounds()) {
        let center = (lo + hi) * 0.5;
        let radius = ((hi - lo).length() * 0.5).max(1e-3);
        // Out to the farthest splat sunwards, past the meshes' sphere.
        let region = input.lighting.splat_shadow_region;
        let reach = |dir: Vec3| match (&input.splats, region) {
            (Some(_), Some((c, r))) => (c - center).dot(dir) + r - 2.0 * radius,
            _ => 0.0,
        };
        for (j, dir) in sun_directions(sun.direction, input.settings.sun_size)
            .into_iter()
            .enumerate()
        {
            let view =
                LightView::of_sphere(center, radius, reach(dir), dir, SUN_MAP_SIZE, j as u32);
            uniform.matrices[j] = view.matrix().to_cols_array_2d();
            views.push(view);
        }
        uniform.params = [
            views.len() as f32,
            2.0 * radius / SUN_MAP_SIZE as f32,
            0.0,
            0.0,
        ];
    }
    let maps = LightMaps {
        views: &views,
        size: SUN_MAP_SIZE,
        // They reach out to the splats around, and the lookups are offset by
        // 1.5 texels.
        precise: true,
        label: "bake sun maps",
    };
    let maps = renderer.light_maps(device, queue, &maps, &casters, input.splats.as_mut());
    let uniform = wgpu::util::DeviceExt::create_buffer_init(
        device,
        &wgpu::util::BufferInitDescriptor {
            label: Some("bake sun"),
            contents: bytemuck::bytes_of(&uniform),
            usage: wgpu::BufferUsages::UNIFORM,
        },
    );
    SunMaps { maps, uniform }
}

/// The sky's maps for a bake: of the meshes that block it and `input`'s
/// splats, over the meshes and the samples. Nothing blocks it where the
/// viewport shows the layer without contact shadows.
pub(super) fn sky_maps(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    renderer: &mut SceneRenderer,
    input: &mut BakeInput<'_>,
) -> SkyMaps {
    if !input.layer.contact_shadows.receives {
        return SkyMaps::open(device);
    }
    let samples = input.placement.samples.iter();
    let (lo, hi) = samples.fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(lo, hi), s| {
        (lo.min(s.position), hi.max(s.position))
    });
    let sky = SkyMapsInput {
        lighting: input.lighting,
        draws: input.shadow_casters,
        region: [lo, hi],
        directions: SKY_DIRECTIONS,
        size: SKY_MAP_SIZE,
    };
    renderer.sky_maps(device, queue, &sky, input.splats.as_mut())
}
