#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
//! D5 find-in-page integration tests (FR-D3).
//!
//! Engine-public-API only (ENGINE-BOUNDARY E3): imports `feather_webview`
//! alone. Slice text via `document().text_content(node)` — no internals.
//! Trust no local-build evidence (AGENTS.md §2.2 — CI proves these).

use feather_webview::WebViewBuilder;

fn load(html: &str) -> feather_webview::WebView {
    let mut webview = WebViewBuilder::new().build().expect("build");
    webview.load_html(html, None).expect("load");
    webview
}

#[test]
fn d5_find_counts_case_insensitive_in_document_order() {
    let webview = load("<p>Hello hello HELLO</p><p>bye</p>");
    let matches = webview.find_matches("hello");
    assert_eq!(matches.len(), 3);
    for (m, want) in matches.iter().zip(["Hello", "hello", "HELLO"]) {
        let text = webview.document().text_content(m.node);
        assert_eq!(&text[m.start..m.end], want);
    }
    // Document order: first match is the earlier text node / offset.
    assert!(matches.windows(2).all(|w| w[0].start < w[1].start));
}

#[test]
fn d5_find_offsets_slice_the_matched_text() {
    let webview = load("<p>one two one two</p>");
    let matches = webview.find_matches("TWO");
    assert_eq!(matches.len(), 2);
    for m in &matches {
        let text = webview.document().text_content(m.node);
        assert_eq!(&text[m.start..m.end], "two");
    }
    let starts: Vec<usize> = matches.iter().map(|m| m.start).collect();
    assert_eq!(starts, vec![4, 12]);
}

#[test]
fn d5_find_empty_and_absent_queries_match_nothing() {
    let webview = load("<p>find me</p>");
    assert!(webview.find_matches("").is_empty());
    assert!(webview.find_matches("   ").is_empty());
    assert!(webview.find_matches("absent").is_empty());
}

#[test]
fn d5_find_skips_script_style_head_and_hidden() {
    let webview = load(
        "<title>needle</title><style>.x{color:red}/*needle*/</style>\
         <p>visible needle</p><script>var needle = 1;</script>\
         <p style=\"display:none\">hidden needle</p>",
    );
    let matches = webview.find_matches("needle");
    assert_eq!(matches.len(), 1, "matches: {matches:?}");
    let text = webview.document().text_content(matches[0].node);
    assert_eq!(&text[matches[0].start..matches[0].end], "needle");
}

#[test]
fn d5_find_overlapping_occurrences_do_not_double_count() {
    let webview = load("<p>aaaa</p>");
    // Non-overlapping stride: "aa" at 0 and 2, not prohibitively at 1.
    let matches = webview.find_matches("aa");
    assert_eq!(matches.len(), 2);
    assert_eq!(
        matches.iter().map(|m| (m.start, m.end)).collect::<Vec<_>>(),
        vec![(0, 2), (2, 4)]
    );
}

#[test]
fn d5_find_before_any_load_is_empty_not_panic() {
    let webview = WebViewBuilder::new().build().expect("build");
    assert!(webview.find_matches("anything").is_empty());
}
