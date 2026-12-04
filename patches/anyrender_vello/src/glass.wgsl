struct Uniforms {
    rect: vec4f,
    radii: vec4f,
    bounds: vec4f,
    step: vec4f,
    color: vec4f,
    lens: vec4f,
}

@group(0) @binding(0) var<uniform> u: Uniforms;
@group(0) @binding(1) var source: texture_2d<f32>;
@group(0) @binding(2) var bilinear: sampler;

@vertex
fn fullscreen(@builtin(vertex_index) index: u32) -> @builtin(position) vec4f {
    let corner = vec2f(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4f(corner * 2.0 - 1.0, 0.0, 1.0);
}

fn fetch(pixel: vec2f) -> vec4f {
    let inside = clamp(pixel, u.bounds.xy, u.bounds.zw);
    return textureSampleLevel(source, bilinear, inside / vec2f(textureDimensions(source)), 0.0);
}

// Halves the image. Four taps keep bright points from flickering as the page scrolls.
@fragment
fn down(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let center = position.xy * 2.0;
    let sum = fetch(center + vec2f(-1.0, -1.0)) + fetch(center + vec2f(1.0, -1.0))
        + fetch(center + vec2f(-1.0, 1.0)) + fetch(center + vec2f(1.0, 1.0));
    return sum * 0.25;
}

@fragment
fn blur(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let deviation = u.step.z;
    let radius = min(i32(ceil(deviation * 2.5)), 16);
    var sum = fetch(position.xy);
    var weights = 1.0;
    // Each tap takes two neighbours through the linear sampler.
    for (var i = 1; i <= radius; i += 2) {
        let a = f32(i);
        let b = a + 1.0;
        let wa = exp(-a * a / (2.0 * deviation * deviation));
        let wb = exp(-b * b / (2.0 * deviation * deviation));
        let weight = wa + wb;
        let offset = u.step.xy * (a + wb / max(weight, 1e-6));
        sum += (fetch(position.xy + offset) + fetch(position.xy - offset)) * weight;
        weights += weight * 2.0;
    }
    return sum / weights;
}

fn rounded(point: vec2f, half_size: vec2f) -> f32 {
    let right = point.x > 0.0;
    let bottom = point.y > 0.0;
    let radius = min(
        select(select(u.radii.x, u.radii.y, right), select(u.radii.w, u.radii.z, right), bottom),
        min(half_size.x, half_size.y),
    );
    let q = abs(point) - half_size + radius;
    return length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - radius;
}

// Snell's law through a convex bevel, as in the Liquid Glass song pill (MIT, SOURCES.md): how far
// a ray at `t` across the bevel (0 inside, 1 at the edge) is bent, relative to the steepest one.
fn refraction(t: f32) -> f32 {
    let power = 2.35;
    let x = min(t, 0.992);
    let height = pow(max(1.0 - pow(x, power), 1e-5), 1.0 / power);
    let slope = pow(x, power - 1.0) / pow(max(1.0 - pow(x, power), 1e-5), 1.0 - 1.0 / power);
    let incident = atan(slope);
    let refracted = asin(min(0.999, sin(incident) / 1.52));
    return (height + 0.46) * tan(incident - refracted) / 0.606;
}

@fragment
fn glass(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let half_size = u.rect.zw * 0.5;
    let point = position.xy - u.rect.xy - half_size;
    let distance = rounded(point, half_size);
    let coverage = clamp(0.5 - distance, 0.0, 1.0);

    let lens = u.lens.y;
    var offset = vec2f(0.0);
    var rim = 0.0;
    if (lens > 0.0) {
        var normal = vec2f(
            rounded(point + vec2f(0.5, 0.0), half_size) - rounded(point - vec2f(0.5, 0.0), half_size),
            rounded(point + vec2f(0.0, 0.5), half_size) - rounded(point - vec2f(0.0, 0.5), half_size),
        );
        normal = normal / max(length(normal), 1e-4);
        // A convex rim: the closer to the edge, the further inside the backdrop is taken from.
        let edge = clamp(1.0 + distance / lens, 0.0, 1.0);
        offset = -normal * min(refraction(edge), 1.0) * lens * 1.35;
        // Light falls from the top left and leaves at the bottom right.
        let light = dot(normal, normalize(vec2f(-0.55, -0.85)));
        let line = smoothstep(-1.9, -0.6, distance) * (0.10 + 0.34 * pow(abs(light), 2.2));
        let glow = edge * edge * edge * 0.05 * (0.5 + 0.5 * light);
        rim = line + glow;
    }

    var color = fetch((position.xy + offset) * u.lens.x).rgb;
    let luminance = dot(color, vec3f(0.2126, 0.7152, 0.0722));
    color = mix(vec3f(luminance), color, u.color.x);
    color = (color * u.color.y - 0.5) * u.color.z + 0.5;
    color = clamp(color, vec3f(0.0), vec3f(1.0));
    color = mix(color, vec3f(1.0), rim);
    // One step of noise hides banding in wide, dark gradients.
    let noise = fract(sin(dot(position.xy, vec2f(12.9898, 78.233))) * 43758.5453) - 0.5;
    color += noise / 255.0;
    return vec4f(color, coverage * u.color.w);
}

@fragment
fn over(@builtin(position) position: vec4f) -> @location(0) vec4f {
    return textureLoad(source, vec2i(position.xy), 0);
}
