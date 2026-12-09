//! The user's library: songs, albums, artists, playlists and their artwork.

use super::*;

impl Catalog {
    pub async fn fill_library_artwork(
        self: &Arc<Self>, query: ViewQuery, page: &Arc<Page>,
    ) -> Option<Arc<Page>> {
        if !matches!(query, ViewQuery::Library | ViewQuery::LibraryArtists) { return None; }
        let mut updated = page.as_ref().clone();
        let pending: Vec<_> = page.groups.iter().enumerate()
            .flat_map(|(group, data)| data.collections.iter().enumerate().map(move |(index, item)| (group, index, item)))
            .filter(|(_, _, item)| item.art.is_none() && matches!(item.kind.as_str(), "library-artists" | "library-playlists"))
            .map(|(group, index, item)| (group, index, item.clone()))
            .collect();
        let mut pending = pending.into_iter();
        let mut jobs = tokio::task::JoinSet::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(12);
        let mut changed = false;
        loop {
            while jobs.len() < 6 {
                let Some((group, index, item)) = pending.next() else { break };
                let catalog = Arc::clone(self);
                jobs.spawn(async move {
                    let result = if item.kind == "library-artists" {
                        catalog.library_portrait(&item).await.map(|art| (Some(art), Vec::new()))
                    } else {
                        catalog.playlist_mosaic(&item.id).await.map(|images| (None, images))
                    };
                    (group, index, result)
                });
            }
            let Ok(Some(result)) = tokio::time::timeout_at(deadline, jobs.join_next()).await else { break };
            if let Ok((group, index, Some((art, mosaic)))) = result {
                let entry = &mut updated.groups[group].collections[index];
                if entry.art != art || entry.mosaic != mosaic {
                    entry.art = art;
                    entry.mosaic = mosaic;
                    changed = true;
                }
            }
        }
        if !changed { return None; }
        let updated = Arc::new(updated);
        {
            let mut pages = self.pages.lock().unwrap();
            let (_, current) = pages.get_mut(&query)?;
            if !Arc::ptr_eq(current, page) { return None; }
            *current = updated.clone();
        }
        if let Some(folder) = &self.cache_folder {
            let path = folder.join(query.cache_name());
            let snapshot = updated.clone();
            tokio::task::spawn_blocking(move || { let _ = save_snapshot(&path, &snapshot); });
        }
        Some(updated)
    }

    pub(super) async fn library_portrait(&self, item: &Collection) -> Option<String> {
        if let Some(id) = &item.artist_id {
            let page: Envelope = self.get(&["catalog", &self.store, "artists", id], &[]).await.ok()?;
            return page.data.first()?.attributes.artwork.as_ref().and_then(|art| artwork_template(&art.url));
        }
        let page: Mapped<Envelope> = self.get(&["catalog", &self.store, "search"],
            &[("term", &item.name), ("types", "artists"), ("limit", "8")]).await.ok()?;
        let mut matches = page.results.get("artists")?.data.iter()
            .filter(|artist| artist.attributes.name.trim().to_lowercase() == item.name.trim().to_lowercase());
        let artist = matches.next()?;
        if matches.next().is_some() { return None; }
        artist.attributes.artwork.as_ref().and_then(|art| artwork_template(&art.url))
    }

    pub(super) async fn playlist_mosaic(&self, id: &str) -> Option<Vec<String>> {
        let tracks: Envelope = self.get(&["me", "library", "playlists", id, "tracks"], &[("limit", "12")]).await.ok()?;
        let mut images = Vec::new();
        for art in tracks.data.iter().filter_map(|item| item.track(&self.store)?.art) {
            if !images.contains(&art) {
                images.push(art);
                if images.len() == 4 { break; }
            }
        }
        if images.len() < 4 { images.truncate(1); }
        Some(images)
    }

    pub async fn library_songs(&self) -> Result<Arc<Page>, ApiError> {
        let data = self
            .paged(&["me", "library", "songs"], &[("limit", "100")])
            .await?;
        let page = library_song_page(
            data.iter()
                .filter_map(|resource| resource.track(&self.store))
                .collect(),
        );
        Ok(self.publish_page(ViewQuery::LibrarySongs, page))
    }

    pub(super) async fn library(&self) -> Result<Vec<Group>, ApiError> {
        let (albums, playlists) = tokio::try_join!(
            self.paged(&["me", "library", "albums"], &[("limit", "100")]),
            self.paged(&["me", "library", "playlists"], &[("limit", "100")]),
        )?;
        Ok(vec![
            Group::resources(n_("Альбомы").into(), albums, &self.store),
            Group::resources(n_("Плейлисты").into(), playlists, &self.store),
        ])
    }

    pub(super) async fn library_tracks(&self, kind: &str, id: &str) -> Result<Vec<Resource>, ApiError> {
        let kind = kind.strip_prefix("library-").ok_or(ApiError::Invalid)?;
        self.paged(&["me", "library", kind, id, "tracks"], &[("limit", "100")])
            .await
    }
}

pub(super) fn library_song_page(tracks: Vec<Track>) -> Arc<Page> {
    Arc::new(Page {
        groups: vec![Group {
            title: n_("Песни").into(),
            tracks,
            collections: Vec::new(),
        }],
        collection: None,
    })
}
