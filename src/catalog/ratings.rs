//! Apple Music ratings API: "Suggest Less" (`value: -1`) for tracks, albums and playlists.

use super::*;
use serde_json::json;
use std::collections::HashSet;

/// Rating value Apple Music uses for "Suggest Less".
pub const SUGGEST_LESS_VALUE: i8 = -1;

/// Maps an item kind and resource ID to the Apple Music ratings API resource segment.
pub(crate) fn rating_resource_segment(kind: FavoriteKind, id: &str) -> Option<&'static str> {
    if id.is_empty() {
        return None;
    }
    match kind {
        FavoriteKind::Song => Some(if id.starts_with("i.") {
            "library-songs"
        } else {
            "songs"
        }),
        FavoriteKind::Album => Some(if id.starts_with("l.") {
            "library-albums"
        } else {
            "albums"
        }),
        FavoriteKind::Playlist => Some(if id.starts_with("p.") {
            "library-playlists"
        } else {
            "playlists"
        }),
        FavoriteKind::Artist => None,
    }
}

/// Whether `target` supports "Suggest Less" (tracks, albums and playlists, not artists).
pub fn supports_suggest_less(target: &FavoriteTarget) -> bool {
    match target {
        FavoriteTarget::Song(track) => track.playable(),
        FavoriteTarget::Collection(item) => matches!(
            item.kind.as_str(),
            "albums" | "library-albums" | "playlists" | "library-playlists"
        ) && !item.id.is_empty(),
    }
}

/// Canonical key for tracking Suggest Less state across catalog and library views.
pub fn suggest_less_key(target: &FavoriteTarget) -> Option<FavoriteKey> {
    match target {
        FavoriteTarget::Song(track) => track.playable().then(|| FavoriteKey {
            kind: FavoriteKind::Song,
            id: track.id.clone(),
        }),
        FavoriteTarget::Collection(item) => {
            if !supports_suggest_less(target) {
                return None;
            }
            FavoriteKey::collection(item)
        }
    }
}

fn rating_urls(resource_type: &str, id: &str) -> Result<(Url, Url), ApiError> {
    let public = endpoint(&["me", "ratings", resource_type, id])?;
    let mut amp = public.clone();
    amp.set_host(Some(MEDIA_CATALOG_HOST))
        .map_err(|_| ApiError::Invalid)?;
    Ok((amp, public))
}

#[derive(Deserialize)]
struct RatingEnvelope {
    #[serde(default)]
    data: Vec<RatingResource>,
}

#[derive(Deserialize)]
struct RatingResource {
    #[serde(default)]
    attributes: RatingAttributes,
}

#[derive(Default, Deserialize)]
struct RatingAttributes {
    #[serde(default)]
    value: i8,
}

#[derive(Deserialize)]
struct PersonalRatingEnvelope {
    #[serde(default)]
    data: Vec<PersonalRatingResource>,
}

#[derive(Deserialize)]
struct PersonalRatingResource {
    id: String,
    #[serde(default)]
    attributes: PersonalRatingAttributes,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersonalRatingAttributes {
    personal_rating: Option<i8>,
}

fn parse_rating_value(bytes: &[u8]) -> Option<i8> {
    let parsed: RatingEnvelope = serde_json::from_slice(bytes).ok()?;
    let value = parsed.data.first()?.attributes.value;
    Some(value.clamp(-1, 1))
}

fn collect_disliked_ids(bytes: &[u8]) -> Vec<String> {
    let Ok(parsed) = serde_json::from_slice::<PersonalRatingEnvelope>(bytes) else {
        return Vec::new();
    };
    parsed
        .data
        .into_iter()
        .filter(|entry| entry.attributes.personal_rating == Some(SUGGEST_LESS_VALUE))
        .map(|entry| entry.id)
        .collect()
}

impl Catalog {
    /// Sets (`active = true`, rating `-1`) or clears (`active = false`, `DELETE`) the
    /// "Suggest Less" rating on a track, album or playlist.
    pub async fn set_suggest_less(
        &self,
        target: FavoriteTarget,
        active: bool,
    ) -> Result<FavoriteKey, ApiError> {
        let key = match target {
            FavoriteTarget::Song(track) => {
                if track.in_catalog() {
                    let resolved = self.resolve(track).await?;
                    FavoriteKey {
                        kind: FavoriteKind::Song,
                        id: resolved.id,
                    }
                } else if track.uploaded() {
                    FavoriteKey {
                        kind: FavoriteKind::Song,
                        id: track.id,
                    }
                } else {
                    return Err(ApiError::NotInCatalog);
                }
            }
            FavoriteTarget::Collection(item) => {
                let raw = FavoriteKey::collection(&item).ok_or(ApiError::NotInCatalog)?;
                if raw.kind == FavoriteKind::Artist {
                    return Err(ApiError::Invalid);
                }
                match self.catalog_key(&item).await {
                    Ok(catalog) => catalog,
                    Err(ApiError::NotInCatalog) if item.kind.starts_with("library-") => raw,
                    Err(error) => return Err(error),
                }
            }
        };

        let resource_type =
            rating_resource_segment(key.kind, &key.id).ok_or(ApiError::Invalid)?;
        let (amp, public) = rating_urls(resource_type, &key.id)?;
        let (method, body) = if active {
            (
                Method::PUT,
                Some(json!({
                    "type": "rating",
                    "attributes": { "value": SUGGEST_LESS_VALUE }
                })),
            )
        } else {
            (Method::DELETE, None)
        };

        let mut result = self
            .favorite_request(method.clone(), amp, &[], body.clone())
            .await;
        if matches!(result, Err(ApiError::Unavailable | ApiError::Authorization)) {
            result = self.favorite_request(method, public, &[], body).await;
        }
        if let Err(error) = &result {
            crate::journal::warn(
                "ratings",
                format!(
                    "could not {} suggest-less for {resource_type} {}: {error:?}",
                    if active { "set" } else { "clear" },
                    key.id
                ),
            );
        }
        result.map(|()| key)
    }

    /// Reads the personal rating (`-1`, `0`, `1`) of one track, album or playlist.
    /// Apple Music returns `404` when an item has no rating, which maps to `Ok(0)`.
    #[allow(dead_code)]
    pub async fn fetch_rating(&self, kind: FavoriteKind, id: &str) -> Result<i8, ApiError> {
        let resource_type = rating_resource_segment(kind, id).ok_or(ApiError::Invalid)?;
        let (amp, _) = rating_urls(resource_type, id)?;
        let response = self
            .authorized(Method::GET, amp)
            .send()
            .await
            .map_err(network_error)?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(0);
        }
        let response = checked_response(response)?;
        let bytes = limited_body(response, 1024 * 1024).await?;
        Ok(parse_rating_value(&bytes).unwrap_or(0))
    }

    /// Best-effort index of library songs, albums and playlists currently marked "Suggest Less".
    pub(crate) async fn suggest_less_ids(&self) -> Result<HashSet<FavoriteKey>, ApiError> {
        let (songs, albums, playlists) = tokio::join!(
            self.disliked_for_kind(FavoriteKind::Song),
            self.disliked_for_kind(FavoriteKind::Album),
            self.disliked_for_kind(FavoriteKind::Playlist),
        );
        let mut out = HashSet::new();
        out.extend(songs);
        out.extend(albums);
        out.extend(playlists);
        Ok(out)
    }

    async fn disliked_for_kind(&self, kind: FavoriteKind) -> Vec<FavoriteKey> {
        let api = kind.api();
        let query: &[(&str, &str)] = if kind == FavoriteKind::Song {
            &[("limit", "100")]
        } else {
            &[("limit", "100"), ("include", "catalog")]
        };
        let Ok(items) = self.paged(&["me", "library", api], query).await else {
            return Vec::new();
        };

        let mut pairs: Vec<(String, Option<String>)> = Vec::new();
        for item in items {
            let catalog_id = if kind == FavoriteKind::Song {
                item.song_id()
                    .filter(|id| !id.is_empty() && !id.starts_with("i."))
                    .map(str::to_owned)
            } else {
                item.relationships
                    .get("catalog")
                    .and_then(|linked| linked.data.iter().find(|entry| !entry.id.is_empty()))
                    .map(|entry| entry.id.clone())
                    .or_else(|| {
                        item.attributes
                            .play_params
                            .as_ref()
                            .and_then(|params| params.global_id.clone())
                    })
                    .or_else(|| {
                        (kind == FavoriteKind::Album).then(|| {
                            item.attributes
                                .play_params
                                .as_ref()
                                .and_then(|params| params.catalog_id.clone())
                        })
                        .flatten()
                    })
            };
            if !item.id.is_empty() {
                pairs.push((item.id, catalog_id));
            }
        }

        let mut catalog_ids: Vec<&str> = pairs
            .iter()
            .filter_map(|(_, cat)| cat.as_deref())
            .collect();
        catalog_ids.sort_unstable();
        catalog_ids.dedup();

        let mut disliked_catalog = HashSet::new();
        let ids_param = format!("ids[{api}]");
        let fields_param = format!("fields[{api}]");
        for chunk in catalog_ids.chunks(50) {
            let joined = chunk.join(",");
            let Ok(mut url) = endpoint(&["catalog", &self.store]) else {
                continue;
            };
            let _ = url.set_host(Some(MEDIA_CATALOG_HOST));
            let Ok(response) = self
                .authorized(Method::GET, url)
                .query(&[
                    (ids_param.as_str(), joined.as_str()),
                    (fields_param.as_str(), "personalRating"),
                ])
                .send()
                .await
            else {
                continue;
            };
            if !response.status().is_success() {
                continue;
            }
            if let Ok(bytes) = limited_body(response, 4 * 1024 * 1024).await {
                disliked_catalog.extend(collect_disliked_ids(&bytes));
            }
        }

        let mut keys = Vec::new();
        for (library_id, catalog_id) in pairs {
            if let Some(cat) = catalog_id
                && disliked_catalog.contains(&cat)
            {
                keys.push(FavoriteKey { kind, id: cat });
                keys.push(FavoriteKey {
                    kind,
                    id: library_id,
                });
            }
        }
        keys
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_catalog_and_library_ids_to_rating_resource_segments() {
        assert_eq!(rating_resource_segment(FavoriteKind::Song, "12345"), Some("songs"));
        assert_eq!(rating_resource_segment(FavoriteKind::Song, "i.abc"), Some("library-songs"));
        assert_eq!(rating_resource_segment(FavoriteKind::Album, "999"), Some("albums"));
        assert_eq!(rating_resource_segment(FavoriteKind::Album, "l.xyz"), Some("library-albums"));
        assert_eq!(rating_resource_segment(FavoriteKind::Playlist, "pl.1"), Some("playlists"));
        assert_eq!(rating_resource_segment(FavoriteKind::Playlist, "p.1"), Some("library-playlists"));
        assert_eq!(rating_resource_segment(FavoriteKind::Artist, "42"), None);
        assert_eq!(rating_resource_segment(FavoriteKind::Song, ""), None);
    }

    #[test]
    fn rating_urls_target_amp_and_public_hosts() {
        let (amp, public) = rating_urls("songs", "12345").unwrap();
        assert_eq!(amp.as_str(), "https://amp-api.music.apple.com/v1/me/ratings/songs/12345");
        assert_eq!(public.as_str(), "https://api.music.apple.com/v1/me/ratings/songs/12345");
    }

    #[test]
    fn parses_rating_and_personal_rating_payloads() {
        assert_eq!(
            parse_rating_value(br#"{"data":[{"id":"1","type":"ratings","attributes":{"value":-1}}]}"#),
            Some(-1)
        );
        assert_eq!(
            parse_rating_value(br#"{"data":[{"id":"1","type":"ratings","attributes":{"value":1}}]}"#),
            Some(1)
        );
        assert_eq!(parse_rating_value(br#"{"data":[]}"#), None);

        let batch = br#"{
            "data": [
                {"id": "10", "attributes": {"personalRating": -1}},
                {"id": "20", "attributes": {"personalRating": 1}},
                {"id": "30", "attributes": {}},
                {"id": "40", "attributes": {"personalRating": -1}}
            ]
        }"#;
        assert_eq!(collect_disliked_ids(batch), vec!["10", "40"]);
    }

    #[test]
    fn suggest_less_supports_tracks_albums_and_playlists_only() {
        let song = FavoriteTarget::Song(Track {
            id: "123".into(),
            ..Track::default()
        });
        assert!(supports_suggest_less(&song));
        assert_eq!(
            suggest_less_key(&song),
            Some(FavoriteKey { kind: FavoriteKind::Song, id: "123".into() })
        );

        let uploaded = FavoriteTarget::Song(Track {
            id: "i.abc".into(),
            ..Track::default()
        });
        assert!(supports_suggest_less(&uploaded));

        let artist = FavoriteTarget::Collection(Box::new(Collection {
            id: "99".into(),
            kind: "artists".into(),
            ..Collection::default()
        }));
        assert!(!supports_suggest_less(&artist));
        assert_eq!(suggest_less_key(&artist), None);

        let album = FavoriteTarget::Collection(Box::new(Collection {
            id: "l.album1".into(),
            kind: "library-albums".into(),
            ..Collection::default()
        }));
        assert!(supports_suggest_less(&album));
    }
}
