// Meshes with glTF metallic-roughness materials, lit by the environment
// (split-sum image-based lighting) and an optional sun with a shadow map.
// Output is linear HDR radiance; tone mapping happens when compositing.
// `frame.wgsl`, `material.wgsl` and `pbr.wgsl` are prepended to this file.

struct Draw {
    model: mat4x4<f32>,
    // Inverse transpose of the model matrix's 3×3 part.
    normal: mat3x3<f32>,
    // Color adjustment of the layer and node (linear RGB).
    color: mat3x3<f32>,
    // x: opacity, y: 1 to receive contact shadows.
    params: vec4<f32>,
};

@group(2) @binding(0) var<uniform> draw: Draw;

struct VsIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv0: vec2<f32>,
    @location(3) uv1: vec2<f32>,
    @location(4) color: vec4<f32>,
    // w: bitangent sign, or 0 if the mesh has no tangents.
    @location(5) tangent: vec4<f32>,
};

struct VsOut {
    // The same in every pipeline, as the depth may be drawn before the color.
    @invariant @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv0: vec2<f32>,
    @location(3) uv1: vec2<f32>,
    @location(4) color: vec4<f32>,
    @location(5) tangent: vec4<f32>,
};

@vertex
fn vs_main(in: VsIn) -> VsOut {
    var out: VsOut;
    let world = draw.model * vec4<f32>(in.position, 1.0);
    out.clip = frame.view_proj * world;
    out.world = world.xyz;
    out.normal = draw.normal * in.normal;
    let model3 = mat3x3<f32>(draw.model[0].xyz, draw.model[1].xyz, draw.model[2].xyz);
    // A mirroring model turns the tangent frame's handedness over, and the
    // bitangent's sign (cross(n, t) · w in surface_cut) with it.
    let handedness = select(1.0, -1.0, determinant(model3) < 0.0);
    out.tangent = vec4<f32>(model3 * in.tangent.xyz, in.tangent.w * handedness);
    out.uv0 = in.uv0;
    out.uv1 = in.uv1;
    out.color = in.color;
    return out;
}

struct Shaded {
    color: vec3<f32>,
    alpha: f32,
};

// A fragment's surface as the mesh pass sees it, before the light: passes
// of other crates (`scene/shading.rs`) light it their own way.
struct Surfaced {
    s: Surface,
    alpha: f32,
    // The interpolated normal, on the side seen for double-sided back faces.
    geometric: vec3<f32>,
};

fn surface(in: VsOut, front: bool) -> Surfaced {
    return surface_cut(in, front, true);
}

// `surface`, cutting out what an alpha-masked material masks if `cut`.
// Opaque materials are drawn with `cut` false (`fs_opaque`): GPUs test the
// depth of a shader that may discard only after it runs, so hidden fragments
// of every mesh it draws would be shaded (a sky lookup per contact shadow
// direction).
fn surface_cut(in: VsOut, front: bool, cut: bool) -> Surfaced {
    // Sample everything up front, in uniform control flow (missing textures
    // are bound as 1×1 defaults).
    let base_tex = textureSample(base_color_tex, base_color_sampler, texture_uv(0u, in.uv0, in.uv1));
    let mr_tex = textureSample(
        metallic_roughness_tex,
        metallic_roughness_sampler,
        texture_uv(1u, in.uv0, in.uv1),
    );
    let normal_uv = texture_uv(2u, in.uv0, in.uv1);
    let normal_sample = textureSample(normal_tex, normal_sampler, normal_uv).xyz;
    let occlusion_tex_value = textureSample(occlusion_tex, occlusion_sampler, texture_uv(3u, in.uv0, in.uv1));
    let emissive_value = textureSample(emissive_tex, emissive_sampler, texture_uv(4u, in.uv0, in.uv1)).rgb;
    // Screen-space derivatives for a tangent frame when the mesh has none.
    let dp_dx = dpdx(in.world);
    let dp_dy = dpdy(in.world);
    let duv_dx = dpdx(normal_uv);
    let duv_dy = dpdy(normal_uv);

    var base = material_base_color(in.color, base_tex);
    base = vec4<f32>(draw.color * base.rgb, base.a * draw.params.x);
    let mode = u32(material.alpha.x);
    var alpha = base.a;
    if mode == 1u {
        if cut && alpha < material.alpha.y {
            discard;
        }
        alpha = draw.params.x;
    } else if mode == 0u {
        alpha = draw.params.x;
    }

    let double_sided = material.alpha.z != 0.0;
    let flip = select(1.0, -1.0, double_sided && !front);
    let geometric_n = normalize(in.normal) * flip;
    var n = geometric_n;
    if has_texture(2u) {
        var t: vec3<f32>;
        var b: vec3<f32>;
        if in.tangent.w != 0.0 {
            t = normalize(in.tangent.xyz - n * dot(n, in.tangent.xyz));
            b = cross(n, t) * in.tangent.w;
        } else {
            // As glTF's sample viewer does: T along increasing u.
            let det = duv_dx.x * duv_dy.y - duv_dy.x * duv_dx.y;
            let t_raw = (duv_dy.y * dp_dx - duv_dx.y * dp_dy) * sign(det);
            t = normalize(t_raw - n * dot(n, t_raw));
            b = cross(n, t);
        }
        n = material_normal(normal_sample, t, b, n);
    }

    let mr = material_metallic_roughness(mr_tex);
    var s: Surface;
    s.world = in.world;
    s.sun_visibility = sun_visibility(in.world, geometric_n);
    s.normal = n;
    s.base_color = base.rgb;
    s.metallic = mr.x;
    s.roughness = mr.y;
    s.occlusion = material_occlusion(occlusion_tex_value);
    s.sky = vec4<f32>(n, 1.0);
    if draw.params.y != 0.0 {
        // Each pixel of a quad takes a set of the sky's directions.
        let pixel = vec2<u32>(in.clip.xy) & vec2<u32>(1u);
        let subset = (pixel.x + 2u * pixel.y) % max(u32(sky.params.w), 1u);
        let blocked = quad_average(sky_blocked(in.world, geometric_n, subset), pixel);
        s.sky = sky_past(blocked, geometric_n, n);
    }
    s.emissive = draw.color * material.emissive.rgb * emissive_value;
    s.unlit = material.emissive.w != 0.0 || frame.forward.w != 0.0;
    return Surfaced(s, alpha, geometric_n);
}

// The mean of `v` over the quad of 2 × 2 pixels that the GPU shades together,
// from `pixel`, which of them this is: fine derivatives are the differences
// to the neighbours in it.
fn quad_average(v: vec4<f32>, pixel: vec2<u32>) -> vec4<f32> {
    let middle = select(vec2<f32>(-0.5), vec2<f32>(0.5), pixel == vec2<u32>(0u));
    let row = v + middle.x * dpdxFine(v);
    return row + middle.y * dpdyFine(row);
}

fn shade(in: VsOut, front: bool) -> Shaded {
    return shade_cut(in, front, true);
}

fn shade_cut(in: VsOut, front: bool, cut: bool) -> Shaded {
    let f = surface_cut(in, front, cut);
    var v: vec3<f32>;
    if frame.eye.w != 0.0 {
        v = -frame.forward.xyz;
    } else {
        v = normalize(frame.eye.xyz - in.world);
    }
    return Shaded(light(f.s, v), f.alpha);
}

// Outside a Range selection's depths (`frame.range`): flat gray, cool in
// front of it and warm beyond it, like the splats there (their grays in
// linear RGB). Under the selection's highlight, which stays.
const NEAR_GRAY = vec3<f32>(0.70, 0.89, 1.36);
const FAR_GRAY = vec3<f32>(1.23, 0.89, 0.61);

fn ranged(rgb: vec3<f32>, world: vec3<f32>) -> vec3<f32> {
    let depth = dot(world - frame.eye.xyz, frame.forward.xyz);
    if frame.range.z == 0.0 || (depth >= frame.range.x && depth <= frame.range.y) {
        return rgb;
    }
    let gray = 0.05 + 0.6 * dot(rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
    return gray * select(FAR_GRAY, NEAR_GRAY, depth < frame.range.x);
}

// Opaque materials (see `surface_cut`).
@fragment
fn fs_opaque(in: VsOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let s = shade_cut(in, front, false);
    return vec4<f32>(ranged(s.color, in.world), 1.0);
}

// Alpha-masked ones, drawn after the opaque ones.
@fragment
fn fs_masked(in: VsOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let s = shade(in, front);
    return vec4<f32>(ranged(s.color, in.world), 1.0);
}

// Premultiplied alpha, for blending.
@fragment
fn fs_blend(in: VsOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let s = shade(in, front);
    return vec4<f32>(ranged(s.color, in.world) * s.alpha, s.alpha);
}

// See-through surfaces' depth, written after their colors (no color: the
// pipeline masks it out), as the nearest depth the splats in front of them
// are drawn from.
@fragment
fn fs_depth_only() -> @location(0) vec4<f32> {
    return vec4<f32>(0.0);
}

// How much of the selection's color covers a selected face, as selected
// splats are tinted.
const FACE_SELECTION_COVER = 0.6;

// Selected faces, drawn again over themselves (premultiplied alpha).
fn highlight_color() -> vec4<f32> {
    return vec4<f32>(frame.selection_color.rgb * FACE_SELECTION_COVER, FACE_SELECTION_COVER);
}

@fragment
fn fs_highlight(in: VsOut) -> @location(0) vec4<f32> {
    return highlight_color();
}

// Tinted faces, covered as selected ones are: blending multiplies this by the
// tint's color, the blend constant.
@fragment
fn fs_tint(in: VsOut) -> @location(0) vec4<f32> {
    return vec4<f32>(FACE_SELECTION_COVER);
}

// Locked faces, drawn again over themselves gray and darker, like locked
// splats (their `LOCKED_DIM`, 0.6 in sRGB, in linear light).
const FACE_LOCKED_DIM = 0.325;

fn locked_color(in: VsOut, front: bool) -> vec4<f32> {
    let s = shade(in, front);
    let luma = dot(ranged(s.color, in.world), vec3<f32>(0.2126, 0.7152, 0.0722));
    return vec4<f32>(vec3<f32>(luma * FACE_LOCKED_DIM * s.alpha), s.alpha);
}

@fragment
fn fs_locked(in: VsOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    return locked_color(in, front);
}
