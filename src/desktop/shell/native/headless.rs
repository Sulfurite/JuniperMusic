use super::*;
use blitz_dom::Document;
use blitz_traits::events::{
    BlitzKeyEvent, BlitzMouseButtonEvent, KeyState, MouseEventButton, MouseEventButtons, UiEvent,
};
use blitz_traits::shell::{ColorScheme, Viewport};
use dioxus::html::{Code, Location};
use vello::{kurbo, peniko};

thread_local! {
    static REQUESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static SENT: RefCell<Vec<Action>> = const { RefCell::new(Vec::new()) };
}

pub(super) fn record(action: Action) {
    SENT.with_borrow_mut(|sent| sent.push(action));
}

fn pack([width, height]: [u32; 2]) -> u64 {
    u64::from(width) << 32 | u64::from(height)
}

fn unpack(size: u64) -> [u32; 2] {
    [(size >> 32) as u32, size as u32]
}

/// The winit window of a `Window`; a headless test has none and answers with its own
/// size and state. Anything not covered here panics headless (see `Deref`).
#[derive(Clone)]
pub(in crate::desktop) struct NativeWindow {
    window: Option<Arc<winit::window::Window>>,
    size: Arc<std::sync::atomic::AtomicU64>,
}

impl From<Arc<winit::window::Window>> for NativeWindow {
    fn from(window: Arc<winit::window::Window>) -> Self {
        Self { window: Some(window), size: Default::default() }
    }
}

impl std::ops::Deref for NativeWindow {
    type Target = winit::window::Window;

    fn deref(&self) -> &Self::Target {
        self.window.as_deref().expect("a headless test has no winit window")
    }
}

impl NativeWindow {
    fn headless(width: u32, height: u32) -> Self {
        Self { window: None, size: Arc::new(pack([width, height]).into()) }
    }

    fn headless_size(&self) -> [u32; 2] {
        unpack(self.size.load(std::sync::atomic::Ordering::Relaxed))
    }

    pub(super) fn drag_window(&self) -> Result<(), winit::error::ExternalError> {
        self.window.as_ref().map_or(Ok(()), |window| window.drag_window())
    }

    pub(super) fn set_minimized(&self, minimized: bool) {
        if let Some(window) = &self.window {
            window.set_minimized(minimized);
        }
    }

    pub(super) fn set_maximized(&self, maximized: bool) {
        if let Some(window) = &self.window {
            window.set_maximized(maximized);
        }
    }

    pub(super) fn is_maximized(&self) -> bool {
        self.window.as_ref().is_some_and(|window| window.is_maximized())
    }

    pub(super) fn set_fullscreen(&self, fullscreen: Option<Fullscreen>) {
        if let Some(window) = &self.window {
            window.set_fullscreen(fullscreen);
        }
    }

    pub(super) fn fullscreen(&self) -> Option<Fullscreen> {
        self.window.as_ref().and_then(|window| window.fullscreen())
    }

    pub(super) fn set_window_level(&self, level: WindowLevel) {
        if let Some(window) = &self.window {
            window.set_window_level(level);
        }
    }

    pub(super) fn request_inner_size(&self, size: LogicalSize<f32>) -> Option<winit::dpi::PhysicalSize<u32>> {
        if let Some(window) = &self.window {
            return window.request_inner_size(size);
        }
        let size = [size.width.max(1.0) as u32, size.height.max(1.0) as u32];
        self.size.store(pack(size), std::sync::atomic::Ordering::Relaxed);
        None
    }

    pub(super) fn set_min_inner_size(&self, size: Option<LogicalSize<f32>>) {
        if let Some(window) = &self.window {
            window.set_min_inner_size(size);
        }
    }

    pub(super) fn is_minimized(&self) -> Option<bool> {
        self.window.as_ref().map_or(Some(false), |window| window.is_minimized())
    }

    pub(super) fn inner_size(&self) -> winit::dpi::PhysicalSize<u32> {
        self.window.as_ref().map_or_else(
            || {
                let [width, height] = self.headless_size();
                winit::dpi::PhysicalSize::new(width, height)
            },
            |window| window.inner_size(),
        )
    }

    pub(super) fn scale_factor(&self) -> f64 {
        self.window.as_ref().map_or(1.0, |window| window.scale_factor())
    }

    pub(super) fn set_visible(&self, visible: bool) {
        if let Some(window) = &self.window {
            window.set_visible(visible);
        }
    }

    pub(super) fn focus_window(&self) {
        if let Some(window) = &self.window {
            window.focus_window();
        }
    }

    pub(super) fn request_redraw(&self) {
        if let Some(window) = &self.window {
            window.request_redraw();
        } else {
            REQUESTED.set(true);
        }
    }

    pub(super) fn id(&self) -> WindowId {
        self.window.as_ref().map_or(WindowId::dummy(), |window| window.id())
    }

    #[cfg(windows)]
    pub(super) fn window_handle(
        &self,
    ) -> Result<winit::raw_window_handle::WindowHandle<'_>, winit::raw_window_handle::HandleError> {
        use winit::raw_window_handle::{HandleError, HasWindowHandle};
        self.window.as_ref().map_or(Err(HandleError::Unavailable), |window| window.window_handle())
    }
}

/// The event loop proxy of a `Window`; headless, the actions go to `record`.
#[derive(Clone)]
pub(in crate::desktop) struct WindowProxy(Option<EventLoopProxy<BlitzShellEvent>>);

impl From<EventLoopProxy<BlitzShellEvent>> for WindowProxy {
    fn from(proxy: EventLoopProxy<BlitzShellEvent>) -> Self {
        Self(Some(proxy))
    }
}

impl WindowProxy {
    pub(super) fn send_event(
        &self,
        event: BlitzShellEvent,
    ) -> Result<(), winit::event_loop::EventLoopClosed<BlitzShellEvent>> {
        if let Some(proxy) = &self.0 {
            return proxy.send_event(event);
        }
        if let BlitzShellEvent::Embedder(event) = event
            && let Ok(action) = event.downcast::<WindowAction>()
            && let Ok(action) = Arc::try_unwrap(action)
        {
            record(action.action);
        }
        Ok(())
    }
}

pub(in crate::desktop) struct Headless {
    doc: DioxusDocument,
    returned_focus: Option<(usize, u64)>,
    window: Window,
    size: [u32; 2],
    closed: bool,
    loaded: Arc<Mutex<Vec<blitz_dom::net::Resource>>>,
    /// Whether artwork is served; see [`Headless::serve_artwork`].
    artwork: Arc<std::sync::atomic::AtomicBool>,
    /// The animation clock in seconds: it stands still unless a test moves it on.
    clock: f64,
}

/// What painting one frame gave the painter: draw calls and glyphs (see `Headless::paint`).
#[derive(Clone, Copy, Debug, Default)]
pub(in crate::desktop) struct PaintCount {
    pub(in crate::desktop) fills: usize,
    pub(in crate::desktop) strokes: usize,
    pub(in crate::desktop) layers: usize,
    pub(in crate::desktop) shadows: usize,
    pub(in crate::desktop) glyph_runs: usize,
    pub(in crate::desktop) glyphs: usize,
}

impl PaintCount {
    /// Every command a GPU scene would have to encode.
    pub(in crate::desktop) fn commands(&self) -> usize {
        self.fills + self.strokes + self.layers + self.shadows + self.glyph_runs
    }
}

/// A painter that only counts what it is given, so a benchmark sees what building a frame's
/// scene costs before Vello encodes it, without rasterising.
impl anyrender::PaintScene for PaintCount {
    fn reset(&mut self) {
        *self = Self::default();
    }

    fn push_layer(
        &mut self,
        _blend: impl Into<vello::peniko::BlendMode>,
        _alpha: f32,
        _transform: vello::kurbo::Affine,
        _clip: &impl vello::kurbo::Shape,
    ) {
        self.layers += 1;
    }

    fn pop_layer(&mut self) {}

    fn stroke<'a>(
        &mut self,
        _style: &vello::kurbo::Stroke,
        _transform: vello::kurbo::Affine,
        _brush: impl Into<anyrender::PaintRef<'a>>,
        _brush_transform: Option<vello::kurbo::Affine>,
        _shape: &impl vello::kurbo::Shape,
    ) {
        self.strokes += 1;
    }

    fn fill<'a>(
        &mut self,
        _style: vello::peniko::Fill,
        _transform: vello::kurbo::Affine,
        _brush: impl Into<anyrender::PaintRef<'a>>,
        _brush_transform: Option<vello::kurbo::Affine>,
        _shape: &impl vello::kurbo::Shape,
    ) {
        self.fills += 1;
    }

    fn draw_glyphs<'a, 's: 'a>(
        &'s mut self,
        _font: &'a vello::peniko::FontData,
        _font_size: f32,
        _hint: bool,
        _normalized_coords: &'a [anyrender::NormalizedCoord],
        _style: impl Into<vello::peniko::StyleRef<'a>>,
        _brush: impl Into<anyrender::PaintRef<'a>>,
        _brush_alpha: f32,
        _transform: vello::kurbo::Affine,
        _glyph_transform: Option<vello::kurbo::Affine>,
        glyphs: impl Iterator<Item = anyrender::Glyph>,
    ) {
        self.glyph_runs += 1;
        self.glyphs += glyphs.count();
    }

    fn draw_box_shadow(
        &mut self,
        _transform: vello::kurbo::Affine,
        _rect: vello::kurbo::Rect,
        _brush: vello::peniko::Color,
        _radius: f64,
        _std_dev: f64,
    ) {
        self.shadows += 1;
    }
}

/// Serves the pictures bundled with the app at once, and for every artwork address the app
/// would fetch, [`Headless::photo`] as a PNG, so screenshots show pictures; nothing is
/// fetched from the network.
struct Embedded(Arc<Mutex<Vec<blitz_dom::net::Resource>>>, Arc<std::sync::atomic::AtomicBool>);

/// The side of the photo served for artwork of `pixels`: big enough for a full-width
/// portrait to look like a photo, small enough to generate quickly.
fn photo_side(pixels: u32) -> u32 {
    pixels.clamp(32, 640)
}

/// [`Headless::photo`] of each side, encoded once.
fn photo_png(side: u32) -> blitz_traits::net::Bytes {
    static CACHE: Mutex<Vec<(u32, blitz_traits::net::Bytes)>> = Mutex::new(Vec::new());
    let mut cache = CACHE.lock().unwrap();
    if let Some((_, bytes)) = cache.iter().find(|(cached, _)| *cached == side) {
        return bytes.clone();
    }
    let mut png = Vec::new();
    Headless::photo(side)
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .expect("PNG of the test photo");
    let bytes = blitz_traits::net::Bytes::from(png);
    cache.push((side, bytes.clone()));
    bytes
}

impl blitz_traits::net::NetProvider<blitz_dom::net::Resource> for Embedded {
    fn fetch(
        &self,
        doc_id: usize,
        request: blitz_traits::net::Request,
        handler: blitz_traits::net::BoxedHandler<blitz_dom::net::Resource>,
    ) {
        let artwork = self.1.load(std::sync::atomic::Ordering::Relaxed);
        let Some(bytes) = super::super::resources::embedded(&request.url).or_else(|| {
            let pixels = super::super::resources::artwork_pixels(&request.url).filter(|_| artwork)?;
            Some(photo_png(photo_side(pixels)))
        }) else {
            return;
        };
        let loaded = self.0.clone();
        handler.bytes(doc_id, bytes, Arc::new(move |_, result| {
            if let Ok(resource) = result {
                loaded.lock().unwrap().push(resource);
            }
        }));
    }
}

/// A painter that keeps only the samplers of the pictures it fills.
struct Pictures(Vec<vello::peniko::ImageSampler>);

impl anyrender::PaintScene for Pictures {
    fn reset(&mut self) {
        self.0.clear();
    }

    fn push_layer(&mut self, _: impl Into<peniko::BlendMode>, _: f32, _: kurbo::Affine, _: &impl kurbo::Shape) {}

    fn pop_layer(&mut self) {}

    fn stroke<'a>(
        &mut self,
        _: &kurbo::Stroke,
        _: kurbo::Affine,
        _: impl Into<anyrender::PaintRef<'a>>,
        _: Option<kurbo::Affine>,
        _: &impl kurbo::Shape,
    ) {
    }

    fn fill<'a>(
        &mut self,
        _: peniko::Fill,
        _: kurbo::Affine,
        brush: impl Into<anyrender::PaintRef<'a>>,
        _: Option<kurbo::Affine>,
        _: &impl kurbo::Shape,
    ) {
        if let anyrender::Paint::Image(picture) = brush.into() {
            self.0.push(picture.sampler);
        }
    }

    fn draw_glyphs<'a, 's: 'a>(
        &'s mut self,
        _: &'a peniko::FontData,
        _: f32,
        _: bool,
        _: &'a [anyrender::NormalizedCoord],
        _: impl Into<peniko::StyleRef<'a>>,
        _: impl Into<anyrender::PaintRef<'a>>,
        _: f32,
        _: kurbo::Affine,
        _: Option<kurbo::Affine>,
        _: impl Iterator<Item = anyrender::Glyph>,
    ) {
    }

    fn draw_box_shadow(&mut self, _: kurbo::Affine, _: kurbo::Rect, _: peniko::Color, _: f64, _: f64) {}
}

impl Headless {
    /// The photo a headless window shows for every artwork, `side` pixels square: a light
    /// sky over warm sand, a bright subject in the middle and a little grain, so a dark band,
    /// a placeholder or a cut edge over it shows in the pixels.
    pub(in crate::desktop) fn photo(side: u32) -> image::RgbaImage {
        let mix = |a: [f32; 3], b: [f32; 3], t: f32| [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t);
        let side_f = side as f32;
        image::RgbaImage::from_fn(side, side, |x, y| {
            let (u, v) = ((x as f32 + 0.5) / side_f, (y as f32 + 0.5) / side_f);
            let sky = mix([168.0, 200.0, 236.0], [232.0, 186.0, 136.0], v);
            let distance = ((u - 0.5).powi(2) + (v - 0.45).powi(2)).sqrt();
            let subject = ((0.30 - distance) / 0.06).clamp(0.0, 1.0);
            let colour = mix(sky, [238.0, 204.0, 178.0], subject * subject * (3.0 - 2.0 * subject));
            let grain = (x.wrapping_mul(73_856_093) ^ y.wrapping_mul(19_349_663)) % 9;
            let [r, g, b] = colour.map(|channel| (channel + grain as f32 - 4.0).clamp(0.0, 255.0) as u8);
            image::Rgba([r, g, b, 255])
        })
    }

    pub(in crate::desktop) fn new(app: fn() -> Element, width: u32, height: u32) -> Self {
        let window = Window {
            native: NativeWindow::headless(width, height),
            proxy: WindowProxy(None),
            notifications: Rc::new(Notifications::default()),
        };
        // GPU paint sources register with the renderer; headless it never paints them.
        let vdom = VirtualDom::new(app)
            .with_root_context(window.clone())
            .with_root_context(DioxusNativeWindowRenderer::new());
        let loaded = Arc::new(Mutex::new(Vec::new()));
        let artwork = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let mut doc = DioxusDocument::new(vdom, DocumentConfig {
            viewport: Some(Viewport::new(width, height, 1.0, ColorScheme::Dark)),
            font_ctx: Some(font_context()),
            net_provider: Some(Arc::new(Embedded(loaded.clone(), artwork.clone()))),
            ..Default::default()
        });
        add_stylesheets(&mut doc);
        doc.initial_build();
        let mut this =
            Self { doc, returned_focus: None, window, size: [width, height], closed: false, loaded, artwork, clock: 0.0 };
        this.settle();
        this
    }

    /// Whether artwork addresses get the test photo from now on. A benchmark of the interface
    /// turns it off: headless, the photo is decoded on this thread as the element asks for it,
    /// where the app decodes off the UI thread.
    pub(in crate::desktop) fn serve_artwork(&mut self, serve: bool) {
        self.artwork.store(serve, std::sync::atomic::Ordering::Relaxed);
    }

    /// Scrolls the element `selector` matches by `dy` pixels (positive moves the content up)
    /// and resolves style and layout, as one wheel frame does before it paints.
    pub(in crate::desktop) fn scroll_frame(&mut self, selector: &str, dy: f64) {
        if let Some(node) = self.doc.query_selector(selector).ok().flatten() {
            scroll_node(&mut self.doc, node, 0.0, dy);
        }
        self.doc.resolve(self.clock);
    }

    /// Restyles and lays out what changed since the last frame, as a redraw does first.
    pub(in crate::desktop) fn resolve(&mut self) {
        self.doc.resolve(self.clock);
    }

    /// Builds the frame's scene as the window does, into a painter that only counts.
    pub(in crate::desktop) fn paint(&self) -> PaintCount {
        let [width, height] = self.size;
        let mut count = PaintCount::default();
        let document: &blitz_dom::BaseDocument = &self.doc;
        blitz_paint::paint_scene(&mut count, document, 1.0, width, height);
        count
    }

    /// Moves the animation clock on by `seconds`, so CSS animations and transitions that
    /// started earlier show their later (or end) state, and renders.
    pub(in crate::desktop) fn advance(&mut self, seconds: f64) {
        self.clock += seconds;
        self.settle();
    }

    /// Renders until nothing changes, applying what components asked the window for.
    pub(in crate::desktop) fn settle(&mut self) {
        for _ in 0..8 {
            self.doc.poll(None);
            let loaded = std::mem::take(&mut *self.loaded.lock().unwrap());
            for resource in loaded {
                self.doc.load_resource(resource);
            }
            self.doc.resolve(self.clock);
            for action in SENT.take() {
                match &action {
                    Action::Close => self.closed = true,
                    Action::Visibility(_) => {}
                    Action::SetZoom(zoom) => {
                        self.doc.zoom_to(*zoom);
                        self.window.notifications.emit(WindowEvent::Resized);
                    }
                    Action::Center { container, target, .. } => {
                        if let Some((id, from, to)) = center_target(&self.doc, container, target) {
                            scroll_node(&mut self.doc, id, 0.0, to - from);
                        }
                    }
                    Action::Measure(id, sender) => {
                        if let Some(sender) = sender.lock().unwrap().take() {
                            let _ = sender.send(rect_by_id(&self.doc, id));
                        }
                    }
                    Action::ScrollMetrics(id, sender) => {
                        let metrics = self.doc.get_element_by_id(id).and_then(|node| self.doc.get_node(node))
                            .map(|node| [node.scroll_offset.y, f64::from(node.final_layout.scroll_height())]);
                        if let Some(sender) = sender.lock().unwrap().take() {
                            let _ = sender.send(metrics);
                        }
                    }
                    Action::ScrollBy(id, x, y) => {
                        if let Some(node) = self.doc.get_element_by_id(id) {
                            scroll_node(&mut self.doc, node, *x, *y);
                        }
                    }
                    _ => move_focus(&mut self.doc, &action, &mut self.returned_focus),
                }
            }
            // The app asked for another window size.
            let size = self.window.native.headless_size();
            if size != self.size {
                self.apply_size(size);
            }
        }
    }

    fn apply_size(&mut self, [width, height]: [u32; 2]) {
        self.size = [width, height];
        self.window.native.size.store(pack(self.size), std::sync::atomic::Ordering::Relaxed);
        let zoom = self.window.zoom();
        self.doc.set_viewport(Viewport::new(width, height, 1.0, ColorScheme::Dark));
        self.doc.zoom_to(zoom);
        self.window.notifications.emit(WindowEvent::Resized);
    }

    /// Resizes the window as a user drag would, and renders.
    pub(in crate::desktop) fn resize(&mut self, width: u32, height: u32) {
        self.apply_size([width, height]);
        self.settle();
    }

    /// The app asked the window to close.
    pub(in crate::desktop) fn closed(&self) -> bool {
        self.closed
    }

    /// Whether the window is currently hidden (for example, minimized to the system tray).
    pub(in crate::desktop) fn is_hidden(&self) -> bool {
        self.window.is_hidden()
    }

    pub(in crate::desktop) fn key(&mut self, key: Key, modifiers: Modifiers) {
        let text = match &key {
            Key::Character(text) => Some(text.as_str().into()),
            _ => None,
        };
        self.doc.handle_ui_event(UiEvent::KeyDown(BlitzKeyEvent {
            key,
            code: Code::Unidentified,
            modifiers,
            location: Location::Standard,
            is_auto_repeating: false,
            is_composing: false,
            state: KeyState::Pressed,
            text,
        }));
        self.settle();
    }

    pub(in crate::desktop) fn click(&mut self, x: f64, y: f64) {
        self.mouse_click_with(x, y, MouseEventButton::Main, Modifiers::empty());
    }

    pub(in crate::desktop) fn click_with(&mut self, x: f64, y: f64, mods: Modifiers) {
        self.mouse_click_with(x, y, MouseEventButton::Main, mods);
    }

    pub(in crate::desktop) fn right_click(&mut self, x: f64, y: f64) {
        self.mouse_click_with(x, y, MouseEventButton::Secondary, Modifiers::empty());
    }

    fn held_mouse((x, y): (f64, f64)) -> BlitzMouseButtonEvent {
        BlitzMouseButtonEvent {
            x: x as f32, y: y as f32, button: MouseEventButton::Main,
            buttons: MouseEventButton::Main.into(), mods: Modifiers::empty(),
        }
    }

    pub(in crate::desktop) fn drag(&mut self, from: (f64, f64), to: (f64, f64)) {
        self.hover(from.0, from.1);
        self.doc.handle_ui_event(UiEvent::MouseDown(Self::held_mouse(from)));
        self.doc.handle_ui_event(UiEvent::MouseMove(Self::held_mouse(to)));
        self.settle();
    }

    pub(in crate::desktop) fn release(&mut self, to: (f64, f64)) {
        self.doc.handle_ui_event(UiEvent::MouseUp(Self::held_mouse(to)));
        self.settle();
    }

    fn mouse_click_with(&mut self, x: f64, y: f64, button: MouseEventButton, mods: Modifiers) {
        let event = BlitzMouseButtonEvent {
            x: x as f32,
            y: y as f32,
            button,
            buttons: button.into(),
            mods,
        };
        self.doc.handle_ui_event(UiEvent::MouseMove(event.clone()));
        self.doc.handle_ui_event(UiEvent::MouseDown(event.clone()));
        self.doc.handle_ui_event(UiEvent::MouseUp(event));
        self.settle();
    }

    /// Moves the pointer to (`x`, `y`) without pressing a button, for `:hover` styles.
    pub(in crate::desktop) fn hover(&mut self, x: f64, y: f64) {
        self.doc.handle_ui_event(UiEvent::MouseMove(BlitzMouseButtonEvent {
            x: x as f32,
            y: y as f32,
            button: MouseEventButton::Main,
            buttons: MouseEventButtons::None,
            mods: Modifiers::empty(),
        }));
        self.settle();
    }

    /// Scrolls the first element `selector` matches by (`x`, `y`) CSS pixels, no further
    /// than it scrolls, as a wheel would, and renders.
    pub(in crate::desktop) fn scroll(&mut self, selector: &str, x: f64, y: f64) {
        if let Some(id) = self.doc.query_selector(selector).ok().flatten() {
            scroll_node(&mut self.doc, id, x, y);
        }
        self.settle();
    }

    pub(in crate::desktop) fn wheel_down(&mut self, selector: &str, x: f32, y: f32) -> f64 {
        let id = self.doc.query_selector(selector).unwrap().unwrap();
        let before = self.doc.get_node(id).unwrap().scroll_offset.y;
        let target = wheel_target(&self.doc, (x, y));
        let now = Instant::now();
        let (pixels, eased) = wheel_pixels(winit::event::MouseScrollDelta::LineDelta(0., -1.),
            f64::from(self.window.zoom()), false, self.window.viewport(), [Some(3.0); 2]);
        let mut state = None;
        wheel(&mut state, &mut self.doc, target, pixels, eased, now);
        state.unwrap().step(&mut self.doc, now + WHEEL_EASE);
        self.wheel_at(x.into(), y.into());
        self.doc.get_node(id).unwrap().scroll_offset.y - before
    }

    pub(in crate::desktop) fn wheel_at(&mut self, x: f64, y: f64) {
        self.window_event(WindowEvent::Wheel { x, y });
    }

    pub(in crate::desktop) fn window_event(&mut self, event: WindowEvent) {
        self.doc.vdom.in_scope(ScopeId::ROOT, || self.window.notifications.emit(event));
        self.settle();
    }

    pub(in crate::desktop) fn rect(&self, selector: &str) -> Option<ElementRect> {
        rect_of(&self.doc, self.doc.query_selector(selector).ok().flatten()?)
    }

    /// The boxes of the `::before` and `::after` of the element, when they are shown.
    pub(in crate::desktop) fn pseudo_rects(&self, selector: &str) -> [Option<ElementRect>; 2] {
        let node = self.doc.query_selector(selector).ok().flatten().and_then(|id| self.doc.get_node(id));
        let pseudo = |id: Option<usize>| id.and_then(|id| rect_of(&self.doc, id));
        node.map_or([None, None], |node| [pseudo(node.before), pseudo(node.after)])
    }

    /// Paints the document with the CPU rasteriser (no GPU needed) and writes
    /// `<JUNIPER_SNAPSHOTS>/<name>.png`; without that variable it does nothing. Network
    /// images and custom GPU paint (sky, lyrics backgrounds) are not drawn, and text uses
    /// this machine's fonts.
    pub(in crate::desktop) fn screenshot(&mut self, name: &str) -> Option<std::path::PathBuf> {
        let folder = std::path::PathBuf::from(std::env::var_os("JUNIPER_SNAPSHOTS")?);
        let pixels = self.pixels();
        std::fs::create_dir_all(&folder).ok()?;
        let path = folder.join(format!("{name}.png"));
        pixels.save(&path).ok()?;
        Some(path)
    }

    /// The window painted with the CPU rasteriser, as `screenshot` writes it.
    pub(in crate::desktop) fn pixels(&mut self) -> image::RgbaImage {
        use anyrender::ImageRenderer;
        self.settle();
        let [width, height] = self.size;
        let mut renderer = anyrender_vello_cpu::VelloCpuImageRenderer::new(width, height);
        let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
        let document: &blitz_dom::BaseDocument = &self.doc;
        renderer.render_to_vec(
            |scene| blitz_paint::paint_scene(scene, document, 1.0, width, height),
            &mut pixels,
        );
        image::RgbaImage::from_raw(width, height, pixels).expect("one RGBA pixel per point")
    }

    /// How the window's pictures are sampled: one sampler per picture the painter fills,
    /// in paint order.
    pub(in crate::desktop) fn picture_samplers(&mut self) -> Vec<vello::peniko::ImageSampler> {
        self.settle();
        let [width, height] = self.size;
        let mut pictures = Pictures(Vec::new());
        let document: &blitz_dom::BaseDocument = &self.doc;
        blitz_paint::paint_scene(&mut pictures, document, 1.0, width, height);
        pictures.0
    }

    /// Decoded pictures the document holds: how many image elements, how many distinct
    /// pictures and their bytes.
    pub(in crate::desktop) fn picture_memory(&self) -> (usize, usize, usize) {
        let mut seen = std::collections::HashSet::new();
        let (mut elements, mut bytes) = (0, 0);
        for (_, node) in self.doc.tree().iter() {
            let Some(image) = node.element_data().and_then(|e| e.raster_image_data()) else { continue };
            elements += 1;
            if seen.insert(Arc::as_ptr(&image.data) as usize) {
                bytes += image.data.len();
            }
        }
        (elements, seen.len(), bytes)
    }

    /// Slots in use in the document, including detached nodes not yet reclaimed.
    pub(in crate::desktop) fn node_count(&self) -> usize {
        self.doc.tree().len()
    }

    /// The tag and classes of the element a click at (`x`, `y`) lands on.
    pub(in crate::desktop) fn element_at(&self, x: f64, y: f64) -> Option<String> {
        let mut id = self.doc.hit(x as f32, y as f32)?.node_id;
        loop {
            let node = self.doc.get_node(id)?;
            if let Some(element) = node.element_data() {
                let class = node.attr(blitz_dom::local_name!("class")).unwrap_or_default();
                return Some(format!("{}.{class}", element.name.local));
            }
            id = node.parent?;
        }
    }

    /// The element under (`x`, `y`) and its ancestors, innermost first, as `tag.class`:
    /// a click there reaches each of them.
    pub(in crate::desktop) fn elements_at(&self, x: f64, y: f64) -> Vec<String> {
        let mut out = Vec::new();
        let mut id = self.doc.hit(x as f32, y as f32).map(|hit| hit.node_id);
        while let Some(node) = id.and_then(|id| self.doc.get_node(id)) {
            if let Some(element) = node.element_data() {
                let class = node.attr(blitz_dom::local_name!("class")).unwrap_or_default();
                out.push(format!("{}.{class}", element.name.local));
            }
            id = node.parent;
        }
        out
    }

    /// The boxes of every element `selector` matches that is laid out, in document order.
    pub(in crate::desktop) fn rects(&self, selector: &str) -> Vec<ElementRect> {
        let ids = self.doc.query_selector_all(selector).unwrap_or_default();
        ids.iter().filter_map(|id| rect_of(&self.doc, *id)).collect()
    }

    /// The text of every element `selector` matches, in document order.
    pub(in crate::desktop) fn texts(&self, selector: &str) -> Vec<String> {
        let ids = self.doc.query_selector_all(selector).unwrap_or_default();
        ids.iter().filter_map(|id| self.doc.get_node(*id)).map(|node| node.text_content()).collect()
    }

    pub(in crate::desktop) fn accessible_buttons(&mut self) -> usize {
        self.doc.build_accessibility_tree().nodes.iter()
            .filter(|(_,node)|node.role()==accesskit::Role::Button).count()
    }

    /// Panics unless every parent lists each of its children once and every child
    /// names its parent: the invariant a broken move or insert leaves behind.
    pub(in crate::desktop) fn assert_tree_consistent(&self) {
        for (id, node) in self.doc.tree() {
            // Anonymous blocks wrap inline runs for layout; they are not in the DOM tree.
            if matches!(node.data, blitz_dom::NodeData::AnonymousBlock(_)) {
                continue;
            }
            let mut children = node.children.clone();
            children.sort_unstable();
            children.dedup();
            assert_eq!(children.len(), node.children.len(), "node {id} lists a child twice: {:?}", node.children);
            for child in &node.children {
                let parent = self.doc.get_node(*child).and_then(|child| child.parent);
                assert_eq!(parent, Some(id), "child {child} of {id} names another parent");
            }
            if let Some(parent) = node.parent {
                let listed = self.doc.get_node(parent).is_some_and(|parent| parent.children.contains(&id));
                assert!(listed, "node {id} names {parent} as its parent, which does not list it");
            }
        }
    }

    // The CPU rasterizer skips backdrop filters. Check the style sent to the GPU.
    pub(in crate::desktop) fn backdrop_filters(&self, selector: &str) -> Option<usize> {
        let id = self.doc.query_selector(selector).ok().flatten()?;
        let style = self.doc.get_node(id)?.primary_styles()?;
        Some(style.get_effects().backdrop_filter.0.len())
    }

    /// Number of computed background layers, before the painter samples them.
    pub(in crate::desktop) fn background_layers(&self, selector: &str) -> Vec<usize> {
        self.doc.query_selector_all(selector).unwrap_or_default().into_iter()
            .filter_map(|id| self.doc.get_node(id)?.primary_styles()
                .map(|style| style.get_background().background_image.0.len()))
            .collect()
    }

    /// The computed `color` of the first element `selector` matches, as sRGB bytes.
    pub(in crate::desktop) fn color(&self, selector: &str) -> Option<[u8; 4]> {
        let id = self.doc.query_selector(selector).ok().flatten()?;
        let style = self.doc.get_node(id)?.primary_styles()?;
        use blitz_dom::util::ToColorColor as _;
        let color = style.clone_color().as_color_color();
        Some(color.components.map(|value| (value.clamp(0.0, 1.0) * 255.0).round() as u8))
    }

    pub(in crate::desktop) fn text(&self, selector: &str) -> Option<String> {
        let id = self.doc.query_selector(selector).ok().flatten()?;
        self.doc.get_node(id).map(|node| node.text_content())
    }

    /// The top and height of the line a text field draws, in window pixels.
    pub(in crate::desktop) fn input_line(&self, selector: &str) -> Option<(f64, f64)> {
        let id = self.doc.query_selector(selector).ok().flatten()?;
        let rect = rect_of(&self.doc, id)?;
        let node = self.doc.get_node(id)?;
        let input = node.element_data()?.text_input_data()?;
        let layout = &node.final_layout;
        let content_height = layout.size.height
            - layout.padding.top - layout.padding.bottom - layout.border.top - layout.border.bottom;
        let scale = self.doc.viewport().scale_f64() as f32;
        let top = layout.padding.top + layout.border.top + input.line_offset(content_height, scale);
        let height = input.editor.try_layout()?.height() / scale;
        Some((rect.y + f64::from(top), f64::from(height)))
    }

    #[cfg(windows)]
    pub(in crate::desktop) fn motion_visibility(&mut self, shown: bool, occluded: bool) {
        if shown {
            self.window.show();
        } else {
            self.window.hide();
        }
        self.window.notifications.occluded.set(occluded);
        self.settle();
    }

    /// Drive the same visibility and frame notifications as the shell.
    /// The headless painter never presents a swapchain.
    #[cfg(windows)]
    pub(in crate::desktop) fn motion_frame(&mut self) -> Option<PaintCount> {
        self.settle();
        let visible = super::render::animated_covers_visible(false, self.window.is_visible());
        if crate::desktop::artwork::refresh_visibility(&self.doc, visible) {
            self.settle();
        }
        REQUESTED.replace(false).then(|| self.paint())
    }

    pub(in crate::desktop) fn focus_node(&self) -> Option<usize> {
        self.doc.get_focussed_node_id()
    }

    /// The id of the focused element.
    pub(in crate::desktop) fn focused(&self) -> Option<String> {
        let node = self.doc.get_node(self.doc.get_focussed_node_id()?)?;
        node.attr(blitz_dom::local_name!("id")).map(str::to_owned)
    }

    /// Runs `action` in the component tree, as the engine's events do.
    pub(in crate::desktop) fn update<T>(&mut self, action: impl FnOnce() -> T) -> T {
        let result = self.doc.vdom.in_scope(ScopeId::ROOT, action);
        self.settle();
        result
    }
}

#[test]
fn repeatedly_replaced_content_releases_dom_and_layout_nodes() {
    fn fixture() -> Element {
        let mut shown = use_signal(|| false);
        let mut clicks = use_signal(|| 0);
        rsx! {
            button { id: "toggle", onclick: move |_| shown.set(!shown()), "Toggle" }
            if shown() {
                div { id: "panel",
                    "Inline text"
                    div { "Block" }
                    button { id: "nested", onclick: move |_| clicks += 1, "{clicks}" }
                }
            }
        }
    }

    let mut ui = Headless::new(fixture, 640, 480);
    let click = |ui: &mut Headless, selector| {
        let button = ui.rect(selector).unwrap();
        ui.click(button.x + button.width / 2.0, button.y + button.height / 2.0);
    };
    click(&mut ui, "#toggle");
    click(&mut ui, "#nested");
    click(&mut ui, "#toggle");
    let closed_nodes = ui.doc.tree().len();

    for expected in 2..=10 {
        click(&mut ui, "#toggle");
        click(&mut ui, "#nested");
        assert_eq!(ui.text("#nested"), Some(expected.to_string()));
        click(&mut ui, "#toggle");
        assert!(ui.rect("#panel").is_none());
        assert_eq!(ui.doc.tree().len(), closed_nodes);
    }
}

#[test]
fn restyling_releases_old_inline_rules_before_the_window_closes() {
    fn fixture() -> Element {
        let mut batch = use_signal(|| 0u32);
        rsx! {
            button { id: "advance", onclick: move |_| batch += 1, "Advance" }
            for i in 0..40 {
                div { class: "changing", style: format!("width:{}px;height:1px", batch() * 40 + i + 1) }
            }
        }
    }

    let mut ui = Headless::new(fixture, 640, 480);
    let id = ui.doc.query_selector(".changing").unwrap().unwrap();
    let old = ui.doc.get_node(id).unwrap().element_data().unwrap().style_attribute.clone().unwrap();
    assert!(!old.is_unique());
    // Exceed both generations of the inline cache and Stylo's free-list threshold.
    for _ in 0..24 {
        let button = ui.rect("#advance").unwrap();
        ui.click(button.x + button.width / 2.0, button.y + button.height / 2.0);
    }
    assert!(ui.rect(".changing").unwrap().width > 900.);
    assert!(old.is_unique(), "obsolete style is retained by the live document");
}

#[test]
fn wheel_notches_scroll_three_lines_and_touchpads_their_own_pixels() {
    use winit::dpi::PhysicalPosition;
    use winit::event::MouseScrollDelta::{LineDelta, PixelDelta};
    let lines = [Some(3.0); 2];
    let page = [700.0, 500.0];
    let close = |[x, y]: [f64; 2], [ex, ey]: [f64; 2]| (x - ex).abs() < 1e-9 && (y - ey).abs() < 1e-9;

    let (pixels, eased) = wheel_pixels(LineDelta(0.0, -1.0), 1.5, false, page, lines);
    assert!(eased && close(pixels, [0.0, -100.0]), "{pixels:?}");
    let (pixels, eased) = wheel_pixels(LineDelta(0.0, 2.0), 1.0, false, page, lines);
    assert!(eased && close(pixels, [0.0, 200.0]), "{pixels:?}");
    // A precision touchpad on Windows: a fraction of a notch, applied at once.
    let (pixels, eased) = wheel_pixels(LineDelta(0.0, -0.1), 1.0, false, page, lines);
    assert!(!eased && (pixels[1] + 10.0).abs() < 1e-3, "{pixels:?}");
    let (pixels, eased) =
        wheel_pixels(PixelDelta(PhysicalPosition::new(3.0, -30.0)), 1.5, false, page, lines);
    assert!(!eased && close(pixels, [2.0, -20.0]), "{pixels:?}");
    let (pixels, _) = wheel_pixels(LineDelta(0.0, -1.0), 1.0, true, page, lines);
    assert!(close(pixels, [-100.0, 0.0]), "{pixels:?}");
    let (pixels, _) = wheel_pixels(LineDelta(0.0, -1.0), 1.0, false, page, [Some(3.0), None]);
    assert!(close(pixels, [0.0, -500.0]), "{pixels:?}");
    let (pixels, _) = wheel_pixels(LineDelta(0.0, -1.0), 1.0, false, page, [Some(3.0), Some(1.0)]);
    assert!(close(pixels, [0.0, -100.0 / 3.0]), "{pixels:?}");
}

#[test]
fn wheel_notches_ease_and_add_up() {
    fn fixture() -> Element {
        rsx! {
            main { id: "outer", style: "width: 300px; height: 200px; overflow-y: auto;",
                div { id: "shelf", style: "display: flex; width: 300px; height: 60px; overflow-x: auto; overflow-y: hidden;",
                    div { style: "flex: none; width: 900px; height: 40px;", "Shelf" }
                }
                div { style: "height: 3000px;", "Page" }
            }
        }
    }

    let mut ui = Headless::new(fixture, 640, 480);
    let outer = ui.doc.get_element_by_id("outer").unwrap();
    let offset = |ui: &Headless| ui.doc.get_node(outer).unwrap().scroll_offset.y;
    let started = Instant::now();
    let at = |ms: u64| started + Duration::from_millis(ms);
    ui.doc.set_hover_to(100.0, 150.0);
    let target = wheel_target(&ui.doc, (100.0, 150.0));
    let mut state = None;

    // A notch down starts at once but takes `WHEEL_EASE` to arrive.
    wheel(&mut state, &mut ui.doc, target, [0.0, -100.0], true, at(0));
    state.as_mut().unwrap().step(&mut ui.doc, at(40));
    let early = offset(&ui);
    assert!(early > 30.0 && early < 100.0, "{early}");
    // A second notch adds to what the first has left.
    wheel(&mut state, &mut ui.doc, target, [0.0, -100.0], true, at(60));
    state.as_mut().unwrap().step(&mut ui.doc, at(60) + WHEEL_EASE);
    assert!(state.unwrap().finished(at(60) + WHEEL_EASE));
    assert!((offset(&ui) - 200.0).abs() < 1e-6, "{}", offset(&ui));

    // Turning back drops the rest of the way down.
    wheel(&mut state, &mut ui.doc, target, [0.0, -100.0], true, at(400));
    state.as_mut().unwrap().step(&mut ui.doc, at(420));
    let turned = offset(&ui);
    wheel(&mut state, &mut ui.doc, target, [0.0, 100.0], true, at(420));
    state.as_mut().unwrap().step(&mut ui.doc, at(420) + WHEEL_EASE);
    assert!((offset(&ui) - (turned - 100.0)).abs() < 1e-6, "{} {turned}", offset(&ui));

    // Touchpad pixels scroll at once, and a vertical wheel over a sideways shelf scrolls the page.
    let before = offset(&ui);
    ui.doc.scroll_node_by(outer, 0.0, before);
    ui.settle();
    let shelf = ui.rect("#shelf").unwrap();
    let (x, y) = ((shelf.x + 20.0) as f32, (shelf.y + 20.0) as f32);
    ui.doc.set_hover_to(x, y);
    let target = wheel_target(&ui.doc, (x, y));
    assert!(wheel(&mut None, &mut ui.doc, target, [0.0, -7.5], false, at(800)));
    assert_eq!(offset(&ui), 7.5);
    let shelf_node = ui.doc.get_element_by_id("shelf").unwrap();
    assert!(wheel(&mut None, &mut ui.doc, target, [-50.0, 0.0], false, at(800)));
    assert_eq!(ui.doc.get_node(shelf_node).unwrap().scroll_offset.x, 50.0);
}

/// `cargo test ... scroll_frame_cost -- --ignored --nocapture` prints what one wheel frame
/// costs outside painting on a long track list.
#[test]
#[ignore]
fn scroll_frame_cost() {
    fn fixture() -> Element {
        rsx! {
            div { class: "app", "data-renderer": "native",
                div { class: "workspace",
                    div { class: "sidebar" }
                    main { id: "content", class: "content",
                        div { class: "track-list",
                            for index in 0..1500 {
                                div { key: "{index}", class: "track-row track-grid",
                                    span { class: "track-index", "{index}" }
                                    button { class: "track-name",
                                        span { class: "track-copy",
                                            span { class: "track-title-line", span { class: "track-title", "Song {index}" } }
                                            span { class: "track-caption", "Artist" }
                                        }
                                    }
                                    time { class: "track-duration", "3:25" }
                                    button { class: "track-artist", "Artist" }
                                    button { class: "track-album", "Album" }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    let mut ui = Headless::new(fixture, 1100, 740);
    let content = ui.doc.get_element_by_id("content").unwrap();
    let rect = ui.rect("#content").unwrap();
    let (x, y) = ((rect.x + rect.width / 2.0) as f32, (rect.y + rect.height / 2.0) as f32);
    ui.doc.set_hover_to(x, y);
    ui.doc.resolve(0.0);
    let time = |label: &str, ui: &mut Headless, step: &mut dyn FnMut(&mut Headless, usize)| {
        const RUNS: usize = 200;
        let started = Instant::now();
        for run in 0..RUNS {
            step(ui, run);
        }
        eprintln!("{label}: {:.3} ms", started.elapsed().as_secs_f64() * 1000.0 / RUNS as f64);
    };
    eprintln!("nodes: {}", ui.node_count());
    time("resolve, nothing changed", &mut ui, &mut |ui, _| ui.doc.resolve(0.0));
    time("scroll + resolve", &mut ui, &mut |ui, run| {
        let step = if run % 40 < 20 { -50.0 } else { 50.0 };
        ui.doc.scroll_node_by(content, 0.0, step);
        ui.doc.resolve(0.0);
    });
    time("scroll + hover + resolve", &mut ui, &mut |ui, run| {
        let step = if run % 40 < 20 { -50.0 } else { 50.0 };
        ui.doc.scroll_node_by(content, 0.0, step);
        ui.doc.set_hover_to(x, y);
        ui.doc.resolve(0.0);
    });
}
