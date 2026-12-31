//! Edit Song Info modal dialog for cloud library tracks.

use super::{
    Modal, Ui,
    controls::Glyph,
    media::Cover,
    player::Player,
};
use crate::{
    catalog::SongInfoEdit,
    i18n::t,
};
use dioxus::prelude::*;

#[derive(Clone, Default)]
pub(super) struct SongInfoDraft {
    pub edit: SongInfoEdit,
    pub year_text: String,
    pub track_num_text: String,
    pub track_count_text: String,
    pub disc_num_text: String,
    pub disc_count_text: String,
    pub pending_artwork: Option<Vec<u8>>,
    pub cover_url: String,
    pub saving: bool,
    pub error: Option<&'static str>,
}

impl SongInfoDraft {
    pub(super) fn from_edit(edit: SongInfoEdit) -> Self {
        Self {
            year_text: edit.year.map_or_else(String::new, |v| v.to_string()),
            track_num_text: edit.track_number.map_or_else(String::new, |v| v.to_string()),
            track_count_text: edit.track_count.map_or_else(String::new, |v| v.to_string()),
            disc_num_text: edit.disc_number.map_or_else(String::new, |v| v.to_string()),
            disc_count_text: edit.disc_count.map_or_else(String::new, |v| v.to_string()),
            edit,
            pending_artwork: None,
            cover_url: String::new(),
            saving: false,
            error: None,
        }
    }

    pub(super) fn valid(&self) -> bool {
        !self.saving && !self.edit.title.trim().is_empty()
    }

    pub(super) fn finalized(&self) -> SongInfoEdit {
        let mut out = self.edit.clone();
        out.year = self.year_text.trim().parse::<u16>().ok();
        out.track_number = self.track_num_text.trim().parse::<u16>().ok();
        out.track_count = self.track_count_text.trim().parse::<u16>().ok();
        out.disc_number = self.disc_num_text.trim().parse::<u16>().ok();
        out.disc_count = self.disc_count_text.trim().parse::<u16>().ok();
        out
    }
}

fn update_draft(ui: Ui, f: impl FnOnce(&mut SongInfoDraft)) {
    ui.update(|player| {
        if let Some(draft) = player.song_info_draft.as_mut().filter(|d| !d.saving) {
            f(draft);
        }
    });
}

#[component]
pub(super) fn SongInfoDialog() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let Some(draft) = player.song_info_draft.clone() else {
        return rsx! {};
    };
    let valid = draft.valid();
    let album_key = crate::covers::key(&draft.edit.artist, &draft.edit.album);
    let reset_key = album_key.clone();
    let manual = player.settings.album_covers.get(&album_key);
    let art = manual.map(|c| c.local.clone()).or_else(|| draft.edit.custom_art.clone());
    let has_new_art = draft.pending_artwork.is_some();
    rsx! {
        Modal {
            title: t("Сведения о песне"),
            class: "song-info-modal",
            dismiss: move |_| ui.update(|p| {
                if p.song_info_draft.as_ref().is_some_and(|d| !d.saving) {
                    p.song_info_draft = None;
                }
            }),
            div { class: "song-info-dialog",
                if draft.saving {
                    super::controls::Loading { label: t("Сохраняем сведения о песне…"), inline: true }
                } else {
                    div { class: "song-info-top",
                        Cover { art, pixels: 128, class: "song-info-cover" }
                        div { class: "song-info-art-actions",
                            button {
                                class: "button",
                                onclick: move |_| {
                                    let title = t("Выберите обложку песни").to_owned();
                                    spawn(async move {
                                        let picked = crate::file_dialog::modal(move || {
                                            crate::file_dialog::pick_image_file(&title)
                                        })
                                        .await
                                        .ok()
                                        .flatten();
                                        let Some(path) = picked else { return };
                                        if let Ok(Ok(bytes)) = tokio::task::spawn_blocking(move || std::fs::read(&path)).await {
                                            update_draft(ui, |d| d.pending_artwork = Some(bytes));
                                        }
                                    });
                                },
                                Glyph { name: "image" }
                                {t("Выбрать обложку…")}
                            }
                            if has_new_art {
                                span { class: "subtle", {t("Новая обложка выбрана")} }
                            }
                        }
                    }
                    if draft.edit.track_id.starts_with("i.") && !draft.edit.album.trim().is_empty() {
                        label { class: "playlist-field", {t("Обложка альбома по ссылке")}
                            input { r#type: "text", value: "{draft.cover_url}", placeholder: "https://…",
                                oninput: move |e| update_draft(ui, |d| d.cover_url = e.value()) }
                        }
                        div { class: "modal-actions",
                            button { class: "button", disabled: draft.cover_url.trim().is_empty(),
                                onclick: {
                                    let key = album_key.clone();
                                    let raw = draft.cover_url.clone();
                                    move |_| {
                                        let (key, raw) = (key.clone(), raw.clone());
                                        update_draft(ui, |d| { d.saving = true; d.error = None; });
                                        spawn(async move {
                                            let result = crate::covers::import(&raw).await;
                                            ui.update(|p| {
                                                let Some(d) = p.song_info_draft.as_mut() else { return };
                                                d.saving = false;
                                                if let Some(cover) = result {
                                                    d.cover_url.clear();
                                                    p.settings.album_covers.insert(key, cover);
                                                    p.changed();
                                                    p.refresh_cover_tone();
                                                } else {
                                                    d.error = Some(t("Не удалось загрузить обложку. Укажите публичную HTTPS-ссылку на изображение или страницу альбома."));
                                                }
                                            });
                                        });
                                    }
                                },
                                {t("Применить к альбому")}
                            }
                            if manual.is_some() {
                                button { class: "button", onclick: move |_| ui.update(|p| {
                                    p.settings.album_covers.remove(&reset_key);
                                    p.changed();
                                    p.refresh_cover_tone();
                                }), {t("Сбросить обложку альбома")} }
                            }
                        }
                    }
                    div { class: "song-info-grid",
                        label { class: "playlist-field", {t("Название")}
                            input {
                                class: "song-info-title",
                                r#type: "text",
                                value: "{draft.edit.title}",
                                oninput: move |e| update_draft(ui, |d| d.edit.title = e.value()),
                            }
                        }
                        label { class: "playlist-field", {t("Артист")}
                            input {
                                r#type: "text",
                                value: "{draft.edit.artist}",
                                oninput: move |e| update_draft(ui, |d| d.edit.artist = e.value()),
                            }
                        }
                        label { class: "playlist-field", {t("Альбом")}
                            input {
                                r#type: "text",
                                value: "{draft.edit.album}",
                                oninput: move |e| update_draft(ui, |d| d.edit.album = e.value()),
                            }
                        }
                        label { class: "playlist-field", {t("Исполнитель альбома")}
                            input {
                                r#type: "text",
                                value: "{draft.edit.album_artist}",
                                oninput: move |e| update_draft(ui, |d| d.edit.album_artist = e.value()),
                            }
                        }
                        label { class: "playlist-field", {t("Жанр")}
                            input {
                                r#type: "text",
                                value: "{draft.edit.genre}",
                                oninput: move |e| update_draft(ui, |d| d.edit.genre = e.value()),
                            }
                        }
                        label { class: "playlist-field", {t("Год")}
                            input {
                                r#type: "text",
                                value: "{draft.year_text}",
                                oninput: move |e| update_draft(ui, |d| d.year_text = e.value()),
                            }
                        }
                        label { class: "playlist-field", {t("Композитор")}
                            input {
                                r#type: "text",
                                value: "{draft.edit.composer}",
                                oninput: move |e| update_draft(ui, |d| d.edit.composer = e.value()),
                            }
                        }
                        label { class: "playlist-field", {t("Комментарий")}
                            input {
                                r#type: "text",
                                value: "{draft.edit.comment}",
                                oninput: move |e| update_draft(ui, |d| d.edit.comment = e.value()),
                            }
                        }
                        div { class: "song-info-numbers",
                            label { class: "playlist-field", {t("Номер трека")}
                                input {
                                    r#type: "text",
                                    value: "{draft.track_num_text}",
                                    oninput: move |e| update_draft(ui, |d| d.track_num_text = e.value()),
                                }
                            }
                            label { class: "playlist-field", {t("Из")}
                                input {
                                    r#type: "text",
                                    value: "{draft.track_count_text}",
                                    oninput: move |e| update_draft(ui, |d| d.track_count_text = e.value()),
                                }
                            }
                            label { class: "playlist-field", {t("Диск")}
                                input {
                                    r#type: "text",
                                    value: "{draft.disc_num_text}",
                                    oninput: move |e| update_draft(ui, |d| d.disc_num_text = e.value()),
                                }
                            }
                            label { class: "playlist-field", {t("Из дисков")}
                                input {
                                    r#type: "text",
                                    value: "{draft.disc_count_text}",
                                    oninput: move |e| update_draft(ui, |d| d.disc_count_text = e.value()),
                                }
                            }
                        }
                    }
                    label { class: "song-info-check",
                        input {
                            r#type: "checkbox",
                            checked: draft.edit.compilation,
                            onchange: move |e| update_draft(ui, |d| d.edit.compilation = e.checked()),
                        }
                        span { {t("Сборник разных исполнителей")} }
                    }
                    if let Some(error) = draft.error {
                        p { role: "alert", "{error}" }
                    }
                    div { class: "modal-actions",
                        button {
                            class: "button",
                            onclick: move |_| ui.update(|p| p.song_info_draft = None),
                            {t("Отмена")}
                        }
                        button {
                            class: "button primary song-info-submit",
                            disabled: !valid,
                            onclick: move |_| ui.update(Player::submit_song_info),
                            {t("Сохранить")}
                        }
                    }
                }
            }
        }
    }
}
