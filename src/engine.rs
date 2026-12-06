#[cfg(feature = "legacy-ui")]
use crate::{
    art::{self, Art, Key},
    motion,
};
#[cfg(feature = "dioxus-app")]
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

pub enum Event {
    Connection(Connection),
    Page(u64, Result<Arc<Page>, ApiError>),
    #[cfg(feature = "dioxus-app")]
    Search(u64, Result<Arc<Page>, ApiError>),
    #[cfg(feature = "dioxus-app")]
    CollectionTracks(u64, Result<Arc<Page>, ApiError>),
    #[cfg(feature = "dioxus-app")]
    Wave(u64, crate::model::WaveMode, Result<Vec<Track>, ApiError>),
    #[cfg(feature = "dioxus-app")]
    ArtistData(u64, Provider, Option<Arc<ArtistInfo>>),
    /// Beautiful Release Date data of a song id; `None` when the lookup timed out.
    #[cfg(feature = "dioxus-app")]
    ReleaseInfo(String, Option<crate::desktop::release_date::ReleaseInfo>),
    /// The Apple Music clip of a song, answering `Command::MusicVideo`.
    #[cfg(feature = "dioxus-app")]
    MusicVideo(u64, Result<Option<Box<crate::catalog::Collection>>, ApiError>),
    Storefronts(Result<Vec<Storefront>, ApiError>),
    Playback(u64, State),
    PlayFailed(u64, &'static str),
    #[cfg(feature = "legacy-ui")]
    Artwork(Key, Option<Art>),
    #[cfg(feature = "legacy-ui")]
    Motion(String, Option<motion::Clip>),
    /// A finished favorite change: the requested key, whether it was added, and the
    /// catalog item Apple Music changed.
    Favorite(catalog::FavoriteKey, bool, Result<catalog::FavoriteKey, ApiError>),
    FavoriteIds(std::collections::HashSet<catalog::FavoriteKey>),
    Lyrics(u64, Result<Arc<Lyrics>, LyricsError>),
    #[cfg(feature = "dioxus-app")]
    CoverTone(String, Option<[u8; 3]>),
    Notice(&'static str),
    AuthStage(AuthStage),
    AuthFinished(Result<(), &'static str>),
}

pub enum Command {
    Connect(CorePaths, f32, bool),
    Prewarm(bool),
    Stop(u64),
    Authenticate,
    AuthCredentials {
        username: Zeroizing<String>,
        password: Zeroizing<String>,
    },
    AuthCode(Zeroizing<String>),
    AuthCancel,
    Page(u64, Option<ViewQuery>),
    /// The search window's query; a newer one replaces it, `None` cancels it.
    #[cfg(feature = "dioxus-app")]
    Search(u64, Option<ViewQuery>),
    #[cfg(feature = "dioxus-app")]
    CollectionTracks(u64, Box<crate::catalog::Collection>),
    #[cfg(feature = "dioxus-app")]
    Wave(u64, crate::model::WaveMode, Track, Vec<String>),
    #[cfg(feature = "dioxus-app")]
    ArtistData(u64, Provider, Option<Lookup>),
    /// Original release date, release type and label of a song, answered with `Event::ReleaseInfo`.
    #[cfg(feature = "dioxus-app")]
    ReleaseInfo(Track),
    #[cfg(feature = "dioxus-app")]
    MusicVideo(u64, Box<Track>),
    Storefronts,
    Play {
        generation: u64,
        track: Track,
        next: Option<Box<Track>>,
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
    /// Adds (`true`) or removes an item from the Apple Music favorites.
    Favorite(catalog::FavoriteTarget, bool),
    /// Every Apple Music favorite; the argument is the "Favorite Songs" playlist override.
    FavoriteIds(String),
    Lyrics(u64, Option<Track>, lyrics::SpicyMode),
    /// Dominant colour of an artwork template, answered with `Event::CoverTone`.
    #[cfg(feature = "dioxus-app")]
    CoverTone(String),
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
    #[cfg(feature = "legacy-ui")]
    pub artwork: mpsc::Sender<Key>,
    #[cfg(feature = "legacy-ui")]
    pub motion: mpsc::Sender<String>,
    pub presence: watch::Sender<Option<Presence>>,
    pub events: std_mpsc::Receiver<Event>,
    exit: watch::Sender<bool>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Engine {
    pub fn start(wake: impl Fn() + Send + Sync + 'static) -> std::io::Result<Self> {
        let (commands, inbox) = mpsc::unbounded_channel();
        #[cfg(feature = "legacy-ui")]
        let (artwork, images) = mpsc::channel(64);
        #[cfg(feature = "legacy-ui")]
        let (motion, previews) = mpsc::channel(2);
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
                    #[cfg(feature = "legacy-ui")]
                    let art_worker = tokio::spawn(art::worker(images, messages.clone()));
                    #[cfg(feature = "legacy-ui")]
                    let motion_worker = tokio::spawn(motion::worker(previews, messages.clone()));
                    let discord_worker = tokio::spawn(discord::worker(activity, quit.clone()));
                    let mut actor = Actor {
                        prewarm: true,
                        warming: None,
                        core: None,
                        catalog: None,
                        hello: None,
                        active: None,
                        requested: None,
                        state: State::default(),
                        events: messages,
                        search_page: None,
                        page_jobs: VecDeque::new(),
                        #[cfg(feature = "dioxus-app")]
                        collection_tracks: None,
                        #[cfg(feature = "dioxus-app")]
                        wave: None,
                        #[cfg(feature = "dioxus-app")]
                        artist_data: Default::default(),
                        library_prefetch: None,
                        resolve: None,
                        starting_audio: None,
                        queued_audio: None,
                        pause_after_start: false,
                        volume_after_start: None,
                        stores: None,
                        favorites: Vec::new(),
                        favorite_index: None,
                        lyrics: None,
                        #[cfg(feature = "dioxus-app")]
                        cover_tone: None,
                        auth: None,
                        auth_stage: AuthStage::Idle,
                        auth_cancelled: false,
                    };
                    tokio::select! {
                        biased;
                        _ = quit.changed() => {},
                        _ = actor.run(inbox) => {},
                    }
                    actor.disconnect().await;
                    #[cfg(feature = "legacy-ui")]
                    {
                        art_worker.abort();
                        motion_worker.abort();
                    }
                    let _ = tokio::time::timeout(Duration::from_secs(2), discord_worker).await;
                });
                runtime.shutdown_timeout(Duration::from_secs(1));
            })?;
        Ok(Self {
            commands,
            #[cfg(feature = "legacy-ui")]
            artwork,
            #[cfg(feature = "legacy-ui")]
            motion,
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
    next_id: Option<String>,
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
    catalog: Option<Arc<Catalog>>,
    hello: Option<Hello>,
    active: Option<Active>,
    requested: Option<u64>,
    state: State,
    events: Events,
    search_page: Option<JoinHandle<()>>,
    page_jobs: VecDeque<JoinHandle<()>>,
    #[cfg(feature = "dioxus-app")]
    collection_tracks: Option<JoinHandle<()>>,
    #[cfg(feature = "dioxus-app")]
    wave: Option<JoinHandle<()>>,
    #[cfg(feature = "dioxus-app")]
    artist_data: std::collections::HashMap<Provider, JoinHandle<()>>,
    library_prefetch: Option<JoinHandle<()>>,
    resolve: Option<JoinHandle<()>>,
    starting_audio: Option<JoinHandle<StartedAudio>>,
    queued_audio: Option<Resolved>,
    pause_after_start: bool,
    volume_after_start: Option<f32>,
    stores: Option<JoinHandle<()>>,
    favorites: Vec<JoinHandle<()>>,
    favorite_index: Option<JoinHandle<()>>,
    lyrics: Option<JoinHandle<()>>,
    #[cfg(feature = "dioxus-app")]
    cover_tone: Option<JoinHandle<()>>,
    auth: Option<JoinHandle<()>>,
    auth_stage: AuthStage,
    auth_cancelled: bool,
}

impl Actor {
    async fn run(&mut self, mut inbox: mpsc::UnboundedReceiver<Command>) {
        let (resolved, mut ready) = mpsc::unbounded_channel();
        let (auth_result, mut auth_ready) = mpsc::unbounded_channel();
        let mut poll = tokio::time::interval(Duration::from_millis(200));
        poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut last_poll = Instant::now();
        loop {
            tokio::select! {
                biased;
                command = inbox.recv() => {
                    let Some(command) = command else { break };
                    self.command(command, &resolved, &auth_result).await;
                }
                Some(result) = auth_ready.recv() => self.finish_auth(result).await,
                Some(play) = ready.recv() => self.start_play(play),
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
                _ = poll.tick() => {
                    if self.auth.is_some() { self.poll_auth().await; }
                    if self.active.is_some() || last_poll.elapsed() >= Duration::from_secs(1) {
                        self.poll().await;
                        last_poll = Instant::now();
                    }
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
        match command {
            Command::Connect(paths, volume, prewarm) => {
                self.prewarm = prewarm;
                self.report(Connection::Connecting(t("Проверяем Native Core…")));
                self.disconnect().await;
                if let Err(fault) = self.connect(paths, volume).await {
                    self.disconnect().await;
                    self.report(fault);
                }
            }
            Command::Authenticate => self.authenticate(auth_result),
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
            Command::Page(id, query) => {
                #[cfg(feature = "legacy-ui")]
                abort(&mut self.search_page);
                let Some(query) = query else { return };
                let Some(catalog) = self.catalog.clone() else {
                    self.events.send(Event::Page(id, Err(ApiError::NoSession)));
                    return;
                };
                let events = self.events.clone();
                let search = matches!(query, ViewQuery::Search(..));
                let job = tokio::spawn(async move {
                    if let Some(cached) = catalog.cached_page(&query).await {
                        events.send(Event::Page(id, Ok(cached)));
                    }
                    if search {
                        tokio::time::sleep(Duration::from_millis(275)).await;
                    }
                    #[cfg(feature = "dioxus-app")]
                    let result = catalog.page(query.clone()).await;
                    #[cfg(not(feature = "dioxus-app"))]
                    let result = catalog.page(query).await;
                    events.send(Event::Page(id, result.clone()));
                    #[cfg(feature = "dioxus-app")]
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
            #[cfg(feature = "dioxus-app")]
            Command::Search(id, query) => {
                abort(&mut self.search_page);
                let Some(query) = query else { return };
                let Some(catalog) = self.catalog.clone() else {
                    self.events.send(Event::Search(id, Err(ApiError::NoSession)));
                    return;
                };
                let events = self.events.clone();
                self.search_page = Some(tokio::spawn(async move {
                    if let Some(cached) = catalog.cached_page(&query).await {
                        events.send(Event::Search(id, Ok(cached)));
                    }
                    tokio::time::sleep(Duration::from_millis(225)).await;
                    events.send(Event::Search(id, catalog.page(query).await));
                }));
            }
            #[cfg(feature = "dioxus-app")]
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
            Command::Storefronts => {
                abort(&mut self.stores);
                if let Some(catalog) = self.catalog.clone() {
                    let events = self.events.clone();
                    self.stores = Some(tokio::spawn(async move {
                        events.send(Event::Storefronts(catalog.storefronts().await));
                    }));
                }
            }
            #[cfg(feature = "dioxus-app")]
            Command::Wave(id, mode, seed, recent) => {
                abort(&mut self.wave);
                let catalog = self.catalog.clone();
                let events = self.events.clone();
                self.wave = Some(tokio::spawn(async move {
                    let result = match catalog {
                        Some(catalog) => catalog.wave_tracks(mode, &seed, &recent).await,
                        None => Err(ApiError::NoSession),
                    };
                    events.send(Event::Wave(id, mode, result));
                }));
            }
            #[cfg(feature = "dioxus-app")]
            Command::ArtistData(id, provider, lookup) => {
                if let Some(job) = self.artist_data.remove(&provider) {
                    job.abort();
                }
                if let Some(lookup) = lookup {
                    let events = self.events.clone();
                    let job = tokio::spawn(async move {
                        let info = tokio::time::timeout(
                            Duration::from_secs(12),
                            artist_data::artist(provider, lookup),
                        )
                        .await
                        .ok()
                        .flatten()
                        .map(Arc::new);
                        events.send(Event::ArtistData(id, provider, info));
                    });
                    self.artist_data.insert(provider, job);
                }
            }
            #[cfg(feature = "dioxus-app")]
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
            #[cfg(feature = "dioxus-app")]
            Command::MusicVideo(id, track) => {
                let catalog = self.catalog.clone();
                let events = self.events.clone();
                tokio::spawn(async move {
                    let result = match catalog {
                        Some(catalog) => catalog.music_video(&track).await.map(|video| video.map(Box::new)),
                        None => Err(ApiError::NoSession),
                    };
                    events.send(Event::MusicVideo(id, result));
                });
            }
            Command::Play {
                generation,
                track,
                next,
                position,
                quality,
            } => {
                abort(&mut self.resolve);
                self.queued_audio = None;
                self.pause_after_start = false;
                self.requested = Some(generation);
                self.active = None;
                self.state = State::default();
                if !self.supports(quality) {
                    self.failed(generation, CoreError::Unsupported.message());
                } else if !track.store.is_empty() && self.catalog.is_none() {
                    self.failed(
                        generation,
                        t("Регион аккаунта недоступен. Подключите каталог и попробуйте снова."),
                    );
                } else if track.playable() {
                    let catalog = self.catalog.clone();
                    let next_id = next
                        .filter(|next| {
                            next.playable()
                                && !next.same_song(&track)
                                && catalog.as_ref().is_some_and(|cat| {
                                    next.store.is_empty() || next.store == cat.store
                                })
                        })
                        .map(|next| next.id);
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
                        self.start_play(Resolved {
                            generation,
                            position,
                            quality,
                            result: Ok(track),
                            next_id,
                            station: false,
                        });
                    }
                } else {
                    self.failed(generation, ApiError::Region.message());
                }
            }
            Command::PlayStation {
                generation,
                station,
            } => {
                abort(&mut self.resolve);
                self.queued_audio = None;
                self.pause_after_start = false;
                self.requested = Some(generation);
                self.active = None;
                self.state = State::default();
                match radio_request(self.hello.as_ref(), &station) {
                    Ok(_) => self.start_play(Resolved {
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
                    Err(message) => self.failed(generation, message),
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
                    && track.playable()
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
                let had_pending = self.active.is_none() && self.requested == Some(generation);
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
            Command::Volume(percent) => {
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
            Command::Lyrics(id, track, mode) => {
                abort(&mut self.lyrics);
                if let Some(track) = track {
                    let events = self.events.clone();
                    let catalog = self.catalog.clone();
                    self.lyrics = Some(tokio::spawn(async move {
                        let result = lyrics::fetch(&track, catalog.as_deref(), mode)
                            .await
                            .map(Arc::new);
                        events.send(Event::Lyrics(id, result));
                    }));
                }
            }
            #[cfg(feature = "dioxus-app")]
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
        let core = self.core.as_ref().unwrap();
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
        self.hello = Some(hello);
        let _: Value = core
            .rpc
            .call("volume", Some(json!({"percent": volume})))
            .await
            .map_err(Connection::Fault)?;
        if doctor.session_present {
            self.open_catalog().await;
        } else {
            self.report(Connection::SignedOut {
                embedded_auth: self.embedded_auth(),
            });
        }
        Ok(())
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
        let tokens = match core.rpc.call("session", None).await {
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
        if tokens.is_ok() {
            self.warm(None);
        }
        let result = match tokens {
            Ok(tokens) => match catalog::http_client() {
                Ok(client) => Catalog::open(client, tokens).await,
                Err(error) => Err(error),
            },
            Err(error) => Err(error),
        };
        let (store, catalog_error) = match result {
            Ok(catalog) => {
                let store = catalog.store.clone();
                let catalog = Arc::new(catalog);
                self.catalog = Some(catalog.clone());
                abort(&mut self.library_prefetch);
                self.library_prefetch = Some(tokio::spawn(async move {
                    for query in [
                        ViewQuery::LibrarySongs,
                        ViewQuery::LibraryArtists,
                        ViewQuery::Library,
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
        self.catalog = None;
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

    fn start_play(&mut self, play: Resolved) {
        if self.requested != Some(play.generation) {
            return;
        }
        if self.starting_audio.is_some() {
            self.queued_audio = Some(play);
            return;
        }
        let track = match play.result {
            Ok(track) => track,
            Err(error) => {
                self.failed(play.generation, error.message());
                return;
            }
        };
        let (method, params) = if play.station {
            ("playRadio", crate::radio::play_params(&track.id))
        } else {
            let mut params = json!({ "trackId": track.id, "position": play.position, "quality": play.quality.wire() });
            if let Some(next) = play.next_id {
                params["nextTrackId"] = json!(next);
            }
            ("play", params)
        };
        let Some(core) = &self.core else {
            self.failed(play.generation, CoreError::Pipe.message());
            return;
        };
        let rpc = core.rpc.clone();
        let playback = Active {
            generation: play.generation,
            id: track.id,
            quality: play.quality,
            radio: play.station,
        };
        self.starting_audio = Some(tokio::spawn(async move {
            let result = rpc.call(method, Some(params)).await;
            StartedAudio { playback, result }
        }));
    }

    async fn finish_start_play(&mut self, started: StartedAudio) {
        if let Err(error) = &started.result
            && error.connection_lost()
        {
            self.handle_control_error(*error).await;
            return;
        }
        if let Some(volume) = self.volume_after_start.take() {
            if let Err(error) = self
                .control::<Value>("volume", Some(json!({"percent": volume})))
                .await
                && error.connection_lost()
            {
                return;
            }
        }
        if self.requested != Some(started.playback.generation) {
            if let Some(next) = self.queued_audio.take() {
                self.start_play(next);
            } else if started.result.is_ok() {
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
            Ok(state) if active.radio || state.track_id == active.id => {
                if !active.radio && state.format.as_ref().is_some_and(|f| {
                    !f.codec.is_empty()
                        && f.codec
                            != if active.quality == Quality::Aac {
                                "aac"
                            } else {
                                "alac"
                            }
                }) {
                    let generation = active.generation;
                    self.active = None;
                    let _ = self.control::<Value>("stop", None).await;
                    self.failed(
                        generation,
                        t("Ядро вернуло другой кодек. Выберите подходящее качество в настройках."),
                    );
                    return;
                }
                if state.status == Playback::Error {
                    let message = state
                        .error
                        .as_deref()
                        .map(CoreError::from_code)
                        .unwrap_or(CoreError::Unavailable)
                        .message();
                    self.events.send(Event::Notice(message));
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
        if error.connection_lost() {
            self.report(Connection::Fault(error));
            self.disconnect().await;
        } else {
            self.events.send(Event::Notice(error.message()));
        }
    }

    fn report(&self, connection: Connection) {
        self.events.send(Event::Connection(connection));
    }

    fn publish(&mut self, state: State) {
        if let Some(active) = &self.active {
            self.state = state.clone();
            self.events.send(Event::Playback(active.generation, state));
        }
    }

    fn failed(&self, generation: u64, message: &'static str) {
        self.events.send(Event::PlayFailed(generation, message));
    }

    fn cancel_page_loads(&mut self) {
        #[cfg(feature = "dioxus-app")]
        abort(&mut self.collection_tracks);
        abort(&mut self.search_page);
        for job in self.page_jobs.drain(..) {
            job.abort();
        }
        abort(&mut self.library_prefetch);
    }

    async fn disconnect(&mut self) {
        abort(&mut self.favorite_index);
        #[cfg(feature = "dioxus-app")]
        {
            abort(&mut self.wave);
            for (_, job) in self.artist_data.drain() {
                job.abort();
            }
        }
        self.warming.take();
        self.cancel_page_loads();
        abort(&mut self.resolve);
        abort(&mut self.starting_audio);
        self.queued_audio = None;
        self.pause_after_start = false;
        self.volume_after_start = None;
        abort(&mut self.stores);
        for task in self.favorites.drain(..) {
            task.abort();
        }
        abort(&mut self.lyrics);
        abort(&mut self.auth);
        self.catalog = None;
        self.hello = None;
        self.active = None;
        self.requested = None;
        self.state = State::default();
        if let Some(core) = self.core.take() {
            core.shutdown().await;
        }
    }
}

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

fn abort<T>(task: &mut Option<JoinHandle<T>>) {
    if let Some(task) = task.take() {
        task.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::radio::Station;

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
}
