//! Artist data from services outside Apple Music: monthly listeners and upcoming releases.
//!
//! The sources are unofficial (Yandex Music's app API, Spotify's public artist page) and change
//! without notice. Each one is an [`ArtistDataProvider`] whose calls go through a [`Health`]:
//! after a failure the source rests, longer each time; after [`DISABLE_AFTER`] answers in a
//! row that no longer read as expected it is off until Juniper restarts, instead of being asked
//! again on every artist page.

use crate::{
    model::{ArtistListenersSource, ArtistProviders},
    spotify, yandex,
};
use std::{
    future::Future,
    sync::Mutex,
    time::{Duration, Instant, SystemTime},
};

pub const CACHE_LIFETIME: Duration = Duration::from_secs(10 * 60);
/// How long one lookup may take, every request of it included.
pub const LOOKUP_TIMEOUT: Duration = Duration::from_secs(12);
/// Answers in a row that do not read as expected before a source is off until restart.
pub const DISABLE_AFTER: u32 = 3;
/// The rest after the first failure; it doubles with each one after, up to `LONGEST_PAUSE`.
const FIRST_PAUSE: Duration = Duration::from_secs(30);
const LONGEST_PAUSE: Duration = Duration::from_secs(60 * 60);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Provider {
    Yandex,
    Spotify,
}

impl Provider {
    pub const ALL: [Self; 2] = [Self::Yandex, Self::Spotify];

    pub fn enabled(self, source: ArtistListenersSource) -> bool {
        match source {
            ArtistListenersSource::Yandex => self == Self::Yandex,
            ArtistListenersSource::Spotify => self == Self::Spotify,
            ArtistListenersSource::BothSum | ArtistListenersSource::BothSeparate => true,
            ArtistListenersSource::None => false,
        }
    }

    /// Whether the user's switch for this service is on.
    pub fn allowed(self, providers: ArtistProviders) -> bool {
        match self {
            Self::Yandex => providers.yandex,
            Self::Spotify => providers.spotify,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Yandex => ArtistListenersSource::Yandex.choice().1,
            Self::Spotify => ArtistListenersSource::Spotify.choice().1,
        }
    }

    fn index(self) -> usize {
        match self {
            Self::Yandex => 0,
            Self::Spotify => 1,
        }
    }
}

pub struct Lookup {
    pub apple_id: String,
    pub name: String,
    pub songs: Vec<String>,
}

pub struct ArtistInfo {
    pub monthly_listeners: Option<u64>,
    pub upcoming: Option<yandex::Upcoming>,
    pub cache_lifetime: Duration,
}

/// Why a source gave no data. An artist it does not know is not an error: `Ok(None)`.
/// Ordered by what it says about the source: a format change outweighs an outage.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum FetchError {
    /// An artist link could not be resolved. The listener service is independent.
    Discovery,
    /// No answer: the network, an HTTP error status or the time limit.
    Unavailable,
    /// An answer that does not read as expected: the source changed its format.
    Format,
}

/// A source of artist data outside Apple Music.
pub trait ArtistDataProvider {
    fn fetch(&self, lookup: Lookup) -> impl Future<Output = Result<Option<ArtistInfo>, FetchError>> + Send;
}

/// How a source has been doing this run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Health {
    /// The last failure and when it happened.
    pub last_error: Option<(FetchError, SystemTime)>,
    /// Failures in a row, of any kind.
    failures: u32,
    /// Format failures in a row.
    format_failures: u32,
    /// No requests before this.
    paused_until: Option<Instant>,
    /// Off until restart: the format changed.
    pub disabled: bool,
}

impl Health {
    /// Whether the source may be asked now.
    pub fn ready(&self, now: Instant) -> bool {
        !self.disabled && self.paused_until.is_none_or(|until| now >= until)
    }

    /// How long the source still rests, when it does.
    pub fn paused_for(&self, now: Instant) -> Option<Duration> {
        self.paused_until.and_then(|until| until.checked_duration_since(now)).filter(|left| !left.is_zero())
    }

    pub fn record(&mut self, outcome: Result<(), FetchError>, now: Instant, wall: SystemTime) {
        match outcome {
            Err(FetchError::Discovery) => {}
            Ok(()) => {
                self.failures = 0;
                self.format_failures = 0;
                self.paused_until = None;
            }
            Err(error) => {
                self.failures = self.failures.saturating_add(1);
                self.format_failures = if error == FetchError::Format { self.format_failures.saturating_add(1) } else { 0 };
                self.last_error = Some((error, wall));
                let doublings = self.failures.saturating_sub(1).min(16);
                self.paused_until = Some(now + FIRST_PAUSE.saturating_mul(1 << doublings).min(LONGEST_PAUSE));
                if self.format_failures >= DISABLE_AFTER {
                    self.disabled = true;
                }
            }
        }
    }
}

static HEALTH: Mutex<[Health; 2]> = Mutex::new([
    Health { last_error: None, failures: 0, format_failures: 0, paused_until: None, disabled: false },
    Health { last_error: None, failures: 0, format_failures: 0, paused_until: None, disabled: false },
]);

/// The source's health this run, for the settings.
pub fn health(provider: Provider) -> Health {
    HEALTH.lock().unwrap_or_else(std::sync::PoisonError::into_inner)[provider.index()].clone()
}

fn record(provider: Provider, outcome: Result<(), FetchError>) {
    HEALTH.lock().unwrap_or_else(std::sync::PoisonError::into_inner)[provider.index()].record(
        outcome,
        Instant::now(),
        SystemTime::now(),
    );
}

/// Local data stays available even while the remote service is cooling down.
pub async fn artist(provider: Provider, lookup: Lookup, preview: impl FnOnce(ArtistInfo)) -> Option<ArtistInfo> {
    let spotify = if provider == Provider::Spotify {
        let directory = crate::model::app_data().join("spotify-artists");
        let page = spotify::SpotifyPage::open(&lookup.apple_id, &directory).await;
        if let Some(info) = page.preview() {
            if !info.cache_lifetime.is_zero() || !health(provider).ready(Instant::now()) {
                return Some(info);
            }
            preview(info);
        }
        Some(page)
    } else {
        None
    };
    if !health(provider).ready(Instant::now()) {
        return None;
    }
    let lookup = async {
        match spotify {
            None => yandex::YandexMusic.fetch(lookup).await,
            Some(page) => page.fetch(lookup).await,
        }
    };
    let result = tokio::time::timeout(LOOKUP_TIMEOUT, lookup).await.unwrap_or(Err(FetchError::Unavailable));
    if let Err(error) = result {
        crate::journal::warn("artist-data", format!("{provider:?}: {error:?}"));
    }
    record(provider, result.as_ref().map(|_| ()).map_err(|error| *error));
    result.ok().flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_outages_do_not_block_spotify() {
        let now = Instant::now();
        let mut health = Health::default();
        health.record(Err(FetchError::Discovery), now, SystemTime::now());
        assert!(health.ready(now));
    }

    #[test]
    fn a_failure_rests_the_source_longer_each_time() {
        let start = Instant::now();
        let wall = SystemTime::now();
        let mut health = Health::default();
        assert!(health.ready(start));
        health.record(Err(FetchError::Unavailable), start, wall);
        assert!(!health.ready(start));
        assert_eq!(health.paused_for(start), Some(FIRST_PAUSE));
        assert!(health.ready(start + FIRST_PAUSE));
        health.record(Err(FetchError::Unavailable), start, wall);
        assert_eq!(health.paused_for(start), Some(FIRST_PAUSE * 2));
        for _ in 0..20 {
            health.record(Err(FetchError::Unavailable), start, wall);
        }
        assert_eq!(health.paused_for(start), Some(LONGEST_PAUSE));
        assert!(!health.disabled, "an unreachable source is not off for good");
        assert_eq!(health.last_error, Some((FetchError::Unavailable, wall)));

        health.record(Ok(()), start, wall);
        assert!(health.ready(start));
        assert_eq!(health.paused_for(start), None);
        health.record(Err(FetchError::Unavailable), start, wall);
        assert_eq!(health.paused_for(start), Some(FIRST_PAUSE), "a success starts the count again");
    }

    #[test]
    fn a_changed_format_turns_the_source_off_until_restart() {
        let now = Instant::now();
        let wall = SystemTime::now();
        let mut health = Health::default();
        for _ in 0..DISABLE_AFTER - 1 {
            health.record(Err(FetchError::Format), now, wall);
        }
        assert!(!health.disabled);
        // Only format failures in a row count: an outage between them starts again.
        health.record(Err(FetchError::Unavailable), now, wall);
        health.record(Err(FetchError::Format), now, wall);
        assert!(!health.disabled);
        for _ in 0..DISABLE_AFTER - 1 {
            health.record(Err(FetchError::Format), now, wall);
        }
        assert!(health.disabled);
        assert!(!health.ready(now + LONGEST_PAUSE * 2));
        health.record(Ok(()), now, wall);
        assert!(health.disabled, "off until restart");
    }
}
