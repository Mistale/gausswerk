// Per-frame scene data: camera, environment lighting, the sun and its
// shadow map, the sky maps. Prepended to the shaders that draw the
// background or shade mesh surfaces.

struct Frame {
    // World to clip space, with reversed depth (near = 1, far = 0).
    view_proj: mat4x4<f32>,
    inv_view_proj: mat4x4<f32>,
    // World to the sun's shadow map: xy in NDC, z the depth (0–1).
    shadow_matrix: mat4x4<f32>,
    // World direction to environment-map direction (Y up).
    env_rotation: mat3x3<f32>,
    // xyz: camera position; w: 1 for an orthographic view.
    eye: vec4<f32>,
    // xyz: the direction the camera looks; w: 1 to draw every material unlit.
    forward: vec4<f32>,
    // xyz: unit direction towards the sun; w: 1 if there is a sun.
    sun_dir: vec4<f32>,
    // rgb: sun color × intensity; w: 1 to cast shadows.
    sun_color: vec4<f32>,
    // x: environment intensity, y: prefiltered mip levels, z: background
    // blur (0–1), w: background (0 = solid color, 1 = environment).
    env: vec4<f32>,
    // x: shadow-map texel size in world units.
    shadow: vec4<f32>,
    // A Range selection's view depths to show: x = near, y = far, z = 1 if on.
    range: vec4<f32>,
    // rgb: the color selected faces are covered with (linear).
    selection_color: vec4<f32>,
    // Irradiance / π as degree-2 spherical harmonics (rgb per coefficient),
    // in environment-map directions.
    sh: array<vec4<f32>, 9>,
};

@group(0) @binding(0) var<uniform> frame: Frame;
// The environment map (equirectangular, with mips).
@group(0) @binding(1) var env_source: texture_2d<f32>;
// The environment prefiltered for GGX: mip k holds roughness k / (levels - 1).
@group(0) @binding(2) var env_specular: texture_2d<f32>;
@group(0) @binding(3) var env_sampler: sampler;
@group(0) @binding(4) var shadow_map: texture_depth_2d;
@group(0) @binding(5) var shadow_sampler: sampler_comparison;

// Contact shadows (`scene/contact_shadows.rs`) or another pass's sky maps
// (`scene/light_maps.rs`): depth maps of what blocks the sky, seen from sky
// directions, for each cluster of casters that stand together.
struct SkyView {
    // The rows of the matrix that takes the world to the map's NDC (xy).
    x: vec4<f32>,
    y: vec4<f32>,
    // xyz: unit direction towards the sky; w: how far that way the map begins.
    dir: vec4<f32>,
};

struct Sky {
    // A cluster's views after the other's, and a set of directions after the
    // other.
    views: array<SkyView, 1024>,
    // x: directions of each cluster in a set (0 = off), y: strength (0–1), z:
    // clusters, w: sets there are maps of.
    params: vec4<f32>,
    // xyz: the scene's up axis; w: rows of tiles in a map: a direction's map in
    // each set are tiles of one.
    up: vec4<f32>,
    // The box around each cluster's casters; `lo.w`: its size, `hi.w`: the
    // depth range of its maps.
    cluster_lo: array<vec4<f32>, 4>,
    cluster_hi: array<vec4<f32>, 4>,
};

// Not a uniform: neighboring pixels read different sets' views, which took
// twice as long from one.
@group(0) @binding(6) var<storage, read> sky: Sky;
@group(0) @binding(7) var sky_maps: texture_depth_2d_array;

const PI: f32 = 3.14159265358979;

// Equirectangular texture coordinates of an environment direction: the
// image center looks down -Z, the top row straight up.
fn equirect_uv(d: vec3<f32>) -> vec2<f32> {
    return vec2<f32>(0.5 + atan2(d.x, -d.z) / (2.0 * PI), acos(clamp(d.y, -1.0, 1.0)) / PI);
}

fn env_dir(world: vec3<f32>) -> vec3<f32> {
    return normalize(frame.env_rotation * world);
}

// Prefiltered environment radiance around world direction `dir`.
fn env_specular_radiance(dir: vec3<f32>, roughness: f32) -> vec3<f32> {
    let lod = roughness * (frame.env.y - 1.0);
    return textureSampleLevel(env_specular, env_sampler, equirect_uv(env_dir(dir)), lod).rgb;
}

// Irradiance / π arriving at a surface facing world direction `n`.
fn env_irradiance(n: vec3<f32>) -> vec3<f32> {
    let d = env_dir(n);
    let sh = frame.sh;
    let e = sh[0].rgb * 0.282095
        + sh[1].rgb * (0.488603 * d.y)
        + sh[2].rgb * (0.488603 * d.z)
        + sh[3].rgb * (0.488603 * d.x)
        + sh[4].rgb * (1.092548 * d.x * d.y)
        + sh[5].rgb * (1.092548 * d.y * d.z)
        + sh[6].rgb * (0.315392 * (3.0 * d.z * d.z - 1.0))
        + sh[7].rgb * (1.092548 * d.x * d.z)
        + sh[8].rgb * (0.546274 * (d.x * d.x - d.y * d.y));
    return max(e, vec3<f32>(0.0));
}

// A vertex of a triangle covering the whole viewport (vertices 0–2), with
// its texture coordinate (0–1, y down).
struct Fullscreen {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

fn fullscreen_vertex(vi: u32, depth: f32) -> Fullscreen {
    let uv = vec2<f32>(f32((vi << 1u) & 2u), f32(vi & 2u));
    var out: Fullscreen;
    out.position = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, depth, 1.0);
    out.uv = uv;
    return out;
}
