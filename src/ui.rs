use crate::{
    art::{Art, Key},
    catalog::{
        ApiError, ArtistSection, Collection, FavoriteKey, FavoriteTarget, Page, Storefront,
        ViewQuery,
    },
    discord,
    engine::{Command, Connection, Engine, Event},
    login::Login,
    lyrics::{Lyrics, LyricsContent, LyricsError, SpicyMode},
    model::{EndGate, Playback, Quality, Repeat, Settings, StartPage, State, Track},
    motion,
    skin::{self, Icon, Palette, icon_button},
};
use eframe::egui::{
    self, Color32, Context, Frame, Layout, Margin, RichText, TextureHandle, Ui, vec2,
};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

mod controls;
mod preferences;

use controls::{Confirmation, PlayerAction};
use preferences::Category;

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Browse,
    Search,
    ForYou,
    Library,
    Favorites,
    Queue,
    Recent,
    Settings,
    Collection,
    ArtistSection(ArtistSection),
}

impl View {
    fn title(self) -> &'static str {
        match self {
            Self::Browse => "Обзор",
            Self::Search => "Поиск",
            Self::ForYou => "Главная",
            Self::Library => "Медиатека",
            Self::Favorites => "Избранное",
            Self::Queue => "Очередь",
            Self::Recent => "Недавно слушали",
            Self::Settings => "Настройки",
            Self::Collection => "Подборка",
            Self::ArtistSection(section) => section.title(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LibraryTab {
    Songs,
    Artists,
    Albums,
    Playlists,
}
enum TrackAction {
    Play,
    Next,
    Queue,
    Favorite,
    Artist,
    Album,
    Copy,
    Jump(usize),
    Remove(usize),
}

struct Location {
    view: View,
    collection: Option<Collection>,
    library_tab: LibraryTab,
    query: String,
    search_library: bool,
}

struct Cover {
    texture: Option<TextureHandle>,
    accent: Option<[u8; 3]>,
    used: Instant,
    retry: Instant,
    loaded_at: Option<Instant>,
}

struct CoverMotion {
    url: String,
    clip: Option<motion::Clip>,
    texture: Option<TextureHandle>,
    frame: Option<usize>,
    last_visible: Instant,
    elapsed_ms: u64,
    retry: Instant,
}

pub struct Juniper {
    engine: Option<Engine>,
    connection: Connection,
    settings: Settings,
    file: PathBuf,
    dirty: Option<Instant>,
    view: View,
    navigation: Vec<Location>,
    forward: Vec<Location>,
    query: String,
    focus_search: bool,
    search_library: bool,
    collection: Option<Collection>,
    request: u64,
    page: Option<Result<Arc<Page>, ApiError>>,
    stores: Vec<Storefront>,
    stores_error: Option<ApiError>,
    library_tab: LibraryTab,
    favorite_pending: bool,
    /// Apple Music favorites as last reported, with this session's confirmed changes.
    favorites: HashSet<FavoriteKey>,
    notice: Option<(&'static str, Instant)>,
    generation: u64,
    end_gate: EndGate,
    logged_playback: Option<u64>,
    state: State,
    synced: Instant,
    seek: Option<f64>,
    quality_info: bool,
    covers: HashMap<Key, Cover>,
    cover_motion: Option<CoverMotion>,
    artist_info: bool,
    appearance: Option<(bool, [u8; 3], bool, bool)>,
    motion_allowed: bool,
    preferences: Category,
    settings_query: String,
    confirmation: Option<Confirmation>,
    allow_close: bool,
    fullscreen: bool,
    muted: bool,
    queue_panel_open: bool,
    show_history: bool,
    login: Login,
    lyrics_open: bool,
    lyrics_id: u64,
    lyrics: Option<Result<Arc<Lyrics>, LyricsError>>,
    lyrics_cache: HashMap<(String, String), (Instant, Arc<Lyrics>)>,
    lyric_focus: Option<usize>,
}

impl Juniper {
    pub fn new(cc: &eframe::CreationContext<'_>, settings: Settings, file: PathBuf) -> Self {
        skin::install_fonts(&cc.egui_ctx);
        cc.egui_ctx.set_theme(skin::theme(settings.appearance));
        let context = cc.egui_ctx.clone();
        let engine = Engine::start(move || context.request_repaint()).ok();
        if let Some(engine) = &engine {
            engine.send(Command::Connect(
                settings.core.clone(),
                settings.volume,
                settings.prewarm,
            ));
        }
        Self::from_settings(settings, file, engine)
    }

    fn from_settings(settings: Settings, file: PathBuf, engine: Option<Engine>) -> Self {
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
            file,
            dirty: None,
            view,
            navigation: Vec::new(),
            forward: Vec::new(),
            query: String::new(),
            focus_search: false,
            search_library: false,
            collection: None,
            request: 0,
            page: None,
            stores: vec![],
            stores_error: None,
            library_tab: LibraryTab::Songs,
            favorite_pending: false,
            favorites: HashSet::new(),
            notice: None,
            generation: 0,
            end_gate: EndGate::default(),
            logged_playback: None,
            state: State::default(),
            synced: Instant::now(),
            seek: None,
            quality_info: false,
            covers: HashMap::new(),
            cover_motion: None,
            artist_info: false,
            appearance: None,
            motion_allowed: skin::system_allows_animations(),
            preferences: Category::General,
            settings_query: String::new(),
            confirmation: None,
            allow_close: false,
            fullscreen: false,
            muted: false,
            queue_panel_open: false,
            show_history: false,
            login: Login::default(),
            lyrics_open: false,
            lyrics_id: 0,
            lyrics: None,
            lyrics_cache: HashMap::new(),
            lyric_focus: None,
        }
    }

    fn send(&self, command: Command) {
        if let Some(engine) = &self.engine {
            engine.send(command);
        }
    }

    fn events(&mut self, ctx: &Context) {
        while let Some(event) = self
            .engine
            .as_ref()
            .and_then(|engine| engine.events.try_recv().ok())
        {
            match event {
                Event::Connection(connection) => {
                    if let Connection::Fault(error) = connection {
                        self.login.finish(Err(error.message()));
                    }
                    let loaded = self.has_catalog();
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
                        self.favorites.clear();
                    }
                    if self.has_catalog() && !loaded {
                        self.send(Command::Storefronts);
                        self.send(Command::FavoriteIds(self.settings.favorites_playlist.clone()));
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
                        continue;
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
                    self.page = Some(result);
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
                    if state.status == Playback::Playing && self.logged_playback != Some(generation)
                    {
                        self.settings.queue.log_playback();
                        self.logged_playback = Some(generation);
                        self.changed();
                    }
                    self.state = state;
                    self.synced = Instant::now();
                    if self.end_gate.consume(generation, self.state.status) {
                        self.next(true);
                    }
                }
                Event::PlayFailed(generation, message) if generation == self.generation => {
                    self.state.status = Playback::Error;
                    self.notice(message);
                }
                Event::Artwork(key, art) => self.receive_cover(ctx, key, art),
                Event::Motion(url, clip) => {
                    if let Some(cover) = self.cover_motion.as_mut().filter(|cover| cover.url == url)
                    {
                        cover.clip = clip;
                    }
                }

                Event::Favorite(key, wanted, result) => {
                    self.favorite_pending = false;
                    match result {
                        Ok(changed) => {
                            for key in [key, changed] {
                                if wanted {
                                    self.favorites.insert(key);
                                } else {
                                    self.favorites.remove(&key);
                                }
                            }
                            self.notice(if wanted {
                                "Добавлено в избранное Apple Music."
                            } else {
                                "Удалено из избранного Apple Music."
                            });
                        }
                        Err(error) => self.notice(error.message()),
                    }
                    if self.view == View::Favorites {
                        self.refresh();
                    }
                }
                Event::FavoriteIds(ids) => self.favorites = ids,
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
    }

    fn notice(&mut self, text: &'static str) {
        self.notice = Some((text, Instant::now()));
    }

    fn has_catalog(&self) -> bool {
        matches!(self.connection, Connection::Ready { store: Some(_), .. })
    }

    fn refresh(&mut self) {
        self.request += 1;
        self.page = None;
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
            View::Favorites => Some(ViewQuery::Favorites(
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
        self.send(Command::Page(
            self.request,
            query.filter(|_| self.has_catalog()),
        ));
    }

    fn navigate(&mut self, target: View) {
        if target != self.view {
            self.remember_view();
            self.view = target;
            self.artist_info = false;
            self.refresh();
        }
    }

    fn open_collection(&mut self, collection: Collection) {
        self.remember_view();
        self.collection = Some(collection);
        self.view = View::Collection;
        self.artist_info = false;
        self.refresh();
    }

    fn open_artist_for(&mut self, track: &Track) {
        self.open_track_collection(track, "artist-of-song", &track.artist);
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
            name_logo: None,
            preview_url: None,
            url: None,
            live: false,
        });
    }

    fn is_favorite(&self, track: &Track) -> bool {
        FavoriteKey::song(track).is_some_and(|key| self.favorites.contains(&key))
            || (self.favorites.is_empty() && track.in_favorites == Some(true))
    }

    fn location(&self) -> Location {
        Location {
            view: self.view,
            collection: self.collection.clone(),
            library_tab: self.library_tab,
            query: self.query.clone(),
            search_library: self.search_library,
        }
    }

    fn restore_location(&mut self, location: Location) {
        self.view = location.view;
        self.collection = location.collection;
        self.library_tab = location.library_tab;
        self.query = location.query;
        self.search_library = location.search_library;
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

    fn go_back(&mut self) {
        if let Some(location) = self.navigation.pop() {
            self.forward.push(self.location());
            self.restore_location(location);
        }
    }

    fn go_forward(&mut self) {
        if let Some(location) = self.forward.pop() {
            self.navigation.push(self.location());
            self.restore_location(location);
        }
    }

    fn open_current_album(&mut self) {
        if let Some(track) = self.settings.queue.current.clone()
            && track.playable()
            && self.has_catalog()
            && !track.album.is_empty()
        {
            self.open_track_collection(&track, "album-of-song", &track.album);
        }
    }

    fn changed(&mut self) {
        self.dirty = Some(Instant::now());
    }

    fn save(&mut self) {
        if self.dirty.take().is_some() && self.settings.save(&self.file).is_err() {
            self.notice("Не удалось сохранить настройки и очередь.");
        }
    }

    fn reconnect(&mut self) {
        self.save();
        self.state = State::default();
        self.seek = None;
        self.stores.clear();
        self.stores_error = None;
        self.favorite_pending = false;
        self.connection = Connection::Connecting("Проверяем Native Core…");
        self.send(Command::Connect(
            self.settings.core.clone(),
            self.effective_volume(),
            self.settings.prewarm,
        ));
    }

    fn playable(&self) -> bool {
        matches!(self.connection, Connection::Ready { .. })
    }

    fn warm(&self, track: Track) {
        if self.settings.prewarm && matches!(self.state.status, Playback::Idle | Playback::Ended) {
            self.send(Command::Warm(track, self.settings.quality));
        }
    }

    fn play(&mut self, track: Track) {
        if !self.playable() {
            self.notice("Подключите Apple Music в настройках.");
            return;
        }
        let track = self.settings.queue.start(track);
        self.launch(track);
    }

    fn launch(&mut self, track: Track) {
        self.generation += 1;
        self.state = State {
            status: Playback::Buffering,
            duration: track.duration,
            ..State::default()
        };
        self.seek = None;
        self.synced = Instant::now();
        if self.lyrics_open {
            self.refresh_lyrics();
        }
        self.changed();
        self.send(Command::Play {
            generation: self.generation,
            track,
            position: 0,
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

    fn toggle(&mut self) {
        if !self.playable() {
            self.notice("Подключите Apple Music в настройках.");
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

    fn next(&mut self, ended: bool) {
        if self.playable()
            && let Some(track) =
                self.settings
                    .queue
                    .next(ended, self.settings.repeat, self.settings.shuffle)
        {
            self.launch(track);
        }
    }

    fn previous(&mut self) {
        if self.playable()
            && let Some(track) = self.settings.queue.previous()
        {
            self.launch(track);
        }
    }

    fn track_action(&mut self, track: &Track, action: TrackAction) {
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
                if self.favorite_pending || !self.has_catalog() || !track.playable() {
                    return;
                }
                self.favorite_pending = true;
                let wanted = !self.is_favorite(track);
                self.send(Command::Favorite(FavoriteTarget::Song(track.clone()), wanted));
            }
            TrackAction::Artist => self.open_artist_for(track),
            TrackAction::Album => self.open_track_collection(track, "album-of-song", &track.album),
            TrackAction::Copy => {}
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

    fn receive_cover(&mut self, ctx: &Context, key: Key, art: Option<Art>) {
        let Some(cover) = self.covers.get_mut(&key) else {
            return;
        };
        if let Some(art) = art {
            cover.texture =
                Some(ctx.load_texture("Apple Music", art.image, egui::TextureOptions::LINEAR));
            cover.accent = art.accent;
            cover.loaded_at = Some(Instant::now());
        } else {
            cover.retry = Instant::now() + Duration::from_secs(35);
        }
        self.prune_covers();
    }

    fn prune_covers(&mut self) {
        while self.covers.len() > 196
            || self
                .covers
                .values()
                .filter_map(|v| v.texture.as_ref())
                .map(TextureHandle::byte_size)
                .sum::<usize>()
                > 32 * 1024 * 1024
        {
            if let Some(key) = self
                .covers
                .iter()
                .min_by_key(|(_, v)| v.used)
                .map(|(key, _)| key.clone())
            {
                self.covers.remove(&key);
            }
        }
    }

    fn cover(&mut self, ui: &Ui, rect: egui::Rect, template: Option<&str>, colors: Palette) {
        self.cover_rounded(ui, rect, template, colors, 8);
    }

    fn cover_rounded(
        &mut self,
        ui: &Ui,
        rect: egui::Rect,
        template: Option<&str>,
        colors: Palette,
        radius: u8,
    ) {
        self.paint_cover(ui, rect, template, colors, radius, None);
    }

    fn paint_cover(
        &mut self,
        ui: &Ui,
        rect: egui::Rect,
        template: Option<&str>,
        colors: Palette,
        radius: u8,
        blur_opacity: Option<f32>,
    ) {
        let blur = blur_opacity.is_some();
        if !ui.is_rect_visible(rect) {
            return;
        }
        let texture = template.and_then(|template| {
            let physical =
                (rect.width().max(rect.height()) * ui.ctx().pixels_per_point()).ceil() as u32;
            let pixels = [64, 128, 256, 384, 512, 768, 1024, 1536]
                .into_iter()
                .find(|size| *size >= physical)
                .unwrap_or(1536);
            let key = Key {
                template: template.to_owned(),
                pixels: if blur { 384 } else { pixels },
                blur,
            };
            let now = Instant::now();
            if let Some(cover) = self.covers.get_mut(&key) {
                cover.used = now;
                if let Some(texture) = &cover.texture {
                    return Some((texture.id(), cover.loaded_at));
                }
                if cover.retry > now {
                    return None;
                }
            }
            if let Some(engine) = &self.engine
                && engine.artwork.try_send(key.clone()).is_ok()
            {
                self.covers.insert(
                    key,
                    Cover {
                        texture: None,
                        accent: None,
                        used: now,
                        retry: now + Duration::from_secs(30),
                        loaded_at: None,
                    },
                );
                self.prune_covers();
            }
            None
        });
        if let Some((texture, loaded)) = texture {
            let duration = if self.motion_allowed && self.settings.animations {
                0.15
            } else {
                0.0
            };
            let t = loaded.map_or(1.0, |loaded| {
                (loaded.elapsed().as_secs_f32() / duration).clamp(0.0, 1.0)
            });
            if duration > 0.0 && t < 1.0 {
                if !blur {
                    ui.painter().rect_filled(rect, radius, colors.tile);
                }
                ui.ctx().request_repaint_after(Duration::from_millis(16));
            }
            let opacity = if duration == 0.0 {
                1.0
            } else {
                1.0 - (1.0 - t).powi(3)
            };
            let ratio = rect.width() / rect.height();
            let cx = 0.5;
            let cy = if ratio <= 1.0 { 0.5 } else { 0.40 };
            let w = ratio.min(1.0);
            let h = (1.0 / ratio).min(1.0);
            let left = (cx - w * 0.5).clamp(0., 1. - w);
            let top = (cy - h * 0.5).clamp(0., 1. - h);
            let uv = egui::Rect::from_min_max(egui::pos2(left, top), egui::pos2(left + w, top + h));
            egui::Image::new((texture, rect.size()))
                .uv(uv)
                .corner_radius(radius)
                .tint(Color32::WHITE.gamma_multiply(opacity * blur_opacity.unwrap_or(1.0)))
                .paint_at(ui, rect);
        } else if !blur {
            ui.painter().rect_filled(rect, radius, colors.tile);
            Icon::Note.paint(
                ui,
                rect.center(),
                (rect.width() * 0.43).clamp(13.0, 45.0),
                colors.dim,
            );
        }
    }

    fn motion_cover(&mut self, ui: &Ui, rect: egui::Rect, url: &str, radius: u8) -> bool {
        if !self.settings.animations || !self.motion_allowed || !ui.is_rect_visible(rect) {
            return false;
        }

        let focused = ui.ctx().input(|input| input.focused);
        let now = Instant::now();
        if self
            .cover_motion
            .as_ref()
            .is_none_or(|cover| cover.url != url || (cover.clip.is_none() && cover.retry <= now))
        {
            if !focused {
                return false;
            }
            let Some(engine) = &self.engine else {
                return false;
            };
            if engine.motion.try_send(url.to_owned()).is_ok() {
                self.cover_motion = Some(CoverMotion {
                    url: url.to_owned(),
                    clip: None,
                    texture: None,
                    frame: None,
                    last_visible: now,
                    elapsed_ms: 0,
                    retry: now + Duration::from_secs(45),
                });
            }
            return false;
        }

        let Some(cover) = self.cover_motion.as_mut() else {
            return false;
        };
        let Some(clip) = &cover.clip else {
            return false;
        };
        let elapsed = now.saturating_duration_since(cover.last_visible);
        if focused && elapsed < Duration::from_millis(350) {
            cover.elapsed_ms += elapsed.as_millis() as u64;
        }
        cover.last_visible = now;
        let frame = (cover.elapsed_ms / motion::FRAME_MS) as usize % clip.frames.len();
        let image = &clip.frames[frame];
        let image_ratio = image.size[0] as f32 / image.size[1] as f32;
        let ratio = rect.width() / rect.height() / image_ratio;
        if cover.frame != Some(frame) {
            let data = egui::ImageData::Color(image.clone());
            if let Some(texture) = cover.texture.as_mut() {
                texture.set(data, egui::TextureOptions::LINEAR);
            } else {
                cover.texture = Some(ui.ctx().load_texture(
                    "motion-artwork",
                    data,
                    egui::TextureOptions::LINEAR,
                ));
            }
            cover.frame = Some(frame);
        }
        let Some(texture) = &cover.texture else {
            return false;
        };
        let uv = egui::Rect::from_center_size(
            egui::pos2(0.5, 0.5),
            vec2(ratio.min(1.), (1. / ratio).min(1.)),
        );
        egui::Image::new((texture.id(), rect.size()))
            .uv(uv)
            .corner_radius(radius)
            .paint_at(ui, rect);
        if focused {
            let until_next = motion::FRAME_MS - cover.elapsed_ms % motion::FRAME_MS;
            ui.ctx()
                .request_repaint_after(Duration::from_millis(until_next.max(12)));
        }
        true
    }

    fn rail(&mut self, ctx: &Context, p: Palette) {
        const COMPACT: f32 = 58.0;
        const COLLAPSE_BELOW: f32 = 128.0;
        let panel_id = egui::Id::new("rail");
        let max_width = (ctx.screen_rect().width() - 475.0).clamp(COLLAPSE_BELOW, 330.0);
        let canonical = if self.settings.collapsed {
            COMPACT
        } else {
            self.settings.sidebar_width.min(max_width)
        };
        let mut toggle = None;
        let panel = egui::SidePanel::left(panel_id)
            .resizable(true)
            .default_width(canonical)
            .width_range(COMPACT..=max_width)
            .frame(
                Frame::new()
                    .fill(p.rail)
                    .inner_margin(Margin::symmetric(4, 5)),
            )
            .show(ctx, |ui| {
                if icon_button(ui, p, Icon::Back, "Назад", vec2(37., 35.), false).clicked() {
                    self.go_back();
                }
                let collapsed = ui.available_width() + 8.0 < COLLAPSE_BELOW;
                let menu = ui
                    .horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        let size = vec2(if collapsed { 23.0 } else { 37.0 }, 32.0);
                        if icon_button(ui, p, Icon::Panel, "Размер бокового меню", size, false)
                            .clicked()
                        {
                            toggle = Some(!collapsed);
                        }
                        icon_button(ui, p, Icon::More, "Команды плеера", size, false)
                    })
                    .inner;
                let popup = menu.id.with("player-menu");
                if menu.clicked() {
                    ui.memory_mut(|memory| memory.toggle_popup(popup));
                }
                ui.scope(|ui| {
                    ui.visuals_mut().window_fill = p.tile;
                    egui::popup_below_widget(
                        ui,
                        popup,
                        &menu,
                        egui::PopupCloseBehavior::CloseOnClickOutside,
                        |ui| self.player_menu(ui),
                    );
                });
                ui.add_space(3.0);
                if !collapsed {
                    self.search_field(ui, p, true);
                    ui.add_space(7.);
                }
                for (view, icon) in [
                    (View::Search, Icon::Search),
                    (View::ForYou, Icon::Home),
                    (View::Browse, Icon::Browse),
                    (View::Library, Icon::Library),
                    (View::Favorites, Icon::Heart),
                    (View::Queue, Icon::List),
                ] {
                    if view == View::Search && !collapsed {
                        continue;
                    }
                    let width = ui.available_width();
                    let (rect, response) =
                        ui.allocate_exact_size(vec2(width, 34.0), egui::Sense::click());
                    let selected = self.view == view;
                    response.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, view.title())
                    });
                    if selected || response.hovered() || response.has_focus() {
                        ui.painter().rect_filled(rect, 4, p.tile);
                        if selected {
                            let marker = egui::Rect::from_min_size(
                                rect.left_center() - vec2(1., 8.),
                                vec2(3., 16.),
                            );
                            ui.painter().rect_filled(marker, 2, p.accent);
                        }
                    }
                    if response.has_focus() {
                        ui.painter().rect_stroke(
                            rect,
                            8,
                            egui::Stroke::new(1.2_f32, p.accent),
                            egui::StrokeKind::Inside,
                        );
                    }
                    let ink = if selected { p.accent } else { p.text };
                    Icon::paint(icon, ui, rect.left_center() + vec2(18.0, 0.0), 18.0, ink);
                    if !collapsed {
                        ui.painter().text(
                            rect.left_center() + vec2(36.0, 0.0),
                            egui::Align2::LEFT_CENTER,
                            view.title(),
                            egui::FontId::proportional(14.0),
                            ink,
                        );
                    }
                    let response = if collapsed {
                        response.on_hover_text(view.title())
                    } else {
                        response
                    };
                    if response.clicked() {
                        self.navigate(view);
                        if view == View::Search {
                            self.focus_search = true;
                        }
                    }
                }

                ui.with_layout(Layout::bottom_up(egui::Align::Min), |ui| {
                    if collapsed {
                        if icon_button(ui, p, Icon::Settings, "Настройки", vec2(37., 34.), false)
                            .clicked()
                        {
                            self.navigate(View::Settings);
                        }
                    } else if ui.button("Настройки").clicked() {
                        self.navigate(View::Settings);
                    }
                });
            });
        let resize = ctx.read_response(panel_id.with("__resize"));
        if toggle.is_none() && resize.as_ref().is_some_and(egui::Response::drag_stopped) {
            let width = panel.response.rect.width();
            self.settings.collapsed = width < COLLAPSE_BELOW;
            if self.settings.collapsed {
                toggle = Some(true);
            } else {
                self.settings.sidebar_width = width.clamp(COLLAPSE_BELOW, max_width);
            }
            self.changed();
        }
        if let Some(collapsed) = toggle {
            self.settings.collapsed = collapsed;
            self.changed();
            if let Some(mut panel) = egui::containers::panel::PanelState::load(ctx, panel_id) {
                let width = if collapsed {
                    COMPACT
                } else {
                    self.settings.sidebar_width.min(max_width)
                };
                panel.rect.max.x = panel.rect.min.x + width;
                ctx.data_mut(|data| data.insert_persisted(panel_id, panel));
                ctx.request_repaint();
            }
        }
    }

    fn heading(&mut self, ui: &mut Ui, p: Palette) {
        if self.view == View::Collection {
            return;
        }
        if self.view == View::ForYou {
            ui.add_space(10.0);
        }
        let title = self.view.title();
        ui.horizontal(|ui| {
            let available = ui.available_width();
            if self.view == View::Browse {
                let width = (available - 174.0).max(76.0);
                ui.add_sized(
                    [width, 45.0],
                    egui::Label::new(skin::heading(title, 34.0)).truncate(),
                );
                ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                    self.storefront_picker(ui)
                });
            } else {
                ui.add(egui::Label::new(skin::heading(title, 34.0)).truncate());
            }
        });
        if self.view == View::Search {
            if self.settings.collapsed {
                self.search_field(ui, p, false);
                ui.add_space(7.);
            }
            ui.horizontal_wrapped(|ui| {
                let last_scope = self.search_library;
                ui.selectable_value(&mut self.search_library, false, "Apple Music");
                ui.selectable_value(&mut self.search_library, true, "Моя медиатека");
                if self.search_library != last_scope {
                    self.refresh();
                }
            });
        }
        if self.view == View::Library {
            ui.horizontal(|ui| {
                let mut changed = false;
                for (tab, label) in [
                    (LibraryTab::Songs, "Песни"),
                    (LibraryTab::Artists, "Исполнители"),
                    (LibraryTab::Albums, "Альбомы"),
                    (LibraryTab::Playlists, "Плейлисты"),
                ] {
                    changed |= ui
                        .selectable_value(&mut self.library_tab, tab, label)
                        .changed();
                }
                if changed {
                    self.refresh();
                }
            });
        }
        ui.add_space(11.0);
        ui.add_space(4.0);
        if let Some((message, _)) = self.notice {
            ui.label(RichText::new(message).color(p.accent));
        }
    }

    fn search_field(&mut self, ui: &mut Ui, p: Palette, sidebar: bool) {
        ui.horizontal(|ui| {
            let reserved = if self.query.is_empty() { 0. } else { 35. };
            let width = (ui.available_width() - reserved).clamp(74., 465.);
            let hint = if sidebar {
                "Поиск"
            } else {
                "Песни, альбомы, артисты"
            };
            let input = skin::field(
                ui,
                p,
                egui::TextEdit::singleline(&mut self.query)
                    .id_source("catalog-search")
                    .hint_text(RichText::new(hint).color(p.dim))
                    .char_limit(200),
                width,
                true,
            );
            let clear = !self.query.is_empty()
                && icon_button(ui, p, Icon::Close, "Очистить поиск", vec2(27., 28.), false)
                    .clicked();
            if clear {
                self.query.clear();
            }
            if clear || std::mem::take(&mut self.focus_search) {
                input.request_focus();
            }
            if input.has_focus() && self.view != View::Search {
                self.navigate(View::Search);
            } else if input.changed() || clear {
                self.refresh();
            }
        });
    }

    fn storefront_picker(&mut self, ui: &mut Ui) {
        let label = self
            .stores
            .iter()
            .find(|store| store.id == self.settings.region)
            .map_or("Регион аккаунта", |store| store.name.as_str())
            .to_owned();
        egui::ComboBox::from_id_salt("storefront")
            .selected_text(label)
            .width(ui.available_width().min(169.0))
            .truncate()
            .height(400.0)
            .show_ui(ui, |ui| {
                let mut changed = ui
                    .selectable_value(&mut self.settings.region, String::new(), "Регион аккаунта")
                    .changed();
                for store in &self.stores {
                    changed |= ui
                        .selectable_value(&mut self.settings.region, store.id.clone(), &store.name)
                        .changed();
                }
                if let Some(error) = self.stores_error {
                    ui.label(error.message());
                    if ui.button("Повторить").clicked() {
                        self.send(Command::Storefronts);
                    }
                }
                if changed {
                    self.changed();
                    self.refresh();
                }
            });
    }

    fn content(&mut self, ui: &mut Ui, p: Palette) {
        match self.view {
            View::Queue => {
                self.queue(ui, p);
                return;
            }
            View::Search if self.query.trim().is_empty() => {
                self.empty(
                    ui,
                    p,
                    "Введите название песни, альбома или имя исполнителя.",
                );
                return;
            }
            _ => {}
        }

        match self.page.clone() {
            Some(Ok(page)) if page.empty() && self.view != View::Collection => {
                let text = if self.view == View::Search {
                    "По этому запросу ничего не найдено."
                } else {
                    "В этом разделе пока нет музыки."
                };
                self.empty(ui, p, text);
            }
            Some(Ok(page)) => {
                if self.view == View::ForYou {
                    self.home(ui, p, &page);
                    return;
                }
                if self.view == View::Collection {
                    if page.collection.as_ref().is_some_and(|artist| {
                        matches!(artist.kind.as_str(), "artists" | "library-artists")
                    }) {
                        self.artist_page(ui, p, &page);
                        return;
                    }
                    self.collection_header(ui, p, &page);
                }
                if (self.view == View::Library && self.library_tab == LibraryTab::Songs)
                    || self.view == View::Favorites
                {
                    if let Some(group) = page.groups.first() {
                        self.library_table(ui, p, &group.tracks);
                    }
                    return;
                }
                for (index, group) in page.groups.iter().enumerate() {
                    if self.view == View::Library
                        && ((self.library_tab == LibraryTab::Albums && index != 0)
                            || (self.library_tab == LibraryTab::Playlists && index != 1))
                    {
                        continue;
                    }
                    ui.push_id(("catalog-group", index), |ui| {
                        if !group.tracks.is_empty() || !group.collections.is_empty() {
                            if self.view != View::Recent
                                && (self.view != View::Collection || group.tracks.is_empty())
                            {
                                ui.label(skin::heading(&group.title, 19.));
                            }
                            if !group.collections.is_empty() {
                                self.cards(ui, p, &group.collections);
                            }
                            if !group.tracks.is_empty() {
                                if self.view == View::Search {
                                    self.search_songs(ui, p, &group.tracks);
                                } else {
                                    self.tracks(ui, p, &group.tracks, false);
                                }
                                if self.view == View::Collection
                                    && let Some(item) = &page.collection
                                    && item.kind.contains("albums")
                                {
                                    let total =
                                        group.tracks.iter().map(|t| t.duration).sum::<u64>()
                                            / 60_000;
                                    ui.add_space(16.);
                                    for text in [
                                        item.release_date.clone(),
                                        format!("{} треков · {total} мин", group.tracks.len()),
                                        item.copyright.clone(),
                                    ] {
                                        if !text.is_empty() {
                                            ui.label(RichText::new(text).size(12.).color(p.dim));
                                        }
                                    }
                                }
                            }
                            ui.add_space(20.0);
                        }
                    });
                }
            }
            Some(Err(error)) => {
                self.empty(ui, p, error.message());
                if ui.button("Повторить").clicked() {
                    self.refresh();
                }
            }
            None if self.has_catalog() => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Загружаем музыку…");
                });
            }
            None => {
                let message = self.connection_message();
                self.empty(ui, p, message);
                if matches!(self.connection, Connection::Connecting(_)) {
                    ui.spinner();
                } else if ui.button("Подключение Apple Music").clicked() {
                    self.navigate(View::Settings);
                }
            }
        }
    }

    fn empty(&self, ui: &mut Ui, p: Palette, text: &str) {
        ui.add_space(17.0);
        ui.label(RichText::new(text).size(15.0).color(p.dim));
        ui.add_space(6.0);
    }

    fn search_songs(&mut self, ui: &mut Ui, p: Palette, tracks: &[Track]) {
        let gap = 12.;
        let available = ui.available_width();
        let columns = ((available + gap) / 260.).floor().clamp(1., 3.) as usize;
        let width = (available - gap * (columns - 1) as f32) / columns as f32;
        for (row, items) in tracks.chunks(columns).enumerate() {
            ui.push_id(row, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    for track in items {
                        let sense = if track.playable() && self.playable() {
                            egui::Sense::click()
                        } else {
                            egui::Sense::hover()
                        };
                        let (rect, response) = ui.allocate_exact_size(vec2(width, 79.), sense);
                        response.widget_info(|| {
                            egui::WidgetInfo::labeled(
                                egui::WidgetType::Button,
                                sense.senses_click(),
                                &track.title,
                            )
                        });
                        let highlighted = response.hovered() || response.has_focus();
                        ui.painter().rect_filled(
                            rect,
                            9,
                            if highlighted { p.tile } else { p.rail },
                        );
                        if response.has_focus() {
                            ui.painter().rect_stroke(
                                rect,
                                9,
                                egui::Stroke::new(1_f32, p.accent),
                                egui::StrokeKind::Inside,
                            );
                        }
                        let art =
                            egui::Rect::from_min_size(rect.min + vec2(9., 9.), vec2(61., 61.));
                        self.cover_rounded(ui, art, track.art.as_deref(), p, 5);
                        let x = art.right() + 11.;
                        let space = (rect.right() - x - 8.).max(8.);
                        name_at(
                            ui,
                            egui::pos2(x, rect.top() + 21.),
                            space,
                            &track.title,
                            14.,
                            p.text,
                        );
                        name_at(
                            ui,
                            egui::pos2(x, rect.top() + 43.),
                            space,
                            &track.artist,
                            12.,
                            p.dim,
                        );
                        if response.clicked() {
                            self.play(track.clone());
                        }
                        response.context_menu(|ui| self.track_menu(ui, track, None));
                    }
                });
                ui.add_space(5.);
            });
        }
    }

    fn gallery_columns(&self, width: f32, gap: f32, videos: bool) -> usize {
        if videos {
            (((width + gap) / 253.).floor() as usize).clamp(1, 3)
        } else if matches!(self.view, View::Collection | View::ForYou) {
            if self.view == View::ForYou && width >= 1050. {
                5
            } else if width >= 850. {
                4
            } else if width >= 590. {
                3
            } else {
                2
            }
        } else {
            (((width + gap) / if self.settings.compact { 140. } else { 164. }).floor() as usize)
                .max(2)
        }
    }

    fn cards(&mut self, ui: &mut Ui, p: Palette, list: &[Collection]) {
        let width = ui.available_width().max(60.0);
        let gap = if self.view == View::ForYou { 20. } else { 12. };
        let videos = list.first().is_some_and(|item| item.kind == "music-videos");
        let columns = self.gallery_columns(width, gap, videos);
        let size = ((width - gap * (columns - 1) as f32) / columns as f32).min(if videos {
            376.
        } else {
            246.
        });
        let cover_height = if videos { size * 9. / 16. } else { size };
        let height = cover_height + 48.0;
        virtual_rows(ui, list.len().div_ceil(columns), height, |ui, row| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for item in &list[row * columns..(row * columns + columns).min(list.len())] {
                    let enabled = !videos || item.url.is_some();
                    let sense = if enabled {
                        egui::Sense::click()
                    } else {
                        egui::Sense::hover()
                    };
                    let (rect, response) = ui.allocate_exact_size(vec2(size, height), sense);
                    response.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, &item.name)
                    });
                    if response.hovered() || response.has_focus() {
                        ui.painter().rect_filled(rect.expand(3.0), 8, p.selected());
                    }
                    let cover = egui::Rect::from_min_size(rect.min, vec2(size, cover_height));
                    let radius = if item.kind == "artists" {
                        (size * 0.5).ceil() as u8
                    } else {
                        8
                    };
                    self.cover_rounded(ui, cover, item.art.as_deref(), p, radius);
                    name_at(
                        ui,
                        rect.left_top() + vec2(0.0, cover_height + 10.0),
                        size,
                        &item.name,
                        14.0,
                        p.text,
                    );
                    name_at(
                        ui,
                        rect.left_top() + vec2(0.0, cover_height + 29.0),
                        size,
                        if videos
                            || matches!(
                                self.view,
                                View::ArtistSection(ArtistSection::Albums | ArtistSection::Singles)
                            )
                            || (self.view == View::Collection
                                && self
                                    .collection
                                    .as_ref()
                                    .is_some_and(|artist| artist.kind.starts_with("artist")))
                        {
                            &item.year
                        } else {
                            &item.artist
                        },
                        12.0,
                        p.dim,
                    );
                    if response.clicked() {
                        if videos {
                            if let Some(url) = &item.url {
                                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                            }
                        } else {
                            self.open_collection(item.clone());
                        }
                    }
                    if item.kind == "library-playlists" {
                        response.clone().context_menu(|ui| {
                            if ui.button("Использовать как плейлист избранного").clicked()
                            {
                                self.settings.favorites_playlist.clone_from(&item.id);
                                self.changed();
                                self.notice("Плейлист выбран для экрана избранного.");
                                ui.close_menu();
                            }
                        });
                    }
                    response.on_hover_text(&item.name);
                }
            });
        });
    }

    fn tracks(&mut self, ui: &mut Ui, p: Palette, list: &[Track], queue: bool) {
        let album = self.view == View::Collection
            && self
                .collection
                .as_ref()
                .is_some_and(|item| item.kind.contains("albums"));
        let height = if self.settings.compact || album {
            39.0
        } else {
            53.0
        };
        virtual_rows(ui, list.len(), height, |ui, index| {
            self.track_row(ui, p, &list[index], index, queue, height)
        });
    }

    fn track_row(
        &mut self,
        ui: &mut Ui,
        p: Palette,
        track: &Track,
        index: usize,
        queue: bool,
        height: f32,
    ) {
        let (rect, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), height), egui::Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, track.playable(), &track.title)
        });
        let current = self
            .settings
            .queue
            .current
            .as_ref()
            .is_some_and(|current| track.same_song(current));
        if current || response.hovered() || response.has_focus() {
            ui.painter().rect_filled(rect, 8, p.selected());
        } else {
            ui.painter().line_segment(
                [rect.left_bottom(), rect.right_bottom()],
                egui::Stroke::new(0.65_f32, p.line),
            );
        }
        if response.has_focus() {
            ui.painter().rect_stroke(
                rect,
                8,
                egui::Stroke::new(1.2_f32, p.accent),
                egui::StrokeKind::Inside,
            );
        }
        let album_row = self.view == View::Collection
            && self
                .collection
                .as_ref()
                .is_some_and(|c| c.kind.contains("albums"));
        let art = if album_row { 23.0 } else { height - 12.0 };
        let cover =
            egui::Rect::from_min_size(rect.left_center() + vec2(7.0, -art / 2.0), vec2(art, art));
        if album_row {
            name_at(
                ui,
                egui::pos2(cover.left(), rect.center().y - 8.0),
                cover.width(),
                &(index + 1).to_string(),
                13.0,
                p.dim,
            );
        } else {
            self.cover(ui, cover, track.art.as_deref(), p);
        }
        let start = cover.right() + 11.0;
        let meta = !album_row && rect.width() > 600.0;
        let menu =
            egui::Rect::from_center_size(rect.right_center() - vec2(19.0, 0.0), vec2(32.0, 34.0));
        let more = ui
            .put(menu, egui::Button::new("···").frame(false))
            .on_hover_text("Действия с треком");
        let time_x = menu.left() - 55.0;
        let album_x = if meta {
            time_x - rect.width() * 0.25
        } else {
            time_x
        };
        let title_width = (album_x - start - 10.0).max(20.0);
        name_at(
            ui,
            egui::pos2(start, rect.center().y - if album_row { 8.0 } else { 17.0 }),
            title_width,
            &track.title,
            14.0,
            if current { p.accent } else { p.text },
        );
        if !album_row {
            name_at(
                ui,
                egui::pos2(start, rect.center().y + 2.0),
                title_width,
                &track.artist,
                12.0,
                p.dim,
            );
        }
        if meta {
            name_at(
                ui,
                egui::pos2(album_x, rect.center().y - 8.0),
                time_x - album_x - 10.0,
                &track.album,
                13.0,
                p.dim,
            );
        }
        if track.duration > 0 {
            name_at(
                ui,
                egui::pos2(time_x, rect.center().y - 8.0),
                49.0,
                &time_text(track.duration),
                12.0,
                p.dim,
            );
        }
        let action = if response.double_clicked()
            || (response.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
        {
            track.playable().then_some(if queue {
                TrackAction::Jump(index)
            } else {
                TrackAction::Play
            })
        } else {
            None
        };
        if let Some(action) = action {
            self.track_action(track, action);
        }
        response
            .clone()
            .context_menu(|ui| self.track_menu(ui, track, queue.then_some(index)));
        let popup = more.id.with("track-actions");
        if more.clicked() {
            ui.memory_mut(|memory| memory.toggle_popup(popup));
        }
        egui::popup_below_widget(
            ui,
            popup,
            &more,
            egui::PopupCloseBehavior::CloseOnClickOutside,
            |ui| self.track_menu(ui, track, queue.then_some(index)),
        );
        if track.playable() {
            response.on_hover_text(format!("{}\n{}", track.title, track.artist));
        } else {
            response.on_hover_text("У этого трека медиатеки нет доступного каталожного ID.");
        }
    }

    fn library_table(&mut self, ui: &mut Ui, p: Palette, list: &[Track]) {
        let width = ui.available_width();
        let wide = width >= 620.;
        let fractions = if wide {
            [0.39, 0.49, 0.65, 0.83, 1.0]
        } else {
            [0.54, 0.68, 1.0, 1.0, 1.0]
        };
        let labels = ["Название", "Время", "Артист", "Альбом", "Жанр"];
        let (header, _) = ui.allocate_exact_size(vec2(width, 37.), egui::Sense::hover());
        let columns = fractions.map(|fraction| header.left() + width * fraction);
        let starts = [
            header.left(),
            columns[0],
            columns[1],
            columns[2],
            columns[3],
        ];
        ui.painter().rect_filled(header, 4, p.rail);
        for (index, label) in labels.iter().enumerate().take(if wide { 5 } else { 3 }) {
            name_at(
                ui,
                egui::pos2(starts[index] + 9., header.top() + 10.),
                columns[index] - starts[index] - 18.,
                label,
                13.,
                p.text,
            );
            if index > 0 {
                ui.painter().line_segment(
                    [
                        egui::pos2(starts[index], header.top()),
                        egui::pos2(starts[index], header.bottom()),
                    ],
                    egui::Stroke::new(0.5_f32, p.line),
                );
            }
        }
        ui.spacing_mut().item_spacing.y = 2.;
        let height = if self.settings.compact { 34. } else { 39. };
        virtual_rows(ui, list.len(), height, |ui, index| {
            let track = &list[index];
            let (rect, row) = ui.allocate_exact_size(vec2(width, height), egui::Sense::click());
            let current = self
                .settings
                .queue
                .current
                .as_ref()
                .is_some_and(|playing| track.same_song(playing));
            row.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Button, track.playable(), &track.title)
            });
            let fill = if current || row.hovered() || row.has_focus() {
                p.selected()
            } else if index % 2 == 0 {
                skin::mix(p.base, p.tile, 0.30)
            } else {
                p.base
            };
            ui.painter().rect_filled(rect, 4, fill);
            if row.has_focus() {
                ui.painter().rect_stroke(
                    rect,
                    4,
                    egui::Stroke::new(1.0_f32, p.accent),
                    egui::StrokeKind::Inside,
                );
            }
            let y = rect.center().y - 8.;
            let menu = egui::Rect::from_center_size(
                egui::pos2(columns[0] - 19., rect.center().y),
                vec2(29., 30.),
            );
            let more = ui
                .put(menu, egui::Button::new("···").frame(false))
                .on_hover_text("Действия с треком");
            let title_x = starts[0] + 9.0;
            let title_width =
                (columns[0] - title_x - if track.explicit { 54.0 } else { 35.0 }).max(1.0);
            let title_color = if current { p.accent } else { p.text };
            name_at(
                ui,
                egui::pos2(title_x, y),
                title_width,
                &track.title,
                13.0,
                title_color,
            );
            if track.explicit {
                let width = ui
                    .painter()
                    .layout_no_wrap(
                        track.title.clone(),
                        egui::FontId::proportional(13.0),
                        title_color,
                    )
                    .size()
                    .x;
                let badge = egui::Rect::from_min_size(
                    egui::pos2(title_x + width.min(title_width) + 5.0, y + 3.0),
                    vec2(12.0, 11.0),
                );
                ui.painter().rect_filled(badge, 2, p.line);
                ui.painter().text(
                    badge.center(),
                    egui::Align2::CENTER_CENTER,
                    "E",
                    egui::FontId::proportional(8.0),
                    p.text,
                );
            }
            if track.duration > 0 {
                name_at(
                    ui,
                    egui::pos2(starts[1] + 9., y),
                    columns[1] - starts[1] - 14.,
                    &time_text(track.duration.saturating_add(500)),
                    13.,
                    p.dim,
                );
            }
            let artist_rect = egui::Rect::from_min_max(
                egui::pos2(starts[2] + 8., rect.top()),
                egui::pos2(columns[2] - 4., rect.bottom()),
            );
            let artist = ui.interact(
                artist_rect,
                row.id.with("artist"),
                if track.playable() {
                    egui::Sense::click()
                } else {
                    egui::Sense::hover()
                },
            );
            name_at(
                ui,
                egui::pos2(artist_rect.left(), y),
                artist_rect.width(),
                &track.artist,
                13.,
                if artist.hovered() && track.playable() {
                    p.accent
                } else {
                    p.text
                },
            );
            if artist.clicked() && self.has_catalog() {
                self.open_artist_for(track);
            }
            if wide {
                name_at(
                    ui,
                    egui::pos2(starts[3] + 9., y),
                    columns[3] - starts[3] - 14.,
                    &track.album,
                    13.,
                    p.dim,
                );
                name_at(
                    ui,
                    egui::pos2(starts[4] + 9., y),
                    columns[4] - starts[4] - 14.,
                    &track.genre,
                    13.,
                    p.dim,
                );
            }
            if track.playable()
                && (row.double_clicked()
                    || (row.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))))
            {
                self.play(track.clone());
            } else if row.clicked() {
                self.warm(track.clone());
            }
            row.context_menu(|ui| self.track_menu(ui, track, None));
            let popup = more.id.with("library-song-actions");
            if more.clicked() {
                ui.memory_mut(|memory| memory.toggle_popup(popup));
            }
            egui::popup_below_widget(
                ui,
                popup,
                &more,
                egui::PopupCloseBehavior::CloseOnClickOutside,
                |ui| {
                    self.track_menu(ui, track, None);
                },
            );
        });
    }

    fn track_menu(&mut self, ui: &mut Ui, track: &Track, queue_index: Option<usize>) {
        let width = ui.ctx().screen_rect().width().min(316.0) - 24.0;
        ui.set_width(width);
        let favorite = self.is_favorite(track);
        let playable = track.playable();
        let can_play = playable && self.playable();
        let title = format!("Воспроизвести «{}»", track.title);
        for (label, enabled, action) in [
            (
                title.as_str(),
                can_play,
                queue_index.map_or(TrackAction::Play, TrackAction::Jump),
            ),
            ("Воспроизвести далее", playable, TrackAction::Next),
            ("Добавить в очередь", playable, TrackAction::Queue),
            (
                if favorite {
                    "Убрать из избранного Apple Music"
                } else {
                    "В избранное Apple Music"
                },
                playable && self.has_catalog() && !self.favorite_pending,
                TrackAction::Favorite,
            ),
            (
                "Открыть артиста",
                playable && self.has_catalog(),
                TrackAction::Artist,
            ),
            (
                "Открыть альбом",
                playable && self.has_catalog() && !track.album.is_empty(),
                TrackAction::Album,
            ),
            ("Скопировать название", true, TrackAction::Copy),
        ] {
            if matches!(
                action,
                TrackAction::Favorite | TrackAction::Artist | TrackAction::Copy
            ) {
                ui.separator();
            }
            if skin::menu_row(ui, label, enabled).clicked() {
                if matches!(action, TrackAction::Copy) {
                    ui.ctx()
                        .copy_text(format!("{} — {}", track.artist, track.title));
                } else {
                    self.track_action(track, action);
                }
                ui.close_menu();
                ui.memory_mut(|memory| memory.close_popup());
            }
        }
        if let Some(index) = queue_index {
            ui.separator();
            if skin::menu_row(ui, "Убрать из очереди", true).clicked() {
                self.track_action(track, TrackAction::Remove(index));
                ui.close_menu();
                ui.memory_mut(|memory| memory.close_popup());
            }
        }
    }

    fn queue(&mut self, ui: &mut Ui, p: Palette) {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.show_history, false, "На очереди");
            ui.selectable_value(&mut self.show_history, true, "История");
            if !self.show_history
                && !self.settings.queue.upcoming.is_empty()
                && ui.button("Очистить").clicked()
            {
                if self.settings.confirm_queue {
                    self.confirmation = Some(Confirmation::ClearQueue);
                } else {
                    self.clear_queue();
                }
            }
        });
        ui.add_space(8.0);
        if self.show_history {
            let history: Vec<_> = self.settings.queue.recent().cloned().collect();
            if history.is_empty() {
                self.empty(ui, p, "Здесь появятся прослушанные песни.");
            }
            self.tracks(ui, p, &history, false);
            return;
        }
        if let Some(track) = self.settings.queue.current.clone() {
            ui.label(RichText::new("Текущий трек").size(16.0).strong());
            self.tracks(ui, p, std::slice::from_ref(&track), false);
        }
        let upcoming = self.settings.queue.upcoming.clone();
        if upcoming.is_empty() {
            self.empty(ui, p, "Добавьте песню в очередь через меню трека.");
        }
        self.tracks(ui, p, &upcoming, true);
    }

    fn home(&mut self, ui: &mut Ui, p: Palette, page: &Page) {
        let count = if ui.available_width() >= 1040. {
            4
        } else if ui.available_width() >= 540. {
            3
        } else {
            2
        };
        let mut picks = Vec::new();
        for group in page
            .groups
            .iter()
            .filter(|group| group.title != "Недавно слушали")
        {
            if let Some(item) = group.collections.iter().find(|item| item.art.is_some())
                && picks
                    .iter()
                    .all(|picked: &&Collection| picked.id != item.id)
            {
                picks.push(item);
            }
            if picks.len() == count {
                break;
            }
        }
        if !picks.is_empty() {
            ui.label(skin::heading("Для вас", 17.));
            ui.add_space(5.);
            let gap = 20.;
            let width =
                ((ui.available_width() - (count - 1) as f32 * gap) / count as f32).max(100.);
            let height = (width * 1.33).clamp(180., 478.);
            let mut show_motion = true;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for item in picks {
                    let (rect, response) =
                        ui.allocate_exact_size(vec2(width, height), egui::Sense::click());
                    response.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &item.name)
                    });
                    ui.painter().rect_filled(rect, 11, p.tile);
                    let image_rect =
                        egui::Rect::from_min_max(rect.min + vec2(1., 1.), rect.max - vec2(1., 50.));
                    let moving = if show_motion
                        && ui.is_rect_visible(image_rect)
                        && let Some(url) = item
                            .motion_tall
                            .as_deref()
                            .or(item.motion_square.as_deref())
                    {
                        show_motion = false;
                        self.motion_cover(ui, image_rect, url, 10)
                    } else {
                        false
                    };
                    if !moving {
                        self.cover_rounded(ui, image_rect, item.art.as_deref(), p, 10);
                    }
                    let left = rect.left();
                    let bottom = rect.bottom();
                    let x = left + 14.;
                    let title_width = width - 28.;
                    let subtitle = if item.artist.is_empty() {
                        "Apple Music"
                    } else {
                        &item.artist
                    };
                    name_at(
                        ui,
                        egui::pos2(x, bottom - 44.),
                        title_width,
                        &item.name,
                        15.,
                        p.text,
                    );
                    name_at(
                        ui,
                        egui::pos2(x, bottom - 23.),
                        title_width,
                        subtitle,
                        12.,
                        p.dim,
                    );
                    if response.hovered() || response.has_focus() {
                        ui.painter().rect_stroke(
                            rect,
                            9,
                            egui::Stroke::new(1.0_f32, p.accent),
                            egui::StrokeKind::Inside,
                        );
                    }
                    if response.clicked() {
                        self.open_collection(item.clone());
                    }
                    response.on_hover_text(&item.name);
                }
            });
            ui.add_space(23.);
        }
        for group in &page.groups {
            if group.title == "Недавно слушали" {
                if group.collections.is_empty() && group.tracks.is_empty() {
                    continue;
                }
                if ui.link(skin::heading("Недавно слушали  >", 17.)).clicked() {
                    self.navigate(View::Recent);
                    self.page = Some(Ok(Arc::new(Page {
                        groups: vec![crate::catalog::Group {
                            title: group.title.clone(),
                            tracks: group.tracks.clone(),
                            collections: group.collections.clone(),
                        }],
                        collection: None,
                    })));
                    return;
                }
                if group.collections.is_empty() {
                    let columns =
                        ((ui.available_width() + 12.) / 260.).floor().clamp(1., 3.) as usize;
                    self.search_songs(ui, p, &group.tracks[..group.tracks.len().min(columns)]);
                } else {
                    let columns = self.gallery_columns(ui.available_width(), 20., false);
                    self.cards(
                        ui,
                        p,
                        &group.collections[..group.collections.len().min(columns)],
                    );
                }
                ui.add_space(18.);
            } else if !group.collections.is_empty() {
                ui.label(skin::heading(&group.title, 17.));
                self.cards(ui, p, &group.collections);
                ui.add_space(18.);
            }
        }
    }

    fn collection_header(&mut self, ui: &mut Ui, p: Palette, page: &Page) {
        let Some(item) = page.collection.clone().or_else(|| self.collection.clone()) else {
            return;
        };
        let tracks = page
            .groups
            .iter()
            .flat_map(|group| &group.tracks)
            .filter(|track| track.playable())
            .cloned()
            .collect::<Vec<_>>();

        let art_size = (ui.available_width() * 0.29).clamp(138., 270.);
        ui.add_space(22.);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 31.;
            let (rect, _) = ui.allocate_exact_size(vec2(art_size, art_size), egui::Sense::hover());
            if !item
                .motion_square
                .as_deref()
                .is_some_and(|url| self.motion_cover(ui, rect, url, 8))
            {
                self.cover(ui, rect, item.art.as_deref(), p);
            }
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), art_size),
                Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.add_space((art_size * 0.22).min(60.));
                    ui.label(skin::heading(&item.name, 25.));
                    if !item.artist.is_empty() {
                        let label = RichText::new(&item.artist).size(24.).color(p.accent);
                        if let Some(id) = &item.artist_id {
                            if ui.link(label).clicked() {
                                self.open_collection(Collection {
                                    id: id.clone(),
                                    kind: "artists".into(),
                                    name: item.artist.clone(),
                                    artist: String::new(),
                                    store: item.store.clone(),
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
                                    name_logo: None,
                                    preview_url: None,
                                    url: None,
                                    live: false,
                                });
                            }
                        } else {
                            ui.label(label);
                        }
                    }
                    let meta = [
                        item.genre.as_str(),
                        item.year.as_str(),
                        if item.explicit { "Explicit" } else { "" },
                    ]
                    .into_iter()
                    .filter(|part| !part.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · ");
                    if !meta.is_empty() {
                        ui.label(RichText::new(meta).size(13.).color(p.dim));
                    }
                    ui.add_space((rect.bottom() - ui.next_widget_position().y - 40.).max(10.));
                    ui.horizontal(|ui| {
                        let shuffle = skin::circle_button(
                            ui,
                            p,
                            Icon::Shuffle,
                            "Перемешать",
                            35.,
                            tracks.len() > 1 && self.playable(),
                        );
                        let play = skin::pill(
                            ui,
                            p,
                            "Воспроизвести",
                            Some(Icon::Play),
                            !tracks.is_empty() && self.playable(),
                        );
                        if play.clicked() || shuffle.clicked() {
                            self.play_collection(tracks.clone(), shuffle.clicked());
                        }
                        if skin::circle_button(
                            ui,
                            p,
                            Icon::List,
                            "Добавить в очередь",
                            35.,
                            !tracks.is_empty(),
                        )
                        .clicked()
                        {
                            self.settings.queue.upcoming.extend(tracks.iter().cloned());
                            self.changed();
                            self.notice("Треки добавлены в очередь.");
                        }
                    });
                },
            );
        });
        ui.add_space(25.);
        ui.separator();
        ui.add_space(7.);
    }

    fn play_collection(&mut self, tracks: Vec<Track>, shuffle: bool) {
        if !self.playable() || tracks.is_empty() {
            return;
        }
        if self.settings.confirm_queue && !self.settings.queue.upcoming.is_empty() {
            self.confirmation = Some(Confirmation::ReplaceQueue { tracks, shuffle });
        } else {
            self.replace_queue(tracks, shuffle);
        }
    }

    fn replace_queue(&mut self, tracks: Vec<Track>, shuffle: bool) {
        self.settings.queue.upcoming = tracks;
        self.settings.shuffle = shuffle;
        if shuffle {
            self.settings.queue.shuffle();
        }
        self.next(false);
    }

    fn artist_colors(&self, p: Palette, dark: bool) -> Palette {
        let item = match self.view {
            View::Collection => self
                .page
                .as_ref()
                .and_then(|page| page.as_ref().ok())
                .and_then(|page| page.collection.as_ref()),
            View::ArtistSection(_) => self.collection.as_ref(),
            _ => None,
        };
        let Some(template) = item
            .filter(|item| item.kind == "artists")
            .and_then(|item| item.art.as_ref())
        else {
            return p;
        };
        let Some([r, g, b]) = self.covers.iter().find_map(|(key, cover)| {
            (&key.template == template)
                .then_some(cover.accent)
                .flatten()
        }) else {
            return p;
        };
        let tint = Color32::from_rgb(r, g, b);
        Palette {
            base: skin::mix(p.base, tint, if dark { 0.35 } else { 0.21 }),
            rail: skin::mix(p.rail, tint, if dark { 0.28 } else { 0.16 }),
            tile: skin::mix(p.tile, tint, if dark { 0.25 } else { 0.14 }),
            line: skin::mix(p.line, tint, 0.26),
            ..p
        }
    }

    fn artist_page(&mut self, ui: &mut Ui, p: Palette, page: &Page) {
        let Some(item) = &page.collection else {
            return;
        };
        let tracks_group = page.groups.iter().find(|group| !group.tracks.is_empty());
        let tracks = tracks_group
            .map(|group| group.tracks.as_slice())
            .unwrap_or_default();
        if let Some(template) = item.art.as_deref() {
            let width = ui.available_width();
            let height = (width * 0.19).clamp(110., 228.);
            let (space, _) = ui.allocate_exact_size(vec2(width, height), egui::Sense::hover());
            let old_clip = ui.clip_rect();
            let full =
                egui::Rect::from_min_max(space.min - vec2(36., 21.), space.max + vec2(36., 157.));
            let clip = old_clip.expand2(vec2(36., 0.));
            ui.set_clip_rect(clip);
            self.paint_cover(ui, full, Some(template), p, 0, None);
            let blur = ((old_clip.top() - space.top() - 2.0) / 150.0).clamp(0.0, 1.0);
            if blur > 0.0 {
                self.paint_cover(ui, full, Some(template), p, 0, Some(blur));
            }
            let fade = egui::Rect::from_min_max(
                egui::pos2(full.left(), full.top() + full.height() * 0.19),
                full.max,
            );
            let upper_tint = p.base.gamma_multiply(0.19);
            draw_gradient(ui, full, [upper_tint; 4]);
            draw_gradient(
                ui,
                fade,
                [Color32::TRANSPARENT, Color32::TRANSPARENT, p.base, p.base],
            );
            ui.set_clip_rect(old_clip);
        } else {
            ui.add_space(70.);
        }
        ui.vertical_centered(|ui| {
            ui.label(skin::heading(&item.name, 42.));
            ui.add_space(8.);
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), 74.0),
                Layout::left_to_right(egui::Align::Center),
                |ui| {
                    let controls = 186.;
                    ui.add_space(((ui.available_width() - controls) / 2.0).max(0.0));
                    let has_details = item.biography.is_some()
                        || item.origin.is_some()
                        || item.born_or_formed.is_some();
                    if skin::circle_button(ui, p, Icon::Info, "Об исполнителе", 43., has_details)
                        .clicked()
                    {
                        self.artist_info = true;
                    }
                    let (rect, play) = ui.allocate_exact_size(vec2(74., 74.), egui::Sense::click());
                    play.widget_info(|| {
                        egui::WidgetInfo::labeled(
                            egui::WidgetType::Button,
                            !tracks.is_empty(),
                            "Играть популярные песни",
                        )
                    });
                    ui.painter().circle_filled(
                        rect.center(),
                        37.,
                        if play.hovered() {
                            Color32::from_gray(233)
                        } else {
                            Color32::WHITE
                        },
                    );
                    if play.has_focus() {
                        ui.painter().circle_stroke(
                            rect.center(),
                            38.,
                            egui::Stroke::new(2.0_f32, p.accent),
                        );
                    }
                    Icon::Play.paint(ui, rect.center(), 45., Color32::from_gray(37));
                    if play.clicked() && !tracks.is_empty() && self.playable() {
                        self.play_collection(tracks.to_vec(), false);
                    }
                    let queue = skin::circle_button(
                        ui,
                        p,
                        Icon::List,
                        "Добавить популярные песни в очередь",
                        43.,
                        !tracks.is_empty(),
                    );
                    if queue.clicked() && !tracks.is_empty() {
                        self.settings
                            .queue
                            .upcoming
                            .extend(tracks.iter().filter(|track| track.playable()).cloned());
                        self.changed();
                        self.notice("Популярные песни добавлены в очередь.");
                    }
                },
            );
        });
        if self.artist_info {
            self.artist_info_dialog(ui.ctx(), p, item);
        }
        ui.add_space(26.);
        let latest = page
            .groups
            .iter()
            .find(|group| group.title == "Последний релиз")
            .and_then(|group| group.collections.first());
        if ui.available_width() > 650.
            && let Some(release) = latest
        {
            let split_songs = ui.available_width() >= 920.;
            let width = (ui.available_width() - 24.) / if split_songs { 3.0 } else { 2.0 };
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(
                    vec2(width, 218.),
                    Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_width(width);
                        ui.label(skin::heading("Последний релиз", 17.));
                        ui.add_space(7.);
                        ui.horizontal(|ui| {
                            let (rect, cover) =
                                ui.allocate_exact_size(vec2(153., 153.), egui::Sense::click());
                            self.cover(ui, rect, release.art.as_deref(), p);
                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new(&release.release_date).size(12.).color(p.dim),
                                );
                                if ui.link(skin::heading(&release.name, 16.)).clicked() {
                                    self.open_collection(release.clone());
                                }
                            });
                            if cover.clicked() {
                                self.open_collection(release.clone());
                            }
                        });
                    },
                );
                ui.add_space(16.);
                ui.allocate_ui_with_layout(
                    vec2(width, 218.),
                    Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_width(width);
                        self.artist_section_link(ui, item, ArtistSection::TopSongs);
                        self.tracks(ui, p, &tracks[..tracks.len().min(3)], false);
                    },
                );
                if split_songs {
                    ui.add_space(12.);
                    ui.vertical(|ui| {
                        ui.add_space(24.);
                        self.tracks(
                            ui,
                            p,
                            &tracks[tracks.len().min(3)..tracks.len().min(6)],
                            false,
                        );
                    });
                }
            });
        } else if !tracks.is_empty() {
            self.artist_section_link(ui, item, ArtistSection::TopSongs);
            if ui.available_width() > 670. {
                let width = (ui.available_width() - 24.) * 0.5;
                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(
                        vec2(width, 180.),
                        Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.set_width(width);
                            self.tracks(ui, p, &tracks[..tracks.len().min(3)], false);
                        },
                    );
                    ui.add_space(16.);
                    ui.vertical(|ui| {
                        self.tracks(
                            ui,
                            p,
                            &tracks[tracks.len().min(3)..tracks.len().min(6)],
                            false,
                        )
                    });
                });
            } else {
                self.tracks(ui, p, &tracks[..tracks.len().min(6)], false);
            }
        }
        ui.add_space(22.);
        for group in &page.groups {
            if !group.collections.is_empty()
                && (group.title != "Последний релиз" || ui.available_width() <= 650.)
            {
                let section = [
                    ArtistSection::Albums,
                    ArtistSection::Singles,
                    ArtistSection::MusicVideos,
                    ArtistSection::AppearsOn,
                ]
                .into_iter()
                .find(|section| section.title() == group.title);
                if let Some(section) = section {
                    self.artist_section_link(ui, item, section);
                    let preview_count =
                        (ui.available_width() / 173.).floor().clamp(2., 6.) as usize;
                    self.cards(
                        ui,
                        p,
                        &group.collections[..group.collections.len().min(preview_count)],
                    );
                } else {
                    ui.label(skin::heading(&group.title, 17.));
                    self.cards(ui, p, &group.collections);
                }
                ui.add_space(22.);
            }
        }
    }

    fn artist_info_dialog(&mut self, ctx: &Context, p: Palette, artist: &Collection) {
        let width = (ctx.screen_rect().width() - 64.0).clamp(246.0, 440.0);
        let dialog = egui::Modal::new(egui::Id::new("artist-details"))
            .frame(
                Frame::new()
                    .fill(p.rail)
                    .corner_radius(14)
                    .inner_margin(Margin::same(12)),
            )
            .show(ctx, |ui| {
                ui.set_width(width);
                egui::ScrollArea::vertical()
                    .max_height((ctx.screen_rect().height() - 92.0).max(220.0))
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        let height = if artist.art.is_some() {
                            (width * 0.74).min(320.0)
                        } else {
                            75.0
                        };
                        let (hero, _) =
                            ui.allocate_exact_size(vec2(width, height), egui::Sense::hover());
                        let close_rect = egui::Rect::from_min_size(
                            hero.right_top() + vec2(-41.0, 9.0),
                            vec2(32.0, 32.0),
                        );
                        if let Some(art) = artist.art.as_deref() {
                            self.cover_rounded(ui, hero, Some(art), p, 9);
                            let fade = egui::Rect::from_min_max(
                                egui::pos2(hero.left(), hero.bottom() - height * 0.43),
                                hero.max,
                            );
                            let clip = ui.clip_rect();
                            ui.set_clip_rect(clip.intersect(fade));
                            self.paint_cover(ui, hero, Some(art), p, 9, Some(0.64));
                            ui.set_clip_rect(clip);
                            draw_gradient(
                                ui,
                                fade,
                                [Color32::TRANSPARENT, Color32::TRANSPARENT, p.rail, p.rail],
                            );
                        }
                        let close = header_button(ui, p, close_rect, "Закрыть", true);
                        ui.painter().circle_filled(
                            close_rect.center(),
                            15.0,
                            if close.hovered() { p.tile } else { p.rail },
                        );
                        Icon::Close.paint(ui, close_rect.center(), 18.0, p.text);
                        name_at(
                            ui,
                            hero.left_bottom() + vec2(11.0, -43.0),
                            width - 22.0,
                            &artist.name,
                            26.0,
                            p.text,
                        );

                        ui.add_space(7.0);
                        Frame::new()
                            .inner_margin(Margin::symmetric(11, 4))
                            .show(ui, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    for (label, value) in [
                                        ("Откуда", artist.origin.as_deref()),
                                        ("Рождение / основание", artist.born_or_formed.as_deref()),
                                        (
                                            "Жанр",
                                            (!artist.genre.is_empty())
                                                .then_some(artist.genre.as_str()),
                                        ),
                                    ] {
                                        if let Some(value) = value {
                                            ui.vertical(|ui| {
                                                ui.label(
                                                    RichText::new(label).color(p.dim).size(12.0),
                                                );
                                                ui.label(value);
                                            });
                                            ui.add_space(15.0);
                                        }
                                    }
                                });
                                if let Some(bio) = &artist.biography {
                                    ui.add_space(10.0);
                                    ui.label(skin::heading("Об артисте", 17.0));
                                    ui.add(egui::Label::new(bio).wrap());
                                }
                            });
                        close.clicked()
                    })
                    .inner
            });
        if dialog.inner || dialog.should_close() {
            self.artist_info = false;
        }
    }

    fn artist_section_link(&mut self, ui: &mut Ui, artist: &Collection, section: ArtistSection) {
        let label = format!("{}  >", section.title());
        if ui.link(skin::heading(label, 17.)).clicked() {
            self.remember_view();
            self.collection = Some(artist.clone());
            self.view = View::ArtistSection(section);
            self.refresh();
        }
    }

    fn refresh_lyrics(&mut self) {
        self.lyrics_id += 1;
        self.lyrics = None;
        self.lyric_focus = None;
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
            self.send(Command::Lyrics(self.lyrics_id, None, SpicyMode::Disabled));
        } else {
            self.send(Command::Lyrics(self.lyrics_id, track, SpicyMode::Disabled));
        }
    }

    fn toggle_lyrics(&mut self) {
        self.lyrics_open = !self.lyrics_open;
        if self.lyrics_open {
            self.queue_panel_open = false;
        }
        self.refresh_lyrics();
    }

    fn toggle_queue_panel(&mut self) {
        self.queue_panel_open = !self.queue_panel_open;
        if self.queue_panel_open && self.lyrics_open {
            self.toggle_lyrics();
        }
    }

    fn queue_panel(&mut self, ctx: &Context, p: Palette) {
        if !self.queue_panel_open {
            return;
        }
        if ctx.screen_rect().width() < 900. {
            let mut open = true;
            egui::Window::new("Очередь")
                .open(&mut open)
                .default_width(330.)
                .vscroll(true)
                .show(ctx, |ui| self.queue(ui, p));
            self.queue_panel_open = open;
        } else {
            egui::SidePanel::right("queue-panel")
                .resizable(true)
                .default_width(350.)
                .width_range(290. ..=460.)
                .frame(Frame::new().fill(p.rail).inner_margin(Margin::same(12)))
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("queue-panel-scroll")
                        .auto_shrink([false, false])
                        .show(ui, |ui| self.queue(ui, p));
                });
        }
    }

    fn lyrics_panel(&mut self, ctx: &Context, p: Palette) {
        if !self.lyrics_open {
            return;
        }
        if ctx.screen_rect().width() < 900. {
            let mut open = self.lyrics_open;
            egui::Window::new("Текст песни")
                .open(&mut open)
                .default_width(336.)
                .show(ctx, |ui| self.lyrics_content(ui, p));
            if !open {
                self.lyrics_open = false;
                self.refresh_lyrics();
            }
        } else {
            egui::SidePanel::right("lyrics")
                .resizable(true)
                .default_width(365.)
                .width_range(285. ..=480.)
                .frame(
                    Frame::new()
                        .fill(p.rail)
                        .inner_margin(Margin::symmetric(21, 16)),
                )
                .show(ctx, |ui| self.lyrics_content(ui, p));
        }
    }

    fn lyrics_content(&mut self, ui: &mut Ui, p: Palette) {
        ui.add_space(46.);
        if self.settings.queue.current.is_none() {
            self.empty(ui, p, "Выберите песню, чтобы открыть текст.");
            return;
        }
        let Some(result) = self.lyrics.clone() else {
            ui.spinner();
            return;
        };
        match result {
            Ok(lyrics) => {
                egui::ScrollArea::vertical()
                    .id_salt(self.lyrics_id)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        match &lyrics.content {
                            LyricsContent::Instrumental => {
                                ui.label("Инструментальный трек");
                            }
                            LyricsContent::Plain(text) => {
                                ui.label(RichText::new(text).size(self.settings.lyrics_size));
                            }
                            LyricsContent::Static(lines) => {
                                for line in lines {
                                    ui.label(
                                        RichText::new(&line.text).size(self.settings.lyrics_size),
                                    );
                                }
                            }
                            LyricsContent::Timed(lines) => {
                                let pos = self.position().saturating_add_signed(i64::from(
                                    self.settings.lyrics_offset_ms,
                                ));
                                let index = lines
                                    .partition_point(|line| line.time <= pos)
                                    .checked_sub(1);
                                let moved = self.lyric_focus != index;
                                self.lyric_focus = index;
                                let seekable = matches!(
                                    self.state.status,
                                    Playback::Playing | Playback::Paused
                                );
                                ui.add_space(15.);
                                for (i, line) in lines.iter().enumerate() {
                                    if line.text.is_empty() {
                                        ui.add_space(12.);
                                        continue;
                                    }
                                    let style =
                                        skin::heading(&line.text, self.settings.lyrics_size)
                                            .color(if Some(i) == index { p.text } else { p.dim });
                                    let response = ui.add(
                                        egui::Label::new(style).wrap().sense(egui::Sense::click()),
                                    );
                                    if self.settings.lyrics_follow
                                        && moved
                                        && Some(i) == index
                                        && matches!(
                                            self.state.status,
                                            Playback::Playing | Playback::Paused
                                        )
                                    {
                                        response.scroll_to_me(Some(egui::Align::Center));
                                    }
                                    if seekable && response.clicked() {
                                        self.send(Command::Seek {
                                            position: line
                                                .time
                                                .saturating_add_signed(-i64::from(
                                                    self.settings.lyrics_offset_ms,
                                                ))
                                                .min(self.duration()),
                                            quality: self.settings.quality,
                                        });
                                    }
                                    ui.add_space(18.);
                                }
                            }
                        }
                        ui.label(
                            RichText::new(lyrics.credits.provider.label())
                                .size(11.)
                                .color(p.dim),
                        );
                        if !lyrics.credits.songwriters.is_empty() {
                            ui.label(lyrics.credits.songwriters.join(", "));
                        }
                    });
            }
            Err(error) => {
                self.empty(ui, p, error.label());
                if error == LyricsError::Network && ui.button("Повторить").clicked() {
                    self.refresh_lyrics();
                }
            }
        }
    }

    fn resize_grip(&self, ctx: &Context) {
        if ctx.input(|input| input.viewport().maximized.unwrap_or(false)) {
            return;
        }
        let rect = ctx.screen_rect();
        for (direction, center, size, cursor) in [
            (
                egui::ResizeDirection::West,
                rect.left_center(),
                vec2(4., rect.height() - 22.),
                egui::CursorIcon::ResizeHorizontal,
            ),
            (
                egui::ResizeDirection::East,
                rect.right_center() - vec2(4., 0.),
                vec2(4., rect.height() - 22.),
                egui::CursorIcon::ResizeHorizontal,
            ),
            (
                egui::ResizeDirection::South,
                rect.center_bottom() - vec2(0., 4.),
                vec2(rect.width() - 22., 4.),
                egui::CursorIcon::ResizeVertical,
            ),
            (
                egui::ResizeDirection::SouthEast,
                rect.right_bottom() - vec2(13., 13.),
                vec2(13., 13.),
                egui::CursorIcon::ResizeNwSe,
            ),
        ] {
            let area = egui::Rect::from_center_size(center, size);
            egui::Area::new(egui::Id::new((
                "resize",
                cursor as u8,
                area.min.x.to_bits(),
            )))
            .fixed_pos(area.min)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                let (_, response) = ui.allocate_exact_size(size, egui::Sense::drag());
                if response.on_hover_cursor(cursor).drag_started() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(direction));
                }
            });
        }
    }

    fn connection_message(&self) -> &'static str {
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

    fn transport(&mut self, ctx: &Context, p: Palette) {
        egui::TopBottomPanel::top("transport")
            .resizable(false)
            .frame(
                Frame::new()
                    .fill(p.rail)
                    .inner_margin(Margin::symmetric(5, 6))
                    .stroke(egui::Stroke::new(1.0_f32, p.line)),
            )
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                let width = ui.available_width();
                ui.allocate_ui_with_layout(
                    vec2(width, 52.),
                    Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        let extra = (width - 790.).max(0.);
                        ui.add_space((extra * 0.15).min(46.));
                        self.transport_controls(ui, p, width < 600.);
                        ui.add_space((extra * 0.24).min(78.));
                        let room = (width * 0.37).clamp(178., 412.);
                        let (card, _) =
                            ui.allocate_exact_size(vec2(room, 52.), egui::Sense::hover());
                        ui.painter().rect_filled(card, 5, p.tile);
                        let cover = egui::Rect::from_min_size(card.min, vec2(52., 52.));
                        let track = self.settings.queue.current.clone();
                        self.cover(
                            ui,
                            cover,
                            track.as_ref().and_then(|item| item.art.as_deref()),
                            p,
                        );
                        let x = cover.right() + 8.0;
                        let metadata = egui::Rect::from_min_max(
                            egui::pos2(x + 32.0, card.top()),
                            egui::pos2(card.right() - 28.0, card.bottom() - 12.0),
                        );
                        let title =
                            track.as_ref().map_or("Выберите трек", |t| &t.title);
                        let artist = match self.state.status {
                            Playback::Buffering => "Буферизация…",
                            Playback::Error => "Ошибка воспроизведения",
                            _ => track.as_ref().map_or("", |t| t.artist.as_str()),
                        };
                        let info = ui.interact(
                            egui::Rect::from_min_max(card.min, metadata.right_bottom()),
                            ui.id().with("now-playing-header"),
                            egui::Sense::click(),
                        );
                        if info.clicked() && track.is_some() {
                            self.open_current_album();
                        }
                        let playing_album = track.as_ref().and_then(|track| {
                            (!track.album.is_empty()
                                && !artist.is_empty()
                                && self.state.status != Playback::Buffering
                                && self.state.status != Playback::Error)
                                .then(|| format!("{artist} — {}", track.album))
                        });
                        name_centered(ui, metadata, card.top() + 5., title, 13., p.text);
                        name_centered(
                            ui,
                            metadata,
                            card.top() + 23.,
                            playing_album.as_deref().unwrap_or(artist),
                            12.,
                            p.dim,
                        );
                        // In-card buttons use manual hitboxes so they cannot move the toolbar cursor.
                        if let Some(track) = &track {
                            let button = egui::Rect::from_min_size(
                                egui::pos2(card.right() - 24., card.top() + 2.),
                                vec2(22., 18.),
                            );
                            let enabled = self.has_catalog() && !self.favorite_pending;
                            let favorite = self.is_favorite(track);
                            let label = if !self.has_catalog() {
                                "Войдите в Apple Music, чтобы добавлять в избранное"
                            } else if favorite {
                                "Убрать из избранного Apple Music"
                            } else {
                                "В избранное Apple Music"
                            };
                            let response = header_button(ui, p, button, label, enabled);
                            let color = if favorite {
                                p.accent
                            } else if enabled {
                                p.dim
                            } else {
                                p.line
                            };
                            Icon::Star.paint(ui, response.rect.center(), 14., color);
                            if enabled && response.clicked() {
                                self.track_action(track, TrackAction::Favorite);
                            }
                            let menu_rect = button.translate(vec2(0., 19.));
                            let menu = header_button(ui, p, menu_rect, "Действия с треком", true);
                            Icon::More.paint(ui, menu_rect.center(), 19., p.text);
                            let popup = menu.id.with("current-track-menu");
                            if menu.clicked() {
                                ui.memory_mut(|memory| memory.toggle_popup(popup));
                            }
                            egui::popup_below_widget(
                                ui,
                                popup,
                                &menu,
                                egui::PopupCloseBehavior::CloseOnClickOutside,
                                |ui| self.track_menu(ui, track, None),
                            );
                        }
                        if let Some(format) = self
                            .state
                            .format
                            .clone()
                            .filter(|value| value.quality().is_some())
                        {
                            let rect = egui::Rect::from_min_size(
                                egui::pos2(x + 1., card.top() + 2.),
                                vec2(28., 23.),
                            );
                            let button = header_button(ui, p, rect, "Детали качества", true);
                            Icon::Lossless.paint(ui, button.rect.center(), 18., p.dim);
                            let id = button.id.with("quality");
                            if button.clicked() {
                                ui.memory_mut(|memory| memory.toggle_popup(id));
                            }
                            egui::popup_below_widget(
                                ui,
                                id,
                                &button,
                                egui::PopupCloseBehavior::CloseOnClickOutside,
                                |ui| {
                                    ui.set_width(246.);
                                    ui.vertical_centered(|ui| {
                                        ui.add_space(5.);
                                        let (rect, _) = ui.allocate_exact_size(
                                            vec2(48., 42.),
                                            egui::Sense::hover(),
                                        );
                                        Icon::Lossless.paint(ui, rect.center(), 43., p.dim);
                                        ui.label(skin::heading(
                                            format.quality().unwrap_or("Аудио"),
                                            17.,
                                        ));
                                        ui.label(format!(
                                            "{:.1} кГц, {}",
                                            format.sample_rate as f32 / 1000.,
                                            format.codec.to_uppercase()
                                        ));
                                        ui.label(
                                            RichText::new(format!(
                                                "{} бит, выход {:.1} кГц",
                                                format.bits,
                                                self.state.output_rate.unwrap_or_default() / 1000.0
                                            ))
                                            .color(p.dim),
                                        );
                                        ui.add_space(5.);
                                        if skin::pill(ui, p, "Настройки качества звука", None, true)
                                            .clicked()
                                        {
                                            self.preferences = Category::Audio;
                                            self.settings_query.clear();
                                            self.navigate(View::Settings);
                                            ui.memory_mut(|memory| memory.close_popup());
                                        }
                                    });
                                },
                            );
                        }
                        self.header_progress(ui, p, card, x);
                        ui.add_space(if width >= 700. {
                            (18.0 + (width - 700.0) * 0.10).min(52.0)
                        } else {
                            0.
                        });
                        if width >= 700. {
                            let volume = icon_button(
                                ui,
                                p,
                                self.volume_icon(),
                                "Громкость",
                                vec2(34., 36.),
                                self.muted,
                            );
                            let popup = volume.id.with("volume-popup");
                            if volume.clicked() {
                                ui.memory_mut(|memory| memory.toggle_popup(popup));
                            }
                            egui::popup_below_widget(
                                ui,
                                popup,
                                &volume,
                                egui::PopupCloseBehavior::CloseOnClickOutside,
                                |ui| {
                                    ui.set_min_width(231.);
                                    self.volume(ui, p, 142.);
                                },
                            );
                        }
                        if icon_button(
                            ui,
                            p,
                            Icon::Lyrics,
                            "Текст песни",
                            vec2(32., 36.),
                            self.lyrics_open,
                        )
                        .clicked()
                        {
                            self.toggle_lyrics();
                        }
                        if icon_button(
                            ui,
                            p,
                            Icon::List,
                            "Очередь",
                            vec2(31., 36.),
                            self.queue_panel_open,
                        )
                        .clicked()
                        {
                            self.toggle_queue_panel();
                        }
                        if width >= 760.
                            && icon_button(ui, p, Icon::Mini, "Мини-плеер", vec2(31., 36.), false)
                                .clicked()
                        {
                            self.perform(PlayerAction::Mini, ctx);
                        }
                        let caption_size = vec2(30., 36.);
                        let caption_width = 3. * (caption_size.x + ui.spacing().item_spacing.x);
                        let drag_width = (ui.available_width() - caption_width).max(0.);
                        let (_, drag) = ui.allocate_exact_size(
                            vec2(drag_width, 52.),
                            egui::Sense::click_and_drag(),
                        );
                        if drag.drag_started() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                        }
                        let max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                        if drag.double_clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!max));
                        }
                        for (icon, label, command) in [
                            (
                                Icon::Minimize,
                                "Свернуть",
                                egui::ViewportCommand::Minimized(true),
                            ),
                            (
                                Icon::Maximize,
                                "Развернуть",
                                egui::ViewportCommand::Maximized(!max),
                            ),
                            (Icon::Close, "Закрыть", egui::ViewportCommand::Close),
                        ] {
                            if icon_button(ui, p, icon, label, caption_size, false).clicked() {
                                ctx.send_viewport_cmd(command);
                            }
                        }
                    },
                );
            });
    }

    fn header_progress(&mut self, ui: &mut Ui, p: Palette, card: egui::Rect, x: f32) {
        let duration = self.duration();
        let rect =
            egui::Rect::from_min_max(egui::pos2(x, card.bottom() - 12.), card.right_bottom());
        let response = ui.interact(
            rect,
            ui.id().with("header-seek"),
            egui::Sense::click_and_drag(),
        );
        let position = self.seek.unwrap_or(self.position() as f64);
        let fraction = if duration > 0 {
            (position / duration as f64).clamp(0., 1.) as f32
        } else {
            0.0
        };
        let bar = egui::Rect::from_min_max(egui::pos2(x, card.bottom() - 3.), card.right_bottom());
        ui.painter().rect_filled(bar, 0, p.line);
        ui.painter().rect_filled(
            egui::Rect::from_min_size(bar.min, vec2(bar.width() * fraction, 3.)),
            0,
            p.text,
        );
        if duration > 0 && matches!(self.state.status, Playback::Playing | Playback::Paused) {
            let pointer = response
                .interact_pointer_pos()
                .or_else(|| ui.input(|i| i.pointer.latest_pos()));
            if let Some(pointer) = pointer {
                let fraction = ((pointer.x - rect.left()) / rect.width()).clamp(0., 1.);
                let time = (f64::from(fraction) * duration as f64).round();
                if response.dragged() {
                    self.seek = Some(time);
                }
                if response.drag_stopped() || response.clicked() {
                    self.seek = None;
                    self.state.position = time as u64;
                    self.synced = Instant::now();
                    self.send(Command::Seek {
                        position: time as u64,
                        quality: self.settings.quality,
                    });
                }
            }
        }
        response.on_hover_text(format!(
            "{} / {}",
            time_text(position as u64),
            time_text(duration)
        ));
    }

    fn track_summary(&mut self, ui: &mut Ui, p: Palette, width: f32) {
        let track = self.settings.queue.current.clone();
        let (rect, response) = ui.allocate_exact_size(vec2(width, 62.0), egui::Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, track.is_some(), "Сейчас играет")
        });
        if response.hovered() || response.has_focus() {
            ui.painter().rect_filled(rect, 8, p.selected());
        }
        let cover =
            egui::Rect::from_min_size(rect.left_center() + vec2(3.0, -26.0), vec2(52.0, 52.0));
        self.cover(
            ui,
            cover,
            track.as_ref().and_then(|track| track.art.as_deref()),
            p,
        );
        let title = track
            .as_ref()
            .map_or("Выберите трек", |track| track.title.as_str());
        let x = cover.right() + 9.0;
        let available = (rect.right() - x - 5.0).max(20.0);
        let playing_label = match self.state.status {
            Playback::Buffering => "Буферизация…",
            Playback::Paused => "Пауза",
            Playback::Error => "Ошибка воспроизведения",
            Playback::Ended => "Воспроизведение завершено",
            _ => "",
        };
        let artist = track
            .as_ref()
            .map_or("Apple Music", |track| track.artist.as_str());
        name_at(
            ui,
            egui::pos2(x, rect.top() + 8.0),
            available,
            title,
            14.0,
            p.text,
        );
        name_at(
            ui,
            egui::pos2(x, rect.top() + 26.0),
            available,
            artist,
            12.0,
            p.dim,
        );
        if let Some(quality) = self
            .state
            .format
            .as_ref()
            .and_then(|format| format.quality())
        {
            if ui
                .put(
                    egui::Rect::from_min_size(
                        egui::pos2(x, rect.top() + 42.0),
                        vec2(available, 18.0),
                    ),
                    egui::Button::new(RichText::new(quality).color(p.accent).size(11.0)).truncate(),
                )
                .on_hover_text("Детали качества")
                .clicked()
            {
                self.quality_info = !self.quality_info;
            }
        } else if !playing_label.is_empty() {
            name_at(
                ui,
                egui::pos2(x, rect.top() + 43.0),
                available,
                playing_label,
                11.0,
                p.accent,
            );
        }
        if response.clicked() && track.is_some() {
            self.open_current_album();
        }
        response.on_hover_text("Открыть экран текущего трека");
    }

    fn transport_controls(&mut self, ui: &mut Ui, p: Palette, compact: bool) {
        let shuffle = self.settings.shuffle;
        if !compact
            && icon_button(
                ui,
                p,
                Icon::Shuffle,
                "Перемешать очередь",
                vec2(31., 36.),
                shuffle,
            )
            .clicked()
        {
            self.perform(PlayerAction::Shuffle, ui.ctx());
        }
        if icon_button(
            ui,
            p,
            Icon::Previous,
            "Предыдущий трек",
            vec2(31., 36.),
            false,
        )
        .clicked()
        {
            self.perform(PlayerAction::Previous, ui.ctx());
        }
        let (icon, label) = if matches!(self.state.status, Playback::Playing | Playback::Buffering)
        {
            (Icon::Pause, "Пауза")
        } else {
            (Icon::Play, "Воспроизвести")
        };
        if icon_button(ui, p, icon, label, vec2(40., 36.), false).clicked() {
            self.toggle();
        }
        if icon_button(ui, p, Icon::Next, "Следующий трек", vec2(31., 36.), false).clicked()
        {
            self.perform(PlayerAction::Next, ui.ctx());
        }
        let repeat = self.settings.repeat;
        let label = match repeat {
            Repeat::Off => "Повтор выключен",
            Repeat::All => "Повтор очереди",
            Repeat::One => "Повтор трека",
        };
        if !compact
            && icon_button(
                ui,
                p,
                if repeat == Repeat::One {
                    Icon::RepeatOne
                } else {
                    Icon::Repeat
                },
                label,
                vec2(31., 36.),
                repeat != Repeat::Off,
            )
            .clicked()
        {
            self.perform(PlayerAction::Repeat, ui.ctx());
        }
    }

    fn duration(&self) -> u64 {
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

    fn position(&self) -> u64 {
        let elapsed = if self.state.status == Playback::Playing {
            self.synced.elapsed().as_millis() as u64
        } else {
            0
        };
        (self.state.position + elapsed).min(self.duration())
    }

    fn timeline(&mut self, ui: &mut Ui, p: Palette) {
        let duration = self.duration();
        let mut position = self.seek.unwrap_or(self.position() as f64);
        let can_seek =
            duration > 0 && matches!(self.state.status, Playback::Playing | Playback::Paused);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(time_text(position as u64))
                    .size(11.0)
                    .color(p.dim),
            );
            let width = (ui.available_width() - 39.0).max(34.0);
            let response = ui
                .add_enabled_ui(can_seek, |ui| {
                    ui.spacing_mut().slider_width = width;
                    ui.add(
                        egui::Slider::new(&mut position, 0.0..=duration.max(1) as f64)
                            .show_value(false)
                            .trailing_fill(true),
                    )
                })
                .inner
                .on_hover_text("Перемотка");
            if response.dragged() {
                self.seek = Some(position);
            }
            if response.drag_stopped() || (response.changed() && !response.dragged()) {
                self.seek = None;
                self.state.position = position.round() as u64;
                self.synced = Instant::now();
                self.send(Command::Seek {
                    position: self.state.position,
                    quality: self.settings.quality,
                });
            }
            ui.label(RichText::new(time_text(duration)).size(11.0).color(p.dim));
        });
    }

    fn effective_volume(&self) -> f32 {
        if self.muted {
            0.0
        } else {
            self.settings.volume
        }
    }

    fn volume_icon(&self) -> Icon {
        if self.effective_volume() == 0. {
            Icon::VolumeMuted
        } else {
            Icon::Volume
        }
    }

    fn set_volume(&mut self, volume: f32) {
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

    fn volume(&mut self, ui: &mut Ui, p: Palette, width: f32) {
        ui.horizontal(|ui| {
            let button = if self.muted {
                "Включить звук"
            } else {
                "Выключить звук"
            };
            if ui
                .add_enabled_ui(self.settings.volume > 0., |ui| {
                    icon_button(
                        ui,
                        p,
                        self.volume_icon(),
                        button,
                        vec2(30., 30.),
                        self.muted,
                    )
                })
                .inner
                .clicked()
            {
                self.muted = !self.muted;
                self.send(Command::Volume(self.effective_volume()));
            }

            let mut volume = self.effective_volume();
            let response = ui
                .scope(|ui| {
                    ui.spacing_mut().slider_width = width;
                    ui.spacing_mut().slider_rail_height = 5.;
                    ui.add(
                        egui::Slider::new(&mut volume, 0.0..=100.0)
                            .step_by(1.)
                            .trailing_fill(true)
                            .show_value(false),
                    )
                })
                .inner;
            if response
                .on_hover_text("Громкость воспроизведения")
                .changed()
            {
                self.set_volume(volume);
            }
            if width >= 90. {
                ui.add_sized(
                    [42., 24.],
                    egui::Label::new(format!("{volume:.0}%")).truncate(),
                );
            }
        });
    }

    fn quality_info(&mut self, ctx: &Context, p: Palette) {
        if !self.quality_info {
            return;
        }
        egui::Window::new("Качество воспроизведения")
            .collapsible(false)
            .resizable(false)
            .open(&mut self.quality_info)
            .show(ctx, |ui| {
                if let Some(format) = &self.state.format {
                    ui.label(
                        RichText::new(format.quality().unwrap_or("Формат определяется"))
                            .size(22.0)
                            .color(p.accent),
                    );
                    egui::Grid::new("audio-format")
                        .spacing([16.0, 8.0])
                        .show(ui, |ui| {
                            let output = self.state.output_rate.map_or_else(
                                || "Не измерена".into(),
                                |rate| format!("{rate:.0} Гц"),
                            );
                            for (name, value) in [
                                ("Кодек", format.codec.to_uppercase()),
                                ("Разрядность источника", format!("{} бит", format.bits)),
                                ("Частота источника", format!("{} Гц", format.sample_rate)),
                                ("Частота на выходе", output),
                                ("Каналы", format.channels.to_string()),
                            ] {
                                ui.label(name);
                                ui.label(RichText::new(value).strong());
                                ui.end_row();
                            }
                        });
                    if self.settings.quality == Quality::HiRes
                        && format.quality() == Some("Lossless")
                    {
                        ui.label("Для этого трека ядро вернуло Lossless до 48 кГц.");
                    }
                } else {
                    ui.label("Запустите трек, чтобы увидеть активный формат.");
                }
            });
    }

    fn mini(&mut self, ctx: &Context, p: Palette) {
        if !self.settings.mini {
            return;
        }
        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of("juniper-mini"),
            egui::ViewportBuilder::default()
                .with_title("Juniper · Мини-плеер")
                .with_inner_size([410.0, 170.0])
                .with_min_inner_size([350.0, 170.0])
                .with_window_level(if self.settings.mini_on_top {
                    egui::WindowLevel::AlwaysOnTop
                } else {
                    egui::WindowLevel::Normal
                }),
            |ctx, class| {
                if ctx.input(|i| i.viewport().close_requested()) {
                    self.settings.mini = false;
                    self.changed();
                    return;
                }
                let mut draw = |ui: &mut Ui| {
                    ui.horizontal(|ui| {
                        self.track_summary(ui, p, (ui.available_width() - 94.0).max(160.0));
                        ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                            self.volume(ui, p, 50.0)
                        });
                    });
                    ui.vertical_centered(|ui| {
                        ui.horizontal(|ui| self.transport_controls(ui, p, false));
                        self.timeline(ui, p);
                    });
                };
                if class == egui::ViewportClass::Embedded {
                    egui::Window::new("Мини-плеер").show(ctx, &mut draw);
                } else {
                    egui::CentralPanel::default()
                        .frame(Frame::new().fill(p.rail).inner_margin(Margin::same(12)))
                        .show(ctx, draw);
                }
            },
        );
    }
}

impl eframe::App for Juniper {
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.events(ctx);
        self.handle_close_request(ctx);
        self.update_presence();
        if let Some((_, since)) = self.notice {
            let until = Duration::from_secs(9);
            if since.elapsed() >= until {
                self.notice = None;
            } else {
                ctx.request_repaint_after(until.saturating_sub(since.elapsed()));
            }
        }
        if self.state.status == Playback::Playing
            && !ctx.input(|i| i.viewport().minimized.unwrap_or(false))
        {
            ctx.request_repaint_after(Duration::from_millis(35));
        }
        if let Some(when) = self.dirty {
            let delay = Duration::from_millis(550);
            if when.elapsed() >= delay {
                self.save();
            } else {
                ctx.request_repaint_after(delay.saturating_sub(when.elapsed()));
            }
        }

        if let Some(rect) = ctx.input(|i| i.viewport().inner_rect) {
            let size = [rect.width(), rect.height()];
            if size[0] >= 650.0
                && size[1] >= 500.0
                && size
                    .iter()
                    .zip(self.settings.window)
                    .any(|(new, old)| (new - old).abs() > 1.0)
                && !self.fullscreen
                && !ctx.input(|i| i.viewport().maximized.unwrap_or(false))
            {
                self.settings.window = size;
                self.changed();
            }
        }
        if self.confirmation.is_none() && !self.login.is_open() && !self.artist_info {
            if ctx.input(|input| input.pointer.button_pressed(egui::PointerButton::Extra1)) {
                self.go_back();
            } else if ctx.input(|input| input.pointer.button_pressed(egui::PointerButton::Extra2)) {
                self.go_forward();
            }
        }
        self.player_shortcuts(ctx);
        let dark = ctx.theme() == egui::Theme::Dark;
        let cover_accent = self
            .settings
            .cover_accent
            .then(|| {
                let template = self.settings.queue.current.as_ref()?.art.as_ref()?;
                self.covers.iter().find_map(|(key, cover)| {
                    (&key.template == template)
                        .then_some(cover.accent)
                        .flatten()
                })
            })
            .flatten();
        let accent = cover_accent.unwrap_or(self.settings.accent);
        let colors = Palette::new(dark, accent);
        let animations = self.settings.animations && self.motion_allowed;
        let styling = (dark, accent, animations, self.settings.glass);
        if self.appearance != Some(styling) {
            skin::install(ctx, colors, dark, animations, self.settings.glass);
            self.appearance = Some(styling);
        }
        let page_colors = self.artist_colors(colors, dark);
        self.rail(ctx, colors);
        self.transport(ctx, page_colors);
        if self.view != View::Settings {
            self.lyrics_panel(ctx, colors);
            self.queue_panel(ctx, colors);
        }
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(page_colors.base)
                    .inner_margin(Margin::symmetric(38, 23)),
            )
            .show(ctx, |ui| {
                if self.view == View::Settings {
                    self.settings_ui(ui, colors);
                    return;
                }
                self.heading(ui, page_colors);
                egui::ScrollArea::vertical()
                    .id_salt(self.request)
                    .auto_shrink([false, false])
                    .show(ui, |ui| self.content(ui, page_colors));
            });
        self.resize_grip(ctx);
        self.quality_info(ctx, colors);
        if let Some(command) = self.login.show(ctx, colors) {
            self.send(command);
        }
        self.show_confirmation(ctx, colors);
        self.mini(ctx, colors);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save();
        self.engine.take();
    }
}

fn header_button(
    ui: &Ui,
    p: Palette,
    rect: egui::Rect,
    title: &str,
    enabled: bool,
) -> egui::Response {
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let response = ui.interact(rect, ui.id().with(title), sense);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, title));
    if enabled && (response.hovered() || response.has_focus()) {
        ui.painter().rect_filled(rect, 4, p.line);
    }
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            4,
            egui::Stroke::new(1.3_f32, p.accent),
            egui::StrokeKind::Inside,
        );
    }
    response.on_hover_text(title)
}

fn name_centered(ui: &Ui, bounds: egui::Rect, y: f32, text: &str, size: f32, color: Color32) {
    let mut job = egui::text::LayoutJob::simple(
        text.to_owned(),
        egui::FontId::proportional(size),
        color,
        bounds.width(),
    );
    job.wrap.max_rows = 1;
    job.break_on_newline = false;
    let galley = ui.fonts(|fonts| fonts.layout_job(job));
    ui.painter().with_clip_rect(bounds).galley(
        egui::pos2(bounds.center().x - galley.size().x * 0.5, y),
        galley,
        color,
    );
}

fn name_at(ui: &Ui, pos: egui::Pos2, width: f32, text: &str, size: f32, color: Color32) {
    if width <= 0.0 || text.is_empty() {
        return;
    }
    let mut job = egui::text::LayoutJob::simple(
        text.to_owned(),
        egui::FontId::proportional(size),
        color,
        width,
    );
    job.wrap.max_rows = 1;
    job.break_on_newline = false;
    ui.painter()
        .galley(pos, ui.fonts(|fonts| fonts.layout_job(job)), color);
}

fn virtual_rows(ui: &mut Ui, count: usize, height: f32, mut draw: impl FnMut(&mut Ui, usize)) {
    if count == 0 {
        return;
    }
    let stride = height + ui.spacing().item_spacing.y;
    let top = ui.next_widget_position().y;
    let clip = ui.clip_rect();
    let first = ((clip.top() - top) / stride).floor().max(0.0) as usize;
    let first = first.min(count);
    let end = (((clip.bottom() - top) / stride).ceil().max(0.0) as usize).clamp(first, count);
    if first > 0 {
        ui.add_space((first as f32 * stride - ui.spacing().item_spacing.y).max(0.0));
    }
    for index in first..end {
        ui.push_id(index, |ui| draw(ui, index));
    }
    if end < count {
        ui.add_space(((count - end) as f32 * stride - ui.spacing().item_spacing.y).max(0.0));
    }
}

fn time_text(ms: u64) -> String {
    let seconds = ms / 1000;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

fn draw_gradient(ui: &Ui, rect: egui::Rect, colors: [Color32; 4]) {
    let mut mesh = egui::Mesh::default();
    for (point, color) in [
        rect.left_top(),
        rect.right_top(),
        rect.left_bottom(),
        rect.right_bottom(),
    ]
    .into_iter()
    .zip(colors)
    {
        mesh.colored_vertex(point, color);
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 3, 2);
    ui.painter().add(egui::Shape::mesh(mesh));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::AudioFormat;

    #[test]
    fn transport_actions_remain_clickable_beside_the_track_card() {
        for (width, collapsed, scale, show_volume) in [
            (650., false, 1.0, false),
            (750., true, 1.25, false),
            (800., true, 1.5, true),
            (1192., true, 1.0, true),
        ] {
            let ctx = Context::default();
            skin::install_fonts(&ctx);
            let title = "Очень длинное название трека".repeat(12);
            let artist = "Очень длинное имя исполнителя".repeat(12);
            let mut settings = Settings::default();
            settings.collapsed = collapsed;
            settings.queue.current = Some(Track {
                title: title.clone(),
                artist: artist.clone(),
                ..Default::default()
            });
            let mut app = Juniper::from_settings(settings, PathBuf::new(), None);

            let palette = Palette::new(true, [23, 156, 255]);
            let draw = |app: &mut Juniper, events| {
                let mut input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        vec2(width, 500.),
                    )),
                    events,
                    ..Default::default()
                };
                input
                    .viewports
                    .get_mut(&egui::ViewportId::ROOT)
                    .unwrap()
                    .native_pixels_per_point = Some(scale);
                ctx.run(input, |ctx| {
                    app.rail(ctx, palette);
                    app.transport(ctx, palette);
                })
            };
            let frame = draw(&mut app, Vec::new());
            let card = frame
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Rect(rect)
                        if rect.fill == palette.tile && rect.rect.width() >= 178. =>
                    {
                        Some(rect.rect)
                    }
                    _ => None,
                })
                .expect("player card");

            for line in [&title, &artist] {
                let shape = frame.shapes.iter().find(|shape| {
                    matches!(&shape.shape, egui::Shape::Text(text) if &text.galley.job.text == line)
                }).expect("track metadata");
                assert!(shape.clip_rect.left() >= card.left() + 89.);
                assert!(shape.clip_rect.right() <= card.right() - 27.);
            }

            let content_width = width - if collapsed { 58. } else { 175. } - 12.;
            let gap = if show_volume {
                (18.0_f32 + (content_width - 700.0) * 0.10).min(52.0)
            } else {
                0.
            };
            let lyrics_center = card.right() + gap + if show_volume { 55. } else { 19. };
            let lyrics = egui::pos2(lyrics_center, card.center().y);
            draw(&mut app, click(lyrics));
            assert!(app.lyrics_open, "lyrics action missed at {width} points");

            app.state.format = Some(AudioFormat {
                codec: "alac".into(),
                bits: 24,
                sample_rate: 48_000,
                ..Default::default()
            });
            draw(&mut app, Vec::new());
            draw(&mut app, click(lyrics));
            assert!(!app.lyrics_open, "Lossless moved lyrics at {width} points");

            let view = app.view;
            draw(
                &mut app,
                click(egui::pos2(card.right() - 13., card.top() + 11.)),
            );
            assert!(app.view == view, "disabled favorite intercepted the card");

            draw(
                &mut app,
                click(egui::pos2(card.left() + 75., card.top() + 13.)),
            );
            let quality = draw(&mut app, Vec::new());
            assert!(quality.shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text == "Lossless")
            }));
            assert!(app.view == view, "Lossless intercepted the card");

            let closed = draw(&mut app, click(egui::pos2(width - 20., card.center().y)));
            assert!(
                closed.viewport_output[&egui::ViewportId::ROOT]
                    .commands
                    .contains(&egui::ViewportCommand::Close),
                "caption action missed at {width} points"
            );
        }
    }

    fn click(pos: egui::Pos2) -> Vec<egui::Event> {
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        vec![egui::Event::PointerMoved(pos), button(true), button(false)]
    }
}
