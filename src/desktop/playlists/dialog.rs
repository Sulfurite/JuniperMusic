use super::*;

fn change(ui: Ui, edit: impl FnOnce(&mut Draft)) {
    ui.update(|player| {
        if let Some(draft) = player
            .playlists
            .draft
            .as_mut()
            .filter(|draft| !draft.saving)
        {
            edit(draft);
        }
    });
}

fn close(ui: Ui) {
    ui.update(|p| p.playlists.dismiss());
}

#[component]
pub(in crate::desktop) fn Dialog() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let lists = &player.playlists;
    let Some(draft) = &lists.draft else {
        return rsx! {};
    };
    let target = draft.target.as_ref().map_or("", |item| item.name.as_str());
    let (title, confirm) = match draft.step {
        Step::Choose => (t("Добавить в плейлист"), ""),
        Step::Recover => (t("Восстановить плейлист"), t("Восстановить")),
        Step::Create => (t("Создать плейлист"), t("Создать")),
        Step::Info => (t("Название и описание"), t("Сохранить")),
        Step::Remove => (t("Удалить из плейлиста?"), t("Удалить")),
        Step::Duplicates => (t("Дубликаты в плейлисте"), t("Удалить дубликаты")),
        Step::Duplicate => (t("Добавить повторно?"), t("Добавить повторно")),
        Step::Append => (t("Добавить в плейлист"), t("Повторить")),
    };
    let count = tn(draft.tracks.len() as u64, "{n} трек|{n} трека|{n} треков");
    let summary = if draft.tracks.len() == 1 {
        let song = &draft.tracks[0];
        format!("{} · {}", song.title, song.artist)
    } else {
        count
    };
    let recover = draft.step == Step::Recover;
    let choose = draft.step == Step::Choose || (recover && draft.target.is_none());
    let form = matches!(draft.step, Step::Create | Step::Info);
    let valid = draft.valid();
    let must_refresh = matches!(
        draft.error,
        Some(
            ApiError::PlaylistChanged | ApiError::PlaylistUnconfirmed | ApiError::PlaylistReadOnly
        )
    );
    rsx! {
        Modal { title, class: "playlist-modal", dismiss: move |_| close(ui),
            div { class: "playlist-dialog",
                if draft.saving {
                    super::super::controls::Loading { label: t("Сохраняем в Apple Music…"), inline: true }
                } else {
                    if choose {
                        if recover {
                            p { class: "subtle playlist-summary", {t("Здесь показаны ранее открытые плейлисты, которых сейчас нет в вашей медиатеке Apple Music.")} }
                        } else {
                            p { class: "subtle playlist-summary", "{summary}" }
                            button { class: "button playlist-new", onclick: move |_| change(ui, |d| d.step = Step::Create),
                                Glyph { name: "plus" } {t("Создать плейлист")}
                            }
                        }
                        if let Some(Ok(items)) = &lists.remote {
                            if items.is_empty() {
                                p { class: "subtle", if recover { {t("Нет сохранённых списков песен для восстановления.")} }
                                    else { {t("У вас пока нет плейлистов, которые можно редактировать.")} } }
                            } else {
                                Filter { value: draft.filter.clone(), label: t("Поиск по плейлистам") }
                                Destinations {}
                            }
                        } else if let Some(Err(error)) = lists.remote {
                            p { role: "alert", "{error.message()}" }
                            button { class: "button", onclick: move |_| ui.update(Player::load_destinations), {t("Повторить")} }
                        } else {
                            super::super::controls::Loading { label: t("Загружаем плейлисты…"), inline: true }
                        }
                    } else if form {
                        if draft.step == Step::Create && !draft.tracks.is_empty() {
                            p { class: "subtle playlist-summary", "{summary}" }
                        }
                        label { class: "playlist-field", {t("Название")}
                            input { class: "playlist-title", r#type: "text", value: "{draft.name}",
                                "aria-label": t("Название"), oninput: move |e| change(ui, |d| d.name = e.value()),
                                onkeydown: move |e| if e.key() == Key::Enter && valid {
                                    e.prevent_default();
                                    ui.update(Player::submit_playlist);
                                }
                            }
                        }
                        label { class: "playlist-field", {t("Описание")}
                            input { r#type: "text", value: "{draft.description}",
                                "aria-label": t("Описание"), oninput: move |e| change(ui, |d| d.description = e.value()) }
                        }
                        if draft.step == Step::Info && let Some(item) = &draft.target {
                            {
                                let playlist_id = item.id.clone();
                                let uploading = player.artwork_uploading.as_deref() == Some(playlist_id.as_str());
                                rsx! {
                                    button {
                                        class: "button playlist-cover-upload",
                                        disabled: uploading,
                                        onclick: move |_| super::super::controls::pick_and_upload_playlist_artwork(ui, playlist_id.clone()),
                                        Glyph { name: "image" }
                                        {if uploading { t("Загружаем обложку…") } else { t("Загрузить обложку…") }}
                                    }
                                }
                            }
                        }
                    } else if recover {
                        if let Some(item) = &draft.target {
                            p { class: "playlist-summary", strong { "{item.name}" } " · " {recovery_count(item)} }
                            p { {t("В Apple Music будет создан новый приватный плейлист с песнями в сохранённом порядке. Старая ссылка и подписчики не восстановятся.")} }
                        }
                    } else if draft.step == Step::Remove {
                        if draft.remove_count > 1 {
                            p { class: "playlist-summary",
                                {crate::i18n::tnf(
                                    draft.remove_count as u64,
                                    "Убрать {n} трек из «{}»? Песни останутся в медиатеке.|Убрать {n} трека из «{}»? Песни останутся в медиатеке.|Убрать {n} треков из «{}»? Песни останутся в медиатеке.",
                                    &[&target],
                                )}
                            }
                        } else {
                            p { class: "playlist-summary", {tf("Убрать «{}» из «{}»? Песня останется в медиатеке.", &[&draft.name, &target])} }
                        }
                    } else if draft.step == Step::Duplicates {
                        if let Some(report) = &draft.duplicates {
                            p { class: "playlist-summary",
                                {crate::i18n::tnf(
                                    report.duplicate_count() as u64,
                                    "Найден {n} дубликат в «{}». Первая копия каждой песни останется в плейлисте.|Найдено {n} дубликата в «{}». Первая копия каждой песни останется в плейлисте.|Найдено {n} дубликатов в «{}». Первая копия каждой песни останется в плейлисте.",
                                    &[&target],
                                )}
                            }
                            div { class: "duplicates-list",
                                for group in &report.groups {
                                    for entry in &group.duplicates {
                                        div { key: "{entry.index}-{entry.track.id}", class: "duplicate-row",
                                            Cover { art: entry.track.art.clone(), pixels: 96 }
                                            div { class: "duplicate-meta",
                                                span { class: "duplicate-title", "{entry.track.title}" }
                                                span { class: "duplicate-sub", "{entry.track.artist}" }
                                            }
                                            span { class: "duplicate-badge",
                                                "#{entry.index + 1}"
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    } else if draft.step == Step::Duplicate {
                        p { class: "playlist-summary", "{target}" }
                        p { {ApiError::PlaylistDuplicate.message()} }
                    } else {
                        p { class: "playlist-summary", "{target}" }
                    }
                    if let Some(error) = draft.error {
                        p { role: "alert", "{error.message()}" }
                    }
                    if !choose {
                        div { class: "modal-actions",
                            button { class: "button", onclick: move |_| close(ui), {t("Отмена")} }
                            if must_refresh {
                                button { class: "button primary", onclick: move |_| ui.update(|p| {
                                    p.playlists.dismiss();
                                    p.refresh();
                                }), {t("Обновить список")} }
                            } else {
                                button { class: "button primary playlist-submit", disabled: !valid, onclick: move |_| ui.update(Player::submit_playlist), "{confirm}" }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn Filter(value: String, label: &'static str) -> Element {
    let ui = use_context::<Ui>();
    rsx! {
        div { class: "native-field",
            Placeholder { text: label, shown: value.is_empty() }
            input { r#type: "text", value, "aria-label": label, oninput: move |e| change(ui, |d| d.filter = e.value()) }
        }
    }
}

fn recovery_count(item: &Collection) -> String {
    tn(
        u64::from(item.track_count.unwrap_or_default()),
        "{n} трек|{n} трека|{n} треков",
    )
}

#[component]
fn Destinations() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let (Some(Ok(items)), Some(draft)) = (&player.playlists.remote, &player.playlists.draft) else {
        return rsx! {};
    };
    let filter = draft.filter.trim().to_lowercase();
    let recover = draft.step == Step::Recover;
    let results = items
        .iter()
        .filter(|item| item.name.to_lowercase().contains(&filter))
        .collect::<Vec<_>>();
    rsx! {
        div { class: "playlist-list",
            if results.is_empty() { p { class: "subtle", {t("Ничего не найдено")} } }
            for item in results {
                button { key: "{item.id}", class: "playlist-choice", onclick: {
                    let target = item.clone();
                    move |_| ui.update(|p| {
                        if let Some(draft) = &mut p.playlists.draft && !draft.saving
                            && matches!(draft.step, Step::Choose | Step::Recover) {
                            draft.target = Some(target.clone());
                            if draft.step == Step::Choose {
                                draft.step = Step::Append;
                                p.submit_playlist();
                            }
                        }
                    })
                },
                    Cover { art: item.art.clone(), playlist: crate::desktop::media::playlist_art(item), pixels: 96 }
                    span { class: "playlist-song", "{item.name}" }
                    if recover {
                        span { class: "subtle", {recovery_count(item)} }
                        Glyph { name: "forward" }
                    } else { Glyph { name: "plus" } }
                }
            }
        }
    }
}
