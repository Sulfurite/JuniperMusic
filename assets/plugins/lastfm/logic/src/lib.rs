//! The Last.fm scrobbler, Juniper's bundled `lastfm` package.
//!
//! The user brings their own API key and shared secret (the package's settings) and signs in in
//! the browser: `auth.getToken`, the auth page opened with `open_url`, «Я вошёл», then
//! `auth.getSession`, whose session key is kept in storage. Each new song is sent as «now
//! playing»; a song longer than 30 seconds that played for half its length or four minutes is
//! scrobbled. Scrobbles that could not be sent wait in storage and go out with the next ones.
//!
//! Playing time is counted from the host's `track` and `playback` events and its clock (`now`):
//! the time between «playing» and anything else, whatever the position did.

mod host;
pub mod json;
pub mod md5;
pub mod protocol;

use json::Value;
use protocol::{Outcome, Scrobble, Track};
use std::cell::RefCell;

/// Scrobbles kept while Last.fm cannot be reached (storage holds 64 KB).
const MAX_QUEUE: usize = 200;
/// How long to wait after a failed send before trying again on its own.
const RETRY_AFTER: i64 = 120_000;

thread_local! {
    /// The buffer the host writes each event into.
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
    let Some(event) = std::str::from_utf8(bytes).ok().and_then(json::parse) else { return 1 };
    APP.with_borrow_mut(|app| app.handle(&event));
    0
}

/// The song playing now and how long it has played.
#[derive(Clone, Debug)]
struct Play {
    track: Track,
    /// When it started, in seconds since the Unix epoch: the scrobble's timestamp.
    started: i64,
    /// Milliseconds played before the current stretch.
    played: i64,
    /// When the current stretch of playing began; `None` while paused.
    since: Option<i64>,
    /// Queued already: a song is scrobbled once per play.
    queued: bool,
}

impl Play {
    fn played(&self, now: i64) -> i64 {
        self.played + self.since.map_or(0, |since| (now - since).max(0))
    }
}

#[derive(Default)]
struct App {
    api_key: String,
    api_secret: String,
    scrobble: bool,
    now_playing: bool,
    /// The signed-in user and their session key.
    session: Option<(String, String)>,
    /// The token of a sign-in the user has not confirmed yet.
    token: Option<String>,
    queue: Vec<Scrobble>,
    last: Option<String>,
    error: Option<String>,
    playing: bool,
    play: Option<Play>,
    retry_at: i64,
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().trim().to_owned()
}

/// Text for a view, with the braces of templates escaped.
fn literal(text: &str) -> String {
    text.replace('{', "{{").replace('}', "}}")
}

fn heading(text: &str) -> Value {
    json::object(vec![("type", json::string("heading")), ("text", json::string(&literal(text)))])
}

fn line(text: &str, tone: &str) -> Value {
    json::object(vec![("type", json::string("text")), ("text", json::string(&literal(text))), ("tone", json::string(tone))])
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
    json::object(vec![("type", json::string("row")), ("children", Value::Array(children))])
}

impl App {
    fn handle(&mut self, event: &Value) {
        let now = host::now();
        match event.get("type").as_str().unwrap_or_default() {
            "start" => {
                let state = event.get("state");
                self.load();
                self.settings(state.get("settings"));
                self.playing = state.get("playback").get("state").as_str() == Some("playing");
                self.begin(state.get("track"), now);
                self.flush(now);
            }
            "settings" => self.settings(event.get("settings")),
            "track" => {
                self.finish(now);
                self.begin(event.get("track"), now);
                self.flush(now);
            }
            "playback" => {
                let playing = event.get("playback").get("state").as_str() == Some("playing");
                self.check(now);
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
                self.flush(now);
            }
            "action" => match event.get("id").as_str().unwrap_or_default() {
                "sign-in" => self.sign_in(),
                "signed-in" => {
                    self.confirm();
                    self.flush(now);
                }
                "cancel" => {
                    self.token = None;
                    self.error = None;
                    self.save_token();
                }
                "sign-out" => self.sign_out(),
                "retry" => {
                    self.retry_at = 0;
                    self.flush(now);
                }
                _ => {}
            },
            _ => {}
        }
        if !host::set_view(&self.view().to_json()) {
            host::log("вид не принят");
        }
    }

    fn settings(&mut self, settings: &Value) {
        self.api_key = text(settings.get("api_key"));
        self.api_secret = text(settings.get("api_secret"));
        self.scrobble = settings.get("scrobble").as_bool().unwrap_or(true);
        self.now_playing = settings.get("now_playing").as_bool().unwrap_or(true);
    }

    fn configured(&self) -> bool {
        !self.api_key.is_empty() && !self.api_secret.is_empty()
    }

    // ---------- Storage ----------

    fn load(&mut self) {
        let get = |key: &str| host::storage_get(key).and_then(|json| json::parse(&json)).unwrap_or(Value::Null);
        let session = get("session");
        self.session = match (session.get("name").as_str(), session.get("key").as_str()) {
            (Some(name), Some(key)) if !key.is_empty() => Some((name.to_owned(), key.to_owned())),
            _ => None,
        };
        self.token = get("token").as_str().map(str::to_owned);
        self.queue = get("queue").as_array().iter().filter_map(Scrobble::from_value).collect();
        self.last = get("last").as_str().map(str::to_owned);
    }

    fn set(&self, key: &str, value: &Value) {
        if !host::storage_set(key, &value.to_json()) {
            host::log(&format!("не удалось сохранить {key}"));
        }
    }

    fn save_session(&self) {
        let value = self.session.as_ref().map_or(Value::Null, |(name, key)| {
            json::object(vec![("name", json::string(name)), ("key", json::string(key))])
        });
        self.set("session", &value);
    }

    fn save_token(&self) {
        self.set("token", &self.token.as_deref().map_or(Value::Null, json::string));
    }

    fn save_queue(&self) {
        let value = if self.queue.is_empty() { Value::Null } else { Value::Array(self.queue.iter().map(Scrobble::to_value).collect()) };
        self.set("queue", &value);
    }

    // ---------- Last.fm ----------

    fn call(&self, method: &str, params: protocol::Params, post: bool) -> Outcome {
        let session = self.session.as_ref().map(|(_, key)| key.as_str());
        let params = protocol::signed(method, params, &self.api_key, &self.api_secret, session.filter(|_| post));
        let request = if post { protocol::post_request(&params) } else { protocol::get_request(&params) };
        Outcome::read(host::http(&request).as_deref())
    }

    /// An error Last.fm gave, in words for the page; a lost session signs the user out.
    fn failed(&mut self, what: &str, outcome: &Outcome) {
        let reason = match outcome {
            Outcome::Api(code, message) => format!("{message} (код {code})"),
            Outcome::Failed(reason) => reason.clone(),
            Outcome::Ok(_) => return,
        };
        host::log(&format!("{what}: {reason}"));
        if outcome.session_lost() {
            self.session = None;
            self.save_session();
            self.error = Some("Last.fm больше не принимает вход Juniper — войдите снова".into());
            host::notify("Last.fm: войдите снова");
        } else {
            self.error = Some(format!("{what}: {reason}"));
        }
    }

    fn sign_in(&mut self) {
        if !self.configured() {
            self.error = Some("Сначала введите API key и shared secret в настройках расширения".into());
            return;
        }
        match self.call("auth.getToken", Vec::new(), false) {
            Outcome::Ok(answer) => {
                let Some(token) = answer.get("token").as_str().filter(|token| !token.is_empty()) else {
                    self.error = Some("Last.fm не выдал токен".into());
                    return;
                };
                self.token = Some(token.to_owned());
                self.error = None;
                self.save_token();
                if !host::open_url(&protocol::auth_url(&self.api_key, token)) {
                    self.error = Some("Не удалось открыть браузер: откройте адрес ниже сами".into());
                }
            }
            outcome => self.failed("Вход", &outcome),
        }
    }

    /// Exchanges the confirmed token for a session.
    fn confirm(&mut self) {
        let Some(token) = self.token.clone() else { return };
        match self.call("auth.getSession", vec![("token".into(), token)], false) {
            Outcome::Ok(answer) => {
                let session = answer.get("session");
                let (Some(name), Some(key)) = (session.get("name").as_str(), session.get("key").as_str()) else {
                    self.error = Some("Last.fm не выдал сессию".into());
                    return;
                };
                self.session = Some((name.to_owned(), key.to_owned()));
                self.token = None;
                self.error = None;
                self.save_session();
                self.save_token();
                host::notify(&format!("Last.fm: подключено как {name}"));
                if let Some(play) = self.play.clone() {
                    self.send_now_playing(&play.track);
                }
            }
            Outcome::Api(14, _) => {
                self.error = Some("Last.fm ещё не получил разрешение: подтвердите доступ в браузере и нажмите «Я вошёл» снова".into());
            }
            Outcome::Api(code @ (4 | 15), _) => {
                host::log(&format!("токен не подошёл (код {code})"));
                self.token = None;
                self.save_token();
                self.error = Some("Ссылка для входа устарела — нажмите «Войти через Last.fm» снова".into());
            }
            outcome => self.failed("Вход", &outcome),
        }
    }

    fn sign_out(&mut self) {
        self.session = None;
        self.token = None;
        self.queue.clear();
        self.error = None;
        self.save_session();
        self.save_token();
        self.save_queue();
    }

    fn send_now_playing(&mut self, track: &Track) {
        if self.session.is_none() || !self.now_playing || !self.configured() {
            return;
        }
        match self.call("track.updateNowPlaying", track.now_playing_params(), true) {
            Outcome::Ok(_) => {}
            outcome => self.failed("«Сейчас слушаю»", &outcome),
        }
    }

    // ---------- Plays ----------

    /// A new song starts (or none).
    fn begin(&mut self, track: &Value, now: i64) {
        self.play = Track::from_event(track).map(|track| Play {
            track,
            started: now / 1000,
            played: 0,
            since: self.playing.then_some(now),
            queued: false,
        });
        if let Some(play) = self.play.clone() {
            self.send_now_playing(&play.track);
        }
    }

    /// Queues the current song once it has played long enough.
    fn check(&mut self, now: i64) {
        let scrobble = {
            let Some(play) = &mut self.play else { return };
            let Some(needed) = play.track.needed() else { return };
            if play.queued || play.played(now) < needed as i64 {
                return;
            }
            play.queued = true;
            Scrobble { track: play.track.clone(), timestamp: play.started }
        };
        if !self.scrobble || self.session.is_none() {
            return;
        }
        self.queue.push(scrobble);
        if self.queue.len() > MAX_QUEUE {
            self.queue.remove(0);
        }
        self.save_queue();
    }

    /// The song is over: changed, or the app moved on.
    fn finish(&mut self, now: i64) {
        self.check(now);
        self.play = None;
    }

    /// Sends what is queued, a batch at a time, unless Last.fm failed a moment ago.
    fn flush(&mut self, now: i64) {
        self.check(now);
        if self.session.is_none() || self.queue.is_empty() || !self.configured() || now < self.retry_at {
            return;
        }
        let batch = self.queue.iter().take(protocol::BATCH).cloned().collect::<Vec<_>>();
        let outcome = self.call("track.scrobble", protocol::scrobble_params(&batch), true);
        match &outcome {
            Outcome::Ok(answer) => {
                let accepted = answer.get("scrobbles").get("@attr").get("accepted").as_f64().unwrap_or(0.0);
                let ignored = answer.get("scrobbles").get("@attr").get("ignored").as_f64().unwrap_or(0.0);
                if ignored > 0.0 {
                    host::log(&format!("Last.fm принял {accepted}, отклонил {ignored}"));
                }
                self.queue.drain(..batch.len());
                self.last = batch.last().map(|scrobble| scrobble.track.text());
                self.error = None;
                self.retry_at = 0;
                if let Some(last) = &self.last {
                    self.set("last", &json::string(last));
                }
            }
            outcome if outcome.retry_later() => {
                self.retry_at = now + RETRY_AFTER;
                self.failed("Скробблы ждут отправки", outcome);
            }
            outcome => {
                // Last.fm will never take these (bad parameters, a suspended key...).
                if !outcome.session_lost() {
                    self.queue.drain(..batch.len());
                }
                self.failed("Скробблы не приняты", outcome);
            }
        }
        self.save_queue();
    }

    // ---------- The page ----------

    fn view(&self) -> Value {
        let mut children = vec![heading("Last.fm")];
        match (&self.session, &self.token) {
            (Some((name, _)), _) => {
                children.push(line(&format!("Подключено как {name}"), "accent"));
                let last = self.last.as_ref().map_or_else(|| "Скробблов пока нет".to_owned(), |last| format!("Последний скроббл: {last}"));
                children.push(line(&last, "normal"));
                if !self.scrobble {
                    children.push(line("Скробблинг выключен в настройках расширения", "muted"));
                }
                if !self.queue.is_empty() {
                    children.push(line(&format!("Ждут отправки: {}", self.queue.len()), "muted"));
                }
            }
            (None, Some(token)) => {
                children.push(line("Не подключено", "normal"));
                children.push(line("Разрешите доступ Juniper на открывшейся странице Last.fm, затем нажмите «Я вошёл».", "muted"));
                children.push(line(&protocol::auth_url(&self.api_key, token), "muted"));
            }
            (None, None) => {
                children.push(line("Не подключено", "normal"));
                if !self.configured() {
                    children.push(line(
                        "Введите свои API key и shared secret Last.fm в Настройки → Расширения → Last.fm. Создать их можно на last.fm/api/account/create.",
                        "muted",
                    ));
                }
            }
        }
        if let Some(error) = &self.error {
            children.push(line(&format!("Ошибка: {error}"), "normal"));
        }
        let buttons = match (&self.session, &self.token) {
            (Some(_), _) if !self.queue.is_empty() => vec![button("Отправить сейчас", "retry", true), button("Выйти", "sign-out", false)],
            (Some(_), _) => vec![button("Выйти", "sign-out", false)],
            (None, Some(_)) => vec![button("Я вошёл", "signed-in", true), button("Отмена", "cancel", false)],
            (None, None) if self.configured() => vec![button("Войти через Last.fm", "sign-in", true)],
            (None, None) => Vec::new(),
        };
        if !buttons.is_empty() {
            children.push(row(buttons));
        }
        json::object(vec![("type", json::string("column")), ("children", Value::Array(children))])
    }
}
