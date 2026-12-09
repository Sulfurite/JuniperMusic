use crate::{
    artist_data::{ArtistDataProvider, ArtistInfo, CACHE_LIFETIME, FetchError, Lookup},
    catalog::{http_client, limited_body},
    lyrics::latin_key,
};
use serde::Deserialize;
use std::collections::HashSet;

const HOST: &str = "https://api.music.yandex.net";

pub struct Upcoming {
    pub title: String,
    pub date: String,
    pub cover: Option<String>,
}

#[derive(Deserialize)]
struct Response<T> { result: T }

#[derive(Deserialize)]
struct Search { artists: Option<Artists> }

#[derive(Deserialize)]
struct Artists { results: Vec<Artist> }

#[derive(Deserialize)]
struct Artist { id: u64, name: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Profile {
    stats: Option<Stats>,
    upcoming_album: Option<UpcomingAlbum>,
    #[serde(default)]
    popular_tracks: Vec<Song>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stats { last_month_listeners: Option<u64> }

#[derive(Deserialize)]
struct Song { title: String }

#[derive(Deserialize)]
struct UpcomingAlbum { title: String }

#[derive(Deserialize)]
struct UpcomingBlock { release: Option<PublicRelease> }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PublicRelease { release_date: String, album: ReleaseAlbum }

#[derive(Deserialize)]
struct ReleaseAlbum { title: String, cover: Option<Artwork> }

#[derive(Deserialize)]
struct Artwork { uri: String }

async fn get<T: serde::de::DeserializeOwned>(request: reqwest::RequestBuilder) -> Result<T, FetchError> {
    let response = request.send().await.and_then(|response| response.error_for_status()).map_err(|_| FetchError::Unavailable)?;
    let bytes = limited_body(response, 2 * 1024 * 1024).await.map_err(|_| FetchError::Unavailable)?;
    parse(&bytes)
}

/// An answer that arrived but does not read as this module expects: the format changed.
fn parse<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T, FetchError> {
    serde_json::from_slice(bytes).map_err(|_| FetchError::Format)
}

/// Yandex Music's app API: monthly listeners and the next release.
pub struct YandexMusic;

impl ArtistDataProvider for YandexMusic {
    async fn fetch(&self, lookup: Lookup) -> Result<Option<ArtistInfo>, FetchError> {
        artist(lookup).await
    }
}

/// Up to five search results with the artist's name, the best first.
fn candidates(search: Search, name: &str) -> Vec<u64> {
    let expected = latin_key(name);
    let mut ids = HashSet::new();
    search.artists.map_or_else(Vec::new, |artists| {
        artists.results.into_iter()
            .filter(|artist| latin_key(&artist.name) == expected && ids.insert(artist.id))
            .map(|artist| artist.id).take(5).collect()
    })
}

/// The profile whose popular songs overlap the Apple Music top songs most; none on a tie.
fn best_match(profiles: Vec<(u64, Profile)>, songs: &[String]) -> Option<(u64, Profile)> {
    let known_tracks: HashSet<_> = songs.iter().map(|name| latin_key(name)).collect();
    let mut matches = profiles.into_iter().filter_map(|(id, profile)| {
        let count = profile.popular_tracks.iter().map(|song| latin_key(&song.title))
            .filter(|title| known_tracks.contains(title)).collect::<HashSet<_>>().len();
        (count > 0).then_some((count, id, profile))
    }).collect::<Vec<_>>();
    matches.sort_by_key(|(count, _, _)| std::cmp::Reverse(*count));
    if matches.len() > 1 && matches[0].0 == matches[1].0 { return None; }
    matches.into_iter().next().map(|(_, id, profile)| (id, profile))
}

/// The announced release, if it is the profile's upcoming album and still ahead of `now`.
fn upcoming_release(block: UpcomingBlock, album: &str, now: time::OffsetDateTime) -> Option<Upcoming> {
    block.release.filter(|release| release.album.title == album).and_then(|release| {
        let date = time::OffsetDateTime::parse(&release.release_date, &time::format_description::well_known::Rfc3339).ok()?;
        (date > now).then(|| Upcoming {
            title: release.album.title,
            date: date.date().to_string(),
            cover: release.album.cover.and_then(|art| cover_url(&art.uri)),
        })
    })
}

pub async fn artist(lookup: Lookup) -> Result<Option<ArtistInfo>, FetchError> {
    let client = http_client().map_err(|_| FetchError::Unavailable)?;
    if latin_key(&lookup.name).is_empty() || lookup.songs.iter().all(|name| latin_key(name).is_empty()) { return Ok(None); }
    let Response { result } = get::<Response<Search>>(client.get(format!("{HOST}/search"))
        .query(&[("text", lookup.name.as_str()), ("type", "artist"), ("page", "0")])).await?;
    let mut jobs = tokio::task::JoinSet::new();
    for id in candidates(result, &lookup.name) {
        let client = client.clone();
        jobs.spawn(async move {
            let response = get::<Response<Profile>>(client.get(format!("{HOST}/artists/{id}/brief-info"))).await?;
            Ok::<_, FetchError>((id, response.result))
        });
    }
    let mut profiles = Vec::new();
    let mut failure = None;
    while let Some(Ok(profile)) = jobs.join_next().await {
        match profile {
            Ok(profile) => profiles.push(profile),
            // A profile that no longer reads says more than one that did not arrive.
            Err(error) => failure = failure.max(Some(error)),
        }
    }
    if profiles.is_empty() && let Some(error) = failure { return Err(error); }
    let Some((id, profile)) = best_match(profiles, &lookup.songs) else { return Ok(None); };
    let upcoming = if let Some(album) = profile.upcoming_album.filter(|album| !album.title.trim().is_empty()) {
        let block = get::<UpcomingBlock>(client.get(format!("{HOST}/artists/{id}/blocks/artist-upcoming-release"))).await;
        block.ok().and_then(|block| upcoming_release(block, &album.title, time::OffsetDateTime::now_utc()))
    } else { None };
    Ok(Some(ArtistInfo {
        monthly_listeners: profile.stats.and_then(|stats| stats.last_month_listeners),
        upcoming,
        cache_lifetime: CACHE_LIFETIME,
    }))
}

fn cover_url(raw: &str) -> Option<String> {
    let url = reqwest::Url::parse(&format!("https://{}", raw.replace("%%", "400x400"))).ok()?;
    (url.host_str() == Some("avatars.yandex.net") && url.username().is_empty()
        && url.password().is_none() && url.port().is_none() && url.query().is_none()
        && url.fragment().is_none() && url.path().starts_with("/get-music-content/")).then(|| url.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture<T: serde::de::DeserializeOwned>(name: &str) -> Result<T, FetchError> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/yandex").join(name);
        parse(&std::fs::read(path).unwrap())
    }

    fn songs() -> Vec<String> {
        ["First Light", "Second Wind (Live)", "Elsewhere"].map(String::from).to_vec()
    }

    #[test]
    fn reads_listeners_and_the_upcoming_release_from_the_fixtures() {
        let Response { result } = fixture::<Response<Search>>("search.json").unwrap();
        assert_eq!(candidates(result, "Juniper Fixture"), [101, 202]);
        let Response { result: ours } = fixture::<Response<Profile>>("brief-info.json").unwrap();
        let Response { result: other } = fixture::<Response<Profile>>("brief-info-other.json").unwrap();
        let (id, profile) = best_match(vec![(202, other), (101, ours)], &songs()).unwrap();
        assert_eq!(id, 101);
        assert_eq!(profile.stats.and_then(|stats| stats.last_month_listeners), Some(1_234_567));
        let album = profile.upcoming_album.unwrap().title;

        let now = time::OffsetDateTime::parse("2026-12-10T00:00:00Z", &time::format_description::well_known::Rfc3339).unwrap();
        let upcoming = upcoming_release(fixture("upcoming.json").unwrap(), &album, now).unwrap();
        assert_eq!((upcoming.title.as_str(), upcoming.date.as_str()), ("Evergreen", "2999-03-01"));
        assert_eq!(upcoming.cover.as_deref(), Some("https://avatars.yandex.net/get-music-content/0000/upcoming/400x400"));
        assert!(upcoming_release(fixture("upcoming.json").unwrap(), "Another Album", now).is_none());
    }

    #[test]
    fn a_tie_between_two_profiles_names_no_one() {
        let Response { result: a } = fixture::<Response<Profile>>("brief-info.json").unwrap();
        let Response { result: b } = fixture::<Response<Profile>>("brief-info.json").unwrap();
        assert!(best_match(vec![(1, a), (2, b)], &songs()).is_none());
    }

    #[test]
    fn a_changed_answer_is_a_format_error() {
        let changed = br#"{"result": {"artists": {"items": []}}}"#;
        assert!(matches!(parse::<Response<Search>>(changed), Err(FetchError::Format)));
        let changed = br#"{"result": {"stats": {"lastMonthListeners": "many"}}}"#;
        assert!(matches!(parse::<Response<Profile>>(changed), Err(FetchError::Format)));
        assert!(matches!(parse::<Response<Search>>(b"<html>maintenance</html>"), Err(FetchError::Format)));
        // A search without artists is an answer, not a change.
        let Response { result } = parse::<Response<Search>>(br#"{"result": {}}"#).unwrap();
        assert!(candidates(result, "Juniper Fixture").is_empty());
    }
}
