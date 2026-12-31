//! Public cover lookups. The HTTP client never has an Apple or Discord session.
use crate::{catalog, covers, model::Track};
use reqwest::{Client, Url, header};
use serde_json::Value;
use std::{
    collections::{HashMap, VecDeque},
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Album {
    artist: String,
    title: String,
    song: String,
    country: String,
}

fn tag(s: &str) -> Option<&str> {
    let v = s.trim();
    let lower = v.to_ascii_lowercase();
    (v.len() <= 512
        && v.chars().any(char::is_alphanumeric)
        && !v.chars().any(char::is_control)
        && ![
            "://",
            "token=",
            "sig=",
            "authorization:",
            "cookie:",
            "bearer ",
            "?key=",
        ]
        .iter()
        .any(|k| lower.contains(k)))
    .then_some(v)
}

fn words(name: &str) -> Vec<String> {
    let mut name = name.to_lowercase().replace('&', " and ");
    for marker in [
        " feat.",
        " feat ",
        " ft.",
        " featuring ",
        " (feat",
        " [",
        " - single",
        " - ep",
        " (deluxe",
        " (remaster",
        " - remaster",
        " (expanded",
    ] {
        if let Some(i) = name.find(marker) {
            name.truncate(i);
        }
    }
    if let Some(i) = name.find(" (")
        && name[i..].contains("remaster")
    {
        name.truncate(i);
    }
    name.split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(|s| {
            match s {
                "pt" => "part",
                "vol" => "volume",
                "yr" => "your",
                _ => s,
            }
            .to_owned()
        })
        .collect()
}
fn matches_name(a: &str, b: &str, artist: bool) -> bool {
    let (a, b) = (words(a), words(b));
    let initials = |v: &[String]| {
        v.iter()
            .filter_map(|s| s.chars().next())
            .collect::<String>()
    };
    if a.is_empty() || b.is_empty() {
        return false;
    }
    a.concat() == b.concat()
        || artist
            && ((a.len() >= 3 && initials(&a) == b.concat())
                || (b.len() >= 3 && initials(&b) == a.concat()))
}

impl Album {
    pub(super) fn uploaded(track: &Track) -> Option<Self> {
        let artist = tag(&track.artist)?;
        let title = tag(&track.album).unwrap_or_default();
        let song = tag(&track.title).unwrap_or_default();
        if title.is_empty() && song.is_empty() {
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
            song: song.into(),
            country,
        })
    }

    fn accepts(&self, artist: &str, title: &str, song: bool) -> bool {
        matches_name(artist, &self.artist, true)
            && matches_name(title, if song { &self.song } else { &self.title }, false)
    }
    fn itunes(&self, results: &Value, song: bool) -> Option<String> {
        results["results"].as_array()?.iter().find_map(|r| {
            if !self.accepts(
                r["artistName"].as_str()?,
                r[if song { "trackName" } else { "collectionName" }].as_str()?,
                song,
            ) {
                return None;
            }
            public_url(&r["artworkUrl100"].as_str()?.replace("/100x100", "/512x512"))
        })
    }
    fn deezer(&self, results: &Value, song: bool) -> Option<String> {
        results["data"].as_array()?.iter().find_map(|r| {
            if !self.accepts(r["artist"]["name"].as_str()?, r["title"].as_str()?, song) {
                return None;
            }
            let album = if song { &r["album"] } else { r };
            let url = covers::public_link(
                album["cover_big"]
                    .as_str()
                    .or_else(|| album["cover_xl"].as_str())?,
            )?;
            let host = url.domain()?;
            (host.ends_with(".dzcdn.net") || host.ends_with(".deezer.com"))
                .then(|| covers::discord_url(url.as_str()))?
        })
    }
    fn group(&self, results: &Value) -> Option<String> {
        results["release-groups"].as_array()?.iter().find_map(|r| {
            let credit = &r["artist-credit"][0];
            let artist = credit["artist"]["name"]
                .as_str()
                .or_else(|| credit["name"].as_str())?;
            if !self.accepts(artist, r["title"].as_str()?, false) {
                return None;
            }
            let id = r["id"].as_str()?;
            (id.len() == 36
                && id.bytes().enumerate().all(|(i, c)| {
                    if [8, 13, 18, 23].contains(&i) {
                        c == b'-'
                    } else {
                        c.is_ascii_hexdigit()
                    }
                }))
            .then(|| id.into())
        })
    }
}

pub(super) fn public_url(raw: &str) -> Option<String> {
    let url = catalog::artwork_url(raw, 512)?;
    (!catalog::private_artwork(&url) && url.as_str().len() <= 256).then(|| url.into())
}

fn archive_link(raw: &str) -> Option<Url> {
    let url = covers::public_link(raw)?;
    let host = url.domain()?;
    (url.as_str().len() <= 256
        && (host == "coverartarchive.org"
            || host == "archive.org"
            || host.ends_with(".archive.org")))
    .then_some(url)
}

const CAPACITY: usize = 128;
#[derive(Default)]
pub(super) struct Cache {
    entries: VecDeque<(Album, Option<String>, Instant)>,
    client: Option<Client>,
    retry: HashMap<&'static str, Instant>,
}
impl Cache {
    pub(super) fn get(&self, key: &Album) -> Option<(&Option<String>, Instant)> {
        let now = Instant::now();
        self.entries
            .iter()
            .rev()
            .find(|(k, hit, until)| {
                *until > now
                    && (k == key
                        || (hit.is_some()
                            && !key.title.is_empty()
                            && k.artist == key.artist
                            && k.title == key.title
                            && k.country == key.country))
            })
            .map(|(_, url, until)| (url, *until))
    }
    fn remember(&mut self, key: Album, url: Option<String>, ttl: Duration) {
        self.entries
            .retain(|(album, _, until)| *until > Instant::now() && *album != key);
        if self.entries.len() >= CAPACITY {
            self.entries.pop_front();
        }
        self.entries.push_back((key, url, Instant::now() + ttl));
    }
    pub(super) async fn fetch(&mut self, key: Album) {
        if self.client.is_none() {
            self.client = Client::builder()
                .https_only(true)
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(3))
                .user_agent("JuniperMusic/0.3 (https://github.com/Sulfurite/JuniperMusic)")
                .build()
                .ok();
        }
        let url = tokio::time::timeout(Duration::from_secs(16), self.search(&key))
            .await
            .ok()
            .flatten();
        let seconds = if url.is_some() {
            86400
        } else if self.retry.values().any(|d| *d > Instant::now()) {
            60
        } else {
            900
        };
        self.remember(key, url, Duration::from_secs(seconds));
    }
    fn delay(&mut self, host: &'static str, reply: &reqwest::Response) {
        if matches!(reply.status().as_u16(), 429 | 503) {
            let seconds = reply
                .headers()
                .get(header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(60)
                .clamp(5, 900);
            self.retry
                .insert(host, Instant::now() + Duration::from_secs(seconds));
        }
    }
    async fn json(&mut self, url: &'static str, query: &[(&str, &str)]) -> Option<Value> {
        if self.retry.get(url).is_some_and(|t| *t > Instant::now()) {
            return None;
        }
        if url.contains("musicbrainz.org") {
            self.retry
                .insert(url, Instant::now() + Duration::from_secs(1));
        }
        let reply = self
            .client
            .as_ref()?
            .get(url)
            .query(query)
            .send()
            .await
            .ok()?;
        self.delay(url, &reply);
        if !reply.status().is_success() {
            return None;
        }
        let bytes = catalog::limited_body(reply, 512 * 1024).await.ok()?;
        serde_json::from_slice(&bytes).ok()
    }
    async fn archive(&mut self, id: &str) -> Option<String> {
        const HOST: &str = "coverartarchive.org";
        if self.retry.get(HOST).is_some_and(|t| *t > Instant::now()) {
            return None;
        }
        let mut url = archive_link(&format!(
            "https://coverartarchive.org/release-group/{id}/front-500"
        ))?;
        for _ in 0..=5 {
            let reply = self.client.as_ref()?.head(url.clone()).send().await.ok()?;
            self.delay(HOST, &reply);
            if reply.status().is_success() {
                return Some(url.into());
            }
            if !reply.status().is_redirection() {
                return None;
            }
            let target = url
                .join(reply.headers().get(header::LOCATION)?.to_str().ok()?)
                .ok()?;
            url = archive_link(target.as_str())?;
        }
        None
    }
    async fn search(&mut self, key: &Album) -> Option<String> {
        for song in [false, true] {
            let title = if song { &key.song } else { &key.title };
            if title.is_empty() {
                continue;
            }
            let artist = words(&key.artist).join(" ");
            let title = words(title).join(" ");
            let term = format!("{artist} {title}");
            let entity = if song { "song" } else { "album" };
            for country in
                std::iter::once(key.country.as_str()).chain((key.country != "us").then_some("us"))
            {
                if let Some(data) = self
                    .json(
                        "https://itunes.apple.com/search",
                        &[
                            ("country", country),
                            ("entity", entity),
                            ("limit", "12"),
                            ("term", &term),
                        ],
                    )
                    .await
                    && let Some(url) = key.itunes(&data, song)
                {
                    return Some(url);
                }
            }
            let url = if song {
                "https://api.deezer.com/search/track"
            } else {
                "https://api.deezer.com/search/album"
            };
            if let Some(data) = self.json(url, &[("q", &term), ("limit", "12")]).await
                && let Some(url) = key.deezer(&data, song)
            {
                return Some(url);
            }
            if !song {
                let query = format!("artist:\"{artist}\" AND releasegroup:\"{title}\"");
                if let Some(data) = self
                    .json(
                        "https://musicbrainz.org/ws/2/release-group/",
                        &[("query", &query), ("fmt", "json"), ("limit", "10")],
                    )
                    .await
                    && let Some(id) = key.group(&data)
                    && let Some(url) = self.archive(&id).await
                {
                    return Some(url);
                }
            }
        }
        None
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
    fn only_tracks_missing_public_art_use_raw_tags() {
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
        assert!(song(&upload).cover_key.is_some());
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
        assert!(key.itunes(&found, false).is_none());
        found["results"]
            .as_array_mut()
            .unwrap()
            .push(entry("BAND", "Record - EP", art));
        assert_eq!(
            key.itunes(&found, false).unwrap(),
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

    #[test]
    fn provider_matching_and_privacy() {
        assert!(matches_name("Godspeed You! Black Emperor", "GYBE", true));
        assert!(matches_name(
            "Pt. 2 & Yr Vol. 1 (Deluxe Edition)",
            "Part 2 and Your Volume 1 [2024]",
            false
        ));
        assert!(matches_name("Band feat. Singer", "band", true));
        assert!(!matches_name("Band 2", "Band", true));
        assert!(tag("https://private.invalid/?sig=x").is_none());
        let mut key = Album::uploaded(&track()).unwrap();
        key.song = "Tune".into();
        let image = "https://e-cdns-images.dzcdn.net/images/cover/test/500.jpg";
        let album = json!({"artist":{"name":"Band"},"title":"Record","cover_big":image});
        let song = json!({"artist":{"name":"Band"},"title":"Tune","album":album});
        assert_eq!(
            key.deezer(&json!({"data":[album]}), false).as_deref(),
            Some(image)
        );
        assert_eq!(
            key.deezer(&json!({"data":[song]}), true).as_deref(),
            Some(image)
        );
        assert!(
            key.itunes(
                &json!({"results":[{"artistName":"Band","trackName":"Tune",
            "artworkUrl100":"https://is1.mzstatic.com/a/100x100bb.jpg"}]}),
                true
            )
            .is_some()
        );
        let id = "48140466-cff6-3222-bd55-63c27e43190d";
        let group = json!({"id":id,"title":"Record","artist-credit":[{"artist":{"name":"Band"}}]});
        assert_eq!(
            key.group(&json!({"release-groups":[group]})).as_deref(),
            Some(id)
        );
        assert!(archive_link("https://ia800.us.archive.org/image.jpg").is_some());
        assert!(archive_link("https://archive.org.evil.com/img").is_none());
        assert!(archive_link("https://archive.org/img?sig=private").is_none());
    }
}
