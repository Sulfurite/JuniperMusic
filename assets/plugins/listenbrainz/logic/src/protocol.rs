//! ListenBrainz API v1 protocol helpers: token validation, `playing_now`, `single`, and `import`.

use crate::json::{self, Value};

pub const API_BASE: &str = "https://api.listenbrainz.org/1";
pub const PROFILE_BASE: &str = "https://listenbrainz.org/user/";
/// Maximum listens submitted in a single `import` batch.
pub const BATCH: usize = 50;

const GUESTS: &[&str] = &[
    " feat. ",
    " feat ",
    " ft. ",
    " featuring ",
    " (feat. ",
    " (ft. ",
    " (featuring ",
];

pub fn first_artist(credit: &str) -> &str {
    let lower = credit.to_ascii_lowercase();
    let end = GUESTS
        .iter()
        .filter_map(|mark| lower.find(mark))
        .min()
        .unwrap_or(credit.len());
    credit[..end].trim()
}

pub fn album_name(album: &str) -> &str {
    [" - EP", " - Single"]
        .iter()
        .find_map(|suffix| album.strip_suffix(suffix))
        .unwrap_or(album)
        .trim_end()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Normalize {
    pub first_artist: bool,
    pub strip_album_suffix: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub artist: String,
    pub title: String,
    pub album: String,
    /// Duration in milliseconds.
    pub duration: u64,
}

impl Track {
    pub fn from_event(track: &Value, normalize: Normalize) -> Option<Self> {
        let title = track.get("title").as_str()?.trim();
        let raw_artist = track.get("artist").as_str().map(str::trim).unwrap_or_default();
        let artist = if normalize.first_artist {
            match track.get("main_artist").as_str().map(str::trim) {
                Some(name) if !name.is_empty() => name,
                _ => first_artist(raw_artist),
            }
        } else {
            raw_artist
        };
        if title.is_empty() || artist.is_empty() {
            return None;
        }
        let raw_album = track.get("album").as_str().unwrap_or_default().trim();
        let album = if normalize.strip_album_suffix {
            album_name(raw_album)
        } else {
            raw_album
        };
        Some(Self {
            artist: artist.to_owned(),
            title: title.to_owned(),
            album: album.to_owned(),
            duration: track.get("duration").as_f64().unwrap_or(0.0).max(0.0) as u64,
        })
    }

    pub fn text(&self) -> String {
        format!("{} — {}", self.artist, self.title)
    }

    /// ListenBrainz rule: track longer than 30s and played >= min(half duration, 4 minutes).
    pub fn needed(&self) -> Option<u64> {
        (self.duration > 30_000).then(|| (self.duration / 2).min(240_000))
    }

    fn track_metadata(&self) -> Value {
        let mut fields = vec![
            ("artist_name", json::string(&self.artist)),
            ("track_name", json::string(&self.title)),
        ];
        if !self.album.is_empty() {
            fields.push(("release_name", json::string(&self.album)));
        }
        let mut info = vec![
            ("media_player", json::string("Juniper Music")),
            ("submission_client", json::string("Juniper Music")),
        ];
        if self.duration > 0 {
            info.push(("duration_ms", Value::Number(self.duration as f64)));
        }
        fields.push(("additional_info", json::object(info)));
        json::object(fields)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Listen {
    pub track: Track,
    /// Unix timestamp in seconds when playback started.
    pub listened_at: i64,
}

impl Listen {
    pub fn to_storage(&self) -> Value {
        json::object(vec![
            ("artist", json::string(&self.track.artist)),
            ("track", json::string(&self.track.title)),
            ("album", json::string(&self.track.album)),
            ("duration", Value::Number(self.track.duration as f64)),
            ("listened_at", Value::Number(self.listened_at as f64)),
        ])
    }

    pub fn from_storage(value: &Value) -> Option<Self> {
        Some(Self {
            track: Track {
                artist: value.get("artist").as_str()?.to_owned(),
                title: value.get("track").as_str()?.to_owned(),
                album: value.get("album").as_str().unwrap_or_default().to_owned(),
                duration: value.get("duration").as_f64().unwrap_or(0.0) as u64,
            },
            listened_at: value.get("listened_at").as_f64()? as i64,
        })
    }

    fn to_payload(&self) -> Value {
        json::object(vec![
            ("listened_at", Value::Number(self.listened_at as f64)),
            ("track_metadata", self.track.track_metadata()),
        ])
    }
}

pub fn validate_token_request(token: &str) -> String {
    json::object(vec![
        ("method", json::string("GET")),
        ("url", json::string(&format!("{API_BASE}/validate-token"))),
        (
            "headers",
            json::object(vec![("Authorization", json::string(&format!("Token {token}")))]),
        ),
    ])
    .to_json()
}

pub fn playing_now_request(token: &str, track: &Track) -> String {
    let body = json::object(vec![
        ("listen_type", json::string("playing_now")),
        (
            "payload",
            Value::Array(vec![json::object(vec![(
                "track_metadata",
                track.track_metadata(),
            )])]),
        ),
    ])
    .to_json();
    submit_request(token, &body)
}

pub fn submit_listens_request(token: &str, batch: &[Listen]) -> String {
    let listen_type = if batch.len() == 1 { "single" } else { "import" };
    let payload = batch
        .iter()
        .take(BATCH)
        .map(Listen::to_payload)
        .collect::<Vec<_>>();
    let body = json::object(vec![
        ("listen_type", json::string(listen_type)),
        ("payload", Value::Array(payload)),
    ])
    .to_json();
    submit_request(token, &body)
}

fn submit_request(token: &str, body: &str) -> String {
    json::object(vec![
        ("method", json::string("POST")),
        ("url", json::string(&format!("{API_BASE}/submit-listens"))),
        (
            "headers",
            json::object(vec![
                ("Authorization", json::string(&format!("Token {token}"))),
                ("Content-Type", json::string("application/json; charset=utf-8")),
            ]),
        ),
        ("body", json::string(body)),
    ])
    .to_json()
}

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Ok(Value),
    /// Unauthorized / invalid user token (HTTP 401).
    InvalidToken(String),
    /// Non-retryable client error (e.g. HTTP 400).
    Rejected(u16, String),
    /// Network, timeout, 429 rate-limit, or 5xx server failure.
    Retryable(String),
}

impl Outcome {
    pub fn read(response: Option<&str>) -> Self {
        let Some(response) = response.and_then(json::parse) else {
            return Self::Retryable("запрос отклонён (подробности в журнале расширения)".into());
        };
        if let Some(error) = response.get("error").as_str() {
            return Self::Retryable(error.to_owned());
        }
        let status = response.get("status").as_f64().unwrap_or(0.0) as u16;
        let body_str = response.get("body").as_str().unwrap_or_default();
        let body = json::parse(body_str);
        let msg = body
            .as_ref()
            .and_then(|v| v.get("error").as_str().or_else(|| v.get("message").as_str()))
            .unwrap_or_default()
            .to_owned();
        match status {
            200..=299 => Self::Ok(body.unwrap_or(Value::Null)),
            401 => Self::InvalidToken(if msg.is_empty() {
                "Неверный токен ListenBrainz".into()
            } else {
                msg
            }),
            429 | 500..=599 => Self::Retryable(if msg.is_empty() {
                format!("ListenBrainz ответил {status}")
            } else {
                msg
            }),
            _ => Self::Rejected(
                status,
                if msg.is_empty() {
                    format!("ListenBrainz ответил {status}")
                } else {
                    msg
                },
            ),
        }
    }

    pub fn retry_later(&self) -> bool {
        matches!(self, Self::Retryable(_))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_valid_playing_now_single_and_import_payloads() {
        let track = Track {
            artist: "Boards of Canada".into(),
            title: "Roygbiv".into(),
            album: "Music Has the Right to Children".into(),
            duration: 151_000,
        };
        let np = json::parse(&playing_now_request("TOK", &track)).unwrap();
        assert_eq!(np.get("method").as_str(), Some("POST"));
        assert_eq!(
            np.get("url").as_str(),
            Some("https://api.listenbrainz.org/1/submit-listens")
        );
        assert_eq!(
            np.get("headers").get("Authorization").as_str(),
            Some("Token TOK")
        );
        let np_body = json::parse(np.get("body").as_str().unwrap()).unwrap();
        assert_eq!(np_body.get("listen_type").as_str(), Some("playing_now"));
        assert_eq!(
            np_body.get("payload").as_array()[0]
                .get("track_metadata")
                .get("track_name")
                .as_str(),
            Some("Roygbiv")
        );

        let one = Listen {
            track: track.clone(),
            listened_at: 1_700_000_000,
        };
        let single = json::parse(&submit_listens_request("TOK", &[one.clone()])).unwrap();
        let single_body = json::parse(single.get("body").as_str().unwrap()).unwrap();
        assert_eq!(single_body.get("listen_type").as_str(), Some("single"));

        let multi = json::parse(&submit_listens_request("TOK", &[one.clone(), one])).unwrap();
        let multi_body = json::parse(multi.get("body").as_str().unwrap()).unwrap();
        assert_eq!(multi_body.get("listen_type").as_str(), Some("import"));
        assert_eq!(multi_body.get("payload").as_array().len(), 2);
    }

    #[test]
    fn normalizes_main_artist_and_album_suffix() {
        let ev = json::parse(
            r#"{"title":"T","artist":"A, B & C","main_artist":"A","album":"X - Single","duration":200000}"#,
        )
        .unwrap();
        let clean = Track::from_event(
            &ev,
            Normalize {
                first_artist: true,
                strip_album_suffix: true,
            },
        )
        .unwrap();
        assert_eq!(clean.artist, "A");
        assert_eq!(clean.album, "X");
        assert_eq!(clean.needed(), Some(100_000));
    }
}
