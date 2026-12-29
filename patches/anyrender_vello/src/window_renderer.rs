// Modified by JuniperMusic to release textures when a custom paint source is unmounted, and to
// recover the GPU surface/device after frames stop reaching the screen (see `health`).
use anyrender::{WindowHandle, WindowRenderer};
use debug_timer::debug_timer;
use peniko::Color;
use rustc_hash::FxHashMap;

use crate::image_cache::{ImageTextures, Uploads};
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, atomic::{self, AtomicBool, AtomicU64}},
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

/// Coordination between the application event loop and the Vello renderer behind dioxus-native.
pub mod health {
    use std::{
        sync::{
            OnceLock,
            atomic::{AtomicBool, Ordering},
        },
        time::{Duration, Instant},
    };

    /// Frames in a row that may fail before the GPU state is rebuilt.
    pub const MAX_FAILURES: u32 = 8;
    /// How long a rebuild is left to work before another one is attempted.
    pub const RESET_PAUSE: Duration = Duration::from_secs(3);
    /// Minimum spacing between automatic suboptimal-swapchain reconfigures.
    pub const SUBOPTIMAL_COOLDOWN: Duration = Duration::from_secs(1);

    pub(super) static RESET: AtomicBool = AtomicBool::new(false);
    pub(super) static REFRESH: AtomicBool = AtomicBool::new(false);
    pub(super) static BROKEN: AtomicBool = AtomicBool::new(false);
    static LOG: OnceLock<fn(String)> = OnceLock::new();

    /// Throw the GPU device away and start over at the next frame.
    pub fn request_reset() {
        RESET.store(true, Ordering::Relaxed);
    }

    /// Reconfigure the window's swapchain at the next frame (e.g. after returning from a game).
    pub fn request_refresh() {
        REFRESH.store(true, Ordering::Relaxed);
    }

    /// True while the last frame or resume failed: the event loop keeps retrying periodically.
    pub fn broken() -> bool {
        BROKEN.load(Ordering::Relaxed)
    }

    pub fn set_logger(log: fn(String)) {
        let _ = LOG.set(log);
    }

    pub(super) fn log(message: String) {
        match LOG.get() {
            Some(log) => log(message),
            None => eprintln!("{message}"),
        }
    }

    /// Maintenance step chosen before rendering a frame.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum RecoveryAction {
        None,
        Refresh,
        Reset,
    }

    /// Tracks consecutive frame failures, reset cooldowns, and suboptimal swapchain bursts.
    #[derive(Clone, Debug, Default)]
    pub struct RecoveryTracker {
        failures: u32,
        last_reset: Option<Instant>,
        last_suboptimal: Option<Instant>,
    }

    impl RecoveryTracker {
        pub fn failures(&self) -> u32 {
            self.failures
        }

        /// Decides whether the renderer should rebuild the GPU device, reconfigure the swapchain,
        /// or continue rendering normally.
        pub fn decide(
            &self,
            now: Instant,
            active: bool,
            asked_reset: bool,
            asked_refresh: bool,
            device_lost: bool,
            health_broken: bool,
        ) -> RecoveryAction {
            let broken = device_lost
                || self.failures >= MAX_FAILURES
                || (asked_refresh && self.failures > 0)
                || (health_broken && !active);
            let rested = self
                .last_reset
                .is_none_or(|at| now.saturating_duration_since(at) >= RESET_PAUSE);
            if asked_reset || (broken && rested) {
                RecoveryAction::Reset
            } else if asked_refresh && active {
                RecoveryAction::Refresh
            } else {
                RecoveryAction::None
            }
        }

        pub fn note_reset(&mut self, now: Instant, succeeded: bool) {
            self.last_reset = Some(now);
            if succeeded {
                self.failures = 0;
                self.last_suboptimal = None;
            }
        }

        /// Records a failed frame and returns the prior consecutive failure count.
        pub fn note_failure(&mut self) -> u32 {
            let previous = self.failures;
            self.failures = self.failures.saturating_add(1);
            previous
        }

        /// Records a presented frame and returns how many consecutive failures preceded it.
        pub fn note_present(&mut self) -> u32 {
            std::mem::replace(&mut self.failures, 0)
        }

        /// Allows reconfiguring a suboptimal swapchain immediately, while rate-limiting drivers
        /// that permanently report `suboptimal`.
        pub fn should_reconfigure_suboptimal(&mut self, now: Instant) -> bool {
            if self
                .last_suboptimal
                .is_none_or(|at| now.saturating_duration_since(at) >= SUBOPTIMAL_COOLDOWN)
            {
                self.last_suboptimal = Some(now);
                true
            } else {
                false
            }
        }

        pub fn note_optimal(&mut self) {
            self.last_suboptimal = None;
        }
    }
}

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

    size: (u32, u32),
    /// Set by the current device's callbacks; each device gets its own flag.
    lost: Arc<AtomicBool>,
    recovery: health::RecoveryTracker,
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
            size: (0, 0),
            lost: Arc::default(),
            recovery: health::RecoveryTracker::default(),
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

impl VelloWindowRenderer {
    /// Sets up the GPU device and surface for the window. Returns `false` if left suspended.
    fn try_resume(&mut self, window_handle: Arc<dyn WindowHandle>, width: u32, height: u32) -> bool {
        // Some drivers report a lost device by unwinding during setup.
        catch_unwind(AssertUnwindSafe(|| self.set_up(window_handle, width, height)))
            .unwrap_or_else(|_| {
                self.render_state = RenderState::Suspended;
                self.failed("GPU setup panicked");
                false
            })
    }

    fn set_up(&mut self, window_handle: Arc<dyn WindowHandle>, width: u32, height: u32) -> bool {
        self.window_handle = Some(window_handle.clone());
        if width == 0 || height == 0 {
            health::BROKEN.store(true, atomic::Ordering::Relaxed);
            return false;
        }
        self.size = (width, height);
        // Create wgpu_context::SurfaceRenderer
        let surface = pollster::block_on(self.wgpu_context.create_surface(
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
        ));
        let render_surface = match surface {
            Ok(surface) => surface,
            Err(error) => {
                health::log(format!("could not create the window surface: {error:?}"));
                health::BROKEN.store(true, atomic::Ordering::Relaxed);
                return false;
            }
        };

        // A lost or exhausted device is reported here; unhandled, an error would abort the app.
        self.lost = Arc::default();
        let lost = self.lost.clone();
        render_surface.device().set_device_lost_callback(move |reason, message| {
            if reason == wgpu::DeviceLostReason::Destroyed {
                return;
            }
            health::log(format!("GPU device lost ({reason:?}): {message}"));
            lost.store(true, atomic::Ordering::Relaxed);
            health::BROKEN.store(true, atomic::Ordering::Relaxed);
        });
        let lost = self.lost.clone();
        let reported = AtomicU64::new(0);
        render_surface.device().on_uncaptured_error(Box::new(move |error| {
            if reported.fetch_add(1, atomic::Ordering::Relaxed) < 8 {
                health::log(format!("GPU error: {error}"));
            }
            if matches!(error, wgpu::Error::OutOfMemory { .. }) {
                lost.store(true, atomic::Ordering::Relaxed);
                health::BROKEN.store(true, atomic::Ordering::Relaxed);
            }
        }));

        // Create vello::Renderer
        let renderer = match VelloRenderer::new(
            render_surface.device(),
            RendererOptions {
                antialiasing_support: AaSupport::all(),
                use_cpu: false,
                num_init_threads: DEFAULT_THREADS,
                // TODO: add pipeline cache
                pipeline_cache: None,
            },
        ) {
            Ok(renderer) => renderer,
            Err(error) => {
                health::log(format!("could not create the renderer: {error}"));
                health::BROKEN.store(true, atomic::Ordering::Relaxed);
                return false;
            }
        };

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
        self.render_state = RenderState::Active(ActiveRenderState {
            renderer,
            render_surface,
            blitter,
            glass: None,
        });
        health::BROKEN.store(false, atomic::Ordering::Relaxed);
        true
    }

    /// Rebuilds the GPU device or reconfigures the swapchain when requested or after failures.
    fn maintain(&mut self) {
        let now = Instant::now();
        let asked = health::RESET.swap(false, atomic::Ordering::Relaxed);
        let refresh = health::REFRESH.swap(false, atomic::Ordering::Relaxed);
        let device_lost = self.lost.load(atomic::Ordering::Relaxed);
        let action = self.recovery.decide(
            now,
            self.is_active(),
            asked,
            refresh,
            device_lost,
            health::broken(),
        );
        match action {
            health::RecoveryAction::Reset => {
                let (width, height) = self.size;
                if width == 0 || height == 0 {
                    return;
                }
                let Some(window) = self.window_handle.clone() else {
                    return;
                };
                health::log(format!(
                    "rebuilding the renderer (asked: {asked}, lost: {device_lost}, failed frames: {})",
                    self.recovery.failures(),
                ));
                self.suspend();
                self.wgpu_context.device_pool.clear();
                let rebuilt = self.try_resume(window, width, height);
                self.recovery.note_reset(now, rebuilt);
                if rebuilt {
                    health::log("renderer rebuilt".into());
                }
            }
            health::RecoveryAction::Refresh => {
                if let RenderState::Active(state) = &self.render_state {
                    let surface = &state.render_surface;
                    surface.surface.configure(surface.device(), &surface.config);
                }
            }
            health::RecoveryAction::None => {}
        }
    }

    fn failed(&mut self, why: &str) {
        if self.recovery.note_failure() == 0 {
            health::log(format!("a frame did not reach the screen: {why}"));
        }
        health::BROKEN.store(true, atomic::Ordering::Relaxed);
        // What the frame recorded is dropped, or the next one would draw it twice.
        self.scene.reset();
        self.splitter.segments.clear();
        self.splitter.reset();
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
        if !self.try_resume(window_handle, width, height) && width != 0 && height != 0 {
            self.recovery.note_reset(Instant::now(), false);
        }
    }

    fn suspend(&mut self) {
        // Suspend custom paint sources
        for source in self.custom_paint_sources.values_mut() {
            source.source.suspend();
            source.textures.clear();
        }

        self.image_textures.clear();
        self.lost = Arc::default();
        // Set state to Suspended
        self.render_state = RenderState::Suspended;
    }

    fn set_size(&mut self, width: u32, height: u32) {
        if width != 0 && height != 0 {
            self.size = (width, height);
        }
        if width != 0 && height != 0
            && let RenderState::Active(state) = &mut self.render_state
            && (state.render_surface.config.width, state.render_surface.config.height) != (width, height)
        {
            if catch_unwind(AssertUnwindSafe(|| state.render_surface.resize(width, height))).is_err() {
                self.lost.store(true, atomic::Ordering::Relaxed);
                self.failed("surface resize panicked");
            }
        };
    }

    fn render<F: FnOnce(&mut Self::ScenePainter<'_>)>(&mut self, draw_fn: F) {
        if catch_unwind(AssertUnwindSafe(|| self.draw_frame(draw_fn))).is_err() {
            // Discard the partially recorded frame and request a device rebuild.
            self.lost.store(true, atomic::Ordering::Relaxed);
            self.scene = VelloScene::new();
            self.splitter = Splitter::default();
            self.failed("rendering panicked");
        }
    }
}

impl VelloWindowRenderer {
    fn draw_frame<F: FnOnce(&mut <Self as WindowRenderer>::ScenePainter<'_>)>(&mut self, draw_fn: F) {
        let render_start = self.frame_probe.as_ref().map(|_| Instant::now());
        self.maintain();
        let RenderState::Active(state) = &mut self.render_state else {
            return;
        };

        let render_surface = &state.render_surface;
        let frame = match render_surface.surface.get_current_texture() {
            Ok(frame) if !frame.suboptimal => {
                self.recovery.note_optimal();
                frame
            }
            Ok(frame) => {
                if self.recovery.should_reconfigure_suboptimal(Instant::now()) {
                    drop(frame);
                    health::log("swapchain suboptimal; reconfiguring surface".into());
                    render_surface.surface.configure(render_surface.device(), &render_surface.config);
                    match render_surface.surface.get_current_texture() {
                        Ok(frame) => frame,
                        Err(error) => {
                            return self.failed(&format!("suboptimal swapchain recovery failed: {error}"));
                        }
                    }
                } else {
                    frame
                }
            }
            Err(SurfaceError::Lost | SurfaceError::Outdated) => {
                render_surface.surface.configure(render_surface.device(), &render_surface.config);
                match render_surface.surface.get_current_texture() {
                    Ok(frame) => frame,
                    Err(error) => return self.failed(&format!("the swapchain was lost: {error}")),
                }
            }
            Err(error @ (SurfaceError::Timeout | SurfaceError::Other | SurfaceError::OutOfMemory)) => {
                return self.failed(&error.to_string());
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
            if let Err(error) = state
                .renderer
                .render_to_texture(device, queue, &segment.scene, &view, &params)
            {
                return self.failed(&error.to_string());
            }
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
        if let Err(error) = state
            .renderer
            .render_to_texture(device, queue, &self.scene, &view, &params)
        {
            return self.failed(&error.to_string());
        }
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
        let recovered = self.recovery.note_present();
        let was_broken = health::BROKEN.swap(false, atomic::Ordering::Relaxed);
        if recovered > 0 || was_broken {
            health::log(format!("renderer recovered after {recovered} failed frame(s)"));
        }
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

#[test]
fn unwind_in_frame_discards_frame_and_requests_recovery() {
    // Drop the frame callback while suspended, so the test needs no window or GPU.
    struct SimulatedFault;
    impl Drop for SimulatedFault {
        fn drop(&mut self) { panic!("simulated renderer failure"); }
    }
    let mut renderer = VelloWindowRenderer::new();
    let fault = SimulatedFault;
    renderer.render(move |_| drop(fault));
    assert!(health::broken());
    assert!(renderer.lost.load(atomic::Ordering::Relaxed));
    assert_eq!(renderer.recovery.failures(), 1);
    renderer.render(|_| {});
}
