//! Window and platform operations the interface needs, independent of the renderer.
//!
//! Components talk to [`Window`]; `webview` implements it on Dioxus Desktop (tao +
//! WebView2) and `native` on Dioxus Native (winit + Blitz).

#[cfg(feature = "blitz-ui")]
mod native;
#[cfg(feature = "dioxus-ui")]
mod webview;

#[cfg(all(feature = "blitz-ui", not(feature = "dioxus-ui")))]
pub(super) use native::{Window, launch, use_window, use_window_events, window};
#[cfg(feature = "dioxus-ui")]
pub(super) use webview::{Window, launch, use_window, use_window_events, window};

/// Window events the interface reacts to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WindowEvent {
    Resized,
    CloseRequested,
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
