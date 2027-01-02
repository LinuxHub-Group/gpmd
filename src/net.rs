//! Lean `gpui::http_client::HttpClient` implementation backed by `ureq` (`rustls` + `webpki-roots`).
//!
//! Designed specifically for `mdview`:
//! - Strictly allows only `http://` and `https://` requests.
//! - Honors `HTTP_PROXY` / `HTTPS_PROXY` / `ALL_PROXY` environment variables via `ureq`'s
//!   `proxy-from-env` feature.
//! - Enforces a bounded concurrency limit (max 8 concurrent outbound requests) and bounded
//!   response body cap (32 MiB) so large documents with dozens of online images never spike
//!   OS threads or memory.
//! - Retains a strictly bounded LRU cache (`64` entries / `16 MiB` total, `<= 8 MiB` per entry)
//!   so scrolling back and forth across remote images inside GPUI's virtualized `list()` never
//!   re-fetches them over the network.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::io::Read;
use std::pin::Pin;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use gpui::http_client::{
    http::{HeaderName, HeaderValue, Method, Request, Response, StatusCode},
    AsyncBody, HttpClient, RedirectPolicy, RequestTimeout, Url,
};
use gpui::Result as GpuiResult;

fn http_err(msg: impl Into<String>) -> std::io::Error {
    std::io::Error::other(msg.into())
}

/// Default request timeout when callers omit a [`RequestTimeout`] extension.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(20);
/// Hard upper bound on per-request timeout.
const MAX_TIMEOUT: Duration = Duration::from_secs(60);
/// Hard cap on response body size read from any single HTTP response (matches GPUI's 32 MiB cap).
const MAX_RESPONSE_BYTES: usize = 32 * 1024 * 1024;
/// Maximum number of concurrent outbound HTTP fetches.
const MAX_CONCURRENT_REQUESTS: usize = 8;
/// Maximum number of redirects followed when `RedirectPolicy::FollowAll` is requested.
const MAX_REDIRECTS: u32 = 10;

/// Maximum cached GET responses in [`HttpResponseCache`].
const HTTP_CACHE_MAX_ENTRIES: usize = 64;
/// Total cached response byte budget (16 MiB).
const HTTP_CACHE_MAX_BYTES: usize = 16 * 1024 * 1024;
/// Single response size limit eligible for caching (8 MiB).
const HTTP_CACHE_MAX_ENTRY_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone)]
struct CachedHttpResponse {
    status: StatusCode,
    headers: Vec<(HeaderName, HeaderValue)>,
    body: Arc<[u8]>,
}

/// Strictly bounded LRU response cache so scrolling a document with online images never
/// re-downloads already-fetched URLs when GPUI virtualizes off-screen list items.
#[derive(Default)]
struct HttpResponseCache {
    entries: HashMap<String, CachedHttpResponse>,
    lru: VecDeque<String>,
    total_bytes: usize,
}

impl HttpResponseCache {
    fn get(&mut self, url: &str) -> Option<CachedHttpResponse> {
        let entry = self.entries.get(url)?.clone();
        self.touch_lru(url);
        Some(entry)
    }

    fn insert(&mut self, url: String, entry: CachedHttpResponse) {
        let size = entry.body.len();
        if size > HTTP_CACHE_MAX_ENTRY_BYTES {
            return;
        }
        if let Some(old) = self.entries.remove(&url) {
            self.total_bytes = self.total_bytes.saturating_sub(old.body.len());
            if let Some(pos) = self.lru.iter().position(|k| k == &url) {
                self.lru.remove(pos);
            }
        }
        while self.entries.len() >= HTTP_CACHE_MAX_ENTRIES
            || self.total_bytes.saturating_add(size) > HTTP_CACHE_MAX_BYTES
        {
            let Some(oldest) = self.lru.pop_front() else {
                break;
            };
            if let Some(removed) = self.entries.remove(&oldest) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.body.len());
            }
        }
        self.total_bytes = self.total_bytes.saturating_add(size);
        self.lru.push_back(url.clone());
        self.entries.insert(url, entry);
    }

    fn touch_lru(&mut self, url: &str) {
        if self.lru.back().is_some_and(|k| k == url) {
            return;
        }
        if let Some(pos) = self.lru.iter().position(|k| k == url) {
            self.lru.remove(pos);
        }
        self.lru.push_back(url.to_string());
    }
}

/// Simple counting semaphore bounding concurrent blocking `ureq` threads.
struct RequestSemaphore {
    active: Mutex<usize>,
    ready: Condvar,
    limit: usize,
}

impl RequestSemaphore {
    fn new(limit: usize) -> Self {
        Self {
            active: Mutex::new(0),
            ready: Condvar::new(),
            limit,
        }
    }

    fn acquire(self: &Arc<Self>) -> SemaphorePermit {
        let mut guard = self
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        while *guard >= self.limit {
            guard = self
                .ready
                .wait(guard)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
        *guard += 1;
        SemaphorePermit {
            sem: Arc::clone(self),
        }
    }
}

struct SemaphorePermit {
    sem: Arc<RequestSemaphore>,
}

impl Drop for SemaphorePermit {
    fn drop(&mut self) {
        let mut guard = self
            .sem
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = guard.saturating_sub(1);
        self.sem.ready.notify_one();
    }
}

/// GPUI [`HttpClient`] implementation for `mdview` remote Markdown images.
pub struct MdViewHttpClient {
    user_agent: HeaderValue,
    cache: Arc<Mutex<HttpResponseCache>>,
    semaphore: Arc<RequestSemaphore>,
}

impl MdViewHttpClient {
    pub fn new() -> Self {
        let ua = format!("mdview/{}", env!("CARGO_PKG_VERSION"));
        let user_agent = HeaderValue::from_str(&ua)
            .unwrap_or_else(|_| HeaderValue::from_static("mdview"));
        Self {
            user_agent,
            cache: Arc::new(Mutex::new(HttpResponseCache::default())),
            semaphore: Arc::new(RequestSemaphore::new(MAX_CONCURRENT_REQUESTS)),
        }
    }
}

impl Default for MdViewHttpClient {
    fn default() -> Self {
        Self::new()
    }
}

fn is_allowed_http_url(uri: &str) -> bool {
    let lower = uri.trim().to_ascii_lowercase();
    (lower.starts_with("https://") && uri.trim().len() > "https://".len())
        || (lower.starts_with("http://") && uri.trim().len() > "http://".len())
}

fn build_response(
    status: StatusCode,
    headers: &[(HeaderName, HeaderValue)],
    body: Vec<u8>,
) -> GpuiResult<Response<AsyncBody>> {
    let mut builder = Response::builder().status(status);
    if let Some(map) = builder.headers_mut() {
        for (name, value) in headers {
            map.append(name.clone(), value.clone());
        }
    }
    builder
        .body(AsyncBody::from(body))
        .map_err(|err| http_err(format!("failed to build HTTP response: {err}")).into())
}

struct RawHttpResponse {
    status: StatusCode,
    headers: Vec<(HeaderName, HeaderValue)>,
    body: Vec<u8>,
}

fn execute_ureq_request(
    method: &Method,
    uri: &str,
    headers: &[(String, String)],
    user_agent: &str,
    timeout: Duration,
    redirects: u32,
) -> GpuiResult<RawHttpResponse> {
    let agent = ureq::AgentBuilder::new()
        .timeout(timeout)
        .redirects(redirects)
        .user_agent(user_agent)
        .try_proxy_from_env(true)
        .build();

    let mut req = agent.request(method.as_str(), uri);
    let mut has_accept = false;
    for (name, value) in headers {
        if name.eq_ignore_ascii_case("accept") {
            has_accept = true;
        }
        req = req.set(name, value);
    }
    if !has_accept {
        req = req.set("Accept", "image/*,*/*;q=0.8");
    }

    let response = match req.call() {
        Ok(resp) => resp,
        Err(ureq::Error::Status(_, resp)) => resp,
        Err(ureq::Error::Transport(err)) => {
            return Err(http_err(format!("network error fetching {uri}: {err}")).into());
        }
    };

    let status = StatusCode::from_u16(response.status())
        .map_err(|err| http_err(format!("invalid HTTP status {}: {err}", response.status())))?;

    let mut resp_headers = Vec::new();
    for name in response.headers_names() {
        if let Ok(header_name) = HeaderName::from_bytes(name.as_bytes()) {
            for value in response.all(&name) {
                if let Ok(header_val) = HeaderValue::from_str(value) {
                    resp_headers.push((header_name.clone(), header_val));
                }
            }
        }
    }

    let mut body = Vec::new();
    response
        .into_reader()
        .take((MAX_RESPONSE_BYTES + 1) as u64)
        .read_to_end(&mut body)
        .map_err(|err| http_err(format!("error reading HTTP body from {uri}: {err}")))?;
    if body.len() > MAX_RESPONSE_BYTES {
        return Err(http_err(format!(
            "HTTP response from {uri} exceeded {MAX_RESPONSE_BYTES} byte limit"
        ))
        .into());
    }

    Ok(RawHttpResponse {
        status,
        headers: resp_headers,
        body,
    })
}

impl HttpClient for MdViewHttpClient {
    fn user_agent(&self) -> Option<&HeaderValue> {
        Some(&self.user_agent)
    }

    fn proxy(&self) -> Option<&Url> {
        None
    }

    fn send(
        &self,
        req: Request<AsyncBody>,
    ) -> Pin<Box<dyn Future<Output = GpuiResult<Response<AsyncBody>>> + Send + 'static>> {
        let uri = req.uri().to_string();
        if !is_allowed_http_url(&uri) {
            return Box::pin(async move {
                Err(http_err(format!(
                    "blocked non-HTTP(S) request in mdview HttpClient: {uri}"
                ))
                .into())
            });
        }

        let method = req.method().clone();
        let timeout = req
            .extensions()
            .get::<RequestTimeout>()
            .map(|t| t.0.clamp(Duration::from_secs(1), MAX_TIMEOUT))
            .unwrap_or(DEFAULT_TIMEOUT);
        let redirects = match req.extensions().get::<RedirectPolicy>() {
            Some(RedirectPolicy::NoFollow) => 0,
            Some(RedirectPolicy::FollowLimit(n)) => (*n).min(MAX_REDIRECTS),
            Some(RedirectPolicy::FollowAll) | None => MAX_REDIRECTS,
        };
        let headers: Vec<(String, String)> = req
            .headers()
            .iter()
            .filter_map(|(name, val)| {
                val.to_str()
                    .ok()
                    .map(|s| (name.as_str().to_string(), s.to_string()))
            })
            .collect();

        if method == Method::GET {
            let cached = self
                .cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .get(&uri);
            if let Some(hit) = cached {
                return Box::pin(async move {
                    build_response(hit.status, &hit.headers, hit.body.to_vec())
                });
            }
        }

        let user_agent = self
            .user_agent
            .to_str()
            .unwrap_or("mdview")
            .to_string();
        let cache = Arc::clone(&self.cache);
        let semaphore = Arc::clone(&self.semaphore);

        let (tx, rx) = async_channel::bounded(1);
        std::thread::Builder::new()
            .name("mdview-http".into())
            .spawn(move || {
                let _permit = semaphore.acquire();
                let outcome =
                    execute_ureq_request(&method, &uri, &headers, &user_agent, timeout, redirects)
                        .and_then(|raw| {
                            if method == Method::GET && raw.status.is_success() {
                                let entry = CachedHttpResponse {
                                    status: raw.status,
                                    headers: raw.headers.clone(),
                                    body: Arc::from(raw.body.as_slice()),
                                };
                                cache
                                    .lock()
                                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                                    .insert(uri.clone(), entry);
                            }
                            build_response(raw.status, &raw.headers, raw.body)
                        });
                let _ = tx.send_blocking(outcome);
            })
            .ok();

        Box::pin(async move {
            rx.recv()
                .await
                .map_err(|_| http_err("HTTP worker thread terminated unexpectedly"))?
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowed_http_url_accepts_only_http_and_https() {
        assert!(is_allowed_http_url("https://example.com/a.png"));
        assert!(is_allowed_http_url("http://127.0.0.1:8080/img.svg"));
        assert!(is_allowed_http_url("HTTPS://CDN.EXAMPLE.COM/pic.webp"));
        assert!(!is_allowed_http_url("file:///etc/passwd"));
        assert!(!is_allowed_http_url("ftp://example.com/a.png"));
        assert!(!is_allowed_http_url("data:image/png;base64,AAA"));
        assert!(!is_allowed_http_url("https://"));
        assert!(!is_allowed_http_url(""));
    }

    #[test]
    fn http_response_cache_evicts_lru_and_respects_entry_limit() {
        let mut cache = HttpResponseCache::default();
        let make = |bytes: usize| CachedHttpResponse {
            status: StatusCode::OK,
            headers: Vec::new(),
            body: Arc::from(vec![0u8; bytes]),
        };

        // Oversized single entry is ignored cleanly.
        cache.insert("huge".into(), make(HTTP_CACHE_MAX_ENTRY_BYTES + 1));
        assert!(cache.get("huge").is_none());
        assert_eq!(cache.total_bytes, 0);

        // Insert 3 entries of 6 MiB each -> total cap is 16 MiB, so inserting 3rd evicts 1st.
        let six_mb = 6 * 1024 * 1024;
        cache.insert("a".into(), make(six_mb));
        cache.insert("b".into(), make(six_mb));
        assert!(cache.get("a").is_some()); // Touch `a` so `b` becomes LRU!
        cache.insert("c".into(), make(six_mb));
        assert!(cache.get("a").is_some());
        assert!(cache.get("b").is_none());
        assert!(cache.get("c").is_some());
        assert_eq!(cache.total_bytes, 12 * 1024 * 1024);
    }
}
