//! Uploading splat clouds: packing splats into the GPU layout, the buffers
//! a cloud is held in, and keeping them in step with edits.

use std::ops::Range;

use gw_core::encoding::SH_C0;
use gw_core::{Gaussian, SplatCloud, SplatState};
use gw_gpu::compute::{dispatch_size, max_binding_bytes};
use rayon::prelude::*;

use super::draw::draw_args_buffer;
use super::layouts::PassBuffers;
use super::sh_parts::ShParts;
use super::{GpuSplats, MAX_LAYERS, SplatRenderer, storage_buffer};
use crate::attributes::{AttributeBuffers, AttributeInputs};
use crate::filter::ready;
use crate::pick::PickBuffers;
use crate::placement::LayerGpu;
use crate::selection::SelectionBuffers;

#[derive(Debug)]
pub enum UploadError {
    /// The cloud does not fit in one storage buffer on this device.
    TooLarge { splats: usize, max_splats: usize },
}

impl std::fmt::Display for UploadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooLarge { splats, max_splats } => write!(
                f,
                "{splats} splats exceed this GPU's buffer limit of {max_splats} splats"
            ),
        }
    }
}

impl std::error::Error for UploadError {}

/// Bytes per splat of the covariance buffer.
const COV_BYTES: u64 = 24;
/// Bytes per splat of `projected_out` (`splat.wgsl`): a view depth and a record
/// (`RECORD_WORDS` in `splat.wgsl`).
const PROJECTED_BYTES: u64 = 4 + RECORD_BYTES;
/// The bits of the depth keys the drawn splats are sorted by: `cs_compact`
/// fits the frame's depths into them (see `sort_key` in `splat.wgsl`).
const SORT_KEY_BITS: u32 = 16;
const RECORD_BYTES: u64 = 28;

/// `u32` words per splat holding RGB f16 triples for SH degrees `0..=degree`.
fn sh_words(degree: u32) -> u32 {
    let coeffs = (degree + 1) * (degree + 1);
    (coeffs * 3).div_ceil(2)
}

/// Splats per hash in [`GpuSplats::state_hashes`]: the app's dirty chunks,
/// so its writes cover whole chunks.
const STATE_CHUNK: usize = gw_core::DirtyChunks::CHUNK;

/// Per [`STATE_CHUNK`] splats, a hash of their state without the selected
/// and locked flags.
#[derive(Default)]
pub(super) struct StateHashes(Vec<u64>);

impl StateHashes {
    /// Rehashes the chunks of `n` splats that `range` covers; returns whether
    /// any of them changed in more than the selected and locked flags. A
    /// range that doesn't cover whole chunks counts as changed: the chunks'
    /// other splats may not have been written yet.
    fn update(
        &mut self,
        n: usize,
        state: &[SplatState],
        layer_of: &[u16],
        range: Range<usize>,
    ) -> bool {
        let aligned = range.start.is_multiple_of(STATE_CHUNK)
            && (range.end.is_multiple_of(STATE_CHUNK) || range.end == n)
            && state.len() >= n
            && layer_of.len() >= n;
        let chunks = n.div_ceil(STATE_CHUNK);
        // Chunks never hashed get a value no hash is likely to match.
        self.0.resize(chunks, u64::MAX);
        let first = range.start / STATE_CHUNK;
        let hashes = &mut self.0[first..range.end.div_ceil(STATE_CHUNK)];
        if !aligned {
            hashes.fill(u64::MAX);
            return true;
        }
        // In parallel: each hash is a long chain of multiplies, which one
        // core works through only one at a time. `reduce`, unlike `any`,
        // doesn't stop early, so every chunk's hash is stored.
        hashes
            .par_iter_mut()
            .enumerate()
            .map(|(k, old)| {
                let chunk = first + k;
                let splats = chunk * STATE_CHUNK..((chunk + 1) * STATE_CHUNK).min(n);
                let hash = state_hash(&state[splats.clone()], &layer_of[splats]);
                let changed = *old != hash;
                *old = hash;
                changed
            })
            .reduce(|| false, |a, b| a || b)
    }
}

/// FNV-1a over the splats' layers and flags, leaving out the flags that
/// don't change what shadow maps see.
fn state_hash(state: &[SplatState], layer_of: &[u16]) -> u64 {
    let ignored = SplatState::SELECTED | SplatState::LOCKED;
    state
        .iter()
        .zip(layer_of)
        .fold(0xcbf2_9ce4_8422_2325, |h, (s, &layer)| {
            let word = u64::from(s.bits() & !ignored.bits()) | (u64::from(layer) << 8);
            (h ^ word).wrapping_mul(0x0000_0100_0000_01b3)
        })
}

/// Highest SH degree fully present in `sh_rest_count` extra coefficients.
fn sh_degree_of(sh_rest_count: usize) -> u32 {
    match sh_rest_count / 3 {
        15.. => 3,
        8.. => 2,
        3.. => 1,
        _ => 0,
    }
}

/// Most splats `device` can hold: the biggest per splat of the buffers bound
/// whole is the limit (the SH is in parts).
fn max_splats(device: &wgpu::Device) -> usize {
    (max_binding_bytes(device) / COV_BYTES.max(PROJECTED_BYTES)) as usize
}

/// The layer table: storage for most shaders, a uniform for `splat.wgsl`.
fn layers_buffer(device: &wgpu::Device) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("splat layers"),
        size: (MAX_LAYERS * size_of::<LayerGpu>()) as u64,
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::UNIFORM
            | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// Splats [`pack_into`] packs at a time (~9 MB at SH degree 3).
const PACK_WINDOW: usize = 1 << 16;

/// Converts splats `start..` of `cloud` to the GPU layout straight into
/// the staging memory `centers`, `covs` and `sh` (as many splats as they
/// hold: 16, [`COV_BYTES`] and `sh_words(sh_degree) * 4` bytes each).
/// Packing everything into `Vec`s for `Queue::write_buffer`, which copies
/// them into staging memory, would hold the packed splats twice: on a big
/// upload, gigabytes. Here only a window of them is held.
fn pack_into(
    cloud: &SplatCloud,
    start: usize,
    sh_degree: u32,
    mut centers: wgpu::WriteOnly<'_, [u8]>,
    mut covs: wgpu::WriteOnly<'_, [u8]>,
    mut sh: wgpu::WriteOnly<'_, [u8]>,
) {
    let halves = sh_words(sh_degree) as usize * 2;
    let n = centers.len() / 16;
    let window = n.min(PACK_WINDOW);
    // Padding halves of SH are never written, so they stay zero.
    let mut packed_centers = vec![[0.0f32; 4]; window];
    let mut packed_covs = vec![[0.0f32; 6]; window];
    let mut packed_sh = vec![0u16; window * halves];
    let chunk = window.div_ceil(rayon::current_num_threads()).max(4096);
    for first in (0..n).step_by(PACK_WINDOW) {
        let len = (n - first).min(PACK_WINDOW);
        let c = &mut packed_centers[..len];
        let v = &mut packed_covs[..len];
        let s = &mut packed_sh[..len * halves];
        c.par_chunks_mut(chunk)
            .zip(v.par_chunks_mut(chunk))
            .zip(s.par_chunks_mut(chunk * halves))
            .enumerate()
            .for_each(|(k, ((c, v), s))| {
                pack_range(cloud, start + first + k * chunk, c, v, s, sh_degree)
            });
        // On this thread: wgpu 30's `WriteOnly` (a `&mut [u8]` that can't be
        // read, for write-combined memory) isn't `Send` for slices.
        let bytes = |per_splat: usize| first * per_splat..(first + len) * per_splat;
        centers
            .slice(bytes(16))
            .copy_from_slice(bytemuck::cast_slice(c));
        covs.slice(bytes(COV_BYTES as usize))
            .copy_from_slice(bytemuck::cast_slice(v));
        sh.slice(bytes(halves * 2))
            .copy_from_slice(bytemuck::cast_slice(s));
    }
}

/// Packs splats `start..start + centers.len()` into the given output slices.
fn pack_range(
    cloud: &SplatCloud,
    start: usize,
    centers: &mut [[f32; 4]],
    covs: &mut [[f32; 6]],
    sh: &mut [u16],
    sh_degree: u32,
) {
    let halves = sh_words(sh_degree) as usize * 2;
    let rest_per_channel = cloud.sh_rest_count() / 3;
    let coeffs = ((sh_degree + 1) * (sh_degree + 1)) as usize;
    for (j, (center, cov)) in centers.iter_mut().zip(covs.iter_mut()).enumerate() {
        let i = start + j;
        let [x, y, z] = cloud.positions[i];
        let drawn = cloud.gaussian(i);
        *center = [x, y, z, drawn.opacity];
        *cov = covariance(&drawn);

        let out = &mut sh[j * halves..][..coeffs * 3];
        let rest = cloud.sh_rest.row(i);
        for c in 0..3 {
            out[c] = half::f16::from_f32(0.5 + SH_C0 * cloud.sh_dc[i][c]).to_bits();
            for k in 1..coeffs {
                // PLY stores f_rest channel-major: all red, then green, then blue.
                let value = rest[c * rest_per_channel + k - 1];
                out[k * 3 + c] = half::f16::from_f32(value).to_bits();
            }
        }
    }
}

/// `splat`'s 3D covariance as its upper triangle: xx, xy, xz, yy, yz, zz.
fn covariance(splat: &Gaussian) -> [f32; 6] {
    let m = splat.axes();
    let c = m * m.transpose();
    [
        c.x_axis.x, c.y_axis.x, c.z_axis.x, c.y_axis.y, c.z_axis.y, c.z_axis.z,
    ]
}

impl SplatRenderer {
    /// Converts `cloud` to the GPU layout and uploads it, in buffers that fit
    /// it exactly. State is all zero; see [`GpuSplats::write_state`].
    ///
    /// If the GPU hasn't the memory for all SH coefficients, lower degrees
    /// are kept and the rest dropped; see [`GpuSplats::sh_degree`].
    pub fn upload(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        cloud: &SplatCloud,
    ) -> Result<GpuSplats, UploadError> {
        let mut splats = self.begin_upload(device, cloud)?;
        splats.write_splats(queue, cloud, &[0..cloud.len()]);
        Ok(splats)
    }

    /// [`Self::upload`], but for the splats themselves, which the caller
    /// writes ([`GpuSplats::write_splats`]) a range at a time: a big cloud at
    /// once keeps the GPU's queue, and on the web the browser, busy for many
    /// frames. New buffers hold zeros, so splats not written yet have no
    /// opacity and aren't drawn.
    pub fn begin_upload(
        &self,
        device: &wgpu::Device,
        cloud: &SplatCloud,
    ) -> Result<GpuSplats, UploadError> {
        let n = cloud.len();
        let max_splats = max_splats(device);
        if n > max_splats {
            return Err(UploadError::TooLarge {
                splats: n,
                max_splats,
            });
        }
        let sh_degree = sh_degree_of(cloud.sh_rest_count());
        let mut splats = self.allocate(device, n as u32, cloud.sh_rest_count(), sh_degree);
        splats.set_count(n as u32);
        Ok(splats)
    }

    /// Fits `splats` to `cloud`'s splat count after edits, keeping what is
    /// already uploaded: fewer splats only lowers the count; more reallocates
    /// with some headroom (copying the old contents on the GPU) if they don't
    /// fit. Data and state of added splats are *not* written; the caller
    /// writes them with the other changes.
    ///
    /// Returns `true` if everything was uploaded again instead (the SH layout
    /// changed), in which case the caller must rewrite all of the state.
    pub fn resize(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        splats: &mut GpuSplats,
        cloud: &SplatCloud,
    ) -> Result<bool, UploadError> {
        let n = cloud.len();
        if cloud.sh_rest_count() != splats.sh_rest_count {
            *splats = self.upload(device, queue, cloud)?;
            return Ok(true);
        }
        if n <= splats.capacity as usize {
            splats.set_count(n as u32);
            return Ok(false);
        }
        let max_splats = max_splats(device);
        if n > max_splats {
            return Err(UploadError::TooLarge {
                splats: n,
                max_splats,
            });
        }
        // Headroom, so pasting again doesn't reallocate again right away.
        let capacity = (n + n / 4).min(max_splats);
        // Lower memory peaks on big scenes: old and new buffers both exist
        // while the data is copied, but the working buffers aren't copied,
        // so they go before the new ones are made. wgpu frees a buffer only
        // once the GPU is done with it, so the waits here and after the
        // copy let it free them right away rather than at a later frame,
        // after the added splats' staging memory has been made too. (On the
        // web the waits are no-ops and the browser frees them itself.)
        splats.free_working_buffers();
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        let mut grown = self.allocate(
            device,
            capacity as u32,
            cloud.sh_rest_count(),
            splats.sh_degree,
        );
        if grown.sh_degree != splats.sh_degree {
            // No memory for as many SH degrees next to the old buffers and
            // with the headroom: start over without either.
            drop(grown);
            splats.free_data_buffers();
            let _ = device.poll(wgpu::PollType::wait_indefinitely());
            *splats = self.upload(device, queue, cloud)?;
            return Ok(true);
        }
        let old = u64::from(splats.count);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("grow splat buffers"),
        });
        for (from, to, bytes_per_splat) in [
            (&splats.centers, &grown.centers, 16),
            (&splats.covs, &grown.covs, COV_BYTES),
            (&splats.state, &grown.state, 4),
        ] {
            if old > 0 {
                encoder.copy_buffer_to_buffer(from, 0, to, 0, old * bytes_per_splat);
            }
        }
        splats.sh.copy_to(&mut encoder, &grown.sh, splats.count);
        // Contact shadows keep showing until they're worked out again
        // (one byte per splat, copied in whole words).
        if old > 0 {
            encoder.copy_buffer_to_buffer(
                &splats.contact_shade,
                0,
                &grown.contact_shade,
                0,
                old.div_ceil(4) * 4,
            );
        }
        grown.contact_strength = splats.contact_strength;
        // The copied state has the marks.
        grown.tints = std::mem::take(&mut splats.tints);
        // Submitted now, so the copies run before the writes of the added
        // splats, which go out with the next submission.
        queue.submit([encoder.finish()]);
        grown.set_count(n as u32);
        *splats = grown;
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        Ok(false)
    }

    /// Creates the SH's buffers for `capacity` splats at `degree`, or at the
    /// highest one below it that the GPU has the memory for, and returns
    /// which. (On the web the answer comes too late to try another.)
    fn allocate_sh(&self, device: &wgpu::Device, capacity: u32, degree: u32) -> (ShParts, u32) {
        let max_bytes = self.sh_part_bytes.min(max_binding_bytes(device));
        let make = |degree| ShParts::new(device, capacity, sh_words(degree), max_bytes);
        for degree in (1..=degree).rev() {
            let scope = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
            let sh = make(degree);
            if !matches!(ready(scope.pop()), Some(Some(_))) {
                return (sh, degree);
            }
        }
        (make(0), 0)
    }

    /// Creates buffers for up to `capacity` splats, with none drawn yet, for
    /// SH up to `sh_degree` ([`Self::allocate_sh`]).
    fn allocate(
        &self,
        device: &wgpu::Device,
        capacity: u32,
        sh_rest_count: usize,
        sh_degree: u32,
    ) -> GpuSplats {
        let n64 = u64::from(capacity);
        let centers = storage_buffer(device, "splat centers", n64 * 16);
        let covs = storage_buffer(device, "splat covariances", n64 * COV_BYTES);
        let sort = self.sorter.create_buffers(
            device,
            capacity,
            SORT_KEY_BITS,
            wgpu::BufferUsages::empty(),
        );
        let projected = storage_buffer(device, "splat projected", n64 * PROJECTED_BYTES);
        // After the other big ones, which the splats can't be drawn without.
        let (sh, sh_degree) = self.allocate_sh(device, capacity, sh_degree);
        // One word per splat: state flags and layer index.
        let state = storage_buffer(device, "splat state", n64 * 4);
        let layers = layers_buffer(device);
        let selection = SelectionBuffers::new(
            device,
            &self.select,
            &centers,
            &covs,
            &state,
            &layers,
            capacity,
        );
        let pick = PickBuffers::new(device, &self.pick, &centers, &covs, &state, &layers);
        let attributes = AttributeBuffers::new(
            device,
            &self.attributes,
            AttributeInputs {
                centers: &centers,
                covs: &covs,
                sh: &sh,
                state: &state,
                layers: &layers,
                hits: &selection.hits,
            },
        );
        let contact_shade = storage_buffer(device, "splat contact shadows", n64.div_ceil(4) * 4);
        let (groups_x, groups_y) = dispatch_size(capacity.div_ceil(256));
        // Per workgroup a count, then the least and greatest depth keys
        // (`splat.wgsl`), and the frame's two after them.
        let group_counts = storage_buffer(
            device,
            "splat group counts",
            (3 * u64::from(groups_x * groups_y) + 2) * 4,
        );
        let draw_args = draw_args_buffer(device);

        let groups = self.pass_bind_groups(
            device,
            &PassBuffers {
                centers: &centers,
                covs: &covs,
                sh: &sh,
                state: &state,
                hits: &selection.hits,
                layers: &layers,
                contact_shade: &contact_shade,
                projected: &projected,
                group_counts: &group_counts,
                draw_args: &draw_args,
                sort: &sort,
            },
        );

        static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        GpuSplats {
            id: NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            contact_shade,
            contact_strength: 0.0,
            contact_shadows: None,
            sun: None,
            sky_light: None,
            relight_group: None,
            soft: None,
            relight_list: None,
            preview: None,
            count: 0,
            capacity,
            sh_rest_count,
            sh_degree,
            sh_words: sh_words(sh_degree),
            centers,
            covs,
            sh,
            groups,
            sort,
            draw_args,
            projected,
            projected_for: None,
            generation: 0,
            placement: 0,
            state_hashes: StateHashes::default(),
            tints: Vec::new(),
            state,
            layers,
            selection,
            pick,
            attributes,
            values: None,
        }
    }
}

impl GpuSplats {
    /// Frees the per-splat buffers that are worked out again each frame or
    /// on first use, ahead of [`SplatRenderer::resize`] replacing these
    /// buffers. They can't be drawn with afterwards.
    ///
    /// The big ones are `destroy`ed rather than dropped: bind groups hold
    /// handles to them too (a `wgpu::Buffer` is reference counted), so
    /// dropping ours alone wouldn't free them.
    fn free_working_buffers(&mut self) {
        self.projected.destroy();
        self.sort.destroy();
        // Made again on first use, as the replacement starts without them.
        self.relight_group = None;
        self.contact_shadows = None;
        self.sun = None;
        self.sky_light = None;
        self.soft = None;
        self.relight_list = None;
        self.values = None;
        self.preview = None;
    }

    /// Frees the buffers of the splats' data too, the big ones that are left
    /// after [`Self::free_working_buffers`], ahead of a new upload.
    fn free_data_buffers(&mut self) {
        self.centers.destroy();
        self.covs.destroy();
        for part in self.sh.parts() {
            part.sh.destroy();
        }
    }

    fn set_count(&mut self, count: u32) {
        if count != self.count {
            self.count = count;
            self.moved();
        }
    }

    /// Bytes [`Self::write_splats`] and [`Self::write_state`] send per splat.
    pub fn bytes_per_splat(&self) -> usize {
        (16 + COV_BYTES) as usize + self.sh_words as usize * 4 + 4
    }

    /// Re-uploads splats `ranges` of `cloud` after edits. The cloud must
    /// have the splat count last given to [`SplatRenderer::resize`].
    pub fn write_splats(
        &mut self,
        queue: &wgpu::Queue,
        cloud: &SplatCloud,
        ranges: &[Range<usize>],
    ) {
        assert_eq!(cloud.len(), self.len(), "splat count changed");
        // Whole u32 words per splat, so offsets and sizes stay 4-byte aligned.
        let sh_bytes = u64::from(self.sh_words) * 4;
        if ranges.iter().any(|range| !range.is_empty()) {
            self.moved();
        }
        let pieces = ranges
            .iter()
            .flat_map(|range| self.sh.pieces(range.clone()));
        for (range, sh, sh_at) in pieces {
            let (first, n) = (range.start as u64, range.len() as u64);
            // Staging memory, copied into the buffers at the next submit.
            let views = [
                (&self.centers, first * 16, 16),
                (&self.covs, first * COV_BYTES, COV_BYTES),
                (sh, sh_at, sh_bytes),
            ]
            .map(|(buffer, at, bytes)| {
                let size = wgpu::BufferSize::new(n * bytes).expect("splats take bytes");
                queue.write_buffer_with(buffer, at, size)
            });
            let (mut centers, mut covs, mut sh) = match views {
                [Some(centers), Some(covs), Some(sh)] => (centers, covs, sh),
                partial => {
                    // wgpu has told the device's error handler why (out of
                    // memory?). What did get staging memory gets zeros:
                    // invisible splats rather than whatever it held.
                    for mut view in partial.into_iter().flatten() {
                        view.slice(..).fill(0);
                    }
                    log::error!("no staging memory for {n} splats");
                    continue;
                }
            };
            pack_into(
                cloud,
                range.start,
                self.sh_degree,
                centers.slice(..),
                covs.slice(..),
                sh.slice(..),
            );
        }
    }

    /// Mirrors the document's per-splat state (selection, deletion, ...) and
    /// layer membership for splats `ranges` to the GPU, with the tints they're
    /// marked with: one word per splat, as `project.wgsl`'s `state_flags`,
    /// `state_layer` and `state_tint` read it.
    pub fn write_state(
        &mut self,
        queue: &wgpu::Queue,
        state: &[SplatState],
        layer_of: &[u16],
        ranges: &[Range<usize>],
    ) {
        for range in ranges.iter().filter(|r| !r.is_empty()) {
            assert!(range.end <= self.len(), "state beyond the splat count");
            let tints = &self.tints;
            let words: Vec<u32> = state[range.clone()]
                .par_iter()
                .zip(&layer_of[range.clone()])
                .enumerate()
                .map(|(k, (s, &layer))| {
                    let tint = tint_of(tints, range.start + k);
                    u32::from(s.bits()) | (u32::from(layer) << 8) | (u32::from(tint) << 24)
                })
                .collect();
            queue.write_buffer(
                &self.state,
                range.start as u64 * 4,
                bytemuck::cast_slice(&words),
            );
            // Selected splats may sort differently while a transform is previewed.
            self.changed();
            if self
                .state_hashes
                .update(self.len(), state, layer_of, range.clone())
            {
                self.placement += 1;
            }
        }
    }

    /// Marks splats to be drawn tinted: splat `i` in look `tints[i]` of
    /// [`FrameTints::looks`](super::FrameTints::looks), counted from 1; 0
    /// marks none, nor are splats past its end. Replaces the marks there
    /// were, and sends only what changed. `state` and `layer_of` are the
    /// document's, as [`Self::write_state`] takes them.
    pub fn write_tints(
        &mut self,
        queue: &wgpu::Queue,
        state: &[SplatState],
        layer_of: &[u16],
        tints: Vec<u8>,
    ) {
        let old = std::mem::replace(&mut self.tints, tints);
        let n = self.len();
        let changed: Vec<Range<usize>> = (0..n)
            .step_by(STATE_CHUNK)
            .map(|start| start..(start + STATE_CHUNK).min(n))
            .filter(|chunk| {
                chunk
                    .clone()
                    .any(|i| tint_of(&old, i) != tint_of(&self.tints, i))
            })
            .collect();
        self.write_state(queue, state, layer_of, &changed);
    }
}

/// The tint `tints` marks splat `i` with, 0 for none.
fn tint_of(tints: &[u8], i: usize) -> u8 {
    tints.get(i).copied().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use glam::{Quat, Vec3};

    use super::*;

    #[test]
    fn covariance_of_axis_aligned_splat() {
        let c = covariance(&Gaussian {
            rotation: Quat::IDENTITY,
            scale: Vec3::new(1.0, 2.0, 3.0),
            opacity: 1.0,
        });
        let expected = [1.0, 0.0, 0.0, 4.0, 0.0, 9.0];
        for (a, b) in c.iter().zip(expected) {
            assert!((a - b).abs() < 1e-5, "{c:?}");
        }
    }

    #[test]
    fn covariance_of_rotated_splat() {
        // 90° about Z swaps the x and y extents.
        let c = covariance(&Gaussian {
            rotation: Quat::from_rotation_z(std::f32::consts::FRAC_PI_2),
            scale: Vec3::new(2.0, 1.0, 1.0),
            opacity: 1.0,
        });
        assert!(
            (c[0] - 1.0).abs() < 1e-5 && (c[3] - 4.0).abs() < 1e-5,
            "{c:?}"
        );
    }

    #[test]
    fn state_hashes_ignore_selecting_and_locking() {
        // Two and a half chunks.
        let n = STATE_CHUNK * 5 / 2;
        let mut state = vec![SplatState::default(); n];
        let mut layer_of = vec![0u16; n];
        let mut hashes = StateHashes::default();
        assert!(hashes.update(n, &state, &layer_of, 0..n), "first write");
        assert!(!hashes.update(n, &state, &layer_of, 0..n), "same state");

        // What the app writes: whole chunks, the last one cut short.
        let last = 2 * STATE_CHUNK..n;
        state[n - 1].set(SplatState::SELECTED, true);
        state[n - 2].set(SplatState::LOCKED, true);
        assert!(!hashes.update(n, &state, &layer_of, last.clone()));
        state[n - 1].set(SplatState::HIDDEN, true);
        assert!(hashes.update(n, &state, &layer_of, last.clone()));
        state[0].set(SplatState::DELETED, true);
        assert!(hashes.update(n, &state, &layer_of, 0..STATE_CHUNK));
        layer_of[STATE_CHUNK] = 1;
        assert!(hashes.update(n, &state, &layer_of, STATE_CHUNK..2 * STATE_CHUNK));

        // Part of a chunk: its other splats may be written later, so it
        // counts as changed, and so does the next whole write of it.
        assert!(hashes.update(n, &state, &layer_of, 1..2));
        assert!(hashes.update(n, &state, &layer_of, 0..STATE_CHUNK));
        assert!(!hashes.update(n, &state, &layer_of, 0..STATE_CHUNK));
    }

    #[test]
    fn sh_layout() {
        assert_eq!(sh_degree_of(0), 0);
        assert_eq!(sh_degree_of(9), 1);
        assert_eq!(sh_degree_of(45), 3);
        assert_eq!(sh_words(0), 2);
        assert_eq!(sh_words(3), 24);
    }

    #[test]
    fn packing_into_staging_memory_matches_packing_each_splat() {
        // More than a window, from an offset, at an SH degree with a padding
        // half (2: 27 halves in 14 words) and one without (3).
        let n = PACK_WINDOW + 1000;
        let start = 7;
        let mut cloud = SplatCloud::with_capacity(start + n, 45);
        for i in 0..start + n {
            let f = i as f32;
            cloud.positions.push([f, -f, 0.5 * f]);
            cloud.scales.push([-1.0, -2.0, f * 1e-5]);
            cloud.rotations.push([1.0, 0.0, 0.0, 0.0]);
            cloud.opacities.push(f * 1e-4);
            cloud.sh_dc.push([0.1, 0.2, 0.3]);
            cloud
                .sh_rest
                .extend((0..45).map(|k| k as f32 * 0.01 + f * 1e-6));
        }
        for degree in [2, 3] {
            let halves = sh_words(degree) as usize * 2;
            let mut centers = vec![0u8; n * 16];
            let mut covs = vec![0u8; n * COV_BYTES as usize];
            // Not zero, to see that padding halves are written.
            let mut sh = vec![0xAAu8; n * halves * 2];
            pack_into(
                &cloud,
                start,
                degree,
                wgpu::WriteOnly::from_mut(centers.as_mut_slice()),
                wgpu::WriteOnly::from_mut(covs.as_mut_slice()),
                wgpu::WriteOnly::from_mut(sh.as_mut_slice()),
            );

            let mut want_centers = vec![[0.0f32; 4]; n];
            let mut want_covs = vec![[0.0f32; 6]; n];
            let mut want_sh = vec![0u16; n * halves];
            pack_range(
                &cloud,
                start,
                &mut want_centers,
                &mut want_covs,
                &mut want_sh,
                degree,
            );
            assert!(centers == bytemuck::cast_slice::<_, u8>(&want_centers));
            assert!(covs == bytemuck::cast_slice::<_, u8>(&want_covs));
            assert!(
                sh == bytemuck::cast_slice::<_, u8>(&want_sh),
                "degree {degree}"
            );
        }
    }
}
