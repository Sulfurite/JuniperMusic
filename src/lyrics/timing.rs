//! Source-time hints only. Overlay animation offsets never enter this path.
use super::{Line, Lyrics, LyricsContent, Word};
use serde::Serialize;

#[derive(Default, Debug, Serialize)]
pub(crate) struct Timing {
    instrumental: bool,
    spans: Vec<[u64; 4]>,
}

fn vocal(text: &str) -> bool {
    let s = text.trim();
    s.chars().any(char::is_alphanumeric)
        && !(s.starts_with('[') && s.ends_with(']'))
        && ![
            "instrumental",
            "lyrics by",
            "written by",
            "перевод:",
            "текст песни",
            "инструментал",
        ]
        .iter()
        .any(|label| s.to_lowercase().starts_with(label))
}

impl Timing {
    pub fn from_lyrics(lyrics: &Lyrics, duration: u64) -> Self {
        let duration = if duration == 0 {
            86_400_000
        } else {
            duration.min(86_400_000)
        };
        let mut result = Self::default();
        match &lyrics.content {
            LyricsContent::Instrumental => result.instrumental = true,
            LyricsContent::Timed(lines) => result.lines(lines, duration),
            _ => {}
        }
        result
    }

    fn lines(&mut self, lines: &[Line], duration: u64) {
        for (i, line) in lines.iter().enumerate() {
            let next = lines.get(i + 1).map_or(duration, |l| l.time).min(duration);
            let stop = line
                .end
                .unwrap_or(next.min(line.time.saturating_add(5000)))
                .min(duration);
            let lead = u64::from(line.opposite_aligned);
            if vocal(&line.text) || line.text.trim().is_empty() {
                self.group(
                    &line.words,
                    &line.text,
                    line.time,
                    stop,
                    lead,
                    line.end.is_some(),
                );
            }
            for group in &line.background {
                let start = group.time.unwrap_or(line.time);
                self.group(
                    &group.words,
                    &group.text,
                    start,
                    group.end.unwrap_or(stop).min(duration),
                    2,
                    group.end.is_some(),
                );
            }
        }
        self.spans.retain(|&[a, b, _, _]| {
            a < b && b <= duration && (a < 30_000 || b.saturating_add(30_000) > duration)
        });
        self.spans.sort_unstable_by_key(|s| (s[2], s[0]));
        let mut merged: Vec<[u64; 4]> = Vec::new();
        for [start, end, role, confidence] in self.spans.drain(..) {
            if let Some(last) = merged.last_mut()
                && last[2] == role
                && last[1] >= start
            {
                last[1] = last[1].max(end);
                last[3] = last[3].max(confidence);
            } else {
                merged.push([start, end, role, confidence]);
            }
        }
        merged.sort_unstable();
        if merged.len() <= 1024 {
            self.spans = merged;
        }
    }

    fn group(
        &mut self,
        words: &[Word],
        text: &str,
        start: u64,
        stop: u64,
        role: u64,
        explicit: bool,
    ) {
        let old = self.spans.len();
        for (i, w) in words.iter().enumerate() {
            if !vocal(&w.text) {
                continue;
            }
            let end = w.end.filter(|&end| end > w.time).unwrap_or_else(|| {
                words
                    .get(i + 1)
                    .map_or(stop, |n| n.time)
                    .min(stop)
                    .min(w.time.saturating_add(850))
            });
            if end > w.time {
                self.spans
                    .push([w.time, end, role, if w.end.is_some() { 95 } else { 72 }]);
            }
        }
        if old == self.spans.len() && vocal(text) && stop > start {
            self.spans
                .push([start, stop, role, if explicit { 80 } else { 55 }]);
        }
    }
}

#[test]
fn respects_word_gaps_roles_and_service_labels() {
    use super::{Provider, VocalGroup};
    let word = |time| Word {
        time,
        end: Some(time + 200),
        text: "а".into(),
        ..Default::default()
    };
    let l = Lyrics::new(
        LyricsContent::Timed(vec![
            Line {
                text: "[intro]".into(),
                ..Default::default()
            },
            Line {
                time: 10,
                text: "а".into(),
                words: vec![word(10), word(60), word(800)],
                translated: Some("skip".into()),
                background: vec![VocalGroup {
                    words: vec![word(40)],
                    ..Default::default()
                }],
                ..Default::default()
            },
            Line {
                time: 2000,
                text: "я".into(),
                opposite_aligned: true,
                ..Default::default()
            },
        ]),
        Provider::File,
    );
    let hints = Timing::from_lyrics(&l, 9000);
    assert_eq!(
        hints.spans,
        [
            [10, 260, 0, 95],
            [40, 240, 2, 95],
            [800, 1000, 0, 95],
            [2000, 7000, 1, 55]
        ]
    );
    assert!(!serde_json::to_string(&hints).unwrap().contains("skip"));
}
