use super::{Line, Lyrics, Word, romanize_russian};
use quick_xml::{Reader, events::{BytesStart, Event}};
use std::collections::HashMap;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Timing {
    begin: Option<u64>,
    end: Option<u64>,
}

impl Timing {
    fn read(element: &BytesStart<'_>) -> Self {
        Self {
            begin: attribute(element, b"begin").as_deref().and_then(milliseconds),
            end: attribute(element, b"end").as_deref().and_then(milliseconds),
        }
    }
}

#[derive(Default)]
struct Paragraph {
    key: String,
    timing: Timing,
    spans: Vec<Timing>,
    background_depth: Option<usize>,
    lead: Vec<Word>,
    background: Vec<Word>,
    timed_lead: bool,
}

impl Paragraph {
    fn append(&mut self, text: &str) {
        if text.is_empty() { return; }
        let timing = self.spans.iter().rev().copied().find(|timing| timing.begin.is_some());
        let words = if self.background_depth.is_some() {
            &mut self.background
        } else {
            self.timed_lead |= timing.is_some();
            &mut self.lead
        };
        let inherited = timing.unwrap_or(self.timing);
        let time = inherited.begin.unwrap_or_default();
        if let Some(last) = words.last_mut()
            && (text.trim().is_empty() || (last.time == time && last.end == inherited.end))
        {
            last.text.push_str(text);
        } else {
            words.push(Word { time, end: inherited.end, text: text.to_owned() });
        }
    }
}

#[derive(Default)]
struct Document {
    paragraphs: Vec<Paragraph>,
    translations: HashMap<String, String>,
    transliterations: HashMap<String, String>,
}

fn read_document(source: &str) -> Option<Document> {
    let mut reader = Reader::from_str(source);
    let mut body = false;
    let mut paragraph: Option<Paragraph> = None;
    let mut document = Document::default();
    let mut translation = false;
    let mut transliteration = false;
    let mut localized: Option<(String, String)> = None;

    loop {
        match reader.read_event().ok()? {
            Event::Start(element) => match element.local_name().as_ref() {
                b"body" => body = true,
                b"p" if body => {
                    paragraph = Some(Paragraph {
                        key: attribute(&element, b"itunes:key").unwrap_or_default(),
                        timing: Timing::read(&element),
                        ..Paragraph::default()
                    });
                }
                b"span" if paragraph.is_some() => {
                    let line = paragraph.as_mut()?;
                    line.spans.push(Timing::read(&element));
                    if attribute(&element, b"ttm:role").as_deref() == Some("x-bg") {
                        line.background_depth.get_or_insert(line.spans.len());
                    }
                }
                b"translation" if !body => translation = true,
                b"transliteration" if !body => transliteration = true,
                b"text" if translation || transliteration => {
                    localized = attribute(&element, b"for").map(|key| {
                        (key, attribute(&element, b"text").unwrap_or_default())
                    });
                }
                _ => {}
            },
            Event::End(element) => match element.local_name().as_ref() {
                b"body" => body = false,
                b"p" if body => document.paragraphs.extend(paragraph.take()),
                b"span" if paragraph.is_some() => {
                    let line = paragraph.as_mut()?;
                    if line.background_depth == Some(line.spans.len()) {
                        line.background_depth = None;
                    }
                    line.spans.pop();
                }
                b"translation" => translation = false,
                b"transliteration" => transliteration = false,
                b"text" => {
                    if let Some((key, text)) = localized.take()
                        && !text.trim().is_empty()
                    {
                        let map = if transliteration { &mut document.transliterations } else { &mut document.translations };
                        map.entry(key).or_insert(text);
                    }
                }
                _ => {}
            },
            Event::Empty(element) if element.local_name().as_ref() == b"br" => {
                if let Some(line) = &mut paragraph { line.append("\n"); }
            }
            Event::Empty(element) if (translation || transliteration) && element.local_name().as_ref() == b"text" => {
                if let (Some(key), Some(text)) = (attribute(&element, b"for"), attribute(&element, b"text"))
                    && !text.trim().is_empty()
                {
                    let map = if transliteration { &mut document.transliterations } else { &mut document.translations };
                    map.entry(key).or_insert(text);
                }
            }
            Event::Text(text) => {
                let text = text.decode().ok()?;
                if let Some(line) = &mut paragraph { line.append(&text); }
                if let Some((_, value)) = &mut localized { value.push_str(&text); }
            }
            Event::CData(text) => {
                if let Some(line) = &mut paragraph { line.append(&text.decode().ok()?); }
            }
            Event::GeneralRef(reference) => {
                let name = reference.decode().ok()?;
                let ch = match name.as_ref() {
                    "amp" => '&', "lt" => '<', "gt" => '>', "quot" => '"', "apos" => '\'',
                    _ => reference.resolve_char_ref().ok()??,
                };
                let mut buffer = [0; 4];
                let text = ch.encode_utf8(&mut buffer);
                if let Some(line) = &mut paragraph { line.append(text); }
                if let Some((_, value)) = &mut localized { value.push(ch); }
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
    if let Some(localized) = localized.filter(|text| Some(*text) != primary).and_then(read_document) {
        document.transliterations.extend(localized.transliterations);
        document.translations.extend(localized.translations);
        if document.paragraphs.is_empty()
            || (!document.paragraphs.iter().any(|line| line.timed_lead)
                && localized.paragraphs.iter().any(|line| line.timed_lead))
        {
            document.paragraphs = localized.paragraphs;
        }
    }
    let mut lines = Vec::new();
    let mut plain = Vec::new();
    for paragraph in document.paragraphs {
        let text = paragraph.lead.iter().map(|word| word.text.as_str()).collect::<String>();
        let text = text.trim().to_owned();
        if text.is_empty() { continue; }
        if let Some(time) = paragraph.timing.begin.or_else(|| paragraph.lead.first().filter(|_| paragraph.timed_lead).map(|word| word.time)) {
            let romanized = document.transliterations.get(&paragraph.key).cloned().or_else(|| romanize_russian(&text));
            lines.push(Line {
                time, end: paragraph.timing.end, text,
                words: if paragraph.timed_lead { paragraph.lead } else { Vec::new() },
                background: paragraph.background,
                romanized,
                translated: document.translations.get(&paragraph.key).cloned(),
            });
        } else {
            plain.push(text);
        }
    }
    if !lines.is_empty() {
        lines.sort_by_key(|line| line.time);
        Some(Lyrics::Timed(lines))
    } else {
        (!plain.is_empty()).then(|| Lyrics::Plain(plain.join("\n")))
    }
}

fn attribute(element: &BytesStart<'_>, key: &[u8]) -> Option<String> {
    element.try_get_attribute(key).ok()??.normalized_value(quick_xml::XmlVersion::Implicit1_0).ok().map(|value| value.into_owned())
}

fn milliseconds(raw: &str) -> Option<u64> {
    let raw = raw.trim();
    let seconds = if let Some(ms) = raw.strip_suffix("ms") {
        ms.parse::<f64>().ok()? / 1_000.0
    } else {
        let mut seconds = 0.0;
        for component in raw.strip_suffix('s').unwrap_or(raw).split(':') {
            seconds = seconds * 60.0 + component.parse::<f64>().ok()?;
        }
        seconds
    };
    (0.0..=7_200.0).contains(&seconds).then(|| (seconds * 1_000.0).round() as u64)
}
