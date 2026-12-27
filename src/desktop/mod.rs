#[cfg(windows)]
mod artwork;
mod controls;
mod device_watch;
mod eq_ui;
mod hotkeys;
mod listen_together;
mod lyric_sync;
mod lyrics_overlay;
mod main_artist;
mod marketplace;
mod media;
mod pages;
mod player;
mod playlists;
mod plugins;
mod preferences;
pub(crate) mod release_date;
#[cfg(all(test, windows))]
mod qa;
mod radio;
mod search;
mod shell;
mod signal_path_ui;
mod song_info;
mod system_media;
mod starfield;
mod tray;
#[cfg(test)] mod stress;
#[cfg(test)]
mod i18n_tests;
mod themes;

use crate::{
    engine::{Connection, Engine, Event as CoreEvent},
    i18n::{t, tf},
    model::{Settings, settings_path},
};
use controls::{ContextMenu, Glyph, IconButton, Transport};
use dioxus::prelude::*;
use player::{Confirmation, LibraryTab, Player, View};
use std::{sync::Arc, time::Duration};
use tokio::sync::Notify;

/// The settings `launch` loaded, for the first `App` to take: loading twice would find a
/// corrupt file already moved aside and lose the notice about it.
static STARTUP: std::sync::Mutex<Option<crate::model::Loaded>> = std::sync::Mutex::new(None);

pub fn launch() {
    let loaded = Settings::load_checked(&settings_path());
    let settings = loaded.settings.clone();
    *STARTUP.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(loaded);
    crate::i18n::apply(settings.language);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("desktop runtime");
    // The window event loop owns this thread for the life of the process.
    // Enter the runtime for timers and I/O without running that loop inside a
    // single Tokio task with a finite cooperative polling budget.
    let _runtime = runtime.enter();
    system_media::set_app_id();
    tray::sync_launch_at_startup(settings.launch_at_startup);
    shell::launch(App, &settings);
}

/// Initial and minimum logical window sizes for the saved layout.
fn window_sizes(settings: &Settings) -> ([f32; 2], [f32; 2]) {
    if settings.mini {
        ([520.0, 92.0], MINI_MIN_SIZE)
    } else {
        (settings.window, FULL_MIN_SIZE)
    }
}

const MINI_MIN_SIZE: [f32; 2] = [470.0, 92.0];
const FULL_MIN_SIZE: [f32; 2] = [650.0, 500.0];

fn native_content_width(outer: f64, rail: f64, lyrics: bool, queue: bool, artist: bool) -> (f64, f64) {
    let panel = if lyrics {
        (outer * 0.34).clamp(274.0, 420.0)
    } else if queue {
        (outer * 0.28).clamp(253.0, 354.0)
    } else {
        0.0
    };
    let overlay = outer <= 805.0;
    let gutter = if artist {
        0.0
    } else if overlay {
        19.0
    } else {
        (outer * 0.03).clamp(19.0, 39.0)
    };
    let reserved = if overlay { 0.0 } else { panel };
    ((outer - rail - reserved - 2.0 * gutter).max(1.0), panel)
}

/// The window icon as RGBA pixels with its width and height.
fn window_icon() -> Option<(Vec<u8>, u32, u32)> {
    let rgba = image::load_from_memory(include_bytes!("../../assets/juniper.png"))
        .ok()?
        .into_rgba8();
    let (width, height) = rgba.dimensions();
    Some((rgba.into_raw(), width, height))
}

#[derive(Clone, Copy)]
struct Ui {
    player: CopyValue<Player>,
    structure: Signal<u64>,
    playback: Signal<u64>,
    queue: Signal<u64>,
    /// The sidebar width while its grip is dragged.
    rail: Signal<Option<RailDrag>>,
    /// The open context menu or popover, by `controls::MenuScope` id.
    menu: Signal<Option<u64>>,
    search: Signal<search::Search>,
}

#[derive(Clone, Copy, PartialEq)]
struct RailDrag {
    start: f64,
    /// Rail width minus the pointer's x at the start of the drag.
    offset: f64,
    /// `None` until the pointer moves past the 3 px dead zone.
    width: Option<f32>,
}

impl RailDrag {
    const COLLAPSED: f32 = 58.0;

    fn track(&mut self, x: f64) {
        if self.width.is_none() && (x - self.start).abs() < 3.0 {
            return;
        }
        let raw = x + self.offset;
        self.width = Some(if raw < 152.0 {
            Self::COLLAPSED
        } else {
            raw.clamp(160.0, 340.0).round() as f32
        });
    }
}

impl Ui {
    fn update(self, f: impl FnOnce(&mut Player)) {
        let mut player = self.player;
        let mut player = player.write();
        f(&mut player);
        player.update_presence();
        tray::update_player(&player);
        self.changed(true);
    }

    fn settings(self, f: impl FnOnce(&mut Settings)) {
        self.update(|player| {
            f(&mut player.settings);
            // A new language re-renders the whole interface (see the key in `App`).
            crate::i18n::apply(player.settings.language);
            player.changed();
            system_media::update(player);
        });
    }

    fn transport(mut self, action: impl FnOnce(&mut Player)) {
        let mut player = self.player.write();
        let queue_state = |p: &Player| {
            (
                p.generation,
                p.confirmation.is_some(),
                p.notice,
                p.wave_pending,
            )
        };
        let before = queue_state(&player);
        action(&mut player);
        player.update_presence();
        let queue_changed = before != queue_state(&player);
        drop(player);
        if queue_changed {
            *self.queue.write() += 1;
        }
        self.changed(false);
    }

    fn changed(mut self, structural: bool) {
        if structural {
            *self.structure.write() += 1;
        }
        *self.playback.write() += 1;
    }
}

/// Whether the interface may move: the Animations switch and Windows' own animation setting
/// both allow it. Motion covers, the moving starfield and lyric animations follow it.
pub(super) fn motion_allowed(settings: &Settings) -> bool {
    settings.animations && shell::system_animations_enabled()
}

#[component]
fn App() -> Element {
    #[cfg(windows)]
    artwork::use_video_frames();
    let wake = use_hook(|| Arc::new(Notify::new()));
    let worker_wake = wake.clone();
    let plugin_wake = wake.clone();
    let together_wake = wake.clone();
    let player = use_hook(|| {
        #[cfg(test)]
        if let Some(player) = stress::fixture_player() {
            return CopyValue::new(player);
        }
        #[cfg(test)]
        if let Some(player) = plugins::tests::fixture_player() {
            return CopyValue::new(player);
        }
        let file = settings_path();
        let crate::model::Loaded { settings, issue } = STARTUP
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
            .unwrap_or_else(|| Settings::load_checked(&file));
        let engine = Engine::start(move || worker_wake.notify_one()).ok();
        let mut player = Player::from_settings(settings, file, engine);
        if let Some(issue) = issue {
            player.notice(issue.message());
        } else if crate::update::rolled_back() {
            player.notice(t("Не удалось установить обновление. Восстановлена предыдущая версия Juniper Music."));
        }
        player.restore_position(crate::watchdog::restarted());
        // A package's thread wakes the loop below when it has answered.
        player.plugins.set_waker(Arc::new(move || plugin_wake.notify_one()));
        player.together.service.set_waker(Arc::new(move || together_wake.notify_one()));
        if player.engine.is_some() {
            player.reconnect();
            player.refresh_cover_tone();
        }
        CopyValue::new(player)
    });
    let ui = use_context_provider(|| Ui {
        player,
        structure: Signal::new(0),
        playback: Signal::new(0),
        queue: Signal::new(0),
        rail: Signal::new(None),
        menu: Signal::new(None),
        search: Signal::new(search::Search::default()),
    });
    controls::use_overlay();
    let drag = playlists::drag::provide();
    let selection = pages::provide_selection();
    system_media::use_system_media(ui);
    tray::use_tray(ui);
    device_watch::use_device_watch(ui);
    lyrics_overlay::use_lyrics_overlay(ui);
    let update_window = shell::use_window();
    use_future(move || {
        let update_window = update_window.clone();
        let wake = wake.clone();
        async move {
            loop {
                // Poll the save deadline independently of slow or absent core responses.
                let delay = ui.player.peek().marker_delay();
                tokio::select! {
                    _ = wake.notified() => {},
                    _ = tokio::time::sleep(delay) => {},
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
                    let event = match event {
                        CoreEvent::UpdatePrepared(Ok(())) => {
                            drop(player);
                            finish_close(ui, &update_window);
                            return;
                        }
                        CoreEvent::Search(request, result) => {
                            let mut search = ui.search;
                            search.write().receive(request, result);
                            continue;
                        }
                        CoreEvent::MainArtist(id, name) => {
                            playback |= player.radio.is_none()
                                && player.settings.queue.current.as_ref().is_some_and(|track| track.id == id);
                            player.plugins.receive_main_artist(id, name);
                            continue;
                        }
                        CoreEvent::ReleaseInfo(id, info) => {
                            playback |= player.radio.is_none()
                                && player.settings.queue.current.as_ref().is_some_and(|track| track.id == id);
                            release_date::receive(id, info);
                            continue;
                        }
                        CoreEvent::Playback(id, _) | CoreEvent::PlayFailed(id, _) | CoreEvent::Wave(id, ..)
                            if id != player.generation => continue,
                        event => event,
                    };
                    let previous = (player.generation, player.logged_playback);
                    match &event {
                        CoreEvent::Playback(..) | CoreEvent::Lyrics(..) => {}
                        CoreEvent::PlayFailed(..) | CoreEvent::Wave(..) => queue = true,
                        _ => structural = true,
                    }
                    playback = true;
                    player.receive(event);
                    queue |= previous != (player.generation, player.logged_playback);
                }
                player.retry_when_due();
                let plugins = plugins::Host::sync(&mut player);
                structural |= plugins.structural;
                playback |= plugins.playback;
                queue |= plugins.playback;
                let (together_page, together_playback) = listen_together::sync(&mut player);
                structural |= together_page;
                playback |= together_playback;
                queue |= together_playback;
                structural |= player.poll_settings_write();
                player.remember_position();
                player.check_updates_when_due();
                if player.apply_markers() {
                    queue = true;
                    playback = true;
                    structural = true;
                }
                player.check_crossfade();
                if player.check_sleep_timer() {
                    structural = true;
                    playback = true;
                }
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
                system_media::update(&player);
                tray::update(&player, update_window.is_hidden());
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

    let window = shell::use_window();
    let zoom_window = window.clone();
    let mut viewport = use_signal(|| window.viewport());
    shell::use_window_events(move |event| {
        match event {
            shell::WindowEvent::Shortcut { key, modifiers } => {
                if key == Key::Escape && drag.cancel() { return; }
                if key == Key::F9 {
                    dump_layout();
                    return;
                }
                if !controls::native_shortcut(ui, key.clone(), modifiers) && key == Key::Escape {
                    selection.clear();
                }
                return;
            }
            shell::WindowEvent::PointerCancelled => { drag.cancel(); }
            shell::WindowEvent::Resized => viewport.set(window.viewport()),
            _ => {}
        }
        if event == shell::WindowEvent::CloseRequested {
            if ui.player.peek().settings.minimize_to_tray {
                hide_to_tray(ui, &window);
            } else {
                save_window(ui, &window);
                if ui.player.peek().settings.confirm_exit {
                    ui.update(|player| player.confirmation = Some(Confirmation::Exit));
                    shell::later(window.clone(), |window| window.show());
                } else {
                    finish_close(ui, &window);
                }
            }
        }
    });

    let _ = ui.structure.read();
    let player = ui.player.peek();
    let settings = &player.settings;
    zoom_window.set_zoom(settings.ui_scale);
    let plugin_theme = player.plugins.active_theme(settings);
    let theme = match plugin_theme.and_then(|plugin| plugin.manifest.theme.as_ref()) {
        Some(_) if settings.extensions.cosmic_sky => "dark",
        Some(theme) if theme.appearance == plugins::manifest::Appearance::Light => "light",
        Some(theme) if theme.appearance == plugins::manifest::Appearance::Follow => {
            themes::appearance(crate::model::Palette::Default, settings.appearance, false)
        }
        Some(_) => "dark",
        None => themes::appearance(settings.palette, settings.appearance, settings.extensions.cosmic_sky),
    };
    let [r, g, b] = settings.accent;
    let rail = (ui.rail)();
    let dragged = rail.and_then(|drag| drag.width);
    let collapsed = dragged.map_or(settings.collapsed, |width| width == RailDrag::COLLAPSED);
    let width = dragged.unwrap_or(if settings.collapsed {
        RailDrag::COLLAPSED
    } else {
        settings.sidebar_width.clamp(160.0, 340.0)
    });
    let panel_open = player.queue_panel_open || player.lyrics_open;
    let mini = settings.mini;
    let lyric_stage = !mini && player.lyrics_stage && settings.extensions.lyric_stage;
    let animations = motion_allowed(settings);
    shell::bind_hotkeys(hotkeys::bound(settings));
    let theme_tokens = plugin_theme.map_or_else(|| themes::tokens(settings.palette), |plugin| plugin.tokens());
    let cover_tone = player
        .cover_tone
        .as_ref()
        .map_or_else(String::new, |(_, [r, g, b])| {
            format!("--cover-tone:rgb({r} {g} {b});")
        });
    let css =
        format!("--rail-width:{width}px;--user-accent:rgb({r} {g} {b});{cover_tone}{theme_tokens}");
    let (css, breakpoints) = {
        let mut css = css;
        let [outer, height] = viewport();
        let artist = player.view == View::Collection
            && player
                .collection
                .as_ref()
                .is_some_and(|item| matches!(item.kind.as_str(), "artists" | "library-artists"));
        let (content, panel) = native_content_width(outer, f64::from(width), player.lyrics_open, player.queue_panel_open, artist);
        use std::fmt::Write as _;
        let _ = write!(css, "--cq:{}px;--listen-panel-width:{panel}px;--window-width:{outer}px;--window-height:{height}px;", content / 100.0);
        let breakpoints = [430, 515, 525, 640, 690]
            .into_iter()
            .filter(|n| content <= f64::from(*n))
            .map(|n| n.to_string())
            .collect::<Vec<_>>()
            .join(" ");
        (css, breakpoints)
    };
    // Keyed by the interface language, so a new language mounts every component afresh
    // instead of leaving a memoized one with the old text.
    let language = crate::i18n::current().code();
    rsx! {
        NativeBackground { enabled: settings.extensions.cosmic_sky, animated: animations, motion: settings.extensions.cosmic_motion, resizing: rail.is_some() }
        plugins::ui::Styles {}
        for language in [language] {
        div {
            key: "{language}",
            id: "juniper",
            lang: language,
            class: if mini { "app mini" } else { "app" },
            "data-theme": theme,
            "data-renderer": "native",
            "data-content-width": breakpoints.clone(),
            "data-palette": settings.palette.key(),
            "data-plugin-theme": plugin_theme.map(|plugin| plugin.manifest.id.as_str()),
            "data-stars": settings.extensions.cosmic_sky.to_string(),
            "data-stars-motion": (settings.extensions.cosmic_motion && animations).to_string(),
            "data-mini-expanded": player.mini_expanded.to_string(),
            "data-lyrics-stage": lyric_stage.to_string(),
            "data-lyrics-style": settings.extensions.lyrics_style.key(),
            "data-spicy-simple": settings.extensions.spicy_lyrics.simple.to_string(),
            "data-spicy-artwork": settings.extensions.spicy_lyrics.artwork_background.to_string(),
            "data-motion": animations.to_string(),
            "data-glass": settings.glass.to_string(),
            "data-cover-accent": settings.cover_accent.to_string(),
            "data-compact": settings.compact.to_string(),
            "data-collapsed": collapsed.to_string(),
            "data-resizing": rail.is_some().then_some("true"),
            style: css.clone(),
            onpointerdown: move |event| {
                use dioxus::html::{input_data::MouseButton, point_interaction::PointerInteraction};
                match event.trigger_button() {
                    Some(MouseButton::Fourth) => ui.update(Player::go_back),
                    Some(MouseButton::Fifth) => ui.update(Player::go_forward),
                    _ => {}
                }
            },
            onkeydown: move |event| {
                if event.key() == Key::Escape && drag.cancel() { event.prevent_default(); }
                else if root_key(event.clone(), ui) {}
                else if event.key() == Key::Escape && selection.clear() { event.prevent_default(); }
            },
            onmousemove: move |event| {
                playlists::drag::outside(ui, &event, false);
                controls::native_slider_move(event);
            },
            onmouseup: move |event| {
                playlists::drag::outside(ui, &event, true);
                controls::native_slider_end(event);
            },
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
            if rail.is_some() { RailResize {} }
            playlists::drag::DragLabel {}
            if !mini { search::SearchWindow {} }
            PlaybackFeedback {}
            if player.artist_info { pages::ArtistInfo {} }
            release_date::Dialog {}
            marketplace::Detail {}
            if player.login.visible { preferences::SignIn {} }
            if player.playlists.open() && player.confirmation.is_none() { playlists::Dialog {} }
            if player.song_info_draft.is_some() { song_info::SongInfoDialog {} }
            controls::Overlay {}
        }
        }
    }
}

/// F9 writes this renderer's layout for a WebView/Blitz comparison (scripts/layout-diff.py),
/// only when JUNIPER_LAYOUT_DUMP names a folder.
fn dump_layout() -> bool {
    let Some(folder) = std::env::var_os("JUNIPER_LAYOUT_DUMP") else {
        return false;
    };
    let name = "native.tsv";
    shell::window().dump_layout(std::path::Path::new(&folder).join(name));
    true
}

fn root_key(event: KeyboardEvent, ui: Ui) -> bool {
    if event.key() == Key::F9 && dump_layout() {
        return true;
    }
    if event.key() == Key::Escape
        && (ui.menu.peek().is_some()
            || ui.player.peek().lyrics_options
            || ui.player.peek().zoomed_cover.is_some())
    {
        controls::native_shortcut(ui, Key::Escape, event.modifiers());
        event.prevent_default();
        return true;
    }
    false
}

#[component]
fn NativeBackground(enabled: bool, animated: bool, motion: bool, resizing: bool) -> Element {
    return rsx! { starfield::CosmicSky { enabled, animated, motion, resizing } };
}

#[component]
fn PlaybackFeedback() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let _ = ui.queue.read();
    let player = ui.player.peek();
    rsx! {
        if let Some((notice, _)) = player.notice {
            div { class: "toast", role: "status", {crate::i18n::tr(notice)} }
        } else if let Some((notice, _)) = &player.plugins.notice {
            div { class: "toast plugin-toast", role: "status", "{notice}" }
        } else if player.pending_collection.is_some() {
            div { class: "toast", controls::Loading { label: t("Загружаем треки подборки…"), inline: true } }
        } else if player.wave_pending {
            div { class: "toast", controls::Loading { label: t("Подбираем треки для волны…"), inline: true } }
        }
        if player.lyrics_options && player.lyrics_open { preferences::LyricsOptions {} }
        if let Some((art, motion)) = player.zoomed_cover.clone() { pages::ZoomedCover { art, motion } }
        if player.confirmation.is_some() { Confirm {} }
    }
}

#[component]
fn Sidebar() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let collapsed = player.settings.collapsed;
    let mut library_open = use_signal(|| true);
    let active_tab = player.active_library_tab();
    let playlists_selected = active_tab == Some(LibraryTab::Playlists)
        || (player.view == View::Collection
            && player.collection.as_ref().is_some_and(|item| item.kind == "library-playlists"));
    let fade = themes::use_sidebar_fade(player.settings.palette);
    rsx! {
        aside { class: "sidebar", "aria-label": t("Навигация"), "data-fade": fade,
            nav { id: themes::SIDEBAR_LIST,
                div { class: "nav-group",
                    button { class: "nav-item", title: t("Поиск (Ctrl+K)"), "aria-label": t("Поиск"), "aria-haspopup": "dialog",
                        onclick: move |_| search::open(ui, ""),
                        Glyph { name: "search" }
                        span { {t("Поиск")} }
                    }
                    NavButton { view: View::ForYou, icon: "home", selected: player.view == View::ForYou }
                    NavButton { view: View::Browse, icon: "browse", selected: player.view == View::Browse }
                    radio::RadioNav {}
                }
                div { class: "nav-group",
                    div { class: "rail-library", "data-current": (active_tab.is_some() && !playlists_selected).to_string(),
                            ContextMenu { icon: "library", label: t("Разделы медиатеки"), class: "library-flyout",
                                div { class: "flyout-heading", {t("Медиатека")} }
                                LibraryLinks { active_tab }
                            }
                    }
                    div { class: "expanded-library",
                        button { class: "nav-item library-toggle", "aria-expanded": library_open().to_string(),
                            onclick: move |_| library_open.toggle(),
                            Glyph { name: "library" } span { {t("Медиатека")} } Glyph { name: "down" }
                        }
                        if library_open() {
                            div { class: "library-links", LibraryLinks { active_tab } }
                        }
                    }
                    controls::PlaylistNav { selected: playlists_selected }
                    if !collapsed && !player.sidebar_playlists.is_empty() {
                        SidebarPlaylists {}
                    }
                    NavButton { view: View::Favorites, icon: "star", selected: player.view == View::Favorites }
                    NavButton { view: View::Downloads, icon: "download", selected: player.view == View::Downloads }
                }
                if !collapsed && !player.settings.music_pins.is_empty() {
                    SidebarPins {}
                }
                div { class: "nav-group",
                    NavButton { view: View::Recent, icon: "history", selected: player.view == View::Recent }
                    NavButton { view: View::Queue, icon: "queue", selected: player.view == View::Queue }
                    NavButton { view: View::Stats, icon: "stats", selected: player.view == View::Stats }
                }
                plugins::ui::NavItems {}
            }
            div { class: "sidebar-foot",
                {
                    let user_label = match &player.connection {
                        Connection::Ready { store: Some(store), .. } => {
                            let region = store.to_uppercase();
                            tf("Аккаунт ({})", &[&region])
                        }
                        Connection::Ready { .. } => t("Аккаунт Apple Music").to_owned(),
                        _ => t("Войти в Apple Music").to_owned(),
                    };
                    let user_title = t("Управление аккаунтом и устройствами");
                    rsx! {
                        button {
                            class: "sidebar-user-btn",
                            title: user_title,
                            "aria-label": user_title,
                            "aria-current": if player.view == View::Connections { "page" } else { "false" },
                            onclick: move |_| ui.update(|p| {
                                p.navigate(View::Connections);
                                p.load_authorized_devices();
                            }),
                            span { class: "sidebar-user-avatar", "aria-hidden": "true",
                                Glyph { name: "artist" }
                            }
                            span { class: "sidebar-user-name", "{user_label}" }
                        }
                        button {
                            class: "nav-item sidebar-settings-btn",
                            title: t("Настройки"),
                            "aria-label": t("Настройки"),
                            "aria-current": if player.view == View::Settings { "page" } else { "false" },
                            onclick: move |_| ui.update(|player| player.navigate(View::Settings)),
                            Glyph { name: "settings" }
                            span { class: "sr-only", {t("Настройки")} }
                        }
                    }
                }
            }
            div {
                id: "sidebar-grip", role: "separator",
                onmousedown: move |event| {
                    use dioxus::html::{input_data::MouseButton, point_interaction::{InteractionLocation, PointerInteraction}};
                    if event.trigger_button() != Some(MouseButton::Primary) { return; }
                    event.prevent_default();
                    let x = event.client_coordinates().x;
                    let settings = &ui.player.peek().settings;
                    let width = if settings.collapsed { RailDrag::COLLAPSED } else { settings.sidebar_width.clamp(160.0, 340.0) };
                    let mut rail = ui.rail;
                    rail.set(Some(RailDrag { start: x, offset: f64::from(width) - x, width: None }));
                },
                "aria-orientation": "vertical", "aria-label": t("Ширина бокового меню"),
                "aria-valuemin": "58", "aria-valuemax": "340",
                "aria-valuenow": if collapsed { 58 } else { player.settings.sidebar_width.round() as i32 },
            }
            span { class: "sr-only", if collapsed { {t("Меню свёрнуто")} } }
        }
    }
}

/// Full-window layer that follows the pointer while the sidebar grip is dragged,
/// so the drag keeps working when the pointer leaves the narrow grip.
#[component]
fn RailResize() -> Element {
    use dioxus::html::point_interaction::{InteractionLocation, PointerInteraction};
    let ui = use_context::<Ui>();
    let mut rail = ui.rail;
    let mut finish = move || {
        let Some(drag) = rail.take() else { return };
        if let Some(width) = drag.width {
            ui.settings(|settings| {
                settings.collapsed = width == RailDrag::COLLAPSED;
                if !settings.collapsed {
                    settings.sidebar_width = width;
                }
            });
        }
    };
    rsx! {
        div { class: "resize-shade",
            onmousemove: move |event| {
                // A release outside the window never reaches the page.
                if event.held_buttons().is_empty() {
                    finish();
                    return;
                }
                let x = event.client_coordinates().x;
                rail.with_mut(|drag| if let Some(drag) = drag { drag.track(x) });
            },
            onmouseup: move |event| {
                let x = event.client_coordinates().x;
                rail.with_mut(|drag| if let Some(drag) = drag { drag.track(x) });
                finish();
            },
        }
    }
}

#[component]
fn LibraryLinks(active_tab: Option<LibraryTab>) -> Element {
    let ui = use_context::<Ui>();
    rsx! {
        for tab in LibraryTab::SECTIONS {
            button { key: "{tab.label()}", class: "nav-item",
                "aria-current": if active_tab == Some(tab) { "page" } else { "false" },
                onclick: move |_| ui.update(|p| p.select_library_tab(tab)),
                Glyph { name: tab.icon() } span { "{tab.label()}" }
            }
        }
    }
}

#[component]
fn SidebarPlaylists() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let active_id = (player.view == View::Collection)
        .then(|| player.collection.as_ref().map(|c| c.id.clone()))
        .flatten();
    let playlists = player.sidebar_playlists.clone();
    if playlists.is_empty() {
        return rsx! {};
    }
    rsx! {
        div { class: "sidebar-playlists", role: "list", "aria-label": t("Плейлисты"),
            for item in playlists {
                {
                    let id = item.id.clone();
                    let over_id = item.id.clone();
                    let drop_item = item.clone();
                    let open_item = item.clone();
                    let active = active_id.as_deref() == Some(id.as_str());
                    let targeted = playlists::drag::is_sidebar_target(&id);
                    rsx! {
                        button {
                            key: "sb-pl-{id}",
                            class: "sidebar-playlist-item",
                            title: "{item.name}",
                            "aria-current": if active { "page" } else { "false" },
                            "data-drop-target": targeted.then_some("true"),
                            onmousemove: move |event| playlists::drag::over_sidebar_playlist(ui, &over_id, &event),
                            onmouseup: move |event| {
                                let _ = playlists::drag::drop_on_sidebar_playlist(ui, drop_item.clone(), &event);
                            },
                            onclick: move |_| ui.update(|p| p.open_collection(open_item.clone())),
                            media::Cover { art: item.art.clone(), playlist: media::playlist_art(&item), pixels: 96, class: "sidebar-mini-art" }
                            span { "{item.name}" }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn SidebarPins() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let pins = ui.player.peek().settings.music_pins.clone();
    if pins.is_empty() {
        return rsx! {};
    }
    rsx! {
        div { class: "nav-group sidebar-pins", "aria-label": t("Закреплённые"),
            div { class: "sidebar-section-label",
                Glyph { name: "pin" }
                span { {t("Закреплённые")} }
            }
            for pin in pins {
                SidebarPinRow { key: "sb-pin-{pin.id}", pin }
            }
        }
    }
}

#[component]
fn SidebarPinRow(pin: crate::model::MusicPin) -> Element {
    let ui = use_context::<Ui>();
    let menu = controls::use_menu_scope();
    let click_pin = pin.clone();
    let unpin_id = pin.id.clone();
    rsx! {
        div {
            class: "sidebar-pin-row",
            onmousedown: menu.on_context_down(ui),
            oncontextmenu: menu.on_context(ui),
            button {
                class: "sidebar-pin-item",
                title: "{pin.name}",
                onclick: move |_| ui.update(|p| p.activate_pin(&click_pin)),
                media::Cover { art: pin.art.clone(), pixels: 96, class: "sidebar-mini-art" }
                span { "{pin.name}" }
            }
            ContextMenu { scope: menu, label: t("Действия с закреплённым"), class: "sidebar-pin-menu",
                button { onclick: move |_| ui.update(|p| p.remove_pin(&unpin_id)),
                    {t("Открепить")}
                }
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

fn save_window(ui: Ui, window: &shell::Window) {
    let mut state = ui.player;
    let mut player = state.write();
    if !player.settings.mini
        && let Some(size) = window.restored_size()
        && size[0] >= FULL_MIN_SIZE[0]
        && size[1] >= FULL_MIN_SIZE[1]
    {
        player.settings.window = size;
        player.changed();
    }
    player.save();
}

fn finish_close(ui: Ui, window: &shell::Window) {
    crate::watchdog::disarm();
    save_window(ui, window);
    let mut state = ui.player;
    state.write().flush_settings();
    device_watch::shutdown();
    tray::shutdown();
    lyrics_overlay::shutdown();
    window.close();
}

fn hide_to_tray(ui: Ui, window: &shell::Window) {
    save_window(ui, window);
    window.hide();
    tray::update(&ui.player.peek(), true);
}

#[cfg_attr(not(windows), allow(dead_code))]
fn toggle_lyrics_overlay_from_tray(ui: Ui, window: &shell::Window) {
    ui.update(lyrics_overlay::toggle_overlay);
    tray::update(&ui.player.peek(), window.is_hidden());
}

#[cfg_attr(not(windows), allow(dead_code))]
fn quit_from_tray(ui: Ui, window: &shell::Window) {
    if ui.player.peek().settings.confirm_exit {
        window.show_and_focus();
        ui.update(|player| player.confirmation = Some(Confirmation::Exit));
        tray::update(&ui.player.peek(), false);
    } else {
        finish_close(ui, window);
    }
}

fn request_close(ui: Ui, window: &shell::Window) {
    if ui.player.peek().settings.minimize_to_tray {
        hide_to_tray(ui, window);
    } else if ui.player.peek().settings.confirm_exit {
        ui.update(|player| player.confirmation = Some(Confirmation::Exit));
    } else {
        finish_close(ui, window);
    }
}

#[component]
fn Confirm() -> Element {
    let ui = use_context::<Ui>();
    let window = shell::use_window();
    let item = ui.player.peek().confirmation.clone();
    let (title, label) = match item {
        Some(Confirmation::ClearQueue) => (t("Очистить очередь?"), t("Очистить")),
        Some(Confirmation::ReplaceQueue { .. } | Confirmation::ReplaceLibraryQueue { .. }) => {
            (t("Заменить очередь?"), t("Заменить"))
        }
        Some(Confirmation::Exit) => (t("Закрыть Juniper Music?"), t("Закрыть")),
        Some(Confirmation::RemovePlaylist(_)) => (t("Удалить плейлист из медиатеки Apple Music?"), t("Удалить плейлист")),
        Some(Confirmation::DeauthorizeDevice(_)) => (t("Деавторизовать устройство?"), t("Деавторизовать")),
        None => return rsx! {},
    };
    let removal = match &item {
        Some(Confirmation::RemovePlaylist(item)) => Some(item.clone()),
        _ => None,
    };
    let deauth = match &item {
        Some(Confirmation::DeauthorizeDevice(device)) => Some(device.clone()),
        _ => None,
    };
    let removing_playlist = removal.is_some();
    let deauthorizing = deauth.is_some();
    let class = if removing_playlist || deauthorizing { "playlist-modal" } else { "" };
    let name = removal.as_ref().map(|item| item.name.clone());
    rsx! {
        Modal { title, class,
            dismiss: move |_| ui.update(|p| p.confirmation = None),
            if let Some(name) = name {
                p { class: "playlist-summary", strong { "«{name}»" } }
                p { class: "playlist-summary",
                    {t("Плейлист исчезнет из медиатеки на всех устройствах. Вернуть оригинал не получится. Если сохранился список песен, по нему можно будет создать копию.")}
                }
            }
            if let Some(device) = &deauth {
                p { class: "playlist-summary", strong { "{device.name}" } " · {device.device_type}" }
                if device.is_current {
                    p { class: "playlist-summary deauth-warning",
                        {t("Это текущее устройство: после деавторизации сессия Juniper Music будет завершена, и потребуется повторный вход в Apple ID.")}
                    }
                } else {
                    p { class: "playlist-summary",
                        {t("Устройство будет отвязано от вашего Apple ID и освободит слот в лимите авторизованных устройств Apple Music.")}
                    }
                }
            }
            div { class: "modal-actions",
                button { class: "button", onclick: move |_| ui.update(|p| p.confirmation = None), {t("Отмена")} }
                button { class: "button", class: if removing_playlist { "playlist-delete-confirm" } else if deauthorizing { "device-deauth-confirm primary" } else { "primary" },
                    onclick: move |_| {
                        if let Some(item) = &removal {
                            ui.update(|p| p.confirm_playlist_removal(item));
                            return;
                        }
                        if let Some(device) = &deauth {
                            let device = device.clone();
                            ui.update(|p| {
                                p.confirmation = None;
                                p.execute_deauthorize_device(device);
                            });
                            return;
                        }
                        let mut state = ui.player;
                        let item = state.write().confirmation.take();
                        match item {
                            Some(Confirmation::ClearQueue) => ui.update(Player::clear_queue),
                            Some(Confirmation::ReplaceQueue { tracks, shuffle }) => ui.update(|p| p.replace_queue(tracks, shuffle)),
                            Some(Confirmation::ReplaceLibraryQueue { tracks }) => ui.update(|p| p.replace_library_queue(tracks)),
                            Some(Confirmation::Exit) => finish_close(ui, &window),
                            Some(Confirmation::RemovePlaylist(_) | Confirmation::DeauthorizeDevice(_)) | None => {}
                        }
                    }, "{label}"
                }
            }
        }
    }
}

#[component]
fn Modal(title: String, dismiss: EventHandler<MouseEvent>, children: Element,
    #[props(default = "")] class: &'static str) -> Element {
    let ui = use_context::<Ui>();
    use_effect(|| shell::take_focus("juniper-dialog"));
    use_drop(shell::return_focus);
    rsx! {
        div { class: "modal-shade", onclick: move |event| dismiss.call(event),
            section {
                id: "juniper-dialog", tabindex: "-1", class: "modal {class}", role: "dialog", "aria-modal": "true", "aria-label": "{title}",
                onclick: move |event| event.stop_propagation(),
                onkeydown: move |event| {
                    event.stop_propagation();
                    if event.key() == Key::Escape { controls::native_shortcut(ui, Key::Escape, event.modifiers()); }
                },
                div { class: "modal-title",
                    h2 { "{title}" }
                    IconButton { icon: "close", label: t("Закрыть"), action: dismiss }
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
