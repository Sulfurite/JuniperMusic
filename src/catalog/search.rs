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
        let term = fold(term);
        if term.chars().nth(1).is_none() {
            return Ok(groups);
        }
        // Never load another page for a keystroke. Clone only the current account's
        // Arc snapshots under the catalog lock, then build/update indices off the UI.
        let sources = {
            let pages = self.pages.lock().unwrap();
            let get = |key| pages.get(&key).map(|p| p.1.clone());
            [get(ViewQuery::LibrarySongs), get(ViewQuery::LibraryArtists),
             get(ViewQuery::LibraryAlbums), get(ViewQuery::Recent).or_else(|| get(ViewQuery::ForYou))]
        };
        let index = self.search_index.clone();
        tokio::task::spawn_blocking(move || {
            index.lock().unwrap().rank(&mut groups, &sources, &term);
            groups
        }).await.map_err(|_| ApiError::Unavailable)
    }
}

use std::collections::HashSet;

fn fold(text: &str) -> String {
    text.trim().chars().flat_map(char::to_lowercase).map(|letter| match letter {
        'ą' | 'à' | 'á' | 'â' | 'ä' | 'ã' | 'å' => 'a',
        'ć' | 'ç' | 'č' => 'c',
        'ę' | 'è' | 'é' | 'ê' | 'ë' | 'ě' => 'e',
        'ì' | 'í' | 'î' | 'ï' => 'i',
        'ł' => 'l',
        'ń' | 'ñ' | 'ň' => 'n',
        'ó' | 'ò' | 'ô' | 'ö' | 'õ' | 'ø' => 'o',
        'ś' | 'š' => 's',
        'ù' | 'ú' | 'û' | 'ü' | 'ů' => 'u',
        'ý' | 'ÿ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        'ř' => 'r',
        'ё' => 'е',
        other => other,
    }).collect()
}

const EXTRA: usize = 5;
const RECENT: usize = 3;
type Sources = [Option<Arc<Page>>; 4];

#[derive(Default)]
pub(super) struct LibraryIndex([PageIndex; 4]);

// A weak snapshot identity and offsets avoid pinning evicted pages. Prefix
// queries cost a binary search plus the returned rows, even in a large library.
#[derive(Default)]
struct PageIndex {
    page: std::sync::Weak<Page>,
    songs: HashSet<(String, String)>,
    artists: HashSet<String>,
    albums: HashSet<(String, String)>,
    labels: Vec<(String, usize, usize)>,
}

impl PageIndex {
    fn refresh(&mut self, source: Option<&Arc<Page>>, recent: bool) {
        let Some(page) = source else {
            *self = Self::default();
            return;
        };
        let weak = Arc::downgrade(page);
        if self.page.ptr_eq(&weak) { return; }
        *self = Self { page: weak, ..Self::default() };
        for (group_at, group) in page.groups.iter().enumerate() {
            if recent && group.title != RECENTLY_PLAYED { continue; }
            for (at, track) in group.tracks.iter().enumerate() {
                if !track.playable() { continue; }
                self.songs.insert((track.store.clone(), track.id.clone()));
                let artist = fold(&track.artist);
                self.artists.insert(artist.clone());
                if !track.album.is_empty() { self.albums.insert((fold(&track.album), artist)); }
                self.labels.push((fold(&track.title), group_at, at));
            }
            for item in &group.collections {
                if item.kind.ends_with("artists") {
                    self.artists.insert(fold(&item.name));
                } else if item.kind.ends_with("albums") {
                    self.albums.insert((fold(&item.name), fold(&item.artist)));
                }
            }
        }
        self.labels.sort_unstable();
    }

    fn matching<'a>(&'a self, page: &'a Page, term: &'a str) -> impl Iterator<Item = &'a Track> {
        let start = self.labels.partition_point(|(title, ..)| title.as_str() < term);
        self.labels[start..].iter().take_while(move |(title, ..)| title.starts_with(term))
            .map(|&(_, group, at)| &page.groups[group].tracks[at])
    }
}

impl LibraryIndex {
    fn rank(&mut self, groups: &mut Vec<Group>, sources: &Sources, term: &str) {
        for (i, (index, page)) in self.0.iter_mut().zip(sources).enumerate() {
            index.refresh(page.as_ref(), i == RECENT);
        }
        let songs = groups.iter().position(|g| g.title == n_("Песни"));
        let mut found = songs.map_or_else(Vec::new, |i| std::mem::take(&mut groups[i].tracks));
        let key = |t: &Track| (t.store.clone(), t.id.clone());
        let mine = |t: &Track| {
            let id = key(t);
            self.0.iter().any(|idx| idx.songs.contains(&id))
        };
        let mut seen: HashSet<_> = found.iter().map(key).collect();
        let extra = [RECENT, 0].into_iter().filter_map(|i| {
            Some(self.0[i].matching(sources[i].as_deref()?, term))
        }).flatten().filter(|t| seen.insert(key(t))).take(EXTRA);
        found.extend(extra.cloned());
        found.sort_by_cached_key(|t| (fold(&t.title) != term, !mine(t)));
        let mut top = found.first().filter(|t| mine(t) && fold(&t.title) == term)
            .map(|t| Group { title: TOP_RESULT.into(), tracks: vec![t.clone()], ..Default::default() });
        if let Some(i) = songs {
            groups[i].tracks = found;
        } else if !found.is_empty() {
            groups.push(Group { title: n_("Песни").into(), tracks: found, ..Default::default() });
        }

        // Albums with the same title but different artists are distinct. Prefer
        // an exact familiar artist over a same-named album or song.
        for (title, artists) in [(n_("Альбомы"), false), (n_("Артисты"), true)] {
            let Some(group) = groups.iter_mut().find(|g| g.title == title) else { continue; };
            let known = |item: &Collection, name: &str| {
                if artists {
                    self.0.iter().any(|idx| idx.artists.contains(name))
                } else {
                    let album = (name.to_owned(), fold(&item.artist));
                    self.0.iter().any(|idx| idx.albums.contains(&album))
                }
            };
            group.collections.sort_by_cached_key(|item| {
                let name = fold(&item.name);
                (name != term, !(name.contains(term) && known(item, &name)))
            });
            if let Some(item) = group.collections.first()
                && fold(&item.name) == term && known(item, term)
            {
                top = Some(Group { title: TOP_RESULT.into(), collections: vec![item.clone()], ..Default::default() });
            }
        }
        if let Some(better) = top {
            match groups.iter().position(|g| g.title == TOP_RESULT) {
                Some(i) => groups[i] = better,
                None => groups.insert(0, better),
            }
        }
    }
}

#[test]
#[ignore = "manual timing on a synthetic 10k-song library"]
fn search_index_timings() {
    let n=std::env::var("JUNIPER_BENCH_ROWS").ok().and_then(|v|v.parse::<usize>().ok()).unwrap_or(10000);
    let tracks = (0..n).map(|i| Track {
        id: i.to_string(), title: format!("Track {i}"), store: "us".into(),
        artist: format!("Artist {}", i % 500), album: format!("Record {}", i / 10),
        ..Default::default()
    }).collect();
    let sources = [Some(Arc::new(Page { groups: vec![Group { tracks, ..Default::default() }], ..Default::default() })), None, None, None];
    let mut index = LibraryIndex::default();
    let mut query = |term: &str| {
        let mut groups = Vec::new();
        index.rank(&mut groups, &sources, std::hint::black_box(term));
        assert_eq!(groups.last().unwrap().tracks.len(), EXTRA);
        std::hint::black_box(groups);
    };
    let start = Instant::now();
    query("track 999");
    let cold = start.elapsed();
    let start = Instant::now();
    let mut timings=Vec::with_capacity(1000);
    for i in 0..1000 {
        let then=Instant::now();
        query(["track 99", "track 5", "track 123", "track 999"][i % 4]);
        timings.push(then.elapsed().as_nanos());
    }
    let warm = start.elapsed() / 1000;
    timings.sort_unstable();
    eprintln!("LOOKUP rows={n} cold={cold:?} median_ns={} p95_ns={} average={warm:?}",timings[499],timings[949]);
}

#[test]
fn own_results_keep_versions_and_refresh_with_the_library() {
    let song = |id: &str| Track { title: "Home".into(), artist: "A".into(), store: "us".into(), id: id.into(), ..Default::default() };
    let page = |tracks| Some(Arc::new(Page { groups: vec![Group { tracks, ..Default::default() }], ..Default::default() }));
    let mut index = LibraryIndex::default();
    let mut groups = vec![Group { title: "Песни".into(), tracks: vec![song("1"), song("2")], ..Default::default() }];
    index.rank(&mut groups, &[page(vec![song("2"), song("3"), song("3")]), None, None, None], "home");
    assert_eq!(groups[0].title, TOP_RESULT);
    assert_eq!(groups[1].tracks.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["2","3","1"]);
    let next = [page(vec![song("4")]), None, None, None];
    groups.clear();
    index.rank(&mut groups, &next, "home a");
    assert!(groups.is_empty());
    index.rank(&mut groups, &next, "ho");
    assert_eq!(groups[0].tracks[0].id, "4");
}

#[test]
fn search_ranks_known_artists_and_albums_without_stealing_unrelated_top_results() {
    let owned = Track { id: "1".into(), artist: "Żółty".into(), album: "Ёлки".into(), ..Default::default() };
    let sources = [Some(Arc::new(Page { groups: vec![Group { tracks: vec![owned], ..Default::default() }], ..Default::default() })), None, None, None];
    let card = |name: &str, artist: &str| Collection { name: name.into(), artist: artist.into(), ..Default::default() };
    let mut groups = vec![
        Group { title: TOP_RESULT.into(), collections: vec![card("Apple", "")], ..Default::default() },
        Group { title: "Артисты".into(), collections: vec![card("Zolty 2", ""), card("Żółty", "")], ..Default::default() },
        Group { title: "Альбомы".into(), collections: vec![card("Елки", "Other"), card("Ёлки", "Żółty")], ..Default::default() },
    ];
    let mut index = LibraryIndex::default();
    index.rank(&mut groups, &sources, "unrelated");
    assert_eq!(groups[0].collections[0].name, "Apple");
    index.rank(&mut groups, &sources, "zolty");
    assert_eq!(groups[0].collections[0].name, "Żółty");
    assert_eq!(groups[1].collections[0].name, "Żółty");
    index.rank(&mut groups, &sources, "елки");
    assert_eq!(groups[0].collections[0].artist, "Żółty");
    assert_eq!(groups[2].collections[0].artist, "Żółty");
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
