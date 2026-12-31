//! Interface languages.
//!
//! The Russian text is the key (gettext style): `t("Настройки")` returns the
//! current language's text. Other languages live in `src/i18n/<code>.tsv`, one
//! `Russian<TAB>translation` pair per line; `build.rs` turns each file into a
//! sorted static array, so a lookup is a binary search with no setup. A
//! missing entry falls back to the Russian key.
//!
//! Plurals put every form in one key, separated by `|`, with `{n}` for the
//! number: `tn(5, "{n} песня|{n} песни|{n} песен")` gives «5 песен» or
//! «5 songs». Russian keys list three forms (one, few, many), English values
//! two (one, other).

use serde::{Deserialize, Serialize};
use std::{fmt::Display, sync::atomic::{AtomicU8, Ordering}};

include!(concat!(env!("OUT_DIR"), "/i18n_tables.rs"));

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Language {
    #[default]
    Russian,
    English,
}

impl Language {
    #[cfg(test)]
    pub const ALL: [Self; 2] = [Self::Russian, Self::English];

    pub fn code(self) -> &'static str {
        match self {
            Self::Russian => "ru",
            Self::English => "en",
        }
    }

    /// The language's own name, the same in every interface language.
    pub fn native_name(self) -> &'static str {
        match self {
            Self::Russian => "Русский",
            Self::English => "English",
        }
    }

    /// `ru`, `ru-RU`, `en_US.UTF-8`, `English_United States.1252`…
    pub fn from_tag(tag: &str) -> Option<Self> {
        let tag = tag.trim().to_ascii_lowercase();
        let primary = tag.split(['-', '_', '.', '@', ':']).next().unwrap_or_default();
        match primary {
            "ru" | "russian" => Some(Self::Russian),
            "en" | "english" => Some(Self::English),
            _ => None,
        }
    }

    fn table(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Russian => &[],
            Self::English => EN,
        }
    }

    fn index(self) -> u8 {
        match self {
            Self::Russian => 0,
            Self::English => 1,
        }
    }

    fn from_index(index: u8) -> Self {
        match index {
            1 => Self::English,
            _ => Self::Russian,
        }
    }

    /// Which of a key's plural forms `n` takes.
    pub fn plural(self, n: u64) -> usize {
        match self {
            Self::Russian => match (n % 10, n % 100) {
                (_, 11..=14) => 2,
                (1, _) => 0,
                (2..=4, _) => 1,
                _ => 2,
            },
            Self::English => usize::from(n != 1),
        }
    }
}

/// The language setting: the system's language or a chosen one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LanguageChoice {
    #[default]
    System,
    Russian,
    English,
}

impl LanguageChoice {
    pub const ALL: [Self; 3] = [Self::System, Self::Russian, Self::English];

    pub fn key(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Russian => "ru",
            Self::English => "en",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::System => t("Как в системе"),
            Self::Russian => Language::Russian.native_name(),
            Self::English => Language::English.native_name(),
        }
    }

    pub fn resolve(self) -> Language {
        match self {
            Self::System => system_language(),
            Self::Russian => Language::Russian,
            Self::English => Language::English,
        }
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

#[cfg(test)]
thread_local! {
    /// Tests run in parallel threads; each sees only the language it set.
    static LOCAL: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

pub fn current() -> Language {
    #[cfg(test)]
    return Language::from_index(LOCAL.get());
    #[cfg(not(test))]
    Language::from_index(CURRENT.load(Ordering::Relaxed))
}

pub fn set(language: Language) {
    #[cfg(test)]
    LOCAL.set(language.index());
    CURRENT.store(language.index(), Ordering::Relaxed);
}

/// Applies a saved choice; returns whether the language changed.
pub fn apply(choice: LanguageChoice) -> bool {
    let language = choice.resolve();
    let changed = language != current();
    set(language);
    changed
}

/// The user's interface language, Russian when it is neither Russian nor English.
pub fn system_language() -> Language {
    // Tests read Russian whatever the machine's locale is.
    if cfg!(test) {
        return Language::Russian;
    }
    #[cfg(windows)]
    if let Some(language) = windows_language() {
        return language;
    }
    ["LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .filter_map(|name| std::env::var(name).ok())
        .filter(|value| !value.is_empty() && value != "C" && value != "POSIX")
        .flat_map(|value| value.split(':').map(str::to_owned).collect::<Vec<_>>())
        .find_map(|tag| Language::from_tag(&tag))
        .unwrap_or_default()
}

/// The Windows display language from the user's registry hive: the chosen
/// display language, the machine's, then the regional format.
#[cfg(windows)]
fn windows_language() -> Option<Language> {
    use windows::{
        Win32::System::Registry::{HKEY_CURRENT_USER, REG_ROUTINE_FLAGS, RRF_RT_REG_MULTI_SZ, RRF_RT_REG_SZ, RegGetValueW},
        core::{PCWSTR, w},
    };
    fn read(key: PCWSTR, value: PCWSTR, kind: REG_ROUTINE_FLAGS) -> Option<String> {
        let mut buffer = [0u16; 512];
        let mut size = (buffer.len() * 2) as u32;
        // SAFETY: NUL-terminated static names and a live buffer whose byte size is passed.
        let status = unsafe {
            RegGetValueW(HKEY_CURRENT_USER, key, value, kind, None, Some(buffer.as_mut_ptr().cast()), Some(&mut size))
        };
        if status.0 != 0 {
            return None;
        }
        let length = (size as usize / 2).min(buffer.len());
        // A multi-string lists languages in order of preference; the first one counts.
        String::from_utf16_lossy(&buffer[..length])
            .split('\0')
            .find(|tag| !tag.is_empty())
            .map(str::to_owned)
    }
    [
        (w!("Control Panel\\Desktop"), w!("PreferredUILanguages"), RRF_RT_REG_MULTI_SZ),
        (w!("Control Panel\\Desktop\\MuiCached"), w!("MachinePreferredUILanguages"), RRF_RT_REG_MULTI_SZ),
        (w!("Control Panel\\International"), w!("LocaleName"), RRF_RT_REG_SZ),
    ]
    .into_iter()
    .find_map(|(key, value, kind)| read(key, value, kind))
    .map(|tag| Language::from_tag(&tag).unwrap_or_default())
}

pub(crate) fn lookup(language: Language, key: &str) -> Option<&'static str> {
    let table = language.table();
    table
        .binary_search_by(|(source, _)| (*source).cmp(key))
        .ok()
        .map(|index| table[index].1)
}

/// The current language's text for a Russian source string.
pub fn t(key: &'static str) -> &'static str {
    match current() {
        Language::Russian => key,
        language => lookup(language, key).unwrap_or(key),
    }
}

/// [`t`] for text that is only sometimes one of ours (a catalogue shelf title
/// the app names itself, or one from Apple Music): unknown text is returned as is.
pub fn tr(key: &str) -> &str {
    match current() {
        Language::Russian => key,
        language => lookup(language, key).unwrap_or(key),
    }
}

/// Marks a Russian string for translation where it is stored (a constant
/// table); the code that shows it passes it through [`t`].
pub const fn n_(key: &'static str) -> &'static str {
    key
}

/// Fills `{}` (in order) or `{0}`, `{1}`… in a translated template.
pub fn tf(template: &'static str, args: &[&dyn Display]) -> String {
    fill(t(template), None, args)
}

/// The plural form of `forms` for `n`, with `{n}` replaced by the formatted number.
pub fn tn(n: u64, forms: &'static str) -> String {
    tnf(n, forms, &[])
}

/// [`tn`] with further `{}` arguments.
pub fn tnf(n: u64, forms: &'static str, args: &[&dyn Display]) -> String {
    let language = current();
    let text = match language {
        Language::Russian => forms,
        language => lookup(language, forms).unwrap_or(forms),
    };
    let language = if std::ptr::eq(text, forms) { Language::Russian } else { language };
    fill(plural_form(text, language.plural(n)), Some(n), args)
}

/// Only the plural word for `n`, for text that shows the number elsewhere.
#[allow(dead_code)]
pub fn plural(n: u64, forms: &'static str) -> &'static str {
    let language = current();
    let text = match language {
        Language::Russian => forms,
        language => lookup(language, forms).unwrap_or(forms),
    };
    let language = if std::ptr::eq(text, forms) { Language::Russian } else { language };
    plural_form(text, language.plural(n))
}

fn plural_form(forms: &str, index: usize) -> &str {
    let mut last = forms;
    for (position, form) in forms.split('|').enumerate() {
        last = form;
        if position == index {
            break;
        }
    }
    last
}

fn fill(template: &str, n: Option<u64>, args: &[&dyn Display]) -> String {
    let mut out = String::with_capacity(template.len() + 8);
    let mut next = 0;
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('}') else {
            out.push_str(&rest[start..]);
            return out;
        };
        let name = &after[..end];
        match name {
            "" => {
                if let Some(arg) = args.get(next) {
                    out.push_str(&arg.to_string());
                }
                next += 1;
            }
            "n" if n.is_some() => out.push_str(&number(n.unwrap_or_default())),
            _ => match name.parse::<usize>().ok().and_then(|index| args.get(index)) {
                Some(arg) => out.push_str(&arg.to_string()),
                None => {
                    out.push('{');
                    out.push_str(name);
                    out.push('}');
                }
            },
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

/// An integer with the current language's thousands separator: a narrow
/// no-break space in Russian, a comma in English.
/// A percentage: «25 %» in Russian, "25%" in English.
pub fn percent(n: u32) -> String {
    match current() {
        Language::English => format!("{n}%"),
        _ => format!("{n} %"),
    }
}

pub fn number(n: impl Into<u128>) -> String {
    let digits = n.into().to_string();
    let separator = match current() {
        Language::Russian => '\u{202f}',
        Language::English => ',',
    };
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 * 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            out.push(separator);
        }
        out.push(digit);
    }
    out
}

const MONTHS: [&str; 12] = [
    "январь", "февраль", "март", "апрель", "май", "июнь", "июль", "август", "сентябрь", "октябрь", "ноябрь", "декабрь",
];
const MONTHS_GENITIVE: [&str; 12] = [
    "января", "февраля", "марта", "апреля", "мая", "июня", "июля", "августа", "сентября", "октября", "ноября", "декабря",
];
const MONTHS_SHORT: [&str; 12] = [
    "янв.", "февр.", "мар.", "апр.", "мая", "июн.", "июл.", "авг.", "сент.", "окт.", "нояб.", "дек.",
];
const MONTHS_EN: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December",
];
const MONTHS_EN_SHORT: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

fn month_index(month: u8) -> usize {
    usize::from(month.clamp(1, 12) - 1)
}

/// «март 2024» / «March 2024».
pub fn month_year(month: u8, year: i32) -> String {
    match current() {
        Language::Russian => format!("{} {year}", MONTHS[month_index(month)]),
        Language::English => format!("{} {year}", MONTHS_EN[month_index(month)]),
    }
}

/// «5 марта 2024» / «March 5, 2024».
pub fn date(day: u8, month: u8, year: i32) -> String {
    match current() {
        Language::Russian => format!("{day} {} {year}", MONTHS_GENITIVE[month_index(month)]),
        Language::English => format!("{} {day}, {year}", MONTHS_EN[month_index(month)]),
    }
}

/// «5 мар. 2024» / «Mar 5, 2024».
pub fn short_date(day: u8, month: u8, year: i32) -> String {
    match current() {
        Language::Russian => format!("{day} {} {year}", MONTHS_SHORT[month_index(month)]),
        Language::English => format!("{} {day}, {year}", MONTHS_EN_SHORT[month_index(month)]),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Runs `f` with `language` on this thread and restores Russian afterwards.
    pub(crate) fn with<R>(language: Language, f: impl FnOnce() -> R) -> R {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                set(Language::Russian);
            }
        }
        let _reset = Reset;
        set(language);
        f()
    }

    #[test]
    fn tables_are_sorted_and_unique() {
        for language in Language::ALL {
            let table = language.table();
            for pair in table.windows(2) {
                assert!(pair[0].0 < pair[1].0, "{:?}: {:?} before {:?}", language, pair[0].0, pair[1].0);
            }
            for (key, value) in table {
                assert!(!value.is_empty(), "{key:?} has an empty translation");
                let placeholders = |text: &str| {
                    let mut names = text.match_indices('{').map(|(i, _)| {
                        text[i..].split_once('}').map_or("", |(name, _)| name).to_owned()
                    }).collect::<Vec<_>>();
                    names.sort();
                    names.dedup();
                    names
                };
                assert_eq!(placeholders(key), placeholders(value), "placeholders of {key:?}");
            }
        }
    }

    /// The Russian keys of every `t("…")`, `tf("…", …)`, `tr("…")`, `n_("…")`,
    /// `tn(n, "…")`, `tnf(n, "…", …)` and `plural(n, "…")` call in a source file.
    fn source_keys(text: &str) -> Vec<String> {
        let bytes = text.as_bytes();
        let mut keys = Vec::new();
        let mut index = 0;
        while let Some(found) = text[index..].find('(') {
            let open = index + found;
            index = open + 1;
            let name_start = text[..open]
                .rfind(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .map_or(0, |position| position + 1);
            let name = &text[name_start..open];
            let counted = matches!(name, "tn" | "tnf" | "plural");
            if !counted && !matches!(name, "t" | "tf" | "tr" | "n_") {
                continue;
            }
            // The literal: right after the parenthesis, or after the count for plurals.
            let mut at = open + 1;
            let mut depth = 0;
            while at < bytes.len() {
                match bytes[at] {
                    b'"' if depth == 0 => break,
                    b'(' | b'[' | b'{' if counted => depth += 1,
                    b')' | b']' | b'}' if counted && depth > 0 => depth -= 1,
                    b')' if counted => break,
                    b' ' | b'\t' | b'\r' | b'\n' => {}
                    _ if counted => {}
                    _ => break,
                }
                at += 1;
            }
            if at >= bytes.len() || bytes[at] != b'"' {
                continue;
            }
            let mut key = String::new();
            let mut chars = text[at + 1..].chars();
            while let Some(c) = chars.next() {
                match c {
                    '"' => break,
                    '\\' => match chars.next() {
                        Some('n') => key.push('\n'),
                        Some('t') => key.push('\t'),
                        Some('u') => {
                            let code: String = chars.by_ref().skip(1).take_while(|c| *c != '}').collect();
                            key.extend(u32::from_str_radix(&code, 16).ok().and_then(char::from_u32));
                        }
                        Some(other) => key.push(other),
                        None => {}
                    },
                    c => key.push(c),
                }
            }
            if key.chars().any(|c| matches!(c, 'А'..='я' | 'Ё' | 'ё')) {
                keys.push(key);
            }
        }
        keys
    }

    fn rust_files(folder: &std::path::Path, files: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(folder).expect("source folder").flatten() {
            let path = entry.path();
            if path.is_dir() {
                rust_files(&path, files);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                files.push(path);
            }
        }
    }

    /// Every Russian key of every source file but this one (its tests hold sample keys), by file.
    fn all_source_keys() -> Vec<(String, String)> {
        let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        rust_files(&source, &mut files);
        files.sort();
        let mut keys = Vec::new();
        for file in files.iter().filter(|file| **file != source.join("i18n.rs")) {
            let text = std::fs::read_to_string(file).expect("source file");
            let name = file.strip_prefix(&source).unwrap_or(file).display().to_string();
            keys.extend(source_keys(&text).into_iter().map(|key| (name.clone(), key)));
        }
        keys
    }

    /// Nothing the interface shows is forgotten: every Russian key in the sources has an
    /// English entry.
    #[test]
    fn every_source_key_has_an_english_translation() {
        let keys = all_source_keys();
        assert!(keys.len() > 600, "the scan found only {} keys", keys.len());
        let mut missing = keys
            .iter()
            .filter(|(_, key)| lookup(Language::English, key).is_none())
            .map(|(file, key)| format!("{file}: {key:?}"))
            .collect::<Vec<_>>();
        missing.sort();
        missing.dedup();
        assert!(missing.is_empty(), "no English text for:\n{}", missing.join("\n"));
    }

    /// And nothing is left over: every entry of a table is a key the sources still use.
    #[test]
    fn no_translation_is_orphaned() {
        let mut used = all_source_keys().into_iter().map(|(_, key)| key).collect::<std::collections::HashSet<_>>();
        // `russian_and_english_plurals` reads the English forms of this one.
        used.insert("{n} песня|{n} песни|{n} песен".into());
        for language in Language::ALL {
            let orphans = language.table().iter().filter(|(key, _)| !used.contains(*key)).map(|(key, _)| *key).collect::<Vec<_>>();
            assert!(orphans.is_empty(), "{language:?} entries no source uses:\n{orphans:#?}");
        }
    }

    #[test]
    fn the_scan_reads_every_call_form() {
        let text = r#"t("Один") tf("Два {}", &[&x]) tn(count as u64, "{n} три|{n} три|{n} трёх")
            n_("Четыре") crate::i18n::t("Пять\n") format!("Шесть") at("Семь") t(KEY) tnf(f(1), "Восемь {}", &[])"#;
        assert_eq!(source_keys(text), ["Один", "Два {}", "{n} три|{n} три|{n} трёх", "Четыре", "Пять\n", "Восемь {}"]);
    }

    #[test]
    fn lookup_falls_back_to_russian() {
        assert_eq!(t("Настройки"), "Настройки");
        with(Language::English, || {
            assert_eq!(t("Настройки"), "Settings");
            assert_eq!(t("Такой строки нет"), "Такой строки нет");
            assert_eq!(tr("Kizaru"), "Kizaru");
        });
        assert_eq!(t("Настройки"), "Настройки");
    }

    #[test]
    fn russian_and_english_plurals() {
        let forms = "{n} песня|{n} песни|{n} песен";
        let russian: Vec<_> = [0, 1, 2, 4, 5, 11, 12, 14, 21, 22, 25, 101, 111, 1000].into_iter().map(|n| tn(n, forms)).collect();
        assert_eq!(russian, [
            "0 песен", "1 песня", "2 песни", "4 песни", "5 песен", "11 песен", "12 песен", "14 песен",
            "21 песня", "22 песни", "25 песен", "101 песня", "111 песен", "1\u{202f}000 песен",
        ]);
        with(Language::English, || {
            let english: Vec<_> = [0, 1, 2, 21, 1000].into_iter().map(|n| tn(n, forms)).collect();
            assert_eq!(english, ["0 songs", "1 song", "2 songs", "21 songs", "1,000 songs"]);
            assert_eq!(plural(1, forms), "{n} song");
        });
    }

    #[test]
    fn templates_and_numbers() {
        assert_eq!(fill("{1} — {0}", None, &[&"a", &"b"]), "b — a");
        assert_eq!(fill("{} из {}", None, &[&1, &2]), "1 из 2");
        assert_eq!(fill("{x}", None, &[]), "{x}");
        assert_eq!(number(1234567u32), "1\u{202f}234\u{202f}567");
        assert_eq!(number(999u32), "999");
        with(Language::English, || {
            assert_eq!(number(1234567u32), "1,234,567");
            assert_eq!(date(5, 3, 2024), "March 5, 2024");
            assert_eq!(short_date(5, 3, 2024), "Mar 5, 2024");
            assert_eq!(month_year(12, 2020), "December 2020");
        });
        assert_eq!(date(5, 3, 2024), "5 марта 2024");
        assert_eq!(short_date(5, 5, 2024), "5 мая 2024");
        assert_eq!(month_year(12, 2020), "декабрь 2020");
    }

    #[test]
    fn language_tags() {
        assert_eq!(Language::from_tag("ru-RU"), Some(Language::Russian));
        assert_eq!(Language::from_tag("en_US.UTF-8"), Some(Language::English));
        assert_eq!(Language::from_tag("English_United States.1252"), Some(Language::English));
        assert_eq!(Language::from_tag("de-DE"), None);
        assert_eq!(LanguageChoice::System.resolve(), Language::Russian);
        assert_eq!(LanguageChoice::English.resolve(), Language::English);
    }
}
