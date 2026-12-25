#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
//! P4 hardening integration tests (A9/D8/E6/F2/G2/G4/G5/X5).
//!
//! Engine-public-API only (ENGINE-BOUNDARY E3): imports `feather_webview`
//! alone. Trust no local-build evidence (AGENTS.md §2.2 — CI proves these).

use std::collections::HashMap;

use feather_webview::{
    builtin_strings, canonical_locale, contrast_ratio, HeadlessWebView, ReaderBlock, SandboxPolicy,
    WebViewBuilder, BUILTIN_LOCALES,
};

#[test]
fn a9_transform_paints_translated_pixels() {
    let mut headless = HeadlessWebView::new((120, 60));
    let html = "<style>body{margin:0}.t{width:20px;height:20px;background:#ff0000;transform:translate(40px,10px)}</style><div class=t></div>";
    let (w, _h, rgba) = headless.load_and_render(html).expect("render");
    let at = |x: u32, y: u32| -> [u8; 4] {
        let i = ((y * w + x) * 4) as usize;
        [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
    };
    // Translated box occupies ~(40,10)-(60,30); origin spot stays white.
    assert_eq!(at(50, 20), [255, 0, 0, 255]);
    assert_eq!(at(5, 5), [255, 255, 255, 255]);
}

#[test]
fn a9_scale_paints_scaled_pixels() {
    // scale(2) about the default center origin: a 20x20 box at the
    // origin grows to 40x40 centered on (10,10) -> covers (20,20) but
    // not a far corner. Pre-fix this painted unscaled at the origin.
    let mut headless = HeadlessWebView::new((120, 80));
    let html = "<style>body{margin:0}.t{width:20px;height:20px;background:#ff0000;transform:scale(2)}</style><div class=t></div>";
    let (w, _h, rgba) = headless.load_and_render(html).expect("render");
    let at = |x: u32, y: u32| -> [u8; 4] {
        let i = ((y * w + x) * 4) as usize;
        [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
    };
    assert_eq!(at(20, 20), [255, 0, 0, 255]);
    assert_eq!(at(100, 60), [255, 255, 255, 255]);
}

#[test]
fn a9_rotate45_paints_rotated_pixels() {
    // rotate(45deg) about the center origin: the top corner of the
    // 10x10 box swings to the top vertex of the diamond, so the pixel
    // just below that vertex is red while a near corner stays white.
    let mut headless = HeadlessWebView::new((120, 80));
    let html = "<style>body{margin:0}.t{width:10px;height:10px;background:#ff0000;transform:rotate(45deg)}</style><div class=t></div>";
    let (w, _h, rgba) = headless.load_and_render(html).expect("render");
    let at = |x: u32, y: u32| -> [u8; 4] {
        let i = ((y * w + x) * 4) as usize;
        [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
    };
    // Center (5,5); top vertex near (5, -2); (5,1) is inside the diamond.
    assert_eq!(at(5, 1), [255, 0, 0, 255]);
    // Unrotated corner (0,0) lies outside the 45-degree diamond.
    assert_eq!(at(0, 0), [255, 255, 255, 255]);
}

#[test]
fn a9_singular_transform_paints_nothing() {
    // scale(0) is singular: the box must vanish, never panic or smear.
    let mut headless = HeadlessWebView::new((80, 60));
    let html = "<style>body{margin:0;background:#ffffff}.t{width:20px;height:20px;background:#ff0000;transform:scale(0)}</style><div class=t></div>";
    let (_w, _h, rgba) = headless.load_and_render(html).expect("render");
    assert!(rgba.chunks(4).all(|p| p == [255, 255, 255, 255]));
}

#[test]
fn d8_reader_extracts_article_skips_chrome() {
    let mut webview = WebViewBuilder::new().build().expect("build");
    webview
        .load_html(
            "<title>News</title><nav>Subscribe now for cookie deals</nav><article><h2>Big story</h2><p>Reporters confirmed the launch window on Tuesday morning for the new ferry route across the bay.</p><p>Short.</p></article><footer>Copyright footer junk text here</footer>",
            None,
        )
        .expect("load");
    let reader = webview.reader_text();
    assert!(reader
        .blocks
        .iter()
        .any(|b| matches!(b, ReaderBlock::Heading { text, .. } if text == "Big story")));
    assert!(reader
        .blocks
        .iter()
        .any(|b| matches!(b, ReaderBlock::Paragraph(t) if t.contains("Reporters confirmed"))));
    let text = reader.plain_text();
    assert!(!text.contains("Subscribe"));
    assert!(!text.contains("Copyright"));
    assert!(webview.reader_html().contains("Reporters confirmed"));
}

#[test]
fn e6_cdp_requires_host_opt_in_then_evaluates() {
    // Disabled by default: pages cannot enable it.
    let mut off = WebViewBuilder::new().build().expect("build");
    off.load_html("<p>x</p>", None).expect("load");
    assert!(off
        .handle_cdp("{\"id\":1,\"method\":\"Runtime.evaluate\",\"params\":{\"expression\":\"2\"}}")
        .is_err());
    // Enabled by host: evaluate + title + unknown-method error.
    let mut on = WebViewBuilder {
        devtools_enabled: true,
        ..WebViewBuilder::new()
    }
    .build()
    .expect("build");
    on.load_html("<title>CDP</title><p id=q>hi</p>", None)
        .expect("load");
    let r = on
        .handle_cdp(
            "{\"id\":5,\"method\":\"Runtime.evaluate\",\"params\":{\"expression\":\"40+2\"}}",
        )
        .expect("cdp");
    assert_eq!(r["result"]["result"]["value"], 42);
    let r2 = on
        .handle_cdp("{\"id\":6,\"method\":\"Page.getTitle\"}")
        .expect("cdp2");
    assert_eq!(r2["result"]["title"], "CDP");
    let r3 = on
        .handle_cdp("{\"id\":7,\"method\":\"Bogus.x\"}")
        .expect("cdp3");
    assert_eq!(r3["error"]["code"], -32601);
}

#[test]
fn f2_sandbox_default_deny_then_grant() {
    let mut webview = WebViewBuilder::new().build().expect("build");
    assert!(webview.sandbox_policy().allows("anything").eq(&false));
    assert!(webview
        .invoke_from_page("fs.read", serde_json::json!([]))
        .is_err());
    webview.set_sandbox_policy(SandboxPolicy::with_grants(&["host.ping"]));
    assert!(webview
        .invoke_from_page("host.ping", serde_json::json!([]))
        .is_ok());
    assert!(webview
        .invoke_from_page("fs.read", serde_json::json!([]))
        .is_err());
    // Gate string documents the honest ADR-002 status for SECURITY §8.
    assert!(webview.sandbox_policy().gate_status().contains("Z6"));
}

#[test]
fn g2_a11y_tree_roles_names_and_focus_order() {
    let mut webview = WebViewBuilder::new().build().expect("build");
    webview
        .load_html(
            "<h1>Home</h1><a href=\"/x\">Go</a><button aria-label=\"Close dialog\">X</button><img alt=\"Logo\" src=\"x.png\"><img src=\"y.png\" alt=\"\">",
            None,
        )
        .expect("load");
    let tree = webview.accessibility_tree();
    let dump = format!("{tree:?}");
    assert!(dump.contains("heading"), "{dump}");
    assert!(dump.contains("link"), "{dump}");
    assert!(dump.contains("Close dialog"), "{dump}");
    assert!(dump.contains("Logo"), "{dump}");
    // Decorative (empty-alt) image excluded.
    assert_eq!(dump.matches("Logo").count(), 1);
    let focus = webview.focusable_nodes();
    assert_eq!(focus.len(), 2); // link + button, in document order
}

#[test]
fn g4_rtl_and_emoji_do_not_crash_render() {
    let mut headless = HeadlessWebView::new((200, 60));
    let html = "<style>body{margin:0}.r{direction:rtl;text-align:start;width:180px}</style><div class=r><p>مرحبا بالعالم hello 🦀</p></div>";
    let (_w, _h, rgba) = headless.load_and_render(html).expect("render");
    assert!(!rgba.is_empty());
    // RTL start alignment: content right-aligned within the 180px box.
    let dark_right = (100..180)
        .filter(|&x| {
            let i = ((10 * 200 + x) * 4) as usize;
            rgba[i] < 200
        })
        .count();
    assert!(dark_right > 0, "expected RTL-aligned ink on the right half");
}

#[test]
fn g5_i18n_fallback_chain() {
    let en = builtin_strings("en");
    let de = builtin_strings("de");
    let fr = builtin_strings("fr"); // unknown -> en
    assert_eq!(en.get("back"), "Back");
    assert_eq!(de.get("back"), "Zurück");
    assert_eq!(fr.get("back"), "Back");
    assert_eq!(de.get("menu.settings"), "Settings"); // en fallback merged
    assert_eq!(de.get("missing.key"), "missing.key");
    assert!(de.missing_keys().is_empty()); // merged fallback covers en keys
}

#[test]
fn g5_canonical_locale_and_override_merge() {
    // Canonicalization: case + region/underscore variants resolve to
    // the bundled primary; empty/whitespace -> en.
    assert_eq!(canonical_locale("DE-AT"), "de");
    assert_eq!(canonical_locale("de_AT"), "de");
    assert_eq!(canonical_locale("es-419"), "es");
    assert_eq!(canonical_locale("  "), "en");
    assert_eq!(canonical_locale(""), "en");
    assert_eq!(BUILTIN_LOCALES, &["en", "de", "es"]);
    let de_at = builtin_strings("DE-AT");
    assert_eq!(de_at.locale, "de");
    assert_eq!(de_at.get("back"), "Zurück");
    // Override merge: host values win, new keys pass through, empty
    // keys dropped, builtin keys never removed.
    let overrides: HashMap<String, String> = [
        ("back".to_string(), "Retour".to_string()),
        ("custom.key".to_string(), "Custom".to_string()),
        ("".to_string(), "dropped".to_string()),
    ]
    .into_iter()
    .collect();
    let merged = builtin_strings("de").with_overrides(&overrides);
    assert_eq!(merged.get("back"), "Retour");
    assert_eq!(merged.get("custom.key"), "Custom");
    assert_eq!(merged.get("menu.settings"), "Settings");
    assert_eq!(merged.locale, "de");
}

#[test]
fn x5_contrast_baseline_checks() {
    // Black on white = 21:1 passes; white on white fails (honest check).
    let good = contrast_ratio(
        feather_css::Color::rgb(0, 0, 0),
        feather_css::Color::rgb(255, 255, 255),
    );
    assert!((good - 21.0).abs() < 0.2, "ratio {good}");
    let bad = contrast_ratio(
        feather_css::Color::rgb(255, 255, 255),
        feather_css::Color::rgb(255, 255, 255),
    );
    assert!((bad - 1.0).abs() < 0.01);
    let mut webview = WebViewBuilder::new().build().expect("build");
    webview
        .load_html("<p style='color:#000;background-color:#fff'>x</p>", None)
        .expect("load");
    let styles = webview.accessibility_tree();
    assert_eq!(styles.role, "document");
}
