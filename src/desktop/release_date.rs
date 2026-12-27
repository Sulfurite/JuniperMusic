//! Beautiful Release Date: when the playing song came out, how old it is, its release type,
//! label and explicit mark, next to the song name, the artist or in a floating pill.
//!
//! A port of GamerNation12/spicetify-extensions `beautiful-release-date`
//! (8ee3121b60203beed4481e36e3dc34d995d66276, MIT, see assets/third-party/release-date).
//! Spotify's album metadata becomes the Apple Music song and its album; the upstream
//! iTunes Search heuristic for the original date runs on the catalog search. Spotify's
//! popularity score and audio features have no Apple Music counterpart and are left out.

use super::{
    Ui,
    controls::{Dropdown, DropdownOption},
    player::Player,
    preferences::{SettingRow, Switch},
};
use crate::{
    i18n::{n_, t, tn},
    catalog::Catalog,
    engine::Command,
    model::{
        LyricsStyle, ReleaseDateColor, ReleaseDateFormat, ReleaseDatePosition,
        ReleaseDateSeparator, ReleaseDateSettings, ReleaseDateSize, ReleaseDateWeight, Track,
    },
};
use dioxus::{
    html::{input_data::MouseButton, point_interaction::PointerInteraction},
    prelude::*,
};
use serde::{Deserialize, Serialize};
use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
    sync::{Arc, LazyLock, Mutex},
};

const NAME: &str = "Beautiful Release Date";
/// Upstream keeps the details of the last 100 songs.
const CACHE_MAX: usize = 100;
const REFRESH_ICON: &str = "M12 4V1L8 5l4 4V6c3.3 0 6 2.7 6 6 0 1-.3 2-.7 2.8l1.5 1.5c.7-1.3 1.2-2.8 1.2-4.3 0-5-4-9-9-9zM6 12c0-1 .3-2 .7-2.8L5.2 7.7C4.5 9 4 10.5 4 12c0 5 4 9 9 9v-3l4 4-4 4v-3c-3.3 0-6-2.7-6-6z";

/// The settings dialog that a click on the date opens, as upstream's menu.
static DIALOG: GlobalSignal<bool> = Signal::global(|| false);

pub(super) fn dismiss() -> bool {
    if !*DIALOG.peek() { return false; }
    *DIALOG.write() = false;
    true
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum AlbumKind {
    #[default]
    Album,
    Single,
    Ep,
    Compilation,
}

impl AlbumKind {
    /// Apple Music marks singles and compilations; EPs and singles also end their name so.
    fn of(single: bool, compilation: bool, name: &str) -> Self {
        let name = name.trim_end();
        if compilation {
            Self::Compilation
        } else if name.ends_with("- EP") {
            Self::Ep
        } else if single || name.ends_with("- Single") {
            Self::Single
        } else {
            Self::Album
        }
    }

    /// Upstream upper-cases the badge with CSS; Blitz draws the text as given.
    fn badge(self) -> &'static str {
        match self {
            Self::Album => t("АЛЬБОМ"),
            Self::Single => t("СИНГЛ"),
            Self::Ep => "EP",
            Self::Compilation => t("СБОРНИК"),
        }
    }
}

/// What the catalog adds to a song: the oldest release date found, the release type and label.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ReleaseInfo {
    #[serde(default)]
    pub date: String,
    #[serde(default)]
    pub kind: AlbumKind,
    #[serde(default)]
    pub label: String,
    /// The song lookup failed: kept for this session only, as upstream does.
    #[serde(skip)]
    pub failed: bool,
}

/// A release date with the precision Apple Music gives it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Day {
    year: i32,
    month: Option<u8>,
    day: Option<u8>,
}

impl Day {
    /// `YYYY`, `YYYY-MM` or `YYYY-MM-DD`, with anything after the day ignored.
    fn parse(raw: &str) -> Option<Self> {
        let mut parts = raw.trim().get(..10.min(raw.trim().len()))?.split('-');
        let year = parts.next()?.parse::<i32>().ok().filter(|year| (1..=9999).contains(year))?;
        let month = match parts.next() {
            Some(month) => Some(month.parse::<u8>().ok().filter(|month| (1..=12).contains(month))?),
            None => None,
        };
        let day = match parts.next().filter(|_| month.is_some()) {
            Some(day) => Some(day.parse::<u8>().ok().filter(|day| (1..=31).contains(day))?),
            None => None,
        };
        Some(Self { year, month, day })
    }

    /// Upstream fills a missing month or day with 1, as `new Date(y, (m || 1) - 1, d || 1)`.
    fn month(self) -> u8 {
        self.month.unwrap_or(1)
    }

    fn day(self) -> u8 {
        self.day.unwrap_or(1)
    }

    /// Whether `self` is older than `other`; a vaguer date of the same year or month loses.
    fn older_than(self, other: Self) -> bool {
        let part = |a: Option<u8>, b: Option<u8>| match (a, b) {
            (Some(a), Some(b)) => a.cmp(&b),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        };
        self.year
            .cmp(&other.year)
            .then_with(|| part(self.month, other.month))
            .then_with(|| part(self.day, other.day))
            == Ordering::Less
    }
}

/// The oldest parseable date, in its original spelling.
fn oldest<'a>(dates: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    dates
        .into_iter()
        .filter_map(|raw| Some((raw, Day::parse(raw)?)))
        .reduce(|best, next| if next.1.older_than(best.1) { next } else { best })
        .map(|(raw, _)| raw)
}

fn format_date(day: Option<Day>, format: ReleaseDateFormat) -> String {
    let Some(day) = day else {
        return t("Дата неизвестна").into();
    };
    let (year, month, date) = (day.year, day.month(), day.day());
    match format {
        ReleaseDateFormat::DayMonthYear => format!("{date:02}-{month:02}-{year:04}"),
        ReleaseDateFormat::MonthDayYear => format!("{month:02}-{date:02}-{year:04}"),
        ReleaseDateFormat::YearMonthDay => format!("{year:04}-{month:02}-{date:02}"),
    }
}

/// «1 г.», «5 л.», «21 г.» (год / лет).
fn years_text(years: i32) -> String {
    tn(years.unsigned_abs().into(), "{n} г.|{n} г.|{n} л.")
}

fn months_text(months: i32) -> String {
    tn(months.unsigned_abs().into(), "{n} мес.")
}

/// Upstream's `computeAgeString` (`1y 6m`, `2y`, `0m`) in Russian; nothing for a future date.
fn age(day: Day, today: time::Date) -> Option<String> {
    let mut years = today.year() - day.year;
    let mut months = i32::from(u8::from(today.month())) - i32::from(day.month());
    if today.day() < day.day() {
        months -= 1;
    }
    if months < 0 {
        years -= 1;
        months += 12;
    }
    match years {
        ..0 => None,
        0 => Some(months_text(months)),
        _ if months > 0 => Some(format!("{} {}", years_text(years), months_text(months))),
        _ => Some(years_text(years)),
    }
}

/// The release day's month and day are today's. Upstream would also celebrate a year-only
/// date every 1 January; that needs the real day here.
fn anniversary(day: Day, today: time::Date) -> bool {
    day.month == Some(u8::from(today.month())) && day.day == Some(today.day()) && day.year < today.year()
}

/// Upstream drops the first bracket or dash part naming a remaster, live or other version,
/// then anything after « - », so the search finds the first release of the song.
fn search_title(title: &str) -> String {
    const WORDS: [&str; 8] = ["remaster", "live", "mono", "stereo", "version", "edit", "mix", "deluxe"];
    let lower = title.to_ascii_lowercase();
    let mut cleaned = title.to_owned();
    for (start, _) in lower.match_indices(['-', '(', '[']) {
        let rest = &lower[start + 1..];
        let Some(word_end) = (0..rest.len())
            .filter(|at| rest.is_char_boundary(*at))
            .find_map(|at| WORDS.iter().find(|word| rest[at..].starts_with(*word)).map(|word| at + word.len()))
        else {
            continue;
        };
        if let Some(close) = rest[word_end..].find([')', ']']) {
            let end = start + 1 + word_end + close + 1;
            cleaned = format!("{}{}", &title[..start], &title[end..]);
            break;
        }
    }
    let cleaned = cleaned.trim();
    cleaned.split_once(" - ").map_or(cleaned, |(head, _)| head.trim()).to_owned()
}

/// Upstream's match of a search result: each name contains the other, ignoring case.
fn same_song(title: &str, artist: &str, found_title: &str, found_artist: &str) -> bool {
    let contains = |a: &str, b: &str| {
        let (a, b) = (a.to_lowercase(), b.to_lowercase());
        a.contains(&b) || b.contains(&a)
    };
    contains(found_artist, artist) && contains(found_title, title)
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Songs {
    data: Vec<Song>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Song {
    attributes: SongAttributes,
    relationships: SongRelationships,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct SongAttributes {
    name: String,
    artist_name: String,
    release_date: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct SongRelationships {
    albums: Albums,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Albums {
    data: Vec<Album>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Album {
    attributes: AlbumAttributes,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct AlbumAttributes {
    name: String,
    release_date: String,
    record_label: String,
    is_single: bool,
    is_compilation: bool,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct SearchResponse {
    results: SearchResults,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct SearchResults {
    songs: Songs,
}

/// The song with its album, then a search for older releases of the same song.
fn release_info(track: &Track, song: Option<&Songs>, search: Option<&SearchResponse>) -> ReleaseInfo {
    let song = song.and_then(|songs| songs.data.first());
    let album = song.and_then(|song| song.relationships.albums.data.first()).map(|album| &album.attributes);
    let title = search_title(&track.title);
    let found = search.into_iter().flat_map(|search| &search.results.songs.data).filter(|found| {
        same_song(&title, &track.artist, &found.attributes.name, &found.attributes.artist_name)
    });
    let dates = [track.release_date.as_str()]
        .into_iter()
        .chain(song.map(|song| song.attributes.release_date.as_str()))
        .chain(album.map(|album| album.release_date.as_str()))
        .chain(found.map(|found| found.attributes.release_date.as_str()));
    ReleaseInfo {
        date: oldest(dates).unwrap_or_default().to_owned(),
        kind: album.map_or_else(
            || AlbumKind::of(false, false, &track.album),
            |album| {
                let name = if album.name.is_empty() { &track.album } else { &album.name };
                AlbumKind::of(album.is_single, album.is_compilation, name)
            },
        ),
        label: album.map(|album| album.record_label.trim().to_owned()).unwrap_or_default(),
        failed: song.is_none(),
    }
}

/// Runs in the engine for `Command::ReleaseInfo`.
pub(crate) async fn fetch(catalog: Arc<Catalog>, track: Track) -> ReleaseInfo {
    let store = if track.store.len() == 2 && track.store.bytes().all(|byte| byte.is_ascii_lowercase()) {
        track.store.clone()
    } else {
        catalog.store.clone()
    };
    let song = catalog
        .fetch::<Songs>(&["catalog", &store, "songs", &track.id], &[("include", "albums")])
        .await
        .ok();
    let title = search_title(&track.title);
    let search = if title.is_empty() || track.artist.trim().is_empty() {
        None
    } else {
        let term = format!("{title} {}", track.artist.trim());
        catalog
            .fetch::<SearchResponse>(
                &["catalog", &store, "search"],
                &[("term", &term), ("types", "songs"), ("limit", "15")],
            )
            .await
            .ok()
    };
    release_info(&track, song.as_ref(), search.as_ref())
}

/// Song details by song id, oldest first out, persisted like upstream's `brd_track_cache_v2`.
#[derive(Default)]
struct Cache {
    entries: HashMap<String, ReleaseInfo>,
    order: VecDeque<String>,
    pending: HashSet<String>,
    file: Option<PathBuf>,
}

static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(|| {
    let file = (!cfg!(test))
        .then(|| crate::model::settings_path().with_file_name("release-dates.json"));
    Mutex::new(Cache::open(file))
});
static WRITING: Mutex<()> = Mutex::new(());

impl Cache {
    fn open(file: Option<PathBuf>) -> Self {
        let mut cache = Self { file, ..Self::default() };
        let stored = cache
            .file
            .as_ref()
            .and_then(|file| std::fs::read(file).ok())
            .and_then(|bytes| serde_json::from_slice::<Vec<(String, ReleaseInfo)>>(&bytes).ok())
            .unwrap_or_default();
        for (id, info) in stored {
            cache.insert(id, info);
        }
        cache
    }

    fn insert(&mut self, id: String, info: ReleaseInfo) {
        if !self.entries.contains_key(&id) {
            if self.order.len() >= CACHE_MAX
                && let Some(first) = self.order.pop_front()
            {
                self.entries.remove(&first);
            }
            self.order.push_back(id.clone());
        }
        self.entries.insert(id, info);
    }

    fn remove(&mut self, id: &str) {
        self.entries.remove(id);
        self.order.retain(|entry| entry != id);
    }

    fn save(&self) {
        let Some(file) = self.file.clone() else {
            return;
        };
        let stored = self
            .order
            .iter()
            .filter_map(|id| Some((id, self.entries.get(id).filter(|info| !info.failed)?)))
            .collect::<Vec<_>>();
        let Ok(json) = serde_json::to_vec(&stored) else {
            return;
        };
        std::thread::spawn(move || {
            let _guard = WRITING.lock();
            let _ = std::fs::write(file, json);
        });
    }
}

/// The cached details of `track`, asking the engine for them once per song.
fn details(player: &Player, track: &Track) -> Option<ReleaseInfo> {
    if !track.in_catalog() {
        return None;
    }
    let mut cache = CACHE.lock().ok()?;
    if let Some(info) = cache.entries.get(&track.id) {
        return Some(info.clone());
    }
    if player.has_catalog() && cache.pending.insert(track.id.clone()) {
        player.send(Command::ReleaseInfo(track.clone()));
    }
    None
}

/// `Event::ReleaseInfo`: a failed lookup still settles the song until it is refreshed.
pub(super) fn receive(id: String, info: Option<ReleaseInfo>) {
    let Ok(mut cache) = CACHE.lock() else {
        return;
    };
    cache.pending.remove(&id);
    let info = info.unwrap_or(ReleaseInfo { failed: true, ..ReleaseInfo::default() });
    let failed = info.failed;
    cache.insert(id, info);
    if !failed {
        cache.save();
    }
}

/// The refresh button: forget the song so the next render asks again.
fn forget(id: &str) {
    if let Ok(mut cache) = CACHE.lock() {
        cache.remove(id);
        cache.pending.remove(id);
        cache.save();
    }
}

/// The text pieces upstream's `buildReleaseDateElement` puts together, in its order.
#[derive(Debug, PartialEq)]
struct Content {
    separator: Option<&'static str>,
    date: String,
    anniversary: bool,
    age: Option<String>,
    badge: Option<&'static str>,
    explicit: bool,
    label: Option<String>,
}

fn content(track: &Track, info: Option<&ReleaseInfo>, options: &ReleaseDateSettings, today: time::Date) -> Content {
    let dates = [info.map_or("", |info| info.date.as_str()), track.release_date.as_str()];
    let day = oldest(dates).or_else(|| oldest([track.year.as_str()])).and_then(Day::parse);
    let kind = info.filter(|info| !info.failed).map_or_else(|| AlbumKind::of(false, false, &track.album), |info| info.kind);
    Content {
        separator: match options.separator {
            ReleaseDateSeparator::Dot => Some("•"),
            ReleaseDateSeparator::Dash => Some("-"),
            ReleaseDateSeparator::Off => None,
        },
        date: format_date(day, options.format),
        anniversary: options.anniversary && day.is_some_and(|day| anniversary(day, today)),
        age: day.filter(|_| options.age).and_then(|day| age(day, today)),
        badge: options.album_badge.then(|| kind.badge()),
        explicit: options.explicit_badge && track.explicit,
        label: info
            .map(|info| info.label.clone())
            .filter(|label| options.label && !label.is_empty()),
    }
}

fn today() -> time::Date {
    time::OffsetDateTime::now_utc().date()
}

/// Upstream's preview data when nothing is playing.
fn sample() -> (Track, ReleaseInfo) {
    let track = Track { release_date: "2023-01-01".into(), explicit: true, ..Track::default() };
    let info = ReleaseInfo { date: "2023-01-01".into(), kind: AlbumKind::Album, label: "Mock Label".into(), failed: false };
    (track, info)
}

trait Choice: Copy + PartialEq + 'static {
    const ALL: &'static [Self];
    fn key(self) -> &'static str;
    fn label(self) -> &'static str;
}

macro_rules! choices {
    ($kind:ty { $($variant:ident => $key:literal, $label:expr;)* }) => {
        impl Choice for $kind {
            const ALL: &'static [Self] = &[$(<$kind>::$variant),*];
            fn key(self) -> &'static str { match self { $(<$kind>::$variant => $key),* } }
            fn label(self) -> &'static str { t(match self { $(<$kind>::$variant => $label),* }) }
        }
    };
}

choices!(ReleaseDatePosition {
    SongName => "song", n_("Название трека");
    Artist => "artist", n_("Артист");
    Pill => "pill", n_("Плавающая капсула");
});
choices!(ReleaseDateFormat {
    DayMonthYear => "dmy", n_("ДД-ММ-ГГГГ");
    MonthDayYear => "mdy", n_("ММ-ДД-ГГГГ");
    YearMonthDay => "ymd", n_("ГГГГ-ММ-ДД");
});
choices!(ReleaseDateSeparator {
    Dot => "dot", n_("Точка (•)");
    Dash => "dash", n_("Тире (-)");
    Off => "none", n_("Нет");
});
choices!(ReleaseDateColor {
    Default => "default", n_("По умолчанию");
    Text => "text", n_("Цвет текста");
    Subtext => "subtext", n_("Второстепенный текст");
    Accent => "accent", n_("Акцент");
    AccentText => "accent-text", n_("Активный акцент");
    White => "white", n_("Белый");
    Green => "green", n_("Зелёный");
    Blue => "blue", n_("Голубой");
    Red => "red", n_("Красный");
});
choices!(ReleaseDateSize {
    Small => "small", n_("Мелкий");
    Default => "default", n_("Обычный");
    Large => "large", n_("Крупный");
});
choices!(ReleaseDateWeight {
    Normal => "400", n_("Обычный");
    SemiBold => "600", n_("Полужирный");
    Black => "900", n_("Очень жирный");
});

fn color(color: ReleaseDateColor) -> Option<&'static str> {
    match color {
        ReleaseDateColor::Default => None,
        ReleaseDateColor::Text => Some("var(--text)"),
        ReleaseDateColor::Subtext => Some("var(--muted)"),
        ReleaseDateColor::Accent => Some("var(--accent)"),
        ReleaseDateColor::AccentText => Some("var(--accent-text)"),
        ReleaseDateColor::White => Some("#ffffff"),
        ReleaseDateColor::Green => Some("#1ed760"),
        ReleaseDateColor::Blue => Some("#60cdff"),
        ReleaseDateColor::Red => Some("#ff5e5e"),
    }
}

/// Upstream's 0.65, 0.75 and 0.9 rem.
fn font_size(size: ReleaseDateSize) -> &'static str {
    match size {
        ReleaseDateSize::Small => "10.4px",
        ReleaseDateSize::Default => "12px",
        ReleaseDateSize::Large => "14.4px",
    }
}

/// Where a [`ReleaseDate`] sits; each is shown only for its position setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Placement {
    SongName,
    Artist,
    Pill,
    /// The fullscreen lyrics with the Spicy Lyrics style.
    Lyrics,
    /// The settings' live preview, with the sample data when nothing plays.
    Preview,
}

fn stop_window_drag(event: MouseEvent) {
    if event.trigger_button() == Some(MouseButton::Primary) {
        event.stop_propagation();
    }
}

#[component]
pub(super) fn ReleaseDate(placement: Placement) -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.playback.read();
    let player = ui.player.peek();
    let settings = &player.settings;
    let extensions = &settings.extensions;
    let options = &extensions.release_date_options;
    let on = extensions.release_date && !settings.mini;
    let shown = match placement {
        Placement::SongName => on && options.position == ReleaseDatePosition::SongName,
        Placement::Artist => on && options.position == ReleaseDatePosition::Artist,
        Placement::Pill => on && options.position == ReleaseDatePosition::Pill,
        Placement::Lyrics => on && options.lyrics_fullscreen && extensions.lyrics_style == LyricsStyle::Spicy,
        Placement::Preview => true,
    };
    if !shown {
        return rsx! {};
    }
    let (track, info) = match settings.queue.current.clone() {
        Some(track) => {
            let info = details(&player, &track);
            (track, info)
        }
        None if placement == Placement::Preview => {
            let (track, info) = sample();
            (track, Some(info))
        }
        None => return rsx! {},
    };
    let text = content(&track, info.as_ref(), options, today());
    let pill = placement == Placement::Pill
        || (placement == Placement::Preview && options.position == ReleaseDatePosition::Pill);
    let live = placement != Placement::Preview;
    let refresh = options.refresh_button;
    let class = match placement {
        _ if pill => "release-date release-date-pill",
        Placement::Lyrics => "release-date release-date-lyrics",
        _ => "release-date",
    };
    let style = format!(
        "font-size: {}; font-weight: {};",
        font_size(options.size),
        options.weight.key()
    );
    let link_style = color(options.color)
        .filter(|_| !text.anniversary)
        .map(|color| format!("color: {color};"));
    let id = track.id.clone();
    drop(player);
    let body = rsx! {
        span { class, style, "data-placement": format!("{placement:?}").to_lowercase(),
            if let Some(separator) = text.separator.filter(|_| !pill) {
                span { class: "release-date-separator", "aria-hidden": "true", "{separator}" }
            }
            if live {
                button { class: "release-date-link", style: link_style.clone(),
                    "data-anniversary": text.anniversary.then_some("true"),
                    title: t("Настройки Beautiful Release Date"),
                    onmousedown: stop_window_drag,
                    onclick: move |event| {
                        event.stop_propagation();
                        let open = *DIALOG.peek();
                        *DIALOG.write() = !open;
                    },
                    "{text.date}"
                }
            } else {
                span { class: "release-date-link", style: link_style.clone(),
                    "data-anniversary": text.anniversary.then_some("true"),
                    "{text.date}"
                }
            }
            if let Some(age) = &text.age { span { class: "release-date-age", "({age})" } }
            if let Some(badge) = text.badge { span { class: "release-date-badge", "{badge}" } }
            if text.explicit { span { class: "release-date-explicit", title: t("Ненормативная лексика"), "E" } }
            if let Some(label) = &text.label {
                span { class: "release-date-label",
                    svg { class: "release-date-icon", view_box: "0 0 24 24", "aria-hidden": "true",
                        circle { cx: "12", cy: "12", r: "10", fill: "none", stroke: "currentColor", stroke_width: "2" }
                        circle { cx: "12", cy: "12", r: "3", fill: "none", stroke: "currentColor", stroke_width: "2" }
                    }
                    span { "{label}" }
                }
            }
            if refresh && live {
                button { class: "release-date-refresh", title: t("Обновить дату и данные трека"),
                    "aria-label": t("Обновить дату релиза"),
                    onmousedown: stop_window_drag,
                    onclick: move |event| {
                        event.stop_propagation();
                        forget(&id);
                        ui.update(|p| p.notice(t("Обновляем данные трека…")));
                    },
                    svg { class: "release-date-icon", view_box: "0 0 24 24", "aria-hidden": "true",
                        path { d: REFRESH_ICON, fill: "currentColor" }
                    }
                }
            } else if refresh {
                span { class: "release-date-refresh",
                    svg { class: "release-date-icon", view_box: "0 0 24 24", "aria-hidden": "true",
                        path { d: REFRESH_ICON, fill: "currentColor" }
                    }
                }
            }
        }
    };
    // The floating pill is centred under the song card by a full-width, click-through row,
    // so it keeps the width of its content.
    if placement == Placement::Pill {
        rsx! { div { class: "release-date-pill-slot", div { class: "release-date-pill-reach", {body} } } }
    } else {
        body
    }
}

fn choice<T: Choice>(
    ui: Ui,
    label: &'static str,
    value: T,
    set: fn(&mut ReleaseDateSettings, T),
) -> Element {
    rsx! {
        SettingRow { label, dropdown: true,
            Dropdown { label, value: value.key(),
                options: T::ALL.iter().map(|item| DropdownOption::new(item.key(), item.label())).collect(),
                change: move |key: String| {
                    if let Some(item) = T::ALL.iter().copied().find(|item| item.key() == key) {
                        ui.settings(|s| set(&mut s.extensions.release_date_options, item));
                    }
                },
            }
        }
    }
}

fn toggle(ui: Ui, label: &'static str, checked: bool, set: fn(&mut ReleaseDateSettings, bool)) -> Element {
    rsx! {
        Switch { label, checked, change: move |checked| ui.settings(|s| set(&mut s.extensions.release_date_options, checked)) }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Layout,
    Style,
    Data,
}

impl Tab {
    const ALL: [Self; 3] = [Self::Layout, Self::Style, Self::Data];

    fn label(self) -> &'static str {
        match self {
            Self::Layout => t("Расположение"),
            Self::Style => t("Стиль"),
            Self::Data => t("Данные"),
        }
    }
}

/// Upstream's settings menu: a live preview over the Layout, Style and Analytics tabs.
#[component]
pub(super) fn Options() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let options = ui.player.peek().settings.extensions.release_date_options.clone();
    let mut tab = use_signal(|| Tab::Layout);
    rsx! {
        div { class: "release-date-options",
            div { class: "release-date-preview", "aria-label": t("Предпросмотр"), ReleaseDate { placement: Placement::Preview } }
            div { class: "release-date-tabs", role: "tablist", "aria-label": t("Разделы настроек даты релиза"),
                for item in Tab::ALL {
                    button { key: "{item.label()}", class: "release-date-tab", role: "tab",
                        "aria-selected": (tab() == item).to_string(),
                        onclick: move |_| tab.set(item),
                        "{item.label()}"
                    }
                }
            }
            div { class: "release-date-tab-body", role: "tabpanel",
                match tab() {
                    Tab::Layout => rsx! {
                        {choice(ui, t("Расположение"), options.position, |o, v| o.position = v)}
                        {choice(ui, t("Формат даты"), options.format, |o, v| o.format = v)}
                        {choice(ui, t("Разделитель"), options.separator, |o, v| o.separator = v)}
                        {toggle(ui, t("Кнопка обновления"), options.refresh_button, |o, v| o.refresh_button = v)}
                        {toggle(ui, t("Дата в полноэкранном Spicy Lyrics"), options.lyrics_fullscreen, |o, v| o.lyrics_fullscreen = v)}
                    },
                    Tab::Style => rsx! {
                        {choice(ui, t("Цвет даты"), options.color, |o, v| o.color = v)}
                        {choice(ui, t("Размер шрифта"), options.size, |o, v| o.size = v)}
                        {choice(ui, t("Насыщенность шрифта"), options.weight, |o, v| o.weight = v)}
                    },
                    Tab::Data => rsx! {
                        {toggle(ui, t("Знак «E» для откровенных треков"), options.explicit_badge, |o, v| o.explicit_badge = v)}
                        {toggle(ui, t("Время с выхода"), options.age, |o, v| o.age = v)}
                        {toggle(ui, t("Лейбл"), options.label, |o, v| o.label = v)}
                        {toggle(ui, t("Тип релиза"), options.album_badge, |o, v| o.album_badge = v)}
                        {toggle(ui, t("Подсветка годовщины"), options.anniversary, |o, v| o.anniversary = v)}
                    },
                }
            }
        }
    }
}

/// The settings a click on the date opens.
#[component]
pub(super) fn Dialog() -> Element {
    if !DIALOG() {
        return rsx! {};
    }
    rsx! {
        super::Modal { title: NAME.to_owned(), dismiss: move |_| *DIALOG.write() = false,
            div { class: "release-date-dialog", Options {} }
        }
    }
}

#[cfg(test)]
// Dates read as `2026 - 01 - 04`, as they are written.
#[allow(clippy::zero_prefixed_literal)]
mod tests {
    use super::*;

    /// `date!(2026 - 12 - 04)` without the `time` macros feature.
    macro_rules! date {
        ($year:literal - $month:literal - $day:literal) => {
            time::Date::from_calendar_date($year, time::Month::try_from($month as u8).unwrap(), $day).unwrap()
        };
    }

    fn day(raw: &str) -> Day {
        Day::parse(raw).unwrap()
    }

    #[test]
    fn dates_parse_with_apple_music_precision() {
        assert_eq!(day("1999-07-05"), Day { year: 1999, month: Some(7), day: Some(5) });
        assert_eq!(day("1999-07-05T00:00:00Z"), day("1999-07-05"));
        assert_eq!(day("1999"), Day { year: 1999, month: None, day: None });
        assert_eq!(day("1999-07"), Day { year: 1999, month: Some(7), day: None });
        for bad in ["", "abcd", "1999-13-01", "1999-01-32", "0-01-01"] {
            assert_eq!(Day::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_three_upstream_formats_pad_like_upstream() {
        let d = Some(day("2003-04-09"));
        assert_eq!(format_date(d, ReleaseDateFormat::DayMonthYear), "09-04-2003");
        assert_eq!(format_date(d, ReleaseDateFormat::MonthDayYear), "04-09-2003");
        assert_eq!(format_date(d, ReleaseDateFormat::YearMonthDay), "2003-04-09");
        assert_eq!(format_date(Some(day("1977")), ReleaseDateFormat::DayMonthYear), "01-01-1977");
        assert_eq!(format_date(None, ReleaseDateFormat::YearMonthDay), "Дата неизвестна");
    }

    #[test]
    fn age_counts_whole_months_like_compute_age_string() {
        let today = date!(2026 - 12 - 04);
        assert_eq!(age(day("2025-06-04"), today).as_deref(), Some("1 г. 6 мес."));
        assert_eq!(age(day("2025-06-05"), today).as_deref(), Some("1 г. 5 мес."));
        assert_eq!(age(day("2024-12-04"), today).as_deref(), Some("2 г."));
        assert_eq!(age(day("2021-12-01"), today).as_deref(), Some("5 л."));
        assert_eq!(age(day("2005-01-10"), today).as_deref(), Some("21 г. 10 мес."));
        assert_eq!(age(day("2012-12-04"), today).as_deref(), Some("14 л."));
        assert_eq!(age(day("2026-11-20"), today).as_deref(), Some("0 мес."));
        assert_eq!(age(day("2026-09-01"), today).as_deref(), Some("3 мес."));
        assert_eq!(age(day("2026-12-20"), today), None);
        assert_eq!(age(day("2027-01-01"), today), None);
    }

    #[test]
    fn anniversaries_need_the_exact_day_of_an_earlier_year() {
        let today = date!(2026 - 12 - 04);
        assert!(anniversary(day("1991-12-04"), today));
        assert!(!anniversary(day("2026-12-04"), today));
        assert!(!anniversary(day("1991-12-05"), today));
        assert!(!anniversary(day("1991"), date!(2026 - 01 - 01)));
    }

    #[test]
    fn the_oldest_date_wins_and_keeps_its_precision() {
        assert_eq!(oldest(["2011-09-30", "1969-09-26", "", "nonsense"]), Some("1969-09-26"));
        assert_eq!(oldest(["1969", "1969-09-26"]), Some("1969-09-26"));
        assert_eq!(oldest(["1969-09-26", "1968"]), Some("1968"));
        assert_eq!(oldest([""]), None);
    }

    #[test]
    fn search_titles_drop_versions_like_the_upstream_expression() {
        assert_eq!(search_title("Come Together (Remastered 2009)"), "Come Together");
        assert_eq!(search_title("Help! [Live at the BBC]"), "Help!");
        assert_eq!(search_title("Song - 2015 Remaster"), "Song");
        assert_eq!(search_title("Bohemian Rhapsody (Live Aid)"), "Bohemian Rhapsody");
        assert_eq!(search_title("One (feat. Someone)"), "One (feat. Someone)");
        assert_eq!(search_title("Кино (Remastered)"), "Кино");
        assert_eq!(search_title("Hey Jude"), "Hey Jude");
    }

    #[test]
    fn search_results_match_both_ways_ignoring_case() {
        assert!(same_song("Come Together", "The Beatles", "Come Together", "The Beatles"));
        assert!(same_song("come together", "Beatles", "Come Together (2019 Mix)", "The Beatles"));
        assert!(!same_song("Come Together", "The Beatles", "Come Together", "Aerosmith"));
        assert!(same_song("Группа крови", "КИНО", "группа крови", "Кино"));
    }

    #[test]
    fn album_kinds_follow_apple_music_flags_and_names() {
        assert_eq!(AlbumKind::of(false, true, "Hits"), AlbumKind::Compilation);
        assert_eq!(AlbumKind::of(false, false, "Song - EP"), AlbumKind::Ep);
        assert_eq!(AlbumKind::of(true, false, "Song"), AlbumKind::Single);
        assert_eq!(AlbumKind::of(false, false, "Song - Single"), AlbumKind::Single);
        assert_eq!(AlbumKind::of(false, false, "Abbey Road"), AlbumKind::Album);
        assert_eq!(AlbumKind::Ep.badge(), "EP");
    }

    fn track() -> Track {
        Track {
            id: "1441164426".into(),
            store: "us".into(),
            title: "Come Together (Remastered 2009)".into(),
            artist: "The Beatles".into(),
            album: "Abbey Road (Remastered)".into(),
            release_date: "2009-09-09".into(),
            year: "2009".into(),
            explicit: false,
            ..Track::default()
        }
    }

    #[test]
    fn catalog_answers_become_the_oldest_date_type_and_label() {
        let song: Songs = serde_json::from_str(
            r#"{"data":[{"attributes":{"name":"Come Together","artistName":"The Beatles","releaseDate":"2009-09-09"},
                "relationships":{"albums":{"data":[{"attributes":{"name":"Abbey Road (Remastered)","releaseDate":"2009-09-09",
                "recordLabel":" EMI ","isSingle":false,"isCompilation":false}}]}}}]}"#,
        )
        .unwrap();
        let search: SearchResponse = serde_json::from_str(
            r#"{"results":{"songs":{"data":[
                {"attributes":{"name":"Come Together","artistName":"The Beatles","releaseDate":"1969-09-26"}},
                {"attributes":{"name":"Come Together","artistName":"Aerosmith","releaseDate":"1950-01-01"}},
                {"attributes":{"name":"Something","artistName":"The Beatles","releaseDate":"1940-01-01"}}]}}}"#,
        )
        .unwrap();
        let info = release_info(&track(), Some(&song), Some(&search));
        assert_eq!(info, ReleaseInfo { date: "1969-09-26".into(), kind: AlbumKind::Album, label: "EMI".into(), failed: false });
        let offline = release_info(&Track { album: "Something - Single".into(), ..track() }, None, None);
        assert_eq!(offline, ReleaseInfo { date: "2009-09-09".into(), kind: AlbumKind::Single, label: String::new(), failed: true });
    }

    #[test]
    fn content_follows_the_settings_in_upstream_order() {
        let today = date!(2026 - 09 - 26);
        let info = ReleaseInfo { date: "1969-09-26".into(), kind: AlbumKind::Album, label: "Apple".into(), failed: false };
        let explicit = Track { explicit: true, ..track() };
        let all = content(&explicit, Some(&info), &ReleaseDateSettings::default(), today);
        assert_eq!(all, Content {
            separator: Some("•"),
            date: "26-09-1969".into(),
            anniversary: true,
            age: Some("57 л.".into()),
            badge: Some("АЛЬБОМ"),
            explicit: true,
            label: Some("Apple".into()),
        });
        let bare = ReleaseDateSettings {
            separator: ReleaseDateSeparator::Off,
            format: ReleaseDateFormat::YearMonthDay,
            explicit_badge: false,
            age: false,
            label: false,
            album_badge: false,
            anniversary: false,
            ..ReleaseDateSettings::default()
        };
        let none = content(&explicit, Some(&info), &bare, today);
        assert_eq!(none, Content { separator: None, date: "1969-09-26".into(), anniversary: false, age: None, badge: None, explicit: false, label: None });
        // Before the catalog answers: the song's own date and the type its album name tells.
        let pending = content(&Track { album: "Come Together - Single".into(), ..track() }, None, &ReleaseDateSettings::default(), today);
        assert_eq!((pending.date.as_str(), pending.badge), ("09-09-2009", Some("СИНГЛ")));
        let unknown = content(&Track { release_date: String::new(), year: String::new(), ..track() }, None, &bare, today);
        assert_eq!(unknown.date, "Дата неизвестна");
        let year_only = content(&Track { release_date: String::new(), ..track() }, None, &bare, today);
        assert_eq!(year_only.date, "2009-01-01");
    }

    #[test]
    fn the_cache_keeps_the_last_hundred_songs_and_skips_failures_on_disk() {
        let folder = std::env::temp_dir().join(format!("juniper-release-dates-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("release-dates.json");
        let mut cache = Cache::open(Some(file.clone()));
        for index in 0..=CACHE_MAX {
            cache.insert(index.to_string(), ReleaseInfo { date: "2000-01-01".into(), ..ReleaseInfo::default() });
        }
        assert_eq!(cache.entries.len(), CACHE_MAX);
        assert!(!cache.entries.contains_key("0") && cache.entries.contains_key("100"));
        cache.insert("failed".into(), ReleaseInfo { failed: true, ..ReleaseInfo::default() });
        cache.remove("100");
        cache.save();
        for _ in 0..100 {
            let _guard = WRITING.lock();
            if Cache::open(Some(file.clone())).entries.len() == CACHE_MAX - 2 {
                break;
            }
            drop(_guard);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let reopened = Cache::open(Some(file));
        assert_eq!(reopened.entries.len(), CACHE_MAX - 2);
        assert!(!reopened.entries.contains_key("failed") && !reopened.entries.contains_key("100"));
        assert_eq!(reopened.order.front().map(String::as_str), Some("2"));
        let _ = std::fs::remove_dir_all(folder);
    }

    mod window {
        use super::*;
        use crate::desktop::{controls, search::Search, shell::{ElementRect, Headless}};

        thread_local! {
            static UI: std::cell::Cell<Option<Ui>> = const { std::cell::Cell::new(None) };
        }

        fn app() -> Element {
            let player = use_hook(|| {
                let mut player = Player::from_settings(crate::model::Settings::default(), PathBuf::new(), None);
                player.settings.queue.current = Some(Track { explicit: true, ..track() });
                CopyValue::new(player)
            });
            let ui = use_context_provider(|| Ui {
                player,
                structure: Signal::new(0),
                playback: Signal::new(0),
                queue: Signal::new(0),
                rail: Signal::new(None),
                menu: Signal::new(None),
                search: Signal::new(Search::default()),
            });
            UI.set(Some(ui));
            controls::use_overlay();
            rsx! {
                div { class: "app", "data-renderer": "native", style: "--window-width:1100px;--window-height:740px;--cq:8px;",
                    header { class: "titlebar",
                        div { class: "transport-start" }
                        div { class: "now",
                            span { class: "cover now-art" }
                            ReleaseDate { placement: Placement::Pill }
                            div { class: "now-meta",
                                div { class: "now-heading",
                                    strong { class: "now-title", "Come Together (Remastered 2009) — a very long title that has to give way" }
                                    ReleaseDate { placement: Placement::SongName }
                                }
                                div { class: "now-subtitle",
                                    span { "The Beatles" }
                                    ReleaseDate { placement: Placement::Artist }
                                }
                            }
                        }
                        div { class: "title-end" }
                    }
                    // The dialog's preview; its dropdowns need a real window.
                    div { class: "release-date-preview", ReleaseDate { placement: Placement::Preview } }
                }
            }
        }

        fn inside(inner: &ElementRect, outer: &ElementRect) -> bool {
            inner.x >= outer.x - 0.5
                && inner.y >= outer.y - 0.5
                && inner.x + inner.width <= outer.x + outer.width + 0.5
                && inner.y + inner.height <= outer.y + outer.height + 0.5
        }

        #[test]
        fn the_date_is_a_pill_below_the_song_and_inline_never_hides_the_title() {
            let mut doc = Headless::new(app, 1100, 740);
            let ui = UI.get().unwrap();
            assert_eq!(ReleaseDateSettings::default().position, ReleaseDatePosition::Pill);
            let saved: ReleaseDateSettings = serde_json::from_str(r#"{"position":"SongName"}"#).unwrap();
            assert_eq!(saved.position, ReleaseDatePosition::Pill, "the old inline default is reset");

            let now = doc.rect(".now").unwrap();
            // Out of the way until the pointer is on the card: then a capsule just under it.
            let hidden = doc.element_at(now.x + now.width / 2.0, now.y + now.height + 12.0).unwrap_or_default();
            assert!(!hidden.contains("release-date-pill"), "nothing to press under a card not hovered: {hidden}");
            doc.hover(now.x + now.width / 2.0, now.y + now.height / 2.0);
            let pill = doc.rect(".release-date-pill").unwrap();
            assert!(pill.y >= now.y + now.height, "{pill:?} below {now:?}");
            assert!((pill.x + pill.width / 2.0 - (now.x + now.width / 2.0)).abs() < 1.0, "centred: {pill:?} {now:?}");
            // A capsule as wide as its content (11 px padding and a 1 px border either side),
            // a few pixels under the card.
            let link = doc.rect(".release-date-pill .release-date-link").unwrap();
            let refresh = doc.rect(".release-date-pill .release-date-refresh").unwrap();
            assert!(pill.width < now.width, "{pill:?} narrower than {now:?}");
            assert!((link.x - pill.x - 12.0).abs() <= 0.5, "{link:?} {pill:?}");
            assert!((pill.x + pill.width - refresh.x - refresh.width - 12.0).abs() <= 0.5, "{refresh:?} {pill:?}");
            assert!((pill.y - (now.y + now.height) - 5.0).abs() <= 0.5, "{pill:?} under {now:?}");
            assert!(pill.height <= 23.0, "{pill:?}");
            // The pointer crosses the gap to it without the capsule going away.
            doc.hover(pill.x + pill.width / 2.0, now.y + now.height + 2.0);
            doc.hover(pill.x + pill.width / 2.0, pill.y + pill.height / 2.0);
            let over = doc.element_at(link.x + link.width / 2.0, link.y + link.height / 2.0).unwrap_or_default();
            assert!(over.contains("release-date"), "the date stays pressable: {over}");
            for piece in [link, refresh, doc.rect(".release-date-pill .release-date-badge").unwrap()] {
                assert!((piece.y + piece.height / 2.0 - (pill.y + pill.height / 2.0)).abs() <= 1.0, "{piece:?} centred in {pill:?}");
            }
            // Clicks beside it go through to the page.
            let beside = doc.element_at(now.x + 4.0, pill.y + pill.height / 2.0).unwrap_or_default();
            assert!(!beside.contains("release-date-pill"), "{beside}");
            assert!(doc.rect(".release-date-pill .release-date-separator").is_none());
            assert!(doc.rect(".now-heading .release-date").is_none());

            doc.update(|| ui.settings(|s| s.extensions.release_date_options.position = ReleaseDatePosition::SongName));
            assert_eq!(doc.text(".now-heading .release-date-link").as_deref(), Some("09-09-2009"));
            assert_eq!(doc.text(".now-heading .release-date-badge").as_deref(), Some("АЛЬБОМ"));
            let heading = doc.rect(".now-heading").unwrap();
            let title = doc.rect(".now-heading .now-title").unwrap();
            let date = doc.rect(".now-heading .release-date").unwrap();
            assert!(title.width >= 200.0, "the whole title stays readable: {title:?}");
            assert!(date.width > 60.0 && inside(&date, &heading), "{date:?} in {heading:?}");
            assert!(title.x + title.width <= date.x + 0.5, "{title:?} before {date:?}");
            assert!((date.height - heading.height).abs() < 6.0, "one line: {date:?}");
            assert!(doc.rect(".release-date-pill").is_none());

            doc.update(|| ui.settings(|s| s.extensions.release_date_options.position = ReleaseDatePosition::Artist));
            assert!(doc.rect(".now-heading .release-date").is_none());
            let subtitle = doc.rect(".now-subtitle").unwrap();
            let date = doc.rect(".now-subtitle .release-date").unwrap();
            assert!(inside(&date, &subtitle), "{date:?} in {subtitle:?}");

            doc.update(|| ui.settings(|s| s.extensions.release_date_options.position = ReleaseDatePosition::Pill));
            let now = doc.rect(".now").unwrap();
            let preview = doc.rect(".release-date-preview .release-date-pill").unwrap();
            assert!(preview.y > now.y + now.height + 20.0, "the preview pill stays in its box: {preview:?}");
            assert_eq!(doc.text(".release-date-preview .release-date-link").as_deref(), Some("09-09-2009"));
            assert!(doc.rect(".release-date-preview button").is_none(), "the preview is not interactive");

            let link = doc.rect(".release-date-pill .release-date-link").unwrap();
            doc.click(link.x + 4.0, link.y + link.height / 2.0);
            assert!(doc.update(|| *DIALOG.peek()), "a click on the date opens the settings");

            doc.update(|| ui.settings(|s| s.extensions.release_date = false));
            assert!(doc.rect(".now .release-date").is_none());
        }
    }
}
