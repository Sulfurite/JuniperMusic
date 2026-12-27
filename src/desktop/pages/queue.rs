//! The queue and the listening panel beside the page.

use super::*;

#[component]
pub(super) fn Queue(#[props(default)] panel: bool) -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let _ = ui.queue.read();
    let player = ui.player.peek();
    let history = player.show_history;
    let tracks = if history {
        player.settings.queue.recent().cloned().collect()
    } else {
        player.settings.queue.upcoming.clone()
    };
    let remaining = tracks
        .iter()
        .fold(0_u64, |total, track| total.saturating_add(track.duration));
    rsx! {
        div { class: "queue-header",
            if !panel { h1 { {t("Очередь")} } }
            div { class: "tabs queue-tabs", "aria-label": t("Прослушивание"),
                for (value, label) in [(false, t("Далее")), (true, t("История"))] {
                    button { "aria-pressed": (history == value).to_string(), onclick: move |_| ui.update(|p| p.show_history = value), "{label}" }
                }
            }
            if panel {
                IconButton { icon: "close", label: t("Закрыть очередь"), action: move |_| ui.update(Player::toggle_queue_panel) }
            }
        }
        div { class: "queue-heading",
            h2 { if history { {t("История")} } else { {t("На очереди")} } }
            if !history && remaining > 0 && player.settings.extensions.queue_time {
                span { class: "queue-length", title: t("Суммарная длительность следующих треков"),
                    "{tracks.len()} · {time_text(remaining)}"
                }
            }
            if !history && !tracks.is_empty() {
                IconButton { icon: "playlist-add", label: t("Добавить очередь в плейлист"), disabled: !player.has_catalog() || player.playlists.busy(),
                    action: move |_| ui.update(|p| p.choose_playlist(p.settings.queue.upcoming.clone())) }
                button { class: "queue-clear", onclick: move |_| ui.update(|p| {
                    if p.settings.confirm_queue { p.confirmation = Some(Confirmation::ClearQueue); }
                    else { p.clear_queue(); }
                }), {t("Очистить")} }
            }
        }
        if tracks.is_empty() {
            p { class: "empty", if history { {t("В истории пока нет треков.")} } else { {t("Добавьте треки, чтобы продолжить прослушивание.")} } }
        } else {
            Tracks { key: "{history}", tracks, queue: !history }
        }
    }
}

#[component]
pub(in crate::desktop) fn ListeningPanel() -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let lyrics = player.lyrics_open;
    rsx! {
        aside { class: "listen-panel", class: if lyrics { "lyrics-panel" }, "aria-label": if lyrics { t("Текст песни") } else { t("Очередь") },
            if lyrics {
                LyricsPanel {}
            } else { Queue { panel: true } }
        }
    }
}
