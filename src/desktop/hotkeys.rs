//! Keyboard shortcuts the user can change: their actions, defaults and the checks a new one
//! passes. Media keys, the mouse's back and forward buttons and Escape stay fixed.

use crate::{
    i18n::{n_, t},
    model::{Hotkey, Settings},
};
use dioxus::prelude::{Key, Modifiers};

/// Called only on the queue subtree. Editors and modal dialogs are siblings.
pub(super) fn queue_edit(key: Key, mods: Modifiers) -> Option<bool> {
    if mods != Modifiers::CONTROL {return None;}
    match key {
        Key::Character(c) if c.eq_ignore_ascii_case("z") || c=="я" => Some(false),
        Key::Character(c) if c.eq_ignore_ascii_case("y") || c=="н" => Some(true),
        _=>None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    PlayPause,
    Previous,
    Next,
    VolumeUp,
    VolumeDown,
    Stop,
    Back,
    Forward,
    Search,
    QuickSearch,
    Settings,
    CurrentAlbum,
    MiniPlayer,
    Fullscreen,
    LyricsOverlay,
    LyricsOverlayLock,
}

impl Action {
    pub(super) const ALL: [Self; 16] = [
        Self::PlayPause,
        Self::Previous,
        Self::Next,
        Self::VolumeUp,
        Self::VolumeDown,
        Self::Stop,
        Self::Back,
        Self::Forward,
        Self::Search,
        Self::QuickSearch,
        Self::Settings,
        Self::CurrentAlbum,
        Self::MiniPlayer,
        Self::Fullscreen,
        Self::LyricsOverlay,
        Self::LyricsOverlayLock,
    ];

    /// The name the settings file keeps the action under.
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::PlayPause => "play_pause",
            Self::Previous => "previous",
            Self::Next => "next",
            Self::VolumeUp => "volume_up",
            Self::VolumeDown => "volume_down",
            Self::Stop => "stop",
            Self::Back => "back",
            Self::Forward => "forward",
            Self::Search => "search",
            Self::QuickSearch => "quick_search",
            Self::Settings => "settings",
            Self::CurrentAlbum => "current_album",
            Self::MiniPlayer => "mini_player",
            Self::Fullscreen => "fullscreen",
            Self::LyricsOverlay => "lyrics_overlay",
            Self::LyricsOverlayLock => "lyrics_overlay_lock",
        }
    }

    pub(super) fn label(self) -> &'static str {
        t(match self {
            Self::PlayPause => n_("Воспроизведение / пауза"),
            Self::Previous => n_("Предыдущий трек"),
            Self::Next => n_("Следующий трек"),
            Self::VolumeUp => n_("Громче"),
            Self::VolumeDown => n_("Тише"),
            Self::Stop => n_("Остановить"),
            Self::Back => n_("Назад"),
            Self::Forward => n_("Вперёд"),
            Self::Search => n_("Поиск"),
            Self::QuickSearch => n_("Поиск поверх окон"),
            Self::Settings => n_("Настройки"),
            Self::CurrentAlbum => n_("Альбом текущего трека"),
            Self::MiniPlayer => n_("Мини-плеер"),
            Self::Fullscreen => n_("Во весь экран"),
            Self::LyricsOverlay => n_("Текст поверх окон"),
            Self::LyricsOverlayLock => n_("Закрепить текст поверх окон"),
        })
    }

    pub(super) fn default_hotkey(self) -> Hotkey {
        let (key, ctrl, alt, shift) = match self {
            Self::PlayPause => ("Space", false, false, false),
            Self::Previous => ("ArrowLeft", true, false, false),
            Self::Next => ("ArrowRight", true, false, false),
            Self::VolumeUp => ("ArrowUp", true, false, false),
            Self::VolumeDown => ("ArrowDown", true, false, false),
            Self::Stop => (".", true, false, false),
            Self::Back => ("ArrowLeft", false, true, false),
            Self::Forward => ("ArrowRight", false, true, false),
            Self::Search => ("k", true, false, false),
            Self::QuickSearch => ("k", true, true, false),
            Self::Settings => (",", true, false, false),
            Self::CurrentAlbum => ("l", true, false, false),
            Self::MiniPlayer => ("m", true, false, true),
            Self::Fullscreen => ("f", true, false, true),
            Self::LyricsOverlay => ("l", true, false, true),
            Self::LyricsOverlayLock => ("k", true, false, true),
        };
        Hotkey { key: key.to_owned(), ctrl, alt, shift }
    }
}

/// The hotkey of `action`: the user's, else the default; `None` when the user turned it off.
pub(super) fn binding(settings: &Settings, action: Action) -> Option<Hotkey> {
    match settings.hotkeys.get(action.name()) {
        Some(hotkey) if hotkey.key.is_empty() => None,
        Some(hotkey) => Some(hotkey.clone()),
        None => Some(action.default_hotkey()),
    }
}

/// Every hotkey in use, for the window to pass on instead of typing it.
pub(super) fn bound(settings: &Settings) -> Vec<Hotkey> {
    Action::ALL.into_iter().filter_map(|action| binding(settings, action)).collect()
}

/// The hotkeys the window passes on before the settings are read.
pub(super) fn default_bound() -> Vec<Hotkey> {
    Action::ALL.into_iter().map(Action::default_hotkey).collect()
}

pub(super) fn action_for(settings: &Settings, hotkey: &Hotkey) -> Option<Action> {
    Action::ALL.into_iter().find(|action| binding(settings, *action).as_ref() == Some(hotkey))
}

/// The key name a hotkey keeps for `key`.
pub(super) fn key_name(key: &Key) -> Option<String> {
    match key {
        Key::Character(character) if character == " " => Some("Space".to_owned()),
        Key::Character(character) => Some(character.to_lowercase()),
        Key::Unidentified | Key::Dead => None,
        named => Some(named.to_string()),
    }
}

/// The hotkey of a key the window passed on.
pub(super) fn of(key: &Key, modifiers: Modifiers) -> Option<Hotkey> {
    Some(Hotkey {
        key: key_name(key)?,
        ctrl: modifiers.contains(Modifiers::CONTROL),
        alt: modifiers.contains(Modifiers::ALT),
        shift: modifiers.contains(Modifiers::SHIFT),
    })
}

/// How a hotkey reads in the settings, as "Ctrl + Shift + M".
pub(super) fn text(hotkey: &Hotkey) -> String {
    let key = match hotkey.key.as_str() {
        "Space" => t("Пробел").to_owned(),
        "ArrowLeft" => "←".to_owned(),
        "ArrowRight" => "→".to_owned(),
        "ArrowUp" => "↑".to_owned(),
        "ArrowDown" => "↓".to_owned(),
        key => key.to_uppercase(),
    };
    let modifiers = [(hotkey.ctrl, "Ctrl"), (hotkey.alt, "Alt"), (hotkey.shift, "Shift")];
    modifiers.into_iter().filter(|(on, _)| *on).map(|(_, name)| name.to_owned()).chain([key]).collect::<Vec<_>>().join(" + ")
}

/// Why a hotkey cannot be given to an action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Refusal {
    /// Text fields, Windows or the app itself use it.
    Reserved,
    /// A bare key would fire while typing.
    NeedsModifier,
    /// Another action has it.
    Taken(Action),
}

impl Refusal {
    pub(super) fn message(self) -> &'static str {
        match self {
            Self::Reserved => t("Это сочетание нужно полям ввода или системе."),
            Self::NeedsModifier => t("Нужен Ctrl или Alt, клавиша F1–F12 или пробел."),
            Self::Taken(_) => t("Это сочетание уже у другого действия."),
        }
    }
}

fn function_key(key: &str) -> bool {
    key.strip_prefix('F').and_then(|number| number.parse::<u8>().ok()).is_some_and(|number| (1..=12).contains(&number))
}

/// Whether `hotkey` may become `action`'s.
pub(super) fn check(settings: &Settings, action: Action, hotkey: &Hotkey) -> Result<(), Refusal> {
    let key = hotkey.key.as_str();
    let editing = hotkey.ctrl && !hotkey.alt && matches!(key, "a" | "c" | "v" | "x" | "z" | "y");
    let fixed = matches!(key, "Escape" | "Tab" | "Enter" | "Backspace" | "F9") || (hotkey.alt && key == "F4");
    if editing || fixed {
        return Err(Refusal::Reserved);
    }
    let plain_space = key == "Space" && !hotkey.ctrl && !hotkey.alt && !hotkey.shift;
    if !(hotkey.ctrl || hotkey.alt || function_key(key) || plain_space) {
        return Err(Refusal::NeedsModifier);
    }
    match action_for(settings, hotkey) {
        Some(other) if other != action => Err(Refusal::Taken(other)),
        _ => Ok(()),
    }
}

/// Gives `action` the hotkey, or none; the default is stored as no change at all.
pub(super) fn set(settings: &mut Settings, action: Action, hotkey: Option<Hotkey>) {
    match hotkey {
        Some(hotkey) if hotkey == action.default_hotkey() => {
            settings.hotkeys.remove(action.name());
        }
        Some(hotkey) => {
            settings.hotkeys.insert(action.name().to_owned(), hotkey);
        }
        None => {
            settings.hotkeys.insert(action.name().to_owned(), Hotkey::default());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctrl(key: &str) -> Hotkey {
        Hotkey { key: key.to_owned(), ctrl: true, ..Hotkey::default() }
    }

    #[test]
    fn defaults_differ_and_pass_their_own_checks() {
        let settings = Settings::default();
        for action in Action::ALL {
            assert_eq!(check(&settings, action, &action.default_hotkey()), Ok(()), "{action:?}");
            assert_eq!(action_for(&settings, &action.default_hotkey()), Some(action));
        }
    }

    #[test]
    fn a_taken_reserved_or_bare_key_is_refused() {
        let settings = Settings::default();
        assert_eq!(check(&settings, Action::Search, &ctrl("l")), Err(Refusal::Taken(Action::CurrentAlbum)));
        assert_eq!(check(&settings, Action::Search, &ctrl("c")), Err(Refusal::Reserved));
        let bare = Hotkey { key: "j".to_owned(), ..Hotkey::default() };
        assert_eq!(check(&settings, Action::Search, &bare), Err(Refusal::NeedsModifier));
        let f5 = Hotkey { key: "F5".to_owned(), ..Hotkey::default() };
        assert_eq!(check(&settings, Action::Search, &f5), Ok(()));
    }

    #[test]
    fn a_changed_hotkey_frees_the_old_one_and_the_default_is_no_change() {
        let mut settings = Settings::default();
        set(&mut settings, Action::Search, Some(ctrl("j")));
        assert_eq!(action_for(&settings, &ctrl("j")), Some(Action::Search));
        assert_eq!(action_for(&settings, &ctrl("k")), None);
        assert_eq!(check(&settings, Action::CurrentAlbum, &ctrl("k")), Ok(()));
        set(&mut settings, Action::Search, Some(ctrl("k")));
        assert!(settings.hotkeys.is_empty());
        set(&mut settings, Action::Stop, None);
        assert_eq!(binding(&settings, Action::Stop), None);
        assert!(!bound(&settings).contains(&ctrl(".")));
    }

    #[test]
    fn hotkeys_read_as_keys_and_survive_the_settings_file() {
        assert_eq!(text(&Action::MiniPlayer.default_hotkey()), "Ctrl + Shift + M");
        assert_eq!(text(&Action::Previous.default_hotkey()), "Ctrl + ←");
        assert_eq!(of(&Key::Character(" ".into()), Modifiers::empty()), Some(Action::PlayPause.default_hotkey()));
        let mut settings = Settings::default();
        set(&mut settings, Action::Fullscreen, Some(Hotkey { key: "F11".to_owned(), ..Hotkey::default() }));
        let json = serde_json::to_string(&settings).unwrap();
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(binding(&back, Action::Fullscreen).map(|hotkey| hotkey.key), Some("F11".to_owned()));
    }
}
