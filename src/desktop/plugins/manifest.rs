//! `plugin.json`: what a package is, what it may do and what it adds to the app. The format is
//! the public contract of API version 1 (docs/plugins.md); unknown fields are refused, so a typo
//! in a permission or an entry point fails loudly instead of being ignored.

use crate::i18n::{t, tf};
use serde::Deserialize;
use std::collections::BTreeMap;

use super::view::ViewNode;

/// The API version this build of Juniper implements. A package names the version it was written
/// for in `api`; a newer one is refused until Juniper implements it.
pub const API_VERSION: u32 = 1;

/// The file that makes a folder a package.
pub const MANIFEST_FILE: &str = "plugin.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    Extension,
    Theme,
}

/// What a package may see or do beyond its own settings, page and styles. Nothing else is ever
/// reachable: Apple Music tokens, credentials and the file system are not part of the API at
/// all, and the network only as far as the hosts the package lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Permission {
    /// The current song's title, artist, album, duration and the playback state.
    NowPlaying,
    /// The lines of the current song's lyrics, as they are sung.
    Lyrics,
    /// Which page is open, and opening the app's pages.
    Navigation,
    /// Play, pause, next and previous.
    PlaybackControl,
    /// Short messages at the bottom of the window.
    Notifications,
    /// Up to 64 KiB of the package's own data, kept between launches.
    Storage,
    /// HTTPS requests to the hosts of the manifest's `network` list, and opening them in the
    /// browser.
    Network,
}

impl Permission {
    pub fn key(self) -> &'static str {
        match self {
            Self::NowPlaying => "now-playing",
            Self::Lyrics => "lyrics",
            Self::Navigation => "navigation",
            Self::PlaybackControl => "playback-control",
            Self::Notifications => "notifications",
            Self::Storage => "storage",
            Self::Network => "network",
        }
    }

    /// What the settings dialog tells the user the package can do.
    pub fn label(self) -> &'static str {
        match self {
            Self::NowPlaying => t("Видит, какая песня играет"),
            Self::Lyrics => t("Видит текст текущей песни"),
            Self::Navigation => t("Видит и открывает разделы приложения"),
            Self::PlaybackControl => t("Управляет воспроизведением"),
            Self::Notifications => t("Показывает уведомления"),
            Self::Storage => t("Хранит свои данные (до 64 КБ)"),
            Self::Network => t("Обращается к сайтам из списка"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Appearance {
    #[default]
    Dark,
    Light,
    /// Light, dark or as the system is, as the user chose in Settings → Appearance.
    Follow,
}

/// A service Juniper itself provides, which a package turns on while it is: the renderers,
/// windows and data sources that are too heavy, or too close to the account, to hand to a
/// package's own code. Any package may use them; the built-in extensions are packages that do
/// nothing else. Services in the same [`Feature::group`] replace each other.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Feature {
    /// Lyrics with smooth line changes, word highlighting and a glow.
    BeautifulLyrics,
    /// Lyrics over the artwork's colours, glowing syllables, translation.
    SpicyLyrics,
    /// The release date, age, album type and label beside the song.
    ReleaseInfo,
    /// A black sky of drifting stars behind the interface.
    Starfield,
    /// Stars that flash with the lyrics and slow down on pause.
    StarfieldMotion,
    /// Translucent panels, title bar and song pill.
    LiquidGlass,
    /// The compact mini player window.
    MiniPlayer,
    /// Similar songs after the queue runs out.
    SmartQueue,
    /// The count and length of the queue above it.
    QueueTime,
    /// Per-song playback boundaries and skipped sections.
    LoopyLoop,
    /// Lyrics, artwork and controls over the whole window.
    LyricsStage,
    /// Monthly listeners and the next release on artist pages.
    ArtistStats,
    /// Rooms where a host and a guest hear the same song at once (WebRTC, PeerJS signalling).
    ListenTogether,
}

impl Feature {
    pub const ALL: [Self; 13] = [
        Self::BeautifulLyrics,
        Self::SpicyLyrics,
        Self::ReleaseInfo,
        Self::Starfield,
        Self::StarfieldMotion,
        Self::LiquidGlass,
        Self::MiniPlayer,
        Self::SmartQueue,
        Self::QueueTime,
        Self::LoopyLoop,
        Self::LyricsStage,
        Self::ArtistStats,
        Self::ListenTogether,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::BeautifulLyrics => "beautiful-lyrics",
            Self::SpicyLyrics => "spicy-lyrics",
            Self::ReleaseInfo => "release-info",
            Self::Starfield => "starfield",
            Self::StarfieldMotion => "starfield-motion",
            Self::LiquidGlass => "liquid-glass",
            Self::MiniPlayer => "mini-player",
            Self::SmartQueue => "smart-queue",
            Self::QueueTime => "queue-time",
            Self::LoopyLoop => "loopy-loop",
            Self::LyricsStage => "lyrics-stage",
            Self::ArtistStats => "artist-stats",
            Self::ListenTogether => "listen-together",
        }
    }

    /// What the package's dialog says the service does, beside its permissions.
    pub fn label(self) -> &'static str {
        match self {
            Self::BeautifulLyrics => t("Включает стиль текста Beautiful Lyrics"),
            Self::SpicyLyrics => t("Включает стиль текста Spicy Lyrics"),
            Self::ReleaseInfo => t("Показывает дату выхода песни (запрашивает её у открытых каталогов музыки)"),
            Self::Starfield => t("Включает звёздный фон"),
            Self::StarfieldMotion => t("Заставляет звёзды двигаться в такт музыке"),
            Self::LiquidGlass => t("Делает панели полупрозрачными"),
            Self::MiniPlayer => t("Включает мини-плеер"),
            Self::SmartQueue => t("Продолжает музыку после очереди"),
            Self::QueueTime => t("Показывает длительность очереди"),
            Self::LoopyLoop => t("Позволяет отмечать начало, конец и пропуски на шкале трека"),
            Self::LyricsStage => t("Открывает текст песни на весь экран"),
            Self::ArtistStats => t("Показывает слушателей артиста из выбранного сервиса и предстоящий релиз из Яндекс Музыки"),
            Self::ListenTogether => t("Соединяется с другом напрямую (WebRTC) через сервер PeerJS и передаёт ему, что и где играет"),
        }
    }

    /// Services that cannot be on together: turning on one turns off the others.
    pub fn group(self) -> Option<&'static str> {
        matches!(self, Self::BeautifulLyrics | Self::SpicyLyrics).then_some("lyrics-style")
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct ThemeSection {
    #[serde(default)]
    pub appearance: Appearance,
    /// Public colour tokens (`accent`, `bg`, `text`...) without the leading `--`.
    #[serde(default)]
    pub tokens: BTreeMap<String, String>,
    /// A stylesheet in the package, applied while the theme is.
    #[serde(default)]
    pub css: Option<String>,
    /// A Spicetify colour scheme (`main`, `text`, `button`...: `#rrggbb`), set on `#juniper` as
    /// `--spice-<key>`. With one, the app's shared scheme rules (panels, sidebar, buttons...)
    /// take their colours from it, as Spicetify themes do in Spotify.
    #[serde(default)]
    pub scheme: BTreeMap<String, String>,
    /// The scheme's light sibling, used under the light appearance (`appearance: follow`).
    #[serde(default)]
    pub light_scheme: BTreeMap<String, String>,
    /// The progress bar runs along the bottom edge of the title bar. Part of the manifest
    /// format; the app reads it for the bundled themes from `themes::edge_progress`.
    #[serde(default)]
    #[allow(dead_code)]
    pub edge_progress: bool,
    /// The sidebar's list fades out at the edge it scrolls under; see `themes::use_sidebar_fade`.
    #[serde(default)]
    #[allow(dead_code)]
    pub sidebar_fade: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct ChoiceOption {
    pub value: String,
    pub label: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case", deny_unknown_fields)]
pub enum SettingKind {
    Toggle {
        #[serde(default)]
        default: bool,
    },
    Choice {
        options: Vec<ChoiceOption>,
        default: String,
    },
    Text {
        #[serde(default)]
        default: String,
        #[serde(default = "default_max_length", rename = "max-length")]
        max_length: usize,
    },
    Number {
        min: f64,
        max: f64,
        #[serde(default = "default_step")]
        step: f64,
        default: f64,
    },
    /// Text the dialog masks, such as an API key: kept like other settings, sent to the
    /// package's logic, never filled into its templates.
    Secret {
        #[serde(default = "default_max_length", rename = "max-length")]
        max_length: usize,
    },
}

fn default_max_length() -> usize {
    200
}

fn default_step() -> f64 {
    1.0
}

/// One option in the package's settings dialog.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct Setting {
    pub key: String,
    pub label: String,
    #[serde(default)]
    pub hint: String,
    #[serde(flatten)]
    pub kind: SettingKind,
}

impl Setting {
    pub fn default_value(&self) -> serde_json::Value {
        match &self.kind {
            SettingKind::Toggle { default } => (*default).into(),
            SettingKind::Choice { default, .. } => default.clone().into(),
            SettingKind::Text { default, .. } => default.clone().into(),
            SettingKind::Number { default, .. } => (*default).into(),
            SettingKind::Secret { .. } => String::new().into(),
        }
    }

    /// The value the setting takes from what was saved or sent: the default for anything of the
    /// wrong type, numbers clamped and stepped, text cut to its length, unknown choices refused.
    pub fn normalize(&self, value: Option<&serde_json::Value>) -> serde_json::Value {
        let Some(value) = value else {
            return self.default_value();
        };
        match &self.kind {
            SettingKind::Toggle { .. } => value.as_bool().map_or_else(|| self.default_value(), Into::into),
            SettingKind::Choice { options, .. } => value
                .as_str()
                .filter(|value| options.iter().any(|option| option.value == *value))
                .map_or_else(|| self.default_value(), Into::into),
            SettingKind::Text { max_length, .. } | SettingKind::Secret { max_length } => value
                .as_str()
                .map_or_else(|| self.default_value(), |text| text.chars().take(*max_length).collect::<String>().into()),
            SettingKind::Number { min, max, step, .. } => value.as_f64().filter(|number| number.is_finite()).map_or_else(
                || self.default_value(),
                |number| {
                    let stepped = if *step > 0.0 { min + ((number - min) / step).round() * step } else { number };
                    stepped.clamp(*min, *max).into()
                },
            ),
        }
    }
}

/// A page of the package, reached from the sidebar.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct PageContribution {
    pub title: String,
    #[serde(default = "default_icon")]
    pub icon: String,
    /// What the page shows until the package's logic sets a view of its own.
    pub view: ViewNode,
}

fn default_icon() -> String {
    "note".into()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MenuPlace {
    /// The "…" menu of a song, wherever songs are listed.
    Track,
}

/// An item the package adds to a menu; choosing it sends the package a `menu` event.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct MenuContribution {
    pub id: String,
    pub label: String,
    #[serde(rename = "where")]
    pub place: MenuPlace,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Contributes {
    #[serde(default)]
    pub page: Option<PageContribution>,
    #[serde(default)]
    pub menu: Vec<MenuContribution>,
    /// Services of the app the package turns on while it is on.
    #[serde(default)]
    pub features: Vec<Feature>,
}

/// `plugin.json` as written. [`Manifest::parse`] checks it.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Manifest {
    pub api: u32,
    pub id: String,
    pub kind: Kind,
    pub name: String,
    pub version: String,
    pub author: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub tags: Vec<String>,
    /// A short line in the package's dialog, such as where its other options are.
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub homepage: Option<String>,
    /// `YYYY-MM-DD`: when the package last changed, for sorting the catalogue.
    #[serde(default)]
    pub updated: Option<String>,
    #[serde(default)]
    pub permissions: Vec<Permission>,
    /// The hosts the `network` permission reaches: `api.example.com`, or `*.example.com` for
    /// its subdomains. HTTPS only.
    #[serde(default)]
    pub network: Vec<String>,
    /// A PNG in the package shown on its card.
    #[serde(default)]
    pub preview: Option<String>,
    /// A WebAssembly module in the package: the extension's logic.
    #[serde(default)]
    pub main: Option<String>,
    /// Stylesheets in the package, applied while the extension is on.
    #[serde(default)]
    pub styles: Vec<String>,
    #[serde(default)]
    pub theme: Option<ThemeSection>,
    #[serde(default)]
    pub settings: Vec<Setting>,
    #[serde(default)]
    pub contributes: Contributes,
    /// The package's text in other interface languages, by language code (`en`, `ru`...).
    /// The fields above are the base text, shown in a language without a translation.
    #[serde(default)]
    pub translations: BTreeMap<String, Translation>,
}

/// The text of a package in one interface language; every field is optional and falls back
/// to the base text of `plugin.json`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Translation {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub tags: Option<Vec<String>>,
    #[serde(default)]
    pub note: Option<String>,
    /// The title of the package's page (`contributes.page.title`).
    #[serde(default)]
    pub page_title: Option<String>,
    /// Labels of the package's menu items, by item id.
    #[serde(default)]
    pub menu: BTreeMap<String, String>,
    /// Labels, hints and choice labels of the package's settings, by setting key.
    #[serde(default)]
    pub settings: BTreeMap<String, SettingTranslation>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct SettingTranslation {
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub hint: Option<String>,
    /// Labels of a choice's options, by option value.
    #[serde(default)]
    pub options: BTreeMap<String, String>,
}

/// Built-in catalogue keys and prefixes a package may not take.
const RESERVED: [&str; 3] = ["juniper", "theme-", "builtin"];

/// The glyphs a page may use as its sidebar icon (`controls::Glyph`).
pub const PAGE_ICONS: [&str; 14] = [
    "note", "star", "home", "browse", "library", "album", "artist", "playlist", "history", "lyrics", "queue", "info",
    "stats", "scrobble",
];

pub(super) fn valid_id(id: &str) -> bool {
    (3..=64).contains(&id.len())
        && id.split(['.', '-']).all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit()))
        && !RESERVED.iter().any(|reserved| id.starts_with(reserved))
}

fn valid_version(version: &str) -> bool {
    let (core, pre) = version.split_once('-').unwrap_or((version, ""));
    let parts = core.split('.').collect::<Vec<_>>();
    parts.len() == 3
        && parts.iter().all(|part| !part.is_empty() && part.len() <= 9 && part.bytes().all(|byte| byte.is_ascii_digit()))
        && pre.len() <= 32
        && pre.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'.')
}

/// `YYYY-MM-DD` as the catalogue's (year, month, day).
pub(in crate::desktop) fn parse_date(date: &str) -> Option<(u16, u8, u8)> {
    let mut parts = date.split('-');
    let year = parts.next()?.parse::<u16>().ok().filter(|year| (2000..=2999).contains(year))?;
    let month = parts.next()?.parse::<u8>().ok().filter(|month| (1..=12).contains(month))?;
    let day = parts.next()?.parse::<u8>().ok().filter(|day| (1..=31).contains(day))?;
    parts.next().is_none().then_some((year, month, day))
}

/// A path inside the package: relative, without `..`, drive letters or backslashes.
pub(super) fn valid_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 128
        && !path.contains('\\')
        && !path.contains(':')
        && !path.starts_with('/')
        && path.split('/').all(|part| !part.is_empty() && part != "." && part != "..")
}

fn short(text: &str, max: usize) -> bool {
    !text.trim().is_empty() && text.chars().count() <= max && !text.chars().any(char::is_control)
}

/// Text the current interface language shows for a package.
impl Manifest {
    fn translation(&self) -> Option<&Translation> {
        self.translations.get(crate::i18n::current().code())
    }

    pub fn display_name(&self) -> &str {
        self.translation().and_then(|text| text.name.as_deref()).unwrap_or(&self.name)
    }

    pub fn display_description(&self) -> &str {
        self.translation().and_then(|text| text.description.as_deref()).unwrap_or(&self.description)
    }

    pub fn display_tags(&self) -> &[String] {
        self.translation().and_then(|text| text.tags.as_deref()).unwrap_or(&self.tags)
    }

    pub fn display_note(&self) -> Option<&str> {
        self.translation().and_then(|text| text.note.as_deref()).or(self.note.as_deref())
    }

    /// The page's title, or the package's name without a page.
    pub fn page_title(&self) -> &str {
        match &self.contributes.page {
            Some(page) => self.translation().and_then(|text| text.page_title.as_deref()).unwrap_or(&page.title),
            None => self.display_name(),
        }
    }

    pub fn menu_label<'a>(&'a self, item: &'a MenuContribution) -> &'a str {
        self.translation().and_then(|text| text.menu.get(&item.id)).map_or(&item.label, String::as_str)
    }

    fn setting_translation(&self, setting: &Setting) -> Option<&SettingTranslation> {
        self.translation().and_then(|text| text.settings.get(&setting.key))
    }

    pub fn setting_label<'a>(&'a self, setting: &'a Setting) -> &'a str {
        self.setting_translation(setting).and_then(|text| text.label.as_deref()).unwrap_or(&setting.label)
    }

    pub fn setting_hint<'a>(&'a self, setting: &'a Setting) -> &'a str {
        self.setting_translation(setting).and_then(|text| text.hint.as_deref()).unwrap_or(&setting.hint)
    }

    pub fn option_label<'a>(&'a self, setting: &'a Setting, option: &'a ChoiceOption) -> &'a str {
        self.setting_translation(setting).and_then(|text| text.options.get(&option.value)).map_or(&option.label, String::as_str)
    }
}

impl Manifest {
    /// Reads and checks a manifest: a package that fails is listed with the reason and never runs.
    pub fn parse(json: &str) -> Result<Self, String> {
        let manifest: Self = serde_json::from_str(json).map_err(|error| format!("plugin.json: {error}"))?;
        if !valid_id(&manifest.id) {
            return Err(tf("недопустимый id «{}»: латиница в нижнем регистре, цифры, точки и дефисы, 3–64 символа", &[&manifest.id]));
        }
        manifest.check()?;
        Ok(manifest)
    }

    /// A package bundled with Juniper: checked like any other, but it may take the reserved ids
    /// (`theme-...`) of the catalogue.
    pub(super) fn parse_bundled(json: &str) -> Result<Self, String> {
        let manifest: Self = serde_json::from_str(json).map_err(|error| format!("plugin.json: {error}"))?;
        manifest.check()?;
        Ok(manifest)
    }

    pub fn has(&self, feature: Feature) -> bool {
        self.contributes.features.contains(&feature)
    }

    fn check(&self) -> Result<(), String> {
        if self.api == 0 || self.api > API_VERSION {
            return Err(tf("нужна версия API {}, Juniper поддерживает {}", &[&self.api, &API_VERSION]));
        }
        if !(3..=64).contains(&self.id.len()) {
            return Err(tf("недопустимый id «{}»", &[&self.id]));
        }
        if !valid_version(&self.version) {
            return Err(tf("версия «{}» не в формате 1.2.3", &[&self.version]));
        }
        if !short(&self.name, 48) || !short(&self.author, 48) {
            return Err(t("имя и автор — от 1 до 48 символов").into());
        }
        if self.description.chars().count() > 240 || self.description.chars().any(char::is_control) {
            return Err(t("описание длиннее 240 символов").into());
        }
        if let Some(note) = &self.note
            && (note.chars().count() > 160 || note.chars().any(char::is_control))
        {
            return Err(t("note длиннее 160 символов").into());
        }
        if self.tags.len() > 5 || !self.tags.iter().all(|tag| short(tag, 20)) {
            return Err(t("не больше 5 тегов по 20 символов").into());
        }
        if let Some(homepage) = &self.homepage
            && (!homepage.starts_with("https://") || homepage.len() > 200 || homepage.chars().any(|c| c.is_whitespace() || c.is_control()))
        {
            return Err(t("homepage должен быть адресом https://").into());
        }
        if let Some(updated) = &self.updated
            && parse_date(updated).is_none()
        {
            return Err(tf("дата «{}» не в формате ГГГГ-ММ-ДД", &[&updated]));
        }
        let files = self.preview.iter().chain(&self.main).chain(&self.styles).chain(self.theme.iter().flat_map(|theme| &theme.css));
        for file in files {
            if !valid_path(file) {
                return Err(tf("путь «{}» должен вести внутрь пакета", &[&file]));
            }
        }
        if self.styles.len() > 8 {
            return Err(t("не больше 8 таблиц стилей").into());
        }
        match self.kind {
            Kind::Theme => {
                let Some(theme) = &self.theme else {
                    return Err(t("у темы нет раздела theme").into());
                };
                if self.main.is_some() || !self.styles.is_empty() || !self.permissions.is_empty() || !self.settings.is_empty() {
                    return Err(t("тема состоит только из раздела theme: без main, styles, permissions и settings").into());
                }
                if self.contributes.page.is_some() || !self.contributes.menu.is_empty() || !self.contributes.features.is_empty() {
                    return Err(t("тема ничего не добавляет в интерфейс").into());
                }
                for (token, value) in &theme.tokens {
                    super::sandbox::check_token(token, value)?;
                }
                for (key, value) in theme.scheme.iter().chain(&theme.light_scheme) {
                    check_scheme_color(key, value)?;
                }
                if theme.scheme.len() > 64 || theme.light_scheme.len() > 64 {
                    return Err(t("в схеме не больше 64 цветов").into());
                }
                if !theme.light_scheme.is_empty() && theme.appearance != Appearance::Follow {
                    return Err(t("light-scheme нужна только теме с appearance: follow").into());
                }
            }
            Kind::Extension => {
                if self.theme.is_some() {
                    return Err(t("раздел theme есть только у тем").into());
                }
            }
        }
        self.check_settings()?;
        self.check_network()?;
        self.check_translations()?;
        if let Some(page) = &self.contributes.page {
            if !short(&page.title, 32) {
                return Err(t("название страницы — от 1 до 32 символов").into());
            }
            if !PAGE_ICONS.contains(&page.icon.as_str()) {
                return Err(tf("значок «{}» не из списка: {}", &[&page.icon, &PAGE_ICONS.join(", ")]));
            }
            page.view.check()?;
        }
        for (index, feature) in self.contributes.features.iter().enumerate() {
            if self.contributes.features[..index].contains(feature) {
                return Err(tf("возможность «{}» повторяется", &[&feature.key()]));
            }
            if let Some(group) = feature.group()
                && self.contributes.features[..index].iter().any(|other| other.group() == Some(group))
            {
                return Err(tf("возможности одной группы ({}) не включаются вместе", &[&group]));
            }
        }
        if self.contributes.menu.len() > 4 {
            return Err(t("не больше 4 пунктов меню").into());
        }
        for (index, item) in self.contributes.menu.iter().enumerate() {
            if !valid_key(&item.id) || !short(&item.label, 40) {
                return Err(tf("пункт меню «{}»: id из латиницы, подпись до 40 символов", &[&item.id]));
            }
            if self.contributes.menu[..index].iter().any(|other| other.id == item.id) {
                return Err(tf("пункт меню «{}» повторяется", &[&item.id]));
            }
        }
        Ok(())
    }

    fn check_settings(&self) -> Result<(), String> {
        if self.settings.len() > 24 {
            return Err(t("не больше 24 настроек").into());
        }
        for (index, setting) in self.settings.iter().enumerate() {
            let name = &setting.key;
            if !valid_key(name) || !short(&setting.label, 60) || setting.hint.chars().count() > 160 {
                return Err(tf("настройка «{}»: ключ из латиницы, подпись до 60 символов", &[&name]));
            }
            if self.settings[..index].iter().any(|other| other.key == *name) {
                return Err(tf("настройка «{}» повторяется", &[&name]));
            }
            match &setting.kind {
                SettingKind::Choice { options, default } => {
                    if options.is_empty() || options.len() > 12 || !options.iter().any(|option| option.value == *default) {
                        return Err(tf("настройка «{}»: от 1 до 12 вариантов, значение по умолчанию среди них", &[&name]));
                    }
                    if !options.iter().all(|option| short(&option.label, 40) && short(&option.value, 40)) {
                        return Err(tf("настройка «{}»: подписи вариантов до 40 символов", &[&name]));
                    }
                }
                SettingKind::Number { min, max, step, default } => {
                    if !(min.is_finite() && max.is_finite() && step.is_finite() && min < max && *step >= 0.0 && (min..=max).contains(&default)) {
                        return Err(tf("настройка «{}»: min < max, default между ними", &[&name]));
                    }
                }
                SettingKind::Text { default, max_length } => {
                    if *max_length == 0 || *max_length > 2000 || default.chars().count() > *max_length {
                        return Err(tf("настройка «{}»: max-length от 1 до 2000", &[&name]));
                    }
                }
                SettingKind::Secret { max_length } => {
                    if *max_length == 0 || *max_length > 2000 {
                        return Err(tf("настройка «{}»: max-length от 1 до 2000", &[&name]));
                    }
                }
                SettingKind::Toggle { .. } => {}
            }
        }
        Ok(())
    }

    /// Translations follow the limits of the text they replace and name only settings,
    /// options and menu items the package has.
    fn check_translations(&self) -> Result<(), String> {
        if self.translations.len() > 16 {
            return Err(t("не больше 16 переводов").into());
        }
        for (code, text) in &self.translations {
            let fail = |what: &dyn std::fmt::Display| Err(tf("перевод «{}»: {}", &[&code, what]));
            if !(2..=8).contains(&code.len()) || !code.bytes().all(|byte| byte.is_ascii_lowercase() || byte == b'-') {
                return fail(&t("код языка из строчной латиницы, например en"));
            }
            if text.name.as_deref().is_some_and(|name| !short(name, 48)) {
                return fail(&t("имя — от 1 до 48 символов"));
            }
            if text.description.as_deref().is_some_and(|text| text.chars().count() > 240 || text.chars().any(char::is_control)) {
                return fail(&t("описание длиннее 240 символов"));
            }
            if text.note.as_deref().is_some_and(|note| note.chars().count() > 160 || note.chars().any(char::is_control)) {
                return fail(&t("note длиннее 160 символов"));
            }
            if text.tags.as_ref().is_some_and(|tags| tags.len() > 5 || !tags.iter().all(|tag| short(tag, 20))) {
                return fail(&t("не больше 5 тегов по 20 символов"));
            }
            if let Some(title) = &text.page_title
                && (self.contributes.page.is_none() || !short(title, 32))
            {
                return fail(&t("название страницы — от 1 до 32 символов, и только у пакета со страницей"));
            }
            for (id, label) in &text.menu {
                if !self.contributes.menu.iter().any(|item| item.id == *id) || !short(label, 40) {
                    return fail(&tf("пункт меню «{}»: такого нет или подпись длиннее 40 символов", &[&id]));
                }
            }
            for (key, setting) in &text.settings {
                let Some(base) = self.settings.iter().find(|base| base.key == *key) else {
                    return fail(&tf("настройки «{}» нет в пакете", &[&key]));
                };
                if setting.label.as_deref().is_some_and(|label| !short(label, 60))
                    || setting.hint.as_deref().is_some_and(|hint| hint.chars().count() > 160)
                {
                    return fail(&tf("настройка «{}»: подпись до 60 символов, подсказка до 160", &[&key]));
                }
                for (value, label) in &setting.options {
                    let known = matches!(&base.kind, SettingKind::Choice { options, .. } if options.iter().any(|option| option.value == *value));
                    if !known || !short(label, 40) {
                        return fail(&tf("настройка «{}»: варианта «{}» нет или подпись длиннее 40 символов", &[&key, &value]));
                    }
                }
            }
        }
        Ok(())
    }

    fn check_network(&self) -> Result<(), String> {
        if self.allows(Permission::Network) == self.network.is_empty() {
            return Err(t("разрешению network нужен список сайтов network, а списку — разрешение").into());
        }
        if self.network.len() > super::network::MAX_HOSTS {
            return Err(tf("в network не больше {} сайтов", &[&super::network::MAX_HOSTS]));
        }
        for (index, host) in self.network.iter().enumerate() {
            if !super::network::valid_pattern(host) {
                return Err(tf("сайт «{}» в network: имя сайта в нижнем регистре или *.сайт, без схемы, порта и IP", &[&host]));
            }
            if self.network[..index].contains(host) {
                return Err(tf("сайт «{}» в network повторяется", &[&host]));
            }
        }
        Ok(())
    }

    pub fn allows(&self, permission: Permission) -> bool {
        self.permissions.contains(&permission)
    }
}

/// A colour of a Spicetify scheme: a key like `main` or `button-active`, and `#rrggbb`.
fn check_scheme_color(key: &str, value: &str) -> Result<(), String> {
    let key_ok = (1..=32).contains(&key.len()) && key.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-');
    let hex = value.strip_prefix('#').unwrap_or("");
    if !key_ok || hex.len() != 6 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(tf("цвет схемы «{}: {}»: ключ из латиницы и цвет #rrggbb", &[&key, &value]));
    }
    Ok(())
}

/// Keys of settings, menu items and actions: `[a-z0-9_-]`, up to 40 characters.
pub(super) fn valid_key(key: &str) -> bool {
    (1..=40).contains(&key.len()) && key.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-' || byte == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINIMAL: &str = r#"{"api":1,"id":"dev.example.hello","kind":"extension","name":"Hello","version":"1.0.0","author":"Dev"}"#;

    #[test]
    fn translations_replace_the_text_of_their_language() {
        use crate::i18n::{Language, tests::with};
        let json = r#"{"api":1,"id":"dev.example.hello","kind":"extension","name":"Привет","version":"1.0.0","author":"Dev",
            "description":"Здоровается","tags":["тест"],"note":"Заметка",
            "settings":[{"key":"mode","label":"Режим","hint":"Как","type":"choice","default":"a","options":[{"value":"a","label":"Первый"}]}],
            "contributes":{"page":{"title":"Страница","view":{"type":"text","text":"x"}},"menu":[{"id":"go","label":"Пойти","where":"track"}]},
            "translations":{"en":{"name":"Hello","description":"Says hello","tags":["test"],"page-title":"Page",
                "menu":{"go":"Go"},"settings":{"mode":{"label":"Mode","options":{"a":"First"}}}}}}"#;
        let manifest = Manifest::parse(json).unwrap();
        let setting = &manifest.settings[0];
        let SettingKind::Choice { options, .. } = &setting.kind else { panic!() };
        let text = |manifest: &Manifest| {
            (manifest.display_name().to_owned(), manifest.display_description().to_owned(), manifest.display_tags().to_vec(),
             manifest.display_note().map(str::to_owned), manifest.page_title().to_owned(),
             manifest.menu_label(&manifest.contributes.menu[0]).to_owned(), manifest.setting_label(setting).to_owned(),
             manifest.setting_hint(setting).to_owned(), manifest.option_label(setting, &options[0]).to_owned())
        };
        assert_eq!(text(&manifest).0, "Привет");
        assert_eq!(text(&manifest).4, "Страница");
        let english = with(Language::English, || text(&manifest));
        assert_eq!(english, (
            "Hello".to_owned(), "Says hello".to_owned(), vec!["test".to_owned()], Some("Заметка".to_owned()), "Page".to_owned(),
            "Go".to_owned(), "Mode".to_owned(), "Как".to_owned(), "First".to_owned(),
        ), "missing fields fall back to the base text");

        for (bad, why) in [
            (r#""translations":{"EN":{}}"#, "code"),
            (r#""translations":{"en":{"name":""}}"#, "name"),
            (r#""translations":{"en":{"page-title":"Page"}}"#, "no page"),
            (r#""translations":{"en":{"menu":{"nope":"No"}}}"#, "menu"),
            (r#""translations":{"en":{"settings":{"nope":{"label":"No"}}}}"#, "setting"),
            (r#""translations":{"en":{"unknown":"x"}}"#, "field"),
        ] {
            let json = format!(r#"{{"api":1,"id":"dev.example.hello","kind":"extension","name":"Hello","version":"1.0.0","author":"Dev",{bad}}}"#);
            assert!(Manifest::parse(&json).is_err(), "{why}");
        }
    }

    #[test]
    fn a_minimal_extension_parses() {
        let manifest = Manifest::parse(MINIMAL).unwrap();
        assert_eq!(manifest.id, "dev.example.hello");
        assert_eq!(manifest.kind, Kind::Extension);
        assert!(manifest.permissions.is_empty() && manifest.main.is_none());
    }

    fn with(field: &str) -> String {
        MINIMAL.replacen('}', &format!(",{field}}}"), 1)
    }

    #[test]
    fn mistakes_are_refused_with_a_reason() {
        let cases = [
            MINIMAL.replace("\"api\":1", "\"api\":2"),
            MINIMAL.replace("dev.example.hello", "Dev Example"),
            MINIMAL.replace("dev.example.hello", "juniper.core"),
            MINIMAL.replace("dev.example.hello", "theme-nord-dark"),
            MINIMAL.replace("1.0.0", "1.0"),
            with(r#""permissions":["tokens"]"#),
            with(r#""permision":["lyrics"]"#),
            with(r#""main":"../evil.wasm""#),
            with(r#""main":"C:/evil.wasm""#),
            with(r#""styles":["/etc/passwd"]"#),
            with(r#""homepage":"http://example.com""#),
            with(r#""updated":"2026-13-01""#),
            with(r#""theme":{"tokens":{}}"#),
            MINIMAL.replace("extension", "theme"),
            with(r#""settings":[{"key":"a","label":"A","type":"choice","options":[{"value":"x","label":"X"}],"default":"y"}]"#),
            with(r#""settings":[{"key":"a","label":"A","type":"toggle"},{"key":"a","label":"B","type":"toggle"}]"#),
            with(r#""contributes":{"page":{"title":"P","icon":"rocket","view":{"type":"text","text":"x"}}}"#),
            with(r#""permissions":["network"]"#),
            with(r#""network":["api.example.com"]"#),
            with(r#""permissions":["network"],"network":["127.0.0.1"]"#),
            with(r#""permissions":["network"],"network":["localhost"]"#),
            with(r#""permissions":["network"],"network":["https://api.example.com"]"#),
            with(r#""permissions":["network"],"network":["api.example.com:8443"]"#),
            with(r#""permissions":["network"],"network":["*.com"]"#),
            with(r#""permissions":["network"],"network":["a.example.com","a.example.com"]"#),
            with(r#""settings":[{"key":"k","label":"K","type":"secret","default":"x"}]"#),
            with(r#""settings":[{"key":"k","label":"K","type":"secret","max-length":0}]"#),
        ];
        for case in cases {
            assert!(Manifest::parse(&case).is_err(), "accepted {case}");
        }
    }

    #[test]
    fn a_theme_only_carries_its_theme() {
        let theme = r##"{"api":1,"id":"dev.example.rose","kind":"theme","name":"Rose","version":"0.1.0","author":"Dev",
            "theme":{"appearance":"light","tokens":{"accent":"#e0457b","bg":"rgb(255 240 244)"},"css":"theme.css"}}"##;
        let manifest = Manifest::parse(theme).unwrap();
        assert_eq!(manifest.theme.as_ref().unwrap().appearance, Appearance::Light);
        for extra in [r#""main":"a.wasm""#, r#""permissions":["lyrics"]"#, r#""styles":["a.css"]"#] {
            let bad = theme.replacen("\"theme\":", &format!("{extra},\"theme\":"), 1);
            assert!(Manifest::parse(&bad).is_err(), "{extra}");
        }
        let token = theme.replace("rgb(255 240 244)", "red;} body{display:none");
        assert!(Manifest::parse(&token).is_err());
        let unknown = theme.replace("\"bg\"", "\"user-accent\"");
        assert!(Manifest::parse(&unknown).is_err());
    }

    #[test]
    fn settings_values_are_normalized() {
        let manifest = Manifest::parse(&with(
            r#""settings":[
                {"key":"on","label":"On","type":"toggle","default":true},
                {"key":"mode","label":"Mode","type":"choice","options":[{"value":"a","label":"A"},{"value":"b","label":"B"}],"default":"a"},
                {"key":"name","label":"Name","type":"text","max-length":3},
                {"key":"size","label":"Size","type":"number","min":10,"max":20,"step":2,"default":12}]"#,
        ))
        .unwrap();
        let [on, mode, name, size] = &manifest.settings[..] else { panic!() };
        use serde_json::json;
        assert_eq!(on.normalize(None), json!(true));
        assert_eq!(on.normalize(Some(&json!("yes"))), json!(true));
        assert_eq!(mode.normalize(Some(&json!("b"))), json!("b"));
        assert_eq!(mode.normalize(Some(&json!("c"))), json!("a"));
        assert_eq!(name.normalize(Some(&json!("abcdef"))), json!("abc"));
        assert_eq!(size.normalize(Some(&json!(15.2))), json!(16.0));
        assert_eq!(size.normalize(Some(&json!(99))), json!(20.0));
    }

    #[test]
    fn network_hosts_and_secrets() {
        let manifest = Manifest::parse(&with(
            r#""permissions":["network"],"network":["ws.audioscrobbler.com","*.last.fm"],
               "settings":[{"key":"secret","label":"Secret","type":"secret","max-length":4}]"#,
        ))
        .unwrap();
        assert!(manifest.allows(Permission::Network));
        assert_eq!(manifest.network, ["ws.audioscrobbler.com", "*.last.fm"]);
        let secret = &manifest.settings[0];
        assert_eq!(secret.normalize(None), serde_json::json!(""));
        assert_eq!(secret.normalize(Some(&serde_json::json!("abcdef"))), serde_json::json!("abcd"));
        let theme = r##"{"api":1,"id":"dev.example.rose","kind":"theme","name":"Rose","version":"0.1.0","author":"Dev",
            "network":["api.example.com"],"theme":{"tokens":{}}}"##;
        assert!(Manifest::parse(theme).is_err());
    }

    #[test]
    fn dates_and_paths() {
        assert_eq!(parse_date("2026-12-06"), Some((2026, 12, 6)));
        assert_eq!(parse_date("2026-12-06-1"), None);
        assert!(valid_path("css/theme.css") && !valid_path("css/../x") && !valid_path("a\\b") && !valid_path(""));
    }
}
