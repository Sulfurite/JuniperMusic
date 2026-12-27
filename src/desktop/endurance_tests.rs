use super::*;
use crate::{
    core::{Core, Hello},
    model::CorePaths,
};
use std::time::{Duration, Instant};

fn daemon(dir: &std::path::Path) -> Core {
    let core = Core::open(&CorePaths {
        exe: std::env::var("JUNIPER_QA_CORE").expect("path to local test daemon"),
        data: dir.to_str().unwrap().into(),
        ..Default::default()
    })
    .unwrap();
    eprintln!("core_pid={}", core.qa_pid());
    core
}

async fn check_core(core: &Core) {
    let (hello, state) = tokio::join!(
        core.rpc.call::<Hello>("hello", None),
        core.rpc.call::<State>("state", None),
    );
    assert_eq!(hello.unwrap().protocol, 1);
    assert_eq!(state.unwrap().status, Playback::Idle);
}

#[test]
#[ignore = "one isolated desktop and daemon lifecycle, run by scripts/qa.ps1"]
fn qa_lifecycle() {
    let rt = runtime();
    let _guard = rt.enter();
    let profile = tempfile::tempdir().unwrap();
    let file = profile.path().join("настройки.json");
    let start = Instant::now();
    let mut core = daemon(profile.path());
    let (mut doc, ui) = open(900, 700);
    rt.block_on(check_core(&core));
    assert!(doc.rect("main.content").is_some());
    eprintln!("ready_us={}", start.elapsed().as_micros());
    doc.update(|| ui.player.peek().settings.save(&file).unwrap());
    if std::env::var_os("JUNIPER_QA_CRASH").is_some() {
        let stale = core.rpc.clone();
        rt.block_on(core.qa_kill());
        assert!(core.disconnected());
        rt.block_on(core.shutdown());
        core = daemon(profile.path());
        rt.block_on(check_core(&core));
        assert!(rt.block_on(stale.call::<State>("state", None)).is_err());
    }
    doc.assert_tree_consistent();
    drop(doc);
    rt.block_on(core.shutdown());
    let read = Settings::load_checked(&file);
    assert!(read.issue.is_none());
    assert_eq!(read.settings.queue.upcoming.len(), 15);
    profile.close().unwrap();
}

// Real elapsed time, one persistent document and one actual daemon. The daemon
// stays idle. Only local events drive playback, stations and failures in the UI.
#[test]
#[ignore = "wall clock endurance, run by scripts/qa.ps1"]
fn qa_soak() {
    let seconds: u64 = std::env::var("JUNIPER_QA_SECONDS")
        .unwrap()
        .parse()
        .unwrap();
    assert!((1..=86400).contains(&seconds));
    let rt = runtime();
    let _guard = rt.enter();
    let profile = tempfile::tempdir().unwrap();
    let core = daemon(profile.path());
    rt.block_on(check_core(&core));
    let (mut doc, ui) = open(1100, 740);
    let start = Instant::now();
    let mut tick = 0u64;
    let mut timings = Vec::new();
    while start.elapsed() < Duration::from_secs(seconds) {
        let begin = Instant::now();
        let phase = tick % 60;
        match phase {
            0 => doc.update(|| {
                ui.transport(|p| {
                    p.connection = Connection::Ready {
                        store: Some("us".into()),
                        aac: true,
                        embedded_auth: false,
                        catalog_error: None,
                    };
                    p.play(track(1 + (tick / 60 % 7) as u32, "Песня 🎧"));
                })
            }),
            6 => go(&mut doc, ui, Route::Collection("albums")),
            7..=10 => doc.scroll("#juniper-content", 0., 120.),
            11 => doc.update(|| search::open(ui, "Песня 🎧")),
            12 => doc.update(|| {
                let mut search = ui.search;
                let id = search.peek().current_request();
                search.write().receive(id, Ok(page(None)));
            }),
            14 => doc.key(Key::Escape, Modifiers::empty()),
            15 => doc.update(|| {
                ui.update(|p| {
                    p.lyrics = Some(Ok(Arc::new(Lyrics::new(
                        LyricsContent::Plain("Строка\n行".into()),
                        Provider::Lrclib,
                    ))));
                    p.lyrics_open = true;
                })
            }),
            20 => {
                doc.update(|| {
                    ui.update(|p| {
                        p.lyrics_open = false;
                        p.settings.mini = true;
                    })
                });
                doc.resize(470, 92);
            }
            25 => {
                doc.update(|| ui.settings(|s| s.mini = false));
                doc.resize(1100, 740);
            }
            28 => doc.update(|| {
                ui.transport(|p| {
                    p.play_station(crate::radio::Station {
                        id: "ra.978194965".into(),
                        name: "Local".into(),
                        store: "us".into(),
                        live: true,
                        art: None,
                        notes: None,
                        provider: String::new(),
                        url: None,
                    })
                })
            }),
            35 => doc.update(|| ui.transport(|p| p.play(track(2, "После радио")))),
            40 => doc.update(|| {
                ui.update(|p| {
                    p.navigate(View::Browse);
                    p.receive(Event::Page(
                        p.request,
                        Err(crate::catalog::ApiError::Network),
                    ));
                })
            }),
            43 => doc.update(|| ui.update(|p| p.receive(Event::Page(p.request, Ok(page(None)))))),
            45 => go(&mut doc, ui, ROUTES[(tick / 60) as usize % ROUTES.len()]),
            50 => go(&mut doc, ui, Route::View(View::ForYou)),
            _ => {}
        }
        let position = (phase % 35) * 500;
        doc.update(|| {
            ui.transport(|p| {
                let status = if phase >= 50 {
                    Playback::Paused
                } else {
                    Playback::Playing
                };
                let mut s = state(status, position, 240_000);
                s.track_id.clone_from(&p.state.track_id);
                p.receive(Event::Playback(p.generation, s));
                assert_eq!(p.state.position, position);
            })
        });
        assert!(!doc.closed());
        doc.paint();
        timings.push(begin.elapsed().as_micros());
        if tick.is_multiple_of(10) {
            doc.assert_tree_consistent();
            let rpc = Instant::now();
            rt.block_on(check_core(&core));
            timings.sort_unstable();
            eprintln!(
                "heartbeat t={} tick={tick} position={position} nodes={} ui_max_us={} rpc_us={}",
                start.elapsed().as_secs(),
                doc.node_count(),
                timings.last().unwrap(),
                rpc.elapsed().as_micros()
            );
            timings.clear();
        }
        tick += 1;
        std::thread::sleep(Duration::from_millis(500).saturating_sub(begin.elapsed()));
    }
    eprintln!("completed ticks={tick} elapsed={:?}", start.elapsed());
    rt.block_on(core.shutdown());
}
