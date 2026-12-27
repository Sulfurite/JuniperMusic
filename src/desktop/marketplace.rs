//! Settings → Extensions: the extensions and themes Juniper implements, as a catalogue of cards
//! with tabs, sorting and search. A card shows a preview rendered from the app itself, the
//! original author, a short description and tags; its button turns the item on or off, and a
//! click on the card opens its settings. Third-party packages (`plugins`) installed by the user
//! are listed beside the built-in items, with a "Сторонний" badge.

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
    tags: Vec<&'static str>,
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
            tags: manifest.display_tags().iter().map(String::as_str).collect(),
            updated: manifest.updated.as_deref().and_then(super::plugins::manifest::parse_date).unwrap_or((2000, 1, 1)),
            source: manifest.homepage.as_deref(),
        }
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

    fn matches(self, filter: &str) -> bool {
        if filter.is_empty() {
            return true;
        }
        // The text of every language, so a search in either one finds the item.
        let info = self.info();
        let manifest = &self.0.manifest;
        [info.name, info.author, info.description, &manifest.name, &manifest.description]
            .into_iter()
            .chain(info.tags.iter().copied())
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
    let name = |item: &Item| item.info().name.to_lowercase();
    match sort {
        Sort::Name => items.sort_by_key(name),
        Sort::Updated => items.sort_by(|a, b| b.info().updated.cmp(&a.info().updated).then_with(|| name(a).cmp(&name(b)))),
        Sort::Installed => items.sort_by(|a, b| {
            b.installed(player).cmp(&a.installed(player)).then_with(|| name(a).cmp(&name(b)))
        }),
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
                        onkeydown: move |event| event.stop_propagation(),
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
                        Card { key: "{item.info().key}", item, installed }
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
    let name = item.info().name;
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

#[component]
fn Card(item: Item, installed: bool) -> Element {
    let info = item.info();
    let third_party = item.third_party();
    rsx! {
        article { class: "market-card", "data-key": info.key, "data-installed": installed.to_string(),
            "data-source": if third_party { "third-party" } else { "built-in" },
            button { class: "market-open", "aria-label": tf("{}: подробнее", &[&info.name]),
                onclick: move |_| *OPEN.write() = Some(item),
                span { class: "market-preview",
                    img { src: preview_url(info.key), alt: "", draggable: "false" }
                }
                strong { class: "market-name", "{info.name}" }
                span { class: "market-author", "{info.author}" }
                span { class: "market-description", title: "{info.description}", {card_text(info.description)} }
                span { class: "market-updated", {tf("Обновлено: {}", &[&date_text(info.updated)])} }
                span { class: "market-tags",
                    if third_party { span { class: "market-tag market-third-party", {t("Сторонний")} } }
                    for tag in info.tags.iter().copied() { span { key: "{tag}", class: "market-tag", "{tag}" } }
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
          section { id: "market-dialog", tabindex: "-1", class: "modal market-modal", role: "dialog", "aria-modal": "true", "aria-label": info.name,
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
                            for tag in info.tags.iter().copied() { span { key: "{tag}", class: "market-tag", "{tag}" } }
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

/// Characters of a description a card shows: three lines of the narrowest card. Blitz has no
/// `line-clamp` ellipsis, so the card cuts the text at a word and adds one itself; the details
/// show all of it.
const CARD_TEXT: usize = 96;

fn card_text(text: &str) -> String {
    if text.chars().count() <= CARD_TEXT {
        return text.to_owned();
    }
    let cut: String = text.chars().take(CARD_TEXT).collect();
    let cut = cut.rsplit_once(' ').map_or(cut.as_str(), |(head, _)| head);
    format!("{}…", cut.trim_end_matches([',', ';', ':', ' ', '—', '-']))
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
