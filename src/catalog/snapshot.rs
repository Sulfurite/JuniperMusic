//! Pages kept in memory and on disk, so a page opens before it is refreshed.

use super::*;

impl Catalog {
    pub async fn cached_page(&self, query: &ViewQuery) -> Option<Arc<Page>> {
        if let Some((_, page)) = self.pages.lock().unwrap().get(query) {
            return Some(page.clone());
        }
        let file = self
            .cache_folder
            .as_ref()
            .map(|folder| folder.join(query.cache_name()));
        let old_songs = (query == &ViewQuery::LibrarySongs).then(|| self.library_cache.clone());
        let playlists = *query == ViewQuery::LibraryPlaylists;
        let (page, age) = tokio::task::spawn_blocking(move || {
            if let Some(file) = file
                && let Some(page) = read_snapshot::<Page>(&file)
            {
                // Reading an old disk snapshot must not renew its freshness.
                let age = if playlists {
                    file.metadata().ok().and_then(|m| m.modified().ok())
                        .and_then(|modified| modified.elapsed().ok())
                        .unwrap_or(PLAYLIST_TTL).min(PLAYLIST_TTL)
                } else { Duration::ZERO };
                return Some((Arc::new(page), age));
            }
            let tracks = read_snapshot(&old_songs?)?;
            Some((library_song_page(tracks), Duration::ZERO))
        })
        .await
        .ok()
        .flatten()?;
        if let Some(created) = Instant::now().checked_sub(age) {
            self.remember_at(query.clone(), page.clone(), created);
        }
        Some(page)
    }

    pub(super) fn remember(&self, query: ViewQuery, page: Arc<Page>) {
        self.remember_at(query, page, Instant::now());
    }

    fn remember_at(&self, query: ViewQuery, page: Arc<Page>, created: Instant) {
        let mut pages = self.pages.lock().unwrap();
        if pages.len() >= 32
            && !pages.contains_key(&query)
            && let Some(oldest) = pages
                .iter()
                .min_by_key(|(_, (created, _))| *created)
                .map(|(key, _)| key.clone())
        {
            pages.remove(&oldest);
        }
        pages.insert(query, (created, page));
    }

    pub(super) fn publish_page(&self, query: ViewQuery, page: Arc<Page>) -> Arc<Page> {
        if let Some(folder) = &self.cache_folder {
            let path = folder.join(query.cache_name());
            let snapshot = page.clone();
            tokio::task::spawn_blocking(move || {
                let _ = save_snapshot(&path, &snapshot);
            });
        }
        self.remember(query, page.clone());
        page
    }
}

const MAX_SNAPSHOT: usize = 16 * 1024 * 1024;

pub(super) fn read_snapshot<T: serde::de::DeserializeOwned>(path: &std::path::Path) -> Option<T> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take((MAX_SNAPSHOT + 1) as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > MAX_SNAPSHOT {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

pub(super) fn save_snapshot(path: &std::path::Path, page: &Page) -> std::io::Result<()> {
    use std::io::{self, Write};
    static WRITE_CACHE: Mutex<()> = Mutex::new(());

    let bytes = serde_json::to_vec(page)?;
    if bytes.len() > MAX_SNAPSHOT {
        return Ok(());
    }
    let _lock = WRITE_CACHE.lock().unwrap();
    let directory = path.parent().ok_or(io::ErrorKind::NotFound)?;
    let mut temp = tempfile::NamedTempFile::new_in(directory)?;
    temp.write_all(&bytes)?;
    temp.persist(path)?;
    let mut files = std::fs::read_dir(directory)?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let path = entry.path();
            let name = path.file_stem()?.to_str()?;
            if path.extension()?.to_str()? != "json"
                || name.len() != 64
                || !name.bytes().all(|byte| byte.is_ascii_hexdigit())
            {
                return None;
            }
            let metadata = entry.metadata().ok()?;
            metadata
                .is_file()
                .then(|| (path, metadata.modified().ok(), metadata.len()))
        })
        .collect::<Vec<_>>();
    files.sort_unstable_by_key(|(_, stamp, _)| *stamp);
    let mut total = files.iter().map(|(_, _, length)| *length).sum::<u64>();
    let mut count = files.len();
    for (path, _, length) in files {
        if count <= 32 && total <= 64 * 1024 * 1024 {
            break;
        }
        if std::fs::remove_file(path).is_ok() {
            total -= length;
            count -= 1;
        }
    }
    Ok(())
}
