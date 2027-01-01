// The dynamic and static backgrounds follow Spicy Lyrics (GamerNation12/spicetify-extensions,
// spicy-lyrics at 8ee3121b: components/DynamicBG/dynamicBackground.ts and
// css/DynamicBG/spicy-dynamic-bg.css), AGPL-3.0. See assets/third-party/spicy-lyrics/LICENSE.

use super::{animation::bezier, checked_gpu};
use crate::{art, catalog, desktop::shell, model::Playback};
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
/// Kawarp's `blurPasses: 8` leave only soft colour fields: a Gaussian of this many pixels
/// on a 96-pixel thumbnail.
const DYNAMIC_THUMBNAIL: u32 = 96;
const DYNAMIC_BLUR: f32 = 5.4;
/// Kawarp `transitionDuration`: 500 ms for the first cover, 1000 ms afterwards.
const FIRST_FADE: f32 = 0.5;
const COVER_FADE: f32 = 1.0;
/// `SDB_StaticBG_T_IN/OUT`: the still image slides over 850 ms.
const STATIC_SLIDE: f32 = 0.85;
/// `animationSpeed` while paused, relative to playing.
const PAUSED_SPEED: f32 = 0.1;
/// Strength of the film grain, in colour units around mid-grey.
const GRAIN: f32 = 0.075;
/// The frame is drawn at most this many pixels wide or high and scaled up; the grain needs a
/// sharper frame to stay fine.
const FRAME_PIXELS: f32 = 640.0;
const GRAIN_FRAME_PIXELS: f32 = 1440.0;
/// The poster is sharp artwork, so the frame keeps the window's own size up to this.
const POSTER_FRAME_PIXELS: f32 = 2560.0;
/// Poster artwork: decoded this large, never wider than this share of the window, faded in
/// over this long when the song changes.
const POSTER_PIXELS: u32 = 1200;
const POSTER_SHARE: f32 = 0.62;
const POSTER_FADE: f32 = 0.6;

#[component]
pub(super) fn NativeBackdrop(
    source: String,
    dynamic: bool,
    animated: bool,
    blur: f64,
    fps: u8,
    grain: bool,
    words_left:f32,
    poster: Option<String>,
) -> Element {
    let window = shell::use_window();
    let ui = use_context::<super::super::Ui>();
    let mut image = use_signal(|| None::<Arc<image::RgbaImage>>);
    let ready = use_hook(|| Rc::new(RefCell::new(None)));
    #[cfg(test)]
    let fixture_art = try_consume_context::<Arc<image::RgbaImage>>();
    #[cfg(not(test))]
    let fixture_art = None::<Arc<image::RgbaImage>>;
    let motion = use_hook(|| Rc::new(Cell::new((dynamic, animated))));
    motion.set((dynamic, animated));
    let words=use_hook(||Rc::new(Cell::new(words_left)));
    words.set(words_left);
    let grain_cell = use_hook(|| Rc::new(Cell::new(grain)));
    if grain_cell.get() != grain {
        grain_cell.set(grain);
        window.redraw();
    }
    let speed = use_hook(|| Rc::new(Cell::new(1.0f32)));
    let decode = use_resource(use_reactive!(|(source, blur, dynamic)| {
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
                let art = reader.decode().ok()?;
                // The dynamic background is always heavily blurred; the user's blur applies
                // to the still images only.
                let (pixels, sigma) = if dynamic {
                    (DYNAMIC_THUMBNAIL, DYNAMIC_BLUR)
                } else {
                    (320, (blur / 4.0) as f32)
                };
                let art = art.thumbnail(pixels, pixels).into_rgba8();
                let art = if sigma > 0.0 {
                    image::imageops::blur(&art, sigma)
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
    let poster_ready = use_hook(|| Rc::new(RefCell::new(None::<Arc<image::RgbaImage>>)));
    let mut poster_shown = use_signal(|| false);
    let decode_poster = use_resource(use_reactive!(|(poster)| async move {
        let poster = poster?;
        let client = catalog::http_client().ok()?;
        let bytes = art::browser_bytes(&client, &art::Key { template: poster, pixels: POSTER_PIXELS, blur: false }).await?;
        tokio::task::spawn_blocking(move || {
            let mut reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?;
            let mut limits = image::Limits::default();
            limits.max_image_width = Some(4096);
            limits.max_image_height = Some(4096);
            limits.max_alloc = Some(72 * 1024 * 1024);
            reader.limits(limits);
            let art = reader.decode().ok()?;
            Some(Arc::new(art.thumbnail(POSTER_PIXELS, POSTER_PIXELS).into_rgba8()))
        })
        .await
        .ok()
        .flatten()
    }));
    use_effect({
        let poster_ready = poster_ready.clone();
        let window = window.clone();
        move || {
            let decoded = decode_poster().flatten();
            let shown = decoded.is_some();
            *poster_ready.borrow_mut() = decoded;
            if shown != *poster_shown.peek() {
                poster_shown.set(shown);
            }
            window.redraw();
        }
    });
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
            let _ = poster_shown();
            let _ = decode_poster();
            if image().is_some() {
                last.set(Instant::now());
            }
        }
    });
    use_future({
        let last = last.clone();
        let window = window.clone();
        let speed = speed.clone();
        move || {
            let last = last.clone();
            let window = window.clone();
            let speed = speed.clone();
            async move {
                loop {
                    let (motion, fps) = *config.peek();
                    // Kawarp runs at full speed while playing and a tenth of it when paused.
                    let playing = ui.player.peek().state.status == Playback::Playing;
                    speed.set(if playing { 1.0 } else { PAUSED_SPEED });
                    let transitioning = last.get().elapsed() < Duration::from_millis(1030);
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
        speed,
        grain: grain_cell,
        words,
        poster: poster_ready,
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
    speed: Rc<Cell<f32>>,
    grain: Rc<Cell<bool>>,
    words: Rc<Cell<f32>>,
    poster: Rc<RefCell<Option<Arc<image::RgbaImage>>>>,
    gpu: Option<Gpu>,
}

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
    uniform: wgpu::Buffer,
    /// Animation phase, advanced in 1/30 s steps scaled by the playback speed.
    phase: f32,
    ticked: Instant,
    changed: Instant,
    /// The current cover fades in from black (first cover of the dynamic background).
    from_black: bool,
    /// Cross-fade length of the current change.
    fade: f32,
    current: Option<Input>,
    previous: Option<Input>,
    seen: Option<Arc<image::RgbaImage>>,
    output: Option<(wgpu::Texture, TextureHandle)>,
    frame: [f32; 4],
    grain: f32,
    poster: Option<Input>,
    poster_seen: Option<Arc<image::RgbaImage>>,
    poster_changed: Instant,
    /// A transparent pixel bound in place of a missing poster.
    blank: wgpu::Texture,
    extra: [f32; 4],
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
        let speed = self.speed.get();
        let grain = if self.grain.get() { GRAIN } else { 0.0 };
        let poster = self.poster.borrow().clone();
        match checked_gpu(&device, || {
            gpu.paint(ctx, width, height, art, self.motion.get(), speed, grain, poster,self.words.get())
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
            size: 48,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let blank = device_handle.create_texture(&descriptor(
            "lyric poster placeholder",
            wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        ));
        device.queue.write_texture(
            blank.as_image_copy(),
            &[0, 0, 0, 0],
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4), rows_per_image: Some(1) },
            wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
        );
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
            phase: 0.0,
            ticked: Instant::now(),
            changed: Instant::now(),
            from_black: false,
            fade: FIRST_FADE,
            current: None,
            previous: None,
            seen: None,
            output: None,
            frame: [-1.0; 4],
            grain: 0.0,
            poster: None,
            poster_seen: None,
            poster_changed: Instant::now(),
            blank,
            extra: [-1.0; 4],
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint(
        &mut self,
        mut ctx: CustomPaintCtx<'_>,
        width: u32,
        height: u32,
        art: Arc<image::RgbaImage>,
        (dynamic, animated): (bool, bool),
        speed: f32,
        grain: f32,
        poster: Option<Arc<image::RgbaImage>>,
        words_left:f32,
    ) -> Option<TextureHandle> {
        let gpu = self;
        let changed = gpu.seen.as_ref().is_none_or(|old| !Arc::ptr_eq(old, &art));
        if changed {
            let input = gpu.upload("lyric artwork", &art);
            gpu.previous = gpu.current.replace(input);
            gpu.from_black = gpu.previous.is_none() && dynamic;
            gpu.fade = match (dynamic, gpu.from_black) {
                (true, true) => FIRST_FADE,
                (true, false) => COVER_FADE,
                (false, _) => STATIC_SLIDE,
            };
            gpu.changed = Instant::now();
            gpu.seen = Some(art);
        }
        let poster_changed = match (&poster, &gpu.poster_seen) {
            (Some(new), Some(old)) => !Arc::ptr_eq(new, old),
            (None, None) => false,
            _ => true,
        };
        if poster_changed {
            gpu.poster = poster.as_ref().map(|image| gpu.upload("lyric poster", image));
            gpu.poster_seen = poster.clone();
            gpu.poster_changed = Instant::now();
        }
        let poster_alpha = match &gpu.poster {
            Some(_) if animated => {
                let t = (gpu.poster_changed.elapsed().as_secs_f32() / POSTER_FADE).min(1.0);
                bezier((0.25, 0.1, 0.25, 1.0), f64::from(t)) as f32
            }
            Some(_) => 1.0,
            None => 0.0,
        };
        let extra = [
            poster_alpha,
            gpu.poster.as_ref().map_or(1.0, |poster| poster.aspect),
            POSTER_SHARE,
            words_left,
        ];
        let limit = if gpu.poster.is_some() {
            POSTER_FRAME_PIXELS
        } else if grain > 0.0 {
            GRAIN_FRAME_PIXELS
        } else {
            FRAME_PIXELS
        };
        let ratio = (limit / width.max(height) as f32).min(1.0);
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
        let changing = gpu.previous.is_some() || gpu.from_black;
        let mut mix = if changing && animated {
            (step(gpu.changed.elapsed()) / gpu.fade).min(1.0)
        } else {
            1.0
        };
        if mix >= 1.0 {
            gpu.previous = None;
            gpu.from_black = false;
        } else if !dynamic {
            // cubic-bezier(0.66, 0, 0.34, 1) of the slide.
            mix = bezier((0.66, 0.0, 0.34, 1.0), f64::from(mix)) as f32;
        }
        let previous = gpu.previous.as_ref().unwrap_or(current);
        let ticks = (gpu.ticked.elapsed().as_secs_f32() * f32::from(MAX_BACKGROUND_FPS)).floor();
        if ticks >= 1.0 {
            gpu.ticked += Duration::from_secs_f32(ticks / f32::from(MAX_BACKGROUND_FPS));
            if dynamic && animated {
                gpu.phase += ticks / f32::from(MAX_BACKGROUND_FPS) * 0.1 * speed;
            }
        }
        let time = if dynamic && animated { gpu.phase } else { 0.0 };
        let frame = [time, mix, f32::from(dynamic), width as f32 / height as f32];
        if changed || resized || poster_changed || gpu.frame != frame || gpu.grain != grain || gpu.extra != extra {
            gpu.frame = frame;
            gpu.grain = grain;
            gpu.extra = extra;
            let bytes: Vec<_> = frame
                .into_iter()
                .chain([
                    current.aspect,
                    previous.aspect,
                    f32::from(gpu.from_black),
                    grain,
                ])
                .chain(extra)
                .flat_map(f32::to_le_bytes)
                .collect();
            gpu.queue.write_buffer(&gpu.uniform, 0, &bytes);
            let (current_view, previous_view) = (
                current.texture.create_view(&Default::default()),
                previous.texture.create_view(&Default::default()),
            );
            let poster_view = gpu.poster.as_ref().map_or(&gpu.blank, |poster| &poster.texture)
                .create_view(&Default::default());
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
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::TextureView(&poster_view),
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

impl Gpu {
    fn upload(&self, label: &str, art: &image::RgbaImage) -> Input {
        let size = wgpu::Extent3d { width: art.width(), height: art.height(), depth_or_array_layers: 1 };
        let texture = self.device.create_texture(&descriptor(
            label,
            size,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        ));
        self.queue.write_texture(
            texture.as_image_copy(),
            art,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(size.width * 4),
                rows_per_image: Some(size.height),
            },
            size,
        );
        Input { texture, aspect: art.width() as f32 / art.height() as f32 }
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

#[cfg(test)]
mod tests {
    use wgpu::naga;

    #[test]
    fn background_shader_is_valid_wgsl() {
        let module = naga::front::wgsl::parse_str(include_str!("background.wgsl"))
            .unwrap_or_else(|error| panic!("{}", error.emit_to_string(include_str!("background.wgsl"))));
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::empty(),
        )
        .validate(&module)
        .expect("background.wgsl validates");
    }
}
