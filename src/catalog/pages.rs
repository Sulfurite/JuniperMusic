//! The pages of the app: home, browse, an album, a playlist or an artist.

use super::*;

fn linked_artist_id(page: &Envelope) -> Option<&str> {
    page.data.iter().find(|row| row.kind == "artists" && !row.id.is_empty()
        && row.id.bytes().all(|b| b.is_ascii_digit())).map(|row| row.id.as_str())
}

fn has_songs(page: &Envelope) -> bool {
    page.data.iter().any(|row| row.song_id().is_some_and(|id| !id.is_empty())
        && !row.attributes.name.trim().is_empty())
}

#[cfg(test)]
#[test]
fn artist_links_and_empty_song_views_are_checked_by_type() {
    let response: Envelope = serde_json::from_str(r#"{"data":[{"type":"albums","id":"32"},
        {"type":"artists","id":"r.123"},{"type":"artists","id":"456"}]}"#).unwrap();
    assert_eq!(linked_artist_id(&response), Some("456"));
    assert!(!has_songs(&response));
    let view: Envelope = serde_json::from_str(r#"{"data":[{"type":"songs","id":"11",
        "attributes":{"name":"Łódź 音楽 — Дора"}}]}"#).unwrap();
    assert!(has_songs(&view));
    assert_eq!(linked_artist_id(&view), None);
}

impl Catalog {
    pub async fn page(self: &Arc<Self>, query: ViewQuery) -> Result<Arc<Page>, ApiError> {
        let mut collection = None;
        let mut groups = match query.clone() {
            ViewQuery::Search(term, library) => self.search(&term, library).await?,
            ViewQuery::Browse(region) => self.browse(&region).await?,
            ViewQuery::ForYou => self.home().await?,
            ViewQuery::Recent => vec![Group::resources(
                RECENTLY_PLAYED.into(),
                self.paged(&["me", "recent", "played"], &[("limit", "10")])
                    .await?,
                &self.store,
            )],
            ViewQuery::LibraryAlbums => vec![Group::resources(
                n_("Альбомы").into(),
                self.paged(&["me", "library", "albums"], &[("limit", "100")]).await?,
                &self.store,
            )],
            ViewQuery::LibraryPlaylists => return self.playlist_listing(false, |_| {}).await,
            ViewQuery::Radio => self.radio().await?,
            ViewQuery::LibrarySongs => return self.library_songs().await,
            ViewQuery::LibraryArtists => {
                let path = ["me", "library", "artists"];
                let data = match self.paged(&path, &[("limit", "100"), ("include", "catalog")]).await {
                    Ok(data) => data,
                    Err(ApiError::Unavailable | ApiError::Invalid) => self.paged(&path, &[("limit", "100")]).await?,
                    Err(error) => return Err(error),
                };
                let received = !data.is_empty();
                let group = Group::resources(n_("Исполнители").into(), data, &self.store);
                if received && group.collections.is_empty() {
                    return Err(ApiError::Invalid);
                }
                vec![group]
            }
            ViewQuery::Favorites(playlist) => self.favorites(&playlist).await?.groups(),
            ViewQuery::Collection(item) => {
                let (detail, groups) = self.collection(&item).await?;
                collection = Some(detail);
                groups
            }
            ViewQuery::ArtistSection(artist, section) => {
                let tracks = self
                    .paged(
                        &[
                            "catalog",
                            &artist.store,
                            "artists",
                            &artist.id,
                            "view",
                            section.api_view(),
                        ],
                        &[],
                    )
                    .await?;
                vec![Group::resources(
                    section.title().into(),
                    tracks,
                    &artist.store,
                )]
            }
        };
        if query == ViewQuery::LibraryArtists
            && let Some(previous) = self.cached_page(&query).await
        {
            let previous: HashMap<_, _> = previous.groups.iter().flat_map(|group| &group.collections)
                .map(|item| ((item.kind.as_str(), item.id.as_str()), item)).collect();
            for item in groups.iter_mut().flat_map(|group| &mut group.collections) {
                if item.art.is_none() && let Some(saved) = previous.get(&(item.kind.as_str(), item.id.as_str())) {
                    item.art = saved.art.clone();
                    item.artist_id = item.artist_id.take().or_else(|| saved.artist_id.clone());
                }
            }
        }
        let mut page = Page { groups, collection };
        if query == ViewQuery::ForYou {
            self.cached_releases(&mut page);
        }
        Ok(self.publish_page(query, Arc::new(page)))
    }

    pub(super) async fn browse(&self, region: &str) -> Result<Vec<Group>, ApiError> {
        let region = if region.is_empty() {
            &self.store
        } else {
            region
        };
        if !valid_store(region) {
            return Err(ApiError::Invalid);
        }
        let chart_path = ["catalog", region, "charts"];
        let charts = self.get::<Mapped<Vec<Chart>>>(
                &chart_path,
                &[("types", "songs,albums,playlists"), ("limit", "20")],
            );
        let (charts, editorial) = tokio::join!(charts, self.editorial(region));
        let mut groups = Vec::new();
        if !editorial.is_empty() {
            groups.push(Group { title: EDITORIAL.into(), tracks: Vec::new(), collections: editorial });
        }
        let mut charts = match charts {
            Ok(charts) => charts,
            Err(error) if groups.is_empty() => return Err(error),
            Err(_) => return Ok(groups),
        };
        for kind in ["playlists", "songs", "albums"] {
            for chart in charts.results.remove(kind).unwrap_or_default() {
                groups.push(Group::resources(chart.name, chart.data, region));
            }
        }
        Ok(groups)
    }

    pub(super) async fn editorial(&self, store: &str) -> Vec<Collection> {
        let feed = async {
            let response = self.client.get(format!("https://music.apple.com/{store}/new"))
                .send().await.ok()?.error_for_status().ok()?;
            let body = limited_body(response, 4 * 1024 * 1024).await.ok()?;
            String::from_utf8(body).ok()
        };
        let Ok(Some(html)) = tokio::time::timeout(Duration::from_secs(5), feed).await else {
            return Vec::new();
        };
        let mut entries = Vec::new();
        for field in html.split("href=\"").skip(1) {
            let Some(href) = field.split('"').next().and_then(public_music_url) else { continue };
            let Ok(url) = Url::parse(&href) else { continue };
            let Some(mut parts) = url.path_segments() else { continue };
            if parts.next() != Some(store) { continue; }
            let kind = match parts.next() { Some("album") => "albums", Some("playlist") => "playlists", _ => continue };
            let Some(id) = parts.next_back().filter(|id| id.len() <= 80 && !id.is_empty() &&
                id.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-'))) else { continue };
            let entry = (kind, id.to_owned());
            if !entries.contains(&entry) {
                entries.push(entry);
                if entries.len() == 12 { break; }
            }
        }
        let fetch = |kind| {
            let ids = entries.iter().filter(|(entry, _)| *entry == kind)
                .map(|(_, id)| id.as_str()).collect::<Vec<_>>().join(",");
            async move {
                if ids.is_empty() { return Vec::new(); }
                self.get::<Envelope>(&["catalog", store, kind], &[("ids", &ids)])
                    .await.map_or_else(|_| Vec::new(), |page| page.data)
            }
        };
        let (albums, playlists) = tokio::join!(fetch("albums"), fetch("playlists"));
        let mut collections: HashMap<_, _> = albums.into_iter().chain(playlists)
            .filter_map(|item| item.collection(store).map(|collection| ((item.kind, item.id), collection)))
            .collect();
        entries.into_iter().filter_map(|(kind, id)| collections.remove(&(kind.to_owned(), id))).collect()
    }

    pub(super) async fn home(&self) -> Result<Vec<Group>, ApiError> {
        let (recommendations, recent) = tokio::join!(
            self.recommendations(),
            self.get::<Envelope>(&["me", "recent", "played"], &[("limit", "10")]),
        );
        let mut groups = recommendations.unwrap_or_default();
        const RECENT: &str = RECENTLY_PLAYED;
        let mut fallback = None;
        groups.retain_mut(|group| {
            if group.title == RECENT || group.title.eq_ignore_ascii_case("Recently Played") {
                if fallback.is_none() {
                    group.title = RECENT.into();
                    fallback = Some(std::mem::take(group));
                }
                false
            } else {
                true
            }
        });
        let failed = recent.is_err();
        let recent = recent.ok().map(|page| Group::resources(RECENT.into(), page.data, &self.store))
            .filter(|group| !group.tracks.is_empty() || !group.collections.is_empty())
            .or(fallback);
        if let Some(recent) = recent {
            groups.insert(0, recent);
        } else if failed && groups.is_empty() {
            return Err(ApiError::Unavailable);
        }
        Ok(groups)
    }

    pub(super) async fn recommendations(&self) -> Result<Vec<Group>, ApiError> {
        let standard = endpoint(&["me", "recommendations"])?;
        let mut media = standard.clone();
        media.set_host(Some(MEDIA_CATALOG_HOST)).map_err(|_| ApiError::Invalid)?;
        self.home_shelves(media, standard).await
    }

    pub(super) async fn home_shelves(&self, media: Url, standard: Url) -> Result<Vec<Group>, ApiError> {
        // Prefer the web player's personalised mixes and stations. Older storefronts
        // may only support the original video request or the public endpoint.
        const WEB: &[(&str, &str)] = &[
            ("include", "contents"),
            ("extend[playlists]", "editorialVideo"),
            ("name", "listen-now"),
            ("platform", "web"),
            ("with", "library"),
            ("types", "albums,artists,library-albums,library-playlists,playlists,songs,stations"),
        ];
        for (url, query) in [(&media, WEB), (&media, &WEB[..2]), (&standard, &WEB[..1])] {
            let result = async {
                let page = self.get_url_cached(url.clone(), query).await?;
                let rows = self.collect_pages(page, url.host_str()).await?;
                self.read_shelves(rows, &standard).await
            }.await;
            match result {
                Ok(groups) if !groups.is_empty() || url == &standard => return Ok(groups),
                Err(ApiError::Invalid | ApiError::Unavailable) if url != &standard => continue,
                Err(err) => return Err(err),
                Ok(_) => continue,
            }
        }
        Ok(Vec::new())
    }

    async fn read_shelves(&self, rows: Vec<Resource>, standard: &Url) -> Result<Vec<Group>, ApiError> {
        let mut groups = Vec::new();
        let mut skipped = std::collections::BTreeMap::<String, usize>::new();
        for mut row in rows {
            let contents = match row.relationships.remove("contents") {
                Some(contents) if !contents.data.is_empty() => contents,
                _ if row.id.is_empty() => continue,
                _ => {
                    let mut url = standard.clone();
                    url.path_segments_mut().map_err(|_| ApiError::Invalid)?.extend([&row.id, "contents"]);
                    match self.get_url_cached::<Envelope>(url, &[]).await {
                        Ok(contents) => contents,
                        Err(err @ (ApiError::Authorization | ApiError::NoSession | ApiError::RateLimited)) => return Err(err),
                        Err(_) => continue,
                    }
                }
            };
            let title = row.attributes.title.map(|title| title.string)
                .filter(|text| !text.trim().is_empty())
                .unwrap_or_else(|| n_("Рекомендации Apple Music").into());
            let mut group = Group { title, ..Default::default() };
            for item in contents.data {
                if let Some(track) = item.track(&self.store) {
                    group.tracks.push(track);
                } else if let Some(collection) = item.collection(&self.store) {
                    group.collections.push(collection);
                } else {
                    // Bound both the size and cardinality of remote type labels in logs.
                    let kind = item.kind;
                    let label = if (1..=40).contains(&kind.len())
                        && kind.bytes().all(|b| b.is_ascii_lowercase() || b == b'-')
                        && (skipped.len() < 16 || skipped.contains_key(&kind))
                    { kind } else { "other".into() };
                    *skipped.entry(label).or_default() += 1;
                }
            }
            if !group.tracks.is_empty() || !group.collections.is_empty() {
                groups.push(group);
            }
        }
        if !skipped.is_empty() {
            crate::journal::info("home", format!("Unsupported shelf items by type: {skipped:?}"));
        }
        Ok(groups)
    }

    pub(super) async fn collection(&self, item: &Collection) -> Result<(Collection, Vec<Group>), ApiError> {
        let resolved;
        let relation = match item.kind.as_str() {
            "artist-of-song" => Some("artists"),
            "album-of-song" => Some("albums"),
            _ => None,
        };
        let item = if let Some(relation) = relation {
            let store = if valid_store(&item.store) {
                item.store.as_str()
            } else {
                &self.store
            };
            if relation == "artists" {
                let (mut artists, confirmed) = self.song_artists(item, store).await?;
                if artists.len() == 1 && confirmed {
                    resolved = artists.pop().ok_or(ApiError::Invalid)?;
                } else {
                    return Ok((item.clone(), vec![Group {
                        title: n_("Исполнители").into(), tracks: Vec::new(), collections: artists,
                    }]));
                }
            } else {
                let response: Envelope = self
                    .get(&["catalog", store, "songs", &item.id, relation], &[])
                    .await?;
                resolved = response.data.into_iter()
                    .find_map(|resource| resource.collection(store)).ok_or(ApiError::Unavailable)?;
            }
            &resolved
        } else {
            item
        };
        let linked;
        let item = if item.kind == "artists" && item.id.starts_with("r.") {
            let path = ["me", "library", "artists", &item.id, "catalog"];
            let request = self.get::<Envelope>(&path, &[]);
            linked = {
                let mut artist = item.clone();
                if let Ok(Ok(response)) = tokio::time::timeout(Duration::from_secs(4), request).await
                    && let Some(id) = linked_artist_id(&response)
                {
                    artist.id = id.to_owned();
                } else {
                    artist.kind = "library-artists".into();
                }
                artist
            };
            &linked
        } else {
            item
        };
        let id = item.id.as_str();
        let store = if valid_store(&item.store) { item.store.as_str() } else { &self.store };
        match item.kind.as_str() {
            "library-playlists" => {
                // Older library cards and search hits may lack canEdit. Fetch the
                // current title, cover and permission whenever the playlist opens.
                let path = ["me", "library", "playlists", id];
                let (first, detail) = tokio::join!(
                    self.playlist_track_page(id, 100),
                    self.get::<Envelope>(&path, &[]),
                );
                let current = detail.ok().and_then(|page| page.data.into_iter()
                    .find(|entry| entry.id == id && entry.kind == item.kind));
                let first = playlists::verified_tracks(id, first?, current.as_ref())?;
                let tracks = self.collect_pages(first, None).await?;
                let mut info = current.and_then(|entry| entry.collection(store))
                    .unwrap_or_else(|| item.clone());
                if let Some(local_art) = playlists::existing_custom_art(&info.id) {
                    info.art = Some(local_art);
                }
                info.track_count = u32::try_from(tracks.len()).ok();
                Ok((info, vec![Group::resources(n_("Треки").into(), tracks, store)]))
            }
            "library-albums" => {
                // The animated cover belongs to the catalog album behind the library one.
                let catalog_path = ["me", "library", "albums", id, "catalog"];
                let (tracks, catalog) = tokio::join!(
                    self.library_tracks(&item.kind, id),
                    self.with_motion(&catalog_path, &[]),
                );
                let tracks = tracks?;
                let mut detail = item.clone();
                detail.motion_square = detail.motion_square.take().or_else(|| {
                    catalog
                        .ok()
                        .and_then(|response| response.data.into_iter().next())
                        .and_then(|album| album.collection(store))
                        .and_then(|album| album.motion_square)
                });
                Ok((
                    detail,
                    vec![Group::resources(n_("Треки").into(), tracks, store)],
                ))
            }
            "library-artists" => {
                let albums = self
                    .paged(
                        &["me", "library", "artists", id, "albums"],
                        &[("limit", "100")],
                    )
                    .await?;
                Ok((
                    item.clone(),
                    vec![Group::resources("Альбомы".into(), albums, store)],
                ))
            }
            "artists" => {
                let path = ["catalog", store, "artists", id];
                let views = (
                    "views",
                    "top-songs,latest-release,full-albums,singles,appears-on-albums,similar-artists",
                );
                let mut url = endpoint(&path)?;
                url.set_host(Some(MEDIA_CATALOG_HOST))
                    .map_err(|_| ApiError::Invalid)?;
                let response: Envelope = match self
                    .request(
                        Method::GET,
                        url,
                    &[views, ("extend", "artistBio,origin,bornOrFormed,editorialVideo,editorialArtwork")],
                    )
                    .await
                {
                    Ok(response) => match decode(response).await {
                        Ok(artist) => artist,
                        Err(_) => self.get(&path, &[views]).await?,
                    },
                    Err(_) => self.get(&path, &[views]).await?,
                };
                let mut artist = response.data.into_iter().next().ok_or(ApiError::Invalid)?;
                let detail = artist.collection(store).unwrap_or_else(|| item.clone());
                let top = ArtistSection::TopSongs.api_view();
                if !artist.views.get(top).is_some_and(has_songs) {
                    let path = ["catalog", store, "artists", id, "view", top];
                    let songs = self.get::<Envelope>(&path, &[]);
                    if let Ok(Ok(view)) = tokio::time::timeout(Duration::from_secs(4), songs).await
                        && has_songs(&view)
                    {
                        artist.views.insert(top.to_owned(), view);
                    }
                }
                let mut groups = Vec::new();
                for (kind, label) in [
                    (
                        ArtistSection::TopSongs.api_view(),
                        ArtistSection::TopSongs.title(),
                    ),
                    ("latest-release", LATEST_RELEASE),
                    (
                        ArtistSection::Albums.api_view(),
                        ArtistSection::Albums.title(),
                    ),
                    (
                        ArtistSection::Singles.api_view(),
                        ArtistSection::Singles.title(),
                    ),
                    (
                        ArtistSection::AppearsOn.api_view(),
                        ArtistSection::AppearsOn.title(),
                    ),
                        (ArtistSection::SimilarArtists.api_view(), ArtistSection::SimilarArtists.title()),
                ] {
                    if let Some(view) = artist.views.remove(kind) {
                        groups.push(Group::resources(label.into(), view.data, store));
                    }
                }
                Ok((detail, groups))
            }
            "albums" => {
                let tracks_path = ["catalog", store, "albums", id, "tracks"];
                let album_path = ["catalog", store, "albums", id];
                let (tracks, details) = tokio::join!(
                    self.paged(&tracks_path, &[("limit", "100")]),
                    self.with_motion(
                        &album_path,
                        &[
                            ("views", "related-albums,other-versions"),
                            ("include", "artists")
                        ]
                    ),
                );
                let mut groups = vec![Group::resources(n_("Треки").into(), tracks?, store)];
                let mut detail = item.clone();
                if let Some(mut album) = details
                    .ok()
                    .and_then(|response| response.data.into_iter().next())
                {
                    let previous_motion = detail.motion_square.clone();
                    detail = album.collection(store).unwrap_or(detail);
                    if detail.motion_square.is_none() {
                        detail.motion_square = previous_motion;
                    }
                    if let Some(artists) = album.relationships.get("artists")
                        && detail.artist_credits.len() < artists.data.len()
                    {
                        let ids = artists.data.iter().filter(|artist| artist.kind == "artists" && !artist.id.is_empty())
                            .map(|artist| artist.id.as_str()).take(25).collect::<Vec<_>>();
                        if !ids.is_empty()
                            && let Ok(response) = self.get::<Envelope>(
                                &["catalog", store, "artists"], &[("ids", &ids.join(","))]
                            ).await
                        {
                            let credits = ids.into_iter().filter_map(|id| {
                                let artist = response.data.iter().find(|artist| artist.id == id)?;
                                (!artist.attributes.name.is_empty()).then(|| ArtistCredit {
                                    id: artist.id.clone(), name: artist.attributes.name.clone(),
                                })
                            }).collect::<Vec<_>>();
                            if credits.len() > detail.artist_credits.len() { detail.artist_credits = credits; }
                        }
                    }
                    if let Some(view) = album.views.remove("other-versions") {
                        groups.push(Group::resources(n_("Другие версии").to_owned(), view.data, store));
                    }
                    if let Some(credit) = detail.artist_credits.first() {
                        let releases_path = ["catalog", store, "artists", &credit.id, "albums"];
                        let releases = self.get::<Envelope>(
                            &releases_path,
                            &[("limit", "20")],
                        );
                        if let Ok(Ok(response)) = tokio::time::timeout(Duration::from_secs(2), releases).await {
                            let data = response.data.into_iter().filter(|release| release.id != id).collect();
                            groups.push(Group::resources(format!("{MORE_BY}{}", credit.name), data, store));
                        }
                    }
                    if let Some(view) = album.views.remove("related-albums") {
                        groups.push(Group::resources(YOU_MIGHT_LIKE.to_owned(), view.data, store));
                    }
                }
                Ok((detail, groups))
            }
            "playlists" => {
                let tracks_path = ["catalog", store, "playlists", id, "tracks"];
                let playlist_path = ["catalog", store, "playlists", id];
                let mut detail = item.clone();
                let tracks = if detail.motion_square.is_none() {
                    let (tracks, details) = tokio::join!(
                        self.paged(&tracks_path, &[("limit", "100")]),
                        self.with_motion(&playlist_path, &[]),
                    );
                    detail.motion_square = details
                        .ok()
                        .and_then(|response| response.data.into_iter().next())
                        .and_then(|playlist| playlist.collection(store))
                        .and_then(|playlist| playlist.motion_square);
                    tracks?
                } else {
                    self.paged(&tracks_path, &[("limit", "100")]).await?
                };
                Ok((
                    detail,
                    vec![Group::resources(n_("Треки").into(), tracks, store)],
                ))
            }
            _ => Err(ApiError::Invalid),
        }
    }

    /// An album or playlist with its animated cover. Only the media host answers with one, and
    /// the page matters more than the animation, so any refusal falls back to the plain request.
    /// Ask for editorial video only. Do not fetch an album's entire track list.
    pub async fn stage_motion(&self, id: &str) -> Result<Option<String>, ApiError> {
        if id.is_empty() || !id.bytes().all(|c| c.is_ascii_digit()) {
            return Ok(None);
        }
        let albums = self.with_motion(&["catalog", &self.store, "songs", id, "albums"], &[]).await?;
        let Some(album) = albums.data.into_iter().find(|a| a.kind == "albums") else {
            return Ok(None);
        };
        let album_id = album.id.clone();
        if let Some(url) = album.collection(&self.store).and_then(|a| a.motion_square) {
            return Ok(Some(url));
        }
        let detail = self.with_motion(&["catalog", &self.store, "albums", &album_id], &[]).await?;
        Ok(detail.data.into_iter().find_map(|r| r.collection(&self.store)?.motion_square))
    }

    async fn with_motion(&self, path: &[&str], query: &[(&str, &str)]) -> Result<Envelope, ApiError> {
        let mut url = endpoint(path)?;
        url.set_host(Some(MEDIA_CATALOG_HOST))
            .map_err(|_| ApiError::Invalid)?;
        let mut extended = query.to_vec();
        extended.push(("extend", "editorialVideo"));
        if let Ok(response) = self.request(Method::GET, url, &extended).await
            && let Ok(envelope) = decode(response).await
        {
            return Ok(envelope);
        }
        self.get(path, query).await
    }

    pub(super) async fn song_artists(&self, item: &Collection, store: &str) -> Result<(Vec<Collection>, bool), ApiError> {
        if !item.id.is_empty() && item.id.bytes().all(|byte| byte.is_ascii_digit()) {
            let song: Result<Envelope, _> = self
                .get(&["catalog", store, "songs", &item.id], &[("include", "artists")])
                .await;
            match song {
                Ok(song) => {
                    let artists = song.data.iter()
                        .filter_map(|song| song.relationships.get("artists"))
                        .flat_map(|artists| &artists.data)
                        .filter_map(|artist| artist.collection(store))
                        .collect::<Vec<_>>();
                    if !artists.is_empty() {
                        return Ok((artists, true));
                    }
                }
                Err(ApiError::Unavailable | ApiError::Invalid) => {}
                Err(error) => return Err(error),
            }
        }
        let response: Mapped<Envelope> = self.get(
            &["catalog", store, "search"],
            &[("term", item.name.trim()), ("types", "artists"), ("limit", "10")],
        ).await?;
        let name = item.name.trim().to_lowercase();
        let artists = response.results.get("artists").into_iter()
            .flat_map(|group| &group.data)
            .filter(|artist| artist.kind == "artists")
            .filter_map(|artist| artist.collection(store))
            .collect::<Vec<_>>();
        let exact = artists.iter().filter(|artist| artist.name.trim().to_lowercase() == name)
            .cloned().collect::<Vec<_>>();
        if exact.is_empty() { Ok((artists, false)) } else { Ok((exact, true)) }
    }
}
