//! Smart Shuffle (Shuffle+) and playlist duplicate detection.

use crate::model::Track;
use rand::Rng;
use std::collections::HashMap;
#[cfg(test)]
use std::collections::HashSet;

/// How many of the most recently played tracks are pushed back during Smart Shuffle.
pub const RECENT_PENALTY_WINDOW: usize = 20;

/// Extracts a normalized primary artist key for artist-separation checks.
/// Returns an empty string when the track has no artist name so unknown tracks
/// do not falsely collide with each other.
pub fn primary_artist(artist: &str) -> String {
    let lower = artist.trim().to_lowercase();
    if lower.is_empty() {
        return String::new();
    }
    let mut head = lower.as_str();
    for sep in [
        " feat. ",
        " feat ",
        " ft. ",
        " ft ",
        " featuring ",
        " & ",
        ", ",
        " x ",
        " × ",
        "; ",
    ] {
        if let Some((before, _)) = head.split_once(sep)
            && !before.trim().is_empty()
        {
            head = before;
        }
    }
    normalize_text(head)
}

/// Normalizes a song title for duplicate matching: lowercased, remaster suffixes
/// removed, and trivial punctuation/whitespace differences ignored.
pub fn normalize_title(raw: &str) -> String {
    let mut s = raw.trim().to_lowercase();
    loop {
        let stripped = strip_trailing_remaster(&s);
        if stripped.len() == s.len() {
            break;
        }
        s = stripped.trim().to_owned();
    }
    normalize_text(&s)
}

/// Normalizes an artist string for duplicate matching.
pub fn normalize_artist(raw: &str) -> String {
    normalize_text(&raw.trim().to_lowercase())
}

fn strip_trailing_remaster(s: &str) -> &str {
    let trimmed = s.trim_end();
    // Trailing parenthetical or bracketed remaster tag: "(Remastered 2011)", "[2009 Remaster]".
    for (open, close) in [('(', ')'), ('[', ']')] {
        if let Some(inner_end) = trimmed.strip_suffix(close)
            && let Some(pos) = inner_end.rfind(open)
        {
            let inside = &inner_end[pos + open.len_utf8()..];
            if is_remaster_tag(inside) && !inner_end[..pos].trim().is_empty() {
                return inner_end[..pos].trim_end();
            }
        }
    }
    // Trailing dash remaster tag: " - 2011 Remaster", " — Remastered".
    for sep in [" - ", " – ", " — "] {
        if let Some((before, after)) = trimmed.rsplit_once(sep)
            && is_remaster_tag(after)
            && !before.trim().is_empty()
        {
            return before.trim_end();
        }
    }
    trimmed
}

fn is_remaster_tag(text: &str) -> bool {
    let lower = text.trim().to_lowercase();
    lower.contains("remaster") || lower == "album version" || lower == "single version"
}

fn normalize_text(lower: &str) -> String {
    let mut out = String::with_capacity(lower.len());
    let mut prev_space = true;
    for ch in lower.chars() {
        // Ignore apostrophes inside contractions ("don't" == "dont").
        if matches!(ch, '\'' | '’' | '`') {
            continue;
        }
        if ch.is_alphanumeric() {
            out.push(ch);
            prev_space = false;
        } else if !prev_space {
            out.push(' ');
            prev_space = true;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum TrackIdentity {
    Id(String, String),
    TitleArtist(String, String),
}

fn track_identity(track: &Track) -> Option<TrackIdentity> {
    if !track.id.is_empty() {
        Some(TrackIdentity::Id(track.store.clone(), track.id.clone()))
    } else {
        let title = normalize_title(&track.title);
        let artist = normalize_artist(&track.artist);
        if title.is_empty() && artist.is_empty() {
            None
        } else {
            Some(TrackIdentity::TitleArtist(title, artist))
        }
    }
}

struct ShuffleEntry {
    track: Track,
    /// `0` means unknown/empty artist (never considered a collision).
    artist_id: usize,
    /// `None` for fresh tracks; `Some(age)` where `1` is the most recently played
    /// and `RECENT_PENALTY_WINDOW` is the oldest within the penalty window.
    recency_weight: Option<u32>,
}

/// Smart Shuffle (Shuffle+):
/// 1. Pushes tracks heard in the last ~20 entries of `recent` (oldest-first) later in the queue.
/// 2. Avoids placing two tracks by the same primary artist consecutively (including matching
///    `current`'s primary artist at index 0) whenever remaining unplaced tracks contain another artist.
/// 3. Preserves genuine randomness among equally valid candidates.
pub fn smart_shuffle<R: Rng + ?Sized>(
    upcoming: &mut [Track],
    current: Option<&Track>,
    recent: &[Track],
    rng: &mut R,
) {
    let n = upcoming.len();
    if n <= 1 {
        return;
    }

    // Build recency map from the most recent `RECENT_PENALTY_WINDOW` tracks.
    // Higher weight = played longer ago (so preferred earlier among stale tracks).
    let mut recent_weight: HashMap<TrackIdentity, u32> = HashMap::new();
    for (distance_from_newest, track) in recent.iter().rev().take(RECENT_PENALTY_WINDOW).enumerate()
    {
        if let Some(id) = track_identity(track) {
            let weight = (distance_from_newest as u32) + 1;
            recent_weight.entry(id).or_insert(weight);
        }
    }

    // Intern non-empty primary artists to compact integer IDs (1..=K); 0 = unknown/empty.
    let mut artist_ids: HashMap<String, usize> = HashMap::new();
    let mut intern = |artist: &str| -> usize {
        let key = primary_artist(artist);
        if key.is_empty() {
            return 0;
        }
        let next = artist_ids.len() + 1;
        *artist_ids.entry(key).or_insert(next)
    };

    let mut prev_artist = current.map_or(0, |track| intern(&track.artist));

    let mut fresh: Vec<ShuffleEntry> = Vec::with_capacity(n);
    let mut stale: Vec<ShuffleEntry> = Vec::new();
    let mut artist_counts: Vec<usize> = vec![0; prev_artist + 1];

    for track in upcoming.iter().cloned() {
        let artist_id = intern(&track.artist);
        if artist_id >= artist_counts.len() {
            artist_counts.resize(artist_id + 1, 0);
        }
        if artist_id != 0 {
            artist_counts[artist_id] += 1;
        }
        let recency_weight = track_identity(&track).and_then(|id| recent_weight.get(&id).copied());
        let entry = ShuffleEntry {
            track,
            artist_id,
            recency_weight,
        };
        if entry.recency_weight.is_some() {
            stale.push(entry);
        } else {
            fresh.push(entry);
        }
    }

    let mut result: Vec<Track> = Vec::with_capacity(n);
    for step in 0..n {
        let rem = n - step;

        // Lookahead: if one non-empty artist != prev_artist now holds > half of the remaining
        // slots (count * 2 >= rem + 1), we must place one of its tracks now so we are not
        // forced into consecutive tracks by that artist at the tail.
        let forced_artist = artist_counts
            .iter()
            .enumerate()
            .skip(1)
            .find_map(|(id, &count)| (id != prev_artist && count * 2 >= rem + 1).then_some(id));

        let chosen = if let Some(forced) = forced_artist {
            pick_uniform(&mut fresh, |e| e.artist_id == forced, rng)
                .or_else(|| pick_weighted(&mut stale, |e| e.artist_id == forced, rng))
        } else {
            let diff = |e: &ShuffleEntry| prev_artist == 0 || e.artist_id == 0 || e.artist_id != prev_artist;
            pick_uniform(&mut fresh, diff, rng)
                .or_else(|| pick_weighted(&mut stale, diff, rng))
                .or_else(|| pick_uniform(&mut fresh, |_| true, rng))
                .or_else(|| pick_weighted(&mut stale, |_| true, rng))
        };

        let entry = chosen.expect("remaining count matches fresh + stale");
        if entry.artist_id != 0 {
            artist_counts[entry.artist_id] -= 1;
        }
        prev_artist = entry.artist_id;
        result.push(entry.track);
    }

    upcoming.clone_from_slice(&result);
}

fn pick_uniform<R: Rng + ?Sized>(
    pool: &mut Vec<ShuffleEntry>,
    predicate: impl Fn(&ShuffleEntry) -> bool,
    rng: &mut R,
) -> Option<ShuffleEntry> {
    if pool.is_empty() {
        return None;
    }
    // Exact uniform fast path via rejection sampling.
    for _ in 0..8 {
        let idx = rng.random_range(0..pool.len());
        if predicate(&pool[idx]) {
            return Some(pool.swap_remove(idx));
        }
    }
    let eligible: Vec<usize> = pool
        .iter()
        .enumerate()
        .filter_map(|(idx, entry)| predicate(entry).then_some(idx))
        .collect();
    if eligible.is_empty() {
        None
    } else {
        let idx = eligible[rng.random_range(0..eligible.len())];
        Some(pool.swap_remove(idx))
    }
}

fn pick_weighted<R: Rng + ?Sized>(
    pool: &mut Vec<ShuffleEntry>,
    predicate: impl Fn(&ShuffleEntry) -> bool,
    rng: &mut R,
) -> Option<ShuffleEntry> {
    if pool.is_empty() {
        return None;
    }
    let mut total: u64 = 0;
    let mut eligible: Vec<(usize, u64)> = Vec::new();
    for (idx, entry) in pool.iter().enumerate() {
        if predicate(entry) {
            let weight = u64::from(entry.recency_weight.unwrap_or(1));
            total += weight;
            eligible.push((idx, weight));
        }
    }
    if eligible.is_empty() {
        return None;
    }
    let mut target = rng.random_range(0..total);
    for (idx, weight) in eligible {
        if target < weight {
            return Some(pool.swap_remove(idx));
        }
        target -= weight;
    }
    unreachable!()
}

/// Why two tracks in a playlist were flagged as duplicates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DuplicateReason {
    /// Same storefront and Apple Music track ID.
    ExactId,
    /// Same normalized title and artist (ignoring case, punctuation, and remaster tags).
    SameSong,
}

/// One duplicate occurrence that would be removed while keeping the first copy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DuplicateEntry {
    pub index: usize,
    pub track: Track,
    pub reason: DuplicateReason,
}

/// A kept original track together with all of its duplicate occurrences in the playlist.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DuplicateGroup {
    pub original_index: usize,
    pub original: Track,
    pub duplicates: Vec<DuplicateEntry>,
}

/// Result of scanning a playlist for duplicate songs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DuplicateReport {
    pub groups: Vec<DuplicateGroup>,
    pub remove_indices: Vec<usize>,
    pub kept_order: Vec<usize>,
}

impl DuplicateReport {
    pub fn duplicate_count(&self) -> usize {
        self.remove_indices.len()
    }

    pub fn is_empty(&self) -> bool {
        self.remove_indices.is_empty()
    }
}

/// Scans `tracks` for duplicates, keeping the first occurrence of each song in original order.
pub fn find_duplicates(tracks: &[Track]) -> DuplicateReport {
    let mut by_id: HashMap<(String, String), usize> = HashMap::new();
    let mut by_norm: HashMap<(String, String), usize> = HashMap::new();
    let mut grouped: HashMap<usize, Vec<DuplicateEntry>> = HashMap::new();
    let mut remove_indices = Vec::new();
    let mut kept_order = Vec::with_capacity(tracks.len());

    for (index, track) in tracks.iter().enumerate() {
        let id_key = (!track.id.is_empty()).then(|| (track.store.clone(), track.id.clone()));
        let norm_title = normalize_title(&track.title);
        let norm_artist = normalize_artist(&track.artist);
        let norm_key =
            (!norm_title.is_empty() && !norm_artist.is_empty()).then_some((norm_title, norm_artist));

        let matched = id_key
            .as_ref()
            .and_then(|key| by_id.get(key).copied().map(|orig| (orig, DuplicateReason::ExactId)))
            .or_else(|| {
                norm_key.as_ref().and_then(|key| {
                    by_norm
                        .get(key)
                        .copied()
                        .map(|orig| (orig, DuplicateReason::SameSong))
                })
            });

        if let Some((original_index, reason)) = matched {
            if let Some(key) = id_key {
                by_id.entry(key).or_insert(original_index);
            }
            if let Some(key) = norm_key {
                by_norm.entry(key).or_insert(original_index);
            }
            grouped.entry(original_index).or_default().push(DuplicateEntry {
                index,
                track: track.clone(),
                reason,
            });
            remove_indices.push(index);
        } else {
            if let Some(key) = id_key {
                by_id.insert(key, index);
            }
            if let Some(key) = norm_key {
                by_norm.insert(key, index);
            }
            kept_order.push(index);
        }
    }

    let mut original_indices: Vec<usize> = grouped.keys().copied().collect();
    original_indices.sort_unstable();
    let groups = original_indices
        .into_iter()
        .map(|original_index| DuplicateGroup {
            original_index,
            original: tracks[original_index].clone(),
            duplicates: grouped.remove(&original_index).unwrap_or_default(),
        })
        .collect();

    DuplicateReport {
        groups,
        remove_indices,
        kept_order,
    }
}

/// Checks whether a set of unique track IDs is preserved (helper used in tests).
#[cfg(test)]
fn track_id_set(tracks: &[Track]) -> HashSet<String> {
    tracks.iter().map(|t| t.id.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::{SeedableRng, rngs::StdRng};

    fn make_track(id: &str, title: &str, artist: &str) -> Track {
        Track {
            id: id.to_owned(),
            store: "us".to_owned(),
            title: title.to_owned(),
            artist: artist.to_owned(),
            duration: 180_000,
            ..Track::default()
        }
    }

    #[test]
    fn smart_shuffle_avoids_adjacent_same_artist_when_avoidable() {
        let mut tracks = vec![
            make_track("1", "A1", "Alpha"),
            make_track("2", "A2", "Alpha"),
            make_track("3", "A3", "Alpha"),
            make_track("4", "A4", "Alpha"),
            make_track("5", "B1", "Beta"),
            make_track("6", "B2", "Beta"),
            make_track("7", "C1", "Gamma"),
            make_track("8", "D1", "Delta"),
        ];
        let original_ids = track_id_set(&tracks);

        for seed in 0..32u64 {
            let mut rng = StdRng::seed_from_u64(seed);
            smart_shuffle(&mut tracks, None, &[], &mut rng);
            assert_eq!(track_id_set(&tracks), original_ids);
            for pair in tracks.windows(2) {
                assert_ne!(
                    primary_artist(&pair[0].artist),
                    primary_artist(&pair[1].artist),
                    "adjacent same artist on seed {seed}: {:?}",
                    tracks.iter().map(|t| &t.artist).collect::<Vec<_>>()
                );
            }
        }
    }

    #[test]
    fn smart_shuffle_avoids_current_artist_at_index_zero() {
        let current = make_track("0", "Now", "Daft Punk");
        let base = vec![
            make_track("1", "DP 1", "Daft Punk"),
            make_track("2", "DP 2", "Daft Punk feat. Pharrell"),
            make_track("3", "Other 1", "Justice"),
            make_track("4", "Other 2", "Air"),
            make_track("5", "Other 3", "Phoenix"),
        ];
        for seed in 0..32u64 {
            let mut tracks = base.clone();
            let mut rng = StdRng::seed_from_u64(seed);
            smart_shuffle(&mut tracks, Some(&current), &[], &mut rng);
            assert_ne!(
                primary_artist(&tracks[0].artist),
                primary_artist(&current.artist),
                "index 0 matched current artist on seed {seed}"
            );
            for pair in tracks.windows(2) {
                assert_ne!(
                    primary_artist(&pair[0].artist),
                    primary_artist(&pair[1].artist),
                    "adjacent same artist on seed {seed}"
                );
            }
        }
    }

    #[test]
    fn smart_shuffle_pushes_recently_played_tracks_later() {
        let recent = vec![
            make_track("r1", "Recent 1", "Artist R1"),
            make_track("r2", "Recent 2", "Artist R2"),
            make_track("r3", "Recent 3", "Artist R3"),
        ];
        let mut upcoming = vec![
            make_track("r1", "Recent 1", "Artist R1"),
            make_track("r2", "Recent 2", "Artist R2"),
            make_track("r3", "Recent 3", "Artist R3"),
            make_track("f1", "Fresh 1", "Artist F1"),
            make_track("f2", "Fresh 2", "Artist F2"),
            make_track("f3", "Fresh 3", "Artist F3"),
            make_track("f4", "Fresh 4", "Artist F4"),
            make_track("f5", "Fresh 5", "Artist F5"),
        ];
        for seed in 0..16u64 {
            let mut list = upcoming.clone();
            let mut rng = StdRng::seed_from_u64(seed);
            smart_shuffle(&mut list, None, &recent, &mut rng);
            // All 5 fresh tracks have distinct artists, so all 5 should precede the 3 recent ones.
            for track in &list[..5] {
                assert!(
                    track.id.starts_with('f'),
                    "expected fresh track in first 5 on seed {seed}, got {}",
                    track.id
                );
            }
            for track in &list[5..] {
                assert!(
                    track.id.starts_with('r'),
                    "expected recent track in tail on seed {seed}, got {}",
                    track.id
                );
            }
        }
        // Only the last RECENT_PENALTY_WINDOW entries count as recent.
        let mut long_recent: Vec<Track> = (0..25)
            .map(|i| make_track(&format!("old{i}"), &format!("Old {i}"), &format!("A{i}")))
            .collect();
        // old0 is outside the 20-track window; old24 is the most recent.
        upcoming = vec![
            long_recent[0].clone(),
            long_recent[24].clone(),
            make_track("f1", "Fresh 1", "B1"),
        ];
        let mut rng = StdRng::seed_from_u64(7);
        smart_shuffle(&mut upcoming, None, &long_recent, &mut rng);
        assert_eq!(
            upcoming.last().unwrap().id,
            "old24",
            "most recent track stays at the end while track outside window is treated as fresh"
        );
        long_recent.clear();
    }

    #[test]
    fn smart_shuffle_is_randomized_and_handles_edge_cases() {
        // 0, 1, 2 tracks.
        let mut rng = StdRng::seed_from_u64(42);
        let mut empty: Vec<Track> = vec![];
        smart_shuffle(&mut empty, None, &[], &mut rng);
        assert!(empty.is_empty());

        let mut single = vec![make_track("1", "Solo", "Solo Artist")];
        smart_shuffle(&mut single, Some(&make_track("0", "Prev", "Solo Artist")), &[], &mut rng);
        assert_eq!(single.len(), 1);
        assert_eq!(single[0].id, "1");

        let mut pair = vec![
            make_track("1", "Same", "Alpha"),
            make_track("2", "Other", "Beta"),
        ];
        smart_shuffle(&mut pair, Some(&make_track("0", "Now", "Alpha")), &[], &mut rng);
        assert_eq!(pair[0].id, "2");
        assert_eq!(pair[1].id, "1");

        // All same artist should still permute without panicking.
        let mut same_artist: Vec<Track> = (1..=6)
            .map(|i| make_track(&i.to_string(), &format!("Track {i}"), "Same Artist"))
            .collect();
        let ids_before = track_id_set(&same_artist);
        smart_shuffle(&mut same_artist, None, &[], &mut rng);
        assert_eq!(track_id_set(&same_artist), ids_before);

        // Empty artist names should never panic or deadlock.
        let mut no_artists = vec![
            make_track("1", "Untitled 1", ""),
            make_track("2", "Untitled 2", "   "),
            make_track("3", "Known", "Artist"),
            make_track("4", "Untitled 3", ""),
        ];
        smart_shuffle(&mut no_artists, Some(&make_track("0", "Now", "")), &[], &mut rng);
        assert_eq!(no_artists.len(), 4);

        // Verify genuine randomness across different seeds.
        let base: Vec<Track> = (1..=8)
            .map(|i| make_track(&i.to_string(), &format!("T{i}"), &format!("Artist {i}")))
            .collect();
        let mut orders = HashSet::new();
        for seed in 0..10u64 {
            let mut copy = base.clone();
            let mut r = StdRng::seed_from_u64(seed);
            smart_shuffle(&mut copy, None, &[], &mut r);
            orders.insert(copy.into_iter().map(|t| t.id).collect::<Vec<_>>());
        }
        assert!(orders.len() > 5, "expected varied random orders, got {}", orders.len());
    }

    #[test]
    fn find_duplicates_detects_exact_id_and_remaster_or_case_variants() {
        let tracks = vec![
            make_track("10", "Bohemian Rhapsody", "Queen"),
            make_track("20", "Dreams", "Fleetwood Mac"),
            make_track("10", "Bohemian Rhapsody", "Queen"),
            make_track("99", "Bohemian Rhapsody (Remastered 2011)", "queen"),
            make_track("21", "Dreams - 2004 Remaster", "Fleetwood  Mac!"),
            make_track("30", "Dreams (Live)", "Fleetwood Mac"),
            make_track("40", "Don't Stop Me Now", "Queen"),
            make_track("41", "Dont Stop Me Now [Remastered]", "Queen"),
        ];

        let report = find_duplicates(&tracks);
        assert_eq!(report.kept_order, vec![0, 1, 5, 6]);
        assert_eq!(report.remove_indices, vec![2, 3, 4, 7]);
        assert_eq!(report.duplicate_count(), 4);
        assert_eq!(report.groups.len(), 3);

        assert_eq!(report.groups[0].original_index, 0);
        assert_eq!(report.groups[0].duplicates.len(), 2);
        assert_eq!(report.groups[0].duplicates[0].index, 2);
        assert_eq!(report.groups[0].duplicates[0].reason, DuplicateReason::ExactId);
        assert_eq!(report.groups[0].duplicates[1].index, 3);
        assert_eq!(report.groups[0].duplicates[1].reason, DuplicateReason::SameSong);

        assert_eq!(report.groups[1].original_index, 1);
        assert_eq!(report.groups[1].duplicates.len(), 1);
        assert_eq!(report.groups[1].duplicates[0].index, 4);
        assert_eq!(report.groups[1].duplicates[0].reason, DuplicateReason::SameSong);

        assert_eq!(report.groups[2].original_index, 6);
        assert_eq!(report.groups[2].duplicates.len(), 1);
        assert_eq!(report.groups[2].duplicates[0].index, 7);
    }

    #[test]
    fn find_duplicates_handles_no_duplicates_and_preserves_order() {
        let tracks = vec![
            make_track("3", "Gamma", "Artist C"),
            make_track("1", "Alpha", "Artist A"),
            make_track("2", "Beta", "Artist B"),
        ];
        let report = find_duplicates(&tracks);
        assert!(report.is_empty());
        assert!(report.groups.is_empty());
        assert!(report.remove_indices.is_empty());
        assert_eq!(report.kept_order, vec![0, 1, 2]);
    }

    #[test]
    fn find_duplicates_handles_multiple_copies_of_same_song() {
        let tracks = vec![
            make_track("1", "Blue", "Juniper"),
            make_track("2", "Night", "Juniper"),
            make_track("1", "Blue", "Juniper"),
            make_track("1", "Blue", "Juniper"),
            make_track("3", "blue", "JUNIPER"),
        ];
        let report = find_duplicates(&tracks);
        assert_eq!(report.kept_order, vec![0, 1]);
        assert_eq!(report.remove_indices, vec![2, 3, 4]);
        assert_eq!(report.groups.len(), 1);
        assert_eq!(report.groups[0].original_index, 0);
        assert_eq!(report.groups[0].duplicates.len(), 3);
    }
}
