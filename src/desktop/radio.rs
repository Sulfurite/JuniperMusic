//! Radio: the station page, station cards and the now-playing view of a station.
//!
//! Stations reuse the catalog card classes (`card-tile`, `music-card`, `featured-grid`,
//! `cards`) and the title bar's `now` layout; only the badges are radio-specific.

use super::{
    Ui,
    controls::{Glyph, IconButton, Slider},
    media::Cover,
    player::{Player, View},
    time_text,
};
use crate::{
    i18n::{n_, t, tf},
    catalog::{ApiError, Collection, Page},
    engine::{Command, Connection},
    model::{Playback, State, Track},
    radio::{self, Station},
};
use dioxus::prelude::*;
use std::{collections::HashSet, sync::Arc, time::Instant};

/// Songs left in the queue when the next ones of a station are asked for, so the station
/// plays on without a gap.
const STATION_PREFETCH: usize = 2;
/// The songs of a station the player remembers to tell them from songs the user queued.
const STATION_MEMORY: usize = 400;

/// A song-sequence station playing through the queue: Apple Music sends its songs ten at a
/// time, and the player asks for more while the station's own songs play.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::desktop) struct StationFlow {
    pub(in crate::desktop) station: Station,
    songs: HashSet<String>,
    pub(in crate::desktop) request: u64,
    pub(in crate::desktop) pending: bool,
    started: bool,
}

impl StationFlow {
    pub(in crate::desktop) fn plays(&self, id: &str) -> bool {
        self.songs.contains(id)
    }
}

impl Player {
    /// Tunes in to `station`. A live broadcast plays through the core and the queue resumes
    /// with the next song played; a song station replaces what comes next with its songs.
    pub(super) fn play_station(&mut self, station: Station) {
        self.cancel_fade();
        if !self.playable() {
            self.notice(t("Подключите Apple Music в настройках."));
            return;
        }
        if !station.playable() {
            self.notice(radio::INVALID);
            return;
        }
        if !station.live {
            self.start_station_flow(station);
            return;
        }
        if !self.radio_supported() {
            self.notice(radio::UNSUPPORTED);
            return;
        }
        self.cancel_interruption();
        self.station_flow = None;
        self.pending_seek = None;
        self.pending_collection = None;
        self.wave_pending = false;
        self.generation += 1;
        self.state = State {
            status: Playback::Buffering,
            ..State::default()
        };
        self.seek = None;
        self.synced = Instant::now();
        self.radio = Some(station.clone());
        self.refresh_cover_tone();
        self.send(Command::PlayStation {
            generation: self.generation,
            station,
        });
    }

    fn start_station_flow(&mut self, station: Station) {
        let request = self.station_flow.as_ref().map_or(1, |flow| flow.request + 1);
        self.pending_collection = None;
        self.wave_pending = false;
        self.station_flow = Some(StationFlow { station: station.clone(), songs: HashSet::new(), request, pending: true, started: false });
        self.notice(t("Подбираем песни станции…"));
        self.send(Command::StationTracks(request, Box::new(station)));
    }

    /// Asks for the station's next songs while one of its own songs plays and the queue runs
    /// low. Returns whether a request is on its way.
    pub(super) fn continue_station(&mut self) -> bool {
        let current = self.settings.queue.current.as_ref().map(|track| track.id.clone());
        let upcoming = self.settings.queue.upcoming.len();
        let Some(flow) = self.station_flow.as_mut() else { return false };
        if !current.is_some_and(|id| flow.songs.contains(&id)) {
            // The user chose other music: the station has stopped.
            self.station_flow = None;
            return false;
        }
        if flow.pending {
            return true;
        }
        if upcoming > STATION_PREFETCH {
            return false;
        }
        flow.pending = true;
        flow.request += 1;
        let (request, station) = (flow.request, flow.station.clone());
        self.send(Command::StationTracks(request, Box::new(station)));
        true
    }

    /// The next songs of the station: the first ones start it, later ones extend the queue.
    pub(super) fn station_tracks(&mut self, request: u64, station: &str, result: Result<Vec<Track>, ApiError>) {
        let Some(flow) = self.station_flow.as_mut() else { return };
        if flow.request != request || flow.station.id != station {
            return;
        }
        flow.pending = false;
        let tracks = match result.map(|mut tracks| {
            tracks.retain(|t| !t.blocked(&self.settings.blocked_artists));
            tracks
        }) {
            Ok(tracks) if !tracks.is_empty() => tracks,
            Ok(_) => {
                self.station_flow = None;
                self.notice(t("Станция не прислала песен."));
                return;
            }
            Err(error) => {
                self.station_flow = None;
                self.notice(error.message());
                return;
            }
        };
        if flow.songs.len() > STATION_MEMORY {
            flow.songs.clear();
            if let Some(current) = &self.settings.queue.current {
                flow.songs.insert(current.id.clone());
            }
        }
        flow.songs.extend(tracks.iter().map(|track| track.id.clone()));
        let starting = !flow.started;
        flow.started = true;
        if starting {
            self.notice = None;
            self.settings.queue.begin_list(Vec::new(), tracks, true);
            self.settings.queue.end_list();
            self.next(false);
        } else {
            let idle = matches!(self.state.status, Playback::Idle | Playback::Ended)
                && self.settings.queue.upcoming.is_empty();
            self.settings.queue.upcoming.extend(tracks);
            if idle {
                self.next(false);
            }
        }
        self.changed();
    }

    /// The core reports AAC (and with it `liveRadio`) once it is connected.
    pub(super) fn radio_supported(&self) -> bool {
        !matches!(self.connection, Connection::Ready { aac: false, .. })
    }

    /// Opens the radio page. It is a reserved collection, so history and the page cache
    /// treat it like any other page without a dedicated `View`.
    pub(super) fn open_radio(&mut self) {
        self.open_collection(page_collection());
    }

    pub(super) fn on_radio_page(&self) -> bool {
        self.view == View::Collection && self.collection.as_ref().is_some_and(is_page)
    }

    fn on_air(&self, station: &Station) -> bool {
        let tuned = self.radio.as_ref().is_some_and(|current| current.id == station.id)
            || self.station_flow.as_ref().is_some_and(|flow| flow.station.id == station.id);
        tuned && !matches!(self.state.status, Playback::Idle | Playback::Ended | Playback::Error)
    }

    /// A station can start: live broadcasts need the core's AAC decoder, song stations do not.
    pub(super) fn can_play_station(&self, station: &Station) -> bool {
        self.playable() && station.playable() && (!station.live || self.radio_supported())
    }
}

/// `Collection::kind` of the radio page.
const PAGE_KIND: &str = "radio";
const TITLE: &str = n_("Радио");

fn page_collection() -> Collection {
    Collection {
        id: PAGE_KIND.into(),
        kind: PAGE_KIND.into(),
        name: TITLE.into(),
        ..Station::default().collection()
    }
}

fn is_page(item: &Collection) -> bool {
    item.kind == PAGE_KIND && item.id == PAGE_KIND
}

/// The name a page shows for a collection: the radio page's own title is translated.
pub(super) fn collection_title(item: &Collection) -> &str {
    if is_page(item) { t(TITLE) } else { &item.name }
}

/// The «Радио» sidebar entry, styled like the other navigation buttons.
#[component]
pub(super) fn RadioNav() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let selected = ui.player.peek().on_radio_page();
    rsx! {
        button {
            class: "nav-item",
            title: t(TITLE),
            "aria-label": t(TITLE),
            "aria-current": if selected { "page" } else { "false" },
            onclick: move |_| ui.update(Player::open_radio),
            Glyph { name: "radio" }
            span { {t(TITLE)} }
        }
    }
}

/// A station's context menu: stations are played, never opened.
#[component]
pub(super) fn StationMenu(station: Station) -> Element {
    let ui = use_context::<Ui>();
    let player = ui.player.peek();
    let can_play = player.can_play_station(&station);
    rsx! {
        if can_play {
            button { onclick: move |_| ui.update(|p| p.play_station(station.clone())), {t("Слушать станцию")} }
            hr {}
        }
        button { onclick: move |_| ui.update(Player::open_radio), {t("Все радиостанции")} }
    }
}

/// The radio page as the engine delivered it; compared by identity like other pages.
#[derive(Clone)]
pub(super) struct RadioData(pub Arc<Page>);

impl PartialEq for RadioData {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

#[component]
pub(super) fn RadioPage(page: RadioData) -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let supported = player.radio_supported();
    let stations = |title: &str| -> Vec<Station> {
        page.0
            .groups
            .iter()
            .filter(|group| group.title == title)
            .flat_map(|group| &group.collections)
            .filter_map(Station::from_collection)
            .collect()
    };
    let live = stations(radio::LIVE_GROUP);
    let shelves = [radio::PERSONAL_GROUP, radio::RECENT_GROUP]
        .into_iter()
        .map(|title| (title, stations(title)))
        .filter(|(_, stations)| !stations.is_empty())
        .collect::<Vec<_>>();
    let empty = live.is_empty() && shelves.is_empty();
    rsx! {
        h1 { {t(TITLE)} }
        if !supported {
            div { class: "radio-note", role: "status",
                Glyph { name: "info" }
                p { {t(radio::UNSUPPORTED)} }
            }
        }
        if empty {
            p { class: "empty", {t("Apple Music не вернул радиостанции для этого региона.")} }
        }
        if !live.is_empty() {
            section { class: "shelf radio-live",
                h2 { {t(radio::LIVE_GROUP)} }
                div { class: "featured-grid",
                    for station in live {
                        StationCard { key: "{station.id}", station, featured: true }
                    }
                }
            }
        }
        for (title, stations) in shelves {
            section { key: "{title}", class: "shelf",
                h2 { {t(title)} }
                div { class: "cards",
                    for station in stations {
                        StationCard { key: "{station.id}", station }
                    }
                }
            }
        }
    }
}

/// A station card: a click tunes in (or pauses the station already on air).
#[component]
pub(super) fn StationCard(station: Station, #[props(default)] featured: bool) -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.playback.read();
    let player = ui.player.peek();
    let on_air = player.on_air(&station);
    let can_play = player.can_play_station(&station);
    let subtitle = station.subtitle();
    let editorial = station.notes.clone().filter(|_| featured);
    let (icon, label) = if on_air && player.playback_running() {
        ("pause", t("Поставить радио на паузу"))
    } else {
        ("play", t("Слушать станцию"))
    };
    let listen = station.clone();
    let tune = station.clone();
    let act = move |station: Station| {
        let playing = ui.player.peek().on_air(&station);
        if playing {
            ui.transport(Player::toggle);
        } else {
            ui.update(|p| p.play_station(station));
        }
    };
    rsx! {
        article { class: "card-tile station-card", class: if featured { "featured" },
            "data-live": station.live.to_string(), "data-on-air": on_air.to_string(),
            button { class: "music-card", title: "{station.name}",
                onclick: move |_| act(listen.clone()),
                Cover { art: station.art.clone(), pixels: if featured { 720 } else { 400 }, eager: featured }
                span { class: "station-badge", "{station.badge()}" }
                span { class: "card-copy",
                    strong { title: "{station.name}", "{station.name}" }
                    if let Some(notes) = editorial {
                        span { class: "card-editorial", title: "{notes}", "{notes}" }
                    } else {
                        span { title: "{subtitle}", "{subtitle}" }
                    }
                }
            }
            if can_play {
                IconButton { class: "card-play", icon, label, action: move |_| act(tune.clone()) }
            }
        }
    }
}

/// The title bar's now-playing block while a station is on air.
#[component]
pub(super) fn StationNowPlaying(station: Station) -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.playback.read();
    let player = ui.player.peek();
    let mini = player.settings.mini;
    let line = match player.state.status {
        Playback::Buffering => t("Подключаемся к эфиру…").to_owned(),
        Playback::Paused => tf("{} · пауза", &[&station.subtitle()]),
        Playback::Error => t("Станция недоступна").to_owned(),
        Playback::Idle | Playback::Ended => tf("{} · остановлено", &[&station.subtitle()]),
        Playback::Playing => station.subtitle(),
    };
    // A live broadcast has no length; song-sequence stations may report the current song's.
    let duration = if station.live { 0 } else { player.state.duration };
    let position = player.position().min(duration);
    rsx! {
        div { class: "now station-now", "data-live": station.live.to_string(),
            Cover { art: station.art.clone(), pixels: 128, class: "now-art" }
            div { class: "now-meta",
                div { class: "now-heading",
                    span { class: "now-badge", "data-live": station.live.to_string(), "{station.badge()}" }
                    strong { class: "now-title", title: "{station.name}", "{station.name}" }
                }
                div { class: "now-subtitle",
                    span { title: "{line}", "{line}" }
                }
            }
            if !mini {
                super::signal_path_ui::QualityBadge { radio: true }
            }
            if duration > 0 && !mini {
                div { class: "now-progress",
                    div { class: "now-times", "aria-hidden": "true",
                        time { "{time_text(position)}" }
                        time { "{time_text(duration)}" }
                    }
                    Slider {
                        min: 0.0, max: duration as f64, step: 100.0, value: position as f64,
                        disabled: true, label: t("Позиция в песне станции"),
                        change: move |_| {},
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        catalog::Group,
        engine::Event,
        model::{Settings, Track},
    };
    use std::path::PathBuf;

    fn station(id: &str, name: &str, live: bool) -> Station {
        Station {
            id: id.into(),
            store: "us".into(),
            name: name.into(),
            art: Some("https://is1-ssl.mzstatic.com/image/thumb/radio/{w}x{h}bb.jpg".into()),
            notes: live.then(|| "Новая музыка, которая важна.".into()),
            provider: String::new(),
            live,
            url: None,
        }
    }

    fn ready(aac: bool) -> Player {
        let mut player = Player::from_settings(Settings::default(), PathBuf::new(), None);
        player.connection = Connection::Ready {
            store: Some("us".into()),
            aac,
            embedded_auth: false,
            catalog_error: None,
        };
        player
    }

    #[test]
    fn a_station_takes_over_playback_until_a_song_is_played() {
        let mut player = ready(true);
        let song = Track {
            id: "1".into(),
            title: "Song".into(),
            duration: 200_000,
            ..Track::default()
        };
        player.settings.queue.start(song.clone());
        player.settings.queue.upcoming.push(Track {
            id: "2".into(),
            ..Track::default()
        });
        player.play_station(station("ra.978194965", "Apple Music 1", true));
        assert_eq!(player.radio.as_ref().map(|s| s.id.as_str()), Some("ra.978194965"));
        assert_eq!(player.state.status, Playback::Buffering);
        let generation = player.generation;

        // Previous has no meaning on air; the broadcast's end does not advance the queue.
        player.previous();
        player.receive(Event::Playback(
            generation,
            State {
                status: Playback::Ended,
                ..State::default()
            },
        ));
        assert_eq!(player.generation, generation);
        assert_eq!(player.settings.queue.upcoming.len(), 1);
        assert!(player.radio.is_some());
        // Radio is not counted as a played song.
        assert!(player.settings.queue.recent().next().is_none());

        // Starting a song or the queue (next, an album, a playlist) leaves the radio.
        player.next(false);
        assert!(player.radio.is_none());
        assert_eq!(player.settings.queue.current.as_ref().map(|t| t.id.as_str()), Some("2"));
        assert_eq!(player.generation, generation + 1);
        player.play_station(station("ra.978194965", "Apple Music 1", true));
        player.play(song);
        assert!(player.radio.is_none());
        assert_eq!(player.generation, generation + 3);
    }

    fn songs(from: u32, count: u32) -> Vec<Track> {
        (from..from + count)
            .map(|n| Track { id: n.to_string(), store: "us".into(), title: format!("Song {n}"), duration: 200_000, ..Track::default() })
            .collect()
    }

    #[test]
    fn station_preserves_manual_entries_and_filters_artist_ids() {
        let mut player = ready(false);
        let personal = station("ra.u-6f0b1c2d", "Station", false);
        player.toggle_block("77", "Blocked");
        let mut batch = songs(1, 4);
        batch[0].artist_ids.push("77".into());
        batch[2].artist = "Blocked".into();
        player.settings.queue.enqueue([batch[0].clone()], true);
        player.play_station(personal.clone());
        let request = player.station_flow.as_ref().unwrap().request;
        player.receive(Event::StationTracks(request, personal.id.clone(), Ok(batch)));
        assert_eq!(player.settings.queue.current.as_ref().unwrap().id, "2");
        assert_eq!(player.settings.queue.upcoming.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["1", "4"]);
        assert!(player.settings.queue.upcoming[0].queued_by_user);
    }

    /// A personal station plays its songs through the queue, asks for more before the queue
    /// runs dry, and stops once the user plays other music. It needs no AAC decoder.
    #[test]
    fn a_song_station_fills_the_queue_and_keeps_going() {
        let mut player = ready(false);
        let personal = station("ra.u-6f0b1c2d", "Станция Ивана", false);
        assert!(player.can_play_station(&personal), "song stations play without AAC");
        player.settings.queue.upcoming = songs(900, 3);
        player.play_station(personal.clone());
        assert!(player.radio.is_none(), "not a live broadcast");
        let flow = player.station_flow.clone().expect("the station is tuned");
        player.receive(Event::StationTracks(flow.request, personal.id.clone(), Ok(songs(1, 4))));
        assert_eq!(player.settings.queue.current.as_ref().map(|t| t.id.as_str()), Some("1"));
        assert_eq!(player.settings.queue.upcoming.len(), 3, "the station replaced what came next");
        assert!(player.on_air(&personal) || player.state.status == Playback::Buffering);

        // Two songs left: the next ones are asked for while the second plays.
        player.next(false);
        let flow = player.station_flow.clone().unwrap();
        assert!(flow.pending, "asked for more before the queue ran dry");
        player.next(false);
        assert_eq!(player.station_flow.as_ref().unwrap().request, flow.request, "asked once");
        player.receive(Event::StationTracks(flow.request, personal.id.clone(), Ok(songs(5, 4))));
        assert_eq!(player.settings.queue.upcoming.len(), 5);
        // An old answer is ignored.
        player.receive(Event::StationTracks(flow.request - 1, personal.id.clone(), Ok(songs(50, 4))));
        assert_eq!(player.settings.queue.upcoming.len(), 5);

        // The user plays something else: the station is over.
        player.launch(songs(700, 1).remove(0));
        player.next(false);
        assert!(player.station_flow.is_none());
    }

    /// Stations, answers in any order (late, repeated, failed, empty), skips and other songs
    /// at random: the player never panics, never asks for more songs twice at once, and the
    /// queue of a station stays short.
    #[test]
    fn song_stations_under_random_events() {
        let mut rng = crate::desktop::stress::Rng::new(0x5eed_4ad1);
        let mut player = ready(rng.chance(50));
        let stations = [station("ra.u-1", "Первая", false), station("ra.u-2", "Вторая", false), station("ra.978194965", "Apple Music 1", true)];
        let mut next_song = 1u32;
        let mut sent = Vec::new();
        for step in 0..4000 {
            match rng.below(8) {
                0 => player.play_station(stations[rng.below(stations.len())].clone()),
                1 | 2 => {
                    let request = player.station_flow.as_ref().map_or(0, |flow| flow.request);
                    let request = if rng.chance(20) { request.saturating_sub(rng.below(3) as u64) } else { request };
                    let station = stations[rng.below(stations.len())].id.clone();
                    let result = match rng.below(6) {
                        0 => Err(ApiError::Unavailable),
                        1 => Ok(Vec::new()),
                        _ => {
                            let count = 1 + rng.below(10) as u32;
                            next_song += count;
                            Ok(songs(next_song - count, count))
                        }
                    };
                    player.receive(Event::StationTracks(request, station, result));
                }
                3 | 4 => player.next(rng.chance(50)),
                5 => player.previous(),
                6 if rng.chance(30) => player.launch(songs(90_000 + step, 1).remove(0)),
                _ => {
                    let generation = player.generation;
                    let status = [Playback::Playing, Playback::Paused, Playback::Ended, Playback::Error][rng.below(4)];
                    player.receive(Event::Playback(generation, State { status, ..State::default() }));
                }
            }
            if let Some(flow) = &player.station_flow {
                if flow.pending { sent.push(flow.request); }
                assert!(player.settings.queue.upcoming.len() <= 64, "step {step}: the station queue keeps growing");
            }
        }
        sent.dedup();
        assert!(!sent.is_empty(), "the station asked for more songs at some point");
    }

    #[test]
    fn a_song_station_that_fails_says_why_and_stops() {
        let mut player = ready(true);
        let personal = station("ra.u-1", "Станция", false);
        player.play_station(personal.clone());
        let request = player.station_flow.as_ref().unwrap().request;
        player.receive(Event::StationTracks(request, personal.id.clone(), Ok(Vec::new())));
        assert!(player.station_flow.is_none());
        assert!(player.notice.is_some_and(|(text, _)| text.contains("не прислала")));
        player.play_station(personal.clone());
        let request = player.station_flow.as_ref().unwrap().request;
        player.receive(Event::StationTracks(request, personal.id, Err(ApiError::Authorization)));
        assert!(player.station_flow.is_none());
    }

    #[test]
    fn the_radio_page_is_a_reserved_collection_in_history() {
        let mut player = ready(true);
        assert!(!player.on_radio_page());
        player.open_radio();
        assert!(player.on_radio_page());
        assert_eq!(player.view.title(), View::Collection.title());
        player.go_back();
        assert!(!player.on_radio_page());
        player.go_forward();
        assert!(player.on_radio_page());
        // A station card is never mistaken for the page.
        assert!(!is_page(&station("radio", "Радио", false).collection()));
    }

    #[test]
    fn a_core_without_aac_explains_why_radio_does_not_play() {
        let mut player = ready(false);
        player.play_station(station("ra.978194965", "Apple Music 1", true));
        assert!(player.radio.is_none());
        assert_eq!(player.generation, 0);
        assert_eq!(player.notice.map(|(text, _)| text), Some(radio::UNSUPPORTED));
    }

    /// Headless Blitz renders of the radio components with a fixture player.
    mod rendering {
        use super::*;
        use dioxus::native::{DioxusDocument, DocumentConfig};

        thread_local! {
            static FIXTURE: std::cell::RefCell<Option<Player>> = const { std::cell::RefCell::new(None) };
        }

        fn provide() -> Ui {
            let player = use_hook(|| {
                CopyValue::new(FIXTURE.with(|slot| slot.borrow_mut().take()).expect("fixture player"))
            });
            use_context_provider(|| Ui {
                player,
                structure: Signal::new(0),
                playback: Signal::new(0),
                queue: Signal::new(0),
                rail: Signal::new(None),
                menu: Signal::new(None),
                search: Signal::new(crate::desktop::search::Search::default()),
            })
        }

        fn render(player: Player, app: fn() -> Element) -> DioxusDocument {
            FIXTURE.with(|slot| *slot.borrow_mut() = Some(player));
            let mut doc = DioxusDocument::new(VirtualDom::new(app), DocumentConfig::default());
            for css in [include_str!("style.css"), include_str!("native.css"), include_str!("blitz.css")] {
                doc.create_head_element("style", &[], &Some(css.into()));
            }
            doc.initial_build();
            doc.resolve(0.0);
            doc
        }

        fn count(doc: &DioxusDocument, selector: &str) -> usize {
            doc.query_selector_all(selector).unwrap().len()
        }

        fn text(doc: &DioxusDocument, selector: &str) -> String {
            let id = doc.query_selector(selector).unwrap().unwrap_or_else(|| panic!("{selector}"));
            doc.get_node(id).unwrap().text_content()
        }

        fn radio_page() -> Arc<Page> {
            let group = |title: &str, stations: &[Station]| Group {
                title: title.into(),
                tracks: Vec::new(),
                collections: stations.iter().map(Station::collection).collect(),
            };
            Arc::new(Page {
                groups: vec![
                    group(radio::LIVE_GROUP, &[
                        station("ra.978194965", "Apple Music 1", true),
                        station("ra.1498155548", "Apple Music Hits", true),
                        station("ra.1498157166", "Apple Music Country", true),
                    ]),
                    group(radio::PERSONAL_GROUP, &[station("ra.u-a7e1c0de", "Станция Ивана", false)]),
                    group(radio::RECENT_GROUP, &[station("ra.1460404020", "Imagine Dragons Station", false)]),
                ],
                collection: None,
            })
        }

        #[allow(non_snake_case)]
        fn RadioFixture() -> Element {
            provide();
            let page = use_hook(radio_page);
            rsx! {
                div { class: "app", "data-renderer": "native", style: "--cq:9px;--window-width:1192px;--window-height:740px",
                    main { class: "content", RadioPage { page: RadioData(page) } }
                }
            }
        }

        #[test]
        fn radio_page_lists_live_personal_and_recent_stations() {
            let mut player = ready(true);
            player.radio = Some(station("ra.978194965", "Apple Music 1", true));
            player.state.status = Playback::Playing;
            let doc = render(player, RadioFixture);
            assert_eq!(count(&doc, ".radio-live .featured-grid .station-card.featured"), 3);
            assert_eq!(count(&doc, ".station-card"), 5);
            assert_eq!(count(&doc, ".station-card[data-live=\"true\"]"), 3);
            assert_eq!(count(&doc, ".radio-note"), 0);
            let headings = doc.query_selector_all(".shelf h2").unwrap().iter()
                .map(|id| doc.get_node(*id).unwrap().text_content()).collect::<Vec<_>>();
            assert_eq!(headings, [radio::LIVE_GROUP, radio::PERSONAL_GROUP, radio::RECENT_GROUP]);
            assert_eq!(text(&doc, "h1"), "Радио");
            let on_air = text(&doc, ".station-card[data-on-air=\"true\"]");
            assert!(on_air.contains("Apple Music 1") && on_air.contains("В ЭФИРЕ"), "{on_air}");
            assert!(text(&doc, ".radio-live").contains("Новая музыка, которая важна."));
            assert!(text(&doc, ".station-card[data-live=\"false\"]").contains("Радио"));
            assert_eq!(count(&doc, ".station-card .card-play[aria-label=\"Поставить радио на паузу\"]"), 1);
        }

        #[test]
        fn radio_page_warns_when_the_core_has_no_aac() {
            let doc = render(ready(false), RadioFixture);
            assert!(text(&doc, ".radio-note").contains("нет декодера AAC"));
            assert_eq!(count(&doc, ".station-card"), 5);
            // Song stations play without AAC; only the live broadcasts wait for it.
            assert_eq!(count(&doc, ".station-card .card-play"), 2);
        }

        #[allow(non_snake_case)]
        fn NowPlayingFixture() -> Element {
            let ui = provide();
            let station = ui.player.peek().radio.clone().expect("station on air");
            rsx! {
                div { class: "app", "data-renderer": "native", style: "--window-width:1192px;--window-height:740px;--cq:8px;",
                    header { class: "titlebar",
                        div { class: "transport-start", super::super::super::controls::PlayerControls {} }
                        StationNowPlaying { station }
                    }
                }
            }
        }

        #[test]
        fn now_playing_shows_the_live_station_without_a_seek_bar() {
            let mut player = ready(true);
            player.settings.queue.start(Track {
                id: "1".into(),
                title: "Previous song".into(),
                duration: 200_000,
                ..Track::default()
            });
            player.settings.queue.upcoming.push(Track {
                id: "2".into(),
                ..Track::default()
            });
            player.play_station(station("ra.978194965", "Apple Music 1", true));
            player.state = State {
                status: Playback::Playing,
                position: 42_000,
                ..State::default()
            };
            let doc = render(player, NowPlayingFixture);
            assert_eq!(text(&doc, ".station-now .now-title"), "Apple Music 1");
            assert_eq!(text(&doc, ".station-now .now-badge"), "В ЭФИРЕ");
            assert_eq!(text(&doc, ".station-now .now-subtitle"), "Радио Apple Music");
            assert!(!text(&doc, ".titlebar").contains("Previous song"));
            assert_eq!(count(&doc, ".now-progress"), 0);
            assert_eq!(count(&doc, ".station-now .now-art"), 1);
            for label in ["Предыдущий трек", "Следующий трек"] {
                assert_eq!(count(&doc, &format!("button[aria-label=\"{label}\"][disabled]")), 1, "{label}");
            }
            assert_eq!(count(&doc, "button.play-button[disabled]"), 0);
            assert_eq!(count(&doc, "button.play-button[aria-label=\"Пауза\"]"), 1);
        }
    }
}
