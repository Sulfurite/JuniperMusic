// Visual QA: every palette x appearance x Liquid Glass x Black Cosmic Sky, on the main pages,
// settings sections, popups, the lyrics views and the mini player, written as contact sheets
// (and, with QA_SINGLES=1, full-size PNGs) for review:
//   QA_OUT=$HOME/.cache/juniper-qa cargo test --locked --no-default-features --features blitz-ui qa_matrix -- --ignored
// Filters: QA_PALETTE=nord-dark, QA_APPEARANCE=dark|light, QA_WIDTHS=1440,900, QA_SCENES=search,home,
// QA_VARIANTS=glass (only glass on, sky off), QA_LANG=en (the English interface).
// Included into `stress::whole_app::qa_matrix`.
use super::*;
use image::{RgbaImage, imageops};
use std::collections::BTreeMap;

fn out() -> PathBuf {
    let folder = std::env::var_os("QA_OUT").map_or_else(
        || PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".cache/juniper-qa"),
        PathBuf::from,
    );
    let _ = std::fs::create_dir_all(&folder);
    folder
}

fn word_line(time: u64, text: &str) -> Line {
    let mut at = time;
    let words = text
        .split(' ')
        .map(|piece| {
            let start = at;
            at += 380;
            word(start, Some(at), &format!("{piece} "))
        })
        .collect();
    Line { time, end: Some(at), text: text.into(), words, ..Line::default() }
}

fn lyrics() -> Arc<Lyrics> {
    let lines = [
        "Где-то над крышами гаснет закат",
        "Город включает огни",
        "Мы остаёмся, пока не звучат",
        "Последние ноты реки",
        "И если завтра начнётся с нуля",
        "Я снова найду тебя здесь",
    ];
    let timed = lines.iter().enumerate().map(|(i, text)| word_line(i as u64 * 4_000, text)).collect();
    Arc::new(Lyrics::new(LyricsContent::Timed(timed), Provider::Lrclib))
}

fn playing() -> Player {
    let mut player = app_player();
    player.settings.language = match crate::i18n::current() {
        crate::i18n::Language::English => crate::i18n::LanguageChoice::English,
        _ => crate::i18n::LanguageChoice::Russian,
    };
    let mut current = track(1, "Огни большого города");
    current.artist = "Северное сияние".into();
    current.album = "Ночные улицы".into();
    current.duration = 245_000;
    player.state.status = Playback::Playing;
    player.state.track_id = current.id.clone();
    player.state.position = 9_200;
    player.state.duration = 245_000;
    player.settings.queue.current = Some(current);
    player
}

fn playback(doc: &mut Headless, ui: Ui) {
    doc.update(|| {
        ui.transport(|p| {
            let generation = p.generation;
            p.receive(Event::Playback(generation, state(Playback::Playing, 9_200, 245_000)));
        })
    });
}

fn tap(doc: &mut Headless, selector: &str) -> bool {
    let Some(rect) = doc.rect(selector) else { return false };
    doc.click(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0);
    true
}

type Sheets = BTreeMap<String, Vec<(usize, usize, RgbaImage)>>;

const SECTIONS: [&str; 7] = ["general", "playback", "appearance", "lyrics", "extensions", "discord", "account"];

#[test]
#[ignore = "writes PNG screenshots for visual review"]
fn qa_matrix_snapshots() {
    let runtime = runtime();
    let _runtime = runtime.enter();
    let env = |name: &str| std::env::var(name).ok();
    let list = |name: &str| env(name).map(|v| v.split(',').map(str::to_owned).collect::<Vec<_>>());
    let widths: Vec<u32> = list("QA_WIDTHS").map_or(vec![1440, 900], |l| l.iter().filter_map(|w| w.parse().ok()).collect());
    let scenes = list("QA_SCENES");
    let want = |scene: &str| scenes.as_ref().is_none_or(|l| l.iter().any(|s| s == scene));
    let singles = env("QA_SINGLES").is_some();
    let lang = env("QA_LANG").unwrap_or_else(|| "ru".into());
    crate::i18n::set(crate::i18n::Language::from_tag(&lang).unwrap_or_default());
    let lang = crate::i18n::current().code();
    // The settings choose the language too: «как в системе» would switch back on the first update.
    let language = if lang == "en" { crate::i18n::LanguageChoice::English } else { crate::i18n::LanguageChoice::Russian };
    let dir = out();
    for width in widths {
        let height = if width >= 1400 { 900 } else { 700 };
        let mut sheets: Sheets = BTreeMap::new();
        let (mut doc, ui) = open_with(playing(), width, height);
        playback(&mut doc, ui);
        for (pi, (palette, _, key)) in Palette::CHOICES.into_iter().enumerate() {
            if env("QA_PALETTE").is_some_and(|only| only != key) {
                continue;
            }
            for (appearance, mode) in [(Theme::Dark, "dark"), (Theme::Light, "light")] {
                if env("QA_APPEARANCE").is_some_and(|only| only != mode) {
                    continue;
                }
                for (vi, (glass, stars)) in [(true, false), (false, false), (true, true), (false, true)].into_iter().enumerate() {
                    // The CPU rasteriser does not paint backdrop-filter, so glass shots only show
                    // the layout; `flat` (Liquid Glass off) shows the colours.
                    if env("QA_VARIANTS").is_some_and(|only| only != ["glass", "flat", "glass-sky", "flat-sky"][vi]) {
                        continue;
                    }
                    doc.update(|| {
                        ui.settings(|s| {
                            s.palette = palette;
                            s.appearance = appearance;
                            s.glass = glass;
                            s.extensions.cosmic_sky = stars;
                            s.extensions.lyric_stage = true;
                            s.language = language;
                        })
                    });
                    let variant = format!("{}{}", if glass { "glass" } else { "flat" }, if stars { "-sky" } else { "" });
                    let mut record = |doc: &mut Headless, scene: &str| {
                        // CSS animations (dialogs rise and fade in) start at zero in a headless window.
                        doc.advance(1.0);
                        let pixels = doc.pixels();
                        if singles {
                            let _ = pixels.save(dir.join(format!("{lang}-{scene}-{width}-{key}-{mode}-{variant}.png")));
                        }
                        let tile = imageops::resize(&pixels, pixels.width() / 4, pixels.height() / 4, imageops::FilterType::Triangle);
                        sheets.entry(format!("{lang}-{scene}-{width}-{mode}")).or_default().push((pi, vi, tile));
                    };
                    let routes = [
                        ("home", Route::View(View::ForYou)),
                        ("songs", Route::Tab(LibraryTab::Songs)),
                        ("album", Route::Collection("albums")),
                        ("artist", Route::Collection("artists")),
                        ("queue-page", Route::View(View::Queue)),
                    ];
                    for (scene, route) in routes {
                        if !want(scene) {
                            continue;
                        }
                        go(&mut doc, ui, route);
                        record(&mut doc, scene);
                    }
                    if want("queue-panel") {
                        go(&mut doc, ui, Route::View(View::ForYou));
                        doc.update(|| ui.update(|p| p.queue_panel_open = true));
                        record(&mut doc, "queue-panel");
                        doc.update(|| ui.update(|p| p.queue_panel_open = false));
                    }
                    if want("lyrics-panel") {
                        doc.update(|| ui.settings(|s| s.extensions.lyric_stage = false));
                        doc.update(|| {
                            ui.update(|p| {
                                p.lyrics = Some(Ok(lyrics()));
                                p.lyrics_open = true;
                            })
                        });
                        record(&mut doc, "lyrics-panel");
                        doc.update(|| ui.update(|p| p.lyrics_open = false));
                        doc.update(|| ui.settings(|s| s.extensions.lyric_stage = true));
                    }
                    if want("search") {
                        go(&mut doc, ui, Route::View(View::Settings));
                        doc.update(|| search::open(ui, "song"));
                        doc.update(|| {
                            let mut search = ui.search;
                            let request = search.peek().current_request();
                            search.write().receive(request, Ok(search::tests::page()));
                        });
                        record(&mut doc, "search");
                        doc.key(Key::Escape, Modifiers::empty());
                    }
                    if want("context-menu") {
                        go(&mut doc, ui, Route::Collection("artists"));
                        tap(&mut doc, ".artist-menu > .icon-button");
                        record(&mut doc, "context-menu");
                        doc.key(Key::Escape, Modifiers::empty());
                    }
                    if SECTIONS.iter().any(|k| want(&format!("settings-{k}"))) || want("settings-modal") {
                        go(&mut doc, ui, Route::View(View::Settings));
                        for section in SECTIONS {
                            let scene = format!("settings-{section}");
                            if !want(&scene) {
                                continue;
                            }
                            tap(&mut doc, &format!(".settings-tab[data-section=\"{section}\"]"));
                            record(&mut doc, &scene);
                        }
                        if want("settings-modal") {
                            tap(&mut doc, ".settings-tab[data-section=\"extensions\"]");
                            if tap(&mut doc, ".market-card[data-key=\"release-date\"] .market-open") {
                                record(&mut doc, "settings-modal");
                                tap(&mut doc, ".modal-title button");
                            }
                        }
                    }
                    if want("radio") {
                        use crate::radio::{LIVE_GROUP, PERSONAL_GROUP, RECENT_GROUP, Station};
                        let station = |id: &str, name: &str, live: bool| Station {
                            id: id.into(), store: "us".into(), name: name.into(),
                            art: Some("https://is1-ssl.mzstatic.com/image/thumb/radio/{w}x{h}bb.jpg".into()),
                            notes: live.then(|| "Новая музыка, которая важна.".into()),
                            provider: String::new(), live, url: None,
                        };
                        let group = |title: &str, stations: &[Station]| Group {
                            title: title.into(), tracks: Vec::new(),
                            collections: stations.iter().map(Station::collection).collect(),
                        };
                        doc.update(|| ui.update(|p| p.open_radio()));
                        doc.update(|| ui.update(|p| {
                            p.page = Some(Ok(Arc::new(Page {
                                groups: vec![
                                    group(LIVE_GROUP, &[station("ra.1", "Apple Music 1", true), station("ra.2", "Apple Music Hits", true), station("ra.3", "Apple Music Country", true)]),
                                    group(PERSONAL_GROUP, &[station("ra.u-1", "Станция Ивана", false)]),
                                    group(RECENT_GROUP, &[station("ra.4", "Imagine Dragons Station", false)]),
                                ],
                                collection: None,
                            })));
                        }));
                        record(&mut doc, "radio");
                    }
                    if want("lastfm") {
                        go(&mut doc, ui, Route::View(View::Settings));
                        tap(&mut doc, ".settings-tab[data-section=\"extensions\"]");
                        if tap(&mut doc, ".market-card[data-key=\"lastfm\"] .market-open") {
                            record(&mut doc, "lastfm");
                            tap(&mut doc, ".market-detail .market-install");
                            record(&mut doc, "lastfm-on");
                            tap(&mut doc, ".market-detail .market-remove");
                            tap(&mut doc, ".modal-title button");
                        }
                    }
                    for (style, name) in [(LyricsStyle::Plain, "plain"), (LyricsStyle::Beautiful, "beautiful"), (LyricsStyle::Spicy, "spicy")] {
                        let scene = format!("stage-{name}");
                        if !want(&scene) {
                            continue;
                        }
                        go(&mut doc, ui, Route::View(View::ForYou));
                        doc.update(|| ui.settings(|s| s.extensions.lyrics_style = style));
                        doc.update(|| {
                            ui.update(|p| {
                                p.lyrics = Some(Ok(lyrics()));
                                p.lyrics_open = true;
                                p.lyrics_stage = true;
                            })
                        });
                        playback(&mut doc, ui);
                        record(&mut doc, &scene);
                        if want("stage-options") && tap(&mut doc, ".lyrics-stage-actions .lyrics-options > .icon-button") {
                            record(&mut doc, &format!("stage-options-{name}"));
                            tap(&mut doc, ".lyrics-options-modal .modal-title .icon-button");
                        }
                        doc.update(|| ui.update(|p| {
                            p.lyrics_open = false;
                            p.lyrics_stage = false;
                        }));
                    }
                    if want("mini") && width >= 1400 {
                        for (expanded, size, scene) in [(false, [520, 92], "mini"), (true, [520, 560], "mini-expanded")] {
                            let mut player = playing();
                            player.settings.mini = true;
                            player.settings.palette = palette;
                            player.settings.appearance = appearance;
                            player.settings.glass = glass;
                            player.settings.extensions.cosmic_sky = stars;
                            player.mini_expanded = expanded;
                            let (mut mini, _) = open_with(player, size[0], size[1]);
                            let _ = mini.pixels().save(dir.join(format!("{scene}-{key}-{mode}-{variant}.png")));
                        }
                    }
                }
            }
        }
        // Contact sheets: palettes across, the four glass/sky variants down.
        for (name, tiles) in sheets {
            let Some((_, _, first)) = tiles.first() else { continue };
            let (tw, th) = first.dimensions();
            let mut sheet = RgbaImage::from_pixel(tw * 6, th * 4, image::Rgba([255, 0, 255, 255]));
            for (col, row, tile) in &tiles {
                imageops::replace(&mut sheet, tile, i64::from(tw) * *col as i64, i64::from(th) * *row as i64);
            }
            let _ = sheet.save(dir.join(format!("sheet-{name}.png")));
        }
    }
}

/// Each home shelf shows one row of cards, none of them hidden behind a sideways scroll, and
/// its title opens a page with all of them.
#[test]
fn home_shelves_show_one_row_and_their_titles_open_the_rest() {
    let runtime = runtime();
    let _runtime = runtime.enter();
    for width in [1440_u32, 900] {
        let (mut doc, ui) = open_with(playing(), width, 900);
        go(&mut doc, ui, Route::View(View::ForYou));
        assert_eq!(doc.rects(".content .card-strip").len(), 0, "{width}: no sideways shelves");
        let rows = doc.rects(".content .cards[data-one-row=\"true\"]");
        assert!(!rows.is_empty(), "{width}: the home shelves are one-row grids");
        for (index, row) in rows.iter().enumerate() {
            let cards = doc.rects(".content .cards[data-one-row=\"true\"] > *");
            let inside: Vec<_> = cards.iter()
                .filter(|card| card.y >= row.y - 0.5 && card.y < row.y + row.height - 0.5)
                .collect();
            assert!(!inside.is_empty(), "{width}: shelf {index} shows cards");
            let top = inside[0].y;
            assert!(inside.iter().all(|card| (card.y - top).abs() < 0.5), "{width}: shelf {index} in one row: {inside:?}");
            assert!((row.y + row.height - (top + inside[0].height)).abs() < 0.5, "{width}: shelf {index} ends with its row: {row:?}");
        }
        let titles = doc.texts(".content .shelf h2 .section-link");
        let index = titles.iter().position(|title| !title.contains(crate::i18n::t("Недавно слушали"))).expect("a shelf title to open");
        let links = doc.rects(".content .shelf h2 .section-link");
        let link = links[index];
        doc.click(link.x + link.width / 2.0, link.y + link.height / 2.0);
        doc.advance(0.0);
        let view = ui.player.peek().view;
        assert!(matches!(view, View::HomeSection(_)), "{width}: the title opens its shelf: {}", view.title());
        assert!(doc.rects(".content .cards[data-one-row=\"true\"]").is_empty(), "{width}: the shelf page shows every card");
        assert_eq!(doc.texts(".content .shelf h2").len(), 0, "{width}: the page names its shelf only in the header");
    }
}
