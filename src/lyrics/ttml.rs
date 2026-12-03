use super::{
    Line, Lyrics, LyricsContent, Provider, StaticLine, VocalGroup, Word, romanization::has_kana,
    romanize,
};
use quick_xml::{
    Reader,
    events::{BytesStart, Event},
};
use std::collections::HashMap;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Timing {
    begin: Option<u64>,
    end: Option<u64>,
}

impl Timing {
    fn read(element: &BytesStart<'_>, units: TimeUnits) -> Self {
        let time =
            |key: &[u8]| attribute(element, key).and_then(|value| units.milliseconds(&value));
        let begin = time(b"begin");
        let end = time(b"end")
            .or_else(|| begin?.checked_add(time(b"dur")?))
            .filter(|end| begin.is_none_or(|begin| *end >= begin));
        Self { begin, end }
    }
}

#[derive(Clone, Copy)]
struct TimeUnits {
    frames_per_second: f64,
    subframe_rate: f64,
    ticks_per_second: f64,
}

impl Default for TimeUnits {
    fn default() -> Self {
        Self {
            frames_per_second: 30.,
            subframe_rate: 1.,
            ticks_per_second: 1.,
        }
    }
}

impl TimeUnits {
    fn read(root: &BytesStart<'_>) -> Self {
        let positive = |name: &[u8]| {
            attribute(root, name)
                .and_then(|value| value.parse::<f64>().ok())
                .filter(|value| value.is_finite() && *value > 0.)
        };
        let fps = positive(b"frameRate").unwrap_or(30.);
        let multiplier = attribute(root, b"frameRateMultiplier")
            .and_then(|value| {
                let (n, d) = value.split_once(' ')?;
                let value = n.parse::<f64>().ok()? / d.trim().parse::<f64>().ok()?;
                (value.is_finite() && value > 0.).then_some(value)
            })
            .unwrap_or(1.);
        let frames_per_second = fps * multiplier;
        let subframe_rate = positive(b"subFrameRate").unwrap_or(1.);
        let ticks_per_second =
            positive(b"tickRate").unwrap_or(if attribute(root, b"frameRate").is_some() {
                frames_per_second * subframe_rate
            } else {
                1.
            });
        Self {
            frames_per_second,
            subframe_rate,
            ticks_per_second,
        }
    }

    fn milliseconds(self, raw: &str) -> Option<u64> {
        let raw = raw.trim();
        let seconds = if let Some((number, multiplier)) = [
            ("ms", 0.001),
            ("s", 1.),
            ("m", 60.),
            ("h", 3_600.),
            ("f", 1. / self.frames_per_second),
            ("t", 1. / self.ticks_per_second),
        ]
        .into_iter()
        .find_map(|(suffix, factor)| raw.strip_suffix(suffix).map(|number| (number, factor)))
        {
            number.parse::<f64>().ok()? * multiplier
        } else {
            let components = raw.split(':').collect::<Vec<_>>();
            if let [hours, minutes, seconds, frames] = components.as_slice() {
                let frames = match frames.split_once('.') {
                    Some((frame, subframe)) => {
                        frame.parse::<f64>().ok()?
                            + subframe.parse::<f64>().ok()? / self.subframe_rate
                    }
                    None => frames.parse::<f64>().ok()?,
                };
                hours.parse::<f64>().ok()? * 3_600.
                    + minutes.parse::<f64>().ok()? * 60.
                    + seconds.parse::<f64>().ok()?
                    + frames / self.frames_per_second
            } else if components.len() <= 3 {
                components.iter().try_fold(0.0, |time, component| {
                    Some(time * 60. + component.parse::<f64>().ok()?)
                })?
            } else {
                return None;
            }
        };
        (0.0..=86_400.0)
            .contains(&seconds)
            .then(|| (seconds * 1000.0).round() as u64)
    }
}

#[derive(Default)]
struct Vocal {
    timing: Timing,
    text: String,
    words: Vec<Word>,
    romanized: String,
    romanized_words: Vec<Word>,
    translated: String,
    untimed: bool,
}

impl Vocal {
    fn append(&mut self, text: &str, timing: Timing, destination: Destination) {
        match destination {
            Destination::Lead(_) => {
                self.text.push_str(text);
                self.untimed |= timing.begin.is_none() && !text.trim().is_empty();
                append_word(&mut self.words, text, timing);
            }
            Destination::Romanized(_) => {
                self.romanized.push_str(text);
                append_word(&mut self.romanized_words, text, timing);
            }
            Destination::Translated(_) => self.translated.push_str(text),
        }
    }

    fn finish(
        mut self,
        romanized: Option<Vocal>,
        translated: Option<Vocal>,
        japanese: bool,
    ) -> VocalGroup {
        let roman_words = romanized
            .as_ref()
            .filter(|vocal| !vocal.words.is_empty())
            .map_or(self.romanized_words.as_slice(), |vocal| &vocal.words);
        let use_roman_timing =
            roman_words.len() == self.words.len()
                && self.words.iter().zip(roman_words).all(|(original, roman)| {
                    original.time == roman.time && original.end == roman.end
                });
        set_word_boundaries(&mut self.words);
        if use_roman_timing {
            for (index, (original, roman)) in self.words.iter_mut().zip(roman_words).enumerate() {
                original.romanized = Some(roman.text.clone());
                original.romanized_part_of_word = index + 1 < roman_words.len()
                    && !roman.text.ends_with(char::is_whitespace)
                    && !roman_words[index + 1].text.starts_with(char::is_whitespace);
            }
        }
        let time = self
            .timing
            .begin
            .or_else(|| self.words.iter().map(|word| word.time).min());
        let end = self
            .timing
            .end
            .or_else(|| self.words.iter().filter_map(|word| word.end).max());
        let text = self.text.trim().to_owned();
        let romanized = romanized
            .and_then(|vocal| nonempty(vocal.text))
            .or_else(|| nonempty(self.romanized))
            .or_else(|| romanize(&text, japanese));
        let translated = translated
            .and_then(|vocal| nonempty(vocal.text))
            .or_else(|| nonempty(self.translated));
        let words = if self.untimed { Vec::new() } else { self.words };
        VocalGroup {
            time,
            end,
            text,
            words,
            romanized,
            translated,
        }
    }
}

fn append_word(words: &mut Vec<Word>, text: &str, timing: Timing) {
    if let Some(last) = words.last_mut()
        && (text.trim().is_empty() || (timing.begin == Some(last.time) && timing.end == last.end))
    {
        last.text.push_str(text);
    } else if let Some(time) = timing.begin {
        words.push(Word {
            time,
            end: timing.end,
            text: text.to_owned(),
            ..Word::default()
        });
    }
}

fn set_word_boundaries(words: &mut [Word]) {
    for index in 0..words.len().saturating_sub(1) {
        words[index].part_of_word = !words[index].text.ends_with(char::is_whitespace)
            && !words[index + 1].text.starts_with(char::is_whitespace);
    }
}

fn nonempty(text: String) -> Option<String> {
    (!text.trim().is_empty()).then_some(text)
}

#[derive(Clone, Copy)]
enum Destination {
    Lead(Option<usize>),
    Romanized(Option<usize>),
    Translated(Option<usize>),
}

impl Destination {
    fn background(self) -> Option<usize> {
        match self {
            Self::Lead(index) | Self::Romanized(index) | Self::Translated(index) => index,
        }
    }
}

struct Span {
    timing: Timing,
    destination: Destination,
}

#[derive(Default)]
struct Paragraph {
    key: String,
    opposite: bool,
    spans: Vec<Span>,
    lead: Vocal,
    background: Vec<Vocal>,
}

impl Paragraph {
    fn start_span(&mut self, element: &BytesStart<'_>, units: TimeUnits) {
        let inherited = self
            .spans
            .last()
            .map_or(Destination::Lead(None), |span| span.destination);
        let timing = Timing::read(element, units);
        let destination = match attribute(element, b"role").as_deref() {
            Some("x-bg") => {
                let index = self.background.len();
                self.background.push(Vocal {
                    timing,
                    ..Vocal::default()
                });
                Destination::Lead(Some(index))
            }
            Some("x-roman") => Destination::Romanized(inherited.background()),
            Some("x-translation") => Destination::Translated(inherited.background()),
            _ => inherited,
        };
        self.spans.push(Span {
            timing,
            destination,
        });
    }

    fn append(&mut self, text: &str) {
        let timing = self
            .spans
            .iter()
            .rev()
            .map(|span| span.timing)
            .find(|timing| timing.begin.is_some())
            .unwrap_or_default();
        let destination = self
            .spans
            .last()
            .map_or(Destination::Lead(None), |span| span.destination);
        let vocal = destination
            .background()
            .map_or(&mut self.lead, |index| &mut self.background[index]);
        vocal.append(text, timing, destination);
    }
}

#[derive(Default)]
struct Document {
    paragraphs: Vec<Paragraph>,
    translations: HashMap<String, Vocal>,
    transliterations: HashMap<String, Vocal>,
    songwriters: Vec<String>,
    japanese: bool,
}

#[derive(Clone, Copy)]
enum Localization {
    Translation,
    Transliteration,
}

impl Document {
    fn localizations(&mut self, kind: Localization) -> &mut HashMap<String, Vocal> {
        match kind {
            Localization::Translation => &mut self.translations,
            Localization::Transliteration => &mut self.transliterations,
        }
    }
}

enum Metadata {
    Localized {
        key: String,
        kind: Localization,
        vocal: Vocal,
        spans: Vec<Timing>,
    },
    Writer(String),
}

fn append(text: &str, paragraph: &mut Option<Paragraph>, metadata: &mut Option<Metadata>) {
    if let Some(paragraph) = paragraph {
        paragraph.append(text);
    }
    match metadata {
        Some(Metadata::Localized { vocal, spans, .. }) => {
            let timing = spans
                .iter()
                .rev()
                .copied()
                .find(|timing| timing.begin.is_some())
                .unwrap_or_default();
            vocal.append(text, timing, Destination::Lead(None));
        }
        Some(Metadata::Writer(writer)) => writer.push_str(text),
        None => {}
    }
}

fn read_document(source: &str) -> Option<Document> {
    let mut reader = Reader::from_str(source);
    let mut contexts: Vec<bool> = Vec::new();
    let mut paragraph: Option<Paragraph> = None;
    let mut document = Document::default();
    let mut localization = None;
    let mut metadata = None;
    let mut units = TimeUnits::default();

    loop {
        match reader.read_event().ok()? {
            Event::Start(element) => match element.local_name().as_ref() {
                b"tt" => {
                    units = TimeUnits::read(&element);
                    document.japanese = attribute(&element, b"lang")
                        .is_some_and(|lang| lang.split('-').next() == Some("ja"));
                }
                b"body" | b"div"
                    if !contexts.is_empty() || element.local_name().as_ref() == b"body" =>
                {
                    contexts.push(opposite(
                        &element,
                        contexts.last().copied().unwrap_or(false),
                    ));
                }
                b"p" if !contexts.is_empty() => {
                    paragraph = Some(Paragraph {
                        key: attribute(&element, b"key")
                            .or_else(|| attribute(&element, b"id"))
                            .unwrap_or_default(),
                        opposite: opposite(&element, contexts.last().copied().unwrap_or(false)),
                        lead: Vocal {
                            timing: Timing::read(&element, units),
                            ..Vocal::default()
                        },
                        ..Paragraph::default()
                    });
                }
                b"span" => {
                    if let Some(paragraph) = &mut paragraph {
                        paragraph.start_span(&element, units);
                    } else if let Some(Metadata::Localized { spans, .. }) = &mut metadata {
                        spans.push(Timing::read(&element, units));
                    }
                }
                b"translation" if contexts.is_empty() => {
                    localization = Some(Localization::Translation)
                }
                b"transliteration" if contexts.is_empty() => {
                    localization = Some(Localization::Transliteration)
                }
                b"text" => {
                    if let Some(kind) = localization
                        && let Some(key) = attribute(&element, b"for")
                    {
                        metadata = Some(Metadata::Localized {
                            key,
                            kind,
                            vocal: Vocal {
                                text: attribute(&element, b"text").unwrap_or_default(),
                                ..Vocal::default()
                            },
                            spans: Vec::new(),
                        });
                    }
                }
                b"songwriter" if contexts.is_empty() => {
                    metadata = Some(Metadata::Writer(String::new()))
                }
                _ => {}
            },
            Event::End(element) => match element.local_name().as_ref() {
                b"body" | b"div" => {
                    contexts.pop();
                }
                b"p" => document.paragraphs.extend(paragraph.take()),
                b"span" => {
                    if let Some(paragraph) = &mut paragraph {
                        paragraph.spans.pop();
                    } else if let Some(Metadata::Localized { spans, .. }) = &mut metadata {
                        spans.pop();
                    }
                }
                b"translation" | b"transliteration" => localization = None,
                b"text" => {
                    if let Some(Metadata::Localized {
                        key, kind, vocal, ..
                    }) = metadata.take()
                        && !vocal.text.trim().is_empty()
                    {
                        document.localizations(kind).entry(key).or_insert(vocal);
                    }
                }
                b"songwriter" => {
                    if let Some(Metadata::Writer(writer)) = metadata.take()
                        && !writer.trim().is_empty()
                    {
                        document.songwriters.push(writer.trim().into());
                    }
                }
                _ => {}
            },
            Event::Empty(element) => match element.local_name().as_ref() {
                b"br" => append("\n", &mut paragraph, &mut metadata),
                b"text" => {
                    if let Some(kind) = localization
                        && let (Some(key), Some(text)) =
                            (attribute(&element, b"for"), attribute(&element, b"text"))
                        && !text.trim().is_empty()
                    {
                        document.localizations(kind).entry(key).or_insert(Vocal {
                            text,
                            ..Vocal::default()
                        });
                    }
                }
                _ => {}
            },
            Event::Text(text) => append(&text.decode().ok()?, &mut paragraph, &mut metadata),
            Event::CData(text) => append(&text.decode().ok()?, &mut paragraph, &mut metadata),
            Event::GeneralRef(reference) => {
                let name = reference.decode().ok()?;
                let ch = match name.as_ref() {
                    "amp" => '&',
                    "lt" => '<',
                    "gt" => '>',
                    "quot" => '"',
                    "apos" => '\'',
                    _ => reference.resolve_char_ref().ok()??,
                };
                append(ch.encode_utf8(&mut [0; 4]), &mut paragraph, &mut metadata);
            }
            Event::DocType(_) => return None,
            Event::Eof => break,
            _ => {}
        }
    }
    Some(document)
}

pub(super) fn parse(primary: Option<&str>, localized: Option<&str>) -> Option<Lyrics> {
    let mut document = primary.and_then(read_document).unwrap_or_default();
    if let Some(localized) = localized
        .filter(|text| Some(*text) != primary)
        .and_then(read_document)
    {
        let syllable_sync = |document: &Document| {
            document
                .paragraphs
                .iter()
                .any(|line| !line.lead.words.is_empty())
        };
        let use_localized_lines = document.paragraphs.is_empty()
            || (!syllable_sync(&document) && syllable_sync(&localized));
        document.japanese |= localized.japanese;
        document.transliterations.extend(localized.transliterations);
        document.translations.extend(localized.translations);
        for writer in localized.songwriters {
            if !document.songwriters.contains(&writer) {
                document.songwriters.push(writer);
            }
        }
        if use_localized_lines {
            document.paragraphs = localized.paragraphs;
        }
    }
    let mut lines = Vec::new();
    let mut plain = Vec::new();
    let japanese = document.japanese
        || document
            .paragraphs
            .iter()
            .any(|line| has_kana(&line.lead.text));
    for paragraph in document.paragraphs {
        let lead = paragraph.lead.finish(
            document.transliterations.remove(&paragraph.key),
            document.translations.remove(&paragraph.key),
            japanese,
        );
        if lead.text.is_empty() {
            continue;
        }
        if let Some(time) = lead.time {
            let background = paragraph
                .background
                .into_iter()
                .map(|vocal| vocal.finish(None, None, japanese))
                .filter(|vocal| !vocal.text.is_empty())
                .collect();
            lines.push(Line {
                time,
                end: lead.end,
                text: lead.text,
                words: lead.words,
                background,
                opposite_aligned: paragraph.opposite,
                romanized: lead.romanized,
                translated: lead.translated,
            });
        } else {
            plain.push(StaticLine {
                text: lead.text,
                romanized: lead.romanized,
                translated: lead.translated,
            });
        }
    }
    let content = if !lines.is_empty() {
        lines.sort_by_key(|line| line.time);
        LyricsContent::Timed(lines)
    } else if !plain.is_empty() {
        LyricsContent::Static(plain)
    } else {
        return None;
    };
    let mut lyrics = Lyrics::new(content, Provider::AppleMusic);
    lyrics.credits.songwriters = document.songwriters;
    Some(lyrics)
}

fn attribute(element: &BytesStart<'_>, name: &[u8]) -> Option<String> {
    element
        .attributes()
        .filter_map(Result::ok)
        .find(|attribute| attribute.key.local_name().as_ref() == name)?
        .normalized_value(quick_xml::XmlVersion::Implicit1_0)
        .ok()
        .map(|value| value.into_owned())
}

fn opposite(element: &BytesStart<'_>, inherited: bool) -> bool {
    match attribute(element, b"agent").as_deref() {
        Some("v2" | "v2000") => true,
        Some("v1") => false,
        _ => inherited,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_inherited_agents_background_groups_and_localizations() {
        let ttml = r#"<tt xmlns:itunes="urn:apple:itunes" xmlns:ttm="urn:w3:ttm">
            <head><metadata><itunes:iTunesMetadata><itunes:songwriters>
                <itunes:songwriter>One &amp; Two</itunes:songwriter>
            </itunes:songwriters></itunes:iTunesMetadata></metadata></head>
            <body><div ttm:agent="v2">
                <p itunes:key="L1" begin="01.20s" end="3s"><span begin="1.2s" end="1.5s">Hel</span><span begin="1.5s" end="1.9s">lo </span><span begin="1.9s" end="2.5s">world</span>
                    <span ttm:role="x-bg" begin="2.1s" end="2.8s"><span begin="2.1s" end="2.8s">oh</span></span>
                    <span ttm:role="x-bg" begin="2.2s" end="3s">ah<span ttm:role="x-translation">exclamation</span></span>
                    <span ttm:role="x-roman">Hello world</span>
                </p>
                <p ttm:agent="v1" begin="4s">A line without syllable timings</p>
            </div></body></tt>"#;
        let localized = r#"<tt><head><translations><translation><text for="L1">Привет</text></translation></translations><transliterations><transliteration>
            <text for="L1"><span begin="1.2s" end="1.5s">Hel</span><span begin="1.5s" end="1.9s">lo </span><span begin="1.9s" end="2.5s">world</span></text>
        </transliteration></transliterations></head></tt>"#;
        let lyrics = parse(Some(ttml), Some(localized)).unwrap();
        assert_eq!(lyrics.credits.songwriters, ["One & Two"]);
        let LyricsContent::Timed(lines) = lyrics.content else {
            panic!("expected sync")
        };
        assert_eq!(lines[0].text, "Hello world");
        assert_eq!(lines[0].time, 1200);
        assert!(lines[0].opposite_aligned);
        assert_eq!(lines[0].words[0].romanized.as_deref(), Some("Hel"));
        assert!(lines[0].words[0].part_of_word);
        assert_eq!(lines[0].translated.as_deref(), Some("Привет"));
        assert_eq!(lines[0].background.len(), 2);
        assert_eq!(lines[0].background[1].text, "ah");
        assert_eq!(lines[0].background[1].time, Some(2200));
        assert_eq!(
            lines[0].background[1].translated.as_deref(),
            Some("exclamation")
        );
        assert!(!lines[1].opposite_aligned);
        assert!(lines[1].words.is_empty());
    }

    #[test]
    fn converts_clock_frames_ticks_and_durations() {
        let ttml = r#"<tt xmlns:ttp="urn:w3:ttp" ttp:frameRate="25" ttp:subFrameRate="2" ttp:tickRate="100">
            <body><div><p begin="00:00:02:12.1" dur="150t">Two and a half seconds</p></div></body></tt>"#;
        let lyrics = parse(Some(ttml), None).unwrap();
        let LyricsContent::Timed(lines) = lyrics.content else {
            panic!("expected sync")
        };
        assert_eq!(lines[0].time, 2500);
        assert_eq!(lines[0].end, Some(4000));
    }

    #[test]
    fn untimed_localized_text_stays_static() {
        let ttml = "<tt><head><translation><text for='1'>localized</text></translation></head><body><p key='1'>original</p></body></tt>";
        let lyrics = parse(Some(ttml), None).unwrap();
        let LyricsContent::Static(lines) = lyrics.content else {
            panic!("expected static lyrics")
        };
        assert_eq!(lines[0].text, "original");
        assert_eq!(lines[0].translated.as_deref(), Some("localized"));
    }
}
