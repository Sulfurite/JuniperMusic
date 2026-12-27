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

#[derive(Clone, PartialEq)]
pub(in crate::desktop) struct LibraryOrder {
    tracks: TrackSource,
    indices: Arc<Vec<usize>>,
}

impl LibraryOrder {
    pub(in crate::desktop) fn len(&self) -> usize {
        self.indices.len()
    }

    pub(in crate::desktop) fn iter(&self) -> impl Iterator<Item = &Track> + Clone {
        self.indices.iter().map(|&i| &self.tracks[i])
    }
}

#[component]
pub(super) fn Tracks(
    #[props(into)] tracks: TrackSource,
    #[props(default)] queue: bool,
    #[props(default)] table: bool,
    #[props(default)] playlist: bool,
    #[props(default)] album_artist: Option<String>,
) -> Element {
    let album = album_artist.is_some();
    let selectable = !queue;
    let list_id = use_hook(next_list_id);
    let selection = try_consume_context::<TrackSelection>();
    let ui = use_context::<Ui>();
    use_drop(move || {
        if let Some(TrackSelection(mut signal)) = selection
            && signal.peek().owner == list_id
        {
            signal.set(TrackSelectionState::default());
        }
    });

    let mut limit = use_signal(|| 90);
    let mut sort = use_signal(|| None::<(usize, bool)>);
    let sorting = sort();
    if matches!(sorting, Some((6, _))) {
        let _ = ui.queue.read();
    }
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
    let dates_available = tracks.iter().any(|track| track.date_added.is_some());
    let total = tracks.len();
    let count = limit().min(total);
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
    let library_order = (table || playlist).then(|| LibraryOrder {
        tracks: tracks.clone(),
        indices: order_indices.clone(),
    });
    let order = order_indices.iter().map(|&i| (i, &tracks[i]));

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
                TrackRow { key: "{index}-{track.id}", index, position, track: track.clone(), queue, table, album,
                    show_credit: album_artist.as_ref().is_some_and(|artist| {
                        !track.artist.trim().is_empty() && track.artist.trim() != artist.trim()
                    }),
                    library_order: library_order.clone(),
                    selectable,
                    selected: selected_set.contains(&index),
                    list_id,
                    order_indices: order_indices.clone(),
                }
            }
        }
        if count < total {
            button { class: "button more-tracks", onclick: move |_| *limit.write() += 90, {t("Показать ещё")} }
        }
    }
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
    index: usize,
    position: usize,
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
                .is_some_and(|song| song.same_song(&track)),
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
    let playlist = !table && library_order.is_some();
    let favorite = (album || table || playlist) && player.remote_favorite(&track);
    let downloaded = player.is_downloaded(&track.id);
    let downloading = player.is_downloading(&track.id);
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
    let draggable = editable && !player.playlists.busy();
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
            button { class: "track-name", disabled: !enabled, onclick: move |event| {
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
                    else if let Some(order) = &library_order { p.play_library_from(order.iter(), position); }
                    else { p.track_action(&play, TrackAction::Play); }
                });
            },
                if !table && !album { Cover { art: track.art.clone(), pixels: 96 } }
                span { class: "track-copy",
                    span { class: "track-title-line",
                        span { class: "track-title", title: "{track.title}", "{track.title}" }
                        if track.explicit { ExplicitBadge {} }
                        if downloaded {
                            span { class: "offline-badge", title: t("Доступно оффлайн"), "aria-label": t("Доступно оффлайн"),
                                Glyph { name: "download-done" }
                            }
                        } else if downloading {
                            span { class: "offline-badge downloading", title: t("Загружается…"),
                                super::super::controls::Spinner {}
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
                    library: menu_order.map(|order| (order, position)),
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
