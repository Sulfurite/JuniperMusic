//! ListenBrainz scrobbler plugin for Juniper Music (`assets/plugins/listenbrainz`).

mod host;
pub mod json;
pub mod protocol;

use json::Value;
use protocol::{Listen, Normalize, Outcome, Track};
use std::cell::RefCell;

const MAX_QUEUE: usize = 200;
const RETRY_AFTER: i64 = 120_000;

thread_local! {
    static EVENT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    static APP: RefCell<App> = RefCell::new(App::default());
}

#[unsafe(no_mangle)]
pub extern "C" fn juniper_alloc(len: usize) -> *mut u8 {
    EVENT.with_borrow_mut(|buffer| {
        buffer.clear();
        buffer.resize(len, 0);
        buffer.as_mut_ptr()
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn juniper_event(ptr: *const u8, len: usize) -> i32 {
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
    let Some(event) = std::str::from_utf8(bytes).ok().and_then(json::parse) else {
        return 1;
    };
    APP.with_borrow_mut(|app| app.handle(&event));
    0
}

#[derive(Clone, Debug)]
struct Play {
    track: Track,
    started: i64,
    played: i64,
    since: Option<i64>,
    reached: bool,
    queued: bool,
}

impl Play {
    fn played(&self, now: i64) -> i64 {
        self.played + self.since.map_or(0, |since| (now - since).max(0))
    }
}

#[derive(Default)]
struct App {
    user_token: String,
    validated_for: String,
    username: Option<String>,
    scrobble: bool,
    now_playing: bool,
    normalize: Normalize,
    queue: Vec<Listen>,
    last: Option<String>,
    error: Option<String>,
    playing: bool,
    position: Option<u64>,
    play: Option<Play>,
    shown: Option<Track>,
    retry_at: i64,
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().trim().to_owned()
}

fn literal(text: &str) -> String {
    text.replace('{', "{{").replace('}', "}}")
}

fn heading(text: &str) -> Value {
    json::object(vec![
        ("type", json::string("heading")),
        ("text", json::string(&literal(text))),
    ])
}

fn line(text: &str, tone: &str) -> Value {
    json::object(vec![
        ("type", json::string("text")),
        ("text", json::string(&literal(text))),
        ("tone", json::string(tone)),
    ])
}

fn button(label: &str, action: &str, primary: bool) -> Value {
    json::object(vec![
        ("type", json::string("button")),
        ("label", json::string(label)),
        ("action", json::string(action)),
        ("primary", Value::Bool(primary)),
    ])
}

fn row(children: Vec<Value>) -> Value {
    json::object(vec![
        ("type", json::string("row")),
        ("children", Value::Array(children)),
    ])
}

impl App {
    fn handle(&mut self, event: &Value) {
        let now = host::now();
        match event.get("type").as_str().unwrap_or_default() {
            "start" => {
                let state = event.get("state");
                self.load();
                self.settings(state.get("settings"), now);
                let playback = state.get("playback");
                self.playing = playback.get("state").as_str() == Some("playing");
                self.position = playback
                    .get("position")
                    .as_f64()
                    .map(|p| p.max(0.0) as u64);
                self.begin(state.get("track"), now);
                self.flush(now);
            }
            "settings" => {
                self.settings(event.get("settings"), now);
                self.flush(now);
            }
            "track" => {
                self.finish(now);
                self.position = None;
                self.begin(event.get("track"), now);
                if self.play.is_none() || !self.playing {
                    self.shown = None;
                }
                self.flush(now);
            }
            "playback" => {
                let playback = event.get("playback");
                let state = playback.get("state").as_str().unwrap_or_default().to_owned();
                let playing = state == "playing";
                let position = playback
                    .get("position")
                    .as_f64()
                    .map(|p| p.max(0.0) as u64);
                if position.is_some() {
                    self.position = position;
                }
                self.check(now);
                let restarted = position.is_some_and(|p| p < 3_000);
                if restarted && self.play.as_ref().is_some_and(|p| p.reached) {
                    let track = self.play.as_ref().map(|p| p.track.clone());
                    self.finish(now);
                    self.play = track.map(|track| Play {
                        track,
                        started: now / 1000,
                        played: 0,
                        since: self.playing.then_some(now),
                        reached: false,
                        queued: false,
                    });
                    self.shown = None;
                }
                if let Some(play) = &mut self.play {
                    match (play.since, playing) {
                        (Some(since), false) => {
                            play.played += (now - since).max(0);
                            play.since = None;
                        }
                        (None, true) => play.since = Some(now),
                        _ => {}
                    }
                }
                self.playing = playing;
                if matches!(state.as_str(), "ended" | "idle") {
                    self.count(now);
                }
                match state.as_str() {
                    "playing" if self.shown.is_none() => self.send_now_playing(),
                    "paused" | "idle" | "ended" | "error" => self.shown = None,
                    _ => {}
                }
                self.flush(now);
            }
            "action" => match event.get("id").as_str().unwrap_or_default() {
                "validate" => {
                    self.validate_token(true);
                    self.flush(now);
                }
                "retry" => {
                    self.retry_at = 0;
                    self.flush(now);
                }
                "open-profile" => {
                    if let Some(user) = &self.username {
                        let _ = host::open_url(&format!("{}{}", protocol::PROFILE_BASE, user));
                    }
                }
                "clear-queue" => {
                    self.queue.clear();
                    self.save_queue();
                }
                _ => {}
            },
            _ => {}
        }
        if !host::set_view(&self.view().to_json()) {
            host::log("вид не принят");
        }
    }

    fn settings(&mut self, settings: &Value, _now: i64) {
        let was_now_playing = self.now_playing;
        let token = text(settings.get("user_token"));
        let token_changed = token != self.user_token;
        self.user_token = token;
        self.scrobble = settings.get("scrobble").as_bool().unwrap_or(true);
        self.now_playing = settings.get("now_playing").as_bool().unwrap_or(true);
        self.normalize = Normalize {
            first_artist: settings.get("first_artist").as_bool().unwrap_or(false),
            strip_album_suffix: settings.get("strip_album_suffix").as_bool().unwrap_or(false),
        };
        if !self.scrobble {
            self.set("pending", &Value::Null);
        }
        if token_changed {
            self.error = None;
            if self.user_token.is_empty() {
                self.username = None;
                self.validated_for.clear();
                self.set("user", &Value::Null);
            } else if self.user_token != self.validated_for {
                self.validate_token(false);
            }
        }
        if was_now_playing && !self.now_playing {
            self.shown = None;
        } else if !was_now_playing && self.now_playing && self.playing && self.shown.is_none() {
            self.send_now_playing();
        }
    }

    fn configured(&self) -> bool {
        !self.user_token.is_empty()
    }

    fn load(&mut self) {
        let get = |key: &str| {
            host::storage_get(key)
                .and_then(|raw| json::parse(&raw))
                .unwrap_or(Value::Null)
        };
        let user = get("user");
        self.username = user.get("name").as_str().map(str::to_owned);
        self.validated_for = user.get("token").as_str().unwrap_or_default().to_owned();
        self.queue = get("queue")
            .as_array()
            .iter()
            .filter_map(Listen::from_storage)
            .collect();
        self.last = get("last").as_str().map(str::to_owned);
        if let Some(listen) = Listen::from_storage(&get("pending")) {
            self.queue.push(listen);
            if self.queue.len() > MAX_QUEUE {
                self.queue.remove(0);
            }
            self.save_queue();
            self.set("pending", &Value::Null);
        }
    }

    fn set(&self, key: &str, value: &Value) {
        if !host::storage_set(key, &value.to_json()) {
            host::log(&format!("не удалось сохранить {key}"));
        }
    }

    fn save_queue(&self) {
        let value = if self.queue.is_empty() {
            Value::Null
        } else {
            Value::Array(self.queue.iter().map(Listen::to_storage).collect())
        };
        self.set("queue", &value);
    }

    fn validate_token(&mut self, notify: bool) {
        if !self.configured() {
            self.error = Some("Введите токен ListenBrainz в настройках расширения".into());
            return;
        }
        let req = protocol::validate_token_request(&self.user_token);
        match Outcome::read(host::http(&req).as_deref()) {
            Outcome::Ok(answer) => {
                if answer.get("valid").as_bool() == Some(true) {
                    let name = answer
                        .get("user_name")
                        .as_str()
                        .unwrap_or("ListenBrainz")
                        .to_owned();
                    self.validated_for = self.user_token.clone();
                    self.username = Some(name.clone());
                    self.error = None;
                    self.set(
                        "user",
                        &json::object(vec![
                            ("name", json::string(&name)),
                            ("token", json::string(&self.user_token)),
                        ]),
                    );
                    if notify {
                        host::notify(&format!("ListenBrainz: подключено как {name}"));
                    }
                } else {
                    self.username = None;
                    self.validated_for.clear();
                    self.error = Some("Токен ListenBrainz недействителен".into());
                }
            }
            Outcome::InvalidToken(msg) => {
                self.username = None;
                self.validated_for.clear();
                self.error = Some(msg);
            }
            Outcome::Rejected(_, msg) | Outcome::Retryable(msg) => {
                self.error = Some(msg);
            }
        }
    }

    fn send_now_playing(&mut self) {
        if !self.playing || !self.now_playing || !self.configured() {
            return;
        }
        let Some(play) = &self.play else { return };
        let track = play.track.clone();
        self.shown = Some(track.clone());
        let req = protocol::playing_now_request(&self.user_token, &track);
        match Outcome::read(host::http(&req).as_deref()) {
            Outcome::Ok(_) => {
                self.error = None;
            }
            Outcome::InvalidToken(msg) => {
                self.username = None;
                self.error = Some(msg);
            }
            Outcome::Rejected(_, msg) | Outcome::Retryable(msg) => {
                host::log(&format!("playing_now failed: {msg}"));
            }
        }
    }

    fn begin(&mut self, track: &Value, now: i64) {
        self.play = Track::from_event(track, self.normalize).map(|track| Play {
            track,
            started: now / 1000,
            played: 0,
            since: self.playing.then_some(now),
            reached: false,
            queued: false,
        });
        self.send_now_playing();
    }

    fn check(&mut self, now: i64) {
        let listen = {
            let Some(play) = &mut self.play else { return };
            let Some(needed) = play.track.needed() else {
                return;
            };
            if play.reached || play.played(now) < needed as i64 {
                return;
            }
            play.reached = true;
            Listen {
                track: play.track.clone(),
                listened_at: play.started,
            }
        };
        if self.scrobble && self.configured() {
            self.set("pending", &listen.to_storage());
        }
    }

    fn count(&mut self, now: i64) {
        self.check(now);
        let listen = {
            let Some(play) = &mut self.play else { return };
            if !play.reached || play.queued {
                return;
            }
            play.queued = true;
            Listen {
                track: play.track.clone(),
                listened_at: play.started,
            }
        };
        self.set("pending", &Value::Null);
        if !self.scrobble || !self.configured() {
            return;
        }
        self.queue.push(listen);
        if self.queue.len() > MAX_QUEUE {
            self.queue.remove(0);
        }
        self.save_queue();
    }

    fn finish(&mut self, now: i64) {
        self.count(now);
        self.play = None;
    }

    fn flush(&mut self, now: i64) {
        self.check(now);
        if !self.configured() || self.queue.is_empty() || now < self.retry_at {
            return;
        }
        let batch = self
            .queue
            .iter()
            .take(protocol::BATCH)
            .cloned()
            .collect::<Vec<_>>();
        let req = protocol::submit_listens_request(&self.user_token, &batch);
        let outcome = Outcome::read(host::http(&req).as_deref());
        match &outcome {
            Outcome::Ok(_) => {
                self.queue.drain(..batch.len());
                self.last = batch.last().map(|l| l.track.text());
                self.error = None;
                self.retry_at = 0;
                if let Some(last) = &self.last {
                    self.set("last", &json::string(last));
                }
            }
            Outcome::InvalidToken(msg) => {
                self.username = None;
                self.validated_for.clear();
                self.error = Some(msg.clone());
                self.retry_at = now + RETRY_AFTER;
            }
            Outcome::Retryable(msg) => {
                self.retry_at = now + RETRY_AFTER;
                self.error = Some(format!("Ожидает отправки: {msg}"));
            }
            Outcome::Rejected(_, msg) => {
                self.queue.drain(..batch.len());
                self.error = Some(format!("Прослушивания отклонены: {msg}"));
            }
        }
        self.save_queue();
    }

    fn view(&self) -> Value {
        let mut children = vec![heading("ListenBrainz")];
        if let Some(name) = &self.username {
            children.push(line(&format!("Подключено как {name}"), "accent"));
            let last = self.last.as_ref().map_or_else(
                || "Прослушиваний пока нет".to_owned(),
                |last| format!("Последний скроббл: {last}"),
            );
            children.push(line(&last, "normal"));
            if !self.scrobble {
                children.push(line("Отправка прослушиваний выключена в настройках расширения", "muted"));
            }
            if !self.queue.is_empty() {
                children.push(line(&format!("Ждут отправки: {}", self.queue.len()), "muted"));
            }
        } else if self.configured() {
            children.push(line("Токен задан — нажмите «Проверить токен»", "normal"));
        } else {
            children.push(line("Не подключено", "normal"));
            children.push(line(
                "Введите пользовательский токен ListenBrainz в Настройки → Расширения → ListenBrainz (listenbrainz.org/settings/).",
                "muted",
            ));
        }
        if let Some(error) = &self.error {
            children.push(line(&format!("Ошибка: {error}"), "normal"));
        }
        let mut buttons = Vec::new();
        if self.configured() {
            buttons.push(button("Проверить токен", "validate", self.username.is_none()));
        }
        if !self.queue.is_empty() && self.configured() {
            buttons.push(button("Отправить сейчас", "retry", true));
        }
        if self.username.is_some() {
            buttons.push(button("Профиль ListenBrainz", "open-profile", false));
        }
        if !buttons.is_empty() {
            children.push(row(buttons));
        }
        json::object(vec![
            ("type", json::string("column")),
            ("children", Value::Array(children)),
        ])
    }
}
