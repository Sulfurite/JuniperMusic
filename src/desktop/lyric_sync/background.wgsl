// Colour grading and transitions follow Spicy Lyrics (GamerNation12/spicetify-extensions,
// spicy-lyrics at 8ee3121b: Kawarp options in dynamicBackground.ts and spicy-dynamic-bg.css),
// AGPL-3.0. See assets/third-party/spicy-lyrics/LICENSE.

struct Params {
    // time, transition progress, dynamic (1) or still image (0), output aspect
    frame: vec4<f32>,
    // current and previous image aspects, previous is black (1), film grain strength
    aspects: vec4<f32>,
    // poster opacity (0 without one), poster aspect, widest share of the window, unused
    poster: vec4<f32>,
}

@group(0) @binding(0) var photo: texture_2d<f32>;
@group(0) @binding(1) var old_photo: texture_2d<f32>;
@group(0) @binding(2) var linear_sampler: sampler;
@group(0) @binding(3) var<uniform> params: Params;
@group(0) @binding(4) var poster: texture_2d<f32>;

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

// PCG hash of an integer pixel: an even, pattern-free value in [0, 1) on every GPU.
fn hash(pixel: vec2<f32>) -> f32 {
    var v = u32(pixel.x) * 1973u + u32(pixel.y) * 9277u + 26699u;
    v = v * 747796405u + 2891336453u;
    v = ((v >> ((v >> 28u) + 4u)) ^ v) * 277803737u;
    return f32((v >> 22u) ^ v) / 4294967295.0;
}

// Film grain: still noise, stronger in the mid-tones as on film, so it adds no motion
// and no cost to an unchanged frame.
fn grain(color: vec3<f32>, pixel: vec2<f32>, strength: f32) -> vec3<f32> {
    let luma = dot(color, vec3<f32>(0.2126, 0.7152, 0.0722));
    let weight = 0.35 + 0.65 * (1.0 - abs(luma * 2.0 - 1.0));
    return color + (hash(pixel) - 0.5) * strength * weight;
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
    // The poster: the sharp artwork over the left of the window, full height, dissolving into
    // the background towards its right edge (Blitz has no mask-image, so it is drawn here).
    if (params.poster.x > 0.0) {
        let stage = params.frame.w;
        let image = params.poster.y;
        let box = min(image / stage, params.poster.z);
        let box_aspect = box * stage;
        var p = vec2<f32>(in.uv.x / box, in.uv.y);
        if (image > box_aspect) {
            p.x = 0.5 + (p.x - 0.5) * box_aspect / image;
        } else {
            p.y = 0.5 + (p.y - 0.5) * image / box_aspect;
        }
        let sharp = textureSampleLevel(poster, linear_sampler, p, 0.0).rgb;
        let edge = 1.0 - smoothstep(box * 0.38, box, in.uv.x);
        color = mix(color, sharp, edge * edge * params.poster.x);
    }
    if (params.aspects.w > 0.0) {
        color = grain(color, in.position.xy, params.aspects.w);
    }
    // Evaluate the final moving pixel after blur, crossfade, poster and
    // grain. Limit only the bright parts under words. The continuous curve
    // and existing cover fade avoid switching between text colours.
    color = clamp(color, vec3<f32>(0.0), vec3<f32>(1.0));
    let words = smoothstep(params.poster.w - 0.08, params.poster.w, in.uv.x);
    let light = dot(color * color, vec3<f32>(0.2126, 0.7152, 0.0722));
    let shade = sqrt(0.155 / max(0.155, light));
    return vec4<f32>(color * mix(1.0, shade, words), 1.0);
}
