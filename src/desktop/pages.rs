use super::{
    Modal, Ui,
    controls::{
        CollectionMenu, CollectionPlaybackMenu, ContextMenu, Glyph, IconButton, Loading, TrackMenu,
    },
    media::Cover,
    player::{
        CollectionAction, Confirmation, LibraryTab, Player, TrackAction, View,
        supports_collection_play,
    },
    preferences::Preferences,
    time_text,
};
use crate::{
    catalog::{ArtistSection, Collection, Page, public_music_url},
    engine::Connection,
    lyrics::LyricsContent,
    model::{LyricsStyle, Playback, Track},
};
use dioxus::prelude::*;
use std::sync::Arc;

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
        (_, View::Connections) => "Подключения".to_owned(),
        _ => view.title().to_owned(),
    };
    let artist = !split_artist && view == View::Collection && collection.is_some_and(is_artist);
    let title = if view == View::Collection {
        collection.map_or(view.title(), |item| &item.name)
    } else {
        view.title()
    };
    let content_class = if split_artist {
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
            } else if view == View::Queue {
                Queue {}
            } else {
                if let Some(tab) = active_tab {
                    div { class: "library-heading",
                        h1 { "{tab.label()}" }
                        div { class: "tabs", "aria-label": "Разделы медиатеки",
                            for candidate in LibraryTab::ALL {
                                button { key: "{candidate.label()}", "aria-pressed": (tab == candidate).to_string(),
                                    onclick: move |_| ui.update(|p| p.select_library_tab(candidate)), "{candidate.label()}"
                                }
                            }
                        }
                    }
                } else if view != View::Collection {
                    h1 { "{title}" }
                }
                if view == View::Search { Search {} }
                if view == View::Favorites {
                    div { class: "tabs",
                        for (local, label) in [(false, "Apple Music"), (true, "Локально")] {
                            button { "aria-pressed": (player.local_mode == local).to_string(), onclick: move |_| ui.update(|p| { p.local_mode = local; p.refresh(); }), "{label}" }
                        }
                    }
                }
                if split_artist {
                    ArtistBrowser {}
                } else if view == View::Favorites && player.local_mode {
                    if player.settings.local_favorites.is_empty() && player.settings.local_artists.is_empty() {
                        p { class: "empty", "Сохранённые артисты и треки появятся здесь." }
                    }
                    if !player.settings.local_artists.is_empty() {
                        section { class: "shelf", h2 { "Артисты" }
                            div { class: "cards",
                                for item in &player.settings.local_artists {
                                    Card { key: "{item.kind}-{item.store}-{item.id}", item: item.clone() }
                                }
                            }
                        }
                    }
                    if !player.settings.local_favorites.is_empty() {
                        section { class: "shelf", h2 { "Треки" }
                            Tracks { tracks: player.settings.local_favorites.clone() }
                        }
                    }
                } else if let Some(Ok(page)) = page {
                    PageBody { page: VisiblePage(page), view, tab: player.library_tab }
                } else if let Some(Err(error)) = page {
                    div { class: "empty", role: "status",
                        p { "{error.message()}" }
                        button { class: "button", onclick: move |_| ui.update(Player::refresh), "Повторить" }
                    }
                } else if !player.has_catalog() && !matches!(player.connection, Connection::Connecting(_)) {
                    if view == View::Recent && player.settings.queue.recent().next().is_some() {
                        Tracks { tracks: player.settings.queue.recent().cloned().collect::<Vec<_>>() }
                    } else {
                        div { class: "empty",
                            p { "{player.connection_message()}" }
                            if matches!(player.connection, Connection::SignedOut { embedded_auth: true }) {
                                button { class: "button primary", onclick: move |_| ui.update(super::preferences::begin_login), "Войти в Apple Music" }
                            } else {
                                button { class: "button primary", onclick: move |_| ui.update(|p| p.navigate(View::Connections)), "Настройки подключения" }
                            }
                        }
                    }
                } else if view != View::Search || !player.query.trim().is_empty() {
                    if view == View::Collection { h1 { "{title}" } }
                    Loading { label: match player.connection {
                        Connection::Connecting(message) => message,
                        _ => "Загружаем музыку…",
                    } }
                }
            }
    };
    rsx! {
        for (route, body) in [(route, body)] {
            main { key: "{route}", class: content_class, {body} }
        }
    }
}

#[component]
fn ArtistListRow(item: Collection, selected: bool) -> Element {
    let ui = use_context::<Ui>();
    let menu = super::controls::use_menu_scope();
    let open = item.clone();
    rsx! {
        div { class: "artist-list-row", onmousedown: menu.on_context_down(ui), oncontextmenu: menu.on_context(ui),
            "data-selected": selected.to_string(),
            button { title: "{item.name}",
                "aria-current": if selected { "page" } else { "false" },
                onclick: move |_| ui.update(|p| p.open_collection(open.clone())),
                Cover { art: item.art.clone(), pixels: 96 }
                span { "{item.name}" }
            }
            ContextMenu { label: "Действия с артистом", scope: menu,
                CollectionMenu { item: item.clone() }
            }
        }
    }
}

#[component]
fn ArtistBrowser() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let artists = player
        .library_artists
        .iter()
        .flat_map(|page| &page.groups)
        .flat_map(|group| &group.collections);
    let selected = (player.view == View::Collection)
        .then_some(player.collection.as_ref())
        .flatten();
    rsx! {
        div { class: "artist-browser",
            nav { class: "artist-list", "aria-label": "Артисты медиатеки",
                for item in artists {
                    ArtistListRow { key: "{item.id}", item: item.clone(), selected: selected.is_some_and(|current| current.id == item.id) }
                }
            }
            section { class: "artist-preview", "aria-label": "Альбомы артиста",
                if let Some(item) = selected {
                    div { class: "artist-preview-heading",
                        h2 { "{item.name}" }
                        ContextMenu { label: "Действия с артистом",
                            CollectionMenu { item: item.clone() }
                        }
                    }
                    match &player.page {
                        Some(Ok(page)) if !page.empty() => rsx! {
                            div { class: "cards",
                                for album in page.groups.iter().flat_map(|group| &group.collections) {
                                    Card { key: "{album.kind}-{album.id}", item: album.clone() }
                                }
                            }
                        },
                        Some(Ok(_)) => rsx! { p { class: "empty", "У этого артиста пока нет альбомов в медиатеке." } },
                        Some(Err(error)) => rsx! {
                            p { class: "empty", "{error.message()}" }
                            button { class: "button", onclick: move |_| ui.update(Player::refresh), "Повторить" }
                        },
                        None => rsx! { Loading { label: "Загружаем альбомы…" } },
                    }
                } else if player.library_artists.as_ref().is_some_and(|page| page.empty()) {
                    p { class: "empty", "В медиатеке пока нет артистов." }
                } else {
                    p { class: "empty", "Выберите артиста, чтобы открыть его альбомы." }
                }
            }
        }
    }
}

#[component]
fn Search() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    #[cfg(feature = "blitz-ui")]
    {
        let window = super::shell::use_window();
        use_effect(move || window.focus("music-search"));
    }
    rsx! {
        form { class: "search-form",
            onsubmit: move |event| { event.prevent_default(); ui.update(Player::refresh); },
            label { class: "search-field",
                Glyph { name: "search" }
                super::controls::Placeholder { text: "Песни, альбомы, артисты", shown: player.query.is_empty() }
                input {
                    id: "music-search", r#type: "search", autofocus: true, value: "{player.query}",
                    placeholder: "Песни, альбомы, артисты", "aria-label": "Поиск музыки",
                    onkeydown: move |event| {
                        event.stop_propagation();
                        if cfg!(feature = "blitz-ui") && event.key() == Key::Enter {
                            event.prevent_default();
                            ui.update(Player::refresh);
                        }
                    },
                    oninput: move |event| {
                        let query = event.value();
                        ui.update(|p| {
                            p.query = query;
                            p.refresh();
                        });
                    },
                }
            }
            div { class: "tabs",
                for (library, label) in [(false, "Apple Music"), (true, "Медиатека")] {
                    button { r#type: "button", "aria-pressed": (player.search_library == library).to_string(),
                        onclick: move |_| ui.update(|p| {
                            if p.search_library != library { p.search_library = library; p.refresh(); }
                        }), "{label}"
                    }
                }
            }
        }
    }
}

fn is_artist(item: &Collection) -> bool {
    matches!(item.kind.as_str(), "artists" | "library-artists")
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
    let animation = player.settings.motion_artwork;
    let album_artist = data
        .filter(|item| view == View::Collection && item.kind.ends_with("albums"))
        .map(|item| item.artist.as_str());
    let album = album_artist.is_some();
    let picks = if view == View::ForYou {
        page.groups
            .iter()
            .filter(|group| group.title != View::Recent.title())
            .filter_map(|group| group.collections.iter().find(|item| item.art.is_some()))
            .take(4)
            .cloned()
            .collect::<Vec<_>>()
    } else if view == View::Browse {
        page.groups
            .iter()
            .filter(|group| group.title == "Выбор редакции Apple Music")
            .flat_map(|group| &group.collections)
            .filter(|item| item.art.is_some())
            .take(2)
            .cloned()
            .collect()
    } else {
        Vec::new()
    };
    let motion_index = picks.iter().position(|item| {
        item.motion_tall.is_some() || item.motion_square.is_some() || item.motion_wide.is_some()
    });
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
    let library_group = match (view, tab) {
        (View::Library, LibraryTab::Albums) => Some(0),
        (View::Library, LibraryTab::Playlists) => Some(1),
        _ => None,
    };
    let top = ArtistSection::TopSongs.title();
    let latest = "Последний релиз";
    let groups = page.groups.iter().enumerate().filter(|(index, group)| {
        library_group.is_none_or(|selected| *index == selected)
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
                        ArtistHighlights { artist: item.clone(), latest_release, tracks: top_tracks.iter().take(6).cloned().collect::<Vec<_>>() }
                    }
                }
            } else if let Some(item) = data.filter(|item| item.kind == "artist-of-song") {
                h1 { "Исполнители песни" }
                p { class: "subtle", "{item.name}" }
                if page.empty() { p { class: "empty", "В каталоге Apple Music не удалось найти исполнителя этой песни." } }
            } else if let Some(item) = data.filter(|item| item.kind == "music-videos").cloned() {
                super::video::MusicVideo { item }
            } else if let Some(item) = data.cloned() {
                CollectionHeader { item, tracks: collection_tracks.cloned().collect::<Vec<_>>() }
            }
        }
        if !picks.is_empty() {
            section { class: "shelf",
                h2 { if view == View::ForYou { "Для вас" } else { "Выбор редакции" } }
                div { class: if view == View::ForYou { "featured-grid" } else { "discover-grid" },
                    for (index, item) in picks.iter().cloned().enumerate() {
                        Card { key: "{index}-{item.id}", item, featured: true, animated: animation && Some(index) == motion_index }
                    }
                }
            }
        }
        if content_empty {
            p { class: "empty", if view == View::Search { "Ничего не найдено." } else { "В этом разделе пока нет музыки." } }
        }
        for (index, group) in groups {
            if !(group.collections.is_empty() && group.tracks.is_empty()) {
                {
                    let recent_home = view == View::ForYou && group.title == View::Recent.title();
                    let collections = group.collections.iter().filter(|item| {
                        view != View::Browse || !picks.iter().any(|pick| pick.id == item.id && pick.kind == item.kind)
                    }).collect::<Vec<_>>();
                    let artist_section = artist.and_then(|_| [
                        ArtistSection::TopSongs, ArtistSection::Albums, ArtistSection::Singles,
                        ArtistSection::MusicVideos, ArtistSection::AppearsOn, ArtistSection::SimilarArtists,
                    ].into_iter().find(|section| section.title() == group.title));
                    let search_artists = view == View::Search && !collections.is_empty()
                        && collections.iter().all(|item| is_artist(item));
                    let one_row = recent_home || search_artists || matches!(artist_section, Some(
                        ArtistSection::Singles | ArtistSection::MusicVideos | ArtistSection::SimilarArtists
                    ));
                    let videos = collections.iter().all(|item| item.kind == "music-videos");
                    let artist_link = artist.cloned();
                    let more_by_artist = album && group.title.starts_with("Ещё от ");
                    let album_shelf = album && (more_by_artist || group.title == "Вам может понравиться");
                    rsx! {
                        if album_shelf && !collections.is_empty() {
                            AlbumShelf { key: "{index}", title: group.title.clone(), items: group.collections.clone(),
                                artist: if more_by_artist { data.and_then(|album| {
                                    let credit = album.artist_credits.first()?;
                                    Some(credited_artist(album, &credit.id, &credit.name))
                                }) } else { None },
                            }
                        } else if !collections.is_empty() || !group.tracks.is_empty() {
                          section { key: "{index}", class: "shelf",
                            if recent_home {
                                h2 { button { class: "section-link", onclick: move |_| ui.update(|p| p.navigate(View::Recent)), "{group.title}", Glyph { name: "forward" } } }
                            } else if let (Some(item), Some(section)) = (artist_link, artist_section) {
                                h2 { button { class: "section-link", onclick: move |_| ui.update(|p| p.open_section(item.clone(), section)), "{group.title}", Glyph { name: "forward" } } }
                            } else if view != View::Library && !matches!(view, View::Recent | View::ArtistSection(_)) && (view != View::Collection || artist.is_some() || group.tracks.is_empty()) {
                                h2 { "{group.title}" }
                            }
                            if !collections.is_empty() {
                                if one_row {
                                    CardStrip { label: group.title.clone(), videos,
                                        for item in collections.into_iter().take(if recent_home { 20 } else { usize::MAX }) {
                                            Card { key: "{item.kind}-{item.id}", item: item.clone() }
                                        }
                                    }
                                } else {
                                    div { class: "cards", class: if videos { "video-cards" },
                                        for item in collections {
                                            Card {
                                                key: "{item.kind}-{item.id}", item: item.clone(),
                                                animated: animation && view == View::ForYou && motion_index
                                                    .and_then(|index| picks.get(index))
                                                    .is_none_or(|pick| pick.kind != item.kind || pick.id != item.id),
                                            }
                                        }
                                    }
                                }
                            }
                            if !group.tracks.is_empty() {
                                if recent_home {
                                    RecentStrip { tracks: group.tracks.iter().take(20).cloned().collect::<Vec<_>>() }
                                } else {
                                    Tracks { tracks: group.tracks.clone(), table: view == View::Library && tab == LibraryTab::Songs,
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
        if view == View::ForYou && !recent_empty && !page.groups.iter().any(|group| group.title == View::Recent.title()) {
            section { class: "shelf",
                h2 { button { class: "section-link", onclick: move |_| ui.update(|p| p.navigate(View::Recent)), "Недавно слушали", Glyph { name: "forward" } } }
                RecentStrip { tracks: recent.clone() }
            }
        }
        if view == View::Recent && page.empty() && !recent_empty {
            Tracks { tracks: recent }
        }
        if view == View::Collection
            && let Some(item) = data.filter(|item| item.kind.contains("albums"))
        {
            footer { class: "album-footer",
                p { "{item.release_date}" }
                p { "{track_count} треков" }
                p { "{item.copyright}" }
            }
        }
    }
}

#[component]
fn Card(
    item: Collection,
    #[props(default)] featured: bool,
    #[props(default)] animated: bool,
    #[props(default)] release_year: bool,
) -> Element {
    let ui = use_context::<Ui>();
    let menu = super::controls::use_menu_scope();
    let artist = is_artist(&item);
    let video = item.kind == "music-videos";
    let view = ui.player.peek().view;
    let art = item.art.clone();
    let motion = animated
        .then(|| {
            let wide = view == View::Browse;
            if wide {
                item.motion_wide
                    .clone()
                    .or_else(|| item.motion_square.clone())
            } else if featured {
                item.motion_tall
                    .clone()
                    .or_else(|| item.motion_square.clone())
            } else {
                item.motion_square
                    .clone()
                    .or_else(|| item.motion_tall.clone())
            }
        })
        .flatten();
    let title = item.name.clone();
    let subtitle = if release_year && !item.year.is_empty() {
        item.year.clone()
    } else if video && !item.year.is_empty() {
        if item.artist.is_empty() {
            item.year.clone()
        } else {
            format!("{} · {}", item.artist, item.year)
        }
    } else {
        item.artist.clone()
    };
    let editorial = if featured && matches!(view, View::ForYou | View::Browse) {
        item.editorial_summary.as_deref()
    } else {
        None
    };
    let can_play = supports_collection_play(&item) && ui.player.peek().playable();
    let open = item.clone();
    let play = item.clone();
    rsx! {
        article { class: "card-tile", class: if featured { "featured" }, class: if artist { "artist-card" }, class: if video { "video-card" }, onmousedown: menu.on_context_down(ui), oncontextmenu: menu.on_context(ui),
            button { class: "music-card",
                onclick: move |_| ui.update(|p| p.open_collection(open.clone())),
                Cover { art, motion, mosaic: item.mosaic.clone(), pixels: if featured { 720 } else { 400 }, eager: featured }
                span { class: "card-copy",
                    if cfg!(feature = "blitz-ui") && featured && view == View::ForYou {
                        PosterTitle { title }
                    } else {
                        strong { title: "{title}", "{title}" }
                    }
                    if let Some(editorial) = editorial {
                        span { class: "card-editorial", title: "{editorial}", "{editorial}" }
                    } else if !subtitle.is_empty() {
                        span { title: "{subtitle}", "{subtitle}" }
                    }
                }
            }
            if can_play {
                IconButton { class: "card-play", icon: "play", label: "Воспроизвести подборку",
                    action: move |_| ui.update(|p| p.collection_action(play.clone(), CollectionAction::Play))
                }
            }
            ContextMenu { scope: menu, label: "Действия с карточкой", class: "card-menu",
                CollectionMenu { item }
            }
        }
    }
}

#[component]
fn PosterTitle(title: String) -> Element {
    #[cfg(feature = "blitz-ui")]
    {
        use super::shell::{self, WindowEvent};

        let ui = use_context::<Ui>();
        let window = shell::use_window();
        let id = format!("juniper-poster-title-{}", dioxus::core::current_scope_id().0);
        let mut width = use_signal(|| None::<f32>);
        let measure = use_callback({
            let id = id.clone();
            move |()| {
                let id = id.clone();
                let window = window.clone();
                spawn(async move {
                    if let Some(rect) = window.measure(id).await {
                        let new_width = Some(rect.width as f32);
                        if *width.peek() != new_width {
                            width.set(new_width);
                        }
                    }
                });
            }
        });
        use_effect(move || {
            let _ = ui.rail.read();
            let _ = ui.structure.read();
            measure.call(());
        });
        shell::use_window_events(move |event| {
            if event == WindowEvent::Resized {
                measure.call(());
            }
        });
        let full_title = title.clone();
        let label = use_memo(use_reactive!(|(title,)| {
            width().map_or_else(|| title.clone(), |width| fit_poster_title(&title, width))
        }));
        rsx! { strong { id, title: "{full_title}", "{label}" } }
    }
    #[cfg(not(feature = "blitz-ui"))]
    rsx! { strong { title: "{title}", "{title}" } }
}

#[cfg(feature = "blitz-ui")]
fn fit_poster_title(title: &str, width: f32) -> String {
    use parley::{FontContext, LayoutContext, StyleProperty};
    use std::cell::RefCell;
    use unicode_segmentation::UnicodeSegmentation;

    thread_local! {
        static TEXT: RefCell<(FontContext, LayoutContext<()>)> = RefCell::new({
            let mut fonts = FontContext::new();
            fonts.collection.register_fonts(parley::fontique::Blob::new(Arc::new(
                include_bytes!("../../assets/Inter.ttf").as_slice(),
            )), None);
            (fonts, LayoutContext::new())
        });
    }

    TEXT.with_borrow_mut(|(fonts, context)| {
        let mut fits = |text: &str| {
            let mut builder = context.ranged_builder(fonts, text, 1.0, true);
            builder.push_default(StyleProperty::FontStack("Inter, Segoe UI, sans-serif".into()));
            builder.push_default(StyleProperty::FontSize(13.0));
            builder.push_default(StyleProperty::FontWeight(parley::FontWeight::new(700.0)));
            builder.build(text).calculate_content_widths().max <= width.floor()
        };
        if fits(title) {
            return title.to_owned();
        }
        let boundaries: Vec<_> = title.grapheme_indices(true).map(|(index, _)| index).collect();
        let count = boundaries.partition_point(|&end| fits(&format!("{}…", title[..end].trim_end())));
        let end = count.checked_sub(1).map_or(0, |index| boundaries[index]);
        format!("{}…", title[..end].trim_end())
    })
}

#[cfg(all(test, feature = "blitz-ui"))]
#[test]
fn poster_titles_preserve_fitting_text_and_whole_graphemes() {
    use unicode_segmentation::UnicodeSegmentation;

    let title = "Су́пердлинное название плейлиста";
    assert_eq!(fit_poster_title(title, 400.0), title);
    let short = fit_poster_title(title, 44.0);
    let prefix = short.strip_suffix('…').unwrap();
    assert!(!prefix.is_empty());
    assert!(title.grapheme_indices(true).any(|(index, _)| index == prefix.len()));
    assert!(title.starts_with(prefix));
}

#[component]
fn AlbumShelf(title: String, items: Vec<Collection>, artist: Option<Collection>) -> Element {
    let ui = use_context::<Ui>();
    let mut expanded = use_signal(|| false);
    let show_year = artist.is_some();
    let expanded_now = expanded();
    let indicator = if expanded_now { "down" } else { "forward" };
    rsx! {
        section { class: "shelf album-shelf",
            h2 { button { class: "section-link",
                "aria-expanded": (!show_year).then(|| expanded_now.to_string()),
                onclick: move |_| {
                    if let Some(artist) = &artist { ui.update(|p| p.open_collection(artist.clone())); }
                    else { expanded.toggle(); }
                },
                "{title}" Glyph { name: indicator }
            } }
            if expanded_now {
                div { class: "cards",
                    for item in items { Card { key: "{item.id}", item } }
                }
            } else {
                CardStrip { label: title,
                    for item in items { Card { key: "{item.id}", item, release_year: show_year } }
                }
            }
        }
    }
}

#[component]
fn CardStrip(label: String, #[props(default)] videos: bool, children: Element) -> Element {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT_STRIP: AtomicU64 = AtomicU64::new(0);
    let id = use_hook(|| format!("card-strip-{}", NEXT_STRIP.fetch_add(1, Ordering::Relaxed)));
    rsx! {
        div { class: "card-strip", "data-kind": if videos { "video" } else { "music" },
            div { id: "{id}", class: "cards one-row", class: if videos { "video-cards" },
                tabindex: "0", role: "region", "aria-label": "{label}",
                {children}
            }
            StripStep { target: id.clone(), previous: true }
            StripStep { target: id.clone(), previous: false }
        }
    }
}

#[component]
fn StripStep(target: String, previous: bool) -> Element {
    let (direction, class, label, icon) = if previous {
        (-1, "strip-back", "Прокрутить влево", "back")
    } else {
        (1, "strip-forward", "Прокрутить вправо", "forward")
    };
    #[cfg(feature = "blitz-ui")]
    let window = super::shell::use_window();
    rsx! {
        button { class: "strip-step {class}", "data-strip-step": "{direction}",
            "aria-label": label, title: label, hidden: !cfg!(feature = "blitz-ui"),
            onclick: move |_| {
                #[cfg(feature = "blitz-ui")]
                {
                    let window = window.clone();
                    let target = target.clone();
                    spawn(async move {
                        if let Some(rect) = window.measure(target.clone()).await {
                            window.scroll_by(&target, f64::from(direction) * (rect.width * 0.83).max(120.0), 0.0);
                        }
                    });
                }
                #[cfg(not(feature = "blitz-ui"))]
                let _ = &target;
            },
            Glyph { name: icon }
        }
    }
}

#[component]
fn RecentStrip(tracks: Vec<Track>) -> Element {
    let ui = use_context::<Ui>();
    let player = ui.player.peek();
    rsx! {
        CardStrip { label: "Недавно слушали".to_owned(),
            for (index, track) in tracks.iter().take(20).enumerate() {
                {
                    let action_track = track.clone();
                    rsx! {
                        button { key: "{index}-{track.id}", class: "music-card", disabled: !track.playable() || !player.playable(),
                            onclick: move |_| ui.transport(|p| p.play(action_track.clone())),
                            Cover { art: track.art.clone(), pixels: 400 }
                            span { class: "card-copy", strong { "{track.title}" } span { "{track.artist}" } }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn ArtistHero(item: Collection, tracks: Vec<Track>) -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.playback.read();
    let player = ui.player.peek();
    let current = player
        .settings
        .queue
        .current
        .as_ref()
        .is_some_and(|song| tracks.iter().any(|track| track.same_song(song)));
    let resume = current
        && matches!(
            player.state.status,
            Playback::Playing | Playback::Paused | Playback::Buffering
        );
    let running = current && player.playback_running();
    let playable = player.playable() && !tracks.is_empty();
    let (play_icon, play_label) = if running {
        ("pause", "Пауза")
    } else {
        ("play", "Воспроизвести песни артиста")
    };
    let saved = player.artist_is_saved(&item);
    let save_label = if saved {
        "Убрать из локального избранного"
    } else {
        "Сохранить артиста в Juniper"
    };
    let favorite_icon = if saved { "star-filled" } else { "star" };
    let art_class = if item.wide_art {
        "artist-portrait wide"
    } else {
        "artist-portrait"
    };
    let motion = player
        .settings
        .motion_artwork
        .then(|| {
            item.motion_wide
                .clone()
                .or_else(|| item.motion_square.clone())
                .or_else(|| item.motion_tall.clone())
        })
        .flatten();
    let share = item.url.as_deref().and_then(public_music_url);
    let menu_link = share.clone();
    let quick_save = item.clone();
    let menu_save = item.clone();
    let search = item.name.clone();
    let info = has_info(&item);
    rsx! {
        header { class: "artist-hero",
            Cover { art: item.portrait_art.clone().or_else(|| item.art.clone()), motion, pixels: 1200, class: art_class, eager: true }
            div { class: "artist-side-actions",
                if let Some(url) = share {
                    IconButton { icon: "share", label: "Скопировать ссылку на артиста",
                        action: move |_| copy_music_link(ui, url.clone())
                    }
                }
                ContextMenu { label: "Действия с артистом", class: "artist-menu",
                    if playable {
                        CollectionPlaybackMenu { item: item.clone() }
                        hr {}
                    }
                    button { onclick: move |_| ui.update(|p| p.toggle_saved_artist(menu_save.clone())), "{save_label}" }
                    if info { button { onclick: move |_| ui.update(|p| p.artist_info = true), "Об артисте" } }
                    if player.has_catalog() {
                        hr {}
                        button { onclick: move |_| ui.update(|p| p.search_for(search.clone())), "Найти в Apple Music" }
                    }
                    if let Some(url) = menu_link {
                        super::controls::Submenu { label: "Поделиться",
                            button { onclick: move |_| copy_music_link(ui, url.clone()), "Скопировать ссылку" }
                        }
                    }
                }
            }
            div { class: "artist-hero-center",
                h1 { "{item.name}" }
                ArtistListeners {}
                div { class: "artist-hero-controls",
                    IconButton { icon: "info", label: "Об артисте", disabled: !info, action: move |_| ui.update(|p| p.artist_info = true) }
                    IconButton { icon: play_icon, label: play_label, class: "artist-play", disabled: !playable,
                        action: move |_| ui.update(|p| {
                            if resume { p.toggle(); }
                            else { p.play_collection(tracks.clone(), false); }
                        })
                    }
                    IconButton { icon: favorite_icon, label: save_label, active: saved,
                        action: move |_| ui.update(|p| p.toggle_saved_artist(quick_save.clone()))
                    }
                }
            }
        }
    }
}

#[component]
fn ArtistListeners() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let Some(info) = player.yandex_info.as_ref() else {
        return rsx! {};
    };
    let Some(count) = info.monthly_listeners else {
        return rsx! {};
    };
    let count = count.to_string();
    let mut formatted = String::new();
    for (index, digit) in count.bytes().enumerate() {
        if index > 0 && (count.len() - index) % 3 == 0 {
            formatted.push('\u{202f}');
        }
        formatted.push(char::from(digit));
    }
    rsx! {
        span { class: "artist-monthly-listeners",
            "{formatted} слушателей в месяц"
        }
    }
}

fn upcoming_release(release: &crate::yandex::Upcoming) -> Element {
    let date = localized_release_date(&release.date);
    rsx! {
        div { class: "artist-release-layout",
            if let Some(cover) = release.cover.as_deref() {
                span { class: "cover",
                    img { key: "{cover}", src: super::media::source("art", cover, 400), alt: "", loading: "lazy", referrerpolicy: "no-referrer" }
                }
            }
            div { class: "artist-release-copy",
                strong { "{release.title}" }
                if let Some(date) = date { time { datetime: "{release.date}", "Выйдет {date}" } }
            }
        }
    }
}

fn copy_music_link(ui: Ui, url: String) {
    spawn(async move {
        let copied = tokio::task::spawn_blocking(move || {
            arboard::Clipboard::new().and_then(|mut clipboard| clipboard.set_text(url))
        })
        .await
        .is_ok_and(|result| result.is_ok());
        ui.update(|p| {
            p.notice(if copied {
                "Ссылка скопирована."
            } else {
                "Не удалось скопировать ссылку."
            })
        });
    });
}

#[component]
fn ArtistHighlights(
    artist: Collection,
    latest_release: Option<Collection>,
    tracks: Vec<Track>,
) -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let upcoming = player
        .yandex_info
        .as_ref()
        .and_then(|info| info.upcoming.as_ref());
    let tracks_empty = tracks.is_empty();
    let release_date = latest_release
        .as_ref()
        .and_then(|item| localized_release_date(&item.release_date));
    let release_tracks = latest_release
        .as_ref()
        .and_then(|item| item.track_count)
        .map(track_count_text);
    let columns = if tracks.len() > 3 {
        "artist-top-grid two-columns"
    } else {
        "artist-top-grid"
    };
    rsx! {
        div { class: "artist-highlights",
            section { class: "artist-release",
                h2 { if upcoming.is_some() { "Предстоящий релиз" } else { "Последний релиз" } }
                if let Some(release) = upcoming {
                    {upcoming_release(release)}
                } else if let Some(item) = latest_release {
                    button { class: "artist-release-layout artist-release-link", title: "{item.name}", onclick: {
                        let item = item.clone();
                        move |_| ui.update(|p| p.open_collection(item.clone()))
                    },
                        Cover { art: item.art.clone(), pixels: 400 }
                        span { class: "artist-release-copy",
                            if let Some(date) = release_date.as_deref() {
                                time { datetime: "{item.release_date}", "{date}" }
                            }
                            strong { "{item.name}" }
                            if let Some(count) = release_tracks.as_deref() {
                                span { class: "subtle", "{count}" }
                            } else if !item.artist.is_empty() {
                                span { class: "subtle", "{item.artist}" }
                            }
                        }
                    }
                } else {
                    p { class: "empty", "Нет данных о последнем релизе." }
                }
            }
            section { class: "artist-top",
                h2 {
                    if tracks_empty { "Популярные песни" }
                    else {
                        button { class: "section-link",
                            onclick: move |_| ui.update(|p| p.open_section(artist.clone(), ArtistSection::TopSongs)),
                            "Популярные песни" Glyph { name: "forward" }
                        }
                    }
                }
                if tracks_empty {
                    p { class: "empty", "Нет данных о популярных песнях." }
                } else {
                    div { class: columns,
                        for (index, track) in tracks.into_iter().enumerate() {
                            ArtistTopTrack { key: "{index}-{track.id}", track }
                        }
                    }
                }
            }
        }
    }
}

pub(super) fn localized_release_date(raw: &str) -> Option<String> {
    let mut parts = raw.split('-');
    let year = parts.next()?.parse::<i32>().ok()?;
    if !(1..=9999).contains(&year) {
        return None;
    }
    let Some(month) = parts.next() else {
        return Some(year.to_string());
    };
    let month = time::Month::try_from(month.parse::<u8>().ok()?).ok()?;
    const MONTHS: [&str; 12] = [
        "январь",
        "февраль",
        "март",
        "апрель",
        "май",
        "июнь",
        "июль",
        "август",
        "сентябрь",
        "октябрь",
        "ноябрь",
        "декабрь",
    ];
    const MONTHS_WITH_DAY: [&str; 12] = [
        "января",
        "февраля",
        "марта",
        "апреля",
        "мая",
        "июня",
        "июля",
        "августа",
        "сентября",
        "октября",
        "ноября",
        "декабря",
    ];
    let index = usize::from(u8::from(month)) - 1;
    let Some(day) = parts.next() else {
        return Some(format!("{} {year}", MONTHS[index]));
    };
    if parts.next().is_some() {
        return None;
    }
    let date = time::Date::from_calendar_date(year, month, day.parse().ok()?).ok()?;
    Some(format!("{} {} {year}", date.day(), MONTHS_WITH_DAY[index]))
}

fn track_count_text(count: u32) -> String {
    let label = match (count % 100, count % 10) {
        (11..=14, _) => "треков",
        (_, 1) => "трек",
        (_, 2..=4) => "трека",
        _ => "треков",
    };
    format!("{count} {label}")
}

#[component]
fn ArtistTopTrack(track: Track) -> Element {
    let ui = use_context::<Ui>();
    let menu = super::controls::use_menu_scope();
    let _ = ui.playback.read();
    let player = ui.player.peek();
    let enabled = track.playable() && player.playable();
    let active = player
        .settings
        .queue
        .current
        .as_ref()
        .is_some_and(|song| song.same_song(&track));
    let (icon, label) = if active && player.playback_running() {
        ("pause", "Пауза")
    } else {
        ("play", "Воспроизвести")
    };
    let subtitle = [track.album.as_str(), track.year.as_str()]
        .into_iter()
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    let subtitle = if subtitle.is_empty() {
        track.artist.clone()
    } else {
        subtitle
    };
    let play = track.clone();
    rsx! {
        div { class: "artist-track", onmousedown: menu.on_context_down(ui), oncontextmenu: menu.on_context(ui), "data-active": active.to_string(),
            button { class: "artist-track-play", disabled: !enabled, "aria-label": "{label} — {track.title}",
                onclick: move |_| ui.transport(|p| {
                    if active && matches!(p.state.status, Playback::Playing | Playback::Paused | Playback::Buffering) {
                        p.toggle();
                    } else {
                        p.play(play.clone());
                    }
                }),
                span { class: "artist-track-art",
                    Cover { art: track.art.clone(), pixels: 96 }
                    span { class: "artist-track-icon", Glyph { name: icon } }
                }
                span { class: "artist-track-copy",
                    strong { title: "{track.title}", "{track.title}" }
                    span { title: "{subtitle}", "{subtitle}" }
                }
            }
            ContextMenu { scope: menu, label: "Действия с треком",
                TrackMenu { track: track.clone() }
            }
        }
    }
}

#[component]
fn CollectionHeader(item: Collection, tracks: Vec<Track>) -> Element {
    let ui = use_context::<Ui>();
    let player = ui.player.peek();
    let playable = player.playable() && !tracks.is_empty();
    let shuffle_tracks = tracks.clone();
    let shuffle = Callback::new(move |_event: MouseEvent| {
        ui.update(|p| p.play_collection(shuffle_tracks.clone(), true));
    });
    let description = [item.genre.as_str(), item.year.as_str()]
        .into_iter()
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    let motion = player
        .settings
        .motion_artwork
        .then(|| item.motion_square.clone())
        .flatten();
    let album = item.kind.ends_with("albums");
    let share = item.url.as_deref().and_then(public_music_url);
    rsx! {
        header { class: "collection-hero album-hero",
            Cover { art: item.art.clone(), mosaic: item.mosaic.clone(), motion, pixels: 720, class: "album-art", eager: true }
            div { class: "collection-copy",
                h1 { class: "collection-name",
                    span { "{item.name}" }
                    if item.explicit { ExplicitBadge {} }
                }
                AlbumCredits { item: item.clone() }
                if !description.is_empty() { p { class: "subtle", "{description}" } }
                div { class: "action-row", class: if album { "album-actions" },
                    if album {
                        IconButton { class: "album-shuffle", icon: "shuffle", label: "Перемешать альбом", disabled: !playable,
                            action: shuffle,
                        }
                    }
                    button { class: "button collection-play", disabled: !playable,
                        onclick: move |_| ui.update(|p| p.play_collection(tracks.clone(), false)),
                        Glyph { name: "play" } "Воспроизвести"
                    }
                    if !album {
                        button { class: "button", disabled: !playable,
                            onclick: move |event| shuffle.call(event),
                            Glyph { name: "shuffle" } "Случайно"
                        }
                    }
                    div { class: "collection-links",
                        if let Some(url) = share {
                            IconButton { icon: "share", label: "Поделиться: скопировать ссылку",
                                action: move |_| copy_music_link(ui, url.clone()) }
                        }
                        ContextMenu { label: "Действия с подборкой",
                            CollectionMenu { item: item.clone() }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn AlbumCredits(item: Collection) -> Element {
    let ui = use_context::<Ui>();
    let menu = super::controls::use_menu_scope();
    let mut credits = item.artist_credits.clone();
    if credits.is_empty()
        && let Some(id) = &item.artist_id
    {
        credits.push(crate::catalog::ArtistCredit {
            id: id.clone(),
            name: item.artist.clone(),
        });
    }
    rsx! {
        if credits.is_empty() {
            if !item.artist.is_empty() { p { class: "subtle", "{item.artist}" } }
        } else {
            div { class: "album-credits", onmousedown: menu.on_context_down(ui), oncontextmenu: menu.on_context(ui),
                for (index, credit) in credits.iter().enumerate() {
                    span { key: "{credit.id}", class: "credit",
                        if index > 0 { span { " & " } }
                        button { class: "collection-artist",
                            onclick: {
                                let artist = credited_artist(&item, &credit.id, &credit.name);
                                move |_| ui.update(|p| p.open_collection(artist.clone()))
                            }, "{credit.name}"
                        }
                    }
                }
                if credits.len() > 1 {
                    ContextMenu { scope: menu, label: "Выбрать артиста", class: "credit-menu",
                        for credit in &credits {
                            button { key: "{credit.id}",
                                onclick: {
                                    let artist = credited_artist(&item, &credit.id, &credit.name);
                                    move |_| ui.update(|p| p.open_collection(artist.clone()))
                                }, "{credit.name}"
                            }
                        }
                    }
                }
            }
        }
    }
}

fn credited_artist(album: &Collection, id: &str, name: &str) -> Collection {
    Collection {
        id: id.to_owned(),
        kind: "artists".to_owned(),
        name: name.to_owned(),
        art: None,
        portrait_art: None,
        mosaic: Vec::new(),
        motion_square: None,
        motion_tall: None,
        motion_wide: None,
        artist_credits: Vec::new(),
        ..album.clone()
    }
}

fn has_info(item: &Collection) -> bool {
    item.biography.is_some()
        || item.origin.is_some()
        || item.born_or_formed.is_some()
        || !item.genre.is_empty()
}

#[component]
pub(super) fn ArtistInfo() -> Element {
    let ui = use_context::<Ui>();
    let player = ui.player.peek();
    let Some(item) = player
        .page
        .as_ref()
        .and_then(|page| page.as_ref().ok())
        .and_then(|page| page.collection.as_ref())
    else {
        return rsx! {};
    };
    rsx! {
        Modal { title: item.name.clone(), dismiss: move |_| ui.update(|p| p.artist_info = false),
            dl { class: "artist-facts",
                if let Some(origin) = &item.origin { div { dt { "Родом из" } dd { "{origin}" } } }
                if let Some(born) = &item.born_or_formed { div { dt { "Рождение или основание" } dd { "{born}" } } }
                if !item.genre.is_empty() { div { dt { "Жанр" } dd { "{item.genre}" } } }
            }
            if let Some(bio) = &item.biography { p { class: "biography", "{bio}" } }
        }
    }
}

#[component]
fn Tracks(
    tracks: Vec<Track>,
    #[props(default)] queue: bool,
    #[props(default)] table: bool,
    #[props(default)] album_artist: Option<String>,
) -> Element {
    let album = album_artist.is_some();
    let mut limit = use_signal(|| 90);
    let mut sort = use_signal(|| None::<(usize, bool)>);
    let ui = use_context::<Ui>();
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
        "Название",
        "Время",
        "Артист",
        "Альбом",
        "Дата добавления",
        "Жанр",
        "Прослушивания",
    ];
    let dates_available = tracks.iter().any(|track| track.date_added.is_some());
    let total = tracks.len();
    let count = limit().min(total);
    let mut order = tracks.iter().enumerate().collect::<Vec<_>>();
    if table && let Some((column, reversed)) = sorting {
        order.sort_by(|(_, left), (_, right)| {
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
    let library_order = table.then(|| {
        Arc::new(
            order
                .iter()
                .map(|(_, track)| (*track).clone())
                .collect::<Vec<_>>(),
        )
    });
    rsx! {
        div { class: "track-list", class: if table { "song-table" }, class: if album { "album-tracks" },
            if table {
                div { class: "track-columns track-grid",
                    span { class: "track-index", "#" }
                    for (column, label) in columns.into_iter().enumerate() {
                        button {
                            key: "{label}", class: "column-{column}",
                            title: match column {
                                4 if !dates_available => "Apple Music не предоставил даты добавления",
                                6 => "Прослушивания Apple Music, если доступны, или прослушивания в Juniper",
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
                                span { key: "{index}", "aria-label": if reversed { "По убыванию" } else { "По возрастанию" }, if reversed { " ↓" } else { " ↑" } }
                            }
                        }
                    }
                }
            }
            for (position, (index, track)) in order.into_iter().take(count).enumerate() {
                TrackRow { key: "{index}-{track.id}", index, position, track: track.clone(), queue, table, album,
                    show_credit: album_artist.as_ref().is_some_and(|artist| {
                        !track.artist.trim().is_empty() && track.artist.trim() != artist.trim()
                    }),
                    library_order: library_order.clone(),
                }
            }
        }
        if count < total {
            button { class: "button more-tracks", onclick: move |_| *limit.write() += 90, "Показать ещё" }
        }
    }
}

fn compare_added(left: Option<i64>, right: Option<i64>, descending: bool) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (left, right) {
        (Some(left), Some(right)) if descending => right.cmp(&left),
        (Some(left), Some(right)) => left.cmp(&right),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

fn date_added(timestamp: i64) -> Option<String> {
    let date = time::OffsetDateTime::from_unix_timestamp(timestamp).ok()?;
    Some(format!(
        "{:02}.{:02}.{}",
        date.day(),
        u8::from(date.month()),
        date.year()
    ))
}

#[component]
fn TrackRow(
    index: usize,
    position: usize,
    track: Track,
    queue: bool,
    table: bool,
    album: bool,
    show_credit: bool,
    library_order: Option<Arc<Vec<Track>>>,
) -> Element {
    let ui = use_context::<Ui>();
    let menu = super::controls::use_menu_scope();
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
    let apple_favorite = (album || table) && player.remote_favorite(&track);
    let local_favorite = (album || table)
        && player
            .settings
            .local_favorites
            .iter()
            .any(|song| song.same_song(&track));
    let date = track.date_added.and_then(date_added);
    let plays = track
        .play_count
        .or(local_plays)
        .map_or_else(|| "—".to_owned(), |value| value.to_string());
    let source = if track.play_count.is_some() {
        "Apple Music"
    } else {
        "Прослушивания в Juniper"
    };
    let menu_order = library_order.clone();
    rsx! {
        div { class: "track-row track-grid", "data-active": active.to_string(), onmousedown: menu.on_context_down(ui), oncontextmenu: menu.on_context(ui),
            span { class: "track-index", "{position + 1}" }
            button { class: "track-name", disabled: !enabled, onclick: move |_| ui.transport(|p| {
                if queue { p.track_action(&play, TrackAction::Jump(index)); }
                else if let Some(order) = &library_order { p.play_library_from(order, position); }
                else { p.track_action(&play, TrackAction::Play); }
            }),
                if !table && !album { Cover { art: track.art.clone(), pixels: 96 } }
                span { class: "track-copy",
                    span { class: "track-title-line",
                        span { class: "track-title", title: "{track.title}", "{track.title}" }
                        if track.explicit { ExplicitBadge {} }
                    }
                    if !album || show_credit {
                        span { class: "track-caption", title: "{track.artist}", "{track.artist}" }
                    }
                }
                if table && (apple_favorite || local_favorite) {
                    FavoriteMarks { apple: apple_favorite, local: local_favorite }
                }
            }
            time { class: "track-duration", "{time_text(track.duration)}" }
            if album {
                FavoriteMarks { apple: apple_favorite, local: local_favorite }
            } else {
                button { class: "track-artist", title: "{track.artist}", disabled: !artist_enabled,
                    onclick: move |_| ui.update(|p| p.open_artist_for(&artist)), "{track.artist}"
                }
                button { class: "track-album", title: "{track.album}", disabled: !player.has_catalog() || !track.playable() || track.album.is_empty(),
                    onclick: move |_| ui.update(|p| p.track_action(&open_album, TrackAction::Album)), "{track.album}"
                }
                if table {
                    span { class: "track-added", title: date.as_deref().unwrap_or("Apple Music не предоставил дату добавления"), {date.as_deref().unwrap_or("—")} }
                    span { class: "track-genre", title: "{track.genre}", "{track.genre}" }
                    span { class: "track-plays", title: "{source}", "{plays}" }
                }
            }
            ContextMenu { scope: menu, label: "Действия с треком", class: "track-menu",
                TrackMenu { track: track.clone(), queue_index: queue.then_some(index),
                    library: menu_order.map(|order| (order, position)),
                }
            }
        }
    }
}

#[component]
fn ExplicitBadge() -> Element {
    rsx! { span { class: "explicit-badge", title: "Ненормативный контент", "aria-label": "Ненормативный контент", "E" } }
}

#[component]
fn FavoriteMarks(apple: bool, local: bool) -> Element {
    rsx! {
        span { class: "track-badges",
            if apple { span { title: "Избранное Apple Music", "aria-label": "Избранное Apple Music", Glyph { name: "star-filled" } } }
            if local { span { title: "Избранное Juniper", "aria-label": "Избранное Juniper", Glyph { name: "star" } } }
        }
    }
}

#[component]
fn Queue(#[props(default)] panel: bool) -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let _ = ui.queue.read();
    let player = ui.player.peek();
    let history = player.show_history;
    let tracks = if history {
        player.settings.queue.recent().cloned().collect()
    } else {
        player.settings.queue.upcoming.clone()
    };
    let remaining = tracks
        .iter()
        .fold(0_u64, |total, track| total.saturating_add(track.duration));
    rsx! {
        div { class: "queue-header",
            if !panel { h1 { "Очередь" } }
            div { class: "tabs queue-tabs", "aria-label": "Прослушивание",
                for (value, label) in [(false, "Далее"), (true, "История")] {
                    button { "aria-pressed": (history == value).to_string(), onclick: move |_| ui.update(|p| p.show_history = value), "{label}" }
                }
            }
            if panel {
                IconButton { icon: "close", label: "Закрыть очередь", action: move |_| ui.update(Player::toggle_queue_panel) }
            }
        }
        div { class: "queue-heading",
            h2 { if history { "История" } else { "На очереди" } }
            if !history && remaining > 0 && player.settings.extensions.queue_time {
                span { class: "queue-length", title: "Суммарная длительность следующих треков",
                    "{tracks.len()} · {time_text(remaining)}"
                }
            }
            if !history && !tracks.is_empty() {
                button { class: "queue-clear", onclick: move |_| ui.update(|p| {
                    if p.settings.confirm_queue { p.confirmation = Some(Confirmation::ClearQueue); }
                    else { p.clear_queue(); }
                }), "Очистить" }
            }
        }
        if tracks.is_empty() {
            p { class: "empty", if history { "В истории пока нет треков." } else { "Добавьте треки, чтобы продолжить прослушивание." } }
        } else {
            Tracks { key: "{history}", tracks, queue: !history }
        }
    }
}

#[component]
pub(super) fn ListeningPanel() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let lyrics = player.lyrics_open;
    rsx! {
        aside { class: "listen-panel", class: if lyrics { "lyrics-panel" }, "aria-label": if lyrics { "Текст песни" } else { "Очередь" },
            if lyrics {
                LyricsPanel {}
            } else { Queue { panel: true } }
        }
    }
}

#[component]
pub(super) fn LyricsStage() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let _ = ui.queue.read();
    let player = ui.player.peek();
    let track = player.settings.queue.current.as_ref();
    rsx! {
        main { class: "lyrics-stage", "aria-label": "Текст на весь экран",
            super::controls::WindowDrag { class: "lyrics-window-drag" }
            div { class: "lyrics-stage-cover",
                div { class: "lyrics-stage-stack",
                    Cover { art: track.and_then(|track| track.art.clone()), pixels: 720, eager: true }
                    if let Some(track) = track {
                        h1 { title: "{track.title}", "{track.title}" }
                        p { class: "subtle", title: "{track.artist}", "{track.artist}" }
                    }
                    super::controls::PlayerControls {}
                }
            }
            section { class: "lyrics-stage-lines", LyricsPanel { stage: true } }
        }
    }
}

#[component]
fn LyricsPanel(#[props(default)] stage: bool) -> Element {
    use super::lyric_sync::{
        Attribution, LineOptions, LyricsBackdrop, SCROLL_ID, SharedLyrics, TimedLines, TrackOffset,
        static_lyrics,
    };
    use crate::model::{LyricsBackground, LyricsRomanization};

    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let lyric_version = use_memo(move || {
        let _ = ui.playback.read();
        let player = ui.player.peek();
        (player.lyrics_id, player.lyrics.as_ref().map(Result::is_ok))
    });
    let (version, _) = lyric_version();
    let player = ui.player.peek();
    let track = player.settings.queue.current.clone();
    let stage_icon = if stage { "mini" } else { "expand" };
    let stage_label = if stage {
        "Вернуть боковую панель"
    } else {
        "Развернуть текст песни"
    };
    let size = player.settings.lyrics_size;
    let spicy = player.settings.extensions.lyrics_style == LyricsStyle::Spicy;
    let options = &player.settings.extensions.spicy_lyrics;
    let seekable = player.playable() && track.as_ref().is_some_and(Track::playable);
    let timed = player.lyrics.as_ref().is_some_and(|result| {
        matches!(
            result.as_deref().map(|lyrics| &lyrics.content),
            Ok(LyricsContent::Timed(_))
        )
    });
    let has_romanization = player
        .lyrics
        .as_ref()
        .and_then(|result| result.as_ref().ok())
        .and_then(|lyrics| match &lyrics.content {
            LyricsContent::Timed(lines) => Some(lines.iter().any(|line| line.romanized.is_some())),
            LyricsContent::Static(lines) => Some(lines.iter().any(|line| line.romanized.is_some())),
            _ => None,
        });
    let has_translation = player
        .lyrics
        .as_ref()
        .and_then(|result| result.as_ref().ok())
        .and_then(|lyrics| match &lyrics.content {
            LyricsContent::Timed(lines) => Some(lines.iter().any(|line| line.translated.is_some())),
            LyricsContent::Static(lines) => {
                Some(lines.iter().any(|line| line.translated.is_some()))
            }
            _ => None,
        });
    let track_key = track
        .as_ref()
        .map(|track| format!("{}/{}", track.store, track.id));
    let track_offset = track_key
        .as_ref()
        .and_then(|key| options.track_offsets.get(key))
        .copied()
        .unwrap_or_default()
        .clamp(-5000, 5000);
    let animate = player.settings.animations && super::shell::system_animations_enabled();
    let background = if spicy && options.artwork_background {
        options.background
    } else {
        LyricsBackground::None
    };
    let art = track.as_ref().and_then(|track| track.art.clone());
    let artist = track.as_ref().and_then(|track| {
        player
            .collection
            .as_ref()
            .filter(|item| item.kind == "artists" && item.name.eq_ignore_ascii_case(&track.artist))
            .and_then(|item| item.art.clone())
    });
    let line_options = LineOptions {
        seekable,
        spicy,
        offset: i64::from(player.settings.lyrics_offset_ms) + i64::from(track_offset),
        duration: player.duration(),
        romanization: if options.romanization {
            options.romanization_display
        } else {
            LyricsRomanization::Off
        },
        translation: options.translation,
        renderer: options.renderer,
        animate,
        early_scroll: options.early_scroll,
        highlight_on_hover: options.highlight_on_hover,
        frame_rate: options.frame_rate,
        font_size: if stage {
            (size * if spicy { 1.65 } else { 1.38 }).clamp(21.0, 56.0)
        } else {
            size
        },
    };
    rsx! {
        if spicy {
            LyricsBackdrop { mode: background, art, artist, animated: animate && options.animate_background,
                blur: options.background_blur.clamp(0.0, 48.0), fps: options.frame_rate }
        }
        header { class: if stage { "lyrics-stage-actions" } else { "lyrics-head" },
          if !stage {
            if let Some(track) = track.as_ref() {
                Cover { art: track.art.clone(), pixels: 96, class: "lyric-art" }
                div { class: "lyrics-track",
                    h2 { title: "{track.title}", "{track.title}" }
                    if player.has_catalog() && !track.artist.trim().is_empty() {
                        button { class: "artist-link", title: "Открыть артиста — {track.artist}",
                            onclick: {
                                let track = track.clone();
                                move |_| ui.update(|p| p.open_artist_for(&track))
                            }, "{track.artist}" }
                    } else { span { "{track.artist}" } }
                }
            } else {
                h2 { "Текст песни" }
            }
          }
            div { class: "lyrics-actions",
                if spicy {
                    super::controls::Popover { icon: "settings", label: "Настройки Spicy Lyrics", class: "lyrics-options", body: "lyrics-options-body",
                        super::preferences::SpicyOptions { has_romanization, has_translation }
                        if let Some(track) = track_key { TrackOffset { track, offset: track_offset } }
                    }
                }
                if player.settings.extensions.lyric_stage {
                    IconButton { icon: stage_icon, label: stage_label,
                        action: move |_| ui.update(|p| p.lyrics_stage = !p.lyrics_stage)
                    }
                }
                IconButton { icon: "close", label: "Закрыть текст песни", action: move |_| ui.update(Player::toggle_lyrics) }
            }
        }
        div { id: SCROLL_ID, class: "lyric-scroll", "data-timed": timed.to_string(), tabindex: "0", "aria-label": "Строки песни",
          if track.is_none() {
            p { class: "empty", "Выберите песню." }
          } else {
            match &player.lyrics {
                None => rsx! { Loading { label: "Загружаем текст…" } },
                Some(Err(error)) => rsx! {
                    p { class: "empty", "{error.label()}" }
                    button { class: "button", onclick: move |_| ui.update(Player::refresh_lyrics), "Повторить" }
                },
                Some(Ok(lyrics)) => rsx! {
                    match &lyrics.content {
                        LyricsContent::Plain(text) => static_lyrics(text, size, None, None, line_options),
                        LyricsContent::Static(lines) => rsx! {
                            for (index, line) in lines.iter().enumerate() {
                                div { key: "{index}", class: "lyric-static-row",
                                    {static_lyrics(&line.text, size, line.romanized.as_deref(), line.translated.as_deref(), line_options)}
                                }
                            }
                        },
                        LyricsContent::Instrumental => rsx! { p { class: "empty", "Инструментальный трек" } },
                        LyricsContent::Timed(_) => rsx! {
                            TimedLines { key: "{version}", lyrics: SharedLyrics(lyrics.clone()),
                            size, hide_past: stage && spicy && options.minimal,
                                options: line_options,
                            },
                        },
                    }
                    Attribution { lyrics: SharedLyrics(lyrics.clone()) }
                },
            }
          }
        }
    }
}
