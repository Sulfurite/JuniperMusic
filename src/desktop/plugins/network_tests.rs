//! The `network` permission through the host calls, and the bundled Last.fm scrobbler's logic
//! (`assets/plugins/lastfm/logic`) run in the real runtime against a fake Last.fm. The expected
//! signatures were computed with Python's hashlib, independently of the package's own MD5.

use super::{
    Call, Context, bundled,
    network::{Method, Request, Response},
};
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex},
};

fn package(id: &str) -> &'static super::Plugin {
    bundled::packages().iter().copied().find(|plugin| plugin.manifest.id == id).unwrap_or_else(|| panic!("no package {id}"))
}

/// A fake site: records what it was sent and answers with `answer`.
#[derive(Default)]
struct Fake {
    requests: Vec<Request>,
    offline: bool,
}

fn fake(context: &mut Context, answer: fn(&BTreeMap<String, String>) -> Value) -> Arc<Mutex<Fake>> {
    let site = Arc::new(Mutex::new(Fake::default()));
    let shared = site.clone();
    context.net.transport = Some(Box::new(move |request: &Request| {
        let mut site = shared.lock().unwrap();
        site.requests.push(request.clone());
        if site.offline {
            return Response::failed("нет соединения");
        }
        let body = answer(&params(request));
        Response { status: 200, headers: BTreeMap::new(), body: body.to_string(), error: None }
    }));
    site
}

/// The parameters of a request: its query, or its form body.
fn params(request: &Request) -> BTreeMap<String, String> {
    let form = match request.method {
        Method::Get => request.url.clone(),
        Method::Post => super::network::Url::parse(&format!("https://form.invalid/?{}", request.body)).unwrap(),
    };
    form.query_pairs().map(|(name, value)| (name.into_owned(), value.into_owned())).collect()
}

#[test]
fn network_calls_follow_the_permission_and_the_list() {
    let lastfm = package("lastfm");
    let mut context = Context::new(lastfm, Map::new(), VecDeque::new());
    let site = fake(&mut context, |_| json!({"ok": true}));
    let response = context.http(r#"{"url":"https://ws.audioscrobbler.com/2.0/?method=x"}"#).unwrap();
    let response: Value = serde_json::from_slice(&response).unwrap();
    assert_eq!(response["status"], 200);
    assert_eq!(response["body"], r#"{"ok":true}"#);

    for refused in [
        r#"{"url":"https://evil.example.com/"}"#,
        r#"{"url":"http://ws.audioscrobbler.com/2.0/"}"#,
        r#"{"url":"https://127.0.0.1/"}"#,
        r#"{"url":"https://[::1]/"}"#,
        r#"{"url":"https://10.0.0.1/"}"#,
        r#"{"url":"https://ws.audioscrobbler.com:8080/"}"#,
        r#"{"url":"https://last.fm/"}"#,
        r#"{"url":"https://ws.audioscrobbler.com/","headers":{"Cookie":"x"}}"#,
    ] {
        assert!(context.http(refused).is_err(), "{refused}");
    }
    assert_eq!(site.lock().unwrap().requests.len(), 1, "refused requests never reach the transport");

    // 32 requests a minute; the first was above.
    for _ in 1..super::network::PER_MINUTE {
        context.http(r#"{"url":"https://www.last.fm/"}"#).unwrap();
    }
    assert!(context.http(r#"{"url":"https://www.last.fm/"}"#).unwrap_err().contains("32"));

    // A response held for a larger buffer comes back without a second request.
    let mut context = Context::new(lastfm, Map::new(), VecDeque::new());
    let site = fake(&mut context, |_| json!({"ok": true}));
    let request = r#"{"method":"POST","url":"https://ws.audioscrobbler.com/2.0/","body":"a=1"}"#;
    let first = context.http(request).unwrap();
    context.hold_response(request.into(), first.clone());
    assert_eq!(context.http(request).unwrap(), first);
    assert_eq!(site.lock().unwrap().requests.len(), 1);
    context.http(request).unwrap();
    assert_eq!(site.lock().unwrap().requests.len(), 2, "only the next identical call reads the held response");

    // open_url: listed hosts, only for a click, once per event.
    assert!(context.open_url("https://www.last.fm/api/auth/").unwrap_err().contains("нажатие"));
    context.begin(&json!({"type": "action", "id": "sign-in"}));
    assert!(context.open_url("https://evil.example.com/").is_err());
    assert!(context.open_url("http://www.last.fm/").is_err());
    context.open_url("https://www.last.fm/api/auth/?token=1").unwrap();
    assert!(context.open_url("https://www.last.fm/").is_err());
    assert!(context.calls == [Call::OpenUrl("https://www.last.fm/api/auth/?token=1".into())]);
    context.begin(&json!({"type": "track"}));
    assert!(!context.gesture);

    // Without the permission there is no network at all.
    let other = package("queue-time");
    let mut context = Context::new(other, Map::new(), VecDeque::new());
    assert!(context.http(r#"{"url":"https://www.last.fm/"}"#).unwrap_err().contains("network"));
    context.begin(&json!({"type": "action"}));
    assert!(context.open_url("https://www.last.fm/").unwrap_err().contains("network"));
}

mod scrobbler {
    use super::*;
    use crate::desktop::plugins::{Logic, runtime, view::ViewNode};

    const T0: i64 = 1_700_000_000_000;

    fn answer(params: &BTreeMap<String, String>) -> Value {
        match params["method"].as_str() {
            "auth.getToken" => json!({"token": "TOKEN"}),
            "auth.getSession" => json!({"session": {"name": "rj", "key": "SK", "subscriber": 0}}),
            "track.updateNowPlaying" => json!({"nowplaying": {}}),
            "track.removeNowPlaying" => json!({}),
            "track.scrobble" => json!({"scrobbles": {"@attr": {"accepted": 1, "ignored": 0}}}),
            other => json!({"error": 3, "message": format!("Invalid method {other}")}),
        }
    }

    struct Session {
        logic: Box<dyn Logic>,
        context: Context,
        site: Arc<Mutex<Fake>>,
    }

    impl Session {
        fn start() -> Self {
            let plugin = package("lastfm");
            let logic = runtime::start(plugin.wasm.as_ref().expect("the package ships its logic")).unwrap();
            let mut context = Context::new(plugin, Map::new(), VecDeque::new());
            context.clock = Some(T0);
            let site = fake(&mut context, answer);
            Self { logic, context, site }
        }

        fn send(&mut self, event: Value) {
            self.context.calls.clear();
            self.context.begin(&event);
            let result = self.logic.deliver(&event, &mut self.context);
            assert_eq!(result, Ok(()), "{:?}", self.context.log);
        }

        fn at(&mut self, ms: i64) -> &mut Self {
            self.context.clock = Some(T0 + ms);
            self
        }

        fn requests(&self) -> Vec<BTreeMap<String, String>> {
            self.site.lock().unwrap().requests.iter().map(params).collect()
        }

        fn methods(&self) -> Vec<String> {
            self.requests().iter().map(|params| params["method"].clone()).collect()
        }

        /// Every text and button label of the view the package set last.
        fn view(&self) -> Vec<String> {
            fn walk(node: &ViewNode, out: &mut Vec<String>) {
                match node {
                    ViewNode::Column { children } | ViewNode::Row { children } => children.iter().for_each(|child| walk(child, out)),
                    ViewNode::Text { text, .. } | ViewNode::Heading { text } => out.push(text.clone()),
                    ViewNode::Button { label, action, .. } => out.push(format!("[{label}:{action}]")),
                    _ => {}
                }
            }
            let mut out = Vec::new();
            for call in &self.context.calls {
                if let Call::SetView(Some(view)) = call {
                    out.clear();
                    walk(view, &mut out);
                }
            }
            out
        }
    }

    fn track(title: &str, duration: u64) -> Value {
        json!({"id": title, "title": title, "artist": "Кино", "album": title, "duration": duration})
    }

    #[test]
    fn lastfm_switches_languages_and_shows_only_the_latest_thirty_pending_tracks() {
        let mut session = Session::start();
        let queue = (0..35).map(|i| json!({"artist":"Band","track":format!("Song {i}"),"timestamp":i})).collect();
        session.context.storage.insert("queue".into(), Value::Array(queue));
        session.context.storage.insert("session".into(), json!({"name":"rj","key":"SK"}));
        session.send(json!({"type":"start","language":"en","state":{"settings":{}}}));
        let view = session.view();
        assert!(view.iter().any(|s| s == "Connected as rj"));
        assert!(view.iter().any(|s| s == "Pending scrobbles: 35"));
        let titles: Vec<_> = view.iter().filter(|s| s.starts_with("Band")).collect();
        assert_eq!(titles.len(), 30);
        assert_eq!(titles[0], "Band — Song 34");
        assert_eq!(titles[29], "Band — Song 5");
        session.send(json!({"type":"settings","language":"ru","settings":{}}));
        assert!(session.view().iter().any(|s| s == "Ждут отправки: 35"));
    }

    #[test]
    fn signs_in_sends_now_playing_and_scrobbles() {
        let mut session = Session::start();
        let settings = json!({"api_key": "KEY", "api_secret": "SECRET", "scrobble": true, "now_playing": true});
        session.send(json!({"type": "start", "api": 1, "state": {
            "settings": settings, "track": track("Группа крови", 285_000), "playback": {"state": "playing"}}}));
        assert!(session.requests().is_empty(), "nothing goes out before the user signs in");
        assert!(session.view().contains(&"Не подключено".to_owned()), "{:?}", session.view());
        assert!(session.view().contains(&"[Войти через Last.fm:sign-in]".to_owned()));

        // «Войти»: a signed auth.getToken, then the auth page in the browser.
        session.at(1_000).send(json!({"type": "action", "id": "sign-in"}));
        let token = &session.requests()[0];
        assert_eq!(token["method"], "auth.getToken");
        assert_eq!(token["api_key"], "KEY");
        assert_eq!(token["format"], "json");
        assert_eq!(token["api_sig"], "66ee63a18da3c919f987b342697d913c");
        assert_eq!(session.site.lock().unwrap().requests[0].method, Method::Get);
        assert!(session.context.calls.contains(&Call::OpenUrl("https://www.last.fm/api/auth/?api_key=KEY&token=TOKEN".into())));
        assert_eq!(session.context.storage["token"], json!("TOKEN"));
        assert!(session.view().contains(&"[Я вошёл:signed-in]".to_owned()), "{:?}", session.view());

        // «Я вошёл»: auth.getSession, and now playing for the song that is on.
        session.at(2_000).send(json!({"type": "action", "id": "signed-in"}));
        assert_eq!(session.methods(), ["auth.getToken", "auth.getSession", "track.updateNowPlaying"]);
        let requests = session.requests();
        assert_eq!(requests[1]["token"], "TOKEN");
        assert_eq!(requests[1]["api_sig"], "5479efdba54a79385144dca24a423b8a");
        let now_playing = &requests[2];
        assert_eq!(now_playing["artist"], "Кино");
        assert_eq!(now_playing["track"], "Группа крови");
        assert_eq!(now_playing["duration"], "283", "remaining duration of the song");
        assert_eq!(now_playing["sk"], "SK");
        assert_eq!(now_playing["api_sig"], "26aa89da9ed6ac717debe90e6e28d438");
        assert_eq!(session.site.lock().unwrap().requests[2].method, Method::Post);
        assert_eq!(session.context.storage["session"], json!({"name": "rj", "key": "SK"}));
        assert_eq!(session.context.storage.get("token"), None);
        assert!(session.view().contains(&"Подключено как rj".to_owned()), "{:?}", session.view());
        assert!(session.context.calls.contains(&Call::Notify("Last.fm: подключено как rj".into())));

        // The song played 150 s of 285 (more than half): the next song scrobbles it.
        session.at(150_000).send(json!({"type": "track", "track": track("Кукушка", 400_000)}));
        assert_eq!(session.methods()[3..], ["track.updateNowPlaying", "track.scrobble"]);
        let scrobble = &session.requests()[4];
        assert_eq!(scrobble["artist[0]"], "Кино");
        assert_eq!(scrobble["track[0]"], "Группа крови");
        assert_eq!(scrobble["album[0]"], "Группа крови");
        assert_eq!(scrobble["timestamp[0]"], "1700000000");
        assert_eq!(scrobble["duration[0]"], "285");
        assert_eq!(scrobble["api_sig"], "776c3fc5d47b9f53cbf65de0830b4349");
        assert!(session.view().contains(&"Последний скроббл: Кино — Группа крови".to_owned()), "{:?}", session.view());
        assert_eq!(session.context.storage["last"], json!("Кино — Группа крови"));

        // Paused after 100 s: «now playing» is withdrawn, nothing is scrobbled yet.
        session.at(250_000).send(json!({"type": "playback", "playback": {"state": "paused"}}));
        assert_eq!(session.methods()[5..], ["track.removeNowPlaying"]);
        // Played on to 200 s (half of 400 s): saved as pending until the track ends or is skipped.
        session.at(300_000).send(json!({"type": "playback", "playback": {"state": "playing"}}));
        session.at(400_000).send(json!({"type": "playback", "playback": {"state": "paused"}}));
        assert_eq!(session.methods()[6..], ["track.updateNowPlaying", "track.removeNowPlaying"]);
        assert_eq!(session.context.storage.get("queue"), None);
        assert_eq!(session.context.storage["pending"]["track"], "Кукушка");

        // Skipped while Last.fm is down: the scrobble moves to the retry queue.
        session.site.lock().unwrap().offline = true;
        session.at(405_000).send(json!({"type": "track", "track": track("Интро", 30_000)}));
        assert_eq!(session.methods()[8..], ["track.scrobble"]);
        assert_eq!(session.context.storage.get("pending"), None);
        assert_eq!(session.context.storage["queue"].as_array().map(Vec::len), Some(1));
        assert_eq!(session.context.storage["queue"][0]["track"], "Кукушка");
        assert!(session.view().iter().any(|line| line.starts_with("Ошибка: Скробблы ждут отправки")), "{:?}", session.view());
        assert!(session.view().contains(&"[Отправить сейчас:retry]".to_owned()));

        // It is not sent again at once, but goes out with the next try once Last.fm is back.
        session.at(410_000).send(json!({"type": "playback", "playback": {"state": "playing"}}));
        assert_eq!(session.methods()[9..], ["track.updateNowPlaying"]);
        session.site.lock().unwrap().offline = false;
        session.at(420_000).send(json!({"type": "action", "id": "retry"}));
        assert_eq!(session.methods()[10..], ["track.scrobble"]);
        assert_eq!(session.requests()[10]["track[0]"], "Кукушка");
        assert_eq!(session.context.storage.get("queue"), None);

        // A song of 30 s or less is never scrobbled.
        session.at(470_000).send(json!({"type": "track", "track": null}));
        assert_eq!(session.methods()[11..], ["track.removeNowPlaying"]);

        // «Выйти» forgets the session.
        session.at(480_000).send(json!({"type": "action", "id": "sign-out"}));
        assert_eq!(session.context.storage.get("session"), None);
        assert!(session.view().contains(&"Не подключено".to_owned()));
    }

    #[test]
    fn a_session_last_fm_no_longer_takes_signs_the_user_out() {
        let mut session = Session::start();
        session.context.storage.insert("session".into(), json!({"name": "rj", "key": "OLD"}));
        session.context.net.transport = Some(Box::new(|_: &Request| Response {
            status: 403,
            headers: BTreeMap::new(),
            body: r#"{"error":9,"message":"Invalid session key - Please re-authenticate"}"#.into(),
            error: None,
        }));
        session.send(json!({"type": "start", "api": 1, "state": {
            "settings": {"api_key": "KEY", "api_secret": "SECRET"}, "track": track("Звезда", 200_000), "playback": {"state": "playing"}}}));
        assert_eq!(session.context.storage.get("session"), None);
        assert!(session.context.calls.contains(&Call::Notify("Last.fm: войдите снова".into())));
        assert!(session.view().contains(&"[Войти через Last.fm:sign-in]".to_owned()), "{:?}", session.view());
    }

    #[test]
    fn normalization_is_opt_in_via_settings() {
        let mut session = Session::start();
        session.context.storage.insert("session".into(), json!({"name": "rj", "key": "SK"}));
        let collab = json!({
            "id": "1",
            "title": "Get Lucky",
            "artist": "Daft Punk, Pharrell Williams & Nile Rodgers",
            "main_artist": "Daft Punk",
            "album": "Random Access Memories - Single",
            "duration": 240_000,
        });
        // Defaults keep full artist credits and album suffixes untouched even when main_artist is set.
        session.send(json!({"type": "start", "api": 1, "state": {
            "settings": {"api_key": "KEY", "api_secret": "SECRET", "scrobble": true, "now_playing": true},
            "track": collab,
            "playback": {"state": "playing", "position": 0}
        }}));
        assert_eq!(session.requests()[0]["artist"], "Daft Punk, Pharrell Williams & Nile Rodgers");
        assert_eq!(session.requests()[0]["album"], "Random Access Memories - Single");

        // Turning both toggles on prefers main_artist from Apple Music and strips album suffixes.
        session.at(1_000).send(json!({"type": "settings", "settings": {
            "api_key": "KEY", "api_secret": "SECRET", "scrobble": true, "now_playing": true,
            "first_artist": true, "strip_album_suffix": true
        }}));
        session.at(2_000).send(json!({"type": "track", "track": {
            "id": "2",
            "title": "Instant Crush",
            "artist": "Daft Punk & Julian Casablancas",
            "main_artist": "Daft Punk",
            "album": "Discovery - EP",
            "duration": 200_000,
        }}));
        assert_eq!(session.requests()[1]["artist"], "Daft Punk");
        assert_eq!(session.requests()[1]["album"], "Discovery");

        // Without main_artist, only guest markers ("feat.") are stripped; commas and "&" stay intact.
        session.at(3_000).send(json!({"type": "track", "track": {
            "id": "3",
            "title": "Concorde",
            "artist": "Black Country, New Road",
            "album": "Ants From Up There",
            "duration": 200_000,
        }}));
        assert_eq!(session.requests()[2]["artist"], "Black Country, New Road");

        session.at(4_000).send(json!({"type": "track", "track": {
            "id": "4",
            "title": "Take Care",
            "artist": "Drake feat. Rihanna",
            "album": "Take Care",
            "duration": 200_000,
        }}));
        assert_eq!(session.requests()[3]["artist"], "Drake");
    }

    #[test]
    fn repeat_buffering_pending_recovery_and_soft_remove_errors() {
        // 1. Pending scrobble saved before shutdown is recovered on next start.
        let mut session = Session::start();
        session.context.storage.insert("session".into(), json!({"name": "rj", "key": "SK"}));
        session.context.storage.insert("pending".into(), json!({
            "artist": "Кино", "track": "Звезда по имени Солнце", "album": "Звезда", "duration": 225_000, "timestamp": 1_699_999_000
        }));
        session.send(json!({"type": "start", "api": 1, "state": {
            "settings": {"api_key": "KEY", "api_secret": "SECRET", "scrobble": true, "now_playing": true},
            "track": track("Перемен", 100_000),
            "playback": {"state": "playing", "position": 0}
        }}));
        assert_eq!(session.methods(), ["track.updateNowPlaying", "track.scrobble"]);
        assert_eq!(session.requests()[1]["track[0]"], "Звезда по имени Солнце");
        assert_eq!(session.context.storage.get("pending"), None);

        // 2. Buffering does not withdraw «now playing».
        session.at(20_000).send(json!({"type": "playback", "playback": {"state": "buffering", "position": 20_000}}));
        assert_eq!(session.methods().len(), 2);
        session.at(25_000).send(json!({"type": "playback", "playback": {"state": "playing", "position": 20_000}}));
        assert_eq!(session.methods().len(), 2, "buffering kept now playing active");

        // 3. Repeat-one loop: after crossing 50s threshold, looping back to 0s scrobbles play #1 and starts play #2.
        session.at(80_000).send(json!({"type": "playback", "playback": {"state": "playing", "position": 0}}));
        assert_eq!(session.methods()[2..], ["track.updateNowPlaying", "track.scrobble"]);
        assert_eq!(session.requests()[3]["track[0]"], "Перемен");
        // Play #2 crosses threshold and ends naturally without double-scrobbling on track change.
        session.at(140_000).send(json!({"type": "playback", "playback": {"state": "ended", "position": 100_000}}));
        assert_eq!(session.methods()[4..], ["track.removeNowPlaying", "track.scrobble"]);
        session.at(141_000).send(json!({"type": "track", "track": track("Спокойная ночь", 200_000)}));
        assert!(session.methods()[6..].is_empty(), "already scrobbled on ended; paused so no new now playing: {:?}", session.methods());

        // 4. Fast skip before threshold never scrobbles.
        session.at(142_000).send(json!({"type": "playback", "playback": {"state": "playing", "position": 0}}));
        session.at(152_000).send(json!({"type": "track", "track": track("Пачка сигарет", 200_000)}));
        assert_eq!(session.methods()[6..], ["track.updateNowPlaying", "track.updateNowPlaying"]);

        // 5. If Last.fm rejects undocumented track.removeNowPlaying (code 3), UI stays clean and it stops retrying.
        let mut soft = Session::start();
        soft.context.storage.insert("session".into(), json!({"name": "rj", "key": "SK"}));
        soft.site = fake(&mut soft.context, |params| match params["method"].as_str() {
            "track.updateNowPlaying" => json!({"nowplaying": {}}),
            "track.removeNowPlaying" => json!({"error": 3, "message": "Invalid method"}),
            _ => json!({"ok": true}),
        });
        soft.send(json!({"type": "start", "api": 1, "state": {
            "settings": {"api_key": "KEY", "api_secret": "SECRET", "scrobble": true, "now_playing": true},
            "track": track("Перемен", 100_000),
            "playback": {"state": "playing", "position": 0}
        }}));
        soft.at(5_000).send(json!({"type": "playback", "playback": {"state": "paused", "position": 5_000}}));
        assert!(!soft.view().iter().any(|line| line.starts_with("Ошибка:")), "{:?}", soft.view());
        assert_eq!(soft.methods(), ["track.updateNowPlaying", "track.removeNowPlaying"]);
        // Next play + pause skips track.removeNowPlaying once marked unsupported.
        soft.at(10_000).send(json!({"type": "playback", "playback": {"state": "playing", "position": 5_000}}));
        soft.at(15_000).send(json!({"type": "playback", "playback": {"state": "paused", "position": 10_000}}));
        assert_eq!(soft.methods(), ["track.updateNowPlaying", "track.removeNowPlaying", "track.updateNowPlaying"]);
    }
}

mod listenbrainz {
    use super::*;
    use crate::desktop::plugins::{Logic, runtime};

    const T0: i64 = 1_700_000_000_000;

    #[derive(Default)]
    struct LbSite {
        requests: Vec<Request>,
        offline: bool,
        invalid_token: bool,
    }

    struct Session {
        logic: Box<dyn Logic>,
        context: Context,
        site: Arc<Mutex<LbSite>>,
    }

    impl Session {
        fn start() -> Self {
            let plugin = package("listenbrainz");
            let logic = runtime::start(plugin.wasm.as_ref().expect("listenbrainz wasm")).unwrap();
            let mut context = Context::new(plugin, Map::new(), VecDeque::new());
            context.clock = Some(T0);
            let site = Arc::new(Mutex::new(LbSite::default()));
            let shared = site.clone();
            context.net.transport = Some(Box::new(move |req: &Request| {
                let mut site = shared.lock().unwrap();
                site.requests.push(req.clone());
                if site.offline {
                    return Response::failed("нет соединения");
                }
                if site.invalid_token {
                    return Response {
                        status: 401,
                        headers: BTreeMap::new(),
                        body: json!({"code": 401, "error": "Invalid token"}).to_string(),
                        error: None,
                    };
                }
                if req.url.path().ends_with("/validate-token") {
                    Response {
                        status: 200,
                        headers: BTreeMap::new(),
                        body: json!({"valid": true, "user_name": "sulfur_lb"}).to_string(),
                        error: None,
                    }
                } else {
                    Response {
                        status: 200,
                        headers: BTreeMap::new(),
                        body: json!({"status": "ok"}).to_string(),
                        error: None,
                    }
                }
            }));
            Self { logic, context, site }
        }

        fn send(&mut self, event: Value) {
            self.context.calls.clear();
            self.context.begin(&event);
            let result = self.logic.deliver(&event, &mut self.context);
            assert_eq!(result, Ok(()), "{:?}", self.context.log);
        }

        fn at(&mut self, ms: i64) -> &mut Self {
            self.context.clock = Some(T0 + ms);
            self
        }

        fn requests(&self) -> Vec<Request> {
            self.site.lock().unwrap().requests.clone()
        }
    }

    #[test]
    fn listenbrainz_validates_sends_playing_now_scrobbles_with_main_artist_and_retries_offline() {
        let mut s = Session::start();
        let track1 = json!({
            "title": "Roygbiv",
            "artist": "Boards of Canada, Guest",
            "main_artist": "Boards of Canada",
            "album": "MHTRTC - EP",
            "duration": 150_000
        });
        s.send(json!({
            "type": "start",
            "api": 1,
            "state": {
                "settings": {
                    "user_token": "LB_TOKEN_123",
                    "scrobble": true,
                    "now_playing": true,
                    "first_artist": true,
                    "strip_album_suffix": true
                },
                "track": track1,
                "playback": {"state": "playing", "position": 0}
            }
        }));
        let reqs = s.requests();
        assert_eq!(reqs.len(), 2, "validate-token + playing_now");
        assert!(reqs[0].url.path().ends_with("/1/validate-token"));
        assert!(reqs[0].headers.iter().any(|(k, v)| k.eq_ignore_ascii_case("authorization") && v == "Token LB_TOKEN_123"));
        let np_body: Value = serde_json::from_str(&reqs[1].body).unwrap();
        assert_eq!(np_body["listen_type"], "playing_now");
        assert_eq!(np_body["payload"][0]["track_metadata"]["artist_name"], "Boards of Canada");
        assert_eq!(np_body["payload"][0]["track_metadata"]["release_name"], "MHTRTC");

        // Go offline, cross 50% threshold (75s), skip to track2, then cross threshold on track2.
        s.site.lock().unwrap().offline = true;
        let track2 = json!({
            "title": "Dayvan Cowboy",
            "artist": "Boards of Canada",
            "album": "The Campfire Headphase",
            "duration": 120_000
        });
        s.at(80_000).send(json!({"type": "track", "track": track2}));
        s.at(150_000).send(json!({"type": "playback", "playback": {"state": "ended", "position": 120_000}}));

        // Come back online and press retry: both queued listens go out as a single `import` batch.
        s.site.lock().unwrap().offline = false;
        s.at(151_000).send(json!({"type": "action", "id": "retry"}));
        let final_reqs = s.requests();
        let last = final_reqs.last().unwrap();
        let body: Value = serde_json::from_str(&last.body).unwrap();
        assert_eq!(body["listen_type"], "import");
        assert_eq!(body["payload"].as_array().unwrap().len(), 2);
        assert_eq!(body["payload"][0]["track_metadata"]["track_name"], "Roygbiv");
        assert_eq!(body["payload"][1]["track_metadata"]["track_name"], "Dayvan Cowboy");
    }
}
