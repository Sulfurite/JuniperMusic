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
#[cfg(all(test, feature = "blitz-ui", not(feature = "dioxus-ui")))]
pub(super) use native::headless::Headless;

#[cfg(all(feature = "blitz-ui", not(feature = "dioxus-ui")))]
pub(super) use native::{
    Window, focus, launch, return_focus, reveal_selected, take_focus, use_window, use_window_events, window,
};
#[cfg(feature = "dioxus-ui")]
pub(super) use webview::{
    Window, focus, launch, return_focus, reveal_selected, take_focus, use_window, use_window_events, window,
};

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

/// Key of one element in a layout dump: the tag and its sorted classes. Both renderers
/// build the same tree from the same RSX, so equal paths name the same element.
pub(super) fn layout_key(tag: &str, class: &str) -> String {
    let mut classes = class.split_whitespace().collect::<Vec<_>>();
    classes.sort_unstable();
    if classes.is_empty() { tag.to_owned() } else { format!("{tag}.{}", classes.join(".")) }
}

/// The WebView half of the layout dump, the same format as `native::layout_dump`.
#[cfg(feature = "dioxus-ui")]
pub(super) const LAYOUT_DUMP_SCRIPT: &str = r#"
const key = el => {
  const classes = [...el.classList].sort().join('.');
  return el.tagName.toLowerCase() + (classes ? '.' + classes : '');
};
const out = [];
const walk = (el, path) => {
  const own = key(el);
  let index = 0;
  for (let s = el.previousElementSibling; s; s = s.previousElementSibling) if (key(s) === own) index++;
  const here = `${path}/${own}#${index}`;
  const r = el.getBoundingClientRect();
  if (r.width > 0 && r.height > 0) out.push([here, r.x.toFixed(1), r.y.toFixed(1), r.width.toFixed(1), r.height.toFixed(1)].join('	'));
  if (el.tagName.toLowerCase() !== 'svg') for (const child of el.children) walk(child, here);
};
walk(document.getElementById('juniper'), '');
return out.join('
') + '
';
"#;
