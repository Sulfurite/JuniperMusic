use super::{Modal, Ui, controls::Glyph, player::Player};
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
                                SettingRow { label: "Экран при запуске",
                                    select { "aria-label": "Экран при запуске",
                                        value: match player.settings.start_page { StartPage::Home => "home", StartPage::Browse => "browse", StartPage::Library => "library" },
                                        onchange: move |event| match event.value().as_str() {
                                            "home" => ui.settings(|s| s.start_page = StartPage::Home),
                                            "browse" => ui.settings(|s| s.start_page = StartPage::Browse),
                                            "library" => ui.settings(|s| s.start_page = StartPage::Library),
                                            _ => {}
                                        },
                                        option { value: "home", "Главная" }
                                        option { value: "browse", "Обзор" }
                                        option { value: "library", "Медиатека" }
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
                                    SettingRow { label: "Цветовая тема",
                                        select { "aria-label": "Цветовая тема",
                                            value: match player.settings.appearance { Theme::System => "system", Theme::Dark => "dark", Theme::Light => "light" },
                                            onchange: move |event| match event.value().as_str() {
                                                "dark" => ui.settings(|s| s.appearance = Theme::Dark),
                                                "light" => ui.settings(|s| s.appearance = Theme::Light),
                                                "system" => ui.settings(|s| s.appearance = Theme::System),
                                                _ => {}
                                            },
                                            option { value: "system", "Системная" }
                                            option { value: "light", "Светлая" }
                                            option { value: "dark", "Тёмная" }
                                        }
                                    }
                                    SettingRow { label: "Цвет акцента",
                                        input { r#type: "color", "aria-label": "Цвет акцента",
                                            value: format!("#{:02x}{:02x}{:02x}", player.settings.accent[0], player.settings.accent[1], player.settings.accent[2]),
                                            oninput: move |event| {
                                                let value = event.value();
                                                if let Some(rgb) = value.strip_prefix('#').and_then(|hex| u32::from_str_radix(hex, 16).ok()) {
                                                    ui.settings(|s| s.accent = [(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8]);
                                                }
                                            },
                                        }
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
                                        onchange: move |event| if let Ok(offset) = event.value().parse::<i32>() { ui.settings(|s| s.lyrics_offset_ms = offset.clamp(-5000, 5000)); },
                                    }
                                }
                            }
                            Group { title: "Вид",
                                SettingRow { label: "Размер текста",
                                    span { class: "setting-value", "{player.settings.lyrics_size:.0} px" }
                                    input { r#type: "range", min: "16", max: "36", value: "{player.settings.lyrics_size}", "aria-label": "Размер текста",
                                        oninput: move |event| if let Ok(size) = event.value().parse() { ui.settings(|s| s.lyrics_size = size); }
                                    }
                                }
                            }
                            if player.settings.extensions.lyrics_style == LyricsStyle::Spicy {
                                Group { title: "Spicy Lyrics", SpicyOptions {} }
                            }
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
pub(super) fn SpicyOptions(has_romanization: Option<bool>, has_translation: Option<bool>) -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let spicy = &player.settings.extensions.spicy_lyrics;
    rsx! {
        Switch { label: "Простой режим", checked: spicy.simple, change: move |checked| ui.settings(|s| s.extensions.spicy_lyrics.simple = checked) }
        Switch { label: "Скрывать пропетые строки на весь экран", checked: spicy.minimal, change: move |checked| ui.settings(|s| s.extensions.spicy_lyrics.minimal = checked) }
        Switch { label: "Транслитерация", checked: spicy.romanization, change: move |checked| ui.settings(|s| s.extensions.spicy_lyrics.romanization = checked) }
        if spicy.romanization && has_romanization == Some(false) { p { class: "subtle", "У этого текста нет транслитерации." } }
        Switch { label: "Перевод", checked: spicy.translation, change: move |checked| ui.settings(|s| s.extensions.spicy_lyrics.translation = checked) }
        if spicy.translation && has_translation == Some(false) { p { class: "subtle", "У этого текста нет перевода." } }
        Switch { label: "Фон из цветов обложки", checked: spicy.artwork_background, change: move |checked| ui.settings(|s| s.extensions.spicy_lyrics.artwork_background = checked) }
    }
}

#[component]
fn ExtensionGallery() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let extensions = &player.settings.extensions;
    let cards: [(&str, &str, Option<&str>, bool, fn(&mut Player, bool)); 8] = [
        ("Текст на весь экран", "Обложка и управление рядом с текстом. Выход по Escape.", None, extensions.lyric_stage, |p, enabled| {
            p.settings.extensions.lyric_stage = enabled;
            if !enabled { p.lyrics_stage = false; }
        }),
        ("Beautiful Release Date", "Дата и возраст релиза под плеером при наведении.", Some("https://github.com/GamerNation12/spicetify-extensions/tree/main/beautiful-release-date"), extensions.release_date, |p, enabled| p.settings.extensions.release_date = enabled),
        ("Queue Time", "Число треков и их суммарная длительность в очереди.", None, extensions.queue_time, |p, enabled| p.settings.extensions.queue_time = enabled),
        ("Wave Player", "Расширяет мини-плеер до окна с большой обложкой.", Some("https://github.com/03x1/Wave-Player"), extensions.wave_mini, |p, enabled| p.settings.extensions.wave_mini = enabled),
        ("Black Cosmic Sky", "Звёздное поле и редкие кометы на фоне приложения.", Some("https://github.com/nlovx/spicetify-cosmic"), extensions.cosmic_sky, |p, enabled| p.settings.extensions.cosmic_sky = enabled),
        ("Black Cosmic Motion", "Ускоряет звёзды и делает кометы чаще, когда включён Black Cosmic Sky.", Some("https://github.com/nlovx/spicetify-cosmic"), extensions.cosmic_motion, |p, enabled| p.settings.extensions.cosmic_motion = enabled),
        ("Liquid Glass", "Полупрозрачные меню и плеер с мягким светом от обложки.", Some("https://github.com/fassihmaan6767-dev/liquid-glass-spotify-liquid-glass-song-pill"), player.settings.glass, |p, enabled| p.settings.glass = enabled),
        ("Данные об артистах", "Добавляет число слушателей за месяц и дату предстоящего релиза, когда артист найден.", None, extensions.yandex_artist, |p, enabled| {
            p.settings.extensions.yandex_artist = enabled;
            p.refresh_yandex();
        }),
    ];
    let lyrics = [
        (LyricsStyle::Beautiful, "Beautiful Lyrics", "Мягкая смена активной строки. Пословная подсветка для текстов с такими метками.", "https://github.com/surfbryce/beautiful-lyrics"),
        (LyricsStyle::Spicy, "Spicy Lyrics", "Цветной фон из обложки, светящийся текст и плавное затухание по краям.", "https://github.com/GamerNation12/spicetify-extensions/tree/main/spicy-lyrics"),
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
                select { "aria-label": "Режим Smart Wave",
                    value: match extensions.wave_mode { WaveMode::Off => "off", WaveMode::Library => "library", WaveMode::Flow => "flow", WaveMode::Discovery => "discovery" },
                    onchange: move |event| ui.settings(|s| {
                        s.extensions.wave_mode = match event.value().as_str() {
                            "library" => WaveMode::Library, "flow" => WaveMode::Flow,
                            "discovery" => WaveMode::Discovery, _ => WaveMode::Off,
                        };
                    }),
                    option { value: "off", "Выключено" }
                    option { value: "library", "Медиатека" }
                    option { value: "flow", "По вкусу" }
                    option { value: "discovery", "Открытия" }
                }
            }
        }
    }
}

#[component]
fn ExtensionCard(
    name: &'static str, description: &'static str, source: Option<&'static str>, children: Element,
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
fn ExtensionButton(name: &'static str, active: bool, activate: EventHandler<MouseEvent>) -> Element {
    rsx! {
        button { class: "button", "data-enabled": active.to_string(),
            "aria-label": "{name}", "aria-pressed": active.to_string(), onclick: activate,
            if active { "Включено" } else { "Включить" }
        }
    }
}

/// A titled card of setting rows, with an optional note under it.
#[component]
fn Group(title: &'static str, #[props(into)] note: Option<String>, children: Element) -> Element {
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
fn SettingRow(#[props(into)] label: String, #[props(into)] hint: Option<String>, children: Element) -> Element {
    rsx! {
        div { class: "setting-row",
            SettingText { label, hint }
            div { class: "setting-control", {children} }
        }
    }
}

#[component]
fn Switch(label: &'static str, #[props(into)] hint: Option<String>, checked: bool, change: EventHandler<bool>) -> Element {
    rsx! {
        label { class: "setting-row",
            SettingText { label, hint }
            input { class: "switch", r#type: "checkbox", role: "switch", checked,
                onchange: move |event| change.call(event.checked()),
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
                input { r#type: "range", min: "0", max: "100", value: "{volume}", "aria-label": "Громкость",
                    oninput: move |event| if let Ok(volume) = event.value().parse() {
                        let mut state = ui.player;
                        state.write().set_volume(volume);
                        ui.changed(false);
                    },
                }
            }
        }
        Group { title: "Качество", note: "Качество применяется со следующего трека или после перемотки.",
            SettingRow { label: "Качество потока",
                select { "aria-label": "Качество", value: player.settings.quality.wire(),
                    onchange: move |event| if let Some(quality) = Quality::ALL.into_iter().find(|q| q.wire() == event.value()) {
                        ui.settings(|s| s.quality = quality);
                    },
                    for quality in Quality::ALL {
                        option { value: quality.wire(), disabled: quality == Quality::Aac && !supports_aac, "{quality.label()}" }
                    }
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
        Connection::Ready { embedded_auth, .. } | Connection::SignedOut { embedded_auth } => embedded_auth,
        _ => false,
    };
    let account_region = match &player.connection {
        Connection::Ready { store: Some(store), .. } => player
            .stores
            .iter()
            .find(|item| item.id == *store)
            .map_or(store.as_str(), |item| item.name.as_str()),
        _ => "",
    };
    let login_note = (!embedded_auth && matches!(player.connection, Connection::SignedOut { .. } | Connection::Ready { .. }))
        .then_some("Вход внутри приложения доступен с ядром из сборки Juniper Music.");
    let youtube_note = if player.settings.youtube_key.is_empty() {
        "Без ключа клипы ищутся на YouTube в браузере. С ключом приложение само находит официальный клип и показывает его в отдельном окне."
    } else {
        "Ключ хранится в настройках на этом компьютере и отправляется только в YouTube Data API."
    };
    let discord_invalid = player.settings.discord_enabled && !crate::discord::valid_application_id(player.settings.discord_id.trim());
    rsx! {
        Group { title: "Apple Music", note: login_note.map(String::from),
            div { class: "setting-row",
                SettingText {
                    label: player.connection_message().to_string(),
                    hint: (!account_region.is_empty()).then(|| format!("Регион аккаунта · {account_region}")),
                }
                if connecting { super::controls::Loading { label: "", inline: true } }
            }
            SettingRow { label: "Регион обзора", hint: player.stores_error.map(|error| error.message().to_string()),
                select { "aria-label": "Регион обзора", value: "{player.settings.region}", disabled: player.stores.is_empty(),
                    onchange: move |event| ui.update(|p| {
                        p.settings.region = event.value();
                        p.changed();
                        p.refresh();
                    }),
                    option { value: "", "По региону аккаунта" }
                    for store in &player.stores {
                        option { key: "{store.id}", value: "{store.id}", "{store.name}" }
                    }
                }
            }
            div { class: "group-actions",
                if embedded_auth {
                    button { class: "button primary", onclick: move |_| ui.update(begin_login), "Войти в Apple Music" }
                }
                button { class: "button", disabled: connecting, onclick: move |_| ui.update(Player::reconnect), "Переподключить" }
            }
        }
        Group { title: "YouTube", note: youtube_note,
            SettingRow { label: "Ключ YouTube Data API",
                input { r#type: "password", autocomplete: "off", spellcheck: "false", "aria-label": "Ключ YouTube Data API",
                    placeholder: "Не задан", value: "{player.settings.youtube_key}",
                    onkeydown: move |event| event.stop_propagation(),
                    oninput: move |event| ui.settings(|s| s.youtube_key = event.value().trim().to_owned()),
                }
            }
        }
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
                form { class: "login-form", autocomplete: "off",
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
                }
            } else if stage == Some(AuthStage::Code) {
                form { class: "login-form", autocomplete: "off",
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
                }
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
