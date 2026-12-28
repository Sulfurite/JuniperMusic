//! Requests to the Apple Music API: session auth, single-flight 401 refresh, shared 429
//! cooldown, bounded LRU GET cache, retry with backoff/jitter, pagination and limits.

use super::*;
use std::{
    future::Future,
    pin::Pin,
    sync::atomic::AtomicU64,
};

pub const DEFAULT_RATE_LIMIT_SECS: u64 = 60;
const MAX_RATE_LIMIT_SECS: u64 = 300;
const FAST_FAIL_COOLDOWN: Duration = Duration::from_secs(5);
const DEFAULT_RETRY_BASE: Duration = Duration::from_millis(250);
const MAX_GET_RETRIES: u32 = 2;

pub(crate) const MAX_GET_CACHE_ENTRIES: usize = 128;
pub(crate) const MAX_GET_CACHE_BYTES: usize = 16 * 1024 * 1024;
const LIBRARY_SONGS_FALLBACK_TTL: Duration = Duration::from_secs(60);

pub type TokenRefresher =
    Arc<dyn Fn() -> Pin<Box<dyn Future<Output = Option<Tokens>> + Send>> + Send + Sync>;

#[derive(Clone)]
pub(super) struct AuthHeaders {
    pub developer: HeaderValue,
    pub user: HeaderValue,
    pub generation: u64,
}

impl AuthHeaders {
    pub(super) fn from_tokens(tokens: &Tokens, generation: u64) -> Result<Self, ApiError> {
        if tokens.developer_token.is_empty() || tokens.media_user_token.is_empty() {
            return Err(ApiError::NoSession);
        }
        let mut developer = HeaderValue::from_str(&format!("Bearer {}", tokens.developer_token))
            .map_err(|_| ApiError::Authorization)?;
        let mut user =
            HeaderValue::from_str(&tokens.media_user_token).map_err(|_| ApiError::Authorization)?;
        developer.set_sensitive(true);
        user.set_sensitive(true);
        Ok(Self {
            developer,
            user,
            generation,
        })
    }
}

#[derive(Clone)]
struct CachedGet {
    bytes: Arc<Vec<u8>>,
    expires_at: Instant,
    last_used: u64,
    approx_bytes: usize,
    user_scoped: bool,
}

/// Bounded LRU cache for GET responses with TTL and user-scoped invalidation.
pub(super) struct GetCache {
    entries: HashMap<String, CachedGet>,
    max_entries: usize,
    max_bytes: usize,
    total_bytes: usize,
    user_epoch: u64,
    tick: u64,
}

impl Default for GetCache {
    fn default() -> Self {
        Self::with_limits(MAX_GET_CACHE_ENTRIES, MAX_GET_CACHE_BYTES)
    }
}

impl GetCache {
    pub(super) fn with_limits(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            entries: HashMap::new(),
            max_entries,
            max_bytes,
            total_bytes: 0,
            user_epoch: 0,
            tick: 0,
        }
    }

    pub(super) fn get(&mut self, key: &str, now: Instant) -> Option<Arc<Vec<u8>>> {
        let expired = self
            .entries
            .get(key)
            .is_some_and(|entry| entry.expires_at <= now);
        if expired {
            if let Some(removed) = self.entries.remove(key) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.approx_bytes);
            }
            return None;
        }
        let entry = self.entries.get_mut(key)?;
        self.tick = self.tick.wrapping_add(1);
        entry.last_used = self.tick;
        Some(entry.bytes.clone())
    }

    pub(super) fn insert(
        &mut self,
        key: String,
        bytes: Arc<Vec<u8>>,
        ttl: Duration,
        user_scoped: bool,
        now: Instant,
    ) {
        let approx_bytes = key.len().saturating_add(bytes.len()).saturating_add(64);
        if approx_bytes > self.max_bytes || self.max_entries == 0 {
            return;
        }
        if let Some(old) = self.entries.remove(&key) {
            self.total_bytes = self.total_bytes.saturating_sub(old.approx_bytes);
        }
        // Purge expired entries first.
        let mut expired_bytes = 0usize;
        self.entries.retain(|_, v| {
            let keep = v.expires_at > now;
            if !keep {
                expired_bytes = expired_bytes.saturating_add(v.approx_bytes);
            }
            keep
        });
        self.total_bytes = self.total_bytes.saturating_sub(expired_bytes);

        // Evict least-recently-used entries until both entry count and byte caps fit.
        while self.entries.len() >= self.max_entries
            || self.total_bytes.saturating_add(approx_bytes) > self.max_bytes
        {
            let Some(lru_key) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            if let Some(removed) = self.entries.remove(&lru_key) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.approx_bytes);
            }
        }

        self.tick = self.tick.wrapping_add(1);
        self.total_bytes = self.total_bytes.saturating_add(approx_bytes);
        self.entries.insert(
            key,
            CachedGet {
                bytes,
                expires_at: now + ttl,
                last_used: self.tick,
                approx_bytes,
                user_scoped,
            },
        );
    }

    pub(super) fn invalidate_user_scoped(&mut self) {
        self.user_epoch = self.user_epoch.wrapping_add(1);
        let mut freed = 0usize;
        self.entries.retain(|_, v| {
            let keep = !v.user_scoped;
            if !keep {
                freed = freed.saturating_add(v.approx_bytes);
            }
            keep
        });
        self.total_bytes = self.total_bytes.saturating_sub(freed);
    }

    pub(super) fn invalidate_containing(&mut self, needle: &str) {
        let mut freed = 0usize;
        self.entries.retain(|k, v| {
            let keep = !k.contains(needle);
            if !keep {
                freed = freed.saturating_add(v.approx_bytes);
            }
            keep
        });
        self.total_bytes = self.total_bytes.saturating_sub(freed);
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    pub(super) fn bytes(&self) -> usize {
        self.total_bytes
    }
}

/// Formats the full `Error::source` chain without URLs, tokens or cookies.
pub(super) fn format_error_chain(err: &reqwest::Error) -> String {
    let raw = err.to_string();
    let mut out = raw
        .split_once(" for url (")
        .map_or(raw.as_str(), |(head, _)| head)
        .to_owned();
    let mut source = std::error::Error::source(err);
    while let Some(cause) = source {
        out.push_str(": ");
        out.push_str(&cause.to_string());
        source = cause.source();
    }
    out
}

/// Parses an HTTP `Retry-After` header (integer seconds or RFC 2822 / IMF-fixdate).
pub(crate) fn parse_retry_after(raw: &str, now_unix_secs: i64) -> Option<Duration> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(secs) = trimmed.parse::<u64>() {
        return Some(Duration::from_secs(secs.clamp(1, MAX_RATE_LIMIT_SECS)));
    }
    if let Ok(dt) =
        time::OffsetDateTime::parse(trimmed, &time::format_description::well_known::Rfc2822)
    {
        let delta = (dt.unix_timestamp() - now_unix_secs).max(1) as u64;
        return Some(Duration::from_secs(delta.clamp(1, MAX_RATE_LIMIT_SECS)));
    }
    None
}

/// Computes a safe cache TTL from HTTP response headers for a GET request path.
pub(crate) fn response_cache_ttl(
    headers: &reqwest::header::HeaderMap,
    path: &str,
) -> Option<Duration> {
    if path.contains("/ratings")
        || path.contains("/pins")
        || path.contains("/next-tracks")
        || path.contains("/account")
        || path.contains("/import")
    {
        return None;
    }
    let mut max_age = None;
    for header in headers.get_all(reqwest::header::CACHE_CONTROL) {
        let cc = header.to_str().ok()?;
        let lower = cc.to_ascii_lowercase();
        for part in lower.split(',') {
            let directive = part.trim();
            if directive == "no-store" || directive == "no-cache" {
                return None;
            }
            if let Some(val) = directive.strip_prefix("max-age=") {
                let secs = val.trim().trim_matches('"').parse::<u64>().ok()?;
                max_age = Some(secs.min(max_age.unwrap_or(1800)));
            }
        }
    }
    if let Some(secs) = max_age {
        return (secs > 0).then(|| Duration::from_secs(secs));
    }
    if path.ends_with("/me/library/songs") {
        return Some(LIBRARY_SONGS_FALLBACK_TTL);
    }
    None
}

fn is_transient_status(status: StatusCode) -> bool {
    matches!(
        status,
        StatusCode::BAD_GATEWAY | StatusCode::SERVICE_UNAVAILABLE | StatusCode::GATEWAY_TIMEOUT
    )
}

fn is_transient_network(err: &reqwest::Error) -> bool {
    err.is_connect() || err.is_timeout() || err.is_request() || err.is_body()
}

fn retry_delay(base: Duration, attempt: u32) -> Duration {
    let shift = attempt.min(4);
    let backoff = base.saturating_mul(1u32 << shift);
    let jitter_ms = if backoff.is_zero() {
        0
    } else {
        let cap = (backoff.as_millis() as u64 / 3).max(1);
        rand::random::<u64>() % cap
    };
    backoff + Duration::from_millis(jitter_ms)
}

impl Catalog {
    #[cfg(test)]
    pub async fn open(client: Client, tokens: Tokens) -> Result<Self, ApiError> {
        Self::open_with_refresher(client, tokens, None).await
    }

    pub async fn open_with_refresher(
        client: Client,
        tokens: Tokens,
        token_refresher: Option<TokenRefresher>,
    ) -> Result<Self, ApiError> {
        let auth = AuthHeaders::from_tokens(&tokens, 1)?;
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
            auth: std::sync::RwLock::new(auth),
            token_refresh: tokio::sync::Mutex::default(),
            token_refresher,
            rate_limit_until: Mutex::default(),
            get_cache: Mutex::default(),
            retry_base: DEFAULT_RETRY_BASE,
            store: String::new(),
            language: None,
            languages: Vec::new(),
            pages: Mutex::default(),
            releases: Default::default(),
            search_index: Default::default(),
            playlist_load: tokio::sync::Mutex::default(),
            playlist_write: tokio::sync::Mutex::default(),
            library_songs_load: tokio::sync::Mutex::default(),
            library_generation: AtomicU64::new(1),
            playlist_generation: AtomicU64::new(1),
            library_cache,
            cache_folder,
            favorites: Mutex::default(),
        };
        let stores: Envelope = catalog.get(&["me", "storefront"], &[]).await?;
        let storefront = stores
            .data
            .into_iter()
            .find(|store| valid_store(&store.id))
            .ok_or(ApiError::Invalid)?;
        catalog.store = storefront.id;
        catalog.language = storefront.attributes.default_language_tag;
        catalog.languages = storefront.attributes.supported_language_tags;
        Ok(catalog)
    }

    pub(super) fn auth_headers(&self) -> AuthHeaders {
        self.auth
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Waits for a short shared 429 cooldown or fails fast when a longer cooldown is active.
    pub(super) async fn check_rate_limit(&self) -> Result<(), ApiError> {
        loop {
            let until = *self.rate_limit_until.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let Some(remaining) = until.and_then(|t| t.checked_duration_since(Instant::now())) else {
                return Ok(());
            };
            if remaining > FAST_FAIL_COOLDOWN {
                return Err(ApiError::RateLimited);
            }
            // A concurrent 429 can extend the deadline while this task sleeps.
            tokio::time::sleep(remaining).await;
        }
    }

    pub(super) fn record_rate_limit(&self, headers: &reqwest::header::HeaderMap) -> Duration {
        let now_secs = time::OffsetDateTime::now_utc().unix_timestamp();
        let wait = headers
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .and_then(|text| parse_retry_after(text, now_secs))
            .unwrap_or(Duration::from_secs(DEFAULT_RATE_LIMIT_SECS));
        let deadline = Instant::now() + wait;
        let mut guard = self.rate_limit_until.lock().unwrap();
        if guard.is_none_or(|existing| deadline > existing) {
            *guard = Some(deadline);
        }
        wait
    }

    /// Single-flight token refresh on `401 Unauthorized`: concurrent callers wait on one
    /// mutex and reuse the freshly refreshed tokens without issuing duplicate refreshes.
    pub(super) async fn refresh_tokens_single_flight(&self, seen_generation: u64) -> bool {
        let Some(refresher) = self.token_refresher.clone() else {
            return false;
        };
        let _guard = self.token_refresh.lock().await;
        if self.auth_headers().generation > seen_generation {
            return true;
        }
        let Some(new_tokens) = (refresher)().await else {
            return false;
        };
        let next_gen = seen_generation.saturating_add(1);
        let Ok(next_auth) = AuthHeaders::from_tokens(&new_tokens, next_gen) else {
            return false;
        };
        {
            let mut guard = self
                .auth
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if guard.user != next_auth.user {
                self.invalidate_get_cache_user_scoped();
            }
            *guard = next_auth;
        }
        true
    }

    pub(crate) fn invalidate_get_cache_user_scoped(&self) {
        self.get_cache.lock().unwrap().invalidate_user_scoped();
    }

    pub(super) fn invalidate_get_cache_containing(&self, needle: &str) {
        self.get_cache
            .lock()
            .unwrap()
            .invalidate_containing(needle);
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
        if !track.in_catalog() {
            return None;
        }
        let store = if valid_store(&track.store) {
            &track.store
        } else {
            &self.store
        };
        let artists: Envelope = self
            .get(&["catalog", store, "songs", &track.id, "artists"], &[])
            .await
            .ok()?;
        let names = artists
            .data
            .iter()
            .map(|artist| artist.attributes.name.trim())
            .filter(|name| !name.is_empty());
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
            page = self.get_url_cached(url, &[]).await?;
        }
        Err(ApiError::Invalid)
    }

    pub(super) async fn get<T: serde::de::DeserializeOwned>(
        &self,
        path: &[&str],
        query: &[(&str, &str)],
    ) -> Result<T, ApiError> {
        self.get_url_cached(endpoint(path)?, query).await
    }

    pub(super) async fn get_url_cached<T: serde::de::DeserializeOwned>(
        &self,
        url: Url,
        query: &[(&str, &str)],
    ) -> Result<T, ApiError> {
        let mut full_url = url.clone();
        if !query.is_empty() {
            full_url.query_pairs_mut().extend_pairs(query.iter().copied());
        }
        let cache_key = full_url.as_str().to_owned();
        let now = Instant::now();
        let (cached, epoch) = {
            let mut cache = self.get_cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            (cache.get(&cache_key, now), cache.user_epoch)
        };
        if let Some(cached) = cached {
            return serde_json::from_slice(&cached).map_err(|_| ApiError::Invalid);
        }
        let user_scoped = full_url.path().starts_with("/v1/me/");
        let response = self.request(Method::GET, url, query).await?;
        let ttl = response_cache_ttl(response.headers(), full_url.path());
        let bytes = limited_body(response, 12 * 1024 * 1024).await?;
        let decoded = serde_json::from_slice(&bytes).map_err(|_| ApiError::Invalid)?;
        if let Some(ttl) = ttl {
            // A GET started before logout or a mutation must not refill the cache.
            let mut cache = self.get_cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if user_scoped && cache.user_epoch != epoch {
                return Ok(decoded);
            }
            cache.insert(
                cache_key,
                Arc::new(bytes),
                ttl,
                user_scoped,
                Instant::now(),
            );
        }
        Ok(decoded)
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
        let idempotent = method == Method::GET;
        let max_attempts = if idempotent { MAX_GET_RETRIES + 1 } else { 1 };
        let mut refreshed_auth = false;
        let mut attempt = 0u32;

        loop {
            self.check_rate_limit().await?;
            let auth = self.auth_headers();
            let mut req = self.authorized_with(method.clone(), url.clone(), &auth).query(query);
            if method != Method::GET {
                // A POST without a body (a station's next songs) needs its length, or the CDN in
                // front of the API answers `411 Length Required`.
                req = req
                    .header(reqwest::header::CONTENT_LENGTH, "0")
                    .body(Vec::new());
            }

            let response = match req.send().await {
                Ok(response) => response,
                Err(error) => {
                    let detail = format_error_chain(&error);
                    crate::journal::warn(
                        "catalog",
                        format!("{method} {} failed: {detail}", url.path()),
                    );
                    if idempotent && attempt + 1 < max_attempts && is_transient_network(&error) {
                        tokio::time::sleep(retry_delay(self.retry_base, attempt)).await;
                        attempt += 1;
                        continue;
                    }
                    return Err(network_error(error));
                }
            };

            let status = response.status();
            if idempotent && status == StatusCode::UNAUTHORIZED && !refreshed_auth {
                refreshed_auth = true;
                if self.refresh_tokens_single_flight(auth.generation).await {
                    continue;
                }
            }

            if status == StatusCode::TOO_MANY_REQUESTS {
                let wait = self.record_rate_limit(response.headers());
                crate::journal::warn(
                    "catalog",
                    format!("{method} {} rate-limited (429), cooldown {}s", url.path(), wait.as_secs()),
                );
                if idempotent && wait <= FAST_FAIL_COOLDOWN && attempt + 1 < max_attempts {
                    tokio::time::sleep(wait).await;
                    attempt += 1;
                    continue;
                }
                return Err(ApiError::RateLimited);
            }

            if is_transient_status(status) && idempotent && attempt + 1 < max_attempts {
                crate::journal::warn(
                    "catalog",
                    format!("{method} {} answered {status}, retrying", url.path()),
                );
                tokio::time::sleep(retry_delay(self.retry_base, attempt)).await;
                attempt += 1;
                continue;
            }

            if !status.is_success() {
                crate::journal::warn("catalog", format!("{method} {} answered {status}", url.path()));
            }
            return checked_response(response);
        }
    }

    pub(super) fn authorized(&self, method: Method, url: Url) -> reqwest::RequestBuilder {
        let auth = self.auth_headers();
        self.authorized_with(method, url, &auth)
    }

    fn authorized_with(
        &self,
        method: Method,
        url: Url,
        auth: &AuthHeaders,
    ) -> reqwest::RequestBuilder {
        self.client
            .request(method, url)
            .header("Authorization", auth.developer.clone())
            .header("Music-User-Token", auth.user.clone())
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

#[cfg(test)]
pub(super) mod resilience_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    pub(in crate::catalog) fn mock_catalog(refresher: Option<TokenRefresher>) -> Arc<Catalog> {
        let tokens = Tokens {
            developer_token: "old-dev".into(),
            media_user_token: "old-user".into(),
        };
        Arc::new(Catalog {
            client: Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(5))
                .build()
                .unwrap(),
            auth: std::sync::RwLock::new(AuthHeaders::from_tokens(&tokens, 1).unwrap()),
            token_refresh: tokio::sync::Mutex::default(),
            token_refresher: refresher,
            rate_limit_until: Mutex::default(),
            get_cache: Mutex::default(),
            retry_base: Duration::from_millis(5),
            store: "us".into(),
            language: None,
            languages: vec![],
            pages: Mutex::default(),
            releases: Default::default(),
            search_index: Default::default(),
            playlist_load: tokio::sync::Mutex::default(),
            playlist_write: tokio::sync::Mutex::default(),
            library_songs_load: tokio::sync::Mutex::default(),
            library_generation: AtomicU64::new(1),
            playlist_generation: AtomicU64::new(1),
            library_cache: std::env::temp_dir().join("juniper-resilience-test.json"),
            cache_folder: None,
            favorites: Mutex::default(),
        })
    }

    async fn start_mock_server<F>(handler: F) -> (Url, tokio::task::JoinHandle<()>)
    where
        F: Fn(String) -> String + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handler = Arc::new(handler);
        let task = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let handler = handler.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                    let resp = handler(req);
                    let _ = socket.write_all(resp.as_bytes()).await;
                    let _ = socket.shutdown().await;
                });
            }
        });
        let url = Url::parse(&format!("http://{addr}/v1/me/test")).unwrap();
        (url, task)
    }

    #[tokio::test]
    async fn home_shelves_prefer_personal_mixes_and_keep_partial_results() {
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = requests.clone();
        let (url, server) = start_mock_server(move |req| {
            let path = req.split_whitespace().nth(1).unwrap().to_owned();
            seen.lock().unwrap().push(path.clone());
            if path.ends_with("/missing/contents") {
                return "HTTP/1.1 404 Missing\r\nContent-Length: 0\r\n\r\n".into();
            }
            let body = r#"{"data":[{"id":"missing"},
                {"relationships":{"contents":{"data":[{"type":"unknown"}]}}},
                {"attributes":{"title":{"stringForDisplay":"For you"}},"relationships":{"contents":{"data":[
                    {"type":"playlists","id":"pl.1","attributes":{"name":"Mix"}},
                    {"type":"stations","id":"ra.2","attributes":{"name":"Station"}},
                    {"type":"songs","id":"3","attributes":{"name":"Song"}}
                ]}}}]}"#;
            format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len())
        }).await;
        let groups = mock_catalog(None).home_shelves(url.join("/media").unwrap(), url).await.unwrap();
        server.abort();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].title, "For you");
        assert_eq!(groups[0].collections.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["pl.1", "ra.2"]);
        assert_eq!(groups[0].tracks[0].id, "3");
        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 2);
        for param in ["include=contents", "editorialVideo", "name=listen-now", "platform=web", "with=library", "stations"] {
            assert!(requests[0].contains(param), "{param}");
        }
        assert_eq!(requests[1], "/v1/me/test/missing/contents");
    }

    #[tokio::test]
    async fn home_shelves_fall_back_in_order_without_replaying_denied_requests() {
        for (code, expected) in [(200, None), (403, Some(ApiError::Authorization)), (429, Some(ApiError::RateLimited))] {
            let requests = Arc::new(Mutex::new(Vec::new()));
            let seen = requests.clone();
            let (url, server) = start_mock_server(move |req| {
                let path = req.split_whitespace().nth(1).unwrap().to_owned();
                seen.lock().unwrap().push(path.clone());
                if code != 200 {
                    return format!("HTTP/1.1 {code} Error\r\nRetry-After: 60\r\nContent-Length: 0\r\n\r\n");
                }
                let body = if path.contains("listen-now") {
                    r#"{"data":[]}"#
                } else if path.contains("editorialVideo") {
                    "{"
                } else {
                    r#"{"data":[{"relationships":{"contents":{"data":[{"type":"songs","id":"42"}]}}}]}"#
                };
                format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len())
            }).await;
            let result = mock_catalog(None).home_shelves(url.join("/media").unwrap(), url).await;
            server.abort();
            let requests = requests.lock().unwrap();
            if let Some(err) = expected {
                assert_eq!(result.err(), Some(err));
                assert_eq!(requests.len(), 1);
            } else {
                assert_eq!(result.unwrap()[0].tracks[0].id, "42");
                assert_eq!(requests.len(), 3);
                assert!(requests[1].starts_with("/media?"));
                assert!(!requests[1].contains("listen-now"));
                assert_eq!(requests[2], "/v1/me/test?include=contents");
            }
        }
    }

    #[tokio::test]
    async fn qa_status_codes_and_truncated_bodies_recover_without_replaying_writes() {
        for (code, expected) in [
            (401, ApiError::Authorization), (403, ApiError::Authorization),
            (404, ApiError::Unavailable), (500, ApiError::Unavailable),
            (502, ApiError::Unavailable), (503, ApiError::Unavailable), (504, ApiError::Unavailable),
        ] {
            let hits = Arc::new(AtomicUsize::new(0));
            let count = hits.clone();
            let (url, server) = start_mock_server(move |_| {
                match count.fetch_add(1, Ordering::SeqCst) {
                    0 => format!("HTTP/1.1 {code} Error\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"),
                    1 => "HTTP/1.1 200 OK\r\nContent-Length: 80\r\nConnection: close\r\n\r\n{".into(),
                    _ => "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}".into(),
                }
            }).await;
            let catalog = mock_catalog(None);
            assert_eq!(catalog.request(Method::POST, url.clone(), &[]).await.unwrap_err(), expected);
            assert_eq!(hits.load(Ordering::SeqCst), 1);
            let truncated = catalog.request(Method::GET, url.clone(), &[]).await.unwrap();
            assert!(limited_body(truncated, 128).await.is_err());
            let healthy = catalog.request(Method::GET, url, &[]).await.unwrap();
            assert_eq!(limited_body(healthy, 2).await.unwrap(), b"{}");
            assert_eq!(hits.load(Ordering::SeqCst), 3);
            server.abort();
        }
    }

    #[tokio::test]
    async fn concurrent_401_triggers_single_token_refresh_and_retries_all_requests() {
        let refresh_calls = Arc::new(AtomicUsize::new(0));
        let refresh_counter = refresh_calls.clone();
        let refresher: TokenRefresher = Arc::new(move || {
            let counter = refresh_counter.clone();
            Box::pin(async move {
                counter.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(25)).await;
                Some(Tokens {
                    developer_token: "fresh-dev".into(),
                    media_user_token: "fresh-user".into(),
                })
            })
        });
        let catalog = mock_catalog(Some(refresher));
        let (url, server) = start_mock_server(|req| {
            let lower = req.to_ascii_lowercase();
            if lower.contains("authorization: bearer fresh-dev") {
                "HTTP/1.1 200 OK\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}".into()
            } else {
                "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into()
            }
        })
        .await;

        let mut handles = Vec::new();
        for _ in 0..5 {
            let cat = catalog.clone();
            let u = url.clone();
            handles.push(tokio::spawn(async move {
                cat.request(Method::GET, u, &[]).await.map(|r| r.status())
            }));
        }
        for handle in handles {
            assert_eq!(handle.await.unwrap(), Ok(StatusCode::OK));
        }
        assert_eq!(
            refresh_calls.load(Ordering::SeqCst),
            1,
            "5 concurrent 401 responses must execute strictly 1 token refresh"
        );
        server.abort();
    }

    #[tokio::test]
    async fn rate_limit_429_sets_shared_cooldown_and_blocks_followups() {
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_srv = hits.clone();
        let (url, server) = start_mock_server(move |_| {
            hits_srv.fetch_add(1, Ordering::SeqCst);
            "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 30\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into()
        })
        .await;

        let catalog = mock_catalog(None);
        assert_eq!(
            catalog.request(Method::GET, url.clone(), &[]).await.unwrap_err(),
            ApiError::RateLimited
        );
        // Second call must fail fast without hitting the mock server again.
        assert_eq!(
            catalog.request(Method::GET, url, &[]).await.unwrap_err(),
            ApiError::RateLimited
        );
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        server.abort();
    }

    #[test]
    fn retry_after_parses_seconds_and_http_dates() {
        assert_eq!(parse_retry_after("12", 1_700_000_000), Some(Duration::from_secs(12)));
        assert_eq!(parse_retry_after("0", 1_700_000_000), Some(Duration::from_secs(1)));
        assert_eq!(parse_retry_after("9999", 1_700_000_000), Some(Duration::from_secs(MAX_RATE_LIMIT_SECS)));
        // RFC 2822 timestamp 45s after now:
        let target = time::OffsetDateTime::from_unix_timestamp(1_700_000_045).unwrap();
        let formatted = target
            .format(&time::format_description::well_known::Rfc2822)
            .unwrap();
        assert_eq!(parse_retry_after(&formatted, 1_700_000_000), Some(Duration::from_secs(45)));
        assert_eq!(parse_retry_after("not-a-date", 1_700_000_000), None);
    }

    #[tokio::test]
    async fn client_errors_and_unauthorized_writes_are_not_replayed() {
        for (method, status) in [(Method::GET, 400), (Method::GET, 404),
                                 (Method::POST, 401), (Method::DELETE, 401)] {
            let hits = Arc::new(AtomicUsize::new(0));
            let count = hits.clone();
            let (url, server) = start_mock_server(move |_| {
                count.fetch_add(1, Ordering::SeqCst);
                format!("HTTP/1.1 {status} Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            }).await;
            let catalog = mock_catalog(Some(Arc::new(|| panic!("unexpected refresh"))));
            assert!(catalog.request(method, url, &[]).await.is_err());
            assert_eq!(hits.load(Ordering::SeqCst), 1);
            server.abort();
        }
    }

    #[tokio::test]
    async fn malformed_and_pre_logout_responses_do_not_poison_cache() {
        let catalog = mock_catalog(None);
        let other = catalog.clone();
        let hits = AtomicUsize::new(0);
        let (url, server) = start_mock_server(move |_| {
            let body = match hits.fetch_add(1, Ordering::SeqCst) {
                0 => "{?",
                1 => { other.invalidate_get_cache_user_scoped(); "12" }
                _ => "34",
            };
            format!("HTTP/1.1 200 OK\r\nCache-Control: max-age=60\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{body}")
        }).await;
        for expected in [Err(ApiError::Invalid), Ok(12), Ok(34), Ok(34)] {
            assert_eq!(catalog.get_url_cached::<u32>(url.clone(), &[]).await, expected);
        }
        server.abort();
    }

    #[tokio::test]
    async fn waiting_requests_respect_an_extended_cooldown() {
        let catalog = mock_catalog(None);
        *catalog.rate_limit_until.lock().unwrap() = Some(Instant::now() + Duration::from_millis(25));
        let (result, ()) = tokio::join!(biased; catalog.check_rate_limit(), async {
            *catalog.rate_limit_until.lock().unwrap() = Some(Instant::now() + Duration::from_secs(60));
        });
        assert_eq!(result, Err(ApiError::RateLimited));
    }

    #[tokio::test]
    async fn transient_503_retries_get_but_never_retries_post() {
        let get_hits = Arc::new(AtomicUsize::new(0));
        let get_srv = get_hits.clone();
        let (get_url, get_server) = start_mock_server(move |_| {
            let n = get_srv.fetch_add(1, Ordering::SeqCst);
            if n < 2 {
                "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into()
            } else {
                "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}".into()
            }
        })
        .await;

        let catalog = mock_catalog(None);
        let ok = catalog.request(Method::GET, get_url, &[]).await.unwrap();
        assert_eq!(ok.status(), StatusCode::OK);
        assert_eq!(get_hits.load(Ordering::SeqCst), 3);
        get_server.abort();

        let post_hits = Arc::new(AtomicUsize::new(0));
        let post_srv = post_hits.clone();
        let (post_url, post_server) = start_mock_server(move |_| {
            post_srv.fetch_add(1, Ordering::SeqCst);
            "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into()
        })
        .await;

        assert_eq!(
            catalog.request(Method::POST, post_url, &[]).await.unwrap_err(),
            ApiError::Unavailable
        );
        assert_eq!(post_hits.load(Ordering::SeqCst), 1, "unsafe POST must not retry on 503");
        post_server.abort();
    }

    #[test]
    fn get_cache_enforces_lru_entry_and_byte_caps_and_user_scoped_invalidation() {
        let mut cache = GetCache::with_limits(3, 400);
        let now = Instant::now();
        let ttl = Duration::from_secs(60);

        cache.insert("public-a".into(), Arc::new(vec![b'a'; 50]), ttl, false, now);
        cache.insert("user-b".into(), Arc::new(vec![b'b'; 50]), ttl, true, now);
        cache.insert("user-c".into(), Arc::new(vec![b'c'; 50]), ttl, true, now);
        assert_eq!(cache.len(), 3);

        // Touch public-a so user-b becomes the LRU entry.
        assert!(cache.get("public-a", now).is_some());
        cache.insert("public-d".into(), Arc::new(vec![b'd'; 50]), ttl, false, now);
        assert_eq!(cache.len(), 3);
        assert!(cache.get("user-b", now).is_none(), "LRU entry evicted by entry cap");
        assert!(cache.get("public-a", now).is_some());

        // Byte cap evicts older entries when a larger payload arrives.
        cache.insert("big-e".into(), Arc::new(vec![b'e'; 200]), ttl, false, now);
        assert!(cache.bytes() <= 400);
        assert!(cache.get("big-e", now).is_some());

        // User-scoped invalidation clears /v1/me entries while preserving public catalog entries.
        cache.insert("user-me".into(), Arc::new(vec![b'u'; 40]), ttl, true, now);
        assert!(cache.get("user-me", now).is_some());
        cache.invalidate_user_scoped();
        assert!(cache.get("user-me", now).is_none());
        assert!(cache.get("big-e", now).is_some());

        // Expired entries are not returned.
        let past = now + Duration::from_secs(120);
        assert!(cache.get("big-e", past).is_none());
    }

    #[test]
    fn cache_control_skips_sensitive_endpoints_and_no_store() {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(reqwest::header::CACHE_CONTROL, HeaderValue::from_static("max-age=120"));
        assert_eq!(
            response_cache_ttl(&headers, "/v1/catalog/us/albums/1"),
            Some(Duration::from_secs(120))
        );
        assert_eq!(response_cache_ttl(&headers, "/v1/me/ratings/songs/1"), None);
        assert_eq!(response_cache_ttl(&headers, "/v1/me/library/pins"), None);
        headers.append(reqwest::header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        assert_eq!(response_cache_ttl(&headers, "/v1/catalog/us/albums/1"), None);
        headers.insert(reqwest::header::CACHE_CONTROL, HeaderValue::from_static("max-age=2"));
        assert_eq!(response_cache_ttl(&headers, "/v1/me/test"), Some(Duration::from_secs(2)));

        headers.insert(reqwest::header::CACHE_CONTROL, HeaderValue::from_static("no-store, max-age=120"));
        assert_eq!(response_cache_ttl(&headers, "/v1/catalog/us/albums/1"), None);

        let empty = reqwest::header::HeaderMap::new();
        assert_eq!(
            response_cache_ttl(&empty, "/v1/me/library/songs"),
            Some(LIBRARY_SONGS_FALLBACK_TTL)
        );
    }

    #[tokio::test]
    async fn single_flight_library_load_reuses_fresh_cache_and_bumps_generation_on_mutation() {
        let catalog = mock_catalog(None);
        let initial_gen = catalog.library_generation.load(Ordering::Acquire);
        let page = Arc::new(Page {
            groups: vec![Group {
                title: "Songs".into(),
                tracks: vec![Track {
                    id: "1".into(),
                    title: "Demo".into(),
                    ..Track::default()
                }],
                collections: Vec::new(),
            }],
            collection: None,
        });
        catalog.remember(ViewQuery::LibrarySongs, page.clone());

        // Concurrent calls under single-flight mutex all reuse the fresh cached snapshot.
        let (a, b, c) = tokio::join!(
            catalog.library_songs(),
            catalog.library_songs(),
            catalog.library_songs(),
        );
        assert!(Arc::ptr_eq(&a.unwrap(), &page));
        assert!(Arc::ptr_eq(&b.unwrap(), &page));
        assert!(Arc::ptr_eq(&c.unwrap(), &page));

        // Library mutation bumps generation and invalidates user-scoped GET cache entries.
        catalog.get_cache.lock().unwrap().insert(
            "https://api.music.apple.com/v1/me/library/songs".into(),
            Arc::new(b"{}".to_vec()),
            Duration::from_secs(60),
            true,
            Instant::now(),
        );
        catalog.forget_library(FavoriteKind::Song, None).await;
        assert!(catalog.library_generation.load(Ordering::Acquire) > initial_gen);
        assert!(catalog.get_cache.lock().unwrap().get("https://api.music.apple.com/v1/me/library/songs", Instant::now()).is_none());
    }
}
