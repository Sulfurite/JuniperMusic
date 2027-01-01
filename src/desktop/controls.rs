use super::{
    hotkeys,
    LibraryTab, Ui,
    media::Cover,
    player::{CollectionAction, Player, SleepTimer, TrackAction, View, supports_collection_play},
    release_date::{Placement, ReleaseDate},
    request_close, search, shell, time_text,
};
use crate::{
    i18n::{t, tf},
    catalog::{Collection, FavoriteTarget},
    engine::Command,
    model::{Playback, Repeat},
};
use dioxus::{
    html::{
        input_data::MouseButton,
        point_interaction::{InteractionLocation, PointerInteraction},
    },
    prelude::*,
};

mod sections;

#[derive(Clone, Copy)]
struct NativeControls {
    overlay: Signal<Option<(u64, Element)>>,
    /// A list opened from a control inside the open panel (a dropdown in a popover).
    nested: Signal<Option<(u64, Element)>>,
    drag: CopyValue<Option<SliderDrag>>,
}

pub(super) fn use_overlay() {
    use_context_provider(|| NativeControls {
        overlay: Signal::new(None),
        nested: Signal::new(None),
        drag: CopyValue::new(None),
    });
}

#[component]
pub(super) fn Overlay() -> Element {
    {
        let ui = use_context::<Ui>();
        let controls = use_context::<NativeControls>();
        let menu = (ui.menu)();
        let overlay = controls.overlay.read();
        if let Some((id, panel)) = &*overlay
            && Some(*id) == menu
        {
            let nested = controls.nested.read().as_ref().map(|(_, list)| list.clone());
            return rsx! {
                {panel.clone()}
                if let Some(list) = nested { {list} }
            };
        }
    }
    rsx! {}
}

pub(super) fn use_native_overlay(id: u64, panel: Option<Element>) {
    let ui = use_context::<Ui>();
    let NativeControls { mut overlay, .. } = use_context();
    use_effect(use_reactive((&panel,), move |(panel,)| {
        if let Some(panel) = panel
            && *ui.menu.peek() == Some(id)
        {
            overlay.set(Some((id, panel)));
        } else if overlay
            .peek()
            .as_ref()
            .is_some_and(|(owner, _)| *owner == id)
        {
            overlay.set(None);
        }
    }));
    use_drop(move || {
        if *ui.menu.peek() == Some(id) {
            close_menu(ui);
        }
        if overlay
            .peek()
            .as_ref()
            .is_some_and(|(owner, _)| *owner == id)
        {
            overlay.set(None);
        }
    });
}

/// Blitz 0.2 doesn't paint an input's `placeholder`. In the native build this draws it in
/// the input's place, under the transparent field, while the value is empty.
#[component]
pub(super) fn Placeholder(text: &'static str, shown: bool) -> Element {
    if shown {
        rsx! { span { class: "native-placeholder", "aria-hidden": "true", "{text}" } }
    } else {
        rsx! {}
    }
}

fn glyph_paths(name: &str) -> (&'static str, &'static str) {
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
        "playlist" => "M3 7h8M3 10.4h8M3 13.8h8",
        "down" => "m6 9 6 6 6-6",
        "up" => "m6 15 6-6 6 6",
        "grip" => "M6 8h12M6 12h12M6 16h12",
        "sort" => "M3 7h18M6 12h12M9 17h6",
        "pencil" => "m4 16 12-12 4 4L8 20l-5 1 1-5Zm10-10 4 4",
        "check" => "m5 12.5 4.5 4.5L19 7.5",
        "plus" => "M12 5v14M5 12h14",
        "star" => "m12 3 2.7 5.5 6.1.9-4.4 4.3 1 6.1-5.4-2.9-5.4 2.9 1-6.1-4.4-4.3 6.1-.9z",
        "history" => "M3 10a9 9 0 1 1 1.4 7M3 5v5h5m4-3v5l3 2",
        "settings" => "M4 6h16M4 12h16M4 18h16M9 4v4m6 2v4m-5 2v4",
        "volume" => "M4 9h4l5-4v14l-5-4H4zm12 0a4 4 0 0 1 0 6m2.5-8a7 7 0 0 1 0 10",
        // Three phase-shifted waves, drawn at 18 px on the card.
        "lossless" => "M2 12C3 5.5 5.4 5.5 6.7 12S10.2 18.5 11.4 12M6.7 12C8 5.5 10.1 5.5 11.4 12S14.9 18.5 16.1 12M11.4 12C12.7 5.5 14.8 5.5 16.1 12S20 18.5 21.5 12",
        "audio-wave" => "M3 10v4m4.5-8v12M12 3v18m4.5-13v8M21 10v4",
        "mute" => "M4 9h4l5-4v14l-5-4H4zm12 1 5 5m0-5-5 5",
        "lyrics" => "M4 5h16v11h-8l-5 4v-4H4zm4 5h8m-8 3h5",
        "lyrics-overlay" => "M4 4.5h16a1 1 0 0 1 1 1v10a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1v-10a1 1 0 0 1 1-1ZM12 17v3m-4 0h8M6.5 13h4m3 0h4",
        "queue-panel" => "M4 4h16v16H4zM11 4v16m3-12h3m-3 4h3m-3 4h3",
        "playlist-add" => "M3 6h13M3 11h9M3 16h6m8-5v10m-5-5h10",
        "collapse" => "M4 9h5V4m6 0v5h5M4 15h5v5m6 0v-5h5",
        "restore-player" => "M4 12v8h16V4h-8M4 4l9 9m-7 0h7V6",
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
        "info" => "M12 11v5M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0Z",
        // The "i" alone, for a round button that is its own circle.
        "about" => "M10.5 10.5H12v7m-2 0h4",
        // A broadcast note for Last.fm, a bar chart for local listening stats.
        "scrobble" => "M10 17V5l4-1M10 17a3.5 3 0 1 1-7 0 3.5 3 0 1 1 7 0ZM14 9a5 5 0 0 1 0 7M17 6a9 9 0 0 1 0 13",
        "stats" => "M5 20V11m7 9V4m7 16v-6M3 20h18",
        "duplicates" => "M8 8h12v13H8zM5 16H3V3h12v2M12 13h4m-4 3h4",
        "pin" => "M15 4.5 19.5 9l-2 2-3.5-1-3 3 1 3.5-1.5 1.5-3-3-3.5 3.5-1-1L6.5 14l-3-3L5 9.5l3.5 1 3-3-1-3.5z",
        "folder" => "M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z",
        "image" => "M4 5h16a1 1 0 0 1 1 1v12a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V6a1 1 0 0 1 1-1Zm1 11 4.5-4.5 3.5 3.5 2.5-2.5L19 16M9 9.5a1 1 0 1 1-2 0 1 1 0 0 1 2 0Z",
        "download" => "M12 4v11m-4-4 4 4 4-4M5 19h14",
        "download-done" => "M12 3a9 9 0 1 1 0 18 9 9 0 0 1 0-18Zm-3.5 9.2 2.3 2.3 4.7-4.8",
        "upload" => "M12 15V4m-4 4 4-4 4 4M5 19h14",
        "radio" => "M7.8 7.8a6 6 0 0 0 0 8.4m8.4-8.4a6 6 0 0 1 0 8.4M5 5a10 10 0 0 0 0 14m14-14a10 10 0 0 1 0 14M13.5 12a1.5 1.5 0 1 1-3 0 1.5 1.5 0 0 1 3 0Z",
        _ => "",
    };
    // Dots are filled circles: Vello draws no round caps on a zero-length stroke.
    let filled = match name {
        "more" => "M7.1 12a2.1 2.1 0 1 1-4.2 0 2.1 2.1 0 0 1 4.2 0Zm7 0a2.1 2.1 0 1 1-4.2 0 2.1 2.1 0 0 1 4.2 0Zm7 0a2.1 2.1 0 1 1-4.2 0 2.1 2.1 0 0 1 4.2 0Z",
        "info" => "M13 8a1 1 0 1 1-2 0 1 1 0 0 1 2 0Z",
        "about" => "M13.2 6.6a1.2 1.2 0 1 1-2.4 0 1.2 1.2 0 0 1 2.4 0Z",
        "star-filled" => "m12 3 2.7 5.5 6.1.9-4.4 4.3 1 6.1-5.4-2.9-5.4 2.9 1-6.1-4.4-4.3 6.1-.9z",
        "play" => "M8 4.7a1 1 0 0 1 1.55-.83l11 7.33a1 1 0 0 1 0 1.66l-11 7.33A1 1 0 0 1 8 19.36z",
        "pause" => "M7 5h3.5v14H7zm6.5 0H17v14h-3.5z",
        "previous" => "M4 5h2v14H4zm14 0v14L7 12z",
        "next" => "M18 5h2v14h-2zM6 5l11 7-11 7z",
        "note" => "M10 5v11.2a3.5 3 0 1 1-2-3.1V6l11-3v10.2a3.5 3 0 1 1-2-3.1V6.3l-7 1.9z",
        "playlist" => "M15 5.2q0-.65.65-.8l4.8-1.1q.8-.2.8.65v3.2q0 .6-.65.75l-4.1.95v9.1c0 3.6-6 4.3-6 1 0-2 2-2.7 4.5-3.2z",
        "favorite-cover" => "M11 3a1.05 1.05 0 0 1 2 0l1.77 5.6h5.88a1.05 1.05 0 0 1 .61 1.9l-4.77 3.44 1.84 5.6a1.05 1.05 0 0 1-1.61 1.17L12 17.22l-4.72 3.49a1.05 1.05 0 0 1-1.61-1.17l1.84-5.6-4.77-3.44a1.05 1.05 0 0 1 .61-1.9h5.88z",
        _ => "",
    };
    (path, filled)
}

#[test]
fn distinct_player_actions_have_distinct_glyphs() {
    let mut paths = std::collections::HashSet::new();
    for name in [
        "lyrics", "lyrics-overlay", "queue", "queue-panel", "playlist", "playlist-add",
        "duplicates", "mini", "restore-player", "expand", "collapse", "window-restore",
        "sidebar", "settings", "lossless", "audio-wave", "stats", "scrobble", "more", "radio",
    ] {
        let glyph = glyph_paths(name);
        assert_ne!(glyph, ("", ""), "empty icon: {name}");
        assert!(paths.insert(glyph), "duplicate icon: {name}");
    }
}

#[component]
pub(super) fn Glyph(name: &'static str) -> Element {
    let (path, filled) = glyph_paths(name);
    rsx! {
        svg { class: "glyph", view_box: "0 0 24 24", "aria-hidden": "true",
            if !path.is_empty() {
                path { d: path, fill: "none", stroke: "currentColor", stroke_width: if name == "lossless" { "1.35" } else { "1.65" }, stroke_linecap: "round", stroke_linejoin: "round" }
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
            onmousedown: stop_window_drag,
            onclick: move |event| if !disabled { action.call(event) },
            if busy { Spinner {} } else { Glyph { name: icon } }
        }
    }
}

#[component]
pub(super) fn Spinner() -> Element {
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
    pub(super) id: u64,
    /// Viewport position the menu opens from, and whether it hangs below a button.
    pub(super) origin: Signal<(f64, f64, bool)>,
}

impl MenuScope {
    fn new() -> Self {
        Self {
            id: next_control_id(),
            origin: Signal::new((0.0, 0.0, false)),
        }
    }

    fn open_at(mut self, ui: Ui, x: f64, y: f64, below: bool) {
        self.origin.set((x, y, below));
        let mut menu = ui.menu;
        menu.set(Some(self.id));
    }

    /// The WebView emits a dedicated context-menu event (including keyboard activation).
    pub(super) fn on_context(self, _ui: Ui) -> impl FnMut(MouseEvent) + 'static {
        move |event: MouseEvent| {
            event.prevent_default();
        }
    }

    /// Blitz emits secondary mousedown instead of a dedicated context-menu event.
    pub(super) fn on_context_down(self, ui: Ui) -> impl FnMut(MouseEvent) + 'static {
        move |event: MouseEvent| {
            if event.trigger_button() != Some(MouseButton::Secondary)
            {
                return;
            }
            event.prevent_default();
            event.stop_propagation();
            let point = event.client_coordinates();
            self.open_at(ui, point.x, point.y, false);
        }
    }

    pub(super) fn anchor_id(self) -> String {
        format!("native-menu-trigger-{}", self.id)
    }

    pub(super) fn open_from_trigger(self, ui: Ui, window: shell::Window, event: MouseEvent, flyout: bool) {
        let point = event.client_coordinates();
        self.open_measured(ui, window, (point.x, point.y + 5.0, !flyout), flyout);
    }

    fn open_measured(
        mut self,
        ui: Ui,
        window: shell::Window,
        fallback: (f64, f64, bool),
        flyout: bool,
    ) {
        self.open_at(ui, fallback.0, fallback.1, fallback.2);
        spawn(async move {
            if let Some(rect) = window.measure(self.anchor_id()).await
                && *ui.menu.peek() == Some(self.id)
                && *self.origin.peek() == fallback
            {
                self.origin.set(if flyout {
                    (rect.x + rect.width + 8.0, rect.y, false)
                } else {
                    (rect.x + rect.width, rect.y + rect.height + 5.0, true)
                });
            }
        });
    }
}

fn next_control_id() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// A menu scope for a row component; pass it to the row's `ContextMenu` and use
/// [`MenuScope::on_context`] on the row.
pub(super) fn use_menu_scope() -> MenuScope {
    use_hook(MenuScope::new)
}

#[component]
pub(super) fn PlaylistNav(selected: bool) -> Element {
    let ui = use_context::<Ui>();
    let tab = LibraryTab::Playlists;
    let label = tab.label();
    let scope = use_menu_scope();
    let open = (ui.menu)() == Some(scope.id);
    let panel = open.then(|| rsx! {
        MenuLayer { label, origin: scope.origin, anchored: false,
            PlaylistActions {}
        }
    });
    use_native_overlay(scope.id, panel);
    rsx! {
        button { id: scope.anchor_id(), class: "nav-item playlist-nav", title: label, "aria-label": label,
            "aria-current": if selected { "page" } else { "false" },
            "aria-haspopup": "menu", "aria-expanded": open.to_string(), "aria-keyshortcuts": "Shift+F10",
            onmousedown: scope.on_context_down(ui),
            oncontextmenu: scope.on_context(ui),
            onkeydown: move |event| {
                if event.key() == Key::ContextMenu || event.key() == Key::F10 && event.modifiers().contains(Modifiers::SHIFT) {
                    event.prevent_default();
                    event.stop_propagation();
                    scope.open_measured(ui, shell::window(), (8., 8., false), true);
                }
            },
            onclick: move |_| ui.update(|p| p.select_library_tab(tab)),
            Glyph { name: tab.icon() }
            span { "{label}" }
        }
    }
}

#[component]
fn PlaylistActions() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let disabled = !player.has_catalog() || player.playlists.busy();
    use_effect(|| shell::take_focus("playlist-menu-new"));
    use_drop(shell::return_focus);
    let switch = |previous, next| move |event: KeyboardEvent| {
        if matches!(event.key(), Key::ArrowDown | Key::ArrowUp) {
            event.prevent_default();
            event.stop_propagation();
            shell::focus(if event.key() == Key::ArrowUp { previous } else { next });
        }
    };
    rsx! {
        button { id: "playlist-menu-new", class: "playlist-new", role: "menuitem", disabled,
            onkeydown: switch("playlist-menu-refresh", "playlist-menu-recover"),
            onclick: move |_| ui.update(Player::new_playlist), {t("Новый плейлист")}
        }
        button { id: "playlist-menu-recover", class: "playlist-recover", role: "menuitem", disabled,
            onkeydown: switch("playlist-menu-new", "playlist-menu-refresh"),
            onclick: move |_| ui.update(Player::recover_playlists), {t("Восстановить плейлист")}
        }
        hr {}
        button { id: "playlist-menu-refresh", class: "playlist-refresh", role: "menuitem", disabled,
            onkeydown: switch("playlist-menu-recover", "playlist-menu-new"),
            onclick: move |_| ui.update(Player::reload_playlists), {t("Обновить список")}
        }
    }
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
    let open = (ui.menu)() == Some(scope.id);
    let flyout = class.contains("library-flyout");
    let panel = open
        .then(|| rsx! { MenuLayer { label, origin: scope.origin, anchored: !flyout, {children} } });
    {
        use_native_overlay(scope.id, panel);
        return rsx! {
            div { class: "context-anchor {class}",
                button {
                    id: scope.anchor_id(),
                    class: "icon-button", "aria-label": label, title: label,
                    "aria-expanded": open.to_string(), "aria-haspopup": "menu",
                    onmousedown: stop_window_drag,
                    onclick: move |event| {
                        event.stop_propagation();
                        if open { close_menu(ui); } else {
                            scope.open_from_trigger(ui, shell::window(), event, flyout);
                        }
                    },
                    Glyph { name: icon }
                }
            }
        };
    }
}

pub(super) fn close_menu(ui: Ui) {
    let mut menu = ui.menu;
    if menu.peek().is_some() {
        menu.set(None);
    }
}

#[component]
fn MenuShade() -> Element {
    let ui = use_context::<Ui>();
    {
        return rsx! {
            div { class: "menu-shade",
                onmousedown: move |event| {
                    if event.trigger_button() == Some(MouseButton::Secondary) {
                        close_menu(ui);
                    }
                    event.stop_propagation();
                },
                onclick: move |event| { event.stop_propagation(); close_menu(ui); },
            }
        };
    }
}

#[component]
fn MenuLayer(
    label: &'static str,
    origin: Signal<(f64, f64, bool)>,
    anchored: bool,
    children: Element,
) -> Element {
    let ui = use_context::<Ui>();
    let [width, height] = super::shell::use_window().viewport();
    let (x, y, below) = origin();
    const EDGE: f64 = 8.0;
    // Open toward the side with more room; the far edge stays inside the window.
    let horizontal = if (anchored && below) || x > width / 2.0 {
        let right = (width - x).clamp(EDGE, (width - 206.0 - EDGE).max(EDGE));
        format!("right:{right:.0}px;")
    } else {
        format!("left:{:.0}px;", x.max(EDGE))
    };
    // Track actions can span several groups. Slide the menu into the window
    // before making it scroll, even when opened from a row near the middle.
    let (vertical, room) = if label == t("Действия с треком") {
        let top = y.clamp(EDGE, (height - EDGE - 570.0).max(EDGE));
        (format!("top:{top:.0}px;"), height - top - EDGE)
    } else if y > height * 0.6 {
        let bottom = if below { height - y + 10.0 } else { height - y };
        (
            format!("bottom:{:.0}px;", bottom.max(EDGE)),
            height - bottom - EDGE,
        )
    } else {
        (format!("top:{:.0}px;", y.max(EDGE)), height - y - EDGE)
    };
    let max_height = room.max(1.0);
    return rsx! {
        MenuShade {}
        div { class: "context-menu", role: "menu", "aria-label": label,
            style: "{horizontal}{vertical}max-height:{max_height:.0}px",
            onclick: move |_| close_menu(ui),
            {children}
        }
    };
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
    {
        let window = shell::use_window();
        use_native_overlay(
            own.id,
            open.then(|| {
                rsx! {
                    NativePopover { body, origin: own.origin, {children} }
                }
            }),
        );
        return rsx! {
            div { class: "popover {class}", "data-open": open.to_string(),
                button { id: own.anchor_id(), class: "icon-button", title: label, "aria-label": label,
                    "aria-expanded": open.to_string(),
                    onmousedown: stop_window_drag,
                    onclick: move |event| {
                        if open { close_menu(ui); } else {
                            own.open_from_trigger(ui, window.clone(), event, false);
                        }
                    },
                    Glyph { name: icon }
                }
            }
        };
    }
}

#[component]
pub(super) fn NativePopover(
    body: &'static str,
    origin: Signal<(f64, f64, bool)>,
    children: Element,
) -> Element {
    use_context_provider(|| InPopover(Signal::new(None)));
    let [width, height] = shell::use_window().viewport();
    let (x, y, _) = origin();
    // A title-row quality icon is higher than the bottom of the card.
    let y = if body == "signal-path-body" { y.max(66.0) } else { y };
    let panel_width = if body == "volume-body" { 228.0 } else { 320.0 };
    let right = (width - x).clamp(8.0, (width - panel_width - 8.0).max(8.0));
    // The full-screen volume button is centred beside a two-line song title.
    let clearance = if body == "volume-body" { 60.0 } else { 36.0 };
    let (vertical, room) = if y > height * 0.6 {
        (
            format!("bottom:{:.0}px", (height - y + clearance).max(8.0)),
            y - clearance - 8.0,
        )
    } else {
        (format!("top:{:.0}px", y.max(8.0)), height - y - 8.0)
    };
    rsx! {
        MenuShade {}
        div { class: "popover-body native-popover {body}", style: "right:{right:.0}px;{vertical};max-height:{room.max(1.0):.0}px",
            {children}
        }
    }
}

#[derive(Clone, Copy)]
struct InPopover(Signal<Option<u64>>);

fn use_nested_list(id: u64, list: Option<Element>) {
    let NativeControls { mut nested, .. } = use_context();
    use_effect(use_reactive((&list,), move |(list,)| {
        if let Some(list) = list {
            nested.set(Some((id, list)));
        } else if nested.peek().as_ref().is_some_and(|(owner, _)| *owner == id) {
            nested.set(None);
        }
    }));
    use_drop(move || {
        if nested.peek().as_ref().is_some_and(|(owner, _)| *owner == id) {
            nested.set(None);
        }
    });
}

/// The option list of a dropdown, placed under (or above) its select like the WebView's
/// `select` list. Inside a popover it closes on its own and leaves the popover open.
#[component]
fn DropdownList(
    label: &'static str,
    anchor: shell::ElementRect,
    count: usize,
    /// The chosen option, scrolled into the middle of a long list.
    selected: Option<usize>,
    close: EventHandler<()>,
    children: Element,
) -> Element {
    const EDGE: f64 = 8.0;
    const GAP: f64 = 4.0;
    /// A `.dropdown-item` row and the gap under it (native.css).
    const ROW: f64 = 34.0;
    /// Long lists scroll instead of covering the window.
    const TALLEST: f64 = 360.0;
    let window = shell::use_window();
    let [width, height] = window.viewport();
    // Rows, less the last gap, inside 6 px of padding and a 1 px border per side.
    let wanted = count as f64 * ROW - 2.0 + 14.0;
    let below = height - (anchor.y + anchor.height) - GAP - EDGE;
    let above = anchor.y - GAP - EDGE;
    let (vertical, room) = if below >= wanted.min(240.0) || below >= above {
        (format!("top:{:.0}px;", anchor.y + anchor.height + GAP), below)
    } else {
        (format!("bottom:{:.0}px;", height - anchor.y + GAP), above)
    };
    let room = room.clamp(1.0, TALLEST);
    let list_width = anchor.width.max(120.0);
    let left = anchor.x.clamp(EDGE, (width - list_width - EDGE).max(EDGE));
    let id = use_hook(|| format!("dropdown-list-{}", next_control_id()));
    let scroll_id = id.clone();
    // Once, after the list is in the document.
    use_effect(move || {
        let offset = selected.map_or(0.0, |index| index as f64 * ROW + ROW / 2.0 - room / 2.0);
        if wanted > room && offset > 0.0 {
            window.scroll_by(&scroll_id, 0.0, offset.min(wanted - room));
        }
    });
    rsx! {
        div { class: "menu-shade",
            onmousedown: move |event| {
                event.stop_propagation();
                if event.trigger_button() == Some(MouseButton::Secondary) { close.call(()); }
            },
            onclick: move |event| { event.stop_propagation(); close.call(()); },
        }
        div { id, class: "context-menu dropdown-list", role: "listbox", "aria-label": label,
            style: "left:{left:.0}px;{vertical}min-width:{list_width:.0}px;max-height:{room:.0}px",
            onclick: move |event| { event.stop_propagation(); close.call(()); },
            {children}
        }
    }
}

#[derive(PartialEq, Clone)]
pub(super) struct DropdownOption {
    value: String,
    label: String,
    disabled: bool,
}

impl DropdownOption {
    pub(super) fn new(value: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
            disabled: false,
        }
    }

    pub(super) fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

#[component]
pub(super) fn Dropdown(
    label: &'static str,
    #[props(into)] value: String,
    options: Vec<DropdownOption>,
    change: EventHandler<String>,
    #[props(default)] disabled: bool,
    #[props(default)] confirm_selection: bool,
    #[props(default)] compact_label: Option<&'static str>,
) -> Element {
    {
        let ui = use_context::<Ui>();
        let scope = use_hook(MenuScope::new);
        let inline_menu = try_consume_context::<InPopover>().map(|popover| popover.0);
        let inline = inline_menu.is_some();
        let active = inline_menu.unwrap_or(ui.menu)() == Some(scope.id);
        // Absent only in headless tests, which render settings pages without a window.
        let window = use_hook(try_consume_context::<shell::Window>);
        let options_len = options.len();
        let mut preview = use_signal(|| None::<String>);
        let highlight = if active && confirm_selection { preview() } else { None };
        let chosen_index = options.iter().position(|item| item.value == value);
        let selected = chosen_index.map_or_else(|| "—".to_owned(), |index| options[index].label.clone());
        let keyboard_options = options.clone();
        let keyboard_value = highlight.unwrap_or(value);
        let highlighted = options.iter().position(|item| item.value == keyboard_value);
        // The list opens from the measured select, like a WebView `select`: inside a popover it is
        // a nested list that keeps the popover open, elsewhere it is the window's open menu.
        let menu = inline_menu.unwrap_or(ui.menu);
        let mut anchor = use_signal(|| None::<shell::ElementRect>);
        let toggle = move || {
            let mut menu = menu;
            if active {
                menu.set(None);
                return;
            }
            anchor.set(None);
            preview.set(None);
            menu.set(Some(scope.id));
            let window = window.clone();
            spawn(async move {
                if let Some(window) = window
                    && let Some(rect) = window.measure(scope.anchor_id()).await
                    && *menu.peek() == Some(scope.id)
                {
                    anchor.set(Some(rect));
                }
            });
        };
        let mut click_toggle = toggle.clone();
        let mut key_toggle = toggle;
        let close = move |_: ()| {
            let mut menu = menu;
            if *menu.peek() == Some(scope.id) {
                menu.set(None);
            }
        };
        let panel = rsx! {
            for item in options {
                {
                    let chosen = item.value == keyboard_value;
                    let keyboard_value = item.value.clone();
                    let mouse_value = item.value.clone();
                    rsx! {
                        button {
                            key: "{item.value}",
                            class: "dropdown-item", role: "option", "aria-selected": chosen.to_string(),
                            "data-selected": chosen.to_string(), disabled: item.disabled,
                            onclick: move |event| {
                                event.stop_propagation();
                                if !item.disabled {
                                    change.call(mouse_value.clone());
                                    close(());
                                }
                            },
                            onkeydown: move |event| if !item.disabled && activation_key(&event) {
                                change.call(keyboard_value.clone());
                                close(());
                            },
                            span { class: "dropdown-check", if chosen { Glyph { name: "check" } } }
                            span { class: "dropdown-label", "{item.label}" }
                        }
                    }
                }
            }
        };
        let list = anchor().filter(|_| active).map(|rect| {
            rsx! {
                DropdownList { key: "{highlighted:?}", label, anchor: rect, count: options_len, selected: highlighted, close, {panel} }
            }
        });
        if inline {
            use_nested_list(scope.id, list);
        } else {
            use_native_overlay(scope.id, list);
        }
        return rsx! {
            div { class: if inline { "inline-dropdown" } else { "native-dropdown" },
                button {
                    id: scope.anchor_id(), class: "native-select", "aria-label": label, title: label, disabled,
                    "aria-haspopup": "listbox", "aria-expanded": active.to_string(),
                    onmousedown: stop_window_drag,
                    onclick: move |event| {
                        event.stop_propagation();
                        if !disabled { click_toggle(); }
                    },
                    onkeydown: move |event| {
                        if disabled { return; }
                        if activation_key(&event) {
                            if event.is_auto_repeating() { return; }
                            if confirm_selection && active
                                && let Some(item) = highlighted.and_then(|i| keyboard_options.get(i))
                                && !item.disabled
                            {
                                change.call(item.value.clone());
                            }
                            key_toggle();
                            return;
                        }
                        // Like a Windows combo box: the arrows step through the options (the open
                        // list follows), Home and End jump to the ends.
                        if matches!(event.key(), Key::ArrowUp | Key::ArrowDown | Key::Home | Key::End) {
                            if confirm_selection && !active { return; }
                            let mut available = keyboard_options.iter().filter(|item| !item.disabled).collect::<Vec<_>>();
                            if matches!(event.key(), Key::ArrowUp | Key::End) { available.reverse(); }
                            let current = available.iter().position(|item| item.value == keyboard_value);
                            let item = match event.key() {
                                Key::Home | Key::End => available.first(),
                                _ => current.and_then(|index| available.get(index + 1)).or_else(|| available.first()),
                            };
                            if let Some(item) = item {
                                event.prevent_default();
                                event.stop_propagation();
                                if confirm_selection {
                                    preview.set(Some(item.value.clone()));
                                } else {
                                    change.call(item.value.clone());
                                }
                            }
                        }
                    },
                    span { class: "native-select-value", title: "{selected}", {compact_label.unwrap_or(&selected)} }
                    Glyph { name: "down" }
                }
            }
        };
    }
}

pub(super) fn activation_key(event: &KeyboardEvent) -> bool {
    let active =
        event.key() == Key::Enter || matches!(event.key(), Key::Character(key) if key == " ");
    if active {
        event.prevent_default();
        event.stop_propagation();
    }
    active
}

pub(super) fn pick_and_upload_playlist_artwork(ui: Ui, playlist_id: String) {
    let title = t("Выберите обложку плейлиста").to_owned();
    spawn(async move {
        let picked = crate::file_dialog::modal(move || crate::file_dialog::pick_image_file(&title))
            .await
            .ok()
            .flatten();
        let Some(path) = picked else {
            return;
        };
        let bytes = tokio::task::spawn_blocking(move || std::fs::read(&path))
            .await
            .ok()
            .and_then(Result::ok);
        match bytes {
            Some(bytes) => ui.update(|p| p.upload_playlist_artwork(playlist_id, bytes)),
            None => ui.update(|p| p.notice(crate::catalog::ApiError::ArtworkInvalid.message())),
        }
    });
}

#[component]
pub(super) fn CollectionMenu(item: Collection) -> Element {
    let ui = use_context::<Ui>();
    if let Some(station) = crate::radio::Station::from_collection(&item) {
        return rsx! { super::radio::StationMenu { station } };
    }
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let opens = if item.kind.ends_with("artists") {
        t("Открыть артиста")
    } else if item.kind.ends_with("playlists") {
        t("Открыть плейлист")
    } else if item.kind.ends_with("albums") {
        t("Открыть альбом")
    } else {
        t("Открыть подборку")
    };
    let playback = supports_collection_play(&item) && player.playable();
    let editable = item.kind == "library-playlists" && item.can_edit;
    let playlist = item.kind.ends_with("playlists");
    let current_playlist = playlist && player.view == View::Collection
        && player.collection.as_ref().is_some_and(|c| c.kind == item.kind && c.id == item.id);
    let edit = item.clone();
    let add_to = item.clone();
    let open = item.clone();
    let pin_item = item.clone();
    let art_playlist_id = item.id.clone();
    let pinned = player.is_pinned(&item.id);
    let can_pin = player.show_music_pins && matches!(
        item.kind.as_str(),
        "albums" | "library-albums" | "playlists" | "library-playlists" | "artists" | "library-artists"
    );
    let search = item.name.clone();
    let link = item.url.as_deref().and_then(crate::catalog::public_music_url);
    let target = FavoriteTarget::Collection(Box::new(item.clone()));
    let favorite = target.key().is_some().then(|| player.favorite_control(&target));
    let suggest_less = crate::catalog::supports_suggest_less(&target)
        .then(|| player.suggest_less_control(&target));
    let library = target.library_key().is_some().then(|| player.library_control(&target));
    let removing_playlist = playlist && library.is_some_and(|control| control.active);
    let fav_target = target.clone();
    let sl_target = target.clone();
    let library_action = library.map(|control| {
        let target = target.clone();
        rsx! {
            button { class: if removing_playlist { "playlist-delete" }, disabled: !control.enabled,
                title: control.tooltip,
                onclick: move |_| ui.update(|p| p.request_library_change(target.clone(), !control.active)),
                "{control.label}"
            }
        }
    });
    rsx! {
        if !current_playlist {
            button { onclick: move |_| ui.update(|p| p.open_collection(open.clone())), "{opens}" }
        }
        if editable {
            button { class: "playlist-edit", disabled: player.playlists.busy(),
                onclick: move |_| ui.update(|p| p.edit_playlist_info(&edit)), {t("Изменить…")} }
            button { class: "playlist-artwork-menu",
                disabled: player.playlists.busy() || player.artwork_uploading.is_some(),
                onclick: move |_| pick_and_upload_playlist_artwork(ui, art_playlist_id.clone()),
                {t("Загрузить обложку…")}
            }
            button { disabled: player.playlists.busy(),
                onclick: move |_| super::search::add_songs(ui, add_to.clone()), {t("Добавить песни")} }
            if current_playlist {
                button { class: "playlist-duplicates-menu", disabled: player.playlists.busy(),
                    onclick: move |_| ui.update(Player::find_playlist_duplicates), {t("Найти дубликаты")} }
            }
        }
        if can_pin {
            button { class: "pin-toggle-item", "data-active": pinned.to_string(),
                onclick: move |_| ui.update(|p| p.toggle_pin_collection(&pin_item)),
                {if pinned { t("Открепить") } else { t("Закрепить") }}
            }
        }
        if playback {
            if !current_playlist || editable { hr {} }
            CollectionPlaybackMenu { item }
        }
        if favorite.is_some() || suggest_less.is_some() || (library.is_some() && !removing_playlist) {
            hr {}
            if !removing_playlist { {library_action.clone()} }
            if let Some(favorite) = favorite {
                button { disabled: !favorite.enabled, title: favorite.tooltip,
                    onclick: move |_| ui.update(|p| p.toggle_favorite(fav_target.clone())),
                    "{favorite.label}"
                }
            }
            if let Some(suggest_less) = suggest_less {
                button {
                    class: "suggest-less-item",
                    "data-active": suggest_less.active.to_string(),
                    disabled: !suggest_less.enabled,
                    title: suggest_less.tooltip,
                    onclick: move |_| ui.update(|p| p.toggle_suggest_less(sl_target.clone())),
                    "{suggest_less.label}"
                }
            }
        }
        if player.has_catalog() {
            hr {}
            button { onclick: move |_| super::search::open(ui, &search), {t("Найти в Apple Music")} }
        }
        if let Some(url) = link {
            button { onclick: move |_| super::pages::copy_music_link(ui, url.clone()), {t("Скопировать ссылку")} }
        }
        if removing_playlist {
            hr {}
            {library_action}
        }
    }
}

/// The heart of an Apple Music favorite: shows the account's state and toggles it.
/// Disabled, with a tooltip saying why, while no Apple Music account is connected.
#[component]
pub(super) fn FavoriteButton(target: FavoriteTarget, #[props(default = "")] class: &'static str) -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let favorite = ui.player.peek().favorite_control(&target);
    let icon = if favorite.active { "star-filled" } else { "star" };
    rsx! {
        IconButton { class, icon, label: favorite.tooltip,
            active: favorite.active, disabled: !favorite.enabled, busy: favorite.busy,
            action: move |_| ui.update(|p| p.toggle_favorite(target.clone())),
        }
    }
}

/// Adds a song, album or playlist to the account's Apple Music library.
#[component]
pub(super) fn LibraryButton(target: FavoriteTarget, #[props(default = "")] class: &'static str) -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let library = ui.player.peek().library_control(&target);
    // A checkmark must never be a shortcut for deleting an entire playlist.
    if library.active && matches!(&target, FavoriteTarget::Collection(item) if item.kind.ends_with("playlists")) {
        return rsx! {};
    }
    let icon = if library.active { "check" } else { "plus" };
    rsx! {
        IconButton { class, icon, label: library.tooltip,
            active: library.active, disabled: !library.enabled, busy: library.busy,
            action: move |_| ui.update(|p| p.request_library_change(target.clone(), !library.active)),
        }
    }
}

#[component]
pub(super) fn CollectionPlaybackMenu(item: Collection) -> Element {
    let ui = use_context::<Ui>();
    let busy = ui.player.peek().playlists.busy();
    rsx! {
        for (action, label) in [
            (CollectionAction::Play, t("Воспроизвести")),
            (CollectionAction::Shuffle, t("Перемешать")),
            (CollectionAction::Next, t("Воспроизвести следующим")),
            (CollectionAction::Append, t("Добавить в очередь")),
            (CollectionAction::Playlist, t("Добавить в плейлист")),
            (CollectionAction::Download, t("Скачать для оффлайна")),
        ] {
            {
                let item = item.clone();
                rsx! {
                    button { key: "{label}", disabled: busy && matches!(action, CollectionAction::Playlist),
                        onclick: move |_| ui.update(|p| p.collection_action(item.clone(), action)), "{label}" }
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
        t("Развернуть меню")
    } else {
        t("Свернуть меню")
    };
    let mini_icon = if mini { "restore-player" } else { "mini" };
    let expansion_icon = if player.mini_expanded { "collapse" } else { "expand" };
    let mini_label = if mini {
        t("Восстановить плеер")
    } else {
        t("Мини-плеер")
    };
    let mini_window = window.clone();
    let expansion_window = window.clone();
    let title_drag = use_native_window_drag(ui, window.clone());
    let expansion_label = if player.mini_expanded {
        t("Компактный мини-плеер")
    } else {
        t("Расширить мини-плеер")
    };
    rsx! {
        header { class: "titlebar", onmousedown: title_drag,
            if mini && player.mini_expanded {
                Cover { art: player.radio.as_ref().map_or_else(|| player.settings.queue.current.as_ref().and_then(|track| crate::covers::artwork(&player.settings, track)), |station| station.art.clone()), pixels: 720, class: "mini-backdrop" }
            }
            if mini { NowPlaying {} }
            div { class: "transport-start",
                if !mini {
                    div { class: "title-nav",
                        button {
                            class: "icon-button sidebar-toggle", title: sidebar_label, "aria-label": sidebar_label,
                            onmousedown: stop_window_drag,
                            onclick: move |_| ui.settings(|s| s.collapsed = !s.collapsed),
                            onkeydown: move |event| {
                                let key = event.key();
                                if !event.modifiers().is_empty() || !matches!(key, Key::ArrowLeft | Key::ArrowRight) { return; }
                                event.prevent_default();
                                event.stop_propagation();
                                ui.settings(|s| {
                                    if key == Key::ArrowRight {
                                        if s.collapsed { s.collapsed = false; }
                                        else { s.sidebar_width = (s.sidebar_width + 16.0).min(340.0); }
                                    } else if s.sidebar_width <= 160.0 {
                                        s.collapsed = true;
                                    } else if !s.collapsed {
                                        s.sidebar_width = (s.sidebar_width - 16.0).max(160.0);
                                    }
                                });
                            },
                            Glyph { name: "sidebar" }
                        }
                        div { class: "history-buttons",
                            IconButton { icon: "back", label: t("Назад"), disabled: !player.can_go_back(), action: move |_| ui.update(Player::go_back) }
                            IconButton { icon: "forward", label: t("Вперёд"), disabled: !player.can_go_forward(), action: move |_| ui.update(Player::go_forward) }
                        }
                    }
                }
                PlayerControls {}
            }
            if !mini { NowPlaying {} }
            if !mini && super::themes::edge_progress(player.settings.palette) { NowProgress {} }
            div { class: "title-end",
              div { class: "player-tools",
                Volume {}
                if !mini {
                    IconButton { icon: "lyrics", label: t("Текст песни"), active: player.lyrics_open, action: move |_| ui.update(Player::toggle_lyrics) }
                    IconButton { icon: "lyrics-overlay", label: t("Текст поверх окон"), active: player.settings.lyrics_overlay.enabled, action: move |_| ui.update(Player::toggle_overlay) }
                    IconButton { icon: "queue-panel", label: t("Очередь"), active: player.queue_panel_open, action: move |_| ui.update(Player::toggle_queue_panel) }
                }
                IconButton {
                    icon: mini_icon, label: mini_label,
                    action: move |_| shell::later(mini_window.clone(), move |window| toggle_mini(ui, window))
                }
                if mini && player.settings.extensions.wave_mini {
                    IconButton { icon: expansion_icon, active: player.mini_expanded,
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
            if *maximized.peek() != value {
                maximized.set(value);
            }
        }
    });
    let minimize = window.clone();
    let maximize = window.clone();
    let (icon, label) = if maximized() {
        ("window-restore", t("Восстановить окно"))
    } else {
        ("window-maximize", t("Развернуть окно"))
    };
    rsx! {
        div { class: "window-actions",
            WindowDrag { class: "window-drag" }
            IconButton { class: "window-button", icon: "window-minimize", label: t("Свернуть окно"),
                action: move |_| shell::later(minimize.clone(), |window| window.minimize()) }
            if !mini {
                IconButton { class: "window-button", icon, label,
                    action: move |_| shell::later(maximize.clone(), |window| window.toggle_maximized()) }
            }
            IconButton { class: "window-button window-close", icon: "close", label: t("Закрыть окно"),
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
    let ui = use_context::<Ui>();
    let window = shell::use_window();
    {
        let drag = use_native_window_drag(ui, window);
        return rsx! { div { class, title: t("Перетащить окно"), onmousedown: drag } };
    }
}

fn use_native_window_drag(ui: Ui, window: shell::Window) -> impl FnMut(MouseEvent) + 'static {
    let mut previous = use_signal(|| None::<(std::time::Instant, f64, f64)>);
    move |event: MouseEvent| {
        if event.trigger_button() != Some(MouseButton::Primary) {
            return;
        }
        event.prevent_default();
        event.stop_propagation();
        let point = event.client_coordinates();
        let now = std::time::Instant::now();
        let double = previous.peek().is_some_and(|(time, x, y)| {
            now.duration_since(time).as_millis() <= 500
                && (x - point.x).abs() <= 5.0
                && (y - point.y).abs() <= 5.0
        });
        if double && !ui.player.peek().settings.mini {
            previous.set(None);
            shell::later(window.clone(), |window| window.toggle_maximized());
        } else {
            previous.set(Some((now, point.x, point.y)));
            window.drag();
        }
    }
}

pub(super) fn stop_window_drag(event: MouseEvent) {
    if event.trigger_button() == Some(MouseButton::Primary) {
        event.stop_propagation();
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
    let radio = player.radio.is_some();
    let current = player.settings.queue.current.is_some() && !radio;
    let next = (!radio && !player.settings.queue.upcoming.is_empty())
        || (current
            && (repeat == Repeat::All
                || player.settings.extensions.wave_mode != crate::model::WaveMode::Off));
    let buffering = player.state.status == Playback::Buffering;
    let (play_icon, play_label) = if buffering {
        ("pause", t("Буферизация. Нажмите для паузы"))
    } else if running {
        ("pause", t("Пауза"))
    } else {
        ("play", t("Воспроизвести"))
    };
    let repeat_icon = if repeat == Repeat::One {
        "repeat-one"
    } else {
        "repeat"
    };
    rsx! {
        div { class: "player-controls",
            IconButton { class: "secondary-transport", icon: "shuffle", label: t("Перемешать"), active: player.settings.shuffle, action: move |_| ui.update(Player::toggle_shuffle) }
            IconButton { icon: "previous", label: t("Предыдущий трек"), disabled: !available || !current, action: move |_| ui.transport(Player::previous) }
            IconButton { class: "play-button", icon: play_icon, label: play_label, busy: buffering, disabled: !available || (!current && !next && !radio), action: move |_| ui.transport(Player::toggle) }
            IconButton { icon: "next", label: t("Следующий трек"), disabled: !available || !next, action: move |_| ui.transport(|p| p.next(false)) }
            IconButton { class: "secondary-transport", icon: repeat_icon, label: t("Повтор"), active: repeat != Repeat::Off, action: move |_| ui.settings(|s| s.repeat = s.repeat.toggle()) }
        }
    }
}

#[component]
pub(super) fn Slider(
    value: f64,
    min: f64,
    max: f64,
    step: f64,
    label: &'static str,
    change: EventHandler<f64>,
    #[props(default)] commit: Option<EventHandler<f64>>,
    #[props(default)] disabled: bool,
    #[props(default = "")] class: &'static str,
    #[props(into)] value_text: Option<String>,
    #[props(default)] context_at: Option<EventHandler<(f64, f64, u64)>>,
    #[props(default)] markers: Option<crate::model::LoopMarkers>,
) -> Element {
    let percent = if max > min {
        ((value - min) / (max - min)).clamp(0.0, 1.0) * 100.0
    } else {
        0.0
    };
    {
        let slider_id = use_hook(next_control_id);
        let id = format!("native-slider-{slider_id}");
        let anchor = id.clone();
        let keyboard_anchor = id.clone();
        // Absent only in headless tests, which render settings pages without a window.
        let window = use_hook(try_consume_context::<shell::Window>);
        let keyboard_window = window.clone();
        let NativeControls { mut drag, .. } = use_context();
        use_drop(move || {
            if drag
                .peek()
                .as_ref()
                .is_some_and(|active| active.slider_id == slider_id)
            {
                drag.set(None);
            }
        });
        return rsx! {
            div { id, class: "native-slider {class}", role: "slider", tabindex: if disabled { "-1" } else { "0" },
                "data-disabled": disabled.to_string(), "aria-disabled": disabled.to_string(),
                "aria-label": label, "aria-valuemin": "{min}", "aria-valuemax": "{max}", "aria-valuenow": "{value}", "aria-valuetext": value_text,
                style: "--level:{percent:.4}%",
                onmousedown: move |event| {
                    if let Some(handler) = context_at
                        && event.trigger_button() == Some(MouseButton::Secondary)
                        && let Some(window) = window.clone()
                    {
                        event.stop_propagation();
                        event.prevent_default();
                        let point = event.client_coordinates();
                        let anchor = anchor.clone();
                        spawn(async move {
                            if let Some(rect) = window.measure(anchor).await && rect.width > 0.0 {
                                let at = slider_value(point.x, rect.x, rect.width, min, max, 1.0);
                                handler.call((point.x, point.y, at as u64));
                            }
                        });
                        return;
                    }
                    if disabled || max <= min || event.trigger_button() != Some(MouseButton::Primary) { return; }
                    event.stop_propagation();
                    let sequence = next_control_id();
                    drag.set(Some(SliderDrag {
                        slider_id, sequence, x: event.client_coordinates().x, released: false,
                        bounds: None, last: None, min, max, step, change, commit,
                    }));
                    let anchor = anchor.clone();
                    let window = window.clone();
                    spawn(async move {
                        let bounds = match window { Some(window) => window.measure(anchor).await, None => None }
                            .filter(|rect| rect.width > 0.0)
                            .map(|rect| (rect.x, rect.width));
                        if let Some(active) = drag.write().as_mut().filter(|active| active.sequence == sequence) {
                            active.bounds = bounds;
                        } else {
                            return;
                        }
                        if bounds.is_some() {
                            update_slider_drag(drag);
                        } else {
                            drag.set(None);
                        }
                    });
                },
                onkeydown: move |event| {
                    if disabled { return; }
                    if let Some(handler) = context_at
                        && (event.key() == Key::ContextMenu || event.key() == Key::F10 && event.modifiers().contains(Modifiers::SHIFT))
                        && let Some(window) = keyboard_window.clone()
                    {
                        event.prevent_default();
                        event.stop_propagation();
                        let anchor = keyboard_anchor.clone();
                        spawn(async move {
                            if let Some(rect) = window.measure(anchor).await {
                                handler.call((rect.x + rect.width * percent / 100.0, rect.y, value as u64));
                            }
                        });
                        return;
                    }
                    let target = match event.key() {
                        Key::ArrowLeft | Key::ArrowDown => value - step,
                        Key::ArrowRight | Key::ArrowUp => value + step,
                        Key::Home => min,
                        Key::End => max,
                        Key::PageDown => value - (max - min) / 10.0,
                        Key::PageUp => value + (max - min) / 10.0,
                        _ => return,
                    }.clamp(min, max);
                    event.prevent_default();
                    event.stop_propagation();
                    change.call(target);
                    if let Some(commit) = commit { commit.call(target); }
                },
                div { class: "native-slider-track",
                    div { class: "native-slider-fill" }
                }
                div { class: "native-slider-thumb" }
                if let Some(markers) = markers {
                    sections::Ticks { markers, duration: max as u64 }
                }
            }
        };
    }
}

struct SliderDrag {
    slider_id: u64,
    sequence: u64,
    x: f64,
    released: bool,
    bounds: Option<(f64, f64)>,
    last: Option<f64>,
    min: f64,
    max: f64,
    step: f64,
    change: EventHandler<f64>,
    commit: Option<EventHandler<f64>>,
}

fn update_slider_drag(mut drag: CopyValue<Option<SliderDrag>>) {
    let (value, change, commit) = {
        let mut state = drag.write();
        let Some(active) = state.as_mut() else { return };
        let Some((left, width)) = active.bounds else {
            return;
        };
        let value = slider_value(active.x, left, width, active.min, active.max, active.step);
        let change = (active.last != Some(value)).then_some(active.change);
        active.last = Some(value);
        let commit = active.released.then_some(active.commit).flatten();
        if active.released {
            *state = None;
        }
        (value, change, commit)
    };
    if let Some(change) = change {
        change.call(value);
    }
    if let Some(commit) = commit {
        commit.call(value);
    }
}

fn slider_value(x: f64, left: f64, width: f64, min: f64, max: f64, step: f64) -> f64 {
    let portion = ((x - left) / width).clamp(0.0, 1.0);
    if portion == 1.0 {
        return max;
    }
    let offset = portion * (max - min);
    let scaled = if step > 0.0 {
        (offset / step).round() * step
    } else {
        offset
    };
    (min + scaled).clamp(min, max)
}

pub(super) fn native_slider_move(event: MouseEvent) {
    if let Some(NativeControls { mut drag, .. }) = try_consume_context() {
        let active = drag.peek().as_ref().is_some_and(|active| !active.released);
        if !active {
            return;
        }
        if let Some(active) = drag.write().as_mut() {
            if event.held_buttons().contains(MouseButton::Primary) {
                active.x = event.client_coordinates().x;
            } else {
                active.released = true;
            }
        }
        update_slider_drag(drag);
    }
}

pub(super) fn native_slider_end(event: MouseEvent) {
    if event.trigger_button() == Some(MouseButton::Primary)
        && let Some(NativeControls { mut drag, .. }) = try_consume_context()
    {
        if let Some(active) = drag.write().as_mut() {
            // Blitz otherwise clicks whichever control is under the release point.
            event.prevent_default();
            active.x = event.client_coordinates().x;
            active.released = true;
        } else {
            return;
        }
        update_slider_drag(drag);
    }
}

#[component]
fn NowPlaying() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.playback.read();
    let player = ui.player.peek();
    let window = shell::use_window();
    if let Some(station) = player.radio.clone() {
        return rsx! { super::radio::StationNowPlaying { station } };
    }
    let mini = player.settings.mini;
    let track = player.settings.queue.current.clone();
    let title = track
        .as_ref()
        .map_or(t("Выберите трек"), |track| track.title.as_str());
    let artist = track.as_ref().map_or("", |track| track.artist.as_str());
    let album = track.as_ref().map_or("", |track| track.album.as_str());
    let catalog = player.has_catalog();
    // Dribbblish and Sleek draw the progress along the title bar instead (see Transport).
    let edge_progress = !mini && super::themes::edge_progress(player.settings.palette);
    let quality = player.state.format.as_ref().and_then(|format| {
        let quality = format.quality()?;
        Some(tf(
            "{} · {} бит · {} кГц",
            &[&quality, &format.bits, &format!("{:.1}", f64::from(format.sample_rate) / 1000.0)],
        ))
    });
    let art = track.as_ref().and_then(|track| crate::covers::artwork(&player.settings, track));
    let title_action = track
        .as_ref()
        .is_some_and(|track| track.in_catalog() && !album.is_empty())
        && catalog;
    let artist_action = track
        .clone()
        .filter(|_| catalog && !artist.trim().is_empty());
    let album_window = window.clone();
    let actions = track.clone().filter(|_| !mini);
    let has_actions = actions.is_some();
    rsx! {
        div { class: "now",
            Cover { art, pixels: 128, class: "now-art" }
            if let Some(track) = actions.clone() {
                FavoriteButton { class: "now-favorite", target: FavoriteTarget::Song(track) }
            }
            div { class: "now-meta",
                div { class: "now-heading", class: if has_actions { "has-actions" },
                    if title_action {
                        button { class: "now-title", title: "{title}", onmousedown: stop_window_drag, onclick: move |_| {
                            if mini { shell::later(album_window.clone(), move |window| toggle_mini(ui, window)); }
                            ui.update(Player::open_current_album);
                        }, "{title}" }
                    } else { strong { class: "now-title", "{title}" } }
                    if let Some(track) = actions {
                        ContextMenu { label: t("Действия с треком"), class: "now-menu",
                            if let Some(quality) = quality { div { class: "menu-note", "{quality}" } }
                            TrackMenu { track }
                            if player.markers_enabled() && player.duration() > 0 {
                                Submenu { label: "Loopy Loop",
                                    sections::Editor { generation: player.generation, at: player.position() }
                                }
                            }
                            SleepMenu {}
                        }
                    }
                    ReleaseDate { placement: Placement::SongName }
                }
                div { class: "now-subtitle",
                    if let Some(artist_track) = artist_action {
                        button { class: "artist-link", title: tf("Открыть артиста — {}", &[&artist]), onmousedown: stop_window_drag, onclick: move |_| {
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
                    ReleaseDate { placement: Placement::Artist }
                }
            }
            if !mini && track.is_some() {
                super::signal_path_ui::QualityBadge {}
            }
            // Blitz hit-testing clips children above the slider's 12px box. Keep the
            // interactive times inside the card, including palettes with an edge slider.
            if player.duration() > 0 {
                PlaybackTimes {
                    position: player.seek.map_or_else(|| player.position(), |value| value as u64),
                    duration: player.duration()
                }
            }
            if !edge_progress { NowProgress {} }
            ReleaseDate { placement: Placement::Pill }
        }
    }
}

/// The sleep timer: stop at the end of the song or after some minutes.
#[component]
fn SleepMenu() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.playback.read();
    let sleep = ui.player.peek().sleep;
    rsx! {
        Submenu { label: t("Таймер сна"),
            if let Some(sleep) = sleep { div { class: "menu-note", {sleep.describe()} } }
            button { onclick: move |_| ui.update(|p| p.set_sleep(Some(SleepTimer::AfterSong))), {t("В конце песни")} }
            for minutes in [15_u64, 30, 45, 60, 90] {
                button { key: "{minutes}",
                    onclick: move |_| ui.update(|p| p.set_sleep(Some(SleepTimer::At(std::time::Instant::now() + std::time::Duration::from_secs(minutes * 60))))),
                    {tf("Через {} мин", &[&minutes])}
                }
            }
            if sleep.is_some() {
                button { onclick: move |_| ui.update(|p| p.set_sleep(None)), {t("Выключить таймер")} }
            }
        }
    }
}

fn end_time(position: u64, duration: u64, remaining: bool) -> String {
    if remaining {
        format!("-{}", time_text(duration.saturating_sub(position)))
    } else {
        time_text(duration)
    }
}

#[test]
fn duration_switches_to_remaining_and_clamps_at_zero() {
    assert_eq!(end_time(61_000, 180_000, false), "3:00");
    assert_eq!(end_time(61_000, 180_000, true), "-1:59");
    assert_eq!(end_time(181_000, 180_000, true), "-0:00");
}

#[component]
pub(super) fn PlaybackTimes(position: u64, duration: u64) -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let remaining = ui.player.peek().settings.show_time_left;
    let label = if remaining { t("Показать длительность песни") } else { t("Показать оставшееся время") };
    rsx! {
        div { class: "now-times",
            time { "aria-hidden": "true", "{time_text(position)}" }
            button { class: "now-end", title: label, "aria-label": label,
                onclick: move |_| ui.settings(|s| s.show_time_left = !s.show_time_left),
                "{end_time(position, duration, remaining)}"
            }
        }
    }
}

/// The playback position slider. `--progress` and `.progress-tooltip` carry Dribbblish's
/// "elapsed / duration" tooltip (theme.js), which themes.css shows and places.
#[component]
pub(super) fn NowProgress(#[props(default)] stage: bool) -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.playback.read();
    let player = ui.player.peek();
    let available = player.playable();
    let duration = player.duration();
    let scope = use_menu_scope();
    let mut selected = use_signal(|| (0u64, 0u64));
    let generation = player.generation;
    let enabled = duration > 0 && player.markers_enabled() && !player.settings.mini
        && player.settings.queue.current.as_ref().is_some_and(crate::model::Track::playable);
    let panel = (enabled && (ui.menu)() == Some(scope.id) && selected().0 == generation).then(|| {
        rsx! { MenuLayer { label: "Loopy Loop", origin: scope.origin, anchored: false,
            sections::Editor { generation, at: selected().1 }
        } }
    });
    use_native_overlay(scope.id, panel);
    let open = use_callback(move |(x, y, at)| {
        let current = ui.player.peek();
        if current.generation == generation && current.duration() == duration && current.markers_enabled() {
            selected.set((generation, at));
            scope.open_at(ui, x, y, false);
        }
    });
    let position = player
        .seek
        .map_or_else(|| player.position(), |value| value as u64);
    if duration == 0 {
        return rsx! {};
    }
    let progress = (position as f64 / duration as f64).clamp(0.0, 1.0) * 100.0;
    rsx! {
        div { class: "now-progress", style: "--progress:{progress:.4}%",
            if stage { PlaybackTimes { position, duration } }
            Slider {
                min: 0.0, max: duration as f64, step: 100.0, value: position as f64,
                context_at: enabled.then_some(open),
                markers: player.current_markers().cloned().or_else(|| {
                    (enabled && player.skip_from.is_some()).then(Default::default)
                }),
                disabled: !available || !matches!(player.state.status, Playback::Playing | Playback::Paused),
                label: t("Позиция воспроизведения"),
                value_text: tf("{} из {}", &[&time_text(position), &time_text(duration)]),
                change: move |position| {
                    let mut state = ui.player;
                    state.write().seek = Some(position);
                    ui.changed(false);
                },
                commit: move |position| ui.transport(|player| {
                    player.seek = None;
                    player.seek_to(position as u64);
                }),
            }
            span { class: "progress-tooltip", "aria-hidden": "true", "{time_text(position)} / {time_text(duration)}" }
        }
    }
}

// Month-based age adapted from Beautiful Release Date (MIT).
#[component]
pub(super) fn Volume() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.playback.read();
    let player = ui.player.peek();
    let volume = player.effective_volume();
    let icon = if volume == 0.0 { "mute" } else { "volume" };
    let mute_label = if player.muted {
        t("Включить звук")
    } else {
        t("Выключить звук")
    };
    rsx! {
        Popover { icon, label: t("Громкость"), class: "volume", body: "volume-body",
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
                Slider {
                    min: 0.0, max: 100.0, step: 1.0, value: f64::from(volume), label: t("Уровень громкости"),
                    change: move |volume| {
                        let mut state = ui.player;
                        state.write().set_volume(volume as f32);
                        ui.changed(false);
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
    library: Option<(super::pages::LibraryOrder, usize)>,
    playlist_index: Option<usize>,
) -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    // Bind Q to this window and this open menu only. An older overlay can
    // unmount after another track's menu has already taken its place.
    let owner = use_hook(next_control_id);
    let mut state = ui.player;
    if let Some(id) = *ui.menu.peek() {
        state.write().menu_song = Some((id, owner, track.clone()));
    }
    use_drop(move || {
        if state.peek().menu_song.as_ref().is_some_and(|(_, source, _)| *source == owner) {
            state.write().menu_song = None;
        }
    });
    let player = ui.player.peek();
    let playable = track.playable();
    let in_catalog = track.in_catalog();
    let catalog = player.has_catalog();
    let available = playable && player.playable();
    let song_target = FavoriteTarget::Song(track.clone());
    let favorite = player.favorite_control(&song_target);
    let suggest_less = player.suggest_less_control(&song_target);
    let in_library = player.library_control(&song_target);
    let downloaded = player.is_downloaded(&track.id);
    let downloading = player.is_downloading(&track.id);
    let download_label = if downloaded {
        t("Удалить из загруженных")
    } else if player.offline_pending.contains(&track.id) {
        t("Загружается…")
    } else if downloading {
        t("В очереди на скачивание")
    } else {
        t("Скачать для оффлайна")
    };
    let play = queue_index.map_or(TrackAction::Play, TrackAction::Jump);
    let mut options = vec![
        (play, t("Воспроизвести"), available),
        (TrackAction::Next, t("Воспроизвести следующим"), available),
        (TrackAction::Queue, t("Добавить в очередь"), available),
        (TrackAction::Playlist, t("Добавить в плейлист"), in_catalog && catalog && !player.playlists.moving()),
    ];
    let library_option = (TrackAction::Library, in_library.label, in_library.enabled);
    if !in_library.active {
        options.push(library_option);
    }
    options.push((TrackAction::Download, download_label, available && !downloading));
    if player.show_music_pins {
        let pin_label = if player.is_pinned(&track.id) { t("Открепить") } else { t("Закрепить") };
        options.push((TrackAction::Pin, pin_label, !track.id.is_empty()));
    }
    options.extend([
        (TrackAction::Favorite, favorite.label, favorite.enabled),
        (TrackAction::SuggestLess, suggest_less.label, suggest_less.enabled),
        (TrackAction::EditInfo, t("Сведения о песне…"), !track.id.is_empty()),
    ]);
    if catalog {
        if !track.artist.trim().is_empty() {
            options.push((TrackAction::Artist, t("Перейти к артисту"), true));
        }
        if in_catalog && !track.album.is_empty() {
            options.push((TrackAction::Album, t("Перейти к альбому"), true));
        }
    }
    if let Some(index) = queue_index {
        for (up,label) in [(true,t("Переместить выше")),(false,t("Переместить ниже"))] {
            let neighbor=if up {index.checked_sub(1)} else {index.checked_add(1)};
            if neighbor.and_then(|i|player.settings.queue.upcoming.get(i))
                .is_some_and(|t|t.queued_by_user==track.queued_by_user) && player.can_edit_queue() {
                options.push((TrackAction::Shift(index,up),label,true));
            }
        }
        options.push((TrackAction::Remove(index), t("Убрать из очереди"), true));
    }
    if in_library.active {
        options.push(library_option);
    }
    rsx! {
        for (action, label, enabled) in options {
            {
                let track = track.clone();
                let library = library.clone();
                rsx! {
                    div { key: "{label}", class: "menu-row",
                        if matches!(action, TrackAction::Playlist | TrackAction::Favorite | TrackAction::EditInfo | TrackAction::Remove(_))
                            || (matches!(action, TrackAction::Library) && in_library.active && queue_index.is_none()) {
                            hr { class: "track-divider" }
                        }
                        button { disabled: !enabled,
                            "data-active": matches!(action, TrackAction::SuggestLess).then(|| suggest_less.active.to_string()),
                            title: match action {
                                TrackAction::Favorite => Some(favorite.tooltip),
                                TrackAction::SuggestLess => Some(suggest_less.tooltip),
                                TrackAction::Library => Some(in_library.tooltip),
                                _ => None,
                            },
                            onclick: {
                                let window = shell::window();
                                move |_| {
                                    if matches!(action, TrackAction::Play) && let Some((tracks, index)) = &library {
                                        ui.transport(|p| p.play_library_from(tracks.iter(), *index));
                                        return;
                                    }
                                    if matches!(action, TrackAction::Artist | TrackAction::Album | TrackAction::Playlist) && ui.player.peek().settings.mini {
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
        if let Some(url) = track.url.as_deref().and_then(crate::catalog::public_music_url) {
            button { onclick: move |_| super::pages::copy_music_link(ui, url.clone()), {t("Скопировать ссылку")} }
        }
        if let Some(index) = playlist_index {
            hr { class: "track-divider" }
            button { disabled: index == 0 || player.playlists.moving(),
                onclick: move |_| ui.update(|p| p.move_playlist_song(index, index.saturating_sub(1))), {t("Переместить выше")} }
            button { disabled: library.as_ref().is_none_or(|(tracks, _)| index + 1 >= tracks.len()) || player.playlists.moving(),
                onclick: move |_| ui.update(|p| p.move_playlist_song(index, index + 1)), {t("Переместить ниже")} }
            button { class: "playlist-remove", disabled: player.playlists.moving(), onclick: move |_| ui.update(|p| p.remove_playlist_song(index)),
                {t("Удалить из плейлиста")} }
        }
        super::plugins::ui::TrackMenuItems { track: track.clone() }
    }
}

fn toggle_mini(ui: Ui, window: &shell::Window) {
    let enable = !ui.player.peek().settings.mini;
    if enable {
        super::save_window(ui, window);
    }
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

/// A letter shortcut names its physical key on layouts without Latin letters.
pub(super) fn native_shortcut(ui: Ui, key: Key, modifiers: Modifiers) -> bool {
    run_shortcut(ui, key, modifiers)
}

fn run_shortcut(ui: Ui, key: Key, modifiers: Modifiers) -> bool {
    if let Some(action) = ui.player.peek().hotkey_capture {
        capture_hotkey(ui, action, &key, modifiers);
        return true;
    }
    if key == Key::Escape && ui.rail.peek().is_some() {
        let mut rail = ui.rail;
        rail.set(None);
        return true;
    }
    let open_menu = *ui.menu.peek();
    if modifiers.is_empty() && matches!(&key, Key::Character(key) if key.eq_ignore_ascii_case("q"))
        && let Some(id) = open_menu
    {
        let song = ui.player.peek().menu_song.as_ref()
            .filter(|(menu, _, track)| *menu == id && track.playable()).map(|(_, _, track)| track.clone());
        if let Some(track) = song && ui.player.peek().playable() {
            close_menu(ui);
            ui.update(|p| p.track_action(&track, TrackAction::Queue));
            return true;
        }
    }
    if key == Key::Escape && ui.menu.peek().is_some() {
        close_menu(ui);
        return true;
    }
    // The native shell consumes Escape outside text fields before it reaches the DOM.
    if key == Key::Escape {
        if ui.player.peek().login.visible {
            ui.update(super::preferences::cancel_login);
            return true;
        }
        if super::marketplace::dismiss() || super::release_date::dismiss() {
            return true;
        }
        if ui.player.peek().ttml_manager.is_some() {
            ui.update(|p| p.ttml_manager = None);
            return true;
        }
        if ui.player.peek().artist_info {
            ui.update(|p| p.artist_info = false);
            return true;
        }
        if ui.player.peek().confirmation.is_some() {
            ui.update(|p| p.confirmation = None);
            return true;
        }
        if ui.player.peek().playlists.open() {
            ui.update(|p| p.playlists.dismiss());
            return true;
        }
        if ui.player.peek().song_info_draft.is_some() {
            ui.update(|p| {
                if p.song_info_draft.as_ref().is_some_and(|d| !d.saving) {
                    p.song_info_draft = None;
                }
            });
            return true;
        }
        if ui.player.peek().lyrics_options {
            ui.update(|p| p.lyrics_options = false);
            return true;
        }
        if ui.player.peek().zoomed_cover.is_some() {
            ui.update(|p| p.zoomed_cover = None);
            return true;
        }
    }
    if ui.player.peek().playlists.open() { return true; }
    if key == Key::Escape && search::is_open(ui) {
        search::close(ui);
        return true;
    }
    let hotkey = hotkeys::of(&key, modifiers);
    let bound = hotkey.as_ref().and_then(|hotkey| hotkeys::action_for(&ui.player.peek().settings, hotkey));
    let search_alias = modifiers == Modifiers::CONTROL && matches!(&key, Key::Character(key) if key == "f");
    if let Some(action) = bound.or(search_alias.then_some(hotkeys::Action::Search)) {
        run_hotkey(ui, action);
        return true;
    }
    let action: fn(&mut Player) = match &key {
        Key::BrowserBack => Player::go_back,
        Key::BrowserForward => Player::go_forward,
        Key::MediaPlayPause => Player::toggle,
        Key::MediaPlay => |p| {
            if !p.playback_running() {
                p.toggle();
            }
        },
        Key::MediaPause => |p| {
            if p.playback_running() {
                p.toggle();
            }
        },
        Key::MediaTrackPrevious => Player::previous,
        Key::MediaTrackNext => |p| p.next(false),
        Key::MediaStop => Player::stop,
        Key::Escape if modifiers.is_empty() && ui.player.peek().lyrics_stage => |p| p.lyrics_stage = false,
        _ => return false,
    };
    ui.update(action);
    true
}

/// Does what a hotkey is for.
fn run_hotkey(ui: Ui, action: hotkeys::Action) {
    use hotkeys::Action;
    let player: fn(&mut Player) = match action {
        Action::MiniPlayer => {
            shell::later(shell::window(), move |window| toggle_mini(ui, window));
            return;
        }
        Action::Fullscreen => {
            shell::later(shell::window(), |window| window.toggle_fullscreen());
            return;
        }
        Action::Search => {
            if search::is_open(ui) {
                search::close(ui);
            } else {
                if ui.player.peek().settings.mini {
                    shell::later(shell::window(), move |window| toggle_mini(ui, window));
                }
                search::open(ui, "");
            }
            return;
        }
        Action::PlayPause => Player::toggle,
        Action::Previous => Player::previous,
        Action::Next => |p| p.next(false),
        Action::VolumeUp => |p| p.set_volume((p.effective_volume() + 5.0).min(100.0)),
        Action::VolumeDown => |p| p.set_volume((p.effective_volume() - 5.0).max(0.0)),
        Action::Stop => Player::stop,
        Action::Back => Player::go_back,
        Action::Forward => Player::go_forward,
        Action::Settings => |p| p.navigate(View::Settings),
        Action::CurrentAlbum => Player::open_current_album,
        Action::QuickSearch => {
            if super::lyrics_overlay::accept_in_app_hotkey(action) {
                super::lyrics_overlay::toggle_search();
            }
            return;
        }
        Action::LyricsOverlay => {
            if super::lyrics_overlay::accept_in_app_hotkey(action) {
                ui.update(Player::toggle_overlay);
            }
            return;
        }
        Action::LyricsOverlayLock => {
            if super::lyrics_overlay::accept_in_app_hotkey(action) {
                ui.update(Player::toggle_overlay_lock);
            }
            return;
        }
    };
    ui.update(player);
}

/// Waits for the settings' new hotkey: Escape gives up, a refused one says why and keeps waiting.
fn capture_hotkey(ui: Ui, action: hotkeys::Action, key: &Key, modifiers: Modifiers) {
    if *key == Key::Escape && modifiers.is_empty() {
        stop_hotkey_capture(ui);
        return;
    }
    let Some(hotkey) = hotkeys::of(key, modifiers) else { return };
    match hotkeys::check(&ui.player.peek().settings, action, &hotkey) {
        Ok(()) => {
            ui.settings(|s| hotkeys::set(s, action, Some(hotkey)));
            stop_hotkey_capture(ui);
        }
        Err(refusal) => ui.update(|p| p.notice(refusal.message())),
    }
}

pub(super) fn start_hotkey_capture(ui: Ui, action: hotkeys::Action) {
    shell::capture_keys(true);
    ui.update(|p| p.hotkey_capture = Some(action));
}

pub(super) fn stop_hotkey_capture(ui: Ui) {
    shell::capture_keys(false);
    ui.update(|p| p.hotkey_capture = None);
}

#[cfg(test)]
mod tests {
    use super::slider_value;

    #[test]
    fn slider_geometry_clamps_and_preserves_a_partial_final_step() {
        assert_eq!(slider_value(8.0, 10.0, 80.0, 0.0, 230.0, 100.0), 0.0);
        assert_eq!(slider_value(55.0, 10.0, 80.0, 0.0, 230.0, 100.0), 100.0);
        assert_eq!(slider_value(90.0, 10.0, 80.0, 0.0, 230.0, 100.0), 230.0);
        assert_eq!(slider_value(96.0, 10.0, 80.0, 0.0, 230.0, 100.0), 230.0);
    }

    #[test]
    fn slider_geometry_steps_relative_to_negative_minimum() {
        assert_eq!(slider_value(60.0, 10.0, 100.0, -5000.0, 5000.0, 100.0), 0.0);
        assert_eq!(slider_value(37.0, 10.0, 100.0, 16.0, 36.0, 1.0), 21.0);
    }
}
