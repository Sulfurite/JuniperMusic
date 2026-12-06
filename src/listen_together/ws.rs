//! A small WebSocket client for the PeerJS signalling server. The HTTP upgrade and TLS are
//! reqwest's, which the app already uses; the WebSocket protocol itself (framing, masking,
//! control frames, size limits) is tungstenite's, driven sans-IO through an in-memory pipe so it
//! runs on any async stream without the `futures` traits.

use crate::i18n::tf;
use std::{collections::VecDeque, io};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio_tungstenite::tungstenite::{
    self,
    protocol::{Role, WebSocketConfig, WebSocketContext},
    Message,
};

/// The largest signalling message accepted (an offer's SDP is a few KiB).
pub const MAX_SIGNAL: usize = 64 * 1024;

/// Bytes between tungstenite and the socket: it reads what arrived, and writes what to send.
#[derive(Default)]
struct Pipe {
    input: VecDeque<u8>,
    output: Vec<u8>,
}

impl io::Read for Pipe {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.input.is_empty() {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let n = buf.len().min(self.input.len());
        for (slot, byte) in buf.iter_mut().zip(self.input.drain(..n)) {
            *slot = byte;
        }
        Ok(n)
    }
}

impl io::Write for Pipe {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.output.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub struct WebSocket<S> {
    io: S,
    pipe: Pipe,
    context: WebSocketContext,
    closed: bool,
}

fn error(error: tungstenite::Error) -> io::Error {
    match error {
        tungstenite::Error::Io(error) => error,
        other => io::Error::other(other.to_string()),
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> WebSocket<S> {
    /// A client over a stream whose HTTP upgrade is done.
    pub fn client(io: S) -> Self {
        let config = WebSocketConfig::default().max_message_size(Some(MAX_SIGNAL)).max_frame_size(Some(MAX_SIGNAL));
        Self { io, pipe: Pipe::default(), context: WebSocketContext::new(Role::Client, Some(config)), closed: false }
    }

    /// Writes out what tungstenite queued: messages and its answers to pings.
    pub async fn flush(&mut self) -> io::Result<()> {
        match self.context.flush(&mut self.pipe) {
            Ok(()) => {}
            Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => {}
            Err(other) => return Err(error(other)),
        }
        if !self.pipe.output.is_empty() {
            let bytes = std::mem::take(&mut self.pipe.output);
            self.io.write_all(&bytes).await?;
            self.io.flush().await?;
        }
        Ok(())
    }

    pub async fn send(&mut self, text: String) -> io::Result<()> {
        self.context.write(&mut self.pipe, Message::text(text)).map_err(error)?;
        self.flush().await
    }

    /// The next text message; `None` once the connection is closed. Safe to cancel (it only
    /// awaits reads); call [`WebSocket::flush`] afterwards to send the answers to pings.
    pub async fn recv(&mut self) -> Option<io::Result<String>> {
        let mut buffer = [0u8; 8192];
        loop {
            if self.closed {
                return None;
            }
            match self.context.read(&mut self.pipe) {
                Ok(Message::Text(text)) => return Some(Ok(text.as_str().to_owned())),
                Ok(Message::Close(_)) => self.closed = true,
                Ok(_) => {}
                Err(tungstenite::Error::Io(error)) if error.kind() == io::ErrorKind::WouldBlock => {
                    match self.io.read(&mut buffer).await {
                        Ok(0) => self.closed = true,
                        Ok(n) => self.pipe.input.extend(&buffer[..n]),
                        Err(error) => {
                            self.closed = true;
                            return Some(Err(error));
                        }
                    }
                }
                Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => self.closed = true,
                Err(other) => {
                    self.closed = true;
                    return Some(Err(error(other)));
                }
            }
        }
    }
}

/// Connects to a `wss://` address: TLS and the upgrade through reqwest.
pub async fn connect(url: &str) -> io::Result<WebSocket<reqwest::Upgraded>> {
    use base64::Engine as _;
    let key = base64::engine::general_purpose::STANDARD.encode(rand::random::<[u8; 16]>());
    let url = url.replacen("wss://", "https://", 1);
    let client = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(10))
        .http1_only()
        .build()
        .map_err(io::Error::other)?;
    let response = client
        .get(url)
        .header(reqwest::header::CONNECTION, "Upgrade")
        .header(reqwest::header::UPGRADE, "websocket")
        .header("Sec-WebSocket-Version", "13")
        .header("Sec-WebSocket-Key", key)
        .send()
        .await
        .map_err(io::Error::other)?;
    if response.status() != reqwest::StatusCode::SWITCHING_PROTOCOLS {
        return Err(io::Error::other(tf("сервер ответил {}", &[&response.status()])));
    }
    let upgraded = response.upgrade().await.map_err(io::Error::other)?;
    Ok(WebSocket::client(upgraded))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::duplex;

    /// A server frame: unmasked, as servers send them.
    fn frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
        let mut out = vec![0x80 | opcode];
        match payload.len() {
            n if n < 126 => out.push(n as u8),
            n if n <= u16::MAX as usize => {
                out.push(126);
                out.extend((n as u16).to_be_bytes());
            }
            n => {
                out.push(127);
                out.extend((n as u64).to_be_bytes());
            }
        }
        out.extend(payload);
        out
    }

    /// Reads one client frame (masked) and returns its opcode and payload.
    async fn client_frame(server: &mut tokio::io::DuplexStream) -> (u8, Vec<u8>) {
        let mut head = [0u8; 2];
        server.read_exact(&mut head).await.unwrap();
        assert_eq!(head[1] & 0x80, 0x80, "clients mask their frames");
        let mut len = u64::from(head[1] & 0x7f);
        if len == 126 {
            let mut bytes = [0u8; 2];
            server.read_exact(&mut bytes).await.unwrap();
            len = u64::from(u16::from_be_bytes(bytes));
        }
        let mut mask = [0u8; 4];
        server.read_exact(&mut mask).await.unwrap();
        let mut payload = vec![0u8; len as usize];
        server.read_exact(&mut payload).await.unwrap();
        for (index, byte) in payload.iter_mut().enumerate() {
            *byte ^= mask[index % 4];
        }
        (head[0] & 0x0f, payload)
    }

    #[tokio::test]
    async fn text_goes_both_ways_and_pings_are_answered() {
        let (client, mut server) = duplex(1 << 20);
        let mut ws = WebSocket::client(client);
        ws.send(r#"{"type":"HEARTBEAT"}"#.into()).await.unwrap();
        assert_eq!(client_frame(&mut server).await, (1, br#"{"type":"HEARTBEAT"}"#.to_vec()));

        // A ping, then a message split over two frames and two reads.
        server.write_all(&frame(9, b"hi")).await.unwrap();
        let mut first = frame(1, br#"{"type":"#);
        first[0] &= 0x7f;
        server.write_all(&first).await.unwrap();
        server.write_all(&frame(0, br#""OPEN"}"#)).await.unwrap();
        assert_eq!(ws.recv().await.unwrap().unwrap(), r#"{"type":"OPEN"}"#);
        ws.flush().await.unwrap();
        assert_eq!(client_frame(&mut server).await, (10, b"hi".to_vec()), "the pong");

        server.write_all(&frame(8, &[0x03, 0xe8])).await.unwrap();
        assert!(ws.recv().await.is_none());
    }

    #[tokio::test]
    async fn oversized_messages_and_eof_end_the_connection() {
        let (client, mut server) = duplex(1 << 20);
        let mut ws = WebSocket::client(client);
        server.write_all(&frame(1, &vec![b'x'; MAX_SIGNAL + 1])).await.unwrap();
        assert!(ws.recv().await.unwrap().is_err());
        assert!(ws.recv().await.is_none());

        let (client, server) = duplex(1024);
        let mut ws = WebSocket::client(client);
        drop(server);
        assert!(ws.recv().await.is_none());
    }
}
