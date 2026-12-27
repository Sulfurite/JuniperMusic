//! Apple Music radio stations: the catalog model and the Native Core request that plays one.
//!
//! The catalog returns stations as `"type": "stations"` resources. The interface shows them
//! with the same cards as albums and playlists, so a station also converts to a
//! [`Collection`] of kind [`KIND`]; [`Station::from_collection`] turns such a card back into a
//! station when it is played.

use crate::catalog::Collection;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use crate::i18n::{n_, t};

/// `Collection::kind` of a station card.
pub const KIND: &str = "stations";

/// Group titles of the radio page.
pub const LIVE_GROUP: &str = n_("Прямой эфир");
pub const PERSONAL_GROUP: &str = n_("Ваша станция");
pub const RECENT_GROUP: &str = n_("Недавние станции");
/// Group title of stations in catalog search results.
pub const SEARCH_GROUP: &str = n_("Станции");

/// Shown when the connected Native Core reports `"liveRadio": false` (no AAC decoder).
pub const UNSUPPORTED: &str = n_("Это ядро не умеет играть прямой эфир: он идёт в AAC, а в этой сборке Native Core нет декодера AAC. Станции из песен работают; для эфира соберите ядро с AAC.");
/// Shown when a card carries no usable station id.
pub const INVALID: &str = n_("Apple Music вернул станцию без идентификатора.");

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Station {
    pub id: String,
    pub store: String,
    pub name: String,
    /// Artwork URL template (`{w}`/`{h}`), as on tracks and collections.
    pub art: Option<String>,
    /// Plain-text editorial notes: the short description or tagline.
    pub notes: Option<String>,
    /// The station's provider, e.g. "Apple Music", when the catalog names one.
    pub provider: String,
    /// A live broadcast (Apple Music 1, Hits, Country…) rather than a song-sequence station.
    pub live: bool,
    pub url: Option<String>,
}

impl Station {
    /// Station ids look like `ra.978194965` or `ra.u-…` for the personal station.
    pub fn valid_id(id: &str) -> bool {
        (3..=128).contains(&id.len())
            && id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
    }

    pub fn playable(&self) -> bool {
        Self::valid_id(&self.id)
    }

    /// The label of the now-playing badge.
    pub fn badge(&self) -> &'static str {
        if self.live { t("В ЭФИРЕ") } else { t("Радио") }
    }

    /// Second line under the station name.
    pub fn subtitle(&self) -> String {
        if !self.provider.is_empty() {
            self.provider.clone()
        } else if self.live {
            t("Радио Apple Music").to_owned()
        } else {
            t("Станция Apple Music").to_owned()
        }
    }

    pub fn from_collection(item: &Collection) -> Option<Self> {
        (item.kind == KIND).then(|| Self {
            id: item.id.clone(),
            store: item.store.clone(),
            name: item.name.clone(),
            art: item.art.clone(),
            notes: item.editorial_summary.clone(),
            provider: item.artist.clone(),
            live: item.live,
            url: item.url.clone(),
        })
    }

    /// The station as a catalog card.
    pub fn collection(&self) -> Collection {
        Collection {
            id: self.id.clone(),
            kind: KIND.to_owned(),
            name: self.name.clone(),
            artist: self.provider.clone(),
            store: self.store.clone(),
            art: self.art.clone(),
            genre: String::new(),
            year: String::new(),
            explicit: false,
            artist_id: None,
            artist_credits: Vec::new(),
            release_date: String::new(),
            copyright: String::new(),
            track_count: None,
            editorial_summary: self.notes.clone(),
            wide_art: false,
            small_art: false,
            portrait_art: None,
            biography: None,
            origin: None,
            born_or_formed: None,
            motion_square: None,
            motion_tall: None,
            motion_wide: None,
            name_logo: None,
            url: self.url.clone(),
            live: self.live,
            can_edit: false,
            folder_id: None,
            folder_name: None,
        }
    }

    /// A stand-in track for integrations that describe the current song (Discord).
    /// Its id is not numeric, so it is never counted as a played catalog song.
    pub fn as_track(&self) -> crate::model::Track {
        crate::model::Track {
            id: self.id.clone(),
            store: self.store.clone(),
            title: self.name.clone(),
            artist: self.subtitle(),
            album: self.badge().to_owned(),
            art: self.art.clone(),
            url: self.url.clone(),
            ..crate::model::Track::default()
        }
    }
}

/// Parameters of the Native Core `playRadio` call.
///
/// The core's service reads them into the same params struct as `play`
/// (`trackId`, `nextTrackId`, …), whose station field is `StationID`; the JSON name follows
/// the struct's camelCase convention.
pub fn play_params(id: &str) -> Value {
    json!({ "stationId": id })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn station_ids_are_validated_before_reaching_the_core() {
        assert!(Station::valid_id("ra.978194965"));
        assert!(Station::valid_id("ra.u-6f0b1c2d3e4f"));
        assert!(!Station::valid_id(""));
        assert!(!Station::valid_id("ra.1/../x"));
        assert!(!Station::valid_id("ra 1"));
    }

    #[test]
    fn play_radio_payload_names_the_station() {
        assert_eq!(
            serde_json::to_string(&play_params("ra.978194965")).unwrap(),
            r#"{"stationId":"ra.978194965"}"#
        );
    }

    #[test]
    fn a_station_survives_the_card_round_trip() {
        let station = Station {
            id: "ra.978194965".into(),
            store: "us".into(),
            name: "Apple Music 1".into(),
            art: Some("https://is1-ssl.mzstatic.com/a/{w}x{h}bb.jpg".into()),
            notes: Some("The new music that matters.".into()),
            provider: String::new(),
            live: true,
            url: Some("https://music.apple.com/us/station/apple-music-1/ra.978194965".into()),
        };
        let card = station.collection();
        assert_eq!(card.kind, KIND);
        assert_eq!(Station::from_collection(&card).as_ref(), Some(&station));
        assert_eq!(station.badge(), "В ЭФИРЕ");
        assert_eq!(Station { live: false, ..station }.badge(), "Радио");
        let album = Collection { kind: "albums".into(), ..card };
        assert!(Station::from_collection(&album).is_none());
    }
}
