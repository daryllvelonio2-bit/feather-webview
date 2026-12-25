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

#[test]
fn d5_find_selects_first_and_steps_with_wrap() {
    let mut webview = load("<p>one two one two one</p>");
    let results = webview.find("one");
    assert_eq!(results.total(), 3);
    assert_eq!(results.current, Some(0));
    assert_eq!(results.current_match(), results.matches.first());
    let text = webview
        .document()
        .text_content(results.current_match().unwrap().node);
    assert_eq!(
        &text[results.current_match().unwrap().start..results.current_match().unwrap().end],
        "one"
    );
    // Next steps forward, wrapping from the last match to the first.
    assert_eq!(webview.find_step(false).current, Some(1));
    assert_eq!(webview.find_step(false).current, Some(2));
    assert_eq!(webview.find_step(false).current, Some(0));
    // Previous steps backward, wrapping from the first to the last.
    assert_eq!(webview.find_step(true).current, Some(2));
    assert_eq!(webview.find_step(true).current, Some(1));
    // find_current reports the same selection without moving it.
    let current = webview.find_current();
    assert_eq!(current.current, Some(1));
    assert_eq!(current.total(), 3);
    assert_eq!(current.current_match(), Some(&current.matches[1]));
}

#[test]
fn d5_find_cursor_resets_on_load_and_clear() {
    let mut webview = load("<p>needle needle</p>");
    assert_eq!(webview.find("needle").current, Some(0));
    assert_eq!(webview.find_step(false).current, Some(1));
    webview.clear_find();
    let cleared = webview.find_current();
    assert!(cleared.matches.is_empty());
    assert_eq!(cleared.current, None);
    // Stepping with no stored search finds nothing (never panics).
    let stepped = webview.find_step(false);
    assert!(stepped.matches.is_empty());
    assert_eq!(stepped.current, None);
    // A new load drops any stored cursor (stale ids never survive).
    assert_eq!(webview.find("needle").current, Some(0));
    webview.load_html("<p>other text</p>", None).expect("load");
    let after_load = webview.find_current();
    assert!(after_load.matches.is_empty());
    assert_eq!(after_load.current, None);
    // Searching again on the new page starts at the first match.
    assert_eq!(webview.find("other").current, Some(0));
}

#[test]
fn d5_find_empty_absent_and_absent_after_step_match_nothing() {
    let mut webview = load("<p>find me</p>");
    for query in ["", "   ", "absent"] {
        let results = webview.find(query);
        assert!(results.matches.is_empty(), "query {query:?}");
        assert_eq!(results.current, None);
        assert_eq!(results.current_match(), None);
        assert_eq!(results.total(), 0);
    }
    // Stepping after an unproductive search still finds nothing.
    let stepped = webview.find_step(false);
    assert!(stepped.matches.is_empty());
    assert_eq!(stepped.current, None);
}

#[test]
fn d5_find_before_any_search_or_load_is_empty_not_panic() {
    let mut webview = WebViewBuilder::new().build().expect("build");
    let current = webview.find_current();
    assert!(current.matches.is_empty());
    assert_eq!(current.current, None);
    let stepped = webview.find_step(true);
    assert!(stepped.matches.is_empty());
    assert_eq!(stepped.current, None);
    webview.clear_find();
    assert_eq!(webview.find_current().current, None);
}

#[test]
fn d5_find_unicode_text_offsets_stay_byte_exact() {
    // Lane-12 speedup pin: the in-place scan must keep byte offsets
    // exact on multibyte text (ASCII folding only; a mid-char window
    // start never matches, and matched windows slice cleanly).
    let webview = load("<p>café CAFÉ café</p>");
    let matches = webview.find_matches("caf");
    assert_eq!(matches.len(), 3, "matches: {matches:?}");
    for m in &matches {
        assert_eq!(m.end - m.start, 3);
        let text = webview.document().text_content(m.node);
        assert!(text[m.start..m.end].eq_ignore_ascii_case("caf"));
    }
    // Untouched needle inside multibyte run: offsets are byte-based.
    let webview = load("<p>éé needle éé</p>");
    let matches = webview.find_matches("NEEDLE");
    assert_eq!(matches.len(), 1);
    let text = webview.document().text_content(matches[0].node);
    assert_eq!(&text[matches[0].start..matches[0].end], "needle");
    assert_eq!(matches[0].start, "éé ".len());
}

#[test]
fn d5_find_script_style_tags_skipped_case_insensitively() {
    // Tag skip is eq_ignore_ascii_case in place (no lowercase copy):
    // mixed-case <SCRIPT> must still be excluded.
    let webview = load("<p>visible needle</p><SCRIPT>var needle = 1;</SCRIPT>");
    let matches = webview.find_matches("needle");
    assert_eq!(matches.len(), 1, "matches: {matches:?}");
}

#[test]
fn d5_find_revalidates_after_dom_mutation_via_eval() {
    // JS can mutate the DOM after the search; find_current must clamp
    // a stranded index to the last live match, never point at a
    // vanished node (mirrors the G1 focus revalidation rule).
    let mut webview = load("<p>tick tick tick</p>");
    assert_eq!(webview.find("tick").current, Some(0));
    assert_eq!(webview.find_step(false).current, Some(1));
    assert_eq!(webview.find_step(false).current, Some(2));
    webview
        .eval("document.querySelector('p').textContent = 'tick';")
        .expect("eval");
    let current = webview.find_current();
    assert_eq!(current.total(), 1);
    assert_eq!(current.current, Some(0));
    let m = current.current_match().expect("live match");
    let text = webview.document().text_content(m.node);
    assert_eq!(&text[m.start..m.end], "tick");
    // Removing every match clears the selection on the next read.
    webview
        .eval("document.querySelector('p').textContent = 'gone';")
        .expect("eval");
    let gone = webview.find_current();
    assert!(gone.matches.is_empty());
    assert_eq!(gone.current, None);
}
