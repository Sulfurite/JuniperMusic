//! Playback-clock driven lyric rows shared by the desktop renderers.
//!
//! The Spicy Lyrics style adapts GamerNation12/spicetify-extensions (spicy-lyrics at 8ee3121b),
//! AGPL-3.0; see assets/third-party/spicy-lyrics/LICENSE.

mod animation;
mod background;
mod gpu;
#[cfg(test)]
pub(super) use gpu::painted_lines;
mod preferences;

use super::Ui;
use crate::{
    i18n::t,
    lyrics::{Line, Lyrics, LyricsContent, Word},
    model::{LyricsRenderer, LyricsRomanization, Playback},
};
use animation::{
    Cue, DotMotion, Frame, Kind, Mode, Motion, SIMPLE_MODE_LAG_MS, dot, dot_cues, dot_group_scale,
    letters,
};
use dioxus::prelude::*;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

pub(in crate::desktop) use preferences::{
    LyricsBackgroundOptions, LyricsTextOptions, LyricsTimingOptions,
};
pub(super) use preferences::{Attribution, LyricsBackdrop, TrackOffset, static_lyrics};

const IDLE: Duration = Duration::from_millis(100);
/// Give the listener time to read, then return even from several screens away.
const MANUAL_SCROLL_HOLD: Duration = Duration::from_secs(3);
const SETTLE_MILLIS: u64 = 600;
pub(super) const SCROLL_ID: &str = "juniper-lyric-scroll";

fn checked_gpu<T>(device: &wgpu::Device, paint: impl FnOnce() -> T) -> Option<T> {
    device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    device.push_error_scope(wgpu::ErrorFilter::Internal);
    device.push_error_scope(wgpu::ErrorFilter::Validation);
    let result = paint();
    let errors = [
        pollster::block_on(device.pop_error_scope()),
        pollster::block_on(device.pop_error_scope()),
        pollster::block_on(device.pop_error_scope()),
    ];
    if let Some(error) = errors.into_iter().flatten().next() {
        crate::journal::error("lyrics", format!("GPU error: {error}"));
        return None;
    }
    Some(result)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Cursor {
    started: Option<usize>,
    singing: Option<usize>,
}

impl Cursor {
    fn at(entries: &[Entry], position: u64) -> Self {
        let started = entries
            .partition_point(|entry| entry.start <= position)
            .checked_sub(1);
        let singing = started.and_then(|last| entries[..=last].iter().rposition(|row| position < row.end));
        Self { started, singing }
    }

    fn line(self, entries: &[Entry], index: usize, position: u64) -> LineState {
        let entry = entries[index];
        let active = entry.start <= position && position < entry.end;
        let past = !active && entry.end <= position;
        let settling = past && entry.line.is_some() && position - entry.end < SETTLE_MILLIS;
        let distance = self
            .started
            .map_or(index.min(6), |started| started.abs_diff(index).min(6));
        LineState {
            active,
            past,
            settling,
            distance,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LineState {
    active: bool,
    past: bool,
    settling: bool,
    distance: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Entry {
    start: u64,
    end: u64,
    line: Option<usize>,
}

/// How far back the playback clock may step without counting as a seek.
const CLOCK_JITTER_MS: u64 = 60;

/// Whether the clock moved from `last` to `position` in `elapsed` ms by a seek rather than
/// by playing: backwards past the jitter of a fresh core report, or further than time allows.
fn is_seek(last: u64, position: u64, elapsed: u64) -> bool {
    last.saturating_sub(position) > CLOCK_JITTER_MS || position.abs_diff(last) > elapsed.saturating_add(225)
}

fn background_start(group: &crate::lyrics::VocalGroup) -> Option<u64> {
    group.time.into_iter().chain(group.words.first().map(|word| word.time)).min()
}

impl Entry {
    fn collect(
        lines: &[Line],
        duration: u64,
        spicy: bool,
        minimal: bool,
    ) -> Vec<Self> {
        let gap = if minimal { 5000 } else { 3000 };
        let mut entries = Vec::with_capacity(lines.len());
        let mut covered_until = 0;
        let mut previous_start = 0;
        for (index, line) in lines.iter().enumerate() {
            // Only Spicy renders backing vocals. Use the first audible cue before
            // inserting pauses, without moving the lead or reordering rows.
            let mut start = line.time;
            if spicy && !line.text.is_empty()
                && let Some(early) = line.background.iter().filter_map(background_start).min()
            {
                start = start.min(early.max(previous_start));
            }
            previous_start = start;
            if spicy && start.saturating_sub(covered_until) >= gap {
                entries.push(Self {
                    start: covered_until,
                    end: start,
                    line: None,
                });
            }
            let fallback_end = if duration > line.time {
                duration
            } else if !line.text.is_empty() {
                line.time.saturating_add(10_000)
            } else {
                line.time
            };
            let next = lines[index + 1..]
                .iter()
                .find(|other| other.time > line.time)
                .map_or(fallback_end, |other| other.time);
            // The row lasts until its last word, lead or background, is sung: a line whose own
            // end comes before its last word's showed that word sung while it was still sung.
            let vocal_end = line
                .background
                .iter()
                .flat_map(|group| {
                    group
                        .end
                        .into_iter()
                        .chain(group.words.iter().filter_map(|word| word.end))
                })
                .chain(line.words.iter().filter_map(|word| word.end))
                .max()
                .unwrap_or_default();
            let end = line
                .end
                .filter(|&end| end > line.time)
                .unwrap_or(next)
                .max(vocal_end)
                .max(line.time);
            entries.push(Self {
                start,
                end,
                line: (!line.text.is_empty()).then_some(index),
            });
            covered_until = covered_until.max(end);
        }
        entries
    }
}

#[derive(Clone)]
pub(super) struct SharedLyrics(pub(super) Arc<Lyrics>);

impl PartialEq for SharedLyrics {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl SharedLyrics {
    fn lines(&self) -> &[Line] {
        match &self.0.content {
            LyricsContent::Timed(lines) => lines,
            _ => &[],
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct LineOptions {
    pub(super) seekable: bool,
    pub(super) spicy: bool,
    pub(super) romanization: LyricsRomanization,
    pub(super) translation: bool,
    pub(super) renderer: LyricsRenderer,
    pub(super) offset: i64,
    pub(super) duration: u64,
    pub(super) animate: bool,
    pub(super) early_scroll: bool,
    pub(super) highlight_on_hover: bool,
    pub(super) frame_rate: u8,
    pub(super) font_size: f32,
    /// Simple Lyrics Mode.
    pub(super) simple: bool,
    /// Minimal Lyrics Mode on the full-window stage.
    pub(super) minimal: bool,
    /// Rows away from the sung one are blurred by their distance.
    pub(super) blur: bool,
}

impl LineOptions {
    fn mode(self) -> Mode {
        Mode {
            renderer: self.renderer,
            animate: self.animate,
            simple: self.spicy && self.simple && self.renderer == LyricsRenderer::Spring,
        }
    }
}

#[derive(Clone)]
struct Clock {
    frame: Rc<Cell<Frame>>,
    wake: Signal<u64>,
    row: Memo<(u64, Cursor)>,
    manual_scroll: Signal<bool>,
}

impl PartialEq for Clock {
    fn eq(&self, other: &Self) -> bool {
        self.wake == other.wake
    }
}

fn line_id(index: usize) -> String {
    format!("juniper-lyric-row-{index}")
}

fn mark_manual(mut deadline: Signal<Option<Instant>>) {
    deadline.set(Some(Instant::now() + MANUAL_SCROLL_HOLD));
}

#[component]
pub(super) fn TimedLines(
    lyrics: SharedLyrics,
    size: f32,
    hide_past: bool,
    options: LineOptions,
) -> Element {
    let ui = use_context::<Ui>();
    let active_lyrics = lyrics.clone();
    let rows = use_memo(use_reactive!(|(active_lyrics, options, hide_past)| {
        Rc::new(Entry::collect(
            active_lyrics.lines(),
            options.duration,
            options.spicy,
            hide_past,
        ))
    }));
    let boundaries = use_memo(move || {
        let mut points = rows()
            .iter()
            .flat_map(|entry| [entry.start, entry.end, entry.end.saturating_add(SETTLE_MILLIS)])
            .collect::<Vec<_>>();
        points.sort_unstable();
        points.dedup();
        points
    });
    let frame = use_hook(|| Rc::new(Cell::new(Frame::default())));
    let mut wake = use_signal(|| 0u64);
    let mut row_position = use_signal(|| 0u64);
    let mut manual_scroll = use_signal(|| false);
    let mut manual_until = use_signal(|| None::<Instant>);
    let mut live_options = use_signal(|| options);
    if *live_options.peek() != options {
        live_options.set(options);
    }
    let window = super::shell::use_window();

    super::shell::use_window_events({
        let window = window.clone();
        move |event| {
            if let super::shell::WindowEvent::Wheel { x, y } = event {
                let window = window.clone();
                spawn(async move {
                    if let Some(rect) = window.measure(SCROLL_ID.to_owned()).await
                        && x >= rect.x
                        && x <= rect.x + rect.width
                        && y >= rect.y
                        && y <= rect.y + rect.height
                    {
                        mark_manual(manual_until);
                    }
                });
            }
        }
    });
    let clock = Clock {
        frame: frame.clone(),
        wake,
        row: use_memo(move || {
            let position = row_position();
            (position, Cursor::at(&rows.read(), position))
        }),
        manual_scroll,
    };
    let redraw_window = window.clone();
    use_future(move || {
        let frame = frame.clone();
        let window = redraw_window.clone();
        async move {
            let mut last_time = Instant::now();
            let mut deadline = last_time;
            let mut last_position = None;
            let mut last_follow = None;
            let mut last_playing = false;
            loop {
                let options = *live_options.peek();
                let (position, playing, following) = {
                    let player = ui.player.peek();
                    let status = player.state.status;
                    (
                        player.position().saturating_add_signed(options.offset),
                        status == Playback::Playing,
                        player.settings.lyrics_follow
                            && matches!(status, Playback::Playing | Playback::Paused),
                    )
                };
                let now = Instant::now();
                let elapsed = now.duration_since(last_time);
                let reset = last_position.is_none_or(|last| is_seek(last, position, elapsed.as_millis() as u64));
                // A fresh core report can lag the interpolated clock slightly. Hold the
                // edge until it catches up, but honour a pause or seek immediately.
                let position = if playing && last_playing && !reset {
                    position.max(last_position.unwrap_or_default())
                } else {
                    position
                };
                let held = manual_until.peek().is_some_and(|until| now < until);
                if *manual_scroll.peek() != held {
                    manual_scroll.set(held);
                }
                let early =
                    u64::from(options.early_scroll && options.spicy && options.animate && playing)
                        * 250;
                let next = if following && !held {
                    let cursor = Cursor::at(&rows.peek(), position.saturating_add(early));
                    cursor.singing.or(cursor.started)
                } else {
                    None
                };
                if let Some(index) = next && (next != last_follow || reset) {
                    window.scroll_into_view(SCROLL_ID, &line_id(index), options.animate);
                }
                last_follow = next;
                if last_position != Some(position) || playing != last_playing {
                    let lag = if options.mode().simple {
                        SIMPLE_MODE_LAG_MS
                    } else {
                        0
                    };
                    frame.set(Frame {
                        position: position.saturating_sub(lag),
                        dt: elapsed.as_secs_f64().min(0.1),
                        reset,
                    });
                    if *wake.peek() != position {
                        wake.set(position);
                    }
                    let points = boundaries.peek();
                    let previous = *row_position.peek();
                    if points.partition_point(|&point| point <= previous)
                        != points.partition_point(|&point| point <= position)
                    {
                        row_position.set(position);
                    }
                    if options.spicy {
                        window.redraw();
                    }
                }
                last_time = now;
                last_position = Some(position);
                // Schedule against the preceding deadline so UI work and timer
                // jitter don't accumulate. Skip missed frames after a long stall.
                let period = if playing && window.is_visible() {
                    Duration::from_secs_f64(1.0 / f64::from(options.frame_rate.clamp(24, 60)))
                } else {
                    IDLE
                };
                deadline += period;
                if deadline <= now {
                    deadline = now + period;
                }
                tokio::time::sleep_until(deadline.into()).await;
                last_playing = playing;
            }
        }
    });

    let entries = rows();
    let duet = options.spicy && lyrics.lines().iter().any(|line| line.opposite_aligned);
    let follow_back = manual_scroll();
    let renderer = match options.renderer {
        LyricsRenderer::Spring => "spring",
        LyricsRenderer::Bloom => "bloom",
    };
    rsx! {
        div { class: "lyric-text", style: "--lyric-size:{size}px",
            "data-hide-past": hide_past.to_string(),
            "data-manual-scroll": follow_back.to_string(),
            "data-duet": duet.to_string(), "data-renderer": renderer,
            "data-highlight": options.highlight_on_hover.to_string(),
            "data-gpu": options.spicy.to_string(),
            onwheel: move |_| mark_manual(manual_until),
            for (index, entry) in entries.iter().copied().enumerate() {
                LyricLine { key: "{index}", lyrics: lyrics.clone(), index, entries: entries.clone(), entry, options, clock: clock.clone() }
            }
        }
        if follow_back {
            button { class: "button lyric-follow", onclick: move |_| {
                manual_until.set(None);
                manual_scroll.set(false);
            }, {t("К текущей строке")} }
        }
    }
}

fn line_seek(start: u64, offset: i64) -> u64 {
    // Include the first consonant even when the line's timestamp is slightly late.
    start.saturating_add_signed(offset.saturating_neg()).saturating_sub(100)
}

#[test]
fn line_seek_includes_preroll_after_applying_calibration() {
    assert_eq!(line_seek(50, 0), 0);
    assert_eq!(line_seek(2000, 100), 1800);
    assert_eq!(line_seek(2000, -100), 2000);
}

#[component]
fn LyricLine(
    lyrics: SharedLyrics,
    index: usize,
    entries: Rc<Vec<Entry>>,
    entry: Entry,
    options: LineOptions,
    clock: Clock,
) -> Element {
    let ui = use_context::<Ui>();
    let id = line_id(index);
    let row = clock.row;
    let opposite = entry.line.is_none() && options.spicy && entries[index + 1..].iter().find_map(|e| e.line)
        .is_some_and(|next| lyrics.lines()[next].opposite_aligned);
    let state = use_memo(use_reactive!(|(entries, index)| {
        let (position, cursor) = row();
        cursor.line(&entries, index, position)
    }));
    let state = state();
    let LineState {
        past,
        active,
        settling,
        distance,
    } = state;
    let Some(line_index) = entry.line else {
        return rsx! {
            div { id, class: if active { "lyric-break active" } else { "lyric-break" },
                "data-opposite": opposite.to_string(),
                if active { Interlude { entry, clock, options } }
            }
        };
    };
    let line = &lyrics.lines()[line_index];
    let seek = line_seek(entry.start, options.offset);
    let class = if active {
        "lyric-line active"
    } else {
        "lyric-line"
    };
    let blur = if options.spicy && options.blur {
        (distance as f64 * 1.25).min(6.83)
    } else {
        0.0
    };
    let bilingual = options.spicy && options.romanization != LyricsRomanization::Off;
    let replace = bilingual
        && options.romanization == LyricsRomanization::Replace
        && line.romanized.is_some();
    let top = vocal(
        &line.text,
        &line.words,
        if replace {
            line.romanized.as_deref()
        } else {
            None
        },
        Cue {
            start: line.time,
            end: line.end.unwrap_or(entry.end),
            letter: None,
        },
        options,
        false,
    );
    rsx! {
        div { id, class: "lyric-row",
            "data-past": past.to_string(), "data-active": active.to_string(),
            "data-settling": settling.to_string(), "data-near": (distance <= 1).to_string(),
            "data-opposite": (options.spicy && line.opposite_aligned).to_string(),
            style: "--lyric-blur:{blur:.2}px",
            button { class, dir: "auto",
                "data-past": past.to_string(), "data-near": (distance <= 1).to_string(),
                "aria-current": active.to_string(), disabled: !options.seekable,
                onclick: move |_| ui.transport(|p| p.seek_from_lyrics(seek)),
                Vocal { visual: top, options, clock: clock.clone(), state, opposite: line.opposite_aligned, scale: 1.0 }
                if bilingual && options.romanization == LyricsRomanization::Under && let Some(text) = &line.romanized {
                    span { class: "lyric-secondary",
                        Vocal { visual: vocal(&line.text, &line.words, Some(text),
                            Cue { start: line.time, end: entry.end, letter: None }, options, false),
                            options, clock: clock.clone(), state, opposite: line.opposite_aligned, scale: 0.55,
                        }
                    }
                }
                if options.spicy && options.translation && let Some(text) = &line.translated {
                    span { class: "lyric-secondary", "{text}" }
                }
            }
            if options.spicy {
                for (group_index, group) in line.background.iter().enumerate() {
                    {
                        let start = background_start(group).unwrap_or(entry.start);
                        let end = group.end.or_else(|| group.words.last().and_then(|word| word.end)).unwrap_or(entry.end);
                        let romanized = (bilingual && options.romanization == LyricsRomanization::Replace).then_some(group.romanized.as_deref()).flatten();
                        rsx! {
                            div { key: "{group_index}", class: "lyric-bg-line", dir: "auto",
                                Vocal { visual: vocal(&group.text, &group.words, romanized,
                                    Cue {start, end, letter: None}, options, true),
                                    options, clock: clock.clone(), state, opposite: line.opposite_aligned, scale: 0.75,
                                }
                                if bilingual && options.romanization == LyricsRomanization::Under && let Some(text) = &group.romanized {
                                    span { class: "lyric-secondary", "{text}" }
                                }
                                if options.translation && let Some(text) = &group.translated {
                                    span { class: "lyric-secondary", "{text}" }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[derive(Clone, PartialEq)]
struct VocalText(Rc<VocalData>);

#[derive(PartialEq)]
struct VocalData {
    text: String,
    cue: Cue,
    segments: Vec<Segment>,
    /// Syllables; a segment is either a whole syllable or one of its letters.
    groups: Vec<Group>,
    line_synced: bool,
    background: bool,
}

#[derive(Clone, PartialEq)]
struct Segment {
    range: std::ops::Range<usize>,
    cue: Cue,
    group: usize,
}

impl VocalData {
    fn kind(&self, segment: &Segment) -> Kind {
        if self.line_synced {
            Kind::Line
        } else if segment.cue.letter.is_some() {
            Kind::Letter
        } else {
            Kind::Word
        }
    }
}

#[derive(Clone, PartialEq)]
struct Group {
    /// The syllable's own timing.
    cue: Cue,
    origin: Origin,
    /// Split into letters ("letter group").
    letters: bool,
}

/// `transform-origin` of a syllable: parts of one word scale towards each other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Origin {
    Left,
    Center,
    Right,
}

impl Origin {
    fn of(part_of_word: impl Fn(usize) -> bool, index: usize, count: usize) -> Self {
        // The last syllable of a line is never marked as part of a word.
        let part = |index: usize| index + 1 < count && part_of_word(index);
        match (index > 0 && part(index - 1), part(index)) {
            (false, true) => Self::Right,
            (true, false) => Self::Left,
            _ => Self::Center,
        }
    }
}

fn vocal(
    text: &str,
    words: &[Word],
    romanized: Option<&str>,
    row: Cue,
    options: LineOptions,
    background: bool,
) -> VocalText {
    let synced_romanization = romanized.is_some() && words.iter().all(|word| {
        word.text.trim().is_empty() || word.romanized.as_ref().is_some_and(|s| !s.trim().is_empty())
    });
    // TTML may close a vocal before the end of the last syllable. A background
    // vocal in the same row can have a different end from the lead.
    let row = Cue {
        end: words.iter().filter_map(|word| word.end).fold(row.end, u64::max),
        ..row
    };
    let mut vocal = VocalData {
        text: String::new(),
        cue: row,
        segments: Vec::new(),
        groups: Vec::new(),
        line_synced: false,
        background,
    };
    let simple = options.mode().simple;
    let words = if romanized.is_some() && !synced_romanization {
        &[]
    } else {
        words
    };
    if words.is_empty() {
        vocal.text.push_str(romanized.unwrap_or(text));
        vocal.segments.push(Segment {
            range: 0..vocal.text.len(),
            cue: row,
            group: 0,
        });
        vocal.groups.push(Group {
            cue: row,
            origin: Origin::Left,
            letters: false,
        });
        vocal.line_synced = true;
    } else {
        let mut started = 0;
        for (index, word) in words.iter().enumerate() {
            // One word at a time, in the order of the text: a word sung on into the next one
            // ends as the next begins. Overlapping words made the light leap from the middle
            // of one word to the start of the next, and the next word's letters lit at once.
            let start = word.time.max(started);
            let next = words.get(index + 1).map(|next| next.time);
            let end = word
                .end
                .filter(|&end| end > start)
                .or(next)
                .unwrap_or(row.end)
                .min(next.filter(|&next| next > start).unwrap_or(u64::MAX))
                .max(start);
            started = start;
            let cue = Cue {
                start,
                end,
                letter: None,
            };
            let text = if synced_romanization {
                word.romanized.as_deref().unwrap_or(word.text.as_str())
            } else {
                &word.text
            };
            let start = vocal.text.len();
            vocal.text.push_str(text);
            if synced_romanization
                && !word.romanized_part_of_word
                && !text.ends_with(char::is_whitespace)
                && index + 1 < words.len()
            {
                vocal.text.push(' ');
            }
            let end = vocal.text.len();
            let part_of_word = |index: usize| {
                let word: &Word = &words[index];
                if synced_romanization {
                    word.romanized_part_of_word
                } else {
                    word.part_of_word
                }
            };
            let group = vocal.groups.len();
            let graphemes = options
                .spicy
                .then(|| letters(text, cue, options.renderer, background, simple))
                .flatten();
            vocal.groups.push(Group {
                cue,
                origin: Origin::of(part_of_word, index, words.len()),
                letters: graphemes.is_some(),
            });
            if let Some(graphemes) = graphemes {
                let mut from = start;
                let count = graphemes.len();
                for (letter, grapheme) in graphemes.into_iter().enumerate() {
                    let to = if letter + 1 == count {
                        end
                    } else {
                        from + grapheme.len()
                    };
                    vocal.segments.push(Segment {
                        range: from..to,
                        // Bloom lights letters by the clock alone: Spicy's emphasis cut (letters
                        // done 250 ms before the word) only made a held word look sung early.
                        cue: if options.renderer == LyricsRenderer::Bloom {
                            cue.slot(letter, count)
                        } else {
                            cue.split(letter, count, simple)
                        },
                        group,
                    });
                    from = to;
                }
            } else {
                vocal.segments.push(Segment {
                    range: start..end,
                    cue,
                    group,
                });
            }
        }
    }
    VocalText(Rc::new(vocal))
}

#[component]
fn Vocal(
    visual: VocalText,
    options: LineOptions,
    clock: Clock,
    state: LineState,
    opposite: bool,
    scale: f32,
) -> Element {
    if options.spicy && scale < 0.75 {
        return rsx! { span { class: "lyric-vocal", "{visual.0.text}" } };
    }
    // Every Spicy vocal stays on the same painter, so crossing a line boundary changes only its
    // state; the painter draws straight into the window scene and Blitz skips rows out of view.
    if options.spicy {
        return rsx! { gpu::NativeVocal { visual, options, clock, state, opposite, scale } };
    }
    if !state.active || visual.0.line_synced {
        return rsx! { span { class: "lyric-vocal", "{visual.0.text}" } };
    }
    rsx! { SingingVocal { visual, clock } }
}

#[component]
fn SingingVocal(visual: VocalText, clock: Clock) -> Element {
    let _ = (clock.wake)();
    let frame = clock.frame.get();
    rsx! {
        span { class: "lyric-vocal",
            for (index, segment) in visual.0.segments.iter().enumerate() {
                {
                    let cue = segment.cue;
                    let state = if frame.position < cue.start { "waiting" } else if frame.position >= cue.end { "sung" } else { "singing" };
                    let percent = cue.progress(frame.position) * 100.0;
                    let text = &visual.0.text[segment.range.clone()];
                    rsx! {
                        span { key: "{index}", class: "lyric-word", "data-word": state,
                            style: "color:color-mix(in srgb,var(--text) {percent:.1}%,var(--muted))", "{text}"
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn Interlude(entry: Entry, clock: Clock, options: LineOptions) -> Element {
    let _ = (clock.wake)();
    let frame = clock.frame.get();
    let mode = options.mode();
    let motions = use_hook(|| Rc::new(RefCell::new(<[DotMotion; 3]>::default())));
    if mode.renderer == LyricsRenderer::Bloom {
        let position = frame.position;
        return rsx! {
            span { class: "lyric-instrumental", "aria-label": t("Инструментальный фрагмент"),
                for index in 0..3 {
                    {
                        let (scale, y, opacity) = dot(index, position, entry.start, entry.end, options.animate);
                        rsx! { span { key: "{index}", "aria-hidden": "true", style: "transform:translateY({y:.4}em) scale({scale:.4});opacity:{opacity:.4}" } }
                    }
                }
            }
        };
    }
    // Spicy Lyrics' musical line: three springy dots in a group that pops away 500 ms
    // before the next line.
    let mut motions = motions.borrow_mut();
    let group = dot_group_scale(frame.position, entry.start, entry.end, mode.animate);
    rsx! {
        span { class: "lyric-instrumental", "data-renderer": "spring", "aria-label": t("Инструментальный фрагмент"),
            style: "transform:scale({group:.4})",
            for (index, cue) in dot_cues(entry.start, entry.end).into_iter().enumerate() {
                {
                    let dot = motions[index].sample(cue, frame, mode.simple, mode.animate);
                    let (scale, y, opacity, blur, glow) = (dot.scale, dot.lift, dot.opacity, dot.glow_blur, dot.glow);
                    rsx! { span { key: "{index}", "aria-hidden": "true",
                        style: "transform:translateY({y:.4}em) scale({scale:.4});opacity:{opacity:.4};box-shadow:0 0 {blur:.2}px rgba(255,255,255,{glow:.3})",
                    } }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(time: u64, end: Option<u64>) -> Line {
        Line {
            time,
            end,
            text: "x".into(),
            ..Default::default()
        }
    }

    #[test]
    fn a_background_vocal_ahead_of_the_lead_opens_the_row() {
        use crate::lyrics::VocalGroup;
        let line = |time, end| Line { time, end: Some(end), text: "lead".into(), ..Default::default() };
        let mut second = line(9000, 11000);
        second.background = vec![VocalGroup { time: Some(7000), end: Some(8500), text: "ah".into(), ..Default::default() }];
        let lines = [line(1000, 3000), second];
        let entries = Entry::collect(&lines, 12000, true, false);
        assert_eq!(Entry::collect(&lines, 12000, false, false)[1].start, 9000);
        let row = entries.iter().position(|entry| entry.line == Some(1)).unwrap();
        assert_eq!((entries[row].start, entries[row].end), (7000, 11000));
        assert!(entries[row - 1].line.is_none() && entries[row - 1].end == 7000, "the pause makes way");
        assert_eq!(Cursor::at(&entries, 7500).singing, Some(row));
    }

    #[test]
    fn early_word_shortens_the_gap_without_creating_a_spurious_interlude() {
        let mut second = line(9000, Some(11000));
        second.background.push(crate::lyrics::VocalGroup {
            time: Some(7500),
            words: vec![Word {
                time: 4500, end: Some(4900), text: "ah".into(),
                romanized: None, part_of_word: false, romanized_part_of_word: false,
            }],
            ..Default::default()
        });
        let entries = Entry::collect(&[line(1000, Some(3000)), second], 12000, true, false);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[1].start, 4500);
        assert_eq!(Cursor::at(&entries, 4600).singing, Some(1));
    }

    #[test]
    fn overlapping_vocals_resume_following_the_sustained_line() {
        let entries = Entry::collect(&[line(1000, Some(10000)), line(3000, Some(4000))], 12000, true, false);
        assert_eq!(Cursor::at(&entries, 3500).singing, Some(1));
        assert_eq!(Cursor::at(&entries, 5000).singing, Some(0));
        assert_eq!(Cursor::at(&entries, 10000).singing, None);
    }

    #[test]
    fn cursor_tracks_started_and_singing_lines() {
        let entries = Entry::collect(
            &[
                line(1000, Some(2000)),
                line(3000, None),
                line(5000, Some(6000)),
            ],
            9000,
            false,
            false,
        );
        assert_eq!(
            Cursor::at(&entries, 500),
            Cursor {
                started: None,
                singing: None
            }
        );
        assert_eq!(
            Cursor::at(&entries, 1500),
            Cursor {
                started: Some(0),
                singing: Some(0)
            }
        );
        assert_eq!(
            Cursor::at(&entries, 2500),
            Cursor {
                started: Some(0),
                singing: None
            }
        );
        assert_eq!(
            Cursor::at(&entries, 4999),
            Cursor {
                started: Some(1),
                singing: Some(1)
            }
        );
        assert_eq!(
            Cursor::at(&entries, 7000),
            Cursor {
                started: Some(2),
                singing: None
            }
        );
    }

    #[test]
    fn clock_jitter_is_not_a_seek() {
        assert!(!is_seek(10_000, 9_998, 16), "a report 2 ms behind the estimate");
        assert!(!is_seek(10_000, 10_016, 16));
        assert!(is_seek(10_000, 9_000, 16), "a seek back");
        assert!(is_seek(10_000, 20_000, 16), "a seek forward");
        assert!(!is_seek(u64::MAX, u64::MAX - 2, 16));
    }

    /// A line whose own end comes before its last word's lasts until that word is sung.
    #[test]
    fn a_row_lasts_until_its_last_word_is_sung() {
        let mut sloppy = line(1000, Some(3000));
        sloppy.words.push(crate::lyrics::Word {
            time: 2000,
            end: Some(3600),
            text: "end".into(),
            romanized: None,
            part_of_word: false,
            romanized_part_of_word: false,
        });
        let entries = Entry::collect(&[sloppy], 10_000, false, false);
        assert_eq!(entries[0].end, 3600);
    }

    /// Bloom's letters share the whole word's time: a held word is not lit before it ends.
    #[test]
    fn bloom_letters_last_as_long_as_their_word() {
        let word = Cue { start: 1000, end: 3000, letter: None };
        assert_eq!(word.slot(0, 4).start, 1000);
        assert_eq!(word.slot(3, 4).end, 3000);
        assert_eq!(word.slot(1, 4).end, word.slot(2, 4).start);
        // Spring keeps Spicy's emphasis timing.
        assert_eq!(word.split(3, 4, false).end, 2750);
    }

    #[test]
    fn long_gaps_can_be_inserted_without_shortening_existing_vocals() {
        let entries = Entry::collect(
            &[line(3100, Some(6000)), line(9000, Some(10_000))],
            15_000,
            true,
            false,
        );
        assert_eq!(
            entries[0],
            Entry {
                start: 0,
                end: 3100,
                line: None
            }
        );
        assert_eq!(
            entries[2],
            Entry {
                start: 6000,
                end: 9000,
                line: None
            }
        );
        assert_eq!(
            Entry::collect(&[line(4000, None)], 6000, true, true).len(),
            1
        );
    }

    /// Overlapping words: the light runs on without leaping ahead or going back.
    #[test]
    fn overlapping_words_sweep_without_a_jump() {
        let word = |time, end, text: &str| Word { time, end: Some(end), text: text.into(), ..Default::default() };
        let options = LineOptions {
            seekable: true, spicy: true, romanization: LyricsRomanization::Off, translation: false,
            renderer: LyricsRenderer::Bloom, offset: 0, duration: 10_000, animate: true, early_scroll: false,
            highlight_on_hover: true, frame_rate: 60, font_size: 40.0, simple: false, minimal: false, blur: true,
        };
        let mut words = [word(1000, 2000, "alpha "), word(1500, 2500, "beta")];
        words[0].romanized = Some("a ".into());
        let roman = vocal("alpha beta", &words, Some("a b"), Cue { start: 1000, end: 2200, letter: None }, options, false);
        assert_eq!(roman.0.text, "a b");
        assert!(roman.0.line_synced);
        let vocal = vocal("alpha beta", &words, None, Cue { start: 1000, end: 2200, letter: None }, options, false);
        let [first, second] = vocal.0.groups.as_slice() else { panic!("two syllables") };
        assert_eq!(vocal.0.cue.end, 2500);
        assert_eq!(first.cue.end, second.cue.start);
        assert_eq!(first.cue.progress(1250), 0.5);
        assert_eq!(first.cue.progress(1500), 1.0);
        assert_eq!(second.cue.progress(1500), 0.0);
        assert_eq!(second.cue.progress(2000), 0.5);
    }

    #[test]
    fn syllables_of_one_word_scale_towards_each_other_and_long_ones_split_into_letters() {
        let word = |time, end, text: &str, part_of_word| Word {
            time,
            end: Some(end),
            text: text.into(),
            part_of_word,
            ..Default::default()
        };
        let options = LineOptions {
            seekable: true,
            spicy: true,
            romanization: LyricsRomanization::Off,
            translation: false,
            renderer: LyricsRenderer::Spring,
            offset: 0,
            duration: 10_000,
            animate: true,
            early_scroll: false,
            highlight_on_hover: true,
            frame_rate: 60,
            font_size: 24.0,
            simple: false,
            minimal: false,
            blur: true,
        };
        let words = [
            word(0, 300, "Won", true),
            word(300, 600, "der", true),
            word(600, 900, "ful ", false),
            word(900, 2400, "world", false),
        ];
        let row = Cue {
            start: 0,
            end: 2400,
            letter: None,
        };
        let vocal = vocal("Wonderful world", &words, None, row, options, false);
        let vocal = &vocal.0;
        let origins: Vec<_> = vocal.groups.iter().map(|group| group.origin).collect();
        assert_eq!(
            origins,
            [Origin::Right, Origin::Center, Origin::Left, Origin::Center]
        );
        assert_eq!(vocal.groups.iter().filter(|group| group.letters).count(), 1);
        let letters: Vec<_> = vocal.segments.iter().filter(|segment| segment.group == 3).collect();
        assert_eq!(letters.len(), 5);
        assert_eq!(vocal.kind(letters[0]), Kind::Letter);
        assert_eq!(letters[4].cue.end, 2150);
        assert_eq!(vocal.kind(&vocal.segments[0]), Kind::Word);
    }

    #[test]
    fn overlap_does_not_stop_the_earlier_row_or_its_settle() {
        let mut first = line(1000, Some(4000));
        first.background.push(crate::lyrics::VocalGroup {
            time: Some(3000),
            end: Some(4500),
            words: Vec::new(),
            romanized: None,
            translated: None,
            text: "bg".into(),
        });
        let entries = Entry::collect(&[first, line(3500, Some(6000))], 7000, true, false);
        let cursor = Cursor::at(&entries, 4250);
        assert!(cursor.line(&entries, 0, 4250).active);
        assert!(cursor.line(&entries, 1, 4250).active);
        assert!(cursor.line(&entries, 0, 4700).settling);
        assert!(!cursor.line(&entries, 0, 5100).settling);
    }

    #[test]
    fn zero_duration_and_simultaneous_lines_span_to_next_distinct_start() {
        let entries = Entry::collect(
            &[
                line(20_830, Some(20_830)),
                line(23_590, None),
                line(23_590, None),
                line(26_460, Some(26_460)),
            ],
            30_000,
            false,
            false,
        );
        assert_eq!(entries[0].end, 23_590);
        assert_eq!(entries[1].end, 26_460);
        assert_eq!(entries[2].end, 26_460);
        assert_eq!(entries[3].end, 30_000);
        let cursor = Cursor::at(&entries, 22_000);
        assert!(cursor.line(&entries, 0, 22_000).active);
    }
}
