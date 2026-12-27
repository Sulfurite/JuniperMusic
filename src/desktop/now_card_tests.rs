// The title bar's song card and the release-date pill, at both window sizes, in every
// palette and appearance: `JUNIPER_SNAPSHOTS=<folder> cargo test --locked
// --no-default-features --features blitz-ui player_snapshots -- --ignored`.
// Included into `stress::whole_app::now_card`.
use super::*;
use crate::desktop::release_date::{AlbumKind, ReleaseInfo, receive};
use crate::model::ReleaseDatePosition;

fn playing(title: &str) -> Player {
    let mut player = app_player();
    let mut current = track(1, title);
    current.release_date = "2009-09-09".into();
    current.duration = 245_000;
    current.explicit = true;
    receive(current.id.clone(), Some(ReleaseInfo {
        date: "1969-09-26".into(), kind: AlbumKind::Album, label: "Apple Records".into(), failed: false,
    }));
    player.state.status = Playback::Paused;
    player.state.track_id = current.id.clone();
    player.state.position = 98_000;
    player.state.duration = 245_000;
    player.settings.queue.current = Some(current);
    player
}

fn open_playing(title: &str, width: u32, height: u32) -> (Headless, Ui) {
    open_with(playing(title), width, height)
}

fn close(actual: f64, expected: f64) -> bool {
    (actual - expected).abs() <= 0.5
}

/// The card has one shape in every palette and appearance: 52 px inside the title bar,
/// the artwork flush left at full height, the favourite and quality indicator either side of the
/// centred text, the progress on its bottom edge across its whole width, and the date
/// a tab as wide as its content hanging centred from the card's bottom edge.
#[test]
fn the_song_card_keeps_its_shape_in_every_palette() {
    let runtime = runtime();
    let _runtime = runtime.enter();
    for [width, height] in [[1280, 800], [1100, 740]] {
        let (mut doc, ui) = open_playing("Come Together (Remastered 2009)", width, height);
        go(&mut doc, ui, Route::Collection("albums"));
        let looks = [(false, true), (true, true), (true, false), (false, false)];
        for (palette, _, key) in Palette::CHOICES {
            for (theme, (stars, glass)) in [Theme::Dark, Theme::Light].into_iter().flat_map(|theme| looks.map(|look| (theme, look))) {
                doc.update(|| ui.settings(|s| {
                    s.palette = palette;
                    s.appearance = theme;
                    s.glass = glass;
                    s.extensions.cosmic_sky = stars;
                }));
                let case = format!("{key} {theme:?} stars {stars} glass {glass} at {width}");
                let bar = doc.rect(".titlebar").unwrap();
                let now = doc.rect(".titlebar > .now").unwrap();
                let art = doc.rect(".now-art").unwrap();
                let meta = doc.rect(".now-meta").unwrap();
                let title = doc.rect(".now-title").unwrap();
                let favorite = doc.rect(".now-favorite").unwrap();
                let menu = doc.rect(".now-menu").unwrap();
                assert!(close(now.height, 52.0), "{now:?} {case}");
                assert!(now.y >= bar.y && now.y + now.height <= bar.y + bar.height, "{now:?} in {bar:?} {case}");
                // Centred in the bar, give or take its 1 px bottom border.
                let gaps = [now.y - bar.y, bar.y + bar.height - now.y - now.height];
                assert!((gaps[0] - gaps[1]).abs() <= 1.0, "{now:?} centred in {bar:?} {case}");
                assert!(close(art.x, now.x) && close(art.y, now.y), "{art:?} flush in {now:?} {case}");
                assert!(close(art.height, now.height) && close(art.width, art.height), "{art:?} {case}");
                assert!(favorite.x >= art.x + art.width - 0.5 && favorite.x + favorite.width <= meta.x + 0.5, "{favorite:?} {meta:?} {case}");
                let quality = doc.rect(".now .quality-badge").unwrap();
                assert!(menu.x >= title.x + title.width - 0.5 && menu.x + menu.width <= meta.x + meta.width + 0.5, "{menu:?} {meta:?} {case}");
                assert!(quality.x >= meta.x + meta.width - 0.5 && quality.x + quality.width <= now.x + now.width + 0.5, "{quality:?} {case}");
                assert!(title.x >= meta.x - 0.5 && title.x + title.width <= meta.x + meta.width + 0.5, "{title:?} {meta:?} {case}");
                let centre = (art.x + art.width + now.x + now.width) / 2.0;
                assert!((title.x + title.width / 2.0 - centre).abs() <= 1.0, "{title:?} centred {case}");
                if crate::desktop::themes::edge_progress(palette) {
                    assert!(doc.rect(".now .now-progress").is_none(), "{case}");
                } else {
                    let progress = doc.rect(".now > .now-progress").unwrap();
                    assert!(doc.rect(r#".now > .now-progress .native-slider[data-disabled="false"]"#).is_some(), "{case}");
                    let track = doc.rect(".now > .now-progress .native-slider-track").unwrap();
                    assert!(close(progress.x, now.x) && close(progress.width, now.width), "{progress:?} {case}");
                    assert!(close(progress.y + progress.height, now.y + now.height), "{progress:?} {case}");
                    assert!(close(track.x, now.x) && close(track.width, now.width), "{track:?} {case}");
                    assert!(close(track.y + track.height, now.y + now.height) && close(track.height, 3.0), "{track:?} {case}");
                    // The track takes the pointer over the cover and the text alike.
                    for x in [art.x + art.width / 2.0, centre] {
                        let hit = doc.element_at(x, now.y + now.height - 2.0).unwrap_or_default();
                        assert!(hit.contains("native-slider"), "{hit} at {x} {case}");
                    }
                }
                doc.hover(now.x + now.width / 2.0, now.y + now.height / 2.0);
                let pill = doc.rect(".release-date-pill").unwrap();
                let link = doc.rect(".release-date-pill .release-date-link").unwrap();
                let badge = doc.rect(".release-date-pill .release-date-badge").unwrap();
                let refresh = doc.rect(".release-date-pill .release-date-refresh").unwrap();
                assert!(close(pill.x + pill.width / 2.0, now.x + now.width / 2.0), "{pill:?} centred under {now:?} {case}");
                // A capsule a few pixels under the card while it is hovered.
                assert!(close(pill.y, now.y + now.height + 5.0), "{pill:?} under {now:?} {case}");
                assert!(close(pill.height, 22.0), "{pill:?} {case}");
                assert!(pill.width < now.width - 16.0, "{pill:?} inside the corners of {now:?} {case}");
                // As wide as its content: 11 px padding and a 1 px border either side.
                assert!(close(link.x - pill.x, 12.0) && close(pill.x + pill.width - refresh.x - refresh.width, 12.0), "{link:?} {refresh:?} {pill:?} {case}");
                let middle = pill.y + pill.height / 2.0;
                for piece in [link, badge, refresh] {
                    assert!((piece.y + piece.height / 2.0 - middle).abs() <= 1.0, "{piece:?} centred in {pill:?} {case}");
                }
            }
        }
    }
}

#[test]
#[ignore = "writes PNG screenshots for visual review"]
fn player_snapshots() {
    let runtime = runtime();
    let _runtime = runtime.enter();
    let prefix = std::env::var("JUNIPER_SNAPSHOT_PREFIX").unwrap_or_default();
    // `JUNIPER_SNAPSHOT_QUICK=1`: one size, three palettes, dark only, for iterating.
    let quick = std::env::var_os("JUNIPER_SNAPSHOT_QUICK").is_some();
    let sizes: &[[u32; 2]] = if quick { &[[1280, 800]] } else { &[[1280, 800], [1100, 740]] };
    for &[width, height] in sizes {
        let (mut doc, ui) = open_playing("Come Together (Remastered 2009)", width, height);
        go(&mut doc, ui, Route::Collection("albums"));
        for (palette, _, key) in Palette::CHOICES {
            if quick && !matches!(key, "default" | "nord-dark" | "sleek-cherry") {
                continue;
            }
            for (theme, appearance) in [(Theme::Dark, "dark"), (Theme::Light, "light")] {
                // The default palette also with the cosmic sky and without glass.
                let looks: &[(bool, bool, &str)] = if key == "default" {
                    &[(false, true, ""), (true, true, "-stars"), (true, false, "-stars-noglass"), (false, false, "-noglass")]
                } else {
                    &[(false, true, "")]
                };
                for &(stars, glass, look) in looks {
                    if quick && (theme == Theme::Light && (key != "default" || stars)) {
                        continue;
                    }
                    // A fresh window each: Blitz keeps the text colours of some inline boxes
                    // across a theme switch.
                    let mut player = playing("Come Together (Remastered 2009)");
                    player.settings.palette = palette;
                    player.settings.appearance = theme;
                    player.settings.glass = glass;
                    player.settings.extensions.cosmic_sky = stars;
                    if stars {
                        // The favourite on, as in the reported screenshot.
                        if let Some(current) = player.settings.queue.current.as_mut() {
                            current.in_favorites = Some(true);
                        }
                    }
                    let (mut doc, ui) = open_with(player, width, height);
                    go(&mut doc, ui, Route::Collection("albums"));
                    doc.screenshot(&format!("{prefix}{width}-{key}-{appearance}{look}"));
                    if stars
                        && glass
                        && theme == Theme::Dark
                        && let Some(star) = doc.rect(".now-favorite")
                    {
                        doc.hover(star.x + star.width / 2.0, star.y + star.height / 2.0);
                        doc.screenshot(&format!("{prefix}{width}-{key}-{appearance}{look}-star-hover"));
                    }
                }
            }
        }
        for (position, name) in [(ReleaseDatePosition::SongName, "song"), (ReleaseDatePosition::Artist, "artist")] {
            doc.update(|| ui.settings(|s| s.extensions.release_date_options.position = position));
            doc.screenshot(&format!("{prefix}{width}-inline-{name}"));
        }
        doc.update(|| ui.settings(|s| s.extensions.release_date_options.position = ReleaseDatePosition::Pill));
        let long = "Очень длинное название песни, которое никак не помещается в карточку плеера";
        doc.update(|| ui.update(|p| if let Some(t) = p.settings.queue.current.as_mut() { t.title = long.into(); }));
        doc.screenshot(&format!("{prefix}{width}-long"));
        if let Some(rect) = doc.rect(".now-progress") {
            doc.hover(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0);
            doc.screenshot(&format!("{prefix}{width}-hover"));
        }
        for route in [Route::View(View::ForYou), Route::Tab(LibraryTab::Songs), Route::View(View::Settings)] {
            go(&mut doc, ui, route);
            doc.screenshot(&format!("{prefix}{width}-{}", format!("{route:?}").replace(' ', "-")));
        }
    }
    let mut player = playing("Come Together (Remastered 2009)");
    player.settings.mini = true;
    let (mut doc, _) = open_with(player, 520, 92);
    doc.screenshot(&format!("{prefix}mini"));
}
