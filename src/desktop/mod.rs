mod controls;
mod media;
mod pages;
mod player;
mod preferences;
mod themes;

use crate::{
    engine::{Engine, Event as CoreEvent},
    model::{APP_NAME, Settings, Theme, app_data, settings_path},
};
use controls::{ContextMenu, Glyph, IconButton, Transport};
use dioxus::{desktop as native, prelude::*};
use player::{Confirmation, LibraryTab, Player, View};
use std::{sync::Arc, time::Duration};
use tokio::sync::Notify;

pub fn launch() {
    #[cfg(windows)]
    use native::tao::platform::windows::WindowBuilderExtWindows;

    let settings_file = settings_path();
    let settings = Settings::load(&settings_file);
    let frame_theme = match settings.appearance {
        Theme::Dark => Some(native::tao::window::Theme::Dark),
        Theme::Light => Some(native::tao::window::Theme::Light),
        Theme::System => None,
    };
    let [width, height] = if settings.mini {
        [520.0, 92.0]
    } else {
        settings.window
    };
    let icon = image::load_from_memory(include_bytes!("../../assets/juniper.png"))
        .ok()
        .and_then(|img| {
            let rgba = img.into_rgba8();
            let (width, height) = rgba.dimensions();
            native::tao::window::Icon::from_rgba(rgba.into_raw(), width, height).ok()
        });
    let builder = native::WindowBuilder::new()
                .with_title(APP_NAME)
                .with_theme(frame_theme)
                .with_decorations(false)
                .with_window_icon(icon)
                .with_inner_size(native::LogicalSize::new(width, height))
                .with_always_on_top(settings.mini && settings.mini_on_top)
                .with_min_inner_size(if settings.mini { native::LogicalSize::new(470.0, 92.0) } else { native::LogicalSize::new(650.0, 500.0) });
    #[cfg(windows)]
    let builder = builder.with_undecorated_shadow(true);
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
            r#"<meta name="color-scheme" content="dark light"><meta name="referrer" content="no-referrer"><meta http-equiv="Content-Security-Policy" content="frame-src https://*.apple.com"><style>{}
{}</style><script>{}
{}
{}</script>"#,
            include_str!("style.css"), include_str!("spicy-lyrics.css"),
            include_str!("events.js"), include_str!("cosmic-sky.js"), include_str!("lyrics-timing.js")
        ));
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("desktop runtime");
    // The Windows event loop owns this thread for the life of the process.
    // Enter the runtime for timers and I/O without running that loop inside a
    // single Tokio task with a finite cooperative polling budget.
    let _runtime = runtime.enter();
    native::launch::launch_virtual_dom_blocking(VirtualDom::new(App), media::configure(config));
}

#[derive(Clone, Copy)]
struct Ui {
    player: CopyValue<Player>,
    structure: Signal<u64>,
    playback: Signal<u64>,
    queue: Signal<u64>,
}

impl Ui {
    fn update(self, f: impl FnOnce(&mut Player)) {
        let mut player = self.player;
        let mut player = player.write();
        f(&mut player);
        player.update_presence();
        self.changed(true);
    }

    fn settings(self, f: impl FnOnce(&mut Settings)) {
        self.update(|player| {
            f(&mut player.settings);
            player.changed();
        });
    }

    fn transport(mut self, action: impl FnOnce(&mut Player)) {
        let mut player = self.player.write();
        let queue_state = |p: &Player| (p.generation, p.confirmation.is_some(), p.notice, p.wave_pending);
        let before = queue_state(&player);
        action(&mut player);
        player.update_presence();
        let queue_changed = before != queue_state(&player);
        drop(player);
        if queue_changed { *self.queue.write() += 1; }
        self.changed(false);
    }

    fn changed(mut self, structural: bool) {
        if structural {
            *self.structure.write() += 1;
        }
        *self.playback.write() += 1;
    }
}

#[component]
fn App() -> Element {
    let wake = use_hook(|| Arc::new(Notify::new()));
    let worker_wake = wake.clone();
    let player = use_hook(|| {
        let file = settings_path();
        let settings = Settings::load(&file);
        let engine = Engine::start(move || worker_wake.notify_one()).ok();
        let mut player = Player::from_settings(settings, file, engine);
        if player.engine.is_some() {
            player.reconnect();
        }
        CopyValue::new(player)
    });
    let ui = use_context_provider(|| Ui {
        player,
        structure: Signal::new(0),
        playback: Signal::new(0),
        queue: Signal::new(0),
    });
    use_future(move || {
        let wake = wake.clone();
        async move {
            loop {
                // Poll the save deadline independently of slow or absent core responses.
                tokio::select! {
                    _ = wake.notified() => {},
                    _ = tokio::time::sleep(Duration::from_millis(400)) => {},
                }
                let mut state = ui.player;
                let mut player = state.write();
                let mut structural = false;
                let mut playback = false;
                let mut queue = false;
                while let Some(event) = player
                    .engine
                    .as_ref()
                    .and_then(|engine| engine.events.try_recv().ok())
                {
                    let previous = (player.generation, player.logged_playback);
                    match &event {
                        CoreEvent::Playback(..) | CoreEvent::Lyrics(..) => {},
                        CoreEvent::PlayFailed(..) | CoreEvent::Wave(..) => queue = true,
                        _ => structural = true,
                    }
                    playback = true;
                    player.receive(event);
                    queue |= previous != (player.generation, player.logged_playback);
                }
                structural |= player.poll_settings_write();
                if player
                    .dirty
                    .is_some_and(|time| time.elapsed() >= Duration::from_millis(400))
                {
                    player.save();
                }
                if player
                    .notice
                    .is_some_and(|(_, time)| time.elapsed() > Duration::from_secs(5))
                {
                    player.notice = None;
                    structural = true;
                }
                if playback {
                    player.update_presence();
                }
                drop(player);
                if queue {
                    let mut revision = ui.queue;
                    *revision.write() += 1;
                }
                if playback || structural {
                    ui.changed(structural);
                }
            }
        }
    });

    let window = native::use_window();
    let window_id = window.id();
    let native_window = window.clone();
    native::use_wry_event_handler(move |event, _| {
        use native::tao::event::{Event, WindowEvent};
        if let Event::WindowEvent {
            window_id: id,
            event: WindowEvent::CloseRequested,
            ..
        } = event
            && *id == window_id
        {
            save_window(ui, &native_window);
            if ui.player.peek().settings.confirm_exit {
                native_window.set_close_behavior(native::WindowCloseBehaviour::WindowHides);
                ui.update(|player| player.confirmation = Some(Confirmation::Exit));
                with_window_later(native_window.clone(), |window| window.set_visible(true));
            } else {
                let mut state = ui.player;
                state.write().flush_settings();
                native_window.set_close_behavior(native::WindowCloseBehaviour::WindowCloses);
            }
        }
    });

    let _ = ui.structure.read();
    let player = ui.player.peek();
    let settings = &player.settings;
    let theme = match settings.appearance {
        Theme::Dark => "dark",
        Theme::Light => "light",
        Theme::System => "system",
    };
    let [r, g, b] = settings.accent;
    let width = if settings.collapsed {
        58.0
    } else {
        settings.sidebar_width.clamp(160.0, 340.0)
    };
    let panel_open = player.queue_panel_open || player.lyrics_open;
    let mini = settings.mini;
    let lyric_stage = !mini && player.lyrics_stage && settings.extensions.lyric_stage;
    let theme_tokens = themes::tokens(settings.palette);
    let css = format!("--rail-width:{width}px;--user-accent:rgb({r} {g} {b});{theme_tokens}");
    rsx! {
        div {
            id: "juniper",
            class: if mini { "app mini" } else { "app" },
            "data-theme": theme,
            "data-palette": settings.palette.key(),
            "data-stars": settings.extensions.cosmic_sky.to_string(),
            "data-stars-motion": (settings.extensions.cosmic_motion && settings.animations).to_string(),
            "data-mini-expanded": player.mini_expanded.to_string(),
            "data-lyrics-stage": lyric_stage.to_string(),
            "data-lyrics-style": settings.extensions.lyrics_style.key(),
            "data-spicy-simple": settings.extensions.spicy_lyrics.simple.to_string(),
            "data-spicy-artwork": settings.extensions.spicy_lyrics.artwork_background.to_string(),
            "data-motion": settings.animations.to_string(),
            "data-glass": settings.glass.to_string(),
            "data-cover-accent": settings.cover_accent.to_string(),
            "data-compact": settings.compact.to_string(),
            "data-collapsed": settings.collapsed.to_string(),
            style: css,
            onpointerdown: move |event| {
                use dioxus::html::{input_data::MouseButton, point_interaction::PointerInteraction};
                match event.trigger_button() {
                    Some(MouseButton::Fourth) => ui.update(Player::go_back),
                    Some(MouseButton::Fifth) => ui.update(Player::go_forward),
                    _ => {}
                }
            },
            onkeydown: move |event| controls::shortcut(event, ui),
            if lyric_stage {
                pages::LyricsStage {}
            } else {
                Transport {}
                if !mini {
                    div { class: "workspace",
                        Sidebar {}
                        pages::Content {}
                        if panel_open { pages::ListeningPanel {} }
                    }
                }
            }
            PlaybackFeedback {}
            if player.artist_info { pages::ArtistInfo {} }
            if player.login.visible { preferences::SignIn {} }
        }
    }
}

#[component]
fn PlaybackFeedback() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let _ = ui.queue.read();
    let player = ui.player.peek();
    rsx! {
        if let Some((notice, _)) = player.notice {
            div { class: "toast", role: "status", "{notice}" }
        } else if player.pending_collection.is_some() {
            div { class: "toast", controls::Loading { label: "Загружаем треки подборки…", inline: true } }
        } else if player.wave_pending {
            div { class: "toast", controls::Loading { label: "Подбираем треки для волны…", inline: true } }
        }
        if player.confirmation.is_some() { Confirm {} }
    }
}

fn with_window_later(
    window: native::DesktopContext,
    action: impl FnOnce(&native::DesktopContext) + 'static,
) {
    // Desktop DOM events answer a synchronous WebView2 request. A native resize
    // or move can re-enter WebView2 before that request returns.
    spawn(async move {
        tokio::task::yield_now().await;
        action(&window);
    });
}

#[component]
fn Sidebar() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let collapsed = player.settings.collapsed;
    use_future(move || async move {
        let mut events = document::eval(include_str!("sidebar.js"));
        while let Ok(width) = events.recv::<f32>().await {
            ui.settings(|settings| {
                settings.collapsed = width < 152.0;
                if !settings.collapsed {
                    settings.sidebar_width = width.clamp(160.0, 340.0);
                }
            });
        }
    });
    let mut library_open = use_signal(|| true);
    let active_tab = player.active_library_tab();
    rsx! {
        aside { class: "sidebar", "aria-label": "Навигация",
            nav {
                div { class: "nav-group",
                    NavButton { view: View::Search, icon: "search", selected: player.view == View::Search }
                    NavButton { view: View::ForYou, icon: "home", selected: player.view == View::ForYou }
                    NavButton { view: View::Browse, icon: "browse", selected: player.view == View::Browse }
                }
                div { class: "nav-group",
                    div { class: "rail-library", "data-current": active_tab.is_some().to_string(),
                            ContextMenu { icon: "library", label: "Разделы медиатеки", class: "library-flyout",
                                div { class: "flyout-heading", "Медиатека" }
                                LibraryLinks { active_tab }
                            }
                    }
                    div { class: "expanded-library",
                        button { class: "nav-item library-toggle", "aria-expanded": library_open().to_string(),
                            onclick: move |_| library_open.toggle(),
                            Glyph { name: "library" } span { "Медиатека" } Glyph { name: "down" }
                        }
                        if library_open() {
                            div { class: "library-links", LibraryLinks { active_tab } }
                        }
                    }
                    NavButton { view: View::Favorites, icon: "star", selected: player.view == View::Favorites }
                }
                div { class: "nav-group",
                    NavButton { view: View::Recent, icon: "history", selected: player.view == View::Recent }
                    NavButton { view: View::Queue, icon: "queue", selected: player.view == View::Queue }
                }
            }
            div { class: "sidebar-foot",
                NavButton { view: View::Settings, icon: "settings", selected: matches!(player.view, View::Settings | View::Connections) }
            }
            div {
                id: "sidebar-grip", role: "separator", tabindex: "0",
                "aria-orientation": "vertical", "aria-label": "Ширина бокового меню",
                "aria-valuemin": "58", "aria-valuemax": "340",
                "aria-valuenow": if collapsed { 58 } else { player.settings.sidebar_width.round() as i32 },
                onkeydown: move |event| {
                    let key = event.key();
                    if matches!(key, Key::ArrowLeft | Key::ArrowRight) {
                        event.prevent_default();
                        event.stop_propagation();
                        ui.settings(|settings| {
                            if key == Key::ArrowRight {
                                if settings.collapsed { settings.collapsed = false; }
                                else { settings.sidebar_width = (settings.sidebar_width + 16.0).min(340.0); }
                            } else if settings.sidebar_width <= 160.0 {
                                settings.collapsed = true;
                            } else {
                                settings.sidebar_width = (settings.sidebar_width - 16.0).max(160.0);
                            }
                        });
                    }
                },
            }
            span { class: "sr-only", if collapsed { "Меню свёрнуто" } }
        }
    }
}

#[component]
fn LibraryLinks(active_tab: Option<LibraryTab>) -> Element {
    let ui = use_context::<Ui>();
    rsx! {
        for tab in LibraryTab::ALL {
            button { key: "{tab.label()}", class: "nav-item",
                "aria-current": if active_tab == Some(tab) { "page" } else { "false" },
                onclick: move |_| ui.update(|p| p.select_library_tab(tab)),
                Glyph { name: tab.icon() } span { "{tab.label()}" }
            }
        }
    }
}

#[component]
fn NavButton(view: View, icon: &'static str, selected: bool) -> Element {
    let ui = use_context::<Ui>();
    let label = view.title();
    rsx! {
        button {
            class: "nav-item",
            title: label,
            "aria-label": label,
            "aria-current": if selected { "page" } else { "false" },
            onclick: move |_| ui.update(|player| player.navigate(view)),
            Glyph { name: icon }
            span { "{label}" }
        }
    }
}

fn save_window(ui: Ui, window: &native::DesktopContext) {
    let mut state = ui.player;
    let mut player = state.write();
    if !player.settings.mini && !window.is_maximized() && !window.is_minimized() {
        let size = window.inner_size().to_logical::<f32>(window.scale_factor());
        if size.width >= 650.0 && size.height >= 500.0 {
            player.settings.window = [size.width, size.height];
            player.changed();
        }
    }
    player.save();
}

fn finish_close(ui: Ui, window: &native::DesktopContext) {
    save_window(ui, window);
    let mut state = ui.player;
    state.write().flush_settings();
    window.set_close_behavior(native::WindowCloseBehaviour::WindowCloses);
    window.close();
}

fn request_close(ui: Ui, window: &native::DesktopContext) {
    if ui.player.peek().settings.confirm_exit {
        ui.update(|player| player.confirmation = Some(Confirmation::Exit));
    } else {
        finish_close(ui, window);
    }
}

#[component]
fn Confirm() -> Element {
    let ui = use_context::<Ui>();
    let window = native::use_window();
    let item = ui.player.peek().confirmation.clone();
    let (title, label) = match item {
        Some(Confirmation::ClearQueue) => ("Очистить очередь?", "Очистить"),
        Some(Confirmation::ReplaceQueue { .. } | Confirmation::ReplaceLibraryQueue { .. }) => ("Заменить очередь?", "Заменить"),
        Some(Confirmation::Exit) => ("Закрыть Juniper Music?", "Закрыть"),
        None => return rsx! {},
    };
    rsx! {
        Modal { title,
            dismiss: move |_| ui.update(|p| p.confirmation = None),
            div { class: "modal-actions",
                button { class: "button", onclick: move |_| ui.update(|p| p.confirmation = None), "Отмена" }
                button { class: "button primary", onclick: move |_| {
                    let mut state = ui.player;
                    let item = state.write().confirmation.take();
                    match item {
                        Some(Confirmation::ClearQueue) => ui.update(Player::clear_queue),
                        Some(Confirmation::ReplaceQueue { tracks, shuffle }) => ui.update(|p| p.replace_queue(tracks, shuffle)),
                        Some(Confirmation::ReplaceLibraryQueue { tracks }) => ui.update(|p| p.replace_library_queue(tracks)),
                        Some(Confirmation::Exit) => finish_close(ui, &window),
                        None => {}
                    }
                }, "{label}" }
            }
        }
    }
}

#[component]
fn Modal(title: String, dismiss: EventHandler<MouseEvent>, children: Element) -> Element {
    rsx! {
        div { class: "modal-shade", onclick: move |event| dismiss.call(event),
            section {
                class: "modal", role: "dialog", "aria-modal": "true", "aria-label": "{title}",
                onclick: move |event| event.stop_propagation(),
                onkeydown: move |event| event.stop_propagation(),
                div { class: "modal-title",
                    h2 { "{title}" }
                    IconButton { icon: "close", label: "Закрыть", action: dismiss }
                }
                {children}
            }
        }
    }
}

fn time_text(ms: u64) -> String {
    let seconds = ms / 1000;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}
