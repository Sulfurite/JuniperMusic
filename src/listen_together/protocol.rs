//! The messages host and guest exchange over the data channel: small JSON objects tagged by
//! `t`. Everything that arrives is checked before the session sees it, as the original plugin
//! validates its msgpack: a size limit per message, limits on every string and list, sane
//! numbers, and a cap on how many messages a peer may send per second.

use serde::{Deserialize, Serialize};

/// Bumped when a message changes meaning; peers of different versions part with [`ByeReason::Version`].
pub const VERSION: u32 = 1;
/// The largest message accepted, in bytes of JSON.
pub const MAX_MESSAGE: usize = 64 * 1024;
/// Songs in a shared queue.
pub const MAX_QUEUE: usize = 100;
/// Characters in a title, artist or album.
pub const MAX_TEXT: usize = 300;
/// Characters in a peer's name.
pub const MAX_NAME: usize = 40;
/// Digits of an Apple Music song id.
pub const MAX_ID: usize = 32;
pub const MAX_URL: usize = 1024;
/// Positions and durations: a day.
pub const MAX_TIME: u64 = 24 * 60 * 60 * 1000;
/// Timestamps are milliseconds since 1970 and must fit a JSON number exactly.
pub const MAX_TIMESTAMP: u64 = (1 << 53) - 1;
/// Clock offsets and drifts larger than this are nonsense.
pub const MAX_OFFSET: i64 = 7 * 24 * 60 * 60 * 1000;

/// A song as one peer tells the other: enough to play it from Apple Music and to show it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Song {
    /// The Apple Music catalogue id (digits).
    pub id: String,
    /// The storefront it was found in (`us`, `ru`...).
    pub store: String,
    pub title: String,
    pub artist: String,
    #[serde(default)]
    pub album: String,
    /// Milliseconds.
    #[serde(default)]
    pub duration: u64,
    /// An artwork template (`https://.../{w}x{h}bb.jpg`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub art: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlAction {
    Play,
    Pause,
    Next,
    Previous,
    Seek,
    /// Play `song` (the guest picked another song).
    PlaySong,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ByeReason {
    /// The peer ended the session.
    Leaving,
    /// The host already has a guest.
    RoomFull,
    /// The peers speak different protocol versions.
    Version,
    /// The peer broke the protocol (flood, garbage).
    Protocol,
}

/// What the host lets the guest do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Permissions {
    /// The guest may pause, play, seek and skip; the host plays what the guest asks.
    pub guest_control: bool,
    /// The guest's queue mirrors the host's.
    pub shared_queue: bool,
}

/// One message. `at` is always the sender's clock (milliseconds since 1970) when the position
/// was true, so the receiver can extrapolate it with the clock offset.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Message {
    /// Guest → host, first thing on a new channel.
    Hello { v: u32, name: String },
    /// Host → guest, the answer to `hello`.
    Welcome { v: u32, name: String, permissions: Permissions },
    /// Host → guest, periodically and when buffering starts or ends: the whole playback state.
    State {
        song: Option<Song>,
        position: u64,
        playing: bool,
        #[serde(default)]
        buffering: bool,
        at: u64,
        /// The song after this one, for a gapless change on the guest.
        #[serde(default)]
        next: Option<Song>,
    },
    /// Host → guest: another song started.
    TrackChange {
        song: Song,
        position: u64,
        playing: bool,
        #[serde(default)]
        buffering: bool,
        at: u64,
        #[serde(default)]
        next: Option<Song>,
    },
    /// Host → guest: playback was paused or resumed.
    PlayPause { playing: bool, position: u64, at: u64 },
    /// Host → guest: the host jumped within the song.
    Seek { position: u64, at: u64 },
    /// Host → guest, with a shared queue: the songs after the current one.
    QueueState { songs: Vec<Song> },
    /// Host → guest: the host changed what the guest may do.
    Permissions { permissions: Permissions },
    /// Guest → host: the guest acted on its player and asks the host to do the same.
    Control {
        action: ControlAction,
        #[serde(default)]
        position: Option<u64>,
        #[serde(default)]
        song: Option<Song>,
    },
    /// Guest → host: `sent` is the guest's clock; `drift` how far the guest is off, for the host's page.
    Ping {
        id: u32,
        sent: u64,
        #[serde(default)]
        drift: Option<i64>,
    },
    /// Host → guest: the ping's `id` and `sent`, and the host's clock when it answered.
    Pong { id: u32, sent: u64, at: u64 },
    /// Either way: the session ends.
    Bye { reason: ByeReason },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Invalid {
    TooLarge(usize),
    Malformed(String),
    Field(&'static str),
}

impl std::fmt::Display for Invalid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooLarge(size) => write!(f, "message of {size} bytes is larger than {MAX_MESSAGE}"),
            Self::Malformed(error) => write!(f, "malformed message: {error}"),
            Self::Field(field) => write!(f, "invalid field {field}"),
        }
    }
}

fn text_ok(text: &str, max: usize) -> bool {
    text.chars().count() <= max && !text.chars().any(char::is_control)
}

fn check(ok: bool, field: &'static str) -> Result<(), Invalid> {
    if ok { Ok(()) } else { Err(Invalid::Field(field)) }
}

fn time_ok(ms: u64) -> bool {
    ms <= MAX_TIME
}

fn timestamp_ok(at: u64) -> bool {
    at > 0 && at <= MAX_TIMESTAMP
}

impl Song {
    pub fn validate(&self) -> Result<(), Invalid> {
        check(!self.id.is_empty() && self.id.len() <= MAX_ID && self.id.bytes().all(|byte| byte.is_ascii_digit()), "song.id")?;
        check(
            (1..=8).contains(&self.store.len()) && self.store.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'),
            "song.store",
        )?;
        check(text_ok(&self.title, MAX_TEXT), "song.title")?;
        check(text_ok(&self.artist, MAX_TEXT), "song.artist")?;
        check(text_ok(&self.album, MAX_TEXT), "song.album")?;
        check(time_ok(self.duration), "song.duration")?;
        if let Some(art) = &self.art {
            check(art.starts_with("https://") && art.len() <= MAX_URL && !art.chars().any(|c| c.is_whitespace() || c.is_control()), "song.art")?;
        }
        Ok(())
    }
}

impl Message {
    pub fn validate(&self) -> Result<(), Invalid> {
        let song = |song: &Option<Song>| song.as_ref().map_or(Ok(()), Song::validate);
        match self {
            Self::Hello { name, .. } | Self::Welcome { name, .. } => check(text_ok(name, MAX_NAME), "name"),
            Self::State { song: current, position, at, next, .. } => {
                song(current)?;
                song(next)?;
                check(time_ok(*position), "position")?;
                check(timestamp_ok(*at), "at")
            }
            Self::TrackChange { song: current, position, at, next, .. } => {
                current.validate()?;
                song(next)?;
                check(time_ok(*position), "position")?;
                check(timestamp_ok(*at), "at")
            }
            Self::PlayPause { position, at, .. } | Self::Seek { position, at } => {
                check(time_ok(*position), "position")?;
                check(timestamp_ok(*at), "at")
            }
            Self::QueueState { songs } => {
                check(songs.len() <= MAX_QUEUE, "songs")?;
                songs.iter().try_for_each(Song::validate)
            }
            Self::Permissions { .. } | Self::Bye { .. } => Ok(()),
            Self::Control { action, position, song: chosen } => {
                check(position.is_none_or(time_ok), "position")?;
                song(chosen)?;
                check(*action != ControlAction::Seek || position.is_some(), "position")?;
                check(*action != ControlAction::PlaySong || chosen.is_some(), "song")
            }
            Self::Ping { sent, drift, .. } => {
                check(timestamp_ok(*sent), "sent")?;
                check(drift.is_none_or(|drift| drift.abs() <= MAX_OFFSET), "drift")
            }
            Self::Pong { sent, at, .. } => {
                check(timestamp_ok(*sent), "sent")?;
                check(timestamp_ok(*at), "at")
            }
        }
    }
}

pub fn encode(message: &Message) -> String {
    serde_json::to_string(message).expect("messages always serialize")
}

/// Reads and checks one message from the peer.
pub fn decode(text: &str) -> Result<Message, Invalid> {
    if text.len() > MAX_MESSAGE {
        return Err(Invalid::TooLarge(text.len()));
    }
    let message: Message = serde_json::from_str(text).map_err(|error| Invalid::Malformed(error.to_string()))?;
    message.validate()?;
    Ok(message)
}

/// How many messages a peer may send: a bucket of [`RateLimit::BURST`] refilled at
/// [`RateLimit::PER_SECOND`].
#[derive(Clone, Debug)]
pub struct RateLimit {
    tokens: f64,
    last: Option<u64>,
    /// Messages dropped since the session started.
    pub dropped: u32,
}

impl Default for RateLimit {
    fn default() -> Self {
        Self { tokens: Self::BURST, last: None, dropped: 0 }
    }
}

impl RateLimit {
    pub const PER_SECOND: f64 = 30.0;
    pub const BURST: f64 = 60.0;
    /// Dropped messages after which the peer counts as flooding.
    pub const FLOOD: u32 = 200;

    /// Whether a message arriving at `now` (ms) may be handled.
    pub fn allow(&mut self, now: u64) -> bool {
        let elapsed = self.last.map_or(0, |last| now.saturating_sub(last)) as f64 / 1000.0;
        self.last = Some(now);
        self.tokens = (self.tokens + elapsed * Self::PER_SECOND).min(Self::BURST);
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            self.dropped += 1;
            false
        }
    }

    pub fn flooding(&self) -> bool {
        self.dropped >= Self::FLOOD
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn song(id: &str) -> Song {
        Song {
            id: id.into(),
            store: "us".into(),
            title: format!("Песня {id}"),
            artist: "Исполнитель".into(),
            album: "Альбом".into(),
            duration: 200_000,
            art: Some("https://is1-ssl.mzstatic.com/image/thumb/a/{w}x{h}bb.jpg".into()),
        }
    }

    #[test]
    fn every_message_survives_a_round_trip() {
        let messages = [
            Message::Hello { v: VERSION, name: "Juniper".into() },
            Message::Welcome { v: VERSION, name: "Juniper".into(), permissions: Permissions { guest_control: true, shared_queue: false } },
            Message::State { song: Some(song("1")), position: 1_000, playing: true, buffering: false, at: 1_700_000_000_000, next: Some(song("2")) },
            Message::State { song: None, position: 0, playing: false, buffering: false, at: 1, next: None },
            Message::TrackChange { song: song("3"), position: 0, playing: true, buffering: true, at: 5, next: None },
            Message::PlayPause { playing: false, position: 42_000, at: 9 },
            Message::Seek { position: 90_000, at: 9 },
            Message::QueueState { songs: vec![song("4"), song("5")] },
            Message::Permissions { permissions: Permissions::default() },
            Message::Control { action: ControlAction::Seek, position: Some(5_000), song: None },
            Message::Control { action: ControlAction::PlaySong, position: None, song: Some(song("6")) },
            Message::Ping { id: 7, sent: 100, drift: Some(-300) },
            Message::Pong { id: 7, sent: 100, at: 150 },
            Message::Bye { reason: ByeReason::RoomFull },
        ];
        for message in messages {
            let text = encode(&message);
            assert_eq!(decode(&text), Ok(message), "{text}");
        }
    }

    #[test]
    fn the_wire_format_is_small_tagged_json() {
        let text = encode(&Message::PlayPause { playing: true, position: 1, at: 2 });
        assert_eq!(text, r#"{"t":"play_pause","playing":true,"position":1,"at":2}"#);
        let text = encode(&Message::Control { action: ControlAction::Next, position: None, song: None });
        assert_eq!(decode(&text).unwrap(), Message::Control { action: ControlAction::Next, position: None, song: None });
        // Fields a later version adds are ignored, missing optional ones default.
        let message = decode(r#"{"t":"ping","id":1,"sent":10,"extra":true}"#).unwrap();
        assert_eq!(message, Message::Ping { id: 1, sent: 10, drift: None });
    }

    #[test]
    fn hostile_messages_are_refused() {
        let big = format!(r#"{{"t":"hello","v":1,"name":"{}"}}"#, "x".repeat(MAX_MESSAGE));
        assert!(matches!(decode(&big), Err(Invalid::TooLarge(_))));
        for text in [
            "",
            "null",
            "[]",
            r#"{"t":"launch_missiles"}"#,
            r#"{"t":"seek","position":"10","at":1}"#,
            r#"{"t":"seek","position":-1,"at":1}"#,
            r#"{"t":"seek","position":1e300,"at":1}"#,
        ] {
            assert!(matches!(decode(text), Err(Invalid::Malformed(_))), "{text}");
        }
        let mut bad = Vec::new();
        bad.push(Message::Hello { v: 1, name: "n".repeat(MAX_NAME + 1) });
        bad.push(Message::Hello { v: 1, name: "a\u{7}b".into() });
        bad.push(Message::Seek { position: MAX_TIME + 1, at: 1 });
        bad.push(Message::Seek { position: 1, at: 0 });
        bad.push(Message::Seek { position: 1, at: MAX_TIMESTAMP + 1 });
        for broken in [
            Song { id: "".into(), ..song("1") },
            Song { id: "1; DROP".into(), ..song("1") },
            Song { id: "1".repeat(MAX_ID + 1), ..song("1") },
            Song { store: "US".into(), ..song("1") },
            Song { store: "".into(), ..song("1") },
            Song { title: "t".repeat(MAX_TEXT + 1), ..song("1") },
            Song { artist: "line\nbreak".into(), ..song("1") },
            Song { duration: MAX_TIME + 1, ..song("1") },
            Song { art: Some("http://example.com/a.jpg".into()), ..song("1") },
            Song { art: Some("https://example.com/a b.jpg".into()), ..song("1") },
            Song { art: Some(format!("https://{}", "a".repeat(MAX_URL))), ..song("1") },
        ] {
            bad.push(Message::TrackChange { song: broken.clone(), position: 0, playing: true, buffering: false, at: 1, next: None });
            bad.push(Message::State { song: Some(song("1")), position: 0, playing: true, buffering: false, at: 1, next: Some(broken) });
        }
        bad.push(Message::QueueState { songs: vec![song("1"); MAX_QUEUE + 1] });
        bad.push(Message::Control { action: ControlAction::Seek, position: None, song: None });
        bad.push(Message::Control { action: ControlAction::PlaySong, position: None, song: None });
        bad.push(Message::Ping { id: 1, sent: 1, drift: Some(MAX_OFFSET + 1) });
        bad.push(Message::Pong { id: 1, sent: 0, at: 1 });
        for message in bad {
            let text = encode(&message);
            assert!(matches!(decode(&text), Err(Invalid::Field(_))), "{text}");
        }
        assert_eq!(decode(&encode(&Message::QueueState { songs: vec![song("1"); MAX_QUEUE] })).map(|_| ()), Ok(()));
    }

    #[test]
    fn a_flooding_peer_is_held_to_the_rate() {
        let mut limit = RateLimit::default();
        let allowed = (0..200).filter(|_| limit.allow(1_000)).count();
        assert_eq!(allowed, RateLimit::BURST as usize, "a burst at one instant");
        assert!(!limit.allow(1_010), "a hundredth of a second refills less than one message");
        assert!(limit.allow(1_100), "a tenth of a second refills three");
        let mut steady = RateLimit::default();
        assert!((0..1_000).all(|index| steady.allow(index * 50)), "twenty a second is fine forever");
        assert!(!steady.flooding());
        let mut flood = RateLimit::default();
        for _ in 0..(RateLimit::FLOOD as usize + RateLimit::BURST as usize) {
            flood.allow(5);
        }
        assert!(flood.flooding());
    }
}
