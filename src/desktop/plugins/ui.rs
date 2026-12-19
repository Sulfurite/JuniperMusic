//! Where packages show up in the window: their stylesheets, their sidebar page, their items in
//! the song menu and their settings in the catalogue's dialog. Everything is drawn by Juniper's
//! own components from the package's declarative views.

use super::{
    Host, Plugin, Snapshot,
    manifest::{Kind, MenuPlace, Permission, SettingKind},
    scope,
    view::{ViewNode, fill},
};
use crate::i18n::{t, tf};
use crate::desktop::{
    Ui,
    controls::{Dropdown, DropdownOption, Placeholder, Slider},
    player::{Player, View},
    preferences::{SettingRow, Switch},
};
use dioxus::prelude::*;
use serde_json::{Value, json};

impl Host {
    /// The third-party theme in use, if it is still installed.
    pub fn active_theme(&self, player_settings: &crate::model::Settings) -> Option<&'static Plugin> {
        player_settings
            .extensions
            .plugin_theme
            .as_deref()
            .and_then(|id| self.find(id))
            // The bundled themes still draw through `themes.rs` and the palette.
            .filter(|plugin| plugin.manifest.kind == Kind::Theme && !plugin.bundled)
    }

    /// Enabled extensions, in catalogue order.
    pub fn enabled(&self, player_settings: &crate::model::Settings) -> Vec<&'static Plugin> {
        let states = &player_settings.extensions.plugins;
        self.packages()
            .iter()
            .copied()
            .filter(|plugin| !plugin.is_theme() && states.get(&plugin.manifest.id).is_some_and(|state| state.enabled))
            .collect()
    }
}

/// The scope a package's templates read now. Secret settings stay out of it: only the
/// package's logic gets them.
fn current_scope(player: &Player, plugin: &'static Plugin) -> Value {
    let mut settings = plugin.settings(player.settings.extensions.plugins.get(&plugin.manifest.id));
    for setting in &plugin.manifest.settings {
        if matches!(setting.kind, SettingKind::Secret { .. }) {
            settings.remove(&setting.key);
        }
    }
    scope(plugin, &Snapshot::of(player), &settings)
}

/// Runs a button of a package's page: a player action the app performs itself when the package
/// may control playback, or an `action` event for the package's logic.
pub(in crate::desktop) fn run_action(player: &mut Player, plugin: &'static Plugin, action: &str) {
    if action.starts_with("player:") {
        if plugin.allows(Permission::PlaybackControl)
            && let Some(action) = super::PlayerAction::parse(action)
        {
            super::apply_player(player, action);
        }
        return;
    }
    player.plugins.queue(plugin, json!({"type": "action", "id": action}));
    Host::sync(player);
}

/// The `<style>` elements of the packages that are on. Rendered after the app's own
/// stylesheets, so a package's rule wins over an app rule of the same specificity.
#[component]
pub(in crate::desktop) fn Styles() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let theme = player.plugins.active_theme(&player.settings).map(|plugin| plugin.manifest.id.as_str());
    let sheets = player.plugins.stylesheets(&player.settings.extensions.plugins, theme);
    rsx! {
        for (id, css) in sheets {
            style { key: "{id}", "data-plugin": id, "{css}" }
        }
    }
}

/// The sidebar buttons of the enabled packages' pages.
#[component]
pub(in crate::desktop) fn NavItems() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let pages = player
        .plugins
        .enabled(&player.settings)
        .into_iter()
        .filter_map(|plugin| plugin.manifest.contributes.page.as_ref().map(|page| (plugin, plugin.manifest.page_title(), page.icon.as_str())))
        .collect::<Vec<_>>();
    let current = player.view;
    drop(player);
    if pages.is_empty() {
        return rsx! {};
    }
    rsx! {
        div { class: "nav-group plugin-nav",
            for (plugin, title, icon) in pages {
                button { key: "{plugin.manifest.id}", class: "nav-item", title, "aria-label": title, "data-plugin": plugin.id(),
                    "aria-current": if current == View::Plugin(plugin) { "page" } else { "false" },
                    onclick: move |_| ui.update(|player| player.navigate(View::Plugin(plugin))),
                    crate::desktop::controls::Glyph { name: icon }
                    span { "{title}" }
                }
            }
        }
    }
}

/// A package's page: its view, filled from what it may read and kept current with playback.
#[component]
pub(in crate::desktop) fn Page(plugin: &'static Plugin) -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let _ = ui.playback.read();
    let player = ui.player.peek();
    let enabled = player.plugins.enabled(&player.settings).contains(&plugin);
    let view = player.plugins.view(plugin);
    let scope = current_scope(&player, plugin);
    let error = player.plugins.error(plugin);
    drop(player);
    let title = View::Plugin(plugin).title();
    rsx! {
        section { class: "plugin-page", "data-plugin": plugin.id(),
            h1 { "{title}" }
            if !enabled {
                p { class: "plugin-note", {tf("Расширение «{}» выключено. Включите его в Настройки → Расширения.", &[&plugin.manifest.display_name()])} }
            } else {
                if let Some(error) = error {
                    p { class: "plugin-error", role: "alert", {tf("Расширение остановлено: {}", &[&error])} }
                }
                if plugin.manifest.has(super::manifest::Feature::ListenTogether) {
                    crate::desktop::listen_together::Panel {}
                } else if let Some(view) = view {
                    {node(ui, plugin, &view, &scope)}
                }
            }
        }
    }
}

fn node(ui: Ui, plugin: &'static Plugin, view: &ViewNode, scope: &Value) -> Element {
    match view {
        ViewNode::Column { children } => rsx! {
            div { class: "plugin-column", for child in children { {node(ui, plugin, child, scope)} } }
        },
        ViewNode::Row { children } => rsx! {
            div { class: "plugin-row", for child in children { {node(ui, plugin, child, scope)} } }
        },
        ViewNode::Heading { text } => rsx! { h2 { class: "plugin-heading", "{fill(text, scope)}" } },
        ViewNode::Text { text, tone } => rsx! { p { class: "plugin-text", "data-tone": tone.key(), "{fill(text, scope)}" } },
        ViewNode::Divider => rsx! { hr { class: "plugin-divider" } },
        ViewNode::Progress { value, label } => {
            let value = fill(value, scope).trim().parse::<f64>().unwrap_or(0.0).clamp(0.0, 1.0);
            let label = fill(label, scope);
            let percent = value * 100.0;
            rsx! {
                div { class: "plugin-progress", role: "progressbar", "aria-valuemin": "0", "aria-valuemax": "100",
                    "aria-valuenow": "{percent:.0}", "aria-label": "{label}",
                    div { class: "plugin-progress-fill", style: "width:{percent:.2}%" }
                }
            }
        }
        ViewNode::Button { label, action, primary } => {
            let action = action.clone();
            let disabled = action.starts_with("player:") && !plugin.allows(Permission::PlaybackControl);
            rsx! {
                button { class: if *primary { "button primary plugin-button" } else { "button plugin-button" },
                    "data-action": "{action}", disabled,
                    onclick: move |_| {
                        let action = action.clone();
                        ui.transport(move |player| run_action(player, plugin, &action));
                    },
                    "{fill(label, scope)}"
                }
            }
        }
    }
}

/// The items the enabled packages add to a song's menu.
#[component]
pub(in crate::desktop) fn TrackMenuItems(track: crate::model::Track) -> Element {
    let ui = use_context::<Ui>();
    let player = ui.player.peek();
    let items = player
        .plugins
        .enabled(&player.settings)
        .into_iter()
        .flat_map(|plugin| {
            plugin.manifest.contributes.menu.iter().filter(|item| item.place == MenuPlace::Track).map(move |item| (plugin, item))
        })
        .collect::<Vec<_>>();
    drop(player);
    if items.is_empty() {
        return rsx! {};
    }
    rsx! {
        div { class: "menu-row plugin-menu",
            hr {}
            for (plugin, item) in items {
                {
                    let track = track.clone();
                    rsx! {
                        button { key: "{plugin.manifest.id}/{item.id}", "data-plugin": plugin.id(), title: plugin.manifest.display_name(),
                            onclick: move |_| {
                                let event = json!({
                                    "type": "menu",
                                    "id": item.id,
                                    "track": {"id": track.id, "title": track.title, "artist": track.artist, "album": track.album, "duration": track.duration},
                                });
                                crate::desktop::controls::close_menu(ui);
                                ui.update(|player| {
                                    player.plugins.queue(plugin, event);
                                    Host::sync(player);
                                });
                            },
                            {plugin.manifest.menu_label(item)}
                        }
                    }
                }
            }
        }
    }
}

fn save_setting(ui: Ui, plugin: &'static Plugin, key: &'static str, value: Value) {
    ui.update(|player| {
        let setting = plugin.manifest.settings.iter().find(|setting| setting.key == key);
        let Some(setting) = setting else { return };
        let value = setting.normalize(Some(&value));
        player.settings.extensions.plugins.entry(plugin.manifest.id.clone()).or_default().settings.insert(key.into(), value);
        player.changed();
        Host::sync(player);
    });
}

/// A package's details in the catalogue dialog: permissions, settings, and what its logic
/// logged or why it stopped.
#[component]
pub(in crate::desktop) fn Details(plugin: &'static Plugin, installed: bool) -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let values = plugin.settings(player.settings.extensions.plugins.get(&plugin.manifest.id));
    let log = player.plugins.log(plugin);
    let error = player.plugins.error(plugin);
    drop(player);
    let manifest = &plugin.manifest;
    let folder = plugin.folder.display().to_string();
    let hosts = manifest.network.join(", ");
    rsx! {
        div { class: "group-card plugin-permissions",
            div { class: "setting-row",
                div { class: "setting-text",
                    strong { {t("Разрешения")} }
                    if manifest.permissions.is_empty() && manifest.contributes.features.is_empty() {
                        span { {t("Ничего сверх своих настроек, страницы и стилей.")} }
                    }
                    for permission in manifest.permissions.iter() {
                        if *permission == Permission::Network {
                            span { key: "{permission.key()}", class: "plugin-permission", "data-permission": permission.key(),
                                span { class: "plugin-bullet", "aria-hidden": "true", "•" }
                                "{permission.label()}: {hosts}"
                            }
                        } else {
                            span { key: "{permission.key()}", class: "plugin-permission", "data-permission": permission.key(),
                                span { class: "plugin-bullet", "aria-hidden": "true", "•" }
                                "{permission.label()}"
                            }
                        }
                    }
                    for feature in manifest.contributes.features.iter() {
                        span { key: "{feature.key()}", class: "plugin-permission", "data-feature": feature.key(),
                            span { class: "plugin-bullet", "aria-hidden": "true", "•" }
                            "{feature.label()}"
                        }
                    }
                }
            }
        }
        if installed && !manifest.settings.is_empty() {
            div { class: "group-card plugin-settings",
                for setting in manifest.settings.iter() {
                    {
                        let key = setting.key.as_str();
                        let label = manifest.setting_label(setting);
                        let hint = Some(manifest.setting_hint(setting)).filter(|hint| !hint.is_empty()).map(str::to_owned);
                        let value = values.get(key).cloned().unwrap_or(Value::Null);
                        match &setting.kind {
                            SettingKind::Toggle { .. } => rsx! {
                                Switch { key: "{key}", label, hint, checked: value.as_bool().unwrap_or(false),
                                    change: move |on: bool| save_setting(ui, plugin, key, on.into()),
                                }
                            },
                            SettingKind::Choice { options, .. } => rsx! {
                                SettingRow { key: "{key}", label, hint, dropdown: true,
                                    Dropdown { label, value: value.as_str().unwrap_or_default().to_owned(),
                                        change: move |choice: String| save_setting(ui, plugin, key, choice.into()),
                                        options: options.iter().map(|option| DropdownOption::new(option.value.clone(), manifest.option_label(setting, option))).collect::<Vec<_>>(),
                                    }
                                }
                            },
                            SettingKind::Text { max_length, .. } => {
                                let text = value.as_str().unwrap_or_default().to_owned();
                                rsx! {
                                    SettingRow { key: "{key}", label, hint,
                                        span { class: "native-field",
                                            Placeholder { text: "", shown: text.is_empty() }
                                            input { r#type: "text", "aria-label": label, maxlength: "{max_length}", value: "{text}",
                                                onkeydown: move |event| if event.key() != Key::Escape { event.stop_propagation() },
                                                oninput: move |event| save_setting(ui, plugin, key, event.value().into()),
                                            }
                                        }
                                    }
                                }
                            }
                            SettingKind::Secret { max_length } => {
                                let text = value.as_str().unwrap_or_default().to_owned();
                                rsx! {
                                    SettingRow { key: "{key}", label, hint,
                                        span { class: "native-field",
                                            Placeholder { text: "", shown: text.is_empty() }
                                            input { r#type: "password", "aria-label": label, maxlength: "{max_length}", value: "{text}",
                                                autocomplete: "off", spellcheck: "false", "data-secret": "true",
                                                onkeydown: move |event| if event.key() != Key::Escape { event.stop_propagation() },
                                                oninput: move |event| save_setting(ui, plugin, key, event.value().into()),
                                            }
                                        }
                                    }
                                }
                            }
                            SettingKind::Number { min, max, step, .. } => {
                                let number = value.as_f64().unwrap_or(*min);
                                rsx! {
                                    SettingRow { key: "{key}", label, hint,
                                        Slider { min: *min, max: *max, step: *step, value: number, label,
                                            value_text: format!("{number}"),
                                            change: move |number: f64| save_setting(ui, plugin, key, number.into()),
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        if let Some(error) = error {
            p { class: "plugin-error", role: "alert", {tf("Остановлено: {}", &[&error])} }
        }
        if !log.is_empty() {
            div { class: "plugin-log", "aria-label": t("Журнал расширения"),
                for (index, line) in log.iter().rev().take(8).enumerate() { span { key: "{index}", "{line}" } }
            }
        }
        if !plugin.bundled {
            p { class: "market-note plugin-folder", {tf("Установлено в папке {}", &[&folder])} }
        }
    }
}

/// The plugins folder and the packages that did not load, under the catalogue's toolbar.
#[component]
pub(in crate::desktop) fn Installed() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let problems = player.plugins.problems.clone();
    let folder = player.plugins.folder().map(|folder| folder.to_path_buf());
    drop(player);
    // Packages dropped into the folder show up the next time the catalogue opens.
    let scan_folder = folder.clone();
    use_hook(move || {
        spawn(async move {
            let Some(folder) = scan_folder else { return };
            let Ok((packages, problems)) = tokio::task::spawn_blocking(move || super::scan(&folder)).await else { return };
            ui.update(|player| {
                player.plugins.install_scan(packages, problems);
                Host::sync(player);
            });
        })
    });
    rsx! {
        div { class: "plugin-bar",
            button { class: "button plugin-open-folder", disabled: folder.is_none(),
                title: folder.as_ref().map(|folder| folder.display().to_string()),
                onclick: move |_| if let Some(folder) = &folder { open_folder(folder) },
                {t("Открыть папку расширений")}
            }
        }
        if !problems.is_empty() {
            div { class: "plugin-problems", role: "status",
                strong { {t("Не загрузились:")} }
                for problem in problems {
                    span { key: "{problem.folder}", class: "plugin-problem", "data-folder": "{problem.folder}", "{problem.folder} — {problem.reason}" }
                }
            }
        }
    }
}

fn open_folder(folder: &std::path::Path) {
    let _ = std::fs::create_dir_all(folder);
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer").arg(folder).spawn();
    #[cfg(not(windows))]
    let _ = std::process::Command::new("xdg-open").arg(folder).spawn();
}
