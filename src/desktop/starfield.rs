//! GPU adaptation of Black Cosmic Sky by nlovx (MIT).
//! See assets/third-party/cosmic/LICENSE.

use super::shell;
use dioxus::native::{CustomPaintCtx, CustomPaintSource, DeviceHandle, TextureHandle, use_wgpu};
use dioxus::prelude::*;
use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

const FRAME_INTERVAL: Duration = Duration::from_nanos(1_000_000_000 / 30);
const TARGET_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

#[component]
pub(super) fn CosmicSky(enabled: bool, animated: bool, fast: bool, resizing: bool) -> Element {
    let options = use_hook(|| Rc::new(Cell::new(SkyOptions::default())));
    let has_texture = use_signal(|| false);
    let id = use_wgpu({
        let options = Rc::clone(&options);
        move || Starfield::new(options, has_texture)
    });
    options.set(SkyOptions {
        enabled,
        animated,
        fast,
        resizing,
    });
    rsx! {
        if enabled || has_texture() {
            canvas {
                id: "juniper-native-starfield",
                "data-juniper-managed": "true",
                "data-paint-source": "{id}",
                "data-active": "{enabled}",
                "data-animated": "{animated}",
                "aria-hidden": "true",
                style: "position:absolute;inset:0;width:100vw;height:100dvh;background:#080808;pointer-events:none;",
            }
        }
        if enabled && animated && !resizing {
            SkyTicker {}
        }
    }
}

#[component]
fn SkyTicker() -> Element {
    let window = shell::use_window();
    use_future(move || {
        let window = window.clone();
        async move {
            loop {
                if window.is_visible() {
                    window.redraw();
                    tokio::time::sleep(FRAME_INTERVAL).await;
                } else {
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
            }
        }
    });
    rsx! {}
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct SkyOptions {
    enabled: bool,
    animated: bool,
    fast: bool,
    resizing: bool,
}

struct Starfield {
    options: Rc<Cell<SkyOptions>>,
    has_texture: Signal<bool>,
    device: Option<DeviceHandle>,
    gpu: Option<Gpu>,
    clock: SkyClock,
    last_frame: Option<Instant>,
    last_viewport: [f32; 2],
    last_options: SkyOptions,
}

impl Starfield {
    fn new(options: Rc<Cell<SkyOptions>>, has_texture: Signal<bool>) -> Self {
        Self {
            options,
            has_texture,
            device: None,
            gpu: None,
            last_frame: None,
            last_viewport: [0.0; 2],
            clock: SkyClock::new(),
            last_options: SkyOptions::default(),
        }
    }
}

impl CustomPaintSource for Starfield {
    fn resume(&mut self, device: &DeviceHandle) {
        if let Some(gpu) = self.gpu.take() {
            gpu.destroy_target();
        }
        self.device = Some(device.clone());
        self.last_frame = None;
    }

    fn suspend(&mut self) {
        if let Some(gpu) = self.gpu.take() {
            gpu.destroy_target();
        }
        self.device = None;
        self.last_frame = None;
    }

    fn render(
        &mut self,
        mut ctx: CustomPaintCtx<'_>,
        width: u32,
        height: u32,
        scale: f64,
    ) -> Option<TextureHandle> {
        let options = self.options.get();
        if !options.enabled {
            if let Some(target) = self.gpu.as_mut().and_then(|gpu| gpu.target.take()) {
                ctx.unregister_texture(target.handle);
            }
            if *self.has_texture.peek() {
                self.has_texture.set(false);
            }
            self.last_frame = None;
            self.clock.comet = None;
            return None;
        }
        let device = self.device.as_ref()?;
        let gpu = self.gpu.get_or_insert_with(|| Gpu::new(device));
        if width == 0 || height == 0 {
            return None;
        }

        let now = Instant::now();
        let scale = scale.max(0.1);
        let logical_size = [width as f32 / scale as f32, height as f32 / scale as f32];
        let size = backing_size([width, height], scale, gpu.max_dimension);
        let needs_texture = gpu.target.as_ref().is_none_or(|target| target.size != size);
        let animate = options.animated && !options.resizing;
        let elapsed = self.last_frame.map_or(Duration::ZERO, |last| now - last);
        let tick = animate && elapsed + Duration::from_millis(2) >= FRAME_INTERVAL;
        if !(needs_texture
            || logical_size != self.last_viewport
            || tick
            || options != self.last_options)
        {
            return gpu.target.as_ref().map(|target| target.handle.clone());
        }

        if needs_texture {
            if let Some(target) = gpu.target.take() {
                ctx.unregister_texture(target.handle);
            }
            gpu.target = Some(gpu.target(ctx, size)?);
            if !*self.has_texture.peek() {
                self.has_texture.set(true);
            }
        }

        if tick
            && elapsed <= Duration::from_millis(100)
            && self.last_options.animated
            && !self.last_options.resizing
        {
            self.clock
                .advance(elapsed.as_secs_f32(), logical_size, options.fast);
        }
        if !options.animated {
            self.clock.comet = None;
        }
        self.last_options = options;
        self.last_viewport = logical_size;
        self.last_frame = Some(now);

        let count = star_count(logical_size);
        let frame = self.clock.uniforms(logical_size);
        let target = gpu.target.as_ref()?;
        gpu.draw(&target.view, frame, count);
        Some(target.handle.clone())
    }
}

struct SkyClock {
    seed: u32,
    time: f32,
    travel: f32,
    speed: f32,
    next_comet: f32,
    comet: Option<Comet>,
}

impl SkyClock {
    fn new() -> Self {
        Self {
            seed: rand::random_range(0..1 << 24),
            time: 0.0,
            travel: 0.0,
            speed: 1.0,
            next_comet: 3.0,
            comet: None,
        }
    }

    fn advance(&mut self, dt: f32, size: [f32; 2], fast: bool) {
        self.time += dt;
        let speed = if fast { 1.75 } else { 0.65 };
        self.speed += (speed - self.speed) * (dt * 2.5).min(1.0);
        self.travel += self.speed * dt;

        if let Some(comet) = &mut self.comet {
            let previous_age = comet.age;
            comet.age += dt;
            if comet.age >= comet.life {
                self.comet = None;
            } else if comet.age > 0.0 {
                let active_dt = comet.age - previous_age.max(0.0);
                comet.head[0] += comet.direction[0] * comet.speed * active_dt;
                comet.head[1] += comet.direction[1] * comet.speed * active_dt;
                comet.speed *= 1.0 - 0.25 * active_dt;
            }
        } else if self.time >= self.next_comet {
            self.comet = Some(Comet::spawn(self.seed, self.travel, size));
            self.next_comet = self.time
                + if fast {
                    rand::random_range(7.0..12.0)
                } else {
                    rand::random_range(10.0..17.0)
                };
        }
    }

    fn uniforms(&self, size: [f32; 2]) -> [f32; 16] {
        let mut frame = [0.0; 16];
        frame[0..4].copy_from_slice(&[size[0], size[1], self.time, self.travel]);
        frame[4] = self.seed as f32;
        frame[5] = -1.0;
        if let Some(comet) = &self.comet {
            frame[5] = comet.star.map_or(-1.0, |star| star as f32);
            frame[6] = (1.0 - (comet.age + Comet::FLARE_LEAD) * 1.1).max(0.0);
            frame[7] = comet.alpha();
            frame[8..12].copy_from_slice(&[
                comet.head[0],
                comet.head[1],
                comet.direction[0],
                comet.direction[1],
            ]);
            frame[12] = comet.length * (comet.age / 0.25).clamp(0.0, 1.0);
        }
        frame
    }
}

struct Comet {
    star: Option<u32>,
    head: [f32; 2],
    direction: [f32; 2],
    age: f32,
    life: f32,
    speed: f32,
    length: f32,
}

impl Comet {
    const FLARE_LEAD: f32 = 0.23;

    fn spawn(seed: u32, travel: f32, size: [f32; 2]) -> Self {
        let count = star_count(size);
        let first = rand::random_range(0..count);
        let origin = (0..count).find_map(|offset| {
            let index = (first + offset) % count;
            let depth = star_random(seed, index, 2).powf(1.6);
            let x = (star_random(seed, index, 0) - (3.0 + depth * 13.0) * travel / size[0])
                .rem_euclid(1.0);
            let y = (star_random(seed, index, 1) + (1.2 + depth * 5.0) * travel / size[1])
                .rem_euclid(1.0);
            (depth > 0.25 && x > 0.46 && x < 0.94 && y < 0.42)
                .then_some((index, [x * size[0], y * size[1]]))
        });
        let angle = rand::random_range(24.0_f32..40.0_f32).to_radians();
        let (sin, cos) = angle.sin_cos();
        Self {
            star: origin.map(|(index, _)| index),
            head: origin.map_or([size[0] * 0.76, size[1] * 0.22], |(_, position)| position),
            direction: [-cos, sin],
            age: -Self::FLARE_LEAD,
            life: rand::random_range(1.15..1.48),
            speed: (size[0] * 0.72).min(rand::random_range(245.0..305.0)),
            length: rand::random_range(85.0..128.0),
        }
    }

    fn alpha(&self) -> f32 {
        let progress = (self.age / self.life).clamp(0.0, 1.0);
        0.9 * if progress < 0.12 {
            progress / 0.12
        } else {
            (1.0 - progress).powf(1.25)
        }
    }
}

fn star_count([width, height]: [f32; 2]) -> u32 {
    (width * height / 11_000.0).round().clamp(18.0, 220.0) as u32
}

fn backing_size(size: [u32; 2], scale: f64, max_dimension: u32) -> [u32; 2] {
    let [width, height] = size.map(f64::from);
    let ratio = (1.5 / scale)
        .min((2_000_000.0 / (width * height)).sqrt())
        .min(f64::from(max_dimension) / width.max(height))
        .min(1.0);
    [width, height].map(|dimension| (dimension * ratio).floor().max(1.0) as u32)
}

// Matches the integer hash in starfield.wgsl so a comet can start at a GPU star.
fn star_random(seed: u32, index: u32, salt: u32) -> f32 {
    let mut value = seed ^ index.wrapping_mul(0x9e37_79b9) ^ salt.wrapping_mul(0x85eb_ca6b);
    value = (value ^ (value >> 16)).wrapping_mul(0x7feb_352d);
    value = (value ^ (value >> 15)).wrapping_mul(0x846c_a68b);
    ((value ^ (value >> 16)) >> 8) as f32 / 16_777_216.0
}

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::RenderPipeline,
    uniform: wgpu::Buffer,
    bindings: wgpu::BindGroup,
    max_dimension: u32,
    target: Option<Target>,
}

struct Target {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    handle: TextureHandle,
    size: [u32; 2],
}

impl Gpu {
    fn new(handle: &DeviceHandle) -> Self {
        let device = handle.device.clone();
        let queue = handle.queue.clone();
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Black Cosmic Sky shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("starfield.wgsl").into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Black Cosmic Sky pipeline"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: TARGET_FORMAT,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview: None,
            cache: None,
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Black Cosmic Sky uniforms"),
            size: 64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Black Cosmic Sky bindings"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            }],
        });
        let max_dimension = device.limits().max_texture_dimension_2d;
        Self {
            device,
            queue,
            pipeline,
            uniform,
            bindings,
            max_dimension,
            target: None,
        }
    }

    fn target(&self, mut ctx: CustomPaintCtx<'_>, size: [u32; 2]) -> Option<Target> {
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Black Cosmic Sky texture"),
            size: wgpu::Extent3d {
                width: size[0],
                height: size[1],
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: TARGET_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let handle = ctx.register_texture(texture.clone())?;
        Some(Target {
            texture,
            view,
            handle,
            size,
        })
    }

    fn draw(&self, view: &wgpu::TextureView, frame: [f32; 16], count: u32) {
        let mut bytes = [0; 64];
        for (slice, value) in bytes.chunks_exact_mut(4).zip(frame) {
            slice.copy_from_slice(&value.to_le_bytes());
        }
        self.queue.write_buffer(&self.uniform, 0, &bytes);
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Black Cosmic Sky frame"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Black Cosmic Sky"),
                timestamp_writes: None,
                occlusion_query_set: None,
                depth_stencil_attachment: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 8.0 / 255.0,
                            g: 8.0 / 255.0,
                            b: 8.0 / 255.0,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bindings, &[]);
            pass.draw(0..6, 1..count + 1);
            if frame[7] > 0.0 {
                pass.draw(0..6, 0..1);
            }
        }
        self.queue.submit(Some(encoder.finish()));
    }

    fn destroy_target(self) {
        if let Some(target) = self.target {
            target.texture.destroy();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn star_count_is_bounded_in_logical_pixels() {
        assert_eq!(star_count([160.0, 90.0]), 18);
        assert_eq!(star_count([1280.0, 800.0]), 93);
        assert_eq!(star_count([3840.0, 2160.0]), 220);
    }

    #[test]
    fn backing_surface_preserves_aspect_and_limits_gpu_memory() {
        assert_eq!(backing_size([1280, 800], 1.0, 8192), [1280, 800]);
        assert_eq!(backing_size([1280, 800], 2.0, 8192), [960, 600]);
        let [width, height] = backing_size([3840, 2160], 1.0, 8192);
        assert!(width * height <= 2_000_000);
        assert!((f64::from(width) / f64::from(height) - 16.0 / 9.0).abs() < 0.002);
        assert_eq!(backing_size([3840, 2160], 1.0, 1280), [1280, 720]);
    }

    #[test]
    fn comet_flares_before_it_starts_and_fades_before_expiring() {
        let size = [1280.0, 800.0];
        let mut clock = SkyClock::new();
        clock.next_comet = 0.0;
        clock.advance(0.03, size, false);
        let first = clock.uniforms(size);
        assert_eq!(first[7], 0.0);
        assert!(first[6] > 0.9);
        for _ in 0..13 {
            clock.advance(0.03, size, false);
        }
        let active = clock.uniforms(size);
        assert!(active[7] > 0.5);
        assert!(active[12] > 0.0);
        for _ in 0..50 {
            clock.advance(0.03, size, false);
        }
        assert!(clock.comet.is_none());
    }
}
