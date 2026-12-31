//! Juniper's public plugin API, version 1 (docs/plugins.md): third-party extensions and themes
//! installed as folders under `%LOCALAPPDATA%\JuniperMusic\plugins`.
//!
//! A package is declarative first: `plugin.json` names it, lists its permissions, its settings,
//! the page and menu items it adds and, for a theme, its colour tokens; its stylesheets are
//! checked by [`sandbox`] and applied while it is on. Logic, when a package has any, is a
//! WebAssembly module (`main`) run by [`runtime`] with nothing but the host calls below: events
//! carry only what the package's permissions grant, built here from [`Snapshot`], and the
//! package answers with [`Call`]s that the host checks again before acting on them. Nothing in
//! the API reaches Apple Music tokens, credentials or files; the network only through
//! [`network`], to the hosts a package lists.

pub(super) mod bundled;
pub(super) mod features;
pub(super) mod manifest;
pub(super) mod network;
pub(super) mod runtime;
pub(super) mod sandbox;
pub(super) mod ui;
pub(super) mod view;

use super::player::{Player, View};
use crate::{
    i18n::{t, tf},
    model::{Playback, PluginState},
};
use manifest::{Kind, MANIFEST_FILE, Manifest, Permission};
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};
use view::ViewNode;

/// The largest files a package may ship.
const MAX_MANIFEST: u64 = 64 * 1024;
const MAX_PREVIEW: u64 = 512 * 1024;
const MAX_WASM: u64 = 4 * 1024 * 1024;
/// What a package may keep with the `storage` permission, as JSON.
pub(super) const MAX_STORAGE: usize = 64 * 1024;
/// Log lines kept per package for the settings dialog.
const LOG_LINES: usize = 50;
/// How long a package's notification stays.
const NOTICE_TIME: Duration = Duration::from_secs(5);

/// An installed package, checked and read into memory. Packages are loaded once and live for
/// the rest of the process, so the catalogue can hold them as `&'static`.
#[derive(Debug)]
pub(super) struct Plugin {
    pub manifest: Manifest,
    pub folder: PathBuf,
    /// Every stylesheet of the package, checked, in manifest order.
    pub css: String,
    pub preview: Option<Vec<u8>>,
    pub wasm: Option<Vec<u8>>,
    /// Shipped with Juniper (`assets/plugins`) rather than installed by the user.
    pub bundled: bool,
}

impl PartialEq for Plugin {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

impl Eq for Plugin {}

impl Plugin {
    pub fn id(&'static self) -> &'static str {
        &self.manifest.id
    }

    pub fn is_theme(&self) -> bool {
        self.manifest.kind == Kind::Theme
    }

    pub fn allows(&self, permission: Permission) -> bool {
        self.manifest.allows(permission)
    }

    /// Whether [`Host::sync`] runs the package: every third-party extension (its page and
    /// events), and a bundled one that ships logic; the other bundled packages only turn on
    /// services, which [`features::reconcile`] keeps.
    pub fn runs_logic(&self) -> bool {
        !self.is_theme() && (!self.bundled || self.wasm.is_some())
    }

    /// Custom properties for `#juniper` while this theme is on.
    pub fn tokens(&self) -> String {
        self.manifest.theme.as_ref().map_or_else(String::new, |theme| sandbox::token_css(&theme.tokens))
    }

    /// The package's settings: what was saved, normalized, defaults for the rest.
    pub fn settings(&self, saved: Option<&PluginState>) -> Map<String, Value> {
        self.manifest
            .settings
            .iter()
            .map(|setting| (setting.key.clone(), setting.normalize(saved.and_then(|state| state.settings.get(&setting.key)))))
            .collect()
    }
}

/// A folder under the plugins folder that did not load, and why.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Problem {
    pub folder: String,
    pub reason: String,
}

/// The folder third-party packages are installed in: `JUNIPER_PLUGINS` when a developer points
/// it at their work, otherwise `plugins` beside settings.json.
pub(super) fn installed_folder() -> PathBuf {
    std::env::var_os("JUNIPER_PLUGINS")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| crate::model::app_data().join("plugins"))
}

/// Where packages with the `storage` permission keep their data, one JSON file per package.
fn storage_folder() -> PathBuf {
    crate::model::app_data().join("plugin-data")
}

fn read_limited(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    let name = path.file_name().map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    let metadata = std::fs::metadata(path).map_err(|_| tf("нет файла {}", &[&name]))?;
    if !metadata.is_file() {
        return Err(tf("{} — не файл", &[&name]));
    }
    if metadata.len() > limit {
        return Err(tf("{} больше {} КБ", &[&name, &(limit / 1024)]));
    }
    std::fs::read(path).map_err(|error| format!("{name}: {error}"))
}

/// A file the manifest names, which must resolve inside the package even through links.
fn package_file(root: &Path, relative: &str, limit: u64) -> Result<Vec<u8>, String> {
    if !manifest::valid_path(relative) {
        return Err(tf("путь «{}» ведёт за пределы пакета", &[&relative]));
    }
    let path = root.join(relative);
    let resolved = path.canonicalize().map_err(|_| tf("нет файла {}", &[&relative]))?;
    if !resolved.starts_with(root) {
        return Err(tf("путь «{}» ведёт за пределы пакета", &[&relative]));
    }
    read_limited(&resolved, limit)
}

/// Reads and checks one package folder.
fn load_package(folder: &Path) -> Result<(Plugin, String), String> {
    let root = folder.canonicalize().map_err(|error| error.to_string())?;
    let json = read_limited(&root.join(MANIFEST_FILE), MAX_MANIFEST)?;
    let json = String::from_utf8(json).map_err(|_| t("plugin.json не в UTF-8").to_owned())?;
    let manifest = Manifest::parse(&json)?;
    let mut css = String::new();
    let sheets = manifest.styles.iter().chain(manifest.theme.iter().flat_map(|theme| &theme.css));
    for sheet in sheets {
        let text = package_file(&root, sheet, sandbox::MAX_CSS as u64)?;
        let text = String::from_utf8(text).map_err(|_| tf("{} не в UTF-8", &[&sheet]))?;
        css.push_str(&sandbox::sanitize_css(&text).map_err(|reason| format!("{sheet}: {reason}"))?);
        css.push('\n');
    }
    let preview = match &manifest.preview {
        Some(file) => {
            let bytes = package_file(&root, file, MAX_PREVIEW)?;
            if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
                return Err(tf("{} — не PNG", &[&file]));
            }
            Some(bytes)
        }
        None => None,
    };
    let wasm = match &manifest.main {
        Some(file) => {
            let bytes = package_file(&root, file, MAX_WASM)?;
            if !bytes.starts_with(b"\0asm") {
                return Err(tf("{} — не модуль WebAssembly", &[&file]));
            }
            Some(bytes)
        }
        None => None,
    };
    Ok((Plugin { manifest, folder: root, css, preview, wasm, bundled: false }, json))
}

// Navigation history and UI callbacks keep static references to immutable package versions.
// Intern identical versions (including nested assets) and bound both count and payload bytes.
const MAX_VERSIONS: usize = 512;
const VERSION_BUDGET: usize = 128 * 1024 * 1024;
static VERSIONS: [OnceLock<Box<Plugin>>; MAX_VERSIONS] = [const { OnceLock::new() }; MAX_VERSIONS];
static LOADED: Mutex<Vec<Revision>> = Mutex::new(Vec::new());

struct Revision {
    plugin: &'static Plugin,
    manifest: String,
    size: usize,
}

fn intern(plugin: Plugin, manifest: String) -> Result<&'static Plugin, String> {
    let mut loaded = LOADED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(index) = loaded.iter().position(|old| {
        old.plugin.folder == plugin.folder && old.manifest == manifest && old.plugin.css == plugin.css
            && old.plugin.wasm == plugin.wasm && old.plugin.preview == plugin.preview
    }) {
        let revision = loaded.remove(index);
        let plugin = revision.plugin;
        loaded.push(revision);
        return Ok(plugin);
    }
    let size = manifest.len() + plugin.css.len() + plugin.wasm.as_ref().map_or(0, Vec::len)
        + plugin.preview.as_ref().map_or(0, Vec::len);
    if loaded.len() == MAX_VERSIONS || loaded.iter().map(|r| r.size).sum::<usize>() + size > VERSION_BUDGET {
        return Err(t("Достигнут лимит версий расширений. Перезапустите Juniper Music.").into());
    }
    let plugin = VERSIONS[loaded.len()].get_or_init(|| Box::new(plugin)).as_ref();
    loaded.push(Revision { plugin, manifest, size });
    Ok(plugin)
}

/// The card preview of a loaded package, by id.
pub(super) fn preview(id: &str) -> Option<&'static [u8]> {
    let loaded = LOADED.lock().ok()?;
    loaded.iter().rev().find(|r| r.plugin.manifest.id == id).and_then(|r| r.plugin.preview.as_deref())
}

/// Loads every package folder in `folder`, in name order. The first package with an id wins;
/// a later one with the same id, or a folder that fails, is listed as a problem.
pub(super) fn scan(folder: &Path) -> (Vec<&'static Plugin>, Vec<Problem>) {
    let mut packages: Vec<&'static Plugin> = Vec::new();
    let mut problems = Vec::new();
    let Ok(entries) = std::fs::read_dir(folder) else {
        return (packages, problems);
    };
    let mut folders = entries.flatten().map(|entry| entry.path()).filter(|path| path.is_dir()).collect::<Vec<_>>();
    folders.sort();
    for path in folders.into_iter().take(100) {
        let name = path.file_name().map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        if name.starts_with('.') {
            continue;
        }
        match load_package(&path) {
            Ok((plugin, _)) if bundled::packages().iter().any(|other| other.manifest.id == plugin.manifest.id) => {
                problems.push(Problem { folder: name, reason: tf("id «{}» занят встроенным пакетом", &[&plugin.manifest.id]) });
            }
            Ok((plugin, _)) if packages.iter().any(|other| other.manifest.id == plugin.manifest.id) => {
                problems.push(Problem { folder: name, reason: tf("id «{}» уже занят другим пакетом", &[&plugin.manifest.id]) });
            }
            Ok((plugin, json)) => match intern(plugin, json) {
                Ok(plugin) => packages.push(plugin),
                Err(reason) => problems.push(Problem { folder: name, reason }),
            },
            Err(reason) => problems.push(Problem { folder: name, reason }),
        }
    }
    (packages, problems)
}

/// What the app looks like to packages at one moment. [`Host::sync`] compares two snapshots to
/// send events, and [`scope`] filters one by permission for templates.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Snapshot {
    pub track: Option<Value>,
    pub track_id: String,
    pub state: &'static str,
    pub position: u64,
    pub duration: u64,
    pub lyrics_line: Option<(usize, String)>,
    pub lyrics_next: String,
    pub view: String,
}

fn time_text(ms: u64) -> String {
    let seconds = ms / 1000;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

fn state_key(status: Playback) -> &'static str {
    match status {
        Playback::Idle => "idle",
        Playback::Buffering => "buffering",
        Playback::Playing => "playing",
        Playback::Paused => "paused",
        Playback::Ended => "ended",
        Playback::Error => "error",
    }
}

/// The name packages know a page by.
pub(super) fn view_key(view: View) -> String {
    match view {
        View::Browse => "browse".into(),
        View::ForYou | View::HomeSection(_) => "home".into(),
        View::Library => "library".into(),
        View::Downloads => "downloads".into(),
        View::Favorites => "favorites".into(),
        View::Queue => "queue".into(),
        View::Recent => "recent".into(),
        View::Stats => "stats".into(),
        View::Settings | View::Connections => "settings".into(),
        View::Collection | View::ArtistSection(_) => "collection".into(),
        View::Plugin(plugin) => format!("plugin:{}", plugin.manifest.id),
    }
}

/// The pages a package with `navigation` may open.
fn view_for(key: &str) -> Option<View> {
    Some(match key {
        "browse" => View::Browse,
        "home" => View::ForYou,
        "library" => View::Library,
        "downloads" => View::Downloads,
        "favorites" => View::Favorites,
        "queue" => View::Queue,
        "recent" => View::Recent,
        "stats" => View::Stats,
        "settings" => View::Settings,
        _ => return None,
    })
}

impl Snapshot {
    pub fn of(player: &Player) -> Self {
        let station = player.radio.as_ref().map(crate::radio::Station::as_track);
        let track = station.as_ref().or(player.settings.queue.current.as_ref());
        let main_artist = player
            .radio
            .is_none()
            .then(|| track.and_then(|track| player.plugins.main_artist.cached(track)))
            .flatten()
            .map(str::to_owned);
        let position = player.position();
        let (lyrics_line, lyrics_next) = current_lyrics(player, position);
        Self {
            track: track.map(|track| {
                let mut value = json!({
                    "id": track.id,
                    "title": track.title,
                    "artist": track.artist,
                    "album": track.album,
                    "duration": track.duration,
                    "duration_text": time_text(track.duration),
                    "release_date": track.release_date,
                    "genre": track.genre,
                    "explicit": track.explicit,
                });
                if let Some(name) = &main_artist {
                    value["main_artist"] = json!(name);
                }
                value
            }),
            track_id: track.map_or_else(String::new, |track| format!("{}:{}", track.store, track.id)),
            state: state_key(player.state.status),
            position,
            duration: player.duration(),
            lyrics_line,
            lyrics_next,
            view: view_key(player.view),
        }
    }

    fn playback(&self) -> Value {
        let progress = if self.duration == 0 { 0.0 } else { (self.position as f64 / self.duration as f64).clamp(0.0, 1.0) };
        json!({
            "state": self.state,
            "position": self.position,
            "position_text": time_text(self.position),
            "duration": self.duration,
            "progress": (progress * 1000.0).round() / 1000.0,
        })
    }

    fn lyrics(&self) -> Value {
        json!({
            "index": self.lyrics_line.as_ref().map(|(index, _)| *index),
            "line": self.lyrics_line.as_ref().map_or("", |(_, line)| line.as_str()),
            "next": self.lyrics_next,
        })
    }
}

/// The line of the current song's synced lyrics being sung at `position`, and the next one.
fn current_lyrics(player: &Player, position: u64) -> (Option<(usize, String)>, String) {
    use crate::lyrics::LyricsContent;
    if player.radio.is_some() { return (None, String::new()); }
    let Some(Ok(lyrics)) = &player.lyrics else {
        return (None, String::new());
    };
    let LyricsContent::Timed(lines) = &lyrics.content else {
        return (None, String::new());
    };
    let at = position as i64 + i64::from(player.settings.lyrics_offset_ms);
    let index = lines.iter().rposition(|line| line.time as i64 <= at);
    let next = lines.get(index.map_or(0, |index| index + 1)).map_or_else(String::new, |line| line.text.clone());
    (index.map(|index| (index, lines[index].text.clone())), next)
}

/// What a package may read in its templates and in the `state` of its events.
pub(super) fn scope(plugin: &Plugin, snapshot: &Snapshot, settings: &Map<String, Value>) -> Value {
    let mut scope = Map::new();
    if plugin.allows(Permission::NowPlaying) {
        scope.insert("track".into(), snapshot.track.clone().unwrap_or(Value::Null));
        scope.insert("playback".into(), snapshot.playback());
    }
    if plugin.allows(Permission::Lyrics) {
        scope.insert("lyrics".into(), snapshot.lyrics());
    }
    if plugin.allows(Permission::Navigation) {
        scope.insert("view".into(), snapshot.view.clone().into());
    }
    scope.insert("settings".into(), Value::Object(settings.clone()));
    Value::Object(scope)
}

/// A playback command from a package.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PlayerAction {
    Toggle,
    Play,
    Pause,
    Next,
    Previous,
}

impl PlayerAction {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name.strip_prefix("player:").unwrap_or(name) {
            "toggle" => Self::Toggle,
            "play" => Self::Play,
            "pause" => Self::Pause,
            "next" => Self::Next,
            "previous" => Self::Previous,
            _ => return None,
        })
    }
}

/// What a package asked the app for while handling an event; each was checked against its
/// permissions when it was made.
#[derive(Clone, PartialEq)]
pub(super) enum Call {
    Notify(String),
    Player(PlayerAction),
    Navigate(View),
    SetView(Option<ViewNode>),
    /// An address on the package's `network` list, for the browser.
    OpenUrl(String),
}

/// Something that carries out a package's checked requests: the real client, or a fake in tests.
type Transport = Box<dyn FnMut(&network::Request) -> network::Response + Send>;

/// A package's network state, kept for as long as its thread runs.
#[derive(Default)]
pub(super) struct Net {
    limiter: network::Limiter,
    client: Option<network::Client>,
    /// Replaces the client (tests).
    transport: Option<Transport>,
    /// The last response that did not fit the package's buffer, with the request it answers:
    /// the same request again gets it without going out a second time.
    pending: Option<(String, Vec<u8>)>,
}

/// What host calls see during one event: the package's permissions and storage, and the calls
/// collected so far. Every check of the API lives here, whatever the runtime. It owns the
/// package's storage and log while the event runs, so a runtime can keep it in its store.
pub(super) struct Context {
    pub plugin: &'static Plugin,
    pub storage: Map<String, Value>,
    pub storage_changed: bool,
    pub calls: Vec<Call>,
    pub log: VecDeque<String>,
    pub net: Net,
    /// The event being handled is the user's doing (an `action` or a `menu` choice), which
    /// `open_url` needs.
    pub gesture: bool,
    /// Replaces the system clock of [`Context::now`] (tests).
    pub clock: Option<i64>,
}

impl Context {
    pub fn new(plugin: &'static Plugin, storage: Map<String, Value>, log: VecDeque<String>) -> Self {
        Self { plugin, storage, storage_changed: false, calls: Vec::new(), log, net: Net::default(), gesture: false, clock: None }
    }

    /// Readies the context for `event`.
    pub fn begin(&mut self, event: &Value) {
        self.gesture = matches!(event.get("type").and_then(Value::as_str), Some("action" | "menu"));
        self.net.pending = None;
    }

    /// The time, in milliseconds since the Unix epoch.
    pub fn now(&self) -> i64 {
        self.clock.unwrap_or_else(|| {
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |time| time.as_millis() as i64)
        })
    }

    /// Makes an HTTPS request to a host on the package's list (the JSON of the `http` call)
    /// and returns the response's JSON. Waits for it on the package's thread.
    pub fn http(&mut self, request: &str) -> Result<Vec<u8>, String> {
        self.require(Permission::Network)?;
        if let Some((pending, response)) = self.net.pending.take()
            && pending == request
        {
            return Ok(response);
        }
        let parsed = network::parse_request(&self.plugin.manifest.network, request)?;
        self.net.limiter.admit(Instant::now())?;
        let response = match &mut self.net.transport {
            Some(transport) => transport(&parsed),
            None => {
                if self.net.client.is_none() {
                    self.net.client = Some(network::Client::new(&self.plugin.manifest.network)?);
                }
                self.net.client.as_ref().expect("made above").fetch(&parsed)
            }
        };
        Ok(response.to_json())
    }

    /// Keeps a response the package's buffer was too small for, for its retry.
    pub fn hold_response(&mut self, request: String, response: Vec<u8>) {
        self.net.pending = Some((request, response));
    }

    /// Opens an address on the package's list in the browser, once per click of the user.
    pub fn open_url(&mut self, url: &str) -> Result<(), String> {
        self.require(Permission::Network)?;
        let url = network::parse_url(&self.plugin.manifest.network, url)?;
        if !self.gesture {
            return Err(t("open_url работает только в ответ на нажатие пользователя (action, menu)").into());
        }
        if self.calls.iter().any(|call| matches!(call, Call::OpenUrl(_))) {
            return Err(t("не больше одного адреса за событие").into());
        }
        self.calls.push(Call::OpenUrl(url.to_string()));
        Ok(())
    }

    fn require(&self, permission: Permission) -> Result<(), String> {
        if self.plugin.allows(permission) {
            Ok(())
        } else {
            Err(tf("нет разрешения {}", &[&permission.key()]))
        }
    }

    pub fn log(&mut self, text: &str) {
        if self.log.len() == LOG_LINES {
            self.log.pop_front();
        }
        self.log.push_back(text.chars().take(300).collect());
    }

    pub fn notify(&mut self, text: &str) -> Result<(), String> {
        self.require(Permission::Notifications)?;
        let text = text.trim();
        if text.is_empty() {
            return Err(t("пустое уведомление").into());
        }
        self.calls.push(Call::Notify(text.chars().take(120).collect()));
        Ok(())
    }

    pub fn player(&mut self, action: &str) -> Result<(), String> {
        self.require(Permission::PlaybackControl)?;
        let action = PlayerAction::parse(action).ok_or_else(|| tf("неизвестная команда {}", &[&action]))?;
        self.calls.push(Call::Player(action));
        Ok(())
    }

    pub fn navigate(&mut self, page: &str) -> Result<(), String> {
        self.require(Permission::Navigation)?;
        let view = if page == "plugin" {
            self.plugin.manifest.contributes.page.as_ref().ok_or(t("у пакета нет страницы"))?;
            View::Plugin(self.plugin)
        } else {
            view_for(page).ok_or_else(|| tf("неизвестная страница {}", &[&page]))?
        };
        self.calls.push(Call::Navigate(view));
        Ok(())
    }

    /// Replaces the package's page with `view`, or brings back the manifest's with `null`.
    pub fn set_view(&mut self, json: &str) -> Result<(), String> {
        self.plugin.manifest.contributes.page.as_ref().ok_or(t("у пакета нет страницы"))?;
        let view = serde_json::from_str::<Option<ViewNode>>(json).map_err(|error| error.to_string())?;
        if let Some(view) = &view {
            view.check()?;
        }
        self.calls.push(Call::SetView(view));
        Ok(())
    }

    pub fn storage_get(&self, key: &str) -> Result<Value, String> {
        self.require(Permission::Storage)?;
        Ok(self.storage.get(key).cloned().unwrap_or(Value::Null))
    }

    pub fn storage_set(&mut self, key: &str, value: Value) -> Result<(), String> {
        self.require(Permission::Storage)?;
        if !manifest::valid_key(key) {
            return Err(tf("ключ «{}»: латиница, цифры, - и _", &[&key]));
        }
        let previous = if value.is_null() { self.storage.remove(key) } else { self.storage.insert(key.into(), value) };
        if serde_json::to_vec(&self.storage).map_or(usize::MAX, |json| json.len()) > MAX_STORAGE {
            match previous {
                Some(previous) => self.storage.insert(key.into(), previous),
                None => self.storage.remove(key),
            };
            return Err(tf("данные пакета больше {} КБ", &[&(MAX_STORAGE / 1024)]));
        }
        self.storage_changed = true;
        Ok(())
    }
}

/// A package's logic, whatever runs it.
pub(super) trait Logic: Send {
    /// Handles one event (a JSON object with a `type`), making host calls through `context`.
    fn deliver(&mut self, event: &Value, context: &mut Context) -> Result<(), String>;
}

/// Wakes the app's event loop when a package has answered.
pub(super) type Waker = std::sync::Arc<dyn Fn() + Send + Sync>;

/// Events a package may have waiting before new ones are dropped.
const QUEUE: usize = 64;

/// What a package's thread sends back after an event.
struct Done {
    result: Result<(), String>,
    calls: Vec<Call>,
    /// The package's storage, when the event changed it.
    storage: Option<Map<String, Value>>,
    log: VecDeque<String>,
}

/// The thread a package's logic runs on, so a slow or stuck package never holds up the window:
/// the app sends it events and picks up its answers on later syncs.
struct Worker {
    events: std::sync::mpsc::SyncSender<Value>,
    done: std::sync::mpsc::Receiver<Done>,
    /// Events sent and not answered yet.
    in_flight: usize,
}

impl Worker {
    /// Starts the thread. `logic` runs on it, so a module that loops in its start function
    /// holds up only its own thread; its error comes back as the answer to the first event.
    fn spawn(
        plugin: &'static Plugin,
        logic: impl FnOnce() -> Result<Box<dyn Logic>, String> + Send + 'static,
        storage: Map<String, Value>,
        log: VecDeque<String>,
        waker: Option<Waker>,
    ) -> Result<Self, String> {
        let (events, inbox) = std::sync::mpsc::sync_channel::<Value>(QUEUE);
        let (outbox, done) = std::sync::mpsc::channel::<Done>();
        std::thread::Builder::new()
            .name(format!("plugin {}", plugin.manifest.id))
            .spawn(move || {
                let mut context = Context::new(plugin, storage, log);
                let mut logic = Some(logic);
                let mut running: Option<Box<dyn Logic>> = None;
                // Ends when the app drops the worker: the package was turned off or reloaded.
                while let Ok(event) = inbox.recv() {
                    context.begin(&event);
                    let result = match (&mut running, logic.take()) {
                        (Some(running), _) => running.deliver(&event, &mut context),
                        (None, Some(start)) => start().and_then(|started| {
                            running.insert(started).deliver(&event, &mut context)
                        }),
                        (None, None) => Err(t("логика не запустилась").into()),
                    };
                    let failed = result.is_err();
                    let storage = std::mem::take(&mut context.storage_changed).then(|| context.storage.clone());
                    let answer = Done { result, calls: std::mem::take(&mut context.calls), storage, log: context.log.clone() };
                    if outbox.send(answer).is_err() {
                        return;
                    }
                    if let Some(waker) = &waker {
                        waker();
                    }
                    if failed {
                        return;
                    }
                }
            })
            .map_err(|error| tf("поток расширения не запустился: {}", &[&error]))?;
        Ok(Self { events, done, in_flight: 0 })
    }
}

/// An enabled package while it runs.
#[derive(Default)]
struct Running {
    language: &'static str,
    worker: Option<Worker>,
    view: Option<ViewNode>,
    storage: Map<String, Value>,
    settings: Map<String, Value>,
    log: VecDeque<String>,
    /// Why the package's logic was stopped; it stays off until the app restarts or it is
    /// turned off and on.
    error: Option<String>,
}

/// What [`Host::sync`] changed in the app.
#[derive(Default, Debug, PartialEq, Eq)]
pub(super) struct Outcome {
    /// The structure of the window: a page, a view, a notice.
    pub structural: bool,
    /// Playback or the queue.
    pub playback: bool,
}

/// The installed packages and the ones running, kept by [`Player`].
pub(super) struct Host {
    packages: Vec<&'static Plugin>,
    pub problems: Vec<Problem>,
    folder: Option<PathBuf>,
    /// Where `storage` is saved; `None` keeps it in memory (tests).
    storage_folder: Option<PathBuf>,
    running: BTreeMap<&'static str, Running>,
    last: Option<Snapshot>,
    /// Events waiting for the next [`Host::sync`]: actions and menu choices from the UI.
    queued: Vec<(&'static Plugin, Value)>,
    pub notice: Option<(String, Instant)>,
    waker: Option<Waker>,
    /// The services as [`features::reconcile`] last left them in the settings.
    features: Option<features::Features>,
    /// Cached primary artists fetched from Apple Music for `now-playing` snapshots.
    main_artist: super::main_artist::Cache,
}

impl Default for Host {
    fn default() -> Self {
        Self {
            packages: bundled::packages().to_vec(),
            problems: Vec::new(),
            folder: None,
            storage_folder: None,
            running: BTreeMap::new(),
            last: None,
            queued: Vec::new(),
            notice: None,
            waker: None,
            features: None,
            main_artist: super::main_artist::Cache::default(),
        }
    }
}

impl Host {
    /// Loads the packages installed for this user.
    pub fn load_installed(&mut self) {
        self.storage_folder = Some(storage_folder());
        self.load(&installed_folder());
    }

    /// (Re)loads every package in `folder`.
    pub fn load(&mut self, folder: &Path) {
        let (packages, problems) = scan(folder);
        self.folder = Some(folder.to_owned());
        self.install_scan(packages, problems);
    }

    fn install_scan(&mut self, packages: Vec<&'static Plugin>, problems: Vec<Problem>) {
        self.problems = problems;
        let next: Vec<_> = bundled::packages().iter().copied().chain(packages).collect();
        if self.packages != next {
            for old in self.packages.iter().filter(|old| !next.contains(old)) {
                self.running.remove(old.id());
            }
            self.queued.retain(|(plugin, _)| next.contains(plugin));
            self.packages = next;
            self.features = None;
        }
    }

    pub fn folder(&self) -> Option<&Path> {
        self.folder.as_deref()
    }

    pub fn packages(&self) -> &[&'static Plugin] {
        &self.packages
    }

    pub fn find(&self, id: &str) -> Option<&'static Plugin> {
        self.packages.iter().copied().find(|plugin| plugin.manifest.id == id)
    }

    /// The view a package's page shows now: the one its logic set, or the manifest's.
    pub fn view(&self, plugin: &'static Plugin) -> Option<ViewNode> {
        self.running
            .get(plugin.id())
            .and_then(|running| running.view.clone())
            .or_else(|| plugin.manifest.contributes.page.as_ref().map(|page| page.view.clone()))
    }

    pub fn log(&self, plugin: &'static Plugin) -> Vec<String> {
        self.running.get(plugin.id()).map(|running| running.log.iter().cloned().collect()).unwrap_or_default()
    }

    pub fn error(&self, plugin: &'static Plugin) -> Option<String> {
        self.running.get(plugin.id()).and_then(|running| running.error.clone())
    }

    /// Sends a package an event from its own UI: a button of its page or a menu item.
    pub fn queue(&mut self, plugin: &'static Plugin, event: Value) {
        if self.queued.len() < 64 {
            self.queued.push((plugin, event));
        }
    }

    fn storage_file(&self, plugin: &Plugin) -> Option<PathBuf> {
        self.storage_folder.as_ref().map(|folder| folder.join(format!("{}.json", plugin.manifest.id)))
    }

    fn start(&mut self, plugin: &'static Plugin, settings: Map<String, Value>) -> Running {
        let storage = if plugin.allows(Permission::Storage) {
            self.storage_file(plugin)
                .and_then(|file| std::fs::read(file).ok())
                .and_then(|json| serde_json::from_slice::<Map<String, Value>>(&json).ok())
                .unwrap_or_default()
        } else {
            Map::new()
        };
        let mut running = Running { storage: storage.clone(), settings, ..Running::default() };
        if let Some(wasm) = &plugin.wasm {
            let wasm: &'static [u8] = wasm;
            match Worker::spawn(plugin, move || runtime::start(wasm), storage, VecDeque::new(), self.waker.clone()) {
                Ok(worker) => running.worker = Some(worker),
                Err(error) => running.error = Some(error),
            }
        }
        running
    }

    /// Called whenever a package has answered, so the app syncs without waiting for its tick.
    pub fn set_waker(&mut self, waker: Waker) {
        self.waker = Some(waker);
    }

    /// Stores the Apple Music primary artist for `id` (`Event::MainArtist`).
    pub fn receive_main_artist(&mut self, id: String, name: Option<String>) {
        self.main_artist.receive(id, name);
    }

    /// Events sent to packages and not answered yet.
    #[cfg(test)]
    pub fn in_flight(&self) -> usize {
        self.running.values().filter_map(|running| running.worker.as_ref()).map(|worker| worker.in_flight).sum()
    }

    /// Starts the packages turned on, stops the ones turned off, and sends events for what
    /// changed since the last call. Called by the app's event loop and after the user acts.
    pub fn sync(player: &mut Player) -> Outcome {
        let reconciled = features::reconcile(player);
        let host = &player.plugins;
        let states = &player.settings.extensions.plugins;
        let idle = host.running.is_empty()
            && host.notice.is_none()
            && host.queued.is_empty()
            && !host.packages.iter().any(|plugin| plugin.runs_logic() && states.get(&plugin.manifest.id).is_some_and(|state| state.enabled));
        if idle {
            return Outcome { structural: reconciled, playback: false };
        }
        // Ask Apple Music for the song's primary artist before `now-playing` plugins hear of it.
        let needs_now_playing = host.packages.iter().any(|plugin| {
            plugin.runs_logic()
                && plugin.allows(Permission::NowPlaying)
                && states.get(&plugin.manifest.id).is_some_and(|state| state.enabled)
        });
        if needs_now_playing
            && player.radio.is_none()
            && let Some(track) = player.settings.queue.current.clone()
        {
            let can_fetch = player.has_catalog() && player.engine.is_some();
            let engine = player.engine.as_ref();
            if player
                .plugins
                .main_artist
                .lookup(&track, can_fetch, |command| {
                    if let Some(engine) = engine {
                        engine.send(command);
                    }
                })
                .is_none()
            {
                return Outcome { structural: reconciled, playback: false };
            }
        }
        let snapshot = Snapshot::of(player);
        let host = &mut player.plugins;
        let states = &player.settings.extensions.plugins;
        let mut events: Vec<(&'static Plugin, Value)> = Vec::new();
        let previous = host.last.take();
        let mut outcome = Outcome { structural: reconciled, playback: false };

        let enabled = host
            .packages
            .iter()
            .copied()
            .filter(|plugin| plugin.runs_logic() && states.get(&plugin.manifest.id).is_some_and(|state| state.enabled))
            .collect::<Vec<_>>();
        let before = host.running.len();
        host.running.retain(|id, _| enabled.iter().any(|plugin| plugin.id() == *id));
        outcome.structural |= before != host.running.len();
        let language = crate::i18n::current().code();
        for plugin in &enabled {
            let settings = plugin.settings(states.get(&plugin.manifest.id));
            match host.running.get_mut(plugin.id()) {
                Some(running) => {
                    if running.settings != settings || running.language != language {
                        running.language = language;
                        running.settings = settings.clone();
                        events.push((plugin, json!({"type": "settings", "settings": settings, "language": language})));
                    }
                }
                None => {
                    let mut running = host.start(plugin, settings.clone());
                    running.language = language;
                    host.running.insert(plugin.id(), running);
                    outcome.structural = true;
                    let state = scope(plugin, &snapshot, &settings);
                    events.push((plugin, json!({"type": "start", "api": manifest::API_VERSION, "state": state, "language": language})));
                }
            }
        }

        if let Some(previous) = previous.filter(|previous| *previous != snapshot) {
            fn main_artist(snapshot: &Snapshot) -> Option<&str> {
                snapshot.track.as_ref().and_then(|track| track.get("main_artist")).and_then(Value::as_str)
            }
            let track_changed =
                previous.track_id != snapshot.track_id || main_artist(&previous) != main_artist(&snapshot);
            for plugin in &enabled {
                if plugin.allows(Permission::NowPlaying) {
                    if track_changed {
                        events.push((plugin, json!({"type": "track", "track": snapshot.track})));
                    }
                    let seeked = snapshot.position.abs_diff(previous.position) > 3_000 && snapshot.state == "playing";
                    if previous.state != snapshot.state || seeked {
                        events.push((plugin, json!({"type": "playback", "playback": snapshot.playback()})));
                    }
                }
                if plugin.allows(Permission::Lyrics) && previous.lyrics_line != snapshot.lyrics_line {
                    events.push((plugin, json!({"type": "lyrics", "lyrics": snapshot.lyrics()})));
                }
                if plugin.allows(Permission::Navigation) && previous.view != snapshot.view {
                    events.push((plugin, json!({"type": "navigation", "view": snapshot.view})));
                }
            }
        }
        host.last = Some(snapshot);
        events.extend(std::mem::take(&mut host.queued).into_iter().filter(|(plugin, _)| enabled.contains(plugin)));

        // Hand the events to the packages' threads; never wait for them here.
        for (plugin, event) in events {
            let Some(running) = host.running.get_mut(plugin.id()) else { continue };
            let Some(worker) = running.worker.as_mut() else { continue };
            match worker.events.try_send(event) {
                Ok(()) => worker.in_flight += 1,
                Err(std::sync::mpsc::TrySendError::Full(_)) => {
                    let overflow = t("очередь событий переполнена: расширение не успевает, события пропущены");
                    if running.log.back().is_none_or(|line| line != overflow) {
                        running.log.push_back(overflow.into());
                    }
                }
                Err(std::sync::mpsc::TrySendError::Disconnected(_)) => {}
            }
        }
        // Pick up what they have answered so far.
        let mut calls = Vec::new();
        let storage_folder = host.storage_folder.clone();
        for (id, running) in &mut host.running {
            let Some(worker) = running.worker.as_mut() else { continue };
            let mut answers = Vec::new();
            while let Ok(done) = worker.done.try_recv() {
                worker.in_flight = worker.in_flight.saturating_sub(1);
                answers.push(done);
            }
            let plugin = host.packages.iter().copied().find(|plugin| plugin.id() == *id);
            for done in answers {
                running.log = done.log;
                if let Some(storage) = done.storage {
                    running.storage = storage;
                    if let Some(folder) = &storage_folder {
                        save_storage(&folder.join(format!("{id}.json")), &running.storage);
                    }
                }
                match done.result {
                    Ok(()) => calls.extend(plugin.into_iter().flat_map(|plugin| done.calls.iter().cloned().map(move |call| (plugin, call)))),
                    Err(error) => {
                        running.worker = None;
                        running.log.push_back(tf("остановлено: {}", &[&error]));
                        running.error = Some(error);
                        outcome.structural = true;
                        break;
                    }
                }
            }
        }
        for (plugin, call) in calls {
            outcome.structural = true;
            match call {
                Call::Notify(text) => player.plugins.notice = Some((format!("{}: {text}", plugin.manifest.display_name()), Instant::now())),
                Call::SetView(view) => {
                    if let Some(running) = player.plugins.running.get_mut(plugin.id()) {
                        running.view = view;
                    }
                }
                Call::Navigate(view) => player.navigate(view),
                Call::OpenUrl(url) => network::open_in_browser(&url),
                Call::Player(action) => {
                    outcome.playback = true;
                    apply_player(player, action);
                }
            }
        }
        if player.plugins.notice.as_ref().is_some_and(|(_, time)| time.elapsed() > NOTICE_TIME) {
            player.plugins.notice = None;
            outcome.structural = true;
        }
        outcome
    }

    /// Stylesheets of the packages that are on: the active theme's and every enabled
    /// extension's, in catalogue order, the theme last so it wins.
    pub fn stylesheets(&self, states: &BTreeMap<String, PluginState>, theme: Option<&str>) -> Vec<(&'static str, &'static str)> {
        let mut sheets = self
            .packages
            .iter()
            .filter(|plugin| !plugin.is_theme() && !plugin.css.is_empty())
            .filter(|plugin| states.get(&plugin.manifest.id).is_some_and(|state| state.enabled))
            .map(|plugin| (plugin.manifest.id.as_str(), plugin.css.as_str()))
            .collect::<Vec<_>>();
        if let Some(theme) = theme.and_then(|id| self.find(id)).filter(|plugin| plugin.is_theme() && !plugin.css.is_empty()) {
            sheets.push((theme.manifest.id.as_str(), theme.css.as_str()));
        }
        sheets
    }
}

/// Carries out a playback command a package was allowed to give.
pub(super) fn apply_player(player: &mut Player, action: PlayerAction) {
    let playing = player.playback_running();
    match action {
        PlayerAction::Toggle => player.toggle(),
        PlayerAction::Play if !playing => player.toggle(),
        PlayerAction::Pause if playing => player.toggle(),
        PlayerAction::Play | PlayerAction::Pause => {}
        PlayerAction::Next => player.next(false),
        PlayerAction::Previous => player.previous(),
    }
}

fn save_storage(file: &Path, storage: &Map<String, Value>) {
    if let Some(folder) = file.parent()
        && std::fs::create_dir_all(folder).is_ok()
        && let Ok(json) = serde_json::to_vec(storage)
    {
        let _ = std::fs::write(file, json);
    }
}

#[cfg(test)]
pub(super) mod tests;
#[cfg(test)]
mod network_tests;
#[cfg(test)]
mod schema_tests;
