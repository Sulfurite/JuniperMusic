use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

pub mod queue_edits;
pub mod smart;

pub const APP_NAME: &str = "Juniper Music";

#[derive(Clone, Debug, Default, Eq, Serialize, Deserialize)]
pub struct Track {
    /// Local queue identity, never sent to library services or saved in exports.
    #[serde(skip)]
    pub entry: u64,
    #[serde(skip)]
    pub source_row: Option<usize>,
    /// Retired catalog identifier. Local playback may use an available reissue.
    #[serde(default,skip_serializing_if="String::is_empty")]
    pub original_id: String,
    pub id: String,
    pub store: String,
    pub title: String,
    pub artist: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub artist_ids: Vec<String>,
    pub album: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub release_id: String,
    #[serde(default)]
    pub disc_number: u32,
    #[serde(default)]
    pub track_number: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub isrc: String,
    pub duration: u64,
    #[serde(default)]
    pub year: String,
    #[serde(default)]
    pub release_date: String,
    #[serde(default)]
    pub genre: String,
    #[serde(default)]
    pub explicit: bool,
    pub art: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub date_added: Option<i64>,
    #[serde(default)]
    pub in_favorites: Option<bool>,
    #[serde(default)]
    pub play_count: Option<u32>,
    /// A Listen Together suggestion, not a user-queued copy of the same song.
    #[serde(skip)]
    pub room_hint: bool,
    /// Belongs to this queued copy, even when the same song also occurs in an album.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub queued_by_user: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockedArtist {
    pub id: String,
    pub name: String,
}

impl BlockedArtist {
    pub fn matches(&self, id: &str, name: &str) -> bool {
        if !self.id.is_empty() && !id.is_empty() {
            return self.id == id;
        }
        !self.name.trim().is_empty() && self.name.trim().to_lowercase() == name.trim().to_lowercase()
    }
}

// Occurrence is a queue cursor. A song's metadata still compares equal
// across a settings round trip, before or after entering the queue.
impl PartialEq for Track {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && self.original_id == other.original_id
            && self.store == other.store
            && self.title == other.title
            && self.artist == other.artist
            && self.artist_ids == other.artist_ids
            && self.album == other.album
            && self.release_id == other.release_id
            && self.disc_number == other.disc_number
            && self.track_number == other.track_number
            && self.isrc == other.isrc
            && self.duration == other.duration
            && self.year == other.year
            && self.release_date == other.release_date
            && self.genre == other.genre
            && self.explicit == other.explicit
            && self.art == other.art
            && self.url == other.url
            && self.date_added == other.date_added
            && self.in_favorites == other.in_favorites
            && self.play_count == other.play_count
            && self.room_hint == other.room_hint
            && self.queued_by_user == other.queued_by_user
    }
}

impl Track {
    pub fn library_id(&self) -> &str {
        if valid_song_id(&self.original_id) { &self.original_id } else { &self.id }
    }

    pub fn set_media(&mut self, id: &str) {
        if self.id != id {
            if self.original_id.is_empty() { self.original_id=self.id.clone(); }
            id.clone_into(&mut self.id);
            self.url=None;
            if id==self.original_id { self.original_id.clear(); }
        }
    }

    pub fn fresh_entry(&mut self) {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        self.entry = NEXT.fetch_add(1, Ordering::Relaxed);
    }
    pub fn blocked(&self, artists: &[BlockedArtist]) -> bool {
        if artists.is_empty() { return false; }
        let mut credits = None;
        artists.iter().any(|a| {
            if !self.artist_ids.is_empty() && !a.id.is_empty() {
                return self.artist_ids.contains(&a.id);
            }
            let name = a.name.trim().to_lowercase();
            if name.is_empty() { return false; }
            let credit = credits.get_or_insert_with(|| self.artist.trim().to_lowercase());
            if *credit == name { return true; }
            let separators = [" feat. ", " ft. ", " featuring ", " & ", ", ", " x "];
            credit.match_indices(&name).any(|(pos, _)| {
                let (before, tail) = credit.split_at(pos);
                let after = &tail[name.len()..];
                (before.is_empty() || separators.iter().any(|s| before.ends_with(s)))
                    && (after.is_empty() || separators.iter().any(|s| after.starts_with(s)))
            })
        })
    }

    pub fn playable(&self) -> bool {
        self.in_catalog() || self.uploaded()
    }

    /// A song of the Apple Music catalog.
    pub fn in_catalog(&self) -> bool {
        !self.id.is_empty() && self.id.bytes().all(|byte| byte.is_ascii_digit())
    }

    /// The user's own file in their cloud library, which the catalog does not know.
    pub fn uploaded(&self) -> bool {
        self.id
            .strip_prefix("i.")
            .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|byte| byte.is_ascii_alphanumeric()))
    }

    pub fn same_song(&self, other: &Self) -> bool {
        (self.id == other.id || self.library_id()==other.library_id()) && self.store == other.store
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Normalization {
    #[default]
    Off,
    Quiet,
    Normal,
    Loud,
}

impl Normalization {
    pub const ALL: [Self; 4] = [Self::Off, Self::Quiet, Self::Normal, Self::Loud];

    pub fn wire(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Quiet => "quiet",
            Self::Normal => "normal",
            Self::Loud => "loud",
        }
    }

    pub fn label(self) -> &'static str {
        use crate::i18n::t;
        match self {
            Self::Off => t("Выключена"),
            Self::Quiet => t("Тихо · −19 LUFS"),
            Self::Normal => t("Обычно · −14 LUFS"),
            Self::Loud => t("Громко · −11 LUFS"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Quality {
    #[default]
    Lossless,
    HiRes,
    Aac,
}

impl Quality {
    pub const ALL: [Self; 3] = [Self::Lossless, Self::HiRes, Self::Aac];

    pub fn wire(self) -> &'static str {
        match self {
            Self::Lossless => "lossless",
            Self::HiRes => "hires",
            Self::Aac => "aac",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Lossless => "Lossless",
            Self::HiRes => "Hi-Res Lossless",
            Self::Aac => "AAC",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Repeat {
    #[default]
    Off,
    All,
    One,
}

impl Repeat {
    pub fn toggle(self) -> Self {
        match self {
            Self::Off => Self::All,
            Self::All => Self::One,
            Self::One => Self::Off,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlayEvent {
    pub track: Track,
    pub played_at: i64,
    pub duration_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub heard_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcome: Option<PlayOutcome>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlayOutcome { Finished, Skipped, Stopped }

// Only the portion before the cursor. The suffix lives in upcoming, including
// edits made while playing. Previous is bounded independently of list length.
#[derive(Clone, Default, Serialize, Deserialize)]
struct ListCursor {
    prefix: Vec<Track>,
    member: bool,
    previous_members: Vec<bool>,
}

fn valid_song_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 24 && id.bytes().all(|b| b.is_ascii_digit())
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Queue {
    #[serde(skip_serializing_if = "Option::is_none")]
    list: Option<ListCursor>,
    #[serde(skip)]
    manual_current: bool,
    pub current: Option<Track>,
    pub upcoming: Vec<Track>,
    history: Vec<Track>,
    played: Vec<Track>,
    play_counts: Option<HashMap<String, HashMap<String, u32>>>,
    // Storefront -> retired catalog ID -> current ID. Library objects, personal
    // uploads and historical play events retain their original identities.
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    catalog_replacements: HashMap<String, HashMap<String, String>>,
    #[serde(default)]
    play_events: Vec<PlayEvent>,
}

impl Queue {
    pub fn preserve_join(&self, next: &Track, shuffle: bool) -> &'static str {
        let Some(current) = &self.current else { return "" };
        if !shuffle && !self.manual_current && !next.queued_by_user && !next.room_hint
            && !current.release_id.is_empty() && current.release_id == next.release_id
            && current.store == next.store && current.disc_number == next.disc_number
            && current.track_number != 0 && current.track_number.checked_add(1) == Some(next.track_number)
        {
            return "album";
        }
        for t in [current, next] {
            let category = t.genre.to_lowercase();
            if ["spoken", "speech", "classical", "классич", "аудиокниг", "разговор", "concert"]
                .iter().any(|term| category.contains(term))
                || t.title.to_lowercase().contains("(live") || t.album.to_lowercase().contains(" live")
            { return "natural"; }
        }
        ""
    }

    pub fn playback_id<'a>(&'a self, track: &'a Track) -> &'a str {
        if track.in_catalog()
            && let Some(id) = self.catalog_replacements.get(&track.store).and_then(|ids| ids.get(&track.id))
            && valid_song_id(id)
        {
            return id;
        }
        &track.id
    }

    pub fn relink(&mut self, store: &str, old: &str, new: &str) -> bool {
        if old == new || !valid_song_id(old) || !valid_song_id(new)
            || store.len() != 2 || !store.bytes().all(|b| b.is_ascii_lowercase())
        {
            return false;
        }
        let replacements = self.catalog_replacements.entry(store.to_owned()).or_default();
        if replacements.contains_key(new) {
            return false;
        }
        for previous in replacements.values_mut().filter(|v| *v == old) {
            new.clone_into(previous);
        }
        if replacements.len() >= 512 && let Some(first) = replacements.keys().min().cloned() {
            replacements.remove(&first);
        }
        replacements.insert(old.to_owned(), new.to_owned());
        for track in self.current.iter_mut().chain(&mut self.upcoming).chain(&mut self.history)
            .chain(self.list.iter_mut().flat_map(|list| &mut list.prefix))
        {
            if track.store == store && track.id == old {
                track.set_media(new);
            }
        }
        true
    }

    pub fn set_reissue(&mut self, old:&Track, next:Option<&Track>)->bool {
        let store=old.store.clone();
        let id=old.library_id();
        if let Some(new)=next {
            if new.store!=store || !valid_song_id(&new.id) || new.id==id {return false;}
            let map=self.catalog_replacements.entry(store.clone()).or_default();
            if map.contains_key(id) || map.contains_key(&new.id) || map.len()>=512 {return false;}
            map.insert(id.to_owned(),new.id.clone());
        } else if self.catalog_replacements.get_mut(&store).and_then(|m|m.remove(id)).is_none() {
            return false;
        }
        // Never change a sounding deck. Its next launch will use the new mapping.
        for item in self.list_songs_mut().filter(|t|t.store==store && t.library_id()==id) {
            let from=next.unwrap_or(old);
            item.set_media(&from.id);
            item.album.clone_from(&from.album);
            item.art.clone_from(&from.art);
            item.release_id.clone_from(&from.release_id);
            item.track_number=from.track_number;
            item.disc_number=from.disc_number;
        }
        true
    }

    pub fn begin_list(&mut self, prefix: Vec<Track>, mut tracks: Vec<Track>, keep: bool) {
        for track in &mut tracks { track.fresh_entry(); }
        if keep && !tracks.is_empty() && self.has_manual_tracks() {
            let manual = self.upcoming.drain(..).filter(|t| t.queued_by_user);
            tracks.splice(1..1, manual);
        }
        self.list = Some(ListCursor { prefix, ..Default::default() });
        self.upcoming = tracks;
    }

    pub fn list_songs_mut(&mut self) -> impl Iterator<Item = &mut Track> {
        self.list.iter_mut().flat_map(|list| &mut list.prefix).chain(&mut self.upcoming)
    }

    pub fn end_list(&mut self) {
        self.list = None;
    }

    pub fn exclude_blocked(&mut self, blocked: &[BlockedArtist]) {
        self.upcoming.retain(|t| t.queued_by_user || t.room_hint || !t.blocked(blocked));
        if let Some(list) = &mut self.list {
            list.prefix.retain(|t| !t.blocked(blocked));
            if self.current.as_ref().is_some_and(|t| t.blocked(blocked)) {
                list.member = false;
            }
        }
    }

    /// UI additions belong ahead of album tracks. Keep the low-level enqueue
    /// operation available for queues with a prescribed absolute order.
    pub fn enqueue_own(&mut self, tracks: Vec<Track>, first: bool) {
        let count = tracks.len();
        let ahead = if first { 0 } else { self.upcoming.iter().take_while(|t| t.queued_by_user).count() };
        self.enqueue(tracks, true);
        self.upcoming[..ahead + count].rotate_left(count);
    }

    pub fn enqueue(&mut self, tracks: impl IntoIterator<Item = Track>, first: bool) {
        let index = if first { 0 } else { self.upcoming.len() };
        self.upcoming.splice(index..index, tracks.into_iter().map(|mut track| {
            track.fresh_entry();
            track.queued_by_user = true;
            track.room_hint = false;
            track
        }));
    }

    pub fn has_manual_tracks(&self) -> bool {
        self.upcoming.iter().any(|track| track.queued_by_user)
    }

    fn remember(&mut self, track: Track) {
        self.history.push(track);
        if self.history.len() > HISTORY_LIMIT {
            self.history.remove(0);
        }
    }

    pub fn start(&mut self, track: Track) -> Track {
        self.end_list();
        self.activate(track)
    }

    fn activate(&mut self, mut track: Track) -> Track {
        self.manual_current = track.queued_by_user || track.room_hint;
        track.room_hint = false;
        track.queued_by_user = false;
        if let Some(last) = self.current.replace(track.clone())
            && !last.same_song(&track)
        {
            self.remember(last);
        }
        track
    }

    #[cfg(test)]
    fn next(&mut self, ended: bool, repeat: Repeat, shuffle: bool) -> Option<Track> {
        self.next_allowed(ended, repeat, shuffle, &[])
    }

    pub fn next_allowed(&mut self, ended: bool, repeat: Repeat, shuffle: bool, blocked: &[BlockedArtist]) -> Option<Track> {
        if ended && repeat == Repeat::One && !self.current.as_ref().is_some_and(|t| t.blocked(blocked)) {
            return self.current.clone();
        }
        // Going back can put a blocked song in front again. A manual selection
        // may play once, but it should not be picked up on a natural transition.
        if ended && !blocked.is_empty() {
            let skip = self.upcoming.iter().take_while(|t| !t.queued_by_user && !t.room_hint && t.blocked(blocked)).count();
            self.upcoming.drain(..skip);
        }
        if self.upcoming.is_empty() && repeat == Repeat::All {
            if let Some(list) = &mut self.list {
                self.upcoming = std::mem::take(&mut list.prefix);
                if list.member {
                    self.upcoming.extend(self.current.clone());
                }
                list.member = false;
                list.previous_members.clear();
                if !blocked.is_empty() {
                    self.upcoming.retain(|t| !t.blocked(blocked));
                }
            } else if !blocked.is_empty() {
                // Keep Previous intact and repeat only the filtered cycle. A list
                // prevents each wrap from copying previous cycles into the next.
                self.upcoming = self.history.iter().chain(&self.current)
                    .filter(|t| !t.blocked(blocked)).cloned().collect();
                if !self.upcoming.is_empty() {
                    self.list = Some(ListCursor::default());
                }
            } else {
                self.upcoming = std::mem::take(&mut self.history);
                self.upcoming.extend(self.current.take());
            }
            if shuffle {
                self.shuffle();
            }
        }
        self.jump(0)
    }

    pub fn jump(&mut self, index: usize) -> Option<Track> {
        if index >= self.upcoming.len() {
            return None;
        }
        // A queue entry has its own place in Previous and Repeat All, even
        // when the user queued two consecutive copies of the same song.
        let track = self.upcoming.remove(index);
        if let Some(list) = &mut self.list {
            if let Some(last) = &self.current {
                if list.member { list.prefix.push(last.clone()); }
                list.previous_members.push(list.member);
                if list.previous_members.len() > HISTORY_LIMIT { list.previous_members.remove(0); }
            }
            list.member = !track.queued_by_user && !track.room_hint;
        }
        if let Some(last) = self.current.take() {
            self.remember(last);
        }
        Some(self.activate(track))
    }

    pub fn previous(&mut self, blocked: &[BlockedArtist]) -> Option<Track> {
        let Some(previous) = self.history.pop() else {
            return self.current.clone();
        };
        if let Some(mut current) = self.current.replace(previous.clone()) {
            if let Some(list) = &mut self.list {
                current.queued_by_user = !list.member;
                list.member = list.previous_members.pop().unwrap_or(false)
                    && list.prefix.last().is_some_and(|t| t.same_song(&previous));
                if list.member { list.prefix.pop(); }
            }
            // Going back is not a request to play a blocked song again. In
            // particular, exclude_blocked may already have cleared list.member.
            if !current.blocked(blocked) {
                self.upcoming.insert(0, current);
            }
        }
        Some(previous)
    }

    pub fn log_playback(&mut self) {
        let now = time::OffsetDateTime::now_utc().unix_timestamp();
        self.log_playback_at(now);
        if self.current.is_some() && let Some(event) = self.play_events.last_mut() {
            event.heard_ms = Some(0);
        }
    }

    pub fn log_playback_at(&mut self, played_at: i64) {
        self.restore_play_counts();
        if let Some(track) = &self.current {
            if track.playable() {
                let count = self
                    .play_counts
                    .get_or_insert_with(Default::default)
                    .entry(track.store.clone())
                    .or_default()
                    .entry(track.id.clone())
                    .or_default();
                *count = count.saturating_add(1);
            }
            self.played.push(track.clone());
            if self.played.len() > PLAYED_LIMIT {
                self.played.remove(0);
            }
            self.play_events.push(PlayEvent {
                duration_ms: track.duration,
                track: track.clone(),
                played_at,
                heard_ms: None,
                outcome: None,
            });
            let excess = self.play_events.len().saturating_sub(PLAY_EVENT_LIMIT);
            if excess > 0 {
                self.play_events.drain(..excess);
            }
        }
    }

    pub fn count_heard(&mut self, ms: u64, outcome: Option<PlayOutcome>) -> bool {
        let Some(event) = self.play_events.last_mut() else { return false };
        if event.outcome.is_some() { return false; }
        let Some(heard) = &mut event.heard_ms else { return false };
        let old = *heard;
        *heard = old.saturating_add(ms);
        event.outcome = outcome;
        outcome.is_some() || old / 15_000 != *heard / 15_000
    }

    pub fn play_events(&self) -> &[PlayEvent] {
        &self.play_events
    }

    pub fn played_history(&self) -> &[Track] {
        &self.played
    }

    pub fn history_tracks(&self) -> &[Track] {
        &self.history
    }

    pub fn play_counts_map(&self) -> Option<&HashMap<String, HashMap<String, u32>>> {
        self.play_counts.as_ref()
    }

    fn restore_play_counts(&mut self) {
        self.play_counts.get_or_insert_with(|| {
            let mut counts = HashMap::<String, HashMap<String, u32>>::new();
            for track in self.played.iter().filter(|track| track.playable()) {
                *counts
                    .entry(track.store.clone())
                    .or_default()
                    .entry(track.id.clone())
                    .or_default() += 1;
            }
            counts
        });
    }

    pub fn play_count(&self, track: &Track) -> Option<u32> {
        track.playable().then(|| {
            self.play_counts
                .as_ref()
                .and_then(|stores| stores.get(&track.store))
                .and_then(|tracks| tracks.get(&track.id))
                .copied()
                .unwrap_or(0)
        })
    }

    pub fn recent(&self) -> impl Iterator<Item = &Track> {
        self.played.iter().rev()
    }

    pub fn shuffle(&mut self) {
        let start = if self.has_manual_tracks() && (self.list.is_some() || self.upcoming.iter().any(|t| !t.queued_by_user)) {
            self.upcoming.sort_by_key(|t| !t.queued_by_user);
            self.upcoming.iter().take_while(|t| t.queued_by_user).count()
        } else { 0 };
        crate::queue_smart::smart_shuffle(
            &mut self.upcoming[start..],
            self.current.as_ref(),
            &self.played,
            &mut rand::rng(),
        );
    }
}

/// What an export file says it is, so another JSON file is not read as one.
pub const QUEUE_EXPORT_FORMAT: &str = "juniper-music-queue";
const QUEUE_EXPORT_VERSION: u32 = 1;
/// Largest export read back: far more than the lists below can hold.
pub const MAX_QUEUE_EXPORT: usize = 8 * 1024 * 1024;
const MAX_UPCOMING_IMPORT: usize = 5_000;
const HISTORY_LIMIT: usize = 512;
const PLAYED_LIMIT: usize = 128;
const PLAY_COUNT_LIMIT: usize = 50_000;
const PLAY_EVENT_LIMIT: usize = 20_000;

/// The queue and the listening history as an export file holds them: song details only, never
/// audio or anything of the account.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct QueueExport {
    pub format: String,
    pub version: u32,
    /// When it was written, in Unix seconds.
    pub exported_at: i64,
    pub current: Option<Track>,
    pub upcoming: Vec<Track>,
    /// Songs the queue moved past, oldest first.
    pub history: Vec<Track>,
    /// Songs that played, oldest first.
    pub played: Vec<Track>,
    /// How often each song played, by storefront and song id.
    pub play_counts: HashMap<String, HashMap<String, u32>>,
    /// Timestamped playback events, oldest first.
    #[serde(default)]
    pub play_events: Vec<PlayEvent>,
}

/// Why an export could not be read back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportError {
    TooLarge,
    NotJson,
    /// JSON, but not a Juniper Music export.
    NotAnExport,
    /// An export from a newer Juniper Music.
    Newer,
}

impl ImportError {
    pub fn message(self) -> &'static str {
        match self {
            Self::TooLarge => crate::i18n::t("Файл слишком большой для экспорта очереди."),
            Self::NotJson | Self::NotAnExport => crate::i18n::t("В буфере обмена нет экспорта очереди Juniper Music."),
            Self::Newer => crate::i18n::t("Экспорт сделан более новой версией Juniper Music."),
        }
    }
}

impl QueueExport {
    pub fn parse(text: &str) -> Result<Self, ImportError> {
        if text.len() > MAX_QUEUE_EXPORT {
            return Err(ImportError::TooLarge);
        }
        let value: serde_json::Value = serde_json::from_str(text.trim()).map_err(|_| ImportError::NotJson)?;
        if value.get("format").and_then(serde_json::Value::as_str) != Some(QUEUE_EXPORT_FORMAT) {
            return Err(ImportError::NotAnExport);
        }
        let export: Self = serde_json::from_value(value).map_err(|_| ImportError::NotAnExport)?;
        if export.version > QUEUE_EXPORT_VERSION {
            return Err(ImportError::Newer);
        }
        Ok(export)
    }
}

impl Queue {
    pub fn export(&self, exported_at: i64) -> QueueExport {
        let mut queue = self.clone();
        queue.restore_play_counts();
        QueueExport {
            format: QUEUE_EXPORT_FORMAT.to_owned(),
            version: QUEUE_EXPORT_VERSION,
            exported_at,
            current: queue.current,
            upcoming: queue.upcoming,
            history: queue.history,
            played: queue.played,
            play_counts: queue.play_counts.unwrap_or_default(),
            play_events: queue.play_events,
        }
    }

    /// Puts an export's songs in Up Next, after the current song, and adds its history to this
    /// one as older listening. Play counts keep the larger number, so importing twice changes
    /// nothing. Returns how many songs went into Up Next.
    pub fn import(&mut self, export: QueueExport) -> usize {
        let upcoming: Vec<Track> = export
            .current
            .into_iter()
            .chain(export.upcoming)
            .filter(|track| !track.id.is_empty())
            .take(MAX_UPCOMING_IMPORT)
            .collect();
        let added = upcoming.len();
        self.end_list();
        self.upcoming = upcoming;
        let older = |imported: Vec<Track>, own: &mut Vec<Track>, limit: usize| {
            let mut older: Vec<_> = imported.into_iter().rev()
                .filter(|track| !track.id.is_empty()).take(limit).collect();
            older.reverse();
            // Compare whole sequences so repeated songs within one stay intact.
            if own.starts_with(&older) {
                return;
            }
            older.append(own);
            older.drain(..older.len().saturating_sub(limit));
            *own = older;
        };
        older(export.history, &mut self.history, HISTORY_LIMIT);
        older(export.played, &mut self.played, PLAYED_LIMIT);
        self.restore_play_counts();
        let counts = self.play_counts.get_or_insert_with(Default::default);
        let mut room = PLAY_COUNT_LIMIT.saturating_sub(counts.values().map(HashMap::len).sum());
        for (store, tracks) in export.play_counts {
            for (id, count) in tracks {
                let entry = counts.entry(store.clone()).or_default();
                match entry.get_mut(&id) {
                    Some(own) => *own = (*own).max(count),
                    None if room > 0 => {
                        entry.insert(id, count);
                        room -= 1;
                    }
                    None => {}
                }
            }
        }
        if !export.play_events.is_empty() {
            let mut seen: HashSet<(i64, String, String)> = HashSet::new();
            let mut merged: Vec<PlayEvent> = Vec::with_capacity(
                self.play_events.len().saturating_add(export.play_events.len()),
            );
            for event in export
                .play_events
                .into_iter()
                .chain(std::mem::take(&mut self.play_events))
                .filter(|event| !event.track.id.is_empty())
            {
                let key = (
                    event.played_at,
                    event.track.store.clone(),
                    event.track.id.clone(),
                );
                if seen.insert(key) {
                    merged.push(event);
                }
            }
            merged.sort_by_key(|event| event.played_at);
            let excess = merged.len().saturating_sub(PLAY_EVENT_LIMIT);
            if excess > 0 {
                merged.drain(..excess);
            }
            self.play_events = merged;
        }
        added
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Playback {
    #[default]
    Idle,
    Buffering,
    Playing,
    Paused,
    Ended,
    Error,
}

#[derive(Debug, Default, Clone, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AudioFormat {
    pub codec: String,
    pub sample_rate: u32,
    pub bits: u8,
    pub channels: u8,
}

impl AudioFormat {
    pub fn quality(&self) -> Option<&'static str> {
        match self.codec.as_str() {
            "alac" if self.sample_rate > 48_000 => Some("Hi-Res Lossless"),
            "alac" => Some("Lossless"),
            "aac" => Some("AAC"),
            "mp3" => Some("MP3"),
            _ => None,
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct State {
    pub status: Playback,
    pub track_id: String,
    pub position: u64,
    pub duration: u64,
    pub format: Option<AudioFormat>,
    pub output_rate: Option<f64>,
    pub error: Option<String>,
    pub signal_path: Option<crate::signal_path::SignalPath>,
    #[serde(default)]
    pub auto_fade_ms: u64,
    pub two_deck: bool,
    pub clock: u64,
    pub output_ms: u64,
    pub joined_ms: u64,
    pub previous_track_id: String,
    pub entry: u64,
    pub next_entry: u64,
    pub attempt: u64,
    pub next_track_id: String,
    pub next_status: String,
    pub offline: bool,
}

#[derive(Default)]
pub struct EndGate(Option<u64>);

/// A key with its modifiers. `key` is a lowercase Latin character (the key's place on a US
/// keyboard, whatever the layout) or a key name such as "Space", "ArrowLeft" or "F5".
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct Hotkey {
    pub key: String,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

/// Longest crossfade offered in the settings, in seconds.
pub const CROSSFADE_MAX: u8 = 12;
pub const CROSSFADE_MIN: u8 = 2;

/// Crossfade mode: gapless, beat-aligned AutoMix, or overlapping 2–12 s duration.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CrossfadeMode {
    #[default]
    Off,
    #[serde(alias = "automix")]
    Auto,
    Manual,
}

impl CrossfadeMode {
    pub const ALL: [Self; 3] = [Self::Off, Self::Manual, Self::Auto];

    pub fn wire(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Auto => "auto",
            Self::Manual => "manual",
        }
    }

    pub fn from_wire(raw: &str) -> Option<Self> {
        match raw {
            "off" => Some(Self::Off),
            "auto" => Some(Self::Auto),
            "manual" => Some(Self::Manual),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        use crate::i18n::t;
        match self {
            Self::Off => t("Выкл (Gapless)"),
            Self::Auto => t("AutoMix (бета)"),
            Self::Manual => t("Кроссфейд"),
        }
    }
}

/// Supported UI scaling range (`75%..=150%`).
pub const UI_SCALE_MIN: f32 = 0.75;
pub const UI_SCALE_MAX: f32 = 1.50;
pub const UI_SCALE_STEP: f32 = 0.05;
pub const UI_SCALE_PRESETS: [u16; 6] = [75, 90, 100, 110, 125, 150];

pub fn clamp_ui_scale(scale: f32) -> f32 {
    if scale.is_finite() {
        ((scale * 100.0).round() / 100.0).clamp(UI_SCALE_MIN, UI_SCALE_MAX)
    } else {
        1.0
    }
}

/// Which text Discord shows next to "Listening to …" in the member list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DiscordStatusDisplay {
    #[default]
    Artist,
    Title,
    AppName,
}

impl DiscordStatusDisplay {
    pub const ALL: [Self; 3] = [Self::Artist, Self::Title, Self::AppName];

    pub fn key(self) -> &'static str {
        match self {
            Self::Artist => "artist",
            Self::Title => "title",
            Self::AppName => "app",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "artist" => Some(Self::Artist),
            "title" => Some(Self::Title),
            "app" => Some(Self::AppName),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        use crate::i18n::t;
        match self {
            Self::Artist => t("Исполнитель (строка 2)"),
            Self::Title => t("Название (строка 1)"),
            Self::AppName => t("Название приложения"),
        }
    }

    pub fn wire(self) -> u8 {
        match self {
            Self::AppName => 0,
            Self::Artist => 1,
            Self::Title => 2,
        }
    }
}

/// Which timestamp Discord shows under the listening status.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DiscordTimerMode {
    #[default]
    Remaining,
    Elapsed,
    Off,
}

impl DiscordTimerMode {
    pub const ALL: [Self; 3] = [Self::Remaining, Self::Elapsed, Self::Off];

    pub fn key(self) -> &'static str {
        match self {
            Self::Remaining => "remaining",
            Self::Elapsed => "elapsed",
            Self::Off => "off",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "remaining" => Some(Self::Remaining),
            "elapsed" => Some(Self::Elapsed),
            "off" => Some(Self::Off),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        use crate::i18n::t;
        match self {
            Self::Remaining => t("Оставшееся время"),
            Self::Elapsed => t("Прошедшее время"),
            Self::Off => t("Не показывать"),
        }
    }
}

/// Custom Discord Rich Presence template strings and display options.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiscordFormatSettings {
    pub line1_template: String,
    pub line2_template: String,
    pub large_text_template: String,
    pub status_display: DiscordStatusDisplay,
    pub timer_mode: DiscordTimerMode,
    pub show_button: bool,
}

impl Default for DiscordFormatSettings {
    fn default() -> Self {
        Self {
            line1_template: "{title}".into(),
            line2_template: "{artist}".into(),
            large_text_template: "{album}".into(),
            status_display: DiscordStatusDisplay::Artist,
            timer_mode: DiscordTimerMode::Remaining,
            show_button: true,
        }
    }
}

impl EndGate {
    pub fn consume(&mut self, generation: u64, status: Playback) -> bool {
        if status == Playback::Ended && self.0 != Some(generation) {
            self.0 = Some(generation);
            return true;
        }
        false
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Palette {
    #[default]
    Default,
    #[serde(alias = "Pine")]
    NordDark,
    #[serde(alias = "Dusk")]
    CatppuccinMocha,
    #[serde(alias = "Ember")]
    SleekCherry,
    #[serde(alias = "Ink")]
    SleekDeep,
    SharkBlue,
}

impl Palette {
    pub const CHOICES: [(Self, &'static str, &'static str); 6] = [
        (Self::Default, crate::i18n::n_("Оригинальная"), "default"),
        (Self::NordDark, "Dribbblish · Nord Dark", "nord-dark"),
        (
            Self::CatppuccinMocha,
            "Dribbblish · Catppuccin Mocha",
            "catppuccin-mocha",
        ),
        (Self::SleekCherry, "Sleek · Cherry", "sleek-cherry"),
        (Self::SleekDeep, "Sleek · Deep", "sleek-deep"),
        (Self::SharkBlue, "SharkBlue", "sharkblue"),
    ];

    pub fn key(self) -> &'static str {
        Self::CHOICES
            .iter()
            .find(|(palette, _, _)| *palette == self)
            .map_or("default", |(_, _, key)| key)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LyricsStyle {
    Plain,
    #[default]
    Beautiful,
    Spicy,
}

impl LyricsStyle {
    pub fn key(self) -> &'static str {
        match self {
            Self::Plain => "plain",
            Self::Beautiful => "beautiful",
            Self::Spicy => "spicy",
        }
    }
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CorePaths {
    pub exe: String,
    pub data: String,
    pub runtime: String,
    pub session: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum StartPage {
    #[default]
    Home,
    Browse,
    Library,
}

/// Maximum number of pinned items (matches Apple Music's 6-pin cap).
pub const MAX_MUSIC_PINS: usize = 6;

/// What happens when the user clicks a pinned item in the sidebar or library header.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PinClickAction {
    #[default]
    Open,
    Play,
    Shuffle,
}

impl PinClickAction {
    pub const ALL: [Self; 3] = [Self::Open, Self::Play, Self::Shuffle];

    pub fn key(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Play => "play",
            Self::Shuffle => "shuffle",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "open" => Some(Self::Open),
            "play" => Some(Self::Play),
            "shuffle" => Some(Self::Shuffle),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        use crate::i18n::t;
        match self {
            Self::Open => t("Открыть"),
            Self::Play => t("Воспроизвести"),
            Self::Shuffle => t("Перемешать"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PinKind {
    Track,
    Album,
    Playlist,
    Artist,
}

/// Local layout. Folders never replace Apple Music pin IDs or their order.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PinFolder {
    pub name: String,
    pub members: Vec<String>,
    pub collapsed: bool,
}

/// One pinned track, album, playlist, or artist shown at the top of the library.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MusicPin {
    pub id: String,
    /// Library artists keep their r.* ID for mutations and open by catalog ID.
    pub catalog_artist_id: Option<String>,
    pub kind: PinKind,
    pub resource_kind: String,
    pub name: String,
    pub subtitle: String,
    pub art: Option<String>,
    pub store: String,
    pub track: Option<Track>,
    /// Optional per-pin click behavior override; `None` follows `Settings::pin_click_action`.
    pub action: Option<PinClickAction>,
    pub can_edit: bool,
}

impl Default for MusicPin {
    fn default() -> Self {
        Self {
            id: String::new(),
            catalog_artist_id: None,
            kind: PinKind::Playlist,
            resource_kind: String::new(),
            name: String::new(),
            subtitle: String::new(),
            art: None,
            store: String::new(),
            track: None,
            action: None,
            can_edit: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum WaveMode {
    #[default]
    Off,
    Library,
    Flow,
    Discovery,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ArtistListenersSource {
    #[default]
    Yandex,
    Spotify,
    None,
    BothSum,
    BothSeparate,
}

impl ArtistListenersSource {
    pub const CHOICES: [(Self, &str, &str); 5] = [
        (Self::Yandex, "yandex", crate::i18n::n_("Яндекс Музыка")),
        (Self::Spotify, "spotify", "Spotify"),
        (Self::BothSum, "both-sum", crate::i18n::n_("Оба сервиса (сумма)")),
        (Self::BothSeparate, "both-separate", crate::i18n::n_("Оба сервиса (отдельно)")),
        (Self::None, "none", crate::i18n::n_("Не показывать")),
    ];

    pub fn choice(self) -> (&'static str, &'static str) {
        Self::CHOICES
            .into_iter()
            .find_map(|(source, key, label)| (source == self).then_some((key, crate::i18n::t(label))))
            .expect("every source has a choice")
    }
}

/// The outside services of the artist data (`artist_data`), each with its own switch. Both
/// are on by default, as they were before the switches.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ArtistProviders {
    pub yandex: bool,
    pub spotify: bool,
}

impl Default for ArtistProviders {
    fn default() -> Self {
        Self { yandex: true, spotify: true }
    }
}

/// Loopy Loop positions in milliseconds, keyed by song ID in the extension settings.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LoopMarkers {
    pub start: Option<u64>,
    pub end: Option<u64>,
    pub skips: Vec<(u64, u64)>,
}

impl LoopMarkers {
    pub const MAX_SKIPS: usize = 10;

    /// Sections are stored in playback order. No cycles and no empty playable ranges.
    pub fn valid(&self, duration: u64) -> bool {
        let (start, end) = (self.start.unwrap_or(0), self.end.unwrap_or(duration));
        let mut last = 0;
        start < end && end <= duration && self.skips.len() <= Self::MAX_SKIPS && self.skips.iter().all(|&(a, b)| {
            let ok = last <= a && a < b && b <= duration;
            last = b;
            ok
        }) && self.playable_position(0) < end
    }

    /// Time left on the audible timeline, including skips touching the end marker.
    pub fn remaining(&self, position: u64, duration: u64) -> u64 {
        let start = position.max(self.start.unwrap_or(0));
        let end = self.end.unwrap_or(duration);
        let mut left = end.saturating_sub(start);
        for &(from, until) in &self.skips {
            left = left.saturating_sub(until.min(end).saturating_sub(from.max(start)));
        }
        left
    }

    pub fn playable_position(&self, position: u64) -> u64 {
        let mut at = position.max(self.start.unwrap_or(0));
        for &(from, until) in &self.skips {
            if at < from { break; }
            at = at.max(until);
        }
        at
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Extensions {
    pub lyrics_style: LyricsStyle,
    pub spicy_lyrics: SpicyLyricsSettings,
    pub lyric_stage: bool,
    /// What the full-screen lyrics (`lyric_stage`) show beside the lines.
    pub lyric_stage_options: LyricStageSettings,
    pub queue_time: bool,
    pub loopy_loop: bool,
    pub loopy_tracks: std::collections::BTreeMap<String, LoopMarkers>,
    pub release_date: bool,
    pub release_date_options: ReleaseDateSettings,
    pub cosmic_sky: bool,
    pub cosmic_motion: bool,
    pub wave_mini: bool,
    pub wave_mode: WaveMode,
    #[serde(rename = "yandex_artist")]
    pub artist_data: bool,
    pub artist_listeners: ArtistListenersSource,
    /// Which outside services the artist data may ask at all.
    pub artist_providers: ArtistProviders,
    /// Listen Together: rooms to hear the same song with someone else.
    pub listen_together: bool,
    /// Third-party packages (desktop::plugins) by id: on or off, and their settings.
    pub plugins: std::collections::BTreeMap<String, PluginState>,
    /// The id of the third-party theme in use, which replaces `Settings::palette`.
    pub plugin_theme: Option<String>,
}

/// What Juniper keeps for one third-party package.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PluginState {
    pub enabled: bool,
    pub settings: serde_json::Map<String, serde_json::Value>,
}

impl Default for Extensions {
    fn default() -> Self {
        Self {
            lyrics_style: LyricsStyle::default(),
            spicy_lyrics: SpicyLyricsSettings::default(),
            lyric_stage: true,
            lyric_stage_options: LyricStageSettings::default(),
            queue_time: true,
            loopy_loop: true,
            loopy_tracks: Default::default(),
            release_date: true,
            release_date_options: ReleaseDateSettings::default(),
            cosmic_sky: false,
            cosmic_motion: false,
            wave_mini: true,
            wave_mode: WaveMode::Off,
            artist_data: true,
            artist_listeners: ArtistListenersSource::default(),
            artist_providers: ArtistProviders::default(),
            listen_together: false,
            plugins: std::collections::BTreeMap::new(),
            plugin_theme: None,
        }
    }
}

/// Options of the full-screen lyrics: what shows beside the lines.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LyricStageSettings {
    /// The song's title and artist in the bottom-left corner.
    pub now_playing: bool,
    /// The next song of the queue («Далее») under the lyrics.
    pub up_next: bool,
    pub artwork: LyricStageArtwork,
    pub background: LyricStageBackground,
    /// Lines further from the sung one are blurred more (Spicy Lyrics).
    pub blur_lines: bool,
    /// Fine film grain over the blurred artwork.
    pub grain: bool,
    /// What the stage shows for playback.
    pub controls: LyricStageControls,
}

impl Default for LyricStageSettings {
    fn default() -> Self {
        Self {
            now_playing: true,
            up_next: true,
            artwork: LyricStageArtwork::default(),
            background: LyricStageBackground::default(),
            blur_lines: true,
            grain: false,
            controls: LyricStageControls::default(),
        }
    }
}

/// Where the full-screen lyrics show the artwork.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LyricStageArtwork {
    #[default]
    Left,
    /// The artwork fills the left of the window from top to bottom and fades into the background.
    Poster,
    Hidden,
}

/// The playback controls of the full-screen lyrics.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LyricStageControls {
    /// Shuffle, previous, play, next and repeat (under the artwork or the title).
    #[default]
    Buttons,
    Both,
    /// A thin seekable bar with the times, under the title.
    Progress,
    /// Nothing: only the title, as on a stage.
    Hidden,
}

/// What fills the full-screen lyrics behind the artwork and the lines.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LyricStageBackground {
    /// The blurred artwork; Spicy Lyrics draws its own background choice.
    #[default]
    Artwork,
    /// The theme's colour, tinted by the artwork.
    Theme,
}

/// Options of the Beautiful Release Date extension, as its settings menu offers them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReleaseDateSettings {
    /// Saved as `placement`: the old `position` key, which defaulted to the song name, is dropped.
    #[serde(rename = "placement")]
    pub position: ReleaseDatePosition,
    pub format: ReleaseDateFormat,
    pub separator: ReleaseDateSeparator,
    pub refresh_button: bool,
    pub lyrics_fullscreen: bool,
    pub color: ReleaseDateColor,
    pub size: ReleaseDateSize,
    pub weight: ReleaseDateWeight,
    pub explicit_badge: bool,
    pub age: bool,
    pub label: bool,
    pub album_badge: bool,
    pub anniversary: bool,
}

impl Default for ReleaseDateSettings {
    fn default() -> Self {
        Self {
            position: ReleaseDatePosition::default(),
            format: ReleaseDateFormat::default(),
            separator: ReleaseDateSeparator::default(),
            refresh_button: true,
            lyrics_fullscreen: true,
            color: ReleaseDateColor::default(),
            size: ReleaseDateSize::default(),
            weight: ReleaseDateWeight::default(),
            explicit_badge: true,
            age: true,
            label: true,
            album_badge: true,
            anniversary: true,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReleaseDatePosition {
    SongName,
    Artist,
    #[default]
    Pill,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReleaseDateFormat {
    #[default]
    DayMonthYear,
    MonthDayYear,
    YearMonthDay,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReleaseDateSeparator {
    #[default]
    Dot,
    Dash,
    Off,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReleaseDateColor {
    #[default]
    Default,
    Text,
    Subtext,
    Accent,
    AccentText,
    White,
    Green,
    Blue,
    Red,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReleaseDateSize {
    Small,
    #[default]
    Default,
    Large,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReleaseDateWeight {
    #[default]
    Normal,
    SemiBold,
    Black,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SpicyLyricsSettings {
    pub simple: bool,
    pub minimal: bool,
    pub romanization: bool,
    pub translation: bool,
    pub artwork_background: bool,
    pub renderer: LyricsRenderer,
    pub romanization_display: LyricsRomanization,
    pub background: LyricsBackground,
    pub animate_background: bool,
    pub background_blur: f64,
    pub highlight_on_hover: bool,
    pub early_scroll: bool,
    pub frame_rate: u8,
    pub track_offsets: std::collections::HashMap<String, i32>,
}

impl Default for SpicyLyricsSettings {
    fn default() -> Self {
        Self {
            simple: false,
            minimal: false,
            romanization: true,
            translation: false,
            artwork_background: true,
            renderer: LyricsRenderer::Spring,
            romanization_display: LyricsRomanization::Under,
            background: LyricsBackground::Dynamic,
            animate_background: true,
            background_blur: 0.0,
            highlight_on_hover: true,
            early_scroll: true,
            frame_rate: 60,
            track_offsets: Default::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LyricsRenderer {
    #[default]
    Spring,
    Bloom,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LyricsRomanization {
    Off,
    Replace,
    #[default]
    Under,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LyricsBackground {
    #[default]
    Dynamic,
    Artist,
    Cover,
    Color,
    None,
}

/// What the desktop lyrics overlay shows on its second line (when 2-line mode is active).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum OverlaySecondaryMode {
    #[default]
    NextLine,
    Translation,
    Romanization,
}

/// Options of the always-on-top transparent desktop lyrics overlay window.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LyricsOverlaySettings {
    pub enabled: bool,
    pub click_through: bool,
    /// Number of visible lines: 1 or 2.
    pub lines: u8,
    pub secondary_mode: OverlaySecondaryMode,
    /// Font size in logical DIPs, clamped to `18.0..=48.0`.
    pub font_size: f32,
    /// Translucent backdrop scrim opacity in `0.0..=1.0`.
    pub opacity: f32,
    /// Window width in logical DIPs, clamped to `360.0..=1400.0`.
    pub width: f32,
    /// Persisted screen coordinates `(x, y)`; `None` places it centered near the bottom.
    pub position: Option<[i32; 2]>,
}

impl Default for LyricsOverlaySettings {
    fn default() -> Self {
        Self {
            enabled: false,
            click_through: false,
            lines: 2,
            secondary_mode: OverlaySecondaryMode::NextLine,
            font_size: 28.0,
            opacity: 0.55,
            width: 760.0,
            position: None,
        }
    }
}

impl LyricsOverlaySettings {
    pub const MIN_FONT_SIZE: f32 = 18.0;
    pub const MAX_FONT_SIZE: f32 = 48.0;
    pub const MIN_WIDTH: f32 = 360.0;
    pub const MAX_WIDTH: f32 = 1400.0;

    /// Clamps numeric fields to valid ranges and replaces non-finite floats with defaults.
    pub fn sanitize(&mut self) {
        let defaults = Self::default();
        self.lines = self.lines.clamp(1, 2);
        self.font_size = if self.font_size.is_finite() {
            self.font_size.clamp(Self::MIN_FONT_SIZE, Self::MAX_FONT_SIZE)
        } else {
            defaults.font_size
        };
        self.opacity = if self.opacity.is_finite() {
            self.opacity.clamp(0.0, 1.0)
        } else {
            defaults.opacity
        };
        self.width = if self.width.is_finite() {
            self.width.clamp(Self::MIN_WIDTH, Self::MAX_WIDTH)
        } else {
            defaults.width
        };
    }

    pub fn sanitized(&self) -> Self {
        let mut copy = self.clone();
        copy.sanitize();
        copy
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The format of this file; `migrate` brings older files up to `SCHEMA_VERSION`.
    pub schema_version: u32,
    /// Kept at 1 for builds from before `schema_version`, which would otherwise redo their
    /// first-run layout migration after a downgrade.
    layout_version: u8,
    /// The interface language; old settings files without it follow the system.
    pub language: crate::i18n::LanguageChoice,
    pub appearance: Theme,
    pub palette: Palette,
    pub extensions: Extensions,
    pub accent: [u8; 3],
    pub cover_accent: bool,
    pub animations: bool,
    pub motion_artwork: bool,
    pub glass: bool,
    pub compact: bool,
    /// Interface zoom factor (`0.75..=1.50`), applied natively in Blitz without bitmap blur.
    pub ui_scale: f32,
    pub collapsed: bool,
    pub sidebar_width: f32,
    pub mini: bool,
    pub mini_on_top: bool,
    pub start_page: StartPage,
    pub confirm_queue: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocked_artists: Vec<BlockedArtist>,
    pub show_time_left: bool,
    pub confirm_exit: bool,
    pub minimize_to_tray: bool,
    pub start_minimized_to_tray: bool,
    pub launch_at_startup: bool,
    pub pause_on_device_disconnect: bool,
    pub prewarm: bool,
    pub lyrics_follow: bool,
    pub lyrics_size: f32,
    pub lyrics_offset_ms: i32,
    #[serde(default)]
    pub lyrics_overlay: LyricsOverlaySettings,
    pub spicy_lyrics: crate::lyrics::SpicyMode,
    pub discord_enabled: bool,
    pub discord_id: String,
    pub discord_format: DiscordFormatSettings,
    pub window: [f32; 2],
    pub region: String,
    pub volume: f32,
    /// Crossfade mode (`Off`, `Auto`, or `Manual`).
    pub crossfade_mode: CrossfadeMode,
    /// Seconds over which a song fades out and the next fades in (2–12 in Manual mode; 0 when Off).
    pub crossfade: u8,
    pub normalization: Normalization,
    pub audio_device_id: String,
    pub wasapi_exclusive: bool,
    pub eq: crate::audio_eq::EqSettings,
    pub quality: Quality,
    pub repeat: Repeat,
    pub shuffle: bool,
    pub core: CorePaths,
    pub queue: Queue,
    pub smart_lists: smart::Rules,
    pub favorites_playlist: String,
    /// Report playback activity to Apple Music (Replay, Recently Played, recommendations).
    pub apple_play_activity: bool,
    /// Maximum size of the encrypted offline cache in MiB (`0` = unlimited).
    pub offline_cache_limit_mb: u64,
    /// Pinned tracks, albums, playlists, and artists shown at the top of Library and sidebar.
    pub music_pins: Vec<MusicPin>,
    #[serde(default)]
    pub pin_folders: Vec<PinFolder>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub album_covers: HashMap<String, crate::covers::AlbumCover>,
    /// Default action when clicking a pinned item.
    pub pin_click_action: PinClickAction,
    pub recent_searches: Vec<String>,
    /// Hotkeys the user changed, by action name; the others keep their defaults. A hotkey
    /// with an empty key turns its action's hotkey off.
    pub hotkeys: std::collections::BTreeMap<String, Hotkey>,
    /// Ask GitHub once a day whether a newer version is out.
    pub check_updates: bool,
    /// When that was last asked, in Unix seconds.
    pub update_checked_at: i64,
    /// Set when the file on disk must not be overwritten this run: it was written by a newer
    /// version, or could not be read or moved aside. `save` then keeps the changes in memory.
    #[serde(skip)]
    pub read_only: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            layout_version: 1,
            language: crate::i18n::LanguageChoice::System,
            appearance: Theme::Dark,
            palette: Palette::Default,
            extensions: Extensions::default(),
            accent: [23, 156, 255],
            cover_accent: false,
            animations: true,
            motion_artwork: true,
            glass: true,
            compact: false,
            ui_scale: 1.0,
            collapsed: true,
            sidebar_width: 222.0,
            mini: false,
            mini_on_top: false,
            start_page: StartPage::Home,
            confirm_queue: true,
            blocked_artists: Vec::new(),
            show_time_left: false,
            confirm_exit: false,
            minimize_to_tray: false,
            start_minimized_to_tray: false,
            launch_at_startup: false,
            pause_on_device_disconnect: true,
            prewarm: true,
            lyrics_follow: true,
            lyrics_size: 24.0,
            lyrics_offset_ms: 0,
            lyrics_overlay: LyricsOverlaySettings::default(),
            spicy_lyrics: crate::lyrics::SpicyMode::Disabled,
            discord_enabled: true,
            discord_id: String::new(),
            discord_format: DiscordFormatSettings::default(),
            window: [1192.0, 764.0],
            region: String::new(),
            volume: 25.0,
            crossfade_mode: CrossfadeMode::Off,
            crossfade: 0,
            normalization: Normalization::Off,
            audio_device_id: "default".into(),
            wasapi_exclusive: false,
            eq: crate::audio_eq::EqSettings::default(),
            quality: Quality::default(),
            repeat: Repeat::default(),
            shuffle: false,
            core: CorePaths::default(),
            queue: Queue::default(),
            smart_lists: Default::default(),
            favorites_playlist: String::new(),
            apple_play_activity: true,
            offline_cache_limit_mb: 4096,
            music_pins: Vec::new(),
            pin_folders: Vec::new(),
            album_covers: HashMap::new(),
            pin_click_action: PinClickAction::default(),
            recent_searches: vec![],
            hotkeys: std::collections::BTreeMap::new(),
            check_updates: true,
            update_checked_at: 0,
            read_only: false,
        }
    }
}

pub fn app_data() -> PathBuf {
    if let Some(path) = std::env::var_os("JUNIPER_APP_DATA").filter(|path| !path.is_empty()) {
        return PathBuf::from(path);
    }
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("JuniperMusic")
}

pub fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_owned))
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn settings_path() -> PathBuf {
    let portable = exe_dir().join("juniper-settings.json");
    if portable.is_file() {
        portable
    } else {
        app_data().join("settings.json")
    }
}

/// The settings format this build writes. Raise it with a step in `migrate`.
///
/// 0. Before `layout_version`: the sidebar was expanded and the accent was green.
/// 1. `layout_version: 1`; files may still hold the removed YouTube Data API key.
/// 2. `schema_version` itself.
pub const SCHEMA_VERSION: u32 = 2;

/// Why the settings did not load as they are on disk; the UI tells the user once.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoadIssue {
    /// The file did not parse and was moved aside to `backup`; defaults are in use.
    Corrupt { backup: PathBuf },
    /// The file did not parse and could not be moved aside; it is left alone this run.
    CorruptKept,
    /// The file could not be read; it is left alone this run.
    Unreadable,
    /// A newer version wrote the file; it is left alone this run.
    Newer { version: u32 },
}

impl LoadIssue {
    /// What the user is told, once, after the window opens.
    pub fn message(&self) -> &'static str {
        use crate::i18n::t;
        match self {
            Self::Corrupt { .. } => t("Файл настроек был повреждён: копия сохранена рядом, настройки сброшены."),
            Self::CorruptKept | Self::Unreadable => {
                t("Не удалось прочитать файл настроек: изменения в этом сеансе не сохранятся.")
            }
            Self::Newer { .. } => {
                t("Настройки сохранены более новой версией Juniper: изменения в этом сеансе не сохранятся.")
            }
        }
    }
}

/// Settings as loaded, and what went wrong on the way.
pub struct Loaded {
    pub settings: Settings,
    pub issue: Option<LoadIssue>,
}

/// What `migrate` did to a file.
#[derive(Debug, Default, PartialEq, Eq)]
struct Migration {
    /// The version the file declared.
    from: u32,
    /// The file must be rewritten: it was older, or held something that must not stay on disk.
    rewrite: bool,
}

/// Brings a parsed settings file up to `SCHEMA_VERSION`, step by step. A file from a newer
/// version is returned as it is, with `from` above `SCHEMA_VERSION`.
fn migrate(value: &mut serde_json::Value) -> Migration {
    let Some(object) = value.as_object_mut() else {
        return Migration::default();
    };
    let declared = |key: &str| object.get(key).and_then(serde_json::Value::as_u64);
    let from = match declared("schema_version") {
        Some(version) => u32::try_from(version).unwrap_or(u32::MAX),
        None if declared("layout_version").unwrap_or(0) > 0 => 1,
        None => 0,
    };
    let mut migration = Migration { from, rewrite: from < SCHEMA_VERSION };
    if from > SCHEMA_VERSION {
        return migration;
    }
    if !object.contains_key("crossfade_mode")
        && object.get("crossfade").and_then(serde_json::Value::as_u64).is_some_and(|s| s > 0)
    {
        object.insert("crossfade_mode".into(), serde_json::json!("manual"));
        migration.rewrite = true;
    }
    if from < 1 {
        object.insert("layout_version".into(), 1.into());
        object.insert("collapsed".into(), true.into());
        if object.get("accent") == Some(&serde_json::json!([178, 218, 119])) {
            object.insert("accent".into(), serde_json::json!([23, 156, 255]));
        }
    }
    // Older versions kept a YouTube Data API key here; the file is rewritten without it.
    // Whatever the declared version, a key never stays on disk.
    if let Some(key) = object.remove("youtube_key") {
        migration.rewrite = true;
        if let serde_json::Value::String(key) = key {
            drop(zeroize::Zeroizing::new(key));
        }
    }
    object.insert("schema_version".into(), SCHEMA_VERSION.into());
    migration
}

/// The name a settings file that did not parse is moved to, beside it.
fn corrupt_backup(path: &Path) -> PathBuf {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    let stem = path.file_stem().and_then(|stem| stem.to_str()).unwrap_or("settings");
    let mut backup = path.with_file_name(format!("{stem}.corrupt-{seconds}.json"));
    let mut attempt = 1;
    while backup.exists() {
        backup = path.with_file_name(format!("{stem}.corrupt-{seconds}-{attempt}.json"));
        attempt += 1;
    }
    backup
}

impl Settings {
    pub fn clean_pin_folders(&mut self) {
        let mut used = std::collections::HashSet::new();
        let mut names = std::collections::HashSet::new();
        self.pin_folders.retain_mut(|folder| {
            folder.name = folder.name.trim().chars().take(48).collect();
            if folder.name.is_empty() || !names.insert(folder.name.to_lowercase()) {
                return false;
            }
            folder.members.retain(|id| {
                self.music_pins.iter().any(|pin| pin.id == *id) && used.insert(id.clone())
            });
            !folder.members.is_empty()
        });
    }

    /// The settings without what went wrong, for tests and probes; the app uses `load_checked`.
    #[cfg(test)]
    pub fn load(path: &Path) -> Self {
        Self::load_checked(path).settings
    }

    /// Loads the settings without ever losing the file on disk: a file that does not parse is
    /// moved aside first, and one from a newer version or that cannot be read is not written.
    pub fn load_checked(path: &Path) -> Loaded {
        let contents = match std::fs::read(path) {
            Ok(contents) => zeroize::Zeroizing::new(contents),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Loaded { settings: Self::default(), issue: None };
            }
            Err(error) => {
                crate::journal::warn("settings", format!("the settings file could not be read: {error}"));
                let settings = Self { read_only: true, ..Self::default() };
                return Loaded { settings, issue: Some(LoadIssue::Unreadable) };
            }
        };
        let parsed = serde_json::from_slice::<serde_json::Value>(&contents).and_then(|mut value| {
            let migration = migrate(&mut value);
            serde_json::from_value::<Self>(value).map(|settings| (settings, migration))
        });
        let (mut settings, migration) = match parsed {
            Ok(parsed) => parsed,
            // A newer file may hold values this build cannot read; it still must not be lost.
            Err(_) if Self::declared_version(&contents) > SCHEMA_VERSION => (Self::default(), Migration {
                from: Self::declared_version(&contents),
                rewrite: false,
            }),
            Err(error) => {
                // The position only: the contents stay out of the log.
                let (line, column) = (error.line(), error.column());
                let backup = corrupt_backup(path);
                return match std::fs::rename(path, &backup) {
                    Ok(()) => {
                        crate::journal::warn(
                            "settings",
                            format!("the settings file did not parse (line {line}, column {column}); moved aside to {}", backup.display()),
                        );
                        Loaded { settings: Self::default(), issue: Some(LoadIssue::Corrupt { backup }) }
                    }
                    Err(rename) => {
                        crate::journal::warn(
                            "settings",
                            format!("the settings file did not parse (line {line}, column {column}) and could not be moved aside: {rename}"),
                        );
                        let settings = Self { read_only: true, ..Self::default() };
                        Loaded { settings, issue: Some(LoadIssue::CorruptKept) }
                    }
                };
            }
        };
        let issue = (migration.from > SCHEMA_VERSION).then(|| {
            crate::journal::warn(
                "settings",
                format!("the settings file is version {}, newer than {SCHEMA_VERSION}; it is not written this run", migration.from),
            );
            settings.read_only = true;
            LoadIssue::Newer { version: migration.from }
        });
        settings.music_pins.truncate(MAX_MUSIC_PINS);
        settings.clean_pin_folders();
        settings.sidebar_width = settings.sidebar_width.clamp(128.0, 330.0);
        settings.ui_scale = clamp_ui_scale(settings.ui_scale);
        settings.window[0] = settings.window[0].clamp(650.0, 3000.0);
        settings.window[1] = settings.window[1].clamp(500.0, 2000.0);
        settings.volume = settings.volume.clamp(0.0, 100.0);
        settings.crossfade = match settings.crossfade_mode {
            CrossfadeMode::Manual => settings.crossfade.clamp(CROSSFADE_MIN, CROSSFADE_MAX),
            CrossfadeMode::Off | CrossfadeMode::Auto => 0,
        };
        settings.lyrics_size = settings.lyrics_size.clamp(16.0, 36.0);
        settings.lyrics_offset_ms = settings.lyrics_offset_ms.clamp(-5000, 5000);
        settings.eq.ensure_valid();
        settings.lyrics_overlay.sanitize();
        settings.queue.restore_play_counts();
        if migration.rewrite && issue.is_none() {
            let _ = settings.save(path);
        }
        Loaded { settings, issue }
    }

    /// The `schema_version` a file declares, if it is at least a JSON object.
    fn declared_version(contents: &[u8]) -> u32 {
        #[derive(Deserialize)]
        struct Version {
            schema_version: u64,
        }
        serde_json::from_slice::<Version>(contents)
            .map_or(0, |version| u32::try_from(version.schema_version).unwrap_or(u32::MAX))
    }

    pub fn save(&self, path: &Path) -> Result<(), Box<dyn std::error::Error>> {
        if self.read_only {
            return Ok(());
        }
        Self::persist_settings(path, |file| {
            use std::io::{BufWriter, Write};
            let mut writer = BufWriter::with_capacity(64 * 1024, file);
            serde_json::to_writer_pretty(&mut writer, self)?;
            writer.flush()
        })
    }

    fn persist_settings(
        path: &Path,
        write: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let directory = path.parent().ok_or("недоступная папка настроек")?;
        std::fs::create_dir_all(directory)?;
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        write(file.as_file_mut())?;
        file.as_file().sync_all()?;
        file.persist(path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn catalog_ids_are_persistent_store_scoped_and_do_not_replace_play_history() {
        let old = Track { id: "11".into(), store: "tr".into(), ..Track::default() };
        let mut q = Queue::default();
        q.start(old.clone());
        q.log_playback();
        q.enqueue([old.clone(), old.clone()], false);
        assert!(q.relink("tr", "11", "21"));
        assert!(q.relink("tr", "21", "31"));
        assert!(!q.relink("tr", "31", "11"));
        assert!(!q.relink("tr", "i.upload", "88"));
        assert!(!q.relink("tr", "31", "i.upload"));
        let q: Queue = serde_json::from_slice(&serde_json::to_vec(&q).unwrap()).unwrap();
        assert_eq!(q.playback_id(&old), "31");
        assert_eq!(q.playback_id(&Track { store: "us".into(), ..old }), "11");
        assert_eq!(q.played_history()[0].id, "11");
        assert_eq!(q.upcoming.len(), 2);
        assert!(q.upcoming.iter().all(|t| t.id == "31" && t.queued_by_user));
        assert_eq!(q.current.unwrap().id, "31");
    }

    #[test]
    fn a_queue_export_reads_back_and_importing_twice_changes_nothing_more() {
        let song = |id: &str| Track { id: id.to_owned(), store: "us".to_owned(), title: id.to_owned(), duration: 1, ..Track::default() };
        let mut queue = Queue::default();
        queue.start(song("1"));
        queue.log_playback();
        queue.start(song("2"));
        queue.log_playback();
        queue.upcoming = vec![song("3"), song("4")];
        let text = serde_json::to_string(&queue.export(1_800_000_000)).unwrap();
        let export = QueueExport::parse(&text).unwrap();
        assert_eq!(export.current.as_ref().map(|track| track.id.as_str()), Some("2"));
        assert_eq!(export.play_counts["us"]["1"], 1);

        let mut other = Queue::default();
        other.start(song("9"));
        other.log_playback();
        assert_eq!(other.import(export.clone()), 3, "the current song leads Up Next");
        assert_eq!(other.upcoming.iter().map(|track| track.id.as_str()).collect::<Vec<_>>(), ["2", "3", "4"]);
        assert_eq!(other.current.as_ref().map(|track| track.id.as_str()), Some("9"), "what plays is left alone");
        assert_eq!(other.recent().map(|track| track.id.as_str()).collect::<Vec<_>>(), ["9", "2", "1"]);
        other.import(export);
        assert_eq!(other.recent().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["9", "2", "1"]);
        assert_eq!(other.history_tracks().len(), 1);
        assert_eq!(other.play_count(&song("1")), Some(1), "counts take the larger number, not the sum");
        assert_eq!(other.play_count(&song("9")), Some(1));
    }

    #[test]
    fn play_events_round_trip_deduplicate_on_import_and_load_from_v1_exports() {
        let song = |id: &str| Track {
            id: id.to_owned(),
            store: "us".to_owned(),
            title: format!("Song {id}"),
            artist: "Artist".to_owned(),
            duration: 210_000,
            ..Track::default()
        };
        let mut queue = Queue::default();
        queue.start(song("1"));
        queue.log_playback_at(1_700_000_100);
        queue.start(song("2"));
        queue.log_playback_at(1_700_000_200);
        assert_eq!(queue.play_events().len(), 2);
        assert_eq!(queue.play_events()[0].duration_ms, 210_000);

        let exported = queue.export(1_700_000_300);
        assert_eq!(exported.play_events.len(), 2);

        let mut target = Queue::default();
        target.start(song("2"));
        target.log_playback_at(1_700_000_200); // same (played_at, store, id) -> deduplicated
        target.start(song("3"));
        target.log_playback_at(1_700_000_050);

        target.import(exported.clone());
        assert_eq!(target.play_events().len(), 3);
        assert_eq!(
            target.play_events().iter().map(|e| (e.played_at, e.track.id.as_str())).collect::<Vec<_>>(),
            vec![(1_700_000_050, "3"), (1_700_000_100, "1"), (1_700_000_200, "2")]
        );
        // Importing the same export a second time produces zero duplicates.
        target.import(exported);
        assert_eq!(target.play_events().len(), 3);

        // Old v1 JSON without play_events still deserializes cleanly.
        let v1_json = r#"{"format":"juniper-music-queue","version":1,"exported_at":1,"upcoming":[]}"#;
        let v1 = QueueExport::parse(v1_json).unwrap();
        assert!(v1.play_events.is_empty());
    }

    #[test]
    fn other_json_is_not_read_as_a_queue_export() {
        assert_eq!(QueueExport::parse("not json"), Err(ImportError::NotJson));
        assert_eq!(QueueExport::parse(r#"{"upcoming": []}"#), Err(ImportError::NotAnExport));
        assert_eq!(QueueExport::parse(r#"{"format": "juniper-music-queue", "upcoming": 7}"#), Err(ImportError::NotAnExport));
        assert_eq!(QueueExport::parse(r#"{"format": "juniper-music-queue", "version": 99}"#), Err(ImportError::Newer));
        assert_eq!(QueueExport::parse(&" ".repeat(MAX_QUEUE_EXPORT + 1)), Err(ImportError::TooLarge));
        assert!(QueueExport::parse(r#"{"format": "juniper-music-queue", "version": 1}"#).is_ok());
    }

    use super::*;

    fn track(id: &str) -> Track {
        Track {
            id: id.into(),
            ..Track::default()
        }
    }

    #[test]
    fn buffering_is_ignored_and_end_is_consumed_once_per_play() {
        let mut gate = EndGate::default();
        assert!(!gate.consume(1, Playback::Buffering));
        assert!(gate.consume(1, Playback::Ended));
        assert!(!gate.consume(1, Playback::Ended));
        assert!(gate.consume(2, Playback::Ended));
    }

    #[test]
    fn saved_settings_without_time_mode_keep_their_values() {
        let settings: Settings = serde_json::from_str(r#"{"discord_enabled":false,"compact":true}"#).unwrap();
        assert!(settings.compact && !settings.discord_enabled && !settings.show_time_left);
    }

    #[test]
    fn blocked_songs_play_by_hand_once_but_do_not_repeat() {
        let artist = [BlockedArtist { name: "Blocked".into(), id: String::new() }];
        let blocked = Track { artist: "Blocked".into(), ..track("2") };
        let mut queue = Queue::default();
        queue.start(track("1"));
        queue.start(blocked.clone());
        queue.enqueue([blocked.clone()], true);
        assert_eq!(queue.next_allowed(true, Repeat::One, false, &artist), Some(blocked.clone()));
        for _ in 0..3 {
            assert_eq!(queue.next_allowed(true, Repeat::All, false, &artist), Some(track("1")));
            assert!(queue.upcoming.is_empty());
        }
        assert!(queue.history_tracks().contains(&blocked));
        let mut queue = Queue::default();
        queue.start(blocked.clone());
        for repeat in [Repeat::One, Repeat::All] {
            assert!(queue.next_allowed(true, repeat, false, &artist).is_none());
            assert_eq!(queue.current.as_ref(), Some(&blocked));
        }
    }

    #[test]
    fn queue_preserves_explicit_order_and_repeat_one() {
        let mut queue = Queue::default();
        queue.start(track("1"));
        queue.upcoming.push(track("3"));
        queue.upcoming.insert(0, track("2"));
        assert_eq!(queue.next(true, Repeat::One, false).unwrap().id, "1");
        assert_eq!(queue.next(false, Repeat::One, false).unwrap().id, "2");
        assert_eq!(queue.next(true, Repeat::Off, false).unwrap().id, "3");
        assert_eq!(queue.next(true, Repeat::All, false).unwrap().id, "1");
        assert_eq!(queue.next(true, Repeat::All, false).unwrap().id, "2");
        assert_eq!(queue.previous(&[]).unwrap().id, "1");
        assert_eq!(queue.next(false, Repeat::Off, false).unwrap().id, "2");
    }

    #[test]
    fn qa_repeat_all_keeps_each_copy_of_adjacent_songs() {
        let mut queue = Queue::default();
        queue.enqueue(["1","1","2"].map(track), false);
        for expected in ["1","1","2","1","1","2"] {
            assert_eq!(queue.next(true, Repeat::All, false).unwrap().id, expected);
        }
    }

    #[test]
    fn qa_queue_matches_a_cursor_model() {
        use rand::{Rng, SeedableRng};
        let mut rng = rand::rngs::StdRng::seed_from_u64(1001);
        let mut list = vec!["1"];
        let mut cursor = 0;
        let mut queue = Queue::default();
        queue.start(track("1"));
        for i in 0..10_000 {
            let id = ["1", "2", "3"][rng.random_range(0..3)];
            match rng.random_range(0..7) {
                0 => { list.push(id); queue.enqueue([track(id)], false); }
                1 => { list.insert(cursor+1, id); queue.enqueue([track(id)], true); }
                2 => { cursor = cursor.saturating_sub(1); queue.previous(&[]); }
                3 => { queue.next(true, Repeat::One, false); }
                4 => { list.truncate(cursor+1); queue.upcoming.clear(); }
                _ => {
                    if cursor + 1 < list.len() {
                        cursor += 1;
                        if cursor > HISTORY_LIMIT { list.remove(0); cursor -= 1; }
                    }
                    queue.next(false, Repeat::Off, false);
                }
            }
            assert_eq!(queue.current.as_ref().unwrap().id, list[cursor], "step {i}");
            assert!(queue.history.iter().map(|t| t.id.as_str()).eq(list[..cursor].iter().copied()), "history step {i}");
            assert!(queue.upcoming.iter().map(|t| t.id.as_str()).eq(list[cursor+1..].iter().copied()), "next step {i}");
        }
    }

    #[test]
    fn list_repeat_restores_the_original_prefix_beyond_history_limit() {
        let mut queue = Queue::default();
        queue.start(track("9999"));
        let songs = (1..=800).map(|id| track(&id.to_string())).collect::<Vec<_>>();
        queue.begin_list(songs[..720].to_vec(), songs[720..].to_vec(), true);
        let next = |queue: &mut Queue| queue.next(true, Repeat::All, false).unwrap();
        assert_eq!(next(&mut queue), track("721"));
        queue.enqueue([track("1001")], true);
        assert_eq!(next(&mut queue), track("1001"));
        assert_eq!(next(&mut queue), track("722"));
        assert_eq!(queue.previous(&[]).unwrap(), track("1001"));
        assert_eq!(next(&mut queue), track("722"));
        queue = serde_json::from_slice(&serde_json::to_vec(&queue).unwrap()).unwrap();
        for expected in songs[722..].iter().chain(&songs).chain(&songs) {
            assert_eq!(next(&mut queue), *expected);
        }
        queue.end_list();
        assert!(queue.list.is_none());
    }

    #[test]
    fn artist_blocks_prefer_ids_and_require_complete_credits() {
        let blocked = [BlockedArtist { name: "Sia".into(), id: "77".into() }];
        let mut song = track("1");
        for credit in ["Sia", "Дуэт feat. SIA", "Sia & Гость", "Дуэт, sia"] {
            song.artist = credit.into();
            assert!(song.blocked(&blocked));
        }
        song.artist = "Siam".into();
        assert!(!song.blocked(&blocked));
        song.artist_ids.push("77".into());
        assert!(song.blocked(&blocked));
        song.artist = "Sia".into();
        song.artist_ids[0] = "88".into();
        assert!(!song.blocked(&blocked));
    }

    #[test]
    fn qa_interrupted_write_keeps_last_settings_and_allows_next_save() {
        use std::{io::Write, process::Command};
        const CHILD: &str = "JUNIPER_TEST_INTERRUPTED_WRITE";
        if std::env::var_os(CHILD).is_some() {
            // The parent runs this process in its own empty temporary directory.
            assert!(std::path::Path::new("qa-parent.flag").is_file());
            Settings::persist_settings(std::path::Path::new("./qa-settings.json"), |file| {
                file.write_all(b"{\"volume\":")?;
                file.sync_all()?;
                std::process::exit(73)
            }).unwrap();
            unreachable!();
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("qa-settings.json");
        let mut settings = Settings::default();
        settings.save(&path).unwrap();
        let initial = std::fs::read(&path).unwrap();
        for size in [0, 5, 65_536, 65_537] {
            let failure = Settings::persist_settings(&path, |file| {
                file.write_all(&vec![b'x'; size])?;
                Err(std::io::ErrorKind::StorageFull.into())
            });
            assert!(failure.is_err());
            assert_eq!(std::fs::read(&path).unwrap(), initial);
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        }
        std::fs::write(dir.path().join("qa-parent.flag"), []).unwrap();
        let status = Command::new(std::env::current_exe().unwrap())
            .current_dir(dir.path()).env(CHILD, "1")
            .args(["--exact", "model::tests::qa_interrupted_write_keeps_last_settings_and_allows_next_save"])
            .output().unwrap().status;
        assert_eq!(status.code(), Some(73));
        assert_eq!(std::fs::read(&path).unwrap(), initial);
        assert!(Settings::load_checked(&path).issue.is_none());
        settings.volume = 17.;
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path).volume, 17.);
        dir.close().unwrap();
    }

    #[test]
    #[cfg(windows)]
    fn qa_locked_destination_retains_last_settings_then_recovers() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Мой профиль.json");
        let mut settings = Settings::default();
        settings.save(&path).unwrap();
        let before = std::fs::read(&path).unwrap();
        let locked = std::fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
        settings.volume = 13.;
        assert!(settings.save(&path).is_err());
        drop(locked);
        assert_eq!(std::fs::read(&path).unwrap(), before);
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path).volume, 13.);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn previous_does_not_remove_playback_history() {
        let mut queue = Queue::default();
        queue.start(track("1"));
        queue.log_playback();
        queue.start(track("2"));
        queue.log_playback();
        assert_eq!(queue.previous(&[]).unwrap().id, "1");
        assert_eq!(
            queue
                .recent()
                .map(|track| track.id.as_str())
                .collect::<Vec<_>>(),
            ["2", "1"]
        );
    }

    #[test]
    fn persisted_queue_has_no_playback_state() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let mut settings = Settings::default();
        settings.queue.start(track("42"));
        settings.queue.upcoming.push(track("73"));
        settings.save(&path).unwrap();
        settings.region = "jp".into();
        settings.save(&path).unwrap();
        let restored = Settings::load(&path);
        assert_eq!(restored.queue.current.unwrap().id, "42");
        assert_eq!(restored.queue.upcoming[0].id, "73");
        assert_eq!(restored.region, "jp");
    }

    #[test]
    fn the_language_round_trips_and_old_files_follow_the_system() {
        use crate::i18n::LanguageChoice;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let mut settings = Settings::default();
        assert_eq!(settings.language, LanguageChoice::System);
        settings.language = LanguageChoice::English;
        settings.save(&path).unwrap();
        let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["language"], "English");
        assert_eq!(Settings::load(&path).language, LanguageChoice::English);

        let mut old = saved;
        old.as_object_mut().unwrap().remove("language");
        old["region"] = "de".into();
        std::fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
        let restored = Settings::load(&path);
        assert_eq!((restored.language, restored.region.as_str()), (LanguageChoice::System, "de"));
    }

    #[test]
    fn settings_with_removed_local_favorites_still_load() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let mut saved = serde_json::to_value(Settings::default()).unwrap();
        saved["region"] = "de".into();
        saved["favorites_playlist"] = "p.favorites".into();
        saved["local_favorites"] = serde_json::to_value(vec![track("42")]).unwrap();
        saved["local_artists"] = serde_json::json!([{ "id": "1", "kind": "artists" }]);
        std::fs::write(&path, serde_json::to_vec(&saved).unwrap()).unwrap();
        let restored = Settings::load(&path);
        assert_eq!(restored.region, "de");
        assert_eq!(restored.favorites_playlist, "p.favorites");
        restored.save(&path).unwrap();
        let rewritten: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(rewritten.get("local_favorites").is_none());
        assert!(rewritten.get("local_artists").is_none());
    }

    /// The settings files beside `path` other than `path` itself.
    fn backups(path: &Path) -> Vec<PathBuf> {
        let mut found = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|entry| entry != path)
            .collect::<Vec<_>>();
        found.sort();
        found
    }

    #[test]
    fn a_damaged_file_is_moved_aside_before_defaults_are_saved() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        std::fs::write(&path, br#"{"region": "de", "volume": 40,"#).unwrap();
        let loaded = Settings::load_checked(&path);
        let Some(LoadIssue::Corrupt { backup }) = loaded.issue else {
            panic!("{:?}", loaded.issue);
        };
        let name = backup.file_name().unwrap().to_str().unwrap();
        assert!(name.starts_with("settings.corrupt-") && name.ends_with(".json"), "{name}");
        assert_eq!(std::fs::read(&backup).unwrap(), br#"{"region": "de", "volume": 40,"#);
        assert!(!path.exists(), "nothing is written until the next save");
        assert!(!loaded.settings.read_only);
        assert_eq!(loaded.settings.region, "");

        loaded.settings.save(&path).unwrap();
        assert_eq!(backups(&path), std::slice::from_ref(&backup), "the next save keeps the copy");
        // A second damaged file gets a copy of its own.
        std::fs::write(&path, b"[1, 2").unwrap();
        assert!(matches!(Settings::load_checked(&path).issue, Some(LoadIssue::Corrupt { .. })));
        assert_eq!(backups(&path).len(), 2);
    }

    #[test]
    fn a_value_of_the_wrong_type_counts_as_damage() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        std::fs::write(&path, br#"{"volume": "loud"}"#).unwrap();
        assert!(matches!(Settings::load_checked(&path).issue, Some(LoadIssue::Corrupt { .. })));
        std::fs::write(&path, b"42").unwrap();
        assert!(matches!(Settings::load_checked(&path).issue, Some(LoadIssue::Corrupt { .. })));
    }

    #[test]
    fn an_empty_file_is_kept_aside_like_a_damaged_one() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        std::fs::write(&path, b"").unwrap();
        let loaded = Settings::load_checked(&path);
        assert!(matches!(loaded.issue, Some(LoadIssue::Corrupt { .. })), "{:?}", loaded.issue);
        assert_eq!(loaded.settings.volume, Settings::default().volume);
        assert_eq!(backups(&path).len(), 1);
    }

    #[test]
    fn a_missing_file_is_a_first_run() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let loaded = Settings::load_checked(&path);
        assert_eq!(loaded.issue, None);
        assert!(!loaded.settings.read_only);
        assert!(!path.exists());
    }

    #[test]
    fn a_file_from_a_newer_version_is_never_overwritten() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let mut future = serde_json::to_value(Settings::default()).unwrap();
        future["schema_version"] = (SCHEMA_VERSION + 1).into();
        future["region"] = "jp".into();
        future["a_setting_from_the_future"] = serde_json::json!({ "on": true });
        let written = serde_json::to_vec_pretty(&future).unwrap();
        std::fs::write(&path, &written).unwrap();

        let mut loaded = Settings::load_checked(&path);
        assert_eq!(loaded.issue, Some(LoadIssue::Newer { version: SCHEMA_VERSION + 1 }));
        assert!(loaded.settings.read_only);
        assert_eq!(loaded.settings.region, "jp", "what can be read is used in memory");
        loaded.settings.region = "de".into();
        loaded.settings.save(&path).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), written);

        // Even when this build cannot read its values.
        future["volume"] = "a format from the future".into();
        let written = serde_json::to_vec(&future).unwrap();
        std::fs::write(&path, &written).unwrap();
        let loaded = Settings::load_checked(&path);
        assert!(matches!(loaded.issue, Some(LoadIssue::Newer { .. })), "{:?}", loaded.issue);
        loaded.settings.save(&path).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), written);
        assert!(backups(&path).is_empty());
    }

    #[test]
    fn the_legacy_youtube_key_is_removed_and_the_version_raised() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let mut legacy = serde_json::to_value(Settings::default()).unwrap();
        legacy.as_object_mut().unwrap().remove("schema_version");
        legacy["youtube_key"] = "AIza-not-a-real-key".into();
        legacy["region"] = "de".into();
        std::fs::write(&path, serde_json::to_vec(&legacy).unwrap()).unwrap();

        let loaded = Settings::load_checked(&path);
        assert_eq!(loaded.issue, None);
        assert_eq!(loaded.settings.region, "de");
        assert_eq!(loaded.settings.schema_version, SCHEMA_VERSION);
        let rewritten = std::fs::read_to_string(&path).unwrap();
        assert!(!rewritten.contains("youtube_key") && !rewritten.contains("AIza"), "{rewritten}");
        let rewritten: serde_json::Value = serde_json::from_str(&rewritten).unwrap();
        assert_eq!(rewritten["schema_version"], SCHEMA_VERSION);
        assert_eq!(rewritten["layout_version"], 1, "older builds still see their layout as done");
    }

    #[test]
    fn the_first_layout_migration_runs_once() {
        let mut first = serde_json::to_value(Settings::default()).unwrap();
        let object = first.as_object_mut().unwrap();
        object.remove("schema_version");
        object.remove("layout_version");
        object.insert("collapsed".into(), false.into());
        object.insert("accent".into(), serde_json::json!([178, 218, 119]));
        let mut value = first.clone();
        assert_eq!(migrate(&mut value), Migration { from: 0, rewrite: true });
        let settings: Settings = serde_json::from_value(value).unwrap();
        assert!(settings.collapsed);
        assert_eq!(settings.accent, [23, 156, 255]);

        // Version 1 already had it: an expanded sidebar stays expanded.
        let mut value = first;
        value["layout_version"] = 1.into();
        assert_eq!(migrate(&mut value), Migration { from: 1, rewrite: true });
        let settings: Settings = serde_json::from_value(value.clone()).unwrap();
        assert!(!settings.collapsed);
        assert_eq!(migrate(&mut value), Migration { from: SCHEMA_VERSION, rewrite: false });
    }

    /// Settings saved before the full-screen lyrics had options load with every option on, and
    /// a partial set keeps what it has.
    #[test]
    fn lyric_stage_options_default_for_older_settings() {
        let mut saved = serde_json::to_value(Settings::default()).unwrap();
        saved["extensions"].as_object_mut().unwrap().remove("lyric_stage_options");
        let restored: Settings = serde_json::from_value(saved.clone()).unwrap();
        assert_eq!(restored.extensions.lyric_stage_options, LyricStageSettings::default());
        assert!(restored.extensions.lyric_stage_options.now_playing && restored.extensions.lyric_stage_options.up_next);
        saved["extensions"]["lyric_stage_options"] = serde_json::json!({ "up_next": false, "artwork": "Hidden" });
        let restored: Settings = serde_json::from_value(saved).unwrap();
        let options = restored.extensions.lyric_stage_options;
        assert!(options.now_playing && !options.up_next);
        assert_eq!(options.artwork, LyricStageArtwork::Hidden);
        assert_eq!(options.background, LyricStageBackground::Artwork);
    }

    #[test]
    fn windows_ux_settings_have_safe_defaults_for_older_files() {
        let restored: Settings = serde_json::from_str("{}").unwrap();
        assert!(!restored.minimize_to_tray);
        assert!(!restored.start_minimized_to_tray);
        assert!(!restored.launch_at_startup);
        assert!(restored.pause_on_device_disconnect);

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let settings = Settings {
            minimize_to_tray: true,
            start_minimized_to_tray: true,
            launch_at_startup: true,
            pause_on_device_disconnect: false,
            ..Settings::default()
        };
        settings.save(&path).unwrap();
        let loaded = Settings::load(&path);
        assert!(loaded.minimize_to_tray);
        assert!(loaded.start_minimized_to_tray);
        assert!(loaded.launch_at_startup);
        assert!(!loaded.pause_on_device_disconnect);
    }

    #[test]
    fn lyrics_overlay_settings_default_round_trip_and_clamp() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let mut saved = serde_json::to_value(Settings::default()).unwrap();
        saved.as_object_mut().unwrap().remove("lyrics_overlay");
        std::fs::write(&path, serde_json::to_vec(&saved).unwrap()).unwrap();
        let restored = Settings::load(&path);
        assert_eq!(restored.lyrics_overlay, LyricsOverlaySettings::default());

        let custom = Settings {
            lyrics_overlay: LyricsOverlaySettings {
                enabled: true,
                click_through: true,
                lines: 9,
                secondary_mode: OverlaySecondaryMode::Translation,
                font_size: 99.0,
                opacity: -0.5,
                width: 120.0,
                position: Some([120, 840]),
            },
            ..Settings::default()
        };
        custom.save(&path).unwrap();
        let loaded = Settings::load(&path).lyrics_overlay;
        assert!(loaded.enabled);
        assert!(loaded.click_through);
        assert_eq!(loaded.lines, 2);
        assert_eq!(loaded.secondary_mode, OverlaySecondaryMode::Translation);
        assert_eq!(loaded.font_size, LyricsOverlaySettings::MAX_FONT_SIZE);
        assert_eq!(loaded.opacity, 0.0);
        assert_eq!(loaded.width, LyricsOverlaySettings::MIN_WIDTH);
        assert_eq!(loaded.position, Some([120, 840]));
    }
}

/// Where playback stood in the current track, persisted in its own file beside `settings.json`
/// so normal closes, updates, and forced watchdog restarts all resume at the same second.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaybackPosition {
    pub track_id: String,
    pub position_ms: u64,
    #[serde(default)]
    pub playing: bool,
}

impl PlaybackPosition {
    /// Restoring within the final three seconds of a track would immediately end it.
    const END_MARGIN_MS: u64 = 3_000;

    pub fn path_for(settings: &Path) -> PathBuf {
        settings.with_file_name("position.json")
    }

    pub fn save(&self, settings: &Path) -> Result<(), Box<dyn std::error::Error>> {
        let path = Self::path_for(settings);
        let directory = path.parent().ok_or("unavailable position folder")?;
        std::fs::create_dir_all(directory)?;
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        serde_json::to_writer(file.as_file_mut(), self)?;
        file.persist(&path)?;
        Ok(())
    }

    pub fn clear(settings: &Path) {
        let _ = std::fs::remove_file(Self::path_for(settings));
    }

    /// Loads the saved position for `track_id`, ignoring another track or a position right at the
    /// end of the song.
    pub fn load_for(settings: &Path, track_id: &str, duration_ms: u64) -> Option<Self> {
        let bytes = std::fs::read(Self::path_for(settings)).ok()?;
        let saved = Self::parse(&bytes)?;
        if saved.track_id != track_id {
            return None;
        }
        if duration_ms > 0 && saved.position_ms.saturating_add(Self::END_MARGIN_MS) >= duration_ms {
            return None;
        }
        Some(saved)
    }

    fn parse(bytes: &[u8]) -> Option<Self> {
        if let Ok(saved) = serde_json::from_slice::<Self>(bytes) {
            return Some(saved);
        }
        let (track_id, position_ms): (String, u64) = serde_json::from_slice(bytes).ok()?;
        Some(Self {
            track_id,
            position_ms,
            playing: false,
        })
    }
}

#[cfg(test)]
mod position_tests {
    use super::PlaybackPosition;

    #[test]
    fn playback_position_round_trips_and_filters_mismatched_or_ended_tracks() {
        let dir = tempfile::tempdir().unwrap();
        let settings = dir.path().join("settings.json");

        PlaybackPosition { track_id: "42".into(), position_ms: 30_000, playing: true }
            .save(&settings)
            .unwrap();
        PlaybackPosition { track_id: "42".into(), position_ms: 61_400, playing: true }
            .save(&settings)
            .unwrap();

        let loaded = PlaybackPosition::load_for(&settings, "42", 200_000).unwrap();
        assert_eq!(loaded, PlaybackPosition { track_id: "42".into(), position_ms: 61_400, playing: true });
        assert_eq!(PlaybackPosition::load_for(&settings, "7", 200_000), None);
        assert_eq!(PlaybackPosition::load_for(&settings, "42", 62_000), None);
        // Unknown duration (0) still restores the saved position.
        assert_eq!(PlaybackPosition::load_for(&settings, "42", 0).map(|p| p.position_ms), Some(61_400));

        PlaybackPosition::clear(&settings);
        assert_eq!(PlaybackPosition::load_for(&settings, "42", 200_000), None);
    }

    #[test]
    fn playback_position_accepts_legacy_tuple_format() {
        let dir = tempfile::tempdir().unwrap();
        let settings = dir.path().join("settings.json");
        std::fs::write(PlaybackPosition::path_for(&settings), br#"["42", 45000]"#).unwrap();

        let loaded = PlaybackPosition::load_for(&settings, "42", 180_000).unwrap();
        assert_eq!(loaded, PlaybackPosition { track_id: "42".into(), position_ms: 45_000, playing: false });
    }

    #[test]
    fn crossfade_mode_migrates_legacy_seconds_and_clamps_manual_bounds() {
        use super::{CROSSFADE_MAX, CROSSFADE_MIN, CrossfadeMode, Settings};

        let dir = tempfile::tempdir().unwrap();

        // Legacy settings with crossfade > 0 and no crossfade_mode migrate to Manual.
        let legacy = dir.path().join("legacy.json");
        std::fs::write(&legacy, br#"{"schema_version": 2, "crossfade": 6}"#).unwrap();
        let loaded = Settings::load_checked(&legacy).settings;
        assert_eq!(loaded.crossfade_mode, CrossfadeMode::Manual);
        assert_eq!(loaded.crossfade, 6);

        // Out-of-range manual crossfade is clamped to [2, 12].
        let clamped = dir.path().join("clamped.json");
        std::fs::write(&clamped, br#"{"schema_version": 2, "crossfade_mode": "manual", "crossfade": 99}"#).unwrap();
        let loaded = Settings::load_checked(&clamped).settings;
        assert_eq!(loaded.crossfade_mode, CrossfadeMode::Manual);
        assert_eq!(loaded.crossfade, CROSSFADE_MAX);

        let low = dir.path().join("low.json");
        std::fs::write(&low, br#"{"schema_version": 2, "crossfade_mode": "manual", "crossfade": 1}"#).unwrap();
        let loaded = Settings::load_checked(&low).settings;
        assert_eq!(loaded.crossfade_mode, CrossfadeMode::Manual);
        assert_eq!(loaded.crossfade, CROSSFADE_MIN);

        // Explicit auto mode is preserved cleanly.
        let auto = dir.path().join("auto.json");
        std::fs::write(&auto, br#"{"schema_version": 2, "crossfade_mode": "auto", "crossfade": 0}"#).unwrap();
        let loaded = Settings::load_checked(&auto).settings;
        assert_eq!(loaded.crossfade_mode, CrossfadeMode::Auto);
        std::fs::write(&auto, br#"{"crossfade_mode":"off","crossfade":8}"#).unwrap();
        let off = Settings::load(&auto);
        assert_eq!(off.crossfade_mode, CrossfadeMode::Off);
        assert_eq!(off.crossfade, 0);
    }
}

#[test]
fn album_order_requires_a_release_and_ordered_entries() {
    let a = Track { release_id:"r".into(), disc_number:1, track_number:1, ..Default::default() };
    let mut b = Track { track_number:2, ..a.clone() };
    let q = Queue { current:Some(a), ..Default::default() };
    assert_eq!(q.preserve_join(&b,false),"album");
    assert_eq!(q.preserve_join(&b,true),"");
    b.queued_by_user=true;
    assert_eq!(q.preserve_join(&b,false),"");
    b.queued_by_user=false;
    b.release_id="different".into();
    assert_eq!(q.preserve_join(&b,false),"");
}
