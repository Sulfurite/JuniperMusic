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
fn replacement(old: &Track, store: &str, entries: &[Resource]) -> Option<String> {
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
            || normalized(&song.title) != normalized(&old.title)
            || normalized(&song.artist) != normalized(&old.artist)
            || song.duration.abs_diff(old.duration) > 500
        {
            continue;
        }
        let same_album =
            !old.album.trim().is_empty() && normalized(&old.album) == normalized(&song.album);
        if same_album || song.duration == old.duration {
            candidates.push((same_album, song.id));
        }
    }
    candidates.sort_unstable();
    candidates.dedup();
    let (preferred, id) = candidates.pop()?;
    (!candidates.iter().any(|(same, _)| *same == preferred)).then_some(id)
}

impl Catalog {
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
