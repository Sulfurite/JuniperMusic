// What the interface costs, headless, on pages about as full as Apple Music's. `perf_lyrics`
// prints the lyrics on their own: frames while words light up, a playback tick, a line change,
// a seek and the follow scroll, in the side panel and on the stage, in both styles.
// `perf_baseline` prints the rest: opening the app, going to pages, a frame of scrolling,
// hovering cards, a playback tick, a theme switch, and the size of each page. Build them
// optimised for numbers that mean something, e.g. `CARGO_PROFILE_TEST_OPT_LEVEL=2 cargo test
// --locked perf_ -- --ignored --nocapture --test-threads 1`. Included into
// `stress::whole_app::perf`.
use super::*;
use crate::catalog::{EDITORIAL, LATEST_RELEASE, MORE_BY, RECENTLY_PLAYED, TOP_RESULT, YOU_MIGHT_LIKE};
use crate::desktop::shell::PaintCount;
use std::time::{Duration, Instant};

const ART: &str = "https://is1-ssl.mzstatic.com/image/thumb/Music/v4/a/b/{n}/{w}x{h}bb.jpg";

/// One of 24 covers, as a page shows some covers more than once.
fn art(n: u32) -> Option<String> {
    Some(ART.replace("{n}", &(n % 24).to_string()))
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
            song
        })
        .collect()
}

fn group(title: &str, tracks: Vec<Track>, collections: Vec<Collection>) -> Group {
    Group { title: title.into(), tracks, collections }
}

/// Home: editorial picks, recently played, songs and eight shelves of covers.
fn home() -> Arc<Page> {
    let mut picks = covers("playlists", 100, 6);
    for item in &mut picks {
        item.editorial_summary = Some("Лучшие песни недели, собранные редакцией · 編集部のおすすめ".into());
    }
    Arc::new(Page {
        groups: vec![
            group(EDITORIAL, Vec::new(), picks),
            group(RECENTLY_PLAYED, Vec::new(), covers("albums", 1, 20)),
            group("Лучшие песни", songs(1, 20), Vec::new()),
            group("Плейлисты для вас", Vec::new(), covers("playlists", 1, 20)),
            group("Новинки", Vec::new(), covers("albums", 21, 20)),
            group("Станции", Vec::new(), covers("stations", 1, 12)),
            group("Артисты", Vec::new(), covers("artists", 1, 12)),
            group("Хиты", Vec::new(), covers("albums", 41, 20)),
            group("Под настроение", Vec::new(), covers("playlists", 21, 20)),
            group("Новые песни", songs(21, 20), Vec::new()),
        ],
        collection: None,
    })
}

fn album_item() -> Collection {
    let mut item = collection_item(1, "albums");
    item.art = art(1);
    item
}

fn artist_item() -> Collection {
    let mut item = collection_item(1, "artists");
    item.art = art(2);
    item
}

/// An album of sixteen songs with two shelves under it.
fn album() -> Arc<Page> {
    Arc::new(Page {
        groups: vec![
            group("Песни", songs(1, 16), Vec::new()),
            group(&format!("{MORE_BY}Земфира"), Vec::new(), covers("albums", 2, 12)),
            group(YOU_MIGHT_LIKE, Vec::new(), covers("albums", 30, 12)),
        ],
        collection: Some(album_item()),
    })
}

/// An artist with top songs, a latest release and five shelves.
fn artist() -> Arc<Page> {
    Arc::new(Page {
        groups: vec![
            group(ArtistSection::TopSongs.title(), songs(1, 20), Vec::new()),
            group(LATEST_RELEASE, Vec::new(), covers("albums", 9, 1)),
            group(ArtistSection::Albums.title(), Vec::new(), covers("albums", 1, 20)),
            group(ArtistSection::Singles.title(), Vec::new(), covers("albums", 21, 20)),
            group(ArtistSection::AppearsOn.title(), Vec::new(), covers("albums", 41, 12)),
            group(ArtistSection::SimilarArtists.title(), Vec::new(), covers("artists", 2, 12)),
        ],
        collection: Some(artist_item()),
    })
}

fn search_results() -> Arc<Page> {
    Arc::new(Page {
        groups: vec![
            group(TOP_RESULT, Vec::new(), covers("artists", 1, 1)),
            group("Песни", songs(1, 20), Vec::new()),
            group("Альбомы", Vec::new(), covers("albums", 1, 12)),
            group("Артисты", Vec::new(), covers("artists", 2, 8)),
            group("Плейлисты", Vec::new(), covers("playlists", 1, 8)),
        ],
        collection: None,
    })
}

/// Forty lines of six words each, a line every four seconds.
fn lyrics() -> Arc<Lyrics> {
    let lines = (0..40u64)
        .map(|index| {
            let time = 2_000 + index * 4_000;
            let words = (0..6u64)
                .map(|n| word(time + n * 500, Some(time + n * 500 + 450), &format!("слово{n} ")))
                .collect();
            Line {
                time,
                end: Some(time + 3_000),
                text: "слово0 слово1 слово2 слово3 слово4 слово5".into(),
                words,
                ..Line::default()
            }
        })
        .collect();
    Arc::new(Lyrics::new(LyricsContent::Timed(lines), Provider::Lrclib))
}

/// Opens `target` (home for `None`) and answers it with a fresh copy of `page`, as the core
/// would: the page cache shows the last copy at once, the answer replaces it.
fn visit(doc: &mut Headless, ui: Ui, target: Option<Collection>, page: &Arc<Page>) {
    let fresh = Arc::new((**page).clone());
    doc.update(|| ui.update(|player| match target {
        Some(item) => player.open_collection(item),
        None => player.navigate(View::ForYou),
    }));
    doc.update(|| ui.update(|player| {
        let request = player.request;
        player.receive(Event::Page(request, Ok(fresh)));
    }));
}

fn playing(doc: &mut Headless, ui: Ui, position: u64) {
    doc.update(|| {
        ui.transport(|p| {
            let generation = p.generation;
            p.receive(Event::Playback(generation, state(Playback::Playing, position, 240_000)));
        })
    });
}

fn open_stage(doc: &mut Headless, ui: Ui, open: bool) {
    doc.update(|| {
        ui.update(|p| {
            p.lyrics_open = open;
            p.lyrics_stage = open;
        })
    });
}

fn millis(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

/// Median and fastest of `samples`, in milliseconds.
fn summary(mut samples: Vec<Duration>) -> (f64, f64) {
    samples.sort_unstable();
    (millis(samples[samples.len() / 2]), millis(samples[0]))
}

fn report(label: &str, samples: Vec<Duration>, note: &str) {
    let runs = samples.len();
    let (median, fastest) = summary(samples);
    eprintln!("{label:<34} {median:>9.3} {fastest:>9.3} {runs:>5}  {note}");
}

/// Times `step` `runs` times after one run that is not counted.
fn time(runs: usize, mut step: impl FnMut(usize) -> Duration) -> Vec<Duration> {
    step(usize::MAX);
    (0..runs).map(step).collect()
}

fn timed(action: impl FnOnce()) -> Duration {
    let started = Instant::now();
    action();
    started.elapsed()
}

fn painted(doc: &Headless) -> (Duration, PaintCount) {
    let started = Instant::now();
    let count = doc.paint();
    (started.elapsed(), count)
}

/// Word-synced lyrics as `lyrics_stage_tests.rs` builds them: forty lines, one every four
/// seconds, of six words sung 240 ms each, every third line long enough to wrap.
fn synced_lyrics() -> Arc<Lyrics> {
    let lines = (0..40u64)
        .map(|index| {
            let time = line_start(index);
            let count = if index % 3 == 2 { 14 } else { 6 };
            let words: Vec<Word> = (0..count)
                .map(|n| word(time + n * 250, Some(time + n * 250 + 240), &format!("слово{n} ")))
                .collect();
            let text = words.iter().map(|word| word.text.as_str()).collect::<String>();
            Line { time, end: Some(time + count * 250), text: text.trim_end().into(), words, ..Line::default() }
        })
        .collect();
    Arc::new(Lyrics::new(LyricsContent::Timed(lines), Provider::Lrclib))
}

/// Where line `index` starts.
fn line_start(index: u64) -> u64 {
    2_000 + index * 4_000
}

/// The app with word-synced lyrics in `style`, on the stage or in the side panel, playing,
/// with the artwork background on (the default) and its picture provided, so nothing is
/// fetched.
fn lyrics_app(style: LyricsStyle, stage: bool) -> (Headless, Ui) {
    let mut player = player();
    if let Some(current) = player.settings.queue.current.as_mut() {
        current.art = art(3);
    }
    player.lyrics = Some(Ok(synced_lyrics()));
    let (mut doc, ui) = open_with(player, 1280, 800);
    doc.serve_artwork(false);
    doc.update(|| provide_context(Arc::new(Headless::photo(96))));
    doc.update(|| ui.settings(|s| {
        s.extensions.lyric_stage = true;
        s.extensions.lyrics_style = style;
    }));
    doc.update(|| ui.update(|p| {
        p.lyrics_open = true;
        p.lyrics_stage = stage;
    }));
    playing(&mut doc, ui, line_start(1));
    (doc, ui)
}

/// Lets `wait` of real time pass, so the lyrics clock and its timers move on, then times what
/// the next frame costs before the GPU: Dioxus, style and layout, and building the scene.
fn lyric_frame(doc: &mut Headless, runtime: &tokio::runtime::Runtime, wait: Duration) -> Duration {
    runtime.block_on(tokio::time::sleep(wait));
    timed(|| {
        doc.settle();
        doc.paint();
    })
}

const FRAME: Duration = Duration::from_micros(16_667);

/// What the lyrics cost while they play: `perf_lyrics` prints a frame while words light up, an
/// engine report, a line change, a seek and a frame of the follow scroll, for the side panel
/// and the stage in the Spicy and the Beautiful styles. (Spicy draws its words with a GPU
/// painter, which headless windows do not run: `lyric_sync::gpu` times it on its own.)
#[test]
#[ignore = "prints timings"]
fn perf_lyrics() {
    let runtime = runtime();
    let _runtime = runtime.enter();
    eprintln!("{:<44} {:>9} {:>9} {:>5}  notes", "lyrics scenario (ms)", "median", "worst", "runs");
    let row = |label: &str, mut samples: Vec<Duration>, note: &str| {
        samples.sort_unstable();
        let runs = samples.len();
        eprintln!("{label:<44} {:>9.3} {:>9.3} {runs:>5}  {note}", millis(samples[runs / 2]), millis(samples[runs - 1]));
    };
    let scroller = format!("#{}", crate::desktop::lyric_sync::SCROLL_ID);
    for style in [LyricsStyle::Spicy, LyricsStyle::Beautiful] {
        for stage in [false, true] {
            let name = format!("{} {}", if style == LyricsStyle::Spicy { "spicy" } else { "beautiful" }, if stage { "stage" } else { "panel" });
            let (mut doc, ui) = lyrics_app(style, stage);
            for _ in 0..10 {
                lyric_frame(&mut doc, &runtime, FRAME);
            }
            let count = doc.paint();
            // Frames while the words of a line light up.
            let frames = (0..90).map(|_| lyric_frame(&mut doc, &runtime, FRAME)).collect::<Vec<_>>();
            row(&format!("{name}: frame, words lighting"), frames, &format!("{} nodes, {} paint commands", doc.node_count(), count.commands()));
            // The engine's position report, five a second.
            let mut position = line_start(5) + 500;
            playing(&mut doc, ui, position);
            let ticks = (0..40).map(|_| {
                position += 200;
                runtime.block_on(tokio::time::sleep(FRAME));
                timed(|| {
                    playing(&mut doc, ui, position);
                    doc.paint();
                })
            }).collect::<Vec<_>>();
            row(&format!("{name}: playback tick"), ticks, "update + settle + paint");
            // The frame that crosses into the next line, reached by playing on.
            let changes = (0..12u64).map(|index| {
                playing(&mut doc, ui, line_start(10 + index * 2) - 120);
                for _ in 0..3 {
                    lyric_frame(&mut doc, &runtime, FRAME);
                }
                // About 100 ms of frames around the boundary: the line change is the dearest.
                (0..6).map(|_| lyric_frame(&mut doc, &runtime, FRAME)).max().unwrap()
            }).collect::<Vec<_>>();
            row(&format!("{name}: line change frame"), changes, "dearest frame at the boundary");
            // A seek to a line far away: the report and the frame after it.
            let seeks = (0..12u64).map(|index| {
                let target = line_start(if index % 2 == 0 { 34 } else { 4 }) + 700;
                runtime.block_on(tokio::time::sleep(FRAME));
                timed(|| {
                    playing(&mut doc, ui, target);
                    doc.paint();
                }) + lyric_frame(&mut doc, &runtime, FRAME)
            }).collect::<Vec<_>>();
            row(&format!("{name}: seek"), seeks, "report + next frame");
            // The follow scroll: eased steps to the next line.
            let scrolls = (0..60).map(|run| {
                let step = if run % 30 < 15 { -9.0 } else { 9.0 };
                timed(|| {
                    doc.scroll_frame(&scroller, step);
                    doc.paint();
                })
            }).collect::<Vec<_>>();
            row(&format!("{name}: follow-scroll frame"), scrolls, "scroll + resolve + paint");
            doc.screenshot(&format!("perf-lyrics-{}", name.replace(' ', "-")));
        }
    }
}

fn player() -> Player {
    let mut player = app_player();
    player.page = Some(Ok(home()));
    player.state.track_id = "1".into();
    player.state.duration = 240_000;
    player.state.status = Playback::Paused;
    player.lyrics = Some(Ok(lyrics()));
    player
}

#[test]
#[ignore = "prints timings"]
fn perf_baseline() {
    const RUNS: usize = 15;
    let runtime = runtime();
    let _runtime = runtime.enter();
    let size = [1280, 800];
    let [home_page, album_page, artist_page] = [home(), album(), artist()];
    eprintln!("{:<34} {:>9} {:>9} {:>5}  notes", "scenario (ms)", "median", "fastest", "runs");

    // Opening the app on a full home page.
    let samples = time(7, |_| {
        timed(|| {
            let (mut doc, ui) = open_with(player(), size[0], size[1]);
            doc.serve_artwork(false);
            visit(&mut doc, ui, None, &home_page);
        })
    });
    report("open app on home", samples, "");

    let (mut doc, ui) = open_with(player(), size[0], size[1]);
    doc.serve_artwork(false);
    visit(&mut doc, ui, None, &home_page);

    // Going to a page from home, and home from an album.
    for (label, item, page) in [("go to album", album_item(), &album_page), ("go to artist", artist_item(), &artist_page)] {
        let samples = time(RUNS, |_| {
            visit(&mut doc, ui, None, &home_page);
            timed(|| visit(&mut doc, ui, Some(item.clone()), page))
        });
        report(label, samples, "");
    }
    let samples = time(RUNS, |_| {
        visit(&mut doc, ui, Some(album_item()), &album_page);
        timed(|| visit(&mut doc, ui, None, &home_page))
    });
    report("go to home from album", samples, "");

    // Search: the window opens on a query and shows its results.
    let results = search_results();
    let samples = time(RUNS, |_| {
        let took = timed(|| {
            doc.update(|| search::open(ui, "song"));
            doc.update(|| {
                let mut search = ui.search;
                let request = search.peek().current_request();
                search.write().receive(request, Ok(results.clone()));
            });
        });
        doc.update(|| search::close(ui));
        took
    });
    report("open search with results", samples, "");

    // The lyrics stage over home.
    doc.update(|| ui.settings(|s| {
        s.extensions.lyric_stage = true;
        s.extensions.lyrics_style = LyricsStyle::Spicy;
    }));
    let samples = time(RUNS, |_| {
        let took = timed(|| open_stage(&mut doc, ui, true));
        open_stage(&mut doc, ui, false);
        took
    });
    report("open lyrics stage", samples, "");

    // What painting each page gives the GPU.
    let pages = [("home", None, &home_page), ("album", Some(album_item()), &album_page), ("artist", Some(artist_item()), &artist_page)];
    for (name, item, page) in &pages {
        visit(&mut doc, ui, item.clone(), page);
        let samples = time(RUNS, |_| painted(&doc).0);
        let count = doc.paint();
        report(&format!("paint {name}"), samples, &format!(
            "{} nodes, {} commands ({} fills, {} layers, {} glyph runs, {} glyphs)",
            doc.node_count(), count.commands(), count.fills, count.layers, count.glyph_runs, count.glyphs,
        ));
    }
    visit(&mut doc, ui, None, &home_page);
    open_stage(&mut doc, ui, true);
    let count = doc.paint();
    let samples = time(RUNS, |_| painted(&doc).0);
    report("paint lyrics stage", samples, &format!("{} nodes, {} commands, {} glyphs", doc.node_count(), count.commands(), count.glyphs));

    // Playback ticks: the engine reports the position five times a second.
    let mut position = 10_000;
    let samples = time(RUNS * 4, |_| {
        position += 200;
        timed(|| playing(&mut doc, ui, position))
    });
    report("playback tick, lyrics stage", samples, "update + settle");
    open_stage(&mut doc, ui, false);
    let samples = time(RUNS * 4, |_| {
        position += 200;
        timed(|| playing(&mut doc, ui, position))
    });
    report("playback tick, home", samples, "update + settle");
    let samples = time(RUNS * 4, |_| {
        position += 200;
        timed(|| {
            playing(&mut doc, ui, position);
            doc.paint();
        })
    });
    report("playback tick + paint, home", samples, "");

    // Nothing changed: what a frame costs before it paints.
    let samples = time(RUNS * 4, |_| timed(|| doc.resolve()));
    report("resolve, nothing changed", samples, "");

    // A frame of scrolling home: the scroll, style and layout, then the paint.
    let mut paint_samples = Vec::new();
    let samples = time(RUNS * 6, |run| {
        let step = if run % 20 < 10 { 60.0 } else { -60.0 };
        let took = timed(|| doc.scroll_frame("main.content", step));
        paint_samples.push(painted(&doc).0);
        took
    });
    report("scroll frame home: resolve", samples, "");
    report("scroll frame home: paint", paint_samples, "");

    // Hovering the cards of home one after another.
    doc.scroll_frame("main.content", -100_000.0);
    let cards = doc.rects(".card-tile").into_iter().filter(|rect| rect.y > 0.0 && rect.y + rect.height < f64::from(size[1])).collect::<Vec<_>>();
    assert!(cards.len() >= 4, "home shows cards: {}", cards.len());
    let mut paint_samples = Vec::new();
    let samples = time(RUNS * 4, |run| {
        let card = cards[run % cards.len()];
        let took = timed(|| doc.hover(card.x + card.width / 2.0, card.y + card.height / 3.0));
        paint_samples.push(painted(&doc).0);
        took
    });
    report("hover a card", samples, &format!("{} cards on screen", cards.len()));
    report("hover a card: paint", paint_samples, "");
    doc.hover(2.0, f64::from(size[1]) - 2.0);

    // Switching the theme with home open.
    let themes = [(Theme::Light, Palette::Default), (Theme::Dark, Palette::NordDark), (Theme::Dark, Palette::Default)];
    let samples = time(RUNS, |run| {
        let (theme, palette) = themes[run % themes.len()];
        timed(|| doc.update(|| ui.settings(|s| {
            s.appearance = theme;
            s.palette = palette;
        })))
    });
    report("switch theme on home", samples, "");

    // Pictures each page holds, served this time.
    doc.serve_artwork(true);
    for (name, item, page) in pages.iter().rev() {
        visit(&mut doc, ui, item.clone(), page);
        let (elements, pictures, bytes) = doc.picture_memory();
        eprintln!("pictures {name:<10} {elements} images, {pictures} pictures, {} KB, {} nodes", bytes / 1024, doc.node_count());
        doc.screenshot(&format!("perf-{name}"));
    }
}

/// A changed `data-*` attribute restyles what its selectors select under the element, though
/// blitz-dom now leaves that to Stylo's invalidation: the glass on puts the workspace under
/// the titlebar (`.app[data-glass="true"] > .workspace`), off gives it its own row again.
/// The snapshot of the old attributes once kept the HTML namespace, matched nothing, and the
/// workspace stayed under the titlebar.
#[test]
fn a_changed_attribute_restyles_what_it_selects() {
    let runtime = runtime();
    let _runtime = runtime.enter();
    let (mut doc, ui) = open_with(player(), 1280, 800);
    for glass in [true, false, true, false] {
        doc.update(|| ui.settings(|s| s.glass = glass));
        let workspace = doc.rect(".workspace").expect("the workspace is shown");
        let titlebar = doc.rect(".titlebar").expect("the titlebar is shown");
        let under = workspace.y < titlebar.y + titlebar.height - 0.5;
        assert_eq!(under, glass, "glass {glass}: workspace at {}, titlebar to {}", workspace.y, titlebar.y + titlebar.height);
    }
}

mod long_list {
    //! Manual regression gates. Run one per process, with --ignored --nocapture.
    use crate::desktop::{App, Ui, player::Player, plugins, shell::Headless};
    use crate::{
        catalog::{Collection, Group, Page},
        engine::{Connection, Event},
        model::{Settings, Track},
    };
    use dioxus::{
        dioxus_core::{ScopeId, consume_context_from_scope},
        prelude::{Key, Modifiers, ReadableExt},
    };
    use std::{sync::Arc, time::Instant};

    #[test]
    #[ignore = "5,000-track playlist, layout and interaction timing"]
    fn playlist_5000_frames() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _guard = runtime.enter();
        let item = Collection {
            id: "p.bench".into(),
            name: "Bench".into(),
            kind: "library-playlists".into(),
            store: "us".into(),
            can_edit: true,
            ..Default::default()
        };
        let n=std::env::var("JUNIPER_BENCH_ROWS").ok().and_then(|v|v.parse::<usize>().ok()).unwrap_or(5000);
        let tracks: Vec<_> = (1..=n)
            .map(|id| Track {
                id: id.to_string(),
                store: "us".into(),
                title: if id == n {
                    "ZX".to_owned()
                } else {
                    format!("Song {id:04}")
                },
                artist: "Artist".into(),
                album: "Album".into(),
                duration: 120000,
                ..Default::default()
            })
            .collect();
        let mut p = Player::from_settings(Settings::default(), Default::default(), None);
        p.settings.discord_enabled = false;
        p.settings.queue.current = Some(tracks[31].clone());
        p.connection = Connection::Ready {
            store: Some("us".into()),
            aac: true,
            embedded_auth: true,
            catalog_error: None,
        };
        p.open_collection(item.clone());
        p.receive(Event::Page(
            p.request,
            Ok(Arc::new(Page {
                collection: Some(item),
                groups: vec![Group {
                    tracks,
                    ..Default::default()
                }],
            })),
        ));
        plugins::tests::set_fixture(p);
        let start = Instant::now();
        let mut doc = Headless::new(App, 1180, 800);
        std::hint::black_box(doc.paint());
        let first = start.elapsed();
        let nodes = doc.node_count();
        let mounted = doc.rects(".track-row").len();
        let row_height = doc.rects(".track-row")[1].y - doc.rects(".track-row")[0].y;
        let ui = doc
            .update(|| consume_context_from_scope::<Ui>(ScopeId::APP))
            .unwrap();
        let scroll = |doc: &mut Headless, dy| {
            doc.scroll("#juniper-content", 0., dy);
            doc.wheel_at(670., 520.);
            doc.settle();
            std::hint::black_box(doc.paint());
        };
        let start = Instant::now();
        let mut frames=Vec::new();
        for _ in 0..24 {
            let frame=Instant::now();
            scroll(&mut doc, 64.);
            frames.push(frame.elapsed().as_micros());
        }
        let frame = start.elapsed().as_secs_f64() * 1000. / 24.;
        frames.sort_unstable();
        eprintln!("SCROLL rows={n} median_us={} p95_us={}",frames[11],frames[22]);
        eprintln!(
            "LIST rows={mounted} nodes={nodes} first_ms={:.3} scroll_ms={frame:.3} height={row_height}",
            first.as_secs_f64() * 1000.
        );
        let active = doc
            .rect(".track-row[data-active='true']")
            .expect("current song missing after scroll");
        assert!(
            (70.0..740.0).contains(&active.y),
            "current song y={}",
            active.y
        );
        scroll(&mut doc, -1e6);
        let centers = doc.rects(".track-name");
        let point = |i: usize| (centers[i].x + 40., centers[i].y + centers[i].height * 0.5);
        doc.click_with(point(0).0, point(0).1, Modifiers::CONTROL);
        doc.click_with(point(2).0, point(2).1, Modifiers::SHIFT);
        assert_eq!(doc.rects(".track-row[data-selected='true']").len(), 3);
        scroll(&mut doc, 2100.);
        scroll(&mut doc, -1e6);
        assert_eq!(doc.rects(".track-row[data-selected='true']").len(), 3);
        doc.key(Key::Escape, Modifiers::empty());
        let field = doc.rect(".track-filter input").unwrap();
        doc.click(field.x + 12., field.y + 10.);
        doc.key(Key::Character("z".into()), Modifiers::empty());
        assert_eq!(doc.texts(".track-title"), ["ZX"]);
        assert!(doc.rect(".track-row[data-reorder]").is_none());
        doc.key(Key::ArrowLeft, Modifiers::empty());
        doc.key(Key::ArrowRight, Modifiers::empty());
        doc.key(Key::Backspace, Modifiers::empty());
        assert!(doc.rect(".track-row[data-reorder]").is_some());
        let before = doc.focus_node();
        doc.key(Key::Tab, Modifiers::empty());
        assert!(
            doc.focus_node().is_some() && doc.focus_node() != before,
            "Tab was lost"
        );
        doc.key(Key::Tab, Modifiers::SHIFT);
        assert_eq!(doc.focus_node(), before);
        doc.drag(point(0), point(1));
        assert!(doc.rect("[data-drop='after']").is_some());
        doc.release(point(1));
        assert!(ui.player.peek().playlists.moving());
        assert_eq!(doc.texts(".track-title")[0], "Song 0002");
        doc.assert_tree_consistent();
    }
}
