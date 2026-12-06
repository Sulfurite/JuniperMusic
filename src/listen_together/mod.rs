//! Listen Together: one host and one guest hear the same Apple Music song at the same moment.
//! A port of olevo's Cider plugin (https://github.com/olevo/listen-together): a room code,
//! play/pause/seek/skip in real time, drift correction, gapless track following, an optional
//! shared queue and the host's say over whether the guest may control playback.
//!
//! Like the original, peers talk over a WebRTC data channel and find each other through the
//! public PeerJS server, so no server of our own is needed ([`peer`], built with `blitz-ui`).
//! What they say is [`protocol`]; what they do about it is [`session`]. [`Service`] ties a
//! session to a [`Network`] and keeps the room through reconnects; the network is a trait so
//! the whole thing runs in tests over [`MemoryNetwork`].

#[cfg(feature = "blitz-ui")]
mod peer;
pub mod protocol;
pub mod session;
#[cfg(feature = "blitz-ui")]
mod ws;

pub use protocol::{Permissions, Song};
pub use session::{Command, Local, Role};

use crate::i18n::{t, tf};
use protocol::{ByeReason, Message, RateLimit};
use session::{Closed, Session};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, error::TryRecvError, unbounded_channel};

/// Called by the network when something arrived, so the app polls without waiting for its tick.
pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// The characters of a room code: no 0/O or 1/I to mix up when it is read out.
const CODE_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
pub const CODE_LENGTH: usize = 6;
/// Reconnection attempts of a guest that lost its host, and the waits before them.
const RETRIES: [u64; 5] = [1_000, 2_000, 4_000, 8_000, 15_000];
/// Fresh codes tried when the server says one is taken.
const CODE_TRIES: u32 = 5;
/// Malformed messages after which the peer is dropped.
const INVALID_LIMIT: u32 = 20;

/// What happens on a data channel, as the network reports it.
#[derive(Debug)]
pub enum LinkEvent {
    /// The channel is open; `peer` names the other side.
    Open { peer: String },
    Message(String),
    /// The channel is gone, with the reason when there is one.
    Closed(Option<String>),
}

/// One data channel. Dropping it closes the channel.
pub struct Link {
    out: UnboundedSender<LinkEvent>,
    inbox: UnboundedReceiver<LinkEvent>,
    closed: bool,
}

impl Link {
    /// `out` takes the messages to send (as [`LinkEvent::Message`]); `inbox` gives what happens.
    pub fn new(out: UnboundedSender<LinkEvent>, inbox: UnboundedReceiver<LinkEvent>) -> Self {
        Self { out, inbox, closed: false }
    }

    /// A link that failed before it opened.
    pub fn failed(reason: &str) -> Self {
        let (out, _) = unbounded_channel();
        let (tx, inbox) = unbounded_channel();
        let _ = tx.send(LinkEvent::Closed(Some(reason.to_owned())));
        Self::new(out, inbox)
    }

    fn send(&self, message: &Message) {
        let _ = self.out.send(LinkEvent::Message(protocol::encode(message)));
    }

    fn next(&mut self) -> Option<LinkEvent> {
        if self.closed {
            return None;
        }
        match self.inbox.try_recv() {
            Ok(event) => Some(event),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.closed = true;
                Some(LinkEvent::Closed(None))
            }
        }
    }
}

/// Two links joined back to back, as if a channel had opened between `a` and `b`.
#[cfg(test)]
pub fn memory_pair(a: &str, b: &str) -> (Link, Link) {
    let (to_a, a_inbox) = unbounded_channel();
    let (to_b, b_inbox) = unbounded_channel();
    let _ = to_a.send(LinkEvent::Open { peer: b.into() });
    let _ = to_b.send(LinkEvent::Open { peer: a.into() });
    (Link::new(to_b, a_inbox), Link::new(to_a, b_inbox))
}

/// What happens to a room the host opened.
#[derive(Debug)]
pub enum RoomEvent {
    /// The signalling server registered the room's code.
    Open,
    /// Someone else holds the code.
    Taken,
    /// The signalling connection failed or dropped.
    Failed(String),
    /// A guest opened a channel.
    Guest(Link),
}

impl std::fmt::Debug for Link {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Link")
    }
}

/// An open room. Dropping it closes the room (the channels already open stay).
pub struct Room {
    events: UnboundedReceiver<RoomEvent>,
}

impl Room {
    pub fn new(events: UnboundedReceiver<RoomEvent>) -> Self {
        Self { events }
    }
}

/// How peers find each other.
pub trait Network: Send {
    /// Opens a room under `code` and reports the guests that come in.
    fn host(&self, code: &str, waker: Waker) -> Room;
    /// Opens a channel to the room under `code`.
    fn join(&self, code: &str, waker: Waker) -> Link;
}

/// A network inside the process, for tests: rooms are a map, channels are [`memory_pair`]s.
#[cfg(test)]
#[derive(Clone, Default)]
pub struct MemoryNetwork {
    rooms: Arc<Mutex<HashMap<String, UnboundedSender<RoomEvent>>>>,
    /// Every channel opened, to cut them all at once.
    channels: Arc<Mutex<Vec<(UnboundedSender<LinkEvent>, UnboundedSender<LinkEvent>)>>>,
}

#[cfg(test)]
impl MemoryNetwork {
    /// Drops every open channel without a goodbye, as a network failure would.
    pub fn cut(&self) {
        for (a, b) in self.channels.lock().unwrap().drain(..) {
            let _ = a.send(LinkEvent::Closed(Some("cut".into())));
            let _ = b.send(LinkEvent::Closed(Some("cut".into())));
        }
    }

    /// Closes a room's signalling, as a server failure would.
    pub fn fail_room(&self, code: &str) {
        if let Some(room) = self.rooms.lock().unwrap().remove(code) {
            let _ = room.send(RoomEvent::Failed("signalling lost".into()));
        }
    }

    /// Takes `code` as some other client would.
    pub fn squat(&self, code: &str) -> UnboundedReceiver<RoomEvent> {
        let (tx, rx) = unbounded_channel();
        self.rooms.lock().unwrap().insert(code.into(), tx);
        rx
    }
}

#[cfg(test)]
impl Network for MemoryNetwork {
    fn host(&self, code: &str, _waker: Waker) -> Room {
        let (tx, rx) = unbounded_channel();
        let mut rooms = self.rooms.lock().unwrap();
        if rooms.get(code).is_some_and(|room| !room.is_closed()) {
            let _ = tx.send(RoomEvent::Taken);
        } else {
            let _ = tx.send(RoomEvent::Open);
            rooms.insert(code.into(), tx);
        }
        Room::new(rx)
    }

    fn join(&self, code: &str, _waker: Waker) -> Link {
        let rooms = self.rooms.lock().unwrap();
        let Some(room) = rooms.get(code).filter(|room| !room.is_closed()) else {
            return Link::failed(t("Комната не найдена."));
        };
        let (host, guest) = memory_pair(&format!("guest-{code}"), &format!("host-{code}"));
        self.channels.lock().unwrap().push((host.out.clone(), guest.out.clone()));
        let _ = room.send(RoomEvent::Guest(host));
        guest
    }
}

/// A network that is not there: the WebView build has no WebRTC.
#[cfg_attr(feature = "blitz-ui", allow(dead_code))]
pub struct Unavailable;

impl Network for Unavailable {
    fn host(&self, _code: &str, _waker: Waker) -> Room {
        let (tx, rx) = unbounded_channel();
        let _ = tx.send(RoomEvent::Failed(t("В этой сборке Juniper нет WebRTC.").into()));
        Room::new(rx)
    }

    fn join(&self, _code: &str, _waker: Waker) -> Link {
        Link::failed(t("В этой сборке Juniper нет WebRTC."))
    }
}

/// The network the app uses: WebRTC over the PeerJS server where it is built in.
pub fn default_network() -> Box<dyn Network> {
    #[cfg(feature = "blitz-ui")]
    return Box::new(peer::PeerJs);
    #[cfg(not(feature = "blitz-ui"))]
    Box::new(Unavailable)
}

/// A new room code.
pub fn new_code() -> String {
    use rand::Rng;
    let mut rng = rand::rng();
    (0..CODE_LENGTH).map(|_| CODE_ALPHABET[rng.random_range(0..CODE_ALPHABET.len())] as char).collect()
}

/// A code as typed: any case, spaces and dashes allowed. `None` when it cannot be a code.
pub fn normalize_code(text: &str) -> Option<String> {
    let code = text.chars().filter(|c| !c.is_whitespace() && *c != '-').map(|c| c.to_ascii_uppercase()).collect::<String>();
    (code.len() == CODE_LENGTH && code.bytes().all(|byte| CODE_ALPHABET.contains(&byte))).then_some(code)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Off,
    /// Host: the room is being registered.
    Opening,
    /// Host: the room is open and waits for a guest.
    Waiting,
    /// Guest: connecting to the room.
    Joining,
    Connected,
    /// The channel dropped; trying again.
    Reconnecting { attempt: u32 },
    Failed(String),
}

/// What [`Service::poll`] asks of the app.
#[derive(Debug, Default)]
pub struct Poll {
    pub commands: Vec<Command>,
    /// Something the page shows changed.
    pub changed: bool,
}

/// What the page shows, to tell when it changed.
#[derive(Clone, Debug, PartialEq)]
struct Shown {
    status: Status,
    peer: Option<String>,
    drift: Option<i64>,
    rtt: Option<u64>,
    permissions: Permissions,
}

/// The listen-together service of the app: at most one room, as host or guest.
pub struct Service {
    network: Box<dyn Network>,
    waker: Waker,
    name: String,
    role: Option<Role>,
    code: Option<String>,
    room: Option<Room>,
    link: Option<Link>,
    session: Option<Session>,
    status: Status,
    /// The host's choice; the guest's copy of it.
    permissions: Permissions,
    /// Reconnection attempts so far.
    attempts: u32,
    retry_at: Option<u64>,
    /// Codes tried for this room.
    codes_tried: u32,
    /// A guest was connected at some point (host), or the host was (guest).
    was_connected: bool,
    limiter: RateLimit,
    invalid: u32,
}

impl Service {
    pub fn new(network: Box<dyn Network>, name: &str) -> Self {
        Self {
            network,
            waker: Arc::new(|| {}),
            name: name.into(),
            role: None,
            code: None,
            room: None,
            link: None,
            session: None,
            status: Status::Off,
            permissions: Permissions::default(),
            attempts: 0,
            retry_at: None,
            codes_tried: 0,
            was_connected: false,
            limiter: RateLimit::default(),
            invalid: 0,
        }
    }

    pub fn set_waker(&mut self, waker: Waker) {
        self.waker = waker;
    }

    pub fn status(&self) -> &Status {
        &self.status
    }

    pub fn role(&self) -> Option<Role> {
        self.role
    }

    pub fn code(&self) -> Option<&str> {
        self.code.as_deref()
    }

    /// Whether a room is open or being joined.
    pub fn active(&self) -> bool {
        self.role.is_some()
    }

    /// The name of the other side once the handshake is done.
    pub fn peer(&self) -> Option<&str> {
        self.session.as_ref().filter(|session| session.live()).and_then(Session::peer_name)
    }

    pub fn drift(&self) -> Option<i64> {
        self.session.as_ref().and_then(Session::drift)
    }

    pub fn rtt(&self) -> Option<u64> {
        self.session.as_ref().and_then(Session::rtt)
    }

    pub fn permissions(&self) -> Permissions {
        self.session.as_ref().map_or(self.permissions, Session::permissions)
    }

    fn shown(&self) -> Shown {
        Shown {
            status: self.status.clone(),
            peer: self.peer().map(str::to_owned),
            // Tenths of a second are enough for the page.
            drift: self.drift().map(|drift| drift / 100),
            rtt: self.rtt().map(|rtt| rtt / 10),
            permissions: self.permissions(),
        }
    }

    fn reset(&mut self) {
        self.room = None;
        self.link = None;
        self.session = None;
        self.retry_at = None;
        self.attempts = 0;
        self.codes_tried = 0;
        self.was_connected = false;
        self.limiter = RateLimit::default();
        self.invalid = 0;
    }

    /// Opens a room as host under a new code.
    pub fn create_room(&mut self) -> Vec<Command> {
        let commands = self.disconnect();
        let code = new_code();
        self.role = Some(Role::Host);
        self.room = Some(self.network.host(&code, self.waker.clone()));
        self.code = Some(code);
        self.codes_tried = 1;
        self.status = Status::Opening;
        commands
    }

    /// Joins the room under `code` as guest.
    pub fn join(&mut self, code: &str) -> Result<Vec<Command>, &'static str> {
        let code = normalize_code(code).ok_or(t("Код комнаты — 6 букв и цифр."))?;
        let commands = self.disconnect();
        self.role = Some(Role::Guest);
        self.link = Some(self.network.join(&code, self.waker.clone()));
        self.code = Some(code);
        self.status = Status::Joining;
        Ok(commands)
    }

    /// Ends the session and closes the room. What the guest's queue was is given back.
    pub fn disconnect(&mut self) -> Vec<Command> {
        if let (Some(link), Some(session)) = (&self.link, &self.session)
            && session.live()
        {
            link.send(&Message::Bye { reason: ByeReason::Leaving });
        }
        let commands = if self.role == Some(Role::Guest) { vec![Command::OwnQueue] } else { Vec::new() };
        self.reset();
        self.role = None;
        self.code = None;
        self.status = Status::Off;
        commands
    }

    /// The host decides what the guest may do.
    pub fn set_permissions(&mut self, permissions: Permissions) {
        if self.role == Some(Role::Guest) {
            return;
        }
        self.permissions = permissions;
        if let Some(session) = &mut self.session {
            let out = session.set_permissions(permissions);
            if let Some(link) = &self.link {
                out.send.iter().for_each(|message| link.send(message));
            }
        }
    }

    /// Handles what arrived, keeps the session in step with `local` and tells the app what to do.
    pub fn poll(&mut self, now: u64, local: &Local) -> Poll {
        let before = self.shown();
        let mut poll = Poll::default();
        if self.role.is_none() {
            return poll;
        }
        self.poll_room(now, &mut poll);
        if self.retry_at.is_some_and(|at| now >= at) {
            self.retry_at = None;
            self.retry();
        }
        while let Some(event) = self.link.as_mut().and_then(Link::next) {
            self.link_event(event, now, local, &mut poll);
        }
        if let Some(session) = &mut self.session {
            let out = session.tick(now, local);
            self.apply(out, now, &mut poll);
        }
        poll.changed |= before != self.shown();
        poll
    }

    fn retry(&mut self) {
        let Some(code) = self.code.clone() else { return };
        match self.role {
            Some(Role::Host) => self.room = Some(self.network.host(&code, self.waker.clone())),
            Some(Role::Guest) => self.link = Some(self.network.join(&code, self.waker.clone())),
            None => {}
        }
    }

    fn schedule_retry(&mut self, now: u64) -> bool {
        let Some(wait) = RETRIES.get(self.attempts as usize) else { return false };
        self.attempts += 1;
        self.retry_at = Some(now + wait);
        true
    }

    fn poll_room(&mut self, now: u64, poll: &mut Poll) {
        let mut events = Vec::new();
        if let Some(room) = &mut self.room {
            loop {
                match room.events.try_recv() {
                    Ok(event) => events.push(event),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        if !events.iter().any(|event| matches!(event, RoomEvent::Failed(_) | RoomEvent::Taken)) {
                            events.push(RoomEvent::Failed(t("сервер связи недоступен").into()));
                        }
                        break;
                    }
                }
            }
        }
        for event in events {
            match event {
                RoomEvent::Open => {
                    self.attempts = 0;
                    if self.session.is_none() {
                        self.status = Status::Waiting;
                    }
                }
                RoomEvent::Taken if !self.was_connected && self.codes_tried < CODE_TRIES => {
                    // Someone else has the code: take another before anyone was told this one.
                    let code = new_code();
                    self.codes_tried += 1;
                    self.room = Some(self.network.host(&code, self.waker.clone()));
                    self.code = Some(code);
                }
                RoomEvent::Taken | RoomEvent::Failed(_) => {
                    let reason = match event {
                        RoomEvent::Failed(reason) => reason,
                        _ => t("код комнаты занят").into(),
                    };
                    self.room = None;
                    if self.schedule_retry(now) {
                        if self.status != Status::Connected {
                            self.status = Status::Reconnecting { attempt: self.attempts };
                        }
                    } else if self.status != Status::Connected {
                        self.reset();
                        self.status = Status::Failed(tf("Не удалось открыть комнату: {}", &[&reason]));
                        self.role = None;
                        self.code = None;
                        poll.commands.push(Command::Notice(t("Не удалось открыть комнату.")));
                    }
                }
                RoomEvent::Guest(link) => {
                    if self.session.as_ref().is_some_and(Session::live) {
                        link.send(&Message::Bye { reason: ByeReason::RoomFull });
                    } else {
                        self.link = Some(link);
                        self.session = None;
                        self.limiter = RateLimit::default();
                        self.invalid = 0;
                    }
                }
            }
        }
    }

    fn link_event(&mut self, event: LinkEvent, now: u64, local: &Local, poll: &mut Poll) {
        match event {
            LinkEvent::Open { .. } => {
                let Some(role) = self.role else { return };
                let mut session = Session::new(role, &self.name, self.permissions, now);
                let out = session.start(now);
                self.session = Some(session);
                self.apply(out, now, poll);
            }
            LinkEvent::Message(text) => {
                if !self.limiter.allow(now) {
                    if self.limiter.flooding() {
                        self.drop_peer(ByeReason::Protocol, now, poll);
                    }
                    return;
                }
                let Some(session) = &mut self.session else { return };
                match protocol::decode(&text) {
                    Ok(message) => {
                        let out = session.receive(message, now, local);
                        let live = session.live();
                        self.apply(out, now, poll);
                        if live && self.session.is_some() && self.status != Status::Connected {
                            self.status = Status::Connected;
                            self.was_connected = true;
                            self.attempts = 0;
                            poll.commands.push(Command::Notice(match self.role {
                                Some(Role::Host) => t("Гость подключился к комнате."),
                                _ => t("Вы слушаете вместе с хостом."),
                            }));
                        }
                    }
                    Err(_) => {
                        self.invalid += 1;
                        if self.invalid > INVALID_LIMIT {
                            self.drop_peer(ByeReason::Protocol, now, poll);
                        }
                    }
                }
            }
            LinkEvent::Closed(reason) => self.lost(reason, now, poll),
        }
    }

    fn drop_peer(&mut self, reason: ByeReason, now: u64, poll: &mut Poll) {
        if let Some(link) = &self.link {
            link.send(&Message::Bye { reason });
        }
        self.lost(Some(t("протокол нарушен").into()), now, poll);
    }

    fn apply(&mut self, out: session::Output, now: u64, poll: &mut Poll) {
        if let Some(link) = &self.link {
            out.send.iter().for_each(|message| link.send(message));
        }
        poll.commands.extend(out.commands);
        match out.closed {
            None => {}
            Some(Closed::Bye(ByeReason::Leaving)) => match self.role {
                Some(Role::Host) => self.lost(None, now, poll),
                _ => {
                    poll.commands.extend(self.disconnect());
                    poll.commands.push(Command::Notice(t("Хост завершил совместное прослушивание.")));
                }
            },
            Some(Closed::Bye(reason @ (ByeReason::RoomFull | ByeReason::Version))) if self.role == Some(Role::Guest) => {
                poll.commands.extend(self.disconnect());
                self.status = Status::Failed(
                    if reason == ByeReason::RoomFull { t("В комнате уже есть гость.") } else { t("У хоста другая версия Juniper.") }.into(),
                );
            }
            Some(Closed::Bye(_)) => self.lost(Some(t("протокол нарушен").into()), now, poll),
            Some(Closed::Timeout) => self.lost(Some(t("собеседник не отвечает").into()), now, poll),
        }
    }

    /// The channel is gone without a goodbye.
    fn lost(&mut self, reason: Option<String>, now: u64, poll: &mut Poll) {
        let was_live = self.session.as_ref().is_some_and(Session::live);
        self.link = None;
        self.session = None;
        match self.role {
            Some(Role::Host) => {
                // The room stays open: the guest may come back.
                if self.status == Status::Connected || matches!(self.status, Status::Reconnecting { .. }) && self.room.is_some() {
                    self.status = Status::Waiting;
                }
                if was_live {
                    poll.commands.push(Command::Notice(t("Гость отключился.")));
                }
            }
            Some(Role::Guest) => {
                if self.was_connected && self.schedule_retry(now) {
                    self.status = Status::Reconnecting { attempt: self.attempts };
                } else {
                    let reason = reason.unwrap_or_else(|| t("соединение закрыто").into());
                    let status = Status::Failed(if was_live || self.was_connected {
                        tf("Связь с хостом потеряна: {}", &[&reason])
                    } else {
                        tf("Не удалось войти в комнату: {}", &[&reason])
                    });
                    poll.commands.extend(self.disconnect());
                    self.status = status;
                }
            }
            None => {}
        }
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.disconnect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::tests::song;

    const T0: u64 = 1_700_000_000_000;

    /// A player that obeys the session's commands, with time that moves only when told.
    #[derive(Default)]
    struct FakePlayer {
        local: Local,
        notices: Vec<&'static str>,
        own_queue: Option<Vec<Song>>,
    }

    impl FakePlayer {
        fn playing(id: &str, position: u64) -> Self {
            Self { local: Local { song: Some(song(id)), position, playing: true, buffering: false, queue: vec![song("90"), song("91")] }, ..Self::default() }
        }

        fn advance(&mut self, ms: u64) {
            if self.local.playing && !self.local.buffering {
                self.local.position += ms;
            }
        }

        fn obey(&mut self, commands: Vec<Command>) {
            for command in commands {
                match command {
                    Command::Play { song, position, playing } => {
                        self.local.song = Some(song);
                        self.local.position = position;
                        self.local.playing = playing;
                    }
                    Command::Seek(position) => self.local.position = position,
                    Command::SetPlaying(playing) => self.local.playing = playing,
                    Command::Next => {
                        if !self.local.queue.is_empty() {
                            self.local.song = Some(self.local.queue.remove(0));
                            self.local.position = 0;
                        }
                    }
                    Command::Previous => self.local.position = 0,
                    Command::ReplaceQueue(songs) => {
                        self.own_queue.get_or_insert_with(|| self.local.queue.clone());
                        self.local.queue = songs;
                    }
                    Command::Upcoming(_) => {}
                    Command::OwnQueue => {
                        if let Some(queue) = self.own_queue.take() {
                            self.local.queue = queue;
                        }
                    }
                    Command::Notice(text) => self.notices.push(text),
                }
            }
        }
    }

    struct World {
        now: u64,
        network: MemoryNetwork,
        host: Service,
        guest: Service,
        host_player: FakePlayer,
        guest_player: FakePlayer,
    }

    impl World {
        fn new() -> Self {
            let network = MemoryNetwork::default();
            Self {
                now: T0,
                host: Service::new(Box::new(network.clone()), "Хост"),
                guest: Service::new(Box::new(network.clone()), "Гость"),
                network,
                host_player: FakePlayer::playing("1", 30_000),
                guest_player: FakePlayer::playing("50", 0),
            }
        }

        /// Moves time on by `ms` in steps of 100 ms, polling both sides at each.
        fn run(&mut self, ms: u64) {
            for _ in 0..ms / 100 {
                self.now += 100;
                self.host_player.advance(100);
                self.guest_player.advance(100);
                let poll = self.host.poll(self.now, &self.host_player.local);
                self.host_player.obey(poll.commands);
                let poll = self.guest.poll(self.now, &self.guest_player.local);
                self.guest_player.obey(poll.commands);
            }
        }

        fn connect(&mut self) {
            self.host.create_room();
            self.run(200);
            assert_eq!(self.host.status(), &Status::Waiting);
            let code = self.host.code().unwrap().to_lowercase();
            self.guest.join(&format!(" {}-{} ", &code[..3], &code[3..])).unwrap();
            self.run(300);
            assert_eq!(self.host.status(), &Status::Connected);
            assert_eq!(self.guest.status(), &Status::Connected);
        }

        fn in_sync(&self) -> bool {
            let (host, guest) = (&self.host_player.local, &self.guest_player.local);
            host.song.as_ref().map(|song| &song.id) == guest.song.as_ref().map(|song| &song.id)
                && host.playing == guest.playing
                && host.position.abs_diff(guest.position) <= session::DRIFT_LIMIT as u64
        }
    }

    #[test]
    fn codes_are_short_unambiguous_and_forgiving_to_type() {
        let code = new_code();
        assert_eq!(code.len(), CODE_LENGTH);
        assert_eq!(normalize_code(&code), Some(code.clone()));
        assert_eq!(normalize_code("ab3-k7qm"), None, "seven characters");
        assert_eq!(normalize_code("ab3 k7"), None, "five characters");
        assert_eq!(normalize_code(" ab3-k7m "), Some("AB3K7M".into()));
        assert_eq!(normalize_code("AB0K7M"), None, "no zero");
        assert_eq!(normalize_code("ABIK7M"), None, "no I");
        assert_eq!(normalize_code("АВСDEF"), None, "Cyrillic look-alikes");
    }

    #[test]
    fn a_guest_joins_by_code_and_plays_what_the_host_plays() {
        let mut world = World::new();
        world.connect();
        assert_eq!(world.host.peer(), Some("Гость"));
        assert_eq!(world.guest.peer(), Some("Хост"));
        assert!(world.in_sync(), "{:?} vs {:?}", world.host_player.local, world.guest_player.local);
        assert!(world.host_player.notices.contains(&"Гость подключился к комнате."));

        // The host skips: the guest follows at once.
        world.host_player.obey(vec![Command::Next]);
        world.run(300);
        assert_eq!(world.guest_player.local.song.as_ref().unwrap().id, "90");
        // The host pauses, then seeks.
        world.host_player.local.playing = false;
        world.run(300);
        assert!(!world.guest_player.local.playing);
        world.host_player.local.playing = true;
        world.host_player.local.position = 120_000;
        world.run(300);
        assert!(world.in_sync(), "{:?} vs {:?}", world.host_player.local, world.guest_player.local);

        // The guest's player drifts 3 s behind: corrected within a cooldown.
        world.run(5_000);
        world.guest_player.local.position -= 3_000;
        world.run(session::CORRECTION_COOLDOWN + 1_000);
        assert!(world.in_sync(), "{:?} vs {:?}", world.host_player.local, world.guest_player.local);
        assert!(world.guest.drift().is_some_and(|drift| drift.abs() <= session::DRIFT_LIMIT));
        assert!(world.host.drift().is_some(), "the guest reports its drift to the host");
    }

    #[test]
    fn the_host_decides_whether_the_guest_controls_playback() {
        let mut world = World::new();
        world.connect();
        world.run(4_000);
        // Not allowed: the guest's pause is undone and it is told why.
        world.guest_player.local.playing = false;
        world.run(1_000);
        assert!(world.guest_player.local.playing && world.host_player.local.playing);
        assert!(world.guest_player.notices.contains(&session::NOT_ALLOWED));

        world.host.set_permissions(Permissions { guest_control: true, shared_queue: false });
        world.run(500);
        assert!(world.guest.permissions().guest_control);
        world.run(4_000);
        world.guest_player.local.playing = false;
        world.run(1_000);
        assert!(!world.host_player.local.playing, "the host paused for the guest");
        // The guest picks a song: the host plays it too.
        world.run(4_000);
        world.guest_player.local.song = Some(song("77"));
        world.guest_player.local.position = 0;
        world.run(1_000);
        assert_eq!(world.host_player.local.song.as_ref().unwrap().id, "77");
        assert!(world.in_sync());
    }

    #[test]
    fn the_shared_queue_is_mirrored_and_given_back() {
        let mut world = World::new();
        world.host.set_permissions(Permissions { guest_control: false, shared_queue: true });
        world.guest_player.local.queue = vec![song("60")];
        world.connect();
        assert_eq!(world.guest_player.local.queue, world.host_player.local.queue);
        world.host_player.local.queue.push(song("92"));
        world.run(300);
        assert_eq!(world.guest_player.local.queue.len(), 3);
        world.host.set_permissions(Permissions::default());
        world.run(300);
        assert_eq!(world.guest_player.local.queue, [song("60")], "the guest's own queue is back");
    }

    #[test]
    fn a_dropped_channel_reconnects_and_a_goodbye_ends_it() {
        let mut world = World::new();
        world.connect();
        world.network.cut();
        world.run(100);
        assert_eq!(world.guest.status(), &Status::Reconnecting { attempt: 1 });
        assert_eq!(world.host.status(), &Status::Waiting, "the room stays open");
        assert!(world.host_player.notices.contains(&"Гость отключился."));
        world.run(1_500);
        assert_eq!(world.guest.status(), &Status::Connected);
        assert_eq!(world.host.status(), &Status::Connected);
        world.run(300);
        assert!(world.in_sync());

        // The signalling drops while the channel stays: the room comes back by itself.
        let code = world.host.code().unwrap().to_owned();
        world.network.fail_room(&code);
        world.run(1_500);
        assert_eq!(world.host.status(), &Status::Connected);
        assert_eq!(world.host.code(), Some(code.as_str()));

        // The host leaves cleanly.
        world.host.disconnect();
        world.run(200);
        assert_eq!(world.guest.status(), &Status::Off);
        assert!(world.guest_player.notices.contains(&"Хост завершил совместное прослушивание."));
        assert!(!world.guest.active());
    }

    #[test]
    fn a_lost_host_is_given_up_after_the_retries() {
        let mut world = World::new();
        world.connect();
        world.host.disconnect();
        // The goodbye never arrives: the channel just goes away.
        let mut guest = std::mem::replace(&mut world.guest, Service::new(Box::new(Unavailable), "x"));
        guest.link = Some(Link::failed("сеть"));
        let mut now = world.now;
        for _ in 0..400 {
            now += 100;
            guest.poll(now, &Local::default());
        }
        assert!(matches!(guest.status(), Status::Failed(reason) if reason.starts_with("Связь с хостом потеряна")), "{:?}", guest.status());
    }

    #[test]
    fn a_second_guest_and_a_wrong_code_are_refused() {
        let mut world = World::new();
        world.connect();
        let mut third = Service::new(Box::new(world.network.clone()), "Третий");
        third.join(world.host.code().unwrap()).unwrap();
        for step in 1..=5 {
            third.poll(world.now + step * 100, &Local::default());
            world.run(100);
        }
        assert_eq!(third.status(), &Status::Failed("В комнате уже есть гость.".into()));
        assert_eq!(world.guest.status(), &Status::Connected, "the first guest stays");

        let mut lost = Service::new(Box::new(world.network.clone()), "Чужой");
        assert!(lost.join("0O1I").is_err());
        lost.join("ZZZZZZ").unwrap();
        lost.poll(world.now, &Local::default());
        assert!(matches!(lost.status(), Status::Failed(reason) if reason.contains("Комната не найдена")), "{:?}", lost.status());
    }

    #[test]
    fn a_taken_code_is_replaced_before_anyone_sees_it() {
        let network = MemoryNetwork::default();
        let mut host = Service::new(Box::new(network.clone()), "Хост");
        host.create_room();
        let first = host.code().unwrap().to_owned();
        host.disconnect();
        // Another client holds the next codes: squat on whatever the host picks.
        let _held = network.squat(&first);
        host.role = Some(Role::Host);
        host.code = Some(first.clone());
        host.room = Some(network.host(&first, Arc::new(|| {})));
        host.codes_tried = 1;
        host.status = Status::Opening;
        host.poll(T0, &Local::default());
        host.poll(T0 + 100, &Local::default());
        assert_ne!(host.code(), Some(first.as_str()));
        assert_eq!(host.status(), &Status::Waiting);
    }

    #[test]
    fn a_flooding_or_garbage_spewing_peer_is_dropped() {
        let network = MemoryNetwork::default();
        let mut host = Service::new(Box::new(network.clone()), "Хост");
        host.create_room();
        host.poll(T0, &Local::default());
        let mut guest = network.join(host.code().unwrap(), Arc::new(|| {}));
        assert!(matches!(guest.next(), Some(LinkEvent::Open { .. })));
        guest.send(&Message::Hello { v: protocol::VERSION, name: "Гость".into() });
        host.poll(T0 + 10, &Local::default());
        assert_eq!(host.status(), &Status::Connected);
        for _ in 0..INVALID_LIMIT + 1 {
            let _ = guest.out.send(LinkEvent::Message("{\"t\":\"nonsense\"}".into()));
        }
        host.poll(T0 + 20_000, &Local::default());
        assert_eq!(host.status(), &Status::Waiting, "dropped, the room stays open");
        let mut saw_bye = false;
        while let Some(event) = guest.next() {
            if let LinkEvent::Message(text) = event {
                saw_bye |= protocol::decode(&text) == Ok(Message::Bye { reason: ByeReason::Protocol });
            }
        }
        assert!(saw_bye);

        // A flood: past the burst, messages are dropped, and then the peer.
        let guest = network.join(host.code().unwrap(), Arc::new(|| {}));
        guest.send(&Message::Hello { v: protocol::VERSION, name: "Гость".into() });
        host.poll(T0 + 30_000, &Local::default());
        assert_eq!(host.status(), &Status::Connected);
        for id in 0..(RateLimit::FLOOD + RateLimit::BURST as u32 + 10) {
            guest.send(&Message::Ping { id, sent: T0, drift: None });
        }
        host.poll(T0 + 30_001, &Local::default());
        assert_eq!(host.status(), &Status::Waiting);
    }
}
