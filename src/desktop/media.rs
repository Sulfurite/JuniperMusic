use super::controls::Glyph;
use crate::catalog;
use dioxus::prelude::*;

/// The artwork sizes the media scheme serves; `Cover` asks for no other (`pixels`), or the
/// picture stays empty. The artist portrait asks for 1600 (Apple's largest, 1536, is sent).
pub(super) const ART_SIZES: [u32; 6] = [96, 128, 400, 720, 1200, 1600];

#[derive(Clone, PartialEq)]
pub(super) enum PlaylistArt {
    Title(String),
    Empty,
    Favorites,
}

pub(super) fn playlist_art(item: &catalog::Collection) -> Option<PlaylistArt> {
    if item.kind != "library-playlists" || item.art.is_some() {
        return None;
    }
    Some(if item.is_favorite_songs() {
        PlaylistArt::Favorites
    } else if item.track_count.is_some_and(|count| count > 0) {
        PlaylistArt::Title(item.name.trim().to_owned())
    } else {
        PlaylistArt::Empty
    })
}

fn cover_palette(title: &str) -> &'static str {
    // Keep colours consistent across the library, detail page and picker.
    let hash = title.chars().fold(0u32, |value, ch| {
        value.wrapping_mul(31).wrapping_add(ch as u32)
    });
    ["ocean", "dawn", "silver", "lime", "mint", "coral"][(hash % 6) as usize]
}

pub(super) fn source(path: &str, raw: &str, size: u32) -> String {
    let base = if cfg!(windows) {
        "http://juniper-media.localhost"
    } else {
        "juniper-media://localhost"
    };
    if let Some(id) = catalog::custom_art_id(raw) {
        let mut url = reqwest::Url::parse(&format!("{base}/custom-art")).unwrap();
        url.query_pairs_mut().append_pair("id", id);
        if let Some(version) = raw.split("?v=").nth(1) {
            url.query_pairs_mut().append_pair("v", version);
        }
        return url.into();
    }
    let mut url = reqwest::Url::parse(&format!("{base}/{path}")).unwrap();
    url.query_pairs_mut()
        .append_pair("url", raw)
        .append_pair("size", &size.to_string());
    url.into()
}

#[component]
pub(super) fn Cover(
    art: Option<String>,
    pixels: u32,
    #[props(default)] playlist: Option<PlaylistArt>,
    #[props(default = "")] class: &'static str,
    #[props(default)] motion: Option<String>,
    #[props(default)] eager: bool,
    #[props(default)] large_motion: bool,
) -> Element {
    let art = art.filter(|url| {
        catalog::custom_art_id(url).is_some() || catalog::artwork_url(url, pixels).is_some()
    });
    let motion = motion.filter(|url| crate::motion::manifest_url(url).is_some());
    if let Some(fallback) = playlist.filter(|_| art.is_none() && motion.is_none()) {
        return match fallback {
            PlaylistArt::Title(title) => rsx! {
                span { class: "cover playlist-art {class}", "aria-hidden": "true", "data-palette-art": cover_palette(&title),
                    span { "{title}" }
                }
            },
            PlaylistArt::Empty => rsx! {
                span { class: "cover playlist-empty {class}", "aria-hidden": "true", Glyph { name: "playlist" } }
            },
            PlaylistArt::Favorites => rsx! {
                span { class: "cover playlist-favorites {class}", "aria-hidden": "true", Glyph { name: "favorite-cover" } }
            },
        };
    }
    rsx! {
        span { class: "cover {class}", "aria-hidden": "true",
            Glyph { name: "note" }
            if let Some(art) = art {
                img { key: "{art}-{pixels}", src: source("art", &art, pixels), alt: "", loading: if eager { "eager" } else { "lazy" },
                    crossorigin: "anonymous", decoding: "async", draggable: "false",
                }
            }
            if let Some(motion) = motion {
                MotionCover { key: "{motion}-{large_motion}", url: motion, large: large_motion }
            }
        }
    }
}

#[component]
fn MotionCover(url: String, large: bool) -> Element {
    #[cfg(windows)]
    return rsx! { super::artwork::MotionArtwork { url, large } };
    #[cfg(not(windows))]
    {
        let _ = (url, large);
        rsx! {}
    }
}
