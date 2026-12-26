#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
//! Integration tests for `feather-net` against a local fixture server.
//!
//! The fixture is a tiny `TcpListener` HTTP server on 127.0.0.1 with an
//! OS-assigned port: no external network, no TLS (TLS verification is
//! exercised by the cert-block unit path in lib.rs and by CI against
//! real hosts only in the nights; here we prove HTTP semantics).

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use feather_net::{ClientOptions, Error, Loader, ThirdPartyCookies};

/// One request captured by the fixture server.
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

/// Response script for one path: (status, headers, body).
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

    fn captured(&self) -> Vec<CapturedRequest> {
        self.requests.lock().expect("lock").clone()
    }

    fn hits(&self, path: &str) -> usize {
        self.hits
            .get(path)
            .expect("known path")
            .load(Ordering::SeqCst)
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        301 => "Moved Permanently",
        302 => "Found",
        303 => "See Other",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        404 => "Not Found",
        500 => "Internal Server Error",
        _ => "Status",
    }
}

/// Spawn a fixture server serving `routes` (path → handler). Every
/// connection is handled on its own thread; the listener lives for the
/// test process (leaked thread — acceptable for a test fixture).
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
                let method = first_parts.next().unwrap_or("").to_owned();
                let raw_path = first_parts.next().unwrap_or("").to_owned();
                // Proxies send absolute-form (`GET http://host/path`); normalize
                // to origin-form so routes/hits key on the path (C6 tunnel test).
                let path = if let Some(rest) = raw_path
                    .strip_prefix("http://")
                    .or_else(|| raw_path.strip_prefix("https://"))
                {
                    match rest.find('/') {
                        Some(idx) => rest[idx..].to_owned(),
                        None => "/".to_owned(),
                    }
                } else {
                    raw_path
                };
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
    let headers = Arc::new(headers);
    let body = body.to_vec();
    Arc::new(move |_| (status, (*headers).clone(), body.clone()))
}

#[test]
fn plain_get_returns_status_body_and_headers() {
    let mut routes = HashMap::new();
    routes.insert(
        "/hello".to_owned(),
        respond(
            200,
            vec![
                ("Content-Type".into(), "text/html; charset=utf-8".into()),
                ("X-Fixture".into(), "yes".into()),
            ],
            b"<title>Hi</title>",
        ),
    );
    let server = serve(routes);
    let mut loader = Loader::new(ClientOptions {
        timeout: Duration::from_secs(5),
        ..ClientOptions::default()
    });
    let res = loader.get(&server.url("/hello")).expect("get");
    assert_eq!(res.status, 200);
    assert_eq!(res.body, b"<title>Hi</title>");
    assert_eq!(
        res.content_type.as_deref(),
        Some("text/html; charset=utf-8")
    );
    assert_eq!(res.header("x-fixture"), Some("yes"));
    assert_eq!(res.final_url, server.url("/hello"));
    assert_eq!(server.hits("/hello"), 1);
}

#[test]
fn missing_page_is_a_response_not_a_transport_error() {
    let server = serve(HashMap::new());
    let mut loader = Loader::new_default();
    let res = loader.get(&server.url("/nope")).expect("404 is a response");
    assert_eq!(res.status, 404);
}

#[test]
fn redirect_chain_followed_with_relative_locations() {
    let mut routes = HashMap::new();
    routes.insert(
        "/a".to_owned(),
        respond(302, vec![("Location".into(), "/b".into())], b""),
    );
    routes.insert(
        "/b".to_owned(),
        respond(301, vec![("Location".into(), "c".into())], b""),
    );
    routes.insert(
        "/c".to_owned(),
        respond(
            200,
            vec![("Content-Type".into(), "text/html".into())],
            b"landed",
        ),
    );
    let server = serve(routes);
    let mut loader = Loader::new_default();
    let res = loader.get(&server.url("/a")).expect("get");
    assert_eq!(res.status, 200);
    assert_eq!(res.body, b"landed");
    assert_eq!(res.final_url, server.url("/c"));
    assert_eq!(server.captured().len(), 3);
}

#[test]
fn redirect_loop_is_detected() {
    let mut routes = HashMap::new();
    routes.insert(
        "/x".to_owned(),
        respond(302, vec![("Location".into(), "/y".into())], b""),
    );
    routes.insert(
        "/y".to_owned(),
        respond(302, vec![("Location".into(), "/x".into())], b""),
    );
    let server = serve(routes);
    let mut loader = Loader::new_default();
    let err = loader.get(&server.url("/x")).expect_err("loop must fail");
    assert!(
        matches!(err, Error::RedirectLoop(ref at) if at.ends_with("/x")),
        "expected RedirectLoop(..x), got {err:?}"
    );
}

#[test]
fn too_many_redirects_errors_at_cap() {
    let mut routes = HashMap::new();
    for i in 0..30 {
        let next = format!("/r{}", i + 1);
        routes.insert(
            format!("/r{i}"),
            respond(302, vec![("Location".into(), next)], b""),
        );
    }
    routes.insert("/r30".to_owned(), respond(200, Vec::new(), b"end"));
    let server = serve(routes);
    let mut loader = Loader::new_default();
    let err = loader.get(&server.url("/r0")).expect_err("cap must fail");
    assert!(matches!(err, Error::TooManyRedirects), "got {err:?}");
    // 20 redirects followed, 21st refused: requests = initial + 20.
    assert_eq!(server.captured().len(), 21);
}

#[test]
fn cookies_set_on_redirect_are_sent_to_next_hop_and_persist() {
    let mut routes = HashMap::new();
    routes.insert(
        "/login".to_owned(),
        respond(
            302,
            vec![
                ("Location".into(), "/home".into()),
                ("Set-Cookie".into(), "sid=abc123; Path=/".into()),
            ],
            b"",
        ),
    );
    routes.insert("/home".to_owned(), respond(200, Vec::new(), b"home"));
    routes.insert("/again".to_owned(), respond(200, Vec::new(), b"again"));
    let server = serve(routes);
    let mut loader = Loader::new_default();

    loader.get(&server.url("/login")).expect("login");
    let sent = server.captured();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0].header("cookie"), None);
    assert_eq!(sent[1].header("cookie"), Some("sid=abc123"));

    loader.get(&server.url("/again")).expect("again");
    let sent = server.captured();
    assert_eq!(sent[2].header("cookie"), Some("sid=abc123"));
}

#[test]
fn body_cap_is_enforced() {
    let mut routes = HashMap::new();
    routes.insert(
        "/big".to_owned(),
        respond(200, Vec::new(), &vec![b'x'; 4096]),
    );
    let server = serve(routes);
    let mut loader = Loader::new(ClientOptions {
        max_body_bytes: 1024,
        ..ClientOptions::default()
    });
    let err = loader.get(&server.url("/big")).expect_err("cap must fail");
    assert!(matches!(err, Error::BodyTooLarge(1024)), "got {err:?}");
}

#[test]
fn user_agent_override_reaches_server() {
    let mut routes = HashMap::new();
    routes.insert("/ua".to_owned(), respond(200, Vec::new(), b"ok"));
    let server = serve(routes);
    let mut loader = Loader::new(ClientOptions {
        user_agent: Some("FeatherTest/9.9".into()),
        ..ClientOptions::default()
    });
    loader.get(&server.url("/ua")).expect("get");
    assert_eq!(
        server.captured()[0].header("user-agent"),
        Some("FeatherTest/9.9")
    );
}

#[test]
fn f3_blocked_third_party_subresource_gets_no_cookie_and_stores_none() {
    // Fixture lives on 127.0.0.1; claim a cross-site top host so the
    // request itself is the third-party hop (F3, SECURITY §6).
    let mut routes = HashMap::new();
    routes.insert(
        "/set".to_owned(),
        respond(
            200,
            vec![("Set-Cookie".into(), "track=1; Path=/".into())],
            b"set",
        ),
    );
    routes.insert("/echo".to_owned(), respond(200, Vec::new(), b"echo"));
    let server = serve(routes);
    // Default policy: blocked.
    let mut loader = Loader::new_default();
    let top = "http://example.test/";
    loader
        .get_for_top_site(&server.url("/set"), top, &[])
        .expect("get set");
    // Stored nothing from the blocked hop.
    assert!(loader.jar().is_empty());
    let sent = server.captured();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].header("cookie"), None);

    // Pre-seed a first-party cookie, then confirm the blocked hop
    // still sends nothing and cannot delete it.
    loader.jar_mut().set_from_headers(
        &[("set-cookie".into(), "seed=1; Path=/".into())],
        &feather_net::parse_http_url(&server.url("/echo")).expect("url"),
    );
    assert_eq!(loader.jar().len(), 1);
    loader
        .get_for_top_site(&server.url("/echo"), top, &[])
        .expect("get echo");
    let sent = server.captured();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[1].header("cookie"), None);
}

#[test]
fn f3_allowed_third_party_subresource_stores_and_sends() {
    let mut routes = HashMap::new();
    routes.insert(
        "/set".to_owned(),
        respond(
            200,
            vec![("Set-Cookie".into(), "track=1; Path=/".into())],
            b"set",
        ),
    );
    routes.insert("/echo".to_owned(), respond(200, Vec::new(), b"echo"));
    let server = serve(routes);
    let mut loader = Loader::new(ClientOptions {
        third_party_cookies: ThirdPartyCookies::Allow,
        ..ClientOptions::default()
    });
    let top = "http://example.test/";
    loader
        .get_for_top_site(&server.url("/set"), top, &[])
        .expect("get set");
    assert_eq!(loader.jar().len(), 1);
    loader
        .get_for_top_site(&server.url("/echo"), top, &[])
        .expect("get echo");
    let sent = server.captured();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[1].header("cookie"), Some("track=1"));
}

#[test]
fn f3_same_site_top_cookie_flows_normally_under_block() {
    // Same host as top-site: default Block policy must not disturb
    // first-party storage/sending (the common case is untouched).
    let mut routes = HashMap::new();
    routes.insert(
        "/set".to_owned(),
        respond(
            200,
            vec![("Set-Cookie".into(), "sid=abc; Path=/".into())],
            b"set",
        ),
    );
    routes.insert("/echo".to_owned(), respond(200, Vec::new(), b"echo"));
    let server = serve(routes);
    let mut loader = Loader::new_default();
    let top = server.url("/");
    loader
        .get_for_top_site(&server.url("/set"), &top, &[])
        .expect("get set");
    loader
        .get_for_top_site(&server.url("/echo"), &top, &[])
        .expect("get echo");
    let sent = server.captured();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[1].header("cookie"), Some("sid=abc"));
}

// --- C6 proxy leg -----------------------------------------------------
// A minimal HTTP CONNECT tunnel fixture: ureq opens a TCP connection
// to the proxy, sends `CONNECT host:port HTTP/1.1`, then speaks plain
// HTTP over the tunnel. The fixture accepts the CONNECT, replies
// `200 Connection Established`, and pipes bytes both ways between
// the client stream and a plain origin fixture.

#[test]
fn c6_parse_proxy_accepts_http_and_redacts_credentials() {
    let proxy = feather_net::parse_proxy("http://user:secret@127.0.0.1:8080").expect("parse proxy");
    assert_eq!(proxy.host(), "127.0.0.1");
    assert_eq!(proxy.port(), 8080);
    assert_eq!(
        feather_net::redacted_proxy_uri("http://user:secret@127.0.0.1:8080").as_deref(),
        Some("http://127.0.0.1:8080")
    );
}

#[test]
fn c6_parse_proxy_rejects_invalid_and_non_http() {
    assert!(matches!(
        feather_net::parse_proxy(""),
        Err(Error::InvalidProxy)
    ));
    assert!(matches!(
        feather_net::parse_proxy("ftp://127.0.0.1:21"),
        Err(Error::InvalidProxy)
    ));
    let socks = feather_net::parse_proxy("socks5://127.0.0.1:1080").expect("socks5 proxy");
    assert_eq!(socks.port(), 1080);
    assert_eq!(feather_net::redacted_proxy_uri("not a uri"), None);
}

#[test]
fn c6_http_proxy_connect_tunnels_to_origin() {
    use std::io::{Read as IoRead, Write as IoWrite};
    // Origin fixture (plain HTTP target).
    let mut routes = HashMap::new();
    routes.insert("/hello".to_owned(), respond(200, Vec::new(), b"via proxy"));
    let origin = serve(routes);

    // CONNECT proxy fixture fronting the origin.
    let origin_addr = origin
        .base_url
        .strip_prefix("http://")
        .expect("origin addr")
        .to_owned();
    let proxy_listener = TcpListener::bind("127.0.0.1:0").expect("bind proxy");
    let proxy_port = proxy_listener.local_addr().expect("proxy addr").port();
    let connect_lines: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let seen_connect = Arc::clone(&connect_lines);
    thread::spawn(move || {
        for stream in proxy_listener.incoming() {
            let Ok(mut client) = stream else { continue };
            let _ = client.set_read_timeout(Some(Duration::from_secs(5)));
            let origin_addr = origin_addr.clone();
            let seen_connect = Arc::clone(&seen_connect);
            thread::spawn(move || {
                // Read until the full header block arrives. A single
                // read() may return a partial head under load; treating
                // it as complete truncates the absolute-form path and
                // the origin 404s. Bytes after `\r\n\r\n` (e.g. a
                // pipelined tunneled request) belong to the upstream.
                let mut buf = vec![0u8; 8192];
                let mut n = 0usize;
                let head_end = loop {
                    match client.read(&mut buf[n..]) {
                        Ok(0) | Err(_) => break n,
                        Ok(k) => {
                            n += k;
                            if let Some(p) = buf[..n].windows(4).position(|w| w == b"\r\n\r\n") {
                                break p + 4;
                            }
                            if n >= buf.len() {
                                break n;
                            }
                        }
                    }
                };
                if n == 0 {
                    return;
                }
                let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
                let first = head.lines().next().unwrap_or("").to_owned();
                seen_connect.lock().expect("lock").push(first.clone());
                let pipelined = buf[head_end..n].to_vec();
                // ureq sends plain-http proxy requests in absolute-form
                // (`GET http://host/path HTTP/1.1`) without CONNECT.
                // Handle both: CONNECT -> tunnel; absolute GET -> rewrite
                // to origin-form and forward to the origin fixture.
                let is_connect = first.starts_with("CONNECT ");
                let rewritten: Vec<u8> = if is_connect {
                    Vec::new()
                } else if let Some(rest) = first
                    .split_whitespace()
                    .nth(1)
                    .and_then(|u| u.strip_prefix("http://"))
                {
                    let path = match rest.find('/') {
                        Some(idx) => &rest[idx..],
                        None => "/",
                    };
                    let version = first.split_whitespace().nth(2).unwrap_or("HTTP/1.1");
                    format!(
                        "GET {path} {version}\r\n{}\r\n\r\n",
                        &head[head.find('\n').map(|i| i + 1).unwrap_or(head.len())..]
                            .trim_end_matches(['\r', '\n'])
                    )
                    .into_bytes()
                } else {
                    Vec::new()
                };
                let mut upstream = match std::net::TcpStream::connect(&origin_addr) {
                    Ok(s) => s,
                    Err(_) => return,
                };
                let _ = upstream.set_read_timeout(Some(Duration::from_secs(5)));
                if !rewritten.is_empty() {
                    let _ = upstream.write_all(&rewritten);
                    let _ = upstream.flush();
                }
                if !pipelined.is_empty() {
                    let _ = upstream.write_all(&pipelined);
                    let _ = upstream.flush();
                }
                if is_connect
                    && client
                        .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                        .is_err()
                {
                    return;
                }
                let _ = client.flush();
                // Pipe both directions until both sides close. Each
                // direction has its own thread + clone, and each
                // shutdowns its write half when its read side ends so
                // the peer sees EOF, never a premature close mid-read.
                let mut client_read = match client.try_clone() {
                    Ok(s) => s,
                    Err(_) => return,
                };
                let mut upstream_write = match upstream.try_clone() {
                    Ok(s) => s,
                    Err(_) => return,
                };
                let mut upstream_read = match upstream.try_clone() {
                    Ok(s) => s,
                    Err(_) => return,
                };
                let mut client_write = match client.try_clone() {
                    Ok(s) => s,
                    Err(_) => return,
                };
                let client_to_upstream = thread::spawn(move || {
                    let mut b = [0u8; 8192];
                    loop {
                        match client_read.read(&mut b) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                if upstream_write.write_all(&b[..n]).is_err() {
                                    break;
                                }
                            }
                        }
                    }
                    let _ = upstream_write.shutdown(std::net::Shutdown::Write);
                });
                let upstream_to_client = thread::spawn(move || {
                    let mut b = [0u8; 8192];
                    loop {
                        match upstream_read.read(&mut b) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                if client_write.write_all(&b[..n]).is_err() {
                                    break;
                                }
                            }
                        }
                    }
                    let _ = client_write.shutdown(std::net::Shutdown::Write);
                });
                let _ = upstream_to_client.join();
                let _ = client_to_upstream.join();
            });
        }
    });

    let mut loader = Loader::new(ClientOptions {
        timeout: Duration::from_secs(5),
        proxy: Some(format!("http://127.0.0.1:{proxy_port}")),
        ..ClientOptions::default()
    });
    let res = loader
        .get(&origin.url("/hello"))
        .expect("proxied get succeeds");
    assert_eq!(res.status, 200);
    assert_eq!(res.body, b"via proxy");
    let connects = connect_lines.lock().expect("lock").clone();
    assert_eq!(
        connects.len(),
        1,
        "exactly one proxied request: {connects:?}"
    );
    assert!(
        connects[0].starts_with("CONNECT ") || connects[0].starts_with("GET http://"),
        "proxied request line: {}",
        connects[0]
    );
    assert_eq!(origin.hits("/hello"), 1);
}
