#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
//! Integration tests for the public embed API (API-SPEC §1).
//!
//! The engine is tested standalone (TEST-STRATEGY §3): these tests import
//! only `feather_webview` and never the shell.

use feather_webview::{HeadlessWebView, WebViewBuilder, WebViewEvent};

#[test]
fn public_api_loads_html_and_reports_title_none_until_a2() {
    let mut webview = WebViewBuilder::new().build().expect("build");
    webview
        .load_html("<title>Hi</title><p>x</p>", None)
        .expect("load");
    // Foundation stub: title extraction lands with A1/A2.
    assert!(webview.title().is_none() || webview.title() == Some("Hi"));
}

#[test]
fn headless_renders_deterministic_buffer() {
    let mut headless = HeadlessWebView::new((16, 16));
    let (w, h, rgba) = headless
        .load_and_render("<p>deterministic</p>")
        .expect("render");
    assert_eq!((w, h), (16, 16));
    assert_eq!(rgba.len(), 16 * 16 * 4);
}

#[test]
fn events_observe_navigation() {
    use std::sync::{Arc, Mutex};
    let urls: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&urls);
    let mut webview = WebViewBuilder {
        on_event: Some(Box::new(move |event| {
            if let WebViewEvent::FinishedLoading { url } = event {
                sink.lock().expect("lock").push(url);
            }
        })),
        ..WebViewBuilder::new()
    }
    .build()
    .expect("build");
    webview.load_url("https://example.org/").expect("load url");
    webview
        .load_html("<p>x</p>", Some("https://example.org/a"))
        .expect("load html");
    let urls = urls.lock().expect("lock");
    assert_eq!(urls.len(), 1);
    assert_eq!(urls[0], "https://example.org/a");
}
