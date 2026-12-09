use blitz_dom::{BaseDocument, net::Resource};
use blitz_shell::BlitzShellEvent;
use blitz_traits::net::{BoxedHandler, Bytes, Method, NetProvider, Request, Url};
use std::{
    collections::HashMap,
    io::Cursor,
    sync::{Arc, Mutex, Weak},
};
use tokio::sync::{OnceCell, Semaphore};
use winit::event_loop::EventLoopProxy;

use crate::{art, catalog};

struct Fetches {
    pending: Mutex<HashMap<art::Key, Weak<OnceCell<Option<Bytes>>>>>,
    slots: Semaphore,
    client: Option<reqwest::Client>,
}

pub(super) struct Assets {
    fetches: Arc<Fetches>,
    proxy: EventLoopProxy<BlitzShellEvent>,
}

pub(super) struct Load {
    pub doc_id: usize,
    pub data: Resource,
    url: Url,
}

impl Load {
    pub fn is_current(&self, doc: &BaseDocument) -> bool {
        match &self.data {
            Resource::Image(id, ..) | Resource::Svg(id, ..) => doc
                .get_node(*id)
                .and_then(|node| node.attr(blitz_dom::local_name!("src")))
                .is_some_and(|src| src == self.url.as_str()),
            _ => true,
        }
    }
}

impl Assets {
    pub fn new(proxy: EventLoopProxy<BlitzShellEvent>) -> Self {
        Self {
            proxy,
            fetches: Arc::new(Fetches {
                pending: Mutex::new(HashMap::new()),
                slots: Semaphore::new(6),
                client: catalog::http_client().ok(),
            }),
        }
    }
}

enum Route {
    Font,
    Art(art::Key),
    /// A picture bundled with the app, such as an extension preview.
    Embedded(&'static [u8]),
}

/// The bundled picture a `/preview?name=` address names; other addresses are not bundled.
#[cfg(test)]
pub(super) fn embedded(url: &Url) -> Option<Bytes> {
    match route(url)? {
        Route::Embedded(bytes) => Some(Bytes::from_static(bytes)),
        _ => None,
    }
}

/// The size an artwork address asks for, when the app would fetch it; headless windows serve
/// a generated photo there, so a size or template the app refuses stays empty in tests too.
#[cfg(test)]
pub(super) fn artwork_pixels(url: &Url) -> Option<u32> {
    match route(url)? {
        Route::Art(key) => Some(key.pixels),
        _ => None,
    }
}

fn route(url: &Url) -> Option<Route> {
    if !matches!(
        (url.scheme(), url.host_str()),
        ("http", Some("juniper-media.localhost")) | ("juniper-media", Some("localhost"))
    ) || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.fragment().is_some()
    {
        return None;
    }

    match url.path() {
        "/font" if url.query().is_none() => Some(Route::Font),
        "/preview" => {
            let mut pairs = url.query_pairs();
            let (name, value) = pairs.next()?;
            if name != "name" || pairs.next().is_some() {
                return None;
            }
            super::super::marketplace::preview(&value).map(Route::Embedded)
        }
        "/art" => {
            let mut template = None;
            let mut pixels = None;
            for (name, value) in url.query_pairs() {
                match name.as_ref() {
                    "url" if template.is_none() => template = Some(value.into_owned()),
                    "size" if pixels.is_none() => pixels = Some(value.parse::<u32>().ok()?),
                    _ => return None,
                }
            }
            let (template, pixels) = (template?, pixels?);
            if template.len() > 2_048 || !super::super::media::ART_SIZES.contains(&pixels) {
                return None;
            }
            catalog::artwork_url(&template, pixels)?;
            Some(Route::Art(art::Key {
                template,
                pixels,
                blur: false,
            }))
        }
        _ => None,
    }
}

impl Fetches {
    async fn artwork(&self, key: art::Key) -> Option<Bytes> {
        let client = self.client.as_ref()?;
        let pending = {
            let mut pending = self.pending.lock().unwrap();
            if let Some(fetch) = pending.get(&key).and_then(Weak::upgrade) {
                fetch
            } else {
                pending.retain(|_, entry| entry.strong_count() > 0);
                let fetch = Arc::new(OnceCell::new());
                pending.insert(key.clone(), Arc::downgrade(&fetch));
                fetch
            }
        };
        pending
            .get_or_init(|| async {
                let _slot = self.slots.acquire().await.ok()?;
                let bytes = art::browser_bytes(client, &key).await?;
                tokio::task::spawn_blocking(move || {
                    let (width, height) = image::ImageReader::new(Cursor::new(&bytes))
                        .with_guessed_format()
                        .ok()?
                        .into_dimensions()
                        .ok()?;
                    (width <= key.pixels && height <= key.pixels).then(|| Bytes::from(bytes))
                })
                .await
                .ok()?
            })
            .await
            .clone()
    }
}

/// Decoded pictures by address, while some element holds them.
static DECODED: std::sync::LazyLock<Mutex<HashMap<String, Weak<Vec<u8>>>>> =
    std::sync::LazyLock::new(Default::default);

/// The picture an element of the same address already holds, in place of a second decoded
/// copy: a cover shown in several places (a shelf, the queue, an album's rows) took its full
/// size in memory for every one of them.
pub(super) fn shared(url: &str, data: Resource) -> Resource {
    let Resource::Image(node, kind, width, height, pixels) = data else {
        return data;
    };
    let Ok(mut decoded) = DECODED.lock() else {
        return Resource::Image(node, kind, width, height, pixels);
    };
    if let Some(kept) = decoded.get(url).and_then(Weak::upgrade)
        && kept.len() == pixels.len()
    {
        return Resource::Image(node, kind, width, height, kept);
    }
    if decoded.len() >= 256 {
        decoded.retain(|_, picture| picture.strong_count() > 0);
    }
    decoded.insert(url.to_owned(), Arc::downgrade(&pixels));
    Resource::Image(node, kind, width, height, pixels)
}

impl NetProvider<Resource> for Assets {
    fn fetch(&self, doc_id: usize, request: Request, handler: BoxedHandler<Resource>) {
        if request.method != Method::GET {
            return;
        }
        let Some(route) = route(&request.url) else {
            return;
        };
        let proxy = self.proxy.clone();
        let url = request.url;
        let fetches = self.fetches.clone();
        tokio::spawn(async move {
            let bytes = match route {
                Route::Font => Some(Bytes::from_static(include_bytes!(
                    "../../../assets/Inter.ttf"
                ))),
                Route::Art(key) => fetches.artwork(key).await,
                Route::Embedded(bytes) => Some(Bytes::from_static(bytes)),
            };
            if let Some(bytes) = bytes {
                let Ok(_slot) = fetches.slots.acquire().await else {
                    return;
                };
                let _ = tokio::task::spawn_blocking(move || {
                    handler.bytes(
                        doc_id,
                        bytes,
                        Arc::new(move |doc_id, result| {
                            if let Ok(data) = result {
                                let _ = proxy.send_event(BlitzShellEvent::embedder_event(Load {
                                    doc_id,
                                    data: shared(url.as_str(), data),
                                    url: url.clone(),
                                }));
                            }
                        }),
                    );
                })
                .await;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_address_is_decoded_into_memory_once() {
        let picture = |byte| Resource::Image(1, blitz_dom::util::ImageType::Image, 2, 1, Arc::new(vec![byte; 8]));
        let pixels = |resource: &Resource| match resource {
            Resource::Image(.., data) => data.clone(),
            _ => unreachable!(),
        };
        let url = "http://juniper-media.localhost/art?url=shared-test&size=96";
        let first = shared(url, picture(1));
        let second = shared(url, picture(2));
        assert!(Arc::ptr_eq(&pixels(&first), &pixels(&second)), "the second element shares the first picture");
        drop((first, second));
        // Once no element holds it, the next one decodes it anew.
        let third = shared(url, picture(3));
        assert_eq!(pixels(&third)[0], 3);
    }

    #[test]
    fn only_known_embedded_and_artwork_resources_are_allowed() {
        let parse = |value| Url::parse(value).unwrap();
        assert!(matches!(
            route(&parse("http://juniper-media.localhost/font")),
            Some(Route::Font)
        ));
        assert!(route(&parse("file:///C:/Windows/win.ini")).is_none());
        assert!(route(&parse("http://juniper-media.localhost/%2f..%2fAppData")).is_none());
        assert!(route(&parse("http://juniper-media.localhost:123/font")).is_none());
        assert!(route(&parse("http://juniper-media.localhost.evil/font")).is_none());
        let mut art = parse("http://juniper-media.localhost/art");
        art.query_pairs_mut()
            .append_pair(
                "url",
                "https://is1-ssl.mzstatic.com/image/thumb/Music/v4/a/b/c/{w}x{h}bb.jpg",
            )
            .append_pair("size", "128");
        assert!(matches!(route(&art), Some(Route::Art(key)) if key.pixels == 128));
        // Every size `Cover` asks for is served: the artist portrait's 1600 was refused once.
        for size in crate::desktop::media::ART_SIZES {
            let mut sized = parse("http://juniper-media.localhost/art");
            sized.query_pairs_mut()
                .append_pair("url", "https://is1-ssl.mzstatic.com/image/thumb/Music/v4/a/b/c/{w}x{h}bb.jpg")
                .append_pair("size", &size.to_string());
            assert!(matches!(route(&sized), Some(Route::Art(key)) if key.pixels == size), "{size}");
        }
        let mut odd = parse("http://juniper-media.localhost/art");
        odd.query_pairs_mut()
            .append_pair("url", "https://is1-ssl.mzstatic.com/image/thumb/Music/v4/a/b/c/{w}x{h}bb.jpg")
            .append_pair("size", "4000");
        assert!(route(&odd).is_none());
        art.query_pairs_mut().append_pair("size", "400");
        assert!(route(&art).is_none());
        assert!(matches!(
            route(&parse("http://juniper-media.localhost/preview?name=theme-default")),
            Some(Route::Embedded(_))
        ));
        assert!(route(&parse("http://juniper-media.localhost/preview?name=..%2Fsecret")).is_none());
        assert!(route(&parse("http://juniper-media.localhost/preview?name=theme-default&name=x")).is_none());
    }
}
