// Apple Music music videos in the whole app: the song menu, the lookup answer, the video
// page and the in-app preview that pauses and resumes the music.
// Included into `stress::whole_app::music_video`.
use super::*;
use crate::model::Playback;

fn clip() -> Collection {
    let json = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/music_video/fixtures/song-with-video.json"));
    crate::catalog::music_videos_in(json, "us").remove(0)
}

fn click(doc: &mut Headless, selector: &str) {
    let rect = doc.rect(selector).unwrap_or_else(|| panic!("{selector} is missing"));
    doc.click(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0);
}

/// Opens the clip's page as the answer to a track-menu lookup does.
fn found(doc: &mut Headless, ui: Ui, in_app: bool) {
    doc.update(|| ui.update(|p| {
        let video = clip();
        p.open_collection(video.clone());
        p.start_clip(&video, in_app);
    }));
    feed(doc, ui);
}

#[test]
fn the_song_menu_looks_up_the_clip_in_apple_music() {
    let runtime = runtime();
    let _runtime = runtime.enter();
    // Tall enough for the first song row of the playlist.
    let (mut doc, ui) = open(1280, 1800);
    go(&mut doc, ui, Route::Collection("playlists"));
    click(&mut doc, ".track-menu > .icon-button");
    let items = doc.texts(".context-menu .menu-row > button");
    assert!(items.iter().any(|item| item == "Смотреть клип"), "{items:?}");
    assert!(!items.iter().any(|item| item.contains("YouTube")), "{items:?}");
    let rects = doc.rects(".context-menu .menu-row > button");
    let index = items.iter().position(|item| item == "Смотреть клип").unwrap();
    doc.click(rects[index].x + rects[index].width / 2.0, rects[index].y + rects[index].height / 2.0);
    let notice = doc.update(|| ui.player.peek().notice.map(|(text, _)| text));
    assert_eq!(notice, Some("Ищем клип в Apple Music…"));
    assert!(doc.text(".app").is_some_and(|text| !text.contains("YouTube")));
}

#[test]
fn a_found_clip_opens_its_page_and_the_answer_routes_it() {
    let runtime = runtime();
    let _runtime = runtime.enter();
    let (mut doc, ui) = open(1280, 800);
    doc.update(|| ui.update(|p| {
        p.find_clip(track(3, "Blinding Lights"));
        // A stale answer changes nothing.
        p.receive(Event::MusicVideo(p.video_lookup().wrapping_sub(1), Ok(Some(Box::new(clip())))));
        assert!(p.view != View::Collection);
        let lookup = p.video_lookup();
        p.receive(Event::MusicVideo(lookup, Ok(Some(Box::new(clip())))));
        assert!(p.view == View::Collection);
        assert_eq!(p.collection.as_ref().map(|item| item.id.as_str()), Some("1499429262"));
        // This Linux build cannot play the preview, so nothing pauses or starts.
        assert!(!p.video.was_waiting());
    }));
    feed(&mut doc, ui);
    assert_eq!(doc.text(".music-video h1").as_deref(), Some("Blinding Lights"));
    assert_eq!(doc.text("a.apple-music-link").as_deref(), Some("Открыть в Apple Music"));
    let page = doc.text(".music-video").unwrap();
    assert!(!page.contains("YouTube"), "{page}");
    if !crate::music_video::IN_APP_PREVIEW {
        assert!(doc.rect(".video-play").is_none());
        assert!(page.contains("В этой сборке клипы открываются в Apple Music."), "{page}");
    }
    doc.update(|| ui.update(|p| {
        let lookup = p.video_lookup();
        p.receive(Event::MusicVideo(lookup, Ok(None)));
        assert_eq!(p.notice.map(|(text, _)| text), Some("В Apple Music нет клипа к этой песне."));
    }));
}

#[test]
fn the_preview_waits_for_the_pause_and_gives_the_music_back() {
    let runtime = runtime();
    let _runtime = runtime.enter();
    let (mut doc, ui) = open(1280, 800);
    doc.update(|| ui.update(|p| p.state.status = Playback::Playing));
    found(&mut doc, ui, true);
    // The music has not confirmed its pause yet: the poster and «Остановить» stay.
    assert!(doc.update(|| ui.player.peek().video.was_waiting()));
    assert!(doc.rect(r#".video-stage[data-playing="false"] > .cover"#).is_some());
    assert!(doc.texts(".music-video .action-row > button").iter().any(|text| text.contains("Остановить")));
    doc.update(|| ui.update(|p| {
        p.state.status = Playback::Paused;
        assert!(p.poll_clip());
    }));
    assert!(doc.rect(r#".video-stage[data-playing="true"] > .clip-surface"#).is_some());
    // Leaving the page ends the preview.
    go(&mut doc, ui, Route::View(View::ForYou));
    doc.update(|| ui.update(|p| {
        assert!(p.poll_clip());
        assert!(!p.video.stop());
    }));
    // Music started elsewhere ends it as well.
    found(&mut doc, ui, true);
    doc.update(|| ui.update(|p| {
        assert!(!p.video.was_waiting(), "nothing was playing, so the preview starts at once");
        p.state.status = Playback::Playing;
        assert!(p.poll_clip());
        assert!(!p.video.stop());
    }));
    // Without in-app playback the page only links to Apple Music.
    found(&mut doc, ui, false);
    assert!(!doc.update(|| ui.player.peek().video.was_waiting()));
    assert!(doc.rect(".clip-surface").is_none());
    assert!(doc.rect("a.apple-music-link").is_some());
}
