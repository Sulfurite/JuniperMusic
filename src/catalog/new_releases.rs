//! What the artists of the listener's library put out lately.

use super::*;

/// How long a release counts as new.
const RECENT_DAYS: i64 = 90;
/// Artists asked about in one request, and in all. A bigger library is sampled.
const PER_REQUEST: usize = 25;
const MAX_ARTISTS: usize = 150;
const SHOWN: usize = 20;

#[derive(Default)]
pub(super) struct Releases {
    refreshed: Option<Instant>,
    attempted: Option<Instant>,
    cursor: usize,
    albums: Vec<Collection>,
}

impl Releases {
    fn batch(&mut self, ids: &[String]) -> Vec<String> {
        if ids.is_empty() {
            return Vec::new();
        }
        let start = self.cursor % ids.len();
        let count = ids.len().min(MAX_ARTISTS);
        self.cursor = (start + count) % ids.len();
        ids.iter()
            .cycle()
            .skip(start)
            .take(count)
            .cloned()
            .collect()
    }
}

impl Catalog {
    pub(super) fn cached_releases(&self, page: &mut Page) {
        if let Ok(cache) = self.releases.try_lock()
            && !cache.albums.is_empty()
        {
            insert_shelf(page, cache.albums.clone());
        }
    }

    /// Called only after Home has already been delivered to the UI.
    pub(crate) async fn home_with_releases(&self, base: &Arc<Page>) -> Option<Arc<Page>> {
        let mut cache = self.releases.lock().await;
        let today = time::OffsetDateTime::now_utc().date();
        let oldest = today.saturating_sub(time::Duration::days(RECENT_DAYS));
        if cache
            .refreshed
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(3600))
            && cache
                .attempted
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(60))
        {
            cache.attempted = Some(Instant::now());
            let recent =
                tokio::time::timeout(Duration::from_secs(6), self.new_releases(&mut cache)).await;
            if let Ok(Ok(found)) = recent {
                cache.albums.extend(found);
                cache.refreshed = Some(Instant::now());
            }
        }
        cache.albums = newest(
            std::mem::take(&mut cache.albums),
            &oldest.to_string(),
            &today.to_string(),
        );
        if base
            .groups
            .iter()
            .find(|g| g.title == NEW_RELEASES)
            .map_or(&[][..], |g| g.collections.as_slice())
            == cache.albums.as_slice()
        {
            return None;
        }
        let mut page = (**base).clone();
        insert_shelf(&mut page, cache.albums.clone());
        drop(cache);
        let updated = Arc::new(page);
        // A later reload must not have its cache overwritten by an older request.
        let mut pages = self.pages.lock().unwrap();
        let (_, current) = pages.get_mut(&ViewQuery::ForYou)?;
        if !Arc::ptr_eq(current, base) {
            return None;
        }
        *current = updated.clone();
        Some(updated)
    }

    async fn new_releases(&self, cache: &mut Releases) -> Result<Vec<Collection>, ApiError> {
        let artists = self
            .paged(
                &["me", "library", "artists"],
                &[("limit", "100"), ("include", "catalog")],
            )
            .await?;
        let mut ids: Vec<_> = artists
            .iter()
            .filter_map(|artist| {
                let id = &artist.relationships.get("catalog")?.data.first()?.id;
                (!id.is_empty() && id.bytes().all(|c| c.is_ascii_digit())).then(|| id.clone())
            })
            .collect();
        ids.sort_unstable();
        ids.dedup();
        let batch = cache.batch(&ids);
        let mut found = Vec::new();
        // Keep requests bounded. A rate limit or expired session stops this pass.
        for chunk in batch.chunks(PER_REQUEST) {
            let ids = chunk.join(",");
            let path = ["catalog", self.store.as_str(), "artists"];
            match self
                .get::<Envelope>(&path, &[("ids", &ids), ("views", "latest-release")])
                .await
            {
                Ok(page) => found.extend(
                    page.data
                        .into_iter()
                        .filter_map(|mut artist| artist.views.remove("latest-release"))
                        .flat_map(|view| view.data)
                        .filter_map(|release| release.collection(&self.store)),
                ),
                Err(ApiError::Invalid | ApiError::Unavailable) => continue,
                Err(err) => return Err(err),
            }
        }
        Ok(found)
    }
}

fn insert_shelf(page: &mut Page, albums: Vec<Collection>) {
    page.groups.retain(|group| group.title != NEW_RELEASES);
    if albums.is_empty() {
        return;
    }
    // HomeSection retains its group index while the request is in flight.
    page.groups.push(Group {
        title: NEW_RELEASES.into(),
        tracks: Vec::new(),
        collections: albums,
    });
}

/// The releases dated from `oldest` to `today` (`YYYY-MM-DD`), newest first, each once.
fn newest(mut releases: Vec<Collection>, oldest: &str, today: &str) -> Vec<Collection> {
    releases.retain(|release| {
        !release.id.is_empty()
            && release.release_date.len() == 10
            && time::Date::parse(
                &release.release_date,
                &time::format_description::well_known::Iso8601::DATE,
            )
            .is_ok()
            && release.release_date.as_str() >= oldest
            && release.release_date.as_str() <= today
    });
    releases.sort_by(|a, b| b.release_date.cmp(&a.release_date));
    let mut seen = std::collections::HashSet::new();
    releases.retain(|release| seen.insert(release.id.clone()));
    releases.truncate(SHOWN);
    releases
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn stale_home_cannot_overwrite_a_newer_page() {
        let catalog = super::super::api::resilience_tests::mock_catalog(None);
        let old = Arc::new(Page::default());
        let current = Arc::new(Page::default());
        catalog.remember(ViewQuery::ForYou, current.clone());
        {
            let mut releases = catalog.releases.lock().await;
            releases.refreshed = Some(Instant::now());
            releases.albums.push(Collection {
                id: "77".into(),
                release_date: time::OffsetDateTime::now_utc().date().to_string(),
                ..Default::default()
            });
        }
        assert!(catalog.home_with_releases(&old).await.is_none());
        let page = catalog.cached_page(&ViewQuery::ForYou).await.unwrap();
        assert!(Arc::ptr_eq(&page, &current));
        let updated = catalog.home_with_releases(&current).await.unwrap();
        assert_eq!(updated.groups[0].collections[0].id, "77");
        assert!(catalog.home_with_releases(&updated).await.is_none());
    }

    #[test]
    fn release_batches_rotate_and_shelves_do_not_duplicate() {
        let ids = (0..201).map(|id| id.to_string()).collect::<Vec<_>>();
        let mut cache = Releases::default();
        assert_eq!(cache.batch(&ids), ids[..150]);
        assert_eq!(&cache.batch(&ids)[..51], &ids[150..]);
        let mut page = Page::default();
        page.groups.push(Group {
            title: RECENTLY_PLAYED.into(),
            ..Default::default()
        });
        page.groups.push(Group {
            title: "Fixed section".into(),
            ..Default::default()
        });
        let album = |id: &str, date: &str| Collection {
            id: id.into(),
            release_date: date.into(),
            ..Default::default()
        };
        let albums = newest(
            vec![
                album("a", "2026-12-01"),
                album("a", "2026-12-01"),
                album("xx", "2026-12-0z"),
                album("b", "2026-12-03"),
                album("c", "2027-01-01"),
                album("d", "2025-01-01"),
            ],
            "2026-12-01",
            "2026-12-28",
        );
        assert_eq!(
            albums.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(),
            ["b", "a"]
        );
        insert_shelf(&mut page, albums.clone());
        insert_shelf(&mut page, albums);
        assert_eq!(page.groups.len(), 3);
        assert_eq!(page.groups[1].title, "Fixed section");
        assert_eq!(page.groups[2].title, NEW_RELEASES);
        insert_shelf(&mut page, vec![]);
        assert_eq!(page.groups.len(), 2);
    }
}
