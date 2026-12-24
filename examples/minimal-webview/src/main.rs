//! `minimal-webview` — engine-API-only demo (W-0026, ENGINE-BOUNDARY §2).
//!
//! Proves the [`feather_webview`] engine works standalone, with no browser
//! shell: load a fixture via the public API, observe events, render
//! offscreen. This is the standalone-engine proof artifact.

#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

use feather_webview::{WebViewBuilder, WebViewEvent};

const FIXTURE: &str = "<!doctype html><title>Minimal</title><h1>Hello from Feather</h1><p>Engine standalone proof.</p>";

fn main() {
    let mut webview = WebViewBuilder {
        on_event: Some(Box::new(|event: WebViewEvent| match event {
            WebViewEvent::StartedLoading { url } => println!("event: started loading {url}"),
            WebViewEvent::FinishedLoading { url } => println!("event: finished loading {url}"),
            WebViewEvent::TitleChanged(title) => println!("event: title = {title}"),
            _ => {}
        })),
        ..WebViewBuilder::new()
    }
    .build()
    .expect("minimal-webview: build webview");
    webview
        .load_html(FIXTURE, Some("about:minimal"))
        .expect("minimal-webview: load html");
    let (width, height, rgba) = webview.render_offscreen();
    println!(
        "minimal-webview: rendered {}x{} ({} RGBA bytes)",
        width,
        height,
        rgba.len()
    );
}
