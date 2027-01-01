mod reset;

pub(super) use super::controls::{Dropdown, DropdownOption};
use super::{
    Modal, Ui,
    controls::{Glyph, IconButton, Placeholder, Slider, activation_key},
    player::{Player, UpdateState},
};
use crate::{
    i18n::{LanguageChoice, n_, t, tf},
    core::AuthStage,
    discord::{self, Status},
    engine::{Command, Connection},
    model::{LyricsStyle, Normalization, Palette, Playback, Quality, StartPage, Theme},
};
use dioxus::prelude::*;
use zeroize::Zeroizing;

/// A page of the settings, listed in the sidebar of the settings screen.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Category {
    General,
    Playback,
    Appearance,
    Lyrics,
    Extensions,
    Discord,
    Account,
}

impl Category {
    pub(super) const ALL: [Self; 7] = [
        Self::General,
        Self::Playback,
        Self::Appearance,
        Self::Lyrics,
        Self::Extensions,
        Self::Discord,
        Self::Account,
    ];

    pub(super) fn label(self) -> &'static str {
        t(self.label_key())
    }

    /// The Russian name, which the search finds in any interface language.
    fn label_key(self) -> &'static str {
        match self {
            Self::General => n_("Основные"),
            Self::Playback => n_("Воспроизведение"),
            Self::Appearance => n_("Внешний вид"),
            Self::Lyrics => n_("Тексты песен"),
            Self::Extensions => n_("Расширения и темы"),
            Self::Discord => "Discord",
            Self::Account => n_("Аккаунт"),
        }
    }

    /// One line under the page title.
    fn summary(self) -> &'static str {
        match self {
            Self::General => t("Язык, запуск, подтверждения и сочетания клавиш."),
            Self::Playback => t("Громкость, качество потока и быстрый старт."),
            Self::Appearance => t("Цвета, акцент и плотность интерфейса."),
            Self::Lyrics => t("Синхронизация, размер и источники текстов."),
            Self::Extensions => t("Выберите тему и настройте расширения плеера."),
            Self::Discord => t("Что вы слушаете — в вашем профиле Discord."),
            Self::Account => t("Apple Music, регион и версия."),
        }
    }

    /// More words the section search finds the page by, in Russian; the search also
    /// tries their translation, so both languages find the page.
    fn keywords(self) -> &'static str {
        match self {
            Self::General => n_("язык language запуск экран очередь выход мини-плеер поверх окон клавиши сочетания горячие обновления версия github экспорт импорт история"),
            Self::Playback => n_("звук громкость нормализация lufs качество aac lossless поток подготовка фон кроссфейд переход затухание"),
            Self::Appearance => n_("цвет акцент светлая тёмная меню компакт анимации обложки видео"),
            Self::Lyrics => n_("текст синхронизация сдвиг размер spicy beautiful перевод транслитерация ключ"),
            Self::Extensions => n_("расширения темы тема палитра каталог маркетплейс wave queue cosmic glass звёзды дата релиза артист smart"),
            Self::Discord => n_("discord статус presence активность профиль"),
            Self::Account => n_("apple music аккаунт вход регион версия программа"),
        }
    }

    pub(super) fn key(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::Playback => "playback",
            Self::Appearance => "appearance",
            Self::Lyrics => "lyrics",
            Self::Extensions => "extensions",
            Self::Discord => "discord",
            Self::Account => "account",
        }
    }

    /// Stroke and fill paths for the monochrome navigation glyphs.
    fn icon(self) -> (&'static str, &'static str) {
        match self {
            Self::General => ("M4 7h9m4 0h3M4 17h3m4 0h9M15 4.5v5M9 14.5v5", ""),
            Self::Playback => ("M4 9h4l5-4v14l-5-4H4zm12 0a4 4 0 0 1 0 6m2.5-8a7 7 0 0 1 0 10", ""),
            Self::Appearance => ("M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0Z", "M12 3a9 9 0 0 0 0 18Z"),
            Self::Lyrics => ("M4 5h16v11h-8l-5 4v-4H4zm4 5h8m-8 3h5", ""),
            Self::Extensions => ("M5 5h5v5H5zM14 5h5v5h-5zM5 14h5v5H5zM16.5 13.5v6M13.5 16.5h6", ""),
            Self::Discord => (
                "M9.2 16.5 7.5 19q-3-.5-5-2Q1 12 4 6.5A14 14 0 0 1 8 5l1 1.5Q12 6 15 6.5L16 5a14 14 0 0 1 4 1.5Q23 12 21.5 17q-2 1.5-5 2l-1.7-2.5M6.5 15.5q5.5 3 11 0",
                "M10 12a1.4 1.7 0 1 1-2.8 0 1.4 1.7 0 0 1 2.8 0M16.8 12a1.4 1.7 0 1 1-2.8 0 1.4 1.7 0 0 1 2.8 0",
            ),
            Self::Account => ("M16 8a4 4 0 1 1-8 0 4 4 0 0 1 8 0ZM5 20a7 7 0 0 1 14 0", ""),
        }
    }

    fn extra_keywords(self) -> &'static str {
        match self {
            Self::General => n_("трей автозапуск windows уведомления"),
            Self::Playback => n_("устройство вывод wasapi exclusive эксклюзивный цап bit-perfect эквалайзер autoeq отключение наушники"),
            Self::Lyrics => n_("оверлей поверх окон клики"),
            Self::Account => n_("история прослушиваний replay недавно"),
            _ => "",
        }
    }

    // Keep multi-word labels together and reuse their translations.
    fn search_labels(self) -> &'static [&'static str] {
        match self {
            Self::General => &[
                "Язык интерфейса", "Экран при запуске", "Запускать вместе с Windows",
                "Системный трей", "Сворачивать в трей при закрытии", "Запускать в трее",
                "Замена очереди", "Выход из приложения", "Поверх других окон",
                "Проверять обновления", "Заблокированные артисты", "Журнал работы",
                "Отчёт для разработчика",
            ],
            Self::Playback => &[
                "Нормализация громкости", "Плавный переход", "AutoMix", "Качество потока",
                "Вывод звука", "Устройство воспроизведения", "Эксклюзивный режим WASAPI",
                "Пауза при отключении аудиоустройства", "Включить эквалайзер", "Пресет эквалайзера",
                "Оффлайн-кэш", "Размер кэша", "Лимит оффлайн-кэша", "Очистить кэш", "Подготовка в фоне",
            ],
            Self::Appearance => &[
                "Масштаб интерфейса", "Цвет акцента", "Тема оформления", "Оформление",
                "Свёрнутое боковое меню", "Компактные списки",
            ],
            Self::Lyrics => &[
                "Стиль текста", "Размер текста", "Количество строк", "Вторая строка",
                "Размер шрифта", "Прозрачность фона", "Ширина окна", "Позиция окна",
                "Приоритет источников", "Публикуемый ключ",
            ],
            Self::Extensions => &["Last.fm", "Lastfm", "ListenBrainz", "Loopy Loop", "Spicy Lyrics", "Beautiful Lyrics"],
            Self::Discord => &[
                "Показывать трек в Discord", "Формат статуса", "Заголовок", "Подзаголовок",
                "Подпись обложки", "В списке участников", "Таймер трека", "ID приложения",
                "Кнопка «Слушать в Apple Music»",
            ],
            Self::Account => &["Регион обзора", "Отправлять историю прослушиваний в Apple Music"],
        }
    }

    fn matches(self, filter: &str, show_music_pins: bool) -> bool {
        filter.is_empty()
            || [self.label_key(), self.keywords(), self.extra_keywords()]
                .into_iter()
                .chain(self.search_labels().iter().copied())
                .chain((show_music_pins && self == Self::Appearance).then_some("Клик по закреплённому"))
                .flat_map(|key| [Some(key), crate::i18n::lookup(crate::i18n::Language::English, key)])
                .flatten()
                .any(|text| text.to_lowercase().contains(filter))
    }
}

#[component]
fn SectionIcon(category: Category) -> Element {
    let (stroke, fill) = category.icon();
    rsx! {
        span { class: "settings-icon", "data-section": category.key(), "aria-hidden": "true",
            svg { class: "glyph", view_box: "0 0 24 24",
                path { d: stroke, fill: "none", stroke: "currentColor", stroke_width: "1.65", stroke_linecap: "round", stroke_linejoin: "round" }
                if !fill.is_empty() { path { d: fill, fill: "currentColor" } }
            }
        }
    }
}

#[component]
pub(super) fn Preferences(connections: bool) -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let mut category = use_signal(|| {
        if connections {
            Category::Account
        } else {
            Category::General
        }
    });
    let mut search = use_signal(String::new);
    use_effect(move ||{
        let _=ui.structure.read();
        let mut p=ui.player;
        if p.peek().audio_settings_request!=0 {
            p.write().audio_settings_request=0;
            search.set(String::new());
            category.set(Category::Playback);
        }
    });
    let mut expanded = use_signal(|| false);
    let indicator = if expanded() { "up" } else { "down" };
    let filter = search().trim().to_lowercase();
    let show_music_pins = ui.player.peek().show_music_pins;
    let items = Category::ALL
        .into_iter()
        .filter(|item| item.matches(&filter, show_music_pins))
        .collect::<Vec<_>>();
    let selected = if items.contains(&category()) {
        Some(category())
    } else {
        items.first().copied()
    };
    rsx! {
        div { class: "settings-layout settings-controls", "data-section": selected.map(Category::key),
            nav { class: "settings-nav", "aria-label": t("Разделы настроек"), "data-open": expanded().to_string(),
                h1 { {t("Настройки")} }
                button { class: "settings-picker", "aria-expanded": expanded().to_string(),
                    "aria-controls": "settings-sections", title: t("Разделы настроек"),
                    onclick: move |_| expanded.toggle(),
                    if let Some(item) = selected { SectionIcon { category: item } }
                    span { {selected.map_or(t("Настройки"), Category::label)} }
                    Glyph { name: indicator }
                }
                label { class: "search-field",
                    Glyph { name: "search" }
                    Placeholder { text: t("Поиск настроек"), shown: search.read().is_empty() }
                    input { r#type: "search", placeholder: t("Поиск настроек"), "aria-label": t("Поиск настроек"),
                        value: "{search}", oninput: move |event| {
                            search.set(event.value());
                            expanded.set(false);
                        },
                        onkeydown: move |event| {
                            event.stop_propagation();
                            if event.key() == Key::Escape {
                                event.prevent_default();
                                search.set(String::new());
                                expanded.set(false);
                            }
                        },
                    }
                }
                div { class: "settings-tabs", id: "settings-sections",
                    for item in items {
                        button { key: "{item.key()}", class: "settings-tab", "data-section": item.key(),
                            "aria-current": if selected == Some(item) { "page" } else { "false" },
                            onclick: move |_| {
                                category.set(item);
                                expanded.set(false);
                            },
                            SectionIcon { category: item }
                            span { "{item.label()}" }
                        }
                    }
                }
            }
            // Remount the scroll container only when changing sections, never while editing.
            for key in [selected.map_or("empty", Category::key)] {
            section { key: "{key}", class: "settings-detail", "data-section": selected.map(Category::key),
                if let Some(selected) = selected {
                    header { class: "settings-header settings-heading",
                        h2 { "aria-description": selected.summary(), "{selected.label()}" }
                    }
                    match selected {
                        Category::General => rsx! { GeneralSettings {} },
                        Category::Playback => rsx! { AudioSettings {} },
                        Category::Appearance => rsx! {
                            AppearanceSettings { open_themes: move |_| {
                                // A filter such as "цвет" excludes the destination section.
                                search.set(String::new());
                                category.set(Category::Extensions);
                                *super::marketplace::TAB.write() = super::marketplace::Tab::Themes;
                            } }
                        },
                        Category::Lyrics => rsx! { LyricsSettings {} },
                        Category::Extensions => rsx! { super::marketplace::Marketplace {} },
                        Category::Discord => rsx! { DiscordSettings {} },
                        Category::Account => rsx! { Connections {} },
                    }
                    if selected!=Category::Account { reset::SectionReset { category:selected } }
                } else {
                    p { class: "settings-empty", {t("Ничего не найдено. Попробуйте другое слово.")} }
                }
            }
            }
        }
    }
}

#[component]
fn GeneralSettings() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let update_busy = matches!(player.update_state, UpdateState::Checking | UpdateState::Installing);
    let update_status = match player.update_state {
        UpdateState::Idle => t("Проверка новых версий на GitHub."),
        UpdateState::Checking => t("Проверяем обновления…"),
        UpdateState::Current => t("Установлена последняя версия."),
        UpdateState::Installing => t("Загружаем и проверяем обновление. Приложение перезапустится."),
        UpdateState::Failed(message) => message,
    };
    rsx! {
        Group { title: t("Язык"),
            SettingRow { label: t("Язык интерфейса"), hint: t("Названия песен, альбомов и артистов не переводятся."), dropdown: true,
                Dropdown { label: t("Язык интерфейса"),
                    value: player.settings.language.key(),
                    change: move |value: String| {
                        if let Some(choice) = LanguageChoice::ALL.into_iter().find(|choice| choice.key() == value) {
                            ui.settings(|s| s.language = choice);
                        }
                    },
                    options: LanguageChoice::ALL.into_iter().map(|choice| DropdownOption::new(choice.key(), choice.label())).collect::<Vec<_>>(),
                }
            }
        }
        Group { title: t("Запуск"),
            SettingRow { label: t("Экран при запуске"), dropdown: true,
                Dropdown { label: t("Экран при запуске"),
                    value: match player.settings.start_page { StartPage::Home => "home", StartPage::Browse => "browse", StartPage::Library => "library" },
                    change: move |value: String| match value.as_str() {
                        "home" => ui.settings(|s| s.start_page = StartPage::Home),
                        "browse" => ui.settings(|s| s.start_page = StartPage::Browse),
                        "library" => ui.settings(|s| s.start_page = StartPage::Library),
                        _ => {}
                    },
                    options: [
                        DropdownOption::new("home", t("Главная")),
                        DropdownOption::new("browse", t("Обзор")),
                        DropdownOption::new("library", t("Медиатека")),
                    ].into(),
                }
            }
            Switch {
                label: t("Запускать вместе с Windows"),
                checked: player.settings.launch_at_startup,
                change: move |checked| {
                    match super::tray::set_launch_at_startup(checked) {
                        Ok(()) => ui.settings(|s| s.launch_at_startup = checked),
                        Err(error) => {
                            crate::journal::warn("tray", format!("could not update Windows startup entry: {error}"));
                            ui.update(|p| p.notice(t("Не удалось обновить автозапуск Windows.")));
                        }
                    }
                },
            }
        }
        Group { title: t("Системный трей"),
            Switch {
                label: t("Сворачивать в трей при закрытии"),
                hint: t("Кнопка закрытия скрывает окно в область уведомлений вместо выхода."),
                checked: player.settings.minimize_to_tray,
                change: move |checked| ui.settings(|s| s.minimize_to_tray = checked),
            }
            Switch {
                label: t("Запускать в трее"),
                hint: t("Только при входе в Windows. При запуске вручную окно откроется как обычно."),
                checked: player.settings.start_minimized_to_tray,
                change: move |checked| ui.settings(|s| s.start_minimized_to_tray = checked),
            }
        }
        if !player.settings.blocked_artists.is_empty() {
            Group { title: t("Заблокированные артисты"),
                for artist in player.settings.blocked_artists.iter().cloned() {
                    {
                        let name = artist.name.clone();
                        rsx! {
                            button { class: "button", title: t("Разблокировать артиста"),
                                onclick: move |_| ui.update(|p| p.toggle_block(&artist.id, &artist.name)),
                                {tf("Разблокировать — {}", &[&name])}
                            }
                        }
                    }
                }
            }
        }
        Group { title: t("Подтверждения"),
            Switch { label: t("Замена очереди"), hint: t("Спрашивать, если в очереди есть песни, добавленные вручную."),
                checked: player.settings.confirm_queue, change: move |checked| ui.settings(|s| s.confirm_queue = checked) }
            Switch { label: t("Выход из приложения"), hint: t("Спрашивать перед закрытием окна."),
                checked: player.settings.confirm_exit, change: move |checked| ui.settings(|s| s.confirm_exit = checked) }
        }
        Group { title: t("Мини-плеер"),
            Switch { label: t("Поверх других окон"), hint: t("Мини-плеер не прячется за другими окнами."),
                checked: player.settings.mini_on_top, change: move |checked| ui.settings(|s| s.mini_on_top = checked) }
        }
        Group { title: t("Обновления"),
            Switch { label: t("Проверять обновления"),
                hint: t("Проверять GitHub раз в сутки. Установка только по вашей команде."),
                checked: player.settings.check_updates, change: move |checked| ui.settings(|s| s.check_updates = checked) }
            SettingRow { label: format!("Juniper Music {}", env!("CARGO_PKG_VERSION")), hint: update_status,
                button { class: "button", disabled: update_busy, onclick: move |_| ui.update(Player::check_updates),
                    {t("Проверить сейчас")} }
            }
            if let Some(release) = player.update.clone() {
                SettingRow { label: tf("Доступна версия {}", &[&release.version]),
                    hint: if release.installable() { t("После проверки архива Juniper Music закроется и запустится снова.") }
                        else { t("Для этой версии доступна ручная установка со страницы релиза.") },
                    div { class: "update-actions",
                        if release.installable() {
                            button { class: "button primary", disabled: update_busy, onclick: move |_| ui.update(Player::install_update),
                                {t("Обновить и перезапустить")} }
                        }
                        button { class: "button", onclick: move |_| { crate::desktop::open_external(&release.url); }, {t("Страница релиза")} }
                    }
                }
            }
        }
        Group { title: t("Сообщить о проблеме"),
            SettingRow { label: t("Отчёт для разработчика"),
                hint: t("Журнал работы и сведения о системе одним архивом на рабочем столе. Паролей и токенов в нём нет."),
                button { class: "button",
                    onclick: move |_| {
                        spawn(async move {
                            let saved = tokio::task::spawn_blocking(crate::journal::save_report).await;
                            match saved {
                                Ok(Ok(path)) => {
                                    reveal_file(&path);
                                    ui.update(|p| p.notice(t("Отчёт сохранён — отправьте этот файл разработчику.")));
                                }
                                _ => ui.update(|p| p.notice(t("Не удалось сохранить отчёт."))),
                            }
                        });
                    },
                    {t("Сохранить отчёт")}
                }
            }
            SettingRow { label: t("Журнал работы"), hint: t("Папка, куда приложение пишет журнал."),
                button { class: "button", onclick: move |_| reveal_folder(&crate::journal::folder()), {t("Открыть папку")} }
            }
        }
        QueueTransfer {}
        Hotkeys {}
    }
}

/// Export and import of the queue and the listening history: song details in JSON, no audio.
#[component]
fn QueueTransfer() -> Element {
    let ui = use_context::<Ui>();
    let export = move || {
        let now = time::OffsetDateTime::now_utc().unix_timestamp();
        let export = ui.player.peek().settings.queue.export(now);
        (now, serde_json::to_string_pretty(&export).unwrap_or_default())
    };
    rsx! {
        Group { title: t("Очередь и история"), note: Some(t("Только сведения о песнях в JSON, без аудио.").to_owned()),
            SettingRow { label: t("Экспорт"), hint: t("Очередь, недавно прослушанное и число прослушиваний."),
                button { class: "button",
                    onclick: move |_| {
                        let (now, text) = export();
                        spawn(async move {
                            let saved = tokio::task::spawn_blocking(move || {
                                let folder = crate::model::app_data().join("exports");
                                std::fs::create_dir_all(&folder)?;
                                let path = folder.join(format!("juniper-queue-{now}.json"));
                                std::fs::write(&path, text).map(|()| path)
                            }).await;
                            match saved {
                                Ok(Ok(path)) => {
                                    reveal_file(&path);
                                    ui.update(|p| p.notice(t("Очередь и история сохранены в файл.")));
                                }
                                _ => ui.update(|p| p.notice(t("Не удалось сохранить файл."))),
                            }
                        });
                    },
                    {t("Сохранить в файл")}
                }
                button { class: "button",
                    onclick: move |_| {
                        let (_, text) = export();
                        spawn(async move {
                            let copied = tokio::task::spawn_blocking(move || {
                                crate::desktop::clipboard().and_then(|mut clipboard| clipboard.set_text(text))
                            }).await.is_ok_and(|result| result.is_ok());
                            ui.update(|p| p.notice(if copied { t("Очередь и история скопированы.") } else { t("Не удалось скопировать.") }));
                        });
                    },
                    {t("Скопировать")}
                }
            }
            SettingRow { label: t("Импорт"), hint: t("Откройте файл экспорта, скопируйте его текст и нажмите «Вставить». Песни встанут в «Далее», история добавится к вашей."),
                button { class: "button",
                    onclick: move |_| {
                        spawn(async move {
                            let text = tokio::task::spawn_blocking(|| crate::desktop::clipboard().and_then(|mut clipboard| clipboard.get_text())).await;
                            let parsed = match text {
                                Ok(Ok(text)) => crate::model::QueueExport::parse(&text),
                                _ => Err(crate::model::ImportError::NotJson),
                            };
                            ui.update(|p| match parsed {
                                Ok(export) => {
                                    p.settings.queue.import(export);
                                    p.changed();
                                    p.notice(t("Очередь и история загружены."));
                                }
                                Err(error) => p.notice(error.message()),
                            });
                            let mut revision = ui.queue;
                            *revision.write() += 1;
                        });
                    },
                    {t("Вставить")}
                }
            }
        }
    }
}

/// The hotkeys: each can be changed, turned off or reset; the fixed keys are listed below them.
#[component]
fn Hotkeys() -> Element {
    use super::hotkeys::{self, Action};
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let capture = player.hotkey_capture;
    let rows = Action::ALL.map(|action| (action, hotkeys::binding(&player.settings, action), player.settings.hotkeys.contains_key(action.name())));
    // Leaving the settings while waiting for a hotkey gives up waiting.
    use_drop(move || if ui.player.peek().hotkey_capture.is_some() { super::controls::stop_hotkey_capture(ui) });
    rsx! {
        Group { title: t("Сочетания клавиш"), note: Some(t("Нажмите «Изменить», затем новое сочетание; Esc — отмена.").to_owned()),
            for (action, hotkey, changed) in rows {
                SettingRow { key: "{action.name()}", label: action.label(),
                    if capture == Some(action) {
                        kbd { class: "hotkey-waiting", {t("Нажмите сочетание…")} }
                    } else if let Some(hotkey) = &hotkey {
                        kbd { {hotkeys::text(hotkey)} }
                    } else {
                        span { class: "setting-value", {t("Не назначено")} }
                    }
                    button { class: "button", "aria-label": crate::i18n::tf("Изменить: {}", &[&action.label()]),
                        onclick: move |_| super::controls::start_hotkey_capture(ui, action), {t("Изменить")} }
                    if hotkey.is_some() {
                        button { class: "button", "aria-label": crate::i18n::tf("Отключить: {}", &[&action.label()]),
                            onclick: move |_| ui.settings(|s| hotkeys::set(s, action, None)), {t("Отключить")} }
                    }
                    if changed {
                        button { class: "button", "aria-label": crate::i18n::tf("Сбросить: {}", &[&action.label()]),
                            onclick: move |_| ui.settings(|s| { s.hotkeys.remove(action.name()); }), {t("Сбросить")} }
                    }
                }
            }
            for (action, key) in [(t("Назад / вперёд"), "Mouse 4 / 5"), (t("Медиаклавиши"), "⏯ ⏮ ⏭ ⏹"), (t("Закрыть окно, меню или поиск"), "Esc")] {
                SettingRow { key: "{action}", label: action, kbd { "{key}" } }
            }
        }
    }
}

#[component]
fn AppearanceSettings(open_themes: EventHandler<()>) -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    rsx! {
        Group { title: t("Тема"),
            SettingRow { label: t("Тема оформления"), hint: t("Темы ставятся и меняются в каталоге расширений и тем."),
                button { class: "button theme-catalogue",
                    onclick: move |_| open_themes.call(()),
                    {t("Открыть темы")}
                }
            }
        }
        if player.settings.palette == Palette::Default {
            Group { title: t("Цвета"),
                SettingRow { label: t("Оформление"), hint: t("Светлое, тёмное или как в системе."), dropdown: true,
                    Dropdown { label: t("Оформление"),
                        value: match player.settings.appearance { Theme::System => "system", Theme::Dark => "dark", Theme::Light => "light" },
                        change: move |value: String| match value.as_str() {
                            "dark" => ui.settings(|s| s.appearance = Theme::Dark),
                            "light" => ui.settings(|s| s.appearance = Theme::Light),
                            "system" => ui.settings(|s| s.appearance = Theme::System),
                            _ => {}
                        },
                        options: [
                            DropdownOption::new("system", t("Как в системе")),
                            DropdownOption::new("light", t("Светлое")),
                            DropdownOption::new("dark", t("Тёмное")),
                        ].into(),
                    }
                }
                SettingRow { label: t("Цвет акцента"), field: true, hint: t("Кнопки, переключатели и выделение."),
                    AccentColor { color: player.settings.accent }
                }
            }
        }
        Group { title: t("Интерфейс"),
            SettingRow {
                label: t("Масштаб интерфейса"),
                hint: t("Пересчитывает вёрстку и шрифты без размытия (75%–150%)."),
                dropdown: true,
                div { class: "ui-scale-control",
                    button {
                        class: "button ui-scale-step",
                        title: t("Уменьшить масштаб"),
                        "aria-label": t("Уменьшить масштаб"),
                        disabled: player.settings.ui_scale <= crate::model::UI_SCALE_MIN + 0.001,
                        onclick: move |_| ui.settings(|s| {
                            s.ui_scale = crate::model::clamp_ui_scale(s.ui_scale - crate::model::UI_SCALE_STEP);
                            super::shell::window().set_zoom(s.ui_scale);
                        }),
                        "−"
                    }
                    Dropdown {
                        label: t("Масштаб интерфейса"),
                        value: format!("{}", (player.settings.ui_scale * 100.0).round() as u16),
                        change: move |value: String| {
                            if let Ok(pct) = value.parse::<u16>() {
                                ui.settings(|s| {
                                    s.ui_scale = crate::model::clamp_ui_scale(f32::from(pct) / 100.0);
                                    super::shell::window().set_zoom(s.ui_scale);
                                });
                            }
                        },
                        options: {
                            let current_pct = (player.settings.ui_scale * 100.0).round() as u16;
                            let mut pcts: Vec<u16> = crate::model::UI_SCALE_PRESETS.to_vec();
                            if !pcts.contains(&current_pct) {
                                pcts.push(current_pct);
                                pcts.sort_unstable();
                            }
                            pcts.into_iter()
                                .map(|pct| DropdownOption::new(pct.to_string(), format!("{pct}%")))
                                .collect()
                        },
                    }
                    button {
                        class: "button ui-scale-step",
                        title: t("Увеличить масштаб"),
                        "aria-label": t("Увеличить масштаб"),
                        disabled: player.settings.ui_scale >= crate::model::UI_SCALE_MAX - 0.001,
                        onclick: move |_| ui.settings(|s| {
                            s.ui_scale = crate::model::clamp_ui_scale(s.ui_scale + crate::model::UI_SCALE_STEP);
                            super::shell::window().set_zoom(s.ui_scale);
                        }),
                        "+"
                    }
                }
            }
            Switch { label: t("Свёрнутое боковое меню"), hint: t("Только значки разделов слева."),
                checked: player.settings.collapsed, change: move |checked| ui.settings(|s| s.collapsed = checked) }
            Switch { label: t("Компактные списки"), hint: t("Меньше отступов в списках треков."),
                checked: player.settings.compact, change: move |checked| ui.settings(|s| s.compact = checked) }
            if player.show_music_pins {
                SettingRow { label: t("Клик по закреплённому"), hint: t("Действие при нажатии на закреплённый трек, альбом, плейлист или артиста."), dropdown: true,
                    Dropdown { label: t("Клик по закреплённому"),
                        value: player.settings.pin_click_action.key(),
                        change: move |value: String| {
                            if let Some(action) = crate::model::PinClickAction::from_key(&value) {
                                ui.settings(|s| s.pin_click_action = action);
                            }
                        },
                        options: crate::model::PinClickAction::ALL
                            .into_iter()
                            .map(|mode| DropdownOption::new(mode.key(), mode.label()))
                            .collect(),
                    }
                }
            }
            Switch { label: t("Анимации"), hint: t("Плавные переходы и движение интерфейса."),
                checked: player.settings.animations, change: move |checked| ui.settings(|s| s.animations = checked) }
        }
        Group { title: t("Обложки"),
            Switch { label: t("Акцент из обложки"), hint: t("Цвет выделения берётся из текущей обложки."),
                checked: player.settings.cover_accent, change: move |checked| ui.settings(|s| s.cover_accent = checked) }
            Switch { label: t("Видеообложки"), hint: t("Анимированные обложки и фоны артистов Apple Music."),
                checked: player.settings.motion_artwork, change: move |checked| ui.settings(|s| s.motion_artwork = checked) }
        }
    }
}

#[component]
fn LyricsSettings() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let offset = player.settings.lyrics_offset_ms;
    let style = player.settings.extensions.lyrics_style;
    rsx! {
        Group { title: t("Отображение"),
            SettingRow { label: t("Стиль текста"), hint: t("Как подсвечивается текущая строка."), dropdown: true,
                Dropdown { label: t("Стиль текста"),
                    value: match style { LyricsStyle::Plain => "plain", LyricsStyle::Beautiful => "beautiful", LyricsStyle::Spicy => "spicy" },
                    change: move |value: String| ui.settings(|s| s.extensions.lyrics_style = match value.as_str() {
                        "beautiful" => LyricsStyle::Beautiful, "spicy" => LyricsStyle::Spicy, _ => LyricsStyle::Plain,
                    }),
                    options: [
                        DropdownOption::new("plain", t("Обычный")),
                        DropdownOption::new("beautiful", "Beautiful Lyrics"),
                        DropdownOption::new("spicy", "Spicy Lyrics"),
                    ].into(),
                }
            }
            SettingRow { label: t("Размер текста"),
                span { class: "setting-value", "{player.settings.lyrics_size:.0} px" }
                Slider { min: 16.0, max: 36.0, step: 1.0,
                    value: f64::from(player.settings.lyrics_size), label: t("Размер текста"),
                    value_text: Some(format!("{:.0} px", player.settings.lyrics_size)),
                    change: move |size| ui.settings(|s| s.lyrics_size = size as f32),
                }
            }
        }
        Group { title: t("Синхронизация"),
            Switch { label: t("Следовать за текстом"), hint: t("Текущая строка держится в центре."),
                checked: player.settings.lyrics_follow, change: move |checked| ui.settings(|s| s.lyrics_follow = checked) }
            SettingRow { label: t("Сдвиг"), hint: t("Больше нуля — строки появляются раньше."),
                span { class: "setting-value", {tf("{} мс", &[&format!("{offset:+}")])} }
                Slider { min: -5000.0, max: 5000.0, step: 100.0, value: f64::from(offset), label: t("Сдвиг синхронизации"),
                    value_text: Some(tf("{} мс", &[&format!("{offset:+}")])),
                    change: move |value: f64| ui.settings(|s| s.lyrics_offset_ms = (value as i32).clamp(-5000, 5000)),
                }
            }
        }
        if player.settings.extensions.lyric_stage {
            Group { title: t("Текст на весь экран"), LyricStageOptions {} }
        }
        LyricsOverlayGroup {}
        if style == LyricsStyle::Spicy {
            Group { title: "Spicy Lyrics", SpicyOptions {} }
        }
        SpicyConnection {}
    }
}

/// Settings for the always-on-top transparent desktop lyrics overlay window.
#[component]
fn LyricsOverlayGroup() -> Element {
    use crate::model::{LyricsOverlaySettings, OverlaySecondaryMode};
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let overlay = player.settings.lyrics_overlay.sanitized();
    let opacity_percent = crate::i18n::percent((overlay.opacity * 100.0).round() as u32);
    rsx! {
        Group { title: t("Текст поверх окон"),
            note: Some(t("Прозрачное окно поверх других программ. Пока пропуск кликов выключен, его можно перетаскивать мышью.").to_owned()),
            Switch {
                label: t("Показывать текст поверх окон"),
                hint: t("Работает даже когда боковая панель текста закрыта."),
                checked: overlay.enabled,
                change: move |checked| ui.update(|p| p.set_overlay_enabled(checked)),
            }
            Switch {
                label: t("Пропускать клики сквозь окно"),
                hint: t("Закрепляет окно, чтобы клики проходили в программы под ним."),
                checked: overlay.click_through,
                change: move |checked| ui.settings(|s| s.lyrics_overlay.click_through = checked),
            }
            SettingRow { label: t("Количество строк"), dropdown: true,
                Dropdown { label: t("Количество строк"),
                    value: if overlay.lines <= 1 { "1" } else { "2" },
                    change: move |value: String| ui.settings(|s| s.lyrics_overlay.lines = if value == "1" { 1 } else { 2 }),
                    options: [
                        DropdownOption::new("1", t("Одна строка")),
                        DropdownOption::new("2", t("Две строки")),
                    ].into(),
                }
            }
            if overlay.lines >= 2 {
                SettingRow { label: t("Вторая строка"),
                    hint: t("Если перевода или транслитерации нет, показывается следующая строка."),
                    dropdown: true,
                    Dropdown { label: t("Вторая строка"),
                        value: match overlay.secondary_mode {
                            OverlaySecondaryMode::NextLine => "next",
                            OverlaySecondaryMode::Translation => "translation",
                            OverlaySecondaryMode::Romanization => "romanization",
                        },
                        change: move |value: String| ui.settings(|s| s.lyrics_overlay.secondary_mode = match value.as_str() {
                            "translation" => OverlaySecondaryMode::Translation,
                            "romanization" => OverlaySecondaryMode::Romanization,
                            _ => OverlaySecondaryMode::NextLine,
                        }),
                        options: [
                            DropdownOption::new("next", t("Следующая строка")),
                            DropdownOption::new("translation", t("Перевод")),
                            DropdownOption::new("romanization", t("Транслитерация")),
                        ].into(),
                    }
                }
            }
            SettingRow { label: t("Размер шрифта"),
                span { class: "setting-value", "{overlay.font_size:.0} px" }
                Slider {
                    min: f64::from(LyricsOverlaySettings::MIN_FONT_SIZE),
                    max: f64::from(LyricsOverlaySettings::MAX_FONT_SIZE),
                    step: 1.0,
                    value: f64::from(overlay.font_size),
                    label: t("Размер шрифта"),
                    value_text: Some(format!("{:.0} px", overlay.font_size)),
                    change: move |size| ui.settings(|s| {
                        s.lyrics_overlay.font_size = (size as f32).clamp(
                            LyricsOverlaySettings::MIN_FONT_SIZE,
                            LyricsOverlaySettings::MAX_FONT_SIZE,
                        );
                    }),
                }
            }
            SettingRow { label: t("Прозрачность фона"),
                span { class: "setting-value", "{opacity_percent}" }
                Slider {
                    min: 0.0,
                    max: 100.0,
                    step: 5.0,
                    value: f64::from((overlay.opacity * 100.0).round()),
                    label: t("Прозрачность фона"),
                    value_text: Some(opacity_percent.clone()),
                    change: move |value| ui.settings(|s| {
                        s.lyrics_overlay.opacity = ((value as f32) / 100.0).clamp(0.0, 1.0);
                    }),
                }
            }
            SettingRow { label: t("Ширина окна"),
                span { class: "setting-value", "{overlay.width:.0} px" }
                Slider {
                    min: f64::from(LyricsOverlaySettings::MIN_WIDTH),
                    max: f64::from(LyricsOverlaySettings::MAX_WIDTH),
                    step: 20.0,
                    value: f64::from(overlay.width),
                    label: t("Ширина окна"),
                    value_text: Some(format!("{:.0} px", overlay.width)),
                    change: move |width| ui.settings(|s| {
                        s.lyrics_overlay.width = (width as f32).clamp(
                            LyricsOverlaySettings::MIN_WIDTH,
                            LyricsOverlaySettings::MAX_WIDTH,
                        );
                    }),
                }
            }
            SettingRow { label: t("Позиция окна"),
                hint: t("Вернуть окно вниз по центру экрана."),
                button { class: "button", disabled: overlay.position.is_none(),
                    onclick: move |_| ui.update(Player::reset_overlay_position),
                    {t("Сбросить позицию")}
                }
            }
        }
    }
}

/// What the full-screen lyrics show beside the lines: in the settings and the catalogue.
#[component]
pub(super) fn LyricStageOptions() -> Element {
    rsx! {
        StageScreenOptions {}
        StageBackgroundOptions {}
        StageTextOptions {}
    }
}

/// The full-screen lyrics' corners: the song, what plays next, the artwork and the controls.
#[component]
fn StageScreenOptions() -> Element {
    use crate::model::{LyricStageArtwork, LyricStageControls};
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let options = &player.settings.extensions.lyric_stage_options;
    rsx! {
        Switch { label: t("Название песни слева внизу"), hint: t("Название и исполнитель в углу экрана."),
            checked: options.now_playing,
            change: move |checked| ui.settings(|s| s.extensions.lyric_stage_options.now_playing = checked) }
        Switch { label: t("Следующий трек"), hint: t("Блок «Далее» под текстом, пока в очереди есть песни."),
            checked: options.up_next,
            change: move |checked| ui.settings(|s| s.extensions.lyric_stage_options.up_next = checked) }
        SettingRow { label: t("Обложка"), dropdown: true,
            Dropdown { label: t("Обложка на весь экран"),
                value: match options.artwork {
                    LyricStageArtwork::Left => "left",
                    LyricStageArtwork::Poster => "poster",
                    LyricStageArtwork::Hidden => "hidden",
                },
                change: move |value: String| ui.settings(|s| s.extensions.lyric_stage_options.artwork = match value.as_str() {
                    "poster" => LyricStageArtwork::Poster,
                    "hidden" => LyricStageArtwork::Hidden,
                    _ => LyricStageArtwork::Left,
                }),
                options: [
                    DropdownOption::new("left", t("Слева")),
                    DropdownOption::new("poster", t("Постер")),
                    DropdownOption::new("hidden", t("Скрыта")),
                ].into(),
            }
        }
        SettingRow { label: t("Управление"), dropdown: true,
            Dropdown { label: t("Управление на весь экран"),
                value: match options.controls {
                    LyricStageControls::Both => "both",
                    LyricStageControls::Buttons => "buttons",
                    LyricStageControls::Progress => "progress",
                    LyricStageControls::Hidden => "hidden",
                },
                change: move |value: String| ui.settings(|s| s.extensions.lyric_stage_options.controls = match value.as_str() {
                    "both" => LyricStageControls::Both,
                    "progress" => LyricStageControls::Progress,
                    "hidden" => LyricStageControls::Hidden,
                    _ => LyricStageControls::Buttons,
                }),
                options: [
                    DropdownOption::new("buttons", t("Кнопки")),
                    DropdownOption::new("both", t("Кнопки и прогресс")),
                    DropdownOption::new("progress", t("Прогресс")),
                    DropdownOption::new("hidden", t("Ничего")),
                ].into(),
            }
        }
    }
}

/// The full-screen lyrics' background.
#[component]
fn StageBackgroundOptions() -> Element {
    use crate::model::LyricStageBackground;
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let options = &player.settings.extensions.lyric_stage_options;
    let spicy = player.settings.extensions.lyrics_style == LyricsStyle::Spicy;
    rsx! {
        SettingRow { label: t("Фон"),
            hint: if spicy { Some(t("Вид фона — в настройках Spicy Lyrics.").to_owned()) } else { None },
            dropdown: true,
            Dropdown { label: t("Фон на весь экран"),
                value: match options.background { LyricStageBackground::Artwork => "artwork", LyricStageBackground::Theme => "theme" },
                change: move |value: String| ui.settings(|s| s.extensions.lyric_stage_options.background =
                    if value == "theme" { LyricStageBackground::Theme } else { LyricStageBackground::Artwork }),
                options: [
                    DropdownOption::new("artwork", t("Из обложки")),
                    DropdownOption::new("theme", t("Цвет темы")),
                ].into(),
            }
        }
        Switch { label: t("Зерно плёнки"), hint: t("Мелкое зерно поверх размытой обложки."),
            checked: options.grain, disabled: options.background != LyricStageBackground::Artwork,
            change: move |checked| ui.settings(|s| s.extensions.lyric_stage_options.grain = checked) }
    }
}

/// How the full-screen lyrics draw the lines away from the current one.
#[component]
fn StageTextOptions() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let options = &player.settings.extensions.lyric_stage_options;
    let spicy = player.settings.extensions.lyrics_style == LyricsStyle::Spicy;
    rsx! {
        Switch { label: t("Размывать дальние строки"),
            hint: if spicy { t("Чем дальше строка от текущей, тем сильнее она размыта.") } else { t("Работает со стилем Spicy Lyrics.") },
            checked: options.blur_lines, disabled: !spicy,
            change: move |checked| ui.settings(|s| s.extensions.lyric_stage_options.blur_lines = checked) }
    }
}

#[component]
pub(super) fn SpicyOptions(
    has_romanization: Option<bool>,
    has_translation: Option<bool>,
) -> Element {
    rsx! {
        SpicyTextOptions { has_romanization, has_translation }
        super::lyric_sync::LyricsBackgroundOptions {}
        super::lyric_sync::LyricsTimingOptions {}
    }
}

/// Spicy Lyrics' lines: the simple and minimal modes, translation and the presentation.
#[component]
fn SpicyTextOptions(has_romanization: Option<bool>, has_translation: Option<bool>) -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let spicy = &player.settings.extensions.spicy_lyrics;
    rsx! {
        Switch { label: t("Простой режим"), checked: spicy.simple, change: move |checked| ui.settings(|s| s.extensions.spicy_lyrics.simple = checked) }
        Switch { label: t("Скрывать пропетые строки на весь экран"), checked: spicy.minimal, change: move |checked| ui.settings(|s| s.extensions.spicy_lyrics.minimal = checked) }
        if spicy.romanization && has_romanization == Some(false) { p { class: "menu-note", {t("У этого текста нет транслитерации.")} } }
        Switch { label: t("Перевод"), checked: spicy.translation, change: move |checked| ui.settings(|s| s.extensions.spicy_lyrics.translation = checked) }
        if spicy.translation && has_translation == Some(false) { p { class: "menu-note", {t("У этого текста нет перевода.")} } }
        super::lyric_sync::LyricsTextOptions { has_romanization: has_romanization.unwrap_or(true) }
    }
}

/// The lyrics' settings in one window, by category, from the gear over the lines.
#[derive(Clone, Copy, PartialEq)]
enum LyricsSection {
    Screen,
    Background,
    Text,
    Timing,
}

impl LyricsSection {
    fn label(self) -> &'static str {
        match self {
            Self::Screen => t("Экран"),
            Self::Background => t("Фон"),
            Self::Text => t("Текст"),
            Self::Timing => t("Синхронизация"),
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Screen => "screen",
            Self::Background => "background",
            Self::Text => "text",
            Self::Timing => "timing",
        }
    }
}

/// What the open lyrics have: romanized lines, translated lines (`None` until they load).
#[derive(Clone, Copy, PartialEq)]
pub(super) struct LyricFacts {
    pub(super) romanization: Option<bool>,
    pub(super) translation: Option<bool>,
}

impl LyricFacts {
    pub(super) fn of(player: &Player) -> Self {
        use crate::lyrics::LyricsContent;
        let any = |test: fn(&crate::lyrics::Line) -> bool, static_test: fn(&crate::lyrics::StaticLine) -> bool| {
            player.lyrics.as_ref().and_then(|result| result.as_ref().ok()).and_then(|lyrics| match &lyrics.content {
                LyricsContent::Timed(lines) => Some(lines.iter().any(test)),
                LyricsContent::Static(lines) => Some(lines.iter().any(static_test)),
                _ => None,
            })
        };
        Self {
            romanization: any(|line| line.romanized.is_some(), |line| line.romanized.is_some()),
            translation: any(|line| line.translated.is_some(), |line| line.translated.is_some()),
        }
    }
}

#[component]
pub(super) fn LyricsOptions() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let stage = player.lyrics_stage && player.settings.extensions.lyric_stage;
    let spicy = player.settings.extensions.lyrics_style == LyricsStyle::Spicy;
    let sections = [
        (LyricsSection::Screen, stage),
        (LyricsSection::Background, stage || spicy),
        (LyricsSection::Text, stage || spicy),
        (LyricsSection::Timing, true),
    ]
    .into_iter()
    .filter_map(|(section, shown)| shown.then_some(section))
    .collect::<Vec<_>>();
    let mut chosen = use_signal(|| None::<LyricsSection>);
    let section = chosen().filter(|section| sections.contains(section)).unwrap_or(sections[0]);
    let facts = LyricFacts::of(&player);
    let track = player.settings.queue.current.as_ref().map(|track| format!("{}/{}", track.store, track.id));
    let track_offset = track
        .as_ref()
        .and_then(|key| player.settings.extensions.spicy_lyrics.track_offsets.get(key))
        .copied()
        .unwrap_or_default()
        .clamp(-5000, 5000);
    let offset = player.settings.lyrics_offset_ms;
    let title = if spicy { t("Настройки Spicy Lyrics") } else { t("Настройки текста") };
    drop(player);
    let close = move |_| ui.update(|p| p.lyrics_options = false);
    rsx! {
        div { class: "modal-shade lyrics-options-shade", onclick: close,
            section { class: "modal lyrics-options-modal", role: "dialog", "aria-modal": "true", "aria-label": title,
                onclick: move |event| event.stop_propagation(),
                onkeydown: move |event| {
                    event.stop_propagation();
                    if event.key() == Key::Escape { ui.update(|p| p.lyrics_options = false); }
                },
                div { class: "modal-title",
                    h2 { "{title}" }
                    IconButton { icon: "close", label: t("Закрыть"), action: close }
                }
                if sections.len() > 1 {
                    div { class: "lyrics-options-tabs", role: "tablist",
                        for item in sections.iter().copied() {
                            button { key: "{item.key()}", class: "lyrics-options-tab", role: "tab", "data-section": item.key(),
                                "aria-selected": (item == section).to_string(),
                                onclick: move |_| chosen.set(Some(item)),
                                "{item.label()}"
                            }
                        }
                    }
                }
                div { key: "{section.key()}", class: "lyrics-options-page group-card", "data-section": section.key(),
                    match section {
                        LyricsSection::Screen => rsx! { StageScreenOptions {} },
                        LyricsSection::Background => rsx! {
                            if stage { StageBackgroundOptions {} }
                            if spicy { super::lyric_sync::LyricsBackgroundOptions {} }
                        },
                        LyricsSection::Text => rsx! {
                            if spicy { SpicyTextOptions { has_romanization: facts.romanization, has_translation: facts.translation } }
                            if stage { StageTextOptions {} }
                        },
                        LyricsSection::Timing => rsx! {
                            Switch { label: t("Следовать за текстом"), hint: t("Текущая строка держится в центре."),
                                checked: ui.player.peek().settings.lyrics_follow, change: move |checked| ui.settings(|s| s.lyrics_follow = checked) }
                            SettingRow { label: t("Сдвиг"), hint: t("Больше нуля — строки появляются раньше."),
                                span { class: "setting-value", {tf("{} мс", &[&format!("{offset:+}")])} }
                                Slider { min: -5000.0, max: 5000.0, step: 100.0, value: f64::from(offset), label: t("Сдвиг синхронизации"),
                                    value_text: Some(tf("{} мс", &[&format!("{offset:+}")])),
                                    change: move |value: f64| ui.settings(|s| s.lyrics_offset_ms = (value as i32).clamp(-5000, 5000)),
                                }
                            }
                            if spicy {
                                if let Some(track) = track { super::lyric_sync::TrackOffset { track, offset: track_offset } }
                                super::lyric_sync::LyricsTimingOptions {}
                            }
                        },
                    }
                }
            }
        }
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
                    input { r#type: "text", "aria-label": t("Цвет акцента в HEX"), "aria-invalid": invalid.to_string(),
                        maxlength: "7", value: "{draft}", placeholder: "#179cff",
                        oninput: move |event| draft.set(event.value()),
                        onkeydown: move |event| if event.key() == Key::Enter {
                            event.prevent_default();
                            event.stop_propagation();
                            apply(&draft.peek());
                        },
                    }
                }
                button { class: "button", disabled: invalid, onclick: move |_| { apply(&draft.peek()); }, {t("Применить")} }
            }
        };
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
            Err(_) => status.set(Some(t("Не удалось прочитать данные подключения."))),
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
        t("Заменить ключ")
    } else {
        t("Добавить ключ")
    };
    rsx! {
        Group { title: "Spicy Lyrics Developer API",
            note: t("Неофициальная интеграция. Без ключа используются Apple Music и LRCLIB."),
            Switch { label: t("Использовать Spicy Lyrics API"), checked: mode != SpicyMode::Disabled,
                change: move |enabled| {
                    status.set(None);
                    set_mode(if enabled { SpicyMode::CommunityFirst } else { SpicyMode::Disabled });
                },
            }
            if mode != SpicyMode::Disabled {
                SettingRow { label: t("Приоритет источников"), dropdown: true,
                    Dropdown { label: t("Приоритет источников"), value: if mode == SpicyMode::FillGaps { "gaps" } else { "community" },
                        options: [
                            DropdownOption::new("community", t("Сначала сообщество")),
                            DropdownOption::new("gaps", t("Дополнять Apple Music")),
                        ].into(),
                        change: move |value: String| set_mode(if value == "gaps" { SpicyMode::FillGaps } else { SpicyMode::CommunityFirst }),
                    }
                }
            }
            SettingRow { label: t("Публикуемый ключ"),
                hint: t("Поддерживается ключ sl_pk_ с разрешением запросов без Origin."),
                SecretInput { service: crate::credentials::Service::SpicyLyrics,
                    label: secret_label,
                    save: move |key: Zeroizing<String>| {
                        status.set(None);
                        spawn(async move {
                            match tokio::task::spawn_blocking(move || spicy::save_key(&key)).await {
                                Ok(Ok(())) => {
                                    has_key.set(Some(true));
                                    status.set(Some(t("Ключ сохранён.")));
                                    refresh();
                                }
                                Ok(Err(error)) => status.set(Some(error.message())),
                                Err(_) => status.set(Some(t("Не удалось сохранить ключ."))),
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
                                    Ok(()) => t("Ключ проверен."),
                                    Err(error) => error.message(),
                                }));
                                checking.set(false);
                            });
                        },
                        if checking() { {t("Проверяем…")} } else { {t("Проверить ключ")} }
                    }
                    button { class: "button", disabled: checking(),
                        onclick: move |_| {
                            if checking() { return; }
                            checking.set(true);
                            spawn(async move {
                                match tokio::task::spawn_blocking(spicy::remove_key).await {
                                    Ok(Ok(())) => {
                                        has_key.set(Some(false));
                                        status.set(Some(t("Ключ удалён.")));
                                        refresh();
                                    }
                                    Ok(Err(error)) => status.set(Some(error.message())),
                                    Err(_) => status.set(Some(t("Не удалось удалить ключ."))),
                                }
                                checking.set(false);
                            });
                        },
                        {t("Удалить ключ")}
                    }
                }
                button { class: "button", onclick: move |_| { crate::desktop::open_external("https://developers.spicylyrics.org/"); }, {t("Портал разработчика")} }
            }
            if let Some(message) = status() {
                p { class: "connection-status", role: "status", "{message}" }
            } else if saved {
                p { class: "connection-status", role: "status", {t("Ключ сохранён")} }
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
            match crate::file_dialog::modal(move || crate::credentials::prompt(service)).await {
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
                onkeydown: move |event| if activation_key(&event) { keyboard(); },
                "{label}"
            }
            if failed() { small { role: "alert", {t("Не удалось открыть защищённый ввод.")} } }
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
    #[props(default)] field: bool,
    children: Element,
) -> Element {
    rsx! {
        div { class: "setting-row", "data-layout": if dropdown { Some("dropdown") } else { field.then_some("field") },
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
    #[props(default)] disabled: bool,
    change: EventHandler<bool>,
) -> Element {
    rsx! {
        div { class: "setting-row", "data-disabled": disabled.to_string(),
            SettingText { label, hint }
            button { class: "toggle-switch", r#type: "button", role: "switch", "aria-checked": checked.to_string(), "aria-label": label,
                disabled,
                onclick: move |_| if !disabled { change.call(!checked) },
                onkeydown: move |event| {
                    if !disabled && activation_key(&event) { change.call(!checked); }
                },
                span { class: "switch-knob", "aria-hidden": "true" }
            }
        }
    }
}

#[component]
fn VolumeSetting() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.playback.read();
    let volume = ui.player.peek().effective_volume();
    let percent = crate::i18n::percent(volume.round() as u32);
    rsx! {
        SettingRow { label: t("Громкость"),
            span { class: "setting-value", "{percent}" }
            Slider { min: 0.0, max: 100.0, step: 1.0, value: f64::from(volume), label: t("Громкость"),
                value_text: Some(percent.clone()),
                change: move |value| {
                    let mut state = ui.player;
                    state.write().set_volume(value as f32);
                    ui.changed(false);
                },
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
    let selected_device = if player.settings.audio_device_id.trim().is_empty() {
        "default".to_owned()
    } else {
        player.settings.audio_device_id.clone()
    };
    let device_selection_disabled = player.device_selection_supported == Some(false);
    let exclusive_disabled = player.exclusive_mode_supported == Some(false);
    let device_missing = selected_device != "default"
        && !player.audio_devices.iter().any(|d| d.id == selected_device);
    let mut device_options: Vec<DropdownOption> = player
        .audio_devices
        .iter()
        .map(|device| {
            let label = if device.id == "default" {
                t("Системное устройство по умолчанию").to_owned()
            } else if device.default {
                tf("{} (по умолчанию)", &[&device.name])
            } else {
                device.name.clone()
            };
            DropdownOption::new(device.id.clone(), label)
        })
        .collect();
    if device_options.is_empty() {
        device_options.push(DropdownOption::new(
            "default",
            t("Системное устройство по умолчанию"),
        ));
    }
    if device_missing {
        device_options.push(
            DropdownOption::new(
                selected_device.clone(),
                t("Отключённое устройство (переход на системное)"),
            )
            .disabled(true),
        );
    }
    let wasapi_exclusive = player.settings.wasapi_exclusive;
    let selected_device_for_toggle = selected_device.clone();
    rsx! {
        Group { title: t("Звук"),
            VolumeSetting {}
            Switch { label:t("Ночной режим"),hint:t("Смягчает громкие звуки и приподнимает тихие. Действует на оба канала."),
                checked:player.settings.eq.night, disabled:player.equalizer_supported==Some(false),
                change:move |enabled|ui.update(|p|{p.settings.eq.night=enabled;p.sync_equalizer();}),
            }
            SettingRow { label: t("Нормализация громкости"), dropdown: true,
                hint: if player.normalization_supported == Some(false) {
                    t("Для нормализации обновите Native Core из полного архива Juniper Music.")
                } else {
                    t("Выравнивает громкость песен. При первом прослушивании уровень уточняется по ходу песни. На радио не действует.")
                },
                Dropdown { label: t("Нормализация громкости"), value: player.settings.normalization.wire(),
                    disabled: player.normalization_supported == Some(false),
                    change: move |value: String| if let Some(mode) = Normalization::ALL.into_iter().find(|mode| mode.wire() == value) {
                        ui.update(|p| {
                            p.settings.normalization = mode;
                            p.send(Command::Normalization(mode));
                            p.changed();
                        });
                    },
                    options: Normalization::ALL.into_iter().map(|mode| DropdownOption::new(mode.wire(), mode.label())).collect(),
                }
            }
            SettingRow {
                label: t("Плавный переход"),
                hint: match player.settings.crossfade_mode {
                    crate::model::CrossfadeMode::Auto => {
                        t("AutoMix готовит следующую песню заранее и сводит её с концом текущей. При нажатии «Далее» трек переключается сразу.")
                    }
                    _ => t("Кроссфейд накладывает начало следующего трека на конец текущего. В режиме Gapless треки идут подряд без паузы."),
                },
                dropdown: true,
                Dropdown {
                    label: t("Плавный переход"),
                    value: player.settings.crossfade_mode.wire(),
                    change: move |value: String| {
                        if let Some(mode) = crate::model::CrossfadeMode::from_wire(&value) {
                            ui.update(|p| {
                                let sec = if p.settings.crossfade >= crate::model::CROSSFADE_MIN {
                                    p.settings.crossfade
                                } else {
                                    6
                                };
                                p.set_crossfade(mode, sec);
                            });
                        }
                    },
                    options: crate::model::CrossfadeMode::ALL
                        .into_iter()
                        .map(|mode| DropdownOption::new(mode.wire(), mode.label()))
                        .collect(),
                }
            }
            if player.settings.crossfade_mode == crate::model::CrossfadeMode::Manual {
                SettingRow {
                    label: t("Длительность перехода"),
                    hint: t("От 2 до 12 секунд."),
                    dropdown: true,
                    Dropdown {
                        label: t("Длительность перехода"),
                        value: player
                            .settings
                            .crossfade
                            .clamp(crate::model::CROSSFADE_MIN, crate::model::CROSSFADE_MAX)
                            .to_string(),
                        change: move |value: String| {
                            if let Ok(seconds) = value.parse::<u8>() {
                                ui.update(|p| p.set_crossfade(crate::model::CrossfadeMode::Manual, seconds));
                            }
                        },
                        options: (crate::model::CROSSFADE_MIN..=crate::model::CROSSFADE_MAX)
                            .step_by(2)
                            .map(|seconds| DropdownOption::new(seconds.to_string(), tf("{} с", &[&seconds])))
                            .collect(),
                    }
                }
            }
            Switch {
                label: t("Пауза при отключении аудиоустройства"),
                hint: t("Приостанавливать воспроизведение, если наушники или колонки отключились."),
                checked: player.settings.pause_on_device_disconnect,
                change: move |checked| ui.settings(|s| s.pause_on_device_disconnect = checked),
            }
        }
        Group { title: t("Вывод звука"),
            SettingRow { label: t("Устройство воспроизведения"), dropdown: true,
                hint: if device_selection_disabled {
                    t("Для выбора устройства обновите Native Core из полного архива Juniper Music.")
                } else {
                    t("Выберите устройство вывода звука. Если выбранное устройство отключится, воспроизведение перейдёт на системное по умолчанию.")
                },
                div { class: "audio-device-control",
                    Dropdown { label: t("Устройство воспроизведения"), value: selected_device.clone(),
                        compact_label: (selected_device == "default").then(|| t("Как в системе")),
                        disabled: device_selection_disabled,
                        change: move |value: String| {
                            ui.update(|p| {
                                let exclusive = p.settings.wasapi_exclusive;
                                p.set_audio_output(value, exclusive);
                            });
                        },
                        options: device_options,
                    }
                    button { class: "button", disabled: device_selection_disabled,
                        onclick: move |_| ui.update(Player::refresh_audio_devices),
                        {t("Обновить")}
                    }
                }
            }
            Switch { label: t("Эксклюзивный режим WASAPI"),
                hint: if exclusive_disabled {
                    t("Для эксклюзивного режима обновите Native Core из полного архива Juniper Music.")
                } else {
                    t("Обходит системный микшер Windows для прямого вывода на ЦАП (Bit-Perfect). Пока режим включён, другие приложения не смогут воспроизводить звук на этом устройстве.")
                },
                checked: wasapi_exclusive,
                disabled: exclusive_disabled,
                change: move |enabled| {
                    let device = selected_device_for_toggle.clone();
                    ui.update(|p| p.set_audio_output(device, enabled));
                },
            }
        }
        super::eq_ui::EqualizerSettings {}
        Group { title: t("Качество"),
            SettingRow { label: t("Качество потока"), hint: t("Действует со следующего трека или после перемотки."), dropdown: true,
                Dropdown { label: t("Качество"), value: player.settings.quality.wire(),
                    change: move |value: String| if let Some(quality) = Quality::ALL.into_iter().find(|q| q.wire() == value) {
                        ui.settings(|s| s.quality = quality);
                    },
                    options: Quality::ALL.into_iter().map(|quality| {
                        DropdownOption::new(quality.wire(), quality.label()).disabled(quality == Quality::Aac && !supports_aac)
                    }).collect(),
                }
            }
            if matches!(player.state.status, Playback::Playing | Playback::Paused) {
                SettingRow { label: t("Текущий трек"), hint: t("Перезапустить его с новым качеством."),
                    button { class: "button", onclick: move |_| ui.update(|p| p.seek_to(p.position())), {t("Применить сейчас")} }
                }
            }
        }
        Group { title: t("Быстродействие"),
            Switch { label: t("Подготовка в фоне"), hint: t("Первый трек начинает играть быстрее."),
                checked: player.settings.prewarm,
                change: move |enabled| ui.update(|p| {
                    p.settings.prewarm = enabled;
                    p.changed();
                    p.send(Command::Prewarm(enabled));
                }),
            }
        }
        Group { title: t("Оффлайн-кэш"),
            note: Some(t("Загруженные треки хранятся в зашифрованном локальном кэше и воспроизводятся без интернета.").to_owned()),
            SettingRow {
                label: t("Размер кэша"),
                hint: {
                    let count = player.offline.entries.len() as u64;
                    let used = crate::offline::format_bytes(player.offline.total_bytes());
                    format!("{} · {used}", crate::i18n::tn(count, "{n} трек|{n} трека|{n} треков"))
                },
                button {
                    class: "button",
                    disabled: player.offline.entries.is_empty(),
                    onclick: move |_| ui.update(Player::clear_offline_cache),
                    {t("Очистить кэш")}
                }
            }
            SettingRow {
                label: t("Лимит оффлайн-кэша"),
                hint: t("При превышении лимита самые старые загруженные треки удаляются автоматически."),
                dropdown: true,
                Dropdown {
                    label: t("Лимит оффлайн-кэша"),
                    value: player.settings.offline_cache_limit_mb.to_string(),
                    change: move |value: String| {
                        if let Ok(limit) = value.parse::<u64>() {
                            ui.update(|p| p.set_offline_cache_limit(limit));
                        }
                    },
                    options: crate::offline::CACHE_LIMIT_CHOICES_MB
                        .into_iter()
                        .map(|mb| DropdownOption::new(mb.to_string(), crate::offline::format_limit_label(mb)))
                        .collect(),
                }
            }
        }
    }
}

pub(super) fn begin_login(player: &mut Player) {
    player.cancel_interruption();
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
    .then_some(t("Вход внутри приложения доступен с ядром из сборки Juniper Music."));
    rsx! {
        Group { title: "Apple Music", note: login_note.map(String::from),
            SettingRow {
                label: player.connection_message().to_string(),
                hint: (!account_region.is_empty()).then(|| tf("Регион аккаунта · {}", &[&account_region.to_uppercase()])),
                if connecting { super::controls::Loading { label: "", inline: true } }
                if embedded_auth && matches!(player.connection, Connection::SignedOut { .. } | Connection::Ready { catalog_error: Some(crate::catalog::ApiError::Authorization | crate::catalog::ApiError::NoSession), .. }) {
                    button { class: "button primary", onclick: move |_| ui.update(begin_login), {t("Войти")} }
                } else if embedded_auth {
                    button { class: "button", onclick: move |_| ui.update(begin_login), {t("Сменить аккаунт")} }
                }
            }
            SettingRow { label: t("Регион обзора"), hint: player.stores_error.map(|error| error.message().to_string()).or(Some(t("Чей каталог показывать в «Обзоре».").into())), dropdown: true,
                Dropdown { label: t("Регион обзора"), value: player.settings.region.clone(), disabled: player.stores.is_empty(),
                    confirm_selection: true,
                    change: move |value: String| ui.update(|p| {
                        if value == p.settings.region || (!value.is_empty() && !p.stores.iter().any(|s| s.id == value)) {
                            return;
                        }
                        p.settings.region = value;
                        p.changed();
                        if p.view == super::player::View::Browse { p.refresh(); }
                    }),
                    options: std::iter::once(DropdownOption::new("", t("По региону аккаунта")))
                        .chain((!player.settings.region.is_empty() && !player.stores.iter().any(|s| s.id == player.settings.region))
                            .then(|| DropdownOption::new(player.settings.region.clone(), player.settings.region.to_uppercase()).disabled(true)))
                        .chain(player.stores.iter().map(|store| DropdownOption::new(store.id.clone(), store.name.clone())))
                        .collect(),
                }
            }
            Switch {
                label: t("Отправлять историю прослушиваний в Apple Music"),
                hint: t("Треки будут попадать в Apple Music Replay, «Недавно слушали» и рекомендации на всех устройствах."),
                checked: player.settings.apple_play_activity,
                change: move |checked| ui.update(|p| p.set_apple_play_activity(checked)),
            }
        }
        AuthorizedDevicesGroup {}
        Group { title: t("О программе"),
            SettingRow { label: crate::model::APP_NAME, hint: t("Неофициальный клиент Apple Music."),
                span { class: "setting-value", {tf("Версия {}", &[&env!("CARGO_PKG_VERSION")])} }
            }
        }
    }
}

#[component]
fn AuthorizedDevicesGroup() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let signed_in = player.has_catalog();
    let loading = player.devices_loading;
    let deauthorizing = player.deauthorizing_device.clone();
    let devices = player.authorized_devices.clone();
    rsx! {
        Group {
            title: t("Авторизованные устройства Apple ID"),
            note: Some(t("Деавторизуйте ненужное устройство, чтобы освободить слот в лимите Apple Music.").to_owned()),
            if !signed_in {
                p { class: "device-empty subtle",
                    {t("Войдите в Apple Music, чтобы просматривать авторизованные устройства.")}
                }
            } else {
                if loading {
                    div { class: "device-loading",
                        super::controls::Loading { label: t("Обновить список устройств"), inline: true }
                    }
                } else if let Some(Ok(list)) = devices {
                    if list.is_empty() {
                        p { class: "device-empty subtle", {t("Список устройств пуст.")} }
                    } else {
                        for device in list {
                            {
                                let dev_id = device.id.clone();
                                let busy = deauthorizing.as_deref() == Some(dev_id.as_str());
                                let dev_for_click = device.clone();
                                let mut meta_parts = vec![device.device_type.clone(), device.id.clone()];
                                if let Some(date) = &device.authorized_at {
                                    meta_parts.push(date.clone());
                                }
                                let meta = meta_parts.join(" · ");
                                rsx! {
                                    div { key: "dev-{dev_id}", class: "setting-row device-row",
                                        div { class: "setting-text",
                                            span { class: "setting-label device-label",
                                                span { "{device.name}" }
                                                if device.is_current {
                                                    span { class: "device-badge", {t("Это устройство")} }
                                                }
                                            }
                                            span { class: "setting-hint", "{meta}" }
                                        }
                                        button {
                                            class: "button device-deauth-btn",
                                            disabled: busy || deauthorizing.is_some(),
                                            onclick: move |_| ui.update(|p| p.request_deauthorize_device(dev_for_click.clone())),
                                            {t("Деавторизовать")}
                                        }
                                    }
                                }
                            }
                        }
                    }
                } else if let Some(Err(error)) = devices {
                    p { class: "device-empty", role: "alert", "{error.message()}" }
                } else {
                    p { class: "device-empty subtle", {t("Список устройств пуст.")} }
                }
                div { class: "group-actions",
                    button {
                        class: "button",
                        disabled: loading,
                        onclick: move |_| ui.update(Player::load_authorized_devices),
                        {t("Обновить список устройств")}
                    }
                    button {
                        class: "button",
                        onclick: move |_| { crate::desktop::open_external(crate::catalog::APPLE_MANAGE_DEVICES_URL); },
                        {t("Управление в браузере")}
                    }
                }
            }
        }
    }
}

/// What the status of the presence says, and whether it is a problem.
fn discord_status(status: Status, custom: bool) -> (&'static str, &'static str, Option<&'static str>) {
    match status {
        Status::Connected => (t("Подключено"), "ok", Some(t("Трек виден в вашем профиле, пока играет музыка."))),
        Status::NotRunning => (t("Discord не запущен"), "waiting", Some(t("Подключимся сами, когда Discord откроется."))),
        Status::Rejected if custom => (t("Discord не принял ID"), "error", Some(t("Проверьте свой ID приложения в разделе «Дополнительно»."))),
        Status::Rejected => (t("Discord не принял ID"), "error", Some(t("Попробуем ещё раз через минуту."))),
        Status::Off | Status::Connecting => (t("Подключаемся…"), "waiting", None),
    }
}

#[component]
fn DiscordSettings() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let mut status = use_signal(|| *discord::status().borrow());
    use_future(move || async move {
        let mut updates = discord::status();
        loop {
            status.set(*updates.borrow_and_update());
            if updates.changed().await.is_err() {
                break;
            }
        }
    });
    let player = ui.player.peek();
    let enabled = player.settings.discord_enabled;
    let raw = player.settings.discord_id.trim().to_owned();
    let custom = discord::custom_application_id(&player.settings).is_some();
    let (state, tone, detail) = discord_status(status(), custom);
    let id_hint = if custom {
        t("Используется вместо встроенного приложения Juniper Music.")
    } else if !raw.is_empty() && raw != discord::built_in_application_id() {
        t("Это не ID приложения — используется встроенный.")
    } else {
        t("Необязательно. Пустое поле — приложение Juniper Music.")
    };
    rsx! {
        section { class: "group-card discord-status", "aria-label": t("Статус в Discord"),
            Switch { label: t("Показывать трек в Discord"), hint: t("Название, исполнитель и обложка в вашем профиле."),
                checked: enabled, change: move |checked| ui.settings(|s| s.discord_enabled = checked) }
            if enabled {
                SettingRow { label: t("Подключение"), hint: detail.map(str::to_owned),
                    span { class: "status-badge", "data-tone": tone, role: "status",
                        i { "aria-hidden": "true" }
                        "{state}"
                    }
                }
            }
        }
        if enabled {
            {
                let fmt = player.settings.discord_format.clone();
                let sample_track = player.settings.queue.current.as_ref();
                let preview_quality = player
                    .state
                    .format
                    .as_ref()
                    .and_then(|f| f.quality())
                    .unwrap_or_else(|| player.settings.quality.label());
                let vars = discord::TemplateVars {
                    title: sample_track.map_or("Starlight", |t| t.title.as_str()),
                    artist: sample_track.map_or("Muse", |t| t.artist.as_str()),
                    album: sample_track.map_or("Black Holes and Revelations", |t| t.album.as_str()),
                    quality: preview_quality,
                    year: sample_track.map_or("2006", |t| t.year.as_str()),
                };
                let (preview_line1, preview_line2, preview_large) = discord::format_song_lines(&fmt, &vars);
                let is_default = fmt == crate::model::DiscordFormatSettings::default();
                let status_line = match fmt.status_display {
                    crate::model::DiscordStatusDisplay::Artist => preview_line2.as_str(),
                    crate::model::DiscordStatusDisplay::Title => preview_line1.as_str(),
                    crate::model::DiscordStatusDisplay::AppName => crate::model::APP_NAME,
                };
                rsx! {
                    Group {
                        title: t("Формат статуса"),
                        note: Some(t("Доступные подстановки: {title}, {artist}, {album}, {quality}, {year}.").to_owned()),
                        div { class: "discord-preview", title: tf("Слушает {}", &[&status_line]),
                            span { class: "discord-wave", "aria-hidden": "true", Glyph { name: "audio-wave" } }
                            div { class: "discord-preview-text",
                                strong { "{preview_line1}" }
                                if !preview_line2.is_empty() { span { "{preview_line2}" } }
                                if !preview_large.is_empty() { span { "{preview_large}" } }
                            }
                            if !is_default {
                                button {
                                    class: "button discord-reset",
                                    onclick: move |_| ui.settings(|s| s.discord_format = crate::model::DiscordFormatSettings::default()),
                                    {t("Сбросить формат")}
                                }
                            }
                        }
                        SettingRow { label: t("Заголовок"), field: true,
                            span { class: "native-field discord-template-field",
                                input {
                                    r#type: "text",
                                    maxlength: "128",
                                    "aria-label": t("Заголовок"),
                                    value: "{fmt.line1_template}",
                                    onkeydown: move |event| event.stop_propagation(),
                                    oninput: move |event| ui.settings(|s| s.discord_format.line1_template = event.value()),
                                }
                            }
                        }
                        SettingRow { label: t("Подзаголовок"), field: true,
                            span { class: "native-field discord-template-field",
                                input {
                                    r#type: "text",
                                    maxlength: "128",
                                    "aria-label": t("Подзаголовок"),
                                    value: "{fmt.line2_template}",
                                    onkeydown: move |event| event.stop_propagation(),
                                    oninput: move |event| ui.settings(|s| s.discord_format.line2_template = event.value()),
                                }
                            }
                        }
                        SettingRow { label: t("Подпись обложки"), field: true,
                            span { class: "native-field discord-template-field",
                                input {
                                    r#type: "text",
                                    maxlength: "128",
                                    "aria-label": t("Подпись обложки"),
                                    value: "{fmt.large_text_template}",
                                    onkeydown: move |event| event.stop_propagation(),
                                    oninput: move |event| ui.settings(|s| s.discord_format.large_text_template = event.value()),
                                }
                            }
                        }
                        SettingRow { label: t("В списке участников"), dropdown: true,
                            Dropdown {
                                label: t("В списке участников"),
                                value: fmt.status_display.key(),
                                change: move |value: String| {
                                    if let Some(mode) = crate::model::DiscordStatusDisplay::from_key(&value) {
                                        ui.settings(|s| s.discord_format.status_display = mode);
                                    }
                                },
                                options: crate::model::DiscordStatusDisplay::ALL
                                    .into_iter()
                                    .map(|mode| DropdownOption::new(mode.key(), mode.label()))
                                    .collect(),
                            }
                        }
                        SettingRow { label: t("Таймер трека"), dropdown: true,
                            Dropdown {
                                label: t("Таймер трека"),
                                value: fmt.timer_mode.key(),
                                change: move |value: String| {
                                    if let Some(mode) = crate::model::DiscordTimerMode::from_key(&value) {
                                        ui.settings(|s| s.discord_format.timer_mode = mode);
                                    }
                                },
                                options: crate::model::DiscordTimerMode::ALL
                                    .into_iter()
                                    .map(|mode| DropdownOption::new(mode.key(), mode.label()))
                                    .collect(),
                            }
                        }
                        Switch {
                            label: t("Кнопка «Слушать в Apple Music»"),
                            checked: fmt.show_button,
                            change: move |checked| ui.settings(|s| s.discord_format.show_button = checked),
                        }
                    }
                }
            }
        }
        Disclosure { label: t("Дополнительно"), hint: t("Своё приложение Discord вместо встроенного."), open: !raw.is_empty(),
            SettingRow { label: t("ID приложения"), field: true, hint: id_hint,
                span { class: "native-field id-field",
                    Placeholder { text: t("Встроенный"), shown: raw.is_empty() }
                    input { r#type: "text", maxlength: "20", inputmode: "numeric", placeholder: t("Встроенный"),
                        "aria-label": t("Свой ID приложения Discord"),
                        value: "{player.settings.discord_id}", onkeydown: move |event| event.stop_propagation(),
                        oninput: move |event| ui.settings(|s| s.discord_id = event.value().trim().to_owned()),
                    }
                }
            }
            SettingRow { label: "Discord Developer Portal", hint: t("Здесь создаётся своё приложение и его ID."),
                if !raw.is_empty() {
                    button { class: "button", onclick: move |_| ui.settings(|s| s.discord_id.clear()), {t("Сбросить")} }
                }
                button { class: "button", onclick: move |_| { crate::desktop::open_external("https://discord.com/developers/applications"); }, {t("Открыть")} }
            }
        }
    }
}

/// A card whose rows stay folded under a title row until it is opened.
#[component]
fn Disclosure(label: &'static str, hint: &'static str, open: bool, children: Element) -> Element {
    let mut expanded = use_signal(|| open);
    let shown = expanded();
    rsx! {
        section { class: "setting-group disclosure",
            div { class: "group-card",
                button { class: "setting-row disclosure-toggle", r#type: "button", "aria-expanded": shown.to_string(),
                    onclick: move |_| expanded.set(!shown),
                    SettingText { label, hint: Some(hint.to_owned()) }
                    Glyph { name: "down" }
                }
                if shown { {children} }
            }
        }
    }
}

pub(super) fn cancel_login(player: &mut Player) {
    player.cancel_interruption();
    player.send(Command::AuthCancel);
    player.login = Default::default();
}

#[component]
pub(super) fn SignIn() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let stage = player.login.stage;
    let error = player.login.error;
    rsx! {
        Modal { title: t("Вход в Apple Music"),
            dismiss: move |_| ui.update(cancel_login),
            if let Some(error) = error {
                p { class: "subtle", role: "alert", "{error}" }
                button { class: "button primary", onclick: move |_| ui.update(begin_login), {t("Попробовать ещё раз")} }
            } else if stage == Some(AuthStage::Credentials) {
                NativeAppleCredentials {}
            } else if stage == Some(AuthStage::Code) {
                NativeAppleCode {}
            } else {
                super::controls::Loading {
                    label: match stage {
                        Some(AuthStage::Verifying) => t("Проверяем код…"),
                        Some(AuthStage::Session) => t("Сохраняем сессию…"),
                        _ => t("Подключаемся к Apple Music…"),
                    },
                }
            }
        }
    }
}

#[component]
fn NativeAppleCredentials() -> Element {
    use_effect(|| super::shell::focus("apple-account"));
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
            match crate::file_dialog::modal(crate::credentials::prompt_apple_password).await {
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
            label { {t("Почта или телефон")},
                input { id: "apple-account", r#type: "text", name: "account", maxlength: "256", autocomplete: "off",
                    oninput: move |event| account.set(Zeroizing::new(event.value())),
                    onkeydown: move |event| if event.key() == Key::Enter && activation_key(&event) { submit(); },
                }
            }
            button { class: "button primary", disabled: !enabled, onclick: move |_| click(),
                onkeydown: move |event| if activation_key(&event) { keyboard(); },
                {t("Ввести пароль")}
            }
            if failed() { p { class: "subtle", role: "alert", {t("Не удалось открыть защищённый ввод.")} } }
        }
    }
}

#[component]
fn NativeAppleCode() -> Element {
    use_effect(|| super::shell::focus("apple-code"));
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
            label { {t("Шестизначный код с доверенного устройства")},
                input { id: "apple-code", r#type: "text", name: "code", inputmode: "numeric", autocomplete: "off", maxlength: "6",
                    oninput: move |event| code.set(Zeroizing::new(event.value())),
                    onkeydown: move |event| if event.key() == Key::Enter && activation_key(&event) { submit(); },
                }
            }
            button { class: "button primary", disabled: !valid_apple_code(&code.read()), onclick: move |_| submit(),
                onkeydown: move |event| if activation_key(&event) { submit(); },
                {t("Подтвердить")}
            }
        }
    }
}

fn valid_apple_code(value: &str) -> bool {
    value.len() == 6 && value.bytes().all(|byte| byte.is_ascii_digit())
}

/// Shows `path` selected in Explorer.
fn reveal_file(path: &std::path::Path) {
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer").arg(format!("/select,{}", path.display())).spawn();
    #[cfg(not(windows))]
    reveal_folder(path.parent().unwrap_or(path));
}

fn reveal_folder(folder: &std::path::Path) {
    let _ = std::fs::create_dir_all(folder);
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer").arg(folder).spawn();
    #[cfg(not(windows))]
    let _ = std::process::Command::new("xdg-open").arg(folder).spawn();
}

#[cfg(test)]
mod tests {
    use super::Category;

    #[test]
    fn the_section_search_finds_pages_by_their_settings() {
        let found = |filter: &str| Category::ALL.into_iter().filter(|item| item.matches(filter, false)).collect::<Vec<_>>();
        assert_eq!(found(""), Category::ALL);
        assert!(found("закреплённому").is_empty());
        assert!(Category::Appearance.matches("закреплённому", true));
        assert_eq!(found("discord"), [Category::Discord]);
        assert_eq!(found("клавиши"), [Category::General]);
        assert_eq!(found("громкость"), [Category::Playback]);
        assert!(found("акцент").contains(&Category::Appearance));
        assert_eq!(found("масштаб интерфейса"), [Category::Appearance]);
        assert_eq!(found("таймер трека"), [Category::Discord]);
        assert_eq!(found("подпись обложки"), [Category::Discord]);
        assert_eq!(found("last.fm"), [Category::Extensions]);
        assert_eq!(found("устройство воспроизведения"), [Category::Playback]);
        for query in ["кэш", "очистить кэш", "offline cache", "loudness normalization"] {
            assert_eq!(found(query), [Category::Playback], "{query}");
        }
        assert!(found("нет такого").is_empty());
    }

    mod window {
        use super::super::*;
        use crate::desktop::{
            controls,
            search::Search,
            shell::{ElementRect, Headless},
        };
        use std::cell::Cell;

        thread_local! {
            static UI: Cell<Option<Ui>> = const { Cell::new(None) };
            /// The window width and the content breakpoints it crosses.
            static SIZE: Cell<(u32, &'static str)> = const { Cell::new((1100, "")) };
        }

        fn app() -> Element {
            let player = use_hook(|| {
                CopyValue::new(Player::from_settings(crate::model::Settings::default(), Default::default(), None))
            });
            let ui = use_context_provider(|| Ui {
                player,
                structure: Signal::new(0),
                playback: Signal::new(0),
                queue: Signal::new(0),
                rail: Signal::new(None),
                menu: Signal::new(None),
                search: Signal::new(Search::default()),
            });
            UI.set(Some(ui));
            controls::use_overlay();
            let (width, breakpoints) = SIZE.get();
            let content = f64::from(width) - 80.0;
            rsx! {
                div { class: "app", "data-renderer": "native", "data-content-width": breakpoints,
                    style: "--window-width:{width}px;--window-height:740px;--cq:{content / 100.0}px;display:block;overflow:auto;",
                    main { class: "content settings-content split-content", style: "height:100%;padding:20px 40px;", Preferences { connections: false } }
                }
            }
        }

        fn render(width: u32, breakpoints: &'static str) -> (Headless, tokio::runtime::Runtime) {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            SIZE.set((width, breakpoints));
            let doc = {
                let _guard = runtime.enter();
                Headless::new(app, width, 740)
            };
            (doc, runtime)
        }

        fn sized(rect: Option<ElementRect>, what: &str) -> ElementRect {
            let rect = rect.unwrap_or_else(|| panic!("{what} is missing"));
            assert!(rect.width >= 1.0 && rect.height >= 1.0, "{what} has no size: {rect:?}");
            rect
        }

        fn click(doc: &mut Headless, selector: &str) {
            let rect = sized(doc.rect(selector), selector);
            doc.click(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0);
        }

        #[test]
        fn every_settings_page_renders_with_sized_controls() {
            let (mut doc, runtime) = render(1100, "");
            let _guard = runtime.enter();
            let nav = sized(doc.rect(".settings-nav"), "the section list");
            let detail = sized(doc.rect(".settings-detail"), "the page");
            assert!(detail.x >= nav.x + nav.width, "the page sits beside the list: {nav:?} {detail:?}");
            assert_eq!(doc.text(".settings-heading h2").as_deref(), Some("Основные"));

            for category in Category::ALL {
                let key = category.key();
                click(&mut doc, &format!(".settings-tab[data-section=\"{key}\"]"));
                assert!(doc.rect(&format!(".settings-detail[data-section=\"{key}\"]")).is_some(), "{key} opens");
                assert_eq!(doc.text(".settings-heading h2").as_deref(), Some(category.label()));
                let tab = sized(doc.rect(".settings-tab[aria-current=\"page\"]"), "the current tab");
                assert!(tab.height >= 30.0 && tab.width >= 150.0, "{tab:?}");
                let icon = sized(doc.rect(".settings-tab[aria-current='page'] .settings-icon .glyph"), "the section icon");
                assert!(icon.width >= 18.0 && icon.width <= tab.height);
                assert!(doc.rect(".settings-header .settings-icon").is_none());
                if category != Category::Extensions {
                    let card = sized(doc.rect(".settings-detail .group-card"), "a card");
                    let row = sized(doc.rect(".settings-detail .group-card > .setting-row"), "a row");
                    assert!(row.height >= 40.0 && row.x > card.x && row.x + row.width < card.x + card.width + 0.5, "{row:?} in {card:?}");
                }
                for (selector, width, height) in [
                    (".settings-detail .toggle-switch", 30.0, 18.0),
                    (".settings-detail .native-select", 150.0, 30.0),
                    (".settings-detail .native-slider", 100.0, 18.0),
                    (".settings-detail .theme-choice", 90.0, 50.0),
                    (".settings-detail .market-card", 500.0, 90.0),
                ] {
                    if let Some(rect) = doc.rect(selector) {
                        assert!(rect.width >= width && rect.height >= height, "{selector} on {key}: {rect:?}");
                    }
                }
            }
            assert!(doc.rect(".settings-detail[data-section=\"playback\"] .native-slider").is_none());
            click(&mut doc, ".settings-tab[data-section=\"playback\"]");
            sized(doc.rect(".settings-detail .native-slider"), "the volume slider");
            assert_eq!(doc.text(".settings-detail .setting-value").as_deref(), Some("25 %"));
            let ui = UI.get().unwrap();
            doc.update(|| ui.transport(|p| p.set_volume(67.0)));
            assert_eq!(doc.text(".settings-detail .setting-value").as_deref(), Some("67 %"));
            assert!(doc.rect(".settings-detail .native-slider[aria-valuenow='67']").is_some());
        }

        #[test]
        fn discord_is_one_switch_with_its_own_id_folded_away() {
            let (mut doc, runtime) = render(1100, "");
            let _guard = runtime.enter();
            let ui = UI.get().unwrap();
            click(&mut doc, ".settings-tab[data-section=\"discord\"]");
            let switch = sized(doc.rect(".settings-detail .toggle-switch"), "the Discord switch");
            let row = sized(doc.rect(".settings-detail .group-card > .setting-row"), "the switch row");
            let label = sized(doc.rect(".settings-detail .setting-label"), "the switch label");
            let card = sized(doc.rect(".settings-detail .group-card"), "the card");
            let inset = card.x + card.width - (switch.x + switch.width);
            assert!((18.0..=20.0).contains(&inset), "the switch sits on the right: {switch:?} {card:?}");
            assert!(label.x < switch.x && (label.x - row.x).abs() <= 1.0, "{label:?} {row:?}");
            assert_eq!(doc.text(".settings-detail .setting-label").as_deref(), Some("Показывать трек в Discord"));
            let badge = sized(doc.rect(".status-badge"), "the connection state");
            assert!(badge.width > 40.0);
            assert!(doc.rect(".id-field").is_none(), "the custom ID stays folded");

            doc.scroll(".settings-detail", 0., 1000.);
            let toggle = sized(doc.rect(".disclosure-toggle"), "advanced settings");
            let detail = sized(doc.rect(".settings-detail"), "the scroll pane");
            assert!(toggle.y >= detail.y && toggle.y + toggle.height <= detail.y + detail.height + 1.);
            click(&mut doc, ".disclosure-toggle");
            let field = sized(doc.rect(".id-field"), "the ID field");
            let input = sized(doc.rect(".id-field input"), "the ID input");
            assert!(field.width >= 150.0 && input.height >= 20.0, "{field:?} {input:?}");
            click(&mut doc, ".disclosure-toggle");
            assert!(doc.rect(".id-field").is_none());

            doc.scroll(".settings-detail", 0., -1000.);
            click(&mut doc, ".settings-detail .toggle-switch");
            assert!(!doc.update(|| ui.player.peek().settings.discord_enabled));
            assert!(doc.rect(".status-badge").is_none());
            doc.update(|| ui.settings(|s| s.discord_id = "1234567890123456789".into()));
            click(&mut doc, ".settings-tab[data-section=\"general\"]");
            click(&mut doc, ".settings-tab[data-section=\"discord\"]");
            sized(doc.rect(".id-field"), "a custom ID opens the field with the page");
        }

        #[test]
        fn opening_themes_from_filtered_appearance_reaches_the_catalogue() {
            let (mut doc, runtime) = render(1100, "");
            let _guard = runtime.enter();
            click(&mut doc, ".settings-nav input");
            for ch in "цвет".chars() {
                doc.key(Key::Character(ch.to_string()), Modifiers::empty());
            }
            assert!(doc.rect(".settings-tab[data-section='extensions']").is_none());
            click(&mut doc, ".theme-catalogue");
            assert!(doc.rect(".market-tab[data-tab='themes'][aria-selected='true']").is_some());
            assert_eq!(doc.rects(".settings-tab").len(), Category::ALL.len());
            doc.assert_tree_consistent();
        }

        #[test]
        fn discord_preview_never_invents_a_year_for_a_real_track() {
            let (mut doc, runtime) = render(1100, "");
            let _guard = runtime.enter();
            let ui = UI.get().unwrap();
            doc.update(|| ui.settings(|s| {
                s.discord_enabled = true;
                s.discord_format.line1_template = "{title} · {year}".into();
                s.queue.current = Some(crate::model::Track { title: "Unknown year".into(), ..Default::default() });
            }));
            click(&mut doc, ".settings-tab[data-section='discord']");
            assert_eq!(doc.text(".discord-preview strong").as_deref(), Some("Unknown year"));
        }

        #[test]
        fn discord_fields_stay_aligned_while_editing_and_changing_songs() {
            for (width, breaks) in [(1180, ""), (740, "690 790"), (490, "430 515 525 640 690 790")] {
                let (mut doc, runtime) = render(width, breaks);
                let _guard = runtime.enter();
                let ui = UI.get().unwrap();
                if width == 490 { click(&mut doc, ".settings-picker"); }
                click(&mut doc, ".settings-tab[data-section='discord']");
                let detail = doc.rect(".settings-detail").unwrap();
                let fields = |doc: &Headless| {
                    let mut controls = doc.rects(".discord-template-field");
                    controls.extend(doc.rects(".settings-detail .native-select"));
                    assert_eq!(controls.len(), 5);
                    let first = &controls[0];
                    for field in &controls {
                        assert!(field.width >= 150.0 && field.height >= 32.0, "{width}: {field:?}");
                        assert!((first.x - field.x).abs() < 1.0 && (first.width - field.width).abs() < 1.0
                            && (first.height - field.height).abs() < 1.0, "{width}: {first:?} vs {field:?}");
                        assert!(field.x >= detail.x && field.x + field.width <= detail.x + detail.width + 0.5);
                    }
                    controls.iter().map(|field| field.y.round() as i32).collect::<Vec<_>>()
                };
                let original = fields(&doc);
                let bottom = doc.rect(".disclosure-toggle").unwrap().y;
                doc.update(|| ui.settings(|s| {
                    s.discord_format.line2_template.clear();
                    s.discord_format.large_text_template.clear();
                    s.queue.current = Some(crate::model::Track {
                        title: "Трек с очень длинным названием ".repeat(30),
                        ..Default::default()
                    });
                }));
                assert!(doc.rect(".discord-reset").is_some());
                assert_eq!(original, fields(&doc));
                assert!((bottom - doc.rect(".disclosure-toggle").unwrap().y).abs() < 0.5);
                if width >= 740 {
                    click(&mut doc, ".discord-reset");
                    assert!(doc.rect(".discord-reset").is_none());
                    click(&mut doc, ".discord-template-field input");
                    doc.key(Key::Character("x".into()), Modifiers::empty());
                    assert!(ui.player.peek().settings.discord_format.line1_template.contains('x'));
                    assert_eq!(original, fields(&doc));
                }
                doc.assert_tree_consistent();
            }
        }

        #[test]
        fn narrow_windows_put_the_sections_above_the_page() {
            let (mut doc, runtime) = render(560, "515 525 640 690 790");
            let _guard = runtime.enter();
            let nav = sized(doc.rect(".settings-nav"), "the section list");
            let detail = sized(doc.rect(".settings-detail"), "the page");
            assert!(detail.y >= nav.y + nav.height - 0.5, "{nav:?} above {detail:?}");
            assert!(detail.y < 120.0, "{detail:?}");
            click(&mut doc, ".settings-picker");
            let first = sized(doc.rect(".settings-tab[data-section=\"general\"]"), "a tab");
            let second = sized(doc.rect(".settings-tab[data-section=\"playback\"]"), "a tab");
            assert!((first.y - second.y).abs() < 1.0 && second.x > first.x, "two columns: {first:?} {second:?}");
            click(&mut doc, ".settings-tab[data-section='general']");
            let select = sized(doc.rect(".settings-detail .native-select"), "the start page dropdown");
            assert!(select.x + select.width <= detail.x + detail.width + 0.5, "{select:?} in {detail:?}");
        }

        #[test]
        fn ui_scaling_recomputes_layout_across_75_100_and_150_percent() {
            let (mut doc, runtime) = render(1200, "");
            let _guard = runtime.enter();
            let ui = UI.get().unwrap();
            let window = doc
                .update(|| dioxus::dioxus_core::consume_context_from_scope::<crate::desktop::shell::Window>(dioxus::dioxus_core::ScopeId::APP))
                .expect("window");

            let at_100 = window.viewport();
            assert!((at_100[0] - 1200.0).abs() < 1.0);

            doc.update(|| {
                ui.settings(|s| s.ui_scale = 1.5);
                window.set_zoom(1.5);
            });
            let at_150 = window.viewport();
            assert!((at_150[0] - 800.0).abs() < 1.0, "expected 800 CSS px at 150%, got {at_150:?}");

            doc.update(|| {
                ui.settings(|s| s.ui_scale = 0.75);
                window.set_zoom(0.75);
            });
            let at_75 = window.viewport();
            assert!((at_75[0] - 1600.0).abs() < 1.0, "expected 1600 CSS px at 75%, got {at_75:?}");

            // Clicking a settings tab at 75% still hits the element accurately.
            click(&mut doc, ".settings-tab[data-section=\"appearance\"]");
            assert_eq!(doc.text(".settings-heading h2").as_deref(), Some("Внешний вид"));
        }

        #[test]
        fn sidebar_user_opens_account_devices_and_deauthorize_requires_confirmation() {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let _guard = runtime.enter();
            let mut settings = crate::model::Settings::default();
            settings.discord_enabled = false;
            settings.collapsed = false;
            let mut p = Player::from_settings(settings, Default::default(), None);
            p.connection = crate::engine::Connection::Ready {
                store: Some("us".into()),
                aac: true,
                embedded_auth: true,
                catalog_error: None,
            };
            p.authorized_devices = Some(Ok(vec![
                crate::catalog::current_pc_device(),
                crate::catalog::AuthorizedDevice {
                    id: "dev-remote".into(),
                    name: "Old Laptop".into(),
                    device_type: "Windows PC".into(),
                    authorized_at: Some("2025-11-01".into()),
                    is_current: false,
                },
            ]));
            crate::desktop::plugins::tests::set_fixture(p);
            let mut doc = Headless::new(crate::desktop::App, 1180, 760);
            let ui = doc
                .update(|| dioxus::dioxus_core::consume_context_from_scope::<Ui>(dioxus::dioxus_core::ScopeId::APP))
                .expect("Ui");

            // Sidebar footer has User profile button on the left and Settings button on the right.
            let user_btn = sized(doc.rect(".sidebar-user-btn"), "user button");
            let settings_btn = sized(doc.rect(".sidebar-settings-btn"), "settings button");
            assert!(
                user_btn.x + user_btn.width <= settings_btn.x + 1.0,
                "user button must sit to the left of settings button: {user_btn:?} vs {settings_btn:?}"
            );

            // Clicking User opens Account & Authorized Devices (`View::Connections`).
            click(&mut doc, ".sidebar-user-btn");
            assert!(ui.player.peek().view == crate::desktop::View::Connections);
            assert_eq!(doc.rects(".device-row").len(), 2);

            // Clicking Deauthorize opens the mandatory confirmation modal.
            click(&mut doc, ".device-deauth-btn");
            assert!(doc.rect(".device-deauth-confirm").is_some());
            assert!(doc.rect(".deauth-warning").is_some());

            // Confirming deauthorizes and removes the device from the list.
            click(&mut doc, ".device-deauth-confirm");
            assert!(doc.rect(".device-deauth-confirm").is_none());
            assert_eq!(doc.rects(".device-row").len(), 1);

            // Clicking Settings gear opens general Settings (`View::Settings`).
            click(&mut doc, ".sidebar-settings-btn");
            assert!(ui.player.peek().view == crate::desktop::View::Settings);
        }
    }
}
