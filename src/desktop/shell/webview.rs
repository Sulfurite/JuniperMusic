use super::WindowEvent;
use dioxus::{
    desktop::{self as native, DesktopContext, LogicalSize, WindowCloseBehaviour},
    prelude::*,
};

#[derive(Clone)]
pub(in crate::desktop) struct Window(DesktopContext);

pub(in crate::desktop) fn use_window() -> Window {
    Window(native::use_window())
}

pub(in crate::desktop) fn window() -> Window {
    Window(native::window())
}

/// Calls `handler` for this window's resize and close requests.
///
/// A close request does not close the window by itself: the handler decides by
/// calling [`Window::close`].
pub(in crate::desktop) fn use_window_events(mut handler: impl FnMut(WindowEvent) + 'static) {
    use native::tao::event::{Event, WindowEvent as TaoEvent};
    let context = native::use_window();
    let id = context.id();
    native::use_wry_event_handler(move |event, _| {
        if let Event::WindowEvent {
            window_id, event, ..
        } = event
            && *window_id == id
        {
            match event {
                TaoEvent::Resized(_) => handler(WindowEvent::Resized),
                TaoEvent::CloseRequested => {
                    // Dioxus applies the close behaviour right after this handler.
                    // Unless the handler calls `close`, the window only hides, and
                    // the handler shows it again to ask for confirmation.
                    context.set_close_behavior(WindowCloseBehaviour::WindowHides);
                    handler(WindowEvent::CloseRequested);
                }
                _ => {}
            }
        }
    });
}

/// Focuses `id`.
pub(in crate::desktop) fn focus(id: &'static str) {
    document::eval(&format!("document.getElementById('{id}')?.focus()"));
}

/// Focuses `id` and remembers the element to give the focus back to.
pub(in crate::desktop) fn take_focus(id: &'static str) {
    document::eval(&format!(
        "window.juniperFocus = document.activeElement; document.getElementById('{id}')?.focus()"
    ));
}

pub(in crate::desktop) fn return_focus() {
    document::eval("if (window.juniperFocus?.isConnected) window.juniperFocus.focus(); window.juniperFocus = null");
}

/// Scrolls the selected option of `list` into view, or the list to its start.
pub(in crate::desktop) fn reveal_selected(list: &'static str, start: bool) {
    document::eval(&format!(
        "const list = document.getElementById('{list}');
         if ({start}) list?.scrollTo(0, 0);
         else list?.querySelector('[aria-selected=\"true\"]')?.scrollIntoView({{block: 'nearest'}});"
    ));
}

impl Window {
    /// Writes every element box under `#juniper` to `path` (see `super::layout_key`).
    pub(in crate::desktop) fn dump_layout(&self, path: std::path::PathBuf) {
        spawn(async move {
            if let Ok(dump) = document::eval(super::LAYOUT_DUMP_SCRIPT).join::<String>().await {
                let _ = std::fs::write(path, dump);
            }
        });
    }

    pub(in crate::desktop) fn drag(&self) {
        self.0.drag();
    }

    pub(in crate::desktop) fn minimize(&self) {
        self.0.set_minimized(true);
    }

    pub(in crate::desktop) fn toggle_maximized(&self) {
        self.0.toggle_maximized();
    }

    pub(in crate::desktop) fn set_maximized(&self, maximized: bool) {
        self.0.set_maximized(maximized);
    }

    pub(in crate::desktop) fn is_maximized(&self) -> bool {
        self.0.is_maximized()
    }

    pub(in crate::desktop) fn toggle_fullscreen(&self) {
        self.0.set_fullscreen(self.0.fullscreen().is_none());
    }

    pub(in crate::desktop) fn set_always_on_top(&self, on_top: bool) {
        self.0.set_always_on_top(on_top);
    }

    pub(in crate::desktop) fn set_size(&self, [width, height]: [f32; 2]) {
        self.0.set_inner_size(LogicalSize::new(width, height));
    }

    pub(in crate::desktop) fn set_min_size(&self, [width, height]: [f32; 2]) {
        self.0
            .set_min_inner_size(Some(LogicalSize::new(width, height)));
    }

    /// The logical inner size while the window is neither maximized nor minimized.
    pub(in crate::desktop) fn restored_size(&self) -> Option<[f32; 2]> {
        if self.0.is_maximized() || self.0.is_minimized() {
            return None;
        }
        let size = self.0.inner_size().to_logical::<f32>(self.0.scale_factor());
        Some([size.width, size.height])
    }

    /// The logical size of the page area, in CSS pixels.
    pub(in crate::desktop) fn viewport(&self) -> [f64; 2] {
        let size = self.0.inner_size().to_logical::<f64>(self.0.scale_factor());
        [size.width, size.height]
    }

    pub(in crate::desktop) fn show(&self) {
        self.0.set_visible(true);
    }

    /// Closes the window and ends the application.
    pub(in crate::desktop) fn close(&self) {
        self.0
            .set_close_behavior(WindowCloseBehaviour::WindowCloses);
        self.0.close();
    }
}

pub(in crate::desktop) fn launch(app: fn() -> Element, settings: &crate::model::Settings) {
    use crate::model::{APP_NAME, Theme, app_data, settings_path};
    #[cfg(windows)]
    use native::tao::platform::windows::WindowBuilderExtWindows;

    let frame_theme = match settings.appearance {
        Theme::Dark => Some(native::tao::window::Theme::Dark),
        Theme::Light => Some(native::tao::window::Theme::Light),
        Theme::System => None,
    };
    let (size, min) = super::super::window_sizes(settings);
    let icon = super::super::window_icon().and_then(|(rgba, width, height)| {
        native::tao::window::Icon::from_rgba(rgba, width, height).ok()
    });
    let builder = native::WindowBuilder::new()
        .with_title(APP_NAME)
        .with_theme(frame_theme)
        .with_decorations(false)
        .with_window_icon(icon)
        .with_inner_size(LogicalSize::new(size[0], size[1]))
        .with_always_on_top(settings.mini && settings.mini_on_top)
        .with_min_inner_size(LogicalSize::new(min[0], min[1]));
    #[cfg(windows)]
    let builder = builder.with_undecorated_shadow(true);
    let settings_file = settings_path();
    let config = native::Config::new()
        .with_window(builder)
        .with_menu(None)
        .with_background_color((20, 22, 25, 255))
        .with_disable_context_menu(true)
        .with_data_directory(
            settings_file.parent().map_or_else(app_data, std::path::Path::to_owned).join("webview"),
        )
        .with_navigation_handler(|url| {
            matches!(url, "about:blank" | "http://dioxus.localhost/" | "dioxus://index.html/")
        })
        .with_custom_head(format!(
            r#"<meta name="color-scheme" content="dark light"><meta name="referrer" content="no-referrer"><meta http-equiv="Content-Security-Policy" content="frame-src 'none'"><style>{}
{}
{}
{}
{}
{}
{}
{}
{}
{}</style><script>{}
{}</script>"#,
            include_str!("../style.css"), include_str!("../search.css"), include_str!("../spicy-lyrics.css"), include_str!("../native.css"), include_str!("../glass.css"), include_str!("../settings.css"), include_str!("../marketplace.css"), include_str!("../themes.css"), include_str!("../artist.css"), include_str!("../cosmic.css"),
            include_str!("../events.js"), include_str!("../cosmic-sky.js")
        ));
    native::launch::launch_virtual_dom_blocking(
        VirtualDom::new(app),
        super::super::media::configure(config),
    );
}
