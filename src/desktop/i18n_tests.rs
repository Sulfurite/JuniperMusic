//! The whole app, headless, switched between Russian and English.

use super::{Ui, player::{Player, View}, shell::Headless};
use crate::{
    i18n::{self, Language, LanguageChoice},
    model::Settings,
};
use dioxus::dioxus_core::{ScopeId, consume_context_from_scope};
use dioxus::prelude::ReadableExt;

fn open(language: LanguageChoice) -> (Headless, Ui, tokio::runtime::Runtime) {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let guard = runtime.enter();
    let mut settings = Settings::default();
    settings.discord_enabled = false;
    settings.language = language;
    let file = std::env::temp_dir().join(format!("juniper-i18n-{}", std::process::id())).join("settings.json");
    super::plugins::tests::set_fixture(Player::from_settings(settings, file, None));
    let mut doc = Headless::new(super::App, 1180, 1200);
    let ui = doc.update(|| consume_context_from_scope::<Ui>(ScopeId::APP)).expect("App provides Ui");
    drop(guard);
    (doc, ui, runtime)
}

fn click(doc: &mut Headless, selector: &str) {
    let rect = doc.rect(selector).unwrap_or_else(|| panic!("{selector} is missing"));
    doc.click(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0);
}

fn sidebar(doc: &Headless) -> Vec<String> {
    doc.texts(".sidebar .nav-item > span")
}

fn has(texts: &[String], wanted: &[&str]) -> bool {
    wanted.iter().all(|wanted| texts.iter().any(|text| text == wanted))
}

#[test]
fn the_app_switches_to_english_and_back() {
    let (mut doc, ui, runtime) = open(LanguageChoice::System);
    let _runtime = runtime.enter();
    assert_eq!(i18n::current(), Language::Russian, "tests read Russian by default");
    assert!(has(&sidebar(&doc), &["Поиск", "Главная", "Обзор", "Настройки"]), "{:?}", sidebar(&doc));

    // Settings → General → «Язык интерфейса»: English.
    doc.update(|| ui.update(|player| player.navigate(View::Settings)));
    click(&mut doc, ".settings-tab[data-section=\"general\"]");
    doc.update(|| ui.settings(|settings| settings.language = LanguageChoice::English));
    assert_eq!(i18n::current(), Language::English);
    assert!(doc.rect("#juniper[lang=\"en\"]").is_some(), "the root carries the language");

    let nav = sidebar(&doc);
    assert!(has(&nav, &["Search", "Home", "Browse", "Recently Played", "Queue", "Settings"]), "{nav:?}");
    assert!(!nav.iter().any(|text| text.chars().any(|c| matches!(c, 'А'..='я'))), "{nav:?}");

    assert_eq!(doc.text(".content h1, main h1").as_deref(), Some("Settings"));
    let tabs = doc.texts(".settings-tab span").into_iter().filter(|text| !text.is_empty()).collect::<Vec<_>>();
    assert_eq!(tabs, ["General", "Playback", "Appearance", "Lyrics", "Extensions & Themes", "Discord", "Account"]);
    let general = doc.text(".settings-detail").unwrap_or_default();
    for text in ["Language", "Interface language", "Startup", "Start screen", "Keyboard shortcuts"] {
        assert!(general.contains(text), "{text} in {general}");
    }
    assert!(!general.contains("Запуск"), "{general}");

    // The catalogue: tabs, cards from the bundled packages' English text, dates.
    click(&mut doc, ".settings-tab[data-section=\"extensions\"]");
    assert_eq!(doc.texts(".market-tab"), ["Extensions", "Themes", "Active"]);
    let names = doc.texts(".market-name");
    assert!(has(&names, &["Full-Screen Lyrics", "Artist Data", "Spicy Lyrics"]), "{names:?}");
    let descriptions = doc.texts(".market-description").join(" ");
    assert!(descriptions.contains("Smooth line changes"), "{descriptions}");
    click(&mut doc, ".market-search input");
    for ch in "Beautiful Lyrics".chars() {
        doc.key(dioxus::prelude::Key::Character(ch.to_string()), dioxus::prelude::Modifiers::empty());
    }
    click(&mut doc, ".market-card[data-key='beautiful-lyrics'] .market-open");
    let updated = doc.texts(".market-detail .market-updated");
    assert_eq!(updated.len(), 1);
    assert!(updated.iter().all(|text| text.starts_with("Updated: ") && text.ends_with(", 2026")), "{updated:?}");
    assert!(doc.texts(".market-tag").iter().any(|tag| tag == "lyrics"));

    click(&mut doc, ".market-modal .icon-button");

    // And back to Russian.
    doc.update(|| ui.settings(|settings| settings.language = LanguageChoice::Russian));
    assert_eq!(i18n::current(), Language::Russian);
    assert!(has(&sidebar(&doc), &["Поиск", "Главная", "Обзор", "Настройки"]), "{:?}", sidebar(&doc));
    // The new language mounts the page afresh, on its first section.
    assert_eq!(doc.text(".settings-heading h2").as_deref(), Some("Основные"));
    click(&mut doc, ".settings-tab[data-section=\"extensions\"]");
    assert_eq!(doc.texts(".market-tab"), ["Расширения", "Темы", "Активные"]);
    assert!(has(&doc.texts(".market-name"), &["Текст на весь экран", "Данные об артистах"]));
    assert_eq!(ui.player.peek().settings.language, LanguageChoice::Russian);
}

#[test]
fn a_saved_english_choice_opens_in_english() {
    let (doc, _ui, runtime) = open(LanguageChoice::English);
    let _runtime = runtime.enter();
    assert!(has(&sidebar(&doc), &["Home", "Browse", "Settings"]), "{:?}", sidebar(&doc));
    i18n::set(Language::Russian);
}
