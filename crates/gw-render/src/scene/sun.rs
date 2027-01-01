//! The sun's shadow map of splats and meshes, while splats are relit (over
//! `Relight::region`) or casting splat layers shade meshes (over
//! [`crate::Lighting::splat_shadow_region`]): one depth map, seen along the
//! sun. Relit splats look themselves up in it (`sun_visibility` in
//! `splat.wgsl`), and the mesh shader uses it in place of its own map of
//! meshes alone, so splats shade meshes too.
//!
//! Drawing millions of splats is slow, so they have a map of their own,
//! drawn only when they or the sun change. The shown map is a copy of it
//! with the (few) meshes drawn on top, made again when those move.

use glam::{Mat4, Vec3};
use gw_core::lattice::Lattice;
use gw_core::mesh::Id;

use super::depth_maps::depth_pass;
use super::draws::draw_buffer;
use super::shadows::{ShadowMap, draw_casters};
use super::{SceneFrame, SceneRenderer};
use crate::placement::LayerParams;
use crate::relight::SunShadowParams;
use crate::splat::sun::LightView;
use crate::splat::{FrameParams, GpuSplats, OCCLUDER_FORMAT, SUN_MAP_SIZE, SplatRenderer};

/// What the splats' map shows: when it changes, draw it again.
#[derive(PartialEq)]
struct SplatMapKey {
    matrix: Mat4,
    splats: Option<SplatKey>,
}

/// Everything about the splats that a depth map of them depends on.
/// Selecting splats changes none of it, unless a transform or lattice
/// preview moves the selection.
#[derive(PartialEq)]
pub(super) struct SplatKey {
    id: u64,
    placement: u64,
    /// The splats' generation while a preview moves the selected ones.
    selection: Option<u64>,
    layers: Vec<LayerParams>,
    transform: Option<Mat4>,
    lattice: Option<Lattice>,
    mip_filter: bool,
}

impl SplatKey {
    pub(super) fn new(splats: &GpuSplats, frame: &FrameParams) -> Self {
        Self {
            id: splats.id(),
            placement: splats.placement(),
            selection: (frame.selection_transform.is_some() || frame.selection_lattice.is_some())
                .then(|| splats.generation()),
            layers: frame.layers.clone(),
            transform: frame.selection_transform,
            lattice: frame.selection_lattice.clone(),
            mip_filter: frame.mip_filter,
        }
    }
}

/// The occluder uniforms the sun's map uses
/// ([`SplatRenderer::draw_casting_occluders`]); the sky light's come after.
pub(super) const SUN_SLOT: usize = 0;

/// What the shown map shows on top of the splats' map.
#[derive(PartialEq)]
struct MapKey {
    splat_version: u32,
    casters: Vec<(Id, Mat4)>,
}

/// The GPU side, made on first use (two 32-bit depth maps of
/// [`SUN_MAP_SIZE`]²).
struct SunGpu {
    splat_map: wgpu::Texture,
    map: wgpu::Texture,
    map_view: wgpu::TextureView,
    /// The light matrix (`shadow.wgsl`'s group 0).
    light: wgpu::Buffer,
    light_group: wgpu::BindGroup,
    draws: wgpu::Buffer,
    draw_group: wgpu::BindGroup,
}

impl SunGpu {
    /// The maps, light and draw buffers, with `scene`'s layouts.
    fn new(device: &wgpu::Device, scene: &SceneRenderer) -> Self {
        let (draws, draw_group) = draw_buffer(device, &scene.draws.layout, scene.draws.stride, 16);
        let light = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sun shadow light"),
            size: 64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let light_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sun shadow light"),
            layout: &scene.shadow.frame_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: light.as_entire_binding(),
            }],
        });
        let map = depth_map(device, "sun shadow map");
        Self {
            splat_map: depth_map(device, "sun shadow map of splats"),
            map_view: map.create_view(&Default::default()),
            map,
            light,
            light_group,
            draws,
            draw_group,
        }
    }
}

/// State of the sun's shadow map for relighting; part of [`SceneRenderer`].
#[derive(Default)]
pub(super) struct SunShadows {
    gpu: Option<SunGpu>,
    splat_key: Option<SplatMapKey>,
    splat_version: u32,
    key: Option<MapKey>,
    version: u32,
    /// Where the shown map is, while there is one.
    shown: Option<ShadowMap>,
}

impl SunShadows {
    /// The shown map, if any, for the mesh shader.
    pub(super) fn shown(&self) -> Option<(&wgpu::TextureView, &ShadowMap)> {
        Some((&self.gpu.as_ref()?.map_view, self.shown.as_ref()?))
    }
}

fn depth_map(device: &wgpu::Device, label: &str) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: SUN_MAP_SIZE,
            height: SUN_MAP_SIZE,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: OCCLUDER_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

/// The sun's view of the sphere `center`, `radius`, looking along `dir`
/// (a unit vector towards the sun).
fn sun_view(center: Vec3, radius: f32, dir: Vec3) -> LightView {
    LightView::of_sphere(center, radius, 0.0, dir, SUN_MAP_SIZE, SUN_SEED)
}

/// The jitter seed of the sun's view, apart from the sky directions' (`0..`).
const SUN_SEED: u32 = 1000;

impl SceneRenderer {
    /// Lists the splats relighting's maps draw
    /// ([`SplatRenderer::list_relight_splats`]) if they changed since they
    /// were last listed. Both maps call it before drawing.
    pub(super) fn list_relight_splats(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        renderer: &SplatRenderer,
        splats: &mut GpuSplats,
        frame: &FrameParams,
    ) {
        let key = SplatKey::new(splats, frame);
        if self.relight.listed.as_ref() != Some(&key) {
            renderer.list_relight_splats(device, queue, encoder, splats, frame);
            self.relight.listed = Some(key);
        }
    }

    /// Keeps the sun's shadow map of splats and meshes up to date while
    /// the sun casts shadows and either splats are relit
    /// ([`crate::Relight::region`] and `sun_shadows` set) or splats can
    /// shade meshes ([`crate::Lighting::splat_shadow_region`], a shown
    /// casting splat layer and a mesh), and drops it otherwise.
    /// Call once a frame before [`SceneRenderer::prepare`] and
    /// [`SplatRenderer::prepare`].
    pub fn update_sun_shadows(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        frame: &SceneFrame,
        mut splats: Option<(&SplatRenderer, &mut GpuSplats)>,
        splat_frame: &FrameParams,
    ) {
        let relit = splat_frame
            .relight
            .filter(|r| r.sun_shadows)
            .and_then(|r| r.region);
        let shade_meshes = || {
            let casting = splats.as_ref().is_some_and(|(_, gpu)| !gpu.is_empty())
                && splat_frame
                    .layers
                    .iter()
                    .any(|l| l.visible && l.contact_shadows.casts);
            casting && !frame.draws.is_empty()
        };
        let region = relit.or_else(|| {
            frame
                .lighting
                .splat_shadow_region
                .filter(|_| shade_meshes())
        });
        let sun = frame.lighting.sun.filter(|s| s.shadows);
        let (Some((center, radius)), Some(sun)) = (region, sun) else {
            if let Some((renderer, gpu)) = splats {
                renderer.set_sun_shadow(device, gpu, None);
            }
            if self.relight.sun.gpu.is_some() {
                self.relight.sun = Default::default();
                self.rebind_frame(device);
            }
            return;
        };
        if self.relight.sun.gpu.is_none() {
            self.relight.sun.gpu = Some(SunGpu::new(device, self));
        }

        let radius = radius.max(1e-3);
        let view = sun_view(center, radius, sun.direction.normalize());
        let matrix = view.proj * view.view;
        let casters = self.sky_casters(&frame.draws);
        if let Some((renderer, splats)) = &mut splats {
            self.list_relight_splats(device, queue, encoder, renderer, splats, splat_frame);
        }
        let gpu = self.relight.sun.gpu.as_mut().expect("made above");

        // The splats alone, when they or the sun changed.
        let splat_key = SplatMapKey {
            matrix,
            splats: splats
                .as_ref()
                .map(|(_, gpu)| SplatKey::new(gpu, splat_frame)),
        };
        if self.relight.sun.splat_key.as_ref() != Some(&splat_key) {
            self.relight.sun.splat_key = Some(splat_key);
            self.relight.sun.splat_version = self.relight.sun.splat_version.wrapping_add(1);
            let target = gpu.splat_map.create_view(&Default::default());
            match &mut splats {
                Some((renderer, splats)) => renderer.draw_casting_occluders(
                    device,
                    queue,
                    encoder,
                    splats,
                    splat_frame,
                    SUN_SLOT,
                    &view,
                    &target,
                ),
                None => drop(depth_pass(encoder, "sun shadow splats", &target)),
            }
        }

        // Then the meshes on a copy, when they moved or the splats did.
        let key = MapKey {
            splat_version: self.relight.sun.splat_version,
            casters: casters.key.clone(),
        };
        if self.relight.sun.key.as_ref() != Some(&key) {
            self.relight.sun.key = Some(key);
            self.relight.sun.version = self.relight.sun.version.wrapping_add(1);
            encoder.copy_texture_to_texture(
                gpu.splat_map.as_image_copy(),
                gpu.map.as_image_copy(),
                gpu.map.size(),
            );
            if casters.uniforms.len() as u64 > gpu.draws.size() {
                let count = (casters.uniforms.len() as u64 / self.draws.stride).next_power_of_two();
                (gpu.draws, gpu.draw_group) = self.draws.buffer_for(device, count);
            }
            queue.write_buffer(&gpu.draws, 0, &casters.uniforms);
            queue.write_buffer(
                &gpu.light,
                0,
                bytemuck::bytes_of(&matrix.to_cols_array_2d()),
            );
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("sun shadow meshes"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &gpu.map_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            draw_casters(
                &mut pass,
                &self.cache,
                &self.shadow.pipelines,
                &gpu.light_group,
                &gpu.draw_group,
                &casters.items,
            );
        }

        let texel = 2.0 * radius / SUN_MAP_SIZE as f32;
        if let Some((renderer, splats)) = splats {
            let params = SunShadowParams {
                matrix,
                texel,
                depth_scale: 1.0 / view.far,
                version: self.relight.sun.version,
            };
            renderer.set_sun_shadow(device, splats, Some((&gpu.map_view, params)));
        }
        let first = self.relight.sun.shown.is_none();
        self.relight.sun.shown = Some(ShadowMap {
            matrix,
            texel,
            enabled: true,
        });
        if first {
            self.rebind_frame(device);
        }
    }

    /// The sun's shadow map the mesh shader samples.
    pub(super) fn shown_shadow_view(&self) -> &wgpu::TextureView {
        self.relight
            .sun
            .shown()
            .map_or(&self.shadow.view, |(view, _)| view)
    }
}
