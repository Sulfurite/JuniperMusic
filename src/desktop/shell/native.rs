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
    native: Arc<winit::window::Window>,
    proxy: EventLoopProxy<BlitzShellEvent>,
    notifications: Rc<Notifications>,
}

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

    pub(in crate::desktop) async fn measure(&self, id: String) -> Option<ElementRect> {
        let (sender, receiver) = oneshot::channel();
        self.send(Action::Measure(id, Mutex::new(Some(sender))));
        receiver.await.ok().flatten()
    }

    pub(in crate::desktop) fn scroll_by(&self, id: &str, x: f64, y: f64) {
        self.send(Action::ScrollBy(id.into(), x, y));
    }

    pub(in crate::desktop) fn scroll_into_view(&self, container: &str, target: &str, smooth: bool) {
        self.send(Action::Center {
            container: container.into(),
            target: target.into(),
            smooth,
        });
    }

    pub(in crate::desktop) fn focus(&self, id: &str) {
        self.send(Action::Focus(id.into()));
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
    ScrollBy(String, f64, f64),
    Center {
        container: String,
        target: String,
        smooth: bool,
    },
    Focus(String),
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

struct Launcher {
    app: BlitzApplication<DioxusNativeWindowRenderer>,
    pending: Option<WindowConfig<DioxusNativeWindowRenderer>>,
    window: Option<Window>,
    scrolls: HashMap<String, Scroll>,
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
            Action::DumpLayout(path) => {
                doc.resolve(animation_time);
                let _ = std::fs::write(path, layout_dump(doc));
            }
            Action::Focus(id) => {
                if let Some(node) = doc.get_element_by_id(id) {
                    doc.set_focus_to(node);
                    view.request_redraw();
                }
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
                native: view.window.clone(),
                proxy: self.app.proxy.clone(),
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
                }
                None
            }
            NativeEvent::MouseWheel { .. } => {
                self.scrolls.clear();
                let (x, y) = view.mouse_pos;
                Some(WindowEvent::Wheel {
                    x: x.into(),
                    y: y.into(),
                })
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
        const LENGTH: Duration = Duration::from_millis(290);
        if let Some(window) = &self.window
            && !self.scrolls.is_empty()
            && let Some(view) = self.app.windows.get_mut(&window.native.id())
        {
            let doc = view.downcast_doc_mut::<DioxusDocument>();
            let now = Instant::now();
            let mut changed = false;
            self.scrolls.retain(|id, scroll| {
                let Some(node_id) = doc.get_element_by_id(id) else {
                    return false;
                };
                let Some(node) = doc.get_node(node_id) else {
                    return false;
                };
                let progress = (now.duration_since(scroll.started).as_secs_f64()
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
            if changed {
                view.request_redraw();
            }
        }
        event_loop.set_control_flow(if self.scrolls.is_empty() {
            ControlFlow::Wait
        } else {
            ControlFlow::WaitUntil(Instant::now() + FRAME)
        });
    }
}

fn add_stylesheets(doc: &mut DioxusDocument) {
    for css in [
        include_str!("../style.css"),
        include_str!("../spicy-lyrics.css"),
        include_str!("../native.css"),
        include_str!("../blitz.css"),
        include_str!("../glass.css"),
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
                    PhysicalKey::Code(KeyCode::KeyL) => "l",
                    PhysicalKey::Code(KeyCode::KeyM) => "m",
                    PhysicalKey::Code(KeyCode::Comma) => ",",
                    PhysicalKey::Code(KeyCode::Period) => ".",
                    _ => return None,
                }
                .into()
            };
            if (shift && !matches!(value.as_str(), "m" | "f"))
                || (!shift && !matches!(value.as_str(), "." | "," | "f" | "l"))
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
        probe: FrameProbe::from_env(),
    };
    event_loop
        .run_app(&mut launcher)
        .expect("Juniper native event loop");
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
            assert!(select.height >= 35.0 && select.width >= 160.0, "{select:?} at {scale}");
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
            // style.css: --header-height = 48 px player + 13 px.
            assert!((bar.height - 61.0).abs() <= 0.5, "{bar:?} at {width}");
            assert!((now.height - 48.0).abs() <= 0.5, "{now:?} at {width}");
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
            assert!((meta.x - (art.x + art.width + 4.0)).abs() <= 0.5, "{meta:?} beside {art:?} at {width}");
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
    fn artist_release_card_follows_its_heading_without_extra_space() {
        use blitz_traits::shell::{ColorScheme, Viewport};

        fn fixture() -> Element {
            rsx! {
                div { class: "app", style: "--window-width:1100px;--window-height:750px;--cq:10px;",
                    main { class: "content artist-content",
                        div { class: "artist-highlights",
                            section { class: "artist-release",
                                h2 { id: "release-heading", "Последний релиз" }
                                button { id: "release-card", class: "artist-release-layout artist-release-link",
                                    span { id: "release-cover", class: "cover" }
                                    span { id: "release-copy", class: "artist-release-copy",
                                        time { "4 декабря 2026" }
                                        strong { "Просто люди - Single" }
                                        span { class: "subtle", "1 трек" }
                                    }
                                }
                            }
                            section { class: "artist-top",
                                h2 { button { class: "section-link", "Популярные песни" } }
                                div { class: "artist-top-grid two-columns",
                                    for track in ["ЗНАК", "Мало 2.0", "Вторилась", "Риски", "Трезво", "Младшая сестра"] {
                                        div { "{track}" }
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
        doc.set_viewport(Viewport::new(1100, 750, 1.0, ColorScheme::Dark));
        doc.initial_build();
        doc.resolve(0.0);

        let heading = rect_by_id(&doc, "release-heading").unwrap();
        let card = rect_by_id(&doc, "release-card").unwrap();
        let cover = rect_by_id(&doc, "release-cover").unwrap();
        let copy = rect_by_id(&doc, "release-copy").unwrap();
        let gap = cover.y - heading.y - heading.height;
        assert!((11.0..=13.0).contains(&gap), "release cover gap: {gap}px");
        assert!((120.0..=163.0).contains(&cover.width), "{cover:?}");
        assert!((cover.width - cover.height).abs() <= 1.0, "{cover:?}");
        assert!(copy.x >= cover.x + cover.width + 13.0, "{cover:?} / {copy:?}");
        assert!(card.height <= cover.height.max(copy.height) + 1.0, "{card:?} / {cover:?} / {copy:?}");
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
