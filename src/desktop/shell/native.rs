use super::{ElementRect, WindowEvent};
use crate::model::{APP_NAME, Settings, Theme};
use blitz_dom::{
    BaseDocument,
};
use blitz_shell::{
    BlitzApplication, BlitzShellEvent, View, WindowConfig, create_default_event_loop,
};
use dioxus::{
    document::{self, NoOpDocument},
    native::{DioxusDocument, DioxusNativeEvent, DioxusNativeWindowRenderer, DocumentConfig},
    prelude::*,
};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashMap},
    rc::Rc,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::oneshot;
use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::{MouseButton, WindowEvent as NativeEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoopProxy},
    keyboard::{Key as WinitKey, KeyCode, NamedKey, PhysicalKey},
    window::{
        Fullscreen, Icon, ResizeDirection, Theme as WinitTheme, WindowAttributes, WindowId,
        WindowLevel,
    },
};

type Listener = Rc<RefCell<dyn FnMut(WindowEvent)>>;

#[derive(Default)]
struct Notifications {
    next: Cell<u64>,
    listeners: RefCell<BTreeMap<u64, Listener>>,
    occluded: Cell<bool>,
}

impl Notifications {
    fn emit(&self, event: WindowEvent) {
        let listeners: Vec<_> = self.listeners.borrow().values().cloned().collect();
        for listener in listeners {
            listener.borrow_mut()(event.clone());
        }
    }
}

#[derive(Clone)]
pub(in crate::desktop) struct Window {
    native: NativeWindow,
    proxy: WindowProxy,
    notifications: Rc<Notifications>,
}

// Tests swap in stand-ins that also work without a window, so the whole app renders headless.
#[cfg(not(test))]
type NativeWindow = Arc<winit::window::Window>;
#[cfg(test)]
type NativeWindow = headless::NativeWindow;
#[cfg(not(test))]
type WindowProxy = EventLoopProxy<BlitzShellEvent>;
#[cfg(test)]
type WindowProxy = headless::WindowProxy;

pub(in crate::desktop) fn use_window() -> Window {
    use_context()
}

pub(in crate::desktop) fn window() -> Window {
    consume_context()
}

pub(in crate::desktop) fn use_window_events(handler: impl FnMut(WindowEvent) + 'static) {
    let window = use_window();
    dioxus::dioxus_core::use_hook_with_cleanup(
        move || {
            let notifications = window.notifications;
            let id = notifications.next.get();
            notifications.next.set(id + 1);
            notifications
                .listeners
                .borrow_mut()
                .insert(id, Rc::new(RefCell::new(handler)));
            (notifications, id)
        },
        |(notifications, id)| {
            notifications.listeners.borrow_mut().remove(&id);
        },
    );
}

/// Focuses `id`.
pub(in crate::desktop) fn focus(id: &'static str) {
    send(Action::Focus(id));
}

/// Focuses `id` and remembers the element to give the focus back to.
pub(in crate::desktop) fn take_focus(id: &'static str) {
    send(Action::TakeFocus(id));
}

pub(in crate::desktop) fn return_focus() {
    send(Action::ReturnFocus);
}

/// Scrolls the selected option of `list` into view, or the list to its start.
pub(in crate::desktop) fn reveal_selected(list: &'static str, start: bool) {
    send(Action::Reveal { list, start });
}

fn send(action: Action) {
    match try_consume_context::<Window>() {
        Some(window) => window.send(action),
        None => {
            #[cfg(test)]
            headless::record(action);
        }
    }
}

impl Window {
    pub(in crate::desktop) fn drag(&self) {
        let _ = self.native.drag_window();
    }

    pub(in crate::desktop) fn minimize(&self) {
        self.native.set_minimized(true);
    }

    pub(in crate::desktop) fn toggle_maximized(&self) {
        self.set_maximized(!self.is_maximized());
    }

    pub(in crate::desktop) fn set_maximized(&self, maximized: bool) {
        self.native.set_maximized(maximized);
    }

    pub(in crate::desktop) fn is_maximized(&self) -> bool {
        self.native.is_maximized()
    }

    pub(in crate::desktop) fn toggle_fullscreen(&self) {
        self.native.set_fullscreen(
            self.native
                .fullscreen()
                .is_none()
                .then_some(Fullscreen::Borderless(None)),
        );
    }

    pub(in crate::desktop) fn set_always_on_top(&self, on_top: bool) {
        self.native.set_window_level(if on_top {
            WindowLevel::AlwaysOnTop
        } else {
            WindowLevel::Normal
        });
    }

    pub(in crate::desktop) fn set_size(&self, [width, height]: [f32; 2]) {
        let _ = self
            .native
            .request_inner_size(LogicalSize::new(width, height));
    }

    pub(in crate::desktop) fn set_min_size(&self, [width, height]: [f32; 2]) {
        self.native
            .set_min_inner_size(Some(LogicalSize::new(width, height)));
    }

    pub(in crate::desktop) fn restored_size(&self) -> Option<[f32; 2]> {
        if self.is_maximized()
            || self.native.fullscreen().is_some()
            || self.native.is_minimized().unwrap_or(false)
        {
            return None;
        }
        Some(self.viewport().map(|pixels| pixels as f32))
    }

    pub(in crate::desktop) fn viewport(&self) -> [f64; 2] {
        let size = self
            .native
            .inner_size()
            .to_logical::<f64>(self.native.scale_factor());
        [size.width, size.height]
    }

    pub(in crate::desktop) fn show(&self) {
        self.native.set_visible(true);
    }

    pub(in crate::desktop) fn is_visible(&self) -> bool {
        !self.notifications.occluded.get() && !self.native.is_minimized().unwrap_or(false)
    }

    pub(in crate::desktop) fn close(&self) {
        self.send(Action::Close);
    }

    pub(in crate::desktop) fn redraw(&self) {
        if self.is_visible() {
            self.native.request_redraw();
        }
    }

    pub(in crate::desktop) fn redraw_notifier(&self) -> impl Fn() + Send + Sync + 'static + use<> {
        let native = self.native.clone();
        move || native.request_redraw()
    }

    /// The Win32 window handle, for `system_media` (taskbar buttons and media session).
    #[cfg(windows)]
    pub(in crate::desktop) fn hwnd(&self) -> Option<isize> {
        use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
        match self.native.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
            _ => None,
        }
    }

    pub(in crate::desktop) async fn measure(&self, id: String) -> Option<ElementRect> {
        let (sender, receiver) = oneshot::channel();
        self.send(Action::Measure(id, Mutex::new(Some(sender))));
        receiver.await.ok().flatten()
    }

    pub(in crate::desktop) fn scroll_by(&self, id: &str, x: f64, y: f64) {
        self.send(Action::ScrollBy(id.into(), x, y));
    }

    /// How far the element `id` is scrolled down and how far it can scroll, in CSS pixels.
    pub(in crate::desktop) async fn scroll_metrics(&self, id: String) -> Option<[f64; 2]> {
        let (sender, receiver) = oneshot::channel();
        self.send(Action::ScrollMetrics(id, Mutex::new(Some(sender))));
        receiver.await.ok().flatten()
    }

    pub(in crate::desktop) fn scroll_into_view(&self, container: &str, target: &str, smooth: bool) {
        self.send(Action::Center {
            container: container.into(),
            target: target.into(),
            smooth,
        });
    }

    /// Writes every element box under `#juniper` to `path` (see `super::layout_key`).
    pub(in crate::desktop) fn dump_layout(&self, path: std::path::PathBuf) {
        self.send(Action::DumpLayout(path));
    }

    fn send(&self, action: Action) {
        let _ = self
            .proxy
            .send_event(BlitzShellEvent::embedder_event(WindowAction {
                id: self.native.id(),
                action,
            }));
    }
}

enum Action {
    Close,
    Measure(String, Mutex<Option<oneshot::Sender<Option<ElementRect>>>>),
    ScrollMetrics(String, Mutex<Option<oneshot::Sender<Option<[f64; 2]>>>>),
    ScrollBy(String, f64, f64),
    Center {
        container: String,
        target: String,
        smooth: bool,
    },
    Focus(&'static str),
    TakeFocus(&'static str),
    ReturnFocus,
    Reveal {
        list: &'static str,
        start: bool,
    },
    DumpLayout(std::path::PathBuf),
}

struct WindowAction {
    id: WindowId,
    action: Action,
}

struct HeadDocument {
    proxy: EventLoopProxy<BlitzShellEvent>,
    window: WindowId,
}

impl document::Document for HeadDocument {
    fn eval(&self, script: String) -> document::Eval {
        NoOpDocument.eval(script)
    }

    fn create_head_element(
        &self,
        name: &str,
        attributes: &[(&str, String)],
        contents: Option<String>,
    ) {
        self.send(name, attributes, contents);
    }

    fn set_title(&self, title: String) {
        self.send("title", &[], Some(title));
    }

    fn create_meta(&self, props: document::MetaProps) {
        self.send("meta", &props.attributes(), None);
    }

    fn create_style(&self, props: document::StyleProps) {
        self.send("style", &props.attributes(), props.style_contents().ok());
    }

    fn create_link(&self, props: document::LinkProps) {
        self.send("link", &props.attributes(), None);
    }

    fn create_head_component(&self) -> bool {
        true
    }
}

impl HeadDocument {
    fn send(&self, name: &str, attributes: &[(&str, String)], contents: Option<String>) {
        let _ = self.proxy.send_event(BlitzShellEvent::embedder_event(
            DioxusNativeEvent::CreateHeadElement {
                window: self.window,
                name: name.into(),
                attributes: attributes
                    .iter()
                    .map(|(key, value)| ((*key).into(), value.clone()))
                    .collect(),
                contents,
            },
        ));
    }
}

#[derive(Clone, Copy)]
struct Scroll {
    from: f64,
    to: f64,
    started: Instant,
}

/// Wheel notches ease over this long, like Chrome and Edge on Windows; touchpads scroll at once.
const WHEEL_EASE: Duration = Duration::from_millis(150);
/// How long the pointer must rest after a scroll before what lies under it gets `:hover`.
const HOVER_AFTER_SCROLL: Duration = Duration::from_millis(60);
/// Chrome and Edge on Windows scroll 100 CSS pixels per notch at the default three lines.
const PIXELS_PER_LINE: f64 = 100.0 / 3.0;

/// A wheel scroll eased over a few frames. Notches that arrive meanwhile add to it.
#[derive(Clone, Copy, Debug)]
struct WheelScroll {
    /// Where the wheel turned; the scroll bubbles from here like Blitz's own. `None` is the viewport.
    node: Option<usize>,
    /// CSS pixels, in `BaseDocument::scroll_node_by`'s sign (positive moves towards the start).
    distance: [f64; 2],
    applied: [f64; 2],
    started: Instant,
}

impl WheelScroll {
    fn position(&self, now: Instant) -> [f64; 2] {
        let progress = (now.saturating_duration_since(self.started).as_secs_f64()
            / WHEEL_EASE.as_secs_f64())
        .min(1.0);
        let eased = 1.0 - (1.0 - progress).powi(3);
        self.distance.map(|distance| distance * eased)
    }

    fn remaining(&self) -> [f64; 2] {
        [self.distance[0] - self.applied[0], self.distance[1] - self.applied[1]]
    }

    fn finished(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.started) >= WHEEL_EASE
    }

    /// Scrolls to where the curve is at `now`.
    fn step(&mut self, doc: &mut BaseDocument, now: Instant) -> bool {
        let position = self.position(now);
        let delta = [position[0] - self.applied[0], position[1] - self.applied[1]];
        self.applied = position;
        scroll_target(doc, self.node, delta)
    }
}

/// Scrolls the wheel's target, bubbling to its scrolling ancestors and then the viewport.
fn scroll_target(doc: &mut BaseDocument, node: Option<usize>, [x, y]: [f64; 2]) -> bool {
    if x == 0.0 && y == 0.0 || !x.is_finite() || !y.is_finite() {
        return false;
    }
    match node.filter(|&node| doc.get_node(node).is_some()) {
        Some(node) => doc.scroll_node_by_has_changed(node, x, y),
        None => doc.scroll_viewport_by_has_changed(x, y),
    }
}

/// The CSS pixels a wheel event scrolls by, in Blitz's sign, and whether they come from the
/// notches of a wheel and should ease. Windows reports every wheel, touchpads included, in
/// lines: whole ones per notch, fractions from precision touchpads and free-spinning wheels.
/// `lines` is the system's lines (`[horizontal, vertical]`) per notch, `None` for a page.
fn wheel_pixels(
    delta: winit::event::MouseScrollDelta,
    scale: f64,
    shift: bool,
    page: [f64; 2],
    lines: [Option<f64>; 2],
) -> ([f64; 2], bool) {
    use winit::event::MouseScrollDelta::{LineDelta, PixelDelta};
    let (pixels, notched) = match delta {
        LineDelta(x, y) => {
            let delta = [f64::from(x), f64::from(y)];
            let mut pixels = [0.0; 2];
            for axis in 0..2 {
                pixels[axis] = delta[axis] * lines[axis].map_or(page[axis], |lines| lines * PIXELS_PER_LINE);
            }
            (pixels, delta.iter().all(|delta| delta.fract() == 0.0))
        }
        PixelDelta(position) => ([position.x / scale, position.y / scale], false),
    };
    // Shift turns a vertical wheel sideways, as in Windows apps and browsers.
    let pixels = if shift && pixels[0] == 0.0 { [pixels[1], 0.0] } else { pixels };
    (pixels.map(|pixels| if pixels.is_finite() { pixels } else { 0.0 }), notched)
}

/// The system's wheel lines per notch, `[horizontal, vertical]`; `None` scrolls a page.
#[cfg(windows)]
fn wheel_lines() -> [Option<f64>; 2] {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn SystemParametersInfoW(action: u32, param: u32, value: *mut core::ffi::c_void, ini: u32) -> i32;
    }
    const SPI_GETWHEELSCROLLLINES: u32 = 0x0068;
    const SPI_GETWHEELSCROLLCHARS: u32 = 0x006C;
    const WHEEL_PAGESCROLL: u32 = u32::MAX;
    let read = |action| {
        let mut value = 3_u32;
        // SAFETY: both actions write a single UINT to `value`.
        let read = unsafe { SystemParametersInfoW(action, 0, (&raw mut value).cast(), 0) } != 0;
        match value {
            _ if !read => Some(3.0),
            WHEEL_PAGESCROLL => None,
            lines => Some(f64::from(lines)),
        }
    };
    [read(SPI_GETWHEELSCROLLCHARS), read(SPI_GETWHEELSCROLLLINES)]
}

#[cfg(not(windows))]
fn wheel_lines() -> [Option<f64>; 2] {
    [Some(3.0); 2]
}

/// Applies a wheel event to `target`: pixels at once, notches eased together with the rest of
/// an unfinished one. Returns whether anything scrolled now.
fn wheel(
    state: &mut Option<WheelScroll>,
    doc: &mut BaseDocument,
    target: Option<usize>,
    pixels: [f64; 2],
    eased: bool,
    now: Instant,
) -> bool {
    if !eased {
        return scroll_target(doc, target, pixels);
    }
    let mut changed = false;
    let mut distance = pixels;
    if let Some(mut old) = state.take() {
        changed |= old.step(doc, now);
        let remaining = old.remaining();
        if old.node == target {
            // The rest of a scroll the same way adds up; turning the wheel back drops it.
            for axis in 0..2 {
                if remaining[axis] * pixels[axis] >= 0.0 {
                    distance[axis] += remaining[axis];
                }
            }
        } else {
            changed |= scroll_target(doc, old.node, remaining);
        }
    }
    *state = Some(WheelScroll {
        node: target,
        distance,
        applied: [0.0; 2],
        started: now,
    });
    changed
}

/// Where a wheel at `(x, y)` scrolls: the hovered node, or what lies under the pointer when
/// nothing is hovered yet.
fn wheel_target(doc: &BaseDocument, (x, y): (f32, f32)) -> Option<usize> {
    doc.get_hover_node_id().or_else(|| {
        let scroll = doc.viewport_scroll();
        let zoom = doc.viewport().zoom();
        doc.hit(x + scroll.x as f32 / zoom, y + scroll.y as f32 / zoom)
            .map(|hit| hit.node_id)
    })
}

struct Launcher {
    app: BlitzApplication<DioxusNativeWindowRenderer>,
    pending: Option<WindowConfig<DioxusNativeWindowRenderer>>,
    window: Option<Window>,
    scrolls: HashMap<String, Scroll>,
    wheel: Option<WheelScroll>,
    /// When content last moved under a resting pointer, whose `:hover` is then out of date.
    hover_stale: Option<Instant>,
    /// The element focused before `Action::TakeFocus`.
    returned_focus: Option<(usize, u64)>,
    probe: Option<FrameProbe>,
}

/// `JUNIPER_FRAME_PROBE=1` prints whole-frame timings: poll, style, layout, paint and present.
/// The AnyRender patch prints the Vello part of the same frames separately.
struct FrameProbe {
    started: Instant,
    frames: u32,
    busy: Duration,
    longest: Duration,
}

impl FrameProbe {
    fn from_env() -> Option<Self> {
        std::env::var_os("JUNIPER_FRAME_PROBE").map(|_| Self::new())
    }

    fn new() -> Self {
        Self {
            started: Instant::now(),
            frames: 0,
            busy: Duration::ZERO,
            longest: Duration::ZERO,
        }
    }

    fn record(&mut self, frame: Duration) {
        self.frames += 1;
        self.busy += frame;
        self.longest = self.longest.max(frame);
        let elapsed = self.started.elapsed();
        if elapsed >= Duration::from_secs(5) {
            eprintln!(
                "Juniper frame: {:.1}/s, {:.2} ms mean, {:.2} ms max (poll + style + layout + paint + present)",
                f64::from(self.frames) / elapsed.as_secs_f64(),
                self.busy.as_secs_f64() * 1000.0 / f64::from(self.frames),
                self.longest.as_secs_f64() * 1000.0,
            );
            *self = Self::new();
        }
    }
}

impl Launcher {
    /// Moves the running scroll animations to `now` and asks for the next frame while one runs.
    /// Called before each frame, so the steps follow the display's refresh.
    fn animate(&mut self, now: Instant) -> bool {
        const LENGTH: Duration = Duration::from_millis(290);
        if self.scrolls.is_empty() && self.wheel.is_none() {
            return false;
        }
        let Some(id) = self.window.as_ref().map(|window| window.native.id()) else {
            return false;
        };
        let Some(view) = self.app.windows.get_mut(&id) else {
            return false;
        };
        let doc = view.downcast_doc_mut::<DioxusDocument>();
        let mut changed = false;
        self.scrolls.retain(|id, scroll| {
            let Some(node_id) = doc.get_element_by_id(id) else {
                return false;
            };
            let Some(node) = doc.get_node(node_id) else {
                return false;
            };
            let progress = (now.saturating_duration_since(scroll.started).as_secs_f64()
                / LENGTH.as_secs_f64())
            .min(1.0);
            let position =
                scroll.from + (scroll.to - scroll.from) * (1.0 - (1.0 - progress).powi(3));
            let delta = position - node.scroll_offset.y;
            if delta.abs() > 0.01 {
                scroll_node(doc, node_id, 0.0, delta);
                changed = true;
            }
            progress < 1.0
        });
        let mut wheel_ended = false;
        if let Some(wheel) = &mut self.wheel {
            if wheel.step(doc, now) {
                changed = true;
                self.hover_stale = Some(now);
            }
            if wheel.finished(now) {
                self.wheel = None;
                wheel_ended = true;
            }
        }
        let running = !self.scrolls.is_empty() || self.wheel.is_some();
        if changed || running {
            view.request_redraw();
        }
        if wheel_ended {
            // Listeners measure scroll positions on a wheel; give them the final one too.
            let (x, y) = view.mouse_pos;
            self.notify(id, WindowEvent::Wheel {
                x: x.into(),
                y: y.into(),
            });
        }
        running
    }

    /// Gives `:hover` to what scrolled under the resting pointer, as a pointer move would.
    fn refresh_hover(&mut self) {
        let Some(view) = self
            .window
            .as_ref()
            .and_then(|window| self.app.windows.get_mut(&window.native.id()))
        else {
            return;
        };
        let state = view.keyboard_modifiers.state();
        let mut mods = Modifiers::empty();
        mods.set(Modifiers::CONTROL, state.control_key());
        mods.set(Modifiers::SHIFT, state.shift_key());
        mods.set(Modifiers::ALT, state.alt_key());
        mods.set(Modifiers::META, state.super_key());
        let (x, y) = view.mouse_pos;
        view.doc.handle_ui_event(blitz_traits::events::UiEvent::MouseMove(
            blitz_traits::events::BlitzMouseButtonEvent {
                x,
                y,
                button: Default::default(),
                buttons: view.buttons,
                mods,
            },
        ));
        view.poll();
    }

    fn notify(&mut self, id: WindowId, event: WindowEvent) {
        if let (Some(window), Some(view)) = (&self.window, self.app.windows.get_mut(&id)) {
            let doc = view.downcast_doc_mut::<DioxusDocument>();
            doc.vdom
                .in_scope(ScopeId::ROOT, || window.notifications.emit(event));
            view.poll();
        }
    }

    fn handle_embedder(&mut self, event_loop: &ActiveEventLoop, action: &WindowAction) {
        let id = action.id;
        if matches!(action.action, Action::Close) {
            self.window = None;
            self.app
                .window_event(event_loop, id, NativeEvent::CloseRequested);
            return;
        }
        let Some(view) = self.app.windows.get_mut(&id) else {
            return;
        };
        let animation_time = view.current_animation_time();
        let doc = view.downcast_doc_mut::<DioxusDocument>();
        match &action.action {
            Action::Measure(id, sender) => {
                let result = rect_by_id(doc, id).or_else(|| {
                    doc.resolve(animation_time);
                    rect_by_id(doc, id)
                });
                if let Some(sender) = sender.lock().unwrap().take() {
                    let _ = sender.send(result);
                }
            }
            Action::ScrollMetrics(id, sender) => {
                doc.resolve(animation_time);
                let result = doc.get_element_by_id(id).and_then(|node| doc.get_node(node)).map(|node| {
                    [node.scroll_offset.y, f64::from(node.final_layout.scroll_height())]
                });
                if let Some(sender) = sender.lock().unwrap().take() {
                    let _ = sender.send(result);
                }
            }
            Action::DumpLayout(path) => {
                doc.resolve(animation_time);
                let _ = std::fs::write(path, layout_dump(doc));
            }
            Action::Focus(_) | Action::TakeFocus(_) | Action::ReturnFocus | Action::Reveal { .. } => {
                doc.resolve(animation_time);
                move_focus(doc, &action.action, &mut self.returned_focus);
                view.request_redraw();
            }
            Action::ScrollBy(id, x, y) => {
                self.scrolls.remove(id);
                if id.is_empty() {
                    doc.scroll_viewport_by(-x, -y);
                } else if let Some(node) = doc.get_element_by_id(id) {
                    scroll_node(doc, node, *x, *y);
                }
                view.request_redraw();
            }
            Action::Center {
                container,
                target,
                smooth,
            } => {
                let center = center_target(doc, container, target).or_else(|| {
                    doc.resolve(animation_time);
                    center_target(doc, container, target)
                });
                if let Some((id, from, to)) = center {
                    self.scrolls.remove(container);
                    if *smooth && (from - to).abs() > 1.0 {
                        self.scrolls.insert(
                            container.clone(),
                            Scroll {
                                from,
                                to,
                                started: Instant::now(),
                            },
                        );
                    } else {
                        scroll_node(doc, id, 0.0, to - from);
                        view.request_redraw();
                    }
                }
            }
            Action::Close => unreachable!(),
        }
    }
}

impl ApplicationHandler<BlitzShellEvent> for Launcher {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(config) = self.pending.take() {
            let mut view = View::init(config, event_loop, &self.app.proxy);
            let id = view.window_id();
            let renderer = view.renderer.clone();
            let shell = Window {
                native: view.window.clone().into(),
                proxy: self.app.proxy.clone().into(),
                notifications: Rc::new(Notifications::default()),
            };
            self.window = Some(shell.clone());
            let head = HeadDocument {
                proxy: self.app.proxy.clone(),
                window: id,
            };
            let doc = view.downcast_doc_mut::<DioxusDocument>();
            doc.vdom.in_scope(ScopeId::ROOT, move || {
                provide_context(shell);
                provide_context(renderer);
                provide_context(Rc::new(head) as Rc<dyn document::Document>);
                provide_context(Rc::new(dioxus_history::MemoryHistory::default())
                    as Rc<dyn dioxus_history::History>);
            });
            add_stylesheets(doc);
            doc.initial_build();
            self.app.windows.insert(id, view);
        }
        self.app.resumed(event_loop);
        if let Some(window) = &self.window {
            window.native.set_visible(true);
            if let Some(view) = self.app.windows.get_mut(&window.native.id()) {
                view.is_visible = true;
                view.request_redraw();
            }
        }
    }

    fn suspended(&mut self, event_loop: &ActiveEventLoop) {
        self.scrolls.clear();
        self.app.suspended(event_loop);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: NativeEvent) {
        let Some(view) = self.app.windows.get_mut(&id) else {
            return;
        };
        if matches!(event, NativeEvent::CloseRequested) {
            self.notify(id, WindowEvent::CloseRequested);
            return;
        }
        // Blitz's own wheel handling scrolls 20 px a notch; this one scrolls like Windows apps.
        if let NativeEvent::MouseWheel { delta, .. } = event {
            self.scrolls.clear();
            let now = Instant::now();
            let mouse = view.mouse_pos;
            let shift = view.keyboard_modifiers.state().shift_key();
            let scale = view.window.scale_factor();
            let page = logical_size(&view.window).map(|size| f64::from(size) * 0.875);
            let (pixels, eased) = wheel_pixels(delta, scale, shift, page, wheel_lines());
            let doc = view.downcast_doc_mut::<DioxusDocument>();
            let target = wheel_target(doc, mouse);
            if wheel(&mut self.wheel, doc, target, pixels, eased, now) {
                self.hover_stale = Some(now);
                view.request_redraw();
            } else if self.wheel.is_some() {
                view.request_redraw();
            }
            self.notify(id, WindowEvent::Wheel {
                x: mouse.0.into(),
                y: mouse.1.into(),
            });
            return;
        }
        if matches!(event, NativeEvent::CursorMoved { .. } | NativeEvent::CursorLeft { .. }) {
            self.hover_stale = None;
        }
        let notice = match &event {
            NativeEvent::ScaleFactorChanged { .. } | NativeEvent::Resized(_) => {
                Some(WindowEvent::Resized)
            }
            NativeEvent::Occluded(value) => {
                if let Some(window) = &self.window {
                    window.notifications.occluded.set(*value);
                }
                if *value {
                    self.scrolls.clear();
                    if let Some(mut wheel) = self.wheel.take() {
                        let end = wheel.started + WHEEL_EASE;
                        wheel.step(view.downcast_doc_mut::<DioxusDocument>(), end);
                    }
                }
                None
            }
            NativeEvent::MouseInput {
                state,
                button: MouseButton::Back | MouseButton::Forward,
                ..
            } if state.is_pressed() => {
                let key = if matches!(
                    event,
                    NativeEvent::MouseInput {
                        button: MouseButton::Back,
                        ..
                    }
                ) {
                    Key::BrowserBack
                } else {
                    Key::BrowserForward
                };
                Some(WindowEvent::Shortcut {
                    key,
                    modifiers: Modifiers::empty(),
                })
            }
            NativeEvent::KeyboardInput { event, .. }
                if event.state.is_pressed() && !event.repeat =>
            {
                let modifiers = view.keyboard_modifiers.state();
                let doc = view.downcast_doc_mut::<DioxusDocument>();
                let focus = doc.get_focussed_node_id().and_then(|id| doc.get_node(id));
                let element = focus.and_then(|node| node.element_data());
                let text_input = element.is_some_and(|element| element.text_input_data().is_some());
                let control = element.is_some_and(|element| {
                    element.name.local == blitz_dom::local_name!("button")
                        || element
                            .attr(blitz_dom::LocalName::from("role"))
                            .is_some_and(|role| matches!(role, "slider" | "switch" | "combobox"))
                });
                shortcut(
                    &event.logical_key,
                    event.physical_key,
                    modifiers,
                    text_input,
                    control,
                )
            }
            _ => None,
        };
        if let NativeEvent::MouseInput {
            state,
            button: MouseButton::Left,
            ..
        } = &event
            && state.is_pressed()
            && !view.window.is_maximized()
            && view.window.fullscreen().is_none()
            && let Some(direction) = resize_edge(view.mouse_pos, logical_size(&view.window))
            && view.window.drag_resize_window(direction).is_ok()
        {
            return;
        }
        if matches!(notice, Some(WindowEvent::Shortcut { .. })) {
            self.notify(id, notice.unwrap());
            return;
        }
        let redraw = matches!(event, NativeEvent::RedrawRequested);
        let occlusion = matches!(event, NativeEvent::Occluded(_));
        let started = (redraw && self.probe.is_some()).then(Instant::now);
        if redraw {
            view.poll();
        }
        if redraw && (self.wheel.is_some() || !self.scrolls.is_empty()) {
            self.animate(Instant::now());
        }
        self.app.window_event(event_loop, id, event);
        if let (Some(probe), Some(started)) = (&mut self.probe, started) {
            probe.record(started.elapsed());
        }
        if let Some(notice) = notice {
            self.notify(id, notice);
        }
        #[cfg(windows)]
        if (redraw || occlusion)
            && let Some(view) = self.app.windows.get_mut(&id)
        {
            let visible = self.window.as_ref().is_some_and(Window::is_visible);
            super::super::artwork::refresh_visibility(
                view.downcast_doc_mut::<DioxusDocument>(),
                visible,
            );
        }
        #[cfg(not(windows))]
        let _ = occlusion;
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: BlitzShellEvent) {
        if let BlitzShellEvent::Embedder(ref payload) = event {
            if let Some(action) = payload.downcast_ref::<WindowAction>() {
                self.handle_embedder(event_loop, action);
            } else if let Some(DioxusNativeEvent::CreateHeadElement {
                window,
                name,
                attributes,
                contents,
            }) = payload.downcast_ref()
                && let Some(view) = self.app.windows.get_mut(window)
            {
                view.downcast_doc_mut::<DioxusDocument>()
                    .create_head_element(name, attributes, contents);
                view.request_redraw();
            } else if let Some(response) = payload.downcast_ref::<super::resources::Load>() {
                let current = self
                    .app
                    .windows
                    .values_mut()
                    .find(|view| view.doc.id() == response.doc_id)
                    .is_some_and(|view| {
                        response.is_current(view.downcast_doc_mut::<DioxusDocument>())
                    });
                if current {
                    self.app
                        .user_event(event_loop, (response.doc_id, response.data.clone()).into());
                }
            }
            return;
        }
        self.app.user_event(event_loop, event);
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        const FRAME: Duration = Duration::from_millis(16);
        let now = Instant::now();
        let mut wake = None;
        if self.animate(now) {
            // Frames follow the display while redraws come; this only covers their absence.
            wake = Some(now + FRAME);
        } else if let Some(stale) = self.hover_stale {
            let due = stale + HOVER_AFTER_SCROLL;
            if now >= due {
                self.hover_stale = None;
                self.refresh_hover();
            } else {
                wake = Some(due);
            }
        }
        event_loop.set_control_flow(wake.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }
}

/// Blitz's fonts with Inter, the face style.css asks for, registered up front: the first frame
/// and the headless screenshots use it instead of a system fallback while `@font-face` loads.
fn font_context() -> parley::FontContext {
    let mut fonts = parley::FontContext::default();
    for font in [
        include_bytes!("../../../patches/blitz-dom/assets/moz-bullet-font.otf").as_slice(),
        include_bytes!("../../../assets/Inter.ttf").as_slice(),
    ] {
        fonts.collection.register_fonts(parley::fontique::Blob::new(Arc::new(font)), None);
    }
    fonts
}

fn add_stylesheets(doc: &mut DioxusDocument) {
    for css in [
        include_str!("../style.css"),
        include_str!("../search.css"),
        include_str!("../spicy-lyrics.css"),
        include_str!("../native.css"),
        include_str!("../blitz.css"),
        include_str!("../glass.css"),
        include_str!("../settings.css"),
        include_str!("../marketplace.css"),
        include_str!("../themes.css"),
        include_str!("../artist.css"),
        include_str!("../cosmic.css"),
    ] {
        doc.create_head_element("style", &[], &Some(css.into()));
    }
}

fn logical_size(window: &winit::window::Window) -> [f32; 2] {
    let size = window.inner_size().to_logical::<f32>(window.scale_factor());
    [size.width, size.height]
}

fn resize_edge((x, y): (f32, f32), [width, height]: [f32; 2]) -> Option<ResizeDirection> {
    use ResizeDirection::*;
    const BORDER: f32 = 5.0;
    if x < 0.0 || y < 0.0 || x >= width || y >= height {
        return None;
    }
    match (
        x < BORDER,
        y < BORDER,
        x >= width - BORDER,
        y >= height - BORDER,
    ) {
        (true, true, _, _) => Some(NorthWest),
        (_, true, true, _) => Some(NorthEast),
        (true, _, _, true) => Some(SouthWest),
        (_, _, true, true) => Some(SouthEast),
        (true, _, _, _) => Some(West),
        (_, true, _, _) => Some(North),
        (_, _, true, _) => Some(East),
        (_, _, _, true) => Some(South),
        _ => None,
    }
}

fn rect_by_id(doc: &BaseDocument, id: &str) -> Option<ElementRect> {
    rect_of(doc, doc.get_element_by_id(id)?)
}

fn rect_of(doc: &BaseDocument, node_id: usize) -> Option<ElementRect> {
    let node = doc.get_node(node_id)?;
    let size = node.final_layout.size;
    if size.width <= 0.0 || size.height <= 0.0 {
        return None;
    }
    let pos = node.absolute_position(node.scroll_offset.x as f32, node.scroll_offset.y as f32);
    let viewport = doc.viewport_scroll();
    Some(ElementRect {
        x: f64::from(pos.x) - viewport.x,
        y: f64::from(pos.y) - viewport.y,
        width: size.width.into(),
        height: size.height.into(),
    })
}

/// One line per element box, keyed like the WebView dump (`super::LAYOUT_DUMP_SCRIPT`).
fn layout_dump(doc: &BaseDocument) -> String {
    fn walk(doc: &BaseDocument, node_id: usize, path: &str, out: &mut String) {
        let Some(node) = doc.get_node(node_id) else { return };
        let Some(element) = node.element_data() else { return };
        let key = |element: &blitz_dom::node::ElementData| {
            super::layout_key(&element.name.local, element.attr(blitz_dom::local_name!("class")).unwrap_or(""))
        };
        let own = key(element);
        let parent = node.parent.and_then(|parent| doc.get_node(parent));
        let index = parent.map_or(0, |parent| {
            parent
                .children
                .iter()
                .take_while(|&&child| child != node_id)
                .filter(|&&child| doc.get_node(child).and_then(|child| child.element_data()).is_some_and(|other| key(other) == own))
                .count()
        });
        let path = format!("{path}/{own}#{index}");
        if let Some(rect) = rect_of(doc, node_id) {
            use std::fmt::Write as _;
            let _ = writeln!(out, "{path}	{:.1}	{:.1}	{:.1}	{:.1}", rect.x, rect.y, rect.width, rect.height);
        }
        if &*element.name.local != "svg" {
            for &child in &node.children {
                walk(doc, child, &path, out);
            }
        }
    }
    let mut out = String::new();
    if let Some(root) = doc.get_element_by_id("juniper") {
        walk(doc, root, "", &mut out);
    }
    out
}

fn center_target(doc: &BaseDocument, container: &str, target: &str) -> Option<(usize, f64, f64)> {
    let id = doc.get_element_by_id(container)?;
    let node = doc.get_node(id)?;
    let container = rect_by_id(doc, container)?;
    let target = rect_by_id(doc, target)?;
    let from = node.scroll_offset.y;
    let to = from + (target.y + target.height / 2.0) - (container.y + container.height / 2.0);
    Some((
        id,
        from,
        to.clamp(0.0, node.final_layout.scroll_height().into()),
    ))
}

/// Applies the focus and selection actions; `returned` is the focus `TakeFocus` replaced.
fn move_focus(doc: &mut BaseDocument, action: &Action, returned: &mut Option<(usize, u64)>) {
    match action {
        Action::Focus(id) | Action::TakeFocus(id) => {
            if matches!(action, Action::TakeFocus(_)) {
                *returned = doc.get_focussed_node_id()
                    .and_then(|id| doc.get_node(id).map(|node| (id, node.instance)));
            }
            if let Some(node) = doc.get_element_by_id(id) {
                doc.set_focus_to(node);
            }
        }
        Action::ReturnFocus => {
            let node = returned.take().filter(|(id, instance)| {
                doc.get_node(*id)
                    .is_some_and(|node| node.instance == *instance && node.flags.is_in_document())
            });
            match node {
                Some((id, _)) => {
                    doc.set_focus_to(id);
                }
                None => doc.clear_focus(),
            }
        }
        Action::Reveal { list, start } => reveal(doc, list, *start),
        _ => {}
    }
}

fn reveal(doc: &mut BaseDocument, list: &str, start: bool) {
    const MARGIN: f64 = 8.0;
    let Some(id) = doc.get_element_by_id(list) else {
        return;
    };
    let selected = doc.query_selector(&format!("#{list} [aria-selected=\"true\"]")).ok().flatten();
    let scroll = if start {
        doc.get_node(id).map_or(0.0, |node| -node.scroll_offset.y)
    } else if let Some((list, row)) = rect_of(doc, id).zip(selected.and_then(|row| rect_of(doc, row))) {
        let above = row.y - MARGIN - list.y;
        let below = row.y + row.height + MARGIN - list.y - list.height;
        if above < 0.0 { above } else { below.max(0.0) }
    } else {
        0.0
    };
    scroll_node(doc, id, 0.0, scroll);
}

fn scroll_node(doc: &mut BaseDocument, id: usize, x: f64, y: f64) {
    if !x.is_finite() || !y.is_finite() {
        return;
    }
    if let Some(node) = doc.get_node(id) {
        let x = x.clamp(
            -node.scroll_offset.x,
            (f64::from(node.final_layout.scroll_width()) - node.scroll_offset.x).max(0.0),
        );
        let y = y.clamp(
            -node.scroll_offset.y,
            (f64::from(node.final_layout.scroll_height()) - node.scroll_offset.y).max(0.0),
        );
        doc.scroll_node_by(id, -x, -y);
    }
}

fn shortcut(
    key: &WinitKey,
    physical_key: PhysicalKey,
    mods: winit::keyboard::ModifiersState,
    text_input: bool,
    control: bool,
) -> Option<WindowEvent> {
    let ctrl = mods.control_key();
    let shift = mods.shift_key();
    let alt = mods.alt_key();
    let meta = mods.super_key();
    let key = match key {
        WinitKey::Named(NamedKey::BrowserBack) => Key::BrowserBack,
        WinitKey::Named(NamedKey::BrowserForward) => Key::BrowserForward,
        WinitKey::Named(NamedKey::MediaPlayPause) => Key::MediaPlayPause,
        WinitKey::Named(NamedKey::MediaTrackNext) => Key::MediaTrackNext,
        WinitKey::Named(NamedKey::MediaTrackPrevious) => Key::MediaTrackPrevious,
        WinitKey::Named(NamedKey::MediaStop) => Key::MediaStop,
        WinitKey::Named(NamedKey::ArrowLeft)
            if (ctrl ^ alt) && !shift && !meta && (!text_input || alt) =>
        {
            Key::ArrowLeft
        }
        WinitKey::Named(NamedKey::ArrowRight)
            if (ctrl ^ alt) && !shift && !meta && (!text_input || alt) =>
        {
            Key::ArrowRight
        }
        WinitKey::Named(NamedKey::ArrowUp) if ctrl && !alt && !shift && !meta && !text_input => {
            Key::ArrowUp
        }
        WinitKey::Named(NamedKey::ArrowDown) if ctrl && !alt && !shift && !meta && !text_input => {
            Key::ArrowDown
        }
        WinitKey::Named(NamedKey::Space) if !text_input && !control && mods.is_empty() => {
            Key::Character(" ".into())
        }
        WinitKey::Character(value)
            if !text_input && !control && mods.is_empty() && value.as_str() == " " =>
        {
            Key::Character(" ".into())
        }
        WinitKey::Character(value) if ctrl && !alt && !meta => {
            let value = if value.is_ascii() {
                value.to_ascii_lowercase()
            } else {
                match physical_key {
                    PhysicalKey::Code(KeyCode::KeyF) => "f",
                    PhysicalKey::Code(KeyCode::KeyK) => "k",
                    PhysicalKey::Code(KeyCode::KeyL) => "l",
                    PhysicalKey::Code(KeyCode::KeyM) => "m",
                    PhysicalKey::Code(KeyCode::Comma) => ",",
                    PhysicalKey::Code(KeyCode::Period) => ".",
                    _ => return None,
                }
                .into()
            };
            if (shift && !matches!(value.as_str(), "m" | "f"))
                || (!shift && !matches!(value.as_str(), "." | "," | "f" | "k" | "l"))
            {
                return None;
            }
            Key::Character(value)
        }
        WinitKey::Named(NamedKey::Escape) if mods.is_empty() && !text_input => Key::Escape,
        WinitKey::Named(NamedKey::F9) if mods.is_empty() => Key::F9,
        _ => return None,
    };
    let mut modifiers = Modifiers::empty();
    modifiers.set(Modifiers::CONTROL, ctrl);
    modifiers.set(Modifiers::SHIFT, shift);
    modifiers.set(Modifiers::ALT, alt);
    modifiers.set(Modifiers::META, meta);
    Some(WindowEvent::Shortcut { key, modifiers })
}

pub(in crate::desktop) fn launch(app: fn() -> Element, settings: &Settings) {
    run(app, settings, create_default_event_loop::<BlitzShellEvent>());
}

#[cfg(all(test, windows))]
pub(in crate::desktop) fn launch_fixture(app: fn() -> Element, settings: &Settings) {
    use winit::platform::windows::EventLoopBuilderExtWindows;
    let event_loop = winit::event_loop::EventLoop::with_user_event()
        .with_any_thread(true)
        .build()
        .expect("fixture event loop");
    run(app, settings, event_loop);
}

fn run(app: fn() -> Element, settings: &Settings, event_loop: winit::event_loop::EventLoop<BlitzShellEvent>) {
    #[cfg(windows)]
    use winit::platform::windows::WindowAttributesExtWindows;

    let proxy = event_loop.create_proxy();
    let doc = DioxusDocument::new(
        VirtualDom::new(app),
        DocumentConfig {
            net_provider: Some(Arc::new(super::resources::Assets::new(proxy.clone()))),
            font_ctx: Some(font_context()),
            ..Default::default()
        },
    );
    let theme = match settings.appearance {
        Theme::Dark => Some(WinitTheme::Dark),
        Theme::Light => Some(WinitTheme::Light),
        Theme::System => None,
    };
    let (size, min) = super::super::window_sizes(settings);
    let icon = super::super::window_icon()
        .and_then(|(rgba, width, height)| Icon::from_rgba(rgba, width, height).ok());
    let attributes = WindowAttributes::default()
        .with_title(APP_NAME)
        .with_theme(theme)
        .with_decorations(false)
        .with_visible(false)
        .with_window_icon(icon)
        .with_inner_size(LogicalSize::new(size[0], size[1]))
        .with_min_inner_size(LogicalSize::new(min[0], min[1]))
        .with_window_level(if settings.mini && settings.mini_on_top {
            WindowLevel::AlwaysOnTop
        } else {
            WindowLevel::Normal
        });
    #[cfg(windows)]
    let attributes = attributes.with_undecorated_shadow(true);
    let config =
        WindowConfig::with_attributes(Box::new(doc), DioxusNativeWindowRenderer::new(), attributes);
    let mut launcher = Launcher {
        app: BlitzApplication::new(proxy),
        pending: Some(config),
        window: None,
        scrolls: HashMap::new(),
        wheel: None,
        hover_stale: None,
        returned_focus: None,
        probe: FrameProbe::from_env(),
    };
    event_loop
        .run_app(&mut launcher)
        .expect("Juniper native event loop");
}

/// A document without a window, for tests of whole components.
#[cfg(test)]
pub(in crate::desktop) mod headless {
    use super::*;
    use blitz_dom::Document;
    use blitz_traits::events::{
        BlitzKeyEvent, BlitzMouseButtonEvent, KeyState, MouseEventButton, MouseEventButtons, UiEvent,
    };
    use blitz_traits::shell::{ColorScheme, Viewport};
    use dioxus::html::{Code, Location};

    thread_local! {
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

        pub(super) fn request_redraw(&self) {
            if let Some(window) = &self.window {
                window.request_redraw();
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
        /// The animation clock in seconds: it stands still unless a test moves it on.
        clock: f64,
    }

    /// Serves the pictures bundled with the app at once, and for every artwork address the app
    /// would fetch, [`Headless::photo`] as a PNG, so screenshots show pictures; nothing is
    /// fetched from the network.
    struct Embedded(Arc<Mutex<Vec<blitz_dom::net::Resource>>>);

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
            let Some(bytes) = super::super::resources::embedded(&request.url).or_else(|| {
                super::super::resources::artwork_pixels(&request.url).map(|pixels| photo_png(photo_side(pixels)))
            }) else {
                return;
            };
            let loaded = self.0.clone();
            let url = request.url.to_string();
            handler.bytes(doc_id, bytes, Arc::new(move |_, result| {
                if let Ok(resource) = result {
                    // As the app's own provider does: one decoded copy per address.
                    loaded.lock().unwrap().push(super::super::resources::shared(&url, resource));
                }
            }));
        }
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
            let mut doc = DioxusDocument::new(vdom, DocumentConfig {
                viewport: Some(Viewport::new(width, height, 1.0, ColorScheme::Dark)),
                font_ctx: Some(font_context()),
                net_provider: Some(Arc::new(Embedded(loaded.clone()))),
                ..Default::default()
            });
            add_stylesheets(&mut doc);
            doc.initial_build();
            let mut this = Self { doc, returned_focus: None, window, size: [width, height], closed: false, loaded, clock: 0.0 };
            this.settle();
            this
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
                        Action::Measure(id, sender) => {
                            if let Some(sender) = sender.lock().unwrap().take() {
                                let _ = sender.send(rect_by_id(&self.doc, id));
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
            self.doc.set_viewport(Viewport::new(width, height, 1.0, ColorScheme::Dark));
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
            let event = BlitzMouseButtonEvent {
                x: x as f32,
                y: y as f32,
                button: MouseEventButton::Main,
                buttons: MouseEventButtons::Primary,
                mods: Modifiers::empty(),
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
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout_fixture() -> Element {
        rsx! {
            div { class: "app", "data-renderer": "native", "data-content-width": "430 515 525 640 690",
                style: "--window-width:700px;--window-height:520px;--cq:4px;",
                header { id: "layout-header", class: "titlebar",
                    div { class: "transport-start", button { class: "icon-button", "Play" } }
                    div { id: "layout-player", class: "now",
                        div { id: "layout-art", class: "now-art" }
                        div { id: "layout-meta", class: "now-meta",
                            div { class: "now-heading", strong { class: "now-title", "Выберите трек" } }
                            div { class: "now-subtitle", span { "Juniper Music" } }
                        }
                    }
                    div { class: "title-end", button { class: "icon-button", "Close" } }
                }
                div { class: "workspace",
                    div { class: "sidebar" }
                    main { class: "content",
                        section { class: "settings-detail",
                            section { class: "setting-group",
                                h3 { class: "group-title", "Playback" }
                                div { id: "layout-settings-card", class: "group-card",
                                    div { class: "setting-row", "data-layout": "dropdown",
                                        div { class: "setting-text", "Output quality" }
                                        div { class: "setting-control", "data-dropdown": "true",
                                            div { class: "native-dropdown",
                                                button { id: "layout-select", class: "native-select", "High Resolution Lossless" }
                                            }
                                        }
                                    }
                                    div { id: "layout-last-setting", class: "setting-row", "Playback" }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn titlebar_and_dropdown_keep_their_size_under_dpi_scaling() {
        use blitz_traits::shell::{ColorScheme, Viewport};
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let mut doc = DioxusDocument::new(VirtualDom::new(layout_fixture), DocumentConfig {
                viewport: Some(Viewport::new((700.0 * scale) as u32, (520.0 * scale) as u32, scale, ColorScheme::Dark)),
                ..Default::default()
            });
            add_stylesheets(&mut doc);
            doc.initial_build();
            doc.resolve(0.0);
            let header = rect_by_id(&doc, "layout-header").unwrap();
            let player = rect_by_id(&doc, "layout-player").unwrap();
            let art = rect_by_id(&doc, "layout-art").unwrap();
            let meta = rect_by_id(&doc, "layout-meta").unwrap();
            let card = rect_by_id(&doc, "layout-settings-card").unwrap();
            let last = rect_by_id(&doc, "layout-last-setting").unwrap();
            let select = rect_by_id(&doc, "layout-select").unwrap();
            assert!((header.height - 61.0).abs() <= 1.0, "{header:?} at {scale}");
            assert!(player.y >= header.y && player.y + player.height <= header.y + header.height, "{player:?} in {header:?} at {scale}");
            let top_gap = player.y - header.y;
            let bottom_gap = header.y + header.height - player.y - player.height;
            assert!((top_gap - bottom_gap).abs() <= 1.0, "{player:?} is off center in {header:?} at {scale}");
            // native.css: selects are --control-height (32 px) tall at every scale.
            assert!((select.height - 32.0).abs() <= 0.5 && select.width >= 160.0, "{select:?} at {scale}");
            assert!(meta.x >= art.x + art.width && meta.width > 100.0, "{meta:?} beside {art:?} at {scale}");
            assert!(last.y >= select.y + select.height && last.y + last.height <= card.y + card.height, "{last:?} within {card:?} at {scale}");
        }
    }

    #[test]
    fn enabled_controls_are_not_dimmed() {
        #[derive(Props, Clone, PartialEq)]
        struct Flag {
            off: bool,
        }
        #[allow(non_snake_case)]
        fn Fixture(flag: Flag) -> Element {
            let off = flag.off;
            rsx! {
                div { class: "app", "data-renderer": "native",
                    button { id: "enabled", class: "button", disabled: off, "Spring" }
                    button { id: "disabled", class: "button", disabled: !off, "Bloom" }
                }
            }
        }
        let mut doc = DioxusDocument::new(VirtualDom::new_with_props(Fixture, Flag { off: false }), DocumentConfig::default());
        add_stylesheets(&mut doc);
        doc.initial_build();
        doc.resolve(0.0);
        let opacity = |id: &str| {
            let node = doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap();
            node.primary_styles().unwrap().get_effects().opacity
        };
        assert_eq!(opacity("enabled"), 1.0);
        assert!(opacity("disabled") < 1.0);
    }

    #[test]
    fn dioxus_cleanup_preserves_a_new_template_in_a_recycled_slot() {
        fn fixture() -> Element {
            rsx! { div { id: "parent", span { id: "old" } } }
        }

        let mut doc = DioxusDocument::new(VirtualDom::new(fixture), DocumentConfig::default());
        doc.initial_build();
        let parent = doc.get_element_by_id("parent").unwrap();
        let old = doc.get_element_by_id("old").unwrap();
        {
            let mut mutation = doc.mutate();
            mutation.remove_node(old);
            mutation.remove_node_if_unparented(old);
        }
        doc.resolve(0.0);
        assert!(doc.get_node(old).is_none());

        let mut mutation = doc.mutate();
        let template = mutation.create_element(blitz_dom::qual_name!("div", html), Vec::new());
        assert_eq!(template, old);
        mutation.remove_node_if_unparented(old);
        mutation.append_children(parent, &[template]);
        assert_eq!(mutation.parent_id(template), Some(parent));
    }

    #[test]
    fn focus_does_not_return_to_an_unrelated_node_in_the_recycled_slot() {
        fn fixture() -> Element {
            rsx! { div { id: "parent", button { id: "original" } input { id: "search" } } }
        }

        let mut doc = DioxusDocument::new(VirtualDom::new(fixture), DocumentConfig::default());
        doc.initial_build();
        doc.resolve(0.0);
        let parent = doc.get_element_by_id("parent").unwrap();
        let original = doc.get_element_by_id("original").unwrap();
        doc.set_focus_to(original);
        let mut returned = None;
        move_focus(&mut doc, &Action::TakeFocus("search"), &mut returned);

        doc.mutate().remove_node(original);
        doc.resolve(0.0);
        {
            let mut mutation = doc.mutate();
            let replacement = mutation.create_element(blitz_dom::qual_name!("button", html), Vec::new());
            assert_eq!(replacement, original);
            mutation.append_children(parent, &[replacement]);
        }
        move_focus(&mut doc, &Action::ReturnFocus, &mut returned);
        assert_eq!(doc.get_focussed_node_id(), Some(doc.root_element().id));
    }

    #[test]
    fn scrolling_alone_does_not_restyle_or_relayout() {
        use blitz_traits::shell::{ColorScheme, Viewport};
        fn fixture() -> Element {
            rsx! {
                style { ".row:hover {{ color: red; }}" }
                main { id: "scroller", style: "width: 250px; height: 100px; overflow-y: auto;",
                    for index in 0..20 {
                        div { key: "{index}", id: "row{index}", class: "row", style: "height: 40px;", "Row {index}" }
                    }
                }
            }
        }

        let mut doc = DioxusDocument::new(VirtualDom::new(fixture), DocumentConfig::default());
        doc.initial_build();
        doc.resolve(0.0);
        assert!(!doc.needs_resolve());

        let scroller = doc.get_element_by_id("scroller").unwrap();
        doc.scroll_node_by(scroller, 0.0, -100.0);
        assert!(!doc.needs_resolve());

        // Hover, DOM and viewport changes are still picked up.
        assert!(doc.set_hover_to(20.0, 20.0));
        assert!(doc.needs_resolve());
        doc.resolve(0.0);
        assert!(!doc.needs_resolve());

        let row = doc.get_element_by_id("row3").unwrap();
        doc.mutate().set_attribute(row, blitz_dom::qual_name!("style", html), "height: 90px;");
        assert!(doc.needs_resolve());
        doc.resolve(0.0);
        assert_eq!(doc.get_node(row).unwrap().final_layout.size.height, 90.0);

        let width = doc.get_node(doc.root_element().id).unwrap().final_layout.size.width;
        doc.set_viewport(Viewport::new(500, 300, 1.0, ColorScheme::Light));
        assert!(doc.needs_resolve());
        doc.resolve(0.0);
        let resized = doc.get_node(doc.root_element().id).unwrap().final_layout.size.width;
        assert!(resized != width && resized == 500.0, "{width} -> {resized}");
    }

    #[test]
    fn a_shorter_page_clamps_the_previous_scroll_position() {
        fn fixture() -> Element {
            rsx! {
                main { id: "scroller", style: "width: 250px; height: 100px; overflow-y: auto;",
                    div { id: "page", style: "height: 850px;", "Page" }
                }
            }
        }

        let mut doc = DioxusDocument::new(VirtualDom::new(fixture), DocumentConfig::default());
        doc.initial_build();
        doc.resolve(0.0);

        let scroller = doc.get_element_by_id("scroller").unwrap();
        let page = doc.get_element_by_id("page").unwrap();
        doc.scroll_node_by(scroller, 0.0, -600.0);
        assert_eq!(doc.get_node(scroller).unwrap().scroll_offset.y, 600.0);

        doc.mutate().set_attribute(page, blitz_dom::qual_name!("style", html), "height: 150px;");
        doc.resolve(0.0);
        assert_eq!(doc.get_node(scroller).unwrap().scroll_offset.y, 50.0);
    }

    #[test]
    fn dropping_an_animating_node_stops_its_ticks() {
        fn fixture() -> Element {
            rsx! { div { div { id: "animated", style: "animation: fade 10s infinite;", "Animated" } } }
        }

        let mut doc = DioxusDocument::new(VirtualDom::new(fixture), DocumentConfig::default());
        doc.create_head_element("style", &[], &Some("@keyframes fade { from { opacity: 0.1 } to { opacity: 1 } }".into()));
        doc.initial_build();
        doc.resolve(0.0);
        assert!(doc.is_animating());

        let animated = doc.get_element_by_id("animated").unwrap();
        doc.mutate().remove_and_drop_node(animated);
        doc.resolve(0.5);
        assert!(!doc.is_animating());
    }

    #[test]
    fn changed_text_is_laid_out_again() {
        fn fixture() -> Element {
            let mut step = use_signal(|| 0);
            use_effect(move || {
                if step() < 2 {
                    step += 1;
                }
            });
            let title = ["Основные", "Тексты", "Синхронизация"][step()];
            rsx! {
                div { class: "app", "data-renderer": "native",
                    h2 { id: "title", "{title}" }
                    div { class: "group", h3 { id: "group", "{title}" } p { "row" } }
                    p { id: "inline", "Раздел: " strong { "{title}" } }
                }
            }
        }
        let mut doc = DioxusDocument::new(VirtualDom::new(fixture), DocumentConfig::default());
        add_stylesheets(&mut doc);
        doc.initial_build();
        doc.resolve(0.0);
        for _ in 0..4 {
            blitz_dom::Document::poll(&mut doc, None);
            doc.resolve(0.0);
        }
        for (id, expected) in [
            ("title", "Синхронизация"),
            ("group", "Синхронизация"),
            ("inline", "Раздел: Синхронизация"),
        ] {
            let node = doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap();
            let text = node
                .element_data()
                .and_then(|element| element.inline_layout_data.as_ref())
                .map(|layout| layout.text.as_str());
            assert_eq!(text, Some(expected), "#{id}");
        }
    }

    #[test]
    fn nowrap_text_stays_on_one_line_after_the_viewport_shrinks() {
        use blitz_traits::shell::{ColorScheme, Viewport};

        fn fixture() -> Element {
            let text = "Длинное название песни и список приглашённых исполнителей";
            rsx! {
                div { id: "compact", style: "width: 40vw; white-space: nowrap; overflow: hidden;", "{text}" }
                div { id: "wrap", style: "width: 40vw;", "{text}" }
            }
        }

        let mut doc = DioxusDocument::new(VirtualDom::new(fixture), DocumentConfig::default());
        doc.initial_build();
        for width in [1400, 420, 1400] {
            doc.set_viewport(Viewport::new(width, 600, 1.0, ColorScheme::Dark));
            doc.resolve(0.0);
            let lines = |id| {
                doc.get_node(doc.get_element_by_id(id).unwrap())
                    .unwrap().element_data().unwrap().inline_layout_data.as_ref().unwrap().layout.len()
            };
            assert_eq!(lines("compact"), 1, "viewport {width}");
            if width == 420 {
                assert!(lines("wrap") > 1);
            }
        }
    }

    #[test]
    fn titlebar_matches_the_webview_grid() {
        use blitz_traits::shell::{ColorScheme, Viewport};
        #[derive(Props, Clone, PartialEq)]
        struct Size {
            width: u32,
        }
        #[allow(non_snake_case)]
        fn Bar(size: Size) -> Element {
            let width = size.width;
            rsx! {
                div { class: "app", "data-renderer": "native",
                    style: "--window-width:{width}px;--window-height:740px;--cq:8px;",
                    header { id: "bar", class: "titlebar",
                        // Empty `if`s leave comment nodes that must not take grid cells.
                        if width == 0 { div { class: "mini-backdrop" } }
                        if width == 0 { div { class: "titlebar-drag" } }
                        div { id: "start", class: "transport-start",
                            button { class: "icon-button", "A" }
                            button { class: "icon-button", "B" }
                            button { class: "icon-button", "C" }
                        }
                        div { id: "now", class: "now",
                            span { id: "art", class: "cover now-art", "aria-hidden": "true" }
                            if width == 0 { span { class: "release-date-pill" } }
                            div { id: "meta", class: "now-meta",
                                div { class: "now-heading", strong { class: "now-title", "Выберите трек" } }
                                div { class: "now-subtitle", span { "Juniper Music" } }
                            }
                        }
                        div { id: "end", class: "title-end",
                            div { class: "player-tools",
                                div { class: "popover volume", button { id: "volume", class: "icon-button", "V" } }
                                button { class: "icon-button", "D" }
                                button { class: "icon-button", "E" }
                            }
                            div { class: "window-actions",
                                div { class: "window-drag" }
                                button { class: "icon-button window-button", "_" }
                                button { class: "icon-button window-button", "□" }
                                button { id: "close", class: "icon-button window-button window-close", "x" }
                            }
                        }
                    }
                }
            }
        }
        for width in [1192_u32, 900, 700] {
            let mut doc = DioxusDocument::new(
                VirtualDom::new_with_props(Bar, Size { width }),
                DocumentConfig {
                    viewport: Some(Viewport::new(width, 740, 1.0, ColorScheme::Dark)),
                    ..Default::default()
                },
            );
            add_stylesheets(&mut doc);
            doc.initial_build();
            doc.resolve(0.0);
            let bar = rect_by_id(&doc, "bar").unwrap();
            let now = rect_by_id(&doc, "now").unwrap();
            let end = rect_by_id(&doc, "end").unwrap();
            // style.css: --header-height = 52 px song card + 9 px.
            assert!((bar.height - 61.0).abs() <= 0.5, "{bar:?} at {width}");
            assert!((now.height - 52.0).abs() <= 0.5, "{now:?} at {width}");
            assert!(end.x + end.width <= f64::from(width) + 0.5, "{end:?} at {width}");
            let art = rect_by_id(&doc, "art").unwrap();
            let meta = rect_by_id(&doc, "meta").unwrap();
            let volume = rect_by_id(&doc, "volume").unwrap();
            let close = rect_by_id(&doc, "close").unwrap();
            // Every control sits on the bar's centre line, as in the WebView grid.
            for item in [now, end, volume, close] {
                let centre = item.y + item.height / 2.0;
                assert!((centre - 30.0).abs() <= 1.0, "{item:?} off the bar centre at {width}");
            }
            // style.css narrows the player tools to 26 px below 805 px.
            let tool = if width <= 805 { 26.0 } else { 32.0 };
            assert!((volume.width - tool).abs() <= 0.5 && (volume.height - 32.0).abs() <= 0.5, "{volume:?} at {width}");
            // Equal 30 px columns (favourite, menu) either side of the text.
            assert!((meta.x - (art.x + art.width + 30.0)).abs() <= 0.5, "{meta:?} beside {art:?} at {width}");
            assert!((now.x + now.width - meta.x - meta.width - 30.0).abs() <= 0.5, "{meta:?} in {now:?} at {width}");
            if width > 1030 {
                // Equal 1fr side columns centre the player in the content box (14 px left
                // padding, none on the right), capped at 444 px.
                let centre = now.x + now.width / 2.0;
                assert!((centre - (f64::from(width) + 14.0) / 2.0).abs() <= 1.0, "{now:?} at {width}");
                assert!((now.width - 444.0).abs() <= 0.5, "{now:?} at {width}");
            }
        }
    }

    #[test]
    fn featured_card_keeps_poster_proportions_and_rounded_clipping() {
        fn fixture() -> Element {
            rsx! {
                div { class: "app", style: "--cq:9px;--window-width:1192px;--window-height:740px",
                    div { class: "featured-grid", style: "width:900px",
                        article { class: "card-tile featured",
                            button { id: "poster", class: "music-card",
                                span { id: "poster-cover", class: "cover" }
                                span { class: "card-copy", "Featured playlist" }
                            }
                        }
                    }
                }
            }
        }

        let mut doc = DioxusDocument::new(VirtualDom::new(fixture), DocumentConfig::default());
        add_stylesheets(&mut doc);
        doc.initial_build();
        doc.resolve(0.0);

        let cover = rect_by_id(&doc, "poster-cover").unwrap();
        assert!((cover.height - cover.width * 1.25).abs() <= 1.0, "{cover:?}");

        let poster = doc.get_node(doc.get_element_by_id("poster").unwrap()).unwrap();
        let data = poster.stylo_element_data.borrow();
        let style = data.as_ref().unwrap().styles.primary();
        assert!(style.get_box().overflow_x.is_scrollable());
        let border = style.get_border();
        for corner in [
            &border.border_top_left_radius,
            &border.border_top_right_radius,
            &border.border_bottom_left_radius,
            &border.border_bottom_right_radius,
        ] {
            assert_eq!(corner.0.width.0.to_length().unwrap().px(), 10.0);
            assert_eq!(corner.0.height.0.to_length().unwrap().px(), 10.0);
        }
    }

    #[test]
    fn catalog_cards_keep_their_captions_below_the_cover() {
        fn fixture() -> Element {
            rsx! {
                div { class: "app", style: "--cq:9px;--window-width:1192px;--window-height:740px",
                    main { class: "content",
                        div { class: "discover-grid",
                            article { class: "card-tile featured",
                                button { id: "editorial-card", class: "music-card",
                                    span { id: "editorial-cover", class: "cover" }
                                    span { id: "editorial-caption", class: "card-copy",
                                        strong { "New Music Daily" }
                                        span { class: "card-editorial", "Every day, discover new music." }
                                    }
                                }
                            }
                        }
                        div { class: "cards one-row",
                            article { class: "card-tile",
                                button { id: "album-card", class: "music-card",
                                    span { id: "album-cover", class: "cover" }
                                    span { id: "album-caption", class: "card-copy",
                                        strong { "Album title" }
                                        span { "Artist name" }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        let mut doc = DioxusDocument::new(VirtualDom::new(fixture), DocumentConfig::default());
        add_stylesheets(&mut doc);
        doc.initial_build();
        doc.resolve(0.0);

        for (card, cover, caption) in [
            ("editorial-card", "editorial-cover", "editorial-caption"),
            ("album-card", "album-cover", "album-caption"),
        ] {
            let card = rect_by_id(&doc, card).unwrap();
            let cover = rect_by_id(&doc, cover).unwrap();
            let caption = rect_by_id(&doc, caption).unwrap();
            assert!(caption.height >= 25.0, "{caption:?}");
            assert!(caption.y >= cover.y + cover.height, "{caption:?} below {cover:?}");
            assert!(caption.y + caption.height <= card.y + card.height + 1.0, "{caption:?} inside {card:?}");
        }
    }

    #[test]
    fn lyrics_panel_uses_its_own_width_for_home_breakpoints() {
        use crate::desktop::native_content_width;

        let (lyrics_width, panel) = native_content_width(922.0, 58.0, true, false, false);
        let (queue_width, queue) = native_content_width(922.0, 58.0, false, true, false);
        assert!(lyrics_width <= 515.0 && queue_width > 515.0);
        assert!(panel > queue);
        let (overlay_width, _) = native_content_width(700.0, 58.0, true, false, false);
        let (full_width, _) = native_content_width(700.0, 58.0, false, false, false);
        assert_eq!(overlay_width, full_width);
    }

    #[test]
    fn lyrics_popover_reserves_room_for_expanded_options() {
        use blitz_traits::shell::{ColorScheme, Viewport};

        fn fixture() -> Element {
            rsx! {
                div { class: "app", "data-renderer": "native", style: "--window-width:922px;--window-height:884px",
                    div { class: "popover-body native-popover lyrics-options-body",
                        style: "top:76px;right:8px;max-height:600px;",
                        div { id: "animation-row", class: "setting-row", "data-layout": "dropdown",
                            span { id: "animation-label", class: "setting-text", "Анимация текста" }
                            div { class: "setting-control",
                                div { class: "inline-dropdown",
                                    button { id: "animation-trigger", class: "native-select", "Spring" }
                                    div { class: "inline-dropdown-options",
                                        button { class: "dropdown-item", "Spring" }
                                        button { id: "animation-last", class: "dropdown-item", "Bloom" }
                                    }
                                }
                            }
                        }
                        div { id: "background-row", class: "setting-row", "data-layout": "dropdown",
                            span { class: "setting-text", "Фон текста" }
                            div { class: "setting-control",
                                div { class: "inline-dropdown",
                                    button { class: "native-select", "Динамический" }
                                }
                            }
                        }
                    }
                }
            }
        }

        let mut doc = DioxusDocument::new(VirtualDom::new(fixture), DocumentConfig {
            viewport: Some(Viewport::new(922, 884, 1.0, ColorScheme::Dark)),
            ..Default::default()
        });
        add_stylesheets(&mut doc);
        doc.initial_build();
        doc.resolve(0.0);
        let animation = rect_by_id(&doc, "animation-row").unwrap();
        let label = rect_by_id(&doc, "animation-label").unwrap();
        let trigger = rect_by_id(&doc, "animation-trigger").unwrap();
        let last = rect_by_id(&doc, "animation-last").unwrap();
        let background = rect_by_id(&doc, "background-row").unwrap();
        assert!((label.y - trigger.y).abs() <= 1.0, "{label:?} beside {trigger:?}");
        assert!(last.y >= trigger.y + trigger.height);
        assert!(last.y + last.height <= animation.y + animation.height);
        assert!(background.y >= animation.y + animation.height);
    }

    #[test]
    fn custom_border_keeps_client_coordinates_and_corners() {
        assert_eq!(
            resize_edge((2.0, 3.0), [800.0, 600.0]),
            Some(ResizeDirection::NorthWest)
        );
        assert_eq!(
            resize_edge((400.0, 598.0), [800.0, 600.0]),
            Some(ResizeDirection::South)
        );
        assert_eq!(resize_edge((400.0, 20.0), [800.0, 600.0]), None);
        assert_eq!(resize_edge((-1.0, 590.0), [800.0, 600.0]), None);
    }

    #[test]
    fn typing_spaces_in_search_does_not_toggle_playback() {
        assert!(
            shortcut(
                &WinitKey::Named(NamedKey::Space),
                PhysicalKey::Code(KeyCode::Space),
                winit::keyboard::ModifiersState::empty(),
                true,
                false
            )
            .is_none()
        );
        assert!(
            shortcut(
                &WinitKey::Named(NamedKey::MediaPlayPause),
                PhysicalKey::Code(KeyCode::MediaPlayPause),
                winit::keyboard::ModifiersState::empty(),
                true,
                false
            )
            .is_some()
        );
    }

    #[test]
    fn search_shortcut_works_in_russian_layout() {
        use winit::keyboard::ModifiersState;

        let key = WinitKey::Character("а".into());
        let code = PhysicalKey::Code(KeyCode::KeyF);
        let event = shortcut(&key, code, ModifiersState::CONTROL, false, false);
        assert!(matches!(
            event,
            Some(WindowEvent::Shortcut { key: Key::Character(key), .. }) if key == "f"
        ));
        assert!(shortcut(&key, code, ModifiersState::empty(), true, false).is_none());
        let event = shortcut(
            &WinitKey::Character("л".into()),
            PhysicalKey::Code(KeyCode::KeyK),
            ModifiersState::CONTROL,
            true,
            false,
        );
        assert!(matches!(
            event,
            Some(WindowEvent::Shortcut { key: Key::Character(key), .. }) if key == "k"
        ));
        assert!(shortcut(
            &key, code, ModifiersState::CONTROL | ModifiersState::ALT, true, false,
        ).is_none());
    }

    #[test]
    fn select_all_in_russian_text_input_replaces_the_selection() {
        use blitz_dom::Document;
        use blitz_traits::events::{BlitzKeyEvent, KeyState, UiEvent};
        use dioxus::html::{Code, Location};

        fn fixture() -> Element {
            rsx! { input { id: "search", r#type: "search", value: "Apple Music" } }
        }

        let mut doc = DioxusDocument::new(VirtualDom::new(fixture), DocumentConfig::default());
        doc.initial_build();
        doc.resolve(0.0);
        let input = doc.get_element_by_id("search").unwrap();
        doc.set_focus_to(input);
        for (key, code, modifiers) in [
            ("ф", Code::KeyA, Modifiers::CONTROL),
            ("я", Code::KeyZ, Modifiers::empty()),
        ] {
            doc.handle_ui_event(UiEvent::KeyDown(BlitzKeyEvent {
                key: Key::Character(key.into()),
                code,
                modifiers,
                location: Location::Standard,
                is_auto_repeating: false,
                is_composing: false,
                state: KeyState::Pressed,
                text: Some(key.into()),
            }));
        }

        let node = doc.get_node(input).unwrap();
        let editor = &node.element_data().unwrap().text_input_data().unwrap().editor;
        assert_eq!(editor.raw_text(), "я");
    }

    #[test]
    fn releasing_over_a_button_pressed_elsewhere_does_not_click() {
        use blitz_dom::Document;
        use blitz_traits::events::{
            BlitzMouseButtonEvent, MouseEventButton, MouseEventButtons, UiEvent,
        };

        fn fixture() -> Element {
            let mut clicked = use_signal(|| false);
            rsx! {
                div { id: "space", style: "width: 160px; height: 50px;" }
                button { id: "tab", "data-clicked": clicked().to_string(),
                    style: "display: block; width: 160px; height: 40px;",
                    onclick: move |_| clicked.set(true), "Плейлисты"
                }
            }
        }

        let mut doc = DioxusDocument::new(VirtualDom::new(fixture), DocumentConfig::default());
        doc.initial_build();
        doc.resolve(0.0);
        let button = doc.get_element_by_id("tab").unwrap();
        let blank = doc.get_element_by_id("space").unwrap();
        let pointer = |id, buttons| {
            let point = doc.get_node(id).unwrap().absolute_position(3.0, 3.0);
            let hit = doc.hit(point.x, point.y).unwrap();
            assert!(doc.node_chain(hit.node_id).contains(&id), "#{id}: {point:?}");
            BlitzMouseButtonEvent {
                x: point.x,
                y: point.y,
                button: MouseEventButton::Main,
                buttons,
                mods: Modifiers::empty(),
            }
        };
        let start = pointer(blank, MouseEventButtons::Primary);
        let end = pointer(button, MouseEventButtons::None);
        let clicked = |doc: &DioxusDocument| {
            doc.get_node(button).unwrap().attr(blitz_dom::LocalName::from("data-clicked")) == Some("true")
        };

        doc.handle_ui_event(UiEvent::MouseMove(start.clone()));
        doc.handle_ui_event(UiEvent::MouseDown(start));
        doc.handle_ui_event(UiEvent::MouseMove(end.clone()));
        doc.handle_ui_event(UiEvent::MouseUp(end.clone()));
        doc.poll(None);
        assert!(!clicked(&doc));

        doc.handle_ui_event(UiEvent::MouseDown(BlitzMouseButtonEvent {
            buttons: MouseEventButtons::Primary,
            ..end.clone()
        }));
        doc.handle_ui_event(UiEvent::MouseUp(end));
        doc.poll(None);
        assert!(clicked(&doc));
    }

    #[test]
    fn focused_button_responds_to_enter_and_space() {
        use blitz_dom::Document;
        use blitz_traits::events::{BlitzKeyEvent, KeyState, UiEvent};
        use dioxus::html::{Code, Location};

        fn fixture() -> Element {
            let mut count = use_signal(|| 0);
            rsx! { button { id: "nav", "data-count": count().to_string(), onclick: move |_| count += 1, "Медиатека" } }
        }

        let mut doc = DioxusDocument::new(VirtualDom::new(fixture), DocumentConfig::default());
        doc.initial_build();
        doc.resolve(0.0);
        let id = doc.get_element_by_id("nav");
        assert_eq!(doc.focus_next_node(), id);
        let id = id.unwrap();
        for (key, code, expected) in [(Key::Enter, Code::Enter, "1"), (Key::Character(" ".into()), Code::Space, "2")] {
            assert_eq!(doc.get_focussed_node_id(), Some(id));
            doc.handle_ui_event(UiEvent::KeyDown(BlitzKeyEvent {
                key,
                code,
                modifiers: Modifiers::empty(),
                location: Location::Standard,
                is_auto_repeating: false,
                is_composing: false,
                state: KeyState::Pressed,
                text: None,
            }));
            doc.poll(None);
            doc.resolve(0.0);
            assert_eq!(doc.get_node(id).unwrap().attr(blitz_dom::LocalName::from("data-count")), Some(expected));
        }
    }
}
