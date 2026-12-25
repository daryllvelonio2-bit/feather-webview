#![cfg(feature = "net")]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
//! Integration tests for the P2 networking leg: `WebView::load_url`
//! over http against a local `TcpListener` fixture (no external
//! network), covering fetched HTML, linked stylesheets, `<img>`
//! subresources, redirect final-URL handling, and error surfacing.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use feather_webview::{ThirdPartyCookiePolicy, WebViewBuilder, WebViewEvent};

#[derive(Debug, Clone)]
#[allow(dead_code)]
struct CapturedRequest {
    method: String,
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
}

impl Fixture {
    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base_url)
    }

    fn captured(&self) -> Vec<CapturedRequest> {
        self.requests.lock().expect("lock").clone()
    }

    fn paths(&self) -> Vec<String> {
        self.captured().iter().map(|r| r.path.clone()).collect()
    }
}

fn serve(routes: HashMap<String, Handler>) -> Fixture {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind fixture");
    let port = listener.local_addr().expect("local addr").port();
    let requests: Arc<Mutex<Vec<CapturedRequest>>> = Arc::new(Mutex::new(Vec::new()));
    let routes = Arc::new(routes);
    let seen = Arc::clone(&requests);
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = match stream {
                Ok(s) => s,
                Err(_) => continue,
            };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let routes = Arc::clone(&routes);
            let seen = Arc::clone(&seen);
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
                let method = first_parts.next().unwrap_or("").to_owned();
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
                    method,
                    path: path.clone(),
                    headers,
                };
                seen.lock().expect("lock").push(captured.clone());
                let (status, resp_headers, body) = match routes.get(&path) {
                    Some(handler) => handler(&captured),
                    None => (404, Vec::new(), b"not found".to_vec()),
                };
                let reason = match status {
                    200 => "OK",
                    302 => "Found",
                    404 => "Not Found",
                    _ => "Status",
                };
                let mut out = format!("HTTP/1.1 {status} {reason}\r\n");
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
    }
}

fn respond(status: u16, headers: Vec<(String, String)>, body: &[u8]) -> Handler {
    let headers = Arc::new(headers);
    let body = body.to_vec();
    Arc::new(move |_| (status, (*headers).clone(), body.clone()))
}

/// Base64 for the shared 2x2 PNG fixture (red|blue rows, see lib tests).
const PNG_B64: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAIAAAD91JpzAAAAEElEQVR4nGP4zwAE/xkgFAAb8gP91pbyKwAAAABJRU5ErkJggg==";

fn png_bytes() -> Vec<u8> {
    // Minimal decoder for the fixture constant (kept local so tests do
    // not depend on feather-webview internals).
    fn val(b: u8) -> Option<u32> {
        match b {
            b'A'..=b'Z' => Some((b - b'A') as u32),
            b'a'..=b'z' => Some((b - b'a' + 26) as u32),
            b'0'..=b'9' => Some((b - b'0' + 52) as u32),
            b'+' => Some(62),
            b'/' => Some(63),
            b'=' => None,
            _ => None,
        }
    }
    let mut out = Vec::new();
    let mut buf: u32 = 0;
    let mut bits: u32 = 0;
    for b in PNG_B64.bytes() {
        if b == b'=' {
            break;
        }
        let v = val(b).expect("b64 alphabet");
        buf = (buf << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    out
}

#[test]
fn load_url_fetches_html_and_sets_title_and_url() {
    let mut routes = HashMap::new();
    routes.insert(
        "/page".to_owned(),
        respond(
            200,
            vec![("Content-Type".into(), "text/html; charset=utf-8".into())],
            b"<title>Net Page</title><p>hello</p>",
        ),
    );
    let server = serve(routes);
    let mut webview = WebViewBuilder::new().build().expect("build");
    let url = server.url("/page");
    webview.load_url(&url).expect("load");
    assert_eq!(webview.title(), Some("Net Page"));
    assert_eq!(webview.current_url(), Some(url.as_str()));
    assert_eq!(server.paths(), vec!["/page".to_owned()]);
}

#[test]
fn load_url_follows_redirect_and_reports_final_url() {
    let mut routes = HashMap::new();
    routes.insert(
        "/old".to_owned(),
        respond(302, vec![("Location".into(), "/new".into())], b""),
    );
    routes.insert(
        "/new".to_owned(),
        respond(200, Vec::new(), b"<title>Landed</title><p>x</p>"),
    );
    let server = serve(routes);
    let mut webview = WebViewBuilder::new().build().expect("build");
    webview.load_url(&server.url("/old")).expect("load");
    assert_eq!(webview.title(), Some("Landed"));
    assert_eq!(webview.current_url(), Some(server.url("/new").as_str()));
}

#[test]
fn load_url_fetches_linked_stylesheet_and_image_subresources() {
    let mut routes = HashMap::new();
    routes.insert(
        "/doc".to_owned(),
        respond(
            200,
            Vec::new(),
            b"<title>Sub</title><link rel=\"stylesheet\" href=\"style.css\"><img src=\"dot.png\" width=\"20\" height=\"20\">",
        ),
    );
    routes.insert(
        "/style.css".to_owned(),
        respond(200, Vec::new(), b"p { color: rgb(255,0,0); }"),
    );
    routes.insert(
        "/dot.png".to_owned(),
        respond(200, Vec::new(), &png_bytes()),
    );
    let server = serve(routes);

    let mut webview = WebViewBuilder::new().build().expect("build");
    webview.load_url(&server.url("/doc")).expect("load");
    assert_eq!(webview.title(), Some("Sub"));
    // Document + stylesheet + image, in that order.
    assert_eq!(
        server.paths(),
        vec![
            "/doc".to_owned(),
            "/style.css".to_owned(),
            "/dot.png".to_owned()
        ]
    );
    // The fetched PNG paints (red half) — proves the image landed in
    // the paint path, not just over the wire.
    let (vw, _vh, rgba) = webview.render_offscreen();
    let at = |x: usize, y: usize| rgba[(y * vw as usize + x) * 4] as i32;
    assert!(at(2, 10) > 200, "red half expected");
}

#[test]
fn load_url_redirect_loop_surfaces_net_error() {
    let mut routes = HashMap::new();
    routes.insert(
        "/loop".to_owned(),
        respond(302, vec![("Location".into(), "/loop".into())], b""),
    );
    let server = serve(routes);
    let mut webview = WebViewBuilder::new().build().expect("build");
    let err = webview
        .load_url(&server.url("/loop"))
        .expect_err("loop fails");
    assert!(matches!(err, feather_webview::Error::Net(_)), "got {err:?}");
}

#[test]
fn load_url_emits_response_started_with_status() {
    use std::sync::{Arc, Mutex};
    let seen: Arc<Mutex<Vec<(String, u16)>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    let mut routes = HashMap::new();
    routes.insert("/ev".to_owned(), respond(200, Vec::new(), b"<p>ev</p>"));
    let server = serve(routes);
    let mut webview = WebViewBuilder {
        on_event: Some(Box::new(move |event| {
            if let WebViewEvent::ResponseStarted { url, status, .. } = event {
                sink.lock().expect("lock").push((url, status));
            }
        })),
        ..WebViewBuilder::new()
    }
    .build()
    .expect("build");
    webview.load_url(&server.url("/ev")).expect("load");
    let seen = seen.lock().expect("lock");
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].1, 200);
    assert_eq!(seen[0].0, server.url("/ev"));
}

#[test]
fn load_url_unreachable_host_is_net_error_not_silent_success() {
    // Bind then drop a listener to get a closed port on 127.0.0.1.
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    drop(listener);
    let mut webview = WebViewBuilder::new().build().expect("build");
    let err = webview
        .load_url(&format!("http://127.0.0.1:{port}/"))
        .expect_err("closed port must fail");
    assert!(matches!(err, feather_webview::Error::Net(_)), "got {err:?}");
}

#[test]
fn load_url_cookies_round_trip_through_webview_loader() {
    let mut routes = HashMap::new();
    routes.insert(
        "/set".to_owned(),
        respond(
            200,
            vec![("Set-Cookie".into(), "tok=xyz; Path=/".into())],
            b"<p>set</p>",
        ),
    );
    routes.insert("/echo".to_owned(), respond(200, Vec::new(), b"<p>echo</p>"));
    let server = serve(routes);
    let mut webview = WebViewBuilder::new().build().expect("build");
    webview.load_url(&server.url("/set")).expect("set");
    webview.load_url(&server.url("/echo")).expect("echo");
    let sent = server.captured();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[1].header("cookie"), Some("tok=xyz"));
}

#[test]
fn f3_default_blocks_third_party_subresource_cookies_via_webview() {
    // End-to-end WebView surface: default blocked, host flip to
    // Allow is recorded, and same-site cookies still flow. The
    // cross-site *wire* denial is proven in feather-net's
    // `get_for_top_site` tests (http_server.rs); here the fixture
    // host is its own top-site, so document + stylesheet are
    // first-party and must keep working under the Block default.
    let mut routes = HashMap::new();
    routes.insert(
        "/page".to_owned(),
        respond(
            200,
            vec![("Set-Cookie".into(), "top=1; Path=/".into())],
            b"<link rel=stylesheet href=/sub.css><p>hi</p>",
        ),
    );
    routes.insert(
        "/sub.css".to_owned(),
        respond(
            200,
            vec![
                ("Content-Type".into(), "text/css".into()),
                ("Set-Cookie".into(), "sub=1; Path=/".into()),
            ],
            b"p{color:red}",
        ),
    );
    let server = serve(routes);
    let mut webview = WebViewBuilder::new().build().expect("build");
    assert_eq!(webview.third_party_cookies(), ThirdPartyCookiePolicy::Block);
    assert!(!webview.third_party_cookies().allows_cross_site());
    webview.load_url(&server.url("/page")).expect("load page");
    // First-party document + same-site stylesheet: both cookies flow.
    // (`/sub.css` is hit twice — the stylesheet fetch that *sets*
    // `sub=1` can only carry `top=1`; the later top-level load is
    // the one that proves `sub=1` was stored and sent.)
    webview.load_url(&server.url("/sub.css")).expect("load sub");
    let sent = server.captured();
    let sub_path: Vec<&CapturedRequest> = sent.iter().filter(|r| r.path == "/sub.css").collect();
    assert_eq!(sub_path.len(), 2, "stylesheet fetch + top-level load");
    let first_cookie = sub_path[0].header("cookie").unwrap_or("");
    assert!(
        first_cookie.contains("top=1"),
        "top cookie sent to stylesheet: {first_cookie:?}"
    );
    let cookie = sub_path[1].header("cookie").unwrap_or("");
    assert!(cookie.contains("top=1"), "top cookie sent: {cookie:?}");
    assert!(
        cookie.contains("sub=1"),
        "sub cookie stored+sent: {cookie:?}"
    );

    // Host flips policy at runtime; accessor reflects it.
    webview.set_third_party_cookies(ThirdPartyCookiePolicy::Allow);
    assert_eq!(webview.third_party_cookies(), ThirdPartyCookiePolicy::Allow);
    let opted = WebViewBuilder {
        third_party_cookies: Some(ThirdPartyCookiePolicy::Allow),
        ..WebViewBuilder::new()
    }
    .build()
    .expect("build opted");
    assert_eq!(opted.third_party_cookies(), ThirdPartyCookiePolicy::Allow);
    let defaulted = WebViewBuilder::new().build().expect("build default");
    assert_eq!(
        defaulted.third_party_cookies(),
        ThirdPartyCookiePolicy::Block
    );
}

#[test]
fn f4_https_only_upgrades_top_level_http_and_blocks_http_subresources() {
    // F4 leg (FR-C1, SECURITY §6): with https_only on, a top-level
    // http:// load is upgraded to https:// (visible in current_url)
    // and plaintext http subresources are never fetched — the
    // fixture server must see ZERO subresource hits. The fixture
    // speaks plain HTTP on loopback, so the upgraded https attempt
    // fails with a Net error (no TLS listener) — that failure is the
    // proof the wire never saw plaintext: no `/page` hit either.
    // With the flag off (default), the same URL loads over http and
    // its http stylesheet + image subresources DO arrive.
    let mut routes = HashMap::new();
    routes.insert(
        "/page".to_owned(),
        respond(
            200,
            Vec::new(),
            b"<title>F4 Page</title><link rel=stylesheet href=/style.css><img src=/dot.png width=20 height=20><p>x</p>",
        ),
    );
    routes.insert(
        "/style.css".to_owned(),
        respond(200, Vec::new(), b"p { color: rgb(255,0,0); }"),
    );
    routes.insert(
        "/dot.png".to_owned(),
        respond(200, Vec::new(), &png_bytes()),
    );
    let server = serve(routes);

    // Default off: http top-level + http subresources flow as before.
    let mut plain = WebViewBuilder::new().build().expect("build plain");
    assert!(!plain.https_only());
    plain
        .load_url(&format!(
            "http://{}/page",
            server.base_url.strip_prefix("http://").unwrap()
        ))
        .expect("http load");
    assert_eq!(plain.title(), Some("F4 Page"));
    assert_eq!(
        plain.current_url(),
        Some(format!("{}/page", server.base_url).as_str())
    );
    assert_eq!(
        server.paths(),
        vec![
            "/page".to_owned(),
            "/style.css".to_owned(),
            "/dot.png".to_owned()
        ]
    );

    // HTTPS-only on: the same http:// URL must NOT be fetched over
    // plaintext — the engine upgrades it to https://, which this
    // HTTP-only fixture cannot serve, so the load fails with Net
    // and the server sees no plaintext page/subresource hits.
    // (The engine DOES dial the port with a TLS ClientHello — the
    // fixture thread records that as one garbage-path "request";
    // that proves the upgrade reached the wire as TLS, not http.)
    let mut guarded = WebViewBuilder {
        https_only: true,
        ..WebViewBuilder::new()
    }
    .build()
    .expect("build guarded");
    assert!(guarded.https_only());
    let http_url = format!(
        "http://{}/page",
        server.base_url.strip_prefix("http://").unwrap()
    );
    let err = guarded
        .load_url(&http_url)
        .expect_err("upgraded https must fail here");
    assert!(matches!(err, feather_webview::Error::Net(_)), "got {err:?}");
    assert_eq!(
        guarded.current_url(),
        Some(
            format!(
                "https://{}/page",
                server.base_url.strip_prefix("http://").unwrap()
            )
            .as_str()
        ),
        "upgrade is visible in current_url"
    );
    let after = server.paths();
    // No plaintext fetch: none of the real HTTP paths was requested
    // again. Extra entries, if any, are the TLS ClientHello bytes
    // the fixture mis-parsed as a request line — proof the engine
    // dialed TLS, never plaintext http.
    for path in ["/page", "/style.css", "/dot.png"] {
        assert_eq!(
            after.iter().filter(|p| p.as_str() == path).count(),
            1,
            "https-only re-fetched plaintext {path}: {after:?}"
        );
    }
}

#[test]
fn f4_https_only_blocks_http_stylesheet_and_image_on_http_page() {
    // The subresource half of F4 in isolation: page loaded via
    // load_html against an http base with https_only on — the
    // absolute http stylesheet and image must never hit the wire,
    // while the same page with the flag off fetches both.
    let mut routes = HashMap::new();
    routes.insert(
        "/style.css".to_owned(),
        respond(200, Vec::new(), b"p { color: rgb(255,0,0); }"),
    );
    routes.insert(
        "/dot.png".to_owned(),
        respond(200, Vec::new(), &png_bytes()),
    );
    let server = serve(routes);
    let base = format!("{}/", server.base_url);
    let html = format!(
        "<link rel=stylesheet href={}/style.css><img src={}/dot.png width=20 height=20><p>x</p>",
        server.base_url, server.base_url
    );

    let mut guarded = WebViewBuilder {
        https_only: true,
        ..WebViewBuilder::new()
    }
    .build()
    .expect("build guarded");
    guarded.load_html(&html, Some(&base)).expect("load_html");
    assert!(
        server.paths().is_empty(),
        "https-only refused http subresources: {:?}",
        server.paths()
    );

    let mut plain = WebViewBuilder::new().build().expect("build plain");
    plain
        .load_html(&html, Some(&base))
        .expect("load_html plain");
    assert_eq!(
        server.paths(),
        vec!["/style.css".to_owned(), "/dot.png".to_owned()]
    );
}

#[test]
fn f4_runtime_toggle_and_builder_default() {
    // Host-only flag: default off, setter flips it, builder pins it.
    let mut webview = WebViewBuilder::new().build().expect("build");
    assert!(!webview.https_only());
    webview.set_https_only(true);
    assert!(webview.https_only());
    webview.set_https_only(false);
    assert!(!webview.https_only());
    let opted = WebViewBuilder {
        https_only: true,
        ..WebViewBuilder::new()
    }
    .build()
    .expect("build opted");
    assert!(opted.https_only());
}
