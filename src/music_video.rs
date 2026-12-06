//! Apple Music music videos: matching a song to its clip and choosing how to show it.
//!
//! Native Core plays audio only, so full clips stay in Apple Music. The catalogue
//! gives every music video an unencrypted preview, which Juniper plays in the app.

use crate::catalog::Collection;

/// Whether this build plays catalogue previews inside the app: Media Foundation on
/// the Windows Blitz renderer, or an HTML `video` element in the WebView fallback.
pub(crate) const IN_APP_PREVIEW: bool = cfg!(any(
    all(feature = "blitz-ui", windows),
    all(feature = "dioxus-ui", not(feature = "blitz-ui"))
));

/// How a music video opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ClipPath {
    /// The catalogue preview, played in the app.
    Preview(String),
    /// The music.apple.com page of the full video.
    AppleMusic(String),
    Unavailable,
}

pub(crate) fn clip_path(video: &Collection, in_app: bool) -> ClipPath {
    match (&video.preview_url, &video.url) {
        (Some(preview), _) if in_app => ClipPath::Preview(preview.clone()),
        (_, Some(page)) => ClipPath::AppleMusic(page.clone()),
        _ => ClipPath::Unavailable,
    }
}

/// Picks the clip of a song. Videos linked to the song by Apple only need a matching
/// title (or to be the only link); search results need the artist as well.
pub(crate) fn pick<'a>(
    artist: &str,
    title: &str,
    candidates: &'a [Collection],
    linked: bool,
) -> Option<&'a Collection> {
    let wanted = core_title(title);
    let full = words(title);
    if wanted.is_empty() {
        return None;
    }
    let artists = credited_artists(artist);
    let best = candidates
        .iter()
        .filter(|video| video.kind == "music-videos")
        .filter_map(|video| {
            if core_title(&video.name) != wanted {
                return None;
            }
            let credited = words(&video.artist);
            let artist_matches = artists
                .iter()
                .any(|name| contains_words(&credited, name) || contains_words(name, &credited));
            if !linked && !artist_matches {
                return None;
            }
            // A plain title beats "(Live)" or "(Lyric Video)" variants of the same song.
            let name = words(&video.name);
            let plain = name == full || name == wanted;
            Some((u8::from(plain) + u8::from(artist_matches), video))
        })
        .fold(None::<(u8, &Collection)>, |best, (score, video)| match best {
            Some((top, _)) if top >= score => best,
            _ => Some((score, video)),
        })
        .map(|(_, video)| video);
    best.or_else(|| {
        let mut videos = candidates.iter().filter(|video| video.kind == "music-videos");
        let only = videos.next()?;
        (linked && videos.next().is_none()).then_some(only)
    })
}

fn words(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars().flat_map(char::to_lowercase) {
        let ch = match ch {
            'ё' => 'е',
            '&' => ' ',
            _ => ch,
        };
        if ch.is_alphanumeric() {
            out.push(ch);
        } else if !out.is_empty() && !out.ends_with(' ') {
            out.push(' ');
        }
    }
    out.trim_end().to_owned()
}

/// The title without bracketed notes and featured artists.
fn core_title(title: &str) -> String {
    let mut plain = String::new();
    let mut depth = 0_u32;
    for ch in title.chars() {
        match ch {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            _ if depth == 0 => plain.push(ch),
            _ => {}
        }
    }
    let plain = words(&plain);
    let cut = [" feat ", " ft ", " featuring "]
        .iter()
        .filter_map(|marker| format!("{plain} ").find(marker))
        .min()
        .unwrap_or(plain.len());
    plain[..cut.min(plain.len())].trim().to_owned()
}

fn credited_artists(artist: &str) -> Vec<String> {
    let mut names = vec![words(artist)];
    let separated = artist
        .replace(" & ", ",")
        .replace(" x ", ",")
        .replace(" feat. ", ",")
        .replace(" ft. ", ",");
    names.extend(separated.split(',').map(words));
    names.retain(|name| !name.is_empty());
    names.dedup();
    names
}

fn contains_words(haystack: &str, needle: &str) -> bool {
    !needle.is_empty() && format!(" {haystack} ").contains(&format!(" {needle} "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::music_videos_in;

    const SONG_WITH_VIDEO: &[u8] = include_bytes!("music_video/fixtures/song-with-video.json");
    const SONG_WITHOUT_VIDEO: &[u8] =
        include_bytes!("music_video/fixtures/song-without-video.json");
    const SEARCH: &[u8] = include_bytes!("music_video/fixtures/search-music-videos.json");

    #[test]
    fn song_relationship_gives_apples_own_clip() {
        let videos = music_videos_in(SONG_WITH_VIDEO, "us");
        assert_eq!(videos.len(), 1);
        let video = pick("The Weeknd", "Blinding Lights", &videos, true).unwrap();
        assert_eq!(video.id, "1499429262");
        assert_eq!(video.kind, "music-videos");
        assert_eq!(
            video.url.as_deref(),
            Some("https://music.apple.com/us/music-video/blinding-lights/1499429262")
        );
        assert!(video.preview_url.as_deref().is_some_and(|url| url.ends_with(".m4v")));
    }

    #[test]
    fn search_requires_title_and_artist_and_prefers_the_plain_clip() {
        assert!(music_videos_in(SONG_WITHOUT_VIDEO, "us").is_empty());
        let videos = music_videos_in(SEARCH, "us");
        assert_eq!(videos.len(), 4);
        let video = pick("The Weeknd", "Blinding Lights", &videos, false).unwrap();
        assert_eq!(video.id, "1499429262");
        // A cover by another artist never matches a search.
        assert!(pick("Someone Else", "Blinding Lights", &videos, false).is_none());
        assert!(pick("The Weeknd", "Save Your Tears", &videos, false).is_none());
        // Featured credits and bracketed notes do not hide the clip.
        let featured = pick("The Weeknd feat. Rosalía", "Blinding Lights (feat. Rosalía)", &videos, false);
        assert_eq!(featured.map(|video| video.id.as_str()), Some("1499429262"));
    }

    #[test]
    fn a_single_linked_clip_is_trusted_even_with_a_different_title() {
        let videos = music_videos_in(SONG_WITH_VIDEO, "us");
        let video = pick("The Weeknd", "Blinding Lights - Single Edit", &videos, true);
        assert_eq!(video.map(|video| video.id.as_str()), Some("1499429262"));
        assert!(pick("The Weeknd", "Blinding Lights - Single Edit", &videos, false).is_none());
    }

    #[test]
    fn previews_play_in_the_app_and_full_clips_open_in_apple_music() {
        let video = music_videos_in(SONG_WITH_VIDEO, "us").remove(0);
        let preview = video.preview_url.clone().unwrap();
        let page = video.url.clone().unwrap();
        assert_eq!(clip_path(&video, true), ClipPath::Preview(preview));
        assert_eq!(clip_path(&video, false), ClipPath::AppleMusic(page.clone()));
        let without_preview = Collection { preview_url: None, ..video.clone() };
        assert_eq!(clip_path(&without_preview, true), ClipPath::AppleMusic(page));
        let neither = Collection { preview_url: None, url: None, ..video };
        assert_eq!(clip_path(&neither, true), ClipPath::Unavailable);
    }

    #[test]
    fn normalizes_titles() {
        assert_eq!(core_title("Blinding Lights (Official Video)"), "blinding lights");
        assert_eq!(core_title("Ёлка feat. Кто-то"), "елка");
        assert_eq!(core_title("Rock & Roll [Remastered]"), "rock roll");
        assert_eq!(credited_artists("A & B"), vec!["a b", "a", "b"]);
    }
}
