//! "Listening to …" in the user's Discord profile over Discord's local RPC socket.
//!
//! Discord only shows activity for a registered application, so every connection needs an
//! application (client) ID. Juniper Music has its own, used by default; a build can swap it by
//! setting `JUNIPER_DISCORD_APP_ID` at compile time. The user only turns the presence on; an ID
//! of their own under "Дополнительно" in the settings replaces the built-in one.

use crate::model::{DiscordFormatSettings, DiscordTimerMode, Settings, Track};
use std::sync::LazyLock;
use tokio::sync::watch;

mod covers;

/// The Juniper Music application in the Discord Developer Portal.
const JUNIPER_APPLICATION_ID: &str = "1578570478249836727";

/// The application ID compiled into this build: `JUNIPER_DISCORD_APP_ID`, or Juniper's own.
const DEFAULT_APPLICATION_ID: &str = match option_env!("JUNIPER_DISCORD_APP_ID") {
    Some(id) => id,
    None => JUNIPER_APPLICATION_ID,
};

/// What the worker should show: `song` is `None` while nothing plays, which keeps the
/// connection and clears the activity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Presence {
    pub application_id: String,
    pub song: Option<Song>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Song {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub track_id: String,
    pub artwork: Option<String>,
    // Raw tags are for a public artwork lookup only, never the Discord wire format.
    cover_key: Option<covers::Album>,
    pub url: Option<String>,
    /// Unix milliseconds when the track started and will end.
    pub playback_ms: Option<(u64, u64)>,
    pub status_display_type: u8,
    pub timer_mode: DiscordTimerMode,
    pub show_button: bool,
}

/// Values available for custom Discord Rich Presence templates.
#[derive(Clone, Copy, Debug, Default)]
pub struct TemplateVars<'a> {
    pub title: &'a str,
    pub artist: &'a str,
    pub album: &'a str,
    pub quality: &'a str,
    pub year: &'a str,
}

/// Formats a user template supporting `{title}`, `{artist}`, `{album}`, `{quality}`, and `{year}`,
/// collapsing dangling separators when a placeholder is empty.
pub fn format_template(template: &str, vars: &TemplateVars<'_>) -> String {
    // Only the template is syntax. Metadata can contain literal braces and punctuation.
    // Keep malformed imports bounded even before Discord's shorter wire limit is applied.
    const MAX_BYTES: usize = 4096;
    const SEPARATORS: [char; 5] = ['·', '—', '-', '|', '•'];
    let mut result = String::with_capacity(template.len().clamp(64, MAX_BYTES));
    let mut rest = template.trim();
    let mut append = |text: &str| {
        let room = MAX_BYTES - result.len();
        if text.len() <= room {
            result.push_str(text);
            return true;
        }
        let mut end = room;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        result.push_str(&text[..end]);
        false
    };
    while let Some((mut literal, token)) = rest.split_once('{') {
        let (value, tail) = [
            ("title}", vars.title), ("artist}", vars.artist), ("album}", vars.album),
            ("quality}", vars.quality), ("year}", vars.year),
        ]
        .into_iter()
        .find_map(|(key, value)| token.strip_prefix(key).map(|tail| (value.trim(), tail)))
        .unwrap_or(("{", token));
        rest = tail;
        if value.is_empty() {
            if let Some(prefix) = literal.trim_end().strip_suffix(SEPARATORS) {
                literal = prefix.trim_end();
            } else if let Some(suffix) = rest.trim_start().strip_prefix(SEPARATORS) {
                rest = suffix.trim_start();
            }
        }
        if !append(literal) || !append(value) {
            return result;
        }
    }
    append(rest);
    result
}

pub fn format_song_lines(
    format: &DiscordFormatSettings,
    vars: &TemplateVars<'_>,
) -> (String, String, String) {
    let line1 = format_template(&format.line1_template, vars);
    let line2 = format_template(&format.line2_template, vars);
    let large_text = format_template(&format.large_text_template, vars);
    (line1, line2, large_text)
}

/// The state of the connection to Discord, for the settings page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// The presence is off.
    Off,
    Connecting,
    /// No Discord client answered; the worker keeps trying.
    NotRunning,
    Connected,
    /// Discord refused the application ID.
    Rejected,
}

static STATUS: LazyLock<watch::Sender<Status>> = LazyLock::new(|| watch::channel(Status::Off).0);

/// The connection state, updated by the worker.
pub fn status() -> watch::Receiver<Status> {
    STATUS.subscribe()
}

#[cfg_attr(not(any(windows, unix)), allow(dead_code))]
fn report(status: Status) {
    STATUS.send_if_modified(|current| std::mem::replace(current, status) != status);
}

pub fn valid_application_id(id: &str) -> bool {
    !id.starts_with('0')
        && id.bytes().all(|byte| byte.is_ascii_digit())
        && id.parse::<u64>().is_ok()
}

/// The application ID compiled into this build.
pub fn built_in_application_id() -> &'static str {
    let id = DEFAULT_APPLICATION_ID.trim();
    if valid_application_id(id) {
        id
    } else {
        JUNIPER_APPLICATION_ID
    }
}

/// The user's own application ID. An empty or invalid one, or a copy of the built-in ID that
/// older versions asked users to paste, is no override.
pub fn custom_application_id(settings: &Settings) -> Option<&str> {
    let custom = settings.discord_id.trim();
    (valid_application_id(custom) && custom != built_in_application_id()).then_some(custom)
}

/// The ID Juniper connects with: the user's own, otherwise the built-in one.
pub fn application_id(settings: &Settings) -> &str {
    custom_application_id(settings).unwrap_or(built_in_application_id())
}

/// The presence for the current settings and `playing` track, which started and ends at
/// `playback_ms`. `None` turns the presence off and disconnects from Discord.
#[cfg_attr(not(test), allow(dead_code))]
pub fn presence(
    settings: &Settings,
    playing: Option<&Track>,
    playback_ms: Option<(u64, u64)>,
) -> Option<Presence> {
    presence_with_quality(settings, playing, playback_ms, None)
}

/// Builds the Discord presence applying the user's custom format templates and active quality label.
pub fn presence_with_quality(
    settings: &Settings,
    playing: Option<&Track>,
    playback_ms: Option<(u64, u64)>,
    quality: Option<&str>,
) -> Option<Presence> {
    if !settings.discord_enabled {
        return None;
    }
    let application_id = application_id(settings).to_owned();
    let fmt = &settings.discord_format;
    let song = playing.map(|track| {
        let vars = TemplateVars {
            title: &track.title,
            artist: &track.artist,
            album: &track.album,
            quality: quality.unwrap_or_default(),
            year: &track.year,
        };
        let (title, artist, album) = format_song_lines(fmt, &vars);
        let playback_ms = match fmt.timer_mode {
            DiscordTimerMode::Off => None,
            DiscordTimerMode::Remaining | DiscordTimerMode::Elapsed => playback_ms,
        };
        let artwork = crate::covers::manual(settings, track)
            .and_then(|cover| crate::covers::discord_url(&cover.image))
            .or_else(|| track.art.as_deref().and_then(covers::public_url));
        Song {
            title,
            artist,
            album,
            track_id: track.id.clone(),
            cover_key: if artwork.is_none() { covers::Album::uploaded(track) } else { None },
            artwork,
            url: track.url.as_deref().and_then(crate::catalog::public_music_url).filter(|url| {
                reqwest::Url::parse(url).is_ok_and(|url| url.fragment().is_none()
                    && url.query_pairs().all(|(k, v)| k == "i" && v.bytes().all(|b| b.is_ascii_digit())))
            }),
            playback_ms,
            status_display_type: fmt.status_display.wire(),
            timer_mode: fmt.timer_mode,
            show_button: fmt.show_button,
        }
    });
    Some(Presence { application_id, song })
}

/// Whether `next` shows what `previous` already does; the start and end may drift by up to
/// 1.5 seconds, as the position is only sampled.
pub fn same(previous: &Option<Presence>, next: &Option<Presence>) -> bool {
    let (Some(previous), Some(next)) = (previous, next) else {
        return previous.is_none() && next.is_none();
    };
    if previous.application_id != next.application_id {
        return false;
    }
    match (&previous.song, &next.song) {
        (None, None) => true,
        (Some(old), Some(new)) => {
            let times = match (old.playback_ms, new.playback_ms) {
                (Some((old_start, old_end)), Some((start, end))) => {
                    old_start.abs_diff(start) < 1500 && old_end.abs_diff(end) < 1500
                }
                (None, None) => true,
                _ => false,
            };
            times
                && Song { playback_ms: None, ..old.clone() }
                    == Song { playback_ms: None, ..new.clone() }
        }
        _ => false,
    }
}

#[cfg(any(windows, unix))]
pub async fn worker(state: watch::Receiver<Option<Presence>>, mut exit: watch::Receiver<bool>) {
    ipc::run(state, &mut exit).await;
}

#[cfg(not(any(windows, unix)))]
pub async fn worker(_state: watch::Receiver<Option<Presence>>, _exit: watch::Receiver<bool>) {}

#[cfg(any(windows, unix))]
mod ipc {
    use super::{Presence, Song, Status, report, valid_application_id};
    use serde_json::{Value, json};
    use std::{io, time::Duration};
    use tokio::{
        io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
        sync::watch,
        time::{sleep, timeout},
    };

    const HANDSHAKE: u32 = 0;
    const FRAME: u32 = 1;
    const CLOSE: u32 = 2;
    const PING: u32 = 3;
    const PONG: u32 = 4;
    const MAX_PAYLOAD: u32 = 64 * 1024;
    const IPC_TIMEOUT: Duration = Duration::from_secs(2);
    /// How often to look for a Discord client that is not running yet.
    const RETRY_DELAY: Duration = Duration::from_secs(5);
    /// How long to wait before offering an ID Discord refused again.
    const REJECTED_DELAY: Duration = Duration::from_secs(60);
    /// "Listening to …".
    const LISTENING: u8 = 2;

    pub(super) async fn run(
        mut state: watch::Receiver<Option<Presence>>,
        exit: &mut watch::Receiver<bool>,
    ) {
        while !*exit.borrow() && state.has_changed().is_ok() {
            let requested = state.borrow_and_update().clone();
            let Some(requested) =
                requested.filter(|item| valid_application_id(&item.application_id))
            else {
                report(Status::Off);
                tokio::select! {
                    _ = exit.changed() => break,
                    result = state.changed() => if result.is_err() { break; },
                }
                continue;
            };
            report(Status::Connecting);
            let connected = tokio::select! {
                biased;
                _ = exit.changed() => break,
                result = connect(&requested.application_id) => result,
            };
            let result = match connected {
                Ok(pipe) => {
                    report(Status::Connected);
                    session(pipe, &requested.application_id, &mut state, exit).await
                }
                Err(error) => Err(error),
            };
            let Err(error) = result else { continue };
            let (status, delay) = if error.kind() == io::ErrorKind::PermissionDenied {
                (Status::Rejected, REJECTED_DELAY)
            } else {
                (Status::NotRunning, RETRY_DELAY)
            };
            report(status);
            // A new ID or turning the presence off ends the wait; a new track does not.
            let id = requested.application_id;
            let wait = async {
                loop {
                    if state.changed().await.is_err() {
                        return;
                    }
                    let current = state.borrow_and_update();
                    if current.as_ref().map(|item| &item.application_id) != Some(&id) {
                        return;
                    }
                }
            };
            tokio::select! {
                _ = sleep(delay) => {}
                _ = wait => {}
                _ = exit.changed() => break,
            }
        }
        report(Status::Off);
    }

    /// Keeps the activity of `application_id` up to date until the presence is turned off,
    /// its ID changes or the app exits; then clears it. Errors when Discord goes away.
    async fn session(
        pipe: impl AsyncRead + AsyncWrite + Unpin,
        application_id: &str,
        state: &mut watch::Receiver<Option<Presence>>,
        exit: &mut watch::Receiver<bool>,
    ) -> io::Result<()> {
        let mut pipe = BufReader::new(pipe);
        let mut published = None::<Song>;
        let mut nonce = 0_u64;
        let mut covers = super::covers::Cache::default();
        loop {
            let desired = if !*exit.borrow() && state.has_changed().is_ok() {
                state
                    .borrow_and_update()
                    .clone()
                    .filter(|item| item.application_id == application_id)
            } else {
                None
            };
            let mut song = desired.as_ref().and_then(|item| item.song.clone());
            let mut retry_at = None;
            let lookup = song.as_mut().and_then(|song| {
                let key = song.cover_key.as_ref()?;
                match covers.get(key) {
                    Some((url, until)) => {
                        song.artwork.clone_from(url);
                        if url.is_none() {
                            retry_at = Some(until);
                        }
                        None
                    }
                    None => Some(key.clone()),
                }
            });
            if song != published {
                nonce += 1;
                let nonce = nonce.to_string();
                request(
                    &mut pipe,
                    FRAME,
                    json!({
                        "cmd": "SET_ACTIVITY",
                        "args": { "pid": std::process::id(), "activity": song.as_ref().map(activity) },
                        "nonce": nonce,
                    }),
                    Some(&nonce),
                )
                .await?;
                published = song;
            }
            if desired.is_none() {
                return Ok(());
            }

            // Publish the text immediately. Drop the lookup on a change of state,
            // including disconnect, so a late reply cannot replace a newer song.
            // A long song may outlast a transient error. Re-evaluate the current
            // album at expiry even when Discord and playback are otherwise idle.
            let pending = lookup.is_some() || retry_at.is_some();
            let search = async {
                if let Some(key) = lookup {
                    covers.fetch(key).await;
                } else if let Some(until) = retry_at {
                    tokio::time::sleep_until(until.into()).await;
                }
            };
            tokio::pin!(search);
            loop {
                tokio::select! {
                    biased;
                    _ = exit.changed() => break,
                    _ = state.changed() => break,
                    _ = &mut search, if pending => break,
                    ready = pipe.fill_buf() => {
                        ready?;
                        timeout(IPC_TIMEOUT, receive(&mut pipe)).await??;
                        // Continue the same lookup across Discord pings.
                    }
                }
            }
        }
    }

    #[cfg(windows)]
    async fn open(index: usize) -> Vec<impl AsyncRead + AsyncWrite + Unpin> {
        use tokio::net::windows::named_pipe::ClientOptions;
        ClientOptions::new()
            .open(format!(r"\\.\pipe\discord-ipc-{index}"))
            .into_iter()
            .collect()
    }

    /// The sockets Discord, its Flatpak and its Snap listen on.
    #[cfg(unix)]
    async fn open(index: usize) -> Vec<impl AsyncRead + AsyncWrite + Unpin> {
        use std::path::PathBuf;
        let roots = ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"]
            .into_iter()
            .filter_map(std::env::var_os)
            .map(PathBuf::from)
            .chain([PathBuf::from("/tmp")]);
        let mut pipes = Vec::new();
        for root in roots {
            for folder in ["", "app/com.discordapp.Discord", "snap.discord"] {
                let path = root.join(folder).join(format!("discord-ipc-{index}"));
                if let Ok(pipe) = tokio::net::UnixStream::connect(path).await {
                    pipes.push(pipe);
                    return pipes;
                }
            }
        }
        pipes
    }

    /// Hands the ID to the first Discord client that accepts it. `PermissionDenied` when a
    /// client answered but refused the ID, `NotConnected` when none answered.
    async fn connect(
        application_id: &str,
    ) -> io::Result<impl AsyncRead + AsyncWrite + Unpin + use<>> {
        let mut refused = false;
        for index in 0..10 {
            for mut pipe in open(index).await {
                let handshake = json!({ "v": 1, "client_id": application_id });
                match request(&mut pipe, HANDSHAKE, handshake, None).await {
                    Ok(()) => return Ok(pipe),
                    Err(error) => {
                        refused |= matches!(
                            error.kind(),
                            io::ErrorKind::ConnectionAborted | io::ErrorKind::InvalidData
                        )
                    }
                }
            }
        }
        Err(if refused {
            io::ErrorKind::PermissionDenied
        } else {
            io::ErrorKind::NotConnected
        }
        .into())
    }

    pub(super) fn activity(item: &Song) -> Value {
        let mut activity = json!({
            "type": LISTENING,
            "status_display_type": item.status_display_type,
        });
        for (key, text) in [("details", &item.title), ("state", &item.artist)] {
            if let Some(text) = short_text(text) {
                activity[key] = json!(text);
            }
        }
        if let Some((start, end)) = item.playback_ms {
            match item.timer_mode {
                crate::model::DiscordTimerMode::Remaining => {
                    activity["timestamps"] = json!({ "start": start / 1000, "end": end / 1000 });
                }
                crate::model::DiscordTimerMode::Elapsed => {
                    activity["timestamps"] = json!({ "start": start / 1000 });
                }
                crate::model::DiscordTimerMode::Off => {}
            }
        }
        if let Some(artwork) = &item.artwork {
            let mut assets = json!({ "large_image": artwork });
            if let Some(album) = short_text(&item.album) {
                assets["large_text"] = json!(album);
            }
            activity["assets"] = assets;
        }
        if let Some(url) = &item.url {
            activity["details_url"] = json!(url);
            if item.show_button {
                activity["buttons"] =
                    json!([{ "label": crate::i18n::t("Слушать в Apple Music"), "url": url }]);
            }
        }
        activity
    }

    /// Discord takes 2 to 128 characters; longer text is cut, a single character padded.
    fn short_text(text: &str) -> Option<String> {
        let text = text.trim();
        let mut end = text.len().min(128);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        let text = &text[..end];
        match text.chars().count() {
            0 => None,
            1 => Some(format!("{text}\u{2800}")),
            _ => Some(text.to_owned()),
        }
    }

    async fn request(
        pipe: &mut (impl AsyncRead + AsyncWrite + Unpin),
        opcode: u32,
        message: Value,
        nonce: Option<&str>,
    ) -> io::Result<()> {
        timeout(IPC_TIMEOUT, async {
            send(pipe, opcode, &serde_json::to_vec(&message)?).await?;
            loop {
                let Some(response) = receive(pipe).await? else {
                    continue;
                };
                if let Some(nonce) = nonce {
                    if response["nonce"].as_str() != Some(nonce) {
                        continue;
                    }
                    return if response["cmd"] == "SET_ACTIVITY" && response["evt"] != "ERROR" {
                        Ok(())
                    } else {
                        Err(io::ErrorKind::InvalidData.into())
                    };
                }
                if response["cmd"] == "DISPATCH" && response["evt"] == "READY" {
                    return Ok(());
                }
                if response["evt"] == "ERROR" {
                    return Err(io::ErrorKind::InvalidData.into());
                }
            }
        })
        .await?
    }

    async fn receive(
        pipe: &mut (impl AsyncRead + AsyncWrite + Unpin),
    ) -> io::Result<Option<Value>> {
        let (opcode, payload) = read_frame(pipe).await?;
        match opcode {
            FRAME => Ok(Some(serde_json::from_slice(&payload)?)),
            CLOSE => Err(io::ErrorKind::ConnectionAborted.into()),
            PING => {
                send(pipe, PONG, &payload).await?;
                Ok(None)
            }
            PONG => Ok(None),
            _ => Err(io::ErrorKind::InvalidData.into()),
        }
    }

    async fn read_frame(pipe: &mut (impl AsyncRead + Unpin)) -> io::Result<(u32, Vec<u8>)> {
        let opcode = pipe.read_u32_le().await?;
        let length = pipe.read_u32_le().await?;
        if length > MAX_PAYLOAD {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut payload = vec![0; length as usize];
        pipe.read_exact(&mut payload).await?;
        Ok((opcode, payload))
    }

    async fn send(
        pipe: &mut (impl AsyncWrite + Unpin),
        opcode: u32,
        body: &[u8],
    ) -> io::Result<()> {
        let mut frame = Vec::with_capacity(8 + body.len());
        frame.extend_from_slice(&opcode.to_le_bytes());
        frame.extend_from_slice(&(body.len() as u32).to_le_bytes());
        frame.extend_from_slice(body);
        pipe.write_all(&frame).await
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn song(title: &str) -> Song {
            Song {
                title: title.into(),
                artist: "Artist".into(),
                album: "Album".into(),
                track_id: "42".into(),
                artwork: Some("https://is1-ssl.mzstatic.com/image/thumb/cover/512x512bb.jpg".into()),
                cover_key: None,
                url: Some("https://music.apple.com/us/song/title/42".into()),
                playback_ms: Some((100_000, 300_000)),
                status_display_type: 1,
                timer_mode: crate::model::DiscordTimerMode::Remaining,
                show_button: true,
            }
        }

        fn playing(title: &str) -> Option<Presence> {
            Some(Presence { application_id: "123".into(), song: Some(song(title)) })
        }

        async fn activity_request(server: &mut (impl AsyncRead + AsyncWrite + Unpin)) -> (Value, String) {
            let (opcode, body) = read_frame(server).await.unwrap();
            assert_eq!(opcode, FRAME);
            let request: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(request["cmd"], "SET_ACTIVITY");
            let nonce = request["nonce"].as_str().unwrap().to_owned();
            (request["args"]["activity"].clone(), nonce)
        }

        async fn acknowledge(server: &mut (impl AsyncRead + AsyncWrite + Unpin), nonce: &str) {
            let reply = json!({ "cmd": "SET_ACTIVITY", "nonce": nonce });
            send(server, FRAME, &serde_json::to_vec(&reply).unwrap()).await.unwrap();
        }

        #[tokio::test]
        async fn handshake_replies_to_ping_and_matches_activity_acknowledgement() {
            let (mut client, mut server) = tokio::io::duplex(512);
            let discord = async {
                let (opcode, body) = read_frame(&mut server).await.unwrap();
                assert_eq!(opcode, HANDSHAKE);
                assert_eq!(
                    serde_json::from_slice::<Value>(&body).unwrap()["client_id"],
                    "123"
                );
                send(&mut server, PING, b"local ping").await.unwrap();
                assert_eq!(
                    read_frame(&mut server).await.unwrap(),
                    (PONG, b"local ping".to_vec())
                );
                send(&mut server, FRAME, br#"{"cmd":"DISPATCH","evt":"READY"}"#)
                    .await
                    .unwrap();

                let (opcode, body) = read_frame(&mut server).await.unwrap();
                assert_eq!(opcode, FRAME);
                assert_eq!(
                    serde_json::from_slice::<Value>(&body).unwrap()["cmd"],
                    "SET_ACTIVITY"
                );
                send(
                    &mut server,
                    FRAME,
                    br#"{"cmd":"SET_ACTIVITY","nonce":"old"}"#,
                )
                .await
                .unwrap();
                send(&mut server, FRAME, br#"{"cmd":"SET_ACTIVITY","nonce":"1"}"#)
                    .await
                    .unwrap();
            };
            let app = async {
                request(
                    &mut client,
                    HANDSHAKE,
                    json!({"v": 1, "client_id": "123"}),
                    None,
                )
                .await
                .unwrap();
                request(
                    &mut client,
                    FRAME,
                    json!({"cmd": "SET_ACTIVITY", "nonce": "1"}),
                    Some("1"),
                )
                .await
                .unwrap();
            };
            timeout(IPC_TIMEOUT, async { tokio::join!(app, discord) })
                .await
                .unwrap();
        }

        #[tokio::test]
        async fn a_refused_handshake_is_an_error() {
            let (mut client, mut server) = tokio::io::duplex(512);
            let discord = async {
                read_frame(&mut server).await.unwrap();
                send(&mut server, CLOSE, br#"{"code":4000,"message":"Invalid Client ID"}"#)
                    .await
                    .unwrap();
            };
            let app = request(&mut client, HANDSHAKE, json!({"v": 1, "client_id": "1"}), None);
            let (result, ()) = timeout(IPC_TIMEOUT, async { tokio::join!(app, discord) })
                .await
                .unwrap();
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::ConnectionAborted);
        }

        #[tokio::test]
        async fn unsupported_lengths_are_rejected_before_reading_the_payload() {
            let (mut client, mut server) = tokio::io::duplex(8);
            server.write_u32_le(FRAME).await.unwrap();
            server.write_u32_le(MAX_PAYLOAD + 1).await.unwrap();
            assert_eq!(
                read_frame(&mut client).await.unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
        }

        #[test]
        fn the_activity_is_listening_and_shows_the_artist_in_the_status() {
            let mut item = song(&"♪".repeat(50));
            item.album = "A".into();
            assert_eq!(
                activity(&item),
                json!({
                    "type": 2,
                    "status_display_type": 1,
                    "details": "♪".repeat(42),
                    "state": "Artist",
                    "timestamps": {"start":100,"end":300},
                    "assets": {
                        "large_image": "https://is1-ssl.mzstatic.com/image/thumb/cover/512x512bb.jpg",
                        "large_text": "A\u{2800}"
                    },
                    "details_url": "https://music.apple.com/us/song/title/42",
                    "buttons": [{"label": "Слушать в Apple Music", "url": "https://music.apple.com/us/song/title/42"}]
                })
            );
            let bare = Song { artwork: None, url: None, playback_ms: None, artist: " ".into(), ..song("Title") };
            assert_eq!(activity(&bare), json!({"type": 2, "status_display_type": 1, "details": "Title"}));
        }

        #[tokio::test]
        async fn pausing_clears_the_activity_but_keeps_the_connection() {
            let (client, mut server) = tokio::io::duplex(4096);
            let (tx, mut rx) = watch::channel(playing("First"));
            let discord = async {
                let (activity, nonce) = activity_request(&mut server).await;
                assert_eq!(activity["details"], "First");
                acknowledge(&mut server, &nonce).await;

                // Paused: the activity goes, the connection stays.
                tx.send(Some(Presence { application_id: "123".into(), song: None })).unwrap();
                let (activity, nonce) = activity_request(&mut server).await;
                assert!(activity.is_null());
                acknowledge(&mut server, &nonce).await;

                tx.send(playing("Second")).unwrap();
                let (activity, nonce) = activity_request(&mut server).await;
                assert_eq!(activity["details"], "Second");
                acknowledge(&mut server, &nonce).await;

                // Turned off: cleared once more, and the session ends.
                tx.send(None).unwrap();
                let (activity, nonce) = activity_request(&mut server).await;
                assert!(activity.is_null());
                acknowledge(&mut server, &nonce).await;
            };
            let (_shutdown, mut exit) = watch::channel(false);
            let (session, ()) = timeout(IPC_TIMEOUT, async {
                tokio::join!(session(client, "123", &mut rx, &mut exit), discord)
            })
            .await
            .unwrap();
            session.unwrap();
        }

        #[tokio::test]
        async fn a_closed_discord_ends_the_session_with_an_error() {
            let (client, mut server) = tokio::io::duplex(4096);
            let (_tx, mut rx) = watch::channel(playing("Song"));
            let discord = async {
                let (_, nonce) = activity_request(&mut server).await;
                acknowledge(&mut server, &nonce).await;
                drop(server);
            };
            let (_shutdown, mut exit) = watch::channel(false);
            let (session, ()) = timeout(IPC_TIMEOUT, async {
                tokio::join!(session(client, "123", &mut rx, &mut exit), discord)
            })
            .await
            .unwrap();
            assert!(session.is_err());
        }

        #[cfg(windows)]
        #[tokio::test]
        async fn windows_pipe_publishes_latest_track_and_clears_when_disabled() {
            use tokio::net::windows::named_pipe::{ClientOptions, ServerOptions};
            let path = format!(r"\\.\pipe\juniper-presence-test-{}", std::process::id());
            let mut server = ServerOptions::new().create(&path).unwrap();
            let client = ClientOptions::new().open(&path).unwrap();
            server.connect().await.unwrap();

            let (tx, mut rx) = watch::channel(playing("Previous track"));
            tx.send(playing("Latest track")).unwrap();

            let discord = async {
                let (activity, nonce) = activity_request(&mut server).await;
                assert_eq!(activity["details"], "Latest track");
                acknowledge(&mut server, &nonce).await;
                tx.send(None).unwrap();
                let (activity, nonce) = activity_request(&mut server).await;
                assert!(activity.is_null());
                acknowledge(&mut server, &nonce).await;
            };
            let (_shutdown, mut exit) = watch::channel(false);
            let (session, ()) = timeout(IPC_TIMEOUT, async {
                tokio::join!(session(client, "123", &mut rx, &mut exit), discord)
            })
            .await
            .unwrap();
            session.unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track() -> Track {
        Track {
            id: "42".into(),
            title: "Song".into(),
            artist: "Artist".into(),
            album: "Album".into(),
            ..Track::default()
        }
    }

    #[test]
    fn default_settings_show_the_presence_with_the_built_in_id() {
        let settings = Settings::default();
        assert!(settings.discord_enabled);
        assert!(valid_application_id(application_id(&settings)));
        assert_eq!(application_id(&settings), built_in_application_id());
        let shown = presence(&settings, Some(&track()), None).unwrap();
        assert_eq!(shown.application_id, built_in_application_id());
        // Settings saved before the built-in ID keep working.
        let saved: Settings =
            serde_json::from_str(r#"{"discord_enabled":false,"discord_id":""}"#).unwrap();
        assert!(!saved.discord_enabled && custom_application_id(&saved).is_none());
    }

    #[test]
    fn the_users_id_replaces_the_built_in_one_only_when_valid() {
        let mut settings = Settings::default();
        settings.discord_id = " 1234567890123456789 ".into();
        assert_eq!(application_id(&settings), "1234567890123456789");
        for ignored in ["not an id", "0123", "", built_in_application_id()] {
            settings.discord_id = ignored.into();
            assert_eq!(custom_application_id(&settings), None, "{ignored}");
            assert_eq!(application_id(&settings), built_in_application_id());
        }
    }

    #[test]
    fn presence_is_off_when_disabled_and_idle_while_paused() {
        let mut settings = Settings::default();
        settings.discord_enabled = false;
        assert_eq!(presence(&settings, Some(&track()), None), None);
        settings.discord_enabled = true;
        let paused = presence(&settings, None, None).unwrap();
        assert_eq!(paused.song, None);
        let playing = presence(&settings, Some(&track()), Some((1_000, 61_000))).unwrap();
        assert_eq!(playing.song.unwrap().title, "Song");
    }

    #[test]
    fn small_drifts_of_the_position_do_not_republish() {
        let settings = Settings::default();
        let at = |start| presence(&settings, Some(&track()), Some((start, start + 60_000)));
        assert!(same(&at(10_000), &at(11_000)));
        assert!(!same(&at(10_000), &at(12_000)));
        assert!(!same(&at(10_000), &presence(&settings, None, None)));
        assert!(!same(&at(10_000), &None));
        assert!(same(&None, &None));
    }

    #[test]
    fn discord_metadata_is_literal_and_does_not_expand_nested_placeholders() {
        let vars = TemplateVars {
            title: "- {artist} -",
            artist: "{album} {album}",
            album: "{year}",
            year: "2025",
            ..Default::default()
        };
        assert_eq!(format_template("{title}", &vars), "- {artist} -");
        assert_eq!(format_template("{artist} · {album} · {quality} · {year}", &vars), "{album} {album} · {year} · 2025");
        assert_eq!(format_template("{x} {year} {title", &vars), "{x} 2025 {title");
        assert_eq!(format_template("{title} — {quality} · {quality}", &vars), "- {artist} -");
        assert_eq!(format_template("{quality} · {year}", &vars), "2025");
        let huge = "🎵".repeat(50_000);
        let line = format_template("a{title}", &TemplateVars { title: &huge, ..Default::default() });
        assert!(line.len() <= 4096 && line.ends_with('🎵'));
    }

    #[test]
    fn custom_templates_substitute_placeholders_and_collapse_empty_separators() {
        let mut settings = Settings::default();
        settings.discord_format.line1_template = "{title} [{quality}]".into();
        settings.discord_format.line2_template = "{artist} · {album} · {year}".into();
        settings.discord_format.large_text_template = "{album} · {quality}".into();
        settings.discord_format.status_display = crate::model::DiscordStatusDisplay::Title;
        settings.discord_format.timer_mode = crate::model::DiscordTimerMode::Elapsed;
        settings.discord_format.show_button = false;

        let mut tr = track();
        tr.year = "2024".into();
        let p = presence_with_quality(&settings, Some(&tr), Some((10_000, 190_000)), Some("Lossless"))
            .unwrap();
        let s = p.song.unwrap();
        assert_eq!(s.title, "Song [Lossless]");
        assert_eq!(s.artist, "Artist · Album · 2024");
        assert_eq!(s.album, "Album · Lossless");
        assert_eq!(s.status_display_type, 2);
        assert_eq!(s.timer_mode, crate::model::DiscordTimerMode::Elapsed);
        assert!(!s.show_button);

        // Missing optional field collapses trailing separator cleanly.
        let empty_q = format_template(
            "{album} · {quality}",
            &TemplateVars {
                album: "Discovery",
                ..Default::default()
            },
        );
        assert_eq!(empty_q, "Discovery");
    }
}
