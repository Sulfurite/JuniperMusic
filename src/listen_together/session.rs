//! One host–guest session as a state machine with no network and no player: it is fed the
//! messages that arrive, the local player's state and the time, and answers with messages to
//! send and commands for the local player. Times are milliseconds since 1970 on the local clock.
//!
//! The host tells; the guest follows. The host sends its state every [`STATE_INTERVAL`] and at
//! once when the song, play/pause or position changes. The guest measures the clock offset to
//! the host with ping/pong (the sample with the shortest round trip wins), extrapolates the
//! host's position to now, and seeks when it is more than [`DRIFT_LIMIT`] off; smaller drift is
//! left alone, so playback never stutters for nothing. What the guest's user does to its own
//! player is sent to the host as a request when the host allows it, and undone otherwise.

use super::protocol::{ByeReason, ControlAction, Message, Permissions, Song, VERSION};
use std::collections::VecDeque;

/// Drift the guest tolerates before it seeks.
pub const DRIFT_LIMIT: i64 = 1_500;
/// The least time between two drift corrections.
pub const CORRECTION_COOLDOWN: u64 = 4_000;
/// How often the host sends its whole state.
pub const STATE_INTERVAL: u64 = 2_000;
/// How often the guest measures the clock offset.
pub const PING_INTERVAL: u64 = 3_000;
/// Silence after which the peer counts as gone.
pub const PEER_TIMEOUT: u64 = 15_000;
/// A jump in position larger than this, beyond the time that passed, is a seek.
pub const SEEK_JUMP: u64 = 2_500;
/// After the session moved the guest's player (or the guest asked the host to), the player's
/// own changes are not taken for the user's for this long.
pub const QUIET: u64 = 3_000;
/// A song this close to its end that gives way to another ended on its own.
pub const NEAR_END: u64 = 4_000;
/// Clock samples kept.
const SAMPLES: usize = 8;

/// The notice the guest sees when the host does not let it control playback.
pub const NOT_ALLOWED: &str = crate::i18n::n_("Хост не разрешил гостю управлять воспроизведением.");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Host,
    Guest,
}

/// The local player, as the session sees it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Local {
    pub song: Option<Song>,
    pub position: u64,
    /// Playing or about to (buffering).
    pub playing: bool,
    pub buffering: bool,
    /// The songs after the current one.
    pub queue: Vec<Song>,
}

impl Local {
    fn advancing(&self) -> bool {
        self.playing && !self.buffering
    }

    fn song_id(&self) -> Option<&str> {
        self.song.as_ref().map(|song| song.id.as_str())
    }
}

/// What the session asks of the local player.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// Start `song` at `position`, then pause unless `playing`.
    Play { song: Song, position: u64, playing: bool },
    Seek(u64),
    SetPlaying(bool),
    Next,
    Previous,
    /// The shared queue: the guest's upcoming songs become these.
    ReplaceQueue(Vec<Song>),
    /// The host's next song, put first in the guest's queue so the change is gapless.
    Upcoming(Option<Song>),
    /// The queue is no longer shared: the guest gets its own back.
    OwnQueue,
    Notice(&'static str),
}

/// Why the session ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Closed {
    /// The peer said goodbye (or we did, for this reason).
    Bye(ByeReason),
    Timeout,
}

#[derive(Debug, Default, PartialEq)]
pub struct Output {
    pub send: Vec<Message>,
    pub commands: Vec<Command>,
    pub closed: Option<Closed>,
}

/// The host's playback as the guest last heard it, on the host's clock.
#[derive(Clone, Debug, PartialEq)]
struct Remote {
    song: Option<Song>,
    position: u64,
    playing: bool,
    buffering: bool,
    at: u64,
    next: Option<Song>,
}

impl Remote {
    fn position_at(&self, host_now: u64) -> u64 {
        let position = if self.playing && !self.buffering { self.position + host_now.saturating_sub(self.at) } else { self.position };
        match self.song.as_ref().map(|song| song.duration).filter(|duration| *duration > 0) {
            Some(duration) => position.min(duration),
            None => position,
        }
    }
}

/// The offset of the host's clock from the guest's, NTP style.
#[derive(Clone, Debug, Default)]
struct Clock {
    /// (round trip, host − guest) per pong.
    samples: VecDeque<(u64, i64)>,
}

impl Clock {
    fn add(&mut self, sent: u64, at: u64, received: u64) {
        if received < sent {
            return;
        }
        let rtt = received - sent;
        let offset = at as i64 - (sent + rtt / 2) as i64;
        if self.samples.len() == SAMPLES {
            self.samples.pop_front();
        }
        self.samples.push_back((rtt, offset));
    }

    fn best(&self) -> Option<(u64, i64)> {
        self.samples.iter().copied().min_by_key(|(rtt, _)| *rtt)
    }

    fn offset(&self) -> i64 {
        self.best().map_or(0, |(_, offset)| offset)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Follow {
    /// A heartbeat or the guest's own tick: enforce, unless the guest just asked the host for something.
    Heartbeat,
    /// The host changed something.
    Change,
    /// The host jumped.
    Seek,
}

pub struct Session {
    role: Role,
    name: String,
    permissions: Permissions,
    live: bool,
    peer_name: Option<String>,
    opened_at: u64,
    last_heard: u64,
    // Host.
    sent: Option<(Local, u64)>,
    last_state: u64,
    sent_queue: Option<Vec<Song>>,
    peer_drift: Option<i64>,
    // Guest.
    remote: Option<Remote>,
    clock: Clock,
    ping_id: u32,
    last_ping: Option<u64>,
    drift: Option<i64>,
    last_correction: Option<u64>,
    quiet_until: u64,
    control_until: u64,
    last_play: Option<String>,
    hinted: Option<Option<Song>>,
    seen: Option<(Local, u64)>,
}

impl Session {
    /// A session on a channel that just opened at `now`. `name` is what the peer will see.
    pub fn new(role: Role, name: &str, permissions: Permissions, now: u64) -> Self {
        Self {
            role,
            name: name.chars().take(super::protocol::MAX_NAME).collect(),
            permissions,
            live: false,
            peer_name: None,
            opened_at: now,
            last_heard: now,
            sent: None,
            last_state: 0,
            sent_queue: None,
            peer_drift: None,
            remote: None,
            clock: Clock::default(),
            ping_id: 0,
            last_ping: None,
            drift: None,
            last_correction: None,
            quiet_until: 0,
            control_until: 0,
            last_play: None,
            hinted: None,
            seen: None,
        }
    }

    /// The handshake is done.
    pub fn live(&self) -> bool {
        self.live
    }

    pub fn peer_name(&self) -> Option<&str> {
        self.peer_name.as_deref()
    }

    pub fn permissions(&self) -> Permissions {
        self.permissions
    }

    /// How far the guest is from the host, in ms (positive: ahead). The host shows what the guest reports.
    pub fn drift(&self) -> Option<i64> {
        match self.role {
            Role::Host => self.peer_drift,
            Role::Guest => self.drift,
        }
    }

    /// The best round trip to the host (guest only).
    pub fn rtt(&self) -> Option<u64> {
        self.clock.best().map(|(rtt, _)| rtt)
    }

    /// The first messages on a new channel: the guest introduces itself.
    pub fn start(&mut self, now: u64) -> Output {
        let mut out = Output::default();
        if self.role == Role::Guest {
            out.send.push(Message::Hello { v: VERSION, name: self.name.clone() });
            self.ping(now, &mut out);
        }
        out
    }

    /// The host changes what the guest may do.
    pub fn set_permissions(&mut self, permissions: Permissions) -> Output {
        let mut out = Output::default();
        if self.role != Role::Host || permissions == self.permissions {
            return out;
        }
        if permissions.shared_queue && !self.permissions.shared_queue {
            self.sent_queue = None;
        }
        self.permissions = permissions;
        if self.live {
            out.send.push(Message::Permissions { permissions });
        }
        out
    }

    pub fn receive(&mut self, message: Message, now: u64, local: &Local) -> Output {
        let mut out = Output::default();
        self.last_heard = now;
        if let Message::Bye { reason } = message {
            out.closed = Some(Closed::Bye(reason));
            return out;
        }
        match self.role {
            Role::Host => self.host_receive(message, now, local, &mut out),
            Role::Guest => self.guest_receive(message, now, local, &mut out),
        }
        out
    }

    pub fn tick(&mut self, now: u64, local: &Local) -> Output {
        let mut out = Output::default();
        let since = if self.live { self.last_heard } else { self.last_heard.max(self.opened_at) };
        if now.saturating_sub(since) > PEER_TIMEOUT {
            out.closed = Some(Closed::Timeout);
            return out;
        }
        match self.role {
            Role::Host => self.host_tick(now, local, &mut out),
            Role::Guest => self.guest_tick(now, local, &mut out),
        }
        out
    }

    fn refuse(&mut self, reason: ByeReason, out: &mut Output) {
        out.send.push(Message::Bye { reason });
        out.closed = Some(Closed::Bye(reason));
    }

    // Host.

    fn host_receive(&mut self, message: Message, now: u64, local: &Local, out: &mut Output) {
        match message {
            Message::Hello { v, name } => {
                if v != VERSION {
                    return self.refuse(ByeReason::Version, out);
                }
                self.live = true;
                self.peer_name = Some(name);
                out.send.push(Message::Welcome { v: VERSION, name: self.name.clone(), permissions: self.permissions });
                self.sent = None;
                self.sent_queue = None;
                self.host_tick(now, local, out);
            }
            Message::Ping { id, sent, drift } => {
                self.peer_drift = drift;
                out.send.push(Message::Pong { id, sent, at: now });
            }
            Message::Control { action, position, song } if self.live => {
                if !self.permissions.guest_control {
                    out.send.push(Message::Permissions { permissions: self.permissions });
                    return;
                }
                out.commands.push(match action {
                    ControlAction::Play => Command::SetPlaying(true),
                    ControlAction::Pause => Command::SetPlaying(false),
                    ControlAction::Next => Command::Next,
                    ControlAction::Previous => Command::Previous,
                    ControlAction::Seek => Command::Seek(position.unwrap_or_default()),
                    ControlAction::PlaySong => match song {
                        Some(song) => Command::Play { song, position: 0, playing: true },
                        None => return,
                    },
                });
            }
            // The guest's own messages only; anything else is ignored.
            _ => {}
        }
    }

    fn state(local: &Local, now: u64) -> Message {
        Message::State {
            song: local.song.clone(),
            position: local.position,
            playing: local.playing,
            buffering: local.buffering,
            at: now,
            next: local.queue.first().cloned(),
        }
    }

    fn host_tick(&mut self, now: u64, local: &Local, out: &mut Output) {
        if !self.live {
            return;
        }
        let message = match &self.sent {
            None => Some(match &local.song {
                Some(song) => Message::TrackChange {
                    song: song.clone(),
                    position: local.position,
                    playing: local.playing,
                    buffering: local.buffering,
                    at: now,
                    next: local.queue.first().cloned(),
                },
                None => Self::state(local, now),
            }),
            Some((sent, sent_at)) => {
                let expected = sent.position + if sent.advancing() { now.saturating_sub(*sent_at) } else { 0 };
                if sent.song_id() != local.song_id() {
                    Some(match &local.song {
                        Some(song) => Message::TrackChange {
                            song: song.clone(),
                            position: local.position,
                            playing: local.playing,
                            buffering: local.buffering,
                            at: now,
                            next: local.queue.first().cloned(),
                        },
                        None => Self::state(local, now),
                    })
                } else if sent.playing != local.playing {
                    Some(Message::PlayPause { playing: local.playing, position: local.position, at: now })
                } else if local.song.is_some() && local.position.abs_diff(expected) > SEEK_JUMP {
                    Some(Message::Seek { position: local.position, at: now })
                } else if sent.buffering != local.buffering
                    || sent.queue.first() != local.queue.first()
                    || now.saturating_sub(self.last_state) >= STATE_INTERVAL
                {
                    Some(Self::state(local, now))
                } else {
                    None
                }
            }
        };
        if let Some(message) = message {
            out.send.push(message);
            self.sent = Some((local.clone(), now));
            self.last_state = now;
        }
        if self.permissions.shared_queue && self.sent_queue.as_ref() != Some(&local.queue) {
            let songs = local.queue.iter().take(super::protocol::MAX_QUEUE).cloned().collect::<Vec<_>>();
            out.send.push(Message::QueueState { songs });
            self.sent_queue = Some(local.queue.clone());
        }
    }

    // Guest.

    fn ping(&mut self, now: u64, out: &mut Output) {
        self.ping_id = self.ping_id.wrapping_add(1);
        self.last_ping = Some(now);
        out.send.push(Message::Ping { id: self.ping_id, sent: now, drift: self.drift });
    }

    fn guest_receive(&mut self, message: Message, now: u64, local: &Local, out: &mut Output) {
        match message {
            Message::Welcome { v, name, permissions } => {
                if v != VERSION {
                    return self.refuse(ByeReason::Version, out);
                }
                self.live = true;
                self.peer_name = Some(name);
                self.set_guest_permissions(permissions, out);
            }
            Message::Permissions { permissions } => self.set_guest_permissions(permissions, out),
            Message::State { song, position, playing, buffering, at, next } => {
                self.remote = Some(Remote { song, position, playing, buffering, at, next });
                self.follow(now, local, Follow::Heartbeat, out);
            }
            Message::TrackChange { song, position, playing, buffering, at, next } => {
                self.remote = Some(Remote { song: Some(song), position, playing, buffering, at, next });
                self.follow(now, local, Follow::Change, out);
            }
            Message::PlayPause { playing, position, at } => {
                if let Some(remote) = &mut self.remote {
                    remote.playing = playing;
                    remote.position = position;
                    remote.at = at;
                    self.follow(now, local, Follow::Change, out);
                }
            }
            Message::Seek { position, at } => {
                if let Some(remote) = &mut self.remote {
                    remote.position = position;
                    remote.at = at;
                    self.follow(now, local, Follow::Seek, out);
                }
            }
            Message::QueueState { songs } if self.permissions.shared_queue => out.commands.push(Command::ReplaceQueue(songs)),
            Message::Pong { id, sent, at } if id <= self.ping_id => self.clock.add(sent, at, now),
            _ => {}
        }
    }

    fn set_guest_permissions(&mut self, permissions: Permissions, out: &mut Output) {
        if self.permissions.shared_queue && !permissions.shared_queue {
            out.commands.push(Command::OwnQueue);
            self.hinted = None;
        }
        self.permissions = permissions;
    }

    fn quiet(&mut self, now: u64) {
        self.quiet_until = now + QUIET;
    }

    /// Brings the local player to the host's state.
    fn follow(&mut self, now: u64, local: &Local, kind: Follow, out: &mut Output) {
        let Some(remote) = self.remote.clone() else { return };
        if kind == Follow::Heartbeat && now < self.control_until {
            return;
        }
        let host_now = (now as i64 + self.clock.offset()).max(0) as u64;
        let target = remote.position_at(host_now);
        if !self.permissions.shared_queue && self.hinted.as_ref() != Some(&remote.next) {
            out.commands.push(Command::Upcoming(remote.next.clone()));
            self.hinted = Some(remote.next.clone());
        }
        let Some(song) = &remote.song else {
            if local.playing {
                out.commands.push(Command::SetPlaying(false));
                self.quiet(now);
            }
            self.drift = None;
            return;
        };
        if local.song_id() != Some(song.id.as_str()) {
            // Once per song while the player gets there: a refused start is not retried in a loop.
            if now < self.quiet_until && self.last_play.as_deref() == Some(song.id.as_str()) {
                return;
            }
            out.commands.push(Command::Play { song: song.clone(), position: target, playing: remote.playing });
            self.last_play = Some(song.id.clone());
            self.last_correction = Some(now);
            self.drift = None;
            self.quiet(now);
            return;
        }
        if remote.playing != local.playing && (kind != Follow::Heartbeat || now >= self.quiet_until) {
            out.commands.push(Command::SetPlaying(remote.playing));
            self.quiet(now);
        }
        // A seek, or a change that moved the position (resumed elsewhere): follow at once.
        if kind == Follow::Seek || kind == Follow::Change && local.position.abs_diff(target) > DRIFT_LIMIT as u64 {
            out.commands.push(Command::Seek(target));
            self.last_correction = Some(now);
            self.drift = None;
            self.quiet(now);
            return;
        }
        self.correct(now, local, &remote, target, out);
    }

    /// Measures the drift and seeks when it is too large.
    fn correct(&mut self, now: u64, local: &Local, remote: &Remote, target: u64, out: &mut Output) {
        if !(remote.playing && !remote.buffering && local.advancing()) {
            if !remote.playing || !local.playing {
                self.drift = None;
            }
            return;
        }
        if now < self.quiet_until {
            return;
        }
        let drift = local.position as i64 - target as i64;
        self.drift = Some(drift);
        if drift.abs() > DRIFT_LIMIT && self.last_correction.is_none_or(|last| now >= last + CORRECTION_COOLDOWN) {
            out.commands.push(Command::Seek(target));
            self.last_correction = Some(now);
            self.quiet(now);
        }
    }

    fn guest_tick(&mut self, now: u64, local: &Local, out: &mut Output) {
        if !self.live {
            return;
        }
        if self.last_ping.is_none_or(|last| now >= last + PING_INTERVAL) {
            self.ping(now, out);
        }
        if let Some((seen, seen_at)) = self.seen.take()
            && now >= self.quiet_until
            && let Some(remote) = self.remote.clone()
        {
            self.detect(now, &seen, seen_at, local, &remote, out);
        }
        self.seen = Some((local.clone(), now));
        self.follow(now, local, Follow::Heartbeat, out);
    }

    /// What the guest's user did to its player since the last tick.
    fn detect(&mut self, now: u64, seen: &Local, seen_at: u64, local: &Local, remote: &Remote, out: &mut Output) {
        let request = if seen.song_id() != local.song_id() {
            let Some(song) = &local.song else { return };
            let host_song = remote.song.as_ref().is_some_and(|host| host.id == song.id);
            let ended = seen.song.as_ref().is_some_and(|last| last.duration > 0 && seen.position + NEAR_END >= last.duration);
            let gapless = remote.next.as_ref().is_some_and(|next| next.id == song.id);
            if host_song || ended || gapless {
                return;
            }
            Message::Control { action: ControlAction::PlaySong, position: None, song: Some(song.clone()) }
        } else if seen.playing != local.playing {
            if local.playing == remote.playing {
                return;
            }
            let action = if local.playing { ControlAction::Play } else { ControlAction::Pause };
            Message::Control { action, position: Some(local.position), song: None }
        } else {
            let expected = seen.position + if seen.advancing() { now.saturating_sub(seen_at) } else { 0 };
            if local.song.is_none() || local.position.abs_diff(expected) <= SEEK_JUMP {
                return;
            }
            Message::Control { action: ControlAction::Seek, position: Some(local.position), song: None }
        };
        if self.permissions.guest_control {
            out.send.push(request);
            self.control_until = now + QUIET;
        } else {
            out.commands.push(Command::Notice(NOT_ALLOWED));
            // Undo it now rather than after the cooldown.
            self.last_correction = None;
            self.last_play = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::listen_together::protocol::tests::song;

    const T0: u64 = 1_700_000_000_000;

    fn playing(id: &str, position: u64) -> Local {
        Local { song: Some(song(id)), position, playing: true, buffering: false, queue: vec![song("99")] }
    }

    /// A host and a guest past the handshake, the host playing song 1 from 10 s.
    fn pair(permissions: Permissions) -> (Session, Session) {
        let mut host = Session::new(Role::Host, "Хост", permissions, T0);
        let mut guest = Session::new(Role::Guest, "Гость", Permissions::default(), T0);
        let hello = guest.start(T0);
        let host_local = playing("1", 10_000);
        for message in hello.send {
            let out = host.receive(message, T0, &host_local);
            for message in out.send {
                guest.receive(message, T0, &Local::default());
            }
        }
        assert!(host.live() && guest.live());
        (host, guest)
    }

    fn seeks(out: &Output) -> Vec<u64> {
        out.commands.iter().filter_map(|command| if let Command::Seek(position) = command { Some(*position) } else { None }).collect()
    }

    #[test]
    fn the_handshake_sends_the_whole_state() {
        let mut host = Session::new(Role::Host, "Хост", Permissions { guest_control: true, shared_queue: true }, T0);
        let mut guest = Session::new(Role::Guest, "Гость", Permissions::default(), T0);
        let start = guest.start(T0);
        assert!(matches!(start.send[..], [Message::Hello { v: VERSION, .. }, Message::Ping { id: 1, .. }]));
        let mut replies = Vec::new();
        for message in start.send {
            replies.extend(host.receive(message, T0 + 20, &playing("1", 10_000)).send);
        }
        let kinds = replies.iter().map(|message| crate::listen_together::protocol::encode(message)).collect::<Vec<_>>();
        assert!(matches!(&replies[0], Message::Welcome { permissions: Permissions { guest_control: true, shared_queue: true }, .. }), "{kinds:?}");
        assert!(matches!(&replies[1], Message::TrackChange { song, position: 10_000, playing: true, next: Some(_), .. } if song.id == "1"));
        assert!(matches!(&replies[2], Message::QueueState { songs } if songs.len() == 1));
        assert!(matches!(&replies[3], Message::Pong { id: 1, sent: T0, at } if *at == T0 + 20));
        assert_eq!(host.peer_name(), Some("Гость"));

        let mut commands = Vec::new();
        for message in replies {
            commands.extend(guest.receive(message, T0 + 40, &Local::default()).commands);
        }
        assert_eq!(guest.peer_name(), Some("Хост"));
        assert_eq!(guest.permissions(), Permissions { guest_control: true, shared_queue: true });
        assert!(matches!(&commands[0], Command::Play { song, playing: true, .. } if song.id == "1"));
        assert!(matches!(&commands[1], Command::ReplaceQueue(songs) if songs[0].id == "99"));
        assert_eq!(guest.rtt(), Some(40));
    }

    #[test]
    fn a_different_version_is_refused() {
        let mut host = Session::new(Role::Host, "Хост", Permissions::default(), T0);
        let out = host.receive(Message::Hello { v: VERSION + 1, name: "x".into() }, T0, &Local::default());
        assert_eq!(out.send, [Message::Bye { reason: ByeReason::Version }]);
        assert_eq!(out.closed, Some(Closed::Bye(ByeReason::Version)));
        assert!(!host.live());
    }

    #[test]
    fn drift_under_the_limit_is_left_alone_and_over_it_is_corrected() {
        let (_, mut guest) = pair(Permissions::default());
        let now = T0 + 10_000;
        // The host was at 20 s at `now` (no clock offset: both clocks agree).
        guest.receive(Message::State { song: Some(song("1")), position: 20_000, playing: true, buffering: false, at: now, next: None }, now, &playing("1", 21_000));
        // Past the quiet time of the first start.
        let later = now + 5_000;
        let out = guest.tick(later, &playing("1", 25_000 + 1_200));
        assert!(seeks(&out).is_empty(), "1.2 s ahead is fine: {out:?}");
        assert_eq!(guest.drift(), Some(1_200));
        let out = guest.tick(later + 400, &playing("1", 25_400 - 1_400));
        assert!(seeks(&out).is_empty(), "1.4 s behind is fine");
        assert_eq!(guest.drift(), Some(-1_400));

        let out = guest.tick(later + 800, &playing("1", 25_800 + 2_000));
        assert_eq!(seeks(&out), [25_800], "2 s ahead: seek to the host's position");
        // Right after a correction, nothing more until the player settles and the cooldown passes.
        let out = guest.tick(later + 1_200, &playing("1", 30_000));
        assert!(seeks(&out).is_empty());
        let out = guest.tick(later + 1_200 + QUIET, &playing("1", 26_200 + QUIET + 3_000));
        assert!(seeks(&out).is_empty(), "still in the cooldown: {out:?}");
        let at = later + 800 + CORRECTION_COOLDOWN;
        let out = guest.tick(at, &playing("1", 25_800 + CORRECTION_COOLDOWN - 2_000));
        assert_eq!(seeks(&out), [25_800 + CORRECTION_COOLDOWN]);
    }

    #[test]
    fn drift_is_measured_on_the_host_clock() {
        let (_, mut guest) = pair(Permissions::default());
        guest.clock = Clock::default();
        // The host's clock is 5 s ahead of the guest's; the pong took 100 ms each way.
        let sent = T0 + 1_000;
        guest.receive(Message::Pong { id: 1, sent, at: sent + 5_000 + 100 }, sent + 200, &Local::default());
        // A slower sample does not replace the best one.
        guest.receive(Message::Pong { id: 1, sent, at: sent + 5_000 + 900 }, sent + 1_800, &Local::default());
        assert_eq!(guest.rtt(), Some(200));
        let now = T0 + 10_000;
        // Host time `now + 5 s` it was at 60 s, playing.
        guest.receive(Message::State { song: Some(song("1")), position: 60_000, playing: true, buffering: false, at: now + 5_000, next: None }, now, &playing("1", 60_000));
        let out = guest.tick(now + 5_000, &playing("1", 65_000));
        assert!(seeks(&out).is_empty(), "{out:?}");
        assert_eq!(guest.drift(), Some(0));
    }

    #[test]
    fn nothing_is_corrected_while_either_side_buffers_or_pauses() {
        let (_, mut guest) = pair(Permissions::default());
        let now = T0 + 10_000;
        guest.receive(Message::State { song: Some(song("1")), position: 20_000, playing: true, buffering: true, at: now, next: None }, now, &playing("1", 0));
        let out = guest.tick(now + 5_000, &playing("1", 90_000));
        assert!(seeks(&out).is_empty(), "the host buffers");
        guest.receive(Message::State { song: Some(song("1")), position: 20_000, playing: true, buffering: false, at: now + 5_000, next: None }, now + 5_000, &playing("1", 0));
        let buffering = Local { buffering: true, ..playing("1", 0) };
        let out = guest.tick(now + 5_400, &buffering);
        assert!(seeks(&out).is_empty(), "the guest buffers");
        let paused = Local { playing: false, ..playing("1", 0) };
        let out = guest.receive(Message::PlayPause { playing: false, position: 20_000, at: now + 6_000 }, now + 6_000, &playing("1", 21_000));
        assert_eq!(out.commands, [Command::SetPlaying(false)]);
        let out = guest.tick(now + 12_000, &paused);
        assert!(seeks(&out).is_empty() && guest.drift().is_none());
    }

    #[test]
    fn the_guest_follows_the_host_to_a_new_song_and_its_seeks() {
        let (_, mut guest) = pair(Permissions::default());
        let now = T0 + 10_000;
        let out = guest.receive(
            Message::TrackChange { song: song("2"), position: 0, playing: true, buffering: true, at: now, next: Some(song("3")) },
            now + 50,
            &playing("1", 190_000),
        );
        assert_eq!(out.commands[0], Command::Upcoming(Some(song("3"))), "the next song goes first for a gapless change");
        assert!(matches!(&out.commands[1], Command::Play { song, position: 0, playing: true } if song.id == "2"));
        // A heartbeat before the player got there does not start it again.
        let out = guest.receive(Message::State { song: Some(song("2")), position: 0, playing: true, buffering: true, at: now + 100, next: Some(song("3")) }, now + 150, &playing("1", 190_100));
        assert!(out.commands.is_empty(), "{out:?}");
        let out = guest.receive(Message::Seek { position: 100_000, at: now + 1_000 }, now + 1_000, &playing("2", 1_000));
        assert_eq!(seeks(&out), [100_000]);
    }

    #[test]
    fn a_song_ending_on_its_own_is_not_taken_for_the_user() {
        let (_, mut guest) = pair(Permissions { guest_control: true, shared_queue: false });
        let now = T0 + 10_000;
        guest.receive(Message::State { song: Some(song("1")), position: 197_000, playing: true, buffering: false, at: now, next: Some(song("2")) }, now, &playing("1", 197_000));
        guest.tick(now + 5_000, &playing("1", 199_000));
        // The engine moved on to the hinted next song by itself.
        let out = guest.tick(now + 5_400, &playing("2", 300));
        assert!(out.send.iter().all(|message| !matches!(message, Message::Control { .. })), "{out:?}");
    }

    #[test]
    fn the_guest_asks_the_host_when_allowed_and_is_undone_otherwise() {
        let now = T0 + 10_000;
        let state = |at| Message::State { song: Some(song("1")), position: 20_000, playing: true, buffering: false, at, next: None };
        for allowed in [true, false] {
            let (_, mut guest) = pair(Permissions { guest_control: allowed, shared_queue: false });
            guest.receive(state(now), now, &playing("1", 20_000));
            guest.tick(now + 5_000, &playing("1", 25_000));
            // The user pauses.
            let paused = Local { playing: false, ..playing("1", 25_400) };
            let out = guest.tick(now + 5_400, &paused);
            if allowed {
                assert!(out.send.contains(&Message::Control { action: ControlAction::Pause, position: Some(25_400), song: None }), "{out:?}");
                assert!(!out.commands.contains(&Command::SetPlaying(true)), "the guest's own pause stands");
                // The host's heartbeat sent before it saw the request does not undo it either.
                let out = guest.receive(state(now + 5_500), now + 5_600, &paused);
                assert!(out.commands.is_empty(), "{out:?}");
            } else {
                assert!(out.commands.contains(&Command::Notice(NOT_ALLOWED)), "{out:?}");
                assert!(out.commands.contains(&Command::SetPlaying(true)), "the host's state wins");
                assert!(out.send.iter().all(|message| !matches!(message, Message::Control { .. })));
            }
        }
        // A song the user picks.
        let (_, mut guest) = pair(Permissions { guest_control: true, shared_queue: false });
        guest.receive(state(now), now, &playing("1", 20_000));
        guest.tick(now + 5_000, &playing("1", 25_000));
        let out = guest.tick(now + 5_400, &playing("7", 0));
        assert!(out.send.contains(&Message::Control { action: ControlAction::PlaySong, position: None, song: Some(song("7")) }), "{out:?}");
    }

    #[test]
    fn the_host_obeys_the_guest_only_with_permission() {
        let control = Message::Control { action: ControlAction::Next, position: None, song: None };
        let (mut host, _) = pair(Permissions::default());
        let out = host.receive(control.clone(), T0 + 1, &playing("1", 0));
        assert!(out.commands.is_empty());
        assert_eq!(out.send, [Message::Permissions { permissions: Permissions::default() }], "the guest is reminded");
        let out = host.set_permissions(Permissions { guest_control: true, shared_queue: false });
        assert_eq!(out.send, [Message::Permissions { permissions: Permissions { guest_control: true, shared_queue: false } }]);
        assert_eq!(host.receive(control, T0 + 2, &playing("1", 0)).commands, [Command::Next]);
        let seek = Message::Control { action: ControlAction::Seek, position: Some(42_000), song: None };
        assert_eq!(host.receive(seek, T0 + 3, &playing("1", 0)).commands, [Command::Seek(42_000)]);
        let pick = Message::Control { action: ControlAction::PlaySong, position: None, song: Some(song("8")) };
        assert_eq!(host.receive(pick, T0 + 4, &playing("1", 0)).commands, [Command::Play { song: song("8"), position: 0, playing: true }]);
    }

    #[test]
    fn the_host_reports_changes_at_once_and_its_state_on_a_beat() {
        let (mut host, _) = pair(Permissions::default());
        let t = T0 + 1_000;
        assert!(host.tick(t, &playing("1", 11_000)).send.is_empty(), "nothing new within the interval");
        let out = host.tick(T0 + STATE_INTERVAL, &playing("1", 10_000 + STATE_INTERVAL));
        assert!(matches!(out.send[..], [Message::State { .. }]));
        let t = T0 + STATE_INTERVAL + 100;
        let paused = Local { playing: false, ..playing("1", 12_100) };
        assert!(matches!(host.tick(t, &paused).send[..], [Message::PlayPause { playing: false, position: 12_100, .. }]));
        let out = host.tick(t + 100, &Local { playing: false, ..playing("1", 80_000) });
        assert!(matches!(out.send[..], [Message::Seek { position: 80_000, .. }]));
        let out = host.tick(t + 200, &playing("5", 0));
        assert!(matches!(&out.send[..], [Message::TrackChange { song, .. }] if song.id == "5"));
        // Sharing the queue sends it at once and again when it changes.
        host.set_permissions(Permissions { guest_control: false, shared_queue: true });
        let out = host.tick(t + 300, &playing("5", 100));
        assert!(matches!(&out.send[..], [Message::QueueState { songs }] if songs[0].id == "99"));
        let mut more = playing("5", 200);
        more.queue.push(song("98"));
        let out = host.tick(t + 400, &more);
        assert!(out.send.iter().any(|message| matches!(message, Message::QueueState { songs } if songs.len() == 2)));
    }

    #[test]
    fn a_silent_peer_times_out() {
        let (mut host, mut guest) = pair(Permissions::default());
        assert_eq!(host.tick(T0 + PEER_TIMEOUT + 1, &Local::default()).closed, Some(Closed::Timeout));
        assert_eq!(guest.tick(T0 + PEER_TIMEOUT + 1, &Local::default()).closed, Some(Closed::Timeout));
        let mut lonely = Session::new(Role::Host, "Хост", Permissions::default(), T0);
        assert_eq!(lonely.tick(T0 + PEER_TIMEOUT + 1, &Local::default()).closed, Some(Closed::Timeout), "no hello either");
        let bye = guest.receive(Message::Bye { reason: ByeReason::Leaving }, T0, &Local::default());
        assert_eq!(bye.closed, Some(Closed::Bye(ByeReason::Leaving)));
    }
}
