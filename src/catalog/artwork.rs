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
    if url.scheme() == "https"
        && url.host_str()?.ends_with(".mzstatic.com")
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && language
        && url.fragment().is_none()
    {
        Some(url)
    } else {
        None
    }
}
