//! Stress tests of the native interface: long random sequences of the edits, clicks, keys and
//! data the app meets in use, checking that nothing panics, the DOM tree stays consistent and
//! repeated work does not grow the document.
//!
//! Every random sequence comes from a fixed seed, so a failure repeats; the seed and the step
//! are in the message.

use super::{
    Ui, controls,
    pages::Content,
    player::{LibraryTab, Player, View},
    search::{self, SearchWindow},
    shell::Headless,
};
use crate::{
    catalog::{Group, Page},
    engine::Connection,
    model::{Settings, Track},
};
use dioxus::prelude::*;
use std::{cell::Cell, collections::HashMap, path::PathBuf, sync::Arc};

/// xorshift64*: a small deterministic generator, enough for shuffling test input.
pub(super) struct Rng(u64);

impl Rng {
    pub(super) fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }

    pub(super) fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    /// A number in `0..n`; 0 when `n` is 0.
    pub(super) fn below(&mut self, n: usize) -> usize {
        if n == 0 { 0 } else { (self.next() % n as u64) as usize }
    }

    pub(super) fn chance(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }

    pub(super) fn shuffle<T>(&mut self, items: &mut [T]) {
        for index in (1..items.len()).rev() {
            items.swap(index, self.below(index + 1));
        }
    }
}

/// One random edit of a keyed list: the moves Dioxus turns into insert-before/after of nodes
/// that are already in the same parent.
fn permute(rng: &mut Rng, items: &mut Vec<u32>, next_id: &mut u32) -> &'static str {
    let len = items.len();
    match rng.below(11) {
        0 if len >= 2 => {
            let index = rng.below(len - 1);
            items.swap(index, index + 1);
            "move after the next one"
        }
        1 if len >= 2 => {
            let index = 1 + rng.below(len - 1);
            items.swap(index - 1, index);
            "move before the previous one"
        }
        2 => {
            items.reverse();
            "reverse"
        }
        3 if len >= 1 => {
            let by = rng.below(len);
            items.rotate_left(by);
            "rotate left"
        }
        4 if len >= 1 => {
            let by = rng.below(len);
            items.rotate_right(by);
            "rotate right"
        }
        5 if len < 40 => {
            *next_id += 1;
            items.insert(rng.below(len + 1), *next_id);
            "insert"
        }
        6 if len > 0 => {
            items.remove(rng.below(len));
            "remove"
        }
        7 if len >= 1 => {
            let first = items.remove(0);
            items.push(first);
            "first to the end"
        }
        8 if len >= 1 => {
            let last = items.pop().unwrap_or_default();
            items.insert(0, last);
            "last to the front"
        }
        9 if len >= 2 => {
            let from = rng.below(len);
            let item = items.remove(from);
            items.insert(rng.below(len), item);
            "move anywhere"
        }
        _ => {
            rng.shuffle(items);
            "shuffle"
        }
    }
}

fn player() -> Player {
    let mut player = Player::from_settings(Settings::default(), PathBuf::new(), None);
    player.connection = Connection::Ready { store: Some("us".into()), aac: false, embedded_auth: false, catalog_error: None };
    player
}

/// The context `App` provides, around `player`.
fn provide_ui(player: impl FnOnce() -> Player) -> Ui {
    let player = use_hook(|| CopyValue::new(player()));
    let ui = use_context_provider(|| Ui {
        player,
        structure: Signal::new(0),
        playback: Signal::new(0),
        queue: Signal::new(0),
        rail: Signal::new(None),
        menu: Signal::new(None),
        search: Signal::new(search::Search::default()),
    });
    controls::use_overlay();
    ui
}

fn track(id: u32, title: &str) -> Track {
    Track {
        id: id.to_string(),
        store: "us".into(),
        title: title.into(),
        artist: format!("Исполнитель {}", id % 7),
        album: format!("アルバム {}", id % 5),
        genre: ["Pop", "Рок", "Jazz"][id as usize % 3].into(),
        duration: u64::from(id % 9) * 31_000,
        date_added: (!id.is_multiple_of(4)).then_some(1_600_000_000 + i64::from(id) * 86_400),
        ..Track::default()
    }
}

const STYLE: &str = "--window-width:1100px;--window-height:740px;--cq:8px;";

mod keyed {
    use super::*;

    thread_local! {
        static ITEMS: Cell<Option<Signal<Vec<u32>>>> = const { Cell::new(None) };
    }

    fn app() -> Element {
        let items = use_signal(|| (1..=12).collect::<Vec<u32>>());
        ITEMS.set(Some(items));
        rsx! {
            div { id: "list",
                span { class: "edge", "start" }
                for item in items() {
                    div { key: "{item}", class: "item",
                        span { class: "label", "{item}" }
                        if item % 3 == 0 { b { "!" } }
                        button { "×" }
                    }
                }
                span { class: "edge", "end" }
            }
        }
    }

    /// The user's crash: Dioxus moved nodes inside the same parent when a keyed list was
    /// reordered, Blitz dropped them from the parent's children while they kept the parent,
    /// and the next insert before one of them unwrapped `None` (blitz-dom mutator.rs).
    #[test]
    fn keyed_list_permutations_keep_the_order_and_the_tree() {
        const STEPS: usize = 1500;
        let mut doc = Headless::new(app, 400, 300);
        let items = ITEMS.get().unwrap();
        let mut rng = Rng::new(0x5eed_0001);
        let mut next_id = 100;
        let mut model = items.peek().clone();
        let mut nodes_by_len = HashMap::new();
        for step in 0..STEPS {
            let edit = permute(&mut rng, &mut model, &mut next_id);
            let next = model.clone();
            doc.update(|| {
                let mut items = items;
                items.set(next);
            });
            let rendered = doc.texts("#list .item .label");
            let expected = model.iter().map(u32::to_string).collect::<Vec<_>>();
            assert_eq!(rendered, expected, "step {step}: {edit}");
            assert_eq!(doc.texts("#list > .edge"), ["start", "end"], "step {step}: {edit}");
            doc.assert_tree_consistent();
            let marks = model.iter().filter(|item| *item % 3 == 0).count();
            let count = *nodes_by_len.entry((model.len(), marks)).or_insert(doc.node_count());
            assert_eq!(doc.node_count(), count, "step {step}: {edit} leaked nodes");
        }
    }
}

mod app_lists {
    use super::*;

    thread_local! {
        static UI: Cell<Option<Ui>> = const { Cell::new(None) };
    }

    fn library_player() -> Player {
        let mut player = player();
        player.view = View::Library;
        player.library_tab = LibraryTab::Songs;
        let tracks = (1..=40).map(|n| track(n, &format!("Песня {:02} 曲", (n * 17) % 41))).collect();
        player.page = Some(Ok(Arc::new(Page {
            groups: vec![Group { title: "Песни".into(), tracks, collections: Vec::new() }],
            collection: None,
        })));
        player
    }

    fn library() -> Element {
        let ui = provide_ui(library_player);
        UI.set(Some(ui));
        rsx! {
            div { class: "app", "data-renderer": "native", style: STYLE,
                header { class: "titlebar" }
                div { class: "workspace", Content {} }
            }
        }
    }

    fn click(doc: &mut Headless, selector: &str) -> bool {
        let Some(rect) = doc.rect(selector) else { return false };
        doc.click(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0);
        true
    }

    #[test]
    #[ignore = "large library and queue timings"]
    fn qa_library_scale() {
        use std::time::Instant;
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let _entered = runtime.enter();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("Музыка 🎧.json");
        for n in [0, 1, 100, 1_000, 10_000, 100_000] {
            let tracks: Vec<_> = (0..n).map(|i| {
                let mut title = format!("שיר 🎧 e\u{301} {:05}", (n-i) % 512);
                if i % 1000 == 0 { title.push_str(&"曲".repeat(512)); }
                track(i+1, &title)
            }).collect();
            let mut settings = Settings::default();
            settings.queue.enqueue(tracks.iter().cloned(), false);
            let start = Instant::now();
            settings.save(&file).unwrap();
            let save = start.elapsed();
            let start = Instant::now();
            let loaded = Settings::load_checked(&file);
            let load = start.elapsed();
            assert!(loaded.issue.is_none());
            assert_eq!(loaded.settings.queue.upcoming, settings.queue.upcoming);
            drop(loaded);
            drop(settings);
            let start = Instant::now();
            let hits = tracks.iter().filter(|t| t.title.contains("🎧")).count();
            let search = start.elapsed();
            assert_eq!(hits, n as usize);
            let mut doc = Headless::new(library, 1100, 740);
            let ui = UI.get().unwrap();
            let start = Instant::now();
            doc.update(|| ui.update(|p| {
                p.page = Some(Ok(Arc::new(Page {
                    groups: vec![Group { title: "Песни".into(), tracks, collections: vec![] }],
                    collection: None,
                })));
            }));
            let open = start.elapsed();
            let start = Instant::now();
            if n > 0 { assert!(click(&mut doc, ".song-table .column-0")); }
            let sort = start.elapsed();
            let start = Instant::now();
            doc.scroll("#juniper-content", 0., 800.);
            let scroll = start.elapsed();
            let titles = doc.texts(".song-table .track-row .track-title");
            assert_eq!(titles.len(), n.min(90) as usize);
            assert!(titles.is_sorted());
            doc.assert_tree_consistent();
            eprintln!("n={n} nodes={} save={save:?} load={load:?} scan={search:?} open={open:?} sort={sort:?} scroll={scroll:?}", doc.node_count());
            if n > 8 {
                doc.scroll("#juniper-content", 0., -800.);
                assert!(click(&mut doc, ".track-filter input"));
                let mut updates = Vec::new();
                for ch in ["0", "0", "0", "0", "1"] {
                    let start = Instant::now();
                    doc.key(Key::Character(ch.into()), Modifiers::empty());
                    updates.push(start.elapsed().as_micros());
                }
                let matches = doc.texts(".song-table .track-title");
                assert_eq!(matches.len(), (1 + (n - 1) / 512).min(90) as usize);
                assert!(matches.iter().all(|title| title.contains("00001")));
                doc.assert_tree_consistent();
                eprintln!("filter tracks={n} update_us={updates:?}");
                assert!(click(&mut doc, ".track-filter-row .icon-button"));
                assert!(click(&mut doc, ".track-filter input"));
                updates.clear();
                for ch in ["и", "с", "п", "о", "л"] {
                    let start = Instant::now();
                    doc.key(Key::Character(ch.into()), Modifiers::empty());
                    updates.push(start.elapsed().as_micros());
                }
                assert_eq!(doc.rects(".song-table .track-name").len(), n.min(90) as usize);
                assert!(doc.rect(".track-filter-row .icon-button").is_some());
                eprintln!("cyrillic tracks={n} update_us={updates:?}");
            }
        }
    }

    #[test]
    fn list_search_click_keeps_unfiltered_sorted_context() {
        let mut doc = Headless::new(library, 1100, 740);
        let ui = UI.get().unwrap();
        doc.update(|| ui.update(|p| {
            p.settings.shuffle = false;
            let tracks = ["Z", "C", "A", "B", "D", "B", "F", "E", "G", "H"]
                .iter().enumerate().map(|(i, title)| track(i as u32 + 1, title)).collect();
            p.page = Some(Ok(Arc::new(Page {
                groups: vec![Group { tracks, ..Default::default() }],
                collection: None,
            })));
        }));
        assert!(click(&mut doc, ".song-table .column-0"));
        assert!(click(&mut doc, ".track-filter input"));
        doc.key(Key::Character("b".into()), Modifiers::empty());
        assert_eq!(doc.texts(".song-table .track-title"), ["B", "B"]);
        let row = doc.rects(".song-table .track-name")[1];
        doc.click(row.x + row.width / 2., row.y + row.height / 2.);
        doc.update(|| {
            let p = ui.player.peek();
            let queue = &p.settings.queue;
            assert_eq!(queue.current.as_ref().unwrap().id, "6");
            assert_eq!(queue.upcoming.iter().map(|track| track.title.as_str()).collect::<Vec<_>>(),
                ["C", "D", "E", "F", "G", "H", "Z"]);
        });
        assert!(click(&mut doc, ".track-filter-row .icon-button"));
        assert_eq!(doc.rects(".song-table .track-name").len(), 10);
        doc.assert_tree_consistent();
    }

    #[test]
    fn sorted_library_plays_from_the_clicked_occurrence_in_display_order() {
        let mut doc = Headless::new(library, 1100, 740);
        let ui = UI.get().unwrap();
        doc.update(|| ui.update(|p| {
            p.settings.shuffle = false;
            let tracks = vec![track(4, "Z"), track(2, "B"), track(1, "A"), track(3, "B"), track(2, "B")];
            p.page = Some(Ok(Arc::new(Page {
                groups: vec![Group { tracks, ..Default::default() }],
                collection: None,
            })));
        }));
        assert!(click(&mut doc, ".song-table .column-0"));
        assert_eq!(doc.texts(".song-table .track-title"), ["A", "B", "B", "B", "Z"]);
        let row = doc.rects(".song-table .track-name")[1];
        doc.click(row.x + row.width / 2., row.y + row.height / 2.);
        doc.update(|| {
            let p = ui.player.peek();
            let queue = &p.settings.queue;
            assert_eq!(queue.current.as_ref().unwrap().id, "2");
            assert_eq!(queue.upcoming.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["3", "2", "4"]);
        });
        doc.assert_tree_consistent();
    }

    /// Sorting the song table by its columns moves the keyed rows in place.
    #[test]
    fn re_sorting_the_song_table_keeps_rows_in_order() {
        let mut doc = Headless::new(library, 1100, 740);
        let ui = UI.get().unwrap();
        let titles = |doc: &Headless| doc.texts(".song-table .track-row .track-title");
        let initial = titles(&doc);
        assert_eq!(initial.len(), 40, "the song table renders");
        let mut rng = Rng::new(0x5eed_0002);
        let mut settled = None;
        for step in 0..120 {
            let column = rng.below(7);
            let selector = format!(".song-table .track-columns .column-{column}");
            if !click(&mut doc, &selector) {
                continue;
            }
            doc.assert_tree_consistent();
            let shown = titles(&doc);
            let mut sorted = shown.clone();
            sorted.sort();
            let mut expected = initial.clone();
            expected.sort();
            assert_eq!(sorted, expected, "step {step}: column {column} lost or duplicated rows");
            if column == 0 {
                let mut ordered = shown.clone();
                ordered.sort();
                let reversed = ordered.iter().rev().cloned().collect::<Vec<_>>();
                let header = doc.text(&selector).unwrap_or_default();
                let expected = if header.ends_with('↓') { reversed } else { ordered };
                assert!(header.ends_with('↑') || header.ends_with('↓'), "step {step}: column 0 is not marked sorted: {header:?}");
                assert_eq!(shown, expected, "step {step}: {header:?}");
            }
            // Every column was sorted both ways by step 30; from then on the count holds.
            if step >= 30 {
                let nodes = doc.node_count();
                assert_eq!(*settled.get_or_insert(nodes), nodes, "step {step}: sorting grew the document");
            }
        }
        // Replacing the page under a sorted table.
        for step in 0..40 {
            doc.update(|| {
                ui.update(|player| {
                    let mut tracks = (1..=40).map(|n| track(n, &format!("Песня {:02} 曲", (n * 17) % 41))).collect::<Vec<_>>();
                    rng.shuffle(&mut tracks);
                    tracks.truncate(20 + rng.below(21));
                    player.page = Some(Ok(Arc::new(Page {
                        groups: vec![Group { title: "Песни".into(), tracks, collections: Vec::new() }],
                        collection: None,
                    })));
                })
            });
            doc.assert_tree_consistent();
            assert!(!titles(&doc).is_empty(), "step {step}");
        }
    }

    fn queue_player() -> Player {
        let mut player = player();
        player.view = View::Queue;
        player.settings.queue.upcoming = (1..=25).map(|n| track(n, &format!("Трек {n}"))).collect();
        player
    }

    fn queue() -> Element {
        let ui = provide_ui(queue_player);
        UI.set(Some(ui));
        rsx! {
            div { class: "app", "data-renderer": "native", style: STYLE,
                header { class: "titlebar" }
                div { class: "workspace", Content {} }
            }
        }
    }

    #[test]
    fn large_queue_expands_each_block_and_maps_clicks_to_the_original_entry() {
        let mut doc = Headless::new(queue, 1100, 740);
        let ui = UI.get().unwrap();
        doc.update(|| ui.update(|p| {
            p.settings.queue.upcoming = (1..=1000).map(|id| track(id, &format!("Song {id}"))).collect();
            p.settings.queue.enqueue_own(vec![track(3, "manual")], false);
        }));
        assert_eq!(doc.rects(".track-row").len(), 91);
        let row = doc.rects(".track-name")[3];
        doc.click(row.x + 10., row.y + row.height / 2.);
        assert_eq!(ui.player.peek().settings.queue.current.as_ref().unwrap().title, "Song 3");
        assert_eq!(ui.player.peek().settings.queue.upcoming[0].title, "manual");
        assert_eq!(doc.rects(".more-tracks").len(), 1);
        let button = doc.rect(".more-tracks").unwrap();
        doc.scroll("#juniper-content", 0., button.y - 450.);
        assert!(click(&mut doc, ".more-tracks"));
        assert_eq!(doc.rects(".track-row").len(), 181);
        doc.assert_tree_consistent();
    }

    #[test]
    fn queue_edits_render_the_queue_in_order() {
        let mut doc = Headless::new(queue, 1100, 740);
        let ui = UI.get().unwrap();
        let mut rng = Rng::new(0x5eed_0003);
        let mut ids = (1..=25).collect::<Vec<u32>>();
        let mut next_id = 100;
        for step in 0..300 {
            let edit = permute(&mut rng, &mut ids, &mut next_id);
            let upcoming = ids.iter().map(|n| track(*n, &format!("Трек {n}"))).collect::<Vec<_>>();
            doc.update(|| ui.transport(|player| player.settings.queue.upcoming = upcoming));
            // The queue page listens to the queue revision; bump it as the engine does.
            doc.update(|| {
                let mut queue = ui.queue;
                *queue.write() += 1;
            });
            doc.assert_tree_consistent();
            let expected = ids.iter().map(|n| format!("Трек {n}")).collect::<Vec<_>>();
            assert_eq!(doc.texts(".track-row .track-title"), expected, "step {step}: {edit}");
        }
    }

    fn search_app() -> Element {
        let ui = provide_ui(player);
        UI.set(Some(ui));
        rsx! {
            div { class: "app", "data-renderer": "native", style: STYLE, SearchWindow {} }
        }
    }

    fn results(rng: &mut Rng) -> Arc<Page> {
        let mut songs = (1..=12).map(|n| track(n, &format!("Song {n} песня"))).collect::<Vec<_>>();
        rng.shuffle(&mut songs);
        songs.truncate(rng.below(13));
        Arc::new(Page {
            groups: vec![Group { title: "Песни".into(), tracks: songs, collections: Vec::new() }],
            collection: None,
        })
    }

    #[test]
    fn changing_search_results_keep_the_tree_consistent() {
        let mut doc = Headless::new(search_app, 1100, 740);
        let ui = UI.get().unwrap();
        doc.update(|| search::open(ui, "song"));
        let mut rng = Rng::new(0x5eed_0004);
        for step in 0..200 {
            doc.key(Key::Character(["a", "я", "曲", "😀"][rng.below(4)].into()), Modifiers::empty());
            let page = results(&mut rng);
            doc.update(|| {
                let mut search = ui.search;
                let request = search.peek().current_request();
                search.write().receive(request, Ok(page));
            });
            for _ in 0..rng.below(4) {
                doc.key([Key::ArrowDown, Key::ArrowUp, Key::End, Key::Home][rng.below(4)].clone(), Modifiers::empty());
            }
            doc.assert_tree_consistent();
            assert!(doc.rect(".search-window").is_some(), "step {step}: the window closed");
        }
    }
}

thread_local! {
    static FIXTURE: std::cell::RefCell<Option<Player>> = const { std::cell::RefCell::new(None) };
}

/// The player `App` starts with in a test, instead of the saved settings and a core.
pub(super) fn fixture_player() -> Option<Player> {
    FIXTURE.take()
}

/// The whole app, headless, with fixture data and no core, network or window.
mod whole_app {
    use super::*;
    use crate::{
        catalog::{ArtistSection, Collection},
        engine::Event,
        lyrics::{Line, Lyrics, LyricsContent, Provider, VocalGroup, Word},
        model::{LyricsStyle, Palette, Playback, State, Theme},
    };
    use dioxus::dioxus_core::{ScopeId, consume_context_from_scope};

    pub(super) fn collection(id: &str, kind: &str, name: &str) -> Collection {
        serde_json::from_value(serde_json::json!({
            "id": id, "kind": kind, "name": name, "artist": "Земфира", "store": "us", "art": null,
            "genre": "Рок", "year": "1999", "explicit": false, "artist_id": "a1", "release_date": "1999-03-25",
            "copyright": "", "wide_art": false, "biography": "Биография · 伝記", "origin": "Уфа",
            "born_or_formed": null, "motion_square": null, "motion_tall": null, "url": null,
        }))
        .unwrap()
    }

    fn page(collection: Option<Collection>) -> Arc<Page> {
        let tracks = |from: u32| (from..from + 14).map(|n| track(n, &format!("Песня {n} — 曲 {n} 🎵"))).collect::<Vec<_>>();
        let albums = (1..=6).map(|n| collection_item(n, "albums")).collect();
        let playlists = (1..=4).map(|n| collection_item(n, "playlists")).collect();
        let artists = (1..=4).map(|n| collection_item(n, "artists")).collect();
        Arc::new(Page {
            groups: vec![
                Group { title: "Альбомы".into(), tracks: Vec::new(), collections: albums },
                Group { title: "Плейлисты".into(), tracks: Vec::new(), collections: playlists },
                Group { title: ArtistSection::TopSongs.title().into(), tracks: tracks(1), collections: Vec::new() },
                Group { title: "Песни".into(), tracks: tracks(20), collections: Vec::new() },
                Group { title: "Артисты".into(), tracks: Vec::new(), collections: artists },
            ],
            collection,
        })
    }

    /// The album's Shuffle and Play keep their gap, the sky on or off. (Taffy dropped the row's
    /// gaps when the links were pushed right with an auto margin.)
    #[test]
    fn album_shuffle_and_play_keep_apart() {
        let runtime = runtime();
        let _runtime = runtime.enter();
        let (mut doc, ui) = open(1100, 760);
        go(&mut doc, ui, Route::Collection("albums"));
        for stars in [false, true] {
            doc.update(|| ui.settings(|s| s.extensions.cosmic_sky = stars));
            let shuffle = doc.rect(".album-actions .album-shuffle").expect("shuffle");
            let play = doc.rect(".album-actions .collection-play").expect("play");
            let gap = play.x - (shuffle.x + shuffle.width);
            assert!(gap >= 8.0 - 0.5, "stars {stars}: {gap} between {shuffle:?} and {play:?}");
        }
    }

    /// Back a few seconds into a song starts it again; pressed again at its start, it goes
    /// to the song before.
    #[test]
    fn back_restarts_the_song_then_goes_to_the_one_before() {
        let mut player = app_player();
        let current = player.settings.queue.current.clone().unwrap();
        let first = track(100, "Раньше");
        player.settings.queue.start(first.clone());
        player.settings.queue.start(current.clone());
        player.state.status = Playback::Playing;
        player.state.track_id = current.id.clone();
        player.state.duration = 200_000;
        player.state.position = 42_000;
        player.previous();
        assert_eq!(player.settings.queue.current.as_ref().map(|t| t.id.clone()), Some(current.id.clone()), "the same song");
        assert!(player.state.position < 1_000, "from its start: {}", player.state.position);
        player.state.position = 1_000;
        player.previous();
        assert_eq!(player.settings.queue.current.as_ref().map(|t| t.id.clone()), Some(first.id), "the song before");
    }

    fn collection_item(n: u32, kind: &str) -> Collection {
        collection(&format!("{kind}{n}"), kind, &format!("{kind} № {n} · アルバム"))
    }

    fn settings_file() -> PathBuf {
        let folder = std::env::temp_dir().join(format!("juniper-stress-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&folder);
        folder.join("settings.json")
    }

    fn app_player() -> Player {
        app_player_with(Settings::default())
    }

    fn app_player_with(mut settings: Settings) -> Player {
        // Nothing here may open a browser, a video window or a Discord pipe.
        settings.discord_enabled = false;
        settings.queue.current = Some(track(1, "Текущая песня"));
        settings.queue.upcoming = (2..=16).map(|n| track(n, &format!("Далее {n}"))).collect();
        let mut player = Player::from_settings(settings, settings_file(), None);
        player.connection = Connection::Ready { store: Some("us".into()), aac: false, embedded_auth: false, catalog_error: None };
        player.page = Some(Ok(page(None)));
        player
    }

    /// The runtime `launch` enters; its timers never fire, so the app's loop stays put.
    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap()
    }

    fn open(width: u32, height: u32) -> (Headless, Ui) {
        open_with(app_player(), width, height)
    }

    fn open_with(player: Player, width: u32, height: u32) -> (Headless, Ui) {
        FIXTURE.set(Some(player));
        let mut doc = Headless::new(super::super::App, width, height);
        let ui = doc.update(|| consume_context_from_scope::<Ui>(ScopeId::APP)).expect("App provides Ui");
        (doc, ui)
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "interactive GPU window with a synthetic queue and no engine"]
    fn desktop_window_fixture() {
        let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        let _entered = runtime.enter();
        let mut player = app_player();
        player.settings.apple_play_activity = false;
        player.settings.window = [1040., 750.];
        let settings = player.settings.clone();
        FIXTURE.set(Some(player));
        crate::desktop::shell::launch_fixture(crate::desktop::App, &settings);
    }

    #[test]
    #[ignore = "two languages, narrow window, keyboard and accessibility with reduced motion"]
    fn upgrade_accessibility_matrix(){
        let runtime=runtime();
        let _entered=runtime.enter();
        for lang in [crate::i18n::LanguageChoice::Russian,crate::i18n::LanguageChoice::English]{
            let mut p=app_player();
            p.settings.language=lang;
            p.settings.animations=false;
            p.settings.motion_artwork=false;
            p.settings.queue.current=Some(track(1,"A"));
            p.settings.queue.enqueue([track(2,"B"),track(2,"B"),track(3,"C")],true);
            crate::i18n::apply(lang);
            let (mut doc,ui)=open_with(p,650,540);
            for percent in [75,100,125,150]{
                doc.update(||ui.settings(|s|s.ui_scale=percent as f32/100.));
                doc.resize(650,540);
                for view in [View::Queue,View::Downloads,View::Stats,View::Settings]{
                    go(&mut doc,ui,Route::View(view));
                    doc.advance(0.5);
                    doc.assert_tree_consistent();
                    assert!(doc.rect("main.content").is_some());
                    assert!(doc.accessible_buttons()>0);
                    doc.key(Key::Tab,Modifiers::empty());
                    assert!(doc.focus_node().is_some());
                    doc.key(Key::Tab,Modifiers::SHIFT);
                    std::hint::black_box(doc.paint());
                }
            }
        }
    }

    #[test]
    #[ignore = "writes full-size desktop layout samples in the selected language"]
    fn scaled_desktop_snapshots() {
        let runtime = runtime();
        let _entered = runtime.enter();
        let lang = std::env::var("QA_LANG").unwrap_or_else(|_| "ru".into());
        let mut p = app_player();
        p.settings.language = if lang == "en" {
            crate::i18n::LanguageChoice::English
        } else {
            crate::i18n::LanguageChoice::Russian
        };
        crate::i18n::apply(p.settings.language);
        let (mut doc, ui) = open_with(p, 1040, 750);
        for (width, height) in [(650, 500), (650, 540), (900, 700), (1040, 750),
                                (1366, 768), (1920, 1080), (2560, 1080)] {
            for percent in [75, 100, 125, 150] {
                doc.update(|| ui.settings(|s| s.ui_scale = percent as f32 / 100.));
                doc.resize(width, height);
                for (name, view) in [("home", View::ForYou), ("settings", View::Settings)] {
                    go(&mut doc, ui, Route::View(view));
                    doc.advance(1.);
                    doc.assert_tree_consistent();
                    assert!(doc.rect("main.content").is_some());
                    doc.screenshot(&format!("{lang}-{name}-{width}x{height}-{percent}"));
                }
            }
        }
    }

    #[test]
    fn signed_out_login_follows_core_stages_and_recovers_without_reusing_credentials() {
        use crate::core::{AuthStage, CoreError};
        use crate::desktop::{preferences, system_media};
        let runtime = runtime();
        let _runtime = runtime.enter();
        let mut p = app_player();
        let signed_out = Connection::SignedOut { embedded_auth: true };
        p.receive(Event::Connection(signed_out.clone()));
        let (mut doc, ui) = open_with(p, 700, 500);
        let signin = doc.rect(".welcome button").unwrap();
        assert!(signin.y + signin.height <= 500.0);
        doc.update(|| ui.transport(|p| system_media::apply(p, system_media::MediaCommand::Reopened)));
        assert!(doc.text(".toast").unwrap().contains("Juniper Music"));
        doc.update(|| ui.update(preferences::begin_login));
        doc.update(|| ui.update(|p| p.receive(Event::AuthStage(AuthStage::Credentials))));
        assert_eq!(doc.focused().as_deref(), Some("apple-account"));
        doc.update(|| ui.update(|p| p.receive(Event::AuthStage(AuthStage::Code))));
        assert_eq!(doc.focused().as_deref(), Some("apple-code"));
        doc.update(|| ui.update(|p| p.receive(Event::Connection(Connection::Fault(CoreError::Pipe)))));
        assert!(doc.rect("#apple-code").is_none());
        doc.update(|| ui.update(|p| p.receive(Event::Connection(signed_out))));
        doc.update(|| ui.update(|p| p.receive(Event::AuthStage(AuthStage::Credentials))));
        assert_eq!(doc.focused().as_deref(), Some("apple-account"));
        doc.key(Key::Escape, Modifiers::empty());
        assert!(!ui.player.peek().login.visible);
    }

    /// Answers the page the player asked the (absent) core for.
    fn feed(doc: &mut Headless, ui: Ui) {
        doc.update(|| {
            ui.update(|player| {
                if player.page.is_none() {
                    let request = player.request;
                    let item = (player.view == View::Collection).then(|| player.collection.clone()).flatten();
                    player.receive(Event::Page(request, Ok(page(item))));
                }
            })
        });
    }

    #[derive(Clone, Copy)]
    enum Route {
        View(View),
        Tab(LibraryTab),
        Collection(&'static str),
    }

    impl std::fmt::Debug for Route {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            match self {
                Self::View(view) => write!(f, "view {}", view.title()),
                Self::Tab(tab) => write!(f, "library {}", tab.label()),
                Self::Collection(kind) => write!(f, "collection of {kind}"),
            }
        }
    }

    const ROUTES: [Route; 16] = [
        Route::View(View::ForYou),
        Route::View(View::Browse),
        Route::Tab(LibraryTab::Songs),
        Route::Tab(LibraryTab::Artists),
        Route::Tab(LibraryTab::Albums),
        Route::Tab(LibraryTab::Playlists),
        Route::View(View::Favorites),
        Route::View(View::Queue),
        Route::View(View::Recent),
        Route::View(View::Settings),
        Route::View(View::Connections),
        Route::Collection("albums"),
        Route::Collection("playlists"),
        Route::Collection("artists"),
        Route::View(View::ArtistSection(ArtistSection::TopSongs)),
        Route::View(View::ArtistSection(ArtistSection::Albums)),
    ];

    fn go(doc: &mut Headless, ui: Ui, route: Route) {
        doc.update(|| {
            ui.update(|player| match route {
                Route::View(View::ArtistSection(section)) => {
                    player.open_section(collection("artists1", "artists", "Земфира"), section);
                }
                Route::View(view) => player.navigate(view),
                Route::Tab(tab) => {
                    player.navigate(View::Library);
                    player.select_library_tab(tab);
                }
                Route::Collection(kind) => player.open_collection(collection_item(1, kind)),
            })
        });
        feed(doc, ui);
    }

    #[test]
    fn wheel_scrolls_album_and_navigation_independently() {
        let runtime = runtime();
        let _runtime = runtime.enter();
        let (mut doc, ui) = open(1140, 480);
        go(&mut doc, ui, Route::Collection("albums"));
        for scale in [1.0, 1.5, 0.75] {
            doc.update(|| ui.settings(|s| {
                s.ui_scale = scale;
                s.extensions.cosmic_sky = true;
            }));
            doc.resize(1140, 400);
            doc.scroll("#juniper-content", 0., -5000.);
            doc.scroll("#sidebar-list", 0., -5000.);
            doc.hover(42., 151.);
            assert!(doc.wheel_down("#sidebar-list", 42., 151.) > 0., "sidebar at {scale}");
            // A route change or popup closing can leave the old hover under the cursor.
            assert!(doc.wheel_down("#juniper-content", 580., 165.) > 0., "album at {scale}");
            doc.hover(580., 165.);
            assert!(doc.wheel_down("#juniper-content", 580., 165.) > 0., "hover at {scale}");
        }
    }

    #[test]
    fn browse_region_needs_an_explicit_choice() {
        let runtime = runtime();
        let _runtime = runtime.enter();
        let mut player = app_player();
        player.settings.region = "ru".into();
        player.stores = ["ph", "ru", "us"].into_iter().map(|id| crate::catalog::Storefront {
            id: id.into(), name: id.to_uppercase(),
        }).collect();
        let (mut doc, ui) = open_with(player, 1280, 900);
        go(&mut doc, ui, Route::View(View::Settings));
        let click = |doc: &mut Headless, selector: &str| {
            let rect = doc.rect(selector).unwrap_or_else(|| panic!("{selector} missing"));
            doc.click(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0);
        };
        click(&mut doc, ".settings-tab[data-section=\"account\"]");
        let select = ".settings-detail .native-select";
        click(&mut doc, select);
        doc.key(Key::ArrowUp, Modifiers::empty());
        assert_eq!(ui.player.peek().settings.region, "ru");
        doc.key(Key::Escape, Modifiers::empty());
        doc.key(Key::ArrowUp, Modifiers::empty());
        assert_eq!(ui.player.peek().settings.region, "ru");
        click(&mut doc, select);
        click(&mut doc, ".dropdown-item:nth-child(2)");
        assert_eq!(ui.player.peek().settings.region, "ph");
    }

    /// Pictures leave memory with their page: going round pages full of covers three times,
    /// painting each, holds no more decoded pictures, and the painter keeps no more picture ids,
    /// than the page in front shows; one cover shown in many places is decoded once. (A 4.5 GB
    /// process scrolled at two frames a second when every picture got a new id, and so a new
    /// GPU upload, on every frame.)
    #[test]
    fn pictures_leave_memory_with_their_page() {
        const ART: &str = "https://is1-ssl.mzstatic.com/image/thumb/Music/v4/a/b/c/{w}x{h}bb.jpg";
        let covers = |kind: &str, count: u32| (1..=count).map(|n| {
            let mut item = collection_item(n, kind);
            // A few distinct covers, each shown many times, like an artist's discography.
            item.art = Some(ART.replace("a/b/c", &format!("a/b/{}", n % 5)));
            item
        }).collect::<Vec<_>>();
        let songs = (1..=120).map(|n| {
            let mut song = track(n, &format!("Песня {n}"));
            song.art = Some(ART.replace("a/b/c", &format!("a/b/{}", n % 5)));
            song
        }).collect::<Vec<_>>();
        let big = Arc::new(Page {
            groups: vec![
                Group { title: "Альбомы".into(), tracks: Vec::new(), collections: covers("albums", 60) },
                Group { title: "Плейлисты".into(), tracks: Vec::new(), collections: covers("playlists", 40) },
                Group { title: "Песни".into(), tracks: songs, collections: Vec::new() },
                Group { title: "Артисты".into(), tracks: Vec::new(), collections: covers("artists", 40) },
            ],
            ..(*page(None)).clone()
        });
        let routes = [
            Route::View(View::ForYou),
            Route::View(View::Browse),
            Route::Collection("albums"),
            Route::View(View::ArtistSection(ArtistSection::Albums)),
            Route::View(View::ArtistSection(ArtistSection::TopSongs)),
        ];
        let runtime = runtime();
        let _runtime = runtime.enter();
        let (mut doc, ui) = open(1428, 874);
        let mut first = Vec::new();
        for round in 0..3 {
            for (index, route) in routes.into_iter().enumerate() {
                go(&mut doc, ui, route);
                doc.update(|| ui.update(|player| {
                    let request = player.request;
                    player.receive(Event::Page(request, Ok(big.clone())));
                }));
                doc.settle();
                doc.pixels();
                let (elements, pictures, bytes) = doc.picture_memory();
                let kept = blitz_paint::kept_image_blobs();
                if round == 0 {
                    eprintln!("{route:?}: {elements} images, {pictures} pictures, {} KB, {kept} ids", bytes / 1024);
                    first.push((pictures, bytes));
                } else {
                    let (was_pictures, was_bytes) = first[index];
                    assert!(pictures <= was_pictures && bytes <= was_bytes,
                        "round {round}, {route:?}: {pictures} pictures / {bytes} B, first {was_pictures} / {was_bytes}");
                }
                assert!(kept <= pictures.max(1) * 2, "{route:?}: the painter keeps {kept} ids for {pictures} pictures");
            }
        }
        let shown: usize = first.iter().map(|(pictures, _)| pictures).sum();
        assert!(shown > 0, "the pages showed no covers, so nothing was measured");
    }

    /// Screenshots of every page and of the home page in every palette, painted on the CPU:
    /// `JUNIPER_SNAPSHOTS=<folder> cargo test --locked --no-default-features --features blitz-ui
    /// snapshots -- --ignored`. `JUNIPER_SNAPSHOT_SIZE=1100x740` changes the window size.
    #[test]
    #[ignore = "writes PNG screenshots for visual review"]
    fn snapshots() {
        let runtime = runtime();
        let _runtime = runtime.enter();
        let [width, height] = std::env::var("JUNIPER_SNAPSHOT_SIZE").ok()
            .and_then(|size| size.split_once('x').map(|(w, h)| [w.parse().ok(), h.parse().ok()]))
            .and_then(|[w, h]| Some([w?, h?]))
            .unwrap_or([1280, 800]);
        let (mut doc, ui) = open(width, height);
        for route in ROUTES {
            go(&mut doc, ui, route);
            let name = format!("{route:?}").replace(' ', "-");
            doc.screenshot(&format!("page-{name}"));
        }
        for (palette, _, key) in Palette::CHOICES {
            doc.update(|| ui.settings(|s| s.palette = palette));
            go(&mut doc, ui, Route::View(View::ForYou));
            doc.screenshot(&format!("palette-{key}"));
        }
    }

    #[test]
    #[ignore = "writes PNG screenshots for visual review"]
    fn settings_layout_snapshots() {
        let runtime = runtime();
        let _runtime = runtime.enter();
        let mut p = app_player();
        // This player has no engine or Discord transport.
        p.settings.discord_enabled = true;
        p.settings.collapsed = true;
        p.settings.queue.current = Some(Track {
            title: "Автопилот".into(), artist: "Dora & Платина".into(),
            album: "Miss".into(), ..track(1, "")
        });
        let (mut doc, ui) = open_with(p, 1360, 900);
        go(&mut doc, ui, Route::View(View::Settings));
        for (prefix, width, theme, stars) in [
            ("dark", 1360, Theme::Dark, false),
            ("light", 1100, Theme::Light, false),
            ("sky", 950, Theme::Dark, true),
            ("minimum", 650, Theme::Dark, false),
            ("narrow", 540, Theme::Dark, false),
        ] {
            doc.resize(width, 900);
            doc.update(|| ui.settings(|s| {
                s.appearance = theme;
                s.extensions.cosmic_sky = stars;
                s.extensions.cosmic_motion = false;
            }));
            for key in ["general", "discord", "extensions"] {
                if let Some(rect) = doc.rect(".settings-picker").filter(|r| r.width > 0.) {
                    doc.click(rect.x + rect.width * 0.5, rect.y + rect.height * 0.5);
                }
                let selector = format!(".settings-tab[data-section='{key}']");
                let rect = doc.rect(&selector).unwrap();
                doc.click(rect.x + rect.width * 0.5, rect.y + rect.height * 0.5);
                doc.settle();
                assert!(doc.rect(&format!(".settings-detail[data-section='{key}']")).is_some());
                doc.screenshot(&format!("settings-{prefix}-{key}"));
                for selector in [".settings-detail", ".settings-nav", ".window-close", ".market-footer .button"] {
                    for rect in doc.rects(selector) {
                        assert!(rect.x >= 0.0 && rect.x + rect.width <= f64::from(width) + 1.0,
                            "{prefix} {key} {selector} {rect:?} outside {width}");
                    }
                }
            }
        }
    }

    #[test]
    #[ignore = "writes PNG screenshots for visual review"]
    fn settings_review_snapshots() {
        let runtime = runtime();
        let _runtime = runtime.enter();
        for (width, height, key) in [
            (650, 500, "extensions"), (740, 600, "playback"), (740, 600, "appearance"),
            (1100, 740, "extensions"), (1280, 800, "extensions"),
        ] {
            let mut p = app_player();
            p.settings.collapsed = true;
            p.settings.extensions.cosmic_sky = width == 1280;
            p.settings.extensions.cosmic_motion = false;
            p.settings.glass = false;
            let (mut doc, ui) = open_with(p, width, height);
            go(&mut doc, ui, Route::View(View::Settings));
            let select = |doc: &mut Headless, selector: &str| {
                let r = doc.rect(selector).unwrap();
                doc.click(r.x + r.width / 2., r.y + r.height / 2.);
                doc.advance(1.);
            };
            if doc.rect(".settings-picker").is_some_and(|r| r.width > 0.) {
                select(&mut doc, ".settings-picker");
            }
            select(&mut doc, &format!(".settings-tab[data-section='{key}']"));
            assert!(doc.rect(&format!(".settings-detail[data-section='{key}']")).is_some());
            if width == 1100 {
                doc.scroll(".settings-detail", 0., 700.);
            } else if width == 1280 {
                select(&mut doc, ".market-card[data-key='release-date'] .market-open");
                assert!(doc.rect(".market-detail").is_some());
            }
            doc.screenshot(&format!("review-{width}-{key}"));
        }
    }

    /// Screenshots for reviewing type and form controls: every settings section, an open
    /// dropdown, the search window, the song table and a collection. Run like `snapshots`,
    /// with `controls_snapshots`.
    #[test]
    #[ignore = "writes PNG screenshots for visual review"]
    fn controls_snapshots() {
        let runtime = runtime();
        let _runtime = runtime.enter();
        let (mut doc, ui) = open(1280, 800);
        let click = |doc: &mut Headless, selector: &str| {
            let rect = doc.rect(selector).unwrap_or_else(|| panic!("{selector} is missing"));
            doc.click(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0);
        };
        go(&mut doc, ui, Route::View(View::Settings));
        for key in ["general", "playback", "appearance", "lyrics", "extensions", "discord", "account"] {
            click(&mut doc, &format!(".settings-tab[data-section=\"{key}\"]"));
            doc.screenshot(&format!("settings-{key}"));
        }
        click(&mut doc, ".settings-tab[data-section=\"discord\"]");
        click(&mut doc, ".disclosure-toggle");
        click(&mut doc, ".id-field input");
        doc.screenshot("settings-discord-field");
        click(&mut doc, ".settings-tab[data-section=\"general\"]");
        click(&mut doc, ".settings-detail .native-select");
        doc.screenshot("settings-dropdown");
        doc.key(Key::Escape, Modifiers::empty());
        doc.update(|| ui.settings(|s| s.appearance = Theme::Light));
        click(&mut doc, ".settings-tab[data-section=\"appearance\"]");
        click(&mut doc, ".settings-detail .native-select");
        doc.screenshot("settings-light-dropdown");
        doc.key(Key::Escape, Modifiers::empty());
        doc.update(|| ui.settings(|s| s.appearance = Theme::Dark));
        // Only the songs, so the table is on screen.
        let songs_only = |doc: &mut Headless| doc.update(|| ui.update(|player| {
            let collection = player.page.as_ref().and_then(|page| page.as_ref().ok()).and_then(|page| page.collection.clone());
            let tracks = (1..=16).map(|n| track(n, &format!("Песня {n} — 曲 {n}"))).collect();
            player.page = Some(Ok(Arc::new(Page {
                groups: vec![Group { title: "Песни".into(), tracks, collections: Vec::new() }],
                collection,
            })));
        }));
        go(&mut doc, ui, Route::Tab(LibraryTab::Songs));
        songs_only(&mut doc);
        doc.screenshot("library-songs");
        go(&mut doc, ui, Route::Collection("albums"));
        songs_only(&mut doc);
        doc.screenshot("collection-album");
        go(&mut doc, ui, Route::Collection("playlists"));
        songs_only(&mut doc);
        doc.screenshot("collection-playlist");
        doc.update(|| search::open(ui, "song"));
        doc.update(|| {
            let mut search = ui.search;
            let request = search.peek().current_request();
            search.write().receive(request, Ok(search::tests::page()));
        });
        doc.screenshot("search");
    }

    /// Switching the appearance or the palette with a page open recolours every element as a
    /// fresh render in the new theme does (text coloured through `var()` on its own rule
    /// included, as the artist page's headings and the release-date badge are).
    #[test]
    fn a_live_theme_switch_matches_a_fresh_render() {
        let runtime = runtime();
        let _runtime = runtime.enter();
        let selectors = [".artist-highlights h2", ".release-date-badge", "h1", ".card-copy > span", ".nav-item", ".track-title"];
        let colors = |doc: &Headless| selectors.map(|selector| doc.color(selector));
        // Other tests populate the shared release-date cache for song 1 while
        // this pair of windows is being painted. Give the pair a private song.
        let themed = |settings| {
            let mut player = app_player_with(settings);
            player.settings.queue.current.as_mut().unwrap().id = "875300001".into();
            open_with(player, 1280, 800)
        };
        let cases = [
            ((Theme::Dark, Palette::Default), (Theme::Light, Palette::Default)),
            ((Theme::Dark, Palette::NordDark), (Theme::Light, Palette::NordDark)),
            ((Theme::Dark, Palette::Default), (Theme::Dark, Palette::SleekCherry)),
        ];
        for route in [Route::Collection("artists"), Route::View(View::ForYou)] {
            for ((theme, palette), (to_theme, to_palette)) in cases {
                let (mut doc, ui) = themed(Settings::default());
                doc.update(|| ui.settings(|s| { s.appearance = theme; s.palette = palette; }));
                go(&mut doc, ui, route);
                doc.update(|| ui.settings(|s| { s.appearance = to_theme; s.palette = to_palette; }));
                let live = colors(&doc);
                let mut settings = Settings::default();
                settings.appearance = to_theme;
                settings.palette = to_palette;
                let (mut fresh, fresh_ui) = themed(settings);
                go(&mut fresh, fresh_ui, route);
                assert_eq!(live, colors(&fresh), "{route:?}: {theme:?} {palette:?} -> {to_theme:?} {to_palette:?}");
                // What is painted, too: text takes its colour from the node its glyphs name.
                let [live_pixels, fresh_pixels] = [doc.pixels(), fresh.pixels()];
                for selector in selectors {
                    let (Some(rect), Some(fresh_rect)) = (doc.rect(selector), fresh.rect(selector)) else { continue };
                    assert_eq!((rect.x, rect.y, rect.width, rect.height), (fresh_rect.x, fresh_rect.y, fresh_rect.width, fresh_rect.height), "{selector}");
                    let differing = (rect.y as u32..(rect.y + rect.height).min(799.0) as u32)
                        .flat_map(|y| (rect.x as u32..(rect.x + rect.width).min(1279.0) as u32).map(move |x| (x, y)))
                        .filter(|&(x, y)| live_pixels.get_pixel(x, y) != fresh_pixels.get_pixel(x, y))
                        .count();
                    assert_eq!(differing, 0, "{route:?} {selector}: {theme:?} {palette:?} -> {to_theme:?} {to_palette:?} paints differently");
                }
            }
        }
    }

    /// Every palette in the dark and light appearance on the pages that show most of its
    /// tokens: `JUNIPER_SNAPSHOTS=<folder> cargo test --locked --no-default-features --features
    /// blitz-ui theme_snapshots -- --ignored`. `JUNIPER_SNAPSHOT_PALETTE=<key>` limits it to one palette,
    /// `JUNIPER_SNAPSHOT_PAGES=home,queue` to some of the pages.
    #[test]
    #[ignore = "writes PNG screenshots for visual review"]
    fn theme_snapshots() {
        let runtime = runtime();
        let _runtime = runtime.enter();
        let only = std::env::var("JUNIPER_SNAPSHOT_PALETTE").ok();
        let only_pages = std::env::var("JUNIPER_SNAPSHOT_PAGES").ok();
        let (mut doc, ui) = open(1280, 800);
        let pages = [
            ("home", Route::View(View::ForYou)),
            ("songs", Route::Tab(LibraryTab::Songs)),
            ("album", Route::Collection("albums")),
            ("artist", Route::Collection("artists")),
            ("queue", Route::View(View::Queue)),
            ("favorites", Route::View(View::Favorites)),
            ("settings", Route::View(View::Settings)),
        ];
        for (palette, _, key) in Palette::CHOICES {
            if only.as_deref().is_some_and(|only| only != key) {
                continue;
            }
            for (appearance, mode) in [(Theme::Dark, "dark"), (Theme::Light, "light")] {
                doc.update(|| ui.settings(|s| {
                    s.palette = palette;
                    s.appearance = appearance;
                }));
                for (name, route) in pages {
                    if only_pages.as_deref().is_some_and(|only| !only.split(',').any(|page| page == name)) {
                        continue;
                    }
                    go(&mut doc, ui, route);
                    doc.screenshot(&format!("{key}-{mode}-{name}"));
                }
            }
        }
    }

    /// Every page renders, and going back to a page gives the same document: nothing a page
    /// leaves behind piles up over hundreds of visits.
    #[test]
    fn navigating_every_page_hundreds_of_times_does_not_grow_the_document() {
        let runtime = runtime();
        let _runtime = runtime.enter();
        let (mut doc, ui) = open(1280, 800);
        let mut counts = HashMap::new();
        // Two rounds settle what a first visit creates once (caches, recycled slots).
        for _ in 0..2 {
            for (index, route) in ROUTES.iter().enumerate() {
                go(&mut doc, ui, *route);
                counts.insert(index, doc.node_count());
            }
        }
        let mut rng = Rng::new(0x5eed_0101);
        for step in 0..120 {
            let index = rng.below(ROUTES.len());
            go(&mut doc, ui, ROUTES[index]);
            if step % 25 == 0 {
                doc.assert_tree_consistent();
            }
            assert!(doc.rect("main.content").is_some(), "step {step}: {:?} shows no page", ROUTES[index]);
            assert_eq!(doc.node_count(), counts[&index], "step {step}: {:?} grew the document", ROUTES[index]);
        }
        // History back and forth across all of it.
        for _ in 0..30 {
            doc.update(|| ui.update(Player::go_back));
            feed(&mut doc, ui);
        }
        for _ in 0..30 {
            doc.update(|| ui.update(Player::go_forward));
            feed(&mut doc, ui);
        }
        doc.assert_tree_consistent();
    }

    /// Settings and themes switched back and forth leave the document as it was.
    #[test]
    fn toggling_settings_and_themes_back_and_forth() {
        let runtime = runtime();
        let _runtime = runtime.enter();
        let (mut doc, ui) = open(1100, 740);
        let flips: [fn(&mut Settings); 16] = [
            |s| s.glass = !s.glass,
            |s| s.compact = !s.compact,
            |s| s.collapsed = !s.collapsed,
            |s| s.animations = !s.animations,
            |s| s.cover_accent = !s.cover_accent,
            |s| s.motion_artwork = !s.motion_artwork,
            |s| s.extensions.cosmic_sky = !s.extensions.cosmic_sky,
            |s| s.extensions.cosmic_motion = !s.extensions.cosmic_motion,
            |s| s.extensions.release_date = !s.extensions.release_date,
            |s| s.extensions.queue_time = !s.extensions.queue_time,
            |s| s.extensions.lyric_stage = !s.extensions.lyric_stage,
            |s| s.extensions.spicy_lyrics.simple = !s.extensions.spicy_lyrics.simple,
            |s| s.extensions.spicy_lyrics.artwork_background = !s.extensions.spicy_lyrics.artwork_background,
            |s| s.sidebar_width = if s.sidebar_width > 200.0 { 160.0 } else { 340.0 },
            |s| s.lyrics_size = if s.lyrics_size > 20.0 { 16.0 } else { 36.0 },
            |s| s.accent = [s.accent[2], s.accent[0], s.accent[1]],
        ];
        let palettes = [Palette::Default, Palette::NordDark, Palette::CatppuccinMocha, Palette::SleekDeep, Palette::SleekCherry, Palette::SharkBlue];
        let themes = [Theme::Dark, Theme::Light, Theme::System];
        doc.update(|| ui.update(|p| { p.lyrics_open = true; }));
        let mut rng = Rng::new(0x5eed_0102);
        for route in [Route::View(View::ForYou), Route::View(View::Settings), Route::Tab(LibraryTab::Songs)] {
            go(&mut doc, ui, route);
            let baseline = doc.node_count();
            for step in 0..30 {
                let flip = flips[rng.below(flips.len())];
                let palette = palettes[rng.below(palettes.len())];
                let theme = themes[rng.below(themes.len())];
                doc.update(|| ui.settings(|s| { flip(s); s.palette = palette; s.appearance = theme; }));
                doc.update(|| ui.settings(flip));
                if step % 10 == 0 {
                    doc.assert_tree_consistent();
                }
            }
            doc.update(|| ui.settings(|s| { s.palette = Palette::Default; s.appearance = Theme::Dark; }));
            doc.assert_tree_consistent();
            // Cosmic sky and fades may keep a node or two; a pile-up is a leak.
            let nodes = doc.node_count();
            assert!(nodes <= baseline + 8, "{route:?}: {baseline} → {nodes} nodes after toggling");
        }
    }

    /// Settings files with extreme values open the whole app and its pages.
    #[test]
    fn the_app_opens_with_extreme_settings() {
        let runtime = runtime();
        let _runtime = runtime.enter();
        let file = settings_file().with_file_name("extreme.json");
        let template = serde_json::to_value(Settings::default()).unwrap();
        let mut rng = Rng::new(0x5eed_0108);
        for _ in 0..10 {
            let mut value = template.clone();
            super::parsers::extreme(&mut rng, &mut value);
            std::fs::write(&file, value.to_string()).unwrap();
            let settings = Settings::load(&file);
            let (mut doc, ui) = open_with(app_player_with(settings), 1100, 740);
            for route in [Route::View(View::Queue), Route::Tab(LibraryTab::Songs), Route::View(View::Settings)] {
                go(&mut doc, ui, route);
            }
            doc.update(|| ui.update(|p| p.lyrics_open = true));
            doc.assert_tree_consistent();
        }
    }

    /// Windows a user can make: tiny, huge, mini player, and fast drags between them.
    #[test]
    fn tiny_huge_and_rapidly_changing_window_sizes() {
        let runtime = runtime();
        let _runtime = runtime.enter();
        let (mut doc, ui) = open(1100, 740);
        doc.update(|| ui.update(|p| p.queue_panel_open = true));
        for (width, height) in [(1, 1), (200, 150), (3840, 2160), (650, 500), (7680, 4320), (1, 2000), (2000, 1), (470, 92)] {
            doc.resize(width, height);
            doc.assert_tree_consistent();
        }
        let mut rng = Rng::new(0x5eed_0103);
        for step in 0..120 {
            if step % 30 == 0 {
                let mini = step % 60 == 0;
                doc.update(|| ui.settings(|s| s.mini = mini));
                doc.update(|| ui.update(|p| p.lyrics_open = !p.lyrics_open));
            }
            let width = 1 + rng.below(3000) as u32;
            let height = 1 + rng.below(2000) as u32;
            doc.resize(width, height);
        }
        doc.update(|| ui.settings(|s| s.mini = false));
        doc.resize(1100, 740);
        doc.assert_tree_consistent();
        assert!(doc.rect(".workspace").is_some());
    }

    fn state(status: Playback, position: u64, duration: u64) -> State {
        State { status, track_id: "1".into(), position, duration, ..State::default() }
    }

    /// Positions and durations a broken or racing core could report, seeks to every edge,
    /// and fast track switching.
    #[test]
    fn playback_edges_seeks_and_rapid_track_switching() {
        let runtime = runtime();
        let _runtime = runtime.enter();
        let (mut doc, ui) = open(1100, 740);
        let edges = [0, 1, 999, 180_000, u64::from(u32::MAX), u64::MAX / 2, u64::MAX - 1, u64::MAX];
        let statuses = [Playback::Idle, Playback::Buffering, Playback::Playing, Playback::Paused, Playback::Ended, Playback::Error];
        let mut rng = Rng::new(0x5eed_0104);
        for step in 0..250 {
            let status = statuses[rng.below(statuses.len())];
            let position = edges[rng.below(edges.len())];
            let duration = edges[rng.below(edges.len())];
            doc.update(|| ui.transport(|p| {
                let generation = p.generation;
                p.receive(Event::Playback(generation, state(status, position, duration)));
                // The bar and lyrics read these every frame.
                let _ = (p.position(), p.duration());
            }));
            let seek = edges[rng.below(edges.len())];
            match rng.below(9) {
                0 => doc.update(|| ui.transport(|p| p.seek_to(seek))),
                1 => doc.update(|| ui.transport(|p| p.seek_from_lyrics(seek))),
                2 => doc.update(|| ui.transport(|p| p.next(false))),
                3 => doc.update(|| ui.transport(|p| p.next(true))),
                4 => doc.update(|| ui.transport(Player::previous)),
                5 => doc.update(|| ui.transport(Player::toggle)),
                6 => doc.update(|| ui.transport(|p| p.settings.queue.upcoming.clear())),
                7 => doc.update(|| ui.transport(|p| {
                    p.settings.queue.upcoming = (100..100 + rng.below(30) as u32).map(|n| track(n, "Новый")).collect();
                })),
                _ => doc.update(|| ui.transport(|p| p.set_volume([0.0, 0.5, 1.0][step % 3]))),
            }
            if step % 50 == 0 {
                doc.update(|| ui.update(|p| p.lyrics_open = !p.lyrics_open));
                doc.assert_tree_consistent();
            }
        }
        // The progress slider handles its keys at every edge, with no length at all too.
        for duration in [0, 1, u64::MAX] {
            doc.update(|| ui.transport(|p| {
                let generation = p.generation;
                p.receive(Event::Playback(generation, state(Playback::Paused, duration, duration)));
            }));
            if let Some(slider) = doc.rect(".now-progress .native-slider") {
                doc.click(slider.x + slider.width - 1.0, slider.y + slider.height / 2.0);
                for key in [Key::End, Key::ArrowRight, Key::PageUp, Key::Home, Key::ArrowLeft, Key::PageDown] {
                    doc.key(key, Modifiers::empty());
                }
            }
        }
        doc.assert_tree_consistent();
    }

    fn word(time: u64, end: Option<u64>, text: &str) -> Word {
        Word { time, end, text: text.into(), ..Word::default() }
    }

    /// Lyrics as the services send them at their worst.
    fn bad_lyrics(rng: &mut Rng) -> Vec<Line> {
        let times = [0, 1, 500, 5_000, 60_000, 3_600_000, u64::MAX / 2, u64::MAX];
        let texts = ["", " ", "Привет, мир", "こんにちは世界", "مرحبا بالعالم", "e\u{301}\u{301}\u{301}", "👩‍👩‍👧‍👦🎵", "a\nb", "\u{200f}\u{202e}reversed"];
        (0..1 + rng.below(40))
            .map(|_| {
                let time = times[rng.below(times.len())];
                let end = rng.chance(70).then(|| times[rng.below(times.len())]);
                let text = texts[rng.below(texts.len())].to_owned();
                let words = if rng.chance(50) {
                    (0..rng.below(6)).map(|_| word(times[rng.below(times.len())], rng.chance(50).then(|| times[rng.below(times.len())]), texts[rng.below(texts.len())])).collect()
                } else {
                    Vec::new()
                };
                let background = if rng.chance(20) {
                    vec![VocalGroup {
                        time: rng.chance(50).then(|| times[rng.below(times.len())]),
                        end: rng.chance(50).then(|| times[rng.below(times.len())]),
                        text: texts[rng.below(texts.len())].into(),
                        words: vec![word(times[rng.below(times.len())], None, "oh")],
                        ..VocalGroup::default()
                    }]
                } else {
                    Vec::new()
                };
                Line {
                    time,
                    end,
                    text,
                    words,
                    background,
                    opposite_aligned: rng.chance(30),
                    romanized: rng.chance(20).then(|| "romaji".into()),
                    translated: rng.chance(20).then(|| "перевод".into()),
                }
            })
            .collect()
    }

    /// Empty, overlapping, unsorted, reversed and enormous timings in the panel and on the
    /// stage, sampled at random positions, in every lyrics style.
    #[test]
    fn lyrics_with_broken_timings_render_at_any_position() {
        let runtime = runtime();
        let _runtime = runtime.enter();
        let (mut doc, ui) = open(1280, 800);
        doc.update(|| ui.settings(|s| s.extensions.lyric_stage = true));
        let mut rng = Rng::new(0x5eed_0105);
        let styles = [LyricsStyle::Plain, LyricsStyle::Beautiful, LyricsStyle::Spicy];
        let positions = [0, 1, 4_999, 5_000, 59_999, 3_600_000, u64::MAX / 2, u64::MAX];
        for step in 0..120 {
            let lines = bad_lyrics(&mut rng);
            let content = match rng.below(6) {
                0 => LyricsContent::Plain("Строка\n\n行\n".repeat(rng.below(50))),
                1 => LyricsContent::Instrumental,
                2 => LyricsContent::Timed(Vec::new()),
                _ => LyricsContent::Timed(lines),
            };
            let lyrics = Arc::new(Lyrics::new(content, Provider::Lrclib));
            let style = styles[rng.below(styles.len())];
            let stage = rng.chance(30);
            doc.update(|| ui.settings(|s| s.extensions.lyrics_style = style));
            doc.update(|| ui.update(|p| {
                p.lyrics = Some(Ok(lyrics));
                p.lyrics_open = true;
                p.lyrics_stage = stage;
            }));
            for _ in 0..4 {
                let position = positions[rng.below(positions.len())];
                let status = if rng.chance(50) { Playback::Playing } else { Playback::Paused };
                doc.update(|| ui.transport(|p| {
                    let generation = p.generation;
                    p.receive(Event::Playback(generation, state(status, position, 240_000)));
                }));
                // Clicking a line seeks there.
                if let Some(line) = doc.rect(".lyric-line") {
                    doc.click(line.x + 4.0, line.y + line.height / 2.0);
                }
            }
            if step % 20 == 0 {
                doc.assert_tree_consistent();
            }
        }
        doc.update(|| ui.update(|p| { p.lyrics_stage = false; p.lyrics_open = false; }));
        doc.assert_tree_consistent();
    }

    /// Random text in the real search window: Cyrillic, CJK, emoji, right-to-left and
    /// combining marks, edited with backspace and arrows.
    #[test]
    fn typing_random_unicode_in_search() {
        let runtime = runtime();
        let _runtime = runtime.enter();
        let (mut doc, ui) = open(1100, 740);
        doc.update(|| search::open(ui, ""));
        let pieces = ["а", "Ё", "ж", "中", "文", "😀", "👩‍👩‍👧", "ا", "ל", "\u{301}", "\u{200d}", " ", "a", "Z", "1", "\u{fe0f}", "ß", "ǅ", "\t"];
        let keys = [Key::Backspace, Key::Delete, Key::ArrowLeft, Key::ArrowRight, Key::Home, Key::End, Key::ArrowDown, Key::ArrowUp];
        let mut rng = Rng::new(0x5eed_0106);
        for step in 0..400 {
            if rng.chance(65) {
                doc.key(Key::Character(pieces[rng.below(pieces.len())].into()), Modifiers::empty());
            } else {
                let modifiers = if rng.chance(20) { Modifiers::SHIFT } else { Modifiers::empty() };
                doc.key(keys[rng.below(keys.len())].clone(), modifiers);
            }
            if rng.chance(10) {
                let page = page(None);
                doc.update(|| {
                    let mut search = ui.search;
                    let request = search.peek().current_request();
                    search.write().receive(request, Ok(page));
                });
            }
            assert!(search::is_open(ui), "step {step}: the search closed");
            if step % 50 == 0 {
                doc.assert_tree_consistent();
            }
        }
        doc.key(Key::Escape, Modifiers::empty());
        assert!(!search::is_open(ui));
    }

    /// Clicks and keys at random places of the running app. Settings pages are left at once:
    /// their buttons reach the system credential store and the browser.
    fn random_clicks(seed: u64, steps: usize) {
        let runtime = runtime();
        let _runtime = runtime.enter();
        let (mut doc, mut ui) = open(1100, 740);
        let mut rng = Rng::new(seed);
        let mut skipped = 0;
        let mut closes = 0;
        let mut keys_sent = 0;
        let mut recent = std::collections::VecDeque::with_capacity(8);
        let mut latencies = Vec::with_capacity(steps.min(100_000));
        let keys = [Key::Escape, Key::Tab, Key::Enter, Key::ArrowDown, Key::ArrowUp, Key::ArrowLeft, Key::ArrowRight, Key::Character(" ".into()), Key::Character("я".into()), Key::Backspace];
        while latencies.len() < steps {
            let step = latencies.len();
            let start = std::time::Instant::now();
            let (unsafe_page, waiting) = doc.update(|| {
                let player = ui.player.peek();
                let unsafe_page = matches!(player.view, View::Settings | View::Connections)
                    || player.login.visible;
                (unsafe_page, player.page.is_none())
            });
            if unsafe_page {
                doc.update(|| ui.update(|p| {
                    if matches!(p.view, View::Settings | View::Connections) {
                        p.navigate(View::ForYou);
                    }
                    p.login.visible = false;
                }));
            }
            if unsafe_page || waiting {
                feed(&mut doc, ui);
            }
            let [width, height] = [1100.0, 740.0];
            let (x, y) = (rng.below(width as usize) as f64, rng.below(height as usize) as f64);
            // Links open the browser.
            if doc.element_at(x, y).is_some_and(|hit| hit.starts_with("a.")) {
                skipped += 1;
                assert!(skipped < steps.saturating_add(100), "too many links, seed={seed}");
                continue;
            }
            if recent.len() == 8 {
                recent.pop_front();
            }
            recent.push_back((x as u32, y as u32));
            if step.is_multiple_of(250) {
                let screen = doc.update(|| ui.player.peek().view.title());
                eprintln!("seed={seed} step={step} screen={screen} last={recent:?}");
            }
            doc.click(x, y);
            if !doc.closed() && rng.chance(25) {
                let key = keys[rng.below(keys.len())].clone();
                if !(matches!(key, Key::Enter | Key::Character(_)) && doc.focused().is_none()) {
                    doc.key(key, Modifiers::empty());
                    keys_sent += 1;
                }
            }
            if step % 100 == 0 {
                doc.assert_tree_consistent();
            }
            latencies.push(start.elapsed().as_micros());
            if doc.closed() {
                closes += 1;
                doc.assert_tree_consistent();
                drop(doc);
                let resume = rng.0;
                eprintln!("seed={seed} closed={} resume={resume} last={recent:?}", step + 1);
                (doc, ui) = open(1100, 740);
            }
        }
        doc.assert_tree_consistent();
        latencies.sort_unstable();
        let pct = |p| latencies.get(steps.saturating_sub(1) * p / 100).copied().unwrap_or_default();
        eprintln!("complete seed={seed} clicks={steps} keys={keys_sent} skipped={skipped} closes={closes} us={}/{}/{}", pct(50usize), pct(95), pct(99));
    }

    #[test]
    fn random_clicks_and_keys_do_not_panic() {
        random_clicks(0x5eed_0107, 250);
    }

    /// `JUNIPER_STRESS_STEPS=20000 cargo test --locked --no-default-features --features blitz-ui
    /// long_random_clicks -- --ignored --nocapture` runs a longer session with another seed.
    #[test]
    #[ignore]
    fn long_random_clicks() {
        let steps = std::env::var("JUNIPER_STRESS_STEPS").ok().and_then(|s| s.parse().ok()).unwrap_or(5000);
        let seed = std::env::var("JUNIPER_STRESS_SEED").ok().and_then(|s| s.parse().ok()).unwrap_or(0x5eed_0201);
        random_clicks(seed, steps);
    }

    /// The artist page at 1280×800 and 800×800: the top of the page, the page scrolled to its
    /// shelves, the "…" menu open, the light appearance, and an artist without a latest release
    /// or top songs: `JUNIPER_SNAPSHOTS=<folder> cargo test --locked --no-default-features
    /// --features blitz-ui artist_snapshots -- --ignored`.
    mod artist_page {
        use super::*;

        /// An Apple Music artwork template; headless windows draw `Headless::photo` for it.
        const ART: &str = "https://is1-ssl.mzstatic.com/image/thumb/Music/v4/a/b/c/{w}x{h}bb.jpg";

        fn artist_page(full: bool) -> Arc<Page> {
            let mut artist = collection("artists1", "artists", "Dora");
            artist.url = Some("https://music.apple.com/us/artist/dora/1".into());
            artist.art = Some(ART.into());
            artist.wide_art = true;
            let mut latest = collection("latest", "albums", "Риски - Single");
            latest.art = Some(ART.into());
            latest.track_count = Some(1);
            latest.release_date = "2026-11-20".into();
            let titles = ["ЗНАК", "Мало 2.0 (feat. OG Buda, Toxi$, Мэйби Бэйби, Baby Cute, Дора)", "Риски", "Сан Ларан", "Трезво", "Втюрилась", "Барбисайз"];
            let top = titles.iter().enumerate().map(|(n, title)| {
                let mut song = track(n as u32 + 1, title);
                song.album = format!("{title} - Single");
                song.year = "2026".into();
                song.explicit = n == 1;
                song.art = Some(ART.into());
                song
            }).collect::<Vec<_>>();
            let albums = (1..=8).map(|n| collection_item(n, "albums")).collect::<Vec<_>>();
            let singles = (1..=8).map(|n| collection_item(n + 10, "albums")).collect::<Vec<_>>();
            let mut groups = Vec::new();
            if full {
                groups.push(Group { title: "Последний релиз".into(), tracks: Vec::new(), collections: vec![latest] });
                groups.push(Group { title: ArtistSection::TopSongs.title().into(), tracks: top, collections: Vec::new() });
            }
            groups.push(Group { title: ArtistSection::Albums.title().into(), tracks: Vec::new(), collections: albums });
            groups.push(Group { title: ArtistSection::Singles.title().into(), tracks: Vec::new(), collections: singles });
            Arc::new(Page { groups, collection: Some(artist) })
        }

        fn show(doc: &mut Headless, ui: Ui, full: bool) {
            go(doc, ui, Route::Collection("artists"));
            doc.update(|| ui.update(|p| {
                p.artist_data.insert(crate::artist_data::Provider::Yandex, Arc::new(crate::artist_data::ArtistInfo {
                    monthly_listeners: Some(2_345_678), upcoming: None, cache_lifetime: crate::artist_data::CACHE_LIFETIME,
                }));
                p.page = Some(Ok(artist_page(full)));
            }));
        }

        #[test]
        #[ignore = "writes PNG screenshots for visual review"]
        fn square_artist_snapshot() {
            let runtime = runtime();
            let _runtime = runtime.enter();
            let (mut doc, ui) = open(1344, 800);
            show(&mut doc, ui, true);
            doc.update(|| ui.update(|p| {
                let mut page = (*artist_page(true)).clone();
                if let Some(artist) = page.collection.as_mut() { artist.wide_art = false; artist.small_art = true; }
                p.page = Some(Ok(Arc::new(page)));
            }));
            doc.screenshot("artist-square");
        }

        #[test]
        #[ignore = "writes PNG screenshots for visual review"]
        fn artist_snapshots() {
            let runtime = runtime();
            let _runtime = runtime.enter();
            for [width, height] in [[1280, 800], [800, 800]] {
                let (mut doc, ui) = open(width, height);
                show(&mut doc, ui, true);
                doc.screenshot(&format!("artist-{width}"));
                if let Some(more) = doc.rect(".artist-menu > .icon-button") {
                    doc.click(more.x + more.width / 2.0, more.y + more.height / 2.0);
                    doc.screenshot(&format!("artist-{width}-menu"));
                    doc.key(Key::Escape, Modifiers::empty());
                }
                doc.resize(width, 1500);
                doc.screenshot(&format!("artist-{width}-tall"));
                doc.resize(width, height);
                doc.update(|| ui.settings(|s| s.appearance = Theme::Light));
                show(&mut doc, ui, true);
                doc.screenshot(&format!("artist-{width}-light"));
                let mut settings = Settings::default();
                settings.appearance = Theme::Light;
                let (mut fresh, fresh_ui) = open_with(app_player_with(settings), width, height);
                show(&mut fresh, fresh_ui, true);
                fresh.screenshot(&format!("artist-{width}-light-fresh"));
                doc.update(|| ui.settings(|s| { s.appearance = Theme::Dark; s.glass = false; }));
                show(&mut doc, ui, false);
                doc.screenshot(&format!("artist-{width}-missing"));
            }
        }

        /// How bright the portrait paints next to the photo it shows, down a column of the
        /// hero at `x` (a fraction of its width), every 8 px: the painted luminance over the
        /// photo's, both averaged over 7×7 px, with `object-fit: cover` and the portrait's
        /// `object-position` (centre 24%) mapping the window to the photo.
        fn portrait_ratios(doc: &mut Headless, x: f64) -> Vec<(u32, f64)> {
            let portrait = doc.rect(".artist-portrait").expect("portrait");
            let hero = doc.rect(".artist-hero").expect("hero");
            let window = doc.pixels();
            let photo = Headless::photo(640);
            let side = f64::from(photo.width());
            let scale = (portrait.width / side).max(portrait.height / side);
            let left = portrait.x + (portrait.width - side * scale) * 0.5;
            let top = portrait.y + (portrait.height - side * scale) * 0.24;
            let luminance = |[r, g, b, _]: [u8; 4]| 0.2126 * f64::from(r) + 0.7152 * f64::from(g) + 0.0722 * f64::from(b);
            let column = (portrait.x + portrait.width * x) as i64;
            let bottom = (hero.y + hero.height).min(f64::from(window.height())) as u32;
            (hero.y.max(0.0) as u32 + 4..bottom.saturating_sub(4)).step_by(8).map(|y| {
                let (mut painted, mut expected) = (0.0, 0.0);
                for dy in -3..=3i64 {
                    for dx in -3..=3i64 {
                        let (wx, wy) = (column + dx, i64::from(y) + dy);
                        painted += luminance(window.get_pixel(wx as u32, wy as u32).0);
                        let px = ((wx as f64 + 0.5 - left) / scale).clamp(0.0, side - 1.0) as u32;
                        let py = ((wy as f64 + 0.5 - top) / scale).clamp(0.0, side - 1.0) as u32;
                        expected += luminance(photo.get_pixel(px, py).0);
                    }
                }
                (y, painted / expected)
            }).collect()
        }

        /// The portrait paints the artist's photo (the real 1600 px request is served, nothing
        /// covers it), with only the intended fades: the veil under the corner buttons at the
        /// top and the shade into the page at the foot, no dark band between them. In the dark
        /// and light appearance, with the glass on and off, with Cosmic's stars on and off.
        #[test]
        fn artist_portrait_paints_the_photo_without_a_band() {
            let runtime = runtime();
            let _runtime = runtime.enter();
            let (mut doc, ui) = open(1280, 800);
            for theme in [Theme::Dark, Theme::Light] {
                for glass in [true, false] {
                    for stars in [false, true] {
                        let case = format!("{theme:?} glass {glass} stars {stars}");
                        doc.update(|| ui.settings(|s| {
                            s.appearance = theme;
                            s.glass = glass;
                            s.extensions.cosmic_sky = stars;
                        }));
                        show(&mut doc, ui, true);
                        doc.screenshot(&format!("artist-photo-{}-glass-{glass}-stars-{stars}", if theme == Theme::Dark { "dark" } else { "light" }));
                        // The left column: clear of the corner buttons; below the title bar,
                        // down to the name and buttons at the hero's foot.
                        let hero = doc.rect(".artist-hero").unwrap();
                        let ratios = portrait_ratios(&mut doc, 0.1);
                        if stars {
                            assert!(ratios.last().is_some_and(|(_, ratio)| *ratio < 0.65),
                                "{case}: missing portrait fade under the songs: {:?}", ratios.last());
                        }
                        let ratios: Vec<_> = ratios.into_iter()
                            .filter(|&(y, _)| f64::from(y) > 70.0 && f64::from(y) < hero.y + hero.height * 0.7)
                            .collect();
                        let shown = format!("{:?}", ratios.iter().map(|(y, r)| format!("{y}:{r:.2}")).collect::<Vec<_>>());
                        assert!(ratios.len() > 20, "{case}: {shown}");
                        // The photo itself, not the placeholder: as bright as the photo, less
                        // the stars' 84 % opacity.
                        let peak = ratios.iter().map(|&(_, r)| r).fold(0.0, f64::max);
                        assert!(peak > 0.8, "{case}: the photo shows {shown}");
                        // No dark band: nowhere darker by 0.08 than the photo above and below it.
                        for (k, &(y, low)) in ratios.iter().enumerate() {
                            let above = ratios[..k].iter().map(|&(_, r)| r).fold(0.0, f64::max);
                            let below = ratios[k + 1..].iter().map(|&(_, r)| r).fold(0.0, f64::max);
                            assert!(above.min(below) - low < 0.08, "{case}: a band at {y} {shown}");
                        }
                    }
                }
            }
        }

        /// The "…" menu opens below its button, right edges aligned, inside the window, in
        /// Apple Music's groups with only the commands Juniper can carry out; Escape closes it
        /// and gives the focus back to the button.
        #[test]
        fn artist_menu_opens_under_its_corner_button() {
            let runtime = runtime();
            let _runtime = runtime.enter();
            for [width, height] in [[1280, 800], [800, 600]] {
                let (mut doc, ui) = open(width, height);
                show(&mut doc, ui, true);
                let more = doc.rect(".artist-menu > .icon-button").expect("menu button");
                doc.click(more.x + more.width / 2.0, more.y + more.height / 2.0);
                let menu = doc.rect(".context-menu[aria-label=\"Действия с артистом\"]").expect("menu open");
                assert!((menu.x + menu.width - (more.x + more.width)).abs() < 1.5, "{width}: {menu:?} / {more:?}");
                assert!(menu.y >= more.y + more.height && menu.y <= more.y + more.height + 12.0, "{width}: {menu:?}");
                assert!(menu.x >= 8.0 && menu.y + menu.height <= f64::from(height) - 8.0, "{width}: {menu:?} in the window");
                assert!(menu.width >= 260.0, "{width}: {menu:?}");
                let items = doc.texts(".context-menu[aria-label=\"Действия с артистом\"] > button");
                assert_eq!(items, [
                    "Перемешать «Dora»", "Воспроизвести следующим", "Добавить в очередь",
                    "В избранное Apple Music", "Об артисте", "Заблокировать артиста", "Найти в Apple Music",
                ], "{width}");
                assert_eq!(doc.texts(".context-menu[aria-label=\"Действия с артистом\"] > hr").len(), 2);
                let separator = doc.rect(".context-menu[aria-label=\"Действия с артистом\"] > hr").unwrap();
                assert!((separator.width - menu.width + 2.0).abs() < 1.5 && (separator.height - 1.0).abs() < 0.5, "{separator:?}");
                assert!(doc.texts(".context-menu .submenu-toggle").iter().any(|text| text == "Поделиться"));
                doc.key(Key::Escape, Modifiers::empty());
                assert!(doc.rect(".context-menu").is_none(), "{width}: Escape closes the menu");
                assert!(doc.focused().is_some_and(|id| id.starts_with("native-menu-trigger-")), "{width}: focus {:?}", doc.focused());
            }
        }
    }

    /// The home page's card strips, with real artwork.
    mod home_cards {
        use super::*;

        const ART: &str = "https://is1-ssl.mzstatic.com/image/thumb/Music/v4/a/b/c/{w}x{h}bb.jpg";
        const ROW_COVER: &str = ".cards[data-one-row=\"true\"] .music-card .cover";

        fn illustrated(page: &Page) -> Arc<Page> {
            let mut groups = page.groups.clone();
            groups.insert(1, Group { title: View::Recent.title().into(), tracks: Vec::new(),
                collections: (1..=9).map(|n| collection_item(n, "albums")).collect() });
            for group in &mut groups {
                for item in &mut group.collections {
                    item.art = Some(ART.into());
                }
            }
            Arc::new(Page { groups, collection: page.collection.clone() })
        }

        /// With Cosmic Motion a hovered card lifts; in a home shelf, which clips the cards
        /// past its one row, it keeps its rounded top, and the cards and the heading above
        /// stay where they were.
        #[test]
        fn a_lifted_card_keeps_its_top_in_a_strip() {
            let runtime = runtime();
            let _runtime = runtime.enter();
            let (mut doc, ui) = open(1280, 1500);
            go(&mut doc, ui, Route::View(View::ForYou));
            doc.update(|| ui.update(|p| {
                let page = p.page.clone().unwrap().unwrap();
                p.page = Some(Ok(illustrated(&page)));
            }));
            doc.advance(2.0);
            let still = doc.rect(ROW_COVER).expect("a shelf on home");
            doc.update(|| ui.settings(|s| { s.extensions.cosmic_sky = true; s.extensions.cosmic_motion = true; }));
            doc.advance(2.0);
            let cover = doc.rect(ROW_COVER).unwrap();
            assert_eq!((cover.x, cover.y), (still.x, still.y), "the cards stay put");
            let strip = doc.rect(".cards[data-one-row=\"true\"]").unwrap();
            let heading = doc.rects(".shelf .section-link").into_iter()
                .filter(|link| link.y < strip.y).max_by(|a, b| a.y.total_cmp(&b.y)).expect("the strip's heading");
            assert!(strip.y >= heading.y + heading.height, "{strip:?} below {heading:?}");
            let hit = doc.elements_at(heading.x + heading.width / 2.0, heading.y + heading.height / 2.0);
            assert!(hit.iter().any(|element| element == "button.section-link"), "the heading takes the pointer: {hit:?}");
            doc.hover(cover.x + cover.width / 2.0, cover.y + cover.height / 2.0);
            doc.advance(2.0);
            let window = doc.pixels();
            // The lifted top edge, 5 px above where the card rests: the photo's sky, not the page.
            let pixel = window.get_pixel((cover.x + cover.width / 2.0) as u32, (cover.y - 5.0) as u32).0;
            assert!(pixel[2] > 150, "the lifted top is painted: {pixel:?}");
        }

        /// Scrolled to its end, a page keeps its bottom padding (`--page-end`) under its last
        /// box, wide, compact and narrow. Taffy ended the scroll at the last shelf's edge, so
        /// the names under its covers sat on the window's bottom edge.
        #[test]
        fn a_page_scrolled_to_its_end_keeps_its_bottom_padding() {
            const PAGE_END: f64 = 42.0;
            let runtime = runtime();
            let _runtime = runtime.enter();
            for ([width, height], compact) in [([1472, 900], false), ([1280, 800], true), ([760, 640], false)] {
                let (mut doc, ui) = open(width, height);
                doc.update(|| ui.settings(|s| { s.compact = compact; s.extensions.cosmic_sky = true; }));
                for route in [Route::View(View::ForYou), Route::View(View::Browse), Route::Collection("albums"), Route::Tab(LibraryTab::Albums)] {
                    go(&mut doc, ui, route);
                    if matches!(route, Route::View(View::ForYou)) {
                        doc.update(|| ui.update(|p| {
                            let page = p.page.clone().unwrap().unwrap();
                            p.page = Some(Ok(illustrated(&page)));
                        }));
                    }
                    doc.scroll(".content", 0.0, 100_000.0);
                    let content = doc.rect(".content").expect("the page");
                    let boxes = doc.rects(".content > *");
                    let end = boxes.iter().map(|rect| rect.y + rect.height).fold(f64::MIN, f64::max);
                    let case = format!("{width}×{height}, compact {compact}, {route:?}");
                    if matches!(route, Route::View(View::ForYou)) {
                        assert!(boxes[0].y < content.y, "{case}: the page scrolls");
                    }
                    let room = content.y + content.height - end;
                    assert!(room >= PAGE_END - 0.5, "{case}: {room} px under the last box {boxes:?}");
                }
            }
        }

        /// Nothing of a home shelf's folded rows shows under it: they started right at the
        /// shelf's clipped bottom edge, and its anti-aliasing drew the top of their covers
        /// there as a thin line under the names.
        #[test]
        fn folded_cards_leave_no_line_under_a_shelf() {
            let runtime = runtime();
            let _runtime = runtime.enter();
            for (width, stars) in [(1280, false), (900, true)] {
                let (mut doc, ui) = open(width, 1500);
                go(&mut doc, ui, Route::View(View::ForYou));
                doc.update(|| ui.update(|p| {
                    let page = p.page.clone().unwrap().unwrap();
                    p.page = Some(Ok(illustrated(&page)));
                }));
                doc.update(|| ui.settings(|s| s.extensions.cosmic_sky = stars));
                doc.advance(2.0);
                let window = doc.pixels();
                let cards = doc.rects(".cards[data-one-row=\"true\"] > *");
                let mut folded_shelves = 0;
                for strip in doc.rects(".cards[data-one-row=\"true\"]") {
                    let edge = strip.y + strip.height;
                    if edge + 12.0 >= f64::from(window.height())
                        || !cards.iter().any(|card| card.y >= edge - 1.0 && card.y < edge + 12.0) {
                        continue;
                    }
                    folded_shelves += 1;
                    for card in cards.iter().filter(|card| card.y >= strip.y && card.y + card.height <= edge + 0.5) {
                        let x = (card.x + card.width / 2.0) as u32;
                        // The margin under the shelf.
                        let page = window.get_pixel(x, (edge + 12.0) as u32).0;
                        // The foot of the names' padding and the rows under the clip.
                        for y in (edge - 2.0) as u32..(edge + 3.0) as u32 {
                            let pixel = window.get_pixel(x, y).0;
                            let off = (0..3).map(|i| pixel[i].abs_diff(page[i])).max().unwrap_or(0);
                            assert!(off <= 2, "{width}: {pixel:?} at ({x}, {y}), the shelf's edge at {edge}, the page {page:?}");
                        }
                    }
                }
                assert!(folded_shelves > 0, "{width}: shelves with folded rows on screen");
            }
        }

        /// Pictures are drawn with a sampler that pads their edges. A repeating one filled
        /// the pixel row a cover's top edge cuts through (after a touchpad scroll, at 125 %
        /// or 150 % scaling) from the picture's bottom row, and the column at its left from
        /// its right: Vello's GPU shader samples at the pixel's corner, so that row came out
        /// nearly opaque, a strip along the top of every cover. The CPU rasteriser here
        /// samples at the pixel's centre and hardly shows it, so the test reads the samplers.
        #[test]
        fn pictures_do_not_wrap_at_their_edges() {
            use vello::peniko::Extend;
            let runtime = runtime();
            let _runtime = runtime.enter();
            let (mut doc, ui) = open(1280, 1000);
            go(&mut doc, ui, Route::View(View::ForYou));
            doc.update(|| ui.update(|p| {
                let page = p.page.clone().unwrap().unwrap();
                p.page = Some(Ok(illustrated(&page)));
            }));
            doc.advance(2.0);
            let samplers = doc.picture_samplers();
            assert!(samplers.len() >= 10, "the covers are drawn: {samplers:?}");
            for sampler in samplers {
                assert_eq!((sampler.x_extend, sampler.y_extend), (Extend::Pad, Extend::Pad), "{sampler:?}");
            }
        }
    }

    /// The title bar's song card and the release-date pill (now_card_tests.rs).
    mod now_card {
        include!("now_card_tests.rs");
    }

    /// Visual QA matrix of themes, extensions and pages (qa_matrix_tests.rs).
    mod qa_matrix {
        include!("qa_matrix_tests.rs");
    }

    /// The Spicy Lyrics stage: its buttons and wrapped lines (lyrics_stage_tests.rs).
    mod lyrics_stage {
        include!("lyrics_stage_tests.rs");
    }

    mod endurance {
        include!("endurance_tests.rs");
    }

    /// What the interface costs on full pages (perf_tests.rs).
    mod perf {
        include!("perf_tests.rs");
    }

    /// A screenshot tour of the app for visual review (tour_tests.rs).
    mod tour {
        include!("tour_tests.rs");
    }


    /// Settings → Extensions, the catalogue of extensions and themes (`marketplace.rs`): its
    /// tabs, search, sorting, buttons and settings dialog in the whole app, and the generator of
    /// its card previews, rendered from the app itself: `cargo test --locked
    /// --no-default-features --features blitz-ui marketplace_previews -- --ignored` rewrites
    /// `assets/previews/*.png`. With `JUNIPER_SNAPSHOTS` set, the windows they are cut from are
    /// written there too.
    mod marketplace {
        use super::*;
        use crate::desktop::{
            marketplace::PREVIEW_KEYS,
            release_date::{AlbumKind, ReleaseInfo, receive},
            shell::ElementRect,
        };
        use image::{Rgb, RgbImage, Rgba, RgbaImage, imageops};

        const SIDE: u32 = 320;

        fn folder() -> PathBuf {
            std::env::var_os("JUNIPER_PREVIEW_DIR")
                .filter(|dir| !dir.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/previews"))
        }

        /// Writes the square `[x, y, side]` of the window, scaled to the preview size, as a
        /// compressed RGB PNG.
        fn save(window: &RgbaImage, [x, y, side]: [u32; 3], key: &str) {
            let side = side.min(window.width() - x).min(window.height() - y);
            let square = imageops::crop_imm(window, x, y, side, side).to_image();
            let small = imageops::resize(&square, SIDE, SIDE, imageops::FilterType::Lanczos3);
            write(&image::DynamicImage::ImageRgba8(small).into_rgb8(), key);
        }

        fn write(image: &RgbImage, key: &str) {
            use image::{ImageEncoder, codecs::png};
            assert!(PREVIEW_KEYS.contains(&key), "{key} is not a bundled preview");
            // Busy gradients drop their lowest bits until the file is small enough.
            let mut bytes = Vec::new();
            for mask in [0xff, 0xfc, 0xf8, 0xf0] {
                let pixels = image.as_raw().iter().map(|channel| channel & mask).collect::<Vec<u8>>();
                bytes.clear();
                png::PngEncoder::new_with_quality(&mut bytes, png::CompressionType::Best, png::FilterType::Adaptive)
                    .write_image(&pixels, image.width(), image.height(), image::ExtendedColorType::Rgb8)
                    .unwrap();
                if bytes.len() < 56_000 {
                    break;
                }
            }
            assert!(bytes.len() < 60_000, "{key}: {} bytes", bytes.len());
            std::fs::write(folder().join(format!("{key}.png")), &bytes).unwrap();
            println!("{key}: {} KB", bytes.len() / 1024);
        }

        /// A square of `side` around the middle of `rect`, inside the window.
        fn around(rect: ElementRect, side: u32, window: &RgbaImage) -> [u32; 3] {
            let side = side.min(window.width()).min(window.height());
            let center = |start: f64, length: f64, limit: u32| {
                ((start + length / 2.0 - f64::from(side) / 2.0).max(0.0) as u32).min(limit - side)
            };
            [center(rect.x, rect.width, window.width()), center(rect.y, rect.height, window.height()), side]
        }

        fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
            [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
        }

        /// Album art for the covers, which load from the network and stay empty headless: a
        /// diagonal gradient with a soft sun, a different pair of colours for each cover.
        fn paint_covers(doc: &Headless, window: &mut RgbaImage) {
            const PAIRS: [([f32; 3], [f32; 3]); 6] = [
                ([255.0, 94.0, 98.0], [92.0, 37.0, 140.0]),
                ([255.0, 176.0, 59.0], [214.0, 40.0, 86.0]),
                ([46.0, 196.0, 182.0], [30.0, 60.0, 140.0]),
                ([120.0, 115.0, 255.0], [24.0, 24.0, 64.0]),
                ([250.0, 120.0, 200.0], [60.0, 90.0, 220.0]),
                ([150.0, 220.0, 120.0], [20.0, 90.0, 90.0]),
            ];
            let (width, height) = (window.width() as f64, window.height() as f64);
            for (index, rect) in doc.rects(".cover").into_iter().enumerate() {
                // The artist hero's shade over its picture would band; it keeps its colour.
                if rect.width < 24.0 || rect.width > 700.0 || rect.x >= width || rect.y >= height || rect.x + rect.width <= 0.0 || rect.y + rect.height <= 0.0 {
                    continue;
                }
                let (from, to) = PAIRS[index % PAIRS.len()];
                // The empty cover's own colour, left of its note.
                let sample = |window: &RgbaImage| {
                    let x = (rect.x + 6.0).clamp(0.0, width - 1.0) as u32;
                    let y = (rect.y + rect.height / 2.0).clamp(0.0, height - 1.0) as u32;
                    *window.get_pixel(x, y)
                };
                let empty = sample(window);
                // Backdrops (the artist hero, the expanded mini player) carry text and buttons:
                // only their empty colour is painted over.
                let backdrop = rect.width > 300.0 && rect.height < rect.width * 0.9;
                let inset = if backdrop { f64::INFINITY } else { (rect.width.min(rect.height) * 0.12).min(14.0) };
                let (x0, y0) = (rect.x.max(0.0) as u32, rect.y.max(0.0) as u32);
                let (x1, y1) = ((rect.x + rect.width).min(width) as u32, (rect.y + rect.height).min(height) as u32);
                for y in y0..y1 {
                    for x in x0..x1 {
                        let (fx, fy) = (f64::from(x) - rect.x, f64::from(y) - rect.y);
                        let note = (fx - rect.width / 2.0).abs() < 22.0 && (fy - rect.height / 2.0).abs() < 22.0;
                        let inside = note || (fx >= inset && fy >= inset && fx <= rect.width - inset && fy <= rect.height - inset);
                        let pixel = window.get_pixel_mut(x, y);
                        let close = pixel.0.iter().zip(empty.0).take(3).all(|(a, b)| a.abs_diff(b) <= 6);
                        if !inside && !close {
                            continue;
                        }
                        let (u, v) = ((fx / rect.width) as f32, (fy / rect.height) as f32);
                        let mut color = mix(from, to, ((u + v) / 2.0).clamp(0.0, 1.0));
                        let sun = ((u - 0.68).powi(2) + (v - 0.32).powi(2)).sqrt();
                        color = mix(color, [255.0, 236.0, 210.0], (1.0 - sun / 0.22).clamp(0.0, 1.0) * 0.55);
                        let hill = 0.72 + 0.08 * (u * 9.0 + index as f32).sin();
                        if v > hill {
                            color = mix(color, [10.0, 10.0, 22.0], 0.55);
                        }
                        *pixel = Rgba([color[0] as u8, color[1] as u8, color[2] as u8, 255]);
                    }
                }
            }
        }

        fn shot(doc: &mut Headless, name: &str) -> RgbaImage {
            let mut window = doc.pixels();
            paint_covers(doc, &mut window);
            if let Some(folder) = std::env::var_os("JUNIPER_SNAPSHOTS") {
                let _ = window.save(PathBuf::from(folder).join(format!("market-source-{name}.png")));
            }
            window
        }

        fn line(time: u64, text: &str) -> Line {
            let mut at = time;
            let words = text
                .split(' ')
                .map(|piece| {
                    let start = at;
                    at += 380;
                    word(start, Some(at), &format!("{piece} "))
                })
                .collect();
            Line { time, end: Some(at), text: text.into(), words, ..Line::default() }
        }

        fn lyrics() -> Arc<Lyrics> {
            let lines = [
                "Где-то над крышами гаснет закат",
                "Город включает огни",
                "Мы остаёмся, пока не звучат",
                "Последние ноты реки",
                "И если завтра начнётся с нуля",
                "Я снова найду тебя здесь",
                "Пусть тихо кружится эта земля",
                "Пока эта песня звучит",
            ];
            let timed = lines.iter().enumerate().map(|(index, text)| line(index as u64 * 4_000, text)).collect();
            Arc::new(Lyrics::new(LyricsContent::Timed(timed), Provider::Lrclib))
        }

        fn playing() -> Player {
            let mut player = app_player();
            let mut current = track(1, "Огни большого города");
            current.artist = "Северное сияние".into();
            current.album = "Ночные улицы".into();
            current.release_date = "2019-04-12".into();
            current.duration = 245_000;
            receive(current.id.clone(), Some(ReleaseInfo {
                date: "2019-04-12".into(), kind: AlbumKind::Album, label: "Juniper Records".into(), failed: false,
            }));
            player.state.status = Playback::Paused;
            player.state.track_id = current.id.clone();
            player.state.position = 9_200;
            player.state.duration = 245_000;
            player.settings.queue.current = Some(current);
            let titles = ["Тёплый ветер", "Полночь", "Северный свет", "Дорога домой", "Кометы", "Снег в июле", "Маяк", "Последний трамвай"];
            player.settings.queue.upcoming = titles.iter().enumerate().map(|(index, title)| {
                let n = index as u32 + 2;
                let mut next = track(n, title);
                next.artist = ["Северное сияние", "Лунный город", "Мира", "Вечерний свет"][index % 4].into();
                next.duration = 150_000 + u64::from(n) * 17_000;
                next
            }).collect();
            player
        }

        fn lyrics_stage(style: LyricsStyle, size: [u32; 2]) -> (Headless, Ui) {
            let (mut doc, ui) = open_with(playing(), size[0], size[1]);
            doc.update(|| ui.settings(|s| {
                s.extensions.lyric_stage = true;
                s.extensions.lyrics_style = style;
            }));
            doc.update(|| ui.update(|p| {
                p.lyrics = Some(Ok(lyrics()));
                p.lyrics_open = true;
                p.lyrics_stage = true;
            }));
            doc.update(|| ui.transport(|p| {
                let generation = p.generation;
                p.receive(Event::Playback(generation, state(Playback::Playing, 9_200, 245_000)));
            }));
            (doc, ui)
        }

        /// Adds `light` of `tint` at a point, clipped to the image.
        fn glow(image: &mut RgbImage, x: i32, y: i32, light: f32, tint: [f32; 3]) {
            if x < 0 || y < 0 || x >= image.width() as i32 || y >= image.height() as i32 || light <= 0.0 {
                return;
            }
            let pixel = image.get_pixel_mut(x as u32, y as u32);
            for (channel, tint) in pixel.0.iter_mut().zip(tint) {
                *channel = (f32::from(*channel) + light * tint).min(255.0) as u8;
            }
        }

        /// A soft round light of `radius` at a point.
        fn star(image: &mut RgbImage, cx: f32, cy: f32, radius: f32, light: f32, tint: [f32; 3]) {
            let reach = (radius * 3.0).ceil() as i32;
            for dy in -reach..=reach {
                for dx in -reach..=reach {
                    let (x, y) = (cx.round() as i32 + dx, cy.round() as i32 + dy);
                    let distance = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt();
                    glow(image, x, y, light * (-(distance / radius).powi(2)).exp(), tint);
                }
            }
        }

        /// Stars on a night gradient, for the sky the GPU draws.
        fn sky(key: &str, motion: bool) {
            let mut rng = Rng::new(if motion { 0x5eed_0302 } else { 0x5eed_0301 });
            let mut image = RgbImage::from_fn(SIDE, SIDE, |x, y| {
                let t = y as f32 / SIDE as f32;
                let nebula = (1.0 - ((x as f32 - 220.0).powi(2) + (y as f32 - 240.0).powi(2)).sqrt() / 230.0).max(0.0).powi(2);
                let haze = (1.0 - ((x as f32 - 70.0).powi(2) + (y as f32 - 70.0).powi(2)).sqrt() / 180.0).max(0.0).powi(2);
                Rgb([
                    (3.0 + 6.0 * t + 34.0 * nebula + 6.0 * haze) as u8,
                    (4.0 + 4.0 * t + 14.0 * nebula + 14.0 * haze) as u8,
                    (10.0 + 16.0 * t + 52.0 * nebula + 30.0 * haze) as u8,
                ])
            });
            let tints = [[1.0, 1.0, 1.0], [0.75, 0.85, 1.0], [1.0, 0.9, 0.78]];
            for _ in 0..360 {
                let (x, y) = (rng.below(SIDE as usize) as f32, rng.below(SIDE as usize) as f32);
                let bright = rng.chance(8);
                let (radius, light) = if bright { (1.1, 255.0) } else { (0.55, [70.0, 120.0, 180.0][rng.below(3)]) };
                star(&mut image, x, y, radius, light, tints[rng.below(tints.len())]);
            }
            if motion {
                // Stars flaring on a beat: a bright core in a wide halo and a soft ring.
                for (cx, cy, size) in [(118.0f32, 142.0f32, 1.0f32), (226.0, 214.0, 0.7), (82.0, 252.0, 0.5)] {
                    star(&mut image, cx, cy, 2.2 * size + 0.8, 255.0, [1.0, 1.0, 1.0]);
                    star(&mut image, cx, cy, 16.0 * size, 70.0, [0.55, 0.7, 1.0]);
                    let ring = 44.0 * size;
                    let reach = (ring + 8.0) as i32;
                    for dy in -reach..=reach {
                        for dx in -reach..=reach {
                            let distance = ((dx * dx + dy * dy) as f32).sqrt();
                            let light = 60.0 * (-((distance - ring) / 2.2).powi(2)).exp();
                            glow(&mut image, cx as i32 + dx, cy as i32 + dy, light, [0.6, 0.75, 1.0]);
                        }
                    }
                }
            } else {
                // A comet: an anti-aliased tail fading from its head.
                let (head, tail) = ((252.0f32, 58.0f32), (96.0f32, 138.0f32));
                let (dx, dy) = (tail.0 - head.0, tail.1 - head.1);
                let length = dx.hypot(dy);
                for y in 30..170 {
                    for x in 70..280 {
                        let (px, py) = (x as f32 - head.0, y as f32 - head.1);
                        let t = ((px * dx + py * dy) / (length * length)).clamp(0.0, 1.0);
                        let distance = (px - t * dx).hypot(py - t * dy);
                        let width = 0.7 + 1.6 * (1.0 - t);
                        let light = 230.0 * (1.0 - t).powf(1.6) * (-(distance / width).powi(2)).exp();
                        glow(&mut image, x, y, light, [0.85, 0.92, 1.0]);
                    }
                }
                star(&mut image, head.0, head.1, 2.0, 255.0, [1.0, 1.0, 1.0]);
                star(&mut image, head.0, head.1, 7.0, 60.0, [0.7, 0.85, 1.0]);
            }
            write(&image, key);
        }

        /// Waves of the accent colour, for Smart Wave, which has no screen of its own.
        fn waves(key: &str) {
            let mut image = RgbImage::from_fn(SIDE, SIDE, |_, y| {
                let t = y as f32 / SIDE as f32;
                Rgb([(16.0 + 8.0 * t) as u8, (18.0 + 6.0 * t) as u8, (28.0 + 14.0 * t) as u8])
            });
            let colors = [[23.0, 156.0, 255.0], [120.0, 110.0, 255.0], [250.0, 60.0, 120.0]];
            for (index, color) in colors.iter().enumerate() {
                let phase = index as f32 * 1.3;
                let amplitude = 34.0 - index as f32 * 8.0;
                let base = 150.0 + index as f32 * 26.0;
                for x in 0..SIDE {
                    let fx = x as f32;
                    let center = base + amplitude * (fx / 46.0 + phase).sin() * (0.6 + 0.4 * (fx / 120.0).cos());
                    for y in 0..SIDE {
                        let distance = (y as f32 - center).abs();
                        let light = (1.0 - distance / 5.0).max(0.0) + 0.35 * (1.0 - distance / 26.0).max(0.0).powi(2);
                        glow(&mut image, x as i32, y as i32, light * 0.9, *color);
                    }
                }
            }
            write(&image, key);
        }

        /// The window seen through Spicy Lyrics' background, which the GPU draws from the cover:
        /// the light text screened over blurred colours.
        fn spicy_background(window: &RgbaImage) -> RgbaImage {
            let (width, height) = (window.width() as f32, window.height() as f32);
            let blobs = [
                (0.2, 0.25, 0.55, [232.0, 72.0, 110.0]),
                (0.85, 0.2, 0.5, [255.0, 150.0, 60.0]),
                (0.7, 0.85, 0.6, [110.0, 60.0, 200.0]),
                (0.15, 0.9, 0.45, [40.0, 120.0, 200.0]),
            ];
            RgbaImage::from_fn(window.width(), window.height(), |x, y| {
                let (u, v) = (x as f32 / width, y as f32 / height);
                let mut color = [26.0f32, 14.0, 38.0];
                for (bx, by, radius, tint) in blobs {
                    let weight = (1.0 - ((u - bx).powi(2) + (v - by).powi(2)).sqrt() / radius).max(0.0).powi(2) * 0.8;
                    color = mix(color, tint, weight);
                }
                let below = window.get_pixel(x, y).0;
                let screen = |base: f32, top: u8| 255.0 - (255.0 - base) * (255.0 - f32::from(top)) / 255.0;
                Rgba([screen(color[0] * 0.8, below[0]) as u8, screen(color[1] * 0.8, below[1]) as u8, screen(color[2] * 0.8, below[2]) as u8, 255])
            })
        }

        #[test]
        #[ignore = "rewrites assets/previews"]
        fn marketplace_previews() {
            let runtime = runtime();
            let _runtime = runtime.enter();

            // Themes: the home page in each palette, with the sidebar open.
            let mut player = playing();
            player.settings.collapsed = false;
            let (mut doc, ui) = open_with(player, 1100, 740);
            for (palette, _, key) in Palette::CHOICES {
                doc.update(|| ui.settings(|s| { s.palette = palette; s.appearance = Theme::Dark; }));
                go(&mut doc, ui, Route::View(View::ForYou));
                let window = shot(&mut doc, key);
                save(&window, [0, 0, 600], &format!("theme-{key}"));
            }
            doc.update(|| ui.settings(|s| { s.palette = Palette::Default; s.collapsed = true; }));

            // Beautiful Release Date: the pill under the song in the title bar.
            let window = shot(&mut doc, "release-date");
            let pill = doc.rect(".release-date").expect("the release date is shown");
            save(&window, around(pill, 340, &window), "release-date");

            // Queue Time: the length above the queue in the side panel.
            doc.update(|| ui.update(|p| p.queue_panel_open = true));
            let window = shot(&mut doc, "queue-time");
            let length = doc.rect(".queue-length").expect("the queue shows its length");
            let side = 400;
            save(&window, [window.width() - side - 4, (length.y - 80.0).max(0.0) as u32, side], "queue-time");

            // Liquid Glass: the title bar and the panel through glass.
            doc.update(|| ui.settings(|s| s.glass = true));
            let window = shot(&mut doc, "liquid-glass");
            save(&window, [window.width() - 560, 0, 560], "liquid-glass");
            doc.update(|| ui.settings(|s| s.glass = false));
            doc.update(|| ui.update(|p| p.queue_panel_open = false));

            // Artist data: listeners on the artist page.
            let info = Arc::new(crate::artist_data::ArtistInfo {
                monthly_listeners: Some(2_481_903), upcoming: None, cache_lifetime: crate::artist_data::CACHE_LIFETIME,
            });
            doc.update(|| ui.update(|p| p.open_collection(collection("north", "artists", "Северное сияние"))));
            feed(&mut doc, ui);
            doc.update(|| ui.update(|p| { p.artist_data.insert(crate::artist_data::Provider::Yandex, info); }));
            let window = shot(&mut doc, "artist-data");
            let listeners = doc.rect(".artist-monthly-listeners").expect("the artist page shows listeners");
            save(&window, around(listeners, 560, &window), "artist-data");
            drop(doc);

            // Lyrics: the lines of the stage in each style, and the whole stage.
            for (style, key) in [(LyricsStyle::Beautiful, "beautiful-lyrics"), (LyricsStyle::Spicy, "spicy-lyrics")] {
                let (mut doc, _ui) = lyrics_stage(style, [1000, 700]);
                let mut window = shot(&mut doc, key);
                if style == LyricsStyle::Spicy {
                    window = spicy_background(&window);
                }
                let lines = doc.rect(".lyrics-stage-lines").expect("the stage shows the lyrics");
                let side = 520;
                save(&window, [(lines.x as u32).saturating_sub(8).min(window.width() - side), 40, side], key);
            }
            let (mut doc, _ui) = lyrics_stage(LyricsStyle::Plain, [900, 900]);
            let window = shot(&mut doc, "lyric-stage");
            save(&window, [0, 0, 900], "lyric-stage");
            drop(doc);

            // Wave Player: the expanded mini player.
            let mut mini = playing();
            mini.settings.mini = true;
            mini.settings.extensions.wave_mini = true;
            mini.mini_expanded = true;
            let (mut doc, _ui) = open_with(mini, 520, 390);
            let window = shot(&mut doc, "wave-player");
            save(&window, [65, 0, 390], "wave-player");
            drop(doc);

            // Listen Together: the host's page with a guest in the room.
            let mut host = playing();
            let permissions = crate::listen_together::Permissions { guest_control: true, shared_queue: false };
            let _guest = crate::desktop::listen_together::host_with_guest(&mut host, permissions);
            host.view = View::Plugin(host.plugins.find("listen-together").expect("the package is bundled"));
            let (mut doc, _ui) = open_with(host, 1000, 700);
            let window = shot(&mut doc, "listen-together");
            let page = doc.rect(".together").expect("the page is shown");
            save(&window, around(page, 560, &window), "listen-together");
            drop(doc);

            sky("cosmic-sky", false);
            sky("cosmic-motion", true);
            waves("smart-wave");
        }

        fn click(doc: &mut Headless, selector: &str) {
            let rect = doc.rect(selector).unwrap_or_else(|| panic!("{selector} is missing"));
            assert!(rect.width >= 1.0 && rect.height >= 1.0, "{selector} has no size: {rect:?}");
            doc.click(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0);
        }

        #[test]
        fn clicking_duration_toggles_remaining_without_seeking() {
            let runtime = runtime();
            let _runtime = runtime.enter();
            for (palette, width, height, mini) in [
                (Palette::Default, 650, 500, false),
                (Palette::Default, 520, 92, true),
                (Palette::Default, 1100, 740, false),
                (Palette::SleekCherry, 1100, 740, false),
                (Palette::NordDark, 1100, 740, false),
                (Palette::CatppuccinMocha, 1100, 740, false),
            ] {
                let mut player = playing();
                player.settings.palette = palette;
                player.settings.mini = mini;
                let (mut doc, ui) = open_with(player, width, height);
                let title = doc.rect(".now-title").unwrap();
                assert!(title.width >= 45.0, "{width} {title:?}");
                let end = ".now button.now-end";
                assert_eq!(doc.text(end).as_deref(), Some("4:05"), "{palette:?}");
                for (remaining, expected) in [(true, "-3:55"), (false, "4:05")] {
                    let rect = doc.rect(end).unwrap();
                    // Measure the actual artist/album links. The container has
                    // empty padding on either side reserved for the time labels.
                    let artist = doc.rect(".now-subtitle .artist-link").unwrap();
                    for label in [Some(artist), doc.rect(".now-subtitle .now-album")].into_iter().flatten() {
                        assert!(label.y + label.height <= rect.y || label.x + label.width <= rect.x,
                            "{width} {label:?} overlaps {rect:?}");
                    }
                    let x = rect.x + rect.width / 2.0;
                    let y = rect.y + rect.height / 2.0;
                    assert_eq!(doc.element_at(x, y).as_deref(), Some("button.now-end"), "{palette:?} {rect:?}");
                    doc.click(x, y);
                    assert_eq!(doc.text(end).as_deref(), Some(expected), "{palette:?}");
                    doc.update(|| {
                        let player = ui.player.peek();
                        assert_eq!(player.settings.show_time_left, remaining);
                        assert_eq!(player.state.position, 9_200);
                    });
                }
            }
        }

        #[test]
        fn loopy_progress_menu_edits_the_song_without_seeking() {
            let runtime = runtime();
            let _runtime = runtime.enter();
            let (mut doc, ui) = open_with(playing(), 1100, 740);
            let slider = doc.rect(".now-progress .native-slider").unwrap();
            let context = |doc: &mut Headless, fraction: f64| {
                doc.right_click(slider.x + slider.width * fraction, slider.y + 6.0);
                assert!(doc.rect(".section-editor").is_some(), "no marker menu at {fraction}");
            };
            context(&mut doc, 0.1);
            click(&mut doc, ".section-editor > button:first-of-type");
            context(&mut doc, 0.9);
            click(&mut doc, ".section-editor > button:nth-of-type(2)");
            for fraction in [0.6, 0.5] {
                context(&mut doc, fraction);
                click(&mut doc, ".section-editor > button:nth-of-type(3)");
                assert_eq!(doc.rect(".section-pending").is_some(), fraction == 0.6);
            }
            assert_eq!(doc.rects(".section-ticks i").len(), 3);
            doc.update(|| {
                let player = ui.player.peek();
                let marks = player.current_markers().unwrap();
                assert!(marks.start.unwrap().abs_diff(24500) < 500);
                assert!(marks.end.unwrap().abs_diff(220500) < 500);
                assert_eq!(marks.skips.len(), 1);
                assert_eq!(player.state.position, 9200);
            });
            context(&mut doc, 0.4);
            if std::env::var_os("JUNIPER_UPDATE_LOOP_PREVIEW").is_some_and(|flag| !flag.is_empty()) {
                let window = doc.pixels();
                let menu = doc.rect(".section-editor").unwrap();
                save(&window, around(menu, 404, &window), "loopy-loop");
            }
            let start = doc.update(|| ui.player.peek().current_markers().unwrap().start.unwrap());
            click(&mut doc, ".section-adjust > button");
            click(&mut doc, ".section-deltas > button:nth-of-type(4)");
            assert_eq!(doc.update(|| ui.player.peek().current_markers().unwrap().start), Some(start + 10));
            click(&mut doc, ".section-adjust > button:last-child");
            assert!(doc.update(|| ui.player.peek().current_markers().unwrap().start.is_none()));
            context(&mut doc, 0.4);
            click(&mut doc, ".section-editor > button:last-child");
            assert!(doc.update(|| ui.player.peek().current_markers().is_none()));
        }

        fn names(doc: &Headless) -> Vec<String> {
            doc.texts(".market-card .market-name")
        }

        fn open_catalogue(width: u32, height: u32) -> (Headless, Ui) {
            let (mut doc, ui) = open_with(playing(), width, height);
            go(&mut doc, ui, Route::View(View::Settings));
            click(&mut doc, ".settings-tab[data-section=\"extensions\"]");
            (doc, ui)
        }

        #[test]
        fn artist_data_source_can_be_changed_from_the_extension_card() {
            use crate::model::ArtistListenersSource;

            let runtime = runtime();
            let _runtime = runtime.enter();
            let (mut doc, ui) = open_catalogue(1100, 2400);
            click(&mut doc, ".market-card[data-key=\"artist-data\"] .market-open");
            let dropdown = ".market-options .native-select";
            let selected = ".market-options .native-select-value";
            assert_eq!(doc.text(selected).as_deref(), Some("Яндекс Музыка"));
            for (index, label, source) in [
                (2, "Spotify", ArtistListenersSource::Spotify),
                (3, "Оба сервиса (сумма)", ArtistListenersSource::BothSum),
                (4, "Оба сервиса (отдельно)", ArtistListenersSource::BothSeparate),
                (5, "Не показывать", ArtistListenersSource::None),
                (1, "Яндекс Музыка", ArtistListenersSource::Yandex),
            ] {
                click(&mut doc, dropdown);
                click(&mut doc, &format!(".dropdown-item:nth-child({index})"));
                assert_eq!(doc.text(selected).as_deref(), Some(label));
                assert_eq!(doc.update(|| ui.player.peek().settings.extensions.artist_listeners), source);
            }
        }

        #[test]
        fn settings_navigation_stays_visible_and_each_section_starts_at_the_top() {
            let runtime = runtime();
            let _guard = runtime.enter();
            let (mut doc, _) = open_catalogue(1100, 740);
            let nav = ".settings-tab[data-section='discord']";
            let original = doc.rect(nav).unwrap();
            let top = doc.rect(".settings-heading").unwrap().y;
            doc.scroll(".settings-detail", 0., 700.);
            assert!(doc.rect(".settings-heading").unwrap().y < top - 400.);
            assert_eq!(doc.rect(nav).unwrap().y, original.y);
            click(&mut doc, nav);
            assert!(doc.rect(".settings-detail[data-section='discord']").is_some());
            assert!((doc.rect(".settings-heading").unwrap().y - top).abs() < 1.);
            click(&mut doc, ".settings-tab[data-section='extensions']");
            assert!((doc.rect(".settings-heading").unwrap().y - top).abs() < 1.);
            click(&mut doc, ".market-search input");
            doc.key(Key::Character("x".into()), Modifiers::empty());
            assert!(names(&doc).len() < 15);
            doc.key(Key::Escape, Modifiers::empty());
            assert_eq!(names(&doc).len(), 15);
            doc.assert_tree_consistent();
        }

        #[test]
        fn compact_settings_show_the_first_action_and_keep_sections_reachable() {
            let runtime = runtime();
            let _guard = runtime.enter();
            let mut p = app_player();
            p.settings.collapsed = true;
            let (mut doc, ui) = open_with(p, 650, 500);
            go(&mut doc, ui, Route::View(View::Settings));
            click(&mut doc, ".settings-picker");
            click(&mut doc, ".settings-tab[data-section='extensions']");
            let action = doc.rect(".market-card .market-footer button").unwrap();
            assert!(action.y >= 61. && action.y + action.height <= 500., "{action:?}");
            click(&mut doc, ".settings-nav input");
            for ch in "масштаб".chars() {
                doc.key(Key::Character(ch.to_string()), Modifiers::empty());
            }
            assert!(doc.rect(".ui-scale-control").is_some());
            doc.key(Key::Escape, Modifiers::empty());
            assert!(doc.rect(".market-card").is_some());
            click(&mut doc, ".settings-picker");
            click(&mut doc, ".settings-tab[data-section='playback']");
            assert!(doc.rect(".audio-device-control").is_some());
            doc.assert_tree_consistent();
        }

        #[test]
        #[ignore = "extended settings navigation and dialog stress"]
        fn settings_repeated_navigation() {
            let runtime = runtime();
            let _runtime = runtime.enter();
            let (mut doc, ui) = open_catalogue(1280, 800);
            let mut first = None;
            let mut samples = Vec::new();
            for round in 0..60 {
                let start = std::time::Instant::now();
                click(&mut doc, ".market-search input");
                for ch in "loopy".chars() {
                    doc.key(Key::Character(ch.to_string()), Modifiers::empty());
                }
                assert_eq!(names(&doc), ["Loopy Loop"]);
                click(&mut doc, ".market-open");
                doc.advance(1.0);
                assert!(doc.rect(".market-detail[data-key='loopy-loop']").is_some());
                click(&mut doc, ".modal-title button");
                assert!(doc.rect(".market-detail").is_none());
                click(&mut doc, ".settings-tab[data-section='discord']");
                doc.update(|| ui.settings(|s| {
                    s.discord_enabled = true;
                    s.queue.current = Some(track(1, &format!("Трек {round} 🎵")));
                }));
                assert!(doc.rect(".discord-preview").is_some());
                click(&mut doc, ".settings-tab[data-section='general']");
                click(&mut doc, ".settings-tab[data-section='extensions']");
                doc.settle();
                doc.assert_tree_consistent();
                assert_eq!(names(&doc).len(), 15);
                let nodes = doc.node_count();
                let baseline = *first.get_or_insert(nodes);
                assert!(nodes <= baseline + 10, "round={round}, nodes={nodes}, initial={baseline}");
                samples.push(start.elapsed().as_micros());
            }
            samples.sort_unstable();
            eprintln!("settings cycles=60 nodes={:?}/{} median_us={} p95_us={}", first, doc.node_count(), samples[30], samples[56]);
        }

        #[test]
        fn tabs_search_and_sorting_choose_the_cards() {
            let runtime = runtime();
            let _runtime = runtime.enter();
            let (mut doc, _ui) = open_catalogue(1280, 800);
            assert_eq!(names(&doc).len(), 15, "{:?}", names(&doc));
            assert_eq!(doc.text(".market-tab[aria-selected=\"true\"]").as_deref(), Some("Расширения"));

            let rows = doc.rects(".market-card");
            let list = doc.rect(".market-grid").unwrap();
            assert_eq!(rows.len(), 15);
            assert!(list.width > 600.0);
            for row in &rows {
                assert!((row.width - list.width).abs() < 1.0 && row.height >= 96.0, "{row:?} {list:?}");
            }
            assert!(rows.windows(2).all(|pair| pair[0].y + pair[0].height <= pair[1].y + 0.5));
            let icons = doc.rects(".market-card .market-preview .glyph");
            assert_eq!(icons.len(), rows.len());
            assert!(icons.iter().all(|icon| icon.width >= 24.0 && icon.width == icon.height));

            click(&mut doc, ".market-tab[data-tab=\"themes\"]");
            let themes = names(&doc);
            let preview = doc.rect(".market-card .market-preview img").unwrap();
            assert!((preview.width - preview.height).abs() <= 1.5 && preview.width >= 54.0, "{preview:?}");
            assert_eq!(themes.len(), Palette::CHOICES.len());
            assert!(themes.contains(&"SharkBlue".to_owned()));
            click(&mut doc, ".market-tab[data-tab=\"installed\"]");
            let installed = names(&doc);
            assert!(installed.contains(&"Оригинальная".to_owned()) && installed.contains(&"Beautiful Lyrics".to_owned()), "{installed:?}");
            assert!(!installed.contains(&"Black Cosmic Sky".to_owned()));
            assert_eq!(doc.texts(".market-card[data-installed=\"false\"]").len(), 0);

            // Search by author.
            click(&mut doc, ".market-tab[data-tab=\"extensions\"]");
            click(&mut doc, ".market-search input");
            for letter in ["n", "l", "o", "v", "x"] {
                doc.key(Key::Character(letter.into()), Modifiers::empty());
            }
            assert_eq!(names(&doc), ["Black Cosmic Motion", "Black Cosmic Sky"]);
            for _ in 0..5 {
                doc.key(Key::Backspace, Modifiers::empty());
            }
            for letter in ["щ", "щ"] {
                doc.key(Key::Character(letter.into()), Modifiers::empty());
            }
            assert!(names(&doc).is_empty());
            assert!(doc.rect(".market-empty").is_some());
            doc.key(Key::Backspace, Modifiers::empty());
            doc.key(Key::Backspace, Modifiers::empty());
            assert_eq!(names(&doc).len(), 15);

            // Newest first by default, then by name.
            assert_eq!(names(&doc)[0], "Loopy Loop");
            click(&mut doc, ".market-sort .native-select");
            click(&mut doc, ".dropdown-item:nth-child(2)");
            assert_eq!(doc.text(".market-sort .native-select-value").as_deref(), Some("По названию"));
            let sorted = names(&doc);
            let mut expected = sorted.clone();
            expected.sort_by_key(|name| name.to_lowercase());
            assert_eq!(sorted, expected);
            doc.assert_tree_consistent();
        }

        #[test]
        fn cards_install_remove_and_open_their_settings() {
            let runtime = runtime();
            let _runtime = runtime.enter();
            // Tall enough that every card is on screen to click.
            let (mut doc, ui) = open_catalogue(1100, 2400);
            let sky = ".market-card[data-key=\"cosmic-sky\"]";
            assert_eq!(doc.text(&format!("{sky} .market-install")).as_deref(), Some("Включить"));
            click(&mut doc, &format!("{sky} .market-install"));
            assert!(doc.update(|| ui.player.peek().settings.extensions.cosmic_sky));
            assert!(doc.rect(".market-detail").is_none(), "the button does not open the card");
            assert!(doc.rect(&format!("{sky}[data-installed=\"true\"]")).is_some());
            assert_eq!(doc.text(&format!("{sky} .market-installed")).as_deref(), Some("✓ Включено"));
            click(&mut doc, &format!("{sky} .market-remove"));
            assert!(!doc.update(|| ui.player.peek().settings.extensions.cosmic_sky));

            // Themes apply, and removing one brings back the original.
            click(&mut doc, ".market-tab[data-tab=\"themes\"]");
            click(&mut doc, ".market-card[data-key=\"theme-sharkblue\"] .market-install");
            assert_eq!(doc.update(|| ui.player.peek().settings.palette), Palette::SharkBlue);
            assert!(doc.rect(".market-card[data-key=\"theme-default\"] .market-install").is_some());
            assert!(doc.rect(".market-card[data-key=\"theme-default\"] .market-remove").is_none());
            click(&mut doc, ".market-card[data-key=\"theme-sharkblue\"] .market-remove");
            assert_eq!(doc.update(|| ui.player.peek().settings.palette), Palette::Default);

            // A card opens its settings: the release date's own options.
            click(&mut doc, ".market-tab[data-tab=\"extensions\"]");
            click(&mut doc, ".market-card[data-key=\"release-date\"] .market-open");
            assert!(doc.rect(".modal .market-detail[data-key=\"release-date\"]").is_some());
            assert!(doc.rect(".modal .release-date-options").is_some());
            click(&mut doc, ".modal-title button");
            assert!(doc.rect(".market-detail").is_none());

            // Spicy Lyrics shows its switches once it is installed from the dialog.
            click(&mut doc, ".market-card[data-key=\"spicy-lyrics\"] .market-open");
            assert!(doc.rect(".market-options .toggle-switch").is_none());
            click(&mut doc, ".market-detail .market-install");
            assert_eq!(doc.update(|| ui.player.peek().settings.extensions.lyrics_style), LyricsStyle::Spicy);
            assert!(doc.rect(".market-options .toggle-switch").is_some());
            click(&mut doc, ".market-options .toggle-switch");
            assert!(doc.update(|| ui.player.peek().settings.extensions.spicy_lyrics.simple));
            doc.update(|| ui.update(|p| p.navigate(View::ForYou)));
            doc.assert_tree_consistent();
        }

        /// The bundled Last.fm package's dialog: the hosts it reaches beside the permission,
        /// and its shared secret in a masked field that saves like any setting.
        #[test]
        fn the_lastfm_dialog_lists_its_hosts_and_masks_the_secret() {
            let runtime = runtime();
            let _runtime = runtime.enter();
            let (mut doc, ui) = open_catalogue(1100, 1800);
            click(&mut doc, ".market-card[data-key=\"lastfm\"] .market-open");
            let network = doc.text(".market-detail .plugin-permission[data-permission=\"network\"]").unwrap_or_default();
            assert!(network.contains("ws.audioscrobbler.com, www.last.fm"), "{network}");
            assert!(doc.rect(".market-detail input[data-secret]").is_none(), "settings show once it is on");
            click(&mut doc, ".market-detail .market-install");
            assert!(doc.rect(".market-detail input[type=\"password\"][data-secret]").is_some());
            click(&mut doc, ".market-detail input[data-secret]");
            for letter in ["s", "e", "c"] {
                doc.key(Key::Character(letter.into()), Modifiers::empty());
            }
            let saved = doc.update(|| ui.player.peek().settings.extensions.plugins["lastfm"].settings.get("api_secret").cloned());
            assert_eq!(saved, Some(serde_json::json!("sec")));
            assert!(doc.rect(".market-detail .plugin-folder").is_none(), "a bundled package has no folder");
            click(&mut doc, ".market-detail .market-remove");
            doc.update(|| ui.update(|p| p.navigate(View::ForYou)));
            doc.assert_tree_consistent();
        }

        /// The catalogue at both window sizes, in the original palette and two others:
        /// `JUNIPER_SNAPSHOTS=<folder> cargo test --locked --no-default-features --features
        /// blitz-ui marketplace_snapshots -- --ignored`.
        #[test]
        #[ignore = "writes PNG screenshots for visual review"]
        fn marketplace_snapshots() {
            let runtime = runtime();
            let _runtime = runtime.enter();
            for [width, height] in [[1280, 800], [1100, 740]] {
                let (mut doc, ui) = open_catalogue(width, height);
                for palette in [Palette::Default, Palette::CatppuccinMocha, Palette::SharkBlue] {
                    doc.update(|| ui.settings(|s| { s.palette = palette; s.appearance = Theme::Dark; }));
                    let key = palette.key();
                    click(&mut doc, ".market-tab[data-tab=\"extensions\"]");
                    doc.screenshot(&format!("market-{width}-{key}-extensions"));
                    click(&mut doc, ".market-tab[data-tab=\"themes\"]");
                    doc.screenshot(&format!("market-{width}-{key}-themes"));
                }
                doc.update(|| ui.settings(|s| { s.palette = Palette::Default; s.appearance = Theme::Light; }));
                click(&mut doc, ".market-tab[data-tab=\"installed\"]");
                doc.screenshot(&format!("market-{width}-light-installed"));
                doc.update(|| ui.settings(|s| s.appearance = Theme::Dark));
                click(&mut doc, ".market-tab[data-tab=\"extensions\"]");
                click(&mut doc, ".market-card[data-key=\"release-date\"] .market-open");
                doc.screenshot(&format!("market-{width}-detail-release-date"));
                click(&mut doc, ".modal-title button");
                let lyrics = ".market-card[data-key=\"beautiful-lyrics\"] .market-open";
                let rect = doc.rect(lyrics).unwrap();
                doc.scroll(".settings-detail", 0., rect.y - 200.);
                click(&mut doc, lyrics);
                assert!(doc.rect(".market-detail[data-key=\"beautiful-lyrics\"]").is_some());
                doc.screenshot(&format!("market-{width}-detail-lyrics"));
                click(&mut doc, ".modal-title button");
            }
        }
    }
}

/// Random, truncated and spliced input for every parser of outside data.
mod parsers {
    use super::*;

    const TTML: &str = r#"<tt xmlns:itunes="urn:apple:itunes" xmlns:ttm="urn:w3:ttm" itunes:timing="Word" xml:lang="ja" ttp:frameRate="25" ttp:tickRate="10000000">
        <head><metadata><itunes:iTunesMetadata><itunes:songwriters><itunes:songwriter>Один &amp; 二</itunes:songwriter></itunes:songwriters>
        <itunes:translations><itunes:translation lang="ru"><text for="L1">Привет</text></itunes:translation></itunes:translations>
        </itunes:iTunesMetadata></metadata></head>
        <body><div ttm:agent="v2">
            <p itunes:key="L1" begin="01.20s" end="3s"><span begin="1.2s" end="1.5s">こん</span><span begin="1.5s" end="1.9s">にちは </span><span begin="00:00:01:12.1" dur="5t">world</span>
                <span ttm:role="x-bg" begin="2.1s" end="2.8s"><span begin="2.1s" end="2.8s">oh</span></span>
                <span ttm:role="x-roman">konnichiwa</span>
            </p>
            <p begin="4s" end="2s">назад</p><p begin="1:02:03.5">long</p><p>untimed</p>
        </div></body></tt>"#;

    const LRC: &str = "[ar:Земфира]\n[offset:+250]\n[00:01.00]<00:01.00>При<00:01.50>вет <00:02.00>мир\n[00:05.20][00:30.00]Повтор\n\u{feff}[00:03.5]Без минут\n[99:99.99]bad\n[00:02.00]раньше\n[120:00.00]last";

    const SPICY: &str = r#"{"Body":{"Type":"Syllable","source":"spicy_lyrics","SongWriters":["Writer"],
        "UploadAttribution":{"Uploader":{"username":"upload","url":"https://spicylyrics.org/uid/12"},
            "Maker":{"username":"maker","url":"https://spicylyrics.org/uid/34"}},
        "Content":[{"Type":"Vocal","OppositeAligned":true,"Lead":{"TranslatedText":"Hello there",
            "Syllables":[{"Text":"Hel","StartTime":1.2345,"EndTime":1.4,"IsPartOfWord":true,"TransliteratedText":"Hel"},
                {"Text":"lo","StartTime":1.4,"EndTime":0.7},{"Text":"мир","StartTime":-1,"EndTime":1e300}]},
            "Background":[{"Syllables":[{"Text":"Oh","StartTime":1.5,"EndTime":1.9}]}]}]}}"#;

    const SPICY_LINES: &str = r#"{"Body":{"source":"spotify","Type":"Line","Content":[
        {"Type":"Vocal","Text":"One","StartTime":1,"EndTime":2},{"Type":"Vocal","Text":"","StartTime":3}]}}"#;

    const CATALOG: &str = r#"{"results":{
        "artists":{"data":[{"id":"2","type":"artists","attributes":{"name":"Дора","artwork":{"url":"https://is1-ssl.mzstatic.com/image/{w}x{h}bb.{f}"}}}]},
        "songs":{"data":[{"id":"3","type":"songs","attributes":{"name":"Втюрилась","durationInMillis":18446744073709551615,"releaseDate":"2019-13-45","playParams":{"catalogId":"9"}}}]},
        "albums":{"data":[{"id":"5","type":"albums","attributes":{"name":"Альбом","trackCount":4294967295,"editorialNotes":{"standard":"<b>Текст</b> &amp; more"}}}]},
        "topResults":{"data":[{"id":"1","type":"stations","attributes":{"name":"Radio"}},{"id":"2","type":"artists","attributes":{"name":"Дора"}}]}
    }}"#;

    const TOKENS: [&str; 34] = [
        "<", ">", "</", "/>", "\"", "'", "{", "}", "[", "]", ":", ",", "&amp;", "&#xD800;", "\0",
        "begin=\"", "end=\"", "dur=\"-1s\"", "99:99:99.999", "1e309", "-0", "NaN", "18446744073709551616",
        "ё", "中", "😀", "\u{301}", "\u{202e}", "<span>", "</p>", "[00:01.00]", "<00:02.00>",
        "[offset:-9223372036854775808]", "\"StartTime\":",
    ];

    fn mutate(rng: &mut Rng, seed: &str) -> Vec<u8> {
        let mut bytes = seed.as_bytes().to_vec();
        for _ in 0..1 + rng.below(6) {
            let at = rng.below(bytes.len() + 1);
            match rng.below(5) {
                0 => bytes.truncate(at),
                1 if at < bytes.len() => bytes[at] = rng.next() as u8,
                2 => {
                    let end = (at + rng.below(40)).min(bytes.len());
                    bytes.drain(at..end);
                }
                3 => {
                    let from = rng.below(bytes.len() + 1);
                    let end = (from + rng.below(80)).min(bytes.len());
                    let chunk = bytes[from..end].to_vec();
                    bytes.splice(at..at, chunk);
                }
                _ => {
                    let token = TOKENS[rng.below(TOKENS.len())].as_bytes();
                    bytes.splice(at..at, token.iter().copied());
                }
            }
        }
        bytes
    }

    #[test]
    fn parsers_survive_random_truncated_and_spliced_input() {
        let mut rng = Rng::new(0x5eed_0301);
        for seed in [TTML, LRC, SPICY, SPICY_LINES, CATALOG, ""] {
            assert!(!crate::lyrics::parse_any(seed.as_bytes()).is_empty() || seed.is_empty());
            for _ in 0..400 {
                let input = mutate(&mut rng, seed);
                let _ = crate::lyrics::parse_any(&input);
                crate::catalog::parse_any(&String::from_utf8_lossy(&input));
            }
        }
        // Pure noise and large documents.
        for len in [1, 7, 64, 1000, 20_000] {
            let noise = (0..len).map(|_| rng.next() as u8).collect::<Vec<_>>();
            let _ = crate::lyrics::parse_any(&noise);
            crate::catalog::parse_any(&String::from_utf8_lossy(&noise));
        }
        let huge = LRC.repeat(2_000);
        assert!(!crate::lyrics::parse_any(huge.as_bytes()).is_empty());
        let deep = "<span>".repeat(5_000) + &"</span>".repeat(5_000);
        let _ = crate::lyrics::parse_any(format!("<tt><body><div><p begin=\"1s\">{deep}</p></div></body></tt>").as_bytes());
        let nested = "[".repeat(100) + &"]".repeat(100);
        crate::catalog::parse_any(&nested);
    }

    pub(super) fn extreme(rng: &mut Rng, value: &mut serde_json::Value) {
        use serde_json::{Value, json};
        match value {
            Value::Number(_) => {
                *value = [json!(0), json!(-1), json!(u64::MAX), json!(i64::MIN), json!(1e308), json!(-1e308), json!(0.5), json!(255)][rng.below(8)].clone();
            }
            Value::String(_) => {
                *value = json!(["", "😀", "Привет\u{301}", "../../..", "\u{202e}x", "a".repeat(5000).as_str()][rng.below(6)]);
            }
            Value::Bool(flag) => *flag = rng.chance(50),
            Value::Array(items) => items.iter_mut().for_each(|item| extreme(rng, item)),
            Value::Object(map) => map.values_mut().for_each(|item| if rng.chance(30) { extreme(rng, item) }),
            Value::Null => {}
        }
    }

    /// A settings file from an older, newer or damaged build still opens the app.
    #[test]
    fn odd_and_damaged_settings_files_load() {
        let folder = std::env::temp_dir().join(format!("juniper-stress-settings-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("settings.json");
        let mut settings = Settings::default();
        settings.queue.current = Some(track(1, "Песня"));
        settings.queue.upcoming = (2..6).map(|n| track(n, "Далее")).collect();
        let template = serde_json::to_value(&settings).unwrap();
        let text = template.to_string();
        let mut rng = Rng::new(0x5eed_0302);
        for step in 0..300 {
            let bytes = if step % 2 == 0 {
                let mut value = template.clone();
                extreme(&mut rng, &mut value);
                value.to_string().into_bytes()
            } else {
                mutate(&mut rng, &text)
            };
            std::fs::write(&path, &bytes).unwrap();
            let loaded = Settings::load(&path);
            assert!(loaded.sidebar_width.is_finite() && loaded.window.iter().all(|side| side.is_finite()), "step {step}");
            let _ = (loaded.queue.recent().count(), loaded.queue.current.as_ref().map(|track| track.duration));
        }
        let _ = std::fs::remove_dir_all(folder);
    }
}
