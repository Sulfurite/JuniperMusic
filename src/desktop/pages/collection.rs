//! Album and playlist pages: the header, credits and release details.

use super::*;

pub(in crate::desktop) fn localized_release_date(raw: &str) -> Option<String> {
    let mut parts = raw.split('-');
    let year = parts.next()?.parse::<i32>().ok()?;
    if !(1..=9999).contains(&year) {
        return None;
    }
    let Some(month) = parts.next() else {
        return Some(year.to_string());
    };
    let month = time::Month::try_from(month.parse::<u8>().ok()?).ok()?;
    let Some(day) = parts.next() else {
        return Some(crate::i18n::month_year(u8::from(month), year));
    };
    if parts.next().is_some() {
        return None;
    }
    let date = time::Date::from_calendar_date(year, month, day.parse().ok()?).ok()?;
    Some(crate::i18n::date(date.day(), u8::from(month), year))
}

/// A shelf title for display: the app's own titles translated, Apple Music's as they are.
pub(in crate::desktop) fn shelf_title(title: &str) -> String {
    match title.strip_prefix(crate::catalog::MORE_BY) {
        Some(artist) => tf("Ещё от {}", &[&artist]),
        None => tr(title).to_owned(),
    }
}

pub(super) fn track_count_text(count: u32) -> String {
    tn(u64::from(count), "{n} трек|{n} трека|{n} треков")
}

#[component]
pub(super) fn CollectionHeader(item: Collection, tracks: Vec<Track>) -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let playable = player.playable() && !tracks.is_empty();
    let shuffle_tracks = tracks.clone();
    let shuffle = Callback::new(move |_event: MouseEvent| {
        ui.update(|p| p.play_collection(shuffle_tracks.clone(), true));
    });
    let description = [item.genre.as_str(), item.year.as_str()]
        .into_iter()
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    let manual = item.kind.ends_with("albums").then(|| tracks.iter()
        .find_map(|track| crate::covers::manual(&player.settings, track))).flatten();
    let motion = (manual.is_none() && player.settings.motion_artwork && super::super::motion_allowed(&player.settings))
        .then(|| item.motion_square.clone())
        .flatten();
    let album = item.kind.ends_with("albums");
    let playlist = item.kind.ends_with("playlists");
    let editable = item.kind == "library-playlists" && item.can_edit;
    let saving = player.playlists.moving();
    let uploading_art = player.artwork_uploading.as_deref() == Some(item.id.as_str());
    let share = item.url.as_deref().and_then(public_music_url);
    let favorite_target = FavoriteTarget::Collection(Box::new(item.clone()));
    let add_to = item.clone();
    let edit = item.clone();
    let art_playlist_id = item.id.clone();
    rsx! {
        header { class: "collection-hero album-hero", class: if playlist { "playlist-hero" },
            if let Some(art) = manual.map(|c| c.local.clone()).or_else(|| item.art.clone()) {
                // A click shows the cover large.
                button { class: "cover-zoom", "aria-label": t("Увеличить обложку"), title: t("Увеличить обложку"),
                    onclick: {
                        let zoomed = (art.clone(), motion.clone());
                        move |_| ui.update(|p| p.zoomed_cover = Some(zoomed.clone()))
                    },
                    Cover { art: Some(art.clone()), playlist: playlist_art(&item), motion: motion.clone(), pixels: 720, class: "album-art", eager: true }
                }
            } else {
                Cover { art: item.art.clone(), playlist: playlist_art(&item), motion, pixels: 720, class: "album-art", eager: true }
            }
            div { class: "collection-copy",
                if playlist { div { class: "playlist-spacer" } }
                h1 { class: "collection-name",
                    span { "{item.name}" }
                    if item.explicit { ExplicitBadge {} }
                }
                AlbumCredits { item: item.clone() }
                if !description.is_empty() { p { class: "subtle", "{description}" } }
                if playlist { div { class: "playlist-spacer" } }
                div { class: "action-row", class: if album || playlist { "album-actions" },
                    if album || playlist {
                        IconButton { class: "album-shuffle", icon: "shuffle", label: if album { t("Перемешать альбом") } else { t("Перемешать") }, disabled: !playable,
                            action: shuffle,
                        }
                    }
                    button { class: "button collection-play", disabled: !playable, "aria-label": t("Воспроизвести"),
                        onclick: move |_| ui.update(|p| p.play_collection(tracks.clone(), false)),
                        Glyph { name: "play" } span { {t("Воспроизвести")} }
                    }
                    if !album && !playlist {
                        button { class: "button", disabled: !playable,
                            onclick: move |event| shuffle.call(event),
                            Glyph { name: "shuffle" } {t("Случайно")}
                        }
                    }
                    div { class: "collection-links",
                        if editable {
                            IconButton { class: "playlist-add", icon: "plus", busy: saving, disabled: saving,
                                label: if saving { t("Сохраняем в Apple Music…") } else { t("Добавить песни") },
                                action: move |_| super::super::search::add_songs(ui, add_to.clone()) }
                            IconButton { class: "playlist-duplicates", icon: "duplicates", label: t("Найти дубликаты"),
                                disabled: saving || tracks.is_empty(),
                                action: move |_| ui.update(Player::find_playlist_duplicates) }
                            IconButton { class: "playlist-artwork", icon: "image", busy: uploading_art,
                                disabled: saving || uploading_art,
                                label: t("Загрузить обложку…"),
                                action: move |_| super::super::controls::pick_and_upload_playlist_artwork(ui, art_playlist_id.clone()) }
                            IconButton { class: "playlist-info", icon: "pencil", label: t("Название и описание"), disabled: saving,
                                action: move |_| ui.update(|p| p.edit_playlist_info(&edit)) }
                        }
                        if !editable && favorite_target.library_key().is_some() && !(playlist && player.in_library(&favorite_target)) {
                            super::super::controls::LibraryButton { class: "collection-library", target: favorite_target.clone() }
                        }
                        if !editable && favorite_target.key().is_some() {
                            super::super::controls::FavoriteButton { class: "collection-favorite", target: favorite_target.clone() }
                        }
                        if (album || playlist) && playable {
                            IconButton {
                                class: "collection-download",
                                icon: "download",
                                label: t("Скачать для оффлайна"),
                                action: {
                                    let dl_tracks = tracks.clone();
                                    let source=item.clone();
                                    move |_| ui.update(|p| p.download_group(&source,dl_tracks.clone()))
                                },
                            }
                        }
                        if let Some(url) = share {
                            IconButton { icon: "share", label: t("Поделиться: скопировать ссылку"),
                                action: move |_| copy_music_link(ui, url.clone()) }
                        }
                        ContextMenu { label: t("Действия с подборкой"),
                            CollectionMenu { item: item.clone() }
                        }
                    }
                }
            }
        }
        if item.kind == "library-playlists" {
            if let Some(description) = item.editorial_summary.as_deref().filter(|s| !s.is_empty()) {
                p { class: "playlist-summary subtle", "{description}" }
            }
            if editable && !playable {
                p { class: "subtle", {t("В этом плейлисте пока нет доступных песен.")} }
            }
        }
    }
}

#[component]
pub(super) fn AlbumCredits(item: Collection) -> Element {
    let ui = use_context::<Ui>();
    let menu = super::super::controls::use_menu_scope();
    let mut credits = item.artist_credits.clone();
    if credits.is_empty()
        && let Some(id) = &item.artist_id
    {
        credits.push(crate::catalog::ArtistCredit {
            id: id.clone(),
            name: item.artist.clone(),
        });
    }
    rsx! {
        if credits.is_empty() {
            if !item.artist.is_empty() { p { class: "subtle", "{item.artist}" } }
        } else {
            div { class: "album-credits", onmousedown: menu.on_context_down(ui), oncontextmenu: menu.on_context(ui),
                for (index, credit) in credits.iter().enumerate() {
                    span { key: "{credit.id}", class: "credit",
                        if index > 0 { span { " & " } }
                        button { class: "collection-artist",
                            onclick: {
                                let artist = credited_artist(&item, &credit.id, &credit.name);
                                move |_| ui.update(|p| p.open_collection(artist.clone()))
                            }, "{credit.name}"
                        }
                    }
                }
                if credits.len() > 1 {
                    ContextMenu { scope: menu, label: t("Выбрать артиста"), class: "credit-menu",
                        for credit in &credits {
                            button { key: "{credit.id}",
                                onclick: {
                                    let artist = credited_artist(&item, &credit.id, &credit.name);
                                    move |_| ui.update(|p| p.open_collection(artist.clone()))
                                }, "{credit.name}"
                            }
                        }
                    }
                }
            }
        }
    }
}

pub(super) fn credited_artist(album: &Collection, id: &str, name: &str) -> Collection {
    Collection {
        id: id.to_owned(),
        kind: "artists".to_owned(),
        name: name.to_owned(),
        art: None,
        portrait_art: None,
        motion_square: None,
        motion_tall: None,
        motion_wide: None,
        name_logo: None,
        artist_credits: Vec::new(),
        ..album.clone()
    }
}

pub(super) fn has_info(item: &Collection) -> bool {
    item.biography.is_some()
        || item.origin.is_some()
        || item.born_or_formed.is_some()
        || !item.genre.is_empty()
}

#[component]
pub(in crate::desktop) fn ZoomedCover(art: String, motion: Option<String>) -> Element {
    let ui = use_context::<Ui>();
    let close = move |_| ui.update(|p| p.zoomed_cover = None);
    rsx! {
        div { class: "modal-shade cover-zoom-shade", role: "dialog", "aria-modal": "true",
            "aria-label": t("Увеличить обложку"),
            onclick: close,
            div { class: "cover-zoomed", onclick: move |event| event.stop_propagation(),
                Cover { art: Some(art), motion, pixels: 1600, class: "cover-large", eager: true, large_motion: true }
            }
        }
    }
}
