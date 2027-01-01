use crate::{
    i18n::{n_, t, tf},
    artist_data::{ArtistInfo, Lookup, Provider},
    catalog::{
        ApiError, ArtistSection, Collection, FavoriteKey, FavoriteTarget, Page, Storefront,
        ViewQuery,
    },
    core::{AuthStage, CoreError},
    discord,
    engine::{Command, Connection, Engine, Event},
    lyrics::{Lyrics, LyricsError},
    model::{EndGate, LoopMarkers, Playback, Repeat, Settings, StartPage, State, Track, WaveMode},
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct Login {
    pub visible: bool,
    pub stage: Option<AuthStage>,
    pub error: Option<&'static str>,
}

impl Login {
    pub fn start(&mut self) {
        *self = Self {
            visible: true,
            ..Self::default()
        };
    }
    fn stage(&mut self, stage: AuthStage) {
        self.stage = Some(stage);
    }
    fn finish(&mut self, result: Result<(), &'static str>) {
        if self.visible {
            match result {
                Ok(()) => *self = Self::default(),
                Err(error) => self.error = Some(error),
            }
        }
    }
}

#[derive(Clone)]
pub(super) enum Confirmation {
    ClearQueue,
    ClearOwnQueue,
    ReplaceQueue { tracks: Vec<Track>, shuffle: bool },
    ReplaceLibraryQueue { tracks: Vec<Track>, prefix: Vec<Track> },
    RemovePlaylist(Box<Collection>),
    DeauthorizeDevice(crate::catalog::AuthorizedDevice),
    Exit,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum View {
    Browse,
    ForYou,
    Library,
    Downloads,
    Favorites,
    Queue,
    Recent,
    Stats,
    /// Every item of one shelf of the home page, by its place there.
    HomeSection(u8),
    Settings,
    Connections,
    Collection,
    ArtistSection(ArtistSection),
    /// The page of a third-party package (`plugins`).
    Plugin(&'static super::plugins::Plugin),
}

impl View {
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Browse => t("Обзор"),
            Self::ForYou | Self::HomeSection(_) => t("Главная"),
            Self::Library => t("Медиатека"),
            Self::Downloads => t("Загруженные"),
            Self::Favorites => t("Избранное"),
            Self::Queue => t("Очередь"),
            Self::Recent => t("Недавно слушали"),
            Self::Stats => t("Статистика"),
            Self::Settings | Self::Connections => t("Настройки"),
            Self::Collection => t("Подборка"),
            Self::ArtistSection(section) => section.title(),
            Self::Plugin(plugin) => plugin.manifest.page_title(),
        }
    }
}

impl LibraryTab {
    pub(super) const SECTIONS: [Self; 3] = [Self::Songs, Self::Artists, Self::Albums];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Songs => t("Песни"),
            Self::Artists => t("Артисты"),
            Self::Albums => t("Альбомы"),
            Self::Playlists => t("Плейлисты"),
        }
    }

    pub(super) fn icon(self) -> &'static str {
        match self {
            Self::Songs => "note",
            Self::Artists => "artist",
            Self::Albums => "album",
            Self::Playlists => "playlist",
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum CollectionAction {
    Play,
    Shuffle,
    Next,
    Append,
    Playlist,
    Download,
}

pub(super) fn supports_collection_play(item: &Collection) -> bool {
    matches!(
        item.kind.as_str(),
        "albums" | "library-albums" | "playlists" | "library-playlists" | "artists"
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LibraryTab {
    Songs,
    Artists,
    Albums,
    Playlists,
}
#[derive(Clone, Copy)]
pub(super) enum TrackAction {
    Play,
    Next,
    Queue,
    Playlist,
    Favorite,
    SuggestLess,
    Pin,
    Download,
    EditInfo,
    Library,
    Artist,
    Album,
    Jump(usize),
    Remove(usize),
    Shift(usize,bool),
}

struct Location {
    view: View,
    collection: Option<Collection>,
    library_tab: LibraryTab,
}

/// Tooltip of the favorite controls while no Apple Music account is connected.
pub(super) const FAVORITES_SIGN_IN: &str = n_("Войдите в Apple Music, чтобы добавлять в избранное");
/// Tooltip of the suggest-less controls while no Apple Music account is connected.
pub(super) const SUGGEST_LESS_SIGN_IN: &str = n_("Войдите в Apple Music, чтобы оценить рекомендации");
/// Tooltip of the library controls while no Apple Music account is connected.
pub(super) const LIBRARY_SIGN_IN: &str = n_("Войдите в Apple Music, чтобы добавлять в медиатеку");
/// How long a confirmed change outranks an Apple Music index that has not caught up yet.
const FAVORITE_GRACE: Duration = Duration::from_secs(120);

/// State of one heart / "В избранное" control.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct FavoriteControl {
    pub active: bool,
    pub busy: bool,
    pub enabled: bool,
    /// What the control does: add or remove.
    pub label: &'static str,
    /// The label, or why the control is disabled.
    pub tooltip: &'static str,
}

fn favorite_error(error: ApiError) -> &'static str {
    match error {
        ApiError::NoSession | ApiError::Authorization | ApiError::NotInCatalog | ApiError::Region => {
            error.message()
        }
        _ => t("Apple Music не сохранил изменение избранного. Состояние восстановлено."),
    }
}

fn suggest_less_error(error: ApiError) -> &'static str {
    match error {
        ApiError::NoSession | ApiError::Authorization | ApiError::Region => error.message(),
        ApiError::NotInCatalog => {
            t("Этого нет в каталоге Apple Music, поэтому оценку сохранить нельзя.")
        }
        _ => t("Apple Music не сохранил оценку. Состояние восстановлено."),
    }
}

fn library_error(error: ApiError) -> &'static str {
    match error {
        ApiError::NoSession | ApiError::Authorization | ApiError::Region => error.message(),
        ApiError::NotInCatalog => {
            t("Этого нет в каталоге Apple Music, поэтому его нельзя добавить в медиатеку.")
        }
        _ => t("Apple Music не сохранил изменение медиатеки. Состояние восстановлено."),
    }
}

/// When the sleep timer stops the music.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum SleepTimer {
    /// At the end of the song that plays when it ends, instead of going on to the next.
    AfterSong,
    /// Pauses at this moment.
    At(Instant),
}

impl SleepTimer {
    pub(super) fn describe(self) -> String {
        match self {
            Self::AfterSong => t("Остановится в конце песни").to_owned(),
            Self::At(deadline) => {
                let minutes = deadline.saturating_duration_since(Instant::now()).as_secs().div_ceil(60).max(1);
                tf("Остановится через {} мин", &[&minutes])
            }
        }
    }
}

#[derive(Default)]
struct Recovery {
    retry_at: Option<Instant>,
    attempts: u32,
    healthy_since: Option<Instant>,
    // Paused on the UI side only. A replacement core has no track to `resume`.
    interrupted: bool,
    resume_until: Option<Instant>,
    restart_login: bool,
}

impl Recovery {
    fn schedule(&mut self, connection: &Connection, now: Instant) {
        self.retry_at = None;
        let floor = match connection {
            Connection::Fault(CoreError::Pipe | CoreError::Timeout | CoreError::Download | CoreError::SessionInUse | CoreError::Unavailable | CoreError::Busy)
            | Connection::Ready { catalog_error: Some(ApiError::Network | ApiError::Unavailable), .. } => 1,
            Connection::Ready { catalog_error: Some(ApiError::RateLimited), .. } => 60,
            Connection::Ready { catalog_error: None, .. } | Connection::SignedOut { .. } => {
                self.healthy_since = Some(now);
                return;
            }
            _ => return,
        };
        // A core that dies immediately after every successful handshake must back off too.
        if self.healthy_since.take().is_some_and(|at| now.duration_since(at) >= Duration::from_secs(30)) {
            self.attempts = 0;
        }
        let delay = (1u64 << self.attempts.min(6)).clamp(floor, 60);
        self.attempts = self.attempts.saturating_add(1);
        self.retry_at = Some(now + Duration::from_secs(delay));
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum UpdateState {
    #[default]
    Idle,
    Checking,
    Current,
    Installing,
    Failed(&'static str),
}

// A single writer preserves the order of periodic saves, Stop and shutdown.
// Coalesce stale positions if the filesystem is slow.
struct PositionWriter {
    send: std::sync::mpsc::Sender<Option<crate::model::PlaybackPosition>>,
    done: std::sync::mpsc::Receiver<()>,
}

impl PositionWriter {
    fn start(path: PathBuf) -> Option<Self> {
        let (send, receive) = std::sync::mpsc::channel::<Option<crate::model::PlaybackPosition>>();
        let (finished, done) = std::sync::mpsc::channel();
        std::thread::Builder::new().name("playback-position".into()).spawn(move || {
            while let Ok(mut next) = receive.recv() {
                for newer in receive.try_iter() {
                    next = newer;
                }
                if let Some(place) = next {
                    if place.save(&path).is_err() {
                        crate::journal::warn("player", "could not save playback position");
                    }
                } else {
                    crate::model::PlaybackPosition::clear(&path);
                }
            }
            let _ = finished.send(());
        }).ok()?;
        Some(Self { send, done })
    }

    fn finish(self) {
        drop(self.send);
        if self.done.recv_timeout(Duration::from_secs(2)).is_err() {
            crate::journal::warn("player", "playback position writer did not finish");
        }
    }
}

#[derive(Default)]
pub(super) struct Scan {
    pub id:u64,
    pub total:usize,
    pub done:usize,
    pub active:bool,
    pub pairs:Vec<(Track,Vec<Track>,bool)>,
    pub error:Option<&'static str>,
    failed:HashSet<String>,
}

pub(super) struct Player {
    pub(super) engine: Option<Engine>,
    pub(super) connection: Connection,
    recovery: Recovery,
    pub(super) settings: Settings,
    // Presentation only. Pin persistence and cloud sync stay active while hidden.
    pub(super) show_music_pins: bool,
    pub(super) pin_folder_draft: Option<super::pins::Edit>,
    pub(super) file: PathBuf,
    pub(super) dirty: Option<Instant>,
    settings_write: Option<std::sync::mpsc::Receiver<bool>>,
    retry_settings_on_close: bool,
    pub(super) view: View,
    navigation: Vec<Location>,
    forward: Vec<Location>,
    pub(super) collection: Option<Collection>,
    pub(super) request: u64,
    pub(super) page: Option<Result<Arc<Page>, ApiError>>,
    pub(super) stores: Vec<Storefront>,
    pub(super) stores_error: Option<ApiError>,
    pub(super) library_tab: LibraryTab,
    pub(super) library_artists: Option<Arc<Page>>,
    /// Every Apple Music favorite as last reported by Apple Music.
    favorite_index: Option<HashSet<FavoriteKey>>,
    /// Optimistic and recently confirmed changes, newer than `favorite_index`.
    favorite_overrides: HashMap<FavoriteKey, (bool, Instant)>,
    favorite_pending: HashSet<FavoriteKey>,
    /// Items currently marked "Suggest Less" (`-1`) in Apple Music.
    suggest_less_index: Option<HashSet<FavoriteKey>>,
    suggest_less_overrides: HashMap<FavoriteKey, (bool, Instant)>,
    suggest_less_pending: HashSet<FavoriteKey>,
    /// Tracks active play segments for Apple Music Play-Activity (Replay / Recently Played).
    play_activity: crate::catalog::PlayActivityTracker,
    /// Optional container ID (album or playlist) associated with the active playback session.
    play_container_id: Option<String>,
    /// Every song, album and playlist in the user's Apple Music library.
    library_index: Option<HashSet<FavoriteKey>>,
    /// Optimistic and recently confirmed library changes, newer than `library_index`.
    library_overrides: HashMap<FavoriteKey, (bool, Instant)>,
    library_pending: HashSet<FavoriteKey>,
    pub(super) notice: Option<(&'static str, Instant)>,
    /// A newer release, found this run.
    pub(super) update: Option<crate::update::Release>,
    pub(super) update_state: UpdateState,
    pub(super) normalization_supported: Option<bool>,
    pub(super) device_selection_supported: Option<bool>,
    pub(super) exclusive_mode_supported: Option<bool>,
    pub(super) equalizer_supported: Option<bool>,
    pub(super) audio_devices: Vec<crate::signal_path::AudioDevice>,
    pub(super) offline_cache_supported: Option<bool>,
    pub(super) offline: crate::offline::OfflineIndex,
    pub(super) offline_pending: HashSet<String>,
    offline_queue: VecDeque<Track>,
    offline_request: u64,
    offline_writer: crate::offline::IndexWriter,
    pub(super) offline_path: Option<PathBuf>,
    pub(super) account_revision:u64,
    offline_failed: bool,
    pub(super) song_info_overrides: crate::catalog::SongInfoOverrides,
    edit_base: crate::catalog::SongInfoEdit,
    edit_revision:u64,
    pub(super) song_info_draft: Option<super::song_info::SongInfoDraft>,
    pub(super) cloud_uploading: bool,
    pub(super) authorized_devices: Option<Result<Vec<crate::catalog::AuthorizedDevice>, ApiError>>,
    pub(super) devices_loading: bool,
    pub(super) deauthorizing_device: Option<String>,
    last_fallback_notice: Option<(u64, bool, String)>,
    pub(super) playlists: super::playlists::Playlists,
    pub(super) artwork_uploading: Option<String>,
    pub(super) generation: u64,
    pub(super) end_gate: EndGate,
    /// The generation whose ending is fading out for a crossfade.
    fade_out: Option<u64>,
    scheduled_next: Option<String>,
    scheduled_entry: u64,
    staged_entries:VecDeque<Track>,
    preserve: &'static str,
    timing_attempt: u64,
    pub(super) scan: Scan,
    relinking: Option<String>,
    relink_attempted: Option<String>,
    /// When playback stops by itself; set from the player's menu, for this run only.
    pub(super) sleep: Option<SleepTimer>,
    /// The action whose new hotkey the settings wait for.
    pub(super) hotkey_capture: Option<super::hotkeys::Action>,
    pub(super) logged_playback: Option<u64>,
    pub(super) state: State,
    position_writer: Option<PositionWriter>,
    /// The song, position, and play state last queued by `remember_position`.
    remembered: Option<crate::model::PlaybackPosition>,
    /// Auto-resume the restored track once Native Core connects after a watchdog restart.
    resume_on_ready: bool,
    pub(super) synced: Instant,
    /// Dominant colour of the current artwork, keyed by its template.
    pub(super) cover_tone: Option<(String, [u8; 3])>,
    tone_requested: Option<String>,
    pub(super) seek: Option<f64>,
    pub(super) pending_seek: Option<(u64, u64)>,
    pub(super) skip_from: Option<u64>,
    last_auto_seek: Option<(u64, Instant)>,
    pub(super) artist_info: bool,
    /// The lyrics' settings window is open.
    pub(super) lyrics_options: bool,
    /// Large cover lightbox `(art_template, optional_motion_manifest)`.
    pub(super) zoomed_cover: Option<(String, Option<String>)>,
    pub(super) confirmation: Option<Confirmation>,
    pub(super) muted: bool,
    pub(super) queue_panel_open: bool,
    pub(super) audio_settings_request: u64,
    pub(super) show_history: bool,
    pub(super) edits: crate::model::queue_edits::Edits,
    pub(super) menu_song: Option<(u64, u64, Track)>,
    pub(super) login: Login,
    pub(super) lyrics_open: bool,
    pub(super) ttml_manager: Option<Vec<crate::lyrics::custom::Entry>>,
    pub(super) ttml_busy: bool,
    pub(super) ttml_once: Option<Arc<Lyrics>>,
    pub(super) lyrics_stage: bool,
    pub(super) stage_motion: VecDeque<(String, Option<String>)>,
    pub(super) mini_expanded: bool,
    pub(super) wave_pending: bool,
    search_wave: Option<WaveMode>,
    pub(super) artist_data: HashMap<Provider, Arc<ArtistInfo>>,
    artist_data_active: HashMap<Provider, (String, u64)>,
    artist_data_request: u64,
    #[allow(clippy::type_complexity)]
    artist_data_cache: HashMap<(String, Provider), (Instant, Option<Arc<ArtistInfo>>)>,
    pub(super) lyrics_id: u64,
    pub(super) lyrics: Option<Result<Arc<Lyrics>, LyricsError>>,
    pub(super) lyrics_cache: HashMap<(String, String), (Instant, Arc<Lyrics>)>,
    pages: VecDeque<(ViewQuery, Arc<Page>)>,
    page_query: Option<ViewQuery>,
    collection_request: u64,
    pub(super) pending_collection: Option<CollectionAction>,
    /// Third-party extensions and themes.
    pub(super) plugins: super::plugins::Host,
    /// The station on air; `None` while songs from the queue play.
    pub(super) radio: Option<crate::radio::Station>,
    /// A song-sequence station (personal, artist, genre) whose songs fill the queue.
    pub(super) station_flow: Option<super::radio::StationFlow>,
    /// Listen Together: the room and what it changed in the queue.
    pub(super) together: super::listen_together::Together,
}

/// How far into a song Back starts it again instead of going to the song before.
const RESTART_AFTER_MS: u64 = 3_000;

impl Player {
    pub(super) fn from_settings(mut settings: Settings, file: PathBuf, engine: Option<Engine>) -> Self {
        if settings.queue.has_manual_tracks() {
            settings.queue.upcoming.sort_by_key(|t| !t.queued_by_user);
        }
        if !settings.blocked_artists.is_empty() {
            settings.queue.exclude_blocked(&settings.blocked_artists);
        }
        crate::i18n::apply(settings.language);
        let has_engine = engine.is_some();
        let connection = if has_engine {
            Connection::Connecting(t("Проверяем Native Core…"))
        } else {
            Connection::Fault(crate::core::CoreError::Pipe)
        };
        let view = match settings.start_page {
            StartPage::Home => View::ForYou,
            StartPage::Browse => View::Browse,
            StartPage::Library => View::Library,
        };
        let mut player = Self {
            engine,
            connection,
            recovery: Recovery::default(),
            settings,
            show_music_pins: false,
            pin_folder_draft: None,
            file,
            dirty: None,
            settings_write: None,
            retry_settings_on_close: false,
            view,
            navigation: Vec::new(),
            forward: Vec::new(),
            collection: None,
            request: 0,
            page: None,
            stores: vec![],
            stores_error: None,
            library_tab: LibraryTab::Songs,
            library_artists: None,
            favorite_index: None,
            favorite_overrides: HashMap::new(),
            favorite_pending: HashSet::new(),
            suggest_less_index: None,
            suggest_less_overrides: HashMap::new(),
            suggest_less_pending: HashSet::new(),
            play_activity: crate::catalog::PlayActivityTracker::new(),
            play_container_id: None,
            library_index: None,
            library_overrides: HashMap::new(),
            library_pending: HashSet::new(),
            notice: None,
            update: None,
            update_state: UpdateState::Idle,
            normalization_supported: None,
            device_selection_supported: None,
            exclusive_mode_supported: None,
            equalizer_supported: None,
            audio_devices: vec![crate::signal_path::AudioDevice::system_default()],
            offline_cache_supported: None,
            offline: Default::default(),
            offline_path: None,
            account_revision:0,
            offline_pending: HashSet::new(),
            offline_queue: VecDeque::new(),
            offline_request: 0,
            offline_writer: crate::offline::IndexWriter::default(),
            offline_failed: false,
            song_info_overrides: if has_engine {
                crate::catalog::SongInfoOverrides::load(
                    &crate::catalog::SongInfoOverrides::default_path(),
                )
            } else {
                crate::catalog::SongInfoOverrides::default()
            },
            edit_base: Default::default(),
            edit_revision: 0,
            song_info_draft: None,
            cloud_uploading: false,
            authorized_devices: None,
            devices_loading: false,
            deauthorizing_device: None,
            last_fallback_notice: None,
            playlists: Default::default(),
            artwork_uploading: None,
            generation: 0,
            end_gate: EndGate::default(),
            fade_out: None,
            scheduled_next: None,
            scheduled_entry: 0,
            staged_entries:Default::default(),
            preserve: "",
            timing_attempt: 0,
            scan: Default::default(),
            relinking: None,
            relink_attempted: None,
            sleep: None,
            hotkey_capture: None,
            logged_playback: None,
            state: State::default(),
            remembered: None,
            position_writer: None,
            resume_on_ready: false,
            synced: Instant::now(),
            seek: None,
            pending_seek: None,
            skip_from: None,
            last_auto_seek: None,
            artist_info: false,
            lyrics_options: false,
            zoomed_cover: None,
            confirmation: None,
            muted: false,
            queue_panel_open: false,
            audio_settings_request: 0,
            show_history: false,
            edits: Default::default(),
            menu_song: None,
            login: Login::default(),
            lyrics_open: false,
            ttml_manager: None,
            ttml_busy: false,
            ttml_once: None,
            lyrics_stage: false,
            stage_motion: VecDeque::new(),
            mini_expanded: false,
            wave_pending: false,
            search_wave: None,
            artist_data: HashMap::new(),
            artist_data_active: HashMap::new(),
            artist_data_request: 0,
            artist_data_cache: HashMap::new(),
            lyrics_id: 0,
            lyrics: None,
            lyrics_cache: HashMap::new(),
            pages: VecDeque::new(),
            page_query: None,
            collection_request: 0,
            pending_collection: None,
            radio: None,
            station_flow: None,
            cover_tone: None,
            tone_requested: None,
            plugins: Default::default(),
            together: Default::default(),
        };
        // Resolve third-party themes before reconciling; otherwise a saved theme looks missing.
        if player.engine.is_some() {
            player.plugins.load_installed();
        }
        super::plugins::features::reconcile(&mut player);
        player
    }

    /// Requests the current artwork's colour once per artwork.
    pub(super) fn refresh_cover_tone(&mut self) {
        let template = match &self.radio {
            Some(station) => station.art.clone(),
            None => self.settings.queue.current.as_ref().and_then(|track| crate::covers::artwork(&self.settings, track)),
        };
        if template == self.tone_requested {
            return;
        }
        self.tone_requested.clone_from(&template);
        match template {
            Some(template) => self.send(Command::CoverTone(template)),
            None => self.cover_tone = None,
        }
    }

    pub(super) fn refresh(&mut self) {
        self.request_page(false);
    }

    fn request_page(&mut self, force: bool) {
        self.request += 1;

        let query = match self.view {
            View::Browse => Some(ViewQuery::Browse(self.settings.region.clone())),
            View::ForYou | View::HomeSection(_) => Some(ViewQuery::ForYou),
            View::Recent => Some(ViewQuery::Recent),
            View::Library if self.library_tab == LibraryTab::Songs => Some(ViewQuery::LibrarySongs),
            View::Library if self.library_tab == LibraryTab::Artists => {
                Some(ViewQuery::LibraryArtists)
            }
            View::Library if self.library_tab == LibraryTab::Playlists => Some(ViewQuery::LibraryPlaylists),
            View::Library => Some(ViewQuery::LibraryAlbums),
            View::Favorites => Some(ViewQuery::Favorites(
                self.settings.favorites_playlist.clone(),
            )),
            View::Collection if self.on_radio_page() => Some(ViewQuery::Radio),
            View::Collection => self
                .collection
                .clone()
                .map(Box::new)
                .map(ViewQuery::Collection),
            View::ArtistSection(section) => self
                .collection
                .clone()
                .map(Box::new)
                .map(|artist| ViewQuery::ArtistSection(artist, section)),
            _ => None,
        };
        let query = query.filter(|q| self.has_catalog() || (self.offline_path.is_some() && *q==ViewQuery::LibrarySongs));
        self.page = query.as_ref().and_then(|query| {
            let index = self.pages.iter().position(|(cached, _)| cached == query)?;
            let cached = self.pages.remove(index)?;
            let page = cached.1.clone();
            self.pages.push_back(cached);
            Some(Ok(page))
        });
        self.page_query.clone_from(&query);
        self.refresh_artist_data();
        self.send(Command::Page(self.request, query, force));
    }

    pub(super) fn reload_playlists(&mut self) {
        if !self.has_catalog() || self.playlists.busy() { return; }
        self.open_library_tab(LibraryTab::Playlists, true);
    }

    pub(super) fn receive(&mut self, event: Event) {
        match event {
            Event::Connection(connection) => {
                let now = Instant::now();
                self.recovery.schedule(&connection, now);
                if let Connection::Fault(error) = connection {
                    if self.recovery.retry_at.is_some() && self.login.visible {
                        self.recovery.restart_login = true;
                        self.login.start();
                    } else {
                        self.login.finish(Err(error.message()));
                    }
                    if self.recovery.retry_at.is_some() && !self.recovery.interrupted
                        && (self.playback_running() || self.state.status == Playback::Paused)
                    {
                        self.recovery.interrupted = true;
                        self.recovery.resume_until = self.playback_running().then(|| now + Duration::from_secs(30));
                        self.state.position = self.pending_seek.take().map_or_else(|| self.position(), |(_, p)| p);
                        self.state.status = Playback::Paused;
                        self.fade_out = None;
                    }
                }
                let previous_store = match &self.connection {
                    Connection::Ready { store, .. } => store.clone(),
                    _ => None,
                };
                if matches!(connection, Connection::SignedOut{..}) {
                    self.reset_downloads();
                    self.offline=Default::default();
                    self.offline_path=None;
                    self.account_revision=self.account_revision.wrapping_add(1);
                }
                self.connection = connection;
                if self.recovery.restart_login && !matches!(self.connection, Connection::Connecting(_))
                    && self.recovery.retry_at.is_none()
                {
                    self.recovery.restart_login = false;
                    if self.login.visible {
                        if matches!(self.connection, Connection::SignedOut { embedded_auth: true }) {
                            // Restart only the prompt. Never resubmit the user's password or 2FA code.
                            self.login.start();
                            self.send(Command::Authenticate);
                        } else {
                            self.login = Login::default();
                        }
                    }
                }
                if matches!(
                    self.connection,
                    Connection::Fault(_)
                        | Connection::SignedOut { .. }
                        | Connection::ProtectionFailed
                ) {
                    if self.recovery.retry_at.is_none() {
                        self.cancel_interruption();
                        self.resume_on_ready = false;
                        self.state = State::default();
                    }
                    if let Some(flow) = &mut self.station_flow {
                        flow.pending = false;
                    }
                    self.seek = None;
                    self.clear_catalog();
                }
                if matches!(self.connection,Connection::Ready{store:None,..}) && self.offline_path.is_some()
                    && self.view==View::Library && self.library_tab==LibraryTab::Songs {
                    self.request_page(false);
                }
                if let Connection::Ready {
                    store: Some(store), ..
                } = &self.connection
                    && previous_store.as_ref() != Some(store)
                {
                    self.clear_catalog();
                    self.send(Command::Storefronts);
                    self.send(Command::FavoriteIds(self.settings.favorites_playlist.clone()));
                    self.send(Command::SuggestLessIds);
                    self.send(Command::LibraryIds);
                    self.send(Command::Pins);
                    self.send(Command::Crossfade(self.settings.crossfade_mode, self.settings.crossfade));
                    self.load_authorized_devices();
                    self.refresh();
                    if self.recovery.resume_until.take().is_some_and(|until| now < until) {
                        self.restart_interrupted();
                    } else if std::mem::take(&mut self.resume_on_ready)
                        && self.state.status == Playback::Idle
                        && let Some(track) = self.settings.queue.current.clone()
                    {
                        self.launch_at(track, self.state.position);
                    } else if let Some(track) = self
                        .settings
                        .queue
                        .current
                        .clone()
                        .or_else(|| self.settings.queue.upcoming.first().cloned())
                    {
                        self.warm(track);
                    }
                    if self.wants_lyrics()
                        && self.lyrics.is_none()
                        && self.settings.queue.current.is_some()
                    {
                        self.refresh_lyrics();
                    }
                }
            }
            Event::Page(id, mut result) if id == self.request => {
                if let Ok(page) = &mut result
                    && !self.song_info_overrides.tracks.is_empty()
                {
                    self.song_info_overrides.apply_page(Arc::make_mut(page));
                }
                if matches!(self.page_query, Some(ViewQuery::LibraryPlaylists)) && let Ok(page) = &mut result {
                    self.playlists.library(page);
                }
                if let Err(error) = result
                    && self.page.as_ref().is_some_and(Result::is_ok)
                {
                    self.notice(error.message());
                    return;
                }
                if self.settings.queue.current.is_none()
                    && let Ok(page) = &result
                    && let Some(track) = page
                        .groups
                        .iter()
                        .flat_map(|group| &group.tracks)
                        .find(|track| track.playable())
                {
                    self.warm(track.clone());
                }
                if let (Some(query), Ok(page)) = (&self.page_query, &result) {
                    if *query == ViewQuery::LibraryArtists {
                        self.library_artists = Some(page.clone());
                    }
                    self.pages.retain(|(cached, _)| cached != query);
                    if self.pages.len() >= 16 {
                        self.pages.pop_front();
                    }
                    self.pages.push_back((query.clone(), page.clone()));
                }
                self.page = Some(result);
                self.refresh_artist_data();
            }
            Event::CollectionTracks(id, result) if id == self.collection_request => {
                if let Some(action) = self.pending_collection.take() {
                    match result {
                        Ok(page) => self.finish_collection_action(&page, action),
                        Err(error) => self.notice(error.message()),
                    }
                }
            }
            Event::Storefronts(Ok(stores)) => {
                // A partial storefront response must not overwrite an explicit choice.
                self.stores = stores;
                self.stores_error = None;
            }
            Event::Storefronts(Err(error)) => self.stores_error = Some(error),
            Event::NormalizationSupported(supported) => self.normalization_supported = Some(supported),
            Event::AudioCapabilities {
                device_selection,
                exclusive_mode,
                equalizer,
            } => {
                self.device_selection_supported = Some(device_selection);
                self.exclusive_mode_supported = Some(exclusive_mode);
                self.equalizer_supported = Some(equalizer);
            }
            Event::AudioDevices(devices) => {
                self.audio_devices = if devices.is_empty() {
                    vec![crate::signal_path::AudioDevice::system_default()]
                } else {
                    devices
                };
            }
            Event::OfflineAccount(scope) => {
                let path=crate::model::app_data().join("offline").join(format!("{scope}.json"));
                if self.offline_path.as_ref()!=Some(&path) {
                    self.reset_downloads();
                    self.account_revision=self.account_revision.wrapping_add(1);
                    self.clear_catalog();
                    self.offline_path=Some(path.clone());
                    self.offline = crate::offline::OfflineIndex::load_profile(
                        &path, &crate::offline::OfflineIndex::default_path(),
                    );
                    self.save_offline_index();
                }
                if self.offline_cache_supported==Some(true) {
                    self.send(Command::OfflineStats(self.offline_request));
                }
            }
            Event::OfflineCapability(supported) => {
                self.offline_cache_supported = Some(supported);
            }
            Event::OfflineStats { ids, revision } if revision==self.offline_request => {
                if self.engine.is_some() && self.offline.retain_present(&ids) {
                    self.save_offline_index();
                }
            }
            Event::OfflineDownloadFinished(request, track, quality, result) => {
                // A cleared download and a later request can have the same song ID.
                if request != self.offline_request || !self.offline_pending.remove(&track.id) {
                    return;
                }
                let result = result.and_then(|entry| {
                    // The core knows which files were removed even when several tracks
                    // were saved in the same second. Never evict them a second time.
                    if !entry.evicted.is_empty() {
                        let removed: HashSet<_> = entry.evicted.into_iter().collect();
                        self.offline.entries.retain(|e| !removed.contains(&e.track.id));
                    }
                    let limit = self.settings.offline_cache_limit_mb.saturating_mul(1024 * 1024);
                    if limit != 0 && entry.bytes > limit {
                        self.send(Command::DeleteOfflineTrack(track.id.clone()));
                        self.save_offline_index();
                        return Err(CoreError::OfflineTooLarge);
                    }
                    Ok(entry.bytes)
                });
                if result.is_err() {
                    self.offline.failures.insert(track.id.clone());
                    self.save_offline_index();
                }
                match result {
                    Ok(bytes) => {
                        let now = time::OffsetDateTime::now_utc().unix_timestamp();
                        self.offline.upsert(crate::offline::OfflineTrackRecord {
                            track,
                            quality,
                            bytes,
                            downloaded_at: now,
                        });
                        let evicted = self
                            .offline
                            .enforce_limit_mb(self.settings.offline_cache_limit_mb);
                        for id in evicted {
                            self.send(Command::DeleteOfflineTrack(id));
                        }
                        self.save_offline_index();
                        if self.offline_queue.is_empty() && !self.offline_failed {
                            self.notice(t("Трек сохранён для оффлайн-прослушивания."));
                        }
                    }
                    Err(err @ (CoreError::Unavailable | CoreError::OfflineSource | CoreError::OfflineTooLarge | CoreError::Decode | CoreError::Unsupported)) => {
                        self.offline_failed = true;
                        self.notice(if err == CoreError::Unavailable {
                            t("Не удалось скачать трек для оффлайн-прослушивания.")
                        } else {
                            err.message()
                        });
                    }
                    Err(err) => {
                        self.offline_queue.clear();
                        self.notice(if err == CoreError::Incompatible {
                            t("Для оффлайн-кэша обновите Native Core из полного архива Juniper Music.")
                        } else {
                            err.message()
                        });
                    }
                }
                if self.offline_queue.is_empty() {
                    self.offline_failed = false;
                }
                self.pump_offline_queue();
            }
            Event::SongInfoSaved(id,result) if self.edit_revision==id => {
                match result {
                    Ok((edit, remote_synced)) => {
                        self.song_info_draft = None;
                        self.apply_song_info_edit(&edit);
                        self.song_info_overrides.commit(edit,self.edit_base.clone());
                        self.notice(if remote_synced {
                            t("Сведения о песне сохранены в Apple Music.")
                        } else {
                            t("Сведения о песне сохранены.")
                        });
                    }
                    Err(err) => {
                        if let Some(draft) = self.song_info_draft.as_mut() {
                            draft.saving = false;
                            draft.error = Some(err.message());
                        }
                    }
                }
            }
            Event::CloudUploadFinished(result) => {
                self.cloud_uploading = false;
                match result {
                    Ok(summary) => {
                        crate::journal::info(
                            "cloud",
                            format!(
                                "local upload finished: {} track(s), {} transcoded, remote_synced={}, ids={}",
                                summary.succeeded,
                                summary.transcoded,
                                summary.remote_synced,
                                summary.tracks.len()
                            ),
                        );
                        if summary.remote_synced {
                            self.notice(t("Файлы загружены в медиатеку iCloud."));
                        } else {
                            self.notice(t("Файлы подготовлены и добавлены в локальный индекс медиатеки."));
                        }
                        self.pages
                            .retain(|(q, _)| !matches!(q, ViewQuery::LibrarySongs));
                        if self.view == View::Library && self.library_tab == LibraryTab::Songs {
                            self.refresh();
                        }
                    }
                    Err(err) => self.notice(err.message()),
                }
            }
            Event::AuthorizedDevices(result) => {
                self.devices_loading = false;
                self.authorized_devices = Some(result);
            }
            Event::DeviceDeauthorized(device_id, is_current, result) => {
                if self.deauthorizing_device.as_deref() == Some(device_id.as_str()) {
                    self.deauthorizing_device = None;
                }
                match result {
                    Ok(()) => {
                        if let Some(Ok(list)) = self.authorized_devices.as_mut() {
                            list.retain(|d| d.id != device_id);
                        }
                        if is_current {
                            self.notice(t("Текущее устройство деавторизовано. Войдите снова, чтобы продолжить."));
                            self.clear_catalog();
                            self.reconnect();
                        } else {
                            self.notice(t("Устройство деавторизовано."));
                        }
                    }
                    Err(err) => self.notice(err.message()),
                }
            }
            Event::Playlists(id, result) => {
                self.playlists.receive(id, result);
            }
            Event::Pins(remote_pins) => {
                if !remote_pins.is_empty() {
                    // Merge remote pins first, preserving any local-only pins up to the cap.
                    let mut merged = remote_pins;
                    merged.truncate(crate::model::MAX_MUSIC_PINS);
                    for pin in &mut merged {
                        if let Some(local) = self.settings.music_pins.iter().find(|p| p.id == pin.id) {
                            pin.action = local.action;
                        }
                    }
                    for local in &self.settings.music_pins {
                        if merged.len() >= crate::model::MAX_MUSIC_PINS {
                            break;
                        }
                        if !merged.iter().any(|p| p.id == local.id) {
                            merged.push(local.clone());
                        }
                    }
                    if self.settings.music_pins != merged {
                        self.settings.music_pins = merged;
                        self.settings.clean_pin_folders();
                        self.changed();
                    }
                }
            }
            Event::PlaylistArtwork(playlist_id, result) => {
                if self.artwork_uploading.as_deref() == Some(playlist_id.as_str()) {
                    self.artwork_uploading = None;
                }
                match result {
                    Ok((art_url, remote_synced)) => {
                        if let Some(current) = self.collection.as_mut()
                            && current.id == playlist_id
                        {
                            current.art = Some(art_url.clone());
                        }
                        if let Some(Ok(page)) = self.page.as_mut() {
                            let page_mut = Arc::make_mut(page);
                            if let Some(col) = page_mut.collection.as_mut()
                                && col.id == playlist_id
                            {
                                col.art = Some(art_url.clone());
                            }
                            for group in &mut page_mut.groups {
                                for item in &mut group.collections {
                                    if item.id == playlist_id {
                                        item.art = Some(art_url.clone());
                                    }
                                }
                            }
                        }
                        let mut pins_changed = false;
                        for pin in &mut self.settings.music_pins {
                            if pin.id == playlist_id {
                                pin.art = Some(art_url.clone());
                                pins_changed = true;
                            }
                        }
                        if pins_changed {
                            self.changed();
                        }
                        self.pages.retain(|(query, _)| {
                            !matches!(query, ViewQuery::LibraryPlaylists)
                                && !matches!(query, ViewQuery::Collection(item) if item.id == playlist_id)
                        });
                        self.notice(if remote_synced {
                            t("Обложка плейлиста загружена в Apple Music.")
                        } else {
                            t("Обложка плейлиста сохранена.")
                        });
                    }
                    Err(error) => self.notice(error.message()),
                }
            }
            Event::PlaylistSaved(id, result) => {
                if self.playlists.moving() {
                    self.pages.retain(|(query, _)| !matches!(query, ViewQuery::Collection(item) if item.kind == "library-playlists"));
                    self.finish_playlist_move(id, result.err());
                    return;
                }
                let new_playlist = matches!(result, Ok(Some(_)));
                if let Some(item) = self.playlists.saved(id, result) {
                    self.pages.retain(|(query, _)| !matches!(query, ViewQuery::LibraryPlaylists)
                        && !matches!(query, ViewQuery::Collection(item) if item.kind == "library-playlists"));
                    if new_playlist { self.send(Command::LibraryIds); }
                    let active = self.view == View::Collection && self.collection.as_ref()
                        .is_some_and(|current| current.kind == item.kind && current.id == item.id);
                    for location in self.navigation.iter_mut().chain(self.forward.iter_mut()) {
                        if location.collection.as_ref().is_some_and(|old| old.kind == item.kind && old.id == item.id) {
                            location.collection = Some(item.clone());
                        }
                    }
                    if active { self.collection = Some(item); }
                    if self.view == View::Library || active {
                        self.refresh();
                    }
                    self.notice(t("Плейлист сохранён в Apple Music."));
                }
            }
            Event::Update(Ok(release)) => {
                if release.is_some() && self.update.is_none() {
                    self.notice(t("Доступно обновление Juniper Music. Откройте настройки → Основные."));
                }
                self.update_state = if release.is_none() { UpdateState::Current } else { UpdateState::Idle };
                self.update = release;
            }
            Event::Update(Err(error)) | Event::UpdatePrepared(Err(error)) => {
                self.update_state = UpdateState::Failed(error.message());
            }
            Event::Advanced(generation, state) if generation == self.generation => {
                if !self.end_gate.consume(generation, Playback::Ended) {
                    self.send(Command::Stop(generation + 1));
                    return;
                }
                self.count_output(&state, true);
                let records = self.play_activity.on_ended(Self::now_ms());
                self.emit_play_activity(records);
                if self.sleep == Some(SleepTimer::AfterSong) {
                    self.sleep = None;
                    self.stop();
                    return;
                }
                // Mixed frames already accepted by the device cannot be withdrawn.
                // Honor that exact occurrence even after a last-moment edit. Keep
                // the replacement next in line rather than restarting it over B.
                let committed=self.staged_entries.iter().find(|t|state.entry!=0 &&
                    t.entry==state.entry && t.id==state.track_id).cloned();
                let track=if let Some(row)=committed {
                    let queue=&mut self.settings.queue;
                    let index=queue.upcoming.iter().position(|t|t.entry==row.entry)
                        .unwrap_or_else(||{queue.upcoming.push(row);queue.upcoming.len()-1});
                    queue.jump(index)
                }else{
                    self.settings.queue.next_allowed(true,self.settings.repeat,self.settings.shuffle,&self.settings.blocked_artists)
                };
                if let Some(track) = track {
                    let track = self.playback_track(track);
                    if track.id == state.track_id && (state.entry == 0 || track.entry == state.entry) {
                        self.begin_song(&track, state.position);
                        self.scheduled_next = None;
                        self.receive(Event::Playback(self.generation, state));
                        self.sync_next();
                    } else {
                        self.launch(track);
                    }
                    self.continue_station();
                } else {
                    self.stop();
                }
            }
            Event::Playback(generation, state) if generation == self.generation => {
                if state.status == Playback::Playing && self.logged_playback != Some(generation) && self.radio.is_none() {
                    self.settings.queue.log_playback();
                    if state.clock != 0 {
                        self.settings.queue.count_heard(state.output_ms.saturating_sub(state.joined_ms).min(5_000), None);
                    }
                    self.logged_playback = Some(generation);
                    self.changed();
                } else if self.logged_playback == Some(generation) {
                    self.count_output(&state, false);
                }
                if let Some(sp) = &state.signal_path {
                    let key = (
                        generation,
                        sp.output.device_fallback,
                        sp.output.exclusive_fallback.clone(),
                    );
                    if (sp.output.device_fallback || !sp.output.exclusive_fallback.is_empty())
                        && self.last_fallback_notice.as_ref() != Some(&key)
                    {
                        self.last_fallback_notice = Some(key);
                        if let Some(msg) =
                            crate::signal_path::exclusive_fallback_notice(&sp.output.exclusive_fallback)
                        {
                            self.notice(msg);
                        } else if sp.output.device_fallback {
                            self.notice(crate::signal_path::device_fallback_notice());
                        }
                    }
                }
                self.state = state;
                self.synced = Instant::now();
                self.check_catalog_id();
                self.request_timings();
                if self.radio.is_none() && self.settings.apple_play_activity && self.has_catalog() {
                    let now_ms = Self::now_ms();
                    match self.state.status {
                        Playback::Playing => {
                            if let Some(track) = self.settings.queue.current.clone() {
                                let pos = self.state.position;
                                let dur = self.duration();
                                let ctx = crate::catalog::PlayActivityContext {
                                    storefront: self.active_storefront().to_owned(),
                                    mode: self.play_mode_snapshot(),
                                    container_id: self.play_container_id.clone(),
                                };
                                let records = self
                                    .play_activity
                                    .on_playing(&track, pos, dur, &ctx, now_ms);
                                self.emit_play_activity(records);
                            }
                        }
                        Playback::Paused => {
                            let records = self.play_activity.on_paused(self.state.position, now_ms);
                            self.emit_play_activity(records);
                        }
                        Playback::Ended => {
                            let records = self.play_activity.on_ended(now_ms);
                            self.emit_play_activity(records);
                        }
                        _ => {}
                    }
                }
                if self.state.status != Playback::Buffering
                    && let Some((track, position)) = self.pending_seek.take()
                    && generation == track
                    && matches!(self.state.status, Playback::Playing | Playback::Paused)
                {
                    self.seek_to(position);
                }
                if self.state.status == Playback::Ended && self.radio.is_none() {
                    self.finish_song(false);
                }
            }
            Event::Checked(id,track,result) if self.scan.id==id && self.scan.active && track.store==self.active_storefront() => {
                self.scan.done+=1;
                self.scan.active=self.scan.done<self.scan.total;
                match result{
                    Ok(crate::catalog::Availability::Available)=>{self.scan.failed.remove(&track.id);}
                    Ok(crate::catalog::Availability::Reissues(options))=>{
                        self.scan.failed.insert(track.id.clone());
                        self.scan.pairs.push((*track,options,false));
                    }
                    Err(e)=>{
                        self.scan.active=false;
                        self.scan.error=Some(e.message());
                    }
                }
            }
            Event::Relinked(generation, store, old, result) if generation == self.generation
                && self.relinking.as_deref() == Some(&old) && self.active_storefront() == store =>
            {
                self.relinking = None;
                let current = self.state.status == Playback::Error
                    && self.state.error.as_deref() == Some("trackUnavailable")
                    && self.settings.queue.current.as_ref().is_some_and(|t| t.id == old && t.store == store);
                if !current && (self.scheduled_next.as_deref() != Some(&old)
                    || self.state.next_track_id != old || self.state.next_status != "trackUnavailable")
                {
                    return;
                }
                if let Ok(Some(ref id)) = result
                    && self.settings.queue.relink(&store, &old, id)
                {
                    self.forget_media(&store,&old);
                    if current {
                        if let Some(track) = self.settings.queue.current.clone() {
                            self.launch_at(track, self.state.position);
                        }
                    } else {
                        self.changed();
                    }
                    // If the replacement disappears too, do not loop through the catalog.
                    self.relink_attempted = Some(id.clone());
                } else if current {
                    self.notice(result.err().map_or_else(
                        || CoreError::TrackUnavailable.message(), |err| err.message(),
                    ));
                }
            }
            Event::PlayFailed(generation, message) if generation == self.generation => {
                self.pending_seek = None;
                self.state.status = Playback::Error;
                self.notice(message);
            }
            Event::StageMotion(key, url) => {
                self.stage_motion.retain(|(album, _)| album != &key);
                self.stage_motion.push_front((key, url.filter(|url| crate::motion::manifest_url(url).is_some())));
                self.stage_motion.truncate(32);
            }
            Event::CoverTone(template, tone) if self.tone_requested.as_ref() == Some(&template) => {
                self.cover_tone = tone.map(|tone| (template, tone));
            }
            Event::Favorite(key, wanted, result) => {
                if !self.favorite_pending.remove(&key) {
                    return;
                }
                match result {
                    Ok(changed) => {
                        let now = Instant::now();
                        self.favorite_overrides.insert(key, (wanted, now));
                        self.favorite_overrides.insert(changed, (wanted, now));
                        self.notice(if wanted {
                            t("Добавлено в избранное Apple Music.")
                        } else {
                            t("Удалено из избранного Apple Music.")
                        });
                        self.send(Command::FavoriteIds(self.settings.favorites_playlist.clone()));
                        if self.view == View::Favorites {
                            self.refresh();
                        }
                    }
                    Err(error) => {
                        self.favorite_overrides.remove(&key);
                        self.notice(favorite_error(error));
                    }
                }
            }
            Event::FavoriteIds(ids) => {
                let pending = &self.favorite_pending;
                self.favorite_overrides.retain(|key, (wanted, changed)| {
                    pending.contains(key)
                        || (changed.elapsed() < FAVORITE_GRACE && ids.contains(key) != *wanted)
                });
                self.favorite_index = Some(ids);
            }
            Event::SuggestLess(key, wanted, result) => {
                if !self.suggest_less_pending.remove(&key) {
                    return;
                }
                match result {
                    Ok(changed) => {
                        let now = Instant::now();
                        self.suggest_less_overrides.insert(key, (wanted, now));
                        self.suggest_less_overrides.insert(changed, (wanted, now));
                        self.notice(if wanted {
                            t("Apple Music будет реже предлагать похожее.")
                        } else {
                            t("Отметка «Предлагать меньше» снята.")
                        });
                    }
                    Err(error) => {
                        self.suggest_less_overrides.remove(&key);
                        self.notice(suggest_less_error(error));
                    }
                }
            }
            Event::SuggestLessIds(ids) => {
                let pending = &self.suggest_less_pending;
                self.suggest_less_overrides.retain(|key, (wanted, changed)| {
                    pending.contains(key)
                        || (changed.elapsed() < FAVORITE_GRACE && ids.contains(key) != *wanted)
                });
                self.suggest_less_index = Some(ids);
            }
            Event::Library(key, wanted, result) => {
                if !self.library_pending.remove(&key) {
                    return;
                }
                match result {
                    Ok(changed) => {
                        let now = Instant::now();
                        let playlist = key.kind == crate::catalog::FavoriteKind::Playlist;
                        let removed_playlist = !wanted && playlist;
                        if removed_playlist { self.playlists.forget(&key.id); }
                        let leave_playlist = removed_playlist && self.view == View::Collection
                            && self.collection.as_ref().is_some_and(|item| item.id == key.id);
                        self.library_overrides.insert(key, (wanted, now));
                        self.library_overrides.insert(changed, (wanted, now));
                        self.pages.retain(|(query, _)| match query {
                            ViewQuery::LibraryPlaylists => !playlist,
                            ViewQuery::LibraryAlbums | ViewQuery::LibrarySongs | ViewQuery::LibraryArtists => playlist,
                            _ => true,
                        });
                        if !playlist { self.library_artists = None; }
                        self.notice(if wanted {
                            t("Добавлено в медиатеку Apple Music.")
                        } else {
                            t("Удалено из медиатеки Apple Music.")
                        });
                        self.send(Command::LibraryIds);
                        if leave_playlist {
                            self.view = View::Library;
                            self.library_tab = LibraryTab::Playlists;
                            self.collection = None;
                        }
                        if self.view == View::Library {
                            self.refresh();
                        }
                    }
                    Err(error) => {
                        self.library_overrides.remove(&key);
                        self.notice(library_error(error));
                    }
                }
            }
            Event::LibraryIds(ids) => {
                let pending = &self.library_pending;
                self.library_overrides.retain(|key, (wanted, changed)| {
                    pending.contains(key)
                        || (changed.elapsed() < FAVORITE_GRACE && ids.contains(key) != *wanted)
                });
                self.library_index = Some(ids);
            }
            Event::StationTracks(id, station, result) => self.station_tracks(id, &station, result),
            Event::Wave(id, mode, result) if id == self.generation && self.wave_pending => {
                // Loopy can stop the core while waiting for the next track, leaving it idle.
                // A user stop explicitly cancels the request instead.
                self.wave_pending = false;
                let from_search = self.search_wave.take() == Some(mode);
                if (!from_search && self.settings.extensions.wave_mode != mode)
                    || !self.settings.queue.upcoming.is_empty()
                {
                    return;
                }
                match result.map(|mut tracks| {
                    tracks.retain(|t| t.playable() && !t.blocked(&self.settings.blocked_artists)
                        && !self.settings.queue.current.as_ref().is_some_and(|current| t.same_song(current)));
                    tracks
                }) {
                    Ok(tracks) if !tracks.is_empty() => {
                        self.settings.queue.end_list();
                        self.settings.queue.upcoming = tracks;
                        self.changed();
                        if !from_search || self.state.status == Playback::Ended {
                            self.next(false);
                        }
                    }
                    Ok(_) => self.notice(t("Волна не нашла подходящих треков.")),
                    Err(error) => self.notice(error.message()),
                }
            }
            Event::ArtistData(id, provider, info) => {
                if let Some((artist_id, request)) = self.artist_data_active.get(&provider)
                    && id == *request
                {
                    if info.is_none() && self.artist_data.contains_key(&provider) {
                        // Failed refresh after a disk preview. Do not mask it with a negative cache entry.
                        return;
                    }
                    if self.artist_data_cache.len() >= 48 {
                        self.artist_data_cache.clear();
                    }
                    let lifetime = info.as_ref().map_or(Duration::from_secs(60), |info| info.cache_lifetime);
                    self.artist_data_cache
                        .insert((artist_id.clone(), provider), (Instant::now() + lifetime, info.clone()));
                    if let Some(info) = info {
                        self.artist_data.insert(provider, info);
                    }
                }
            }
            Event::Lyrics(id, result) if id == self.lyrics_id => {
                if let Err(error) = &result {
                    crate::journal::info("lyrics", format!("no lyrics for the current song: {error:?}"));
                }
                if let (Ok(lyrics), Some(track)) = (&result, &self.settings.queue.current) {
                    if self.lyrics_cache.len() >= 24
                        && let Some(key) = self
                            .lyrics_cache
                            .iter()
                            .min_by_key(|(_, (created, _))| *created)
                            .map(|(key, _)| key.clone())
                    {
                        self.lyrics_cache.remove(&key);
                    }
                    self.lyrics_cache.insert(
                        (track.id.clone(), track.store.clone()),
                        (Instant::now(), lyrics.clone()),
                    );
                }
                self.lyrics = Some(result);
            }
            Event::Notice(message) => self.notice(message),
            Event::AuthStage(stage) => self.login.stage(stage),
            Event::AuthFinished(result) if !self.recovery.restart_login => self.login.finish(result),
            _ => {}
        }
    }

    pub(super) fn send(&self, command: Command) {
        if let Some(engine) = &self.engine {
            engine.send(command);
        }
    }

    /// Asks for a newer release when the user allows it and a day has passed since the last time.
    pub(super) fn check_updates_when_due(&mut self) {
        let now = time::OffsetDateTime::now_utc().unix_timestamp();
        if self.engine.is_none() || !self.settings.check_updates || !crate::update::due(self.settings.update_checked_at, now) {
            return;
        }
        self.check_updates();
    }

    pub(super) fn check_updates(&mut self) {
        if self.engine.is_none() || matches!(self.update_state, UpdateState::Checking | UpdateState::Installing) {
            return;
        }
        self.update_state = UpdateState::Checking;
        self.settings.update_checked_at = time::OffsetDateTime::now_utc().unix_timestamp();
        self.changed();
        self.send(Command::CheckUpdate);
    }

    pub(super) fn install_update(&mut self) {
        if self.engine.is_some() && !matches!(self.update_state, UpdateState::Checking | UpdateState::Installing)
            && let Some(release) = self.update.as_ref().filter(|r| r.installable())
        {
            self.update_state = UpdateState::Installing;
            self.send(Command::InstallUpdate(release.clone()));
        }
    }

    pub(super) fn notice(&mut self, text: &'static str) {
        // What the user was told is what they will describe: the log keeps it beside the cause.
        crate::journal::info("notice", text);
        self.notice = Some((text, Instant::now()));
    }

    pub(super) fn has_catalog(&self) -> bool {
        matches!(self.connection, Connection::Ready { store: Some(_), .. })
    }

    pub(super) fn navigate(&mut self, target: View) {
        if target != self.view {
            self.remember_view();
            self.view = target;
            self.artist_info = false;
            self.refresh();
        }
    }

    pub(super) fn open_collection(&mut self, collection: Collection) {
        if self.view == View::Collection && self.collection.as_ref() == Some(&collection) {
            return;
        }
        self.remember_view();
        self.collection = Some(collection);
        self.view = View::Collection;
        self.artist_info = false;
        self.refresh();
    }

    pub(super) fn open_artist_for(&mut self, track: &Track) {
        if self.has_catalog() && !track.artist.trim().is_empty() {
            self.open_track_collection(track, "artist-of-song", &track.artist);
        }
    }

    fn open_track_collection(&mut self, track: &Track, kind: &str, name: &str) {
        self.open_collection(Collection {
            id: track.id.clone(),
            kind: kind.into(),
            name: name.to_owned(),
            artist: String::new(),
            store: track.store.clone(),
            art: None,
            genre: String::new(),
            year: String::new(),
            explicit: false,
            artist_id: None,
            artist_credits: Vec::new(),
            release_date: String::new(),
            copyright: String::new(),
            track_count: None,
            editorial_summary: None,
            wide_art: false,
            small_art: false,
            portrait_art: None,
            biography: None,
            origin: None,
            born_or_formed: None,
            motion_square: None,
            motion_tall: None,
            motion_wide: None,
            name_logo: None,
            url: None,
            live: false,
            can_edit: false,
            folder_id: None,
            folder_name: None,
        });
    }

    fn location(&self) -> Location {
        Location {
            view: self.view,
            collection: self.collection.clone(),
            library_tab: self.library_tab,
        }
    }

    fn restore_location(&mut self, location: Location) {
        self.view = location.view;
        self.collection = location.collection;
        self.library_tab = location.library_tab;
        self.artist_info = false;
        self.refresh();
    }

    fn remember_view(&mut self) {
        if self.navigation.len() == 40 {
            self.navigation.remove(0);
        }
        self.navigation.push(self.location());
        self.forward.clear();
    }

    pub(super) fn go_back(&mut self) {
        if let Some(location) = self.navigation.pop() {
            self.forward.push(self.location());
            self.restore_location(location);
        }
    }

    pub(super) fn go_forward(&mut self) {
        if let Some(location) = self.forward.pop() {
            self.navigation.push(self.location());
            self.restore_location(location);
        }
    }

    pub(super) fn can_go_back(&self) -> bool {
        !self.navigation.is_empty()
    }

    pub(super) fn can_go_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    pub(super) fn select_library_tab(&mut self, tab: LibraryTab) {
        self.open_library_tab(tab, false);
    }

    fn open_library_tab(&mut self, tab: LibraryTab, force: bool) {
        if self.view != View::Library || self.library_tab != tab {
            self.remember_view();
            self.view = View::Library;
            self.library_tab = tab;
            self.artist_info = false;
        } else if !force { return; }
        self.request_page(force);
    }

    pub(super) fn active_library_tab(&self) -> Option<LibraryTab> {
        if self.view == View::Library {
            Some(self.library_tab)
        } else if self.view == View::Collection
            && self
                .collection
                .as_ref()
                .is_some_and(|item| item.kind == "library-artists")
            && self.library_artists.is_some()
        {
            Some(LibraryTab::Artists)
        } else {
            None
        }
    }

    pub(super) fn open_current_album(&mut self) {
        if let Some(track) = self.settings.queue.current.clone()
            && track.in_catalog()
            && self.has_catalog()
            && !track.album.is_empty()
        {
            self.open_track_collection(&track, "album-of-song", &track.album);
        }
    }

    pub(super) fn changed(&mut self) {
        self.sync_next();
        self.dirty = Some(Instant::now());
    }

    pub(super) fn settings_snapshot(&self) -> Settings {
        let mut settings = self.settings.clone();
        self.together.restore_personal_queue(&mut settings.queue.upcoming);
        settings
    }

    /// Persists the place in the current song in its own file so normal closes, updates, and
    /// forced watchdog restarts all return to the same second.
    pub(super) fn remember_position(&mut self) {
        self.persist_position(false);
    }

    /// Flushes the exact current playback position immediately before an orderly shutdown.
    pub(super) fn flush_position(&mut self) {
        self.persist_position(true);
        if let Some(writer) = self.position_writer.take() {
            writer.finish();
        }
    }

    fn queue_position(&mut self, place: Option<crate::model::PlaybackPosition>) {
        if self.file.as_os_str().is_empty() {
            return;
        }
        if self.position_writer.is_none() {
            self.position_writer = PositionWriter::start(self.file.clone());
        }
        if let Some(writer) = &self.position_writer
            && writer.send.send(place.clone()).is_ok()
        {
            self.remembered = place;
        } else {
            self.position_writer = None;
            crate::journal::warn("player", "playback position writer unavailable");
        }
    }

    fn persist_position(&mut self, force: bool) {
        if self.settings.read_only
            || self.radio.is_some()
            || !matches!(self.state.status, Playback::Playing | Playback::Paused | Playback::Ended)
        {
            return;
        }
        let Some(track) = &self.settings.queue.current else { return };
        let position_ms = if self.state.status == Playback::Ended { 0 } else { self.position() };
        let playing = self.state.status == Playback::Playing;
        if !force
            && self.remembered.as_ref().is_some_and(|saved| {
                saved.track_id == track.id
                    && saved.playing == playing
                    && saved.position_ms.abs_diff(position_ms) < 1_000
            })
        {
            return;
        }
        let place = crate::model::PlaybackPosition {
            track_id: track.id.clone(),
            position_ms,
            playing,
        };
        if !force && self.remembered.as_ref() == Some(&place) {
            return;
        }
        self.queue_position(Some(place));
    }

    /// Restores the current song's saved position; pressing Play continues from there, and a
    /// watchdog restart resumes playback automatically when the song was playing.
    pub(super) fn restore_position(&mut self, auto_resume: bool) {
        let Some(track) = &self.settings.queue.current else { return };
        if let Some(saved) =
            crate::model::PlaybackPosition::load_for(&self.file, &track.id, track.duration)
        {
            self.state.position = saved.position_ms;
            self.state.duration = track.duration;
            self.resume_on_ready = auto_resume && saved.playing;
            self.remembered = Some(saved);
        }
    }

    pub(super) fn save(&mut self) {
        if self.settings_write.is_some() || self.dirty.take().is_none() {
            return;
        }
        let snapshot = self.settings_snapshot();
        let path = self.file.clone();
        let (done, result) = std::sync::mpsc::channel();
        tokio::task::spawn_blocking(move || {
            let _ = done.send(snapshot.save(&path).is_ok());
        });
        self.settings_write = Some(result);
    }

    pub(super) fn poll_settings_write(&mut self) -> bool {
        let Some(write) = &self.settings_write else {
            return false;
        };
        let result = match write.try_recv() {
            Ok(result) => result,
            Err(std::sync::mpsc::TryRecvError::Empty) => return false,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => false,
        };
        self.settings_write = None;
        // Keep a failed snapshot dirty for shutdown without retrying on every UI tick.
        self.retry_settings_on_close = !result;
        if !result {
            self.notice(t("Не удалось сохранить настройки и очередь."));
        }
        !result
    }

    pub(super) fn flush_settings(&mut self) {
        self.finish_local(crate::model::PlayOutcome::Stopped);
        self.flush_position();
        let failed = self
            .settings_write
            .take()
            .map_or(self.retry_settings_on_close, |write| write.recv() != Ok(true));
        self.retry_settings_on_close = false;
        if (self.dirty.take().is_some() || failed) && self.settings_snapshot().save(&self.file).is_err() {
            self.notice(t("Не удалось сохранить настройки и очередь."));
        }
    }

    pub(super) fn reconnect(&mut self) {
        self.stores.clear();
        self.stores_error = None;
        self.connection = Connection::Connecting(t("Проверяем Native Core…"));
        self.normalization_supported = None;
        self.device_selection_supported = None;
        self.exclusive_mode_supported = None;
        self.equalizer_supported = None;
        self.last_fallback_notice = None;
        self.send(Command::Connect(
            self.settings.core.clone(),
            self.effective_volume(),
            self.settings.prewarm,
        ));
        let output_cfg = crate::signal_path::OutputConfig {
            device_id: self.settings.audio_device_id.clone(),
            exclusive: self.settings.wasapi_exclusive,
        }
        .normalized();
        if output_cfg.device_id != "default" || output_cfg.exclusive {
            self.send(Command::OutputConfig(output_cfg));
        }
        if self.settings.normalization != crate::model::Normalization::Off {
            self.send(Command::Normalization(self.settings.normalization));
        }
        if self.settings.eq.enabled || self.settings.eq.night {
            self.send(Command::Equalizer(Box::new(self.settings.eq.clone())));
        }
    }

    pub(super) fn refresh_audio_devices(&mut self) {
        self.send(Command::RefreshDevices);
    }

    pub(super) fn sync_equalizer(&mut self) {
        self.settings.eq.ensure_valid();
        self.changed();
        self.send(Command::Equalizer(Box::new(self.settings.eq.clone())));
    }

    pub(super) fn set_audio_output(&mut self, device_id: String, exclusive: bool) {
        let cfg = crate::signal_path::OutputConfig {
            device_id,
            exclusive,
        }
        .normalized();
        let device_changed = self.settings.audio_device_id != cfg.device_id;
        self.settings.audio_device_id = cfg.device_id.clone();
        self.settings.wasapi_exclusive = cfg.exclusive;
        self.last_fallback_notice = None;
        if device_changed && self.settings.eq.apply_device_binding(&cfg.device_id).is_some() {
            self.send(Command::Equalizer(Box::new(self.settings.eq.clone())));
            self.notice(t("Применён пресет эквалайзера для выбранного устройства."));
        }
        self.changed();
        self.send(Command::OutputConfig(cfg));
    }

    pub(super) fn retry_when_due(&mut self) {
        if !self.recovery.retry_at.is_some_and(|at| Instant::now() >= at) {
            return;
        }
        self.recovery.retry_at = None;
        match self.connection {
            Connection::Ready { .. } => self.send(Command::RetryCatalog),
            Connection::Fault(_) => self.reconnect(),
            _ => {}
        }
    }

    pub(super) fn cancel_interruption(&mut self) {
        self.recovery.interrupted = false;
        self.recovery.resume_until = None;
        self.recovery.restart_login = false;
    }

    fn restart_interrupted(&mut self) {
        let counted = self.logged_playback == Some(self.generation);
        if let Some(station) = self.radio.clone() {
            self.play_station(station);
        } else if let Some(track) = self.settings.queue.current.clone() {
            self.launch_at(track, self.state.position);
            if counted {
                self.logged_playback = Some(self.generation);
            }
            self.continue_station();
        }
    }

    pub(super) fn clear_catalog(&mut self) {
        self.edit_revision=self.edit_revision.wrapping_add(1);
        self.scan=Scan{id:self.scan.id.wrapping_add(1),..Default::default()};
        self.relinking = None;
        self.stage_motion.clear();
        self.lyrics_cache.clear();
        self.timing_attempt = 0;
        self.playlists.disconnect();
        self.artwork_uploading = None;
        self.authorized_devices = None;
        self.devices_loading = false;
        self.deauthorizing_device = None;
        if matches!(self.confirmation, Some(Confirmation::RemovePlaylist(_) | Confirmation::DeauthorizeDevice(_))) {
            self.confirmation = None;
        }
        self.wave_pending = false;
        self.search_wave = None;
        self.request += 1;
        self.pages.clear();
        self.page_query = None;
        self.page = None;
        self.refresh_artist_data();
        self.library_artists = None;
        self.pending_collection = None;
        self.favorite_index = None;
        self.favorite_overrides.clear();
        self.favorite_pending.clear();
        self.suggest_less_index = None;
        self.suggest_less_overrides.clear();
        self.suggest_less_pending.clear();
        self.play_activity.clear();
        self.library_index = None;
        self.library_overrides.clear();
        self.library_pending.clear();
    }

    pub(super) fn collection_action(&mut self, item: Collection, action: CollectionAction) {
        if !self.playable() || !self.has_catalog() || !supports_collection_play(&item) {
            return;
        }
        self.pending_collection = None;
        let query = ViewQuery::Collection(Box::new(item.clone()));
        let local = self
            .page
            .as_ref()
            .and_then(|result| result.as_ref().ok())
            .filter(|page| {
                page.collection.as_ref().is_some_and(|current| {
                    current.id == item.id
                        && current.kind == item.kind
                        && current.store == item.store
                })
            })
            .cloned()
            .or_else(|| {
                self.pages
                    .iter()
                    .find(|(cached, _)| cached == &query)
                    .map(|(_, page)| page.clone())
            });
        if let Some(page) = local {
            self.finish_collection_action(&page, action);
        } else {
            self.collection_request += 1;
            self.pending_collection = Some(action);
            self.send(Command::CollectionTracks(
                self.collection_request,
                Box::new(item),
            ));
        }
    }

    fn finish_collection_action(&mut self, page: &Page, action: CollectionAction) {
        let tracks = page
            .groups
            .iter()
            .flat_map(|group| &group.tracks)
            .filter(|track| track.playable())
            .cloned()
            .collect::<Vec<_>>();
        self.notice = None;
        if tracks.is_empty() {
            self.notice(t("В подборке нет доступных треков."));
            return;
        }
        match action {
            CollectionAction::Playlist => self.choose_playlist(tracks),
            CollectionAction::Download => if let Some(item)=&page.collection{
                self.download_group(item,tracks);
            } else {self.download_tracks(tracks);},
            CollectionAction::Play => self.play_collection(tracks, false),
            CollectionAction::Shuffle => self.play_collection(tracks, true),
            CollectionAction::Next | CollectionAction::Append => {
                if !self.can_edit_queue() { return; }
                self.edits.add(&mut self.settings.queue, tracks, matches!(action, CollectionAction::Next));
                self.changed();
                self.notice(t("Треки добавлены в очередь."));
            }
        }
    }

    pub(super) fn playable(&self) -> bool {
        matches!(self.connection, Connection::Ready { .. })
    }

    pub(super) fn warm(&self, track: Track) {
        if self.settings.prewarm && matches!(self.state.status, Playback::Idle | Playback::Ended) {
            self.send(Command::Warm(track, self.settings.quality));
        }
    }

    /// A one-song search has no album order. Keep explicit queue additions
    /// and fetch a finite continuation without changing global autoplay.
    pub(super) fn play_search_result(&mut self, track: Track) {
        if !self.playable() || !track.playable() { return; }
        self.settings.queue.upcoming.retain(|t| t.queued_by_user || t.room_hint);
        self.play(track.clone());
        if !self.has_catalog() || !track.in_catalog() || !self.settings.queue.upcoming.is_empty() { return; }
        let mode = match self.settings.extensions.wave_mode {
            WaveMode::Off => WaveMode::Flow,
            mode => mode,
        };
        let recent = self.settings.queue.recent().take(16).map(|t| t.id.clone()).collect();
        self.wave_pending = true;
        self.search_wave = Some(mode);
        self.send(Command::Wave(self.generation, mode, track, recent, self.settings.blocked_artists.clone()));
    }

    pub(super) fn play(&mut self, track: Track) {
        if !self.playable() {
            self.notice(t("Подключите Apple Music в настройках."));
            return;
        }
        let records = self.play_activity.on_skipped(
            crate::catalog::PlayEndReason::ManuallySelectedDifferentItem,
            self.position(),
            Self::now_ms(),
        );
        self.emit_play_activity(records);
        self.play_container_id = self.collection.as_ref().map(|item| item.id.clone());
        let track = self.settings.queue.start(track);
        self.launch(track);
    }

    pub(super) fn launch(&mut self, track: Track) {
        self.launch_at(track, 0);
    }

    fn playback_id<'a>(&'a self, track: &'a Track) -> &'a str {
        if self.is_downloaded(track.library_id()) {return track.library_id();}
        if track.store != self.active_storefront() || self.is_downloaded(&track.id) {
            return &track.id;
        }
        self.settings.queue.playback_id(track)
    }

    fn playback_track(&mut self, mut track: Track) -> Track {
        let id = self.playback_id(&track);
        if id != track.id {
            let id=id.to_owned();
            track.set_media(&id);
            self.settings.queue.current = Some(track.clone());
        }
        track
    }

    pub(super) fn relinking_next(&self) -> bool {
        self.relinking.as_ref() == Some(&self.state.next_track_id)
    }

    fn forget_media(&mut self, store:&str,id:&str) {
        self.stage_motion.clear();
        self.lyrics_cache.remove(&(id.to_owned(),store.to_owned()));
        self.timing_attempt=0;
        self.edits=Default::default();
    }

    pub(super) fn check_queue(&mut self) {
        let id=self.scan.id.wrapping_add(1);
        if self.scan.active {
            self.scan.id=id;
            self.scan.active=false;
            self.send(Command::CheckQueue(id,vec![]));
            return;
        }
        let mut seen=HashSet::new();
        let q=&self.settings.queue;
        let mut tracks=q.current.iter().chain(&q.upcoming)
            .filter(|t|t.in_catalog() && t.store==self.active_storefront() && !self.is_downloaded(t.library_id())
                && !self.is_downloaded(&t.id) && self.playback_id(t)==t.id && seen.insert(t.id.as_str()))
            .map(|t|(t.clone(),self.scan.failed.contains(&t.id))).collect::<Vec<_>>();
        tracks.sort_by_key(|(_,known)|!*known);
        self.scan=Scan{id,total:tracks.len(),active:!tracks.is_empty(),failed:std::mem::take(&mut self.scan.failed),..Default::default()};
        self.send(Command::CheckQueue(id,tracks));
    }

    pub(super) fn apply_reissue(&mut self,i:usize,choice:Option<usize>){
        if !self.can_edit_queue(){return;}
        let Some((old,options,applied))=self.scan.pairs.get_mut(i) else{return};
        if *applied==choice.is_some(){return;}
        let Some(new)=choice.map_or(Some(None),|k|options.get(k).map(Some)) else{return};
        if self.settings.queue.set_reissue(old,new) {
            *applied=choice.is_some();
            let old=old.clone();
            self.forget_media(&old.store,&old.id);
            self.changed();
        }
    }

    fn check_catalog_id(&mut self) {
        let current = self.state.status == Playback::Error
            && self.state.error.as_deref() == Some("trackUnavailable");
        let (candidate, id) = if current {
            (self.settings.queue.current.as_ref(), &self.state.track_id)
        } else if self.state.next_status == "trackUnavailable"
            && matches!(self.state.status, Playback::Playing | Playback::Buffering)
            && (self.state.next_entry == 0 || self.scheduled_entry == self.state.next_entry)
            && self.scheduled_next.as_deref() == Some(&self.state.next_track_id)
        {
            (self.deck_candidate(), &self.state.next_track_id)
        } else {
            return;
        };
        if self.relinking.as_ref() == Some(id) {
            return;
        }
        if let Some(track) = candidate
            && self.radio.is_none() && self.has_catalog() && track.in_catalog()
            && track.store == self.active_storefront() && self.playback_id(track) == id
            && self.relink_attempted.as_ref() != Some(id)
        {
            let mut track = track.clone();
            track.id.clone_from(id);
            self.scan.failed.insert(track.id.clone());
            self.relinking = Some(track.id.clone());
            self.relink_attempted = Some(track.id.clone());
            self.send(Command::Relink(self.generation, track));
        } else if current {
            self.notice(CoreError::TrackUnavailable.message());
        }
    }

    fn deck_candidate(&self) -> Option<&Track> {
        if self.radio.is_some() || self.settings.repeat == Repeat::One
            || self.sleep == Some(SleepTimer::AfterSong) || self.current_markers().is_some()
        {
            return None;
        }
        let next = self.settings.queue.upcoming.iter().find(|t|
            t.queued_by_user || t.room_hint || !t.blocked(&self.settings.blocked_artists))?;
        (next.playable() && (next.store.is_empty() || next.store == self.active_storefront())
            && self.markers_for(&next.id, next.duration).is_none()).then_some(next)
    }

    fn request_timings(&mut self) {
        use crate::model::CrossfadeMode;
        if self.settings.crossfade_mode != CrossfadeMode::Auto || self.state.attempt == 0
            || self.timing_attempt == self.state.attempt || self.state.next_entry != self.scheduled_entry
            || self.state.next_status == "trackUnavailable" { return; }
        let (Some(a), Some(b)) = (&self.settings.queue.current, self.deck_candidate()) else { return };
        if self.playback_id(b) != self.state.next_track_id { return; }
        let mut pair = Box::new([a.clone(), b.clone()]);
        for track in pair.iter_mut() { track.id = self.playback_id(track).to_owned(); }
        let cached = self.lyrics.as_ref().and_then(|v| v.as_ref().ok()).cloned()
            .or_else(|| self.lyrics_cache.get(&(a.id.clone(), a.store.clone()))
                .filter(|(at, _)| at.elapsed() < Duration::from_secs(1800)).map(|(_, l)| l.clone()));
        self.timing_attempt = self.state.attempt;
        self.send(Command::MixLyrics(self.state.attempt, pair, self.settings.spicy_lyrics, cached));
    }

    fn identify_pair(&mut self) {
        let q = &mut self.settings.queue;
        if let Some(track) = &mut q.current && track.entry == 0 { track.fresh_entry(); }
        let current = q.current.as_ref().map_or(0, |t| t.entry);
        if let Some(track) = q.upcoming.iter_mut().find(|t|
            t.queued_by_user || t.room_hint || !t.blocked(&self.settings.blocked_artists))
            && (track.entry == 0 || track.entry == current)
        {
            track.fresh_entry();
        }
    }

    fn preserve_join(&self) -> &'static str {
        self.deck_candidate().map_or("", |t| self.settings.queue.preserve_join(t, self.settings.shuffle))
    }

    fn sync_next(&mut self) {
        if !self.state.two_deck || !matches!(self.state.status, Playback::Playing | Playback::Paused | Playback::Buffering) {
            return;
        }
        self.identify_pair();
        let entry = self.deck_candidate().map_or(0, |t| t.entry);
        let next = self.deck_candidate().map(|t| self.playback_id(t));
        let preserve = self.preserve_join();
        if next != self.scheduled_next.as_deref() || entry != self.scheduled_entry || self.preserve != preserve {
            self.scheduled_next = next.map(str::to_owned);
            self.scheduled_entry = entry;
            self.preserve = preserve;
            if let Some(t)=self.deck_candidate().cloned() {
                self.staged_entries.push_front(self.media_track(t));
                self.staged_entries.truncate(16);
            }
            self.send(Command::SetNext(self.generation, self.scheduled_next.clone(), entry, preserve));
        }
    }

    fn count_output(&mut self, next: &State, joining: bool) {
        if self.logged_playback != Some(self.generation) || self.radio.is_some() { return; }
        let delta = crate::stats::heard_delta(&self.state, next, self.synced.elapsed().as_millis() as u64, joining);
        let outcome = (joining || next.status == Playback::Ended).then_some(crate::model::PlayOutcome::Finished);
        if self.settings.queue.count_heard(delta, outcome) { self.dirty = Some(Instant::now()); }
    }

    fn finish_local(&mut self, outcome: crate::model::PlayOutcome) {
        if self.logged_playback == Some(self.generation) && self.settings.queue.count_heard(0,Some(outcome)) {
            self.dirty = Some(Instant::now());
        }
    }

    fn begin_song(&mut self, track: &Track, position: u64) -> u64 {
        self.edits = Default::default();
        self.staged_entries.clear();
        self.relinking = None;
        self.relink_attempted = None;
        self.cancel_interruption();
        self.resume_on_ready = false;
        self.radio = None;
        // Any song but the station's own ends a song station.
        if self.station_flow.as_ref().is_some_and(|flow| !flow.plays(&track.id)) {
            self.station_flow = None;
        }
        self.pending_collection = None;
        self.pending_seek = None;
        self.skip_from = None;
        self.last_auto_seek = None;
        let position = self.markers_for(&track.id, track.duration)
            .map_or(position, |marks| marks.playable_position(position));
        self.wave_pending = false;
        self.search_wave = None;
        self.generation += 1;
        self.state = State {
            status: Playback::Buffering,
            duration: track.duration,
            position,
            ..State::default()
        };
        self.seek = None;
        self.synced = Instant::now();
        self.refresh_cover_tone();
        self.ttml_once = None;
        if self.wants_lyrics() {
            self.refresh_lyrics();
        } else {
            // Closing the panel already cancelled the request. A hidden
            // launch must clear temporary lyrics without issuing a new one.
            self.lyrics = None;
        }
        self.changed();
        position
    }

    pub(super) fn launch_at(&mut self, track: Track, position: u64) {
        if !self.recovery.interrupted && self.state.status == Playback::Playing {
            self.finish_local(crate::model::PlayOutcome::Skipped);
        }
        let fade_in = self.fade_out.take().is_some();
        self.identify_pair();
        let mut track = self.playback_track(track);
        if let Some(t) = &self.settings.queue.current { track.entry = t.entry; }
        let position = self.begin_song(&track, position);
        let next = self.deck_candidate().map(|item| {
            let mut next = Box::new(item.clone());
            self.playback_id(item).clone_into(&mut next.id);
            next
        });
        if let Some(t)=&next {self.staged_entries.push_front(t.as_ref().clone());}
        self.scheduled_entry = next.as_ref().map_or(0, |t| t.entry);
        self.scheduled_next = next.as_ref().map(|t| t.id.clone());
        self.preserve = self.preserve_join();
        self.send(Command::Play {
            preserve: self.preserve,
            generation: self.generation,
            track,
            position,
            next,
            quality: self.settings.quality,
        });
        if fade_in {
            let ms = self.effective_crossfade_ms();
            if ms > 0 {
                self.send(Command::Fade { to: self.effective_volume(), over: Duration::from_millis(ms) });
            } else {
                self.send(Command::Volume(self.effective_volume()));
            }
        }
    }

    pub(super) fn stop(&mut self) {
        self.finish_local(crate::model::PlayOutcome::Stopped);
        self.relinking = None;
        if self.recovery.interrupted {
            self.cancel_interruption();
            self.state = State::default();
        }
        self.resume_on_ready = false;
        if self.state.status != Playback::Idle || self.state.position > 0 {
            self.remembered = None;
            if !self.settings.read_only {
                self.queue_position(None);
            }
        }
        self.wave_pending = false;
        self.search_wave = None;
        self.station_flow = None;
        self.pending_collection = None;
        self.pending_seek = None;
        self.seek = None;
        self.skip_from = None;
        self.last_auto_seek = None;
        // An Ended event already on its way must not advance the queue after Stop.
        let records = self.play_activity.on_stopped(self.position(), Self::now_ms());
        self.emit_play_activity(records);
        self.end_gate.consume(self.generation, Playback::Ended);
        self.send(Command::Stop(self.generation));
        self.cancel_fade();
    }

    pub(super) fn toggle(&mut self) {
        self.cancel_fade();
        if self.recovery.interrupted {
            if self.has_catalog() {
                self.restart_interrupted();
            } else {
                self.recovery.resume_until = None;
                self.notice(self.connection_message());
            }
            return;
        }
        if !self.playable() {
            self.notice(t("Подключите Apple Music в настройках."));
            return;
        }
        match self.state.status {
            Playback::Playing | Playback::Paused | Playback::Buffering => {
                self.send(Command::Toggle)
            }
            _ => {
                if let Some(station) = self.radio.clone() {
                    self.play_station(station);
                } else if let Some(track) = self.settings.queue.current.clone() {
                    // Not yet played since the start or a stop: go on from where it was.
                    let position = if self.state.status == Playback::Idle { self.state.position } else { 0 };
                    self.launch_at(track, position);
                } else {
                    self.next(false);
                }
            }
        }
    }

    pub(super) fn next(&mut self, ended: bool) {
        if !ended {
            let records = self.play_activity.on_skipped(
                crate::catalog::PlayEndReason::TrackSkipped,
                self.position(),
                Self::now_ms(),
            );
            self.emit_play_activity(records);
        }
        if self.playable()
            && let Some(track) =
                self.settings
                    .queue
                    .next_allowed(ended, self.settings.repeat, self.settings.shuffle, &self.settings.blocked_artists)
        {
            self.launch(track);
            self.continue_station();
        } else if self.playable() && self.continue_station() {
            // The station's next songs arrive with `Event::StationTracks`.
        } else if self.playable()
            && self.settings.extensions.wave_mode != WaveMode::Off
            && !self.wave_pending
            && let Some(seed) = self.settings.queue.current.clone()
        {
            self.wave_pending = true;
            let recent = self
                .settings
                .queue
                .recent()
                .take(16)
                .map(|track| track.id.clone())
                .collect();
            self.send(Command::Wave(
                self.generation,
                self.settings.extensions.wave_mode,
                seed,
                recent,
                self.settings.blocked_artists.clone(),
            ));
        }
    }

    pub(super) fn refresh_artist_data(&mut self) {
        let extensions = &self.settings.extensions;
        let source = extensions.artist_listeners;
        let artist = self.page.as_ref()
            .and_then(|result| result.as_ref().ok())
            .and_then(|page| Some((page, page.collection.as_ref()?)))
            .filter(|(_, item)| self.view == View::Collection && item.kind == "artists" && extensions.artist_data);
        for provider in Provider::ALL {
            let target = artist.filter(|_| provider.enabled(source) && provider.allowed(extensions.artist_providers));
            let previous = self.artist_data_active.get(&provider).map(|(id, _)| id.as_str());
            if previous == target.map(|(_, item)| item.id.as_str()) {
                continue;
            }
            self.artist_data_request += 1;
            let request = self.artist_data_request;
            self.artist_data.remove(&provider);
            self.artist_data_active.remove(&provider);

            let lookup = target.and_then(|(page, artist)| {
                self.artist_data_active.insert(provider, (artist.id.clone(), request));
                let key = (artist.id.clone(), provider);
                if let Some((_, info)) = self.artist_data_cache.get(&key)
                    .filter(|(expires, _)| Instant::now() < *expires)
                {
                    if let Some(info) = info {
                        self.artist_data.insert(provider, info.clone());
                    }
                    return None;
                }
                let songs = page.groups.iter()
                    .filter(|group| group.title == ArtistSection::TopSongs.title())
                    .flat_map(|group| &group.tracks)
                    .take(20)
                    .map(|track| track.title.clone())
                    .collect();
                Some(Lookup {
                    apple_id: artist.id.clone(),
                    name: artist.name.clone(),
                    songs,
                })
            });
            self.send(Command::ArtistData(request, provider, lookup));
        }
    }

    /// Back, as on every player: a few seconds into the song it starts the song again; a press
    /// near its start goes to the song before.
    pub(super) fn previous(&mut self) {
        if !self.playable() || self.radio.is_some() {
            return;
        }
        let first = self.current_markers().map_or(0, |m| m.playable_position(0));
        if matches!(self.state.status, Playback::Playing | Playback::Paused)
            && self.position().saturating_sub(first) > RESTART_AFTER_MS
        {
            self.seek_to(first);
        } else if let Some(track) = self.settings.queue.previous(&self.settings.blocked_artists) {
            self.launch(track);
        }
    }

    pub(super) fn track_action(&mut self, track: &Track, action: TrackAction) {
        if matches!(action, TrackAction::Next | TrackAction::Queue | TrackAction::Remove(_) | TrackAction::Shift(..) | TrackAction::Jump(_)) {
            if !self.can_edit_queue() {return;}
            if let TrackAction::Remove(i) | TrackAction::Shift(i,_) | TrackAction::Jump(i)=action
                && track.entry!=0 && self.settings.queue.upcoming.get(i).is_none_or(|t|t.entry!=track.entry) {return;}
        }
        match action {
            TrackAction::Play => self.play(track.clone()),
            TrackAction::Playlist => self.choose_playlist(vec![track.clone()]),
            TrackAction::Next => {
                self.edits.add(&mut self.settings.queue, vec![track.clone()], true);
                self.changed();
                self.notice(t("Трек будет следующим в очереди."));
            }
            TrackAction::Queue => {
                let first = !self.settings.queue.has_manual_tracks();
                self.edits.add(&mut self.settings.queue, vec![track.clone()], false);
                self.show_history = false;
                if first && !self.lyrics_open && !self.settings.mini && self.view != View::Queue {
                    self.queue_panel_open = true;
                }
                self.changed();
                self.notice(t("Трек добавлен в очередь."));
            }
            TrackAction::Favorite => self.toggle_favorite(FavoriteTarget::Song(track.clone())),
            TrackAction::SuggestLess => self.toggle_suggest_less(FavoriteTarget::Song(track.clone())),
            TrackAction::Pin => self.toggle_pin_track(track),
            TrackAction::Download => {
                if self.is_downloaded(&track.id) {
                    self.delete_offline_track(&track.id);
                } else {
                    self.download_track(track.clone());
                }
            }
            TrackAction::EditInfo => self.open_song_info(track),
            TrackAction::Library => self.toggle_library(FavoriteTarget::Song(track.clone())),
            TrackAction::Artist => self.open_artist_for(track),
            TrackAction::Album => self.open_track_collection(track, "album-of-song", &track.album),
            TrackAction::Jump(index) => {
                if self.playable()
                    && let Some(track) = self.settings.queue.jump(index)
                {
                    self.launch(track);
                }
            }
            TrackAction::Remove(index) => {
                self.edits.remove(&mut self.settings.queue,index);
                self.changed();
            }
            TrackAction::Shift(index,up) => {
                self.edits.shift(&mut self.settings.queue,index,up);
                self.changed();
            }
        }
    }

    pub(super) fn queue_tracks_next(&mut self, tracks: Vec<Track>) {
        if !self.playable() {
            return;
        }
        let playable: Vec<Track> = tracks.into_iter().filter(Track::playable).collect();
        if playable.is_empty() {
            return;
        }
        if !self.can_edit_queue() {return;}
        self.edits.add(&mut self.settings.queue, playable, true);
        self.changed();
        self.notice(t("Треки будут следующими в очереди."));
    }

    pub(super) fn queue_tracks_append(&mut self, tracks: Vec<Track>) {
        if !self.playable() {
            return;
        }
        let playable: Vec<Track> = tracks.into_iter().filter(Track::playable).collect();
        if playable.is_empty() {
            return;
        }
        if !self.can_edit_queue() {return;}
        self.edits.add(&mut self.settings.queue, playable, false);
        self.changed();
        self.notice(t("Треки добавлены в очередь."));
    }

    /// Adds the item to the Apple Music favorites, or removes it when it is one. The control
    /// shows the new state at once and returns to the old one if Apple Music refuses.
    pub(super) fn toggle_favorite(&mut self, target: FavoriteTarget) {
        if !self.has_catalog() {
            self.notice(FAVORITES_SIGN_IN);
            return;
        }
        let Some(key) = target.key() else {
            self.notice(ApiError::NotInCatalog.message());
            return;
        };
        if self.favorite_pending.contains(&key) {
            return;
        }
        let wanted = !self.is_favorite(&target);
        self.favorite_pending.insert(key.clone());
        self.favorite_overrides.insert(key, (wanted, Instant::now()));
        self.send(Command::Favorite(target, wanted));
    }

    pub(super) fn is_favorite(&self, target: &FavoriteTarget) -> bool {
        match target {
            FavoriteTarget::Song(track) => self.remote_favorite(track),
            FavoriteTarget::Collection(item) => self.collection_favorite(item),
        }
    }

    /// Whether the item was taken out of the favorites in this session (the Favorites page
    /// hides it before Apple Music's list catches up).
    pub(super) fn unfavorited(&self, key: Option<FavoriteKey>) -> bool {
        key.is_some_and(|key| self.favorite_override(&key) == Some(false))
    }

    fn favorite_override(&self, key: &FavoriteKey) -> Option<bool> {
        let (wanted, changed) = self.favorite_overrides.get(key)?;
        (self.favorite_pending.contains(key) || changed.elapsed() < FAVORITE_GRACE).then_some(*wanted)
    }

    pub(super) fn remote_favorite(&self, track: &Track) -> bool {
        let Some(key) = FavoriteKey::song(track) else {
            return false;
        };
        if let Some(state) = self.favorite_override(&key) {
            return state;
        }
        if matches!(&self.connection, Connection::Ready { store: Some(store), .. }
            if store == &track.store || track.store.is_empty())
            && let Some(index) = &self.favorite_index
        {
            return index.contains(&key);
        }
        track.in_favorites == Some(true)
    }

    pub(super) fn collection_favorite(&self, item: &Collection) -> bool {
        let Some(key) = FavoriteKey::collection(item) else {
            return false;
        };
        // A library artist also carries its catalog id, the one the favorite is stored under.
        let catalog = (item.kind == "library-artists")
            .then(|| item.artist_id.clone())
            .flatten()
            .map(|id| FavoriteKey { kind: key.kind, id });
        let keys = std::iter::once(&key).chain(catalog.as_ref());
        if let Some(state) = keys.clone().find_map(|key| self.favorite_override(key)) {
            return state;
        }
        self.favorite_index
            .as_ref()
            .is_some_and(|index| keys.into_iter().any(|key| index.contains(key)))
    }

    pub(super) fn favorite_control(&self, target: &FavoriteTarget) -> FavoriteControl {
        let key = target.key();
        let active = self.has_catalog() && self.is_favorite(target);
        let busy = key.as_ref().is_some_and(|key| self.favorite_pending.contains(key));
        let label = if active {
            t("Убрать из избранного Apple Music")
        } else {
            t("В избранное Apple Music")
        };
        let tooltip = if !self.has_catalog() {
            t(FAVORITES_SIGN_IN)
        } else if key.is_none() {
            t("Этого нет в каталоге Apple Music, поэтому его нельзя добавить в избранное")
        } else {
            label
        };
        FavoriteControl { active, busy, enabled: self.has_catalog() && key.is_some() && !busy, label, tooltip }
    }

    fn pinned_id(&self, id: &str) -> Option<&str> {
        self.settings.music_pins.iter()
            .find(|pin| !id.is_empty() && (pin.id == id || pin.catalog_artist_id.as_deref() == Some(id)))
            .map(|pin| pin.id.as_str())
    }

    pub(super) fn is_pinned(&self, id: &str) -> bool {
        self.pinned_id(id).is_some()
    }

    pub(super) fn toggle_pin_track(&mut self, track: &Track) {
        if track.id.is_empty() {
            return;
        }
        if self.is_pinned(&track.id) {
            self.remove_pin(&track.id.clone());
            return;
        }
        if self.settings.music_pins.len() >= crate::model::MAX_MUSIC_PINS {
            self.notice(ApiError::PinLimitReached.message());
            return;
        }
        let pin = crate::catalog::pin_from_track(track);
        let id = pin.id.clone();
        self.settings.music_pins.push(pin);
        self.changed();
        if self.has_catalog() {
            self.send(Command::PinAdd(id));
        }
        self.notice(t("Закреплено вверху медиатеки."));
    }

    pub(super) fn toggle_pin_collection(&mut self, item: &Collection) {
        if item.id.is_empty() {
            return;
        }
        if let Some(id) = self.pinned_id(&item.id).map(str::to_owned) {
            self.remove_pin(&id);
            return;
        }
        let Some(pin) = crate::catalog::pin_from_collection(item) else {
            return;
        };
        if self.settings.music_pins.len() >= crate::model::MAX_MUSIC_PINS {
            self.notice(ApiError::PinLimitReached.message());
            return;
        }
        let id = pin.id.clone();
        self.settings.music_pins.push(pin);
        self.changed();
        if self.has_catalog() {
            self.send(Command::PinAdd(id));
        }
        self.notice(t("Закреплено вверху медиатеки."));
    }

    pub(super) fn remove_pin(&mut self, id: &str) {
        let before = self.settings.music_pins.len();
        self.settings.music_pins.retain(|pin| pin.id != id);
        if self.settings.music_pins.len() != before {
            self.settings.clean_pin_folders();
            self.changed();
            if self.has_catalog() {
                self.send(Command::PinRemove(id.to_owned()));
            }
            self.notice(t("Откреплено."));
        }
    }

    pub(super) fn activate_pin(&mut self, pin: &crate::model::MusicPin) {
        let action = pin.action.unwrap_or(self.settings.pin_click_action);
        match pin.kind {
            crate::model::PinKind::Track => {
                if let Some(track) = &pin.track {
                    match action {
                        crate::model::PinClickAction::Open if track.in_catalog() && !track.album.is_empty() => {
                            self.open_track_collection(track, "album-of-song", &track.album);
                        }
                        crate::model::PinClickAction::Shuffle => {
                            self.settings.shuffle = true;
                            self.changed();
                            self.play(track.clone());
                        }
                        _ => self.play(track.clone()),
                    }
                }
            }
            crate::model::PinKind::Album
            | crate::model::PinKind::Playlist
            | crate::model::PinKind::Artist => {
                if let Some(item) = crate::catalog::pin_to_collection(pin) {
                    match action {
                        crate::model::PinClickAction::Open => self.open_collection(item),
                        crate::model::PinClickAction::Play => {
                            self.collection_action(item, CollectionAction::Play)
                        }
                        crate::model::PinClickAction::Shuffle => {
                            self.collection_action(item, CollectionAction::Shuffle)
                        }
                    }
                }
            }
        }
    }

    pub(super) fn upload_playlist_artwork(&mut self, playlist_id: String, bytes: Vec<u8>) {
        if !self.has_catalog() || self.artwork_uploading.is_some() {
            return;
        }
        if bytes.len() > crate::catalog::MAX_ARTWORK_BYTES {
            self.notice(ApiError::ArtworkTooLarge.message());
            return;
        }
        self.artwork_uploading = Some(playlist_id.clone());
        self.send(Command::UploadPlaylistArtwork(playlist_id, bytes));
    }

    pub(super) fn is_downloaded(&self, track_id: &str) -> bool {
        self.offline.contains(track_id)
    }

    pub(super) fn is_downloading(&self, track_id: &str) -> bool {
        self.offline_pending.contains(track_id)
            || self.offline_queue.iter().any(|t| t.id == track_id)
    }

    fn save_offline_index(&mut self) {
        if self.engine.is_none() {
            return;
        }
        let Some(path)=self.offline_path.clone() else {return};
        let snapshot = self.offline.clone();
        tokio::task::spawn_blocking(self.offline_writer.job(snapshot, path));
    }

    pub(super) fn media_track(&self,mut track:Track)->Track {
        if self.playback_id(&track)!=track.id {
            let id=self.playback_id(&track).to_owned();
            track.set_media(&id);
        }
        track
    }

    pub(super) fn download_track(&mut self, track: Track) {
        let track=self.media_track(track);
        if !track.playable() {
            return;
        }
        if self.offline_cache_supported == Some(false) {
            self.notice(t("Для оффлайн-кэша обновите Native Core из полного архива Juniper Music."));
            return;
        }
        let added = self.offline.singles.insert(track.id.clone());
        if self.is_downloaded(&track.id) || self.is_downloading(&track.id) {
            if added { self.save_offline_index(); }
            return;
        }
        self.offline_queue.push_back(track);
        self.pump_offline_queue();
    }

    fn reset_downloads(&mut self) {
        self.offline_request=self.offline_request.wrapping_add(1);
        self.offline_pending.clear();
        self.offline_queue.clear();
        self.offline_failed=false;
    }

    pub(super) fn cancel_downloads(&mut self){
        self.reset_downloads();
        self.send(Command::CancelDownload);
    }

    pub(super) fn remove_download_group(&mut self,key:&str){
        let remove=self.offline.remove_group(key);
        let ids=remove.iter().collect::<HashSet<_>>();
        self.offline_queue.retain(|t|!ids.contains(&t.id));
        if self.offline_pending.iter().any(|id|ids.contains(id)){
            self.offline_pending.clear();
            self.offline_request=self.offline_request.wrapping_add(1);
            self.send(Command::CancelDownload);
        }
        // Only local RPC. Nothing on this path targets a cloud playlist.
        for id in remove {self.send(Command::DeleteOfflineTrack(id));}
        self.save_offline_index();
        self.pump_offline_queue();
    }

    fn resolve_downloads(&self,tracks:&mut [Track]){
        let cached:HashSet<_>=self.offline.entries.iter().map(|e|e.track.id.as_str()).collect();
        for t in tracks {
            if t.store!=self.active_storefront() || cached.contains(t.id.as_str()){continue;}
            let media=if cached.contains(t.library_id()){t.library_id()}else{self.settings.queue.playback_id(t)};
            if media!=t.id {
                let id=media.to_owned();
                t.set_media(&id);
            }
        }
    }

    pub(super) fn download_group(&mut self, item:&Collection,mut tracks:Vec<Track>){
        tracks.retain(Track::playable);
        if tracks.is_empty() || self.offline_cache_supported==Some(false){self.download_tracks(tracks);return;}
        self.resolve_downloads(&mut tracks);
        self.offline.group(crate::offline::Group {
            key:format!("{}:{}:{}",item.store,item.kind,item.id),
            name:item.name.clone(),
            tracks:tracks.clone(),
            quality:self.settings.quality,
        });
        self.save_offline_index();
        self.queue_downloads(tracks);
    }

    pub(super) fn retry_group(&mut self,key:&str){
        if let Some(i)=self.offline.groups.iter().position(|g|g.key==key){
            let mut tracks=self.offline.groups[i].tracks.clone();
            self.resolve_downloads(&mut tracks);
            self.offline.groups[i].tracks=tracks.clone();
            self.offline.groups[i].quality=self.settings.quality;
            self.save_offline_index();
            self.queue_downloads(tracks);
        }
    }

    pub(super) fn download_tracks(&mut self,mut tracks:Vec<Track>){
        self.resolve_downloads(&mut tracks);
        if self.offline_cache_supported != Some(false) {
            let before = self.offline.singles.len();
            self.offline.singles.extend(tracks.iter().filter(|t| t.playable()).map(|t| t.id.clone()));
            // The entire selection may already belong to a group. In that case
            // there is no download completion to persist the new ownership.
            if self.offline.singles.len() != before { self.save_offline_index(); }
        }
        self.queue_downloads(tracks);
    }

    fn queue_downloads(&mut self, tracks: Vec<Track>) {
        if self.offline_cache_supported == Some(false) {
            self.notice(t("Для оффлайн-кэша обновите Native Core из полного архива Juniper Music."));
            return;
        }
        // Decide membership while the IDs can still be borrowed, then move the tracks
        // in input order without cloning their metadata or rescanning the growing queue.
        let mut known: HashSet<&str> = self.offline.entries.iter().map(|e| e.track.id.as_str()).collect();
        let mut playable = false;
        let mut all_saved = true;
        for track in tracks.iter().filter(|track| track.playable()) {
            playable = true;
            all_saved &= known.contains(track.id.as_str());
        }
        known.extend(self.offline_pending.iter().map(String::as_str));
        known.extend(self.offline_queue.iter().map(|track| track.id.as_str()));
        let add: Vec<_> = tracks.iter()
            .map(|track| track.playable() && known.insert(&track.id))
            .collect();
        let before = self.offline_queue.len();
        self.offline_queue.extend(tracks.into_iter().zip(add).filter_map(|(track, new)| new.then_some(track)));
        if self.offline_queue.len() > before {
            self.notice(t("Загрузка треков в оффлайн-кэш начата…"));
            self.pump_offline_queue();
        } else if !playable {
            self.notice(t("Нет доступных треков для загрузки."));
        } else if !all_saved {
            self.notice(t("Эти треки уже загружаются."));
        } else {
            self.notice(t("Все треки уже загружены для оффлайна."));
        }
    }

    fn pump_offline_queue(&mut self) {
        if !self.offline_pending.is_empty() {
            return;
        }
        let Some(track) = self.offline_queue.pop_front() else {
            return;
        };
        let max_bytes = self
            .settings
            .offline_cache_limit_mb
            .saturating_mul(1024 * 1024);
        self.offline_pending.insert(track.id.clone());
        self.offline_request = self.offline_request.wrapping_add(1);
        self.send(Command::DownloadTrack(self.offline_request, track, self.settings.quality, max_bytes));
    }

    pub(super) fn delete_offline_track(&mut self, track_id: &str) {
        let id = track_id.to_owned();
        self.offline.singles.remove(&id);
        if self.offline.groups.iter().any(|g|g.tracks.iter().any(|t|t.id==id)){
            self.save_offline_index();
            self.notice(t("Этот трек сохранён в группе загрузок."));
            return;
        }
        if self.offline.remove(&id) {
            self.save_offline_index();
            self.send(Command::DeleteOfflineTrack(id));
            self.notice(t("Трек удалён из оффлайн-кэша."));
        }
    }

    pub(super) fn clear_offline_cache(&mut self) {
        self.reset_downloads();
        self.offline.clear();
        self.save_offline_index();
        self.send(Command::ClearOfflineCache);
        self.notice(t("Оффлайн-кэш очищен."));
    }

    pub(super) fn set_offline_cache_limit(&mut self, limit_mb: u64) {
        self.settings.offline_cache_limit_mb = limit_mb;
        let evicted = self.offline.enforce_limit_mb(limit_mb);
        if !evicted.is_empty() {
            for id in evicted {
                self.send(Command::DeleteOfflineTrack(id));
            }
            self.save_offline_index();
        }
        self.changed();
    }

    pub(super) fn open_song_info(&mut self, track: &Track) {
        if track.id.is_empty() {
            return;
        }
        let base = self
            .song_info_overrides
            .tracks
            .get(track.library_id())
            .cloned()
            .unwrap_or_else(|| crate::catalog::SongInfoEdit::from_track(track));
        self.edit_base=base.clone();
        self.song_info_draft = Some(super::song_info::SongInfoDraft::from_edit(base));
    }

    pub(super) fn submit_song_info(&mut self) {
        let Some(draft) = self.song_info_draft.as_mut().filter(|d| d.valid()) else {
            return;
        };
        let edit = draft.finalized();
        let art = draft.pending_artwork.take();
        draft.saving = true;
        draft.error = None;
        if self.engine.is_some() {
            self.edit_revision=self.edit_revision.wrapping_add(1);
            self.send(Command::EditSongInfo(self.edit_revision,Box::new((edit,self.edit_base.clone())), art));
        } else {
            // Headless / offline test path: apply immediately without engine.
            self.song_info_draft = None;
            self.apply_song_info_edit(&edit);
            self.song_info_overrides.commit(edit,self.edit_base.clone());
            self.notice(t("Сведения о песне сохранены."));
        }
    }

    fn apply_song_info_edit(&mut self, edit: &crate::catalog::SongInfoEdit) {
        if let Some(current) = self.settings.queue.current.as_mut()
            && current.library_id() == edit.track_id
        {
            edit.apply_to_track(current);
            self.changed();
        }
        for track in self.settings.queue.list_songs_mut() {
            if track.library_id() == edit.track_id {
                edit.apply_to_track(track);
            }
        }
        for entry in &mut self.offline.entries {
            if entry.track.library_id() == edit.track_id {
                edit.apply_to_track(&mut entry.track);
            }
        }
        self.pages.retain(|(_,page)|!page.groups.iter().flat_map(|g|&g.tracks).any(|t|t.library_id()==edit.track_id));
        if let Some(Ok(page)) = self.page.as_mut() {
            let page_mut = Arc::make_mut(page);
            for group in &mut page_mut.groups {
                for track in &mut group.tracks {
                    if track.library_id() == edit.track_id {
                        edit.apply_to_track(track);
                    }
                }
            }
        }
    }

    pub(super) fn upload_local_files(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() || self.cloud_uploading {
            return;
        }
        if !self.has_catalog() {
            self.notice(t("Подключите аккаунт Apple Music в настройках."));
            return;
        }
        self.cloud_uploading = true;
        self.notice(t("Подготовка и загрузка файлов в медиатеку iCloud…"));
        self.send(Command::UploadLocalFiles(paths));
    }

    pub(super) fn toggle_suggest_less(&mut self, target: FavoriteTarget) {
        if !self.has_catalog() {
            self.notice(t(SUGGEST_LESS_SIGN_IN));
            return;
        }
        let Some(key) = crate::catalog::suggest_less_key(&target) else {
            self.notice(suggest_less_error(ApiError::NotInCatalog));
            return;
        };
        if self.suggest_less_pending.contains(&key) {
            return;
        }
        let wanted = !self.is_suggest_less(&target);
        self.suggest_less_pending.insert(key.clone());
        self.suggest_less_overrides.insert(key, (wanted, Instant::now()));
        self.send(Command::SuggestLess(target, wanted));
    }

    pub(super) fn is_suggest_less(&self, target: &FavoriteTarget) -> bool {
        let Some(key) = crate::catalog::suggest_less_key(target) else {
            return false;
        };
        if let Some((wanted, changed)) = self.suggest_less_overrides.get(&key)
            && (self.suggest_less_pending.contains(&key) || changed.elapsed() < FAVORITE_GRACE)
        {
            return *wanted;
        }
        self.suggest_less_index
            .as_ref()
            .is_some_and(|index| index.contains(&key))
    }

    pub(super) fn suggest_less_control(&self, target: &FavoriteTarget) -> FavoriteControl {
        let key = crate::catalog::suggest_less_key(target);
        let active = self.has_catalog() && self.is_suggest_less(target);
        let busy = key.as_ref().is_some_and(|key| self.suggest_less_pending.contains(key));
        let label = if active {
            t("Отменить «Предлагать меньше»")
        } else {
            t("Предлагать меньше")
        };
        let tooltip = if !self.has_catalog() {
            t(SUGGEST_LESS_SIGN_IN)
        } else if key.is_none() {
            t("Этого нет в каталоге Apple Music, поэтому оценку сохранить нельзя.")
        } else {
            label
        };
        FavoriteControl {
            active,
            busy,
            enabled: self.has_catalog() && key.is_some() && !busy,
            label,
            tooltip,
        }
    }

    fn now_ms() -> i64 {
        (time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64
    }

    fn active_storefront(&self) -> &str {
        match &self.connection {
            Connection::Ready { store: Some(store), .. } => store.as_str(),
            _ => self.settings.region.as_str(),
        }
    }

    fn play_mode_snapshot(&self) -> crate::catalog::PlayModeSnapshot {
        crate::catalog::PlayModeSnapshot {
            repeat: self.settings.repeat,
            shuffle: self.settings.shuffle,
            autoplay: self.settings.extensions.wave_mode != WaveMode::Off,
        }
    }

    pub(super) fn set_apple_play_activity(&mut self, enabled: bool) {
        self.settings.apple_play_activity = enabled;
        self.play_activity.clear();
        if !enabled {
            self.send(Command::DiscardPlayActivity);
        }
        self.changed();
    }

    fn emit_play_activity(&self, records: Vec<crate::catalog::PlayActivityRecord>) {
        if self.settings.apple_play_activity && self.has_catalog() && !records.is_empty() {
            self.send(Command::PlayActivity(records));
        }
    }

    pub(super) fn toggle_library(&mut self, target: FavoriteTarget) {
        let wanted = !self.in_library(&target);
        self.request_library_change(target, wanted);
    }

    /// Honor the action the user saw, even when the library index has since refreshed.
    pub(super) fn request_library_change(&mut self, target: FavoriteTarget, wanted: bool) {
        if !self.has_catalog() {
            self.notice(t(LIBRARY_SIGN_IN));
            return;
        }
        let Some(key) = target.library_key() else {
            self.notice(library_error(ApiError::NotInCatalog));
            return;
        };
        if self.library_pending.contains(&key) || wanted == self.in_library(&target) {
            return;
        }
        // A catalog playlist can resolve to the user's own library playlist.
        if key.kind == crate::catalog::FavoriteKind::Playlist && !wanted {
            if !self.playlists.busy() && self.confirmation.is_none()
                && let FavoriteTarget::Collection(item) = target
            {
                self.confirmation = Some(Confirmation::RemovePlaylist(item));
            }
            return;
        }
        self.send_library_change(target, key, wanted);
    }

    pub(super) fn confirm_playlist_removal(&mut self, expected: &Collection) {
        if !matches!(&self.confirmation, Some(Confirmation::RemovePlaylist(item)) if item.as_ref() == expected) {
            return;
        }
        let Some(Confirmation::RemovePlaylist(item)) = self.confirmation.take() else { return };
        let target = FavoriteTarget::Collection(item);
        let state = self.library_control(&target);
        if state.active && state.enabled
            && let Some(key) = target.library_key()
            && key.kind == crate::catalog::FavoriteKind::Playlist
        {
            self.send_library_change(target, key, false);
        }
    }

    fn send_library_change(&mut self, target: FavoriteTarget, key: FavoriteKey, wanted: bool) {
        self.library_pending.insert(key.clone());
        self.library_overrides.insert(key, (wanted, Instant::now()));
        self.send(Command::Library(target, wanted));
    }

    pub(super) fn has_library_removals(&self) -> bool {
        self.library_overrides.keys().any(|key| self.library_override(key) == Some(false))
    }

    /// Whether the item was removed from the library in this session.
    pub(super) fn removed_from_library(&self, key: Option<FavoriteKey>) -> bool {
        key.is_some_and(|key| self.library_override(&key) == Some(false))
    }

    fn library_override(&self, key: &FavoriteKey) -> Option<bool> {
        let (wanted, changed) = self.library_overrides.get(key)?;
        (self.library_pending.contains(key) || changed.elapsed() < FAVORITE_GRACE).then_some(*wanted)
    }

    pub(super) fn in_library(&self, target: &FavoriteTarget) -> bool {
        let Some(key) = target.library_key() else {
            return false;
        };
        if let Some(state) = self.library_override(&key) {
            return state;
        }
        if let FavoriteTarget::Collection(item) = target
            && item.kind.starts_with("library-")
        {
            return true;
        }
        if let FavoriteTarget::Song(track) = target
            && track.date_added.is_some()
        {
            return true;
        }
        self.library_index.as_ref().is_some_and(|index| index.contains(&key))
    }

    pub(super) fn library_control(&self, target: &FavoriteTarget) -> FavoriteControl {
        let key = target.library_key();
        let active = self.has_catalog() && self.in_library(target);
        let removing_playlist = active && key.as_ref().is_some_and(|k| k.kind == crate::catalog::FavoriteKind::Playlist);
        let busy = key.as_ref().is_some_and(|key| self.library_pending.contains(key))
            || (self.playlists.busy() && removing_playlist);
        let label = if removing_playlist {
            t("Удалить плейлист из медиатеки…")
        } else if active {
            t("Удалить из медиатеки Apple Music")
        } else {
            t("Добавить в медиатеку Apple Music")
        };
        let tooltip = if !self.has_catalog() {
            t(LIBRARY_SIGN_IN)
        } else if key.is_none() {
            t("Этого нет в каталоге Apple Music, поэтому его нельзя добавить в медиатеку")
        } else {
            label
        };
        FavoriteControl {
            active,
            busy,
            enabled: self.has_catalog() && key.is_some() && !busy,
            label,
            tooltip,
        }
    }

    pub(super) fn toggle_block(&mut self, id: &str, name: &str) {
        let blocked = &mut self.settings.blocked_artists;
        if let Some(index) = blocked.iter().position(|a| a.matches(id, name)) {
            blocked.remove(index);
        } else if !name.trim().is_empty() {
            blocked.push(crate::model::BlockedArtist { id: id.into(), name: name.into() });
            self.settings.queue.exclude_blocked(blocked);
        }
        self.changed();
    }

    pub(super) fn confirm_queue_loss(&self) -> bool {
        self.settings.confirm_queue && self.settings.queue.has_manual_tracks()
    }

    pub(super) fn play_collection(&mut self, tracks: Vec<Track>, shuffle: bool) {
        if !self.playable() || tracks.is_empty() {
            return;
        }
        if self.confirm_queue_loss() {
            self.confirmation = Some(Confirmation::ReplaceQueue { tracks, shuffle });
        } else {
            self.install_collection(tracks, shuffle, true);
        }
    }

    pub(super) fn play_library_from<'a>(&mut self, ordered: impl Iterator<Item = &'a Track> + Clone, index: usize) {
        let Some(current) = ordered.clone()
            .nth(index)
            .filter(|track| track.playable() && self.playable())
        else {
            return;
        };
        let shuffle = self.settings.shuffle;
        let start = if shuffle { 0 } else { index + 1 };
        let allowed = |t: &Track| t.playable() && !t.blocked(&self.settings.blocked_artists);
        let prefix = ordered.clone().take(if shuffle { 0 } else { index })
            .filter(|t| allowed(t)).cloned().collect();
        let mut tracks = ordered
            .skip(start)
            .enumerate()
            .filter(|(offset, track)| start + offset != index && allowed(track))
            .map(|(_, track)| track.clone())
            .collect::<Vec<_>>();
        if shuffle {
            crate::queue_smart::smart_shuffle(
                &mut tracks,
                Some(current),
                self.settings.queue.played_history(),
                &mut rand::rng(),
            );
        }
        tracks.insert(0, current.clone());
        if self.confirm_queue_loss() {
            self.confirmation = Some(Confirmation::ReplaceLibraryQueue { tracks, prefix });
        } else {
            self.replace_library_queue(tracks, prefix, true);
        }
    }

    pub(super) fn keep_manual_queue(&mut self) {
        match self.confirmation.take() {
            Some(Confirmation::ReplaceLibraryQueue { tracks, prefix }) => self.replace_library_queue(tracks, prefix, true),
            Some(Confirmation::ReplaceQueue { tracks, shuffle }) => self.install_collection(tracks, shuffle, true),
            other => self.confirmation = other,
        }
    }

    pub(super) fn replace_library_queue(&mut self, tracks: Vec<Track>, prefix: Vec<Track>, keep: bool) {
        self.settings.queue.begin_list(prefix, tracks, keep);
        self.next(false);
        // An explicitly selected blocked artist can play once.
        if !self.settings.blocked_artists.is_empty() {
            self.settings.queue.exclude_blocked(&self.settings.blocked_artists);
        }
    }

    pub(super) fn replace_queue(&mut self, tracks: Vec<Track>, shuffle: bool) {
        self.install_collection(tracks, shuffle, false);
    }

    fn install_collection(&mut self, mut tracks: Vec<Track>, shuffle: bool, keep: bool) {
        tracks.retain(|t| t.playable() && !t.blocked(&self.settings.blocked_artists));
        if tracks.is_empty() {
            self.notice(t("Нет доступных песен после фильтрации."));
            return;
        }
        self.settings.shuffle = shuffle;
        if shuffle {
            crate::queue_smart::smart_shuffle(&mut tracks, self.settings.queue.current.as_ref(),
                self.settings.queue.played_history(), &mut rand::rng());
        }
        self.settings.queue.begin_list(Vec::new(), tracks, keep);
        self.next(false);
    }

    pub(super) fn wants_lyrics(&self) -> bool {
        self.lyrics_open || self.settings.lyrics_overlay.enabled
    }

    #[allow(dead_code)]
    pub(super) fn lyrics_offset_ms(&self) -> i64 {
        super::lyrics_overlay::total_offset_ms(self)
    }

    pub(super) fn set_overlay_enabled(&mut self, enabled: bool) {
        if self.settings.lyrics_overlay.enabled == enabled {
            return;
        }
        self.settings.lyrics_overlay.enabled = enabled;
        self.changed();
        if !self.lyrics_open {
            self.refresh_lyrics();
        }
    }

    pub(super) fn toggle_overlay(&mut self) {
        self.set_overlay_enabled(!self.settings.lyrics_overlay.enabled);
    }

    pub(super) fn toggle_overlay_lock(&mut self) {
        self.settings.lyrics_overlay.click_through = !self.settings.lyrics_overlay.click_through;
        self.changed();
    }

    pub(super) fn reset_overlay_position(&mut self) {
        if self.settings.lyrics_overlay.position.take().is_some() {
            self.changed();
        }
    }

    pub(super) fn apply_ttml(&mut self, entry: &crate::lyrics::custom::Entry, generation: u64, lyrics: Lyrics, keep: bool) {
        let key = (entry.id.clone(), entry.store.clone());
        if keep { self.lyrics_cache.remove(&key); }
        if self.generation != generation || !self.settings.queue.current.as_ref()
            .is_some_and(|t| t.id == entry.id && t.store == entry.store) {
            return;
        }
        let lyrics = Arc::new(lyrics);
        self.ttml_once = (!keep).then(|| lyrics.clone());
        self.lyrics_id += 1;
        self.send(Command::Lyrics(self.lyrics_id, None, self.settings.spicy_lyrics));
        self.lyrics = Some(Ok(lyrics));
        self.timing_attempt = 0;
        self.request_timings();
    }

    pub(super) fn refresh_lyrics(&mut self) {
        if self.wants_lyrics() && let Some(lyrics) = self.ttml_once.clone() {
            self.lyrics = Some(Ok(lyrics));
            return;
        }
        self.lyrics_id += 1;
        self.lyrics = None;
        let track = self
            .settings
            .queue
            .current
            .clone()
            .filter(|_| self.wants_lyrics());
        if let Some(track) = &track
            && let Some((_, lyrics)) = self
                .lyrics_cache
                .get(&(track.id.clone(), track.store.clone()))
                .filter(|(created, _)| created.elapsed() < Duration::from_secs(1800))
        {
            self.lyrics = Some(Ok(lyrics.clone()));
            self.send(Command::Lyrics(
                self.lyrics_id,
                None,
                self.settings.spicy_lyrics,
            ));
        } else {
            self.send(Command::Lyrics(
                self.lyrics_id,
                track,
                self.settings.spicy_lyrics,
            ));
        }
    }

    pub(super) fn toggle_lyrics(&mut self) {
        self.lyrics_open = !self.lyrics_open;
        if !self.lyrics_open {
            self.lyrics_stage = false;
        }
        if self.lyrics_open {
            self.queue_panel_open = false;
        }
        if !self.wants_lyrics() || (self.lyrics_open && !matches!(self.lyrics, Some(Ok(_)))) {
            self.refresh_lyrics();
        }
    }

    pub(super) fn toggle_queue_panel(&mut self) {
        self.queue_panel_open = !self.queue_panel_open;
        if self.queue_panel_open && self.lyrics_open {
            self.toggle_lyrics();
        }
    }

    pub(super) fn connection_message(&self) -> &'static str {
        if self.recovery.retry_at.is_some() {
            return match self.connection {
                Connection::Ready { .. } => t("Каталог недоступен. Повторим подключение автоматически."),
                _ => t("Восстанавливаем соединение с плеером…"),
            };
        }
        match &self.connection {
            Connection::Connecting(message) => message,
            Connection::Ready {
                catalog_error: Some(error),
                ..
            } => error.message(),
            Connection::Ready { .. } => t("Аккаунт Apple Music подключён."),
            Connection::SignedOut { .. } => {
                t("Войдите в Apple Music, чтобы слушать музыку с подпиской.")
            }
            Connection::Fault(error) => error.message(),
            Connection::ProtectionFailed => {
                t("Windows не смогла включить EFS для папки сессии. Выберите доступную папку на локальном диске NTFS.")
            }
        }
    }

    pub(super) fn duration(&self) -> u64 {
        if self.radio.is_some() {
            return 0;
        }
        if self.state.duration > 0 {
            self.state.duration
        } else {
            self.settings
                .queue
                .current
                .as_ref()
                .map_or(0, |track| track.duration)
        }
    }

    pub(super) fn position(&self) -> u64 {
        let elapsed = if self.state.status == Playback::Playing {
            self.synced.elapsed().as_millis() as u64
        } else {
            0
        };
        // The core's numbers are not trusted to leave room for the elapsed time.
        self.clamp_position(self.state.position.saturating_add(elapsed))
    }

    fn clamp_position(&self, ms: u64) -> u64 {
        match self.duration() {
            0 => ms,
            duration => ms.min(duration),
        }
    }

    pub(super) fn effective_volume(&self) -> f32 {
        if self.muted {
            0.0
        } else {
            self.settings.volume
        }
    }

    pub(super) fn effective_crossfade_ms(&self) -> u64 {
        use crate::model::{CROSSFADE_MAX, CROSSFADE_MIN, CrossfadeMode};
        match self.settings.crossfade_mode {
            CrossfadeMode::Auto => {
                if self.duration() < 15_000 {
                    0
                } else if self.state.auto_fade_ms > 0 {
                    self.state.auto_fade_ms.clamp(1500, 10_000)
                } else {
                    4500.min(self.duration() / 4)
                }
            }
            CrossfadeMode::Manual => {
                u64::from(self.settings.crossfade.clamp(CROSSFADE_MIN, CROSSFADE_MAX)) * 1000
            }
            CrossfadeMode::Off => 0,
        }
    }

    pub(super) fn set_crossfade(&mut self, mode: crate::model::CrossfadeMode, seconds: u8) {
        use crate::model::{CROSSFADE_MAX, CROSSFADE_MIN, CrossfadeMode};
        self.settings.crossfade_mode = mode;
        self.settings.crossfade = match mode {
            CrossfadeMode::Off | CrossfadeMode::Auto => 0,
            CrossfadeMode::Manual => seconds.clamp(CROSSFADE_MIN, CROSSFADE_MAX),
        };
        self.cancel_fade();
        self.state.auto_fade_ms = 0;
        self.send(Command::Crossfade(mode, self.settings.crossfade));
        self.changed();
    }

    pub(super) fn load_authorized_devices(&mut self) {
        if !self.has_catalog() {
            return;
        }
        if self.engine.is_some() {
            self.devices_loading = true;
            self.send(Command::AuthorizedDevices);
        } else if self.authorized_devices.is_none() {
            self.authorized_devices = Some(Ok(vec![crate::catalog::current_pc_device()]));
        }
    }

    pub(super) fn request_deauthorize_device(&mut self, device: crate::catalog::AuthorizedDevice) {
        if self.deauthorizing_device.is_some() {
            return;
        }
        self.confirmation = Some(Confirmation::DeauthorizeDevice(device));
    }

    pub(super) fn execute_deauthorize_device(&mut self, device: crate::catalog::AuthorizedDevice) {
        self.deauthorizing_device = Some(device.id.clone());
        if self.engine.is_some() {
            self.send(Command::DeauthorizeDevice(device));
        } else {
            // Headless test path.
            self.deauthorizing_device = None;
            if let Some(Ok(list)) = self.authorized_devices.as_mut() {
                list.retain(|d| d.id != device.id);
            }
            self.notice(if device.is_current {
                t("Текущее устройство деавторизовано. Войдите снова, чтобы продолжить.")
            } else {
                t("Устройство деавторизовано.")
            });
        }
    }

    /// Keep the volume-ramp fallback only for older single-deck cores.
    pub(super) fn check_crossfade(&mut self) {
        if self.state.two_deck {
            self.sync_next();
            return;
        }
        let window = self.effective_crossfade_ms();
        if self.state.status != Playback::Playing {
            return;
        }
        if window == 0 || self.radio.is_some() || self.settings.repeat == Repeat::One {
            self.cancel_fade();
            return;
        }
        let duration = self.duration();
        let marks = self.current_markers();
        let remaining_at = |at| marks.map_or_else(
            || duration.saturating_sub(at),
            |m| m.remaining(at, duration),
        );
        let remaining = remaining_at(self.position());
        // Short sections would spend most of their audible time fading.
        if remaining > window || remaining_at(0) < window * 3 {
            self.cancel_fade();
            return;
        }
        if self.fade_out == Some(self.generation) {
            return;
        }
        self.fade_out = Some(self.generation);
        self.send(Command::Fade { to: 0.0, over: Duration::from_millis(remaining) });
    }

    pub(super) fn set_sleep(&mut self, sleep: Option<SleepTimer>) {
        self.sleep = sleep;
        self.sync_next();
    }

    /// Pauses playback once the sleep timer's time has come; returns whether it did.
    pub(super) fn check_sleep_timer(&mut self) -> bool {
        let Some(SleepTimer::At(deadline)) = self.sleep else { return false };
        if Instant::now() < deadline {
            return false;
        }
        self.sleep = None;
        self.recovery.resume_until = None;
        if self.playback_running() {
            self.toggle();
        }
        self.notice(t("Таймер сна: музыка остановлена."));
        true
    }

    /// Brings the volume back when the listener interrupts a fading ending.
    pub(super) fn cancel_fade(&mut self) {
        if self.fade_out.take().is_some() {
            self.send(Command::Volume(self.effective_volume()));
        }
    }

    pub(super) fn set_volume(&mut self, volume: f32) {
        let previous = self.effective_volume();
        self.muted = false;
        if self.settings.volume != volume {
            self.settings.volume = volume;
            self.changed();
        }
        if previous != self.effective_volume() {
            self.send(Command::Volume(volume));
        }
    }

    pub(super) fn playback_running(&self) -> bool {
        matches!(self.state.status, Playback::Playing | Playback::Buffering)
    }

    pub(super) fn can_edit_queue(&self) -> bool {
        self.together.service.role() != Some(crate::listen_together::Role::Guest)
    }

    pub(super) fn queue_edit(&mut self, redo: bool) {
        if self.can_edit_queue() && self.confirmation.is_none() && self.edits.apply(&mut self.settings.queue,redo) {
            self.changed();
        }
    }

    pub(super) fn clear_queue(&mut self) {
        if !self.can_edit_queue() {return;}
        self.edits.clear(&mut self.settings.queue,false);
        self.changed();
    }

    pub(super) fn clear_own_queue(&mut self) {
        if !self.can_edit_queue() {return;}
        self.edits.clear(&mut self.settings.queue,true);
        self.changed();
    }

    pub(super) fn update_presence(&self) {
        let Some(engine) = &self.engine else { return };
        let station = self.radio.as_ref().map(crate::radio::Station::as_track);
        let song = (self.state.status == Playback::Playing)
            .then_some(station.as_ref().or(self.settings.queue.current.as_ref()))
            .flatten();
        let playback_ms = song.and_then(|_| {
            let duration = self.duration();
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .ok()?;
            let start = (now.as_millis() as u64).saturating_sub(self.position());
            (duration > 0).then_some((start, start.saturating_add(duration)))
        });
        let quality = self
            .state
            .format
            .as_ref()
            .and_then(|fmt| fmt.quality())
            .or_else(|| Some(self.settings.quality.label()));
        let next = discord::presence_with_quality(&self.settings, song, playback_ms, quality);
        engine.presence.send_if_modified(|previous| {
            let changed = !discord::same(previous, &next);
            if changed {
                *previous = next;
            }
            changed
        });
    }
    pub(super) fn open_section(&mut self, artist: Collection, section: ArtistSection) {
        self.remember_view();
        self.collection = Some(artist);
        self.view = View::ArtistSection(section);
        self.refresh();
    }

    pub(super) fn seek_to(&mut self, position: u64) {
        if self.radio.is_some() { return; }
        let position = self.clamp_position(position);
        let position = self.current_markers().map_or(position, |m| m.playable_position(position));
        if self.state.status == Playback::Buffering {
            self.pending_seek = Some((self.generation, position));
            return;
        }
        self.cancel_fade();
        let previous = self.position();
        let records = self.play_activity.on_seek(previous, position, Self::now_ms());
        self.emit_play_activity(records);
        self.last_auto_seek = None;
        self.state.position = position;
        self.synced = Instant::now();
        if self.recovery.interrupted {
            return;
        }
        self.send(Command::Seek {
            position,
            quality: self.settings.quality,
        });
    }

    pub(super) fn seek_from_lyrics(&mut self, position: u64) {
        if self.radio.is_some() { return; }
        match self.state.status {
            Playback::Playing | Playback::Paused | Playback::Buffering => self.seek_to(position),
            _ => {
                if self.playable()
                    && let Some(track) = self.settings.queue.current.clone().filter(Track::playable)
                {
                    let position = if track.duration > 0 {
                        position.min(track.duration)
                    } else {
                        position
                    };
                    self.launch_at(track, position);
                }
            }
        }
    }

    pub(super) fn markers_enabled(&self) -> bool {
        self.settings.extensions.loopy_loop && self.radio.is_none()
            && self.together.service.role() != Some(crate::listen_together::Role::Guest)
    }

    fn markers_for(&self, id: &str, duration: u64) -> Option<&LoopMarkers> {
        if !self.markers_enabled() { return None; }
        self.settings.extensions.loopy_tracks.get(id).filter(|m| m.valid(duration))
    }

    pub(super) fn current_markers(&self) -> Option<&LoopMarkers> {
        self.markers_for(&self.settings.queue.current.as_ref()?.id, self.duration())
    }

    /// Wake at the next boundary even when the core reports only every few hundred ms.
    pub(super) fn marker_delay(&self) -> Duration {
        let idle = Duration::from_millis(400);
        if self.state.status != Playback::Playing { return idle; }
        let Some(m) = self.current_markers() else { return idle };
        let now = self.position();
        let next = m.skips.iter().map(|s| s.0).chain(m.end).filter(|&p| p > now).min();
        next.map_or(idle, |at| Duration::from_millis((at - now).clamp(10, 400)))
    }

    fn finish_song(&mut self, early: bool) -> bool {
        let generation = self.generation;
        if !self.end_gate.consume(generation, Playback::Ended) { return false; }
        if self.sleep == Some(SleepTimer::AfterSong) {
            self.sleep = None;
            self.notice(t("Таймер сна: музыка остановлена."));
        } else {
            self.next(true);
        }
        if early && self.generation == generation {
            self.send(Command::Stop(generation));
            self.state.status = Playback::Ended;
        }
        self.cancel_fade();
        true
    }

    pub(super) fn apply_markers(&mut self) -> bool {
        if self.state.status != Playback::Playing || self.seek.is_some() || !self.playable() {
            return false;
        }
        let Some(m) = self.current_markers() else { return false };
        let current = self.position();
        let mut target = m.playable_position(current);
        if target >= m.end.unwrap_or(self.duration()) && (m.end.is_some() || target != current) {
            if self.settings.repeat == Repeat::One && self.sleep != Some(SleepTimer::AfterSong) {
                target = m.playable_position(0);
            } else {
                return self.finish_song(true);
            }
        }
        // Ignore duplicate core reports, without suppressing a real short loop.
        let guard_ms = m.end.map_or(250, |end| end.saturating_sub(target).min(250));
        if target == current || self.last_auto_seek.is_some_and(|(to, at)| {
            to == target && at.elapsed() < Duration::from_millis(guard_ms)
        }) {
            return false;
        }
        self.seek_to(target);
        self.last_auto_seek = Some((target, Instant::now()));
        true
    }

    pub(super) fn toggle_shuffle(&mut self) {
        self.edits = Default::default();
        self.settings.shuffle = !self.settings.shuffle;
        if self.settings.shuffle {
            self.settings.queue.shuffle();
        }
        self.changed();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{catalog::FavoriteKind, model::ArtistListenersSource};

    fn signed_in() -> Player {
        let mut player = Player::from_settings(Settings::default(), PathBuf::new(), None);
        player.connection = Connection::Ready {
            store: Some("us".to_owned()),
            aac: true,
            embedded_auth: true,
            catalog_error: None,
        };
        player
    }

    fn song(id: &str) -> Track {
        Track { id: id.to_owned(), store: "us".to_owned(), ..Track::default() }
    }

    #[test]
    fn deleting_a_committed_copy_does_not_restart_the_new_next(){
        let mut p=signed_in();
        p.play_collection(vec![song("1"),song("2"),song("2"),song("3")],false);
        let b=p.settings.queue.upcoming[0].clone();
        let other=p.settings.queue.upcoming[1].entry;
        let generation=p.generation;
        p.state.two_deck=true;
        p.state.status=Playback::Playing;
        p.track_action(&b,TrackAction::Remove(0));
        assert_eq!(p.scheduled_entry,other);
        p.receive(Event::Advanced(generation,State{entry:b.entry,two_deck:true,status:Playback::Playing,
            position:1400,track_id:b.id.clone(),..State::default()}));
        assert_eq!(p.settings.queue.current.as_ref().unwrap().entry,b.entry);
        assert_eq!(p.settings.queue.upcoming[0].entry,other);
        assert_eq!(p.state.position,1400);
        assert_eq!(p.generation,generation+1);
        assert!(p.edits.label(false).is_none());
    }

    #[test]
    fn checking_the_queue_cancels_stops_on_429_and_does_not_restart_the_output() {
        let mut p=signed_in();
        p.play(song("10"));
        p.settings.queue.enqueue([song("11"),song("11")],true);
        let generation=p.generation;
        p.check_queue();
        let id=p.scan.id;
        assert_eq!(p.scan.total,2);
        p.check_queue();
        let reply=|id|Event::Checked(id,Box::new(song("11")),Ok(crate::catalog::Availability::Reissues(vec![song("22"),song("23")])));
        p.receive(reply(id));
        assert!(p.scan.pairs.is_empty());
        p.check_queue();
        p.receive(reply(p.scan.id));
        assert_eq!(p.settings.queue.upcoming[0].id,"11");
        p.apply_reissue(0,Some(1));
        assert_eq!(p.settings.queue.upcoming[1].id,"23");
        p.apply_reissue(0,None);
        assert_eq!(p.settings.queue.upcoming[1].id,"11");
        p.receive(Event::Checked(p.scan.id,Box::new(song("10")),Err(ApiError::RateLimited)));
        assert!(!p.scan.active && p.scan.error.is_some());
        assert_eq!(p.generation,generation);
    }

    #[test]
    fn missing_song_is_relinked_once_and_a_late_result_cannot_restart_playback() {
        let missing = |id: &str| State {
            status: Playback::Error, track_id: id.into(), position: 4500,
            error: Some("trackUnavailable".into()), ..State::default()
        };
        let success = |generation| Event::Relinked(generation, "us".into(), "11".into(), Ok(Some("21".into())));
        let mut p = signed_in();
        p.play(song("11"));
        let generation = p.generation;
        p.receive(Event::Playback(generation, missing("11")));
        assert_eq!(p.relinking.as_deref(), Some("11"));
        p.receive(success(generation));
        assert_eq!(p.settings.queue.current.as_ref().unwrap().id, "21");
        assert_eq!(p.generation, generation + 1);
        assert_eq!(p.state.position, 4500);
        p.receive(Event::Playback(p.generation, missing("21")));
        assert!(p.relinking.is_none());
        assert_eq!(p.notice.unwrap().0, CoreError::TrackUnavailable.message());
        p.play(song("11"));
        assert_eq!(p.settings.queue.current.as_ref().unwrap().id, "21");

        let mut p = signed_in();
        p.play(song("11"));
        let generation = p.generation;
        p.receive(Event::Playback(generation, missing("11")));
        p.stop();
        p.receive(success(generation));
        assert_eq!(p.settings.queue.current.as_ref().unwrap().id, "11");
        p.play(song("30"));
        p.receive(success(generation));
        assert_eq!(p.settings.queue.current.as_ref().unwrap().id, "30");
        p.receive(Event::Playback(p.generation, State {
            error: Some("serverUnavailable".into()), ..missing("30")
        }));
        assert!(p.relinking.is_none());
    }

    #[test]
    fn missing_standby_relinks_without_restarting_or_advancing_the_playing_deck() {
        let mut p = signed_in();
        p.play(song("10"));
        p.queue_tracks_next(vec![song("11"), song("12")]);
        let generation = p.generation;
        p.receive(Event::Playback(generation, State {
            status: Playback::Playing, two_deck: true, track_id: "10".into(), position: 4500,
            duration: 120000, ..State::default()
        }));
        p.check_crossfade();
        let unavailable = State {
            next_track_id: "11".into(), next_status: "trackUnavailable".into(), ..p.state.clone()
        };
        p.receive(Event::Playback(generation, unavailable.clone()));
        assert!(p.relinking_next());
        p.receive(Event::Relinked(generation, "us".into(), "11".into(), Ok(Some("21".into()))));
        assert_eq!(p.generation, generation);
        assert_eq!(p.state.position, 4500);
        assert_eq!(p.settings.queue.current.as_ref().unwrap().id, "10");
        assert_eq!(p.scheduled_next.as_deref(), Some("21"));
        p.receive(Event::Playback(generation, unavailable));
        assert!(!p.relinking_next());
        p.receive(Event::Advanced(generation, State {
            status: Playback::Playing, two_deck: true, track_id: "21".into(),
            position: 6200, duration: 120000, ..State::default()
        }));
        assert_eq!(p.settings.queue.current.as_ref().unwrap().id, "21");
        assert_eq!(p.scheduled_next.as_deref(), Some("12"));
        assert_eq!(p.state.position, 6200);
    }

    #[test]
    fn two_deck_switch_advances_queue_without_another_fade_or_restart() {
        let mut p = signed_in();
        p.play(song("12"));
        p.queue_tracks_next(vec![song("i.file"), song("14")]);
        p.set_crossfade(crate::model::CrossfadeMode::Manual, 6);
        let generation = p.generation;
        p.receive(Event::Advanced(generation, State {
            status: Playback::Playing, two_deck: true, track_id: "i.file".into(),
            position: 6000, duration: 120000, ..State::default()
        }));
        assert_eq!(p.settings.queue.current.as_ref().unwrap().id, "i.file");
        assert_eq!(p.state.position, 6000);
        assert_eq!(p.scheduled_next.as_deref(), Some("14"));
        p.set_sleep(Some(SleepTimer::AfterSong));
        assert!(p.scheduled_next.is_none());
        p.check_crossfade();
        assert!(p.fade_out.is_none());
    }

    #[test]
    fn search_wave_fills_only_the_requested_queue_without_skipping_the_seed() {
        let mut p = signed_in();
        p.play_search_result(song("101"));
        let id = p.generation;
        assert!(p.wave_pending);
        let mut blocked = song("102");
        blocked.artist = "Blocked".into();
        p.settings.blocked_artists.push(crate::model::BlockedArtist { name: blocked.artist.clone(), id: String::new() });
        p.receive(Event::Wave(id, WaveMode::Flow, Ok(vec![song("101"), blocked, song("103")])));
        assert_eq!(p.settings.extensions.wave_mode, WaveMode::Off);
        assert_eq!(p.settings.queue.current.as_ref().unwrap().id, "101");
        assert_eq!(p.settings.queue.upcoming, [song("103")]);
        p.play_search_result(song("104"));
        p.stop();
        p.receive(Event::Wave(p.generation, WaveMode::Flow, Ok(vec![song("106")])));
        assert!(p.settings.queue.upcoming.is_empty());
    }

    fn song_key(id: &str) -> FavoriteKey {
        FavoriteKey { kind: FavoriteKind::Song, id: id.to_owned() }
    }

    #[test]
    fn privacy_playback_while_disabled_cannot_be_reported_on_reenable() {
        let mut p = signed_in();
        p.settings.apple_play_activity = false;
        p.play(song("123"));
        p.receive(Event::Playback(p.generation, State {
            status: Playback::Playing,
            duration: 60_000,
            ..State::default()
        }));
        p.settings.apple_play_activity = true;
        let records = p.play_activity.on_paused(5_000, Player::now_ms() + 5_000);
        assert!(records.is_empty());
    }

    #[test]
    fn privacy_opt_out_ends_the_old_segment_and_opt_in_starts_a_new_one() {
        let mut p = signed_in();
        p.play(song("123"));
        let playing = |position| State {
            status: Playback::Playing,
            position,
            duration: 60_000,
            ..State::default()
        };
        p.receive(Event::Playback(p.generation, playing(0)));
        p.set_apple_play_activity(false);
        assert!(p.play_activity.on_paused(5_000, Player::now_ms() + 5_000).is_empty());
        p.receive(Event::Playback(p.generation, playing(10_000)));
        p.set_apple_play_activity(true);
        p.receive(Event::Playback(p.generation, playing(20_000)));
        let records = p.play_activity.on_paused(25_000, Player::now_ms() + 5_000);
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].start_position_ms, 20_000);
    }

    fn downloaded(bytes: u64) -> crate::engine::DownloadedTrack {
        crate::engine::DownloadedTrack { bytes, evicted: Vec::new() }
    }

    #[test]
    fn offline_eviction_uses_actual_core_ids_even_when_timestamps_tie() {
        let mut p = signed_in();
        let quality = p.settings.quality;
        p.set_offline_cache_limit(1024);
        for id in ["1", "2"] {
            p.offline.upsert(crate::offline::OfflineTrackRecord {
                track: song(id), quality, bytes: 512 * 1024 * 1024, downloaded_at: 7,
            });
        }
        p.download_track(song("3"));
        let mut saved = downloaded(512 * 1024 * 1024);
        saved.evicted.push("2".into());
        p.receive(Event::OfflineDownloadFinished(p.offline_request, song("3"), quality, Ok(saved)));
        assert!(p.is_downloaded("1") && !p.is_downloaded("2") && p.is_downloaded("3"));
    }

    #[test]
    fn offline_oversize_keeps_old_tracks_and_continues_the_batch() {
        let mut p = signed_in();
        let quality = p.settings.quality;
        p.download_tracks(vec![song("1"), song("2"), song("3")]);
        p.receive(Event::OfflineDownloadFinished(p.offline_request, song("1"), quality, Ok(downloaded(256))));
        // The user can also lower the limit while the second request is in flight.
        p.set_offline_cache_limit(1024);
        p.receive(Event::OfflineDownloadFinished(p.offline_request, song("2"), quality, Ok(downloaded(1024 * 1024 * 1024 + 1))));
        assert!(p.is_downloaded("1") && !p.is_downloaded("2"));
        assert!(p.offline_failed && p.offline_pending.contains("3"));
        p.receive(Event::OfflineDownloadFinished(p.offline_request, song("3"), quality, Ok(downloaded(512))));
        assert!(p.is_downloaded("3"));
        assert_ne!(p.notice.map(|n| n.0), Some(t("Трек сохранён для оффлайн-прослушивания.")));
    }

    #[test]
    fn explicitly_saving_a_group_track_keeps_it_without_downloading_again() {
        let mut p = signed_in();
        let quality = p.settings.quality;
        p.offline.group(crate::offline::Group {
            key: "album".into(), name: "test".into(), quality,
            tracks: vec![song("1"), song("2"), song("3")],
        });
        for id in ["1", "2", "3"] {
            p.offline.upsert(crate::offline::OfflineTrackRecord {
                track: song(id), quality, bytes: 42, downloaded_at: 7,
            });
        }
        p.download_track(song("1"));
        p.download_tracks(vec![song("2"), song("2")]);
        assert!(p.offline_pending.is_empty() && p.offline_queue.is_empty());
        assert_eq!(p.offline.summaries()[0].reclaim, 42);
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("index.json");
        p.offline.save(&path).unwrap();
        p.offline = crate::offline::OfflineIndex::load(&path);
        p.remove_download_group("album");
        assert!(p.is_downloaded("1") && p.is_downloaded("2") && !p.is_downloaded("3"));
    }

    #[test]
    fn offline_repeated_batch_does_not_report_pending_songs_as_saved() {
        let mut p = signed_in();
        for _ in 0..2 {
            p.download_tracks(vec![song("1"), song("2"), song("2")]);
        }
        assert!(p.offline.entries.is_empty());
        assert_eq!(p.offline_queue.len(), 1);
        assert_ne!(p.notice.map(|n| n.0), Some(t("Все треки уже загружены для оффлайна.")));
    }

    #[test]
    fn late_download_after_clear_cannot_replace_the_new_job_or_stop_music() {
        let mut p = signed_in();
        p.play(song("1"));
        p.state.status = Playback::Playing;
        p.download_track(song("2"));
        let old = p.offline_request;
        p.clear_offline_cache();
        p.download_tracks(vec![song("2"), song("3")]);
        let quality = p.settings.quality;
        for result in [Ok(downloaded(10)), Err(CoreError::Pipe)] {
            p.receive(Event::OfflineDownloadFinished(old, song("2"), quality, result));
            assert!(!p.is_downloaded("2"));
            assert!(p.is_downloading("2") && p.is_downloading("3"));
        }
        p.receive(Event::OfflineDownloadFinished(p.offline_request, song("2"), quality, Err(CoreError::Decode)));
        assert!(p.offline_pending.contains("3"));
        p.receive(Event::OfflineDownloadFinished(p.offline_request, song("3"), quality, Ok(downloaded(256))));
        assert!(p.is_downloaded("3") && !p.is_downloaded("2"));
        assert_eq!(p.settings.queue.current, Some(song("1")));
        assert_eq!(p.state.status, Playback::Playing);
    }

    #[test]
    fn offline_batch_preserves_order_across_cached_active_and_queued_tracks() {
        let mut p = signed_in();
        p.offline.entries.push(crate::offline::OfflineTrackRecord {
            track: song("1"), quality: crate::model::Quality::Lossless, bytes: 42, downloaded_at: 1,
        });
        p.offline_pending.insert("2".into());
        p.offline_queue.push_back(song("3"));
        p.download_tracks(["1", "4", "2", "", "3", "4", "i.a123", "5"].map(song).into());
        assert_eq!(p.offline_queue.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["3", "4", "i.a123", "5"]);
        assert_eq!(p.offline_pending, HashSet::from(["2".to_owned()]));
    }

    #[test]
    #[ignore = "timing of batch processing without disk or network"]
    fn offline_batch_timings() {
        for count in [1_000, 10_000] {
            let mut p = signed_in();
            p.offline_pending.insert("0".into());
            let tracks: Vec<_> = (1..=count).map(|id| song(&id.to_string())).collect();
            let input = tracks.clone();
            let start = Instant::now();
            let mut reference = VecDeque::<Track>::new();
            for track in tracks {
                if track.playable() && !p.is_downloaded(&track.id) && !p.offline_pending.contains(&track.id)
                    && !reference.iter().any(|other| other.id == track.id) {
                    reference.push_back(track);
                }
            }
            let old = start.elapsed();
            let start = Instant::now();
            p.download_tracks(input);
            let elapsed = start.elapsed();
            assert_eq!(reference, p.offline_queue);
            eprintln!("offline count={count} previous_us={} new_us={}", old.as_micros(), elapsed.as_micros());
        }
    }

    #[test]
    fn previous_does_not_turn_a_blocked_list_member_into_a_manual_request() {
        let mut p = signed_in();
        let blocked = Track { artist: "Blocked".into(), ..song("2") };
        p.play_collection(vec![song("1"), blocked, song("3")], false);
        p.next(true);
        assert_eq!(p.settings.queue.current.as_ref().unwrap().id, "2");
        p.toggle_block("", "Blocked");
        p.previous();
        assert_eq!(p.settings.queue.current, Some(song("1")));
        assert!(!p.settings.queue.has_manual_tracks());
        p.next(true);
        assert_eq!(p.settings.queue.current, Some(song("3")));
    }

    #[test]
    fn replacing_lists_preserves_manual_order_and_skips_blocked_songs() {
        let mut p = signed_in();
        p.settings.confirm_queue = true;
        let blocked = Track { artist: "A".into(), ..song("7") };
        p.settings.queue.enqueue([song("8"), blocked.clone()], true);
        p.toggle_block("12", "A");
        p.play_library_from([song("1"), song("2"), blocked.clone(), song("3")].iter(), 1);
        assert!(p.confirmation.is_some());
        p.keep_manual_queue();
        assert_eq!(p.settings.queue.current, Some(song("2")));
        assert_eq!(p.settings.queue.upcoming.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["8", "7", "3"]);
        p.settings.repeat = crate::model::Repeat::All;
        for id in ["8", "7", "3", "1", "2", "3", "1"] {
            p.next(true);
            assert_eq!(p.settings.queue.current.as_ref().unwrap().id, id);
        }
        p.settings.confirm_queue = false;
        p.queue_tracks_next(vec![song("10")]);
        p.play_collection(vec![blocked, song("11"), song("12")], false);
        assert_eq!(p.settings.queue.current, Some(song("11")));
        assert!(p.settings.queue.has_manual_tracks());
        p.clear_own_queue();
        assert_eq!(p.settings.queue.upcoming, [song("12")]);
        p.toggle_block("12", "A");
        assert!(p.settings.blocked_artists.is_empty());
    }

    #[test]
    fn local_lyrics_ignore_late_network_and_dialog_results() {
        let mut p = signed_in();
        p.lyrics_open = true;
        p.play(song("1"));
        let entry = crate::lyrics::custom::Entry::song(&song("1"));
        let generation = p.generation;
        let request = p.lyrics_id;
        let file = || Lyrics::new(crate::lyrics::LyricsContent::Plain("local".into()), crate::lyrics::Provider::File);
        p.apply_ttml(&entry, generation, file(), false);
        p.receive(Event::Lyrics(request, Ok(Arc::new(Lyrics::new(crate::lyrics::LyricsContent::Instrumental, crate::lyrics::Provider::Lrclib)))));
        p.refresh_lyrics();
        assert!(p.lyrics.as_ref().unwrap().as_ref().unwrap().credits.provider == crate::lyrics::Provider::File);
        p.toggle_lyrics();
        assert!(p.ttml_once.is_some());
        p.toggle_lyrics();
        assert!(p.lyrics.is_some());
        p.toggle_lyrics();
        p.play(song("2"));
        p.toggle_lyrics();
        p.apply_ttml(&entry, generation, file(), true);
        assert!(p.lyrics.is_none() && p.ttml_once.is_none());
    }

    #[test]
    fn qa_failed_background_save_retries_once_on_close() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = signed_in();
        p.file = dir.path().join("профиль.json");
        p.settings.save(&p.file).unwrap();
        p.settings.volume = 17.0;
        let (send, receive) = std::sync::mpsc::channel();
        p.settings_write = Some(receive);
        send.send(false).unwrap();
        assert!(p.poll_settings_write());
        p.flush_settings();
        assert_eq!(Settings::load(&p.file).volume, 17.0);
    }

    #[test]
    fn queue_confirmation_follows_each_manual_copy_across_shuffle_and_restore() {
        let mut p = signed_in();
        p.settings.confirm_queue = true;
        p.settings.queue.upcoming = vec![song("1")];
        p.play_collection(vec![song("2"), song("3")], false);
        assert!(p.confirmation.is_none());
        p.track_action(&song("3"), TrackAction::Queue);
        assert!(p.settings.queue.upcoming[0].queued_by_user);
        assert!(!p.settings.queue.upcoming[1].queued_by_user);
        assert_eq!(p.settings.queue.jump(1), Some(song("3")));
        assert!(p.confirm_queue_loss(), "the other copy is manual");
        p.settings.queue.shuffle();
        p.settings.queue = serde_json::from_slice(&serde_json::to_vec(&p.settings.queue).unwrap()).unwrap();
        p.play_library_from([song("4")].iter(), 0);
        assert!(matches!(p.confirmation.take(), Some(Confirmation::ReplaceLibraryQueue { .. })));
        p.play_collection(vec![song("5")], true);
        assert!(matches!(p.confirmation.take(), Some(Confirmation::ReplaceQueue { .. })));
        p.track_action(&song("3"), TrackAction::Remove(0));
        assert!(!p.confirm_queue_loss());
        p.settings.queue.upcoming.push(song("3"));
        p.track_action(&song("3"), TrackAction::Next);
        assert_eq!(p.settings.queue.jump(0), Some(song("3")));
        assert!(!p.confirm_queue_loss(), "the automatic copy is still queued");
        p.queue_tracks_next(vec![song("6"), song("7")]);
        p.queue_tracks_append(vec![song("8")]);
        assert_eq!(p.settings.queue.upcoming.iter().map(|t| t.queued_by_user).collect::<Vec<_>>(),
            [true, true, true, false]);
        assert_eq!(p.settings.queue.upcoming.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["6", "7", "8", "3"]);
        p.settings.confirm_queue = false;
        assert!(!p.confirm_queue_loss());
        p.replace_queue(vec![song("9"), song("10")], false);
        p.settings.confirm_queue = true;
        assert!(!p.confirm_queue_loss());
    }

    #[test]
    fn recovery_preserves_queue_position_and_does_not_count_song_twice() {
        let mut p = signed_in();
        let ready = p.connection.clone();
        p.play(song("1"));
        p.settings.queue.upcoming.push(song("2"));
        p.receive(Event::Playback(p.generation, State { status: Playback::Playing, position: 13_400, ..State::default() }));
        let previous = p.generation;
        p.receive(Event::Connection(Connection::Fault(CoreError::Pipe)));
        assert!(p.recovery.retry_at.is_some());
        assert_eq!(p.state.status, Playback::Paused);
        let position = p.position();
        assert!(position >= 13_400);
        p.receive(Event::Connection(Connection::Fault(CoreError::Timeout)));
        p.receive(Event::Connection(ready));
        assert_eq!(p.generation, previous + 1);
        assert_eq!(p.position(), position);
        assert_eq!(p.state.status, Playback::Buffering);
        p.receive(Event::Playback(previous, State { status: Playback::Ended, ..State::default() }));
        p.receive(Event::Playback(p.generation, State { status: Playback::Playing, ..State::default() }));
        assert_eq!(p.settings.queue.play_count(&song("1")), Some(1));
        assert_eq!(p.settings.queue.upcoming, [song("2")]);
    }

    #[test]
    fn interrupted_pause_and_expired_sleep_timer_wait_for_explicit_play() {
        for status in [Playback::Paused, Playback::Playing] {
            let mut p = signed_in();
            let ready = p.connection.clone();
            p.play(song("1"));
            p.state.status = status;
            p.state.position = 8300;
            p.receive(Event::Connection(Connection::Fault(CoreError::Pipe)));
            if status == Playback::Playing {
                p.set_sleep(Some(SleepTimer::At(Instant::now())));
                p.check_sleep_timer();
            }
            p.receive(Event::Connection(ready));
            assert_eq!(p.state.status, Playback::Paused);
            p.seek_to(13_700);
            p.toggle();
            assert_eq!((p.state.status, p.position()), (Playback::Buffering, 13_700));
        }
    }

    #[test]
    fn retry_backoff_respects_rate_limit_and_stops_for_permanent_failures() {
        let mut r = Recovery::default();
        let now = Instant::now();
        for seconds in [1, 2, 4, 8, 16, 32, 60, 60] {
            r.schedule(&Connection::Fault(CoreError::Pipe), now);
            assert_eq!(r.retry_at, Some(now + Duration::from_secs(seconds)));
        }
        r.schedule(&signed_in().connection, now);
        let later = now + Duration::from_secs(31);
        r.schedule(&Connection::Fault(CoreError::Pipe), later);
        assert_eq!(r.retry_at, Some(later + Duration::from_secs(1)));
        for (error, delay) in [(ApiError::RateLimited, Some(60)), (ApiError::Authorization, None)] {
            r.schedule(&Connection::Ready { store: None, aac: true, embedded_auth: true, catalog_error: Some(error) }, later);
            assert_eq!(r.retry_at, delay.map(|s| later + Duration::from_secs(s)));
        }
        for error in [CoreError::Missing, CoreError::Integrity, CoreError::Incompatible, CoreError::SignIn] {
            r.schedule(&Connection::Fault(error), later);
            assert!(r.retry_at.is_none());
        }
    }

    #[test]
    fn incomplete_storefronts_keep_the_browse_region() {
        let mut p = signed_in();
        p.settings.region = "ru".into();
        p.receive(Event::Storefronts(Ok(vec![])));
        p.navigate(View::Browse);
        assert!(matches!(p.page_query, Some(ViewQuery::Browse(region)) if region == "ru"));
    }

    #[test]
    fn buffering_coalesces_seeks_and_does_not_transfer_them_to_a_new_song() {
        let mut p = signed_in();
        p.launch(song("1"));
        let id = p.generation;
        p.seek_from_lyrics(7_500);
        p.seek_to(13_400);
        assert_eq!(p.state.position, 0);
        p.receive(Event::Playback(id, State { status: Playback::Paused, ..State::default() }));
        assert_eq!(p.position(), 13_400);
        p.launch(song("2"));
        p.seek_to(8_000);
        p.launch(song("3"));
        p.receive(Event::Playback(id + 1, State { status: Playback::Playing, ..State::default() }));
        assert_eq!(p.state.status, Playback::Buffering);
        p.receive(Event::Playback(id + 2, State { status: Playback::Paused, ..State::default() }));
        assert_eq!(p.position(), 0);
    }

    #[test]
    fn loopy_wave_survives_the_internal_stop() {
        let mut p = signed_in();
        p.settings.extensions.wave_mode = WaveMode::Flow;
        p.settings.extensions.loopy_tracks.insert("1".into(), LoopMarkers {
            end: Some(15_000), ..Default::default()
        });
        p.play(Track { duration: 60_000, ..song("1") });
        p.state.status = Playback::Playing;
        p.seek_to(15_000);
        assert!(p.apply_markers());
        assert!(p.wave_pending);
        let id = p.generation;
        p.receive(Event::Playback(id, State::default()));
        p.receive(Event::Wave(id, WaveMode::Flow, Ok(vec![song("2")])));
        assert_eq!(p.settings.queue.current.unwrap().id, "2");
    }

    #[test]
    fn autoplay_recovers_after_timeout_and_checks_the_latest_blocklist() {
        let mut p = signed_in();
        p.settings.extensions.wave_mode = WaveMode::Flow;
        p.play(song("1"));
        let id = p.generation;
        p.next(false);
        assert!(p.wave_pending);
        p.receive(Event::Wave(id, WaveMode::Flow, Err(ApiError::Network)));
        assert!(!p.wave_pending);
        p.next(false);
        assert!(p.wave_pending);
        p.toggle_block("", "Blocked");
        let skip = Track { artist: "Blocked".into(), ..song("2") };
        p.receive(Event::Wave(id, WaveMode::Flow, Ok(vec![skip, song("3")])));
        assert_eq!(p.settings.queue.current.as_ref().unwrap().id, "3");
        assert!(p.settings.queue.upcoming.is_empty());
        assert!(!p.wave_pending);
    }

    #[test]
    fn loopy_manual_stop_prevents_late_wave_and_end_events() {
        let mut p = signed_in();
        p.settings.extensions.wave_mode = WaveMode::Flow;
        p.play(song("1"));
        let id = p.generation;
        p.next(false);
        assert!(p.wave_pending);
        p.stop();
        p.receive(Event::Wave(id, WaveMode::Flow, Ok(vec![song("2")])));
        p.receive(Event::Playback(id, State { status: Playback::Ended, ..State::default() }));
        assert_eq!(p.generation, id);
        assert!(!p.wave_pending);
    }

    #[test]
    fn loopy_fades_at_the_last_playable_section() {
        let mut p = signed_in();
        p.set_crossfade(crate::model::CrossfadeMode::Manual, 4);
        p.settings.extensions.loopy_tracks.insert("1".into(), LoopMarkers {
            start: Some(1_000), end: Some(30_000), skips: vec![(20_000, 25_000), (25_000, 31_000)]
        });
        p.play(Track { duration: 60_000, ..song("1") });
        p.state.status = Playback::Playing;
        p.seek_to(17_000);
        p.check_crossfade();
        assert_eq!(p.fade_out, Some(p.generation));
        p.settings.extensions.loopy_tracks.clear();
        p.check_crossfade();
        assert_eq!(p.fade_out, None);
        p.settings.extensions.loopy_tracks.insert("1".into(), LoopMarkers {
            start: Some(50_000), ..Default::default()
        });
        p.seek_to(58_000);
        p.check_crossfade();
        assert_eq!(p.fade_out, None);
    }

    #[test]
    fn loopy_respects_repeat_and_persists_per_track() {
        let mut p = signed_in();
        let bounds = LoopMarkers { start: Some(2000), end: Some(15_000), skips: vec![(5000, 7500), (7500, 9000)] };
        assert!(!bounds.valid(14_000));
        assert!(!LoopMarkers { skips: vec![(0, 15_000)], ..bounds.clone() }.valid(20_000));
        p.settings.extensions.loopy_tracks.insert("1".into(), bounds.clone());
        p.settings = serde_json::from_slice(&serde_json::to_vec(&p.settings).unwrap()).unwrap();
        p.play(Track { duration: 20_000, ..song("1") });
        assert_eq!(p.state.position, 2000);
        p.state.status = Playback::Playing;
        p.seek_to(6000);
        assert_eq!(p.state.position, 9000);
        p.settings.repeat = Repeat::One;
        p.seek_to(15_100);
        assert!(p.apply_markers());
        assert_eq!(p.state.position, 2000);
        assert!(!p.apply_markers());
        p.settings.repeat = Repeat::Off;
        p.settings.queue.upcoming.push(song("2"));
        p.seek_to(15_001);
        assert!(p.apply_markers());
        assert_eq!(p.settings.queue.current.as_ref().unwrap().id, "2");
        assert_eq!(p.state.position, 0);
        p.settings.extensions.loopy_loop = false;
        p.play(Track { duration: 20_000, ..song("1") });
        assert_eq!(p.state.position, 0);
        assert_eq!(p.settings.extensions.loopy_tracks["1"], bounds);
    }

    #[test]
    fn artist_data_source_switch_uses_its_own_cache_and_ignores_late_results() {
        let mut player = signed_in();
        let artist = serde_json::from_value(serde_json::json!({
            "id": "42", "kind": "artists", "name": "Artist", "artist": "", "store": "us",
            "genre": "", "year": "", "explicit": false, "release_date": "", "copyright": "",
            "wide_art": false,
        })).unwrap();
        player.view = View::Collection;
        player.page = Some(Ok(Arc::new(Page { collection: Some(artist), ..Page::default() })));
        let info = |count| Some(Arc::new(ArtistInfo {
            monthly_listeners: Some(count),
            upcoming: None,
            cache_lifetime: crate::artist_data::CACHE_LIFETIME,
        }));
        let count = |player: &Player, provider| {
            player.artist_data.get(&provider).and_then(|info| info.monthly_listeners)
        };

        player.settings.extensions.artist_listeners = ArtistListenersSource::BothSum;
        player.refresh_artist_data();
        let yandex = player.artist_data_active[&Provider::Yandex].1;
        let spotify = player.artist_data_active[&Provider::Spotify].1;
        player.receive(Event::ArtistData(yandex, Provider::Yandex, info(100)));
        assert_eq!(count(&player, Provider::Yandex), Some(100));
        assert_eq!(count(&player, Provider::Spotify), None);

        player.settings.extensions.artist_listeners = ArtistListenersSource::BothSeparate;
        player.refresh_artist_data();
        assert_eq!(player.artist_data_active[&Provider::Spotify].1, spotify);
        let stale = ArtistInfo { monthly_listeners: Some(150), upcoming: None, cache_lifetime: Duration::ZERO };
        player.receive(Event::ArtistData(spotify, Provider::Spotify, Some(Arc::new(stale))));
        player.receive(Event::ArtistData(spotify, Provider::Spotify, None));
        assert_eq!(count(&player, Provider::Spotify), Some(150));
        player.receive(Event::ArtistData(spotify, Provider::Spotify, info(200)));
        assert_eq!(count(&player, Provider::Spotify), Some(200));

        player.settings.extensions.artist_listeners = ArtistListenersSource::Spotify;
        player.refresh_artist_data();
        player.receive(Event::ArtistData(yandex, Provider::Yandex, info(101)));
        assert_eq!(count(&player, Provider::Yandex), None);
        assert_eq!(count(&player, Provider::Spotify), Some(200));

        player.settings.extensions.artist_listeners = ArtistListenersSource::None;
        player.refresh_artist_data();
        player.receive(Event::ArtistData(spotify, Provider::Spotify, info(201)));
        assert!(player.artist_data.is_empty());

        player.settings.extensions.artist_listeners = ArtistListenersSource::BothSum;
        player.refresh_artist_data();
        assert_eq!(count(&player, Provider::Yandex), Some(100));
        assert_eq!(count(&player, Provider::Spotify), Some(200));

        // A service switched off is not asked and shows nothing; the other one stays.
        player.settings.extensions.artist_providers.spotify = false;
        player.refresh_artist_data();
        assert!(!player.artist_data_active.contains_key(&Provider::Spotify));
        assert_eq!(count(&player, Provider::Spotify), None);
        assert_eq!(count(&player, Provider::Yandex), Some(100));
    }

    #[test]
    fn auto_fade_skips_short_tracks_and_cancels_when_settings_change() {
        use crate::model::CrossfadeMode;
        let mut p = signed_in();
        p.set_crossfade(CrossfadeMode::Auto, 0);
        p.launch(Track { duration: 200_000, ..song("1") });
        p.state.status = Playback::Playing;
        p.state.position = 198_000;
        p.check_crossfade();
        assert!(p.fade_out.is_some());
        p.next(false);
        p.launch(Track { duration: 9000, ..song("2") });
        p.state.auto_fade_ms = 2500;
        assert_eq!(p.effective_crossfade_ms(), 0);
        p.set_crossfade(CrossfadeMode::Manual, 3);
        assert_eq!(p.effective_crossfade_ms(), 3000);
        p.state.status = Playback::Playing;
        p.state.position = 8000;
        p.check_crossfade();
        assert!(p.fade_out.is_some());
        p.set_crossfade(CrossfadeMode::Off, 0);
        assert!(p.fade_out.is_none());
        assert_eq!(p.effective_crossfade_ms(), 0);
    }

    #[test]
    fn crossfade_starts_in_the_last_seconds_and_a_skip_fades_the_next_song_in() {
        let mut player = signed_in();
        player.set_crossfade(crate::model::CrossfadeMode::Manual, 4);
        player.launch(Track { duration: 200_000, ..song("1") });
        player.settings.queue.upcoming.push(Track { duration: 200_000, ..song("2") });
        let playing_at = |player: &mut Player, position| {
            player.state.status = Playback::Playing;
            player.state.position = position;
            player.synced = Instant::now();
        };

        playing_at(&mut player, 150_000);
        player.check_crossfade();
        assert_eq!(player.fade_out, None, "not yet in the last four seconds");
        playing_at(&mut player, 197_000);
        player.check_crossfade();
        assert_eq!(player.fade_out, Some(player.generation));

        // A seek back interrupts the fade; the volume comes back.
        player.seek_to(10_000);
        assert_eq!(player.fade_out, None);

        playing_at(&mut player, 197_000);
        player.check_crossfade();
        player.next(false);
        assert_eq!(player.fade_out, None, "the next song took over the fade and fades in");
        assert_eq!(player.settings.queue.current.as_ref().map(|track| track.id.as_str()), Some("2"));

        // Off, a repeated song and a song too short for it never fade.
        playing_at(&mut player, 197_000);
        player.settings.repeat = Repeat::One;
        player.check_crossfade();
        assert_eq!(player.fade_out, None);
        player.settings.repeat = Repeat::default();
        player.set_crossfade(crate::model::CrossfadeMode::Off, 0);
        player.check_crossfade();
        assert_eq!(player.fade_out, None);
        player.set_crossfade(crate::model::CrossfadeMode::Manual, 12);
        player.state.duration = 30_000;
        playing_at(&mut player, 25_000);
        player.check_crossfade();
        assert_eq!(player.fade_out, None);
    }

    #[test]
    fn sleep_timer_stops_at_the_end_of_the_song_or_when_its_time_comes() {
        let mut player = signed_in();
        player.settings.queue.upcoming.push(song("2"));
        player.launch(song("1"));
        player.set_sleep(Some(SleepTimer::AfterSong));
        let generation = player.generation;
        player.receive(Event::Playback(generation, State { status: Playback::Ended, ..State::default() }));
        assert_eq!(player.generation, generation, "no next song starts");
        assert_eq!(player.sleep, None, "the timer is used up");
        assert_eq!(player.settings.queue.upcoming.len(), 1);

        player.set_sleep(Some(SleepTimer::At(Instant::now() + Duration::from_secs(60))));
        assert!(!player.check_sleep_timer());
        player.set_sleep(Some(SleepTimer::At(Instant::now())));
        assert!(player.check_sleep_timer());
        assert_eq!(player.sleep, None);
        assert!(player.notice.is_some());
    }

    #[test]
    fn apple_music_favorite_is_optimistic_and_rolls_back_when_refused() {
        let mut player = signed_in();
        let track = song("42");
        player.receive(Event::FavoriteIds(HashSet::new()));
        player.track_action(&track, TrackAction::Favorite);
        let control = player.favorite_control(&FavoriteTarget::Song(track.clone()));
        assert!(control.active && control.busy && !control.enabled);
        // A second click while Apple Music answers does not send another request.
        player.track_action(&track, TrackAction::Favorite);
        assert!(player.remote_favorite(&track));

        player.receive(Event::Favorite(song_key("42"), true, Err(ApiError::Unavailable)));
        assert!(!player.remote_favorite(&track));
        assert!(player.favorite_control(&FavoriteTarget::Song(track)).enabled);
        assert!(player.notice.is_some_and(|(text, _)| text.contains("восстановлено")));
    }

    #[test]
    fn confirmed_changes_outrank_an_index_that_has_not_caught_up() {
        let mut player = signed_in();
        let track = song("42");
        player.receive(Event::FavoriteIds(HashSet::new()));
        player.track_action(&track, TrackAction::Favorite);
        player.receive(Event::Favorite(song_key("42"), true, Ok(song_key("42"))));
        player.receive(Event::FavoriteIds(HashSet::new()));
        assert!(player.remote_favorite(&track));

        // The heart removes the song again.
        player.receive(Event::FavoriteIds(HashSet::from([song_key("42")])));
        player.track_action(&track, TrackAction::Favorite);
        assert!(!player.remote_favorite(&track));
        player.receive(Event::Favorite(song_key("42"), false, Ok(song_key("42"))));
        player.receive(Event::FavoriteIds(HashSet::from([song_key("42")])));
        assert!(!player.remote_favorite(&track));
        assert!(player.favorite_control(&FavoriteTarget::Song(track)).label.starts_with("В избранное"));
    }

    #[test]
    fn favorites_are_disabled_without_an_apple_music_account() {
        let mut player = Player::from_settings(Settings::default(), PathBuf::new(), None);
        player.connection = Connection::SignedOut { embedded_auth: true };
        let track = song("42");
        let control = player.favorite_control(&FavoriteTarget::Song(track.clone()));
        assert!(!control.enabled && !control.active);
        assert_eq!(control.tooltip, FAVORITES_SIGN_IN);
        player.track_action(&track, TrackAction::Favorite);
        assert!(!player.remote_favorite(&track));
        assert_eq!(player.notice.map(|(text, _)| text), Some(FAVORITES_SIGN_IN));
    }

    #[test]
    fn library_items_use_their_catalog_favorites() {
        let mut player = signed_in();
        let artist = Collection {
            id: "r.abc".to_owned(),
            kind: "library-artists".to_owned(),
            artist_id: Some("909".to_owned()),
            ..serde_json::from_value(serde_json::json!({
                "id": "", "kind": "", "name": "", "artist": "", "store": "", "art": null,
                "genre": "", "year": "", "explicit": false, "artist_id": null,
                "release_date": "", "copyright": "", "wide_art": false, "biography": null,
                "origin": null, "born_or_formed": null, "motion_square": null,
                "motion_tall": null, "url": null
            }))
            .unwrap()
        };
        assert!(!player.collection_favorite(&artist));
        player.receive(Event::FavoriteIds(HashSet::from([FavoriteKey {
            kind: FavoriteKind::Artist,
            id: "909".to_owned(),
        }])));
        assert!(player.collection_favorite(&artist));
        let mut playlist = artist.clone();
        playlist.kind = "library-playlists".to_owned();
        assert!(!player.collection_favorite(&playlist));
    }

    #[test]
    fn history_restores_cached_library_tabs_without_waiting_for_core() {
        let mut settings = Settings::default();
        settings.start_page = StartPage::Library;
        let mut player = Player::from_settings(settings, PathBuf::new(), None);
        player.connection = Connection::Ready {
            store: Some("us".to_owned()),
            aac: true,
            embedded_auth: true,
            catalog_error: None,
        };
        player.refresh();
        let songs = Arc::new(Page::default());
        player.receive(Event::Page(player.request, Ok(songs.clone())));
        player.select_library_tab(LibraryTab::Artists);
        let artists = Arc::new(Page::default());
        player.receive(Event::Page(player.request, Ok(artists.clone())));
        let delayed = player.request;

        player.go_back();
        assert!(player.library_tab == LibraryTab::Songs);
        assert!(Arc::ptr_eq(
            player.page.as_ref().unwrap().as_ref().unwrap(),
            &songs
        ));
        player.receive(Event::Page(delayed, Ok(artists.clone())));
        assert!(Arc::ptr_eq(
            player.page.as_ref().unwrap().as_ref().unwrap(),
            &songs
        ));
        player.go_forward();
        assert!(player.library_tab == LibraryTab::Artists);
        assert!(Arc::ptr_eq(
            player.page.as_ref().unwrap().as_ref().unwrap(),
            &artists
        ));
    }

    #[test]
    fn both_playlist_kinds_require_confirmation_for_the_exact_playlist() {
        for kind in ["library-playlists", "playlists"] {
            let mut player = signed_in();
            let item = Collection {
                kind: kind.into(),
                id: "p.42".into(),
                name: "Evening Mix".into(),
                ..Default::default()
            };
            let target = FavoriteTarget::Collection(Box::new(item.clone()));
            let key = target.library_key().unwrap();
            player.receive(Event::LibraryIds(HashSet::from([key.clone()])));
            // An Add button rendered before the index arrived may only add.
            player.request_library_change(target.clone(), true);
            assert!(player.confirmation.is_none());
            assert!(player.library_pending.is_empty());

            player.request_library_change(target.clone(), false);
            assert!(matches!(player.confirmation, Some(Confirmation::RemovePlaylist(_))));
            assert!(player.library_pending.is_empty());
            assert!(player.in_library(&target));
            player.confirm_playlist_removal(&Collection { id: "p.other".into(), ..item.clone() });
            assert!(player.library_pending.is_empty());
            player.confirmation = None;
            player.confirm_playlist_removal(&item);
            assert!(player.library_pending.is_empty());

            player.request_library_change(target.clone(), false);
            player.confirm_playlist_removal(&item);
            assert!(player.confirmation.is_none());
            assert!(player.library_pending.contains(&key));
            assert!(!player.in_library(&target));
            player.receive(Event::Library(key, false, Err(ApiError::Network)));
            assert!(player.in_library(&target));
        }
    }

    #[test]
    fn playlist_removal_cannot_turn_into_add_if_the_playlist_is_already_gone() {
        let mut player = signed_in();
        let item = Collection { kind: "playlists".into(), id: "pl.42".into(), ..Default::default() };
        let target = FavoriteTarget::Collection(Box::new(item.clone()));
        player.receive(Event::LibraryIds(HashSet::from([target.library_key().unwrap()])));
        player.request_library_change(target, false);
        assert!(matches!(player.confirmation, Some(Confirmation::RemovePlaylist(_))));
        player.receive(Event::LibraryIds(HashSet::new()));
        player.confirm_playlist_removal(&item);
        assert!(player.library_pending.is_empty());
        assert!(player.confirmation.is_none());
    }

    #[test]
    fn apple_music_library_toggle_is_optimistic_and_rolls_back_when_refused() {
        let mut player = signed_in();
        let track = song("42");
        let target = FavoriteTarget::Song(track.clone());
        player.receive(Event::LibraryIds(HashSet::new()));
        assert!(player.library_control(&target).enabled && !player.library_control(&target).active);

        player.track_action(&track, TrackAction::Library);
        let control = player.library_control(&target);
        assert!(control.active && control.busy && !control.enabled);

        player.receive(Event::Library(song_key("42"), true, Err(ApiError::Unavailable)));
        let control = player.library_control(&target);
        assert!(!control.active && !control.busy && control.enabled);

        player.track_action(&track, TrackAction::Library);
        player.receive(Event::Library(song_key("42"), true, Ok(song_key("42"))));
        player.receive(Event::LibraryIds(HashSet::new()));
        let control = player.library_control(&target);
        assert!(control.active && !control.busy && control.enabled);

        // Clicking again removes from library optimistically and honours grace window.
        player.receive(Event::LibraryIds(HashSet::from([song_key("42")])));
        player.track_action(&track, TrackAction::Library);
        assert!(!player.in_library(&target));
        player.receive(Event::Library(song_key("42"), false, Ok(song_key("42"))));
        player.receive(Event::LibraryIds(HashSet::from([song_key("42")])));
        assert!(!player.in_library(&target));
        assert!(player.library_control(&target).label.starts_with("Добавить"));
    }

    #[test]
    fn restored_position_resumes_at_the_same_second_on_toggle_and_watchdog_restart() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        let mut track = song("42");
        track.duration = 200_000;

        let mut settings = Settings::default();
        settings.queue.current = Some(track.clone());
        let mut before = Player::from_settings(settings.clone(), file.clone(), None);
        before.state = State {
            status: Playback::Playing,
            position: 73_400,
            duration: track.duration,
            ..State::default()
        };
        before.synced = Instant::now();
        before.remember_position();
        before.position_writer.take().unwrap().finish();

        let ready = || Connection::Ready {
            store: Some("us".to_owned()),
            aac: true,
            embedded_auth: true,
            catalog_error: None,
        };

        // Normal reopen restores the position in Idle state without auto-playing.
        let mut normal = Player::from_settings(settings.clone(), file.clone(), None);
        normal.restore_position(false);
        assert_eq!(normal.state.status, Playback::Idle);
        assert_eq!(normal.state.position, 73_400);
        assert!(!normal.resume_on_ready);
        normal.connection = ready();
        normal.toggle();
        assert_eq!(normal.state.status, Playback::Buffering);
        assert_eq!(normal.state.position, 73_400);

        // Watchdog restart auto-resumes when Native Core becomes Ready at the exact same second.
        let mut restarted = Player::from_settings(settings.clone(), file.clone(), None);
        restarted.restore_position(true);
        assert!(restarted.resume_on_ready);
        restarted.receive(Event::Connection(ready()));
        assert_eq!(restarted.state.status, Playback::Buffering);
        assert_eq!(restarted.state.position, 73_400);
        assert!(!restarted.resume_on_ready);

        // A paused track restores its position even after a watchdog restart without auto-playing.
        before.state.status = Playback::Paused;
        before.state.position = 95_000;
        before.flush_position();
        let mut paused_restart = Player::from_settings(settings, file, None);
        paused_restart.restore_position(true);
        assert_eq!(paused_restart.state.position, 95_000);
        assert!(!paused_restart.resume_on_ready);
        paused_restart.receive(Event::Connection(ready()));
        assert_eq!(paused_restart.state.status, Playback::Idle);
        assert_eq!(paused_restart.state.position, 95_000);

        before.state.position = 101_000;
        before.remember_position();
        before.stop();
        before.position_writer.take().unwrap().finish();
        assert!(crate::model::PlaybackPosition::load_for(&before.file, "42", track.duration).is_none());
    }

    #[test]
    fn lyrics_overlay_fetches_lyrics_even_when_panel_is_closed() {
        let mut player = signed_in();
        let track = song("77");
        player.settings.queue.start(track.clone());
        assert!(!player.lyrics_open);
        assert!(!player.wants_lyrics());

        // Launching without panel or overlay does not request lyrics.
        let before = player.lyrics_id;
        player.launch(track.clone());
        assert_eq!(player.lyrics_id, before);

        // Enabling overlay triggers a lyrics fetch even though `lyrics_open` stays false.
        player.set_overlay_enabled(true);
        assert!(player.wants_lyrics());
        assert!(!player.lyrics_open);
        assert_eq!(player.lyrics_id, before + 1);

        // Launching a new track while overlay is enabled also fetches lyrics.
        let prev_id = player.lyrics_id;
        player.launch(song("88"));
        assert_eq!(player.lyrics_id, prev_id + 1);

        // Opening and then closing the lyrics panel keeps loaded lyrics while overlay stays enabled.
        let loaded = Arc::new(Lyrics::new(
            crate::lyrics::LyricsContent::Plain("Test lyric".into()),
            crate::lyrics::Provider::Lrclib,
        ));
        player.receive(Event::Lyrics(player.lyrics_id, Ok(loaded)));
        assert!(matches!(player.lyrics, Some(Ok(_))));
        player.toggle_lyrics();
        assert!(player.lyrics_open);
        player.toggle_lyrics();
        assert!(!player.lyrics_open);
        assert!(matches!(player.lyrics, Some(Ok(_))));

        // Disabling the overlay when panel is closed clears lyrics.
        player.set_overlay_enabled(false);
        assert!(!player.wants_lyrics());
        assert!(player.lyrics.is_none());

        // Resetting position clears saved coords and marks settings dirty.
        player.settings.lyrics_overlay.position = Some([200, 900]);
        player.dirty = None;
        player.reset_overlay_position();
        assert_eq!(player.settings.lyrics_overlay.position, None);
        assert!(player.dirty.is_some());
    }

    #[test]
    fn open_current_album_skips_uploaded_tracks_and_opens_catalog_tracks() {
        let mut player = signed_in();
        let mut uploaded = song("i.vMX3");
        uploaded.album = "Private Album".into();
        assert!(uploaded.playable());
        assert!(!uploaded.in_catalog());
        player.settings.queue.start(uploaded);
        let before = player.request;
        player.open_current_album();
        assert_eq!(player.request, before, "uploaded tracks cannot resolve a catalog album");

        let mut catalog_track = song("1440857781");
        catalog_track.album = "Catalog Album".into();
        player.settings.queue.start(catalog_track);
        player.open_current_album();
        assert_eq!(player.request, before + 1);
    }
}
