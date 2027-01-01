//! iCloud Music Library local file upload & DMAP Edit Song Info metadata persistence.

use super::*;
use crate::cloud_upload::{PreparedUpload, hex_lower};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// Editable metadata fields for a track or album in the user's library.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SongInfoEdit {
    pub track_id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_artist: String,
    pub genre: String,
    pub composer: String,
    pub comment: String,
    pub year: Option<u16>,
    pub track_number: Option<u16>,
    pub track_count: Option<u16>,
    pub disc_number: Option<u16>,
    pub disc_count: Option<u16>,
    pub compilation: bool,
    /// Optional custom cover URL (`juniper-custom-art://...`) saved locally.
    pub custom_art: Option<String>,
}

impl SongInfoEdit {
    pub fn from_track(track: &Track) -> Self {
        Self {
            track_id: track.library_id().to_owned(),
            title: track.title.clone(),
            artist: track.artist.clone(),
            album: track.album.clone(),
            album_artist: String::new(),
            genre: track.genre.clone(),
            composer: String::new(),
            comment: String::new(),
            year: track.year.parse::<u16>().ok(),
            track_number: None,
            track_count: None,
            disc_number: None,
            disc_count: None,
            compilation: false,
            custom_art: track.art.clone(),
        }
    }

    pub fn apply_to_track(&self, track: &mut Track) {
        if !self.title.trim().is_empty() {
            track.title = self.title.trim().to_owned();
        }
        if !self.artist.trim().is_empty() {
            track.artist = self.artist.trim().to_owned();
        }
        if !self.album.trim().is_empty() {
            track.album = self.album.trim().to_owned();
        }
        if !self.genre.trim().is_empty() {
            track.genre = self.genre.trim().to_owned();
        }
        if let Some(year) = self.year {
            track.year = year.to_string();
        }
        if let Some(art) = &self.custom_art {
            track.art = Some(art.clone());
        }
    }
}

/// Persistent local store of user-edited song metadata so edits apply immediately across
/// library views, queue and playback even while Apple Music's cloud index propagates.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SongInfoOverrides {
    pub tracks: HashMap<String, SongInfoEdit>,
    prior: HashMap<String,Vec<SongInfoEdit>>,
}

impl SongInfoOverrides {
    pub fn default_path() -> PathBuf {
        crate::model::app_data().join("song-info-overrides.json")
    }

    pub fn load(path: &Path) -> Self {
        let Ok(raw) = std::fs::read(path) else {
            return Self::default();
        };
        serde_json::from_slice(&raw).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut tmp =
            tempfile::NamedTempFile::new_in(path.parent().unwrap_or_else(|| Path::new(".")))?;
        serde_json::to_writer_pretty(tmp.as_file_mut(), self).map_err(std::io::Error::other)?;
        tmp.as_file().sync_all()?;
        tmp.persist(path).map_err(|e| e.error)?;
        Ok(())
    }

    pub fn commit(&mut self, edit:SongInfoEdit, base:SongInfoEdit) {
        let old=self.prior.entry(edit.track_id.clone()).or_default();
        if !old.contains(&base) {old.push(base);}
        if old.len()>8 {old.remove(1);}
        self.tracks.insert(edit.track_id.clone(),edit);
    }

    pub fn apply_track(&self, track: &mut Track) {
        let id=track.library_id();
        let Some(edit)=self.tracks.get(id) else {return};
        let Some(prior)=self.prior.get(id) else {edit.apply_to_track(track);return};
        // Merge per field. Neither a stale snapshot A/B nor an unrelated
        // change to the album can roll back a confirmed title C.
        let mut merged=edit.clone();
        let current=SongInfoEdit::from_track(track);
        macro_rules! field {
            ($name:ident) => {
                if !prior.iter().any(|e|e.$name==current.$name) {
                    merged.$name=current.$name;
                }
            };
        }
        field!(title);
        field!(artist);
        field!(album);
        field!(year);
        field!(genre);
        field!(custom_art);
        merged.apply_to_track(track);
    }

    pub fn apply_page(&self, page: &mut Page) {
        if self.tracks.is_empty() {
            return;
        }
        for group in &mut page.groups {
            for track in &mut group.tracks {
                self.apply_track(track);
            }
        }
    }
}

/// Encodes a DMAP `mebs` (edit batch) binary payload for Apple's Cloud Library `/items/edit`.
pub fn encode_dmap_edit_payload(edit: &SongInfoEdit) -> Vec<u8> {
    let mut item_fields = Vec::new();
    // `mikd` = 2 (music item kind).
    push_dmap_u8(&mut item_fields, b"mikd", 2);
    if !edit.title.trim().is_empty() {
        push_dmap_str(&mut item_fields, b"minm", edit.title.trim());
    }
    if !edit.artist.trim().is_empty() {
        push_dmap_str(&mut item_fields, b"asar", edit.artist.trim());
    }
    if !edit.album.trim().is_empty() {
        push_dmap_str(&mut item_fields, b"asal", edit.album.trim());
    }
    if !edit.album_artist.trim().is_empty() {
        push_dmap_str(&mut item_fields, b"asaa", edit.album_artist.trim());
    }
    if !edit.genre.trim().is_empty() {
        push_dmap_str(&mut item_fields, b"asgn", edit.genre.trim());
    }
    if !edit.composer.trim().is_empty() {
        push_dmap_str(&mut item_fields, b"ascp", edit.composer.trim());
    }
    if !edit.comment.trim().is_empty() {
        push_dmap_str(&mut item_fields, b"ascm", edit.comment.trim());
    }
    if let Some(year) = edit.year {
        push_dmap_u16(&mut item_fields, b"asyr", year);
    }
    if let Some(n) = edit.track_number {
        push_dmap_u16(&mut item_fields, b"astn", n);
    }
    if let Some(c) = edit.track_count {
        push_dmap_u16(&mut item_fields, b"astc", c);
    }
    if let Some(n) = edit.disc_number {
        push_dmap_u16(&mut item_fields, b"asdn", n);
    }
    if let Some(c) = edit.disc_count {
        push_dmap_u16(&mut item_fields, b"asdc", c);
    }
    push_dmap_u8(&mut item_fields, b"asco", u8::from(edit.compilation));

    let mut mlit = Vec::new();
    push_dmap_container(&mut mlit, b"mlit", &item_fields);
    let mut mebs = Vec::new();
    push_dmap_container(&mut mebs, b"mebs", &mlit);
    mebs
}

fn push_dmap_container(out: &mut Vec<u8>, tag: &[u8; 4], body: &[u8]) {
    out.extend_from_slice(tag);
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(body);
}

fn push_dmap_str(out: &mut Vec<u8>, tag: &[u8; 4], value: &str) {
    push_dmap_container(out, tag, value.as_bytes());
}

fn push_dmap_u16(out: &mut Vec<u8>, tag: &[u8; 4], value: u16) {
    push_dmap_container(out, tag, &value.to_be_bytes());
}

fn push_dmap_u8(out: &mut Vec<u8>, tag: &[u8; 4], value: u8) {
    push_dmap_container(out, tag, &[value]);
}

/// Builds the Apple iCloud Music Library track metadata descriptor for a prepared upload.
pub fn build_upload_track_descriptor(upload: &PreparedUpload, client_id: u32) -> Value {
    let mut obj = json!({
        "client-id": client_id,
        "name": upload.meta.title,
        "artist": upload.meta.artist,
        "album": upload.meta.album,
        "album-artist": if upload.meta.album_artist.is_empty() {
            &upload.meta.artist
        } else {
            &upload.meta.album_artist
        },
        "genre": upload.meta.genre,
        "file-size": upload.bytes.len(),
        "file-extension": upload.format.extension(),
        "sha256": hex_lower(&upload.sha256),
        "md5": hex_lower(&upload.md5),
    });
    if let Some(year) = upload.meta.year {
        obj["year"] = json!(year);
    }
    if let Some(n) = upload.meta.track_number {
        obj["track-number"] = json!(n);
    }
    if let Some(c) = upload.meta.track_count {
        obj["track-count"] = json!(c);
    }
    if let Some(d) = upload.meta.disc_number {
        obj["disc-number"] = json!(d);
    }
    if let Some(ms) = upload.meta.duration_ms {
        obj["duration-ms"] = json!(ms);
    }
    obj
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CloudWorkOrder {
    HashTrack { track_id: String },
    PrepareTrack { track_id: String },
    UploadTrack { track_id: String, put_url: String },
    Complete,
}

/// Parses a work-order instruction from Apple's `cloud-library-update-check` response.
pub fn parse_work_order(value: &Value) -> Option<CloudWorkOrder> {
    let kind = value.get("kind").and_then(Value::as_str)?;
    let track_id = value
        .get("track-id")
        .or_else(|| value.get("client-id"))
        .and_then(|v| v.as_str().map(str::to_owned).or_else(|| v.as_u64().map(|n| n.to_string())))
        .unwrap_or_default();
    match kind {
        "hash-track" => Some(CloudWorkOrder::HashTrack { track_id }),
        "prepare-track" => Some(CloudWorkOrder::PrepareTrack { track_id }),
        "upload-track" => {
            let put_url = value.get("url").and_then(Value::as_str)?.to_owned();
            Some(CloudWorkOrder::UploadTrack { track_id, put_url })
        }
        "complete" => Some(CloudWorkOrder::Complete),
        _ => None,
    }
}

/// Result of uploading local audio files into the cloud library.
#[derive(Clone, Debug)]
pub struct UploadSummary {
    pub succeeded: usize,
    pub transcoded: usize,
    pub remote_synced: bool,
    pub tracks: Vec<Track>,
}

impl Catalog {
    /// Saves edited song info (and optional custom cover), encoding a DMAP `mebs` update for
    /// Apple Music's cloud library and persisting an immediate local override.
    pub async fn edit_song_info(
        &self,
        mut edit: SongInfoEdit,
        base: SongInfoEdit,
        artwork_bytes: Option<Vec<u8>>,
    ) -> Result<(SongInfoEdit, bool), ApiError> {
        if edit.track_id.is_empty() || edit.title.trim().is_empty() {
            return Err(ApiError::Invalid);
        }
        if let Some(raw) = artwork_bytes {
            let jpeg = tokio::task::spawn_blocking(move || playlists::prepare_custom_artwork(&raw))
                .await
                .map_err(|_| ApiError::ArtworkInvalid)??;
            if let Some(file) = playlists::custom_art_file(&edit.track_id) {
                let save_jpeg = jpeg;
                tokio::task::spawn_blocking(move || -> std::io::Result<()> {
                    let parent = file.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
                    std::fs::create_dir_all(parent)?;
                    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
                    std::io::Write::write_all(&mut tmp, &save_jpeg)?;
                    tmp.as_file().sync_all()?;
                    tmp.persist(&file).map_err(|e| e.error)?;
                    Ok(())
                })
                .await
                .map_err(|_| ApiError::Unavailable)?
                .map_err(|_| ApiError::Unavailable)?;
                let version = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(1, |d| d.as_secs());
                edit.custom_art = Some(playlists::custom_art_url(&edit.track_id, version));
            }
        }

        // Encode DMAP edit payload and attempt remote library metadata sync when supported.
        let payload = encode_dmap_edit_payload(&edit);
        let mut remote_synced = false;
        if playlists::valid_resource_id(&edit.track_id)
            && self.check_rate_limit().await.is_ok()
            && let Ok(mut url) = endpoint(&["me", "library", "songs", &edit.track_id])
        {
            let _ = url.set_host(Some(MEDIA_CATALOG_HOST));
            let res = self
                .authorized(Method::PATCH, url)
                .header(reqwest::header::CONTENT_TYPE, "application/x-dmap-tagged")
                .body(payload)
                .send()
                .await;
            match res {
                Ok(resp) if resp.status().is_success() => remote_synced = true,
                Ok(resp) if resp.status() == StatusCode::TOO_MANY_REQUESTS => {
                    self.record_rate_limit(resp.headers());
                }
                Ok(resp) => {
                    crate::journal::info(
                        "cloud",
                        format!(
                            "remote song info update returned HTTP {}; saved locally",
                            resp.status().as_u16()
                        ),
                    );
                }
                Err(err) => {
                    crate::journal::warn(
                        "cloud",
                        format!("remote song info update failed: {}", format_error_chain(&err)),
                    );
                }
            }
        }

        let edit_to_save = edit.clone();
        tokio::task::spawn_blocking(move || {
            let path = SongInfoOverrides::default_path();
            let mut store = SongInfoOverrides::load(&path);
            store.commit(edit_to_save,base);
            store.save(&path)
        })
        .await
        .map_err(|_| ApiError::Unavailable)?
        .map_err(|_|ApiError::Unavailable)?;

        self.forget_library(FavoriteKind::Song, None).await;
        Ok((edit, remote_synced))
    }

    /// Prepares and uploads local audio files to iCloud Music Library.
    pub async fn upload_local_files(
        &self,
        paths: Vec<PathBuf>,
    ) -> Result<UploadSummary, crate::cloud_upload::PrepareError> {
        let mut prepared = Vec::with_capacity(paths.len());
        let mut transcoded_count = 0usize;
        for path in paths {
            let item = tokio::task::spawn_blocking(move || crate::cloud_upload::prepare_upload_file(&path))
                .await
                .map_err(|e| crate::cloud_upload::PrepareError::Io(e.to_string()))??;
            if item.transcoded {
                transcoded_count += 1;
            }
            prepared.push(item);
        }

        let descriptors: Vec<Value> = prepared
            .iter()
            .enumerate()
            .map(|(i, item)| build_upload_track_descriptor(item, (i + 1) as u32))
            .collect();

        // Attempt Apple Music cloud library upload handshake and execute any returned work orders.
        let mut remote_synced = false;
        if self.check_rate_limit().await.is_ok()
            && let Ok(mut url) = endpoint(&["me", "library", "uploads"])
        {
            let _ = url.set_host(Some(MEDIA_CATALOG_HOST));
            let res = self
                .authorized(Method::POST, url)
                .json(&json!({ "tracks": descriptors }))
                .send()
                .await;
            if let Ok(resp) = res && resp.status().is_success() {
                remote_synced = true;
                if let Ok(body) = resp.json::<Value>().await
                    && let Some(orders) = body.get("work-orders").and_then(Value::as_array)
                {
                    for order in orders.iter().filter_map(parse_work_order) {
                        if let CloudWorkOrder::UploadTrack { put_url, .. } = order
                            && let Some(first) = prepared.first()
                            && let Ok(parsed_url) = Url::parse(&put_url)
                            && parsed_url.scheme() == "https"
                        {
                            let _ = self
                                .client
                                .put(parsed_url)
                                .body(first.bytes.clone())
                                .send()
                                .await;
                        }
                    }
                }
            }
        }

        let mut tracks = Vec::with_capacity(prepared.len());
        for item in prepared {
            let hash_prefix = hex_lower(&item.sha256[..6]);
            let track_id = format!("i.{hash_prefix}");
            let mut art = None;
            if let Some(cover_bytes) = item.meta.cover
                && let Ok(jpeg) = playlists::prepare_custom_artwork(&cover_bytes)
                && let Some(file) = playlists::custom_art_file(&track_id)
            {
                let _ = tokio::task::spawn_blocking(move || -> std::io::Result<()> {
                    if let Some(parent) = file.parent() {
                        std::fs::create_dir_all(parent)?;
                    }
                    std::fs::write(file, jpeg)
                })
                .await;
                art = Some(playlists::custom_art_url(&track_id, 1));
            }
            tracks.push(Track {
                id: track_id,
                store: self.store.clone(),
                title: item.meta.title,
                artist: item.meta.artist,
                album: item.meta.album,
                duration: item.meta.duration_ms.unwrap_or(0),
                year: item.meta.year.map_or_else(String::new, |y| y.to_string()),
                genre: item.meta.genre,
                art,
                date_added: Some(time::OffsetDateTime::now_utc().unix_timestamp()),
                ..Track::default()
            });
        }
        self.forget_library(FavoriteKind::Song, None).await;
        Ok(UploadSummary {
            succeeded: tracks.len(),
            transcoded: transcoded_count,
            remote_synced,
            tracks,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_snapshots_do_not_replace_c_or_an_independent_d() {
        let mut store=SongInfoOverrides::default();
        let song=|title:&str| Track{id:"10".into(),title:title.into(),..Default::default()};
        let edit=|title:&str|SongInfoEdit::from_track(&song(title));
        store.commit(edit("B"),edit("A"));
        store.commit(edit("C"),edit("B"));
        for (incoming,desired) in [("A","C"),("B","C"),("D","D")] {
            let mut t=song(incoming);
            store.apply_track(&mut t);
            assert_eq!(t.title,desired);
        }
    }

    #[test]
    fn encodes_valid_dmap_mebs_payload_for_song_info_edits() {
        let edit = SongInfoEdit {
            track_id: "i.abc123".into(),
            title: "Midnight City".into(),
            artist: "M83".into(),
            album: "Hurry Up, We're Dreaming".into(),
            year: Some(2011),
            track_number: Some(2),
            compilation: true,
            ..Default::default()
        };
        let bytes = encode_dmap_edit_payload(&edit);
        assert_eq!(&bytes[0..4], b"mebs");
        let outer_len = u32::from_be_bytes(bytes[4..8].try_into().unwrap()) as usize;
        assert_eq!(outer_len + 8, bytes.len());
        assert_eq!(&bytes[8..12], b"mlit");
        assert!(bytes.windows(4).any(|w| w == b"mikd"));
        assert!(bytes.windows(4).any(|w| w == b"minm"));
        assert!(bytes.windows(4).any(|w| w == b"asar"));
        assert!(bytes.windows(4).any(|w| w == b"asal"));
        assert!(bytes.windows(4).any(|w| w == b"asyr"));
        assert!(bytes.windows(4).any(|w| w == b"astn"));
        assert!(bytes.windows(4).any(|w| w == b"asco"));
    }

    #[test]
    fn parses_cloud_upload_work_orders_and_persists_song_info_overrides() {
        assert_eq!(
            parse_work_order(&json!({"kind": "hash-track", "client-id": 1})),
            Some(CloudWorkOrder::HashTrack { track_id: "1".into() })
        );
        assert_eq!(
            parse_work_order(&json!({"kind": "upload-track", "track-id": "t1", "url": "https://upload.apple.com/put"})),
            Some(CloudWorkOrder::UploadTrack {
                track_id: "t1".into(),
                put_url: "https://upload.apple.com/put".into(),
            })
        );
        assert_eq!(
            parse_work_order(&json!({"kind": "complete"})),
            Some(CloudWorkOrder::Complete)
        );

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("overrides.json");
        let mut overrides = SongInfoOverrides::default();
        overrides.tracks.insert(
            "42".into(),
            SongInfoEdit {
                track_id: "42".into(),
                title: "Edited Title".into(),
                artist: "Edited Artist".into(),
                year: Some(2025),
                ..Default::default()
            },
        );
        overrides.save(&path).unwrap();
        let loaded = SongInfoOverrides::load(&path);
        let mut track = Track {
            id: "42".into(),
            title: "Old".into(),
            artist: "Old".into(),
            ..Track::default()
        };
        loaded.apply_track(&mut track);
        assert_eq!(track.title, "Edited Title");
        assert_eq!(track.artist, "Edited Artist");
        assert_eq!(track.year, "2025");
    }
}
