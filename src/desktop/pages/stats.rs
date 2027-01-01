//! Listening Statistics tab («Статистика»).

use super::*;
use crate::{
    i18n::number,
    stats::{StatsPeriod, WEEKDAY_LABELS, compute, format_listening_time},
};

#[component]
pub(super) fn Stats() -> Element {
    let ui = use_context::<Ui>();
    let mut selected = use_signal(|| None::<usize>);
    let mut period = use_signal(StatsPeriod::default);
    let _ = ui.structure.read();
    let _ = ui.queue.read();
    let player = ui.player.peek();
    let active_period = period();
    let stats = compute(&player.settings.queue, active_period);
    let week = crate::stats::week(&player.settings.queue,time::OffsetDateTime::now_utc(),crate::stats::local_utc_offset());
    let top = week.iter().map(|d| d.ms).max().unwrap_or(1).max(1);
    let playable = player.playable();
    let has_catalog = player.has_catalog();
    let max_track_plays = stats.top_tracks.first().map_or(1, |item| item.plays.max(1));
    let max_artist_plays = stats.top_artists.first().map_or(1, |item| item.plays.max(1));
    let max_album_plays = stats.top_albums.first().map_or(1, |item| item.plays.max(1));

    rsx! {
        div { class: "stats-page",
            div { class: "stats-header",
                h1 { {t("Статистика")} }
                div { class: "tabs stats-periods", "aria-label": t("Период статистики"),
                    for candidate in StatsPeriod::ALL {
                        button {
                            key: "{candidate:?}",
                            "aria-pressed": (active_period == candidate).to_string(),
                            onclick: move |_| period.set(candidate),
                            "{candidate.label()}"
                        }
                    }
                }
            }

            section { class: "stats-card",
                h2 { {t("Эта неделя")} }
                div { class: "stats-bars stats-current-week",
                    for (i, day) in week.iter().enumerate() {
                        button { key: "{i}", class: "stats-bar-col", "aria-pressed": (selected()==Some(i)).to_string(),
                            onclick: move |_| selected.set((selected()!=Some(i)).then_some(i)),
                            span { class: "stats-bar-label", "{format_listening_time(day.ms)}" }
                            span { class: "stats-bar-track",
                                span { class: "stats-bar-fill", style: "height:{3 + day.ms * 64 / top}px;" }
                            }
                            span { class: "stats-bar-label", "{t(WEEKDAY_LABELS[i])}" }
                        }
                    }
                }
                if let Some(day) = selected() {
                    if week[day].songs.is_empty() { p { {t("Нет прослушиваний за этот период")} } }
                    for (title, ms) in &week[day].songs {
                        p { "{title} · {format_listening_time(*ms)}" }
                    }
                }
                if stats.estimated { p { class: "stats-card-note", {t("Для старых записей время указано приблизительно.")} } }
            }
            if stats.total_plays == 0 {
                section { class: "stats-empty", role: "status",
                    h2 {
                        if active_period == StatsPeriod::AllTime {
                            {t("Статистика пока пуста")}
                        } else {
                            {t("Нет прослушиваний за этот период")}
                        }
                    }
                    p {
                        if active_period == StatsPeriod::AllTime {
                            {t("Слушайте музыку в Juniper Music — здесь появятся любимые треки, артисты, альбомы и графики активности.")}
                        } else {
                            {t("Попробуйте выбрать более длинный период или послушайте что-нибудь прямо сейчас.")}
                        }
                    }
                }
            } else {
                section { class: "stats-kpis", "aria-label": t("Сводка прослушиваний"),
                    div { class: "stats-kpi",
                        span { class: "stats-kpi-label", {t("Время прослушивания")} }
                        strong { class: "stats-kpi-value", "{format_listening_time(stats.total_ms)}" }
                    }
                    div { class: "stats-kpi",
                        span { class: "stats-kpi-label", {t("Прослушивания")} }
                        strong { class: "stats-kpi-value", "{number(stats.total_plays)}" }
                    }
                    div { class: "stats-kpi",
                        span { class: "stats-kpi-label", {t("Уникальные треки")} }
                        strong { class: "stats-kpi-value", "{number(stats.unique_tracks as u64)}" }
                    }
                    div { class: "stats-kpi",
                        span { class: "stats-kpi-label", {t("Уникальные артисты")} }
                        strong { class: "stats-kpi-value", "{number(stats.unique_artists as u64)}" }
                    }
                }

                section { class: "stats-charts",
                    div { class: "stats-card",
                        div { class: "stats-card-head",
                            h2 { {t("По дням недели")} }
                            if stats.used_legacy_fallback && stats.timed_plays == 0 {
                                span { class: "stats-card-note", {t("Заполнится по мере новых прослушиваний")} }
                            }
                        }
                        div { class: "stats-bars stats-bars-weekdays",
                            for (index, bucket) in stats.by_weekday.iter().enumerate() {
                                {
                                    let day_label = t(WEEKDAY_LABELS[index]);
                                    let height_px = if bucket.plays == 0 {
                                        3.0
                                    } else {
                                        (bucket.ratio * 92.0).max(8.0)
                                    };
                                    let tooltip = format!(
                                        "{day_label}: {}",
                                        tn(u64::from(bucket.plays), "{n} прослушивание|{n} прослушивания|{n} прослушиваний")
                                    );
                                    rsx! {
                                        div { key: "{index}", class: "stats-bar-col", title: "{tooltip}",
                                            div { class: "stats-bar-track",
                                                div {
                                                    class: "stats-bar-fill",
                                                    "data-empty": (bucket.plays == 0).to_string(),
                                                    style: "height:{height_px:.1}px;",
                                                }
                                            }
                                            span { class: "stats-bar-label", "{day_label}" }
                                        }
                                    }
                                }
                            }
                        }
                    }

                    div { class: "stats-card",
                        div { class: "stats-card-head",
                            h2 { {t("По часам дня")} }
                            if stats.timed_plays > 0 {
                                span { class: "stats-card-note", "00:00 – 23:00" }
                            }
                        }
                        div { class: "stats-bars stats-bars-hours",
                            for (hour, bucket) in stats.by_hour.iter().enumerate() {
                                {
                                    let height_px = if bucket.plays == 0 {
                                        3.0
                                    } else {
                                        (bucket.ratio * 92.0).max(8.0)
                                    };
                                    let show_label = matches!(hour, 0 | 6 | 12 | 18 | 23);
                                    let label = if show_label { format!("{hour:02}") } else { String::new() };
                                    let tooltip = format!(
                                        "{hour:02}:00 — {}",
                                        tn(u64::from(bucket.plays), "{n} прослушивание|{n} прослушивания|{n} прослушиваний")
                                    );
                                    rsx! {
                                        div { key: "{hour}", class: "stats-bar-col", title: "{tooltip}",
                                            div { class: "stats-bar-track",
                                                div {
                                                    class: "stats-bar-fill",
                                                    "data-empty": (bucket.plays == 0).to_string(),
                                                    style: "height:{height_px:.1}px;",
                                                }
                                            }
                                            span { class: "stats-bar-label", "{label}" }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                if !stats.top_tracks.is_empty() {
                    section { class: "stats-card",
                        div { class: "stats-card-head",
                            h2 { {t("Топ треков")} }
                        }
                        div { class: "stats-rank-list",
                            for (rank, entry) in stats.top_tracks.iter().enumerate() {
                                {
                                    let track = entry.track.clone();
                                    let can_play = playable && track.playable();
                                    let width_pct = ((entry.plays as f32 / max_track_plays as f32) * 100.0).clamp(4.0, 100.0);
                                    let plays_text = tn(
                                        u64::from(entry.plays),
                                        "{n} прослушивание|{n} прослушивания|{n} прослушиваний",
                                    );
                                    rsx! {
                                        button {
                                            key: "{rank}-{track.store}-{track.id}-{track.title}",
                                            class: "stats-rank-row stats-track-row",
                                            disabled: !can_play,
                                            onclick: move |_| ui.transport(|p| p.track_action(&track, TrackAction::Play)),
                                            span { class: "stats-rank-num", "{rank + 1}" }
                                            Cover { art: entry.track.art.clone(), pixels: 96 }
                                            div { class: "stats-rank-info",
                                                span { class: "stats-rank-title", "{entry.track.title}" }
                                                span { class: "stats-rank-sub", "{entry.track.artist}" }
                                                div { class: "stats-rank-meter",
                                                    div { class: "stats-rank-meter-fill", style: "width:{width_pct:.1}%;" }
                                                }
                                            }
                                            div { class: "stats-rank-stat",
                                                span { class: "stats-rank-plays", "{plays_text}" }
                                                span { class: "stats-rank-time", "{format_listening_time(entry.total_ms)}" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                div { class: "stats-two-col",
                    section { class: "stats-card",
                        div { class: "stats-card-head",
                            h2 { {t("Топ артистов")} }
                        }
                        if stats.top_artists.is_empty() {
                            p { class: "subtle", {t("Данных пока нет.")} }
                        } else {
                            div { class: "stats-rank-list",
                                for (rank, entry) in stats.top_artists.iter().enumerate() {
                                    {
                                        let sample = entry.sample_track.clone();
                                        let can_open = has_catalog && !sample.artist.trim().is_empty();
                                        let width_pct = ((entry.plays as f32 / max_artist_plays as f32) * 100.0).clamp(4.0, 100.0);
                                        let plays_text = tn(
                                            u64::from(entry.plays),
                                            "{n} прослушивание|{n} прослушивания|{n} прослушиваний",
                                        );
                                        rsx! {
                                            button {
                                                key: "{rank}-{entry.name}",
                                                class: "stats-rank-row stats-artist-row",
                                                disabled: !can_open,
                                                onclick: move |_| ui.update(|p| p.open_artist_for(&sample)),
                                                span { class: "stats-rank-num", "{rank + 1}" }
                                                Cover { art: entry.art.clone(), pixels: 96 }
                                                div { class: "stats-rank-info",
                                                    span { class: "stats-rank-title", "{entry.name}" }
                                                    div { class: "stats-rank-meter",
                                                        div { class: "stats-rank-meter-fill", style: "width:{width_pct:.1}%;" }
                                                    }
                                                }
                                                div { class: "stats-rank-stat",
                                                    span { class: "stats-rank-plays", "{plays_text}" }
                                                    span { class: "stats-rank-time", "{format_listening_time(entry.total_ms)}" }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }

                    section { class: "stats-card",
                        div { class: "stats-card-head",
                            h2 { {t("Топ альбомов")} }
                        }
                        if stats.top_albums.is_empty() {
                            p { class: "subtle", {t("Данных пока нет.")} }
                        } else {
                            div { class: "stats-rank-list",
                                for (rank, entry) in stats.top_albums.iter().enumerate() {
                                    {
                                        let sample = entry.sample_track.clone();
                                        let can_open = has_catalog && sample.in_catalog() && !sample.album.is_empty();
                                        let width_pct = ((entry.plays as f32 / max_album_plays as f32) * 100.0).clamp(4.0, 100.0);
                                        let plays_text = tn(
                                            u64::from(entry.plays),
                                            "{n} прослушивание|{n} прослушивания|{n} прослушиваний",
                                        );
                                        rsx! {
                                            button {
                                                key: "{rank}-{entry.name}-{entry.artist}",
                                                class: "stats-rank-row stats-album-row",
                                                disabled: !can_open,
                                                onclick: move |_| ui.update(|p| p.track_action(&sample, TrackAction::Album)),
                                                span { class: "stats-rank-num", "{rank + 1}" }
                                                Cover { art: entry.art.clone(), pixels: 96 }
                                                div { class: "stats-rank-info",
                                                    span { class: "stats-rank-title", "{entry.name}" }
                                                    span { class: "stats-rank-sub", "{entry.artist}" }
                                                    div { class: "stats-rank-meter",
                                                        div { class: "stats-rank-meter-fill", style: "width:{width_pct:.1}%;" }
                                                    }
                                                }
                                                div { class: "stats-rank-stat",
                                                    span { class: "stats-rank-plays", "{plays_text}" }
                                                    span { class: "stats-rank-time", "{format_listening_time(entry.total_ms)}" }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
