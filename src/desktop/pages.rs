use super::{
    Modal, Ui,
    controls::{
        CollectionMenu, ContextMenu, Glyph, IconButton, Loading, Placeholder, TrackMenu,
    },
    media::{Cover, playlist_art},
    player::{
        CollectionAction, Confirmation, LibraryTab, Player, TrackAction, View,
        supports_collection_play,
    },
    preferences::Preferences,
    time_text,
};
use crate::{
    artist_data::Provider,
    i18n::{t, tf, tn, tnf, tr},
    catalog::{ArtistSection, Collection, FavoriteKey, FavoriteTarget, Group, Page, public_music_url},
    engine::Connection,
    lyrics::LyricsContent,
    model::{ArtistListenersSource, LyricsStyle, Playback, Track},
};
use dioxus::prelude::*;
use std::sync::Arc;

mod artist;
mod cards;
mod collection;
mod queue;
mod stage;
mod stats;
mod tracks;

pub(super) use artist::{ArtistInfo, copy_music_link};
pub(super) use collection::ZoomedCover;
pub(super) use collection::localized_release_date;
pub(super) use collection::shelf_title;
pub(super) use queue::ListeningPanel;
pub(super) use stage::{KeptLyrics, LyricsStage};
pub(super) use tracks::{LibraryOrder, provide_selection};
use self::{artist::*, cards::*, collection::*, queue::*, stage::*, stats::*, tracks::*};


#[component]
pub(super) fn Content() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let view = player.view;
    let page = player.page.clone();
    let collection = page
        .as_ref()
        .and_then(|result| result.as_ref().ok())
        .and_then(|page| page.collection.as_ref())
        .or(player.collection.as_ref());
    let active_tab = player.active_library_tab();
    let split_artist = active_tab == Some(LibraryTab::Artists) && player.library_artists.is_some();
    let route = match (active_tab, view) {
        (Some(tab), _) => tab.label().to_owned(),
        (_, View::Collection | View::ArtistSection(_)) => {
            format!(
                "{}-{}",
                view.title(),
                player
                    .collection
                    .as_ref()
                    .map_or("", |item| item.id.as_str())
            )
        }
        (_, View::Connections) => t("Подключения").to_owned(),
        (_, View::HomeSection(index)) => format!("home-{index}"),
        _ => view.title().to_owned(),
    };
    let artist = !split_artist && view == View::Collection && collection.is_some_and(is_artist);
    let section_title = match view {
        View::HomeSection(index) => page.as_ref().and_then(|result| result.as_ref().ok())
            .and_then(|page| page.groups.get(usize::from(index)))
            .map(|group| shelf_title(&group.title)),
        _ => None,
    };
    let title = if view == View::Collection {
        collection.map_or(view.title(), super::radio::collection_title)
    } else if let Some(title) = &section_title {
        title.as_str()
    } else {
        view.title()
    };
    let content_class = if matches!(view, View::Settings | View::Connections) {
        "content settings-content split-content"
    } else if split_artist {
        "content library-content split-content"
    } else if active_tab.is_some() {
        "content library-content"
    } else if artist {
        "content artist-content"
    } else {
        "content"
    };
    let body = rsx! {
            if matches!(view, View::Settings | View::Connections) {
                Preferences { connections: view == View::Connections }
            } else if let View::Plugin(plugin) = view {
                super::plugins::ui::Page { plugin }
            } else if view == View::Queue {
                Queue {}
            } else if view == View::Downloads {
                DownloadsView {}
            } else if view == View::Stats {
                Stats {}
            } else if view == View::ForYou && matches!(player.connection, Connection::SignedOut { embedded_auth: true }) {
                section { class: "welcome",
                    div { class: "welcome-art", "aria-hidden": "true",
                        div { class: "welcome-disc",
                            for size in [90, 81, 73, 64, 56, 48] {
                                span { class: "welcome-groove", style: "width:{size}%;height:{size}%;" }
                            }
                            span { class: "welcome-label" }
                        }
                        div { class: "welcome-sleeve",
                            span { class: "welcome-sun" }
                            span { class: "welcome-hill far" }
                            span { class: "welcome-hill near" }
                            Glyph { name: "note" }
                        }
                    }
                    h1 { "Juniper Music" }
                    p { {t("Войдите, чтобы слушать свою медиатеку, плейлисты и рекомендации Apple Music.")} }
                    button { class: "button primary", onclick: move |_| ui.update(super::preferences::begin_login), {t("Войти в Apple Music")} }
                    small { {t("Для воспроизведения нужна подписка Apple Music.")} }
                }
            } else {
                if active_tab == Some(LibraryTab::Playlists) {
                    if !matches!(page, Some(Ok(_))) {
                        div { class: "playlist-heading", h1 { {t("Все плейлисты")} } }
                    }
                } else if let Some(tab) = active_tab {
                    div { class: "library-heading",
                        div { class: "library-heading-title",
                            h1 { "{tab.label()}" }
                            if tab == LibraryTab::Songs && page.as_ref().is_some_and(|result| {
                                result.as_ref().is_ok_and(|page| page.groups.iter().any(|g| !g.tracks.is_empty()))
                            }) {
                                SongSearch {}
                            }
                        }
                        div { class: "library-heading-controls",
                            div { class: "tabs", "aria-label": t("Разделы медиатеки"),
                                for candidate in LibraryTab::SECTIONS {
                                    button { key: "{candidate.label()}", "aria-pressed": (tab == candidate).to_string(),
                                        onclick: move |_| ui.update(|p| p.select_library_tab(candidate)), "{candidate.label()}"
                                    }
                                }
                            }
                            if tab == LibraryTab::Songs && player.has_catalog() {
                                button {
                                    class: "button upload-songs-btn",
                                    disabled: player.cloud_uploading,
                                    onclick: move |_| {
                                        let title = t("Выберите аудиофайлы для загрузки").to_owned();
                                        spawn(async move {
                                            let paths = crate::file_dialog::modal(move || {
                                                crate::file_dialog::pick_audio_files(&title)
                                            })
                                            .await
                                            .unwrap_or_default();
                                            if !paths.is_empty() {
                                                ui.update(|p| p.upload_local_files(paths));
                                            }
                                        });
                                    },
                                    Glyph { name: "upload" }
                                    span { {if player.cloud_uploading { t("Загружаем…") } else { t("Загрузить песни…") }} }
                                }
                            }
                        }
                    }
                } else if view != View::Collection {
                    h1 { "{title}" }
                }
                if player.show_music_pins && active_tab.is_some() && !player.settings.music_pins.is_empty() {
                    PinsStrip {}
                }
                if split_artist {
                    ArtistBrowser {}
                } else if let (Some(LibraryTab::Playlists), Some(Ok(page))) = (active_tab, &page) {
                    PlaylistLibrary { page: VisiblePage(page.clone()) }
                } else if let (View::Favorites, Some(Ok(page))) = (view, &page) {
                    FavoritesBody { page: VisiblePage(page.clone()) }
                } else if player.on_radio_page() && let Some(Ok(page)) = page {
                    super::radio::RadioPage { page: super::radio::RadioData(page) }
                } else if let Some(Ok(page)) = page {
                    PageBody { page: VisiblePage(page), view, tab: player.library_tab }
                } else if let Some(Err(error)) = page {
                    div { class: "empty", role: "status",
                        p { "{error.message()}" }
                        button { class: "button", onclick: move |_| ui.update(Player::refresh), {t("Повторить")} }
                    }
                } else if !player.has_catalog() && !matches!(player.connection, Connection::Connecting(_)) {
                    if view == View::Recent && player.settings.queue.recent().next().is_some() {
                        Tracks { single: true, tracks: player.settings.queue.recent().cloned().collect::<Vec<_>>() }
                    } else {
                        div { class: "empty",
                            p { "{player.connection_message()}" }
                            if matches!(player.connection, Connection::SignedOut { embedded_auth: true }) {
                                button { class: "button primary", onclick: move |_| ui.update(super::preferences::begin_login), {t("Войти в Apple Music")} }
                            } else {
                                button { class: "button primary", onclick: move |_| ui.update(|p| p.navigate(View::Connections)), {t("Настройки подключения")} }
                            }
                        }
                    }
                } else {
                    if view == View::Collection { h1 { "{title}" } }
                    Loading { label: match player.connection {
                        Connection::Connecting(message) => message,
                        _ => t("Загружаем музыку…"),
                    } }
                }
            }
    };
    rsx! {
        for (route, body) in [(route, body)] {
            main { key: "{route}", id: "juniper-content", class: content_class,
                if active_tab == Some(LibraryTab::Songs) {
                    SongSearchScope { {body} }
                } else {
                    {body}
                }
            }
        }
    }
}

// Catalog pages are shared by the engine and the navigation cache.
#[derive(Clone)]
struct VisiblePage(Arc<Page>);
impl PartialEq for VisiblePage {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

#[component]
fn PageBody(page: VisiblePage, view: View, tab: LibraryTab) -> Element {
    let ui = use_context::<Ui>();
    if matches!(view, View::ForYou | View::Recent) {
        let _ = ui.structure.read();
    }
    let recent_revision = use_memo(move || {
        let _ = ui.queue.read();
        ui.player.peek().logged_playback
    });
    if matches!(view, View::ForYou | View::Recent) {
        let _ = recent_revision.read();
    }
    let player = ui.player.peek();
    let page = &page.0;
    let data = page.collection.as_ref().or(player.collection.as_ref());
    let artist = data.filter(|item| view == View::Collection && is_artist(item));
    let animation = player.settings.motion_artwork && super::motion_allowed(&player.settings);
    let album_artist = data
        .filter(|item| view == View::Collection && item.kind.ends_with("albums"))
        .map(|item| item.artist.as_str());
    let album = album_artist.is_some();
    let picks = if view == View::ForYou {
        page.groups
            .iter()
            .filter(|group| group.title != crate::catalog::RECENTLY_PLAYED)
            .filter_map(|group| group.collections.iter().find(|item| item.art.is_some()))
            .take(4)
            .cloned()
            .collect::<Vec<_>>()
    } else if view == View::Browse {
        page.groups
            .iter()
            .filter(|group| group.title == crate::catalog::EDITORIAL)
            .flat_map(|group| &group.collections)
            .filter(|item| item.art.is_some())
            .take(2)
            .cloned()
            .collect()
    } else {
        Vec::new()
    };
    let recent = if view == View::ForYou || view == View::Recent {
        player.settings.queue.recent().cloned().collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let collection_tracks = page
        .groups
        .iter()
        .flat_map(|group| &group.tracks)
        .filter(|track| track.playable());
    let top = ArtistSection::TopSongs.title();
    let latest = crate::catalog::LATEST_RELEASE;
    let home_section = match view {
        View::HomeSection(index) => Some(usize::from(index)),
        _ => None,
    };
    let home = view == View::ForYou;
    let groups = page.groups.iter().enumerate().filter(|(index, group)| {
        home_section.is_none_or(|selected| *index == selected)
            && (artist.is_none() || (group.title != top && group.title != latest))
    });
    let content_empty = groups
        .clone()
        .all(|(_, group)| group.tracks.is_empty() && group.collections.is_empty())
        && recent.is_empty()
        && view != View::Collection;
    let recent_empty = recent.is_empty();
    let track_count = if view == View::Collection {
        collection_tracks.clone().count()
    } else {
        0
    };
    rsx! {
        if view == View::Collection {
            if let Some(item) = artist {
                {
                    let top_tracks = page.groups.iter().find(|group| group.title == top)
                        .map(|group| group.tracks.as_slice()).unwrap_or_default();
                    let latest_release = page.groups.iter().find(|group| group.title == latest)
                        .and_then(|group| group.collections.first()).cloned();
                    rsx! {
                        ArtistHero { item: item.clone(), tracks: top_tracks.iter().filter(|track| track.playable()).cloned().collect::<Vec<_>>() }
                        ArtistHighlights { artist: item.clone(), latest_release, tracks: top_tracks.to_vec() }
                    }
                }
            } else if let Some(item) = data.filter(|item| item.kind == "artist-of-song") {
                h1 { {t("Исполнители песни")} }
                p { class: "subtle", "{item.name}" }
                if page.empty() { p { class: "empty", {t("В каталоге Apple Music не удалось найти исполнителя этой песни.")} } }
            } else if let Some(mut item) = data.cloned() {
                {
                    if item.kind == "library-playlists" && item.track_count.is_none() {
                        item.track_count = u32::try_from(track_count).ok();
                    }
                    rsx! { CollectionHeader { item, tracks: collection_tracks.clone().cloned().collect::<Vec<_>>() } }
                }
            }
        }
        if !picks.is_empty() {
            section { class: "shelf",
                h2 { if view == View::ForYou { {t("Для вас")} } else { {t("Выбор редакции")} } }
                div { class: if view == View::ForYou { "featured-grid" } else { "discover-grid" },
                    for (index, item) in picks.iter().cloned().enumerate() {
                        Card { key: "{index}-{item.id}", item, featured: true, animated: animation }
                    }
                }
            }
        }
        if content_empty {
            p { class: "empty", {t("В этом разделе пока нет музыки.")} }
        }
        for (index, group) in groups {
            if !(group.collections.is_empty() && group.tracks.is_empty()) {
                {
                    let recent_home = view == View::ForYou && group.title == crate::catalog::RECENTLY_PLAYED;
                    let collections = group.collections.iter().filter(|item| {
                        (view != View::Browse || !picks.iter().any(|pick| pick.id == item.id && pick.kind == item.kind))
                            && (view != View::Library || !player.removed_from_library(FavoriteKey::collection(item)))
                    }).collect::<Vec<_>>();
                    let group_tracks = if view == View::Library && player.has_library_removals() {
                        TrackSource::from(group.tracks.iter()
                            .filter(|track| !player.removed_from_library(FavoriteKey::song(track)))
                            .cloned().collect::<Vec<_>>())
                    } else {
                        TrackSource::Group(VisiblePage(page.clone()), index)
                    };
                    let artist_section = artist.and_then(|_| [
                        ArtistSection::TopSongs, ArtistSection::Albums, ArtistSection::Singles,
                        ArtistSection::AppearsOn, ArtistSection::SimilarArtists,
                    ].into_iter().find(|section| section.title() == group.title));
                    // Artist pages show every section as one shelf that pages sideways.
                    let one_row = artist_section.is_some();
                    let release_year = matches!(artist_section, Some(ArtistSection::Albums | ArtistSection::Singles));
                    let artist_link = artist.cloned();
                    let more_by_artist = album && group.title.starts_with(crate::catalog::MORE_BY);
                    let album_shelf = album && (more_by_artist || group.title == crate::catalog::YOU_MIGHT_LIKE);
                    let title = shelf_title(&group.title);
                    rsx! {
                        if album_shelf && !collections.is_empty() {
                            AlbumShelf { key: "{index}", title: title.clone(), items: group.collections.clone(),
                                artist: if more_by_artist { data.and_then(|album| {
                                    let credit = album.artist_credits.first()?;
                                    Some(credited_artist(album, &credit.id, &credit.name))
                                }) } else { None },
                            }
                        } else if !collections.is_empty() || !group_tracks.is_empty() {
                          section { key: "{index}", class: "shelf",
                            if recent_home {
                                h2 { button { class: "section-link", onclick: move |_| ui.update(|p| p.navigate(View::Recent)), "{title}", Glyph { name: "forward" } } }
                            } else if home {
                                h2 { button { class: "section-link",
                                    onclick: move |_| ui.update(|p| p.navigate(View::HomeSection(u8::try_from(index).unwrap_or(u8::MAX)))),
                                    "{title}", Glyph { name: "forward" }
                                } }
                            } else if let (Some(item), Some(section)) = (artist_link, artist_section) {
                                h2 { button { class: "section-link", onclick: move |_| ui.update(|p| p.open_section(item.clone(), section)), "{title}", Glyph { name: "forward" } } }
                            } else if view != View::Library && !matches!(view, View::Recent | View::ArtistSection(_)) && (view != View::Collection || artist.is_some() || group.tracks.is_empty()) {
                                h2 { "{title}" }
                            }
                            if !collections.is_empty() {
                                if one_row {
                                    CardStrip { label: title.clone(),
                                        for item in collections.into_iter().take(if recent_home { 20 } else { usize::MAX }) {
                                            Card { key: "{item.kind}-{item.id}", item: item.clone(), release_year, animated: animation }
                                        }
                                    }
                                } else {
                                    div { class: "cards", "data-one-row": home,
                                        for item in collections.into_iter().take(if home { HOME_ROW } else { usize::MAX }) {
                                            Card {
                                                key: "{item.kind}-{item.id}", item: item.clone(),
                                                animated: animation,
                                            }
                                        }
                                    }
                                }
                            }
                            if !group_tracks.is_empty() {
                                if home {
                                    HomeTracks { label: title.clone(), tracks: group_tracks.iter().take(HOME_ROW).cloned().collect::<Vec<_>>() }
                                } else if view==View::Library && tab==LibraryTab::Songs {
                                    tracks::SmartTracks { key:"{index}-{title}",tracks:group_tracks }
                                } else {
                                    Tracks { key: "{index}-{title}", tracks: group_tracks, table: false,
                                        playlist: view == View::Collection && data.is_some_and(|item| item.kind.ends_with("playlists")),
                                        album_artist: album_artist.map(str::to_owned),
                                    }
                                }
                        }
                            }
                        }
                    }
                }
            }
        }
        if view == View::ForYou && !recent_empty && !page.groups.iter().any(|group| group.title == crate::catalog::RECENTLY_PLAYED) {
            section { class: "shelf",
                h2 { button { class: "section-link", onclick: move |_| ui.update(|p| p.navigate(View::Recent)), {t("Недавно слушали")}, Glyph { name: "forward" } } }
                HomeTracks { label: t("Недавно слушали").to_owned(), tracks: recent.iter().take(HOME_ROW).cloned().collect::<Vec<_>>() }
            }
        }
        if view == View::Recent && page.empty() && !recent_empty {
            Tracks { single: true, tracks: recent }
        }
        if view == View::Collection
            && let Some(item) = data.filter(|item| item.kind.contains("albums"))
        {
            footer { class: "album-footer",
                p { "{item.release_date}" }
                p { {tn(track_count as u64, "{n} трек|{n} трека|{n} треков")} }
                p { "{item.copyright}" }
            }
        }
        if view == View::Collection && data.is_some_and(|item| item.kind.ends_with("playlists")) && track_count > 0 {
            footer { class: "album-footer playlist-footer",
                {tn(track_count as u64, "{n} трек|{n} трека|{n} треков")}
                " · "
                {tn(collection_tracks.map(|track| track.duration).sum::<u64>().div_ceil(60_000), "{n} мин.")}
            }
        }
    }
}

/// The account's Apple Music favorites. Items removed in this session leave at once,
/// before Apple Music's own list catches up.
#[component]
fn FavoritesBody(page: VisiblePage) -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let groups = page.0.groups.iter().map(|group| Group {
        title: group.title.clone(),
        tracks: group.tracks.iter()
            .filter(|track| !player.unfavorited(FavoriteKey::song(track)))
            .cloned().collect(),
        collections: group.collections.iter()
            .filter(|item| !player.unfavorited(FavoriteKey::collection(item)))
            .cloned().collect(),
    }).filter(|group| !group.tracks.is_empty() || !group.collections.is_empty()).collect::<Vec<_>>();
    rsx! {
        if groups.is_empty() {
            p { class: "empty", {t("Добавьте песни, альбомы, артистов или плейлисты в избранное Apple Music — они появятся здесь.")} }
        }
        for group in groups {
            section { key: "{group.title}", class: "shelf",
                h2 { {shelf_title(&group.title)} }
                if !group.collections.is_empty() {
                    div { class: "cards",
                        for item in group.collections {
                            Card { key: "{item.kind}-{item.id}", item }
                        }
                    }
                }
                if !group.tracks.is_empty() {
                    Tracks { tracks: group.tracks }
                }
            }
        }
    }
}

#[component]
fn DownloadsView() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let mut group=use_signal(||None::<String>);
    let mut removing=use_signal(||None::<String>);
    let selected=group();
    let groups=&player.offline.groups;
    let summaries=player.offline.summaries();
    let saved=player.offline.entries.iter().map(|e|e.track.id.as_str()).collect::<std::collections::HashSet<_>>();
    let tracks=if let Some(g)=groups.iter().find(|g|Some(&g.key)==selected.as_ref()) {
        g.tracks.iter().filter(|t|saved.contains(t.id.as_str())).cloned().collect::<Vec<_>>()
    }else if selected.as_deref()==Some("single"){
        player.offline.entries.iter().filter(|e|player.offline.singles.contains(&e.track.id)).map(|e|e.track.clone()).collect()
    }else{player.offline.tracks()};
    let count = tracks.len() as u64;
    let total = crate::offline::format_bytes(player.offline.total_bytes());
    let summary = format!("{} · {total}", tn(count, "{n} трек|{n} трека|{n} треков"));
    let playable = player.playable() && !tracks.is_empty();
    let play_tracks = tracks.clone();
    let shuffle_tracks = tracks.clone();
    rsx! {
        div { class: "downloads-header",
            div { class: "downloads-summary",
                h1 { {t("Загруженные")} }
                if !tracks.is_empty() {
                    p { class: "subtle", "{summary}" }
                }
            }
            if !tracks.is_empty() {
                div { class: "downloads-actions",
                    button {
                        class: "button primary",
                        disabled: !playable,
                        onclick: move |_| ui.update(|p| p.play_collection(play_tracks.clone(), false)),
                        Glyph { name: "play" }
                        span { {t("Воспроизвести все")} }
                    }
                    button {
                        class: "button",
                        disabled: !playable,
                        onclick: move |_| ui.update(|p| p.play_collection(shuffle_tracks.clone(), true)),
                        Glyph { name: "shuffle" }
                        span { {t("Перемешать")} }
                    }
                    button {
                        class: "button downloads-clear-btn",
                        onclick: move |_| ui.update(Player::clear_offline_cache),
                        {t("Очистить кэш")}
                    }
                }
            }
        }
        if !player.offline_pending.is_empty() {
            button { class:"queue-clear", onclick:move |_|ui.update(Player::cancel_downloads), {t("Остановить загрузки")} }
        }
        if !groups.is_empty() {
            div { class:"tabs", style:"flex-wrap:wrap;",
                button { "aria-pressed":selected.is_none().to_string(), onclick:move |_|group.set(None), {t("Все треки")} }
                button { "aria-pressed":(selected.as_deref()==Some("single")).to_string(), onclick:move |_|group.set(Some("single".into())), {t("Отдельные треки")} }
            }
            for (g,summary) in groups.iter().zip(&summaries) {
                div { key:"{g.key}", class:"stats-card", style:"display:flex;flex-flow:row wrap;gap:8px;align-items:center;margin-top:8px;",
                    button { class:"queue-clear", "aria-pressed":(selected.as_ref()==Some(&g.key)).to_string(),
                        onclick:{let key=g.key.clone();move |_|group.set(Some(key.clone()))}, "{g.name}" }
                    span { class:"subtle",
                        {tf("Скачано {} из {}",&[&summary.complete,&g.tracks.len()])}
                        " · {crate::offline::format_bytes(summary.bytes)} · {g.quality.label()}"
                    }
                    if summary.failed>0 { span { {tf("Ошибок загрузки — {}",&[&summary.failed])} } }
                    if summary.complete<g.tracks.len() {
                        button { class:"queue-clear", onclick:{let key=g.key.clone();move |_|ui.update(|p|p.retry_group(&key))}, {t("Дозагрузить недостающее")} }
                    }
                    if removing().as_ref()==Some(&g.key) {
                        span { {tf("Освободится {}",&[&crate::offline::format_bytes(summary.reclaim)])} }
                        button { class:"button", onclick:{let key=g.key.clone();move |_|{
                            ui.update(|p|p.remove_download_group(&key));group.set(None);removing.set(None);
                        }}, {t("Удалить с устройства")} }
                        button { class:"queue-clear", onclick:move |_|removing.set(None), {t("Отмена")} }
                    } else {
                        button { class:"queue-clear", onclick:{let key=g.key.clone();move |_|removing.set(Some(key.clone()))}, {t("Убрать группу")} }
                    }
                }
            }
        }
        if tracks.is_empty() && groups.is_empty() {
            div { class: "empty", role: "status",
                p { {t("Нет загруженных треков")} }
                p { class: "subtle", {t("Нажмите «Скачать для оффлайна» в меню любого трека, альбома или плейлиста.")} }
            }
        } else {
            Tracks { tracks, playlist: true }
        }
    }
}
