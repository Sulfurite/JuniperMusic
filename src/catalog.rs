use crate::{core::Tokens, model::Track};
use reqwest::{Client, Method, Response, StatusCode, Url, header::HeaderValue, redirect};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const ORIGIN: &str = "https://api.music.apple.com";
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
}

impl ApiError {
    pub fn message(self) -> &'static str {
        match self {
            Self::NoSession => "Подключите аккаунт Apple Music в настройках.",
            Self::Network => {
                "Apple Music недоступен по сети. Проверьте подключение и повторите запрос."
            }
            Self::Authorization => {
                "Apple Music отклонил авторизацию. Проверьте подписку и переподключите аккаунт."
            }
            Self::Unavailable => {
                "Сервис Apple Music временно недоступен или ограничил число запросов."
            }
            Self::Invalid => "Apple Music вернул неожиданный ответ.",
            Self::Region => {
                "Этот трек недоступен в регионе аккаунта. Apple Music не нашёл эквивалент."
            }
            Self::FavoritesPlaylist => {
                "Плейлист «Избранные песни» не найден. Выберите его в медиатеке."
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Storefront {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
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
    pub release_date: String,
    pub copyright: String,
    pub wide_art: bool,
}

#[derive(Default)]
pub struct Group {
    pub title: String,
    pub tracks: Vec<Track>,
    pub collections: Vec<Collection>,
}

#[derive(Default)]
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

#[derive(Clone, PartialEq, Eq, Hash)]
pub enum ViewQuery {
    Search(String),
    Browse(String),
    Library,
    LibrarySongs,
    ForYou,
    Favorites(String),
    Collection(Box<Collection>),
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
    title: Option<DisplayString>,
    artist_name: String,
    curator_name: String,
    genre_names: Vec<String>,
    release_date: String,
    content_rating: Option<String>,
    copyright: String,
    album_name: String,
    duration_in_millis: u64,
    artwork: Option<Artwork>,
    play_params: Option<PlayParameters>,
    can_edit: Option<bool>,
    in_favorites: Option<bool>,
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PlayParameters {
    catalog_id: Option<String>,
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
            genre: attributes.genre_names.first().cloned().unwrap_or_default(),
            explicit: attributes.content_rating.as_deref() == Some("explicit"),
            art: art.and_then(|artwork| artwork_template(&artwork.url)),
        })
    }

    fn collection(&self, store: &str) -> Option<Collection> {
        match self.kind.as_str() {
            "albums" | "artists" | "playlists" | "library-albums" | "library-playlists" => {}
            _ => return None,
        }
        let attributes = &self.attributes;
        if self.id.is_empty() || attributes.name.is_empty() {
            return None;
        }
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
            artist_id: self
                .relationships
                .get("artists")
                .and_then(|artists| artists.data.first())
                .map(|artist| artist.id.clone()),
            release_date: attributes.release_date.clone(),
            copyright: attributes.copyright.clone(),
            wide_art: attributes.artwork.as_ref().is_some_and(|art| {
                art.width.zip(art.height).is_some_and(|(width, height)| {
                    height > 0 && width as f32 / height as f32 >= 1.25
                })
            }),
            art: attributes
                .artwork
                .as_ref()
                .and_then(|artwork| artwork_template(&artwork.url)),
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

pub struct Catalog {
    client: Client,
    developer: HeaderValue,
    user: HeaderValue,
    pub store: String,
    pages: Mutex<HashMap<ViewQuery, (Instant, Arc<Page>)>>,
    library_cache: std::path::PathBuf,
}

impl Catalog {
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
        let library_cache = crate::model::app_data().join("library-cache").join(format!(
            "{:x}.json",
            Sha256::digest(tokens.media_user_token.as_bytes())
        ));
        let mut catalog = Self {
            client,
            developer,
            user,
            store: String::new(),
            pages: Mutex::default(),
            library_cache,
        };
        let stores: Envelope = catalog.get(&["me", "storefront"], &[]).await?;
        catalog.store = stores
            .data
            .into_iter()
            .next()
            .map(|store| store.id)
            .filter(|id| valid_store(id))
            .ok_or(ApiError::Invalid)?;
        Ok(catalog)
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

    pub async fn page(&self, query: ViewQuery) -> Result<Arc<Page>, ApiError> {
        let max_age = match &query {
            ViewQuery::Browse(_) => Duration::from_secs(480),
            ViewQuery::ForYou | ViewQuery::Collection(_) => Duration::from_secs(180),
            ViewQuery::Search(_) => Duration::from_secs(120),
            ViewQuery::Library | ViewQuery::LibrarySongs | ViewQuery::Favorites(_) => {
                Duration::from_secs(45)
            }
        };
        if let Some((_, page)) = self
            .pages
            .lock()
            .unwrap()
            .get(&query)
            .filter(|(created, _)| created.elapsed() < max_age)
        {
            return Ok(page.clone());
        }
        let mut collection = None;
        let groups = match query.clone() {
            ViewQuery::Search(term) => self.search(&term).await?,
            ViewQuery::Browse(region) => self.browse(&region).await?,
            ViewQuery::ForYou => self.home().await?,
            ViewQuery::Library => self.library().await?,
            ViewQuery::LibrarySongs => return self.library_songs().await,
            ViewQuery::Favorites(playlist) => {
                let data = self.favorite_songs(&playlist).await?;
                vec![Group::resources(
                    "Избранные песни Apple Music".into(),
                    data,
                    &self.store,
                )]
            }
            ViewQuery::Collection(item) => {
                let (detail, groups) = self.collection(&item).await?;
                collection = Some(detail);
                groups
            }
        };
        let page = Arc::new(Page { groups, collection });
        let size = page
            .groups
            .iter()
            .map(|g| g.tracks.len() + g.collections.len())
            .sum::<usize>();
        if size <= 600 {
            let mut pages = self.pages.lock().unwrap();
            if pages.len() >= 32
                && let Some(oldest) = pages
                    .iter()
                    .min_by_key(|(_, (created, _))| *created)
                    .map(|(key, _)| key.clone())
            {
                pages.remove(&oldest);
            }
            pages.insert(query, (Instant::now(), page.clone()));
        }
        Ok(page)
    }

    async fn search(&self, term: &str) -> Result<Vec<Group>, ApiError> {
        let mut response: Mapped<Envelope> = self
            .get(
                &["catalog", &self.store, "search"],
                &[
                    ("term", term),
                    ("types", "songs,albums,artists"),
                    ("limit", "25"),
                ],
            )
            .await?;
        Ok([
            ("songs", "Песни"),
            ("albums", "Альбомы"),
            ("artists", "Исполнители"),
        ]
        .into_iter()
        .map(|(kind, title)| {
            Group::resources(
                title.into(),
                response.results.remove(kind).unwrap_or_default().data,
                &self.store,
            )
        })
        .collect())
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
        let mut charts: Mapped<Vec<Chart>> = self
            .get(
                &["catalog", region, "charts"],
                &[("types", "songs,albums,playlists"), ("limit", "20")],
            )
            .await?;
        let mut groups = Vec::new();
        for kind in ["playlists", "songs", "albums"] {
            for chart in charts.results.remove(kind).unwrap_or_default() {
                groups.push(Group::resources(chart.name, chart.data, region));
            }
        }
        Ok(groups)
    }

    async fn home(&self) -> Result<Vec<Group>, ApiError> {
        let (recommendations, recent) = tokio::join!(
            self.recommendations(),
            self.get::<Envelope>(&["me", "recent", "played"], &[("limit", "10")]),
        );
        let existing = recommendations
            .as_ref()
            .is_ok_and(|groups| !groups.is_empty());
        let mut groups = recommendations.unwrap_or_default();
        if let Ok(recent) = recent {
            groups.insert(
                0,
                Group::resources("Недавно слушали".into(), recent.data, &self.store),
            );
        } else if !existing {
            return Err(ApiError::Unavailable);
        }
        Ok(groups)
    }

    async fn recommendations(&self) -> Result<Vec<Group>, ApiError> {
        let mut groups = Vec::new();
        for mut response in self
            .paged(&["me", "recommendations"], &[("include", "contents")])
            .await?
        {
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
                .map_or_else(|| "Рекомендации Apple Music".into(), |title| title.string);
            groups.push(Group::resources(name, contents.data, &self.store));
        }
        Ok(groups)
    }

    pub async fn cached_library_songs(&self) -> Option<Arc<Page>> {
        if let Some((_, page)) = self.pages.lock().unwrap().get(&ViewQuery::LibrarySongs) {
            return Some(page.clone());
        }
        let path = self.library_cache.clone();
        let tracks = tokio::task::spawn_blocking(move || {
            if std::fs::metadata(&path).ok()?.len() > 16 * 1024 * 1024 {
                return None;
            }
            serde_json::from_slice(&std::fs::read(path).ok()?).ok()
        })
        .await
        .ok()
        .flatten()?;
        Some(library_song_page(tracks))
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
        self.pages
            .lock()
            .unwrap()
            .insert(ViewQuery::LibrarySongs, (Instant::now(), page.clone()));
        let save = page.clone();
        let path = self.library_cache.clone();
        tokio::spawn(async move {
            let Some(directory) = path.parent() else {
                return;
            };
            if crate::session::protect(directory).await.is_err() {
                return;
            }
            let _ = tokio::task::spawn_blocking(move || -> std::io::Result<()> {
                let parent = path.parent().ok_or(std::io::ErrorKind::NotFound)?;
                let mut file = tempfile::NamedTempFile::new_in(parent)?;
                serde_json::to_writer(file.as_file_mut(), &save.groups[0].tracks)?;
                file.persist(path)?;
                Ok(())
            })
            .await;
        });
        Ok(page)
    }

    async fn library(&self) -> Result<Vec<Group>, ApiError> {
        let (albums, playlists) = tokio::try_join!(
            self.paged(&["me", "library", "albums"], &[("limit", "100")]),
            self.paged(&["me", "library", "playlists"], &[("limit", "100")]),
        )?;
        Ok(vec![
            Group::resources("Альбомы".into(), albums, &self.store),
            Group::resources("Плейлисты".into(), playlists, &self.store),
        ])
    }

    async fn collection(&self, item: &Collection) -> Result<(Collection, Vec<Group>), ApiError> {
        let resolved;
        let item = if item.kind == "artist-of-song" {
            let store = if valid_store(&item.store) {
                item.store.as_str()
            } else {
                &self.store
            };
            let artists: Envelope = self
                .get(&["catalog", store, "songs", &item.id, "artists"], &[])
                .await?;
            resolved = artists
                .data
                .into_iter()
                .filter_map(|resource| resource.collection(store))
                .next()
                .ok_or(ApiError::Invalid)?;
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
                    vec![Group::resources("Треки".into(), tracks, store)],
                ))
            }
            "artists" => {
                let response: Envelope = self
                    .get(
                        &["catalog", store, "artists", id],
                        &[(
                            "views",
                            "top-songs,latest-release,full-albums,singles,similar-artists",
                        )],
                    )
                    .await?;
                let mut artist = response.data.into_iter().next().ok_or(ApiError::Invalid)?;
                let detail = artist.collection(store).unwrap_or_else(|| item.clone());
                let mut groups = Vec::new();
                for (kind, label) in [
                    ("top-songs", "Популярные песни"),
                    ("latest-release", "Последний релиз"),
                    ("full-albums", "Альбомы"),
                    ("singles", "Синглы и EP"),
                    ("similar-artists", "Похожие артисты"),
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
                let mut groups = vec![Group::resources("Треки".into(), tracks?, store)];
                let mut detail = item.clone();
                if let Some(mut album) = details
                    .ok()
                    .and_then(|response| response.data.into_iter().next())
                {
                    detail = album.collection(store).unwrap_or(detail);
                    for (kind, title) in [
                        ("other-versions", "Другие версии".to_owned()),
                        ("related-albums", format!("Ещё от {}", detail.artist)),
                    ] {
                        if let Some(view) = album.views.remove(kind) {
                            groups.push(Group::resources(title, view.data, store));
                        }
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
                    vec![Group::resources("Треки".into(), tracks, store)],
                ))
            }
            _ => Err(ApiError::Invalid),
        }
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

    pub async fn favorite(&self, track: Track, playlist: &str) -> Result<bool, ApiError> {
        let track = self.resolve(track).await?;
        self.pages
            .lock()
            .unwrap()
            .retain(|query, _| !matches!(query, ViewQuery::Favorites(_)));
        let url = endpoint(&["me", "favorites"])?;
        let response = self
            .request(Method::POST, url, &[("ids[songs]", &track.id)])
            .await?;
        if response.status() != StatusCode::ACCEPTED {
            return Err(ApiError::Invalid);
        }
        for delay in [250, 850, 1800] {
            tokio::time::sleep(Duration::from_millis(delay)).await;
            let response: Envelope = self
                .get(
                    &["catalog", &self.store, "songs", &track.id],
                    &[("extend", "inFavorites")],
                )
                .await
                .unwrap_or_default();
            if response
                .data
                .iter()
                .any(|song| song.attributes.in_favorites == Some(true))
            {
                return Ok(true);
            }
            if let Ok(songs) = self.favorite_songs(playlist).await
                && songs
                    .iter()
                    .filter_map(|song| song.track(&self.store))
                    .any(|song| song.id == track.id)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    async fn paged(
        &self,
        path: &[&str],
        query: &[(&str, &str)],
    ) -> Result<Vec<Resource>, ApiError> {
        let mut page: Envelope = self.get(path, query).await?;
        let mut data = Vec::new();
        for _ in 0..PAGE_LIMIT {
            data.append(&mut page.data);
            let Some(next) = page.next.take() else {
                return Ok(data);
            };
            let url = page_url(&next)?;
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

fn library_song_page(tracks: Vec<Track>) -> Arc<Page> {
    Arc::new(Page {
        groups: vec![Group {
            title: "Песни".into(),
            tracks,
            collections: Vec::new(),
        }],
        collection: None,
    })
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
    if url.scheme() == "https"
        && url.host_str()?.ends_with(".mzstatic.com")
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
    {
        Some(url)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(artwork_url("https://is1-ssl.mzstatic.com/a.jpg?token=example", 64).is_none());
        assert!(artwork_url("https://mzstatic.com.other.test/a.png", 64).is_none());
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

    #[tokio::test]
    #[ignore = "requires a connected Apple Music account"]
    async fn live_catalog() {
        use crate::{
            core::Core,
            model::{Settings, settings_path},
        };
        let settings = Settings::load(&settings_path());
        let core = Core::open(&settings.core).expect("Native Core");
        let result = async {
            let tokens = core.rpc.call("session", None).await.expect("saved session");
            let catalog = Catalog::open(http_client()?, tokens).await?;
            let home = catalog.page(ViewQuery::ForYou).await?;
            assert!(!home.empty(), "home");
            let found = catalog
                .page(ViewQuery::Search("Vremya & Steklo".into()))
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
            assert!(Arc::ptr_eq(&songs, &catalog.cached_library_songs().await.expect("cached songs")));
            let from_song = Collection {
                id: track.id.clone(), kind: "artist-of-song".into(), store: track.store.clone(),
                name: track.artist.clone(), artist: String::new(), art: None, genre: String::new(),
                year: String::new(), explicit: false, artist_id: None, release_date: String::new(),
                copyright: String::new(), wide_art: false,
            };
            let artist_from_song = catalog.page(ViewQuery::Collection(Box::new(from_song))).await?;
            assert!(artist_from_song.collection.as_ref().is_some_and(|entry| entry.kind == "artists"));
            let favorites = catalog
                .page(ViewQuery::Favorites(settings.favorites_playlist.clone()))
                .await?;
            assert!(!favorites.empty(), "favorites");
            assert!(
                Arc::ptr_eq(&home, &catalog.page(ViewQuery::ForYou).await?),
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
