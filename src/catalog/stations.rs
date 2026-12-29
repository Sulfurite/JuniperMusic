//! Radio: live, personal and song stations, and Smart Wave.

use super::*;

impl Catalog {
    /// Live broadcasts, the listener's personal station and recently played stations.
    pub(super) async fn radio(&self) -> Result<Vec<Group>, ApiError> {
        let path = ["catalog", self.store.as_str(), "stations"];
        let (live, personal, recent) = tokio::join!(
            self.get::<Envelope>(&path, &[("filter[featured]", "apple-music-live-radio")]),
            self.get::<Envelope>(&path, &[("filter[identity]", "personal")]),
            self.get::<Envelope>(&["me", "recent", "radio-stations"], &[("limit", "20")]),
        );
        if let (Err(error), Err(_), Err(_)) = (&live, &personal, &recent) {
            return Err(*error);
        }
        let data = |result: Result<Envelope, ApiError>| result.map_or_else(|_| Vec::new(), |page| page.data);
        Ok(station_groups(data(live), data(personal), data(recent), &self.store))
    }

    pub async fn wave_tracks(
        &self, mode: crate::model::WaveMode, seed: &Track, recent: &[String],
        blocked: &[crate::model::BlockedArtist],
    ) -> Result<Vec<Track>, ApiError> {
        use crate::model::WaveMode;
        use rand::seq::SliceRandom;
        let library = || async {
            if let Some(page) = self.cached_page(&ViewQuery::LibrarySongs).await {
                Ok(page)
            } else {
                self.library_songs().await
            }
        };
        let discovery = if mode == WaveMode::Discovery { Some(library().await?) } else { None };
        let owned: std::collections::HashSet<_> = discovery.iter().flat_map(|p| &p.groups)
            .flat_map(|g| &g.tracks).map(|t| t.id.as_str()).collect();
        if matches!(mode, WaveMode::Flow | WaveMode::Discovery) {
            match tokio::time::timeout(Duration::from_secs(5), self.similar_tracks(seed)).await {
                Ok(Ok(mut similar)) => {
                    filter_similar(&mut similar, seed, recent, &owned, blocked);
                    if !similar.is_empty() {
                        return Ok(similar);
                    }
                }
                Ok(Err(err @ (ApiError::RateLimited | ApiError::Authorization | ApiError::NoSession))) => return Err(err),
                _ => {}
            }
        }
        let mut tracks = if mode == WaveMode::Library {
            library().await?.groups.iter().flat_map(|group| &group.tracks).cloned().collect::<Vec<_>>()
        } else {
            let query = ["catalog", self.store.as_str(), "charts"];
            let charts = self.get::<Mapped<Vec<Chart>>>(&query, &[("types", "songs"), ("limit", "40")]);
            let recommendations = self.recommendations();
            let (charts, recommendations) = tokio::join!(charts, recommendations);
            let mut candidates = recommendations.unwrap_or_default();
            let picks: Vec<_> = candidates.iter().flat_map(|group| &group.collections)
                .filter(|item| matches!(item.kind.as_str(), "playlists" | "albums"))
                .take(2).cloned().collect();
            let load = |pick: Option<Collection>| {
                async move {
                    if let Some(item) = pick
                        && let Ok(page) = self.get::<Envelope>(
                            &["catalog", &item.store, &item.kind, &item.id, "tracks"], &[("limit", "25")],
                        ).await
                    {
                        return Some(Group::resources(String::new(), page.data, &self.store));
                    }
                    None
                }
            };
            let (first, second) = tokio::join!(load(picks.first().cloned()), load(picks.get(1).cloned()));
            candidates.extend(first);
            candidates.extend(second);
            if let Ok(mut charts) = charts {
                for chart in charts.results.remove("songs").unwrap_or_default() {
                    candidates.push(Group::resources(chart.name, chart.data, &self.store));
                }
            }
            candidates.into_iter().flat_map(|group| group.tracks).filter(|track| !owned.contains(track.id.as_str())).collect()
        };
        let mut seen = std::collections::HashSet::new();
        tracks.retain(|track| track.in_catalog() && track.id != seed.id
            && !track.blocked(blocked) && seen.insert(track.id.clone()));
        if tracks.iter().any(|track| !recent.contains(&track.id)) {
            tracks.retain(|track| !recent.contains(&track.id));
        }
        tracks.shuffle(&mut rand::rng());
        if mode == WaveMode::Flow && !seed.genre.is_empty() {
            tracks.sort_by_key(|track| track.genre != seed.genre && track.artist != seed.artist);
        }
        tracks.truncate(20);
        Ok(tracks)
    }

    /// Songs of the station Apple Music builds from `seed`.
    async fn similar_tracks(&self, seed: &Track) -> Result<Vec<Track>, ApiError> {
        if !seed.in_catalog() {
            return Err(ApiError::Region);
        }
        let store = if valid_store(&seed.store) { seed.store.as_str() } else { self.store.as_str() };
        let found: Envelope = self.get(&["catalog", store, "songs", &seed.id, "station"], &[]).await?;
        let station = found.data.first().map(|item| item.id.clone())
            .filter(|id| crate::radio::Station::valid_id(id))
            .ok_or(ApiError::Invalid)?;
        let url = endpoint(&["me", "stations", "next-tracks", &station])?;
        let page: Envelope = decode(self.request(Method::POST, url, &[("limit", "10")]).await?).await?;
        Ok(station_songs(page, store))
    }

    /// The next songs of a song-sequence station (a personal, artist or genre station), as the
    /// Apple Music web player asks for them: `POST me/stations/next-tracks/{id}`. Every call
    /// continues the station where the previous one stopped.
    pub async fn station_tracks(&self, station: &crate::radio::Station) -> Result<Vec<Track>, ApiError> {
        if !station.playable() {
            return Err(ApiError::Invalid);
        }
        let store = if valid_store(&station.store) { station.store.as_str() } else { self.store.as_str() };
        let url = endpoint(&["me", "stations", "next-tracks", &station.id])?;
        let page: Envelope = decode(self.request(Method::POST, url, &[("limit", "10")]).await?).await?;
        Ok(station_songs(page, store))
    }
}

/// Radio page groups; a station appears once, in the first group that lists it.
pub(super) fn station_groups(live: Vec<Resource>, personal: Vec<Resource>, recent: Vec<Resource>, store: &str) -> Vec<Group> {
    let mut seen = std::collections::HashSet::new();
    [
        (crate::radio::LIVE_GROUP, live),
        (crate::radio::PERSONAL_GROUP, personal),
        (crate::radio::RECENT_GROUP, recent),
    ]
    .into_iter()
    .map(|(title, data)| Group {
        title: title.into(),
        tracks: Vec::new(),
        collections: data
            .iter()
            .filter_map(|item| item.station(store))
            .filter(|station| seen.insert(station.id.clone()))
            .map(|station| station.collection())
            .collect(),
    })
    .filter(|group| !group.collections.is_empty())
    .collect()
}

/// The playable songs of a station response, in its order and without repeats.
pub(super) fn station_songs(page: Envelope, store: &str) -> Vec<Track> {
    let mut seen = std::collections::HashSet::new();
    page.data
        .iter()
        .filter_map(|item| item.track(store))
        .filter(|track| track.in_catalog() && seen.insert(track.id.clone()))
        .collect()
}

fn filter_similar(tracks: &mut Vec<Track>, seed: &Track, recent: &[String],
    owned: &std::collections::HashSet<&str>, blocked: &[crate::model::BlockedArtist]) {
    let mut seen = std::collections::HashSet::new();
    tracks.retain(|t| t.in_catalog() && t.id != seed.id && !recent.contains(&t.id)
        && !owned.contains(t.id.as_str()) && !t.blocked(blocked) && seen.insert(t.id.clone()));
    tracks.truncate(20);
}

#[test]
fn discovery_preserves_station_order_without_owned_or_recent_songs() {
    let song = |id: &str| Track { id: id.into(), ..Default::default() };
    let mut tracks = ["1", "5", "2", "3", "5", "4", "i.9"].map(song).to_vec();
    filter_similar(&mut tracks, &song("1"), &["2".into()], &["3"].into_iter().collect(), &[]);
    assert_eq!(tracks, [song("5"), song("4")]);
}

#[test]
fn wave_removes_blocked_artists_before_limiting_results_and_choosing_a_fallback() {
    let blocked = [crate::model::BlockedArtist { name: "Skipped".into(), id: String::new() }];
    let mut tracks: Vec<_> = (1..=20).map(|id| Track {
        id: id.to_string(), artist: "Skipped".into(), ..Default::default()
    }).collect();
    let mut with_match = tracks.clone();
    with_match.push(Track { id: "21".into(), ..Default::default() });
    for batch in [&mut tracks, &mut with_match] {
        filter_similar(batch, &Track::default(), &[], &Default::default(), &blocked);
    }
    assert!(tracks.is_empty());
    assert_eq!(with_match.len(), 1);
    assert_eq!(with_match[0].id, "21");
}
