//! `headless-render` — offscreen RGBA output, no window (W-0027).
//!
//! Uses [`feather_webview::HeadlessWebView`] (API-SPEC §7): `Send`, no host
//! window — the CI/server rendering path (ENGINE-BOUNDARY E8).

#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

use feather_webview::HeadlessWebView;

fn main() {
    let mut headless = HeadlessWebView::new((800, 600));
    let html = std::env::args().nth(1).unwrap_or_else(|| {
        "<!doctype html><title>Headless</title><h1>Headless render</h1>".to_owned()
    });
    let (width, height, rgba) = headless
        .load_and_render(&html)
        .expect("headless-render: render");
    println!(
        "headless-render: {}x{} RGBA ({} bytes), first px = {:02x?}",
        width,
        height,
        rgba.len(),
        &rgba[..rgba.len().min(4)]
    );
}
