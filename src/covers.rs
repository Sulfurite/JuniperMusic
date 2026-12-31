//! Public album artwork. A separate HTTPS client has no account credentials,
//! redirects are checked one hop at a time, and only the validated image URL
//! is eligible for Discord. Render the sanitized local JPEG even when offline.
use crate::{
    catalog,
    model::{Settings, Track},
};
use reqwest::{Client, Url, header};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{net::IpAddr, time::Duration};

const HTML_LIMIT: usize = 2 << 20;
const IMAGE_LIMIT: usize = 24 << 20;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlbumCover {
    pub image: String,
    pub local: String,
}

pub fn key(artist: &str, album: &str) -> String {
    format!(
        "{}\0{}",
        artist.trim().to_lowercase(),
        album.trim().to_lowercase()
    )
}

pub fn manual<'a>(settings: &'a Settings, track: &Track) -> Option<&'a AlbumCover> {
    if !track.uploaded() || settings.album_covers.is_empty() || track.album.trim().is_empty() {
        return None;
    }
    settings.album_covers.get(&key(&track.artist, &track.album))
}

pub fn artwork(settings: &Settings, track: &Track) -> Option<String> {
    manual(settings, track)
        .map(|a| a.local.clone())
        .or_else(|| track.art.clone())
}

pub fn public_link(raw: &str) -> Option<Url> {
    let url = Url::parse(raw.trim()).ok()?;
    let domain = url.domain()?.trim_end_matches('.');
    (url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
        && domain.contains('.')
        && !domain.ends_with(".localhost")
        && !domain.ends_with(".local")
        && !catalog::private_artwork(&url)
        && !domain.ends_with(".blobstore.apple.com")
        && !raw.chars().any(char::is_control)
        && url.as_str().len() <= 2048)
        .then_some(url)
}

pub fn discord_url(raw: &str) -> Option<String> {
    public_link(raw)
        .filter(|url| url.as_str().len() <= 256)
        .map(String::from)
}

fn public_ip(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v) => {
            let [a, b, c, _] = v.octets();
            !(v.is_private()
                || v.is_loopback()
                || v.is_link_local()
                || v.is_documentation()
                || a == 0
                || a >= 224
                || (a == 100 && (64..128).contains(&b))
                || (a == 198 && (b == 18 || b == 19))
                || (a == 192 && b == 0 && c == 0))
        }
        IpAddr::V6(v) => {
            let parts = v.segments();
            (parts[0] & 0xe000) == 0x2000
                && parts[0] != 0x2002
                && !(parts[0] == 0x2001 && (parts[1] == 0xdb8 || parts[1] < 0x200))
        }
    }
}

async fn get(mut url: Url) -> Option<reqwest::Response> {
    for _ in 0..=5 {
        let domain = url.domain()?;
        let addrs: Vec<_> = tokio::net::lookup_host((domain, 443)).await.ok()?.collect();
        if addrs.is_empty() || !addrs.iter().all(|a| public_ip(a.ip())) {
            return None;
        }
        // Pin precisely the addresses checked above, including on redirects.
        let client = Client::builder()
            .https_only(true)
            .no_proxy()
            .resolve_to_addrs(domain, &addrs)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(8))
            .build()
            .ok()?;
        let reply = client.get(url.clone()).send().await.ok()?;
        if reply.status().is_success() {
            return Some(reply);
        }
        if !reply.status().is_redirection() {
            return None;
        }
        let next = url
            .join(reply.headers().get(header::LOCATION)?.to_str().ok()?)
            .ok()?;
        url = public_link(next.as_str())?;
    }
    None
}

fn og_image(body: &[u8], base: &Url) -> Option<Url> {
    if body.len() > HTML_LIMIT {
        return None;
    }
    let mut reader = quick_xml::Reader::from_reader(body);
    reader.config_mut().check_end_names = false;
    reader.config_mut().allow_unmatched_ends = true;
    loop {
        use quick_xml::events::Event;
        match reader.read_event().ok()? {
            Event::Eof => return None,
            Event::Start(node) | Event::Empty(node)
                if node.name().as_ref().eq_ignore_ascii_case(b"meta") =>
            {
                let mut og = false;
                let mut content = None;
                for attr in node.html_attributes().flatten() {
                    let k = attr.key.as_ref();
                    let v = std::str::from_utf8(&attr.value).ok()?;
                    if k.eq_ignore_ascii_case(b"property") || k.eq_ignore_ascii_case(b"name") {
                        og = v.eq_ignore_ascii_case("og:image")
                            || v.eq_ignore_ascii_case("og:image:secure_url");
                    } else if k.eq_ignore_ascii_case(b"content") {
                        content = Some(quick_xml::escape::unescape(v).ok()?.into_owned());
                    }
                }
                if og
                    && let Some(src) = content
                    && let Ok(url) = base.join(&src)
                    && let Some(link) = public_link(url.as_str())
                {
                    return Some(link);
                }
            }
            Event::End(node) if node.name().as_ref().eq_ignore_ascii_case(b"head") => return None,
            _ => {}
        }
    }
}

fn prepare(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.len() > IMAGE_LIMIT {
        return None;
    }
    let format = image::guess_format(bytes).ok()?;
    let (width, height) = image::ImageReader::with_format(std::io::Cursor::new(bytes), format)
        .into_dimensions()
        .ok()?;
    if u64::from(width) * u64::from(height) > 36_000_000 {
        return None;
    }
    catalog::prepare_custom_artwork(bytes).ok()
}

pub async fn import(raw: &str) -> Option<AlbumCover> {
    tokio::time::timeout(Duration::from_secs(18), async {
        let mut reply = get(public_link(raw)?).await?;
        let html = reply
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.starts_with("text/html") || v.starts_with("application/xhtml"));
        if html {
            let page = reply.url().clone();
            let body = catalog::limited_body(reply, HTML_LIMIT).await.ok()?;
            reply = get(og_image(&body, &page)?).await?;
        }
        let image = reply.url().to_string();
        let data = catalog::limited_body(reply, IMAGE_LIMIT).await.ok()?;
        tokio::task::spawn_blocking(move || {
            let jpeg = prepare(&data)?;
            let id = format!("album-{:x}", Sha256::digest(&jpeg));
            let path = catalog::custom_art_file(&id)?;
            std::fs::create_dir_all(path.parent()?).ok()?;
            let mut tmp = tempfile::NamedTempFile::new_in(path.parent()?).ok()?;
            std::io::Write::write_all(&mut tmp, &jpeg).ok()?;
            tmp.persist(&path).ok()?;
            Some(AlbumCover {
                image,
                local: catalog::custom_art_url(&id, 1),
            })
        })
        .await
        .ok()?
    })
    .await
    .ok()?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn album_page_uses_only_public_images_and_respects_limits() {
        let base = public_link("https://band.bandcamp.com/album/example").unwrap();
        let page=br#"<html><head><meta content="https://f4.bcbits.com/img/a.jpg" property='og:image'></head></html>"#;
        assert_eq!(
            og_image(page, &base).unwrap().as_str(),
            "https://f4.bcbits.com/img/a.jpg"
        );
        assert!(
            og_image(
                br#"<meta property="og:image" content="http://localhost/private">"#,
                &base
            )
            .is_none()
        );
        assert!(og_image(&vec![0; HTML_LIMIT + 1], &base).is_none());
        assert!(prepare(b"not an image").is_none());
        for raw in [
            "https://user:pass@art.com/x",
            "http://a.com/x",
            "https://127.0.0.1/x",
            "https://a.com/cover?sig=private",
            "https://user.blobstore.apple.com/private",
        ] {
            assert!(public_link(raw).is_none());
        }
        for ip in [
            "127.0.0.1",
            "169.254.169.254",
            "10.0.0.3",
            "::1",
            "::ffff:192.168.0.1",
            "fc00::1",
        ] {
            assert!(!public_ip(ip.parse().unwrap()));
        }
        assert!(discord_url(&format!("https://example.com/{}", "x".repeat(240))).is_none());
    }
    #[test]
    fn manual_art_is_scoped_to_the_uploaded_album() {
        let mut settings = Settings::default();
        settings.album_covers.insert(
            key("Artist", "Record"),
            AlbumCover {
                image: "https://cdn.example.com/a.jpg".into(),
                local: "juniper-custom-art://x?v=1".into(),
            },
        );
        let saved = serde_json::to_vec(&settings).unwrap();
        let settings: Settings = serde_json::from_slice(&saved).unwrap();
        let mut t = Track {
            id: "i.upload".into(),
            artist: "ARTIST".into(),
            album: "record".into(),
            ..Default::default()
        };
        assert!(
            artwork(&settings, &t)
                .unwrap()
                .starts_with("juniper-custom-art://")
        );
        t.id = "123".into();
        assert!(artwork(&settings, &t).is_none());
    }
}
