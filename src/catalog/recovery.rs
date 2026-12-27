//! Recover a missing Apple Music playlist from a previously opened page for this account.

use super::*;
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};

const RECOVERY: &str = "playlist-recovery";
const KEEP: usize = 10;

fn metadata(path: &Path) -> Option<fs::Metadata> {
    let meta = fs::symlink_metadata(path).ok()?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Junctions, too, can leave the account's encrypted folder.
        if meta.file_attributes() & 0x400 != 0 {
            return None;
        }
    }
    (!meta.is_symlink()).then_some(meta)
}

fn files(directory: &Path) -> Vec<(SystemTime, PathBuf)> {
    if !metadata(directory).is_some_and(|meta| meta.is_dir()) {
        return Vec::new();
    }
    let Ok(entries) = fs::read_dir(directory) else {
        return Vec::new();
    };
    entries
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            let name = path.file_stem()?.to_str()?;
            if path.extension()? != "json"
                || name.len() != 64
                || !name.bytes().all(|b| b.is_ascii_hexdigit())
            {
                return None;
            }
            let meta = metadata(&path)?;
            meta.is_file().then_some((meta.modified().ok()?, path))
        })
        .collect()
}

fn playlist(path: &Path, page: Page) -> Option<(Collection, Vec<Track>)> {
    let mut item = page.collection?;
    let mut groups = page.groups;
    if item.kind != "library-playlists"
        || item.id.is_empty()
        || item.name.trim().is_empty()
        || groups.len() != 1
        || path.file_name()?.to_str()?
            != ViewQuery::collection_cache_name(&item.store, &item.kind, &item.id)
    {
        return None;
    }
    let group = groups.pop()?;
    let count = u32::try_from(group.tracks.len()).ok()?;
    if count == 0
        || !group.collections.is_empty()
        || !group.tracks.iter().all(Track::in_catalog)
        || item.track_count.is_some_and(|expected| expected != count)
    {
        return None;
    }
    // Older builds stored neither a count nor Apple's edit flag. This is a new,
    // private playlist, so no permission to edit the missing original is needed.
    item.track_count = Some(count);
    Some((item, group.tracks))
}

fn candidates(folder: &Path) -> Vec<(SystemTime, PathBuf)> {
    if !metadata(folder).is_some_and(|meta| meta.is_dir()) {
        return Vec::new();
    }
    let mut all = files(&folder.join(RECOVERY));
    all.extend(files(folder));
    all.sort_unstable_by(|a, b| b.cmp(a));
    all
}

fn missing(item: &Collection, library: &[Resource]) -> bool {
    let name = item.name.trim().to_lowercase();
    !library
        .iter()
        .any(|entry| entry.id == item.id || entry.attributes.name.trim().to_lowercase() == name)
}

fn available(folder: &Path, library: &[Resource]) -> Vec<Collection> {
    let mut seen = HashSet::new();
    candidates(folder)
        .into_iter()
        .filter_map(|(_, path)| {
            let (item, _) = playlist(&path, read_snapshot(&path)?)?;
            (seen.insert(item.id.clone()) && missing(&item, library)).then_some(item)
        })
        .collect()
}

fn preserve(directory: &Path, name: &str, page: &Page) -> std::io::Result<()> {
    save_snapshot(&directory.join(name), page)?;
    let mut snapshots = files(directory);
    snapshots.sort_unstable_by(|a, b| b.cmp(a));
    for (_, path) in snapshots.into_iter().skip(KEEP) {
        fs::remove_file(path)?;
    }
    Ok(())
}

impl Catalog {
    /// Keep a recently opened playlist across cache invalidation. Failure to
    /// protect the folder must never lead to a plaintext fallback.
    pub(super) async fn preserve_playlist(&self, id: &str) {
        let Some(folder) = &self.cache_folder else {
            return;
        };
        let name = ViewQuery::collection_cache_name(&self.store, "library-playlists", id);
        let path = folder.join(&name);
        let directory = folder.join(RECOVERY);
        if !metadata(folder).is_some_and(|meta| meta.is_dir()) {
            return;
        }
        let page = self.pages.lock().unwrap().values().find_map(|(_, page)| {
            page.collection
                .as_ref()
                .filter(|item| item.kind == "library-playlists" && item.id == id)
                .map(|_| page.clone())
        });
        let page = match page {
            Some(page) => page,
            None => {
                let Ok(Some(page)) = tokio::task::spawn_blocking(move || {
                    if !metadata(&path)?.is_file() {
                        return None;
                    }
                    read_snapshot::<Page>(&path)
                })
                .await
                else {
                    return;
                };
                Arc::new(page)
            }
        };
        if crate::session::protect(&directory).await.is_err() {
            return;
        }
        let _ = tokio::task::spawn_blocking(move || preserve(&directory, &name, &page)).await;
    }

    async fn recovery_library(&self) -> Result<Vec<Resource>, ApiError> {
        let _load = self.playlist_load.lock().await;
        let entries = self
            .paged(&["me", "library", "playlists"], &[("limit", "100")])
            .await?;
        if entries.iter().any(|item| {
            item.kind != "library-playlists"
                || item.id.is_empty()
                || item.attributes.name.trim().is_empty()
        }) {
            return Err(ApiError::Invalid);
        }
        Ok(entries)
    }

    pub async fn recoverable_playlists(&self) -> Result<Vec<Collection>, ApiError> {
        let Some(folder) = self.cache_folder.clone() else {
            return Ok(Vec::new());
        };
        let library = self.recovery_library().await?;
        tokio::task::spawn_blocking(move || available(&folder, &library))
            .await
            .map_err(|_| ApiError::Unavailable)
    }

    pub async fn restore_playlist(&self, item: Collection) -> Result<Collection, ApiError> {
        let _guard = self.playlist_write.lock().await;
        let folder = self.cache_folder.clone().ok_or(ApiError::PlaylistChanged)?;
        let name = ViewQuery::collection_cache_name(&item.store, &item.kind, &item.id);
        let (saved, tracks) = tokio::task::spawn_blocking(move || {
            candidates(&folder).into_iter().find_map(|(_, path)| {
                if path.file_name()?.to_str()? != name {
                    return None;
                }
                playlist(&path, read_snapshot(&path)?)
            })
        })
        .await
        .map_err(|_| ApiError::Unavailable)?
        .ok_or(ApiError::PlaylistChanged)?;
        if saved != item || !missing(&saved, &self.recovery_library().await?) {
            return Err(ApiError::PlaylistChanged);
        }
        // Creation may be acknowledged before all songs are visible. Leave the
        // bounded archive intact, and exclude the new name on subsequent reads.
        self.create_playlist(
            &saved.name,
            saved.editorial_summary.as_deref().unwrap_or_default(),
            tracks,
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires an idle signed-in Juniper profile and expected playlist counts"]
    async fn live_playlist_readback() {
        use crate::core::{Core, ResolvedPaths};
        use crate::model::{Settings, settings_path};

        let required = |key| {
            std::env::var(key)
                .ok()
                .filter(|value| !value.trim().is_empty())
                .expect("missing readback parameter")
        };
        let restored = required("JUNIPER_PROBE_RECOVERY_NAME");
        let count = required("JUNIPER_PROBE_RECOVERY_COUNT")
            .parse::<u32>()
            .expect("expected a track count");
        let editable = required("JUNIPER_PROBE_EDITABLE_NAME");
        // Avoid migrating or rewriting any settings in the signed-in profile.
        let mut settings: Settings = fs::read(settings_path())
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .expect("profile settings unavailable");
        settings.core.exe = required("JUNIPER_PROBE_CORE");
        let paths = ResolvedPaths::discover(&settings.core);
        let guard = crate::session::lock(&paths.session).expect("exclusive media session");
        let mut core = Core::open(&settings.core).expect("Native Core");
        core.session_guard = Some(guard);
        let session = core.rpc.call("session", None).await;
        core.shutdown().await;
        let catalog = Catalog::open(
            http_client().expect("HTTP client"),
            session.expect("session"),
        )
        .await
        .expect("catalog");
        let catalog = Arc::new(catalog);
        let grid = catalog
            .playlist_listing(true, |_| {})
            .await
            .expect("fresh grid");
        for _ in 0..5 {
            let next = catalog.page(ViewQuery::LibraryPlaylists).await.unwrap();
            assert!(Arc::ptr_eq(&grid, &next));
        }
        println!("readback playlist cache hits=5");
        let snapshots = catalog
            .recoverable_playlists()
            .await
            .expect("recovery list");
        let playlists = catalog
            .editable_playlists(|_| panic!("unexpected playlist refresh"))
            .await
            .expect("editable list");
        if let Ok(empty) = std::env::var("JUNIPER_PROBE_EMPTY_NAME") {
            let mut titled = 0;
            let mut notes = 0;
            for item in &playlists {
                let count = item.track_count.expect("cached playlist count");
                if count > 0 {
                    titled += 1;
                } else {
                    notes += 1;
                }
                if item.name.trim() == empty.trim() || item.name.trim() == editable.trim() {
                    let (detail, groups) = catalog.collection(item).await.expect("open playlist");
                    assert!(detail.can_edit);
                    assert_eq!(detail.track_count, Some(count));
                    assert_eq!(count == 0, item.name.trim() == empty.trim());
                    assert_eq!(groups[0].tracks.is_empty(), count == 0);
                }
            }
            assert!(
                playlists
                    .iter()
                    .any(|item| item.name.trim() == empty.trim())
            );
            println!("readback non-empty={titled} empty={notes}");
        }
        let found = snapshots
            .iter()
            .filter(|item| item.name.trim() == restored.trim() && item.track_count == Some(count))
            .count();
        let writable = playlists
            .iter()
            .filter(|item| item.name.trim() == editable.trim() && item.can_edit)
            .count();
        println!(
            "readback recovery={} matches={found} tracks={} editable={} matches={writable}",
            snapshots.len(),
            if found == 1 { count } else { 0 },
            playlists.len()
        );
        assert_eq!(found, 1);
        assert_eq!(writable, 1);
    }

    fn snapshot(id: &str) -> (String, Page) {
        let item = Collection {
            kind: "library-playlists".into(),
            store: "us".into(),
            id: id.into(),
            name: " Night / Ночь ".into(),
            ..Default::default()
        };
        let name = ViewQuery::collection_cache_name(&item.store, &item.kind, id);
        let tracks = ["17", "22", "17"]
            .map(|id| Track {
                id: id.into(),
                store: "us".into(),
                ..Default::default()
            })
            .to_vec();
        (
            name,
            Page {
                collection: Some(item),
                groups: vec![Group {
                    tracks,
                    ..Default::default()
                }],
            },
        )
    }

    #[test]
    fn recovery_accepts_legacy_pages_and_preserves_every_occurrence() {
        let dir = tempfile::tempdir().unwrap();
        let (name, page) = snapshot("p.1");
        let path = dir.path().join(&name);
        let mut legacy = serde_json::to_value(page).unwrap();
        legacy["collection"]
            .as_object_mut()
            .unwrap()
            .remove("can_edit");
        fs::write(&path, legacy.to_string()).unwrap();
        let (item, tracks) = playlist(&path, read_snapshot(&path).unwrap()).unwrap();
        assert_eq!(item.track_count, Some(3));
        assert_eq!(
            tracks.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            ["17", "22", "17"]
        );
        let archive = dir.path().join(RECOVERY);
        fs::create_dir(&archive).unwrap();
        fs::copy(&path, archive.join(&name)).unwrap();
        assert_eq!(available(dir.path(), &[]), std::slice::from_ref(&item));
        fs::remove_file(path).unwrap();
        assert_eq!(available(dir.path(), &[]), [item]);
        let mut online = Resource {
            id: "p.1".into(),
            ..Default::default()
        };
        online.attributes.name = "Renamed".into();
        assert!(available(dir.path(), std::slice::from_ref(&online)).is_empty());
        online.id = "p.2".into();
        online.attributes.name = "NIGHT / НОЧЬ".into();
        assert!(available(dir.path(), &[online]).is_empty());
    }

    #[test]
    fn recovery_rejects_mismatched_paths_and_incomplete_pages() {
        let (name, page) = snapshot("p.1");
        let other = snapshot("p.2").0;
        assert!(playlist(Path::new(&other), page.clone()).is_none());
        for invalid in 0..5 {
            let mut bad = page.clone();
            match invalid {
                0 => bad.collection.as_mut().unwrap().kind = "playlists".into(),
                1 => bad.collection.as_mut().unwrap().track_count = Some(6),
                2 => bad.groups[0].tracks.clear(),
                3 => bad.groups[0].tracks[0].id = "i.unmapped".into(),
                _ => bad.groups.push(Group::default()),
            }
            assert!(playlist(Path::new(&name), bad).is_none());
        }
    }

    #[test]
    fn recovery_is_bounded_and_leaves_other_files_alone() {
        let dir = tempfile::tempdir().unwrap();
        let note = dir.path().join("unrelated.json");
        fs::write(&note, "test").unwrap();
        for i in 0..KEEP + 2 {
            let (name, page) = snapshot(&format!("p.{i}"));
            preserve(dir.path(), &name, &page).unwrap();
        }
        assert_eq!(available(dir.path(), &[]).len(), KEEP);
        assert!(note.is_file());
    }

    #[cfg(unix)]
    #[test]
    fn recovery_never_follows_links_into_another_account() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let (name, page) = snapshot("p.1");
        preserve(other.path(), &name, &page).unwrap();
        symlink(other.path(), dir.path().join(RECOVERY)).unwrap();
        symlink(other.path().join(&name), dir.path().join(name)).unwrap();
        assert!(available(dir.path(), &[]).is_empty());
    }
}
