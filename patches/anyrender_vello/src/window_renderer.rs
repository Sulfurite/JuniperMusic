// Modified by JuniperMusic to release textures when a custom paint source is unmounted.
use anyrender::{WindowHandle, WindowRenderer};
use debug_timer::debug_timer;
use peniko::Color;
use rustc_hash::FxHashMap;

use crate::image_cache::{ImageTextures, Uploads};
use std::{
    sync::{Arc, atomic::{self, AtomicU64}},
    time::{Duration, Instant},
};
use vello::{
    AaConfig, AaSupport, RenderParams, Renderer as VelloRenderer, RendererOptions,
    Scene as VelloScene,
};
use wgpu::{Features, Limits, PresentMode, SurfaceError, TextureFormat, TextureUsages};
use wgpu_context::{
    DeviceHandle, SurfaceRenderer, SurfaceRendererConfiguration, TextureConfiguration, WGPUContext,
};

use crate::{
    CustomPaintSource, DEFAULT_THREADS, VelloScenePainter,
    custom_paint_source::RegisteredPaintSource,
    glass::{GlassRenderer, Splitter},
};

static PAINT_SOURCE_ID: AtomicU64 = AtomicU64::new(0);

struct FrameProbe {
    sample_start: Instant,
    frames: u32,
    busy: Duration,
    longest: Duration,
}

impl FrameProbe {
    fn new() -> Self {
        Self { sample_start: Instant::now(), frames: 0, busy: Duration::ZERO, longest: Duration::ZERO }
    }

    fn presented(&mut self, render_start: Instant) {
        let render_time = render_start.elapsed();
        self.frames += 1;
        self.busy += render_time;
        self.longest = self.longest.max(render_time);
        let elapsed = self.sample_start.elapsed();
        if elapsed >= Duration::from_secs(5) {
            eprintln!(
                "Juniper frames: {:.1} submitted/s, {:.1} ms mean render, {:.1} ms max render",
                f64::from(self.frames) / elapsed.as_secs_f64(),
                self.busy.as_secs_f64() * 1000.0 / f64::from(self.frames),
                self.longest.as_secs_f64() * 1000.0,
            );
            *self = Self::new();
        }
    }
}

// Simple struct to hold the state of the renderer
struct ActiveRenderState {
    renderer: VelloRenderer,
    render_surface: SurfaceRenderer<'static>,
    blitter: wgpu::util::TextureBlitter,
    glass: Option<GlassRenderer>,
}

#[allow(clippy::large_enum_variant)]
enum RenderState {
    Active(ActiveRenderState),
    Suspended,
}

impl RenderState {
    fn current_device_handle(&self) -> Option<&DeviceHandle> {
        let RenderState::Active(state) = self else {
            return None;
        };
        Some(&state.render_surface.device_handle)
    }
}

#[derive(Clone)]
pub struct VelloRendererOptions {
    pub features: Option<Features>,
    pub limits: Option<Limits>,
    pub base_color: Color,
    pub antialiasing_method: AaConfig,
}

impl Default for VelloRendererOptions {
    fn default() -> Self {
        Self {
            features: None,
            limits: None,
            base_color: Color::WHITE,
            antialiasing_method: AaConfig::Area,
        }
    }
}

pub struct VelloWindowRenderer {
    // The fields MUST be in this order, so that the surface is dropped before the window
    // Window is cached even when suspended so that it can be reused when the app is resumed after being suspended
    render_state: RenderState,
    window_handle: Option<Arc<dyn WindowHandle>>,

    // Vello
    wgpu_context: WGPUContext,
    scene: VelloScene,
    splitter: Splitter,
    config: VelloRendererOptions,
    frame_probe: Option<FrameProbe>,

    custom_paint_sources: FxHashMap<u64, RegisteredPaintSource>,
    image_textures: ImageTextures,
}
impl VelloWindowRenderer {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        Self::with_options(VelloRendererOptions::default())
    }

    pub fn with_options(config: VelloRendererOptions) -> Self {
        let features = config.features.unwrap_or_default()
            | Features::CLEAR_TEXTURE
            | Features::PIPELINE_CACHE;
        Self {
            wgpu_context: WGPUContext::with_features_and_limits(
                Some(features),
                config.limits.clone(),
            ),
            config,
            frame_probe: std::env::var_os("JUNIPER_FRAME_PROBE").is_some().then(FrameProbe::new),
            render_state: RenderState::Suspended,
            window_handle: None,
            scene: VelloScene::new(),
            splitter: Splitter::default(),
            custom_paint_sources: FxHashMap::default(),
            image_textures: ImageTextures::default(),
        }
    }

    pub fn current_device_handle(&self) -> Option<&DeviceHandle> {
        self.render_state.current_device_handle()
    }

    pub fn register_custom_paint_source(&mut self, mut source: Box<dyn CustomPaintSource>) -> u64 {
        if let Some(device_handle) = self.render_state.current_device_handle() {
            source.resume(device_handle);
        }
        let id = PAINT_SOURCE_ID.fetch_add(1, atomic::Ordering::SeqCst);
        self.custom_paint_sources.insert(
            id,
            RegisteredPaintSource {
                source,
                textures: Vec::new(),
            },
        );

        id
    }

    pub fn unregister_custom_paint_source(&mut self, id: u64) {
        if let Some(mut source) = self.custom_paint_sources.remove(&id) {
            source.source.suspend();
            if let RenderState::Active(state) = &mut self.render_state {
                for handle in source.textures {
                    state.renderer.unregister_texture(handle.0);
                }
            }
        }
    }
}

impl WindowRenderer for VelloWindowRenderer {
    type ScenePainter<'a>
        = VelloScenePainter<'a, 'a>
    where
        Self: 'a;

    fn is_active(&self) -> bool {
        matches!(self.render_state, RenderState::Active(_))
    }

    fn resume(&mut self, window_handle: Arc<dyn WindowHandle>, width: u32, height: u32) {
        // Create wgpu_context::SurfaceRenderer
        let render_surface = pollster::block_on(self.wgpu_context.create_surface(
            window_handle.clone(),
            SurfaceRendererConfiguration {
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                formats: vec![TextureFormat::Rgba8Unorm, TextureFormat::Bgra8Unorm],
                width,
                height,
                present_mode: PresentMode::AutoVsync,
                desired_maximum_frame_latency: 2,
                alpha_mode: wgpu::CompositeAlphaMode::Auto,
                view_formats: vec![],
            },
            Some(TextureConfiguration {
                usage: TextureUsages::STORAGE_BINDING
                    | TextureUsages::TEXTURE_BINDING
                    | TextureUsages::RENDER_ATTACHMENT,
            }),
        ))
        .expect("Error creating surface");

        // Create vello::Renderer
        let renderer = VelloRenderer::new(
            render_surface.device(),
            RendererOptions {
                antialiasing_support: AaSupport::all(),
                use_cpu: false,
                num_init_threads: DEFAULT_THREADS,
                // TODO: add pipeline cache
                pipeline_cache: None,
            },
        )
        .unwrap();

        // Resume custom paint sources
        let device_handle = &render_surface.device_handle;
        let info = device_handle.adapter.get_info();
        eprintln!(
            "Juniper GPU: {} ({:?}, {:?}, driver {} {})",
            info.name, info.backend, info.device_type, info.driver, info.driver_info
        );
        for source in self.custom_paint_sources.values_mut() {
            source.source.resume(device_handle)
        }

        let blitter = wgpu::util::TextureBlitter::new(render_surface.device(), render_surface.config.format);
        // Set state to Active
        self.window_handle = Some(window_handle);
        self.render_state = RenderState::Active(ActiveRenderState {
            renderer,
            render_surface,
            blitter,
            glass: None,
        });
    }

    fn suspend(&mut self) {
        // Suspend custom paint sources
        for source in self.custom_paint_sources.values_mut() {
            source.source.suspend();
            source.textures.clear();
        }

        self.image_textures.clear();
        // Set state to Suspended
        self.render_state = RenderState::Suspended;
    }

    fn set_size(&mut self, width: u32, height: u32) {
        if width != 0 && height != 0
            && let RenderState::Active(state) = &mut self.render_state
            && (state.render_surface.config.width, state.render_surface.config.height) != (width, height)
        {
            state.render_surface.resize(width, height);
        };
    }

    fn render<F: FnOnce(&mut Self::ScenePainter<'_>)>(&mut self, draw_fn: F) {
        let render_start = self.frame_probe.as_ref().map(|_| Instant::now());
        let RenderState::Active(state) = &mut self.render_state else {
            return;
        };

        let render_surface = &state.render_surface;
        let frame = match render_surface.surface.get_current_texture() {
            Ok(frame) => frame,
            Err(SurfaceError::Lost | SurfaceError::Outdated) => {
                render_surface.surface.configure(render_surface.device(), &render_surface.config);
                let Ok(frame) = render_surface.surface.get_current_texture() else { return };
                frame
            }
            Err(SurfaceError::Timeout | SurfaceError::Other) => return,
            Err(SurfaceError::OutOfMemory) => {
                eprintln!("Vello could not acquire a frame: GPU memory exhausted");
                return;
            }
        };
        let target = render_surface.target_texture_view();

        debug_timer!(timer, feature = "log_frame_times");

        // Regenerate the vello scene
        draw_fn(&mut VelloScenePainter {
            inner: &mut self.scene,
            renderer: Some(&mut state.renderer),
            custom_paint_sources: Some(&mut self.custom_paint_sources),
            splitter: Some(&mut self.splitter),
            uploads: Some(Uploads {
                textures: &mut self.image_textures,
                device: render_surface.device(),
                queue: render_surface.queue(),
            }),
        });
        timer.record_time("cmd");

        let (device, queue) = (render_surface.device(), render_surface.queue());
        let size = (render_surface.config.width, render_surface.config.height);
        let mut params = RenderParams {
            base_color: self.config.base_color,
            width: size.0,
            height: size.1,
            antialiasing_method: self.config.antialiasing_method,
        };
        let segments = std::mem::take(&mut self.splitter.segments);
        for (index, segment) in segments.iter().enumerate() {
            let glass = state.glass.get_or_insert_with(|| GlassRenderer::new(device));
            let view = if index == 0 { target.clone() } else { glass.overlay(device, size) };
            state
                .renderer
                .render_to_texture(device, queue, &segment.scene, &view, &params)
                .expect("failed to render to texture");
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Glass"),
            });
            if index > 0 {
                glass.composite(device, &mut encoder, &target, size);
            }
            glass.draw(device, &mut encoder, &target, size, &segment.glass);
            queue.submit([encoder.finish()]);
            params.base_color = Color::TRANSPARENT;
        }
        let view = match &mut state.glass {
            Some(glass) if !segments.is_empty() => glass.overlay(device, size),
            _ => target.clone(),
        };
        state
            .renderer
            .render_to_texture(device, queue, &self.scene, &view, &params)
            .expect("failed to render to texture");
        timer.record_time("render");

        let mut encoder = render_surface.device().create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Vello surface blit"),
        });
        if let Some(glass) = &state.glass
            && !segments.is_empty()
        {
            glass.composite(device, &mut encoder, &target, size);
        }
        state.blitter.copy(
            render_surface.device(),
            &mut encoder,
            &target,
            &frame.texture.create_view(&wgpu::TextureViewDescriptor::default()),
        );
        render_surface.queue().submit([encoder.finish()]);
        frame.present();
        if let (Some(probe), Some(render_start)) = (&mut self.frame_probe, render_start) {
            probe.presented(render_start);
        }
        timer.record_time("present");

        // The surface already limits frames in flight. Keep the event loop free for input.
        let _ = render_surface.device().poll(wgpu::PollType::Poll);

        timer.record_time("poll");
        timer.print_times("vello: ");

        // static COUNTER: AtomicU64 = AtomicU64::new(0);
        // println!("FRAME {}", COUNTER.fetch_add(1, atomic::Ordering::Relaxed));

        self.image_textures.end_frame(&mut state.renderer);

        // Empty the Vello scenes (memory optimisation)
        self.scene.reset();
        self.splitter.segments = segments;
        self.splitter.reset();
    }
}
