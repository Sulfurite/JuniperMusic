//! The `network` permission: HTTPS requests to the hosts a package lists in `plugin.json`
//! (docs/plugins.md, "Network"). Every request is checked here before it leaves: the host must
//! be on the package's list, the address HTTPS on port 443, never an IP literal or a name of the
//! local network, and a name that resolves into a private range is refused too. Requests go out
//! from a client of their own, without cookies, without the app's tokens or headers, and with a
//! timeout, a response cap and a rate limit per package.

use crate::i18n::{t, tf};
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::{BTreeMap, VecDeque},
    net::IpAddr,
    time::{Duration, Instant},
};

pub(super) use reqwest::Url;

/// The most hosts a package may list.
pub(super) const MAX_HOSTS: usize = 16;
/// How long one request may take, from connecting to the last byte of the body.
pub(super) const TIMEOUT: Duration = Duration::from_secs(10);
/// The largest response body a package gets.
pub(super) const MAX_RESPONSE: usize = 1024 * 1024;
/// Requests a package may make in [`WINDOW`].
pub(super) const PER_MINUTE: usize = 32;
const WINDOW: Duration = Duration::from_secs(60);
const MAX_HEADERS: usize = 32;
const MAX_HEADER_VALUE: usize = 4096;
const MAX_REDIRECTS: usize = 5;

/// Top-level domains that never name a public HTTPS site.
const LOCAL_SUFFIXES: [&str; 9] = ["localhost", "local", "internal", "lan", "home", "corp", "arpa", "invalid", "test"];

/// Headers the transport sets itself, or that would carry state between packages and sites.
const FORBIDDEN_HEADERS: [&str; 12] = [
    "host",
    "cookie",
    "cookie2",
    "content-length",
    "transfer-encoding",
    "connection",
    "keep-alive",
    "upgrade",
    "te",
    "trailer",
    "expect",
    "proxy-authorization",
];

/// A domain name of the public internet, in lower case: at least two labels of `[a-z0-9-]`,
/// a top-level domain with a letter in it, nothing of the local network.
fn valid_domain(domain: &str) -> bool {
    let labels = domain.split('.').collect::<Vec<_>>();
    domain.len() <= 253
        && labels.len() >= 2
        && labels.iter().all(|label| {
            (1..=63).contains(&label.len())
                && label.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
                && !label.starts_with('-')
                && !label.ends_with('-')
        })
        && labels.last().is_some_and(|tld| tld.bytes().any(|byte| byte.is_ascii_lowercase()) && !LOCAL_SUFFIXES.contains(tld))
}

/// An entry of the manifest's `network` list: `host.example.com`, or `*.example.com` for every
/// subdomain of `example.com` (not `example.com` itself).
pub(super) fn valid_pattern(pattern: &str) -> bool {
    match pattern.strip_prefix("*.") {
        Some(domain) => valid_domain(domain),
        None => valid_domain(pattern),
    }
}

/// Whether `host` (lower case, as a parsed URL has it) is on the list.
pub(super) fn host_allowed(patterns: &[String], host: &str) -> bool {
    let host = host.strip_suffix('.').unwrap_or(host);
    patterns.iter().any(|pattern| match pattern.strip_prefix("*.") {
        Some(domain) => host.strip_suffix(domain).is_some_and(|sub| sub.len() > 1 && sub.ends_with('.')),
        None => host == pattern,
    })
}

/// Checks an address against the package's list: HTTPS, the default port, a listed domain.
pub(super) fn check_url(patterns: &[String], url: &Url) -> Result<(), String> {
    if url.scheme() != "https" {
        return Err(tf("только https: {}", &[&url.scheme()]));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(t("логин и пароль в адресе не разрешены").into());
    }
    if url.port().is_some() {
        return Err(t("разрешён только порт 443").into());
    }
    let Some(host) = url.domain() else {
        return Err(if url.host_str().is_some() { t("IP-адреса не разрешены, только имена сайтов") } else { t("в адресе нет сайта") }.into());
    };
    if !valid_domain(host.strip_suffix('.').unwrap_or(host)) {
        return Err(tf("сайт {} не из интернета", &[&host]));
    }
    if !host_allowed(patterns, host) {
        return Err(tf("сайта {} нет в списке network пакета", &[&host]));
    }
    Ok(())
}

pub(super) fn parse_url(patterns: &[String], text: &str) -> Result<Url, String> {
    if text.len() > 8192 {
        return Err(t("адрес длиннее 8 КБ").into());
    }
    let url = Url::parse(text).map_err(|error| tf("адрес «{}»: {}", &[&text.chars().take(80).collect::<String>(), &error]))?;
    check_url(patterns, &url)?;
    Ok(url)
}

/// Addresses a package may reach: not loopback, private, link-local, shared, multicast or any
/// other range that stays inside a network.
pub(super) fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, ..] = ip.octets();
            !(ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || ip.is_unspecified()
                || ip.is_broadcast()
                || ip.is_documentation()
                || ip.is_multicast()
                || a == 0
                || (a == 100 && (64..128).contains(&b))
                || (a == 198 && (b == 18 || b == 19))
                || a >= 240
                || (a == 192 && b == 0 && ip.octets()[2] == 0))
        }
        IpAddr::V6(ip) => {
            if let Some(v4) = ip.to_ipv4_mapped() {
                return is_public(IpAddr::V4(v4));
            }
            let first = ip.segments()[0];
            !(ip.is_loopback()
                || ip.is_unspecified()
                || ip.is_multicast()
                || (first & 0xfe00) == 0xfc00
                || (first & 0xffc0) == 0xfe80
                || (first == 0x2001 && ip.segments()[1] == 0x0db8)
                || (first == 0x0064 && ip.segments()[1] == 0xff9b))
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Method {
    Get,
    Post,
}

/// A request a package made, checked.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Request {
    pub method: Method,
    pub url: Url,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRequest {
    #[serde(default)]
    method: Option<String>,
    url: String,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    #[serde(default)]
    body: String,
}

/// Reads and checks the JSON of an `http` call.
pub(super) fn parse_request(patterns: &[String], json: &str) -> Result<Request, String> {
    let raw: RawRequest = serde_json::from_str(json).map_err(|error| tf("запрос: {}", &[&error]))?;
    let method = match raw.method.as_deref().unwrap_or("GET") {
        "GET" => Method::Get,
        "POST" => Method::Post,
        other => return Err(tf("метод {}: только GET и POST", &[&other])),
    };
    let url = parse_url(patterns, &raw.url)?;
    if raw.headers.len() > MAX_HEADERS {
        return Err(tf("не больше {} заголовков", &[&MAX_HEADERS]));
    }
    let mut headers = Vec::new();
    for (name, value) in raw.headers {
        let lower = name.to_ascii_lowercase();
        if FORBIDDEN_HEADERS.contains(&lower.as_str()) || lower.starts_with("proxy-") || lower.starts_with("sec-") {
            return Err(tf("заголовок {} ставит Juniper", &[&name]));
        }
        if reqwest::header::HeaderName::from_bytes(lower.as_bytes()).is_err()
            || value.len() > MAX_HEADER_VALUE
            || reqwest::header::HeaderValue::from_str(&value).is_err()
        {
            return Err(tf("заголовок {}: недопустимое имя или значение", &[&name]));
        }
        headers.push((lower, value));
    }
    if method == Method::Get && !raw.body.is_empty() {
        return Err(t("у GET нет тела").into());
    }
    Ok(Request { method, url, headers, body: raw.body })
}

/// What a package gets back: the status, headers and body, or why the request did not complete.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Response {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub body: String,
    /// A request that never got a response (no connection, a timeout, a refused redirect)
    /// comes back with status 0 and the reason.
    pub error: Option<String>,
}

impl Response {
    pub fn failed(reason: impl Into<String>) -> Self {
        Self { error: Some(reason.into()), ..Self::default() }
    }

    pub fn to_json(&self) -> Vec<u8> {
        let mut value = json!({"status": self.status, "headers": self.headers, "body": self.body});
        if let Some(error) = &self.error {
            value["error"] = error.clone().into();
        }
        serde_json::to_vec(&value).unwrap_or_default()
    }
}

/// Requests a package made in the last minute.
#[derive(Debug, Default)]
pub(super) struct Limiter {
    times: VecDeque<Instant>,
}

impl Limiter {
    pub fn admit(&mut self, now: Instant) -> Result<(), String> {
        while self.times.front().is_some_and(|time| now.duration_since(*time) >= WINDOW) {
            self.times.pop_front();
        }
        if self.times.len() >= PER_MINUTE {
            return Err(tf("больше {} запросов в минуту", &[&PER_MINUTE]));
        }
        self.times.push_back(now);
        Ok(())
    }
}

/// Resolves names as the system does and drops every address that is not public, so a listed
/// name pointed at the local network leads nowhere.
struct PublicOnly;

impl reqwest::dns::Resolve for PublicOnly {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        Box::pin(resolve_public(name.as_str().to_owned()))
    }
}

async fn resolve_public(host: String) -> Result<reqwest::dns::Addrs, Box<dyn std::error::Error + Send + Sync>> {
    let addresses = tokio::net::lookup_host((host.as_str(), 0)).await?;
    let public = addresses.filter(|address| is_public(address.ip())).collect::<Vec<_>>();
    if public.is_empty() {
        return Err(tf("{} ведёт во внутреннюю сеть или не найден", &[&host]).into());
    }
    Ok(Box::new(public.into_iter()))
}

/// The client a package's requests go out on, on the package's own thread.
pub(super) struct Client {
    runtime: tokio::runtime::Runtime,
    client: reqwest::Client,
}

impl Client {
    pub fn new(patterns: &[String]) -> Result<Self, String> {
        Self::build(patterns, true)
    }

    /// `https_only` is off only in the tests, which talk to a plain local server.
    fn build(patterns: &[String], https_only: bool) -> Result<Self, String> {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|error| error.to_string())?;
        let patterns = patterns.to_vec();
        let redirects = reqwest::redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() >= MAX_REDIRECTS {
                return attempt.error(t("слишком много перенаправлений"));
            }
            match check_url(&patterns, attempt.url()) {
                Ok(()) => attempt.follow(),
                Err(reason) => attempt.error(tf("перенаправление отклонено: {}", &[&reason])),
            }
        });
        let client = reqwest::Client::builder()
            .https_only(https_only)
            .timeout(TIMEOUT)
            .connect_timeout(TIMEOUT)
            .redirect(redirects)
            .referer(false)
            .user_agent("JuniperMusic-Plugin/1")
            .dns_resolver(std::sync::Arc::new(PublicOnly))
            .build()
            .map_err(|error| error.to_string())?;
        Ok(Self { runtime, client })
    }

    /// Makes the request, blocking the calling (package) thread until it is done.
    pub fn fetch(&self, request: &Request) -> Response {
        self.runtime.block_on(async {
            match self.send(request).await {
                Ok(response) => response,
                Err(reason) => Response::failed(reason),
            }
        })
    }

    async fn send(&self, request: &Request) -> Result<Response, String> {
        let method = match request.method {
            Method::Get => reqwest::Method::GET,
            Method::Post => reqwest::Method::POST,
        };
        let mut builder = self.client.request(method, request.url.clone());
        for (name, value) in &request.headers {
            builder = builder.header(name.as_str(), value.as_str());
        }
        if request.method == Method::Post {
            builder = builder.body(request.body.clone());
        }
        let describe = |error: reqwest::Error| {
            let error = error.without_url();
            let mut text = error.to_string();
            let mut source = std::error::Error::source(&error);
            while let Some(inner) = source {
                text.push_str(": ");
                text.push_str(&inner.to_string());
                source = inner.source();
            }
            text
        };
        let mut response = builder.send().await.map_err(describe)?;
        if response.content_length().is_some_and(|length| length > MAX_RESPONSE as u64) {
            return Err(tf("ответ больше {} КБ", &[&(MAX_RESPONSE / 1024)]));
        }
        let status = response.status().as_u16();
        let mut headers = BTreeMap::<String, String>::new();
        for (name, value) in response.headers() {
            if name == reqwest::header::SET_COOKIE {
                continue;
            }
            let value = String::from_utf8_lossy(value.as_bytes()).into_owned();
            headers
                .entry(name.as_str().to_owned())
                .and_modify(|joined| {
                    joined.push_str(", ");
                    joined.push_str(&value);
                })
                .or_insert(value);
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(describe)? {
            if body.len() + chunk.len() > MAX_RESPONSE {
                return Err(tf("ответ больше {} КБ", &[&(MAX_RESPONSE / 1024)]));
            }
            body.extend_from_slice(&chunk);
        }
        Ok(Response { status, headers, body: String::from_utf8_lossy(&body).into_owned(), error: None })
    }
}

/// Opens an address the package was allowed to open in the user's browser.
pub(super) fn open_in_browser(url: &str) {
    #[cfg(not(test))]
    let _ = webbrowser::open(url);
    #[cfg(test)]
    let _ = url;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
    };

    fn list(patterns: &[&str]) -> Vec<String> {
        patterns.iter().map(|pattern| (*pattern).to_owned()).collect()
    }

    #[test]
    fn patterns_name_public_domains() {
        for good in ["ws.audioscrobbler.com", "*.last.fm", "last.fm", "api.example.co.uk", "xn--80ak6aa92e.com"] {
            assert!(valid_pattern(good), "{good}");
        }
        for bad in [
            "", "localhost", "*.localhost", "printer.local", "*.com", "*", "127.0.0.1", "10.0.0.1", "[::1]", "Last.fm",
            "last.fm:443", "https://last.fm", "last.fm/", "-a.com", "a..com", "*.*.last.fm", "router.lan", "x.internal",
            "1.2.3.4", "host", "a_b.com",
        ] {
            assert!(!valid_pattern(bad), "{bad}");
        }
    }

    #[test]
    fn the_allowlist_matches_exact_hosts_and_subdomains() {
        let patterns = list(&["ws.audioscrobbler.com", "*.last.fm"]);
        assert!(host_allowed(&patterns, "ws.audioscrobbler.com"));
        assert!(host_allowed(&patterns, "www.last.fm"));
        assert!(host_allowed(&patterns, "a.b.last.fm"));
        assert!(host_allowed(&patterns, "www.last.fm."));
        assert!(!host_allowed(&patterns, "last.fm"), "a wildcard covers subdomains only");
        assert!(!host_allowed(&patterns, "evillast.fm"));
        assert!(!host_allowed(&patterns, "audioscrobbler.com"));
        assert!(!host_allowed(&patterns, "x.ws.audioscrobbler.com"));
        assert!(!host_allowed(&patterns, "ws.audioscrobbler.com.evil.net"));
    }

    #[test]
    fn addresses_off_the_list_or_off_https_are_refused() {
        let patterns = list(&["ws.audioscrobbler.com", "*.last.fm"]);
        assert!(parse_url(&patterns, "https://ws.audioscrobbler.com/2.0/?method=x").is_ok());
        assert!(parse_url(&patterns, "https://WWW.LAST.FM/api/auth/").is_ok());
        assert!(parse_url(&patterns, "https://ws.audioscrobbler.com:443/2.0/").is_ok(), "443 is the default port");
        for bad in [
            "http://ws.audioscrobbler.com/2.0/",
            "https://ws.audioscrobbler.com:8443/2.0/",
            "https://example.com/",
            "https://user:pass@www.last.fm/",
            "https://127.0.0.1/",
            "https://0x7f.1/",
            "https://[::1]/",
            "https://192.168.1.1/",
            "https://localhost/",
            "ftp://www.last.fm/",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "not a url",
        ] {
            assert!(parse_url(&patterns, bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn private_ranges_are_not_public() {
        for private in ["127.0.0.1", "10.1.2.3", "172.16.0.1", "192.168.0.10", "169.254.1.1", "100.64.0.1", "0.0.0.0", "::1", "fc00::1", "fe80::1", "::ffff:10.0.0.1", "224.0.0.1", "255.255.255.255"] {
            assert!(!is_public(private.parse().unwrap()), "{private}");
        }
        for public in ["8.8.8.8", "130.211.19.189", "2a00:1450:4001:80b::200e", "::ffff:8.8.8.8"] {
            assert!(is_public(public.parse().unwrap()), "{public}");
        }
    }

    #[test]
    fn requests_are_checked_before_they_leave() {
        let patterns = list(&["ws.audioscrobbler.com"]);
        let request = parse_request(
            &patterns,
            r#"{"method":"POST","url":"https://ws.audioscrobbler.com/2.0/","headers":{"Content-Type":"application/x-www-form-urlencoded"},"body":"a=1"}"#,
        )
        .unwrap();
        assert_eq!(request.method, Method::Post);
        assert_eq!(request.headers, [("content-type".to_owned(), "application/x-www-form-urlencoded".to_owned())]);
        assert_eq!(parse_request(&patterns, r#"{"url":"https://ws.audioscrobbler.com/"}"#).unwrap().method, Method::Get);
        for bad in [
            r#"{"method":"DELETE","url":"https://ws.audioscrobbler.com/"}"#,
            r#"{"url":"http://ws.audioscrobbler.com/"}"#,
            r#"{"url":"https://www.last.fm/"}"#,
            r#"{"url":"https://ws.audioscrobbler.com/","headers":{"Cookie":"a=b"}}"#,
            r#"{"url":"https://ws.audioscrobbler.com/","headers":{"Host":"evil.com"}}"#,
            r#"{"url":"https://ws.audioscrobbler.com/","headers":{"X-A":"b\r\nCookie: c"}}"#,
            r#"{"url":"https://ws.audioscrobbler.com/","body":"x"}"#,
            r#"{"url":"https://ws.audioscrobbler.com/","cookies":true}"#,
            r#"not json"#,
        ] {
            assert!(parse_request(&patterns, bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_package_makes_at_most_32_requests_a_minute() {
        let mut limiter = Limiter::default();
        let start = Instant::now();
        for second in 0..PER_MINUTE as u64 {
            limiter.admit(start + Duration::from_secs(second)).unwrap();
        }
        assert!(limiter.admit(start + Duration::from_secs(40)).is_err());
        assert!(limiter.admit(start + Duration::from_secs(59)).is_err());
        limiter.admit(start + Duration::from_secs(60)).unwrap();
        assert!(limiter.admit(start + Duration::from_secs(60)).is_err());
    }

    #[test]
    fn responses_read_as_json() {
        let response = Response { status: 200, headers: [("content-type".to_owned(), "text/plain".to_owned())].into(), body: "ок".into(), error: None };
        let json: serde_json::Value = serde_json::from_slice(&response.to_json()).unwrap();
        assert_eq!(json, json!({"status": 200, "headers": {"content-type": "text/plain"}, "body": "ок"}));
        let failed: serde_json::Value = serde_json::from_slice(&Response::failed("timeout").to_json()).unwrap();
        assert_eq!(failed["status"], 0);
        assert_eq!(failed["error"], "timeout");
    }

    /// A server on 127.0.0.1 that answers each connection with the next of `answers` (one of
    /// which may be `{echo}`: the request as the server saw it).
    fn serve(answers: Vec<Vec<u8>>) -> (u16, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for answer in answers {
                let (mut stream, _) = listener.accept().unwrap();
                stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                let mut request = Vec::new();
                let mut buffer = [0; 4096];
                loop {
                    let read = stream.read(&mut buffer).unwrap_or(0);
                    request.extend_from_slice(&buffer[..read]);
                    let text = String::from_utf8_lossy(&request);
                    if let Some(end) = text.find("\r\n\r\n") {
                        let length = text[..end]
                            .lines()
                            .find_map(|line| line.to_ascii_lowercase().strip_prefix("content-length:").map(|value| value.trim().parse::<usize>().unwrap()))
                            .unwrap_or(0);
                        if request.len() >= end + 4 + length {
                            break;
                        }
                    }
                    if read == 0 {
                        break;
                    }
                }
                let seen_text = String::from_utf8_lossy(&request).into_owned();
                let answer = if answer == b"{echo}" {
                    format!("HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nSet-Cookie: id=1\r\nX-Test: a\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{seen_text}", seen_text.len()).into_bytes()
                } else {
                    answer
                };
                seen.push(seen_text);
                let _ = stream.write_all(&answer);
            }
            seen
        });
        (port, handle)
    }

    #[test]
    fn the_transport_sends_only_what_the_package_wrote() {
        let big = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", MAX_RESPONSE + 1).into_bytes();
        let redirect = b"HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1/elsewhere\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec();
        let (port, server) = serve(vec![b"{echo}".to_vec(), big, redirect]);
        let client = Client::build(&list(&["ws.audioscrobbler.com"]), false).unwrap();
        let url = |path: &str| Url::parse(&format!("http://127.0.0.1:{port}{path}")).unwrap();
        let request = Request {
            method: Method::Post,
            url: url("/2.0/"),
            headers: vec![("content-type".into(), "application/x-www-form-urlencoded".into())],
            body: "method=track.scrobble&artist=%D0%90".into(),
        };
        let response = client.fetch(&request);
        assert_eq!(response.error, None);
        assert_eq!(response.status, 200);
        assert_eq!(response.headers.get("x-test").map(String::as_str), Some("a"));
        assert!(!response.headers.contains_key("set-cookie"), "cookies never reach the package");
        let seen = response.body.to_ascii_lowercase();
        assert!(seen.starts_with("post /2.0/ http/1.1"), "{seen}");
        assert!(seen.ends_with("method=track.scrobble&artist=%d0%90"), "{seen}");
        assert!(seen.contains("user-agent: junipermusic-plugin/1"), "{seen}");
        for header in ["cookie:", "authorization:", "media-user-token:", "referer:", "origin:"] {
            assert!(!seen.contains(header), "{header} in {seen}");
        }

        let too_big = client.fetch(&Request { method: Method::Get, url: url("/big"), headers: Vec::new(), body: String::new() });
        assert_eq!(too_big.status, 0);
        assert!(too_big.error.as_deref().is_some_and(|error| error.contains("1024 КБ")), "{too_big:?}");

        let moved = client.fetch(&Request { method: Method::Get, url: url("/moved"), headers: Vec::new(), body: String::new() });
        assert_eq!(moved.status, 0);
        assert!(moved.error.as_deref().is_some_and(|error| error.contains("перенаправление отклонено")), "{moved:?}");
        assert_eq!(server.join().unwrap().len(), 3);
    }
}
