// Baking relit splats' light into their colors (`light.rs`).
// `project.wgsl`, `tonemap.wgsl` and `splat.wgsl` are prepended: each
// invocation shades one splat as `shade_as` shades a relit layer's, seen
// from the directions of the mesh bake's quadrature rule (`fit.rs`),
// and fits degree-3 spherical harmonics to the display colors as
// `bake.wgsl` does: weighted by how large the splat shows from each
// direction, solved in the splat's own frame and projected at the layer's
// directions, where its SH are.
//
// Relighting lights the side of a splat that's seen, so a flat splat's two
// sides take different light, and SH 3 can't change sharply from one to the
// other: a fit that weighs both alike is off by a few percent on both. Where
// the splat's sky occlusion says which side faces the open sky (the outside
// of a captured surface, the side its cameras saw), the fit weighs the
// other side little (`fit_table_sided`), and gets the outside close.

struct BakeLight {
    // x: first splat, y: how many, z: directions of the rule, w: thickness
    // classes per set of tables in `light_fit`.
    range: vec4<u32>,
    // Bit `i % 32` of word `i / 32`: bake layer `i`'s splats.
    layers: array<vec4<u32>, 2>,
};

@group(1) @binding(2) var<uniform> bake_light: BakeLight;
// The rule's directions (xyz in the splat's frame, z > 0; w the weight for
// the whole sphere), 4 floats each; then two sets of tables, the sides
// weighed alike and the -Z side little, each per thickness class (0 to 1,
// evenly) `fit_table`'s 32 floats per direction.
@group(1) @binding(3) var<storage, read> light_fit: array<f32>;
// Per splat of the range: 16 RGB SH coefficients (coefficient-major), then
// 1 if it was baked, 0 if it's left as it is.
@group(1) @binding(4) var<storage, read_write> light_baked: array<f32>;

const LIGHT_FLOATS: u32 = 49u;
// How far towards a splat's normal its open sky must be for the fit to
// favour that side.
const ONE_SIDED: f32 = 0.15;

// `bake.wgsl`'s `sh_basis`: the SH basis as `eval_sh` evaluates it, at
// unit direction `d` from the eye.
fn light_sh_basis(d: vec3<f32>) -> array<f32, 16> {
    let x = d.x;
    let y = d.y;
    let z = d.z;
    let xx = x * x;
    let yy = y * y;
    let zz = z * z;
    let c1 = 0.4886025119029199;
    return array<f32, 16>(
        0.28209479177387814,
        -c1 * y,
        c1 * z,
        -c1 * x,
        1.0925484305920792 * x * y,
        -1.0925484305920792 * y * z,
        0.31539156525252005 * (2.0 * zz - xx - yy),
        -1.0925484305920792 * x * z,
        0.5462742152960396 * (xx - yy),
        -0.5900435899266435 * y * (3.0 * xx - yy),
        2.890611442640554 * x * y * z,
        -0.4570457994644658 * y * (4.0 * zz - xx - yy),
        0.3731763325901154 * z * (2.0 * zz - 3.0 * xx - 3.0 * yy),
        -0.4570457994644658 * x * (4.0 * zz - xx - yy),
        1.445305721320277 * z * (xx - yy),
        -0.5900435899266435 * x * (xx - 3.0 * yy),
    );
}

fn bakes_layer(layer: u32) -> bool {
    let word = bake_light.layers[layer / 128u][(layer / 32u) % 4u];
    return ((word >> (layer % 32u)) & 1u) != 0u;
}

fn light_direction(k: u32) -> vec4<f32> {
    let i = 4u * k;
    return vec4<f32>(light_fit[i], light_fit[i + 1u], light_fit[i + 2u], light_fit[i + 3u]);
}

// What `shade_as` shows of relit splat `idx` looked at along `dir` (from
// the eye, in layer space) with the light `gain` of the side seen.
fn light_display(idx: u32, layer: LayerGpu, dir: vec3<f32>, gain: vec3<f32>, contact: f32) -> vec3<f32> {
    let seen = srgb_to_linear(clamp(layer.color * eval_sh(idx, dir), vec3<f32>(0.0), vec3<f32>(1.0)));
    return display_color(seen * gain * contact, max(u.occlusion.y, 0.0), u32(u.relight.params.w));
}

@compute @workgroup_size(64)
fn cs_bake_light(@builtin(global_invocation_id) gid: vec3<u32>) {
    if gid.x >= bake_light.range.y {
        return;
    }
    let idx = bake_light.range.x + gid.x;
    let out = gid.x * LIGHT_FLOATS;
    let word = state[idx];
    let flags = state_flags(word);
    let layer_index = min(state_layer(word), MAX_LAYERS - 1u);
    let layer = layers[layer_index];
    if (flags & DELETED) != 0u || !bakes_layer(layer_index) {
        light_baked[out + 48u] = 0.0;
        return;
    }
    let center = centers[idx];
    let b = idx * 6u;
    let cov = mat3x3<f32>(
        covs[b + 0u], covs[b + 1u], covs[b + 2u],
        covs[b + 1u], covs[b + 3u], covs[b + 4u],
        covs[b + 2u], covs[b + 4u], covs[b + 5u],
    );
    let placed = place_splat(u.place, layer, word, center.xyz, cov);

    // The splat's frame in layer space: Z along its thinnest axis, towards
    // the open sky if that's known and clearly on one side.
    let thin = thinnest_axis(cov);
    var z_axis = thin.xyz;
    var one_sided = 0u;
    let sky = sky_open(idx);
    if sky.w >= 0.0 {
        let facing = dot(normalize(transpose(placed.to_local) * z_axis), sky.xyz);
        if abs(facing) > ONE_SIDED {
            one_sided = 1u;
            z_axis *= sign(facing);
        }
    }
    let helper = select(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), abs(z_axis.x) > 0.9);
    let x_axis = normalize(cross(helper, z_axis));
    let frame = mat3x3<f32>(x_axis, cross(z_axis, x_axis), z_axis);
    // The same axis in the world (normals map by the inverse transpose).
    let world_axis = normalize(transpose(placed.to_local) * z_axis);
    // The light of the side seen from +Z (looking along -Z), and from -Z.
    let gain_front = relight_gain(idx, placed.center, placed.cov, -world_axis, layer.crops.z);
    let gain_back = relight_gain(idx, placed.center, placed.cov, world_axis, layer.crops.z);
    var contact = 1.0;
    if u.sky.x > 0.0 {
        let dark = f32((contact_shade[idx / 4u] >> (8u * (idx % 4u))) & 0xffu) / 255.0;
        contact = 1.0 - u.sky.x * dark;
    }

    let directions = bake_light.range.z;
    let classes = bake_light.range.w;
    let thickness_class = min(u32(round((1.0 - thin.w) * f32(classes - 1u))), classes - 1u);
    let table = 4u * directions + (one_sided * classes + thickness_class) * 32u * directions;

    // The fit in the splat's frame.
    var local: array<vec3<f32>, 16>;
    for (var k = 0u; k < directions; k++) {
        let d = light_direction(k);
        // From the splat towards the eye: on the +Z side, then mirrored.
        let front = frame * d.xyz;
        let back = frame * vec3<f32>(d.x, d.y, -d.z);
        // Fit around the base color 0.5 that SH colors are offset by.
        let c = light_display(idx, layer, -front, gain_front, contact) - 0.5;
        let c_back = light_display(idx, layer, -back, gain_back, contact) - 0.5;
        let row = table + 32u * k;
        for (var i = 0u; i < 16u; i++) {
            local[i] += c * light_fit[row + i] + c_back * light_fit[row + 16u + i];
        }
    }
    // Projected at the layer's directions.
    var sum: array<vec3<f32>, 16>;
    for (var k = 0u; k < directions; k++) {
        let d = light_direction(k);
        let d_mirrored = vec3<f32>(d.x, d.y, -d.z);
        let local_y = light_sh_basis(-d.xyz);
        let local_ym = light_sh_basis(-d_mirrored);
        var g = vec3<f32>(0.0);
        var g_mirrored = vec3<f32>(0.0);
        for (var i = 0u; i < 16u; i++) {
            g += local[i] * local_y[i];
            g_mirrored += local[i] * local_ym[i];
        }
        let y = light_sh_basis(-(frame * d.xyz));
        let ym = light_sh_basis(-(frame * d_mirrored));
        for (var i = 0u; i < 16u; i++) {
            sum[i] += d.w * (g * y[i] + g_mirrored * ym[i]);
        }
    }
    for (var i = 0u; i < 16u; i++) {
        light_baked[out + 3u * i] = sum[i].r;
        light_baked[out + 3u * i + 1u] = sum[i].g;
        light_baked[out + 3u * i + 2u] = sum[i].b;
    }
    light_baked[out + 48u] = 1.0;
}
