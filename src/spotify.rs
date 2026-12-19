use crate::{
    artist_data::{ArtistDataProvider, ArtistInfo, CACHE_LIFETIME, FetchError, Lookup},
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
const USER_AGENT: &str = concat!(
    "JuniperMusic/", env!("CARGO_PKG_VERSION"), " (https://github.com/Sulfurite/JuniperMusic)"
);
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

    fn display_count(&self) -> Option<(u64, Duration)> {
        let age = time::OffsetDateTime::now_utc().unix_timestamp().checked_sub(self.fetched_at)?;
        let age = Duration::from_secs(age.try_into().ok()?);
        if age > Duration::from_secs(7 * 86400) { return None; }
        Some((self.monthly_listeners?, CACHE_LIFETIME.saturating_sub(age)))
    }

    fn fresh_count(&self) -> Option<(u64, Duration)> {
        self.display_count().filter(|(_, left)| !left.is_zero())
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

async fn musicbrainz<T: serde::de::DeserializeOwned>(request: RequestBuilder) -> Result<T, FetchError> {
    let mut next = NEXT_MUSICBRAINZ_REQUEST.lock().await;
    if let Some(next) = *next {
        // An overloaded metadata server should not stall the Spotify page.
        if next.saturating_duration_since(Instant::now()) > Duration::from_secs(1) {
            return Err(FetchError::Discovery);
        }
        sleep_until(next).await;
    }
    *next = Some(Instant::now() + Duration::from_secs(1));
    drop(next);

    let response = request
        .header(reqwest::header::USER_AGENT, USER_AGENT)
        .timeout(Duration::from_secs(3))
        .send().await.map_err(|_| FetchError::Discovery)?;
    if matches!(response.status(), StatusCode::SERVICE_UNAVAILABLE | StatusCode::TOO_MANY_REQUESTS) {
        let delay = response.headers().get(reqwest::header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok()?.parse::<u64>().ok())
            .unwrap_or(30).clamp(1, 3600);
        *NEXT_MUSICBRAINZ_REQUEST.lock().await = Some(Instant::now() + Duration::from_secs(delay));
        return Err(FetchError::Discovery);
    }
    let response = response.error_for_status().map_err(|_| FetchError::Discovery)?;
    let bytes = limited_body(response, 2 * 1024 * 1024)
        .await.map_err(|_| FetchError::Discovery)?;
    serde_json::from_slice(&bytes).map_err(|_| FetchError::Discovery)
}

/// Spotify's public artist page, resolved once and reused across sessions.
pub struct SpotifyPage {
    path: Option<PathBuf>,
    entry: Option<CachedArtist>,
}

fn info((count, cache_lifetime): (u64, Duration)) -> ArtistInfo {
    ArtistInfo { monthly_listeners: Some(count), upcoming: None, cache_lifetime }
}

impl SpotifyPage {
    pub async fn open(apple_id: &str, directory: &Path) -> Self {
        let path = cache_path(directory, apple_id);
        let entry = match path.clone() {
            Some(file) => tokio::task::spawn_blocking(move || CachedArtist::load(&file)).await.ok().flatten(),
            None => None,
        };
        Self { path, entry }
    }

    /// The ID outlives the displayed count. A zero lifetime means refresh in the background.
    pub fn preview(&self) -> Option<ArtistInfo> {
        self.entry.as_ref()?.display_count().map(info)
    }

    async fn refresh(&self, lookup: &Lookup) -> Result<Option<(u64, Duration)>, FetchError> {
        let client = CLIENT.as_ref().ok_or(FetchError::Unavailable)?;
        let artist = if let Some(cached) = &self.entry {
            match fetch_profile(client, &cached.spotify_id).await {
                Ok(profile) => {
                    let id = profile.artist_id().ok_or(FetchError::Format)?;
                    Some(CachedArtist::new(id, profile.stats.monthly_listeners))
                }
                Err(ProfileError::Missing) => find_artist(client, lookup).await?,
                Err(ProfileError::Failed(error)) => return Err(error),
            }
        } else {
            find_artist(client, lookup).await?
        };
        let Some(artist) = artist else { return Ok(None) };
        let count = artist.fresh_count();
        // Keep a known count if a transient response omits it. With a newly discovered
        // link, persist the ID even if the page did not publish statistics.
        if let Some(path) = self.path.clone()
            && (count.is_some() || self.entry.as_ref().is_none_or(|old| old.spotify_id != artist.spotify_id))
        {
            let _ = tokio::task::spawn_blocking(move || artist.save(&path)).await;
        }
        Ok(count)
    }
}

impl ArtistDataProvider for SpotifyPage {
    async fn fetch(&self, lookup: Lookup) -> Result<Option<ArtistInfo>, FetchError> {
        Ok(self.refresh(&lookup).await?.map(info))
    }
}

#[cfg(test)]
async fn monthly_listeners_in(lookup: Lookup, directory: &Path) -> Result<Option<(u64, Duration)>, FetchError> {
    let page = SpotifyPage::open(&lookup.apple_id, directory).await;
    if let Some(count) = page.entry.as_ref().and_then(CachedArtist::fresh_count) {
        return Ok(Some(count));
    }
    page.refresh(&lookup).await
}

/// Exact public Apple Music artist ID (P2850) to Spotify ID (P1902).
/// Only send the numeric catalog ID. Never guess between multiple matches.
async fn wikidata_artist(client: &Client, apple_id: &str) -> Option<String> {
    if !valid_apple_id(apple_id) {
        return None;
    }
    let query = format!(
        r#"SELECT DISTINCT ?spotify WHERE {{ ?artist wdt:P2850 "{apple_id}" ; wdt:P1902 ?spotify . }} LIMIT 2"#
    );
    // Let a cold TLS connection finish. Two identical short deadlines can fail twice
    // on a slow link; bound both attempts together so there is time for Spotify.
    let deadline = Instant::now() + Duration::from_secs(8);
    for attempt in 0..2 {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining < Duration::from_millis(500) { break; }
        let response = client.get("https://query.wikidata.org/sparql")
            .header(reqwest::header::USER_AGENT, USER_AGENT)
            .header(reqwest::header::ACCEPT, "application/sparql-results+json")
            .query(&[("query", query.as_str()), ("format", "json")])
            .timeout(remaining)
            .send().await;
        let transient = match &response {
            Err(error) => error.is_connect() && !error.is_timeout(),
            Ok(r) => matches!(r.status(), StatusCode::BAD_GATEWAY | StatusCode::GATEWAY_TIMEOUT)
                && !r.headers().contains_key(reqwest::header::RETRY_AFTER),
        };
        if attempt == 0 && transient {
            #[cfg(test)]
            eprintln!("Transient Wikidata response: {:?}", response.as_ref().map(|r| r.status()).map_err(|e| e.is_timeout()));
            tokio::time::sleep(Duration::from_millis(150)).await;
            continue;
        }
        let response = response.ok()?.error_for_status().ok()?;
        let bytes = limited_body(response, 16 * 1024).await.ok()?;
        return wikidata_id(&bytes);
    }
    None
}

fn wikidata_id(bytes: &[u8]) -> Option<String> {
    let result: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let [row] = result.pointer("/results/bindings")?.as_array()?.as_slice() else {
        return None;
    };
    let id = row.pointer("/spotify/value")?.as_str()?;
    valid_spotify_id(id).then(|| id.to_owned())
}

async fn find_artist(client: &Client, lookup: &Lookup) -> Result<Option<CachedArtist>, FetchError> {
    // Let the exact-ID lookup run alone on fast connections. When it stalls, give
    // MusicBrainz the rest of the same 12 s budget rather than starting it at the end.
    let exact = wikidata_artist(client, &lookup.apple_id);
    tokio::pin!(exact);
    let fallback = find_by_name(client, lookup);
    tokio::pin!(fallback);
    let mut fallback_result = None;
    let id = tokio::select! {
        id = &mut exact => id,
        _ = tokio::time::sleep(Duration::from_secs(3)) => {
            tokio::select! {
                id = &mut exact => id,
                result = &mut fallback => {
                    // A matching name is never preferred over an exact catalog link.
                    fallback_result = Some(result);
                    exact.await
                }
            }
        }
    };
    if let Some(id) = id {
        match fetch_profile(client, &id).await {
            Ok(profile) => return Ok(Some(CachedArtist::new(&id, profile.stats.monthly_listeners))),
            Err(ProfileError::Failed(error)) => return Err(error),
            Err(ProfileError::Missing) => {}
        }
    }
    match fallback_result {
        Some(result) => result,
        None => fallback.await,
    }
}

async fn find_by_name(client: &Client, lookup: &Lookup) -> Result<Option<CachedArtist>, FetchError> {
    let expected = artist_key(&lookup.name);
    if expected.is_empty() {
        return Ok(None);
    }
    let query = artist_search_query(&lookup.name);
    let search: Search = musicbrainz(client.get(MUSICBRAINZ).query(&[
        ("query", query.as_str()),
        ("fmt", "json"),
        ("limit", "25"),
    ]))
    .await?;

    let mut candidates = BTreeSet::new();
    let mut incomplete = false;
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
        let links = match musicbrainz::<Links>(
            client
                .get(format!("{MUSICBRAINZ}/{}", artist.id))
                .query(&[("inc", "url-rels"), ("fmt", "json")]),
        )
        .await
        {
            Ok(links) => links,
            Err(_) => {
                incomplete = true;
                break;
            }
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
    if !lookup.songs.is_empty()
        && let Some(profile) = resolve_profiles(client, candidates, &lookup.songs, false).await?
    {
        return Ok(Some(profile));
    }
    if incomplete { Err(FetchError::Discovery) } else { Ok(None) }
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
) -> Result<Option<CachedArtist>, FetchError> {
    let mut jobs = JoinSet::new();
    for id in ids.into_iter().take(5) {
        let client = client.clone();
        jobs.spawn(async move { fetch_profile(&client, &id).await });
    }
    let mut profiles = Vec::new();
    let mut failure = None;
    while let Some(result) = jobs.join_next().await {
        match result {
            Ok(Ok(profile)) => profiles.push(profile),
            Ok(Err(ProfileError::Failed(error))) => failure = failure.max(Some(error)),
            Ok(Err(ProfileError::Missing)) | Err(_) => {}
        }
    }
    // Pages that no longer read mean the format changed, not that the artist is unknown.
    if profiles.is_empty()
        && let Some(error) = failure
    {
        return Err(error);
    }
    Ok(select_artist(&profiles, songs, linked).map(|(id, count)| CachedArtist::new(id, count)))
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
    /// The page is gone: the artist moved.
    Missing,
    Failed(FetchError),
}

async fn fetch_profile(client: &Client, id: &str) -> Result<SpotifyProfile, ProfileError> {
    let response = client
        .get(format!("{SPOTIFY}/{id}"))
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .map_err(|_| ProfileError::Failed(FetchError::Unavailable))?;
    if matches!(response.status(), StatusCode::NOT_FOUND | StatusCode::GONE) {
        return Err(ProfileError::Missing);
    }
    let response = response
        .error_for_status()
        .map_err(|_| ProfileError::Failed(FetchError::Unavailable))?;
    let bytes = limited_body(response, 2 * 1024 * 1024)
        .await
        .map_err(|_| ProfileError::Failed(FetchError::Unavailable))?;
    spotify_profile(&bytes, id).ok_or(ProfileError::Failed(FetchError::Format))
}

/// The artist's entry in the page's `initialState` script: base64 JSON.
fn spotify_profile(bytes: &[u8], id: &str) -> Option<SpotifyProfile> {
    let html = std::str::from_utf8(bytes).ok()?;
    let (_, script) = html.split_once(r#"<script id="initialState""#)?;
    let (_, contents) = script.split_once('>')?;
    let (encoded, _) = contents.split_once("</script>")?;
    let mut state: serde_json::Value =
        serde_json::from_slice(&STANDARD.decode(encoded.trim()).ok()?).ok()?;
    let profile = state.pointer_mut(&format!("/entities/items/spotify:artist:{id}"))?;
    let profile: SpotifyProfile = serde_json::from_value(profile.take()).ok()?;
    (profile.artist_id() == Some(id)).then_some(profile)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wikidata_needs_a_single_valid_artist_link() {
        let parse = |ids: &[&str]| {
            let rows = ids.iter().map(|id| serde_json::json!({"spotify": {"value": id}})).collect::<Vec<_>>();
            let json = serde_json::json!({"results":{"bindings":rows}});
            wikidata_id(json.to_string().as_bytes())
        };
        let id = "4dpARuHxo51G3z768sgnrY";
        assert_eq!(parse(&[id]).as_deref(), Some(id));
        assert!(parse(&[id, "0ohUvVskERzK18bvWXFEqi"]).is_none());
        assert!(parse(&[]).is_none());
        assert!(parse(&["../artist"]).is_none());
        assert!(wikidata_id(b"<html>").is_none());
    }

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

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)).unwrap()
    }

    /// The saved page, the MusicBrainz answers and what is read from them; a page whose state
    /// moved must fail as a format change.
    #[test]
    fn reads_the_fixture_pages() {
        let id = "0AbCdEfGhIjKlMnOpQrStU";
        let profile = spotify_profile(&fixture("spotify/artist.html"), id).expect("the fixture page reads");
        assert_eq!(profile.stats.monthly_listeners, Some(987_654));
        assert_eq!(profile.artist_id(), Some(id));
        let songs = ["First Light".to_owned()];
        assert_eq!(select_artist(std::slice::from_ref(&profile), &songs, false), Some((id, Some(987_654))));
        assert!(spotify_profile(&fixture("spotify/artist-changed.html"), id).is_none());

        let search: Search = serde_json::from_slice(&fixture("musicbrainz/search.json")).unwrap();
        assert_eq!(search.artists[0].name, "Juniper Fixture");
        assert_eq!(artist_key(&search.artists[0].aliases[0].name), artist_key("Джунипер Фикстура"));
        let links: Links = serde_json::from_slice(&fixture("musicbrainz/url-rels.json")).unwrap();
        let urls: Vec<_> = links.relations.iter().filter_map(|relation| Url::parse(&relation.url.resource).ok()).collect();
        assert_eq!(urls.iter().filter_map(spotify_artist_id).collect::<Vec<_>>(), [id]);
        assert_eq!(urls.iter().find_map(apple_artist_id), Some("1234567890"));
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
        .unwrap()
        .unwrap();
        assert_eq!(count, 42);
        assert!(remaining <= Duration::from_secs(5 * 60));
        assert_eq!(
            CachedArtist::load(&path).unwrap().fetched_at,
            artist.fetched_at
        );
    }

    #[tokio::test]
    async fn preview_never_renews_a_stale_count_or_forgets_the_artist_link() {
        let dir = tempfile::tempdir().unwrap();
        let path = cache_path(dir.path(), "123").unwrap();
        let mut artist = CachedArtist::new("0ohUvVskERzK18bvWXFEqi", Some(2400));
        artist.fetched_at -= 3600;
        artist.save(&path).unwrap();
        let start = Instant::now();
        let page = SpotifyPage::open("123", dir.path()).await;
        let preview = page.preview().unwrap();
        eprintln!("Spotify preview from disk: {:?}", start.elapsed());
        assert_eq!(preview.monthly_listeners, Some(2400));
        assert!(preview.cache_lifetime.is_zero());
        assert_eq!(CachedArtist::load(&path).unwrap().fetched_at, artist.fetched_at);
        artist.fetched_at -= 7 * 86400;
        artist.save(&path).unwrap();
        let old = SpotifyPage::open("123", dir.path()).await;
        assert!(old.preview().is_none());
        assert_eq!(old.entry.unwrap().spotify_id, artist.spotify_id);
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
    #[ignore = "uses a public Spotify artist page without MusicBrainz"]
    async fn refreshes_live_spotify_by_cached_id() {
        let directory = tempfile::tempdir().unwrap();
        let apple_id = "262836961";
        let path = cache_path(directory.path(), apple_id).unwrap();
        let mut artist = CachedArtist::new("4dpARuHxo51G3z768sgnrY", Some(42));
        artist.fetched_at -= 3600;
        artist.save(&path).unwrap();
        let start = Instant::now();
        let page = SpotifyPage::open(apple_id, directory.path()).await;
        let preview = page.preview().unwrap();
        assert_eq!(preview.monthly_listeners, Some(42));
        assert!(preview.cache_lifetime.is_zero());
        eprintln!("Disk preview in {:?}", start.elapsed());
        let count = page.refresh(&Lookup {
            apple_id: apple_id.into(), name: String::new(), songs: vec![],
        }).await.unwrap().unwrap().0;
        eprintln!("Direct Spotify refresh in {:?}", start.elapsed());
        assert!(count > 42);
        assert_eq!(CachedArtist::load(&path).unwrap().fresh_count().unwrap().0, count);
    }

    #[tokio::test]
    #[ignore = "uses public Wikidata, MusicBrainz and Spotify artist pages"]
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
            let (count, _) = count
                .unwrap_or_else(|error| panic!("{name}: lookup failed: {error:?}"))
                .unwrap_or_else(|| panic!("{name}: missing Spotify count"));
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
        .ok()
        .flatten()
        .expect("expired count refreshes directly from Spotify");
        assert!(count > 0);
        assert!(CachedArtist::load(&path).unwrap().fresh_count().is_some());
    }
}
