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
    assert_eq!(buttons.len(), 3, "settings, side panel and close");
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
    assert!(doc.rect(".lyrics-stage-actions .lyrics-options[data-open=\"true\"]").is_some(), "the settings open");
    doc.click(x, y);
    assert!(doc.rect(".lyrics-stage-actions .lyrics-options[data-open=\"false\"]").is_some(), "and close again");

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
            let painted = crate::desktop::lyric_sync::painted_lines(text, font_size, rect.width as f32);
            assert_eq!(painted, held, "{width}: «{text}» in {rect:?}");
            wrapped += usize::from(held > 1);
        }
    }
    assert!(wrapped > 0, "the long line wraps at some width");
}
