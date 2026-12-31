// Lighting a surface point with the glTF metallic-roughness BRDF: the
// environment (split-sum image-based lighting) and an optional sun with a
// shadow map, both blocked by what's around (`sky_occlusion`). Output is
// linear HDR radiance. Shared by the mesh shader and other crates' passes;
// prepended after `frame.wgsl`.

// Everything lighting needs to know about a surface point.
struct Surface {
    world: vec3<f32>,
    // Fraction of sunlight reaching the point (`sun_visibility`); it
    // doesn't depend on the view, so it's found once per point.
    sun_visibility: f32,
    // Unit normal for shading (normal-mapped).
    normal: vec3<f32>,
    // Linear RGB, with the layer's color adjustment applied.
    base_color: vec3<f32>,
    metallic: f32,
    roughness: f32,
    // The material's ambient occlusion (its texture).
    occlusion: f32,
    // The environment's light past what blocks the sky (`sky_occlusion`):
    // xyz is the normal to light diffuse surfaces with, bent towards the open
    // sky, w the share of the light that gets through. (`normal`, 1) when
    // nothing is in the way.
    sky: vec4<f32>,
    // Linear RGB.
    emissive: vec3<f32>,
    // Shown as base color + emissive, without lighting.
    unlit: bool,
};

// GGX normal distribution; `a` is the squared roughness.
fn d_ggx(n_dot_h: f32, a: f32) -> f32 {
    let a2 = a * a;
    let f = n_dot_h * n_dot_h * (a2 - 1.0) + 1.0;
    return a2 / (PI * f * f);
}

// Height-correlated Smith visibility (includes the 1 / (4 N·L N·V) term).
fn v_smith(n_dot_v: f32, n_dot_l: f32, a: f32) -> f32 {
    let a2 = a * a;
    let gv = n_dot_l * sqrt(n_dot_v * n_dot_v * (1.0 - a2) + a2);
    let gl = n_dot_v * sqrt(n_dot_l * n_dot_l * (1.0 - a2) + a2);
    return 0.5 / max(gv + gl, 1e-5);
}

fn f_schlick(f0: vec3<f32>, v_dot_h: f32) -> vec3<f32> {
    return f0 + (1.0 - f0) * pow(1.0 - v_dot_h, 5.0);
}

// The split-sum environment BRDF, approximated analytically (Karis 2014).
fn env_brdf(f0: vec3<f32>, roughness: f32, n_dot_v: f32) -> vec3<f32> {
    let c0 = vec4<f32>(-1.0, -0.0275, -0.572, 0.022);
    let c1 = vec4<f32>(1.0, 0.0425, 1.04, -0.04);
    let r = roughness * c0 + c1;
    let a004 = min(r.x * r.x, exp2(-9.28 * n_dot_v)) * r.x + r.y;
    let ab = vec2<f32>(-1.04, 1.04) * a004 + r.zw;
    return f0 * ab.x + ab.y;
}

// Fraction of sunlight reaching `world` (0 = in shadow).
fn sun_visibility(world: vec3<f32>, n: vec3<f32>) -> f32 {
    if frame.sun_color.w == 0.0 {
        return 1.0;
    }
    // Offsetting along the normal keeps surfaces from shadowing themselves.
    let p = frame.shadow_matrix * vec4<f32>(world + n * frame.shadow.x * 1.5, 1.0);
    let uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
    if any(uv < vec2<f32>(0.0)) || any(uv > vec2<f32>(1.0)) || p.z > 1.0 {
        return 1.0;
    }
    // A 3 × 3 grid of filtered comparisons a texel apart: a tent four
    // texels across, so an edge fades over a few texels instead of
    // stepping along the map's texels. (The map is the meshes' own, or
    // the one of splats and meshes, `sun.rs`: its size is the texture's.)
    let texel = 1.0 / vec2<f32>(textureDimensions(shadow_map));
    var lit = 0.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let at = uv + vec2<f32>(f32(x), f32(y)) * texel;
            lit += textureSampleCompareLevel(shadow_map, shadow_sampler, at, p.z);
        }
    }
    return lit / 9.0;
}

// The cluster of casters nearest to `world`, for its size. As in
// `contact_shadows.wgsl`.
fn nearest_cluster(world: vec3<f32>) -> u32 {
    var nearest = 0u;
    var least = 1e30;
    for (var i = 0u; i < u32(sky.params.z); i++) {
        let lo = sky.cluster_lo[i];
        let outside = max(max(lo.xyz - world, world - sky.cluster_hi[i].xyz), vec3<f32>(0.0));
        let distance = length(outside) / lo.w;
        if distance < least {
            least = distance;
            nearest = i;
        }
    }
    return nearest;
}

// How the sky's light reaches `world` past the meshes and splats around it
// (contact shadows, or another pass's own maps), for a surface facing `n`: xyz is
// the bent normal, where the open sky is centered as diffuse lighting sees
// it, and w the share of the cosine-weighted light that gets through; (n, 1)
// where nothing is in the way. Light from below the horizon counts as
// unblocked: the environment's lower half stands in for light bounced off
// the ground.
fn sky_visibility(world: vec3<f32>, n: vec3<f32>) -> vec4<f32> {
    let count = u32(sky.params.x);
    if count == 0u || sky.params.y == 0.0 {
        return vec4<f32>(n, 1.0);
    }
    var total = 0.0;
    var blocked = 0.0;
    var blocked_dir = vec3<f32>(0.0);
    let first = nearest_cluster(world) * count;
    for (var k = first; k < first + count; k++) {
        let d = sky.dirs[k].xyz;
        let texel = sky.dirs[k].w;
        let w = dot(n, d);
        if w <= 0.0 {
            continue;
        }
        // Offsetting along the normal and towards the sky keeps surfaces
        // from shadowing themselves.
        let p = sky.matrices[k] * vec4<f32>(world + (n + d) * texel * 1.5, 1.0);
        let uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
        var v = 1.0;
        if all(uv >= vec2<f32>(0.0)) && all(uv <= vec2<f32>(1.0)) && p.z >= 0.0 && p.z <= 1.0 {
            v = textureSampleCompareLevel(sky_maps, shadow_sampler, uv, k, p.z);
        }
        total += w;
        blocked += w * (1.0 - v);
        blocked_dir += w * (1.0 - v) * d;
    }
    if total <= 0.0 {
        return vec4<f32>(n, 1.0);
    }
    // Of the cosine-weighted light a surface gets, (1 + n·up) / 2 comes
    // from above the horizon, which the directions share evenly.
    let share = 0.5 * (1.0 + dot(n, sky.up.xyz)) / total;
    let visible = 1.0 - share * blocked;
    // The cosine-weighted mean direction of the whole hemisphere is n (the
    // integral of cos θ · ω over it is 2π/3 · n), less what the blocked
    // directions take away (each stands for π · share of it).
    var bent = 2.0 / 3.0 * n - share * blocked_dir;
    if dot(bent, bent) < 1e-8 {
        bent = n;
    }
    let strength = sky.params.y;
    return vec4<f32>(normalize(mix(n, normalize(bent), strength)), mix(1.0, visible, strength));
}

// `sky_visibility` for a surface with geometric normal `geometric` that is
// shaded with `shading` (normal-mapped): the bend carries over to the
// shading normal, so normal maps still show where the sky is blocked.
fn sky_occlusion(world: vec3<f32>, geometric: vec3<f32>, shading: vec3<f32>) -> vec4<f32> {
    let sky = sky_visibility(world, geometric);
    var n = shading + sky.xyz - geometric;
    if dot(n, n) < 1e-8 {
        n = sky.xyz;
    }
    return vec4<f32>(normalize(n), sky.w);
}

// How much of the environment's reflection gets through where `visibility`
// of its diffuse light does (Lagarde & de Rousiers 2014): rough surfaces lose
// as much, smooth ones seen head-on less.
fn specular_occlusion(n_dot_v: f32, visibility: f32, roughness: f32) -> f32 {
    let e = exp2(-16.0 * roughness - 1.0);
    return clamp(pow(n_dot_v + visibility, e) - 1.0 + visibility, 0.0, 1.0);
}

// Radiance leaving surface point `s` towards unit direction `v` (from the
// surface to the eye).
fn light(s: Surface, v: vec3<f32>) -> vec3<f32> {
    if s.unlit {
        return s.base_color + s.emissive;
    }
    let n = s.normal;
    let a = s.roughness * s.roughness;
    let n_dot_v = max(dot(n, v), 1e-4);
    let f0 = mix(vec3<f32>(0.04), s.base_color, s.metallic);
    let diffuse_color = s.base_color * (1.0 - s.metallic);

    // Image-based lighting.
    let r = reflect(-v, n);
    let specular_env = env_specular_radiance(r, s.roughness) * env_brdf(f0, s.roughness, n_dot_v)
        * specular_occlusion(n_dot_v, s.sky.w, s.roughness);
    let diffuse_env = diffuse_color * env_irradiance(s.sky.xyz) * s.sky.w;
    var color = (diffuse_env + specular_env) * s.occlusion * frame.env.x;

    // The sun.
    if frame.sun_dir.w != 0.0 {
        let l = frame.sun_dir.xyz;
        let n_dot_l = dot(n, l);
        if n_dot_l > 0.0 {
            let h = normalize(l + v);
            let n_dot_h = max(dot(n, h), 0.0);
            let v_dot_h = max(dot(v, h), 0.0);
            let f = f_schlick(f0, v_dot_h);
            let specular = f * d_ggx(n_dot_h, a) * v_smith(n_dot_v, n_dot_l, a);
            let diffuse = (1.0 - f) * diffuse_color / PI;
            color += (diffuse + specular) * frame.sun_color.rgb * n_dot_l * s.sun_visibility;
        }
    }
    return color + s.emissive;
}
