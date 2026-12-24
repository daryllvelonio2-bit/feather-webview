#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
//! Shell E2E smoke tests (`browser/tests/`, TEST-STRATEGY §2).
//!
//! These drive the shell only through the `feather-webview` public API
//! (ENGINE-BOUNDARY E3). The full tab/address/history E2E suite lands
//! with the P3 shell / M2 Android consumer.

use feather_webview::WebViewBuilder;

#[test]
fn shell_smoke_uses_public_api_only() {
    let mut webview = WebViewBuilder::new().build().expect("build");
    webview.load_html("<h1>Shell</h1>", None).expect("load");
    let (w, h, rgba) = webview.render_offscreen();
    assert!(w > 0 && h > 0);
    assert_eq!(rgba.len(), (w as usize) * (h as usize) * 4);
    assert!(!webview.can_go_back());
}
