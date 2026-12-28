//! Artist pages: the library's artist browser, the hero, listeners and highlights.

use super::*;

#[component]
pub(super) fn ArtistListRow(item: Collection, selected: bool) -> Element {
    let ui = use_context::<Ui>();
    let menu = super::super::controls::use_menu_scope();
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
pub(super) fn ArtistBrowser() -> Element {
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
                                        None => super::super::search::open(ui, &search),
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

pub(super) fn is_artist(item: &Collection) -> bool {
    matches!(item.kind.as_str(), "artists" | "library-artists")
}

#[component]
pub(super) fn ArtistHero(item: Collection, tracks: Vec<Track>) -> Element {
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
    let square = item.small_art && !item.wide_art && !(player.settings.motion_artwork && super::super::motion_allowed(&player.settings) && item.motion_wide.is_some());
    let art_class = if item.wide_art {
        "artist-portrait wide"
    } else if square {
        "artist-portrait square"
    } else {
        "artist-portrait"
    };
    let motion = (player.settings.motion_artwork && super::super::motion_allowed(&player.settings))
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
    let block_id = if item.kind == "artists" { item.id.clone() } else { item.artist_id.clone().unwrap_or_default() };
    let block_name = item.name.clone();
    let blocked = player.settings.blocked_artists.iter().any(|a| a.matches(&block_id, &block_name));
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
                    button { onclick: move |_| ui.update(|p| p.toggle_block(&block_id, &block_name)),
                        if blocked { {t("Разблокировать артиста")} } else { {t("Заблокировать артиста")} }
                    }
                    if links { hr {} }
                    if catalog {
                        button { onclick: move |_| super::super::search::open(ui, &search), {t("Найти в Apple Music")} }
                    }
                    if let Some(url) = menu_link {
                        super::super::controls::Submenu { label: t("Поделиться"),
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
                    super::super::controls::FavoriteButton { class: "artist-favorite", target: favorite_target }
                }
            }
        }
    }
}

#[component]
pub(super) fn ArtistListeners() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let mode = player.settings.extensions.artist_listeners;
    let cached = player.artist_data.get(&Provider::Spotify).is_some_and(|info| info.cache_lifetime.is_zero());
    let count = |provider: Provider| {
        player.artist_data.get(&provider).and_then(|info| info.monthly_listeners)
    };
    if mode == ArtistListenersSource::BothSum
        && let (Some(yandex), Some(spotify)) = (count(Provider::Yandex), count(Provider::Spotify))
    {
        return listener_count(
            u128::from(yandex) + u128::from(spotify),
            if cached { t("Яндекс Музыка + Spotify (из кэша)") } else { t("Яндекс Музыка + Spotify") },
            Some(t("Один человек может учитываться в обоих сервисах.")),
        );
    }
    rsx! {
        for provider in Provider::ALL {
            if provider.enabled(mode) && let Some(count) = count(provider) {
                {listener_count(u128::from(count), if cached && provider == Provider::Spotify {
                    t("Spotify (из кэша)")
                } else { provider.label() }, None)}
            }
        }
    }
}

pub(super) fn listener_count(count: u128, source: &str, hint: Option<&str>) -> Element {
    let count = u64::try_from(count).unwrap_or(u64::MAX);
    // Russian keeps «слушателей» for every number, as Apple Music does.
    let text = tnf(count, "{n} слушателей в месяц · {}", &[&source]);
    rsx! {
        p { class: "artist-monthly-listeners", title: hint, "{text}" }
    }
}

pub(super) fn upcoming_release(release: &crate::yandex::Upcoming) -> Element {
    let date = localized_release_date(&release.date);
    rsx! {
        div { class: "artist-release-layout",
            if let Some(cover) = release.cover.as_deref() {
                span { class: "cover",
                    img { key: "{cover}", src: super::super::media::source("art", cover, 400), alt: "", loading: "lazy", referrerpolicy: "no-referrer" }
                }
            }
            div { class: "artist-release-copy",
                strong { "{release.title}" }
                if let Some(date) = date { time { datetime: "{release.date}", {tf("Выйдет {}", &[&date])} } }
            }
        }
    }
}

pub(in crate::desktop) fn copy_music_link(ui: Ui, url: String) {
    dioxus::core::spawn_forever(async move {
        let copied = tokio::task::spawn_blocking(move || {
            crate::desktop::clipboard().and_then(|mut clipboard| clipboard.set_text(url))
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
pub(super) fn ArtistHighlights(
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
    let order = LibraryOrder::from_tracks(tracks);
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
                        for (index, track) in order.iter().take(ARTIST_TOP_SONGS).enumerate() {
                            ArtistTopTrack { key: "{index}-{track.id}", track: track.clone(), order: order.clone(), index }
                        }
                    }
                }
            }
        }
    }
}

/// Rows of the top-songs grid before it continues in the second column.
pub(super) const ARTIST_TOP_ROWS: usize = 3;

/// Top songs the artist page shows, two columns of three; the section link opens the full list.
pub(super) const ARTIST_TOP_SONGS: usize = 2 * ARTIST_TOP_ROWS;

pub(super) const ARTIST_TOP_GRID: &str = "artist-top-songs";

#[component]
pub(super) fn ArtistTopTrack(track: Track, order: LibraryOrder, index: usize) -> Element {
    let ui = use_context::<Ui>();
    let menu = super::super::controls::use_menu_scope();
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
    let play = order.clone();
    rsx! {
        div { class: "artist-track", role: "listitem", onmousedown: menu.on_context_down(ui), oncontextmenu: menu.on_context(ui), "data-active": active.to_string(),
            button { class: "artist-track-play", disabled: !enabled, "aria-label": "{label} — {track.title}",
                onclick: move |_| ui.transport(|p| {
                    if active && matches!(p.state.status, Playback::Playing | Playback::Paused | Playback::Buffering) {
                        p.toggle();
                    } else {
                        p.play_library_from(play.iter(), index);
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
                TrackMenu { track: track.clone(), library: Some((order, index)) }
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
pub(super) fn NameLogo(logo: String, name: String) -> Element {
    let mut failed = use_signal(|| false);
    if failed() {
        return rsx! { h1 { title: "{name}", "{name}" } };
    }
    rsx! {
        h1 { class: "artist-name-logo", title: "{name}",
            img { src: super::super::media::source("art", &logo, 1200), alt: "{name}", decoding: "async", draggable: "false",
                onerror: move |_| failed.set(true),
            }
        }
    }
}

#[component]
pub(in crate::desktop) fn ArtistInfo() -> Element {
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
