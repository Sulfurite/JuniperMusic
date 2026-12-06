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

#[cfg(feature = "blitz-ui")]
mod scrobbler {
    use super::*;
    use crate::desktop::plugins::{Logic, runtime, view::ViewNode};

    const T0: i64 = 1_700_000_000_000;

    fn answer(params: &BTreeMap<String, String>) -> Value {
        match params["method"].as_str() {
            "auth.getToken" => json!({"token": "TOKEN"}),
            "auth.getSession" => json!({"session": {"name": "rj", "key": "SK", "subscriber": 0}}),
            "track.updateNowPlaying" => json!({"nowplaying": {}}),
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
        assert_eq!(now_playing["duration"], "285");
        assert_eq!(now_playing["sk"], "SK");
        assert_eq!(now_playing["api_sig"], "f5160fd5c635fe436706e7fba4e7e7a4");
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

        // Paused after 100 s: not yet half of 400 s. Played on to 200 s while Last.fm is down:
        // the scrobble waits in storage.
        session.at(250_000).send(json!({"type": "playback", "playback": {"state": "paused"}}));
        assert_eq!(session.methods().len(), 5);
        session.site.lock().unwrap().offline = true;
        session.at(300_000).send(json!({"type": "playback", "playback": {"state": "playing"}}));
        session.at(400_000).send(json!({"type": "playback", "playback": {"state": "paused"}}));
        assert_eq!(session.methods().len(), 6, "{:?}", session.methods());
        assert_eq!(session.context.storage["queue"].as_array().map(Vec::len), Some(1));
        assert_eq!(session.context.storage["queue"][0]["track"], "Кукушка");
        assert!(session.view().iter().any(|line| line.starts_with("Ошибка: Скробблы ждут отправки")), "{:?}", session.view());
        assert!(session.view().contains(&"[Отправить сейчас:retry]".to_owned()));

        // It is not sent again at once, but goes out with the next try once Last.fm is back.
        session.at(410_000).send(json!({"type": "playback", "playback": {"state": "playing"}}));
        assert_eq!(session.methods().len(), 6);
        session.site.lock().unwrap().offline = false;
        session.at(420_000).send(json!({"type": "action", "id": "retry"}));
        assert_eq!(session.methods().len(), 7);
        assert_eq!(session.requests()[6]["track[0]"], "Кукушка");
        assert_eq!(session.context.storage.get("queue"), None);

        // A song of 30 s or less is never scrobbled; the next song only says it is playing.
        session.at(430_000).send(json!({"type": "track", "track": track("Интро", 30_000)}));
        session.at(470_000).send(json!({"type": "track", "track": null}));
        assert_eq!(session.methods()[7..], ["track.updateNowPlaying"]);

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
}
