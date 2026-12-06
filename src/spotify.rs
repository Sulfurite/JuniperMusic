use crate::{
    artist_data::{CACHE_LIFETIME, Lookup},
    catalog::{http_client, limited_body},
    lyrics::{artist_key, latin_key},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use reqwest::{Client, RequestBuilder, StatusCode, Url};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::LazyLock,
};
use tokio::{
    sync::Mutex,
    task::JoinSet,
    time::{Duration, Instant, sleep_until},
};

const MUSICBRAINZ: &str = "https://musicbrainz.org/ws/2/artist";
const SPOTIFY: &str = "https://open.spotify.com/artist";
const MAX_CACHE_ENTRY_BYTES: usize = 1024;
static CLIENT: LazyLock<Option<Client>> = LazyLock::new(|| http_client().ok());
static NEXT_MUSICBRAINZ_REQUEST: Mutex<Option<Instant>> = Mutex::const_new(None);

#[derive(Deserialize, Serialize)]
struct CachedArtist {
    spotify_id: String,
    monthly_listeners: Option<u64>,
    fetched_at: i64,
}

impl CachedArtist {
    fn new(spotify_id: &str, monthly_listeners: Option<u64>) -> Self {
        Self {
            spotify_id: spotify_id.into(),
            monthly_listeners,
            fetched_at: time::OffsetDateTime::now_utc().unix_timestamp(),
        }
    }

    fn load(path: &Path) -> Option<Self> {
        let mut bytes = Vec::new();
        fs::File::open(path)
            .ok()?
            .take((MAX_CACHE_ENTRY_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.len() > MAX_CACHE_ENTRY_BYTES {
            return None;
        }
        let entry: Self = serde_json::from_slice(&bytes).ok()?;
        valid_spotify_id(&entry.spotify_id).then_some(entry)
    }

    fn save(&self, path: &Path) -> io::Result<()> {
        let directory = path.parent().ok_or(io::ErrorKind::NotFound)?;
        fs::create_dir_all(directory)?;
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        serde_json::to_writer(file.as_file_mut(), self)?;
        file.as_file().sync_all()?;
        file.persist(path)?;
        Ok(())
    }

    fn fresh_count(&self) -> Option<(u64, Duration)> {
        let now = time::OffsetDateTime::now_utc().unix_timestamp();
        let age = u64::try_from(now.checked_sub(self.fetched_at)?).ok()?;
        let remaining = CACHE_LIFETIME.checked_sub(Duration::from_secs(age))?;
        if remaining.is_zero() {
            return None;
        }
        Some((self.monthly_listeners?, remaining))
    }
}

fn cache_path(directory: &Path, apple_id: &str) -> Option<PathBuf> {
    valid_apple_id(apple_id).then(|| directory.join(format!("{apple_id}.json")))
}

#[derive(Deserialize)]
struct Search {
    artists: Vec<Artist>,
}

#[derive(Deserialize)]
struct Artist {
    id: String,
    name: String,
    #[serde(default)]
    aliases: Vec<Alias>,
}

#[derive(Deserialize)]
struct Alias {
    name: String,
}

#[derive(Deserialize)]
struct Links {
    relations: Vec<Relation>,
}

#[derive(Deserialize)]
struct Relation {
    url: RelationUrl,
}

#[derive(Deserialize)]
struct RelationUrl {
    resource: String,
}

async fn musicbrainz<T: serde::de::DeserializeOwned>(request: RequestBuilder) -> Option<T> {
    let request = request.header(
        reqwest::header::USER_AGENT,
        concat!(
            "JuniperMusic/",
            env!("CARGO_PKG_VERSION"),
            " (https://github.com/Sulfurite/JuniperMusic)"
        ),
    );
    for attempt in 0..2 {
        let mut next = NEXT_MUSICBRAINZ_REQUEST.lock().await;
        if let Some(next) = *next {
            sleep_until(next).await;
        }
        *next = Some(Instant::now() + Duration::from_secs(1));
        drop(next);

        let response = request.try_clone()?.send().await.ok()?;
        if attempt == 0 && response.status() == StatusCode::SERVICE_UNAVAILABLE {
            continue;
        }
        let bytes = limited_body(response.error_for_status().ok()?, 2 * 1024 * 1024)
            .await
            .ok()?;
        return serde_json::from_slice(&bytes).ok();
    }
    None
}

pub async fn monthly_listeners(lookup: Lookup) -> Option<(u64, Duration)> {
    monthly_listeners_in(lookup, &crate::model::app_data().join("spotify-artists")).await
}

async fn monthly_listeners_in(lookup: Lookup, directory: &Path) -> Option<(u64, Duration)> {
    let path = cache_path(directory, &lookup.apple_id);
    let cached = if let Some(path) = path.clone() {
        tokio::task::spawn_blocking(move || CachedArtist::load(&path))
            .await
            .ok()
            .flatten()
    } else {
        None
    };
    if let Some(count) = cached.as_ref().and_then(CachedArtist::fresh_count) {
        return Some(count);
    }

    let client = CLIENT.as_ref()?;
    let artist = if let Some(cached) = cached {
        match fetch_profile(client, &cached.spotify_id).await {
            Ok(profile) => CachedArtist::new(profile.artist_id()?, profile.stats.monthly_listeners),
            Err(ProfileError::Missing) => find_artist(client, &lookup).await?,
            Err(ProfileError::Unavailable) => return None,
        }
    } else {
        find_artist(client, &lookup).await?
    };

    let count = artist.fresh_count();
    if let Some(path) = path {
        let _ = tokio::task::spawn_blocking(move || artist.save(&path)).await;
    }
    count
}

async fn find_artist(client: &Client, lookup: &Lookup) -> Option<CachedArtist> {
    let expected = artist_key(&lookup.name);
    if expected.is_empty() {
        return None;
    }
    let query = artist_search_query(&lookup.name);
    let search: Search = musicbrainz(client.get(MUSICBRAINZ).query(&[
        ("query", query.as_str()),
        ("fmt", "json"),
        ("limit", "25"),
    ]))
    .await?;

    let mut candidates = BTreeSet::new();
    for artist in search
        .artists
        .into_iter()
        .filter(|artist| {
            artist.id.len() == 36
                && artist
                    .id
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit() || byte == b'-')
                && (artist_key(&artist.name) == expected
                    || artist
                        .aliases
                        .iter()
                        .any(|alias| artist_key(&alias.name) == expected))
        })
        .take(5)
    {
        let Some(links) = musicbrainz::<Links>(
            client
                .get(format!("{MUSICBRAINZ}/{}", artist.id))
                .query(&[("inc", "url-rels"), ("fmt", "json")]),
        )
        .await
        else {
            continue;
        };
        let urls: Vec<_> = links
            .relations
            .iter()
            .filter_map(|relation| Url::parse(&relation.url.resource).ok())
            .collect();
        let ids: BTreeSet<_> = urls
            .iter()
            .filter_map(spotify_artist_id)
            .map(str::to_owned)
            .collect();
        if !ids.is_empty()
            && urls
                .iter()
                .any(|url| apple_artist_id(url) == Some(lookup.apple_id.as_str()))
        {
            return resolve_profiles(client, ids, &lookup.songs, true).await;
        }
        candidates.extend(ids);
    }
    if lookup.songs.is_empty() {
        return None;
    }
    resolve_profiles(client, candidates, &lookup.songs, false).await
}

fn artist_search_query(name: &str) -> String {
    let name = name.trim().replace('\\', "\\\\").replace('"', "\\\"");
    let mut query = format!(r#"artist:"{name}" OR alias:"{name}""#);
    if name.contains('&') {
        let variant = name.replace('&', " i ");
        let variant = variant.split_whitespace().collect::<Vec<_>>().join(" ");
        query.push_str(&format!(r#" OR artist:"{variant}" OR alias:"{variant}""#));
    }
    query
}

async fn resolve_profiles(
    client: &Client,
    ids: BTreeSet<String>,
    songs: &[String],
    linked: bool,
) -> Option<CachedArtist> {
    let mut jobs = JoinSet::new();
    for id in ids.into_iter().take(5) {
        let client = client.clone();
        jobs.spawn(async move { fetch_profile(&client, &id).await });
    }
    let mut profiles = Vec::new();
    while let Some(result) = jobs.join_next().await {
        if let Ok(Ok(profile)) = result {
            profiles.push(profile);
        }
    }
    let (id, count) = select_artist(&profiles, songs, linked)?;
    Some(CachedArtist::new(id, count))
}

fn select_artist<'a>(
    profiles: &'a [SpotifyProfile],
    songs: &[String],
    linked: bool,
) -> Option<(&'a str, Option<u64>)> {
    let known_tracks: HashSet<_> = songs
        .iter()
        .map(|name| latin_key(name))
        .filter(|name| !name.is_empty())
        .collect();
    let mut unique = HashMap::new();
    for profile in profiles {
        let Some(id) = profile.artist_id() else {
            continue;
        };
        let score = profile
            .discography
            .as_ref()
            .and_then(|discography| discography.top_tracks.as_ref())
            .map_or(0, |tracks| {
                tracks
                    .items
                    .iter()
                    .map(|item| latin_key(&item.track.name))
                    .filter(|title| known_tracks.contains(title))
                    .collect::<HashSet<_>>()
                    .len()
            });
        let candidate = unique.entry(id).or_insert((0, None));
        candidate.0 = candidate.0.max(score);
        candidate.1 = candidate.1.or(profile.stats.monthly_listeners);
    }
    if linked && unique.len() == 1 {
        return unique
            .into_iter()
            .next()
            .map(|(id, (_, count))| (id, count));
    }
    let mut matches: Vec<_> = unique
        .into_iter()
        .filter(|(_, (score, _))| *score > 0)
        .collect();
    matches.sort_by_key(|(_, (score, _))| std::cmp::Reverse(*score));
    match matches.as_slice() {
        [(_, (best, _)), (_, (second, _)), ..] if best == second => None,
        [(id, (_, count)), ..] => Some((*id, *count)),
        [] => None,
    }
}

fn apple_artist_id(url: &Url) -> Option<&str> {
    if !matches!(url.host_str(), Some("music.apple.com" | "itunes.apple.com")) {
        return None;
    }
    let mut segments = url.path_segments()?;
    if segments.next()? != "artist" && segments.next()? != "artist" {
        return None;
    }
    let id = segments.next_back()?;
    let id = id.strip_prefix("id").unwrap_or(id);
    valid_apple_id(id).then_some(id)
}

fn valid_apple_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 20 && id.bytes().all(|byte| byte.is_ascii_digit())
}

fn spotify_artist_id(url: &Url) -> Option<&str> {
    if url.host_str() != Some("open.spotify.com") {
        return None;
    }
    let mut segments = url.path_segments()?;
    if segments.next()? != "artist" {
        return None;
    }
    let id = segments.next()?;
    (segments.next().is_none() && valid_spotify_id(id)).then_some(id)
}

fn valid_spotify_id(id: &str) -> bool {
    id.len() == 22 && id.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

#[derive(Deserialize)]
struct SpotifyProfile {
    uri: String,
    stats: SpotifyStats,
    discography: Option<Discography>,
}

impl SpotifyProfile {
    fn artist_id(&self) -> Option<&str> {
        let id = self.uri.strip_prefix("spotify:artist:")?;
        valid_spotify_id(id).then_some(id)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SpotifyStats {
    monthly_listeners: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Discography {
    top_tracks: Option<TopTracks>,
}

#[derive(Deserialize)]
struct TopTracks {
    items: Vec<TopTrack>,
}

#[derive(Deserialize)]
struct TopTrack {
    track: Track,
}

#[derive(Deserialize)]
struct Track {
    name: String,
}

enum ProfileError {
    Missing,
    Unavailable,
}

async fn fetch_profile(client: &Client, id: &str) -> Result<SpotifyProfile, ProfileError> {
    let response = client
        .get(format!("{SPOTIFY}/{id}"))
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .map_err(|_| ProfileError::Unavailable)?;
    if matches!(response.status(), StatusCode::NOT_FOUND | StatusCode::GONE) {
        return Err(ProfileError::Missing);
    }
    let response = response
        .error_for_status()
        .map_err(|_| ProfileError::Unavailable)?;
    let bytes = limited_body(response, 2 * 1024 * 1024)
        .await
        .map_err(|_| ProfileError::Unavailable)?;
    spotify_profile(&bytes, id).ok_or(ProfileError::Unavailable)
}

fn spotify_profile(bytes: &[u8], id: &str) -> Option<SpotifyProfile> {
    let html = std::str::from_utf8(bytes).ok()?;
    let (_, script) = html.split_once(r#"<script id="initialState""#)?;
    let (_, contents) = script.split_once('>')?;
    let (encoded, _) = contents.split_once("</script>")?;
    let mut state: serde_json::Value =
        serde_json::from_slice(&STANDARD.decode(encoded.trim()).ok()?).ok()?;
    let profile = state.pointer_mut(&format!("/entities/items/spotify:artist:{id}"))?;
    serde_json::from_value(profile.take()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_exact_listener_count_from_the_requested_spotify_artist() {
        let id = "4dpARuHxo51G3z768sgnrY";
        let state = serde_json::json!({
            "entities": {"items": {
                format!("spotify:artist:{id}"): {
                    "uri": format!("spotify:artist:{id}"),
                    "stats": {"monthlyListeners": 59_956_042, "followers": 73_852_592},
                    "discography": {"topTracks": {"items": [{"track": {"name": "Hello"}}]}}
                }
            }}
        });
        let encoded = STANDARD.encode(state.to_string());
        let html = format!(r#"<script id="initialState" type="text/plain">{encoded}</script>"#);
        let profile = spotify_profile(html.as_bytes(), id).unwrap();
        assert_eq!(profile.stats.monthly_listeners, Some(59_956_042));
        assert!(spotify_profile(html.as_bytes(), "another-artist").is_none());
    }

    #[test]
    fn reads_only_artist_ids_from_catalog_links() {
        let apple = Url::parse("https://itunes.apple.com/gb/artist/adele/id262836961").unwrap();
        let spotify =
            Url::parse("https://open.spotify.com/artist/4dpARuHxo51G3z768sgnrY?si=example")
                .unwrap();
        assert_eq!(apple_artist_id(&apple), Some("262836961"));
        assert_eq!(spotify_artist_id(&spotify), Some("4dpARuHxo51G3z768sgnrY"));
        let fake = Url::parse("https://example.com/artist/4dpARuHxo51G3z768sgnrY").unwrap();
        assert_eq!(spotify_artist_id(&fake), None);
    }

    #[test]
    fn searches_for_the_transliterated_conjunction_in_artist_names() {
        let query = artist_search_query("Vremya & Steklo");
        assert!(query.contains(r#"artist:"Vremya & Steklo""#));
        assert!(query.contains(r#"alias:"Vremya i Steklo""#));
        assert_eq!(artist_key("Vremya & Steklo"), artist_key("Время и Стекло"));
    }

    #[test]
    fn two_spotify_links_to_one_artist_share_one_count() {
        let profile = |id: &str| SpotifyProfile {
            uri: format!("spotify:artist:{id}"),
            stats: SpotifyStats {
                monthly_listeners: Some(974_750),
            },
            discography: None,
        };
        let id = "0ohUvVskERzK18bvWXFEqi";
        assert_eq!(
            select_artist(&[profile(id), profile(id)], &[], true),
            Some((id, Some(974_750)))
        );
        assert_eq!(
            select_artist(&[profile(id), profile("2eiThpX5zH6LFmqP2HY1hL")], &[], true),
            None
        );
    }

    #[tokio::test]
    async fn uses_fresh_count_from_disk_without_artist_lookup() {
        let directory = tempfile::tempdir().unwrap();
        let path = cache_path(directory.path(), "123").unwrap();
        let mut artist = CachedArtist::new("0ohUvVskERzK18bvWXFEqi", Some(42));
        artist.fetched_at -= 5 * 60;
        artist.save(&path).unwrap();
        let (count, remaining) = monthly_listeners_in(
            Lookup {
                apple_id: "123".into(),
                name: String::new(),
                songs: Vec::new(),
            },
            directory.path(),
        )
        .await
        .unwrap();
        assert_eq!(count, 42);
        assert!(remaining <= Duration::from_secs(5 * 60));
        assert_eq!(
            CachedArtist::load(&path).unwrap().fetched_at,
            artist.fetched_at
        );
    }

    #[test]
    fn expired_counts_keep_the_spotify_id_and_invalid_entries_are_ignored() {
        let directory = tempfile::tempdir().unwrap();
        assert!(cache_path(directory.path(), "../123").is_none());
        let path = cache_path(directory.path(), "123").unwrap();
        let mut artist = CachedArtist::new("0ohUvVskERzK18bvWXFEqi", Some(42));
        artist.fetched_at = 0;
        artist.save(&path).unwrap();
        let cached = CachedArtist::load(&path).unwrap();
        assert_eq!(cached.spotify_id, artist.spotify_id);
        assert!(cached.fresh_count().is_none());
        artist.spotify_id = "../invalid".into();
        artist.save(&path).unwrap();
        assert!(CachedArtist::load(&path).is_none());
    }

    #[tokio::test]
    #[ignore = "uses the public MusicBrainz service and Spotify artist pages"]
    async fn finds_live_spotify_listeners_without_credentials() {
        let directory = tempfile::tempdir().unwrap();
        for (apple_id, name) in [
            ("661654884", "Vremya & Steklo"),
            ("1034284081", "GONE.Fludd"),
            ("1449969935", "Дора"),
            ("262836961", "Adele"),
            ("621768190", "Кино"),
        ] {
            let started = Instant::now();
            let count = tokio::time::timeout(
                Duration::from_secs(12),
                monthly_listeners_in(
                    Lookup {
                        apple_id: apple_id.into(),
                        name: name.into(),
                        songs: Vec::new(),
                    },
                    directory.path(),
                ),
            )
            .await
            .expect("artist lookup fits the engine timeout");
            let (count, _) = count.unwrap_or_else(|| panic!("{name}: missing Spotify count"));
            assert!(count > 0);
            eprintln!("{name}: {count} in {:.2?}", started.elapsed());
        }

        let apple_id = "1034284081";
        let path = cache_path(directory.path(), apple_id).unwrap();
        let mut cached = CachedArtist::load(&path).unwrap();
        assert_eq!(cached.spotify_id, "0ohUvVskERzK18bvWXFEqi");
        cached.fetched_at = 0;
        cached.save(&path).unwrap();
        // An empty name skips MusicBrainz even if the cached Spotify link fails.
        let (count, _) = monthly_listeners_in(
            Lookup {
                apple_id: apple_id.into(),
                name: String::new(),
                songs: Vec::new(),
            },
            directory.path(),
        )
        .await
        .expect("expired count refreshes directly from Spotify");
        assert!(count > 0);
        assert!(CachedArtist::load(&path).unwrap().fresh_count().is_some());
    }
}
