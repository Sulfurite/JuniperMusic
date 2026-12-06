// Black Cosmic Sky by nlovx (MIT), drawn the way cosmic-sky.js draws its 2D canvas.
// See assets/third-party/cosmic/LICENSE. starfield.rs computes every star and the comet.

struct Sky {
    // Logical viewport width and height.
    viewport: vec4<f32>,
};

@group(0) @binding(0) var<uniform> sky: Sky;

struct Sprite {
    @builtin(position) clip: vec4<f32>,
    // Logical pixels from the star's centre, or along and across the comet from its head.
    @location(0) local: vec2<f32>,
    // Star: core radius, glow radius, sparkle arm, opacity. Comet: tail length, opacity.
    @location(1) shape: vec4<f32>,
    @location(2) @interpolate(flat) tint: u32,
    @location(3) @interpolate(flat) comet: u32,
};

const QUAD = array<vec2<f32>, 6>(
    vec2<f32>(-1, -1), vec2<f32>(1, -1), vec2<f32>(-1, 1),
    vec2<f32>(-1, 1), vec2<f32>(1, -1), vec2<f32>(1, 1),
);

// The comet's head glow is drawn 16 px wide.
const COMET_GLOW: f32 = 8.0;

fn project(position: vec2<f32>) -> vec4<f32> {
    return vec4<f32>(position / sky.viewport.xy * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
}

// Instance: a = x, y, core radius, opacity (comet: head x, y, direction x, y);
// b = glow radius, sparkle arm, tint, 0 (comet: tail length, opacity, 1, 1).
@vertex
fn vs_main(@builtin(vertex_index) vertex: u32, @location(0) a: vec4<f32>, @location(1) b: vec4<f32>) -> Sprite {
    let corner = QUAD[vertex];
    if b.w > 0.5 {
        let tail = b.x;
        let along = mix(-COMET_GLOW, tail + COMET_GLOW, corner.x * 0.5 + 0.5);
        let across = corner.y * COMET_GLOW;
        let direction = a.zw;
        let normal = vec2<f32>(-direction.y, direction.x);
        let position = a.xy - direction * along + normal * across;
        return Sprite(project(position), vec2<f32>(along, across), vec4<f32>(tail, b.y, 0.0, 0.0), 1u, 1u);
    }
    let reach = max(a.z + 1.0, max(b.x, b.y + 1.0));
    let local = corner * reach;
    return Sprite(project(a.xy + local), local, vec4<f32>(a.z, b.x, b.y, a.w), u32(b.z + 0.5), 0u);
}

// `fills`: #fff, #c4d8ff, #ffe8cc.
fn fill(tint: u32) -> vec3<f32> {
    if tint == 1u {
        return vec3<f32>(196.0, 216.0, 255.0) / 255.0;
    }
    if tint == 2u {
        return vec3<f32>(255.0, 232.0, 204.0) / 255.0;
    }
    return vec3<f32>(1.0);
}

// `glows`: radial sprites in 255,255,255 / 190,214,255 / 255,230,200.
fn halo(tint: u32) -> vec3<f32> {
    if tint == 1u {
        return vec3<f32>(190.0, 214.0, 255.0) / 255.0;
    }
    if tint == 2u {
        return vec3<f32>(255.0, 230.0, 200.0) / 255.0;
    }
    return vec3<f32>(1.0);
}

// Area coverage of a disc or a line of half-width `radius` at `distance`, one texel being `pixel` wide.
fn coverage(distance: f32, radius: f32, pixel: f32) -> f32 {
    return clamp((radius - distance) / pixel + 0.5, 0.0, 1.0) * min(1.0, 2.0 * radius / pixel);
}

// The glow sprite's radial gradient: 1 at the centre, .5 at 16 %, 0 at the edge.
fn soft_glow(distance: f32, radius: f32) -> f32 {
    let p = clamp(distance / max(radius, 0.01), 0.0, 1.0);
    return select(0.5 * (1.0 - p) / 0.84, 1.0 - 0.5 * p / 0.16, p < 0.16);
}

// Source-over in premultiplied alpha, as each canvas draw call composites.
fn over(below: vec4<f32>, color: vec3<f32>, alpha: f32) -> vec4<f32> {
    return vec4<f32>(color * alpha, alpha) + below * (1.0 - alpha);
}

@fragment
fn fs_main(sprite: Sprite) -> @location(0) vec4<f32> {
    // Logical pixels per texel; taken before branching so derivatives stay in uniform control flow.
    let pixel = max(max(length(dpdx(sprite.local)), length(dpdy(sprite.local))), 0.05);
    let shape = sprite.shape;
    let radius = length(sprite.local);
    if sprite.comet == 1u {
        // A 1.1 px round-capped stroke from the head to the tail, white to blue to nothing,
        // then the blue glow sprite on the head.
        let tail = shape.x;
        let alpha = shape.y;
        let along = sprite.local.x;
        let projected = clamp(along, 0.0, tail);
        let p = projected / max(tail, 0.01);
        let near = p < 0.3;
        let color = select(fill(1u), mix(vec3<f32>(1.0), fill(1u), p / 0.3), near);
        let fade = select(mix(0.35, 0.0, (p - 0.3) / 0.7), mix(1.0, 0.35, p / 0.3), near);
        let stroke = select(0.0, coverage(length(vec2<f32>(along - projected, sprite.local.y)), 0.55, pixel), tail > 0.01);
        let trail = over(vec4<f32>(0.0), color, alpha * fade * stroke);
        return over(trail, halo(1u), alpha * soft_glow(radius, COMET_GLOW));
    }

    // The star's disc, its glow sprite at .45 and its 0.6 px sparkle cross at .5 of its opacity.
    let opacity = shape.w;
    let core = opacity * coverage(radius, shape.x, pixel);
    let glow = select(0.0, 0.45 * opacity * soft_glow(radius, shape.y), shape.y > 0.0);
    let axes = abs(sprite.local);
    let arm = coverage(min(axes.x, axes.y), 0.3, pixel) * coverage(max(axes.x, axes.y), shape.z, pixel);
    let sparkle = select(0.0, 0.5 * opacity * arm, shape.z > 0.0);
    return over(over(over(vec4<f32>(0.0), fill(sprite.tint), core), halo(sprite.tint), glow), fill(sprite.tint), sparkle);
}
