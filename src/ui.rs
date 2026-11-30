use crate::{
    art::{Art, Key},
    catalog::{ApiError, Collection, Page, Storefront, ViewQuery},
    engine::{Command, Connection, Engine, Event},
    login::Login,
    lyrics::{Lyrics, LyricsError},
    model::{EndGate, Playback, Quality, Repeat, Settings, State, Theme, Track},
    skin::{self, Icon, Palette, icon_button},
};
use eframe::egui::{
    self, Color32, Context, Frame, Layout, Margin, RichText, TextureHandle, Ui, vec2,
};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Browse,
    Search,
    ForYou,
    Library,
    Favorites,
    Queue,
    Now,
    Settings,
    Collection,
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
            Self::Now => "Сейчас играет",
            Self::Settings => "Настройки",
            Self::Collection => "Подборка",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LibraryTab {
    Songs,
    Albums,
    Playlists,
}
enum TrackAction {
    Play,
    Next,
    Queue,
    Favorite,
    Local,
    Artist,
    Copy,
    Jump(usize),
    Remove(usize),
}

struct Cover {
    texture: Option<TextureHandle>,
    accent: Option<[u8; 3]>,
    used: Instant,
    retry: Instant,
    loaded_at: Option<Instant>,
}

pub struct Juniper {
    engine: Option<Engine>,
    connection: Connection,
    settings: Settings,
    file: PathBuf,
    dirty: Option<Instant>,
    view: View,
    navigation: Vec<(View, Option<Collection>)>,
    query: String,
    focus_search: bool,
    collection: Option<Collection>,
    request: u64,
    page: Option<Result<Arc<Page>, ApiError>>,
    stores: Vec<Storefront>,
    stores_error: Option<ApiError>,
    local_mode: bool,
    library_tab: LibraryTab,
    favorite_pending: bool,
    notice: Option<(&'static str, Instant)>,
    generation: u64,
    end_gate: EndGate,
    state: State,
    synced: Instant,
    seek: Option<f64>,
    quality_info: bool,
    covers: HashMap<Key, Cover>,
    appearance: Option<(bool, [u8; 3], bool, bool)>,
    motion_allowed: bool,
    feature_started: Instant,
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
        let engine = Engine::start(cc.egui_ctx.clone()).ok();
        let connection = if let Some(engine) = &engine {
            engine.send(Command::Connect(settings.core.clone(), settings.volume));
            Connection::Connecting("Проверяем Native Core…")
        } else {
            Connection::Fault(crate::core::CoreError::Pipe)
        };
        Self {
            engine,
            connection,
            settings,
            file,
            dirty: None,
            view: View::ForYou,
            navigation: Vec::new(),
            query: String::new(),
            focus_search: false,
            collection: None,
            request: 0,
            page: None,
            stores: vec![],
            stores_error: None,
            local_mode: false,
            library_tab: LibraryTab::Songs,
            favorite_pending: false,
            notice: None,
            generation: 0,
            end_gate: EndGate::default(),
            state: State::default(),
            synced: Instant::now(),
            seek: None,
            quality_info: false,
            covers: HashMap::new(),
            appearance: None,
            motion_allowed: skin::system_allows_animations(),
            feature_started: Instant::now(),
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
                    }
                    if self.has_catalog() && !loaded {
                        self.send(Command::Storefronts);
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
                    if self.view == View::ForYou && result.is_ok() {
                        self.feature_started = Instant::now();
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
                Event::Favorite(result) => {
                    self.favorite_pending = false;
                    self.notice(match result {
                        Ok(true) => "Apple Music подтвердил добавление в избранное.",
                        Ok(false) => "Apple Music принял запрос. Добавление пока не подтверждено.",
                        Err(error) => error.message(),
                    });
                    if self.view == View::Favorites && !self.local_mode {
                        self.refresh();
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
            View::Search if !self.query.trim().is_empty() => {
                Some(ViewQuery::Search(self.query.trim().to_owned()))
            }
            View::ForYou => Some(ViewQuery::ForYou),
            View::Library if self.library_tab == LibraryTab::Songs => Some(ViewQuery::LibrarySongs),
            View::Library => Some(ViewQuery::Library),
            View::Favorites if !self.local_mode => Some(ViewQuery::Favorites(
                self.settings.favorites_playlist.clone(),
            )),
            View::Collection => self
                .collection
                .clone()
                .map(Box::new)
                .map(ViewQuery::Collection),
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
            self.refresh();
        }
    }

    fn open_collection(&mut self, collection: Collection) {
        self.remember_view();
        self.collection = Some(collection);
        self.view = View::Collection;
        self.refresh();
    }

    fn open_artist_for(&mut self, track: &Track) {
        self.open_collection(Collection {
            id: track.id.clone(),
            kind: "artist-of-song".into(),
            name: track.artist.clone(),
            artist: String::new(),
            store: track.store.clone(),
            art: None,
            genre: String::new(),
            year: String::new(),
            explicit: false,
            artist_id: None,
            release_date: String::new(),
            copyright: String::new(),
            wide_art: false,
        });
    }

    fn remember_view(&mut self) {
        if self.navigation.len() == 40 {
            self.navigation.remove(0);
        }
        self.navigation.push((self.view, self.collection.clone()));
    }

    fn go_back(&mut self) {
        if let Some((view, collection)) = self.navigation.pop() {
            self.view = view;
            self.collection = collection;
            self.refresh();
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
            self.settings.volume,
        ));
    }

    fn playable(&self) -> bool {
        matches!(self.connection, Connection::Ready { .. })
    }

    fn warm(&self, track: Track) {
        if matches!(self.state.status, Playback::Idle | Playback::Ended) {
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
            next: self
                .settings
                .queue
                .upcoming
                .first()
                .cloned()
                .filter(|_| self.settings.repeat != Repeat::One),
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
                self.favorite_pending = true;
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
        self.cover_painted(ui, rect, template, colors, (radius, 0.0));
    }

    fn cover_painted(
        &mut self,
        ui: &Ui,
        rect: egui::Rect,
        template: Option<&str>,
        colors: Palette,
        treatment: (u8, f32),
    ) {
        let (radius, drift) = treatment;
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
                pixels,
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
                ui.painter().rect_filled(rect, radius, colors.tile);
                ui.ctx().request_repaint_after(Duration::from_millis(16));
            }
            let opacity = if duration == 0.0 {
                1.0
            } else {
                1.0 - (1.0 - t).powi(3)
            };
            let ratio = rect.width() / rect.height();
            let (cx, cy) = if ratio <= 1.0 {
                (0.5 + drift, 0.5)
            } else {
                (0.5 + drift, 0.40)
            };
            let scale = 1.0 - (drift.abs() * 0.80).clamp(0.0, 0.1);
            let w = ratio.min(1.0) * scale;
            let h = (1.0 / ratio).min(1.0) * scale;
            let left = (cx - w * 0.5).clamp(0., 1. - w);
            let top = (cy - h * 0.5).clamp(0., 1. - h);
            let uv = egui::Rect::from_min_max(egui::pos2(left, top), egui::pos2(left + w, top + h));
            egui::Image::new((texture, rect.size()))
                .uv(uv)
                .corner_radius(radius)
                .tint(Color32::WHITE.gamma_multiply(opacity))
                .paint_at(ui, rect);
        } else {
            ui.painter().rect_filled(rect, radius, colors.tile);
            Icon::Note.paint(
                ui,
                rect.center(),
                (rect.width() * 0.43).clamp(13.0, 45.0),
                colors.dim,
            );
        }
    }

    fn rail(&mut self, ctx: &Context, p: Palette) {
        let collapsed = self.settings.collapsed;
        egui::SidePanel::left("rail")
            .resizable(false)
            .exact_width(if collapsed { 48.0 } else { 170.0 })
            .frame(
                Frame::new()
                    .fill(p.rail)
                    .inner_margin(Margin::symmetric(4, 5)),
            )
            .show(ctx, |ui| {
                if icon_button(ui, p, Icon::Back, "Назад", vec2(37., 35.), false).clicked() {
                    self.go_back();
                }
                if icon_button(
                    ui,
                    p,
                    Icon::Panel,
                    "Размер бокового меню",
                    vec2(37.0, 32.0),
                    false,
                )
                .clicked()
                {
                    self.settings.collapsed = !collapsed;
                    self.changed();
                }
                ui.add_space(2.0);
                for (view, icon) in [
                    (View::Search, Icon::Search),
                    (View::ForYou, Icon::Home),
                    (View::Browse, Icon::Browse),
                    (View::Library, Icon::Library),
                    (View::Favorites, Icon::Heart),
                    (View::Queue, Icon::List),
                ] {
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
    }

    fn heading(&mut self, ui: &mut Ui, p: Palette) {
        if self.view == View::Collection {
            return;
        }
        if self.view == View::ForYou {
            ui.add_space(10.0);
        }
        let title = if self.view == View::Collection {
            self.collection
                .as_ref()
                .map_or(self.view.title(), |item| &item.name)
        } else {
            self.view.title()
        }
        .to_owned();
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
            let width = ui.available_width().min(580.0);
            let input = skin::field(
                ui,
                p,
                egui::TextEdit::singleline(&mut self.query)
                    .id_source("catalog-search")
                    .hint_text(RichText::new("Песня, альбом или исполнитель").color(p.dim))
                    .char_limit(200),
                width,
                true,
            );
            if std::mem::take(&mut self.focus_search) {
                input.request_focus();
            }
            if input.changed() {
                self.refresh();
            }
        }
        if self.view == View::Library {
            ui.horizontal(|ui| {
                let mut changed = false;
                for (tab, label) in [
                    (LibraryTab::Songs, "Песни"),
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
        if self.view == View::Favorites {
            ui.horizontal(|ui| {
                let changed = ui
                    .selectable_value(&mut self.local_mode, false, "Apple Music")
                    .changed()
                    | ui.selectable_value(&mut self.local_mode, true, "На этом ПК")
                        .changed();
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
            View::Settings => {
                self.settings_ui(ui, p);
                return;
            }
            View::Now => {
                self.now(ui, p);
                return;
            }
            View::Queue => {
                self.queue(ui, p);
                return;
            }
            View::Favorites if self.local_mode => {
                let list = self.settings.local_favorites.clone();
                if list.is_empty() {
                    self.empty(
                        ui,
                        p,
                        "Сохраните песню в локальное избранное через меню трека.",
                    );
                }
                self.tracks(ui, p, &list, false);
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
                    if page
                        .collection
                        .as_ref()
                        .is_some_and(|artist| artist.kind == "artists")
                    {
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
                            if self.view != View::Collection || group.tracks.is_empty() {
                                ui.label(skin::heading(&group.title, 19.));
                            }
                            if !group.collections.is_empty() {
                                self.cards(ui, p, &group.collections);
                            }
                            if !group.tracks.is_empty() {
                                self.tracks(ui, p, &group.tracks, false);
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

    fn cards(&mut self, ui: &mut Ui, p: Palette, list: &[Collection]) {
        let width = ui.available_width().max(60.0);
        let gap = if self.view == View::ForYou { 20. } else { 12. };
        let columns = if matches!(self.view, View::Collection | View::ForYou) {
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
        };
        let size = ((width - gap * (columns - 1) as f32) / columns as f32).min(246.);
        let height = size + 48.0;
        virtual_rows(ui, list.len().div_ceil(columns), height, |ui, row| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for item in &list[row * columns..(row * columns + columns).min(list.len())] {
                    let (rect, response) =
                        ui.allocate_exact_size(vec2(size, height), egui::Sense::click());
                    response.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &item.name)
                    });
                    if response.hovered() || response.has_focus() {
                        ui.painter().rect_filled(rect.expand(3.0), 8, p.selected());
                    }
                    let cover = egui::Rect::from_min_size(rect.min, vec2(size, size));
                    self.cover(ui, cover, item.art.as_deref(), p);
                    name_at(
                        ui,
                        rect.left_top() + vec2(0.0, size + 10.0),
                        size,
                        &item.name,
                        14.0,
                        p.text,
                    );
                    name_at(
                        ui,
                        rect.left_top() + vec2(0.0, size + 29.0),
                        size,
                        &item.artist,
                        12.0,
                        p.dim,
                    );
                    if response.clicked() {
                        self.open_collection(item.clone());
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
            let title = track.explicit.then(|| format!("{}  ᴱ", track.title));
            name_at(
                ui,
                egui::pos2(starts[0] + 9., y),
                columns[0] - starts[0] - 44.,
                title.as_deref().unwrap_or(&track.title),
                13.,
                if current { p.accent } else { p.text },
            );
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
        let local = self
            .settings
            .local_favorites
            .iter()
            .any(|candidate| candidate.same_song(track));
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
                "Добавить в Избранное",
                playable && self.has_catalog() && !self.favorite_pending,
                TrackAction::Favorite,
            ),
            (
                if local {
                    "Убрать из локального избранного"
                } else {
                    "В локальное избранное"
                },
                playable,
                TrackAction::Local,
            ),
            (
                "Открыть артиста",
                playable && self.has_catalog(),
                TrackAction::Artist,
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
        if let Some(track) = self.settings.queue.current.clone() {
            ui.label(RichText::new("Текущий трек").size(18.0).strong());
            self.tracks(ui, p, std::slice::from_ref(&track), false);
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new("Далее").size(19.0).strong());
            if !self.settings.queue.upcoming.is_empty() && ui.button("Очистить").clicked() {
                self.settings.queue.upcoming.clear();
                self.changed();
            }
        });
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
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for (index, item) in picks.into_iter().enumerate() {
                    let (rect, response) =
                        ui.allocate_exact_size(vec2(width, height), egui::Sense::click());
                    response.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &item.name)
                    });
                    if index == 0
                        && self.settings.animations
                        && self.motion_allowed
                        && ui.is_rect_visible(rect)
                        && (response.hovered()
                            || self.feature_started.elapsed() < Duration::from_secs(11))
                        && ui.ctx().input(|i| i.focused)
                    {
                        let phase = ui.ctx().input(|i| i.time) * 0.5;
                        let intro = ui.ctx().animate_bool_with_time(
                            response.id.with("cover-drift"),
                            true,
                            0.22,
                        );
                        let drift = (phase.sin() as f32) * 0.036 * intro;
                        self.cover_painted(ui, rect, item.art.as_deref(), p, (11, drift));
                        ui.ctx().request_repaint_after(Duration::from_millis(66));
                    } else {
                        if index == 0 && self.settings.animations && self.motion_allowed {
                            ui.ctx().animate_bool_with_time(
                                response.id.with("cover-drift"),
                                false,
                                0.0,
                            );
                        }
                        self.cover_rounded(ui, rect, item.art.as_deref(), p, 11);
                    }
                    rounded_footer(ui, rect, 11., 106.);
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
                        Color32::WHITE,
                    );
                    name_at(
                        ui,
                        egui::pos2(x, bottom - 23.),
                        title_width,
                        subtitle,
                        12.,
                        Color32::from_gray(225),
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
            if !group.collections.is_empty() {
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
            self.cover(ui, rect, item.art.as_deref(), p);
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
                                    genre: String::new(),
                                    year: String::new(),
                                    explicit: false,
                                    artist_id: None,
                                    release_date: String::new(),
                                    copyright: String::new(),
                                    wide_art: false,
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
        self.settings.queue.upcoming = tracks;
        self.settings.shuffle = shuffle;
        if shuffle {
            self.settings.queue.shuffle();
        }
        self.next(false);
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
            let height = (width * 0.39).clamp(180., 430.);
            let (space, _) = ui.allocate_exact_size(vec2(width, height), egui::Sense::hover());
            let original_clip = ui.clip_rect();
            let full =
                egui::Rect::from_min_max(space.min - vec2(40., 23.), space.max + vec2(40., 82.));
            ui.set_clip_rect(original_clip.expand2(vec2(40., 23.)));
            self.cover_painted(ui, full, Some(template), p, (0, 0.0));
            let tint = self.covers.iter().find_map(|(key, cover)| {
                if key.template == template {
                    cover.accent
                } else {
                    None
                }
            });
            let tone = tint.map_or(p.rail, |[r, g, b]| {
                skin::mix(p.base, Color32::from_rgb(r, g, b), 0.58)
            });
            let fade = egui::Rect::from_min_max(
                egui::pos2(full.left(), full.top() + full.height() * 0.42),
                full.max,
            );
            draw_gradient(
                ui,
                fade,
                [Color32::TRANSPARENT, Color32::TRANSPARENT, tone, tone],
            );
            ui.set_clip_rect(original_clip);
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
                    let about = skin::circle_button(ui, p, Icon::Info, "Об исполнителе", 43., true);
                    let popup = about.id.with("artist-info");
                    if about.clicked() {
                        ui.memory_mut(|m| m.toggle_popup(popup));
                    }
                    egui::popup_below_widget(
                        ui,
                        popup,
                        &about,
                        egui::PopupCloseBehavior::CloseOnClickOutside,
                        |ui| {
                            ui.set_width(245.0);
                            ui.add(egui::Label::new(skin::heading(&item.name, 19.)).truncate());
                            if !item.genre.is_empty() {
                                ui.label(&item.genre);
                            }
                        },
                    );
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
                        ui.label(skin::heading("Популярные песни", 17.));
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
            ui.label(skin::heading("Популярные песни", 17.));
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
                ui.label(skin::heading(&group.title, 17.));
                self.cards(ui, p, &group.collections);
                ui.add_space(22.);
            }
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
            self.send(Command::Lyrics(self.lyrics_id, None));
        } else {
            self.send(Command::Lyrics(self.lyrics_id, track));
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
                    .show(ui, |ui| match lyrics.as_ref() {
                        Lyrics::Instrumental => {
                            ui.label("Инструментальный трек");
                        }
                        Lyrics::Plain(text) => {
                            ui.label(RichText::new(text).size(20.));
                        }
                        Lyrics::Timed(lines) => {
                            let pos = self.position();
                            let index = lines
                                .partition_point(|line| line.time <= pos)
                                .checked_sub(1);
                            let moved = self.lyric_focus != index;
                            self.lyric_focus = index;
                            let seekable =
                                matches!(self.state.status, Playback::Playing | Playback::Paused);
                            ui.add_space(15.);
                            for (i, line) in lines.iter().enumerate() {
                                if line.text.is_empty() {
                                    ui.add_space(12.);
                                    continue;
                                }
                                let style = skin::heading(&line.text, 24.)
                                    .color(if Some(i) == index { p.text } else { p.dim });
                                let response = ui.add(
                                    egui::Label::new(style).wrap().sense(egui::Sense::click()),
                                );
                                if moved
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
                                        position: line.time.min(self.duration()),
                                        quality: self.settings.quality,
                                    });
                                }
                                ui.add_space(18.);
                            }
                        }
                    });
                ui.label(RichText::new("Тексты · LRCLIB").size(11.).color(p.dim));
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

    fn settings_ui(&mut self, ui: &mut Ui, p: Palette) {
        ui.label(RichText::new("Apple Music").size(21.0).strong());
        ui.label(RichText::new(self.connection_message()).color(p.dim));
        if let Connection::Ready {
            store: Some(store), ..
        } = &self.connection
        {
            let name = self
                .stores
                .iter()
                .find(|entry| &entry.id == store)
                .map_or(store.as_str(), |s| &s.name);
            ui.label(format!("Регион аккаунта · {name}"));
        }
        let connecting = matches!(self.connection, Connection::Connecting(_));
        let embedded_auth = match self.connection {
            Connection::Ready { embedded_auth, .. } | Connection::SignedOut { embedded_auth } => {
                embedded_auth
            }
            _ => false,
        };
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(!connecting, egui::Button::new("Переподключить ядро"))
                .clicked()
            {
                self.reconnect();
            }
            if ui
                .add_enabled(embedded_auth, egui::Button::new("Войти в Apple Music"))
                .clicked()
            {
                self.login.start();
                self.state = State::default();
                self.send(Command::Authenticate);
            }
        });
        if !embedded_auth
            && matches!(
                self.connection,
                Connection::Ready { .. } | Connection::SignedOut { .. }
            )
        {
            ui.label(
                RichText::new(
                    "Для входа внутри Juniper соберите amcore-juniper.exe из папки core-auth.",
                )
                .color(p.dim),
            );
        }
        ui.add_space(10.0);
        ui.collapsing("Пути Native Core", |ui| {
            let paths = &mut self.settings.core;
            let mut changed = false;
            for (name, value) in [
                ("amcore.exe", &mut paths.exe), ("Папка данных", &mut paths.data),
                ("Папка runtime", &mut paths.runtime), ("Папка сессии", &mut paths.session),
            ] {
                ui.label(name);
                changed |= ui.add_sized([ui.available_width().min(580.0), 29.0],
                    egui::TextEdit::singleline(value).hint_text("Автоматически")).changed();
            }
            ui.label(RichText::new("Относительные пути считаются от папки Juniper. Новая папка сессии шифруется автоматически.").color(p.dim));
            if changed { self.changed(); }
            if ui.add_enabled(!connecting, egui::Button::new("Применить пути")).clicked() {
                self.reconnect();
            }
        });
        section(ui, "Звук");
        ui.horizontal(|ui| {
            ui.label("Громкость");
            self.volume(ui, p, 140.);
        });
        let supports_aac = !matches!(self.connection, Connection::Ready { aac: false, .. });
        let last = self.settings.quality;
        ui.horizontal_wrapped(|ui| {
            ui.label("Качество");
            for quality in Quality::ALL {
                ui.add_enabled_ui(quality != Quality::Aac || supports_aac, |ui| {
                    ui.selectable_value(&mut self.settings.quality, quality, quality.label());
                });
            }
        });
        if self.settings.quality != last {
            self.changed();
        }
        ui.label(
            RichText::new(
                "Выбранное качество применяется при следующем запуске трека или перемотке.",
            )
            .color(p.dim),
        );
        if ui
            .add_enabled(
                matches!(self.state.status, Playback::Playing | Playback::Paused),
                egui::Button::new("Применить к текущему треку"),
            )
            .clicked()
        {
            self.send(Command::Seek {
                position: self.position(),
                quality: self.settings.quality,
            });
        }
        section(ui, "Внешний вид");
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            ui.label("Тема");
            for (theme, name) in [
                (Theme::System, "Системная"),
                (Theme::Light, "Светлая"),
                (Theme::Dark, "Тёмная"),
            ] {
                changed |= ui
                    .selectable_value(&mut self.settings.appearance, theme, name)
                    .changed();
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Акцент");
            changed |= ui
                .color_edit_button_srgb(&mut self.settings.accent)
                .changed();
            changed |= ui
                .checkbox(&mut self.settings.cover_accent, "Из обложки текущего трека")
                .changed();
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Плотность");
            changed |= ui
                .selectable_value(&mut self.settings.compact, false, "Обычная")
                .changed();
            changed |= ui
                .selectable_value(&mut self.settings.compact, true, "Компактная")
                .changed();
        });
        changed |= ui
            .checkbox(&mut self.settings.collapsed, "Свернуть боковое меню")
            .changed();
        changed |= ui
            .checkbox(&mut self.settings.mini, "Открыть отдельный мини-плеер")
            .changed();
        changed |= ui
            .checkbox(&mut self.settings.animations, "Анимации интерфейса")
            .changed();
        changed |= ui
            .checkbox(&mut self.settings.glass, "Полупрозрачные панели")
            .changed();
        if changed {
            self.changed();
            ui.ctx().set_theme(skin::theme(self.settings.appearance));
        }
    }

    fn now(&mut self, ui: &mut Ui, p: Palette) {
        let Some(track) = self.settings.queue.current.clone() else {
            self.empty(
                ui,
                p,
                "Выберите песню, чтобы открыть обложку и детали воспроизведения.",
            );
            return;
        };
        let size = (ui.available_width() - 10.0).clamp(110.0, 374.0);
        ui.vertical_centered(|ui| {
            ui.add_space(12.0);
            let (cover, _) = ui.allocate_exact_size(vec2(size, size), egui::Sense::hover());
            self.cover(ui, cover, track.art.as_deref(), p);
            ui.add_space(5.0);
            ui.label(RichText::new(&track.title).size(27.0).strong());
            ui.label(RichText::new(&track.artist).size(16.0).color(p.dim));
            if !track.album.is_empty() {
                ui.label(RichText::new(&track.album).size(13.0).color(p.dim));
            }
            self.quality_badge(ui, p);
        });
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
                ui.horizontal(|ui| {
                    if width >= 940. {
                        ui.add_space(46.);
                    }
                    self.transport_controls(ui, p, width < 600.);
                    if width >= 950. {
                        ui.add_space((width * 0.07).min(78.));
                    }
                    let room = (width * 0.37).clamp(178., 412.);
                    let (card, _) = ui.allocate_exact_size(vec2(room, 52.), egui::Sense::hover());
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
                    let span = (card.right() - x - 8.0).max(10.0);
                    let title = track.as_ref().map_or("Выберите трек", |t| &t.title);
                    let artist = match self.state.status {
                        Playback::Buffering => "Буферизация…",
                        Playback::Error => "Ошибка воспроизведения",
                        _ => track.as_ref().map_or("", |t| t.artist.as_str()),
                    };
                    let info = ui.interact(
                        egui::Rect::from_min_max(
                            card.min,
                            egui::pos2(card.right(), card.bottom() - 11.),
                        ),
                        ui.id().with("now-playing-header"),
                        egui::Sense::click(),
                    );
                    if info.clicked() && track.is_some() {
                        self.navigate(View::Now);
                    }
                    let center = x + span * 0.5;
                    let playing_album = track.as_ref().and_then(|track| {
                        (!track.album.is_empty()
                            && !artist.is_empty()
                            && self.state.status != Playback::Buffering
                            && self.state.status != Playback::Error)
                            .then(|| format!("{artist} — {}", track.album))
                    });
                    name_centered(
                        ui,
                        egui::pos2(center, card.top() + 5.),
                        (span - 62.).max(12.),
                        title,
                        13.,
                        p.text,
                    );
                    name_centered(
                        ui,
                        egui::pos2(center, card.top() + 23.),
                        (span - 34.).max(12.),
                        playing_album.as_deref().unwrap_or(artist),
                        12.,
                        p.dim,
                    );
                    if let Some(track) = &track {
                        let button = egui::Rect::from_min_size(
                            egui::pos2(card.right() - 24., card.top() + 2.),
                            vec2(22., 18.),
                        );
                        let response = ui
                            .put(button, egui::Button::new(" ").frame(false))
                            .on_hover_text("В избранное Apple Music");
                        Icon::Star.paint(ui, response.rect.center(), 14., p.dim);
                        if response.clicked() && self.has_catalog() && !self.favorite_pending {
                            self.track_action(track, TrackAction::Favorite);
                        }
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
                        let button = ui
                            .put(rect, egui::Button::new(" ").frame(false))
                            .on_hover_text("Детали качества");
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
                                    let (rect, _) = ui
                                        .allocate_exact_size(vec2(48., 42.), egui::Sense::hover());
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
                                        self.navigate(View::Settings);
                                        ui.memory_mut(|memory| memory.close_popup());
                                    }
                                });
                            },
                        );
                    }
                    self.header_progress(ui, p, card, x);
                    if width >= 700. {
                        let volume =
                            icon_button(ui, p, Icon::Volume, "Громкость", vec2(33., 33.), false);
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
                                ui.horizontal(|ui| self.volume(ui, p, 118.));
                            },
                        );
                    }
                    if icon_button(
                        ui,
                        p,
                        Icon::Lyrics,
                        "Текст песни",
                        vec2(32., 33.),
                        self.lyrics_open,
                    )
                    .clicked()
                    {
                        self.lyrics_open = !self.lyrics_open;
                        self.refresh_lyrics();
                    }
                    if icon_button(ui, p, Icon::List, "Очередь", vec2(31., 32.), false).clicked()
                    {
                        self.navigate(View::Queue);
                    }
                    if width >= 760.
                        && icon_button(ui, p, Icon::Mini, "Мини-плеер", vec2(31., 32.), false)
                            .clicked()
                    {
                        self.settings.mini = !self.settings.mini;
                        self.changed();
                    }
                    let drag_width = (ui.available_width() - 100.).max(1.);
                    let (_, drag) = ui
                        .allocate_exact_size(vec2(drag_width, 49.), egui::Sense::click_and_drag());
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
                        if icon_button(ui, p, icon, label, vec2(30., 33.), false).clicked() {
                            ctx.send_viewport_cmd(command);
                        }
                    }
                });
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
            self.navigate(View::Now);
        }
        response.on_hover_text("Открыть экран текущего трека");
    }

    fn transport_controls(&mut self, ui: &mut Ui, p: Palette, compact: bool) {
        ui.horizontal(|ui| {
            let shuffle = self.settings.shuffle;
            if !compact
                && icon_button(
                    ui,
                    p,
                    Icon::Shuffle,
                    "Перемешать очередь",
                    vec2(27.0, 31.0),
                    shuffle,
                )
                .clicked()
            {
                self.settings.shuffle = !shuffle;
                if !shuffle {
                    self.settings.queue.shuffle();
                }
                self.changed();
            }
            if icon_button(
                ui,
                p,
                Icon::Previous,
                "Предыдущий трек",
                vec2(29.0, 31.0),
                false,
            )
            .clicked()
            {
                self.previous();
            }
            let (icon, label) =
                if matches!(self.state.status, Playback::Playing | Playback::Buffering) {
                    (Icon::Pause, "Пауза")
                } else {
                    (Icon::Play, "Воспроизвести")
                };
            if icon_button(ui, p, icon, label, vec2(41.0, 39.0), false).clicked() {
                self.toggle();
            }
            if icon_button(ui, p, Icon::Next, "Следующий трек", vec2(29.0, 31.0), false).clicked()
            {
                self.next(false);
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
                    vec2(27.0, 31.0),
                    repeat != Repeat::Off,
                )
                .clicked()
            {
                self.settings.repeat = repeat.toggle();
                self.changed();
            }
        });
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

    fn volume(&mut self, ui: &mut Ui, p: Palette, width: f32) {
        let response = ui
            .scope(|ui| {
                ui.spacing_mut().slider_width = width;
                ui.add(egui::Slider::new(&mut self.settings.volume, 0.0..=100.0).show_value(false))
            })
            .inner
            .on_hover_text(format!("Громкость · {:.0}%", self.settings.volume));
        if response.changed() {
            self.send(Command::Volume(self.settings.volume));
            self.changed();
        }
        let (rect, _) = ui.allocate_exact_size(vec2(20.0, 24.0), egui::Sense::hover());
        Icon::Volume.paint(ui, rect.center(), 17.0, p.dim);
    }

    fn quality_badge(&mut self, ui: &mut Ui, p: Palette) {
        if let Some(quality) = self
            .state
            .format
            .as_ref()
            .and_then(|format| format.quality())
            && ui.button(RichText::new(quality).color(p.accent)).clicked()
        {
            self.quality_info = true;
        }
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
                .with_min_inner_size([350.0, 170.0]),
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
                        self.transport_controls(ui, p, false);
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
                && !ctx.input(|i| i.viewport().maximized.unwrap_or(false))
            {
                self.settings.window = size;
                self.changed();
            }
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::L)) {
            self.navigate(View::Search);
            self.focus_search = true;
        }
        if ctx.memory(|m| m.focused().is_none())
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Space))
        {
            self.toggle();
        }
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
        self.rail(ctx, colors);
        self.transport(ctx, colors);
        self.lyrics_panel(ctx, colors);
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(colors.base)
                    .inner_margin(Margin::symmetric(38, 23)),
            )
            .show(ctx, |ui| {
                if self.view == View::Collection
                    && self
                        .collection
                        .as_ref()
                        .is_some_and(|item| item.kind.starts_with("artist"))
                {
                    let art = self
                        .page
                        .as_ref()
                        .and_then(|page| page.as_ref().ok())
                        .and_then(|page| page.collection.as_ref())
                        .and_then(|item| item.art.as_ref());
                    let artist_accent = art.and_then(|template| {
                        self.covers.iter().find_map(|(key, cover)| {
                            if &key.template == template {
                                cover.accent
                            } else {
                                None
                            }
                        })
                    });
                    paint_artist_background(ui, colors, artist_accent);
                }
                self.heading(ui, colors);
                let scroll_key = if self.view == View::Search {
                    "search".into()
                } else {
                    self.request.to_string()
                };
                egui::ScrollArea::vertical()
                    .id_salt(scroll_key)
                    .auto_shrink([false, false])
                    .show(ui, |ui| self.content(ui, colors));
            });
        self.resize_grip(ctx);
        self.quality_info(ctx, colors);
        if let Some(command) = self.login.show(ctx, colors) {
            self.send(command);
        }
        self.mini(ctx, colors);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save();
        self.engine.take();
    }
}

fn section(ui: &mut Ui, title: &str) {
    ui.add_space(15.0);
    ui.separator();
    ui.add_space(9.0);
    ui.label(RichText::new(title).size(21.0).strong());
}

fn name_centered(ui: &Ui, point: egui::Pos2, width: f32, text: &str, size: f32, color: Color32) {
    let mut job = egui::text::LayoutJob::simple(
        text.to_owned(),
        egui::FontId::proportional(size),
        color,
        width,
    );
    job.wrap.max_rows = 1;
    job.break_on_newline = false;
    let galley = ui.fonts(|fonts| fonts.layout_job(job));
    ui.painter().galley(
        egui::pos2(point.x - galley.size().x * 0.5, point.y),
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

fn paint_artist_background(ui: &Ui, p: Palette, artwork: Option<[u8; 3]>) {
    let c = |a, b, c| Color32::from_rgb(a, b, c);
    let palette = if ui.ctx().theme() == egui::Theme::Dark {
        [c(53, 52, 67), c(81, 64, 72), c(86, 64, 66), c(108, 87, 99)]
    } else {
        [c(227, 221, 230), c(232, 216, 216), p.base, c(229, 219, 222)]
    };
    let palette = artwork.map_or(palette, |[r, g, b]| {
        let tone = c(r, g, b);
        [0.50, 0.34, 0.60, 0.45].map(|weight| skin::mix(p.base, tone, weight))
    });
    draw_gradient(ui, ui.max_rect().expand(42.), palette);
}

fn rounded_footer(ui: &Ui, rect: egui::Rect, radius: f32, height: f32) {
    let top = rect.bottom() - height;
    let mut mesh = egui::Mesh::default();
    let mut y_values = vec![top, rect.bottom() - radius];
    y_values.extend((1..=8).map(|step| rect.bottom() - radius + radius * step as f32 / 8.0));
    for (index, y) in y_values.into_iter().enumerate() {
        let d = (y - rect.bottom() + radius).max(0.0).min(radius);
        let inset = radius - (radius * radius - d * d).max(0.0).sqrt();
        let opacity = ((y - top) / height * 205.0) as u8;
        let color = Color32::from_black_alpha(opacity);
        mesh.colored_vertex(egui::pos2(rect.left() + inset, y), color);
        mesh.colored_vertex(egui::pos2(rect.right() - inset, y), color);
        if index > 0 {
            let vertex = (index * 2) as u32;
            mesh.add_triangle(vertex - 2, vertex - 1, vertex);
            mesh.add_triangle(vertex - 1, vertex + 1, vertex);
        }
    }
    ui.painter().add(egui::Shape::mesh(mesh));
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
