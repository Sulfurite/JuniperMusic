//! The catalogue lists extensions and themes. The detail dialog keeps the full preview,
//! tags, date, permission review and settings for the selected package.

use super::{
    Ui,
    controls::{Dropdown, DropdownOption, Glyph, IconButton, Placeholder},
    player::Player,
    plugins::{Plugin, features, manifest::Feature},
    preferences::SpicyOptions,
};
use crate::{
    artist_data::{self, Provider},
    i18n::{t, tf},
    model::{ArtistListenersSource, ArtistProviders, WaveMode},
};
use dioxus::prelude::*;

/// Something in the catalogue: a package, bundled with Juniper or installed by the user.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Item(pub &'static Plugin);

/// What a card says about an item.
struct Info {
    key: &'static str,
    name: &'static str,
    author: &'static str,
    description: &'static str,
    tags: &'static [String],
    /// When the package last changed: year, month, day.
    updated: (u16, u8, u8),
    source: Option<&'static str>,
}

impl Item {
    fn info(self) -> Info {
        let manifest = &self.0.manifest;
        Info {
            key: &manifest.id,
            name: manifest.display_name(),
            author: &manifest.author,
            description: manifest.display_description(),
            tags: manifest.display_tags(),
            updated: self.updated(),
            source: manifest.homepage.as_deref(),
        }
    }

    fn updated(self) -> (u16, u8, u8) {
        self.0.manifest.updated.as_deref().and_then(super::plugins::manifest::parse_date).unwrap_or((2000, 1, 1))
    }

    fn is_theme(self) -> bool {
        self.0.is_theme()
    }

    fn third_party(self) -> bool {
        !self.0.bundled
    }

    /// Every item in the catalogue: the bundled packages, then the installed ones.
    pub(super) fn catalogue(player: &Player) -> impl Iterator<Item = Self> + '_ {
        player.plugins.packages().iter().map(|plugin| Self(plugin))
    }

    /// The id of the active theme, the original one standing for none.
    fn active_theme(player: &Player) -> &str {
        player.settings.extensions.plugin_theme.as_deref().unwrap_or("theme-default")
    }

    pub(super) fn installed(self, player: &Player) -> bool {
        let id = self.0.manifest.id.as_str();
        if self.is_theme() {
            Self::active_theme(player) == id
        } else {
            player.settings.extensions.plugins.get(id).is_some_and(|state| state.enabled)
        }
    }

    /// Turns the item on or off. Removing a theme brings back the original one; packages whose
    /// services replace each other (the lyrics styles) turn each other off.
    pub(super) fn set(self, player: &mut Player, on: bool) {
        let plugin = self.0;
        if self.is_theme() {
            if on {
                player.settings.extensions.plugin_theme = Some(plugin.manifest.id.clone());
            } else if self.installed(player) {
                player.settings.extensions.plugin_theme = None;
            }
        } else {
            features::set_enabled(player, plugin, on);
            if !on && player.view == super::player::View::Plugin(plugin) {
                player.navigate(super::player::View::ForYou);
            }
        }
        super::plugins::Host::sync(player);
        player.changed();
    }

    /// The original theme is always there to come back to.
    fn removable(self) -> bool {
        self.0.manifest.id != features::theme_id(crate::model::Palette::Default)
    }

    fn row(self, info: &Info) -> (&'static str, &'static str) {
        if self.third_party() || self.is_theme() {
            ("", info.description)
        } else {
            extension_row(info.key, info.description)
        }
    }

    fn matches(self, filter: &str) -> bool {
        if filter.is_empty() {
            return true;
        }
        // The text of every language, so a search in either one finds the item.
        let info = self.info();
        let manifest = &self.0.manifest;
        [info.name, info.author, info.description, self.row(&info).1, &manifest.name, &manifest.description]
            .into_iter()
            .chain(info.tags.iter().map(String::as_str))
            .chain(manifest.tags.iter().map(String::as_str))
            .chain(manifest.translations.values().flat_map(|text| {
                text.name.iter().chain(&text.description).chain(text.tags.iter().flatten()).map(String::as_str)
            }))
            .chain(self.third_party().then_some(t("сторонний")))
            .chain(self.third_party().then_some("сторонний"))
            .any(|text| text.to_lowercase().contains(filter))
    }
}

/// The address the bundled preview of an item is served at (`resources::route`, and
/// `media::respond` in the WebView).
fn preview_url(key: &str) -> String {
    let base = if cfg!(windows) {
        "http://juniper-media.localhost"
    } else {
        "juniper-media://localhost"
    };
    format!("{base}/preview?name={key}")
}

/// The PNG preview of the item with this key: bundled with the app, or shipped by an installed
/// package.
pub(super) fn preview(key: &str) -> Option<&'static [u8]> {
    bundled_preview(key).or_else(|| super::plugins::preview(key))
}

macro_rules! previews {
    ($($key:literal),* $(,)?) => {
        /// The PNG preview of the built-in item with this key, written by the
        /// `marketplace_previews` generator in `stress.rs`.
        fn bundled_preview(key: &str) -> Option<&'static [u8]> {
            match key {
                $($key => Some(include_bytes!(concat!("../../assets/previews/", $key, ".png")).as_slice()),)*
                _ => None,
            }
        }

        #[cfg(test)]
        pub(super) const PREVIEW_KEYS: &[&str] = &[$($key),*];
    };
}

previews!(
    "beautiful-lyrics",
    "spicy-lyrics",
    "release-date",
    "cosmic-sky",
    "cosmic-motion",
    "liquid-glass",
    "wave-player",
    "smart-wave",
    "queue-time",
    "loopy-loop",
    "lyric-stage",
    "artist-data",
    "listen-together",
    "theme-default",
    "theme-nord-dark",
    "theme-catppuccin-mocha",
    "theme-sleek-cherry",
    "theme-sleek-deep",
    "theme-sharkblue",
    "lastfm",
    "listenbrainz",
);

fn date_text((year, month, day): (u16, u8, u8)) -> String {
    crate::i18n::short_date(day, month, i32::from(year))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Tab {
    Extensions,
    Themes,
    Installed,
}

impl Tab {
    const ALL: [Self; 3] = [Self::Extensions, Self::Themes, Self::Installed];

    fn label(self) -> &'static str {
        match self {
            Self::Extensions => t("Расширения"),
            Self::Themes => t("Темы"),
            Self::Installed => t("Активные"),
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Extensions => "extensions",
            Self::Themes => "themes",
            Self::Installed => "installed",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Sort {
    Updated,
    Name,
    Installed,
}

impl Sort {
    const ALL: [Self; 3] = [Self::Updated, Self::Name, Self::Installed];

    fn key(self) -> &'static str {
        match self {
            Self::Updated => "updated",
            Self::Name => "name",
            Self::Installed => "installed",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Updated => t("По дате обновления"),
            Self::Name => t("По названию"),
            Self::Installed => t("Сначала активные"),
        }
    }
}

/// The items a tab shows for the search, in the chosen order.
pub(super) fn listed(player: &Player, tab: Tab, sort: Sort, filter: &str) -> Vec<Item> {
    let mut items = Item::catalogue(player)
        .filter(|item| match tab {
            Tab::Extensions => !item.is_theme(),
            Tab::Themes => item.is_theme(),
            Tab::Installed => item.installed(player),
        })
        .filter(|item| item.matches(filter))
        .collect::<Vec<_>>();
    // Cache one key per package. Comparing two rows must not rebuild their entire metadata.
    let name = |item: &Item| item.0.manifest.display_name().to_lowercase();
    match sort {
        Sort::Name => items.sort_by_cached_key(name),
        Sort::Updated => items.sort_by_cached_key(|item| (std::cmp::Reverse(item.updated()), name(item))),
        Sort::Installed => items.sort_by_cached_key(|item| (!item.installed(player), name(item))),
    }
    items
}

/// The catalogue's open tab, kept while the settings are closed; Settings → Appearance opens
/// the themes from here.
pub(super) static TAB: GlobalSignal<Tab> = Signal::global(|| Tab::Extensions);

/// The item whose settings are open, shown by [`Detail`] at the root of the window.
static OPEN: GlobalSignal<Option<Item>> = Signal::global(|| None);

pub(super) fn dismiss() -> bool {
    if OPEN.peek().is_none() {
        return false;
    }
    *OPEN.write() = None;
    true
}

#[component]
pub(super) fn Marketplace() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let mut sort = use_signal(|| Sort::Updated);
    let mut search = use_signal(String::new);
    let filter = search().trim().to_lowercase();
    let player = ui.player.peek();
    let tab = TAB();
    let items = listed(&player, tab, sort(), &filter)
        .into_iter()
        .map(|item| (item, item.installed(&player)))
        .collect::<Vec<_>>();
    drop(player);
    let heading = match tab {
        Tab::Extensions => t("Все расширения"),
        Tab::Themes => t("Все темы"),
        Tab::Installed => t("Сейчас включены"),
    };
    let placeholder = match tab {
        Tab::Themes => t("Искать темы…"),
        Tab::Installed => t("Искать среди активных…"),
        Tab::Extensions => t("Искать расширения…"),
    };
    rsx! {
        div { class: "market",
            div { class: "market-tabs", role: "tablist", "aria-label": t("Каталог"),
                for item in Tab::ALL {
                    button { key: "{item.key()}", class: "market-tab", role: "tab", "data-tab": item.key(),
                        "aria-selected": (tab == item).to_string(),
                        onclick: move |_| *TAB.write() = item,
                        "{item.label()}"
                    }
                }
            }
            div { class: "market-toolbar",
                div { class: "market-sort",
                    span { class: "market-sort-label", {t("Сортировать:")} }
                    Dropdown { label: t("Сортировка"),
                        value: sort().key(),
                        change: move |value: String| {
                            if let Some(item) = Sort::ALL.into_iter().find(|item| item.key() == value) {
                                sort.set(item);
                            }
                        },
                        options: Sort::ALL.into_iter().map(|item| DropdownOption::new(item.key(), item.label())).collect::<Vec<_>>(),
                    }
                }
                label { class: "search-field market-search",
                    Glyph { name: "search" }
                    Placeholder { text: placeholder, shown: search.read().is_empty() }
                    input { r#type: "search", placeholder, "aria-label": placeholder,
                        value: "{search}", oninput: move |event| search.set(event.value()),
                        onkeydown: move |event| {
                            event.stop_propagation();
                            if event.key() == Key::Escape && !search.read().is_empty() {
                                event.prevent_default();
                                search.set(String::new());
                            }
                        },
                    }
                }
            }
            div { class: "market-summary",
                h3 { class: "market-heading", "{heading}", span { class: "market-count", "{items.len()}" } }
                super::plugins::ui::Installed {}
            }
            if items.is_empty() {
                p { class: "market-empty",
                    if filter.is_empty() { {t("Здесь пока ничего нет.")} } else { {t("Ничего не нашлось. Попробуйте другое слово.")} }
                }
            } else {
                div { class: "market-grid",
                    for (item, installed) in items {
                        Card { key: "{item.0.manifest.id}", item, installed }
                    }
                }
            }
        }
    }
}

/// Packages already exist on disk. Disabling one never deletes its data.
#[component]
fn InstallState(item: Item, installed: bool, #[props(default)] detail: bool) -> Element {
    let ui = use_context::<Ui>();
    let name = item.0.manifest.display_name();
    let review = !detail && (item.third_party() || item.0.wasm.is_some()) && !item.0.manifest.permissions.is_empty();
    let set = move |event: MouseEvent, on: bool| {
        event.stop_propagation();
        ui.update(|player| item.set(player, on));
    };
    rsx! {
        if installed {
            span { class: "market-installed", {t("✓ Включено")} }
            if item.removable() {
                button { class: "button market-remove", "aria-label": tf("Отключить: {}", &[&name]),
                    onclick: move |event| set(event, false), {t("Отключить")}
                }
            }
        } else if review {
            button { class: "button primary market-install", "aria-label": tf("{}: подробнее", &[&name]),
                onclick: move |_| *OPEN.write() = Some(item), {t("Подробнее")}
            }
        } else {
            button { class: "button primary market-install", "aria-label": if item.is_theme() { tf("Применить: {}", &[&name]) } else { tf("Включить: {}", &[&name]) },
                onclick: move |event| set(event, true),
                if item.is_theme() { {t("Применить")} } else { {t("Включить")} }
            }
        }
    }
}

/// Look up bundled symbols by manifest ID, independent of language and display name.
/// Themes and user packages keep their own preview artwork.
fn extension_row(key: &str, description: &'static str) -> (&'static str, &'static str) {
    match key {
        "loopy-loop" => ("M17 2l3 3-3 3M20 5H8a5 5 0 0 0-5 5v1m4 11-3-3 3-3m-3 3h12a5 5 0 0 0 5-5v-1", t("Повторяйте фрагмент трека или пропускайте выбранные участки.")),
        "listen-together" => ("M3 16v-5a9 9 0 0 1 18 0v5M3 13a3 3 0 0 1 3-3h1v9H6a3 3 0 0 1-3-3zm18 0a3 3 0 0 0-3-3h-1v9h1a3 3 0 0 0 3-3zM11 12v3m2-4v5", t("Слушайте музыку синхронно с друзьями в комнате по коду.")),
        "release-date" => ("M4 5h16a1 1 0 0 1 1 1v13a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V6a1 1 0 0 1 1-1zM8 3v4m8-4v4M3 10h18M7 14h2m4 0h4m-10 3h2", t("Показывает дату релиза, тип альбома и лейбл рядом с треком.")),
        "lastfm" => ("M2 14a5 5 0 1 1 9.6-2l1.2 3.2a5 5 0 0 0 4.7 3.3c5.4 0 6.2-5 1-6.1l-1.6-.4c-4-.9-3.1-5.8.8-5.8 1.8 0 2.8 1 3.4 2.2M2 14a5 5 0 0 0 7.8 3.3", t("Сохраняет историю прослушиваний в вашем профиле Last.fm.")),
        "listenbrainz" => ("M3 10v4m3-8v12m3-10v8m3-13v18m3-14v10m3-8v6m3-4v2", t("Отправляет в ListenBrainz текущий трек и историю прослушиваний.")),
        "liquid-glass" => ("M3 10l9-5 9 5-9 5zM3 14l9 5 9-5M3 18l9 5 9-5", t("Добавляет полупрозрачные панели и мягкую подсветку обложки.")),
        "artist-data" => ("M4 20v-1a6 6 0 0 1 12 0v1M14 7a4 4 0 1 1-8 0 4 4 0 0 1 8 0ZM18 10v4m3-7v10", description),
        "beautiful-lyrics" => ("M3 5h18v12H9l-5 4v-4H3ZM7 9h10M7 13h6", description),
        "cosmic-sky" => ("M12 2l2.4 7.6L22 12l-7.6 2.4L12 22l-2.4-7.6L2 12l7.6-2.4ZM19 2v4m-2-2h4", description),
        "cosmic-motion" => ("M3 18l7-7m-2 9 4-4M2 13l4-4m9-7 1.8 5.2L22 9l-5.2 1.8L15 16l-1.8-5.2L8 9l5.2-1.8Z", description),
        "smart-wave" => ("M2 12h3l3-7 4 14 4-14 3 7h3", description),
        "lyric-stage" => ("M3 9V4h5m8 0h5v5M3 15v5h5m8 0h5v-5M8 10h8m-8 4h6", description),
        "queue-time" => ("M3 6h16M3 11h7m-7 5h5m13 0a5 5 0 1 1-10 0 5 5 0 1 1 10 0Zm-5-3v3l2 1", description),
        "spicy-lyrics" => ("M12 2c1 6-7 6-7 13a7 7 0 1 0 14 0c0-2-1-5-3-7 0 4-2 5-2 5 1-5 0-9-2-11Z", description),
        "wave-player" => ("M4 4h16a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2Zm7 7h8v6h-8Z", description),
        _ => ("M4 4h6v6H4zM14 4h6v6h-6zM4 14h6v6H4zm13 0v6m-3-3h6", description),
    }
}

#[component]
fn Card(item: Item, installed: bool) -> Element {
    let info = item.info();
    let third_party = item.third_party();
    let (symbol, description) = item.row(&info);
    rsx! {
        article { class: "market-card", "data-key": info.key, "data-installed": installed.to_string(),
            "data-source": if third_party { "third-party" } else { "built-in" },
            button { class: "market-open", "aria-label": tf("{}: подробнее", &[&info.name]),
                onclick: move |_| *OPEN.write() = Some(item),
                span { class: "market-preview", "aria-hidden": "true",
                    if symbol.is_empty() {
                        img { src: preview_url(info.key), alt: "", draggable: "false" }
                    } else {
                        svg { class: "glyph", view_box: "0 0 24 24",
                            path { d: symbol, stroke: "currentColor", stroke_width: "1.5",
                                fill: "none", stroke_linecap: "round", stroke_linejoin: "round" }
                        }
                    }
                }
                span { class: "market-copy",
                    strong { class: "market-name", title: info.name, "{info.name}" }
                    span { class: "market-byline",
                        span { class: "market-author", "{info.author}" }
                        if third_party { span { class: "market-tag market-third-party", {t("Сторонний")} } }
                    }
                    span { class: "market-description", title: info.description, "{description}" }
                }
            }
            footer { class: "market-footer", InstallState { item, installed } }
        }
    }
}

/// The settings of the open item.
#[component]
pub(super) fn Detail() -> Element {
    let mut focused = use_hook(|| CopyValue::new(false));
    use_effect(move || {
        let open = OPEN().is_some();
        if open != *focused.peek() {
            if open { super::shell::take_focus("market-dialog"); } else { super::shell::return_focus(); }
            focused.set(open);
        }
    });
    let Some(item) = OPEN() else {
        return rsx! {};
    };
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let installed = item.installed(&player);
    let wave_mode = player.settings.extensions.wave_mode;
    let artist_listeners = player.settings.extensions.artist_listeners;
    let artist_providers = player.settings.extensions.artist_providers;
    drop(player);
    let info = item.info();
    rsx! {
        // `Modal`, with a class of its own: the page shows through Liquid Glass less here.
        div { class: "modal-shade", onclick: move |_| *OPEN.write() = None,
          section { id: "market-dialog", tabindex: "-1", class: "modal market-modal settings-controls", role: "dialog", "aria-modal": "true", "aria-label": info.name,
            onclick: move |event| event.stop_propagation(),
            onkeydown: move |event| {
                event.stop_propagation();
                if event.key() == Key::Escape {
                    *OPEN.write() = None;
                }
            },
            div { class: "modal-title",
                h2 { "{info.name}" }
                IconButton { icon: "close", label: t("Закрыть"), action: move |_| *OPEN.write() = None }
            }
            div { class: "market-detail", "data-key": info.key,
                div { class: "market-detail-head",
                    span { class: "market-preview",
                        img { src: preview_url(info.key), alt: "", draggable: "false" }
                    }
                    div { class: "market-detail-meta",
                        span { class: "market-author", {tf("Автор: {}", &[&info.author])} }
                        span { class: "market-updated", {tf("Обновлено: {}", &[&date_text(info.updated)])} }
                        span { class: "market-tags",
                            for (i, tag) in info.tags.iter().enumerate() { span { key: "{i}-{tag}", class: "market-tag", "{tag}" } }
                        }
                        p { class: "market-detail-description", "{info.description}" }
                        div { class: "market-footer", InstallState { item, installed, detail: true } }
                        if let Some(source) = info.source {
                            a { class: "market-source", href: source, target: "_blank", rel: "noreferrer",
                                {t("Исходный проект")}
                            }
                        }
                    }
                }
                div { class: "market-options",
                    FeatureOptions { item, installed, wave_mode, artist_listeners, artist_providers }
                    if let Some(note) = item.0.manifest.display_note() {
                        p { class: "market-note", "{note}" }
                    }
                    if item.third_party() || item.0.wasm.is_some() {
                        super::plugins::ui::Details { plugin: item.0, installed }
                    } else if item.0.manifest.display_note().is_none() && !has_options(item) {
                        p { class: "market-note", {t("Дополнительных настроек нет.")} }
                    }
                }
            }
          }
        }
    }
}

/// What an artist data source gives, and how it has been doing this run.
fn provider_hint(provider: Provider) -> String {
    let what = match provider {
        Provider::Yandex => t("Неофициальный API: слушатели за месяц и предстоящие релизы."),
        Provider::Spotify => t("Слушатели за месяц со страницы Spotify. Для поиска отправляется ID артиста в Wikidata, при отсутствии ссылки — имя в MusicBrainz."),
    };
    let health = artist_data::health(provider);
    let status = if health.disabled {
        t("Отключено до перезапуска: сервис изменил формат ответа.").to_owned()
    } else if let Some(left) = health.paused_for(std::time::Instant::now()) {
        let minutes = left.as_secs().div_ceil(60).max(1);
        tf("Сервис не ответил, повтор через {}.", &[&crate::i18n::tn(minutes, "{n} мин.")])
    } else {
        return what.to_owned();
    };
    format!("{what} {status}")
}

/// The services whose options the app draws in a package's dialog.
const OPTIONS: [Feature; 5] = [
    Feature::SpicyLyrics, Feature::ReleaseInfo, Feature::SmartQueue, Feature::ArtistStats, Feature::LyricsStage,
];

fn has_options(item: Item) -> bool {
    OPTIONS.iter().any(|feature| item.0.manifest.has(*feature))
}

/// The options of the services a package turns on, while it is on.
#[component]
fn FeatureOptions(
    item: Item, installed: bool, wave_mode: WaveMode, artist_listeners: ArtistListenersSource,
    artist_providers: ArtistProviders,
) -> Element {
    let ui = use_context::<Ui>();
    if !has_options(item) {
        return rsx! {};
    }
    if !installed {
        return rsx! { p { class: "market-note", {t("Настройки появятся, когда расширение установлено.")} } };
    }
    let has = |feature| item.0.manifest.has(feature);
    rsx! {
        if has(Feature::LyricsStage) {
            div { class: "group-card", super::preferences::LyricStageOptions {} }
        }
        if has(Feature::SpicyLyrics) {
            div { class: "group-card", SpicyOptions {} }
        }
        if has(Feature::ReleaseInfo) {
            super::release_date::Options {}
        }
        if has(Feature::ArtistStats) {
            div { class: "group-card",
                super::preferences::SettingRow {
                    label: t("Слушатели за месяц"),
                    hint: t("Предстоящие релизы доступны, когда включена Яндекс Музыка."),
                    dropdown: true,
                    Dropdown {
                        label: t("Как показывать слушателей"),
                        value: artist_listeners.choice().0,
                        options: ArtistListenersSource::CHOICES.iter()
                            .map(|&(_, key, label)| DropdownOption::new(key, t(label))).collect::<Vec<_>>(),
                        change: move |value: String| {
                            if let Some((source, _, _)) = ArtistListenersSource::CHOICES.into_iter()
                                .find(|&(_, key, _)| key == value)
                            {
                                ui.update(|p| {
                                    p.settings.extensions.artist_listeners = source;
                                    p.refresh_artist_data();
                                    p.changed();
                                });
                            }
                        },
                    }
                }
                for provider in Provider::ALL {
                    super::preferences::Switch {
                        label: provider.label(),
                        hint: provider_hint(provider),
                        checked: provider.allowed(artist_providers),
                        change: move |on: bool| ui.update(|p| {
                            let providers = &mut p.settings.extensions.artist_providers;
                            match provider {
                                Provider::Yandex => providers.yandex = on,
                                Provider::Spotify => providers.spotify = on,
                            }
                            p.refresh_artist_data();
                            p.changed();
                        }),
                    }
                }
            }
        }
        if has(Feature::SmartQueue) {
            div { class: "group-card",
                super::preferences::SettingRow { label: t("Режим"), hint: t("Откуда брать музыку после очереди."), dropdown: true,
                    Dropdown { label: t("Режим Smart Wave"),
                        value: match wave_mode { WaveMode::Off => "off", WaveMode::Library => "library", WaveMode::Flow => "flow", WaveMode::Discovery => "discovery" },
                        change: move |value: String| ui.settings(|s| {
                            s.extensions.wave_mode = match value.as_str() {
                                "library" => WaveMode::Library, "discovery" => WaveMode::Discovery, _ => WaveMode::Flow,
                            };
                        }),
                        options: [
                            DropdownOption::new("library", t("Медиатека")),
                            DropdownOption::new("flow", t("По вкусу")),
                            DropdownOption::new("discovery", t("Открытия")),
                        ].into(),
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{LyricsStyle, Palette};

    fn player() -> Player {
        let mut player = Player::from_settings(crate::model::Settings::default(), Default::default(), None);
        super::super::plugins::Host::sync(&mut player);
        player
    }

    fn item(player: &Player, id: &str) -> Item {
        Item(player.plugins.find(id).unwrap_or_else(|| panic!("no package {id}")))
    }

    #[test]
    fn every_item_has_its_own_key_and_preview() {
        let player = player();
        let items = Item::catalogue(&player).collect::<Vec<_>>();
        assert_eq!(items.len(), 15 + Palette::CHOICES.len());
        for item in &items {
            let key = item.info().key;
            assert_eq!(items.iter().filter(|other| other.info().key == key).count(), 1, "{key}");
            let bytes = preview(key).unwrap_or_else(|| panic!("{key} has no preview"));
            assert!(bytes.starts_with(b"\x89PNG"), "{key}");
            assert!(bytes.len() < 60_000, "{key} preview is {} bytes", bytes.len());
            assert!(!item.third_party(), "{key}");
        }
        assert_eq!(PREVIEW_KEYS.len(), items.len());
        assert!(preview("../Cargo.toml").is_none());
    }

    #[test]
    #[ignore = "local catalogue timing, use an optimized build"]
    fn catalogue_sort_timing() {
        let player = player();
        for sort in Sort::ALL {
            let mut times = Vec::new();
            for _ in 0..9 {
                let start = std::time::Instant::now();
                for _ in 0..1000 {
                    std::hint::black_box(listed(&player, Tab::Extensions, sort, ""));
                }
                times.push(start.elapsed().as_micros());
            }
            times.sort_unstable();
            eprintln!("sort={} median_ns={}", sort.key(), times[4]);
        }
    }

    #[test]
    fn dates_read_in_russian() {
        assert_eq!(date_text((2026, 12, 3)), "3 дек. 2026");
        assert_eq!(date_text((2026, 5, 21)), "21 мая 2026");
    }

    #[test]
    fn tabs_search_and_sorting_choose_the_cards() {
        let mut player = player();
        let names = |items: Vec<Item>| items.into_iter().map(|item| item.info().name).collect::<Vec<_>>();
        let keys = |items: Vec<Item>| items.into_iter().map(|item| item.info().key).collect::<Vec<_>>();
        let extensions = listed(&player, Tab::Extensions, Sort::Name, "");
        assert_eq!(extensions.len(), 15);
        assert!(extensions.iter().all(|item| !item.is_theme()));
        assert_eq!(listed(&player, Tab::Themes, Sort::Name, "").len(), Palette::CHOICES.len());
        let sorted = names(listed(&player, Tab::Extensions, Sort::Name, ""));
        let mut expected = sorted.clone();
        expected.sort_by_key(|name| name.to_lowercase());
        assert_eq!(sorted, expected);
        let updated = listed(&player, Tab::Extensions, Sort::Updated, "");
        assert!(updated.windows(2).all(|pair| pair[0].info().updated >= pair[1].info().updated));
        assert_eq!(updated[0].info().key, "loopy-loop");

        // Search reaches names, authors and tags.
        assert_eq!(keys(listed(&player, Tab::Extensions, Sort::Name, "повторяйте фрагмент")), ["loopy-loop"]);
        assert_eq!(keys(listed(&player, Tab::Extensions, Sort::Name, "nlovx")), ["cosmic-motion", "cosmic-sky"]);
        assert_eq!(names(listed(&player, Tab::Extensions, Sort::Name, "spicy")), ["Spicy Lyrics"]);
        assert!(keys(listed(&player, Tab::Extensions, Sort::Name, "очередь")).contains(&"queue-time"));
        assert!(keys(listed(&player, Tab::Themes, Sort::Name, "nord")).contains(&"theme-nord-dark"));
        assert!(listed(&player, Tab::Extensions, Sort::Name, "нет такого").is_empty());

        // Installed: the enabled extensions and the active theme, enabled first when asked.
        let installed = keys(listed(&player, Tab::Installed, Sort::Name, ""));
        assert!(installed.contains(&"theme-default") && installed.contains(&"beautiful-lyrics"));
        assert!(!installed.contains(&"cosmic-sky") && !installed.contains(&"spicy-lyrics"));
        let first = listed(&player, Tab::Extensions, Sort::Installed, "");
        let split = first.iter().position(|item| !item.installed(&player)).unwrap();
        assert!(first[split..].iter().all(|item| !item.installed(&player)));

        item(&player, "cosmic-sky").set(&mut player, true);
        item(&player, "theme-sharkblue").set(&mut player, true);
        let installed = keys(listed(&player, Tab::Installed, Sort::Name, ""));
        assert!(installed.contains(&"cosmic-sky") && installed.contains(&"theme-sharkblue"));
        assert!(!installed.contains(&"theme-default"));
    }

    #[test]
    fn installing_and_removing_change_the_settings() {
        let mut player = player();
        item(&player, "spicy-lyrics").set(&mut player, true);
        assert_eq!(player.settings.extensions.lyrics_style, LyricsStyle::Spicy);
        assert!(!item(&player, "beautiful-lyrics").installed(&player));
        item(&player, "beautiful-lyrics").set(&mut player, false);
        assert_eq!(player.settings.extensions.lyrics_style, LyricsStyle::Spicy, "removing the other style keeps this one");
        item(&player, "spicy-lyrics").set(&mut player, false);
        assert_eq!(player.settings.extensions.lyrics_style, LyricsStyle::Plain);
        item(&player, "smart-wave").set(&mut player, true);
        assert_eq!(player.settings.extensions.wave_mode, WaveMode::Flow);
        item(&player, "smart-wave").set(&mut player, false);
        assert_eq!(player.settings.extensions.wave_mode, WaveMode::Off);
        let extensions = listed(&player, Tab::Extensions, Sort::Name, "");
        for extension in extensions {
            for on in [true, false] {
                extension.set(&mut player, on);
                assert_eq!(extension.installed(&player), on, "{extension:?}");
            }
        }
        item(&player, "theme-sleek-deep").set(&mut player, true);
        assert_eq!(player.settings.palette, Palette::SleekDeep);
        item(&player, "theme-sleek-deep").set(&mut player, false);
        assert_eq!(player.settings.palette, Palette::Default);
        assert!(!item(&player, "theme-default").removable());
    }
}
