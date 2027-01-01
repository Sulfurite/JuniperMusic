use super::{LineOptions, SharedLyrics};
use crate::{
    i18n::{t, tf},
    model::{LyricsBackground, LyricsRenderer, LyricsRomanization},
};
use dioxus::prelude::*;

use super::super::{
    Ui,
    controls::Slider,
    preferences::{Dropdown, DropdownOption, SettingRow, Switch},
};

/// How the lines move and read: the animation, romanization and hover.
#[component]
pub(in crate::desktop) fn LyricsTextOptions(has_romanization: bool) -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let settings = &player.settings.extensions.spicy_lyrics;
    let renderer = match settings.renderer {
        LyricsRenderer::Spring => "spring",
        LyricsRenderer::Bloom => "bloom",
    };
    let romanization = if settings.romanization {
        settings.romanization_display
    } else {
        LyricsRomanization::Off
    };
    let romanization = match romanization {
        LyricsRomanization::Under => "under",
        LyricsRomanization::Replace => "replace",
        LyricsRomanization::Off => "off",
    };
    rsx! {
        SettingRow { label: t("Анимация текста"), dropdown: true,
            Dropdown { label: t("Анимация текста"), value: renderer.to_owned(),
                options: vec![DropdownOption::new("spring", "Spring"), DropdownOption::new("bloom", "Bloom")],
                change: move |value: String| ui.settings(|s| s.extensions.spicy_lyrics.renderer = if value == "bloom" { LyricsRenderer::Bloom } else { LyricsRenderer::Spring }),
            }
        }
        if has_romanization {
            SettingRow { label: t("Транслитерация"), dropdown: true,
                Dropdown { label: t("Транслитерация"), value: romanization.to_owned(),
                    options: vec![DropdownOption::new("off", t("Выключена")), DropdownOption::new("under", t("Под оригиналом")), DropdownOption::new("replace", t("Вместо оригинала"))],
                    change: move |value: String| ui.settings(|s| {
                        s.extensions.spicy_lyrics.romanization = value != "off";
                        s.extensions.spicy_lyrics.romanization_display = match value.as_str() {
                            "off" => LyricsRomanization::Off, "replace" => LyricsRomanization::Replace, _ => LyricsRomanization::Under,
                        };
                    }),
                }
            }
        }
        Switch { label: t("Выделять строку при наведении"), checked: settings.highlight_on_hover, change: move |value| ui.settings(|s| s.extensions.spicy_lyrics.highlight_on_hover = value) }
    }
}

/// What is behind the lines.
#[component]
pub(in crate::desktop) fn LyricsBackgroundOptions() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let settings = &player.settings.extensions.spicy_lyrics;
    let background = if settings.artwork_background {
        settings.background.key()
    } else {
        "none"
    };
    rsx! {
        SettingRow { label: t("Фон текста"), dropdown: true,
            Dropdown { label: t("Фон текста"), value: background.to_owned(),
                options: vec![DropdownOption::new("dynamic", t("Динамический")), DropdownOption::new("artist", t("Фото исполнителя")), DropdownOption::new("cover", t("Обложка")), DropdownOption::new("color", t("Цвета обложки")), DropdownOption::new("none", t("Без фона"))],
                change: move |value: String| ui.settings(|s| {
                    s.extensions.spicy_lyrics.artwork_background = value != "none";
                    s.extensions.spicy_lyrics.background = LyricsBackground::from_key(&value);
                }),
            }
        }
        if background == "dynamic" {
            Switch { label: t("Анимировать фон"), checked: settings.animate_background, change: move |value| ui.settings(|s| s.extensions.spicy_lyrics.animate_background = value) }
        }
        // As in Spicy Lyrics, only the still images take a blur; the dynamic one is always soft.
        if matches!(background, "artist" | "cover") {
            SettingRow { label: t("Размытие фона"),
                Slider { label: t("Размытие фона"), value: settings.background_blur, min: 0.0, max: 67.0, step: 1.0,
                    change: move |value| ui.settings(|s| s.extensions.spicy_lyrics.background_blur = value),
                }
            }
        }
    }
}

/// When the lines move: scrolling ahead and the frame rate.
#[component]
pub(in crate::desktop) fn LyricsTimingOptions() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let settings = &player.settings.extensions.spicy_lyrics;
    rsx! {
        Switch { label: t("Прокручивать чуть раньше"), checked: settings.early_scroll, change: move |value| ui.settings(|s| s.extensions.spicy_lyrics.early_scroll = value) }
        SettingRow { label: t("Частота анимации"), dropdown: true,
            Dropdown { label: t("Частота анимации"), value: if settings.frame_rate <= 30 { "30".to_owned() } else { "60".to_owned() },
                options: vec![DropdownOption::new("30", "30 FPS"), DropdownOption::new("60", "60 FPS")],
                change: move |value: String| ui.settings(|s| s.extensions.spicy_lyrics.frame_rate = if value == "30" { 30 } else { 60 }),
            }
        }
    }
}

impl LyricsBackground {
    pub(in crate::desktop) fn key(self) -> &'static str {
        match self {
            Self::Dynamic => "dynamic",
            Self::Artist => "artist",
            Self::Cover => "cover",
            Self::Color => "color",
            Self::None => "none",
        }
    }

    fn from_key(key: &str) -> Self {
        match key {
            "artist" => Self::Artist,
            "cover" => Self::Cover,
            "color" => Self::Color,
            "none" => Self::None,
            _ => Self::Dynamic,
        }
    }
}

#[component]
pub(in crate::desktop) fn TrackOffset(track: String, offset: i32) -> Element {
    let ui = use_context::<Ui>();
    rsx! {
        SettingRow { label: t("Сдвиг для этой песни"),
            span { class: "setting-value", {tf("{} мс", &[&format!("{offset:+}")])} }
            Slider { label: t("Сдвиг для этой песни"), min: -5000.0, max: 5000.0, step: 50.0,
                value: f64::from(offset), value_text: Some(tf("{} мс", &[&format!("{offset:+}")])),
                change: move |value: f64| ui.settings(|s| {
                    let offsets = &mut s.extensions.spicy_lyrics.track_offsets;
                    if value == 0.0 { offsets.remove(&track); }
                    else { offsets.insert(track.clone(), value as i32); }
                }),
            }
        }
    }
}

pub(in crate::desktop) fn static_lyrics(
    text: &str,
    size: f32,
    romanized: Option<&str>,
    translated: Option<&str>,
    options: LineOptions,
) -> Element {
    let (main, subtitle) = match options.romanization {
        LyricsRomanization::Replace if options.spicy => (romanized.unwrap_or(text), None),
        LyricsRomanization::Under if options.spicy => (text, romanized),
        _ => (text, None),
    };
    rsx! {
        p { class: "plain-lyrics", style: "font-size:{size}px", "{main}"
            if let Some(subtitle) = subtitle { span { class: "lyric-secondary", "{subtitle}" } }
            if options.spicy && options.translation && let Some(translated) = translated { span { class: "lyric-secondary", "{translated}" } }
        }
    }
}

#[component]
pub(in crate::desktop) fn Attribution(lyrics: SharedLyrics) -> Element {
    let credits = &lyrics.0.credits;
    let provider = credits.provider.label();
    let via = if credits.via_spicy && provider != "Spicy Lyrics" {
        t(" через Spicy Lyrics")
    } else {
        ""
    };
    let authors = credits.songwriters.join(", ");
    rsx! {
        footer { class: "lyric-credits",
            p { {tf("Источник текста — {}{}", &[&provider, &via])} }
            if !authors.is_empty() { p { {tf("Авторы — {}", &[&authors])} } }
            if let Some(person) = credits.uploader.as_ref() {
                p { {t("Загрузил ")} a { href: "{person.url}", onclick: {
                    let url = person.url.clone();
                    move |event: MouseEvent| { event.prevent_default(); crate::desktop::open_external(&url); }
                }, "{person.name}" } }
            }
            if let Some(person) = credits.maker.as_ref() {
                p { {t("Синхронизация — ")} a { href: "{person.url}", onclick: {
                    let url = person.url.clone();
                    move |event: MouseEvent| { event.prevent_default(); crate::desktop::open_external(&url); }
                }, "{person.name}" } }
            }
        }
    }
}

#[component]
pub(in crate::desktop) fn LyricsBackdrop(
    mode: LyricsBackground,
    art: Option<String>,
    artist: Option<String>,
    animated: bool,
    blur: f64,
    fps: u8,
    #[props(default)] words_left:f32,
    #[props(default)] grain: bool,
    #[props(default)] poster: Option<String>,
) -> Element {
    let source = if mode == LyricsBackground::Artist {
        artist.or(art)
    } else {
        art
    };
    let Some(source) = source.filter(|_| {
        matches!(
            mode,
            LyricsBackground::Dynamic | LyricsBackground::Artist | LyricsBackground::Cover
        )
    }) else {
        return rsx! {};
    };
    {
        rsx! { super::background::NativeBackdrop { source, dynamic: mode == LyricsBackground::Dynamic, animated, blur, fps, grain, poster, words_left } }
    }
}
