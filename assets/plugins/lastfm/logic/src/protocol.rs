//! Last.fm's API 2.0 as the scrobbler uses it (https://www.last.fm/api): signed calls, the
//! requests of each method, the answers and the scrobbling rule.

use crate::{json, md5};

pub const API: &str = "https://ws.audioscrobbler.com/2.0/";
pub const AUTH_PAGE: &str = "https://www.last.fm/api/auth/";
/// Scrobbles Last.fm takes in one `track.scrobble`.
pub const BATCH: usize = 50;

pub type Params = Vec<(String, String)>;

/// `api_sig`: the parameters sorted by name, each name followed by its value, then the shared
/// secret, hashed with MD5. `format` and `callback` are not signed.
pub fn signature(params: &[(String, String)], secret: &str) -> String {
    let mut sorted = params.iter().filter(|(name, _)| name != "format" && name != "callback").collect::<Vec<_>>();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    let mut text = String::new();
    for (name, value) in sorted {
        text.push_str(name);
        text.push_str(value);
    }
    text.push_str(secret);
    md5::hex(text.as_bytes())
}

/// Percent-encodes everything but the unreserved characters of RFC 3986.
pub fn encode(text: &str) -> String {
    const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push(DIGITS[usize::from(byte >> 4)] as char);
            out.push(DIGITS[usize::from(byte & 15)] as char);
        }
    }
    out
}

/// `name=value&...`, for a query string or an `application/x-www-form-urlencoded` body.
pub fn form(params: &[(String, String)]) -> String {
    params.iter().map(|(name, value)| format!("{}={}", encode(name), encode(value))).collect::<Vec<_>>().join("&")
}

fn pair(name: &str, value: &str) -> (String, String) {
    (name.to_owned(), value.to_owned())
}

/// A method call: its parameters with `method`, `api_key`, the session key when there is one,
/// the signature, and `format=json`.
pub fn signed(method: &str, mut params: Params, api_key: &str, secret: &str, session: Option<&str>) -> Params {
    params.push(pair("method", method));
    params.push(pair("api_key", api_key));
    if let Some(session) = session {
        params.push(pair("sk", session));
    }
    let signature = signature(&params, secret);
    params.push(pair("api_sig", &signature));
    params.push(pair("format", "json"));
    params
}

/// The JSON of the host's `http` call for a read (GET with a query string).
pub fn get_request(params: &[(String, String)]) -> String {
    json::object(vec![("method", json::string("GET")), ("url", json::string(&format!("{API}?{}", form(params))))]).to_json()
}

/// The JSON of the host's `http` call for a write (POST with a form body).
pub fn post_request(params: &[(String, String)]) -> String {
    json::object(vec![
        ("method", json::string("POST")),
        ("url", json::string(API)),
        ("headers", json::object(vec![("Content-Type", json::string("application/x-www-form-urlencoded; charset=utf-8"))])),
        ("body", json::string(&form(params))),
    ])
    .to_json()
}

/// The page where the user lets the app use their account.
pub fn auth_url(api_key: &str, token: &str) -> String {
    format!("{AUTH_PAGE}?api_key={}&token={}", encode(api_key), encode(token))
}

/// Artist names containing a separator that represent a single act and must not be split.
const WHOLE_NAMES: &[&str] = &[
    "Tyler, The Creator",
    "Earth, Wind & Fire",
    "Crosby, Stills, Nash & Young",
    "Crosby, Stills & Nash",
    "Emerson, Lake & Palmer",
    "Blood, Sweat & Tears",
    "Peter, Paul and Mary",
    "Simon & Garfunkel",
    "Hall & Oates",
    "Daryl Hall & John Oates",
    "Mumford & Sons",
    "Florence & the Machine",
    "Nick Cave & The Bad Seeds",
    "Bob Marley & The Wailers",
    "Tom Petty & the Heartbreakers",
    "Kool & The Gang",
    "Above & Beyond",
    "Chase & Status",
    "Belle & Sebastian",
    "Sly & the Family Stone",
    "King Gizzard & the Lizard Wizard",
    "The Mamas & the Papas",
    "Ike & Tina Turner",
    "Brooks & Dunn",
    "Hootie & the Blowfish",
    "Gladys Knight & the Pips",
    "Huey Lewis & The News",
    "Bruce Springsteen & The E Street Band",
    "Smokey Robinson & The Miracles",
    "Martha & The Vandellas",
    "Derek & The Dominos",
    "Joan Jett & The Blackhearts",
    "Siouxsie & The Banshees",
    "Echo & The Bunnymen",
    "Katrina & The Waves",
    "KC & The Sunshine Band",
    "Tegan & Sara",
    "Angus & Julia Stone",
];

/// Separators joining multiple artists in a credit. "/", " x " and " and " are kept intact (e.g. AC/DC).
const SEPARATORS: &[&str] = &[", ", " & ", " feat. ", " feat ", " ft. ", " featuring ", " (feat. ", " (ft. "];

/// Returns the primary artist from a multi-artist credit such as "A, B & C" or "A feat. B".
pub fn first_artist(credit: &str) -> &str {
    let lower = credit.to_ascii_lowercase();
    let whole = WHOLE_NAMES
        .iter()
        .map(|name| name.to_ascii_lowercase())
        .find(|name| {
            lower.strip_prefix(name.as_str()).is_some_and(|rest| rest.is_empty() || SEPARATORS.iter().any(|separator| rest.starts_with(separator)))
        });
    if let Some(name) = whole {
        return &credit[..name.len()];
    }
    let end = SEPARATORS.iter().filter_map(|separator| lower.find(separator)).min().unwrap_or(credit.len());
    credit[..end].trim()
}

/// Removes Apple Music's trailing " - EP" or " - Single" suffix from an album title.
pub fn album_name(album: &str) -> &str {
    [" - EP", " - Single"].iter().find_map(|suffix| album.strip_suffix(suffix)).unwrap_or(album).trim_end()
}

/// Optional metadata cleanup applied when reading tracks for Last.fm.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Normalize {
    pub first_artist: bool,
    pub strip_album_suffix: bool,
}

/// A song as Last.fm wants it.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub artist: String,
    pub title: String,
    pub album: String,
    /// Milliseconds.
    pub duration: u64,
}

impl Track {
    pub fn from_event(track: &json::Value, normalize: Normalize) -> Option<Self> {
        let title = track.get("title").as_str()?.trim();
        let raw_artist = track.get("artist").as_str()?.trim();
        let artist = if normalize.first_artist { first_artist(raw_artist) } else { raw_artist };
        if title.is_empty() || artist.is_empty() {
            return None;
        }
        let raw_album = track.get("album").as_str().unwrap_or_default().trim();
        let album = if normalize.strip_album_suffix { album_name(raw_album) } else { raw_album };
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

    /// How long the song must play to be scrobbled: half its length or four minutes, whichever
    /// comes first; `None` for songs of 30 seconds or less (or of unknown length), which are
    /// never scrobbled.
    pub fn needed(&self) -> Option<u64> {
        (self.duration > 30_000).then(|| (self.duration / 2).min(240_000))
    }

    /// `track.updateNowPlaying`'s parameters.
    pub fn now_playing_params(&self) -> Params {
        let mut params = vec![pair("artist", &self.artist), pair("track", &self.title)];
        if !self.album.is_empty() {
            params.push(pair("album", &self.album));
        }
        if self.duration > 0 {
            params.push(pair("duration", &(self.duration / 1000).to_string()));
        }
        params
    }
}

/// A play to send, kept in storage until Last.fm took it.
#[derive(Clone, Debug, PartialEq)]
pub struct Scrobble {
    pub track: Track,
    /// When the song started, in seconds since the Unix epoch.
    pub timestamp: i64,
}

impl Scrobble {
    pub fn to_value(&self) -> json::Value {
        json::object(vec![
            ("artist", json::string(&self.track.artist)),
            ("track", json::string(&self.track.title)),
            ("album", json::string(&self.track.album)),
            ("duration", json::Value::Number(self.track.duration as f64)),
            ("timestamp", json::Value::Number(self.timestamp as f64)),
        ])
    }

    pub fn from_value(value: &json::Value) -> Option<Self> {
        Some(Self {
            track: Track {
                artist: value.get("artist").as_str()?.to_owned(),
                title: value.get("track").as_str()?.to_owned(),
                album: value.get("album").as_str().unwrap_or_default().to_owned(),
                duration: value.get("duration").as_f64().unwrap_or(0.0) as u64,
            },
            timestamp: value.get("timestamp").as_f64()? as i64,
        })
    }
}

/// `track.scrobble`'s parameters for up to [`BATCH`] plays: `artist[i]`, `track[i]`...
pub fn scrobble_params(batch: &[Scrobble]) -> Params {
    let mut params = Vec::new();
    for (index, scrobble) in batch.iter().take(BATCH).enumerate() {
        params.push((format!("artist[{index}]"), scrobble.track.artist.clone()));
        params.push((format!("track[{index}]"), scrobble.track.title.clone()));
        params.push((format!("timestamp[{index}]"), scrobble.timestamp.to_string()));
        if !scrobble.track.album.is_empty() {
            params.push((format!("album[{index}]"), scrobble.track.album.clone()));
        }
        if scrobble.track.duration > 0 {
            params.push((format!("duration[{index}]"), (scrobble.track.duration / 1000).to_string()));
        }
    }
    params
}

/// How a call ended.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Ok(json::Value),
    /// Last.fm answered with an error code and message.
    Api(i64, String),
    /// No answer: the network, a timeout, Last.fm down, or the host refused the request.
    Failed(String),
}

impl Outcome {
    /// Reads the host's response JSON (`None`: the call was refused, see the log).
    pub fn read(response: Option<&str>) -> Self {
        let Some(response) = response.and_then(json::parse) else {
            return Self::Failed("запрос отклонён (подробности в журнале расширения)".into());
        };
        if let Some(error) = response.get("error").as_str() {
            return Self::Failed(error.to_owned());
        }
        let status = response.get("status").as_f64().unwrap_or(0.0) as u16;
        let body = json::parse(response.get("body").as_str().unwrap_or_default());
        if let Some(code) = body.as_ref().and_then(|body| body.get("error").as_f64()) {
            let message = body.as_ref().and_then(|body| body.get("message").as_str()).unwrap_or_default();
            return Self::Api(code as i64, message.to_owned());
        }
        match (status, body) {
            (200, Some(body)) => Self::Ok(body),
            (status, _) => Self::Failed(format!("Last.fm ответил {status}")),
        }
    }

    /// Codes worth trying again later: the service is offline or busy, or rate limited.
    pub fn retry_later(&self) -> bool {
        match self {
            Self::Failed(_) => true,
            Self::Api(code, _) => matches!(code, 8 | 11 | 16 | 29),
            Self::Ok(_) => false,
        }
    }

    /// The session key is no longer valid: the user has to sign in again.
    pub fn session_lost(&self) -> bool {
        matches!(self, Self::Api(9, _))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(pairs: &[(&str, &str)]) -> Params {
        pairs.iter().map(|(name, value)| pair(name, value)).collect()
    }

    #[test]
    fn calls_are_signed_as_last_fm_documents() {
        // md5("api_keyKEYmethodauth.getTokenSECRET"), from Python's hashlib.
        let call = signed("auth.getToken", Vec::new(), "KEY", "SECRET", None);
        assert_eq!(call.iter().find(|(name, _)| name == "api_sig").unwrap().1, "66ee63a18da3c919f987b342697d913c");
        assert_eq!(call.last().unwrap(), &pair("format", "json"), "format is sent but not signed");
        // Sorted by name, whatever order they were added in.
        assert_eq!(signature(&params(&[("b", "2"), ("a", "1")]), "s"), md5::hex(b"a1b2s"));
        assert_eq!(signature(&params(&[("format", "json"), ("a", "1"), ("callback", "x")]), "s"), md5::hex(b"a1s"));
        assert_eq!(signature(&params(&[("track[1]", "B"), ("album[0]", "X"), ("api_key", "K")]), "s"), md5::hex(b"album[0]Xapi_keyKtrack[1]Bs"));
    }

    #[test]
    fn values_are_percent_encoded() {
        assert_eq!(encode("AC/DC & Кино ~a.b_c-d"), "AC%2FDC%20%26%20%D0%9A%D0%B8%D0%BD%D0%BE%20~a.b_c-d");
        assert_eq!(form(&params(&[("artist[0]", "a b"), ("x", "=")])), "artist%5B0%5D=a%20b&x=%3D");
        assert_eq!(auth_url("k 1", "t"), "https://www.last.fm/api/auth/?api_key=k%201&token=t");
        let request = json::parse(&post_request(&params(&[("a", "1")]))).unwrap();
        assert_eq!(request.get("method").as_str(), Some("POST"));
        assert_eq!(request.get("url").as_str(), Some(API));
        assert_eq!(request.get("body").as_str(), Some("a=1"));
        let get = json::parse(&get_request(&params(&[("method", "auth.getToken")]))).unwrap();
        assert_eq!(get.get("url").as_str(), Some("https://ws.audioscrobbler.com/2.0/?method=auth.getToken"));
    }

    #[test]
    fn only_the_first_artist_is_taken() {
        for (credit, first) in [
            ("Daft Punk", "Daft Punk"),
            ("Daft Punk, Pharrell Williams & Nile Rodgers", "Daft Punk"),
            ("The Weeknd & Daft Punk", "The Weeknd"),
            ("Drake Feat. Rihanna", "Drake"),
            ("Кино и другие (feat. X)", "Кино и другие"),
            ("AC/DC", "AC/DC"),
            ("Tyler, The Creator", "Tyler, The Creator"),
            ("Tyler, The Creator & Kali Uchis", "Tyler, The Creator"),
            ("Simon & Garfunkel", "Simon & Garfunkel"),
            ("King Gizzard & the Lizard Wizard", "King Gizzard & the Lizard Wizard"),
        ] {
            assert_eq!(first_artist(credit), first, "{credit}");
        }
        let event = json::parse(r#"{"title":"T","artist":"A & B","album":"B - EP","duration":200000}"#).unwrap();
        let raw = Track::from_event(&event, Normalize::default()).unwrap();
        assert_eq!(raw.artist, "A & B");
        assert_eq!(raw.album, "B - EP");
        let clean = Track::from_event(&event, Normalize { first_artist: true, strip_album_suffix: true }).unwrap();
        assert_eq!(clean.artist, "A");
        assert_eq!(clean.album, "B");
    }

    #[test]
    fn ep_and_single_are_cut_from_album_names() {
        assert_eq!(album_name("Discovery - EP"), "Discovery");
        assert_eq!(album_name("Starboy - Single"), "Starboy");
        assert_eq!(album_name("Single Life"), "Single Life");
        assert_eq!(album_name("A - Single - B"), "A - Single - B");
        let event = json::parse(r#"{"title":"T","artist":"A","album":"B - EP"}"#).unwrap();
        assert_eq!(Track::from_event(&event, Normalize { first_artist: false, strip_album_suffix: true }).unwrap().album, "B");
    }

    #[test]
    fn the_scrobbling_rule() {
        let track = |duration| Track { artist: "A".into(), title: "T".into(), album: String::new(), duration };
        assert_eq!(track(30_000).needed(), None, "30 seconds is too short");
        assert_eq!(track(0).needed(), None);
        assert_eq!(track(31_000).needed(), Some(15_500));
        assert_eq!(track(200_000).needed(), Some(100_000));
        assert_eq!(track(600_000).needed(), Some(240_000), "four minutes at most");
    }

    #[test]
    fn scrobbles_go_in_numbered_batches() {
        let play = |title: &str, album: &str| Scrobble {
            track: Track { artist: "Кино".into(), title: title.into(), album: album.into(), duration: 215_000 },
            timestamp: 1_700_000_000,
        };
        let batch = scrobble_params(&[play("Группа крови", "Группа крови"), play("Кукушка", "")]);
        assert_eq!(
            batch,
            params(&[
                ("artist[0]", "Кино"), ("track[0]", "Группа крови"), ("timestamp[0]", "1700000000"), ("album[0]", "Группа крови"), ("duration[0]", "215"),
                ("artist[1]", "Кино"), ("track[1]", "Кукушка"), ("timestamp[1]", "1700000000"), ("duration[1]", "215"),
            ])
        );
        let many = vec![play("x", ""); 60];
        assert_eq!(scrobble_params(&many).iter().filter(|(name, _)| name.starts_with("artist[")).count(), BATCH);
        let saved = play("Звезда", "Альбом");
        assert_eq!(Scrobble::from_value(&json::parse(&saved.to_value().to_json()).unwrap()), Some(saved));
    }

    #[test]
    fn answers_are_read() {
        let ok = Outcome::read(Some(r#"{"status":200,"headers":{},"body":"{\"token\":\"abc\"}"}"#));
        assert_eq!(ok, Outcome::Ok(json::object(vec![("token", json::string("abc"))])));
        let error = Outcome::read(Some(r#"{"status":403,"headers":{},"body":"{\"error\":9,\"message\":\"Invalid session key\"}"}"#));
        assert!(error.session_lost() && !error.retry_later());
        assert!(Outcome::read(Some(r#"{"status":0,"headers":{},"body":"","error":"timeout"}"#)).retry_later());
        assert!(Outcome::read(Some(r#"{"status":503,"headers":{},"body":"down"}"#)).retry_later());
        assert!(Outcome::read(None).retry_later());
        assert!(Outcome::read(Some(r#"{"status":200,"headers":{},"body":"{\"error\":11,\"message\":\"offline\"}"}"#)).retry_later());
    }
}
