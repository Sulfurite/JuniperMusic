//! The floating search window (Ctrl+K, Ctrl+F or the sidebar button). Its state is separate
//! from the current page, which stays visible behind it.

use super::{
    Ui,
    controls::{
        CollectionMenu, ContextMenu, Glyph, IconButton, Loading, Placeholder, Spinner, TrackMenu,
        close_menu, use_menu_scope,
    },
    media::Cover,
    player::{
        CollectionAction, LibraryTab, Player, TrackAction, View, supports_collection_play,
    },
    preferences, shell, time_text,
};
use crate::{
    i18n::{t, tf},
    catalog::{ApiError, Collection, Page, TOP_RESULT, ViewQuery},
    engine::{Command, Connection},
    model::Track,
};
use dioxus::prelude::*;
use std::sync::Arc;

const INPUT: &str = "search-input";
const LIST: &str = "search-list";
const RECENTS: usize = 10;
const PAGE_STEP: usize = 6;

#[derive(Default)]
pub(super) struct Search {
    open: bool,
    query: String,
    library: bool,
    /// Number of the newest request; answers to older ones are dropped.
    request: u64,
    loading: bool,
    results: Option<Result<Arc<Page>, ApiError>>,
    /// The request `results` answer.
    answered: u64,
    selected: usize,
    expanded: Vec<Kind>,
    picker: Option<Box<SongPicker>>,
}

struct SongPicker {
    playlist: Collection,
    /// Clearing the account's catalog invalidates the page even if the new
    /// account uses the same storefront and the window received no frame in between.
    page: u64,
    tracks: Vec<Track>,
}

impl SongPicker {
    fn current(&self, player: &Player) -> bool {
        player.request == self.page && player.has_catalog()
    }

    fn index(&self, track: &Track) -> Option<usize> {
        self.tracks.iter().position(|song| song.same_song(track))
    }

    fn toggle(&mut self, track: &Track) {
        if let Some(index) = self.index(track) {
            self.tracks.remove(index);
        } else if track.playable() {
            self.tracks.push(track.clone());
        }
    }
}

impl Search {
    fn show(&mut self, query: &str) {
        *self = Self {
            open: true,
            query: query.to_owned(),
            request: self.request + 1,
            ..Self::default()
        };
    }

    /// Starts a request, or cancels the running one when there is nothing to look for.
    fn begin(&mut self, searching: bool) -> u64 {
        self.request += 1;
        self.loading = searching;
        if !searching {
            self.results = None;
        }
        self.request
    }

    pub(super) fn invalidate(&mut self){
        self.begin(false);
        self.results=None;
        self.picker=None;
    }

    pub(super) fn receive_for(&mut self,request:u64,result:Result<Arc<Page>,ApiError>,player:&Player){
        if request!=self.request || !self.open{return;}
        let old=(self.answered==request).then(||sections(self,player).into_iter().flat_map(|s|s.entries).nth(self.selected)).flatten();
        self.receive(request,result);
        if let Some(old)=old {
            self.selected=sections(self,player).into_iter().flat_map(|s|s.entries).position(|item|match (&old,&item){
                (Entry::Track(a),Entry::Track(b))=>a.same_song(b),
                (Entry::Collection(a),Entry::Collection(b))=>a.kind==b.kind && a.id==b.id && a.store==b.store,
                _=>item==old,
            }).unwrap_or(0);
        }
    }

    pub(super) fn receive(&mut self, request: u64, result: Result<Arc<Page>, ApiError>) {
        if !self.open || request != self.request {
            return;
        }
        self.loading = false;
        // A failed update keeps the cached results of the same query.
        if self.answered == request && result.is_err() && matches!(self.results, Some(Ok(_))) {
            return;
        }
        if self.answered != request {
            self.selected = 0;
            self.expanded.clear();
        }
        self.answered = request;
        self.results = Some(result);
    }

    fn set_query(&mut self, query: String) {
        if self.term() != query.trim() {
            self.begin(false);
        }
        self.query = query;
        self.selected = 0;
    }

    fn set_library(&mut self, library: bool) {
        if self.library != library {
            self.library = library;
            self.begin(false);
            self.selected = 0;
        }
    }

    fn term(&self) -> &str {
        self.query.trim()
    }

    /// The current request is still waiting for its first answer.
    fn stale(&self) -> bool {
        self.loading && self.answered != self.request
    }

    /// The request an answer has to name to be shown.
    #[cfg(test)]
    pub(super) fn current_request(&self) -> u64 {
        self.request
    }
}

pub(super) fn is_open(ui: Ui) -> bool {
    ui.search.peek().open
}

fn modal_open(player: &Player) -> bool {
    player.confirmation.is_some() || player.login.visible || player.playlists.open()
        || player.pin_folder_draft.is_some() || player.song_info_draft.is_some()
}

pub(super) fn open(ui: Ui, query: &str) {
    if modal_open(&ui.player.peek()) {
        return;
    }
    let mut search = ui.search;
    search.write().show(query);
}

pub(super) fn add_songs(ui: Ui, playlist: Collection) {
    let player = ui.player.peek();
    if modal_open(&player) || player.playlists.moving() || !player.has_catalog() || !playlist.can_edit || playlist.kind != "library-playlists" {
        return;
    }
    let mut search = ui.search;
    let mut search = search.write();
    search.show("");
    search.picker = Some(Box::new(SongPicker { playlist, page: player.request, tracks: Vec::new() }));
}

fn submit_songs(ui: Ui) {
    let mut search = ui.search;
    let Some(picker) = search.write().picker.take() else { return };
    close(ui);
    ui.update(|player| {
        if picker.current(player) && !modal_open(player) && !picker.tracks.is_empty() {
            player.add_to_playlist(picker.playlist, picker.tracks);
        }
    });
}

pub(super) fn close(ui: Ui) {
    let mut search = ui.search;
    if search.peek().open {
        let mut search = search.write();
        search.open = false;
        search.picker = None;
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Song,
    Artist,
    Album,
    Playlist,
    Station,
}

impl Kind {
    const ALL: [Self; 5] = [Self::Song, Self::Artist, Self::Album, Self::Playlist, Self::Station];

    fn title(self) -> &'static str {
        match self {
            Self::Song => t("Песни"),
            Self::Artist => t("Артисты"),
            Self::Album => t("Альбомы"),
            Self::Playlist => t("Плейлисты"),
            Self::Station => t(crate::radio::SEARCH_GROUP),
        }
    }

    fn single(self) -> &'static str {
        match self {
            Self::Song => t("Песня"),
            Self::Artist => t("Артист"),
            Self::Album => t("Альбом"),
            Self::Playlist => t("Плейлист"),
            Self::Station => t("Радиостанция"),
        }
    }

    /// Rows shown before «Показать все».
    fn limit(self) -> usize {
        if self == Self::Song { 5 } else { 3 }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Quick {
    Page(View),
    Library,
    Radio,
    Toggle(bool),
    Next,
}

impl Quick {
    fn list(player: &Player) -> Vec<Self> {
        let mut list = vec![
            Self::Page(View::ForYou),
            Self::Page(View::Browse),
            Self::Radio,
            Self::Library,
            Self::Page(View::Favorites),
            Self::Page(View::Downloads),
            Self::Page(View::Recent),
            Self::Page(View::Queue),
            Self::Page(View::Settings),
        ];
        if player.settings.queue.current.is_some() {
            list.push(Self::Toggle(player.playback_running()));
            list.push(Self::Next);
        }
        list
    }

    fn label(self) -> &'static str {
        match self {
            Self::Page(view) => view.title(),
            Self::Library => View::Library.title(),
            Self::Radio => t("Радио"),
            Self::Toggle(true) => t("Пауза"),
            Self::Toggle(false) => t("Воспроизвести"),
            Self::Next => t("Следующий трек"),
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Page(View::ForYou) => "home",
            Self::Page(View::Browse) => "browse",
            Self::Page(View::Favorites) => "star",
            Self::Page(View::Downloads) => "download",
            Self::Page(View::Recent) => "history",
            Self::Page(View::Queue) => "queue",
            Self::Page(_) => "settings",
            Self::Library => "library",
            Self::Radio => "radio",
            Self::Toggle(true) => "pause",
            Self::Toggle(false) => "play",
            Self::Next => "next",
        }
    }
}

#[derive(Clone, PartialEq)]
enum Entry {
    Track(Box<Track>),
    Collection(Box<Collection>),
    More(Kind, usize),
    Recent(String),
    Quick(Quick),
}

impl Entry {
    fn kind(&self) -> Option<Kind> {
        match self {
            Self::Track(_) => Some(Kind::Song),
            Self::Collection(item) => Some(match item.kind.rsplit('-').next() {
                Some("artists") => Kind::Artist,
                Some("albums") => Kind::Album,
                Some("playlists") => Kind::Playlist,
                Some("stations") => Kind::Station,
                _ => return None,
            }),
            _ => None,
        }
    }

    fn title(&self) -> &str {
        match self {
            Self::Track(track) => &track.title,
            Self::Collection(item) => &item.name,
            _ => "",
        }
    }

    fn subtitle(&self) -> String {
        let parts = match self {
            Self::Track(track) => [track.artist.as_str(), track.album.as_str()],
            Self::Collection(item) if item.kind == crate::radio::KIND => {
                return crate::radio::Station::from_collection(item)
                    .map(|station| format!("{} · {}", station.badge(), station.subtitle()))
                    .unwrap_or_default();
            }
            Self::Collection(item) if item.artist.is_empty() => [item.genre.as_str(), &item.year],
            Self::Collection(item) => [item.artist.as_str(), &item.year],
            _ => return String::new(),
        };
        parts
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" · ")
    }
}

struct Section {
    title: &'static str,
    top: bool,
    entries: Vec<Entry>,
}

impl Section {
    fn new(title: &'static str, entries: Vec<Entry>) -> Self {
        Self { title, top: false, entries }
    }
}

/// Everything the list shows, in the order the arrow keys walk it.
fn sections(search: &Search, player: &Player) -> Vec<Section> {
    let term = search.term().to_lowercase();
    let mut sections = Vec::new();
    if let Some(picker) = &search.picker {
        // Clearing the field shows the whole selection in insertion order, including
        // songs picked from earlier queries or the other search source.
        let mut entries = Vec::new();
        let title = if term.is_empty() {
            entries.extend(picker.tracks.iter().cloned().map(|track| Entry::Track(Box::new(track))));
            t("Выбранные песни")
        } else {
            if let Some(Ok(page)) = &search.results {
                let mut seen = std::collections::HashSet::new();
                for track in page.groups.iter().flat_map(|group| &group.tracks) {
                    if track.playable() && seen.insert((&track.store, &track.id)) {
                        entries.push(Entry::Track(Box::new(track.clone())));
                    }
                }
            }
            Kind::Song.title()
        };
        if !entries.is_empty() {
            sections.push(Section::new(title, entries));
        }
        return sections;
    }
    if term.is_empty() {
        let recents = &player.settings.recent_searches;
        sections.push(Section::new(
            t("Недавние запросы"),
            recents.iter().cloned().map(Entry::Recent).collect(),
        ));
    } else if let Some(Ok(page)) = &search.results {
        let (top, mut hits) = hits(page, &term);
        if !search.library && term.chars().count() >= 2 {
            // The local playback history is available even when the Home
            // endpoint returned albums only. Keep Apple's top result intact.
            let recent: Vec<_> = player.settings.queue.recent().take(30).collect();
            if !recent.is_empty() {
                hits.sort_by_cached_key(|entry| match entry {
                    Entry::Track(song) => {
                        let title = song.title.to_lowercase();
                        let rank = recent.iter().position(|t| t.same_song(song)).unwrap_or(usize::MAX);
                        (title != term, rank)
                    }
                    _ => (true, usize::MAX),
                });
            }
        }
        sections.push(Section {
            title: t(TOP_RESULT),
            top: true,
            entries: top.into_iter().collect(),
        });
        for kind in Kind::ALL {
            let mut entries: Vec<_> =
                hits.iter().filter(|hit| hit.kind() == Some(kind)).cloned().collect();
            let total = entries.len();
            // One hidden row is not worth a row that reveals it.
            if total > kind.limit() + 1 && !search.expanded.contains(&kind) {
                entries.truncate(kind.limit());
                entries.push(Entry::More(kind, total));
            }
            sections.push(Section::new(kind.title(), entries));
        }
    }
    sections.push(Section::new(
        t("Перейти"),
        Quick::list(player)
            .into_iter()
            .filter(|quick| quick.label().to_lowercase().contains(&term))
            .map(Entry::Quick)
            .collect(),
    ));
    sections.retain(|section| !section.entries.is_empty());
    sections
}

/// The top result and the other results. Apple Music names the top result of a catalog
/// search; in the library it is the first result with the closest name.
fn hits(page: &Page, term: &str) -> (Option<Entry>, Vec<Entry>) {
    let mut top = None;
    let mut hits = Vec::new();
    for group in &page.groups {
        let tracks = group.tracks.iter().map(|track| Entry::Track(Box::new(track.clone())));
        let collections =
            group.collections.iter().map(|item| Entry::Collection(Box::new(item.clone())));
        if group.title == TOP_RESULT {
            top = tracks.chain(collections).next();
        } else {
            hits.extend(tracks.chain(collections));
        }
    }
    if top.is_none() {
        // `max_by_key` keeps the last of equal names, so it walks the list backwards.
        top = hits
            .iter()
            .rev()
            .max_by_key(|hit| {
                let name = hit.title().to_lowercase();
                (name == term, name.starts_with(term), name.contains(term))
            })
            .cloned();
    }
    hits.retain(|hit| Some(hit) != top.as_ref());
    (top, hits)
}

fn remember(recents: &mut Vec<String>, term: &str) {
    if term.is_empty() {
        return;
    }
    let key = term.to_lowercase();
    recents.retain(|recent| recent.to_lowercase() != key);
    recents.insert(0, term.to_owned());
    recents.truncate(RECENTS);
}

fn request(ui: Ui, query: Option<ViewQuery>) {
    let mut search = ui.search;
    let id = search.write().begin(query.is_some());
    ui.player.peek().send(Command::Search(id, query));
}

fn selected(ui: Ui) -> Option<Entry> {
    let search = ui.search.peek();
    sections(&search, &ui.player.peek())
        .into_iter()
        .flat_map(|section| section.entries)
        .nth(search.selected)
}

/// Opens or plays an entry; `next` queues it and keeps the window open.
fn activate(ui: Ui, entry: &Entry, next: bool) {
    let mut search = ui.search;
    if !is_open(ui) || modal_open(&ui.player.peek()) {
        return;
    }
    if search.peek().picker.is_some() {
        let mut search = search.write();
        let reviewing = search.term().is_empty();
        if let Entry::Track(track) = entry && let Some(picker) = &mut search.picker {
            picker.toggle(track);
            if reviewing {
                let last = picker.tracks.len().saturating_sub(1);
                search.selected = search.selected.min(last);
            }
        }
        return;
    }
    if next && !matches!(entry, Entry::Track(_)) && !matches!(entry, Entry::Collection(item) if supports_collection_play(item)) {
        ui.update(|player| player.notice(t("В очередь можно добавить песни, альбомы и плейлисты.")));
        return;
    }
    if entry.kind().is_some() {
        let term = search.peek().term().to_owned();
        ui.settings(|settings| remember(&mut settings.recent_searches, &term));
    }
    match entry {
        Entry::Collection(item) if item.kind == crate::radio::KIND => {
            if let Some(station) = crate::radio::Station::from_collection(item) {
                ui.update(|player| player.play_station(station));
            }
        }
        Entry::Track(track) if next => {
            ui.update(|player| player.track_action(track, TrackAction::Next));
            return;
        }
        Entry::Collection(item) if next => {
            ui.update(|player| player.collection_action((**item).clone(), CollectionAction::Next));
            return;
        }
        Entry::Track(track) => ui.transport(|player| player.play_search_result(track.as_ref().clone())),
        Entry::Collection(item) => ui.update(|player| player.open_collection((**item).clone())),
        Entry::More(kind, _) => {
            search.write().expanded.push(*kind);
            return;
        }
        Entry::Recent(term) => {
            search.write().set_query(term.clone());
            return;
        }
        Entry::Quick(Quick::Page(view)) => ui.update(|player| player.navigate(*view)),
        Entry::Quick(Quick::Library) => {
            ui.update(|player| player.select_library_tab(LibraryTab::Songs));
        }
        Entry::Quick(Quick::Radio) => ui.update(Player::open_radio),
        Entry::Quick(Quick::Toggle(_)) => ui.transport(Player::toggle),
        Entry::Quick(Quick::Next) => ui.transport(|player| player.next(false)),
    }
    close(ui);
}

fn on_key(event: &KeyboardEvent, ui: Ui) {
    if modal_open(&ui.player.peek()) {
        return;
    }
    let mut search = ui.search;
    let modifiers = event.modifiers();
    let key = event.key();
    if ui.menu.peek().is_some() {
        if key == Key::Escape {
            event.prevent_default();
            event.stop_propagation();
            close_menu(ui);
        }
        return;
    }
    let control = modifiers.contains(Modifiers::CONTROL);
    let modified = control || modifiers.contains(Modifiers::ALT) || modifiers.contains(Modifiers::META);
    match key {
        Key::Escape => close(ui),
        Key::Tab if control => {
            let library = !search.peek().library;
            search.write().set_library(library);
        }
        Key::Enter if !modified || control => {
            let entry = selected(ui);
            // A late answer must not decide what Enter plays.
            if let Some(entry) = entry.filter(|_| !search.peek().stale()) {
                activate(ui, &entry, control);
            }
        }
        Key::ArrowUp | Key::ArrowDown | Key::Home | Key::End | Key::PageUp | Key::PageDown
            if !modified =>
        {
            let count = sections(&search.peek(), &ui.player.peek())
                .iter()
                .map(|section| section.entries.len())
                .sum::<usize>();
            let last = count.saturating_sub(1);
            let current = search.peek().selected;
            search.write().selected = match key {
                Key::ArrowUp => current.saturating_sub(1),
                Key::ArrowDown => current + 1,
                Key::PageUp => current.saturating_sub(PAGE_STEP),
                Key::PageDown => current + PAGE_STEP,
                Key::End => last,
                _ => 0,
            }
            .min(last);
        }
        // Typing never reaches the player shortcuts of the page behind.
        _ if !modified => {
            event.stop_propagation();
            return;
        }
        _ => return,
    }
    event.prevent_default();
    event.stop_propagation();
}

#[component]
pub(super) fn SearchWindow() -> Element {
    let ui = use_context::<Ui>();
    let mut search = ui.search;
    let opened = use_memo(move || search.read().open);
    let mut was_open = use_hook(|| CopyValue::new(false));
    use_effect(move || {
        let open = opened();
        let menu = (ui.menu)().is_some();
        match (open, *was_open.peek()) {
            (true, false) => shell::take_focus(INPUT),
            // A closed row menu took the focus with it.
            (true, true) if !menu && !modal_open(&ui.player.peek()) => shell::focus(INPUT),
            (false, true) => shell::return_focus(),
            _ => {}
        }
        was_open.set(open);
    });
    let query = use_memo(move || {
        let _ = ui.structure.read();
        let search = search.read();
        let player=ui.player.peek();
        (player.account_revision,(search.open && !search.term().is_empty() && (player.has_catalog() || player.offline_path.is_some()))
            .then(|| ViewQuery::Search(search.term().to_owned(), search.library)))
    });
    use_effect(move || request(ui, query().1));
    use_effect(move || {
        let _ = ui.structure.read();
        let stale = search.read().picker.as_ref().is_some_and(|picker| !picker.current(&ui.player.peek()));
        if stale { close(ui); }
    });
    let location = use_memo(move || {
        let _ = ui.structure.read();
        let player = ui.player.peek();
        let collection = player.collection.as_ref();
        (player.view, player.library_tab, collection.map(|item| (item.kind.clone(), item.id.clone())))
    });
    let mut last = use_hook(|| CopyValue::new(location.peek().clone()));
    use_effect(move || {
        // Opening a page from a result or its menu closes the window.
        let location = location.read();
        if *last.peek() != *location {
            last.set(location.clone());
            close(ui);
        }
    });
    let position = use_memo(move || {
        let search = search.read();
        (search.open, search.selected, search.answered)
    });
    use_effect(move || {
        let (open, selected, _) = position();
        if open {
            shell::reveal_selected(LIST, selected == 0);
        }
    });

    if !opened() {
        return rsx! {};
    }
    let empty = search.read().query.is_empty();
    let library = search.read().library;
    let picker = search.read().picker.as_ref().map(|p| (p.playlist.name.clone(), p.tracks.len()));
    let placeholder = if picker.is_some() { t("Название песни или исполнитель") } else { t("Песни, артисты, альбомы") };
    rsx! {
        div { class: "search-shade", onclick: move |_| close(ui) }
        section { class: "search-window", role: "dialog", "aria-modal": "true",
            "aria-label": if picker.is_some() { t("Добавить песни") } else { t("Поиск") },
            onkeydown: move |event| {
                if event.key() == Key::Escape || (event.key() == Key::Tab && event.modifiers().contains(Modifiers::CONTROL)) {
                    on_key(&event, ui);
                }
                event.stop_propagation();
            },
            onclick: move |_| if opened() && ui.menu.peek().is_none() { shell::focus(INPUT) },
            // The glass is a layer of its own: a backdrop filter on the window would anchor
            // and clip the fixed-position row menus.
            div { class: "search-glass" }
            div { class: "search-head",
                Glyph { name: "search" }
                div { class: "search-box",
                    Placeholder { text: placeholder, shown: empty }
                    input { id: INPUT, r#type: "search", value: "{search.read().query}",
                        onkeydown: move |event| on_key(&event, ui),
                        placeholder, "aria-label": t("Поиск музыки"),
                        autocomplete: "off", spellcheck: "false",
                        role: "combobox", "aria-expanded": "true", "aria-controls": LIST,
                        "aria-activedescendant": "search-entry-{search.read().selected}",
                        oninput: move |event| search.write().set_query(event.value()),
                    }
                }
                span { class: "search-status", role: "status",
                    if search.read().loading { Spinner {} span { class: "sr-only", {t("Ищем…")} } }
                }
                if !empty {
                    IconButton { icon: "close", label: t("Очистить"), class: "search-clear",
                        action: move |_| search.write().set_query(String::new())
                    }
                }
            }
            div { class: "search-tabs",
                for (value, label) in [(false, "Apple Music"), (true, t("Медиатека"))] {
                    button { key: "{label}", "aria-pressed": (library == value).to_string(),
                        onclick: move |_| search.write().set_library(value), "{label}"
                    }
                }
            }
            Results {}
            if let Some((ref name, count)) = picker {
                div { class: "search-add-songs",
                    span { class: "search-title", title: "{name}", {tf("В плейлист «{}»", &[&name])} }
                    button { class: "button", onclick: move |_| close(ui), {t("Отмена")} }
                    button { class: "button primary", disabled: count == 0,
                        onclick: move |_| submit_songs(ui), {tf("Добавить · {}", &[&count])} }
                }
            } else {
              div { class: "search-hints", "aria-hidden": "true",
                span { kbd { "↑" } kbd { "↓" } {t("Выбрать")} }
                span { kbd { "Enter" } {t("Открыть")} }
                span { kbd { "Ctrl" } kbd { "Enter" } {t("Следующим")} }
                span { kbd { "Ctrl" } kbd { "Tab" } {t("Раздел")} }
                span { kbd { "Esc" } {t("Закрыть")} }
              }
            }
        }
    }
}

#[component]
fn Results() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let search = ui.search.read();
    let player = ui.player.peek();
    let sections = sections(&search, &player);
    let searching = !search.term().is_empty();
    let found = sections.iter().any(|section| {
        section.entries.iter().any(|entry| entry.kind().is_some())
    });
    let pointer = use_hook(|| CopyValue::new(None));
    let mut index = 0;
    rsx! {
        div { id: LIST, class: "search-list", role: "listbox", "aria-label": t("Результаты поиска"),
            if !searching && search.picker.is_some() && !found {
                div { class: "search-message", {t("Найдите и отметьте песни, которые хотите добавить.")} }
            } else if searching && !player.has_catalog() && player.offline_path.is_none() {
                Disconnected {}
            } else if searching {
                match &search.results {
                    None => rsx! { Skeleton {} },
                    Some(Err(error)) => rsx! {
                        div { class: "search-message", role: "alert",
                            p { "{error.message()}" }
                            button { class: "button", onclick: move |_| {
                                let query = {
                                    let search = ui.search.peek();
                                    ViewQuery::Search(search.term().to_owned(), search.library)
                                };
                                request(ui, Some(query));
                            }, {t("Повторить")} }
                        }
                    },
                    Some(Ok(_)) if !found => rsx! {
                        div { class: "search-message", role: "status",
                            strong { {t("Ничего не найдено")} }
                            p { if search.library { {t("В медиатеке нет совпадений. Попробуйте поиск в Apple Music.")} } else { {t("Проверьте запрос или попробуйте другие слова.")} } }
                        }
                    },
                    Some(Ok(_)) => rsx! {},
                }
            }
            for section in sections {
                {
                    let first = index;
                    index += section.entries.len();
                    let recent = matches!(section.entries.first(), Some(Entry::Recent(_)));
                    let top = section.top;
                    rsx! {
                        section { key: "{section.title}", class: "search-section", role: "group", "aria-label": section.title,
                            header {
                                h3 { "{section.title}" }
                                if recent {
                                    button { class: "search-forget", onclick: move |_| {
                                        let mut search = ui.search;
                                        search.write().selected = 0;
                                        ui.settings(|settings| settings.recent_searches.clear());
                                    }, {t("Очистить")} }
                                }
                            }
                            for (offset, entry) in section.entries.into_iter().enumerate() {
                                Row { key: "{offset}", entry, top, index: first + offset, selected: first + offset == search.selected, pointer }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn Disconnected() -> Element {
    let ui = use_context::<Ui>();
    let player = ui.player.peek();
    if let Connection::Connecting(message) = player.connection {
        return rsx! { Loading { label: message } };
    }
    rsx! {
        div { class: "search-message",
            strong { {t("Поиск недоступен")} }
            p { "{player.connection_message()}" }
            if matches!(player.connection, Connection::SignedOut { embedded_auth: true }) {
                button { class: "button primary", onclick: move |_| {
                    close(ui);
                    ui.update(preferences::begin_login);
                }, {t("Войти в Apple Music")} }
            } else {
                button { class: "button primary", onclick: move |_| {
                    close(ui);
                    ui.update(|player| player.navigate(View::Connections));
                }, {t("Настройки подключения")} }
            }
        }
    }
}

#[component]
fn Skeleton() -> Element {
    rsx! {
        div { class: "search-skeleton", "aria-hidden": "true",
            for index in 0..6 {
                div { key: "{index}", i {} div { b {} b {} } }
            }
        }
    }
}

#[component]
fn Row(
    entry: Entry,
    index: usize,
    selected: bool,
    top: bool,
    /// The last pointer position: rows scrolled under a resting pointer aren't selected.
    pointer: CopyValue<Option<(f64, f64)>>,
) -> Element {
    let ui = use_context::<Ui>();
    let menu = use_menu_scope();
    let picking = ui.search.read().picker.is_some();
    let has_menu = entry.kind().is_some() && !picking;
    let (mut context_down, mut context) = (menu.on_context_down(ui), menu.on_context(ui));
    let mut pointer = pointer;
    let click = entry.clone();
    let row = |hit: Element, end: Element| {
        rsx! {
            div { id: "search-entry-{index}", class: if top { "search-row search-top" } else { "search-row" },
                role: "option", "aria-selected": selected.to_string(),
                onmousemove: move |event| {
                    let point = event.client_coordinates();
                    let moved = pointer.replace(Some((point.x, point.y))).is_some_and(|last| last != (point.x, point.y));
                    let mut search = ui.search;
                    if moved && search.peek().selected != index { search.write().selected = index; }
                },
                onmousedown: move |event| if has_menu { context_down(event) },
                oncontextmenu: move |event| if has_menu { context(event) } else { event.prevent_default() },
                div { class: "search-hit", onclick: move |_| activate(ui, &click, false), {hit} }
                {end}
            }
        }
    };
    let simple = |icon: &'static str, label: String| {
        rsx! {
            span { class: "search-icon", Glyph { name: icon } }
            span { class: "search-title", "{label}" }
        }
    };
    match &entry {
        Entry::Recent(term) => {
            let forget = term.clone();
            row(
                simple("history", term.clone()),
                rsx! {
                    IconButton { icon: "close", label: t("Убрать из недавних"), class: "search-more",
                        action: move |_| ui.settings(|settings| settings.recent_searches.retain(|term| *term != forget))
                    }
                },
            )
        }
        Entry::Quick(quick) => row(simple(quick.icon(), quick.label().to_owned()), rsx! {}),
        Entry::More(_, total) => row(simple("down", tf("Показать все · {}", &[&total])), rsx! {}),
        Entry::Track(track) => {
            let track = track.as_ref().clone();
            if picking {
                let picked = ui.search.read().picker.as_ref().is_some_and(|p| p.index(&track).is_some());
                let toggle = entry.clone();
                let icon = if picked { "check" } else { "plus" };
                return row(
                    rsx! { Hit { entry: entry.clone(), top } },
                    rsx! {
                        button { class: "icon-button song-check", "aria-pressed": picked.to_string(),
                            "aria-label": "{track.title}", onclick: move |_| activate(ui, &toggle, false),
                            Glyph { name: icon }
                        }
                    },
                );
            }
            row(
                rsx! { Hit { entry: entry.clone(), top } },
                rsx! {
                    time { class: "search-time", "{time_text(track.duration)}" }
                    ContextMenu { scope: menu, label: t("Действия с треком"), class: "search-more",
                        TrackMenu { track, queue_index: None, library: None }
                    }
                },
            )
        }
        Entry::Collection(item) => {
            let item = item.as_ref().clone();
            let play = item.clone();
            let station = crate::radio::Station::from_collection(&item);
            let playable = top && (supports_collection_play(&item) || station.is_some()) && ui.player.peek().playable();
            row(
                rsx! { Hit { entry: entry.clone(), top } },
                rsx! {
                    if playable {
                        IconButton { icon: "play", label: t("Воспроизвести"), class: "search-play",
                            action: move |_| {
                                let term = ui.search.peek().term().to_owned();
                                ui.settings(|settings| remember(&mut settings.recent_searches, &term));
                                match &station {
                                    Some(station) => ui.update(|player| player.play_station(station.clone())),
                                    None => ui.update(|player| player.collection_action(play.clone(), CollectionAction::Play)),
                                }
                                close(ui);
                            }
                        }
                    }
                    ContextMenu { scope: menu, label: t("Действия с подборкой"), class: "search-more",
                        CollectionMenu { item }
                    }
                },
            )
        }
    }
}

#[component]
fn Hit(entry: Entry, top: bool) -> Element {
    let (art, playlist, explicit) = match &entry {
        Entry::Track(track) => (track.art.clone(), None, track.explicit),
        Entry::Collection(item) => (item.art.clone(), super::media::playlist_art(item), item.explicit),
        _ => (None, None, false),
    };
    let kind = entry.kind();
    let class = match kind {
        Some(Kind::Artist) => "search-cover round",
        _ => "search-cover",
    };
    let label = kind.map_or("", Kind::single);
    let subtitle = entry.subtitle();
    rsx! {
        Cover { art, playlist, pixels: if top { 400 } else { 96 }, class, eager: true }
        span { class: "search-copy",
            span { class: "search-name",
                span { class: "search-title", title: "{entry.title()}", "{entry.title()}" }
                if explicit { span { class: "explicit-badge", title: t("Ненормативный контент"), "aria-label": t("Ненормативный контент"), "E" } }
            }
            span { class: "search-subtitle",
                if top {
                    if subtitle.is_empty() { "{label}" } else { "{label} · {subtitle}" }
                } else if subtitle.is_empty() {
                    "{label}"
                } else {
                    "{subtitle}"
                }
            }
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::catalog::Group;

    fn track(id: u32, title: &str) -> Track {
        Track {
            id: id.to_string(),
            store: "us".into(),
            title: title.into(),
            artist: "Artist".into(),
            album: "Album".into(),
            duration: 200_000,
            ..Track::default()
        }
    }

    fn collection(id: &str, kind: &str, name: &str) -> Collection {
        serde_json::from_value(serde_json::json!({
            "id": id, "kind": kind, "name": name, "artist": "", "store": "us", "art": null,
            "genre": "", "year": "", "explicit": false, "artist_id": null, "release_date": "",
            "copyright": "", "wide_art": false, "biography": null, "origin": null,
        }))
        .unwrap()
    }

    fn group(title: &str, tracks: Vec<Track>, collections: Vec<Collection>) -> Group {
        Group { title: title.into(), tracks, collections }
    }

    pub(in crate::desktop) fn page() -> Arc<Page> {
        let albums = [("a1", "First album"), ("a2", "Second album")];
        Arc::new(Page {
            groups: vec![
                group(TOP_RESULT, Vec::new(), vec![collection("r1", "artists", "Songs")]),
                group("Песни", (1..=9).map(|n| track(n, &format!("Song {n}"))).collect(), Vec::new()),
                group(
                    "Альбомы",
                    Vec::new(),
                    albums.map(|(id, name)| collection(id, "albums", name)).to_vec(),
                ),
            ],
            collection: None,
        })
    }

    fn titles(search: &Search, player: &Player) -> Vec<(&'static str, usize)> {
        sections(search, player)
            .iter()
            .map(|section| (section.title, section.entries.len()))
            .collect()
    }

    fn player() -> Player {
        Player::from_settings(crate::model::Settings::default(), std::path::PathBuf::new(), None)
    }

    #[test]
    fn answers_to_older_requests_are_dropped() {
        let mut search = Search::default();
        search.show("");
        search.set_query("a".into());
        let first = search.begin(true);
        search.set_query("ab".into());
        let second = search.begin(true);
        search.receive(first, Ok(page()));
        assert!(search.results.is_none() && search.loading);
        search.receive(second, Ok(page()));
        assert!(matches!(search.results, Some(Ok(_))) && !search.loading);

        search.selected = 3;
        search.set_query("abc".into());
        search.receive(second, Ok(page()));
        assert!(search.results.is_none());
        let third = search.begin(true);
        assert!(search.stale());
        search.receive(third, Ok(page()));
        assert!(!search.stale());
        // A failed refresh keeps the cached answer to the same query.
        search.receive(third, Err(ApiError::Network));
        assert!(matches!(search.results, Some(Ok(_))));

        // Clearing the query cancels what is running.
        search.set_query("  ".into());
        search.begin(false);
        search.receive(third, Ok(page()));
        assert!(search.results.is_none() && !search.loading);

        // A closed window takes no answers, and a reopened one no old ones.
        let last = search.begin(true);
        search.open = false;
        search.receive(last, Ok(page()));
        assert!(search.results.is_none());
        search.show("x");
        search.begin(true);
        search.receive(last, Ok(page()));
        assert!(search.results.is_none());
    }

    #[test]
    fn results_are_grouped_and_expand_in_place() {
        let player = player();
        let mut search = Search::default();
        search.show("Songs");
        let id = search.begin(true);
        search.receive(id, Ok(page()));
        assert_eq!(
            titles(&search, &player),
            [(TOP_RESULT, 1), ("Песни", 6), ("Альбомы", 2)]
        );
        search.expanded.push(Kind::Song);
        assert_eq!(titles(&search, &player)[1], ("Песни", 9));
    }

    #[test]
    fn recent_local_playback_promotes_the_right_version_only_in_catalog() {
        let mut player = player();
        let mut search = Search::default();
        search.show("song");
        let id = search.begin(true);
        search.receive(id, Ok(page()));
        player.settings.queue.start(track(8, "Song 8"));
        player.settings.queue.log_playback();
        let result = sections(&search, &player);
        assert_eq!(result[0].entries[0].title(), "Songs");
        assert_eq!(result[1].entries[0].title(), "Song 8");
        search.library = true;
        assert_eq!(sections(&search, &player)[1].entries[0].title(), "Song 1");
    }

    #[test]
    fn library_top_result_is_the_closest_name() {
        let page = Page {
            groups: vec![
                group("Песни", vec![track(1, "Not Blue"), track(2, "Blue moon")], Vec::new()),
                group("Альбомы", Vec::new(), vec![collection("a", "library-albums", "Blue")]),
            ],
            collection: None,
        };
        let (top, rest) = hits(&page, "blue");
        assert_eq!(top.as_ref().map(Entry::title), Some("Blue"));
        assert_eq!(top.and_then(|entry| entry.kind()), Some(Kind::Album));
        assert_eq!(rest.len(), 2);
    }

    #[test]
    fn stations_get_their_own_section_and_a_badge() {
        let station = crate::radio::Station {
            id: "ra.978194965".into(),
            store: "us".into(),
            name: "Apple Music 1".into(),
            live: true,
            ..crate::radio::Station::default()
        };
        let entry = Entry::Collection(Box::new(station.collection()));
        assert_eq!(entry.kind(), Some(Kind::Station));
        assert_eq!(entry.subtitle(), "В ЭФИРЕ · Радио Apple Music");
    }

    #[test]
    fn empty_query_lists_recents_and_matching_places() {
        let mut player = player();
        player.settings.recent_searches = vec!["jazz".into(), "rock".into()];
        let mut search = Search::default();
        search.show("");
        let all = titles(&search, &player);
        assert_eq!(all[0], ("Недавние запросы", 2));
        assert_eq!(all[1], ("Перейти", 9));
        search.set_query(View::Settings.title().to_lowercase());
        assert_eq!(titles(&search, &player), [("Перейти", 1)]);
    }

    #[test]
    fn recent_searches_are_unique_and_limited() {
        let mut recents = Vec::new();
        for index in 0..12 {
            remember(&mut recents, &format!("query {index}"));
        }
        remember(&mut recents, "QUERY 5");
        remember(&mut recents, "");
        assert_eq!(recents.len(), RECENTS);
        assert_eq!(recents[0], "QUERY 5");
        assert_eq!(recents.iter().filter(|term| term.to_lowercase() == "query 5").count(), 1);
    }

    mod window {
        use super::*;
        use crate::desktop::{controls, shell::Headless};

        thread_local! {
            static UI: std::cell::Cell<Option<Ui>> = const { std::cell::Cell::new(None) };
        }

        fn app() -> Element {
            let player = use_hook(|| {
                let mut player = player();
                player.settings.recent_searches = vec!["jazz".into(), "rock".into()];
                player.connection = Connection::Ready {
                    store: Some("us".into()),
                    aac: false,
                    embedded_auth: false,
                    catalog_error: None,
                };
                CopyValue::new(player)
            });
            let ui = use_context_provider(|| Ui {
                player,
                structure: Signal::new(0),
                playback: Signal::new(0),
                queue: Signal::new(0),
                rail: Signal::new(None),
                menu: Signal::new(None),
                search: Signal::new(Search::default()),
            });
            UI.set(Some(ui));
            controls::use_overlay();
            rsx! {
                div { class: "app", "data-renderer": "native", style: "--window-width:1100px;--window-height:740px;--cq:8px;",
                    input { id: "page-input", r#type: "text", value: "" }
                    p { id: "page", {ui.player.peek().view.title()} }
                    SearchWindow {}
                }
            }
        }

        fn opened() -> (Headless, Ui) {
            let mut doc = Headless::new(app, 1100, 740);
            let ui = UI.get().unwrap();
            let input = doc.rect("#page-input").unwrap();
            doc.click(input.x + 5.0, input.y + 5.0);
            assert_eq!(doc.focused().as_deref(), Some("page-input"));
            doc.update(|| open(ui, ""));
            (doc, ui)
        }

        fn none(doc: &mut Headless, key: Key) {
            doc.key(key, Modifiers::empty());
        }

        fn search_songs(doc: &mut Headless, ui: Ui) {
            none(doc, Key::Character("s".into()));
            doc.update(|| {
                let mut search = ui.search;
                let id = search.peek().request;
                search.write().receive(id, Ok(page()));
            });
        }

        #[test]
        fn picker_collects_songs_without_starting_playback_and_drops_a_stale_target() {
            let (mut doc, ui) = opened();
            let target = Collection {
                id: "p.example".into(), name: "Mix".into(), kind: "library-playlists".into(),
                can_edit: true, ..Default::default()
            };
            doc.update(|| add_songs(ui, target.clone()));
            search_songs(&mut doc, ui);
            assert!(doc.rect(".song-check").is_some());
            none(&mut doc, Key::Enter);
            none(&mut doc, Key::ArrowDown);
            none(&mut doc, Key::Enter);
            assert_eq!(ui.search.peek().picker.as_ref().unwrap().tracks.len(), 2);
            assert!(doc.text(".search-add-songs").unwrap().contains("Mix"));
            assert!(ui.player.peek().settings.queue.current.is_none());
            doc.update(|| ui.update(Player::clear_catalog));
            assert!(!is_open(ui));
            assert!(ui.search.peek().picker.is_none());
            doc.update(|| add_songs(ui, target));
            search_songs(&mut doc, ui);
            none(&mut doc, Key::Enter);
            let button = doc.rect(".search-add-songs .primary").unwrap();
            doc.click(button.x + button.width / 2., button.y + button.height / 2.);
            assert!(ui.player.peek().playlists.open());
            assert!(!is_open(ui));
            doc.update(|| ui.update(Player::clear_catalog));
            assert!(!is_open(ui));
            assert!(ui.search.peek().picker.is_none());
        }

        #[test]
        fn opens_centered_with_the_focus_and_gives_it_back_on_escape() {
            let (mut doc, ui) = opened();
            assert_eq!(doc.focused().as_deref(), Some(INPUT));
            let window = doc.rect(".search-window").unwrap();
            assert!((window.width - 720.0).abs() < 1.0, "{window:?}");
            assert!((window.x + window.width / 2.0 - 550.0).abs() < 1.0, "{window:?}");
            assert!(window.y > 740.0 * 0.12 - 1.0 && window.y < 740.0 * 0.14 + 1.0, "{window:?}");
            assert!(window.y + window.height < 740.0, "{window:?}");
            assert_eq!(doc.text("#page").as_deref(), Some(ui.player.peek().view.title()));
            none(&mut doc, Key::Escape);
            assert!(doc.rect(".search-window").is_none());
            assert_eq!(doc.focused().as_deref(), Some("page-input"));
        }

        #[test]
        fn reopening_the_window_with_results_does_not_grow_the_document() {
            let (mut doc, ui) = opened();
            let cycle = |doc: &mut Headless| {
                doc.update(|| open(ui, ""));
                search_songs(doc, ui);
                assert!(doc.rect(".search-row").is_some());
                none(doc, Key::Escape);
                assert!(doc.rect(".search-window").is_none());
                doc.node_count()
            };
            none(&mut doc, Key::Escape);
            let settled = cycle(&mut doc);
            for _ in 0..20 {
                assert_eq!(cycle(&mut doc), settled);
            }
        }

        #[test]
        fn typed_text_sits_in_the_middle_of_the_search_field() {
            let (mut doc, _) = opened();
            for letter in ["Д", "о", "р", "а"] {
                none(&mut doc, Key::Character(letter.into()));
            }
            let head = doc.rect(".search-head").unwrap();
            let (top, height) = doc.input_line(&format!("#{INPUT}")).unwrap();
            let middle = head.y + head.height / 2.0;
            assert!(height > 18.0, "{height}");
            assert!((top + height / 2.0 - middle).abs() < 2.0, "line {top}+{height}, head {head:?}");
        }

        #[test]
        fn clicking_the_shade_closes_and_clicking_inside_keeps_the_input_focused() {
            let (mut doc, _) = opened();
            let hints = doc.rect(".search-hints").unwrap();
            doc.click(hints.x + hints.width - 4.0, hints.y + 10.0);
            assert_eq!(doc.focused().as_deref(), Some(INPUT));
            doc.click(20.0, 700.0);
            assert!(doc.rect(".search-window").is_none());
        }

        #[test]
        fn typing_searches_without_touching_the_page() {
            let (mut doc, ui) = opened();
            let view = ui.player.peek().view;
            search_songs(&mut doc, ui);
            assert_eq!(ui.search.peek().term(), "s");
            assert!(doc.text(".search-list").unwrap().contains("Song 1"));
            assert!(ui.player.peek().view == view);
        }

        #[test]
        fn changing_the_query_removes_clickable_results_until_the_new_answer() {
            let (mut doc, ui) = opened();
            search_songs(&mut doc, ui);
            assert!(doc.rect(".search-hit").is_some());

            none(&mut doc, Key::Character("x".into()));

            assert_eq!(ui.search.peek().term(), "sx");
            assert!(doc.rect(".search-hit").is_none());
            assert!(is_open(ui));
        }

        #[test]
        fn arrows_walk_the_list_and_keep_the_selection_visible() {
            let (mut doc, ui) = opened();
            search_songs(&mut doc, ui);
            let selected = |doc: &Headless| doc.text("[aria-selected=\"true\"]").unwrap();
            assert!(selected(&doc).contains("Songs"));
            none(&mut doc, Key::ArrowDown);
            assert!(selected(&doc).contains("Song 1"));
            none(&mut doc, Key::End);
            assert!(selected(&doc).contains("Second album"));
            none(&mut doc, Key::ArrowDown);
            assert!(selected(&doc).contains("Second album"));
            let list = doc.rect(".search-list").unwrap();
            let row = doc.rect("[aria-selected=\"true\"]").unwrap();
            assert!(row.y >= list.y && row.y + row.height <= list.y + list.height, "{row:?} in {list:?}");
            none(&mut doc, Key::Home);
            let list = doc.rect(".search-list").unwrap();
            let row = doc.rect("[aria-selected=\"true\"]").unwrap();
            assert!(row.y >= list.y && row.y + row.height <= list.y + list.height, "{row:?} in {list:?}");
            none(&mut doc, Key::PageDown);
            assert!(selected(&doc).contains("Показать все"));
            none(&mut doc, Key::Enter);
            assert!(selected(&doc).contains("Song 6"));
            assert!(doc.text(".search-list").unwrap().contains("Song 9"));
        }

        #[test]
        fn enter_opens_the_result_closes_the_window_and_remembers_the_query() {
            let (mut doc, ui) = opened();
            search_songs(&mut doc, ui);
            none(&mut doc, Key::End);
            none(&mut doc, Key::Enter);
            assert!(!is_open(ui));
            assert_eq!(doc.focused().as_deref(), Some("page-input"));
            let player = ui.player.peek();
            assert!(player.collection.as_ref().is_some_and(|item| item.id == "a2"));
            assert_eq!(player.settings.recent_searches, ["s", "jazz", "rock"]);
        }

        #[test]
        fn control_enter_queues_the_track_next_and_stays_open() {
            let (mut doc, ui) = opened();
            search_songs(&mut doc, ui);
            none(&mut doc, Key::ArrowDown);
            doc.key(Key::Enter, Modifiers::CONTROL);
            assert!(is_open(ui));
            let queue = &ui.player.peek().settings.queue;
            assert!(queue.current.as_ref().into_iter().chain(&queue.upcoming).any(|track| track.id == "1"));
        }

        #[test]
        fn control_tab_switches_the_source_and_recents_fill_the_query() {
            let (mut doc, ui) = opened();
            doc.key(Key::Tab, Modifiers::CONTROL);
            assert!(ui.search.peek().library);
            assert_eq!(doc.focused().as_deref(), Some(INPUT));
            none(&mut doc, Key::ArrowDown);
            none(&mut doc, Key::Enter);
            assert_eq!(ui.search.peek().term(), "rock");
            assert!(ui.search.peek().loading && is_open(ui));
            let clear = doc.rect(".search-clear").unwrap();
            doc.click(clear.x + clear.width / 2.0, clear.y + clear.height / 2.0);
            assert_eq!(ui.search.peek().term(), "");
            assert_eq!(doc.focused().as_deref(), Some(INPUT));
            let forget = doc.rect(".search-forget").unwrap();
            doc.click(forget.x + forget.width / 2.0, forget.y + forget.height / 2.0);
            assert!(ui.player.peek().settings.recent_searches.is_empty());
        }
    }
}
