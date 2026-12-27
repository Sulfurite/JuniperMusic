//! The primary artist of the current song, as Apple Music lists them. A credit string alone
//! cannot tell «A, B & C» from a single artist whose name contains a comma or ampersand, like
//! «Black Country, New Road» or «Simon & Garfunkel».

use crate::{engine::Command, model::Track};
use std::{
    collections::{HashMap, VecDeque},
    time::{Duration, Instant},
};

/// Maximum cached track-to-main-artist entries held in memory for a session.
const CACHE_MAX: usize = 512;
/// Safety net well past the engine's 5 s lookup timeout so a lost reply can never stall plugins.
const PENDING_TIMEOUT: Duration = Duration::from_secs(10);

/// Whether `track` is an Apple Music catalog song (numeric Adam ID).
pub(super) fn is_catalog_song(track: &Track) -> bool {
    !track.id.is_empty() && track.id.bytes().all(|byte| byte.is_ascii_digit())
}

#[derive(Default)]
pub(super) struct Cache {
    known: HashMap<String, Option<String>>,
    order: VecDeque<String>,
    pending: HashMap<String, Instant>,
}

impl Cache {
    /// Cached primary artist of `track`, without triggering a network lookup.
    pub(super) fn cached(&self, track: &Track) -> Option<&str> {
        if !is_catalog_song(track) {
            return None;
        }
        self.known.get(&track.id).and_then(|name| name.as_deref())
    }

    /// Returns `None` while Apple Music is being asked, `Some(None)` when the primary artist
    /// cannot be determined, or `Some(Some(name))` once resolved.
    pub(super) fn lookup(
        &mut self,
        track: &Track,
        can_fetch: bool,
        send: impl FnOnce(Command),
    ) -> Option<Option<String>> {
        if !is_catalog_song(track) {
            return Some(None);
        }
        if let Some(name) = self.known.get(&track.id) {
            return Some(name.clone());
        }
        if !can_fetch {
            return Some(None);
        }
        if let Some(started) = self.pending.get(&track.id) {
            if started.elapsed() < PENDING_TIMEOUT {
                return None;
            }
            self.pending.remove(&track.id);
            self.insert(track.id.clone(), None);
            return Some(None);
        }
        self.pending.insert(track.id.clone(), Instant::now());
        send(Command::MainArtist(track.clone()));
        None
    }

    /// Records the answer to `Command::MainArtist` (`Event::MainArtist`).
    pub(super) fn receive(&mut self, id: String, name: Option<String>) {
        self.pending.remove(&id);
        let name = name.map(|name| name.trim().to_owned()).filter(|name| !name.is_empty());
        self.insert(id, name);
    }

    fn insert(&mut self, id: String, name: Option<String>) {
        if !self.known.contains_key(&id) {
            if self.order.len() >= CACHE_MAX
                && let Some(oldest) = self.order.pop_front()
            {
                self.known.remove(&oldest);
            }
            self.order.push_back(id.clone());
        }
        self.known.insert(id, name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: &str) -> Track {
        Track { id: id.into(), store: "us".into(), artist: "Black Country, New Road".into(), ..Track::default() }
    }

    #[test]
    fn non_catalog_tracks_resolve_immediately_without_requests() {
        let mut cache = Cache::default();
        let mut sent = 0;
        for id in ["", "i.vMX3", "pl.u-123"] {
            assert_eq!(cache.lookup(&track(id), true, |_| sent += 1), Some(None));
            assert_eq!(cache.cached(&track(id)), None);
        }
        assert_eq!(sent, 0);
    }

    #[test]
    fn lookup_waits_deduplicates_caches_and_handles_missing_catalog() {
        let mut cache = Cache::default();
        let song = track("1440857781");
        let mut sent = 0;

        // Without catalog, resolves immediately without caching a negative result.
        assert_eq!(cache.lookup(&song, false, |_| sent += 1), Some(None));
        assert_eq!(sent, 0);

        // Once catalog is available, sends a single Command::MainArtist and waits.
        assert_eq!(cache.lookup(&song, true, |_| sent += 1), None);
        assert_eq!(cache.lookup(&song, true, |_| sent += 1), None);
        assert_eq!(sent, 1);

        // Receiving the response resolves and caches the value.
        cache.receive(song.id.clone(), Some("  Black Country, New Road  ".into()));
        assert_eq!(cache.cached(&song), Some("Black Country, New Road"));
        assert_eq!(cache.lookup(&song, true, |_| sent += 1), Some(Some("Black Country, New Road".into())));
        assert_eq!(sent, 1);

        // Negative or whitespace-only responses still settle the cache so lookups do not loop.
        let miss = track("2000000002");
        assert_eq!(cache.lookup(&miss, true, |_| sent += 1), None);
        cache.receive(miss.id.clone(), Some("   ".into()));
        assert_eq!(cache.cached(&miss), None);
        assert_eq!(cache.lookup(&miss, true, |_| sent += 1), Some(None));
        assert_eq!(sent, 2);
    }

    #[test]
    fn stale_pending_entry_settles_and_cache_evicts_oldest() {
        let mut cache = Cache::default();
        let stuck = track("3000000003");
        cache.pending.insert(stuck.id.clone(), Instant::now() - PENDING_TIMEOUT - Duration::from_secs(1));
        let mut sent = 0;
        assert_eq!(cache.lookup(&stuck, true, |_| sent += 1), Some(None));
        assert_eq!(sent, 0);
        assert!(!cache.pending.contains_key(&stuck.id));

        for index in 0..=CACHE_MAX {
            cache.receive(format!("{}", 4000000000u64 + index as u64), Some(format!("Artist {index}")));
        }
        assert_eq!(cache.known.len(), CACHE_MAX);
        assert_eq!(cache.cached(&track("4000000000")), None);
        assert_eq!(cache.cached(&track(&format!("{}", 4000000000u64 + CACHE_MAX as u64))), Some("Artist 512"));
    }
}
