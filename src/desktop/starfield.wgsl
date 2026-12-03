// GPU adaptation of Black Cosmic Sky by nlovx (MIT).
// See assets/third-party/cosmic/LICENSE.

struct Sky {
    // Logical viewport width and height, twinkle time, and time weighted by drift speed.
    viewport: vec4<f32>,
    // Random seed, flaring star index, flare strength, and comet opacity.
    particles: vec4<f32>,
    // Position of the comet's head and its unit direction vector.
    comet: vec4<f32>,
    // Visible tail length.
    trail: vec4<f32>,
};

@group(0) @binding(0) var<uniform> sky: Sky;

struct Sprite {
    @builtin(position) clip: vec4<f32>,
    @location(0) local: vec2<f32>,
    @location(1) parameters: vec4<f32>,
    @location(2) tint: vec3<f32>,
    @location(3) @interpolate(flat) kind: u32,
};

const QUAD = array<vec2<f32>, 6>(
    vec2<f32>(-1, -1), vec2<f32>(1, -1), vec2<f32>(-1, 1),
    vec2<f32>(-1, 1), vec2<f32>(1, -1), vec2<f32>(1, 1),
);

fn project(position: vec2<f32>) -> vec4<f32> {
    return vec4<f32>(position / sky.viewport.xy * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
}

// The CPU uses the same hash to locate the star from which a comet originates.
fn star_random(seed: u32, index: u32, salt: u32) -> f32 {
    var value = seed ^ (index * 0x9e3779b9u) ^ (salt * 0x85ebca6bu);
    value = (value ^ (value >> 16u)) * 0x7feb352du;
    value = (value ^ (value >> 15u)) * 0x846ca68bu;
    return f32((value ^ (value >> 16u)) >> 8u) / 16777216.0;
}

@vertex
fn vs_main(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> Sprite {
    let corner = QUAD[vertex];
    if instance == 0u {
        let length = sky.trail.x;
        let along = mix(-8.0, length + 8.0, corner.x * 0.5 + 0.5);
        let across = corner.y * 8.0;
        let direction = sky.comet.zw;
        let normal = vec2<f32>(-direction.y, direction.x);
        let position = sky.comet.xy - direction * along + normal * across;
        return Sprite(project(position), vec2<f32>(along, across), vec4<f32>(length, sky.particles.w, 0.0, 0.0), vec3<f32>(0.77, 0.85, 1.0), 0u);
    }

    let seed = u32(sky.particles.x);
    let star = instance - 1u;
    let depth = pow(star_random(seed, star, 2u), 1.6);
    let velocity = vec2<f32>(-(3.0 + depth * 13.0), 1.2 + depth * 5.0);
    let origin = vec2<f32>(star_random(seed, star, 0u), star_random(seed, star, 1u));
    let position = fract(origin + velocity * sky.viewport.w / sky.viewport.xy) * sky.viewport.xy;
    let twinkle_rate = mix(0.4, 1.4, star_random(seed, star, 3u));
    let phase = star_random(seed, star, 4u) * 6.28318530718;
    let twinkle = 0.78 + 0.22 * sin(sky.viewport.z * twinkle_rate + phase);
    let flare = select(0.0, sky.particles.z, f32(star) == sky.particles.y);
    let radius = 0.7 + depth * 1.1;
    let glow_radius = select(0.0, radius * 5.5 * (1.0 + flare * 1.2), depth > 0.78 || flare > 0.0);
    let sparkle_radius = select(0.0, radius * 4.5 * (1.0 + flare), glow_radius > 0.0 && (twinkle > 0.97 || flare > 0.3));
    let core_radius = radius * (1.0 + flare * 0.6);
    let sprite_radius = max(core_radius + 1.0, max(glow_radius, sparkle_radius));
    let local = corner * sprite_radius;
    let opacity = min(1.0, (0.50 + depth * 0.45) * twinkle + flare * 0.6);
    let color_index = star_random(seed, star, 5u);
    var tint = vec3<f32>(1.0);
    if color_index < 0.12 {
        tint = vec3<f32>(0.77, 0.85, 1.0);
    } else if color_index < 0.19 {
        tint = vec3<f32>(1.0, 0.91, 0.80);
    }
    return Sprite(project(position + local), local, vec4<f32>(core_radius, glow_radius, sparkle_radius, opacity), tint, 1u);
}

fn coverage(distance: f32, radius: f32) -> f32 {
    let edge = max(fwidth(distance) * 0.5, 0.01);
    return 1.0 - smoothstep(radius - edge, radius + edge, distance);
}

fn soft_glow(distance: f32, radius: f32) -> f32 {
    let p = clamp(distance / max(radius, 0.01), 0.0, 1.0);
    return select(0.5 * (1.0 - p) / 0.84, 1.0 - 0.5 * p / 0.16, p < 0.16);
}

@fragment
fn fs_main(sprite: Sprite) -> @location(0) vec4<f32> {
    let parameters = sprite.parameters;
    let distance = length(sprite.local);
    if sprite.kind == 0u {
        let along = sprite.local.x;
        let projected = clamp(along, 0.0, parameters.x);
        let stroke = coverage(length(vec2<f32>(along - projected, sprite.local.y)), 0.775);
        let p = projected / max(parameters.x, 0.01);
        let fade = select(mix(0.35, 0.0, (p - 0.3) / 0.7), mix(1.0, 0.35, p / 0.3), p < 0.3);
        let glow = 0.45 * soft_glow(distance, 8.0);
        let opacity = parameters.y * max(stroke * fade, glow);
        let tint = mix(vec3<f32>(1.0), sprite.tint, clamp(p * 3.33, 0.0, 1.0));
        return vec4<f32>(tint, opacity);
    }

    let core = coverage(distance, parameters.x);
    let glow = 0.45 * soft_glow(distance, parameters.y);
    let axes = abs(sprite.local);
    let arm = coverage(min(axes.x, axes.y), 0.3);
    let tip = 1.0 - smoothstep(parameters.z * 0.70, max(parameters.z, 0.01), max(axes.x, axes.y));
    let sparkle = select(0.0, 0.50 * arm * tip, parameters.z > 0.0);
    return vec4<f32>(sprite.tint, max(core, max(glow, sparkle)) * parameters.w);
}
