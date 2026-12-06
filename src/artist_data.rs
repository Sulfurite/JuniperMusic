use crate::{model::ArtistListenersSource, spotify, yandex};
use std::time::Duration;

pub const CACHE_LIFETIME: Duration = Duration::from_secs(10 * 60);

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

    pub fn label(self) -> &'static str {
        match self {
            Self::Yandex => ArtistListenersSource::Yandex.choice().1,
            Self::Spotify => ArtistListenersSource::Spotify.choice().1,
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

pub async fn artist(provider: Provider, lookup: Lookup) -> Option<ArtistInfo> {
    match provider {
        Provider::Yandex => yandex::artist(lookup).await,
        Provider::Spotify => {
            let (count, cache_lifetime) = spotify::monthly_listeners(lookup).await?;
            Some(ArtistInfo {
                monthly_listeners: Some(count),
                upcoming: None,
                cache_lifetime,
            })
        }
    }
}
