use crate::artist_data::{self, ArtistInfo, Lookup, Provider};
use crate::{
    i18n::t,
    catalog::{self, ApiError, Catalog, Page, Storefront, ViewQuery},
    core::{AuthFields, AuthStage, AuthStatus, Core, CoreError, Doctor, Hello, ResolvedPaths},
    discord::{self, Presence},
    lyrics::{self, Lyrics, LyricsError},
    model::{CorePaths, Playback, Quality, State, Track, app_data},
    release, session,
};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    sync::{Arc, mpsc as std_mpsc},
    thread,
    time::Duration,
};
use tokio::{
    sync::{mpsc, watch},
    task::JoinHandle,
    time::Instant,
};
use zeroize::Zeroizing;

#[derive(Clone)]
pub enum Connection {
    Connecting(&'static str),
    SignedOut {
        embedded_auth: bool,
    },
    Ready {
        store: Option<String>,
        aac: bool,
        embedded_auth: bool,
        catalog_error: Option<ApiError>,
    },
    Fault(CoreError),
    ProtectionFailed,
}

#[derive(serde::Deserialize)]
pub struct DownloadedTrack {
    pub bytes: u64,
    #[serde(default)]
    pub evicted: Vec<String>,
}

pub enum Event {
    Connection(Connection),
    Page(u64, Result<Arc<Page>, ApiError>),
    Search(u64, Result<Arc<Page>, ApiError>),
    CollectionTracks(u64, Result<Arc<Page>, ApiError>),
    Wave(u64, crate::model::WaveMode, Result<Vec<Track>, ApiError>),
    /// The next songs of a song-sequence station, answering `Command::StationTracks`.
    StationTracks(u64, String, Result<Vec<Track>, ApiError>),
    ArtistData(u64, Provider, Option<Arc<ArtistInfo>>),
    /// Beautiful Release Date data of a song id; `None` when the lookup timed out.
    ReleaseInfo(String, Option<crate::desktop::release_date::ReleaseInfo>),
    /// Primary artist of a catalog song id from Apple Music; `None` when unknown or timed out.
    MainArtist(String, Option<String>),
    Storefronts(Result<Vec<Storefront>, ApiError>),
    Playback(u64, State),
    Advanced(u64, State),
    Checked(u64, Box<Track>, Result<catalog::Availability,ApiError>),
    Relinked(u64, String, String, Result<Option<String>, ApiError>),
    PlayFailed(u64, &'static str),
    /// A finished favorite change: the requested key, whether it was added, and the
    /// catalog item Apple Music changed.
    Favorite(catalog::FavoriteKey, bool, Result<catalog::FavoriteKey, ApiError>),
    FavoriteIds(std::collections::HashSet<catalog::FavoriteKey>),
    /// A finished "Suggest Less" rating change.
    SuggestLess(catalog::FavoriteKey, bool, Result<catalog::FavoriteKey, ApiError>),
    SuggestLessIds(std::collections::HashSet<catalog::FavoriteKey>),
    /// A finished library change: the requested key, whether it was added, and the catalog item changed.
    Library(catalog::FavoriteKey, bool, Result<catalog::FavoriteKey, ApiError>),
    LibraryIds(std::collections::HashSet<catalog::FavoriteKey>),
    Lyrics(u64, Result<Arc<Lyrics>, LyricsError>),
    CoverTone(String, Option<[u8; 3]>),
    StageMotion(String, Option<String>),
    Notice(&'static str),
    AuthStage(AuthStage),
    AuthFinished(Result<(), &'static str>),
    /// A release newer than this build, answering `Command::CheckUpdate`.
    Update(Result<Option<crate::update::Release>, crate::update::UpdateError>),
    UpdatePrepared(Result<(), crate::update::UpdateError>),
    NormalizationSupported(bool),
    AudioCapabilities {
        device_selection: bool,
        exclusive_mode: bool,
        equalizer: bool,
    },
    AudioDevices(Vec<crate::signal_path::AudioDevice>),
    OfflineAccount(String),
    OfflineCapability(bool),
    OfflineDownloadFinished(u64, Track, Quality, Result<DownloadedTrack, CoreError>),
    OfflineStats {
        revision:u64,
        ids: Vec<String>,
    },
    SongInfoSaved(u64,Result<(catalog::SongInfoEdit, bool), ApiError>),
    CloudUploadFinished(Result<catalog::UploadSummary, crate::cloud_upload::PrepareError>),
    AuthorizedDevices(Result<Vec<catalog::AuthorizedDevice>, ApiError>),
    DeviceDeauthorized(String, bool, Result<(), ApiError>),
    Playlists(u64, Result<Vec<catalog::Collection>, ApiError>),
    PlaylistSaved(u64, Result<Option<Box<catalog::Collection>>, ApiError>),
    PlaylistArtwork(String, Result<(String, bool), ApiError>),
    Pins(Vec<crate::model::MusicPin>),
}

type QuickSearchReply = tokio::sync::mpsc::UnboundedSender<Result<Arc<Page>, ApiError>>;
type ActivityFlushResult = (Vec<catalog::PlayActivityRecord>, Result<(), ApiError>);

pub enum Command {
    Connect(CorePaths, f32, bool),
    RetryCatalog,
    Prewarm(bool),
    Stop(u64),
    Authenticate,
    AuthCredentials {
        username: Zeroizing<String>,
        password: Zeroizing<String>,
    },
    AuthCode(Zeroizing<String>),
    AuthCancel,
    Page(u64, Option<ViewQuery>, bool),
    /// The search window's query; a newer one replaces it, `None` cancels it.
    Search(u64, Option<ViewQuery>),
    // A separate job so a desktop query never cancels the in-app song picker.
    QuickSearch(Option<(ViewQuery, QuickSearchReply)>),
    CollectionTracks(u64, Box<crate::catalog::Collection>),
    Wave(u64, crate::model::WaveMode, Track, Vec<String>, Vec<crate::model::BlockedArtist>),
    StationTracks(u64, Box<crate::radio::Station>),
    ArtistData(u64, Provider, Option<Lookup>),
    /// Original release date, release type and label of a song, answered with `Event::ReleaseInfo`.
    ReleaseInfo(Track),
    /// Primary artist of a catalog song from Apple Music, answered with `Event::MainArtist`.
    MainArtist(Track),
    Storefronts,
    Play {
        generation: u64,
        track: Track,
        next: Option<Box<Track>>,
        preserve: &'static str,
        position: u64,
        quality: Quality,
    },
    Warm(Track, Quality),
    /// Plays an Apple Music radio station through the core's `playRadio`.
    PlayStation {
        generation: u64,
        station: crate::radio::Station,
    },
    Toggle,
    Seek {
        position: u64,
        quality: Quality,
    },
    Volume(f32),
    Normalization(crate::model::Normalization),
    Crossfade(crate::model::CrossfadeMode, u8),
    SetNext(u64, Option<String>, u64, &'static str),
    CheckQueue(u64,Vec<(Track,bool)>),
    Relink(u64, Track),
    Equalizer(Box<crate::audio_eq::EqSettings>),
    RefreshDevices,
    OutputConfig(crate::signal_path::OutputConfig),
    DownloadTrack(u64, Track, Quality, u64),
    DeleteOfflineTrack(String),
    CancelDownload,
    ClearOfflineCache,
    OfflineStats(u64),
    /// Moves the volume to `to` over `over`, once the requested song plays; `Volume` cancels it.
    Fade { to: f32, over: Duration },
    /// Adds (`true`) or removes an item from the Apple Music favorites.
    Favorite(catalog::FavoriteTarget, bool),
    /// Every Apple Music favorite; the argument is the "Favorite Songs" playlist override.
    FavoriteIds(String),
    /// Marks (`true`) or unmarks (`false`) a track, album or playlist as "Suggest Less" (`-1`).
    SuggestLess(catalog::FavoriteTarget, bool),
    /// Loads known "Suggest Less" items for the signed-in account.
    SuggestLessIds,
    /// Reports playback activity to Apple Music (Replay, Recently Played, recommendations).
    PlayActivity(Vec<catalog::PlayActivityRecord>),
    /// Cancel pending reports and forget retries when listening history is disabled.
    DiscardPlayActivity,
    /// Adds (`true`) or removes a song, album or playlist from the Apple Music library.
    Library(catalog::FavoriteTarget, bool),
    /// Every song, album and playlist in the Apple Music library.
    LibraryIds,
    Playlists(u64),
    RecoverablePlaylists(u64),
    RestorePlaylist(u64, Box<catalog::Collection>),
    CreatePlaylist(u64, String, String, Vec<Track>),
    AppendPlaylist(u64, String, Vec<Track>, bool),
    EditPlaylistInfo(u64, String, String, String),
    EditPlaylistTracks(u64, String, Vec<Track>, Vec<usize>),
    UploadPlaylistArtwork(String, Vec<u8>),
    Pins,
    PinAdd(String),
    PinRemove(String),
    EditSongInfo(u64,Box<(catalog::SongInfoEdit,catalog::SongInfoEdit)>, Option<Vec<u8>>),
    UploadLocalFiles(Vec<std::path::PathBuf>),
    AuthorizedDevices,
    DeauthorizeDevice(catalog::AuthorizedDevice),
    Lyrics(u64, Option<Track>, lyrics::SpicyMode),
    MixLyrics(u64, Box<[Track; 2]>, lyrics::SpicyMode, Option<Arc<Lyrics>>),
    /// Dominant colour of an artwork template, answered with `Event::CoverTone`.
    CoverTone(String),
    StageMotion(Option<(String, String)>),
    /// Asks GitHub for a newer release, answered with `Event::Update`.
    CheckUpdate,
    InstallUpdate(crate::update::Release),
}

#[derive(Clone)]
pub struct Events {
    tx: std_mpsc::Sender<Event>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Events {
    pub fn send(&self, event: Event) {
        if self.tx.send(event).is_ok() {
            (self.wake)();
        }
    }
}

pub struct Engine {
    commands: mpsc::UnboundedSender<Command>,
    pub presence: watch::Sender<Option<Presence>>,
    pub events: std_mpsc::Receiver<Event>,
    exit: watch::Sender<bool>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Engine {
    pub fn start(wake: impl Fn() + Send + Sync + 'static) -> std::io::Result<Self> {
        let (commands, inbox) = mpsc::unbounded_channel();
        let (tx, events) = std_mpsc::channel();
        let (exit, mut quit) = watch::channel(false);
        let (presence, activity) = watch::channel(None);
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(3)
            .enable_all()
            .build()?;
        let messages = Events {
            tx,
            wake: Arc::new(wake),
        };
        let worker = thread::Builder::new()
            .name("juniper-engine".into())
            .spawn(move || {
                runtime.block_on(async move {
                    let discord_worker = tokio::spawn(discord::worker(activity, quit.clone()));
                    let mut actor = Actor::new(messages);
                    tokio::select! {
                        biased;
                        _ = quit.changed() => {},
                        _ = actor.run(inbox) => {},
                    }
                    actor.disconnect().await;
                    let _ = tokio::time::timeout(Duration::from_secs(2), discord_worker).await;
                });
                runtime.shutdown_timeout(Duration::from_secs(1));
            })?;
        Ok(Self {
            commands,
            presence,
            events,
            exit,
            worker: Some(worker),
        })
    }

    pub fn send(&self, command: Command) {
        let _ = self.commands.send(command);
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.exit.send(true);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct Active {
    generation: u64,
    id: String,
    quality: Quality,
    /// A radio station: the core may report any song id, and the stream cannot seek.
    radio: bool,
}

struct Resolved {
    generation: u64,
    position: u64,
    quality: Quality,
    result: Result<Track, ApiError>,
    next_id: Option<(String, u64, &'static str)>,
    /// `result` carries a station id for `playRadio` instead of a song.
    station: bool,
}

struct StartedAudio {
    playback: Active,
    result: Result<State, CoreError>,
}

struct Actor {
    prewarm: bool,
    warming: Option<JoinHandle<()>>,
    core: Option<Core>,
    local_search: Option<Arc<catalog::LocalSearch>>,
    catalog: Option<Arc<Catalog>>,
    opening_catalog: Option<JoinHandle<Result<Catalog, ApiError>>>,
    hello: Option<Hello>,
    active: Option<Active>,
    requested: Option<u64>,
    state: State,
    events: Events,
    search_page: Option<JoinHandle<()>>,
    check_queue: Option<JoinHandle<()>>,
    quick_search: Option<JoinHandle<()>>,
    page_jobs: VecDeque<JoinHandle<()>>,
    collection_tracks: Option<JoinHandle<()>>,
    wave: Option<JoinHandle<()>>,
    station: Option<JoinHandle<()>>,
    artist_data: std::collections::HashMap<Provider, JoinHandle<()>>,
    library_prefetch: Option<JoinHandle<()>>,
    resolve: Option<JoinHandle<()>>,
    starting_audio: Option<JoinHandle<StartedAudio>>,
    queued_audio: Option<Resolved>,
    next_start: Instant,
    pause_after_start: bool,
    volume_after_start: Option<f32>,
    /// The volume last given to the core.
    volume: f32,
    fade: Option<Fade>,
    stores: Option<JoinHandle<()>>,
    favorites: Vec<JoinHandle<()>>,
    favorite_index: Option<JoinHandle<()>>,
    suggest_less: Vec<JoinHandle<()>>,
    suggest_less_index: Option<JoinHandle<()>>,
    play_activity_queue: catalog::PlayActivityQueue,
    play_activity_flush: Option<JoinHandle<ActivityFlushResult>>,
    edit_lock: Arc<tokio::sync::Mutex<()>>,
    library_adds: Vec<JoinHandle<()>>,
    library_index: Option<JoinHandle<()>>,
    lyrics: Option<JoinHandle<()>>,
    mix_lyrics: Option<JoinHandle<()>>,
    lyric_requests: VecDeque<(String, String, lyrics::SpicyMode, Instant, lyrics::Request)>,
    stage_motion: Option<JoinHandle<()>>,
    cover_tone: Option<JoinHandle<()>>,
    auth: Option<JoinHandle<()>>,
    auth_stage: AuthStage,
    auth_cancelled: bool,
}

/// Steps between volume changes of a fade.
const FADE_STEP: Duration = Duration::from_millis(40);

/// A volume ramp of a crossfade: the end of a song fades out, the next one fades in.
struct Fade {
    from: f32,
    to: f32,
    over: Duration,
    /// Set by the first step that finds the song playing.
    started: Option<Instant>,
}

impl Fade {
    /// The volume `progress` (0..=1) of the way through, on an S-curve that softens both ends.
    fn at(&self, progress: f32) -> f32 {
        let progress = progress.clamp(0.0, 1.0);
        let eased = progress * progress * (3.0 - 2.0 * progress);
        self.from + (self.to - self.from) * eased
    }
}

impl Actor {
    fn new(events: Events) -> Self {
        Self {
            prewarm: true,
            warming: None,
            core: None,
            local_search: None,
            catalog: None,
            opening_catalog: None,
            hello: None,
            active: None,
            requested: None,
            state: State::default(),
            events,
            search_page: None,
            check_queue: None,
            quick_search: None,
            page_jobs: VecDeque::new(),
            collection_tracks: None,
            wave: None,
            station: None,
            artist_data: Default::default(),
            library_prefetch: None,
            resolve: None,
            starting_audio: None,
            queued_audio: None,
            next_start: Instant::now(),
            pause_after_start: false,
            volume_after_start: None,
            volume: 100.0,
            fade: None,
            stores: None,
            favorites: Vec::new(),
            favorite_index: None,
            suggest_less: Vec::new(),
            suggest_less_index: None,
            play_activity_queue: catalog::PlayActivityQueue::default(),
            play_activity_flush: None,
            edit_lock: Default::default(),
            library_adds: Vec::new(),
            library_index: None,
            lyrics: None,
            mix_lyrics: None,
            lyric_requests: VecDeque::new(),
            stage_motion: None,
            cover_tone: None,
            auth: None,
            auth_stage: AuthStage::Idle,
            auth_cancelled: false,
        }
    }

    async fn run(&mut self, mut inbox: mpsc::UnboundedReceiver<Command>) {
        let (resolved, mut ready) = mpsc::unbounded_channel();
        let (auth_result, mut auth_ready) = mpsc::unbounded_channel();
        let mut last_poll = Instant::now();
        let mut fade_tick = tokio::time::interval(FADE_STEP);
        fade_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            let busy = self.auth.is_some() || matches!(self.state.status, Playback::Playing | Playback::Buffering);
            let interval = Duration::from_millis(if busy { 200 } else { 1000 });
            tokio::select! {
                command = inbox.recv() => {
                    let Some(command) = command else { break };
                    self.command(command, &resolved, &auth_result).await;
                }
                Some(result) = auth_ready.recv() => self.finish_auth(result).await,
                Some(result) = async { Some(self.opening_catalog.as_mut()?.await) } => {
                    self.opening_catalog = None;
                    self.catalog_opened(result.unwrap_or(Err(ApiError::Unavailable)));
                }
                Some(flushed) = async { Some(self.play_activity_flush.as_mut()?.await) } => {
                    self.play_activity_flush = None;
                    if let Ok((batch, result)) = flushed {
                        if matches!(result, Err(ApiError::Network | ApiError::Unavailable | ApiError::RateLimited)) {
                            self.play_activity_queue.requeue_front(batch);
                        } else if result.is_ok() && !self.play_activity_queue.is_empty() {
                            self.flush_play_activity();
                        }
                    }
                }
                Some(play) = ready.recv() => self.queue_play(play),
                _ = tokio::time::sleep_until(self.next_start),
                    if self.queued_audio.is_some() && self.starting_audio.is_none() => {
                    if let Some(play) = self.queued_audio.take() {
                        self.start_play(play);
                    }
                }
                Some(started) = async { Some(self.starting_audio.as_mut()?.await) } => {
                    self.starting_audio = None;
                    match started {
                        Ok(started) => self.finish_start_play(started).await,
                        Err(_) => {
                            if let Some(generation) = self.requested {
                                self.failed(generation, CoreError::Unavailable.message());
                            }
                            self.queued_audio = None;
                        }
                    }
                },
                _ = fade_tick.tick(), if self.fade.is_some() => self.step_fade().await,
                _ = tokio::time::sleep_until(last_poll + interval), if self.core.is_some() => {
                    if self.auth.is_some() { self.poll_auth().await; }
                    self.poll().await;
                    last_poll = Instant::now();
                }
            }
        }
    }

    async fn command(
        &mut self,
        command: Command,
        resolved: &mpsc::UnboundedSender<Resolved>,
        auth_result: &mpsc::UnboundedSender<Result<(), CoreError>>,
    ) {
        // Every command is listed, so a new one has to be given a domain.
        match command {
            Command::Connect(..)
            | Command::RetryCatalog
            | Command::Authenticate
            | Command::AuthCredentials { .. }
            | Command::AuthCode(_)
            | Command::AuthCancel => self.auth_command(command, auth_result).await,
            Command::Play { .. }
            | Command::PlayStation { .. }
            | Command::Prewarm(_)
            | Command::Warm(..)
            | Command::Stop(_)
            | Command::Toggle
            | Command::Seek { .. }
            | Command::Volume(_)
            | Command::Normalization(_)
            | Command::SetNext(..)
            | Command::CheckQueue(..)
            | Command::Relink(..)
            | Command::Crossfade(..)
            | Command::Equalizer(_)
            | Command::RefreshDevices
            | Command::OutputConfig(_)
            | Command::DownloadTrack(..)
            | Command::DeleteOfflineTrack(_)
            | Command::CancelDownload
            | Command::ClearOfflineCache
            | Command::OfflineStats(_)
            | Command::Fade { .. } => self.playback_command(command, resolved).await,
            Command::Lyrics(..)
            | Command::MixLyrics(..)
            | Command::StageMotion(_)
            | Command::CoverTone(_) => self.lyrics_command(command),
            Command::Page(..)
            | Command::Search(..)
            | Command::QuickSearch(..)
            | Command::CollectionTracks(..)
            | Command::CheckUpdate
            | Command::InstallUpdate(_)
            | Command::Playlists(_)
            | Command::RecoverablePlaylists(_)
            | Command::RestorePlaylist(..)
            | Command::CreatePlaylist(..)
            | Command::AppendPlaylist(..)
            | Command::EditPlaylistInfo(..)
            | Command::EditPlaylistTracks(..)
            | Command::UploadPlaylistArtwork(..)
            | Command::Pins
            | Command::PinAdd(_)
            | Command::PinRemove(_)
            | Command::EditSongInfo(..)
            | Command::UploadLocalFiles(_)
            | Command::AuthorizedDevices
            | Command::DeauthorizeDevice(_)
            | Command::Storefronts
            | Command::Wave(..)
            | Command::StationTracks(..)
            | Command::ArtistData(..)
            | Command::ReleaseInfo(_)
            | Command::MainArtist(_)
            | Command::FavoriteIds(_)
            | Command::Favorite(..)
            | Command::SuggestLessIds
            | Command::SuggestLess(..)
            | Command::PlayActivity(_)
            | Command::DiscardPlayActivity
            | Command::LibraryIds
            | Command::Library(..) => self.catalog_command(command),
        }
    }

    /// Connecting to Native Core and signing in.
    async fn auth_command(&mut self, command: Command, auth_result: &mpsc::UnboundedSender<Result<(), CoreError>>) {
        match command {
            Command::RetryCatalog => {
                if self.catalog.is_none() && self.auth.is_none() && self.opening_catalog.is_none() {
                    self.open_catalog().await;
                }
            }
            Command::Connect(paths, volume, prewarm) => {
                self.prewarm = prewarm;
                self.report(Connection::Connecting(t("Проверяем Native Core…")));
                self.disconnect().await;
                self.volume = volume;
                self.fade = None;
                if let Err(fault) = self.connect(paths, volume).await {
                    self.disconnect().await;
                    self.report(fault);
                }
            }
            Command::Authenticate => {
                // A failed batch must never be retried with another account's credentials.
                self.discard_play_activity();
                self.authenticate(auth_result);
            }
            Command::AuthCredentials { username, password } => {
                self.submit_auth(AuthFields::Credentials {
                    username: &username,
                    password: &password,
                })
                .await;
            }
            Command::AuthCode(code) => self.submit_auth(AuthFields::Code { code: &code }).await,
            Command::AuthCancel => {
                if self.auth.is_some() {
                    self.auth_cancelled = true;
                    let _ = self.notify_control("authCancel", None).await;
                }
            }
            _ => unreachable!("only sign-in commands come here"),
        }
    }
    /// Playback: songs, stations, the SDK warm-up, transport and volume.
    async fn playback_command(&mut self, command: Command, resolved: &mpsc::UnboundedSender<Resolved>) {
        match command {
            Command::Play {
                generation,
                track,
                next,
                preserve,
                position,
                quality,
            } => {
                self.begin_play(generation);
                if !self.supports(quality) {
                    self.reject_play(generation, CoreError::Unsupported.message()).await;
                } else if !track.store.is_empty() && self.catalog.is_none() {
                    self.reject_play(generation, t("Регион аккаунта недоступен. Подключите каталог и попробуйте снова.")).await;
                } else if track.playable() {
                    let catalog = self.catalog.clone();
                    let next_id = next
                        .filter(|next| {
                            next.playable()
                                && (!next.same_song(&track) || self.hello.as_ref().is_some_and(|h| h.queue_entries))
                                && catalog.as_ref().is_some_and(|cat| {
                                    next.store.is_empty() || next.store == cat.store
                                })
                        })
                        .map(|next| (next.id, next.entry, preserve));
                    if let Some(catalog) =
                        catalog.filter(|c| !track.store.is_empty() && track.store != c.store)
                    {
                        if self.starting_audio.is_none()
                            && let Err(failure) = self.control::<Value>("stop", None).await
                        {
                            self.failed(generation, failure.message());
                            return;
                        }
                        let sender = resolved.clone();
                        self.resolve = Some(tokio::spawn(async move {
                            let result = catalog.resolve(track).await;
                            let _ = sender.send(Resolved {
                                generation,
                                position,
                                quality,
                                result,
                                next_id,
                                station: false,
                            });
                        }));
                    } else {
                        self.queue_play(Resolved {
                            generation,
                            position,
                            quality,
                            result: Ok(track),
                            next_id,
                            station: false,
                        });
                    }
                } else {
                    self.reject_play(generation, ApiError::Region.message()).await;
                }
            }
            Command::PlayStation {
                generation,
                station,
            } => {
                self.begin_play(generation);
                match radio_request(self.hello.as_ref(), &station) {
                    Ok(_) => self.queue_play(Resolved {
                        generation,
                        position: 0,
                        quality: Quality::Aac,
                        result: Ok(Track {
                            id: station.id,
                            store: station.store,
                            ..Track::default()
                        }),
                        next_id: None,
                        station: true,
                    }),
                    Err(message) => self.reject_play(generation, message).await,
                }
            }
            Command::Prewarm(enabled) => {
                self.prewarm = enabled;
                if enabled {
                    self.warm(None);
                }
            }
            Command::Warm(track, quality) => {
                if self.supports(quality)
                    && track.in_catalog()
                    && self.starting_audio.is_none()
                    && matches!(self.state.status, Playback::Idle | Playback::Ended)
                    && self.catalog.as_ref().is_some_and(|catalog| {
                        track.store.is_empty() || track.store == catalog.store
                    })
                {
                    self.warm(Some(
                        json!({ "trackId": track.id, "quality": quality.wire() }),
                    ));
                }
            }
            Command::Stop(generation) => {
                let had_pending = self.starting_audio.is_some() && self.requested == Some(generation);
                abort(&mut self.resolve);
                self.queued_audio = None;
                self.pause_after_start = false;
                if had_pending || self.notify_control("stop", None).await {
                    self.active = None;
                    self.requested = None;
                    self.state = State::default();
                    self.events
                        .send(Event::Playback(generation, State::default()));
                }
            }
            Command::Toggle => {
                if self.active.is_none() && self.requested.is_some() {
                    self.pause_after_start = !self.pause_after_start;
                    return;
                }
                let method = match self.state.status {
                    Playback::Playing | Playback::Buffering => "pause",
                    Playback::Paused => "resume",
                    _ => return,
                };
                if self.notify_control(method, None).await {
                    self.poll().await;
                }
            }
            Command::Seek { position, quality } => {
                if self.active.as_ref().is_some_and(|active| active.radio) {
                    return;
                }
                if !self.supports(quality) {
                    self.events
                        .send(Event::Notice(CoreError::Unsupported.message()));
                    return;
                }
                let result = self
                    .control::<State>(
                        "seek",
                        Some(json!({
                            "position": position, "quality": quality.wire(),
                        })),
                    )
                    .await;
                match result {
                    Ok(state) => {
                        if let Some(active) = &mut self.active {
                            active.quality = quality;
                        }
                        self.publish(state);
                    }
                    Err(error) => self.events.send(Event::Notice(error.message())),
                }
            }
            Command::Normalization(mode) => {
                if self.hello.as_ref().is_some_and(|hello| hello.normalization)
                    && let Some(core) = &self.core
                    && let Err(error) = core.rpc.call::<bool>("normalization", Some(json!({"mode": mode.wire()}))).await
                {
                    self.handle_control_error(error).await;
                }
            }
            Command::CheckQueue(id, tracks) => {
                abort(&mut self.check_queue);
                if let Some(catalog)=self.catalog.clone() && !tracks.is_empty(){
                    let events=self.events.clone();
                    self.check_queue=Some(tokio::spawn(async move {
                        for (track,known) in tracks {
                            let result=tokio::time::timeout(Duration::from_secs(30),catalog.availability(&track,known)).await.unwrap_or(Err(ApiError::Network));
                            let stop=result.is_err();
                            events.send(Event::Checked(id,Box::new(track),result));
                            if stop {break;}
                            tokio::time::sleep(Duration::from_millis(250)).await;
                        }
                    }));
                }
            }
            Command::Relink(generation, track) => {
                let catalog = self.catalog.clone();
                let events = self.events.clone();
                tokio::spawn(async move {
                    let result = if let Some(catalog) = catalog {
                        tokio::time::timeout(Duration::from_secs(10), catalog.relink(&track))
                            .await.unwrap_or(Err(ApiError::Network))
                    } else {
                        Err(ApiError::NoSession)
                    };
                    events.send(Event::Relinked(generation, track.store, track.id, result));
                });
            }
            Command::SetNext(generation, next, entry, preserve) => {
                if self.hello.as_ref().is_some_and(|h| h.two_deck)
                    && let Some(active) = &self.active
                    && active.generation == generation && !active.radio
                {
                    let mut params = json!({"trackId":active.id, "nextTrackId":next.unwrap_or_default()});
                    if self.hello.as_ref().is_some_and(|h| h.queue_entries) {
                        params["entry"] = json!(self.state.entry);
                        params["nextEntry"] = json!(entry);
                        params["preserve"] = json!(preserve);
                    }
                    self.notify_control("setNext", Some(params)).await;
                }
            }
            Command::Crossfade(mode, seconds) => {
                if self.hello.as_ref().is_some_and(|hello| hello.auto_crossfade)
                    && let Some(core) = &self.core
                    && let Err(error) = core
                        .rpc
                        .call::<Value>(
                            "crossfade",
                            Some(json!({"mode": mode.wire(), "seconds": seconds})),
                        )
                        .await
                {
                    self.handle_control_error(error).await;
                }
            }
            Command::Equalizer(eq) => {
                if self.hello.as_ref().is_some_and(|hello| hello.equalizer)
                    && let Some(core) = &self.core
                {
                    match core.rpc.call::<bool>("equalizer", Some(eq.to_wire_json())).await {
                        Ok(_) => {
                            if self.active.is_some() {
                                self.poll().await;
                            }
                        }
                        Err(error) => self.handle_control_error(error).await,
                    }
                }
            }
            Command::RefreshDevices => {
                self.refresh_devices().await;
            }
            Command::OutputConfig(cfg) => {
                let cfg = cfg.normalized();
                if self.hello.as_ref().is_some_and(|hello| hello.device_selection || hello.exclusive_mode)
                    && let Some(core) = &self.core
                {
                    match core
                        .rpc
                        .call::<Value>(
                            "outputConfig",
                            Some(json!({
                                "deviceId": cfg.device_id,
                                "exclusive": cfg.exclusive,
                            })),
                        )
                        .await
                    {
                        Ok(_) => {
                            if self.active.is_some() {
                                self.poll().await;
                            }
                        }
                        Err(error) => self.handle_control_error(error).await,
                    }
                }
            }
            Command::Volume(percent) => {
                self.fade = None;
                self.set_volume(percent).await;
            }
            Command::Fade { to, over } => {
                self.fade = Some(Fade { from: self.volume, to, over, started: None });
            }
            Command::DownloadTrack(request, track, quality, max_bytes) => {
                if !self.hello.as_ref().is_some_and(|h| h.offline_cache) {
                    self.events.send(Event::OfflineDownloadFinished(
                        request, track, quality, Err(CoreError::Incompatible),
                    ));
                    return;
                }
                let Some(rpc) = self.core.as_ref().map(|c| c.rpc.clone()) else {
                    self.events.send(Event::OfflineDownloadFinished(
                        request, track, quality, Err(CoreError::Pipe),
                    ));
                    return;
                };
                let events = self.events.clone();
                let track_id = track.id.clone();
                let q = quality.wire().to_owned();
                tokio::spawn(async move {
                    // This reply follows the full file write. Allow the core's
                    // five-minute job limit plus cleanup without delaying playback.
                    let res = rpc
                        .call_within::<DownloadedTrack>(
                            "downloadTrack",
                            Some(json!({
                                "trackId": track_id,
                                "quality": q,
                                "maxBytes": max_bytes,
                            })),
                            Duration::from_secs(315),
                        )
                        .await;
                    if let Err(err) = &res {
                        crate::journal::warn("offline", format!("download failed: {err:?}"));
                    }
                    events.send(Event::OfflineDownloadFinished(request, track, quality, res));
                });
            }
            Command::DeleteOfflineTrack(track_id) => {
                if self.hello.as_ref().is_some_and(|h| h.offline_cache) {
                    let _ = self
                        .control::<Value>("deleteOfflineTrack", Some(json!({"trackId": track_id})))
                        .await;
                }
            }
            Command::CancelDownload => {
                if self.hello.as_ref().is_some_and(|h|h.offline_cache) {
                    let _=self.control::<Value>("cancelDownload",None).await;
                }
            }
            Command::ClearOfflineCache => {
                if self.hello.as_ref().is_some_and(|h| h.offline_cache) {
                    let _ = self.control::<Value>("clearOfflineCache", None).await;
                }
            }
            Command::OfflineStats(revision) => {
                if !self.hello.as_ref().is_some_and(|h| h.offline_cache) {
                    return;
                }
                #[derive(serde::Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct StatsEntry {
                    track_id: String,
                }
                #[derive(serde::Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct StatsResp {
                    #[serde(default)]
                    entries: Vec<StatsEntry>,
                }
                if let Ok(stats) = self.control::<StatsResp>("offlineStats", None).await {
                    let ids = stats.entries.into_iter().map(|e| e.track_id).collect();
                    self.events.send(Event::OfflineStats { ids,revision });
                }
            }
            _ => unreachable!("only playback commands come here"),
        }
    }
    fn lyric_request(&mut self, track: &Track, mode: lyrics::SpicyMode) -> lyrics::Request {
        self.lyric_requests.retain(|r| r.3.elapsed() < Duration::from_secs(60));
        if let Some(r) = self.lyric_requests.iter().find(|r| r.0 == track.store && r.1 == track.id && r.2 == mode) {
            return r.4.clone();
        }
        let request = lyrics::Request::default();
        if self.lyric_requests.len() >= 4 { self.lyric_requests.pop_front(); }
        self.lyric_requests.push_back((track.store.clone(), track.id.clone(), mode, Instant::now(), request.clone()));
        request
    }

    /// Lyrics and the artwork colour that tints them.
    fn lyrics_command(&mut self, command: Command) {
        match command {
            Command::MixLyrics(attempt, tracks, mode, cached) => {
                if !self.hello.as_ref().is_some_and(|h| h.vocal_timings) { return; }
                let Some(rpc) = self.core.as_ref().map(|core| core.rpc.clone()) else { return };
                abort(&mut self.mix_lyrics);
                let catalog = self.catalog.clone();
                let [a, b] = *tracks;
                let first = self.lyric_request(&a, mode);
                let second = self.lyric_request(&b, mode);
                self.mix_lyrics = Some(tokio::spawn(async move {
                    let send = |side: u8, track: Track, request: lyrics::Request, ready: Option<Arc<Lyrics>>| {
                        let rpc = rpc.clone();
                        let catalog = catalog.clone();
                        async move {
                            let lyrics = match ready {
                                Some(l) => Some(l),
                                None => request.timed(&track, catalog.as_deref(), mode).await,
                            };
                            if let Some(l) = lyrics {
                                let timing = lyrics::Timing::from_lyrics(&l, track.duration);
                                let _ = rpc.call::<bool>("vocalTiming", Some(json!({
                                    "attempt":attempt,"side":side,"timing":timing
                                }))).await;
                            }
                        }
                    };
                    tokio::join!(send(0, a, first, cached), send(1, b, second, None));
                }));
            }
            Command::Lyrics(id, track, mode) => {
                abort(&mut self.lyrics);
                if let Some(track) = track {
                    let events = self.events.clone();
                    let catalog = self.catalog.clone();
                    let request = self.lyric_request(&track, mode);
                    self.lyrics = Some(tokio::spawn(async move {
                        let result = request.display(&track, catalog.as_deref(), mode).await;
                        events.send(Event::Lyrics(id, result));
                    }));
                }
            }
            Command::StageMotion(request) => {
                abort(&mut self.stage_motion);
                if let (Some((key, id)), Some(catalog)) = (request, self.catalog.clone()) {
                    let events = self.events.clone();
                    self.stage_motion = Some(tokio::spawn(async move {
                        if let Ok(Ok(url)) = tokio::time::timeout(
                            Duration::from_secs(8), catalog.stage_motion(&id),
                        ).await {
                            events.send(Event::StageMotion(key, url));
                        }
                    }));
                }
            }
            Command::CoverTone(template) => {
                abort(&mut self.cover_tone);
                let events = self.events.clone();
                self.cover_tone = Some(tokio::spawn(async move {
                    let key = crate::art::Key {
                        template,
                        pixels: 128,
                        blur: false,
                    };
                    let tone = match catalog::http_client() {
                        Ok(client) => match crate::art::browser_bytes(&client, &key).await {
                            Some(bytes) => {
                                tokio::task::spawn_blocking(move || crate::art::cover_tone(&bytes))
                                    .await
                                    .ok()
                                    .flatten()
                            }
                            None => None,
                        },
                        Err(_) => None,
                    };
                    events.send(Event::CoverTone(key.template, tone));
                }));
            }
            _ => unreachable!("only lyrics commands come here"),
        }
    }
    /// Apple Music catalogue pages, search, stations, favourites and outside data.
    fn catalog_command(&mut self, command: Command) {
        match command {
            Command::Page(id, query, force) => {
                let Some(query) = query else { return };
                let Some(catalog) = self.catalog.clone() else {
                    if let Some(local)=self.local_search.clone() && query==ViewQuery::LibrarySongs {
                        let events=self.events.clone();
                        self.page_jobs.push_back(tokio::spawn(async move{
                            events.send(Event::Page(id,local.songs().await.ok_or(ApiError::NoSession)));
                        }));
                    }else{self.events.send(Event::Page(id,Err(ApiError::NoSession)));}
                    return;
                };
                let events = self.events.clone();
                let search = matches!(query, ViewQuery::Search(..));
                let job = tokio::spawn(async move {
                    if query == ViewQuery::LibraryPlaylists {
                        let result = catalog.playlist_listing(force, |page| {
                            events.send(Event::Page(id, Ok(page)));
                        }).await;
                        events.send(Event::Page(id, result));
                        return;
                    }
                    if let Some(cached) = catalog.cached_page(&query).await {
                        events.send(Event::Page(id, Ok(cached)));
                    }
                    if search {
                        tokio::time::sleep(Duration::from_millis(275)).await;
                    }
                    let result = catalog.page(query.clone()).await;
                    events.send(Event::Page(id, result.clone()));
                    if query == ViewQuery::ForYou
                        && let Ok(base) = &result
                        && let Some(updated) = catalog.home_with_releases(base).await
                    {
                        events.send(Event::Page(id, Ok(updated)));
                    }
                    if let Ok(page) = result
                        && let Some(updated) = catalog.fill_library_artwork(query, &page).await
                    {
                        events.send(Event::Page(id, Ok(updated)));
                    }
                });
                if search {
                    self.search_page = Some(job);
                } else {
                    self.page_jobs.retain(|job| !job.is_finished());
                    if self.page_jobs.len() >= 3
                        && let Some(oldest) = self.page_jobs.pop_front()
                    {
                        oldest.abort();
                    }
                    self.page_jobs.push_back(job);
                }
            }
            Command::QuickSearch(request) => {
                abort(&mut self.quick_search);
                let Some((query, reply)) = request else { return };
                let catalog=self.catalog.clone();
                let local=self.local_search.clone();
                self.quick_search=Some(tokio::spawn(async move{
                    let start=tokio::time::Instant::now();
                    let mut answered=false;
                    if let Some(local)=local && let Some(page)=local.lookup(&query,catalog.as_deref()).await {
                        if reply.send(Ok(page)).is_err(){return;}
                        answered=true;
                    }
                    if let Some(catalog)=catalog{
                        tokio::time::sleep_until(start+Duration::from_millis(180)).await;
                        let result=catalog.page(query).await;
                        if result.is_ok() || !answered {let _=reply.send(result);}
                    }else if !answered{let _=reply.send(Err(ApiError::NoSession));}
                }));
            }
            Command::Search(id, query) => {
                abort(&mut self.search_page);
                let Some(query) = query else { return };
                let catalog=self.catalog.clone();
                let local=self.local_search.clone();
                let events=self.events.clone();
                self.search_page=Some(tokio::spawn(async move{
                    let start=tokio::time::Instant::now();
                    let mut answered=false;
                    if let Some(local)=local && let Some(page)=local.lookup(&query,catalog.as_deref()).await {
                        events.send(Event::Search(id,Ok(page)));
                        answered=true;
                    }
                    let Some(catalog)=catalog else{
                        if !answered{events.send(Event::Search(id,Err(ApiError::NoSession)));}
                        return;
                    };
                    if !answered && let Some(cached)=catalog.cached_page(&query).await{
                        events.send(Event::Search(id,Ok(cached)));
                    }
                    tokio::time::sleep_until(start+Duration::from_millis(225)).await;
                    events.send(Event::Search(id, catalog.page(query).await));
                }));
            }
            Command::CollectionTracks(id, collection) => {
                abort(&mut self.collection_tracks);
                let Some(catalog) = self.catalog.clone() else {
                    self.events
                        .send(Event::CollectionTracks(id, Err(ApiError::NoSession)));
                    return;
                };
                let events = self.events.clone();
                self.collection_tracks = Some(tokio::spawn(async move {
                    let query = ViewQuery::Collection(collection);
                    let result = match catalog.cached_page(&query).await {
                        Some(page) => Ok(page),
                        None => catalog.page(query).await,
                    };
                    events.send(Event::CollectionTracks(id, result));
                }));
            }
            Command::CheckUpdate => {
                let events = self.events.clone();
                tokio::spawn(async move { events.send(Event::Update(crate::update::check().await)) });
            }
            Command::InstallUpdate(release) => {
                let events = self.events.clone();
                tokio::spawn(async move { events.send(Event::UpdatePrepared(crate::update::install(release).await)) });
            }
            Command::Playlists(id) | Command::RecoverablePlaylists(id) => {
                self.library_adds.retain(|task| !task.is_finished());
                let catalog = self.catalog.clone();
                let events = self.events.clone();
                self.library_adds.push(tokio::spawn(async move {
                    let result = match catalog {
                        Some(catalog) if matches!(command, Command::RecoverablePlaylists(_)) => catalog.recoverable_playlists().await,
                        Some(catalog) => catalog.editable_playlists(|items| {
                            events.send(Event::Playlists(id, Ok(items)));
                        }).await,
                        None => Err(ApiError::NoSession),
                    };
                    events.send(Event::Playlists(id, result));
                }));
            }
            Command::UploadPlaylistArtwork(playlist_id, bytes) => {
                self.library_adds.retain(|task| !task.is_finished());
                let catalog = self.catalog.clone();
                let events = self.events.clone();
                self.library_adds.push(tokio::spawn(async move {
                    let result = match catalog {
                        Some(catalog) => catalog.upload_playlist_artwork(&playlist_id, bytes).await,
                        None => Err(ApiError::NoSession),
                    };
                    events.send(Event::PlaylistArtwork(playlist_id, result));
                }));
            }
            Command::Pins => {
                let catalog = self.catalog.clone();
                let events = self.events.clone();
                self.library_adds.retain(|task| !task.is_finished());
                self.library_adds.push(tokio::spawn(async move {
                    if let Some(catalog) = catalog
                        && let Ok(pins) = catalog.fetch_pins().await
                    {
                        events.send(Event::Pins(pins));
                    }
                }));
            }
            Command::PinAdd(id) => {
                let catalog = self.catalog.clone();
                self.library_adds.retain(|task| !task.is_finished());
                self.library_adds.push(tokio::spawn(async move {
                    if let Some(catalog) = catalog
                        && let Err(error) = catalog.add_pin(&id).await
                    {
                        crate::journal::info("pins", format!("remote pin add failed for {id}: {error:?}"));
                    }
                }));
            }
            Command::PinRemove(id) => {
                let catalog = self.catalog.clone();
                self.library_adds.retain(|task| !task.is_finished());
                self.library_adds.push(tokio::spawn(async move {
                    if let Some(catalog) = catalog
                        && let Err(error) = catalog.remove_pin(&id).await
                    {
                        crate::journal::info("pins", format!("remote pin remove failed for {id}: {error:?}"));
                    }
                }));
            }
            Command::EditSongInfo(id,edit, artwork_bytes) => {
                let lock=self.edit_lock.clone();
                let catalog = self.catalog.clone();
                let events = self.events.clone();
                self.library_adds.retain(|task| !task.is_finished());
                self.library_adds.push(tokio::spawn(async move {
                    let _write=lock.lock().await;
                    let result = match catalog {
                        Some(catalog) => catalog.edit_song_info(edit.0,edit.1, artwork_bytes).await,
                        None => Err(ApiError::NoSession),
                    };
                    events.send(Event::SongInfoSaved(id,result));
                }));
            }
            Command::UploadLocalFiles(paths) => {
                let catalog = self.catalog.clone();
                let events = self.events.clone();
                self.library_adds.retain(|task| !task.is_finished());
                self.library_adds.push(tokio::spawn(async move {
                    let result = match catalog {
                        Some(catalog) => catalog.upload_local_files(paths).await,
                        None => Err(crate::cloud_upload::PrepareError::Io("no session".into())),
                    };
                    events.send(Event::CloudUploadFinished(result));
                }));
            }
            Command::AuthorizedDevices => {
                let catalog = self.catalog.clone();
                let events = self.events.clone();
                self.library_adds.retain(|task| !task.is_finished());
                self.library_adds.push(tokio::spawn(async move {
                    let result = match catalog {
                        Some(catalog) => catalog.fetch_authorized_devices().await,
                        None => Err(ApiError::NoSession),
                    };
                    events.send(Event::AuthorizedDevices(result));
                }));
            }
            Command::DeauthorizeDevice(device) => {
                let catalog = self.catalog.clone();
                let rpc = self.core.as_ref().map(|c| c.rpc.clone());
                let supports_native_deauth = self
                    .hello
                    .as_ref()
                    .is_some_and(|h| h.device_management);
                let events = self.events.clone();
                self.library_adds.retain(|task| !task.is_finished());
                self.library_adds.push(tokio::spawn(async move {
                    let id = device.id.clone();
                    let is_current = device.is_current;
                    let mut result = match catalog {
                        Some(catalog) => catalog.deauthorize_device(&device).await,
                        None => Err(ApiError::NoSession),
                    };
                    if result.is_ok() && is_current && let Some(rpc) = rpc {
                        let method = if supports_native_deauth {
                            "deauthorizeDevice"
                        } else {
                            "logout"
                        };
                        let params = supports_native_deauth
                            .then(|| json!({"deviceId": id, "current": true}));
                        if rpc.call::<Value>(method, params).await.is_err() {
                            result = Err(ApiError::Unavailable);
                        }
                    }
                    events.send(Event::DeviceDeauthorized(id, is_current, result));
                }));
            }
            Command::CreatePlaylist(id, ..) | Command::AppendPlaylist(id, ..)
            | Command::RestorePlaylist(id, ..)
            | Command::EditPlaylistInfo(id, ..) | Command::EditPlaylistTracks(id, ..) => {
                self.library_adds.retain(|task| !task.is_finished());
                let catalog = self.catalog.clone();
                let events = self.events.clone();
                self.library_adds.push(tokio::spawn(async move {
                    let result = match (catalog, command) {
                        (Some(catalog), Command::RestorePlaylist(_, item)) => {
                            catalog.restore_playlist(*item).await.map(|item| Some(Box::new(item)))
                        }
                        (Some(catalog), Command::CreatePlaylist(_, name, description, tracks)) => {
                            catalog.create_playlist(&name, &description, tracks).await.map(|item| Some(Box::new(item)))
                        }
                        (Some(catalog), Command::AppendPlaylist(_, playlist, tracks, duplicates)) => {
                            catalog.append_playlist(&playlist, tracks, duplicates).await.map(|_| None)
                        }
                        (Some(catalog), Command::EditPlaylistInfo(_, playlist, name, description)) => {
                            catalog.update_playlist_info(&playlist, &name, &description).await.map(|_| None)
                        }
                        (Some(catalog), Command::EditPlaylistTracks(_, playlist, original, order)) => {
                            catalog.update_playlist_tracks(&playlist, original, order).await.map(|_| None)
                        }
                        _ => Err(ApiError::NoSession),
                    };
                    events.send(Event::PlaylistSaved(id, result));
                }));
            }
            Command::Storefronts => {
                abort(&mut self.stores);
                if let Some(catalog) = self.catalog.clone() {
                    let events = self.events.clone();
                    self.stores = Some(tokio::spawn(async move {
                        events.send(Event::Storefronts(catalog.storefronts().await));
                    }));
                }
            }
            Command::Wave(id, mode, seed, recent, blocked) => {
                abort(&mut self.wave);
                let catalog = self.catalog.clone();
                let events = self.events.clone();
                self.wave = Some(tokio::spawn(async move {
                    let result = match catalog {
                        Some(catalog) => wave_with_deadline(
                            Duration::from_secs(12),
                            catalog.wave_tracks(mode, &seed, &recent, &blocked),
                        ).await,
                        None => Err(ApiError::NoSession),
                    };
                    events.send(Event::Wave(id, mode, result));
                }));
            }
            Command::StationTracks(id, station) => {
                abort(&mut self.station);
                let catalog = self.catalog.clone();
                let events = self.events.clone();
                self.station = Some(tokio::spawn(async move {
                    let result = match catalog {
                        Some(catalog) => catalog.station_tracks(&station).await,
                        None => Err(ApiError::NoSession),
                    };
                    events.send(Event::StationTracks(id, station.id, result));
                }));
            }
            Command::ArtistData(id, provider, lookup) => {
                if let Some(job) = self.artist_data.remove(&provider) {
                    job.abort();
                }
                if let Some(lookup) = lookup {
                    let events = self.events.clone();
                    let job = tokio::spawn(async move {
                        // The lookup keeps its own time limit, which counts against the source.
                        let info = artist_data::artist(provider, lookup, |preview| {
                            events.send(Event::ArtistData(id, provider, Some(Arc::new(preview))));
                        }).await.map(Arc::new);
                        events.send(Event::ArtistData(id, provider, info));
                    });
                    self.artist_data.insert(provider, job);
                }
            }
            Command::ReleaseInfo(track) => {
                let catalog = self.catalog.clone();
                let events = self.events.clone();
                tokio::spawn(async move {
                    let id = track.id.clone();
                    let info = match catalog {
                        Some(catalog) => tokio::time::timeout(
                            Duration::from_secs(12),
                            crate::desktop::release_date::fetch(catalog, track),
                        )
                        .await
                        .ok(),
                        None => None,
                    };
                    events.send(Event::ReleaseInfo(id, info));
                });
            }
            Command::MainArtist(track) => {
                let catalog = self.catalog.clone();
                let events = self.events.clone();
                tokio::spawn(async move {
                    let name = match catalog {
                        // Plugins wait for this answer, so it may not take long.
                        Some(catalog) => tokio::time::timeout(
                            Duration::from_secs(5),
                            catalog.main_artist(&track),
                        )
                        .await
                        .ok()
                        .flatten(),
                        None => None,
                    };
                    events.send(Event::MainArtist(track.id, name));
                });
            }
            Command::FavoriteIds(playlist) => {
                abort(&mut self.favorite_index);
                if let Some(catalog) = self.catalog.clone() {
                    let events = self.events.clone();
                    self.favorite_index = Some(tokio::spawn(async move {
                        if let Ok(ids) = catalog.favorite_ids(&playlist).await {
                            events.send(Event::FavoriteIds(ids));
                        }
                    }));
                }
            }
            Command::Favorite(target, favorite) => {
                let Some(key) = target.key() else { return };
                self.favorites.retain(|task| !task.is_finished());
                let catalog = self.catalog.clone();
                let events = self.events.clone();
                self.favorites.push(tokio::spawn(async move {
                    let result = match catalog {
                        Some(catalog) => catalog.set_favorite(target, favorite).await,
                        None => Err(ApiError::NoSession),
                    };
                    events.send(Event::Favorite(key, favorite, result));
                }));
            }
            Command::SuggestLessIds => {
                abort(&mut self.suggest_less_index);
                if let Some(catalog) = self.catalog.clone() {
                    let events = self.events.clone();
                    self.suggest_less_index = Some(tokio::spawn(async move {
                        if let Ok(ids) = catalog.suggest_less_ids().await {
                            events.send(Event::SuggestLessIds(ids));
                        }
                    }));
                }
            }
            Command::SuggestLess(target, active) => {
                let Some(key) = catalog::suggest_less_key(&target) else { return };
                self.suggest_less.retain(|task| !task.is_finished());
                let catalog = self.catalog.clone();
                let events = self.events.clone();
                self.suggest_less.push(tokio::spawn(async move {
                    let result = match catalog {
                        Some(catalog) => catalog.set_suggest_less(target, active).await,
                        None => Err(ApiError::NoSession),
                    };
                    events.send(Event::SuggestLess(key, active, result));
                }));
            }
            Command::PlayActivity(records) => {
                if self.auth.is_none() && self.catalog.is_some() {
                    self.play_activity_queue.push(records);
                    self.flush_play_activity();
                }
            }
            Command::DiscardPlayActivity => self.discard_play_activity(),
            Command::LibraryIds => {
                abort(&mut self.library_index);
                if let Some(catalog) = self.catalog.clone() {
                    let events = self.events.clone();
                    self.library_index = Some(tokio::spawn(async move {
                        if let Ok(ids) = catalog.library_ids().await {
                            events.send(Event::LibraryIds(ids));
                        }
                    }));
                }
            }
            Command::Library(target, add) => {
                let Some(key) = target.library_key() else { return };
                self.library_adds.retain(|task| !task.is_finished());
                let catalog = self.catalog.clone();
                let events = self.events.clone();
                self.library_adds.push(tokio::spawn(async move {
                    let result = match catalog {
                        Some(catalog) => catalog.set_library(target, add).await,
                        None => Err(ApiError::NoSession),
                    };
                    events.send(Event::Library(key, add, result));
                }));
            }
            _ => unreachable!("only catalogue commands come here"),
        }
    }

    async fn connect(&mut self, paths: CorePaths, volume: f32) -> Result<(), Connection> {
        let resolved = ResolvedPaths::discover(&paths);
        if !resolved.exe.is_file() {
            if !paths.exe.trim().is_empty() {
                return Err(Connection::Fault(CoreError::Missing));
            }
            self.report(Connection::Connecting(t("Загружаем Native Core 0.2.0…")));
            release::install(app_data().join("native-core"))
                .await
                .map_err(Connection::Fault)?;
        }
        let mut core = Core::open(&paths).map_err(Connection::Fault)?;
        session::protect(&core.paths.session)
            .await
            .map_err(|_| Connection::ProtectionFailed)?;
        core.session_guard = Some(session::lock(&core.paths.session).map_err(|error| {
            if error.raw_os_error() == Some(32) {
                Connection::Fault(CoreError::SessionInUse)
            } else {
                Connection::ProtectionFailed
            }
        })?);
        self.core = Some(core);
        let Some(core) = &self.core else {
            return Err(Connection::Fault(CoreError::Pipe));
        };
        let hello: Hello = core
            .rpc
            .call("hello", None)
            .await
            .map_err(Connection::Fault)?;
        if hello.version != "0.2.0" || hello.protocol != 1 {
            return Err(Connection::Fault(CoreError::Incompatible));
        }
        let mut doctor: Doctor = core
            .rpc
            .call("doctor", None)
            .await
            .map_err(Connection::Fault)?;
        if !doctor.helper_present || !core.paths.runtime_ready() {
            self.report(Connection::Connecting(t("Готовим библиотеки Native Core…")));
            core.rpc.slow("setup").await.map_err(Connection::Fault)?;
            doctor = core
                .rpc
                .call("doctor", None)
                .await
                .map_err(Connection::Fault)?;
            if !doctor.helper_present || !core.paths.runtime_ready() {
                return Err(Connection::Fault(CoreError::Setup));
            }
        }
        self.events.send(Event::NormalizationSupported(hello.normalization));
        self.events.send(Event::AudioCapabilities {
            device_selection: hello.device_selection,
            exclusive_mode: hello.exclusive_mode,
            equalizer: hello.equalizer,
        });
        self.events.send(Event::OfflineCapability(hello.offline_cache));
        let can_list_devices = hello.device_selection;
        self.hello = Some(hello);
        let _: Value = core
            .rpc
            .call("volume", Some(json!({"percent": volume})))
            .await
            .map_err(Connection::Fault)?;
        if can_list_devices {
            self.refresh_devices().await;
        }
        if doctor.session_present {
            self.open_catalog().await;
        } else {
            self.report(Connection::SignedOut {
                embedded_auth: self.embedded_auth(),
            });
        }
        Ok(())
    }

    async fn refresh_devices(&mut self) {
        let Some(core) = &self.core else {
            self.events
                .send(Event::AudioDevices(vec![crate::signal_path::AudioDevice::system_default()]));
            return;
        };
        let devices = match core
            .rpc
            .call::<Vec<crate::signal_path::AudioDevice>>("devices", None)
            .await
        {
            Ok(mut list) if !list.is_empty() => {
                if !list.iter().any(|d| d.id == "default") {
                    list.insert(0, crate::signal_path::AudioDevice::system_default());
                }
                list
            }
            Ok(_) => vec![crate::signal_path::AudioDevice::system_default()],
            Err(error) => {
                if error.connection_lost() {
                    self.handle_control_error(error).await;
                }
                vec![crate::signal_path::AudioDevice::system_default()]
            }
        };
        self.events.send(Event::AudioDevices(devices));
    }

    fn warm(&mut self, params: Option<Value>) {
        if !self.prewarm || !self.hello.as_ref().is_some_and(|hello| hello.prepare_track) {
            return;
        }
        let Some(core) = &self.core else { return };
        let rpc = core.rpc.clone();
        if self.warming.as_ref().is_some_and(|job| !job.is_finished()) && params.is_none() {
            return;
        }
        self.warming = Some(tokio::spawn(async move {
            let _ = rpc.call::<Value>("prepareTrack", params).await;
        }));
    }

    async fn open_catalog(&mut self) {
        let Some(core) = &self.core else { return };
        self.local_search=None;
        let tokens = match core.rpc.call::<crate::core::Tokens>("session", None).await {
            Ok(tokens) => Ok(tokens),
            Err(CoreError::SignIn) => {
                self.report(Connection::SignedOut {
                    embedded_auth: self.embedded_auth(),
                });
                return;
            }
            Err(error) if error.connection_lost() => {
                self.handle_control_error(error).await;
                return;
            }
            Err(_) => Err(ApiError::NoSession),
        };
        let refresher: Option<catalog::TokenRefresher> = Some(Arc::new({
            let rpc = core.rpc.clone();
            move || {
                let rpc = rpc.clone();
                Box::pin(async move { rpc.call::<crate::core::Tokens>("session", None).await.ok() })
            }
        }));
        if let Ok(session)=&tokens {
            use sha2::{Digest,Sha256};
            // Same local scope used by catalog/page-cache. Never persist the token.
            let scope=format!("{:x}",Sha256::digest(session.media_user_token.as_bytes()));
            self.local_search=Some(Arc::new(catalog::LocalSearch::new(scope.clone())));
            self.events.send(Event::OfflineAccount(scope));
            self.warm(None);
        }
        // A slow storefront lookup must not block transport controls, polling or shutdown.
        self.opening_catalog = Some(tokio::spawn(async move {
            Catalog::open_with_refresher(catalog::http_client()?, tokens?, refresher).await
        }));
    }

    fn catalog_opened(&mut self, result: Result<Catalog, ApiError>) {
        let (store, catalog_error) = match result {
            Ok(catalog) => {
                let store = catalog.store.clone();
                let catalog = Arc::new(catalog);
                self.catalog = Some(catalog.clone());
                self.flush_play_activity();
                abort(&mut self.library_prefetch);
                self.library_prefetch = Some(tokio::spawn(async move {
                    for query in [
                        ViewQuery::LibrarySongs,
                        ViewQuery::LibraryArtists,
                        ViewQuery::LibraryAlbums,
                    ] {
                        let _ = catalog.page(query).await;
                    }
                }));
                (Some(store), None)
            }
            Err(error) => (None, Some(error)),
        };
        self.report(Connection::Ready {
            store,
            aac: self.supports(Quality::Aac),
            embedded_auth: self.embedded_auth(),
            catalog_error,
        });
    }

    fn embedded_auth(&self) -> bool {
        self.hello.as_ref().is_some_and(|hello| hello.embedded_auth)
    }

    fn authenticate(&mut self, result: &mpsc::UnboundedSender<Result<(), CoreError>>) {
        if self.auth.is_some() || !self.embedded_auth() {
            self.events.send(Event::AuthFinished(Err(
                t("Для встроенного входа требуется amcore-juniper.exe."),
            )));
            return;
        }
        let Some(rpc) = self.core.as_ref().map(|core| core.rpc.clone()) else {
            return;
        };
        self.cancel_page_loads();
        abort(&mut self.opening_catalog);
        self.active = None;
        self.state = State::default();
        self.auth_stage = AuthStage::Idle;
        self.auth_cancelled = false;
        let result = result.clone();
        self.auth = Some(tokio::spawn(async move {
            let _ = result.send(rpc.slow("authEmbedded").await);
        }));
    }

    async fn poll_auth(&mut self) {
        if let Ok(status) = self.control::<AuthStatus>("authStatus", None).await
            && status.stage != self.auth_stage
        {
            self.auth_stage = status.stage;
            if self.auth_cancelled && status.stage != AuthStage::Idle {
                let _ = self.notify_control("authCancel", None).await;
            } else if status.stage != AuthStage::Idle {
                self.events.send(Event::AuthStage(status.stage));
            }
        }
    }

    async fn submit_auth(&mut self, fields: AuthFields<'_>) {
        if self.auth.is_none() || self.auth_cancelled {
            return;
        }
        let Some(core) = &self.core else { return };
        if let Err(error) = core.rpc.auth_submit(fields).await {
            if error.connection_lost() {
                self.handle_control_error(error).await;
            } else {
                self.events.send(Event::AuthStage(self.auth_stage));
                self.events
                    .send(Event::Notice(t("Проверьте данные и повторите отправку.")));
            }
        }
    }

    async fn finish_auth(&mut self, result: Result<(), CoreError>) {
        if self.auth.take().is_none() {
            return;
        }
        let Some(core) = &self.core else { return };
        if session::protect(&core.paths.session).await.is_err() {
            self.disconnect().await;
            self.report(Connection::ProtectionFailed);
            self.events.send(Event::AuthFinished(Err(
                t("Не удалось зашифровать папку сессии."),
            )));
            return;
        }
        if let Err(error) = result
            && error.connection_lost()
        {
            self.handle_control_error(error).await;
            self.events.send(Event::AuthFinished(Err(error.message())));
            return;
        }
        if self.auth_cancelled {
            self.events.send(Event::AuthFinished(Ok(())));
        } else {
            self.events.send(Event::AuthFinished(
                result.map_err(|_| t("Apple Music отклонил вход. Проверьте пароль и код.")),
            ));
        }
        if let Some(catalog) = self.catalog.take() {
            catalog.invalidate_get_cache_user_scoped();
        }
        self.report(Connection::Connecting(t("Проверяем аккаунт…")));
        self.open_catalog().await;
    }

    fn supports(&self, quality: Quality) -> bool {
        let codec = if quality == Quality::Aac {
            "aac"
        } else {
            "alac"
        };
        self.hello
            .as_ref()
            .is_some_and(|hello| hello.formats.iter().any(|f| f == codec))
    }

    /// Gives the core a volume now, or once the song that is starting has started.
    async fn set_volume(&mut self, percent: f32) {
        self.volume = percent;
        if self.starting_audio.is_some() {
            self.volume_after_start = Some(percent);
            return;
        }
        if let Some(core) = &self.core {
            let result = core
                .rpc
                .call::<Value>("volume", Some(json!({"percent": percent})))
                .await;
            if let Err(error) = result {
                self.handle_control_error(error).await;
            }
        }
    }

    /// Moves a fade one step; it waits while a song is starting, and a stop ends it at its
    /// louder end, which is the listener's own volume.
    async fn step_fade(&mut self) {
        let Some(fade) = &mut self.fade else { return };
        let volume = if self.requested.is_none() {
            let volume = fade.from.max(fade.to);
            self.fade = None;
            volume
        } else if self.starting_audio.is_some()
            || self.active.as_ref().map(|active| active.generation) != self.requested
        {
            return;
        } else {
            let started = *fade.started.get_or_insert_with(Instant::now);
            let progress = if fade.over.is_zero() {
                1.0
            } else {
                (started.elapsed().as_secs_f32() / fade.over.as_secs_f32()).min(1.0)
            };
            let volume = fade.at(progress);
            if progress >= 1.0 {
                self.fade = None;
            }
            volume
        };
        if (volume - self.volume).abs() >= 0.05 || self.fade.is_none() {
            self.set_volume(volume).await;
        }
    }

    fn begin_play(&mut self, generation: u64) {
        abort(&mut self.resolve);
        self.queued_audio = None;
        self.pause_after_start = false;
        self.requested = Some(generation);
        self.active = None;
        self.state = State::default();
    }

    async fn reject_play(&mut self, generation: u64, message: &'static str) {
        self.requested = None;
        if self.core.is_some() && self.starting_audio.is_none() {
            self.notify_control("stop", None).await;
        }
        self.failed(generation, message);
    }

    // Only one play RPC may run at a time. While the user skips rapidly, replace
    // pending selections instead of opening a new output device for every click.
    fn queue_play(&mut self, play: Resolved) {
        if self.requested == Some(play.generation) {
            if let Err(error) = &play.result {
                self.requested = None;
                self.failed(play.generation, error.message());
            } else {
                self.queued_audio = Some(play);
            }
        }
    }

    fn start_play(&mut self, play: Resolved) {
        if self.requested != Some(play.generation) {
            return;
        }
        let Ok(track) = play.result else { return };
        let (method, params) = if play.station {
            ("playRadio", crate::radio::play_params(&track.id))
        } else {
            let mut params = json!({ "trackId": track.id, "position": play.position, "quality": play.quality.wire() });
            if self.hello.as_ref().is_some_and(|h| h.queue_entries) {
                params["entry"] = json!(track.entry);
                params["nextEntry"] = json!(play.next_id.as_ref().map_or(0, |next| next.1));
            }
            if let Some((next, _, preserve)) = play.next_id {
                if !preserve.is_empty() { params["preserve"] = json!(preserve); }
                params["nextTrackId"] = json!(next);
            }
            ("play", params)
        };
        let Some(core) = &self.core else {
            self.failed(play.generation, CoreError::Pipe.message());
            return;
        };
        let rpc = core.rpc.clone();
        self.next_start = Instant::now() + Duration::from_millis(125);
        let playback = Active {
            generation: play.generation,
            id: track.id,
            quality: play.quality,
            radio: play.station,
        };
        self.starting_audio = Some(tokio::spawn(async move {
            let result = if method == "playRadio" {
                rpc.call_within(method, Some(params), RADIO_START_TIMEOUT).await
            } else {
                rpc.call(method, Some(params)).await
            };
            StartedAudio { playback, result }
        }));
    }

    async fn finish_start_play(&mut self, started: StartedAudio) {
        let stale = self.requested != Some(started.playback.generation);
        // A late reply for an old id cannot consume the newest selection. A broken
        // pipe or protocol still invalidates the transport for every generation.
        if let Err(error) = &started.result
            && error.connection_lost()
            && !(stale && *error == CoreError::Timeout)
        {
            self.handle_control_error(*error).await;
            return;
        }
        if let Some(volume) = self.volume_after_start.take()
            && let Err(error) = self
                .control::<Value>("volume", Some(json!({"percent": volume})))
                .await
                && error.connection_lost()
            {
                return;
            }
        if stale {
            if self.queued_audio.is_none()
                && (started.result.is_ok() || started.result == Err(CoreError::Timeout))
            {
                self.notify_control("stop", None).await;
            }
            return;
        }
        match started.result {
            Ok(state) => {
                self.active = Some(started.playback);
                self.publish(state);
                if std::mem::take(&mut self.pause_after_start)
                    && self.notify_control("pause", None).await
                {
                    self.poll().await;
                }
            }
            Err(error) => {
                self.requested = None;
                self.failed(started.playback.generation, error.message());
            }
        }
    }

    async fn poll(&mut self) {
        let Some(core) = &mut self.core else { return };
        if core.disconnected() {
            self.handle_control_error(CoreError::Pipe).await;
            return;
        }
        let Some(active) = &self.active else { return };
        if matches!(self.state.status, Playback::Ended | Playback::Error) {
            return;
        }
        match core.rpc.call::<State>("state", None).await {
            Ok(state) if active.radio || state.track_id == active.id
                || (state.two_deck && state.previous_track_id == active.id && !state.track_id.is_empty()) => {
                if !active.radio && !state.offline && state.format.as_ref().is_some_and(|f| !expected_codec(&state.track_id, active.quality, &f.codec)) {
                    let generation = active.generation;
                    self.active = None;
                    let _ = self.control::<Value>("stop", None).await;
                    self.failed(
                        generation,
                        t("Ядро вернуло другой кодек. Выберите подходящее качество в настройках."),
                    );
                    return;
                }
                if state.status == Playback::Error
                    && (self.state.status != Playback::Error || self.state.error != state.error)
                {
                    crate::journal::warn("playback", format!(
                        "track {} failed at {} ms: {}",
                        state.track_id,
                        state.position,
                        state.error.as_deref().unwrap_or("no reason given")
                    ));
                    let message = state
                        .error
                        .as_deref()
                        .map(CoreError::from_code)
                        .unwrap_or(CoreError::Unavailable)
                        .message();
                    // A missing song is retried once by the queue, which owns its metadata.
                    if state.error.as_deref() != Some("trackUnavailable") {
                        self.events.send(Event::Notice(message));
                    }
                }
                if active.quality == Quality::HiRes
                    && self.state.format != state.format
                    && state
                        .format
                        .as_ref()
                        .is_some_and(|format| format.quality() == Some("Lossless"))
                {
                    self.events
                        .send(Event::Notice(t("Для этой песни доступен Lossless до 48 кГц.")));
                }
                if state != self.state {
                    self.publish(state);
                }
            }
            Ok(_) => {}
            Err(error) => self.handle_control_error(error).await,
        }
    }

    async fn notify_control(&mut self, method: &str, params: Option<Value>) -> bool {
        match self.control::<Value>(method, params).await {
            Ok(_) => true,
            Err(error) => {
                self.events.send(Event::Notice(error.message()));
                false
            }
        }
    }

    async fn control<T: serde::de::DeserializeOwned>(
        &mut self,
        method: &str,
        params: Option<Value>,
    ) -> Result<T, CoreError> {
        let core = self.core.as_ref().ok_or(CoreError::Pipe)?;
        let result = core.rpc.call(method, params).await;
        if let Err(error) = &result
            && error.connection_lost()
        {
            self.handle_control_error(*error).await;
        }
        result
    }

    async fn handle_control_error(&mut self, error: CoreError) {
        crate::journal::warn("core", format!("call failed: {error:?}"));
        if error.connection_lost() {
            self.report(Connection::Fault(error));
            self.disconnect().await;
        } else {
            self.events.send(Event::Notice(error.message()));
        }
    }

    fn discard_play_activity(&mut self) {
        abort(&mut self.play_activity_flush);
        self.play_activity_queue.clear();
    }

    fn flush_play_activity(&mut self) {
        if self.play_activity_flush.is_some() || self.play_activity_queue.is_empty() {
            return;
        }
        let Some(catalog) = self.catalog.clone() else {
            return;
        };
        let batch = self.play_activity_queue.take_batch(8);
        if batch.is_empty() {
            return;
        }
        self.play_activity_flush = Some(tokio::spawn(async move {
            let result = catalog.submit_play_activity(&batch).await;
            (batch, result)
        }));
    }

    fn report(&self, connection: Connection) {
        self.events.send(Event::Connection(connection));
    }

    fn publish(&mut self, state: State) {
        if let Some(active) = &mut self.active {
            let changed_entry = state.entry != 0 && self.state.entry != 0 && state.entry != self.state.entry;
            self.state = state.clone();
            if state.two_deck && !active.radio && state.previous_track_id == active.id
                && (state.track_id != active.id || changed_entry) && !state.track_id.is_empty()
            {
                let previous = active.generation;
                active.id.clone_from(&state.track_id);
                active.generation += 1;
                self.requested = Some(active.generation);
                self.events.send(Event::Advanced(previous, state));
            } else {
                self.events.send(Event::Playback(active.generation, state));
            }
        }
    }

    fn failed(&self, generation: u64, message: &'static str) {
        crate::journal::warn("playback", message);
        self.events.send(Event::PlayFailed(generation, message));
    }

    fn cancel_page_loads(&mut self) {
        abort(&mut self.collection_tracks);
        abort(&mut self.search_page);
        abort(&mut self.quick_search);
        for job in self.page_jobs.drain(..) {
            job.abort();
        }
        abort(&mut self.library_prefetch);
    }

    async fn disconnect(&mut self) {
        self.local_search=None;
        abort(&mut self.mix_lyrics);
        self.lyric_requests.clear();
        abort(&mut self.favorite_index);
        abort(&mut self.suggest_less_index);
        self.discard_play_activity();
        abort(&mut self.library_index);
        {
            abort(&mut self.wave);
            abort(&mut self.station);
            for (_, job) in self.artist_data.drain() {
                job.abort();
            }
        }
        abort(&mut self.warming);
        abort(&mut self.opening_catalog);
        self.cancel_page_loads();
        abort(&mut self.resolve);
        abort(&mut self.starting_audio);
        self.queued_audio = None;
        self.pause_after_start = false;
        self.volume_after_start = None;
        self.fade = None;
        abort(&mut self.stores);
        for task in self.favorites.drain(..) {
            task.abort();
        }
        for task in self.suggest_less.drain(..) {
            task.abort();
        }
        abort(&mut self.check_queue);
        for task in self.library_adds.drain(..) {
            task.abort();
        }
        abort(&mut self.stage_motion);
        abort(&mut self.lyrics);
        abort(&mut self.auth);
        if let Some(catalog) = self.catalog.take() {
            catalog.invalidate_get_cache_user_scoped();
        }
        self.hello = None;
        self.active = None;
        self.requested = None;
        self.state = State::default();
        if let Some(core) = self.core.take() {
            core.shutdown().await;
        }
    }
}

/// How long the core may take to reach a live broadcast before `playRadio` answers: its own
/// budget is 15 s.
const RADIO_START_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(25);

/// The `playRadio` parameters for `station`, or why the connected core cannot play it.
fn radio_request(
    hello: Option<&Hello>,
    station: &crate::radio::Station,
) -> Result<Value, &'static str> {
    let Some(hello) = hello else {
        return Err(CoreError::Pipe.message());
    };
    if !hello.live_radio {
        return Err(crate::radio::UNSUPPORTED);
    }
    if !station.playable() {
        return Err(crate::radio::INVALID);
    }
    Ok(crate::radio::play_params(&station.id))
}

// Bound the whole request, including the fallback after the five-second song
// station lookup. Returning a normal Wave error clears the player's pending flag.
async fn wave_with_deadline(
    limit: Duration,
    fetch: impl std::future::Future<Output = Result<Vec<Track>, ApiError>>,
) -> Result<Vec<Track>, ApiError> {
    tokio::time::timeout(limit, fetch).await.unwrap_or(Err(ApiError::Network))
}

#[cfg(test)]
#[tokio::test]
async fn autoplay_times_out_and_preserves_service_errors() {
    assert_eq!(wave_with_deadline(Duration::ZERO, std::future::pending()).await, Err(ApiError::Network));
    assert_eq!(wave_with_deadline(Duration::from_secs(1), async { Err(ApiError::RateLimited) }).await, Err(ApiError::RateLimited));
}

fn abort<T>(task: &mut Option<JoinHandle<T>>) {
    if let Some(task) = task.take() {
        task.abort();
    }
}

/// Whether the core plays what was asked for. An uploaded file comes as it is, whatever
/// quality is chosen.
fn expected_codec(id: &str, quality: Quality, codec: &str) -> bool {
    let uploaded = Track { id: id.into(), ..Track::default() }.uploaded();
    codec.is_empty()
        || if uploaded {
            matches!(codec, "mp3" | "aac")
        } else {
            codec == if quality == Quality::Aac { "aac" } else { "alac" }
        }
}

#[cfg(test)]
mod tests {
    fn synthetic_activity() -> Vec<catalog::PlayActivityRecord> {
        let mut tracker = catalog::PlayActivityTracker::new();
        let song = Track {
            id: "123".into(),
            store: "us".into(),
            ..Track::default()
        };
        tracker.on_playing(&song, 0, 60_000, &Default::default(), 0);
        let records = tracker.on_paused(5_000, 5_000);
        assert!(!records.is_empty());
        records
    }

    #[tokio::test]
    async fn privacy_account_switch_discards_activity_retries_and_pending_flush() {
        let (tx, _rx) = std_mpsc::channel();
        let mut actor = Actor::new(Events { tx, wake: Arc::new(|| {}) });
        actor.play_activity_queue.requeue_front(synthetic_activity());
        actor.play_activity_flush = Some(tokio::spawn(std::future::pending()));
        let pending = actor.play_activity_flush.as_ref().unwrap().abort_handle();
        let (auth, _reply) = mpsc::unbounded_channel();
        // The switch request is the privacy boundary, even if the core is unavailable.
        actor.auth_command(Command::Authenticate, &auth).await;
        assert!(actor.play_activity_queue.is_empty());
        assert!(actor.play_activity_flush.is_none());
        tokio::time::timeout(Duration::from_secs(1), async {
            while !pending.is_finished() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn privacy_activity_during_sign_in_is_not_queued_for_the_next_account() {
        let (tx, _rx) = std_mpsc::channel();
        let mut actor = Actor::new(Events { tx, wake: Arc::new(|| {}) });
        actor.auth = Some(tokio::spawn(std::future::pending()));
        actor.catalog_command(Command::PlayActivity(synthetic_activity()));
        abort(&mut actor.auth);
        assert!(actor.play_activity_queue.is_empty());
    }

    #[tokio::test]
    async fn privacy_opt_out_drops_completed_but_unprocessed_activity_retry() {
        let (tx, _rx) = std_mpsc::channel();
        let mut actor = Actor::new(Events { tx, wake: Arc::new(|| {}) });
        actor.play_activity_queue.push(synthetic_activity());
        actor.play_activity_flush = Some(tokio::spawn(async {
            (synthetic_activity(), Err(ApiError::RateLimited))
        }));
        tokio::time::timeout(Duration::from_secs(1), async {
            while !actor.play_activity_flush.as_ref().unwrap().is_finished() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        actor.catalog_command(Command::DiscardPlayActivity);
        assert!(actor.play_activity_queue.is_empty());
        assert!(actor.play_activity_flush.is_none());
    }

    #[tokio::test]
    #[ignore = "times Quick Search through the engine with a temporary library and no network"]
    async fn offline_first_result_timings() {
        let n = std::env::var("JUNIPER_BENCH_ROWS")
            .ok().and_then(|v| v.parse::<usize>().ok()).unwrap_or(10_000);
        let root = std::env::var_os("JUNIPER_APP_DATA")
            .filter(|s| !s.is_empty()).expect("set JUNIPER_APP_DATA to a temporary directory");
        let folder = std::path::PathBuf::from(root).join("library-cache");
        std::fs::create_dir_all(&folder).unwrap();
        let file = tempfile::Builder::new().suffix(".json").tempfile_in(folder).unwrap();
        let scope = file.path().file_stem().unwrap().to_str().unwrap().to_owned();
        let tracks: Vec<_> = (0..n).map(|i| Track {
            id: i.to_string(), title: format!("Track {i}"), store: "us".into(),
            artist: format!("Artist {}", i % 500), album: format!("Record {}", i / 10),
            ..Default::default()
        }).collect();
        serde_json::to_writer(std::io::BufWriter::new(file.as_file()), &tracks).unwrap();
        drop(tracks);
        let file = file.into_temp_path();
        let bytes = std::fs::metadata(&file).unwrap().len();
        let (tx, _rx) = std_mpsc::channel();
        let mut actor = Actor::new(Events { tx, wake: Arc::new(|| {}) });
        actor.local_search = Some(Arc::new(catalog::LocalSearch::new(scope)));
        let mut timings = Vec::new();
        for i in 0..=100 {
            let term = ["track 999", "track 5", "track 123", "track 99"][i % 4];
            let (reply, mut rx) = mpsc::unbounded_channel();
            let query = ViewQuery::Search(term.to_owned(), true);
            let start = std::time::Instant::now();
            actor.catalog_command(Command::QuickSearch(Some((query, reply))));
            let page = rx.recv().await.unwrap().unwrap();
            timings.push(start.elapsed().as_micros());
            assert!(page.groups.iter().flat_map(|g| &g.tracks)
                .any(|t| t.title.to_lowercase().starts_with(term)));
        }
        let cold = timings.remove(0);
        timings.sort_unstable();
        eprintln!("FIRST rows={n} bytes={bytes} cold_us={cold} median_us={} p95_us={}", timings[49], timings[94]);
    }

    #[tokio::test]
    async fn quick_search_cancels_only_its_own_request_and_reports_missing_session() {
        let (tx, _rx) = std_mpsc::channel();
        let mut actor = Actor::new(Events { tx, wake: Arc::new(|| {}) });
        actor.search_page = Some(tokio::spawn(std::future::pending()));
        actor.quick_search = Some(tokio::spawn(std::future::pending()));
        let popup = actor.quick_search.as_ref().unwrap().abort_handle();
        actor.catalog_command(Command::QuickSearch(None));
        tokio::task::yield_now().await;
        assert!(popup.is_finished());
        assert!(!actor.search_page.as_ref().unwrap().is_finished());

        let (reply, mut result) = tokio::sync::mpsc::unbounded_channel();
        actor.catalog_command(Command::QuickSearch(Some((ViewQuery::Search("demo".into(), false), reply))));
        assert!(matches!(result.recv().await, Some(Err(ApiError::NoSession))));
        assert!(!actor.search_page.take().unwrap().is_finished());
    }

    #[test]
    fn rapid_switch_keeps_the_last_play_when_an_old_request_times_out() {
        let (tx, rx) = std_mpsc::channel();
        let mut actor = Actor::new(Events { tx, wake: Arc::new(|| {}) });
        let resolved = |generation: u64| Resolved {
            generation, position: 0, quality: Quality::Lossless, station: false,
            result: Ok(Track { id: generation.to_string(), ..Track::default() }), next_id: None,
        };
        for id in 2..=250 {
            actor.begin_play(id);
            actor.queue_play(resolved(id));
        }
        actor.queue_play(resolved(3));
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(actor.finish_start_play(StartedAudio {
            playback: Active { generation: 1, id: "1".into(), quality: Quality::Lossless, radio: false },
            result: Err(CoreError::Timeout),
        }));
        assert!(rx.try_recv().is_err());
        assert_eq!(actor.requested, Some(250));
        assert_eq!(actor.queued_audio.as_ref().map(|p| p.generation), Some(250));
        // Even a stale request must report an actual loss of transport.
        runtime.block_on(actor.finish_start_play(StartedAudio {
            playback: Active { generation: 1, id: "1".into(), quality: Quality::Lossless, radio: false },
            result: Err(CoreError::Pipe),
        }));
        assert!(matches!(rx.try_recv(), Ok(Event::Connection(Connection::Fault(CoreError::Pipe)))));
        assert!(actor.queued_audio.is_none());
    }

    #[test]
    fn a_fade_eases_between_its_ends() {
        let fade = super::Fade { from: 80.0, to: 0.0, over: Duration::from_secs(4), started: None };
        assert_eq!(fade.at(0.0), 80.0);
        assert_eq!(fade.at(0.5), 40.0);
        assert_eq!(fade.at(1.0), 0.0);
        assert_eq!(fade.at(7.0), 0.0, "a late step stops at the end");
        assert!(fade.at(0.1) > 77.0, "the start is soft");
        let fade_in = super::Fade { from: 0.0, to: 60.0, ..fade };
        assert!(fade_in.at(0.25) < fade_in.at(0.75));
    }

    use super::*;
    use crate::radio::Station;

    #[test]
    fn deck_promotion_is_consumed_once_and_keeps_the_next_generation() {
        let (tx, rx) = std_mpsc::channel();
        let mut actor = Actor::new(Events { tx, wake: Arc::new(|| {}) });
        actor.active = Some(Active { id:"7".into(), quality:Quality::Lossless, generation:4, radio:false });
        let state: State = serde_json::from_value(json!({
            "trackId":"i.file", "previousTrackId":"7", "twoDeck":true, "offline":true, "position":6000
        })).unwrap();
        actor.publish(state.clone());
        actor.publish(state);
        assert!(matches!(rx.try_recv(), Ok(Event::Advanced(4, _))));
        assert!(matches!(rx.try_recv(), Ok(Event::Playback(5, s)) if s.offline && s.position == 6000));
        assert_eq!(actor.requested, Some(5));
    }

    fn hello(live_radio: bool) -> Hello {
        serde_json::from_value(json!({
            "protocol": 1, "version": "0.2.0", "formats": ["alac", "aac"], "liveRadio": live_radio,
        }))
        .unwrap()
    }

    #[test]
    fn play_station_sends_the_station_id_to_play_radio() {
        let station = Station {
            id: "ra.978194965".into(),
            name: "Apple Music 1".into(),
            live: true,
            ..Station::default()
        };
        assert_eq!(
            radio_request(Some(&hello(true)), &station),
            Ok(json!({ "stationId": "ra.978194965" }))
        );
    }

    #[test]
    fn play_station_explains_a_core_without_live_radio() {
        let station = Station {
            id: "ra.978194965".into(),
            ..Station::default()
        };
        assert_eq!(
            radio_request(Some(&hello(false)), &station),
            Err(crate::radio::UNSUPPORTED)
        );
        assert_eq!(radio_request(None, &station), Err(CoreError::Pipe.message()));
        let broken = Station {
            id: "ra.1/x".into(),
            ..Station::default()
        };
        assert_eq!(
            radio_request(Some(&hello(true)), &broken),
            Err(crate::radio::INVALID)
        );
    }

    #[test]
    fn an_uploaded_file_keeps_its_own_codec() {
        assert!(expected_codec("i.vMX3", Quality::Aac, "mp3"));
        assert!(expected_codec("i.vMX3", Quality::HiRes, "aac"));
        assert!(!expected_codec("123", Quality::Aac, "mp3"));
        assert!(expected_codec("123", Quality::Aac, "aac"));
        assert!(!expected_codec("123", Quality::Aac, "alac"));
    }
}
