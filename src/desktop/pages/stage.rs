//! Lyrics beside the page and over the whole window.

use super::*;

#[component]
pub(in crate::desktop) fn LyricsStage() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let _ = ui.queue.read();
    let player = ui.player.peek();
    let track = player.settings.queue.current.as_ref();
    let options = &player.settings.extensions.lyric_stage_options;
    let artwork = options.artwork == crate::model::LyricStageArtwork::Left;
    let candidate = track.filter(|t| artwork && player.settings.motion_artwork
        && super::super::motion_allowed(&player.settings) && player.has_catalog() && t.in_catalog());
    let key = candidate.map(|t| {
        let album = if t.album.is_empty() { &t.id } else { &t.album };
        format!("{}\0{}\0{}\0{}", t.store, t.artist, album, t.art.as_deref().unwrap_or_default())
    });
    let cached = key.as_ref().and_then(|key| player.stage_motion.iter().find(|(k, _)| k == key));
    let motion = cached.and_then(|(_, url)| url.clone());
    let request = key.zip(candidate).filter(|_| cached.is_none()).map(|(key, t)| (key, t.id.clone()));
    use_effect(use_reactive((&request,), move |(request,)| {
        ui.player.peek().send(crate::engine::Command::StageMotion(request));
    }));
    use_drop(move || {
        if let Ok(player) = ui.player.try_peek() {
            player.send(crate::engine::Command::StageMotion(None));
        }
    });
    let poster = options.artwork == crate::model::LyricStageArtwork::Poster;
    let controls = options.controls;
    use crate::model::LyricStageControls;
    let buttons = matches!(controls, LyricStageControls::Buttons | LyricStageControls::Both);
    let progress = matches!(controls, LyricStageControls::Progress | LyricStageControls::Both);
    let backdrop = StageBackdrop::of(&player);
    let has_backdrop = backdrop.is_some();
    // The song that plays after this one: radio picks its own, so it has none to show.
    let next = (options.up_next && player.radio.is_none())
        .then(|| player.settings.queue.upcoming.first())
        .flatten();
    let now = options.now_playing.then_some(track).flatten();
    rsx! {
        main { class: "lyrics-stage", "aria-label": t("Текст на весь экран"),
            "data-artwork": if artwork { "left" } else if poster { "poster" } else { "hidden" },
            "data-background": if has_backdrop { "artwork" } else { "theme" },
            "data-controls": match controls {
                LyricStageControls::Both => "both",
                LyricStageControls::Buttons => "buttons",
                LyricStageControls::Progress => "progress",
                LyricStageControls::Hidden => "hidden",
            },
            "data-next": next.is_some().to_string(),
            if let Some(backdrop) = backdrop {
                super::super::lyric_sync::LyricsBackdrop { mode: backdrop.mode, art: track.and_then(|track| crate::covers::artwork(&player.settings, track)),
                    artist: backdrop.artist, animated: backdrop.animated, blur: backdrop.blur, fps: backdrop.fps,
                    words_left:crate::art::words_left(options.artwork),
                    grain: backdrop.grain, poster: poster.then(|| track.and_then(|track| crate::covers::artwork(&player.settings, track))).flatten() }
            }
            // Over the artwork background the shader draws the poster; over the theme's colour
            // it is a picture whose edge a gradient fades into that colour.
            if poster && !has_backdrop {
                div { class: "lyrics-stage-poster", "aria-hidden": "true",
                    Cover { art: track.and_then(|track| crate::covers::artwork(&player.settings, track)), pixels: 1200, eager: true }
                    div { class: "lyrics-stage-poster-fade" }
                }
            }
            super::super::controls::WindowDrag { class: "lyrics-window-drag" }
            if artwork {
                div { class: "lyrics-stage-cover",
                    div { class: "lyrics-stage-stack",
                        Cover { art: track.and_then(|track| crate::covers::artwork(&player.settings, track)), pixels: 720, eager: true, motion, large_motion: true }
                        if buttons { super::super::controls::PlayerControls {} }
                    }
                }
            }
            section { class: "lyrics-stage-lines", LyricsPanel { stage: true } }
            if now.is_some() || (!artwork && buttons) || progress {
                div { class: "lyrics-stage-now",
                    if let Some(track) = now {
                        div { class: "lyrics-stage-head",
                            div { class: "lyrics-stage-title",
                                h1 { title: "{track.title}", "{track.title}" }
                                p { class: "subtle", title: "{track.artist}", "{track.artist}"
                                    super::super::release_date::ReleaseDate { placement: super::super::release_date::Placement::Lyrics }
                                }
                            }
                            div { class: "lyrics-stage-quick",
                                super::super::controls::FavoriteButton { class: "stage-favorite",
                                    target: crate::catalog::FavoriteTarget::Song(track.clone()) }
                                super::super::controls::Volume {}
                            }
                        }
                    }
                    if progress {
                        super::super::controls::NowProgress { stage: true }
                    }
                    if !artwork && buttons {
                        // Without the artwork column, the controls sit under the title.
                        super::super::controls::PlayerControls {}
                    }
                }
            }
            if let Some(next) = next {
                div { class: "lyrics-stage-next-strip",
                    button { class: "lyrics-stage-next", "aria-label": tf("Далее — {}. Включить", &[&next.title]),
                        onclick: move |_| ui.update(|player| player.next(false)),
                        Cover { art: crate::covers::artwork(&player.settings, next), pixels: 96, class: "lyrics-stage-next-art" }
                        div { class: "lyrics-stage-next-copy",
                            span { class: "lyrics-stage-next-label", {t("Далее")} }
                            strong { title: "{next.title}", "{next.title}" }
                            span { class: "lyrics-stage-next-artist", title: "{next.artist}", "{next.artist}" }
                        }
                    }
                }
            }
        }
    }
}

/// The blurred artwork behind the whole full-screen lyrics, when it has one.
pub(super) struct StageBackdrop {
    mode: crate::model::LyricsBackground,
    artist: Option<String>,
    animated: bool,
    blur: f64,
    fps: u8,
    grain: bool,
}

impl StageBackdrop {
    fn of(player: &Player) -> Option<Self> {
        use crate::model::{LyricStageBackground, LyricsBackground};
        let settings = &player.settings;
        if settings.extensions.lyric_stage_options.background != LyricStageBackground::Artwork {
            return None;
        }
        let animate = super::super::motion_allowed(settings);
        let grain = settings.extensions.lyric_stage_options.grain;
        if settings.extensions.lyrics_style != LyricsStyle::Spicy {
            return Some(Self { mode: LyricsBackground::Dynamic, artist: None, animated: animate, blur: 0.0, fps: 30, grain });
        }
        // Spicy Lyrics keeps its own choice of background, now under the whole stage.
        let spicy = &settings.extensions.spicy_lyrics;
        // Only the artwork modes are painted by the native backdrop (and with it the poster);
        // the cover colours and «none» leave the stage to CSS, where the poster is a picture.
        if !spicy.artwork_background
            || !matches!(spicy.background, LyricsBackground::Dynamic | LyricsBackground::Artist | LyricsBackground::Cover)
        {
            return None;
        }
        let track = settings.queue.current.as_ref();
        let artist = track.and_then(|track| {
            player
                .collection
                .as_ref()
                .filter(|item| item.kind == "artists" && item.name.eq_ignore_ascii_case(&track.artist))
                .and_then(|item| item.art.clone())
        });
        Some(Self {
            mode: spicy.background,
            artist,
            animated: animate && spicy.animate_background,
            blur: spicy.background_blur.clamp(0.0, 67.0),
            fps: spicy.frame_rate,
            grain,
        })
    }
}

#[component]
pub(super) fn LyricsPanel(#[props(default)] stage: bool) -> Element {
    use super::super::lyric_sync::{
        Attribution, LineOptions, LyricsBackdrop, SCROLL_ID, SharedLyrics, TimedLines,
        static_lyrics,
    };
    use crate::model::{LyricsBackground, LyricsRomanization};

    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let lyric_version = use_memo(move || {
        let _ = ui.playback.read();
        let player = ui.player.peek();
        (player.lyrics_id, player.lyrics.as_ref().map(Result::is_ok))
    });
    let (version, _) = lyric_version();
    let player = ui.player.peek();
    let track = player.settings.queue.current.clone();
    let stage_icon = if stage { "collapse" } else { "expand" };
    let stage_label = if stage {
        t("Вернуть боковую панель")
    } else {
        t("Развернуть текст песни")
    };
    let size = player.settings.lyrics_size;
    let spicy = player.settings.extensions.lyrics_style == LyricsStyle::Spicy;
    let options_label = if spicy {
        t("Настройки Spicy Lyrics")
    } else {
        t("Настройки текста на весь экран")
    };
    let options = &player.settings.extensions.spicy_lyrics;
    let options_open = player.lyrics_options;
    let seekable = player.playable() && track.as_ref().is_some_and(Track::playable);
    let timed = player.lyrics.as_ref().is_some_and(|result| {
        matches!(
            result.as_deref().map(|lyrics| &lyrics.content),
            Ok(LyricsContent::Timed(_))
        )
    });
    let track_offset = track
        .as_ref()
        .and_then(|track| options.track_offsets.get(&format!("{}/{}", track.store, track.id)))
        .copied()
        .unwrap_or_default()
        .clamp(-5000, 5000);
    let animate = super::super::motion_allowed(&player.settings);
    let background = if spicy && options.artwork_background {
        options.background
    } else {
        LyricsBackground::None
    };
    let art = track.as_ref().and_then(|track| crate::covers::artwork(&player.settings, track));
    let artist = track.as_ref().and_then(|track| {
        player
            .collection
            .as_ref()
            .filter(|item| item.kind == "artists" && item.name.eq_ignore_ascii_case(&track.artist))
            .and_then(|item| item.art.clone())
    });
    let line_options = LineOptions {
        seekable,
        spicy,
        offset: i64::from(player.settings.lyrics_offset_ms) + i64::from(track_offset),
        duration: player.duration(),
        romanization: if options.romanization {
            options.romanization_display
        } else {
            LyricsRomanization::Off
        },
        translation: options.translation,
        renderer: options.renderer,
        animate,
        early_scroll: options.early_scroll,
        highlight_on_hover: options.highlight_on_hover,
        frame_rate: options.frame_rate,
        simple: options.simple,
        minimal: stage && spicy && options.minimal,
        blur: !stage || player.settings.extensions.lyric_stage_options.blur_lines,
        font_size: if stage {
            (size * if spicy { 1.65 } else { 1.38 }).clamp(21.0, 56.0)
        } else {
            size
        },
    };
    rsx! {
        // The stage draws its background under the whole window (`LyricsStage`).
        if spicy && !stage {
            LyricsBackdrop { mode: background, art, artist, animated: animate && options.animate_background,
                blur: options.background_blur.clamp(0.0, 67.0), fps: options.frame_rate }
        }
        header { class: if stage { "lyrics-stage-actions" } else { "lyrics-head" },
          if !stage {
            if let Some(track) = track.as_ref() {
                Cover { art: crate::covers::artwork(&player.settings, track), pixels: 96, class: "lyric-art" }
                div { class: "lyrics-track",
                    h2 { title: "{track.title}", "{track.title}" }
                    if player.has_catalog() && !track.artist.trim().is_empty() {
                        button { class: "artist-link", title: tf("Открыть артиста — {}", &[&track.artist]),
                            onclick: {
                                let track = track.clone();
                                move |_| ui.update(|p| p.open_artist_for(&track))
                            }, "{track.artist}" }
                    } else { span { "{track.artist}" } }
                }
            } else {
                h2 { {t("Текст песни")} }
            }
          }
            div { class: "lyrics-actions",
                ContextMenu { label: t("Свои тексты TTML"),
                    if let Some(song) = track.as_ref() {
                        OwnLyricsMenu { entry: custom::Entry::song(song), generation: player.generation,
                            once: player.ttml_once.is_some(), busy: player.ttml_busy }
                    }
                    button { disabled: player.ttml_busy, onclick: move |_| manage_ttml(ui, None), {t("Сохранённые TTML…")} }
                }
                if spicy || stage {
                    // The settings open in a window of their own, by category.
                    div { class: "lyrics-options", "data-open": options_open.to_string(),
                        IconButton { icon: "settings", label: options_label, active: options_open,
                            action: move |_| ui.update(|p| p.lyrics_options = true)
                        }
                    }
                }
                if player.settings.extensions.lyric_stage {
                    IconButton { icon: stage_icon, label: stage_label,
                        action: move |_| ui.update(|p| p.lyrics_stage = !p.lyrics_stage)
                    }
                }
                IconButton { icon: "close", label: t("Закрыть текст песни"), action: move |_| ui.update(Player::toggle_lyrics) }
            }
        }
        div { id: SCROLL_ID, class: "lyric-scroll", "data-timed": timed.to_string(), tabindex: "0", "aria-label": t("Строки песни"),
          "data-fade-edges": (stage && timed).then_some("true"),
          if track.is_none() {
            p { class: "empty", {t("Выберите песню.")} }
          } else {
            match &player.lyrics {
                None => rsx! { Loading { label: t("Загружаем текст…") } },
                Some(Err(error)) => rsx! {
                    p { class: "empty", "{error.label()}" }
                    button { class: "button", onclick: move |_| ui.update(Player::refresh_lyrics), {t("Повторить")} }
                },
                Some(Ok(lyrics)) => rsx! {
                    match &lyrics.content {
                        LyricsContent::Plain(text) => static_lyrics(text, size, None, None, line_options),
                        LyricsContent::Static(lines) => rsx! {
                            for (index, line) in lines.iter().enumerate() {
                                div { key: "{index}", class: "lyric-static-row",
                                    {static_lyrics(&line.text, size, line.romanized.as_deref(), line.translated.as_deref(), line_options)}
                                }
                            }
                        },
                        LyricsContent::Instrumental => rsx! { p { class: "empty", {t("Инструментальный трек")} } },
                        LyricsContent::Timed(_) => rsx! {
                            TimedLines { key: "{version}", lyrics: SharedLyrics(lyrics.clone()),
                            size, hide_past: stage && spicy && options.minimal,
                                options: line_options,
                            },
                        },
                    }
                    Attribution { lyrics: SharedLyrics(lyrics.clone()) }
                },
            }
          }
        }
    }
}

use crate::lyrics::custom;

#[component]
fn OwnLyricsMenu(entry: custom::Entry, generation: u64, once: bool, busy: bool) -> Element {
    let ui = use_context::<Ui>();
    rsx! {
        for (keep, label) in [(true, t("Загрузить TTML и сохранить для этой песни")),
                              (false, t("Загрузить TTML только на это прослушивание"))] {
            {
                let entry = entry.clone();
                rsx! {
                    button { disabled: busy, onclick: move |_| choose_ttml(ui, entry.clone(), generation, keep), "{label}" }
                }
            }
        }
        if once {
            button { onclick: move |_| ui.update(|p| {
                p.ttml_once = None;
                p.refresh_lyrics();
            }), {t("Убрать временный текст")} }
        }
    }
}

fn choose_ttml(ui: Ui, entry: custom::Entry, generation: u64, keep: bool) {
    if ui.player.peek().ttml_busy { return; }
    ui.update(|p| p.ttml_busy = true);
    let title = t("Выбрать файл TTML");
    dioxus::core::spawn_forever(async move {
        let choice = crate::file_dialog::modal(move || crate::file_dialog::pick_ttml_file(title)).await;
        let result = match choice {
            Ok(Some(path)) => {
                let song = entry.clone();
                tokio::task::spawn_blocking(move || custom::import(&path, keep.then_some(&song)))
                    .await.map_err(std::io::Error::other).and_then(|r| r).map(Some)
            }
            Ok(None) => Ok(None),
            Err(error) => Err(error),
        };
        ui.update(|p| {
            p.ttml_busy = false;
            match result {
                Ok(Some(lyrics)) => p.apply_ttml(&entry, generation, lyrics, keep),
                Ok(None) => {}
                Err(_) => p.notice(t("Не удалось загрузить TTML. Проверьте формат, доступ и размер до 2 МБ.")),
            }
        });
    });
}

fn manage_ttml(ui: Ui, remove: Option<Vec<custom::Entry>>) {
    if ui.player.peek().ttml_busy { return; }
    ui.update(|p| p.ttml_busy = true);
    let opening = remove.is_none();
    dioxus::core::spawn_forever(async move {
        let result = tokio::task::spawn_blocking(move || {
            let mut failed = false;
            let mut removed = Vec::new();
            for entry in remove.unwrap_or_default() {
                if custom::forget(&entry).is_ok() { removed.push(entry); }
                else { failed = true; }
            }
            (custom::list(), removed, failed)
        }).await;
        ui.update(|p| {
            p.ttml_busy = false;
            let Ok((list, removed, failed)) = result else {
                p.notice(t("Не удалось обновить сохранённые TTML."));
                return;
            };
            let mut reload = false;
            for entry in removed {
                reload |= p.settings.queue.current.as_ref().is_some_and(|t| t.id == entry.id && t.store == entry.store);
                p.lyrics_cache.remove(&(entry.id, entry.store));
            }
            if reload { p.refresh_lyrics(); }
            if failed || list.is_err() { p.notice(t("Не удалось обновить сохранённые TTML.")); }
            if opening || p.ttml_manager.is_some() { p.ttml_manager = list.ok(); }
        });
    });
}

#[component]
pub(in crate::desktop) fn KeptLyrics() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let Some(entries) = &player.ttml_manager else { return rsx! {}; };
    let mut confirm = use_signal(|| false);
    let busy = player.ttml_busy;
    rsx! {
        Modal { class: "ttml-modal", title: t("Сохранённые TTML").to_owned(), dismiss: move |_| ui.update(|p| p.ttml_manager = None),
            if entries.is_empty() {
                p { class: "subtle", {t("Здесь пока пусто.")} }
            } else {
                div { class: "kept-lyrics",
                    for entry in entries.iter().cloned() {
                        div { key: "{entry.store}-{entry.id}", class: "kept-lyrics-row",
                            span { title: "{entry.name}", "{entry.name}" }
                            button { class: "icon-button kept-play", disabled: busy || confirm(),
                                title: t("Воспроизвести"), "aria-label": t("Воспроизвести"),
                                onclick: {
                                    let song = entry.clone();
                                    move |_| ui.update(|p| {
                                        let q = &p.settings.queue;
                                        let track = q.current.iter().chain(&q.upcoming).chain(q.recent())
                                            .chain(p.offline.entries.iter().map(|e| &e.track))
                                            .find(|t| t.id == song.id && t.store == song.store)
                                            .cloned().unwrap_or_else(|| {
                                                let (artist, title) = song.name.split_once(" — ").unwrap_or(("", &song.name));
                                                Track { id: song.id.clone(), store: song.store.clone(),
                                                    artist: artist.into(), title: title.into(), ..Track::default() }
                                            });
                                        if p.playable() && track.playable() { p.ttml_manager = None; }
                                        p.play(track);
                                    })
                                },
                                Glyph { name: "play" }
                            }
                            button { class: "icon-button kept-remove", disabled: busy || confirm(),
                                title: t("Удалить"), "aria-label": t("Удалить"),
                                onclick: move |_| manage_ttml(ui, Some(vec![entry.clone()])), Glyph { name: "close" } }
                        }
                    }
                }
                if confirm() {
                    p { {t("Удалить все сохранённые тексты TTML?")} }
                    div { class: "modal-actions",
                        button { class: "button", onclick: move |_| confirm.set(false), {t("Отмена")} }
                        button { class: "button primary", disabled: busy, onclick: move |_| {
                            let entries = ui.player.peek().ttml_manager.clone();
                            confirm.set(false);
                            manage_ttml(ui, entries);
                        }, {t("Удалить все")} }
                    }
                } else {
                    button { class: "button", disabled: busy, onclick: move |_| confirm.set(true), {t("Удалить все")} }
                }
            }
        }
    }
}
