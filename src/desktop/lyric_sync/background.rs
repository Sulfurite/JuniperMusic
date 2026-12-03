use super::checked_gpu;
use crate::{art, catalog, desktop::shell};
use dioxus::{
    native::{CustomPaintCtx, CustomPaintSource, DeviceHandle, TextureHandle, use_wgpu},
    prelude::*,
};
use std::{
    cell::{Cell, RefCell},
    io::Cursor,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

const MAX_BACKGROUND_FPS: u8 = 30;

#[component]
pub(super) fn NativeBackdrop(
    source: String,
    dynamic: bool,
    animated: bool,
    blur: f64,
    fps: u8,
) -> Element {
    let window = shell::use_window();
    let mut image = use_signal(|| None::<Arc<image::RgbaImage>>);
    let ready = use_hook(|| Rc::new(RefCell::new(None)));
    #[cfg(test)]
    let fixture_art = try_consume_context::<Arc<image::RgbaImage>>();
    #[cfg(not(test))]
    let fixture_art = None::<Arc<image::RgbaImage>>;
    let motion = use_hook(|| Rc::new(Cell::new((dynamic, animated))));
    motion.set((dynamic, animated));
    let decode = use_resource(use_reactive!(|(source, blur)| {
        let fixture_art = fixture_art.clone();
        async move {
            if fixture_art.is_some() {
                return fixture_art;
            }
            let client = catalog::http_client().ok()?;
            let bytes = art::browser_bytes(
                &client,
                &art::Key {
                    template: source,
                    pixels: 400,
                    blur: false,
                },
            )
            .await?;
            tokio::task::spawn_blocking(move || {
                let mut reader = image::ImageReader::new(Cursor::new(bytes))
                    .with_guessed_format()
                    .ok()?;
                let mut limits = image::Limits::default();
                limits.max_image_width = Some(1536);
                limits.max_image_height = Some(1536);
                limits.max_alloc = Some(18 * 1024 * 1024);
                reader.limits(limits);
                let art = reader.decode().ok()?.thumbnail(320, 320).into_rgba8();
                let art = if blur > 0.0 {
                    image::imageops::blur(&art, (blur / 4.0) as f32)
                } else {
                    art
                };
                Some(Arc::new(art))
            })
            .await
            .ok()
            .flatten()
        }
    }));
    use_effect({
        let ready = ready.clone();
        let window = window.clone();
        move || {
            if let Some(Some(decoded)) = decode() {
                *ready.borrow_mut() = Some(decoded.clone());
                image.set(Some(decoded));
                window.redraw();
            }
        }
    });
    let mut config = use_signal(|| (dynamic && animated, fps));
    if *config.peek() != (dynamic && animated, fps) {
        config.set((dynamic && animated, fps));
    }
    let last = use_hook(|| Rc::new(Cell::new(Instant::now())));
    use_effect({
        let last = last.clone();
        move || {
            if image().is_some() {
                last.set(Instant::now());
            }
        }
    });
    use_future({
        let last = last.clone();
        let window = window.clone();
        move || {
            let last = last.clone();
            let window = window.clone();
            async move {
                loop {
                    let (motion, fps) = *config.peek();
                    let transitioning = last.get().elapsed() < Duration::from_millis(530);
                    if (motion || transitioning) && image.peek().is_some() && window.is_visible() {
                        window.redraw();
                    }
                    tokio::time::sleep(if motion || transitioning {
                        Duration::from_secs_f64(1.0 / f64::from(fps.clamp(24, MAX_BACKGROUND_FPS)))
                    } else {
                        Duration::from_millis(120)
                    })
                    .await;
                }
            }
        }
    });
    let id = use_wgpu(move || Painter {
        ready,
        motion,
        gpu: None,
    });
    rsx! {
        if image().is_some() {
            canvas { class: "lyric-backdrop", "aria-hidden": "true", "data-paint-source": "{id}" }
        }
    }
}

struct Painter {
    ready: Rc<RefCell<Option<Arc<image::RgbaImage>>>>,
    motion: Rc<Cell<(bool, bool)>>,
    gpu: Option<Gpu>,
}

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
    uniform: wgpu::Buffer,
    clock: Instant,
    changed: Instant,
    current: Option<Input>,
    previous: Option<Input>,
    seen: Option<Arc<image::RgbaImage>>,
    output: Option<(wgpu::Texture, TextureHandle)>,
    frame: [f32; 4],
}

struct Input {
    texture: wgpu::Texture,
    aspect: f32,
}

impl CustomPaintSource for Painter {
    fn resume(&mut self, device: &DeviceHandle) {
        self.gpu = checked_gpu(&device.device, || Gpu::new(device));
    }

    fn suspend(&mut self) {
        self.gpu = None;
    }

    fn render(
        &mut self,
        ctx: CustomPaintCtx<'_>,
        width: u32,
        height: u32,
        _scale: f64,
    ) -> Option<TextureHandle> {
        if width == 0 || height == 0 {
            return None;
        }
        let art = self.ready.borrow().clone()?;
        let gpu = self.gpu.as_mut()?;
        let device = gpu.device.clone();
        match checked_gpu(&device, || {
            gpu.paint(ctx, width, height, art, self.motion.get())
        }).flatten() {
            Some(handle) => Some(handle),
            None => {
                self.gpu = None;
                None
            }
        }
    }
}

impl Gpu {
    fn new(device: &DeviceHandle) -> Self {
        let device_handle = &device.device;
        let shader = device_handle.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Juniper lyric background"),
            source: wgpu::ShaderSource::Wgsl(include_str!("background.wgsl").into()),
        });
        let pipeline = device_handle.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Juniper lyric background"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vertex"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fragment"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview: None,
            cache: None,
        });
        let uniform = device_handle.create_buffer(&wgpu::BufferDescriptor {
            label: Some("lyric background parameters"),
            size: 32,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sampler = device_handle.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        Self {
            device: device_handle.clone(),
            queue: device.queue.clone(),
            pipeline,
            sampler,
            uniform,
            clock: Instant::now(),
            changed: Instant::now(),
            current: None,
            previous: None,
            seen: None,
            output: None,
            frame: [-1.0; 4],
        }
    }

    fn paint(
        &mut self,
        mut ctx: CustomPaintCtx<'_>,
        width: u32,
        height: u32,
        art: Arc<image::RgbaImage>,
        (dynamic, animated): (bool, bool),
    ) -> Option<TextureHandle> {
        let gpu = self;
        let changed = gpu.seen.as_ref().is_none_or(|old| !Arc::ptr_eq(old, &art));
        if changed {
            let size = wgpu::Extent3d {
                width: art.width(),
                height: art.height(),
                depth_or_array_layers: 1,
            };
            let texture = gpu.device.create_texture(&descriptor(
                "lyric artwork",
                size,
                wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            ));
            gpu.queue.write_texture(
                texture.as_image_copy(),
                &art,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(size.width * 4),
                    rows_per_image: Some(size.height),
                },
                size,
            );
            gpu.previous = gpu.current.replace(Input {
                texture,
                aspect: art.width() as f32 / art.height() as f32,
            });
            gpu.changed = Instant::now();
            gpu.seen = Some(art);
        }
        let ratio = (640.0 / width.max(height) as f32).min(1.0);
        let size = wgpu::Extent3d {
            width: (width as f32 * ratio).round().max(1.0) as u32,
            height: (height as f32 * ratio).round().max(1.0) as u32,
            depth_or_array_layers: 1,
        };
        let resized = gpu
            .output
            .as_ref()
            .is_none_or(|(target, _)| target.size() != size);
        if resized {
            if let Some((_, handle)) = gpu.output.take() {
                ctx.unregister_texture(handle);
            }
            let target = gpu.device.create_texture(&descriptor(
                "lyric background frame",
                size,
                wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC,
            ));
            let handle = ctx.register_texture(target.clone())?;
            gpu.output = Some((target, handle));
        }
        let (target, handle) = gpu.output.as_ref()?;
        let current = gpu.current.as_ref()?;
        let step = |age: Duration| {
            let fps = f32::from(MAX_BACKGROUND_FPS);
            (age.as_secs_f32() * fps).floor() / fps
        };
        let mix = if gpu.previous.is_some() && animated {
            (step(gpu.changed.elapsed()) * 2.0).min(1.0)
        } else {
            1.0
        };
        if mix >= 1.0 {
            gpu.previous = None;
        }
        let previous = gpu.previous.as_ref().unwrap_or(current);
        let time = if dynamic && animated {
            step(gpu.clock.elapsed()) * 0.1
        } else {
            0.0
        };
        let frame = [time, mix, f32::from(dynamic), width as f32 / height as f32];
        if changed || resized || gpu.frame != frame {
            gpu.frame = frame;
            let bytes: Vec<_> = frame
                .into_iter()
                .chain([current.aspect, previous.aspect, 0.0, 0.0])
                .flat_map(f32::to_le_bytes)
                .collect();
            gpu.queue.write_buffer(&gpu.uniform, 0, &bytes);
            let (current_view, previous_view) = (
                current.texture.create_view(&Default::default()),
                previous.texture.create_view(&Default::default()),
            );
            let bind = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &gpu.pipeline.get_bind_group_layout(0),
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&current_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&previous_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(&gpu.sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: gpu.uniform.as_entire_binding(),
                    },
                ],
            });
            let mut encoder = gpu.device.create_command_encoder(&Default::default());
            let view = target.create_view(&Default::default());
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("lyric background"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        resolve_target: None,
                        depth_slice: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    ..Default::default()
                });
                pass.set_pipeline(&gpu.pipeline);
                pass.set_bind_group(0, &bind, &[]);
                pass.draw(0..3, 0..1);
            }
            gpu.queue.submit([encoder.finish()]);
        }
        Some(handle.clone())
    }
}

fn descriptor(
    label: &str,
    size: wgpu::Extent3d,
    usage: wgpu::TextureUsages,
) -> wgpu::TextureDescriptor<'_> {
    wgpu::TextureDescriptor {
        label: Some(label),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage,
        view_formats: &[],
    }
}
