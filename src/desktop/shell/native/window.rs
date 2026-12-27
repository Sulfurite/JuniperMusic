//! The window as components see it: actions, focus, notifications and listeners.

use super::*;

pub(super) type Listener = Rc<RefCell<dyn FnMut(WindowEvent)>>;

pub(super) struct Notifications {
    pub(super) next: Cell<u64>,
    pub(super) listeners: RefCell<BTreeMap<u64, Listener>>,
    pub(super) occluded: Cell<bool>,
    pub(super) hidden: Cell<bool>,
    pub(super) zoom: Cell<f32>,
}

impl Default for Notifications {
    fn default() -> Self {
        Self {
            next: Cell::new(0),
            listeners: RefCell::new(BTreeMap::new()),
            occluded: Cell::new(false),
            hidden: Cell::new(false),
            zoom: Cell::new(1.0),
        }
    }
}

impl Notifications {
    pub(super) fn emit(&self, event: WindowEvent) {
        let listeners: Vec<_> = self.listeners.borrow().values().cloned().collect();
        for listener in listeners {
            listener.borrow_mut()(event.clone());
        }
    }
}

#[derive(Clone)]
pub(in crate::desktop) struct Window {
    pub(super) native: NativeWindow,
    pub(super) proxy: WindowProxy,
    pub(super) notifications: Rc<Notifications>,
}

// Tests swap in stand-ins that also work without a window, so the whole app renders headless.
#[cfg(not(test))]
pub(super) type NativeWindow = Arc<winit::window::Window>;

#[cfg(test)]
pub(super) type NativeWindow = headless::NativeWindow;

#[cfg(not(test))]
pub(super) type WindowProxy = EventLoopProxy<BlitzShellEvent>;

#[cfg(test)]
pub(super) type WindowProxy = headless::WindowProxy;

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

pub(super) fn send(action: Action) {
    let Some(window) = try_consume_context::<Window>() else {
        #[cfg(test)]
        headless::record(action);
        return;
    };
    window.send(action);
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
        let size = self
            .native
            .inner_size()
            .to_logical::<f32>(self.native.scale_factor());
        Some([size.width, size.height])
    }

    pub(in crate::desktop) fn viewport(&self) -> [f64; 2] {
        let zoom = f64::from(self.zoom());
        let size = self
            .native
            .inner_size()
            .to_logical::<f64>(self.native.scale_factor());
        [size.width / zoom, size.height / zoom]
    }

    pub(in crate::desktop) fn zoom(&self) -> f32 {
        crate::model::clamp_ui_scale(self.notifications.zoom.get())
    }

    pub(in crate::desktop) fn set_zoom(&self, zoom: f32) {
        let zoom = crate::model::clamp_ui_scale(zoom);
        if (self.notifications.zoom.get() - zoom).abs() > f32::EPSILON {
            self.notifications.zoom.set(zoom);
            self.send(Action::SetZoom(zoom));
        }
    }

    pub(in crate::desktop) fn show(&self) {
        self.notifications.hidden.set(false);
        self.native.set_visible(true);
        self.send(Action::Visibility(true));
    }

    pub(in crate::desktop) fn hide(&self) {
        self.notifications.hidden.set(true);
        self.native.set_visible(false);
        self.send(Action::Visibility(false));
    }

    pub(in crate::desktop) fn show_and_focus(&self) {
        self.notifications.hidden.set(false);
        if self.native.is_minimized().unwrap_or(false) {
            self.native.set_minimized(false);
        }
        self.native.set_visible(true);
        self.native.focus_window();
        #[cfg(windows)]
        if let Some(raw) = self.hwnd() {
            use windows::Win32::{
                Foundation::HWND,
                UI::WindowsAndMessaging::{
                    IsIconic, SW_RESTORE, SW_SHOW, SetForegroundWindow, ShowWindow,
                },
            };
            let hwnd = HWND(raw as _);
            // SAFETY: `hwnd` is this thread's live main window.
            unsafe {
                let _ = ShowWindow(
                    hwnd,
                    if IsIconic(hwnd).as_bool() {
                        SW_RESTORE
                    } else {
                        SW_SHOW
                    },
                );
                let _ = SetForegroundWindow(hwnd);
            }
        }
        self.send(Action::Visibility(true));
    }

    pub(in crate::desktop) fn is_hidden(&self) -> bool {
        self.notifications.hidden.get()
    }

    pub(in crate::desktop) fn is_visible(&self) -> bool {
        !self.is_hidden()
            && !self.notifications.occluded.get()
            && !self.native.is_minimized().unwrap_or(false)
    }

    pub(in crate::desktop) fn close(&self) {
        self.send(Action::Close);
    }

    pub(in crate::desktop) fn redraw(&self) {
        if self.is_visible() {
            self.native.request_redraw();
        }
    }

    /// The Win32 window handle, for `system_media` (taskbar buttons and media session).
    #[cfg(windows)]
    pub(in crate::desktop) fn hwnd(&self) -> Option<isize> {
        // Tests' stand-in window has its own `window_handle`; the real one needs the trait.
        #[cfg(not(test))]
        use winit::raw_window_handle::HasWindowHandle;
        use winit::raw_window_handle::RawWindowHandle;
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

    /// Writes every element box under `#juniper` to `path` (see `super::super::layout_key`).
    pub(in crate::desktop) fn dump_layout(&self, path: std::path::PathBuf) {
        self.send(Action::DumpLayout(path));
    }

    pub(super) fn send(&self, action: Action) {
        let _ = self
            .proxy
            .send_event(BlitzShellEvent::embedder_event(WindowAction {
                id: self.native.id(),
                action,
            }));
    }
}

pub(super) enum Action {
    Close,
    Visibility(bool),
    SetZoom(f32),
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

pub(super) struct WindowAction {
    pub(super) id: WindowId,
    pub(super) action: Action,
}
