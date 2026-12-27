//! Apple Music Library Pins (`/v1/me/library/pins`): fetch, add and remove.

use super::*;
use crate::model::{MAX_MUSIC_PINS, MusicPin, PinClickAction, PinKind};

fn valid_pin_id(id: &str) -> bool {
    !matches!(id, "" | "." | "..")
        && id.len() <= 128
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_'))
}

fn parse_pin_action(raw: Option<&str>) -> Option<PinClickAction> {
    match raw? {
        "play" => Some(PinClickAction::Play),
        "shuffle" => Some(PinClickAction::Shuffle),
        "goToItem" | "open" => Some(PinClickAction::Open),
        _ => None,
    }
}

#[derive(Deserialize)]
struct PinResponse {
    #[serde(default)]
    data: Vec<PinResource>,
}

#[derive(Deserialize)]
struct PinResource {
    #[serde(flatten)]
    resource: Resource,
    #[serde(default)]
    meta: Option<PinMeta>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PinMeta {
    library_pin: Option<LibraryPinMeta>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LibraryPinMeta {
    action: Option<String>,
    default_action: Option<String>,
}

fn parse_pins_json(raw: &str, store: &str) -> Result<Vec<MusicPin>, ApiError> {
    let parsed: PinResponse = serde_json::from_str(raw).map_err(|_| ApiError::Invalid)?;
    let mut pins = Vec::new();
    for entry in parsed.data {
        let action = entry
            .meta
            .as_ref()
            .and_then(|m| m.library_pin.as_ref())
            .and_then(|lp| parse_pin_action(lp.action.as_deref().or(lp.default_action.as_deref())));
        let pin = match entry.resource.kind.as_str() {
            "songs" | "library-songs" => entry.resource.track(store).map(|track| MusicPin {
                id: if entry.resource.id.is_empty() {
                    track.id.clone()
                } else {
                    entry.resource.id.clone()
                },
                kind: PinKind::Track,
                catalog_artist_id: None,
                resource_kind: entry.resource.kind.clone(),
                name: track.title.clone(),
                subtitle: track.artist.clone(),
                art: track.art.clone(),
                store: store.to_owned(),
                track: Some(track),
                action,
                can_edit: false,
            }),
            "albums" | "library-albums" => entry.resource.collection(store).map(|c| MusicPin {
                id: c.id,
                kind: PinKind::Album,
                catalog_artist_id: None,
                resource_kind: c.kind,
                name: c.name,
                subtitle: c.artist,
                art: c.art,
                store: c.store,
                track: None,
                action,
                can_edit: false,
            }),
            "playlists" | "library-playlists" => {
                entry.resource.collection(store).map(|c| MusicPin {
                    id: c.id,
                    kind: PinKind::Playlist,
                    catalog_artist_id: None,
                    resource_kind: c.kind,
                    name: c.name,
                    subtitle: c.artist,
                    art: c.art,
                    store: c.store,
                    track: None,
                    action,
                    can_edit: c.can_edit,
                })
            }
            "artists" | "library-artists" => entry.resource.collection(store).map(|c| MusicPin {
                id: c.id,
                kind: PinKind::Artist,
                catalog_artist_id: c.artist_id,
                resource_kind: c.kind,
                name: c.name,
                subtitle: String::new(),
                art: c.art,
                store: c.store,
                track: None,
                action,
                can_edit: false,
            }),
            _ => None,
        };
        if let Some(pin) = pin
            && !pin.id.is_empty()
            && !pin.name.is_empty()
            && !pins.iter().any(|existing: &MusicPin| existing.id == pin.id)
        {
            pins.push(pin);
            if pins.len() == MAX_MUSIC_PINS {
                break;
            }
        }
    }
    Ok(pins)
}

pub fn pin_to_collection(pin: &MusicPin) -> Option<Collection> {
    if pin.kind == PinKind::Track {
        return None;
    }
    let kind = if !pin.resource_kind.is_empty() {
        pin.resource_kind.clone()
    } else {
        match pin.kind {
            PinKind::Album => "albums".into(),
            PinKind::Playlist => "playlists".into(),
            PinKind::Artist => "artists".into(),
            PinKind::Track => return None,
        }
    };
    let catalog = pin.catalog_artist_id.as_deref().filter(|id| {
        kind == "library-artists" && !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())
    });
    Some(Collection {
        id: catalog.unwrap_or(&pin.id).to_owned(),
        // Resolve older r.* pins through the catalog too, even without a saved link.
        kind: if kind == "library-artists" { "artists".into() } else { kind },
        name: pin.name.clone(),
        artist: pin.subtitle.clone(),
        store: pin.store.clone(),
        art: pin.art.clone(),
        can_edit: pin.can_edit,
        ..Collection::default()
    })
}

pub fn pin_from_track(track: &Track) -> MusicPin {
    MusicPin {
        id: track.id.clone(),
        catalog_artist_id: None,
        kind: PinKind::Track,
        resource_kind: if track.uploaded() {
            "library-songs".into()
        } else {
            "songs".into()
        },
        name: track.title.clone(),
        subtitle: track.artist.clone(),
        art: track.art.clone(),
        store: track.store.clone(),
        track: Some(track.clone()),
        action: None,
        can_edit: false,
    }
}

pub fn pin_from_collection(item: &Collection) -> Option<MusicPin> {
    let kind = match item.kind.as_str() {
        "albums" | "library-albums" => PinKind::Album,
        "playlists" | "library-playlists" => PinKind::Playlist,
        "artists" | "library-artists" => PinKind::Artist,
        _ => return None,
    };
    if item.id.is_empty() || item.name.is_empty() {
        return None;
    }
    Some(MusicPin {
        id: item.id.clone(),
        catalog_artist_id: item.artist_id.clone().filter(|_| item.kind == "library-artists"),
        kind,
        resource_kind: item.kind.clone(),
        name: item.name.clone(),
        subtitle: item.artist.clone(),
        art: item.art.clone(),
        store: item.store.clone(),
        track: None,
        action: None,
        can_edit: item.can_edit,
    })
}

impl Catalog {
    fn pin_url(id: Option<&str>) -> Result<Url, ApiError> {
        let mut url = match id {
            Some(id) => {
                if !valid_pin_id(id) {
                    return Err(ApiError::Invalid);
                }
                endpoint(&["me", "library", "pins", id])?
            }
            None => endpoint(&["me", "library", "pins"])?,
        };
        url.set_host(Some(MEDIA_CATALOG_HOST))
            .map_err(|_| ApiError::Invalid)?;
        Ok(url)
    }

    pub async fn fetch_pins(&self) -> Result<Vec<MusicPin>, ApiError> {
        let url = Self::pin_url(None)?;
        let query = [
            ("meta", "libraryPin"),
            ("limit", "6"),
            ("include[library-songs]", "albums,playlists,artists"),
            ("include[library-artists]", "catalog"),
            ("fields[artists]", "artwork"),
        ];
        let response = match self.request(Method::GET, url, &query).await {
            Ok(resp) => resp,
            Err(ApiError::Unavailable) => {
                // Fallback to standard api.music.apple.com host if AMP returns 404.
                let fallback = endpoint(&["me", "library", "pins"])?;
                self.request(Method::GET, fallback, &query).await?
            }
            Err(err) => return Err(err),
        };
        let bytes = limited_body(response, 2 * 1024 * 1024).await?;
        let text = std::str::from_utf8(&bytes).map_err(|_| ApiError::Invalid)?;
        parse_pins_json(text, &self.store)
    }

    pub async fn add_pin(&self, id: &str) -> Result<(), ApiError> {
        let url = Self::pin_url(Some(id))?;
        self.check_rate_limit().await?;
        let response = self
            .authorized(Method::POST, url)
            .header(reqwest::header::CONTENT_LENGTH, "0")
            .body(Vec::new())
            .send()
            .await
            .map_err(network_error)?;
        if response.status() == StatusCode::BAD_REQUEST {
            return Err(ApiError::PinLimitReached);
        }
        if response.status() == StatusCode::TOO_MANY_REQUESTS {
            self.record_rate_limit(response.headers());
            return Err(ApiError::RateLimited);
        }
        checked_response(response)?;
        self.invalidate_get_cache_containing("/v1/me/library/pins");
        Ok(())
    }

    pub async fn remove_pin(&self, id: &str) -> Result<(), ApiError> {
        let url = Self::pin_url(Some(id))?;
        self.check_rate_limit().await?;
        let response = self
            .authorized(Method::DELETE, url)
            .header(reqwest::header::CONTENT_LENGTH, "0")
            .body(Vec::new())
            .send()
            .await
            .map_err(network_error)?;
        if response.status() == StatusCode::TOO_MANY_REQUESTS {
            self.record_rate_limit(response.headers());
            return Err(ApiError::RateLimited);
        }
        if response.status() != StatusCode::NOT_FOUND {
            checked_response(response)?;
        }
        self.invalidate_get_cache_containing("/v1/me/library/pins");
        Ok(())
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_pin_kinds_and_actions() {
        let raw = r#"{
            "data": [
                {
                    "id": "i.song1",
                    "type": "library-songs",
                    "attributes": {
                        "name": "Midnight",
                        "artistName": "Echo",
                        "albumName": "Dawn",
                        "durationInMillis": 200000,
                        "playParams": { "catalogId": "12345" }
                    },
                    "meta": { "libraryPin": { "action": "play" } }
                },
                {
                    "id": "l.alb1",
                    "type": "library-albums",
                    "attributes": { "name": "Horizon", "artistName": "Echo" },
                    "meta": { "libraryPin": { "action": "shuffle" } }
                },
                {
                    "id": "p.pl1",
                    "type": "library-playlists",
                    "attributes": { "name": "Focus", "canEdit": true },
                    "meta": { "libraryPin": { "defaultAction": "goToItem" } }
                },
                {
                    "id": "r.art1",
                    "type": "library-artists",
                    "relationships": {"catalog":{"data":[{"id":"909","type":"artists","attributes":{"name":"Echo"}}]}},
                    "attributes": { "name": "Echo" }
                }
            ]
        }"#;
        let pins = parse_pins_json(raw, "us").unwrap();
        assert_eq!(pins.len(), 4);
        assert_eq!(pins[0].kind, PinKind::Track);
        assert_eq!(pins[0].action, Some(PinClickAction::Play));
        assert_eq!(pins[0].track.as_ref().unwrap().id, "12345");
        assert_eq!(pins[1].kind, PinKind::Album);
        assert_eq!(pins[1].action, Some(PinClickAction::Shuffle));
        assert_eq!(pins[2].kind, PinKind::Playlist);
        assert!(pins[2].can_edit);
        assert_eq!(pins[2].action, Some(PinClickAction::Open));
        assert_eq!(pins[3].kind, PinKind::Artist);
        assert_eq!(pins[3].id, "r.art1");
        let artist = pin_to_collection(&pins[3]).unwrap();
        assert_eq!((artist.kind.as_str(), artist.id.as_str()), ("artists", "909"));
        assert_eq!(pins[3].action, None);
    }

    #[test]
    fn rejects_invalid_pin_ids() {
        assert!(!valid_pin_id(""));
        assert!(!valid_pin_id(".."));
        assert!(!valid_pin_id("p.1/../other"));
        assert!(valid_pin_id("p.abc-123_X"));
    }
}
