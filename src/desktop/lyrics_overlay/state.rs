//! Pure-Rust projection engine, screen clamping, and hotkey mapping for the
//! transparent desktop lyrics overlay.
//!
//! Kept free of Win32 dependencies so all timing, fallback, layout clamping,
//! and hotkey conversion rules are unit-tested on both Linux and Windows.

use crate::{
    lyrics::{Line, Lyrics, LyricsContent, StaticLine},
    model::{Hotkey, LyricsOverlaySettings, OverlaySecondaryMode},
};

/// Minimum silent gap (ms) before or between lines that becomes an instrumental break.
const INTERLUDE_GAP_MS: u64 = 3_000;
/// How long to hold the final lyric line after its end if the track has a long outro.
const OUTRO_HOLD_MS: u64 = 3_000;
/// Subtle instrumental break glyph text.
pub(super) const INSTRUMENTAL_TEXT: &str = "♪  •  •  •";

/// One timed word/syllable (or whole line) segment inside an overlay lyric line.
#[derive(Clone, Debug, PartialEq)]
pub struct OverlaySegment {
    pub text: String,
    /// Highlight progress in `0.0..=1.0` (`0.0` = unsung, `1.0` = sung).
    pub progress: f32,
}

/// The active primary line rendered by the desktop lyrics overlay.
#[derive(Clone, Debug, PartialEq)]
pub struct OverlayLine {
    pub text: String,
    pub segments: Vec<OverlaySegment>,
    /// Overall progress of the line in `0.0..=1.0`.
    pub progress: f32,
    /// Whether `segments` carry word-by-word timing (TTML / Spicy / enhanced LRC).
    pub word_timed: bool,
    /// Whether this line is an instrumental break indicator (`♪  •  •  •`).
    pub instrumental: bool,
}

/// Complete lyric display state for a single moment in playback.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OverlaySnapshot {
    /// Index in the projected timeline, including instrumental gaps and repeated lines.
    pub cue: usize,
    pub primary: Option<OverlayLine>,
    pub secondary: Option<String>,
    /// True when `secondary` is a translation or romanization of `primary`,
    /// false when it previews the upcoming lyric line.
    pub secondary_is_annotation: bool,
    pub is_playing: bool,
}

/// Complete state delivered to the platform renderer.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct RenderFrame {
    pub animate: bool,
    pub snapshot: OverlaySnapshot,
    pub settings: LyricsOverlaySettings,
    pub accent: [u8; 3],
    /// Fallback caption shown only while unlocked (`!click_through`) and no lyrics are active,
    /// so the user can always see and drag the overlay window.
    pub placeholder: Option<String>,
}

impl RenderFrame {
    /// A word update, seeking backwards or skipping cues must not restart the slide.
    pub(super) fn advances_from(&self, prev: &Self) -> bool {
        self.animate && prev.animate
            && self.snapshot.is_playing && prev.snapshot.is_playing
            && self.placeholder == prev.placeholder
            && self.settings == prev.settings
            && self.snapshot.primary.is_some() && prev.snapshot.primary.is_some()
            && self.snapshot.cue == prev.snapshot.cue + 1
    }

    /// Compares two frames with quantized progress (~0.5% resolution) so idle
    /// ticks or sub-pixel timing jitter do not trigger redundant layered redraws.
    pub(super) fn same_visual(&self, other: &Self) -> bool {
        if self.animate != other.animate
            || self.snapshot.cue != other.snapshot.cue
            || self.settings != other.settings
            || self.accent != other.accent
            || self.placeholder != other.placeholder
            || self.snapshot.is_playing != other.snapshot.is_playing
            || self.snapshot.secondary != other.snapshot.secondary
            || self.snapshot.secondary_is_annotation != other.snapshot.secondary_is_annotation
        {
            return false;
        }
        match (&self.snapshot.primary, &other.snapshot.primary) {
            (None, None) => true,
            (Some(a), Some(b)) => {
                a.text == b.text
                    && a.word_timed == b.word_timed
                    && a.instrumental == b.instrumental
                    && quantize(a.progress) == quantize(b.progress)
                    && a.segments.len() == b.segments.len()
                    && a.segments
                        .iter()
                        .zip(&b.segments)
                        .all(|(sa, sb)| sa.text == sb.text && quantize(sa.progress) == quantize(sb.progress))
            }
            _ => false,
        }
    }
}

fn quantize(progress: f32) -> u16 {
    (progress.clamp(0.0, 1.0) * 200.0).round() as u16
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Entry {
    start: u64,
    end: u64,
    line: Option<usize>,
}

/// Mirrors `desktop::lyric_sync::Entry::collect` so overlay timing and interlude
/// boundaries stay in lockstep with the in-app lyrics view.
fn collect_entries(lines: &[Line], duration_ms: u64) -> Vec<Entry> {
    let mut entries = Vec::with_capacity(lines.len() + 2);
    let mut covered_until = 0u64;
    for (index, line) in lines.iter().enumerate() {
        if line.time.saturating_sub(covered_until) >= INTERLUDE_GAP_MS {
            entries.push(Entry {
                start: covered_until,
                end: line.time,
                line: None,
            });
        }
        let fallback_end = if duration_ms > line.time {
            duration_ms
        } else if !line.text.trim().is_empty() {
            line.time.saturating_add(10_000)
        } else {
            line.time
        };
        let next = lines[index + 1..]
            .iter()
            .find(|other| other.time > line.time)
            .map_or(fallback_end, |other| other.time);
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
        let has_text = !line.text.trim().is_empty();
        entries.push(Entry {
            start: line.time,
            end,
            line: has_text.then_some(index),
        });
        covered_until = covered_until.max(end);
    }
    if !entries.is_empty() && duration_ms.saturating_sub(covered_until) >= OUTRO_HOLD_MS {
        entries.push(Entry {
            start: covered_until.saturating_add(OUTRO_HOLD_MS),
            end: duration_ms,
            line: None,
        });
    }
    entries
}

fn cue_progress(position: u64, start: u64, end: u64) -> f32 {
    if position < start {
        return 0.0;
    }
    if position >= end {
        return 1.0;
    }
    ((position - start) as f64 / (end - start) as f64).clamp(0.0, 1.0) as f32
}

fn instrumental_line(progress: f32) -> OverlayLine {
    let progress = progress.clamp(0.0, 1.0);
    OverlayLine {
        text: INSTRUMENTAL_TEXT.to_owned(),
        segments: vec![OverlaySegment {
            text: INSTRUMENTAL_TEXT.to_owned(),
            progress,
        }],
        progress,
        word_timed: false,
        instrumental: true,
    }
}

fn non_empty(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

fn pick_secondary(
    settings: &LyricsOverlaySettings,
    translated: Option<&str>,
    romanized: Option<&str>,
    next_line: Option<&str>,
) -> (Option<String>, bool) {
    if settings.lines < 2 {
        return (None, false);
    }
    let next = non_empty(next_line);
    match settings.secondary_mode {
        OverlaySecondaryMode::NextLine => (next, false),
        OverlaySecondaryMode::Translation => match non_empty(translated) {
            Some(text) => (Some(text), true),
            None => (next, false),
        },
        OverlaySecondaryMode::Romanization => match non_empty(romanized) {
            Some(text) => (Some(text), true),
            None => (next, false),
        },
    }
}

fn build_timed_line(line: &Line, entry: Entry, position: u64) -> OverlayLine {
    let line_end = line
        .end
        .filter(|&end| end > entry.start)
        .unwrap_or(entry.end)
        .max(entry.end);
    let line_progress = cue_progress(position, entry.start, line_end);

    if line.words.is_empty() {
        let text = line.text.trim().to_owned();
        return OverlayLine {
            segments: vec![OverlaySegment {
                text: text.clone(),
                progress: line_progress,
            }],
            text,
            progress: line_progress,
            word_timed: false,
            instrumental: false,
        };
    }

    let mut segments = Vec::with_capacity(line.words.len());
    let mut full_text = String::new();
    let mut started = 0u64;
    for (index, word) in line.words.iter().enumerate() {
        let start = word.time.max(started);
        let next = line.words.get(index + 1).map(|next| next.time);
        let end = word
            .end
            .filter(|&end| end > start)
            .or(next)
            .unwrap_or(line_end)
            .min(next.filter(|&next| next > start).unwrap_or(u64::MAX))
            .max(start);
        started = start;
        let progress = cue_progress(position, start, end);
        full_text.push_str(&word.text);
        segments.push(OverlaySegment {
            text: word.text.clone(),
            progress,
        });
    }
    if full_text.trim().is_empty() {
        let text = line.text.trim().to_owned();
        return OverlayLine {
            segments: vec![OverlaySegment {
                text: text.clone(),
                progress: line_progress,
            }],
            text,
            progress: line_progress,
            word_timed: false,
            instrumental: false,
        };
    }
    OverlayLine {
        text: full_text,
        segments,
        progress: line_progress,
        word_timed: true,
        instrumental: false,
    }
}

fn next_lyric_after<'a>(lines: &'a [Line], entries: &[Entry], after_entry: usize) -> Option<&'a Line> {
    entries
        .get(after_entry + 1..)?
        .iter()
        .find_map(|entry| entry.line.and_then(|idx| lines.get(idx)))
}

fn project_timed(
    lines: &[Line],
    position: u64,
    duration_ms: u64,
    settings: &LyricsOverlaySettings,
    is_playing: bool,
) -> OverlaySnapshot {
    if lines.is_empty() {
        return OverlaySnapshot {
            is_playing,
            ..OverlaySnapshot::default()
        };
    }
    let entries = collect_entries(lines, duration_ms);
    if entries.is_empty() {
        return OverlaySnapshot {
            is_playing,
            ..OverlaySnapshot::default()
        };
    }

    let started = entries
        .partition_point(|entry| entry.start <= position)
        .checked_sub(1);
    let singing = started.and_then(|last| {
        entries[..=last]
            .iter()
            .rposition(|row| position < row.end)
    });

    // Before the first entry starts (when line 0 begins in < 3s so no intro interlude was synthesized):
    // preview line 0 at 0.0 progress so the overlay doesn't flash empty at song start.
    let active_idx = match singing.or(started) {
        Some(idx) => idx,
        None => {
            let Some(first_idx) = entries.iter().position(|e| e.line.is_some()) else {
                return OverlaySnapshot {
                    is_playing,
                    ..OverlaySnapshot::default()
                };
            };
            let entry = entries[first_idx];
            let line = &lines[entry.line.unwrap()];
            let primary = build_timed_line(line, entry, position);
            let next = next_lyric_after(lines, &entries, first_idx);
            let (secondary, secondary_is_annotation) = pick_secondary(
                settings,
                line.translated.as_deref(),
                line.romanized.as_deref(),
                next.map(|n| n.text.as_str()),
            );
            return OverlaySnapshot {
                cue: first_idx,
                primary: Some(primary),
                secondary,
                secondary_is_annotation,
                is_playing,
            };
        }
    };

    let entry = entries[active_idx];
    match entry.line {
        Some(line_idx) => {
            let line = &lines[line_idx];
            let primary = build_timed_line(line, entry, position);
            let next = next_lyric_after(lines, &entries, active_idx);
            let (secondary, secondary_is_annotation) = pick_secondary(
                settings,
                line.translated.as_deref(),
                line.romanized.as_deref(),
                next.map(|n| n.text.as_str()),
            );
            OverlaySnapshot {
                cue: active_idx,
                primary: Some(primary),
                secondary,
                secondary_is_annotation,
                is_playing,
            }
        }
        None => {
            // Instrumental break: show subtle pulsing indicator, plus upcoming line preview in 2-line mode.
            let progress = if entry.end > entry.start {
                cue_progress(position, entry.start, entry.end)
            } else {
                ((position % 2400) as f32) / 2400.0
            };
            let upcoming = (settings.lines >= 2)
                .then(|| next_lyric_after(lines, &entries, active_idx))
                .flatten()
                .and_then(|line| non_empty(Some(&line.text)));
            OverlaySnapshot {
                cue: active_idx,
                primary: Some(instrumental_line(progress)),
                secondary: upcoming,
                secondary_is_annotation: false,
                is_playing,
            }
        }
    }
}

fn proportional_index(count: usize, position: u64, duration_ms: u64) -> usize {
    if count <= 1 || duration_ms == 0 {
        return 0;
    }
    let clamped = position.min(duration_ms.saturating_sub(1));
    let idx = (u128::from(clamped) * count as u128 / u128::from(duration_ms)) as usize;
    idx.min(count - 1)
}

fn project_plain(
    text: &str,
    position: u64,
    duration_ms: u64,
    settings: &LyricsOverlaySettings,
    is_playing: bool,
) -> OverlaySnapshot {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    if lines.is_empty() {
        return OverlaySnapshot {
            is_playing,
            ..OverlaySnapshot::default()
        };
    }
    let idx = proportional_index(lines.len(), position, duration_ms);
    let primary_text = lines[idx].to_owned();
    let secondary = (settings.lines >= 2)
        .then(|| lines.get(idx + 1).copied())
        .flatten()
        .map(str::to_owned);
    OverlaySnapshot {
        cue: idx,
        primary: Some(OverlayLine {
            segments: vec![OverlaySegment {
                text: primary_text.clone(),
                progress: 1.0,
            }],
            text: primary_text,
            progress: 1.0,
            word_timed: false,
            instrumental: false,
        }),
        secondary,
        secondary_is_annotation: false,
        is_playing,
    }
}

fn project_static(
    lines: &[StaticLine],
    position: u64,
    duration_ms: u64,
    settings: &LyricsOverlaySettings,
    is_playing: bool,
) -> OverlaySnapshot {
    let visible: Vec<&StaticLine> = lines
        .iter()
        .filter(|line| !line.text.trim().is_empty())
        .collect();
    if visible.is_empty() {
        return OverlaySnapshot {
            is_playing,
            ..OverlaySnapshot::default()
        };
    }
    let idx = proportional_index(visible.len(), position, duration_ms);
    let current = visible[idx];
    let next = visible.get(idx + 1).map(|line| line.text.as_str());
    let primary_text = current.text.trim().to_owned();
    let (secondary, secondary_is_annotation) = pick_secondary(
        settings,
        current.translated.as_deref(),
        current.romanized.as_deref(),
        next,
    );
    OverlaySnapshot {
        cue: idx,
        primary: Some(OverlayLine {
            segments: vec![OverlaySegment {
                text: primary_text.clone(),
                progress: 1.0,
            }],
            text: primary_text,
            progress: 1.0,
            word_timed: false,
            instrumental: false,
        }),
        secondary,
        secondary_is_annotation,
        is_playing,
    }
}

/// Computes the desktop lyrics overlay display state for the given lyrics,
/// playback position, timing offset, track duration, and overlay settings.
pub fn project(
    lyrics: Option<&Lyrics>,
    position_ms: u64,
    offset_ms: i64,
    duration_ms: u64,
    settings: &LyricsOverlaySettings,
    is_playing: bool,
) -> OverlaySnapshot {
    let settings = settings.sanitized();
    let position = position_ms.saturating_add_signed(offset_ms);
    let Some(lyrics) = lyrics else {
        return OverlaySnapshot {
            is_playing,
            ..OverlaySnapshot::default()
        };
    };
    match &lyrics.content {
        LyricsContent::Timed(lines) => {
            project_timed(lines, position, duration_ms, &settings, is_playing)
        }
        LyricsContent::Plain(text) => {
            project_plain(text, position, duration_ms, &settings, is_playing)
        }
        LyricsContent::Static(lines) => {
            project_static(lines, position, duration_ms, &settings, is_playing)
        }
        LyricsContent::Instrumental => OverlaySnapshot {
            cue: 0,
            primary: Some(instrumental_line(((position % 2400) as f32) / 2400.0)),
            secondary: None,
            secondary_is_annotation: false,
            is_playing,
        },
    }
}

/// Screen rectangle in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScreenRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl ScreenRect {
    pub fn width(self) -> i32 {
        (self.right - self.left).max(0)
    }

    pub fn height(self) -> i32 {
        (self.bottom - self.top).max(0)
    }
}

/// Resolves the overlay's top-left pixel coordinate:
/// - `saved == None`: centered horizontally near the bottom of `primary_work_area`.
/// - `saved == Some([x, y])`: clamped into `virtual_screen` so unplugging a monitor
///   or shrinking the desktop never spawns the overlay off-screen.
pub fn clamp_position(
    saved: Option<[i32; 2]>,
    overlay_size: [i32; 2],
    primary_work_area: ScreenRect,
    virtual_screen: ScreenRect,
) -> [i32; 2] {
    let [w, h] = [overlay_size[0].max(1), overlay_size[1].max(1)];
    let bottom_margin = 48;
    let raw = match saved {
        Some(pos) => pos,
        None => {
            let x = primary_work_area.left + (primary_work_area.width() - w) / 2;
            let y = primary_work_area.bottom - h - bottom_margin;
            [x, y]
        }
    };
    let bounds = if virtual_screen.width() > 0 && virtual_screen.height() > 0 {
        virtual_screen
    } else {
        primary_work_area
    };
    let max_x = (bounds.right - w).max(bounds.left);
    let max_y = (bounds.bottom - h).max(bounds.top);
    [
        raw[0].clamp(bounds.left, max_x),
        raw[1].clamp(bounds.top, max_y),
    ]
}

/// Win32 `RegisterHotKey` parameters (modifiers with `MOD_NOREPEAT` + virtual-key code).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Win32Hotkey {
    pub modifiers: u32,
    pub vk: u32,
}

/// Maps an app [`Hotkey`] to Win32 `RegisterHotKey` `(fsModifiers, vk)`.
/// Includes `MOD_NOREPEAT` (`0x4000`) so holding a hotkey does not rapid-toggle.
pub fn hotkey_to_win32(hotkey: &Hotkey) -> Option<Win32Hotkey> {
    if hotkey.key.is_empty() {
        return None;
    }
    const MOD_ALT: u32 = 0x0001;
    const MOD_CONTROL: u32 = 0x0002;
    const MOD_SHIFT: u32 = 0x0004;
    const MOD_NOREPEAT: u32 = 0x4000;

    let mut modifiers = MOD_NOREPEAT;
    if hotkey.alt {
        modifiers |= MOD_ALT;
    }
    if hotkey.ctrl {
        modifiers |= MOD_CONTROL;
    }
    if hotkey.shift {
        modifiers |= MOD_SHIFT;
    }

    let key = hotkey.key.as_str();
    let vk = if key.len() == 1 {
        let byte = key.as_bytes()[0];
        match byte {
            b'a'..=b'z' => u32::from(byte.to_ascii_uppercase()),
            b'A'..=b'Z' | b'0'..=b'9' => u32::from(byte),
            b',' => 0xBC,  // VK_OEM_COMMA
            b'.' => 0xBE,  // VK_OEM_PERIOD
            b'/' => 0xBF,  // VK_OEM_2
            b';' => 0xBA,  // VK_OEM_1
            b'\'' => 0xDE, // VK_OEM_7
            b'[' => 0xDB,  // VK_OEM_4
            b']' => 0xDD,  // VK_OEM_6
            b'-' => 0xBD,  // VK_OEM_MINUS
            b'=' => 0xBB,  // VK_OEM_PLUS
            b'`' => 0xC0,  // VK_OEM_3
            b'\\' => 0xDC, // VK_OEM_5
            _ => return None,
        }
    } else if let Some(n) = key
        .strip_prefix('F')
        .and_then(|rest| rest.parse::<u32>().ok())
        .filter(|n| (1..=24).contains(n))
    {
        0x70 + (n - 1) // VK_F1..VK_F24
    } else {
        match key {
            "Space" => 0x20,
            "PageUp" => 0x21,
            "PageDown" => 0x22,
            "End" => 0x23,
            "Home" => 0x24,
            "ArrowLeft" => 0x25,
            "ArrowUp" => 0x26,
            "ArrowRight" => 0x27,
            "ArrowDown" => 0x28,
            "Insert" => 0x2D,
            "Delete" => 0x2E,
            _ => return None,
        }
    };

    Some(Win32Hotkey { modifiers, vk })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lyrics::{Provider, Word};

    fn settings_2(mode: OverlaySecondaryMode) -> LyricsOverlaySettings {
        LyricsOverlaySettings {
            enabled: true,
            lines: 2,
            secondary_mode: mode,
            ..LyricsOverlaySettings::default()
        }
    }

    fn word(text: &str, time: u64, end: Option<u64>) -> Word {
        Word {
            time,
            end,
            text: text.to_owned(),
            ..Word::default()
        }
    }

    fn word_timed_lyrics() -> Lyrics {
        Lyrics::new(
            LyricsContent::Timed(vec![
                Line {
                    time: 5_000,
                    end: Some(8_000),
                    text: "Morning light".into(),
                    words: vec![
                        word("Morn", 5_000, Some(6_000)),
                        word("ing ", 6_000, Some(6_500)),
                        word("light", 6_500, Some(8_000)),
                    ],
                    translated: Some("Утренний свет".into()),
                    romanized: Some("Mōningu raito".into()),
                    ..Line::default()
                },
                Line {
                    time: 8_200,
                    end: Some(11_000),
                    text: "Keep shining".into(),
                    words: vec![
                        word("Keep ", 8_200, Some(9_000)),
                        word("shining", 9_000, Some(11_000)),
                    ],
                    ..Line::default()
                },
                Line {
                    time: 16_000,
                    end: Some(19_000),
                    text: "Across the sky".into(),
                    ..Line::default()
                },
            ]),
            Provider::AppleMusic,
        )
    }

    #[test]
    fn none_lyrics_yields_empty_snapshot() {
        let s = project(None, 5_000, 0, 200_000, &settings_2(OverlaySecondaryMode::NextLine), true);
        assert!(s.primary.is_none());
        assert!(s.secondary.is_none());
        assert!(s.is_playing);
    }

    #[test]
    fn word_timed_projection_tracks_word_by_word_progress() {
        let lyrics = word_timed_lyrics();
        let cfg = settings_2(OverlaySecondaryMode::NextLine);

        // Midway through "ing " (6000..6500): "Morn" is 1.0, "ing " is 0.5, "light" is 0.0.
        let snap = project(Some(&lyrics), 6_250, 0, 30_000, &cfg, true);
        let primary = snap.primary.expect("active line");
        assert!(primary.word_timed);
        assert!(!primary.instrumental);
        assert_eq!(primary.text, "Morning light");
        assert_eq!(primary.segments.len(), 3);
        assert_eq!(primary.segments[0].progress, 1.0);
        assert!((primary.segments[1].progress - 0.5).abs() < 1e-5);
        assert_eq!(primary.segments[2].progress, 0.0);
        assert_eq!(snap.secondary.as_deref(), Some("Keep shining"));
        assert!(!snap.secondary_is_annotation);
    }

    #[test]
    fn offset_shifts_projection_forward_and_backward() {
        let lyrics = word_timed_lyrics();
        let cfg = settings_2(OverlaySecondaryMode::NextLine);

        // At 4500 ms with +1000 ms offset -> effective 5500 ms (halfway through "Morn").
        let snap = project(Some(&lyrics), 4_500, 1_000, 30_000, &cfg, true);
        let primary = snap.primary.unwrap();
        assert_eq!(primary.text, "Morning light");
        assert!((primary.segments[0].progress - 0.5).abs() < 1e-5);

        // At 6000 ms with -3000 ms offset -> effective 3000 ms (still in intro interlude 0..5000).
        let snap = project(Some(&lyrics), 6_000, -3_000, 30_000, &cfg, true);
        let primary = snap.primary.unwrap();
        assert!(primary.instrumental);
        assert_eq!(snap.secondary.as_deref(), Some("Morning light"));
    }

    #[test]
    fn secondary_modes_and_clean_fallback_when_annotations_absent() {
        let lyrics = word_timed_lyrics();

        // Line 0 has both translation and romanization.
        let trans = project(Some(&lyrics), 6_000, 0, 30_000, &settings_2(OverlaySecondaryMode::Translation), true);
        assert_eq!(trans.secondary.as_deref(), Some("Утренний свет"));
        assert!(trans.secondary_is_annotation);

        let roma = project(Some(&lyrics), 6_000, 0, 30_000, &settings_2(OverlaySecondaryMode::Romanization), true);
        assert_eq!(roma.secondary.as_deref(), Some("Mōningu raito"));
        assert!(roma.secondary_is_annotation);

        // Line 1 has neither translation nor romanization -> cleanly falls back to next lyric line!
        let fallback_t = project(Some(&lyrics), 9_000, 0, 30_000, &settings_2(OverlaySecondaryMode::Translation), true);
        assert_eq!(fallback_t.primary.as_ref().unwrap().text, "Keep shining");
        assert_eq!(fallback_t.secondary.as_deref(), Some("Across the sky"));
        assert!(!fallback_t.secondary_is_annotation);

        let fallback_r = project(Some(&lyrics), 9_000, 0, 30_000, &settings_2(OverlaySecondaryMode::Romanization), true);
        assert_eq!(fallback_r.secondary.as_deref(), Some("Across the sky"));
        assert!(!fallback_r.secondary_is_annotation);

        // 1-line mode suppresses secondary regardless of mode.
        let one_line = LyricsOverlaySettings {
            lines: 1,
            secondary_mode: OverlaySecondaryMode::Translation,
            ..LyricsOverlaySettings::default()
        };
        let snap = project(Some(&lyrics), 6_000, 0, 30_000, &one_line, true);
        assert_eq!(snap.primary.as_ref().unwrap().text, "Morning light");
        assert!(snap.secondary.is_none());
    }

    #[test]
    fn instrumental_breaks_and_short_gaps_behave_smoothly() {
        let lyrics = word_timed_lyrics();
        let cfg = settings_2(OverlaySecondaryMode::NextLine);

        // Intro interlude (0..5000 >= 3000): shows instrumental + previews line 0.
        let intro = project(Some(&lyrics), 2_500, 0, 30_000, &cfg, true);
        assert!(intro.primary.as_ref().unwrap().instrumental);
        assert!((intro.primary.as_ref().unwrap().progress - 0.5).abs() < 1e-5);
        assert_eq!(intro.secondary.as_deref(), Some("Morning light"));

        // Short 200 ms gap (8000..8200 < 3000): holds completed line 0 smoothly without flicker.
        let gap = project(Some(&lyrics), 8_100, 0, 30_000, &cfg, true);
        let p = gap.primary.unwrap();
        assert!(!p.instrumental);
        assert_eq!(p.text, "Morning light");
        assert_eq!(p.progress, 1.0);
        assert_eq!(gap.secondary.as_deref(), Some("Keep shining"));

        // Mid-song 5000 ms break (11000..16000 >= 3000): shows instrumental + previews line 2.
        let mid = project(Some(&lyrics), 13_500, 0, 30_000, &cfg, true);
        assert!(mid.primary.as_ref().unwrap().instrumental);
        assert!((mid.primary.as_ref().unwrap().progress - 0.5).abs() < 1e-5);
        assert_eq!(mid.secondary.as_deref(), Some("Across the sky"));

        // Outro break after last line + 3s hold (19000 + 3000 = 22000..30000).
        let outro = project(Some(&lyrics), 25_000, 0, 30_000, &cfg, true);
        assert!(outro.primary.as_ref().unwrap().instrumental);
        assert!(outro.secondary.is_none());
    }

    #[test]
    fn line_timed_and_zero_duration_cues_progress_cleanly() {
        let lyrics = Lyrics::new(
            LyricsContent::Timed(vec![
                Line {
                    time: 1_000,
                    end: Some(5_000),
                    text: "Smooth line".into(),
                    ..Line::default()
                },
                Line {
                    time: 5_000,
                    end: Some(5_000),
                    text: "Instant cue".into(),
                    words: vec![word("Instant", 5_000, Some(5_000))],
                    ..Line::default()
                },
            ]),
            Provider::Lrclib,
        );
        let cfg = settings_2(OverlaySecondaryMode::NextLine);

        // Before line 0 (< 3s so no intro interlude): previews line 0 at progress 0.0.
        let before = project(Some(&lyrics), 400, 0, 10_000, &cfg, true);
        assert_eq!(before.primary.as_ref().unwrap().text, "Smooth line");
        assert_eq!(before.primary.as_ref().unwrap().progress, 0.0);

        // Halfway through line 0.
        let mid = project(Some(&lyrics), 3_000, 0, 10_000, &cfg, true);
        let p = mid.primary.unwrap();
        assert!(!p.word_timed);
        assert!((p.progress - 0.5).abs() < 1e-5);

        // Zero-duration cue (begin == end == 5000) spans to track end (10000) just like lyric_sync,
        // so it remains active and smoothly highlights across 5000..10000 instead of being skipped.
        let zero_mid = project(Some(&lyrics), 7_500, 0, 10_000, &cfg, true);
        let zero_primary = zero_mid.primary.unwrap();
        assert_eq!(zero_primary.text, "Instant");
        assert!((zero_primary.segments[0].progress - 0.5).abs() < 1e-5);
        let zero_end = project(Some(&lyrics), 10_000, 0, 10_000, &cfg, true);
        assert_eq!(zero_end.primary.unwrap().segments[0].progress, 1.0);
    }

    #[test]
    fn overlapping_words_clamp_to_next_word_start() {
        let lyrics = Lyrics::new(
            LyricsContent::Timed(vec![Line {
                time: 0,
                end: Some(4_000),
                text: "One two".into(),
                words: vec![
                    word("One ", 0, Some(3_000)),
                    word("two", 1_000, Some(4_000)),
                ],
                ..Line::default()
            }]),
            Provider::AppleMusic,
        );
        let snap = project(Some(&lyrics), 1_000, 0, 10_000, &settings_2(OverlaySecondaryMode::NextLine), true);
        let segs = &snap.primary.unwrap().segments;
        // "One " clamped to 0..1000 so it finishes right as "two" starts.
        assert_eq!(segs[0].progress, 1.0);
        assert_eq!(segs[1].progress, 0.0);
    }

    #[test]
    fn plain_static_and_instrumental_lyrics_project_gracefully() {
        let plain = Lyrics::new(
            LyricsContent::Plain("Line A\n\nLine B\nLine C".into()),
            Provider::Lrclib,
        );
        let cfg = settings_2(OverlaySecondaryMode::NextLine);
        let first = project(Some(&plain), 1_000, 0, 9_000, &cfg, true);
        assert_eq!(first.primary.as_ref().unwrap().text, "Line A");
        assert_eq!(first.secondary.as_deref(), Some("Line B"));
        let last = project(Some(&plain), 8_500, 0, 9_000, &cfg, true);
        assert_eq!(last.primary.as_ref().unwrap().text, "Line C");
        assert!(last.secondary.is_none());

        let static_lyrics = Lyrics::new(
            LyricsContent::Static(vec![
                StaticLine {
                    text: "こんにちは".into(),
                    romanized: Some("Konnichiwa".into()),
                    translated: Some("Hello".into()),
                },
                StaticLine {
                    text: "世界".into(),
                    romanized: None,
                    translated: None,
                },
            ]),
            Provider::AppleMusic,
        );
        let static_snap = project(
            Some(&static_lyrics),
            1_000,
            0,
            10_000,
            &settings_2(OverlaySecondaryMode::Romanization),
            false,
        );
        assert_eq!(static_snap.primary.as_ref().unwrap().text, "こんにちは");
        assert_eq!(static_snap.secondary.as_deref(), Some("Konnichiwa"));
        assert!(static_snap.secondary_is_annotation);

        let instr = Lyrics::new(LyricsContent::Instrumental, Provider::Lrclib);
        let instr_snap = project(Some(&instr), 1_200, 0, 180_000, &cfg, true);
        assert!(instr_snap.primary.as_ref().unwrap().instrumental);
        assert!(instr_snap.secondary.is_none());
    }

    #[test]
    fn screen_position_clamping_handles_default_multimonitor_and_disconnect() {
        let primary = ScreenRect { left: 0, top: 0, right: 1920, bottom: 1040 };
        let multi = ScreenRect { left: -1920, top: 0, right: 1920, bottom: 1080 };

        // Default position: bottom-centered on primary monitor.
        let def = clamp_position(None, [760, 120], primary, multi);
        assert_eq!(def, [(1920 - 760) / 2, 1040 - 120 - 48]);

        // Negative coordinate on a left secondary monitor stays valid.
        let left_monitor = clamp_position(Some([-1200, 500]), [760, 120], primary, multi);
        assert_eq!(left_monitor, [-1200, 500]);

        // Secondary monitor unplugged: virtual screen is now only primary -> clamped back on screen!
        let disconnected = clamp_position(Some([-1200, 2000]), [760, 120], primary, primary);
        assert_eq!(disconnected, [0, 1040 - 120]);

        // Way off to the right -> clamped to right edge.
        let right = clamp_position(Some([5000, 100]), [760, 120], primary, primary);
        assert_eq!(right, [1920 - 760, 100]);
    }

    #[test]
    fn hotkey_maps_to_win32_vk_and_norepeat_modifiers() {
        let ctrl_shift_l = Hotkey { key: "l".into(), ctrl: true, alt: false, shift: true };
        assert_eq!(
            hotkey_to_win32(&ctrl_shift_l),
            Some(Win32Hotkey { modifiers: 0x4000 | 0x0002 | 0x0004, vk: b'L' as u32 })
        );
        let f8 = Hotkey { key: "F8".into(), ctrl: false, alt: true, shift: false };
        assert_eq!(
            hotkey_to_win32(&f8),
            Some(Win32Hotkey { modifiers: 0x4000 | 0x0001, vk: 0x77 })
        );
        let space = Hotkey { key: "Space".into(), ctrl: true, alt: false, shift: false };
        assert_eq!(
            hotkey_to_win32(&space),
            Some(Win32Hotkey { modifiers: 0x4000 | 0x0002, vk: 0x20 })
        );
        let empty = Hotkey::default();
        assert_eq!(hotkey_to_win32(&empty), None);
    }

    #[test]
    fn render_frame_quantization_skips_negligible_jitter() {
        let base = RenderFrame {
            animate: true,
            snapshot: OverlaySnapshot {
                cue: 0,
                primary: Some(OverlayLine {
                    text: "Hello".into(),
                    segments: vec![OverlaySegment { text: "Hello".into(), progress: 0.500 }],
                    progress: 0.500,
                    word_timed: true,
                    instrumental: false,
                }),
                secondary: None,
                secondary_is_annotation: false,
                is_playing: true,
            },
            settings: LyricsOverlaySettings::default(),
            accent: [23, 156, 255],
            placeholder: None,
        };
        let mut tiny = base.clone();
        tiny.snapshot.primary.as_mut().unwrap().progress = 0.5001;
        tiny.snapshot.primary.as_mut().unwrap().segments[0].progress = 0.5001;
        assert!(base.same_visual(&tiny));
        assert!(!tiny.advances_from(&base));
        // Consecutive identical lyrics still move up, even at identical word progress.
        let mut next = base.clone();
        next.snapshot.cue = 1;
        assert!(next.advances_from(&base));
        assert!(!base.same_visual(&next));
        assert!(!base.advances_from(&next));
        next.animate = false;
        assert!(!next.advances_from(&base));
        next.animate = true;
        next.snapshot.is_playing = false;
        assert!(!next.advances_from(&base));

        let mut noticeable = base.clone();
        noticeable.snapshot.primary.as_mut().unwrap().segments[0].progress = 0.55;
        assert!(!base.same_visual(&noticeable));
    }
}
