struct Params {
    frame: vec4<f32>,
    aspects: vec4<f32>,
}

@group(0) @binding(0) var photo: texture_2d<f32>;
@group(0) @binding(1) var old_photo: texture_2d<f32>;
@group(0) @binding(2) var linear_sampler: sampler;
@group(0) @binding(3) var<uniform> params: Params;

struct Varying {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vertex(@builtin(vertex_index) index: u32) -> Varying {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return Varying(vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0), uv);
}

fn crop(uv: vec2<f32>, aspect: f32) -> vec2<f32> {
    let ratio = params.frame.w / aspect;
    return (uv - 0.5) * vec2<f32>(min(1.0, ratio), min(1.0, 1.0 / ratio)) + 0.5;
}

@fragment
fn fragment(in: Varying) -> @location(0) vec4<f32> {
    let t = params.frame.x;
    let q = in.uv - 0.5;
    let perturbation = vec2<f32>(
        cos(q.y * 5.0 + t + sin(q.x * 4.0 + t * 1.3)),
        sin(q.x * 4.0 - t + cos(q.y * 5.0 + t * 0.8))
    );
    let uv = 0.5 + q * (1.0 - 0.24 * params.frame.z) + 0.17 * perturbation * params.frame.z;
    let previous = textureSample(old_photo, linear_sampler, crop(uv, params.aspects.y)).rgb;
    let current = textureSample(photo, linear_sampler, crop(uv, params.aspects.x)).rgb;
    let base = mix(previous, current, smoothstep(0.0, 1.0, params.frame.y));
    let luma = dot(base, vec3<f32>(0.2126, 0.7152, 0.0722));
    let saturated = clamp(mix(vec3<f32>(luma), base, 1.5), vec3<f32>(0.0), vec3<f32>(1.0));
    let shade = 0.31 - 0.17 * dot(q, q);
    return vec4<f32>(saturated * shade + vec3<f32>(0.018, 0.020, 0.028), 1.0);
}
