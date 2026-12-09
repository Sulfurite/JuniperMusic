use super::controls::Glyph;
use crate::catalog;
use dioxus::prelude::*;

/// The artwork sizes the media scheme serves; `Cover` asks for no other (`pixels`), or the
/// picture stays empty. The artist portrait asks for 1600 (Apple's largest, 1536, is sent).
pub(super) const ART_SIZES: [u32; 6] = [96, 128, 400, 720, 1200, 1600];

pub(super) fn source(path: &str, raw: &str, size: u32) -> String {
    let base = if cfg!(windows) {
        "http://juniper-media.localhost"
    } else {
        "juniper-media://localhost"
    };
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
    #[props(default)] mosaic: Vec<String>,
    #[props(default = "")] class: &'static str,
    #[props(default)] motion: Option<String>,
    #[props(default)] eager: bool,
) -> Element {
    let art = art.filter(|url| catalog::artwork_url(url, pixels).is_some());
    let images = mosaic
        .iter()
        .filter(|url| catalog::artwork_url(url, pixels).is_some())
        .take(4)
        .collect::<Vec<_>>();
    let motion = motion.filter(|url| crate::motion::manifest_url(url).is_some());
    rsx! {
        span { class: "cover {class}", "aria-hidden": "true",
            Glyph { name: "note" }
            if let Some(art) = art {
                img { key: "{art}-{pixels}", src: source("art", &art, pixels), alt: "", loading: if eager { "eager" } else { "lazy" },
                    crossorigin: "anonymous", decoding: "async", draggable: "false",
                }
            } else if images.len() == 4 {
                span { class: "cover-mosaic",
                    for url in images {
                        img { key: "{url}", src: source("art", url, 400), alt: "", loading: "lazy", decoding: "async", draggable: "false" }
                    }
                }
            } else if let Some(url) = images.first() {
                img { src: source("art", url, pixels), alt: "", loading: "lazy", decoding: "async", draggable: "false" }
            }
            if let Some(motion) = motion {
                MotionCover { key: "{motion}", url: motion }
            }
        }
    }
}

#[component]
fn MotionCover(url: String) -> Element {
    #[cfg(windows)]
    return rsx! { super::artwork::MotionArtwork { url } };
    #[cfg(not(windows))]
    {
        let _ = url;
        rsx! {}
    }
}
