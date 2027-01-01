use crate::{
    i18n::t,
    catalog::{Catalog, http_client, limited_body},
    model::Track,
};
use serde::{Deserialize, Serialize};

mod romanization;
mod timing;
pub(crate) use timing::Timing;
pub(crate) mod spicy;
mod ttml;
pub(crate) mod custom;

pub struct Lyrics {
    pub content: LyricsContent,
    pub credits: Credits,
}

impl Lyrics {
    pub fn new(content: LyricsContent, provider: Provider) -> Self {
        Self {
            content,
            credits: Credits {
                provider,
                ..Credits::default()
            },
        }
    }

    fn precision(&self) -> u8 {
        match &self.content {
            LyricsContent::Timed(lines) if lines.iter().any(|line| !line.words.is_empty()) => 3,
            LyricsContent::Timed(_) => 2,
            LyricsContent::Plain(_) | LyricsContent::Static(_) => 1,
            LyricsContent::Instrumental => 0,
        }
    }

    fn localization(&self) -> usize {
        match &self.content {
            LyricsContent::Timed(lines) => lines
                .iter()
                .map(|line| {
                    usize::from(line.romanized.is_some()) + usize::from(line.translated.is_some())
                })
                .sum(),
            LyricsContent::Static(lines) => lines
                .iter()
                .map(|line| {
                    usize::from(line.romanized.is_some()) + usize::from(line.translated.is_some())
                })
                .sum(),
            _ => 0,
        }
    }
}

pub enum LyricsContent {
    Timed(Vec<Line>),
    Plain(String),
    Static(Vec<StaticLine>),
    Instrumental,
}

pub struct StaticLine {
    pub text: String,
    pub romanized: Option<String>,
    pub translated: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Provider {
    File,
    AppleMusic,
    Lrclib,
    SpicyCommunity,
    Spotify,
    #[default]
    Unknown,
}

impl Provider {
    pub fn label(self) -> &'static str {
        match self {
            Self::File => t("Свой файл TTML"),
            Self::AppleMusic => "Apple Music",
            Self::Lrclib => "LRCLIB",
            Self::SpicyCommunity => "Spicy Lyrics",
            Self::Spotify => "Spotify",
            Self::Unknown => t("Неизвестный источник"),
        }
    }
}

#[derive(Default)]
pub struct Credits {
    pub provider: Provider,
    pub songwriters: Vec<String>,
    pub uploader: Option<Contributor>,
    pub maker: Option<Contributor>,
    pub via_spicy: bool,
}

pub struct Contributor {
    pub name: String,
    pub url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpicyMode {
    #[default]
    Disabled,
    CommunityFirst,
    FillGaps,
}

#[derive(Default)]
pub struct Line {
    pub time: u64,
    pub end: Option<u64>,
    pub text: String,
    pub words: Vec<Word>,
    pub background: Vec<VocalGroup>,
    pub opposite_aligned: bool,
    pub romanized: Option<String>,
    pub translated: Option<String>,
}

#[derive(Default)]
pub struct VocalGroup {
    pub time: Option<u64>,
    pub end: Option<u64>,
    pub text: String,
    pub words: Vec<Word>,
    pub romanized: Option<String>,
    pub translated: Option<String>,
}

#[derive(Default)]
pub struct Word {
    pub time: u64,
    pub end: Option<u64>,
    pub text: String,
    pub romanized: Option<String>,
    pub part_of_word: bool,
    pub romanized_part_of_word: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LyricsError {
    Missing,
    Network,
    Invalid,
}

impl LyricsError {
    pub fn label(self) -> &'static str {
        match self {
            Self::Missing => t("Для этой версии трека текст пока не найден."),
            Self::Network => t("Не удалось связаться с сервисом текстов."),
            Self::Invalid => t("Сервис текстов вернул неожиданный ответ."),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Response {
    track_name: Option<String>,
    artist_name: Option<String>,
    album_name: Option<String>,
    duration: Option<f64>,
    #[serde(default)]
    instrumental: bool,
    plain_lyrics: Option<String>,
    synced_lyrics: Option<String>,
}

const USER_AGENT: &str = concat!("Juniper Music/", env!("CARGO_PKG_VERSION"));

#[derive(Clone, Default)]
pub(crate) struct Request(std::sync::Arc<tokio::sync::OnceCell<Option<std::sync::Arc<Lyrics>>>>);

impl Request {
    pub async fn timed(&self, track: &Track, catalog: Option<&Catalog>, mode: SpicyMode) -> Option<std::sync::Arc<Lyrics>> {
        self.0.get_or_init(|| async { primary(track, catalog, mode).await.map(std::sync::Arc::new) }).await.clone()
    }

    pub async fn display(&self, track: &Track, catalog: Option<&Catalog>, mode: SpicyMode)
        -> Result<std::sync::Arc<Lyrics>, LyricsError>
    {
        if let Some(result) = self.timed(track, catalog, mode).await { return Ok(result); }
        lrclib(track, catalog).await.map(std::sync::Arc::new)
    }
}

async fn primary(
    track: &Track,
    catalog: Option<&Catalog>,
    mode: SpicyMode,
) -> Option<Lyrics> {
    let entry = custom::Entry::song(track);
    if let Ok(Some(lyrics)) = tokio::task::spawn_blocking(move || custom::kept(&entry)).await {
        return Some(lyrics);
    }
    let apple = async {
        match catalog {
            Some(catalog) => apple_lyrics(track, catalog).await,
            None => None,
        }
    };
    match mode {
        SpicyMode::Disabled => apple.await,
        SpicyMode::CommunityFirst => {
            let spicy = spicy::for_track(track);
            tokio::pin!(apple, spicy);
            tokio::select! {
                result = &mut spicy => {
                    if result.as_ref().is_some_and(|lyrics| lyrics.credits.provider == Provider::SpicyCommunity) {
                        result
                    } else {
                        select_source(apple.await, result, mode)
                    }
                }
                result = &mut apple => select_source(result, spicy.await, mode),
            }
        }
        SpicyMode::FillGaps => {
            let apple = apple.await;
            if apple.as_ref().is_some_and(|lyrics| lyrics.precision() == 3) {
                apple
            } else {
                select_source(apple, spicy::for_track(track).await, mode)
            }
        }
    }
}

fn select_source(apple: Option<Lyrics>, spicy: Option<Lyrics>, mode: SpicyMode) -> Option<Lyrics> {
    match (apple, spicy) {
        (Some(apple), Some(spicy)) => {
            if mode == SpicyMode::CommunityFirst
                && spicy.credits.provider == Provider::SpicyCommunity
            {
                Some(spicy)
            } else if apple.precision() == 3
                || (apple.precision(), apple.localization())
                    >= (spicy.precision(), spicy.localization())
            {
                Some(apple)
            } else {
                Some(spicy)
            }
        }
        (apple, spicy) => apple.or(spicy),
    }
}

async fn lrclib(track: &Track, catalog: Option<&Catalog>) -> Result<Lyrics, LyricsError> {
    if track.title.is_empty() || track.artist.is_empty() {
        return Err(LyricsError::Missing);
    }
    let client = http_client().map_err(|_| LyricsError::Network)?;
    let name = [("track_name", &track.title), ("artist_name", &track.artist)];
    let mut request = client
        .get("https://lrclib.net/api/get-cached")
        .header("User-Agent", USER_AGENT)
        .query(&name);
    if !track.album.is_empty() {
        request = request.query(&[("album_name", &track.album)]);
    }
    if (1000..=3_600_000).contains(&track.duration) {
        request = request.query(&[("duration", track.duration as f64 / 1000.0)]);
    }
    let response = request.send().await.map_err(|_| LyricsError::Network)?;
    let mut text = if response.status() == reqwest::StatusCode::NOT_FOUND {
        None
    } else {
        Some(decode::<Response>(response).await?)
    };
    let complete = |candidate: Option<&Response>| {
        candidate.is_some_and(|entry| entry.instrumental || entry.has_timing())
    };
    if !complete(text.as_ref()) {
        let mut results = match search(&client, &track.title).await {
            Ok(results) => results,
            Err(error) if text.is_none() => return Err(error),
            Err(_) => Vec::new(),
        };
        if !results
            .iter()
            .any(|entry| entry.matches(track) && entry.has_timing())
            && let Some(catalog) = catalog
        {
            let aliases = tokio::time::timeout(
                std::time::Duration::from_secs(5),
                catalog.lyric_aliases(track),
            )
            .await
            .unwrap_or_default();
            if let Some(alias) = aliases
                .iter()
                .find(|alias| key(&alias.title) != key(&track.title))
                && let Ok(localized) = search(&client, &alias.title).await
            {
                results.extend(localized);
            }
            if let Some(candidate) = best_candidate(results, std::iter::once(track).chain(&aliases))
                && (candidate.has_timing() || text.is_none())
            {
                text = Some(candidate);
            }
        } else if let Some(candidate) = best_candidate(results, std::iter::once(track))
            && (candidate.has_timing() || text.is_none())
        {
            text = Some(candidate);
        }
    }
    let text = text.ok_or(LyricsError::Missing)?;
    if text.instrumental {
        return Ok(Lyrics::new(LyricsContent::Instrumental, Provider::Lrclib));
    }
    let lines = text
        .synced_lyrics
        .as_deref()
        .map_or_else(Vec::new, timed_lines);
    if !lines.is_empty() {
        return Ok(Lyrics::new(LyricsContent::Timed(lines), Provider::Lrclib));
    }
    let plain = text
        .plain_lyrics
        .filter(|plain| !plain.trim().is_empty())
        .ok_or(LyricsError::Missing)?;
    let japanese = romanization::has_kana(&plain);
    let lines: Vec<_> = plain
        .lines()
        .map(|text| StaticLine {
            text: text.to_owned(),
            romanized: romanize(text, japanese),
            translated: None,
        })
        .collect();
    let content = if lines.iter().any(|line| line.romanized.is_some()) {
        LyricsContent::Static(lines)
    } else {
        LyricsContent::Plain(plain)
    };
    Ok(Lyrics::new(content, Provider::Lrclib))
}

async fn apple_lyrics(track: &Track, catalog: &Catalog) -> Option<Lyrics> {
    let mut plain = None;
    for syllables in [true, false] {
        let request = catalog.lyric_document(track, syllables);
        let Ok(Some(document)) =
            tokio::time::timeout(std::time::Duration::from_secs(3), request).await
        else {
            continue;
        };
        match ttml::parse(
            document.ttml.as_deref(),
            document.ttml_localizations.as_deref(),
        ) {
            Some(lyrics) if lyrics.precision() == 3 => return Some(lyrics),
            Some(lyrics)
                if plain.as_ref().is_none_or(|previous: &Lyrics| {
                    (lyrics.precision(), lyrics.localization())
                        > (previous.precision(), previous.localization())
                }) =>
            {
                plain = Some(lyrics)
            }
            _ => {}
        }
    }
    plain
}

async fn search(client: &reqwest::Client, title: &str) -> Result<Vec<Response>, LyricsError> {
    let response = client
        .get("https://lrclib.net/api/search")
        .query(&[("track_name", title)])
        .header("User-Agent", USER_AGENT)
        .send()
        .await
        .map_err(|_| LyricsError::Network)?;
    decode(response).await
}

fn best_candidate<'a>(
    responses: Vec<Response>,
    variants: impl IntoIterator<Item = &'a Track>,
) -> Option<Response> {
    let variants = variants.into_iter().collect::<Vec<_>>();
    responses
        .into_iter()
        .filter_map(|response| {
            let rank = variants
                .iter()
                .filter(|track| response.matches(track))
                .map(|track| {
                    let album_matches = response
                        .album_name
                        .as_deref()
                        .is_some_and(|album| album_key(album) == album_key(&track.album));
                    let distance = response.duration.map_or(u64::MAX, |seconds| {
                        track.duration.abs_diff((seconds * 1000.0).round() as u64)
                    });
                    (
                        response.has_timing(),
                        album_matches,
                        std::cmp::Reverse(distance),
                    )
                })
                .max()?;
            Some((rank, response))
        })
        .max_by_key(|(rank, _)| *rank)
        .map(|(_, response)| response)
}

impl Response {
    fn has_timing(&self) -> bool {
        self.synced_lyrics
            .as_ref()
            .is_some_and(|text| !text.trim().is_empty())
    }

    fn matches(&self, track: &Track) -> bool {
        let duration_matches = self
            .duration
            .is_some_and(|duration| (duration - track.duration as f64 / 1000.).abs() <= 3.0);
        let artist_matches = self.artist_name.as_deref().is_some_and(|artist| {
            key(artist) == key(&track.artist)
                || (duration_matches && artist_key(artist) == artist_key(&track.artist))
        });
        self.track_name
            .as_deref()
            .is_some_and(|title| key(title) == key(&track.title))
            && artist_matches
            && (track.duration == 0 || duration_matches)
    }
}

fn key(name: &str) -> String {
    latin_key(name)
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn artist_key(name: &str) -> String {
    let normalized = key(name);
    let words = normalized.split_whitespace().collect::<Vec<_>>();
    words
        .iter()
        .enumerate()
        .filter(|(index, word)| {
            *index == 0 || *index + 1 == words.len() || !matches!(**word, "and" | "i")
        })
        .map(|(_, word)| *word)
        .collect::<Vec<_>>()
        .join(" ")
}

fn album_key(name: &str) -> String {
    let normalized = key(name);
    normalized
        .strip_suffix(" single")
        .or_else(|| normalized.strip_suffix(" ep"))
        .unwrap_or(&normalized)
        .to_owned()
}

const RUSSIAN: [&str; 32] = [
    "a", "b", "v", "g", "d", "e", "zh", "z", "i", "y", "k", "l", "m", "n", "o", "p", "r", "s", "t",
    "u", "f", "kh", "ts", "ch", "sh", "shch", "", "y", "", "e", "yu", "ya",
];

pub(crate) fn latin_key(name: &str) -> String {
    let mut key = String::new();
    for symbol in name.trim().to_lowercase().chars() {
        match symbol {
            'а'..='я' => key.push_str(RUSSIAN[symbol as usize - 'а' as usize]),
            'ё' => key.push('e'),
            _ => key.push(symbol),
        }
    }
    key
}

fn romanize_russian(text: &str) -> Option<String> {
    let mut romanized = String::with_capacity(text.len());
    let mut has_cyrillic = false;
    for symbol in text.chars() {
        let latin = match symbol {
            'а'..='я' => RUSSIAN[symbol as usize - 'а' as usize],
            'А'..='Я' => RUSSIAN[symbol as usize - 'А' as usize],
            'ё' | 'Ё' => "yo",
            _ => {
                romanized.push(symbol);
                continue;
            }
        };
        has_cyrillic = true;
        if symbol.is_uppercase()
            && let Some((head, tail)) = latin.split_at_checked(1)
        {
            romanized.push(head.as_bytes()[0].to_ascii_uppercase() as char);
            romanized.push_str(tail);
        } else {
            romanized.push_str(latin);
        }
    }
    has_cyrillic.then_some(romanized)
}

fn romanize(text: &str, japanese_document: bool) -> Option<String> {
    romanization::transform(text, japanese_document).or_else(|| romanize_russian(text))
}

async fn decode<T: serde::de::DeserializeOwned>(
    response: reqwest::Response,
) -> Result<T, LyricsError> {
    let response = response
        .error_for_status()
        .map_err(|_| LyricsError::Network)?;
    let body = limited_body(response, 1024 * 1024)
        .await
        .map_err(|_| LyricsError::Network)?;
    serde_json::from_slice(&body).map_err(|_| LyricsError::Invalid)
}

fn timed_lines(source: &str) -> Vec<Line> {
    let source = source.trim_start_matches('\u{feff}');
    let japanese = romanization::has_kana(source);
    let offset = source
        .lines()
        .find_map(|line| {
            line.trim()
                .strip_prefix("[offset:")?
                .strip_suffix(']')?
                .parse::<i64>()
                .ok()
        })
        .unwrap_or(0);
    // Each timestamp copies the entire line, including all enhanced LRC words.
    // Cap the expanded work as well as the size of the HTTP body.
    let mut budget = 4 * 1024 * 1024usize;
    let mut result = Vec::new();
    for line in source.lines() {
        let mut rest = line.trim_start_matches('\u{feff}').trim_start();
        let start = result.len();
        while let Some((mark, remainder)) =
            rest.strip_prefix('[').and_then(|tail| tail.split_once(']'))
        {
            let Some(time) = timestamp(mark) else {
                break;
            };
            // Check before allocating a Line even if the whole input is tags.
            if result.len() - start >= budget / std::mem::size_of::<Line>() {
                return Vec::new();
            }
            result.push(Line {
                time: time.saturating_add_signed(offset),
                ..Line::default()
            });
            rest = remainder;
        }
        let copies = result.len() - start;
        if copies != 0 {
            let cost = rest.len() + rest.matches('<').count() * std::mem::size_of::<Word>()
                + std::mem::size_of::<Line>();
            if copies > budget / cost {
                return Vec::new();
            }
            budget -= copies * cost;
        }
        for item in &mut result[start..] {
            let mut cursor = rest.trim();
            let mut current = item.time;
            while let Some((prefix, suffix)) = cursor.split_once('<') {
                let Some((mark, tail)) = suffix.split_once('>') else {
                    break;
                };
                let Some(time) = timestamp(mark) else { break };
                let next = time.saturating_add_signed(offset).max(current);
                if !prefix.is_empty() {
                    item.words.push(Word {
                        time: current,
                        end: Some(next),
                        text: prefix.to_owned(),
                        ..Word::default()
                    });
                }
                current = next;
                cursor = tail;
            }
            if item.words.is_empty() && cursor == rest.trim() {
                rest.trim().clone_into(&mut item.text);
            } else {
                if !cursor.is_empty() {
                    item.words.push(Word {
                        time: current,
                        text: cursor.to_owned(),
                        ..Word::default()
                    });
                }
                item.text = item.words.iter().map(|word| word.text.as_str()).collect();
            }
            item.romanized = romanize(&item.text, japanese);
        }
    }
    result.sort_by_key(|line| line.time);
    result
}

fn timestamp(mark: &str) -> Option<u64> {
    let (minutes, seconds) = mark.split_once(':')?;
    let minutes = minutes.parse::<u64>().ok()?;
    let seconds = seconds.parse::<f64>().ok()?;
    (minutes <= 120 && (0.0..60.0).contains(&seconds))
        .then(|| minutes * 60_000 + (seconds * 1000.0).round() as u64)
}

/// Runs `source` through every lyrics parser, for the stress tests.
#[cfg(test)]
pub(crate) fn parse_any(source: &[u8]) -> Vec<Lyrics> {
    let text = String::from_utf8_lossy(source);
    let _ = (key(&text), artist_key(&text), album_key(&text), romanize(&text, true), romanize(&text, false));
    let mut parsed = vec![Lyrics::new(LyricsContent::Timed(timed_lines(&text)), Provider::Lrclib)];
    parsed.extend(ttml::parse(Some(&text), Some(&text)));
    parsed.extend(ttml::parse(Some(&text), None));
    parsed.extend(ttml::parse(None, Some(&text)));
    parsed.extend(spicy::decode(source).ok());
    parsed
}

#[cfg(all(test, windows))]
pub(crate) fn desktop_fixtures() -> [Lyrics; 3] {
    let lrc = "[00:00.00]A line kept in time\n[00:04.00]Another line follows\n[00:12.00]Back to the beginning";
    let ttml = r#"<tt xmlns="http://www.w3.org/ns/ttml" itunes:timing="Word" xmlns:itunes="http://music.apple.com/lyric-ttml-internal">
      <body><div>
        <p begin="0s" end="4s"><span begin="0s" end="1.5s">Morn</span><span begin="1.5s" end="2s">ing </span><span begin="2s" end="4s">light</span></p>
        <p begin="4s" end="9s"><span begin="4s" end="5s">Keep </span><span begin="5s" end="9s">shining</span></p>
        <p begin="12s" end="17s"><span begin="12s" end="14s">Across </span><span begin="14s" end="17s">the sky</span></p>
      </div></body>
    </tt>"#;
    [
        Lyrics::new(LyricsContent::Plain("Обычный текст без синхронизации\nВторая строка".into()), Provider::Lrclib),
        Lyrics::new(LyricsContent::Timed(timed_lines(lrc)), Provider::Lrclib),
        ttml::parse(Some(ttml), None).expect("Apple TTML fixture"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alternate_artist_names_choose_the_same_recording() {
        let track = Track {
            title: "Песня 404".into(),
            artist: "Vremya & Steklo".into(),
            album: "Песня 404 - Single".into(),
            duration: 213_750,
            ..Track::default()
        };
        let candidates: Vec<Response> = serde_json::from_str(r#"[
            {"trackName":"Песня 404","artistName":"Время И Стекло","albumName":"Песня 404","duration":213,"syncedLyrics":"[00:02.30] Test"},
            {"trackName":"Песня 404","artistName":"Время и Стекло","albumName":"Compilation","duration":180,"syncedLyrics":"[00:02.30] Other version"},
            {"trackName":"Песня 404","artistName":"Other Artist","albumName":"Песня 404","duration":214,"syncedLyrics":"[00:02.30] Different artist"}
        ]"#).unwrap();
        let result = best_candidate(candidates, [&track]).unwrap();
        assert_eq!(result.duration, Some(213.0));
    }

    #[test]
    fn qa_lrc_limits_timestamp_expansion() {
        let amplified = format!("{}{}", "[00:01]".repeat(1024), "x".repeat(8192));
        let lines = timed_lines(&amplified);
        assert!(lines.is_empty(), "repeated timestamps expanded to {} lines", lines.len());
        assert!(timed_lines(&"[0:0]".repeat(100_000)).is_empty());
    }

    #[test]
    fn qa_lrc_generated_offsets_and_permutations_preserve_all_copies() {
        for offset in [i64::MIN, -700, 0, 5_000, i64::MAX] {
            let mut input = format!("\u{feff}[offset:{offset}]\r\n");
            let mut expected = Vec::new();
            for i in 0..127 {
                let second = i * 41 % 60;
                let text = format!("שיר 🎧 e\u{301} {i}");
                input.push_str(&format!("[00:{second:02}][00:{second:02}]{text}\r\n"));
                let time = (i128::from(second) * 1000 + i128::from(offset)).max(0) as u64;
                expected.extend([(time, text.clone()), (time, text)]);
            }
            expected.sort_by_key(|(time, _)| *time);
            let lines = timed_lines(&input);
            assert_eq!(lines.into_iter().map(|l| (l.time, l.text)).collect::<Vec<_>>(), expected);
        }
    }

    #[test]
    fn qa_first_line_offset_with_bom() {
        assert_eq!(timed_lines("\u{feff}[offset:-100]\n[00:01]A")[0].time, 900);
    }

    #[test]
    fn enhanced_lrc_keeps_clickable_line_time_and_word_times() {
        let text = "[00:05.00]<00:05.00>One <00:05.60>two";
        let lines = timed_lines(text);
        assert_eq!(lines[0].text, "One two");
        assert_eq!(lines[0].time, 5000);
        assert_eq!(lines[0].words[1].time, 5600);
    }

    #[test]
    fn lrc_uses_every_timestamp_and_signed_offset() {
        let lines = timed_lines(
            "\u{feff}[ar:example]\n[00:02.45][00:04.120]Example\n[00:00.10]\n[offset:-200]",
        );
        assert_eq!(
            lines.iter().map(|line| line.time).collect::<Vec<_>>(),
            vec![0, 2250, 3920]
        );
        assert!(lines[0].text.is_empty());
        assert_eq!(lines[2].text, "Example");
    }

    #[test]
    fn source_mode_prefers_community_or_best_precision() {
        fn apple() -> Lyrics {
            Lyrics::new(
                LyricsContent::Timed(vec![Line {
                    words: vec![Word::default()],
                    ..Line::default()
                }]),
                Provider::AppleMusic,
            )
        }
        fn other(provider: Provider) -> Lyrics {
            Lyrics::new(
                LyricsContent::Timed(vec![Line {
                    translated: Some("Translated".into()),
                    ..Line::default()
                }]),
                provider,
            )
        }
        let preferred = select_source(
            Some(apple()),
            Some(other(Provider::SpicyCommunity)),
            SpicyMode::CommunityFirst,
        )
        .unwrap();
        assert!(preferred.credits.provider == Provider::SpicyCommunity);
        let preferred = select_source(
            Some(apple()),
            Some(other(Provider::SpicyCommunity)),
            SpicyMode::FillGaps,
        )
        .unwrap();
        assert!(preferred.credits.provider == Provider::AppleMusic);
        let preferred = select_source(
            Some(other(Provider::AppleMusic)),
            Some(apple()),
            SpicyMode::FillGaps,
        )
        .unwrap();
        assert_eq!(preferred.precision(), 3);
        let preferred = select_source(
            Some(other(Provider::AppleMusic)),
            None,
            SpicyMode::CommunityFirst,
        )
        .unwrap();
        assert!(preferred.credits.provider == Provider::AppleMusic);
    }
}
