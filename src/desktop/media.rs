use super::controls::Glyph;
use crate::catalog;
#[cfg(feature = "dioxus-ui")]
use crate::{art, motion};
#[cfg(feature = "dioxus-ui")]
use dioxus::desktop::{
    Config,
    wry::http::{Request, Response, header},
};
use dioxus::prelude::*;
#[cfg(feature = "dioxus-ui")]
use std::{borrow::Cow, collections::VecDeque, sync::Arc};
#[cfg(feature = "dioxus-ui")]
use tokio::sync::{Mutex, Semaphore};

#[cfg(feature = "dioxus-ui")]
type VideoCache = Arc<Mutex<VecDeque<(String, Arc<Vec<u8>>)>>>;
#[cfg(feature = "dioxus-ui")]
type Body = Cow<'static, [u8]>;

#[cfg(feature = "dioxus-ui")]
pub(super) fn configure(config: Config) -> Config {
    let client = catalog::http_client().ok();
    let videos = VideoCache::default();
    let artwork_slots = Arc::new(Semaphore::new(6));
    config.with_asynchronous_custom_protocol("juniper-media", move |_, request, responder| {
        let client = client.clone();
        let videos = videos.clone();
        let artwork_slots = artwork_slots.clone();
        tokio::spawn(async move {
            let response = match client {
                Some(client) => respond(request, &client, &videos, &artwork_slots).await,
                None => None,
            };
            responder.respond(response.unwrap_or_else(|| {
                Response::builder()
                    .status(404)
                    .body(Cow::Borrowed(&[][..]))
                    .unwrap()
            }));
        });
    })
}

#[cfg(feature = "dioxus-ui")]
async fn respond(
    request: Request<Vec<u8>>,
    client: &reqwest::Client,
    videos: &VideoCache,
    artwork_slots: &Semaphore,
) -> Option<Response<Body>> {
    if request.method() != "GET" {
        return None;
    }
    let query = reqwest::Url::parse(&format!(
        "https://localhost/?{}",
        request.uri().query().unwrap_or_default()
    ))
    .ok()?;
    let mut params = query.query_pairs();
    match request.uri().path() {
        "/font" => Response::builder()
            .header(header::CONTENT_TYPE, "font/ttf")
            .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
            .header(header::CACHE_CONTROL, "public, max-age=86400")
            .body(Cow::Borrowed(
                include_bytes!("../../assets/Inter.ttf").as_slice(),
            ))
            .ok(),
        "/preview" => {
            let (_, name) = params.find(|(key, _)| key == "name")?;
            Response::builder()
                .header(header::CONTENT_TYPE, "image/png")
                .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                .header(header::CACHE_CONTROL, "public, max-age=86400")
                .body(Cow::Borrowed(super::marketplace::preview(&name)?))
                .ok()
        }
        "/art" => {
            let (_, raw) = params.find(|(key, _)| key == "url")?;
            let pixels = query
                .query_pairs()
                .find(|(key, _)| key == "size")?
                .1
                .parse()
                .ok()?;
            if !ART_SIZES.contains(&pixels) {
                return None;
            }
            let _slot = artwork_slots.acquire().await.ok()?;
            let bytes = art::browser_bytes(
                client,
                &art::Key {
                    template: raw.into_owned(),
                    pixels,
                    blur: false,
                },
            )
            .await?;
            let mime = image::guess_format(&bytes).ok()?.to_mime_type();
            Response::builder()
                .header(header::CONTENT_TYPE, mime)
                .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                .header(header::CACHE_CONTROL, "private, max-age=86400")
                .body(Cow::Owned(bytes))
                .ok()
        }
        "/video" => {
            let (_, raw) = params.find(|(key, _)| key == "url")?;
            motion::manifest_url(&raw)?;
            let mut cache = videos.lock().await;
            let bytes = if let Some((_, bytes)) = cache.iter().find(|(key, _)| key == &raw) {
                bytes.clone()
            } else {
                let bytes = Arc::new(motion::download(client, &raw).await?);
                if cache.len() >= 3 {
                    cache.pop_front();
                }
                cache.push_back((raw.into_owned(), bytes.clone()));
                bytes
            };
            drop(cache);
            let response = Response::builder()
                .header(header::CONTENT_TYPE, "video/mp4")
                .header(header::CACHE_CONTROL, "private, max-age=86400")
                .header(header::ACCEPT_RANGES, "bytes");
            if let Some(range) = request.headers().get(header::RANGE) {
                let len = bytes.len();
                let range = range.to_str().ok().and_then(|range| byte_range(range, len));
                if let Some((start, end)) = range {
                    return response
                        .status(206)
                        .header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{len}"))
                        .header(header::CONTENT_LENGTH, end + 1 - start)
                        .body(Cow::Owned(bytes[start..=end].to_vec()))
                        .ok();
                }
                return response
                    .status(416)
                    .header(header::CONTENT_RANGE, format!("bytes */{len}"))
                    .body(Cow::Borrowed(&[][..]))
                    .ok();
            }
            response
                .header(header::CONTENT_LENGTH, bytes.len())
                .body(Cow::Owned(bytes.to_vec()))
                .ok()
        }
        _ => None,
    }
}

#[cfg(feature = "dioxus-ui")]
fn byte_range(value: &str, len: usize) -> Option<(usize, usize)> {
    let (start, end) = value.strip_prefix("bytes=")?.split_once('-')?;
    let last = len.checked_sub(1)?;
    if start.is_empty() {
        let suffix: usize = end.parse().ok()?;
        return (suffix > 0).then(|| (len.saturating_sub(suffix), last));
    }
    let start: usize = start.parse().ok()?;
    let end = if end.is_empty() {
        last
    } else {
        end.parse::<usize>().ok()?.min(last)
    };
    (start <= end).then_some((start, end))
}

#[cfg(all(test, feature = "dioxus-ui"))]
mod tests {
    use super::byte_range;

    #[test]
    fn serves_only_valid_video_byte_ranges() {
        assert_eq!(byte_range("bytes=0-", 100), Some((0, 99)));
        assert_eq!(byte_range("bytes=80-120", 100), Some((80, 99)));
        assert_eq!(byte_range("bytes=-10", 100), Some((90, 99)));
        assert_eq!(byte_range("bytes=100-", 100), None);
        assert_eq!(byte_range("bytes=0-0,4-8", 100), None);
        assert_eq!(byte_range("bytes=0-", 0), None);
    }
}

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
    #[cfg(all(feature = "blitz-ui", windows))]
    return rsx! { super::artwork::MotionArtwork { url } };
    #[cfg(all(feature = "dioxus-ui", not(feature = "blitz-ui")))]
    return rsx! {
        video { "data-motion-src": source("video", &url, 0), muted: true, autoplay: true, r#loop: true, playsinline: true, preload: "none" }
    };
    #[cfg(not(any(
        all(feature = "blitz-ui", windows),
        all(feature = "dioxus-ui", not(feature = "blitz-ui"))
    )))]
    {
        let _ = url;
        rsx! {}
    }
}
