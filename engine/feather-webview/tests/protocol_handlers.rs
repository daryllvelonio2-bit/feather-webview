#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
//! E5 custom protocol handlers + resource interception integration
//! tests (FR-E5).
//!
//! Engine-public-API only (ENGINE-BOUNDARY E3): imports
//! `feather_webview` alone. Trust no local-build evidence
//! (AGENTS.md §2.2 — CI proves these).

use std::sync::{Arc, Mutex};

use feather_webview::{Error, WebViewBuilder};

#[test]
fn e5_top_level_custom_scheme_loads_handler_html() {
    let mut webview = WebViewBuilder::new().build().expect("build");
    webview
        .register_protocol_handler("app", |url| {
            assert_eq!(url, "app://page");
            Some(b"<title>App</title><p>served by host</p>".to_vec())
        })
        .expect("register");
    webview.load_url("app://page").expect("load");
    assert_eq!(webview.title(), Some("App"));
    assert_eq!(webview.current_url(), Some("app://page"));
    assert_eq!(webview.protocol_schemes(), vec!["app".to_string()]);
}

#[test]
fn e5_scheme_matching_is_case_insensitive_and_colon_tolerant() {
    let mut webview = WebViewBuilder::new().build().expect("build");
    webview
        .register_protocol_handler("APP:", |_| Some(b"<p>case works</p>".to_vec()))
        .expect("register");
    webview.load_url("App://Page").expect("load");
    assert_eq!(webview.current_url(), Some("App://Page"));
}

#[test]
fn e5_builtin_and_malformed_schemes_refused_and_never_dispatch() {
    let mut webview = WebViewBuilder::new().build().expect("build");
    for scheme in [
        "", " ", "http", "https", "file", "data", "about", "a/b", "a:b",
    ] {
        assert!(
            matches!(
                webview.register_protocol_handler(scheme, |_| Some(b"<p>x</p>".to_vec())),
                Err(Error::InvalidUrl(_))
            ),
            "scheme {scheme:?} must be refused"
        );
    }
    assert!(webview.protocol_schemes().is_empty());
    // A refused built-in registration leaves built-in handling intact:
    // about:blank still loads (no shadowing handler snuck in).
    webview.load_url("about:blank").expect("built-in load");
}

#[test]
fn e5_declined_bytes_fall_through_to_invalid_url() {
    let mut webview = WebViewBuilder::new().build().expect("build");
    webview
        .register_protocol_handler("app", |_| None)
        .expect("register");
    assert!(matches!(
        webview.load_url("app://page"),
        Err(Error::InvalidUrl(_))
    ));
}

#[test]
fn e5_unregister_restores_invalid_url_and_reports_presence() {
    let mut webview = WebViewBuilder::new().build().expect("build");
    webview
        .register_protocol_handler("app", |_| Some(b"<p>x</p>".to_vec()))
        .expect("register");
    assert!(webview.unregister_protocol_handler("APP:"));
    assert!(!webview.unregister_protocol_handler("app"));
    assert!(matches!(
        webview.load_url("app://page"),
        Err(Error::InvalidUrl(_))
    ));
}

#[test]
fn e5_reregistration_replaces_handler() {
    let mut webview = WebViewBuilder::new().build().expect("build");
    webview
        .register_protocol_handler("app", |_| Some(b"<title>Old</title>".to_vec()))
        .expect("register old");
    webview
        .register_protocol_handler("app", |_| Some(b"<title>New</title>".to_vec()))
        .expect("register new");
    webview.load_url("app://page").expect("load");
    assert_eq!(webview.title(), Some("New"));
}

#[test]
fn e5_stylesheet_subresource_served_by_handler() {
    let mut webview = WebViewBuilder::new().build().expect("build");
    // Red text proves the stylesheet bytes were fetched (and applied):
    // a missing sheet leaves the default color, not danger-red.
    webview
        .register_protocol_handler("app", |url| {
            if url == "app://style.css" {
                Some(b"p { color: rgb(255, 0, 0); }".to_vec())
            } else if url == "app://page" {
                Some(
                    b"<title>Sub</title><link rel=\"stylesheet\" href=\"app://style.css\"><p>styled</p>"
                        .to_vec(),
                )
            } else {
                None
            }
        })
        .expect("register");
    webview.load_url("app://page").expect("load");
    let doc = webview.document().clone_without_listeners();
    let mut found = false;
    fn walk(
        doc: &feather_dom::Document,
        id: feather_dom::NodeId,
        webview: &feather_webview::WebView,
        found: &mut bool,
    ) {
        if doc.tag_name(id) == "p" {
            *found = true;
            let (r, g, b) = webview
                .computed_style(id)
                .map(|s| (s.color.r, s.color.g, s.color.b))
                .unwrap_or((0, 0, 0));
            assert_eq!(
                (r, g, b),
                (255, 0, 0),
                "stylesheet from custom scheme must apply"
            );
        }
        for &child in doc.children_of(id) {
            walk(doc, child, webview, found);
        }
    }
    walk(&doc, doc.document_node(), &webview, &mut found);
    assert!(found, "paragraph must exist");
}

#[test]
fn e5_subresource_declined_degrades_without_panic_and_load_finishes() {
    let mut webview = WebViewBuilder::new().build().expect("build");
    webview
        .register_protocol_handler("app", |url| {
            if url == "app://page" {
                Some(
                    b"<title>Decline</title><link rel=\"stylesheet\" href=\"app://missing.css\"><p>ok</p>"
                        .to_vec(),
                )
            } else {
                None // stylesheet declined -> degraded to no sheet
            }
        })
        .expect("register");
    webview.load_url("app://page").expect("load still finishes");
    assert_eq!(webview.title(), Some("Decline"));
}

#[test]
fn e5_top_level_after_close_errors_closed() {
    let mut webview = WebViewBuilder::new().build().expect("build");
    webview
        .register_protocol_handler("app", |_| {
            panic!("handler must not run after close");
        })
        .expect("register");
    webview.close();
    assert!(matches!(webview.load_url("app://page"), Err(Error::Closed)));
    assert!(matches!(
        webview.register_protocol_handler("app", |_| None),
        Err(Error::Closed)
    ));
}

#[test]
fn e5_handler_receives_exact_request_url_including_query() {
    let seen: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    let mut webview = WebViewBuilder::new().build().expect("build");
    webview
        .register_protocol_handler("app", move |url| {
            sink.lock().expect("lock").push(url.to_owned());
            Some(b"<p>q</p>".to_vec())
        })
        .expect("register");
    webview.load_url("app://page?x=1&y=2").expect("load");
    assert_eq!(
        seen.lock().expect("lock").as_slice(),
        ["app://page?x=1&y=2"]
    );
}
