//! Apple Music playback activity reporting for Replay, Recently Played and recommendations.

use super::*;
use crate::model::{Repeat, Track};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};

const PLAY_ACTIVITY_URL: &str = "https://universal-activity-service.itunes.apple.com/play";
const PLAY_ACTIVITY_USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/134.0.0.0 Safari/537.36";
const PLAY_ACTIVITY_BUILD: &str =
    "AppleMusic/1.0 Windows/10.0 model/Win64 build/2646.4.0-external";

/// Minimum audible time in a segment before a skip/pause/seek is reported, so instant skips
/// do not pollute Recently Played or recommendations.
pub const MIN_REPORT_MS: u64 = 3_000;
/// Maximum number of queued play-activity records kept during offline periods.
pub const MAX_QUEUED_EVENTS: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum PlayEndReason {
    TrackSkipped = 2,
    Paused = 3,
    Stopped = 4,
    ManuallySelectedDifferentItem = 5,
    NaturalEndOfTrack = 7,
    ScrubBegin = 12,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PlayModeSnapshot {
    pub repeat: Repeat,
    pub shuffle: bool,
    pub autoplay: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlayActivityContext {
    pub storefront: String,
    pub mode: PlayModeSnapshot,
    pub container_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlayActivityRecord {
    pub track_id: String,
    pub library_id: Option<String>,
    pub storefront: String,
    pub is_start: bool,
    pub end_reason: Option<PlayEndReason>,
    pub start_position_ms: u64,
    pub end_position_ms: Option<u64>,
    pub duration_ms: u64,
    pub timestamp_ms: i64,
    pub utc_offset_secs: i32,
    pub persistent_id: String,
    pub mode: PlayModeSnapshot,
    pub container_id: Option<String>,
}

impl PlayActivityRecord {
    pub fn to_json(&self, developer_token: &str, user_token: &str, now_ms: i64) -> Value {
        let elapsed_since_play = (now_ms - self.timestamp_ms).max(0);
        let repeat_mode = match self.mode.repeat {
            Repeat::Off => 1,
            Repeat::One => 2,
            Repeat::All => 3,
        };
        let mut ids = serde_json::Map::new();
        if let Some(lib_id) = &self.library_id {
            ids.insert("cloud-id".into(), json!(lib_id));
            if self.track_id.bytes().all(|b| b.is_ascii_digit()) && !self.track_id.is_empty() {
                ids.insert("subscription-adam-id".into(), json!(self.track_id));
            }
        } else if self.track_id.starts_with("i.") {
            ids.insert("cloud-id".into(), json!(self.track_id));
        } else {
            ids.insert("subscription-adam-id".into(), json!(self.track_id));
        }

        let mut record = serde_json::Map::new();
        record.insert("build-version".into(), json!(PLAY_ACTIVITY_BUILD));
        record.insert("user-agent".into(), json!(PLAY_ACTIVITY_USER_AGENT));
        record.insert("developer-token".into(), json!(developer_token));
        record.insert("user-token".into(), json!(user_token));
        record.insert("store-front".into(), json!(self.storefront.to_ascii_lowercase()));
        record.insert("event-type".into(), json!(if self.is_start { 1 } else { 0 }));
        if self.is_start {
            record.insert("event-reason-hint-type".into(), json!(1));
        } else if let Some(reason) = self.end_reason {
            record.insert("end-reason-type".into(), json!(reason as u8));
        }
        record.insert("start-position-in-milliseconds".into(), json!(self.start_position_ms));
        if let Some(end_pos) = self.end_position_ms {
            record.insert("end-position-in-milliseconds".into(), json!(end_pos));
        }
        record.insert("media-duration-in-milliseconds".into(), json!(self.duration_ms));
        record.insert("milliseconds-since-play".into(), json!(elapsed_since_play));
        record.insert("utc-offset-in-seconds".into(), json!(self.utc_offset_secs));
        record.insert("media-type".into(), json!(0));
        record.insert("type".into(), json!(1));
        record.insert("source-type".into(), json!(16));
        record.insert("feature-name".into(), json!("now_playing"));
        record.insert("persistent-id".into(), json!(self.persistent_id));
        record.insert("internal-build".into(), json!(false));
        record.insert("offline".into(), json!(false));
        record.insert("private-enabled".into(), json!(false));
        record.insert("sb-enabled".into(), json!(true));
        record.insert("siri-initiated".into(), json!(false));
        record.insert(
            "play-mode".into(),
            json!({
                "auto-play-mode": if self.mode.autoplay { 2 } else { 1 },
                "repeat-play-mode": repeat_mode,
                "shuffle-play-mode": if self.mode.shuffle { 2 } else { 1 },
            }),
        );
        record.insert("ids".into(), Value::Object(ids));
        if let Some((ctype, cids)) = container_fields(self.container_id.as_deref()) {
            record.insert("container-type".into(), json!(ctype));
            record.insert("container-ids".into(), cids);
        }
        Value::Object(record)
    }
}

fn container_fields(container_id: Option<&str>) -> Option<(u8, Value)> {
    let cid = container_id?.trim();
    if cid.is_empty() {
        return None;
    }
    if cid.starts_with("pl.") {
        Some((2, json!({ "global-playlist-id": cid })))
    } else if cid.starts_with("p.") {
        Some((2, json!({ "universal-library-id": cid })))
    } else if cid.starts_with("l.") {
        Some((3, json!({ "cloud-album-id": cid })))
    } else if cid.bytes().all(|b| b.is_ascii_digit()) {
        Some((3, json!({ "album-adam-id": cid })))
    } else {
        None
    }
}

fn next_persistent_id(now_ms: i64) -> String {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let mixed = (now_ms as u64).wrapping_mul(0x517cc1b727220a95)
        ^ seq.wrapping_mul(0x9e3779b97f4a7c15);
    format!("{mixed:016x}")
}

fn current_utc_offset_secs() -> i32 {
    crate::stats::local_utc_offset().whole_seconds()
}

#[derive(Clone, Debug)]
struct ActiveSegment {
    track_id: String,
    storefront: String,
    duration_ms: u64,
    start_position_ms: u64,
    last_position_ms: u64,
    started_at_ms: i64,
    accumulated_ms: u64,
    playing_since_ms: Option<i64>,
    start_emitted: bool,
    persistent_id: String,
    mode: PlayModeSnapshot,
    container_id: Option<String>,
}

impl ActiveSegment {
    fn played_ms(&self, now_ms: i64) -> u64 {
        let live = self
            .playing_since_ms
            .map_or(0, |since| (now_ms - since).max(0) as u64);
        self.accumulated_ms.saturating_add(live)
    }

    fn effective_end_position(&self, now_ms: i64) -> u64 {
        let live = self
            .playing_since_ms
            .map_or(0, |since| (now_ms - since).max(0) as u64);
        let estimated = self.last_position_ms.saturating_add(live);
        if self.duration_ms > 0 {
            estimated.min(self.duration_ms)
        } else {
            estimated
        }
    }
}

/// Tracks playback segments and produces Apple Music Play-Activity records while filtering
/// instant skips and handling pause/resume/seek transitions accurately.
#[derive(Default)]
pub struct PlayActivityTracker {
    active: Option<ActiveSegment>,
}

impl PlayActivityTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Updates the tracker when playback becomes active for `track` at `position_ms`.
    pub fn on_playing(
        &mut self,
        track: &Track,
        position_ms: u64,
        duration_ms: u64,
        context: &PlayActivityContext,
        now_ms: i64,
    ) -> Vec<PlayActivityRecord> {
        let mut out = Vec::new();
        if !track.playable() || track.id.is_empty() {
            return out;
        }
        let store = if track.store.is_empty() {
            context.storefront.as_str()
        } else {
            track.store.as_str()
        };
        let duration = if duration_ms > 0 { duration_ms } else { track.duration };

        let same_track = self
            .active
            .as_ref()
            .is_some_and(|seg| seg.track_id == track.id);

        if !same_track {
            out.extend(self.finish_active(
                PlayEndReason::ManuallySelectedDifferentItem,
                None,
                now_ms,
            ));
            self.active = Some(ActiveSegment {
                track_id: track.id.clone(),
                storefront: store.to_owned(),
                duration_ms: duration,
                start_position_ms: position_ms,
                last_position_ms: position_ms,
                started_at_ms: now_ms,
                accumulated_ms: 0,
                playing_since_ms: Some(now_ms),
                start_emitted: false,
                persistent_id: next_persistent_id(now_ms),
                mode: context.mode,
                container_id: context.container_id.clone(),
            });
        } else if let Some(seg) = self.active.as_mut() {
            if duration > 0 {
                seg.duration_ms = duration;
            }
            seg.mode = context.mode;
            if seg.playing_since_ms.is_none() {
                // Resuming after pause: begin a fresh reporting segment at current position.
                seg.start_position_ms = position_ms;
                seg.last_position_ms = position_ms;
                seg.started_at_ms = now_ms;
                seg.accumulated_ms = 0;
                seg.playing_since_ms = Some(now_ms);
                seg.start_emitted = false;
                seg.persistent_id = next_persistent_id(now_ms);
            } else {
                seg.last_position_ms = position_ms;
            }
        }

        // Emit PlayStart only once the track has played past the instant-skip threshold,
        // so rapid clicking through tracks sends zero junk requests.
        if let Some(seg) = self.active.as_mut()
            && !seg.start_emitted
            && seg.played_ms(now_ms) >= MIN_REPORT_MS
        {
            seg.start_emitted = true;
            out.push(PlayActivityRecord {
                track_id: seg.track_id.clone(),
                library_id: seg.track_id.starts_with("i.").then(|| seg.track_id.clone()),
                storefront: seg.storefront.clone(),
                is_start: true,
                end_reason: None,
                start_position_ms: seg.start_position_ms,
                end_position_ms: None,
                duration_ms: seg.duration_ms,
                timestamp_ms: seg.started_at_ms,
                utc_offset_secs: current_utc_offset_secs(),
                persistent_id: seg.persistent_id.clone(),
                mode: seg.mode,
                container_id: seg.container_id.clone(),
            });
        }

        out
    }

    pub fn on_paused(&mut self, position_ms: u64, now_ms: i64) -> Vec<PlayActivityRecord> {
        let mut out = Vec::new();
        let Some(seg) = self.active.as_mut() else {
            return out;
        };
        if seg.playing_since_ms.is_none() {
            return out;
        }
        let played = seg.played_ms(now_ms);
        let end_pos = if position_ms > 0 {
            position_ms.min(seg.duration_ms.max(position_ms))
        } else {
            seg.effective_end_position(now_ms)
        };
        seg.accumulated_ms = played;
        seg.playing_since_ms = None;
        seg.last_position_ms = end_pos;

        if played >= MIN_REPORT_MS {
            if !seg.start_emitted {
                seg.start_emitted = true;
                out.push(make_start_record(seg));
            }
            out.push(make_end_record(seg, PlayEndReason::Paused, end_pos, now_ms));
            seg.accumulated_ms = 0;
            seg.start_emitted = false;
        }
        out
    }

    pub fn on_seek(&mut self, from_ms: u64, to_ms: u64, now_ms: i64) -> Vec<PlayActivityRecord> {
        let mut out = Vec::new();
        let Some(seg) = self.active.as_mut() else {
            return out;
        };
        let was_playing = seg.playing_since_ms.is_some();
        let played = seg.played_ms(now_ms);
        if was_playing && played >= MIN_REPORT_MS {
            if !seg.start_emitted {
                seg.start_emitted = true;
                out.push(make_start_record(seg));
            }
            out.push(make_end_record(seg, PlayEndReason::ScrubBegin, from_ms, now_ms));
        }
        seg.start_position_ms = to_ms;
        seg.last_position_ms = to_ms;
        seg.started_at_ms = now_ms;
        seg.accumulated_ms = 0;
        seg.start_emitted = false;
        seg.persistent_id = next_persistent_id(now_ms);
        if was_playing {
            seg.playing_since_ms = Some(now_ms);
        }
        out
    }

    pub fn on_ended(&mut self, now_ms: i64) -> Vec<PlayActivityRecord> {
        let end_pos = self.active.as_ref().map(|seg| seg.duration_ms);
        self.finish_active(PlayEndReason::NaturalEndOfTrack, end_pos, now_ms)
    }

    pub fn on_skipped(
        &mut self,
        reason: PlayEndReason,
        position_ms: u64,
        now_ms: i64,
    ) -> Vec<PlayActivityRecord> {
        self.finish_active(reason, Some(position_ms), now_ms)
    }

    pub fn on_stopped(&mut self, position_ms: u64, now_ms: i64) -> Vec<PlayActivityRecord> {
        self.finish_active(PlayEndReason::Stopped, Some(position_ms), now_ms)
    }

    pub fn clear(&mut self) {
        self.active = None;
    }

    fn finish_active(
        &mut self,
        reason: PlayEndReason,
        explicit_end_ms: Option<u64>,
        now_ms: i64,
    ) -> Vec<PlayActivityRecord> {
        let Some(mut seg) = self.active.take() else {
            return Vec::new();
        };
        let played = seg.played_ms(now_ms);
        let natural_short = reason == PlayEndReason::NaturalEndOfTrack
            && seg.duration_ms > 0
            && seg.duration_ms < MIN_REPORT_MS
            && played >= seg.duration_ms / 2;
        if played < MIN_REPORT_MS && !natural_short {
            return Vec::new();
        }
        let end_pos = explicit_end_ms.unwrap_or_else(|| seg.effective_end_position(now_ms));
        let mut out = Vec::new();
        if !seg.start_emitted {
            seg.start_emitted = true;
            out.push(make_start_record(&seg));
        }
        out.push(make_end_record(&seg, reason, end_pos, now_ms));
        out
    }
}

fn make_start_record(seg: &ActiveSegment) -> PlayActivityRecord {
    PlayActivityRecord {
        track_id: seg.track_id.clone(),
        library_id: seg.track_id.starts_with("i.").then(|| seg.track_id.clone()),
        storefront: seg.storefront.clone(),
        is_start: true,
        end_reason: None,
        start_position_ms: seg.start_position_ms,
        end_position_ms: None,
        duration_ms: seg.duration_ms,
        timestamp_ms: seg.started_at_ms,
        utc_offset_secs: current_utc_offset_secs(),
        persistent_id: seg.persistent_id.clone(),
        mode: seg.mode,
        container_id: seg.container_id.clone(),
    }
}

fn make_end_record(
    seg: &ActiveSegment,
    reason: PlayEndReason,
    end_pos: u64,
    now_ms: i64,
) -> PlayActivityRecord {
    PlayActivityRecord {
        track_id: seg.track_id.clone(),
        library_id: seg.track_id.starts_with("i.").then(|| seg.track_id.clone()),
        storefront: seg.storefront.clone(),
        is_start: false,
        end_reason: Some(reason),
        start_position_ms: seg.start_position_ms,
        end_position_ms: Some(end_pos),
        duration_ms: seg.duration_ms,
        timestamp_ms: now_ms,
        utc_offset_secs: current_utc_offset_secs(),
        persistent_id: seg.persistent_id.clone(),
        mode: seg.mode,
        container_id: seg.container_id.clone(),
    }
}

/// Bounded offline retry buffer for play-activity records.
#[derive(Default)]
pub struct PlayActivityQueue {
    items: VecDeque<PlayActivityRecord>,
}

impl PlayActivityQueue {
    pub fn push(&mut self, records: Vec<PlayActivityRecord>) {
        for record in records {
            if self.items.len() >= MAX_QUEUED_EVENTS {
                self.items.pop_front();
            }
            self.items.push_back(record);
        }
    }

    pub fn take_batch(&mut self, max: usize) -> Vec<PlayActivityRecord> {
        let n = self.items.len().min(max);
        self.items.drain(..n).collect()
    }

    pub fn requeue_front(&mut self, records: Vec<PlayActivityRecord>) {
        for record in records.into_iter().rev() {
            if self.items.len() >= MAX_QUEUED_EVENTS {
                self.items.pop_back();
            }
            self.items.push_front(record);
        }
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.items.len()
    }
}

pub(crate) fn build_envelope(
    records: &[PlayActivityRecord],
    developer_token: &str,
    user_token: &str,
    now_ms: i64,
) -> Value {
    let data: Vec<Value> = records
        .iter()
        .map(|record| record.to_json(developer_token, user_token, now_ms))
        .collect();
    json!({
        "client_id": "JSCLIENT",
        "event_type": "JSPLAY",
        "data": data,
    })
}

impl Catalog {
    /// Submits one or more playback activity events to Apple Music so plays sync to Replay,
    /// Recently Played and recommendations across devices.
    pub async fn submit_play_activity(
        &self,
        records: &[PlayActivityRecord],
    ) -> Result<(), ApiError> {
        if records.is_empty() {
            return Ok(());
        }
        let auth = self.auth_headers();
        let raw_dev = auth
            .developer
            .to_str()
            .map_err(|_| ApiError::Authorization)?;
        let dev_token = raw_dev.strip_prefix("Bearer ").unwrap_or(raw_dev);
        let user_token = auth.user.to_str().map_err(|_| ApiError::Authorization)?;
        let now_ms = time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000;
        let payload = build_envelope(records, dev_token, user_token, now_ms as i64);

        self.check_rate_limit().await?;
        let url = Url::parse(PLAY_ACTIVITY_URL).map_err(|_| ApiError::Invalid)?;
        let response = self
            .client
            .post(url)
            .header("Authorization", auth.developer)
            .header("media-user-token", auth.user)
            .header("Origin", "https://music.apple.com")
            .header("Referer", "https://music.apple.com/")
            .header("User-Agent", PLAY_ACTIVITY_USER_AGENT)
            .json(&payload)
            .send()
            .await
            .map_err(network_error)?;

        let status = response.status();
        if status.is_success() {
            self.invalidate_activity_cache();
            return Ok(());
        }
        let body: String = response
            .text()
            .await
            .unwrap_or_default()
            .chars()
            .take(200)
            .collect();
        crate::journal::warn(
            "activity",
            format!("play-activity POST returned {status}: {body}"),
        );
        match status {
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(ApiError::Authorization),
            StatusCode::TOO_MANY_REQUESTS => Err(ApiError::RateLimited),
            s if s.is_server_error() => Err(ApiError::Unavailable),
            _ => Err(ApiError::Invalid),
        }
    }

    pub(crate) fn invalidate_activity_cache(&self) {
        self.invalidate_get_cache_containing("/v1/me/recent/played");
        self.invalidate_get_cache_containing("/v1/me/recommendations");
        self.pages
            .lock()
            .unwrap()
            .retain(|query, _| !matches!(query, ViewQuery::Recent | ViewQuery::ForYou));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(id: &str, duration: u64) -> Track {
        Track {
            id: id.into(),
            store: "us".into(),
            title: format!("Track {id}"),
            artist: "Artist".into(),
            album: "Album".into(),
            duration,
            ..Track::default()
        }
    }

    #[test]
    fn instant_skips_do_not_emit_play_activity() {
        let mut tracker = PlayActivityTracker::new();
        let ctx = PlayActivityContext { storefront: "us".into(), ..Default::default() };
        let first = song("100", 200_000);
        let second = song("200", 180_000);

        // Start playing at t=0, skip after only 1.5s.
        assert!(tracker.on_playing(&first, 0, 200_000, &ctx, 10_000).is_empty());
        assert!(tracker.on_playing(&first, 1_500, 200_000, &ctx, 11_500).is_empty());
        let skipped = tracker.on_skipped(PlayEndReason::TrackSkipped, 1_500, 11_500);
        assert!(skipped.is_empty(), "instant skip under threshold must not emit");

        // Rapidly switch to second track and stop after 2s.
        assert!(tracker.on_playing(&second, 0, 180_000, &ctx, 12_000).is_empty());
        assert!(tracker.on_stopped(2_000, 14_000).is_empty());
    }

    #[test]
    fn full_play_pause_resume_and_seek_emit_accurate_segments() {
        let mut tracker = PlayActivityTracker::new();
        let ctx = PlayActivityContext {
            storefront: "us".into(),
            mode: PlayModeSnapshot {
                repeat: Repeat::All,
                shuffle: true,
                autoplay: false,
            },
            container_id: Some("pl.123".into()),
        };
        let track = song("42", 180_000);

        // Playing for 4 seconds crosses threshold -> PlayStart emitted once.
        assert!(tracker.on_playing(&track, 0, 180_000, &ctx, 1_000).is_empty());
        let started = tracker.on_playing(&track, 4_000, 180_000, &ctx, 5_000);
        assert_eq!(started.len(), 1);
        assert!(started[0].is_start);
        assert_eq!(started[0].start_position_ms, 0);

        // Pause at 10s -> PlayEnd(Paused).
        let paused = tracker.on_paused(10_000, 11_000);
        assert_eq!(paused.len(), 1);
        assert!(!paused[0].is_start);
        assert_eq!(paused[0].end_reason, Some(PlayEndReason::Paused));
        assert_eq!(paused[0].end_position_ms, Some(10_000));

        // Resume at 10s, play 5s, seek from 15s to 60s -> PlayStart + PlayEnd(ScrubBegin).
        assert!(tracker.on_playing(&track, 10_000, 180_000, &ctx, 20_000).is_empty());
        let seek_events = tracker.on_seek(15_000, 60_000, 25_000);
        assert_eq!(seek_events.len(), 2);
        assert!(seek_events[0].is_start);
        assert_eq!(seek_events[0].start_position_ms, 10_000);
        assert_eq!(seek_events[1].end_reason, Some(PlayEndReason::ScrubBegin));
        assert_eq!(seek_events[1].end_position_ms, Some(15_000));

        // Play another 120s and finish naturally -> PlayStart + PlayEnd(NaturalEndOfTrack).
        let end_events = tracker.on_ended(145_000);
        assert_eq!(end_events.len(), 2);
        assert!(end_events[0].is_start);
        assert_eq!(end_events[0].start_position_ms, 60_000);
        assert_eq!(end_events[1].end_reason, Some(PlayEndReason::NaturalEndOfTrack));
        assert_eq!(end_events[1].end_position_ms, Some(180_000));
    }

    #[test]
    fn envelope_formats_catalog_and_uploaded_tracks_correctly() {
        let record = PlayActivityRecord {
            track_id: "1440833060".into(),
            library_id: None,
            storefront: "US".into(),
            is_start: false,
            end_reason: Some(PlayEndReason::NaturalEndOfTrack),
            start_position_ms: 0,
            end_position_ms: Some(215_000),
            duration_ms: 215_000,
            timestamp_ms: 1_700_000_000_000,
            utc_offset_secs: 10_800,
            persistent_id: "0123456789abcdef".into(),
            mode: PlayModeSnapshot {
                repeat: Repeat::One,
                shuffle: false,
                autoplay: true,
            },
            container_id: Some("p.myplaylist".into()),
        };
        let env = build_envelope(&[record], "DEV", "USER", 1_700_000_005_000);
        assert_eq!(env["client_id"], "JSCLIENT");
        assert_eq!(env["event_type"], "JSPLAY");
        let item = &env["data"][0];
        assert_eq!(item["event-type"], 0);
        assert_eq!(item["end-reason-type"], 7);
        assert_eq!(item["store-front"], "us");
        assert_eq!(item["ids"]["subscription-adam-id"], "1440833060");
        assert_eq!(item["container-type"], 2);
        assert_eq!(item["container-ids"]["universal-library-id"], "p.myplaylist");
        assert_eq!(item["play-mode"]["repeat-play-mode"], 2);
        assert_eq!(item["play-mode"]["auto-play-mode"], 2);
        assert_eq!(item["milliseconds-since-play"], 5_000);

        let uploaded = PlayActivityRecord {
            track_id: "i.abc123".into(),
            library_id: Some("i.abc123".into()),
            storefront: "ru".into(),
            is_start: true,
            end_reason: None,
            start_position_ms: 0,
            end_position_ms: None,
            duration_ms: 120_000,
            timestamp_ms: 1_700_000_000_000,
            utc_offset_secs: 0,
            persistent_id: "fedcba9876543210".into(),
            mode: PlayModeSnapshot::default(),
            container_id: None,
        };
        let up_json = uploaded.to_json("DEV", "USER", 1_700_000_001_000);
        assert_eq!(up_json["event-type"], 1);
        assert_eq!(up_json["event-reason-hint-type"], 1);
        assert_eq!(up_json["ids"]["cloud-id"], "i.abc123");
        assert!(up_json["ids"].get("subscription-adam-id").is_none());
    }

    #[test]
    fn offline_queue_bounds_size_and_preserves_order_on_requeue() {
        let mut queue = PlayActivityQueue::default();
        let make = |id: usize| PlayActivityRecord {
            track_id: id.to_string(),
            library_id: None,
            storefront: "us".into(),
            is_start: false,
            end_reason: Some(PlayEndReason::NaturalEndOfTrack),
            start_position_ms: 0,
            end_position_ms: Some(10_000),
            duration_ms: 10_000,
            timestamp_ms: id as i64,
            utc_offset_secs: 0,
            persistent_id: format!("{id:016x}"),
            mode: PlayModeSnapshot::default(),
            container_id: None,
        };
        queue.push((0..70).map(make).collect());
        assert_eq!(queue.len(), MAX_QUEUED_EVENTS);
        let batch = queue.take_batch(3);
        assert_eq!(
            batch.iter().map(|r| r.track_id.as_str()).collect::<Vec<_>>(),
            ["6", "7", "8"]
        );
        queue.requeue_front(batch);
        let again = queue.take_batch(3);
        assert_eq!(
            again.iter().map(|r| r.track_id.as_str()).collect::<Vec<_>>(),
            ["6", "7", "8"]
        );
    }
}
