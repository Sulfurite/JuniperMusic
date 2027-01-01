//! Recover a withdrawn catalog ID without changing the subscriber's storefront.
use super::{ApiError, Catalog, Envelope, Mapped, Resource, Track};

fn normalized(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
        .replace(" /", "/")
        .replace("/ ", "/")
}

// Prefer an exact release. A reissue with a renamed album is acceptable only
// with an exact millisecond duration and a unique matching recording.
pub(crate) enum Availability {
    Available,
    Reissues(Vec<Track>),
}

fn version(track: &Track) -> Vec<&'static str> {
    let name = format!("{} {}", track.title, track.album).to_lowercase();
    [
        "live",
        "concert",
        "remix",
        "sped up",
        "sped-up",
        "slowed",
        "acoustic",
        "karaoke",
        "instrumental",
        "clean",
        "концерт",
        "ремикс",
    ]
    .into_iter()
    .filter(|word| {
        name.split(|c: char| !c.is_alphanumeric() && c != '-')
            .any(|s| s == *word)
            || (word.contains(' ') && name.contains(word))
    })
    .collect()
}

fn candidates(old: &Track, store: &str, entries: &[Resource]) -> Vec<Track> {
    let mut candidates = Vec::new();
    for entry in entries {
        if entry.kind != "songs" || entry.attributes.play_params.is_none() {
            continue;
        }
        let Some(song) = entry.track(store) else {
            continue;
        };
        if !song.in_catalog()
            || song.id == old.id
            || song.id.len() > 24
            || song.explicit != old.explicit
            || version(&song) != version(old)
            || (!song.isrc.is_empty()
                && !old.isrc.is_empty()
                && !song.isrc.eq_ignore_ascii_case(&old.isrc))
            || normalized(&song.title) != normalized(&old.title)
            || normalized(&song.artist) != normalized(&old.artist)
            || song.duration.abs_diff(old.duration) > 500
        {
            continue;
        }
        let same_album =
            !old.album.trim().is_empty() && normalized(&old.album) == normalized(&song.album);
        let recording = !old.isrc.is_empty() && song.isrc.eq_ignore_ascii_case(&old.isrc);
        if recording || same_album || song.duration == old.duration {
            candidates.push(((recording, same_album), song));
        }
    }
    let best = candidates.iter().map(|(score, _)| *score).max();
    let mut found = std::collections::HashSet::new();
    candidates
        .into_iter()
        .filter_map(|(score, song)| {
            (Some(score) == best && found.insert(song.id.clone())).then_some(song)
        })
        .collect()
}

fn replacement(old: &Track, store: &str, entries: &[Resource]) -> Option<String> {
    let mut options = candidates(old, store, entries);
    (options.len() == 1).then(|| options.remove(0).id)
}

impl Catalog {
    /// Read-only, only after an explicit user gesture. An HTTP error does
    /// not prove the recording was removed. Use a successful ids response.
    pub(crate) async fn availability(
        &self,
        track: &Track,
        known: bool,
    ) -> Result<Availability, ApiError> {
        if track.store != self.store || !track.in_catalog() {
            return Err(ApiError::Region);
        }
        let path = ["catalog", &self.store, "songs"];
        if !known {
            let page: Envelope = self.get(&path, &[("ids", &track.id)]).await?;
            if page
                .data
                .iter()
                .any(|r| r.id == track.id && r.attributes.play_params.is_some())
            {
                return Ok(Availability::Available);
            }
        }
        if track.duration == 0
            || track.artist.trim().is_empty()
            || track.title.trim().is_empty()
            || track.title.len() > 512
            || track.artist.len() > 512
        {
            return Ok(Availability::Reissues(vec![]));
        }
        let equivalents: Result<Envelope, _> =
            self.get(&path, &[("filter[equivalents]", &track.id)]).await;
        match equivalents {
            Ok(page) => {
                let options = candidates(track, &self.store, &page.data);
                if !options.is_empty() {
                    return Ok(Availability::Reissues(options));
                }
            }
            Err(ApiError::Unavailable) => {}
            Err(e) => return Err(e),
        }
        let term = format!("{} {}", track.artist, track.title);
        let page: Mapped<Envelope> = self
            .get(
                &["catalog", &self.store, "search"],
                &[("term", &term), ("types", "songs"), ("limit", "25")],
            )
            .await?;
        Ok(Availability::Reissues(
            page.results
                .get("songs")
                .map(|songs| candidates(track, &self.store, &songs.data))
                .unwrap_or_default(),
        ))
    }

    async fn search_reissue(&self, track: &Track, store: &str) -> Result<Option<String>, ApiError> {
        let term = format!("{} {}", track.artist, track.title);
        let page: Mapped<Envelope> = self
            .get(
                &["catalog", store, "search"],
                &[("term", &term), ("types", "songs"), ("limit", "25")],
            )
            .await?;
        Ok(page
            .results
            .get("songs")
            .and_then(|songs| replacement(track, store, &songs.data)))
    }

    /// Called only on a catalog song 404/410, never for a network, decoder or CDN error.
    pub(crate) async fn relink(&self, old: &Track) -> Result<Option<String>, ApiError> {
        if !old.in_catalog()
            || old.store != self.store
            || old.duration == 0
            || old.title.trim().is_empty()
            || old.artist.trim().is_empty()
            || old.title.len() > 512
            || old.artist.len() > 512
        {
            return Ok(None);
        }
        let path = ["catalog", &self.store, "songs"];
        let equivalents: Result<Envelope, _> =
            self.get(&path, &[("filter[equivalents]", &old.id)]).await;
        match equivalents {
            Ok(page) => {
                if let Some(id) = replacement(old, &self.store, &page.data) {
                    return Ok(Some(id));
                }
            }
            // Removed IDs can also return 404 from the equivalents endpoint.
            Err(ApiError::Unavailable) => {}
            Err(err) => return Err(err),
        }
        if let Some(id) = self.search_reissue(old, &self.store).await? {
            return Ok(Some(id));
        }
        // Alternate storefronts are metadata leads only. Require a playable
        // match in the account's own catalog before trying the new ID.
        let alternate = if self.store == "us" { "gb" } else { "us" };
        let Some(id) = (match self.search_reissue(old, alternate).await {
            Ok(id) => id,
            Err(ApiError::Unavailable) => return Ok(None),
            Err(err) => return Err(err),
        }) else {
            return Ok(None);
        };
        let local: Envelope = match self.get(&path, &[("ids", &id)]).await {
            Ok(page) => page,
            Err(ApiError::Unavailable) => return Ok(None),
            Err(err) => return Err(err),
        };
        Ok(replacement(old, &self.store, &local.data).filter(|candidate| candidate == &id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn song(id: &str, album: &str, duration: u64) -> Resource {
        serde_json::from_value(json!({
            "type": "songs", "id": id, "attributes": {
                "name": "Песня", "artistName": "Группа", "albumName": album,
                "durationInMillis": duration, "contentRating": "explicit", "playParams": {}
            }
        }))
        .unwrap()
    }

    #[test]
    fn reissue_survives_restart_without_a_cloud_edit() {
        let mut old = song("10", "АКТУАЛЬНО", 120000).track("tr").unwrap();
        old.isrc = "AA1234567890".into();
        let mut candidate = song("12", "Новый релиз", 120000);
        candidate.attributes.isrc = Some(old.isrc.clone());
        let options = candidates(&old, "tr", &[song("11", "АКТУАЛЬНО", 120000), candidate]);
        assert_eq!(options.len(), 1);
        assert!(
            candidates(
                &old,
                "tr",
                &[song("13", "Live", 120000), song("14", "Sped Up", 120000)]
            )
            .is_empty()
        );
        let mut q = crate::model::Queue::default();
        q.enqueue([old.clone()], true);
        let entry = q.upcoming[0].entry;
        assert!(q.set_reissue(&old, options.first()));
        assert_eq!(q.upcoming[0].entry, entry);
        assert_eq!(
            super::super::FavoriteKey::song(&q.upcoming[0]).unwrap().id,
            "10"
        );
        let mut q: crate::model::Queue =
            serde_json::from_slice(&serde_json::to_vec(&q).unwrap()).unwrap();
        assert_eq!(q.playback_id(&old), "12");
        assert!(q.set_reissue(&old, None));
        assert_eq!(q.playback_id(&old), "10");
    }

    #[test]
    fn only_a_unique_playable_reissue_can_replace_a_missing_song() {
        let old = song("10", "А / Б", 120000).track("tr").unwrap();
        let find = |items: &[Resource]| replacement(&old, "tr", items);
        assert_eq!(find(&[song("10", "А/Б", 120000)]), None);
        assert_eq!(find(&[song("11", "А/Б", 120020)]).as_deref(), Some("11"));
        assert_eq!(find(&[song("11", "А/Б", 125000)]), None);
        assert_eq!(find(&[song("11", "Другой", 120020)]), None);
        assert_eq!(find(&[song("11", "Другой", 120000)]).as_deref(), Some("11"));
        assert_eq!(
            find(&[song("11", "Другой", 120000), song("12", "А/Б", 120000)]).as_deref(),
            Some("12")
        );
        assert_eq!(
            find(&[song("11", "А/Б", 120000), song("12", "А/Б", 120000)]),
            None
        );
        for case in 0..5 {
            let mut item = song("11", "А/Б", 120000);
            match case {
                0 => item.attributes.play_params = None,
                1 => item.attributes.content_rating = Some("clean".to_owned()),
                2 => item.attributes.artist_name = "Другой".to_owned(),
                3 => item.attributes.name.push_str(" (Live)"),
                _ => item.id = "i.upload".to_owned(),
            }
            assert_eq!(find(&[item]), None);
        }
    }
}
