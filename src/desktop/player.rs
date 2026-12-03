use crate::{
    catalog::{ApiError, ArtistSection, Collection, Page, Storefront, ViewQuery},
    core::AuthStage,
    discord::{Presence, valid_application_id},
    engine::{Command, Connection, Engine, Event},
    lyrics::{Lyrics, LyricsError},
    model::{EndGate, Playback, Repeat, Settings, StartPage, State, Track, WaveMode},
};
use std::{
    collections::{HashMap, VecDeque},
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
    ReplaceQueue { tracks: Vec<Track>, shuffle: bool },
    ReplaceLibraryQueue { tracks: Vec<Track> },
    Exit,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum View {
    Browse,
    Search,
    ForYou,
    Library,
    Favorites,
    Queue,
    Recent,
    Settings,
    Connections,
    Collection,
    ArtistSection(ArtistSection),
}

impl View {
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Browse => "Обзор",
            Self::Search => "Поиск",
            Self::ForYou => "Главная",
            Self::Library => "Медиатека",
            Self::Favorites => "Избранное",
            Self::Queue => "Очередь",
            Self::Recent => "Недавно слушали",
            Self::Settings | Self::Connections => "Настройки",
            Self::Collection => "Подборка",
            Self::ArtistSection(section) => section.title(),
        }
    }
}

impl LibraryTab {
    pub(super) const ALL: [Self; 4] = [Self::Songs, Self::Artists, Self::Albums, Self::Playlists];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Songs => "Песни",
            Self::Artists => "Артисты",
            Self::Albums => "Альбомы",
            Self::Playlists => "Плейлисты",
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
    Favorite,
    Local,
    Artist,
    Album,
    Jump(usize),
    Remove(usize),
}

struct Location {
    view: View,
    collection: Option<Collection>,
    library_tab: LibraryTab,
    query: String,
    search_library: bool,
    local_mode: bool,
}

pub(super) struct Player {
    pub(super) engine: Option<Engine>,
    pub(super) connection: Connection,
    pub(super) settings: Settings,
    pub(super) youtube: super::video::YoutubeState,
    pub(super) file: PathBuf,
    pub(super) dirty: Option<Instant>,
    settings_write: Option<std::sync::mpsc::Receiver<bool>>,
    pub(super) view: View,
    navigation: Vec<Location>,
    forward: Vec<Location>,
    pub(super) query: String,
    pub(super) search_library: bool,
    pub(super) collection: Option<Collection>,
    pub(super) request: u64,
    pub(super) page: Option<Result<Arc<Page>, ApiError>>,
    pub(super) stores: Vec<Storefront>,
    pub(super) stores_error: Option<ApiError>,
    pub(super) local_mode: bool,
    pub(super) library_tab: LibraryTab,
    pub(super) library_artists: Option<Arc<Page>>,
    pub(super) favorite_pending: bool,
    favorite_requested: Option<String>,
    favorite_ids: Option<std::collections::HashSet<String>>,
    recent_favorites: HashMap<String, Instant>,
    pub(super) notice: Option<(&'static str, Instant)>,
    pub(super) generation: u64,
    pub(super) end_gate: EndGate,
    pub(super) logged_playback: Option<u64>,
    pub(super) state: State,
    pub(super) synced: Instant,
    /// Dominant colour of the current artwork, keyed by its template.
    pub(super) cover_tone: Option<(String, [u8; 3])>,
    tone_requested: Option<String>,
    pub(super) seek: Option<f64>,
    deferred_lyric_seek: Option<u64>,
    pub(super) artist_info: bool,
    pub(super) confirmation: Option<Confirmation>,
    pub(super) muted: bool,
    pub(super) queue_panel_open: bool,
    pub(super) show_history: bool,
    pub(super) login: Login,
    pub(super) lyrics_open: bool,
    pub(super) lyrics_stage: bool,
    pub(super) mini_expanded: bool,
    pub(super) wave_pending: bool,
    pub(super) yandex_info: Option<Arc<crate::yandex::ArtistInfo>>,
    yandex_artist: Option<String>,
    yandex_request: u64,
    yandex_cache: HashMap<String, (Instant, Option<Arc<crate::yandex::ArtistInfo>>)>,
    pub(super) lyrics_id: u64,
    pub(super) lyrics: Option<Result<Arc<Lyrics>, LyricsError>>,
    pub(super) lyrics_cache: HashMap<(String, String), (Instant, Arc<Lyrics>)>,
    pages: VecDeque<(ViewQuery, Arc<Page>)>,
    page_query: Option<ViewQuery>,
    collection_request: u64,
    pub(super) pending_collection: Option<CollectionAction>,
}

impl Player {
    pub(super) fn from_settings(settings: Settings, file: PathBuf, engine: Option<Engine>) -> Self {
        let connection = if engine.is_some() {
            Connection::Connecting("Проверяем Native Core…")
        } else {
            Connection::Fault(crate::core::CoreError::Pipe)
        };
        let view = match settings.start_page {
            StartPage::Home => View::ForYou,
            StartPage::Browse => View::Browse,
            StartPage::Library => View::Library,
        };
        Self {
            engine,
            connection,
            settings,
            youtube: super::video::YoutubeState::default(),
            file,
            dirty: None,
            settings_write: None,
            view,
            navigation: Vec::new(),
            forward: Vec::new(),
            query: String::new(),
            search_library: false,
            collection: None,
            request: 0,
            page: None,
            stores: vec![],
            stores_error: None,
            local_mode: false,
            library_tab: LibraryTab::Songs,
            library_artists: None,
            favorite_pending: false,
            favorite_requested: None,
            favorite_ids: None,
            recent_favorites: HashMap::new(),
            notice: None,
            generation: 0,
            end_gate: EndGate::default(),
            logged_playback: None,
            state: State::default(),
            synced: Instant::now(),
            seek: None,
            deferred_lyric_seek: None,
            artist_info: false,
            confirmation: None,
            muted: false,
            queue_panel_open: false,
            show_history: false,
            login: Login::default(),
            lyrics_open: false,
            lyrics_stage: false,
            mini_expanded: false,
            wave_pending: false,
            yandex_info: None,
            yandex_artist: None,
            yandex_request: 0,
            yandex_cache: HashMap::new(),
            lyrics_id: 0,
            lyrics: None,
            lyrics_cache: HashMap::new(),
            pages: VecDeque::new(),
            page_query: None,
            collection_request: 0,
            pending_collection: None,
            cover_tone: None,
            tone_requested: None,
        }
    }

    /// Requests the current artwork's colour once per artwork.
    pub(super) fn refresh_cover_tone(&mut self) {
        let template = self
            .settings
            .queue
            .current
            .as_ref()
            .and_then(|track| track.art.clone());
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
        self.request += 1;

        let query = match self.view {
            View::Browse => Some(ViewQuery::Browse(self.settings.region.clone())),
            View::Search if !self.query.trim().is_empty() => Some(ViewQuery::Search(
                self.query.trim().to_owned(),
                self.search_library,
            )),
            View::ForYou => Some(ViewQuery::ForYou),
            View::Recent => Some(ViewQuery::Recent),
            View::Library if self.library_tab == LibraryTab::Songs => Some(ViewQuery::LibrarySongs),
            View::Library if self.library_tab == LibraryTab::Artists => {
                Some(ViewQuery::LibraryArtists)
            }
            View::Library => Some(ViewQuery::Library),
            View::Favorites if !self.local_mode => Some(ViewQuery::Favorites(
                self.settings.favorites_playlist.clone(),
            )),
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
        let query = query.filter(|_| self.has_catalog());
        self.page = query.as_ref().and_then(|query| {
            let index = self.pages.iter().position(|(cached, _)| cached == query)?;
            let cached = self.pages.remove(index)?;
            let page = cached.1.clone();
            self.pages.push_back(cached);
            Some(Ok(page))
        });
        self.page_query.clone_from(&query);
        self.refresh_yandex();
        self.send(Command::Page(self.request, query));
    }

    pub(super) fn receive(&mut self, event: Event) {
        match event {
            Event::Connection(connection) => {
                if let Connection::Fault(error) = connection {
                    self.login.finish(Err(error.message()));
                }
                let previous_store = match &self.connection {
                    Connection::Ready { store, .. } => store.clone(),
                    _ => None,
                };
                self.connection = connection;
                if matches!(
                    self.connection,
                    Connection::Fault(_)
                        | Connection::SignedOut { .. }
                        | Connection::ProtectionFailed
                ) {
                    self.state = State::default();
                    self.seek = None;
                    self.favorite_pending = false;
                    self.clear_catalog();
                }
                if let Connection::Ready {
                    store: Some(store), ..
                } = &self.connection
                    && previous_store.as_ref() != Some(store)
                {
                    self.clear_catalog();
                    self.send(Command::Storefronts);
                    self.send(Command::FavoriteIds);
                    self.refresh();
                    if let Some(track) = self
                        .settings
                        .queue
                        .current
                        .clone()
                        .or_else(|| self.settings.queue.upcoming.first().cloned())
                    {
                        self.warm(track);
                    }
                }
            }
            Event::Page(id, result) if id == self.request => {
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
                self.refresh_yandex();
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
                self.stores = stores;
                self.stores_error = None;
                if !self.settings.region.is_empty()
                    && !self
                        .stores
                        .iter()
                        .any(|store| store.id == self.settings.region)
                {
                    self.settings.region.clear();
                    self.changed();
                    if self.view == View::Browse {
                        self.refresh();
                    }
                }
            }
            Event::Storefronts(Err(error)) => self.stores_error = Some(error),
            Event::Playback(generation, state) if generation == self.generation => {
                if state.status == Playback::Playing && self.logged_playback != Some(generation) {
                    self.settings.queue.log_playback();
                    self.logged_playback = Some(generation);
                    self.changed();
                }
                self.state = state;
                self.synced = Instant::now();
                if matches!(self.state.status, Playback::Playing | Playback::Paused)
                    && let Some(position) = self.deferred_lyric_seek.take()
                {
                    self.seek_to(position);
                }
                if self.end_gate.consume(generation, self.state.status) {
                    self.next(true);
                }
            }
            Event::PlayFailed(generation, message) if generation == self.generation => {
                self.deferred_lyric_seek = None;
                self.state.status = Playback::Error;
                self.notice(message);
            }
            Event::CoverTone(template, tone) if self.tone_requested.as_ref() == Some(&template) => {
                self.cover_tone = tone.map(|tone| (template, tone));
            }
            Event::Favorite(result) => {
                self.favorite_pending = false;
                if let Some(id) = self.favorite_requested.take()
                    && matches!(result, Ok(true))
                {
                    self.recent_favorites.insert(id, Instant::now());
                }
                self.send(Command::FavoriteIds);
                self.notice(match result {
                    Ok(true) => "Apple Music подтвердил добавление в избранное.",
                    Ok(false) => "Apple Music принял запрос. Добавление пока не подтверждено.",
                    Err(error) => error.message(),
                });
                if self.view == View::Favorites && !self.local_mode {
                    self.refresh();
                }
            }
            Event::FavoriteIds(ids) => {
                self.recent_favorites.retain(|id, added| {
                    added.elapsed() < Duration::from_secs(90) && !ids.contains(id)
                });
                self.favorite_ids = Some(ids);
            }
            Event::Wave(id, mode, result) if id == self.generation && self.wave_pending => {
                self.wave_pending = false;
                if self.settings.extensions.wave_mode != mode
                    || self.state.status == Playback::Idle
                    || !self.settings.queue.upcoming.is_empty()
                {
                    return;
                }
                match result {
                    Ok(tracks) if !tracks.is_empty() => {
                        self.settings.queue.upcoming = tracks;
                        self.next(false);
                    }
                    Ok(_) => self.notice("Волна не нашла подходящих треков."),
                    Err(error) => self.notice(error.message()),
                }
            }
            Event::Yandex(id, info) if id == self.yandex_request => {
                if let Some(artist) = &self.yandex_artist {
                    if self.yandex_cache.len() >= 48 {
                        self.yandex_cache.clear();
                    }
                    self.yandex_cache
                        .insert(artist.clone(), (Instant::now(), info.clone()));
                    self.yandex_info = info;
                }
            }
            Event::Lyrics(id, result) if id == self.lyrics_id => {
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
            Event::AuthFinished(result) => self.login.finish(result),
            _ => {}
        }
    }

    pub(super) fn send(&self, command: Command) {
        if let Some(engine) = &self.engine {
            engine.send(command);
        }
    }

    pub(super) fn notice(&mut self, text: &'static str) {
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

    pub(super) fn search_for(&mut self, name: String) {
        self.remember_view();
        self.view = View::Search;
        self.search_library = false;
        self.query = name;
        self.artist_info = false;
        self.refresh();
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

    pub(super) fn artist_is_saved(&self, artist: &Collection) -> bool {
        self.saved_artist_index(artist).is_some()
    }

    fn saved_artist_index(&self, artist: &Collection) -> Option<usize> {
        self.settings.local_artists.iter().position(|item| {
            item.kind == artist.kind && item.store == artist.store && item.id == artist.id
        })
    }

    pub(super) fn toggle_saved_artist(&mut self, artist: Collection) {
        if let Some(index) = self.saved_artist_index(&artist) {
            self.settings.local_artists.remove(index);
            self.notice("Артист удалён из локального избранного.");
        } else {
            self.settings.local_artists.push(artist);
            self.notice("Артист сохранён в локальном избранном.");
        }
        self.changed();
    }

    fn open_track_collection(&mut self, track: &Track, kind: &str, name: &str) {
        self.open_collection(Collection {
            id: track.id.clone(),
            kind: kind.into(),
            name: name.to_owned(),
            artist: String::new(),
            store: track.store.clone(),
            art: None,
            mosaic: Vec::new(),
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
            portrait_art: None,
            biography: None,
            origin: None,
            born_or_formed: None,
            motion_square: None,
            motion_tall: None,
            motion_wide: None,
            preview_url: None,
            url: None,
        });
    }

    fn location(&self) -> Location {
        Location {
            view: self.view,
            collection: self.collection.clone(),
            library_tab: self.library_tab,
            query: self.query.clone(),
            search_library: self.search_library,
            local_mode: self.local_mode,
        }
    }

    fn restore_location(&mut self, location: Location) {
        self.view = location.view;
        self.collection = location.collection;
        self.library_tab = location.library_tab;
        self.query = location.query;
        self.search_library = location.search_library;
        self.local_mode = location.local_mode;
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
        if self.view != View::Library || self.library_tab != tab {
            self.remember_view();
            self.view = View::Library;
            self.library_tab = tab;
            self.artist_info = false;
            self.refresh();
        }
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
            && track.playable()
            && self.has_catalog()
            && !track.album.is_empty()
        {
            self.open_track_collection(&track, "album-of-song", &track.album);
        }
    }

    pub(super) fn changed(&mut self) {
        self.dirty = Some(Instant::now());
    }

    pub(super) fn save(&mut self) {
        if self.settings_write.is_some() || self.dirty.take().is_none() {
            return;
        }
        let snapshot = self.settings.clone();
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
        if !result {
            self.notice("Не удалось сохранить настройки и очередь.");
        }
        !result
    }

    pub(super) fn flush_settings(&mut self) {
        let failed = self
            .settings_write
            .take()
            .is_some_and(|write| write.recv() != Ok(true));
        if (failed || self.dirty.take().is_some()) && self.settings.save(&self.file).is_err() {
            self.notice("Не удалось сохранить настройки и очередь.");
        }
    }

    pub(super) fn reconnect(&mut self) {
        self.save();
        self.state = State::default();
        self.seek = None;
        self.stores.clear();
        self.stores_error = None;
        self.favorite_pending = false;
        self.clear_catalog();
        self.connection = Connection::Connecting("Проверяем Native Core…");
        self.send(Command::Connect(
            self.settings.core.clone(),
            self.effective_volume(),
            self.settings.prewarm,
        ));
    }

    pub(super) fn clear_catalog(&mut self) {
        self.wave_pending = false;
        self.request += 1;
        self.pages.clear();
        self.page_query = None;
        self.page = None;
        self.refresh_yandex();
        self.library_artists = None;
        self.pending_collection = None;
        self.favorite_requested = None;
        self.favorite_ids = None;
        self.recent_favorites.clear();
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
            self.notice("В подборке нет доступных треков.");
            return;
        }
        match action {
            CollectionAction::Play => self.play_collection(tracks, false),
            CollectionAction::Shuffle => self.play_collection(tracks, true),
            CollectionAction::Next | CollectionAction::Append => {
                let queue = &mut self.settings.queue.upcoming;
                let index = if matches!(action, CollectionAction::Next) {
                    0
                } else {
                    queue.len()
                };
                queue.splice(index..index, tracks);
                self.changed();
                self.notice("Треки добавлены в очередь.");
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

    pub(super) fn play(&mut self, track: Track) {
        if !self.playable() {
            self.notice("Подключите Apple Music в настройках.");
            return;
        }
        let track = self.settings.queue.start(track);
        self.launch(track);
    }

    pub(super) fn launch(&mut self, track: Track) {
        self.launch_at(track, 0);
    }

    fn launch_at(&mut self, track: Track, position: u64) {
        self.youtube.stop();
        self.pending_collection = None;
        self.deferred_lyric_seek = None;
        self.wave_pending = false;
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
        if self.lyrics_open {
            self.refresh_lyrics();
        }
        self.changed();
        self.send(Command::Play {
            generation: self.generation,
            track,
            position,
            next: self
                .settings
                .queue
                .upcoming
                .first()
                .filter(|_| self.settings.prewarm && self.settings.repeat != Repeat::One)
                .map(|next| Box::new(next.clone())),
            quality: self.settings.quality,
        });
    }

    pub(super) fn toggle(&mut self) {
        if !self.playable() {
            self.notice("Подключите Apple Music в настройках.");
            return;
        }
        let pending_pause = self.youtube.was_waiting() && self.playback_running();
        self.youtube.stop();
        if pending_pause {
            return;
        }
        match self.state.status {
            Playback::Playing | Playback::Paused | Playback::Buffering => {
                self.send(Command::Toggle)
            }
            _ => {
                if let Some(track) = self.settings.queue.current.clone() {
                    self.launch(track);
                } else {
                    self.next(false);
                }
            }
        }
    }

    pub(super) fn next(&mut self, ended: bool) {
        if self.playable()
            && let Some(track) =
                self.settings
                    .queue
                    .next(ended, self.settings.repeat, self.settings.shuffle)
        {
            self.launch(track);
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
            ));
        }
    }

    pub(super) fn refresh_yandex(&mut self) {
        let page = self.page.as_ref().and_then(|result| result.as_ref().ok());
        let artist = page
            .and_then(|page| page.collection.as_ref())
            .filter(|item| {
                self.view == View::Collection
                    && item.kind == "artists"
                    && self.settings.extensions.yandex_artist
            });
        if self.yandex_artist.as_deref() == artist.map(|item| item.id.as_str()) {
            return;
        }
        self.yandex_request += 1;
        self.yandex_info = None;
        self.yandex_artist = artist.map(|item| item.id.clone());
        let lookup = artist.and_then(|artist| {
            if let Some((_, info)) = self
                .yandex_cache
                .get(&artist.id)
                .filter(|(loaded, _)| loaded.elapsed() < Duration::from_secs(10 * 60))
            {
                self.yandex_info = info.clone();
                return None;
            }
            let songs = page?
                .groups
                .iter()
                .find(|group| group.title == ArtistSection::TopSongs.title())?
                .tracks
                .iter()
                .take(20)
                .map(|track| track.title.clone())
                .collect();
            Some(crate::yandex::Lookup {
                name: artist.name.clone(),
                songs,
            })
        });
        self.send(Command::Yandex(self.yandex_request, lookup));
    }

    pub(super) fn previous(&mut self) {
        if self.playable()
            && let Some(track) = self.settings.queue.previous()
        {
            self.launch(track);
        }
    }

    pub(super) fn track_action(&mut self, track: &Track, action: TrackAction) {
        match action {
            TrackAction::Play => self.play(track.clone()),
            TrackAction::Next => {
                self.settings.queue.upcoming.insert(0, track.clone());
                self.changed();
                self.notice("Трек будет следующим в очереди.");
            }
            TrackAction::Queue => {
                self.settings.queue.upcoming.push(track.clone());
                self.changed();
                self.notice("Трек добавлен в очередь.");
            }
            TrackAction::Favorite => {
                if self.favorite_pending
                    || !track.playable()
                    || !self.has_catalog()
                    || self.remote_favorite(track)
                {
                    return;
                }
                self.favorite_pending = true;
                if matches!(&self.connection, Connection::Ready { store: Some(store), .. }
                    if store == &track.store || track.store.is_empty())
                {
                    self.favorite_requested = Some(track.id.clone());
                }
                self.send(Command::Favorite(
                    track.clone(),
                    self.settings.favorites_playlist.clone(),
                ));
            }
            TrackAction::Local => {
                if let Some(index) = self
                    .settings
                    .local_favorites
                    .iter()
                    .position(|t| t.same_song(track))
                {
                    self.settings.local_favorites.remove(index);
                    self.notice("Трек удалён из локального избранного.");
                } else {
                    self.settings.local_favorites.push(track.clone());
                    self.notice("Трек сохранён в локальном избранном.");
                }
                self.changed();
            }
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
                if index < self.settings.queue.upcoming.len() {
                    self.settings.queue.upcoming.remove(index);
                    self.changed();
                }
            }
        }
    }

    pub(super) fn remote_favorite(&self, track: &Track) -> bool {
        if matches!(&self.connection, Connection::Ready { store: Some(store), .. }
            if store == &track.store || track.store.is_empty())
        {
            if self
                .recent_favorites
                .get(&track.id)
                .is_some_and(|added| added.elapsed() < Duration::from_secs(90))
            {
                return true;
            }
            if let Some(ids) = &self.favorite_ids {
                return ids.contains(&track.id);
            }
        }
        track.in_favorites == Some(true)
    }

    pub(super) fn play_collection(&mut self, tracks: Vec<Track>, shuffle: bool) {
        if !self.playable() || tracks.is_empty() {
            return;
        }
        if self.settings.confirm_queue && !self.settings.queue.upcoming.is_empty() {
            self.confirmation = Some(Confirmation::ReplaceQueue { tracks, shuffle });
        } else {
            self.replace_queue(tracks, shuffle);
        }
    }

    pub(super) fn play_library_from(&mut self, ordered: &[Track], index: usize) {
        let Some(current) = ordered
            .get(index)
            .filter(|track| track.playable() && self.playable())
        else {
            return;
        };
        let shuffle = self.settings.shuffle;
        let start = if shuffle { 0 } else { index + 1 };
        let mut tracks = ordered[start..]
            .iter()
            .enumerate()
            .filter(|(offset, track)| start + offset != index && track.playable())
            .map(|(_, track)| track.clone())
            .collect::<Vec<_>>();
        if shuffle {
            use rand::seq::SliceRandom;
            tracks.shuffle(&mut rand::rng());
        }
        tracks.insert(0, current.clone());
        if self.settings.confirm_queue && !self.settings.queue.upcoming.is_empty() {
            self.confirmation = Some(Confirmation::ReplaceLibraryQueue { tracks });
        } else {
            self.replace_library_queue(tracks);
        }
    }

    pub(super) fn replace_library_queue(&mut self, tracks: Vec<Track>) {
        self.settings.queue.upcoming = tracks;
        self.next(false);
    }

    pub(super) fn replace_queue(&mut self, tracks: Vec<Track>, shuffle: bool) {
        self.settings.queue.upcoming = tracks;
        self.settings.shuffle = shuffle;
        if shuffle {
            self.settings.queue.shuffle();
        }
        self.next(false);
    }

    pub(super) fn refresh_lyrics(&mut self) {
        self.lyrics_id += 1;
        self.lyrics = None;
        let track = self
            .settings
            .queue
            .current
            .clone()
            .filter(|_| self.lyrics_open);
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
        self.refresh_lyrics();
    }

    pub(super) fn toggle_queue_panel(&mut self) {
        self.queue_panel_open = !self.queue_panel_open;
        if self.queue_panel_open && self.lyrics_open {
            self.toggle_lyrics();
        }
    }

    pub(super) fn connection_message(&self) -> &'static str {
        match &self.connection {
            Connection::Connecting(message) => message,
            Connection::Ready {
                catalog_error: Some(error),
                ..
            } => error.message(),
            Connection::Ready { .. } => "Аккаунт Apple Music подключён.",
            Connection::SignedOut { .. } => {
                "Войдите в Apple Music, чтобы слушать музыку с подпиской."
            }
            Connection::Fault(error) => error.message(),
            Connection::ProtectionFailed => {
                "Windows не смогла включить EFS для папки сессии. Выберите доступную папку на локальном диске NTFS."
            }
        }
    }

    pub(super) fn duration(&self) -> u64 {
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
        (self.state.position + elapsed).min(self.duration())
    }

    pub(super) fn effective_volume(&self) -> f32 {
        if self.muted {
            0.0
        } else {
            self.settings.volume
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

    pub(super) fn clear_queue(&mut self) {
        self.settings.queue.upcoming.clear();
        self.changed();
    }

    pub(super) fn update_presence(&self) {
        let Some(engine) = &self.engine else { return };
        let id = self.settings.discord_id.trim();
        let song = (self.settings.discord_enabled
            && valid_application_id(id)
            && self.state.status == Playback::Playing)
            .then_some(self.settings.queue.current.as_ref())
            .flatten();
        let playback_ms = song.and_then(|_| {
            let duration = self.duration();
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .ok()?;
            let start = (now.as_millis() as u64).saturating_sub(self.position());
            (duration > 0).then_some((start, start.saturating_add(duration)))
        });
        engine
            .presence
            .send_if_modified(|previous| match (previous.as_ref(), song) {
                (None, None) => false,
                (Some(old), Some(track)) if old.matches_playback(id, track, playback_ms) => false,
                _ => {
                    *previous = song.map(|track| Presence {
                        application_id: id.to_owned(),
                        title: track.title.clone(),
                        artist: track.artist.clone(),
                        album: track.album.clone(),
                        track_id: track.id.clone(),
                        artwork: track
                            .art
                            .as_deref()
                            .and_then(|template| crate::catalog::artwork_url(template, 256))
                            .map(|url| url.to_string()),
                        url: track.url.clone(),
                        playback_ms,
                    });
                    true
                }
            });
    }
    pub(super) fn open_section(&mut self, artist: Collection, section: ArtistSection) {
        self.remember_view();
        self.collection = Some(artist);
        self.view = View::ArtistSection(section);
        self.refresh();
    }

    pub(super) fn seek_to(&mut self, position: u64) {
        self.youtube.suppress_resume();
        let position = position.min(self.duration());
        self.state.position = position;
        self.synced = Instant::now();
        self.send(Command::Seek {
            position,
            quality: self.settings.quality,
        });
    }

    pub(super) fn seek_from_lyrics(&mut self, position: u64) {
        match self.state.status {
            Playback::Playing | Playback::Paused => self.seek_to(position),
            Playback::Buffering => self.deferred_lyric_seek = Some(position),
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

    pub(super) fn toggle_shuffle(&mut self) {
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
}
