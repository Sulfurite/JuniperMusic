// The Spicy Lyrics stage (the lyrics on the whole window) in the whole app: its top-right
// buttons take clicks over their whole box, and a vocal line that wraps keeps its words in
// place while it becomes active. Included into `stress::whole_app::lyrics_stage`.
use super::*;

fn line(time: u64, text: &str) -> Line {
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

/// Short lines and, third, one long enough to wrap in any column.
fn lyrics() -> Arc<Lyrics> {
    let lines = [
        "Где-то над крышами гаснет закат",
        "Город включает огни",
        "Мы остаёмся здесь до самого утра пока не погаснут последние окна большого города",
        "Последние ноты реки",
        "И если завтра начнётся с нуля",
        "Я снова найду тебя здесь",
    ];
    let timed = lines.iter().enumerate().map(|(index, text)| line(index as u64 * 6_000, text)).collect();
    Arc::new(Lyrics::new(LyricsContent::Timed(timed), Provider::Lrclib))
}

fn at(doc: &mut Headless, ui: Ui, position: u64) {
    doc.update(|| ui.transport(|p| {
        let generation = p.generation;
        p.receive(Event::Playback(generation, state(Playback::Playing, position, 245_000)));
    }));
}

fn stage(size: [u32; 2]) -> (Headless, Ui) {
    let mut player = app_player();
    player.state.status = Playback::Paused;
    player.state.track_id = "1".into();
    player.state.duration = 245_000;
    let (mut doc, ui) = open_with(player, size[0], size[1]);
    doc.update(|| ui.settings(|s| {
        s.extensions.lyric_stage = true;
        s.extensions.lyrics_style = LyricsStyle::Spicy;
    }));
    doc.update(|| ui.update(|p| {
        p.lyrics = Some(Ok(lyrics()));
        p.lyrics_open = true;
        p.lyrics_stage = true;
    }));
    at(&mut doc, ui, 1_000);
    (doc, ui)
}

/// A `z-index` inside a parent that starts no stacking context competes with the parent's
/// siblings, as in CSS: the window-drag strip (`z-index: 1`, on the stage) used to cover the
/// top of the buttons (`z-index: 2`, in the `position: relative` lines column), which took
/// clicks only along their bottom edge.
#[test]
fn nested_z_index_beats_the_parents_lower_sibling() {
    fn fixture() -> Element {
        let mut clicks = use_signal(|| 0);
        rsx! {
            div { style: "position: relative; width: 300px; height: 200px;",
                div { class: "strip", style: "position: absolute; z-index: 1; left: 0; top: 0; width: 300px; height: 40px;" }
                div { style: "position: relative; width: 300px; height: 200px;",
                    button { id: "button", style: "position: absolute; z-index: 2; left: 10px; top: 10px; width: 60px; height: 60px;",
                        onclick: move |_| clicks += 1,
                        svg { class: "glyph", width: "40", height: "40", view_box: "0 0 24 24", path { d: "M4 4h16v16H4z" } }
                    }
                    div { id: "count", "{clicks}" }
                }
                // A later sibling at a lower `z-index` stays under the button.
                div { class: "later", style: "position: absolute; z-index: 1; left: 0; top: 0; width: 40px; height: 40px;" }
                // A stacking context at `z-index: 1` keeps its `z-index: 9` child under it.
                div { style: "position: absolute; z-index: 1; left: 200px; top: 0; width: 100px; height: 100px; opacity: .5;",
                    div { class: "boxed", style: "position: absolute; z-index: 9; inset: 0;" }
                }
                div { class: "cover", style: "position: absolute; z-index: 2; left: 250px; top: 0; width: 50px; height: 100px;" }
            }
        }
    }
    let mut doc = Headless::new(fixture, 400, 300);
    doc.settle();
    for (x, y) in [(15.0, 15.0), (40.0, 40.0), (40.0, 20.0), (65.0, 65.0), (20.0, 60.0)] {
        let hit = doc.element_at(x, y).unwrap_or_default();
        assert!(["button.", "svg.glyph", "path."].contains(&hit.as_str()), "({x}, {y}) lands on {hit}, not the button");
    }
    doc.click(40.0, 30.0);
    doc.click(40.0, 60.0);
    assert_eq!(doc.text("#count").as_deref(), Some("2"));
    assert_eq!(doc.element_at(150.0, 20.0).as_deref(), Some("div.strip"));
    assert_eq!(doc.element_at(220.0, 50.0).as_deref(), Some("div.boxed"));
    assert_eq!(doc.element_at(275.0, 50.0).as_deref(), Some("div.cover"));
}

/// Every point of the stage's top-right buttons lands on the button (or its glyph), and a
/// click at the centre of each does what it says.
#[test]
fn stage_buttons_take_clicks_over_their_whole_box() {
    let runtime = runtime();
    let _runtime = runtime.enter();
    let (mut doc, ui) = stage([1280, 800]);
    let buttons = doc.rects(".lyrics-stage-actions .icon-button");
    assert_eq!(buttons.len(), 4, "import, settings, side panel and close");
    for rect in &buttons {
        for fy in [0.08, 0.3, 0.5, 0.7, 0.92] {
            for fx in [0.08, 0.3, 0.5, 0.7, 0.92] {
                let (x, y) = (rect.x + rect.width * fx, rect.y + rect.height * fy);
                let hit = doc.element_at(x, y).unwrap_or_default();
                assert!(hit.starts_with("button.icon-button") || hit == "svg.glyph" || hit == "path.",
                    "({x}, {y}) in {rect:?} lands on {hit}");
            }
        }
    }
    let centre = |doc: &Headless, selector: &str| {
        let rect = doc.rect(selector).unwrap_or_else(|| panic!("{selector} is shown"));
        (rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)
    };

    let (x, y) = centre(&doc, ".lyrics-stage-actions .lyrics-options > .icon-button");
    doc.click(x, y);
    assert!(doc.rect(".lyrics-options-modal").is_some(), "the settings open");
    let (cx, cy) = centre(&doc, ".lyrics-options-modal .modal-title .icon-button");
    doc.click(cx, cy);
    assert!(doc.rect(".lyrics-options-modal").is_none(), "and close again");
    doc.click(x, y);
    doc.key(Key::Escape, Modifiers::empty());
    assert!(doc.rect(".lyrics-options-modal").is_none(), "Escape closes them");
    assert!(ui.player.peek().lyrics_stage, "and leaves the stage open");

    let (x, y) = centre(&doc, ".lyrics-stage-actions .lyrics-actions > .icon-button[aria-label=\"Вернуть боковую панель\"]");
    doc.click(x, y);
    assert!(!ui.player.peek().lyrics_stage, "the side-panel button leaves the stage");
    assert!(doc.rect(".lyrics-stage").is_none());

    doc.update(|| ui.update(|p| p.lyrics_stage = true));
    let (x, y) = centre(&doc, ".lyrics-stage-actions .lyrics-actions > .icon-button[aria-label=\"Закрыть текст песни\"]");
    doc.click(x, y);
    assert!(!ui.player.peek().lyrics_open, "the close button closes the lyrics");
}

/// The painted lead vocal breaks into as many lines as the DOM text that sizes its row, at
/// every width: with the painter's own font metrics a line near the column's width wrapped in
/// one and not the other, so the highlight ran over the next row (or left a gap) and the rows
/// jumped as a long line became active.
#[test]
fn a_wrapped_line_paints_on_the_lines_its_row_holds() {
    let runtime = runtime();
    let _runtime = runtime.enter();
    let (mut doc, ui) = stage([1280, 800]);
    let size = ui.player.peek().settings.lyrics_size;
    let font_size = (size * 1.65).clamp(21.0, 56.0);
    let line_height = f64::from(font_size) * 1.26;
    let mut wrapped = 0;
    for width in (620..=1400).step_by(23) {
        doc.resize(width, 800);
        let rows = doc.rects(".lyric-row > .lyric-line .lyric-gpu-row");
        let texts = doc.texts(".lyric-row > .lyric-line .lyric-gpu-row");
        assert_eq!(rows.len(), texts.len());
        assert!(!rows.is_empty(), "{width}: the vocals are painted");
        for (rect, text) in rows.iter().zip(&texts) {
            let held = (rect.height / line_height).round() as usize;
            let painted = crate::desktop::lyric_sync::painted_lines(text, font_size, rect.width, rect.height);
            assert_eq!(painted, held, "{width}: «{text}» in {rect:?}");
            wrapped += usize::from(held > 1);
        }
    }
    assert!(wrapped > 0, "the long line wraps at some width");
}

/// The stage in `style` at `size`, playing «Текущая песня» with «Далее 2» next in the queue.
fn stage_in(style: LyricsStyle, size: [u32; 2]) -> (Headless, Ui) {
    let (mut doc, ui) = stage(size);
    doc.update(|| ui.settings(|s| s.extensions.lyrics_style = style));
    (doc, ui)
}

fn overlap(a: &crate::desktop::shell::ElementRect, b: &crate::desktop::shell::ElementRect) -> bool {
    const EPSILON: f64 = 0.5;
    a.x < b.x + b.width - EPSILON && b.x < a.x + a.width - EPSILON
        && a.y < b.y + b.height - EPSILON && b.y < a.y + a.height - EPSILON
}

const STYLES: [LyricsStyle; 3] = [LyricsStyle::Plain, LyricsStyle::Beautiful, LyricsStyle::Spicy];
const SIZES: [[u32; 2]; 2] = [[1440, 900], [1000, 700]];

/// As in Apple Music's full-screen lyrics: the artwork on the left half, the song's title in
/// the bottom-left corner, the lines on the right and «Далее» with the next song under them,
/// none of it over the lines, in every style and window size.
#[test]
fn stage_shows_the_title_bottom_left_and_the_next_song_under_the_lines() {
    let runtime = runtime();
    let _runtime = runtime.enter();
    for style in STYLES {
        for [width, height] in SIZES {
            let (doc, _ui) = stage_in(style, [width, height]);
            let (w, h) = (f64::from(width), f64::from(height));
            let at = format!("{style:?} at {width}×{height}");
            let lines = doc.rect(".lyrics-stage-lines").unwrap_or_else(|| panic!("{at}: the lines are shown"));
            let cover = doc.rect(".lyrics-stage-cover .cover").unwrap_or_else(|| panic!("{at}: the artwork is shown"));
            let title = doc.rect(".lyrics-stage-title").unwrap_or_else(|| panic!("{at}: the title is shown"));
            let next = doc.rect(".lyrics-stage-next").unwrap_or_else(|| panic!("{at}: the next song is shown"));

            assert!(lines.x >= w * 0.35 && lines.x + lines.width <= w + 0.5, "{at}: the lines take the right half, {lines:?}");
            assert!(cover.x + cover.width <= lines.x + 0.5 && cover.width >= 200.0, "{at}: the artwork is big and on the left, {cover:?}");
            assert!(title.x <= w * 0.07, "{at}: the title starts at the left edge, {title:?}");
            assert!(title.y > h * 0.7 && title.y + title.height <= h + 0.5 && title.y + title.height >= h - 70.0,
                "{at}: the title sits at the bottom, {title:?}");
            assert_eq!(doc.text(".lyrics-stage-title h1").as_deref(), Some("Текущая песня"), "{at}");
            let name = doc.rect(".lyrics-stage-title h1").expect("title");
            let artist = doc.rect(".lyrics-stage-title .subtle").expect("artist");
            assert!(artist.y >= name.y + name.height - 0.5 && (artist.x - name.x).abs() < 0.5,
                "{at}: the artist {artist:?} is under the title {name:?}");
            // The release date may follow the artist (Beautiful Release Date).
            let artist_text = doc.text(".lyrics-stage-title .subtle").unwrap_or_default();
            assert!(artist_text.trim().starts_with("Исполнитель 1"), "{at}: {artist_text}");

            assert!(next.x >= lines.x - 0.5 && next.y >= lines.y + lines.height - 0.5 && next.y + next.height <= h + 0.5,
                "{at}: «Далее» is under the lines, {next:?} under {lines:?}");
            let copy = doc.texts(".lyrics-stage-next-copy > *");
            assert_eq!(copy.first().map(String::as_str), Some("Далее"), "{at}: {copy:?}");
            assert_eq!(copy.get(1).map(String::as_str), Some("Далее 2"), "{at}: {copy:?}");
            let art = doc.rect(".lyrics-stage-next .lyrics-stage-next-art").expect("the next song's artwork");
            assert!(art.width <= 60.0 && art.width >= 30.0, "{at}: a small artwork, {art:?}");

            for (name, rect) in [("artwork", &cover), ("title", &title), ("next song", &next)] {
                assert!(!overlap(rect, &lines), "{at}: the {name} {rect:?} covers the lines {lines:?}");
            }
            assert!(!overlap(&title, &next), "{at}: the title and the next song overlap");
            assert!(!overlap(&cover, &title), "{at}: the artwork and the title overlap");
            let controls = doc.rect(".lyrics-stage-cover .player-controls").expect("the controls stay under the artwork");
            assert!(controls.y >= cover.y + cover.height - 0.5 && !overlap(&controls, &title), "{at}: {controls:?}");
        }
    }
}

/// «Далее» goes when the queue ends or its setting is off, the title with its setting, and
/// without the artwork the lines take the whole width while the controls move under the title.
#[test]
fn stage_options_show_and_hide_their_parts() {
    use crate::model::{LyricStageArtwork, LyricStageBackground};
    let runtime = runtime();
    let _runtime = runtime.enter();
    for style in STYLES {
        let (mut doc, ui) = stage_in(style, [1000, 700]);
        assert!(doc.rect(".lyrics-stage[data-background=\"artwork\"]").is_some(), "{style:?}: the artwork background by default");

        doc.update(|| ui.settings(|s| s.extensions.lyric_stage_options.up_next = false));
        assert!(doc.rect(".lyrics-stage-next").is_none(), "{style:?}: «Далее» is off");
        doc.update(|| ui.settings(|s| s.extensions.lyric_stage_options.up_next = true));
        assert!(doc.rect(".lyrics-stage-next").is_some(), "{style:?}: «Далее» is back");
        let upcoming = ui.player.peek().settings.queue.upcoming.clone();
        doc.update(|| ui.update(|p| p.settings.queue.upcoming.clear()));
        assert!(doc.rect(".lyrics-stage-next").is_none(), "{style:?}: the queue has ended");
        doc.update(|| ui.update(|p| p.settings.queue.upcoming = upcoming));
        assert!(doc.rect(".lyrics-stage-next").is_some(), "{style:?}: the queue goes on");

        doc.update(|| ui.settings(|s| s.extensions.lyric_stage_options.now_playing = false));
        assert!(doc.rect(".lyrics-stage-title").is_none(), "{style:?}: the title is off");
        assert!(doc.rect(".lyrics-stage-now").is_none(), "{style:?}: nothing is left in the corner");
        doc.update(|| ui.settings(|s| s.extensions.lyric_stage_options.now_playing = true));

        doc.update(|| ui.settings(|s| s.extensions.lyric_stage_options.artwork = LyricStageArtwork::Hidden));
        assert!(doc.rect(".lyrics-stage-cover").is_none(), "{style:?}: the artwork is hidden");
        let lines = doc.rect(".lyrics-stage-lines").expect("lines");
        assert!(lines.x <= 0.5 && lines.width >= 999.0, "{style:?}: the lines take the width, {lines:?}");
        let controls = doc.rect(".lyrics-stage-now .player-controls").expect("the controls move under the title");
        let title = doc.rect(".lyrics-stage-title").expect("title");
        let next = doc.rect(".lyrics-stage-next").expect("next");
        assert!(title.x <= 70.0 && controls.y >= title.y + title.height - 0.5, "{style:?}: {title:?} {controls:?}");
        assert!(next.x > 500.0, "{style:?}: «Далее» on the right, {next:?}");
        for rect in [&controls, &title, &next] {
            assert!(!overlap(rect, &lines), "{style:?}: {rect:?} covers the lines {lines:?}");
        }
        doc.update(|| ui.settings(|s| s.extensions.lyric_stage_options.artwork = LyricStageArtwork::Left));

        doc.update(|| ui.settings(|s| s.extensions.lyric_stage_options.background = LyricStageBackground::Theme));
        assert!(doc.rect(".lyrics-stage[data-background=\"theme\"]").is_some(), "{style:?}: the theme background");
        doc.assert_tree_consistent();
    }
}

/// The poster and «only the progress» options: the artwork fills the left from top to bottom,
/// the corner keeps the title with a seekable bar and its times, and the lines stay clear of both.
#[test]
fn poster_and_progress_only() {
    use crate::model::{LyricStageArtwork, LyricStageBackground};
    let runtime = runtime();
    let _runtime = runtime.enter();
    for style in STYLES {
        let (mut doc, ui) = stage_in(style, [1280, 720]);
        doc.update(|| ui.settings(|s| {
            s.extensions.lyric_stage_options.artwork = LyricStageArtwork::Poster;
            s.extensions.lyric_stage_options.controls = crate::model::LyricStageControls::Progress;
        }));
        assert!(doc.rect(".lyrics-stage[data-artwork=\"poster\"]").is_some(), "{style:?}");
        assert!(doc.rect(".lyrics-stage-cover").is_none(), "{style:?}: no small cover beside the poster");
        assert!(doc.rect(".player-controls").is_none(), "{style:?}: no buttons, only the progress");
        let bar = doc.rect(".lyrics-stage-now .now-progress .native-slider").expect("the progress bar");
        let times = doc.rect(".lyrics-stage-now .now-times").expect("the times");
        let title = doc.rect(".lyrics-stage-title").expect("title");
        assert!(bar.width >= 300.0 && bar.y > title.y + title.height - 0.5, "{style:?}: {bar:?} under {title:?}");
        assert!(times.y >= bar.y + bar.height - 0.5, "{style:?}: the times under the bar, {times:?} {bar:?}");
        let lines = doc.rect(".lyrics-stage-lines").expect("lines");
        assert!(lines.x >= 1280.0 * 0.4, "{style:?}: the lines on the right, {lines:?}");
        assert!(!overlap(&bar, &lines) && !overlap(&title, &lines), "{style:?}");
        // Over the theme's colour the poster is a picture faded into it.
        doc.update(|| ui.settings(|s| s.extensions.lyric_stage_options.background = LyricStageBackground::Theme));
        let poster = doc.rect(".lyrics-stage-poster").expect("the poster picture");
        assert!(poster.x <= 0.5 && poster.height >= 719.0 && poster.width <= 1280.0 * 0.62 + 0.5, "{style:?}: {poster:?}");
        doc.update(|| ui.settings(|s| s.extensions.lyric_stage_options.controls = crate::model::LyricStageControls::Hidden));
        assert!(doc.rect(".player-controls").is_none() && doc.rect(".now-progress").is_none(), "{style:?}: nothing but the title");
        assert!(doc.rect(".lyrics-stage-title").is_some(), "{style:?}");
        doc.update(|| ui.settings(|s| s.extensions.lyric_stage_options.controls = crate::model::LyricStageControls::Buttons));
        assert!(doc.rect(".lyrics-stage-now .player-controls").is_some(), "{style:?}: the buttons are back");
        doc.assert_tree_consistent();
    }
}

#[test]
fn stage_combines_controls_without_covering_lyrics() {
    use crate::model::{LyricStageArtwork, LyricStageControls};
    let runtime = runtime();
    let _runtime = runtime.enter();
    for [width, height] in [[1280, 720], [900, 640], [640, 480]] {
        let (mut doc, ui) = stage([width, height]);
        for art in [LyricStageArtwork::Left, LyricStageArtwork::Poster, LyricStageArtwork::Hidden] {
            doc.update(|| ui.settings(|s| {
                s.extensions.lyric_stage_options.artwork = art;
                s.extensions.lyric_stage_options.controls = LyricStageControls::Both;
            }));
            let buttons = doc.rect(".player-controls").unwrap();
            let bar = doc.rect(".lyrics-stage-now .now-progress .native-slider").unwrap();
            let next = doc.rect(".lyrics-stage-next").unwrap();
            let lines = doc.rect(".lyric-scroll[data-fade-edges]").unwrap();
            assert!(!overlap(&bar, &buttons), "{art:?}: {bar:?} {buttons:?}");
            for block in [&buttons, &bar, &next] {
                assert!(block.y >= 0.0 && block.y + block.height <= height as f64 + 0.5
                    && !overlap(block, &lines), "{art:?}: {block:?} {lines:?}");
            }
            if width == 1280 && art == LyricStageArtwork::Poster {
                doc.screenshot("stage-both");
            }
        }
    }
}

#[test]
fn stage_returns_to_the_active_vocal_after_scrolling_away() {
    let runtime = runtime();
    let _runtime = runtime.enter();
    let (mut doc, ui) = stage([1000, 700]);
    let timed = (0..60).map(|i| line(i * 6000, "Длинная песня для проверки прокрутки")).collect();
    doc.update(|| ui.update(|p| {
        p.settings.lyrics_follow = true;
        p.lyrics = Some(Ok(Arc::new(Lyrics::new(LyricsContent::Timed(timed), Provider::Lrclib))));
        p.state.status = Playback::Paused;
        p.state.position = 121_000;
    }));
    let tick = |doc: &mut Headless, ms| {
        runtime.block_on(async { tokio::time::sleep(std::time::Duration::from_millis(ms)).await });
        doc.settle();
    };
    tick(&mut doc, 130);
    let viewport = doc.rect(".lyric-scroll").unwrap();
    let middle = viewport.y + viewport.height / 2.0;
    let centered = |doc: &Headless| {
        let active = doc.rect(".lyric-line.active").unwrap();
        (active.y + active.height / 2.0 - middle).abs() < 36.0
    };
    assert!(centered(&doc));
    for offset in [1300.0, -1300.0] {
        doc.wheel_at(viewport.x + 30.0, middle);
        doc.scroll(".lyric-scroll", 0.0, offset);
        tick(&mut doc, 130);
        assert!(!centered(&doc));
        assert!(doc.rect(".lyric-follow").is_some());
        tick(&mut doc, 3100);
        assert!(centered(&doc));
        assert!(doc.rect(".lyric-follow").is_none());
    }
    // Let playback cross into the next line during the hold. It must return to the
    // line now being sung, even if the user browsed several screens ahead.
    at(&mut doc, ui, 123_500);
    tick(&mut doc, 120);
    doc.wheel_at(viewport.x + 30.0, middle);
    doc.scroll(".lyric-scroll", 0.0, 1300.0);
    tick(&mut doc, 140);
    assert!(doc.rect(".lyric-follow").is_some());
    tick(&mut doc, 3100);
    assert!(centered(&doc));
    assert!(doc.rect(".lyric-follow").is_none());
}

/// Every style has the stage's settings: a window in the middle with the options by
/// category, each category's options on its own tab.
#[test]
fn every_style_has_the_stage_settings() {
    let runtime = runtime();
    let _runtime = runtime.enter();
    for style in STYLES {
        let (mut doc, _ui) = stage_in(style, [1280, 800]);
        assert_eq!(doc.rects(".lyrics-stage-actions .icon-button").len(), 4, "{style:?}: import, settings, side panel and close");
        let rect = doc.rect(".lyrics-stage-actions .lyrics-options > .icon-button").expect("the settings button");
        doc.click(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0);
        let modal = doc.rect(".lyrics-options-modal").unwrap_or_else(|| panic!("{style:?}: the window opens"));
        assert!((modal.x + modal.width / 2.0 - 640.0).abs() < 1.0 && (modal.y + modal.height / 2.0 - 400.0).abs() < 1.0,
            "{style:?}: centred: {modal:?}");
        let tabs = doc.texts(".lyrics-options-tab");
        assert_eq!(tabs, ["Экран", "Фон", "Текст", "Синхронизация"], "{style:?}");
        let labels = doc.texts(".lyrics-options-page .setting-row");
        assert!(labels.iter().any(|label| label.contains("Следующий трек")), "{style:?}: {labels:?}");
        assert!(labels.iter().any(|label| label.contains("Название песни слева внизу")), "{style:?}: {labels:?}");
        for (tab, has) in [("background", "Фон"), ("text", "Размывать дальние строки"), ("timing", "Сдвиг")] {
            let tab_rect = doc.rect(&format!(".lyrics-options-tab[data-section=\"{tab}\"]")).unwrap();
            doc.click(tab_rect.x + tab_rect.width / 2.0, tab_rect.y + tab_rect.height / 2.0);
            let labels = doc.texts(".lyrics-options-page .setting-row");
            assert!(labels.iter().any(|label| label.contains(has)), "{style:?} {tab}: {labels:?}");
            assert!(!labels.iter().any(|label| label.contains("Следующий трек")), "{style:?} {tab}: only its own options");
            if style == LyricsStyle::Spicy && tab == "text" {
                assert!(labels.iter().any(|label| label.contains("Анимация текста")), "{labels:?}");
            }
            if style == LyricsStyle::Spicy && tab == "timing" {
                assert!(labels.iter().any(|label| label.contains("Сдвиг для этой песни")), "{labels:?}");
            }
            // The window keeps its size from tab to tab.
            assert_eq!(doc.rect(".lyrics-options-modal"), Some(modal), "{style:?} {tab}");
        }
    }
}

/// Screenshots of the stage for visual review: `JUNIPER_SNAPSHOTS=<folder> cargo test
/// --locked --no-default-features --features blitz-ui stage_snapshots -- --ignored`.
#[test]
#[ignore = "writes PNG screenshots for visual review"]
fn stage_snapshots() {
    let runtime = runtime();
    let _runtime = runtime.enter();
    for style in STYLES {
        for [width, height] in SIZES {
            let (mut doc, ui) = stage_in(style, [width, height]);
            doc.screenshot(&format!("stage-{style:?}-{width}x{height}"));
            // The settings window, each tab.
            doc.update(|| ui.update(|p| p.lyrics_options = true));
            for tab in ["screen", "background", "text", "timing"] {
                if let Some(rect) = doc.rect(&format!(".lyrics-options-tab[data-section=\"{tab}\"]")) {
                    doc.click(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0);
                    doc.screenshot(&format!("stage-{style:?}-{width}x{height}-options-{tab}"));
                }
            }
            doc.update(|| ui.update(|p| p.lyrics_options = false));
            doc.update(|| ui.settings(|s| s.extensions.lyric_stage_options.artwork = crate::model::LyricStageArtwork::Hidden));
            doc.screenshot(&format!("stage-{style:?}-{width}x{height}-no-artwork"));
            doc.update(|| ui.settings(|s| {
                s.extensions.lyric_stage_options.artwork = crate::model::LyricStageArtwork::Poster;
                s.extensions.lyric_stage_options.background = crate::model::LyricStageBackground::Theme;
                s.extensions.lyric_stage_options.controls = crate::model::LyricStageControls::Progress;
            }));
            doc.screenshot(&format!("stage-{style:?}-{width}x{height}-poster"));
        }
    }
}

/// Every stage option flipped at random while the song plays, across styles and window sizes:
/// nothing panics, the document returns to its size for the same options, and one playback tick
/// (the work of a frame while the lines move) stays cheap. `JUNIPER_STAGE_STEPS` lengthens it.
#[test]
fn stage_options_under_random_changes() {
    use crate::model::{LyricStageArtwork, LyricStageBackground, LyricStageControls};
    use std::time::{Duration, Instant};
    let runtime = runtime();
    let _runtime = runtime.enter();
    let steps = std::env::var("JUNIPER_STAGE_STEPS").ok().and_then(|s| s.parse().ok()).unwrap_or(160);
    let mut rng = super::Rng::new(0x5eed_57a6);
    let (mut doc, ui) = stage([1280, 800]);
    let mut counts = std::collections::HashMap::new();
    let mut ticks = Vec::new();
    let mut position = 1_000u64;
    for step in 0..steps {
        let style = STYLES[rng.below(STYLES.len())];
        let artwork = [LyricStageArtwork::Left, LyricStageArtwork::Poster, LyricStageArtwork::Hidden][rng.below(3)];
        let background = [LyricStageBackground::Artwork, LyricStageBackground::Theme][rng.below(2)];
        let controls = [LyricStageControls::Buttons, LyricStageControls::Progress, LyricStageControls::Hidden, LyricStageControls::Both][rng.below(4)];
        let (blur, grain, up_next) = (rng.chance(50), rng.chance(50), rng.chance(50));
        doc.update(|| ui.settings(|s| {
            s.extensions.lyrics_style = style;
            let options = &mut s.extensions.lyric_stage_options;
            options.artwork = artwork;
            options.background = background;
            options.controls = controls;
            options.blur_lines = blur;
            options.grain = grain;
            options.up_next = up_next;
        }));
        if rng.chance(10) {
            let sizes = [[1280, 800], [900, 640], [1920, 1080], [640, 480], [1440, 900]];
            let [width, height] = sizes[rng.below(sizes.len())];
            doc.resize(width, height);
        }
        // A few ticks of playback; long jumps are seeks.
        for _ in 0..3 {
            position = if rng.chance(8) { rng.below(245_000) as u64 } else { (position + 250) % 245_000 };
            let started = Instant::now();
            at(&mut doc, ui, position);
            ticks.push(started.elapsed());
        }
        assert!(doc.rect(".lyrics-stage").is_some(), "step {step}: the stage is gone");
        let key = format!("{style:?} {artwork:?} {background:?} {controls:?} {blur} {grain} {up_next}");
        let count = doc.node_count();
        // The same options give the same document, whatever came before (within a few nodes for
        // the active line's words and the Up Next block, which depend on the position).
        let first = *counts.entry(key.clone()).or_insert(count);
        assert!(count.abs_diff(first) <= 64, "step {step}: {key} grew the document from {first} to {count}");
        if step % 40 == 0 {
            doc.assert_tree_consistent();
        }
    }
    doc.assert_tree_consistent();
    ticks.sort();
    let median = ticks[ticks.len() / 2];
    let worst = ticks[ticks.len() * 99 / 100];
    eprintln!("stage tick: median {median:?}, p99 {worst:?} over {} ticks", ticks.len());
    // Debug builds of the app itself are slow; this only catches work that grows out of hand.
    assert!(median < Duration::from_millis(250), "a playback tick takes {median:?}");
}

/// Spicy Lyrics with its «cover colours» background (no native backdrop): the poster is still
/// there, as a picture faded into the stage (it used to vanish: the stage expected the native
/// backdrop, which draws nothing in this mode, to paint it).
#[test]
fn the_poster_shows_over_every_spicy_background() {
    use crate::model::{LyricStageArtwork, LyricsBackground};
    let runtime = runtime();
    let _runtime = runtime.enter();
    for background in [LyricsBackground::Color, LyricsBackground::None] {
        let (mut doc, ui) = stage_in(LyricsStyle::Spicy, [1428, 874]);
        doc.update(|| ui.settings(|s| {
            s.extensions.lyric_stage_options.artwork = LyricStageArtwork::Poster;
            s.extensions.spicy_lyrics.artwork_background = true;
            s.extensions.spicy_lyrics.background = background;
        }));
        let poster = doc.rect(".lyrics-stage-poster > .cover").unwrap_or_else(|| panic!("{background:?}: no poster"));
        assert!(poster.height >= 873.0 && poster.width >= 500.0, "{background:?}: {poster:?}");
    }
}

/// A press near the top-right buttons, or in the gaps between them, is never taken by the
/// window-drag strip: a drag swallows the release, so the button the user aimed at did nothing.
#[test]
fn the_stage_buttons_corner_never_drags_the_window() {
    let runtime = runtime();
    let _runtime = runtime.enter();
    for style in STYLES {
        for [width, height] in SIZES {
            let (doc, _ui) = stage_in(style, [width, height]);
            let buttons = doc.rects(".lyrics-stage-actions .icon-button");
            assert_eq!(buttons.len(), 4);
            for button in &buttons {
                assert!(button.width == 32.0 && button.height == 32.0 && button.y == buttons[0].y,
                    "{style:?}: the four buttons are one size on one line: {buttons:?}");
            }
            let left = buttons.iter().map(|b| b.x).fold(f64::MAX, f64::min) - 12.0;
            let bottom = buttons.iter().map(|b| b.y + b.height).fold(f64::MIN, f64::max);
            let mut y = 0.0;
            while y <= bottom {
                let mut x = left;
                while x < f64::from(width) {
                    let hit = doc.elements_at(x, y);
                    assert!(!hit.iter().any(|e| e.contains("lyrics-window-drag")),
                        "{style:?} {width}x{height}: a press at {x},{y} drags the window");
                    x += 2.0;
                }
                y += 2.0;
            }
            for button in &buttons {
                let hit = doc.elements_at(button.x + 3.0, button.y + button.height / 2.0);
                assert!(hit.iter().any(|e| e.starts_with("button")), "{style:?}: the button's edge is pressable: {hit:?}");
            }
        }
    }
}


/// A word-synced line breaks on the painter as in the DOM at every width, including where its
/// first line fills the row's box exactly («…Get your / mood right, uh» ran into the next row
/// at one window width).
#[test]
fn a_word_synced_line_paints_on_the_lines_its_row_holds() {
    let runtime = runtime();
    let _runtime = runtime.enter();
    let (mut doc, ui) = stage([1280, 800]);
    let texts = ["****, why you trippin'? Get your mood right, uh", "Shawty look good in the moonlight",
        "All these pussy **** so bad mind, uh", "Spotlight, moonlight"];
    doc.update(|| ui.update(|p| {
        let timed = texts.iter().enumerate().map(|(i, text)| {
            let start = i as u64 * 4_000;
            let mut line = line(start, text);
            line.words = text.split_inclusive(' ').enumerate().map(|(n, part)| crate::lyrics::Word {
                time: start + n as u64 * 300, end: Some(start + n as u64 * 300 + 300),
                text: part.into(), ..Default::default()
            }).collect();
            line.end = Some(start + 3_900);
            line
        }).collect();
        p.lyrics = Some(Ok(Arc::new(Lyrics::new(LyricsContent::Timed(timed), Provider::Lrclib))));
    }));
    let size = ui.player.peek().settings.lyrics_size;
    let font_size = (size * 1.65).clamp(21.0, 56.0);
    let line_height = f64::from(font_size) * 1.26;
    for width in (620..=1400).step_by(7) {
        doc.resize(width, 800);
        let rows = doc.rects(".lyric-row > .lyric-line .lyric-gpu-row");
        let texts = doc.texts(".lyric-row > .lyric-line .lyric-gpu-row");
        for (rect, text) in rows.iter().zip(&texts) {
            let held = (rect.height / line_height).round() as usize;
            let painted = crate::desktop::lyric_sync::painted_lines(text, font_size, rect.width, rect.height);
            assert_eq!(painted, held, "{width}: «{text}» in {rect:?}");
        }
    }
}

#[test]
fn zero_duration_ttml_cues_still_highlight_until_next_line() {
    let runtime = runtime();
    let _runtime = runtime.enter();
    let (mut doc, ui) = stage_in(LyricsStyle::Beautiful, [1116, 802]);
    let tick = |doc: &mut Headless, ms| {
        runtime.block_on(async { tokio::time::sleep(std::time::Duration::from_millis(ms)).await });
        doc.settle();
    };
    let ttml = r#"<tt><body><div>
        <p begin="20.83s" end="20.83s">Детка горит, в крови гламур</p>
        <p begin="23.59s" end="23.59s">На мне Париж — месье, bonjour</p>
        <p begin="26.46s" end="26.46s">Слезы на шелка</p>
    </div></body></tt>"#;
    let parsed = crate::lyrics::parse_any(ttml.as_bytes()).pop().unwrap();
    doc.update(|| ui.update(|p| {
        p.lyrics_id += 1;
        p.lyrics = Some(Ok(Arc::new(parsed)));
    }));
    at(&mut doc, ui, 22_000);
    tick(&mut doc, 80);
    assert_eq!(doc.text(".lyric-line.active").as_deref(), Some("Детка горит, в крови гламур"));
    assert_eq!(doc.color(".lyric-line.active"), Some([245, 246, 251, 255]));
    at(&mut doc, ui, 24_500);
    tick(&mut doc, 80);
    assert_eq!(doc.text(".lyric-line.active").as_deref(), Some("На мне Париж — месье, bonjour"));
    assert_eq!(doc.color(".lyric-line.active"), Some([245, 246, 251, 255]));
}

/// The favourite and the volume sit beside the title, clear of the lines, and the volume opens.
#[test]
fn the_title_row_has_the_favourite_and_the_volume() {
    let runtime = runtime();
    let _runtime = runtime.enter();
    for [width, height] in [[1280, 800], [640, 480]] {
        let (mut doc, _ui) = stage([width, height]);
        let buttons = doc.rects(".lyrics-stage-quick .icon-button");
        assert_eq!(buttons.len(), 2, "favourite and volume at {width}x{height}");
        let lines = doc.rect(".lyric-scroll[data-fade-edges]").unwrap();
        for button in &buttons {
            assert!(button.width >= 28.0 && !overlap(button, &lines), "{button:?} {lines:?}");
        }
        let volume = &buttons[1];
        doc.click(volume.x + volume.width / 2.0, volume.y + volume.height / 2.0);
        let body = doc.rect(".volume-body").expect("the volume opens");
        let title = doc.rect(".lyrics-stage-title").expect("song title");
        assert!(!overlap(&body, &title), "volume covers the title at {width}x{height}");
        assert!(body.x >= 0.0 && body.y >= 0.0
            && body.x + body.width <= width as f64 + 0.5 && body.y + body.height <= height as f64 + 0.5, "{body:?}");
        doc.screenshot(&format!("stage-volume-{width}x{height}"));
    }
}

#[test]
fn q_on_a_track_menu_fills_the_own_queue() {
    let runtime = runtime();
    let _runtime = runtime.enter();
    let mut player = app_player();
    player.state.status = Playback::Paused;
    player.settings.queue.upcoming = (2..=5)
        .map(|n| Track { id: n.to_string(), title: format!("Song {n}"), artist: "Artist".into(), duration: 180_000, ..Track::default() })
        .collect();
    let (mut doc, ui) = open_with(player, 1100, 720);
    doc.update(|| ui.update(|p| p.toggle_queue_panel()));
    doc.settle();
    for (row, id) in [(2, "4"), (3, "5")] {
        let rows = doc.rects(".listen-panel .track-row");
        // Their own queue is listed first, so the other rows move down as it grows.
        let rect = &rows[ui.player.peek().settings.queue.upcoming.iter().filter(|track| track.queued_by_user).count() + row];
        doc.right_click(rect.x + 60.0, rect.y + rect.height / 2.0);
        doc.settle();
        doc.screenshot(&format!("own-queue-menu-{id}"));
        doc.update(|| super::super::super::controls::native_shortcut(ui, Key::Character("q".into()), Modifiers::empty()));
        doc.settle();
        assert!(ui.player.peek().settings.queue.upcoming.iter().any(|track| track.queued_by_user && track.id == id));
    }
    let own: Vec<_> = ui.player.peek().settings.queue.upcoming.iter().filter(|track| track.queued_by_user).map(|track| track.id.clone()).collect();
    assert_eq!(own, ["4", "5"], "each goes after the last");
    assert_eq!(ui.player.peek().settings.queue.upcoming.iter().map(|t| t.id.clone()).collect::<Vec<_>>(),
        ["4", "5", "2", "3", "4", "5"], "play order matches the two visible groups");
    assert_eq!(doc.rects(".listen-panel .track-row").len(), 6, "the songs added from the list stay in it too");
    assert_eq!(doc.rects(".listen-panel .own-queue .track-row").len(), 2);
    doc.screenshot("own-queue-block");

    // With the panel shut, the first song of a new queue opens it.
    doc.update(|| ui.update(|p| {
        p.clear_own_queue();
        p.toggle_queue_panel();
        p.show_history = true;
        let track = p.settings.queue.upcoming[0].clone();
        p.track_action(&track, crate::desktop::player::TrackAction::Queue);
    }));
    doc.settle();
    assert!(!ui.player.peek().show_history);
    assert_eq!(doc.rects(".listen-panel .own-queue .track-row").len(), 1);
}

#[test]
fn the_saved_ttml_window_opens_over_the_full_screen_lyrics() {
    let runtime = runtime();
    let _runtime = runtime.enter();
    let (mut doc, ui) = stage([1100, 720]);
    doc.update(|| ui.update(|p| p.ttml_manager = Some(vec![crate::lyrics::custom::Entry::song(p.settings.queue.current.as_ref().unwrap())])));
    doc.settle();
    doc.screenshot("saved-ttml-window");
    let prompt = doc.rect(".ttml-modal > .button").expect("delete-all button");
    doc.click(prompt.x + prompt.width / 2.0, prompt.y + prompt.height / 2.0);
    doc.settle();
    let cancel = doc.rect(".ttml-modal .modal-actions > .button").expect("confirmation");
    doc.click(cancel.x + cancel.width / 2.0, cancel.y + cancel.height / 2.0);
    doc.settle();
    assert_eq!(ui.player.peek().ttml_manager.as_ref().unwrap().len(), 1);
    assert!(doc.rect(".ttml-modal .modal-actions").is_none());
    let buttons = doc.rects(".dialog button, [role=dialog] button, .modal button");
    let close = buttons.first().expect("the window has its buttons");
    doc.click(close.x + close.width / 2.0, close.y + close.height / 2.0);
    doc.settle();
    assert!(ui.player.peek().ttml_manager.is_none(), "the window takes the click, above the lyrics");
}

#[test]
fn duet_pause_follows_the_next_vocal_and_motion_respects_settings() {
    let runtime = runtime();
    let _runtime = runtime.enter();
    let (mut doc, ui) = stage([1100, 720]);
    doc.update(|| ui.update(|p| {
        p.lyrics_id += 1;
        let mut next = line(18_000, "Second");
        next.opposite_aligned = true;
        p.lyrics = Some(Ok(Arc::new(Lyrics::new(
            LyricsContent::Timed(vec![line(0, "First"), next]), Provider::Lrclib))));
        let t = p.settings.queue.current.as_ref().unwrap();
        let key = format!("{}\0{}\0{}\0", t.store, t.artist, t.album);
        p.receive(Event::StageMotion(key, Some("https://mvod.itunes.apple.com/a/master.m3u8".into())));
    }));
    at(&mut doc, ui, 9_000);
    runtime.block_on(tokio::time::sleep(std::time::Duration::from_millis(80)));
    doc.settle();
    let gap = doc.rect(".lyric-break[data-opposite=true]").expect("duet pause");
    let dots = doc.rect(".lyric-break .lyric-instrumental").expect("waiting dots");
    assert!(dots.x > gap.x + gap.width / 2.0);
    let clip = ".lyrics-stage-cover [data-motion-size=large]";
    if cfg!(windows) && crate::desktop::motion_allowed(&ui.player.peek().settings) {
        assert!(doc.rect(clip).is_some());
    }
    doc.update(|| ui.settings(|s| s.motion_artwork = false));
    doc.settle();
    assert!(doc.rect(clip).is_none());
    assert!(doc.rect(".lyrics-stage-cover .cover").is_some());
}

#[test]
fn saved_lyrics_play_the_selected_track_and_keep_card_times_visible() {
    let runtime = runtime();
    let _runtime = runtime.enter();
    let (mut doc, ui) = open(1100, 720);
    doc.update(|| ui.update(|p| {
        p.ttml_manager = Some(vec![crate::lyrics::custom::Entry::song(&p.settings.queue.upcoming[1])]);
    }));
    doc.settle();
    let play = doc.rect(".kept-play").unwrap();
    doc.click(play.x + play.width / 2.0, play.y + play.height / 2.0);
    doc.settle();
    assert!(ui.player.peek().ttml_manager.is_none());
    assert_eq!(ui.player.peek().settings.queue.current.as_ref().unwrap().id, "3");
    let times = doc.rect(".now > .now-times").unwrap();
    assert!(times.width > 0.0 && times.height > 0.0);
}
