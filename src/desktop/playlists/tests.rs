use super::*;
use crate::{
    catalog::{FavoriteTarget, Group},
    desktop::{self, LibraryTab, View, player::Confirmation, shell::Headless},
    engine::{Connection, Event},
    model::Settings,
};
use dioxus::dioxus_core::{ScopeId, consume_context_from_scope};
use std::sync::Arc;

fn item() -> Collection {
    Collection {
        id: "p.test".into(),
        name: "Evening Mix".into(),
        kind: "library-playlists".into(),
        store: "us".into(),
        can_edit: true,
        ..Default::default()
    }
}

fn songs() -> Vec<Track> {
    [("1", "Blue"), ("2", "Night"), ("1", "Blue")]
        .into_iter()
        .map(|(id, title)| Track {
            id: id.into(),
            store: "us".into(),
            title: title.into(),
            artist: "Juniper".into(),
            duration: 123000,
            ..Default::default()
        })
        .collect()
}

fn player() -> Player {
    player_with_tracks(songs())
}

fn player_with_tracks(tracks: Vec<Track>) -> Player {
    let mut settings = Settings::default();
    settings.discord_enabled = false;
    let mut p = Player::from_settings(settings, Default::default(), None);
    p.connection = Connection::Ready {
        store: Some("us".into()),
        aac: true,
        embedded_auth: true,
        catalog_error: None,
    };
    p.open_collection(item());
    p.receive(Event::Page(
        p.request,
        Ok(Arc::new(Page {
            collection: Some(item()),
            groups: vec![Group { tracks, ..Default::default() }],
        })),
    ));
    p
}

#[test]
fn explicit_badge_centers_with_and_without_download_indicator() {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let _guard = runtime.enter();
    let mut tracks = songs();
    for track in &mut tracks {
        track.title = "Кошка".into();
        track.explicit = true;
    }
    let mut p = player_with_tracks(tracks);
    p.download_track(songs()[1].clone());
    desktop::plugins::tests::set_fixture(p);
    let mut doc = Headless::new(desktop::App, 1040, 750);
    for width in [1040, 650] {
        doc.resize(width, 750);
        let titles = doc.rects(".track-title");
        let badges = doc.rects(".track-title-line .explicit-badge");
        assert_eq!(titles.len(), 3);
        assert_eq!(badges.len(), titles.len());
        assert_eq!(doc.rects(".offline-badge").len(), 1);
        for (title, badge) in titles.iter().zip(&badges) {
            let center = title.y + title.height / 2.;
            assert!((badge.y + badge.height / 2. - center).abs() <= 1.);
        }
        doc.screenshot(&format!("explicit-badge-{width}"));
    }
}

#[test]
fn offline_indicator_centers_on_the_track_title() {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let _guard = runtime.enter();
    let mut p = player();
    p.download_tracks(songs());
    desktop::plugins::tests::set_fixture(p);
    let mut doc = Headless::new(desktop::App, 1040, 750);
    for width in [1040, 650] {
        doc.resize(width, 750);
        let titles = doc.rects(".track-title");
        let badges = doc.rects(".offline-badge");
        assert_eq!(badges.len(), 3);
        assert_eq!(doc.rects(".offline-badge.queued").len(), 1);
        let spinner = doc.rect(".offline-badge .spinner").unwrap();
        assert_eq!((spinner.width, spinner.height), (12., 12.));
        for (i, badge) in badges.iter().enumerate() {
            let center = titles[i].y + titles[i].height / 2.;
            assert!((badge.y + badge.height / 2. - center).abs() <= 1.);
            if i == 0 {
                assert!((spinner.y + spinner.height / 2. - center).abs() <= 1.);
            }
        }
    }
}

#[test]
fn offline_indicator_distinguishes_active_queued_and_ready_tracks() {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let _guard = runtime.enter();
    let mut tracks = songs();
    tracks[0].title = "Кошка".into();
    tracks[1].title = "Long title · Текст · 曲 🎧 ".repeat(12);
    tracks[2].id = "3".into();
    tracks[2].title = "Night".into();
    let mut p = player_with_tracks(tracks.clone());
    p.offline.upsert(crate::offline::OfflineTrackRecord {
        track: tracks[2].clone(), quality: p.settings.quality, bytes: 123, downloaded_at: 1,
    });
    p.download_tracks(tracks);
    desktop::plugins::tests::set_fixture(p);
    let mut doc = Headless::new(desktop::App, 1040, 750);
    for width in [1040, 650] {
        doc.resize(width, 750);
        let titles = doc.rects(".track-title");
        let badges = doc.rects(".offline-badge");
        assert_eq!(badges.len(), 3);
        assert_eq!(doc.rects(".offline-badge.queued").len(), 1);
        let spinner = doc.rect(".offline-badge .spinner").unwrap();
        assert_eq!(doc.rects(".offline-badge .spinner").len(), 1);
        assert_eq!((spinner.width, spinner.height), (12., 12.));
        for (i, badge) in badges.iter().enumerate() {
            let center = titles[i].y + titles[i].height / 2.;
            assert!((badge.y + badge.height / 2. - center).abs() <= 1.);
            if i == 0 {
                assert!((spinner.y + spinner.height / 2. - center).abs() <= 1.);
            }
        }
        doc.screenshot(&format!("download-states-{width}"));
        doc.advance(0.25);
        doc.screenshot(&format!("download-states-{width}-later"));
    }
}

#[test]
fn edits_are_scoped_to_the_active_account_and_only_sent_once() {
    let mut p = player();
    p.add_to_playlist(item(), songs());
    let first = p.playlists.request;
    p.submit_playlist();
    p.playlists.dismiss();
    assert_eq!(p.playlists.request, first);
    p.receive(Event::PlaylistSaved(
        first,
        Err(ApiError::PlaylistDuplicate),
    ));
    assert!(p.playlists.draft.as_ref().unwrap().step == Step::Duplicate);
    p.submit_playlist();
    let second = p.playlists.request;
    assert!(second > first);
    p.receive(Event::PlaylistSaved(
        second,
        Err(ApiError::PlaylistUnconfirmed),
    ));
    p.submit_playlist();
    assert_eq!(
        p.playlists.request, second,
        "an ambiguous write must not be replayed"
    );
    p.clear_catalog();
    p.receive(Event::PlaylistSaved(second, Ok(Some(Box::new(item())))));
    assert!(!p.playlists.open());
    assert!(p.playlists.created.is_empty());
}

#[test]
fn a_new_playlist_is_visible_while_apple_catches_up_and_removal_requires_confirmation() {
    let mut p = player();
    p.select_library_tab(LibraryTab::Playlists);
    p.new_playlist();
    p.submit_playlist();
    let draft = p.playlists.draft.as_mut().unwrap();
    assert!(!draft.saving);
    draft.name = "Evening Mix".into();
    p.submit_playlist();
    p.receive(Event::PlaylistSaved(
        p.playlists.request,
        Ok(Some(Box::new(item()))),
    ));
    let library = |records| {
        Arc::new(Page {
            collection: None,
            groups: vec![Group {
                collections: records,
                ..Default::default()
            }],
        })
    };
    for data in [vec![], vec![item()]] {
        p.receive(Event::Page(p.request, Ok(library(data))));
        assert_eq!(
            p.page.as_ref().unwrap().as_ref().unwrap().groups[0].collections,
            [item()]
        );
    }
    let target = FavoriteTarget::Collection(Box::new(item()));
    p.toggle_library(target.clone());
    assert!(matches!(
        p.confirmation,
        Some(Confirmation::RemovePlaylist(_))
    ));
    assert!(p.in_library(&target));
}

#[test]
fn title_edits_refresh_the_same_playlist_and_read_only_lists_cannot_be_edited() {
    let mut p = player();
    let mut read_only = item();
    read_only.can_edit = false;
    p.edit_playlist_info(&read_only);
    p.add_to_playlist(read_only, songs());
    assert!(!p.playlists.open());
    p.edit_playlist_info(&item());
    let draft = p.playlists.draft.as_mut().unwrap();
    assert!(!draft.valid());
    draft.name = "Updated".into();
    draft.description = " First line\nSecond line ".into();
    p.submit_playlist();
    p.receive(Event::PlaylistSaved(p.playlists.request, Ok(None)));
    let updated = p.collection.as_ref().unwrap();
    assert_eq!(updated.id, "p.test");
    assert_eq!(updated.name, "Updated");
    assert_eq!(
        updated.editorial_summary.as_deref(),
        Some(" First line\nSecond line ")
    );
}

fn click(doc: &mut Headless, selector: &str) {
    let rect = doc
        .rect(selector)
        .unwrap_or_else(|| panic!("missing {selector}"));
    doc.click(rect.x + rect.width * 0.5, rect.y + rect.height * 0.5);
}

fn playlist_menu(doc: &mut Headless) {
    let rect = doc.rect(".playlist-nav").unwrap();
    doc.right_click(rect.x + rect.width * 0.5, rect.y + rect.height * 0.5);
    assert!(doc.rect(".context-menu .playlist-new").is_some());
    assert!(doc.rect(".context-menu .playlist-recover").is_some());
}

#[test]
fn playlist_library_has_its_own_navigation_and_tracks_control_the_cover() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _guard = runtime.enter();
    desktop::plugins::tests::set_fixture(player());
    let mut doc = Headless::new(desktop::App, 1230, 575);
    let ui = doc
        .update(|| consume_context_from_scope::<Ui>(ScopeId::APP))
        .unwrap();
    playlist_menu(&mut doc);
    assert!(ui.player.peek().view == View::Collection);
    doc.screenshot("playlist-nav-menu");
    click(&mut doc, ".playlist-new");
    assert!(doc.rect(".playlist-title").is_some());
    click(&mut doc, ".modal-actions button");
    assert!(ui.player.peek().active_library_tab() == Some(LibraryTab::Playlists));
    doc.update(|| ui.update(|p| p.select_library_tab(LibraryTab::Songs)));
    assert_eq!(doc.rects(".library-heading .tabs button").len(), 3);
    click(&mut doc, ".playlist-nav");
    let send_page = |doc: &mut Headless, count| {
        let lists = [
            ("Dush ", 7),
            ("Favourite Songs", 5),
            ("I", count),
            ("111", 1),
            ("Тест", 6),
        ]
        .into_iter()
        .enumerate()
        .map(|(index, (name, n))| Collection {
            name: name.into(),
            id: format!("p.{index}"),
            can_edit: index != 1,
            track_count: Some(n),
            ..item()
        })
        .collect();
        doc.update(|| {
            ui.update(|p| {
                p.receive(Event::Page(
                    p.request,
                    Ok(Arc::new(Page {
                        collection: None,
                        groups: vec![Group {
                            collections: lists,
                            ..Default::default()
                        }],
                    })),
                ))
            })
        });
    };
    send_page(&mut doc, 0);
    assert!(doc.rect(".playlist-nav[aria-current=page]").is_some());
    assert!(doc.rect(".library-heading").is_none());
    assert!(doc.rect(".playlist-new").is_none());
    assert_eq!(
        doc.texts(".playlist-grid .playlist-art"),
        ["111", "Тест", "Dush"]
    );
    assert_eq!(doc.rects(".playlist-empty").len(), 1);
    assert_eq!(doc.rects(".playlist-favorites").len(), 1);
    doc.hover(6., 6.);
    doc.screenshot("playlist-library");
    send_page(&mut doc, 1);
    assert_eq!(
        doc.texts(".playlist-grid .playlist-art"),
        ["111", "Тест", "Dush", "I"]
    );
    assert!(doc.rect(".playlist-empty").is_none());
    send_page(&mut doc, 0);
    assert_eq!(doc.rects(".playlist-empty").len(), 1);
    click(&mut doc, ".playlist-search");
    doc.key(Key::Character("d".into()), Modifiers::empty());
    assert_eq!(doc.texts(".playlist-grid .playlist-art"), ["Dush"]);
    click(&mut doc, ".playlist-search");
    click(&mut doc, ".playlist-sort button");
    click(&mut doc, ".context-menu button:nth-child(2)");
    assert_eq!(
        doc.texts(".playlist-grid .playlist-art"),
        ["Dush", "Тест", "111"]
    );
    doc.update(|| ui.update(|p| p.settings.collapsed = false));
    assert_eq!(doc.rects(".library-links button").len(), 3);
    assert!(doc.rect(".playlist-nav").unwrap().width > 100.);
    playlist_menu(&mut doc);
    doc.screenshot("playlist-nav-expanded");
    let request = ui.player.peek().request;
    click(&mut doc, ".playlist-refresh");
    assert_eq!(ui.player.peek().request, request + 1);
    assert_eq!(doc.rects(".playlist-grid .music-card").len(), 5);
    assert!(doc.rect(".context-menu").is_none());
    playlist_menu(&mut doc);
    click(&mut doc, ".playlist-recover");
    assert!(ui.player.peek().playlists.draft.as_ref().unwrap().step == Step::Recover);
}

#[test]
fn drag_cancellation_stale_page_and_normal_click() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _guard = runtime.enter();
    desktop::plugins::tests::set_fixture(player());
    let mut doc = Headless::new(desktop::App, 1040, 750);
    let ui = doc
        .update(|| consume_context_from_scope::<Ui>(ScopeId::APP))
        .unwrap();
    let rows = doc.rects(".track-name");
    let point = |i: usize| (rows[i].x + 40., rows[i].y + rows[i].height / 2.);
    doc.drag(point(0), point(1));
    assert!(doc.rect(".playlist-drag-label").is_some());
    doc.window_event(desktop::shell::WindowEvent::Shortcut {
        key: Key::Escape,
        modifiers: Modifiers::empty(),
    });
    assert!(doc.rect(".playlist-drag-label").is_none());
    doc.release(point(1));
    assert!(!ui.player.peek().playlists.busy());
    doc.drag(point(0), point(1));
    doc.window_event(desktop::shell::WindowEvent::PointerCancelled);
    doc.release(point(1));
    assert!(!ui.player.peek().playlists.busy());
    doc.drag(point(0), point(1));
    doc.release((700., 640.));
    assert!(!ui.player.peek().playlists.busy());
    assert!(doc.rect(".playlist-drag-label").is_none());
    doc.drag(point(0), point(2));
    doc.update(|| {
        ui.update(|p| {
            let mut updated = songs();
            updated.swap(0, 1);
            p.receive(Event::Page(
                p.request,
                Ok(Arc::new(Page {
                    collection: Some(item()),
                    groups: vec![Group {
                        tracks: updated,
                        ..Default::default()
                    }],
                })),
            ));
        })
    });
    doc.release(point(2));
    assert!(!ui.player.peek().playlists.busy());
    assert!(ui.player.peek().settings.queue.current.is_none());
    click(&mut doc, ".track-name");
    assert_eq!(
        ui.player
            .peek()
            .settings
            .queue
            .current
            .as_ref()
            .unwrap()
            .title,
        "Night"
    );
    assert_eq!(ui.player.peek().settings.queue.upcoming.len(), 2);
}

#[test]
fn legacy_playlist_refreshes_permissions_and_recovery_waits_for_confirmation() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _guard = runtime.enter();
    let mut p = player();
    let mut legacy = item();
    legacy.can_edit = false;
    let mut cached = serde_json::to_value(&legacy).unwrap();
    cached["mosaic"] = serde_json::json!([
        "https://is1-ssl.mzstatic.com/image/thumb/Music/v4/a/b/c/{w}x{h}bb.jpg"
    ]);
    legacy = serde_json::from_value(cached).unwrap();
    p.collection = Some(legacy.clone());
    let detail = |collection| {
        Arc::new(Page {
            collection: Some(collection),
            groups: vec![Group {
                tracks: songs(),
                ..Default::default()
            }],
        })
    };
    p.receive(Event::Page(p.request, Ok(detail(legacy.clone()))));
    desktop::plugins::tests::set_fixture(p);
    let mut doc = Headless::new(desktop::App, 1040, 750);
    let ui = doc
        .update(|| consume_context_from_scope::<Ui>(ScopeId::APP))
        .unwrap();
    assert!(doc.rect(".collection-library").is_none());
    assert!(doc.rect(".playlist-info").is_none());
    assert_eq!(doc.text(".playlist-art").as_deref(), Some("Evening Mix"));
    let mut fresh = legacy.clone();
    fresh.can_edit = true;
    doc.update(|| ui.update(|p| p.receive(Event::Page(p.request, Ok(detail(fresh))))));
    assert!(doc.rect(".collection-library").is_none());
    assert!(doc.rect(".playlist-info").is_some());
    assert!(doc.rect(".playlist-art img").is_none());
    doc.screenshot("playlist-silver");
    click(&mut doc, ".collection-links .context-anchor button");
    doc.scroll(".context-menu", 0., 500.);
    click(&mut doc, ".playlist-delete");
    assert!(doc.rect(".playlist-delete-confirm").is_some());
    assert!(doc.text(".modal").unwrap().contains("Evening Mix"));
    doc.screenshot("playlist-delete-confirm");
    click(&mut doc, ".modal-actions button");
    assert!(ui.player.peek().confirmation.is_none());
    playlist_menu(&mut doc);
    click(&mut doc, ".playlist-recover");
    legacy.track_count = Some(66);
    let request = ui.player.peek().playlists.request;
    doc.update(|| ui.update(|p| p.receive(Event::Playlists(request, Ok(vec![legacy.clone()])))));
    assert!(doc.text(".playlist-choice").unwrap().contains("66 треков"));
    click(&mut doc, ".playlist-choice");
    assert_eq!(ui.player.peek().playlists.request, request);
    assert!(!ui.player.peek().playlists.draft.as_ref().unwrap().saving);
    assert!(
        doc.text(".playlist-submit")
            .unwrap()
            .contains("Восстановить")
    );
    doc.screenshot("playlist-recover");
    click(&mut doc, ".playlist-submit");
    assert!(ui.player.peek().playlists.draft.as_ref().unwrap().saving);
    let saving = ui.player.peek().playlists.request;
    let mut created = item();
    created.id = "p.new".into();
    doc.update(|| {
        ui.update(|p| p.receive(Event::PlaylistSaved(saving, Ok(Some(Box::new(created))))))
    });
    playlist_menu(&mut doc);
    click(&mut doc, ".playlist-recover");
    doc.update(|| {
        ui.update(|p| p.receive(Event::Playlists(p.playlists.request, Ok(vec![legacy]))))
    });
    assert!(doc.rect(".playlist-choice").is_none());
}

#[test]
fn direct_drag_saves_or_rolls_back_without_playing_and_removal_can_be_cancelled() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _guard = runtime.enter();
    desktop::plugins::tests::set_fixture(player());
    let mut doc = Headless::new(desktop::App, 1040, 750);
    let ui = doc
        .update(|| consume_context_from_scope::<Ui>(ScopeId::APP))
        .unwrap();
    doc.screenshot("playlist-detail");
    doc.resize(650, 540);
    doc.screenshot("playlist-narrow");
    doc.resize(1040, 750);
    click(&mut doc, ".playlist-info");
    assert!(doc.rect(".playlist-title").is_some());
    click(&mut doc, ".modal-actions button");
    click(&mut doc, ".collection-links .context-anchor button");
    assert!(doc.rect(".pin-toggle-item").is_none());
    doc.screenshot("playlist-menu");
    click(&mut doc, ".playlist-edit");
    assert!(doc.rect(".playlist-title").is_some());
    click(&mut doc, ".modal-actions button");
    let rows = doc.rects(".track-name");
    let point = |i: usize| (rows[i].x + 40., rows[i].y + rows[i].height / 2.);
    doc.drag(point(0), point(1));
    doc.screenshot("playlist-drag");
    assert!(doc.rect("[data-drop='after']").is_some());
    doc.release(point(1));
    assert!(ui.player.peek().playlists.moving());
    assert!(doc.rect(".modal").is_none());
    assert!(ui.player.peek().settings.queue.current.is_none());
    assert_eq!(doc.texts(".track-title"), ["Night", "Blue", "Blue"]);
    doc.update(|| {
        ui.update(|p| {
            p.receive(Event::PlaylistSaved(
                p.playlists.request,
                Err(ApiError::Network),
            ))
        })
    });
    assert_eq!(doc.texts(".track-title"), ["Blue", "Night", "Blue"]);
    doc.drag(point(0), point(1));
    doc.release(point(1));
    doc.update(|| ui.update(|p| p.receive(Event::PlaylistSaved(p.playlists.request, Ok(None)))));
    assert_eq!(doc.texts(".track-title"), ["Night", "Blue", "Blue"]);
    doc.drag(point(1), point(0));
    doc.release(point(0));
    doc.update(|| ui.update(|p| p.receive(Event::PlaylistSaved(p.playlists.request, Ok(None)))));
    assert_eq!(doc.texts(".track-title"), ["Blue", "Night", "Blue"]);
    click(&mut doc, ".track-menu button");
    assert!(doc.rects(".context-menu .track-divider").len() >= 4);
    assert!(!doc.texts(".context-menu button").iter().any(|label| matches!(label.as_str(), "Закрепить" | "Открепить")));
    let remove = doc.rect(".context-menu .playlist-remove").unwrap();
    assert!(remove.y > doc.rect(".context-menu .menu-row button").unwrap().y);
    assert!(remove.y + remove.height <= 750.0);
    doc.screenshot("playlist-song-menu");
    click(&mut doc, ".playlist-remove");
    assert_eq!(
        ui.player.peek().playlists.draft.as_ref().unwrap().order,
        [1, 2]
    );
    click(&mut doc, ".modal-actions button");
    assert_eq!(doc.rects(".track-row").len(), 3);
    doc.update(|| {
        ui.update(|p| {
            p.choose_playlist(songs());
            p.receive(Event::Playlists(p.playlists.request, Ok(vec![item()])));
        })
    });
    doc.screenshot("playlist-destinations");
    click(&mut doc, ".playlist-choice");
    assert!(ui.player.peek().playlists.draft.as_ref().unwrap().saving);
    doc.update(|| {
        ui.update(|p| {
            p.receive(Event::PlaylistSaved(
                p.playlists.request,
                Err(ApiError::PlaylistDuplicate),
            ))
        })
    });
    assert!(doc.text(".modal").unwrap().contains("Добавить повторно"));
    click(&mut doc, ".modal-actions button");
    playlist_menu(&mut doc);
    click(&mut doc, ".playlist-new");
    doc.screenshot("playlist-create");
    click(&mut doc, ".playlist-title");
    doc.key(Key::Character("A".into()), Modifiers::empty());
    assert_eq!(ui.player.peek().playlists.draft.as_ref().unwrap().name, "A");
    assert!(ui.player.peek().view == View::Library);
}

#[test]
fn multi_select_supports_ctrl_shift_escape_and_bulk_actions() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _guard = runtime.enter();
    desktop::plugins::tests::set_fixture(player());
    let mut doc = Headless::new(desktop::App, 1040, 750);
    let ui = doc
        .update(|| consume_context_from_scope::<Ui>(ScopeId::APP))
        .unwrap();

    let rows = doc.rects(".track-name");
    assert_eq!(rows.len(), 3);
    let center = |i: usize| (rows[i].x + 40., rows[i].y + rows[i].height * 0.5);

    // Ctrl-click selects row 0 without playing or shifting track rows.
    doc.click_with(center(0).0, center(0).1, Modifiers::CONTROL);
    assert!(ui.player.peek().settings.queue.current.is_none());
    assert_eq!(doc.rects(".track-row[data-selected='true']").len(), 1);
    assert!(doc.text(".selection-count").unwrap().contains("1"));
    assert_eq!(doc.rects(".track-name")[2].y, rows[2].y);

    // Shift-click row 2 selects contiguous range 0..=2.
    doc.click_with(center(2).0, center(2).1, Modifiers::SHIFT);
    assert_eq!(doc.rects(".track-row[data-selected='true']").len(), 3);
    assert!(doc.text(".selection-count").unwrap().contains("3"));

    // Ctrl-click row 1 toggles it off, leaving rows 0 and 2 selected.
    doc.click_with(center(1).0, center(1).1, Modifiers::CONTROL);
    assert_eq!(doc.rects(".track-row[data-selected='true']").len(), 2);

    // Play Next inserts selected tracks (preserving order) at front of upcoming and clears selection.
    click(&mut doc, ".selection-next");
    assert!(doc.rect(".selection-bar").is_none());
    assert_eq!(
        ui.player
            .peek()
            .settings
            .queue
            .upcoming
            .iter()
            .map(|t| t.title.as_str())
            .collect::<Vec<_>>(),
        ["Blue", "Blue"]
    );

    // Select row 1 and append to queue.
    let rows = doc.rects(".track-name");
    let center = |i: usize| (rows[i].x + 40., rows[i].y + rows[i].height * 0.5);
    doc.click_with(center(1).0, center(1).1, Modifiers::CONTROL);
    click(&mut doc, ".selection-queue");
    assert_eq!(
        ui.player
            .peek()
            .settings
            .queue
            .upcoming
            .iter()
            .map(|t| t.title.as_str())
            .collect::<Vec<_>>(),
        ["Blue", "Blue", "Night"]
    );

    // Select rows 0 and 2 and bulk-remove from editable playlist -> opens single confirmation modal.
    let rows = doc.rects(".track-name");
    let center = |i: usize| (rows[i].x + 40., rows[i].y + rows[i].height * 0.5);
    doc.click_with(center(0).0, center(0).1, Modifiers::CONTROL);
    doc.click_with(center(2).0, center(2).1, Modifiers::CONTROL);
    click(&mut doc, ".selection-remove");
    {
        let player = ui.player.peek();
        let draft = player.playlists.draft.as_ref().expect("bulk remove draft");
        assert!(draft.step == Step::Remove);
        assert_eq!(draft.remove_count, 2);
        assert_eq!(draft.order, [1]);
    }
    assert!(doc.text(".modal").unwrap().contains("2 трека"));
    click(&mut doc, ".modal-actions button"); // Cancel

    // Escape clears active selection.
    let rows = doc.rects(".track-name");
    let center = |i: usize| (rows[i].x + 40., rows[i].y + rows[i].height * 0.5);
    doc.click_with(center(0).0, center(0).1, Modifiers::CONTROL);
    assert_eq!(doc.rects(".track-row[data-selected='true']").len(), 1);
    doc.window_event(desktop::shell::WindowEvent::Shortcut {
        key: Key::Escape,
        modifiers: Modifiers::empty(),
    });
    assert!(doc.rect(".selection-bar").is_none());
}

#[test]
fn find_and_remove_playlist_duplicates_ui_and_stats_tab() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _guard = runtime.enter();
    let mut p = player();
    // Pre-populate some timestamped listening history for the Stats view test.
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    p.settings.queue.start(songs()[0].clone());
    p.settings.queue.log_playback_at(now - 3600);
    p.settings.queue.start(songs()[1].clone());
    p.settings.queue.log_playback_at(now - 1800);
    p.settings.queue.start(songs()[0].clone());
    p.settings.queue.log_playback_at(now - 60);

    desktop::plugins::tests::set_fixture(p);
    let mut doc = Headless::new(desktop::App, 1040, 750);
    let ui = doc
        .update(|| consume_context_from_scope::<Ui>(ScopeId::APP))
        .unwrap();

    // Playlist songs() has [("1", "Blue"), ("2", "Night"), ("1", "Blue")] -> 1 duplicate at index 2.
    click(&mut doc, ".playlist-duplicates");
    assert!(doc.rect(".duplicates-list").is_some());
    assert_eq!(doc.rects(".duplicate-row").len(), 1);
    {
        let player = ui.player.peek();
        let draft = player.playlists.draft.as_ref().expect("duplicates draft");
        assert!(draft.step == Step::Duplicates);
        assert_eq!(draft.order, [0, 1]);
    }
    // Confirm submits EditPlaylistTracks with kept_order.
    click(&mut doc, ".playlist-submit");
    assert!(ui.player.peek().playlists.draft.as_ref().unwrap().saving);
    let saving = ui.player.peek().playlists.request;
    doc.update(|| ui.update(|p| p.receive(Event::PlaylistSaved(saving, Ok(None)))));
    assert!(!ui.player.peek().playlists.open());

    // Replace playlist with unique tracks -> clicking Find duplicates shows toast and no modal.
    doc.update(|| {
        ui.update(|p| {
            p.receive(Event::Page(
                p.request,
                Ok(Arc::new(Page {
                    collection: Some(item()),
                    groups: vec![Group {
                        tracks: songs()[..2].to_vec(),
                        ..Default::default()
                    }],
                })),
            ))
        })
    });
    click(&mut doc, ".playlist-duplicates");
    assert!(!ui.player.peek().playlists.open());
    assert!(doc.text(".toast").unwrap().contains("Дубликаты не найдены"));

    // Navigate to Statistics view and verify KPI cards, charts, period tabs, and clickable top track.
    doc.update(|| ui.update(|p| p.navigate(View::Stats)));
    assert_eq!(doc.text(".stats-header h1").as_deref(), Some("Статистика"));
    assert_eq!(doc.rects(".stats-periods button").len(), 4);
    assert_eq!(doc.rects(".stats-kpi").len(), 4);
    assert_eq!(doc.rects(".stats-bars-weekdays .stats-bar-col").len(), 7);
    assert_eq!(doc.rects(".stats-bars-hours .stats-bar-col").len(), 24);
    assert_eq!(doc.rects(".stats-track-row").len(), 2);
    assert!(doc.texts(".stats-track-row .stats-rank-title")[0] == "Blue");
    let initial = ui.player.peek().generation;
    assert_eq!(doc.rects(".stats-current-week button").len(), 7);
    click(&mut doc, ".stats-current-week button");
    assert_eq!(ui.player.peek().generation, initial);
    click(&mut doc, ".stats-current-week button");
    doc.scroll("#juniper-content", 0., 310.);
    // Clicking the top track starts playback.
    let gen_before = ui.player.peek().generation;
    click(&mut doc, ".stats-track-row");
    assert!(ui.player.peek().generation > gen_before);
}

#[test]
fn album_and_playlist_cover_opens_lightbox_and_closes_on_outside_click_or_escape() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _guard = runtime.enter();
    let mut p = player();
    let mut with_art = item();
    with_art.art = Some(
        "https://is1-ssl.mzstatic.com/image/thumb/Music/v4/a/b/c/{w}x{h}bb.jpg".into(),
    );
    with_art.motion_square = Some(
        "https://mvod.itunes.apple.com/itunes-assets/HLSVideo/v4/a/b/c/master.m3u8".into(),
    );
    p.collection = Some(with_art.clone());
    p.receive(Event::Page(
        p.request,
        Ok(Arc::new(Page {
            collection: Some(with_art),
            groups: vec![Group {
                tracks: songs(),
                ..Default::default()
            }],
        })),
    ));
    desktop::plugins::tests::set_fixture(p);
    let mut doc = Headless::new(desktop::App, 1040, 750);
    let ui = doc
        .update(|| consume_context_from_scope::<Ui>(ScopeId::APP))
        .unwrap();

    // Clicking the hero cover opens the large cover lightbox with motion preserved.
    click(&mut doc, ".cover-zoom");
    assert!(doc.rect(".cover-zoom-shade").is_some());
    assert!(doc.rect(".cover-zoomed .cover-large").is_some());
    assert!(
        ui.player
            .peek()
            .zoomed_cover
            .as_ref()
            .and_then(|(_, motion)| motion.as_deref())
            .is_some()
    );

    // Clicking inside the cover keeps the lightbox open.
    click(&mut doc, ".cover-zoomed");
    assert!(doc.rect(".cover-zoom-shade").is_some());

    // Clicking outside the cover (on the backdrop corner) closes it.
    doc.click(8.0, 8.0);
    assert!(doc.rect(".cover-zoom-shade").is_none());

    // Reopen and close with Escape.
    click(&mut doc, ".cover-zoom");
    assert!(doc.rect(".cover-zoom-shade").is_some());
    doc.window_event(desktop::shell::WindowEvent::Shortcut {
        key: Key::Escape,
        modifiers: Modifiers::empty(),
    });
    assert!(doc.rect(".cover-zoom-shade").is_none());
}

#[test]
fn pin_limit_preserves_the_first_six_and_unpin_frees_a_slot() {
    let mut p = player();
    for i in 0..7 {
        p.toggle_pin_collection(&Collection { id: format!("p.{i}"), ..item() });
    }
    let six = p.settings.music_pins.clone();
    assert_eq!(six.len(), 6);
    assert_eq!(six[5].id, "p.5");
    p.toggle_pin_track(&songs()[0]);
    assert_eq!(p.settings.music_pins, six);
    p.remove_pin("p.2");
    p.toggle_pin_track(&songs()[0]);
    assert_eq!(p.settings.music_pins.len(), 6);
    assert!(p.is_pinned("1"));
    let mut oversized = six.clone();
    oversized.push(p.settings.music_pins[5].clone());
    p.receive(Event::Pins(oversized));
    assert_eq!(p.settings.music_pins, six);
}

#[test]
fn playlist_gradients_survive_all_palettes_and_cosmic_sky() {
    use crate::model::Palette;
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let _guard = runtime.enter();
    let mut p = player();
    p.select_library_tab(LibraryTab::Playlists);
    let collections = (0..6).map(|i| Collection {
        id: format!("p.test{i}"),
        name: format!("Mix {i}"),
        track_count: Some(5),
        ..item()
    }).collect();
    p.receive(Event::Page(p.request, Ok(Arc::new(Page {
        collection: None, groups: vec![Group { collections, ..Default::default() }],
    }))));
    desktop::plugins::tests::set_fixture(p);
    let mut doc = Headless::new(desktop::App, 1190, 750);
    let ui = doc.update(|| consume_context_from_scope::<Ui>(ScopeId::APP)).unwrap();
    let mut failed = Vec::new();
    for sky in [true, false] {
        for (palette, _, key) in Palette::CHOICES {
            doc.update(|| ui.settings(|s| {
                s.palette = palette;
                s.extensions.cosmic_sky = sky;
                s.extensions.cosmic_motion = false;
            }));
            doc.settle();
            let covers = doc.rects(".music-card .playlist-art");
            assert_eq!(covers.len(), 6);
            // Two radial gradients and the solid base colour occupy three CSS layers.
            assert_eq!(doc.background_layers(".music-card .playlist-art"), [3; 6], "{key}, sky={sky}");
            // Debug rasterization of every full window takes minutes. Check the
            // cascade for every combination and sample all pixels in release.
            if cfg!(debug_assertions) && !(sky && palette == Palette::NordDark) {
                continue;
            }
            let image = doc.pixels();
            if sky && let Some(path) = std::env::var_os("JUNIPER_SNAPSHOTS").filter(|p| !p.is_empty()) {
                let folder = std::path::PathBuf::from(path);
                std::fs::create_dir_all(&folder).unwrap();
                image.save(folder.join(format!("playlist-colors-{key}.png"))).unwrap();
            }
            for (index, rect) in covers.iter().enumerate() {
                let pixel = |at: f64| image.get_pixel((rect.x + rect.width * at) as u32, (rect.y + rect.height * at) as u32).0;
                let top = pixel(0.06);
                let bottom = pixel(0.9);
                if top[..3].iter().copied().max().unwrap() < 150 ||
                    top[..3].iter().zip(&bottom).all(|(a,b)| a.abs_diff(*b) < 60) {
                    failed.push((key, sky, index, top, bottom));
                }
            }
        }
    }
    assert!(failed.is_empty(), "flat or dark playlists: {failed:?}");
}

#[test]
fn songs_search_belongs_to_the_header_and_resets_on_navigation() {
    use crate::model::Palette;
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let _guard = runtime.enter();
    let mut p = player();
    p.settings.collapsed = true;
    p.settings.palette = Palette::SharkBlue;
    p.settings.extensions.cosmic_sky = true;
    p.settings.extensions.cosmic_motion = false;
    assert!(!p.show_music_pins);
    p.settings.music_pins.push(crate::catalog::pin_from_track(&songs()[0]));
    desktop::plugins::tests::set_fixture(p);
    let mut doc = Headless::new(desktop::App, 1010, 680);
    let ui = doc.update(|| consume_context_from_scope::<Ui>(ScopeId::APP)).unwrap();
    let open_songs = |doc: &mut Headless| doc.update(|| ui.update(|p| {
        p.select_library_tab(LibraryTab::Songs);
        let tracks = (0..100).map(|i| Track {
            id: (i + 1).to_string(),
            title: format!("{} {:02}", ["Вечер", "Север", "Тишина", "Август"][i % 4], i + 1),
            artist: ["Лето", "Juniper", "Линии"][i % 3].into(),
            album: ["Город", "Волны"][i % 2].into(),
            genre: "Pop".into(),
            store: "us".into(),
            duration: 181000 + i as u64 * 1000,
            ..Default::default()
        }).collect();
        p.receive(Event::Page(p.request, Ok(Arc::new(Page {
            collection: None, groups: vec![Group { tracks, ..Default::default() }],
        }))));
    }));
    open_songs(&mut doc);
    assert_eq!(doc.backdrop_filters(".window-actions"), Some(0));
    assert!(doc.rect(".pins-strip").is_none());
    assert_eq!(doc.rects(".track-filter input").len(), 1);
    let title = doc.rect(".library-heading h1").unwrap();
    let field = doc.rect(".library-heading .track-filter").unwrap();
    let tabs = doc.rect(".library-heading .tabs").unwrap();
    assert!(field.x > title.x + title.width && field.x + field.width < tabs.x);
    assert!((title.y + title.height / 2. - field.y - field.height / 2.).abs() < 2.);
    doc.screenshot("library-search-header");
    click(&mut doc, ".track-menu button");
    let actions = doc.texts(".context-menu button");
    assert!(!actions.is_empty());
    assert!(!actions.iter().any(|label| matches!(label.as_str(), "Закрепить" | "Открепить")));
    click(&mut doc, ".menu-shade");
    doc.resize(650, 540);
    let narrow = doc.rect(".library-heading .track-filter").unwrap();
    let controls = doc.rect(".library-heading-controls").unwrap();
    assert!(narrow.y + narrow.height <= controls.y || narrow.x + narrow.width <= controls.x);
    click(&mut doc, ".track-filter input");
    doc.key(Key::Character("в".into()), Modifiers::empty());
    assert_eq!(doc.rects(".song-table .track-name").len(), 75);
    doc.key(Key::Escape, Modifiers::empty());
    assert_eq!(doc.rects(".song-table .track-name").len(), 90);
    doc.resize(1010, 680);
    click(&mut doc, ".track-filter input");
    doc.key(Key::Character("z".into()), Modifiers::empty());
    assert!(doc.rect(".song-table .track-name").is_none());
    doc.update(|| ui.update(|p| p.select_library_tab(LibraryTab::Albums)));
    assert!(doc.rect(".track-filter").is_none());
    open_songs(&mut doc);
    assert_eq!(doc.rects(".song-table .track-name").len(), 90);
    doc.update(|| ui.update(|p| {
        p.open_collection(item());
        let tracks = (0..4).flat_map(|_| songs()).collect();
        p.receive(Event::Page(p.request, Ok(Arc::new(Page {
            collection: Some(item()), groups: vec![Group { tracks, ..Default::default() }],
        }))));
    }));
    assert!(doc.rect(".library-heading").is_none());
    click(&mut doc, ".track-filter input");
    doc.key(Key::Character("g".into()), Modifiers::empty());
    assert_eq!(doc.texts(".track-title"), ["Night"; 4]);
    assert!(doc.rect(".track-row[data-reorder]").is_none());
    let rows = doc.rects(".track-name");
    let point = |i: usize| (rows[i].x + 40., rows[i].y + rows[i].height / 2.);
    doc.drag(point(0), point(1));
    assert!(doc.rect(".playlist-drag-label").is_none());
    doc.release(point(1));
    assert!(!ui.player.peek().playlists.busy());
    click(&mut doc, ".track-filter-row .icon-button");
    assert_eq!(doc.rects(".track-row").len(), 12);
    assert_eq!(doc.rects(".track-row[data-reorder]").len(), 12);
    doc.assert_tree_consistent();
}

#[test]
fn music_pins_and_folders_stay_in_the_library() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _guard = runtime.enter();
    let mut p = player();
    p.settings.collapsed = false;
    assert!(!p.show_music_pins);
    let target_playlist = Collection {
        id: "p.drop-target".into(),
        name: "Drop Target".into(),
        kind: "library-playlists".into(),
        store: "us".into(),
        can_edit: true,
        ..Default::default()
    };
    desktop::plugins::tests::set_fixture(p);
    let mut doc = Headless::new(desktop::App, 1180, 750);
    let ui = doc
        .update(|| consume_context_from_scope::<Ui>(ScopeId::APP))
        .unwrap();

    doc.update(|| {
        ui.update(|p| {
            p.toggle_pin_collection(&target_playlist);
            p.select_library_tab(LibraryTab::Playlists);
        })
    });
    assert!(doc.rect(".sidebar-pins").is_none());
    assert!(doc.rect(".sidebar-playlists").is_none());
    assert!(!doc.texts(".sidebar").iter().any(|text| text.contains("Drop Target")));
    let pins = ui.player.peek().settings.music_pins.clone();
    assert_eq!(pins.len(), 1);
    for tab in [LibraryTab::Playlists, LibraryTab::Artists, LibraryTab::Albums, LibraryTab::Songs] {
        doc.update(|| ui.update(|p| p.select_library_tab(tab)));
        assert!(doc.rect(".pins-strip").is_none());
        assert_eq!(ui.player.peek().settings.music_pins, pins);
    }
    // Restoring the UI must reveal the same pins without pinning them again.
    doc.update(|| ui.update(|p| p.show_music_pins = true));
    assert!(doc.rect(".sidebar-pins .sidebar-pin").is_some());
    assert!(doc.rect(".pins-strip .pin-card").is_some());
    assert_eq!(ui.player.peek().settings.music_pins, pins);
    assert_eq!(ui.player.peek().settings.music_pins.len(), 1);
    click(&mut doc, ".pins-strip .pin-menu button");
    assert_eq!(doc.texts(".context-menu button"), ["Открепить"]);
    click(&mut doc, ".pin-remove-item");
    assert!(doc.rect(".pins-strip").is_none());

    doc.update(|| ui.update(|p| {
        p.show_music_pins = false;
        p.select_library_tab(LibraryTab::Playlists);
    }));
    // Render playlist folders and verify collapse/expand toggle.
    let folder_desc = Collection {
        id: "p.folder-work".into(),
        kind: "library-playlist-folders".into(),
        name: "Work".into(),
        store: "us".into(),
        ..Default::default()
    };
    let mut inside = target_playlist.clone();
    inside.folder_id = Some("p.folder-work".into());
    inside.folder_name = Some("Work".into());
    let root_list = item();
    doc.update(|| {
        ui.update(|p| {
            p.receive(Event::Page(
                p.request,
                Ok(Arc::new(Page {
                    collection: None,
                    groups: vec![Group {
                        collections: vec![inside, root_list, folder_desc],
                        ..Default::default()
                    }],
                })),
            ))
        })
    });
    assert!(doc.rect(".playlist-folder[data-expanded='true']").is_some());
    assert_eq!(doc.rects(".playlist-folder .music-card").len(), 1);
    click(&mut doc, ".playlist-folder-toggle");
    assert!(doc.rect(".playlist-folder[data-expanded='false']").is_some());
    assert_eq!(doc.rects(".playlist-folder .music-card").len(), 0);
}

#[test]
fn offline_downloads_view_and_edit_song_info_dialog_work_end_to_end() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _guard = runtime.enter();
    let mut p = player();
    p.offline.upsert(crate::offline::OfflineTrackRecord {
        track: songs()[0].clone(),
        quality: crate::model::Quality::Lossless,
        bytes: 12 * 1024 * 1024,
        downloaded_at: 1_700_000_000,
    });
    desktop::plugins::tests::set_fixture(p);
    let mut doc = Headless::new(desktop::App, 1180, 750);
    let ui = doc
        .update(|| consume_context_from_scope::<Ui>(ScopeId::APP))
        .unwrap();

    // Downloaded badge appears on cached track rows.
    assert!(doc.rect(".offline-badge").is_some());

    // Open Edit Song Info modal and save an updated title.
    doc.update(|| ui.update(|p| p.open_song_info(&songs()[0])));
    assert!(doc.rect(".song-info-modal").is_some());
    doc.update(|| {
        ui.update(|p| {
            if let Some(draft) = p.song_info_draft.as_mut() {
                draft.edit.title = "Blue (Remastered)".into();
            }
        })
    });
    click(&mut doc, ".song-info-submit");
    assert!(doc.rect(".song-info-modal").is_none());
    assert_eq!(doc.texts(".track-title")[0], "Blue (Remastered)");

    // Navigate to «Загруженные» view and verify track list + clear cache button.
    doc.update(|| ui.update(|p| p.navigate(View::Downloads)));
    assert_eq!(doc.text(".downloads-header h1").as_deref(), Some("Загруженные"));
    assert_eq!(doc.rects(".track-row").len(), 1);
    assert_eq!(doc.texts(".track-title")[0], "Blue (Remastered)");
    click(&mut doc, ".downloads-clear-btn");
    assert_eq!(doc.rects(".track-row").len(), 0);
}

#[test]
fn sidebar_folders_organize_pins_without_changing_click_behavior() {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let _guard = runtime.enter();
    let mut p = player();
    p.settings.collapsed = false;
    p.show_music_pins = true;
    desktop::plugins::tests::set_fixture(p);
    let mut doc = Headless::new(desktop::App, 1180, 900);
    let ui = doc.update(|| consume_context_from_scope::<Ui>(ScopeId::APP)).unwrap();
    assert!(doc.rect(".sidebar-pins").is_none());
    doc.update(|| ui.update(|p| p.toggle_pin_collection(&item())));
    let pins = ui.player.peek().settings.music_pins.clone();
    click(&mut doc, ".sidebar-pins .pin-menu button");
    click(&mut doc, ".new-pin-folder");
    click(&mut doc, ".playlist-field input");
    doc.key(Key::Character("A".into()), Modifiers::empty());
    click(&mut doc, ".save-pin-folder");
    assert_eq!(doc.texts(".pin-folder span"), ["A"]);
    click(&mut doc, ".pin-folder");
    assert!(doc.rect(".sidebar-pin").is_none());
    click(&mut doc, ".pin-folder");
    assert!(doc.rect(".nested-pin").is_some());
    click(&mut doc, ".sidebar-pins .pin-menu button");
    click(&mut doc, ".rename-pin-folder");
    click(&mut doc, ".playlist-field input");
    doc.key(Key::Character("B".into()), Modifiers::empty());
    click(&mut doc, ".save-pin-folder");
    let saved = serde_json::to_vec(&ui.player.peek().settings).unwrap();
    let roundtrip: Settings = serde_json::from_slice(&saved).unwrap();
    assert_eq!(roundtrip.pin_folders[0].members, [item().id]);
    assert!(roundtrip.pin_folders[0].name.contains('B'));
    click(&mut doc, ".sidebar-pins .pin-menu button");
    click(&mut doc, ".delete-pin-folder");
    assert!(doc.rect(".pin-folder").is_none());
    assert!(doc.rect(".sidebar-pin").is_some());
    assert_eq!(ui.player.peek().settings.music_pins, pins);
    doc.assert_tree_consistent();
}
