#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
//! G1 keyboard navigation / tab-order leg (ACCESSIBILITY §1).
//!
//! Engine seam only: sequential focus order (positive `tabindex`
//! first, then document order), autofocus on load, Tab/Shift-Tab
//! cursor with wrap-around, Esc-clear, and stale-focus revalidation.
//! No focus-ring pixels, no shell key handling, no manual keyboard
//! pass — G1 stays IN_PROGRESS (no PASS claim; criteria still
//! "TBD — write before PASS").

use feather_webview::{WebView, WebViewBuilder};

fn load(html: &str) -> WebView {
    let mut webview = WebViewBuilder::new().build().expect("build");
    webview.load_html(html, None).expect("load");
    webview
}

fn ids(webview: &WebView) -> Vec<String> {
    let doc = webview.document();
    webview
        .tab_order()
        .iter()
        .map(|&id| doc.get_attr(id, "id").unwrap_or("").to_owned())
        .collect()
}

fn focused_id(wv: &mut WebView, backward: bool) -> String {
    let id = wv.move_focus(backward).expect("move_focus");
    wv.document().get_attr(id, "id").unwrap_or("").to_owned()
}

#[test]
fn g1_tab_order_positive_tabindex_first_then_document_order() {
    let webview = load(
        "<a href=\"/a\" id=\"nat\">A</a><button tabindex=\"2\" id=\"two\">2</button>\
         <button tabindex=\"1\" id=\"one\">1</button><input id=\"in\">\
         <div tabindex=\"0\" id=\"zero\">Z</div>",
    );
    assert_eq!(ids(&webview), vec!["one", "two", "nat", "in", "zero"]);
    // focusable_nodes() is the same sequential order (G2/X5 seam).
    assert_eq!(webview.tab_order(), webview.focusable_nodes());
}

#[test]
fn g1_exclusions_disabled_programmatic_hidden_subtree_and_no_href() {
    let webview = load(
        "<style>.hide{display:none}</style>\
         <button disabled id=\"dis\">D</button>\
         <button tabindex=\"-1\" id=\"prog\">P</button>\
         <a id=\"nohref\">N</a>\
         <input type=\"hidden\" id=\"hid\">\
         <div class=\"hide\"><button id=\"hchild\">H</button></div>\
         <div tabindex=\"abc\" id=\"baddiv\">B</div>\
         <button id=\"ok\">OK</button>",
    );
    // Unparseable tabindex is ignored (no override): a div without a
    // valid tabindex is not natively focusable, so it stays out.
    assert_eq!(ids(&webview), vec!["ok"]);
}

#[test]
fn g1_invalid_tabindex_on_native_button_falls_back_to_native() {
    let webview = load("<button tabindex=\"abc\" id=\"badnative\">B</button>");
    assert_eq!(ids(&webview), vec!["badnative"]);
}

#[test]
fn g1_autofocus_takes_focus_on_load_first_in_document_order() {
    let webview = load(
        "<button id=\"first\">F</button><input autofocus id=\"auto\">\
         <button autofocus id=\"later\">L</button>",
    );
    let focused = webview.focused_node().expect("autofocus focused");
    assert_eq!(
        webview.document().get_attr(focused, "id"),
        Some("auto"),
        "first autofocus in document order wins"
    );
    // Without autofocus there is no initial focus (first stop unfocused).
    let plain = load("<button id=\"b\">B</button>");
    assert_eq!(plain.focused_node(), None);
}

#[test]
fn g1_move_focus_wraps_both_directions_and_starts_at_ends() {
    let mut webview =
        load("<button id=\"a\">A</button><button id=\"b\">B</button><button id=\"c\">C</button>");
    assert_eq!(focused_id(&mut webview, false), "a"); // Tab from none → first
    assert_eq!(focused_id(&mut webview, false), "b");
    assert_eq!(focused_id(&mut webview, true), "a"); // Shift-Tab back
    assert_eq!(focused_id(&mut webview, true), "c"); // wraps to last
    assert_eq!(focused_id(&mut webview, false), "a"); // wraps to first
    webview.clear_focus(); // Esc / blur path (ACCESSIBILITY §1)
    assert_eq!(webview.focused_node(), None);
    assert_eq!(focused_id(&mut webview, true), "c"); // Shift-Tab from none → last
}

#[test]
fn g1_empty_page_and_reload_reset_never_stale() {
    let mut webview = load("<p>no stops</p>");
    assert_eq!(webview.move_focus(false), None);
    assert_eq!(webview.focused_node(), None);
    webview
        .load_html("<button autofocus id=\"x\">X</button>", None)
        .expect("reload");
    assert!(webview.focused_node().is_some());
    // New document without autofocus: prior focus must not leak.
    webview
        .load_html("<button id=\"y\">Y</button>", None)
        .expect("reload2");
    assert_eq!(webview.focused_node(), None);
    assert_eq!(focused_id(&mut webview, false), "y");
    // close() clears focus too.
    webview.close();
    assert_eq!(webview.focused_node(), None);
}
