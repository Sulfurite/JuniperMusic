//! Built-in 10-band / parametric Equalizer and AutoEQ import controls for Settings → Playback.

use super::{
    Ui,
    controls::{Dropdown, DropdownOption, Placeholder, Slider},
    preferences::{Group, SettingRow, Switch},
};
use crate::{
    audio_eq::{
        GRAPHIC_SLIDER_MAX_DB, GRAPHIC_SLIDER_MIN_DB, MAX_AUTOEQ_BYTES, MAX_BAND_GAIN_DB,
        MAX_PREAMP_DB, MIN_BAND_GAIN_DB, MIN_PREAMP_DB, format_db, format_freq,
        suggest_autoeq_name,
    },
    i18n::{t, tf},
};
use dioxus::prelude::*;

#[component]
pub(super) fn EqualizerSettings() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let eq_disabled = player.equalizer_supported == Some(false);
    let eq = player.settings.eq.clone();
    let current_device_id = if player.settings.audio_device_id.trim().is_empty() {
        "default".to_owned()
    } else {
        player.settings.audio_device_id.clone()
    };
    let current_device_name = player
        .audio_devices
        .iter()
        .find(|d| d.id == current_device_id)
        .map(|d| {
            if d.id == "default" {
                t("Системное устройство по умолчанию").to_owned()
            } else {
                d.name.clone()
            }
        })
        .unwrap_or_else(|| t("Системное устройство по умолчанию").to_owned());
    drop(player);

    let mut preset_name_draft = use_signal(String::new);
    let mut autoeq_input = use_signal(String::new);
    let mut import_status = use_signal(|| None::<(bool, String)>);

    let all_presets = eq.all_presets();
    let active_is_custom_saved = eq
        .custom_presets
        .iter()
        .any(|preset| preset.id == eq.active_preset);
    let active_is_known = all_presets.iter().any(|p| p.id == eq.active_preset);
    let bound_preset_id = eq.bound_preset_for(&current_device_id).map(str::to_owned);
    let bound_preset_name = bound_preset_id
        .as_deref()
        .and_then(|id| eq.find_preset(id))
        .map(|p| p.display_name());
    let is_bound_to_active = bound_preset_id.as_deref() == Some(eq.active_preset.as_str());

    let mut preset_options: Vec<DropdownOption> = all_presets
        .iter()
        .map(|preset| DropdownOption::new(preset.id.clone(), preset.display_name()))
        .collect();
    if !active_is_known {
        preset_options.push(DropdownOption::new("custom", t("Пользовательский")));
    }
    let selected_preset_value = if active_is_known {
        eq.active_preset.clone()
    } else {
        "custom".to_owned()
    };
    let is_graphic = eq.is_standard_10_band();
    let preamp_text = format_db(eq.preamp_db);
    let device_id_for_bind = current_device_id.clone();
    let device_id_for_unbind = current_device_id.clone();
    let active_preset_for_bind = eq.active_preset.clone();
    let active_preset_for_delete = eq.active_preset.clone();

    let mut apply_autoeq_text = move |text: String, filename: Option<String>| {
        let suggested = suggest_autoeq_name(&text, filename.as_deref());
        let custom_name = preset_name_draft.peek().trim().to_owned();
        let final_name = if custom_name.is_empty() {
            suggested
        } else {
            custom_name
        };
        let mut outcome: Result<String, String> = Err(String::new());
        ui.update(|p| match p.settings.eq.import_autoeq(&final_name, &text) {
            Ok(preset) => {
                let msg = tf(
                    "Импортирован профиль AutoEQ «{}» ({} фильтров).",
                    &[&preset.name, &preset.bands.len()],
                );
                p.sync_equalizer();
                outcome = Ok(msg);
            }
            Err(err) => {
                outcome = Err(err.message());
            }
        });
        match outcome {
            Ok(msg) => {
                preset_name_draft.set(String::new());
                import_status.set(Some((false, msg)));
            }
            Err(msg) => import_status.set(Some((true, msg))),
        }
    };

    rsx! {
        Group { title: t("Эквалайзер"),
            note: Some(t("Работает в реальном времени без перезапуска трека и с защитой от клиппинга (−1 dBFS).").to_owned()),
            Switch { label: t("Включить эквалайзер"),
                hint: if eq_disabled {
                    t("Для эквалайзера обновите Native Core из полного архива Juniper Music.")
                } else {
                    t("10-полосный графический и параметрический эквалайзер с импортом AutoEQ.")
                },
                checked: eq.enabled,
                disabled: eq_disabled,
                change: move |enabled| ui.update(|p| {
                    p.settings.eq.enabled = enabled;
                    p.sync_equalizer();
                }),
            }
            SettingRow { label: t("Пресет"), dropdown: true,
                Dropdown { label: t("Пресет эквалайзера"),
                    value: selected_preset_value,
                    disabled: eq_disabled,
                    change: move |id: String| ui.update(|p| {
                        if p.settings.eq.apply_preset(&id) {
                            p.sync_equalizer();
                        }
                    }),
                    options: preset_options,
                }
                if active_is_custom_saved {
                    button { class: "button", disabled: eq_disabled,
                        onclick: move |_| {
                            let id = active_preset_for_delete.clone();
                            ui.update(|p| {
                                if p.settings.eq.delete_custom_preset(&id) {
                                    p.sync_equalizer();
                                }
                            });
                        },
                        {t("Удалить")}
                    }
                }
                button { class: "button", disabled: eq_disabled,
                    onclick: move |_| ui.update(|p| {
                        p.settings.eq.reset_flat();
                        p.sync_equalizer();
                    }),
                    {t("Сбросить")}
                }
            }
            SettingRow {
                label: t("Привязка к устройству"),
                hint: match &bound_preset_name {
                    Some(name) => tf("Для «{}» назначен пресет «{}».", &[&current_device_name, name]),
                    None => tf("Автоматически выбирать пресет при переключении на «{}».", &[&current_device_name]),
                },
                if bound_preset_name.is_some() {
                    button { class: "button", disabled: eq_disabled,
                        onclick: move |_| {
                            let dev = device_id_for_unbind.clone();
                            ui.update(|p| {
                                p.settings.eq.unbind_device(&dev);
                                p.changed();
                            });
                        },
                        {t("Отвязать")}
                    }
                }
                button { class: "button", disabled: eq_disabled || !active_is_known || is_bound_to_active,
                    onclick: move |_| {
                        let dev = device_id_for_bind.clone();
                        let preset_id = active_preset_for_bind.clone();
                        ui.update(|p| {
                            if p.settings.eq.bind_device(&dev, &preset_id) {
                                p.changed();
                                p.notice(t("Пресет эквалайзера привязан к текущему устройству."));
                            }
                        });
                    },
                    {t("Привязать текущий")}
                }
            }
            SettingRow { label: t("Предусиление (Preamp)"),
                hint: t("Снизьте при сильном усилении полос для запаса громкости."),
                span { class: "setting-value", "{preamp_text}" }
                Slider {
                    min: MIN_PREAMP_DB,
                    max: MAX_PREAMP_DB,
                    step: 0.5,
                    value: eq.preamp_db,
                    disabled: eq_disabled,
                    label: t("Предусиление (Preamp)"),
                    value_text: Some(preamp_text.clone()),
                    change: move |db| ui.update(|p| {
                        p.settings.eq.set_preamp(db);
                        p.sync_equalizer();
                    }),
                }
            }
            div { class: "eq-bands",
                if !is_graphic {
                    div { class: "eq-band-row",
                        span { class: "setting-hint",
                            {tf("Параметрический профиль · {} фильтров", &[&eq.bands.len()])}
                        }
                        button { class: "button", disabled: eq_disabled,
                            onclick: move |_| ui.update(|p| {
                                p.settings.eq.reset_flat();
                                p.sync_equalizer();
                            }),
                            {t("10-полосный режим")}
                        }
                    }
                }
                for (index, band) in eq.bands.iter().enumerate() {
                    {
                        let freq_label = format_freq(band.freq);
                        let gain_label = format_db(band.gain_db);
                        let (smin, smax) = if is_graphic {
                            (GRAPHIC_SLIDER_MIN_DB, GRAPHIC_SLIDER_MAX_DB)
                        } else {
                            (MIN_BAND_GAIN_DB, MAX_BAND_GAIN_DB)
                        };
                        let q_text = format!("Q {:.2}", band.q);
                        let tag = band.kind.short_tag();
                        let enabled = band.enabled;
                        rsx! {
                            div { key: "band-{index}", class: "eq-band-row",
                                if is_graphic {
                                    span { class: "eq-band-freq", "{freq_label}" }
                                } else {
                                    button {
                                        class: "eq-band-toggle",
                                        "data-active": enabled.to_string(),
                                        disabled: eq_disabled,
                                        onclick: move |_| ui.update(|p| {
                                            p.settings.eq.toggle_band(index);
                                            p.sync_equalizer();
                                        }),
                                        if enabled { "ON" } else { "OFF" }
                                    }
                                    span { class: "eq-band-meta",
                                        span { class: "eq-band-kind", "{tag}" }
                                        span { "{freq_label} · {q_text}" }
                                    }
                                }
                                div { class: "eq-band-slider-wrap",
                                    Slider {
                                        min: smin,
                                        max: smax,
                                        step: 0.5,
                                        value: band.gain_db.clamp(smin, smax),
                                        disabled: eq_disabled || !enabled,
                                        label: t("Усиление полосы эквалайзера"),
                                        value_text: Some(format!("{freq_label}: {gain_label}")),
                                        change: move |db| ui.update(|p| {
                                            p.settings.eq.set_band_gain(index, db);
                                            p.sync_equalizer();
                                        }),
                                    }
                                }
                                span { class: "eq-band-value", "{gain_label}" }
                            }
                        }
                    }
                }
            }
            SettingRow { label: t("Сохранить как пресет"),
                div { class: "eq-preset-save",
                    span { class: "native-field",
                        Placeholder { text: t("Название пресета"), shown: preset_name_draft.read().is_empty() }
                        input {
                            r#type: "text",
                            maxlength: "64",
                            placeholder: t("Название пресета"),
                            "aria-label": t("Название пресета"),
                            value: "{preset_name_draft}",
                            oninput: move |e| preset_name_draft.set(e.value()),
                            onkeydown: move |e| e.stop_propagation(),
                        }
                    }
                    button {
                        class: "button",
                        disabled: eq_disabled || preset_name_draft.read().trim().is_empty(),
                        onclick: move |_| {
                            let name = preset_name_draft.peek().trim().to_owned();
                            if !name.is_empty() {
                                ui.update(|p| {
                                    if p.settings.eq.save_custom_preset(&name).is_some() {
                                        p.changed();
                                        p.notice(t("Пресет эквалайзера сохранён."));
                                    }
                                });
                                preset_name_draft.set(String::new());
                            }
                        },
                        {t("Сохранить")}
                    }
                }
            }
            div { class: "eq-import-box",
                span { class: "setting-label", {t("Импорт AutoEQ (EqualizerAPO .txt)")} }
                small { class: "setting-hint",
                    {t("Скопируйте профиль Oratory1990 / Crinacle / AutoEQ в буфер обмена или укажите путь к файлу .txt.")}
                }
                div { class: "eq-import-actions",
                    button {
                        class: "button",
                        disabled: eq_disabled,
                        onclick: move |_| {
                            spawn(async move {
                                let text = tokio::task::spawn_blocking(|| {
                                    crate::desktop::clipboard().and_then(|mut cb| cb.get_text())
                                })
                                .await;
                                match text {
                                    Ok(Ok(content)) => apply_autoeq_text(content, None),
                                    _ => import_status.set(Some((
                                        true,
                                        t("Не удалось прочитать текст из буфера обмена.").to_owned(),
                                    ))),
                                }
                            });
                        },
                        {t("Вставить из буфера")}
                    }
                    span { class: "native-field",
                        Placeholder { text: t("Путь к файлу .txt или текст AutoEQ"), shown: autoeq_input.read().is_empty() }
                        input {
                            r#type: "text",
                            placeholder: t("Путь к файлу .txt или текст AutoEQ"),
                            "aria-label": t("Путь к файлу .txt или текст AutoEQ"),
                            value: "{autoeq_input}",
                            oninput: move |e| autoeq_input.set(e.value()),
                            onkeydown: move |e| e.stop_propagation(),
                        }
                    }
                    button {
                        class: "button",
                        disabled: eq_disabled || autoeq_input.read().trim().is_empty(),
                        onclick: move |_| {
                            let raw = autoeq_input.peek().trim().trim_matches('"').to_owned();
                            if raw.is_empty() {
                                return;
                            }
                            let path = std::path::PathBuf::from(&raw);
                            if !raw.contains('\n') && path.is_file() {
                                spawn(async move {
                                    let filename = path
                                        .file_name()
                                        .and_then(|s| s.to_str())
                                        .map(str::to_owned);
                                    let read = tokio::task::spawn_blocking(move || {
                                        let meta = std::fs::metadata(&path)?;
                                        if meta.len() as usize > MAX_AUTOEQ_BYTES {
                                            return Err(std::io::Error::new(
                                                std::io::ErrorKind::InvalidData,
                                                "too large",
                                            ));
                                        }
                                        std::fs::read_to_string(&path)
                                    })
                                    .await;
                                    match read {
                                        Ok(Ok(text)) => {
                                            autoeq_input.set(String::new());
                                            apply_autoeq_text(text, filename);
                                        }
                                        _ => import_status.set(Some((
                                            true,
                                            t("Не удалось прочитать файл профиля AutoEQ.").to_owned(),
                                        ))),
                                    }
                                });
                            } else {
                                apply_autoeq_text(raw, None);
                                autoeq_input.set(String::new());
                            }
                        },
                        {t("Импортировать")}
                    }
                }
                if let Some((is_err, msg)) = import_status() {
                    p { class: "eq-status", "data-tone": if is_err { "error" } else { "ok" }, role: "status", "{msg}" }
                }
            }
        }
    }
}
