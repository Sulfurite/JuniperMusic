//! Apple Music favourites: what is in them, adding and removing.

use super::*;

pub(super) fn favorite_songs_name(name: &str) -> bool {
    matches!(
        name.trim().to_lowercase().as_str(),
        "favorite songs" | "favourite songs" | "избранные песни" | "favori parçalar" | "favori şarkılar"
    )
}

impl Collection {
    pub(crate) fn is_favorite_songs(&self) -> bool {
        self.kind == "library-playlists" && !self.can_edit && favorite_songs_name(&self.name)
    }
}

impl Catalog {
    pub(super) async fn favorite_songs(&self, playlist: &str) -> Result<Vec<Resource>, ApiError> {
        let id = if playlist.is_empty() {
            self.paged(&["me", "library", "playlists"], &[("limit", "100")])
                .await?
                .into_iter()
                .find(|entry| {
                    entry.attributes.can_edit != Some(true) && favorite_songs_name(&entry.attributes.name)
                })
                .map(|entry| entry.id)
                .ok_or(ApiError::FavoritesPlaylist)?
        } else {
            playlist.into()
        };
        self.library_tracks("library-playlists", &id).await
    }

    /// Adds an item to the account's Apple Music favorites (`POST /v1/me/favorites`) or
    /// removes it (`DELETE /v1/me/favorites`, then the "love" rating as a fallback) and
    /// returns the catalog item Apple Music changed.
    pub async fn set_favorite(&self, target: FavoriteTarget, favorite: bool) -> Result<FavoriteKey, ApiError> {
        let key = match target {
            FavoriteTarget::Song(track) => {
                let track = self.resolve(track).await?;
                FavoriteKey { kind: FavoriteKind::Song, id: track.id }
            }
            FavoriteTarget::Collection(item) => self.catalog_key(&item).await?,
        };
        let ids = format!("ids[{}]", key.kind.api());
        let query = [(ids.as_str(), key.id.as_str())];
        let method = if favorite { Method::POST } else { Method::DELETE };
        let favorites = endpoint(&["me", "favorites"])?;
        // The host the Apple Music web player uses for favorites first (the public API host
        // refuses removal to web tokens, `40012 Insufficient Permissions`), then the public
        // host, then the older "love" rating, which Apple Music shows as a favorite.
        let mut amp = favorites.clone();
        amp.set_host(Some(MEDIA_CATALOG_HOST)).map_err(|_| ApiError::Invalid)?;
        let mut result = self.favorite_request(method.clone(), amp, &query, None).await;
        if matches!(result, Err(ApiError::Unavailable | ApiError::Authorization)) {
            result = self.favorite_request(method, favorites, &query, None).await;
        }
        if matches!(result, Err(ApiError::Unavailable | ApiError::Authorization)) {
            let rating = endpoint(&["me", "ratings", key.kind.api(), &key.id])?;
            result = if favorite {
                let love = serde_json::json!({ "type": "rating", "attributes": { "value": 1 } });
                self.favorite_request(Method::PUT, rating, &[], Some(love)).await
            } else {
                self.favorite_request(Method::DELETE, rating, &[], None).await
            };
        }
        self.forget_favorites();
        if let Err(error) = &result {
            crate::journal::warn("favorites", format!(
                "could not {} {} {}: {error:?}",
                if favorite { "add" } else { "remove" },
                key.kind.api(),
                key.id
            ));
        }
        result.map(|()| key)
    }

    /// One favorites call. A refusal is written to the log with its status and the start of
    /// Apple Music's answer (the URL holds only catalog ids), so it can be diagnosed.
    pub(super) async fn favorite_request(
        &self,
        method: Method,
        url: Url,
        query: &[(&str, &str)],
        body: Option<serde_json::Value>,
    ) -> Result<(), ApiError> {
        let mut refreshed_auth = false;
        loop {
            self.check_rate_limit().await?;
            let auth = self.auth_headers();
            let mut request = self.authorized(method.clone(), url.clone()).query(query);
            request = match &body {
                Some(body) => request.json(body),
                // Without a length the CDN in front of the API answers `411 Length Required`.
                None => request.header(reqwest::header::CONTENT_LENGTH, "0").body(Vec::new()),
            };
            let response = request.send().await.map_err(|error| {
                crate::journal::warn(
                    "favorites",
                    format!("{method} {} failed: {}", url.path(), format_error_chain(&error)),
                );
                network_error(error)
            })?;
            let status = response.status();
            if status == StatusCode::UNAUTHORIZED && !refreshed_auth {
                refreshed_auth = true;
                if self.refresh_tokens_single_flight(auth.generation).await {
                    continue;
                }
            }
            if status == StatusCode::TOO_MANY_REQUESTS {
                self.record_rate_limit(response.headers());
                return Err(ApiError::RateLimited);
            }
            if status.is_success() {
                self.invalidate_get_cache_user_scoped();
                return Ok(());
            }
            let answer = response.text().await.unwrap_or_default();
            let answer: String = answer.chars().take(300).collect();
            let ids = query.iter().map(|(key, value)| format!("{key}={value}")).collect::<Vec<_>>().join("&");
            crate::journal::info("favorites", format!(
                "favorite {method} {}{} {ids}: {status} {answer}",
                url.host_str().unwrap_or_default(),
                url.path(),
            ));
            return match status {
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(ApiError::Authorization),
                StatusCode::TOO_MANY_REQUESTS => Err(ApiError::RateLimited),
                _ => Err(ApiError::Unavailable),
            };
        }
    }

    /// The catalog item behind a catalog or library collection.
    pub(super) async fn catalog_key(&self, item: &Collection) -> Result<FavoriteKey, ApiError> {
        let key = FavoriteKey::collection(item).ok_or(ApiError::NotInCatalog)?;
        let Some(library) = item.kind.strip_prefix("library-") else {
            return Ok(key);
        };
        if key.kind == FavoriteKind::Artist
            && let Some(id) = item.artist_id.as_ref().filter(|id| !id.is_empty() && !id.starts_with("r."))
        {
            return Ok(FavoriteKey { kind: key.kind, id: id.clone() });
        }
        let linked: Envelope = match self.get(&["me", "library", library, &item.id, "catalog"], &[]).await {
            Err(ApiError::Unavailable) => return Err(ApiError::NotInCatalog),
            result => result?,
        };
        linked.data.into_iter()
            .find(|entry| !entry.id.is_empty() && FavoriteKind::of(&entry.kind) == Some(key.kind))
            .map(|entry| FavoriteKey { kind: key.kind, id: entry.id })
            .ok_or(ApiError::NotInCatalog)
    }

    pub(super) fn forget_favorites(&self) {
        *self.favorites.lock().unwrap() = None;
        self.pages
            .lock()
            .unwrap()
            .retain(|query, _| !matches!(query, ViewQuery::Favorites(_)));
    }

    pub(super) async fn favorites(&self, playlist: &str) -> Result<Arc<Favorites>, ApiError> {
        if let Some((created, cached, favorites)) = &*self.favorites.lock().unwrap()
            && cached == playlist
            && created.elapsed() < Duration::from_secs(45)
        {
            return Ok(favorites.clone());
        }
        let (songs, albums, artists, playlists) = tokio::join!(
            self.favorite_songs(playlist),
            self.favorite_collections(FavoriteKind::Album),
            self.favorite_collections(FavoriteKind::Artist),
            self.favorite_collections(FavoriteKind::Playlist),
        );
        let songs = match songs {
            Ok(songs) => songs,
            // Apple Music creates the playlist with the first favorite song.
            Err(ApiError::FavoritesPlaylist) if playlist.is_empty() => Vec::new(),
            Err(error) => return Err(error),
        };
        let favorites = Arc::new(Favorites {
            songs: songs.iter().filter_map(|song| song.track(&self.store)).collect(),
            collections: albums.into_iter().chain(artists).chain(playlists).collect(),
        });
        *self.favorites.lock().unwrap() = Some((Instant::now(), playlist.to_owned(), favorites.clone()));
        Ok(favorites)
    }

    /// Library items of one kind whose catalog versions Apple Music reports `inFavorites`.
    /// Best effort: a failed lookup leaves the kind out instead of failing the page.
    pub(super) async fn favorite_collections(&self, kind: FavoriteKind) -> Vec<(FavoriteKind, Collection, String)> {
        let library = match kind {
            FavoriteKind::Song => return Vec::new(),
            other => other.api(),
        };
        let Ok(items) = self.paged(&["me", "library", library], &[("limit", "100"), ("include", "catalog")]).await else {
            return Vec::new();
        };
        let linked: Vec<_> = items.iter().filter_map(|item| {
            let catalog = item.relationships.get("catalog")
                .and_then(|linked| linked.data.iter().find(|entry| !entry.id.is_empty()))
                .map(|entry| entry.id.clone())
                .or_else(|| item.attributes.play_params.as_ref().and_then(|params| params.global_id.clone()))
                .or_else(|| (kind == FavoriteKind::Album).then(|| {
                    item.attributes.play_params.as_ref().and_then(|params| params.catalog_id.clone())
                }).flatten())?;
            Some((item.collection(&self.store)?, catalog))
        }).collect();
        let mut ids: Vec<&str> = linked.iter().map(|(_, id)| id.as_str()).collect();
        ids.sort_unstable();
        ids.dedup();
        let batch = if kind == FavoriteKind::Album { 100 } else { 25 };
        let mut favorites = std::collections::HashSet::new();
        let fetch = async |chunk: Option<&[&str]>| {
            let ids = chunk?.join(",");
            self.get::<Envelope>(&["catalog", &self.store, kind.api()], &[("ids", &ids), ("extend", "inFavorites")])
                .await
                .ok()
        };
        for requests in ids.chunks(batch).collect::<Vec<_>>().chunks(4) {
            let mut next = requests.iter().copied();
            let responses = tokio::join!(fetch(next.next()), fetch(next.next()), fetch(next.next()), fetch(next.next()));
            for response in [responses.0, responses.1, responses.2, responses.3].into_iter().flatten() {
                favorites.extend(response.data.into_iter()
                    .filter(|entry| entry.attributes.in_favorites == Some(true))
                    .map(|entry| entry.id));
            }
        }
        linked.into_iter()
            .filter(|(_, id)| favorites.contains(id))
            .map(|(item, id)| (kind, item, id))
            .collect()
    }

    /// Every Apple Music favorite the app can show, by catalog and by library id.
    pub(crate) async fn favorite_ids(&self, playlist: &str) -> Result<std::collections::HashSet<FavoriteKey>, ApiError> {
        Ok(self.favorites(playlist).await?.keys())
    }
}
