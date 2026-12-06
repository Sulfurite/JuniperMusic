// Colour grading and transitions follow Spicy Lyrics (GamerNation12/spicetify-extensions,
// spicy-lyrics at 8ee3121b: Kawarp options in dynamicBackground.ts and spicy-dynamic-bg.css),
// AGPL-3.0. See assets/third-party/spicy-lyrics/LICENSE.

struct Params {
    // time, transition progress, dynamic (1) or still image (0), output aspect
    frame: vec4<f32>,
    // current and previous image aspects, previous is black (1), unused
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

// CSS saturate(): the filter-effects matrix is a mix with these luma weights.
fn css_saturate(color: vec3<f32>, amount: f32) -> vec3<f32> {
    let luma = dot(color, vec3<f32>(0.213, 0.715, 0.072));
    return clamp(mix(vec3<f32>(luma), color, amount), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn noise(pixel: vec2<f32>) -> f32 {
    return fract(sin(dot(pixel, vec2<f32>(12.9898, 78.233))) * 43758.5453);
}

@fragment
fn fragment(in: Varying) -> @location(0) vec4<f32> {
    let t = params.frame.x;
    let progress = params.frame.y;
    let q = in.uv - 0.5;
    var color: vec3<f32>;
    if (params.frame.z > 0.5) {
        // Kawarp: warped, blurred cover with saturation 1.5, then the page's
        // `filter: saturate(2.5) brightness(0.65)`.
        let perturbation = vec2<f32>(
            cos(q.y * 5.0 + t + sin(q.x * 4.0 + t * 1.3)),
            sin(q.x * 4.0 - t + cos(q.y * 5.0 + t * 0.8))
        );
        let uv = 0.5 + q * 0.76 + 0.17 * perturbation;
        var previous = textureSample(old_photo, linear_sampler, crop(uv, params.aspects.y)).rgb;
        let current = textureSample(photo, linear_sampler, crop(uv, params.aspects.x)).rgb;
        if (params.aspects.z > 0.5) {
            previous = vec3<f32>(0.0);
        }
        let base = mix(previous, current, smoothstep(0.0, 1.0, progress));
        color = css_saturate(css_saturate(base, 1.5), 2.5) * 0.65;
        // Kawarp `dithering: 0.008` against banding.
        color += (noise(in.position.xy) - 0.5) * 0.008;
    } else {
        // `.StaticBackground`: cover-fit, `scale: 1.25`, the new image slides in from the
        // right while the old one leaves to the left, then
        // `filter: brightness(0.55) contrast(1.05) saturate(1.7)`.
        let zoomed = 0.5 + q / 1.25;
        let incoming = textureSample(photo, linear_sampler,
            crop(vec2<f32>(zoomed.x - (1.0 - progress), zoomed.y), params.aspects.x)).rgb;
        let outgoing = textureSample(old_photo, linear_sampler,
            crop(vec2<f32>(zoomed.x + progress, zoomed.y), params.aspects.y)).rgb;
        let base = select(outgoing, incoming, zoomed.x >= 1.0 - progress);
        let graded = clamp((base * 0.55 - 0.5) * 1.05 + 0.5, vec3<f32>(0.0), vec3<f32>(1.0));
        color = css_saturate(graded, 1.7);
    }
    return vec4<f32>(clamp(color, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}
