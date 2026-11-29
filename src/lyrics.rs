use crate::{
    catalog::{http_client, limited_body},
    model::Track,
};
use serde::Deserialize;

pub enum Lyrics {
    Timed(Vec<Line>),
    Plain(String),
    Instrumental,
}

pub struct Line {
    pub time: u64,
    pub text: String,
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
            Self::Missing => "Для этой версии трека текст пока не найден.",
            Self::Network => "Не удалось связаться с сервисом текстов.",
            Self::Invalid => "Сервис текстов вернул неожиданный ответ.",
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Response {
    track_name: Option<String>,
    artist_name: Option<String>,
    duration: Option<f64>,
    #[serde(default)]
    instrumental: bool,
    plain_lyrics: Option<String>,
    synced_lyrics: Option<String>,
}

pub async fn fetch(track: &Track) -> Result<Lyrics, LyricsError> {
    if track.title.is_empty() || track.artist.is_empty() {
        return Err(LyricsError::Missing);
    }
    let client = http_client().map_err(|_| LyricsError::Network)?;
    let name = [("track_name", &track.title), ("artist_name", &track.artist)];
    let mut request = client
        .get("https://lrclib.net/api/get-cached")
        .header(
            "User-Agent",
            concat!("Juniper Music/", env!("CARGO_PKG_VERSION")),
        )
        .query(&name);
    if !track.album.is_empty() {
        request = request.query(&[("album_name", &track.album)]);
    }
    if (1000..=3_600_000).contains(&track.duration) {
        request = request.query(&[("duration", track.duration as f64 / 1000.0)]);
    }
    let response = request.send().await.map_err(|_| LyricsError::Network)?;
    let text: Response = if response.status() == reqwest::StatusCode::NOT_FOUND {
        let response = client
            .get("https://lrclib.net/api/search")
            .query(&name)
            .header(
                "User-Agent",
                concat!("Juniper Music/", env!("CARGO_PKG_VERSION")),
            )
            .send()
            .await
            .map_err(|_| LyricsError::Network)?;
        let results: Vec<Response> = decode(response).await?;
        results
            .into_iter()
            .filter(|candidate| candidate.matches(track))
            .max_by_key(|item| item.synced_lyrics.is_some())
            .ok_or(LyricsError::Missing)?
    } else {
        decode(response).await?
    };
    if text.instrumental {
        return Ok(Lyrics::Instrumental);
    }
    let lines = text
        .synced_lyrics
        .as_deref()
        .map_or_else(Vec::new, timed_lines);
    if !lines.is_empty() {
        return Ok(Lyrics::Timed(lines));
    }
    let plain = text
        .plain_lyrics
        .filter(|plain| !plain.trim().is_empty())
        .ok_or(LyricsError::Missing)?;
    Ok(Lyrics::Plain(plain))
}

impl Response {
    fn matches(&self, track: &Track) -> bool {
        let same = |a: Option<&str>, b: &str| {
            a.is_some_and(|a| a.trim().to_lowercase() == b.trim().to_lowercase())
        };
        let duration_matches = self
            .duration
            .is_some_and(|duration| (duration - track.duration as f64 / 1000.).abs() <= 3.0);
        same(self.track_name.as_deref(), &track.title)
            && same(self.artist_name.as_deref(), &track.artist)
            && (track.duration == 0 || duration_matches)
    }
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
            result.push(Line {
                time: time.saturating_add_signed(offset),
                text: String::new(),
            });
            rest = remainder;
        }
        for item in &mut result[start..] {
            rest.trim().clone_into(&mut item.text);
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
