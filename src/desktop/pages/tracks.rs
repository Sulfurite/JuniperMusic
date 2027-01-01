//! Song lists and their rows.

use super::*;
use crate::desktop::playlists::drag;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};

fn next_list_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Default, PartialEq, Eq)]
struct TrackSelectionState {
    owner: u64,
    /// Selected original indices in the owning `Tracks`'s `tracks` vec.
    indices: BTreeSet<usize>,
    /// Anchor display position (in `order`) for Shift-click range selection.
    anchor: Option<usize>,
}

#[derive(Clone, Copy)]
pub(in crate::desktop) struct TrackSelection(Signal<TrackSelectionState>);

impl TrackSelection {
    /// Clears any active multi-track selection. Returns `true` if something was selected.
    pub(in crate::desktop) fn clear(mut self) -> bool {
        if self.0.peek().indices.is_empty() {
            return false;
        }
        self.0.set(TrackSelectionState::default());
        true
    }
}

pub(in crate::desktop) fn provide_selection() -> TrackSelection {
    use_context_provider(|| TrackSelection(Signal::new(TrackSelectionState::default())))
}

fn apply_selection_click(
    selection: Option<TrackSelection>,
    list_id: u64,
    index: usize,
    position: usize,
    order_indices: &[usize],
    ctrl: bool,
    shift: bool,
) {
    let Some(TrackSelection(mut signal)) = selection else {
        return;
    };
    let mut next = signal.peek().clone();
    if next.owner != list_id {
        next = TrackSelectionState {
            owner: list_id,
            indices: BTreeSet::new(),
            anchor: None,
        };
    }
    if shift {
        let max_pos = order_indices.len().saturating_sub(1);
        let anchor = next.anchor.unwrap_or(position).min(max_pos);
        let pos = position.min(max_pos);
        let (start, end) = (anchor.min(pos), anchor.max(pos));
        if !ctrl {
            next.indices.clear();
        }
        for &orig_idx in &order_indices[start..=end] {
            next.indices.insert(orig_idx);
        }
        next.anchor = Some(anchor);
    } else if ctrl {
        if !next.indices.remove(&index) {
            next.indices.insert(index);
        }
        if next.indices.is_empty() {
            next.anchor = None;
        } else {
            next.anchor = Some(position);
        }
    }
    signal.set(next);
}

// A row and its menu keep the immutable page, not a second copy of its songs.
#[derive(Clone, PartialEq)]
pub(super) enum TrackSource {
    Group(VisiblePage, usize),
    Owned(Arc<Vec<Track>>),
}

impl From<Vec<Track>> for TrackSource {
    fn from(tracks: Vec<Track>) -> Self {
        Self::Owned(Arc::new(tracks))
    }
}

impl std::ops::Deref for TrackSource {
    type Target = [Track];

    fn deref(&self) -> &[Track] {
        match self {
            Self::Group(page, index) => &page.0.groups[*index].tracks,
            Self::Owned(tracks) => tracks,
        }
    }
}

#[test]
fn filtering_keeps_sorted_play_positions_and_original_playlist_indices() {
    let source = TrackSource::from(vec![
        Track { title: "Звезда".into(), artist: "Гость".into(), album: "Ночь".into(), ..Default::default() },
        Track { title: "Ночь".into(), ..Default::default() },
        Track { title: "Звезда".into(), artist: "Гость".into(), album: "Ночь".into(), ..Default::default() },
    ]);
    let mut filter = ListFilter::default();
    let order = [2, 1, 0];
    assert_eq!(filter.positions(&source, &order, " гОСтЬ  НОЧЬ зве"), Some(vec![0, 2]));
    assert_eq!(filter.positions(&source, &order, "missing"), Some(vec![]));
    assert_eq!(filter.positions(&source, &order, "  "), None);
    assert_eq!(filter.positions(&source, &order, "звезда"), Some(vec![0, 2]));
    assert_eq!(filter.positions(&source, &order, "звезда xx"), Some(vec![]));
    assert_eq!(filter.positions(&source, &order, "ночь"), Some(vec![0, 1, 2]));
    assert_eq!(filter.positions(&TrackSource::from(vec![Track::default()]), &[0], "ночь"), Some(vec![]));
}

#[derive(Clone, PartialEq)]
pub(in crate::desktop) struct LibraryOrder {
    tracks: TrackSource,
    indices: Arc<Vec<usize>>,
}

impl LibraryOrder {
    pub(super) fn from_tracks(tracks: Vec<Track>) -> Self {
        Self { indices: Arc::new((0..tracks.len()).collect()), tracks: tracks.into() }
    }

    pub(in crate::desktop) fn len(&self) -> usize {
        self.indices.len()
    }

    pub(in crate::desktop) fn iter(&self) -> impl Iterator<Item = &Track> + Clone {
        self.indices.iter().map(|&i| &self.tracks[i])
    }
}

struct ListOrderCache {
    source: TrackSource,
    sort: Option<(usize, bool)>,
    play_revision: u64,
    order: Arc<Vec<usize>>,
    has_dates: bool,
}

#[derive(Default)]
struct ListFilter {
    source: Option<TrackSource>,
    labels: Arc<Vec<std::sync::OnceLock<String>>>,
    last_query: String,
    matches: Vec<bool>,
}

impl ListFilter {
    fn label(t: &Track) -> String {
        format!("{} {} {}", t.title, t.artist, t.album).to_lowercase()
    }

    fn prepare(&mut self, source: &TrackSource) {
        if self.source.as_ref() == Some(source) { return; }
        self.source = Some(source.clone());
        self.last_query.clear();
        self.matches = vec![true; source.len()];
        self.labels = Arc::new((0..source.len()).map(|_| std::sync::OnceLock::new()).collect());
        // Warm large tables outside the render thread. A detached page stops
        // the worker at the next chunk. At most one background scan at a time.
        static SLOT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
        if source.len() >= 4096 && let Ok(runtime) = tokio::runtime::Handle::try_current()
            && let Ok(permit) = SLOT.try_acquire()
        {
            let weak = Arc::downgrade(&self.labels);
            let page = source.clone();
            runtime.spawn_blocking(move || {
                let _permit = permit;
                for (chunk, tracks) in page.chunks(256).enumerate() {
                    let Some(labels) = weak.upgrade() else { break; };
                    for (label, track) in labels[chunk * 256..].iter().zip(tracks) {
                        label.get_or_init(|| Self::label(track));
                    }
                }
            });
        }
    }

    fn positions(&mut self, source: &TrackSource, order: &[usize], text: &str) -> Option<Vec<usize>> {
        self.prepare(source);
        let text = text.trim().to_lowercase();
        if text.is_empty() { return None; }
        if self.last_query != text {
            // Appending characters can only shrink the set. Backspace and paste
            // also have to reconsider the previously excluded rows.
            let narrowing = text.starts_with(&self.last_query);
            let words: Vec<_> = text.split_whitespace().map(|word| {
                (word, word.chars().any(|c| c.to_uppercase().ne([c])))
            }).collect();
            for ((hit, label), track) in self.matches.iter_mut().zip(self.labels.iter()).zip(source.iter()) {
                if narrowing && !*hit { continue; }
                *hit = words.iter().all(|&(word, cased)| {
                    if let Some(label) = label.get() { return label.contains(word); }
                    if track.title.contains(word) || track.artist.contains(word) || track.album.contains(word) {
                        return true;
                    }
                    if !cased { return false; }
                    label.get_or_init(|| Self::label(track)).contains(word)
                });
            }
            self.last_query = text;
        }
        Some(order.iter().enumerate().filter_map(|(pos, &i)| self.matches[i].then_some(pos)).collect())
    }
}

#[derive(Clone, Copy, PartialEq)]
struct ListSearch {
    query: Signal<String>,
    limit: Signal<usize>,
}

impl ListSearch {
    fn new() -> Self {
        Self { query: Signal::new(String::new()), limit: Signal::new(90) }
    }
}

// Keep the header and table in the same keyed route. Leaving Songs drops the
// query and paging state without subscribing the whole page to each keystroke.
#[component]
pub(super) fn SongSearchScope(children: Element) -> Element {
    use_context_provider(ListSearch::new);
    children
}

#[component]
pub(super) fn SongSearch() -> Element {
    let search = use_context::<ListSearch>();
    rsx! { TrackFilter { search } }
}

#[component]
fn TrackFilter(search: ListSearch, counts: Option<(usize, usize)>) -> Element {
    let selection = try_consume_context::<TrackSelection>();
    let ListSearch { mut query, mut limit } = search;
    let value = query();
    let mut change = move |text: String| {
        if let Some(sel) = selection { sel.clear(); }
        limit.set(90);
        query.set(text);
    };
    rsx! {
        div { class: "track-filter-row",
            label { class: "search-field track-filter",
                Glyph { name: "search" }
                Placeholder { shown: value.is_empty(), text: t("Поиск в списке") }
                input { r#type: "search", value: value.clone(), "aria-label": t("Поиск в списке"),
                    onkeydown: move |event| {
                        event.stop_propagation();
                        if event.key() == Key::Escape { change(String::new()); }
                    },
                    oninput: move |event| change(event.value()),
                }
            }
            if !value.is_empty() {
                if let Some((shown, total)) = counts {
                    span { class: "subtle", "{shown} / {total}" }
                }
                IconButton { icon: "close", label: t("Очистить поиск"), action: move |_| change(String::new()) }
            }
        }
    }
}

#[component]
pub(super) fn Tracks(
    #[props(into)] tracks: TrackSource,
    #[props(default)] queue: bool,
    #[props(default)] table: bool,
    #[props(default)] single: bool,
    positions: Option<Vec<usize>>,
    #[props(default)] paged: bool,
    #[props(default)] playlist: bool,
    #[props(default)] album_artist: Option<String>,
) -> Element {
    let album = album_artist.is_some();
    let selectable = !queue;
    let list_id = use_hook(next_list_id);
    let window=super::super::shell::use_window();
    let mut reveal=use_signal(||None::<usize>);
    use_effect(move || {
        if reveal().is_some() {
            window.scroll_into_view("juniper-content","playing-occurrence",false);
            super::super::shell::focus("playing-occurrence");
            reveal.set(None);
        }
    });
    let selection = try_consume_context::<TrackSelection>();
    let ui = use_context::<Ui>();
    use_drop(move || {
        if let Some(TrackSelection(mut signal)) = selection
            && signal.peek().owner == list_id
        {
            signal.set(TrackSelectionState::default());
        }
    });

    let header = try_consume_context::<ListSearch>().filter(|_| table);
    let list_search = use_hook(move || header.unwrap_or_else(ListSearch::new));
    let ListSearch { query, mut limit } = list_search;
    let mut sort = use_signal(|| None::<(usize, bool)>);
    let sorting = sort();
    let play_revision = if matches!(sorting, Some((6, _))) { *ui.queue.read() } else { 0 };
    let cached = use_hook(|| std::rc::Rc::new(std::cell::RefCell::new(None::<ListOrderCache>)));
    let player = ui.player.peek();
    let plays = |track: &Track| {
        track
            .play_count
            .or_else(|| player.settings.queue.play_count(track))
    };
    let columns = [
        t("Название"),
        t("Время"),
        t("Артист"),
        t("Альбом"),
        t("Дата добавления"),
        t("Жанр"),
        t("Прослушивания"),
    ];
    let total = tracks.len();
    let search = use_hook(|| std::rc::Rc::new(std::cell::RefCell::new(ListFilter::default())));
    let searchable = header.is_some() || ((playlist || table) && total > 8);
    let (order_indices, dates_available) = {
        let mut slot = cached.borrow_mut();
        if let Some(previous) = slot.as_ref()
            && previous.source == tracks && previous.sort == sorting && previous.play_revision == play_revision
        {
            (previous.order.clone(), previous.has_dates)
        } else {
            let mut order = (0..total).collect::<Vec<_>>();
            if table && let Some((column, reversed)) = sorting {
                order.sort_by(|&a, &b| {
                    let (left, right) = (&tracks[a], &tracks[b]);
                    let order = match column {
                        1 => left.duration.cmp(&right.duration),
                        2 => left.artist.cmp(&right.artist),
                        3 => left.album.cmp(&right.album),
                        4 => return compare_added(left.date_added, right.date_added, reversed),
                        5 => left.genre.cmp(&right.genre),
                        6 => {
                            return compare_added(
                                plays(left).map(i64::from),
                                plays(right).map(i64::from),
                                reversed,
                            );
                        }
                        _ => left.title.cmp(&right.title),
                    };
                    if reversed { order.reverse() } else { order }
                });
            }
            let order_indices = Arc::new(order);
            let has_dates = table && tracks.iter().any(|track| track.date_added.is_some());
            *slot = Some(ListOrderCache {
                source: tracks.clone(), sort: sorting, play_revision, order: order_indices.clone(), has_dates,
            });
            (order_indices, has_dates)
        }
    };
    let library_order = (!queue && !single).then(|| LibraryOrder {
        tracks: tracks.clone(),
        indices: order_indices.clone(),
    });
    let query = query();
    let shown = if searchable {
        search.borrow_mut().positions(&tracks, &order_indices, &query)
    } else {
        *search.borrow_mut() = ListFilter::default();
        None
    };
    let filtering = shown.is_some();
    let visible = shown.as_ref().map_or_else(|| order_indices.clone(), |positions| {
        Arc::new(positions.iter().map(|&i| order_indices[i]).collect())
    });
    let count = if paged { visible.len() } else { limit().min(visible.len()) };
    let order = visible.iter().map(|&i| (i, &tracks[i]));

    let selected_set: BTreeSet<usize> = if selectable {
        selection
            .map(|TrackSelection(signal)| {
                let state = signal.read();
                if state.owner == list_id {
                    state
                        .indices
                        .iter()
                        .copied()
                        .filter(|&i| i < total)
                        .collect()
                } else {
                    BTreeSet::new()
                }
            })
            .unwrap_or_default()
    } else {
        BTreeSet::new()
    };

    let selected_tracks: Vec<Track> = if selected_set.is_empty() {
        Vec::new()
    } else {
        order.clone()
            .filter(|(index, _)| selected_set.contains(index))
            .map(|(_, track)| track.clone())
            .collect()
    };
    let playable_selected: Vec<Track> = selected_tracks
        .iter()
        .filter(|track| track.playable())
        .cloned()
        .collect();
    let catalog_selected: Vec<Track> = selected_tracks
        .iter()
        .filter(|track| track.in_catalog())
        .cloned()
        .collect();
    let selected_count = selected_tracks.len();
    let remove_indices: Vec<usize> = selected_set.iter().copied().collect();
    let editable_list = playlist
        && player.view == View::Collection
        && player
            .page
            .as_ref()
            .and_then(|p| p.as_ref().ok())
            .and_then(|page| page.collection.as_ref())
            .is_some_and(|item| item.can_edit && item.kind == "library-playlists");
    let can_queue = player.playable() && !playable_selected.is_empty();
    let can_playlist =
        player.has_catalog() && !player.playlists.busy() && !catalog_selected.is_empty();
    let playlists_busy = player.playlists.busy();
    let next_tracks = playable_selected.clone();
    let append_tracks = playable_selected;
    let playlist_tracks = catalog_selected;

    rsx! {
        if searchable && !queue && player.settings.queue.current.is_some() {
            button { class:"queue-clear", onclick: {
                let rows=visible.clone();
                let source=tracks.clone();
                move |_| {
                    let pos=ui.player.peek().settings.queue.current.as_ref()
                        .and_then(|current| locate(current,&source,&rows));
                    if let Some(i)=pos {
                        if i>=limit() { limit.set((i/90+1)*90); }
                        reveal.set(Some(rows[i]));
                    } else {
                        ui.update(|p|p.notice(t("В этом списке или фильтре нет однозначного совпадения.")));
                    }
                }
            }, {t("Показать играющий трек")} }
        }
        if searchable {
            if header.is_none() {
                TrackFilter { search: list_search, counts: (visible.len(), total) }
            } else if filtering {
                span { class: "subtle", "{visible.len()} / {total}" }
            }
            if visible.is_empty() { p { class: "subtle", {t("Ничего не найдено.")} } }
        }
        if selectable && selected_count > 0 {
            div { class: "selection-bar", role: "toolbar", "aria-label": t("Действия с выбранными треками"),
                span { class: "selection-count", {tf("Выбрано: {}", &[&selected_count])} }
                div { class: "selection-actions",
                    button {
                        class: "button selection-next",
                        disabled: !can_queue,
                        onclick: move |_| {
                            ui.update(|p| p.queue_tracks_next(next_tracks.clone()));
                            if let Some(sel) = selection { sel.clear(); }
                        },
                        {t("Воспроизвести далее")}
                    }
                    button {
                        class: "button selection-queue",
                        disabled: !can_queue,
                        onclick: move |_| {
                            ui.update(|p| p.queue_tracks_append(append_tracks.clone()));
                            if let Some(sel) = selection { sel.clear(); }
                        },
                        {t("В очередь")}
                    }
                    button {
                        class: "button selection-playlist",
                        disabled: !can_playlist,
                        onclick: move |_| {
                            ui.update(|p| p.choose_playlist(playlist_tracks.clone()));
                            if let Some(sel) = selection { sel.clear(); }
                        },
                        {t("В плейлист")}
                    }
                    if editable_list {
                        button {
                            class: "button selection-remove",
                            disabled: playlists_busy,
                            onclick: move |_| {
                                ui.update(|p| p.remove_playlist_songs(&remove_indices));
                                if let Some(sel) = selection { sel.clear(); }
                            },
                            {t("Удалить из плейлиста")}
                        }
                    }
                    button {
                        class: "button ghost selection-clear",
                        onclick: move |_| { if let Some(sel) = selection { sel.clear(); } },
                        {t("Снять выделение")}
                    }
                }
            }
        }
        div { class: "track-list", class: if table { "song-table" }, class: if album { "album-tracks" }, class: if playlist { "playlist-tracks" },
            if playlist {
                div { class: "track-columns track-grid",
                    span {}
                    span { {t("Песня")} }
                    span { {t("Артист")} }
                    span { class: "column-3", {t("Альбом")} }
                    span { class: "column-1", {t("Время")} }
                    span {}
                }
            }
            if table {
                div { class: "track-columns track-grid",
                    span { class: "track-index", "#" }
                    for (column, label) in columns.into_iter().enumerate() {
                        button {
                            key: "{label}", class: "column-{column}",
                            title: match column {
                                4 if !dates_available => t("Apple Music не предоставил даты добавления"),
                                6 => t("Прослушивания Apple Music, если доступны, или прослушивания в Juniper"),
                                _ => label,
                            },
                            disabled: column == 4 && !dates_available,
                            "aria-pressed": sorting.is_some_and(|(index, _)| index == column).to_string(),
                            onclick: move |_| {
                                let reversed = sorting.is_some_and(|(index, reversed)| index == column && !reversed);
                                if let Some(sel) = selection { sel.clear(); }
                                sort.set(Some((column, reversed)));
                            },
                            "{label}"
                            if let Some((index, reversed)) = sorting.filter(|(index, _)| *index == column) {
                                span { key: "{index}", "aria-label": if reversed { t("По убыванию") } else { t("По возрастанию") }, if reversed { " ↓" } else { " ↑" } }
                            }
                        }
                    }
                }
            }
            for (position, (index, track)) in order.take(count).enumerate() {
                TrackRow { key: "{index}-{track.id}-{track.entry}", reveal: reveal()==Some(index), index: positions.as_ref().map_or(index, |v| v[index]),
                    position, play_position: shown.as_ref().map_or(position, |v| v[position]),
                    track: track.clone(), queue, table, album, playlist, filtering,
                    show_credit: album_artist.as_ref().is_some_and(|artist| {
                        !track.artist.trim().is_empty() && track.artist.trim() != artist.trim()
                    }),
                    library_order: library_order.clone(),
                    selectable,
                    selected: selected_set.contains(&index),
                    list_id,
                    order_indices: visible.clone(),
                }
            }
        }
        if count < visible.len() {
            button { class: "button more-tracks", onclick: move |_| *limit.write() += 90, {t("Показать ещё")} }
        }
    }
}

fn locate(current:&Track, source:&[Track], visible:&[usize])->Option<usize> {
    let matches=|row:usize|source.get(row).is_some_and(|t|current.same_song(t));
    let row=if let Some(row)=current.source_row.filter(|&i|matches(i)) {
        row
    } else {
        let mut hits=(0..source.len()).filter(|&i|matches(i));
        let row=hits.next()?;
        if hits.next().is_some(){return None;}
        row
    };
    visible.iter().position(|&i|i==row)
}

#[test]
fn locate_filtered_reverse_page() {
    let mut songs=vec![Track{id:"1".into(),store:"ru".into(),..Default::default()};190];
    songs[3].source_row=Some(3);
    let rows=(0..190).rev().collect::<Vec<_>>();
    assert_eq!(locate(&songs[3],&songs,&rows),Some(186));
    assert_eq!(locate(&songs[3],&songs,&rows[..180]),None);
    assert_eq!(locate(&songs[2],&songs,&rows),None);
}

pub(super) fn compare_added(left: Option<i64>, right: Option<i64>, descending: bool) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (left, right) {
        (Some(left), Some(right)) if descending => right.cmp(&left),
        (Some(left), Some(right)) => left.cmp(&right),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

pub(super) fn date_added(timestamp: i64) -> Option<String> {
    let date = time::OffsetDateTime::from_unix_timestamp(timestamp).ok()?;
    Some(crate::i18n::short_date(date.day(), u8::from(date.month()), date.year()))
}

#[component]
pub(super) fn TrackRow(
    #[props(default)] reveal:bool,
    index: usize,
    position: usize,
    play_position: usize,
    filtering: bool,
    playlist: bool,
    track: Track,
    queue: bool,
    table: bool,
    album: bool,
    show_credit: bool,
    library_order: Option<LibraryOrder>,
    selectable: bool,
    selected: bool,
    list_id: u64,
    order_indices: Arc<Vec<usize>>,
) -> Element {
    let ui = use_context::<Ui>();
    let selection = try_consume_context::<TrackSelection>();
    let menu = super::super::controls::use_menu_scope();
    let _ = ui.structure.read();
    let playback_row = use_memo(use_reactive!(|track| {
        let _ = ui.queue.read();
        let _ = ui.structure.read();
        let player = ui.player.peek();
        (
            player
                .settings
                .queue
                .current
                .as_ref()
                .is_some_and(|song| if queue {song.entry!=0 && song.entry==track.entry}
                    else {song.same_song(&track) && song.source_row.is_none_or(|i|i==index)}),
            player.settings.queue.play_count(&track),
        )
    }));
    let (active, local_plays) = playback_row();
    let player = ui.player.peek();
    let play = track.clone();
    let artist = track.clone();
    let open_album = track.clone();
    let enabled = track.playable() && player.playable();
    let artist_enabled = !track.artist.trim().is_empty() && player.has_catalog();
    let favorite = (album || table || playlist) && player.remote_favorite(&track);
    let downloaded = player.is_downloaded(&track.id);
    let downloading = player.offline_pending.contains(&track.id);
    let queued = !downloaded && !downloading && player.is_downloading(&track.id);
    let date = track.date_added.and_then(date_added);
    let plays = track
        .play_count
        .or(local_plays)
        .map_or_else(|| "—".to_owned(), |value| value.to_string());
    let source = if track.play_count.is_some() {
        "Apple Music"
    } else {
        t("Прослушивания в Juniper")
    };
    let menu_order = library_order.clone();
    let editable = playlist && player.view == View::Collection
        && player.page.as_ref().and_then(|p| p.as_ref().ok()).and_then(|page| page.collection.as_ref()).is_some_and(|item| item.can_edit);
    let draggable = editable && !filtering && !player.playlists.busy();
    let marker = use_memo(move || playlist.then(|| drag::marker(index)).flatten());
    let mut context = menu.on_context_down(ui);
    let row_order = order_indices.clone();
    let name_order = order_indices;
    rsx! {
        div { class: "track-row track-grid", "data-active": active.to_string(),
            "data-selected": selected.then_some("true"),
            "data-drop": if draggable { marker() } else { None },
            "data-reorder": draggable.then_some("true"),
            onmousedown: move |event| {
                let mods = event.modifiers();
                let selecting = selectable
                    && (mods.contains(Modifiers::CONTROL) || mods.contains(Modifiers::SHIFT));
                if draggable && !selecting { drag::start(ui, index, &event); }
                context(event);
            },
            onmousemove: move |event| if draggable { drag::over(ui, index, event); },
            onmouseup: move |event| if draggable { drag::release(ui, index, event); },
            onclick: move |event| {
                if !selectable {
                    return;
                }
                let mods = event.modifiers();
                let ctrl = mods.contains(Modifiers::CONTROL);
                let shift = mods.contains(Modifiers::SHIFT);
                if ctrl || shift {
                    event.prevent_default();
                    event.stop_propagation();
                    apply_selection_click(selection, list_id, index, position, &row_order, ctrl, shift);
                }
            },
            oncontextmenu: menu.on_context(ui),
            span { class: "track-index", title: draggable.then(|| t("Перетащите, чтобы изменить порядок песен")),
                if playlist {
                    if favorite { span { title: t("Избранное Apple Music"), Glyph { name: "star-filled" } } }
                } else {
                    span { "{position + 1}" }
                }
                if draggable { Glyph { name: "grip" } }
            }
            button { class: "track-name", id: reveal.then_some("playing-occurrence"), disabled: !enabled, onclick: move |event| {
                let mods = event.modifiers();
                let ctrl = mods.contains(Modifiers::CONTROL);
                let shift = mods.contains(Modifiers::SHIFT);
                if selectable && (ctrl || shift) {
                    event.prevent_default();
                    event.stop_propagation();
                    apply_selection_click(selection, list_id, index, position, &name_order, ctrl, shift);
                    return;
                }
                if selectable && let Some(sel) = selection {
                    sel.clear();
                }
                ui.transport(|p| {
                    if queue { p.track_action(&play, TrackAction::Jump(index)); }
                    else if let Some(order) = &library_order { p.play_rows(order.iter(), play_position,Some(&order.indices)); }
                    else { p.track_action(&play, TrackAction::Play); }
                });
            },
                if !table && !album { Cover { art: crate::covers::artwork(&player.settings, &track), pixels: 96 } }
                span { class: "track-copy",
                    span { class: "track-title-line",
                        span { class: "track-title", title: "{track.title}", "{track.title}" }
                        if track.explicit { ExplicitBadge {} }
                        if downloaded {
                            span { class: "offline-badge", title: t("Доступно оффлайн"), "aria-label": t("Доступно оффлайн"),
                                Glyph { name: "download-done" }
                            }
                        } else if downloading {
                            span { class: "offline-badge downloading", title: t("Загружается…"), "aria-label": t("Загружается…"),
                                super::super::controls::Spinner {}
                            }
                        } else if queued {
                            span { class: "offline-badge queued", title: t("В очереди на скачивание"), "aria-label": t("В очереди на скачивание"),
                                Glyph { name: "download" }
                            }
                        }
                    }
                    if !album || show_credit {
                        span { class: "track-caption", title: "{track.artist}", "{track.artist}" }
                    }
                }
                if table && favorite {
                    FavoriteMark {}
                }
            }
            if !playlist { time { class: "track-duration", "{time_text(track.duration)}" } }
            if album {
                if favorite { FavoriteMark {} } else { span { class: "track-badges" } }
            } else {
                button { class: "track-artist", title: "{track.artist}", disabled: !artist_enabled,
                    onclick: move |_| ui.update(|p| p.open_artist_for(&artist)), "{track.artist}"
                }
                button { class: "track-album", title: "{track.album}", disabled: !player.has_catalog() || !track.in_catalog() || track.album.is_empty(),
                    onclick: move |_| ui.update(|p| p.track_action(&open_album, TrackAction::Album)), "{track.album}"
                }
                if playlist { time { class: "track-duration", "{time_text(track.duration)}" } }
                if table {
                    span { class: "track-added", title: date.as_deref().unwrap_or(t("Apple Music не предоставил дату добавления")), {date.as_deref().unwrap_or("—")} }
                    span { class: "track-genre", title: "{track.genre}", "{track.genre}" }
                    span { class: "track-plays", title: "{source}", "{plays}" }
                }
            }
            ContextMenu { scope: menu, label: t("Действия с треком"), class: "track-menu",
                TrackMenu { track: track.clone(), queue_index: queue.then_some(index),
                    playlist_index: editable.then_some(index),
                    library: menu_order.map(|order| (order, play_position)),
                }
            }
        }
    }
}

#[component]
pub(super) fn ExplicitBadge() -> Element {
    rsx! { span { class: "explicit-badge", title: t("Ненормативный контент"), "aria-label": t("Ненормативный контент"), "E" } }
}

#[component]
pub(super) fn FavoriteMark() -> Element {
    rsx! {
        span { class: "track-badges",
            span { title: t("Избранное Apple Music"), "aria-label": t("Избранное Apple Music"), Glyph { name: "star-filled" } }
        }
    }
}

#[component]
pub(super) fn SmartTracks(tracks:TrackSource)->Element {
    let ui=use_context::<Ui>();
    let _=ui.structure.read();
    let mut selected=use_signal(||None::<usize>);
    let mut expanded=use_signal(||false);
    let options=[t("Давно не слушал"),t("Недавно добавил"),t("Любимые офлайн"),t("Пропускаю слишком часто")];
    let filters=[t("Давно не слушал"),t("Недавно добавил"),t("В избранном"),t("Загружено"),t("Пропускаю слишком часто")];
    let sort=[t("Сначала давно прослушанные"),t("Сначала новые"),t("Название"),t("По числу пропусков")];
    let player=ui.player.peek();
    let active=selected();
    let slot=active.unwrap_or(0);
    let rule=player.settings.smart_lists.0[slot];
    let filtered=if active.is_some(){
        let _=ui.queue.read();
        let saved=player.offline.entries.iter().map(|e|e.track.id.as_str()).collect();
        Some(rule.select(&tracks,&player.settings.queue,&saved,|t|player.remote_favorite(t),time::OffsetDateTime::now_utc().unix_timestamp()))
    }else{None};
    rsx!{
        button { class:"queue-clear","aria-expanded":expanded().to_string(), onclick:move |_|{
            expanded.toggle(); if !expanded(){selected.set(None);}
        }, {t("Умные плейлисты")} }
        if expanded(){
            div {class:"stats-card",style:"display:flex;flex-flow:row wrap;gap:8px;align-items:center;",
                for (i,item) in options.iter().enumerate(){
                    button {class:"button","aria-pressed":(active==Some(i)).to_string(),onclick:move |_|selected.set(Some(i)),"{item}"}
                }
                if let Some((count,ref results))=filtered {
                    p {class:"subtle",style:"width:100%;",{t("Медиатека, загрузки и измеренные прослушивания на этом устройстве. Неизвестные даты не учитываются.")}}
                    button {class:"button", onclick:move |_|ui.settings(|s|s.smart_lists.0[slot].any = !rule.any),
                        if rule.any {{t("Любое условие")}}else{{t("Все условия")}} }
                    for (i,filter) in filters.iter().enumerate() {
                        button {class:"button","aria-pressed":rule.enabled[i].to_string(),onclick:move |_|ui.settings(|s|s.smart_lists.0[slot].enabled[i] = !rule.enabled[i]),
                            if rule.enabled[i] { "✓ " } "{filter}"
                        }
                    }
                    for (i,label,n,max) in [(0,t("Дней"),rule.days,3650u16),(1,t("Пропусков"),rule.skips,100),(2,t("Лимит"),rule.limit,500)]{
                        label { "{label} "
                            input { r#type:"number", style:"width:68px;",min:"1",max:"{max}",value:"{n}",
                                onchange:move |e| if let Ok(value)=e.value().parse::<u16>(){ui.settings(|s|{
                                    let r=&mut s.smart_lists.0[slot];
                                    let dest=match i{0=>&mut r.days,1=>&mut r.skips,_=>&mut r.limit};
                                    *dest=value.clamp(1,max);
                                })}
                            }
                        }
                    }
                    button {class:"button", onclick:move |_|ui.settings(|s|s.smart_lists.0[slot].sort=(rule.sort%4+1)%4), "{sort[usize::from(rule.sort%4)]}" }
                    span {role:"status",{tf("Показано {} из {}",&[&results.len(),&count])}}
                }
            }
        }
        if let Some((_,results))=filtered {
            Tracks { key:"smart-{slot}", tracks:results,table:true }
        }else{
            Tracks {tracks,table:true}
        }
    }
}
