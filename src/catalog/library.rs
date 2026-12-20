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

    /// Adds a song, album or playlist to the account's Apple Music library (`POST /v1/me/library`)
    /// or removes it (`DELETE /v1/me/library/{songs|albums|playlists}/{library_id}`) and returns
    /// the key Apple Music changed.
    pub async fn set_library(&self, target: FavoriteTarget, add: bool) -> Result<FavoriteKey, ApiError> {
        if add {
            let key = match target {
                FavoriteTarget::Song(track) => {
                    let track = self.resolve(track).await?;
                    FavoriteKey { kind: FavoriteKind::Song, id: track.id }
                }
                FavoriteTarget::Collection(item) => {
                    let key = self.catalog_key(&item).await?;
                    if key.kind == FavoriteKind::Artist {
                        return Err(ApiError::Invalid);
                    }
                    key
                }
            };
            let ids = format!("ids[{}]", key.kind.api());
            let query = [(ids.as_str(), key.id.as_str())];
            let library = endpoint(&["me", "library"])?;
            let mut amp = library.clone();
            amp.set_host(Some(MEDIA_CATALOG_HOST)).map_err(|_| ApiError::Invalid)?;
            let mut result = self.favorite_request(Method::POST, amp, &query, None).await;
            if matches!(result, Err(ApiError::Unavailable | ApiError::Authorization)) {
                result = self.favorite_request(Method::POST, library, &query, None).await;
            }
            if result.is_ok() {
                self.forget_library();
            } else if let Err(error) = &result {
                crate::journal::warn("library", format!(
                    "could not add {} {} to library: {error:?}",
                    key.kind.api(),
                    key.id
                ));
            }
            return result.map(|()| key);
        }

        let (key, library_id) = match target {
            FavoriteTarget::Collection(item) if item.kind.starts_with("library-") => {
                let raw = FavoriteKey::collection(&item).ok_or(ApiError::NotInCatalog)?;
                if raw.kind == FavoriteKind::Artist {
                    return Err(ApiError::Invalid);
                }
                let changed = self.catalog_key(&item).await.unwrap_or_else(|_| raw.clone());
                (changed, Some(item.id))
            }
            FavoriteTarget::Song(track) => {
                let track = self.resolve(track).await?;
                let key = FavoriteKey { kind: FavoriteKind::Song, id: track.id };
                let id = self.library_resource_id(key.kind, &key.id).await?;
                (key, id)
            }
            FavoriteTarget::Collection(item) => {
                let key = self.catalog_key(&item).await?;
                if key.kind == FavoriteKind::Artist {
                    return Err(ApiError::Invalid);
                }
                let id = self.library_resource_id(key.kind, &key.id).await?;
                (key, id)
            }
        };
        let Some(library_id) = library_id else {
            self.forget_library();
            return Ok(key);
        };
        let library = endpoint(&["me", "library", key.kind.api(), &library_id])?;
        let mut amp = library.clone();
        amp.set_host(Some(MEDIA_CATALOG_HOST)).map_err(|_| ApiError::Invalid)?;
        let mut result = self.favorite_request(Method::DELETE, amp, &[], None).await;
        if matches!(result, Err(ApiError::Unavailable | ApiError::Authorization)) {
            result = self.favorite_request(Method::DELETE, library, &[], None).await;
        }
        if result.is_ok() {
            self.forget_library();
        } else if let Err(error) = &result {
            crate::journal::warn("library", format!(
                "could not remove {} {} ({library_id}) from library: {error:?}",
                key.kind.api(),
                key.id
            ));
        }
        result.map(|()| key)
    }

    async fn library_resource_id(&self, kind: FavoriteKind, catalog_id: &str) -> Result<Option<String>, ApiError> {
        let api = kind.api();
        if let Ok(linked) = self.get::<Envelope>(&["catalog", &self.store, api, catalog_id, "library"], &[]).await
            && let Some(id) = linked.data.into_iter().find(|entry| !entry.id.is_empty()).map(|entry| entry.id)
        {
            return Ok(Some(id));
        }
        let query: &[(&str, &str)] = if kind == FavoriteKind::Song {
            &[("limit", "100")]
        } else {
            &[("limit", "100"), ("include", "catalog")]
        };
        let items = self.paged(&["me", "library", api], query).await?;
        for item in items {
            if item.id == catalog_id {
                return Ok(Some(item.id));
            }
            let matched = if kind == FavoriteKind::Song {
                item.track(&self.store).is_some_and(|track| track.id == catalog_id)
            } else {
                item.relationships
                    .get("catalog")
                    .is_some_and(|linked| linked.data.iter().any(|entry| entry.id == catalog_id))
                    || item.attributes.play_params.as_ref().is_some_and(|params| {
                        params.global_id.as_deref() == Some(catalog_id)
                            || (kind == FavoriteKind::Album && params.catalog_id.as_deref() == Some(catalog_id))
                    })
            };
            if matched && !item.id.is_empty() {
                return Ok(Some(item.id));
            }
        }
        Ok(None)
    }

    /// Every song, album and playlist currently in the account's Apple Music library,
    /// keyed by catalog id (and library id for collections).
    pub(crate) async fn library_ids(&self) -> Result<std::collections::HashSet<FavoriteKey>, ApiError> {
        let (songs, albums, playlists) = tokio::join!(
            self.paged(&["me", "library", "songs"], &[("limit", "100")]),
            self.paged(&["me", "library", "albums"], &[("limit", "100"), ("include", "catalog")]),
            self.paged(&["me", "library", "playlists"], &[("limit", "100"), ("include", "catalog")]),
        );
        let mut keys = std::collections::HashSet::new();
        if let Ok(songs) = songs {
            for song in songs {
                if let Some(track) = song.track(&self.store)
                    && let Some(key) = FavoriteKey::song(&track)
                {
                    keys.insert(key);
                }
            }
        }
        for (kind, result) in [(FavoriteKind::Album, albums), (FavoriteKind::Playlist, playlists)] {
            let Ok(items) = result else { continue };
            for item in items {
                if !item.id.is_empty() {
                    keys.insert(FavoriteKey { kind, id: item.id.clone() });
                }
                let catalog = item
                    .relationships
                    .get("catalog")
                    .and_then(|linked| linked.data.iter().find(|entry| !entry.id.is_empty()))
                    .map(|entry| entry.id.clone())
                    .or_else(|| item.attributes.play_params.as_ref().and_then(|params| params.global_id.clone()))
                    .or_else(|| {
                        (kind == FavoriteKind::Album)
                            .then(|| item.attributes.play_params.as_ref().and_then(|params| params.catalog_id.clone()))
                            .flatten()
                    });
                if let Some(id) = catalog {
                    keys.insert(FavoriteKey { kind, id });
                }
            }
        }
        Ok(keys)
    }

    pub(super) fn forget_library(&self) {
        self.pages.lock().unwrap().retain(|query, _| {
            !matches!(
                query,
                ViewQuery::Library | ViewQuery::LibrarySongs | ViewQuery::LibraryArtists
            )
        });
        let old_songs = self.library_cache.clone();
        let files: Vec<_> = self
            .cache_folder
            .iter()
            .flat_map(|folder| {
                [ViewQuery::Library, ViewQuery::LibrarySongs, ViewQuery::LibraryArtists]
                    .into_iter()
                    .map(|query| folder.join(query.cache_name()))
            })
            .chain(std::iter::once(old_songs))
            .collect();
        tokio::task::spawn_blocking(move || {
            for path in files {
                let _ = std::fs::remove_file(path);
            }
        });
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
