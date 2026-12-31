// Draws a depth map over the target's, whose depth test keeps the nearer: the
// maps of the meshes and of the splats become the one the mesh shader samples.
// For contact shadows' sky directions, and other passes' sun and sky maps
// (`light_maps.rs`).

@group(0) @binding(0) var depth: texture_depth_2d;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((vi << 1u) & 2u), f32(vi & 2u));
    return vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> @builtin(frag_depth) f32 {
    return textureLoad(depth, vec2<i32>(position.xy), 0);
}
