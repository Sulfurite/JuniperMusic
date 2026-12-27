//! Write user playlists using the account's library IDs and storefront song IDs.

use super::*;
use serde_json::{Value, json};
use std::collections::HashSet;

const PLAYLISTS: &[&str] = &["me", "library", "playlists"];

fn valid_resource_id(id: &str) -> bool {
    !matches!(id, "" | "." | "..")
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_'))
}

pub(super) fn editable(item: &Resource) -> bool {
    item.kind == "library-playlists"
        && valid_resource_id(&item.id)
        && item.attributes.can_edit == Some(true)
}

fn check_duplicates(existing: &[Resource], incoming: &[String]) -> Result<(), ApiError> {
    let mut seen: HashSet<_> = existing.iter().filter_map(Resource::song_id).collect();
    if incoming.iter().any(|id| !seen.insert(id.as_str())) {
        return Err(ApiError::PlaylistDuplicate);
    }
    Ok(())
}

// Apple returns 404 for the tracks endpoint of an empty playlist. Only a
// separate, successful request for that exact playlist can disambiguate it
// from a deleted playlist. Preserve all other errors, including access denial.
pub(super) fn verified_tracks(
    id: &str,
    page: Option<Envelope>,
    current: Option<&Resource>,
) -> Result<Envelope, ApiError> {
    if let Some(page) = page {
        return Ok(page);
    }
    if current.is_some_and(|item| {
        item.id == id
            && editable(item)
            && item.attributes.track_count.unwrap_or(0) == 0
            && item.relationships.get("tracks").is_none_or(|tracks| {
                tracks.data.is_empty()
                    && tracks.next.is_none()
                    && tracks
                        .meta
                        .as_ref()
                        .and_then(|meta| meta.total)
                        .unwrap_or(0)
                        == 0
            })
    }) {
        Ok(Envelope::default())
    } else {
        Err(ApiError::Unavailable)
    }
}

fn playlist_tracks(ids: &[String]) -> Value {
    let songs: Vec<_> = ids
        .iter()
        .map(|id| json!({"id": id, "type": "songs"}))
        .collect();
    json!({ "data": songs })
}

fn new_playlist(name: &str, description: &str, ids: &[String]) -> Value {
    let mut body = json!({"attributes": {"name": name, "isPublic": false}});
    if !description.is_empty() {
        body["attributes"]["description"] = json!(description);
    }
    if !ids.is_empty() {
        body["relationships"] = json!({"tracks": playlist_tracks(ids)});
    }
    body
}

fn edit_url(id: &str) -> Result<Url, ApiError> {
    if !valid_resource_id(id) {
        return Err(ApiError::Invalid);
    }
    let mut url = endpoint(&["me", "library", "playlists", id])?;
    url.set_host(Some(MEDIA_CATALOG_HOST))
        .map_err(|_| ApiError::Invalid)?;
    Ok(url)
}

fn validate_order(count: usize, order: &[usize]) -> Result<(), ApiError> {
    let mut seen = HashSet::with_capacity(order.len());
    if order.iter().any(|&i| i >= count || !seen.insert(i)) {
        return Err(ApiError::Invalid);
    }
    Ok(())
}

// Apple's web player deletes *all* copies of an ID. For a repeated song,
// a multiple removal or a reorder, preserve each remaining occurrence by index.
#[derive(Debug, PartialEq)]
enum TrackChange<'a> {
    Remove(&'a str),
    Replace(Value),
}

fn track_change<'a>(
    original: &[Track],
    order: &[usize],
    current: &'a [Resource],
) -> Result<TrackChange<'a>, ApiError> {
    // The UI can omit videos and has no catalog ID for unlinked imports. They
    // must not disappear as a side effect of saving the songs we can display.
    if current.iter().any(|entry| {
        !valid_resource_id(&entry.id)
            || !entry
                .song_id()
                .is_some_and(|id| !id.is_empty() && id.bytes().all(|c| c.is_ascii_digit()))
    }) {
        return Err(ApiError::PlaylistUnsupported);
    }
    if original.len() != current.len()
        || original
            .iter()
            .zip(current)
            .any(|(track, item)| item.song_id() != Some(track.id.as_str()))
    {
        return Err(ApiError::PlaylistChanged);
    }

    if order.len() + 1 == current.len() && order.is_sorted() {
        let index = order
            .iter()
            .enumerate()
            .position(|(i, &source)| i != source)
            .unwrap_or(order.len());
        let removed = &current[index];
        if removed.kind == "library-songs"
            && current.iter().enumerate().all(|(i, song)| {
                i == index || (song.id != removed.id && song.song_id() != removed.song_id())
            })
        {
            return Ok(TrackChange::Remove(&removed.id));
        }
    }
    let data: Vec<_> = order
        .iter()
        .map(|&i| {
            let item = &current[i];
            json!({"id": item.id, "type": item.kind})
        })
        .collect();
    Ok(TrackChange::Replace(json!({ "data": data })))
}

impl Catalog {
    pub(super) async fn playlist_track_page(
        &self,
        id: &str,
        limit: u32,
    ) -> Result<Option<Envelope>, ApiError> {
        if !valid_resource_id(id) {
            return Err(ApiError::Invalid);
        }
        let url = endpoint(&["me", "library", "playlists", id, "tracks"])?;
        let response = self
            .authorized(Method::GET, url)
            .query(&[("limit", limit)])
            .send()
            .await
            .map_err(network_error)?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        decode(checked_response(response)?).await.map(Some)
    }

    // The library list omits trackCount. Ask for the first item only and read
    // meta.total, including for playlists containing songs without album art.
    pub(super) async fn playlist_track_count(&self, item: &Collection) -> Result<u32, ApiError> {
        match self.playlist_track_page(&item.id, 1).await? {
            Some(page) => page
                .meta
                .and_then(|m| m.total)
                .or_else(|| page.next.is_none().then_some(page.data.len() as u32))
                .ok_or(ApiError::Invalid),
            None if item.can_edit => Ok(0),
            None => Err(ApiError::Unavailable),
        }
    }

    pub async fn editable_playlists(
        self: &Arc<Self>,
        preview: impl Fn(Vec<Collection>),
    ) -> Result<Vec<Collection>, ApiError> {
        let editable = |page: Arc<Page>| {
            page.groups
                .iter()
                .flat_map(|group| &group.collections)
                .filter(|item| item.kind == "library-playlists" && item.can_edit)
                .cloned()
                .collect()
        };
        self.playlist_listing(false, |page| preview(editable(page)))
            .await
            .map(editable)
    }

    // Resolve the entire batch before writing. A missing equivalent must not leave a
    // partially filled playlist or silently drop a song when copying across regions.
    async fn playlist_song_ids(&self, tracks: Vec<Track>) -> Result<Vec<String>, ApiError> {
        let mut ids = Vec::with_capacity(tracks.len());
        for track in tracks {
            ids.push(self.resolve(track).await?.id);
        }
        Ok(ids)
    }

    pub async fn create_playlist(
        &self,
        name: &str,
        description: &str,
        tracks: Vec<Track>,
    ) -> Result<Collection, ApiError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(ApiError::Invalid);
        }
        let ids = self.playlist_song_ids(tracks).await?;
        let body = new_playlist(name, description.trim(), &ids);
        let request = self
            .authorized(Method::POST, endpoint(PLAYLISTS)?)
            .json(&body);
        let response = self.write_playlist(None, request).await?;
        let created: Envelope = decode(response)
            .await
            .map_err(|_| ApiError::PlaylistUnconfirmed)?;
        let mut item = created
            .data
            .iter()
            .find(|item| item.kind == "library-playlists" && valid_resource_id(&item.id))
            .and_then(|item| item.collection(&self.store))
            .ok_or(ApiError::PlaylistUnconfirmed)?;
        item.track_count = u32::try_from(ids.len()).ok();
        Ok(item)
    }

    pub async fn append_playlist(
        &self,
        id: &str,
        tracks: Vec<Track>,
        allow_duplicates: bool,
    ) -> Result<usize, ApiError> {
        if !valid_resource_id(id) || tracks.is_empty() {
            return Err(ApiError::Invalid);
        }
        let ids = self.playlist_song_ids(tracks).await?;
        let _guard = self.playlist_write.lock().await;
        let mut target = self
            .editable_playlist(id, endpoint(&["me", "library", "playlists", id])?)
            .await?;
        if !allow_duplicates {
            // A relationship can contain just an href. Empty data without a next
            // link is ambiguous, so check the tracks endpoint in that case.
            let first = if target
                .relationships
                .get("tracks")
                .is_some_and(|page| !page.data.is_empty() || page.next.is_some())
            {
                target.relationships.remove("tracks").unwrap()
            } else {
                verified_tracks(id, self.playlist_track_page(id, 100).await?, Some(&target))?
            };
            let existing = self.collect_pages(first, None).await?;
            check_duplicates(&existing, &ids)?;
        }
        let url = endpoint(&["me", "library", "playlists", id, "tracks"])?;
        let request = self
            .authorized(Method::POST, url)
            .json(&playlist_tracks(&ids));
        self.write_playlist(Some(id), request).await?;
        Ok(ids.len())
    }

    // The picker or open page can be stale. Recheck permission before writing,
    // even on duplicate confirmation.
    async fn editable_playlist(&self, id: &str, url: Url) -> Result<Resource, ApiError> {
        let response: Envelope = decode(self.request(Method::GET, url, &[]).await?).await?;
        response
            .data
            .into_iter()
            .find(|item| item.id == id && editable(item))
            .ok_or(ApiError::PlaylistReadOnly)
    }

    pub async fn update_playlist_info(
        &self,
        id: &str,
        name: &str,
        description: &str,
    ) -> Result<(), ApiError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(ApiError::Invalid);
        }
        let url = edit_url(id)?;
        let _guard = self.playlist_write.lock().await;
        self.editable_playlist(id, url.clone()).await?;
        let request = self
            .authorized(Method::PATCH, url)
            .json(&json!({"attributes": {"name": name, "description": description}}));
        self.write_playlist(Some(id), request).await?;
        Ok(())
    }

    pub async fn update_playlist_tracks(
        &self,
        id: &str,
        original: Vec<Track>,
        order: Vec<usize>,
    ) -> Result<(), ApiError> {
        let mut url = edit_url(id)?;
        validate_order(original.len(), &order)?;
        if order.iter().copied().eq(0..original.len()) {
            return Ok(());
        }
        let _guard = self.playlist_write.lock().await;
        let target = self.editable_playlist(id, url.clone()).await?;
        url.path_segments_mut()
            .map_err(|_| ApiError::Invalid)?
            .push("tracks");
        let first = decode(
            self.request(Method::GET, url.clone(), &[("limit", "100")])
                .await?,
        )
        .await?;
        let current = self.collect_pages(first, Some(MEDIA_CATALOG_HOST)).await?;
        let change = if target
            .attributes
            .track_count
            .is_some_and(|count| count as usize != current.len())
        {
            Err(ApiError::PlaylistChanged)
        } else {
            track_change(&original, &order, &current)
        };
        if matches!(change, Err(ApiError::PlaylistChanged)) {
            self.forget_library(FavoriteKind::Playlist, Some(id)).await;
        }
        let request = match change? {
            TrackChange::Remove(song_id) => self
                .authorized(Method::DELETE, url)
                .query(&[("ids[library-songs]", song_id), ("mode", "all")])
                .header(reqwest::header::CONTENT_LENGTH, "0")
                .body(Vec::new()),
            TrackChange::Replace(body) => self.authorized(Method::PUT, url).json(&body),
        };
        self.write_playlist(Some(id), request).await?;
        Ok(())
    }

    // Never replay a playlist mutation against a second host
    // after a timeout or server error: Apple may already have applied the change.
    async fn write_playlist(
        &self,
        playlist: Option<&str>,
        request: reqwest::RequestBuilder,
    ) -> Result<Response, ApiError> {
        self.check_rate_limit().await?;
        let result = match request.send().await {
            Ok(response) if response.status() == StatusCode::TOO_MANY_REQUESTS => {
                self.record_rate_limit(response.headers());
                Err(ApiError::RateLimited)
            }
            Ok(response) if response.status().is_server_error() => {
                Err(ApiError::PlaylistUnconfirmed)
            }
            Ok(response)
                if matches!(
                    response.status(),
                    StatusCode::CONFLICT | StatusCode::PRECONDITION_FAILED
                ) =>
            {
                Err(ApiError::PlaylistChanged)
            }
            Ok(response) => checked_response(response),
            Err(error) if error.is_connect() => {
                crate::journal::warn("playlists", format!("write failed: {}", format_error_chain(&error)));
                Err(ApiError::Network)
            }
            Err(error) => {
                crate::journal::warn("playlists", format!("write unconfirmed: {}", format_error_chain(&error)));
                Err(ApiError::PlaylistUnconfirmed)
            }
        };
        if matches!(
            result,
            Ok(_) | Err(ApiError::PlaylistUnconfirmed | ApiError::PlaylistChanged)
        ) {
            self.forget_library(FavoriteKind::Playlist, playlist).await;
            if playlist.is_some() {
                self.forget_favorites();
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resource(value: Value) -> Resource {
        serde_json::from_value(value).unwrap()
    }

    fn playlist(id: &str) -> Resource {
        resource(json!({
            "id": id, "type": "library-playlists",
            "attributes": {"name": "Night", "canEdit": true, "description": {"standard": "Mix"}}
        }))
    }

    fn song(library_id: &str, catalog_id: &str) -> Resource {
        resource(json!({
            "id": library_id, "type": "library-songs",
            "attributes": {"playParams": {"catalogId": catalog_id}}
        }))
    }

    fn displayed(items: &[Resource]) -> Vec<Track> {
        items.iter().filter_map(|item| item.track("us")).collect()
    }

    #[test]
    fn missing_tracks_are_empty_only_for_a_confirmed_empty_playlist() {
        let mut current = playlist("p.A");
        assert!(
            verified_tracks("p.A", None, Some(&current))
                .unwrap()
                .data
                .is_empty()
        );
        assert!(verified_tracks("p.other", None, Some(&current)).is_err());
        assert!(verified_tracks("p.A", None, None).is_err());
        current.attributes.can_edit = Some(false);
        assert!(verified_tracks("p.A", None, Some(&current)).is_err());
        current.attributes.can_edit = Some(true);
        current.attributes.track_count = Some(1);
        assert!(verified_tracks("p.A", None, Some(&current)).is_err());
        current.attributes.track_count = None;
        current.relationships.insert(
            "tracks".into(),
            serde_json::from_value(json!({"meta":{"total": 12}})).unwrap(),
        );
        assert!(verified_tracks("p.A", None, Some(&current)).is_err());
    }

    #[test]
    fn direct_deletion_requires_one_unique_omission_in_the_original_order() {
        let current = [song("i.A", "1"), song("i.B", "2"), song("i.C", "3")];
        let tracks = displayed(&current);
        for (order, removed) in [([1, 2], "i.A"), ([0, 2], "i.B"), ([0, 1], "i.C")] {
            assert_eq!(
                track_change(&tracks, &order, &current),
                Ok(TrackChange::Remove(removed))
            );
        }
        assert_eq!(
            track_change(&tracks[..1], &[], &current[..1]),
            Ok(TrackChange::Remove("i.A"))
        );
        assert_eq!(
            track_change(&tracks, &[2, 0], &current),
            Ok(TrackChange::Replace(json!({
                "data": [{"id":"i.C","type":"library-songs"}, {"id":"i.A","type":"library-songs"}]
            })))
        );
        assert_eq!(
            track_change(&tracks, &[1], &current),
            Ok(TrackChange::Replace(json!({
                "data": [{"id":"i.B","type":"library-songs"}]
            })))
        );
    }

    #[test]
    fn reordering_or_removing_a_duplicate_uses_exact_library_occurrences() {
        for second in ["i.A", "i.Other"] {
            let current = [song("i.A", "1"), song("i.B", "2"), song(second, "1")];
            let tracks = displayed(&current);
            assert_eq!(
                track_change(&tracks, &[1, 2], &current),
                Ok(TrackChange::Replace(json!({
                    "data": [{"id":"i.B","type":"library-songs"}, {"id":second,"type":"library-songs"}]
                })))
            );
            assert_eq!(
                track_change(&tracks, &[2, 0, 1], &current),
                Ok(TrackChange::Replace(json!({
                    "data": [{"id":second,"type":"library-songs"}, {"id":"i.A","type":"library-songs"},
                             {"id":"i.B","type":"library-songs"}]
                })))
            );
        }
    }

    #[test]
    fn stale_unmapped_and_filtered_rows_prevent_playlist_replacement() {
        let current = [song("i.A", "1"), song("i.B", "2")];
        let mut tracks = displayed(&current);
        tracks.swap(0, 1);
        assert_eq!(
            track_change(&tracks, &[0], &current),
            Err(ApiError::PlaylistChanged)
        );
        assert_eq!(
            track_change(&tracks, &[0], &current[..1]),
            Err(ApiError::PlaylistChanged)
        );
        for unsupported in [
            resource(json!({"type": "library-music-videos", "id": "i.V"})),
            resource(json!({"type": "library-songs", "id": "i.Local"})),
            song("", "2"),
        ] {
            let entries = [song("i.A", "1"), unsupported];
            assert_eq!(
                track_change(&displayed(&entries), &[], &entries),
                Err(ApiError::PlaylistUnsupported)
            );
        }
    }

    #[test]
    fn edit_addresses_are_restricted_and_descriptions_keep_their_full_text() {
        assert_eq!(
            edit_url("p.A").unwrap().as_str(),
            "https://amp-api.music.apple.com/v1/me/library/playlists/p.A"
        );
        assert_eq!(edit_url("../songs"), Err(ApiError::Invalid));
        let description = "My <3 mix\n  Night & day";
        let item = resource(json!({
            "type": "library-playlists", "id": "p.A", "attributes": {
                "canEdit": true, "name": "A", "description": {"standard": description, "short": "My"}
            }
        }));
        assert_eq!(
            item.collection("us").unwrap().editorial_summary.as_deref(),
            Some(description)
        );
    }

    #[test]
    fn only_editable_library_playlists_are_destinations() {
        let mut item = playlist("p.ex-4");
        assert!(editable(&item));
        let card = item.collection("us").unwrap();
        assert_eq!(card.name, "Night");
        assert!(card.can_edit);
        assert_eq!(card.editorial_summary.as_deref(), Some("Mix"));
        for id in ["", ".", "..", "p.example/../other", "p.example?tracks"] {
            assert!(!editable(&playlist(id)));
        }
        item.kind = "playlists".into();
        assert!(!editable(&item));
        assert!(!item.collection("us").unwrap().can_edit);
        item.kind = "library-playlists".into();
        for can_edit in [Some(false), None] {
            item.attributes.can_edit = can_edit;
            assert!(!editable(&item));
            assert!(!item.collection("us").unwrap().can_edit);
        }
    }

    #[test]
    fn duplicate_check_uses_catalog_ids_and_preserves_a_batch_for_confirmation() {
        let existing = [
            resource(json!({"type": "songs", "id": "1"})),
            resource(json!({"type": "library-songs", "id": "i.1",
                "attributes": {"playParams": {"catalogId": "2"}}})),
            resource(json!({"type": "library-songs", "id": "i.2",
                "relationships": {"catalog": {"data": [{"type": "songs", "id": "3"}]}}})),
            resource(json!({"type": "music-videos", "id": "4"})),
        ];
        assert_eq!(
            check_duplicates(&existing, &["4".into(), "5".into()]),
            Ok(())
        );
        for id in ["1", "2", "3", "4"] {
            assert_eq!(
                check_duplicates(&existing, &["4".into(), id.into()]),
                Err(ApiError::PlaylistDuplicate)
            );
        }
    }

    #[test]
    fn private_creation_and_append_use_apples_distinct_body_shapes() {
        let ids = ["42".into(), "12".into(), "42".into()];
        let tracks = json!({"data": [
            {"id": "42", "type": "songs"}, {"id": "12", "type": "songs"}, {"id": "42", "type": "songs"}
        ]});
        assert_eq!(playlist_tracks(&ids), tracks);
        assert_eq!(
            new_playlist("A", "B", &ids),
            json!({
                "attributes": {"name": "A", "description": "B", "isPublic": false},
                "relationships": {"tracks": tracks}
            })
        );
        assert_eq!(
            new_playlist("A", "", &[]),
            json!({"attributes": {"name": "A", "isPublic": false}})
        );
    }

    fn test_catalog(dir: &std::path::Path) -> Arc<Catalog> {
        let tokens = Tokens {
            developer_token: "test".into(),
            media_user_token: "test".into(),
        };
        Arc::new(Catalog {
            // A closed local proxy keeps a cache miss entirely offline.
            client: Client::builder()
                .proxy(reqwest::Proxy::all("http://127.0.0.1:0").unwrap())
                .timeout(Duration::from_secs(2))
                .build()
                .unwrap(),
            auth: std::sync::RwLock::new(AuthHeaders::from_tokens(&tokens, 1).unwrap()),
            token_refresh: tokio::sync::Mutex::default(),
            token_refresher: None,
            rate_limit_until: Mutex::default(),
            get_cache: Mutex::default(),
            retry_base: Duration::from_millis(1),
            store: "us".into(),
            language: None,
            languages: vec![],
            pages: Mutex::default(),
            playlist_load: tokio::sync::Mutex::default(),
            playlist_write: tokio::sync::Mutex::default(),
            library_songs_load: tokio::sync::Mutex::default(),
            library_generation: std::sync::atomic::AtomicU64::new(1),
            playlist_generation: std::sync::atomic::AtomicU64::new(1),
            library_cache: dir.join("old-songs.json"),
            cache_folder: Some(dir.into()),
            favorites: Mutex::default(),
        })
    }

    #[tokio::test]
    async fn playlist_grid_and_picker_reuse_memory_and_the_account_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = test_catalog(dir.path());
        let query = ViewQuery::LibraryPlaylists;
        let mut item = playlist("p.mine").collection("us").unwrap();
        item.track_count = Some(7);
        let mut other = item.clone();
        other.id = "p.other".into();
        other.can_edit = false;
        let page = Arc::new(Page {
            groups: vec![Group {
                collections: vec![item.clone(), other],
                ..Default::default()
            }],
            collection: None,
        });
        save_snapshot(&dir.path().join(query.cache_name()), &page).unwrap();
        let first = catalog.page(query.clone()).await.unwrap();
        assert_eq!(first.groups[0].collections, page.groups[0].collections);
        for _ in 0..5 {
            let next = catalog
                .playlist_listing(false, |_| panic!("unexpected fetch"))
                .await
                .unwrap();
            assert!(Arc::ptr_eq(&first, &next));
            assert_eq!(
                catalog
                    .editable_playlists(|_| panic!("unexpected fetch"))
                    .await
                    .unwrap(),
                [item.clone()]
            );
        }
        catalog.forget_library(FavoriteKind::Song, None).await;
        let restarted = test_catalog(dir.path());
        assert_eq!(restarted.editable_playlists(|_| {}).await.unwrap(), [item]);
        // A manual refresh bypasses the valid cache but a network failure keeps it usable.
        let seen = std::cell::Cell::new(false);
        assert!(
            catalog
                .playlist_listing(true, |page| seen.set(Arc::ptr_eq(&first, &page)))
                .await
                .is_err()
        );
        assert!(seen.get());
        assert!(Arc::ptr_eq(&first, &catalog.page(query).await.unwrap()));
    }

    #[tokio::test]
    async fn old_disk_playlist_snapshot_stays_stale_when_reopened() {
        let dir = tempfile::tempdir().unwrap();
        let query = ViewQuery::LibraryPlaylists;
        let path = dir.path().join(query.cache_name());
        save_snapshot(
            &path,
            &Page {
                groups: vec![Group::default()],
                collection: None,
            },
        )
        .unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - PLAYLIST_TTL - Duration::from_secs(2))
            .unwrap();
        let catalog = test_catalog(dir.path());
        for _ in 0..2 {
            let seen = std::cell::Cell::new(false);
            let result = catalog
                .playlist_listing(false, |page| seen.set(page.groups.len() == 1))
                .await;
            assert!(result.is_err() && seen.get());
        }
    }

    #[tokio::test]
    async fn playlist_write_invalidates_library_and_only_the_changed_detail() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = test_catalog(dir.path());
        let detail = |id| ViewQuery::Collection(Box::new(playlist(id).collection("us").unwrap()));
        for query in [
            ViewQuery::LibraryPlaylists,
            ViewQuery::LibraryAlbums,
            ViewQuery::LibrarySongs,
            detail("p.1"),
            detail("p.2"),
        ] {
            let collection = match &query {
                ViewQuery::Collection(item) => Some(item.as_ref().clone()),
                _ => None,
            };
            let page = Arc::new(Page {
                collection,
                ..Page::default()
            });
            save_snapshot(&dir.path().join(query.cache_name()), &page).unwrap();
            catalog.remember(query, page);
        }
        catalog
            .forget_library(FavoriteKind::Playlist, Some("p.1"))
            .await;
        for query in [ViewQuery::LibraryPlaylists, detail("p.1")] {
            assert!(catalog.cached_page(&query).await.is_none());
        }
        catalog.pages.lock().unwrap().clear();
        for query in [ViewQuery::LibraryAlbums, ViewQuery::LibrarySongs] {
            assert!(catalog.cached_page(&query).await.is_some());
        }
        let reopened = catalog.cached_page(&detail("p.2")).await.unwrap();
        assert!(reopened.collection.as_ref().unwrap().can_edit);

        assert_eq!(
            catalog.create_playlist("   ", "", vec![]).await,
            Err(ApiError::Invalid)
        );
        assert_eq!(
            catalog.append_playlist("p.1", vec![], false).await,
            Err(ApiError::Invalid)
        );
        let valid = Track {
            id: "42".into(),
            ..Track::default()
        };
        assert_eq!(
            catalog.update_playlist_info("p.1", "    ", "desc").await,
            Err(ApiError::Invalid)
        );
        let tracks = vec![valid.clone(), valid.clone()];
        for order in [vec![0, 0], vec![2], vec![usize::MAX]] {
            assert_eq!(
                catalog
                    .update_playlist_tracks("p.1", tracks.clone(), order)
                    .await,
                Err(ApiError::Invalid)
            );
        }
        assert_eq!(
            catalog
                .update_playlist_tracks("p.1", tracks, vec![0, 1])
                .await,
            Ok(())
        );
        assert_eq!(
            catalog
                .append_playlist("p.1", vec![valid, Track::default()], true)
                .await,
            Err(ApiError::Region)
        );
    }
}
