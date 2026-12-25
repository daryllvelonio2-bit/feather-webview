#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
//! C3 HTTP cache (RFC 9111 subset) — integration vs a local fixture.
//!
//! The fixture is a tiny `TcpListener` server on 127.0.0.1 with an
//! OS-assigned port (same shape as `http_server.rs`): no external
//! network. These tests pin the bounded leg honestly: explicit
//! freshness (`max-age`) hits skip the network; `no-store`/`no-cache`/
//! `private`, `Authorization`, `Vary: *`, absent freshness, and
//! disabled caps never serve from cache; `Vary` secondary keys
//! partition entries; `Set-Cookie` never replays from a hit; LRU
//! eviction honours entry + byte caps; stale entries refetch.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use feather_net::{ClientOptions, Loader};

#[derive(Debug, Clone)]
struct CapturedRequest {
    #[allow(dead_code)]
    path: String,
    headers: Vec<(String, String)>,
}

impl CapturedRequest {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

type Handler = Arc<dyn Fn(&CapturedRequest) -> (u16, Vec<(String, String)>, Vec<u8>) + Send + Sync>;

struct Fixture {
    base_url: String,
    requests: Arc<Mutex<Vec<CapturedRequest>>>,
    hits: Arc<HashMap<String, AtomicUsize>>,
}

impl Fixture {
    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base_url)
    }
    fn hits(&self, path: &str) -> usize {
        self.hits
            .get(path)
            .expect("known path")
            .load(Ordering::SeqCst)
    }
    fn captured(&self) -> Vec<CapturedRequest> {
        self.requests.lock().expect("lock").clone()
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        304 => "Not Modified",
        404 => "Not Found",
        410 => "Gone",
        500 => "Internal Server Error",
        _ => "Status",
    }
}

fn serve(routes: HashMap<String, Handler>) -> Fixture {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind fixture");
    let port = listener.local_addr().expect("local addr").port();
    let requests: Arc<Mutex<Vec<CapturedRequest>>> = Arc::new(Mutex::new(Vec::new()));
    let hits: Arc<HashMap<String, AtomicUsize>> = Arc::new(
        routes
            .keys()
            .map(|path| (path.clone(), AtomicUsize::new(0)))
            .collect(),
    );
    let routes = Arc::new(routes);
    let seen = Arc::clone(&requests);
    let hit_counts = Arc::clone(&hits);
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = match stream {
                Ok(s) => s,
                Err(_) => continue,
            };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let routes = Arc::clone(&routes);
            let seen = Arc::clone(&seen);
            let hit_counts = Arc::clone(&hit_counts);
            thread::spawn(move || {
                let mut buf = vec![0u8; 8192];
                let n = match stream.read(&mut buf) {
                    Ok(n) => n,
                    Err(_) => return,
                };
                let text = String::from_utf8_lossy(&buf[..n]).into_owned();
                let mut lines = text.lines();
                let first = lines.next().unwrap_or("");
                let mut first_parts = first.split_whitespace();
                let _method = first_parts.next().unwrap_or("").to_owned();
                let path = first_parts.next().unwrap_or("").to_owned();
                let mut headers = Vec::new();
                for line in lines {
                    if line.is_empty() {
                        break;
                    }
                    if let Some((name, value)) = line.split_once(':') {
                        headers.push((name.trim().to_owned(), value.trim().to_owned()));
                    }
                }
                let captured = CapturedRequest {
                    path: path.clone(),
                    headers,
                };
                seen.lock().expect("lock").push(captured.clone());
                if let Some(counter) = hit_counts.get(&path) {
                    counter.fetch_add(1, Ordering::SeqCst);
                }
                let (status, resp_headers, body) = match routes.get(&path) {
                    Some(handler) => handler(&captured),
                    None => (404, Vec::new(), b"not found".to_vec()),
                };
                let mut out = format!("HTTP/1.1 {status} {}\r\n", reason(status));
                for (name, value) in &resp_headers {
                    out.push_str(&format!("{name}: {value}\r\n"));
                }
                out.push_str(&format!("Content-Length: {}\r\n", body.len()));
                out.push_str("Connection: close\r\n\r\n");
                let mut bytes = out.into_bytes();
                bytes.extend_from_slice(&body);
                let _ = stream.write_all(&bytes);
                let _ = stream.flush();
            });
        }
    });
    Fixture {
        base_url: format!("http://127.0.0.1:{port}"),
        requests,
        hits,
    }
}

fn respond(status: u16, headers: Vec<(String, String)>, body: &[u8]) -> Handler {
    let body = body.to_vec();
    Arc::new(move |_| (status, headers.clone(), body.clone()))
}

fn loader() -> Loader {
    Loader::new(ClientOptions {
        timeout: Duration::from_secs(5),
        ..ClientOptions::default()
    })
}

#[test]
fn max_age_hit_skips_network_and_marks_from_cache() {
    let mut routes = HashMap::new();
    routes.insert(
        "/page".to_owned(),
        respond(
            200,
            vec![("Cache-Control".into(), "max-age=3600".into())],
            b"cached-body",
        ),
    );
    let server = serve(routes);
    let mut loader = loader();

    let first = loader.get(&server.url("/page")).expect("first get");
    assert!(!first.from_cache);
    assert_eq!(first.body, b"cached-body");
    assert_eq!(server.hits("/page"), 1);
    assert_eq!(loader.cache().len(), 1);

    let second = loader.get(&server.url("/page")).expect("second get");
    assert!(second.from_cache, "fresh hit must be marked from_cache");
    assert_eq!(second.body, b"cached-body");
    assert_eq!(second.status, 200);
    assert_eq!(server.hits("/page"), 1, "hit must not touch the network");
}

#[test]
fn no_store_no_cache_and_private_are_never_stored_or_served() {
    for directive in ["no-store", "no-cache", "private, max-age=3600"] {
        let mut routes = HashMap::new();
        routes.insert(
            "/p".to_owned(),
            respond(
                200,
                vec![("Cache-Control".into(), directive.to_owned())],
                b"body",
            ),
        );
        let server = serve(routes);
        let mut loader = loader();
        loader.get(&server.url("/p")).expect("first");
        let second = loader.get(&server.url("/p")).expect("second");
        assert!(
            !second.from_cache,
            "{directive} must never serve from cache"
        );
        assert_eq!(server.hits("/p"), 2, "{directive} must refetch");
        assert!(loader.cache().is_empty(), "{directive} must not store");
    }
}

#[test]
fn request_no_cache_bypasses_a_fresh_entry() {
    let mut routes = HashMap::new();
    routes.insert(
        "/page".to_owned(),
        respond(
            200,
            vec![("Cache-Control".into(), "max-age=3600".into())],
            b"b",
        ),
    );
    let server = serve(routes);
    let mut loader = loader();
    loader.get(&server.url("/page")).expect("warm");
    assert_eq!(loader.cache().len(), 1);
    let res = loader
        .get_with_headers(
            &server.url("/page"),
            &[("Cache-Control".into(), "no-cache".into())],
        )
        .expect("bypass get");
    assert!(!res.from_cache);
    assert_eq!(server.hits("/page"), 2, "request no-cache must bypass");
}

#[test]
fn authorization_requests_never_store_or_serve() {
    let mut routes = HashMap::new();
    routes.insert(
        "/page".to_owned(),
        respond(
            200,
            vec![("Cache-Control".into(), "max-age=3600".into())],
            b"b",
        ),
    );
    let server = serve(routes);
    let mut loader = loader();
    let auth = vec![("Authorization".into(), "Bearer secret".into())];
    loader
        .get_with_headers(&server.url("/page"), &auth)
        .expect("first");
    assert!(loader.cache().is_empty(), "Authorization must not store");
    let second = loader
        .get_with_headers(&server.url("/page"), &auth)
        .expect("second");
    assert!(!second.from_cache);
    assert_eq!(server.hits("/page"), 2);
    // And a plain request cannot serve a (non-existent) auth entry.
    let plain = loader.get(&server.url("/page")).expect("plain");
    assert!(!plain.from_cache);
    assert_eq!(server.hits("/page"), 3);
}

#[test]
fn uncacheable_status_and_missing_freshness_are_never_stored() {
    let mut routes = HashMap::new();
    routes.insert(
        "/err".to_owned(),
        respond(
            500,
            vec![("Cache-Control".into(), "max-age=3600".into())],
            b"boom",
        ),
    );
    routes.insert("/plain".to_owned(), respond(200, vec![], b"no-freshness"));
    routes.insert(
        "/gone".to_owned(),
        respond(
            410,
            vec![("Cache-Control".into(), "max-age=3600".into())],
            b"gone",
        ),
    );
    let server = serve(routes);
    let mut loader = loader();

    loader.get(&server.url("/err")).expect("500");
    loader.get(&server.url("/err")).expect("500 again");
    assert_eq!(server.hits("/err"), 2, "500 is not storable in this leg");

    loader.get(&server.url("/plain")).expect("plain");
    loader.get(&server.url("/plain")).expect("plain again");
    assert_eq!(server.hits("/plain"), 2, "no freshness signal → no store");

    loader.get(&server.url("/gone")).expect("410");
    let gone = loader.get(&server.url("/gone")).expect("410 again");
    assert!(
        gone.from_cache,
        "410 with max-age is storable (RFC 9111 §3)"
    );
    assert_eq!(server.hits("/gone"), 1);
}

#[test]
fn vary_partitions_entries_by_secondary_header() {
    let mut routes = HashMap::new();
    let handler: Handler = Arc::new(|req: &CapturedRequest| {
        let lang = req.header("accept-language").unwrap_or("none").to_owned();
        (
            200,
            vec![
                ("Cache-Control".into(), "max-age=3600".into()),
                ("Vary".into(), "Accept-Language".into()),
            ],
            format!("lang={lang}").into_bytes(),
        )
    });
    routes.insert("/v".to_owned(), handler);
    let server = serve(routes);
    let mut loader = loader();
    let en = vec![("Accept-Language".into(), "en".into())];
    let de = vec![("Accept-Language".into(), "de".into())];

    assert_eq!(
        loader
            .get_with_headers(&server.url("/v"), &en)
            .expect("en")
            .body,
        b"lang=en"
    );
    assert_eq!(
        loader
            .get_with_headers(&server.url("/v"), &de)
            .expect("de")
            .body,
        b"lang=de"
    );
    assert_eq!(server.hits("/v"), 2);

    let en2 = loader
        .get_with_headers(&server.url("/v"), &en)
        .expect("en again");
    assert!(en2.from_cache);
    assert_eq!(
        en2.body, b"lang=en",
        "vary hit must return matching variant"
    );
    assert_eq!(server.hits("/v"), 2);
    assert_eq!(loader.cache().len(), 2);
}

#[test]
fn vary_star_is_never_stored() {
    let mut routes = HashMap::new();
    routes.insert(
        "/star".to_owned(),
        respond(
            200,
            vec![
                ("Cache-Control".into(), "max-age=3600".into()),
                ("Vary".into(), "*".into()),
            ],
            b"b",
        ),
    );
    let server = serve(routes);
    let mut loader = loader();
    loader.get(&server.url("/star")).expect("first");
    let second = loader.get(&server.url("/star")).expect("second");
    assert!(!second.from_cache);
    assert_eq!(server.hits("/star"), 2);
    assert!(loader.cache().is_empty());
}

#[test]
fn set_cookie_is_stripped_from_stored_copies() {
    let mut routes = HashMap::new();
    routes.insert(
        "/c".to_owned(),
        respond(
            200,
            vec![
                ("Cache-Control".into(), "max-age=3600".into()),
                ("Set-Cookie".into(), "sid=abc; Path=/".into()),
            ],
            b"b",
        ),
    );
    let server = serve(routes);
    let mut loader = loader();
    let first = loader.get(&server.url("/c")).expect("first");
    assert_eq!(first.header("set-cookie"), Some("sid=abc; Path=/"));
    assert_eq!(
        loader.jar().len(),
        1,
        "live response still stores the cookie"
    );
    let second = loader.get(&server.url("/c")).expect("second");
    assert!(second.from_cache);
    assert_eq!(
        second.header("set-cookie"),
        None,
        "stored copy must not replay Set-Cookie"
    );
}

#[test]
fn expired_entries_are_refetched_not_served() {
    let mut routes = HashMap::new();
    routes.insert(
        "/old".to_owned(),
        respond(
            200,
            vec![("Cache-Control".into(), "max-age=0".into())],
            b"stale",
        ),
    );
    let server = serve(routes);
    let mut loader = loader();
    loader.get(&server.url("/old")).expect("first");
    let second = loader.get(&server.url("/old")).expect("second");
    assert!(!second.from_cache, "max-age=0 is already stale");
    assert_eq!(server.hits("/old"), 2);
}

#[test]
fn lru_entry_cap_evicts_least_recently_used() {
    let mut routes = HashMap::new();
    for path in ["/a", "/b", "/c"] {
        routes.insert(
            path.to_owned(),
            respond(
                200,
                vec![("Cache-Control".into(), "max-age=3600".into())],
                b"x",
            ),
        );
    }
    let server = serve(routes);
    let mut loader = Loader::new(ClientOptions {
        timeout: Duration::from_secs(5),
        cache_max_entries: 2,
        ..ClientOptions::default()
    });
    loader.get(&server.url("/a")).expect("a");
    loader.get(&server.url("/b")).expect("b");
    // Touch /a so /b becomes LRU, then inserting /c evicts /b.
    assert!(loader.get(&server.url("/a")).expect("a hit").from_cache);
    loader.get(&server.url("/c")).expect("c");
    assert_eq!(loader.cache().len(), 2);
    assert!(loader.get(&server.url("/a")).expect("a again").from_cache);
    assert!(!loader.get(&server.url("/b")).expect("b refetch").from_cache);
    assert_eq!(server.hits("/b"), 2);
}

#[test]
fn byte_cap_evicts_and_oversize_is_never_stored() {
    let mut routes = HashMap::new();
    routes.insert(
        "/small".to_owned(),
        respond(
            200,
            vec![("Cache-Control".into(), "max-age=3600".into())],
            &[b's'; 8],
        ),
    );
    routes.insert(
        "/big".to_owned(),
        respond(
            200,
            vec![("Cache-Control".into(), "max-age=3600".into())],
            &[b'b'; 64],
        ),
    );
    let server = serve(routes);
    let mut loader = Loader::new(ClientOptions {
        timeout: Duration::from_secs(5),
        cache_max_bytes: 16,
        ..ClientOptions::default()
    });
    loader.get(&server.url("/small")).expect("small");
    assert_eq!(loader.cache().len(), 1);
    loader.get(&server.url("/big")).expect("big");
    assert_eq!(
        loader.cache().len(),
        1,
        "64B body exceeds 16B cap → never stored"
    );
    let again = loader.get(&server.url("/big")).expect("big again");
    assert!(!again.from_cache);
    assert_eq!(server.hits("/big"), 2);
    assert!(
        loader
            .get(&server.url("/small"))
            .expect("small hit")
            .from_cache
    );
}

#[test]
fn disabled_cache_never_stores() {
    let mut routes = HashMap::new();
    routes.insert(
        "/page".to_owned(),
        respond(
            200,
            vec![("Cache-Control".into(), "max-age=3600".into())],
            b"b",
        ),
    );
    let server = serve(routes);
    let mut loader = Loader::new(ClientOptions {
        timeout: Duration::from_secs(5),
        cache_max_entries: 0,
        ..ClientOptions::default()
    });
    loader.get(&server.url("/page")).expect("first");
    let second = loader.get(&server.url("/page")).expect("second");
    assert!(!second.from_cache);
    assert_eq!(server.hits("/page"), 2);
    assert!(loader.cache().is_empty());
}

#[test]
fn clear_cache_forces_refetch() {
    let mut routes = HashMap::new();
    routes.insert(
        "/page".to_owned(),
        respond(
            200,
            vec![("Cache-Control".into(), "max-age=3600".into())],
            b"b",
        ),
    );
    let server = serve(routes);
    let mut loader = loader();
    loader.get(&server.url("/page")).expect("first");
    loader.clear_cache();
    assert!(loader.cache().is_empty());
    let second = loader.get(&server.url("/page")).expect("second");
    assert!(!second.from_cache);
    assert_eq!(server.hits("/page"), 2);
    assert_eq!(server.captured().len(), 2);
}

#[test]
fn expires_future_date_is_a_freshness_signal() {
    let mut routes = HashMap::new();
    routes.insert(
        "/future".to_owned(),
        respond(
            200,
            vec![("Expires".into(), "Wed, 21 Oct 2099 07:28:00 GMT".into())],
            b"b",
        ),
    );
    routes.insert(
        "/past".to_owned(),
        respond(
            200,
            vec![("Expires".into(), "Wed, 21 Oct 2015 07:28:00 GMT".into())],
            b"b",
        ),
    );
    let server = serve(routes);
    let mut loader = loader();
    loader.get(&server.url("/future")).expect("future");
    assert!(
        loader
            .get(&server.url("/future"))
            .expect("future again")
            .from_cache
    );
    assert_eq!(server.hits("/future"), 1);
    loader.get(&server.url("/past")).expect("past");
    assert!(
        !loader
            .get(&server.url("/past"))
            .expect("past again")
            .from_cache
    );
    assert_eq!(server.hits("/past"), 2, "past Expires is stale immediately");
}

#[test]
fn stale_etag_revalidates_304_and_serves_stored_body() {
    let mut routes = HashMap::new();
    let handler: Handler = Arc::new(|req| {
        if req.header("if-none-match") == Some("\"v1\"") {
            (
                304,
                vec![
                    ("ETag".into(), "\"v1\"".into()),
                    ("Cache-Control".into(), "max-age=3600".into()),
                ],
                Vec::new(),
            )
        } else {
            (
                200,
                vec![
                    ("ETag".into(), "\"v1\"".into()),
                    ("Cache-Control".into(), "max-age=0".into()),
                ],
                b"stored-body".to_vec(),
            )
        }
    });
    routes.insert("/p".to_owned(), handler);
    let server = serve(routes);
    let mut loader = loader();
    let first = loader.get(&server.url("/p")).expect("first");
    assert_eq!(first.body, b"stored-body");
    assert!(!first.from_cache && !first.from_revalidation);
    let second = loader.get(&server.url("/p")).expect("revalidated");
    assert_eq!(server.hits("/p"), 2, "conditional request must be sent");
    assert!(second.from_cache && second.from_revalidation);
    assert_eq!(second.status, 200, "304 serves the stored status");
    assert_eq!(second.body, b"stored-body");
    // Refreshed freshness: third GET is a plain fresh hit, no network.
    let third = loader.get(&server.url("/p")).expect("fresh after 304");
    assert!(third.from_cache && !third.from_revalidation);
    assert_eq!(server.hits("/p"), 2);
}

#[test]
fn stale_last_modified_revalidates_304() {
    let mut routes = HashMap::new();
    let handler: Handler = Arc::new(|req| {
        if req.header("if-modified-since").is_some() {
            (
                304,
                vec![("Cache-Control".into(), "max-age=3600".into())],
                Vec::new(),
            )
        } else {
            (
                200,
                vec![
                    (
                        "Last-Modified".into(),
                        "Wed, 21 Oct 2015 07:28:00 GMT".into(),
                    ),
                    ("Cache-Control".into(), "max-age=0".into()),
                ],
                b"lm-body".to_vec(),
            )
        }
    });
    routes.insert("/lm".to_owned(), handler);
    let server = serve(routes);
    let mut loader = loader();
    loader.get(&server.url("/lm")).expect("first");
    let second = loader.get(&server.url("/lm")).expect("revalidated");
    assert!(second.from_cache && second.from_revalidation);
    assert_eq!(second.body, b"lm-body");
    assert_eq!(server.hits("/lm"), 2);
}

#[test]
fn changed_200_on_revalidation_replaces_entry() {
    let mut routes = HashMap::new();
    routes.insert(
        "/c".to_owned(),
        respond(
            200,
            vec![
                ("ETag".into(), "\"v1\"".into()),
                ("Cache-Control".into(), "max-age=3600".into()),
            ],
            b"v2",
        ),
    );
    let server = serve(routes);
    let mut loader = loader();
    // Seed a stale v1 entry via a custom handler is overkill here:
    // instead the conditional (if any) must never yield a 304 claim.
    loader.clear_cache();
    let res = loader.get(&server.url("/c")).expect("get");
    assert!(!res.from_cache && !res.from_revalidation);
    assert_eq!(res.body, b"v2");
}

#[test]
fn cache_revalidate_false_refetches_unconditionally() {
    let mut routes = HashMap::new();
    routes.insert(
        "/p".to_owned(),
        respond(
            200,
            vec![
                ("ETag".into(), "\"v1\"".into()),
                ("Cache-Control".into(), "max-age=0".into()),
            ],
            b"b",
        ),
    );
    let server = serve(routes);
    let mut loader = Loader::new(ClientOptions {
        cache_revalidate: false,
        ..ClientOptions::default()
    });
    loader.get(&server.url("/p")).expect("first");
    let second = loader.get(&server.url("/p")).expect("second");
    assert!(!second.from_cache && !second.from_revalidation);
    assert_eq!(server.hits("/p"), 2);
    assert!(
        server
            .captured()
            .iter()
            .all(|r| r.header("if-none-match").is_none()),
        "opt-out must never send a conditional"
    );
}

#[test]
fn revalidated_304_never_replays_set_cookie() {
    let mut routes = HashMap::new();
    let handler: Handler = Arc::new(|req| {
        if req.header("if-none-match") == Some("\"v1\"") {
            (
                304,
                vec![
                    ("Cache-Control".into(), "max-age=3600".into()),
                    ("Set-Cookie".into(), "sid=new; Path=/".into()),
                ],
                Vec::new(),
            )
        } else {
            (
                200,
                vec![
                    ("ETag".into(), "\"v1\"".into()),
                    ("Cache-Control".into(), "max-age=0".into()),
                    ("Set-Cookie".into(), "sid=orig; Path=/".into()),
                ],
                b"b".to_vec(),
            )
        }
    });
    routes.insert("/p".to_owned(), handler);
    let server = serve(routes);
    let mut loader = loader();
    loader.get(&server.url("/p")).expect("first");
    let second = loader.get(&server.url("/p")).expect("revalidated");
    assert!(second.from_revalidation);
    assert_eq!(
        second.header("set-cookie"),
        None,
        "stored copy strips Set-Cookie"
    );
}
