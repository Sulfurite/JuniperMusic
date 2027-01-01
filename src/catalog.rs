use crate::{core::Tokens, i18n::{n_, t}, model::Track};
use reqwest::{Client, Method, Response, StatusCode, Url, header::HeaderValue, redirect};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

mod activity;
mod api;
mod artwork;
mod cloud;
mod devices;
mod favorites;
mod library;
mod lyrics;
mod new_releases;
mod pages;
mod pins;
mod playlists;
mod ratings;
mod recovery;
mod relink;
pub(crate) use relink::Availability;
mod search;
pub(crate) use search::LocalSearch;
mod snapshot;
mod stations;

pub use activity::{
    PlayActivityContext, PlayActivityQueue, PlayActivityRecord, PlayActivityTracker, PlayEndReason,
    PlayModeSnapshot,
};
pub use api::{TokenRefresher, http_client, limited_body};
pub(crate) use api::public_music_url;
pub use artwork::{artwork_identity, artwork_url, private_artwork};
pub use cloud::{SongInfoEdit, SongInfoOverrides, UploadSummary};
pub use devices::{APPLE_MANAGE_DEVICES_URL, AuthorizedDevice, current_pc_device};
pub use pins::{pin_from_collection, pin_from_track, pin_to_collection};
pub use playlists::{MAX_ARTWORK_BYTES, custom_art_file, custom_art_id, custom_art_url, prepare_custom_artwork};
pub use ratings::{suggest_less_key, supports_suggest_less};
use self::{api::*, artwork::*, library::*, snapshot::*};
#[cfg(test)]
use self::{search::*, stations::*};

const ORIGIN: &str = "https://api.music.apple.com";
const MEDIA_CATALOG_HOST: &str = "amp-api.music.apple.com";
const PAGE_LIMIT: usize = 120;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApiError {
    NoSession,
    Network,
    Authorization,
    Unavailable,
    /// `429 Too Many Requests`.
    RateLimited,
    Invalid,
    Region,
    FavoritesPlaylist,
    NotInCatalog,
    PlaylistDuplicate,
    PlaylistReadOnly,
    PlaylistUnconfirmed,
    PlaylistChanged,
    PlaylistUnsupported,
    PinLimitReached,
    ArtworkTooLarge,
    ArtworkInvalid,
}

impl ApiError {
    pub fn message(self) -> &'static str {
        match self {
            Self::NoSession => t("Подключите аккаунт Apple Music в настройках."),
            Self::Network => {
                t("Apple Music недоступен по сети. Проверьте подключение и повторите запрос.")
            }
            Self::Authorization => {
                t("Apple Music отклонил авторизацию. Проверьте подписку и переподключите аккаунт.")
            }
            Self::Unavailable => t("Apple Music не выполнил запрос. Попробуйте ещё раз."),
            Self::RateLimited => {
                t("Apple Music ограничил число запросов. Подождите минуту и попробуйте снова.")
            }
            Self::Invalid => t("Apple Music вернул неожиданный ответ."),
            Self::Region => {
                t("Этот трек недоступен в регионе аккаунта. Apple Music не нашёл эквивалент.")
            }
            Self::FavoritesPlaylist => {
                t("Плейлист «Избранные песни» не найден. Выберите его в медиатеке.")
            }
            Self::NotInCatalog => {
                t("Этого нет в каталоге Apple Music, поэтому его нельзя добавить в избранное.")
            }
            Self::PlaylistDuplicate => t("Одна или несколько песен уже есть в плейлисте."),
            Self::PlaylistReadOnly => t("Этот плейлист нельзя редактировать."),
            Self::PlaylistUnconfirmed => {
                t("Apple Music не подтвердил изменение. Перед повтором проверьте плейлист.")
            }
            Self::PlaylistChanged => t("Плейлист изменился. Обновите его и повторите правку."),
            Self::PlaylistUnsupported => {
                t("Состав этого плейлиста нельзя безопасно изменить в Juniper. Откройте его в Apple Music.")
            }
            Self::PinLimitReached => {
                t("Можно закрепить не более 6 элементов. Открепите один, чтобы добавить новый.")
            }
            Self::ArtworkTooLarge => {
                t("Файл обложки слишком большой (максимум 25 МБ).")
            }
            Self::ArtworkInvalid => {
                t("Не удалось прочитать изображение обложки. Выберите файл JPEG, PNG или WebP.")
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Storefront {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
pub struct ArtistCredit {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Deserialize, Serialize)]
pub struct Collection {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub artist: String,
    pub store: String,
    pub art: Option<String>,
    pub genre: String,
    pub year: String,
    pub explicit: bool,
    pub artist_id: Option<String>,
    #[serde(default)]
    pub artist_credits: Vec<ArtistCredit>,
    pub release_date: String,
    pub copyright: String,
    #[serde(default)]
    pub track_count: Option<u32>,
    #[serde(default)]
    pub editorial_summary: Option<String>,
    pub wide_art: bool,
    /// A photo too small to cover the artist page without blurring.
    #[serde(default)]
    pub small_art: bool,
    #[serde(default)]
    pub portrait_art: Option<String>,
    pub biography: Option<String>,
    pub origin: Option<String>,
    pub born_or_formed: Option<String>,
    pub motion_square: Option<String>,
    pub motion_tall: Option<String>,
    #[serde(default)]
    pub motion_wide: Option<String>,
    /// The artist's own lettering of their name (a transparent PNG wordmark), when Apple has one.
    #[serde(default)]
    pub name_logo: Option<String>,
    pub url: Option<String>,
    /// A live radio broadcast (only on `stations`).
    #[serde(default)]
    pub live: bool,
    /// Apple explicitly grants editing rights for this library playlist.
    #[serde(default)]
    pub can_edit: bool,
    /// Parent playlist folder ID in Apple Music Library, if inside a folder.
    #[serde(default)]
    pub folder_id: Option<String>,
    /// Parent playlist folder display name.
    #[serde(default)]
    pub folder_name: Option<String>,
}

/// A playlist folder in the user's Apple Music Library.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Deserialize, Serialize)]
pub struct PlaylistFolder {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub parent_id: Option<String>,
}

/// What an Apple Music favorite refers to: the `ids[…]` type of `/v1/me/favorites`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FavoriteKind {
    Song,
    Album,
    Artist,
    Playlist,
}

impl FavoriteKind {
    fn of(kind: &str) -> Option<Self> {
        match kind {
            "songs" | "library-songs" => Some(Self::Song),
            "albums" | "library-albums" => Some(Self::Album),
            "artists" | "library-artists" => Some(Self::Artist),
            "playlists" | "library-playlists" => Some(Self::Playlist),
            _ => None,
        }
    }

    fn api(self) -> &'static str {
        match self {
            Self::Song => "songs",
            Self::Album => "albums",
            Self::Artist => "artists",
            Self::Playlist => "playlists",
        }
    }
}

/// One Apple Music favorite. `id` is a catalog id, or the library id of an item whose
/// catalog version Apple Music marks as a favorite.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FavoriteKey {
    pub kind: FavoriteKind,
    pub id: String,
}

impl FavoriteKey {
    pub fn song(track: &Track) -> Option<Self> {
        track.in_catalog().then(|| Self { kind: FavoriteKind::Song, id: track.library_id().to_owned() })
    }

    pub fn collection(item: &Collection) -> Option<Self> {
        let kind = FavoriteKind::of(&item.kind)?;
        (!item.id.is_empty()).then(|| Self { kind, id: item.id.clone() })
    }
}

/// A song or a collection to add to (or remove from) the Apple Music favorites.
#[derive(Clone, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum FavoriteTarget {
    Song(Track),
    Collection(Box<Collection>),
}

impl FavoriteTarget {
    pub fn key(&self) -> Option<FavoriteKey> {
        match self {
            Self::Song(track) => FavoriteKey::song(track),
            Self::Collection(item) => FavoriteKey::collection(item),
        }
    }

    /// Key for adding this item to the Apple Music library (`POST /v1/me/library`).
    /// Artists cannot be added directly to the library.
    pub fn library_key(&self) -> Option<FavoriteKey> {
        self.key().filter(|key| key.kind != FavoriteKind::Artist)
    }
}

/// Songs of the "Favorite Songs" playlist plus the library albums, artists and playlists
/// whose catalog versions are favorites, each with its catalog id.
struct Favorites {
    songs: Vec<Track>,
    collections: Vec<(FavoriteKind, Collection, String)>,
}

impl Favorites {
    fn keys(&self) -> std::collections::HashSet<FavoriteKey> {
        let songs = self.songs.iter().filter_map(FavoriteKey::song);
        let collections = self.collections.iter().flat_map(|(kind, item, catalog)| {
            [item.id.clone(), catalog.clone()].map(|id| FavoriteKey { kind: *kind, id })
        });
        songs.chain(collections).collect()
    }

    fn groups(&self) -> Vec<Group> {
        let mut groups = vec![Group { title: n_("Песни").into(), tracks: self.songs.clone(), collections: Vec::new() }];
        for (kind, title) in [
            (FavoriteKind::Album, n_("Альбомы")),
            (FavoriteKind::Artist, n_("Артисты")),
            (FavoriteKind::Playlist, n_("Плейлисты")),
        ] {
            groups.push(Group {
                title: title.into(),
                tracks: Vec::new(),
                collections: self.collections.iter().filter(|(of, ..)| *of == kind)
                    .map(|(_, item, _)| item.clone()).collect(),
            });
        }
        groups
    }
}

#[derive(Clone, Default, Deserialize, Serialize)]
pub struct Group {
    pub title: String,
    pub tracks: Vec<Track>,
    pub collections: Vec<Collection>,
}

#[derive(Clone, Default, Deserialize, Serialize)]
pub struct Page {
    pub groups: Vec<Group>,
    pub collection: Option<Collection>,
}

impl Page {
    pub fn empty(&self) -> bool {
        self.groups
            .iter()
            .all(|group| group.tracks.is_empty() && group.collections.is_empty())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ArtistSection {
    TopSongs,
    Albums,
    Singles,
    AppearsOn,
    SimilarArtists,
}

impl ArtistSection {
    pub fn title(self) -> &'static str {
        match self {
            Self::TopSongs => n_("Популярные песни"),
            Self::Albums => n_("Альбомы"),
            Self::Singles => n_("Синглы и EP"),
            Self::AppearsOn => n_("Участие в релизах"),
            Self::SimilarArtists => n_("Похожие артисты"),
        }
    }

    fn api_view(self) -> &'static str {
        match self {
            Self::TopSongs => "top-songs",
            Self::Albums => "full-albums",
            Self::Singles => "singles",
            Self::AppearsOn => "appears-on-albums",
            Self::SimilarArtists => "similar-artists",
        }
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub enum ViewQuery {
    Search(String, bool),
    Browse(String),
    LibraryAlbums,
    LibraryPlaylists,
    LibrarySongs,
    LibraryArtists,
    ForYou,
    Recent,
    Favorites(String),
    Collection(Box<Collection>),
    ArtistSection(Box<Collection>, ArtistSection),
    Radio,
}

impl ViewQuery {
    fn cache_name(&self) -> String {
        let key = match self {
            Self::Search(term, library) => serde_json::json!(["search", 3, term, library]),
            Self::Browse(store) => serde_json::json!(["browse", 2, store]),
            Self::LibraryAlbums => serde_json::json!(["library-albums"]),
            Self::LibraryPlaylists => serde_json::json!(["library-playlists"]),
            Self::LibrarySongs => serde_json::json!(["songs"]),
            Self::LibraryArtists => serde_json::json!(["library-artists", 2]),
            Self::ForYou => serde_json::json!(["home", 2]),
            Self::Recent => serde_json::json!(["recent"]),
            Self::Radio => serde_json::json!(["radio", 1]),
            Self::Favorites(playlist) => serde_json::json!(["favorites", playlist]),
            Self::Collection(item) if item.kind == "artist-of-song" => {
                serde_json::json!(["song-artists", item.store, item.id, item.name])
            }
            Self::Collection(item) if matches!(item.kind.as_str(), "albums" | "album-of-song") => {
                serde_json::json!(["album", 2, item.store, item.kind, item.id])
            }
            Self::Collection(item) => return Self::collection_cache_name(&item.store, &item.kind, &item.id),
            Self::ArtistSection(item, section) => {
                serde_json::json!(["artist", item.store, item.id, section.api_view()])
            }
        };
        format!("{:x}.json", Sha256::digest(key.to_string()))
    }

    fn collection_cache_name(store: &str, kind: &str, id: &str) -> String {
        let key = serde_json::json!(["collection", store, kind, id]);
        format!("{:x}.json", Sha256::digest(key.to_string()))
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Envelope {
    data: Vec<Resource>,
    next: Option<String>,
    meta: Option<PageMeta>,
}

#[derive(Deserialize)]
struct PageMeta {
    total: Option<u32>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Resource {
    id: String,
    #[serde(rename = "type")]
    kind: String,
    attributes: Attributes,
    relationships: HashMap<String, Envelope>,
    views: HashMap<String, Envelope>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Attributes {
    name: String,
    default_language_tag: Option<String>,
    supported_language_tags: Vec<String>,
    title: Option<DisplayString>,
    artist_name: String,
    curator_name: String,
    genre_names: Vec<String>,
    release_date: String,
    track_count: Option<u32>,
    content_rating: Option<String>,
    copyright: String,
    url: Option<String>,
    editorial_notes: Option<EditorialNotes>,
    description: Option<EditorialNotes>,
    artist_bio: Option<String>,
    origin: Option<String>,
    born_or_formed: Option<String>,
    editorial_video: Option<EditorialVideo>,
    editorial_artwork: HashMap<String, serde_json::Value>,
    album_name: String,
    track_number: Option<u32>,
    disc_number: Option<u32>,
    isrc: Option<String>,
    duration_in_millis: u64,
    artwork: Option<Artwork>,
    play_params: Option<PlayParameters>,
    can_edit: Option<bool>,
    in_favorites: Option<bool>,
    play_count: Option<u32>,
    date_added: Option<String>,
    is_live: bool,
    station_provider_name: String,
}

impl Attributes {
    fn name_logo(&self) -> Option<String> {
        NAME_LOGO_KEYS.iter().find_map(|key| serde_json::from_value::<Artwork>(self.editorial_artwork.get(*key)?.clone()).ok()?.logo())
    }
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct EditorialVideo {
    motion_detail_square: Option<MotionAsset>,
    #[serde(rename = "motionSquareVideo1x1")]
    motion_square_video: Option<MotionAsset>,
    #[serde(rename = "motionTallVideo3x4")]
    motion_tall_video: Option<MotionAsset>,
    #[serde(alias = "motionArtistFullScreen", alias = "motionDetailWide", alias = "motionArtist16x9")]
    motion_artist_fullscreen: Option<MotionAsset>,
}

#[derive(Deserialize)]
struct MotionAsset {
    video: Option<String>,
}

impl MotionAsset {
    fn manifest(&self) -> Option<String> {
        crate::motion::manifest_url(self.video.as_deref()?).map(|url| url.to_string())
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct EditorialNotes {
    standard: Option<String>,
    short: Option<String>,
    tagline: Option<String>,
}

impl EditorialNotes {
    fn biography(&self) -> Option<String> {
        self.standard.as_deref().and_then(clean_editorial_text)
            .or_else(|| self.short.as_deref().and_then(clean_editorial_text))
    }

    fn summary(&self) -> Option<String> {
        self.short.as_deref().and_then(clean_editorial_text)
            .or_else(|| self.standard.as_deref().and_then(clean_editorial_text))
            .or_else(|| self.tagline.as_deref().and_then(clean_editorial_text))
            .map(|text| text.split_whitespace().collect::<Vec<_>>().join(" "))
    }
}

fn clean_editorial_text(source: &str) -> Option<String> {
    let mut text = String::new();
    let mut in_tag = false;
    for ch in source.chars().take(8192) {
        match ch {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => text.push(ch),
            _ => {}
        }
    }
    (!text.trim().is_empty()).then(|| text.trim().replace("&amp;", "&").replace("&nbsp;", " "))
}

#[derive(Deserialize)]
struct DisplayString {
    #[serde(default, rename = "stringForDisplay")]
    string: String,
}

#[derive(Deserialize)]
struct Artwork {
    url: String,
    width: Option<u32>,
    height: Option<u32>,
}

/// `editorialArtwork` keys that may hold an artist's name lettering, most specific first. The
/// public docs name none of them; these are guesses to be confirmed against a live response.
const NAME_LOGO_KEYS: [&str; 5] = ["artistLogo", "brandLogo", "artistWordmark", "wordmark", "logo"];

/// An artist photo narrower than this is drawn as a round portrait: stretched across the
/// page it was a blurred, blown-up strip.
const SMALL_ART_WIDTH: u32 = 1200;

impl Artwork {
    /// A transparent PNG at most 1200 px wide, with the template filled in.
    fn logo(&self) -> Option<String> {
        let (width, height) = self.width.zip(self.height).filter(|(w, h)| *w > 0 && *h > 0)?;
        let wide = width.min(1200);
        let high = (f64::from(height) * f64::from(wide) / f64::from(width)).round().max(1.0) as u32;
        let raw = self.url.replace("{w}", &wide.to_string()).replace("{h}", &high.to_string())
            .replace("{f}", "png").replace("{c}", "bb");
        artwork_template(&raw)
    }

    fn aspect_ratio(&self) -> Option<f32> {
        let (width, height) = self.width.zip(self.height)?;
        (width > 0 && height > 0).then_some(width as f32 / height as f32)
    }

    fn landscape_portrait(&self) -> Option<String> {
        let ratio = self.aspect_ratio().filter(|ratio| *ratio >= 1.25)?;
        let width = self.width?.min(1200);
        let height = (width as f32 / ratio).round().max(1.0) as u32;
        let raw = self.url.replace("{w}", &width.to_string()).replace("{h}", &height.to_string());
        artwork_template(&raw)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PlayParameters {
    catalog_id: Option<String>,
    global_id: Option<String>,
}

#[derive(Deserialize)]
struct Mapped<T> {
    #[serde(default)]
    results: HashMap<String, T>,
}

#[derive(Deserialize)]
struct Chart {
    name: String,
    data: Vec<Resource>,
}

impl Resource {
    // Keep an unmapped library import visible but unplayable (an empty catalog ID).
    fn song_id(&self) -> Option<&str> {
        match self.kind.as_str() {
            "songs" => Some(&self.id),
            "library-songs" => Some(self.attributes
                .play_params
                .as_ref()
                .and_then(|params| params.catalog_id.as_deref())
                .filter(|id| !id.is_empty())
                .or_else(|| self.relationships.get("catalog")?.data.first().map(|song| song.id.as_str()))
                // An uploaded file plays by its library ID; without play parameters it
                // cannot be streamed at all.
                .or_else(|| self.attributes.play_params.as_ref().map(|_| self.id.as_str()))
                .unwrap_or_default()),
            _ => None,
        }
    }

    fn track(&self, store: &str) -> Option<Track> {
        let id = self.song_id()?;
        let attributes = &self.attributes;
        let catalog = self
            .relationships
            .get("catalog")
            .and_then(|catalog| catalog.data.first());
        let art = attributes
            .artwork
            .as_ref()
            .or_else(|| catalog.and_then(|entry| entry.attributes.artwork.as_ref()));
        Some(Track {
            entry: 0,
            source_row: None,
            original_id: String::new(),
            room_hint: false,
            queued_by_user: false,
            id: id.into(),
            store: store.into(),
            title: attributes.name.clone(),
            artist: attributes.artist_name.clone(),
            artist_ids: self.relationships.get("artists")
                .or_else(|| catalog?.relationships.get("artists"))
                .into_iter().flat_map(|group| &group.data)
                .filter(|artist| artist.kind == "artists" && !artist.id.is_empty())
                .map(|artist| artist.id.clone()).collect(),
            album: attributes.album_name.clone(),
            release_id: self.relationships.get("albums").or_else(|| catalog?.relationships.get("albums"))
                .and_then(|r| r.data.first()).map(|r| r.id.clone()).or_else(|| {
                    let url = attributes.url.as_deref()?.split('?').next()?;
                    let id = url.split_once("/album/")?.1.rsplit('/').next()?;
                    (!id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())).then(|| id.to_owned())
                }).unwrap_or_default(),
            disc_number: attributes.disc_number.or_else(|| catalog?.attributes.disc_number).unwrap_or_default(),
            track_number: attributes.track_number.or_else(|| catalog?.attributes.track_number).unwrap_or_default(),
            isrc: attributes.isrc.clone().or_else(|| catalog?.attributes.isrc.clone()).unwrap_or_default(),
            duration: attributes.duration_in_millis,
            year: attributes.release_date.get(..4).unwrap_or_default().into(),
            release_date: attributes.release_date.clone(),
            genre: attributes.genre_names.first().cloned().unwrap_or_default(),
            explicit: attributes.content_rating.as_deref() == Some("explicit"),
            art: art.and_then(|artwork| artwork_template(&artwork.url)),
            url: attributes
                .url
                .as_deref()
                .or_else(|| catalog.and_then(|resource| resource.attributes.url.as_deref()))
                .and_then(public_music_url),
            date_added: (self.kind == "library-songs").then_some(attributes.date_added.as_deref()).flatten()
                .and_then(|value| time::OffsetDateTime::parse(value, &time::format_description::well_known::Rfc3339).ok())
                .map(|date| date.unix_timestamp()),
            in_favorites: attributes.in_favorites,
            play_count: attributes.play_count,
        })
    }

    fn station(&self, store: &str) -> Option<crate::radio::Station> {
        let attributes = &self.attributes;
        if self.kind != crate::radio::KIND || !crate::radio::Station::valid_id(&self.id) || attributes.name.trim().is_empty() {
            return None;
        }
        Some(crate::radio::Station {
            id: self.id.clone(),
            store: store.into(),
            name: attributes.name.clone(),
            art: attributes.artwork.as_ref().and_then(|artwork| artwork_template(&artwork.url)),
            notes: attributes.editorial_notes.as_ref().and_then(EditorialNotes::summary),
            provider: attributes.station_provider_name.trim().to_owned(),
            live: attributes.is_live,
            url: attributes.url.as_deref().and_then(public_music_url),
        })
    }

    fn collection(&self, store: &str) -> Option<Collection> {
        if self.kind == crate::radio::KIND {
            return self.station(store).map(|station| station.collection());
        }
        match self.kind.as_str() {
            "albums" | "artists" | "library-artists" | "playlists" | "library-albums" | "library-playlists" => {}
            _ => return None,
        }
        let attributes = &self.attributes;
        if self.id.is_empty() || attributes.name.is_empty() {
            return None;
        }
        let is_artist = matches!(self.kind.as_str(), "artists" | "library-artists");
        let catalog_artist = (self.kind == "library-artists").then(|| {
            self.relationships.get("catalog").and_then(|linked| linked.data.iter().find(|artist| artist.kind == "artists"))
        }).flatten();
        let artwork = attributes.artwork.as_ref()
            .or_else(|| catalog_artist.and_then(|artist| artist.attributes.artwork.as_ref()));
        let notes = attributes.editorial_notes.as_ref();
        let artists = self.relationships.get("artists");
        let artist_credits = artists.into_iter().flat_map(|group| &group.data)
            .filter(|artist| artist.kind == "artists" && !artist.id.is_empty() && !artist.attributes.name.trim().is_empty())
            .map(|artist| ArtistCredit { id: artist.id.clone(), name: artist.attributes.name.clone() })
            .collect();
        Some(Collection {
            id: self.id.clone(),
            kind: self.kind.clone(),
            name: attributes.name.clone(),
            artist: if attributes.artist_name.is_empty() {
                attributes.curator_name.clone()
            } else {
                attributes.artist_name.clone()
            },
            store: store.into(),
            genre: attributes.genre_names.first().cloned().unwrap_or_default(),
            year: attributes.release_date.get(..4).unwrap_or_default().into(),
            explicit: attributes.content_rating.as_deref() == Some("explicit"),
            artist_id: artists
                .and_then(|artists| artists.data.first())
                .map(|artist| artist.id.clone())
                .or_else(|| catalog_artist.map(|artist| artist.id.clone())),
            artist_credits,
            release_date: attributes.release_date.clone(),
            copyright: attributes.copyright.clone(),
            track_count: attributes.track_count,
            // The edit dialog uses this text when renaming a playlist. A shortened
            // or reformatted editorial summary would overwrite the user's description.
            editorial_summary: if playlists::editable(self) {
                attributes.description.as_ref().and_then(|notes| notes.standard.clone())
            } else if !is_artist {
                attributes.description.as_ref().and_then(EditorialNotes::summary)
                    .or_else(|| notes.and_then(EditorialNotes::summary))
            } else {
                None
            },
            biography: is_artist.then(|| {
                attributes.artist_bio.as_deref().and_then(clean_editorial_text)
                    .or_else(|| notes.and_then(EditorialNotes::biography))
            }).flatten(),
            origin: attributes.origin.as_deref().and_then(clean_editorial_text),
            born_or_formed: attributes
                .born_or_formed
                .as_deref()
                .and_then(clean_editorial_text),
            url: attributes.url.as_deref().and_then(public_music_url),
            motion_square: attributes
                .editorial_video
                .as_ref()
                .and_then(|video| {
                    video
                        .motion_detail_square
                        .as_ref()
                        .and_then(MotionAsset::manifest)
                        .or_else(|| {
                            video
                                .motion_square_video
                                .as_ref()
                                .and_then(MotionAsset::manifest)
                        })
                }),
            motion_tall: attributes
                .editorial_video
                .as_ref()
                .and_then(|video| video.motion_tall_video.as_ref())
                .and_then(MotionAsset::manifest),
            name_logo: is_artist.then(|| attributes.name_logo()).flatten(),
            motion_wide: attributes.editorial_video.as_ref()
                .and_then(|video| video.motion_artist_fullscreen.as_ref())
                .and_then(MotionAsset::manifest),
            live: false,
            can_edit: playlists::editable(self),
            folder_id: None,
            folder_name: None,
            wide_art: artwork.and_then(Artwork::aspect_ratio)
                .is_some_and(|ratio| ratio >= 1.25),
            small_art: artwork.and_then(|artwork| artwork.width)
                .is_some_and(|width| width < SMALL_ART_WIDTH),
            portrait_art: is_artist.then(|| {
                artwork.and_then(Artwork::landscape_portrait)
            }).flatten(),
            art: artwork.and_then(|artwork| artwork_template(&artwork.url)),
        })
    }
}

impl Group {
    fn resources(title: String, data: Vec<Resource>, store: &str) -> Self {
        Self {
            title,
            tracks: data.iter().filter_map(|item| item.track(store)).collect(),
            collections: data
                .iter()
                .filter_map(|item| item.collection(store))
                .collect(),
        }
    }
}

/// Title of the search group with the one result Apple Music puts first.
pub const TOP_RESULT: &str = n_("Лучший результат");

// Shelf titles the app names itself. Pages keep them in Russian (they are
// compared and cached) and translate them when they are shown.
pub const NEW_RELEASES: &str = n_("Новые релизы ваших артистов");
pub const RECENTLY_PLAYED: &str = n_("Недавно слушали");
pub const EDITORIAL: &str = n_("Выбор редакции Apple Music");
pub const LATEST_RELEASE: &str = n_("Последний релиз");
pub const YOU_MIGHT_LIKE: &str = n_("Вам может понравиться");
/// «Ещё от <artist>»; see `desktop::pages::shelf_title`.
pub const MORE_BY: &str = "Ещё от ";

pub struct Catalog {
    client: Client,
    auth: std::sync::RwLock<AuthHeaders>,
    token_refresh: tokio::sync::Mutex<()>,
    token_refresher: Option<TokenRefresher>,
    rate_limit_until: Mutex<Option<Instant>>,
    get_cache: Mutex<GetCache>,
    retry_base: Duration,
    pub store: String,
    language: Option<String>,
    languages: Vec<String>,
    pages: Mutex<HashMap<ViewQuery, (Instant, Arc<Page>)>>,
    releases: tokio::sync::Mutex<new_releases::Releases>,
    search_index: Arc<Mutex<search::LibraryIndex>>,
    playlist_load: tokio::sync::Mutex<()>,
    // Keep an append or another edit from racing a read/modify/write of a playlist.
    playlist_write: tokio::sync::Mutex<()>,
    library_songs_load: tokio::sync::Mutex<()>,
    library_generation: std::sync::atomic::AtomicU64,
    playlist_generation: std::sync::atomic::AtomicU64,
    library_cache: std::path::PathBuf,
    cache_folder: Option<std::path::PathBuf>,
    favorites: Mutex<Option<(Instant, String, Arc<Favorites>)>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LyricDocuments {
    pub ttml: Option<String>,
    pub ttml_localizations: Option<String>,
}

/// Runs `json` through what turns Apple Music answers into pages, for the stress tests.
#[cfg(test)]
pub(crate) fn parse_any(json: &str) {
    for library in [false, true] {
        if let Ok(response) = serde_json::from_str::<Mapped<Envelope>>(json) {
            let _ = search_groups(response.results, library, "us");
        }
    }
    if let Ok(resource) = serde_json::from_str::<Resource>(json) {
        let _ = (resource.track("us"), resource.collection("us"), resource.track(""));
    }
    if let Ok(envelope) = serde_json::from_str::<Envelope>(json) {
        for resource in &envelope.data {
            let _ = (resource.track("ru"), resource.collection("ru"));
        }
    }
    let _ = (clean_editorial_text(json), artwork_template(json), artwork_url(json, 0), artwork_url(json, u32::MAX));
    let _ = public_music_url(json);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn artist(extra: &str) -> Option<Collection> {
        let json = format!(r#"{{"id":"1","type":"artists","attributes":{{"name":"MORGENSHTERN"{extra}}}}}"#);
        serde_json::from_str::<Resource>(&json).unwrap().collection("us")
    }

    #[test]
    fn artist_name_lettering_is_a_transparent_png_from_editorial_artwork() {
        let logo = r#","editorialArtwork":{"bannerUber":{"url":"https://is1-ssl.mzstatic.com/b/{w}x{h}bb.{f}","width":3000,"height":1000},
            "artistLogo":{"url":"https://is1-ssl.mzstatic.com/l/{w}x{h}{c}.{f}","width":3000,"height":1200}}"#;
        let logo = artist(logo).unwrap().name_logo.unwrap();
        assert_eq!(logo, "https://is1-ssl.mzstatic.com/l/1200x480bb.png");
        assert!(artwork_url(&logo, 1200).is_some());
        for extra in [
            "",
            r#","editorialArtwork":{"bannerUber":{"url":"https://is1-ssl.mzstatic.com/b/{w}x{h}bb.{f}","width":3000,"height":1000}}"#,
            r#","editorialArtwork":{"artistLogo":{"url":"https://evil.test/l.png","width":3000,"height":1200}}"#,
            r#","editorialArtwork":{"artistLogo":"oops"}"#,
        ] {
            let item = artist(extra).expect("the artist still parses");
            assert_eq!(item.name_logo, None, "{extra}");
        }
    }

    #[test]
    fn apple_pagination_cannot_change_the_token_destination() {
        assert_eq!(
            page_url("/v1/me/library/albums?offset=25")
                .unwrap()
                .host_str(),
            Some("api.music.apple.com")
        );
        assert!(page_url("//other.test/v1/stores").is_err());
        assert!(page_url("/v1/../anything").is_err());
    }

    #[test]
    fn artwork_excludes_url_credentials_and_signed_queries() {
        assert!(
            artwork_url("https://is1-ssl.mzstatic.com/a/{w}x{h}bb.jpg", 64)
                .unwrap()
                .path()
                .ends_with("64x64bb.jpg")
        );
        assert!(
            artwork_url(
                "https://is1-ssl.mzstatic.com/a/{w}x{h}SC.FPESS05.jpg?l=en-US",
                64
            )
            .is_some()
        );
        assert!(artwork_url("https://is1-ssl.mzstatic.com/a.jpg?l=en&token=example", 64).is_none());
        assert!(artwork_url("https://is1-ssl.mzstatic.com/a.jpg?token=example", 64).is_none());
        assert!(artwork_url("https://mzstatic.com.other.test/a.png", 64).is_none());
        // An uploaded song's cover: signed, private, and the same file under any signature.
        let first = artwork_url("https://store-1.blobstore.apple.com/a/b?X-Amz-Expires=86399&X-Amz-Signature=1", 64).unwrap();
        let later = artwork_url("https://store-1.blobstore.apple.com/a/b?X-Amz-Signature=2", 64).unwrap();
        assert!(private_artwork(&first));
        assert_eq!(artwork_identity(&first), artwork_identity(&later));
        assert!(artwork_url("http://store-1.blobstore.apple.com/a", 64).is_none());
        assert!(artwork_url("https://blobstore.apple.com.other.test/a", 64).is_none());
    }

    #[test]
    fn search_puts_the_first_supported_top_result_before_songs_and_artists() {
        let response: Mapped<Envelope> = serde_json::from_str(
            r#"{"results":{
                "artists":{"data":[{"id":"2","type":"artists","attributes":{"name":"Дора"}}]},
                "songs":{"data":[{"id":"3","type":"songs","attributes":{"name":"Втюрилась"}}]},
                "music-videos":{"data":[{"id":"4","type":"music-videos","attributes":{"name":"Клип"}}]},
                "topResults":{"data":[
                    {"id":"1","type":"stations","attributes":{"name":"Radio"}},
                    {"id":"2","type":"artists","attributes":{"name":"Дора"}}
                ]}
            }}"#,
        )
        .unwrap();
        let groups = search_groups(response.results, false, "ru");
        let titles = groups.iter().map(|group| group.title.as_str()).collect::<Vec<_>>();
        assert_eq!(titles, [TOP_RESULT, "Песни", "Артисты"], "music videos are not shown");
        assert_eq!(groups[0].collections[0].name, "Дора");
        assert_eq!(groups[1].tracks[0].id, "3");
    }

    #[test]
    fn library_item_uses_catalog_id_and_preserves_local_imports_as_disabled() {
        let resource: Resource = serde_json::from_str(
            r#"{"type":"library-songs","id":"i.1",
            "attributes":{"name":"Song","playParams":{"catalogId":"91"}}}"#,
        )
        .unwrap();
        assert_eq!(resource.track("us").unwrap().id, "91");
        let import: Resource =
            serde_json::from_str(r#"{"type":"library-songs","id":"i.2"}"#).unwrap();
        assert!(!import.track("us").unwrap().playable());
        let upload: Resource =
            serde_json::from_str(r#"{"type":"library-songs","id":"i.vMX3","attributes":{"name":"Own","playParams":{}}}"#).unwrap();
        let upload = upload.track("us").unwrap();
        assert!(upload.playable() && upload.uploaded() && !upload.in_catalog());
    }

    #[test]
    fn recommendation_title_uses_the_api_display_string() {
        let group: Resource = serde_json::from_str(
            r#"{"attributes":{"title":{"stringForDisplay":"Recommended for you"}}}"#,
        )
        .unwrap();
        assert_eq!(
            group.attributes.title.unwrap().string,
            "Recommended for you"
        );
    }

    const LIVE_STATIONS: &str = r#"{"data":[
        {"id":"ra.978194965","type":"stations","href":"/v1/catalog/us/stations/ra.978194965",
         "attributes":{"name":"Apple Music 1","isLive":true,"mediaKind":"audio","stationProviderName":"Apple Music",
           "artwork":{"url":"https://is1-ssl.mzstatic.com/image/thumb/Features/v4/am1/{w}x{h}bb.{f}","width":4320,"height":4320},
           "editorialNotes":{"name":"Apple Music 1","short":"The new music that matters.","tagline":"<b>Live</b> from LA"},
           "playParams":{"id":"ra.978194965","kind":"radioStation","format":"stream","stationHash":"CgkIBRoFlaS40gMQBA"},
           "url":"https://music.apple.com/us/station/apple-music-1/ra.978194965"}},
        {"id":"ra.1498155548","type":"stations",
         "attributes":{"name":"Apple Music Hits","isLive":true,
           "editorialNotes":{"tagline":"Songs you know and love."},
           "url":"https://evil.example/station"}}
    ]}"#;
    const PERSONAL_STATION: &str = r#"{"data":[
        {"id":"ra.u-a7e1c0de","type":"stations",
         "attributes":{"name":"Станция Ивана","isLive":false,
           "artwork":{"url":"https://is1-ssl.mzstatic.com/image/thumb/personal/{w}x{h}bb.jpg"},
           "playParams":{"id":"ra.u-a7e1c0de","kind":"radioStation","format":"tracks"}}}
    ]}"#;
    const RECENT_STATIONS: &str = r#"{"data":[
        {"id":"ra.978194965","type":"stations","attributes":{"name":"Apple Music 1","isLive":true}},
        {"id":"ra.1/../me","type":"stations","attributes":{"name":"Broken"}},
        {"id":"ra.555","type":"stations","attributes":{"name":"  "}},
        {"id":"ra.1460404020","type":"stations","attributes":{"name":"Imagine Dragons Station","isLive":false}},
        {"id":"pl.1","type":"playlists","attributes":{"name":"Not a station"}}
    ]}"#;

    #[test]
    fn radio_page_groups_stations_by_kind_without_duplicates() {
        let parse = |json: &str| serde_json::from_str::<Envelope>(json).unwrap().data;
        let groups = station_groups(parse(LIVE_STATIONS), parse(PERSONAL_STATION), parse(RECENT_STATIONS), "us");
        let titles = groups.iter().map(|group| group.title.as_str()).collect::<Vec<_>>();
        assert_eq!(titles, [crate::radio::LIVE_GROUP, crate::radio::PERSONAL_GROUP, crate::radio::RECENT_GROUP]);

        let live = &groups[0].collections;
        assert_eq!(live.len(), 2);
        let am1 = &live[0];
        assert_eq!((am1.kind.as_str(), am1.id.as_str(), am1.name.as_str()), ("stations", "ra.978194965", "Apple Music 1"));
        assert!(am1.live && live[1].live);
        assert_eq!(am1.store, "us");
        assert_eq!(am1.artist, "Apple Music");
        assert_eq!(am1.editorial_summary.as_deref(), Some("The new music that matters."));
        assert!(am1.art.as_deref().is_some_and(|art| art.contains("{w}x{h}")));
        assert_eq!(am1.url.as_deref(), Some("https://music.apple.com/us/station/apple-music-1/ra.978194965"));
        // The tagline is the fallback description; links outside music.apple.com are dropped.
        assert_eq!(live[1].editorial_summary.as_deref(), Some("Songs you know and love."));
        assert_eq!(live[1].url, None);

        let personal = crate::radio::Station::from_collection(&groups[1].collections[0]).unwrap();
        assert_eq!(personal.id, "ra.u-a7e1c0de");
        assert!(!personal.live);
        assert_eq!(personal.badge(), "Радио");

        // Apple Music 1 is already listed live; invalid ids, blank names and other kinds are skipped.
        let recent = groups[2].collections.iter().map(|item| item.id.as_str()).collect::<Vec<_>>();
        assert_eq!(recent, ["ra.1460404020"]);
    }

    #[test]
    fn search_results_keep_stations_as_playable_cards() {
        let response: Mapped<Envelope> = serde_json::from_str(&format!(
            r#"{{"results":{{"stations":{LIVE_STATIONS},"albums":{{"data":[]}}}}}}"#
        ))
        .unwrap();
        let data = response.results.into_iter().find(|(kind, _)| kind == "stations").unwrap().1.data;
        let group = Group::resources(crate::radio::SEARCH_GROUP.into(), data, "us");
        assert!(group.tracks.is_empty());
        assert_eq!(group.collections.len(), 2);
        assert!(group.collections.iter().all(|item| item.kind == crate::radio::KIND && item.live));
    }

    #[test]
    fn cached_pages_without_the_live_flag_still_load() {
        let page: Page = serde_json::from_str(
            r#"{"groups":[{"title":"Альбомы","tracks":[],"collections":[{"id":"1","kind":"albums","name":"A",
            "artist":"B","store":"us","art":null,"genre":"","year":"","explicit":false,"artist_id":null,
            "release_date":"","copyright":"","wide_art":false,"biography":null,"origin":null,
            "born_or_formed":null,"motion_square":null,"motion_tall":null,"url":null}]}],"collection":null}"#,
        )
        .unwrap();
        assert!(!page.groups[0].collections[0].live);
        assert!(!page.groups[0].collections[0].can_edit);
    }

    #[tokio::test]
    #[ignore = "requires a connected Apple Music account"]
    async fn live_catalog() {
        use crate::{
            core::Core,
            model::{Settings, settings_path},
        };
        let profile = std::env::var_os("JUNIPER_PROBE_PROFILE").map(std::path::PathBuf::from);
        let mut settings = Settings::load(profile.as_deref().unwrap_or(&settings_path()));
        if let Some(profile) = profile.and_then(|path| path.canonicalize().ok())
            && let Some(directory) = profile.parent()
            && settings.core.exe.is_empty()
        {
            settings.core.exe = directory.join("native-core/amcore-juniper.exe").display().to_string();
        }
        let paths = crate::core::ResolvedPaths::discover(&settings.core);
        let guard = crate::session::lock(&paths.session).expect("exclusive media session");
        let mut core = Core::open(&settings.core).expect("Native Core");
        core.session_guard = Some(guard);
        let result = async {
            let tokens = core.rpc.call("session", None).await.expect("saved session");
            let catalog = Arc::new(Catalog::open(http_client()?, tokens).await?);
            let artists = catalog.page(ViewQuery::LibraryArtists).await?;
            let artists = artists.groups.iter().flat_map(|group| &group.collections).collect::<Vec<_>>();
            if let Some(artist) = artists.first() {
                let detail = catalog.page(ViewQuery::Collection(Box::new((*artist).clone()))).await?;
                println!("Library artists: {}, first artist albums: {}", artists.len(),
                    detail.groups.iter().map(|group| group.collections.len()).sum::<usize>());
            }
            for (path, extend) in [
                ("songs", false),
                ("songs", true),
                ("recently-added", false),
            ] {
                let mut params = vec![("limit", "100")];
                if extend { params.push(("extend", "dateAdded")); }
                match catalog.get::<Envelope>(&["me", "library", path], &params).await {
                    Ok(page) => println!("{path}, extend={extend}: {} of {} resources have dateAdded",
                        page.data.iter().filter(|resource| resource.attributes.date_added.is_some()).count(), page.data.len()),
                    Err(error) => println!("{path}, extend={extend}: {error:?}"),
                }
            }
            let dora = catalog.page(ViewQuery::Search("дора".into(), false)).await?;
            if let Some(artist) = dora.groups.iter().flat_map(|group| &group.collections)
                .find(|item| item.kind == "artists" && item.name.eq_ignore_ascii_case("дора")) {
                let detail = catalog.page(ViewQuery::Collection(Box::new(artist.clone()))).await?;
                if let Some(item) = &detail.collection {
                    println!("Dora motion assets: wide={}, square={}, tall={}", item.motion_wide.is_some(), item.motion_square.is_some(), item.motion_tall.is_some());
                }
            }
            let home = catalog.page(ViewQuery::ForYou).await?;
            assert!(!home.empty(), "home");
            let found = catalog
                .page(ViewQuery::Search("Vremya & Steklo".into(), false))
                .await?;
            let artist = found
                .groups
                .iter()
                .flat_map(|group| &group.collections)
                .find(|entry| entry.kind == "artists")
                .cloned()
                .expect("artist search");
            let artist_page = catalog
                .page(ViewQuery::Collection(Box::new(artist)))
                .await?;
            assert!(
                artist_page
                    .groups
                    .iter()
                    .any(|group| !group.tracks.is_empty()),
                "artist top songs"
            );
            let album = artist_page
                .groups
                .iter()
                .flat_map(|group| &group.collections)
                .find(|entry| entry.kind == "albums")
                .cloned()
                .expect("artist albums");
            let album_page = catalog.page(ViewQuery::Collection(Box::new(album))).await?;
            assert!(
                album_page
                    .groups
                    .iter()
                    .any(|group| !group.tracks.is_empty()),
                "album tracks"
            );
            let jp = catalog.page(ViewQuery::Browse("jp".into())).await?;
            let us = catalog.page(ViewQuery::Browse("us".into())).await?;
            assert!(!jp.empty() && !us.empty(), "regional charts");
            let library = catalog.page(ViewQuery::LibraryAlbums).await?;
            assert!(!library.empty(), "library");
            let songs = catalog.library_songs().await?;
            let track = songs.groups.iter().flat_map(|group| &group.tracks)
                .find(|track| track.playable()).expect("playable library song");
            assert!(Arc::ptr_eq(&songs, &catalog.cached_page(&ViewQuery::LibrarySongs).await.expect("cached songs")));
            let from_song = Collection {
                id: track.id.clone(), kind: "artist-of-song".into(), store: track.store.clone(),
                name: track.artist.clone(), artist: String::new(), art: None, genre: String::new(),
                year: String::new(), explicit: false, artist_id: None, artist_credits: Vec::new(), release_date: String::new(),
                copyright: String::new(), track_count: None, editorial_summary: None, wide_art: false, small_art: false,
                portrait_art: None, biography: None, origin: None, born_or_formed: None, url: None,
                motion_square: None, motion_tall: None, motion_wide: None, name_logo: None, live: false, can_edit: false,
                folder_id: None, folder_name: None,
            };
            let artist_from_song = catalog.page(ViewQuery::Collection(Box::new(from_song))).await?;
            assert!(artist_from_song.collection.as_ref().is_some_and(|entry|
                matches!(entry.kind.as_str(), "artists" | "artist-of-song")));
            let favorites = catalog
                .page(ViewQuery::Favorites(settings.favorites_playlist.clone()))
                .await?;
            assert!(!favorites.empty(), "favorites");
            assert!(
                Arc::ptr_eq(&home, &catalog.cached_page(&ViewQuery::ForYou).await.expect("cached home")),
                "page cache"
            );
            println!("home, search, artist, album, charts, library songs, track artist, favorites, cache: OK");
            Ok::<(), ApiError>(())
        }
        .await;
        core.shutdown().await;
        result.expect("live catalog");
    }

    #[test]
    fn editorial_video_reads_square_motion_video_fallback() {
        let resource: Resource = serde_json::from_value(serde_json::json!({
            "id": "123",
            "type": "albums",
            "attributes": {
                "name": "Motion Album",
                "artistName": "Artist",
                "editorialVideo": {
                    "motionSquareVideo1x1": {
                        "video": "https://mvod.itunes.apple.com/itunes-assets/HLSVideo/v4/1/2/3/master.m3u8"
                    }
                }
            }
        }))
        .unwrap();
        let collection = resource.collection("us").unwrap();
        assert_eq!(
            collection.motion_square.as_deref(),
            Some("https://mvod.itunes.apple.com/itunes-assets/HLSVideo/v4/1/2/3/master.m3u8")
        );
    }
}
