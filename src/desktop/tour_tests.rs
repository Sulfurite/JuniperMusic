// A screenshot tour of the app for visual review: every page at the top, at chosen scroll
// offsets and at its very end, hovered cards, the lyrics (side panel and stage, Spicy and
// Beautiful) at several playback positions, the scrollers of the side panel and the artist
// browser, and the mini player, all with artwork, at 1472x900 and 900x700, with the Black Cosmic
// Sky on (the sky itself is a GPU painter, so the CPU shots show its layout only), plain dark
// and light:
//   JUNIPER_SNAPSHOTS=<folder> cargo test --locked --bin juniper-music -- --ignored tour_snapshots
// Names: `<area>-<state>-<w>x<h>[-sky|-light].png`; `<folder>/index.txt` lists what each shows.
// A route or selector that is missing is skipped with a note. Included into `stress::whole_app::tour`.
use super::*;
use crate::model::{LyricStageArtwork, LyricStageBackground};
use std::io::Write as _;

const ART: &str = "https://is1-ssl.mzstatic.com/image/thumb/Music/v4/a/b/{n}/{w}x{h}bb.jpg";
const SIZES: [[u32; 2]; 2] = [[1472, 900], [900, 700]];
const ROW_CARD: &str = ".cards[data-one-row=\"true\"] .music-card";

/// How the window looks: the user's own (dark with the starfield), plain dark, or light.
#[derive(Clone, Copy, PartialEq)]
enum Look {
    Sky,
    Dark,
    Light,
}

impl Look {
    fn suffix(self) -> &'static str {
        match self {
            Self::Sky => "-sky",
            Self::Dark => "",
            Self::Light => "-light",
        }
    }
}

fn art(n: u32) -> Option<String> {
    Some(ART.replace("{n}", &(n % 12).to_string()))
}

fn covers(kind: &str, from: u32, count: u32) -> Vec<Collection> {
    (from..from + count)
        .map(|n| {
            let mut item = collection_item(n, kind);
            item.art = art(n);
            item
        })
        .collect()
}

fn songs(from: u32, count: u32) -> Vec<Track> {
    (from..from + count)
        .map(|n| {
            let mut song = track(n, &format!("Песня {n} — 曲 {n}"));
            song.art = art(n);
            song.duration = 150_000 + u64::from(n) * 7_000;
            song
        })
        .collect()
}

fn group(title: &str, tracks: Vec<Track>, collections: Vec<Collection>) -> Group {
    Group { title: title.into(), tracks, collections }
}

fn with_collection(groups: Vec<Group>, kind: &str) -> Arc<Page> {
    let mut item = collection_item(1, kind);
    item.art = art(1);
    Arc::new(Page { groups, collection: Some(item) })
}

fn home() -> Arc<Page> {
    Arc::new(Page {
        groups: vec![
            group("Для вас", Vec::new(), covers("playlists", 100, 9)),
            group(View::Recent.title(), Vec::new(), covers("albums", 1, 12)),
            group("Лучшие песни", songs(1, 12), Vec::new()),
            group("Плейлисты для вас", Vec::new(), covers("playlists", 1, 12)),
            group("Новинки", Vec::new(), covers("albums", 21, 12)),
            group("Артисты", Vec::new(), covers("artists", 1, 12)),
            group("Хиты", Vec::new(), covers("albums", 41, 12)),
            group("Под настроение", Vec::new(), covers("playlists", 21, 12)),
        ],
        collection: None,
    })
}

fn browse() -> Arc<Page> {
    Arc::new(Page {
        groups: vec![
            group("Новая музыка", Vec::new(), covers("albums", 1, 12)),
            group("Лучшие плейлисты", Vec::new(), covers("playlists", 1, 12)),
            group("Жанры", Vec::new(), covers("playlists", 30, 12)),
            group("Чарты", Vec::new(), covers("albums", 50, 12)),
            group("Подборки редакции", Vec::new(), covers("playlists", 60, 9)),
        ],
        collection: None,
    })
}

fn album(kind: &str) -> Arc<Page> {
    with_collection(
        vec![
            group("Песни", songs(1, 16), Vec::new()),
            group("Ещё от Земфира", Vec::new(), covers("albums", 2, 12)),
            group("Вам может понравиться", Vec::new(), covers("albums", 30, 12)),
        ],
        kind,
    )
}

fn artist() -> Arc<Page> {
    with_collection(
        vec![
            group("Лучшие песни", songs(1, 10), Vec::new()),
            group("Последний релиз", Vec::new(), covers("albums", 9, 1)),
            group("Альбомы", Vec::new(), covers("albums", 1, 12)),
            group("Синглы и EP", Vec::new(), covers("albums", 21, 12)),
            group("Появляется на", Vec::new(), covers("albums", 41, 12)),
            group("Похожие артисты", Vec::new(), covers("artists", 2, 12)),
        ],
        "artists",
    )
}

fn songs_page() -> Arc<Page> {
    Arc::new(Page { groups: vec![group("Песни", songs(1, 40), Vec::new())], collection: None })
}

fn albums_page(kind: &str, count: u32) -> Arc<Page> {
    Arc::new(Page { groups: vec![group("Все", Vec::new(), covers(kind, 1, count))], collection: None })
}

fn search_results() -> Arc<Page> {
    Arc::new(Page {
        groups: vec![
            group("Лучший результат", Vec::new(), covers("artists", 1, 1)),
            group("Песни", songs(1, 12), Vec::new()),
            group("Альбомы", Vec::new(), covers("albums", 1, 12)),
            group("Артисты", Vec::new(), covers("artists", 2, 12)),
            group("Плейлисты", Vec::new(), covers("playlists", 1, 12)),
        ],
        collection: None,
    })
}

fn radio() -> Arc<Page> {
    use crate::radio::{LIVE_GROUP, PERSONAL_GROUP, RECENT_GROUP, Station};
    let station = |n: u32, name: &str, live: bool| Station {
        id: format!("ra.{n}"), store: "us".into(), name: name.into(), art: art(n), provider: String::new(), live, url: None,
        notes: live.then(|| "Новая музыка, которая важна.".into()),
    };
    let stations = |range: std::ops::Range<u32>, live: bool| {
        range.map(|n| station(n, &format!("Станция {n}"), live).collection()).collect::<Vec<_>>()
    };
    Arc::new(Page {
        groups: vec![
            group(LIVE_GROUP, Vec::new(), stations(1..4, true)),
            group(PERSONAL_GROUP, Vec::new(), stations(10..12, false)),
            group(RECENT_GROUP, Vec::new(), stations(20..30, false)),
        ],
        collection: None,
    })
}

/// A player with a song, artwork on it and in the queue, and a long queue.
fn tour_player(mini: Option<bool>) -> Player {
    let mut player = app_player();
    player.settings.language = crate::i18n::LanguageChoice::Russian;
    let mut current = track(1, "Огни большого города");
    current.artist = "Северное сияние".into();
    current.album = "Ночные улицы".into();
    current.art = art(3);
    current.duration = 245_000;
    player.settings.queue.current = Some(current);
    player.settings.queue.upcoming = (2..=30).map(|n| {
        let mut song = track(n, &format!("Далее {n}"));
        song.art = art(n);
        song
    }).collect();
    player.state.status = Playback::Playing;
    player.state.track_id = "1".into();
    player.state.position = 61_000;
    player.state.duration = 245_000;
    if let Some(expanded) = mini {
        player.settings.mini = true;
        player.mini_expanded = expanded;
    }
    player
}

fn set_look(doc: &mut Headless, ui: Ui, look: Look) {
    doc.update(|| ui.settings(|s| {
        s.appearance = if look == Look::Light { Theme::Light } else { Theme::Dark };
        s.extensions.cosmic_sky = look == Look::Sky;
        s.extensions.cosmic_motion = look == Look::Sky;
        s.extensions.lyric_stage = true;
    }));
}

fn open_tour(size: [u32; 2], look: Look, mini: Option<bool>) -> (Headless, Ui) {
    let (mut doc, ui) = open_with(tour_player(mini), size[0], size[1]);
    set_look(&mut doc, ui, look);
    doc.advance(1.0);
    (doc, ui)
}

/// Where the shots go, and the index of what each shows.
struct Shots {
    index: std::fs::File,
    count: usize,
}

impl Shots {
    fn new() -> Option<Self> {
        let folder = std::path::PathBuf::from(std::env::var_os("JUNIPER_SNAPSHOTS")?);
        std::fs::create_dir_all(&folder).ok()?;
        let index = std::fs::OpenOptions::new().create(true).append(true).open(folder.join("index.txt")).ok()?;
        Some(Self { index, count: 0 })
    }

    fn take(&mut self, doc: &mut Headless, name: &str, what: &str) {
        doc.advance(0.5);
        if doc.screenshot(name).is_some() {
            self.count += 1;
            let _ = writeln!(self.index, "{name}.png | {what}");
        } else {
            println!("tour: could not write {name}");
        }
    }
}

fn centre(doc: &Headless, selector: &str) -> Option<(f64, f64)> {
    doc.rect(selector).map(|rect| (rect.x + rect.width / 2.0, rect.y + rect.height / 2.0))
}

/// Opens `route` and swaps its page for `page` (with artwork), as the core would answer it.
fn visit(doc: &mut Headless, ui: Ui, route: Route, page: Option<Arc<Page>>) {
    go(doc, ui, route);
    doc.update(|| ui.update(|p| {
        if let Some(page) = &page {
            p.page = Some(Ok(page.clone()));
        }
        if let Some(collection) = p.collection.as_mut() {
            collection.art = art(1);
        }
    }));
    doc.advance(1.5);
}

/// The page at its top, at the offsets, and at its very end.
fn scrolled(shots: &mut Shots, doc: &mut Headless, scroller: &str, area: &str, tag: &str, offsets: &[f64]) {
    if doc.rect(scroller).is_none() {
        println!("tour: no {scroller} for {area}");
        return;
    }
    doc.scroll(scroller, 0.0, -100_000.0);
    shots.take(doc, &format!("{area}-top-{tag}"), &format!("{area} at the top"));
    let mut at = 0.0;
    for &offset in offsets {
        doc.scroll(scroller, 0.0, offset - at);
        at = offset;
        shots.take(doc, &format!("{area}-y{offset}-{tag}"), &format!("{area} scrolled {offset} px"));
    }
    doc.scroll(scroller, 0.0, 100_000.0);
    shots.take(doc, &format!("{area}-end-{tag}"), &format!("{area} scrolled to its very end (bottom padding)"));
    doc.scroll(scroller, 0.0, -100_000.0);
}

/// A page to visit: its name, route, the page the core answers and the scroll offsets to shoot.
type Stop<'a> = (&'a str, Route, Option<Arc<Page>>, &'a [f64]);

fn pages(shots: &mut Shots, size: [u32; 2], look: Look, full: bool) {
    let tag = format!("{}x{}{}", size[0], size[1], look.suffix());
    let (mut doc, ui) = open_tour(size, look, None);
    let routes: Vec<Stop> = vec![
        ("home", Route::View(View::ForYou), Some(home()), &[333.5, 700.25, 1100.75]),
        ("browse", Route::View(View::Browse), Some(browse()), &[]),
        ("album", Route::Collection("albums"), Some(album("albums")), &[]),
        ("playlist", Route::Collection("playlists"), Some(album("playlists")), &[]),
        ("artist", Route::Collection("artists"), Some(artist()), &[]),
        ("library-songs", Route::Tab(LibraryTab::Songs), Some(songs_page()), &[]),
        ("library-albums", Route::Tab(LibraryTab::Albums), Some(albums_page("albums", 40)), &[]),
        ("library-playlists", Route::Tab(LibraryTab::Playlists), Some(albums_page("playlists", 30)), &[]),
        ("favorites", Route::View(View::Favorites), Some(songs_page()), &[]),
        ("history", Route::View(View::Recent), Some(songs_page()), &[]),
        ("queue", Route::View(View::Queue), None, &[]),
        ("artist-songs", Route::View(View::ArtistSection(ArtistSection::TopSongs)), Some(songs_page()), &[]),
        ("artist-albums", Route::View(View::ArtistSection(ArtistSection::Albums)), Some(albums_page("albums", 40)), &[]),
    ];
    for (area, route, page, offsets) in routes {
        // Plain dark and light only for the pages that matter most.
        if !full && !["home", "album", "library-albums"].contains(&area) {
            continue;
        }
        visit(&mut doc, ui, route, page);
        scrolled(shots, &mut doc, ".content", area, &tag, if full { offsets } else { &[] });
    }
    if !full {
        return;
    }

    // The one-row shelf: a hovered card lifts (the sky turns Cosmic Motion on).
    visit(&mut doc, ui, Route::View(View::ForYou), Some(home()));
    doc.scroll(".content", 0.0, -100_000.0);
    let cards = doc.rects(ROW_CARD);
    if let (Some(first), Some(last)) = (cards.first(), cards.iter().rev().find(|card| card.y == cards[0].y)) {
        doc.hover(first.x + first.width / 2.0, first.y + first.height / 2.0);
        shots.take(&mut doc, &format!("home-hover-first-card-{tag}"), "home, first card of the first shelf hovered");
        doc.hover(last.x + last.width / 2.0, last.y + last.height / 2.0);
        shots.take(&mut doc, &format!("home-hover-last-card-{tag}"), "home, last visible card of the first shelf hovered");
    } else {
        println!("tour: no one-row shelf to hover");
    }
    doc.hover(2.0, 2.0);
    doc.scroll(".content", 0.0, 333.5);
    let cards = doc.rects(ROW_CARD);
    if let Some(card) = cards.iter().find(|card| card.y > 120.0 && card.y + card.height < f64::from(size[1]) - 100.0) {
        doc.hover(card.x + card.width / 2.0, card.y + card.height / 2.0);
        shots.take(&mut doc, &format!("home-y333.5-hover-card-{tag}"), "home scrolled 333.5 px, a shelf card hovered");
    }
    doc.hover(2.0, 2.0);
    // Hover in a taller shelf at the very end of the page.
    doc.scroll(".content", 0.0, 100_000.0);
    if let Some(card) = doc.rects(ROW_CARD).last() {
        doc.hover(card.x + card.width / 2.0, card.y + card.height / 2.0);
        shots.take(&mut doc, &format!("home-end-hover-card-{tag}"), "home at its end, a card of the last shelf hovered");
    }
    doc.hover(2.0, 2.0);

    // Radio.
    doc.update(|| ui.update(|p| p.open_radio()));
    doc.update(|| ui.update(|p| p.page = Some(Ok(radio()))));
    doc.advance(1.5);
    scrolled(shots, &mut doc, ".content", "radio", &tag, &[]);

    // Search results.
    go(&mut doc, ui, Route::View(View::Settings));
    doc.update(|| search::open(ui, "song"));
    doc.update(|| {
        let mut search = ui.search;
        let request = search.peek().current_request();
        search.write().receive(request, Ok(search_results()));
    });
    doc.advance(1.5);
    shots.take(&mut doc, &format!("search-top-{tag}"), "search results at the top");
    for selector in [".search-results", ".search-panel", ".search"] {
        if doc.rect(selector).is_some() {
            doc.scroll(selector, 0.0, 100_000.0);
            shots.take(&mut doc, &format!("search-end-{tag}"), &format!("search results scrolled to the end ({selector})"));
            break;
        }
    }
    doc.key(Key::Escape, Modifiers::empty());

    // Library artists: the list and the preview, each at its end.
    visit(&mut doc, ui, Route::Tab(LibraryTab::Artists), None);
    doc.update(|| ui.update(|p| p.library_artists = Some(albums_page("artists", 60))));
    doc.advance(1.5);
    if let Some((x, y)) = centre(&doc, ".artist-list-row > button") {
        doc.click(x, y);
        doc.update(|| ui.update(|p| p.page = Some(Ok(albums_page("albums", 40)))));
        doc.advance(1.5);
    }
    shots.take(&mut doc, &format!("artists-browser-top-{tag}"), "library artists: list and the selected artist's albums");
    if doc.rect(".artist-list").is_some() {
        doc.scroll(".artist-list", 0.0, 100_000.0);
        shots.take(&mut doc, &format!("artists-list-end-{tag}"), "artist list scrolled to its end");
        doc.scroll(".artist-list", 0.0, -100_000.0);
        doc.scroll(".artist-preview", 0.0, 100_000.0);
        shots.take(&mut doc, &format!("artists-preview-end-{tag}"), "artist preview scrolled to its end");
    } else {
        println!("tour: no artist browser");
    }

    // The queue panel (the listen panel) and its end.
    visit(&mut doc, ui, Route::View(View::ForYou), Some(home()));
    doc.update(|| ui.update(|p| p.queue_panel_open = true));
    doc.advance(1.0);
    shots.take(&mut doc, &format!("queue-panel-top-{tag}"), "queue panel beside home, top");
    if doc.rect(".listen-panel").is_some() {
        doc.scroll(".listen-panel", 0.0, 100_000.0);
        shots.take(&mut doc, &format!("queue-panel-end-{tag}"), "queue panel scrolled to its very end");
    } else {
        println!("tour: no listen panel");
    }
    doc.update(|| ui.update(|p| p.queue_panel_open = false));
}

fn tour_lyrics() -> Arc<Lyrics> {
    let sung = |time: u64, text: &str, step: u64| {
        let mut at = time;
        let words: Vec<Word> = text.split(' ').map(|piece| {
            let start = at;
            at += step;
            word(start, Some(at), &format!("{piece} "))
        }).collect();
        Line { time, end: Some(at), text: text.into(), words, ..Line::default() }
    };
    let back = |time: u64, text: &str| VocalGroup {
        time: Some(time),
        end: Some(time + 1_400),
        text: text.into(),
        words: vec![word(time, Some(time + 700), &format!("{} ", text.split(' ').next().unwrap_or(""))),
            word(time + 700, Some(time + 1_400), text.split(' ').nth(1).unwrap_or(""))],
        ..VocalGroup::default()
    };
    let mut lines = vec![
        sung(2_000, "Где-то над крышами гаснет закат", 380),
        sung(8_000, "Город включает огни", 380),
        sung(13_000, "Мы остаёмся здесь до самого утра пока не погаснут последние окна большого города и тихо звучит река", 330),
        sung(22_000, "Последние ноты реки", 380),
        sung(27_000, "Я помню каждое слово", 380),
        sung(33_000, "И если завтра начнётся с нуля", 380),
        sung(38_000, "Я снова найду тебя здесь", 380),
        sung(43_000, "Ночь не кончается, пока мы вдвоём", 380),
        sung(48_000, "Свет в окнах, как звёзды", 380),
        sung(53_000, "Дорога уходит за горизонт и дальше", 380),
        sung(58_000, "Мы услышим, как город дышит", 380),
        sung(63_000, "И это всё, что нужно", 380),
        sung(68_000, "Последняя строка песни", 380),
    ];
    lines[1].background = vec![back(8_900, "огни огни")];
    lines[6].background = vec![back(38_900, "здесь, здесь")];
    lines[3].opposite_aligned = true;
    lines[4].romanized = Some("Ya pomnyu kazhdoe slovo".into());
    lines[4].translated = Some("I remember every word".into());
    Arc::new(Lyrics::new(LyricsContent::Timed(lines), Provider::Lrclib))
}

fn at(doc: &mut Headless, ui: Ui, position: u64) {
    doc.update(|| ui.transport(|p| {
        let generation = p.generation;
        p.receive(Event::Playback(generation, state(Playback::Playing, position, 245_000)));
    }));
    doc.advance(1.0);
}

fn lyric_window(shots: &mut Shots, size: [u32; 2], look: Look, style: LyricsStyle, stage: bool, art_bg: bool, full: bool) {
    let name = match style {
        LyricsStyle::Spicy => "spicy",
        LyricsStyle::Beautiful => "beautiful",
        LyricsStyle::Plain => "plain",
    };
    let place = if stage { "stage" } else { "panel" };
    let tag = format!("{}x{}{}{}", size[0], size[1], if art_bg { "" } else { "-noart" }, look.suffix());
    let (mut doc, ui) = open_tour(size, look, None);
    doc.update(|| ui.settings(|s| {
        s.extensions.lyrics_style = style;
        s.extensions.spicy_lyrics.artwork_background = art_bg;
        s.extensions.lyric_stage_options.artwork = if art_bg { LyricStageArtwork::Left } else { LyricStageArtwork::Hidden };
        s.extensions.lyric_stage_options.background = if art_bg { LyricStageBackground::Artwork } else { LyricStageBackground::Theme };
    }));
    visit(&mut doc, ui, Route::View(View::ForYou), Some(home()));
    doc.update(|| ui.update(|p| {
        p.lyrics = Some(Ok(tour_lyrics()));
        p.lyrics_open = true;
        p.lyrics_stage = stage;
    }));
    let positions: &[(&str, u64)] = if full {
        &[("intro", 500), ("first-line", 3_200), ("background-vocal", 9_300), ("long-line", 16_500),
          ("opposite-line", 23_000), ("translated-line", 28_000), ("middle", 45_500), ("end", 69_800), ("after-end", 80_000)]
    } else {
        &[("first-line", 3_200), ("long-line", 16_500)]
    };
    let scroller = format!("#{}", crate::desktop::lyric_sync::SCROLL_ID);
    for (state, position) in positions {
        at(&mut doc, ui, *position);
        // The lyrics follow the sung line with a scroll, which headless needs a few frames for.
        doc.advance(1.0);
        shots.take(&mut doc, &format!("lyrics-{place}-{name}-{state}-{tag}"), &format!("{place} lyrics, {name} style, playback at {position} ms ({state}), artwork background {art_bg}"));
    }
    if full {
        // A seek: a click on a line far away.
        let rows = doc.rects(".lyric-row");
        if let Some(row) = rows.get(rows.len() / 2) {
            doc.click(row.x + row.width / 2.0, row.y + row.height / 2.0);
            doc.advance(1.0);
            shots.take(&mut doc, &format!("lyrics-{place}-{name}-after-click-seek-{tag}"), &format!("{place} lyrics, {name}, after a click on a middle line (a seek)"));
        } else {
            println!("tour: no .lyric-row to click");
        }
        // The lyrics scrolled to their very end, by hand (the bottom padding of the scroller).
        if doc.rect(&scroller).is_some() {
            doc.scroll(&scroller, 0.0, 100_000.0);
            shots.take(&mut doc, &format!("lyrics-{place}-{name}-scrolled-end-{tag}"), &format!("{place} lyrics, {name}, scroller pushed to its end"));
        }
    }
}

fn mini(shots: &mut Shots, look: Look) {
    for (expanded, size, what) in [(false, [520, 92], "mini"), (true, [520, 560], "mini-expanded")] {
        let (mut doc, _ui) = open_tour(size, look, Some(expanded));
        shots.take(&mut doc, &format!("{what}-{}x{}{}", size[0], size[1], look.suffix()), &format!("the mini player, expanded {expanded}"));
    }
}

#[test]
#[ignore = "writes PNG screenshots for visual review"]
fn tour_snapshots() {
    let Some(mut shots) = Shots::new() else {
        println!("tour: set JUNIPER_SNAPSHOTS=<folder>");
        return;
    };
    let runtime = runtime();
    let _runtime = runtime.enter();
    crate::i18n::set(crate::i18n::Language::Russian);
    // TOUR_AREAS=pages,lyrics,mini picks parts of the tour; TOUR_SIZES=900x700 picks sizes.
    let areas = std::env::var("TOUR_AREAS").unwrap_or_else(|_| "pages,lyrics,mini".into());
    let sizes = std::env::var("TOUR_SIZES").ok();
    let sizes: Vec<[u32; 2]> = SIZES.into_iter().filter(|[w, h]| sizes.as_ref().is_none_or(|list| list.contains(&format!("{w}x{h}")))).collect();
    if areas.contains("pages") {
        for &size in &sizes {
            pages(&mut shots, size, Look::Sky, true);
            for look in [Look::Dark, Look::Light] {
                pages(&mut shots, size, look, false);
            }
        }
    }
    if areas.contains("lyrics") {
        for &size in &sizes {
            for style in [LyricsStyle::Spicy, LyricsStyle::Beautiful] {
                for stage in [false, true] {
                    for art_bg in [true, false] {
                        lyric_window(&mut shots, size, Look::Sky, style, stage, art_bg, art_bg);
                    }
                    for look in [Look::Dark, Look::Light] {
                        lyric_window(&mut shots, size, look, style, stage, true, false);
                    }
                }
            }
            lyric_window(&mut shots, size, Look::Sky, LyricsStyle::Plain, false, true, false);
            lyric_window(&mut shots, size, Look::Sky, LyricsStyle::Plain, true, true, false);
        }
    }
    if areas.contains("mini") {
        for look in [Look::Sky, Look::Dark, Look::Light] {
            mini(&mut shots, look);
        }
    }
    println!("tour: {} screenshots", shots.count);
}
