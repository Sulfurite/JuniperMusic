use crate::{catalog::{http_client, limited_body}, lyrics::latin_key};
use serde::Deserialize;
use std::collections::HashSet;

const HOST: &str = "https://api.music.yandex.net";

pub struct Lookup {
    pub name: String,
    pub songs: Vec<String>,
}

pub struct ArtistInfo {
    pub monthly_listeners: Option<u64>,
    pub upcoming: Option<Upcoming>,
}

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

async fn get<T: serde::de::DeserializeOwned>(request: reqwest::RequestBuilder) -> Option<T> {
    let response = request.send().await.ok()?.error_for_status().ok()?;
    let bytes = limited_body(response, 2 * 1024 * 1024).await.ok()?;
    serde_json::from_slice(&bytes).ok()
}

pub async fn artist(lookup: Lookup) -> Option<ArtistInfo> {
    let client = http_client().ok()?;
    let expected = latin_key(&lookup.name);
    let known_tracks: HashSet<_> = lookup.songs.iter().map(|name| latin_key(name)).collect();
    if expected.is_empty() || known_tracks.is_empty() { return None; }
    let Response { result } = get::<Response<Search>>(client.get(format!("{HOST}/search"))
        .query(&[("text", lookup.name.as_str()), ("type", "artist"), ("page", "0")])).await?;
    let mut ids = HashSet::new();
    let mut jobs = tokio::task::JoinSet::new();
    for candidate in result.artists?.results.into_iter()
        .filter(|artist| latin_key(&artist.name) == expected && ids.insert(artist.id)).take(5) {
        let client = client.clone();
        jobs.spawn(async move {
            let response = get::<Response<Profile>>(client.get(format!("{HOST}/artists/{}/brief-info", candidate.id))).await?;
            Some((candidate.id, response.result))
        });
    }
    let mut matches = Vec::new();
    while let Some(Ok(profile)) = jobs.join_next().await {
        let Some((id, profile)) = profile else { continue; };
        let count = profile.popular_tracks.iter().map(|song| latin_key(&song.title))
            .filter(|title| known_tracks.contains(title)).collect::<HashSet<_>>().len();
        if count > 0 { matches.push((count, id, profile)); }
    }
    matches.sort_by_key(|(count, _, _)| std::cmp::Reverse(*count));
    if matches.len() > 1 && matches[0].0 == matches[1].0 { return None; }
    let (_, id, profile) = matches.into_iter().next()?;
    let upcoming = if let Some(album) = profile.upcoming_album.filter(|album| !album.title.trim().is_empty()) {
        let block = get::<UpcomingBlock>(client.get(format!("{HOST}/artists/{id}/blocks/artist-upcoming-release"))).await;
        block.and_then(|block| block.release).filter(|release| release.album.title == album.title).and_then(|release| {
            let date = time::OffsetDateTime::parse(&release.release_date, &time::format_description::well_known::Rfc3339).ok()?;
            (date > time::OffsetDateTime::now_utc()).then(|| Upcoming {
                title: release.album.title,
                date: date.date().to_string(),
                cover: release.album.cover.and_then(|art| cover_url(&art.uri)),
            })
        })
    } else { None };
    Some(ArtistInfo { monthly_listeners: profile.stats.and_then(|stats| stats.last_month_listeners), upcoming })
}

fn cover_url(raw: &str) -> Option<String> {
    let url = reqwest::Url::parse(&format!("https://{}", raw.replace("%%", "400x400"))).ok()?;
    (url.host_str() == Some("avatars.yandex.net") && url.username().is_empty()
        && url.password().is_none() && url.port().is_none() && url.query().is_none()
        && url.fragment().is_none() && url.path().starts_with("/get-music-content/")).then(|| url.into())
}
