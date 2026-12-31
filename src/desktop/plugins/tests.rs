//! The plugin API end to end: the example packages in `examples/plugins` load from disk, broken
//! ones are refused with a reason, events and host calls follow the permissions, and in the
//! whole app (headless) the extension's page, styles and menu item and the theme's tokens work.

use super::*;
use crate::{
    desktop::marketplace::{Item, Sort, Tab, listed},
    lyrics::{Line, Lyrics, LyricsContent, Provider},
    model::{Settings, Track},
};
use std::{cell::RefCell, sync::{Arc, Mutex}};

pub(in crate::desktop) const EXTENSION: &str = "dev.example.now-playing";
pub(in crate::desktop) const THEME: &str = "dev.example.rose-quartz";

pub(in crate::desktop) fn examples() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/plugins")
}

thread_local! {
    static FIXTURE: RefCell<Option<Player>> = const { RefCell::new(None) };
}

/// The player `App` starts with in these tests.
pub(in crate::desktop) fn fixture_player() -> Option<Player> {
    FIXTURE.take()
}

/// Makes `player` the one the next `App` on this thread starts with.
pub(in crate::desktop) fn set_fixture(player: Player) {
    FIXTURE.set(Some(player));
}

fn track(id: &str, title: &str) -> Track {
    Track {
        id: id.into(),
        store: "us".into(),
        title: title.into(),
        artist: "Исполнитель".into(),
        album: "Альбом".into(),
        duration: 200_000,
        ..Track::default()
    }
}

fn settings_file() -> PathBuf {
    let folder = std::env::temp_dir().join(format!("juniper-plugins-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&folder);
    folder.join("settings.json")
}

/// A player with the example packages loaded and `enabled` turned on, playing nothing yet.
fn player(enabled: &[&str]) -> Player {
    let mut settings = Settings::default();
    settings.discord_enabled = false;
    settings.queue.current = Some(track("1", "Первая песня"));
    for id in enabled {
        settings.extensions.plugins.insert((*id).into(), PluginState { enabled: true, ..PluginState::default() });
    }
    let mut player = Player::from_settings(settings, settings_file(), None);
    player.plugins.load(&examples());
    player
}

/// Logic written in Rust for the tests: records the events it gets and answers with `script`.
struct Recorder {
    events: Arc<Mutex<Vec<Value>>>,
    script: fn(&Value, &mut Context) -> Result<(), String>,
}

impl Logic for Recorder {
    fn deliver(&mut self, event: &Value, context: &mut Context) -> Result<(), String> {
        self.events.lock().unwrap().push(event.clone());
        (self.script)(event, context)
    }
}

impl Host {
    /// Runs `logic` for an enabled package, as if its `main` had started.
    fn attach(&mut self, plugin: &'static Plugin, logic: Box<dyn Logic>, settings: Map<String, Value>, storage: Map<String, Value>) {
        let worker = Worker::spawn(plugin, move || Ok(logic), storage.clone(), VecDeque::new(), None).unwrap();
        self.running.insert(plugin.id(), Running { worker: Some(worker), settings, storage, language: crate::i18n::current().code(), ..Running::default() });
    }
}

fn recorder(player: &mut Player, id: &str, script: fn(&Value, &mut Context) -> Result<(), String>) -> Arc<Mutex<Vec<Value>>> {
    let events = Arc::new(Mutex::new(Vec::new()));
    let plugin = player.plugins.find(id).unwrap();
    let settings = plugin.settings(player.settings.extensions.plugins.get(id));
    player.plugins.attach(plugin, Box::new(Recorder { events: events.clone(), script }), settings, Map::new());
    events
}

/// Syncs until the packages' threads have answered every event, and applies their answers.
pub(in crate::desktop) fn settle(player: &mut Player) -> Outcome {
    let mut outcome = Host::sync(player);
    let started = Instant::now();
    while player.plugins.in_flight() > 0 {
        assert!(started.elapsed() < Duration::from_secs(60), "a package did not answer");
        std::thread::sleep(Duration::from_millis(1));
        let more = Host::sync(player);
        outcome.structural |= more.structural;
        outcome.playback |= more.playback;
    }
    outcome
}

fn types(events: &Arc<Mutex<Vec<Value>>>) -> Vec<String> {
    events.lock().unwrap().iter().map(|event| event["type"].as_str().unwrap().to_owned()).collect()
}

fn write(folder: &Path, files: &[(&str, &str)]) {
    std::fs::create_dir_all(folder).unwrap();
    for (name, text) in files {
        std::fs::write(folder.join(name), text).unwrap();
    }
}

fn manifest(id: &str, extra: &str) -> String {
    format!(r#"{{"api":1,"id":"{id}","kind":"extension","name":"Test","version":"1.0.0","author":"Tests"{extra}}}"#)
}

#[test]
fn the_examples_load_from_disk() {
    let (packages, problems) = scan(&examples());
    assert!(problems.is_empty(), "{problems:?}");
    let ids = packages.iter().map(|plugin| plugin.manifest.id.as_str()).collect::<Vec<_>>();
    assert_eq!(ids, [EXTENSION, THEME]);

    let extension = packages[0];
    assert_eq!(extension.manifest.kind, Kind::Extension);
    assert!(extension.allows(Permission::NowPlaying) && extension.allows(Permission::PlaybackControl));
    assert!(!extension.allows(Permission::Lyrics) && !extension.allows(Permission::Navigation));
    assert!(extension.css.contains(".plugin-page[data-plugin=\"dev.example.now-playing\"]"));
    assert!(!extension.css.contains("/*"), "comments are dropped");
    assert!(extension.manifest.contributes.page.is_some());
    assert!(extension.wasm.as_ref().is_some_and(|wasm| wasm.starts_with(b"\0asm")));
    assert_eq!(extension.manifest.contributes.menu[0].id, "remember");

    let theme = packages[1];
    assert!(theme.is_theme() && theme.wasm.is_none());
    assert!(theme.tokens().contains("--accent:#d6336c;") && theme.tokens().contains("--now-radius:14px;"));
    assert!(theme.css.contains("data-plugin-theme=\"dev.example.rose-quartz\""));
    for plugin in packages {
        assert!(plugin.preview.as_ref().unwrap().starts_with(b"\x89PNG"));
        assert!(preview(&plugin.manifest.id).is_some(), "the card preview is served");
    }
    assert!(preview("dev.example.missing").is_none());
}

#[test]
fn rescans_share_unchanged_packages_and_see_nested_styles() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("nested");
    write(&path, &[("plugin.json", &manifest("dev.test.nested", r#","styles":["assets/ui.css"]"#))]);
    write(&path.join("assets"), &[("ui.css", ".a { color: red }")]);
    let mut host = Host::default();
    host.load(root.path());
    let first = host.find("dev.test.nested").unwrap();
    host.load(root.path());
    assert_eq!(host.find("dev.test.nested"), Some(first));
    write(&path.join("assets"), &[("ui.css", ".a { color: blue }")]);
    host.load(root.path());
    let second = host.find("dev.test.nested").unwrap();
    assert_ne!(first, second);
    assert!(second.css.contains("blue"));
}

#[test]
fn broken_packages_are_listed_with_their_reason_and_never_load() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("plugins");
    write(&root.path().join("outside"), &[("secret.css", ".a { color: red }")]);
    write(&folder.join("a-good"), &[("plugin.json", &manifest("dev.test.good", r#","styles":["s.css"]"#)), ("s.css", ".a { color: red }")]);
    write(&folder.join("b-duplicate"), &[("plugin.json", &manifest("dev.test.good", ""))]);
    write(&folder.join("c-no-manifest"), &[("readme.txt", "hi")]);
    write(&folder.join("d-bad-json"), &[("plugin.json", "{ not json")]);
    write(&folder.join("e-escape"), &[("plugin.json", &manifest("dev.test.escape", r#","styles":["../../outside/secret.css"]"#))]);
    write(&folder.join("f-network"), &[
        ("plugin.json", &manifest("dev.test.network", r#","styles":["s.css"]"#)),
        ("s.css", "input[value^='a'] { background: url(https://example.test/?a) }"),
    ]);
    write(&folder.join("g-fake-wasm"), &[("plugin.json", &manifest("dev.test.wasm", r#","main":"main.wasm""#)), ("main.wasm", "not wasm")]);
    write(&folder.join("h-future"), &[("plugin.json", &manifest("dev.test.future", "").replace("\"api\":1", "\"api\":9"))]);
    write(&folder.join(".hidden"), &[("plugin.json", "{}")]);
    #[cfg(unix)]
    {
        write(&folder.join("i-link"), &[("plugin.json", &manifest("dev.test.link", r#","styles":["s.css"]"#))]);
        std::os::unix::fs::symlink(root.path().join("outside/secret.css"), folder.join("i-link/s.css")).unwrap();
    }

    let (packages, problems) = scan(&folder);
    assert_eq!(packages.iter().map(|plugin| plugin.manifest.id.as_str()).collect::<Vec<_>>(), ["dev.test.good"]);
    let reason = |name: &str| problems.iter().find(|problem| problem.folder == name).map(|problem| problem.reason.clone()).unwrap_or_default();
    assert!(reason("b-duplicate").contains("уже занят"), "{problems:?}");
    assert!(reason("c-no-manifest").contains("plugin.json"), "{problems:?}");
    assert!(reason("d-bad-json").starts_with("plugin.json"), "{problems:?}");
    assert!(reason("e-escape").contains("внутрь пакета"), "{problems:?}");
    assert!(reason("f-network").contains("сеть"), "{problems:?}");
    assert!(reason("g-fake-wasm").contains("WebAssembly"), "{problems:?}");
    assert!(reason("h-future").contains("версия API"), "{problems:?}");
    #[cfg(unix)]
    assert!(reason("i-link").contains("за пределы пакета"), "{problems:?}");
    assert!(!problems.iter().any(|problem| problem.folder == ".hidden"));
    // A missing folder is an empty catalogue, not an error.
    assert_eq!(scan(&root.path().join("missing")).0.len(), 0);
}

#[test]
fn templates_see_only_what_the_permissions_grant() {
    let mut player = player(&[EXTENSION]);
    player.state.status = Playback::Playing;
    let extension = player.plugins.find(EXTENSION).unwrap();
    let theme = player.plugins.find(THEME).unwrap();
    let snapshot = Snapshot::of(&player);
    let scope = scope(extension, &snapshot, &extension.settings(None));
    assert_eq!(scope["track"]["title"], "Первая песня");
    assert_eq!(scope["playback"]["state"], "playing");
    assert_eq!(scope["settings"]["greeting"], "Сейчас играет");
    assert!(scope.get("lyrics").is_none() && scope.get("view").is_none());
    let scope = super::scope(theme, &snapshot, &Map::new());
    assert!(scope.get("track").is_none() && scope.get("playback").is_none());
    // Nothing about the account is ever in the scope.
    let text = serde_json::to_string(&super::scope(extension, &snapshot, &Map::new())).unwrap();
    for secret in ["token", "cookie", "session", "password", "storefront"] {
        assert!(!text.to_lowercase().contains(secret), "{secret} in {text}");
    }
}

#[test]
fn host_calls_check_the_permissions() {
    let mut player = player(&[]);
    let extension = player.plugins.find(EXTENSION).unwrap();
    let theme = player.plugins.find(THEME).unwrap();
    let mut context = Context::new(extension, Map::new(), VecDeque::new());
    assert!(context.notify("Привет").is_ok());
    assert!(context.player("next").is_ok() && context.player("player:toggle").is_ok());
    assert!(context.player("delete-library").is_err());
    assert!(context.navigate("settings").unwrap_err().contains("navigation"));
    assert!(context.set_view(r#"{"type":"text","text":"x"}"#).is_ok());
    assert!(context.set_view(r#"{"type":"html","html":"<b>"}"#).is_err());
    assert!(context.storage_set("count", json!(3)).is_ok());
    assert_eq!(context.storage_get("count").unwrap(), json!(3));
    assert!(context.storage_set("../x", json!(1)).is_err());
    assert!(context.storage_set("big", json!("x".repeat(MAX_STORAGE))).is_err());
    assert_eq!(context.storage_get("big").unwrap(), Value::Null, "a refused write leaves nothing behind");
    for _ in 0..60 {
        context.log("строка");
    }
    let calls = context.calls.len();
    assert_eq!(calls, 4);
    assert_eq!(context.log.len(), LOG_LINES);

    let mut context = Context::new(theme, Map::new(), VecDeque::new());
    assert!(context.notify("x").is_err() && context.player("next").is_err() && context.storage_get("a").is_err());
    assert!(context.set_view("null").is_err(), "a theme has no page");
    player.plugins.notice = None;
}

#[test]
fn events_follow_the_app_and_the_permissions() {
    let mut player = player(&[EXTENSION]);
    let events = recorder(&mut player, EXTENSION, |_, _| Ok(()));
    settle(&mut player);
    assert!(types(&events).is_empty(), "the first sync only takes a snapshot");

    player.settings.queue.current = Some(track("2", "Вторая песня"));
    player.state.status = Playback::Playing;
    player.view = View::Library;
    player.lyrics = Some(Ok(Arc::new(Lyrics::new(
        LyricsContent::Timed(vec![Line { time: 0, end: None, text: "Строка".into(), words: vec![], background: vec![], opposite_aligned: false, romanized: None, translated: None }]),
        Provider::Lrclib,
    ))));
    settle(&mut player);
    // now-playing: the song and playback; no lyrics or navigation permission.
    assert_eq!(types(&events), ["track", "playback"]);
    assert_eq!(events.lock().unwrap()[0]["track"]["title"], "Вторая песня");
    assert_eq!(events.lock().unwrap()[1]["playback"]["state"], "playing");

    // If main_artist resolves after a track was already sent (e.g. startup before catalog connected),
    // `now-playing` plugins receive an updated track event once it arrives.
    player.plugins.receive_main_artist("2".into(), Some("Первый артист".into()));
    settle(&mut player);
    assert_eq!(types(&events)[2], "track");
    assert_eq!(events.lock().unwrap()[2]["track"]["id"], "2");
    assert_eq!(events.lock().unwrap()[2]["track"]["main_artist"], "Первый артист");

    // A cached Apple Music main_artist is passed in the now-playing track snapshot.
    player.plugins.receive_main_artist("42".into(), Some("Black Country, New Road".into()));
    let mut collab = track("42", "Четвёртая песня");
    collab.artist = "Black Country, New Road & Guest".into();
    player.settings.queue.current = Some(collab);
    settle(&mut player);
    assert_eq!(types(&events)[3], "track");
    assert_eq!(events.lock().unwrap()[3]["track"]["main_artist"], "Black Country, New Road");

    // Themes and plugins without `now-playing` still never see `main_artist` or track data.
    let theme = player.plugins.find(THEME).unwrap();
    assert!(scope(theme, &Snapshot::of(&player), &Map::new()).get("track").is_none());

    player.settings.extensions.plugins.get_mut(EXTENSION).unwrap().settings.insert("announce".into(), json!(true));
    settle(&mut player);
    assert_eq!(types(&events)[4], "settings");
    assert_eq!(events.lock().unwrap()[4]["settings"]["announce"], true);

    // Turning a package off stops it; turning it on starts it with a `start` event.
    player.settings.extensions.plugins.get_mut(EXTENSION).unwrap().enabled = false;
    settle(&mut player);
    assert!(player.plugins.running.is_empty());
}

#[test]
fn a_package_with_lyrics_and_navigation_sees_them() {
    let root = tempfile::tempdir().unwrap();
    write(&root.path().join("watcher"), &[("plugin.json", &manifest("dev.test.watcher", r#","permissions":["lyrics","navigation"]"#))]);
    let mut player = player(&[]);
    player.plugins.load(root.path());
    player.settings.extensions.plugins.insert("dev.test.watcher".into(), PluginState { enabled: true, ..PluginState::default() });
    settle(&mut player);
    let events = recorder(&mut player, "dev.test.watcher", |_, _| Ok(()));
    player.view = View::Queue;
    player.settings.queue.current = Some(track("3", "Третья"));
    player.lyrics = Some(Ok(Arc::new(Lyrics::new(
        LyricsContent::Timed(vec![Line { time: 0, end: None, text: "Поём".into(), words: vec![], background: vec![], opposite_aligned: false, romanized: None, translated: None }]),
        Provider::Lrclib,
    ))));
    settle(&mut player);
    assert_eq!(types(&events), ["lyrics", "navigation"]);
    assert_eq!(events.lock().unwrap()[0]["lyrics"]["line"], "Поём");
    assert_eq!(events.lock().unwrap()[1]["view"], "queue");
}

#[test]
fn calls_reach_the_app_and_a_forbidden_one_stops_the_package() {
    let mut player = player(&[EXTENSION]);
    let events = recorder(&mut player, EXTENSION, |event, context| {
        match event["id"].as_str() {
            Some("hello") => {
                context.notify("Привет")?;
                context.set_view(r#"{"type":"column","children":[{"type":"text","text":"Своя страница"}]}"#)?;
                context.storage_set("seen", json!(true))?;
            }
            Some("away") => context.navigate("settings")?,
            _ => {}
        }
        Ok(())
    });
    let extension = player.plugins.find(EXTENSION).unwrap();
    ui::run_action(&mut player, extension, "hello");
    settle(&mut player);
    assert_eq!(types(&events), ["action"]);
    assert_eq!(player.plugins.notice.as_ref().map(|(text, _)| text.as_str()), Some("Now Playing Card: Привет"));
    assert!(matches!(player.plugins.view(extension), Some(ViewNode::Column { .. })));
    assert_eq!(player.plugins.running[EXTENSION].storage["seen"], json!(true));

    // Player actions from the page are carried out by the app; without Apple Music it says so.
    ui::run_action(&mut player, extension, "player:toggle");
    settle(&mut player);
    assert!(player.notice.is_some_and(|(text, _)| text.contains("Apple Music")));

    ui::run_action(&mut player, extension, "away");
    settle(&mut player);
    assert!(player.plugins.error(extension).unwrap().contains("navigation"));
    assert!(player.view != View::Settings);
    ui::run_action(&mut player, extension, "hello");
    settle(&mut player);
    assert_eq!(types(&events).len(), 2, "a stopped package gets no more events");
}

#[test]
fn the_catalogue_lists_installed_packages_beside_the_built_in_items() {
    let mut player = player(&[]);
    let extension = Item(player.plugins.find(EXTENSION).unwrap());
    let theme = Item(player.plugins.find(THEME).unwrap());
    assert!(listed(&player, Tab::Extensions, Sort::Name, "").contains(&extension));
    assert!(listed(&player, Tab::Themes, Sort::Name, "").contains(&theme));
    assert!(!listed(&player, Tab::Themes, Sort::Name, "").contains(&extension));
    assert_eq!(listed(&player, Tab::Extensions, Sort::Name, "сторонний"), [extension]);
    assert_eq!(listed(&player, Tab::Themes, Sort::Name, "rose"), [theme]);
    assert!(!listed(&player, Tab::Installed, Sort::Name, "").contains(&extension));

    extension.set(&mut player, true);
    assert!(extension.installed(&player));
    assert!(player.plugins.running.contains_key(EXTENSION), "installing starts it");
    assert!(listed(&player, Tab::Installed, Sort::Name, "").contains(&extension));

    // A third-party theme replaces the palette; a built-in palette replaces it back.
    theme.set(&mut player, true);
    assert!(theme.installed(&player));
    assert!(!Item(player.plugins.find("theme-default").unwrap()).installed(&player));
    Item(player.plugins.find("theme-sharkblue").unwrap()).set(&mut player, true);
    assert!(!theme.installed(&player));
    theme.set(&mut player, true);
    theme.set(&mut player, false);
    assert!(Item(player.plugins.find("theme-default").unwrap()).installed(&player));

    // A theme whose package was removed falls back to the palette.
    theme.set(&mut player, true);
    player.plugins.load(&std::env::temp_dir().join("juniper-no-plugins-here"));
    assert!(player.plugins.active_theme(&player.settings).is_none());
    Host::sync(&mut player);
    assert!(Item(player.plugins.find("theme-default").unwrap()).installed(&player));
}

#[test]
fn saved_package_settings_survive_a_restart() {
    let mut settings = Settings::default();
    settings.extensions.plugins.insert(EXTENSION.into(), PluginState { enabled: true, settings: [("greeting".to_owned(), json!("Играет"))].into_iter().collect() });
    settings.extensions.plugin_theme = Some(THEME.into());
    let file = tempfile::tempdir().unwrap();
    let path = file.path().join("settings.json");
    settings.save(&path).unwrap();
    let loaded = Settings::load(&path);
    assert_eq!(loaded.extensions.plugins[EXTENSION].settings["greeting"], "Играет");
    assert_eq!(loaded.extensions.plugin_theme.as_deref(), Some(THEME));
    // Settings written before the plugin API load with no packages.
    std::fs::write(&path, r#"{"extensions":{"cosmic_sky":true}}"#).unwrap();
    assert!(Settings::load(&path).extensions.plugins.is_empty());
}

/// The example extension's WebAssembly logic (`examples/plugins/now-playing/logic`) and the
/// limits of the runtime, with modules assembled by hand.
mod wasm {
    use super::*;

    fn running(player: &Player) -> &Running {
        &player.plugins.running[EXTENSION]
    }

    fn view_texts(player: &Player) -> Vec<String> {
        let plugin = player.plugins.find(EXTENSION).unwrap();
        fn walk(node: &ViewNode, out: &mut Vec<String>) {
            match node {
                ViewNode::Column { children } | ViewNode::Row { children } => children.iter().for_each(|child| walk(child, out)),
                ViewNode::Text { text, .. } | ViewNode::Heading { text } => out.push(text.clone()),
                _ => {}
            }
        }
        let mut out = Vec::new();
        walk(&player.plugins.view(plugin).unwrap(), &mut out);
        out
    }

    #[test]
    fn the_example_logic_counts_songs_remembers_them_and_announces_them() {
        let mut player = player(&[EXTENSION]);
        settle(&mut player);
        assert!(player.plugins.error(player.plugins.find(EXTENSION).unwrap()).is_none(), "{:?}", running(&player).log);
        assert!(running(&player).log.iter().any(|line| line.contains("запущено, песен прослушано: 0")), "{:?}", running(&player).log);
        assert!(view_texts(&player).contains(&"Прослушано песен: 0".to_owned()));

        // A new song is counted and saved.
        player.settings.queue.current = Some(track("2", "Вторая песня"));
        settle(&mut player);
        assert_eq!(running(&player).storage["played"], json!(1));
        assert!(view_texts(&player).contains(&"Прослушано песен: 1".to_owned()));
        assert!(player.plugins.notice.is_none(), "announcing is off by default");

        // With the setting on, the next song is announced.
        player.settings.extensions.plugins.get_mut(EXTENSION).unwrap().settings.insert("announce".into(), json!(true));
        player.settings.queue.current = Some(track("3", "Третья \"песня\""));
        settle(&mut player);
        assert_eq!(player.plugins.notice.as_ref().unwrap().0, "Now Playing Card: Сейчас играет: Третья \"песня\" — Исполнитель");

        // The song menu item remembers a song.
        let plugin = player.plugins.find(EXTENSION).unwrap();
        player.plugins.queue(plugin, json!({"type": "menu", "id": "remember", "track": {"id": "9", "title": "Любимая", "artist": "А", "album": "Б", "duration": 1}}));
        settle(&mut player);
        assert_eq!(player.plugins.notice.as_ref().unwrap().0, "Now Playing Card: Запомнили «Любимая»");
        assert!(view_texts(&player).contains(&"♪ Любимая".to_owned()), "{:?}", view_texts(&player));
        assert_eq!(running(&player).storage["remembered"], json!("Любимая"));

        // After a restart the count and the list come back from storage.
        let storage = running(&player).storage.clone();
        let mut restarted = super::player(&[EXTENSION]);
        let plugin = restarted.plugins.find(EXTENSION).unwrap();
        let logic = runtime::start(plugin.wasm.as_ref().unwrap()).unwrap();
        restarted.plugins.attach(plugin, logic, Map::new(), storage);
        restarted.plugins.queue(plugin, json!({"type": "start", "api": 1, "state": {"settings": {}}}));
        settle(&mut restarted);
        assert!(view_texts(&restarted).contains(&"Прослушано песен: 2".to_owned()), "{:?}", view_texts(&restarted));
        assert!(view_texts(&restarted).contains(&"♪ Любимая".to_owned()));
    }

    fn leb(mut value: u32, out: &mut Vec<u8>) {
        loop {
            let byte = (value & 0x7f) as u8;
            value >>= 7;
            if value == 0 {
                out.push(byte);
                return;
            }
            out.push(byte | 0x80);
        }
    }

    fn section(id: u8, contents: &[u8], out: &mut Vec<u8>) {
        out.push(id);
        leb(contents.len() as u32, out);
        out.extend_from_slice(contents);
    }

    fn name(text: &str, out: &mut Vec<u8>) {
        leb(text.len() as u32, out);
        out.extend_from_slice(text.as_bytes());
    }

    /// A module exporting `memory` (`pages` of 64 KiB), `juniper_alloc` and `juniper_event`,
    /// whose event handler is `event` (instructions, without `end`), optionally importing
    /// `import` from the `juniper` module.
    fn module(pages: u32, event: &[u8], import: Option<&str>, exports: bool) -> Vec<u8> {
        const I32: u8 = 0x7f;
        let mut out = b"\0asm\x01\0\0\0".to_vec();
        // Types: (i32) -> i32 and (i32, i32) -> i32.
        section(1, &[2, 0x60, 1, I32, 1, I32, 0x60, 2, I32, I32, 1, I32], &mut out);
        let imported = u32::from(import.is_some());
        if let Some(import) = import {
            let mut contents = vec![1];
            name("juniper", &mut contents);
            name(import, &mut contents);
            contents.extend_from_slice(&[0x00, 0]);
            section(2, &contents, &mut out);
        }
        section(3, &[2, 0, 1], &mut out);
        let mut memory = vec![1, 0x00];
        leb(pages, &mut memory);
        section(5, &memory, &mut out);
        let mut contents = Vec::new();
        if exports {
            contents.push(3);
            name("memory", &mut contents);
            contents.extend_from_slice(&[0x02, 0]);
            name("juniper_alloc", &mut contents);
            contents.extend_from_slice(&[0x00, imported as u8]);
            name("juniper_event", &mut contents);
            contents.extend_from_slice(&[0x00, imported as u8 + 1]);
        } else {
            contents.push(0);
        }
        section(7, &contents, &mut out);
        let alloc = [0x00, 0x41, 0x10, 0x0b]; // no locals; i32.const 16
        let mut body = vec![0x00];
        body.extend_from_slice(event);
        body.push(0x0b);
        let mut code = vec![2];
        leb(alloc.len() as u32, &mut code);
        code.extend_from_slice(&alloc);
        leb(body.len() as u32, &mut code);
        code.extend_from_slice(&body);
        section(10, &code, &mut out);
        out
    }

    const RETURN_ZERO: &[u8] = &[0x41, 0x00];
    /// `loop br 0 end`, then `i32.const 0`.
    const FOREVER: &[u8] = &[0x03, 0x40, 0x0c, 0x00, 0x0b, 0x41, 0x00];

    fn deliver(wasm: &[u8]) -> Result<(), String> {
        let player = player(&[]);
        let plugin = player.plugins.find(EXTENSION).unwrap();
        let mut logic = runtime::start(wasm)?;
        let mut context = Context::new(plugin, Map::new(), VecDeque::new());
        logic.deliver(&json!({"type": "start"}), &mut context)
    }

    #[test]
    fn the_runtime_holds_modules_to_their_limits() {
        assert_eq!(deliver(&module(1, RETURN_ZERO, None, true)), Ok(()));
        // A handler that never ends runs out of fuel instead of freezing the app.
        let started = Instant::now();
        assert!(deliver(&module(1, FOREVER, None, true)).unwrap_err().contains("лимит вычислений"));
        assert!(started.elapsed() < Duration::from_secs(20));
        // More memory than allowed, from the start.
        let pages = (runtime::MEMORY / 65_536) as u32 + 1;
        assert!(deliver(&module(pages, RETURN_ZERO, None, true)).is_err());
        // memory.grow past the limit fails inside the module (-1), it does not get the memory.
        let grow = [0x41, 0x80, 0x02, 0x40, 0x00, 0x41, 0x7f, 0x46, 0x45]; // memory.grow(256) == -1, negated
        assert_eq!(deliver(&module(1, &grow, None, true)), Ok(()), "growing by 16 MiB is refused, so the result is 0");
        // Nonzero from juniper_event stops the package.
        assert!(deliver(&module(1, &[0x41, 0x07], None, true)).unwrap_err().contains("вернул 7"));
        // Exports are required; imports outside the API (a file or network call) don't link.
        assert!(deliver(&module(1, RETURN_ZERO, None, false)).unwrap_err().contains("memory"));
        assert!(deliver(&module(1, RETURN_ZERO, Some("read_credentials"), true)).unwrap_err().contains("не запустился"));
        assert!(deliver(&module(1, RETURN_ZERO, Some("log"), false)).is_err());
        assert!(runtime::start(b"\0asm garbage").is_err());
    }

    /// Each package runs on its own thread: while one burns its whole fuel budget, syncs return
    /// at once and the others answer.
    #[test]
    fn a_stuck_package_holds_up_neither_the_window_nor_the_others() {
        let root = tempfile::tempdir().unwrap();
        write(&root.path().join("spin"), &[("plugin.json", &manifest("dev.test.spin", r#","main":"main.wasm""#))]);
        std::fs::write(root.path().join("spin/main.wasm"), module(1, FOREVER, None, true)).unwrap();
        let example = root.path().join("now-playing");
        std::fs::create_dir_all(&example).unwrap();
        for file in ["plugin.json", "now_playing.wasm", "style.css", "preview.png"] {
            std::fs::copy(examples().join("now-playing").join(file), example.join(file)).unwrap();
        }
        let mut player = player(&[EXTENSION, "dev.test.spin"]);
        player.plugins.load(root.path());

        let started = Instant::now();
        Host::sync(&mut player);
        assert!(started.elapsed() < Duration::from_millis(500), "starting both took {:?}", started.elapsed());
        let worker = |player: &Player, id: &str| player.plugins.running[id].worker.as_ref().map_or(0, |worker| worker.in_flight);
        while worker(&player, EXTENSION) > 0 {
            assert!(started.elapsed() < Duration::from_secs(20));
            let sync = Instant::now();
            Host::sync(&mut player);
            assert!(sync.elapsed() < Duration::from_millis(100), "a sync waited {:?}", sync.elapsed());
            std::thread::sleep(Duration::from_millis(1));
        }
        // The example has started and drawn its page while the other is still spinning.
        assert_eq!(worker(&player, "dev.test.spin"), 1, "the stuck package is still busy");
        assert!(view_texts(&player).contains(&"Прослушано песен: 0".to_owned()));

        settle(&mut player);
        let spin = player.plugins.find("dev.test.spin").unwrap();
        assert!(player.plugins.error(spin).unwrap().contains("лимит вычислений"));
        assert!(player.plugins.error(player.plugins.find(EXTENSION).unwrap()).is_none());
    }

    #[test]
    fn a_runaway_package_is_stopped_and_the_app_goes_on() {
        let root = tempfile::tempdir().unwrap();
        write(&root.path().join("spin"), &[("plugin.json", &manifest("dev.test.spin", r#","main":"main.wasm""#))]);
        std::fs::write(root.path().join("spin/main.wasm"), module(1, FOREVER, None, true)).unwrap();
        let mut player = player(&[]);
        player.plugins.load(root.path());
        player.settings.extensions.plugins.insert("dev.test.spin".into(), PluginState { enabled: true, ..PluginState::default() });
        let outcome = settle(&mut player);
        assert!(outcome.structural);
        let plugin = player.plugins.find("dev.test.spin").unwrap();
        assert!(player.plugins.error(plugin).unwrap().contains("лимит вычислений"));
        assert!(player.plugins.log(plugin).iter().any(|line| line.starts_with("остановлено")));
    }
}

/// The example packages in the whole app, headless.
mod whole_app {
    use super::*;
    use crate::desktop::{Ui, shell::Headless};
    use dioxus::dioxus_core::{ScopeId, consume_context_from_scope};
    use dioxus::prelude::{Key, Modifiers, ReadableExt};

    fn open(player: Player) -> (Headless, Ui, tokio::runtime::Runtime) {
        open_sized(player, 1180, 760)
    }

    fn open_sized(player: Player, width: u32, height: u32) -> (Headless, Ui, tokio::runtime::Runtime) {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let guard = runtime.enter();
        FIXTURE.set(Some(player));
        let mut doc = Headless::new(crate::desktop::App, width, height);
        let ui = doc.update(|| consume_context_from_scope::<Ui>(ScopeId::APP)).expect("App provides Ui");
        drop(guard);
        (doc, ui, runtime)
    }

    fn click(doc: &mut Headless, selector: &str) {
        let rect = doc.rect(selector).unwrap_or_else(|| panic!("{selector} is missing"));
        doc.click(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0);
    }

    fn snapshot(doc: &mut Headless, name: &str) {
        if std::env::var_os("JUNIPER_SNAPSHOTS").is_some() {
            doc.screenshot(name);
        }
    }

    #[test]
    fn the_example_extension_adds_a_page_that_follows_playback() {
        let mut player = player(&[EXTENSION]);
        player.state.status = Playback::Paused;
        player.state.position = 50_000;
        player.state.duration = 200_000;
        let (mut doc, _ui, runtime) = open(player);
        let _runtime = runtime.enter();

        let nav = "#juniper .sidebar [data-plugin=\"dev.example.now-playing\"]";
        assert!(doc.rect(nav).is_some(), "the page has a sidebar button");
        click(&mut doc, nav);
        let page = ".plugin-page[data-plugin=\"dev.example.now-playing\"]";
        assert_eq!(doc.texts(&format!("{page} h1")), ["Сейчас играет"]);
        let texts = doc.texts(&format!("{page} .plugin-text"));
        assert_eq!(texts, ["Первая песня", "Исполнитель — Альбом", "0:50 / 3:20"]);
        assert_eq!(doc.texts(&format!("{page} .plugin-heading")), ["Сейчас играет"]);

        // The progress bar is filled to a quarter, and the extension's stylesheet holds the
        // card to 420 px.
        let bar = doc.rect(&format!("{page} .plugin-progress")).unwrap();
        let fill = doc.rect(&format!("{page} .plugin-progress-fill")).unwrap();
        assert!((fill.width - bar.width / 4.0).abs() < 1.0, "{fill:?} of {bar:?}");
        let card = doc.rect(&format!("{page} > .plugin-column")).unwrap();
        assert!((card.width - 420.0).abs() < 0.5, "{card:?}");
        snapshot(&mut doc, "plugin-page");

        // A player button runs the player: without Apple Music it says so in the toast.
        click(&mut doc, &format!("{page} [data-action=\"player:toggle\"]"));
        assert!(doc.texts(".toast").iter().any(|text| text.contains("Apple Music")), "{:?}", doc.texts(".toast"));
    }

    #[test]
    fn the_song_menu_carries_the_extension_item() {
        let mut player = player(&[EXTENSION]);
        let events = recorder(&mut player, EXTENSION, |_, context| context.notify("Запомнили"));
        let (mut doc, ui, runtime) = open(player);
        let _runtime = runtime.enter();
        click(&mut doc, ".now-menu .icon-button");
        let item = "[data-plugin=\"dev.example.now-playing\"]";
        let texts = doc.texts(&format!(".plugin-menu {item}"));
        assert_eq!(texts, ["Запомнить песню"]);
        click(&mut doc, &format!(".plugin-menu {item}"));
        doc.update(|| ui.update(|player| {
            settle(player);
        }));
        assert_eq!(types(&events), ["menu"]);
        assert_eq!(events.lock().unwrap()[0]["id"], "remember");
        assert_eq!(events.lock().unwrap()[0]["track"]["title"], "Первая песня");
        assert!(doc.texts(".plugin-toast").iter().any(|text| text == "Now Playing Card: Запомнили"));
    }

    #[test]
    fn the_example_theme_recolours_the_app() {
        let mut dark = player(&[EXTENSION]);
        dark.view = View::Plugin(dark.plugins.find(EXTENSION).unwrap());
        let mut light = player(&[EXTENSION]);
        light.settings.extensions.plugin_theme = Some(THEME.into());
        light.view = View::Plugin(light.plugins.find(EXTENSION).unwrap());

        let card = ".plugin-page > .plugin-column";
        let colour = |player: Player, name: &str| {
            let (mut doc, _ui, runtime) = open(player);
            let _runtime = runtime.enter();
            let rect = doc.rect(card).unwrap();
            snapshot(&mut doc, name);
            let themed = doc.rect(&format!("#juniper[data-plugin-theme=\"{THEME}\"][data-theme=\"light\"]")).is_some();
            let pixels = doc.pixels();
            // The bottom padding of the card, under the buttons: the surface colour.
            let pixel = pixels.get_pixel((rect.x + rect.width / 2.0) as u32, (rect.y + rect.height - 8.0) as u32).0;
            (themed, pixel)
        };
        let (themed, pixel) = colour(dark, "plugin-theme-off");
        assert!(!themed);
        assert!(pixel[0] < 80 && pixel[1] < 80 && pixel[2] < 80, "the default surface is dark: {pixel:?}");
        let (themed, pixel) = colour(light, "plugin-theme-on");
        assert!(themed, "the theme sets its attribute and its light appearance");
        assert!(pixel[0] > 240 && pixel[1] > 240 && pixel[2] > 240, "Rose Quartz's surface is white: {pixel:?}");
    }

    #[test]
    fn the_catalogue_shows_third_party_cards_and_their_details() {
        let mut player = player(&[]);
        player.view = View::Settings;
        // Tall enough for the first row of cards to be on screen.
        let (mut doc, ui, runtime) = open_sized(player, 1180, 1200);
        let _runtime = runtime.enter();
        click(&mut doc, ".settings-tab[data-section=\"extensions\"]");
        let card = format!(".market-card[data-key=\"{EXTENSION}\"]");
        assert!(doc.rect(&format!("{card}[data-source=\"third-party\"]")).is_some(), "{:?}", doc.texts(".market-name"));
        assert!(doc.texts(&format!("{card} .market-tag")).contains(&"Сторонний".to_owned()));
        let preview = doc.rect(&format!("{card} .market-preview img")).unwrap();
        assert!(preview.width >= 54.0 && preview.height == preview.width, "{preview:?}");
        assert_eq!(doc.text(".plugin-open-folder").as_deref(), Some("Открыть папку расширений"));

        click(&mut doc, &format!("{card} .market-install"));
        assert!(!ui.player.peek().settings.extensions.plugins.get(EXTENSION).is_some_and(|p| p.enabled));
        assert_eq!(doc.focused().as_deref(), Some("market-dialog"));
        doc.update(|| crate::desktop::controls::native_shortcut(ui, Key::Escape, Modifiers::empty()));
        assert!(doc.rect(".market-modal").is_none());
        click(&mut doc, &format!("{card} .market-open"));
        let artwork = doc.rect(".market-detail .market-preview img").unwrap();
        assert!(artwork.width > 100.0, "{artwork:?}");
        let permissions = doc.texts(".plugin-permission");
        assert_eq!(permissions.len(), 4, "{permissions:?}");
        assert!(permissions.iter().any(|text| text.trim_start_matches('•') == Permission::PlaybackControl.label()), "{permissions:?}");
        click(&mut doc, ".market-detail .market-install");
        assert!(ui.player.peek().settings.extensions.plugins[EXTENSION].enabled);
        assert!(doc.rect(".plugin-settings .toggle-switch").is_some(), "the extension's settings are shown");
        snapshot(&mut doc, "plugin-details");
        click(&mut doc, ".plugin-settings .toggle-switch");
        assert_eq!(ui.player.peek().settings.extensions.plugins[EXTENSION].settings["announce"], true);

        let theme = format!(".market-card[data-key=\"{THEME}\"]");
        click(&mut doc, ".market-modal [aria-label=\"Закрыть\"]");
        click(&mut doc, ".market-tab[data-tab=\"themes\"]");
        click(&mut doc, &format!("{theme} .market-install"));
        assert_eq!(ui.player.peek().settings.extensions.plugin_theme.as_deref(), Some(THEME));
        assert!(doc.rect(&format!("#juniper[data-plugin-theme=\"{THEME}\"]")).is_some());
    }
}
