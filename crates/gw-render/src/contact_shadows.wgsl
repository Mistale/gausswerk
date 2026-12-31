// Contact shadows on splats. `project.wgsl` is prepended.
//
// Casters that stand apart form clusters, each with a run of its own over
// maps around it (`scene/contact_shadows.rs`). A splat is shaded in the run of
// the cluster nearest to it, and blocks the sky in all whose maps see it.
//
// `cull` (once per cluster) lists the splats any direction's map can see:
// only those are drawn into the maps and shaded. `args` turns their count
// into indirect draw and dispatch arguments. `main` adds one batch of sky
// directions to each listed splat's running sums and, after the last batch,
// works out its own darkening and adds what it lost and kept to the cells
// around it. `pool` then gives each the darkening of its neighbourhood (or
// its own, with no cells), which the splat shader applies.
//
// The neighbourhood evens out neighbours that face different ways or that
// the capture's other splats half hide: each counts as much as it saw of the
// sky, so splats that saw little take on the darkening around them.
//
// A splat's color has the occlusion by what it was captured with baked in:
// for captured splats all captured layers, for those of an added layer that
// layer. Only what everything else (meshes, the other splats) adds counts:
// per direction, `seen` is whether the sky is open past what it was captured
// with, and the darkening is Σ w·seen·(1 − open past the rest) / (Σ w·seen +
// bounce). Directions the former blocks drop out of both sums, so a splat
// that nothing else shades keeps exactly its color.
//
// `bounce` is the light a splat got from below the horizon (off the ground
// and what's around), which no sky direction stands for and meshes above
// don't block: without it, a wall under eaves, which sees little sky, would
// lose nearly all its light to a mesh that blocks the little it sees.

struct ContactShadowParams {
    // World to each direction's depth map (orthographic, depth 0–1).
    matrices: array<mat4x4<f32>, 4>,
    // xyz: unit direction towards the sky; w: depth-map units per world unit.
    dirs: array<vec4<f32>, 4>,
    // x: directions in this batch, y: bit 0 = first batch (start from zero),
    // bit 1 = last batch (write the result), z: splat count, w: workgroups
    // along x for a dispatch over all splats (`cull`).
    counts: vec4<u32>,
    // Each direction's depth-map texel size in world units.
    texels: vec4<f32>,
    // xyz: the scene's up.
    up: vec4<f32>,
    // x: the neighbourhood cells' size (0: each splat keeps its own).
    pool: vec4<f32>,
    // The box around each cluster's casters; `lo.w`: its size.
    cluster_lo: array<vec4<f32>, 4>,
    cluster_hi: array<vec4<f32>, 4>,
    // x: the cluster this batch is for, y: how many there are.
    cluster: vec4<u32>,
    place: Placement,
    lattice: array<vec4<f32>, 256>,
};

@group(0) @binding(0) var<uniform> sky: ContactShadowParams;
@group(0) @binding(1) var<storage, read> centers: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read> covs: array<f32>;
@group(0) @binding(3) var<storage, read> state: array<u32>;
@group(0) @binding(4) var<storage, read> layers: array<LayerGpu>;
// Per listed splat, two words × SUM_SCALE: Σ w·seen·open (low 16 bits) and
// Σ w·seen (high), then Σ w over every direction.
@group(0) @binding(5) var<storage, read_write> sums: array<u32>;
// Per splat, four to a word: the darkening × 255. Cleared before the first
// cluster; `pool` ORs in the bytes of the splats shaded with its cluster.
@group(0) @binding(6) var<storage, read_write> shade: array<atomic<u32>>;
// This batch's depth maps of the meshes, of the captured splat layers and of
// the added ones, each alone; and which splat each texel of the last shows.
@group(0) @binding(7) var mesh_maps: texture_depth_2d_array;
@group(0) @binding(8) var splat_maps: texture_depth_2d_array;
@group(0) @binding(9) var map_sampler: sampler_comparison;
@group(0) @binding(15) var added_maps: texture_depth_2d_array;
@group(0) @binding(16) var added_ids: texture_2d_array<u32>;
// The listed splats (in no particular order) and how many there are.
@group(0) @binding(10) var<storage, read_write> candidates: array<u32>;
@group(0) @binding(11) var<storage, read_write> candidate_count: atomic<u32>;

// All of a cluster's maps, for `cull`.
struct CullParams {
    matrices: array<mat4x4<f32>, 64>,
    // The world box around everything the maps see.
    lo: vec4<f32>,
    hi: vec4<f32>,
};

@group(0) @binding(12) var<uniform> cull_params: CullParams;
// Indirect arguments: a draw (a triangle per listed splat, `vs_main`),
// then a dispatch over the listed splats.
@group(0) @binding(13) var<storage, read_write> indirect: array<u32>;
// The neighbourhood cells: a hash table of POOL_SLOTS entries, three words
// each: a key (0: empty), then Σ blocked and Σ light × POOL_SCALE.
@group(0) @binding(14) var<storage, read_write> cells: array<atomic<u32>>;

// Must match `POOL_SLOTS` in `splat/contact_shadows.rs`.
const POOL_SLOTS: u32 = 2097152u;
// Slots tried for a cell before giving up on it.
const POOL_PROBES: u32 = 16u;
const POOL_SCALE: f32 = 4096.0;
// Less light than this in a splat's cells (× POOL_SCALE): it keeps its own.
const POOL_MIN: f32 = 0.01 * POOL_SCALE;
// In `sums` after the last batch: the splat doesn't receive contact shadows,
// or does from another cluster.
const NOT_RECEIVING: u32 = 0xffffffffu;

const HIDDEN: u32 = 2u;
const DELETED: u32 = 8u;
const SELECTED: u32 = 1u;
// Each direction adds a weight of at most 1, and there are at most 64.
const SUM_SCALE: f32 = 1000.0;
// Light from below the horizon on a wall, relative to what the sky above
// gives it unblocked: ground and surroundings bounce about this much.
const BOUNCE: f32 = 0.5;

// `project.wgsl`'s crop code reads crop volumes through this.
fn layer_entry(i: u32) -> LayerGpu {
    return layers[min(i, arrayLength(&layers) - 1u)];
}

fn lattice_point(i: u32) -> vec3<f32> {
    return sky.lattice[i].xyz;
}

// No soft selection preview here (see `project.wgsl`): only the splat pass
// shows it.
fn soft_size() -> vec3<i32> {
    return vec3<i32>(0);
}

fn soft_level(c: vec3<i32>) -> f32 {
    return 1.0;
}

// Splat `i` placed in the world (as drawn) and its layer's contact shadow
// flags, if it's drawn at all.
fn placed_splat(i: u32, placed: ptr<function, Placed>, contact: ptr<function, u32>) -> bool {
    let word = state[i];
    let flags = state_flags(word);
    let layer = layers[min(state_layer(word), arrayLength(&layers) - 1u)];
    if (flags & (HIDDEN | DELETED)) != 0u || !layer_shows(layer, centers[i].xyz) {
        return false;
    }
    *contact = layer_contact(layer);
    let b = i * 6u;
    let cov3d = mat3x3<f32>(
        covs[b + 0u], covs[b + 1u], covs[b + 2u],
        covs[b + 1u], covs[b + 3u], covs[b + 4u],
        covs[b + 2u], covs[b + 4u], covs[b + 5u],
    );
    *placed = place_splat(sky.place, layer, word, centers[i].xyz, cov3d);
    return true;
}

// The cluster of casters nearest to `p`, for its size. As in `scene/pbr.wgsl`.
fn nearest_cluster(p: vec3<f32>) -> u32 {
    var nearest = 0u;
    var least = 1e30;
    for (var i = 0u; i < sky.cluster.y; i++) {
        let lo = sky.cluster_lo[i];
        let outside = max(max(lo.xyz - p, p - sky.cluster_hi[i].xyz), vec3<f32>(0.0));
        let distance = length(outside) / lo.w;
        if distance < least {
            least = distance;
            nearest = i;
        }
    }
    return nearest;
}

// Lists splat `i` if any of the cluster's maps sees some of it.
@compute @workgroup_size(256)
fn cull(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = gid.x + gid.y * sky.counts.w * 256u;
    if i >= sky.counts.z {
        return;
    }
    var placed: Placed;
    var contact = 0u;
    if !placed_splat(i, &placed, &contact) || (contact & (CONTACT_CASTS | CONTACT_RECEIVES)) == 0u {
        return;
    }
    let c = placed.center;
    // At least three sigmas along its longest axis.
    let r = 3.0 * sqrt(max(placed.cov[0][0] + placed.cov[1][1] + placed.cov[2][2], 0.0));
    if any(c < cull_params.lo.xyz - r) || any(c > cull_params.hi.xyz + r) {
        return;
    }
    for (var k = 0u; k < 64u; k++) {
        let m = cull_params.matrices[k];
        let p = m * vec4<f32>(c, 1.0);
        // The radius in map units, along each of the map's axes.
        let margin = r * vec3<f32>(
            length(vec3<f32>(m[0][0], m[1][0], m[2][0])),
            length(vec3<f32>(m[0][1], m[1][1], m[2][1])),
            length(vec3<f32>(m[0][2], m[1][2], m[2][2])),
        );
        if all(abs(p.xy) <= vec2<f32>(1.0) + margin.xy) && p.z >= -margin.z && p.z <= 1.0 + margin.z {
            candidates[atomicAdd(&candidate_count, 1u)] = i;
            return;
        }
    }
}

// The indirect arguments for the listed splats.
@compute @workgroup_size(1)
fn args() {
    let n = atomicLoad(&candidate_count);
    indirect[0] = 3u * n;
    indirect[1] = 1u;
    indirect[2] = 0u;
    indirect[3] = 0u;
    let groups = (n + 255u) / 256u;
    let x = min(groups, 65535u);
    indirect[4] = x;
    indirect[5] = select(1u, (groups + x - 1u) / max(x, 1u), x > 0u);
    indirect[6] = 1u;
}

// How much of the sky at `uv` of map `j` added layers block: x, layer `own`
// where it's nearer the sky than depth `own_z`; y, the others where they're
// nearer than `z`. Filtered as `map_sampler` does. Where several added
// layers are in the way, the one nearest the sky counts.
fn added_blocks(uv: vec2<f32>, j: u32, own: u32, own_z: f32, z: f32) -> vec2<f32> {
    let size = vec2<i32>(textureDimensions(added_maps));
    let at = uv * vec2<f32>(size) - 0.5;
    let base = floor(at);
    let t = at - base;
    var blocks = vec2<f32>(0.0);
    for (var k = 0u; k < 4u; k++) {
        let o = vec2<u32>(k & 1u, k >> 1u);
        let texel = clamp(vec2<i32>(base) + vec2<i32>(o), vec2<i32>(0), size - 1);
        let depth = textureLoad(added_maps, texel, j, 0);
        if depth >= max(own_z, z) {
            continue;
        }
        let w = select(1.0 - t, t, o == vec2<u32>(1u));
        let is_own = state_layer(state[textureLoad(added_ids, texel, j, 0).x]) == own;
        if is_own && depth < own_z {
            blocks.x += w.x * w.y;
        } else if !is_own && depth < z {
            blocks.y += w.x * w.y;
        }
    }
    return blocks;
}

// Adds this batch to listed splat `slot`'s sums. After the last batch, its
// second word holds its own darkening (0–255, or NOT_RECEIVING), and what it
// lost and kept goes into the cells around it.
fn update(slot: u32, i: u32) {
    let first = (sky.counts.y & 1u) != 0u;
    let last = (sky.counts.y & 2u) != 0u;
    var sum = select(sums[2u * slot], 0u, first);
    var all = select(sums[2u * slot + 1u], 0u, first);
    var axis = vec4<f32>(0.0);
    var placed: Placed;
    var contact = 0u;
    let receives = placed_splat(i, &placed, &contact)
        && (contact & CONTACT_RECEIVES) != 0u
        && nearest_cluster(placed.center) == sky.cluster.x;
    let captured = (contact & CONTACT_CAPTURED) != 0u;
    let own_layer = state_layer(state[i]);
    if receives {
        axis = thinnest_axis(placed.cov);
        var open = f32(sum & 0xffffu) / SUM_SCALE;
        var seen = f32(sum >> 16u) / SUM_SCALE;
        var total = f32(all) / SUM_SCALE;
        for (var j = 0u; j < sky.counts.x; j++) {
            let dir = sky.dirs[j];
            let texel = sky.texels[j];
            let p = sky.matrices[j] * vec4<f32>(placed.center, 1.0);
            let uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
            // (Nearer the sky than the maps begin, nothing within reach is in
            // the way: the lookups find that.)
            if any(uv < vec2<f32>(0.0)) || any(uv > vec2<f32>(1.0)) || p.z > 1.0 {
                continue;
            }
            // The splat's own extent towards the sky, so neither it nor its
            // neighbours on the same surface count as in the way (nor
            // captured splats that an added layer was cut out of).
            let extent = sqrt(max(dot(dir.xyz, placed.cov * dir.xyz), 0.0));
            let own_z = p.z - (2.0 * extent + 2.0 * texel) * dir.w;
            // Meshes and added layers can be right on that surface.
            let z = p.z - (0.5 * extent + 1.5 * texel) * dir.w;
            // How open the sky is past what the splat was captured with, and
            // past the rest.
            var past_own = 1.0;
            var past_rest = textureSampleCompareLevel(mesh_maps, map_sampler, uv, j, z);
            if captured {
                past_own = textureSampleCompareLevel(splat_maps, map_sampler, uv, j, own_z);
                past_rest *= textureSampleCompareLevel(added_maps, map_sampler, uv, j, z);
            } else {
                let blocks = added_blocks(uv, j, own_layer, own_z, z);
                past_own = 1.0 - blocks.x;
                past_rest *= (1.0 - blocks.y) * textureSampleCompareLevel(splat_maps, map_sampler, uv, j, own_z);
            }
            // Lambert's cosine for flat splats; round ones face every way.
            let w = mix(1.0, abs(dot(axis.xyz, dir.xyz)), axis.w);
            open += w * past_own * past_rest;
            seen += w * past_own;
            total += w;
        }
        sum = u32(round(open * SUM_SCALE)) | (u32(round(seen * SUM_SCALE)) << 16u);
        all = u32(round(total * SUM_SCALE));
    }
    sums[2u * slot] = sum;
    if !last {
        sums[2u * slot + 1u] = all;
        return;
    }
    if !receives {
        sums[2u * slot + 1u] = NOT_RECEIVING;
        return;
    }
    let open = f32(sum & 0xffffu);
    let seen = f32(sum >> 16u);
    let total = f32(all);
    // Light from below over light from above, for a surface that tilts
    // c = |n·up| (as the mesh shader's (1 − c) / (1 + c)); round splats
    // get as much from below as from above.
    let c = abs(dot(axis.xyz, sky.up.xyz));
    let below = mix(1.0, (1.0 - c) / (1.0 + c), axis.w);
    let blocked = max(seen - open, 0.0);
    let light = seen + BOUNCE * below * total;
    var own = 0u;
    if seen >= 0.05 * SUM_SCALE {
        own = u32(round(clamp(blocked / light, 0.0, 1.0) * 255.0));
    }
    sums[2u * slot + 1u] = own;
    if sky.pool.x > 0.0 && seen > 0.0 {
        // Per unit of sky looked at, weighted by the share of it seen and
        // by opacity: splats the capture half hides hardly count.
        let weight = centers[i].w * seen / (total * total);
        add_to_cells(placed.center, captured, blocked * weight, light * weight);
    }
}

fn hash_u32(v: u32) -> u32 {
    // PCG (O'Neill), as in `splat.wgsl`.
    let state = v * 747796405u + 2891336453u;
    let word = ((state >> ((state >> 28u) + 4u)) ^ state) * 277803737u;
    return (word >> 22u) ^ word;
}

// The table slot of cell `c` (of captured layers or of added ones), made if
// `make`; -1 if it isn't there, or the table is too full around it.
fn cell_slot(c: vec3<i32>, captured: bool, make: bool) -> i32 {
    let z = bitcast<u32>(c.z) * 2u + u32(captured);
    let h = hash_u32(bitcast<u32>(c.x) ^ hash_u32(bitcast<u32>(c.y) ^ hash_u32(z)));
    let key = hash_u32(h ^ 0x9e3779b9u) | 1u;
    for (var k = 0u; k < POOL_PROBES; k++) {
        let s = (h + k) & (POOL_SLOTS - 1u);
        var old = atomicLoad(&cells[3u * s]);
        if old == 0u && make {
            // The weak exchange can fail without another writer: try again.
            loop {
                let r = atomicCompareExchangeWeak(&cells[3u * s], 0u, key);
                if r.exchanged {
                    return i32(s);
                }
                if r.old_value != 0u {
                    old = r.old_value;
                    break;
                }
            }
        }
        if old == key {
            return i32(s);
        }
        if old == 0u {
            return -1;
        }
    }
    return -1;
}

// Corner `k` (0–7) of the 8 cells around `p`, and its trilinear weight.
fn cell_corner(p: vec3<f32>, k: u32, weight: ptr<function, f32>) -> vec3<i32> {
    let f = p / sky.pool.x - 0.5;
    let base = floor(f);
    let t = f - base;
    let o = vec3<u32>(k & 1u, (k >> 1u) & 1u, (k >> 2u) & 1u);
    let w = select(vec3<f32>(1.0) - t, t, o == vec3<u32>(1u));
    *weight = w.x * w.y * w.z;
    return vec3<i32>(base) + vec3<i32>(o);
}

fn add_to_cells(p: vec3<f32>, captured: bool, blocked: f32, light: f32) {
    for (var k = 0u; k < 8u; k++) {
        var w = 0.0;
        let c = cell_corner(p, k, &w);
        if w <= 0.0 {
            continue;
        }
        let s = cell_slot(c, captured, true);
        if s < 0 {
            continue;
        }
        atomicAdd(&cells[3u * u32(s) + 1u], u32(round(w * blocked * POOL_SCALE)));
        atomicAdd(&cells[3u * u32(s) + 2u], u32(round(w * light * POOL_SCALE)));
    }
}

// Σ blocked and Σ light of the cells around `p`, weighted as they were added.
fn read_cells(p: vec3<f32>, captured: bool) -> vec2<f32> {
    var sum = vec2<f32>(0.0);
    for (var k = 0u; k < 8u; k++) {
        var w = 0.0;
        let c = cell_corner(p, k, &w);
        let s = cell_slot(c, captured, false);
        if w <= 0.0 || s < 0 {
            continue;
        }
        let blocked = f32(atomicLoad(&cells[3u * u32(s) + 1u]));
        let light = f32(atomicLoad(&cells[3u * u32(s) + 2u]));
        sum += w * vec2<f32>(blocked, light);
    }
    return sum;
}

// One listed splat per invocation (dispatched indirectly).
@compute @workgroup_size(256)
fn main(@builtin(global_invocation_id) gid: vec3<u32>, @builtin(num_workgroups) groups: vec3<u32>) {
    let slot = gid.x + gid.y * groups.x * 256u;
    if slot >= atomicLoad(&candidate_count) {
        return;
    }
    update(slot, candidates[slot]);
}

// After the last batch's `main`: each listed splat's darkening, from its
// neighbourhood's cells.
@compute @workgroup_size(256)
fn pool(@builtin(global_invocation_id) gid: vec3<u32>, @builtin(num_workgroups) groups: vec3<u32>) {
    let slot = gid.x + gid.y * groups.x * 256u;
    if slot >= atomicLoad(&candidate_count) {
        return;
    }
    let i = candidates[slot];
    let own = sums[2u * slot + 1u];
    if own == NOT_RECEIVING {
        return;
    }
    var dark = own;
    if sky.pool.x > 0.0 {
        let word = state[i];
        let layer = layers[min(state_layer(word), arrayLength(&layers) - 1u)];
        let center = place_center(sky.place, layer, word, centers[i].xyz);
        let captured = (layer_contact(layer) & CONTACT_CAPTURED) != 0u;
        let sum = read_cells(center, captured);
        if sum.y > POOL_MIN {
            dark = u32(round(clamp(sum.x / sum.y, 0.0, 1.0) * 255.0));
        }
    }
    if dark != 0u {
        atomicOr(&shade[i / 4u], dark << (8u * (i % 4u)));
    }
}
