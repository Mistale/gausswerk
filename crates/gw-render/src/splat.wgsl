// Gaussian splat rasterizer: one triangle per splat, drawn front to back,
// each blended under those before it (premultiplied alpha, `UNDER` in
// target.rs). `project.wgsl` is prepended to this file.
//
// Each frame (unless nothing changed) the splats are shaded once each and
// the visible ones listed, in three dispatches over all splats:
// `cs_project` shades (placement, projection, color) into `projected_out`
// and counts each workgroup's visible splats; `cs_offsets` turns the counts
// into where each workgroup's list starts; `cs_compact` lists the visible
// splats' depth keys and indices for the radix sort, which puts them back
// to front. The list is in index order, so splats at the same depth always
// blend in the same order. Then `vs_projected` only expands each sorted
// splat into its triangle, running the list from its end. The surface and
// sky occluder passes shade in the vertex shader (`vs_main`).

struct Uniforms {
    view: mat4x4<f32>,
    proj: mat4x4<f32>,
    // World-space camera position (xyz).
    eye: vec4<f32>,
    // Viewport size in physical pixels.
    viewport: vec2<f32>,
    // x: 1 to hide splats behind meshes (`mesh_depth`); y: exposure, a
    //    multiplier of linear light (1 = as captured).
    occlusion: vec2<f32>,
    // x: 1 if the render target is sRGB (the shader must output linear color).
    // y: SH degree to evaluate (0-3).
    // z: u32 words per splat in `sh`.
    // w: 1 to apply the Mip-Splatting 2D filter.
    flags: vec4<u32>,
    // x: selection preview mode: 0 = none, else 1 + SelectionMode (Set, Add,
    //    Subtract, Intersect), combining `hits` with the current selection.
    // y: 1 = tint locked splats.
    // z: 1 = recolor the splats in `hits` (`recolor_goal`).
    // w: bit 0 = don't highlight selected splats; bit 1 = recolor only selected ones;
    //    bit 2 = draw only selected ones; bit 3 = draw rings at their edges (`RINGS`);
    //    bit 4 = mark the splats in `hits` (`STROKE_MARK`); from bit 8 on, 1 + the layer
    //    whose cut splats are drawn as ghosts (`ghosts_cut`), 0 for none.
    selection: vec4<u32>,
    // Depth range to show: x = near, y = far, z = 1 if on.
    range: vec4<f32>,
    // The stroke's recoloring (`Recolor` in preview.rs): rgb = color, a =
    // strength.
    recolor: vec4<f32>,
    // x = the opacity to go toward, below 0 to leave it; y = the color to go
    // toward: 0 = none, 1 = `recolor`, 2 = its hue and saturation, 3 = each
    // splat's own (`own_color`); z = 1 to change each hit splat by its brush
    // weight (`brush_weight`); w = how much of the view-dependent color a
    // splat all the way there loses (y = 1 or 2).
    recolor_goal: vec4<f32>,
    // rgb: the color selected splats are tinted with (sRGB).
    selection_color: vec4<f32>,
    // x: strength of the contact shadows in `contact_shade` (0 = off).
    // y: in the sky (or sun) occluder pass, depth-map units per world unit; z:
    //    which casting layers it draws (1 = captured, 2 = added, 3 = all: the
    //    sun's map); w: the sky direction's number (seeds its random choices).
    sky: vec4<f32>,
    // x: splat count; y: workgroups per row of a dispatch over them; z: where
    // `projected_out`'s records start; w: workgroups of 256 splats they take.
    prepass: vec4<u32>,
    // The ground grid's plane (xyz normal, w offset; positive on the camera's
    // side), or zero: the splats centered on the camera's side of it cover
    // the grid (`FRONT`).
    grid_plane: vec4<f32>,
    // How marked splats are drawn, by the mark's number (`mark_of`): 0 is
    // none.
    tints: array<Tint, 16>,
    relight: Relight,
    place: Placement,
    // Control points of the lattice in `place`.
    lattice: array<vec4<f32>, 256>,
};

// How splats are marked (`gw_core::TintLook`).
struct Tint {
    // rgb: the color (sRGB); a: how far the splats' own go toward it.
    color: vec4<f32>,
    // x: the pattern drawn over them in the color (`pattern_cover`; 0: none);
    // y: pixels per screen point.
    pattern: vec4<f32>,
};

// Relighting (`gw_render::relight`): the new light and the captured one.
struct Relight {
    // World to environment-map directions.
    env_rotation: mat3x3<f32>,
    // Irradiance / π as degree-2 spherical harmonics in environment-map
    // directions: the environment's (× its intensity), and the light at
    // capture time.
    sky: array<vec4<f32>, 9>,
    captured: array<vec4<f32>, 9>,
    // xyz: unit direction towards the sun; w: 1 if there is one.
    sun_dir: vec4<f32>,
    // rgb: the sun's irradiance / π on a surface facing it.
    sun_color: vec4<f32>,
    // World to the sun's shadow map (`sun_map`): xy in NDC, z the depth (0–1).
    sun_matrix: mat4x4<f32>,
    // x: 1 if there is a shadow map, y: its texel size in world units, z:
    // depth units per world unit, w: its version (changes when it does).
    shadow: vec4<f32>,
    // x: 1 to relight the relit layers' splats; y: 1 if `sky_light` holds their
    // sky occlusion; z: its version (changes when it does); w: tone mapping
    // (`display_color`'s mode).
    params: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u: Uniforms;
// xyz: position, w: opacity after the sigmoid.
@group(0) @binding(1) var<storage, read> centers: array<vec4<f32>>;
// Upper triangle of the 3D covariance per splat: xx, xy, xz, yy, yz, zz.
@group(0) @binding(2) var<storage, read> covs: array<f32>;
// `vs_projected`: the drawn splats' indices, sorted back to front (it draws
// them from the end). The sky occluder pass: the splats its maps see.
@group(0) @binding(3) var<storage, read> order: array<u32>;
// Per splat: RGB triples of f16 for each SH coefficient, packed two halves per
// word. Coefficient 0 holds the base color 0.5 + C0 * dc. Only the splats of
// `sh_part`: the SH may take several buffers (`splat/sh_parts.rs`), and what
// reads them runs once with each.
@group(0) @binding(4) var<storage, read> sh: array<u32>;
// Per-splat state: flags (gw_core::SplatState) in the low byte, layer index above.
@group(0) @binding(5) var<storage, read> state: array<u32>;
// Bitset of splats hit by the selection in progress.
@group(0) @binding(6) var<storage, read> hits: array<u32>;
// A uniform rather than storage like elsewhere: `cs_project` already binds
// as many storage buffers as WebGPU guarantees (8). Must match MAX_LAYERS
// in splat.rs.
const MAX_LAYERS: u32 = 256u;
@group(0) @binding(7) var<uniform> layers: array<LayerGpu, MAX_LAYERS>;
// Per splat, four to a word: how much meshes darken it (contact shadows, 0–255).
@group(0) @binding(8) var<storage, read> contact_shade: array<u32>;

// What `cs_project` writes per splat: words 0..capacity hold the view depth
// (NOT_DRAWN for splats that aren't drawn), its lowest bit (`FRONT`) set for
// splats on the camera's side of `u.grid_plane`, then from word `u.prepass.z`
// seven words per splat: the center in NDC (2 × f32), the half axes in pixels
// (`Shaded::major/minor`, f16 pairs), the color (rg, ba as f16 pairs) and the
// depth again, with the splat's `MARK`. Depths come first so that `cs_compact` reads only them; the
// record repeats it so that `vs_projected`, which reads the records in draw
// order, scattered over the buffer, reads one place per splat, not two.
@group(0) @binding(9) var<storage, read_write> projected_out: array<u32>;
// Per workgroup of `cs_project`: how many splats it draws, then
// (`cs_offsets`) where its entries of the list start. After those, for
// `u.prepass.w` workgroups, the least of the workgroup's `depth_order`s
// (from word `u.prepass.w`) and the greatest (from `2 * u.prepass.w`), and
// then (`cs_offsets`) the frame's least and greatest: what `sort_key` fits
// the keys into.
@group(0) @binding(10) var<storage, read_write> group_counts: array<u32>;
// `projected_out`, read by `cs_compact` and `vs_projected`.
@group(0) @binding(11) var<storage, read> projected: array<u32>;
// The list for the sort: depth keys and splat indices, and how many.
@group(0) @binding(12) var<storage, read_write> keys_out: array<u32>;
@group(0) @binding(13) var<storage, read_write> values_out: array<u32>;
@group(0) @binding(14) var<storage, read_write> sort_len: array<u32>;
// Indirect arguments of the main draw: all the splats, then the same in
// DRAW_CHUNKS chunks (`SplatRenderer::paint_chunked`).
@group(0) @binding(15) var<storage, read_write> draw_args: array<u32>;
// `sort_len` again, for `vs_projected`: a vertex shader can't bind it
// writable.
@group(0) @binding(16) var<storage, read> listed_len: array<u32>;
// The splats `sh` holds: x = the first, y = the first after them.
@group(0) @binding(17) var<uniform> sh_part: vec4<u32>;

const NOT_DRAWN: u32 = 0xffffffffu;
// In `projected`'s depths: on the camera's side of `u.grid_plane`.
const FRONT: u32 = 1u;
// In a record's depth only: the number of the splat's mark, if that has a
// pattern, from bit 1 on. The depth is left 18 bits of mantissa, 4 millionths
// of it.
const MARK: u32 = 0x1eu;
// Padding records to 8 words, so none straddles a 32-byte sector, doesn't
// speed up `vs_projected`: with the splats in Morton order, those drawn one
// after another mostly share cache lines anyway.
const RECORD_WORDS: u32 = 7u;

// View depth of the meshes drawn under the splats, per viewport pixel:
// splats beyond it are hidden. Splats at or in front of `near_depth` are
// hidden too: drawing those behind see-through meshes, then the meshes, then
// those in front (`SceneRenderer::behind_glass`) layers them in depth order.
@group(1) @binding(0) var mesh_depth: texture_2d<f32>;
@group(1) @binding(1) var near_depth: texture_2d<f32>;

// The sun's shadow map of the splats and meshes, for relighting (a 1 × 1
// stand-in without one).
@group(2) @binding(0) var sun_map: texture_depth_2d;
@group(2) @binding(1) var sun_sampler: sampler_comparison;
// Each splat's sky occlusion (`sky_light.wgsl`), a word per splat, row by
// row; read if `u.relight.params.y` is 1.
@group(2) @binding(2) var sky_light: texture_2d<u32>;

// Soft selection's field (`gw_core::soft::SoftField::values`, as f16), read
// by `project.wgsl`'s `soft_level`; a 1 × 1 × 1 stand-in without one.
@group(3) @binding(0) var soft_field: texture_3d<f32>;

struct VsOut {
    @builtin(position) position: vec4<f32>,
    // Quad coordinate in units where the Gaussian is exp(-dot(local, local)).
    @location(0) local: vec2<f32>,
    @location(1) color: vec4<f32>,
    // Position in the viewport (0–1, y down).
    @location(2) screen: vec2<f32>,
    // View depth of the splat's center.
    @location(3) @interpolate(flat) depth: f32,
    // The splat's index (for the sky occluder pass's random choices and
    // `fs_surface_ids`).
    @location(4) @interpolate(flat) id: u32,
    // The mark whose pattern is drawn over it (`u.tints`), 0 for none.
    @location(5) @interpolate(flat) mark: u32,
};

const CULLED = vec4<f32>(0.0, 0.0, 2.0, 1.0);

const SELECTED: u32 = 1u;
const HIDDEN: u32 = 2u;
const LOCKED: u32 = 4u;
const DELETED: u32 = 8u;
// How bright locked splats are drawn, of what they are.
const LOCKED_DIM = 0.6;
const NEAR_GRAY = vec3<f32>(0.85, 0.95, 1.15);
const FAR_GRAY = vec3<f32>(1.1, 0.95, 0.8);

// `project.wgsl`'s crop code reads crop volumes through this.
fn layer_entry(i: u32) -> LayerGpu {
    return layers[min(i, MAX_LAYERS - 1u)];
}

fn lattice_point(i: u32) -> vec3<f32> {
    return u.lattice[i].xyz;
}

fn soft_size() -> vec3<i32> {
    return vec3<i32>(textureDimensions(soft_field));
}

fn soft_level(c: vec3<i32>) -> f32 {
    return textureLoad(soft_field, c, 0).x;
}

fn splat_state(i: u32) -> u32 {
    return state_flags(state[i]);
}

// How splat `i` is drawn with respect to the selection (`selection_look`).
const LOOK_PLAIN: u32 = 0u;
const LOOK_SELECTED: u32 = 1u;
// Selected now, but not once the Subtract or Intersect stroke in progress
// is done: shown muted, so the user sees what the stroke would drop (and,
// intersecting, where to reach to keep it).
const LOOK_DROPPED: u32 = 2u;

// How splat `i` is drawn, including the selection stroke in progress.
fn selection_look(i: u32, flags: u32) -> u32 {
    let selected = (flags & SELECTED) != 0u;
    let mode = u.selection.x;
    if mode == 0u || (flags & (HIDDEN | LOCKED)) != 0u {
        return select(LOOK_PLAIN, LOOK_SELECTED, selected && (u.selection.w & 1u) == 0u);
    }
    let hit = is_hit(i);
    var after: bool;
    switch mode {
        case 1u: { after = hit; }
        case 2u: { after = selected || hit; }
        case 3u: { after = selected && !hit; }
        default: { after = selected && hit; }
    }
    if after {
        return LOOK_SELECTED;
    }
    // Set mode replaces the selection anyway; showing what it drops would
    // only clutter the view.
    if selected && mode >= 3u {
        return LOOK_DROPPED;
    }
    return LOOK_PLAIN;
}

fn is_hit(i: u32) -> bool {
    return (hits[i / 32u] & (1u << (i % 32u))) != 0u;
}

const LUMA = vec3<f32>(0.2126, 0.7152, 0.0722);

// `color`'s hue and saturation at `base`'s luma, desaturated as needed to
// stay displayable (as gw-core's `tint`).
fn tint(base: vec3<f32>, color: vec3<f32>) -> vec3<f32> {
    let luma = clamp(dot(base, LUMA), 0.0, 1.0);
    let color_luma = dot(color, LUMA);
    if color_luma < 1e-4 {
        return vec3<f32>(luma);
    }
    let t = color * (luma / color_luma);
    let m = max(t.x, max(t.y, t.z));
    if m <= 1.0 {
        return t;
    }
    return luma + (t - luma) * ((1.0 - luma) / max(m - luma, 1e-6));
}

// How far the stroke in progress recolors splat `i`: its strength, times the
// splat's brush weight if the stroke has a falloff, if the splat was hit (and
// may change), else 0.
fn recolor_weight(i: u32, flags: u32) -> f32 {
    if u.selection.z == 0u || (flags & (HIDDEN | LOCKED)) != 0u || !is_hit(i) {
        return 0.0;
    }
    if (u.selection.w & 2u) != 0u && (flags & SELECTED) == 0u {
        return 0.0;
    }
    if u.recolor_goal.z == 0.0 {
        return u.recolor.a;
    }
    return u.recolor.a * brush_weight(i);
}

// The mark of the splats the stroke in progress hit.
const STROKE_MARK: u32 = 15u;

// Which of `u.tints` splat `i` is drawn in, 0 for none: the stroke's in
// progress, if it marks what it hits, else the one in the splat's state.
fn mark_of(i: u32, word: u32) -> u32 {
    let hit = (u.selection.w & 16u) != 0u && (word & (HIDDEN | LOCKED)) == 0u && is_hit(i);
    return select(min(state_tint(word), STROKE_MARK - 1u), STROKE_MARK, hit);
}

// Splat `i`'s brush weight, a byte per splat after the hit bits, which are
// sized for the buffers' capacity (`select.wgsl`'s `mark_hit`).
fn brush_weight(i: u32) -> f32 {
    let at = max((u.prepass.z + 31u) / 32u, 1u) + i / 4u;
    return f32((hits[at] >> ((i % 4u) * 8u)) & 255u) / 255.0;
}

// A color a preview's pass wrote (`pack_color` in preview.wgsl): 10 bits a channel over -0.5..1.5 (SH colors
// stray a little out of 0..1), and a = 1 if there is one.
fn unpack_own(c: u32) -> vec4<f32> {
    let q = vec3<f32>(f32(c & 1023u), f32((c >> 10u) & 1023u), f32((c >> 20u) & 1023u));
    return vec4<f32>(q / 1023.0 * 2.0 - 0.5, f32((c >> 30u) & 1u));
}

// Splat `i`'s own color in the stroke in progress (`ColorGoal::PerSplat`), an
// SH color as `eval_sh` gives it, a word per splat after the weights.
fn own_color(i: u32) -> vec4<f32> {
    let n = u.prepass.z;
    return unpack_own(hits[max((n + 31u) / 32u, 1u) + (n + 3u) / 4u + i]);
}

// Splat `i`'s own base color (from SH coefficient 0) in the stroke in
// progress, a word per splat after the colors.
fn own_base(i: u32) -> vec3<f32> {
    let n = u.prepass.z;
    return unpack_own(hits[max((n + 31u) / 32u, 1u) + (n + 3u) / 4u + n + i]).rgb;
}

// A splat's color in two parts, as the layer shows it before clamping:
// `base` from SH coefficient 0 and `rest` the view-dependent part seen.
// Relighting lights the base alone.
struct Colors {
    base: vec3<f32>,
    rest: vec3<f32>,
};

// Splat `i`'s colors as the stroke in progress would leave them, at weight
// `w`: changed as an edit of its coefficients would, so relighting and
// shading see the new base.
fn recolored(i: u32, c: Colors, w: f32, layer_color: mat3x3<f32>) -> Colors {
    if w == 0.0 {
        return c;
    }
    var out = c;
    let kind = u.recolor_goal.y;
    if kind == 1.0 || kind == 2.0 {
        var goal = u.recolor.rgb;
        if kind == 2.0 {
            goal = tint(c.base, goal);
        }
        out.base = mix(c.base, goal, w);
        out.rest = c.rest * (1.0 - clamp(w * u.recolor_goal.w, 0.0, 1.0));
    } else if kind == 3.0 {
        // Toward the splat's own colors: its coefficients move toward
        // those that give them.
        let own = own_color(i);
        let own_base = own_base(i);
        let t = w * own.a;
        out.base = mix(c.base, layer_color * own_base, t);
        out.rest = mix(c.rest, layer_color * (own.rgb - own_base), t);
    }
    return out;
}

// An opacity (as seen) as the stroke in progress would leave it.
fn recolored_alpha(alpha: f32, w: f32) -> f32 {
    if w == 0.0 || u.recolor_goal.x < 0.0 {
        return alpha;
    }
    return mix(alpha, u.recolor_goal.x, w);
}

// Where splat `idx`'s coefficients start in `sh`, whose part it must be in.
fn sh_base(idx: u32) -> u32 {
    return (idx - sh_part.x) * u.flags.z;
}

fn sh_half(base: u32, h: u32) -> f32 {
    let pair = unpack2x16float(sh[base + h / 2u]);
    return select(pair.x, pair.y, (h & 1u) == 1u);
}

fn sh_coeff(base: u32, k: u32) -> vec3<f32> {
    return vec3<f32>(sh_half(base, 3u * k), sh_half(base, 3u * k + 1u), sh_half(base, 3u * k + 2u));
}

// View-dependent color from spherical harmonics, as in the reference 3DGS code.
// `dir` is the unit vector from the camera to the splat, in world space.
fn eval_sh(idx: u32, dir: vec3<f32>) -> vec3<f32> {
    let base = sh_base(idx);
    let degree = u.flags.y;
    var color = sh_coeff(base, 0u);
    if degree == 0u {
        return color;
    }
    let x = dir.x;
    let y = dir.y;
    let z = dir.z;
    let c1 = 0.4886025119029199;
    color += c1 * (-y * sh_coeff(base, 1u) + z * sh_coeff(base, 2u) - x * sh_coeff(base, 3u));
    if degree == 1u {
        return color;
    }
    let xx = x * x;
    let yy = y * y;
    let zz = z * z;
    color += 1.0925484305920792 * x * y * sh_coeff(base, 4u)
        - 1.0925484305920792 * y * z * sh_coeff(base, 5u)
        + 0.31539156525252005 * (2.0 * zz - xx - yy) * sh_coeff(base, 6u)
        - 1.0925484305920792 * x * z * sh_coeff(base, 7u)
        + 0.5462742152960396 * (xx - yy) * sh_coeff(base, 8u);
    if degree == 2u {
        return color;
    }
    color += -0.5900435899266435 * y * (3.0 * xx - yy) * sh_coeff(base, 9u)
        + 2.890611442640554 * x * y * z * sh_coeff(base, 10u)
        - 0.4570457994644658 * y * (4.0 * zz - xx - yy) * sh_coeff(base, 11u)
        + 0.3731763325901154 * z * (2.0 * zz - 3.0 * xx - 3.0 * yy) * sh_coeff(base, 12u)
        - 0.4570457994644658 * x * (4.0 * zz - xx - yy) * sh_coeff(base, 13u)
        + 1.445305721320277 * z * (xx - yy) * sh_coeff(base, 14u)
        - 0.5900435899266435 * x * (xx - 3.0 * yy) * sh_coeff(base, 15u);
    return color;
}

// Irradiance / π from `sh` on a splat facing environment direction `d`,
// `flat` (0–1) flat: a round splat faces every way, which averages all but
// the constant term away.
fn sh_irradiance(sh: array<vec4<f32>, 9>, d: vec3<f32>, flat: f32) -> vec3<f32> {
    let directional = sh[1].rgb * (0.488603 * d.y)
        + sh[2].rgb * (0.488603 * d.z)
        + sh[3].rgb * (0.488603 * d.x)
        + sh[4].rgb * (1.092548 * d.x * d.y)
        + sh[5].rgb * (1.092548 * d.y * d.z)
        + sh[6].rgb * (0.315392 * (3.0 * d.z * d.z - 1.0))
        + sh[7].rgb * (1.092548 * d.x * d.z)
        + sh[8].rgb * (0.546274 * (d.x * d.x - d.y * d.y));
    return max(sh[0].rgb * 0.282095 + flat * directional, vec3<f32>(0.0));
}

// Fraction of the sun reaching a splat at world `center` with covariance
// `cov`, from the sun's shadow map (1 without one, and outside it). The map
// keeps each splat fragment with the chance of its opacity, so 3 × 3
// filtered lookups average out its noise into partial shadow.
fn sun_visibility(center: vec3<f32>, cov: mat3x3<f32>) -> f32 {
    if u.relight.shadow.x == 0.0 {
        return 1.0;
    }
    let p = u.relight.sun_matrix * vec4<f32>(center, 1.0);
    let uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
    if any(uv < vec2<f32>(0.0)) || any(uv > vec2<f32>(1.0)) || p.z < 0.0 || p.z > 1.0 {
        return 1.0;
    }
    // The splat's own extent towards the sun, so neither it nor its
    // neighbours on the same surface shadow it.
    let l = u.relight.sun_dir.xyz;
    let extent = sqrt(max(dot(l, cov * l), 0.0));
    let texel = u.relight.shadow.y;
    let z = p.z - (2.0 * extent + 2.0 * texel) * u.relight.shadow.z;
    let step = 1.0 / vec2<f32>(textureDimensions(sun_map));
    var lit = 0.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let at = uv + vec2<f32>(f32(x), f32(y)) * step;
            lit += textureSampleCompareLevel(sun_map, sun_sampler, at, z);
        }
    }
    return lit / 9.0;
}

// The least share of open sky relighting assumes. The share is in the
// captured light and the new sky's (and cancels between them), but not in
// the sun's, which it scales up: a splat that saw little sky gets the sun
// relative to that little. Floored, so few or noisy open directions don't
// make it glare.
const MIN_OPEN_SKY: f32 = 0.2;

// Splat `idx`'s sky occlusion (`sky_light.wgsl`): xyz the direction of its
// open sky (unit), w the open share; w < 0 if it wasn't worked out.
fn sky_open(idx: u32) -> vec4<f32> {
    if u.relight.params.y == 0.0 {
        return vec4<f32>(0.0, 0.0, 1.0, -1.0);
    }
    let width = textureDimensions(sky_light).x;
    let word = textureLoad(sky_light, vec2<u32>(idx % width, idx / width), 0).r;
    if (word >> 24u) == 0u {
        return vec4<f32>(0.0, 0.0, 1.0, -1.0);
    }
    // Octahedral coordinates back to a unit vector.
    let e = vec2<f32>(f32((word >> 8u) & 0xffu), f32((word >> 16u) & 0xffu)) / 255.0 * 2.0 - 1.0;
    var b = vec3<f32>(e, 1.0 - abs(e.x) - abs(e.y));
    if b.z < 0.0 {
        let sign = select(vec2<f32>(-1.0), vec2<f32>(1.0), b.xy >= vec2<f32>(0.0));
        b = vec3<f32>((1.0 - abs(b.yx)) * sign, b.z);
    }
    return vec4<f32>(normalize(b), f32(word & 0xffu) / 255.0);
}

// How much relighting multiplies the linear light of splat `idx` at world
// `center` with covariance `cov`, seen along `view` (from the eye): the new
// light over the captured light, for a surface facing its thinnest axis
// (bent towards its open sky, if known). `captured_light`: its layer's.
fn relight_gain(idx: u32, center: vec3<f32>, cov: mat3x3<f32>, view: vec3<f32>, captured_light: f32) -> vec3<f32> {
    let axis = thinnest_axis(cov);
    // Which side is the front isn't known: the one seen is lit.
    let n = select(axis.xyz, -axis.xyz, dot(axis.xyz, view) > 0.0);
    var open = 1.0;
    var facing_sky = n;
    let sky = sky_open(idx);
    if sky.w >= 0.0 {
        open = max(sky.w, MIN_OPEN_SKY);
        let bent = n + sky.xyz;
        if dot(bent, bent) > 1e-4 {
            facing_sky = normalize(bent);
        }
    }
    let d = normalize(u.relight.env_rotation * facing_sky);
    var light = open * sh_irradiance(u.relight.sky, d, axis.w);
    if u.relight.sun_dir.w != 0.0 {
        // A round splat gets a quarter of the sun on average.
        let facing = mix(0.25, max(dot(n, u.relight.sun_dir.xyz), 0.0), axis.w);
        if facing > 0.0 {
            light += u.relight.sun_color.rgb * facing * sun_visibility(center, cov);
        }
    }
    let captured = open * captured_light * sh_irradiance(u.relight.captured, d, axis.w);
    return light / max(captured, vec3<f32>(1e-4));
}

// How opaque the splats a crop cuts away are drawn, of what they are. Low, as
// they add up: a surface is several splats deep, and the kept part is often
// behind many of them.
const GHOST_OPACITY: f32 = 0.05;

// Whether the splats layer `index`'s crop cuts away are drawn, as ghosts. Not in
// the rings view, whose rings would be as strong as the kept splats'.
fn ghosts_cut(index: u32) -> bool {
    return (u.selection.w >> 8u) == index + 1u && (u.selection.w & RINGS) == 0u;
}

// A splat as drawn, before it's expanded into a triangle or quad.
struct Shaded {
    // False if it isn't drawn (hidden, culled, or not in this sky pass).
    visible: bool,
    // Center in normalized device coordinates.
    ndc: vec2<f32>,
    // Half axes of the ellipse |local| = 1 in pixels.
    major: vec2<f32>,
    minor: vec2<f32>,
    // View depth of the center.
    depth: f32,
    // On the camera's side of `u.grid_plane`.
    front: bool,
    // As output: rgb (linear for an sRGB target) and alpha.
    color: vec4<f32>,
    // Its mark (`mark_of`).
    mark: u32,
};

fn shade(idx: u32) -> Shaded {
    return shade_as(idx, true);
}

// `shade`, leaving the color black (but for its alpha) unless `colored`: the
// surface and occluder passes use only the alpha, and their vertex shader
// shades each splat three times.
fn shade_as(idx: u32, colored: bool) -> Shaded {
    var s: Shaded;
    s.visible = false;

    let word = state[idx];
    let flags = state_flags(word);
    let layer = layers[min(state_layer(word), MAX_LAYERS - 1u)];
    let unselected = (u.selection.w & 4u) != 0u && (flags & SELECTED) == 0u;
    if (flags & (HIDDEN | DELETED)) != 0u || layer.params.y == 0.0 || unselected {
        return s;
    }
    let ghost = !layer_keeps(layer, centers[idx].xyz);
    // Only where colors are seen: a ghost is no surface, and blocks no light.
    if ghost && !(colored && ghosts_cut(state_layer(word))) {
        return s;
    }
    if u.sky.y > 0.0 {
        // A sky occluder pass draws the casting layers of one kind: captured
        // (z = 1) or added (z = 2); the sun's (z = 3) all casting layers.
        let contact = layer_contact(layer);
        let captured = (contact & CONTACT_CAPTURED) != 0u;
        if (contact & CONTACT_CASTS) == 0u || (u.sky.z != 3.0 && captured != (u.sky.z == 1.0)) {
            return s;
        }
    }

    let center = centers[idx];
    let b = idx * 6u;
    let cov3d = mat3x3<f32>(
        covs[b + 0u], covs[b + 1u], covs[b + 2u],
        covs[b + 1u], covs[b + 3u], covs[b + 4u],
        covs[b + 2u], covs[b + 4u], covs[b + 5u],
    );
    let placed = place_splat(u.place, layer, word, center.xyz, cov3d);
    let f = project_splat(u.view, u.proj, u.viewport, vec4<f32>(placed.center, center.w), placed.cov, u.flags.w != 0u, select(MIN_OPACITY, 0.0, (u.selection.w & RINGS) != 0u));
    if !f.visible {
        return s;
    }

    let axes = ellipse_axes(f.cov);
    s.major = min(sqrt(2.0 * axes.lambda1), 1024.0) * axes.major_dir;
    s.minor = min(sqrt(2.0 * axes.lambda2), 1024.0) * vec2<f32>(axes.major_dir.y, -axes.major_dir.x);
    s.ndc = f.ndc;
    s.depth = -(u.view * vec4<f32>(placed.center, 1.0)).z;
    s.front = dot(u.grid_plane.xyz, placed.center) + u.grid_plane.w > 0.0;
    if !colored {
        s.color = vec4<f32>(vec3<f32>(0.0), recolored_alpha(f.alpha * layer.params.x, recolor_weight(idx, flags)));
        s.visible = true;
        return s;
    }
    // SH coefficients are in the splat's local frame, so look up the color
    // with the view direction mapped back into it.
    let world_dir = view_dir(u.view, u.proj, u.eye.xyz, placed.center);
    let dir = normalize(placed.to_local * world_dir);
    let recolor_w = recolor_weight(idx, flags);
    // The layer's color adjustment is linear, so it applies before recoloring
    // and clamping.
    let base = layer.color * sh_coeff(sh_base(idx), 0u);
    var colors = Colors(base, layer.color * eval_sh(idx, dir) - base);
    // Its mark, but where the stroke in progress recolors: that goes over it.
    let recolored_here = u.recolor_goal.y != 0.0;
    let over = select(0.0, recolor_w / max(u.recolor.a, 1e-4), recolored_here);
    s.mark = mark_of(idx, word);
    let mark = u.tints[s.mark].color;
    let tinted = mark.a * (1.0 - over);
    colors.base = mix(colors.base, mark.rgb, tinted);
    colors.rest *= 1.0 - tinted;
    colors = recolored(idx, colors, recolor_w, layer.color);
    var rgb = clamp(colors.base + colors.rest, vec3<f32>(0.0), vec3<f32>(1.0));
    // Occlusion (contact shadows) takes light away: a factor of linear light.
    var contact = 1.0;
    if u.sky.x > 0.0 {
        let dark = f32((contact_shade[idx / 4u] >> (8u * (idx % 4u))) & 0xffu) / 255.0;
        contact = 1.0 - u.sky.x * dark;
    }
    if u.relight.params.x != 0.0 && layer_relit(layer) {
        // Relit splats are lit like meshes, in linear light, and shown like
        // them (`display_color`: exposure, tone mapping, sRGB). Only the
        // diffuse (base) color takes the new light; the view-dependent rest
        // stays as captured.
        let base = srgb_to_linear(clamp(colors.base, vec3<f32>(0.0), vec3<f32>(1.0)));
        let seen = srgb_to_linear(rgb);
        let gain = relight_gain(idx, placed.center, placed.cov, world_dir, layer.crops.z);
        let linear = max(base * gain + seen - base, vec3<f32>(0.0)) * contact;
        rgb = display_color(linear, max(u.occlusion.y, 0.0), u32(u.relight.params.w));
    } else if !layer_light_baked(layer) {
        // A layer with the scene's light baked in has its contact shadows
        // and exposure in its colors already, and shows as it is.
        // 3DGS colors are sRGB-encoded (taken as gamma 2.2 here).
        rgb *= pow(contact, 1.0 / 2.2);
        if u.occlusion.y != 1.0 {
            // Exposure, in linear light like the meshes'; captured colors
            // have nothing above white to bring down.
            rgb = min(rgb * pow(max(u.occlusion.y, 0.0), 1.0 / 2.2), vec3<f32>(1.0));
        }
    }
    if u.range.z != 0.0 && (s.depth < u.range.x || s.depth > u.range.y) {
        // Outside the Range selection: flat gray, cool in front of it and
        // warm beyond it. Before the selection tint, which stays visible.
        let gray = 0.25 + 0.5 * dot(rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
        rgb = gray * select(FAR_GRAY, NEAR_GRAY, s.depth < u.range.x);
    }
    let look = selection_look(idx, flags);
    if look == LOOK_SELECTED {
        // Less where a stroke recolors or a tint marks, or their colors
        // would hardly show on selected splats.
        let marked = max(tinted, select(0.0, recolor_w, recolored_here));
        rgb = mix(rgb, u.selection_color.rgb, 0.6 * (1.0 - marked));
    } else if look == LOOK_DROPPED {
        // Gray (keeping the brightness) with a little of the selection tint:
        // apart from both the vivid selection and the scene's own colors.
        let luma = dot(rgb, LUMA);
        rgb = mix(vec3<f32>(luma), u.selection_color.rgb, 0.3);
    } else if u.selection.y != 0u && (flags & LOCKED) != 0u {
        // Gray and darker, detail still visible. No tint of its own: any hue
        // is some theme's, or some user's, selection color.
        rgb = vec3<f32>(dot(rgb, LUMA) * LOCKED_DIM);
    }
    var alpha = recolored_alpha(f.alpha * layer.params.x, recolor_w);
    if ghost {
        rgb = vec3<f32>(dot(rgb, LUMA));
        alpha *= GHOST_OPACITY;
        if alpha < MIN_OPACITY {
            return s;
        }
    }
    if u.flags.x != 0u {
        // 3DGS colors are sRGB-encoded; an sRGB target expects linear output.
        rgb = pow(rgb, vec3<f32>(2.2));
    }
    s.color = vec4<f32>(rgb, alpha);
    s.visible = true;
    return s;
}

// The vertex at `corner` (in units where the Gaussian is exp(-dot(local,
// local)); it drops to exp(-4) at |local| = 2) of a shaded splat's shape.
fn splat_vertex(corner: vec2<f32>, ndc: vec2<f32>, major: vec2<f32>, minor: vec2<f32>, depth: f32, color: vec4<f32>, id: u32, mark: u32) -> VsOut {
    var out: VsOut;
    let offset_px = corner.x * major + corner.y * minor;
    out.position = vec4<f32>(ndc + offset_px * 2.0 / u.viewport, 0.5, 1.0);
    out.local = corner;
    out.screen = vec2<f32>(out.position.x * 0.5 + 0.5, 0.5 - out.position.y * 0.5);
    out.depth = depth;
    out.color = color;
    out.id = id;
    out.mark = mark;
    return out;
}

// The surface and sky occluder passes: shades in the vertex shader, a
// triangle per splat (vertices 3i to 3i + 2), not instanced (see
// `vs_projected`). Every vertex shades its splat again: a quad's four, a
// triangle's three.
@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> VsOut {
    // The occluder passes draw the splats listed in `order` (contact
    // shadows: those their maps see; relighting: the shown ones); the
    // surface pass draws them all, in any order (it's depth tested).
    var idx = vi / 3u;
    if u.sky.y > 0.0 {
        idx = order[idx];
    }
    let s = shade_as(idx, false);
    // Fragments less opaque than this are discarded (`fs_occluder`,
    // `fs_surface`), so the triangle only has to reach where
    // exp(-r²) · alpha falls to it: r² = ln(alpha / least).
    let least = select(SURFACE_ALPHA, OCCLUDER_ALPHA, u.sky.y > 0.0);
    if !s.visible || s.color.a <= least {
        var out: VsOut;
        out.position = CULLED;
        return out;
    }
    let reach = min(sqrt(log(s.color.a / least)) * 0.5, 1.0);
    return splat_vertex(TRIANGLE[vi % 3u] * reach, s.ndc, s.major, s.minor, s.depth, s.color, idx, 0u);
}

// Orders view depths so that ascending keys are back to front: maps the
// float to a u32 with the same ordering (flip all bits of negatives, only
// the sign bit of positives), then inverts it.
fn depth_key(depth: f32) -> u32 {
    let bits = bitcast<u32>(depth);
    let mask = select(0x80000000u, 0xffffffffu, (bits >> 31u) == 1u);
    return ~(bits ^ mask);
}

// A drawn splat's `projected` depth as a `depth_key` (the side bit, an ulp
// of the depth, shifted out): what `cs_project` takes the range of.
fn depth_order(depth: u32) -> u32 {
    return depth_key(bitcast<f32>(depth)) >> 1u;
}

// The view depth of a `depth_order` (to an ulp).
fn order_depth(order: u32) -> f32 {
    let flipped = ~(order << 1u);
    // `depth_key`'s masks: positives had their sign bit set, negatives all
    // their bits flipped.
    return bitcast<f32>(select(~flipped, flipped ^ 0x80000000u, (flipped >> 31u) == 1u));
}

// The sort key of a drawn splat's `projected` depth, 16 bits (SORT_KEY_BITS
// in upload.rs): the depth, fitted to `lo..=hi`, the frame's range of
// `depth_order`s, so that two sort passes do rather than four. In
// perspective views the key keeps the float's top bits over that range, so
// its steps are as fine relative to the depth near as far (about 0.1 mm a
// metre over 1 to 100 m).
// Orthographic views draw what's behind the eye too, so depths straddle
// zero, where the float's bits would spend most steps on the depths nearest
// it: they're spaced evenly over the range instead.
fn sort_key(depth: u32, lo: u32, hi: u32) -> u32 {
    if is_orthographic(u.proj) {
        // `lo` is the farthest (ascending keys are back to front).
        let far = order_depth(lo);
        let span = far - order_depth(hi);
        if span <= 0.0 {
            return 0u;
        }
        let t = clamp((far - bitcast<f32>(depth)) / span, 0.0, 1.0);
        return u32(t * 65535.0);
    }
    let shift = max(32u - countLeadingZeros(hi - lo), 16u) - 16u;
    return (depth_order(depth) - lo) >> shift;
}

var<workgroup> group_count: atomic<u32>;
// The least and greatest `depth_order` of the workgroup's drawn splats.
var<workgroup> group_lo: atomic<u32>;
var<workgroup> group_hi: atomic<u32>;

// The workgroup number of a dispatch over all splats (`u.prepass.y` per row).
fn group_index(wg: vec3<u32>) -> u32 {
    return wg.y * u.prepass.y + wg.x;
}

// Shades every splat into `projected_out`, and counts each workgroup's.
@compute @workgroup_size(256)
fn cs_project(@builtin(local_invocation_index) lid: u32, @builtin(workgroup_id) wg: vec3<u32>) {
    if lid == 0u {
        atomicStore(&group_count, 0u);
        atomicStore(&group_lo, 0xffffffffu);
        atomicStore(&group_hi, 0u);
    }
    workgroupBarrier();
    // A dispatch is over the splats of `sh_part`, which starts at a multiple
    // of 256. Its last row may go on past them, into the next part's.
    let i = sh_part.x + group_index(wg) * 256u + lid;
    let end = min(u.prepass.x, sh_part.y);
    if i < end {
        let s = shade(i);
        if s.visible {
            let base = u.prepass.z + i * RECORD_WORDS;
            projected_out[base] = bitcast<u32>(s.ndc.x);
            projected_out[base + 1u] = bitcast<u32>(s.ndc.y);
            projected_out[base + 2u] = pack2x16float(s.major);
            projected_out[base + 3u] = pack2x16float(s.minor);
            projected_out[base + 4u] = pack2x16float(s.color.rg);
            projected_out[base + 5u] = pack2x16float(s.color.ba);
            // The depth loses its last bit to the side (an ulp).
            let depth = (bitcast<u32>(s.depth) & ~FRONT) | select(0u, FRONT, s.front);
            projected_out[i] = depth;
            let mark = select(0u, s.mark, u.tints[s.mark].pattern.x != 0.0);
            projected_out[base + 6u] = (depth & ~MARK) | (mark << 1u);
            let order = depth_order(depth);
            atomicMin(&group_lo, order);
            atomicMax(&group_hi, order);
            atomicAdd(&group_count, 1u);
        } else {
            projected_out[i] = NOT_DRAWN;
        }
    }
    workgroupBarrier();
    if lid == 0u && i < end {
        let g = i / 256u;
        group_counts[g] = atomicLoad(&group_count);
        group_counts[u.prepass.w + g] = atomicLoad(&group_lo);
        group_counts[2u * u.prepass.w + g] = atomicLoad(&group_hi);
    }
}

var<workgroup> partial: array<u32, 256>;
var<workgroup> frame_lo: atomic<u32>;
var<workgroup> frame_hi: atomic<u32>;

// Must match DRAW_CHUNKS in splat.rs.
const DRAW_CHUNKS: u32 = 8u;

// Writes draw `draw` of `draw_args`: the splats `first..end` in draw order
// (front to back).
fn write_draw(draw: u32, first: u32, end: u32) {
    let at = 4u * draw;
    // Vertices, instances, first vertex, first instance.
    draw_args[at] = 3u * (end - first);
    draw_args[at + 1u] = 1u;
    draw_args[at + 2u] = 3u * first;
    draw_args[at + 3u] = 0u;
}

// Writes the draw of all `n` listed splats, and its DRAW_CHUNKS chunks: as
// near equal as whole splats go, the first `n % DRAW_CHUNKS` one larger.
fn write_draws(n: u32) {
    write_draw(0u, 0u, n);
    let size = n / DRAW_CHUNKS;
    let larger = n % DRAW_CHUNKS;
    for (var k = 0u; k < DRAW_CHUNKS; k++) {
        let start = size * k + min(k, larger);
        let end = size * (k + 1u) + min(k + 1u, larger);
        write_draw(1u + k, start, end);
    }
}

// One workgroup: turns `group_counts` into each workgroup's first entry
// (an exclusive prefix sum over `u.prepass.w` of them), and writes how many
// to sort and draw and the frame's range of depths. Each thread sums a run of counts, the runs' sums are
// scanned, and each thread then writes its run's offsets.
@compute @workgroup_size(256)
fn cs_offsets(@builtin(local_invocation_index) lid: u32) {
    if lid == 0u {
        atomicStore(&frame_lo, 0xffffffffu);
        atomicStore(&frame_hi, 0u);
    }
    workgroupBarrier();
    let groups = u.prepass.w;
    let run = (groups + 255u) / 256u;
    let start = min(lid * run, groups);
    let end = min(start + run, groups);
    var sum = 0u;
    var lo = 0xffffffffu;
    var hi = 0u;
    for (var g = start; g < end; g++) {
        sum += group_counts[g];
        lo = min(lo, group_counts[groups + g]);
        hi = max(hi, group_counts[2u * groups + g]);
    }
    atomicMin(&frame_lo, lo);
    atomicMax(&frame_hi, hi);
    partial[lid] = sum;
    workgroupBarrier();
    // Hillis-Steele inclusive scan of the runs' sums.
    for (var offset = 1u; offset < 256u; offset <<= 1u) {
        var v = partial[lid];
        if lid >= offset {
            v += partial[lid - offset];
        }
        workgroupBarrier();
        partial[lid] = v;
        workgroupBarrier();
    }
    var next = partial[lid] - sum;
    for (var g = start; g < end; g++) {
        let count = group_counts[g];
        group_counts[g] = next;
        next += count;
    }
    if lid == 255u {
        let total = partial[255];
        sort_len[0] = total;
        group_counts[3u * groups] = atomicLoad(&frame_lo);
        group_counts[3u * groups + 1u] = atomicLoad(&frame_hi);
        write_draws(total);
    }
}

// Which of the workgroup's threads have a splat to list, one bit each.
var<workgroup> listed: array<atomic<u32>, 8>;

// Lists the drawn splats' depth keys and indices for the sort, in index
// order: each workgroup's from where `cs_offsets` says, by thread.
@compute @workgroup_size(256)
fn cs_compact(@builtin(local_invocation_index) lid: u32, @builtin(workgroup_id) wg: vec3<u32>) {
    if lid < 8u {
        atomicStore(&listed[lid], 0u);
    }
    workgroupBarrier();
    let i = group_index(wg) * 256u + lid;
    var depth = NOT_DRAWN;
    if i < u.prepass.x {
        depth = projected[i];
    }
    let word = lid / 32u;
    let bit = 1u << (lid % 32u);
    if depth != NOT_DRAWN {
        atomicOr(&listed[word], bit);
    }
    workgroupBarrier();
    if depth != NOT_DRAWN {
        // Its place among the workgroup's: the listed threads before it.
        var rank = countOneBits(atomicLoad(&listed[word]) & (bit - 1u));
        for (var w = 0u; w < word; w++) {
            rank += countOneBits(atomicLoad(&listed[w]));
        }
        let slot = group_counts[group_index(wg)] + rank;
        let range = 3u * u.prepass.w;
        keys_out[slot] = sort_key(depth, group_counts[range], group_counts[range + 1u]);
        values_out[slot] = i;
    }
}

// Corners of an equilateral triangle around the circle |local| = 2.
const TRIANGLE = array<vec2<f32>, 3>(
    vec2<f32>(0.0, 4.0),
    vec2<f32>(-3.4641016, -2.0),
    vec2<f32>(3.4641016, -2.0),
);

// The main draw: a triangle per listed splat, front to back (the list from
// its end), so that the pixels the splats in front make opaque can be left
// out of the rest (`SplatRenderer::paint_chunked`). One triangle instead of
// a quad's two, and no instancing: instances of a few vertices fill the
// vertex shader's waves poorly (on AMD GPUs a wave can take a single
// instance), so instanced quads are slower at any
// resolution, though triangles cover more pixels (`examples/render_bench.rs`
// times the draw).
//
// With BACK_TO_FRONT, the list runs from its start, for blending over what's
// drawn before (`SplatRenderer::depth_pipeline`): blending under needs the
// target's alpha, which two-channel targets haven't got.
override BACK_TO_FRONT: bool = false;
// Leaves out the splats beyond `u.grid_plane` (`SplatRenderer::paint_cover`).
override FRONT_ONLY: bool = false;

@vertex
fn vs_projected(@builtin(vertex_index) v: u32) -> VsOut {
    let drawn = v / 3u;
    let idx = order[select(listed_len[0] - 1u - drawn, drawn, BACK_TO_FRONT)];
    let base = u.prepass.z + idx * RECORD_WORDS;
    if FRONT_ONLY && (projected[base + 6u] & FRONT) == 0u {
        var out: VsOut;
        out.position = CULLED;
        return out;
    }
    let ndc = vec2<f32>(bitcast<f32>(projected[base]), bitcast<f32>(projected[base + 1u]));
    let color = vec4<f32>(unpack2x16float(projected[base + 4u]), unpack2x16float(projected[base + 5u]));
    // Shrunk to where `fs_main` and `fs_depth` stop drawing, for fewer
    // fragments: exp(-r²) · opacity falls under 1/255 beyond
    // r² = ln(255 · opacity), within |local| = 2 below an opacity of
    // e⁴/255, which faint splats are (a sky dome's, the edges of surfaces).
    // The rings view draws every splat's edge at |local| = 2.
    var reach = 1.0;
    if (u.selection.w & RINGS) == 0u {
        if 255.0 * color.a <= 1.0 {
            var out: VsOut;
            out.position = CULLED;
            return out;
        }
        reach = min(sqrt(log(255.0 * color.a)) * 0.5, 1.0);
    }
    return splat_vertex(
        TRIANGLE[v % 3u] * reach,
        ndc,
        unpack2x16float(projected[base + 2u]),
        unpack2x16float(projected[base + 3u]),
        bitcast<f32>(projected[base + 6u] & ~MARK),
        color,
        idx,
        (projected[base + 6u] & MARK) >> 1u,
    );
}

// The rings view (`u.selection.w` bit 3): each splat's edge, where it's cut
// off (|local| = 2), is drawn as a line RING_PX pixels wide at RING_ALPHA,
// whatever the splat's opacity, so faint splats show how far they reach.
const RINGS: u32 = 8u;
const RING_PX: f32 = 2.0;
const RING_ALPHA: f32 = 0.6;

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let r2 = dot(in.local, in.local);
    var ring = 0.0;
    // Before any discard: derivatives (`fwidth`) need uniform control flow,
    // which a branch on a uniform keeps.
    if (u.selection.w & RINGS) != 0u {
        let r = sqrt(r2);
        // Pixels in from the edge; |local| changes by `fwidth(r)` per pixel.
        let inside = (2.0 - r) / max(fwidth(r), 1e-6);
        ring = clamp(inside, 0.0, 1.0) * clamp(RING_PX + 1.0 - inside, 0.0, 1.0);
    }
    if r2 > 4.0 {
        discard;
    }
    let alpha = max(min(exp(-r2) * in.color.a, 0.99), RING_ALPHA * ring);
    if alpha < 1.0 / 255.0 {
        discard;
    }
    if u.occlusion.x != 0.0 {
        let size = textureDimensions(mesh_depth);
        let texel = min(vec2<u32>(in.screen * vec2<f32>(size)), size - 1u);
        let near_size = textureDimensions(near_depth);
        let near_texel = min(vec2<u32>(in.screen * vec2<f32>(near_size)), near_size - 1u);
        if in.depth > textureLoad(mesh_depth, texel, 0).r
            || in.depth <= textureLoad(near_depth, near_texel, 0).r {
            discard;
        }
    }
    var rgb = in.color.rgb;
    if in.mark != 0u {
        rgb = patterned(rgb, u.tints[in.mark], in.position.xy);
    }
    return vec4<f32>(rgb * alpha, alpha);
}

// `rgb` with `tint`'s pattern over it at pixel `at`. Every splat marked alike
// draws the same pattern there, so it stays sharp however many blend.
fn patterned(rgb: vec3<f32>, tint: Tint, at: vec2<f32>) -> vec3<f32> {
    let cover = pattern_cover(u32(tint.pattern.x), at, tint.pattern.y);
    var color = tint.color.rgb;
    if u.flags.x != 0u {
        color = pow(color, vec3<f32>(2.2));
    }
    return mix(rgb, color, PATTERN_ALPHA * cover);
}

const PATTERN_ALPHA: f32 = 0.85;

// How much of pixel `at` a pattern covers, 0 to 1, by its number in
// `gw_core::TintPattern`. `scale`: pixels per screen point.
fn pattern_cover(pattern: u32, at: vec2<f32>, scale: f32) -> f32 {
    switch pattern {
        case 1u: { return stripe(at.x + at.y, scale); }
        case 2u: { return stripe(at.x - at.y, scale); }
        default: { return 0.0; }
    }
}

// Diagonal stripes 2.5 points wide, 9 apart. `d`: x plus or minus y.
fn stripe(d: f32, scale: f32) -> f32 {
    let period = 9.0 * scale;
    let across = d * 0.70710678;
    let from_middle = abs(fract(across / period) - 0.5) * period;
    return clamp(1.25 * scale - from_middle + 0.5, 0.0, 1.0);
}

// Depth views (`views.rs`, `ViewOutput::Depth`): the splats' view depth
// blended like a color (premultiplied, front to back), so r / g is the
// expected depth and g the coverage. Alpha repeats g for the blend.
@fragment
fn fs_depth(in: VsOut) -> @location(0) vec4<f32> {
    let r2 = dot(in.local, in.local);
    if r2 > 4.0 {
        discard;
    }
    let alpha = min(exp(-r2) * in.color.a, 0.99);
    if alpha < 1.0 / 255.0 {
        discard;
    }
    return vec4<f32>(in.depth * alpha, alpha, 0.0, alpha);
}

struct SurfaceOut {
    @location(0) depth: f32,
    @builtin(frag_depth) order: f32,
};

// Whether the surface passes keep a fragment: at least SURFACE_ALPHA opaque.
fn on_surface(in: VsOut) -> bool {
    let r2 = dot(in.local, in.local);
    return r2 <= 4.0 && exp(-r2) * in.color.a >= SURFACE_ALPHA;
}

// The depth test's key for a fragment at view depth `depth`: it only has to
// grow with the view depth (which is negative behind the eye in orthographic
// views), not be precise.
fn surface_order(depth: f32) -> f32 {
    return 0.5 + atan(depth) / 3.14159265;
}

// The surface depth pass: of the fragments at least SURFACE_ALPHA opaque, the
// depth test keeps the nearest, whose view depth goes to the color target.
@fragment
fn fs_surface(in: VsOut) -> SurfaceOut {
    if !on_surface(in) {
        discard;
    }
    var out: SurfaceOut;
    out.depth = in.depth;
    out.order = surface_order(in.depth);
    return out;
}

struct SurfaceIdsOut {
    @location(0) depth: f32,
    // The splat, as `0xffffffff - index`: 0, the clear value, is none.
    @location(1) id: u32,
    @builtin(frag_depth) order: f32,
};

// `fs_surface`, and which splat the kept fragment is of: the splat each
// pixel shows, for previews (`PreviewStage::seen`).
@fragment
fn fs_surface_ids(in: VsOut) -> SurfaceIdsOut {
    if !on_surface(in) {
        discard;
    }
    var out: SurfaceIdsOut;
    out.depth = in.depth;
    out.id = 0xffffffffu - in.id;
    out.order = surface_order(in.depth);
    return out;
}

// PCG hash (Jarzynski & Olano 2020): well-mixed bits from any input.
fn pcg(v: u32) -> u32 {
    let state = v * 747796405u + 2891336453u;
    let word = ((state >> ((state >> 28u) + 4u)) ^ state) * 277803737u;
    return (word >> 22u) ^ word;
}

// The least opacity of a fragment `fs_occluder` keeps.
const OCCLUDER_ALPHA: f32 = 0.05;

// The sky occluder pass (contact shadows): the depth along a sky direction
// (0–1 over the map's range) of the nearest fragment kept. Each fragment is
// kept with the probability of its opacity (stochastic transparency), with
// choices independent per splat, texel and direction: so several translucent
// layers block as much as their combined opacity does, nearest first,
// without sorting, and the noise averages out over the directions.
@fragment
fn fs_occluder(in: VsOut) -> @builtin(frag_depth) f32 {
    let z = occluder_depth(in);
    if z < 0.0 {
        discard;
    }
    return z;
}

struct OccluderIdsOut {
    // The splat's index; only means something where the depth isn't clear.
    @location(0) id: u32,
    @builtin(frag_depth) depth: f32,
};

// `fs_occluder`, and which splat the kept fragment is of: for added layers,
// whose splats don't count as in the way of their own layer
// (`contact_shadows.wgsl`).
@fragment
fn fs_occluder_ids(in: VsOut) -> OccluderIdsOut {
    let z = occluder_depth(in);
    if z < 0.0 {
        discard;
    }
    var out: OccluderIdsOut;
    out.id = in.id;
    out.depth = z;
    return out;
}

// The depth the occluder passes write for a fragment, -1 if it isn't kept.
fn occluder_depth(in: VsOut) -> f32 {
    let r2 = dot(in.local, in.local);
    let z = in.depth * u.sky.y;
    let alpha = exp(-r2) * in.color.a;
    let texel = vec2<u32>(in.position.xy);
    let h = pcg(in.id ^ pcg(texel.x ^ pcg(texel.y ^ pcg(u32(u.sky.w)))));
    let chance = f32(h >> 8u) / 16777216.0;
    // Nearly invisible fragments (faint floaters) are left out.
    if r2 > 4.0 || alpha < OCCLUDER_ALPHA || alpha <= chance || z < 0.0 || z > 1.0 {
        return -1.0;
    }
    return z;
}
