//! The Last.fm scrobbler, Juniper's bundled `lastfm` package.
//!
//! The user brings their own API key and shared secret (the package's settings) and signs in in
//! the browser: `auth.getToken`, the auth page opened with `open_url`, «Я вошёл», then
//! `auth.getSession`, whose session key is kept in storage. Each new song is sent as «now
//! playing», which is withdrawn on pause or stop and sent again on resume; a song longer than 30 seconds that played for half its length or four minutes is
//! scrobbled once it ends, stops or is skipped. Scrobbles that could not be sent wait in storage and go out with the next ones.
//!
//! Playing time is counted from the host's `track` and `playback` events and its clock (`now`):
//! the time between «playing» and anything else, whatever the position did.

mod host;
pub mod json;
pub mod md5;
pub mod protocol;

use json::Value;
use protocol::{Normalize, Outcome, Scrobble, Track};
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
    /// Played long enough: it will be scrobbled when it finishes or is skipped.
    reached: bool,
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
    english: bool,
    api_key: String,
    api_secret: String,
    scrobble: bool,
    now_playing: bool,
    normalize: Normalize,
    /// The signed-in user and their session key.
    session: Option<(String, String)>,
    /// The token of a sign-in the user has not confirmed yet.
    token: Option<String>,
    queue: Vec<Scrobble>,
    last: Option<String>,
    error: Option<String>,
    playing: bool,
    /// Last reported playback position in milliseconds, when provided by the host.
    position: Option<u64>,
    play: Option<Play>,
    /// The song Last.fm was told is playing now, until withdrawn.
    shown: Option<Track>,
    /// Set to true if Last.fm rejects the undocumented `track.removeNowPlaying` method (code 3).
    remove_unsupported: bool,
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
    fn tr(&self, ru: &'static str, en: &'static str) -> &'static str {
        if self.english { en } else { ru }
    }

    fn handle(&mut self, event: &Value) {
        if matches!(event.get("type").as_str(), Some("start" | "settings")) {
            if let Some(language) = event.get("language").as_str() {
                let english = language == "en";
                if self.english != english {
                    self.error = None;
                    self.english = english;
                }
            }
        }
        let now = host::now();
        match event.get("type").as_str().unwrap_or_default() {
            "start" => {
                let state = event.get("state");
                self.settings(state.get("settings"), now);
                self.load();
                let playback = state.get("playback");
                self.playing = playback.get("state").as_str() == Some("playing");
                self.position = playback.get("position").as_f64().map(|position| position.max(0.0) as u64);
                self.begin(state.get("track"), now);
                self.flush(now);
            }
            "settings" => self.settings(event.get("settings"), now),
            "track" => {
                self.finish(now);
                self.position = None;
                self.begin(event.get("track"), now);
                // Nothing new replaces the previous «now playing»: withdraw it.
                if self.play.is_none() || !self.playing {
                    self.remove_now_playing();
                }
                self.flush(now);
            }
            "playback" => {
                let playback = event.get("playback");
                let state = playback.get("state").as_str().unwrap_or_default().to_owned();
                let playing = state == "playing";
                let position = playback.get("position").as_f64().map(|position| position.max(0.0) as u64);
                if position.is_some() {
                    self.position = position;
                }
                self.check(now);
                // Back at the start after enough was heard (repeat one or «previous»): treat as a new play.
                let restarted = position.is_some_and(|position| position < 3_000);
                if restarted && self.play.as_ref().is_some_and(|play| play.reached) {
                    let track = self.play.as_ref().map(|play| play.track.clone());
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
                // End of queue or stop: finalize the current track even without a track change event.
                if matches!(state.as_str(), "ended" | "idle") {
                    self.count(now);
                }
                // «buffering» is transient, so keep «now playing» intact.
                match state.as_str() {
                    "playing" if self.shown.is_none() => self.send_now_playing(now),
                    "paused" | "idle" | "ended" | "error" => self.remove_now_playing(),
                    _ => {}
                }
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
            host::log(self.tr("вид не принят", "View rejected"));
        }
    }

    fn settings(&mut self, settings: &Value, now: i64) {
        let was_now_playing = self.now_playing;
        self.api_key = text(settings.get("api_key"));
        self.api_secret = text(settings.get("api_secret"));
        self.scrobble = settings.get("scrobble").as_bool().unwrap_or(true);
        self.now_playing = settings.get("now_playing").as_bool().unwrap_or(true);
        self.normalize = Normalize {
            first_artist: settings.get("first_artist").as_bool().unwrap_or(false),
            strip_album_suffix: settings.get("strip_album_suffix").as_bool().unwrap_or(false),
        };
        if !self.scrobble {
            self.set("pending", &Value::Null);
        }
        if was_now_playing && !self.now_playing {
            self.remove_now_playing();
        } else if !was_now_playing && self.now_playing && self.playing && self.shown.is_none() {
            self.send_now_playing(now);
        }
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
        // Recover a track that had passed the scrobble threshold when Juniper closed.
        if let Some(scrobble) = Scrobble::from_value(&get("pending")) {
            if self.scrobble && self.session.is_some() {
                self.queue.push(scrobble);
                if self.queue.len() > MAX_QUEUE {
                    self.queue.remove(0);
                }
                self.save_queue();
            }
            self.set("pending", &Value::Null);
        }
    }

    fn set(&self, key: &str, value: &Value) {
        if !host::storage_set(key, &value.to_json()) {
            host::log(&format!("{} {key}", self.tr("Не удалось сохранить", "Could not save")));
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
            Outcome::Api(code, _) => format!("Last.fm ({} {code})", self.tr("код", "code")),
            Outcome::Failed(_) => self.tr("Не удалось выполнить запрос", "Request failed").to_owned(),
            Outcome::Ok(_) => return,
        };
        host::log(&format!("{what}: {reason}"));
        if outcome.session_lost() {
            self.session = None;
            self.save_session();
            self.error = Some(self.tr("Last.fm больше не принимает вход Juniper — войдите снова", "Your Last.fm session has expired. Sign in again.").into());
            host::notify(self.tr("Last.fm: войдите снова", "Last.fm: sign in again"));
        } else {
            self.error = Some(format!("{what}: {reason}"));
        }
    }

    fn sign_in(&mut self) {
        if !self.configured() {
            self.error = Some(self.tr("Сначала введите API key и shared secret в настройках расширения", "Enter your API key and shared secret in the extension settings first.").into());
            return;
        }
        match self.call("auth.getToken", Vec::new(), false) {
            Outcome::Ok(answer) => {
                let Some(token) = answer.get("token").as_str().filter(|token| !token.is_empty()) else {
                    self.error = Some(self.tr("Last.fm не выдал токен", "Last.fm did not return a token.").into());
                    return;
                };
                self.token = Some(token.to_owned());
                self.error = None;
                self.save_token();
                if !host::open_url(&protocol::auth_url(&self.api_key, token)) {
                    self.error = Some(self.tr("Не удалось открыть браузер: откройте адрес ниже сами", "Could not open your browser. Open the link below.").into());
                }
            }
            outcome => self.failed(self.tr("Вход", "Sign in"), &outcome),
        }
    }

    /// Exchanges the confirmed token for a session.
    fn confirm(&mut self) {
        let Some(token) = self.token.clone() else { return };
        match self.call("auth.getSession", vec![("token".into(), token)], false) {
            Outcome::Ok(answer) => {
                let session = answer.get("session");
                let (Some(name), Some(key)) = (session.get("name").as_str(), session.get("key").as_str()) else {
                    self.error = Some(self.tr("Last.fm не выдал сессию", "Last.fm did not return a session.").into());
                    return;
                };
                self.session = Some((name.to_owned(), key.to_owned()));
                self.token = None;
                self.error = None;
                self.save_session();
                self.save_token();
                host::notify(&format!("Last.fm: {} {name}", self.tr("подключено как", "connected as")));
                self.send_now_playing(host::now());
            }
            Outcome::Api(14, _) => {
                self.error = Some(self.tr("Last.fm ещё не получил разрешение: подтвердите доступ в браузере и нажмите «Я вошёл» снова", "Grant access in your browser and click “I signed in” again.").into());
            }
            Outcome::Api(code @ (4 | 15), _) => {
                host::log(&format!("{} ({code})", self.tr("Токен отклонён", "Token rejected")));
                self.token = None;
                self.save_token();
                self.error = Some(self.tr("Ссылка для входа устарела — нажмите «Войти через Last.fm» снова", "The sign-in link has expired. Click “Sign in with Last.fm” again.").into());
            }
            outcome => self.failed(self.tr("Вход", "Sign in"), &outcome),
        }
    }

    fn sign_out(&mut self) {
        self.remove_now_playing();
        self.session = None;
        self.token = None;
        self.queue.clear();
        self.set("pending", &Value::Null);
        self.error = None;
        self.save_session();
        self.save_token();
        self.save_queue();
    }

    fn send_now_playing(&mut self, now: i64) {
        if !self.playing || self.session.is_none() || !self.now_playing || !self.configured() {
            return;
        }
        let Some(play) = &self.play else { return };
        let track = play.track.clone();
        let mut params = track.now_playing_params();
        // Send remaining duration so «now playing» expires when the track actually ends.
        let elapsed = self.position.unwrap_or_else(|| play.played(now).max(0) as u64);
        let left = track.duration.saturating_sub(elapsed) / 1000;
        if let Some(duration) = params.iter_mut().find(|(name, _)| name == "duration") {
            duration.1 = left.max(1).to_string();
        }
        self.shown = Some(track);
        match self.call("track.updateNowPlaying", params, true) {
            Outcome::Ok(_) => {}
            outcome => self.failed(self.tr("«Сейчас слушаю»", "Now Playing"), &outcome),
        }
    }

    /// Clears «now playing» from the profile via `track.removeNowPlaying`.
    fn remove_now_playing(&mut self) {
        let Some(track) = self.shown.take() else { return };
        if self.remove_unsupported || self.session.is_none() || !self.configured() {
            return;
        }
        let params = vec![("artist".into(), track.artist), ("track".into(), track.title)];
        match self.call("track.removeNowPlaying", params, true) {
            Outcome::Ok(_) => {}
            outcome if outcome.session_lost() => self.failed(self.tr("«Сейчас слушаю»", "Now Playing"), &outcome),
            Outcome::Api(3, _) => {
                self.remove_unsupported = true;
                host::log(self.tr("Last.fm не поддерживает track.removeNowPlaying; снятие «сейчас слушаю» отключено", "Last.fm does not support track.removeNowPlaying. Clearing Now Playing has been disabled."));
            }
            _ => host::log(self.tr("Не удалось убрать «Сейчас слушаю»", "Could not clear Now Playing")),
        }
    }

    // ---------- Plays ----------

    /// A new song starts (or none).
    fn begin(&mut self, track: &Value, now: i64) {
        self.play = Track::from_event(track, self.normalize).map(|track| Play {
            track,
            started: now / 1000,
            played: 0,
            since: self.playing.then_some(now),
            reached: false,
            queued: false,
        });
        self.send_now_playing(now);
    }

    /// Marks the current song as eligible once it has played long enough, persisting it
    /// in storage in case Juniper exits before the song ends.
    fn check(&mut self, now: i64) {
        let scrobble = {
            let Some(play) = &mut self.play else { return };
            let Some(needed) = play.track.needed() else { return };
            if play.reached || play.played(now) < needed as i64 {
                return;
            }
            play.reached = true;
            Scrobble { track: play.track.clone(), timestamp: play.started }
        };
        if self.scrobble && self.session.is_some() {
            self.set("pending", &scrobble.to_value());
        }
    }

    /// Moves a finished eligible song into the scrobble queue.
    fn count(&mut self, now: i64) {
        self.check(now);
        let scrobble = {
            let Some(play) = &mut self.play else { return };
            if !play.reached || play.queued {
                return;
            }
            play.queued = true;
            Scrobble { track: play.track.clone(), timestamp: play.started }
        };
        self.set("pending", &Value::Null);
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
        self.count(now);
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
                    host::log(&format!("Last.fm {} {accepted}, {} {ignored}", self.tr("принял","accepted"), self.tr("отклонил","ignored")));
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
                self.failed(self.tr("Скробблы ждут отправки", "Scrobbles pending"), outcome);
            }
            outcome => {
                // Last.fm will never take these (bad parameters, a suspended key...).
                if !outcome.session_lost() {
                    self.queue.drain(..batch.len());
                }
                self.failed(self.tr("Скробблы не приняты", "Scrobbles rejected"), outcome);
            }
        }
        self.save_queue();
    }

    // ---------- The page ----------

    fn view(&self) -> Value {
        let mut children = vec![heading("Last.fm")];
        match (&self.session, &self.token) {
            (Some((name, _)), _) => {
                children.push(line(&format!("{} {name}", self.tr("Подключено как", "Connected as")), "accent"));
                let last = self.last.as_ref().map_or_else(|| self.tr("Скробблов пока нет", "No scrobbles yet").to_owned(), |last| format!("{}: {last}", self.tr("Последний скроббл", "Last scrobble")));
                children.push(line(&last, "normal"));
                if !self.scrobble {
                    children.push(line(self.tr("Скробблинг выключен в настройках расширения", "Scrobbling is disabled in extension settings."), "muted"));
                }
            }
            (None, Some(token)) => {
                children.push(line(self.tr("Не подключено", "Not connected"), "normal"));
                children.push(line(self.tr("Разрешите доступ Juniper на открывшейся странице Last.fm, затем нажмите «Я вошёл».", "Allow Juniper to access Last.fm in your browser, then click “I signed in”."), "muted"));
                children.push(line(&protocol::auth_url(&self.api_key, token), "muted"));
            }
            (None, None) => {
                children.push(line(self.tr("Не подключено", "Not connected"), "normal"));
                if !self.configured() {
                    children.push(line(
                        self.tr("Введите свои API key и shared secret Last.fm в Настройки → Расширения → Last.fm. Создать их можно на last.fm/api/account/create.", "Enter your API key and shared secret in Settings → Extensions → Last.fm. Create them at last.fm/api/account/create."),
                        "muted",
                    ));
                }
            }
        }
        if !self.queue.is_empty() {
            children.push(line(&format!("{}: {}", self.tr("Ждут отправки", "Pending scrobbles"), self.queue.len()), "muted"));
            for entry in self.queue.iter().rev().take(30) {
                let name = format!("{} — {}", entry.track.artist, entry.track.title);
                children.push(line(&name.chars().take(160).collect::<String>(), "normal"));
            }
        }
        if let Some(error) = &self.error {
            children.push(line(&format!("{}: {error}", self.tr("Ошибка", "Error")), "normal"));
        }
        let buttons = match (&self.session, &self.token) {
            (Some(_), _) if !self.queue.is_empty() => vec![button(self.tr("Отправить сейчас", "Send now"), "retry", true), button(self.tr("Выйти", "Sign out"), "sign-out", false)],
            (Some(_), _) => vec![button(self.tr("Выйти", "Sign out"), "sign-out", false)],
            (None, Some(_)) => vec![button(self.tr("Я вошёл", "I signed in"), "signed-in", true), button(self.tr("Отмена", "Cancel"), "cancel", false)],
            (None, None) if self.configured() => vec![button(self.tr("Войти через Last.fm", "Sign in with Last.fm"), "sign-in", true)],
            (None, None) => Vec::new(),
        };
        if !buttons.is_empty() {
            children.push(row(buttons));
        }
        json::object(vec![("type", json::string("column")), ("children", Value::Array(children))])
    }
}
