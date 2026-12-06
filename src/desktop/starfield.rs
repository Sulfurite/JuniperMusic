//! Black Cosmic Sky and the star half of Black Cosmic Motion by nlovx (MIT), ported from
//! nlovx/spicetify-cosmic@3d11d52 (cosmic-sky.js, cosmic-motion.js).
//! See assets/third-party/cosmic/LICENSE.
//!
//! `Sky` is cosmic-sky.js's `startSky` simulation with upstream's numbers: stars in three depth
//! layers that drift down-left and twinkle, now and then one flares and a small comet leaves it,
//! and every sky shares a drift speed and a beat pulse. Each frame becomes one instance per star
//! (plus one for the comet) that starfield.wgsl draws the way upstream's 2D canvas does.
//! `Motion` is cosmic-motion.js's "the sky follows the music" loop. The chrome CSS of both
//! extensions is in cosmic.css.

use super::{Ui, player::Player, shell};
use crate::lyrics::{Lyrics, LyricsContent};
use dioxus::native::{CustomPaintCtx, CustomPaintSource, DeviceHandle, TextureHandle, use_wgpu};
use dioxus::prelude::*;
use std::{
    cell::Cell,
    f32::consts::TAU,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

/// Upstream skips animation frames closer than 33 ms: ~30 fps is plenty for a slow sky.
const FRAME_INTERVAL: Duration = Duration::from_nanos(1_000_000_000 / 30);
/// Upstream rebuilds the stars 200 ms after the last resize event.
const RESIZE_DEBOUNCE: Duration = Duration::from_millis(200);
const TARGET_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// `.Root__top-container { background: #050505 }` behind upstream's transparent canvas.
const BACKGROUND: f64 = 5.0 / 255.0;

#[component]
pub(super) fn CosmicSky(enabled: bool, animated: bool, motion: bool, resizing: bool) -> Element {
    let player = use_context::<Ui>().player;
    let options = use_hook(|| Rc::new(Cell::new(SkyOptions::default())));
    let has_texture = use_signal(|| false);
    let id = use_wgpu({
        let options = Rc::clone(&options);
        move || Starfield::new(options, has_texture, player)
    });
    options.set(SkyOptions {
        enabled,
        animated,
        motion,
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
                style: "position:absolute;inset:0;width:100vw;height:100dvh;background:#050505;pointer-events:none;",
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
    /// Off when the user or the system asks for reduced motion: one still frame, as upstream.
    animated: bool,
    /// Black Cosmic Motion is on.
    motion: bool,
    resizing: bool,
}

struct Starfield {
    options: Rc<Cell<SkyOptions>>,
    has_texture: Signal<bool>,
    player: CopyValue<Player>,
    device: Option<DeviceHandle>,
    gpu: Option<Gpu>,
    sky: Option<Sky>,
    motion: Motion,
    last_frame: Option<Instant>,
    last_viewport: [f32; 2],
    last_options: SkyOptions,
    /// The latest logical size and when it last changed, for the resize debounce.
    pending_size: [f32; 2],
    size_changed: Instant,
}

impl Starfield {
    fn new(
        options: Rc<Cell<SkyOptions>>,
        has_texture: Signal<bool>,
        player: CopyValue<Player>,
    ) -> Self {
        Self {
            options,
            has_texture,
            player,
            device: None,
            gpu: None,
            sky: None,
            motion: Motion::default(),
            last_frame: None,
            last_viewport: [0.0; 2],
            last_options: SkyOptions::default(),
            pending_size: [0.0; 2],
            size_changed: Instant::now(),
        }
    }
}

impl CustomPaintSource for Starfield {
    fn resume(&mut self, device: &DeviceHandle) {
        if let Some(gpu) = self.gpu.take() {
            gpu.destroy();
        }
        self.device = Some(device.clone());
        self.last_frame = None;
    }

    fn suspend(&mut self) {
        if let Some(gpu) = self.gpu.take() {
            gpu.destroy();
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
            // Turning the sky back on starts a new one, as upstream's stop() and startSky() do.
            self.last_frame = None;
            self.sky = None;
            self.motion = Motion::default();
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
        if logical_size != self.pending_size {
            self.pending_size = logical_size;
            self.size_changed = now;
        }
        let sky = self.sky.get_or_insert_with(|| Sky::new(rand::random()));
        // A still sky has no later frame to finish a debounce in, so it rebuilds right away.
        let rebuild = sky.size != logical_size
            && (sky.stars.is_empty() || !animate || now - self.size_changed >= RESIZE_DEBOUNCE);
        if !(needs_texture
            || logical_size != self.last_viewport
            || tick
            || rebuild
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
        if rebuild {
            sky.resize(logical_size);
        }

        if tick && self.last_options.animated && !self.last_options.resizing {
            // Upstream clamps a frame to 100 ms, e.g. after the window was hidden.
            sky.update(elapsed.as_secs_f32().min(0.1));
            if options.motion {
                if let Ok(player) = self.player.try_peek() {
                    self.motion.follow(&listening(&player), sky);
                }
            } else {
                sky.target_speed = 1.0;
                self.motion = Motion::default();
            }
        }
        if !options.animated {
            sky.still();
            self.motion = Motion::default();
        }
        self.last_options = options;
        self.last_viewport = logical_size;
        self.last_frame = Some(now);

        let instances = sky.instances();
        let target = gpu.target.as_ref()?;
        gpu.draw(&target.view, logical_size, &instances);
        Some(target.handle.clone())
    }
}

/// What cosmic-motion.js reads from `Spicetify.Player` each frame.
struct Listening<'a> {
    track: Option<&'a str>,
    playing: bool,
    /// Milliseconds into the track.
    position: u64,
    /// Synced lyrics of the current track, the stand-in for Spotify's audio analysis.
    lyrics: Option<&'a Arc<Lyrics>>,
}

fn listening(player: &Player) -> Listening<'_> {
    Listening {
        track: player.settings.queue.current.as_ref().map(|track| track.id.as_str()),
        playing: player.playback_running(),
        position: player.position(),
        // Loaded only while the lyrics panel or stage is open, and reset with the track then.
        lyrics: player
            .lyrics
            .as_ref()
            .filter(|_| player.lyrics_open)
            .and_then(|lyrics| lyrics.as_ref().ok()),
    }
}

// ---- the sky (cosmic-sky.js) ----

/// Upstream's star count is `clamp(18, W * H / 11000, 220)`: also the bound of the instance buffer.
const MAX_STARS: usize = 220;
/// `nextComet = now + 4`: the first comet soon after start.
const FIRST_COMET: f32 = 4.0;
/// `beatStrength * exp(-(now - beatAt) / 170)`.
const BEAT_DECAY: f32 = 0.170;
/// How long a star flares before its comet leaves.
const COMET_DELAY: f32 = 0.28;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Star {
    x: f32,
    y: f32,
    depth: f32,
    r: f32,
    base: f32,
    tw: f32,
    ph: f32,
    vx: f32,
    vy: f32,
    /// 0 white, 1 blue, 2 warm.
    tint: u8,
    flare: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Comet {
    x: f32,
    y: f32,
    dx: f32,
    dy: f32,
    speed: f32,
    len: f32,
    life: f32,
    /// Seconds until a pending comet leaves its star, or the age of a flying one.
    age: f32,
}

struct Sky {
    rng: Rng,
    size: [f32; 2],
    stars: Vec<Star>,
    pending: Option<Comet>,
    comet: Option<Comet>,
    next_comet: f32,
    time: f32,
    speed: f32,
    /// 1 = normal drift, 0 = still; Cosmic Motion eases it to 0.12 while paused.
    target_speed: f32,
    beat_at: f32,
    beat_strength: f32,
}

impl Sky {
    fn new(seed: u64) -> Self {
        Self {
            rng: Rng(seed),
            size: [0.0; 2],
            stars: Vec::new(),
            pending: None,
            comet: None,
            next_comet: FIRST_COMET,
            time: 0.0,
            speed: 1.0,
            target_speed: 1.0,
            beat_at: -1e9,
            beat_strength: 0.0,
        }
    }

    fn resize(&mut self, size: [f32; 2]) {
        let [w, h] = size;
        self.size = size;
        let rng = &mut self.rng;
        self.stars = (0..star_count(size))
            .map(|_| {
                let depth = rng.next().powf(1.6); // many far stars, few near ones
                let x = rng.range(0.0, w);
                let y = rng.range(0.0, h);
                let tw = rng.range(0.4, 1.4);
                let ph = rng.range(0.0, TAU);
                let tint = if rng.next() < 0.12 {
                    1
                } else if rng.next() < 0.08 {
                    2
                } else {
                    0
                };
                Star {
                    x,
                    y,
                    depth,
                    r: 0.7 + depth * 1.1,
                    base: 0.5 + depth * 0.45,
                    tw,
                    ph,
                    vx: -(3.0 + depth * 13.0), // px/s, slow drift down-left
                    vy: 1.2 + depth * 5.0,
                    tint,
                    flare: 0.0,
                }
            })
            .collect();
    }

    fn spawn_comet(&mut self) {
        let [w, h] = self.size;
        let pool = self
            .stars
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                s.depth > 0.3 && s.x > 80.0 && s.x < w - 80.0 && s.y > 40.0 && s.y < h - 160.0
            })
            .map(|(index, _)| index)
            .collect::<Vec<_>>();
        if pool.is_empty() {
            return;
        }
        let index = pool[((self.rng.next() * pool.len() as f32) as usize).min(pool.len() - 1)];
        let star = &mut self.stars[index];
        star.flare = 1.0; // the star brightens first, the comet leaves a moment later
        let (x, y) = (star.x, star.y);
        let (sin, cos) = self.rng.range(24.0, 40.0).to_radians().sin_cos();
        self.pending = Some(Comet {
            x,
            y,
            dx: -cos,
            dy: sin,
            speed: self.rng.range(250.0, 340.0),
            len: self.rng.range(70.0, 110.0),
            life: self.rng.range(1.1, 1.5),
            age: COMET_DELAY,
        });
    }

    fn update(&mut self, dt: f32) {
        self.time += dt;
        let t = self.time;
        let [w, h] = self.size;
        self.speed += (self.target_speed - self.speed) * (dt * 2.5).min(1.0);
        for s in &mut self.stars {
            s.x += s.vx * dt * self.speed;
            s.y += s.vy * dt * self.speed;
            if s.x < -4.0 {
                s.x = w + 4.0;
                s.y = self.rng.range(0.0, h);
            }
            if s.y > h + 4.0 {
                s.y = -4.0;
                s.x = self.rng.range(0.0, w);
            }
            if s.flare > 0.0 {
                s.flare = (s.flare - dt * 1.1).max(0.0);
            }
        }
        if self.comet.is_none() && self.pending.is_none() && t > self.next_comet {
            self.spawn_comet();
            self.next_comet = t + self.rng.range(8.0, 18.0);
        }
        if let Some(pending) = &mut self.pending {
            pending.age -= dt;
            if pending.age <= 0.0 {
                self.comet = Some(Comet { age: 0.0, ..*pending });
                self.pending = None;
            }
        }
        if let Some(comet) = &mut self.comet {
            comet.age += dt;
            comet.x += comet.dx * comet.speed * dt;
            comet.y += comet.dy * comet.speed * dt;
            comet.speed *= 1.0 - 0.25 * dt;
            if comet.age >= comet.life {
                self.comet = None;
            }
        }
    }

    /// A brief brightening; Cosmic Motion fires it in time with the music.
    fn pulse(&mut self, strength: f32) {
        self.beat_at = self.time;
        self.beat_strength = strength.min(1.5);
    }

    fn beat(&self) -> f32 {
        self.beat_strength * (-(self.time - self.beat_at) / BEAT_DECAY).exp()
    }

    /// Reduced motion: upstream never starts the animation loop, so no comet, flare or pulse.
    fn still(&mut self) {
        self.pending = None;
        self.comet = None;
        self.beat_strength = 0.0;
        for star in &mut self.stars {
            star.flare = 0.0;
        }
    }

    /// Upstream's `draw()` as GPU instances: per star its position, core radius, opacity, glow
    /// radius, sparkle arm and tint; the comet last, so that it is drawn on top.
    fn instances(&self) -> Vec<Instance> {
        let t = self.time;
        let beat = self.beat();
        let mut instances = Vec::with_capacity(self.stars.len() + 1);
        for s in &self.stars {
            let tw = 0.78 + 0.22 * (t * s.tw + s.ph).sin();
            let a = (s.base * tw + s.flare * 0.6 + beat * (0.1 + s.depth * 0.45)).min(1.0);
            let core = s.r * (1.0 + s.flare * 0.6 + beat * 0.25 * s.depth);
            let (mut glow, mut sparkle) = (0.0, 0.0);
            if s.depth > 0.78 || s.flare > 0.0 || (beat > 0.25 && s.depth > 0.5) {
                // The 64 px glow sprite is drawn `r * 11 * (...)` wide.
                glow = s.r * 5.5 * (1.0 + s.flare * 1.2 + beat * 0.6);
                if tw > 0.97 || s.flare > 0.3 || (beat > 0.5 && s.depth > 0.78) {
                    // A little four-point sparkle at the peak.
                    sparkle = s.r * 4.5 * (1.0 + s.flare);
                }
            }
            instances.push([s.x, s.y, core, a, glow, sparkle, f32::from(s.tint), 0.0]);
        }
        if let Some(comet) = &self.comet {
            let p = comet.age / comet.life;
            let alpha = 0.55 * if p < 0.12 { p / 0.12 } else { (1.0 - p).powf(1.4) };
            let len = comet.len * (comet.age / 0.25).min(1.0);
            instances.push([comet.x, comet.y, comet.dx, comet.dy, len, alpha, 1.0, 1.0]);
        }
        instances
    }
}

fn star_count([width, height]: [f32; 2]) -> usize {
    (width * height / 11_000.0).round().clamp(18.0, MAX_STARS as f32) as usize
}

/// SplitMix64, so that tests can replay a sky.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 40) as f32 / 16_777_216.0
    }

    fn range(&mut self, a: f32, b: f32) -> f32 {
        a + self.next() * (b - a)
    }
}

// ---- the sky follows the music (cosmic-motion.js) ----

/// `setSpeed(playing ? 1 : 0.12)`.
const PAUSED_SPEED: f32 = 0.12;
/// Progress is read 40 ms ahead, so the flash lands with the sound.
const BEAT_LEAD_MS: f64 = 40.0;
/// A beat passed more than 140 ms ago is skipped, not flashed.
const BEAT_WINDOW_MS: f64 = 140.0;
/// Upstream marks a beat within 60 ms of a bar's start as the strong one.
const SAME_BEAT_MS: u64 = 60;
/// Syllables closer than this are one beat (at most 240 per minute), like Spotify's beat grid.
const MIN_BEAT_GAP_MS: u64 = 250;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Beat {
    t: f64,
    /// The first beat of a bar hits harder.
    strong: bool,
}

#[derive(Default)]
struct Motion {
    track: Option<String>,
    /// The lyrics the beats were taken from, by address.
    lyrics: Option<usize>,
    beats: Vec<Beat>,
    index: usize,
    last_position: f64,
}

impl Motion {
    /// One pass of upstream's loop: speed follows play/pause, a new track sends a comet, and
    /// every beat the playback passes makes the stars flash.
    fn follow(&mut self, now: &Listening<'_>, sky: &mut Sky) {
        sky.target_speed = if now.playing { 1.0 } else { PAUSED_SPEED };
        if now.track != self.track.as_deref() {
            self.track = now.track.map(str::to_owned);
            self.beats.clear();
            self.index = 0;
            self.lyrics = None;
            if self.track.is_some() {
                sky.spawn_comet(); // a comet for every new track
            }
        }
        // Spotify's beats come from `getAudioData`; Juniper has no audio analysis, so the beats
        // are the onsets of the synced lyrics: a line starts on a strong beat, a syllable on a beat.
        let lyrics = now.lyrics.map(|lyrics| Arc::as_ptr(lyrics) as usize);
        if self.track.is_some() && lyrics != self.lyrics {
            self.lyrics = lyrics;
            self.beats = now.lyrics.map_or_else(Vec::new, |lyrics| lyric_beats(lyrics));
            self.seek(now.position);
        }
        if !now.playing || self.beats.is_empty() {
            return;
        }
        let p = now.position as f64 + BEAT_LEAD_MS;
        if p < self.last_position - 300.0 || p > self.last_position + 1500.0 {
            self.seek(now.position); // a seek
        }
        self.last_position = p;
        while let Some(beat) = self.beats.get(self.index).filter(|beat| beat.t <= p) {
            self.index += 1;
            if p - beat.t < BEAT_WINDOW_MS {
                sky.pulse(if beat.strong { 1.1 } else { 0.5 });
            }
        }
    }

    fn seek(&mut self, position: u64) {
        let p = position as f64;
        self.index = self.beats.partition_point(|beat| beat.t < p - 30.0);
        self.last_position = p;
    }
}

fn lyric_beats(lyrics: &Lyrics) -> Vec<Beat> {
    let LyricsContent::Timed(lines) = &lyrics.content else {
        return Vec::new();
    };
    let mut onsets = lines
        .iter()
        .flat_map(|line| {
            std::iter::once((line.time, true))
                .chain(line.words.iter().map(|word| (word.time, false)))
        })
        .collect::<Vec<_>>();
    onsets.sort_unstable_by_key(|&(time, strong)| (time, !strong));
    let mut beats: Vec<(u64, bool)> = Vec::with_capacity(onsets.len());
    for (time, strong) in onsets {
        match beats.last_mut() {
            Some(last) if time - last.0 < SAME_BEAT_MS => last.1 |= strong,
            Some(last) if !strong && time - last.0 < MIN_BEAT_GAP_MS => {}
            _ => beats.push((time, strong)),
        }
    }
    beats
        .into_iter()
        .map(|(time, strong)| Beat {
            t: time as f64,
            strong,
        })
        .collect()
}

// ---- GPU ----

/// Star: x, y, core radius, opacity, glow radius, sparkle arm, tint, 0.
/// Comet: head x, y, direction x, y, tail length, opacity, 1 (blue glow), 1.
type Instance = [f32; 8];
const INSTANCE_SIZE: u64 = std::mem::size_of::<Instance>() as u64;
const MAX_INSTANCES: u64 = MAX_STARS as u64 + 1;
const INSTANCE_ATTRIBUTES: [wgpu::VertexAttribute; 2] =
    wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4];

fn backing_size(size: [u32; 2], scale: f64, max_dimension: u32) -> [u32; 2] {
    let [width, height] = size.map(f64::from);
    let ratio = (1.5 / scale)
        .min((2_000_000.0 / (width * height)).sqrt())
        .min(f64::from(max_dimension) / width.max(height))
        .min(1.0);
    [width, height].map(|dimension| (dimension * ratio).floor().max(1.0) as u32)
}

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::RenderPipeline,
    uniform: wgpu::Buffer,
    instances: wgpu::Buffer,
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
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: INSTANCE_SIZE,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &INSTANCE_ATTRIBUTES,
                }],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: TARGET_FORMAT,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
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
            label: Some("Black Cosmic Sky viewport"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let instances = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Black Cosmic Sky stars"),
            size: MAX_INSTANCES * INSTANCE_SIZE,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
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
            instances,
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

    fn draw(&self, view: &wgpu::TextureView, viewport: [f32; 2], instances: &[Instance]) {
        let instances = &instances[..instances.len().min(MAX_INSTANCES as usize)];
        let viewport = [viewport[0], viewport[1], 0.0, 0.0];
        self.queue
            .write_buffer(&self.uniform, 0, &to_bytes(viewport.iter()));
        if !instances.is_empty() {
            self.queue
                .write_buffer(&self.instances, 0, &to_bytes(instances.iter().flatten()));
        }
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
                            r: BACKGROUND,
                            g: BACKGROUND,
                            b: BACKGROUND,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
            });
            if !instances.is_empty() {
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, &self.bindings, &[]);
                pass.set_vertex_buffer(0, self.instances.slice(..));
                pass.draw(0..6, 0..instances.len() as u32);
            }
        }
        self.queue.submit(Some(encoder.finish()));
    }

    fn destroy(self) {
        if let Some(target) = self.target {
            target.texture.destroy();
        }
        self.instances.destroy();
        self.uniform.destroy();
    }
}

fn to_bytes<'a>(values: impl Iterator<Item = &'a f32>) -> Vec<u8> {
    values.flat_map(|value| value.to_le_bytes()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lyrics::{Line, Provider, Word};

    const DT: f32 = 1.0 / 30.0;

    fn sky(size: [f32; 2]) -> Sky {
        let mut sky = Sky::new(7);
        sky.resize(size);
        sky
    }

    fn run(sky: &mut Sky, seconds: f32) {
        for _ in 0..(seconds / DT).round() as usize {
            sky.update(DT);
        }
    }

    fn lyrics(lines: &[(u64, &[u64])]) -> Arc<Lyrics> {
        let lines = lines
            .iter()
            .map(|&(time, words)| Line {
                time,
                words: words
                    .iter()
                    .map(|&time| Word {
                        time,
                        ..Word::default()
                    })
                    .collect(),
                ..Line::default()
            })
            .collect();
        Arc::new(Lyrics::new(LyricsContent::Timed(lines), Provider::Unknown))
    }

    #[test]
    fn shader_is_valid_wgsl() {
        use wgpu::naga::{front::wgsl, valid};
        let module = wgsl::parse_str(include_str!("starfield.wgsl")).expect("parses");
        valid::Validator::new(valid::ValidationFlags::all(), valid::Capabilities::empty())
            .validate(&module)
            .expect("validates");
    }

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
    fn instance_buffer_holds_the_largest_sky() {
        assert_eq!(MAX_INSTANCES * INSTANCE_SIZE, 221 * 32);
        let mut sky = sky([7680.0, 4320.0]);
        sky.next_comet = 0.0;
        run(&mut sky, 0.5);
        assert!(sky.comet.is_some());
        assert_eq!(sky.instances().len() as u64, MAX_INSTANCES);
    }

    #[test]
    fn stars_follow_upstream_layers() {
        let sky = sky([3840.0, 2160.0]);
        assert_eq!(sky.stars.len(), 220);
        for s in &sky.stars {
            assert!((0.0..1.0).contains(&s.depth));
            assert!((0.0..3840.0).contains(&s.x) && (0.0..2160.0).contains(&s.y));
            assert!((s.r - (0.7 + s.depth * 1.1)).abs() < 1e-6);
            assert!((s.base - (0.5 + s.depth * 0.45)).abs() < 1e-6);
            assert!((0.4..1.4).contains(&s.tw) && (0.0..TAU).contains(&s.ph));
            assert_eq!([s.vx, s.vy], [-(3.0 + s.depth * 13.0), 1.2 + s.depth * 5.0]);
        }
        // depth = random ** 1.6: most stars are far.
        let far = sky.stars.iter().filter(|s| s.depth < 0.5).count();
        assert!(far > sky.stars.len() / 2, "{far}");
    }

    #[test]
    fn stars_drift_down_left_and_wrap_past_the_edge() {
        let mut sky = sky([400.0, 300.0]);
        let before = sky.stars[0];
        sky.update(0.1);
        let after = sky.stars[0];
        assert!((after.x - (before.x + before.vx * 0.1)).abs() < 1e-4);
        assert!((after.y - (before.y + before.vy * 0.1)).abs() < 1e-4);
        sky.stars[0].x = -3.9;
        sky.stars[1].y = 303.9;
        sky.update(0.1);
        assert_eq!(sky.stars[0].x, 404.0);
        assert_eq!(sky.stars[1].y, -4.0);
    }

    #[test]
    fn first_comet_flares_its_star_after_four_seconds() {
        let mut sky = sky([1280.0, 800.0]);
        while sky.pending.is_none() {
            assert!(sky.comet.is_none());
            sky.update(DT);
            assert!(sky.time < FIRST_COMET + 2.0 * DT, "no comet by {}", sky.time);
        }
        let spawned = sky.time;
        assert!(spawned > FIRST_COMET);
        assert!((spawned + 8.0..=spawned + 18.0).contains(&sky.next_comet));
        let pending = sky.pending.unwrap();
        let star = sky.stars.iter().find(|s| s.flare == 1.0).expect("a flaring star");
        assert!(star.depth > 0.3);
        assert!(pending.x > 80.0 && pending.x < 1200.0 && pending.y > 40.0 && pending.y < 640.0);
        assert!((250.0..340.0).contains(&pending.speed));
        assert!((70.0..110.0).contains(&pending.len));
        assert!((1.1..1.5).contains(&pending.life));
        let angle = pending.dy.atan2(-pending.dx).to_degrees();
        assert!((24.0..40.0).contains(&angle), "{angle}");

        // The star flares first and the comet leaves it 0.28 s later.
        while sky.comet.is_none() {
            sky.update(DT);
        }
        assert!((sky.time - spawned - COMET_DELAY).abs() <= DT);
        let comet = sky.comet.unwrap();
        assert!((comet.age - DT).abs() < 1e-6);
        assert!((comet.x - (pending.x + comet.dx * pending.speed * DT)).abs() < 1e-3);
    }

    #[test]
    fn comet_fades_in_slows_down_and_expires() {
        let mut sky = sky([1280.0, 800.0]);
        sky.spawn_comet();
        run(&mut sky, 0.3);
        let comet = sky.comet.expect("flying");
        let alpha = |sky: &Sky| sky.instances().last().map(|comet| comet[5]).unwrap();
        // Opacity ramps over the first 12 % of its life up to 0.55, then fades as (1 - p)^1.4.
        let early = alpha(&sky);
        assert!(early < 0.55 * 0.5, "{early}");
        run(&mut sky, 0.25);
        let peak = alpha(&sky);
        assert!(peak > early && peak <= 0.55);
        assert!(sky.comet.unwrap().speed < comet.speed);
        let tail = sky.instances().last().unwrap()[4];
        assert!((tail - comet.len).abs() < 1e-3, "full tail after 0.25 s");
        run(&mut sky, 1.5);
        assert!(sky.comet.is_none());
        assert!(sky.stars.iter().all(|s| s.flare == 0.0), "flares decay at 1.1/s");
    }

    #[test]
    fn mini_player_strip_has_no_room_for_comets() {
        let mut sky = sky([520.0, 92.0]);
        assert_eq!(sky.stars.len(), 18);
        sky.spawn_comet();
        run(&mut sky, 30.0);
        assert!(sky.pending.is_none() && sky.comet.is_none());
    }

    #[test]
    fn drift_speed_eases_toward_the_target() {
        let mut sky = sky([800.0, 600.0]);
        sky.target_speed = PAUSED_SPEED;
        sky.update(0.1);
        assert!((sky.speed - (1.0 - 0.88 * 0.25)).abs() < 1e-5);
        run(&mut sky, 3.0);
        assert!((sky.speed - PAUSED_SPEED).abs() < 0.01);
    }

    #[test]
    fn beat_pulse_brightens_and_decays() {
        let mut sky = sky([1280.0, 800.0]);
        let quiet = sky.instances();
        sky.pulse(2.0);
        assert_eq!(sky.beat(), 1.5, "capped");
        let lit = sky.instances();
        for (quiet, lit) in quiet.iter().zip(&lit) {
            assert!(lit[3] >= quiet[3] && lit[2] >= quiet[2]);
        }
        // Near stars glow and sparkle on a strong beat.
        assert!(lit.iter().zip(&sky.stars).all(|(i, s)| s.depth <= 0.5 || i[4] > 0.0));
        sky.update(BEAT_DECAY);
        assert!((sky.beat() - 1.5 / std::f32::consts::E).abs() < 1e-3);
        sky.update(2.0);
        assert!(sky.beat() < 1e-4);
    }

    #[test]
    fn far_stars_only_glow_when_lit() {
        let sky = sky([1280.0, 800.0]);
        for (instance, star) in sky.instances().iter().zip(&sky.stars) {
            assert_eq!(instance[4] > 0.0, star.depth > 0.78);
            assert!(instance[3] <= 1.0);
            if instance[5] > 0.0 {
                assert!((instance[5] - star.r * 4.5).abs() < 1e-5);
            }
        }
    }

    #[test]
    fn reduced_motion_keeps_a_still_sky() {
        let mut sky = sky([1280.0, 800.0]);
        sky.spawn_comet();
        sky.pulse(1.0);
        sky.still();
        assert!(sky.pending.is_none() && sky.beat() == 0.0);
        assert_eq!(sky.instances().len(), sky.stars.len());
    }

    #[test]
    fn motion_slows_the_sky_on_pause_and_sends_a_comet_per_track() {
        let mut sky = sky([1280.0, 800.0]);
        let mut motion = Motion::default();
        let mut now = Listening {
            track: Some("1"),
            playing: false,
            position: 0,
            lyrics: None,
        };
        motion.follow(&now, &mut sky);
        assert_eq!(sky.target_speed, PAUSED_SPEED);
        assert!(sky.pending.is_some(), "comet for the first track");
        sky.pending = None;
        now.playing = true;
        motion.follow(&now, &mut sky);
        assert_eq!(sky.target_speed, 1.0);
        assert!(sky.pending.is_none(), "same track, no comet");
        now.track = Some("2");
        motion.follow(&now, &mut sky);
        assert!(sky.pending.is_some());
    }

    #[test]
    fn lyric_onsets_become_beats() {
        let beats = lyric_beats(&lyrics(&[
            (1000, &[1000, 1100, 1400, 1500, 1900]),
            (2030, &[2030, 2200, 2300]),
        ]));
        let beats = beats.iter().map(|b| (b.t as u64, b.strong)).collect::<Vec<_>>();
        assert_eq!(
            beats,
            [(1000, true), (1400, false), (1900, false), (2030, true), (2300, false)]
        );
        let plain = Lyrics::new(LyricsContent::Plain("la".into()), Provider::Unknown);
        assert!(lyric_beats(&plain).is_empty());
    }

    #[test]
    fn beats_pulse_in_time_and_seeks_skip_ahead() {
        let mut sky = sky([1280.0, 800.0]);
        let mut motion = Motion::default();
        let words = lyrics(&[(1000, &[1000, 1500]), (60_000, &[60_000])]);
        let mut now = Listening {
            track: Some("1"),
            playing: true,
            position: 900,
            lyrics: Some(&words),
        };
        motion.follow(&now, &mut sky);
        assert_eq!(motion.beats.len(), 3);
        assert_eq!(sky.beat(), 0.0);
        // 40 ms ahead: the line's strong beat at 1000 ms fires at 960 ms.
        now.position = 960;
        motion.follow(&now, &mut sky);
        assert!((sky.beat() - 1.1).abs() < 1e-6);
        now.position = 1470;
        motion.follow(&now, &mut sky);
        assert!((sky.beat() - 0.5).abs() < 1e-6);
        // Paused: no beats.
        sky.update(1.0);
        now.playing = false;
        now.position = 59_990;
        motion.follow(&now, &mut sky);
        assert!(sky.beat() < 0.01);
        // A seek lands just before the next beat, which then fires once.
        now.playing = true;
        now.position = 59_900;
        motion.follow(&now, &mut sky);
        assert!(sky.beat() < 0.01);
        now.position = 59_970;
        motion.follow(&now, &mut sky);
        assert!((sky.beat() - 1.1).abs() < 1e-6);
        assert_eq!(motion.index, 3);
    }
}
