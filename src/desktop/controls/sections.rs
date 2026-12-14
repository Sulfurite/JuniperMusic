//! Loopy Loop for Juniper. Interaction reference: khanhas' Spicetify extension.
use super::*;
use crate::model::LoopMarkers;

fn stamp(ms: u64) -> String {
    format!("{}.{:03}", time_text(ms), ms % 1000)
}

#[derive(Clone, Copy, PartialEq)]
enum Point {
    Start,
    End,
    Skip(usize, bool),
}

impl Point {
    fn get(self, m: &LoopMarkers) -> Option<u64> {
        match self {
            Self::Start => m.start,
            Self::End => m.end,
            Self::Skip(i, end) => m.skips.get(i).map(|&(a, b)| if end { b } else { a }),
        }
    }

    fn put(self, m: &mut LoopMarkers, value: Option<u64>) {
        match self {
            Self::Start => m.start = value,
            Self::End => m.end = value,
            Self::Skip(i, end) => {
                if let Some(ms) = value {
                    if end { m.skips[i].1 = ms; } else { m.skips[i].0 = ms; }
                } else {
                    m.skips.remove(i);
                }
            }
        }
    }
}

fn save(ui: Ui, generation: u64, mut marks: LoopMarkers) {
    marks.skips.sort_unstable();
    ui.update(|p| {
        if p.generation != generation || !p.markers_enabled() { return; }
        let Some(track) = p.settings.queue.current.as_ref() else { return };
        if !marks.valid(p.duration()) {
            p.notice(t("Проверьте границы трека и пересечения пропусков."));
            return;
        }
        let map = &mut p.settings.extensions.loopy_tracks;
        if marks == LoopMarkers::default() {
            map.remove(&track.id);
        } else {
            map.insert(track.id.clone(), marks);
        }
        p.skip_from = None;
        p.cancel_fade();
        p.check_crossfade();
        p.changed();
    });
}

#[component]
pub(super) fn Ticks(markers: LoopMarkers, duration: u64) -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.playback.read();
    let pending = ui.player.peek().skip_from;
    let percent = |ms| ms as f64 * 100.0 / duration.max(1) as f64;
    rsx! {
        div { class: "section-ticks", "aria-hidden": "true",
            if let Some(a) = markers.start {
                i { class: "section-start", style: "left:{percent(a)}%" }
            }
            if let Some(b) = markers.end {
                i { class: "section-end", style: "right:{100.0 - percent(b)}%" }
            }
            if let Some(first) = pending {
                i { class: "section-start section-pending", style: "left:{percent(first)}%" }
            }
            for (a, b) in markers.skips {
                i { class: "section-skip", style: "left:{percent(a)}%;width:{percent(b-a)}%" }
            }
        }
    }
}

#[component]
fn Adjust(generation: u64, point: Point, label: &'static str) -> Element {
    let ui = use_context::<Ui>();
    let mut expanded = use_signal(|| false);
    let _ = ui.structure.read();
    let player = ui.player.peek();
    let Some(marks) = player.current_markers() else { return rsx! {} };
    let Some(ms) = point.get(marks) else { return rsx! {} };
    let remove = if matches!(point, Point::Skip(..)) { t("Удалить участок") } else { t("Убрать метку") };
    rsx! {
        div { class: "section-adjust",
            button { "aria-expanded": expanded().to_string(), onclick: move |event| {
                event.stop_propagation();
                expanded.toggle();
            }, "{label} · {stamp(ms)}" }
            if expanded() {
            div { class: "section-deltas",
                for delta in [-500i64, -100, -10, 10, 100, 500] {
                    button { onclick: move |event| {
                        event.stop_propagation();
                        let updated = ui.player.peek().current_markers().cloned();
                        if let Some(mut updated) = updated && let Some(at) = point.get(&updated) {
                            point.put(&mut updated, Some(at.saturating_add_signed(delta)));
                            save(ui, generation, updated);
                        }
                    }, "{delta:+}" }
                }
            }
            button { onclick: move |_| {
                let current = ui.player.peek().current_markers().cloned();
                if let Some(mut current) = current && point.get(&current).is_some() {
                    point.put(&mut current, None);
                    save(ui, generation, current);
                }
            }, "{remove}" }
            }
        }
    }
}

#[component]
pub(super) fn Editor(generation: u64, at: u64) -> Element {
    let ui = use_context::<Ui>();
    let _ = ui.structure.read();
    let _ = ui.playback.read();
    let player = ui.player.peek();
    if generation != player.generation || !player.markers_enabled() { return rsx! {} }
    let pending = player.skip_from;
    let marks = player.current_markers().cloned().unwrap_or_default();
    let count = marks.skips.len();
    rsx! {
        div { class: "section-editor",
            div { class: "menu-note", "Loopy Loop · {stamp(at)}" }
            for (point, title) in [(Point::Start, t("Задать начало трека")), (Point::End, t("Задать конец трека"))] {
                button { onclick: {
                    let mut next = marks.clone();
                    point.put(&mut next, Some(at));
                    move |_| save(ui, generation, next.clone())
                }, "{title}" }
            }
            if let Some(first) = pending {
                {
                    let (from, to) = (first.min(at), first.max(at));
                    let mut next = marks.clone();
                    next.skips.push((from, to));
                    rsx! {
                        button { disabled: from == to, onclick: move |_| save(ui, generation, next.clone()),
                            {tf("Пропустить с {} до {}", &[&stamp(from), &stamp(to)])}
                        }
                    }
                }
                button { onclick: move |_| ui.update(|p| p.skip_from = None), {t("Отменить начало пропуска")} }
            } else if count >= LoopMarkers::MAX_SKIPS {
                div { class: "menu-note", {t("Добавлено 10 участков пропуска")} }
            } else {
                button {
                    onclick: move |_| ui.update(|p| {
                        if p.generation == generation { p.skip_from = Some(at); }
                    }), {t("Начать участок пропуска")}
                }
            }
            if marks != LoopMarkers::default() {
                hr {}
                div { class: "menu-note", {t("Точная настройка, мс")} }
                Adjust { generation, point: Point::Start, label: t("Начало трека") }
                Adjust { generation, point: Point::End, label: t("Конец трека") }
                for i in 0..count {
                    Adjust { generation, point: Point::Skip(i, false), label: t("Начало пропуска") }
                    Adjust { generation, point: Point::Skip(i, true), label: t("Конец пропуска") }
                }
                if count > 0 && (marks.start.is_some() || marks.end.is_some()) {
                    button { onclick: {
                        let mut next = marks.clone();
                        next.skips.clear();
                        move |_| save(ui, generation, next.clone())
                    }, {t("Убрать все пропуски")} }
                    button { onclick: {
                        let next = LoopMarkers { skips: marks.skips.clone(), ..Default::default() };
                        move |_| save(ui, generation, next.clone())
                    }, {t("Сбросить начало и конец")} }
                }
                button { onclick: move |_| save(ui, generation, LoopMarkers::default()), {t("Удалить все метки")} }
            }
        }
    }
}
