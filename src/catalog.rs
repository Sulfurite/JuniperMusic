use crate::{core::Tokens, i18n::{n_, t}, model::Track};
use reqwest::{Client, Method, Response, StatusCode, Url, header::HeaderValue, redirect};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const ORIGIN: &str = "https://api.music.apple.com";
const MEDIA_CATALOG_HOST: &str = "amp-api.music.apple.com";
const PAGE_LIMIT: usize = 120;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApiError {
    NoSession,
    Network,
    Authorization,
    Unavailable,
    Invalid,
    Region,
    FavoritesPlaylist,
    NotInCatalog,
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
            Self::Unavailable => {
                t("Сервис Apple Music временно недоступен или ограничил число запросов.")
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

#[derive(Clone, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
pub struct Collection {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub artist: String,
    pub store: String,
    pub art: Option<String>,
    #[serde(default)]
    pub mosaic: Vec<String>,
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
    #[serde(default)]
    pub preview_url: Option<String>,
    pub url: Option<String>,
    /// A live radio broadcast (only on `stations`).
    #[serde(default)]
    pub live: bool,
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
        track.playable().then(|| Self { kind: FavoriteKind::Song, id: track.id.clone() })
    }

    pub fn collection(item: &Collection) -> Option<Self> {
        let kind = FavoriteKind::of(&item.kind)?;
        (!item.id.is_empty()).then(|| Self { kind, id: item.id.clone() })
    }
}

/// A song or a collection to add to (or remove from) the Apple Music favorites.
#[derive(Clone, PartialEq)]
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
    MusicVideos,
    AppearsOn,
    SimilarArtists,
}

impl ArtistSection {
    pub fn title(self) -> &'static str {
        match self {
            Self::TopSongs => n_("Популярные песни"),
            Self::Albums => n_("Альбомы"),
            Self::Singles => n_("Синглы и EP"),
            Self::MusicVideos => n_("Видеоклипы"),
            Self::AppearsOn => n_("Участие в релизах"),
            Self::SimilarArtists => n_("Похожие артисты"),
        }
    }

    fn api_view(self) -> &'static str {
        match self {
            Self::TopSongs => "top-songs",
            Self::Albums => "full-albums",
            Self::Singles => "singles",
            Self::MusicVideos => "top-music-videos",
            Self::AppearsOn => "appears-on-albums",
            Self::SimilarArtists => "similar-artists",
        }
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub enum ViewQuery {
    Search(String, bool),
    Browse(String),
    Library,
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
            Self::Library => serde_json::json!(["library"]),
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
            Self::Collection(item) => {
                serde_json::json!(["collection", item.store, item.kind, item.id])
            }
            Self::ArtistSection(item, section) => {
                serde_json::json!(["artist", item.store, item.id, section.api_view()])
            }
        };
        format!("{:x}.json", Sha256::digest(key.to_string()))
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Envelope {
    data: Vec<Resource>,
    next: Option<String>,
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
    duration_in_millis: u64,
    artwork: Option<Artwork>,
    play_params: Option<PlayParameters>,
    can_edit: Option<bool>,
    in_favorites: Option<bool>,
    play_count: Option<u32>,
    date_added: Option<String>,
    previews: Vec<VideoPreview>,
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
    #[serde(rename = "motionTallVideo3x4")]
    motion_tall_video: Option<MotionAsset>,
    #[serde(alias = "motionArtistFullScreen", alias = "motionDetailWide", alias = "motionArtist16x9")]
    motion_artist_fullscreen: Option<MotionAsset>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct VideoPreview {
    url: Option<String>,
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
        (width > 0 && height > 0).then(|| width as f32 / height as f32)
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
    fn track(&self, store: &str) -> Option<Track> {
        let attributes = &self.attributes;
        let catalog = self
            .relationships
            .get("catalog")
            .and_then(|catalog| catalog.data.first());
        let id = match self.kind.as_str() {
            "songs" => self.id.as_str(),
            "library-songs" => attributes
                .play_params
                .as_ref()
                .and_then(|params| params.catalog_id.as_deref())
                .or_else(|| catalog.map(|entry| entry.id.as_str()))
                .unwrap_or_default(),
            _ => return None,
        };
        let art = attributes
            .artwork
            .as_ref()
            .or_else(|| catalog.and_then(|entry| entry.attributes.artwork.as_ref()));
        Some(Track {
            id: id.into(),
            store: store.into(),
            title: attributes.name.clone(),
            artist: attributes.artist_name.clone(),
            album: attributes.album_name.clone(),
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
            "albums" | "artists" | "library-artists" | "playlists" | "library-albums" | "library-playlists"
            | "music-videos" => {}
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
            editorial_summary: (!is_artist).then(|| {
                attributes.description.as_ref().and_then(EditorialNotes::summary)
                    .or_else(|| notes.and_then(EditorialNotes::summary))
            }).flatten(),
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
                .and_then(|video| video.motion_detail_square.as_ref())
                .and_then(MotionAsset::manifest),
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
            preview_url: (self.kind == "music-videos").then(|| {
                attributes.previews.iter().filter_map(|item| item.url.as_deref()).find_map(video_preview_url)
            }).flatten(),
            wide_art: artwork.and_then(Artwork::aspect_ratio)
                .is_some_and(|ratio| ratio >= 1.25),
            portrait_art: is_artist.then(|| {
                artwork.and_then(Artwork::landscape_portrait)
            }).flatten(),
            art: artwork.and_then(|artwork| artwork_template(&artwork.url)),
            mosaic: Vec::new(),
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
pub const RECENTLY_PLAYED: &str = n_("Недавно слушали");
pub const EDITORIAL: &str = n_("Выбор редакции Apple Music");
pub const LATEST_RELEASE: &str = n_("Последний релиз");
pub const YOU_MIGHT_LIKE: &str = n_("Вам может понравиться");
/// «Ещё от <artist>»; see `desktop::pages::shelf_title`.
pub const MORE_BY: &str = "Ещё от ";

fn search_kinds(library: bool) -> &'static [(&'static str, &'static str)] {
    const LIBRARY: &[(&str, &str)] = &[
        ("library-songs", n_("Песни")),
        ("library-artists", n_("Артисты")),
        ("library-albums", n_("Альбомы")),
        ("library-playlists", n_("Плейлисты")),
    ];
    const CATALOG: &[(&str, &str)] = &[
        ("songs", n_("Песни")),
        ("artists", n_("Артисты")),
        ("albums", n_("Альбомы")),
        ("playlists", n_("Плейлисты")),
        ("music-videos", n_("Видеоклипы")),
        (crate::radio::KIND, crate::radio::SEARCH_GROUP),
    ];
    if library { LIBRARY } else { CATALOG }
}

fn search_groups(mut results: HashMap<String, Envelope>, library: bool, store: &str) -> Vec<Group> {
    let top = results
        .remove("topResults")
        .into_iter()
        .flat_map(|top| top.data)
        .map(|item| Group::resources(TOP_RESULT.into(), vec![item], store))
        .find(|group| !group.tracks.is_empty() || !group.collections.is_empty());
    let kinds = search_kinds(library).iter().filter_map(|(kind, title)| {
        results.remove(*kind).map(|group| Group::resources((*title).into(), group.data, store))
    });
    top.into_iter().chain(kinds).collect()
}

pub struct Catalog {
    client: Client,
    developer: HeaderValue,
    user: HeaderValue,
    pub store: String,
    language: Option<String>,
    languages: Vec<String>,
    pages: Mutex<HashMap<ViewQuery, (Instant, Arc<Page>)>>,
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

impl Catalog {
    pub(crate) async fn lyric_document(&self, track: &Track, syllable_timing: bool) -> Option<LyricDocuments> {
        #[derive(Deserialize)]
        struct LyricResource { attributes: LyricDocuments }
        #[derive(Deserialize)]
        struct LyricEnvelope { data: Vec<LyricResource> }

        if !track.playable() { return None; }
        let store = if valid_store(&track.store) { &track.store } else { &self.store };
        let relationship = if syllable_timing { "syllable-lyrics" } else { "lyrics" };
        let mut url = endpoint(&["catalog", store, "songs", &track.id, relationship]).ok()?;
        url.set_host(Some(MEDIA_CATALOG_HOST)).ok()?;
        let mut query = vec![("extend", "ttmlLocalizations")];
        if store == &self.store
            && let Some(language) = self.languages.iter().find(|code| code.split('-').next() == Some("ru"))
        {
            query.push(("l", language));
        }
        let response = self.request(Method::GET, url, &query).await.ok()?;
        let data: LyricEnvelope = decode(response).await.ok()?;
        data.data.into_iter().map(|resource| resource.attributes)
            .find(|documents| documents.ttml.is_some() || documents.ttml_localizations.is_some())
    }

    pub async fn open(client: Client, tokens: Tokens) -> Result<Self, ApiError> {
        if tokens.developer_token.is_empty() || tokens.media_user_token.is_empty() {
            return Err(ApiError::NoSession);
        }
        let mut developer = HeaderValue::from_str(&format!("Bearer {}", tokens.developer_token))
            .map_err(|_| ApiError::Authorization)?;
        let mut user =
            HeaderValue::from_str(&tokens.media_user_token).map_err(|_| ApiError::Authorization)?;
        developer.set_sensitive(true);
        user.set_sensitive(true);
        let account = format!("{:x}", Sha256::digest(tokens.media_user_token.as_bytes()));
        let library_cache = crate::model::app_data()
            .join("library-cache")
            .join(format!("{account}.json"));
        let cache_folder = crate::model::app_data().join("page-cache").join(account);
        let cache_folder = crate::session::protect(&cache_folder)
            .await
            .is_ok()
            .then_some(cache_folder);
        let mut catalog = Self {
            client,
            developer,
            user,
            store: String::new(),
            language: None,
            languages: Vec::new(),
            pages: Mutex::default(),
            library_cache,
            cache_folder,
            favorites: Mutex::default(),
        };
        let stores: Envelope = catalog.get(&["me", "storefront"], &[]).await?;
        let storefront = stores.data.into_iter().find(|store| valid_store(&store.id))
            .ok_or(ApiError::Invalid)?;
        catalog.store = storefront.id;
        catalog.language = storefront.attributes.default_language_tag;
        catalog.languages = storefront.attributes.supported_language_tags;
        Ok(catalog)
    }

    pub(crate) async fn lyric_aliases(&self, track: &Track) -> Vec<Track> {
        if !track.playable() {
            return Vec::new();
        }
        let store = if valid_store(&track.store) { track.store.as_str() } else { &self.store };
        let lookup = if store == self.store {
            None
        } else {
            self.get::<Envelope>(&["storefronts", store], &[]).await.ok()
                .and_then(|response| response.data.into_iter().next())
        };
        let (default, languages) = if let Some(storefront) = lookup.as_ref() {
            (&storefront.attributes.default_language_tag, &storefront.attributes.supported_language_tags)
        } else {
            (&self.language, &self.languages)
        };
        let mut languages = languages.iter().filter(|language| Some(*language) != default.as_ref()).collect::<Vec<_>>();
        let has_cyrillic = track.title.chars().chain(track.artist.chars()).any(|ch| ('\u{0400}'..='\u{04ff}').contains(&ch));
        languages.sort_by_key(|tag| {
            let primary = tag.split('-').next().unwrap_or("");
            match primary {
                "ru" | "uk" if has_cyrillic => 0,
                "en" => 1,
                _ => 2,
            }
        });
        let fetch = async |locale: Option<&&String>| {
            let locale = locale?;
            let response: Envelope = self.get(&["catalog", store, "songs", &track.id], &[("l", locale)]).await.ok()?;
            let alias = response.data.iter().find(|item| item.id == track.id)?.track(store)?;
            (!alias.title.is_empty() && !alias.artist.is_empty()
                && (alias.title != track.title || alias.artist != track.artist || alias.album != track.album)).then_some(alias)
        };
        let (first, second) = tokio::join!(fetch(languages.first()), fetch(languages.get(1)));
        first.into_iter().chain(second).collect()
    }

    pub async fn storefronts(&self) -> Result<Vec<Storefront>, ApiError> {
        let mut stores: Vec<_> = self
            .paged(&["storefronts"], &[("limit", "100")])
            .await?
            .into_iter()
            .filter(|entry| valid_store(&entry.id))
            .map(|entry| Storefront {
                id: entry.id,
                name: entry.attributes.name,
            })
            .collect();
        stores.sort_by(|left, right| left.name.cmp(&right.name));
        Ok(stores)
    }

    pub async fn cached_page(&self, query: &ViewQuery) -> Option<Arc<Page>> {
        if let Some((_, page)) = self.pages.lock().unwrap().get(query) {
            return Some(page.clone());
        }
        let file = self
            .cache_folder
            .as_ref()
            .map(|folder| folder.join(query.cache_name()));
        let old_songs = (query == &ViewQuery::LibrarySongs).then(|| self.library_cache.clone());
        let page = tokio::task::spawn_blocking(move || {
            if let Some(file) = file
                && let Some(page) = read_snapshot::<Page>(&file)
            {
                return Some(Arc::new(page));
            }
            let tracks = read_snapshot(&old_songs?)?;
            Some(library_song_page(tracks))
        })
        .await
        .ok()
        .flatten()?;
        self.remember(query.clone(), page.clone());
        Some(page)
    }

    fn remember(&self, query: ViewQuery, page: Arc<Page>) {
        let mut pages = self.pages.lock().unwrap();
        if pages.len() >= 32
            && !pages.contains_key(&query)
            && let Some(oldest) = pages
                .iter()
                .min_by_key(|(_, (created, _))| *created)
                .map(|(key, _)| key.clone())
        {
            pages.remove(&oldest);
        }
        pages.insert(query, (Instant::now(), page));
    }

    fn publish_page(&self, query: ViewQuery, page: Arc<Page>) -> Arc<Page> {
        if let Some(folder) = &self.cache_folder {
            let path = folder.join(query.cache_name());
            let snapshot = page.clone();
            tokio::task::spawn_blocking(move || {
                let _ = save_snapshot(&path, &snapshot);
            });
        }
        self.remember(query, page.clone());
        page
    }

    pub async fn page(&self, query: ViewQuery) -> Result<Arc<Page>, ApiError> {
        let mut collection = None;
        let mut groups = match query.clone() {
            ViewQuery::Search(term, library) => self.search(&term, library).await?,
            ViewQuery::Browse(region) => self.browse(&region).await?,
            ViewQuery::ForYou => self.home().await?,
            ViewQuery::Recent => vec![Group::resources(
                RECENTLY_PLAYED.into(),
                self.paged(&["me", "recent", "played"], &[("limit", "10")])
                    .await?,
                &self.store,
            )],
            ViewQuery::Library => self.library().await?,
            ViewQuery::Radio => self.radio().await?,
            ViewQuery::LibrarySongs => return self.library_songs().await,
            ViewQuery::LibraryArtists => {
                let path = ["me", "library", "artists"];
                let data = match self.paged(&path, &[("limit", "100"), ("include", "catalog")]).await {
                    Ok(data) => data,
                    Err(ApiError::Unavailable | ApiError::Invalid) => self.paged(&path, &[("limit", "100")]).await?,
                    Err(error) => return Err(error),
                };
                let received = !data.is_empty();
                let group = Group::resources(n_("Исполнители").into(), data, &self.store);
                if received && group.collections.is_empty() {
                    return Err(ApiError::Invalid);
                }
                vec![group]
            }
            ViewQuery::Favorites(playlist) => self.favorites(&playlist).await?.groups(),
            ViewQuery::Collection(item) => {
                let (detail, groups) = self.collection(&item).await?;
                collection = Some(detail);
                groups
            }
            ViewQuery::ArtistSection(artist, section) => {
                let tracks = self
                    .paged(
                        &[
                            "catalog",
                            &artist.store,
                            "artists",
                            &artist.id,
                            "view",
                            section.api_view(),
                        ],
                        &[],
                    )
                    .await?;
                vec![Group::resources(
                    section.title().into(),
                    tracks,
                    &artist.store,
                )]
            }
        };
        if matches!(query, ViewQuery::Library | ViewQuery::LibraryArtists)
            && let Some(previous) = self.cached_page(&query).await
        {
            let previous: HashMap<_, _> = previous.groups.iter().flat_map(|group| &group.collections)
                .map(|item| ((item.kind.as_str(), item.id.as_str()), item)).collect();
            for item in groups.iter_mut().flat_map(|group| &mut group.collections) {
                if item.art.is_none() && let Some(saved) = previous.get(&(item.kind.as_str(), item.id.as_str())) {
                    item.art = saved.art.clone();
                    item.mosaic.clone_from(&saved.mosaic);
                    item.artist_id = item.artist_id.take().or_else(|| saved.artist_id.clone());
                }
            }
        }
        Ok(self.publish_page(query, Arc::new(Page { groups, collection })))
    }

    #[cfg(feature = "dioxus-app")]
    pub async fn fill_library_artwork(
        self: &Arc<Self>, query: ViewQuery, page: &Arc<Page>,
    ) -> Option<Arc<Page>> {
        if !matches!(query, ViewQuery::Library | ViewQuery::LibraryArtists) { return None; }
        let mut updated = page.as_ref().clone();
        let pending: Vec<_> = page.groups.iter().enumerate()
            .flat_map(|(group, data)| data.collections.iter().enumerate().map(move |(index, item)| (group, index, item)))
            .filter(|(_, _, item)| item.art.is_none() && matches!(item.kind.as_str(), "library-artists" | "library-playlists"))
            .map(|(group, index, item)| (group, index, item.clone()))
            .collect();
        let mut pending = pending.into_iter();
        let mut jobs = tokio::task::JoinSet::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(12);
        let mut changed = false;
        loop {
            while jobs.len() < 6 {
                let Some((group, index, item)) = pending.next() else { break };
                let catalog = Arc::clone(self);
                jobs.spawn(async move {
                    let result = if item.kind == "library-artists" {
                        catalog.library_portrait(&item).await.map(|art| (Some(art), Vec::new()))
                    } else {
                        catalog.playlist_mosaic(&item.id).await.map(|images| (None, images))
                    };
                    (group, index, result)
                });
            }
            let Ok(Some(result)) = tokio::time::timeout_at(deadline, jobs.join_next()).await else { break };
            if let Ok((group, index, Some((art, mosaic)))) = result {
                let entry = &mut updated.groups[group].collections[index];
                if entry.art != art || entry.mosaic != mosaic {
                    entry.art = art;
                    entry.mosaic = mosaic;
                    changed = true;
                }
            }
        }
        if !changed { return None; }
        let updated = Arc::new(updated);
        {
            let mut pages = self.pages.lock().unwrap();
            let (_, current) = pages.get_mut(&query)?;
            if !Arc::ptr_eq(current, page) { return None; }
            *current = updated.clone();
        }
        if let Some(folder) = &self.cache_folder {
            let path = folder.join(query.cache_name());
            let snapshot = updated.clone();
            tokio::task::spawn_blocking(move || { let _ = save_snapshot(&path, &snapshot); });
        }
        Some(updated)
    }

    #[cfg(feature = "dioxus-app")]
    async fn library_portrait(&self, item: &Collection) -> Option<String> {
        if let Some(id) = &item.artist_id {
            let page: Envelope = self.get(&["catalog", &self.store, "artists", id], &[]).await.ok()?;
            return page.data.first()?.attributes.artwork.as_ref().and_then(|art| artwork_template(&art.url));
        }
        let page: Mapped<Envelope> = self.get(&["catalog", &self.store, "search"],
            &[("term", &item.name), ("types", "artists"), ("limit", "8")]).await.ok()?;
        let mut matches = page.results.get("artists")?.data.iter()
            .filter(|artist| artist.attributes.name.trim().to_lowercase() == item.name.trim().to_lowercase());
        let artist = matches.next()?;
        if matches.next().is_some() { return None; }
        artist.attributes.artwork.as_ref().and_then(|art| artwork_template(&art.url))
    }

    #[cfg(feature = "dioxus-app")]
    async fn playlist_mosaic(&self, id: &str) -> Option<Vec<String>> {
        let tracks: Envelope = self.get(&["me", "library", "playlists", id, "tracks"], &[("limit", "12")]).await.ok()?;
        let mut images = Vec::new();
        for art in tracks.data.iter().filter_map(|item| item.track(&self.store)?.art) {
            if !images.contains(&art) {
                images.push(art);
                if images.len() == 4 { break; }
            }
        }
        if images.len() < 4 { images.truncate(1); }
        Some(images)
    }

    async fn search(&self, term: &str, library: bool) -> Result<Vec<Group>, ApiError> {
        let catalog = ["catalog", self.store.as_str(), "search"];
        let kinds = search_kinds(library).iter().map(|(kind, _)| *kind).collect::<Vec<_>>().join(",");
        let query = [("term", term), ("types", kinds.as_str()), ("limit", "25"), ("with", "topResults")];
        let response: Mapped<Envelope> = if library {
            self.get(&["me", "library", "search"], &query[..3]).await?
        } else {
            self.get(&catalog, &query).await?
        };
        Ok(search_groups(response.results, library, &self.store))
    }

    /// Live broadcasts, the listener's personal station and recently played stations.
    async fn radio(&self) -> Result<Vec<Group>, ApiError> {
        let path = ["catalog", self.store.as_str(), "stations"];
        let (live, personal, recent) = tokio::join!(
            self.get::<Envelope>(&path, &[("filter[featured]", "apple-music-live-radio")]),
            self.get::<Envelope>(&path, &[("filter[identity]", "personal")]),
            self.get::<Envelope>(&["me", "recent", "radio-stations"], &[("limit", "20")]),
        );
        if let (Err(error), Err(_), Err(_)) = (&live, &personal, &recent) {
            return Err(*error);
        }
        let data = |result: Result<Envelope, ApiError>| result.map_or_else(|_| Vec::new(), |page| page.data);
        Ok(station_groups(data(live), data(personal), data(recent), &self.store))
    }

    async fn browse(&self, region: &str) -> Result<Vec<Group>, ApiError> {
        let region = if region.is_empty() {
            &self.store
        } else {
            region
        };
        if !valid_store(region) {
            return Err(ApiError::Invalid);
        }
        let chart_path = ["catalog", region, "charts"];
        let charts = self.get::<Mapped<Vec<Chart>>>(
                &chart_path,
                &[("types", "songs,albums,playlists"), ("limit", "20")],
            );
        let (charts, editorial) = tokio::join!(charts, self.editorial(region));
        let mut groups = Vec::new();
        if !editorial.is_empty() {
            groups.push(Group { title: EDITORIAL.into(), tracks: Vec::new(), collections: editorial });
        }
        let mut charts = match charts {
            Ok(charts) => charts,
            Err(error) if groups.is_empty() => return Err(error),
            Err(_) => return Ok(groups),
        };
        for kind in ["playlists", "songs", "albums"] {
            for chart in charts.results.remove(kind).unwrap_or_default() {
                groups.push(Group::resources(chart.name, chart.data, region));
            }
        }
        Ok(groups)
    }

    async fn editorial(&self, store: &str) -> Vec<Collection> {
        let feed = async {
            let response = self.client.get(format!("https://music.apple.com/{store}/new"))
                .send().await.ok()?.error_for_status().ok()?;
            let body = limited_body(response, 4 * 1024 * 1024).await.ok()?;
            String::from_utf8(body).ok()
        };
        let Ok(Some(html)) = tokio::time::timeout(Duration::from_secs(5), feed).await else {
            return Vec::new();
        };
        let mut entries = Vec::new();
        for field in html.split("href=\"").skip(1) {
            let Some(href) = field.split('"').next().and_then(public_music_url) else { continue };
            let Ok(url) = Url::parse(&href) else { continue };
            let Some(mut parts) = url.path_segments() else { continue };
            if parts.next() != Some(store) { continue; }
            let kind = match parts.next() { Some("album") => "albums", Some("playlist") => "playlists", _ => continue };
            let Some(id) = parts.next_back().filter(|id| id.len() <= 80 && !id.is_empty() &&
                id.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-'))) else { continue };
            let entry = (kind, id.to_owned());
            if !entries.contains(&entry) {
                entries.push(entry);
                if entries.len() == 12 { break; }
            }
        }
        let fetch = |kind| {
            let ids = entries.iter().filter(|(entry, _)| *entry == kind)
                .map(|(_, id)| id.as_str()).collect::<Vec<_>>().join(",");
            async move {
                if ids.is_empty() { return Vec::new(); }
                self.get::<Envelope>(&["catalog", store, kind], &[("ids", &ids)])
                    .await.map_or_else(|_| Vec::new(), |page| page.data)
            }
        };
        let (albums, playlists) = tokio::join!(fetch("albums"), fetch("playlists"));
        let mut collections: HashMap<_, _> = albums.into_iter().chain(playlists)
            .filter_map(|item| item.collection(store).map(|collection| ((item.kind, item.id), collection)))
            .collect();
        entries.into_iter().filter_map(|(kind, id)| collections.remove(&(kind.to_owned(), id))).collect()
    }

    #[cfg(feature = "dioxus-app")]
    pub async fn wave_tracks(
        &self, mode: crate::model::WaveMode, seed: &Track, recent: &[String],
    ) -> Result<Vec<Track>, ApiError> {
        use crate::model::WaveMode;
        use rand::seq::SliceRandom;
        let library = async {
            if let Some(page) = self.cached_page(&ViewQuery::LibrarySongs).await {
                Ok(page)
            } else {
                self.library_songs().await
            }
        };
        let mut tracks = if mode == WaveMode::Library {
            library.await?.groups.iter().flat_map(|group| &group.tracks).cloned().collect::<Vec<_>>()
        } else {
            let query = ["catalog", self.store.as_str(), "charts"];
            let charts = self.get::<Mapped<Vec<Chart>>>(&query, &[("types", "songs"), ("limit", "40")]);
            let recommendations = self.recommendations();
            let (charts, recommendations) = tokio::join!(charts, recommendations);
            let mut candidates = recommendations.unwrap_or_default();
            let picks: Vec<_> = candidates.iter().flat_map(|group| &group.collections)
                .filter(|item| matches!(item.kind.as_str(), "playlists" | "albums"))
                .take(2).cloned().collect();
            let load = |pick: Option<Collection>| {
                async move {
                    if let Some(item) = pick
                        && let Ok(page) = self.get::<Envelope>(
                            &["catalog", &item.store, &item.kind, &item.id, "tracks"], &[("limit", "25")],
                        ).await
                    {
                        return Some(Group::resources(String::new(), page.data, &self.store));
                    }
                    None
                }
            };
            let (first, second) = tokio::join!(load(picks.first().cloned()), load(picks.get(1).cloned()));
            candidates.extend(first);
            candidates.extend(second);
            if let Ok(mut charts) = charts {
                for chart in charts.results.remove("songs").unwrap_or_default() {
                    candidates.push(Group::resources(chart.name, chart.data, &self.store));
                }
            }
            let library = if mode == WaveMode::Discovery {
                Some(library.await?)
            } else { None };
            let owned: std::collections::HashSet<_> = library.iter().flat_map(|page| &page.groups)
                .flat_map(|group| &group.tracks).map(|track| track.id.as_str()).collect();
            candidates.into_iter().flat_map(|group| group.tracks).filter(|track| !owned.contains(track.id.as_str())).collect()
        };
        let mut seen = std::collections::HashSet::new();
        tracks.retain(|track| track.playable() && track.id != seed.id && seen.insert(track.id.clone()));
        if tracks.iter().any(|track| !recent.contains(&track.id)) {
            tracks.retain(|track| !recent.contains(&track.id));
        }
        tracks.shuffle(&mut rand::rng());
        if mode == WaveMode::Flow && !seed.genre.is_empty() {
            tracks.sort_by_key(|track| track.genre != seed.genre && track.artist != seed.artist);
        }
        tracks.truncate(20);
        Ok(tracks)
    }

    async fn home(&self) -> Result<Vec<Group>, ApiError> {
        let (recommendations, recent) = tokio::join!(
            self.recommendations(),
            self.get::<Envelope>(&["me", "recent", "played"], &[("limit", "10")]),
        );
        let mut groups = recommendations.unwrap_or_default();
        const RECENT: &str = RECENTLY_PLAYED;
        let mut fallback = None;
        groups.retain_mut(|group| {
            if group.title == RECENT || group.title.eq_ignore_ascii_case("Recently Played") {
                if fallback.is_none() {
                    group.title = RECENT.into();
                    fallback = Some(std::mem::take(group));
                }
                false
            } else {
                true
            }
        });
        let failed = recent.is_err();
        let recent = recent.ok().map(|page| Group::resources(RECENT.into(), page.data, &self.store))
            .filter(|group| !group.tracks.is_empty() || !group.collections.is_empty())
            .or(fallback);
        if let Some(recent) = recent {
            groups.insert(0, recent);
        } else if failed && groups.is_empty() {
            return Err(ApiError::Unavailable);
        }
        Ok(groups)
    }

    async fn recommendations(&self) -> Result<Vec<Group>, ApiError> {
        let path = ["me", "recommendations"];
        let mut amp = endpoint(&path)?;
        amp.set_host(Some(MEDIA_CATALOG_HOST))
            .map_err(|_| ApiError::Invalid)?;
        let groups_with_video = async {
            let page = decode(
                self.request(
                    Method::GET,
                    amp,
                    &[
                        ("include", "contents"),
                        ("extend[playlists]", "editorialVideo"),
                    ],
                )
                .await?,
            )
            .await?;
            self.collect_pages(page, Some(MEDIA_CATALOG_HOST)).await
        }
        .await;
        let recommendations = match groups_with_video {
            Ok(groups) => groups,
            Err(_) => self.paged(&path, &[("include", "contents")]).await?,
        };
        let mut groups = Vec::new();
        for mut response in recommendations {
            let contents = match response.relationships.remove("contents") {
                Some(contents) if !contents.data.is_empty() => contents,
                _ => {
                    self.get(&["me", "recommendations", &response.id, "contents"], &[])
                        .await?
                }
            };
            let name = response
                .attributes
                .title
                .map_or_else(|| n_("Рекомендации Apple Music").into(), |title| title.string);
            groups.push(Group::resources(name, contents.data, &self.store));
        }
        Ok(groups)
    }

    pub async fn library_songs(&self) -> Result<Arc<Page>, ApiError> {
        let data = self
            .paged(&["me", "library", "songs"], &[("limit", "100")])
            .await?;
        let page = library_song_page(
            data.iter()
                .filter_map(|resource| resource.track(&self.store))
                .collect(),
        );
        Ok(self.publish_page(ViewQuery::LibrarySongs, page))
    }

    async fn library(&self) -> Result<Vec<Group>, ApiError> {
        let (albums, playlists) = tokio::try_join!(
            self.paged(&["me", "library", "albums"], &[("limit", "100")]),
            self.paged(&["me", "library", "playlists"], &[("limit", "100")]),
        )?;
        Ok(vec![
            Group::resources(n_("Альбомы").into(), albums, &self.store),
            Group::resources(n_("Плейлисты").into(), playlists, &self.store),
        ])
    }

    async fn collection(&self, item: &Collection) -> Result<(Collection, Vec<Group>), ApiError> {
        let resolved;
        let relation = match item.kind.as_str() {
            "artist-of-song" => Some("artists"),
            "album-of-song" => Some("albums"),
            _ => None,
        };
        let item = if let Some(relation) = relation {
            let store = if valid_store(&item.store) {
                item.store.as_str()
            } else {
                &self.store
            };
            if relation == "artists" {
                let (mut artists, confirmed) = self.song_artists(item, store).await?;
                if artists.len() == 1 && confirmed {
                    resolved = artists.pop().ok_or(ApiError::Invalid)?;
                } else {
                    return Ok((item.clone(), vec![Group {
                        title: n_("Исполнители").into(), tracks: Vec::new(), collections: artists,
                    }]));
                }
            } else {
                let response: Envelope = self
                    .get(&["catalog", store, "songs", &item.id, relation], &[])
                    .await?;
                resolved = response.data.into_iter()
                    .find_map(|resource| resource.collection(store)).ok_or(ApiError::Unavailable)?;
            }
            &resolved
        } else {
            item
        };
        let id = item.id.as_str();
        let store = item.store.as_str();
        match item.kind.as_str() {
            "library-albums" | "library-playlists" => {
                let tracks = self.library_tracks(&item.kind, id).await?;
                Ok((
                    item.clone(),
                    vec![Group::resources(n_("Треки").into(), tracks, store)],
                ))
            }
            "library-artists" => {
                let albums = self
                    .paged(
                        &["me", "library", "artists", id, "albums"],
                        &[("limit", "100")],
                    )
                    .await?;
                Ok((
                    item.clone(),
                    vec![Group::resources("Альбомы".into(), albums, store)],
                ))
            }
            "artists" => {
                let path = ["catalog", store, "artists", id];
                let views = (
                    "views",
                    "top-songs,latest-release,full-albums,singles,top-music-videos,appears-on-albums,similar-artists",
                );
                let mut url = endpoint(&path)?;
                url.set_host(Some(MEDIA_CATALOG_HOST))
                    .map_err(|_| ApiError::Invalid)?;
                let response: Envelope = match self
                    .request(
                        Method::GET,
                        url,
                    &[views, ("extend", "artistBio,origin,bornOrFormed,editorialVideo,editorialArtwork")],
                    )
                    .await
                {
                    Ok(response) => match decode(response).await {
                        Ok(artist) => artist,
                        Err(_) => self.get(&path, &[views]).await?,
                    },
                    Err(_) => self.get(&path, &[views]).await?,
                };
                let mut artist = response.data.into_iter().next().ok_or(ApiError::Invalid)?;
                let detail = artist.collection(store).unwrap_or_else(|| item.clone());
                let mut groups = Vec::new();
                for (kind, label) in [
                    (
                        ArtistSection::TopSongs.api_view(),
                        ArtistSection::TopSongs.title(),
                    ),
                    ("latest-release", LATEST_RELEASE),
                    (
                        ArtistSection::Albums.api_view(),
                        ArtistSection::Albums.title(),
                    ),
                    (
                        ArtistSection::Singles.api_view(),
                        ArtistSection::Singles.title(),
                    ),
                    (
                        ArtistSection::MusicVideos.api_view(),
                        ArtistSection::MusicVideos.title(),
                    ),
                    (
                        ArtistSection::AppearsOn.api_view(),
                        ArtistSection::AppearsOn.title(),
                    ),
                        (ArtistSection::SimilarArtists.api_view(), ArtistSection::SimilarArtists.title()),
                ] {
                    if let Some(view) = artist.views.remove(kind) {
                        groups.push(Group::resources(label.into(), view.data, store));
                    }
                }
                Ok((detail, groups))
            }
            "albums" => {
                let tracks_path = ["catalog", store, "albums", id, "tracks"];
                let album_path = ["catalog", store, "albums", id];
                let (tracks, details) = tokio::join!(
                    self.paged(&tracks_path, &[("limit", "100")]),
                    self.get::<Envelope>(
                        &album_path,
                        &[
                            ("views", "related-albums,other-versions"),
                            ("include", "artists")
                        ]
                    ),
                );
                let mut groups = vec![Group::resources(n_("Треки").into(), tracks?, store)];
                let mut detail = item.clone();
                if let Some(mut album) = details
                    .ok()
                    .and_then(|response| response.data.into_iter().next())
                {
                    detail = album.collection(store).unwrap_or(detail);
                    if let Some(artists) = album.relationships.get("artists")
                        && detail.artist_credits.len() < artists.data.len()
                    {
                        let ids = artists.data.iter().filter(|artist| artist.kind == "artists" && !artist.id.is_empty())
                            .map(|artist| artist.id.as_str()).take(25).collect::<Vec<_>>();
                        if !ids.is_empty()
                            && let Ok(response) = self.get::<Envelope>(
                                &["catalog", store, "artists"], &[("ids", &ids.join(","))]
                            ).await
                        {
                            let credits = ids.into_iter().filter_map(|id| {
                                let artist = response.data.iter().find(|artist| artist.id == id)?;
                                (!artist.attributes.name.is_empty()).then(|| ArtistCredit {
                                    id: artist.id.clone(), name: artist.attributes.name.clone(),
                                })
                            }).collect::<Vec<_>>();
                            if credits.len() > detail.artist_credits.len() { detail.artist_credits = credits; }
                        }
                    }
                    if let Some(view) = album.views.remove("other-versions") {
                        groups.push(Group::resources(n_("Другие версии").to_owned(), view.data, store));
                    }
                    if let Some(credit) = detail.artist_credits.first() {
                        let releases_path = ["catalog", store, "artists", &credit.id, "albums"];
                        let releases = self.get::<Envelope>(
                            &releases_path,
                            &[("limit", "20")],
                        );
                        if let Ok(Ok(response)) = tokio::time::timeout(Duration::from_secs(2), releases).await {
                            let data = response.data.into_iter().filter(|release| release.id != id).collect();
                            groups.push(Group::resources(format!("{MORE_BY}{}", credit.name), data, store));
                        }
                    }
                    if let Some(view) = album.views.remove("related-albums") {
                        groups.push(Group::resources(YOU_MIGHT_LIKE.to_owned(), view.data, store));
                    }
                }
                Ok((detail, groups))
            }
            "playlists" => {
                let tracks = self
                    .paged(
                        &["catalog", store, "playlists", id, "tracks"],
                        &[("limit", "100")],
                    )
                    .await?;
                Ok((
                    item.clone(),
                    vec![Group::resources(n_("Треки").into(), tracks, store)],
                ))
            }
            "music-videos" => {
                let response: Envelope = self.get(&["catalog", store, "music-videos", id], &[]).await?;
                let detail = response.data.iter().find_map(|item| item.collection(store))
                    .ok_or(ApiError::Unavailable)?;
                Ok((detail, Vec::new()))
            }
            _ => Err(ApiError::Invalid),
        }
    }

    async fn song_artists(&self, item: &Collection, store: &str) -> Result<(Vec<Collection>, bool), ApiError> {
        if !item.id.is_empty() && item.id.bytes().all(|byte| byte.is_ascii_digit()) {
            let song: Result<Envelope, _> = self
                .get(&["catalog", store, "songs", &item.id], &[("include", "artists")])
                .await;
            match song {
                Ok(song) => {
                    let artists = song.data.iter()
                        .filter_map(|song| song.relationships.get("artists"))
                        .flat_map(|artists| &artists.data)
                        .filter_map(|artist| artist.collection(store))
                        .collect::<Vec<_>>();
                    if !artists.is_empty() {
                        return Ok((artists, true));
                    }
                }
                Err(ApiError::Unavailable | ApiError::Invalid) => {}
                Err(error) => return Err(error),
            }
        }
        let response: Mapped<Envelope> = self.get(
            &["catalog", store, "search"],
            &[("term", item.name.trim()), ("types", "artists"), ("limit", "10")],
        ).await?;
        let name = item.name.trim().to_lowercase();
        let artists = response.results.get("artists").into_iter()
            .flat_map(|group| &group.data)
            .filter(|artist| artist.kind == "artists")
            .filter_map(|artist| artist.collection(store))
            .collect::<Vec<_>>();
        let exact = artists.iter().filter(|artist| artist.name.trim().to_lowercase() == name)
            .cloned().collect::<Vec<_>>();
        if exact.is_empty() { Ok((artists, false)) } else { Ok((exact, true)) }
    }

    async fn library_tracks(&self, kind: &str, id: &str) -> Result<Vec<Resource>, ApiError> {
        let kind = kind.strip_prefix("library-").ok_or(ApiError::Invalid)?;
        self.paged(&["me", "library", kind, id, "tracks"], &[("limit", "100")])
            .await
    }

    async fn favorite_songs(&self, playlist: &str) -> Result<Vec<Resource>, ApiError> {
        let id = if playlist.is_empty() {
            self.paged(&["me", "library", "playlists"], &[("limit", "100")])
                .await?
                .into_iter()
                .find(|entry| {
                    entry.attributes.can_edit != Some(true)
                        && matches!(
                            entry.attributes.name.to_lowercase().as_str(),
                            "favorite songs"
                                | "favourite songs"
                                | "избранные песни"
                                | "favori parçalar"
                                | "favori şarkılar"
                        )
                })
                .map(|entry| entry.id)
                .ok_or(ApiError::FavoritesPlaylist)?
        } else {
            playlist.into()
        };
        self.library_tracks("library-playlists", &id).await
    }

    pub async fn resolve(&self, mut track: Track) -> Result<Track, ApiError> {
        if !track.playable() {
            return Err(ApiError::Region);
        }
        if track.store.is_empty() || track.store == self.store {
            track.store.clone_from(&self.store);
            return Ok(track);
        }
        let path = ["catalog", &self.store, "songs"];
        let equivalents: Envelope = self
            .get(&path, &[("filter[equivalents]", &track.id)])
            .await?;
        equivalents
            .data
            .iter()
            .filter(|entry| entry.attributes.play_params.is_some())
            .filter_map(|entry| entry.track(&self.store))
            .find(Track::playable)
            .ok_or(ApiError::Region)
    }

    /// Adds an item to the account's Apple Music favorites (`POST /v1/me/favorites`) or
    /// removes it (`DELETE /v1/me/favorites`, then the "love" rating as a fallback) and
    /// returns the catalog item Apple Music changed.
    pub async fn set_favorite(&self, target: FavoriteTarget, favorite: bool) -> Result<FavoriteKey, ApiError> {
        let key = match target {
            FavoriteTarget::Song(track) => {
                let track = self.resolve(track).await?;
                FavoriteKey { kind: FavoriteKind::Song, id: track.id }
            }
            FavoriteTarget::Collection(item) => self.catalog_key(&item).await?,
        };
        let ids = format!("ids[{}]", key.kind.api());
        let query = [(ids.as_str(), key.id.as_str())];
        let method = if favorite { Method::POST } else { Method::DELETE };
        let favorites = endpoint(&["me", "favorites"])?;
        // The public API host first, then the host the Apple Music web player uses for
        // favorites, then the older "love" rating, which Apple Music shows as a favorite.
        let mut result = self.favorite_request(method.clone(), favorites.clone(), &query, None).await;
        if matches!(result, Err(ApiError::Unavailable | ApiError::Authorization)) {
            let mut amp = favorites;
            amp.set_host(Some(MEDIA_CATALOG_HOST)).map_err(|_| ApiError::Invalid)?;
            result = self.favorite_request(method, amp, &query, None).await;
        }
        if matches!(result, Err(ApiError::Unavailable | ApiError::Authorization)) {
            let rating = endpoint(&["me", "ratings", key.kind.api(), &key.id])?;
            result = if favorite {
                let love = serde_json::json!({ "type": "rating", "attributes": { "value": 1 } });
                self.favorite_request(Method::PUT, rating, &[], Some(love)).await
            } else {
                self.favorite_request(Method::DELETE, rating, &[], None).await
            };
        }
        self.forget_favorites();
        result.map(|()| key)
    }

    /// One favorites call. A refusal is written to crash.log with its status and the start
    /// of Apple Music's answer (the URL holds only catalog ids), so it can be diagnosed.
    async fn favorite_request(
        &self,
        method: Method,
        url: Url,
        query: &[(&str, &str)],
        body: Option<serde_json::Value>,
    ) -> Result<(), ApiError> {
        let mut request = self
            .client
            .request(method.clone(), url.clone())
            .query(query)
            .header("Authorization", self.developer.clone())
            .header("Music-User-Token", self.user.clone());
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().await.map_err(network_error)?;
        let status = response.status();
        if status.is_success() {
            return Ok(());
        }
        let answer = response.text().await.unwrap_or_default();
        let answer: String = answer.chars().take(300).collect();
        let ids = query.iter().map(|(key, value)| format!("{key}={value}")).collect::<Vec<_>>().join("&");
        crate::crash::note(&format!(
            "favorite {method} {}{} {ids}: {status} {answer}",
            url.host_str().unwrap_or_default(),
            url.path(),
        ));
        match status {
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(ApiError::Authorization),
            _ => Err(ApiError::Unavailable),
        }
    }

    /// The catalog item behind a catalog or library collection.
    async fn catalog_key(&self, item: &Collection) -> Result<FavoriteKey, ApiError> {
        let key = FavoriteKey::collection(item).ok_or(ApiError::NotInCatalog)?;
        let Some(library) = item.kind.strip_prefix("library-") else {
            return Ok(key);
        };
        if key.kind == FavoriteKind::Artist
            && let Some(id) = item.artist_id.as_ref().filter(|id| !id.is_empty() && !id.starts_with("r."))
        {
            return Ok(FavoriteKey { kind: key.kind, id: id.clone() });
        }
        let linked: Envelope = match self.get(&["me", "library", library, &item.id, "catalog"], &[]).await {
            Err(ApiError::Unavailable) => return Err(ApiError::NotInCatalog),
            result => result?,
        };
        linked.data.into_iter()
            .find(|entry| !entry.id.is_empty() && FavoriteKind::of(&entry.kind) == Some(key.kind))
            .map(|entry| FavoriteKey { kind: key.kind, id: entry.id })
            .ok_or(ApiError::NotInCatalog)
    }

    fn forget_favorites(&self) {
        *self.favorites.lock().unwrap() = None;
        self.pages
            .lock()
            .unwrap()
            .retain(|query, _| !matches!(query, ViewQuery::Favorites(_)));
    }

    async fn favorites(&self, playlist: &str) -> Result<Arc<Favorites>, ApiError> {
        if let Some((created, cached, favorites)) = &*self.favorites.lock().unwrap()
            && cached == playlist
            && created.elapsed() < Duration::from_secs(45)
        {
            return Ok(favorites.clone());
        }
        let (songs, albums, artists, playlists) = tokio::join!(
            self.favorite_songs(playlist),
            self.favorite_collections(FavoriteKind::Album),
            self.favorite_collections(FavoriteKind::Artist),
            self.favorite_collections(FavoriteKind::Playlist),
        );
        let songs = match songs {
            Ok(songs) => songs,
            // Apple Music creates the playlist with the first favorite song.
            Err(ApiError::FavoritesPlaylist) if playlist.is_empty() => Vec::new(),
            Err(error) => return Err(error),
        };
        let favorites = Arc::new(Favorites {
            songs: songs.iter().filter_map(|song| song.track(&self.store)).collect(),
            collections: albums.into_iter().chain(artists).chain(playlists).collect(),
        });
        *self.favorites.lock().unwrap() = Some((Instant::now(), playlist.to_owned(), favorites.clone()));
        Ok(favorites)
    }

    /// Library items of one kind whose catalog versions Apple Music reports `inFavorites`.
    /// Best effort: a failed lookup leaves the kind out instead of failing the page.
    async fn favorite_collections(&self, kind: FavoriteKind) -> Vec<(FavoriteKind, Collection, String)> {
        let library = match kind {
            FavoriteKind::Song => return Vec::new(),
            other => other.api(),
        };
        let Ok(items) = self.paged(&["me", "library", library], &[("limit", "100"), ("include", "catalog")]).await else {
            return Vec::new();
        };
        let linked: Vec<_> = items.iter().filter_map(|item| {
            let catalog = item.relationships.get("catalog")
                .and_then(|linked| linked.data.iter().find(|entry| !entry.id.is_empty()))
                .map(|entry| entry.id.clone())
                .or_else(|| item.attributes.play_params.as_ref().and_then(|params| params.global_id.clone()))
                .or_else(|| (kind == FavoriteKind::Album).then(|| {
                    item.attributes.play_params.as_ref().and_then(|params| params.catalog_id.clone())
                }).flatten())?;
            Some((item.collection(&self.store)?, catalog))
        }).collect();
        let mut ids: Vec<&str> = linked.iter().map(|(_, id)| id.as_str()).collect();
        ids.sort_unstable();
        ids.dedup();
        let batch = if kind == FavoriteKind::Album { 100 } else { 25 };
        let mut favorites = std::collections::HashSet::new();
        let fetch = async |chunk: Option<&[&str]>| {
            let ids = chunk?.join(",");
            self.get::<Envelope>(&["catalog", &self.store, kind.api()], &[("ids", &ids), ("extend", "inFavorites")])
                .await
                .ok()
        };
        for requests in ids.chunks(batch).collect::<Vec<_>>().chunks(4) {
            let mut next = requests.iter().copied();
            let responses = tokio::join!(fetch(next.next()), fetch(next.next()), fetch(next.next()), fetch(next.next()));
            for response in [responses.0, responses.1, responses.2, responses.3].into_iter().flatten() {
                favorites.extend(response.data.into_iter()
                    .filter(|entry| entry.attributes.in_favorites == Some(true))
                    .map(|entry| entry.id));
            }
        }
        linked.into_iter()
            .filter(|(_, id)| favorites.contains(id))
            .map(|(item, id)| (kind, item, id))
            .collect()
    }

    /// Every Apple Music favorite the app can show, by catalog and by library id.
    pub(crate) async fn favorite_ids(&self, playlist: &str) -> Result<std::collections::HashSet<FavoriteKey>, ApiError> {
        Ok(self.favorites(playlist).await?.keys())
    }

    async fn paged(
        &self,
        path: &[&str],
        query: &[(&str, &str)],
    ) -> Result<Vec<Resource>, ApiError> {
        let page: Envelope = self.get(path, query).await?;
        self.collect_pages(page, None).await
    }

    async fn collect_pages(
        &self,
        mut page: Envelope,
        host: Option<&str>,
    ) -> Result<Vec<Resource>, ApiError> {
        let mut data = Vec::new();
        for _ in 0..PAGE_LIMIT {
            data.append(&mut page.data);
            let Some(next) = page.next.take() else {
                return Ok(data);
            };
            let mut url = page_url(&next)?;
            if let Some(host) = host {
                url.set_host(Some(host)).map_err(|_| ApiError::Invalid)?;
            }
            page = decode(self.request(Method::GET, url, &[]).await?).await?;
        }
        Err(ApiError::Invalid)
    }

    async fn get<T: serde::de::DeserializeOwned>(
        &self,
        path: &[&str],
        query: &[(&str, &str)],
    ) -> Result<T, ApiError> {
        decode(self.request(Method::GET, endpoint(path)?, query).await?).await
    }

    /// An Apple Music API GET decoded into the caller's own types (desktop/release_date.rs).
    #[cfg(feature = "dioxus-app")]
    pub(crate) async fn fetch<T: serde::de::DeserializeOwned>(
        &self,
        path: &[&str],
        query: &[(&str, &str)],
    ) -> Result<T, ApiError> {
        self.get(path, query).await
    }

    async fn request(
        &self,
        method: Method,
        url: Url,
        query: &[(&str, &str)],
    ) -> Result<Response, ApiError> {
        let response = self
            .client
            .request(method, url)
            .query(query)
            .header("Authorization", self.developer.clone())
            .header("Music-User-Token", self.user.clone())
            .send()
            .await
            .map_err(network_error)?;
        match response.status() {
            status if status.is_success() => Ok(response),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(ApiError::Authorization),
            _ => Err(ApiError::Unavailable),
        }
    }
}

const MAX_SNAPSHOT: usize = 16 * 1024 * 1024;

fn read_snapshot<T: serde::de::DeserializeOwned>(path: &std::path::Path) -> Option<T> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take((MAX_SNAPSHOT + 1) as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > MAX_SNAPSHOT {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

fn save_snapshot(path: &std::path::Path, page: &Page) -> std::io::Result<()> {
    use std::io::{self, Write};
    static WRITE_CACHE: Mutex<()> = Mutex::new(());

    let bytes = serde_json::to_vec(page)?;
    if bytes.len() > MAX_SNAPSHOT {
        return Ok(());
    }
    let _lock = WRITE_CACHE.lock().unwrap();
    let directory = path.parent().ok_or(io::ErrorKind::NotFound)?;
    let mut temp = tempfile::NamedTempFile::new_in(directory)?;
    temp.write_all(&bytes)?;
    temp.persist(path)?;
    let mut files = std::fs::read_dir(directory)?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let path = entry.path();
            let name = path.file_stem()?.to_str()?;
            if path.extension()?.to_str()? != "json"
                || name.len() != 64
                || !name.bytes().all(|byte| byte.is_ascii_hexdigit())
            {
                return None;
            }
            let metadata = entry.metadata().ok()?;
            metadata
                .is_file()
                .then(|| (path, metadata.modified().ok(), metadata.len()))
        })
        .collect::<Vec<_>>();
    files.sort_unstable_by_key(|(_, stamp, _)| *stamp);
    let mut total = files.iter().map(|(_, _, length)| *length).sum::<u64>();
    let mut count = files.len();
    for (path, _, length) in files {
        if count <= 32 && total <= 64 * 1024 * 1024 {
            break;
        }
        if std::fs::remove_file(path).is_ok() {
            total -= length;
            count -= 1;
        }
    }
    Ok(())
}

fn library_song_page(tracks: Vec<Track>) -> Arc<Page> {
    Arc::new(Page {
        groups: vec![Group {
            title: n_("Песни").into(),
            tracks,
            collections: Vec::new(),
        }],
        collection: None,
    })
}

/// Radio page groups; a station appears once, in the first group that lists it.
fn station_groups(live: Vec<Resource>, personal: Vec<Resource>, recent: Vec<Resource>, store: &str) -> Vec<Group> {
    let mut seen = std::collections::HashSet::new();
    [
        (crate::radio::LIVE_GROUP, live),
        (crate::radio::PERSONAL_GROUP, personal),
        (crate::radio::RECENT_GROUP, recent),
    ]
    .into_iter()
    .map(|(title, data)| Group {
        title: title.into(),
        tracks: Vec::new(),
        collections: data
            .iter()
            .filter_map(|item| item.station(store))
            .filter(|station| seen.insert(station.id.clone()))
            .map(|station| station.collection())
            .collect(),
    })
    .filter(|group| !group.collections.is_empty())
    .collect()
}

pub fn http_client() -> Result<Client, ApiError> {
    Client::builder()
        .https_only(true)
        .redirect(redirect::Policy::none())
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(13))
        .build()
        .map_err(|_| ApiError::Unavailable)
}

fn endpoint(path: &[&str]) -> Result<Url, ApiError> {
    let mut url = Url::parse(ORIGIN).map_err(|_| ApiError::Invalid)?;
    url.path_segments_mut()
        .map_err(|_| ApiError::Invalid)?
        .push("v1")
        .extend(path);
    Ok(url)
}

fn page_url(path: &str) -> Result<Url, ApiError> {
    if !path.starts_with("/v1/") {
        return Err(ApiError::Invalid);
    }
    let url = Url::parse(&format!("{ORIGIN}{path}")).map_err(|_| ApiError::Invalid)?;
    if !url.path().starts_with("/v1/") || url.fragment().is_some() {
        return Err(ApiError::Invalid);
    }
    Ok(url)
}

pub(crate) fn public_music_url(raw: &str) -> Option<String> {
    let url = Url::parse(raw).ok()?;
    (url.scheme() == "https"
        && url.host_str() == Some("music.apple.com")
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none())
    .then(|| url.to_string())
}

pub(crate) fn video_preview_url(raw: &str) -> Option<String> {
    let url = Url::parse(raw).ok()?;
    let host = url.host_str()?;
    (url.scheme() == "https"
        && (host == "video-ssl.itunes.apple.com" || host == "mvod.itunes.apple.com" || host.ends_with(".mzstatic.com"))
        && url.username().is_empty() && url.password().is_none() && url.port().is_none()
        && (url.path().ends_with(".m4v") || url.path().ends_with(".mp4")))
        .then(|| url.into())
}

/// Music videos in a song lookup (`include=music-videos`), a search, or a direct fetch.
#[cfg(feature = "dioxus-app")]
#[derive(Default, Deserialize)]
#[serde(default)]
struct VideoLookup {
    data: Vec<Resource>,
    results: HashMap<String, Envelope>,
}

#[cfg(feature = "dioxus-app")]
impl VideoLookup {
    fn resources(&self) -> impl Iterator<Item = &Resource> {
        let linked = self.data.iter().flat_map(|item| {
            let related = item.relationships.get("music-videos").map(|group| group.data.as_slice());
            std::iter::once(item).chain(related.unwrap_or_default())
        });
        linked
            .chain(self.results.get("music-videos").into_iter().flat_map(|group| &group.data))
            .filter(|item| item.kind == "music-videos")
    }

    fn videos(&self, store: &str) -> Vec<Collection> {
        self.resources().filter_map(|item| item.collection(store)).collect()
    }
}

#[cfg(all(test, feature = "dioxus-app"))]
pub(crate) fn music_videos_in(json: &[u8], store: &str) -> Vec<Collection> {
    serde_json::from_slice::<VideoLookup>(json).unwrap().videos(store)
}

#[cfg(feature = "dioxus-app")]
impl Catalog {
    /// The Apple Music clip of a catalogue song: its own `music-videos` relationship
    /// first, then a catalogue search by artist and title.
    pub(crate) async fn music_video(&self, track: &Track) -> Result<Option<Collection>, ApiError> {
        if !track.playable() || track.title.trim().is_empty() {
            return Ok(None);
        }
        let store = if valid_store(&track.store) { track.store.as_str() } else { self.store.as_str() };
        let song: VideoLookup = self
            .get(&["catalog", store, "songs", &track.id], &[("include", "music-videos")])
            .await?;
        let mut linked = song.videos(store);
        let bare: Vec<_> = song.resources().filter(|item| item.attributes.name.is_empty())
            .map(|item| item.id.as_str()).filter(|id| !id.is_empty()).take(10).collect();
        if !bare.is_empty() {
            let fetched: VideoLookup = self
                .get(&["catalog", store, "music-videos"], &[("ids", &bare.join(","))])
                .await?;
            linked.extend(fetched.videos(store));
        }
        if let Some(video) = crate::music_video::pick(&track.artist, &track.title, &linked, true) {
            return Ok(Some(video.clone()));
        }
        let term = format!("{} {}", track.artist, track.title);
        let found: VideoLookup = self
            .get(&["catalog", store, "search"], &[("term", &term), ("types", "music-videos"), ("limit", "10")])
            .await?;
        let found = found.videos(store);
        Ok(crate::music_video::pick(&track.artist, &track.title, &found, false).cloned())
    }
}

fn valid_store(id: &str) -> bool {
    id.len() == 2 && id.bytes().all(|byte| byte.is_ascii_lowercase())
}

fn network_error(error: reqwest::Error) -> ApiError {
    if error.is_connect() || error.is_timeout() || error.is_body() {
        ApiError::Network
    } else {
        ApiError::Unavailable
    }
}

async fn decode<T: serde::de::DeserializeOwned>(response: Response) -> Result<T, ApiError> {
    let bytes = limited_body(response, 12 * 1024 * 1024).await?;
    serde_json::from_slice(&bytes).map_err(|_| ApiError::Invalid)
}

pub async fn limited_body(mut response: Response, maximum: usize) -> Result<Vec<u8>, ApiError> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(network_error)? {
        if bytes.len().saturating_add(chunk.len()) > maximum {
            return Err(ApiError::Invalid);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn artwork_template(raw: &str) -> Option<String> {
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

/// Runs `json` through what turns Apple Music answers into pages, for the stress tests.
#[cfg(all(test, feature = "blitz-ui"))]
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
    let _ = (public_music_url(json), video_preview_url(json));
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
        assert_eq!(titles, [TOP_RESULT, "Песни", "Артисты", "Видеоклипы"]);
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
            let catalog = Catalog::open(http_client()?, tokens).await?;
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
                let videos = detail.groups.iter().flat_map(|group| &group.collections)
                    .filter(|item| item.kind == "music-videos").collect::<Vec<_>>();
                if let Some(video) = videos.first() {
                    let clip = catalog.page(ViewQuery::Collection(Box::new((*video).clone()))).await?;
                    println!("Dora videos: {}, first public preview: {}", videos.len(), clip.collection.as_ref().is_some_and(|item| item.preview_url.is_some()));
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
            let library = catalog.page(ViewQuery::Library).await?;
            assert!(!library.empty(), "library");
            let songs = catalog.library_songs().await?;
            let track = songs.groups.iter().flat_map(|group| &group.tracks)
                .find(|track| track.playable()).expect("playable library song");
            assert!(Arc::ptr_eq(&songs, &catalog.cached_page(&ViewQuery::LibrarySongs).await.expect("cached songs")));
            let from_song = Collection {
                id: track.id.clone(), kind: "artist-of-song".into(), store: track.store.clone(),
                name: track.artist.clone(), artist: String::new(), art: None, mosaic: Vec::new(), genre: String::new(),
                year: String::new(), explicit: false, artist_id: None, artist_credits: Vec::new(), release_date: String::new(),
                copyright: String::new(), track_count: None, editorial_summary: None, wide_art: false,
                portrait_art: None, biography: None, origin: None, born_or_formed: None, url: None,
                motion_square: None, motion_tall: None, motion_wide: None, name_logo: None, preview_url: None, live: false,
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
}
