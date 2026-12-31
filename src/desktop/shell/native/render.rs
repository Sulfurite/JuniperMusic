//! The event loop: creating the window, rendering frames and dispatching winit events.

use super::*;

pub(super) struct Launcher {
    pub(super) app: BlitzApplication<DioxusNativeWindowRenderer>,
    pub(super) pending: Option<WindowConfig<DioxusNativeWindowRenderer>>,
    pub(super) window: Option<Window>,
    pub(super) start_hidden: bool,
    pub(super) initial_zoom: f32,
    pub(super) scrolls: HashMap<String, Scroll>,
    pub(super) wheel: Option<WheelScroll>,
    /// When content last moved under a resting pointer, whose `:hover` is then out of date.
    pub(super) hover_stale: Option<Instant>,
    resize_cursor: Option<ResizeDirection>,
    /// The element focused before `Action::TakeFocus`.
    pub(super) returned_focus: Option<(usize, u64)>,
    pub(super) probe: Option<FrameProbe>,
    pub(super) pace: Pace,
}

/// Behind another window, often a game, the picture is redrawn only this often.
pub(super) const BACKGROUND_FRAME: Duration = Duration::from_millis(250);
/// How often a frame is asked for while the last one did not reach the screen.
pub(super) const RETRY_FRAME: Duration = Duration::from_millis(500);

/// How often the window draws.
#[derive(Default)]
pub(super) struct Pace {
    pub(super) background: bool,
    pub(super) painted: Option<Instant>,
    /// A frame held back in the background, and when it may be drawn.
    pub(super) deferred: Option<Instant>,
}

impl Pace {
    pub(super) fn set_focused(&mut self, focused: bool) {
        self.background = !focused;
        if focused {
            self.deferred = None;
        }
    }

    /// Whether a frame may be drawn now; a held one is remembered for later.
    pub(super) fn allow(&mut self, now: Instant) -> bool {
        if self.background
            && let Some(painted) = self.painted
            && now < painted + BACKGROUND_FRAME
        {
            self.deferred = Some(painted + BACKGROUND_FRAME);
            return false;
        }
        self.painted = Some(now);
        self.deferred = None;
        true
    }

    /// Plans the next redraw and wakeup deadline in `about_to_wait` for deferred background
    /// frames and broken-surface retries.
    pub(super) fn next_wait(&mut self, now: Instant, surface_broken: bool) -> (bool, Option<Instant>) {
        let mut redraw = false;
        let mut wake: Option<Instant> = None;
        if surface_broken {
            let due = self.painted.map_or(now, |painted| painted + RETRY_FRAME);
            if now >= due {
                redraw = true;
                wake = Some(now + RETRY_FRAME);
            } else {
                wake = Some(due);
            }
        }
        if let Some(due) = self.deferred {
            if now >= due {
                self.deferred = None;
                redraw = true;
            } else {
                wake = Some(wake.map_or(due, |wake| wake.min(due)));
            }
        }
        (redraw, wake)
    }
}

/// Animated covers only run when the window is both visible and in the foreground.
#[cfg(any(windows, test))]
pub(super) fn animated_covers_visible(background: bool, window_visible: bool) -> bool {
    !background && window_visible
}

/// `JUNIPER_FRAME_PROBE=1` prints whole-frame timings: poll, style, layout, paint and present.
/// The AnyRender patch prints the Vello part of the same frames separately.
pub(super) struct FrameProbe {
    pub(super) started: Instant,
    pub(super) frames: u32,
    pub(super) busy: Duration,
    pub(super) longest: Duration,
}

impl FrameProbe {
    pub(super) fn from_env() -> Option<Self> {
        std::env::var_os("JUNIPER_FRAME_PROBE").map(|_| Self::new())
    }

    pub(super) fn new() -> Self {
        Self {
            started: Instant::now(),
            frames: 0,
            busy: Duration::ZERO,
            longest: Duration::ZERO,
        }
    }

    pub(super) fn record(&mut self, frame: Duration) {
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
    pub(super) fn animate(&mut self, now: Instant) -> bool {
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
    pub(super) fn refresh_hover(&mut self) {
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

    pub(super) fn notify(&mut self, id: WindowId, event: WindowEvent) {
        if let (Some(window), Some(view)) = (&self.window, self.app.windows.get_mut(&id)) {
            let doc = view.downcast_doc_mut::<DioxusDocument>();
            doc.vdom
                .in_scope(ScopeId::ROOT, || window.notifications.emit(event));
            view.poll();
        }
    }

    pub(super) fn handle_embedder(&mut self, event_loop: &ActiveEventLoop, action: &WindowAction) {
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
                // While dragging, keep the insertion marker on the row that scrolled
                // under the stationary pointer.
                if view.buttons == blitz_traits::events::MouseEventButtons::Primary {
                    self.refresh_hover();
                }
            }
            Action::Center {
                container,
                target,
                smooth,
            } => {
                // A just-activated lyric can change height or reveal an interlude.
                doc.resolve(animation_time);
                let center = center_target(doc, container, target);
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
            Action::SetZoom(zoom) => {
                doc.zoom_to(*zoom);
                view.request_redraw();
                self.notify(id, WindowEvent::Resized);
            }
            Action::Visibility(visible) => {
                view.is_visible = *visible;
                if *visible {
                    view.request_redraw();
                }
                #[cfg(windows)]
                {
                    let covers_visible = animated_covers_visible(
                        self.pace.background,
                        self.window.as_ref().is_some_and(Window::is_visible),
                    );
                    if super::super::super::artwork::refresh_visibility(
                        view.downcast_doc_mut::<DioxusDocument>(),
                        covers_visible,
                    ) {
                        view.poll();
                    }
                }
                if *visible {
                    super::super::super::system_media::on_window_shown();
                } else {
                    super::super::super::system_media::on_window_hidden();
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
            let notifications = Rc::new(Notifications::default());
            notifications.zoom.set(self.initial_zoom);
            if self.start_hidden {
                notifications.hidden.set(true);
            }
            // Tests build `Window` from stand-in types; here the conversions are the identity.
            #[allow(clippy::useless_conversion)]
            let shell = Window {
                native: view.window.clone().into(),
                proxy: self.app.proxy.clone().into(),
                notifications,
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
            if (self.initial_zoom - 1.0).abs() > f32::EPSILON {
                doc.zoom_to(self.initial_zoom);
            }
            self.app.windows.insert(id, view);
        }
        self.app.resumed(event_loop);
        if let Some(window) = &self.window {
            let visible = !window.is_hidden();
            window.native.set_visible(visible);
            if let Some(view) = self.app.windows.get_mut(&window.native.id()) {
                view.is_visible = visible;
                if visible {
                    view.request_redraw();
                }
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
        if let NativeEvent::Focused(focused) = event {
            self.pace.set_focused(focused);
            // The picture may have gone stale behind a full-screen game.
            if focused {
                anyrender_vello::health::request_refresh();
            }
            view.request_redraw();
        }
        let zoom = self.window.as_ref().map_or(1.0, Window::zoom);
        // Blitz's own wheel handling scrolls 20 px a notch; this one scrolls like Windows apps.
        if let NativeEvent::MouseWheel { delta, .. } = event {
            self.scrolls.clear();
            let now = Instant::now();
            let mouse = view.mouse_pos;
            let shift = view.keyboard_modifiers.state().shift_key();
            let scale = view.window.scale_factor() * f64::from(zoom);
            let page = logical_size(&view.window).map(|size| f64::from(size / zoom) * 0.875);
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
            NativeEvent::CursorLeft { .. } | NativeEvent::Focused(false) => Some(WindowEvent::PointerCancelled),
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
        let resize_enabled = !view.window.is_maximized() && view.window.fullscreen().is_none();
        if let NativeEvent::MouseInput { state, button: MouseButton::Left, .. } = &event
            && state.is_pressed() && resize_enabled
            && let Some(direction) = resize_in_view(view.mouse_pos, logical_size(&view.window), zoom)
            && start_resize(&view.window, direction)
        {
            return;
        }
        let moved = matches!(event, NativeEvent::CursorMoved { .. });
        if (!resize_enabled || matches!(event, NativeEvent::CursorLeft { .. } | NativeEvent::Focused(false)))
            && self.resize_cursor.take().is_some()
        {
            view.window.set_cursor(winit::window::CursorIcon::Default);
        }
        if matches!(notice, Some(WindowEvent::Shortcut { .. })) {
            self.notify(id, notice.unwrap());
            return;
        }
        let redraw = matches!(event, NativeEvent::RedrawRequested);
        if redraw && !self.pace.allow(Instant::now()) {
            view.poll();
            return;
        }
        let occlusion = matches!(
            event,
            NativeEvent::Occluded(_) | NativeEvent::Resized(_) | NativeEvent::Focused(_)
        );
        let started = (redraw && self.probe.is_some()).then(Instant::now);
        if redraw {
            view.poll();
        }
        if redraw && (self.wheel.is_some() || !self.scrolls.is_empty()) {
            self.animate(Instant::now());
        }
        // blitz-shell 0.2.3 divides CursorMoved by window.scale_factor() without accounting for
        // document zoom. Divide physical coordinates by zoom so view.mouse_pos matches CSS layout.
        let event = match event {
            NativeEvent::CursorMoved {
                device_id,
                mut position,
            } if (zoom - 1.0).abs() > f32::EPSILON => {
                position.x /= f64::from(zoom);
                position.y /= f64::from(zoom);
                NativeEvent::CursorMoved {
                    device_id,
                    position,
                }
            }
            other => other,
        };
        self.app.window_event(event_loop, id, event);
        // Blitz updates mouse_pos and the document cursor in window_event.
        if moved && resize_enabled && let Some(view) = self.app.windows.get(&id) {
            use winit::window::CursorIcon;
            let edge = resize_in_view(view.mouse_pos, logical_size(&view.window), zoom);
            if let Some(direction) = edge {
                view.window.set_cursor(CursorIcon::from(direction));
            } else if self.resize_cursor.is_some() {
                view.window.set_cursor(CursorIcon::Default);
            }
            self.resize_cursor = edge;
        }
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
            // Animated covers rest in the background, with their decoders.
            let visible = animated_covers_visible(
                self.pace.background,
                self.window.as_ref().is_some_and(Window::is_visible),
            );
            if super::super::super::artwork::refresh_visibility(
                view.downcast_doc_mut::<DioxusDocument>(),
                visible,
            ) && !redraw
            {
                view.poll();
            }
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
            } else if let Some(response) = payload.downcast_ref::<super::super::resources::Load>() {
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
        if let Some(window) = self.window.as_ref().filter(|window| window.is_visible()) {
            let (redraw, pace_wake) = self.pace.next_wait(now, anyrender_vello::health::broken());
            if redraw {
                window.native.request_redraw();
            }
            if let Some(due) = pace_wake {
                wake = Some(wake.map_or(due, |wake| wake.min(due)));
            }
        }
        event_loop.set_control_flow(wake.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }
}

/// Blitz's fonts with Inter, the face style.css asks for, registered up front: the first frame
/// and the headless screenshots use it instead of a system fallback while `@font-face` loads.
pub(super) fn font_context() -> parley::FontContext {
    let mut fonts = parley::FontContext::default();
    for font in [
        include_bytes!("../../../../patches/blitz-dom/assets/moz-bullet-font.otf").as_slice(),
        include_bytes!("../../../../assets/Inter.ttf").as_slice(),
    ] {
        fonts.collection.register_fonts(parley::fontique::Blob::new(Arc::new(font)), None);
    }
    fonts
}

pub(super) fn add_stylesheets(doc: &mut DioxusDocument) {
    for css in [
        include_str!("../../style.css"),
        include_str!("../../search.css"),
        include_str!("../../spicy-lyrics.css"),
        include_str!("../../native.css"),
        include_str!("../../blitz.css"),
        include_str!("../../glass.css"),
        include_str!("../../settings.css"),
        include_str!("../../marketplace.css"),
        include_str!("../../themes.css"),
        include_str!("../../artist.css"),
        include_str!("../../cosmic.css"),
        include_str!("../../audio_ui.css"),
        include_str!("../../stats.css"),
    ] {
        doc.create_head_element("style", &[], &Some(css.into()));
    }
}

// The pointer is in CSS pixels. Window geometry and the native five-pixel
// resize margin use Windows logical pixels after DPI conversion.
pub(super) fn resize_in_view((x, y): (f32, f32), size: [f32; 2], zoom: f32) -> Option<ResizeDirection> {
    resize_edge((x * zoom, y * zoom), size)
}

#[cfg(windows)]
fn start_resize(window: &winit::window::Window, direction: ResizeDirection) -> bool {
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::{
        Foundation::{HWND, LPARAM, POINT, WPARAM},
        UI::{Input::KeyboardAndMouse::ReleaseCapture, WindowsAndMessaging::{
            GetCursorPos, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTLEFT, HTRIGHT,
            HTTOP, HTTOPLEFT, HTTOPRIGHT, PostMessageW, WM_NCLBUTTONDOWN,
        }},
    };
    let Some(RawWindowHandle::Win32(raw)) = window.window_handle().ok().map(|h| h.as_raw()) else {
        return false;
    };
    let hit = match direction {
        ResizeDirection::NorthWest => HTTOPLEFT,
        ResizeDirection::North => HTTOP,
        ResizeDirection::NorthEast => HTTOPRIGHT,
        ResizeDirection::East => HTRIGHT,
        ResizeDirection::SouthEast => HTBOTTOMRIGHT,
        ResizeDirection::South => HTBOTTOM,
        ResizeDirection::SouthWest => HTBOTTOMLEFT,
        ResizeDirection::West => HTLEFT,
    };
    let mut pt = POINT::default();
    // SAFETY: this is the live winit window on its owning thread. The posted
    // message contains only integers. Preserve signed multi-monitor coordinates.
    unsafe {
        if GetCursorPos(&mut pt).is_err() { return false; }
        let coords = u32::from(pt.x as u16) | (u32::from(pt.y as u16) << 16);
        let _ = ReleaseCapture();
        PostMessageW(Some(HWND(raw.hwnd.get() as _)), WM_NCLBUTTONDOWN,
            WPARAM(hit as usize), LPARAM(coords as isize)).is_ok()
    }
}

#[cfg(not(windows))]
fn start_resize(window: &winit::window::Window, direction: ResizeDirection) -> bool {
    window.drag_resize_window(direction).is_ok()
}

pub(super) fn logical_size(window: &winit::window::Window) -> [f32; 2] {
    let size = window.inner_size().to_logical::<f32>(window.scale_factor());
    [size.width, size.height]
}

pub(super) fn rect_by_id(doc: &BaseDocument, id: &str) -> Option<ElementRect> {
    rect_of(doc, doc.get_element_by_id(id)?)
}

pub(super) fn rect_of(doc: &BaseDocument, node_id: usize) -> Option<ElementRect> {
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

/// One line per element box, keyed like the WebView dump (`super::super::LAYOUT_DUMP_SCRIPT`).
pub(super) fn layout_dump(doc: &BaseDocument) -> String {
    fn walk(doc: &BaseDocument, node_id: usize, path: &str, out: &mut String) {
        let Some(node) = doc.get_node(node_id) else { return };
        let Some(element) = node.element_data() else { return };
        let key = |element: &blitz_dom::node::ElementData| {
            super::super::layout_key(&element.name.local, element.attr(blitz_dom::local_name!("class")).unwrap_or(""))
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

pub(super) fn run(app: fn() -> Element, settings: &Settings, event_loop: winit::event_loop::EventLoop<BlitzShellEvent>) {
    #[cfg(windows)]
    use winit::platform::windows::WindowAttributesExtWindows;

    let proxy = event_loop.create_proxy();
    let doc = DioxusDocument::new(
        VirtualDom::new(app),
        DocumentConfig {
            net_provider: Some(Arc::new(super::super::resources::Assets::new(proxy.clone()))),
            font_ctx: Some(font_context()),
            ..Default::default()
        },
    );
    let theme = match settings.appearance {
        Theme::Dark => Some(WinitTheme::Dark),
        Theme::Light => Some(WinitTheme::Light),
        Theme::System => None,
    };
    let (size, min) = super::super::super::window_sizes(settings);
    let icon = super::super::super::window_icon()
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
    anyrender_vello::health::set_logger(|message| crate::journal::warn("renderer", message));
    let mut launcher = Launcher {
        app: BlitzApplication::new(proxy),
        pending: Some(config),
        window: None,
        start_hidden: crate::desktop::tray::start_hidden(settings, crate::instance::launched_at_login()),
        initial_zoom: crate::model::clamp_ui_scale(settings.ui_scale),
        scrolls: HashMap::new(),
        wheel: None,
        hover_stale: None,
        resize_cursor: None,
        returned_focus: None,
        probe: FrameProbe::from_env(),
        pace: Pace::default(),
    };
    event_loop
        .run_app(&mut launcher)
        .expect("Juniper native event loop");
}
