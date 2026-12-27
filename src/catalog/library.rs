//! The user's library: songs, albums, artists, playlists and their artwork.

use super::*;

pub(super) const PLAYLIST_TTL: Duration = Duration::from_secs(5 * 60);

impl Catalog {
    /// The grid and song picker share one per-account list. Recheck under the
    /// lock so rapid back/forward navigation only starts one network refresh.
    pub(crate) async fn playlist_listing(
        self: &Arc<Self>, force: bool, preview: impl Fn(Arc<Page>),
    ) -> Result<Arc<Page>, ApiError> {
        let started = Instant::now();
        let _load = self.playlist_load.lock().await;
        let generation = self
            .playlist_generation
            .load(std::sync::atomic::Ordering::Acquire);
        let query = ViewQuery::LibraryPlaylists;
        let cached = self.cached_page(&query).await;
        if let Some(page) = &cached {
            let fresh = self.pages.lock().unwrap().get(&query).is_some_and(|(saved, _)| {
                if force { *saved > started } else { saved.elapsed() < PLAYLIST_TTL }
            });
            if fresh { return Ok(page.clone()); }
            preview(page.clone());
        }
        let resources = self.paged(&["me", "library", "playlists"], &[("limit", "100")]).await?;
        let mut group = Group::resources(n_("Плейлисты").into(), resources, &self.store);
        // Keep the gradients visible while checking for changes on other devices.
        if let Some(old) = cached.as_ref().and_then(|page| page.groups.first()) {
            let counts: HashMap<_, _> = old.collections.iter()
                .filter_map(|item| Some((item.id.as_str(), item.track_count?))).collect();
            for item in &mut group.collections {
                item.track_count = item.track_count.or_else(|| counts.get(item.id.as_str()).copied());
            }
        }
        let page = Arc::new(Page { groups: vec![group], collection: None });
        if page.groups[0].collections.iter().any(|item| item.art.is_none()) {
            preview(page.clone());
        }
        let page = self.load_covers(&page).await.unwrap_or(page);
        if self
            .playlist_generation
            .load(std::sync::atomic::Ordering::Acquire)
            != generation
        {
            return Ok(page);
        }
        self.remember(query.clone(), page.clone());
        if let Some(folder) = &self.cache_folder {
            let path = folder.join(query.cache_name());
            let snapshot = page.clone();
            // Finish before releasing the lock so an edit cannot be followed
            // by a late save that resurrects the old list.
            let _ = tokio::task::spawn_blocking(move || save_snapshot(&path, &snapshot)).await;
        }
        Ok(page)
    }

    async fn load_covers(self: &Arc<Self>, page: &Arc<Page>) -> Option<Arc<Page>> {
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
                let Some((group, index, mut item)) = pending.next() else { break };
                let catalog = Arc::clone(self);
                jobs.spawn(async move {
                    if item.kind == "library-artists" {
                        item.art = catalog.library_portrait(&item).await;
                    } else if let Ok(count) = catalog.playlist_track_count(&item).await {
                        item.track_count = Some(count);
                    }
                    (group, index, item)
                });
            }
            let Ok(Some(result)) = tokio::time::timeout_at(deadline, jobs.join_next()).await else { break };
            if let Ok((group, index, item)) = result {
                let entry = &mut updated.groups[group].collections[index];
                if *entry != item {
                    *entry = item;
                    changed = true;
                }
            }
        }
        changed.then(|| Arc::new(updated))
    }

    pub async fn fill_library_artwork(
        self: &Arc<Self>, query: ViewQuery, page: &Arc<Page>,
    ) -> Option<Arc<Page>> {
        if query != ViewQuery::LibraryArtists { return None; }
        let updated = self.load_covers(page).await?;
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

    pub async fn library_songs(&self) -> Result<Arc<Page>, ApiError> {
        let _load = self.library_songs_load.lock().await;
        let generation = self
            .library_generation
            .load(std::sync::atomic::Ordering::Acquire);
        if let Some((saved, cached)) = self
            .pages
            .lock()
            .unwrap()
            .get(&ViewQuery::LibrarySongs)
            .cloned()
            && saved.elapsed() < Duration::from_secs(30)
        {
            return Ok(cached);
        }
        let data = self
            .paged(&["me", "library", "songs"], &[("limit", "100")])
            .await?;
        let page = library_song_page(
            data.iter()
                .filter_map(|resource| resource.track(&self.store))
                .collect(),
        );
        if self
            .library_generation
            .load(std::sync::atomic::Ordering::Acquire)
            != generation
        {
            return Ok(page);
        }
        Ok(self.publish_page(ViewQuery::LibrarySongs, page))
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
                self.forget_library(key.kind, None).await;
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
            self.forget_library(key.kind, None).await;
            return Ok(key);
        };
        let _playlist_guard = if key.kind == FavoriteKind::Playlist {
            let guard = self.playlist_write.lock().await;
            self.preserve_playlist(&library_id).await;
            Some(guard)
        } else {
            None
        };
        let library = endpoint(&["me", "library", key.kind.api(), &library_id])?;
        let mut amp = library.clone();
        amp.set_host(Some(MEDIA_CATALOG_HOST)).map_err(|_| ApiError::Invalid)?;
        let mut result = self.favorite_request(Method::DELETE, amp, &[], None).await;
        if matches!(result, Err(ApiError::Unavailable | ApiError::Authorization)) {
            result = self.favorite_request(Method::DELETE, library, &[], None).await;
        }
        if result.is_ok() {
            let playlist = (key.kind == FavoriteKind::Playlist).then_some(library_id.as_str());
            self.forget_library(key.kind, playlist).await;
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

    pub(super) async fn forget_library(&self, kind: FavoriteKind, playlist: Option<&str>) {
        let _load = if kind == FavoriteKind::Playlist {
            self.playlist_generation
                .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
            self.invalidate_get_cache_containing("/v1/me/library/playlists");
            Some(self.playlist_load.lock().await)
        } else {
            self.library_generation
                .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
            self.invalidate_get_cache_containing("/v1/me/library/");
            None
        };
        let queries = if kind == FavoriteKind::Playlist {
            &[ViewQuery::LibraryPlaylists][..]
        } else {
            &[ViewQuery::LibraryAlbums, ViewQuery::LibrarySongs, ViewQuery::LibraryArtists][..]
        };
        self.pages.lock().unwrap().retain(|query, _| {
            !queries.contains(query) && !matches!(query, ViewQuery::Collection(item)
                if item.kind == "library-playlists" && Some(item.id.as_str()) == playlist)
        });
        let mut files = Vec::new();
        if kind != FavoriteKind::Playlist { files.push(self.library_cache.clone()); }
        if let Some(folder) = &self.cache_folder {
            for query in queries {
                files.push(folder.join(query.cache_name()));
            }
            if let Some(id) = playlist {
                files.push(folder.join(ViewQuery::collection_cache_name(&self.store, "library-playlists", id)));
            }
        }
        // A refresh immediately after a write must not reopen the obsolete snapshot.
        let _ = tokio::task::spawn_blocking(move || {
            for path in files {
                let _ = std::fs::remove_file(path);
            }
        }).await;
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
