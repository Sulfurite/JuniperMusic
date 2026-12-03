//! Window and platform operations the interface needs, independent of the renderer.
//!
//! Components talk to [`Window`]; `webview` implements it on Dioxus Desktop (tao +
//! WebView2) and `native` on Dioxus Native (winit + Blitz).

#[cfg(feature = "blitz-ui")]
mod native;
#[cfg(feature = "blitz-ui")]
mod resources;
#[cfg(feature = "dioxus-ui")]
mod webview;

#[cfg(all(test, feature = "blitz-ui", windows))]
pub(super) use native::launch_fixture;

#[cfg(all(feature = "blitz-ui", not(feature = "dioxus-ui")))]
pub(super) use native::{Window, launch, use_window, use_window_events, window};
#[cfg(feature = "dioxus-ui")]
pub(super) use webview::{Window, launch, use_window, use_window_events, window};

/// Window events the interface reacts to.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum WindowEvent {
    Resized,
    CloseRequested,
    #[cfg(feature = "blitz-ui")]
    Shortcut {
        key: dioxus::prelude::Key,
        modifiers: dioxus::prelude::Modifiers,
    },
    #[cfg(feature = "blitz-ui")]
    Wheel {
        x: f64,
        y: f64,
    },
}

#[cfg(feature = "blitz-ui")]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ElementRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// Runs `action` after the current event handler returns.
///
/// Native window calls made from inside a DOM event can re-enter the renderer
/// (WebView2 answers DOM events through a synchronous request), so window changes
/// triggered by clicks always go through here.
pub(super) fn later(window: Window, action: impl FnOnce(&Window) + 'static) {
    dioxus::prelude::spawn(async move {
        tokio::task::yield_now().await;
        action(&window);
    });
}

pub(super) fn system_animations_enabled() -> bool {
    #[cfg(windows)]
    {
        #[link(name = "user32")]
        unsafe extern "system" {
            fn SystemParametersInfoW(action: u32, param: u32, data: *mut i32, flags: u32) -> i32;
        }
        const SPI_GETCLIENTAREAANIMATION: u32 = 0x1042;
        let mut enabled = 1;
        unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, &mut enabled, 0) };
        enabled != 0
    }
    #[cfg(not(windows))]
    true
}
