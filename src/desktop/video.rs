//! Music videos, played from YouTube only.
//!
//! With a YouTube Data API key the official clip is found by search and plays
//! in the separate YouTube player window (feature `youtube-video`) or the
//! browser. Without a key the browser opens a YouTube search for the clip.

use super::{
    Ui,
    controls::{Glyph, Loading},
    media::Cover,
};
use crate::{
    catalog::Collection,
    youtube::{self, Video},
};
use dioxus::prelude::*;

fn open_in_browser(ui: Ui, url: &str) {
    if webbrowser::open(url).is_err() {
        ui.update(|p| p.notice("Не удалось открыть браузер."));
    }
}

/// Pauses the music and plays `video`, in the player window when it is built in.
fn play(ui: Ui, video: &Video) {
    ui.transport(|p| {
        if p.playback_running() {
            p.toggle();
        }
    });
    #[cfg(feature = "youtube-video")]
    if youtube::player::open(&video.id, &video.title) {
        return;
    }
    open_in_browser(ui, &youtube::watch_url(&video.id));
}

fn api_key(ui: Ui) -> String {
    ui.player.peek().settings.youtube_key.trim().to_owned()
}

/// Finds and plays the clip of a track, for actions outside the video page.
pub(super) fn watch_clip(ui: Ui, artist: String, title: String) {
    let key = api_key(ui);
    if key.is_empty() {
        open_in_browser(ui, &youtube::search_url(&artist, &title));
        return;
    }
    spawn(async move {
        match youtube::find_official(&key, &artist, &title).await {
            Ok(Some(video)) => play(ui, &video),
            Ok(None) => {
                ui.update(|p| p.notice("Официальный клип не найден. Открываем поиск YouTube."));
                open_in_browser(ui, &youtube::search_url(&artist, &title));
            }
            Err(error) => {
                ui.update(|p| p.notice(error.message()));
                open_in_browser(ui, &youtube::search_url(&artist, &title));
            }
        }
    });
}

#[component]
pub(super) fn MusicVideo(item: Collection) -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let key = api_key(ui);
    let has_key = !key.is_empty();
    let (artist, title) = (item.artist.clone(), item.name.clone());
    let search = use_resource(use_reactive!(|(key, artist, title)| async move {
        if key.is_empty() {
            return None;
        }
        Some(youtube::find_official(&key, &artist, &title).await)
    }));
    let search_url = youtube::search_url(&item.artist, &item.name);
    let state = search.read().clone();
    let found = match &state {
        Some(Some(Ok(Some(video)))) => Some(video.clone()),
        _ => None,
    };
    let status = match &state {
        _ if !has_key && cfg!(feature = "youtube-video") => {
            "Без ключа клип ищется в браузере. Добавьте ключ YouTube Data API в Настройках → Подключения, чтобы смотреть его здесь.".to_owned()
        }
        _ if !has_key => "Клип откроется в браузере.".to_owned(),
        None => String::new(),
        Some(Some(Ok(Some(video)))) => format!("YouTube · {}", video.channel),
        Some(Some(Ok(None))) => "Официальный клип на YouTube не найден.".to_owned(),
        Some(Some(Err(error))) => error.message().to_owned(),
        Some(None) => String::new(),
    };
    rsx! {
        section { class: "music-video",
            div { class: "video-stage",
                Cover { art: item.art.clone(), pixels: 1280, eager: true }
                if let Some(video) = found.clone() {
                    button { class: "video-play", "aria-label": "Смотреть клип — {item.name}",
                        onclick: move |_| play(ui, &video),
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
                    if let Some(video) = found {
                        button { class: "button primary", onclick: {
                            let video = video.clone();
                            move |_| play(ui, &video)
                        },
                            Glyph { name: "play" }
                            "Смотреть клип"
                        }
                        button { class: "button", onclick: move |_| open_in_browser(ui, &youtube::watch_url(&video.id)),
                            "Открыть на YouTube"
                        }
                    } else if has_key && state.is_none() {
                        Loading { label: "Ищем клип на YouTube…", inline: true }
                    } else {
                        button { class: "button primary", onclick: move |_| open_in_browser(ui, &search_url),
                            Glyph { name: "search" }
                            "Найти на YouTube"
                        }
                    }
                }
                if !status.is_empty() { p { class: "video-source subtle", "{status}" } }
            }
        }
    }
}
