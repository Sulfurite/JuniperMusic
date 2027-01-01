//! Copy only the allowlisted controls, never the entire profile or queue.
use super::{Category, Command, Player, Ui, t};
use crate::model::Settings;
use dioxus::prelude::*;

fn transfer(category: Category, from: &Settings, to: &mut Settings) -> Vec<&'static str> {
    let mut changes = Vec::new();
    macro_rules! field{
        ($label:expr,$($key:ident).+) => {
            if from.$($key).+ != to.$($key).+ {
                changes.push(t($label));
                to.$($key).+.clone_from(&from.$($key).+);
            }
        }
    }
    match category {
        Category::General => {
            field!(crate::i18n::n_("Начальная страница"), start_page);
            field!(
                crate::i18n::n_("Подтверждение очистки очереди"),
                confirm_queue
            );
            field!(crate::i18n::n_("Подтверждение выхода"), confirm_exit);
            field!(crate::i18n::n_("Сворачивать в трей"), minimize_to_tray);
            field!(
                crate::i18n::n_("Запускать свёрнутым"),
                start_minimized_to_tray
            );
            field!(
                crate::i18n::n_("Окно мини-плеера поверх других"),
                mini_on_top
            );
        }
        Category::Playback => {
            field!(crate::i18n::n_("Качество потока"), quality);
            field!(crate::i18n::n_("Нормализация громкости"), normalization);
            field!(crate::i18n::n_("Режим перехода"), crossfade_mode);
            field!(crate::i18n::n_("Длительность перехода"), crossfade);
            field!(crate::i18n::n_("Ночной режим"), eq.night);
            field!(crate::i18n::n_("Эквалайзер"), eq.enabled);
            field!(crate::i18n::n_("Предварительная подготовка"), prewarm);
            field!(
                crate::i18n::n_("Пауза при отключении устройства"),
                pause_on_device_disconnect
            );
        }
        Category::Appearance => {
            field!(crate::i18n::n_("Оформление"), appearance);
            field!(crate::i18n::n_("Палитра"), palette);
            field!(crate::i18n::n_("Цвет акцента"), accent);
            field!(crate::i18n::n_("Цвет обложки"), cover_accent);
            field!(crate::i18n::n_("Анимации"), animations);
            field!(crate::i18n::n_("Живые обложки"), motion_artwork);
            field!(crate::i18n::n_("Стекло"), glass);
            field!(crate::i18n::n_("Масштаб интерфейса"), ui_scale);
            field!(crate::i18n::n_("Компактный режим"), compact);
        }
        Category::Lyrics => {
            field!(crate::i18n::n_("Размер текста"), lyrics_size);
            field!(crate::i18n::n_("Смещение текста"), lyrics_offset_ms);
            field!(crate::i18n::n_("Автопрокрутка"), lyrics_follow);
            field!(crate::i18n::n_("Стиль текста"), extensions.lyrics_style);
            field!(
                crate::i18n::n_("Полноэкранный текст"),
                extensions.lyric_stage
            );
            field!(
                crate::i18n::n_("Вид экрана текста"),
                extensions.lyric_stage_options
            );
            field!(
                crate::i18n::n_("Оформление Spicy Lyrics"),
                extensions.spicy_lyrics.background
            );
            field!(crate::i18n::n_("Текст поверх окон"), lyrics_overlay);
        }
        Category::Extensions => {
            field!(
                crate::i18n::n_("Длительность очереди"),
                extensions.queue_time
            );
            field!(crate::i18n::n_("Даты релизов"), extensions.release_date);
            field!(crate::i18n::n_("Звёздное небо"), extensions.cosmic_sky);
            field!(crate::i18n::n_("Движение звёзд"), extensions.cosmic_motion);
            field!(crate::i18n::n_("Повтор фрагментов"), extensions.loopy_loop);
        }
        Category::Discord => {
            field!(crate::i18n::n_("Формат статуса Discord"), discord_format);
        }
        Category::Account => {}
    }
    changes
}

fn apply(p: &mut Player, category: Category, source: &Settings) {
    let transitions = (p.settings.crossfade_mode, p.settings.crossfade);
    let normalization = p.settings.normalization;
    let eq = (p.settings.eq.enabled, p.settings.eq.night);
    transfer(category, source, &mut p.settings);
    if category == Category::Playback {
        if transitions != (p.settings.crossfade_mode, p.settings.crossfade) {
            p.set_crossfade(p.settings.crossfade_mode, p.settings.crossfade);
        }
        if normalization != p.settings.normalization {
            p.send(Command::Normalization(p.settings.normalization));
        }
        if eq != (p.settings.eq.enabled, p.settings.eq.night) {
            p.sync_equalizer();
        }
    }
    p.changed();
}

#[component]
pub(super) fn SectionReset(category: Category) -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let mut preview = use_signal(|| false);
    let mut undo = use_signal(|| None::<Settings>);
    let changes = if preview() {
        transfer(
            category,
            &ui.player.peek().settings,
            &mut Settings::default(),
        )
    } else {
        Vec::new()
    };
    rsx! {
        div {style:"display:flex;flex-flow:row wrap;gap:8px;align-items:center;margin:14px 0 24px;",
            if preview() {
                p {role:"status",style:"width:100%;",
                    if changes.is_empty() {{t("В разделе уже действуют стандартные настройки.")}}
                    else {{changes.join(" · ")}}
                }
                button {class:"button",disabled:changes.is_empty(),onclick:move |_|{
                    let mut before=Settings::default();
                    ui.update(|p|{
                        transfer(category,&p.settings,&mut before);
                        apply(p,category,&Settings::default());
                    });
                    undo.set(Some(before));
                    preview.set(false);
                },{t("Сбросить перечисленные настройки")}}
                button {class:"button",onclick:move |_|preview.set(false),{t("Отмена")}}
            }else{
                button {class:"button",onclick:move |_|preview.set(true),{t("Сбросить этот раздел…")}}
                if undo.read().is_some(){
                    button {class:"button",onclick:move |_|{
                        if let Some(before)=undo.write().take(){ui.update(|p|apply(p,category,&before));}
                    },{t("Отменить сброс")}}
                }
            }
        }
    }
}

#[test]
fn reset_and_undo_do_not_start_playback_or_overwrite_other_fields() {
    let mut p = Player::from_settings(Settings::default(), Default::default(), None);
    p.settings.eq.night = true;
    p.settings.eq.active_preset = "mine".into();
    p.settings.queue.enqueue(
        [crate::model::Track {
            id: "1".into(),
            ..Default::default()
        }],
        true,
    );
    let mut before = Settings::default();
    let generation = p.generation;
    assert!(!transfer(Category::Playback, &p.settings, &mut before).is_empty());
    apply(&mut p, Category::Playback, &Settings::default());
    assert!(!p.settings.eq.night);
    p.settings.ui_scale = 1.25;
    apply(&mut p, Category::Playback, &before);
    assert!(p.settings.eq.night);
    assert_eq!(p.settings.eq.active_preset, "mine");
    assert_eq!(p.settings.ui_scale, 1.25);
    assert_eq!(p.generation, generation);
    assert_eq!(p.settings.queue.upcoming.len(), 1);
}
