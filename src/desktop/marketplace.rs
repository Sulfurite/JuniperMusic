//! Settings → Extensions: the extensions and themes Juniper implements, as a catalogue of cards
//! with tabs, sorting and search. A card shows a preview rendered from the app itself, the
//! original author, a short description and tags; its button turns the item on or off, and a
//! click on the card opens its settings. Third-party packages (`plugins`) installed by the user
//! are listed beside the built-in items, with a "Сторонний" badge.

use super::{
    Ui,
    controls::{Dropdown, DropdownOption, Glyph, IconButton, Placeholder},
    player::Player,
    preferences::SpicyOptions,
};
use crate::model::{LyricsStyle, Palette, WaveMode};
use dioxus::prelude::*;

/// Something in the catalogue.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Item {
    BeautifulLyrics,
    SpicyLyrics,
    ReleaseDate,
    CosmicSky,
    CosmicMotion,
    LiquidGlass,
    WavePlayer,
    SmartWave,
    QueueTime,
    LyricStage,
    ArtistData,
    Theme(Palette),
    /// A third-party extension or theme.
    Plugin(&'static super::plugins::Plugin),
}

/// What a card says about an item.
struct Info {
    key: &'static str,
    name: &'static str,
    author: &'static str,
    description: &'static str,
    tags: Vec<&'static str>,
    /// When Juniper last ported or changed it: year, month, day.
    updated: (u16, u8, u8),
    source: Option<&'static str>,
}

const COSMIC: &str = "https://github.com/nlovx/spicetify-cosmic";
const THEMES: &str = "https://github.com/spicetify/spicetify-themes";

impl Item {
    pub(super) const EXTENSIONS: [Self; 11] = [
        Self::BeautifulLyrics,
        Self::SpicyLyrics,
        Self::ReleaseDate,
        Self::CosmicSky,
        Self::CosmicMotion,
        Self::LiquidGlass,
        Self::WavePlayer,
        Self::SmartWave,
        Self::QueueTime,
        Self::LyricStage,
        Self::ArtistData,
    ];

    pub(super) fn all() -> impl Iterator<Item = Self> {
        Self::EXTENSIONS
            .into_iter()
            .chain(Palette::CHOICES.into_iter().map(|(palette, _, _)| Self::Theme(palette)))
    }

    fn is_theme(self) -> bool {
        match self {
            Self::Theme(_) => true,
            Self::Plugin(plugin) => plugin.is_theme(),
            _ => false,
        }
    }

    /// Every item in the catalogue: the built-in ones and the installed packages.
    pub(super) fn catalogue(player: &Player) -> impl Iterator<Item = Self> + '_ {
        Self::all().chain(player.plugins.packages().iter().map(|plugin| Self::Plugin(plugin)))
    }

    fn info(self) -> Info {
        if let Self::Plugin(plugin) = self {
            let manifest = &plugin.manifest;
            return Info {
                key: &manifest.id,
                name: &manifest.name,
                author: &manifest.author,
                description: &manifest.description,
                tags: manifest.tags.iter().map(String::as_str).collect(),
                updated: manifest.updated.as_deref().and_then(super::plugins::manifest::parse_date).unwrap_or((2000, 1, 1)),
                source: manifest.homepage.as_deref(),
            };
        }
        let info = |key, name, author, description, tags: &'static [&'static str], updated, source| Info {
            key,
            name,
            author,
            description,
            tags: <[&'static str]>::to_vec(tags),
            updated,
            source,
        };
        match self {
            Self::BeautifulLyrics => info(
                "beautiful-lyrics",
                "Beautiful Lyrics",
                "surfbryce",
                "Плавная смена строк, пословная подсветка и мягкое свечение текущей строки.",
                &["тексты", "анимация"],
                (2026, 12, 3),
                Some("https://github.com/surfbryce/beautiful-lyrics"),
            ),
            Self::SpicyLyrics => info(
                "spicy-lyrics",
                "Spicy Lyrics",
                "GamerNation12",
                "Фон из цветов обложки, светящийся текст по слогам, перевод и транслитерация.",
                &["тексты", "фон", "перевод"],
                (2026, 12, 3),
                Some("https://github.com/GamerNation12/spicetify-extensions/tree/main/spicy-lyrics"),
            ),
            Self::ReleaseDate => info(
                "release-date",
                "Beautiful Release Date",
                "Rick Slierendregt",
                "Дата выхода трека, время с релиза, тип альбома и лейбл рядом с песней.",
                &["плеер", "данные"],
                (2026, 12, 5),
                Some(super::release_date::SOURCE),
            ),
            Self::CosmicSky => info(
                "cosmic-sky",
                "Black Cosmic Sky",
                "nlovx",
                "Чёрный фон с плывущими звёздами и редкими кометами за всем интерфейсом.",
                &["фон", "анимация"],
                (2026, 12, 3),
                Some(COSMIC),
            ),
            Self::CosmicMotion => info(
                "cosmic-motion",
                "Black Cosmic Motion",
                "nlovx",
                "Звёзды вспыхивают в такт строкам песни и замедляются, когда музыка на паузе.",
                &["фон", "анимация", "тексты"],
                (2026, 12, 3),
                Some(COSMIC),
            ),
            Self::LiquidGlass => info(
                "liquid-glass",
                "Liquid Glass",
                "fassihmaan6767-dev",
                "Полупрозрачные панели, заголовок и капсула песни с мягким светом обложки.",
                &["оформление", "стекло"],
                (2026, 12, 4),
                Some("https://github.com/fassihmaan6767-dev/liquid-glass-spotify-liquid-glass-song-pill"),
            ),
            Self::WavePlayer => info(
                "wave-player",
                "Wave Player",
                "03x1",
                "Компактный мини-плеер с большой обложкой и управлением воспроизведением.",
                &["мини-плеер", "плеер"],
                (2026, 12, 2),
                Some("https://github.com/03x1/Wave-Player"),
            ),
            Self::SmartWave => info(
                "smart-wave",
                "Smart Wave",
                "Shinsha1337",
                "Продолжает музыку похожими треками, когда очередь закончилась.",
                &["очередь", "рекомендации"],
                (2026, 12, 2),
                Some("https://github.com/Shinsha1337/smart-wave"),
            ),
            Self::QueueTime => info(
                "queue-time",
                "Queue Time",
                "Juniper",
                "Число треков и общая длительность очереди прямо над списком.",
                &["очередь"],
                (2026, 11, 30),
                None,
            ),
            Self::LyricStage => info(
                "lyric-stage",
                "Текст на весь экран",
                "Juniper",
                "Обложка, управление и текст песни на весь экран, как на сцене.",
                &["тексты", "плеер"],
                (2026, 12, 3),
                None,
            ),
            Self::ArtistData => info(
                "artist-data",
                "Данные об артистах",
                "Juniper",
                "Слушатели за месяц и ближайший релиз на странице артиста.",
                &["артисты", "данные"],
                (2026, 12, 2),
                None,
            ),
            Self::Theme(palette) => match palette {
                Palette::Default => info(
                    "theme-default",
                    "Оригинальная",
                    "Juniper",
                    "Фирменная палитра Juniper: светлая, тёмная или как в системе, с вашим цветом акцента.",
                    &["тема", "светлая", "тёмная"],
                    (2026, 11, 30),
                    None,
                ),
                Palette::NordDark => info(
                    "theme-nord-dark",
                    "Dribbblish · Nord Dark",
                    "spicetify-themes",
                    "Холодные северные оттенки Nord на скруглённых панелях Dribbblish.",
                    &["тема", "тёмная", "dribbblish"],
                    (2026, 12, 2),
                    Some(THEMES),
                ),
                Palette::CatppuccinMocha => info(
                    "theme-catppuccin-mocha",
                    "Dribbblish · Catppuccin Mocha",
                    "spicetify-themes",
                    "Тёплая пастель Catppuccin Mocha в раскладке Dribbblish.",
                    &["тема", "тёмная", "dribbblish"],
                    (2026, 12, 2),
                    Some(THEMES),
                ),
                Palette::SleekCherry => info(
                    "theme-sleek-cherry",
                    "Sleek · Cherry",
                    "spicetify-themes",
                    "Тёмный фон с вишнёвыми акцентами и плоскими панелями Sleek.",
                    &["тема", "тёмная", "sleek"],
                    (2026, 12, 4),
                    Some(THEMES),
                ),
                Palette::SleekDeep => info(
                    "theme-sleek-deep",
                    "Sleek · Deep",
                    "spicetify-themes",
                    "Почти чёрный синеватый фон и изумрудные акценты Sleek.",
                    &["тема", "тёмная", "sleek"],
                    (2026, 12, 4),
                    Some(THEMES),
                ),
                Palette::SharkBlue => info(
                    "theme-sharkblue",
                    "SharkBlue",
                    "spicetify-themes",
                    "Графитовые панели и яркий синий акцент.",
                    &["тема", "тёмная"],
                    (2026, 12, 4),
                    Some(THEMES),
                ),
            },
            Self::Plugin(_) => unreachable!("answered above"),
        }
    }

    pub(super) fn installed(self, player: &Player) -> bool {
        let extensions = &player.settings.extensions;
        match self {
            Self::BeautifulLyrics => extensions.lyrics_style == LyricsStyle::Beautiful,
            Self::SpicyLyrics => extensions.lyrics_style == LyricsStyle::Spicy,
            Self::ReleaseDate => extensions.release_date,
            Self::CosmicSky => extensions.cosmic_sky,
            Self::CosmicMotion => extensions.cosmic_motion,
            Self::LiquidGlass => player.settings.glass,
            Self::WavePlayer => extensions.wave_mini,
            Self::SmartWave => extensions.wave_mode != WaveMode::Off,
            Self::QueueTime => extensions.queue_time,
            Self::LyricStage => extensions.lyric_stage,
            Self::ArtistData => extensions.yandex_artist,
            Self::Theme(palette) => player.settings.palette == palette && player.plugins.active_theme(&player.settings).is_none(),
            Self::Plugin(plugin) if plugin.is_theme() => player.plugins.active_theme(&player.settings) == Some(plugin),
            Self::Plugin(plugin) => extensions.plugins.get(&plugin.manifest.id).is_some_and(|state| state.enabled),
        }
    }

    /// Turns the item on or off. Removing a theme brings back the original palette; the two
    /// lyrics styles replace each other.
    pub(super) fn set(self, player: &mut Player, on: bool) {
        let extensions = &mut player.settings.extensions;
        match self {
            Self::BeautifulLyrics | Self::SpicyLyrics => {
                let style = if self == Self::SpicyLyrics { LyricsStyle::Spicy } else { LyricsStyle::Beautiful };
                if on {
                    extensions.lyrics_style = style;
                } else if extensions.lyrics_style == style {
                    extensions.lyrics_style = LyricsStyle::Plain;
                }
            }
            Self::ReleaseDate => extensions.release_date = on,
            Self::CosmicSky => extensions.cosmic_sky = on,
            Self::CosmicMotion => extensions.cosmic_motion = on,
            Self::LiquidGlass => player.settings.glass = on,
            Self::WavePlayer => extensions.wave_mini = on,
            Self::SmartWave => {
                extensions.wave_mode = match (on, extensions.wave_mode) {
                    (false, _) => WaveMode::Off,
                    (true, WaveMode::Off) => WaveMode::Flow,
                    (true, mode) => mode,
                }
            }
            Self::QueueTime => extensions.queue_time = on,
            Self::LyricStage => {
                extensions.lyric_stage = on;
                if !on {
                    player.lyrics_stage = false;
                }
            }
            Self::ArtistData => {
                extensions.yandex_artist = on;
                player.refresh_yandex();
            }
            Self::Theme(palette) => {
                player.settings.palette = if on { palette } else { Palette::Default };
                if on {
                    extensions.plugin_theme = None;
                }
            }
            Self::Plugin(plugin) if plugin.is_theme() => {
                if on {
                    extensions.plugin_theme = Some(plugin.manifest.id.clone());
                    player.settings.palette = Palette::Default;
                } else if extensions.plugin_theme.as_deref() == Some(plugin.manifest.id.as_str()) {
                    extensions.plugin_theme = None;
                }
            }
            Self::Plugin(plugin) => {
                extensions.plugins.entry(plugin.manifest.id.clone()).or_default().enabled = on;
                if !on && player.view == super::player::View::Plugin(plugin) {
                    player.navigate(super::player::View::ForYou);
                }
                super::plugins::Host::sync(player);
            }
        }
        player.changed();
    }

    /// The original palette is always there to come back to.
    fn removable(self) -> bool {
        self != Self::Theme(Palette::Default)
    }

    fn matches(self, filter: &str) -> bool {
        if filter.is_empty() {
            return true;
        }
        let info = self.info();
        [info.name, info.author, info.description]
            .into_iter()
            .chain(info.tags.iter().copied())
            .chain(matches!(self, Self::Plugin(_)).then_some("сторонний"))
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
    "lyric-stage",
    "artist-data",
    "theme-default",
    "theme-nord-dark",
    "theme-catppuccin-mocha",
    "theme-sleek-cherry",
    "theme-sleek-deep",
    "theme-sharkblue",
);

fn date_text((year, month, day): (u16, u8, u8)) -> String {
    const MONTHS: [&str; 12] = [
        "янв.", "февр.", "мар.", "апр.", "мая", "июн.", "июл.", "авг.", "сент.", "окт.", "нояб.", "дек.",
    ];
    format!("{day} {} {year}", MONTHS[usize::from(month.clamp(1, 12) - 1)])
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
            Self::Extensions => "Расширения",
            Self::Themes => "Темы",
            Self::Installed => "Установленное",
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
            Self::Updated => "сначала недавно обновлённые",
            Self::Name => "по названию",
            Self::Installed => "сначала установленные",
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

/// The item whose settings are open, shown by [`Detail`] at the root of the window.
static OPEN: GlobalSignal<Option<Item>> = Signal::global(|| None);

#[component]
pub(super) fn Marketplace() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let mut tab = use_signal(|| Tab::Extensions);
    let mut sort = use_signal(|| Sort::Updated);
    let mut search = use_signal(String::new);
    let filter = search().trim().to_lowercase();
    let player = ui.player.peek();
    let items = listed(&player, tab(), sort(), &filter)
        .into_iter()
        .map(|item| (item, item.installed(&player)))
        .collect::<Vec<_>>();
    drop(player);
    let heading = match tab() {
        Tab::Extensions => "Все расширения",
        Tab::Themes => "Все темы",
        Tab::Installed => "Установлено сейчас",
    };
    let placeholder = match tab() {
        Tab::Themes => "Искать темы…",
        Tab::Installed => "Искать установленное…",
        Tab::Extensions => "Искать расширения…",
    };
    rsx! {
        div { class: "market",
            div { class: "market-tabs", role: "tablist", "aria-label": "Каталог",
                for item in Tab::ALL {
                    button { key: "{item.key()}", class: "market-tab", role: "tab", "data-tab": item.key(),
                        "aria-selected": (tab() == item).to_string(),
                        onclick: move |_| tab.set(item),
                        "{item.label()}"
                    }
                }
            }
            div { class: "market-toolbar",
                div { class: "market-sort",
                    span { class: "market-sort-label", "Сортировать:" }
                    Dropdown { label: "Сортировка",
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
            super::plugins::ui::Installed {}
            h3 { class: "market-heading", "{heading}", span { class: "market-count", "{items.len()}" } }
            if items.is_empty() {
                p { class: "market-empty",
                    if filter.is_empty() { "Здесь пока ничего нет." } else { "Ничего не нашлось. Попробуйте другое слово." }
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

/// "Установить", or "✓ Установлено" with "Удалить".
#[component]
fn InstallState(item: Item, installed: bool) -> Element {
    let ui = use_context::<Ui>();
    let name = item.info().name;
    let set = move |event: MouseEvent, on: bool| {
        event.stop_propagation();
        ui.update(|player| item.set(player, on));
    };
    rsx! {
        if installed {
            span { class: "market-installed", "✓ Установлено" }
            if item.removable() {
                button { class: "button market-remove", "aria-label": "Удалить {name}",
                    onclick: move |event| set(event, false), "Удалить"
                }
            }
        } else {
            button { class: "button primary market-install", "aria-label": "Установить {name}",
                onclick: move |event| set(event, true),
                if item.is_theme() { "Применить" } else { "Установить" }
            }
        }
    }
}

#[component]
fn Card(item: Item, installed: bool) -> Element {
    let info = item.info();
    let third_party = matches!(item, Item::Plugin(_));
    rsx! {
        article { class: "market-card", "data-key": info.key, "data-installed": installed.to_string(),
            "data-source": if third_party { "third-party" } else { "built-in" },
            button { class: "market-open", "aria-label": "{info.name}: подробнее",
                onclick: move |_| *OPEN.write() = Some(item),
                span { class: "market-preview",
                    img { src: preview_url(info.key), alt: "", draggable: "false" }
                }
                strong { class: "market-name", "{info.name}" }
                span { class: "market-author", "{info.author}" }
                span { class: "market-description", "{info.description}" }
                span { class: "market-updated", "Обновлено: {date_text(info.updated)}" }
                span { class: "market-tags",
                    if third_party { span { class: "market-tag market-third-party", "Сторонний" } }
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
    let Some(item) = OPEN() else {
        return rsx! {};
    };
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let installed = item.installed(&player);
    let wave_mode = player.settings.extensions.wave_mode;
    drop(player);
    let info = item.info();
    rsx! {
        // `Modal`, with a class of its own: the page shows through Liquid Glass less here.
        div { class: "modal-shade", onclick: move |_| *OPEN.write() = None,
          section { class: "modal market-modal", role: "dialog", "aria-modal": "true", "aria-label": info.name,
            onclick: move |event| event.stop_propagation(),
            onkeydown: move |event| {
                event.stop_propagation();
                if event.key() == Key::Escape {
                    *OPEN.write() = None;
                }
            },
            div { class: "modal-title",
                h2 { "{info.name}" }
                IconButton { icon: "close", label: "Закрыть", action: move |_| *OPEN.write() = None }
            }
            div { class: "market-detail", "data-key": info.key,
                div { class: "market-detail-head",
                    span { class: "market-preview",
                        img { src: preview_url(info.key), alt: "", draggable: "false" }
                    }
                    div { class: "market-detail-meta",
                        span { class: "market-author", "Автор: {info.author}" }
                        span { class: "market-updated", "Обновлено: {date_text(info.updated)}" }
                        span { class: "market-tags",
                            for tag in info.tags.iter().copied() { span { key: "{tag}", class: "market-tag", "{tag}" } }
                        }
                        p { class: "market-detail-description", "{info.description}" }
                        div { class: "market-footer", InstallState { item, installed } }
                        if let Some(source) = info.source {
                            a { class: "market-source", href: source, target: "_blank", rel: "noreferrer",
                                "Исходный проект"
                            }
                        }
                    }
                }
                div { class: "market-options",
                    match item {
                        Item::SpicyLyrics if installed => rsx! { div { class: "group-card", SpicyOptions {} } },
                        Item::ReleaseDate if installed => rsx! { super::release_date::Options {} },
                        Item::SmartWave if installed => rsx! {
                            div { class: "group-card",
                                super::preferences::SettingRow { label: "Режим", hint: "Откуда брать музыку после очереди.", dropdown: true,
                                    Dropdown { label: "Режим Smart Wave",
                                        value: match wave_mode { WaveMode::Off => "off", WaveMode::Library => "library", WaveMode::Flow => "flow", WaveMode::Discovery => "discovery" },
                                        change: move |value: String| ui.settings(|s| {
                                            s.extensions.wave_mode = match value.as_str() {
                                                "library" => WaveMode::Library, "discovery" => WaveMode::Discovery, _ => WaveMode::Flow,
                                            };
                                        }),
                                        options: [
                                            DropdownOption::new("library", "Медиатека"),
                                            DropdownOption::new("flow", "По вкусу"),
                                            DropdownOption::new("discovery", "Открытия"),
                                        ].into(),
                                    }
                                }
                            }
                        },
                        Item::SpicyLyrics | Item::ReleaseDate | Item::SmartWave => rsx! {
                            p { class: "market-note", "Настройки появятся, когда расширение установлено." }
                        },
                        Item::BeautifulLyrics => rsx! {
                            p { class: "market-note", "Размер текста и сдвиг синхронизации — в разделе «Тексты песен»." }
                        },
                        Item::Plugin(plugin) => rsx! { super::plugins::ui::Details { plugin, installed } },
                        Item::Theme(Palette::Default) => rsx! {
                            p { class: "market-note", "Светлое или тёмное оформление и цвет акцента — в разделе «Внешний вид»." }
                        },
                        _ => rsx! { p { class: "market-note", "Дополнительных настроек нет." } },
                    }
                }
            }
          }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_item_has_its_own_key_and_preview() {
        let items = Item::all().collect::<Vec<_>>();
        assert_eq!(items.len(), Item::EXTENSIONS.len() + Palette::CHOICES.len());
        for item in &items {
            let key = item.info().key;
            assert_eq!(items.iter().filter(|other| other.info().key == key).count(), 1, "{key}");
            let bytes = preview(key).unwrap_or_else(|| panic!("{key} has no preview"));
            assert!(bytes.starts_with(b"\x89PNG"), "{key}");
            assert!(bytes.len() < 60_000, "{key} preview is {} bytes", bytes.len());
        }
        assert_eq!(PREVIEW_KEYS.len(), items.len());
        assert!(preview("../Cargo.toml").is_none());
    }

    #[test]
    fn dates_read_in_russian() {
        assert_eq!(date_text((2026, 12, 3)), "3 дек. 2026");
        assert_eq!(date_text((2026, 5, 21)), "21 мая 2026");
    }

    fn player() -> Player {
        Player::from_settings(crate::model::Settings::default(), Default::default(), None)
    }

    #[test]
    fn tabs_search_and_sorting_choose_the_cards() {
        let mut player = player();
        let names = |items: Vec<Item>| items.into_iter().map(|item| item.info().name).collect::<Vec<_>>();
        let extensions = listed(&player, Tab::Extensions, Sort::Name, "");
        assert_eq!(extensions.len(), Item::EXTENSIONS.len());
        assert!(extensions.iter().all(|item| !item.is_theme()));
        assert_eq!(listed(&player, Tab::Themes, Sort::Name, "").len(), Palette::CHOICES.len());
        let sorted = names(listed(&player, Tab::Extensions, Sort::Name, ""));
        let mut expected = sorted.clone();
        expected.sort_by_key(|name| name.to_lowercase());
        assert_eq!(sorted, expected);
        let updated = listed(&player, Tab::Extensions, Sort::Updated, "");
        assert!(updated.windows(2).all(|pair| pair[0].info().updated >= pair[1].info().updated));
        assert_eq!(updated[0], Item::ReleaseDate);

        // Search reaches names, authors and tags.
        assert_eq!(listed(&player, Tab::Extensions, Sort::Name, "nlovx"), [Item::CosmicMotion, Item::CosmicSky]);
        assert_eq!(names(listed(&player, Tab::Extensions, Sort::Name, "spicy")), ["Spicy Lyrics"]);
        assert!(listed(&player, Tab::Extensions, Sort::Name, "очередь").contains(&Item::QueueTime));
        assert!(listed(&player, Tab::Themes, Sort::Name, "nord").contains(&Item::Theme(Palette::NordDark)));
        assert!(listed(&player, Tab::Extensions, Sort::Name, "нет такого").is_empty());

        // Installed: the enabled extensions and the active theme, enabled first when asked.
        let installed = listed(&player, Tab::Installed, Sort::Name, "");
        assert!(installed.contains(&Item::Theme(Palette::Default)) && installed.contains(&Item::BeautifulLyrics));
        assert!(!installed.contains(&Item::CosmicSky) && !installed.contains(&Item::SpicyLyrics));
        let first = listed(&player, Tab::Extensions, Sort::Installed, "");
        let split = first.iter().position(|item| !item.installed(&player)).unwrap();
        assert!(first[split..].iter().all(|item| !item.installed(&player)));

        Item::CosmicSky.set(&mut player, true);
        Item::Theme(Palette::SharkBlue).set(&mut player, true);
        let installed = listed(&player, Tab::Installed, Sort::Name, "");
        assert!(installed.contains(&Item::CosmicSky) && installed.contains(&Item::Theme(Palette::SharkBlue)));
        assert!(!installed.contains(&Item::Theme(Palette::Default)));
    }

    #[test]
    fn installing_and_removing_change_the_settings() {
        let mut player = player();
        Item::SpicyLyrics.set(&mut player, true);
        assert_eq!(player.settings.extensions.lyrics_style, LyricsStyle::Spicy);
        assert!(!Item::BeautifulLyrics.installed(&player));
        Item::BeautifulLyrics.set(&mut player, false);
        assert_eq!(player.settings.extensions.lyrics_style, LyricsStyle::Spicy, "removing the other style keeps this one");
        Item::SpicyLyrics.set(&mut player, false);
        assert_eq!(player.settings.extensions.lyrics_style, LyricsStyle::Plain);
        Item::SmartWave.set(&mut player, true);
        assert_eq!(player.settings.extensions.wave_mode, WaveMode::Flow);
        Item::SmartWave.set(&mut player, false);
        assert_eq!(player.settings.extensions.wave_mode, WaveMode::Off);
        for item in Item::EXTENSIONS {
            for on in [true, false] {
                item.set(&mut player, on);
                assert_eq!(item.installed(&player), on, "{item:?}");
            }
        }
        Item::Theme(Palette::SleekDeep).set(&mut player, true);
        assert_eq!(player.settings.palette, Palette::SleekDeep);
        Item::Theme(Palette::SleekDeep).set(&mut player, false);
        assert_eq!(player.settings.palette, Palette::Default);
        assert!(!Item::Theme(Palette::Default).removable());
    }
}
