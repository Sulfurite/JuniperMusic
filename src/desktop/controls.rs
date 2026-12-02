use super::{
    Ui,
    media::Cover,
    player::{CollectionAction, Player, TrackAction, View, supports_collection_play},
    request_close, shell, time_text,
};
use crate::{
    catalog::Collection,
    engine::Command,
    model::{Playback, Repeat},
};
use dioxus::prelude::*;

#[component]
pub(super) fn Glyph(name: &'static str) -> Element {
    let path = match name {
        "back" => "m14.5 5-7 7 7 7",
        "forward" => "m9.5 5 7 7-7 7",
        "sidebar" => "M4 5h16v14H4zM9 5v14",
        "home" => "M3 11 12 4l9 7M5 10v10h5v-6h4v6h5V10",
        "browse" => "M5 5h5v5H5zM14 5h5v5h-5zM5 14h5v5H5zM14 14h5v5h-5z",
        "search" => "M15.5 15.5 21 21M17.5 10.5a7 7 0 1 1-14 0 7 7 0 0 1 14 0Z",
        "library" => "M4 5v14M9 5v14m5-14 5 14",
        "album" => "M20 12a8 8 0 1 1-16 0 8 8 0 0 1 16 0Zm-6 0a2 2 0 1 1-4 0 2 2 0 0 1 4 0Z",
        "artist" => {
            "M15.5 8a3.5 3.5 0 1 1-7 0 3.5 3.5 0 0 1 7 0ZM5 20v-2a5 5 0 0 1 5-5h4a5 5 0 0 1 5 5v2"
        }
        "playlist" => {
            "M4 6h13M4 10h13M4 14h6m5 4v-6l5-1v5.5M15 18a1.8 1.8 0 1 1-3.6 0 1.8 1.8 0 0 1 3.6 0Zm5-1.5a1.8 1.8 0 1 1-3.6 0 1.8 1.8 0 0 1 3.6 0Z"
        }
        "down" => "m6 9 6 6 6-6",
        "star" => "m12 3 2.7 5.5 6.1.9-4.4 4.3 1 6.1-5.4-2.9-5.4 2.9 1-6.1-4.4-4.3 6.1-.9z",
        "history" => "M3 10a9 9 0 1 1 1.4 7M3 5v5h5m4-3v5l3 2",
        "settings" => "M4 6h16M4 12h16M4 18h16M9 4v4m6 2v4m-5 2v4",
        "volume" => "M4 9h4l5-4v14l-5-4H4zm12 0a4 4 0 0 1 0 6m2.5-8a7 7 0 0 1 0 10",
        "mute" => "M4 9h4l5-4v14l-5-4H4zm12 1 5 5m0-5-5 5",
        "lyrics" => "M4 5h16v11h-8l-5 4v-4H4zm4 5h8m-8 3h5",
        "queue" => "M9 6h11M9 12h11M9 18h11M4 6h.2M4 12h.2M4 18h.2",
        "mini" => "M4 5h16v14H4zm9 8h5v4h-5z",
        "expand" => "M9 4H4v5m11-5h5v5M4 15v5h5m11-5v5h-5",
        "shuffle" => {
            "M3 6h3c5.5 0 6.5 12 12 12h3m-3-3 3 3-3 3M3 18h3c1.5 0 2.5-1 3.5-2.4m5-7.2C15.5 7 16.5 6 18 6h3m-3-3 3 3-3 3"
        }
        "repeat" => "M5 11V7h14m-3-3 3 3-3 3m3 3v4H5m3 3-3-3 3-3",
        "repeat-one" => "M5 11V7h14m-3-3 3 3-3 3m3 3v4H5m3 3-3-3 3-3m3.5-3 1.5-.7V14",
        "close" => "m6 6 12 12M18 6 6 18",
        "window-minimize" => "M5 12h14",
        "window-maximize" => "M6 6h12v12H6z",
        "window-restore" => "M9 6h9v9M6 9h9v9H6z",
        "share" => "M12 15V3m-4 4 4-4 4 4M8 10H5v10h14V10h-3",
        "more" => "M5 12h.1m6.9 0h.1m6.9 0h.1",
        "info" => "M12 11v5m0-8h.1M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0Z",
        _ => "",
    };
    let filled = match name {
        "star-filled" => "m12 3 2.7 5.5 6.1.9-4.4 4.3 1 6.1-5.4-2.9-5.4 2.9 1-6.1-4.4-4.3 6.1-.9z",
        "play" => "M8 4.7a1 1 0 0 1 1.55-.83l11 7.33a1 1 0 0 1 0 1.66l-11 7.33A1 1 0 0 1 8 19.36z",
        "pause" => "M7 5h3.5v14H7zm6.5 0H17v14h-3.5z",
        "previous" => "M4 5h2v14H4zm14 0v14L7 12z",
        "next" => "M18 5h2v14h-2zM6 5l11 7-11 7z",
        "note" => "M10 5v11.2a3.5 3 0 1 1-2-3.1V6l11-3v10.2a3.5 3 0 1 1-2-3.1V6.3l-7 1.9z",
        _ => "",
    };
    rsx! {
        svg { class: "glyph", view_box: "0 0 24 24", "aria-hidden": "true",
            if !path.is_empty() {
                path { d: path, fill: "none", stroke: "currentColor", stroke_width: "1.65", stroke_linecap: "round", stroke_linejoin: "round" }
            }
            if !filled.is_empty() { path { d: filled, fill: "currentColor" } }
        }
    }
}

#[component]
pub(super) fn IconButton(
    icon: &'static str,
    label: &'static str,
    action: EventHandler<MouseEvent>,
    #[props(default)] disabled: bool,
    #[props(default)] active: bool,
    #[props(default)] busy: bool,
    #[props(default = "")] class: &'static str,
) -> Element {
    rsx! {
        button {
            class: "icon-button {class}",
            "data-active": active.to_string(),
            "aria-label": label,
            title: label,
            disabled,
            onclick: move |event| action.call(event),
            if busy { Spinner {} } else { Glyph { name: icon } }
        }
    }
}

#[component]
fn Spinner() -> Element {
    rsx! { span { class: "spinner", "aria-hidden": "true" } }
}

#[component]
pub(super) fn Loading(label: &'static str, #[props(default)] inline: bool) -> Element {
    rsx! {
        div { class: if inline { "loading inline" } else { "loading" }, role: "status",
            Spinner {}
            span { "{label}" }
        }
    }
}

/// Identifies one context menu, so a row's right-click can open the menu inside it.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct MenuScope {
    id: u64,
    /// Viewport position the menu opens from, and whether it hangs below a button.
    origin: Signal<(f64, f64, bool)>,
}

impl MenuScope {
    fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Self {
            id: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            origin: Signal::new((0.0, 0.0, false)),
        }
    }

    fn open_at(mut self, ui: Ui, x: f64, y: f64, below: bool) {
        self.origin.set((x, y, below));
        let mut menu = ui.menu;
        menu.set(Some(self.id));
    }

    /// Handler for `oncontextmenu` on the element the menu belongs to.
    pub(super) fn on_context(self, ui: Ui) -> impl FnMut(MouseEvent) + 'static {
        use dioxus::html::point_interaction::InteractionLocation;
        move |event: MouseEvent| {
            event.prevent_default();
            event.stop_propagation();
            let point = event.client_coordinates();
            self.open_at(ui, point.x, point.y, false);
        }
    }
}

/// A menu scope for a row component; pass it to the row's `ContextMenu` and use
/// [`MenuScope::on_context`] on the row.
pub(super) fn use_menu_scope() -> MenuScope {
    use_hook(MenuScope::new)
}

/// A button that opens a menu; also opened by right-clicking its row (`scope`).
///
/// The menu is rendered only while open, with `position: fixed` coordinates
/// computed here, above a transparent layer that closes it.
#[component]
pub(super) fn ContextMenu(
    label: &'static str,
    children: Element,
    #[props(default = "more")] icon: &'static str,
    #[props(default = "")] class: &'static str,
    #[props(default)] scope: Option<MenuScope>,
) -> Element {
    let ui = use_context::<Ui>();
    let own = use_hook(MenuScope::new);
    let scope = scope.unwrap_or(own);
    let mut trigger = use_signal(|| None::<std::rc::Rc<MountedData>>);
    let open = (ui.menu)() == Some(scope.id);
    let flyout = class.contains("library-flyout");
    rsx! {
        div { class: "context-anchor {class}",
            button {
                class: "icon-button", "aria-label": label, title: label,
                "aria-expanded": open.to_string(), "aria-haspopup": "menu",
                onmounted: move |event| trigger.set(Some(event.data())),
                onclick: move |event| {
                    event.stop_propagation();
                    if open {
                        close_menu(ui);
                        return;
                    }
                    let Some(element) = trigger.peek().clone() else { return };
                    spawn(async move {
                        if let Ok(rect) = element.get_client_rect().await {
                            if flyout {
                                scope.open_at(ui, rect.max_x() + 8.0, rect.min_y(), false);
                            } else {
                                scope.open_at(ui, rect.max_x(), rect.max_y() + 5.0, true);
                            }
                        }
                    });
                },
                Glyph { name: icon }
            }
            if open {
                MenuLayer { label, origin: scope.origin, anchored: !flyout, {children} }
            }
        }
    }
}

fn close_menu(ui: Ui) {
    let mut menu = ui.menu;
    if menu.peek().is_some() {
        menu.set(None);
    }
}

#[component]
fn MenuLayer(label: &'static str, origin: Signal<(f64, f64, bool)>, anchored: bool, children: Element) -> Element {
    let ui = use_context::<Ui>();
    let [width, height] = super::shell::use_window().viewport();
    let (x, y, below) = origin();
    const EDGE: f64 = 8.0;
    // Open toward the side with more room; the far edge stays inside the window.
    let horizontal = if anchored && below {
        format!("right:{:.0}px;", (width - x).max(EDGE))
    } else if x > width / 2.0 {
        format!("right:{:.0}px;", (width - x).max(EDGE))
    } else {
        format!("left:{:.0}px;", x.max(EDGE))
    };
    let (vertical, room) = if y > height * 0.6 {
        let bottom = if below { height - y + 10.0 } else { height - y };
        (format!("bottom:{:.0}px;", bottom.max(EDGE)), height - bottom - EDGE)
    } else {
        (format!("top:{:.0}px;", y.max(EDGE)), height - y - EDGE)
    };
    rsx! {
        div { class: "menu-shade",
            onmousedown: move |event| { event.stop_propagation(); close_menu(ui); },
            oncontextmenu: move |event| { event.prevent_default(); event.stop_propagation(); close_menu(ui); },
            onwheel: move |_| close_menu(ui),
        }
        div { class: "context-menu", role: "menu", "aria-label": label,
            style: "{horizontal}{vertical}max-height:{room.max(120.0):.0}px",
            onmounted: move |event| { spawn(async move { let _ = event.data().set_focus(true).await; }); },
            tabindex: "-1",
            // Item buttons run first; the click then bubbles here and closes the menu.
            onclick: move |_| close_menu(ui),
            onkeydown: move |event| {
                if event.key() == Key::Escape {
                    event.prevent_default();
                    event.stop_propagation();
                    close_menu(ui);
                }
            },
            {children}
        }
    }
}

/// A nested group inside a context menu, expanded in place.
#[component]
pub(super) fn Submenu(label: &'static str, children: Element) -> Element {
    let mut open = use_signal(|| false);
    rsx! {
        div { class: "context-submenu", "data-open": open().to_string(),
            button { class: "submenu-toggle", "aria-expanded": open().to_string(),
                onclick: move |event| { event.stop_propagation(); open.toggle(); },
                "{label}" Glyph { name: "forward" }
            }
            if open() { {children} }
        }
    }
}

/// A button with a panel that stays open while it is used (volume, lyric options).
#[component]
pub(super) fn Popover(
    icon: &'static str,
    label: &'static str,
    children: Element,
    #[props(default = "")] class: &'static str,
    #[props(default = "")] body: &'static str,
) -> Element {
    let ui = use_context::<Ui>();
    let own = use_hook(MenuScope::new);
    let open = (ui.menu)() == Some(own.id);
    rsx! {
        div { class: "popover {class}", "data-open": open.to_string(),
            button { class: "icon-button", title: label, "aria-label": label, "aria-expanded": open.to_string(),
                onclick: move |_| if open { close_menu(ui) } else { own.open_at(ui, 0.0, 0.0, true) },
                Glyph { name: icon }
            }
            if open {
                div { class: "menu-shade",
                    onmousedown: move |event| { event.stop_propagation(); close_menu(ui); },
                }
                div { class: "popover-body {body}",
                    onkeydown: move |event| if event.key() == Key::Escape { close_menu(ui) },
                    {children}
                }
            }
        }
    }
}

#[component]
pub(super) fn CollectionMenu(item: Collection) -> Element {
    let ui = use_context::<Ui>();
    let player = ui.player.peek();
    let opens = if item.kind.ends_with("artists") {
        "Открыть артиста"
    } else if item.kind.ends_with("playlists") {
        "Открыть плейлист"
    } else if item.kind.ends_with("albums") {
        "Открыть альбом"
    } else {
        "Открыть подборку"
    };
    let playback = supports_collection_play(&item) && player.playable();
    let open = item.clone();
    let search = item.name.clone();
    rsx! {
        button { onclick: move |_| ui.update(|p| p.open_collection(open.clone())), "{opens}" }
        if playback {
            hr {}
            CollectionPlaybackMenu { item }
        }
        if player.has_catalog() {
            hr {}
            button { onclick: move |_| ui.update(|p| p.search_for(search.clone())), "Найти в Apple Music" }
        }
    }
}

#[component]
pub(super) fn CollectionPlaybackMenu(item: Collection) -> Element {
    let ui = use_context::<Ui>();
    rsx! {
        for (action, label) in [
            (CollectionAction::Play, "Воспроизвести"),
            (CollectionAction::Shuffle, "Перемешать"),
            (CollectionAction::Next, "Воспроизвести следующим"),
            (CollectionAction::Append, "Добавить в очередь"),
        ] {
            {
                let item = item.clone();
                rsx! {
                    button { key: "{label}", onclick: move |_| ui.update(|p| p.collection_action(item.clone(), action)), "{label}" }
                }
            }
        }
    }
}

#[component]
pub(super) fn Transport() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let window = shell::use_window();
    let collapsed = player.settings.collapsed;
    let mini = player.settings.mini;
    let sidebar_label = if collapsed {
        "Развернуть меню"
    } else {
        "Свернуть меню"
    };
    let mini_label = if mini {
        "Восстановить плеер"
    } else {
        "Мини-плеер"
    };
    let mini_window = window.clone();
    let expansion_window = window.clone();
    let expansion_label = if player.mini_expanded { "Компактный мини-плеер" } else { "Расширить мини-плеер" };
    rsx! {
        header { class: "titlebar",
            if mini && player.mini_expanded {
                Cover { art: player.settings.queue.current.as_ref().and_then(|track| track.art.clone()), pixels: 720, class: "mini-backdrop" }
            }
            WindowDrag { class: "titlebar-drag" }
            WindowDrag { class: "window-drag-band" }
            if mini { NowPlaying {} }
            div { class: "transport-start",
                if !mini {
                    div { class: "title-nav",
                        IconButton {
                            icon: "sidebar", label: sidebar_label,
                            action: move |_| ui.settings(|s| s.collapsed = !s.collapsed)
                        }
                        div { class: "history-buttons",
                            IconButton { icon: "back", label: "Назад", disabled: !player.can_go_back(), action: move |_| ui.update(Player::go_back) }
                            IconButton { icon: "forward", label: "Вперёд", disabled: !player.can_go_forward(), action: move |_| ui.update(Player::go_forward) }
                        }
                    }
                }
                PlayerControls {}
            }
            if !mini { NowPlaying {} }
            div { class: "title-end",
              div { class: "player-tools",
                Volume {}
                if !mini {
                    IconButton { icon: "lyrics", label: "Текст песни", active: player.lyrics_open, action: move |_| ui.update(Player::toggle_lyrics) }
                    IconButton { icon: "queue", label: "Очередь", active: player.queue_panel_open, action: move |_| ui.update(Player::toggle_queue_panel) }
                }
                IconButton {
                    icon: "mini", label: mini_label,
                    action: move |_| shell::later(mini_window.clone(), move |window| toggle_mini(ui, window))
                }
                if mini && player.settings.extensions.wave_mini {
                    IconButton { icon: "expand", active: player.mini_expanded,
                        label: expansion_label,
                        action: move |_| shell::later(expansion_window.clone(), move |window| {
                            let expanded = !ui.player.peek().mini_expanded;
                            ui.update(|p| p.mini_expanded = expanded);
                            window.set_size([520.0, if expanded { 390.0 } else { 92.0 }]);
                        })
                    }
                }
              }
              WindowButtons { mini }
            }
        }
    }
}

#[component]
fn WindowButtons(mini: bool) -> Element {
    let ui = use_context::<Ui>();
    let window = shell::use_window();
    let mut maximized = use_signal(|| window.is_maximized());
    let resized = window.clone();
    shell::use_window_events(move |event| {
        if event == shell::WindowEvent::Resized {
            let value = resized.is_maximized();
            if *maximized.peek() != value { maximized.set(value); }
        }
    });
    let minimize = window.clone();
    let maximize = window.clone();
    let (icon, label) = if maximized() { ("window-restore", "Восстановить окно") } else { ("window-maximize", "Развернуть окно") };
    rsx! {
        div { class: "window-actions",
            WindowDrag { class: "window-drag" }
            IconButton { class: "window-button", icon: "window-minimize", label: "Свернуть окно",
                action: move |_| shell::later(minimize.clone(), |window| window.minimize()) }
            if !mini {
                IconButton { class: "window-button", icon, label,
                    action: move |_| shell::later(maximize.clone(), |window| window.toggle_maximized()) }
            }
            IconButton { class: "window-button window-close", icon: "close", label: "Закрыть окно",
                action: move |_| shell::later(window.clone(), move |window| request_close(ui, window)) }
        }
    }
}

/// Moves the window with the OS caption drag (`WM_NCLBUTTONDOWN`/`HTCAPTION` on Windows).
///
/// Do not use CSS `app-region: drag` instead. WebView2 turns the drag area minus
/// every `no-drag` control into one child HWND per rectangle (103 for the player
/// bar) and repositions all of them on the UI thread after each layout or
/// animation frame. That message storm froze input, window dragging and
/// playback updates for seconds at a time.
#[component]
pub(super) fn WindowDrag(class: &'static str) -> Element {
    use dioxus::html::{input_data::MouseButton, point_interaction::PointerInteraction};
    let ui = use_context::<Ui>();
    let window = shell::use_window();
    let maximize = window.clone();
    rsx! {
        div { class, title: "Перетащить окно",
            onmousedown: move |event| {
                if event.trigger_button() == Some(MouseButton::Primary) {
                    event.prevent_default();
                    shell::later(window.clone(), |window| window.drag());
                }
            },
            ondoubleclick: move |_| {
                if !ui.player.peek().settings.mini {
                    shell::later(maximize.clone(), |window| window.toggle_maximized());
                }
            },
        }
    }
}

#[component]
pub(super) fn PlayerControls() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.playback.read();
    let player = ui.player.peek();
    let repeat = player.settings.repeat;
    let running = player.playback_running();
    let available = player.playable();
    let current = player.settings.queue.current.is_some();
    let next = !player.settings.queue.upcoming.is_empty()
        || (current && (repeat == Repeat::All || player.settings.extensions.wave_mode != crate::model::WaveMode::Off));
    let buffering = player.state.status == Playback::Buffering;
    let (play_icon, play_label) = if buffering {
        ("pause", "Буферизация. Нажмите для паузы")
    } else if running {
        ("pause", "Пауза")
    } else {
        ("play", "Воспроизвести")
    };
    let repeat_icon = if repeat == Repeat::One {
        "repeat-one"
    } else {
        "repeat"
    };
    rsx! {
        div { class: "player-controls",
            IconButton { class: "secondary-transport", icon: "shuffle", label: "Перемешать", active: player.settings.shuffle, action: move |_| ui.update(Player::toggle_shuffle) }
            IconButton { icon: "previous", label: "Предыдущий трек", disabled: !available || !current, action: move |_| ui.transport(Player::previous) }
            IconButton { class: "play-button", icon: play_icon, label: play_label, busy: buffering, disabled: !available || (!current && !next), action: move |_| ui.transport(Player::toggle) }
            IconButton { icon: "next", label: "Следующий трек", disabled: !available || !next, action: move |_| ui.transport(|p| p.next(false)) }
            IconButton { class: "secondary-transport", icon: repeat_icon, label: "Повтор", active: repeat != Repeat::Off, action: move |_| ui.settings(|s| s.repeat = s.repeat.toggle()) }
        }
    }
}

#[component]
fn NowPlaying() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.playback.read();
    let player = ui.player.peek();
    let window = shell::use_window();
    let mini = player.settings.mini;
    let track = player.settings.queue.current.clone();
    let title = track
        .as_ref()
        .map_or("Выберите трек", |track| track.title.as_str());
    let artist = track.as_ref().map_or("", |track| track.artist.as_str());
    let album = track.as_ref().map_or("", |track| track.album.as_str());
    let available = player.playable();
    let catalog = player.has_catalog();
    let duration = player.duration();
    let position = player
        .seek
        .map_or_else(|| player.position(), |value| value as u64);
    let percent = if duration > 0 {
        position as f64 * 100.0 / duration as f64
    } else {
        0.0
    };
    let quality = player.state.format.as_ref().and_then(|format| {
        let quality = format.quality()?;
        Some(format!(
            "{quality} · {} бит · {:.1} кГц",
            format.bits,
            f64::from(format.sample_rate) / 1000.0
        ))
    });
    let art = track.as_ref().and_then(|track| track.art.clone());
    let release_date = track.as_ref().filter(|_| player.settings.extensions.release_date)
        .and_then(|track| {
            let date = super::pages::localized_release_date(&track.release_date)?;
            let age = release_age(&track.release_date);
            Some(age.map_or(date.clone(), |age| format!("{date} · {age}")))
        });
    let title_action = track.as_ref().is_some_and(|track| track.playable() && !album.is_empty()) && catalog;
    let artist_action = track.clone().filter(|_| catalog && !artist.trim().is_empty());
    let album_window = window.clone();
    rsx! {
        div { class: "now",
            Cover { art, pixels: 128, class: "now-art" }
            if !mini && let Some(date) = release_date.as_deref() {
                span { class: "release-date-pill", title: "Дата релиза", "{date}" }
            }
            div { class: "now-meta",
                div { class: "now-heading",
                    if title_action {
                        button { class: "now-title", title: "{title}", onclick: move |_| {
                            if mini { shell::later(album_window.clone(), move |window| toggle_mini(ui, window)); }
                            ui.update(Player::open_current_album);
                        }, "{title}" }
                    } else { strong { class: "now-title", "{title}" } }
                    if let Some(track) = track.as_ref().filter(|_| !mini) {
                        ContextMenu { label: "Действия с треком", class: "now-menu",
                            if let Some(quality) = quality { div { class: "menu-note", "{quality}" } }
                            TrackMenu { track: track.clone() }
                        }
                    }
                }
                div { class: "now-subtitle",
                    if let Some(artist_track) = artist_action {
                        button { class: "artist-link", title: "Открыть артиста — {artist}", onclick: move |_| {
                            if mini { shell::later(window.clone(), move |window| toggle_mini(ui, window)); }
                            ui.update(|player| player.open_artist_for(&artist_track));
                        }, "{artist}" }
                    } else if !artist.is_empty() {
                        span { title: "{artist}", "{artist}" }
                    } else if track.is_none() {
                        span { "Juniper Music" }
                    }
                    if !mini && !album.is_empty() && album != title {
                        if !artist.is_empty() { span { class: "now-separator", "—" } }
                        span { class: "now-album", title: "{album}", "{album}" }
                    }
                }
            }
            if duration > 0 {
                div { class: "now-progress",
                    div { class: "now-times", "aria-hidden": "true",
                        time { "{time_text(position)}" }
                        time { "{time_text(duration)}" }
                    }
                    input {
                            class: "slider", r#type: "range", min: "0", max: "{duration}", step: "100", value: "{position}",
                            disabled: !available || !matches!(player.state.status, Playback::Playing | Playback::Paused),
                            style: "--level:{percent}%", "aria-label": "Позиция воспроизведения",
                            "aria-valuetext": "{time_text(position)} из {time_text(duration)}",
                            oninput: move |event| {
                                let mut state = ui.player;
                                state.write().seek = event.value().parse().ok();
                                ui.changed(false);
                            },
                            onchange: move |event| {
                                if let Ok(position) = event.value().parse() {
                                    let mut state = ui.player;
                                    let mut player = state.write();
                                    player.seek = None;
                                    player.seek_to(position);
                                    ui.changed(false);
                                }
                            },
                    }
                }
            }
            if let Some(track) = track.filter(|_| !mini) {
                {
                    let is_favorite = player.remote_favorite(&track);
                    let can_favorite = catalog && track.playable() && !player.favorite_pending && !is_favorite;
                    let favorite_label = if is_favorite { "В избранном Apple Music" } else { "В избранное Apple Music" };
                    rsx! {
                        div { class: "now-actions",
                            IconButton { class: "now-favorite", icon: "star-filled", label: favorite_label,
                                active: is_favorite, disabled: !can_favorite, busy: player.favorite_pending,
                                action: move |_| ui.update(|p| p.track_action(&track, TrackAction::Favorite)) }
                        }
                    }
                }
            }
        }
    }
}

// Month-based age adapted from Beautiful Release Date (MIT).
fn release_age(raw: &str) -> Option<String> {
    let date = time::Date::parse(raw, &time::format_description::well_known::Iso8601::DEFAULT).ok()?;
    let now = time::OffsetDateTime::now_utc().date();
    if date > now { return None; }
    let year_delta = now.year() - date.year();
    let month_delta = i32::from(u8::from(now.month())) - i32::from(u8::from(date.month()));
    let months = (year_delta * 12 + month_delta - i32::from(now.day() < date.day())).max(0);
    match (months / 12, months % 12) {
        (0, 0) => None,
        (0, months) => Some(format!("{months} мес.")),
        (years, 0) => Some(format!("{years} г.")),
        (years, months) => Some(format!("{years} г. {months} мес.")),
    }
}

#[component]
fn Volume() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.playback.read();
    let player = ui.player.peek();
    let volume = player.effective_volume();
    let icon = if volume == 0.0 { "mute" } else { "volume" };
    let mute_label = if player.muted {
        "Включить звук"
    } else {
        "Выключить звук"
    };
    rsx! {
        Popover { icon, label: "Громкость", class: "volume", body: "volume-body",
                IconButton {
                    icon,
                    label: mute_label,
                    action: move |_| {
                        let mut state = ui.player;
                        let mut p = state.write();
                        p.muted = !p.muted;
                        p.send(Command::Volume(p.effective_volume()));
                        ui.changed(false);
                    }
                }
                input {
                    class: "slider", r#type: "range", min: "0", max: "100", value: "{volume}",
                    style: "--level:{volume}%", "aria-label": "Уровень громкости",
                    oninput: move |event| {
                        if let Ok(volume) = event.value().parse() {
                            let mut state = ui.player;
                            state.write().set_volume(volume);
                            ui.changed(false);
                        }
                    },
                }
                output { "{volume:.0}%" }
        }
    }
}

#[component]
pub(super) fn TrackMenu(
    track: crate::model::Track,
    queue_index: Option<usize>,
    library: Option<(std::sync::Arc<Vec<crate::model::Track>>, usize)>,
) -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let playable = track.playable();
    let catalog = player.has_catalog();
    let available = playable && player.playable();
    let remote_favorite = playable && catalog && !player.favorite_pending && !player.remote_favorite(&track);
    let local_label = if player
        .settings
        .local_favorites
        .iter()
        .any(|item| item.same_song(&track))
    {
        "Убрать из локального избранного"
    } else {
        "Сохранить локально"
    };
    let play = queue_index.map_or(TrackAction::Play, TrackAction::Jump);
    let mut options = vec![
        (play, "Воспроизвести", available),
        (TrackAction::Next, "Воспроизвести следующим", available),
        (TrackAction::Queue, "Добавить в очередь", available),
        (
            TrackAction::Favorite,
            "В избранное Apple Music",
            remote_favorite,
        ),
        (TrackAction::Local, local_label, true),
    ];
    if catalog {
        if !track.artist.trim().is_empty() {
            options.push((TrackAction::Artist, "Перейти к артисту", true));
        }
        if playable && !track.album.is_empty() {
            options.push((TrackAction::Album, "Перейти к альбому", true));
        }
    }
    if let Some(index) = queue_index {
        options.push((TrackAction::Remove(index), "Убрать из очереди", true));
    }
    let clip = (!track.artist.trim().is_empty() && !track.title.trim().is_empty())
        .then(|| (track.artist.clone(), track.title.clone()));
    rsx! {
        for (action, label, enabled) in options {
            {
                let track = track.clone();
                let library = library.clone();
                rsx! {
                    div { key: "{label}", class: "menu-row",
                        if matches!(action, TrackAction::Favorite | TrackAction::Remove(_)) { hr {} }
                        button { disabled: !enabled,
                            onclick: {
                                let window = shell::window();
                                move |_| {
                                    if matches!(action, TrackAction::Play) && let Some((tracks, index)) = &library {
                                        ui.transport(|p| p.play_library_from(tracks, *index));
                                        return;
                                    }
                                    if matches!(action, TrackAction::Artist | TrackAction::Album) && ui.player.peek().settings.mini {
                                        shell::later(window.clone(), move |window| toggle_mini(ui, window));
                                    }
                                    if matches!(action, TrackAction::Play | TrackAction::Jump(_)) {
                                        ui.transport(|p| p.track_action(&track, action));
                                    } else {
                                        ui.update(|p| p.track_action(&track, action));
                                    }
                                }
                            },
                            "{label}"
                        }
                    }
                }
            }
        }
        if let Some((artist, title)) = clip {
            div { class: "menu-row",
                hr {}
                button { onclick: move |_| super::video::watch_clip(ui, artist.clone(), title.clone()),
                    "Смотреть клип на YouTube"
                }
            }
        }
    }
}

fn toggle_mini(ui: Ui, window: &shell::Window) {
    let enable = !ui.player.peek().settings.mini;
    if enable { super::save_window(ui, window); }
    ui.settings(|settings| settings.mini = enable);
    ui.update(|p| p.mini_expanded = false);
    window.set_always_on_top(enable && ui.player.peek().settings.mini_on_top);
    if enable {
        window.set_maximized(false);
        window.set_min_size(super::MINI_MIN_SIZE);
        window.set_size([520.0, 92.0]);
    } else {
        window.set_min_size(super::FULL_MIN_SIZE);
        window.set_size(ui.player.peek().settings.window);
    }
}

pub(super) fn shortcut(event: KeyboardEvent, ui: Ui) {
    let modifiers = event.modifiers();
    let control = modifiers.contains(Modifiers::CONTROL);
    let shift = modifiers.contains(Modifiers::SHIFT);
    let alt = modifiers.contains(Modifiers::ALT);
    let key = event.key();
    if control
        && shift
        && !alt
        && let Key::Character(character) = &key
    {
        let window = shell::window();
        match character.to_ascii_lowercase().as_str() {
            "m" => shell::later(window, move |window| toggle_mini(ui, window)),
            "f" => shell::later(window, |window| window.toggle_fullscreen()),
            _ => return,
        }
        event.prevent_default();
        return;
    }
    let action: fn(&mut Player) = match (control, alt, shift, &key) {
        (false, true, false, Key::ArrowLeft) | (_, _, _, Key::BrowserBack) => Player::go_back,
        (false, true, false, Key::ArrowRight) | (_, _, _, Key::BrowserForward) => {
            Player::go_forward
        }
        (true, false, false, Key::ArrowLeft) => Player::previous,
        (true, false, false, Key::ArrowRight) => |p| p.next(false),
        (true, false, false, Key::ArrowUp) => {
            |p| p.set_volume((p.effective_volume() + 5.0).min(100.0))
        }
        (true, false, false, Key::ArrowDown) => {
            |p| p.set_volume((p.effective_volume() - 5.0).max(0.0))
        }
        (false, false, false, Key::Character(key)) if key == " " => Player::toggle,
        (false, false, false, Key::Escape) if ui.player.peek().lyrics_stage => |p| p.lyrics_stage = false,
        (true, false, false, Key::Character(key)) => match key.as_str() {
            "." => |p| p.send(Command::Stop(p.generation)),
            "," => |p| p.navigate(View::Settings),
            "f" => |p| p.navigate(View::Search),
            "l" => Player::open_current_album,
            _ => return,
        },
        _ => return,
    };
    event.prevent_default();
    ui.update(action);
}
