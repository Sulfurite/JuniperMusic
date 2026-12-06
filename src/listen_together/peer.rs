//! The real network: WebRTC data channels (webrtc-rs) found through the public PeerJS cloud
//! server, as the original plugin does with PeerJS in the browser. The host registers the peer
//! id `juniper-lt-<code>`; the guest registers a random id and sends it an OFFER. The server
//! only relays OFFER, ANSWER and CANDIDATE between the two (`dst` → `src`); once the channel is
//! open, everything goes peer to peer.

use super::{Link, LinkEvent, Network, Room, RoomEvent, Waker, protocol::MAX_MESSAGE, ws};
use crate::i18n::{t, tf};
use serde_json::{Value, json};
use std::{collections::HashMap, future::Future, pin::Pin, sync::Arc, time::Duration};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use webrtc::{
    data_channel::{DataChannel, DataChannelEvent, RTCDataChannelState},
    peer_connection::{
        PeerConnection, PeerConnectionBuilder, PeerConnectionEventHandler, RTCConfigurationBuilder, RTCIceCandidateInit, RTCIceServer,
        RTCPeerConnectionIceEvent, RTCPeerConnectionState, RTCSessionDescription,
    },
};

const SERVER: &str = "wss://0.peerjs.com:443/peerjs";
const KEY: &str = "peerjs";
/// The PeerJS client version the server is told.
const CLIENT_VERSION: &str = "1.5.4";
const PREFIX: &str = "juniper-lt-";
/// PeerJS clients send a heartbeat every 5 s or the server drops them.
const HEARTBEAT: Duration = Duration::from_secs(5);
/// From the offer to an open channel.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const OPEN_TIMEOUT: Duration = Duration::from_secs(15);
/// Guests negotiating with the host at once.
const MAX_PENDING: usize = 4;
const MAX_SDP: usize = 32 * 1024;
const MAX_CANDIDATE: usize = 1024;

/// The peer id of the room under `code`.
pub fn host_id(code: &str) -> String {
    format!("{PREFIX}{}", code.to_ascii_lowercase())
}

fn random_text(length: usize) -> String {
    use rand::Rng;
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let mut rng = rand::rng();
    (0..length).map(|_| ALPHABET[rng.random_range(0..ALPHABET.len())] as char).collect()
}

/// PeerJS ids: letters, digits, `-` and `_`.
fn valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// The servers PeerJS itself configures: Google's STUN and PeerJS's own TURN relays.
fn ice_servers() -> Vec<RTCIceServer> {
    vec![
        RTCIceServer { urls: vec!["stun:stun.l.google.com:19302".into()], ..Default::default() },
        RTCIceServer {
            urls: vec!["turn:eu-0.turn.peerjs.com:3478".into(), "turn:us-0.turn.peerjs.com:3478".into()],
            username: "peerjs".into(),
            credential: "peerjsp".into(),
        },
    ]
}

/// A message from the signalling server, checked.
#[derive(Debug, PartialEq)]
enum Incoming {
    Offer { src: String, payload: Value },
    Answer { src: String, payload: Value },
    Candidate { src: String, payload: Value },
    Leave { src: String },
    /// A message to `src` could not be delivered: it is not there.
    Expire { src: String },
    Error(String),
    /// OPEN, HEARTBEAT and anything unknown.
    Other,
}

impl Incoming {
    fn src(&self) -> Option<&str> {
        match self {
            Self::Offer { src, .. } | Self::Answer { src, .. } | Self::Candidate { src, .. } | Self::Leave { src } | Self::Expire { src } => Some(src),
            _ => None,
        }
    }
}

fn parse_signal(text: &str) -> Incoming {
    let Ok(value) = serde_json::from_str::<Value>(text) else { return Incoming::Other };
    let kind = value["type"].as_str().unwrap_or_default();
    let src = value["src"].as_str().filter(|src| valid_id(src)).map(str::to_owned);
    let payload = value.get("payload").filter(|payload| payload.is_object()).cloned().unwrap_or(Value::Null);
    let message = || payload["msg"].as_str().unwrap_or(t("ошибка сервера связи")).chars().filter(|c| !c.is_control()).take(200).collect();
    match (kind, src) {
        ("OFFER", Some(src)) => Incoming::Offer { src, payload },
        ("ANSWER", Some(src)) => Incoming::Answer { src, payload },
        ("CANDIDATE", Some(src)) => Incoming::Candidate { src, payload },
        ("LEAVE", Some(src)) => Incoming::Leave { src },
        ("EXPIRE", Some(src)) => Incoming::Expire { src },
        ("ERROR" | "INVALID-KEY", _) => Incoming::Error(message()),
        ("ID-TAKEN", _) => Incoming::Error("ID-TAKEN".into()),
        _ => Incoming::Other,
    }
}

fn connection_id(payload: &Value) -> Option<String> {
    payload["connectionId"].as_str().filter(|id| valid_id(id)).map(str::to_owned)
}

fn sdp(payload: &Value) -> Option<RTCSessionDescription> {
    let sdp = &payload["sdp"];
    let text = sdp["sdp"].as_str()?;
    (text.len() <= MAX_SDP && sdp["type"].is_string()).then(|| serde_json::from_value(sdp.clone()).ok()).flatten()
}

fn candidate(payload: &Value) -> Option<RTCIceCandidateInit> {
    let candidate: RTCIceCandidateInit = serde_json::from_value(payload["candidate"].clone()).ok()?;
    let mid_ok = candidate.sdp_mid.as_ref().is_none_or(|mid| mid.len() <= 64);
    (candidate.candidate.len() <= MAX_CANDIDATE && mid_ok).then_some(candidate)
}

/// A message for the signalling server: `(type, dst, payload)`.
type Outgoing = (&'static str, String, Value);

/// The WebSocket to the signalling server under one peer id.
struct Signal {
    ws: ws::WebSocket<reqwest::Upgraded>,
}

impl Signal {
    /// Registers `id`. `Err(None)` when the id is taken.
    async fn open(id: &str) -> Result<Self, Option<String>> {
        let token = random_text(16);
        let url = format!("{SERVER}?key={KEY}&id={id}&token={token}&version={CLIENT_VERSION}");
        let attempt = async {
            let mut ws = ws::connect(&url).await.map_err(|error| Some(tf("сервер связи недоступен ({})", &[&error])))?;
            loop {
                let Some(text) = ws.recv().await else { return Err(Some(t("сервер связи закрыл соединение").into())) };
                let text = text.map_err(|error| Some(error.to_string()))?;
                match serde_json::from_str::<Value>(&text).ok().as_ref().and_then(|value| value["type"].as_str()) {
                    Some("OPEN") => return Ok(Self { ws }),
                    Some("ID-TAKEN") => return Err(None),
                    Some("ERROR" | "INVALID-KEY") => return Err(Some(match parse_signal(&text) {
                        Incoming::Error(message) => message,
                        _ => t("ошибка сервера связи").into(),
                    })),
                    _ => {}
                }
            }
        };
        tokio::time::timeout(OPEN_TIMEOUT, attempt).await.unwrap_or_else(|_| Err(Some(t("сервер связи не ответил").into())))
    }

    async fn send(&mut self, (kind, dst, payload): Outgoing) -> std::io::Result<()> {
        self.ws.send(json!({"type": kind, "dst": dst, "payload": payload}).to_string()).await
    }

    async fn heartbeat(&mut self) -> std::io::Result<()> {
        self.ws.send(r#"{"type":"HEARTBEAT"}"#.into()).await
    }

    /// The next message; `None` once the server is gone. Safe to cancel.
    async fn recv(&mut self) -> Option<Incoming> {
        match self.ws.recv().await? {
            Ok(text) => Some(parse_signal(&text)),
            Err(_) => None,
        }
    }
}

enum PcEvent {
    Candidate(RTCIceCandidateInit),
    State(RTCPeerConnectionState),
    Channel(Arc<dyn DataChannel>),
}

/// Forwards what the peer connection reports to the task that runs it. The trait is written
/// with `async_trait`; these are its methods desugared, so no macro crate is needed.
struct Handler(UnboundedSender<PcEvent>);

type Done<'a> = Pin<Box<dyn Future<Output = ()> + Send + 'a>>;

impl PeerConnectionEventHandler for Handler {
    fn on_ice_candidate<'life0, 'async_trait>(&'life0 self, event: RTCPeerConnectionIceEvent) -> Done<'async_trait>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        if let Ok(init) = event.candidate.to_json() {
            let _ = self.0.send(PcEvent::Candidate(init));
        }
        Box::pin(std::future::ready(()))
    }

    fn on_connection_state_change<'life0, 'async_trait>(&'life0 self, state: RTCPeerConnectionState) -> Done<'async_trait>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        let _ = self.0.send(PcEvent::State(state));
        Box::pin(std::future::ready(()))
    }

    fn on_data_channel<'life0, 'async_trait>(&'life0 self, channel: Arc<dyn DataChannel>) -> Done<'async_trait>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        let _ = self.0.send(PcEvent::Channel(channel));
        Box::pin(std::future::ready(()))
    }
}

async fn peer_connection(udp: Vec<String>) -> Result<(Arc<dyn PeerConnection>, UnboundedReceiver<PcEvent>), String> {
    let (events, receiver) = unbounded_channel();
    let pc = PeerConnectionBuilder::<String>::new()
        .with_configuration(RTCConfigurationBuilder::new().with_ice_servers(ice_servers()).build())
        .with_handler(Arc::new(Handler(events)))
        .with_udp_addrs(udp)
        .build()
        .await
        .map_err(|error| tf("WebRTC не запустился: {}", &[&error]))?;
    Ok((Arc::new(pc), receiver))
}

fn local_addrs() -> Vec<String> {
    vec!["0.0.0.0:0".into()]
}

/// One peer connection with its data channel, from negotiation until the channel closes.
struct Connection {
    pc: Arc<dyn PeerConnection>,
    events: UnboundedReceiver<PcEvent>,
    channel: Option<Arc<dyn DataChannel>>,
    /// The other side's peer id and this connection's id.
    remote: String,
    connection_id: String,
    signals_in: UnboundedReceiver<Incoming>,
    signals_out: UnboundedSender<Outgoing>,
    /// Remote candidates that came before the remote description.
    early: Vec<RTCIceCandidateInit>,
    described: bool,
}

impl Connection {
    async fn add_candidate(&mut self, candidate: RTCIceCandidateInit) {
        if self.described {
            let _ = self.pc.add_ice_candidate(candidate).await;
        } else if self.early.len() < 64 {
            self.early.push(candidate);
        }
    }

    async fn describe(&mut self, description: RTCSessionDescription) -> Result<(), String> {
        self.pc.set_remote_description(description).await.map_err(|error| tf("описание собеседника не подошло: {}", &[&error]))?;
        self.described = true;
        for candidate in std::mem::take(&mut self.early) {
            let _ = self.pc.add_ice_candidate(candidate).await;
        }
        Ok(())
    }

    /// Runs the connection: negotiation, then the link's messages both ways. `on_open` is
    /// called when the channel opens; ends when the app drops the link or the channel closes.
    async fn run(
        &mut self,
        mut out: UnboundedReceiver<LinkEvent>,
        inbox: &UnboundedSender<LinkEvent>,
        waker: &Waker,
        mut on_open: Option<Box<dyn FnOnce() + Send>>,
    ) -> Result<(), String> {
        let deadline = tokio::time::Instant::now() + CONNECT_TIMEOUT;
        let mut open = false;
        let mut signalling = true;
        loop {
            let channel = self.channel.clone();
            let mut opened = false;
            tokio::select! {
                _ = tokio::time::sleep_until(deadline), if !open => return Err(t("не удалось установить соединение").into()),
                signal = self.signals_in.recv(), if signalling => match signal {
                    None => signalling = false,
                    Some(Incoming::Answer { payload, .. }) if !self.described && connection_id(&payload).as_deref() == Some(self.connection_id.as_str()) => {
                        let description = sdp(&payload).ok_or(t("ответ без описания"))?;
                        self.describe(description).await?;
                    }
                    Some(Incoming::Candidate { payload, .. }) if connection_id(&payload).as_deref() == Some(self.connection_id.as_str()) => {
                        if let Some(candidate) = candidate(&payload) {
                            self.add_candidate(candidate).await;
                        }
                    }
                    Some(Incoming::Expire { .. }) if !open => return Err(t("Комната не найдена.").into()),
                    Some(Incoming::Leave { .. }) if !open => return Err(t("собеседник ушёл").into()),
                    Some(_) => {}
                },
                event = self.events.recv() => match event {
                    Some(PcEvent::Candidate(init)) => {
                        let payload = json!({"candidate": init, "type": "data", "connectionId": self.connection_id});
                        let _ = self.signals_out.send(("CANDIDATE", self.remote.clone(), payload));
                    }
                    Some(PcEvent::Channel(channel)) => {
                        if self.channel.is_none() {
                            opened = channel.ready_state().await.is_ok_and(|state| state == RTCDataChannelState::Open);
                            self.channel = Some(channel);
                        }
                    }
                    Some(PcEvent::State(RTCPeerConnectionState::Failed | RTCPeerConnectionState::Closed)) | None => {
                        return Err(t("соединение прервалось").into());
                    }
                    Some(PcEvent::State(_)) => {}
                },
                event = async { match &channel { Some(channel) => channel.poll().await, None => std::future::pending().await } } => match event {
                    Some(DataChannelEvent::OnOpen) => opened = true,
                    Some(DataChannelEvent::OnMessage(message)) if open => {
                        if message.data.len() <= MAX_MESSAGE && let Ok(text) = String::from_utf8(message.data.to_vec()) {
                            let _ = inbox.send(LinkEvent::Message(text));
                            waker();
                        }
                    }
                    Some(DataChannelEvent::OnClose) | None => return Err(t("канал закрыт").into()),
                    Some(_) => {}
                },
                item = out.recv() => match item {
                    Some(LinkEvent::Message(text)) => {
                        if let (true, Some(channel)) = (open, &channel) {
                            channel.send_text(&text).await.map_err(|error| tf("не отправилось: {}", &[&error]))?;
                        }
                    }
                    Some(_) => {}
                    None => return Ok(()),
                },
            }
            if opened && !open {
                open = true;
                let _ = inbox.send(LinkEvent::Open { peer: self.remote.clone() });
                if let Some(on_open) = on_open.take() {
                    on_open();
                }
                waker();
            }
        }
    }

    async fn close(&self) {
        if let Some(channel) = &self.channel {
            let _ = channel.close().await;
        }
        let _ = self.pc.close().await;
    }
}

/// Guest side: creates the channel and offers it to `remote`.
async fn dial(
    remote: String,
    signals_in: UnboundedReceiver<Incoming>,
    signals_out: UnboundedSender<Outgoing>,
    udp: Vec<String>,
    out: UnboundedReceiver<LinkEvent>,
    inbox: &UnboundedSender<LinkEvent>,
    waker: &Waker,
) -> Result<(), String> {
    let (pc, events) = peer_connection(udp).await?;
    let connection_id = format!("dc_{}", random_text(10));
    let mut connection =
        Connection { pc, events, channel: None, remote, connection_id, signals_in, signals_out, early: Vec::new(), described: false };
    let result = async {
        let channel = connection.pc.create_data_channel(&connection.connection_id, None).await.map_err(|error| error.to_string())?;
        connection.channel = Some(channel);
        let offer = connection.pc.create_offer(None).await.map_err(|error| error.to_string())?;
        connection.pc.set_local_description(offer).await.map_err(|error| error.to_string())?;
        let local = connection.pc.local_description().await.ok_or(t("нет описания соединения"))?;
        let payload = json!({
            "sdp": local,
            "type": "data",
            "connectionId": connection.connection_id,
            "label": connection.connection_id,
            "serialization": "json",
            "reliable": true,
        });
        let _ = connection.signals_out.send(("OFFER", connection.remote.clone(), payload));
        connection.run(out, inbox, waker, None).await
    }
    .await;
    connection.close().await;
    result
}

/// Host side: answers `remote`'s offer and hands the link over through `on_open`.
#[allow(clippy::too_many_arguments)]
async fn answer(
    remote: String,
    offer: Value,
    signals_in: UnboundedReceiver<Incoming>,
    signals_out: UnboundedSender<Outgoing>,
    udp: Vec<String>,
    out: UnboundedReceiver<LinkEvent>,
    inbox: &UnboundedSender<LinkEvent>,
    waker: &Waker,
    on_open: Box<dyn FnOnce() + Send>,
) -> Result<(), String> {
    let connection_id = connection_id(&offer).ok_or(t("предложение без connectionId"))?;
    let description = sdp(&offer).ok_or(t("предложение без описания"))?;
    let (pc, events) = peer_connection(udp).await?;
    let mut connection =
        Connection { pc, events, channel: None, remote, connection_id, signals_in, signals_out, early: Vec::new(), described: false };
    let result = async {
        connection.describe(description).await?;
        let reply = connection.pc.create_answer(None).await.map_err(|error| error.to_string())?;
        connection.pc.set_local_description(reply).await.map_err(|error| error.to_string())?;
        let local = connection.pc.local_description().await.ok_or(t("нет описания соединения"))?;
        let payload = json!({"sdp": local, "type": "data", "connectionId": connection.connection_id});
        let _ = connection.signals_out.send(("ANSWER", connection.remote.clone(), payload));
        connection.run(out, inbox, waker, Some(on_open)).await
    }
    .await;
    connection.close().await;
    result
}

/// Spawns the host side of one guest's offer; `events` gets the link once its channel opens.
fn spawn_answer(
    remote: String,
    offer: Value,
    signals_out: UnboundedSender<Outgoing>,
    udp: Vec<String>,
    events: UnboundedSender<RoomEvent>,
    waker: Waker,
) -> UnboundedSender<Incoming> {
    let (signals_tx, signals_in) = unbounded_channel();
    let (out_tx, out) = unbounded_channel();
    let (inbox, in_rx) = unbounded_channel();
    tokio::spawn(async move {
        let link = Link::new(out_tx, in_rx);
        let room = events.clone();
        let on_open = Box::new(move || {
            let _ = room.send(RoomEvent::Guest(link));
        });
        let result = answer(remote, offer, signals_in, signals_out, udp, out, &inbox, &waker, on_open).await;
        let _ = inbox.send(LinkEvent::Closed(result.err()));
        waker();
    });
    signals_tx
}

/// Moves messages between one registered peer id and the connections that use it.
async fn host_room(id: String, events: UnboundedSender<RoomEvent>, waker: Waker) {
    let mut signal = match Signal::open(&id).await {
        Ok(signal) => signal,
        Err(None) => {
            let _ = events.send(RoomEvent::Taken);
            return waker();
        }
        Err(Some(reason)) => {
            let _ = events.send(RoomEvent::Failed(reason));
            return waker();
        }
    };
    let _ = events.send(RoomEvent::Open);
    waker();
    let (signals_out, mut outgoing) = unbounded_channel::<Outgoing>();
    // The negotiations under way, by connection id: who and where their signals go.
    let mut guests: HashMap<String, (String, UnboundedSender<Incoming>)> = HashMap::new();
    let mut heartbeat = tokio::time::interval(HEARTBEAT);
    let failure = loop {
        guests.retain(|_, (_, signals)| !signals.is_closed());
        tokio::select! {
            _ = events.closed() => break None,
            incoming = signal.recv() => match incoming {
                None => break Some(t("сервер связи закрыл соединение").to_owned()),
                Some(Incoming::Error(reason)) => break Some(reason),
                Some(Incoming::Offer { src, payload }) => {
                    if let Some(id) = connection_id(&payload).filter(|id| !guests.contains_key(id))
                        && guests.len() < MAX_PENDING
                    {
                        let signals = spawn_answer(src.clone(), payload, signals_out.clone(), local_addrs(), events.clone(), waker.clone());
                        guests.insert(id, (src, signals));
                    }
                }
                Some(Incoming::Candidate { src, payload }) => {
                    if let Some((owner, signals)) = connection_id(&payload).and_then(|id| guests.get(&id))
                        && *owner == src
                    {
                        let _ = signals.send(Incoming::Candidate { src, payload });
                    }
                }
                Some(incoming @ (Incoming::Leave { .. } | Incoming::Expire { .. })) => {
                    let src = incoming.src().unwrap_or_default().to_owned();
                    for (owner, signals) in guests.values() {
                        if *owner == src {
                            let _ = signals.send(match &incoming {
                                Incoming::Leave { .. } => Incoming::Leave { src: src.clone() },
                                _ => Incoming::Expire { src: src.clone() },
                            });
                        }
                    }
                }
                Some(_) => {}
            },
            Some(message) = outgoing.recv() => {
                if signal.send(message).await.is_err() {
                    break Some(t("сервер связи недоступен").into());
                }
            }
            _ = heartbeat.tick() => {
                if signal.heartbeat().await.is_err() {
                    break Some(t("сервер связи недоступен").into());
                }
            }
        }
        if signal.ws.flush().await.is_err() {
            break Some(t("сервер связи недоступен").into());
        }
    };
    if let Some(reason) = failure {
        let _ = events.send(RoomEvent::Failed(reason));
        waker();
    }
}

/// The guest's own signalling: one peer id, one connection.
async fn guest_signal(mut signal: Signal, mut outgoing: UnboundedReceiver<Outgoing>, incoming: UnboundedSender<Incoming>, remote: String) {
    let mut heartbeat = tokio::time::interval(HEARTBEAT);
    loop {
        tokio::select! {
            _ = incoming.closed() => break,
            message = signal.recv() => match message {
                None => break,
                Some(message) if message.src().is_none_or(|src| src == remote) => {
                    let error = matches!(message, Incoming::Error(_));
                    let _ = incoming.send(message);
                    if error {
                        break;
                    }
                }
                Some(_) => {}
            },
            Some(message) = outgoing.recv() => {
                if signal.send(message).await.is_err() {
                    break;
                }
            }
            _ = heartbeat.tick() => {
                if signal.heartbeat().await.is_err() {
                    break;
                }
            }
        }
        if signal.ws.flush().await.is_err() {
            break;
        }
    }
}

async fn join_room(remote: String, out: UnboundedReceiver<LinkEvent>, inbox: &UnboundedSender<LinkEvent>, waker: &Waker) -> Result<(), String> {
    let id = format!("{PREFIX}g-{}", random_text(12));
    let signal = Signal::open(&id).await.map_err(|reason| reason.unwrap_or_else(|| t("id занят").into()))?;
    let (signals_out, outgoing) = unbounded_channel();
    let (incoming, signals_in) = unbounded_channel();
    tokio::spawn(guest_signal(signal, outgoing, incoming, remote.clone()));
    dial(remote, signals_in, signals_out, local_addrs(), out, inbox, waker).await
}

/// WebRTC through the PeerJS cloud server.
pub struct PeerJs;

impl Network for PeerJs {
    fn host(&self, code: &str, waker: Waker) -> Room {
        let (events, receiver) = unbounded_channel();
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => {
                runtime.spawn(host_room(host_id(code), events, waker));
            }
            Err(_) => {
                let _ = events.send(RoomEvent::Failed(t("нет среды выполнения").into()));
            }
        }
        Room::new(receiver)
    }

    fn join(&self, code: &str, waker: Waker) -> Link {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else { return Link::failed(t("нет среды выполнения")) };
        let (out_tx, out) = unbounded_channel();
        let (inbox, in_rx) = unbounded_channel();
        let remote = host_id(code);
        runtime.spawn(async move {
            let result = join_room(remote, out, &inbox, &waker).await;
            let _ = inbox.send(LinkEvent::Closed(result.err()));
            waker();
        });
        Link::new(out_tx, in_rx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn next(link: &mut Link) -> LinkEvent {
        loop {
            if let Some(event) = link.next() {
                return event;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    #[test]
    fn signalling_messages_are_parsed_and_checked() {
        let offer = r#"{"type":"OFFER","src":"juniper-lt-g-abc","dst":"juniper-lt-k7qm2x","payload":{"connectionId":"dc_1","sdp":{"type":"offer","sdp":"v=0"}}}"#;
        let Incoming::Offer { src, payload } = parse_signal(offer) else { panic!() };
        assert_eq!(src, "juniper-lt-g-abc");
        assert_eq!(connection_id(&payload).as_deref(), Some("dc_1"));
        assert_eq!(sdp(&payload).unwrap().sdp, "v=0");
        assert_eq!(parse_signal(r#"{"type":"OPEN"}"#), Incoming::Other);
        assert_eq!(parse_signal(r#"{"type":"HEARTBEAT"}"#), Incoming::Other);
        assert_eq!(parse_signal(r#"{"type":"EXPIRE","src":"juniper-lt-k7qm2x"}"#), Incoming::Expire { src: "juniper-lt-k7qm2x".into() });
        assert_eq!(parse_signal(r#"{"type":"ERROR","payload":{"msg":"Invalid key"}}"#), Incoming::Error("Invalid key".into()));
        assert_eq!(parse_signal("not json"), Incoming::Other);
        // A sender id that is not a PeerJS id, and a payload that is not an object, are dropped.
        assert_eq!(parse_signal(r#"{"type":"OFFER","src":"../x","payload":{}}"#), Incoming::Other);
        let Incoming::Answer { payload, .. } = parse_signal(r#"{"type":"ANSWER","src":"a","payload":"x"}"#) else { panic!() };
        assert!(payload.is_null() && connection_id(&payload).is_none() && sdp(&payload).is_none());

        let huge = json!({"sdp": {"type": "offer", "sdp": "v".repeat(MAX_SDP + 1)}});
        assert!(sdp(&huge).is_none());
        let good = json!({"candidate": {"candidate": "candidate:1 1 udp 1 192.0.2.1 5000 typ host", "sdpMid": "0", "sdpMLineIndex": 0}});
        assert_eq!(candidate(&good).unwrap().sdp_mline_index, Some(0));
        let long = json!({"candidate": {"candidate": "c".repeat(MAX_CANDIDATE + 1)}});
        assert!(candidate(&long).is_none());
        assert!(!valid_id("a b") && !valid_id("") && valid_id(&host_id("K7QM2X")));
        assert_eq!(host_id("K7QM2X"), "juniper-lt-k7qm2x");
    }

    /// Two real WebRTC peers in this process, on the loopback interface, with a relay standing
    /// in for the PeerJS server: the offer, the answer, trickled candidates and the data channel
    /// both ways. No network beyond 127.0.0.1.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn two_peers_open_a_data_channel_over_loopback() {
        let loopback = || vec!["127.0.0.1:0".to_owned()];
        let waker: Waker = Arc::new(|| {});
        let (guest_out, mut from_guest) = unbounded_channel::<Outgoing>();
        let (host_out, mut from_host) = unbounded_channel::<Outgoing>();
        let (to_guest, guest_signals) = unbounded_channel::<Incoming>();
        let (room_events, mut room) = unbounded_channel::<RoomEvent>();

        // The guest dials.
        let (guest_link_tx, guest_link_out) = unbounded_channel();
        let (guest_inbox, guest_inbox_rx) = unbounded_channel();
        let mut guest = Link::new(guest_link_tx, guest_inbox_rx);
        let dial_waker = waker.clone();
        tokio::spawn(async move {
            let result = dial("host".into(), guest_signals, guest_out, loopback(), guest_link_out, &guest_inbox, &dial_waker).await;
            let _ = guest_inbox.send(LinkEvent::Closed(result.err()));
        });

        // The relay: the guest's first message is the offer; the rest go where they are addressed.
        let relay_waker = waker.clone();
        tokio::spawn(async move {
            let mut host_signals: Option<UnboundedSender<Incoming>> = None;
            loop {
                tokio::select! {
                    Some((kind, _, payload)) = from_guest.recv() => match kind {
                        "OFFER" => host_signals = Some(spawn_answer("guest".into(), payload, host_out.clone(), loopback(), room_events.clone(), relay_waker.clone())),
                        _ => if let Some(signals) = &host_signals { let _ = signals.send(Incoming::Candidate { src: "guest".into(), payload }); },
                    },
                    Some((kind, _, payload)) = from_host.recv() => {
                        let _ = to_guest.send(if kind == "ANSWER" { Incoming::Answer { src: "host".into(), payload } } else { Incoming::Candidate { src: "host".into(), payload } });
                    }
                    else => break,
                }
            }
        });

        let wait = Duration::from_secs(20);
        let mut host = match tokio::time::timeout(wait, room.recv()).await.expect("the host gets the guest").unwrap() {
            RoomEvent::Guest(link) => link,
            other => panic!("{other:?}"),
        };
        assert!(matches!(tokio::time::timeout(wait, next(&mut host)).await.unwrap(), LinkEvent::Open { peer } if peer == "guest"));
        assert!(matches!(tokio::time::timeout(wait, next(&mut guest)).await.unwrap(), LinkEvent::Open { peer } if peer == "host"));
        let _ = guest.out.send(LinkEvent::Message("от гостя".into()));
        assert!(matches!(tokio::time::timeout(wait, next(&mut host)).await.unwrap(), LinkEvent::Message(text) if text == "от гостя"));
        let _ = host.out.send(LinkEvent::Message("от хоста".into()));
        assert!(matches!(tokio::time::timeout(wait, next(&mut guest)).await.unwrap(), LinkEvent::Message(text) if text == "от хоста"));
        // Dropping the host's link closes the channel for the guest.
        drop(host);
        assert!(matches!(tokio::time::timeout(wait, next(&mut guest)).await.unwrap(), LinkEvent::Closed(_)));
    }
}
