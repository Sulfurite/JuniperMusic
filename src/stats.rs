//! Listening statistics engine computed from local playback history.

use crate::{
    i18n::{n_, t, tf},
    model::{Queue, Track},
    queue_smart::primary_artist,
};
use std::collections::{HashMap, HashSet};
use time::{OffsetDateTime, UtcOffset};

const TOP_LIMIT: usize = 10;

/// Time range filter for the Listening Statistics tab.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StatsPeriod {
    Days7,
    Days30,
    Year,
    #[default]
    AllTime,
}

impl StatsPeriod {
    pub const ALL: [Self; 4] = [Self::Days7, Self::Days30, Self::Year, Self::AllTime];

    pub fn label(self) -> &'static str {
        match self {
            Self::Days7 => t("7 дней"),
            Self::Days30 => t("30 дней"),
            Self::Year => t("Год"),
            Self::AllTime => t("Всё время"),
        }
    }

    pub fn cutoff(self, now_unix: i64) -> Option<i64> {
        match self {
            Self::Days7 => Some(now_unix.saturating_sub(7 * 86_400)),
            Self::Days30 => Some(now_unix.saturating_sub(30 * 86_400)),
            Self::Year => Some(now_unix.saturating_sub(365 * 86_400)),
            Self::AllTime => None,
        }
    }
}

/// Short weekday labels (Monday..Sunday), marked for translation via `n_`.
pub const WEEKDAY_LABELS: [&str; 7] = [
    n_("Пн"),
    n_("Вт"),
    n_("Ср"),
    n_("Чт"),
    n_("Пт"),
    n_("Сб"),
    n_("Вс"),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TopTrack {
    pub track: Track,
    pub plays: u32,
    pub total_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TopArtist {
    pub name: String,
    pub plays: u32,
    pub total_ms: u64,
    pub art: Option<String>,
    pub sample_track: Track,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TopAlbum {
    pub name: String,
    pub artist: String,
    pub plays: u32,
    pub total_ms: u64,
    pub art: Option<String>,
    pub sample_track: Track,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ActivityBucket {
    pub plays: u32,
    /// Normalized bar height in `0.0..=1.0`.
    pub ratio: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ListeningStats {
    pub period: StatsPeriod,
    pub total_ms: u64,
    pub total_plays: u32,
    pub unique_tracks: usize,
    pub unique_artists: usize,
    pub top_tracks: Vec<TopTrack>,
    pub top_artists: Vec<TopArtist>,
    pub top_albums: Vec<TopAlbum>,
    /// Monday (0) through Sunday (6).
    pub by_weekday: [ActivityBucket; 7],
    /// Hour 00 (0) through Hour 23 (23).
    pub by_hour: [ActivityBucket; 24],
    /// Total plays that carried valid timestamps and populated the activity charts.
    pub timed_plays: u32,
    /// Whether `AllTime` merged or fell back to legacy undated `played` / `play_counts`.
    pub used_legacy_fallback: bool,
    pub estimated: bool,
}

impl Default for ListeningStats {
    fn default() -> Self {
        Self {
            period: StatsPeriod::AllTime,
            total_ms: 0,
            total_plays: 0,
            unique_tracks: 0,
            unique_artists: 0,
            top_tracks: Vec::new(),
            top_artists: Vec::new(),
            top_albums: Vec::new(),
            by_weekday: [ActivityBucket::default(); 7],
            by_hour: [ActivityBucket::default(); 24],
            timed_plays: 0,
            used_legacy_fallback: false,
            estimated: false,
        }
    }
}

/// Computes listening statistics using the current wall-clock time and local UTC offset.
pub fn compute(queue: &Queue, period: StatsPeriod) -> ListeningStats {
    let now = OffsetDateTime::now_utc().unix_timestamp();
    compute_at(queue, period, now, local_utc_offset())
}

/// Deterministic entry point for tests and timezone-aware aggregation.
pub fn compute_at(
    queue: &Queue,
    period: StatsPeriod,
    now_unix: i64,
    offset: UtcOffset,
) -> ListeningStats {
    let cutoff = period.cutoff(now_unix);

    let mut total_ms: u64 = 0;
    let mut total_plays: u32 = 0;
    let mut timed_plays: u32 = 0;
    let mut used_legacy_fallback = false;
    let mut estimated = false;

    let mut weekday_counts = [0u32; 7];
    let mut hour_counts = [0u32; 24];

    let mut track_acc: HashMap<String, (Track, u32, u64)> = HashMap::new();
    let mut artist_acc: HashMap<String, (String, u32, u64, Option<String>, Track)> = HashMap::new();
    type AlbumTotals = (String, String, u32, u64, Option<String>, Track);
    let mut album_acc: HashMap<(String, String), AlbumTotals> = HashMap::new();
    let mut unique_track_keys: HashSet<String> = HashSet::new();
    let mut unique_artist_keys: HashSet<String> = HashSet::new();

    // Count timestamped events per (store, id) so AllTime can merge legacy play_counts cleanly
    // without double counting.
    let mut event_counts_by_id: HashMap<(String, String), u32> = HashMap::new();

    let mut record = |track: &Track, plays: u32, ms: u64| {
        if plays == 0 {
            return;
        }
        total_plays = total_plays.saturating_add(plays);
        total_ms = total_ms.saturating_add(ms);

        let tkey = track_stat_key(track);
        unique_track_keys.insert(tkey.clone());
        track_acc
            .entry(tkey)
            .and_modify(|entry| {
                entry.1 = entry.1.saturating_add(plays);
                entry.2 = entry.2.saturating_add(ms);
                if entry.0.art.is_none() && track.art.is_some() {
                    entry.0 = track.clone();
                }
            })
            .or_insert_with(|| (track.clone(), plays, ms));

        let artist_display = track.artist.trim();
        let artist_key = primary_artist(artist_display);
        if !artist_key.is_empty() {
            unique_artist_keys.insert(artist_key.clone());
            artist_acc
                .entry(artist_key)
                .and_modify(|entry| {
                    entry.1 = entry.1.saturating_add(plays);
                    entry.2 = entry.2.saturating_add(ms);
                    // Prefer the shorter/primary artist name (e.g. "Daft Punk" over "Daft Punk feat. ...").
                    if artist_display.len() < entry.0.len() {
                        entry.0 = artist_display.to_owned();
                    }
                    if entry.3.is_none() && track.art.is_some() {
                        entry.3 = track.art.clone();
                    }
                })
                .or_insert_with(|| {
                    (
                        artist_display.to_owned(),
                        plays,
                        ms,
                        track.art.clone(),
                        track.clone(),
                    )
                });
        }

        let album_display = track.album.trim();
        if !album_display.is_empty() {
            let album_key = (album_display.to_lowercase(), primary_artist(artist_display));
            album_acc
                .entry(album_key)
                .and_modify(|entry| {
                    entry.2 = entry.2.saturating_add(plays);
                    entry.3 = entry.3.saturating_add(ms);
                    if entry.4.is_none() && track.art.is_some() {
                        entry.4 = track.art.clone();
                    }
                })
                .or_insert_with(|| {
                    (
                        album_display.to_owned(),
                        artist_display.to_owned(),
                        plays,
                        ms,
                        track.art.clone(),
                        track.clone(),
                    )
                });
        }
    };

    for event in queue.play_events() {
        if let Some(min_ts) = cutoff
            && event.played_at < min_ts
        {
            continue;
        }
        estimated |= event.heard_ms.is_none();
        let duration_ms = if let Some(ms) = event.heard_ms { ms } else if event.duration_ms > 0 {
            event.duration_ms
        } else {
            event.track.duration
        };
        record(&event.track, 1, duration_ms);

        if !event.track.id.is_empty() {
            let key = (event.track.store.clone(), event.track.id.clone());
            *event_counts_by_id.entry(key).or_default() += 1;
        }

        if let Ok(dt) = OffsetDateTime::from_unix_timestamp(event.played_at) {
            let local = dt.to_offset(offset);
            let weekday = usize::from(local.weekday().number_days_from_monday());
            let hour = usize::from(local.hour());
            if weekday < 7 {
                weekday_counts[weekday] = weekday_counts[weekday].saturating_add(1);
            }
            if hour < 24 {
                hour_counts[hour] = hour_counts[hour].saturating_add(1);
            }
            timed_plays = timed_plays.saturating_add(1);
        }
    }

    let mut unknown_legacy: Vec<(String, u32)> = Vec::new();

    // Legacy fallback / smooth merge for AllTime when older history exists in `played` / `play_counts`.
    if period == StatsPeriod::AllTime {
        // Build metadata map from known tracks (prefer newest entries).
        let mut known_tracks: HashMap<(String, String), &Track> = HashMap::new();
        for track in queue
            .upcoming
            .iter()
            .chain(queue.history_tracks().iter())
            .chain(queue.current.iter())
            .chain(queue.played_history().iter())
            .chain(queue.play_events().iter().map(|e| &e.track))
        {
            if !track.id.is_empty() {
                known_tracks.insert((track.store.clone(), track.id.clone()), track);
            }
        }

        if let Some(counts_map) = queue.play_counts_map() {
            for (store, tracks) in counts_map {
                for (id, &count) in tracks {
                    let key = (store.clone(), id.clone());
                    let already = event_counts_by_id.get(&key).copied().unwrap_or(0);
                    let extra = count.saturating_sub(already);
                    if extra == 0 {
                        continue;
                    }
                    used_legacy_fallback = true;
                    if let Some(track) = known_tracks.get(&key) {
                        record(track, extra, track.duration.saturating_mul(u64::from(extra)));
                    } else {
                        unknown_legacy.push((format!("{store}:{id}"), extra));
                    }
                }
            }
        } else if queue.play_events().is_empty() && !queue.played_history().is_empty() {
            // Unrestored legacy settings with only `played`.
            used_legacy_fallback = true;
            for track in queue.played_history() {
                record(track, 1, track.duration);
            }
        }

        // Also handle non-playable tracks in `played` when `play_events` is empty (they are not in `play_counts`).
        if queue.play_events().is_empty() {
            for track in queue.played_history().iter().filter(|t| !t.playable()) {
                used_legacy_fallback = true;
                record(track, 1, track.duration);
            }
        }
    }

    drop(record);
    for (key, extra) in unknown_legacy {
        total_plays = total_plays.saturating_add(extra);
        unique_track_keys.insert(key);
    }

    let mut top_tracks: Vec<TopTrack> = track_acc
        .into_values()
        .map(|(track, plays, total_ms)| TopTrack {
            track,
            plays,
            total_ms,
        })
        .collect();
    top_tracks.sort_by(|a, b| {
        b.plays
            .cmp(&a.plays)
            .then_with(|| b.total_ms.cmp(&a.total_ms))
            .then_with(|| a.track.title.cmp(&b.track.title))
    });
    top_tracks.truncate(TOP_LIMIT);

    let mut top_artists: Vec<TopArtist> = artist_acc
        .into_values()
        .map(|(name, plays, total_ms, art, sample_track)| TopArtist {
            name,
            plays,
            total_ms,
            art,
            sample_track,
        })
        .collect();
    top_artists.sort_by(|a, b| {
        b.plays
            .cmp(&a.plays)
            .then_with(|| b.total_ms.cmp(&a.total_ms))
            .then_with(|| a.name.cmp(&b.name))
    });
    top_artists.truncate(TOP_LIMIT);

    let mut top_albums: Vec<TopAlbum> = album_acc
        .into_values()
        .map(|(name, artist, plays, total_ms, art, sample_track)| TopAlbum {
            name,
            artist,
            plays,
            total_ms,
            art,
            sample_track,
        })
        .collect();
    top_albums.sort_by(|a, b| {
        b.plays
            .cmp(&a.plays)
            .then_with(|| b.total_ms.cmp(&a.total_ms))
            .then_with(|| a.name.cmp(&b.name))
    });
    top_albums.truncate(TOP_LIMIT);

    let by_weekday = normalize_buckets(&weekday_counts);
    let by_hour = normalize_buckets(&hour_counts);

    ListeningStats {
        period,
        total_ms,
        total_plays,
        unique_tracks: unique_track_keys.len(),
        unique_artists: unique_artist_keys.len(),
        top_tracks,
        top_artists,
        top_albums,
        by_weekday,
        by_hour,
        timed_plays,
        used_legacy_fallback,
        estimated: estimated || used_legacy_fallback,
    }
}

fn track_stat_key(track: &Track) -> String {
    if !track.id.is_empty() {
        format!("{}:{}", track.store, track.id)
    } else {
        format!(
            "meta:{}:{}",
            track.title.trim().to_lowercase(),
            track.artist.trim().to_lowercase()
        )
    }
}

fn normalize_buckets<const N: usize>(counts: &[u32; N]) -> [ActivityBucket; N] {
    let max = counts.iter().copied().max().unwrap_or(0);
    std::array::from_fn(|i| ActivityBucket {
        plays: counts[i],
        ratio: if max > 0 {
            (counts[i] as f32 / max as f32).clamp(0.0, 1.0)
        } else {
            0.0
        },
    })
}

/// Formats total listening time cleanly (e.g. «2 ч 15 мин», «42 мин», «45 с»).
pub fn format_listening_time(total_ms: u64) -> String {
    if total_ms == 0 {
        return tf("{} мин", &[&0u64]);
    }
    let total_seconds = total_ms / 1_000;
    if total_seconds < 60 {
        return tf("{} с", &[&total_seconds.max(1)]);
    }
    let total_minutes = total_seconds / 60;
    if total_minutes < 60 {
        return tf("{} мин", &[&total_minutes]);
    }
    let hours = total_minutes / 60;
    let minutes = total_minutes % 60;
    if minutes == 0 {
        tf("{} ч", &[&hours])
    } else {
        tf("{} ч {} мин", &[&hours, &minutes])
    }
}

/// Returns the system's current UTC offset on Windows, or UTC elsewhere.
pub fn local_utc_offset() -> UtcOffset {
    #[cfg(windows)]
    {
        #[repr(C)]
        struct SystemTime {
            year: u16,
            month: u16,
            day_of_week: u16,
            day: u16,
            hour: u16,
            minute: u16,
            second: u16,
            milliseconds: u16,
        }
        #[repr(C)]
        struct TimeZoneInformation {
            bias: i32,
            standard_name: [u16; 32],
            standard_date: SystemTime,
            standard_bias: i32,
            daylight_name: [u16; 32],
            daylight_date: SystemTime,
            daylight_bias: i32,
        }
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetTimeZoneInformation(info: *mut TimeZoneInformation) -> u32;
        }
        const TIME_ZONE_ID_STANDARD: u32 = 1;
        const TIME_ZONE_ID_DAYLIGHT: u32 = 2;
        const TIME_ZONE_ID_INVALID: u32 = 0xFFFF_FFFF;

        let mut info = std::mem::MaybeUninit::<TimeZoneInformation>::zeroed();
        // SAFETY: `info` is a valid pointer to `TIME_ZONE_INFORMATION`.
        let kind = unsafe { GetTimeZoneInformation(info.as_mut_ptr()) };
        if kind != TIME_ZONE_ID_INVALID {
            // SAFETY: initialized by `GetTimeZoneInformation` on non-invalid return.
            let info = unsafe { info.assume_init() };
            let total_bias_min = match kind {
                TIME_ZONE_ID_STANDARD => info.bias.saturating_add(info.standard_bias),
                TIME_ZONE_ID_DAYLIGHT => info.bias.saturating_add(info.daylight_bias),
                _ => info.bias,
            };
            // Windows bias satisfies UTC = local + bias, so local offset = -bias.
            if let Some(secs) = total_bias_min.checked_neg().and_then(|m| m.checked_mul(60))
                && let Ok(offset) = UtcOffset::from_whole_seconds(secs)
            {
                return offset;
            }
        }
    }
    UtcOffset::UTC
}

// The outgoing song owns the mix up to joined_ms. Each output
// reopening has a new clock, independent of source seek positions.
pub fn heard_delta(previous: &crate::model::State, next: &crate::model::State, elapsed: u64, joining: bool) -> u64 {
    use crate::model::Playback;
    if previous.status != Playback::Playing || !matches!(next.status, Playback::Playing | Playback::Paused | Playback::Ended) {
        return 0;
    }
    let distance = if next.clock != 0 {
        if previous.clock != next.clock { return 0; }
        let end = if joining { next.joined_ms } else { next.output_ms };
        end.saturating_sub(previous.output_ms)
    } else {
        next.position.saturating_sub(previous.position)
    };
    if distance > elapsed.saturating_add(500) { 0 } else { distance }
}

#[derive(Default)]
pub struct Day {
    pub ms: u64,
    pub songs: Vec<(String, u64)>,
}

pub fn week(queue: &Queue, now: OffsetDateTime, offset: UtcOffset) -> [Day; 7] {
    let local = now.to_offset(offset);
    let monday = local.date().to_julian_day() - i32::from(local.weekday().number_days_from_monday());
    let mut days: [Day; 7] = Default::default();
    type Totals<'a> = HashMap<(&'a str,&'a str), (String,u64)>;
    let mut songs: [Totals<'_>;7] = Default::default();
    for e in queue.play_events() {
        let Ok(start) = OffsetDateTime::from_unix_timestamp(e.played_at) else { continue };
        let mut day = start.to_offset(offset).date().to_julian_day() - monday;
        let mut left = e.heard_ms.unwrap_or(e.duration_ms).min(86_400_000);
        let mut space = (86_400 - (e.played_at+i64::from(offset.whole_seconds())).rem_euclid(86_400)) as u64 * 1000;
        while left > 0 {
            let heard = left.min(space);
            if (0..7).contains(&day) {
                let i = day as usize;
                days[i].ms += heard;
                let entry = songs[i].entry((&e.track.store,&e.track.id))
                    .or_insert_with(|| (format!("{} · {}", e.track.artist, e.track.title),0));
                entry.1 += heard;
            }
            left -= heard;
            space = 86_400_000;
            day += 1;
        }
    }
    for (day, map) in days.iter_mut().zip(songs) {
        day.songs = map.into_values().collect();
        day.songs.sort_by(|a,b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        day.songs.truncate(5);
    }
    days
}

#[test]
fn actual_time_ignores_seek_stalls_and_counts_one_output() {
    use crate::model::{PlayOutcome,Playback,State};
    let frame = |out| State { clock:1, status:Playback::Playing, output_ms:out, ..Default::default() };
    let mut q=Queue::default();
    q.start(Track {id:"1".into(),duration:240000,..Default::default()});
    q.log_playback();
    q.count_heard(heard_delta(&frame(0),&frame(5000),5000,false),Some(PlayOutcome::Skipped));
    assert_eq!(compute(&q,StatsPeriod::AllTime).total_ms,5000);
    assert_eq!(heard_delta(&frame(0),&frame(180000),500,false),0);
    assert_eq!(heard_delta(&frame(1200),&frame(1200),8000,false),0);
    let joined = State {joined_ms:32000,position:6000,..frame(32000)};
    assert_eq!(heard_delta(&frame(0),&joined,32000,true)+heard_delta(&joined,&frame(58000),26000,false),58000);
}

#[test]
fn week_splits_midnight_and_uses_local_offset() {
    let mut q=Queue::default();
    let now=OffsetDateTime::from_unix_timestamp(5*86400).unwrap();
    assert!(week(&q,now,UtcOffset::UTC).iter().all(|d| d.ms==0));
    q.start(Track {duration:10000,..Default::default()});
    q.log_playback_at(now.unix_timestamp()-5);
    let w=week(&q,now,UtcOffset::UTC);
    assert_eq!((w[0].ms,w[1].ms),(5000,5000));
    assert_eq!(week(&q,now,UtcOffset::from_hms(2,0,0).unwrap())[1].ms,10000);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Queue;

    fn song(id: &str, title: &str, artist: &str, album: &str, duration_ms: u64) -> Track {
        Track {
            id: id.to_owned(),
            store: "us".to_owned(),
            title: title.to_owned(),
            artist: artist.to_owned(),
            album: album.to_owned(),
            duration: duration_ms,
            art: Some(format!("https://example.com/{album}/{{w}}x{{h}}.jpg")),
            ..Track::default()
        }
    }

    #[test]
    fn empty_history_produces_zero_stats() {
        let queue = Queue::default();
        let stats = compute_at(&queue, StatsPeriod::AllTime, 1_750_000_000, UtcOffset::UTC);
        assert_eq!(stats.total_plays, 0);
        assert_eq!(stats.total_ms, 0);
        assert_eq!(stats.unique_tracks, 0);
        assert_eq!(stats.unique_artists, 0);
        assert!(stats.top_tracks.is_empty());
        assert!(stats.top_artists.is_empty());
        assert!(stats.top_albums.is_empty());
        assert!(stats.by_weekday.iter().all(|b| b.plays == 0 && b.ratio == 0.0));
        assert!(stats.by_hour.iter().all(|b| b.plays == 0 && b.ratio == 0.0));
        assert!(!stats.used_legacy_fallback);
    }

    #[test]
    fn period_boundary_filtering_separates_7d_30d_year_and_all_time() {
        let now = 1_750_000_000_i64;
        let mut queue = Queue::default();

        // 2 days ago (in Days7, Days30, Year, AllTime)
        queue.start(song("1", "Recent Hit", "Alpha", "Album A", 180_000));
        queue.log_playback_at(now - 2 * 86_400);

        // 15 days ago (in Days30, Year, AllTime)
        queue.start(song("2", "Month Track", "Beta", "Album B", 240_000));
        queue.log_playback_at(now - 15 * 86_400);

        // 120 days ago (in Year, AllTime)
        queue.start(song("3", "Year Track", "Gamma", "Album C", 300_000));
        queue.log_playback_at(now - 120 * 86_400);

        // 500 days ago (only AllTime)
        queue.start(song("4", "Classic", "Delta", "Album D", 200_000));
        queue.log_playback_at(now - 500 * 86_400);

        let d7 = compute_at(&queue, StatsPeriod::Days7, now, UtcOffset::UTC);
        assert_eq!(d7.total_plays, 1);
        assert_eq!(d7.total_ms, 180_000);
        assert_eq!(d7.unique_tracks, 1);

        let d30 = compute_at(&queue, StatsPeriod::Days30, now, UtcOffset::UTC);
        assert_eq!(d30.total_plays, 2);
        assert_eq!(d30.total_ms, 420_000);
        assert_eq!(d30.unique_tracks, 2);

        let y1 = compute_at(&queue, StatsPeriod::Year, now, UtcOffset::UTC);
        assert_eq!(y1.total_plays, 3);
        assert_eq!(y1.total_ms, 720_000);

        let all = compute_at(&queue, StatsPeriod::AllTime, now, UtcOffset::UTC);
        assert_eq!(all.total_plays, 4);
        assert_eq!(all.total_ms, 920_000);
        assert_eq!(all.unique_artists, 4);
        assert!(!all.used_legacy_fallback);
    }

    #[test]
    fn aggregates_top_tracks_artists_and_albums_by_plays_then_duration() {
        let now = 1_750_000_000_i64;
        let mut queue = Queue::default();

        let t1 = song("1", "Track 1", "Daft Punk", "Discovery", 200_000);
        let t2 = song("2", "Track 2", "Daft Punk feat. Todd", "Discovery", 250_000);
        let t3 = song("3", "Track 3", "Radiohead", "OK Computer", 300_000);

        // Play t1 x3, t2 x2, t3 x2 (same plays as t2, longer total_ms -> t3 ranks ahead of t2).
        for i in 0..3 {
            queue.start(t1.clone());
            queue.log_playback_at(now - i * 60);
        }
        for i in 0..2 {
            queue.start(t2.clone());
            queue.log_playback_at(now - 1000 - i * 60);
        }
        for i in 0..2 {
            queue.start(t3.clone());
            queue.log_playback_at(now - 2000 - i * 60);
        }

        let stats = compute_at(&queue, StatsPeriod::AllTime, now, UtcOffset::UTC);
        assert_eq!(stats.total_plays, 7);
        assert_eq!(stats.total_ms, 3 * 200_000 + 2 * 250_000 + 2 * 300_000);
        assert_eq!(stats.unique_tracks, 3);
        assert_eq!(stats.unique_artists, 2);

        // Top tracks: t1 (3 plays), t3 (2 plays, 600s), t2 (2 plays, 500s).
        assert_eq!(stats.top_tracks[0].track.id, "1");
        assert_eq!(stats.top_tracks[0].plays, 3);
        assert_eq!(stats.top_tracks[1].track.id, "3");
        assert_eq!(stats.top_tracks[1].plays, 2);
        assert_eq!(stats.top_tracks[2].track.id, "2");
        assert_eq!(stats.top_tracks[2].plays, 2);

        // Top artists: Daft Punk (5 plays, primary name normalized), Radiohead (2 plays).
        assert_eq!(stats.top_artists[0].name, "Daft Punk");
        assert_eq!(stats.top_artists[0].plays, 5);
        assert_eq!(stats.top_artists[1].name, "Radiohead");
        assert_eq!(stats.top_artists[1].plays, 2);

        // Top albums: Discovery (5 plays, merged across feat. credit), OK Computer (2 plays).
        assert_eq!(stats.top_albums[0].name, "Discovery");
        assert_eq!(stats.top_albums[0].plays, 5);
        assert!(stats.top_albums[0].art.is_some());
        assert_eq!(stats.top_albums[1].name, "OK Computer");
        assert_eq!(stats.top_albums[1].plays, 2);
    }

    #[test]
    fn weekday_and_hour_bucketing_respects_timezone_offset() {
        // 2025-01-06 is a Monday.
        // 2025-01-06 22:30:00 UTC:
        //   - in UTC: Monday (0), hour 22
        //   - in UTC+3: Tuesday (1), hour 01
        let monday_2230_utc = OffsetDateTime::from_unix_timestamp(1_736_202_600).unwrap();
        assert_eq!(monday_2230_utc.weekday(), time::Weekday::Monday);
        assert_eq!(monday_2230_utc.hour(), 22);

        let mut queue = Queue::default();
        let t = song("1", "Night", "Artist", "Album", 180_000);
        queue.start(t.clone());
        queue.log_playback_at(1_736_202_600);
        queue.start(t.clone());
        queue.log_playback_at(1_736_202_600 + 30);
        // One play earlier on Monday 14:00 UTC (17:00 UTC+3).
        queue.start(t);
        queue.log_playback_at(1_736_172_000);

        let utc_stats = compute_at(&queue, StatsPeriod::AllTime, 1_736_300_000, UtcOffset::UTC);
        assert_eq!(utc_stats.by_weekday[0].plays, 3);
        assert!((utc_stats.by_weekday[0].ratio - 1.0).abs() < 1e-6);
        assert_eq!(utc_stats.by_hour[22].plays, 2);
        assert!((utc_stats.by_hour[22].ratio - 1.0).abs() < 1e-6);
        assert_eq!(utc_stats.by_hour[14].plays, 1);
        assert!((utc_stats.by_hour[14].ratio - 0.5).abs() < 1e-6);

        let plus3 = UtcOffset::from_hms(3, 0, 0).unwrap();
        let msk_stats = compute_at(&queue, StatsPeriod::AllTime, 1_736_300_000, plus3);
        assert_eq!(msk_stats.by_weekday[0].plays, 1); // Monday 17:00
        assert!((msk_stats.by_weekday[0].ratio - 0.5).abs() < 1e-6);
        assert_eq!(msk_stats.by_weekday[1].plays, 2); // Tuesday 01:30
        assert!((msk_stats.by_weekday[1].ratio - 1.0).abs() < 1e-6);
        assert_eq!(msk_stats.by_hour[1].plays, 2);
        assert_eq!(msk_stats.by_hour[17].plays, 1);
    }

    #[test]
    fn legacy_played_and_play_counts_fallback_works_without_double_counting() {
        // Simulate a v0.2.1 settings.json queue without `play_events`.
        let legacy_json = serde_json::json!({
            "played": [
                { "id": "101", "store": "us", "title": "Old Fav", "artist": "Legacy Band", "album": "Archive", "duration": 200000 },
                { "id": "102", "store": "us", "title": "Second", "artist": "Other", "album": "Vault", "duration": 150000 }
            ],
            "play_counts": {
                "us": {
                    "101": 5,
                    "102": 2
                }
            }
        });
        let mut queue: Queue = serde_json::from_value(legacy_json).unwrap();
        assert!(queue.play_events().is_empty());

        let all = compute_at(&queue, StatsPeriod::AllTime, 1_750_000_000, UtcOffset::UTC);
        assert!(all.used_legacy_fallback);
        assert_eq!(all.total_plays, 7);
        assert_eq!(all.total_ms, 5 * 200_000 + 2 * 150_000);
        assert_eq!(all.top_tracks[0].track.id, "101");
        assert_eq!(all.top_tracks[0].plays, 5);
        assert_eq!(all.timed_plays, 0);

        // Filtered periods only include timestamped plays.
        let d7 = compute_at(&queue, StatsPeriod::Days7, 1_750_000_000, UtcOffset::UTC);
        assert_eq!(d7.total_plays, 0);

        // Now log one new timestamped play of track 101: total must become 8 (not 9!).
        queue.start(song("101", "Old Fav", "Legacy Band", "Archive", 200_000));
        queue.log_playback_at(1_750_000_000);

        let merged = compute_at(&queue, StatsPeriod::AllTime, 1_750_000_000, UtcOffset::UTC);
        assert!(merged.used_legacy_fallback);
        assert_eq!(merged.total_plays, 8);
        assert_eq!(merged.timed_plays, 1);
        assert_eq!(merged.top_tracks[0].plays, 6);

        let d7_after = compute_at(&queue, StatsPeriod::Days7, 1_750_000_000, UtcOffset::UTC);
        assert_eq!(d7_after.total_plays, 1);
    }

    #[test]
    fn format_listening_time_formats_seconds_minutes_and_hours() {
        assert_eq!(format_listening_time(0), "0 мин");
        assert_eq!(format_listening_time(45_000), "45 с");
        assert_eq!(format_listening_time(12 * 60_000), "12 мин");
        assert_eq!(format_listening_time(2 * 3_600_000), "2 ч");
        assert_eq!(format_listening_time(2 * 3_600_000 + 15 * 60_000), "2 ч 15 мин");
    }
}
