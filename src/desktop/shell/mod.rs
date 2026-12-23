//! Window and platform operations the interface needs, independent of the renderer.
//!
//! Components talk to [`Window`], which `native` implements on Dioxus Native (winit + Blitz).

mod native;
mod resources;

#[cfg(all(test, windows))]
pub(super) use native::launch_fixture;
#[cfg(test)]
pub(super) use native::headless::{Headless, PaintCount};

pub(super) use native::{
    Window, bind_hotkeys, capture_keys, focus, launch, return_focus, reveal_selected, take_focus, use_window, use_window_events, window,
};

/// Window events the interface reacts to.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum WindowEvent {
    Resized,
    PointerCancelled,
    CloseRequested,
    Shortcut {
        key: dioxus::prelude::Key,
        modifiers: dioxus::prelude::Modifiers,
    },
    Wheel {
        x: f64,
        y: f64,
    },
}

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

/// Windows' "Animation effects" (Settings → Accessibility → Visual effects); on elsewhere.
/// Tests render as if it were on, whatever the machine running them has: CI's Windows Server
/// keeps animation effects off.
pub(super) fn system_animations_enabled() -> bool {
    #[cfg(all(windows, not(test)))]
    {
        #[link(name = "user32")]
        unsafe extern "system" {
            // The same signature as `native::input::wheel_lines` declares, or the two clash.
            fn SystemParametersInfoW(action: u32, param: u32, value: *mut core::ffi::c_void, ini: u32) -> i32;
        }
        const SPI_GETCLIENTAREAANIMATION: u32 = 0x1042;
        let mut enabled: i32 = 1;
        // SAFETY: SPI_GETCLIENTAREAANIMATION writes a single BOOL to `enabled`.
        unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut enabled).cast(), 0) };
        enabled != 0
    }
    #[cfg(any(not(windows), test))]
    true
}

/// Key of one element in a layout dump: the tag and its sorted classes. Both renderers
/// build the same tree from the same RSX, so equal paths name the same element.
pub(super) fn layout_key(tag: &str, class: &str) -> String {
    let mut classes = class.split_whitespace().collect::<Vec<_>>();
    classes.sort_unstable();
    if classes.is_empty() { tag.to_owned() } else { format!("{tag}.{}", classes.join(".")) }
}
