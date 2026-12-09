//! Whether a newer Juniper Music is out: at most once a day, the latest release on GitHub.
//! The app only tells the user and links to the release page; nothing is downloaded or run.

use crate::catalog::{http_client, limited_body};
use serde::Deserialize;

const LATEST: &str = "https://api.github.com/repos/Sulfurite/JuniperMusic/releases/latest";
/// Release pages the notice may link to.
const RELEASES: &str = "https://github.com/Sulfurite/JuniperMusic/releases/";
/// Seconds between checks.
pub const INTERVAL: i64 = 24 * 60 * 60;

/// A release newer than this build.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    /// `1.2.3`, without the tag's `v`.
    pub version: String,
    /// The release's page on GitHub.
    pub url: String,
}

#[derive(Deserialize)]
struct Latest {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
}

/// `MAJOR.MINOR.PATCH` of a tag or version, with or without `v`; pre-releases do not count.
fn version(text: &str) -> Option<(u64, u64, u64)> {
    let text = text.strip_prefix('v').unwrap_or(text);
    let mut parts = text.split('.');
    let mut part = || parts.next()?.parse::<u64>().ok();
    let version = (part()?, part()?, part()?);
    parts.next().is_none().then_some(version)
}

/// The release, if it is a published version above `current` with a page in this repository.
fn newer(latest: Latest, current: &str) -> Option<Release> {
    let found = version(&latest.tag_name)?;
    let ours = version(current)?;
    let linked = latest.html_url.starts_with(RELEASES) && !latest.html_url.contains(char::is_whitespace);
    (found > ours && linked && !latest.draft && !latest.prerelease).then(|| Release {
        version: format!("{}.{}.{}", found.0, found.1, found.2),
        url: latest.html_url,
    })
}

/// Whether a check is due: a day after the last one, or the clock went back.
pub fn due(checked_at: i64, now: i64) -> bool {
    now < checked_at || now - checked_at >= INTERVAL
}

/// Asks GitHub for the latest release; `None` when there is none newer or no answer.
pub async fn check() -> Option<Release> {
    let response = http_client()
        .ok()?
        .get(LATEST)
        .header(reqwest::header::USER_AGENT, concat!("JuniperMusic/", env!("CARGO_PKG_VERSION")))
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?;
    let bytes = limited_body(response, 256 * 1024).await.ok()?;
    newer(serde_json::from_slice(&bytes).ok()?, env!("CARGO_PKG_VERSION"))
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
        }
    }

    #[test]
    fn only_a_higher_published_version_counts() {
        let found = newer(latest("v0.2.0"), "0.1.0").unwrap();
        assert_eq!(found.version, "0.2.0");
        assert_eq!(found.url, "https://github.com/Sulfurite/JuniperMusic/releases/tag/v0.2.0");
        assert!(newer(latest("v0.10.0"), "0.9.9").is_some(), "numbers, not text");
        assert!(newer(latest("v0.1.0"), "0.1.0").is_none());
        assert!(newer(latest("v0.0.9"), "0.1.0").is_none());
        assert!(newer(latest("v0.2.0-rc.1"), "0.1.0").is_none());
        assert!(newer(latest("nightly"), "0.1.0").is_none());
        assert!(newer(Latest { prerelease: true, ..latest("v0.2.0") }, "0.1.0").is_none());
        assert!(newer(Latest { draft: true, ..latest("v0.2.0") }, "0.1.0").is_none());
        let elsewhere = Latest { html_url: "https://example.com/juniper/v0.2.0".into(), ..latest("v0.2.0") };
        assert!(newer(elsewhere, "0.1.0").is_none(), "the link stays on the repository's releases");
    }

    #[test]
    fn checks_once_a_day() {
        assert!(due(0, 1_800_000_000));
        assert!(!due(1_800_000_000, 1_800_000_000 + INTERVAL - 1));
        assert!(due(1_800_000_000, 1_800_000_000 + INTERVAL));
        assert!(due(1_800_000_000, 1_700_000_000), "a clock set back checks again");
    }

    #[test]
    fn reads_the_api_answer() {
        let answer = br#"{"url":"https://api.github.com/repos/Sulfurite/JuniperMusic/releases/1","tag_name":"v9.0.0",
            "html_url":"https://github.com/Sulfurite/JuniperMusic/releases/tag/v9.0.0","name":"Juniper Music v9.0.0",
            "draft":false,"prerelease":false,"assets":[]}"#;
        let latest: Latest = serde_json::from_slice(answer).unwrap();
        assert_eq!(newer(latest, "0.1.0").unwrap().version, "9.0.0");
    }
}
