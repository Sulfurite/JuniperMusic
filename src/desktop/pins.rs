//! Sidebar organization is local. Membership refers to the same IDs as the library.
use super::{
    ContextMenu, Glyph, Modal, Settings, Ui, controls::use_menu_scope, media::Cover, t, tf,
};
use crate::model::{MusicPin, PinFolder, PinKind};
use dioxus::prelude::*;

#[derive(Clone)]
pub(super) enum Edit {
    New(String),
    Rename(String),
}

fn move_pin(settings: &mut Settings, id: &str, target: Option<&str>) {
    for folder in &mut settings.pin_folders {
        folder.members.retain(|member| member != id);
        if Some(folder.name.as_str()) == target {
            folder.members.push(id.to_owned());
            folder.collapsed = false;
        }
    }
    settings.clean_pin_folders();
}

#[component]
pub(super) fn SidebarPins() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let pins = &player.settings.music_pins;
    if !player.show_music_pins || pins.is_empty() {
        return rsx! {};
    }
    let folders = &player.settings.pin_folders;
    rsx! {
        section { class: "sidebar-pins nav-group", "aria-label": t("Закреплённые"),
            for folder in folders {
                FolderRow { key: "{folder.name}", folder: folder.clone() }
                if !folder.collapsed {
                    for pin in pins.iter().filter(|pin| folder.members.contains(&pin.id)) {
                        PinRow { key: "{pin.id}", pin: pin.clone(), nested: true }
                    }
                }
            }
            for pin in pins.iter().filter(|pin| !folders.iter().any(|f| f.members.contains(&pin.id))) {
                PinRow { key: "{pin.id}", pin: pin.clone(), nested: false }
            }
        }
    }
}

#[component]
fn PinRow(pin: MusicPin, nested: bool) -> Element {
    let ui = use_context::<Ui>();
    let menu = use_menu_scope();
    let _ = ui.structure.read();
    let folders = ui.player.peek().settings.pin_folders.clone();
    let click = pin.clone();
    let new_id = pin.id.clone();
    let root_id = pin.id.clone();
    let remove_id = pin.id.clone();
    rsx! {
        div { class: "sidebar-pin-row", onmousedown: menu.on_context_down(ui), oncontextmenu: menu.on_context(ui),
            button {
                class: "nav-item sidebar-pin",
                class: if nested { "nested-pin" },
                class: if pin.kind == PinKind::Artist { "artist-pin" },
                title: "{pin.name}", "aria-label": "{pin.name}",
                onclick: move |_| ui.update(|p| p.activate_pin(&click)),
                Cover { art: pin.art.clone(), pixels: 64 }
                span { "{pin.name}" }
            }
            ContextMenu { scope: menu, label: t("Действия с закреплённым"), class: "pin-menu",
                button { class: "new-pin-folder",
                    onclick: move |_| ui.update(|p| p.pin_folder_draft = Some(Edit::New(new_id.clone()))),
                    {t("Новая папка")}
                }
                for folder in folders.iter().filter(|folder| !folder.members.contains(&pin.id)) {
                    {
                        let name = folder.name.clone();
                        let label = tf("Переместить в «{}»", &[&name]);
                        let id = pin.id.clone();
                        rsx! {
                            button { onclick: move |_| ui.settings(|s| move_pin(s, &id, Some(&name))), "{label}" }
                        }
                    }
                }
                if nested {
                    button { onclick: move |_| ui.settings(|s| move_pin(s, &root_id, None)), {t("Убрать из папки")} }
                }
                button { onclick: move |_| ui.update(|p| p.remove_pin(&remove_id)), {t("Открепить")} }
            }
        }
    }
}

#[component]
fn FolderRow(folder: PinFolder) -> Element {
    let ui = use_context::<Ui>();
    let menu = use_menu_scope();
    let toggle = folder.name.clone();
    let rename = folder.name.clone();
    let remove = folder.name.clone();
    rsx! {
        div { class: "sidebar-pin-row", onmousedown: menu.on_context_down(ui), oncontextmenu: menu.on_context(ui),
            button { class: "nav-item library-toggle pin-folder", title: "{folder.name}",
                "aria-label": "{folder.name}", "aria-expanded": (!folder.collapsed).to_string(),
                onclick: move |_| ui.settings(|s| {
                    if let Some(f) = s.pin_folders.iter_mut().find(|f| f.name == toggle) {
                        f.collapsed = !f.collapsed;
                    }
                }),
                Glyph { name: "folder" } span { "{folder.name}" } Glyph { name: "down" }
            }
            ContextMenu { scope: menu, label: t("Действия с папкой"), class: "pin-menu",
                button { class: "rename-pin-folder",
                    onclick: move |_| ui.update(|p| p.pin_folder_draft = Some(Edit::Rename(rename.clone()))),
                    {t("Переименовать папку")}
                }
                button { class: "delete-pin-folder",
                    onclick: move |_| ui.settings(|s| s.pin_folders.retain(|f| f.name != remove)),
                    {t("Удалить папку")}
                }
            }
        }
    }
}

#[component]
pub(super) fn FolderDialog() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let Some(edit) = player.pin_folder_draft.clone() else {
        return rsx! {};
    };
    let (title, old) = match &edit {
        Edit::New(_) => (t("Новая папка"), String::new()),
        Edit::Rename(name) => (t("Переименовать папку"), name.clone()),
    };
    let mut name = use_signal(|| old.clone());
    let value = name().trim().to_owned();
    let valid = !value.is_empty()
        && value.chars().count() <= 48
        && !player
            .settings
            .pin_folders
            .iter()
            .any(|f| f.name != old && f.name.to_lowercase() == value.to_lowercase());
    let close = move |_| ui.update(|p| p.pin_folder_draft = None);
    rsx! {
        Modal { title, class: "playlist-modal", dismiss: close,
            div { class: "playlist-dialog",
                label { class: "playlist-field", {t("Название папки")}
                    input { r#type: "text", value: "{name}", "aria-label": t("Название папки"),
                        oninput: move |e| name.set(e.value()) }
                }
                div { class: "pin-folder-actions",
                    button { class: "button", onclick: close, {t("Отмена")} }
                    button { class: "button primary save-pin-folder", disabled: !valid,
                        onclick: move |_| ui.update(|p| {
                            match &edit {
                                Edit::New(id) => {
                                    p.settings.pin_folders.push(PinFolder { name: value.clone(), ..Default::default() });
                                    move_pin(&mut p.settings, id, Some(&value));
                                }
                                Edit::Rename(old) => {
                                    if let Some(f) = p.settings.pin_folders.iter_mut().find(|f| &f.name == old) {
                                        f.name.clone_from(&value);
                                    }
                                }
                            }
                            p.pin_folder_draft = None;
                            p.changed();
                        }),
                        {t("Сохранить")}
                    }
                }
            }
        }
    }
}
