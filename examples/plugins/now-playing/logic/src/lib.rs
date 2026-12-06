//! Now Playing Card's logic: counts the songs played (kept with the `storage` permission),
//! remembers songs chosen from the song menu, optionally announces each new song, and shows
//! both on the extension's page.
//!
//! It has no dependencies, to stay small and readable; a real plugin can use serde_json.
//! The host's events are compact JSON, so the tiny reader below is enough for them.

use std::cell::RefCell;

// ---------- The Juniper ABI (docs/plugins.md, "Events and logic") ----------

#[link(wasm_import_module = "juniper")]
unsafe extern "C" {
    #[link_name = "log"]
    fn juniper_log(ptr: *const u8, len: usize) -> i32;
    #[link_name = "notify"]
    fn juniper_notify(ptr: *const u8, len: usize) -> i32;
    #[link_name = "set_view"]
    fn juniper_set_view(ptr: *const u8, len: usize) -> i32;
    #[link_name = "storage_get"]
    fn juniper_storage_get(key: *const u8, key_len: usize, out: *mut u8, out_cap: usize) -> i32;
    #[link_name = "storage_set"]
    fn juniper_storage_set(key: *const u8, key_len: usize, value: *const u8, value_len: usize) -> i32;
}

fn log(text: &str) {
    unsafe { juniper_log(text.as_ptr(), text.len()) };
}

fn notify(text: &str) {
    unsafe { juniper_notify(text.as_ptr(), text.len()) };
}

fn set_view(json: &str) {
    if unsafe { juniper_set_view(json.as_ptr(), json.len()) } != 0 {
        log("set_view отклонён");
    }
}

/// The JSON stored under `key`, `null` when there is none.
fn storage_get(key: &str) -> String {
    let mut buffer = vec![0u8; 256];
    loop {
        let length = unsafe { juniper_storage_get(key.as_ptr(), key.len(), buffer.as_mut_ptr(), buffer.len()) };
        if length < 0 {
            return "null".into();
        }
        let length = length as usize;
        if length <= buffer.len() {
            buffer.truncate(length);
            return String::from_utf8(buffer).unwrap_or_else(|_| "null".into());
        }
        buffer.resize(length, 0);
    }
}

fn storage_set(key: &str, json: &str) {
    unsafe { juniper_storage_set(key.as_ptr(), key.len(), json.as_ptr(), json.len()) };
}

thread_local! {
    /// The buffer the host writes each event into.
    static EVENT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    static STATE: RefCell<State> = RefCell::new(State::default());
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
    let Ok(event) = std::str::from_utf8(bytes) else { return 1 };
    let event = event.to_owned();
    STATE.with_borrow_mut(|state| state.handle(&event));
    0
}

// ---------- The extension ----------

#[derive(Default)]
struct State {
    played: u64,
    remembered: Vec<String>,
    announce: bool,
    greeting: String,
}

impl State {
    fn handle(&mut self, event: &str) {
        match string(event, "type").as_deref() {
            Some("start") => {
                self.played = storage_get("played").parse().unwrap_or(0);
                let saved = storage_get("remembered");
                self.remembered = read_string(&saved).map_or_else(Vec::new, |text| {
                    text.lines().filter(|line| !line.is_empty()).map(str::to_owned).collect()
                });
                self.settings(event);
                log(&format!("запущено, песен прослушано: {}", self.played));
            }
            Some("settings") => self.settings(event),
            Some("track") => {
                let Some(title) = string(event, "title") else { return };
                self.played += 1;
                storage_set("played", &self.played.to_string());
                if self.announce {
                    let artist = string(event, "artist").unwrap_or_default();
                    notify(&format!("Сейчас играет: {title} — {artist}"));
                }
            }
            Some("menu") if string(event, "id").as_deref() == Some("remember") => {
                let Some(title) = string(event, "title") else { return };
                self.remembered.retain(|other| *other != title);
                self.remembered.insert(0, title.clone());
                self.remembered.truncate(5);
                storage_set("remembered", &quote(&self.remembered.join("\n")));
                notify(&format!("Запомнили «{title}»"));
            }
            _ => return,
        }
        set_view(&self.view());
    }

    fn settings(&mut self, event: &str) {
        self.announce = boolean(event, "announce").unwrap_or(false);
        self.greeting = string(event, "greeting").unwrap_or_else(|| "Сейчас играет".into());
    }

    /// The manifest's page with the count and the remembered songs below it. Templates in
    /// the text stay live: the host fills `{track.title}` and the rest on every frame.
    fn view(&self) -> String {
        let mut remembered = String::new();
        for title in &self.remembered {
            remembered.push_str(&format!(r#",{{"type":"text","text":{}}}"#, quote(&format!("♪ {title}"))));
        }
        let heading = if self.remembered.is_empty() { "" } else { r#",{"type":"heading","text":"Запомненные песни"}"# };
        format!(
            r#"{{"type":"column","children":[
                {{"type":"heading","text":"{{settings.greeting}}"}},
                {{"type":"text","text":"{{track.title}}","tone":"accent"}},
                {{"type":"text","text":"{{track.artist}} — {{track.album}}","tone":"muted"}},
                {{"type":"progress","value":"{{playback.progress}}","label":"Позиция в песне"}},
                {{"type":"text","text":"{{playback.position_text}} / {{track.duration_text}}","tone":"muted"}},
                {{"type":"row","children":[
                    {{"type":"button","label":"Назад","action":"player:previous"}},
                    {{"type":"button","label":"Пауза / играть","action":"player:toggle","primary":true}},
                    {{"type":"button","label":"Дальше","action":"player:next"}}]}},
                {{"type":"divider"}},
                {{"type":"text","text":"Прослушано песен: {played}","tone":"muted"}}{heading}{remembered}]}}"#,
            played = self.played,
        )
    }
}

// ---------- A minimal JSON reader for the host's events ----------

/// The first string value of `"key"` in `json`.
fn string(json: &str, key: &str) -> Option<String> {
    // `"key":"` — the value's opening quote is its last character.
    let quote = json.find(&format!("\"{key}\":\""))? + key.len() + 3;
    read_string(&json[quote..])
}

/// The first boolean value of `"key"` in `json`.
fn boolean(json: &str, key: &str) -> Option<bool> {
    let rest = &json[json.find(&format!("\"{key}\":"))? + key.len() + 3..];
    if rest.starts_with("true") {
        Some(true)
    } else if rest.starts_with("false") {
        Some(false)
    } else {
        None
    }
}

/// The JSON string literal at the start of `json`, unescaped.
fn read_string(json: &str) -> Option<String> {
    let mut chars = json.strip_prefix('"')?.chars();
    let mut out = String::new();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' => out.push('\r'),
                'u' => {
                    let code = u32::from_str_radix(&chars.by_ref().take(4).collect::<String>(), 16).ok()?;
                    out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                }
                other => out.push(other),
            },
            c => out.push(c),
        }
    }
    None
}

/// `text` as a JSON string literal.
fn quote(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
