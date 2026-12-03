pub(super) use super::controls::{Dropdown, DropdownOption};
use super::{
    Modal, Ui,
    controls::{Glyph, Placeholder, Slider, activation_key},
    player::Player,
};
use crate::{
    core::AuthStage,
    engine::{Command, Connection},
    model::{LyricsStyle, Palette, Playback, Quality, StartPage, Theme, WaveMode},
};
use dioxus::prelude::*;
use zeroize::Zeroizing;

#[derive(Clone, Copy, PartialEq)]
enum Category {
    General,
    Audio,
    Appearance,
    Themes,
    Extensions,
    Lyrics,
    Connections,
}

impl Category {
    const ALL: [Self; 7] = [
        Self::General,
        Self::Audio,
        Self::Appearance,
        Self::Themes,
        Self::Extensions,
        Self::Lyrics,
        Self::Connections,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::General => "Основные",
            Self::Audio => "Воспроизведение",
            Self::Appearance => "Оформление",
            Self::Themes => "Темы",
            Self::Extensions => "Расширения",
            Self::Lyrics => "Тексты песен",
            Self::Connections => "Подключения",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::General => "settings",
            Self::Audio => "volume",
            Self::Appearance => "sidebar",
            Self::Themes => "star",
            Self::Extensions => "browse",
            Self::Lyrics => "lyrics",
            Self::Connections => "note",
        }
    }
}

#[component]
pub(super) fn Preferences(connections: bool) -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let mut category = use_signal(|| {
        if connections {
            Category::Connections
        } else {
            Category::General
        }
    });
    let mut search = use_signal(String::new);
    let filter = search().trim().to_lowercase();
    let items = Category::ALL
        .into_iter()
        .filter(|item| item.label().to_lowercase().contains(&filter))
        .collect::<Vec<_>>();
    let selected = if items.contains(&category()) {
        Some(category())
    } else {
        items.first().copied()
    };
    rsx! {
        h1 { "Настройки" }
        div { class: "settings-layout",
            nav { class: "settings-nav", "aria-label": "Разделы настроек",
                label { class: "search-field",
                    Glyph { name: "search" }
                    Placeholder { text: "Найти раздел", shown: search.read().is_empty() }
                    input { r#type: "search", placeholder: "Найти раздел", "aria-label": "Поиск настроек",
                        value: "{search}", oninput: move |event| search.set(event.value()),
                        onkeydown: move |event| event.stop_propagation(),
                    }
                }
                for item in items {
                    button { class: "nav-item", "aria-current": if selected == Some(item) { "page" } else { "false" },
                        onclick: move |_| category.set(item),
                        Glyph { name: item.icon() } span { "{item.label()}" }
                    }
                }
            }
            section { class: "settings-detail", class: if selected == Some(Category::Extensions) { "extension-settings" },
                if let Some(selected) = selected {
                    h2 { "{selected.label()}" }
                    match selected {
                        Category::General => rsx! {
                            Group { title: "Запуск",
                                SettingRow { label: "Экран при запуске", dropdown: true,
                                    Dropdown { label: "Экран при запуске",
                                        value: match player.settings.start_page { StartPage::Home => "home", StartPage::Browse => "browse", StartPage::Library => "library" },
                                        change: move |value: String| match value.as_str() {
                                            "home" => ui.settings(|s| s.start_page = StartPage::Home),
                                            "browse" => ui.settings(|s| s.start_page = StartPage::Browse),
                                            "library" => ui.settings(|s| s.start_page = StartPage::Library),
                                            _ => {}
                                        },
                                        options: [
                                            DropdownOption::new("home", "Главная"),
                                            DropdownOption::new("browse", "Обзор"),
                                            DropdownOption::new("library", "Медиатека"),
                                        ].into(),
                                    }
                                }
                            }
                            Group { title: "Подтверждения",
                                Switch { label: "Замена и очистка очереди", hint: "Спрашивать, прежде чем заменить очередь новым альбомом или плейлистом.",
                                    checked: player.settings.confirm_queue, change: move |checked| ui.settings(|s| s.confirm_queue = checked) }
                                Switch { label: "Выход из приложения", checked: player.settings.confirm_exit, change: move |checked| ui.settings(|s| s.confirm_exit = checked) }
                            }
                            Group { title: "Мини-плеер",
                                Switch { label: "Поверх других окон", checked: player.settings.mini_on_top, change: move |checked| ui.settings(|s| s.mini_on_top = checked) }
                            }
                            Group { title: "Сочетания клавиш",
                                for (action, key) in [("Воспроизведение / пауза", "Пробел"), ("Предыдущий / следующий", "Ctrl + ← / →"), ("Громкость", "Ctrl + ↑ / ↓"), ("Назад / вперёд", "Mouse 4 / 5"), ("Поиск", "Ctrl + F"), ("Настройки", "Ctrl + ,"), ("Во весь экран", "Ctrl + Shift + F")] {
                                    SettingRow { key: "{action}", label: action, kbd { "{key}" } }
                                }
                            }
                        },
                        Category::Audio => rsx! { AudioSettings {} },
                        Category::Appearance => rsx! {
                            Group { title: "Интерфейс",
                                Switch { label: "Свёрнутое боковое меню", checked: player.settings.collapsed, change: move |checked| ui.settings(|s| s.collapsed = checked) }
                                Switch { label: "Компактные списки", hint: "Меньше отступов в списках треков.", checked: player.settings.compact, change: move |checked| ui.settings(|s| s.compact = checked) }
                                Switch { label: "Анимации", checked: player.settings.animations, change: move |checked| ui.settings(|s| s.animations = checked) }
                            }
                            Group { title: "Обложки",
                                Switch { label: "Акцент из обложки", hint: "Цвет кнопок и выделения берётся из обложки текущего трека.", checked: player.settings.cover_accent, change: move |checked| ui.settings(|s| s.cover_accent = checked) }
                                Switch { label: "Видеообложки и фоны артистов", hint: "Анимированные обложки Apple Music, если они есть.", checked: player.settings.motion_artwork, change: move |checked| ui.settings(|s| s.motion_artwork = checked) }
                            }
                        },
                        Category::Themes => rsx! {
                            Group { title: "Палитра",
                                div { class: "theme-choices", role: "group", "aria-label": "Палитра Juniper",
                                    for (palette, name, key) in Palette::CHOICES {
                                        button { key: "{key}", class: "theme-choice", "data-palette": key,
                                            style: super::themes::tokens(palette),
                                            "aria-pressed": (player.settings.palette == palette).to_string(),
                                            onclick: move |_| ui.settings(|s| s.palette = palette),
                                            span { class: "theme-sample", "aria-hidden": "true", i {} i {} i {} }
                                            strong { "{name}" }
                                        }
                                    }
                                }
                            }
                            if player.settings.palette == Palette::Default {
                                Group { title: "Оригинальная палитра",
                                    SettingRow { label: "Цветовая тема", dropdown: true,
                                        Dropdown { label: "Цветовая тема",
                                            value: match player.settings.appearance { Theme::System => "system", Theme::Dark => "dark", Theme::Light => "light" },
                                            change: move |value: String| match value.as_str() {
                                                "dark" => ui.settings(|s| s.appearance = Theme::Dark),
                                                "light" => ui.settings(|s| s.appearance = Theme::Light),
                                                "system" => ui.settings(|s| s.appearance = Theme::System),
                                                _ => {}
                                            },
                                            options: [
                                                DropdownOption::new("system", "Системная"),
                                                DropdownOption::new("light", "Светлая"),
                                                DropdownOption::new("dark", "Тёмная"),
                                            ].into(),
                                        }
                                    }
                                    SettingRow { label: "Цвет акцента",
                                        AccentColor { color: player.settings.accent }
                                    }
                                }
                            }
                        },
                        Category::Extensions => rsx! { ExtensionGallery {} },
                        Category::Lyrics => rsx! {
                            Group { title: "Синхронизация",
                                Switch { label: "Следовать за текстом", hint: "Активная строка держится по центру; прокрутка вручную приостанавливает это на несколько секунд.",
                                    checked: player.settings.lyrics_follow, change: move |checked| ui.settings(|s| s.lyrics_follow = checked) }
                                SettingRow { label: "Сдвиг, мс", hint: "Положительное значение показывает строки раньше.",
                                    input { r#type: "number", min: "-5000", max: "5000", step: "100",
                                        value: "{player.settings.lyrics_offset_ms}", "aria-label": "Сдвиг синхронизации",
                                        onkeydown: move |event| event.stop_propagation(),
                                        oninput: move |event| if let Ok(offset) = event.value().parse::<i32>() { ui.settings(|s| s.lyrics_offset_ms = offset.clamp(-5000, 5000)); },
                                    }
                                }
                            }
                            Group { title: "Вид",
                                SettingRow { label: "Размер текста",
                                    span { class: "setting-value", "{player.settings.lyrics_size:.0} px" }
                                    Slider { min: 16.0, max: 36.0, step: 1.0,
                                        value: f64::from(player.settings.lyrics_size), label: "Размер текста",
                                        change: move |size| ui.settings(|s| s.lyrics_size = size as f32),
                                    }
                                }
                            }
                            if player.settings.extensions.lyrics_style == LyricsStyle::Spicy {
                                Group { title: "Spicy Lyrics", SpicyOptions {} }
                            }
                            SpicyConnection {}
                        },
                        Category::Connections => rsx! { Connections {} },
                    }
                } else {
                    p { class: "empty", "Раздел не найден." }
                }
            }
        }
    }
}

#[component]
pub(super) fn SpicyOptions(
    has_romanization: Option<bool>,
    has_translation: Option<bool>,
) -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let spicy = &player.settings.extensions.spicy_lyrics;
    rsx! {
        Switch { label: "Простой режим", checked: spicy.simple, change: move |checked| ui.settings(|s| s.extensions.spicy_lyrics.simple = checked) }
        Switch { label: "Скрывать пропетые строки на весь экран", checked: spicy.minimal, change: move |checked| ui.settings(|s| s.extensions.spicy_lyrics.minimal = checked) }
        if spicy.romanization && has_romanization == Some(false) { p { class: "menu-note", "У этого текста нет транслитерации." } }
        Switch { label: "Перевод", checked: spicy.translation, change: move |checked| ui.settings(|s| s.extensions.spicy_lyrics.translation = checked) }
        if spicy.translation && has_translation == Some(false) { p { class: "menu-note", "У этого текста нет перевода." } }
        super::lyric_sync::LyricsPresentationOptions { has_romanization: has_romanization.unwrap_or(true) }
    }
}

#[component]
fn AccentColor(color: [u8; 3]) -> Element {
    let ui = use_context::<Ui>();
    let format_color = |[r, g, b]: [u8; 3]| format!("#{r:02x}{g:02x}{b:02x}");
    let apply = move |value: &str| {
        let hex = value.trim().trim_start_matches('#');
        if hex.len() == 6
            && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
            && let Ok(rgb) = u32::from_str_radix(hex, 16)
        {
            ui.settings(|s| s.accent = [(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8]);
            return true;
        }
        false
    };
    #[cfg(feature = "blitz-ui")]
    {
        let mut draft = use_signal(|| format_color(color));
        let invalid = !draft().trim().trim_start_matches('#').is_empty()
            && (draft().trim().trim_start_matches('#').len() != 6
                || !draft()
                    .trim()
                    .trim_start_matches('#')
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit()));
        return rsx! {
            div { class: "accent-editor",
                span { class: "accent-preview", style: "background:{format_color(color)}", "aria-hidden": "true" }
                span { class: "native-field",
                    Placeholder { text: "#179cff", shown: draft.read().is_empty() }
                    input { r#type: "text", "aria-label": "Цвет акцента в HEX", "aria-invalid": invalid.to_string(),
                        maxlength: "7", value: "{draft}", placeholder: "#179cff",
                        oninput: move |event| draft.set(event.value()),
                        onkeydown: move |event| if event.key() == Key::Enter {
                            event.prevent_default();
                            event.stop_propagation();
                            apply(&draft.peek());
                        },
                    }
                }
                button { class: "button", disabled: invalid, onclick: move |_| { apply(&draft.peek()); }, "Применить" }
            }
        };
    }
    #[cfg(not(feature = "blitz-ui"))]
    rsx! {
        input { r#type: "color", "aria-label": "Цвет акцента", value: format_color(color),
            oninput: move |event| { apply(&event.value()); },
        }
    }
}

#[component]
fn SpicyConnection() -> Element {
    use crate::lyrics::{SpicyMode, spicy};
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let mode = ui.player.peek().settings.spicy_lyrics;
    let mut has_key = use_signal(|| None);
    let mut status = use_signal(|| None::<&'static str>);
    let mut checking = use_signal(|| false);
    use_future(move || async move {
        match tokio::task::spawn_blocking(spicy::has_key).await {
            Ok(Ok(value)) => has_key.set(Some(value)),
            Ok(Err(error)) => status.set(Some(error.message())),
            Err(_) => status.set(Some("Не удалось прочитать данные подключения.")),
        }
    });
    let set_mode = move |mode| {
        ui.update(|player| {
            player.settings.spicy_lyrics = mode;
            player.changed();
            player.lyrics_cache.clear();
            player.refresh_lyrics();
        })
    };
    let refresh = move || {
        ui.update(|player| {
            player.lyrics_cache.clear();
            player.refresh_lyrics();
        })
    };
    let saved = has_key() == Some(true);
    let secret_label = if saved {
        "Заменить ключ"
    } else {
        "Добавить ключ"
    };
    rsx! {
        Group { title: "Spicy Lyrics Developer API",
            note: "Неофициальная интеграция. Без ключа используются Apple Music и LRCLIB.",
            Switch { label: "Использовать Spicy Lyrics API", checked: mode != SpicyMode::Disabled,
                change: move |enabled| {
                    status.set(None);
                    set_mode(if enabled { SpicyMode::CommunityFirst } else { SpicyMode::Disabled });
                },
            }
            if mode != SpicyMode::Disabled {
                SettingRow { label: "Приоритет источников", dropdown: true,
                    Dropdown { label: "Приоритет источников", value: if mode == SpicyMode::FillGaps { "gaps" } else { "community" },
                        options: [
                            DropdownOption::new("community", "Сначала сообщество"),
                            DropdownOption::new("gaps", "Дополнять Apple Music"),
                        ].into(),
                        change: move |value: String| set_mode(if value == "gaps" { SpicyMode::FillGaps } else { SpicyMode::CommunityFirst }),
                    }
                }
            }
            SettingRow { label: "Публикуемый ключ",
                hint: "Поддерживается ключ sl_pk_ с разрешением запросов без Origin.",
                SecretInput { service: crate::credentials::Service::SpicyLyrics,
                    label: secret_label,
                    save: move |key: Zeroizing<String>| {
                        status.set(None);
                        spawn(async move {
                            match tokio::task::spawn_blocking(move || spicy::save_key(&key)).await {
                                Ok(Ok(())) => {
                                    has_key.set(Some(true));
                                    status.set(Some("Ключ сохранён."));
                                    refresh();
                                }
                                Ok(Err(error)) => status.set(Some(error.message())),
                                Err(_) => status.set(Some("Не удалось сохранить ключ.")),
                            }
                        });
                    },
                }
            }
            div { class: "group-actions",
                if saved {
                    button { class: "button", disabled: checking(),
                        onclick: move |_| {
                            if checking() { return; }
                            checking.set(true);
                            status.set(None);
                            spawn(async move {
                                status.set(Some(match spicy::check_key().await {
                                    Ok(()) => "Ключ проверен.",
                                    Err(error) => error.message(),
                                }));
                                checking.set(false);
                            });
                        },
                        if checking() { "Проверяем…" } else { "Проверить ключ" }
                    }
                    button { class: "button", disabled: checking(),
                        onclick: move |_| {
                            if checking() { return; }
                            checking.set(true);
                            spawn(async move {
                                match tokio::task::spawn_blocking(spicy::remove_key).await {
                                    Ok(Ok(())) => {
                                        has_key.set(Some(false));
                                        status.set(Some("Ключ удалён."));
                                        refresh();
                                    }
                                    Ok(Err(error)) => status.set(Some(error.message())),
                                    Err(_) => status.set(Some("Не удалось удалить ключ.")),
                                }
                                checking.set(false);
                            });
                        },
                        "Удалить ключ"
                    }
                }
                button { class: "button", onclick: move |_| { let _ = webbrowser::open("https://developers.spicylyrics.org/"); }, "Портал разработчика" }
            }
            if let Some(message) = status() {
                p { class: "connection-status", role: "status", "{message}" }
            } else if saved {
                p { class: "connection-status", role: "status", "Ключ сохранён" }
            }
        }
    }
}

#[component]
pub(super) fn SecretInput(
    service: crate::credentials::Service,
    label: &'static str,
    save: EventHandler<Zeroizing<String>>,
) -> Element {
    let mut prompting = use_signal(|| false);
    let mut failed = use_signal(|| false);
    let open = move || {
        if prompting() {
            return;
        }
        prompting.set(true);
        failed.set(false);
        spawn(async move {
            match tokio::task::spawn_blocking(move || crate::credentials::prompt(service)).await {
                Ok(Ok(Some(secret))) if !secret.trim().is_empty() => save.call(secret),
                Ok(Ok(_)) => {}
                _ => failed.set(true),
            }
            prompting.set(false);
        });
    };
    let mut keyboard = open;
    let mut click = open;
    rsx! {
        div { class: "secret-input",
            button { class: "button", disabled: prompting(), onclick: move |_| click(),
                onkeydown: move |event| if cfg!(feature = "blitz-ui") && activation_key(&event) { keyboard(); },
                "{label}"
            }
            if failed() { small { role: "alert", "Не удалось открыть защищённый ввод." } }
        }
    }
}

#[component]
fn ExtensionGallery() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let extensions = &player.settings.extensions;
    let cards: [(&str, &str, Option<&str>, bool, fn(&mut Player, bool)); 8] = [
        (
            "Текст на весь экран",
            "Обложка и управление рядом с текстом. Выход по Escape.",
            None,
            extensions.lyric_stage,
            |p, enabled| {
                p.settings.extensions.lyric_stage = enabled;
                if !enabled {
                    p.lyrics_stage = false;
                }
            },
        ),
        (
            "Beautiful Release Date",
            "Дата и возраст релиза под плеером при наведении.",
            Some(
                "https://github.com/GamerNation12/spicetify-extensions/tree/main/beautiful-release-date",
            ),
            extensions.release_date,
            |p, enabled| p.settings.extensions.release_date = enabled,
        ),
        (
            "Queue Time",
            "Число треков и их суммарная длительность в очереди.",
            None,
            extensions.queue_time,
            |p, enabled| p.settings.extensions.queue_time = enabled,
        ),
        (
            "Wave Player",
            "Расширяет мини-плеер до окна с большой обложкой.",
            Some("https://github.com/03x1/Wave-Player"),
            extensions.wave_mini,
            |p, enabled| p.settings.extensions.wave_mini = enabled,
        ),
        (
            "Black Cosmic Sky",
            "Звёздное поле и редкие кометы на фоне приложения.",
            Some("https://github.com/nlovx/spicetify-cosmic"),
            extensions.cosmic_sky,
            |p, enabled| p.settings.extensions.cosmic_sky = enabled,
        ),
        (
            "Black Cosmic Motion",
            "Ускоряет звёзды и делает кометы чаще, когда включён Black Cosmic Sky.",
            Some("https://github.com/nlovx/spicetify-cosmic"),
            extensions.cosmic_motion,
            |p, enabled| p.settings.extensions.cosmic_motion = enabled,
        ),
        (
            "Liquid Glass",
            "Полупрозрачные меню и плеер с мягким светом от обложки.",
            Some(
                "https://github.com/fassihmaan6767-dev/liquid-glass-spotify-liquid-glass-song-pill",
            ),
            player.settings.glass,
            |p, enabled| p.settings.glass = enabled,
        ),
        (
            "Данные об артистах",
            "Добавляет число слушателей за месяц и дату предстоящего релиза, когда артист найден.",
            None,
            extensions.yandex_artist,
            |p, enabled| {
                p.settings.extensions.yandex_artist = enabled;
                p.refresh_yandex();
            },
        ),
    ];
    let lyrics = [
        (
            LyricsStyle::Beautiful,
            "Beautiful Lyrics",
            "Мягкая смена активной строки. Пословная подсветка для текстов с такими метками.",
            "https://github.com/surfbryce/beautiful-lyrics",
        ),
        (
            LyricsStyle::Spicy,
            "Spicy Lyrics",
            "Цветной фон из обложки, светящийся текст и плавное затухание по краям.",
            "https://github.com/GamerNation12/spicetify-extensions/tree/main/spicy-lyrics",
        ),
    ];
    rsx! {
        div { class: "extension-gallery",
            for (mode, name, description, source) in lyrics {
                {
                    let active = extensions.lyrics_style == mode;
                    rsx! {
                        ExtensionCard { key: "{name}", name, description, source: Some(source),
                            ExtensionButton { name, active, activate: move |_| ui.settings(|s| {
                                s.extensions.lyrics_style = if active { LyricsStyle::Plain } else { mode };
                            }) }
                        }
                    }
                }
            }
            for (name, description, source, active, configure) in cards {
                ExtensionCard { key: "{name}", name, description, source,
                    ExtensionButton { name, active, activate: move |_| ui.update(|p| {
                        configure(p, !active);
                        p.changed();
                    }) }
                }
            }
            ExtensionCard {
                name: "Smart Wave",
                description: "Продолжает воспроизведение после окончания очереди. Выбирает песни из медиатеки или рекомендаций.",
                source: Some("https://github.com/Shinsha1337/smart-wave"),
                Dropdown { label: "Режим Smart Wave",
                    value: match extensions.wave_mode { WaveMode::Off => "off", WaveMode::Library => "library", WaveMode::Flow => "flow", WaveMode::Discovery => "discovery" },
                    change: move |value: String| ui.settings(|s| {
                        s.extensions.wave_mode = match value.as_str() {
                            "library" => WaveMode::Library, "flow" => WaveMode::Flow,
                            "discovery" => WaveMode::Discovery, _ => WaveMode::Off,
                        };
                    }),
                    options: [
                        DropdownOption::new("off", "Выключено"),
                        DropdownOption::new("library", "Медиатека"),
                        DropdownOption::new("flow", "По вкусу"),
                        DropdownOption::new("discovery", "Открытия"),
                    ].into(),
                }
            }
        }
    }
}

#[component]
fn ExtensionCard(
    name: &'static str,
    description: &'static str,
    source: Option<&'static str>,
    children: Element,
) -> Element {
    rsx! {
        article { class: "extension-card",
            h3 { "{name}" }
            p { "{description}" }
            footer { {children}
                if let Some(source) = source {
                    a { href: "{source}", target: "_blank", rel: "noreferrer",
                        "aria-label": "Исходный проект {name}", "Исходник"
                    }
                }
            }
        }
    }
}

#[component]
fn ExtensionButton(
    name: &'static str,
    active: bool,
    activate: EventHandler<MouseEvent>,
) -> Element {
    rsx! {
        button { class: "button", "data-enabled": active.to_string(),
            "aria-label": "{name}", "aria-pressed": active.to_string(), onclick: activate,
            if active { "Включено" } else { "Включить" }
        }
    }
}

/// A titled card of setting rows, with an optional note under it.
#[component]
pub(super) fn Group(
    title: &'static str,
    #[props(into)] note: Option<String>,
    children: Element,
) -> Element {
    rsx! {
        section { class: "setting-group",
            h3 { class: "group-title", "{title}" }
            div { class: "group-card", {children} }
            if let Some(note) = note { p { class: "group-note", "{note}" } }
        }
    }
}

#[component]
fn SettingText(label: String, hint: Option<String>) -> Element {
    rsx! {
        span { class: "setting-text",
            span { class: "setting-label", "{label}" }
            if let Some(hint) = hint { small { class: "setting-hint", "{hint}" } }
        }
    }
}

#[component]
pub(super) fn SettingRow(
    #[props(into)] label: String,
    #[props(into)] hint: Option<String>,
    #[props(default)] dropdown: bool,
    children: Element,
) -> Element {
    rsx! {
        div { class: "setting-row", "data-layout": dropdown.then_some("dropdown"),
            SettingText { label, hint }
            div { class: "setting-control", "data-dropdown": dropdown.then_some("true"), {children} }
        }
    }
}

#[component]
pub(super) fn Switch(
    label: &'static str,
    #[props(into)] hint: Option<String>,
    checked: bool,
    change: EventHandler<bool>,
) -> Element {
    rsx! {
        div { class: "setting-row",
            SettingText { label, hint }
            button { class: "toggle-switch", r#type: "button", role: "switch", "aria-checked": checked.to_string(), "aria-label": label,
                onclick: move |_| change.call(!checked),
                onkeydown: move |event| {
                    if cfg!(feature = "blitz-ui") && activation_key(&event) { change.call(!checked); }
                },
                span { class: "switch-knob", "aria-hidden": "true" }
            }
        }
    }
}

#[component]
fn AudioSettings() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let supports_aac = !matches!(player.connection, Connection::Ready { aac: false, .. });
    let volume = player.effective_volume();
    rsx! {
        Group { title: "Звук",
            SettingRow { label: "Громкость",
                span { class: "setting-value", "{volume:.0}" }
                Slider { min: 0.0, max: 100.0, step: 1.0, value: f64::from(volume), label: "Громкость",
                    change: move |volume| {
                        let mut state = ui.player;
                        state.write().set_volume(volume as f32);
                        ui.changed(false);
                    },
                }
            }
        }
        Group { title: "Качество", note: "Качество применяется со следующего трека или после перемотки.",
            SettingRow { label: "Качество потока", dropdown: true,
                Dropdown { label: "Качество", value: player.settings.quality.wire(),
                    change: move |value: String| if let Some(quality) = Quality::ALL.into_iter().find(|q| q.wire() == value) {
                        ui.settings(|s| s.quality = quality);
                    },
                    options: Quality::ALL.into_iter().map(|quality| {
                        DropdownOption::new(quality.wire(), quality.label()).disabled(quality == Quality::Aac && !supports_aac)
                    }).collect(),
                }
            }
            if matches!(player.state.status, Playback::Playing | Playback::Paused) {
                div { class: "group-actions",
                    button { class: "button", onclick: move |_| ui.update(|p| p.seek_to(p.position())), "Применить к текущему треку" }
                }
            }
        }
        Group { title: "Быстродействие",
            Switch { label: "Подготовка воспроизведения в фоне", hint: "Ядро запускается заранее, и первый трек начинает играть быстрее.",
                checked: player.settings.prewarm,
                change: move |enabled| ui.update(|p| {
                    p.settings.prewarm = enabled;
                    p.changed();
                    p.send(Command::Prewarm(enabled));
                }),
            }
        }
    }
}

pub(super) fn begin_login(player: &mut Player) {
    player.login.start();
    player.state = Default::default();
    player.send(Command::Authenticate);
}

#[component]
fn Connections() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let connecting = matches!(player.connection, Connection::Connecting(_));
    let embedded_auth = match player.connection {
        Connection::Ready { embedded_auth, .. } | Connection::SignedOut { embedded_auth } => {
            embedded_auth
        }
        _ => false,
    };
    let account_region = match &player.connection {
        Connection::Ready {
            store: Some(store), ..
        } => player
            .stores
            .iter()
            .find(|item| item.id == *store)
            .map_or(store.as_str(), |item| item.name.as_str()),
        _ => "",
    };
    let login_note = (!embedded_auth
        && matches!(
            player.connection,
            Connection::SignedOut { .. } | Connection::Ready { .. }
        ))
    .then_some("Вход внутри приложения доступен с ядром из сборки Juniper Music.");
    let discord_invalid = player.settings.discord_enabled
        && !crate::discord::valid_application_id(player.settings.discord_id.trim());
    rsx! {
        Group { title: "Apple Music", note: login_note.map(String::from),
            div { class: "setting-row",
                SettingText {
                    label: player.connection_message().to_string(),
                    hint: (!account_region.is_empty()).then(|| format!("Регион аккаунта · {account_region}")),
                }
                if connecting { super::controls::Loading { label: "", inline: true } }
            }
            SettingRow { label: "Регион обзора", hint: player.stores_error.map(|error| error.message().to_string()), dropdown: true,
                Dropdown { label: "Регион обзора", value: player.settings.region.clone(), disabled: player.stores.is_empty(),
                    change: move |value| ui.update(|p| {
                        p.settings.region = value;
                        p.changed();
                        p.refresh();
                    }),
                    options: std::iter::once(DropdownOption::new("", "По региону аккаунта"))
                        .chain(player.stores.iter().map(|store| DropdownOption::new(store.id.clone(), store.name.clone())))
                        .collect(),
                }
            }
            div { class: "group-actions",
                if embedded_auth {
                    button { class: "button primary", onclick: move |_| ui.update(begin_login), "Войти в Apple Music" }
                }
                button { class: "button", disabled: connecting, onclick: move |_| ui.update(Player::reconnect), "Переподключить" }
            }
        }
        super::video::YoutubeSettings {}
        Group { title: "Discord", note: discord_invalid.then(|| "Укажите ID приложения Discord.".to_owned()),
            Switch { label: "Показывать трек в Discord", checked: player.settings.discord_enabled, change: move |checked| ui.settings(|s| s.discord_enabled = checked) }
            if player.settings.discord_enabled {
                SettingRow { label: "Application ID",
                    input { r#type: "text", maxlength: "20", inputmode: "numeric", "aria-label": "Discord Application ID",
                        value: "{player.settings.discord_id}", onkeydown: move |event| event.stop_propagation(),
                        oninput: move |event| ui.settings(|s| s.discord_id = event.value()),
                    }
                }
            }
        }
    }
}

#[component]
pub(super) fn SignIn() -> Element {
    let ui = use_context::<Ui>();
    let player = ui.player.peek();
    let stage = player.login.stage;
    let error = player.login.error;
    rsx! {
        Modal { title: "Вход в Apple Music",
            dismiss: move |_| ui.update(|p| { p.send(Command::AuthCancel); p.login = Default::default(); }),
            if let Some(error) = error {
                p { class: "subtle", role: "alert", "{error}" }
                button { class: "button primary", onclick: move |_| ui.update(begin_login), "Попробовать ещё раз" }
            } else if stage == Some(AuthStage::Credentials) {
                if cfg!(feature = "blitz-ui") {
                    NativeAppleCredentials {}
                } else { form { class: "login-form", autocomplete: "off",
                    onsubmit: move |event| {
                        event.prevent_default();
                        let mut username = Zeroizing::new(String::new());
                        let mut password = Zeroizing::new(String::new());
                        for (name, field) in event.values() {
                            if let dioxus::html::FormValue::Text(text) = field {
                                match name.as_str() {
                                    "account" => username = Zeroizing::new(text),
                                    "pass" => password = Zeroizing::new(text),
                                    _ => {}
                                }
                            }
                        }
                        if !username.trim().is_empty() && !password.is_empty() {
                            ui.update(|p| {
                                p.login.stage = Some(AuthStage::Working);
                                p.send(Command::AuthCredentials { username, password });
                            });
                        }
                    },
                    label { "Почта или телефон",
                        input { r#type: "text", name: "account", autofocus: true, required: true, maxlength: "256", autocomplete: "off" }
                    }
                    label { "Пароль",
                        input { r#type: "password", name: "pass", required: true, maxlength: "512", autocomplete: "new-password" }
                    }
                    button { class: "button primary", r#type: "submit", "Продолжить" }
                } }
            } else if stage == Some(AuthStage::Code) {
                if cfg!(feature = "blitz-ui") {
                    NativeAppleCode {}
                } else { form { class: "login-form", autocomplete: "off",
                    onsubmit: move |event| {
                        event.prevent_default();
                        if let Some(dioxus::html::FormValue::Text(code)) = event.get_first("code") {
                            let code = Zeroizing::new(code);
                            if code.len() == 6 && code.bytes().all(|byte| byte.is_ascii_digit()) {
                                ui.update(|p| { p.login.stage = Some(AuthStage::Working); p.send(Command::AuthCode(code)); });
                            }
                        }
                    },
                    label { "Шестизначный код с доверенного устройства",
                        input { r#type: "text", name: "code", inputmode: "numeric", pattern: "[0-9]{6}",
                            autocomplete: "off", autofocus: true, required: true, maxlength: "6" }
                    }
                    button { class: "button primary", r#type: "submit", "Подтвердить" }
                } }
            } else {
                super::controls::Loading {
                    label: match stage {
                        Some(AuthStage::Verifying) => "Проверяем код…",
                        Some(AuthStage::Session) => "Сохраняем сессию…",
                        _ => "Подключаемся к Apple Music…",
                    },
                }
            }
        }
    }
}

#[component]
fn NativeAppleCredentials() -> Element {
    let ui = use_context::<Ui>();
    let mut account = use_signal(|| Zeroizing::new(String::new()));
    let mut prompting = use_signal(|| false);
    let mut failed = use_signal(|| false);
    let enabled = !account.read().trim().is_empty() && !prompting();
    let prompt = move || {
        if prompting() {
            return;
        }
        let username = Zeroizing::new(account.peek().trim().to_owned());
        if username.is_empty() {
            return;
        }
        prompting.set(true);
        failed.set(false);
        spawn(async move {
            match tokio::task::spawn_blocking(crate::credentials::prompt_apple_password).await {
                Ok(Ok(Some(password))) if !password.is_empty() => {
                    ui.update(|player| {
                        if player.login.stage == Some(AuthStage::Credentials) {
                            player.login.stage = Some(AuthStage::Working);
                            player.send(Command::AuthCredentials { username, password });
                        }
                    });
                }
                Ok(Ok(_)) => {}
                _ => failed.set(true),
            }
            prompting.set(false);
        });
    };
    let mut click = prompt;
    let mut keyboard = prompt;
    let mut submit = prompt;
    rsx! {
        div { class: "login-form",
            label { "Почта или телефон",
                input { r#type: "text", name: "account", maxlength: "256", autocomplete: "off",
                    oninput: move |event| account.set(Zeroizing::new(event.value())),
                    onkeydown: move |event| if event.key() == Key::Enter && activation_key(&event) { submit(); },
                }
            }
            button { class: "button primary", disabled: !enabled, onclick: move |_| click(),
                onkeydown: move |event| if activation_key(&event) { keyboard(); },
                "Ввести пароль"
            }
            if failed() { p { class: "subtle", role: "alert", "Не удалось открыть защищённый ввод." } }
        }
    }
}

#[component]
fn NativeAppleCode() -> Element {
    let ui = use_context::<Ui>();
    let mut code = use_signal(|| Zeroizing::new(String::new()));
    let submit = move || {
        let value = code.peek();
        if !valid_apple_code(&value) {
            return;
        }
        let value = Zeroizing::new(value.to_string());
        ui.update(|player| {
            if player.login.stage == Some(AuthStage::Code) {
                player.login.stage = Some(AuthStage::Working);
                player.send(Command::AuthCode(value));
            }
        });
    };
    rsx! {
        div { class: "login-form",
            label { "Шестизначный код с доверенного устройства",
                input { r#type: "text", name: "code", inputmode: "numeric", autocomplete: "off", maxlength: "6",
                    oninput: move |event| code.set(Zeroizing::new(event.value())),
                    onkeydown: move |event| if event.key() == Key::Enter && activation_key(&event) { submit(); },
                }
            }
            button { class: "button primary", disabled: !valid_apple_code(&code.read()), onclick: move |_| submit(),
                onkeydown: move |event| if activation_key(&event) { submit(); },
                "Подтвердить"
            }
        }
    }
}

fn valid_apple_code(value: &str) -> bool {
    value.len() == 6 && value.bytes().all(|byte| byte.is_ascii_digit())
}
