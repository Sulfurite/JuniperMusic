//! Search YouTube Data API for music videos and rank the returned metadata.

#[cfg(feature = "youtube-video")]
pub(crate) mod player;

use serde::Deserialize;
use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Video {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) channel: String,
    pub(crate) embeddable: bool,
    duration: Option<u64>,
    year: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ClipQuery {
    pub(crate) id: String,
    pub(crate) artist: String,
    pub(crate) title: String,
    pub(crate) album: String,
    pub(crate) year: String,
    pub(crate) duration_ms: u64,
    pub(crate) region: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Results {
    pub(crate) recommended: bool,
    pub(crate) videos: Vec<Video>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SearchError {
    Key,
    Quota,
    Network,
}

impl SearchError {
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::Key => {
                "YouTube не принял ключ API. Проверьте его и включите YouTube Data API v3 в Google Cloud."
            }
            Self::Quota => "Квота YouTube Data API исчерпана. Повторите попытку позже.",
            Self::Network => "Не удалось связаться с YouTube.",
        }
    }
}

pub(crate) fn valid_id(id: &str) -> bool {
    id.len() == 11
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

pub(crate) fn watch_url(id: &str) -> String {
    format!("https://www.youtube.com/watch?v={id}")
}

/// A pre-existing YouTube link supplied by the catalogue can be used without
/// consuming Data API quota. All other catalogue links use the normal lookup.
pub(crate) fn known_video(url: Option<&str>, artist: &str, title: &str) -> Option<Video> {
    let url = reqwest::Url::parse(url?).ok()?;
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    let id = match (url.host_str()?, url.path()) {
        ("www.youtube.com" | "m.youtube.com" | "youtube.com", "/watch") => url
            .query_pairs()
            .find(|(key, _)| key == "v")?
            .1
            .into_owned(),
        ("youtu.be", path) => path.strip_prefix('/')?.to_owned(),
        _ => return None,
    };
    valid_id(&id).then(|| Video {
        id,
        title: title.to_owned(),
        channel: artist.to_owned(),
        embeddable: true,
        duration: None,
        year: None,
    })
}

pub(crate) fn search_url(artist: &str, title: &str) -> String {
    let mut url = reqwest::Url::parse("https://www.youtube.com/results").expect("static URL");
    url.query_pairs_mut().append_pair(
        "search_query",
        &format!("{artist} {} official video", core_title(title)),
    );
    url.into()
}

static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(12))
        .redirect(reqwest::redirect::Policy::none())
        .https_only(true)
        .build()
        .expect("YouTube HTTP client")
});

#[derive(Default)]
struct Cache {
    entries: HashMap<ClipQuery, (Instant, Results)>,
    credential_revision: u64,
}

static FOUND: LazyLock<Mutex<Cache>> = LazyLock::new(Default::default);
static SEARCH: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
const CACHE_SIZE: usize = 96;
const CACHE_TTL: Duration = Duration::from_secs(6 * 60 * 60);
const EMPTY_CACHE_TTL: Duration = Duration::from_secs(15 * 60);

impl Cache {
    fn prune(&mut self, now: Instant) {
        self.entries.retain(|_, (stored, value)| {
            let ttl = if value.videos.is_empty() {
                EMPTY_CACHE_TTL
            } else {
                CACHE_TTL
            };
            now.duration_since(*stored) < ttl
        });
    }

    fn insert(&mut self, query: ClipQuery, value: Results, now: Instant) {
        self.prune(now);
        if self.entries.len() >= CACHE_SIZE
            && let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, value)| value.0)
                .map(|(key, _)| key.clone())
        {
            self.entries.remove(&oldest);
        }
        self.entries.insert(query, (now, value));
    }
}

pub(crate) async fn validate_key(key: &str) -> Result<(), SearchError> {
    if !valid_key(key) {
        return Err(SearchError::Key);
    }
    // A one-unit reference call validates the key without spending search quota.
    let _: VideoResponse =
        request(key, "videos", &[("part", "status"), ("id", "kJQP7kiw5Fk")]).await?;
    Ok(())
}

pub(crate) fn valid_key(key: &str) -> bool {
    // Google Cloud API keys use the URL-safe alphabet. Do not retain whitespace.
    (20..=128).contains(&key.len())
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

pub(crate) fn clear_cache() {
    if let Ok(mut cache) = FOUND.lock() {
        cache.entries.clear();
        cache.credential_revision = cache.credential_revision.wrapping_add(1);
    }
}

/// One search and one batched metadata lookup, only after an explicit user action
/// or on the dedicated video page. Empty searches are briefly cached.
pub(crate) async fn find_clips(key: &str, input: &ClipQuery) -> Result<Results, SearchError> {
    let credential_revision = FOUND
        .lock()
        .map_err(|_| SearchError::Network)?
        .credential_revision;
    // Repeated clicks and concurrent views of the same track share a request.
    let _search = SEARCH.lock().await;
    {
        let mut cache = FOUND.lock().map_err(|_| SearchError::Network)?;
        if cache.credential_revision != credential_revision {
            return Err(SearchError::Key);
        }
        cache.prune(Instant::now());
        if let Some((_, found)) = cache.entries.get(input) {
            return Ok(found.clone());
        }
    }
    let text = format!(
        "{} {} official video",
        input.artist,
        core_title(&input.title)
    );
    let mut query = vec![
        ("part", "snippet"),
        ("type", "video"),
        ("videoCategoryId", "10"),
        ("maxResults", "12"),
        ("q", text.as_str()),
        ("fields", "items(id(videoId))"),
    ];
    let region = input.region.to_ascii_uppercase();
    if region.len() == 2 && region.bytes().all(|byte| byte.is_ascii_uppercase()) {
        query.push(("regionCode", &region));
    }
    let response: SearchResponse = request(key, "search", &query).await?;
    let ids = response
        .items
        .into_iter()
        .filter_map(|item| item.id.video_id.filter(|id| valid_id(id)))
        .collect::<Vec<_>>();
    let mut videos = HashMap::new();
    if !ids.is_empty() {
        let ids_list = ids.join(",");
        let response: VideoResponse = request(key, "videos", &[
            ("part", "snippet,contentDetails,status"),
            ("id", &ids_list),
            ("fields", "items(id,snippet(title,channelTitle,publishedAt,liveBroadcastContent),contentDetails(duration),status(embeddable,privacyStatus))"),
        ]).await?;
        videos.extend(response.items.into_iter().filter_map(|item| {
            let video = item.into_video()?;
            Some((video.id.clone(), video))
        }));
    }
    let found = rank(ids.iter().filter_map(|id| videos.remove(id)), input);
    if let Ok(mut cache) = FOUND.lock()
        && cache.credential_revision == credential_revision
    {
        cache.insert(input.clone(), found.clone(), Instant::now());
    }
    Ok(found)
}

async fn request<T: serde::de::DeserializeOwned>(
    key: &str,
    endpoint: &str,
    query: &[(&str, &str)],
) -> Result<T, SearchError> {
    get_json(
        &CLIENT,
        &format!("https://www.googleapis.com/youtube/v3/{endpoint}"),
        key,
        query,
    )
    .await
}

async fn get_json<T: serde::de::DeserializeOwned>(
    client: &reqwest::Client,
    url: &str,
    key: &str,
    query: &[(&str, &str)],
) -> Result<T, SearchError> {
    let mut credential =
        reqwest::header::HeaderValue::from_str(key).map_err(|_| SearchError::Key)?;
    credential.set_sensitive(true);
    let mut response = client
        .get(url)
        .header("X-Goog-Api-Key", credential)
        .query(query)
        .send()
        .await
        .map_err(|_| SearchError::Network)?;
    let status = response.status();
    const MAX_RESPONSE: usize = 256 * 1024;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| SearchError::Network)? {
        if bytes.len() + chunk.len() > MAX_RESPONSE {
            return Err(SearchError::Network);
        }
        bytes.extend_from_slice(&chunk);
    }
    if !status.is_success() {
        return Err(api_error(status, &bytes));
    }
    serde_json::from_slice(&bytes).map_err(|_| SearchError::Network)
}

fn api_error(status: reqwest::StatusCode, body: &[u8]) -> SearchError {
    #[derive(Deserialize)]
    struct Envelope {
        error: Body,
    }
    #[derive(Deserialize)]
    struct Body {
        #[serde(default)]
        errors: Vec<Reason>,
    }
    #[derive(Deserialize)]
    struct Reason {
        reason: String,
    }

    if status.as_u16() == 429 {
        return SearchError::Quota;
    }
    let reasons = serde_json::from_slice::<Envelope>(body)
        .map(|item| item.error.errors)
        .unwrap_or_default();
    if reasons.iter().any(|item| {
        matches!(
            item.reason.as_str(),
            "quotaExceeded" | "dailyLimitExceeded" | "rateLimitExceeded" | "userRateLimitExceeded"
        )
    }) {
        SearchError::Quota
    } else if matches!(status.as_u16(), 401 | 403)
        || reasons
            .iter()
            .any(|item| matches!(item.reason.as_str(), "keyInvalid" | "accessNotConfigured"))
    {
        SearchError::Key
    } else {
        SearchError::Network
    }
}

#[derive(Deserialize)]
struct SearchResponse {
    #[serde(default)]
    items: Vec<SearchItem>,
}
#[derive(Deserialize)]
struct SearchItem {
    id: SearchId,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SearchId {
    video_id: Option<String>,
}

#[derive(Deserialize)]
struct VideoResponse {
    #[serde(default)]
    items: Vec<VideoItem>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VideoItem {
    id: String,
    snippet: Option<Snippet>,
    content_details: Option<ContentDetails>,
    status: Option<Status>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Snippet {
    title: String,
    channel_title: String,
    published_at: Option<String>,
    live_broadcast_content: Option<String>,
}

#[derive(Deserialize)]
struct ContentDetails {
    duration: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    embeddable: bool,
    privacy_status: String,
}

impl VideoItem {
    fn into_video(self) -> Option<Video> {
        let snippet = self.snippet?;
        let status = self.status?;
        if status.privacy_status != "public"
            || snippet
                .live_broadcast_content
                .as_deref()
                .is_some_and(|kind| kind != "none")
        {
            return None;
        }
        Some(Video {
            id: self.id,
            title: snippet.title,
            channel: snippet.channel_title,
            embeddable: status.embeddable,
            duration: self
                .content_details?
                .duration
                .as_deref()
                .and_then(duration_seconds),
            year: snippet.published_at.as_deref().and_then(year),
        })
    }
}

fn duration_seconds(value: &str) -> Option<u64> {
    let time = value.strip_prefix("PT")?;
    let mut duration = 0u64;
    let mut start = 0;
    let mut previous = u64::MAX;
    for (index, ch) in time.char_indices() {
        let scale = match ch {
            'H' => 3600,
            'M' => 60,
            'S' => 1,
            '0'..='9' => continue,
            _ => return None,
        };
        if scale >= previous {
            return None;
        }
        let count = time.get(start..index)?.parse::<u64>().ok()?;
        duration = duration.checked_add(count.checked_mul(scale)?)?;
        previous = scale;
        start = index + 1;
    }
    (start != 0 && start == time.len()).then_some(duration)
}

fn year(value: &str) -> Option<u32> {
    value.get(..4)?.parse().ok()
}

fn normalize(text: &str) -> String {
    let spaced: String = text
        .chars()
        .flat_map(|ch| {
            if ch.is_alphanumeric() {
                ch.to_lowercase()
            } else {
                ' '.to_lowercase()
            }
        })
        .collect();
    spaced.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Remove release markers while retaining parentheticals that can distinguish songs.
fn core_title(title: &str) -> &str {
    let title = title
        .strip_suffix(" - Single")
        .or_else(|| title.strip_suffix(" - EP"))
        .unwrap_or(title);
    let end = title
        .char_indices()
        .find(|&(index, ch)| {
            matches!(ch, '(' | '[') && {
                let rest = title[index + 1..].to_ascii_lowercase();
                ["feat", "ft.", "with ", "remaster"]
                    .iter()
                    .any(|part| rest.starts_with(part))
            }
        })
        .map_or(title.len(), |(index, _)| index);
    title[..end].trim()
}

fn contains_words(haystack: &str, needle: &str) -> bool {
    !needle.is_empty()
        && haystack.match_indices(needle).any(|(start, _)| {
            let end = start + needle.len();
            (start == 0 || haystack.as_bytes()[start - 1] == b' ')
                && (end == haystack.len() || haystack.as_bytes()[end] == b' ')
        })
}

const NOT_A_CLIP: &[&str] = &[
    "lyric",
    "lyrics",
    "audio",
    "visualizer",
    "visualiser",
    "live",
    "cover",
    "reaction",
    "karaoke",
    "instrumental",
    "slowed",
    "sped up",
    "reverb",
    "nightcore",
    "8d",
    "remix",
    "teaser",
    "trailer",
    "behind the scenes",
    "making of",
    "текст",
    "караоке",
    "кавер",
    "shorts",
    "fan made",
    "unofficial",
    "fan video",
    "compilation",
    "loop",
    "daycore",
];
const CLIP: &[&str] = &[
    "official video",
    "official music video",
    "official mv",
    "music video",
    "official clip",
    "официальный клип",
    "клип",
    "mv",
];

const KNOWN_LABELS: &[&str] = &[
    "universal music",
    "sony music",
    "warner records",
    "warner music",
    "atlantic records",
    "interscope records",
    "republic records",
    "columbia records",
    "capitol records",
    "black star",
    "gazgolder",
];

fn score(video: &Video, input: &ClipQuery) -> Option<i32> {
    let wanted = normalize(core_title(&input.title));
    let name = normalize(&video.title);
    let channel = normalize(&video.channel);
    let own = normalize(&input.title);
    if !contains_words(&name, &wanted)
        || channel.ends_with(" topic")
        || NOT_A_CLIP
            .iter()
            .any(|mark| contains_words(&name, mark) && !contains_words(&own, mark))
    {
        return None;
    }
    let artist = normalize(&input.artist);
    let mut artists: Vec<_> = input
        .artist
        .split([',', '&'])
        .map(normalize)
        .filter(|part| !part.is_empty())
        .collect();
    artists.push(artist);
    let squeezed = channel.replace(' ', "");
    let artist_channel = artists
        .iter()
        .filter(|artist| !artist.is_empty())
        .any(|artist| {
            let artist = artist.replace(' ', "");
            squeezed == artist
                || squeezed.strip_suffix("official") == Some(&artist)
                || squeezed.strip_prefix("official") == Some(&artist)
        });
    let vevo = squeezed.strip_suffix("vevo").is_some_and(|channel| {
        artists
            .iter()
            .any(|artist| !artist.is_empty() && channel == artist.replace(' ', ""))
    });
    let artist_in_title = artists.iter().any(|artist| contains_words(&name, artist));
    let official = CLIP.iter().any(|mark| contains_words(&name, mark));
    let label = KNOWN_LABELS.contains(&channel.as_str());
    if !artist_channel && !vevo && !(artist_in_title && official) {
        return None;
    }

    let mut score = 4;
    if artist_channel {
        score += 12;
    }
    if vevo {
        score += 10;
    }
    if label {
        score += 5;
    }
    if official {
        score += 5;
    }
    if artist_in_title {
        score += 3;
    }
    if video.embeddable {
        score += 1;
    }
    if contains_words(&name, &normalize(&input.album)) && normalize(&input.album) != wanted {
        score += 1;
    }
    if let (Some(release), Some(upload)) = (year(&input.year), video.year) {
        if upload.abs_diff(release) <= 2 {
            score += 1;
        }
    }
    if let Some(seconds) = video.duration {
        let track = input.duration_ms / 1000;
        // API "short" includes all clips under four minutes. Very short
        // candidates are incompatible with full-length album tracks.
        if (seconds < 45 && track == 0) || (track >= 85 && seconds < track / 2) {
            return None;
        }
        if track > 0 {
            let difference = seconds.abs_diff(track);
            if difference <= 15 {
                score += 3;
            }
            if difference > 90 && difference > track / 2 {
                score -= 4;
            }
        }
    }
    Some(score)
}

fn rank(videos: impl IntoIterator<Item = Video>, query: &ClipQuery) -> Results {
    let mut ranked = videos
        .into_iter()
        .filter_map(|video| score(&video, query).map(|score| (score, video)))
        .collect::<Vec<_>>();
    ranked.sort_by(|first, second| second.0.cmp(&first.0));
    let recommended = ranked.first().is_some_and(|(score, _)| {
        *score >= 18
            && ranked
                .get(1)
                .is_none_or(|(runner_up, _)| score - runner_up >= 2)
    });
    Results {
        recommended,
        videos: ranked.into_iter().take(6).map(|(_, video)| video).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn video(title: &str, channel: &str) -> Video {
        Video {
            id: "GX8Hg6kWQYI".into(),
            title: title.into(),
            channel: channel.into(),
            embeddable: true,
            duration: None,
            year: None,
        }
    }

    fn query(artist: &str, title: &str) -> ClipQuery {
        ClipQuery {
            id: "1".into(),
            artist: artist.into(),
            title: title.into(),
            duration_ms: 0,
            album: String::new(),
            region: String::new(),
            year: String::new(),
        }
    }

    #[test]
    fn validates_ids() {
        assert!(valid_id("GX8Hg6kWQYI"));
        assert!(valid_id("a-b_c123456"));
        assert!(!valid_id("short"));
        assert!(!valid_id("GX8Hg6kWQY\""));
    }

    #[test]
    fn strips_release_markers_and_keeps_real_titles() {
        assert_eq!(core_title("Loverboy - Single"), "Loverboy");
        assert_eq!(core_title("Despacito (feat. Daddy Yankee)"), "Despacito");
        assert_eq!(core_title("Moonlight [Remastered]"), "Moonlight");
        assert_eq!(core_title("Song (Part 2)"), "Song (Part 2)");
    }

    #[test]
    fn prefers_artist_upload_and_rejects_non_clips() {
        let found = rank(
            [
                video("XXXTENTACION - Moonlight (Lyrics)", "7clouds"),
                video("Moonlight", "XXXTENTACION - Topic"),
                video(
                    "XXXTENTACION - MOONLIGHT (OFFICIAL MUSIC VIDEO)",
                    "XXXTENTACION",
                ),
                video("Moonlight - XXXTENTACION (slowed + reverb)", "fan"),
                video("XXXTENTACION - Moonlights (Official Video)", "XXXTENTACION"),
                video(
                    "XXXTENTACION - Moonlight (Official Live Video)",
                    "XXXTENTACION",
                ),
            ],
            &query("XXXTENTACION", "Moonlight"),
        );
        assert!(found.recommended);
        assert_eq!(found.videos.len(), 1);
        assert_eq!(found.videos[0].channel, "XXXTENTACION");
    }

    #[test]
    fn accepts_artist_vevo_and_offers_uncertain_results() {
        let input = query(
            "Luis Fonsi & Daddy Yankee",
            "Despacito (feat. Daddy Yankee)",
        );
        let vevo = video("Luis Fonsi - Despacito ft. Daddy Yankee", "LuisFonsiVEVO");
        assert!(rank([vevo], &input).recommended);
        let fan = video("Luis Fonsi - Despacito (Official Music Video)", "Someone");
        let found = rank([fan], &input);
        assert!(!found.recommended);
        assert_eq!(found.videos.len(), 1);
        assert!(score(&video("Despacito cover", "someone"), &input).is_none());
    }

    #[test]
    fn keeps_title_markers_and_excludes_short_excerpt() {
        let mut live = video("Song (Live) - Official Video", "Artist");
        let mut input = query("Artist", "Song (Live)");
        assert!(score(&live, &input).is_some());
        input.duration_ms = 212_000;
        live.duration = Some(30);
        assert!(score(&live, &input).is_none());
    }

    #[test]
    fn keeps_search_order_for_ties_without_recommending_one() {
        let a = video("Artist - Song (Official Video)", "Artist");
        let mut b = a.clone();
        b.id = "kJQP7kiw5Fk".into();
        let found = rank([a.clone(), b.clone()], &query("Artist", "Song"));
        assert_eq!(found.videos, [a, b]);
        assert!(!found.recommended);
    }

    #[test]
    fn maps_api_errors() {
        use reqwest::StatusCode;
        assert_eq!(
            api_error(
                StatusCode::FORBIDDEN,
                br#"{"error":{"errors":[{"reason":"quotaExceeded"}]}}"#
            ),
            SearchError::Quota
        );
        assert_eq!(
            api_error(
                StatusCode::BAD_REQUEST,
                br#"{"error":{"errors":[{"reason":"keyInvalid"}]}}"#
            ),
            SearchError::Key
        );
        assert_eq!(
            api_error(StatusCode::BAD_GATEWAY, b"<html>"),
            SearchError::Network
        );
        assert_eq!(
            api_error(StatusCode::TOO_MANY_REQUESTS, b""),
            SearchError::Quota
        );
    }

    #[test]
    fn parses_youtube_duration() {
        assert_eq!(duration_seconds("PT1H2M3S"), Some(3723));
        assert_eq!(duration_seconds("PT0S"), Some(0));
        assert_eq!(duration_seconds("PT2M15"), None);
        assert_eq!(duration_seconds("PT3M2H"), None);
    }

    #[test]
    fn evicts_stale_and_excess_metadata() {
        let now = Instant::now();
        let mut cache = Cache::default();
        let stale = query("Artist", "Stale");
        cache.insert(stale.clone(), Results::default(), now - EMPTY_CACHE_TTL);
        for index in 0..=CACHE_SIZE {
            cache.insert(query("Artist", &index.to_string()), Results::default(), now);
        }
        assert!(!cache.entries.contains_key(&stale));
        assert_eq!(cache.entries.len(), CACHE_SIZE);
    }

    #[test]
    fn builds_search_url() {
        assert_eq!(
            search_url("Dora", "Loverboy - Single"),
            "https://www.youtube.com/results?search_query=Dora+Loverboy+official+video"
        );
    }

    #[test]
    fn only_known_youtube_watch_links_are_accepted() {
        assert!(
            known_video(
                Some("https://www.youtube.com/watch?v=GX8Hg6kWQYI"),
                "artist",
                "song"
            )
            .is_some()
        );
        assert!(
            known_video(
                Some("https://youtu.be/GX8Hg6kWQYI?si=test"),
                "artist",
                "song"
            )
            .is_some()
        );
        assert!(
            known_video(
                Some("https://www.youtube.com.example/watch?v=GX8Hg6kWQYI"),
                "artist",
                "song"
            )
            .is_none()
        );
        assert!(
            known_video(
                Some("https://music.apple.com/video?v=GX8Hg6kWQYI"),
                "artist",
                "song"
            )
            .is_none()
        );
    }

    #[tokio::test]
    async fn carries_credentials_in_a_header_and_handles_http_errors() {
        use tokio::{
            io::{AsyncReadExt, AsyncWriteExt},
            net::TcpListener,
        };

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                assert!(socket.read_buf(&mut request).await.unwrap() > 0);
            }
            let request = String::from_utf8_lossy(&request).to_ascii_lowercase();
            assert!(request.starts_with("get /search?part=snippet http/1.1\r\n"));
            assert!(request.contains("\r\nx-goog-api-key: mock-key\r\n"));
            let body = r#"{"error":{"errors":[{"reason":"quotaExceeded"}]}}"#;
            let response = format!(
                "HTTP/1.1 403 Forbidden\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(response.as_bytes()).await.unwrap();
        });
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(2))
            .build()
            .unwrap();
        let result = get_json::<SearchResponse>(
            &client,
            &format!("http://{address}/search"),
            "mock-key",
            &[("part", "snippet")],
        )
        .await;
        assert!(matches!(result, Err(SearchError::Quota)));
        server.await.unwrap();
    }
}
