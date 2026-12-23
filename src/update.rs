//! Read the latest published release. Download and install only on the user's request.

use crate::{
    catalog::{http_client, limited_body},
    i18n::t,
};
use reqwest::{Url, header};
use serde::Deserialize;
use std::time::Duration;

#[cfg(any(windows, test))]
mod package;
#[cfg(windows)]
mod windows;

#[cfg(windows)]
pub use windows::{handle_startup, rolled_back};

#[cfg(not(windows))]
pub fn rolled_back() -> bool {
    false
}

const LATEST: &str = "https://api.github.com/repos/Sulfurite/JuniperMusic/releases/latest";
/// Release pages the notice may link to.
const RELEASES: &str = "https://github.com/Sulfurite/JuniperMusic/releases/";
const USER_AGENT: &str = concat!("JuniperMusic/", env!("CARGO_PKG_VERSION"));
const MAX_ZIP: usize = 160 * 1024 * 1024;
const FULL: &str = "JuniperMusic-windows-x64.zip";
/// Seconds between checks.
pub const INTERVAL: i64 = 24 * 60 * 60;

/// A release newer than this build.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    /// `1.2.3`, without the tag's `v`.
    pub version: String,
    /// The release's page on GitHub.
    pub url: String,
    package: Option<Package>,
}

impl Release {
    pub fn installable(&self) -> bool {
        cfg!(all(windows, target_arch = "x86_64")) && self.package.is_some()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Package {
    name: String,
    url: String,
    size: usize,
    /// A missing digest requires a checksum asset in this exact same release.
    digest: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateError {
    Check,
    Download,
    Integrity,
    Setup,
}

impl UpdateError {
    pub fn message(self) -> &'static str {
        match self {
            Self::Check => t("Не удалось проверить обновления на GitHub."),
            Self::Download => {
                t("Не удалось скачать обновление. Проверьте подключение и повторите попытку.")
            }
            Self::Integrity => t("Архив обновления не прошёл проверку."),
            Self::Setup => t(
                "Не удалось подготовить обновление. Проверьте доступ к папке приложения и свободное место.",
            ),
        }
    }
}

#[derive(Deserialize)]
struct Latest {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    size: usize,
    state: String,
    digest: Option<String>,
}

fn sha256(value: &str) -> Option<String> {
    (value.len() == 64 && value.bytes().all(|c| c.is_ascii_hexdigit()))
        .then(|| value.to_ascii_lowercase())
}

fn package(latest: &Latest) -> Option<Package> {
    let tag = &latest.tag_name;
    let asset = |name: &str, max| {
        latest.assets.iter().find(|file| {
            file.name == name
                && file.state == "uploaded"
                && (1..=max).contains(&file.size)
                && file.browser_download_url == format!("{RELEASES}download/{tag}/{name}")
        })
    };
    // Prefer the full package over the player-only zip built by the release workflow.
    let file = asset(FULL, MAX_ZIP)
        .or_else(|| asset(&format!("JuniperMusic-{tag}-windows-x64.zip"), MAX_ZIP))?;
    let digest = match &file.digest {
        Some(value) => Some(sha256(value.strip_prefix("sha256:")?)?),
        None => {
            asset(&format!("{}.sha256", file.name), 4096)?;
            None
        }
    };
    Some(Package {
        name: file.name.clone(),
        url: file.browser_download_url.clone(),
        size: file.size,
        digest,
    })
}

/// `MAJOR.MINOR.PATCH` of a tag or version, with or without `v`; pre-releases do not count.
fn version(text: &str) -> Option<(u64, u64, u64)> {
    let text = text.strip_prefix('v').unwrap_or(text);
    let mut parts = text.split('.');
    let mut part = || {
        let part = parts.next()?;
        if !part.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        part.parse::<u64>().ok()
    };
    let version = (part()?, part()?, part()?);
    parts.next().is_none().then_some(version)
}

/// The release, if it is a published version above `current` with a page in this repository.
fn newer(latest: Latest, current: &str) -> Option<Release> {
    let found = version(&latest.tag_name)?;
    let ours = version(current)?;
    let linked = latest.html_url == format!("{RELEASES}tag/{}", latest.tag_name);
    (found > ours && linked && !latest.draft && !latest.prerelease).then(|| Release {
        version: format!("{}.{}.{}", found.0, found.1, found.2),
        package: package(&latest),
        url: latest.html_url,
    })
}

/// Whether a check is due: a day after the last one, or the clock went back.
pub fn due(checked_at: i64, now: i64) -> bool {
    now < checked_at || now.saturating_sub(checked_at) >= INTERVAL
}

pub async fn check() -> Result<Option<Release>, UpdateError> {
    let response = http_client()
        .map_err(|_| UpdateError::Check)?
        .get(LATEST)
        .header(header::USER_AGENT, USER_AGENT)
        .header(header::ACCEPT, "application/vnd.github+json")
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|_| UpdateError::Check)?;
    let bytes = limited_body(response, 256 * 1024)
        .await
        .map_err(|_| UpdateError::Check)?;
    let latest = serde_json::from_slice(&bytes).map_err(|_| UpdateError::Check)?;
    Ok(newer(latest, env!("CARGO_PKG_VERSION")))
}

fn github_asset_url(address: &str) -> Option<Url> {
    Url::parse(address).ok().filter(|url| {
        url.scheme() == "https"
            && url.host_str() == Some("release-assets.githubusercontent.com")
            && url.username().is_empty()
            && url.password().is_none()
            && url.port().is_none()
    })
}

async fn download(url: &str, max: usize) -> Result<Vec<u8>, UpdateError> {
    let client = http_client().map_err(|_| UpdateError::Download)?;
    let get = |url| {
        client
            .get(url)
            .header(header::USER_AGENT, USER_AGENT)
            .timeout(Duration::from_secs(300))
            .send()
    };
    let mut response = get(Url::parse(url).map_err(|_| UpdateError::Integrity)?)
        .await
        .map_err(|_| UpdateError::Download)?;
    if response.status().is_redirection() {
        let target = response
            .headers()
            .get(header::LOCATION)
            .and_then(|h| h.to_str().ok())
            .and_then(github_asset_url)
            .ok_or(UpdateError::Integrity)?;
        response = get(target).await.map_err(|_| UpdateError::Download)?;
    }
    if response.status() != reqwest::StatusCode::OK {
        return Err(UpdateError::Download);
    }
    limited_body(response, max)
        .await
        .map_err(|_| UpdateError::Download)
}

fn checksum(bytes: &[u8], name: &str) -> Option<String> {
    let mut fields = std::str::from_utf8(bytes).ok()?.split_ascii_whitespace();
    let digest = sha256(fields.next()?)?;
    if let Some(file) = fields.next()
        && (file.trim_start_matches('*') != name || fields.next().is_some())
    {
        return None;
    }
    Some(digest)
}

/// Success means that the helper has verified and staged the package and is waiting
/// for Juniper to exit normally, including shutting down Native Core.
pub async fn install(release: Release) -> Result<(), UpdateError> {
    if !release.installable() {
        return Err(UpdateError::Setup);
    }
    let file = release.package.ok_or(UpdateError::Integrity)?;
    let digest = match file.digest {
        Some(digest) => digest,
        None => {
            let bytes = download(&format!("{}.sha256", file.url), 4096).await?;
            checksum(&bytes, &file.name).ok_or(UpdateError::Integrity)?
        }
    };
    let bytes = download(&file.url, file.size).await?;
    if bytes.len() != file.size {
        return Err(UpdateError::Integrity);
    }
    #[cfg(windows)]
    return windows::prepare(bytes, digest, file.name).await;
    #[cfg(not(windows))]
    {
        let _ = digest;
        Err(UpdateError::Setup)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn latest(tag: &str) -> Latest {
        Latest {
            tag_name: tag.into(),
            html_url: format!("{RELEASES}tag/{tag}"),
            draft: false,
            prerelease: false,
            assets: Vec::new(),
        }
    }

    #[test]
    fn only_a_higher_published_version_counts() {
        let found = newer(latest("v0.2.0"), "0.1.0").unwrap();
        assert_eq!(found.version, "0.2.0");
        assert_eq!(
            found.url,
            "https://github.com/Sulfurite/JuniperMusic/releases/tag/v0.2.0"
        );
        assert!(
            newer(latest("v0.10.0"), "0.9.9").is_some(),
            "numbers, not text"
        );
        assert!(newer(latest("v0.1.0"), "0.1.0").is_none());
        assert!(newer(latest("v0.0.9"), "0.1.0").is_none());
        assert!(newer(latest("v0.2.0-rc.1"), "0.1.0").is_none());
        assert!(newer(latest("nightly"), "0.1.0").is_none());
        assert!(
            newer(
                Latest {
                    prerelease: true,
                    ..latest("v0.2.0")
                },
                "0.1.0"
            )
            .is_none()
        );
        assert!(
            newer(
                Latest {
                    draft: true,
                    ..latest("v0.2.0")
                },
                "0.1.0"
            )
            .is_none()
        );
        let elsewhere = Latest {
            html_url: "https://example.com/juniper/v0.2.0".into(),
            ..latest("v0.2.0")
        };
        assert!(
            newer(elsewhere, "0.1.0").is_none(),
            "the link stays on the repository's releases"
        );
    }

    #[test]
    fn checks_once_a_day() {
        assert!(due(0, 1_800_000_000));
        assert!(!due(1_800_000_000, 1_800_000_000 + INTERVAL - 1));
        assert!(due(1_800_000_000, 1_800_000_000 + INTERVAL));
        assert!(
            due(1_800_000_000, 1_700_000_000),
            "a clock set back checks again"
        );
    }

    #[test]
    fn reads_the_api_answer() {
        let answer = br#"{"url":"https://api.github.com/repos/Sulfurite/JuniperMusic/releases/1","tag_name":"v9.0.0",
            "html_url":"https://github.com/Sulfurite/JuniperMusic/releases/tag/v9.0.0","name":"Juniper Music v9.0.0",
            "draft":false,"prerelease":false,"assets":[]}"#;
        let latest: Latest = serde_json::from_slice(answer).unwrap();
        assert_eq!(newer(latest, "0.1.0").unwrap().version, "9.0.0");
    }

    fn asset(name: &str) -> Asset {
        Asset {
            name: name.into(),
            browser_download_url: format!("{RELEASES}download/v0.2.0/{name}"),
            state: "uploaded".into(),
            size: 1024,
            digest: Some(format!("sha256:{}", "ab".repeat(32))),
        }
    }

    #[test]
    fn only_a_checksum_protected_asset_of_this_exact_release_is_installable() {
        let mut release = latest("v0.2.0");
        let thin = "JuniperMusic-v0.2.0-windows-x64.zip";
        release.assets.push(asset(thin));
        assert_eq!(package(&release).unwrap().name, thin);
        release.assets.push(asset(FULL));
        assert_eq!(package(&release).unwrap().name, FULL);
        release.assets.remove(0);
        release.assets[0].digest = None;
        assert!(package(&release).is_none());
        release.assets.push(asset(&format!("{FULL}.sha256")));
        assert!(package(&release).unwrap().digest.is_none());
        release.assets[0].digest = Some("sha256:BAD".into());
        assert!(package(&release).is_none());
        release.assets[0] = asset(FULL);
        release.assets[0].size = MAX_ZIP + 1;
        assert!(package(&release).is_none());
        release.assets[0] = asset(FULL);
        release.assets[0].browser_download_url = format!("{RELEASES}download/v0.1.0/{FULL}");
        assert!(package(&release).is_none());
        release.assets[0].browser_download_url =
            "https://example.com/JuniperMusic-windows-x64.zip".into();
        assert!(package(&release).is_none());
    }

    #[test]
    fn restrict_redirects_and_bind_the_sidecar_to_the_selected_asset() {
        let digest = "f1".repeat(32);
        assert_eq!(
            checksum(format!("{digest}  {FULL}\r\n").as_bytes(), FULL),
            Some(digest.clone())
        );
        assert!(checksum(format!("{digest}  other.zip").as_bytes(), FULL).is_none());
        assert!(checksum(b"00", FULL).is_none());
        assert!(
            github_asset_url("https://release-assets.githubusercontent.com/download?sig=ok")
                .is_some()
        );
        for invalid in [
            "http://release-assets.githubusercontent.com/f",
            "https://release-assets.githubusercontent.com.evil.test/",
            "https://release-assets.githubusercontent.com@evil.test/",
            "https://evil@release-assets.githubusercontent.com/f",
            "https://release-assets.githubusercontent.com:8080/f",
        ] {
            assert!(github_asset_url(invalid).is_none());
        }
    }
}
