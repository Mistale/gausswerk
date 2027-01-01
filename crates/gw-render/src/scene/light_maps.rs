//! Depth maps of the scene as lights see it, for passes of other crates that
//! look up what blocks their light ([`super::shading`]): the sun's
//! ([`SceneRenderer::light_maps`], from any directions) and the sky's
//! ([`SceneRenderer::sky_maps`]). Meshes are in them and, where given, the
//! splats of casting layers. They're drawn and sent at once, a map at a time;
//! the viewport has maps of its own (`sun`, `contact_shadows`).

use bytemuck::Zeroable;
use glam::Vec3;
use gw_core::mesh::Id;

use super::clusters::CasterBox;
use super::depth_maps::{depth_pass, merge_group, merge_pipeline};
use super::shading::DrawList;
use super::shadows::{CasterPipelines, draw_casters};
use super::sky_views::{Cluster, GpuSky, MAX_DIRECTIONS, hemisphere_direction, sky_views};
use super::{Lighting, MeshDraw, SceneRenderer};
pub use crate::splat::sun::LightView;
use crate::splat::{FrameParams, GpuSplats, OCCLUDER_FORMAT, SplatRenderer};

/// The maps' usual format: a map's range is the scene's size, which 16 bits
/// resolve finely enough (1/16000 of it), at half the memory of 32.
const MAP_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth16Unorm;

/// The most directions the sky's maps can have, as the shaders' uniform holds
/// ([`super::shading`]).
pub const MAX_SKY_DIRECTIONS: usize = MAX_DIRECTIONS;

/// The occluder uniforms the splats are drawn into the maps with: each map is
/// sent on its own, so one serves them all.
const SPLAT_SLOT: usize = 0;

/// The splats as they're shown, to block light as they do in the viewport:
/// those of shown layers casting contact shadows.
pub struct ShownSplats<'a> {
    pub renderer: &'a SplatRenderer,
    pub splats: &'a mut GpuSplats,
    /// How they're shown: their layers, and where they are.
    pub frame: &'a FrameParams,
}

impl ShownSplats<'_> {
    /// Whether any of them block light: there are some, in a shown layer
    /// that casts contact shadows.
    pub fn cast(&self) -> bool {
        !self.splats.is_empty()
            && self
                .frame
                .layers
                .iter()
                .any(|l| l.visible && l.contact_shadows.casts)
    }
}

/// What [`SceneRenderer::light_maps`] draws.
pub struct LightMaps<'a> {
    /// A map each, of `size` texels square.
    pub views: &'a [LightView],
    pub size: u32,
    /// The maps need 32 bits when splats are in them: those far around the
    /// meshes make the range long, and a lookup offset by a texel or two is
    /// more than 16 bits resolve at about 50 times the meshes' size.
    pub precise: bool,
    pub label: &'a str,
}

/// What [`SceneRenderer::sky_maps`] draws.
pub struct SkyMapsInput<'a> {
    pub lighting: &'a Lighting,
    /// The meshes, of which those that cast contact shadows block the sky.
    pub draws: &'a [MeshDraw],
    /// The box the maps cover, along with the meshes.
    pub region: [Vec3; 2],
    /// Directions all over the upper hemisphere, at most
    /// [`MAX_SKY_DIRECTIONS`], and the size of each one's map in texels.
    pub directions: usize,
    pub size: u32,
}

/// What blocks the sky, as [`SceneRenderer::frame_group`] binds it: a depth
/// map from each of many directions, and how to look them up ([`GpuSky`]).
pub struct SkyMaps {
    pub(super) sky_buffer: wgpu::Buffer,
    pub(super) maps: wgpu::TextureView,
}

impl SkyMaps {
    /// Nothing blocks the sky.
    pub fn open(device: &wgpu::Device) -> Self {
        let maps = depth_texture(device, "open sky", 1, 1, MAP_FORMAT);
        Self::new(device, &GpuSky::zeroed(), array_view(&maps))
    }

    fn new(device: &wgpu::Device, sky: &GpuSky, maps: wgpu::TextureView) -> Self {
        let sky_buffer = wgpu::util::DeviceExt::create_buffer_init(
            device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("sky maps"),
                contents: bytemuck::bytes_of(sky),
                usage: wgpu::BufferUsages::STORAGE,
            },
        );
        Self { sky_buffer, maps }
    }
}

/// The pipelines of the maps' passes, made on first use.
pub(super) struct MapPipelines {
    /// Draws meshes' depth into [`MAP_FORMAT`] maps.
    meshes: CasterPipelines,
    /// Merge maps of meshes and of splats into [`MAP_FORMAT`] maps and
    /// [`OCCLUDER_FORMAT`] ones.
    merge: wgpu::RenderPipeline,
    merge_precise: wgpu::RenderPipeline,
}

/// Meshes to draw into maps: each primitive with the offset of its uniforms
/// in `draws`.
struct Casters<'a> {
    items: &'a [(Id, u32)],
    draws: &'a wgpu::BindGroup,
}

impl SceneRenderer {
    /// Draws the depth of `casters`' opaque meshes, and of `splats` if given,
    /// into `maps`, a layer each of the array returned (one unused 1 × 1
    /// layer if there are no views).
    pub fn light_maps(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        maps: &LightMaps<'_>,
        casters: &DrawList,
        mut splats: Option<&mut ShownSplats<'_>>,
    ) -> wgpu::TextureView {
        self.ready_maps(device, queue, splats.as_deref_mut());
        let casters = Casters {
            items: casters.opaque(),
            draws: &casters.bind_group,
        };
        self.draw_maps(device, queue, maps, &casters, splats)
    }

    /// What blocks the sky over `input`'s region: its meshes, as contact
    /// shadows pick them, and `splats` if given, as much and from as far out as
    /// in the viewport ([`Lighting::contact_shadows`]; nothing if they're off).
    pub fn sky_maps(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        input: &SkyMapsInput<'_>,
        mut splats: Option<&mut ShownSplats<'_>>,
    ) -> SkyMaps {
        let Some(contact) = input.lighting.contact_shadows else {
            return SkyMaps::open(device);
        };
        let casters = self.sky_casters(input.draws);
        if casters.items.is_empty() && splats.is_none() {
            return SkyMaps::open(device);
        }
        self.ready_maps(device, queue, splats.as_deref_mut());
        let count = casters.uniforms.len() as u64 / self.draws.stride;
        let (buffer, draws) = self.draws.buffer_for(device, count);
        queue.write_buffer(&buffer, 0, &casters.uniforms);
        let (lo, hi) = (
            casters.lo.min(input.region[0]),
            casters.hi.max(input.region[1]),
        );
        let up = (input.lighting.environment_rotation.transpose() * Vec3::Y).normalize();
        // The meshes are all in the box; splats around it block the sky from
        // farther out.
        let reach = match splats {
            Some(_) => contact.reach,
            None => 0.0,
        };
        let casters_box = CasterBox { lo, hi };
        let reach = casters_box.size() * reach;
        let dirs = (0..input.directions).map(|k| hemisphere_direction(k, input.directions, up));
        let sky = Cluster {
            casters: casters_box,
            views: sky_views(&casters_box, up, reach, dirs, input.size),
        };
        let views: Vec<LightView> = (sky.views)
            .iter()
            .map(|v| LightView {
                view: v.view,
                proj: v.proj,
                far: v.far,
                size: input.size,
                seed: v.seed,
            })
            .collect();
        let maps = LightMaps {
            views: &views,
            size: input.size,
            precise: false,
            label: "sky maps",
        };
        let casters = Casters {
            items: &casters.items,
            draws: &draws,
        };
        let maps = self.draw_maps(device, queue, &maps, &casters, splats);
        SkyMaps::new(device, &GpuSky::new(&[sky], up, contact.strength), maps)
    }

    /// Makes the pipelines if they aren't there, and lists the splats the
    /// maps draw.
    fn ready_maps(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        splats: Option<&mut ShownSplats<'_>>,
    ) {
        if self.map_pipelines.is_none() {
            self.map_pipelines = Some(MapPipelines {
                meshes: self.shadow.pipelines_for(device, MAP_FORMAT),
                merge: merge_pipeline(device, MAP_FORMAT),
                merge_precise: merge_pipeline(device, OCCLUDER_FORMAT),
            });
        }
        if let Some(s) = splats {
            let mut encoder = device.create_command_encoder(&Default::default());
            self.list_relight_splats(device, queue, &mut encoder, s.renderer, s.splats, s.frame);
            queue.submit([encoder.finish()]);
        }
    }

    /// Draws `maps`, once [`SceneRenderer::ready_maps`] has run. Each map is
    /// sent to the GPU on its own, as the splats' uniforms for it are
    /// written with the queue.
    fn draw_maps(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        maps: &LightMaps<'_>,
        casters: &Casters<'_>,
        mut splats: Option<&mut ShownSplats<'_>>,
    ) -> wgpu::TextureView {
        let pipelines = self.map_pipelines.as_ref().expect("made by the caller");
        let (size, layers) = match maps.views.len() {
            0 => (1, 1),
            n => (maps.size, n as u32),
        };
        let precise = maps.precise && splats.is_some();
        let format = if precise { OCCLUDER_FORMAT } else { MAP_FORMAT };
        let texture = depth_texture(device, maps.label, size, layers, format);
        // With splats, each map is merged from one of the meshes and one of
        // the splats, as contact shadows' are: the splats' pass clears its
        // target, and draws in a format of its own.
        let merged = splats.is_some().then(|| {
            let temp = |label| {
                depth_texture(device, label, size, 1, OCCLUDER_FORMAT)
                    .create_view(&Default::default())
            };
            let (mesh_map, splat_map) = (temp("light map meshes"), temp("light map splats"));
            let merge = if precise {
                &pipelines.merge_precise
            } else {
                &pipelines.merge
            };
            let groups = [&mesh_map, &splat_map].map(|map| merge_group(device, merge, map));
            (mesh_map, splat_map, merge, groups)
        });
        for (j, view) in maps.views.iter().enumerate() {
            let light = wgpu::util::DeviceExt::create_buffer_init(
                device,
                &wgpu::util::BufferInitDescriptor {
                    label: Some(maps.label),
                    contents: bytemuck::bytes_of(&view.matrix().to_cols_array_2d()),
                    usage: wgpu::BufferUsages::UNIFORM,
                },
            );
            let light = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(maps.label),
                layout: &self.shadow.frame_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: light.as_entire_binding(),
                }],
            });
            let layer = texture.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2),
                base_array_layer: j as u32,
                array_layer_count: Some(1),
                ..Default::default()
            });
            // Command buffers keep what they use alive, so the buffer, bind
            // group and view can go once recorded.
            let mut encoder = device.create_command_encoder(&Default::default());
            match (&mut splats, &merged) {
                (Some(s), Some((mesh_map, splat_map, merge, groups))) => {
                    let mut pass = depth_pass(&mut encoder, maps.label, mesh_map);
                    self.draw_map_meshes(&mut pass, &self.shadow.pipelines, &light, casters);
                    drop(pass);
                    s.renderer.draw_casting_occluders(
                        device,
                        queue,
                        &mut encoder,
                        s.splats,
                        s.frame,
                        SPLAT_SLOT,
                        view,
                        splat_map,
                    );
                    let mut pass = depth_pass(&mut encoder, maps.label, &layer);
                    pass.set_pipeline(merge);
                    for group in groups {
                        pass.set_bind_group(0, group, &[]);
                        pass.draw(0..3, 0..1);
                    }
                }
                _ => {
                    let mut pass = depth_pass(&mut encoder, maps.label, &layer);
                    self.draw_map_meshes(&mut pass, &pipelines.meshes, &light, casters);
                }
            }
            queue.submit([encoder.finish()]);
        }
        array_view(&texture)
    }

    /// Records the depth of `casters`, seen as `light` (the shadow pass's
    /// group 0) says.
    fn draw_map_meshes(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        pipelines: &CasterPipelines,
        light: &wgpu::BindGroup,
        casters: &Casters<'_>,
    ) {
        let Casters { items, draws } = casters;
        draw_casters(pass, &self.cache, pipelines, light, draws, items);
    }
}

/// All of `maps`' layers.
fn array_view(maps: &wgpu::Texture) -> wgpu::TextureView {
    maps.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    })
}

/// An array of `layers` depth maps `size` texels square, to draw into and
/// sample.
fn depth_texture(
    device: &wgpu::Device,
    label: &str,
    size: u32,
    layers: u32,
    format: wgpu::TextureFormat,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: layers,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    })
}
