//! Apple Music music videos: the catalogue lookup from the track menu, the video page,
//! and the in-app preview that pauses and later resumes the music.

use super::{
    Ui,
    controls::Glyph,
    media::Cover,
    player::{Player, View},
};
use crate::{
    i18n::{t, tf},
    catalog::{ApiError, Collection},
    engine::Command,
    model::{Playback, Track},
    music_video::{self, ClipPath},
};
use dioxus::prelude::*;
use std::time::{Duration, Instant};

const PAUSE_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Default)]
pub(super) struct VideoState {
    session: Option<Session>,
    /// The latest track-menu lookup; older answers are dropped.
    lookup: u64,
    runs: u64,
}

/// A preview opened in the app. It starts once the music has paused.
struct Session {
    id: String,
    preview: String,
    playing: bool,
    requested: Instant,
    resume: Option<u64>,
    run: u64,
}

impl VideoState {
    /// Ends the preview without touching the music.
    pub(super) fn stop(&mut self) -> bool {
        self.session.take().is_some()
    }

    pub(super) fn was_waiting(&self) -> bool {
        self.session.as_ref().is_some_and(|session| !session.playing)
    }

    pub(super) fn suppress_resume(&mut self) {
        if let Some(session) = &mut self.session {
            session.resume = None;
        }
    }

    fn of(&self, id: &str) -> Option<&Session> {
        self.session.as_ref().filter(|session| session.id == id)
    }
}

impl Player {
    /// Looks up the song's clip in the Apple Music catalogue (`Event::MusicVideo`).
    pub(super) fn find_clip(&mut self, track: Track) {
        if !self.has_catalog() {
            self.notice(t("Подключите Apple Music, чтобы смотреть клипы."));
            return;
        }
        if !track.playable() {
            self.notice(t("Клипы есть только у песен из каталога Apple Music."));
            return;
        }
        self.video.lookup = self.video.lookup.wrapping_add(1);
        self.notice(t("Ищем клип в Apple Music…"));
        self.send(Command::MusicVideo(self.video.lookup, Box::new(track)));
    }

    #[cfg(test)]
    pub(super) fn video_lookup(&self) -> u64 {
        self.video.lookup
    }

    pub(super) fn music_video_found(
        &mut self,
        lookup: u64,
        result: Result<Option<Box<Collection>>, ApiError>,
    ) {
        if lookup != self.video.lookup {
            return;
        }
        match result {
            Ok(Some(video)) => {
                self.notice = None;
                self.open_collection((*video).clone());
                self.start_clip(&video, music_video::IN_APP_PREVIEW);
            }
            Ok(None) => self.notice(t("В Apple Music нет клипа к этой песне.")),
            Err(error) => self.notice(error.message()),
        }
    }

    /// Plays the preview in the app when this build can; otherwise the page offers
    /// Apple Music. Playing music is paused first and resumed afterwards.
    pub(super) fn start_clip(&mut self, video: &Collection, in_app: bool) {
        let ClipPath::Preview(preview) = music_video::clip_path(video, in_app) else {
            return;
        };
        let resume = match self.video.session.take() {
            Some(previous) => previous.resume,
            None => self.playback_running().then_some(self.generation),
        };
        if self.playback_running() {
            self.send(Command::Toggle);
        }
        self.video.runs = self.video.runs.wrapping_add(1);
        self.video.session = Some(Session {
            id: video.id.clone(),
            preview,
            playing: false,
            requested: Instant::now(),
            resume,
            run: self.video.runs,
        });
        self.poll_clip();
    }

    /// Starts the preview once the music has paused and ends it when the music starts
    /// again or its page is left. Returns whether the page must render again.
    pub(super) fn poll_clip(&mut self) -> bool {
        let Some(session) = &self.video.session else {
            return false;
        };
        let on_page = self.view == View::Collection
            && self.collection.as_ref().is_some_and(|item| item.id == session.id);
        if !on_page {
            self.stop_clip();
            return true;
        }
        if session.playing {
            if self.playback_running() {
                // Music started from elsewhere (a media key, the title bar).
                self.video.session = None;
                return true;
            }
            return false;
        }
        if self.playback_running() {
            if session.requested.elapsed() >= PAUSE_TIMEOUT {
                self.video.session = None;
                self.notice(t("Apple Music не подтвердила паузу. Попробуйте ещё раз."));
                return true;
            }
            return false;
        }
        if let Some(session) = &mut self.video.session {
            session.playing = true;
        }
        true
    }

    /// Closes the preview and resumes the music it paused.
    pub(super) fn stop_clip(&mut self) {
        if let Some(session) = self.video.session.take()
            && session.resume == Some(self.generation)
            && self.state.status == Playback::Paused
        {
            self.send(Command::Toggle);
        }
    }

    fn clip_ended(&mut self, run: u64, finished: bool) {
        if self.video.session.as_ref().is_some_and(|session| session.run == run) {
            self.stop_clip();
            if !finished {
                self.notice(t("Не удалось воспроизвести превью клипа."));
            }
        }
    }
}

pub(super) fn watch_clip(ui: Ui, track: Track) {
    ui.update(|player| player.find_clip(track));
}

fn open_in_browser(ui: Ui, url: &str) {
    if webbrowser::open(url).is_err() {
        ui.update(|p| p.notice(t("Не удалось открыть браузер.")));
    }
}

/// «Смотреть клип» in a song's menu.
#[component]
pub(super) fn ClipMenuItem(track: Track) -> Element {
    let ui = use_context::<Ui>();
    let enabled = ui.player.peek().has_catalog() && track.playable();
    rsx! {
        div { class: "menu-row",
            hr {}
            button { disabled: !enabled, onclick: move |_| watch_clip(ui, track.clone()), {t("Смотреть клип")} }
        }
    }
}

#[component]
pub(super) fn MusicVideo(item: Collection) -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let session = player.video.of(&item.id).map(|session| (session.playing, session.preview.clone(), session.run));
    let volume = f64::from(player.effective_volume()) / 100.0;
    drop(player);
    let path = music_video::clip_path(&item, music_video::IN_APP_PREVIEW);
    let preview = matches!(path, ClipPath::Preview(_));
    let playing = session.as_ref().is_some_and(|(playing, ..)| *playing);
    let waiting = session.is_some() && !playing;
    let link = item.url.clone().map(|url| (url.clone(), url));
    let (start, watch) = (item.clone(), item.clone());
    let source = match &path {
        ClipPath::Preview(_) => t("Превью клипа из каталога Apple Music. Полный клип — в Apple Music."),
        ClipPath::AppleMusic(_) if music_video::IN_APP_PREVIEW => {
            t("Apple Music не дала превью этого клипа. Полный клип — в Apple Music.")
        }
        ClipPath::AppleMusic(_) => t("В этой сборке клипы открываются в Apple Music."),
        ClipPath::Unavailable => t("Клип недоступен в вашем регионе Apple Music."),
    };
    rsx! {
        section { class: "music-video",
            div { class: "video-stage", "data-playing": playing.to_string(),
                // The poster keeps the stage's size and shows until the first frame.
                Cover { art: item.art.clone(), pixels: 1200, eager: true }
                if let Some((true, url, run)) = session {
                    div { key: "{run}", class: "clip-surface",
                        ClipSurface { url, run, volume }
                    }
                } else {
                    if preview && !waiting {
                        button { class: "video-play", "aria-label": tf("Смотреть превью клипа — {}", &[&item.name]),
                            onclick: move |_| ui.update(|p| p.start_clip(&start, true)),
                            Glyph { name: "play" }
                        }
                    }
                }
            }
            div { class: "video-details",
                div { class: "video-copy",
                    h1 { "{item.name}" }
                    p { class: "subtle", "{item.artist}" }
                }
                div { class: "action-row",
                    if playing || waiting {
                        button { class: "button primary", onclick: move |_| ui.update(Player::stop_clip),
                            Glyph { name: "pause" }
                            {t("Остановить")}
                        }
                    } else if preview {
                        button { class: "button primary", onclick: move |_| ui.update(|p| p.start_clip(&watch, true)),
                            Glyph { name: "play" }
                            {t("Смотреть превью")}
                        }
                    }
                    if let Some((href, url)) = link {
                        a { class: if preview { "button apple-music-link" } else { "button primary apple-music-link" },
                            href,
                            onclick: move |event: MouseEvent| {
                                event.prevent_default();
                                open_in_browser(ui, &url);
                            },
                            {t("Открыть в Apple Music")}
                        }
                    }
                }
                p { class: "video-source subtle", "{source}" }
            }
        }
    }
}

/// The playing preview: Media Foundation frames on the Windows Blitz renderer, an HTML
/// `video` element in the WebView.
#[component]
fn ClipSurface(url: String, run: u64, volume: f64) -> Element {
    let ui = use_context::<Ui>();
    let ended = move |finished: bool| ui.update(|p| p.clip_ended(run, finished));
    #[cfg(all(feature = "blitz-ui", windows))]
    return rsx! { super::artwork::PreviewVideo { url, volume, on_end: ended } };
    #[cfg(all(feature = "dioxus-ui", not(feature = "blitz-ui")))]
    let _ = volume;
    #[cfg(all(feature = "dioxus-ui", not(feature = "blitz-ui")))]
    return rsx! {
        video { src: "{url}", autoplay: true, controls: true, playsinline: true,
            onended: move |_| ended(true),
            onerror: move |_| ended(false),
        }
    };
    #[cfg(not(any(
        all(feature = "blitz-ui", windows),
        all(feature = "dioxus-ui", not(feature = "blitz-ui"))
    )))]
    {
        let _ = (url, volume, ended);
        rsx! {}
    }
}
