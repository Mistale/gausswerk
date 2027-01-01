// Marks splats hit by a screen-space selection shape in a bitset.
// `project.wgsl` is prepended to this file, so hits match what is drawn.

struct SelectParams {
    view: mat4x4<f32>,
    proj: mat4x4<f32>,
    // Viewport size in physical pixels.
    viewport: vec2<f32>,
    // Rect: p0 = min corner, p1 = max corner. Capsule: segment p0-p1. Lasso:
    // p0 = min corner, p1 = max corner of its bounds; the shape is in `mask`.
    // Click: p0 = the pixel. Viewport pixels, origin top-left, y down.
    p0: vec2<f32>,
    p1: vec2<f32>,
    // Capsule radius in pixels.
    radius: f32,
    // 0 = rect, 1 = capsule, 2 = lasso, 3 = click (`CLICK`).
    kind: u32,
    // 1 = hit if any visible part of the splat touches the shape ("whole
    // Gaussian"); 0 = only the center counts.
    whole: u32,
    // As in rendering: bit 0 = the Mip-Splatting 2D filter; bit 1 = the rings
    // view (faint splats are drawn to their edge, so they're hit there).
    projection: u32,
    count: u32,
    // Workgroups per row of the 2D dispatch.
    groups_x: u32,
    // 0 = no depth limit, 1 = surface, 2 = range (gw_core::DepthLimit).
    depth_mode: u32,
    // Surface: how far behind the surface a splat may be, × its depth.
    tolerance: f32,
    // Range: view depths.
    near: f32,
    far: f32,
    // Click: how many of the splats there to skip, in `choose`'s order.
    behind: u32,
    // Only splats of this layer are hit; ANY_LAYER: any layer's.
    layer: u32,
    // The brush falloff's hardness, to weigh a stroke's capsule hits by
    // (`mark_hit`); < 0: they aren't weighed.
    hardness: f32,
    // Where the weights start in `hits`, in words.
    weights: u32,
    // The fraction of `radius` the falloff spans: hits farther out get
    // weight 0.
    span: f32,
    place: Placement,
    lattice: array<vec4<f32>, 256>,
};

@group(0) @binding(0) var<uniform> params: SelectParams;
@group(0) @binding(1) var<storage, read> centers: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read> covs: array<f32>;
@group(0) @binding(3) var<storage, read> state: array<u32>;
// The hit bits, then from word `params.weights` a byte per splat: its brush
// weight (0-255).
@group(0) @binding(4) var<storage, read_write> hits: array<atomic<u32>>;
@group(0) @binding(5) var<storage, read> layers: array<LayerGpu>;
// A click's candidates: [0] how many were found (may exceed the room), then
// per candidate (up to MAX_CANDIDATES) its view depth, opacity at the pixel
// and splat index; from word KEYS, each one's `choose` key.
@group(0) @binding(6) var<storage, read_write> candidates: array<atomic<u32>>;
// The brush's surface depth at p0 and p1 (Surface depth limit), worked out
// once per step by `brush_ends` (NO_SURFACE: none in reach).
@group(0) @binding(7) var<storage, read_write> ends: array<f32, 2>;
// View depth of the surface seen at each viewport pixel (NO_SURFACE: none).
@group(1) @binding(0) var surface: texture_2d<f32>;
// 1 inside the lasso, per viewport pixel.
@group(1) @binding(1) var mask: texture_2d<u32>;

// `project.wgsl`'s crop code reads crop volumes through this.
fn layer_entry(i: u32) -> LayerGpu {
    return layers[min(i, arrayLength(&layers) - 1u)];
}

fn lattice_point(i: u32) -> vec3<f32> {
    return params.lattice[i].xyz;
}

// No soft selection preview here (see `project.wgsl`): only the splat pass
// shows it.
fn soft_size() -> vec3<i32> {
    return vec3<i32>(0);
}

fn soft_level(c: vec3<i32>) -> f32 {
    return 1.0;
}

// Hidden, locked and deleted splats can't be selected.
const UNSELECTABLE: u32 = 14u;
const CLICK: u32 = 3u;
const ANY_LAYER: u32 = 0xffffffffu;
// Must match MAX_CANDIDATES in selection.rs.
const MAX_CANDIDATES: u32 = 4096u;
const KEYS: u32 = 1u + 3u * MAX_CANDIDATES;

// Bits of `params.projection`.
const PROJECT_MIP: u32 = 1u;
const PROJECT_RINGS: u32 = 2u;

// The least squared distance of the segment a-b from `c`, in the metric where
// the ellipse with semi-axes s1 (along e1) and s2 (perpendicular) is the unit
// circle: a quadratic in the segment's parameter, minimized in closed form.
fn segment_ellipse_dist2(a: vec2<f32>, b: vec2<f32>, c: vec2<f32>, e1: vec2<f32>, s1: f32, s2: f32) -> f32 {
    let d0 = a - c;
    let e = b - a;
    let e2 = vec2<f32>(e1.y, -e1.x);
    // Coordinates in the ellipse's normalized frame, where the metric is Euclidean.
    let p = vec2<f32>(dot(d0, e1) / s1, dot(d0, e2) / s2);
    let q = vec2<f32>(dot(e, e1) / s1, dot(e, e2) / s2);
    let qq = dot(q, q);
    var t = 0.0;
    if qq > 1e-12 {
        t = clamp(-dot(p, q) / qq, 0.0, 1.0);
    }
    let r = p + t * q;
    return dot(r, r);
}

fn segment_dist(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> f32 {
    let e = b - a;
    let ee = dot(e, e);
    var t = 0.0;
    if ee > 1e-12 {
        t = clamp(dot(p - a, e) / ee, 0.0, 1.0);
    }
    return length(p - (a + t * e));
}

// The texel of viewport pixel `p` (clamped to the texture).
fn texel_of(p: vec2<f32>, size: vec2<u32>) -> vec2<u32> {
    return min(vec2<u32>(max(p, vec2<f32>(0.0))), size - 1u);
}

fn in_lasso(p: vec2<f32>) -> bool {
    if any(p < params.p0) || any(p > params.p1) {
        return false;
    }
    return textureLoad(mask, texel_of(p, textureDimensions(mask)), 0).r != 0u;
}

// View depth of the surface seen at viewport pixel `p`, or NO_SURFACE.
fn surface_depth(p: vec2<f32>) -> f32 {
    return textureLoad(surface, texel_of(p, textureDimensions(surface)), 0).r;
}

// The view-space point at view depth `depth` under viewport pixel `p`.
fn unproject(p: vec2<f32>, depth: f32) -> vec3<f32> {
    let ndc = vec2<f32>(p.x / params.viewport.x * 2.0 - 1.0, 1.0 - p.y / params.viewport.y * 2.0);
    let proj = params.proj;
    let scale = vec2<f32>(proj[0][0], proj[1][1]);
    if is_orthographic(proj) {
        return vec3<f32>((ndc - vec2<f32>(proj[3][0], proj[3][1])) / scale, -depth);
    }
    // clip.xy = scale · xy + proj[2].xy · z with z = -depth, clip.w = depth.
    return vec3<f32>((ndc + vec2<f32>(proj[2][0], proj[2][1])) * depth / scale, -depth);
}

// World (= view) units per viewport pixel at view depth `depth`, vertically.
fn units_per_pixel(depth: f32) -> f32 {
    let per_ndc = 2.0 / (params.viewport.y * params.proj[1][1]);
    if is_orthographic(params.proj) {
        return per_ndc;
    }
    return per_ndc * depth;
}

fn segment_dist3(p: vec3<f32>, a: vec3<f32>, b: vec3<f32>) -> f32 {
    let e = b - a;
    let ee = dot(e, e);
    var t = 0.0;
    if ee > 1e-20 {
        t = clamp(dot(p - a, e) / ee, 0.0, 1.0);
    }
    return length(p - (a + t * e));
}

// The brush on the surface (Surface depth limit): within the brush radius,
// in world units at the surface, of the surface points under the stroke
// segment p0-p1 (at the ends' depths from `brush_ends`). `cam` is the splat's
// center in view space, `reach` how far its visible part extends beyond it.
fn in_ball(cam: vec3<f32>, reach: f32) -> bool {
    var d0 = ends[0];
    var d1 = ends[1];
    if d0 >= NO_SURFACE && d1 >= NO_SURFACE {
        return false;
    }
    // Off the surface at one end: use the other end's point.
    if d0 >= NO_SURFACE {
        d0 = d1;
    }
    if d1 >= NO_SURFACE {
        d1 = d0;
    }
    let a = unproject(params.p0, d0);
    let b = unproject(params.p1, d1);
    let radius = params.radius * units_per_pixel(0.5 * (abs(d0) + abs(d1)));
    return segment_dist3(cam, a, b) <= radius + reach;
}

// The ring of offsets at Chebyshev distance k around a pixel holds indices
// (2k - 1)^2 ..< (2k + 1)^2 of `ring_offset`: index `j`'s ring.
fn ring_of(j: u32) -> u32 {
    var k = u32((sqrt(f32(j)) + 1.0) * 0.5);
    // Rounding of the square root.
    while (2u * k + 1u) * (2u * k + 1u) <= j {
        k++;
    }
    while k > 0u && (2u * k - 1u) * (2u * k - 1u) > j {
        k--;
    }
    return k;
}

// The `j`th pixel offset in rings around (0, 0), nearest ring first.
fn ring_offset(j: u32) -> vec2<i32> {
    let k = ring_of(j);
    if k == 0u {
        return vec2<i32>(0);
    }
    let o = j - (2u * k - 1u) * (2u * k - 1u);
    let side = o / (2u * k);
    let t = i32(o % (2u * k));
    let r = i32(k);
    // Along the top, right, bottom and left sides in turn.
    if side == 0u {
        return vec2<i32>(t - r, -r);
    } else if side == 1u {
        return vec2<i32>(r, t - r);
    } else if side == 2u {
        return vec2<i32>(r - t, r);
    }
    return vec2<i32>(-r, r - t);
}

// Furthest a brush end looks for the surface, in pixels.
const END_SEARCH: u32 = 512u;
const NOT_FOUND: u32 = 0xffffffffu;
var<workgroup> best_dist2: atomic<u32>;
var<workgroup> best_depth: atomic<u32>;
var<workgroup> found_dist2: u32;

// Before `main` with the brush on the surface (one workgroup per end of the
// step, p0 and p1): the surface depth there, for `in_ball`. Over a gap
// between splats or a hole in the scan, where the end's pixel has no
// surface, the depth at the nearest pixel within the brush radius that has
// one (the nearest to the eye among equally near ones): without it, a click
// there selected nothing although the brush covered surface all around.
@compute @workgroup_size(256)
fn brush_ends(@builtin(local_invocation_index) lid: u32, @builtin(workgroup_id) wg: vec3<u32>) {
    let size = textureDimensions(surface);
    let at = vec2<i32>(texel_of(select(params.p0, params.p1, wg.x == 1u), size));
    let reach = min(u32(params.radius), END_SEARCH);
    let reach2 = u32(params.radius * params.radius);
    let total = (2u * reach + 1u) * (2u * reach + 1u);
    if lid == 0u {
        atomicStore(&best_dist2, NOT_FOUND);
        atomicStore(&best_depth, bitcast<u32>(NO_SURFACE));
    }
    workgroupBarrier();
    // Ring by ring outwards, until no later ring can be nearer than what
    // was found. Pixels are compared by squared distance (whole numbers).
    var end = total;
    for (var start = 0u; start < total; start += 256u) {
        let j = start + lid;
        if j < total {
            let o = ring_offset(j);
            let d2 = u32(dot(o, o));
            let t = at + o;
            if d2 <= reach2 && all(t >= vec2<i32>(0)) && all(t < vec2<i32>(size))
                && textureLoad(surface, t, 0).r < NO_SURFACE {
                atomicMin(&best_dist2, d2);
            }
        }
        workgroupBarrier();
        if lid == 0u {
            found_dist2 = atomicLoad(&best_dist2);
        }
        let found = workgroupUniformLoad(&found_dist2);
        let next = ring_of(min(start + 256u, total - 1u));
        if found != NOT_FOUND && next * next > found {
            end = min(start + 256u, total);
            break;
        }
    }
    let found = workgroupUniformLoad(&found_dist2);
    if found == NOT_FOUND {
        if lid == 0u {
            ends[wg.x] = NO_SURFACE;
        }
        return;
    }
    // Of the pixels that near, the nearest surface to the eye (positive
    // floats order as their bits do).
    for (var j = lid; j < end; j += 256u) {
        let o = ring_offset(j);
        let t = at + o;
        if u32(dot(o, o)) == found && all(t >= vec2<i32>(0)) && all(t < vec2<i32>(size)) {
            let depth = textureLoad(surface, t, 0).r;
            if depth < NO_SURFACE {
                atomicMin(&best_depth, bitcast<u32>(max(depth, 0.0)));
            }
        }
    }
    workgroupBarrier();
    if lid == 0u {
        ends[wg.x] = bitcast<f32>(atomicLoad(&best_depth));
    }
}

// An upper bound of the largest eigenvalue of symmetric `m` (Gershgorin).
fn max_eigen_bound(m: mat3x3<f32>) -> f32 {
    let r0 = abs(m[0][0]) + abs(m[1][0]) + abs(m[2][0]);
    let r1 = abs(m[0][1]) + abs(m[1][1]) + abs(m[2][1]);
    let r2 = abs(m[0][2]) + abs(m[1][2]) + abs(m[2][2]);
    return max(r0, max(r1, r2));
}

@compute @workgroup_size(256)
fn main(@builtin(local_invocation_index) lid: u32, @builtin(workgroup_id) wg: vec3<u32>) {
    let i = (wg.y * params.groups_x + wg.x) * 256u + lid;
    if i >= params.count {
        return;
    }
    let word = state[i];
    let flags = state_flags(word);
    if params.layer != ANY_LAYER && state_layer(word) != params.layer {
        return;
    }
    let layer = layers[min(state_layer(word), arrayLength(&layers) - 1u)];
    if (flags & UNSELECTABLE) != 0u || !layer_shows(layer, centers[i].xyz) {
        return;
    }

    let b = i * 6u;
    let cov3d = mat3x3<f32>(
        covs[b + 0u], covs[b + 1u], covs[b + 2u],
        covs[b + 1u], covs[b + 3u], covs[b + 4u],
        covs[b + 2u], covs[b + 4u], covs[b + 5u],
    );
    let center = centers[i];
    let placed = place_splat(params.place, layer, word, center.xyz, cov3d);
    let rings = (params.projection & PROJECT_RINGS) != 0u;
    let f = project_splat(
        params.view,
        params.proj,
        params.viewport,
        vec4<f32>(placed.center, center.w),
        placed.cov,
        (params.projection & PROJECT_MIP) != 0u,
        select(MIN_OPACITY, 0.0, rings),
    );
    if !f.visible {
        return;
    }
    // To viewport pixels with y down; flipping y negates the off-diagonal term.
    let c = vec2<f32>((f.ndc.x + 1.0) * 0.5, (1.0 - f.ndc.y) * 0.5) * params.viewport;
    let cam = (params.view * vec4<f32>(placed.center, 1.0)).xyz;
    let depth = -cam.z;
    if params.depth_mode == 2u && (depth < params.near || depth > params.far) {
        return;
    }
    if params.kind == CLICK {
        add_candidate(i, f, c, depth, layer.params.x, rings);
        return;
    }
    // Splats further behind the surface seen at their pixel than the
    // tolerance can't be hit. Where nothing is opaque, anything can.
    if params.depth_mode == 1u {
        let s = surface_depth(c);
        if s < NO_SURFACE && depth > s + params.tolerance * abs(s) {
            return;
        }
    }

    // The visible extent: where alpha * exp(-m²/2) drops below 1/255, capped at
    // the rendered quad (m² = 8). Faint splats are touched only near their core;
    // in the rings view, every splat at its ring.
    var m2 = min(8.0, 2.0 * log(255.0 * f.alpha));
    if rings {
        m2 = 8.0;
    }

    if params.depth_mode == 1u && params.kind == 1u {
        var reach = 0.0;
        if params.whole != 0u && m2 > 0.0 {
            reach = sqrt(m2 * max_eigen_bound(placed.cov));
        }
        if in_ball(cam, reach) {
            mark_hit(i, c);
        }
        return;
    }

    // A center inside the shape always counts, in both modes: "whole Gaussian"
    // only adds splats that reach into it. (Splats too faint to see from here,
    // like distant ones under the Mip-Splatting filter, still get selected and
    // don't reappear when zoomed in.)
    var hit = false;
    if params.kind == 0u {
        hit = all(c >= params.p0) && all(c <= params.p1);
    } else if params.kind == 1u {
        hit = segment_dist(c, params.p0, params.p1) <= params.radius;
    } else {
        hit = in_lasso(c);
    }
    if !hit && params.whole != 0u && m2 > 0.0 && params.kind == 2u {
        // Touches the lasso if one of 8 points around the visible ellipse
        // is inside it.
        let axes = ellipse_axes(vec3<f32>(f.cov.x, -f.cov.y, f.cov.z));
        let e1 = axes.major_dir * sqrt(m2 * axes.lambda1);
        let e2 = vec2<f32>(axes.major_dir.y, -axes.major_dir.x) * sqrt(m2 * axes.lambda2);
        for (var k = 0u; k < 8u && !hit; k++) {
            let angle = f32(k) * 0.785398163;
            hit = in_lasso(c + cos(angle) * e1 + sin(angle) * e2);
        }
    }
    if !hit && params.whole != 0u && m2 > 0.0 && params.kind != 2u {
        let axes = ellipse_axes(vec3<f32>(f.cov.x, -f.cov.y, f.cov.z));
        let s1 = sqrt(m2 * axes.lambda1);
        let s2 = sqrt(m2 * axes.lambda2);
        let e1 = axes.major_dir;
        if params.kind == 0u {
            // Touches the rect if the ellipse reaches one of its edges.
            let p0 = params.p0;
            let p1 = params.p1;
            let p01 = vec2<f32>(p1.x, p0.y);
            let p10 = vec2<f32>(p0.x, p1.y);
            hit = segment_ellipse_dist2(p0, p01, c, e1, s1, s2) <= 1.0
                || segment_ellipse_dist2(p01, p1, c, e1, s1, s2) <= 1.0
                || segment_ellipse_dist2(p1, p10, c, e1, s1, s2) <= 1.0
                || segment_ellipse_dist2(p10, p0, c, e1, s1, s2) <= 1.0;
        } else {
            // The ellipse grown by the brush radius along both axes contains every
            // point within `radius` of the ellipse (slightly more near the
            // diagonals), so touching the capsule = the grown ellipse reaching
            // the segment.
            let r = params.radius;
            hit = segment_ellipse_dist2(params.p0, params.p1, c, e1, s1 + r, s2 + r) <= 1.0;
        }
    }
    if hit {
        mark_hit(i, c);
    }
}

// Brush falloff (as gw-core's `falloff`): 1 within `hardness` of the radius,
// easing to 0 at `d` = 1 (`d` = distance from the stroke / radius).
fn brush_falloff(d: f32, hardness: f32) -> f32 {
    let h = clamp(hardness, 0.0, 1.0);
    if d <= h {
        return 1.0;
    }
    if d >= 1.0 {
        return 0.0;
    }
    let t = (d - h) / (1.0 - h);
    return 1.0 - t * t * (3.0 - 2.0 * t);
}

// Marks splat `i`, centered at pixel `c`, hit. A stroke's capsule with a falloff
// also raises its weight to the falloff at its center's distance from the
// segment: over the stroke's steps, the nearest segment's.
fn mark_hit(i: u32, c: vec2<f32>) {
    atomicOr(&hits[i / 32u], 1u << (i % 32u));
    if params.kind != 1u || params.hardness < 0.0 {
        return;
    }
    let d = segment_dist(c, params.p0, params.p1) / max(params.radius * params.span, 1e-3);
    let w = u32(round(255.0 * brush_falloff(d, params.hardness)));
    let at = params.weights + i / 4u;
    let shift = (i % 4u) * 8u;
    // Four splats share a word, so the byte is swapped in with a
    // compare-exchange, retried while another splat's write gets in between.
    var old = atomicLoad(&hits[at]);
    loop {
        if ((old >> shift) & 255u) >= w {
            break;
        }
        let swap = atomicCompareExchangeWeak(&hits[at], old, (old & ~(255u << shift)) | (w << shift));
        if swap.exchanged {
            break;
        }
        old = swap.old_value;
    }
}

// A click: lists splat `i` if it's drawn at the clicked pixel, with its
// opacity there (`f`: its footprint, centered at pixel `c`; `opacity`: its
// layer's). In the rings view every splat counts as opaque out to its ring,
// so the nearest ring around the pixel is the one seen.
fn add_candidate(i: u32, f: Footprint, c: vec2<f32>, depth: f32, opacity: f32, rings: bool) {
    let d = params.p0 - c;
    // Squared Mahalanobis distance, as in `pick.wgsl`; drawn up to 8.
    let off = -f.cov.y;
    let det = max(f.cov.x * f.cov.z - off * off, 1e-12);
    let m2 = (f.cov.z * d.x * d.x - 2.0 * off * d.x * d.y + f.cov.x * d.y * d.y) / det;
    if m2 > 8.0 {
        return;
    }
    var alpha = MAX_ALPHA;
    if !rings {
        alpha = min(exp(-0.5 * m2) * f.alpha * opacity, MAX_ALPHA);
        if alpha < MIN_OPACITY {
            return;
        }
    }
    let k = atomicAdd(&candidates[0], 1u);
    if k < MAX_CANDIDATES {
        atomicStore(&candidates[1u + 3u * k], bitcast<u32>(depth));
        atomicStore(&candidates[2u + 3u * k], bitcast<u32>(alpha));
        atomicStore(&candidates[3u + 3u * k], i);
    }
}

// As the rasterizer caps a fragment's opacity.
const MAX_ALPHA: f32 = 0.99;

fn candidate_depth(e: u32) -> f32 {
    return bitcast<f32>(atomicLoad(&candidates[1u + 3u * e]));
}

fn candidate_alpha(e: u32) -> f32 {
    return bitcast<f32>(atomicLoad(&candidates[2u + 3u * e]));
}

fn candidate_index(e: u32) -> u32 {
    return atomicLoad(&candidates[3u + 3u * e]);
}

// Drawn after (over) candidate `e`: nearer, or as near and later in the
// list the sort keeps in index order.
fn in_front(j: u32, e: u32) -> bool {
    let dj = candidate_depth(j);
    let de = candidate_depth(e);
    return dj < de || (dj == de && candidate_index(j) > candidate_index(e));
}

// After `main` listed a click's candidates (one workgroup): ranks them by how
// much each shows at the pixel, blended front to back as drawn, and marks the
// one ranked `params.behind` (wrapping around). Its share is its opacity times
// what the ones in front let through; kept as a logarithm, so the ones far
// back (all but nothing) still rank in order.
@compute @workgroup_size(256)
fn choose(@builtin(local_invocation_index) lid: u32) {
    let n = min(atomicLoad(&candidates[0]), MAX_CANDIDATES);
    for (var e = lid; e < n; e += 256u) {
        var log_share = log(candidate_alpha(e));
        for (var j = 0u; j < n; j++) {
            if in_front(j, e) {
                log_share += log(1.0 - candidate_alpha(j));
            }
        }
        atomicStore(&candidates[KEYS + e], bitcast<u32>(log_share));
    }
    storageBarrier();
    if n == 0u {
        return;
    }
    let wanted = params.behind % n;
    for (var e = lid; e < n; e += 256u) {
        let key = bitcast<f32>(atomicLoad(&candidates[KEYS + e]));
        let idx = candidate_index(e);
        // How many show more (ties: the lower index first).
        var rank = 0u;
        for (var j = 0u; j < n && rank <= wanted; j++) {
            let other = bitcast<f32>(atomicLoad(&candidates[KEYS + j]));
            if other > key || (other == key && candidate_index(j) < idx) {
                rank++;
            }
        }
        if rank == wanted {
            atomicOr(&hits[idx / 32u], 1u << (idx % 32u));
        }
    }
}
