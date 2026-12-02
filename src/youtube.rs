//! Music videos from YouTube.
//!
//! With a YouTube Data API key the official clip of a track is found by search
//! and played in a separate player process (`player`, feature `youtube-video`),
//! the only place the application runs web JavaScript. Without a key, or
//! without the player, the clip opens in the browser.

#[cfg(feature = "youtube-video")]
pub(crate) mod player;

use serde::Deserialize;
use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
    time::Duration,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Video {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) channel: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SearchError {
    /// The key is malformed, revoked, or the YouTube Data API is not enabled for it.
    Key,
    /// The key's daily quota is used up.
    Quota,
    Network,
}

impl SearchError {
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::Key => "YouTube не принял ключ API. Проверьте его в Настройках → Подключения.",
            Self::Quota => "Дневная квота YouTube Data API исчерпана.",
            Self::Network => "Не удалось связаться с YouTube.",
        }
    }
}

/// YouTube video ids are 11 characters of the URL-safe base64 alphabet.
pub(crate) fn valid_id(id: &str) -> bool {
    id.len() == 11 && id.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

pub(crate) fn watch_url(id: &str) -> String {
    format!("https://www.youtube.com/watch?v={id}")
}

/// A YouTube search for the clip, for the browser.
pub(crate) fn search_url(artist: &str, title: &str) -> String {
    let mut url = reqwest::Url::parse("https://www.youtube.com/results").expect("static url");
    url.query_pairs_mut().append_pair("search_query", &format!("{artist} {} official video", core_title(title)));
    url.into()
}

static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder().timeout(Duration::from_secs(12)).build().unwrap_or_default()
});

/// Search results by (artist, title), so revisiting a clip costs no quota.
static FOUND: LazyLock<Mutex<HashMap<(String, String), Option<Video>>>> = LazyLock::new(Default::default);

/// Finds the official clip of `title` by `artist`. A search costs 100 of the
/// key's 10 000 daily quota units, so results are kept for the session.
pub(crate) async fn find_official(key: &str, artist: &str, title: &str) -> Result<Option<Video>, SearchError> {
    let cache_key = (artist.to_owned(), title.to_owned());
    if let Some(found) = FOUND.lock().ok().and_then(|found| found.get(&cache_key).cloned()) {
        return Ok(found);
    }
    let query = format!("{artist} {} official video", core_title(title));
    // The key travels only in this request; errors are mapped without their URL.
    let response = CLIENT
        .get("https://www.googleapis.com/youtube/v3/search")
        .query(&[
            ("part", "snippet"),
            ("type", "video"),
            ("videoEmbeddable", "true"),
            ("videoSyndicated", "true"),
            ("maxResults", "10"),
            ("q", query.as_str()),
            ("key", key),
        ])
        .send()
        .await
        .map_err(|_| SearchError::Network)?;
    let status = response.status();
    let body = response.bytes().await.map_err(|_| SearchError::Network)?;
    if !status.is_success() {
        return Err(api_error(&body));
    }
    let results: SearchResponse = serde_json::from_slice(&body).map_err(|_| SearchError::Network)?;
    let videos = results.items.into_iter().filter_map(|item| {
        let id = item.id.video_id.filter(|id| valid_id(id))?;
        Some(Video { id, title: unescape(&item.snippet.title), channel: unescape(&item.snippet.channel_title) })
    });
    let found = best_match(videos, artist, title);
    if let Ok(mut cache) = FOUND.lock() {
        cache.insert(cache_key, found.clone());
    }
    Ok(found)
}

fn api_error(body: &[u8]) -> SearchError {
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
        #[serde(default)]
        reason: String,
    }
    let reasons = serde_json::from_slice::<Envelope>(body).map(|envelope| envelope.error.errors).unwrap_or_default();
    if reasons.iter().any(|item| matches!(item.reason.as_str(), "quotaExceeded" | "dailyLimitExceeded" | "rateLimitExceeded")) {
        SearchError::Quota
    } else if reasons.is_empty() {
        SearchError::Network
    } else {
        SearchError::Key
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
    snippet: Snippet,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SearchId {
    video_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Snippet {
    title: String,
    channel_title: String,
}

/// The API returns titles HTML-escaped.
fn unescape(text: &str) -> String {
    text.replace("&quot;", "\"").replace("&#39;", "'").replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
}

/// Lowercase words without punctuation, joined by single spaces.
fn normalize(text: &str) -> String {
    let spaced: String = text.chars().map(|c| if c.is_alphanumeric() { c.to_lowercase().next().unwrap_or(c) } else { ' ' }).collect();
    spaced.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The title without "(feat. …)", "[Remastered]" or " - Single" decorations.
fn core_title(title: &str) -> &str {
    let end = [" (", " ["].iter().filter_map(|mark| title.find(mark)).min().unwrap_or(title.len());
    let title = &title[..end];
    title.strip_suffix(" - Single").or_else(|| title.strip_suffix(" - EP")).unwrap_or(title).trim()
}

fn contains_words(haystack: &str, needle: &str) -> bool {
    !needle.is_empty() && format!(" {haystack} ").contains(&format!(" {needle} "))
}

/// Words that mark an upload as something other than the clip, unless the
/// track's own title has them.
const NOT_A_CLIP: &[&str] = &[
    "lyric", "lyrics", "audio", "visualizer", "visualiser", "live", "cover", "reaction", "karaoke",
    "instrumental", "slowed", "sped up", "reverb", "nightcore", "8d", "remix", "teaser", "trailer",
    "behind the scenes", "making of", "текст", "караоке", "кавер", "live performance", "shorts",
];
const CLIP: &[&str] = &["official video", "official music video", "official mv", "music video", "official clip", "официальный клип", "клип", "mv"];

/// Scores a search result as the official clip; `None` when it is not one.
fn score(video: &Video, artist: &str, title: &str) -> Option<i32> {
    let wanted = normalize(core_title(title));
    let name = normalize(&video.title);
    let channel = normalize(&video.channel);
    if !name.contains(&wanted) {
        return None;
    }
    let artists: Vec<String> = artist
        .split([',', '&'])
        .flat_map(|part| part.split(" feat. "))
        .map(normalize)
        .filter(|part| !part.is_empty())
        .collect();
    let lead = artists.first()?;
    let squeezed_channel = channel.replace(' ', "");
    let channel_is_artist = artists.iter().any(|artist| squeezed_channel.contains(&artist.replace(' ', "")));
    if channel.ends_with(" topic") {
        // Auto-generated "Artist - Topic" channels carry the audio, not the clip.
        return None;
    }
    let mut score = 0;
    if channel_is_artist {
        score += 3;
    }
    if contains_words(&name, lead) {
        score += 1;
    }
    if !channel_is_artist && !artists.iter().any(|artist| contains_words(&name, artist)) {
        return None;
    }
    if channel.ends_with("vevo") {
        score += 3;
    }
    if CLIP.iter().any(|mark| contains_words(&name, mark)) {
        score += 3;
    }
    let own = normalize(title);
    score -= 4 * NOT_A_CLIP.iter().filter(|mark| contains_words(&name, mark) && !contains_words(&own, mark)).count() as i32;
    (score >= 3).then_some(score)
}

/// The highest-scoring official clip; ties keep the API's relevance order.
fn best_match(videos: impl IntoIterator<Item = Video>, artist: &str, title: &str) -> Option<Video> {
    let mut best: Option<(i32, Video)> = None;
    for video in videos {
        if let Some(score) = score(&video, artist, title)
            && best.as_ref().is_none_or(|(top, _)| score > *top)
        {
            best = Some((score, video));
        }
    }
    best.map(|(_, video)| video)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn video(title: &str, channel: &str) -> Video {
        Video { id: "GX8Hg6kWQYI".into(), title: title.into(), channel: channel.into() }
    }

    #[test]
    fn validates_ids() {
        assert!(valid_id("GX8Hg6kWQYI"));
        assert!(valid_id("a-b_c123456"));
        assert!(!valid_id("short"));
        assert!(!valid_id("GX8Hg6kWQY\""));
    }

    #[test]
    fn strips_title_decorations() {
        assert_eq!(core_title("Loverboy - Single"), "Loverboy");
        assert_eq!(core_title("Despacito (feat. Daddy Yankee)"), "Despacito");
        assert_eq!(core_title("Moonlight [Remastered]"), "Moonlight");
    }

    #[test]
    fn prefers_the_official_clip() {
        let found = best_match(
            [
                video("XXXTENTACION - Moonlight (Lyrics)", "7clouds"),
                video("Moonlight", "XXXTENTACION - Topic"),
                video("XXXTENTACION - MOONLIGHT (OFFICIAL MUSIC VIDEO)", "XXXTENTACION"),
                video("Moonlight - XXXTENTACION (slowed + reverb)", "fan"),
            ],
            "XXXTENTACION",
            "Moonlight",
        );
        assert_eq!(found.unwrap().channel, "XXXTENTACION");
    }

    #[test]
    fn accepts_vevo_and_rejects_unrelated() {
        let vevo = video("Luis Fonsi - Despacito ft. Daddy Yankee", "LuisFonsiVEVO");
        assert!(score(&vevo, "Luis Fonsi & Daddy Yankee", "Despacito (feat. Daddy Yankee)").is_some());
        assert!(score(&video("Despacito cover", "someone"), "Luis Fonsi", "Despacito").is_none());
        assert!(score(&video("Other song (Official Video)", "Luis Fonsi"), "Luis Fonsi", "Despacito").is_none());
    }

    #[test]
    fn keeps_marks_that_belong_to_the_track() {
        let live = video("Song (Live) - Official Video", "Artist");
        assert!(score(&live, "Artist", "Song (Live)").is_some());
    }

    #[test]
    fn maps_api_errors() {
        assert_eq!(api_error(br#"{"error":{"errors":[{"reason":"quotaExceeded"}]}}"#), SearchError::Quota);
        assert_eq!(api_error(br#"{"error":{"errors":[{"reason":"keyInvalid"}]}}"#), SearchError::Key);
        assert_eq!(api_error(b"<html>"), SearchError::Network);
    }

    #[test]
    fn builds_search_url() {
        assert_eq!(search_url("Dora", "Loverboy - Single"), "https://www.youtube.com/results?search_query=Dora+Loverboy+official+video");
    }
}
