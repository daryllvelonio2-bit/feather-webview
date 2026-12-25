#![cfg(feature = "net")]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
//! Integration tests for the C5 downloads leg (FR-D4, WORKFLOW
//! W-0727): `Content-Disposition: attachment` responses become
//! recorded downloads (never rendered pages) when the host enables
//! `downloads_enabled`, with a sanitized suggested name and an
//! executable drive-by warning. Local `TcpListener` fixture only.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use feather_webview::{
    download_is_executable, sanitize_download_name, suggested_download_name, WebViewBuilder,
    WebViewEvent,
};

type Handler = Arc<dyn Fn() -> (u16, Vec<(String, String)>, Vec<u8>) + Send + Sync>;

fn serve(routes: HashMap<String, Handler>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind fixture");
    let port = listener.local_addr().expect("local addr").port();
    let routes = Arc::new(routes);
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = match stream {
                Ok(s) => s,
                Err(_) => continue,
            };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let routes = Arc::clone(&routes);
            thread::spawn(move || {
                let mut buf = vec![0u8; 8192];
                let n = match stream.read(&mut buf) {
                    Ok(n) => n,
                    Err(_) => return,
                };
                let text = String::from_utf8_lossy(&buf[..n]).into_owned();
                let path = text
                    .lines()
                    .next()
                    .unwrap_or("")
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or("")
                    .to_owned();
                let (status, headers, body) = match routes.get(&path) {
                    Some(handler) => handler(),
                    None => (404, Vec::new(), b"not found".to_vec()),
                };
                let mut out = format!("HTTP/1.1 {status} {}\r\n", reason(status));
                for (name, value) in &headers {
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
    format!("http://127.0.0.1:{port}")
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        302 => "Found",
        404 => "Not Found",
        _ => "Status",
    }
}

fn respond(status: u16, headers: Vec<(String, String)>, body: &[u8]) -> Handler {
    let headers = Arc::new(headers);
    let body = body.to_vec();
    Arc::new(move || (status, (*headers).clone(), body.clone()))
}

fn build_with_events() -> (feather_webview::WebView, Arc<Mutex<Vec<String>>>) {
    let seen: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    let webview = WebViewBuilder {
        downloads_enabled: true,
        on_event: Some(Box::new(move |event| {
            let label = match event {
                WebViewEvent::DownloadStarted { .. } => "download",
                WebViewEvent::ResponseStarted { .. } => "response",
                WebViewEvent::FinishedLoading { .. } => "finished",
                WebViewEvent::StartedLoading { .. } => "started",
                _ => "other",
            };
            sink.lock().expect("lock").push(label.to_owned());
        })),
        ..WebViewBuilder::new()
    }
    .build()
    .expect("build");
    (webview, seen)
}

#[test]
fn attachment_is_recorded_not_rendered() {
    let mut routes = HashMap::new();
    routes.insert(
        "/report".to_owned(),
        respond(
            200,
            vec![(
                "Content-Disposition".into(),
                "attachment; filename=\"report.pdf\"".into(),
            )],
            b"<title>Not A Page</title>binary-bytes",
        ),
    );
    let base = serve(routes);
    let (mut webview, seen) = build_with_events();
    webview.load_url(&format!("{base}/report")).expect("load");
    assert_eq!(webview.downloads().len(), 1);
    let download = &webview.downloads()[0];
    assert_eq!(download.suggested_name, "report.pdf");
    assert_eq!(download.status, 200);
    assert_eq!(download.size_bytes, Some(37));
    assert!(!download.executable_warning);
    // The attachment body must not become a rendered page.
    assert_eq!(webview.title(), None);
    assert_eq!(
        *seen.lock().expect("lock"),
        vec!["started", "response", "download", "finished"]
    );
}

#[test]
fn executable_attachment_carries_warning_and_sanitized_name() {
    let mut routes = HashMap::new();
    routes.insert(
        "/get".to_owned(),
        respond(
            200,
            vec![(
                "Content-Disposition".into(),
                "attachment; filename=\"../../evil.exe\"".into(),
            )],
            b"MZ-fake-binary",
        ),
    );
    let base = serve(routes);
    let (mut webview, _seen) = build_with_events();
    webview.load_url(&format!("{base}/get")).expect("load");
    assert_eq!(webview.downloads().len(), 1);
    let download = &webview.downloads()[0];
    // Path traversal in the suggested name is stripped (basename).
    assert_eq!(download.suggested_name, "evil.exe");
    assert!(download.executable_warning);
}

#[test]
fn attachment_without_filename_falls_back_to_url_segment() {
    let mut routes = HashMap::new();
    routes.insert(
        "/files/data%20dump.csv".to_owned(),
        respond(
            200,
            vec![("Content-Disposition".into(), "Attachment".into())],
            b"a,b,c",
        ),
    );
    let base = serve(routes);
    let (mut webview, _seen) = build_with_events();
    webview
        .load_url(&format!("{base}/files/data%20dump.csv"))
        .expect("load");
    assert_eq!(webview.downloads().len(), 1);
    assert_eq!(webview.downloads()[0].suggested_name, "data dump.csv");
    assert!(!webview.downloads()[0].executable_warning);
}

#[test]
fn inline_disposition_and_disabled_downloads_render_as_pages() {
    let mut routes = HashMap::new();
    routes.insert(
        "/inline".to_owned(),
        respond(
            200,
            vec![(
                "Content-Disposition".into(),
                "inline; filename=\"page.html\"".into(),
            )],
            b"<title>Inline Page</title><p>x</p>",
        ),
    );
    routes.insert(
        "/attach".to_owned(),
        respond(
            200,
            vec![("Content-Disposition".into(), "attachment".into())],
            b"<title>Attached Title</title><p>y</p>",
        ),
    );
    let base = serve(routes);
    // Enabled: inline renders, records nothing.
    let (mut webview, _seen) = build_with_events();
    webview.load_url(&format!("{base}/inline")).expect("load");
    assert_eq!(webview.title(), Some("Inline Page"));
    assert!(webview.downloads().is_empty());
    // Disabled (default): attachment renders as a page (P2 behavior).
    let mut plain = WebViewBuilder::new().build().expect("build plain");
    assert!(!plain.downloads_enabled());
    plain.load_url(&format!("{base}/attach")).expect("load");
    assert_eq!(plain.title(), Some("Attached Title"));
    assert!(plain.downloads().is_empty());
    // Runtime toggle enables later loads without a rebuild.
    plain.set_downloads_enabled(true);
    plain.load_url(&format!("{base}/attach")).expect("load");
    assert_eq!(plain.downloads().len(), 1);
    assert_eq!(plain.downloads()[0].suggested_name, "attach");
}

#[test]
fn sanitize_and_classify_download_names() {
    assert_eq!(sanitize_download_name("../../evil.exe"), "evil.exe");
    assert_eq!(sanitize_download_name("C:\\tmp\\setup.msi"), "setup.msi");
    assert_eq!(sanitize_download_name(""), "download");
    assert_eq!(sanitize_download_name("..."), "download");
    assert_eq!(sanitize_download_name("a<b>?.txt"), "a_b__.txt");
    assert!(download_is_executable("evil.EXE"));
    assert!(download_is_executable("setup.msi"));
    assert!(!download_is_executable("report.pdf"));
    assert!(!download_is_executable("no-extension"));
    assert_eq!(
        suggested_download_name(
            "http://127.0.0.1/file.txt",
            Some("attachment; filename=bare.docx"),
        ),
        "bare.docx"
    );
    assert_eq!(
        suggested_download_name("http://127.0.0.1/dir/", None),
        "download"
    );
}
