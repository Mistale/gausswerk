// Draws a depth map over the target's viewport, whose depth test keeps the
// nearer: the maps of the meshes and of the splats become the one the mesh
// shader samples. For contact shadows' sky directions, and other passes' sun
// and sky maps (`light_maps.rs`).

@group(0) @binding(0) var depth: texture_depth_2d;

struct VsOut {
    @builtin(position) position: vec4<f32>,
    // Of the map, y down.
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> VsOut {
    let uv = vec2<f32>(f32((vi << 1u) & 2u), f32(vi & 2u));
    return VsOut(vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0), uv);
}

// A viewport smaller than the map (contact shadows' tiles) takes one of the
// texels under each of its own, as if the map were drawn that small.
@fragment
fn fs_main(in: VsOut) -> @builtin(frag_depth) f32 {
    let size = vec2<i32>(textureDimensions(depth));
    let texel = vec2<i32>(in.uv * vec2<f32>(size));
    return textureLoad(depth, clamp(texel, vec2<i32>(0), size - 1), 0);
}
