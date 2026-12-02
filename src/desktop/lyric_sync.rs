//! Timed lyrics: line and word highlighting and follow-scrolling, driven by the
//! player's position. Replaces lyrics-timing.js.
//!
//! One task samples the position while the lyrics are on screen. Only the
//! singing line subscribes to the position; every other line re-renders only
//! when its own past/near/active state changes.

use super::{Ui, player::Player};
use crate::{
    lyrics::{Line, Lyrics, Word},
    model::Playback,
};
use dioxus::prelude::*;
use std::{
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

/// Frame interval for the word sweep while music plays.
const FRAME: Duration = Duration::from_millis(16);
/// Polling interval while paused, to notice resume and seeks.
const IDLE: Duration = Duration::from_millis(200);
/// Manual scrolling pauses follow-scrolling for this long.
const MANUAL_SCROLL_HOLD: Duration = Duration::from_millis(4500);

/// Which line has started last and whether it is still being sung.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Cursor {
    started: Option<usize>,
    singing: Option<usize>,
}

impl Cursor {
    /// Finds the cursor for `position` in lines sorted by start time.
    pub(super) fn at(lines: &[Line], position: u64) -> Self {
        let started = lines.partition_point(|line| line.time <= position).checked_sub(1);
        let singing = started.filter(|&index| lines[index].end.is_none_or(|end| position < end));
        Self { started, singing }
    }

    fn line(self, index: usize) -> LineState {
        let past = self.started.is_some_and(|started| index < started || (index == started && self.singing.is_none()));
        let near = self.started.is_none_or(|started| started.abs_diff(index) <= 1);
        LineState { past, near, active: self.singing == Some(index) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LineState {
    past: bool,
    near: bool,
    active: bool,
}

/// How a word inside the singing line is drawn at `position`.
fn word_state(word: &Word, end: u64, position: u64) -> (&'static str, Option<f64>) {
    if position < word.time {
        ("waiting", None)
    } else if position >= end {
        ("sung", None)
    } else {
        // The sweep runs from -20 % to 100 % like Spicy Lyrics' LyricsAnimator.
        let span = end.saturating_sub(word.time).max(1) as f64;
        ("singing", Some(-20.0 + 120.0 * (position - word.time) as f64 / span))
    }
}

fn word_end(words: &[Word], index: usize) -> u64 {
    let word = &words[index];
    word.end.or_else(|| words.get(index + 1).map(|next| next.time)).unwrap_or(word.time)
}

/// Lyrics shared by reference; equal when they are the same fetch result.
#[derive(Clone)]
pub(super) struct SharedLyrics(pub(super) Arc<Lyrics>);

impl PartialEq for SharedLyrics {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl SharedLyrics {
    fn lines(&self) -> &[Line] {
        match self.0.as_ref() {
            Lyrics::Timed(lines) => lines,
            _ => &[],
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct LineOptions {
    pub(super) seekable: bool,
    pub(super) spicy: bool,
    pub(super) romanization: bool,
    pub(super) translation: bool,
    /// Lyrics offset in milliseconds; positive shows lines earlier.
    pub(super) offset: i64,
}

#[derive(Clone, Copy)]
struct Clock {
    position: Signal<u64>,
    cursor: Memo<Cursor>,
    follow: Signal<bool>,
    manual_scroll: Signal<Option<Instant>>,
}

fn lyric_position(player: &Player) -> u64 {
    player.position().saturating_add_signed(i64::from(player.settings.lyrics_offset_ms))
}

/// Timed lines with live highlighting. Mount inside the scrolling `.lyric-scroll`.
#[component]
pub(super) fn TimedLines(lyrics: SharedLyrics, size: f32, hide_past: bool, options: LineOptions) -> Element {
    let ui = use_context::<Ui>();
    let mut position = use_signal(|| lyric_position(&ui.player.peek()));
    let mut follow = use_signal(|| false);
    let manual_scroll = use_signal(|| None::<Instant>);
    let lines = lyrics.clone();
    let cursor = use_memo(move || Cursor::at(lines.lines(), position()));
    use_future(move || async move {
        loop {
            let (now, playing, following) = {
                let player = ui.player.peek();
                let status = player.state.status;
                (
                    lyric_position(&player),
                    status == Playback::Playing,
                    player.settings.lyrics_follow && matches!(status, Playback::Playing | Playback::Paused),
                )
            };
            if *position.peek() != now {
                position.set(now);
            }
            if *follow.peek() != following {
                follow.set(following);
            }
            tokio::time::sleep(if playing { FRAME } else { IDLE }).await;
        }
    });
    let clock = Clock { position, cursor, follow, manual_scroll };
    let count = lyrics.lines().len();
    rsx! {
        div { class: "lyric-text", style: "--lyric-size:{size}px",
            "data-hide-past": hide_past.to_string(),
            onwheel: move |_| { let mut held = clock.manual_scroll; held.set(Some(Instant::now())); },
            for index in 0..count {
                LyricLine { key: "{index}", lyrics: lyrics.clone(), index, options, clock }
            }
        }
    }
}

impl PartialEq for Clock {
    fn eq(&self, other: &Self) -> bool {
        self.position == other.position && self.cursor == other.cursor
    }
}

#[component]
fn LyricLine(lyrics: SharedLyrics, index: usize, options: LineOptions, clock: Clock) -> Element {
    let ui = use_context::<Ui>();
    let state = use_memo(move || clock.cursor.read().line(index));
    let mut element = use_signal(|| None::<Rc<MountedData>>);
    // Centre the singing line unless the listener scrolled in the last few seconds.
    use_effect(move || {
        let LineState { active, .. } = state();
        if !active || !(clock.follow)() {
            return;
        }
        let held = clock.manual_scroll.peek().is_some_and(|time| time.elapsed() < MANUAL_SCROLL_HOLD);
        let smooth = ui.player.peek().settings.animations;
        if let (false, Some(element)) = (held, element.peek().clone()) {
            spawn(async move {
                use dioxus::html::{ScrollBehavior, ScrollLogicalPosition, ScrollToOptions};
                let _ = element
                    .scroll_to_with_options(ScrollToOptions {
                        behavior: if smooth { ScrollBehavior::Smooth } else { ScrollBehavior::Instant },
                        vertical: ScrollLogicalPosition::Center,
                        horizontal: ScrollLogicalPosition::Nearest,
                    })
                    .await;
            });
        }
    });
    let LineState { past, near, active } = state();
    let line = &lyrics.lines()[index];
    let mounted = move |event: MountedEvent| element.set(Some(event.data()));
    if line.text.is_empty() {
        return rsx! {
            div { class: if active { "lyric-break active" } else { "lyric-break" },
                "data-past": past.to_string(), "data-near": near.to_string(), onmounted: mounted,
                span { class: "lyric-instrumental", "aria-label": "Музыкальное вступление", "• • •" }
            }
        };
    }
    let seek = line.time.saturating_add_signed(-options.offset);
    rsx! {
        button { class: if active { "lyric-line active" } else { "lyric-line" },
            "data-past": past.to_string(), "data-near": near.to_string(),
            "aria-current": active.to_string(),
            disabled: !options.seekable,
            onmounted: mounted,
            onclick: move |_| ui.transport(|p| p.seek_from_lyrics(seek)),
            if line.words.is_empty() {
                "{line.text}"
            } else if active {
                SungWords { lyrics: lyrics.clone(), index, background: false, position: clock.position }
            } else {
                {static_words(&line.words)}
            }
            if options.spicy && !line.background.is_empty() {
                span { class: "lyric-secondary lyric-background",
                    if active {
                        SungWords { lyrics: lyrics.clone(), index, background: true, position: clock.position }
                    } else {
                        {static_words(&line.background)}
                    }
                }
            }
            if options.spicy && options.romanization && let Some(text) = &line.romanized {
                span { class: "lyric-secondary", "{text}" }
            }
            if options.spicy && options.translation && let Some(text) = &line.translated {
                span { class: "lyric-secondary", "{text}" }
            }
        }
    }
}

fn static_words(words: &[Word]) -> Element {
    rsx! {
        for (index, word) in words.iter().enumerate() {
            span { key: "{index}", class: "lyric-word", "{word.text}" }
        }
    }
}

/// Words of the singing line; the only part of the lyrics that follows every frame.
#[component]
fn SungWords(lyrics: SharedLyrics, index: usize, background: bool, position: Signal<u64>) -> Element {
    let position = position();
    let line = &lyrics.lines()[index];
    let words = if background { &line.background } else { &line.words };
    rsx! {
        for (index, word) in words.iter().enumerate() {
            {
                let (state, progress) = word_state(word, word_end(words, index), position);
                let style = progress.map(|progress| format!("--word-progress:{progress:.1}%"));
                rsx! { span { key: "{index}", class: "lyric-word", "data-word": state, style, "{word.text}" } }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(time: u64, end: Option<u64>) -> Line {
        Line { time, end, text: "x".into(), words: Vec::new(), background: Vec::new(), romanized: None, translated: None }
    }

    #[test]
    fn cursor_tracks_started_and_singing_lines() {
        let lines = [line(1000, Some(2000)), line(3000, None), line(5000, Some(6000))];
        assert_eq!(Cursor::at(&lines, 500), Cursor { started: None, singing: None });
        assert_eq!(Cursor::at(&lines, 1500), Cursor { started: Some(0), singing: Some(0) });
        // A gap after a line with an end keeps it started but not sung.
        assert_eq!(Cursor::at(&lines, 2500), Cursor { started: Some(0), singing: None });
        // A line without an end is sung until the next one starts.
        assert_eq!(Cursor::at(&lines, 4999), Cursor { started: Some(1), singing: Some(1) });
        assert_eq!(Cursor::at(&lines, 7000), Cursor { started: Some(2), singing: None });
    }

    #[test]
    fn line_state_marks_past_near_and_active() {
        let cursor = Cursor { started: Some(2), singing: Some(2) };
        assert_eq!(cursor.line(0), LineState { past: true, near: false, active: false });
        assert_eq!(cursor.line(2), LineState { past: false, near: true, active: true });
        assert_eq!(cursor.line(3), LineState { past: false, near: true, active: false });
        let gap = Cursor { started: Some(2), singing: None };
        assert!(gap.line(2).past);
        assert!(Cursor::default().line(7).near);
    }

    #[test]
    fn word_sweep_runs_from_minus_twenty_to_hundred() {
        let word = Word { time: 1000, end: Some(2000), text: "a".into() };
        assert_eq!(word_state(&word, 2000, 999), ("waiting", None));
        assert_eq!(word_state(&word, 2000, 1000), ("singing", Some(-20.0)));
        assert_eq!(word_state(&word, 2000, 1500), ("singing", Some(40.0)));
        assert_eq!(word_state(&word, 2000, 2000), ("sung", None));
    }
}
