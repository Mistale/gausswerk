// Splat projection shared by the render and selection shaders, so selection
// always matches what is drawn. Prepended to those shaders at build time.

struct Footprint {
    // False if the splat is culled (invisible, behind the camera or off screen).
    visible: bool,
    // Center in normalized device coordinates (y up).
    ndc: vec2<f32>,
    // Dilated 2D covariance in pixels (y up): [[cov.x, cov.y], [cov.y, cov.z]].
    cov: vec3<f32>,
    // Opacity after the optional Mip-Splatting compensation.
    alpha: f32,
};

// True for an orthographic projection: its bottom row is (0, 0, 0, 1), where a
// perspective one has (0, 0, -1, 0).
fn is_orthographic(proj: mat4x4<f32>) -> bool {
    return proj[2][3] == 0.0;
}

// Unit direction from the camera to world point `p`: the view direction
// everywhere in an orthographic view.
fn view_dir(view: mat4x4<f32>, proj: mat4x4<f32>, eye: vec3<f32>, p: vec3<f32>) -> vec3<f32> {
    if is_orthographic(proj) {
        // The camera looks down its -Z; its Z axis in world space is the
        // view matrix's third row.
        return -vec3<f32>(view[0][2], view[1][2], view[2][2]);
    }
    return normalize(p - eye);
}

// The least opacity a splat is drawn with: below it, no pixel of it shows.
// The rings view draws (and selects) fainter ones too, down to 0.
const MIN_OPACITY: f32 = 1.0 / 255.0;

// `center.w` is the opacity after the sigmoid; `viewport` is in pixels.
// Splats below `min_opacity` are culled.
fn project_splat(
    view: mat4x4<f32>,
    proj: mat4x4<f32>,
    viewport: vec2<f32>,
    center: vec4<f32>,
    cov3d: mat3x3<f32>,
    mip: bool,
    min_opacity: f32,
) -> Footprint {
    var f: Footprint;
    f.visible = false;
    let opacity = center.w;
    if opacity < min_opacity || opacity <= 0.0 {
        return f;
    }

    let cam = view * vec4<f32>(center.xyz, 1.0);
    // Orthographic views draw everything along the view axis, also behind the eye.
    if -cam.z < 0.01 && !is_orthographic(proj) {
        return f;
    }
    let clip = proj * cam;
    let ndc = clip.xy / clip.w;
    if any(abs(ndc) > vec2<f32>(1.3)) {
        return f;
    }

    // Jacobian of the projection at the splat center (EWA splatting), mapping
    // camera space to pixels. Differentiating ndc = clip.xy / clip.w gives the
    // rows (proj row i - ndc_i * proj row 3) / clip.w, for perspective and
    // orthographic projections alike. Pixels are half the viewport per NDC unit.
    let row3 = vec3<f32>(proj[0][3], proj[1][3], proj[2][3]);
    let half = 0.5 * viewport / clip.w;
    let dx = (vec3<f32>(proj[0][0], proj[1][0], proj[2][0]) - ndc.x * row3) * half.x;
    let dy = (vec3<f32>(proj[0][1], proj[1][1], proj[2][1]) - ndc.y * row3) * half.y;
    let jac = transpose(mat3x3<f32>(dx, dy, vec3<f32>(0.0)));
    let view_rot = mat3x3<f32>(view[0].xyz, view[1].xyz, view[2].xyz);
    let t = jac * view_rot;
    let cov2d = t * cov3d * transpose(t);

    // Low-pass dilation keeps sub-pixel splats from aliasing. Standard 3DGS adds
    // 0.3 px² and leaves opacity alone. The Mip-Splatting 2D filter adds 0.1 px²
    // and scales opacity so the splat's total energy is preserved; scenes
    // trained with it look too thin rendered without it, and vice versa.
    let dilation = select(0.3, 0.1, mip);
    let off = cov2d[0][1];
    let det_before = max(cov2d[0][0] * cov2d[1][1] - off * off, 1e-6);
    let a = cov2d[0][0] + dilation;
    let c = cov2d[1][1] + dilation;
    var alpha = opacity;
    if mip {
        alpha *= sqrt(det_before / max(a * c - off * off, 1e-6));
    }

    f.visible = true;
    f.ndc = ndc;
    f.cov = vec3<f32>(a, off, c);
    f.alpha = alpha;
    return f;
}

struct EllipseAxes {
    // Eigenvalues (variances along the axes), lambda1 >= lambda2.
    lambda1: f32,
    lambda2: f32,
    // Unit direction of the major axis; the minor axis is perpendicular.
    major_dir: vec2<f32>,
};

// Eigen-decomposition of a 2x2 covariance [[cov.x, cov.y], [cov.y, cov.z]].
fn ellipse_axes(cov: vec3<f32>) -> EllipseAxes {
    let a = cov.x;
    let off = cov.y;
    let c = cov.z;
    let mid = 0.5 * (a + c);
    let radius = length(vec2<f32>(0.5 * (a - c), off));
    var e: EllipseAxes;
    e.lambda1 = mid + radius;
    e.lambda2 = max(mid - radius, 0.1);
    e.major_dir = vec2<f32>(1.0, 0.0);
    if abs(off) > 1e-9 {
        e.major_dir = normalize(vec2<f32>(off, e.lambda1 - a));
    } else if c > a {
        e.major_dir = vec2<f32>(0.0, 1.0);
    }
    return e;
}

// Per-layer settings, one entry per layer in the `layers` buffer, followed by
// an entry per crop volume (`placement.rs`'s `layer_table`). Each shader
// reads entries through its own `layer_entry(i)`.
struct LayerGpu {
    // Local to world.
    model: mat4x4<f32>,
    model_inv: mat4x4<f32>,
    // Color adjustment (hue, saturation, brightness) applied to linear RGB.
    color: mat3x3<f32>,
    // x: opacity multiplier, y: 1 if visible, z: flags (CONTACT_CASTS |
    // CONTACT_RECEIVES | CONTACT_CAPTURED | LAYER_RELIT | LAYER_LIGHT_BAKED). A crop volume's
    // entry: w is its shape (1: box, 2: sphere; negative: it cuts).
    params: vec4<f32>,
    // A crop volume's entry: layer space to its unit volume, the rows of an
    // affine transform.
    crop_x: vec4<f32>,
    crop_y: vec4<f32>,
    crop_z: vec4<f32>,
    // x: the entry of the layer's first crop volume, y: how many it has, z:
    // the light the layer was captured in, relative to `Relight::captured`.
    crops: vec4<f32>,
};

const CONTACT_CASTS: u32 = 1u;
const CONTACT_RECEIVES: u32 = 2u;
const CONTACT_CAPTURED: u32 = 4u;
// Follows the scene's lights when splats are relit.
const LAYER_RELIT: u32 = 8u;
// The scene's light is in its colors already (`gw_core::Layer::light_baked`).
const LAYER_LIGHT_BAKED: u32 = 16u;

fn layer_contact(layer: LayerGpu) -> u32 {
    return u32(layer.params.z);
}

fn layer_relit(layer: LayerGpu) -> bool {
    return (u32(layer.params.z) & LAYER_RELIT) != 0u;
}

fn layer_light_baked(layer: LayerGpu) -> bool {
    return (u32(layer.params.z) & LAYER_LIGHT_BAKED) != 0u;
}

// Whether a splat centered at `local` (layer space) is left by the layer's
// crop: inside one of its keeping volumes (or there are none) and inside none
// of its cutting ones. Mirrors `gw_core::crop::Crop::keeps`.
fn layer_keeps(layer: LayerGpu, local: vec3<f32>) -> bool {
    let first = u32(layer.crops.x);
    let count = u32(layer.crops.y);
    let p = vec4<f32>(local, 1.0);
    var any_keep = false;
    var kept = false;
    for (var k = 0u; k < count; k++) {
        let volume = layer_entry(first + k);
        let shape = volume.params.w;
        let u = vec3<f32>(dot(volume.crop_x, p), dot(volume.crop_y, p), dot(volume.crop_z, p));
        var inside: bool;
        if abs(shape) == 2.0 {
            inside = dot(u, u) <= 1.0;
        } else {
            inside = all(abs(u) <= vec3<f32>(1.0));
        }
        if shape < 0.0 {
            if inside {
                return false;
            }
        } else {
            any_keep = true;
            kept = kept || inside;
        }
    }
    return kept || !any_keep;
}

// Whether a splat of `layer` centered at `local` is drawn as far as its layer
// goes: the layer is shown and doesn't crop it away.
fn layer_shows(layer: LayerGpu, local: vec3<f32>) -> bool {
    return layer.params.y != 0.0 && layer_keeps(layer, local);
}

// The axis a splat is thinnest along (xyz: its normal if it's flat) and how
// flat it is (w: 0 for a ball or a needle, 1 for a disc). The smallest
// eigenvalue of a symmetric 3×3 matrix in closed form (Smith 1961); its
// eigenvector is perpendicular to the rows of (C − λI).
fn thinnest_axis(cov: mat3x3<f32>) -> vec4<f32> {
    let trace = cov[0][0] + cov[1][1] + cov[2][2];
    if trace <= 0.0 {
        return vec4<f32>(0.0, 0.0, 1.0, 0.0);
    }
    // Scaled to trace 1, so tiny splats don't underflow.
    let c = cov * (1.0 / trace);
    let q = 1.0 / 3.0;
    let off = c[0][1] * c[0][1] + c[0][2] * c[0][2] + c[1][2] * c[1][2];
    let d = vec3<f32>(c[0][0] - q, c[1][1] - q, c[2][2] - q);
    let p = sqrt((dot(d, d) + 2.0 * off) / 6.0);
    if p < 1e-4 {
        return vec4<f32>(0.0, 0.0, 1.0, 0.0);
    }
    let identity = mat3x3<f32>(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(0.0, 0.0, 1.0));
    let b = (c - q * identity) * (1.0 / p);
    let phi = acos(clamp(determinant(b) * 0.5, -1.0, 1.0)) / 3.0;
    let largest = q + 2.0 * p * cos(phi);
    let smallest = q + 2.0 * p * cos(phi + 2.0943951);
    let middle = 1.0 - largest - smallest;
    let m = c - smallest * identity;
    var n = cross(m[0], m[1]);
    let n2 = cross(m[0], m[2]);
    let n3 = cross(m[1], m[2]);
    if dot(n2, n2) > dot(n, n) {
        n = n2;
    }
    if dot(n3, n3) > dot(n, n) {
        n = n3;
    }
    if dot(n, n) < 1e-12 {
        return vec4<f32>(0.0, 0.0, 1.0, 0.0);
    }
    let flatness = 1.0 - sqrt(max(smallest, 0.0) / max(middle, 1e-12));
    return vec4<f32>(normalize(n), clamp(flatness, 0.0, 1.0));
}

// A transform or lattice being previewed on the selected splats (while a
// gizmo or a lattice point is dragged).
struct Placement {
    // World-space delta applied after the layer's model matrix.
    preview: mat4x4<f32>,
    preview_inv: mat4x4<f32>,
    // x: 1 while a transform preview is active, y: 1 while a lattice one is,
    // z: 1 while the transform is soft (see `soft_deform`), w: the layer
    // it moves splats of besides the selection.
    flags: vec4<u32>,
    // The lattice's box: world-space minimum corner and 1 / size.
    lattice_origin: vec4<f32>,
    lattice_inv_size: vec4<f32>,
    // Control points per axis (xyz); w: 1 = smooth, 0 = linear.
    lattice_dims: vec4<u32>,
    // World to the box's axes.
    lattice_rot_inv: mat3x3<f32>,
    // Soft selection's field: xyz its minimum corner in world space, w 1 /
    // its cell width.
    soft_origin: vec4<f32>,
};

// The lattice deformation of `gw_core::lattice`; see there for the math.
// Each shader that includes this file defines `lattice_point(i)`, which
// returns control point `i` (x fastest, then y, then z).

// One axis's weights and their derivatives, nonzero for first..first + count.
struct AxisWeights {
    w: array<f32, 6>,
    d: array<f32, 6>,
    first: i32,
    count: i32,
};

// Raises Bernstein polynomials in `b` to degree `degree` (one de Casteljau step).
fn bernstein_raise(b: ptr<function, array<f32, 6>>, u: f32, degree: i32) {
    for (var j = degree; j > 0; j--) {
        (*b)[j] = (1.0 - u) * (*b)[j] + u * (*b)[j - 1];
    }
    (*b)[0] *= 1.0 - u;
}

// The weights are written into plain local arrays and put into the struct at
// the end: DX12's FXC can't write a dynamically indexed array that sits in a
// struct (error X3500), only a local array on its own.
fn lattice_axis(u: f32, n: i32, bezier: bool) -> AxisWeights {
    var w: array<f32, 6>;
    var d: array<f32, 6>;
    if !bezier {
        let cells = f32(n - 1);
        let s = u * cells;
        let c = clamp(i32(floor(s)), 0, n - 2);
        let t = s - f32(c);
        w[c] = 1.0 - t;
        w[c + 1] = t;
        d[c] = -cells;
        d[c + 1] = cells;
        return AxisWeights(w, d, c, 2);
    }
    w[0] = 1.0;
    for (var degree = 1; degree < n - 1; degree++) {
        bernstein_raise(&w, u, degree);
    }
    let degree = f32(n - 1);
    for (var i = 0; i < n; i++) {
        var below = 0.0;
        if i > 0 {
            below = w[i - 1];
        }
        d[i] = degree * (below - w[i]);
    }
    bernstein_raise(&w, u, n - 1);
    return AxisWeights(w, d, 0, n);
}

struct Deformed {
    center: vec3<f32>,
    // How the deformation stretches and turns the neighbourhood of `center`.
    jacobian: mat3x3<f32>,
};

fn lattice_deform(p: Placement, x: vec3<f32>) -> Deformed {
    let u = (p.lattice_rot_inv * (x - p.lattice_origin.xyz)) * p.lattice_inv_size.xyz;
    let n = vec3<i32>(p.lattice_dims.xyz);
    let bezier = p.lattice_dims.w != 0u;
    let ax = lattice_axis(u.x, n.x, bezier);
    let ay = lattice_axis(u.y, n.y, bezier);
    let az = lattice_axis(u.z, n.z, bezier);
    var pos = vec3<f32>(0.0);
    var dx = vec3<f32>(0.0);
    var dy = vec3<f32>(0.0);
    var dz = vec3<f32>(0.0);
    for (var z = az.first; z < az.first + az.count; z++) {
        for (var y = ay.first; y < ay.first + ay.count; y++) {
            let w_yz = ay.w[y] * az.w[z];
            let dy_yz = ay.d[y] * az.w[z];
            let dz_yz = ay.w[y] * az.d[z];
            for (var x = ax.first; x < ax.first + ax.count; x++) {
                let point = lattice_point(u32(x + n.x * (y + n.y * z)));
                pos += ax.w[x] * w_yz * point;
                dx += ax.d[x] * w_yz * point;
                dy += ax.w[x] * dy_yz * point;
                dz += ax.w[x] * dz_yz * point;
            }
        }
    }
    let s = p.lattice_inv_size.xyz;
    var out: Deformed;
    out.center = pos;
    out.jacobian = mat3x3<f32>(dx * s.x, dy * s.y, dz * s.z) * p.lattice_rot_inv;
    return out;
}

// WGSL has no built-in matrix inverse. The inverse's rows are cross products
// of the columns, divided by the determinant.
fn inverse3(m: mat3x3<f32>) -> mat3x3<f32> {
    let r0 = cross(m[1], m[2]);
    let r1 = cross(m[2], m[0]);
    let r2 = cross(m[0], m[1]);
    let det = dot(m[0], r0);
    let safe = select(det, 1e-20, abs(det) < 1e-20);
    return transpose(mat3x3<f32>(r0, r1, r2)) * (1.0 / safe);
}

struct Placed {
    center: vec3<f32>,
    cov: mat3x3<f32>,
    // World-to-local for directions (for view-dependent color).
    to_local: mat3x3<f32>,
};

fn upper3(m: mat4x4<f32>) -> mat3x3<f32> {
    return mat3x3<f32>(m[0].xyz, m[1].xyz, m[2].xyz);
}

// Per-splat state word: flags in the low byte, the layer index in the next
// two, and in the high byte which tint marks the splat (0: none).
fn state_flags(word: u32) -> u32 {
    return word & 0xffu;
}

fn state_layer(word: u32) -> u32 {
    return (word >> 8u) & 0xffffu;
}

fn state_tint(word: u32) -> u32 {
    return word >> 24u;
}

// Soft selection (`gw_core::soft`, see there for the math): while a
// transform is previewed, the unselected splats near the selection follow
// it, less the farther they are. Each shader that includes this file
// defines `soft_size()`, the field's cells per axis (zero without one), and
// `soft_level(c)`, the field's value at cell `c`.

// `SoftField::level`: the field at world point `x` (0 at the selection, 1
// from the radius on) and its gradient per world unit, as (value, gradient).
fn soft_level_at(p: Placement, x: vec3<f32>) -> vec4<f32> {
    let n = soft_size();
    // Cell centers are at whole coordinates.
    let g = (x - p.soft_origin.xyz) * p.soft_origin.w - vec3<f32>(0.5);
    let last = vec3<f32>(n - vec3<i32>(1));
    if any(n < vec3<i32>(2)) || any(g < vec3<f32>(0.0)) || any(g > last) {
        return vec4<f32>(1.0, 0.0, 0.0, 0.0);
    }
    let base = min(floor(g), last - vec3<f32>(1.0));
    let t = g - base;
    let b = vec3<i32>(base);
    let c000 = soft_level(b);
    let c100 = soft_level(b + vec3<i32>(1, 0, 0));
    let c010 = soft_level(b + vec3<i32>(0, 1, 0));
    let c110 = soft_level(b + vec3<i32>(1, 1, 0));
    let c001 = soft_level(b + vec3<i32>(0, 0, 1));
    let c101 = soft_level(b + vec3<i32>(1, 0, 1));
    let c011 = soft_level(b + vec3<i32>(0, 1, 1));
    let c111 = soft_level(b + vec3<i32>(1, 1, 1));
    let x00 = mix(c000, c100, t.x);
    let x10 = mix(c010, c110, t.x);
    let x01 = mix(c001, c101, t.x);
    let x11 = mix(c011, c111, t.x);
    let y0 = mix(x00, x10, t.y);
    let y1 = mix(x01, x11, t.y);
    let dx0 = mix(c100 - c000, c110 - c010, t.y);
    let dx1 = mix(c101 - c001, c111 - c011, t.y);
    let gradient = vec3<f32>(mix(dx0, dx1, t.z), mix(x10 - x00, x11 - x01, t.z), y1 - y0);
    return vec4<f32>(mix(y0, y1, t.z), gradient * p.soft_origin.w);
}

// `SoftField::deform`: where the previewed transform takes world point `x`
// with its soft weight there, and the Jacobian.
fn soft_deform(p: Placement, x: vec3<f32>) -> Deformed {
    let level = soft_level_at(p, x);
    let u = clamp(level.x, 0.0, 1.0);
    let w = 1.0 - u * u * (3.0 - 2.0 * u);
    let gradient = level.yzw * (-6.0 * u * (1.0 - u));
    let identity = mat3x3<f32>(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(0.0, 0.0, 1.0));
    var out: Deformed;
    out.center = x;
    out.jacobian = identity;
    if w <= 0.0 {
        return out;
    }
    let v = (p.preview * vec4<f32>(x, 1.0)).xyz - x;
    out.center = x + v * w;
    let outer = mat3x3<f32>(v * gradient.x, v * gradient.y, v * gradient.z);
    out.jacobian = identity + (upper3(p.preview) - identity) * w + outer;
    return out;
}

// Whether a splat with state word `word` moves with the selection by soft
// weights: in the selection's layer, unselected, and not hidden or locked
// (as `SoftField::band`).
fn moves_softly(p: Placement, word: u32) -> bool {
    return p.flags.x != 0u && p.flags.z != 0u && (state_flags(word) & 7u) == 0u
        && state_layer(word) == p.flags.w;
}

// Moves a splat (center and covariance) from its layer's space into the
// world; `word` is its state word (`state_flags`, `state_layer`).
fn place_splat(p: Placement, layer: LayerGpu, word: u32, center: vec3<f32>, cov: mat3x3<f32>) -> Placed {
    let selected = (state_flags(word) & 1u) != 0u;
    var m = layer.model;
    var inv = layer.model_inv;
    if p.flags.x != 0u && selected {
        m = p.preview * m;
        inv = layer.model_inv * p.preview_inv;
    }
    var a = upper3(m);
    var out: Placed;
    out.center = (m * vec4<f32>(center, 1.0)).xyz;
    out.to_local = upper3(inv);
    if moves_softly(p, word) {
        let d = soft_deform(p, out.center);
        out.center = d.center;
        a = d.jacobian * a;
        out.to_local = inverse3(a);
    }
    if p.flags.y != 0u && selected {
        let d = lattice_deform(p, out.center);
        out.center = d.center;
        a = d.jacobian * a;
        out.to_local = inverse3(a);
    }
    out.cov = a * cov * transpose(a);
    return out;
}

// Where a splat's center ends up in the world; `place_splat` without the shape.
fn place_center(p: Placement, layer: LayerGpu, word: u32, center: vec3<f32>) -> vec3<f32> {
    let selected = (state_flags(word) & 1u) != 0u;
    var m = layer.model;
    if p.flags.x != 0u && selected {
        m = p.preview * m;
    }
    let world = (m * vec4<f32>(center, 1.0)).xyz;
    if moves_softly(p, word) {
        return soft_deform(p, world).center;
    }
    if p.flags.y != 0u && selected {
        return lattice_deform(p, world).center;
    }
    return world;
}

// The surface depth image (see `SplatRenderer::prepare`): per pixel, the view
// depth of the nearest splat fragment at least this opaque, so faint
// floaters don't count as a surface.
const SURFACE_ALPHA: f32 = 0.35;
// Stored where no splat is that opaque.
const NO_SURFACE: f32 = 3.0e38;
