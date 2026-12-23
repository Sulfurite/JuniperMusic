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
            groups: vec![Group {
                tracks: songs(),
                ..Default::default()
            }],
        })),
    ));
    p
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
