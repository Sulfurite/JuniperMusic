@group(0) @binding(0) var frame: texture_2d<f32>;
@group(0) @binding(1) var frame_sampler: sampler;
@group(0) @binding(2) var<uniform> output_dimensions: vec2<f32>;

@vertex
fn vertex(@builtin(vertex_index) vertex_id: u32) -> @builtin(position) vec4<f32> {
    let positions = array(vec2(-1.0, -1.0), vec2(3.0, -1.0), vec2(-1.0, 3.0));
    return vec4(positions[vertex_id], 0.0, 1.0);
}

@fragment
fn fragment(@builtin(position) pixel: vec4<f32>) -> @location(0) vec4<f32> {
    let input_dimensions = vec2<f32>(textureDimensions(frame));
    let source_aspect = input_dimensions.x / input_dimensions.y;
    let canvas_aspect = output_dimensions.x / output_dimensions.y;
    let crop = min(vec2(canvas_aspect / source_aspect, source_aspect / canvas_aspect), vec2(1.0));
    let uv = (pixel.xy / output_dimensions - vec2(0.5)) * crop + vec2(0.5);
    // Media Foundation RGB32 leaves the fourth byte undefined.
    return vec4(textureSample(frame, frame_sampler, uv).rgb, 1.0);
}
