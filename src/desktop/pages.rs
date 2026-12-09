use super::{
    Modal, Ui,
    controls::{
        CollectionMenu, ContextMenu, Glyph, IconButton, Loading, TrackMenu,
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
    artist_data::Provider,
    i18n::{t, tf, tn, tnf, tr},
    catalog::{ArtistSection, Collection, FavoriteKey, FavoriteTarget, Group, Page, public_music_url},
    engine::Connection,
    lyrics::LyricsContent,
    model::{ArtistListenersSource, LyricsStyle, Playback, Track},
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
            } else if let View::Plugin(plugin) = view {
                super::plugins::ui::Page { plugin }
            } else if view == View::Queue {
                Queue {}
            } else {
                if let Some(tab) = active_tab {
                    div { class: "library-heading",
                        h1 { "{tab.label()}" }
                        div { class: "tabs", "aria-label": t("Разделы медиатеки"),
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
                if split_artist {
                    ArtistBrowser {}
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
                        Tracks { tracks: player.settings.queue.recent().cloned().collect::<Vec<_>>() }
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
            ContextMenu { label: t("Действия с артистом"), scope: menu,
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
            nav { class: "artist-list", "aria-label": t("Артисты медиатеки"),
                for item in artists {
                    ArtistListRow { key: "{item.id}", item: item.clone(), selected: selected.is_some_and(|current| current.id == item.id) }
                }
            }
            section { class: "artist-preview", "aria-label": t("Альбомы артиста"),
                if let Some(item) = selected {
                    div { class: "artist-preview-heading",
                        {
                            // The library holds only the albums saved from the artist; the name
                            // opens the whole Apple Music page (by the catalog id the library
                            // artist carries, or a search when it has none).
                            let catalog = item.artist_id.clone().filter(|id| !id.is_empty() && !id.starts_with("r."))
                                .map(|id| credited_artist(item, &id, &item.name));
                            let search = item.name.clone();
                            rsx! {
                                h2 { button { class: "section-link", title: t("Открыть страницу артиста в Apple Music"),
                                    onclick: move |_| match catalog.clone() {
                                        Some(artist) => ui.update(|p| p.open_collection(artist)),
                                        None => super::search::open(ui, &search),
                                    },
                                    "{item.name}", Glyph { name: "forward" }
                                } }
                            }
                        }
                        ContextMenu { label: t("Действия с артистом"),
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
                        Some(Ok(_)) => rsx! { p { class: "empty", {t("У этого артиста пока нет альбомов в медиатеке.")} } },
                        Some(Err(error)) => rsx! {
                            p { class: "empty", "{error.message()}" }
                            button { class: "button", onclick: move |_| ui.update(Player::refresh), {t("Повторить")} }
                        },
                        None => rsx! { Loading { label: t("Загружаем альбомы…") } },
                    }
                } else if player.library_artists.as_ref().is_some_and(|page| page.empty()) {
                    p { class: "empty", {t("В медиатеке пока нет артистов.")} }
                } else {
                    p { class: "empty", {t("Выберите артиста, чтобы открыть его альбомы.")} }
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
    let latest = crate::catalog::LATEST_RELEASE;
    let home_section = match view {
        View::HomeSection(index) => Some(usize::from(index)),
        _ => None,
    };
    let home = view == View::ForYou;
    let groups = page.groups.iter().enumerate().filter(|(index, group)| {
        library_group.is_none_or(|selected| *index == selected)
            && home_section.is_none_or(|selected| *index == selected)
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
                        ArtistHighlights { artist: item.clone(), latest_release, tracks: top_tracks.iter().take(ARTIST_TOP_SONGS).cloned().collect::<Vec<_>>() }
                    }
                }
            } else if let Some(item) = data.filter(|item| item.kind == "artist-of-song") {
                h1 { {t("Исполнители песни")} }
                p { class: "subtle", "{item.name}" }
                if page.empty() { p { class: "empty", {t("В каталоге Apple Music не удалось найти исполнителя этой песни.")} } }
            } else if let Some(item) = data.cloned() {
                CollectionHeader { item, tracks: collection_tracks.cloned().collect::<Vec<_>>() }
            }
        }
        if !picks.is_empty() {
            section { class: "shelf",
                h2 { if view == View::ForYou { {t("Для вас")} } else { {t("Выбор редакции")} } }
                div { class: if view == View::ForYou { "featured-grid" } else { "discover-grid" },
                    for (index, item) in picks.iter().cloned().enumerate() {
                        Card { key: "{index}-{item.id}", item, featured: true, animated: animation && Some(index) == motion_index }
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
                        view != View::Browse || !picks.iter().any(|pick| pick.id == item.id && pick.kind == item.kind)
                    }).collect::<Vec<_>>();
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
                        } else if !collections.is_empty() || !group.tracks.is_empty() {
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
                                            Card { key: "{item.kind}-{item.id}", item: item.clone(), release_year }
                                        }
                                    }
                                } else {
                                    div { class: "cards", "data-one-row": home,
                                        for item in collections.into_iter().take(if home { HOME_ROW } else { usize::MAX }) {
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
                                if home {
                                    HomeTracks { label: title.clone(), tracks: group.tracks.iter().take(HOME_ROW).cloned().collect::<Vec<_>>() }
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
        if view == View::ForYou && !recent_empty && !page.groups.iter().any(|group| group.title == crate::catalog::RECENTLY_PLAYED) {
            section { class: "shelf",
                h2 { button { class: "section-link", onclick: move |_| ui.update(|p| p.navigate(View::Recent)), {t("Недавно слушали")}, Glyph { name: "forward" } } }
                HomeTracks { label: t("Недавно слушали").to_owned(), tracks: recent.iter().take(HOME_ROW).cloned().collect::<Vec<_>>() }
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
                p { {tn(track_count as u64, "{n} трек|{n} трека|{n} треков")} }
                p { "{item.copyright}" }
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
fn Card(
    item: Collection,
    #[props(default)] featured: bool,
    #[props(default)] animated: bool,
    #[props(default)] release_year: bool,
) -> Element {
    if let Some(station) = crate::radio::Station::from_collection(&item) {
        return rsx! { super::radio::StationCard { station, featured } };
    }
    let ui = use_context::<Ui>();
    let menu = super::controls::use_menu_scope();
    let artist = is_artist(&item);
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
        article { class: "card-tile", class: if featured { "featured" }, class: if artist { "artist-card" }, onmousedown: menu.on_context_down(ui), oncontextmenu: menu.on_context(ui),
            button { class: "music-card",
                onclick: move |_| ui.update(|p| p.open_collection(open.clone())),
                Cover { art, motion, mosaic: item.mosaic.clone(), pixels: if featured { 720 } else { 400 }, eager: featured }
                span { class: "card-copy",
                    if featured && view == View::ForYou {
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
                IconButton { class: "card-play", icon: "play", label: t("Воспроизвести подборку"),
                    action: move |_| ui.update(|p| p.collection_action(play.clone(), CollectionAction::Play))
                }
            }
            ContextMenu { scope: menu, label: t("Действия с карточкой"), class: "card-menu",
                CollectionMenu { item }
            }
        }
    }
}

#[component]
fn PosterTitle(title: String) -> Element {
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
}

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

#[cfg(test)]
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
fn CardStrip(label: String, children: Element) -> Element {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT_STRIP: AtomicU64 = AtomicU64::new(0);
    let id = use_hook(|| format!("card-strip-{}", NEXT_STRIP.fetch_add(1, Ordering::Relaxed)));
    rsx! {
        div { class: "card-strip",
            div { id: "{id}", class: "cards one-row",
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
        (-1, "strip-back", t("Прокрутить влево"), "back")
    } else {
        (1, "strip-forward", t("Прокрутить вправо"), "forward")
    };
    rsx! {
        button { class: "strip-step {class}", "data-strip-step": "{direction}",
            "aria-label": label, title: label,
            onclick: move |_| {
                {
                    let window = super::shell::window();
                    let target = target.clone();
                    spawn(async move {
                        if let Some(rect) = window.measure(target.clone()).await {
                            window.scroll_by(&target, f64::from(direction) * (rect.width * 0.83).max(120.0), 0.0);
                        }
                    });
                }
            },
            Glyph { name: icon }
        }
    }
}

/// The most a home shelf shows: one row of cards at the widest window. The shelf shows the
/// cards that fit in one row and its title opens the rest; drawing whole grids (and a strip
/// of twenty recent songs) made the home page slow to scroll.
const HOME_ROW: usize = 10;

#[component]
fn HomeTracks(label: String, tracks: Vec<Track>) -> Element {
    let ui = use_context::<Ui>();
    let player = ui.player.peek();
    rsx! {
        div { class: "cards", "data-one-row": true, role: "list", "aria-label": "{label}",
            for (index, track) in tracks.iter().enumerate() {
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
    let _ = ui.structure.read();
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
        ("pause", t("Пауза"))
    } else {
        ("play", t("Воспроизвести песни артиста"))
    };
    // Apple Music favorites: disabled, with the reason as a tooltip, while signed out.
    let favorite_target = FavoriteTarget::Collection(Box::new(item.clone()));
    let favorite = player.favorite_control(&favorite_target);
    let menu_favorite = favorite_target.clone();
    // A small photo stretched across the page showed a blurred, blown-up strip of it: such an
    // artist gets a round portrait over the name instead. A large one still covers the page.
    let square = item.small_art && !item.wide_art && !(player.settings.motion_artwork && item.motion_wide.is_some());
    let art_class = if item.wide_art {
        "artist-portrait wide"
    } else if square {
        "artist-portrait square"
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
    let search = item.name.clone();
    let info = has_info(&item);
    let info_label = if info { t("Об артисте") } else { t("Сведений об артисте нет") };
    let catalog = player.has_catalog();
    // Apple Music's groups: playback, then the library and facts, then links out.
    let menu_playback = [
        (CollectionAction::Shuffle, tf("Перемешать «{}»", &[&item.name])),
        (CollectionAction::Next, t("Воспроизвести следующим").to_owned()),
        (CollectionAction::Append, t("Добавить в очередь").to_owned()),
    ];
    let links = catalog || menu_link.is_some();
    rsx! {
        header { class: "artist-hero", "data-portrait": if square { "square" } else { "wide" },
            Cover { art: item.portrait_art.clone().or_else(|| item.art.clone()), motion, pixels: 1600, class: art_class, eager: true }
            div { class: "artist-side-actions",
                if let Some(url) = share {
                    IconButton { icon: "share", label: t("Поделиться: скопировать ссылку на артиста"), class: "artist-share",
                        action: move |_| copy_music_link(ui, url.clone())
                    }
                }
                ContextMenu { label: t("Действия с артистом"), class: "artist-menu",
                    if playable {
                        for (action, label) in menu_playback {
                            {
                                let item = item.clone();
                                rsx! {
                                    button { key: "{label}", onclick: move |_| ui.update(|p| p.collection_action(item.clone(), action)), "{label}" }
                                }
                            }
                        }
                        hr {}
                    }
                    button { disabled: !favorite.enabled, title: favorite.tooltip,
                        onclick: move |_| ui.update(|p| p.toggle_favorite(menu_favorite.clone())),
                        "{favorite.label}"
                    }
                    if info { button { onclick: move |_| ui.update(|p| p.artist_info = true), {t("Об артисте")} } }
                    if links { hr {} }
                    if catalog {
                        button { onclick: move |_| super::search::open(ui, &search), {t("Найти в Apple Music")} }
                    }
                    if let Some(url) = menu_link {
                        super::controls::Submenu { label: t("Поделиться"),
                            button { onclick: move |_| copy_music_link(ui, url.clone()), {t("Скопировать ссылку")} }
                        }
                    }
                }
            }
            div { class: "artist-hero-copy",
                if let Some(logo) = item.name_logo.clone().filter(|url| crate::catalog::artwork_url(url, 1200).is_some()) {
                    // The artist's own lettering stands in for the name; the h1 stays for readers
                    // and shows itself again when the picture does not load.
                    NameLogo { key: "{logo}", logo, name: item.name.clone() }
                } else {
                    h1 { title: "{item.name}", "{item.name}" }
                }
                ArtistListeners {}
                div { class: "artist-hero-controls",
                    IconButton { icon: "about", class: "artist-info", disabled: !info, label: info_label,
                        action: move |_| ui.update(|p| p.artist_info = true)
                    }
                    IconButton { icon: play_icon, label: play_label, class: "artist-play", disabled: !playable,
                        action: move |_| ui.update(|p| {
                            if resume { p.toggle(); }
                            else { p.play_collection(tracks.clone(), false); }
                        })
                    }
                    super::controls::FavoriteButton { class: "artist-favorite", target: favorite_target }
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
    let mode = player.settings.extensions.artist_listeners;
    let count = |provider: Provider| {
        player.artist_data.get(&provider).and_then(|info| info.monthly_listeners)
    };
    if mode == ArtistListenersSource::BothSum
        && let (Some(yandex), Some(spotify)) = (count(Provider::Yandex), count(Provider::Spotify))
    {
        return listener_count(
            u128::from(yandex) + u128::from(spotify),
            t("Яндекс Музыка + Spotify"),
            Some(t("Один человек может учитываться в обоих сервисах.")),
        );
    }
    rsx! {
        for provider in Provider::ALL {
            if provider.enabled(mode) && let Some(count) = count(provider) {
                {listener_count(u128::from(count), provider.label(), None)}
            }
        }
    }
}

fn listener_count(count: u128, source: &str, hint: Option<&str>) -> Element {
    let count = u64::try_from(count).unwrap_or(u64::MAX);
    // Russian keeps «слушателей» for every number, as Apple Music does.
    let text = tnf(count, "{n} слушателей в месяц · {}", &[&source]);
    rsx! {
        p { class: "artist-monthly-listeners", title: hint, "{text}" }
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
                if let Some(date) = date { time { datetime: "{release.date}", {tf("Выйдет {}", &[&date])} } }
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
                t("Ссылка скопирована.")
            } else {
                t("Не удалось скопировать ссылку.")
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
        .artist_data
        .get(&Provider::Yandex)
        .and_then(|info| info.upcoming.as_ref());
    let tracks_empty = tracks.is_empty();
    let release_date = latest_release
        .as_ref()
        .and_then(|item| localized_release_date(&item.release_date));
    let release_tracks = latest_release
        .as_ref()
        .and_then(|item| item.track_count)
        .map(track_count_text);
    let has_release = upcoming.is_some() || latest_release.is_some();
    let top = ArtistSection::TopSongs.title();
    let top_label = t(top);
    rsx! {
        div { class: "artist-highlights",
            if has_release {
                section { class: "artist-release",
                    h2 { if upcoming.is_some() { {t("Предстоящий релиз")} } else { {t("Последний релиз")} } }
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
                    }
                }
            }
            section { class: "artist-top",
                h2 {
                    if tracks_empty { "{top_label}" }
                    else {
                        button { class: "section-link",
                            onclick: move |_| ui.update(|p| p.open_section(artist.clone(), ArtistSection::TopSongs)),
                            "{top_label}" Glyph { name: "forward" }
                        }
                    }
                }
                if tracks_empty {
                    p { class: "artist-missing", {t("Нет данных о популярных песнях.")} }
                } else {
                    div { id: ARTIST_TOP_GRID, class: "artist-top-grid", role: "list", "aria-label": "{top_label}",
                        for (index, track) in tracks.into_iter().take(ARTIST_TOP_SONGS).enumerate() {
                            ArtistTopTrack { key: "{index}-{track.id}", track }
                        }
                    }
                }
            }
        }
    }
}

/// Rows of the top-songs grid before it continues in the second column.
const ARTIST_TOP_ROWS: usize = 3;
/// Top songs the artist page shows, two columns of three; the section link opens the full list.
const ARTIST_TOP_SONGS: usize = 2 * ARTIST_TOP_ROWS;
const ARTIST_TOP_GRID: &str = "artist-top-songs";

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
    let Some(day) = parts.next() else {
        return Some(crate::i18n::month_year(u8::from(month), year));
    };
    if parts.next().is_some() {
        return None;
    }
    let date = time::Date::from_calendar_date(year, month, day.parse().ok()?).ok()?;
    Some(crate::i18n::date(date.day(), u8::from(month), year))
}

/// A shelf title for display: the app's own titles translated, Apple Music's as they are.
pub(super) fn shelf_title(title: &str) -> String {
    match title.strip_prefix(crate::catalog::MORE_BY) {
        Some(artist) => tf("Ещё от {}", &[&artist]),
        None => tr(title).to_owned(),
    }
}

fn track_count_text(count: u32) -> String {
    tn(u64::from(count), "{n} трек|{n} трека|{n} треков")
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
        ("pause", t("Пауза"))
    } else {
        ("play", t("Воспроизвести"))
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
        div { class: "artist-track", role: "listitem", onmousedown: menu.on_context_down(ui), oncontextmenu: menu.on_context(ui), "data-active": active.to_string(),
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
                    span { class: "artist-track-title",
                        strong { title: "{track.title}", "{track.title}" }
                        if track.explicit { ExplicitBadge {} }
                    }
                    span { class: "artist-track-subtitle", title: "{subtitle}", "{subtitle}" }
                }
            }
            ContextMenu { scope: menu, label: t("Действия с треком"), class: "artist-track-menu",
                TrackMenu { track: track.clone() }
            }
        }
    }
}

#[cfg(test)]
mod artist_layout {
    use super::*;
    use crate::desktop::{controls, shell::{ElementRect, Headless}};
    use std::cell::Cell;

    thread_local! {
        static WIDTH: Cell<u32> = const { Cell::new(1280) };
        static LOGO: Cell<bool> = const { Cell::new(false) };
        static SQUARE: Cell<bool> = const { Cell::new(false) };
        static LARGE_SQUARE: Cell<bool> = const { Cell::new(false) };
    }

    fn collection(id: &str, kind: &str, name: &str) -> Collection {
        serde_json::from_value(serde_json::json!({
            "id": id, "kind": kind, "name": name, "artist": "Земфира", "store": "us", "art": null,
            "genre": "", "year": "2026", "explicit": false, "artist_id": null, "release_date": "2026-12-04",
            "copyright": "", "wide_art": false, "biography": null, "origin": null, "track_count": 1,
        }))
        .unwrap()
    }

    fn tracks() -> Vec<Track> {
        (1..=10_u32)
            .map(|n| Track {
                id: n.to_string(),
                store: "us".into(),
                title: format!("Очень длинное название популярной песни номер {n}"),
                artist: "Земфира".into(),
                album: format!("Альбом с довольно длинным названием {n}"),
                year: "2026".into(),
                duration: 183_000 + u64::from(n) * 1000,
                explicit: n == 2,
                ..Track::default()
            })
            .collect()
    }

    fn app() -> Element {
        let player = use_hook(|| {
            let mut player = Player::from_settings(crate::model::Settings::default(), std::path::PathBuf::new(), None);
            player.artist_data.insert(Provider::Yandex, Arc::new(crate::artist_data::ArtistInfo {
                monthly_listeners: Some(1_234_567), upcoming: None, cache_lifetime: crate::artist_data::CACHE_LIFETIME,
            }));
            CopyValue::new(player)
        });
        use_context_provider(|| Ui {
            player,
            structure: Signal::new(0),
            playback: Signal::new(0),
            queue: Signal::new(0),
            rail: Signal::new(None),
            menu: Signal::new(None),
            search: Signal::new(Default::default()),
        });
        controls::use_overlay();
        let width = WIDTH.get();
        let mut artist = collection("1", "artists", "Земфира");
        artist.wide_art = !SQUARE.get() && !LARGE_SQUARE.get();
        artist.small_art = SQUARE.get();
        if LOGO.get() {
            artist.name_logo = Some("https://is1-ssl.mzstatic.com/l/1200x480bb.png".into());
        }
        rsx! {
            div { class: "app", "data-renderer": "native",
                style: "display:block;--window-width:{width}px;--window-height:800px;--cq:{f64::from(width) / 100.0}px;",
                main { class: "content artist-content",
                    ArtistHero { item: artist.clone(), tracks: tracks() }
                    ArtistHighlights { artist, latest_release: Some(collection("2", "albums", "Просто люди - Single")), tracks: tracks() }
                    section { id: "albums", class: "shelf", h2 { "Альбомы" } }
                }
            }
        }
    }

    fn rect(doc: &Headless, selector: &str) -> ElementRect {
        doc.rect(selector).unwrap_or_else(|| panic!("no {selector}"))
    }

    fn cell(doc: &Headless, index: usize, part: &str) -> ElementRect {
        rect(doc, &format!("#{ARTIST_TOP_GRID} > .artist-track:nth-child({}){part}", index + 1))
    }

    fn right(rect: &ElementRect) -> f64 {
        rect.x + rect.width
    }

    fn bottom(rect: &ElementRect) -> f64 {
        rect.y + rect.height
    }

    fn centre(rect: &ElementRect) -> f64 {
        rect.x + rect.width / 2.0
    }

    fn middle(rect: &ElementRect) -> f64 {
        rect.y + rect.height / 2.0
    }

    #[test]
    fn artist_name_lettering_replaces_the_text_name_only_when_present() {
        WIDTH.set(1280);
        LOGO.set(true);
        let doc = Headless::new(app, 1280, 800);
        LOGO.set(false);
        assert!(doc.rect("h1.artist-name-logo > img").is_some(), "wordmark image");
        assert!(doc.text(".artist-hero h1").is_none_or(|text| text.trim().is_empty()), "no text name beside the wordmark");
        assert!((centre(&rect(&doc, ".artist-hero h1")) - 640.0).abs() < 1.5, "wordmark centred");
        let doc = Headless::new(app, 1280, 800);
        assert!(doc.rect(".artist-name-logo").is_none());
        assert_eq!(doc.text(".artist-hero h1").as_deref(), Some("Земфира"));
    }

    #[test]
    fn artist_listeners_show_available_counts_then_sum_or_two_rows() {
        use dioxus::dioxus_core::{ScopeId, consume_context_from_scope};

        WIDTH.set(1280);
        let mut doc = Headless::new(app, 1280, 800);
        let ui = doc.update(|| consume_context_from_scope::<Ui>(ScopeId::APP)).unwrap();
        let selector = ".artist-monthly-listeners";
        let yandex = "1\u{202f}234\u{202f}567 слушателей в месяц · Яндекс Музыка";
        doc.update(|| ui.settings(|s| s.extensions.artist_listeners = ArtistListenersSource::BothSum));
        assert_eq!(doc.texts(selector), [yandex]);
        doc.update(|| ui.update(|p| {
            p.artist_data.insert(Provider::Spotify, Arc::new(crate::artist_data::ArtistInfo {
                monthly_listeners: Some(765_433), upcoming: None, cache_lifetime: crate::artist_data::CACHE_LIFETIME,
            }));
        }));
        assert_eq!(doc.texts(selector), ["2\u{202f}000\u{202f}000 слушателей в месяц · Яндекс Музыка + Spotify"]);
        doc.update(|| ui.settings(|s| s.extensions.artist_listeners = ArtistListenersSource::BothSeparate));
        assert_eq!(doc.texts(selector), [yandex, "765\u{202f}433 слушателей в месяц · Spotify"]);
    }

    /// Apple Music's artist page: a full-width portrait with the name and three round buttons
    /// centred at its foot, share and "…" in its top-right corner; below, the latest release on
    /// the left and two columns of three top songs on the right (under the release when
    /// narrow); then the shelves.
    /// A large square photo still covers the page, as Dora's does; only a small one, which
    /// blurred across it, becomes a round portrait.
    #[test]
    fn a_large_square_photo_covers_the_page() {
        LARGE_SQUARE.set(true);
        WIDTH.set(1280);
        let doc = Headless::new(app, 1280, 800);
        LARGE_SQUARE.set(false);
        assert!(doc.rect(".artist-hero[data-portrait=\"wide\"]").is_some());
        let portrait = rect(&doc, ".artist-portrait");
        assert!(portrait.width >= 1280.0 - 0.5, "{portrait:?}");
    }

    /// A small square photo: a round portrait centred over the name, and the header ends above
    /// the release and the songs, with nothing of it running on under them.
    #[test]
    fn a_square_photo_is_a_round_portrait_over_the_name() {
        SQUARE.set(true);
        WIDTH.set(1280);
        let doc = Headless::new(app, 1280, 800);
        SQUARE.set(false);
        let hero = rect(&doc, ".artist-hero[data-portrait=\"square\"]");
        let portrait = rect(&doc, ".artist-portrait.square");
        let name = rect(&doc, ".artist-hero h1");
        assert!((portrait.width - portrait.height).abs() < 0.5 && portrait.width >= 150.0 && portrait.width <= 220.0, "{portrait:?}");
        assert!((centre(&portrait) - 640.0).abs() < 1.5, "{portrait:?}");
        assert!(bottom(&portrait) <= name.y, "{portrait:?} over {name:?}");
        assert!(portrait.y >= hero.y && bottom(&portrait) <= bottom(&hero), "{portrait:?} in {hero:?}");
        let highlights = rect(&doc, ".artist-highlights");
        assert!(highlights.y >= bottom(&hero) - 0.5, "{highlights:?} below {hero:?}");
        assert!(doc.pseudo_rects(".artist-hero")[1].is_none(), "no fade runs on under the songs");
    }

    #[test]
    fn artist_page_follows_apple_music() {
        for width in [1280_u32, 800, 1700] {
            WIDTH.set(width);
            let doc = Headless::new(app, width, 800);
            let at = |what: &str| format!("{what} at {width}px");
            let page = f64::from(width);

            // The portrait fills the content from its top edge, side to side, and runs on
            // under the release and the songs, where it fades into the page.
            let hero = rect(&doc, ".artist-hero");
            let portrait = rect(&doc, ".artist-portrait");
            assert!(hero.x.abs() < 0.5 && (hero.width - page).abs() < 0.5 && hero.y.abs() < 0.5, "{}: {hero:?}", at("hero"));
            assert!(portrait.x.abs() < 0.5 && (portrait.width - page).abs() < 0.5 && portrait.y.abs() < 0.5, "{}: {portrait:?}", at("portrait"));
            assert!(hero.height >= 0.6 * (800.0 - 61.0) - 1.0, "{}: {hero:?}", at("hero height"));
            let highlights = rect(&doc, ".artist-highlights");
            assert!(highlights.y >= bottom(&hero) && highlights.y < bottom(&portrait) - 100.0, "{}: {highlights:?} / {portrait:?}", at("portrait under the release"));
            let [_, shade] = doc.pseudo_rects(".artist-hero");
            let shade = shade.unwrap_or_else(|| panic!("{}", at("shade")));
            assert!(bottom(&shade) >= bottom(&portrait), "{}: {shade:?} / {portrait:?}", at("shade covers the portrait"));

            // Name, listeners and buttons centred near the foot of the portrait.
            let name = rect(&doc, ".artist-hero h1");
            let listeners = rect(&doc, ".artist-monthly-listeners");
            let controls = rect(&doc, ".artist-hero-controls");
            assert_eq!(doc.text(".artist-monthly-listeners").as_deref(), Some("1\u{202f}234\u{202f}567 слушателей в месяц · Яндекс Музыка"));
            for (what, block) in [("name", &name), ("listeners", &listeners), ("controls", &controls)] {
                assert!((centre(block) - page / 2.0).abs() < 1.5, "{}: {block:?}", at(what));
            }
            assert!(name.y > hero.y + hero.height * 0.45, "{}: {name:?} in {hero:?}", at("name low in the portrait"));
            assert!(name.height >= 36.0, "{}: {name:?}", at("large name"));
            assert!(listeners.y >= bottom(&name) - 0.5 && controls.y >= bottom(&listeners) + 8.0, "{}", at("stacking"));
            assert!((16.0..=48.0).contains(&(bottom(&hero) - bottom(&controls))), "{}: {controls:?} / {hero:?}", at("controls at the foot"));
            let info = rect(&doc, ".artist-info");
            let play = rect(&doc, ".artist-play");
            let favorite = rect(&doc, ".artist-favorite");
            assert!((play.width - 64.0).abs() < 1.0 && (play.height - 64.0).abs() < 1.0, "{}: {play:?}", at("play"));
            for (what, button) in [("info", &info), ("favorite", &favorite)] {
                assert!((button.width - 42.0).abs() < 1.0 && (button.height - 42.0).abs() < 1.0, "{}: {button:?}", at(what));
                assert!((middle(button) - middle(&play)).abs() < 1.0, "{}: {button:?}", at("buttons level"));
            }
            assert!(play.x >= right(&info) + 16.0 && favorite.x >= right(&play) + 16.0, "{}", at("button order"));
            assert!((play.x - right(&info) - (favorite.x - right(&play))).abs() < 1.0, "{}", at("even gaps"));
            assert!((centre(&play) - page / 2.0).abs() < 1.5, "{}: {play:?}", at("play centred"));
            assert!(doc.rect(".artist-info[disabled]").is_some(), "{}", at("no facts, no info"));
            assert!(doc.rect(".artist-favorite[disabled]").is_some(), "{}", at("favorites need Apple Music"));
            assert!(doc.rect(".artist-shuffle").is_none(), "{}", at("shuffle is in the menu"));

            // "…" in the top-right corner of the portrait, at the page gutter.
            let more = rect(&doc, ".artist-menu > .icon-button");
            assert!(more.y < hero.y + 70.0 && right(&more) <= page - 18.0 && right(&more) >= page - 42.0, "{}: {more:?}", at("menu button"));
            // The page below stops at 1450 px; the portrait and its buttons go on to the edge.
            if highlights.width < 1449.0 {
                assert!((right(&more) - right(&highlights)).abs() < 1.0, "{}: {more:?} / {highlights:?}", at("menu at the gutter"));
            }

            // Latest release: a square cover with its copy beside it.
            let release = rect(&doc, ".artist-release");
            let cover = rect(&doc, ".artist-release-layout > .cover");
            let release_copy = rect(&doc, ".artist-release-copy");
            assert!((release.x - highlights.x).abs() < 1.0 && highlights.x > 15.0, "{}: {release:?}", at("release at the gutter"));
            assert!((120.0..=161.0).contains(&cover.width) && (cover.width - cover.height).abs() <= 1.0, "{}: {cover:?}", at("cover"));
            assert!(release_copy.x >= right(&cover) + 14.0 && release_copy.width >= 80.0, "{}: {release_copy:?}", at("release copy"));
            assert!((middle(&release_copy) - middle(&cover)).abs() < 2.0, "{}", at("copy centred on the cover"));
            let release_heading = rect(&doc, ".artist-release h2");
            let top_heading = rect(&doc, ".artist-top h2");
            let grid = rect(&doc, &format!("#{ARTIST_TOP_GRID}"));
            let side_by_side = top_heading.x > right(&release);
            assert_eq!(side_by_side, width >= 1280, "{}", at("release beside the songs only when wide"));
            if side_by_side {
                assert!((release_heading.y - top_heading.y).abs() < 1.0, "{}: {release_heading:?} / {top_heading:?}", at("headings level"));
                assert!((right(&grid) - right(&highlights)).abs() < 1.0, "{}: {grid:?}", at("songs reach the gutter"));
            } else {
                assert!(top_heading.y >= bottom(&release) + 20.0, "{}", at("songs below the release"));
                assert!((grid.x - highlights.x).abs() < 1.0 && (grid.width - highlights.width).abs() < 1.0, "{}: {grid:?}", at("songs full width"));
            }
            assert!((grid.x - top_heading.x).abs() < 1.0 && grid.y >= bottom(&top_heading), "{}: {grid:?}", at("grid under its heading"));

            // Two columns of three rows; the rest of the songs are behind the section link.
            assert_eq!(doc.texts(&format!("#{ARTIST_TOP_GRID} > .artist-track")).len(), ARTIST_TOP_SONGS);
            let column = (grid.width - 20.0) / 2.0;
            for index in 0..ARTIST_TOP_SONGS {
                let row = index % ARTIST_TOP_ROWS;
                let item = cell(&doc, index, "");
                assert!((item.width - column).abs() < 1.0, "{}: cell {index} {item:?}", at("cell width"));
                assert!((58.0..=64.0).contains(&item.height), "{}: cell {index} {item:?}", at("cell height"));
                if row == 0 {
                    assert!((item.y - grid.y).abs() < 1.0, "{}: cell {index} {item:?}", at("first row"));
                } else {
                    let above = cell(&doc, index - 1, "");
                    assert!((item.x - above.x).abs() < 0.5 && item.y >= bottom(&above) - 0.5, "{}: {above:?} / {item:?}", at("rows"));
                }
                if index >= ARTIST_TOP_ROWS {
                    let left = cell(&doc, index - ARTIST_TOP_ROWS, "");
                    assert!((item.y - left.y).abs() < 0.5 && item.x >= right(&left) + 16.0, "{}: {left:?} / {item:?}", at("second column"));
                    assert!(right(&item) <= right(&grid) + 0.5, "{}: {item:?}", at("inside the grid"));
                }
                let art = cell(&doc, index, " .artist-track-art");
                let title = cell(&doc, index, " .artist-track-title strong");
                let subtitle = cell(&doc, index, " .artist-track-subtitle");
                let menu = cell(&doc, index, " .artist-track-menu");
                assert!((art.width - 40.0).abs() < 0.5 && (art.height - 40.0).abs() < 0.5, "{}: {art:?}", at("artwork"));
                assert!(title.x >= right(&art) + 10.0 && (subtitle.x - title.x).abs() < 0.5, "{}: {title:?}", at("text start"));
                assert!(subtitle.y >= bottom(&title) - 0.5 && subtitle.width >= 120.0, "{}: {subtitle:?}", at("subtitle"));
                assert!(menu.x >= right(&subtitle) && right(&menu) <= right(&item) + 0.5, "{}: {menu:?} in {item:?}", at("row menu"));
                let [line, _] = doc.pseudo_rects(&format!("#{ARTIST_TOP_GRID} > .artist-track:nth-child({})", index + 1));
                if row == 0 {
                    assert!(line.is_none_or(|line| line.width == 0.0 || line.height == 0.0), "{}: {line:?}", at("first row line"));
                } else {
                    let line = line.unwrap_or_else(|| panic!("{}: cell {index}", at("separator")));
                    assert!((line.x - title.x).abs() < 1.0 && (line.y - item.y).abs() < 0.5, "{}: {line:?}", at("separator"));
                }
            }
            assert!(doc.rect(&format!("#{ARTIST_TOP_GRID} > .artist-track:nth-child(2) .explicit-badge")).is_some());
            assert!(doc.rect(".artist-track-time").is_none(), "{}", at("no durations, as in Apple Music"));

            // The shelves follow below.
            let shelf = rect(&doc, "#albums");
            assert!((shelf.x - highlights.x).abs() < 1.0, "{}: {shelf:?}", at("shelf at the gutter"));
            assert!(shelf.y >= bottom(&grid) + 24.0 && shelf.y >= bottom(&release), "{}: {shelf:?}", at("shelf below"));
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
    let favorite_target = FavoriteTarget::Collection(Box::new(item.clone()));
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
                        IconButton { class: "album-shuffle", icon: "shuffle", label: t("Перемешать альбом"), disabled: !playable,
                            action: shuffle,
                        }
                    }
                    button { class: "button collection-play", disabled: !playable,
                        onclick: move |_| ui.update(|p| p.play_collection(tracks.clone(), false)),
                        Glyph { name: "play" } {t("Воспроизвести")}
                    }
                    if !album {
                        button { class: "button", disabled: !playable,
                            onclick: move |event| shuffle.call(event),
                            Glyph { name: "shuffle" } {t("Случайно")}
                        }
                    }
                    div { class: "collection-links",
                        if favorite_target.key().is_some() {
                            super::controls::FavoriteButton { class: "collection-favorite", target: favorite_target.clone() }
                        }
                        if let Some(url) = share {
                            IconButton { icon: "share", label: t("Поделиться: скопировать ссылку"),
                                action: move |_| copy_music_link(ui, url.clone()) }
                        }
                        ContextMenu { label: t("Действия с подборкой"),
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
                    ContextMenu { scope: menu, label: t("Выбрать артиста"), class: "credit-menu",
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
        name_logo: None,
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
fn NameLogo(logo: String, name: String) -> Element {
    let mut failed = use_signal(|| false);
    if failed() {
        return rsx! { h1 { title: "{name}", "{name}" } };
    }
    rsx! {
        h1 { class: "artist-name-logo", title: "{name}",
            img { src: super::media::source("art", &logo, 1200), alt: "{name}", decoding: "async", draggable: "false",
                onerror: move |_| failed.set(true),
            }
        }
    }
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
                if let Some(origin) = &item.origin { div { dt { {t("Родом из")} } dd { "{origin}" } } }
                if let Some(born) = &item.born_or_formed { div { dt { {t("Рождение или основание")} } dd { "{born}" } } }
                if !item.genre.is_empty() { div { dt { {t("Жанр")} } dd { "{item.genre}" } } }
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
            button { class: "button more-tracks", onclick: move |_| *limit.write() += 90, {t("Показать ещё")} }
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
    let favorite = (album || table) && player.remote_favorite(&track);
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
                if table && favorite {
                    FavoriteMark {}
                }
            }
            time { class: "track-duration", "{time_text(track.duration)}" }
            if album {
                if favorite { FavoriteMark {} } else { span { class: "track-badges" } }
            } else {
                button { class: "track-artist", title: "{track.artist}", disabled: !artist_enabled,
                    onclick: move |_| ui.update(|p| p.open_artist_for(&artist)), "{track.artist}"
                }
                button { class: "track-album", title: "{track.album}", disabled: !player.has_catalog() || !track.playable() || track.album.is_empty(),
                    onclick: move |_| ui.update(|p| p.track_action(&open_album, TrackAction::Album)), "{track.album}"
                }
                if table {
                    span { class: "track-added", title: date.as_deref().unwrap_or(t("Apple Music не предоставил дату добавления")), {date.as_deref().unwrap_or("—")} }
                    span { class: "track-genre", title: "{track.genre}", "{track.genre}" }
                    span { class: "track-plays", title: "{source}", "{plays}" }
                }
            }
            ContextMenu { scope: menu, label: t("Действия с треком"), class: "track-menu",
                TrackMenu { track: track.clone(), queue_index: queue.then_some(index),
                    library: menu_order.map(|order| (order, position)),
                }
            }
        }
    }
}

#[component]
fn ExplicitBadge() -> Element {
    rsx! { span { class: "explicit-badge", title: t("Ненормативный контент"), "aria-label": t("Ненормативный контент"), "E" } }
}

#[component]
fn FavoriteMark() -> Element {
    rsx! {
        span { class: "track-badges",
            span { title: t("Избранное Apple Music"), "aria-label": t("Избранное Apple Music"), Glyph { name: "star-filled" } }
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
            if !panel { h1 { {t("Очередь")} } }
            div { class: "tabs queue-tabs", "aria-label": t("Прослушивание"),
                for (value, label) in [(false, t("Далее")), (true, t("История"))] {
                    button { "aria-pressed": (history == value).to_string(), onclick: move |_| ui.update(|p| p.show_history = value), "{label}" }
                }
            }
            if panel {
                IconButton { icon: "close", label: t("Закрыть очередь"), action: move |_| ui.update(Player::toggle_queue_panel) }
            }
        }
        div { class: "queue-heading",
            h2 { if history { {t("История")} } else { {t("На очереди")} } }
            if !history && remaining > 0 && player.settings.extensions.queue_time {
                span { class: "queue-length", title: t("Суммарная длительность следующих треков"),
                    "{tracks.len()} · {time_text(remaining)}"
                }
            }
            if !history && !tracks.is_empty() {
                button { class: "queue-clear", onclick: move |_| ui.update(|p| {
                    if p.settings.confirm_queue { p.confirmation = Some(Confirmation::ClearQueue); }
                    else { p.clear_queue(); }
                }), {t("Очистить")} }
            }
        }
        if tracks.is_empty() {
            p { class: "empty", if history { {t("В истории пока нет треков.")} } else { {t("Добавьте треки, чтобы продолжить прослушивание.")} } }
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
        aside { class: "listen-panel", class: if lyrics { "lyrics-panel" }, "aria-label": if lyrics { t("Текст песни") } else { t("Очередь") },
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
    let options = &player.settings.extensions.lyric_stage_options;
    let artwork = options.artwork == crate::model::LyricStageArtwork::Left;
    let poster = options.artwork == crate::model::LyricStageArtwork::Poster;
    let controls = options.controls;
    let buttons = controls == crate::model::LyricStageControls::Buttons;
    let progress = controls == crate::model::LyricStageControls::Progress;
    let backdrop = StageBackdrop::of(&player);
    let has_backdrop = backdrop.is_some();
    // The song that plays after this one: radio picks its own, so it has none to show.
    let next = (options.up_next && player.radio.is_none())
        .then(|| player.settings.queue.upcoming.first())
        .flatten();
    let now = options.now_playing.then_some(track).flatten();
    rsx! {
        main { class: "lyrics-stage", "aria-label": t("Текст на весь экран"),
            "data-artwork": if artwork { "left" } else if poster { "poster" } else { "hidden" },
            "data-background": if has_backdrop { "artwork" } else { "theme" },
            "data-controls": match controls {
                crate::model::LyricStageControls::Buttons => "buttons",
                crate::model::LyricStageControls::Progress => "progress",
                crate::model::LyricStageControls::Hidden => "hidden",
            },
            "data-next": next.is_some().to_string(),
            if let Some(backdrop) = backdrop {
                super::lyric_sync::LyricsBackdrop { mode: backdrop.mode, art: track.and_then(|track| track.art.clone()),
                    artist: backdrop.artist, animated: backdrop.animated, blur: backdrop.blur, fps: backdrop.fps,
                    grain: backdrop.grain, poster: poster.then(|| track.and_then(|track| track.art.clone())).flatten() }
            }
            // Over the artwork background the shader draws the poster; over the theme's colour
            // it is a picture whose edge a gradient fades into that colour.
            if poster && !has_backdrop {
                div { class: "lyrics-stage-poster", "aria-hidden": "true",
                    Cover { art: track.and_then(|track| track.art.clone()), pixels: 1200, eager: true }
                    div { class: "lyrics-stage-poster-fade" }
                }
            }
            super::controls::WindowDrag { class: "lyrics-window-drag" }
            if artwork {
                div { class: "lyrics-stage-cover",
                    div { class: "lyrics-stage-stack",
                        Cover { art: track.and_then(|track| track.art.clone()), pixels: 720, eager: true }
                        if buttons { super::controls::PlayerControls {} }
                    }
                }
            }
            section { class: "lyrics-stage-lines", LyricsPanel { stage: true } }
            if now.is_some() || (!artwork && buttons) || progress {
                div { class: "lyrics-stage-now",
                    if let Some(track) = now {
                        div { class: "lyrics-stage-title",
                            h1 { title: "{track.title}", "{track.title}" }
                            p { class: "subtle", title: "{track.artist}", "{track.artist}"
                                super::release_date::ReleaseDate { placement: super::release_date::Placement::Lyrics }
                            }
                        }
                    }
                    if progress {
                        super::controls::NowProgress {}
                    } else if !artwork && buttons {
                        // Without the artwork column, the controls sit under the title.
                        super::controls::PlayerControls {}
                    }
                }
            }
            if let Some(next) = next {
                button { class: "lyrics-stage-next", "aria-label": tf("Далее — {}. Включить", &[&next.title]),
                    onclick: move |_| ui.update(|player| player.next(false)),
                    Cover { art: next.art.clone(), pixels: 96, class: "lyrics-stage-next-art" }
                    div { class: "lyrics-stage-next-copy",
                        span { class: "lyrics-stage-next-label", {t("Далее")} }
                        strong { title: "{next.title}", "{next.title}" }
                        span { class: "lyrics-stage-next-artist", title: "{next.artist}", "{next.artist}" }
                    }
                }
            }
        }
    }
}

/// The blurred artwork behind the whole full-screen lyrics, when it has one.
struct StageBackdrop {
    mode: crate::model::LyricsBackground,
    artist: Option<String>,
    animated: bool,
    blur: f64,
    fps: u8,
    grain: bool,
}

impl StageBackdrop {
    fn of(player: &Player) -> Option<Self> {
        use crate::model::{LyricStageBackground, LyricsBackground};
        let settings = &player.settings;
        if settings.extensions.lyric_stage_options.background != LyricStageBackground::Artwork {
            return None;
        }
        let animate = settings.animations && super::shell::system_animations_enabled();
        let grain = settings.extensions.lyric_stage_options.grain;
        if settings.extensions.lyrics_style != LyricsStyle::Spicy {
            return Some(Self { mode: LyricsBackground::Dynamic, artist: None, animated: animate, blur: 0.0, fps: 30, grain });
        }
        // Spicy Lyrics keeps its own choice of background, now under the whole stage.
        let spicy = &settings.extensions.spicy_lyrics;
        // Only the artwork modes are painted by the native backdrop (and with it the poster);
        // the cover colours and «none» leave the stage to CSS, where the poster is a picture.
        if !spicy.artwork_background
            || !matches!(spicy.background, LyricsBackground::Dynamic | LyricsBackground::Artist | LyricsBackground::Cover)
        {
            return None;
        }
        let track = settings.queue.current.as_ref();
        let artist = track.and_then(|track| {
            player
                .collection
                .as_ref()
                .filter(|item| item.kind == "artists" && item.name.eq_ignore_ascii_case(&track.artist))
                .and_then(|item| item.art.clone())
        });
        Some(Self {
            mode: spicy.background,
            artist,
            animated: animate && spicy.animate_background,
            blur: spicy.background_blur.clamp(0.0, 67.0),
            fps: spicy.frame_rate,
            grain,
        })
    }
}

#[component]
fn LyricsPanel(#[props(default)] stage: bool) -> Element {
    use super::lyric_sync::{
        Attribution, LineOptions, LyricsBackdrop, SCROLL_ID, SharedLyrics, TimedLines,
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
        t("Вернуть боковую панель")
    } else {
        t("Развернуть текст песни")
    };
    let size = player.settings.lyrics_size;
    let spicy = player.settings.extensions.lyrics_style == LyricsStyle::Spicy;
    let options_label = if spicy {
        t("Настройки Spicy Lyrics")
    } else {
        t("Настройки текста на весь экран")
    };
    let options = &player.settings.extensions.spicy_lyrics;
    let options_open = player.lyrics_options;
    let seekable = player.playable() && track.as_ref().is_some_and(Track::playable);
    let timed = player.lyrics.as_ref().is_some_and(|result| {
        matches!(
            result.as_deref().map(|lyrics| &lyrics.content),
            Ok(LyricsContent::Timed(_))
        )
    });
    let track_offset = track
        .as_ref()
        .and_then(|track| options.track_offsets.get(&format!("{}/{}", track.store, track.id)))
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
        simple: options.simple,
        minimal: stage && spicy && options.minimal,
        blur: !stage || player.settings.extensions.lyric_stage_options.blur_lines,
        font_size: if stage {
            (size * if spicy { 1.65 } else { 1.38 }).clamp(21.0, 56.0)
        } else {
            size
        },
    };
    rsx! {
        // The stage draws its background under the whole window (`LyricsStage`).
        if spicy && !stage {
            LyricsBackdrop { mode: background, art, artist, animated: animate && options.animate_background,
                blur: options.background_blur.clamp(0.0, 67.0), fps: options.frame_rate }
        }
        header { class: if stage { "lyrics-stage-actions" } else { "lyrics-head" },
          if !stage {
            if let Some(track) = track.as_ref() {
                Cover { art: track.art.clone(), pixels: 96, class: "lyric-art" }
                div { class: "lyrics-track",
                    h2 { title: "{track.title}", "{track.title}" }
                    if player.has_catalog() && !track.artist.trim().is_empty() {
                        button { class: "artist-link", title: tf("Открыть артиста — {}", &[&track.artist]),
                            onclick: {
                                let track = track.clone();
                                move |_| ui.update(|p| p.open_artist_for(&track))
                            }, "{track.artist}" }
                    } else { span { "{track.artist}" } }
                }
            } else {
                h2 { {t("Текст песни")} }
            }
          }
            div { class: "lyrics-actions",
                if spicy || stage {
                    // The settings open in a window of their own, by category.
                    div { class: "lyrics-options", "data-open": options_open.to_string(),
                        IconButton { icon: "settings", label: options_label, active: options_open,
                            action: move |_| ui.update(|p| p.lyrics_options = true)
                        }
                    }
                }
                if player.settings.extensions.lyric_stage {
                    IconButton { icon: stage_icon, label: stage_label,
                        action: move |_| ui.update(|p| p.lyrics_stage = !p.lyrics_stage)
                    }
                }
                IconButton { icon: "close", label: t("Закрыть текст песни"), action: move |_| ui.update(Player::toggle_lyrics) }
            }
        }
        div { id: SCROLL_ID, class: "lyric-scroll", "data-timed": timed.to_string(), tabindex: "0", "aria-label": t("Строки песни"),
          if track.is_none() {
            p { class: "empty", {t("Выберите песню.")} }
          } else {
            match &player.lyrics {
                None => rsx! { Loading { label: t("Загружаем текст…") } },
                Some(Err(error)) => rsx! {
                    p { class: "empty", "{error.label()}" }
                    button { class: "button", onclick: move |_| ui.update(Player::refresh_lyrics), {t("Повторить")} }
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
                        LyricsContent::Instrumental => rsx! { p { class: "empty", {t("Инструментальный трек")} } },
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
