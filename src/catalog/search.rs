//! Search in the catalogue and the library.

use super::*;

impl Catalog {
    pub(super) async fn search(&self, term: &str, library: bool) -> Result<Vec<Group>, ApiError> {
        let catalog = ["catalog", self.store.as_str(), "search"];
        let kinds = search_kinds(library).iter().map(|(kind, _)| *kind).collect::<Vec<_>>().join(",");
        let query = [("term", term), ("types", kinds.as_str()), ("limit", "25"), ("with", "topResults")];
        if library {
            let response: Mapped<Envelope> = self.get(&["me", "library", "search"], &query[..3]).await?;
            return Ok(search_groups(response.results, true, &self.store));
        }
        let response: Mapped<Envelope> = self.get(&catalog, &query).await?;
        let mut groups = search_groups(response.results, false, &self.store);
        let term = term.trim().to_lowercase();
        if term.chars().count() >= 2 {
            // Search must not wait on a network call for history. Use the same
            // account's in-memory snapshots, built by the normal page loads.
            let (songs, recent) = {
                let pages = self.pages.lock().unwrap();
                (pages.get(&ViewQuery::LibrarySongs).map(|p| p.1.clone()),
                 pages.get(&ViewQuery::Recent).or_else(|| pages.get(&ViewQuery::ForYou)).map(|p| p.1.clone()))
            };
            let index = self.search_index.clone();
            if songs.is_none() && recent.is_none() { return Ok(groups); }
            let mut group = groups.iter_mut().find(|g| g.title == n_("Песни"));
            let found = group.as_deref_mut().map_or_else(Vec::new, |g| std::mem::take(&mut g.tracks));
            let ranked = tokio::task::spawn_blocking(move || {
                index.lock().unwrap().rank(found, songs.as_ref(), recent.as_deref(), &term)
            }).await.map_err(|_| ApiError::Unavailable)?;
            if let Some(group) = group {
                group.tracks = ranked;
            } else if !ranked.is_empty() {
                groups.push(Group { title: n_("Песни").into(), tracks: ranked, ..Default::default() });
            }
        }
        Ok(groups)
    }
}

#[derive(Default)]
pub(super) struct LibraryIndex {
    page: std::sync::Weak<Page>,
    labels: Vec<(String, String)>,
}

impl LibraryIndex {
    fn rank(&mut self, mut found: Vec<Track>, songs: Option<&Arc<Page>>, recent: Option<&Page>, term: &str) -> Vec<Track> {
        if songs.is_none() { *self = Self::default(); }
        if let Some(page) = songs && !self.page.ptr_eq(&Arc::downgrade(page)) {
            self.labels = page.groups.iter().flat_map(|g| &g.tracks)
                .map(|t| (t.title.to_lowercase(), t.artist.to_lowercase())).collect();
            self.page = Arc::downgrade(page);
        }
        let mut known = std::collections::HashSet::new();
        let mut extra = Vec::new();
        let mut seen: std::collections::HashSet<_> = found.iter().map(|t| (t.store.clone(), t.id.clone())).collect();
        let keys: std::collections::HashSet<_> = found.iter().map(|t| (t.store.clone(), t.id.clone())).collect();
        let words: Vec<_> = term.split_whitespace().collect();
        let mut consider = |track: &Track, title: &str, artist: &str| {
            if !track.playable() || !words.iter().all(|w| title.contains(w) || artist.contains(w)) { return; }
            let key = (track.store.clone(), track.id.clone());
            if keys.contains(&key) { known.insert(key); }
            else if title.starts_with(term) && extra.len() < 5 && seen.insert(key) { extra.push(track.clone()); }
        };
        for track in recent.into_iter().flat_map(|p| &p.groups).filter(|g| g.title == RECENTLY_PLAYED)
            .flat_map(|g| &g.tracks).take(30) {
            consider(track, &track.title.to_lowercase(), &track.artist.to_lowercase());
        }
        for (track, (title, artist)) in songs.into_iter().flat_map(|p| &p.groups)
            .flat_map(|g| &g.tracks).zip(&self.labels) {
            consider(track, title, artist);
        }
        let split = found.len();
        found.extend(extra);
        let mut ranked: Vec<_> = found.into_iter().enumerate().collect();
        ranked.sort_by_cached_key(|(i, t)| {
            let mine = *i >= split || known.contains(&(t.store.clone(), t.id.clone()));
            (t.title.to_lowercase() != term, !mine)
        });
        ranked.into_iter().map(|(_,t)| t).collect()
    }
}

#[test]
fn own_results_keep_versions_and_refresh_with_the_library() {
    let song = |id: &str| Track { title: "Home".into(), artist: "A".into(), store: "us".into(), id: id.into(), ..Default::default() };
    let page = |tracks| Arc::new(Page { groups: vec![Group { tracks, ..Default::default() }], ..Default::default() });
    let mut index = LibraryIndex::default();
    let result = index.rank(vec![song("1"),song("2")], Some(&page(vec![song("2"),song("3"),song("3")])), None, "home");
    assert_eq!(result.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["2","3","1"]);
    assert!(index.rank(vec![],Some(&page(vec![song("4")])),None,"home a").is_empty());
    assert_eq!(index.rank(vec![],Some(&page(vec![song("4")])),None,"ho")[0].id, "4");
}

pub(super) fn search_kinds(library: bool) -> &'static [(&'static str, &'static str)] {
    const LIBRARY: &[(&str, &str)] = &[
        ("library-songs", n_("Песни")),
        ("library-artists", n_("Артисты")),
        ("library-albums", n_("Альбомы")),
        ("library-playlists", n_("Плейлисты")),
    ];
    const CATALOG: &[(&str, &str)] = &[
        ("songs", n_("Песни")),
        ("artists", n_("Артисты")),
        ("albums", n_("Альбомы")),
        ("playlists", n_("Плейлисты")),
        (crate::radio::KIND, crate::radio::SEARCH_GROUP),
    ];
    if library { LIBRARY } else { CATALOG }
}

pub(super) fn search_groups(mut results: HashMap<String, Envelope>, library: bool, store: &str) -> Vec<Group> {
    let top = results
        .remove("topResults")
        .into_iter()
        .flat_map(|top| top.data)
        .map(|item| Group::resources(TOP_RESULT.into(), vec![item], store))
        .find(|group| !group.tracks.is_empty() || !group.collections.is_empty());
    let kinds = search_kinds(library).iter().filter_map(|(kind, title)| {
        results.remove(*kind).map(|group| Group::resources((*title).into(), group.data, store))
    });
    top.into_iter().chain(kinds).collect()
}
