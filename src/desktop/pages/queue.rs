//! The queue and the listening panel beside the page.

use super::*;

#[component]
pub(super) fn Queue(#[props(default)] panel: bool) -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let _ = ui.queue.read();
    let player = ui.player.peek();
    let queue = &player.settings.queue;
    // Their own queue is no tab of its own: it has a block above what else is up next.
    let history = player.show_history;
    let own = queue.has_manual_tracks();
    let rest = queue.upcoming.iter().any(|t| !t.queued_by_user);
    rsx! {
        div { class: "queue-body", onkeydown: move |event| {
            if let Some(redo)=super::super::hotkeys::queue_edit(event.key(),event.modifiers()) {
                event.prevent_default();
                event.stop_propagation();
                ui.update(|p|p.queue_edit(redo));
            }
        },
        div { class: "queue-header",
            if !panel { h1 { {t("Очередь")} } }
            div { class: "tabs queue-tabs", "aria-label": t("Прослушивание"),
                for (value, label) in [(false, t("Далее")), (true, t("История"))] {
                    button { key: "{label}", "aria-pressed": (player.show_history == value).to_string(), onclick: move |_| ui.update(|p| p.show_history = value), "{label}" }
                }
            }
            if panel {
                IconButton { icon: "close", label: t("Закрыть очередь"), action: move |_| ui.update(Player::toggle_queue_panel) }
            }
        }
        if !history {
            div { style: "display:flex;flex-wrap:wrap;gap:6px;align-items:center;",
                if let Some(current)=&queue.current {
                    button { class:"queue-clear", onclick: move |_| super::super::shell::focus("queue-current"), {t("Показать играющий трек")} }
                    span { id:"queue-current", tabindex:"-1", class:"subtle", style:"max-width:100%;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;", "{current.artist} · {current.title}" }
                }
                if player.can_edit_queue() {
                    for redo in [false,true] {
                        if let Some(action)=player.edits.label(redo) {
                            button { class:"queue-clear", title:if redo {"Ctrl+Y"} else {"Ctrl+Z"},
                                onclick: move |_|ui.update(|p|p.queue_edit(redo)),
                                if redo { {tf("Повторить {}", &[&t(action)])} } else { {tf("Отменить {}", &[&t(action)])} }
                            }
                        }
                    }
                }
            }
        }
        if history {
            QueueList { part: QueuePart::History }
        } else {
            if player.has_catalog() && player.can_edit_queue() {
                button { class:"queue-clear", onclick: move |_|ui.update(Player::check_queue),
                    if player.scan.active { {t("Отменить проверку")} } else { {t("Проверить недоступные треки")} }
                }
                if player.scan.total>0 {
                    span { class:"subtle", role:"status", " {player.scan.done} / {player.scan.total}" }
                    if let Some(reason)=player.scan.error { p { "{reason}" } }
                    for (i,(track,options,applied)) in player.scan.pairs.iter().enumerate() {
                        div { key:"{track.id}", style:"display:flex;flex-wrap:wrap;gap:6px;",
                            span { "{track.artist} · {track.title}" }
                            if *applied {
                                button { class:"queue-clear",onclick:move |_|ui.update(|p|p.apply_reissue(i,None)),{t("Отменить замену")} }
                            } else if options.is_empty() {
                                span { class:"subtle",{t("Замена не найдена")} }
                            } else {
                                if options.len()>1 { span { {t("Несколько версий")} } }
                                for (k,item) in options.iter().enumerate(){
                                    button { class:"queue-clear", onclick:move |_|ui.update(|p|p.apply_reissue(i,Some(k))),
                                        {tf("Заменить на {}",&[&item.album])} " · {item.id}"
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if own {
                div { class: "own-queue", QueueList { part: QueuePart::Own } }
            }
            if rest || !own {
                QueueList { part: QueuePart::Rest }
            }
        }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum QueuePart {
    /// The listener's own queue.
    Own,
    Rest,
    History,
}

/// One list of the queue under its heading.
#[component]
fn QueueList(part: QueuePart) -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let _ = ui.queue.read();
    let player = ui.player.peek();
    let queue = &player.settings.queue;
    let history = part == QueuePart::History;
    let own = part == QueuePart::Own;
    let mut limit = use_signal(|| 90_usize);
    let mut tracks = Vec::new();
    let mut positions = Vec::new();
    let mut count = 0;
    let mut remaining = 0_u64;
    let visible = limit();
    // Count the whole block, but only copy metadata for the rows we render.
    if history {
        tracks.extend(queue.recent().take(visible).cloned());
        count = queue.played_history().len();
    } else {
        for (index, track) in queue
            .upcoming
            .iter()
            .enumerate()
            .filter(|(_, t)| t.queued_by_user == own)
        {
            if count < visible {
                positions.push(index);
                tracks.push(track.clone());
            }
            count += 1;
            remaining = remaining.saturating_add(track.duration);
        }
    }
    let heading = match part {
        QueuePart::Own => t("Моя очередь"),
        QueuePart::Rest => t("На очереди"),
        QueuePart::History => t("История"),
    };
    let empty = tracks.is_empty();
    rsx! {
        div { class: "queue-heading",
            h2 { "{heading}" }
            if !history && remaining > 0 && player.settings.extensions.queue_time {
                span { class: "queue-length", title: t("Суммарная длительность следующих треков"),
                    "{count} · {time_text(remaining)}"
                }
            }
            if !history && !empty {
                IconButton { icon: "playlist-add", label: t("Добавить очередь в плейлист"), disabled: !player.has_catalog() || player.playlists.busy(),
                    action: move |_| ui.update(|p| {
                        let listed = p.settings.queue.upcoming.iter().filter(|t| t.queued_by_user == own).cloned().collect();
                        p.choose_playlist(listed);
                    }) }
                button { class: "queue-clear", disabled: !player.can_edit_queue(), onclick: move |_| ui.update(|p| {
                    if p.settings.confirm_queue && own {
                        p.confirmation = Some(Confirmation::ClearOwnQueue);
                    } else if own {
                        p.clear_own_queue();
                    } else if p.settings.confirm_queue {
                        p.confirmation = Some(Confirmation::ClearQueue);
                    } else {
                        p.clear_queue();
                    }
                }), {t("Очистить")} }
            }
        }
        if empty {
            p { class: "empty", if history { {t("В истории пока нет треков.")} } else { {t("Добавьте треки, чтобы продолжить прослушивание.")} } }
        } else {
            Tracks { key: "{heading}", tracks, queue: !history, single: history,
                positions: (!history).then_some(positions), paged: true }
            if visible < count {
                button { class: "button more-tracks", onclick: move |_| *limit.write() += 90, {t("Показать ещё")} }
            }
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
