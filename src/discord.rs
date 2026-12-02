use tokio::sync::watch;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Presence {
    pub application_id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub track_id: String,
    pub artwork: Option<String>,
    pub url: Option<String>,
    pub playback_ms: Option<(u64, u64)>,
}

impl Presence {
    pub fn matches_playback(
        &self,
        id: &str,
        track: &crate::model::Track,
        playback_ms: Option<(u64, u64)>,
    ) -> bool {
        self.application_id == id
            && self.track_id == track.id
            && match (self.playback_ms, playback_ms) {
                (Some((old_start, old_end)), Some((start, end))) => {
                    old_start.abs_diff(start) < 1500 && old_end.abs_diff(end) < 1500
                }
                (None, None) => true,
                _ => false,
            }
    }
}

pub fn valid_application_id(id: &str) -> bool {
    !id.starts_with('0')
        && id.bytes().all(|byte| byte.is_ascii_digit())
        && id.parse::<u64>().is_ok()
}

#[cfg(windows)]
pub async fn worker(state: watch::Receiver<Option<Presence>>, mut exit: watch::Receiver<bool>) {
    ipc::run(state, &mut exit).await;
}

#[cfg(not(windows))]
pub async fn worker(_state: watch::Receiver<Option<Presence>>, _exit: watch::Receiver<bool>) {}

#[cfg(windows)]
mod ipc {
    use super::{Presence, valid_application_id};
    use serde_json::{Value, json};
    use std::{io, time::Duration};
    use tokio::{
        io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
        net::windows::named_pipe::{ClientOptions, NamedPipeClient},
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
    const RETRY_DELAY: Duration = Duration::from_secs(5);

    pub(super) async fn run(
        mut state: watch::Receiver<Option<Presence>>,
        exit: &mut watch::Receiver<bool>,
    ) {
        while !*exit.borrow() && state.has_changed().is_ok() {
            let requested = state.borrow_and_update().clone();
            if let Some(requested) =
                requested.filter(|item| valid_application_id(&item.application_id))
            {
                let connected = tokio::select! {
                    biased;
                    _ = exit.changed() => break,
                    result = connect(&requested.application_id) => result,
                };
                let result = match connected {
                    Ok(pipe) => session(pipe, &requested.application_id, &mut state, exit).await,
                    Err(error) => Err(error),
                };
                if result.is_err() {
                    tokio::select! {
                        _ = sleep(RETRY_DELAY) => {}
                        _ = exit.changed() => break,
                    }
                }
            } else {
                tokio::select! {
                    _ = exit.changed() => break,
                    result = state.changed() => if result.is_err() { break; },
                }
            }
        }
    }

    async fn session(
        pipe: impl AsyncRead + AsyncWrite + Unpin,
        application_id: &str,
        state: &mut watch::Receiver<Option<Presence>>,
        exit: &mut watch::Receiver<bool>,
    ) -> io::Result<()> {
        let mut pipe = BufReader::new(pipe);
        let mut published = None;
        let mut nonce = 0_u64;
        loop {
            let desired = if !*exit.borrow() && state.has_changed().is_ok() {
                state
                    .borrow_and_update()
                    .clone()
                    .filter(|item| item.application_id == application_id)
            } else {
                None
            };
            if desired != published {
                nonce += 1;
                let nonce = nonce.to_string();
                let activity = desired.as_ref().map(activity);
                request(
                    &mut pipe,
                    FRAME,
                    json!({
                        "cmd": "SET_ACTIVITY",
                        "args": { "pid": std::process::id(), "activity": activity },
                        "nonce": nonce,
                    }),
                    Some(&nonce),
                )
                .await?;
                published = desired;
            }
            if published.is_none() {
                return Ok(());
            }

            tokio::select! {
                biased;
                _ = exit.changed() => {}
                _ = state.changed() => {}
                ready = pipe.fill_buf() => {
                    ready?;
                    timeout(IPC_TIMEOUT, receive(&mut pipe)).await??;
                }
            }
        }
    }

    async fn connect(application_id: &str) -> io::Result<NamedPipeClient> {
        for index in 0..10 {
            let path = format!(r"\\.\pipe\discord-ipc-{index}");
            if let Ok(mut pipe) = ClientOptions::new().open(path) {
                let handshake = json!({ "v": 1, "client_id": application_id });
                if request(&mut pipe, HANDSHAKE, handshake, None).await.is_ok() {
                    return Ok(pipe);
                }
            }
        }
        Err(io::ErrorKind::NotConnected.into())
    }

    fn activity(item: &Presence) -> Value {
        let mut activity = json!({ "type": 2 });
        for (key, text) in [("details", &item.title), ("state", &item.artist)] {
            if let Some(text) = short_text(text) {
                activity[key] = json!(text);
            }
        }
        if let Some((start, end)) = item.playback_ms {
            activity["timestamps"] = json!({ "start": start / 1000, "end": end / 1000 });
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
        }
        activity
    }

    fn short_text(text: &str) -> Option<&str> {
        let text = text.trim();
        let mut end = text.len().min(128);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        (!text.is_empty()).then_some(&text[..end])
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
        use tokio::net::windows::named_pipe::ServerOptions;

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
        async fn unsupported_lengths_are_rejected_before_reading_the_payload() {
            let (mut client, mut server) = tokio::io::duplex(8);
            server.write_u32_le(FRAME).await.unwrap();
            server.write_u32_le(MAX_PAYLOAD + 1).await.unwrap();
            assert_eq!(
                read_frame(&mut client).await.unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
        }

        #[tokio::test]
        async fn windows_pipe_publishes_latest_track_and_clears_when_disabled() {
            let path = format!(r"\\.\pipe\juniper-presence-test-{}", std::process::id());
            let mut server = ServerOptions::new().create(&path).unwrap();
            let client = ClientOptions::new().open(&path).unwrap();
            server.connect().await.unwrap();

            let mut track = Presence {
                application_id: "123".into(),
                title: "Previous track".into(),
                artist: "Artist".into(),
                album: "Album".into(),
                track_id: "42".into(),
                artwork: Some(
                    "https://is1-ssl.mzstatic.com/image/thumb/cover/256x256bb.jpg".into(),
                ),
                url: Some("https://music.apple.com/us/song/title/42".into()),
                playback_ms: Some((100_000, 300_000)),
            };
            let (tx, mut rx) = watch::channel(Some(track.clone()));
            track.title = "♪".repeat(50);
            tx.send(Some(track)).unwrap();

            let discord = async {
                let (opcode, body) = read_frame(&mut server).await.unwrap();
                assert_eq!(opcode, FRAME);
                let request: Value = serde_json::from_slice(&body).unwrap();
                assert_eq!(
                    request["args"]["activity"],
                    json!({
                        "type": 2,
                        "details": "♪".repeat(42),
                        "state": "Artist",
                        "timestamps": {"start":100,"end":300},
                        "assets": {
                            "large_image": "https://is1-ssl.mzstatic.com/image/thumb/cover/256x256bb.jpg",
                            "large_text": "Album"
                        },
                        "details_url": "https://music.apple.com/us/song/title/42"
                    })
                );
                send(&mut server, FRAME, br#"{"cmd":"SET_ACTIVITY","nonce":"1"}"#)
                    .await
                    .unwrap();
                tx.send(None).unwrap();

                let (opcode, body) = read_frame(&mut server).await.unwrap();
                assert_eq!(opcode, FRAME);
                let request: Value = serde_json::from_slice(&body).unwrap();
                assert!(request["args"]["activity"].is_null());
                send(&mut server, FRAME, br#"{"cmd":"SET_ACTIVITY","nonce":"2"}"#)
                    .await
                    .unwrap();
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
