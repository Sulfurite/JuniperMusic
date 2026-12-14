use super::{Player, Ui, controls, pages, shell};
use crate::{
    engine::Connection,
    lyrics,
    model::{LyricsBackground, LyricsRenderer, LyricsStyle, Playback, Settings, Track},
};
use dioxus::prelude::*;
use std::{sync::Arc, time::Instant};

#[test]
#[ignore = "interactive Windows GPU check with local lyrics and artwork"]
fn lyrics_window_fixture() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let _runtime = runtime.enter();
    shell::launch_fixture(LyricsFixture, &Settings::default());
}

const SONGS: [&str; 3] = ["Обычный текст", "LRCLIB по строкам", "Apple TTML по словам"];

#[component]
fn LyricsFixture() -> Element {
    let window = shell::use_window();
    let directory = use_hook(|| Arc::new(tempfile::tempdir().expect("fixture profile")));
    let player = use_hook(|| {
        let mut settings = Settings::default();
        settings.extensions.lyrics_style = LyricsStyle::Spicy;
        if std::env::var("JUNIPER_QA_RENDERER").as_deref() == Ok("bloom") {
            settings.extensions.spicy_lyrics.renderer = LyricsRenderer::Bloom;
        }
        settings.extensions.lyric_stage = true;
        settings.extensions.lyric_stage_options.artwork = crate::model::LyricStageArtwork::Poster;
        settings.extensions.lyric_stage_options.controls = crate::model::LyricStageControls::Both;
        settings.extensions.spicy_lyrics.background = LyricsBackground::Dynamic;
        settings.extensions.spicy_lyrics.artwork_background = true;
        let mut player =
            Player::from_settings(settings, directory.path().join("settings.json"), None);
        player.connection = Connection::Ready {
            store: None,
            aac: false,
            embedded_auth: false,
            catalog_error: None,
        };
        for (index, lyrics) in lyrics::desktop_fixtures().into_iter().enumerate() {
            player.lyrics_cache.insert(
                (index.to_string(), "us".into()),
                (Instant::now(), Arc::new(lyrics)),
            );
        }
        // JUNIPER_QA_SONG picks the fixture (2 = word-timed Apple TTML) for unattended runs.
        let song = std::env::var("JUNIPER_QA_SONG")
            .ok()
            .and_then(|value| value.parse().ok())
            .filter(|&index: &usize| index < SONGS.len())
            .unwrap_or(0);
        select(&mut player, song);
        player.toggle_lyrics();
        player.lyrics_stage = std::env::var_os("JUNIPER_QA_STAGE").is_some();
        CopyValue::new(player)
    });
    let ui = use_context_provider(|| Ui {
        player,
        structure: Signal::new(0),
        playback: Signal::new(0),
        queue: Signal::new(0),
        rail: Signal::new(None),
        menu: Signal::new(None),
        search: Signal::new(super::search::Search::default()),
    });
    use_context_provider(|| {
        Arc::new(image::RgbaImage::from_fn(160, 96, |x, y| {
            image::Rgba([70 + x as u8, 28 + y as u8, 185 - x as u8, 255])
        }))
    });
    controls::use_overlay();
    use_effect({
        let window = window.clone();
        move || window.show()
    });
    // JUNIPER_QA_SECONDS closes the window after that many seconds, for frame-probe runs.
    use_future({
        let window = window.clone();
        move || {
            let window = window.clone();
            async move {
                let Some(seconds) = std::env::var("JUNIPER_QA_SECONDS")
                    .ok()
                    .and_then(|value| value.parse::<u64>().ok())
                else {
                    return;
                };
                tokio::time::sleep(std::time::Duration::from_secs(seconds)).await;
                shell::later(window, |window| window.close());
            }
        }
    });
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let [width, height] = window.viewport();
    let stage = player.lyrics_stage;
    rsx! {
        div { class: "app", "data-renderer": "native", "data-lyrics-style": "spicy", "data-lyrics-stage": stage.to_string(),
            style: "--window-width:{width}px;--window-height:{height}px;--cq:8px;",
            if stage { pages::LyricsStage {} }
            else {
                header { style: "display:flex;align-items:center;gap:8px;padding:8px;",
                    for (index, name) in SONGS.into_iter().enumerate() {
                        button { class: "button", onclick: move |_| ui.update(|p| select(p, index)), "{name}" }
                    }
                    button { class: "button", onclick: move |_| ui.update(Player::toggle_lyrics), "Показать / скрыть" }
                    button { class: "button", onclick: move |_| ui.update(|p| {
                        p.state.position = p.position();
                        p.synced = Instant::now();
                        p.state.status = if p.state.status == Playback::Playing { Playback::Paused } else { Playback::Playing };
                    }), "Пауза / играть" }
                    button { class: "button", onclick: move |_| ui.update(|p| p.seek_from_lyrics(5_000)), "К 0:05" }
                    button { class: "button", onclick: move |_| ui.update(|p| {
                        let renderer = &mut p.settings.extensions.spicy_lyrics.renderer;
                        *renderer = if *renderer == LyricsRenderer::Spring { LyricsRenderer::Bloom } else { LyricsRenderer::Spring };
                    }), "Spring / Bloom" }
                    button { class: "button", onclick: move |_| shell::later(window.clone(), |window| window.close()), "Закрыть QA" }
                }
                div { style: "display:flex; justify-content:flex-end; min-height:0;",
                    if player.lyrics_open { pages::ListeningPanel {} }
                }
            }
            controls::Overlay {}
        }
    }
}

fn select(player: &mut Player, index: usize) {
    let track = Track {
        id: index.to_string(),
        store: "us".into(),
        title: SONGS[index].into(),
        artist: "Juniper QA".into(),
        duration: 20_000,
        // The fixture supplies pixels directly to the renderer.
        art: Some("fixture".into()),
        ..Track::default()
    };
    player.settings.queue.current = Some(track);
    let next = (index + 1) % SONGS.len();
    player.settings.queue.upcoming = vec![Track {
        id: next.to_string(),
        store: "us".into(),
        title: SONGS[next].into(),
        artist: "Juniper QA".into(),
        duration: 20_000,
        ..Track::default()
    }];
    player.state.position = 0;
    player.state.status = Playback::Playing;
    player.synced = Instant::now();
    player.refresh_lyrics();
}
