//! Dedicated video UI, credentials, and handoff from the music transport.

use super::{
    Modal, Ui,
    controls::{Glyph, Loading},
    media::Cover,
    player::Player,
    preferences::{Group, SecretInput, SettingRow, Switch},
};
use crate::{
    catalog::Collection,
    credentials::{self, Service},
    engine::Command,
    model::{Playback, Track},
    youtube::{self, ClipQuery, Results, SearchError, Video},
};
use dioxus::{core::spawn_forever, prelude::*};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

const SERVICE: Service = Service::Youtube;
const CLOUD_CONSOLE: &str = "https://console.cloud.google.com/apis/library/youtube.googleapis.com";
const KEY_STORAGE_ERROR: &str = "Не удалось открыть хранилище учётных данных Windows.";

#[derive(Default)]
pub(super) struct YoutubeState {
    session: Option<Session>,
    pub(super) choices: Option<(ClipQuery, Results)>,
    lookup: u64,
    pub(super) key_revision: u64,
}

struct Pending {
    video: Video,
    prefer_embed: bool,
    requested: Instant,
    resume: Option<u64>,
}

enum Session {
    Waiting(Pending),
    #[cfg(feature = "youtube-video")]
    Playing {
        video: Video,
        child: tokio::process::Child,
        resume: Option<u64>,
    },
}

impl YoutubeState {
    pub(super) fn stop(&mut self) -> bool {
        let active = self.session.take();
        // The isolated player is spawned with kill_on_drop.
        active.is_some()
    }

    pub(super) fn was_waiting(&self) -> bool {
        matches!(self.session, Some(Session::Waiting(_)))
    }

    pub(super) fn suppress_resume(&mut self) {
        match &mut self.session {
            Some(Session::Waiting(pending)) => pending.resume = None,
            #[cfg(feature = "youtube-video")]
            Some(Session::Playing { resume, .. }) => *resume = None,
            None => {}
        }
    }
}

fn open_in_browser(ui: Ui, url: &str) {
    if webbrowser::open(url).is_err() {
        ui.update(|p| p.notice("Не удалось открыть браузер."));
    }
}

impl Player {
    fn start_youtube_video(&mut self, video: Video, prefer_embed: bool) {
        if self.youtube.session.is_some() {
            self.notice("Закройте текущий клип, чтобы открыть другой.");
            return;
        }
        let resume = self.playback_running().then_some(self.generation);
        if resume.is_some() {
            self.send(Command::Toggle);
        }
        self.youtube.session = Some(Session::Waiting(Pending {
            video,
            prefer_embed,
            requested: Instant::now(),
            resume,
        }));
        self.poll_youtube_player();
    }

    pub(super) fn poll_youtube_player(&mut self) -> bool {
        let Some(session) = self.youtube.session.take() else {
            return false;
        };
        match session {
            Session::Waiting(pending) => {
                if self.playback_running() {
                    if pending.requested.elapsed() >= Duration::from_secs(8) {
                        self.notice(
                            "Apple Music не подтвердила паузу. Попробуйте открыть клип ещё раз.",
                        );
                        return true;
                    }
                    self.youtube.session = Some(Session::Waiting(pending));
                    return false;
                }
                self.launch_youtube_player(pending);
                true
            }
            #[cfg(feature = "youtube-video")]
            Session::Playing {
                video,
                mut child,
                resume,
            } => match child.try_wait() {
                Ok(None) if !self.playback_running() => {
                    self.youtube.session = Some(Session::Playing {
                        video,
                        child,
                        resume,
                    });
                    false
                }
                // A media control outside the app can start music independently.
                Ok(None) => true,
                Ok(Some(status)) => {
                    if status.code() != Some(youtube::player::BROWSER_OPENED) {
                        self.restore_after_video(resume);
                    }
                    if !status.success() && status.code() != Some(youtube::player::BROWSER_OPENED) {
                        self.notice(
                            "Не удалось запустить проигрыватель. Клип можно открыть на YouTube.",
                        );
                    }
                    true
                }
                Err(_) => {
                    drop(child);
                    self.restore_after_video(resume);
                    self.notice("Проигрыватель YouTube завершился с ошибкой.");
                    true
                }
            },
        }
    }

    fn launch_youtube_player(&mut self, pending: Pending) {
        let Pending {
            video,
            prefer_embed,
            resume,
            ..
        } = pending;
        #[cfg(feature = "youtube-video")]
        if prefer_embed && video.embeddable {
            if let Ok(child) = youtube::player::open(&video.id, &video.title) {
                self.youtube.session = Some(Session::Playing {
                    video,
                    child,
                    resume,
                });
                return;
            }
        }
        #[cfg(not(feature = "youtube-video"))]
        let _ = prefer_embed;
        if webbrowser::open(&youtube::watch_url(&video.id)).is_err() {
            self.restore_after_video(resume);
            self.notice("Не удалось открыть клип в браузере.");
        }
    }

    fn restore_after_video(&mut self, resume: Option<u64>) {
        if resume == Some(self.generation) && self.state.status == Playback::Paused {
            self.send(Command::Toggle);
        }
    }
}

fn play(ui: Ui, video: Video, embed: bool) {
    ui.update(|player| {
        player.youtube.choices = None;
        player.start_youtube_video(video, embed);
    });
}

async fn get_key() -> std::io::Result<Option<Zeroizing<String>>> {
    tokio::task::spawn_blocking(|| credentials::load(SERVICE))
        .await
        .map_err(std::io::Error::other)?
}

async fn search(input: &ClipQuery) -> Lookup {
    match get_key().await {
        Ok(Some(key)) => Lookup::Results(youtube::find_clips(&key, input).await),
        Ok(None) => Lookup::NoKey,
        Err(_) => Lookup::StorageError,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Lookup {
    NoKey,
    StorageError,
    Results(Result<Results, SearchError>),
}

pub(super) fn watch_clip(ui: Ui, track: Track) {
    let (lookup, revision) = {
        let mut state = ui.player;
        let mut player = state.write();
        if !player.settings.youtube_enabled {
            player.notice("Включите YouTube в Настройках → Подключения.");
            drop(player);
            ui.changed(true);
            return;
        }
        player.youtube.lookup = player.youtube.lookup.wrapping_add(1);
        player.youtube.choices = None;
        (player.youtube.lookup, player.youtube.key_revision)
    };
    if let Some(video) = youtube::known_video(track.url.as_deref(), &track.artist, &track.title) {
        play(ui, video, true);
        return;
    }
    let input = ClipQuery {
        id: track.id,
        artist: track.artist,
        title: track.title,
        album: track.album,
        year: track.year,
        duration_ms: track.duration,
        region: track.store,
    };
    spawn_forever(async move {
        let found = search(&input).await;
        {
            let p = ui.player.peek();
            if p.youtube.lookup != lookup
                || p.youtube.key_revision != revision
                || !p.settings.youtube_enabled
            {
                return;
            }
        }
        match found {
            Lookup::Results(Ok(results)) if results.recommended => {
                if let Some(video) = results.videos.into_iter().next() {
                    play(ui, video, true);
                }
            }
            Lookup::Results(Ok(results)) if !results.videos.is_empty() => {
                ui.update(|p| p.youtube.choices = Some((input, results)));
            }
            other => {
                if let Some(message) = search_status(&other) {
                    ui.update(|p| p.notice(message));
                }
                open_in_browser(ui, &youtube::search_url(&input.artist, &input.title));
            }
        }
    });
}

fn search_status(state: &Lookup) -> Option<&'static str> {
    match state {
        Lookup::NoKey => None,
        Lookup::StorageError => Some(KEY_STORAGE_ERROR),
        Lookup::Results(Err(error)) => Some(error.message()),
        Lookup::Results(Ok(results)) if results.videos.is_empty() => {
            Some("Официальный клип на YouTube не найден.")
        }
        Lookup::Results(Ok(results)) if !results.recommended => Some("Выберите подходящий клип."),
        Lookup::Results(Ok(_)) => None,
    }
}

#[component]
pub(super) fn YoutubeChoices() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let Some((input, results)) = ui.player.peek().youtube.choices.clone() else {
        return rsx! {};
    };
    let url = youtube::search_url(&input.artist, &input.title);
    rsx! {
        Modal { title: "Клипы на YouTube", dismiss: move |_| ui.update(|p| p.youtube.choices = None),
            ClipCandidates { videos: results.videos }
            div { class: "modal-actions",
                button { class: "button", onclick: move |_| open_in_browser(ui, &url), "Открыть поиск на YouTube" }
                button { class: "button", onclick: move |_| ui.update(|p| p.youtube.choices = None), "Закрыть" }
            }
        }
    }
}

#[component]
fn ClipCandidates(videos: Vec<Video>) -> Element {
    let ui = use_context::<Ui>();
    rsx! {
        div { class: "video-candidates",
            for video in videos {
                {
                    let chosen = video.clone();
                    let action = if cfg!(feature = "youtube-video") && video.embeddable { "Смотреть" } else { "Открыть на YouTube" };
                    rsx! {
                        div { key: "{video.id}", class: "setting-row",
                            div {
                                p { "{video.title}" }
                                p { class: "subtle", "{video.channel} · YouTube" }
                            }
                            button { class: "button", onclick: move |_| play(ui, chosen.clone(), true), "{action}" }
                        }
                    }
                }
            }
        }
    }
}

#[component]
pub(super) fn MusicVideo(item: Collection) -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let p = ui.player.peek();
    let enabled = p.settings.youtube_enabled;
    let revision = p.youtube.key_revision;
    drop(p);
    let input = ClipQuery {
        id: item.id.clone(),
        artist: item.artist.clone(),
        title: item.name.clone(),
        album: String::new(),
        year: item.year.clone(),
        duration_ms: 0,
        region: item.store.clone(),
    };
    let known = youtube::known_video(item.url.as_deref(), &item.artist, &item.name);
    let mut lookup = use_resource(use_reactive!(
        |(enabled, revision, input, known)| async move {
            let _ = revision;
            if !enabled {
                return None;
            }
            if let Some(video) = known {
                return Some(Lookup::Results(Ok(Results {
                    recommended: true,
                    videos: vec![video],
                })));
            }
            Some(search(&input).await)
        }
    ));
    let state = lookup.read().clone().flatten();
    let (main_clip, others) = match &state {
        Some(Lookup::Results(Ok(results))) if results.recommended => (
            results.videos.first().cloned(),
            results.videos.iter().skip(1).cloned().collect(),
        ),
        Some(Lookup::Results(Ok(results))) => (None, results.videos.clone()),
        _ => (None, Vec::new()),
    };
    let search_url = youtube::search_url(&item.artist, &item.name);
    rsx! {
        section { class: "music-video",
            div { class: "video-stage",
                Cover { art: item.art.clone(), pixels: 1280, eager: true }
                if let Some(video) = main_clip.clone() {
                    button { class: "video-play", "aria-label": "Смотреть клип — {item.name}",
                        onclick: move |_| play(ui, video.clone(), true),
                        Glyph { name: "play" }
                    }
                }
            }
            div { class: "video-details",
                div { class: "video-copy",
                    h1 { "{item.name}" }
                    p { class: "subtle", "{item.artist}" }
                }
                div { class: "action-row",
                    if let Some(video) = main_clip {
                        {
                            let external = video.clone();
                            let source = format!("{} · YouTube", video.channel);
                            let action = if cfg!(feature = "youtube-video") && video.embeddable { "Смотреть клип" } else { "Смотреть на YouTube" };
                            rsx! {
                                button { class: "button primary", onclick: move |_| play(ui, video.clone(), true),
                                    Glyph { name: "play" }
                                    "{action}"
                                }
                                if cfg!(feature = "youtube-video") && external.embeddable {
                                    button { class: "button", onclick: move |_| play(ui, external.clone(), false), "Открыть на YouTube" }
                                }
                                p { class: "video-source subtle", "{source}" }
                            }
                        }
                    } else if enabled && state.is_none() {
                        Loading { label: "Ищем клип на YouTube…", inline: true }
                    } else if enabled {
                        button { class: "button primary", onclick: move |_| open_in_browser(ui, &search_url),
                            Glyph { name: "search" }
                            "Найти на YouTube"
                        }
                        if matches!(state, Some(Lookup::Results(Err(_)) | Lookup::StorageError)) {
                            button { class: "button", onclick: move |_| lookup.restart(), "Повторить поиск" }
                        }
                    }
                }
                if enabled && !others.is_empty() {
                    ClipCandidates { videos: others }
                }
                if !enabled {
                    p { class: "video-source subtle", "YouTube отключён в Настройках → Подключения." }
                } else if let Some(status) = state.as_ref().and_then(search_status) {
                    p { class: "video-source subtle", "{status}" }
                } else if matches!(state, Some(Lookup::NoKey)) {
                    p { class: "video-source subtle", "Ключ YouTube Data API можно добавить в Настройках → Подключения." }
                }
            }
        }
    }
}

#[component]
pub(super) fn YoutubeSettings() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let p = ui.player.peek();
    let enabled = p.settings.youtube_enabled;
    let revision = p.youtube.key_revision;
    drop(p);
    let stored = use_resource(use_reactive!(|(revision,)| async move {
        let _ = revision;
        get_key()
            .await
            .map(|key| key.is_some())
            .map_err(|_| KEY_STORAGE_ERROR)
    }));
    let state = *stored.read();
    let mut working = use_signal(|| false);
    let mut status = use_signal(|| None::<&'static str>);
    let has_key = matches!(state, Some(Ok(true)));
    let secret_label = if has_key {
        "Заменить ключ"
    } else {
        "Добавить ключ"
    };
    let note = if cfg!(feature = "youtube-video") {
        "Ключ нужен для поиска клипов. Проигрыватель YouTube запускается в отдельном окне."
    } else {
        "Ключ нужен для поиска клипов. Видео открывается на YouTube в браузере."
    };
    rsx! {
        Group { title: "YouTube", note,
            Switch { label: "Музыкальные клипы", checked: enabled, change: move |enabled| ui.settings(|s| s.youtube_enabled = enabled) }
            SettingRow { label: "Ключ YouTube Data API",
                hint: if has_key { "Ключ сохранён в диспетчере учётных данных Windows." } else { "Без ключа поиск открывается в браузере." },
                SecretInput { service: SERVICE, label: secret_label,
                    save: move |value: Zeroizing<String>| {
                        if !youtube::valid_key(value.trim()) {
                            status.set(Some("Проверьте формат ключа YouTube Data API."));
                            return;
                        }
                        if working() { return; }
                        working.set(true);
                        spawn(async move {
                            let saved = tokio::task::spawn_blocking(move || credentials::save(SERVICE, value.trim())).await;
                            working.set(false);
                            if matches!(saved, Ok(Ok(()))) {
                                youtube::clear_cache();
                                ui.update(|p| p.youtube.key_revision = p.youtube.key_revision.wrapping_add(1));
                                status.set(Some("Ключ сохранён."));
                            } else {
                                status.set(Some(KEY_STORAGE_ERROR));
                            }
                        });
                    }
                }
                if has_key {
                    button { class: "button", disabled: working(),
                        onclick: move |_| {
                            working.set(true);
                            status.set(Some("Проверяем ключ…"));
                            spawn(async move {
                                let result = match get_key().await {
                                    Ok(Some(key)) => youtube::validate_key(&key).await.map_err(SearchError::message),
                                    Ok(None) => Err("Ключ ещё не добавлен."),
                                    Err(_) => Err(KEY_STORAGE_ERROR),
                                };
                                working.set(false);
                                status.set(Some(result.err().unwrap_or("Ключ принят YouTube Data API.")));
                            });
                        }, "Проверить" }
                    button { class: "button", disabled: working(),
                        onclick: move |_| {
                            working.set(true);
                            spawn(async move {
                                let removed = tokio::task::spawn_blocking(|| credentials::remove(SERVICE)).await;
                                working.set(false);
                                if matches!(removed, Ok(Ok(()))) {
                                    youtube::clear_cache();
                                    ui.update(|p| p.youtube.key_revision = p.youtube.key_revision.wrapping_add(1));
                                    status.set(Some("Ключ удалён."));
                                } else {
                                    status.set(Some(KEY_STORAGE_ERROR));
                                }
                            });
                        }, "Удалить" }
                }
            }
            SettingRow { label: "Google Cloud Console",
                hint: status().or_else(|| state.and_then(Result::err)).map(str::to_owned),
                button { class: "button", onclick: move |_| open_in_browser(ui, CLOUD_CONSOLE), "Открыть консоль" }
            }
        }
    }
}
