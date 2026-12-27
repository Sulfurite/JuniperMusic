//! Requests to the Apple Music API: the session, pagination and limits.

use super::*;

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
            playlist_load: tokio::sync::Mutex::default(),
            playlist_write: tokio::sync::Mutex::default(),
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

    pub async fn resolve(&self, mut track: Track) -> Result<Track, ApiError> {
        if !track.in_catalog() {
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

    /// The first of the song's artists, each of them a whole name.
    pub async fn main_artist(&self, track: &Track) -> Option<String> {
        if track.id.is_empty() || !track.id.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        let store = if valid_store(&track.store) { &track.store } else { &self.store };
        let artists: Envelope = self.get(&["catalog", store, "songs", &track.id, "artists"], &[]).await.ok()?;
        let names = artists.data.iter().map(|artist| artist.attributes.name.trim()).filter(|name| !name.is_empty());
        first_credited(&track.artist, names).map(str::to_owned)
    }

    pub(super) async fn paged(
        &self,
        path: &[&str],
        query: &[(&str, &str)],
    ) -> Result<Vec<Resource>, ApiError> {
        let page: Envelope = self.get(path, query).await?;
        self.collect_pages(page, None).await
    }

    pub(super) async fn collect_pages(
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

    pub(super) async fn get<T: serde::de::DeserializeOwned>(
        &self,
        path: &[&str],
        query: &[(&str, &str)],
    ) -> Result<T, ApiError> {
        decode(self.request(Method::GET, endpoint(path)?, query).await?).await
    }

    /// An Apple Music API GET decoded into the caller's own types (desktop/release_date.rs).
    pub(crate) async fn fetch<T: serde::de::DeserializeOwned>(
        &self,
        path: &[&str],
        query: &[(&str, &str)],
    ) -> Result<T, ApiError> {
        self.get(path, query).await
    }

    pub(super) async fn request(
        &self,
        method: Method,
        url: Url,
        query: &[(&str, &str)],
    ) -> Result<Response, ApiError> {
        let mut request = self.authorized(method.clone(), url.clone()).query(query);
        if method != Method::GET {
            // A POST without a body (a station's next songs) needs its length, or the CDN in
            // front of the API answers `411 Length Required`.
            request = request.header(reqwest::header::CONTENT_LENGTH, "0").body(Vec::new());
        }
        let response = request.send().await.map_err(network_error)?;
        let status = response.status();
        if !status.is_success() {
            crate::journal::warn("catalog", format!("{method} {} answered {status}", url.path()));
        }
        checked_response(response)
    }

    pub(super) fn authorized(&self, method: Method, url: Url) -> reqwest::RequestBuilder {
        self.client.request(method, url)
            .header("Authorization", self.developer.clone())
            .header("Music-User-Token", self.user.clone())
    }
}

pub(super) fn checked_response(response: Response) -> Result<Response, ApiError> {
    match response.status() {
        status if status.is_success() => Ok(response),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(ApiError::Authorization),
        StatusCode::TOO_MANY_REQUESTS => Err(ApiError::RateLimited),
        _ => Err(ApiError::Unavailable),
    }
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

pub(super) fn endpoint(path: &[&str]) -> Result<Url, ApiError> {
    let mut url = Url::parse(ORIGIN).map_err(|_| ApiError::Invalid)?;
    url.path_segments_mut()
        .map_err(|_| ApiError::Invalid)?
        .push("v1")
        .extend(path);
    Ok(url)
}

pub(super) fn page_url(path: &str) -> Result<Url, ApiError> {
    if !path.starts_with("/v1/") {
        return Err(ApiError::Invalid);
    }
    let url = Url::parse(&format!("{ORIGIN}{path}")).map_err(|_| ApiError::Invalid)?;
    if !url.path().starts_with("/v1/") || url.fragment().is_some() {
        return Err(ApiError::Invalid);
    }
    Ok(url)
}

pub(super) fn network_error(error: reqwest::Error) -> ApiError {
    if error.is_connect() || error.is_timeout() || error.is_body() {
        ApiError::Network
    } else {
        ApiError::Unavailable
    }
}

pub(super) async fn decode<T: serde::de::DeserializeOwned>(response: Response) -> Result<T, ApiError> {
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

pub(super) fn valid_store(id: &str) -> bool {
    id.len() == 2 && id.bytes().all(|byte| byte.is_ascii_lowercase())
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

/// The artist the credit starts with; the first listed one when none does.
fn first_credited<'a>(credit: &str, names: impl Iterator<Item = &'a str> + Clone) -> Option<&'a str> {
    let credit = credit.trim().to_lowercase();
    names
        .clone()
        .filter(|name| {
            credit.strip_prefix(&name.to_lowercase()).is_some_and(|rest| {
                rest.is_empty() || rest.chars().next().is_some_and(|ch| !ch.is_alphanumeric())
            })
        })
        .max_by_key(|name| name.len())
        .or_else(|| names.clone().next())
}

#[cfg(test)]
mod first_credited_tests {
    use super::first_credited;

    #[test]
    fn a_name_with_a_comma_stays_whole() {
        let one = ["Black Country, New Road"];
        assert_eq!(first_credited("Black Country, New Road", one.into_iter()), Some(one[0]));
        let two = ["sanah", "Dawid Podsiadło"];
        assert_eq!(first_credited("Dawid Podsiadło & sanah", two.into_iter()), Some("Dawid Podsiadło"));
        let overlapping = ["Tyler", "Tyler, The Creator", "Kali Uchis"];
        assert_eq!(
            first_credited("Tyler, The Creator & Kali Uchis", overlapping.into_iter()),
            Some("Tyler, The Creator")
        );
        let boundary = ["Ed", "Eddy"];
        assert_eq!(first_credited("Eddy & Ed", boundary.into_iter()), Some("Eddy"));
        let boundary_only_short = ["Other", "Ed"];
        assert_eq!(first_credited("Eddy & Ed", boundary_only_short.into_iter()), Some("Other"));
        let localized = ["Пётр Ильич Чайковский"];
        assert_eq!(first_credited("Pyotr Ilyich Tchaikovsky", localized.into_iter()), Some(localized[0]));
        let cyrillic = ["Кино"];
        assert_eq!(first_credited("  КИНО и другие", cyrillic.into_iter()), Some("Кино"));
        assert_eq!(first_credited("X", [].into_iter()), None);
    }
}
