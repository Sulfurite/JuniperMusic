use crate::{
    art::{self, Art, Key},
    catalog::{self, ApiError, Catalog, Page, Storefront, ViewQuery},
    core::{Core, CoreError, Doctor, Hello, ResolvedPaths},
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

#[derive(Clone)]
pub enum Connection {
    Connecting(&'static str),
    SignedOut,
    Ready {
        store: Option<String>,
        aac: bool,
        catalog_error: Option<ApiError>,
    },
    Fault(CoreError),
    ProtectionFailed,
}

pub enum Event {
    Connection(Connection),
    Page(u64, Result<Page, ApiError>),
    Storefronts(Result<Vec<Storefront>, ApiError>),
    Playback(u64, State),
    PlayFailed(u64, &'static str),
    Artwork(Key, Option<Art>),
    Favorite(Result<bool, ApiError>),
    Notice(&'static str),
}

pub enum Command {
    Connect(CorePaths, f32),
    Authenticate,
    Page(u64, Option<ViewQuery>),
    Storefronts,
    Play {
        generation: u64,
        track: Track,
        quality: Quality,
    },
    Toggle,
    Seek {
        position: u64,
        quality: Quality,
    },
    Volume(f32),
    Favorite(Track, String),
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
}

impl Actor {
    async fn run(&mut self, mut inbox: mpsc::UnboundedReceiver<Command>) {
        let (resolved, mut ready) = mpsc::unbounded_channel();
        let mut poll = tokio::time::interval(Duration::from_millis(200));
        poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut last_poll = Instant::now();
        loop {
            tokio::select! {
                biased;
                command = inbox.recv() => {
                    let Some(command) = command else { break };
                    self.command(command, &resolved).await;
                }
                Some(play) = ready.recv() => self.start_play(play).await,
                _ = poll.tick() => {
                    if self.active.is_some() || last_poll.elapsed() >= Duration::from_secs(1) {
                        self.poll().await;
                        last_poll = Instant::now();
                    }
                }
            }
        }
    }

    async fn command(&mut self, command: Command, resolved: &mpsc::UnboundedSender<Resolved>) {
        match command {
            Command::Connect(paths, volume) => {
                self.report(Connection::Connecting("Проверяем Native Core…"));
                self.disconnect().await;
                if let Err(fault) = self.connect(paths, volume).await {
                    self.disconnect().await;
                    self.report(fault);
                }
            }
            Command::Authenticate => self.authenticate().await,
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
                    events.send(Event::Page(id, catalog.page(query).await));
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
                            });
                        }));
                    } else {
                        self.start_play(Resolved {
                            generation,
                            quality,
                            result: Ok(track),
                        })
                        .await;
                    }
                } else {
                    self.failed(generation, ApiError::Region.message());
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
            self.report(Connection::SignedOut);
        }
        Ok(())
    }

    async fn open_catalog(&mut self) {
        let Some(core) = &self.core else { return };
        let tokens = match core.rpc.call("session", None).await {
            Ok(tokens) => Ok(tokens),
            Err(CoreError::SignIn) => {
                self.report(Connection::SignedOut);
                return;
            }
            Err(error) if error.connection_lost() => {
                self.handle_control_error(error).await;
                return;
            }
            Err(_) => Err(ApiError::NoSession),
        };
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
            catalog_error,
        });
    }

    async fn authenticate(&mut self) {
        let Some(core) = &self.core else { return };
        self.report(Connection::Connecting("Вход в окне Native Core…"));
        match core.rpc.slow("auth").await {
            Ok(()) => {
                if session::protect(&core.paths.session).await.is_err() {
                    self.disconnect().await;
                    self.report(Connection::ProtectionFailed);
                    return;
                }
                self.catalog = None;
                self.open_catalog().await;
            }
            Err(error) if error.connection_lost() => self.handle_control_error(error).await,
            Err(error) => {
                self.events.send(Event::Notice(error.message()));
                if self.catalog.is_some() {
                    self.open_catalog().await;
                } else {
                    self.report(Connection::SignedOut);
                }
            }
        }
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
        match self
            .control::<State>(
                "play",
                Some(json!({
                    "trackId": track.id, "position": 0, "quality": play.quality.wire(),
                })),
            )
            .await
        {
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
