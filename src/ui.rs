use crate::{
    art::{Art, Key},
    catalog::{ApiError, Collection, Page, Storefront, ViewQuery},
    engine::{Command, Connection, Engine, Event},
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
            Self::ForYou => "Для вас",
            Self::Library => "Медиатека",
            Self::Favorites => "Избранное",
            Self::Queue => "Очередь",
            Self::Now => "Сейчас играет",
            Self::Settings => "Настройки",
            Self::Collection => "Подборка",
        }
    }
}

enum TrackAction {
    Play,
    Next,
    Queue,
    Favorite,
    Local,
    Jump(usize),
    Remove(usize),
}

struct Cover {
    texture: Option<TextureHandle>,
    accent: Option<[u8; 3]>,
    used: Instant,
    retry: Instant,
}

pub struct Juniper {
    engine: Option<Engine>,
    connection: Connection,
    settings: Settings,
    file: PathBuf,
    dirty: Option<Instant>,
    view: View,
    back: View,
    query: String,
    focus_search: bool,
    collection: Option<Collection>,
    request: u64,
    page: Option<Result<Arc<Page>, ApiError>>,
    stores: Vec<Storefront>,
    stores_error: Option<ApiError>,
    local_mode: bool,
    favorite_pending: bool,
    notice: Option<(&'static str, Instant)>,
    generation: u64,
    end_gate: EndGate,
    state: State,
    synced: Instant,
    seek: Option<f64>,
    quality_info: bool,
    covers: HashMap<Key, Cover>,
    appearance: Option<(bool, [u8; 3])>,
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
            view: View::Browse,
            back: View::Browse,
            query: String::new(),
            focus_search: false,
            collection: None,
            request: 0,
            page: None,
            stores: vec![],
            stores_error: None,
            local_mode: false,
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
                    let loaded = self.has_catalog();
                    self.connection = connection;
                    if matches!(
                        self.connection,
                        Connection::Fault(_) | Connection::SignedOut | Connection::ProtectionFailed
                    ) {
                        self.state = State::default();
                        self.seek = None;
                        self.favorite_pending = false;
                    }
                    if self.has_catalog() && !loaded {
                        self.send(Command::Storefronts);
                        self.refresh();
                    }
                }
                Event::Page(id, result) if id == self.request => {
                    self.page = Some(result.map(Arc::new))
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
                Event::Notice(message) => self.notice(message),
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
            View::Library => Some(ViewQuery::Library),
            View::Favorites if !self.local_mode => Some(ViewQuery::Favorites(
                self.settings.favorites_playlist.clone(),
            )),
            View::Collection => self.collection.clone().map(ViewQuery::Collection),
            _ => None,
        };
        self.send(Command::Page(
            self.request,
            query.filter(|_| self.has_catalog()),
        ));
    }

    fn navigate(&mut self, target: View) {
        if target != self.view {
            self.view = target;
            self.refresh();
        }
    }

    fn open_collection(&mut self, collection: Collection) {
        if self.view != View::Collection {
            self.back = self.view;
        }
        self.collection = Some(collection);
        self.view = View::Collection;
        self.refresh();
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
        self.changed();
        self.send(Command::Play {
            generation: self.generation,
            track,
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
        if !ui.is_rect_visible(rect) {
            return;
        }
        let texture = template.and_then(|template| {
            let physical = (rect.width() * ui.ctx().pixels_per_point()).ceil() as u32;
            let pixels = [64, 128, 256, 384, 512, 768]
                .into_iter()
                .find(|size| *size >= physical)
                .unwrap_or(768);
            let key = Key {
                template: template.to_owned(),
                pixels,
            };
            let now = Instant::now();
            if let Some(cover) = self.covers.get_mut(&key) {
                cover.used = now;
                if let Some(texture) = &cover.texture {
                    return Some(texture.id());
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
                    },
                );
                self.prune_covers();
            }
            None
        });
        if let Some(texture) = texture {
            egui::Image::new((texture, rect.size()))
                .corner_radius(7)
                .paint_at(ui, rect);
        } else {
            ui.painter().rect_filled(rect, 7, colors.tile);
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
            .exact_width(if collapsed { 58.0 } else { 192.0 })
            .frame(
                Frame::new()
                    .fill(p.rail)
                    .inner_margin(Margin::symmetric(10, 14)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(vec2(36.0, 36.0), egui::Sense::hover());
                    ui.painter().rect_filled(rect, 10, p.accent);
                    Icon::Note.paint(ui, rect.center(), 22.0, p.on_accent);
                    if !collapsed {
                        ui.label(RichText::new("Juniper").size(23.0).strong());
                    }
                });
                ui.add_space(18.0);
                for (view, icon) in [
                    (View::Browse, Icon::Browse),
                    (View::Search, Icon::Search),
                    (View::ForYou, Icon::Spark),
                    (View::Library, Icon::Library),
                    (View::Favorites, Icon::Heart),
                    (View::Queue, Icon::List),
                ] {
                    let width = ui.available_width();
                    let (rect, response) =
                        ui.allocate_exact_size(vec2(width, 39.0), egui::Sense::click());
                    let selected = self.view == view;
                    response.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, view.title())
                    });
                    if selected || response.hovered() || response.has_focus() {
                        ui.painter().rect_filled(rect, 8, p.selected());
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
                        if icon_button(
                            ui,
                            p,
                            Icon::Settings,
                            "Настройки",
                            vec2(36., 34.),
                            self.view == View::Settings,
                        )
                        .clicked()
                        {
                            self.navigate(View::Settings);
                        }
                        if icon_button(ui, p, Icon::Panel, "Развернуть меню", vec2(36., 34.), false)
                            .clicked()
                        {
                            self.settings.collapsed = false;
                            self.changed();
                        }
                    } else {
                        ui.horizontal(|ui| {
                            if icon_button(
                                ui,
                                p,
                                Icon::Settings,
                                "Настройки",
                                vec2(36., 34.),
                                self.view == View::Settings,
                            )
                            .clicked()
                                || ui.button("Настройки").clicked()
                            {
                                self.navigate(View::Settings);
                            }
                            if icon_button(
                                ui,
                                p,
                                Icon::Panel,
                                "Свернуть меню",
                                vec2(30., 34.),
                                false,
                            )
                            .clicked()
                            {
                                self.settings.collapsed = true;
                                self.changed();
                            }
                        });
                        let (label, color) = if self.has_catalog() {
                            ("Apple Music", p.accent)
                        } else if matches!(self.connection, Connection::Connecting(_)) {
                            ("Подключение…", p.dim)
                        } else {
                            ("Подключить Apple Music", p.dim)
                        };
                        if ui
                            .link(RichText::new(label).color(color).size(12.0))
                            .clicked()
                        {
                            self.navigate(View::Settings);
                        }
                    }
                });
            });
    }

    fn heading(&mut self, ui: &mut Ui, p: Palette) {
        if self.view == View::Collection && ui.link("‹ Назад").clicked() {
            self.navigate(self.back);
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
                    egui::Label::new(RichText::new(title).size(34.0).strong()).truncate(),
                );
                ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                    self.storefront_picker(ui)
                });
            } else {
                ui.add(egui::Label::new(RichText::new(title).size(34.0).strong()).truncate());
            }
        });
        if self.view == View::Search {
            let input = ui.add_sized(
                [ui.available_width().min(580.0), 36.0],
                egui::TextEdit::singleline(&mut self.query)
                    .id_source("catalog-search")
                    .hint_text("Песня, альбом или исполнитель")
                    .char_limit(200),
            );
            if std::mem::take(&mut self.focus_search) {
                input.request_focus();
            }
            if input.changed() {
                self.refresh();
            }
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
        ui.separator();
        ui.add_space(9.0);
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
            Some(Ok(page)) if page.empty() => {
                let text = if self.view == View::Search {
                    "По этому запросу ничего не найдено."
                } else {
                    "В этом разделе пока нет музыки."
                };
                self.empty(ui, p, text);
            }
            Some(Ok(page)) => {
                for group in &page.groups {
                    if !group.tracks.is_empty() || !group.collections.is_empty() {
                        ui.label(RichText::new(&group.title).size(21.0).strong());
                        if !group.collections.is_empty() {
                            self.cards(ui, p, &group.collections);
                        }
                        if !group.tracks.is_empty() {
                            self.tracks(ui, p, &group.tracks, false);
                        }
                        ui.add_space(20.0);
                    }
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
        let gap = 12.0;
        let columns = (((width + gap) / if self.settings.compact { 140.0 } else { 164.0 }).floor()
            as usize)
            .max(2);
        let size = ((width - gap * (columns - 1) as f32) / columns as f32).min(200.0);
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
        let height = if self.settings.compact { 43.0 } else { 54.0 };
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
                egui::Stroke::new(0.65, p.line),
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
        let art = height - 12.0;
        let cover =
            egui::Rect::from_min_size(rect.left_center() + vec2(7.0, -art / 2.0), vec2(art, art));
        self.cover(ui, cover, track.art.as_deref(), p);
        let start = cover.right() + 11.0;
        let meta = rect.width() > 600.0;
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
            egui::pos2(start, rect.center().y - 17.0),
            title_width,
            &track.title,
            14.0,
            if current { p.accent } else { p.text },
        );
        name_at(
            ui,
            egui::pos2(start, rect.center().y + 2.0),
            title_width,
            &track.artist,
            12.0,
            p.dim,
        );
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

    fn track_menu(&mut self, ui: &mut Ui, track: &Track, queue_index: Option<usize>) {
        let local = self
            .settings
            .local_favorites
            .iter()
            .any(|candidate| candidate.same_song(track));
        for (label, enabled, action) in [
            (
                "Воспроизвести",
                track.playable() && self.playable(),
                queue_index.map_or(TrackAction::Play, TrackAction::Jump),
            ),
            ("Играть следующей", track.playable(), TrackAction::Next),
            ("Добавить в очередь", track.playable(), TrackAction::Queue),
            (
                "В избранное Apple Music",
                track.playable() && self.has_catalog() && !self.favorite_pending,
                TrackAction::Favorite,
            ),
            (
                if local {
                    "Убрать из локального избранного"
                } else {
                    "В локальное избранное"
                },
                track.playable(),
                TrackAction::Local,
            ),
        ] {
            if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
                self.track_action(track, action);
                ui.close_menu();
                ui.memory_mut(|memory| memory.close_popup());
            }
        }
        if let Some(index) = queue_index
            && ui.button("Убрать из очереди").clicked()
        {
            self.track_action(track, TrackAction::Remove(index));
            ui.close_menu();
            ui.memory_mut(|memory| memory.close_popup());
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

    fn connection_message(&self) -> &'static str {
        match &self.connection {
            Connection::Connecting(message) => message,
            Connection::Ready {
                catalog_error: Some(error),
                ..
            } => error.message(),
            Connection::Ready { .. } => "Аккаунт Apple Music подключён.",
            Connection::SignedOut => "Войдите в Apple Music, чтобы слушать музыку с подпиской.",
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
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(!connecting, egui::Button::new("Переподключить ядро"))
                .clicked()
            {
                self.reconnect();
            }
            if ui
                .add_enabled(
                    matches!(
                        self.connection,
                        Connection::SignedOut | Connection::Ready { .. }
                    ),
                    egui::Button::new("Войти в Apple Music"),
                )
                .clicked()
            {
                self.connection = Connection::Connecting("Вход в окно подключения…");
                self.send(Command::Authenticate);
            }
        });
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
        egui::TopBottomPanel::bottom("transport")
            .resizable(false)
            .frame(
                Frame::new()
                    .fill(p.rail)
                    .inner_margin(Margin::symmetric(18, 9)),
            )
            .show(ctx, |ui| {
                let width = ui.available_width();
                ui.horizontal(|ui| {
                    self.track_summary(ui, p, (width * 0.30).clamp(146.0, 330.0));
                    ui.allocate_ui_with_layout(
                        vec2((width * 0.4).max(184.0), 73.0),
                        Layout::top_down(egui::Align::Center),
                        |ui| {
                            ui.set_width((width * 0.4).max(184.0));
                            self.transport_controls(ui, p);
                            self.timeline(ui, p);
                        },
                    );
                    ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                        let mini = self.settings.mini;
                        if icon_button(ui, p, Icon::Mini, "Мини-плеер", vec2(31.0, 32.0), mini)
                            .clicked()
                        {
                            self.settings.mini = !mini;
                            self.changed();
                        }
                        if width > 845.0
                            && icon_button(
                                ui,
                                p,
                                Icon::List,
                                "Открыть очередь",
                                vec2(31.0, 32.0),
                                self.view == View::Queue,
                            )
                            .clicked()
                        {
                            self.navigate(View::Queue);
                        }
                        self.volume(ui, p, if width > 870.0 { 83.0 } else { 51.0 });
                    });
                });
            });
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

    fn transport_controls(&mut self, ui: &mut Ui, p: Palette) {
        ui.horizontal(|ui| {
            let shuffle = self.settings.shuffle;
            if icon_button(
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
            if icon_button(ui, p, icon, label, vec2(41.0, 39.0), true).clicked() {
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
            if icon_button(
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
                        self.transport_controls(ui, p);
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
        if self.state.status == Playback::Playing {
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
        if self.appearance != Some((dark, accent)) {
            skin::install(ctx, colors, dark);
            self.appearance = Some((dark, accent));
        }
        self.transport(ctx, colors);
        self.rail(ctx, colors);
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(colors.base)
                    .inner_margin(Margin::symmetric(22, 15)),
            )
            .show(ctx, |ui| {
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
        self.quality_info(ctx, colors);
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
