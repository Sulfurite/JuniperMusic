//! Metadata index for encrypted offline-cached tracks («Загруженные»).

use crate::model::{Quality, Track, app_data};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Cache limit presets offered in Settings → Playback, in MiB (`0` = unlimited).
pub const CACHE_LIMIT_CHOICES_MB: [u64; 6] = [1024, 2048, 4096, 8192, 16384, 0];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfflineTrackRecord {
    pub track: Track,
    pub quality: Quality,
    pub bytes: u64,
    pub downloaded_at: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct OfflineIndex {
    pub entries: Vec<OfflineTrackRecord>,
}

/// One writer per player. Disk operations run on the blocking pool, which
/// can start jobs out of order. An older job must never undo a later clear.
#[derive(Default)]
pub struct IndexWriter {
    next: u64,
    written: std::sync::Arc<std::sync::Mutex<u64>>,
}

impl IndexWriter {
    pub fn job(&mut self, snapshot: OfflineIndex, path: PathBuf) -> impl FnOnce() + Send + 'static {
        self.next += 1;
        let revision = self.next;
        let written = self.written.clone();
        move || {
            let mut last = written.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if revision > *last {
                *last = revision;
                if snapshot.save(&path).is_err() {
                    crate::journal::warn("offline", "could not save download index");
                }
            }
        }
    }
}

impl OfflineIndex {
    pub fn default_path() -> PathBuf {
        app_data().join("offline-index.json")
    }

    pub fn load(path: &Path) -> Self {
        let Ok(raw) = std::fs::read(path) else {
            return Self::default();
        };
        serde_json::from_slice(&raw).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap_or_else(|| Path::new(".")))?;
        serde_json::to_writer_pretty(tmp.as_file_mut(), self)
            .map_err(std::io::Error::other)?;
        tmp.as_file().sync_all()?;
        tmp.persist(path).map_err(|e| e.error)?;
        Ok(())
    }

    pub fn contains(&self, track_id: &str) -> bool {
        !track_id.is_empty() && self.entries.iter().any(|e| e.track.id == track_id)
    }

    pub fn upsert(&mut self, record: OfflineTrackRecord) {
        self.entries.retain(|e| e.track.id != record.track.id);
        self.entries.insert(0, record);
    }

    pub fn remove(&mut self, track_id: &str) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| e.track.id != track_id);
        self.entries.len() != before
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn total_bytes(&self) -> u64 {
        self.entries.iter().fold(0_u64, |sum, e| sum.saturating_add(e.bytes))
    }

    pub fn tracks(&self) -> Vec<Track> {
        self.entries.iter().map(|e| e.track.clone()).collect()
    }

    /// Reconciles the metadata index with the track IDs actually present in native-core's cache.
    pub fn retain_present(&mut self, present_ids: &[String]) -> bool {
        let before = self.entries.len();
        let present: std::collections::HashSet<_> = present_ids.iter().map(String::as_str).collect();
        self.entries.retain(|entry| present.contains(entry.track.id.as_str()));
        self.entries.len() != before
    }

    /// Evicts oldest entries when total bytes exceed `limit_mb * 1024 * 1024` (`0` = unlimited).
    pub fn enforce_limit_mb(&mut self, limit_mb: u64) -> Vec<String> {
        if limit_mb == 0 {
            return Vec::new();
        }
        let max_bytes = u128::from(limit_mb) * 1024 * 1024;
        let mut total: u128 = self.entries.iter().map(|entry| u128::from(entry.bytes)).sum();
        let mut evicted = Vec::new();
        while total > max_bytes {
            let Some(oldest) = self.entries.pop() else {
                break;
            };
            total -= u128::from(oldest.bytes);
            evicted.push(oldest.track.id);
        }
        evicted
    }
}

/// Human-readable byte count localized for RU/EN (`0 МБ`, `12.4 МБ`, `1.2 ГБ`).
pub fn format_bytes(bytes: u64) -> String {
    use crate::i18n::tf;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * MIB;
    if bytes == 0 {
        return tf("{} МБ", &[&"0"]);
    }
    let f = bytes as f64;
    if f >= GIB {
        let val = format!("{:.1}", f / GIB);
        tf("{} ГБ", &[&val])
    } else {
        let val = format!("{:.1}", (f / MIB).max(0.1));
        tf("{} МБ", &[&val])
    }
}

pub fn format_limit_label(limit_mb: u64) -> String {
    use crate::i18n::{t, tf};
    if limit_mb == 0 {
        return t("Без лимита").to_owned();
    }
    let gb = limit_mb / 1024;
    tf("{} ГБ", &[&gb])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(id: &str, bytes: u64, at: i64) -> OfflineTrackRecord {
        OfflineTrackRecord {
            track: Track {
                id: id.into(),
                store: "us".into(),
                title: format!("Track {id}"),
                artist: "Artist".into(),
                duration: 180_000,
                ..Track::default()
            },
            quality: Quality::Lossless,
            bytes,
            downloaded_at: at,
        }
    }

    #[test]
    fn a_late_index_write_cannot_undo_a_clear_or_a_redownload() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("offline-index.json");
        let mut writer = IndexWriter::default();
        let old = writer.job(OfflineIndex { entries: vec![sample("1", 42, 1)] }, path.clone());
        let clear = writer.job(OfflineIndex::default(), path.clone());
        let latest = writer.job(OfflineIndex { entries: vec![sample("1", 64, 2)] }, path.clone());
        latest();
        clear();
        old();
        assert_eq!(OfflineIndex::load(&path).entries, [sample("1", 64, 2)]);
    }

    #[test]
    fn reconciling_offline_ids_keeps_local_order_and_ignores_duplicate_ids() {
        let mut index = OfflineIndex { entries: vec![sample("3", 3, 3), sample("1", 1, 1), sample("2", 2, 2)] };
        let present = ["2".to_owned(), "3".to_owned(), "3".to_owned(), "5".to_owned()];
        assert!(index.retain_present(&present));
        assert_eq!(index.entries, [sample("3", 3, 3), sample("2", 2, 2)]);
        assert!(!index.retain_present(&present));
        assert!(index.retain_present(&[]));
        assert!(index.entries.is_empty());
    }

    #[test]
    fn oversized_metadata_does_not_wrap_or_disable_eviction() {
        let mut idx = OfflineIndex::default();
        idx.upsert(sample("1", u64::MAX, 1));
        idx.upsert(sample("2", 10, 2));
        assert_eq!(idx.total_bytes(), u64::MAX);
        assert_eq!(idx.enforce_limit_mb(1), ["1"]);
        assert_eq!(idx.total_bytes(), 10);
    }

    #[test]
    fn offline_index_persists_and_enforces_limit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("offline-index.json");
        let mut idx = OfflineIndex::default();
        idx.upsert(sample("1", 600 * 1024 * 1024, 100));
        idx.upsert(sample("2", 600 * 1024 * 1024, 200));
        assert!(idx.contains("1"));
        assert_eq!(idx.total_bytes(), 1200 * 1024 * 1024);

        let evicted = idx.enforce_limit_mb(1024);
        assert_eq!(evicted, ["1"]);
        assert!(!idx.contains("1"));
        assert!(idx.contains("2"));

        idx.save(&path).unwrap();
        let reloaded = OfflineIndex::load(&path);
        assert_eq!(reloaded.entries.len(), 1);
        assert_eq!(reloaded.entries[0].track.id, "2");
    }
}
