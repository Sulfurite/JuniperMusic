use crate::{
    art::{self, Art, Key},
    catalog::{self, ApiError, Catalog, Page, Storefront, ViewQuery},
    core::{AuthFields, AuthStage, AuthStatus, Core, CoreError, Doctor, Hello, ResolvedPaths},
    lyrics::{self, Lyrics, LyricsError},
    model::{CorePaths, Playback, Quality, State, Track, app_data},
    release, session,
};
use eframe::egui;
use serde_json::{Value, json};
use std::{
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
    Storefronts(Result<Vec<Storefront>, ApiError>),
    Playback(u64, State),
    PlayFailed(u64, &'static str),
    Artwork(Key, Option<Art>),
    Favorite(Result<bool, ApiError>),
    Lyrics(u64, Result<Arc<Lyrics>, LyricsError>),
    Notice(&'static str),
    AuthStage(AuthStage),
    AuthFinished(Result<(), &'static str>),
}

pub enum Command {
    Connect(CorePaths, f32),
    Authenticate,
    AuthCredentials {
        username: Zeroizing<String>,
        password: Zeroizing<String>,
    },
    AuthCode(Zeroizing<String>),
    AuthCancel,
    Page(u64, Option<ViewQuery>),
    Storefronts,
    Play {
        generation: u64,
        track: Track,
        next: Option<Track>,
        quality: Quality,
    },
    Warm(Track, Quality),
    Toggle,
    Seek {
        position: u64,
        quality: Quality,
    },
    Volume(f32),
    Favorite(Track, String),
    Lyrics(u64, Option<Track>),
}

#[derive(Clone)]
pub struct Events {
    tx: std_mpsc::Sender<Event>,
    context: egui::Context,
}

impl Events {
    pub fn send(&self, event: Event) {
        if self.tx.send(event).is_ok() {
            self.context.request_repaint();
        }
    }
}

pub struct Engine {
    commands: mpsc::UnboundedSender<Command>,
    pub artwork: mpsc::Sender<Key>,
    pub events: std_mpsc::Receiver<Event>,
    exit: watch::Sender<bool>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Engine {
    pub fn start(context: egui::Context) -> std::io::Result<Self> {
        let (commands, inbox) = mpsc::unbounded_channel();
        let (artwork, images) = mpsc::channel(64);
        let (tx, events) = std_mpsc::channel();
        let (exit, mut quit) = watch::channel(false);
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(3)
            .enable_all()
            .build()?;
        let messages = Events { tx, context };
        let worker = thread::Builder::new()
            .name("juniper-engine".into())
            .spawn(move || {
                runtime.block_on(async move {
                    let art_worker = tokio::spawn(art::worker(images, messages.clone()));
                    let mut actor = Actor {
                        core: None,
                        catalog: None,
                        hello: None,
                        active: None,
                        requested: None,
                        state: State::default(),
                        events: messages,
                        page: None,
                        resolve: None,
                        stores: None,
                        favorite: None,
                        lyrics: None,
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
                    art_worker.abort();
                });
                runtime.shutdown_timeout(Duration::from_secs(1));
            })?;
        Ok(Self {
            commands,
            artwork,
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
}

struct Resolved {
    generation: u64,
    quality: Quality,
    result: Result<Track, ApiError>,
    next_id: Option<String>,
}

struct Actor {
    core: Option<Core>,
    catalog: Option<Arc<Catalog>>,
    hello: Option<Hello>,
    active: Option<Active>,
    requested: Option<u64>,
    state: State,
    events: Events,
    page: Option<JoinHandle<()>>,
    resolve: Option<JoinHandle<()>>,
    stores: Option<JoinHandle<()>>,
    favorite: Option<JoinHandle<()>>,
    lyrics: Option<JoinHandle<()>>,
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
                Some(play) = ready.recv() => self.start_play(play).await,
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
            Command::Connect(paths, volume) => {
                self.report(Connection::Connecting("Проверяем Native Core…"));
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
                abort(&mut self.page);
                let Some(query) = query else { return };
                let Some(catalog) = self.catalog.clone() else {
                    self.events.send(Event::Page(id, Err(ApiError::NoSession)));
                    return;
                };
                let events = self.events.clone();
                self.page = Some(tokio::spawn(async move {
                    if matches!(query, ViewQuery::Search(_)) {
                        tokio::time::sleep(Duration::from_millis(275)).await;
                    }
                    if query == ViewQuery::LibrarySongs {
                        let cached = catalog.cached_library_songs().await;
                        let warm = cached.is_some();
                        if let Some(cached) = cached {
                            events.send(Event::Page(id, Ok(cached)));
                        }
                        match catalog.library_songs().await {
                            Ok(fresh) => events.send(Event::Page(id, Ok(fresh))),
                            Err(error) if warm => events.send(Event::Notice(error.message())),
                            Err(error) => events.send(Event::Page(id, Err(error))),
                        }
                    } else {
                        events.send(Event::Page(id, catalog.page(query).await));
                    }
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
            Command::Play {
                generation,
                track,
                next,
                quality,
            } => {
                abort(&mut self.resolve);
                self.requested = Some(generation);
                self.active = None;
                self.state = State::default();
                if !self.supports(quality) {
                    self.failed(generation, CoreError::Unsupported.message());
                } else if !track.store.is_empty() && self.catalog.is_none() {
                    self.failed(
                        generation,
                        "Регион аккаунта недоступен. Подключите каталог и попробуйте снова.",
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
                        if let Err(failure) = self.control::<Value>("stop", None).await {
                            self.failed(generation, failure.message());
                            return;
                        }
                        let sender = resolved.clone();
                        self.resolve = Some(tokio::spawn(async move {
                            let result = catalog.resolve(track).await;
                            let _ = sender.send(Resolved {
                                generation,
                                quality,
                                result,
                                next_id,
                            });
                        }));
                    } else {
                        self.start_play(Resolved {
                            generation,
                            quality,
                            result: Ok(track),
                            next_id,
                        })
                        .await;
                    }
                } else {
                    self.failed(generation, ApiError::Region.message());
                }
            }
            Command::Warm(track, quality) => {
                let supported = self.hello.as_ref().is_some_and(|hello| hello.prepare_track);
                if supported
                    && self.supports(quality)
                    && track.playable()
                    && matches!(self.state.status, Playback::Idle | Playback::Ended)
                    && self.catalog.as_ref().is_some_and(|catalog| {
                        track.store.is_empty() || track.store == catalog.store
                    })
                {
                    let _ = self
                        .control::<Value>(
                            "prepareTrack",
                            Some(json!({ "trackId": track.id, "quality": quality.wire() })),
                        )
                        .await;
                }
            }
            Command::Toggle => {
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
            Command::Lyrics(id, track) => {
                abort(&mut self.lyrics);
                if let Some(track) = track {
                    let events = self.events.clone();
                    self.lyrics = Some(tokio::spawn(async move {
                        events.send(Event::Lyrics(id, lyrics::fetch(&track).await.map(Arc::new)));
                    }));
                }
            }
            Command::Favorite(track, playlist) => {
                if self
                    .favorite
                    .as_ref()
                    .is_some_and(|task| !task.is_finished())
                {
                    return;
                }
                let catalog = self.catalog.clone();
                let events = self.events.clone();
                self.favorite = Some(tokio::spawn(async move {
                    let result = match catalog {
                        Some(catalog) => catalog.favorite(track, &playlist).await,
                        None => Err(ApiError::NoSession),
                    };
                    events.send(Event::Favorite(result));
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
            self.report(Connection::Connecting("Загружаем Native Core 0.2.0…"));
            release::install(app_data().join("native-core"))
                .await
                .map_err(Connection::Fault)?;
        }
        let core = Core::open(&paths).map_err(Connection::Fault)?;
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
            self.report(Connection::Connecting("Готовим библиотеки Native Core…"));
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
        session::protect(&core.paths.session)
            .await
            .map_err(|_| Connection::ProtectionFailed)?;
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
        if tokens.is_ok() && self.hello.as_ref().is_some_and(|hello| hello.prepare_track) {
            let _ = core.rpc.call::<Value>("prepareTrack", None).await;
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
                self.catalog = Some(Arc::new(catalog));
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
                "Для встроенного входа требуется amcore-juniper.exe.",
            )));
            return;
        }
        let Some(core) = &self.core else { return };
        self.active = None;
        self.state = State::default();
        self.auth_stage = AuthStage::Idle;
        self.auth_cancelled = false;
        let rpc = core.rpc.clone();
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
                    .send(Event::Notice("Проверьте данные и повторите отправку."));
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
                "Не удалось зашифровать папку сессии.",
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
                result.map_err(|_| "Apple Music отклонил вход. Проверьте пароль и код."),
            ));
        }
        self.catalog = None;
        self.report(Connection::Connecting("Проверяем аккаунт…"));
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

    async fn start_play(&mut self, play: Resolved) {
        if self.requested != Some(play.generation) {
            return;
        }
        let track = match play.result {
            Ok(track) => track,
            Err(error) => {
                self.failed(play.generation, error.message());
                return;
            }
        };
        let mut params =
            json!({ "trackId": track.id, "position": 0, "quality": play.quality.wire() });
        if let Some(next) = play.next_id {
            params["nextTrackId"] = json!(next);
        }
        match self.control::<State>("play", Some(params)).await {
            Ok(state) => {
                self.active = Some(Active {
                    generation: play.generation,
                    id: track.id,
                    quality: play.quality,
                });
                self.publish(state);
            }
            Err(error) => self.failed(play.generation, error.message()),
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
            Ok(state) if state.track_id == active.id => {
                if state.format.as_ref().is_some_and(|f| {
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
                        "Ядро вернуло другой кодек. Выберите подходящее качество в настройках.",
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
                        .send(Event::Notice("Для этой песни доступен Lossless до 48 кГц."));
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

    async fn disconnect(&mut self) {
        abort(&mut self.page);
        abort(&mut self.resolve);
        abort(&mut self.stores);
        abort(&mut self.favorite);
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

fn abort(task: &mut Option<JoinHandle<()>>) {
    if let Some(task) = task.take() {
        task.abort();
    }
}
