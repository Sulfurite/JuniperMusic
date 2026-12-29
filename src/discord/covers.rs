//! Public Apple artwork for iCloud uploads, cached for one connected Discord session.
use crate::{catalog, model::Track};
use serde_json::Value;
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Album {
    artist: String,
    title: String,
    country: String,
}

impl Album {
    pub(super) fn uploaded(track: &Track) -> Option<Self> {
        let artist = track.artist.trim();
        let title = track.album.trim();
        if !track.uploaded()
            || [artist, title]
                .iter()
                .any(|tag| tag.len() > 512 || !tag.chars().any(char::is_alphanumeric))
        {
            return None;
        }
        let country =
            if track.store.len() == 2 && track.store.bytes().all(|c| c.is_ascii_alphabetic()) {
                track.store.to_ascii_lowercase()
            } else {
                "us".into()
            };
        Some(Self {
            artist: artist.into(),
            title: title.into(),
            country,
        })
    }

    fn find(&self, results: &Value) -> Option<String> {
        let artist = normalized(&self.artist);
        let title = normalized(&self.title);
        results["results"].as_array()?.iter().find_map(|item| {
            if normalized(item["artistName"].as_str()?) != artist
                || normalized(item["collectionName"].as_str()?) != title
            {
                return None;
            }
            let art = item["artworkUrl100"].as_str()?;
            public_url(&art.replace("/100x100", "/512x512"))
        })
    }
}

fn normalized(name: &str) -> String {
    let name = name.trim().to_lowercase();
    let name = [" - single", " - ep", " (remastered)"]
        .iter()
        .find_map(|suffix| name.strip_suffix(suffix))
        .unwrap_or(&name);
    name.chars().filter(|c| c.is_alphanumeric()).collect()
}

pub(super) fn public_url(raw: &str) -> Option<String> {
    let url = catalog::artwork_url(raw, 512)?;
    (!catalog::private_artwork(&url) && url.as_str().len() <= 256).then(|| url.into())
}

const CAPACITY: usize = 128;

#[derive(Default)]
pub(super) struct Cache {
    entries: VecDeque<(Album, Option<String>, Instant)>,
    client: Option<reqwest::Client>,
}

impl Cache {
    // A cached miss is distinct from an album we have never checked.
    pub(super) fn get(&self, key: &Album) -> Option<(&Option<String>, Instant)> {
        let now = Instant::now();
        self.entries
            .iter()
            .rev()
            .find(|(album, _, until)| album == key && *until > now)
            .map(|(_, url, until)| (url, *until))
    }

    fn remember(&mut self, key: Album, url: Option<String>, ttl: Duration) {
        if self.entries.len() == CAPACITY {
            self.entries.pop_front();
        }
        self.entries.push_back((key, url, Instant::now() + ttl));
    }

    pub(super) async fn fetch(&mut self, key: Album) {
        let answer = tokio::time::timeout(Duration::from_secs(8), self.search(&key)).await;
        let (url, seconds) = match answer {
            Ok(Ok(Some(url))) => (Some(url), 24 * 3600),
            Ok(Ok(None)) => (None, 900),
            _ => (None, 60),
        };
        self.remember(key, url, Duration::from_secs(seconds));
    }

    async fn search(&mut self, key: &Album) -> Result<Option<String>, ()> {
        if self.client.is_none() {
            self.client = Some(
                reqwest::Client::builder()
                    .https_only(true)
                    .redirect(reqwest::redirect::Policy::none())
                    .timeout(Duration::from_secs(4))
                    .build()
                    .map_err(|_| ())?,
            );
        }
        let client = self.client.as_ref().ok_or(())?;
        // Never send the song ID, signed artwork address, Discord text, or Apple credentials.
        let term = format!("{} {}", key.artist, key.title);
        let fallback = (key.country != "us").then_some("us");
        for country in std::iter::once(key.country.as_str()).chain(fallback) {
            let reply = client
                .get("https://itunes.apple.com/search")
                .query(&[
                    ("term", term.as_str()),
                    ("entity", "album"),
                    ("limit", "10"),
                    ("country", country),
                ])
                .send()
                .await
                .map_err(|_| ())?;
            if !reply.status().is_success() {
                return Err(());
            }
            let bytes = catalog::limited_body(reply, 256 * 1024)
                .await
                .map_err(|_| ())?;
            let results = serde_json::from_slice::<Value>(&bytes).map_err(|_| ())?;
            if let Some(url) = key.find(&results) {
                return Ok(Some(url));
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Settings;
    use serde_json::json;

    fn track() -> Track {
        Track {
            id: "i.local".into(),
            artist: "Band".into(),
            album: "Record".into(),
            art: Some("https://user.blobstore.apple.com/private?sig=secret".into()),
            ..Default::default()
        }
    }

    #[test]
    fn only_uploads_missing_public_art_use_raw_tags() {
        let mut settings = Settings::default();
        settings.discord_format.line2_template = "custom: {artist}".into();
        let song = |track: &Track| {
            super::super::presence(&settings, Some(track), None)
                .unwrap()
                .song
                .unwrap()
        };
        let mut upload = track();
        let item = song(&upload);
        assert_eq!(item.artist, "custom: Band");
        assert_eq!(item.cover_key.unwrap().artist, "Band");
        assert!(item.artwork.is_none());
        upload.art = Some("https://is1.mzstatic.com/a/{w}x{h}bb.jpg".into());
        assert!(song(&upload).cover_key.is_none());
        upload.art = None;
        upload.id = "123".into();
        assert!(song(&upload).cover_key.is_none());
        settings.discord_enabled = false;
        assert!(super::super::presence(&settings, Some(&track()), None).is_none());
    }

    #[test]
    fn only_matching_public_apple_art_is_returned() {
        let key = Album::uploaded(&track()).unwrap();
        let entry = |by: &str, album: &str, art: &str| json!({"artistName": by, "collectionName": album, "artworkUrl100": art});
        let art = "https://is1.mzstatic.com/a/100x100bb.jpg";
        let mut found = json!({"results": [
            entry("Band 2", "Record", art),
            entry("Band", "Record 2", art),
            entry("Band", "Record", "https://user.blobstore.apple.com/private?sig=secret"),
            entry("Band", "Record", "https://is1.mzstatic.com/private?token=secret"),
            entry("Band", "Record", "https://is1.mzstatic.com.example.org/100x100bb.jpg"),
        ]});
        assert!(key.find(&found).is_none());
        found["results"]
            .as_array_mut()
            .unwrap()
            .push(entry("BAND", "Record - EP", art));
        assert_eq!(
            key.find(&found).unwrap(),
            "https://is1.mzstatic.com/a/512x512bb.jpg"
        );
    }

    #[test]
    fn bounded_cache_remembers_misses_and_expires() {
        let mut cache = Cache::default();
        let mut album = Album::uploaded(&track()).unwrap();
        let ttl = Duration::from_secs(60);
        cache.remember(album.clone(), None, Duration::ZERO);
        assert!(cache.get(&album).is_none());
        cache.remember(album.clone(), None, ttl);
        let (miss, retry_at) = cache.get(&album).unwrap();
        assert!(miss.is_none());
        assert!(retry_at > Instant::now());
        for i in 0..CAPACITY {
            album.title = i.to_string();
            cache.remember(album.clone(), Some("public".into()), ttl);
        }
        assert_eq!(cache.entries.len(), CAPACITY);
        assert!(cache.get(&Album::uploaded(&track()).unwrap()).is_none());
        assert_eq!(cache.get(&album).unwrap().0.as_deref(), Some("public"));
    }
}
