//! Artwork addresses: templates, sizes and the hosts they may point at.

use super::*;

pub(super) fn artwork_template(raw: &str) -> Option<String> {
    artwork_url(raw, 128).map(|_| raw.to_owned())
}

pub fn artwork_url(raw: &str, size: u32) -> Option<Url> {
    let size = size.clamp(32, 1536).to_string();
    let url = Url::parse(
        &raw.replace("{w}", &size)
            .replace("{h}", &size)
            .replace("{f}", "jpg")
            .replace("{c}", "bb"),
    )
    .ok()?;
    let language = url.query().is_none_or(|_| {
        let mut pairs = url.query_pairs();
        pairs.next().is_some_and(|(key, value)| {
            key == "l"
                && (2..=16).contains(&value.len())
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        }) && pairs.next().is_none()
    });
    let host = url.host_str()?;
    if url.scheme() == "https"
        && (host.ends_with(".mzstatic.com") && language || private_host(host))
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
    {
        Some(url)
    } else {
        None
    }
}

/// The covers of uploaded songs are the subscriber's own files: a signed, short-lived address
/// of one fixed size, rather than a template on the public artwork host.
fn private_host(host: &str) -> bool {
    host.ends_with(".blobstore.apple.com")
}

/// Whether this is such a cover. Its address must not leave this computer.
pub fn private_artwork(url: &Url) -> bool {
    url.host_str().is_some_and(private_host)
}

/// What names the picture behind an address: a signature changes, the file it signs does not.
pub fn artwork_identity(url: &Url) -> String {
    let mut url = url.clone();
    if private_artwork(&url) {
        url.set_query(None);
    }
    url.into()
}
