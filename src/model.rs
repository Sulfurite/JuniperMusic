use rand::seq::SliceRandom;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

pub const APP_NAME: &str = "Juniper Music";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    pub id: String,
    pub store: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration: u64,
    #[serde(default)]
    pub year: String,
    #[serde(default)]
    pub release_date: String,
    #[serde(default)]
    pub genre: String,
    #[serde(default)]
    pub explicit: bool,
    pub art: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub date_added: Option<i64>,
    #[serde(default)]
    pub in_favorites: Option<bool>,
    #[serde(default)]
    pub play_count: Option<u32>,
}

impl Track {
    pub fn playable(&self) -> bool {
        !self.id.is_empty() && self.id.bytes().all(|byte| byte.is_ascii_digit())
    }

    pub fn same_song(&self, other: &Self) -> bool {
        self.id == other.id && self.store == other.store
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Quality {
    #[default]
    Lossless,
    HiRes,
    Aac,
}

impl Quality {
    pub const ALL: [Self; 3] = [Self::Lossless, Self::HiRes, Self::Aac];

    pub fn wire(self) -> &'static str {
        match self {
            Self::Lossless => "lossless",
            Self::HiRes => "hires",
            Self::Aac => "aac",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Lossless => "Lossless",
            Self::HiRes => "Hi-Res Lossless",
            Self::Aac => "AAC",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Repeat {
    #[default]
    Off,
    All,
    One,
}

impl Repeat {
    pub fn toggle(self) -> Self {
        match self {
            Self::Off => Self::All,
            Self::All => Self::One,
            Self::One => Self::Off,
        }
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Queue {
    pub current: Option<Track>,
    pub upcoming: Vec<Track>,
    history: Vec<Track>,
    played: Vec<Track>,
    play_counts: Option<HashMap<String, HashMap<String, u32>>>,
}

impl Queue {
    fn remember(&mut self, track: Track) {
        self.history.push(track);
        if self.history.len() > 512 {
            self.history.remove(0);
        }
    }

    pub fn start(&mut self, track: Track) -> Track {
        if let Some(last) = self.current.replace(track.clone())
            && !last.same_song(&track)
        {
            self.remember(last);
        }
        track
    }

    pub fn next(&mut self, ended: bool, repeat: Repeat, shuffle: bool) -> Option<Track> {
        if ended && repeat == Repeat::One {
            return self.current.clone();
        }
        if self.upcoming.is_empty() && repeat == Repeat::All {
            self.upcoming = std::mem::take(&mut self.history);
            self.upcoming.extend(self.current.take());
            if shuffle {
                self.shuffle();
            }
        }
        self.jump(0)
    }

    pub fn jump(&mut self, index: usize) -> Option<Track> {
        if index >= self.upcoming.len() {
            return None;
        }
        let track = self.upcoming.remove(index);
        Some(self.start(track))
    }

    pub fn previous(&mut self) -> Option<Track> {
        let Some(previous) = self.history.pop() else {
            return self.current.clone();
        };
        if let Some(current) = self.current.replace(previous.clone()) {
            self.upcoming.insert(0, current);
        }
        Some(previous)
    }

    pub fn log_playback(&mut self) {
        self.restore_play_counts();
        if let Some(track) = &self.current {
            if track.playable() {
                let count = self
                    .play_counts
                    .get_or_insert_with(Default::default)
                    .entry(track.store.clone())
                    .or_default()
                    .entry(track.id.clone())
                    .or_default();
                *count = count.saturating_add(1);
            }
            self.played.push(track.clone());
            if self.played.len() > 128 {
                self.played.remove(0);
            }
        }
    }

    fn restore_play_counts(&mut self) {
        self.play_counts.get_or_insert_with(|| {
            let mut counts = HashMap::<String, HashMap<String, u32>>::new();
            for track in self.played.iter().filter(|track| track.playable()) {
                *counts
                    .entry(track.store.clone())
                    .or_default()
                    .entry(track.id.clone())
                    .or_default() += 1;
            }
            counts
        });
    }

    pub fn play_count(&self, track: &Track) -> Option<u32> {
        track.playable().then(|| {
            self.play_counts
                .as_ref()
                .and_then(|stores| stores.get(&track.store))
                .and_then(|tracks| tracks.get(&track.id))
                .copied()
                .unwrap_or(0)
        })
    }

    pub fn recent(&self) -> impl Iterator<Item = &Track> {
        self.played.iter().rev()
    }

    pub fn shuffle(&mut self) {
        self.upcoming.shuffle(&mut rand::rng());
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Playback {
    #[default]
    Idle,
    Buffering,
    Playing,
    Paused,
    Ended,
    Error,
}

#[derive(Debug, Default, Clone, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AudioFormat {
    pub codec: String,
    pub sample_rate: u32,
    pub bits: u8,
    pub channels: u8,
}

impl AudioFormat {
    pub fn quality(&self) -> Option<&'static str> {
        match self.codec.as_str() {
            "alac" if self.sample_rate > 48_000 => Some("Hi-Res Lossless"),
            "alac" => Some("Lossless"),
            "aac" => Some("AAC"),
            _ => None,
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct State {
    pub status: Playback,
    pub track_id: String,
    pub position: u64,
    pub duration: u64,
    pub format: Option<AudioFormat>,
    pub output_rate: Option<f64>,
    pub error: Option<String>,
}

#[derive(Default)]
pub struct EndGate(Option<u64>);

impl EndGate {
    pub fn consume(&mut self, generation: u64, status: Playback) -> bool {
        if status == Playback::Ended && self.0 != Some(generation) {
            self.0 = Some(generation);
            return true;
        }
        false
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Palette {
    #[default]
    Default,
    #[serde(alias = "Pine")]
    NordDark,
    #[serde(alias = "Dusk")]
    CatppuccinMocha,
    #[serde(alias = "Ember")]
    SleekCherry,
    #[serde(alias = "Ink")]
    SleekDeep,
    SharkBlue,
}

impl Palette {
    pub const CHOICES: [(Self, &'static str, &'static str); 6] = [
        (Self::Default, crate::i18n::n_("Оригинальная"), "default"),
        (Self::NordDark, "Dribbblish · Nord Dark", "nord-dark"),
        (
            Self::CatppuccinMocha,
            "Dribbblish · Catppuccin Mocha",
            "catppuccin-mocha",
        ),
        (Self::SleekCherry, "Sleek · Cherry", "sleek-cherry"),
        (Self::SleekDeep, "Sleek · Deep", "sleek-deep"),
        (Self::SharkBlue, "SharkBlue", "sharkblue"),
    ];

    pub fn key(self) -> &'static str {
        Self::CHOICES
            .iter()
            .find(|(palette, _, _)| *palette == self)
            .map_or("default", |(_, _, key)| key)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LyricsStyle {
    Plain,
    #[default]
    Beautiful,
    Spicy,
}

impl LyricsStyle {
    pub fn key(self) -> &'static str {
        match self {
            Self::Plain => "plain",
            Self::Beautiful => "beautiful",
            Self::Spicy => "spicy",
        }
    }
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CorePaths {
    pub exe: String,
    pub data: String,
    pub runtime: String,
    pub session: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum StartPage {
    #[default]
    Home,
    Browse,
    Library,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum WaveMode {
    #[default]
    Off,
    Library,
    Flow,
    Discovery,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ArtistListenersSource {
    #[default]
    Yandex,
    Spotify,
    None,
    BothSum,
    BothSeparate,
}

impl ArtistListenersSource {
    pub const CHOICES: [(Self, &str, &str); 5] = [
        (Self::Yandex, "yandex", crate::i18n::n_("Яндекс Музыка")),
        (Self::Spotify, "spotify", "Spotify"),
        (Self::BothSum, "both-sum", crate::i18n::n_("Оба сервиса (сумма)")),
        (Self::BothSeparate, "both-separate", crate::i18n::n_("Оба сервиса (отдельно)")),
        (Self::None, "none", crate::i18n::n_("Не показывать")),
    ];

    pub fn choice(self) -> (&'static str, &'static str) {
        Self::CHOICES
            .into_iter()
            .find_map(|(source, key, label)| (source == self).then_some((key, crate::i18n::t(label))))
            .expect("every source has a choice")
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Extensions {
    pub lyrics_style: LyricsStyle,
    pub spicy_lyrics: SpicyLyricsSettings,
    pub lyric_stage: bool,
    /// What the full-screen lyrics (`lyric_stage`) show beside the lines.
    pub lyric_stage_options: LyricStageSettings,
    pub queue_time: bool,
    pub release_date: bool,
    pub release_date_options: ReleaseDateSettings,
    pub cosmic_sky: bool,
    pub cosmic_motion: bool,
    pub wave_mini: bool,
    pub wave_mode: WaveMode,
    #[serde(rename = "yandex_artist")]
    pub artist_data: bool,
    pub artist_listeners: ArtistListenersSource,
    /// Listen Together: rooms to hear the same song with someone else.
    pub listen_together: bool,
    /// Third-party packages (desktop::plugins) by id: on or off, and their settings.
    pub plugins: std::collections::BTreeMap<String, PluginState>,
    /// The id of the third-party theme in use, which replaces `Settings::palette`.
    pub plugin_theme: Option<String>,
}

/// What Juniper keeps for one third-party package.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PluginState {
    pub enabled: bool,
    pub settings: serde_json::Map<String, serde_json::Value>,
}

impl Default for Extensions {
    fn default() -> Self {
        Self {
            lyrics_style: LyricsStyle::default(),
            spicy_lyrics: SpicyLyricsSettings::default(),
            lyric_stage: true,
            lyric_stage_options: LyricStageSettings::default(),
            queue_time: true,
            release_date: true,
            release_date_options: ReleaseDateSettings::default(),
            cosmic_sky: false,
            cosmic_motion: false,
            wave_mini: true,
            wave_mode: WaveMode::Off,
            artist_data: true,
            artist_listeners: ArtistListenersSource::default(),
            listen_together: false,
            plugins: std::collections::BTreeMap::new(),
            plugin_theme: None,
        }
    }
}

/// Options of the full-screen lyrics: what shows beside the lines.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LyricStageSettings {
    /// The song's title and artist in the bottom-left corner.
    pub now_playing: bool,
    /// The next song of the queue («Далее») under the lyrics.
    pub up_next: bool,
    pub artwork: LyricStageArtwork,
    pub background: LyricStageBackground,
    /// Lines further from the sung one are blurred more (Spicy Lyrics).
    pub blur_lines: bool,
    /// Fine film grain over the blurred artwork.
    pub grain: bool,
    /// What the stage shows for playback: the buttons, only a progress bar, or nothing.
    pub controls: LyricStageControls,
}

impl Default for LyricStageSettings {
    fn default() -> Self {
        Self {
            now_playing: true,
            up_next: true,
            artwork: LyricStageArtwork::default(),
            background: LyricStageBackground::default(),
            blur_lines: true,
            grain: false,
            controls: LyricStageControls::default(),
        }
    }
}

/// Where the full-screen lyrics show the artwork.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LyricStageArtwork {
    #[default]
    Left,
    /// The artwork fills the left of the window from top to bottom and fades into the background.
    Poster,
    Hidden,
}

/// The playback controls of the full-screen lyrics.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LyricStageControls {
    /// Shuffle, previous, play, next and repeat (under the artwork or the title).
    #[default]
    Buttons,
    /// A thin seekable bar with the times, under the title.
    Progress,
    /// Nothing: only the title, as on a stage.
    Hidden,
}

/// What fills the full-screen lyrics behind the artwork and the lines.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LyricStageBackground {
    /// The blurred artwork; Spicy Lyrics draws its own background choice.
    #[default]
    Artwork,
    /// The theme's colour, tinted by the artwork.
    Theme,
}

/// Options of the Beautiful Release Date extension, as its settings menu offers them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReleaseDateSettings {
    /// Saved as `placement`: the old `position` key, which defaulted to the song name, is dropped.
    #[serde(rename = "placement")]
    pub position: ReleaseDatePosition,
    pub format: ReleaseDateFormat,
    pub separator: ReleaseDateSeparator,
    pub refresh_button: bool,
    pub lyrics_fullscreen: bool,
    pub color: ReleaseDateColor,
    pub size: ReleaseDateSize,
    pub weight: ReleaseDateWeight,
    pub explicit_badge: bool,
    pub age: bool,
    pub label: bool,
    pub album_badge: bool,
    pub anniversary: bool,
}

impl Default for ReleaseDateSettings {
    fn default() -> Self {
        Self {
            position: ReleaseDatePosition::default(),
            format: ReleaseDateFormat::default(),
            separator: ReleaseDateSeparator::default(),
            refresh_button: true,
            lyrics_fullscreen: true,
            color: ReleaseDateColor::default(),
            size: ReleaseDateSize::default(),
            weight: ReleaseDateWeight::default(),
            explicit_badge: true,
            age: true,
            label: true,
            album_badge: true,
            anniversary: true,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReleaseDatePosition {
    SongName,
    Artist,
    #[default]
    Pill,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReleaseDateFormat {
    #[default]
    DayMonthYear,
    MonthDayYear,
    YearMonthDay,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReleaseDateSeparator {
    #[default]
    Dot,
    Dash,
    Off,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReleaseDateColor {
    #[default]
    Default,
    Text,
    Subtext,
    Accent,
    AccentText,
    White,
    Green,
    Blue,
    Red,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReleaseDateSize {
    Small,
    #[default]
    Default,
    Large,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReleaseDateWeight {
    #[default]
    Normal,
    SemiBold,
    Black,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SpicyLyricsSettings {
    pub simple: bool,
    pub minimal: bool,
    pub romanization: bool,
    pub translation: bool,
    pub artwork_background: bool,
    pub renderer: LyricsRenderer,
    pub romanization_display: LyricsRomanization,
    pub background: LyricsBackground,
    pub animate_background: bool,
    pub background_blur: f64,
    pub highlight_on_hover: bool,
    pub early_scroll: bool,
    pub frame_rate: u8,
    pub track_offsets: std::collections::HashMap<String, i32>,
}

impl Default for SpicyLyricsSettings {
    fn default() -> Self {
        Self {
            simple: false,
            minimal: false,
            romanization: true,
            translation: false,
            artwork_background: true,
            renderer: LyricsRenderer::Spring,
            romanization_display: LyricsRomanization::Under,
            background: LyricsBackground::Dynamic,
            animate_background: true,
            background_blur: 0.0,
            highlight_on_hover: true,
            early_scroll: true,
            frame_rate: 60,
            track_offsets: Default::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LyricsRenderer {
    #[default]
    Spring,
    Bloom,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LyricsRomanization {
    Off,
    Replace,
    #[default]
    Under,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LyricsBackground {
    #[default]
    Dynamic,
    Artist,
    Cover,
    Color,
    None,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    #[serde(default)]
    layout_version: u8,
    /// The interface language; old settings files without it follow the system.
    pub language: crate::i18n::LanguageChoice,
    pub appearance: Theme,
    pub palette: Palette,
    pub extensions: Extensions,
    pub accent: [u8; 3],
    pub cover_accent: bool,
    pub animations: bool,
    pub motion_artwork: bool,
    pub glass: bool,
    pub compact: bool,
    pub collapsed: bool,
    pub sidebar_width: f32,
    pub mini: bool,
    pub mini_on_top: bool,
    pub start_page: StartPage,
    pub confirm_queue: bool,
    pub confirm_exit: bool,
    pub prewarm: bool,
    pub lyrics_follow: bool,
    pub lyrics_size: f32,
    pub lyrics_offset_ms: i32,
    pub spicy_lyrics: crate::lyrics::SpicyMode,
    pub discord_enabled: bool,
    pub discord_id: String,
    pub window: [f32; 2],
    pub region: String,
    pub volume: f32,
    pub quality: Quality,
    pub repeat: Repeat,
    pub shuffle: bool,
    pub core: CorePaths,
    pub queue: Queue,
    pub favorites_playlist: String,
    pub recent_searches: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            layout_version: 1,
            language: crate::i18n::LanguageChoice::System,
            appearance: Theme::Dark,
            palette: Palette::Default,
            extensions: Extensions::default(),
            accent: [23, 156, 255],
            cover_accent: false,
            animations: true,
            motion_artwork: true,
            glass: true,
            compact: false,
            collapsed: true,
            sidebar_width: 222.0,
            mini: false,
            mini_on_top: false,
            start_page: StartPage::Home,
            confirm_queue: true,
            confirm_exit: false,
            prewarm: true,
            lyrics_follow: true,
            lyrics_size: 24.0,
            lyrics_offset_ms: 0,
            spicy_lyrics: crate::lyrics::SpicyMode::Disabled,
            discord_enabled: true,
            discord_id: String::new(),
            window: [1192.0, 764.0],
            region: String::new(),
            volume: 25.0,
            quality: Quality::default(),
            repeat: Repeat::default(),
            shuffle: false,
            core: CorePaths::default(),
            queue: Queue::default(),
            favorites_playlist: String::new(),
            recent_searches: vec![],
        }
    }
}

pub fn app_data() -> PathBuf {
    if let Some(path) = std::env::var_os("JUNIPER_APP_DATA").filter(|path| !path.is_empty()) {
        return PathBuf::from(path);
    }
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("JuniperMusic")
}

pub fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_owned))
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn settings_path() -> PathBuf {
    let portable = exe_dir().join("juniper-settings.json");
    if portable.is_file() {
        portable
    } else {
        app_data().join("settings.json")
    }
}

impl Settings {
    pub fn load(path: &Path) -> Self {
        let contents = std::fs::read(path).ok().map(zeroize::Zeroizing::new);
        let mut settings: Self = contents
            .as_ref()
            .and_then(|contents| serde_json::from_slice(contents).ok())
            .unwrap_or_default();
        // Older versions kept a YouTube Data API key here; rewrite the file without it.
        let legacy_key = contents.as_ref().is_some_and(|contents| {
            #[derive(Deserialize)]
            struct Legacy {
                #[allow(dead_code)]
                youtube_key: serde::de::IgnoredAny,
            }
            serde_json::from_slice::<Legacy>(contents).is_ok()
        });
        if settings.layout_version == 0 {
            settings.layout_version = 1;
            settings.collapsed = true;
            if settings.accent == [178, 218, 119] {
                settings.accent = [23, 156, 255];
            }
        }
        settings.sidebar_width = settings.sidebar_width.clamp(128.0, 330.0);
        settings.window[0] = settings.window[0].clamp(650.0, 3000.0);
        settings.window[1] = settings.window[1].clamp(500.0, 2000.0);
        settings.volume = settings.volume.clamp(0.0, 100.0);
        settings.lyrics_size = settings.lyrics_size.clamp(16.0, 36.0);
        settings.lyrics_offset_ms = settings.lyrics_offset_ms.clamp(-5000, 5000);
        settings.queue.restore_play_counts();
        if legacy_key {
            let _ = settings.save(path);
        }
        settings
    }

    pub fn save(&self, path: &Path) -> Result<(), Box<dyn std::error::Error>> {
        let directory = path.parent().ok_or("недоступная папка настроек")?;
        std::fs::create_dir_all(directory)?;
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        serde_json::to_writer_pretty(file.as_file_mut(), self)?;
        file.as_file().sync_all()?;
        file.persist(path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: &str) -> Track {
        Track {
            id: id.into(),
            ..Track::default()
        }
    }

    #[test]
    fn buffering_is_ignored_and_end_is_consumed_once_per_play() {
        let mut gate = EndGate::default();
        assert!(!gate.consume(1, Playback::Buffering));
        assert!(gate.consume(1, Playback::Ended));
        assert!(!gate.consume(1, Playback::Ended));
        assert!(gate.consume(2, Playback::Ended));
    }

    #[test]
    fn queue_preserves_explicit_order_and_repeat_one() {
        let mut queue = Queue::default();
        queue.start(track("1"));
        queue.upcoming.push(track("3"));
        queue.upcoming.insert(0, track("2"));
        assert_eq!(queue.next(true, Repeat::One, false).unwrap().id, "1");
        assert_eq!(queue.next(false, Repeat::One, false).unwrap().id, "2");
        assert_eq!(queue.next(true, Repeat::Off, false).unwrap().id, "3");
        assert_eq!(queue.next(true, Repeat::All, false).unwrap().id, "1");
        assert_eq!(queue.next(true, Repeat::All, false).unwrap().id, "2");
        assert_eq!(queue.previous().unwrap().id, "1");
        assert_eq!(queue.next(false, Repeat::Off, false).unwrap().id, "2");
    }

    #[test]
    fn previous_does_not_remove_playback_history() {
        let mut queue = Queue::default();
        queue.start(track("1"));
        queue.log_playback();
        queue.start(track("2"));
        queue.log_playback();
        assert_eq!(queue.previous().unwrap().id, "1");
        assert_eq!(
            queue
                .recent()
                .map(|track| track.id.as_str())
                .collect::<Vec<_>>(),
            ["2", "1"]
        );
    }

    #[test]
    fn persisted_queue_has_no_playback_state() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let mut settings = Settings::default();
        settings.queue.start(track("42"));
        settings.queue.upcoming.push(track("73"));
        settings.save(&path).unwrap();
        settings.region = "jp".into();
        settings.save(&path).unwrap();
        let restored = Settings::load(&path);
        assert_eq!(restored.queue.current.unwrap().id, "42");
        assert_eq!(restored.queue.upcoming[0].id, "73");
        assert_eq!(restored.region, "jp");
    }

    #[test]
    fn the_language_round_trips_and_old_files_follow_the_system() {
        use crate::i18n::LanguageChoice;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let mut settings = Settings::default();
        assert_eq!(settings.language, LanguageChoice::System);
        settings.language = LanguageChoice::English;
        settings.save(&path).unwrap();
        let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["language"], "English");
        assert_eq!(Settings::load(&path).language, LanguageChoice::English);

        let mut old = saved;
        old.as_object_mut().unwrap().remove("language");
        old["region"] = "de".into();
        std::fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
        let restored = Settings::load(&path);
        assert_eq!((restored.language, restored.region.as_str()), (LanguageChoice::System, "de"));
    }

    #[test]
    fn settings_with_removed_local_favorites_still_load() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let mut saved = serde_json::to_value(Settings::default()).unwrap();
        saved["region"] = "de".into();
        saved["favorites_playlist"] = "p.favorites".into();
        saved["local_favorites"] = serde_json::to_value(vec![track("42")]).unwrap();
        saved["local_artists"] = serde_json::json!([{ "id": "1", "kind": "artists" }]);
        std::fs::write(&path, serde_json::to_vec(&saved).unwrap()).unwrap();
        let restored = Settings::load(&path);
        assert_eq!(restored.region, "de");
        assert_eq!(restored.favorites_playlist, "p.favorites");
        restored.save(&path).unwrap();
        let rewritten: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(rewritten.get("local_favorites").is_none());
        assert!(rewritten.get("local_artists").is_none());
    }

    /// Settings saved before the full-screen lyrics had options load with every option on, and
    /// a partial set keeps what it has.
    #[test]
    fn lyric_stage_options_default_for_older_settings() {
        let mut saved = serde_json::to_value(Settings::default()).unwrap();
        saved["extensions"].as_object_mut().unwrap().remove("lyric_stage_options");
        let restored: Settings = serde_json::from_value(saved.clone()).unwrap();
        assert_eq!(restored.extensions.lyric_stage_options, LyricStageSettings::default());
        assert!(restored.extensions.lyric_stage_options.now_playing && restored.extensions.lyric_stage_options.up_next);
        saved["extensions"]["lyric_stage_options"] = serde_json::json!({ "up_next": false, "artwork": "Hidden" });
        let restored: Settings = serde_json::from_value(saved).unwrap();
        let options = restored.extensions.lyric_stage_options;
        assert!(options.now_playing && !options.up_next);
        assert_eq!(options.artwork, LyricStageArtwork::Hidden);
        assert_eq!(options.background, LyricStageBackground::Artwork);
    }
}
