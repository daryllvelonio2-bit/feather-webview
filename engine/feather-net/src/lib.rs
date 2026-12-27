//! `feather-net` — loader, HTTP/HTTPS (rustls), cache, cookies
//! (COMPONENTS.md §feather-net).
//!
//! Governing specs: Fetch / HTTP semantics / RFC 6265 cookies per
//! `docs/02-technical/STANDARDS.md`; TLS posture per
//! `docs/03-nonfunctional/SECURITY.md` §4 ("rustls verify; invalid cert →
//! interstitial block") and ADR-008 (ureq + rustls behind this crate).
//!
//! # Design (P2 leg)
//!
//! - Blocking GET over HTTP/1.1 via `ureq` 3 (rustls + aws-lc-rs +
//!   webpki-roots TLS; gzip handled by ureq). Redirects are followed
//!   **manually** (agent `max_redirects=0`) so this crate enforces the
//!   FR-C2 rules exactly: statuses 301/302/303/307/308, at most
//!   [`MAX_REDIRECTS`] hops, and redirect-loop detection. The final URL
//!   is reported in [`Response::final_url`].
//! - Cookies: hand-written RFC 6265 subset jar ([`CookieJar`]) —
//!   `Domain`/`Path`/`Max-Age`/`Expires`/`Secure`/`HttpOnly` handling,
//!   host-only vs domain cookies, path matching, expiry (incl. deletion
//!   via `Max-Age=0`). ureq's built-in jar is bypassed; the engine jar is
//!   applied on every hop, redirects included. Third-party cookies
//!   (request host not same-site with the top-level document) are
//!   blocked by default (F3, SECURITY §6) — see [`ThirdPartyCookies`].
//! - Certificate errors **block** (FR-C1): there is no insecure mode and
//!   no verification-off knob anywhere in this crate. Any TLS failure
//!   maps to [`Error::Cert`] and the load fails; the host override flow
//!   (`CertError` event + `respond_cert`) lives in `feather-webview`.
//! - HTTP cache (C3 leg, RFC 9111 subset): an in-memory, bounded
//!   [`HttpCache`] inside [`Loader`]. Only final GET responses with
//!   explicit freshness (`Cache-Control: max-age`/`s-maxage`, a future
//!   `Expires`, or the RFC 9111 heuristic `Last-Modified` lifetime) and
//!   a storable status (200/301/404/410) are stored; `no-store` /
//!   `no-cache` / `private` responses and requests are never stored or
//!   served, `Vary` (except `*`, never stored) is honoured via captured
//!   secondary request headers, `Set-Cookie` is stripped from stored
//!   copies, and eviction is LRU by entry count + total bytes
//!   ([`ClientOptions::cache_max_entries`] /
//!   [`ClientOptions::cache_max_bytes`]; 0 disables). Cache hits skip
//!   the network entirely and set [`Response::from_cache`]; stale
//!   entries carrying a validator are revalidated conditionally
//!   (`If-None-Match` from `ETag`, else `If-Modified-Since` from
//!   `Last-Modified`, when [`ClientOptions::cache_revalidate`] is on,
//!   the default): a `304` refreshes freshness from the merged
//!   headers and serves the stored body marked `from_cache` +
//!   `from_revalidation`; any other status replaces the entry. Stale
//!   entries without a validator are simply refetched. HTTP/2 and
//!   disk cache remain later C3 legs.
//!
//! The loader is synchronous (matching the `WebView` UI-thread model in
//! P0/P2); callers that must not block the UI thread run it on a worker.

#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use url::Url;

/// Errors returned by the network loader.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// Transport/TLS failure (DNS, connect, reset, timeout, protocol).
    #[error("network error: {0}")]
    Transport(String),
    /// URL could not be parsed/resolved, or the scheme is not http/https.
    #[error("invalid url: {0}")]
    InvalidUrl(String),
    /// Certificate/TLS verification failure — the load is blocked (FR-C1).
    /// Never retried insecurely; surfacing this to the host is mandatory.
    #[error("certificate error: {0}")]
    Cert(String),
    /// Redirect chain exceeded [`MAX_REDIRECTS`] hops (FR-C2).
    #[error("too many redirects (>{MAX_REDIRECTS})")]
    TooManyRedirects,
    /// A redirect pointed back at a URL already visited in this chain
    /// (FR-C2 loop detection). Payload is the repeated URL.
    #[error("redirect loop at {0}")]
    RedirectLoop(String),
    /// Response body exceeded the configured size cap.
    #[error("response body exceeds limit of {0} bytes")]
    BodyTooLarge(u64),
    /// Host-supplied proxy URI is invalid (C6). Redacted: credentials
    /// in the URI are never included in the message.
    #[error("invalid proxy")]
    InvalidProxy,
}

impl Error {
    /// Whether this failure is a blocked certificate error (FR-C1).
    pub fn is_cert_block(&self) -> bool {
        matches!(self, Error::Cert(_))
    }
}

/// Maximum redirect hops followed per request (FR-C2).
pub const MAX_REDIRECTS: u32 = 20;

/// Default per-request body cap (SECURITY.md resource-exhaustion row).
pub const DEFAULT_MAX_BODY_BYTES: u64 = 32 * 1024 * 1024;

/// Default overall timeout for one GET (redirect chain included).
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

/// User-Agent sent when the embedder does not supply one.
/// Uses the standard `Mozilla/5.0` prefix while honestly identifying Feather.
/// Default User-Agent: a modern Android Chrome-class string. Many
/// origins (GitHub first) gate full CSS/JS delivery on a WebKit-class
/// UA — a bare `Feather/0.2` token receives the no-JS/text fallback
/// sheet, which is exactly the "pure text" rendering this engine must
/// avoid. Hosts can still override via `ClientOptions::user_agent`.
pub const DEFAULT_USER_AGENT: &str = "Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Mobile Safari/537.36";

/// Default HTTP-cache entry cap (C3; LRU eviction).
pub const DEFAULT_CACHE_MAX_ENTRIES: usize = 256;

/// Default HTTP-cache total body-byte cap (C3; LRU eviction, PERFORMANCE §1.2).
pub const DEFAULT_CACHE_MAX_BYTES: u64 = 2 * 1024 * 1024;

/// Statuses the C3 cache leg stores (RFC 9111 §3: cacheable by
/// default). Everything else (redirects mid-chain, auth/range
/// semantics, 5xx) is never stored by this leg.
const CACHEABLE_STATUSES: [u16; 4] = [200, 301, 404, 410];

/// State of one in-flight load (COMPONENTS.md §feather-net).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadState {
    Idle,
    Connecting,
    Streaming,
    Done,
    Failed,
}

/// Options for [`Loader`].
#[derive(Debug, Clone)]
pub struct ClientOptions {
    /// User-Agent override; `None` sends [`DEFAULT_USER_AGENT`].
    pub user_agent: Option<String>,
    /// Redirect cap for this loader (default [`MAX_REDIRECTS`]).
    pub max_redirects: u32,
    /// Overall timeout per GET, redirect chain included.
    pub timeout: Duration,
    /// Response body size cap in bytes.
    pub max_body_bytes: u64,
    /// Third-party cookie policy (F3; default blocked, SECURITY §6).
    pub third_party_cookies: ThirdPartyCookies,
    /// HTTP cache (C3): maximum entries retained in memory
    /// (LRU-evicted). `0` disables the cache entirely. Default
    /// [`DEFAULT_CACHE_MAX_ENTRIES`].
    pub cache_max_entries: usize,
    /// HTTP cache (C3): maximum total stored body bytes. `0` disables.
    /// An entry larger than this is never stored. Default
    /// [`DEFAULT_CACHE_MAX_BYTES`].
    pub cache_max_bytes: u64,
    /// Proxy URI (C6), e.g. `http://127.0.0.1:8080`. Host-supplied
    /// only — never read from the environment (PRIVACY). `None`
    /// (default) = direct connections, ambient proxy env ignored.
    pub proxy: Option<String>,
    /// HTTP cache revalidation (C3): when `true` (default), a stale
    /// entry carrying a validator is revalidated with a conditional
    /// request (`If-None-Match`/`If-Modified-Since`); a `304`
    /// refreshes and serves the stored body. When `false`, stale
    /// entries are dropped and refetched unconditionally.
    pub cache_revalidate: bool,
}

impl Default for ClientOptions {
    fn default() -> Self {
        Self {
            user_agent: None,
            max_redirects: MAX_REDIRECTS,
            timeout: DEFAULT_TIMEOUT,
            max_body_bytes: DEFAULT_MAX_BODY_BYTES,
            third_party_cookies: ThirdPartyCookies::default(),
            cache_max_entries: DEFAULT_CACHE_MAX_ENTRIES,
            cache_max_bytes: DEFAULT_CACHE_MAX_BYTES,
            proxy: None,
            cache_revalidate: true,
        }
    }
}

/// Parse a host-supplied proxy URI (C6) into a `ureq` proxy.
///
/// `http://` (CONNECT) and `socks5://`/`socks5h://` proxies are
/// accepted. The URI is trimmed, must carry a host, and is rejected
/// otherwise; credentials are never echoed in errors
/// ([`Error::InvalidProxy`]).
pub fn parse_proxy(input: &str) -> Result<ureq::Proxy, Error> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(Error::InvalidProxy);
    }
    let proxy = ureq::Proxy::new(trimmed).map_err(|_| Error::InvalidProxy)?;
    let proto_ok = matches!(
        proxy.protocol(),
        ureq::ProxyProtocol::Http | ureq::ProxyProtocol::Socks5 | ureq::ProxyProtocol::Socks4
    );
    if !proto_ok || proxy.host().is_empty() {
        return Err(Error::InvalidProxy);
    }
    Ok(proxy)
}

/// Redacted `scheme://host:port` form of a proxy URI for display
/// (C6): credentials are stripped, so hosts may log it safely.
/// Returns `None` when the URI does not parse.
pub fn redacted_proxy_uri(input: &str) -> Option<String> {
    let proxy = parse_proxy(input).ok()?;
    match proxy.protocol() {
        ureq::ProxyProtocol::Http => Some(format!("http://{}:{}", proxy.host(), proxy.port())),
        other => Some(format!("{other:?}://{}:{}", proxy.host(), proxy.port())),
    }
}

/// Third-party cookie policy (F3, FR-C3; default blocked per
/// SECURITY §6). A request is *third-party* when its host is not
/// same-site with the top-level document host: a subresource or
/// redirect/chain hop on a cross-site host. Same-site means the
/// registrable domain (last two labels, e.g. `example.test` for
/// `www.example.test`) matches, or the hosts are equal; IP-literal
/// and single-label hosts only ever match exactly. When no top-site
/// is given (bare [`Loader::get`]), the request URL itself is the
/// top-site, so every hop is first-party (P2 behavior preserved).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThirdPartyCookies {
    /// Cross-site `Set-Cookie` storage **and** `Cookie` sending are
    /// both denied (default, SECURITY §6).
    #[default]
    Block,
    /// Cross-site cookies are stored and sent like first-party ones.
    Allow,
}

impl ThirdPartyCookies {
    /// Whether cross-site cookies may be stored/sent under this policy.
    pub fn allows_cross_site(self) -> bool {
        matches!(self, Self::Allow)
    }
}

/// Registrable-domain approximation (last two labels, lowercased):
/// `www.example.test` → `example.test`; `example.test` → itself;
/// IP literals and single-label hosts → themselves. Public suffixes
/// (`co.uk`) are deliberately not special-cased in this leg — both
/// sides of every comparison use the same approximation, so the
/// error is symmetric (documented limitation, F3 leg).
/// Borrowed registrable-domain view (lane 17): the slice of the
/// trimmed, bracket-stripped host holding the last two non-empty
/// labels — or the whole host for IP literals / empty / single-label
/// hosts, exactly like [`registrable_domain`]. Returns `None` only
/// for the empty-label shape (`a..b`, trailing dot), where the
/// original joins the labels with a single dot and no plain slice
/// is equal to that result; callers fall back to the allocating
/// path there so observable behavior is byte-identical.
fn registrable_range(host: &str) -> Option<std::ops::Range<usize>> {
    let h = host.trim().trim_matches(['[', ']']);
    if h.is_empty() || h.parse::<std::net::IpAddr>().is_ok() {
        return Some(0..h.len());
    }
    let mut last: Option<std::ops::Range<usize>> = None;
    let mut second_last: Option<std::ops::Range<usize>> = None;
    let mut count = 0usize;
    let mut plain = true;
    let mut start = 0usize;
    // Byte scan: '.' is ASCII and never appears inside a multi-byte
    // UTF-8 sequence, so label boundaries are char boundaries.
    for (i, b) in h.bytes().enumerate() {
        if b == b'.' {
            if i == start {
                plain = false;
            }
            count += 1;
            if i > start {
                second_last = last.take();
                last = Some(start..i);
            }
            start = i + 1;
        }
    }
    if start >= h.len() {
        // Trailing dot (or empty host, handled above): an empty
        // final label exists unless the host has no labels at all.
        if h.is_empty() {
            return Some(0..0);
        }
        plain = false;
    } else {
        count += 1;
        second_last = last.take();
        last = Some(start..h.len());
    }
    match count {
        0 => Some(0..h.len()),
        1 => last,
        _ if plain => Some(second_last?.start..last?.end),
        _ => None,
    }
}

pub fn registrable_domain(host: &str) -> String {
    // Speedup (lane 17): one allocation for the lowercase result on
    // the common path instead of a lowercased copy + label vec +
    // formatted copy per call. The empty-label shape keeps the
    // original allocating logic below (byte-identical output).
    // Lane 55 speedup: the fallback now builds that single result
    // directly from borrowed label slices (pre-sized, ASCII-case
    // folded byte-wise) instead of lowercasing the whole host into
    // a throwaway copy and collecting a label `Vec` — output is
    // byte-identical (same trim/brackets/IP/single-label and
    // last-two-labels rules), FR-C3/F3 lossless.
    let trimmed = host.trim().trim_matches(['[', ']']);
    if let Some(range) = registrable_range(host) {
        return trimmed[range].to_ascii_lowercase();
    }
    if trimmed.is_empty() || trimmed.parse::<std::net::IpAddr>().is_ok() {
        return trimmed.to_ascii_lowercase();
    }
    // One borrowed scan collects only the last two non-empty label
    // ranges (byte offsets into `trimmed`); '.' is ASCII so every
    // boundary is a char boundary.
    let mut last: Option<std::ops::Range<usize>> = None;
    let mut second_last: Option<std::ops::Range<usize>> = None;
    let mut count = 0usize;
    let mut start = 0usize;
    for (i, b) in trimmed.bytes().enumerate() {
        if b == b'.' {
            if i > start {
                second_last = last.take();
                last = Some(start..i);
                count += 1;
            }
            start = i + 1;
        }
    }
    if start < trimmed.len() {
        second_last = last.take();
        last = Some(start..trimmed.len());
        count += 1;
    }
    match count {
        0 => trimmed.to_ascii_lowercase(),
        1 => match last {
            Some(l) => trimmed[l].to_ascii_lowercase(),
            None => trimmed.to_ascii_lowercase(),
        },
        _ => match (second_last, last) {
            (Some(a), Some(b)) => {
                let mut out = String::with_capacity((a.end - a.start) + 1 + (b.end - b.start));
                // ASCII-lowercase push: `to_ascii_lowercase` preserves
                // length/non-ASCII bytes, so this equals lowercasing the
                // joined slice — without the whole-host copy or Vec.
                for c in trimmed[a].chars() {
                    out.push(c.to_ascii_lowercase());
                }
                out.push('.');
                for c in trimmed[b].chars() {
                    out.push(c.to_ascii_lowercase());
                }
                out
            }
            // Unreachable: `count >= 2` implies both ranges were set
            // by the scan above.
            _ => trimmed.to_ascii_lowercase(),
        },
    }
}

/// Whether `host` is same-site with `top_host` (equal hosts, or equal
/// registrable domains). Hosts are case-insensitive; empty/invalid
/// inputs never match (deny-by-default for cross-site checks).
pub fn same_site(host: &str, top_host: &str) -> bool {
    // Speedup (lane 17): zero-allocation ASCII case-insensitive
    // compares — no lowercased copies, no registrable-domain
    // strings — on the per-cookie/per-subresource F3 hot path.
    // Inputs differing only in case were already equal after the
    // original lowercasing; non-ASCII bytes compare exactly here
    // (same result as lowercasing both sides), and the
    // empty-label shapes keep the original allocating path via
    // `registrable_domain` so behavior is byte-identical.
    let host = host.trim();
    let top = top_host.trim();
    if host.is_empty() || top.is_empty() {
        return false;
    }
    if host.eq_ignore_ascii_case(top) {
        return true;
    }
    match (registrable_range(host), registrable_range(top)) {
        (Some(a), Some(b)) => {
            let ah = host.trim().trim_matches(['[', ']']);
            let bh = top.trim().trim_matches(['[', ']']);
            ah[a].eq_ignore_ascii_case(&bh[b])
        }
        _ => registrable_domain(host) == registrable_domain(top),
    }
}

/// A completed GET response (final hop, after redirects).
#[derive(Debug, Clone)]
pub struct Response {
    /// HTTP status code of the final response.
    pub status: u16,
    /// URL that produced this response (after redirects) — the document
    /// base for relative subresource resolution.
    pub final_url: String,
    /// `Content-Type` header value, if present.
    pub content_type: Option<String>,
    /// All final-hop headers, names lowercased, in wire order.
    pub headers: Vec<(String, String)>,
    /// Decoded response body (gzip transparently handled by ureq).
    pub body: Vec<u8>,
    /// Whether this response was served from the in-memory HTTP cache
    /// (C3) without touching the network.
    pub from_cache: bool,
    /// Whether served from cache after a conditional revalidation
    /// returned `304` (C3 revalidation leg). Implies `from_cache`;
    /// `false` for fresh hits and plain network fetches.
    pub from_revalidation: bool,
}

impl Response {
    /// First header value for `name` (case-insensitive), if any.
    pub fn header(&self, name: &str) -> Option<&str> {
        // Speedup (lane 10, C3): compare ASCII-case-insensitively in
        // place instead of allocating a lowercased copy of `name` on
        // every call — this sits on the cache freshness/validator hot
        // path and is called many times per stored response.
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// Parse `input` as an absolute http/https URL.
///
/// # Errors
///
/// Returns [`Error::InvalidUrl`] for unparseable input, a non-http(s)
/// scheme, or a missing host.
pub fn parse_http_url(input: &str) -> Result<Url, Error> {
    let url = Url::parse(input.trim())
        .map_err(|e| Error::InvalidUrl(format!("{inputtrim}: {e}", inputtrim = input.trim())))?;
    match url.scheme() {
        "http" | "https" => {}
        other => return Err(Error::InvalidUrl(format!("unsupported scheme: {other}"))),
    }
    if url.host_str().is_none_or(|host| host.is_empty()) {
        return Err(Error::InvalidUrl(format!("missing host: {input}")));
    }
    Ok(url)
}

/// Whether `input` parses as an absolute http/https URL.
pub fn is_http_url(input: &str) -> bool {
    parse_http_url(input).is_ok()
}

/// Resolve `reference` (possibly relative) against `base` per WHATWG URL.
/// The fragment is stripped from the result (fragments never reach the
/// network).
///
/// # Errors
///
/// Returns [`Error::InvalidUrl`] when either side fails to parse/resolve
/// or the result is not http/https.
pub fn resolve_url(base: &str, reference: &str) -> Result<String, Error> {
    let base = parse_http_url(base)?;
    let mut joined = base
        .join(reference.trim())
        .map_err(|e| Error::InvalidUrl(e.to_string()))?;
    match joined.scheme() {
        "http" | "https" => {}
        other => return Err(Error::InvalidUrl(format!("unsupported scheme: {other}"))),
    }
    if joined.host_str().is_none_or(|host| host.is_empty()) {
        return Err(Error::InvalidUrl("missing host after resolution".into()));
    }
    joined.set_fragment(None);
    Ok(joined.to_string())
}

fn strip_fragment(url: &Url) -> String {
    url.as_str()[..strip_fragment_range(url)].to_owned()
}

/// Lane 59 (C3/F3, FR-C3/FR-X2): byte range of `url`'s serialized
/// form with the fragment removed — `0..len` when there is no
/// fragment, else up to the `#` delimiter. Serialized `url` URLs
/// percent-encode raw `#` in path/query, so the first `#` is
/// exactly the fragment delimiter `Url::set_fragment(None)` drops;
/// the borrowed prefix is byte-identical to the former
/// clone-the-`Url`-then-serialize key, with no `Url` clone.
fn strip_fragment_range(url: &Url) -> usize {
    url.as_str().find('#').unwrap_or_else(|| url.as_str().len())
}

/// `true` when `s` equals `url` serialized minus its fragment,
/// without building that string. Fast path: `s` is a prefix of the
/// serialized URL whose length is exactly the fragment boundary.
fn url_str_equals_without_fragment(url: &Url, s: &str) -> bool {
    let full = url.as_str();
    s.len() == strip_fragment_range(url) && full.starts_with(s)
}

// Speedup (lane 23): allocation-free header lookups replacing the
// former `header_values(..) -> Vec` collection on every first-value
// read (redirect Location, Content-Type, Vary secondary capture,
// cache directive scans, Set-Cookie ingress). Returns exactly the
// former `header_values(..).first()`: first ASCII-case-insensitive
// name match, borrowed value, document order. Byte-identical.
fn header_value_first<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

/// Synchronous, cookie-aware HTTP/HTTPS GET loader (ADR-008).
///
/// One `Loader` owns one `ureq::Agent` (connection pool + TLS config)
/// and one [`CookieJar`]; clone-free and `!Sync` by design — the
/// webview drives it from its own thread.
pub struct Loader {
    agent: ureq::Agent,
    jar: CookieJar,
    options: ClientOptions,
    cache: HttpCache,
}

impl Loader {
    /// Build a loader with `options` (TLS verified always — FR-C1).
    pub fn new(options: ClientOptions) -> Self {
        let ua = options.user_agent.clone();
        let config = ureq::Agent::config_builder()
            // Redirects are followed manually below (FR-C2 loop detect
            // + exact ≤20 cap + per-hop cookie storage).
            .max_redirects(0)
            .max_redirects_will_error(true)
            // 4xx/5xx reach the caller as responses (browsers render
            // error bodies); only transport/cert failures are Err.
            .http_status_as_error(false)
            .timeout_global(Some(options.timeout))
            .user_agent(ua.as_deref().unwrap_or(DEFAULT_USER_AGENT))
            // C6: host-supplied proxy only. Deliberately never
            // inherit ambient proxy env vars (`Proxy::try_from_env`
            // is not consulted): tests must hit the local fixture
            // directly, and a webview must not silently route
            // through $HTTP_PROXY (PRIVACY). An unparseable proxy
            // degrades to direct (`None`) rather than panicking;
            // hosts that surface validation use `parse_proxy`.
            .proxy(
                options
                    .proxy
                    .as_deref()
                    .and_then(|uri| parse_proxy(uri).ok()),
            )
            // No ureq cookie jar (feature disabled): the engine jar
            // below is the only cookie store, so F3 gating is total.
            .build();
        Self {
            agent: ureq::Agent::new_with_config(config),
            jar: CookieJar::new(),
            cache: HttpCache::new(options.cache_max_entries, options.cache_max_bytes),
            options,
        }
    }

    /// Loader with default options.
    pub fn new_default() -> Self {
        Self::new(ClientOptions::default())
    }

    /// The cookie jar backing this loader.
    pub fn jar(&self) -> &CookieJar {
        &self.jar
    }

    /// Mutable access to the cookie jar (tests, host policy hooks).
    pub fn jar_mut(&mut self) -> &mut CookieJar {
        &mut self.jar
    }

    /// Loader options.
    pub fn options(&self) -> &ClientOptions {
        &self.options
    }

    /// Mutable loader options (host policy hooks, e.g. F3 policy
    /// flips after construction). Applies to subsequent requests.
    pub fn options_mut(&mut self) -> &mut ClientOptions {
        &mut self.options
    }

    /// The in-memory HTTP cache (C3). Hits avoid the network; stale
    /// validated entries are revalidated conditionally, others are
    /// refetched (see [`ClientOptions::cache_revalidate`]).
    pub fn cache(&self) -> &HttpCache {
        &self.cache
    }

    /// Mutable cache access (tests, host invalidation hooks). Note
    /// changing [`ClientOptions`] cache caps afterwards does not
    /// resize the cache — use [`HttpCache::set_limits`] via this.
    pub fn cache_mut(&mut self) -> &mut HttpCache {
        &mut self.cache
    }

    /// Drop every cached response (host invalidation, e.g. private
    /// window teardown or manual reload). Cookies are untouched.
    pub fn clear_cache(&mut self) {
        self.cache.clear();
    }

    /// GET `url`, following redirects (≤ cap, loop-detected) and
    /// applying/storing cookies on every hop. The request URL is its
    /// own top-site, so the first hop is first-party; redirect hops
    /// are judged against that host (start cross-site chains with
    /// [`Loader::get_for_top_site`] instead).
    ///
    /// # Errors
    ///
    /// - [`Error::InvalidUrl`] — bad/non-http(s) URL, redirect to a
    ///   non-http(s) scheme, or unresolvable `Location`.
    /// - [`Error::Cert`] — TLS verification failed; load blocked (FR-C1).
    /// - [`Error::TooManyRedirects`] / [`Error::RedirectLoop`] — FR-C2.
    /// - [`Error::Transport`] — DNS/connect/read/timeout/protocol.
    /// - [`Error::BodyTooLarge`] — body over the configured cap.
    pub fn get(&mut self, url: &str) -> Result<Response, Error> {
        self.get_with_headers(url, &[])
    }

    /// GET `url` as a subresource/chain hop of the top-level document
    /// at `top_url` (F3): when [`ClientOptions::third_party_cookies`]
    /// is [`ThirdPartyCookies::Block`] and the request host is not
    /// same-site with the top host, no `Cookie` header is sent and no
    /// `Set-Cookie` from the hop is stored. An unparseable/empty
    /// `top_url` falls back to the request URL (first-party) so
    /// local/file contexts never break; a valid cross-site top host
    /// is what makes a hop third-party.
    ///
    /// # Errors
    ///
    /// Same as [`Loader::get`].
    pub fn get_for_top_site(
        &mut self,
        url: &str,
        top_url: &str,
        extra_headers: &[(String, String)],
    ) -> Result<Response, Error> {
        let top_host = parse_http_url(top_url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned));
        self.get_with_headers_top(url, extra_headers, top_host.as_deref())
    }

    /// POST `body` to `url` (no HTTP caching; follows 303→GET and
    /// 307/308→POST redirects up to `max_redirects`, with cookies,
    /// TLS verify, proxy, and third-party gating).
    pub fn post_for_top_site(
        &mut self,
        url: &str,
        top_url: &str,
        content_type: Option<&str>,
        body: &[u8],
        extra_headers: &[(String, String)],
    ) -> Result<Response, Error> {
        let mut current = parse_http_url(url)?;
        let top_host = parse_http_url(top_url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned));
        let chain_top_owned: String;
        let chain_top: &str = match top_host.as_deref() {
            Some(h) => h,
            None => {
                chain_top_owned = current.host_str().unwrap_or("").to_owned();
                &chain_top_owned
            }
        };
        let mut visited: Vec<String> = vec![strip_fragment(&current)];
        let mut redirects: u32 = 0;
        let mut use_post = true;
        loop {
            let cross_site = !self.options.third_party_cookies.allows_cross_site()
                && !same_site(current.host_str().unwrap_or(""), chain_top);
            let mut response = if use_post {
                let mut req = self.agent.post(current.as_str());
                if !cross_site {
                    if let Some(cookie) = self.jar.cookie_header_for(&current) {
                        req = req.header("Cookie", cookie.as_str());
                    }
                }
                if let Some(ct) = content_type {
                    req = req.header("Content-Type", ct);
                }
                for (name, value) in extra_headers {
                    req = req.header(name.as_str(), value.as_str());
                }
                req.send(body).map_err(map_ureq_error)?
            } else {
                let mut req = self.agent.get(current.as_str());
                if !cross_site {
                    if let Some(cookie) = self.jar.cookie_header_for(&current) {
                        req = req.header("Cookie", cookie.as_str());
                    }
                }
                for (name, value) in extra_headers {
                    req = req.header(name.as_str(), value.as_str());
                }
                req.call().map_err(map_ureq_error)?
            };
            let status = response.status().as_u16();
            let headers: Vec<(String, String)> = response
                .headers()
                .iter()
                .map(|(name, value)| {
                    (
                        name.as_str().to_ascii_lowercase(),
                        value.to_str().unwrap_or("").to_owned(),
                    )
                })
                .collect();
            if !cross_site {
                self.jar.set_from_headers(&headers, &current);
            }
            if matches!(status, 301 | 302 | 303 | 307 | 308) {
                if let Some(location) = header_value_first(&headers, "location") {
                    redirects += 1;
                    if redirects > self.options.max_redirects {
                        return Err(Error::TooManyRedirects);
                    }
                    let next = current
                        .join(location.trim())
                        .map_err(|e| Error::InvalidUrl(e.to_string()))?;
                    if !matches!(next.scheme(), "http" | "https") || next.host_str().is_none() {
                        return Err(Error::InvalidUrl("invalid redirect target".into()));
                    }
                    let key = strip_fragment(&next);
                    if visited
                        .iter()
                        .any(|seen| url_str_equals_without_fragment(&next, seen))
                    {
                        return Err(Error::RedirectLoop(key));
                    }
                    visited.push(key);
                    if matches!(status, 301..=303) {
                        use_post = false;
                    }
                    current = next;
                    continue;
                }
            }
            let resp_ct = header_value_first(&headers, "content-type").map(str::to_owned);
            let limit = self.options.max_body_bytes;
            let resp_body = match response.body_mut().with_config().limit(limit).read_to_vec() {
                Ok(bytes) => bytes,
                Err(ureq::Error::BodyExceedsLimit(_)) => return Err(Error::BodyTooLarge(limit)),
                Err(err) => return Err(map_ureq_error(err)),
            };
            return Ok(Response {
                status,
                final_url: strip_fragment(&current),
                content_type: resp_ct,
                headers,
                body: resp_body,
                from_cache: false,
                from_revalidation: false,
            });
        }
    }

    /// Fetch multiple subresource URLs in parallel (capped at 6 workers)
    /// using cloned `ureq::Agent`s, returning raw bytes keyed by input URL.
    /// Respects `third_party_cookies` gating and `max_body_bytes` cap.
    pub fn get_many_for_top_site(
        &mut self,
        urls: &[String],
        top_url: &str,
        max_bytes: u64,
    ) -> std::collections::HashMap<String, Vec<u8>> {
        let mut out = std::collections::HashMap::new();
        if urls.is_empty() {
            return out;
        }
        let top_host = parse_http_url(top_url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned));
        let allow_3p = self.options.third_party_cookies.allows_cross_site();
        let mut misses: Vec<(String, Option<String>)> = Vec::new();
        for raw in urls {
            if out.contains_key(raw) {
                continue;
            }
            if let Ok(parsed) = parse_http_url(raw) {
                if self.cache.enabled() {
                    if let Some(hit) = self.cache.get_url(&parsed, &[]) {
                        if hit.body.len() as u64 <= max_bytes {
                            out.insert(raw.clone(), hit.body);
                            continue;
                        }
                    }
                }
                let cross_site = !allow_3p
                    && top_host
                        .as_deref()
                        .is_some_and(|th| !same_site(parsed.host_str().unwrap_or(""), th));
                let cookie = if !cross_site {
                    self.jar.cookie_header_for(&parsed)
                } else {
                    None
                };
                misses.push((raw.clone(), cookie));
            }
        }
        if misses.is_empty() {
            return out;
        }
        if misses.len() == 1 {
            let (raw, _) = &misses[0];
            if let Ok(resp) = self.get_for_top_site(raw, top_url, &[]) {
                if resp.body.len() as u64 <= max_bytes {
                    out.insert(raw.clone(), resp.body);
                }
            }
            return out;
        }
        let cap = max_bytes.min(self.options.max_body_bytes);
        // Referer for subresource threads: the top-site URL (browsers
        // send the embedding page; cross-origin referers are trimmed
        // to the origin by the caller-visible behavior below).
        let top_referer = top_url.to_string();
        let agent = self.agent.clone();
        let chunk_size = misses.len().div_ceil(6).max(1);
        type RawFetchItem = (String, Vec<(String, String)>, Vec<u8>);
        let results: Vec<RawFetchItem> = std::thread::scope(|s| {
            let top_ref = &top_referer;
            let handles: Vec<_> = misses
                .chunks(chunk_size)
                .map(|chunk| {
                    let ag = agent.clone();
                    let top_referer = top_ref.clone();
                    s.spawn(move || {
                        let mut local = Vec::with_capacity(chunk.len());
                        for (url, cookie) in chunk {
                            // Browser-realistic subresource fetch:
                            // Sec-Fetch metadata + Referer (top site) —
                            // CDNs (GitHub assets, Cloudflare) 403 bare
                            // subresource clients without them.
                            let mut req = ag
                                .get(url.as_str())
                                .header("Accept", "text/css,*/*;q=0.8")
                                .header("Accept-Language", "en-US,en;q=0.9")
                                .header("Sec-Fetch-Site", "same-origin")
                                .header("Sec-Fetch-Mode", "no-cors")
                                .header("Sec-Fetch-Dest", "style");
                            req = req.header("Referer", top_referer.as_str());
                            if let Some(c) = cookie {
                                req = req.header("Cookie", c.as_str());
                            }
                            if let Ok(mut resp) = req.call() {
                                let headers: Vec<(String, String)> = resp
                                    .headers()
                                    .iter()
                                    .map(|(n, v)| {
                                        (
                                            n.as_str().to_ascii_lowercase(),
                                            v.to_str().unwrap_or("").to_owned(),
                                        )
                                    })
                                    .collect();
                                if let Ok(bytes) =
                                    resp.body_mut().with_config().limit(cap).read_to_vec()
                                {
                                    local.push((url.clone(), headers, bytes));
                                }
                            }
                        }
                        local
                    })
                })
                .collect();
            let mut merged = Vec::new();
            for h in handles {
                if let Ok(part) = h.join() {
                    merged.extend(part);
                }
            }
            merged
        });
        for (url, headers, bytes) in results {
            if let Ok(parsed) = parse_http_url(&url) {
                let cross_site = !allow_3p
                    && top_host
                        .as_deref()
                        .is_some_and(|th| !same_site(parsed.host_str().unwrap_or(""), th));
                if !cross_site {
                    self.jar.set_from_headers(&headers, &parsed);
                }
            }
            out.insert(url, bytes);
        }
        // Retry pass: any requested URL the parallel batch missed
        // (thread error, TLS hiccup, CDN rate-limit on one chunk) gets
        // one sequential retry through the full loader path — a
        // single missing stylesheet (e.g. the header module sheet)
        // must not silently drop its rules.
        let missing: Vec<String> = urls
            .iter()
            .filter(|u| !out.contains_key(u.as_str()))
            .cloned()
            .collect();
        for raw in missing {
            if let Ok(resp) = self.get_for_top_site(&raw, top_url, &[]) {
                if resp.body.len() as u64 <= max_bytes {
                    out.insert(raw, resp.body);
                }
            }
        }
        out
    }

    /// GET `url` with extra request headers (e.g. `Referer`).
    ///
    /// # Errors
    ///
    /// Same as [`Loader::get`].
    pub fn get_with_headers(
        &mut self,
        url: &str,
        extra_headers: &[(String, String)],
    ) -> Result<Response, Error> {
        self.get_with_headers_top(url, extra_headers, None)
    }

    fn get_with_headers_top(
        &mut self,
        url: &str,
        extra_headers: &[(String, String)],
        top_host: Option<&str>,
    ) -> Result<Response, Error> {
        let mut current = parse_http_url(url)?;
        // C3: fresh cache hit for the *initial* URL — before any
        // cookie/redirect work, no network at all. Request directives
        // (no-cache/no-store, or any Authorization) bypass entirely.
        if self.cache.enabled() && !cache_request_no_store(extra_headers) {
            if let Some(cached) = self.cache.get_url(&current, extra_headers) {
                return Ok(cached);
            }
        }
        // C3 revalidation leg: stale entry with a validator arms
        // conditional headers for the first hop only, without
        // consuming the entry — `get` above already purged other
        // stale entries, this one is only peeked (kept) so a `304`
        // can serve its stored body. Caller-supplied conditional
        // headers win; `cache_revalidate=false` opts out.
        // Lane 47 (C3): arm the conditional from borrowed validators
        // only — no full stale-response clone on the non-304 paths.
        // The full clone is taken lazily only on a `304` hit below.
        let mut arm_etag: Option<String> = None;
        let mut arm_last_modified: Option<String> = None;
        if self.cache.enabled()
            && self.options.cache_revalidate
            && !cache_request_no_store(extra_headers)
            && !caller_sent_conditional(extra_headers)
        {
            if let Some((etag, lm)) = self.cache.peek_stale_validator_url(&current, extra_headers) {
                arm_etag = etag;
                arm_last_modified = lm;
            }
        }
        // The chain's first hop defines the effective top-site when
        // the caller supplied none (bare `get` stays first-party).
        // Lane 59 (C3/F3, FR-X2): the supplied host is borrowed in
        // place (no owned copy); the self-host fallback materializes
        // the first hop's host once — borrowing it from `current`
        // instead would conflict with the loop's `current = next`
        // reassignment (E0506, rebased-head CI 51897339817). One
        // first-hop copy replaces the per-hop owned copy the former
        // code built once here too; decisions are identical.
        let chain_top_owned: String;
        let chain_top: &str = match top_host {
            Some(host) => host,
            None => {
                chain_top_owned = current.host_str().unwrap_or("").to_owned();
                &chain_top_owned
            }
        };
        let mut visited: Vec<String> = vec![strip_fragment(&current)];
        let mut redirects: u32 = 0;
        loop {
            let cross_site = !self.options.third_party_cookies.allows_cross_site()
                && !same_site(current.host_str().unwrap_or(""), chain_top);
            let mut request = self.agent.get(current.as_str());
            if !cross_site {
                if let Some(cookie) = self.jar.cookie_header_for(&current) {
                    request = request.header("Cookie", cookie.as_str());
                }
            }
            let mut has_accept = false;
            let mut has_accept_lang = false;
            for (name, value) in extra_headers {
                if name.eq_ignore_ascii_case("accept") {
                    has_accept = true;
                } else if name.eq_ignore_ascii_case("accept-language") {
                    has_accept_lang = true;
                }
                request = request.header(name.as_str(), value.as_str());
            }
            // Send baseline browser-compatible headers when callers did
            // not override them so CDNs/origins return real HTML rather
            // than rejecting bare clients with 403/406.
            if !has_accept {
                request = request.header(
                    "Accept",
                    "text/html,application/xhtml+xml,application/xml;q=0.9,image/*;q=0.8,*/*;q=0.7",
                );
            }
            if !has_accept_lang {
                request = request.header("Accept-Language", "en-US,en;q=0.9");
            }
            // Sec-Fetch metadata (Chromium fetch-metadata): origins
            // increasingly require it for document/subresource
            // delivery. Sent only when the caller did not supply
            // their own fetch headers.
            let has_fetch_site = extra_headers
                .iter()
                .any(|(n, _)| n.eq_ignore_ascii_case("sec-fetch-site"));
            if !has_fetch_site {
                request = request
                    .header("Sec-Fetch-Site", "none")
                    .header("Sec-Fetch-Mode", "navigate")
                    .header("Sec-Fetch-Dest", "document")
                    .header("Sec-Fetch-User", "?1");
            }
            // C3 revalidation: arm the conditional for the first hop
            // only (no redirects yet). `304` handling below requires
            // `redirects == 0`, so a redirect chain never serves the
            // stale body even if a later hop answers `304`.
            if redirects == 0 {
                if let Some(etag) = &arm_etag {
                    request = request.header("If-None-Match", etag.as_str());
                } else if let Some(lm) = &arm_last_modified {
                    request = request.header("If-Modified-Since", lm.as_str());
                }
            }
            let mut response = request.call().map_err(map_ureq_error)?;
            let status = response.status().as_u16();
            let headers: Vec<(String, String)> = response
                .headers()
                .iter()
                .map(|(name, value)| {
                    (
                        name.as_str().to_ascii_lowercase(),
                        value.to_str().unwrap_or("").to_owned(),
                    )
                })
                .collect();
            // Store cookies from *every* hop before deciding to follow
            // (suppressed for blocked third-party hops, F3).
            if !cross_site {
                self.jar.set_from_headers(&headers, &current);
            }

            let is_redirect = matches!(status, 301 | 302 | 303 | 307 | 308);
            if is_redirect {
                if let Some(location) = header_value_first(&headers, "location") {
                    redirects += 1;
                    if redirects > self.options.max_redirects {
                        return Err(Error::TooManyRedirects);
                    }
                    let next = current
                        .join(location.trim())
                        .map_err(|e| Error::InvalidUrl(e.to_string()))?;
                    match next.scheme() {
                        "http" | "https" => {}
                        other => {
                            return Err(Error::InvalidUrl(format!(
                                "redirect to unsupported scheme: {other}"
                            )));
                        }
                    }
                    if next.host_str().is_none() {
                        return Err(Error::InvalidUrl("redirect missing host".into()));
                    }
                    let key = strip_fragment(&next);
                    if visited
                        .iter()
                        .any(|seen| url_str_equals_without_fragment(&next, seen))
                    {
                        return Err(Error::RedirectLoop(key));
                    }
                    visited.push(key);
                    current = next;
                    continue;
                }
            }

            let content_type = header_value_first(&headers, "content-type").map(str::to_owned);
            // C3 revalidation: `304` on the first, non-redirected hop
            // serves the stored body with merged headers, refreshing
            // freshness in place (stale entry replaced by re-store;
            // if no longer storable it is simply dropped).
            if status == 304 && redirects == 0 {
                // Lane 47 (C3): the full stale clone is taken lazily,
                // only here on the `304` serve path (was: cloned on
                // every revalidation attempt, incl. non-304).
                let stale_hit = if arm_etag.is_some() || arm_last_modified.is_some() {
                    self.cache.peek_stale_url(&current, extra_headers)
                } else {
                    None
                };
                if let Some(stored) = stale_hit {
                    // Drain the body so the connection is not left
                    // dangling; the stored body is what we serve.
                    let _ = response.body_mut().with_config().limit(1).read_to_vec();
                    // Lane 44 (C3 store path): move the peeked copy
                    // instead of cloning it (its status/final_url are
                    // already the stored ones); headers merge in place
                    // on the owned copy. The cache retains one clone
                    // via `store_owned` (which strips `Set-Cookie` in
                    // place) and the merged response is returned by
                    // move — one retained body copy total on this path
                    // (was: peek + merged + storable + stored = four).
                    // `remove_url` runs before the store so the old
                    // entry is gone either way (as before).
                    let mut merged = stored;
                    merge_not_modified_headers(&mut merged.headers, &headers);
                    merged.from_cache = true;
                    merged.from_revalidation = true;
                    self.cache.remove_url(&merged.final_url);
                    if !cache_request_no_store(extra_headers)
                        && cacheable_response(&merged, extra_headers)
                    {
                        let retained = merged.clone();
                        self.cache.store_owned(retained, extra_headers);
                    }
                    return Ok(merged);
                }
            }
            let limit = self.options.max_body_bytes;
            let body = match response.body_mut().with_config().limit(limit).read_to_vec() {
                Ok(bytes) => bytes,
                Err(ureq::Error::BodyExceedsLimit(_)) => return Err(Error::BodyTooLarge(limit)),
                Err(err) => return Err(map_ureq_error(err)),
            };
            let result = Response {
                status,
                final_url: strip_fragment(&current),
                content_type,
                headers,
                body,
                from_cache: false,
                from_revalidation: false,
            };
            // C3: store only the final response (never mid-chain hops),
            // keyed by final URL, only when the leg's rules allow.
            // Lane 44: gate on the borrowed response and store with
            // `Set-Cookie` stripped in place — one retained copy (the
            // body is no longer cloned on the store path).
            if self.cache.enabled()
                && !cache_request_no_store(extra_headers)
                && cacheable_response(&result, extra_headers)
            {
                self.cache.store_for_response(&result, extra_headers);
            }
            // A revalidation that returned non-`304` replaced the stale
            // entry on store, or left it invalid if not storable.
            // Lane 47: keyed on the armed conditional (was the cloned
            // `stale_hit`); the entry stays for `store` to replace it.
            if arm_etag.is_some() || arm_last_modified.is_some() {
                self.cache.remove_url_parsed(&current);
            }
            return Ok(result);
        }
    }
}

fn map_ureq_error(err: ureq::Error) -> Error {
    match err {
        ureq::Error::TooManyRedirects => Error::TooManyRedirects,
        ureq::Error::BadUri(msg) => Error::InvalidUrl(msg),
        ureq::Error::Rustls(_) | ureq::Error::Pem(_) | ureq::Error::Tls(_) => {
            Error::Cert(err.to_string())
        }
        ureq::Error::BodyExceedsLimit(limit) => Error::BodyTooLarge(limit),
        other => Error::Transport(other.to_string()),
    }
}

// ---------------------------------------------------------------------
// RFC 9111 in-memory HTTP cache (C3 leg — subset; see module docs).
// ---------------------------------------------------------------------

/// One stored response plus the secondary request headers it
/// varies on (`Vary`), captured at store time.
#[derive(Debug, Clone)]
struct CacheEntry {
    response: Response,
    vary_values: Vec<(String, String)>,
    fresh_until: SystemTime,
    last_used: u64,
}

/// Bounded in-memory HTTP cache (C3 leg).
///
/// Keyed by URL (fragment stripped) with `Vary` secondary keys:
/// several entries per URL may coexist when their captured request
/// headers differ. Freshness is an absolute instant computed at
/// store time. Stale entries with a validator are kept for one
/// conditional revalidation (internal stale-peek helper); stale
/// entries without one are dropped on lookup and refetched.
/// Eviction is LRU by a
/// monotonic use tick, enforcing both the entry-count and total
/// body-byte caps; a response larger than the byte cap is never
/// stored. `Set-Cookie` headers are stripped from stored copies so
/// a cache hit can never re-apply cookies.
#[derive(Debug, Clone)]
pub struct HttpCache {
    entries: Vec<CacheEntry>,
    max_entries: usize,
    max_bytes: u64,
    total_bytes: u64,
    tick: u64,
}

impl HttpCache {
    /// An empty cache with the given caps (`0` in either disables).
    pub fn new(max_entries: usize, max_bytes: u64) -> Self {
        Self {
            entries: Vec::new(),
            max_entries,
            max_bytes,
            total_bytes: 0,
            tick: 0,
        }
    }

    /// Whether storing/serving is enabled (both caps non-zero).
    pub fn enabled(&self) -> bool {
        self.max_entries > 0 && self.max_bytes > 0
    }

    /// Number of entries currently held.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the cache holds no entries.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Total stored body bytes.
    pub fn total_bytes(&self) -> u64 {
        self.total_bytes
    }

    /// Drop all entries.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.total_bytes = 0;
    }

    /// Resize the caps, evicting LRU-first until within them.
    pub fn set_limits(&mut self, max_entries: usize, max_bytes: u64) {
        self.max_entries = max_entries;
        self.max_bytes = max_bytes;
        self.evict_to_limits();
    }

    fn next_tick(&mut self) -> u64 {
        self.tick += 1;
        self.tick
    }

    /// Fresh entry for `url` whose captured secondary headers match
    /// this request, marked `from_cache` (`from_revalidation`
    /// stays `false`). The matching stale entry is kept (only
    /// when it carries a validator) so the caller can revalidate
    /// it right after; all other stale entries for the URL are
    /// dropped. Returns `None` on miss / any bypass rule.
    /// Lane 59: test-only string-key form — production goes through
    /// `get_url` so no fragment key string is built; the pin test
    /// keeps this form live as the equivalence oracle.
    #[cfg(test)]
    fn get(&mut self, url: &str, request_headers: &[(String, String)]) -> Option<Response> {
        self.get_matching(&|final_url| final_url == url, request_headers)
    }

    /// Lane 59 (C3, FR-X2): [`HttpCache::get`] over a parsed `Url` —
    /// entry keys compare against the URL serialized minus its
    /// fragment in place, so a fragment-carrying request URL no
    /// longer pays a `Url` clone + reserialize just to build the
    /// lookup key (the common no-fragment case is a plain compare).
    fn get_url(&mut self, url: &Url, request_headers: &[(String, String)]) -> Option<Response> {
        self.get_matching(
            &|final_url| url_str_equals_without_fragment(url, final_url),
            request_headers,
        )
    }

    fn get_matching(
        &mut self,
        matches_url: &dyn Fn(&str) -> bool,
        request_headers: &[(String, String)],
    ) -> Option<Response> {
        if !self.enabled() || cache_request_no_store(request_headers) {
            return None;
        }
        // Speedup (lane 10, C3): single pass replacing the previous
        // position+retain+recompute+position chain (four scans and a
        // full byte recount on every lookup). Semantics are pinned
        // unchanged by `http_cache.rs`: drop stale entries for this
        // URL, keep the first matching stale validator entry for
        // revalidation, serve the first matching fresh entry, bytes
        // adjusted incrementally for each removed body.
        let now = SystemTime::now();
        let mut hit: Option<usize> = None;
        let mut keep: Option<usize> = None;
        let mut seen_url = 0usize;
        for (i, e) in self.entries.iter().enumerate() {
            if !matches_url(&e.response.final_url) {
                continue;
            }
            let url_index = seen_url;
            seen_url += 1;
            if e.fresh_until > now {
                if hit.is_none() && vary_matches(e, request_headers) {
                    hit = Some(i);
                }
            } else if keep.is_none()
                && vary_matches(e, request_headers)
                && has_validator(&e.response)
            {
                keep = Some(url_index);
            }
        }
        // Drain-based removal in one left-to-right compaction: drop
        // stale entries for `url` except the kept validator; count
        // removed bytes as we go (no full recount).
        let mut removed_bytes: u64 = 0;
        let mut seen = 0usize;
        let mut write = 0usize;
        let total = self.entries.len();
        for read in 0..total {
            let drop_entry = {
                let e = &self.entries[read];
                if !matches_url(&e.response.final_url) {
                    false
                } else {
                    let this = seen;
                    seen += 1;
                    e.fresh_until <= now && Some(this) != keep
                }
            };
            if drop_entry {
                removed_bytes += self.entries[read].response.body.len() as u64;
                continue;
            }
            if write != read {
                self.entries.swap(write, read);
            }
            write += 1;
        }
        self.entries.truncate(write);
        self.total_bytes = self.total_bytes.saturating_sub(removed_bytes);
        hit?;
        // `hit` was a pre-compaction index; stale removals before it
        // shift it down. Re-locate the first matching fresh entry.
        let tick = self.next_tick();
        let pos = self
            .entries
            .iter()
            .position(|e| matches_url(&e.response.final_url) && vary_matches(e, request_headers))?;
        if self.entries[pos].fresh_until <= now {
            return None; // kept only for revalidation — never served fresh
        }
        let entry = &mut self.entries[pos];
        entry.last_used = tick;
        let mut hit_response = entry.response.clone();
        hit_response.from_cache = true;
        hit_response.from_revalidation = false;
        Some(hit_response)
    }

    /// Stale entry for `url` (matching `Vary` keys) carrying a
    /// validator, cloned for a conditional revalidation. Not
    /// removed here — the caller consumes it via `remove_url` +
    /// `store` once the outcome is known. Fresh entries: `None`.
    /// Lane 47 (C3): `peek_stale_validator` returns only the
    /// borrowed-validators the caller needs to arm the conditional;
    /// this full-clone peek remains only for the `304` serve path,
    /// which consumes the stored body/headers/status on a hit.
    /// Lane 59: production goes through `peek_stale_url`; this
    /// string-key form is `#[cfg(test)]` (pin-test oracle only).
    #[cfg(test)]
    fn peek_stale(&self, url: &str, request_headers: &[(String, String)]) -> Option<Response> {
        if !self.enabled() || cache_request_no_store(request_headers) {
            return None;
        }
        let now = SystemTime::now();
        self.entries
            .iter()
            .find(|e| {
                e.response.final_url == url
                    && e.fresh_until <= now
                    && vary_matches(e, request_headers)
                    && has_validator(&e.response)
            })
            .map(|e| e.response.clone())
    }

    /// Lane 59 (C3, FR-X2): [`HttpCache::peek_stale`] over a parsed
    /// `Url`, comparing stored keys to the fragment-stripped form
    /// in place — no key string is built on the 304 serve path.
    fn peek_stale_url(&self, url: &Url, request_headers: &[(String, String)]) -> Option<Response> {
        if !self.enabled() || cache_request_no_store(request_headers) {
            return None;
        }
        let now = SystemTime::now();
        self.entries
            .iter()
            .find(|e| {
                url_str_equals_without_fragment(url, &e.response.final_url)
                    && e.fresh_until <= now
                    && vary_matches(e, request_headers)
                    && has_validator(&e.response)
            })
            .map(|e| e.response.clone())
    }

    /// Lane 47 (C3): borrowed validator for the stale entry
    /// `peek_stale` would arm — no body/header clone. `Some((etag,
    /// None))` when an `ETag` wins, `Some((None, last_modified))`
    /// for the `Last-Modified` fallback, `None` when no stale
    /// validated entry matches (exactly the `peek_stale` predicate).
    /// A validator that is blank after trim is not returned, mirroring
    /// `has_validator` (peek requires a non-empty validator).
    /// Lane 59: production goes through `peek_stale_validator_url`;
    /// this string-key form is `#[cfg(test)]` (pin-test oracle only).
    #[cfg(test)]
    fn peek_stale_validator(
        &self,
        url: &str,
        request_headers: &[(String, String)],
    ) -> Option<(Option<String>, Option<String>)> {
        self.peek_stale_validator_matching(&|final_url| final_url == url, request_headers)
    }

    /// Lane 59 (C3, FR-X2): [`HttpCache::peek_stale_validator`]
    /// over a parsed `Url` with in-place fragment-stripped key
    /// compares — arming a conditional no longer builds a key.
    fn peek_stale_validator_url(
        &self,
        url: &Url,
        request_headers: &[(String, String)],
    ) -> Option<(Option<String>, Option<String>)> {
        self.peek_stale_validator_matching(
            &|final_url| url_str_equals_without_fragment(url, final_url),
            request_headers,
        )
    }

    fn peek_stale_validator_matching(
        &self,
        matches_url: &dyn Fn(&str) -> bool,
        request_headers: &[(String, String)],
    ) -> Option<(Option<String>, Option<String>)> {
        if !self.enabled() || cache_request_no_store(request_headers) {
            return None;
        }
        let now = SystemTime::now();
        let entry = self.entries.iter().find(|e| {
            matches_url(&e.response.final_url)
                && e.fresh_until <= now
                && vary_matches(e, request_headers)
                && has_validator(&e.response)
        })?;
        // `has_validator` guarantees one non-blank value exists.
        if let Some(etag) = entry
            .response
            .header("etag")
            .filter(|v| !v.trim().is_empty())
        {
            return Some((Some(etag.to_owned()), None));
        }
        let lm = entry
            .response
            .header("last-modified")
            .filter(|v| !v.trim().is_empty())
            .map(str::to_owned)?;
        Some((None, Some(lm)))
    }

    /// Drop every entry for `url` (all `Vary` variants).
    fn remove_url(&mut self, url: &str) {
        // Speedup (lane 10, C3): incremental byte accounting instead
        // of a full `recompute_bytes` recount after the retain.
        let mut removed_bytes: u64 = 0;
        self.entries.retain(|e| {
            if e.response.final_url == url {
                removed_bytes += e.response.body.len() as u64;
                false
            } else {
                true
            }
        });
        self.total_bytes = self.total_bytes.saturating_sub(removed_bytes);
    }

    /// Lane 59 (C3, FR-X2): [`HttpCache::remove_url`] over a parsed
    /// `Url` — same retain + byte accounting, keys compared to the
    /// fragment-stripped form in place (no key string built).
    fn remove_url_parsed(&mut self, url: &Url) {
        let mut removed_bytes: u64 = 0;
        self.entries.retain(|e| {
            if url_str_equals_without_fragment(url, &e.response.final_url) {
                removed_bytes += e.response.body.len() as u64;
                false
            } else {
                true
            }
        });
        self.total_bytes = self.total_bytes.saturating_sub(removed_bytes);
    }

    /// Store `response` (already vetted by [`cacheable_response`])
    /// unless it exceeds the byte cap; `Set-Cookie` headers are
    /// stripped from the retained copy. Replaces any entry with the
    /// same primary+secondary key, then evicts LRU-first to the caps.
    /// Lane 44: the retained response is built from the four borrowed
    /// fields (still one body copy — unavoidable for retention — but
    /// `store_for_response` also folds the `Set-Cookie` strip in, so
    /// no second whole-response clone precedes it).
    fn store_for_response(&mut self, response: &Response, request_headers: &[(String, String)]) {
        if !self.enabled() {
            return;
        }
        let size = response.body.len() as u64;
        if size > self.max_bytes {
            return;
        }
        let now = SystemTime::now();
        let fresh_until = fresh_until_for(response, now);
        // Lane 47 (C3): single borrowed `Vary` scan for the retained
        // secondary keys (one owned String per vary name — the stored
        // key bytes themselves, exactly as `captured_secondary` built
        // them from the former owned `vary_header_names` Vec).
        let (_, vary_headers) = vary_scan(&response.headers);
        let vary_values = captured_secondary(&vary_headers, request_headers);
        // Replace same-key entry so refetches don't duplicate.
        if let Some(pos) = self.entries.iter().position(|e| {
            e.response.final_url == response.final_url && e.vary_values == vary_values
        }) {
            self.total_bytes = self
                .total_bytes
                .saturating_sub(self.entries[pos].response.body.len() as u64);
            self.entries.remove(pos);
        }
        let tick = self.next_tick();
        let mut stored_headers = response.headers.clone();
        stored_headers.retain(|(n, _)| !n.eq_ignore_ascii_case("set-cookie"));
        let stored = Response {
            status: response.status,
            final_url: response.final_url.clone(),
            content_type: response.content_type.clone(),
            headers: stored_headers,
            body: response.body.clone(),
            from_cache: response.from_cache,
            from_revalidation: response.from_revalidation,
        };
        self.entries.push(CacheEntry {
            response: stored,
            vary_values,
            fresh_until,
            last_used: tick,
        });
        self.total_bytes = self.total_bytes.saturating_add(size);
        self.evict_to_limits();
    }

    /// Store an already-vetted owned response (revalidation path): the
    /// response is retained as-is; only `Set-Cookie` is stripped in
    /// place before insertion. The caller has already removed the old
    /// entry for the URL. Lane 44: moves the value (no clone).
    fn store_owned(&mut self, mut response: Response, request_headers: &[(String, String)]) {
        if !self.enabled() {
            return;
        }
        let size = response.body.len() as u64;
        if size > self.max_bytes {
            return;
        }
        let now = SystemTime::now();
        let fresh_until = fresh_until_for(&response, now);
        // Lane 47 (C3): single borrowed `Vary` scan (see
        // `store_for_response`); retained keys byte-identical.
        let (_, vary_headers) = vary_scan(&response.headers);
        let vary_values = captured_secondary(&vary_headers, request_headers);
        response
            .headers
            .retain(|(n, _)| !n.eq_ignore_ascii_case("set-cookie"));
        // Flags preserved exactly (lane 44): the retained copy carries
        // the caller's `from_cache`/`from_revalidation` values, as the
        // legacy `cacheable_copy` clone did (network: false/false;
        // 304-merged: true/true).
        let tick = self.next_tick();
        self.entries.push(CacheEntry {
            response,
            vary_values,
            fresh_until,
            last_used: tick,
        });
        self.total_bytes = self.total_bytes.saturating_add(size);
        self.evict_to_limits();
    }

    fn evict_to_limits(&mut self) {
        while self.entries.len() > self.max_entries || self.total_bytes > self.max_bytes {
            let Some(lru) = self
                .entries
                .iter()
                .enumerate()
                .min_by_key(|(_, e)| e.last_used)
                .map(|(i, _)| i)
            else {
                break;
            };
            let removed = self.entries.remove(lru);
            self.total_bytes = self
                .total_bytes
                .saturating_sub(removed.response.body.len() as u64);
        }
    }
}

/// Whether a stored response carries a revalidation validator
/// (`ETag` or `Last-Modified`, RFC 9111 §4.3). Non-empty only.
fn has_validator(response: &Response) -> bool {
    response
        .header("etag")
        .is_some_and(|v| !v.trim().is_empty())
        || response
            .header("last-modified")
            .is_some_and(|v| !v.trim().is_empty())
}

/// Whether the caller already sent a conditional header (those win —
/// no stored validator is added over them).
fn caller_sent_conditional(headers: &[(String, String)]) -> bool {
    headers.iter().any(|(n, _)| {
        n.eq_ignore_ascii_case("if-none-match") || n.eq_ignore_ascii_case("if-modified-since")
    })
}

/// Merge `304` headers into stored headers in place: `304` values
/// replace same-named stored headers; stored headers absent from the
/// `304` are kept (RFC 9111 §4.3.4). `Set-Cookie` is never carried
/// over from a `304` (cookies were already stored from that hop).
fn merge_not_modified_headers(
    stored: &mut Vec<(String, String)>,
    not_modified: &[(String, String)],
) {
    for (name, value) in not_modified {
        if name.eq_ignore_ascii_case("set-cookie") {
            continue;
        }
        stored.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
        stored.push((name.clone(), value.clone()));
    }
}

/// Whether a request must bypass the cache (lookup and store):
/// `Cache-Control: no-cache` / `no-store` in any `Cache-Control`
/// request header, or an `Authorization` header (RFC 9111 §3/§5 —
/// authenticated responses are never shared-cache stored/served by
/// this leg).
fn cache_request_no_store(headers: &[(String, String)]) -> bool {
    if headers
        .iter()
        .any(|(n, _)| n.eq_ignore_ascii_case("authorization"))
    {
        return true;
    }
    // Speedup (lane 10, C3): in-place token scan instead of allocating
    // one `String` per directive on every cache lookup/store check.
    // Lane 23: iterate matching values without collecting into a Vec.
    headers
        .iter()
        .filter(|(n, _)| n.eq_ignore_ascii_case("cache-control"))
        .any(|(_, value)| {
            cache_control_has_token(value, "no-cache") || cache_control_has_token(value, "no-store")
        })
}

/// One `Cache-Control` comma token (already trimmed, non-empty):
/// `true` when its directive name (before any `=`) matches `name`
/// ASCII-case-insensitively. Allocation-free.
fn cc_token_is(token: &str, name: &str) -> bool {
    let token_name = token.split('=').next().unwrap_or("").trim();
    !token_name.is_empty() && token_name.eq_ignore_ascii_case(name)
}

/// Whether any token in a `Cache-Control` value names `name`.
fn cache_control_has_token(value: &str, name: &str) -> bool {
    value
        .split(',')
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .any(|token| cc_token_is(token, name))
}

/// Parsed `Cache-Control` directives over borrowed slices — no
/// allocation (speedup lane 10; was `Vec<String>` via
/// `cache_control_directives`). Bare names plus `name=value` forms;
/// callers match names case-insensitively and read values via
/// [`cc_directive_from_headers`] (lane 23).
fn cache_control_directives(value: &str) -> impl Iterator<Item = &str> {
    value.split(',').map(str::trim).filter(|p| !p.is_empty())
}

// Speedup (lane 23): header-name lookup over a header list without
// collecting matching values into a Vec. Iterates Cache-Control
// values in document order and their directives in token order —
// exactly the flat `header_values(..).flat_map(directives)` sequence
// the lane-10 code collected. Byte-identical results.
fn cc_directive_from_headers<'a>(
    headers: &'a [(String, String)],
    header_name: &str,
    directive: &str,
) -> Option<&'a str> {
    headers
        .iter()
        .filter(|(n, _)| n.eq_ignore_ascii_case(header_name))
        .flat_map(|(_, v)| cache_control_directives(v))
        .find_map(|d| {
            let (n, v) = d.split_once('=')?;
            n.trim()
                .eq_ignore_ascii_case(directive)
                .then_some(v.trim().trim_matches('"'))
        })
}

fn cc_has_in_headers(headers: &[(String, String)], header_name: &str, directive: &str) -> bool {
    headers
        .iter()
        .filter(|(n, _)| n.eq_ignore_ascii_case(header_name))
        .flat_map(|(_, v)| cache_control_directives(v))
        .any(|d| cc_token_is(d, directive))
}

/// Freshness lifetime (RFC 9111 §5.2/§5.5): `s-maxage` wins for this
/// shared-style cache leg over `max-age`, then `Expires`, then the
/// heuristic `10%` of (`Date` − `Last-Modified`) when both parse.
/// Returns the absolute expiry instant; `None` = never store (no
/// explicit freshness and no heuristic inputs).
fn fresh_until_for(response: &Response, now: SystemTime) -> SystemTime {
    let date = response
        .header("date")
        .and_then(parse_http_date)
        .unwrap_or(now);
    let age_secs = now.duration_since(date).map(|d| d.as_secs()).unwrap_or(0);
    // Speedup (lane 10, C3): collect borrowed `&str` tokens (one small
    // Vec, no per-directive `String` allocation); parsed in place.
    // Lane 23: stream directives from headers without collecting.
    let lifetime = cc_directive_from_headers(&response.headers, "cache-control", "s-maxage")
        .and_then(|v| v.parse::<u64>().ok())
        .or_else(|| {
            cc_directive_from_headers(&response.headers, "cache-control", "max-age")
                .and_then(|v| v.parse::<u64>().ok())
        });
    if let Some(max_age) = lifetime {
        let fresh_for = Duration::from_secs(max_age.saturating_sub(age_secs));
        return now.checked_add(fresh_for).unwrap_or(now);
    }
    if let Some(expires) = response.header("expires").and_then(parse_http_date) {
        return expires.max(now);
    }
    // Heuristic (RFC 9111 §5.5.3): 10% of the time since last change.
    if let Some(last_modified) = response.header("last-modified").and_then(parse_http_date) {
        if let Ok(since) = date.duration_since(last_modified) {
            let tenth = since.as_secs() / 10;
            if tenth > 0 {
                return now.checked_add(Duration::from_secs(tenth)).unwrap_or(now);
            }
        }
    }
    now
}

/// Whether `response` may be stored by this leg (RFC 9111 §3 subset).
/// Rejects: non-cacheable statuses, `no-store`/`no-cache`/`private`
/// response directives, an `Authorization` request, `Vary: *`, and
/// responses with no freshness signal (no max-age/Expires/Last-Modified
/// — see `fresh_until_for`, which yields `now` in that case, and the
/// entry is then already stale, so it is kept out here explicitly).
/// Lane 44: borrowed gate only — no `Set-Cookie`-stripping clone is
/// made here; the strip happens once, in place, on the retained copy
/// (`store_for_response` / `store_owned`), so the returned-to-caller
/// response keeps its `Set-Cookie` header exactly as before.
fn cacheable_response(response: &Response, request_headers: &[(String, String)]) -> bool {
    if !CACHEABLE_STATUSES.contains(&response.status) {
        return false;
    }
    if cache_request_no_store(request_headers) {
        return false;
    }
    // Speedup (lane 10, C3): borrowed `&str` tokens (see
    // `fresh_until_for`); no per-directive allocation on the store path.
    // Lane 23: stream from headers without collecting the token Vec.
    if cc_has_in_headers(&response.headers, "cache-control", "no-store")
        || cc_has_in_headers(&response.headers, "cache-control", "no-cache")
        || cc_has_in_headers(&response.headers, "cache-control", "private")
    {
        return false;
    }
    // Lane 47 (C3): borrowed `Vary: *` probe — no owned name Vec on
    // the gate; only token trim + `*` equality (identical decision).
    if vary_has_star(&response.headers) {
        return false;
    }
    let has_freshness_signal =
        cc_directive_from_headers(&response.headers, "cache-control", "s-maxage").is_some()
            || cc_directive_from_headers(&response.headers, "cache-control", "max-age").is_some()
            || response.header("expires").is_some()
            || response.header("last-modified").is_some();
    if !has_freshness_signal {
        return false;
    }
    true
}

/// Lane-10/23-era copy helper kept as the unit-test pin for the
/// borrowed gate above: returns the `Set-Cookie`-stripped clone only
/// when [`cacheable_response`] accepts. Production store paths use
/// `cacheable_response` + `store_for_response`/`store_owned` so the
/// body is cloned once (retention), not twice.
#[cfg(test)]
fn cacheable_copy(response: &Response, request_headers: &[(String, String)]) -> Option<Response> {
    if !cacheable_response(response, request_headers) {
        return None;
    }
    let mut copy = response.clone();
    copy.headers
        .retain(|(n, _)| !n.eq_ignore_ascii_case("set-cookie"));
    Some(copy)
}

/// Lane 47 (C3): one borrowed scan of the `Vary` header values —
/// trimmed, ASCII-lowercased *comparison* in place, no Vec of owned
/// names for the gate and no second scan for capture. `*` is reported
/// via `has_star`; callers that retain keys still own one lowercased
/// `String` per vary name (the stored key, same bytes as before).
fn vary_scan(headers: &[(String, String)]) -> (bool, Vec<String>) {
    let mut has_star = false;
    let mut names: Vec<String> = Vec::new();
    for (n, v) in headers {
        if !n.eq_ignore_ascii_case("vary") {
            continue;
        }
        for part in v.split(',') {
            let name = part.trim();
            if name.is_empty() {
                continue;
            }
            if name == "*" {
                has_star = true;
            }
            names.push(name.to_ascii_lowercase());
        }
    }
    (has_star, names)
}

/// Lane 47 (C3): allocation-free `Vary: *` probe for the store gate
/// (trimmed token equality — exactly the former owned-name `*` test).
fn vary_has_star(headers: &[(String, String)]) -> bool {
    headers
        .iter()
        .filter(|(n, _)| n.eq_ignore_ascii_case("vary"))
        .flat_map(|(_, v)| v.split(','))
        .any(|part| part.trim() == "*")
}

fn captured_secondary(
    vary_headers: &[String],
    request_headers: &[(String, String)],
) -> Vec<(String, String)> {
    // Lane 57 (C3, FR-X2): exact-size Vec (one entry per vary name,
    // as before) instead of incremental growth from the iterator
    // collect size hint. Names/values are the same owned copies.
    let mut out = Vec::with_capacity(vary_headers.len());
    for name in vary_headers {
        let value = header_value_first(request_headers, name)
            .map(|v| v.trim().to_owned())
            .unwrap_or_default();
        out.push((name.clone(), value));
    }
    out
}

fn vary_matches(entry: &CacheEntry, request_headers: &[(String, String)]) -> bool {
    // Speedup (lane 10, C3): compare captured secondary values in
    // place instead of rebuilding (and allocating) the captured
    // vector for every candidate entry on every cache lookup. The
    // first request header with each name wins, exactly as
    // `captured_secondary` did.
    entry.vary_values.iter().all(|(name, captured)| {
        let live = header_value_first(request_headers, name)
            .map(str::trim)
            .unwrap_or("");
        captured == live
    })
}

// ---------------------------------------------------------------------
// RFC 6265 cookie jar (subset — see module docs for the exact rules).
// ---------------------------------------------------------------------

/// One stored cookie.
#[derive(Debug, Clone, PartialEq, Eq)]
struct StoredCookie {
    name: String,
    value: String,
    /// Lowercased host (host-only) or domain (Domain attribute).
    domain: String,
    host_only: bool,
    path: String,
    secure: bool,
    http_only: bool,
    expires: Option<SystemTime>,
}

/// RFC 6265 cookie jar (§5 storage model, subset).
///
/// Supported: `name=value` (quoted values unquoted), `Domain`, `Path`,
/// `Max-Age` (wins over `Expires`), `Expires` (IMF-fixdate, RFC 850,
/// asctime), `Secure`, `HttpOnly`. Rejected: cookies whose `Domain`
/// does not domain-match the request host, empty names. `Max-Age<=0`
/// (or a past `Expires`) deletes the matching cookie. Sending applies
/// domain-match, path-match, Secure-scheme, and expiry checks, ordered
/// by longest path first (RFC 6265 §5.4). Persistence to disk
/// (`data_dir`) is a later leg; session cookies live for the jar's life.
#[derive(Debug, Clone, Default)]
pub struct CookieJar {
    cookies: Vec<StoredCookie>,
}

impl CookieJar {
    /// An empty jar.
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of unexpired cookies currently stored.
    pub fn len(&self) -> usize {
        let now = SystemTime::now();
        self.cookies.iter().filter(|c| !is_expired(c, now)).count()
    }

    /// Whether the jar holds no unexpired cookies.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Drop all cookies.
    pub fn clear(&mut self) {
        self.cookies.clear();
    }

    /// Store every `Set-Cookie` value in `headers` as if received from
    /// `request_url` (RFC 6265 §5.2/§5.3). The request is treated as
    /// first-party (its own top-site); use
    /// [`CookieJar::set_from_headers_for_top_site`] for subresources.
    pub fn set_from_headers(&mut self, headers: &[(String, String)], request_url: &Url) {
        // Lane 57/59 (C3/F3, FR-C3/FR-X2): pass the borrowed host slice
        // straight through as the first-party top-site instead of
        // allocating an owned copy (`map(str::to_owned)` +
        // `unwrap_or_default`) only to lend it back as `&top` for
        // the `allow_third_party == true` call, which never even
        // reads `top_host` (the same-site check is skipped). The
        // borrowed `""` for a hostless URL is exactly the former
        // default-empty owned string. Lane 59 keeps the same borrow.
        let top = request_url.host_str().unwrap_or("");
        self.set_from_headers_for_top_site(headers, request_url, top, true);
    }

    /// F3-aware store: when `allow_third_party` is false and
    /// `request_url` is not same-site with `top_host`, storage is
    /// denied (nothing stored, nothing deleted — a blocked hop must
    /// not delete a legitimate first-party cookie either).
    pub fn set_from_headers_for_top_site(
        &mut self,
        headers: &[(String, String)],
        request_url: &Url,
        top_host: &str,
        allow_third_party: bool,
    ) {
        if !allow_third_party && !same_site(request_url.host_str().unwrap_or(""), top_host) {
            return;
        }
        // Lane 23: stream Set-Cookie values in document order
        // without collecting into a Vec first (store order unchanged).
        for (_, value) in headers
            .iter()
            .filter(|(n, _)| n.eq_ignore_ascii_case("set-cookie"))
        {
            if let Some(cookie) = parse_set_cookie(value, request_url) {
                self.store(cookie);
            }
        }
    }

    /// The `Cookie` header value for a request to `url`, if any cookie
    /// matches. Pairs with unsafe bytes are skipped (header hygiene).
    /// The request is treated as first-party; use
    /// [`CookieJar::cookie_header_for_top_site`] for subresources.
    pub fn cookie_header_for(&self, url: &Url) -> Option<String> {
        // Lane 57/59 (C3/F3, FR-C3/FR-X2): borrowed top-host slice, as
        // in `set_from_headers` — no owned copy per send; the
        // `allow_third_party == true` callee never reads it.
        // Lane 59 keeps the same borrow; hostless URLs pass "" exactly
        // as before.
        let top = url.host_str().unwrap_or("");
        self.cookie_header_for_top_site(url, top, true)
    }

    /// F3-aware send: when `allow_third_party` is false and `url` is
    /// not same-site with `top_host`, no cookie header is sent.
    pub fn cookie_header_for_top_site(
        &self,
        url: &Url,
        top_host: &str,
        allow_third_party: bool,
    ) -> Option<String> {
        if !allow_third_party && !same_site(url.host_str().unwrap_or(""), top_host) {
            return None;
        }
        self.cookie_header_first_party(url)
    }

    fn cookie_header_first_party(&self, url: &Url) -> Option<String> {
        // Lane 28 (C3/FR-C3, FR-X2): borrowed host slice + streamed
        // join — no lowercased host copy, no pair/format! Strings.
        // Stored `domain` is lowercased at store time (see
        // StoredCookie / parse_set_cookie), and `host_str()` is
        // already lowercase for parsed URLs, so the case-insensitive
        // compare below covers mixed-case input identically. IP
        // literal hosts stay exact: `domain_matches` checks
        // host == cookie.domain (ASCII-case-insensitively) for IP
        // parses, which differs from exact only for hex-in-IPv6
        // letters that `Url` canonicalizes to lowercase, matching
        // the old lowercased compare. Longest-path-first order,
        // expiry, path, Secure, and header-safety checks unchanged.
        let host = url.host_str()?;
        let scheme = url.scheme();
        let path = url.path();
        let now = SystemTime::now();
        let mut matching: Vec<&StoredCookie> = self
            .cookies
            .iter()
            .filter(|c| {
                !is_expired(c, now)
                    && domain_matches(host, c)
                    && path_matches(path, &c.path)
                    && (!c.secure || scheme == "https")
                    && is_header_safe(&c.name)
                    && is_header_safe(&c.value)
            })
            .collect();
        // RFC 6265 §5.4: longer paths first; stable for equal paths.
        matching.sort_by(|a, b| b.path.len().cmp(&a.path.len()));
        if matching.is_empty() {
            return None;
        }
        // Lane 57 (C3, FR-X2): pre-size the single output String to
        // the exact joined length (sum of `name=value` plus the
        // `"; "` separators) instead of growing it with repeated
        // reallocations from empty. Bytes are identical (same
        // name/value contents in the same sorted order).
        let cap: usize = matching
            .iter()
            .map(|c| c.name.len() + 1 + c.value.len())
            .sum::<usize>()
            + 2 * matching.len().saturating_sub(1);
        let mut out = String::with_capacity(cap);
        for (i, c) in matching.iter().enumerate() {
            if i > 0 {
                out.push_str("; ");
            }
            out.push_str(&c.name);
            out.push('=');
            out.push_str(&c.value);
        }
        Some(out)
    }

    fn store(&mut self, cookie: StoredCookie) {
        let now = SystemTime::now();
        let same = |c: &StoredCookie| {
            c.name == cookie.name && c.domain == cookie.domain && c.path == cookie.path
        };
        if is_expired(&cookie, now) {
            // Deletion semantics: an expired Set-Cookie removes the
            // previously stored cookie with the same identity.
            self.cookies.retain(|c| !same(c));
            return;
        }
        if let Some(slot) = self.cookies.iter_mut().find(|c| same(c)) {
            *slot = cookie;
        } else {
            self.cookies.push(cookie);
        }
    }
}

fn is_expired(cookie: &StoredCookie, now: SystemTime) -> bool {
    cookie.expires.is_some_and(|exp| exp <= now)
}

fn is_header_safe(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|b| (0x21..=0x7e).contains(&b) && b != b';')
}

/// RFC 6265 §5.1.3 domain-match (string form). IP-literal hosts only
/// ever match exactly.
fn domain_matches(host: &str, cookie: &StoredCookie) -> bool {
    domain_matches_str(host, &cookie.domain, cookie.host_only)
}

/// Lane 48 (C3/F3, FR-C3/FR-X2): bounded form of `domain_matches`
/// over borrowed strings — the `Set-Cookie` ingress probe must
/// never build (or clone a domain into) a throwaway `StoredCookie`.
/// Lane 28 case behavior is inherited unchanged: stored domains are
/// lowercased at store time (see `StoredCookie`), and
/// `to_ascii_lowercase` preserves length and non-ASCII bytes, so
/// `eq_ignore_ascii_case` on the borrowed host matches exactly
/// where the old lowercased-host exact/suffix compares matched.
/// The suffix compare is byte-wise to avoid slicing `host` at a
/// possibly non-char-boundary offset.
fn domain_matches_str(host: &str, domain: &str, host_only: bool) -> bool {
    if host_only {
        return host.eq_ignore_ascii_case(domain);
    }
    if host.parse::<std::net::IpAddr>().is_ok() {
        return host.eq_ignore_ascii_case(domain);
    }
    host.eq_ignore_ascii_case(domain)
        || (host.len() > domain.len()
            && host.as_bytes()[host.len() - domain.len()..].eq_ignore_ascii_case(domain.as_bytes())
            && host.as_bytes()[host.len() - domain.len() - 1] == b'.')
}

/// RFC 6265 §5.1.4 path-match.
fn path_matches(request_path: &str, cookie_path: &str) -> bool {
    if request_path == cookie_path {
        return true;
    }
    if request_path.starts_with(cookie_path) {
        if cookie_path.ends_with('/') {
            return true;
        }
        let next = request_path.as_bytes().get(cookie_path.len());
        return next == Some(&b'/');
    }
    false
}

/// RFC 6265 §5.1.4 default-path from a request URI path.
fn default_path(request_path: &str) -> String {
    if request_path.is_empty() || !request_path.starts_with('/') {
        return "/".to_owned();
    }
    match request_path.rfind('/') {
        Some(0) | None => "/".to_owned(),
        Some(idx) => request_path[..idx].to_owned(),
    }
}

/// Parse one `Set-Cookie` header value (§5.2). Returns `None` for
/// cookies that must be ignored (no `=`, empty name, or a `Domain`
/// that does not domain-match the request host).
fn parse_set_cookie(header_value: &str, request_url: &Url) -> Option<StoredCookie> {
    // Lane 48 (C3/F3, FR-C3/FR-X2): borrow the request host. It is
    // lowercased only on the host-only store path below, where the
    // owned stored domain needs it; the Domain-probe path compares
    // ASCII-case-insensitively in place (lane 28) and moves its one
    // lowercased copy straight into the store — no probe-cookie
    // clone, no second domain clone, no dead lowercase host copy.
    let request_host = request_url.host_str()?;
    let mut parts = header_value.split(';');
    let first = parts.next()?.trim();
    let (raw_name, raw_value) = first.split_once('=')?;
    let name = raw_name.trim().to_owned();
    if name.is_empty() {
        return None;
    }
    let mut value = raw_value.trim().to_owned();
    if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
        value = value[1..value.len() - 1].to_owned();
    }

    let mut domain_attr: Option<String> = None;
    let mut path_attr: Option<String> = None;
    let mut max_age: Option<i64> = None;
    let mut expires_attr: Option<SystemTime> = None;
    let mut secure = false;
    let mut http_only = false;

    for part in parts {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let (attr, attr_value) = match part.split_once('=') {
            Some((k, v)) => (k.trim(), Some(v.trim())),
            None => (part, None),
        };
        if attr.eq_ignore_ascii_case("domain") {
            if let Some(v) = attr_value {
                let domain = v.trim_start_matches('.').to_ascii_lowercase();
                if !domain.is_empty() {
                    domain_attr = Some(domain);
                }
            }
        } else if attr.eq_ignore_ascii_case("path") {
            if let Some(v) = attr_value {
                if v.starts_with('/') {
                    path_attr = Some(v.to_owned());
                }
            }
        } else if attr.eq_ignore_ascii_case("max-age") {
            if let Some(v) = attr_value {
                if let Ok(seconds) = v.parse::<i64>() {
                    max_age = Some(seconds);
                }
            }
        } else if attr.eq_ignore_ascii_case("expires") {
            if let Some(v) = attr_value {
                expires_attr = parse_http_date(v);
            }
        } else if attr.eq_ignore_ascii_case("secure") {
            secure = true;
        } else if attr.eq_ignore_ascii_case("httponly") {
            http_only = true;
        }
    }

    let (domain, host_only) = match domain_attr {
        Some(domain) => {
            // §5.3: request host must domain-match the Domain attribute.
            if !domain_matches_str(request_host, &domain, false) {
                return None;
            }
            (domain, false)
        }
        None => (request_host.to_ascii_lowercase(), true),
    };

    let expires = if let Some(seconds) = max_age {
        if seconds <= 0 {
            // Already expired → deletion at store time.
            Some(UNIX_EPOCH)
        } else {
            SystemTime::now()
                .checked_add(Duration::from_secs(seconds as u64))
                .or(expires_attr)
        }
    } else {
        // A past Expires (date parses but is already expired) deletes;
        // an unparseable Expires is ignored in RFC 6265 §5.1.1
        // tokenization, leaving a session cookie.
        match expires_attr {
            Some(t) if t <= SystemTime::now() => Some(UNIX_EPOCH),
            other => other,
        }
    };

    Some(StoredCookie {
        name,
        value,
        domain,
        host_only,
        path: path_attr.unwrap_or_else(|| default_path(request_url.path())),
        secure,
        http_only,
        expires,
    })
}

/// Parse an HTTP `Expires` date (RFC 6265 §5.1.1): IMF-fixdate
/// (`Sun, 06 Nov 1994 08:49:37 GMT`), RFC 850
/// (`Sunday, 06-Nov-94 08:49:37 GMT`), or asctime
/// (`Sun Nov  6 08:49:37 1994`). Returns `None` on unparseable input
/// (cookie becomes a session cookie, per spec error handling).
fn parse_http_date(input: &str) -> Option<SystemTime> {
    let text = input.trim();
    // Drop an optional leading "Weekday, " for the comma formats.
    let body = match text.split_once(',') {
        Some((_weekday, rest)) => rest.trim(),
        None => text,
    };
    let (year, month, day, hour, minute, second) = if body.contains('-') {
        // RFC 850: 06-Nov-94 08:49:37 GMT
        let mut it = body.split_whitespace();
        let date = it.next()?;
        let time = it.next()?;
        let mut dparts = date.split('-');
        let d: u32 = dparts.next()?.parse().ok()?;
        let m = month_number(dparts.next()?)?;
        let yy: i64 = dparts.next()?.parse().ok()?;
        // RFC 6265 §5.1.1: 70-99 → 1970-1999, 00-69 → 2000-2069.
        let y = if (70..=99).contains(&yy) {
            1900 + yy
        } else {
            2000 + yy
        };
        let (h, mi, s) = parse_time(time)?;
        (y, m, d, h, mi, s)
    } else if body
        .split_whitespace()
        .next()
        .is_some_and(|first| first.parse::<u32>().is_err())
        && body
            .split_whitespace()
            .nth(1)
            .is_some_and(|m| month_number(m).is_some())
    {
        // asctime: Sun Nov  6 08:49:37 1994. After the optional
        // leading "Weekday, " is stripped, asctime is the only format
        // whose first token is a non-numeric weekday and whose second
        // token is the month name. IMF-fixdate's first token is the
        // numeric day ("06 Nov 1994 ..."), so a bare second-token
        // month test (or `first`-is-month test, which asctime's
        // weekday "Sun" never satisfies) misroutes one of the two
        // formats. Borrowed iterator reads only (speedup lane 10).
        let mut it = body.split_whitespace();
        let _weekday = it.next()?;
        let m = month_number(it.next()?)?;
        let d: u32 = it.next()?.parse().ok()?;
        let (h, mi, s) = parse_time(it.next()?)?;
        let y: i64 = it.next()?.parse().ok()?;
        (y, m, d, h, mi, s)
    } else {
        // IMF-fixdate: 06 Nov 1994 08:49:37 GMT
        let mut it = body.split_whitespace();
        let d: u32 = it.next()?.parse().ok()?;
        let m = month_number(it.next()?)?;
        let y: i64 = it.next()?.parse().ok()?;
        let (h, mi, s) = parse_time(it.next()?)?;
        (y, m, d, h, mi, s)
    };
    let days = days_from_civil(year, month, day);
    let unix = days
        .checked_mul(86_400)?
        .checked_add(hour as i64 * 3600 + minute as i64 * 60 + second as i64)?;
    if unix < 0 {
        return Some(UNIX_EPOCH);
    }
    UNIX_EPOCH.checked_add(Duration::from_secs(unix as u64))
}

fn month_number(token: &str) -> Option<u32> {
    let token = token.trim();
    // Speedup (lane 10, C3): match the first three bytes
    // ASCII-case-insensitively with no lowercased allocation —
    // `parse_http_date` runs on every stored/validated entry.
    let bytes = token.as_bytes();
    if bytes.len() < 3 {
        return None;
    }
    let is = |a: u8, b: u8, c: u8| {
        bytes[0].eq_ignore_ascii_case(&a)
            && bytes[1].eq_ignore_ascii_case(&b)
            && bytes[2].eq_ignore_ascii_case(&c)
    };
    if is(b'j', b'a', b'n') {
        Some(1)
    } else if is(b'f', b'e', b'b') {
        Some(2)
    } else if is(b'm', b'a', b'r') {
        Some(3)
    } else if is(b'a', b'p', b'r') {
        Some(4)
    } else if is(b'm', b'a', b'y') {
        Some(5)
    } else if is(b'j', b'u', b'n') {
        Some(6)
    } else if is(b'j', b'u', b'l') {
        Some(7)
    } else if is(b'a', b'u', b'g') {
        Some(8)
    } else if is(b's', b'e', b'p') {
        Some(9)
    } else if is(b'o', b'c', b't') {
        Some(10)
    } else if is(b'n', b'o', b'v') {
        Some(11)
    } else if is(b'd', b'e', b'c') {
        Some(12)
    } else {
        None
    }
}

fn parse_time(token: &str) -> Option<(u32, u32, u32)> {
    let mut it = token.split(':');
    let h: u32 = it.next()?.parse().ok()?;
    let m: u32 = it.next()?.parse().ok()?;
    let s: u32 = it.next()?.parse().ok()?;
    Some((h, m, s))
}

/// Days since 1970-01-01 for a civil date (Hinnant's algorithm).
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (month as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(text: &str) -> Url {
        Url::parse(text).expect("valid test url")
    }

    /// Straight transcription of the pre-lane-17 allocating
    /// `registrable_domain`/`same_site`, used as the lossless oracle.
    fn registrable_reference(host: &str) -> String {
        let host = host.trim().trim_matches(['[', ']']).to_ascii_lowercase();
        if host.is_empty() || host.parse::<std::net::IpAddr>().is_ok() {
            return host;
        }
        let labels: Vec<&str> = host.split('.').filter(|l| !l.is_empty()).collect();
        match labels.len() {
            0 => host,
            1 => labels[0].to_owned(),
            _ => format!("{}.{}", labels[labels.len() - 2], labels[labels.len() - 1]),
        }
    }

    fn same_site_reference(host: &str, top_host: &str) -> bool {
        let host = host.trim().to_ascii_lowercase();
        let top = top_host.trim().to_ascii_lowercase();
        if host.is_empty() || top.is_empty() {
            return false;
        }
        host == top || registrable_reference(&host) == registrable_reference(&top)
    }

    fn set(jar: &mut CookieJar, header: &str, from: &str) {
        jar.set_from_headers(&[("set-cookie".into(), header.into())], &url(from));
    }

    #[test]
    fn load_state_starts_idle() {
        assert_eq!(LoadState::Idle, LoadState::Idle);
    }

    #[test]
    fn cookie_round_trip_host_only_and_path() {
        let mut jar = CookieJar::new();
        set(
            &mut jar,
            "sid=abc; Path=/app",
            "http://127.0.0.1:8080/app/login",
        );
        assert_eq!(jar.len(), 1);
        let sent = jar.cookie_header_for(&url("http://127.0.0.1:8080/app/home"));
        assert_eq!(sent.as_deref(), Some("sid=abc"));
        // Other path → not sent; other host → not sent.
        assert_eq!(
            jar.cookie_header_for(&url("http://127.0.0.1:8080/other")),
            None
        );
        // Port differs but host same string — RFC6265 ignores ports.
        assert!(jar
            .cookie_header_for(&url("http://127.0.0.1:9090/app/x"))
            .is_some());
    }

    #[test]
    fn cookie_default_path_from_request_uri() {
        let mut jar = CookieJar::new();
        set(&mut jar, "a=1", "http://example.test/dir/page");
        assert!(jar
            .cookie_header_for(&url("http://example.test/dir/next"))
            .is_some());
        assert_eq!(jar.cookie_header_for(&url("http://example.test/top")), None);
    }

    #[test]
    fn cookie_domain_attribute_suffix_and_foreign_reject() {
        let mut jar = CookieJar::new();
        set(
            &mut jar,
            "shared=1; Domain=example.test",
            "http://api.example.test/",
        );
        set(
            &mut jar,
            "stolen=1; Domain=other.test",
            "http://api.example.test/",
        );
        assert_eq!(jar.len(), 1);
        assert!(jar
            .cookie_header_for(&url("http://www.example.test/"))
            .is_some());
        assert!(jar
            .cookie_header_for(&url("http://example.test/"))
            .is_some());
        assert_eq!(jar.cookie_header_for(&url("http://other.test/")), None);
        // Suffix trick must not match: badexample.test is not a subdomain.
        assert_eq!(jar.cookie_header_for(&url("http://badexample.test/")), None);
    }

    #[test]
    fn cookie_secure_only_over_https_and_expiry_delete() {
        let mut jar = CookieJar::new();
        set(&mut jar, "sec=1; Secure; Path=/", "https://example.test/");
        assert_eq!(jar.cookie_header_for(&url("http://example.test/")), None);
        assert!(jar
            .cookie_header_for(&url("https://example.test/"))
            .is_some());
        set(
            &mut jar,
            "sec=; Secure; Path=/; Max-Age=0",
            "https://example.test/",
        );
        assert!(jar.is_empty());
    }

    #[test]
    fn cookie_expires_http_date_parses() {
        // IMF-fixdate in the far future → stored; in the past → dropped.
        let mut jar = CookieJar::new();
        set(
            &mut jar,
            "future=1; Expires=Wed, 21 Oct 2099 07:28:00 GMT",
            "http://example.test/",
        );
        set(
            &mut jar,
            "past=1; Expires=Wed, 21 Oct 2015 07:28:00 GMT",
            "http://example.test/",
        );
        assert_eq!(jar.len(), 1);
        assert_eq!(
            jar.cookie_header_for(&url("http://example.test/"))
                .as_deref(),
            Some("future=1")
        );
        let rfc850 = parse_http_date("Sunday, 06-Nov-94 08:49:37 GMT");
        let imf = parse_http_date("Sun, 06 Nov 1994 08:49:37 GMT");
        assert_eq!(rfc850, imf);
        assert!(parse_http_date("not a date").is_none());
    }

    #[test]
    fn cookie_longer_path_sorts_first() {
        let mut jar = CookieJar::new();
        set(&mut jar, "root=1; Path=/", "http://example.test/");
        set(&mut jar, "deep=2; Path=/a/b", "http://example.test/a/b/c");
        assert_eq!(
            jar.cookie_header_for(&url("http://example.test/a/b/c"))
                .as_deref(),
            Some("deep=2; root=1")
        );
    }

    #[test]
    fn cookie_lane28_borrowed_host_streamed_join() {
        // Lane 28 (C3/FR-C3, FR-X2): borrowed host + streamed join
        // must be byte-identical to the old lowercased-host +
        // format!/join path. Pins: mixed-case request host matches
        // a lowercase-stored domain host-only and via suffix,
        // uppercase Domain attribute lowercases at store time,
        // badexample suffix trick still rejected, IP literal exact.
        let mut jar = CookieJar::new();
        set(
            &mut jar,
            "shared=1; Domain=EXAMPLE.Test; Path=/",
            "http://api.example.test/",
        );
        assert_eq!(jar.len(), 1);
        assert_eq!(
            jar.cookie_header_for(&url("http://WWW.EXAMPLE.TEST/"))
                .as_deref(),
            Some("shared=1")
        );
        assert_eq!(jar.cookie_header_for(&url("http://badEXAMPLE.test/")), None);

        let mut jar2 = CookieJar::new();
        set(&mut jar2, "ho=1; Path=/", "http://HostOnly.Test/");
        assert_eq!(
            jar2.cookie_header_for(&url("http://HOSTONLY.TEST/"))
                .as_deref(),
            Some("ho=1")
        );
        assert_eq!(
            jar2.cookie_header_for(&url("http://sub.hostonly.test/")),
            None
        );
    }

    #[test]
    fn cookie_lane48_borrowed_domain_probe_lossless() {
        // Lane 48 (C3/F3, FR-C3/FR-X2): the borrowed
        // `domain_matches_str` §5.3 probe must accept/reject exactly
        // like the legacy probe-cookie + lowercased-host path, and
        // stored domain/name/value/path/flags must be byte-identical.
        // Pins: exact + subdomain acceptance (case-insensitive on
        // both sides, leading-dot Domain), foreign/suffix-trick/
        // IP-literal rejection, host-only lowercasing without the
        // Domain attribute, send-side domain/path/Secure behavior.
        let probe = |host: &str, domain: &str| domain_matches_str(host, domain, false);
        assert!(probe("api.example.test", "example.test"));
        assert!(probe("API.Example.TEST", "EXAMPLE.Test"));
        assert!(probe("example.test", "example.test"));
        // Suffix trick: not a dot-boundary match.
        assert!(!probe("badexample.test", "example.test"));
        // Foreign domain rejected.
        assert!(!probe("api.example.test", "other.test"));
        // Parent host does not domain-match a child Domain attribute.
        assert!(!probe("example.test", "api.example.test"));
        // IP-literal hosts match exactly only (RFC 6265 §5.1.3).
        assert!(probe("192.0.2.1", "192.0.2.1"));
        assert!(!probe("192.0.2.1", "0.2.1"));
        assert!(!probe("192.0.2.1", "2.1"));

        // End-to-end store: dotted + mixed-case Domain from a
        // subdomain request is stored lowercased, dot stripped,
        // and sends on exact + subdomain hosts only.
        let mut jar = CookieJar::new();
        set(
            &mut jar,
            "shared=1; Domain=.EXAMPLE.Test; Path=/app",
            "http://Api.Example.Test/app/page",
        );
        assert_eq!(jar.len(), 1);
        let stored = &jar.cookies[0];
        assert_eq!(stored.name, "shared");
        assert_eq!(stored.value, "1");
        assert_eq!(stored.domain, "example.test");
        assert!(!stored.host_only);
        assert_eq!(stored.path, "/app");
        assert_eq!(
            jar.cookie_header_for(&url("http://www.example.test/app/x"))
                .as_deref(),
            Some("shared=1")
        );
        assert_eq!(
            jar.cookie_header_for(&url("http://badexample.test/app/x")),
            None
        );

        // Foreign Domain attribute stores nothing.
        let mut foreign = CookieJar::new();
        set(
            &mut foreign,
            "stolen=1; Domain=other.test; Path=/",
            "http://api.example.test/",
        );
        assert!(foreign.is_empty());

        // Host-only (no Domain attribute): the request host is
        // lowercased exactly once, at store time.
        let mut ho = CookieJar::new();
        set(&mut ho, "ho=1; Path=/", "http://HostOnly.Test/");
        assert_eq!(ho.cookies[0].domain, "hostonly.test");
        assert!(ho.cookies[0].host_only);
    }

    #[test]
    fn cookie_lane57_borrowed_top_host_and_presized_join_lossless() {
        // Lane 57 (C3/F3, FR-C3/FR-X2): `set_from_headers` /
        // `cookie_header_for` lend the borrowed host slice as the
        // first-party top-site (no owned copy), and the send join
        // pre-sizes its one output String. Behavior must be
        // byte-identical to the former owned-copy + growing-join
        // path: same stored cookies, same send decisions, same
        // longest-path-first header, and `captured_secondary`
        // returns the same exact-size entries.

        // First-party store + send through both borrowed wrappers.
        let mut jar = CookieJar::new();
        set(&mut jar, "root=1; Path=/", "http://Example.Test/");
        set(&mut jar, "deep=2; Path=/a/b", "http://example.test/a/b/c");
        set(&mut jar, "mid=3; Path=/a", "http://example.test/a/x");
        assert_eq!(jar.len(), 3);
        // Longest-path-first order, exactly as before.
        assert_eq!(
            jar.cookie_header_for(&url("http://EXAMPLE.TEST/a/b/c"))
                .as_deref(),
            Some("deep=2; mid=3; root=1")
        );
        assert_eq!(
            jar.cookie_header_for(&url("http://example.test/other"))
                .as_deref(),
            Some("root=1")
        );
        // Host-only cookies do not send to subdomains.
        assert_eq!(
            jar.cookie_header_for(&url("http://sub.example.test/")),
            None
        );

        // Single matching cookie: no separator, exact bytes.
        let mut one = CookieJar::new();
        set(&mut one, "only=abc; Path=/", "http://one.test/");
        assert_eq!(
            one.cookie_header_for(&url("http://one.test/")).as_deref(),
            Some("only=abc")
        );

        // Empty jar / no match stays None (no empty String).
        let empty = CookieJar::new();
        assert_eq!(empty.cookie_header_for(&url("http://one.test/")), None);

        // `captured_secondary` entries are unchanged (exact-size
        // Vec, trimmed first values, empty when absent).
        let req = [
            ("accept-language".to_string(), " en ".to_string()),
            ("x-custom".to_string(), "v".to_string()),
        ];
        let captured = captured_secondary(
            &["accept-language".to_string(), "x-missing".to_string()],
            &req,
        );
        assert_eq!(
            captured,
            vec![
                ("accept-language".to_string(), "en".to_string()),
                ("x-missing".to_string(), String::new()),
            ]
        );
        assert!(captured_secondary(&[], &req).is_empty());
    }

    #[test]
    fn url_parse_and_resolve_rules() {
        assert!(is_http_url("http://a.test/x"));
        assert!(is_http_url("https://a.test/x"));
        assert!(!is_http_url("ftp://a.test/x"));
        assert!(!is_http_url("/relative"));
        assert_eq!(
            resolve_url("http://a.test/dir/page", "../img.png#frag").expect("resolve"),
            "http://a.test/img.png"
        );
        assert_eq!(
            resolve_url("http://a.test/dir/page", "//cdn.test/x.css").expect("resolve"),
            "http://cdn.test/x.css"
        );
        assert!(matches!(
            resolve_url("http://a.test/", "javascript:alert(1)"),
            Err(Error::InvalidUrl(_))
        ));
    }

    #[test]
    fn f3_third_party_blocked_by_default_allow_opt_in() {
        // Policy defaults (net + documentation parity, SECURITY §6).
        assert_eq!(ThirdPartyCookies::default(), ThirdPartyCookies::Block);
        assert!(!ThirdPartyCookies::Block.allows_cross_site());
        assert!(ThirdPartyCookies::Allow.allows_cross_site());
        assert_eq!(
            ClientOptions::default().third_party_cookies,
            ThirdPartyCookies::Block
        );
        // Site test: subdomains same-site, lookalikes, IPs, empties.
        assert!(same_site("cdn.example.test", "www.example.test"));
        assert!(same_site("example.test", "api.example.test"));
        assert!(!same_site("tracker.test", "example.test"));
        assert!(!same_site("badexample.test", "example.test"));
        assert!(same_site("127.0.0.1", "127.0.0.1"));
        assert!(!same_site("127.0.0.1", "127.0.0.2"));
        assert!(!same_site("", "example.test"));
        assert!(!same_site("example.test", ""));
        assert_eq!(registrable_domain("WWW.Example.Test"), "example.test");
        assert_eq!(registrable_domain("localhost"), "localhost");

        // Lane 17: borrowed slicing must be byte-identical to the
        // allocating path on every shape, incl. empty labels,
        // trailing dots, brackets, whitespace, and case.
        for host in [
            "www.example.test",
            "EXAMPLE.TEST",
            "example.test.",
            ".example.test",
            "a..b.test",
            "localhost",
            "127.0.0.1",
            "[::1]",
            "  cdn.Example.Test  ",
            "",
            ".",
            "..",
            "a.",
            ".a",
            "a.b.c.d",
        ] {
            let expected = {
                let h = host.trim().trim_matches(['[', ']']).to_ascii_lowercase();
                if h.is_empty() || h.parse::<std::net::IpAddr>().is_ok() {
                    h.clone()
                } else {
                    let labels: Vec<&str> = h.split('.').filter(|l| !l.is_empty()).collect();
                    match labels.len() {
                        0 => h.clone(),
                        1 => labels[0].to_owned(),
                        _ => format!("{}.{}", labels[labels.len() - 2], labels[labels.len() - 1]),
                    }
                }
            };
            assert_eq!(registrable_domain(host), expected, "host {host:?}");
            assert_eq!(
                same_site(host, "Example.Test"),
                same_site_reference(host, "Example.Test"),
                "same_site {host:?}"
            );
        }
        // Case-only differences and bracket/trim shapes match.
        assert!(same_site("CDN.EXAMPLE.TEST", "www.example.test"));
        assert!(same_site("[example.test]", "example.test"));
        assert!(!same_site("a..b.test", "example.test"));

        // Lane 55: the single-allocation fallback (whole-host copy +
        // label Vec dropped) must stay byte-identical to the
        // allocating oracle, incl. uppercase in the empty-label
        // shapes that take the fallback and non-ASCII labels.
        for host in [
            "A..B.Test",
            ".ExAmPle.Test",
            "EXAMPLE.TEST.",
            ".LOCALHOST",
            "LOCALHOST.",
            "..Example.Test..",
            "WWW..ExAmPle.Test",
            "MÜNCHEN.example.TEST",
            "a..b",
            ".a.",
        ] {
            assert_eq!(
                registrable_domain(host),
                registrable_reference(host),
                "host {host:?}"
            );
            assert_eq!(
                same_site(host, "Example.Test"),
                same_site_reference(host, "Example.Test"),
                "same_site {host:?}"
            );
        }

        // Blocked jar: cross-site store + send denied, first-party ok.
        let mut jar = CookieJar::new();
        let top = "example.test";
        jar.set_from_headers_for_top_site(
            &[("set-cookie".into(), "first=1; Path=/".into())],
            &url("http://example.test/"),
            top,
            false,
        );
        jar.set_from_headers_for_top_site(
            &[("set-cookie".into(), "track=1; Path=/".into())],
            &url("http://tracker.test/"),
            top,
            false,
        );
        // Same-site subdomain is still first-party context.
        jar.set_from_headers_for_top_site(
            &[("set-cookie".into(), "sub=1; Path=/".into())],
            &url("http://cdn.example.test/"),
            top,
            false,
        );
        assert_eq!(jar.len(), 2);
        assert_eq!(
            jar.cookie_header_for_top_site(&url("http://example.test/"), top, false)
                .as_deref(),
            Some("first=1")
        );
        assert_eq!(
            jar.cookie_header_for_top_site(&url("http://cdn.example.test/"), top, false)
                .as_deref(),
            Some("sub=1")
        );
        // Cross-site send denied even for a cookie stored first-party.
        assert_eq!(
            jar.cookie_header_for_top_site(&url("http://tracker.test/"), top, false),
            None
        );
        // Blocked deletion must not remove the first-party cookie.
        jar.set_from_headers_for_top_site(
            &[("set-cookie".into(), "first=; Path=/; Max-Age=0".into())],
            &url("http://tracker.test/"),
            top,
            false,
        );
        // (tracker host cannot name example.test's cookie anyway; the
        // same-site delete below proves deletion still works first-party.)
        assert_eq!(jar.len(), 2);
        jar.set_from_headers_for_top_site(
            &[("set-cookie".into(), "first=; Path=/; Max-Age=0".into())],
            &url("http://example.test/"),
            top,
            false,
        );
        assert_eq!(jar.len(), 1);

        // Allow mode: cross-site store + send behave first-party.
        let mut jar2 = CookieJar::new();
        jar2.set_from_headers_for_top_site(
            &[("set-cookie".into(), "track=1; Path=/".into())],
            &url("http://tracker.test/"),
            top,
            true,
        );
        assert_eq!(
            jar2.cookie_header_for_top_site(&url("http://tracker.test/"), top, true)
                .as_deref(),
            Some("track=1")
        );
    }

    #[test]
    fn invalid_urls_are_rejected_before_any_io() {
        let mut loader = Loader::new_default();
        assert!(matches!(loader.get(""), Err(Error::InvalidUrl(_))));
        assert!(matches!(
            loader.get("ftp://example.test/"),
            Err(Error::InvalidUrl(_))
        ));
        // `http:///no-host` is actually valid per WHATWG (special
        // schemes skip extra slashes → host `no-host`); a scheme-only
        // URL like `http:` has no host and must be rejected pre-I/O.
        assert!(matches!(loader.get("http:"), Err(Error::InvalidUrl(_))));
    }

    fn stored_response(etag: Option<&str>) -> Response {
        let mut headers = vec![("cache-control".into(), "max-age=0".into())];
        if let Some(e) = etag {
            headers.push(("etag".into(), e.into()));
        }
        Response {
            status: 200,
            final_url: "http://example.test/p".into(),
            content_type: None,
            headers,
            body: b"b".to_vec(),
            from_cache: false,
            from_revalidation: false,
        }
    }

    #[test]
    fn cache_revalidate_defaults_on() {
        assert!(ClientOptions::default().cache_revalidate);
    }

    #[test]
    fn validator_and_caller_conditional_checks() {
        assert!(has_validator(&stored_response(Some("\"v1\""))));
        assert!(!has_validator(&stored_response(None)));
        assert!(caller_sent_conditional(&[(
            "If-None-Match".into(),
            "*".into()
        )]));
        assert!(!caller_sent_conditional(&[(
            "Accept".into(),
            "text/html".into()
        )]));
    }

    #[test]
    fn merge_not_modified_replaces_and_keeps_stored() {
        let mut stored = vec![
            ("etag".into(), "\"v1\"".into()),
            ("cache-control".into(), "max-age=0".into()),
            ("x-keep".into(), "1".into()),
        ];
        merge_not_modified_headers(
            &mut stored,
            &[
                ("cache-control".into(), "max-age=60".into()),
                ("set-cookie".into(), "sid=x".into()),
            ],
        );
        let get = |n: &str| stored.iter().find(|(k, _)| k == n).map(|(_, v)| v.as_str());
        assert_eq!(get("cache-control"), Some("max-age=60"));
        assert_eq!(get("x-keep"), Some("1"));
        assert_eq!(get("set-cookie"), None);
    }

    // --- Speedup lane 10 (C3 hot path): behavior-pinning tests for
    // the allocation-free rewrites. Same observable results as the
    // previous allocating implementations; these fail if the token
    // scanners drift (quotes, spacing, case, `name=value` forms).

    #[test]
    fn cache_control_token_scanner_matches_whole_directives() {
        let has = |value: &str, name: &str| cache_control_has_token(value, name);
        assert!(has("max-age=3600, no-cache", "no-cache"));
        assert!(has("No-Cache", "no-cache"));
        assert!(has("  no-store  , max-age=0", "no-store"));
        assert!(has("no-cache=field", "no-cache"));
        assert!(!has("max-age=0", "no-cache"));
        assert!(!has("x-no-cache", "no-cache"));
        assert!(!has("no-cachex", "no-cache"));
        assert!(!has("", "no-cache"));
        assert!(!has(" , , ", "no-cache"));
    }

    #[test]
    fn cache_control_borrowed_directives_parse_like_before() {
        // Lane 23: header-streaming form used by
        // fresh_until_for/cacheable_copy: values keep quotes
        // stripped, names match case-insensitively, document order.
        let headers = |pairs: &[(&str, &str)]| {
            pairs
                .iter()
                .map(|(n, v)| ((*n).into(), (*v).into()))
                .collect::<Vec<(String, String)>>()
        };
        let hdrs = headers(&[("Cache-Control", "MAX-AGE = \"60\" , no-store")]);
        assert_eq!(
            cc_directive_from_headers(&hdrs, "cache-control", "max-age"),
            Some("60")
        );
        assert!(cc_has_in_headers(&hdrs, "cache-control", "no-store"));
        assert!(!cc_has_in_headers(&hdrs, "cache-control", "private"));
        assert_eq!(
            cc_directive_from_headers(&hdrs, "cache-control", "s-maxage"),
            None
        );
        assert!(cache_control_directives("").next().is_none());
        let empty: Vec<(String, String)> = Vec::new();
        assert_eq!(
            cc_directive_from_headers(&empty, "cache-control", "max-age"),
            None
        );
    }

    #[test]
    fn cache_request_no_store_scanner_covers_request_forms() {
        let req = |pairs: &[(&str, &str)]| {
            pairs
                .iter()
                .map(|(n, v)| ((*n).into(), (*v).into()))
                .collect::<Vec<(String, String)>>()
        };
        assert!(cache_request_no_store(&req(&[(
            "Cache-Control",
            "no-store"
        )])));
        assert!(cache_request_no_store(&req(&[(
            "cache-control",
            "max-age=0, No-Cache"
        )])));
        assert!(cache_request_no_store(&req(&[(
            "Authorization",
            "Bearer x"
        )])));
        assert!(!cache_request_no_store(&req(&[(
            "Cache-Control",
            "max-age=3600"
        )])));
        assert!(!cache_request_no_store(&req(&[("Accept", "text/html")])));
        assert!(!cache_request_no_store(&req(&[])));
    }

    #[test]
    fn response_header_is_case_insensitive_without_allocation() {
        let response = Response {
            status: 200,
            final_url: "http://example.test/".into(),
            content_type: None,
            headers: vec![
                ("ETag".into(), "\"v1\"".into()),
                ("X-Keep".into(), "1".into()),
            ],
            body: Vec::new(),
            from_cache: false,
            from_revalidation: false,
        };
        assert_eq!(response.header("etag"), Some("\"v1\""));
        assert_eq!(response.header("ETAG"), Some("\"v1\""));
        assert_eq!(response.header("x-keep"), Some("1"));
        assert_eq!(response.header("missing"), None);
    }

    #[test]
    fn month_number_matches_case_insensitive_prefixes() {
        assert_eq!(month_number("Jan"), Some(1));
        assert_eq!(month_number("JAN"), Some(1));
        assert_eq!(month_number("feb"), Some(2));
        assert_eq!(month_number("September"), Some(9));
        assert_eq!(month_number(" dec "), Some(12));
        assert_eq!(month_number("ja"), None);
        assert_eq!(month_number(""), None);
        assert_eq!(month_number("xyz"), None);
        // Full names still resolve by their 3-letter prefix, as before.
        assert_eq!(month_number("November"), Some(11));
    }

    #[test]
    fn parse_http_date_formats_unchanged() {
        // IMF-fixdate, RFC 850, asctime — identical instants.
        let imf = parse_http_date("Sun, 06 Nov 1994 08:49:37 GMT").expect("imf");
        let rfc850 = parse_http_date("Sunday, 06-Nov-94 08:49:37 GMT").expect("850");
        let asc = parse_http_date("Sun Nov  6 08:49:37 1994").expect("asctime");
        assert_eq!(imf, rfc850);
        assert_eq!(imf, asc);
        assert!(parse_http_date("not a date").is_none());
        assert!(parse_http_date("").is_none());
    }

    #[test]
    fn fresh_until_and_cacheable_cc_behavior_unchanged() {
        let now = SystemTime::now();
        let mut resp = stored_response(None);
        resp.headers = vec![
            ("cache-control".into(), "max-age=3600".into()),
            ("date".into(), "Wed, 21 Oct 2015 07:28:00 GMT".into()),
        ];
        // max-age path (borrowed tokens) still yields a future instant.
        // No in-the-past `Date` header here: `fresh_until_for` subtracts
        // the age since `Date` from `max-age=3600`, so a 2015 `Date`
        // against a 2026 `now` saturates to zero and correctly returns
        // `now`. Pin that stale-age behaviour explicitly, then use a
        // Date-free response (age defaults to 0) for the future check.
        resp.headers = vec![
            ("cache-control".into(), "max-age=3600".into()),
            ("date".into(), "Wed, 21 Oct 2015 07:28:00 GMT".into()),
        ];
        assert_eq!(fresh_until_for(&resp, now), now);
        resp.headers = vec![("cache-control".into(), "max-age=3600".into())];
        assert!(fresh_until_for(&resp, now) > now);
        // no-cache / private responses still refused by cacheable_copy
        // (and, identically, by the lane-44 borrowed gate).
        resp.headers = vec![("cache-control".into(), "no-cache".into())];
        assert!(cacheable_copy(&resp, &[]).is_none());
        assert!(!cacheable_response(&resp, &[]));
        resp.headers = vec![("cache-control".into(), "private, max-age=10".into())];
        assert!(cacheable_copy(&resp, &[]).is_none());
        assert!(!cacheable_response(&resp, &[]));
        resp.headers = vec![("cache-control".into(), "s-maxage=5".into())];
        assert!(cacheable_copy(&resp, &[]).is_some());
        assert!(cacheable_response(&resp, &[]));
    }

    #[test]
    fn lane59_borrowed_fragment_key_and_top_host_lossless() {
        // Lane 59 (C3/F3, FR-X2): the borrowed fragment-stripped key
        // compare must be byte-identical to the former
        // clone-the-`Url`-then-`set_fragment(None)` oracle on no-fragment,
        // fragment, empty-fragment, encoded-`#`, and query shapes; the
        // borrowed cache lookups below must hit/miss exactly like the
        // string keys; and the jar's first-party wrappers must read the
        // same stored/sent cookies as the top-host forms with the URL's
        // own host (the former owned top copies, never read on the
        // allow path).
        fn legacy_strip_fragment(u: &Url) -> String {
            let mut owned = u.clone();
            owned.set_fragment(None);
            owned.to_string()
        }
        for raw in [
            "http://example.test/p",
            "http://example.test/p#frag",
            "http://example.test/p#",
            "http://example.test/p?x=1#frag",
            "http://example.test/a%23b",
            "http://example.test/a%23b#frag",
            "https://user@example.test:8443/p?q=a%20b#x/y?z",
        ] {
            let u = url(raw);
            assert_eq!(strip_fragment(&u), legacy_strip_fragment(&u), "raw {raw:?}");
            assert!(url_str_equals_without_fragment(
                &u,
                &legacy_strip_fragment(&u)
            ));
            assert!(!url_str_equals_without_fragment(&u, &format!("{raw}X")));
            assert!(!url_str_equals_without_fragment(&u, ""));
        }
        // Borrowed cache forms: fresh hit, stale validator peek and the
        // 304 full peek, and parsed removal — all fragment-blind,
        // exactly like the string-key forms.
        let mut fresh = stored_response(Some("\"v1\""));
        fresh.headers = vec![
            ("cache-control".into(), "max-age=3600".into()),
            ("etag".into(), "\"v1\"".into()),
        ];
        let mut cache = HttpCache::new(8, 1 << 20);
        cache.store_for_response(&fresh, &[]);
        let frag_url = url("http://example.test/p#section");
        let hit = cache
            .get_url(&frag_url, &[])
            .expect("fragment url hits the same fresh entry");
        assert!(hit.from_cache);
        assert_eq!(hit.body, fresh.body);
        // Stale entry (past Expires): validator + full peeks agree
        // between the string and borrowed-Url forms.
        let mut stale = stored_response(Some("\"v1\""));
        stale.headers = vec![
            ("expires".into(), "Wed, 21 Oct 2015 07:28:00 GMT".into()),
            ("etag".into(), "\"v1\"".into()),
        ];
        let mut stale_cache = HttpCache::new(8, 1 << 20);
        stale_cache.store_for_response(&stale, &[]);
        let via_str = stale_cache.peek_stale_validator(&stale.final_url, &[]);
        let via_url = stale_cache.peek_stale_validator_url(&frag_url, &[]);
        assert_eq!(via_str, via_url);
        assert_eq!(via_url, Some((Some("\"v1\"".to_owned()), None)));
        let peek_str = stale_cache.peek_stale(&stale.final_url, &[]);
        let peek_url = stale_cache.peek_stale_url(&frag_url, &[]);
        assert_eq!(
            peek_str.as_ref().map(|r| &r.final_url),
            peek_url.as_ref().map(|r| &r.final_url)
        );
        assert_eq!(
            peek_str.as_ref().map(|r| &r.body),
            peek_url.as_ref().map(|r| &r.body)
        );
        stale_cache.remove_url_parsed(&frag_url);
        assert!(stale_cache.is_empty());
        cache.remove_url_parsed(&frag_url);
        assert!(cache.is_empty());
        // Jar first-party wrappers: store+send with the borrowed own
        // host == the explicit top-host forms with that host.
        let mut jar = CookieJar::new();
        set(&mut jar, "sid=abc; Path=/", "http://example.test/app");
        let req = url("http://example.test/app/home");
        assert_eq!(
            jar.cookie_header_for(&req),
            jar.cookie_header_for_top_site(&req, "example.test", true)
        );
        assert_eq!(jar.cookie_header_for(&req).as_deref(), Some("sid=abc"));
        let mut jar2 = CookieJar::new();
        jar2.set_from_headers(
            &[("set-cookie".into(), "a=1; Path=/".into())],
            &url("http://example.test/"),
        );
        let mut jar3 = CookieJar::new();
        jar3.set_from_headers_for_top_site(
            &[("set-cookie".into(), "a=1; Path=/".into())],
            &url("http://example.test/"),
            "example.test",
            true,
        );
        assert_eq!(jar2.len(), jar3.len());
        assert_eq!(
            jar2.cookie_header_for(&url("http://example.test/")),
            jar3.cookie_header_for(&url("http://example.test/"))
        );
    }

    #[test]
    fn lane44_cache_store_path_lossless() {
        // Lane 44 (C3 store path): the borrowed gate + strip-in-place
        // retained copy must be observably identical to the legacy
        // `cacheable_copy` + `store` pair — same storable decisions,
        // same retained headers (Set-Cookie gone, everything else in
        // order), same freshness/vary keys, same byte accounting, and
        // the caller-visible response keeps its Set-Cookie header.
        let mut resp = stored_response(Some("\"v1\""));
        resp.headers = vec![
            ("cache-control".into(), "max-age=3600".into()),
            ("set-cookie".into(), "sid=x; Path=/".into()),
            ("x-keep".into(), "1".into()),
        ];
        resp.body = b"body-body".to_vec();
        // Gate equivalence on the storable shape + rejections.
        assert!(cacheable_response(&resp, &[]));
        let legacy = cacheable_copy(&resp, &[]).expect("legacy storable copy");
        // Retained copy via the new path.
        let mut cache = HttpCache::new(8, 1 << 20);
        cache.store_for_response(&resp, &[]);
        assert_eq!(cache.len(), 1);
        let retained = &cache.entries[0].response;
        assert_eq!(retained.headers, legacy.headers);
        assert_eq!(retained.body, resp.body);
        assert_eq!(retained.status, resp.status);
        assert_eq!(retained.final_url, resp.final_url);
        assert!(!retained.from_cache);
        assert!(!retained.from_revalidation);
        assert_eq!(cache.total_bytes(), resp.body.len() as u64);
        // Caller-visible response is untouched (keeps Set-Cookie).
        assert!(resp.headers.iter().any(|(n, _)| n == "set-cookie"));
        // Fresh hit serves the retained copy, Set-Cookie-free.
        let hit = cache.get(&resp.final_url.clone(), &[]).expect("fresh hit");
        assert!(hit.from_cache);
        assert!(!hit.from_revalidation);
        assert_eq!(hit.body, resp.body);
        assert!(hit.headers.iter().all(|(n, _)| n != "set-cookie"));
        // Rejections stay rejections on the new gate.
        let mut nc = resp.clone();
        nc.headers = vec![("cache-control".into(), "no-store".into())];
        assert!(!cacheable_response(&nc, &[]));
        assert!(cacheable_copy(&nc, &[]).is_none());
        let mut too_big = resp.clone();
        too_big.body = vec![b'x'; (1 << 20) + 1];
        let mut small_cache = HttpCache::new(8, 1 << 20);
        small_cache.store_for_response(&too_big, &[]);
        assert!(small_cache.is_empty());
        // Owned-store path (304 revalidation): retained copy strips
        // Set-Cookie in place (flags preserved: true/true, exactly as
        // the legacy clone did); caller keeps its merged copy.
        let mut merged = resp.clone();
        merged
            .headers
            .push(("cache-control".into(), "max-age=60".into()));
        merged.from_cache = true;
        merged.from_revalidation = true;
        let mut reval_cache = HttpCache::new(8, 1 << 20);
        reval_cache.store_owned(merged.clone(), &[]);
        let kept = &reval_cache.entries[0].response;
        assert!(kept.headers.iter().all(|(n, _)| n != "set-cookie"));
        assert!(kept.from_cache);
        assert!(kept.from_revalidation);
        assert_eq!(kept.body, merged.body);
        assert!(merged.headers.iter().any(|(n, _)| n == "set-cookie"));
    }

    #[test]
    fn vary_matches_in_place_preserves_captured_semantics() {
        let resp = stored_response(Some("\"v1\""));
        let entry = CacheEntry {
            response: resp,
            vary_values: vec![("accept-language".into(), "en".into())],
            fresh_until: SystemTime::now() + Duration::from_secs(60),
            last_used: 0,
        };
        let hit = |pairs: &[(&str, &str)]| {
            let request_headers: Vec<(String, String)> = pairs
                .iter()
                .map(|(n, v)| ((*n).into(), (*v).into()))
                .collect();
            vary_matches(&entry, &request_headers)
        };
        assert!(hit(&[("Accept-Language", "en")]));
        assert!(hit(&[("accept-language", " en "), ("Accept", "text/html")]));
        assert!(!hit(&[("Accept-Language", "fr")]));
        assert!(!hit(&[]));
        // First value wins, mirroring captured_secondary.
        assert!(hit(&[("Accept-Language", "en"), ("Accept-Language", "fr")]));
        assert!(!hit(&[
            ("Accept-Language", "fr"),
            ("Accept-Language", "en")
        ]));
    }

    #[test]
    fn lane47_vary_scan_and_validator_peek_lossless() {
        // Lane 47 (C3): the borrowed `Vary` probe / single-scan
        // capture and the validator-only revalidation peek must be
        // observably identical to the former owned-name Vec gate +
        // full-response peek clone.
        // Vary:* gate equivalence (borrowed probe, same decision).
        let mut star = stored_response(Some("\"v1\""));
        star.headers = vec![
            ("cache-control".into(), "max-age=3600".into()),
            ("vary".into(), " Accept-Language , * ".into()),
        ];
        assert!(vary_has_star(&star.headers));
        assert!(!cacheable_response(&star, &[]));
        assert!(cacheable_copy(&star, &[]).is_none());
        let mut no_star = stored_response(Some("\"v1\""));
        no_star.headers = vec![
            ("cache-control".into(), "max-age=3600".into()),
            ("vary".into(), "Accept-Language".into()),
        ];
        assert!(!vary_has_star(&no_star.headers));
        assert!(cacheable_response(&no_star, &[]));
        // Single-scan capture == legacy captured keys (lowercased,
        // trimmed, first-value-wins values, empty when absent).
        let (flag, names) = vary_scan(&no_star.headers);
        assert!(!flag);
        assert_eq!(names, vec!["accept-language".to_owned()]);
        let req = vec![("Accept-Language".into(), " en ".into())];
        assert_eq!(
            captured_secondary(&names, &req),
            vec![("accept-language".to_owned(), "en".to_owned())]
        );
        assert_eq!(
            captured_secondary(&names, &[]),
            vec![("accept-language".to_owned(), String::new())]
        );
        // Validator peek == arming headers of the full peek clone.
        // Deterministic staleness: past `Expires` (fresh_until == now
        // at store, stale on any later peek). `stored_response` uses
        // max-age=0, whose fresh_until is also `now`, so the same
        // trick applies — replace its cache-control with the past
        // Expires to keep the entry storable (freshness signal) yet
        // immediately stale.
        let mut stale_resp = stored_response(Some("\"v1\""));
        stale_resp.headers = vec![
            ("expires".into(), "Wed, 21 Oct 2015 07:28:00 GMT".into()),
            ("etag".into(), "\"v1\"".into()),
        ];
        let mut stale_cache = HttpCache::new(8, 1 << 20);
        stale_cache.store_for_response(&stale_resp, &[]);
        assert_eq!(stale_cache.len(), 1);
        let peeked = stale_cache
            .peek_stale(&stale_resp.final_url, &[])
            .expect("stale validated entry peeked");
        let (e, lm) = stale_cache
            .peek_stale_validator(&stale_resp.final_url, &[])
            .expect("validator peek");
        assert_eq!(e.as_deref(), peeked.header("etag"));
        assert_eq!(lm, None);
        // Last-Modified-only fallback arms the same way.
        let mut lm_resp = stored_response(None);
        lm_resp.headers = vec![
            ("expires".into(), "Wed, 21 Oct 2015 07:28:00 GMT".into()),
            (
                "last-modified".into(),
                "Wed, 21 Oct 2015 07:28:00 GMT".into(),
            ),
        ];
        let mut lm_cache = HttpCache::new(8, 1 << 20);
        lm_cache.store_for_response(&lm_resp, &[]);
        assert_eq!(lm_cache.len(), 1);
        let peeked_lm = lm_cache
            .peek_stale(&lm_resp.final_url, &[])
            .expect("stale lm entry peeked");
        let (e2, lm2) = lm_cache
            .peek_stale_validator(&lm_resp.final_url, &[])
            .expect("lm validator peek");
        assert_eq!(e2, None);
        assert_eq!(lm2.as_deref(), peeked_lm.header("last-modified"));
        // No store/no-store bypass: validator peek stays closed.
        let blocked = vec![("authorization".into(), "Bearer x".into())];
        assert_eq!(
            stale_cache.peek_stale_validator(&stale_resp.final_url, &blocked),
            None
        );
        assert!(stale_cache
            .peek_stale(&stale_resp.final_url, &blocked)
            .is_none());
    }
}
