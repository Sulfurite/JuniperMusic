//! Client for the public Spicy Lyrics Developer API.

use super::{
    Contributor, Credits, Line, Lyrics, LyricsContent, Provider, StaticLine, VocalGroup, Word,
    romanization::has_kana, romanize,
};
use crate::{
    i18n::t,
    catalog::{http_client, limited_body},
    credentials::{self, Service},
    model::Track,
};
use reqwest::{
    StatusCode, Url,
    header::{AUTHORIZATION, HeaderMap, HeaderValue, RETRY_AFTER},
};
use serde::Deserialize;
use std::{
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const ENDPOINT: &str = "https://api.spicylyrics.org/v1/lyrics/";
const REFERENCE_TRACK: &str = "713369399";
const MAX_BODY_BYTES: usize = 1024 * 1024;
const DEBOUNCE: Duration = Duration::from_millis(400);
const TIMEOUT: Duration = Duration::from_secs(4);
const SERVICE: Service = Service::SpicyLyrics;

static CLIENT: LazyLock<Option<reqwest::Client>> = LazyLock::new(|| http_client().ok());
static CIRCUIT: Mutex<Circuit> = Mutex::new(Circuit {
    key_generation: 0,
    blocked: None,
});
static REQUEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Error {
    Storage,
    InvalidKey,
    NoKey,
    Rejected,
    Forbidden,
    NativeOrigin,
    NotFound,
    RateLimited,
    Unavailable,
    Network,
    InvalidResponse,
}

impl Error {
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::Storage => t("Не удалось получить доступ к защищённому хранилищу Windows."),
            Self::InvalidKey => t("Введите публикуемый ключ с префиксом sl_pk_."),
            Self::NoKey => t("Ключ Spicy Lyrics не добавлен."),
            Self::Rejected => t("Spicy Lyrics отклонил ключ. Проверьте его или добавьте новый."),
            Self::Forbidden => t("У ключа нет доступа к текстам Spicy Lyrics."),
            Self::NativeOrigin => t("Разрешите запросы без Origin для ключа в панели Spicy Lyrics."),
            Self::NotFound => t("Для этого трека нет текста в Spicy Lyrics."),
            Self::RateLimited => t("Достигнут лимит Spicy Lyrics. Попробуйте позже."),
            Self::Unavailable => t("Spicy Lyrics временно недоступен. Попробуйте позже."),
            Self::Network => t("Не удалось связаться со Spicy Lyrics."),
            Self::InvalidResponse => t("Spicy Lyrics вернул некорректный ответ."),
        }
    }
}

struct Circuit {
    key_generation: u64,
    blocked: Option<(Error, Option<Instant>)>,
}

impl Circuit {
    fn ready(&mut self, now: Instant) -> Result<u64, Error> {
        if let Some((error, until)) = self.blocked {
            if until.is_none_or(|until| now < until) {
                return Err(error);
            }
            self.blocked = None;
        }
        Ok(self.key_generation)
    }

    fn block(&mut self, generation: u64, error: Error, until: Option<Instant>) {
        if generation != self.key_generation {
            return;
        }
        if self
            .blocked
            .is_none_or(|(_, previous)| match (previous, until) {
                (None, _) => false,
                (Some(_), None) => true,
                (Some(previous), Some(until)) => previous <= until,
            })
        {
            self.blocked = Some((error, until));
        }
    }
}

fn valid_key(key: &str) -> bool {
    key.strip_prefix("sl_pk_").is_some_and(|suffix| {
        !suffix.is_empty()
            && key.len() <= 512
            && suffix
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    })
}

pub(crate) fn save_key(key: &str) -> Result<(), Error> {
    let key = key.trim();
    if !valid_key(key) {
        return Err(Error::InvalidKey);
    }
    let mut circuit = CIRCUIT.lock().map_err(|_| Error::Storage)?;
    credentials::save(SERVICE, key).map_err(|_| Error::Storage)?;
    circuit.key_generation = circuit.key_generation.wrapping_add(1);
    // Keep service timeouts when rotating a key. Authentication failures apply to the old key.
    if circuit.blocked.is_some_and(|(_, until)| until.is_none()) {
        circuit.blocked = None;
    }
    Ok(())
}

pub(crate) fn remove_key() -> Result<(), Error> {
    let mut circuit = CIRCUIT.lock().map_err(|_| Error::Storage)?;
    credentials::remove(SERVICE).map_err(|_| Error::Storage)?;
    circuit.key_generation = circuit.key_generation.wrapping_add(1);
    if circuit.blocked.is_some_and(|(_, until)| until.is_none()) {
        circuit.blocked = None;
    }
    Ok(())
}

pub(crate) fn has_key() -> Result<bool, Error> {
    credentials::load(SERVICE)
        .map(|key| key.is_some())
        .map_err(|_| Error::Storage)
}

pub(crate) async fn check_key() -> Result<(), Error> {
    let (key, generation) = key_with_generation()?;
    match fetch(REFERENCE_TRACK, &key, generation).await {
        Ok(_) | Err(Error::NotFound) => Ok(()),
        Err(error) => Err(error),
    }
}

pub(super) async fn for_track(track: &Track) -> Option<Lyrics> {
    if !track.in_catalog() {
        return None;
    }
    let (key, generation) = key_with_generation().ok()?;
    // The engine aborts its current lyrics task on track change or panel close, including this wait.
    tokio::time::sleep(DEBOUNCE).await;
    fetch(&track.id, &key, generation).await.ok()
}

fn key_with_generation() -> Result<(Zeroizing<String>, u64), Error> {
    let mut circuit = CIRCUIT.lock().map_err(|_| Error::Storage)?;
    let key = credentials::load(SERVICE)
        .map_err(|_| Error::Storage)?
        .ok_or(Error::NoKey)?;
    let generation = circuit.ready(Instant::now())?;
    Ok((key, generation))
}

async fn fetch(id: &str, key: &str, generation: u64) -> Result<Lyrics, Error> {
    let _request_slot = REQUEST_LOCK.lock().await;
    let current_generation = CIRCUIT
        .lock()
        .map_err(|_| Error::Storage)?
        .ready(Instant::now())?;
    if generation != current_generation {
        return Err(Error::NoKey);
    }
    let client = CLIENT.as_ref().ok_or(Error::Network)?;
    let url = Url::parse(&format!("{ENDPOINT}{id}")).map_err(|_| Error::InvalidResponse)?;
    let result = request(client, url, key, generation, &CIRCUIT).await;
    let current_generation = CIRCUIT.lock().map_err(|_| Error::Storage)?.key_generation;
    if generation != current_generation {
        Err(Error::NoKey)
    } else {
        result
    }
}

async fn request(
    client: &reqwest::Client,
    url: Url,
    key: &str,
    generation: u64,
    circuit: &Mutex<Circuit>,
) -> Result<Lyrics, Error> {
    let bearer = Zeroizing::new(format!("Bearer {key}"));
    let mut authorization = HeaderValue::from_str(&bearer).map_err(|_| Error::InvalidKey)?;
    authorization.set_sensitive(true);
    let response = client
        .get(url)
        .header(AUTHORIZATION, authorization)
        .header("Accept", "application/json")
        .header("User-Agent", super::USER_AGENT)
        .timeout(TIMEOUT)
        .send()
        .await
        .map_err(|_| Error::Network)?;
    let status = response.status();
    let exhausted = header_seconds(response.headers(), "ratelimit-remaining") == Some(0);
    if let Some((error, delay)) = cooldown(status, response.headers(), exhausted) {
        block(circuit, generation, error, Some(delay));
    }
    let body = limited_body(response, MAX_BODY_BYTES).await;
    if !status.is_success() {
        let error = error_response(status, body.as_deref().unwrap_or_default());
        if matches!(
            error,
            Error::Rejected | Error::Forbidden | Error::NativeOrigin
        ) {
            block(circuit, generation, error, None);
        }
        return Err(error);
    }
    let parsed = body.map_err(|_| Error::InvalidResponse)?;
    decode(&parsed)
}

fn block(circuit: &Mutex<Circuit>, generation: u64, error: Error, delay: Option<Duration>) {
    if let Ok(mut circuit) = circuit.lock() {
        let until = delay.and_then(|delay| Instant::now().checked_add(delay));
        circuit.block(generation, error, until);
    }
}

fn header_seconds(headers: &HeaderMap, name: &str) -> Option<u64> {
    headers.get(name)?.to_str().ok()?.trim().parse().ok()
}

fn retry_after(headers: &HeaderMap) -> Option<Duration> {
    let raw = headers.get(RETRY_AFTER)?.to_str().ok()?.trim();
    if let Ok(seconds) = raw.parse() {
        return Some(Duration::from_secs(seconds));
    }
    let (_, date) = raw.split_once(", ")?;
    let format = time::format_description::parse_borrowed::<2>(
        "[day] [month repr:short] [year] [hour]:[minute]:[second] GMT",
    )
    .ok()?;
    let date = time::PrimitiveDateTime::parse(date, &format)
        .ok()?
        .assume_utc();
    Some(Duration::from_secs(
        (date - time::OffsetDateTime::now_utc())
            .whole_seconds()
            .max(0) as u64,
    ))
}

fn cooldown(status: StatusCode, headers: &HeaderMap, exhausted: bool) -> Option<(Error, Duration)> {
    let reset = header_seconds(headers, "ratelimit-reset").map(Duration::from_secs);
    let retry = retry_after(headers);
    let (error, delay) = match status {
        StatusCode::TOO_MANY_REQUESTS => (
            Error::RateLimited,
            retry.max(reset).unwrap_or(Duration::from_secs(60)),
        ),
        StatusCode::SERVICE_UNAVAILABLE => {
            (Error::Unavailable, retry.unwrap_or(Duration::from_secs(30)))
        }
        status if status.is_server_error() => (
            Error::Unavailable,
            retry.unwrap_or(Duration::from_secs(120)),
        ),
        _ if exhausted => (Error::RateLimited, reset.unwrap_or(Duration::from_secs(60))),
        _ => return None,
    };
    Some((error, delay.max(Duration::from_secs(1))))
}

fn error_response(status: StatusCode, body: &[u8]) -> Error {
    #[derive(Deserialize)]
    struct ErrorBody {
        error: String,
    }
    match status {
        StatusCode::UNAUTHORIZED => Error::Rejected,
        StatusCode::FORBIDDEN => {
            let code = serde_json::from_slice::<Envelope<ErrorBody>>(body).ok();
            if code.is_some_and(|code| {
                matches!(
                    code.body.error.as_str(),
                    "origin_not_allowed" | "origins_not_configured"
                )
            }) {
                Error::NativeOrigin
            } else {
                Error::Forbidden
            }
        }
        StatusCode::NOT_FOUND => Error::NotFound,
        StatusCode::TOO_MANY_REQUESTS => Error::RateLimited,
        status if status.is_server_error() => Error::Unavailable,
        _ => Error::InvalidResponse,
    }
}

#[derive(Deserialize)]
struct Envelope<T> {
    #[serde(rename = "Body")]
    body: T,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Body {
    #[serde(rename = "source", default)]
    source: Source,
    #[serde(default)]
    song_writers: Vec<String>,
    upload_attribution: Option<Attribution>,
    #[serde(flatten)]
    data: Payload,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "snake_case")]
enum Source {
    AppleMusic,
    Spotify,
    SpicyLyrics,
    #[default]
    #[serde(other)]
    Unknown,
}

#[derive(Deserialize)]
#[serde(tag = "Type")]
enum Payload {
    Syllable {
        #[serde(rename = "Content")]
        content: Vec<SyllableLine>,
    },
    Line {
        #[serde(rename = "Content")]
        content: Vec<SyncedLine>,
    },
    Static {
        #[serde(rename = "Lines")]
        lines: Vec<Text>,
    },
}

impl Payload {
    fn japanese(&self) -> bool {
        match self {
            Self::Syllable { content } => content
                .iter()
                .any(|row| row.lead.syllables.iter().any(|word| has_kana(&word.text))),
            Self::Line { content } => content.iter().any(|row| has_kana(&row.text.text)),
            Self::Static { lines } => lines.iter().any(|line| has_kana(&line.text)),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Attribution {
    uploader: User,
    maker: Option<User>,
}

#[derive(Deserialize)]
struct User {
    username: String,
    url: String,
}

impl User {
    fn into_contributor(self) -> Result<Contributor, Error> {
        let url = Url::parse(&self.url).map_err(|_| Error::InvalidResponse)?;
        let valid_path = url
            .path()
            .strip_prefix("/uid/")
            .is_some_and(|id| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()));
        if self.username.trim().is_empty()
            || url.scheme() != "https"
            || url.host_str() != Some("spicylyrics.org")
            || !url.username().is_empty()
            || url.password().is_some()
            || url.port().is_some()
            || !valid_path
        {
            return Err(Error::InvalidResponse);
        }
        Ok(Contributor {
            name: self.username,
            url: self.url,
        })
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "PascalCase")]
struct Text {
    #[serde(default)]
    text: String,
    transliterated_text: Option<String>,
    translated_text: Option<String>,
}

impl Text {
    fn line(self, japanese: bool) -> StaticLine {
        let romanized =
            nonempty(self.transliterated_text).or_else(|| romanize(&self.text, japanese));
        StaticLine {
            text: self.text,
            romanized,
            translated: nonempty(self.translated_text),
        }
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "PascalCase")]
struct Timing {
    start_time: Option<f64>,
    end_time: Option<f64>,
}

impl Timing {
    fn millis(self) -> (Option<u64>, Option<u64>) {
        let start = self.start_time.and_then(milliseconds);
        let end = self
            .end_time
            .and_then(milliseconds)
            .filter(|end| start.is_none_or(|start| *end >= start));
        (start, end)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct SyncedLine {
    #[serde(default)]
    opposite_aligned: bool,
    #[serde(flatten)]
    text: Text,
    #[serde(flatten)]
    timing: Timing,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct SyllableLine {
    #[serde(default)]
    opposite_aligned: bool,
    lead: Group,
    #[serde(default)]
    background: Vec<Group>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Group {
    #[serde(default)]
    syllables: Vec<Syllable>,
    #[serde(flatten)]
    text: Text,
    #[serde(flatten)]
    timing: Timing,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Syllable {
    text: String,
    #[serde(default)]
    is_part_of_word: bool,
    transliterated_text: Option<String>,
    #[serde(default)]
    transliterated_is_part_of_word: bool,
    #[serde(flatten)]
    timing: Timing,
}

impl Group {
    fn into_vocal(self, japanese: bool) -> VocalGroup {
        let (time, end) = self.timing.millis();
        let syllables: Vec<_> = self
            .syllables
            .into_iter()
            .filter(|item| !item.text.trim().is_empty())
            .collect();
        let mut text = if syllables.is_empty() { self.text.text } else { String::new() };
        let mut romanized = String::new();
        let full_romanization = !syllables.is_empty()
            && syllables.iter().all(|item| {
                item.transliterated_text
                    .as_ref()
                    .is_some_and(|s| !s.trim().is_empty())
            });
        let all_timed = !syllables.is_empty()
            && syllables
                .iter()
                .all(|item| item.timing.start_time.and_then(milliseconds).is_some());
        let mut words = Vec::new();
        let mut add_space = false;
        let mut add_roman_space = false;
        for syllable in syllables {
            let mut word_text = syllable.text;
            if add_space {
                text.push(' ');
            }
            text.push_str(&word_text);
            add_space = !syllable.is_part_of_word;
            let mut word_romanized = nonempty(syllable.transliterated_text);
            if let Some(roman) = word_romanized.as_deref() {
                if add_roman_space {
                    romanized.push(' ');
                }
                romanized.push_str(roman);
            }
            add_roman_space = !syllable.transliterated_is_part_of_word;
            let (word_time, word_end) = syllable.timing.millis();
            if !syllable.is_part_of_word {
                word_text.push(' ');
            }
            if let Some(roman) = &mut word_romanized
                && !syllable.transliterated_is_part_of_word
            {
                roman.push(' ');
            }
            if let Some(word_time) = word_time {
                words.push(Word {
                    time: word_time,
                    end: word_end,
                    text: word_text,
                    romanized: word_romanized,
                    part_of_word: syllable.is_part_of_word,
                    romanized_part_of_word: syllable.transliterated_is_part_of_word,
                });
            }
        }
        let time = time.or_else(|| words.iter().map(|word| word.time).min());
        let end = end.or_else(|| words.iter().filter_map(|word| word.end).max());
        if !all_timed {
            words.clear();
        }
        let romanized = nonempty(self.text.transliterated_text)
            .or_else(|| (full_romanization && !romanized.is_empty()).then_some(romanized))
            .or_else(|| romanize(&text, japanese));
        let translated = nonempty(self.text.translated_text);
        VocalGroup {
            time,
            end,
            words,
            text,
            romanized,
            translated,
        }
    }
}

fn nonempty(value: Option<String>) -> Option<String> {
    value.filter(|text| !text.trim().is_empty())
}

fn milliseconds(seconds: f64) -> Option<u64> {
    (0.0..=86_400.0)
        .contains(&seconds)
        .then(|| (seconds * 1000.0).round() as u64)
}

fn synced_content(rows: impl IntoIterator<Item = (StaticLine, Option<Line>)>) -> LyricsContent {
    let mut plain = Vec::new();
    let mut timed = Vec::new();
    let mut incomplete = false;
    for (text, line) in rows {
        if let Some(line) = line {
            timed.push(line);
        } else if !text.text.trim().is_empty() {
            incomplete = true;
        }
        plain.push(text);
    }
    if incomplete || timed.is_empty() {
        LyricsContent::Static(plain)
    } else {
        timed.sort_by_key(|line| line.time);
        LyricsContent::Timed(timed)
    }
}

pub(super) fn decode(bytes: &[u8]) -> Result<Lyrics, Error> {
    let body = serde_json::from_slice::<Envelope<Body>>(bytes)
        .map_err(|_| Error::InvalidResponse)?
        .body;
    let provider = match body.source {
        Source::AppleMusic => Provider::AppleMusic,
        Source::Spotify => Provider::Spotify,
        Source::SpicyLyrics => Provider::SpicyCommunity,
        Source::Unknown => Provider::Unknown,
    };
    let (uploader, maker) = if provider == Provider::SpicyCommunity {
        let attribution = body.upload_attribution.ok_or(Error::InvalidResponse)?;
        (
            Some(attribution.uploader.into_contributor()?),
            attribution.maker.map(User::into_contributor).transpose()?,
        )
    } else {
        (None, None)
    };
    let japanese = body.data.japanese();
    let content = match body.data {
        Payload::Line { content } => synced_content(content.into_iter().map(|row| {
            let (time, end) = row.timing.millis();
            let text = row.text.line(japanese);
            let line = time.map(|time| Line {
                time,
                end,
                text: text.text.clone(),
                opposite_aligned: row.opposite_aligned,
                romanized: text.romanized.clone(),
                translated: text.translated.clone(),
                ..Line::default()
            });
            (text, line)
        })),
        Payload::Syllable { content } => synced_content(content.into_iter().map(|row| {
            let group = row.lead.into_vocal(japanese);
            let line = group.time.map(|time| Line {
                time,
                end: group.end,
                text: group.text.clone(),
                words: group.words,
                background: row
                    .background
                    .into_iter()
                    .map(|group| group.into_vocal(japanese))
                    .collect(),
                romanized: group.romanized.clone(),
                translated: group.translated.clone(),
                opposite_aligned: row.opposite_aligned,
            });
            (
                StaticLine {
                    text: group.text,
                    romanized: group.romanized,
                    translated: group.translated,
                },
                line,
            )
        })),
        Payload::Static { lines } => {
            LyricsContent::Static(lines.into_iter().map(|line| line.line(japanese)).collect())
        }
    };
    let has_text = match &content {
        LyricsContent::Timed(lines) => lines.iter().any(|line| !line.text.trim().is_empty()),
        LyricsContent::Static(lines) => lines.iter().any(|line| !line.text.trim().is_empty()),
        _ => false,
    };
    if !has_text {
        return Err(Error::NotFound);
    }
    Ok(Lyrics {
        content,
        credits: Credits {
            provider,
            songwriters: body.song_writers,
            uploader,
            maker,
            via_spicy: true,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_line_times_retain_all_text_but_ignore_blank_separators() {
        let lyrics = decode(br#"{"Body":{"Type":"Line","source":"apple_music",
            "Content":[{"Text":"a","StartTime":1},{"Text":"b"}]}}"#).unwrap();
        let LyricsContent::Static(lines) = lyrics.content else { panic!("incomplete timing") };
        assert_eq!(lines[1].text, "b");
        let lyrics = decode(br#"{"Body":{"Type":"Line","source":"apple_music",
            "Content":[{"Text":"a","StartTime":1},{"Text":" "}]}}"#).unwrap();
        assert!(matches!(lyrics.content, LyricsContent::Timed(_)));
    }

    #[test]
    fn partial_syllable_data_keeps_lead_text() {
        let lyrics = decode(br#"{"Body":{"Type":"Syllable","source":"apple_music",
            "Content":[{"Lead":{"Text":"chorus","StartTime":1}}]}}"#).unwrap();
        let LyricsContent::Timed(lines) = lyrics.content else { panic!("timed lead") };
        assert_eq!(lines[0].text, "chorus");
    }

    #[test]
    fn community_syllables_keep_localizations_duet_and_multiple_vocals() {
        let lyrics = decode(br#"{"Body":{"Type":"Syllable","source":"spicy_lyrics","SongWriters":["Writer"],
            "UploadAttribution":{"Uploader":{"username":"upload","url":"https://spicylyrics.org/uid/12"},
                "Maker":{"username":"maker","url":"https://spicylyrics.org/uid/34"}},
            "Content":[{"Type":"Vocal","OppositeAligned":true,"Lead":{"TranslatedText":"Hello there",
                "Syllables":[{"Text":"Hel","StartTime":1.2345,"EndTime":1.4,"IsPartOfWord":true,
                        "TransliteratedText":"Hel","TransliteratedIsPartOfWord":true},
                    {"Text":"lo","StartTime":1.4,"EndTime":1.7,"TransliteratedText":"lo"},
                    {"Text":"world","StartTime":1.7,"EndTime":2.0,"TransliteratedText":"world"}]},
                "Background":[{"Syllables":[{"Text":"Oh","StartTime":1.5,"EndTime":1.9}]},
                    {"Syllables":[{"Text":"Ah","StartTime":1.7,"EndTime":2.1}]}]}]}}"#).unwrap();
        assert!(lyrics.credits.provider == Provider::SpicyCommunity);
        assert!(lyrics.credits.via_spicy);
        assert_eq!(lyrics.credits.songwriters, ["Writer"]);
        assert_eq!(lyrics.credits.uploader.unwrap().name, "upload");
        assert_eq!(
            lyrics.credits.maker.unwrap().url,
            "https://spicylyrics.org/uid/34"
        );
        let LyricsContent::Timed(lines) = lyrics.content else {
            panic!("expected syllable sync")
        };
        assert_eq!(lines[0].text, "Hello world");
        assert_eq!(lines[0].time, 1235);
        assert_eq!(lines[0].end, Some(2000));
        assert_eq!(lines[0].words[0].end, Some(1400));
        assert_eq!(lines[0].words[0].romanized.as_deref(), Some("Hel"));
        assert!(lines[0].words[0].part_of_word);
        assert!(lines[0].opposite_aligned);
        assert_eq!(lines[0].translated.as_deref(), Some("Hello there"));
        assert_eq!(lines[0].romanized.as_deref(), Some("Hello world"));
        assert_eq!(lines[0].background.len(), 2);
        assert_eq!(lines[0].background[1].time, Some(1700));
    }

    #[test]
    fn missing_timing_remains_static_and_unknown_source_is_retained() {
        let lyrics = decode(
            br#"{"Body":{"source":"some_new_source","Type":"Line","Content":[
            {"Text":"First","StartTime":-0.1,"TranslatedText":"One"},
            {"Text":"Second","TransliteratedText":"Two"}]}}"#,
        )
        .unwrap();
        assert!(lyrics.credits.provider == Provider::Unknown);
        let LyricsContent::Static(lines) = lyrics.content else {
            panic!("timestamps must not be invented")
        };
        assert_eq!(lines[0].translated.as_deref(), Some("One"));
        assert_eq!(lines[1].romanized.as_deref(), Some("Two"));
    }

    #[test]
    fn community_lyrics_require_safe_attribution() {
        let unattributed =
            br#"{"Body":{"Type":"Static","source":"spicy_lyrics","Lines":[{"Text":"Word"}]}}"#;
        assert_eq!(decode(unattributed).err(), Some(Error::InvalidResponse));
        let bad_link = br#"{"Body":{"Type":"Static","source":"spicy_lyrics","Lines":[{"Text":"Word"}],
            "UploadAttribution":{"Uploader":{"username":"name","url":"https://spicylyrics.org@other.com/uid/1"}}}}"#;
        assert_eq!(decode(bad_link).err(), Some(Error::InvalidResponse));
        assert!(valid_key("sl_pk_local-fixture_2"));
        assert!(!valid_key("sl_pk_bad\r\n"));
        assert!(!valid_key("sl_sk_server-only"));
    }

    #[test]
    fn stale_requests_cannot_open_a_new_credentials_circuit() {
        let now = Instant::now();
        let mut circuit = Circuit {
            key_generation: 2,
            blocked: None,
        };
        circuit.block(1, Error::Rejected, None);
        assert_eq!(circuit.ready(now), Ok(2));
        circuit.block(2, Error::RateLimited, Some(now + Duration::from_secs(2)));
        assert_eq!(circuit.ready(now), Err(Error::RateLimited));
        assert_eq!(circuit.ready(now + Duration::from_secs(2)), Ok(2));
    }

    #[tokio::test]
    async fn applies_rate_headers_and_status_errors_from_http() {
        use tokio::{
            io::{AsyncReadExt, AsyncWriteExt},
            net::TcpListener,
        };

        for (status, headers, body, expected, blocked) in [
            (
                "401 Unauthorized",
                "",
                "{}",
                Error::Rejected,
                Some(Error::Rejected),
            ),
            (
                "403 Forbidden",
                "",
                r#"{"Body":{"error":"origin_not_allowed"}}"#,
                Error::NativeOrigin,
                Some(Error::NativeOrigin),
            ),
            ("404 Not Found", "", "{}", Error::NotFound, None),
            (
                "429 Too Many Requests",
                "Retry-After: 30\r\nRateLimit-Reset: 60\r\n",
                "{}",
                Error::RateLimited,
                Some(Error::RateLimited),
            ),
            (
                "503 Service Unavailable",
                "Retry-After: 2\r\n",
                "{}",
                Error::Unavailable,
                Some(Error::Unavailable),
            ),
        ] {
            let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = Url::parse(&format!(
                "http://{}/v1/lyrics/1",
                server.local_addr().unwrap()
            ))
            .unwrap();
            let reply = tokio::spawn(async move {
                let (mut socket, _) = server.accept().await.unwrap();
                let mut request = Vec::new();
                let mut buffer = [0; 1024];
                while !request.ends_with(b"\r\n\r\n") {
                    let len = socket.read(&mut buffer).await.unwrap();
                    assert!(len > 0);
                    request.extend_from_slice(&buffer[..len]);
                }
                assert!(
                    String::from_utf8_lossy(&request)
                        .contains("authorization: Bearer sl_pk_local-fixture")
                );
                socket.write_all(format!("HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
            });
            let client = reqwest::Client::builder().no_proxy().build().unwrap();
            let circuit = Mutex::new(Circuit {
                key_generation: 1,
                blocked: None,
            });
            assert_eq!(
                request(&client, url, "sl_pk_local-fixture", 1, &circuit)
                    .await
                    .err(),
                Some(expected)
            );
            reply.await.unwrap();
            let mut state = circuit.lock().unwrap();
            let now = Instant::now();
            assert_eq!(state.ready(now).err(), blocked);
            if expected == Error::RateLimited {
                assert_eq!(
                    state.ready(now + Duration::from_secs(45)),
                    Err(Error::RateLimited)
                );
                assert_eq!(state.ready(now + Duration::from_secs(61)), Ok(1));
            }
        }
    }
}
