//! `static-viewer` — static-only build path (W-0027).
//!
//! Demonstrates the `--no-default-features` minimal engine: no JS, no
//! network — parse/paint only. Build (in CI, never locally — AGENTS §2.2):
//! `cargo build -p feather-webview --no-default-features`.

#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

use feather_webview::{WebViewBuilder, WebViewEvent};

fn main() {
    let mut webview = WebViewBuilder {
        javascript_enabled: false,
        on_event: Some(Box::new(|event: WebViewEvent| {
            if let WebViewEvent::FinishedLoading { url } = event {
                println!("static-viewer: loaded {url} (js disabled)");
            }
        })),
        ..WebViewBuilder::new()
    }
    .build()
    .expect("static-viewer: build webview");
    webview
        .load_html("<h1>Static</h1><p>No scripts ran.</p>", None)
        .expect("static-viewer: load html");
    // JS is disabled in the static build path: eval must fail cleanly.
    match webview.eval("1 + 1") {
        Ok(_) => println!("static-viewer: unexpected JS success"),
        Err(err) => println!("static-viewer: eval correctly rejected: {err}"),
    }
    let (width, height, rgba) = webview.render_offscreen();
    println!(
        "static-viewer: {}x{} ({} RGBA bytes)",
        width,
        height,
        rgba.len()
    );
}
