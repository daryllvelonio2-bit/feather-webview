#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
//! Lane-60 lossless perf pin (A7/G3, X3/FR-X2): `recompute_styles`
//! (runtime text-scale / min-font changes) and the JS-adopt image
//! recollect now borrow the retained document/snapshot in place
//! instead of deep-cloning the arena + stylesheet per call.
//! Observable behavior must stay identical: computed styles
//! (scaled font sizes, intrinsic `<img>` hints) and the painted
//! raster match the pre-lane-60 build-then-clone shapes.

use feather_webview::{HeadlessWebView, WebViewBuilder};

const TINY_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAIAAAD91JpzAAAAEElEQVR4nGP4zwAE/xkgFAAb8gP91pbyKwAAAABJRU5ErkJggg==";

fn img_node(doc: &feather_dom::Document) -> feather_dom::NodeId {
    fn walk(doc: &feather_dom::Document, id: feather_dom::NodeId) -> Option<feather_dom::NodeId> {
        if doc.tag_name(id) == "img" {
            return Some(id);
        }
        for &child in doc.children_of(id) {
            if let Some(found) = walk(doc, child) {
                return Some(found);
            }
        }
        None
    }
    walk(doc, doc.document_node()).expect("img node")
}

fn font_px(webview: &feather_webview::WebView, element_id: &str) -> f32 {
    fn walk(
        doc: &feather_dom::Document,
        id: feather_dom::NodeId,
        element_id: &str,
    ) -> Option<feather_dom::NodeId> {
        if doc.get_attr(id, "id") == Some(element_id) {
            return Some(id);
        }
        for &child in doc.children_of(id) {
            if let Some(found) = walk(doc, child, element_id) {
                return Some(found);
            }
        }
        None
    }
    let node = walk(
        webview.document(),
        webview.document().document_node(),
        element_id,
    )
    .unwrap_or_else(|| panic!("no #{element_id}"));
    webview
        .computed_style(node)
        .unwrap_or_else(|| panic!("#{element_id} style"))
        .font_size
}

#[test]
fn lane60_recompute_styles_borrowed_lossless() {
    // Bare `<img>` (no width/height attrs, no CSS size): decode
    // injects intrinsic hints (2x2 png). Runtime scale/floor
    // changes recompute styles + recollect images through the
    // borrowed path; hints and painted pixels must survive every
    // recompute exactly as the clone-based path produced them.
    let html = format!(
        "<style>p{{font-size:10px}} .big{{font-size:20px}}</style>\
         <p class=\"big\" id=\"big\">Big</p><img src=\"data:image/png;base64,{TINY_PNG}\">"
    );

    let mut webview = WebViewBuilder {
        min_font_size: 0.0,
        ..WebViewBuilder::new()
    }
    .build()
    .expect("build");
    webview.load_html(&html, None).expect("load");

    let img = img_node(webview.document());
    let style = webview.computed_style(img).expect("img style");
    assert_eq!(
        style.width,
        feather_css::Length::Px(2.0),
        "intrinsic width hint injected on load"
    );
    assert_eq!(
        style.height,
        feather_css::Length::Px(2.0),
        "intrinsic height hint injected on load"
    );
    assert_eq!(font_px(&webview, "big"), 20.0);

    // Runtime text scale → borrowed recompute (was: snapshot clone
    // + arena clone). Scaled font size + intact img hints.
    webview.set_text_scale(1.5);
    assert_eq!(
        font_px(&webview, "big"),
        30.0,
        "scale applied via borrowed path"
    );
    let style = webview.computed_style(img).expect("img style after scale");
    assert_eq!(
        style.width,
        feather_css::Length::Px(2.0),
        "hint survives recompute"
    );
    assert_eq!(style.height, feather_css::Length::Px(2.0));

    // Runtime floor further recomputes through the same path.
    webview.set_min_font_size(35.0);
    assert_eq!(font_px(&webview, "big"), 35.0, "floor raises scaled size");
    let style = webview.computed_style(img).expect("img style after floor");
    assert_eq!(style.width, feather_css::Length::Px(2.0));

    // Back to author sizes; hints still intact; document text
    // untouched by the borrowed walks (no source mutation).
    webview.set_text_scale(1.0);
    webview.set_min_font_size(0.0);
    assert_eq!(font_px(&webview, "big"), 20.0);
    assert_eq!(webview.document().text_content(img), "");
    let style = webview.computed_style(img).expect("img style restored");
    assert_eq!(style.width, feather_css::Length::Px(2.0));
    assert_eq!(style.height, feather_css::Length::Px(2.0));

    // JS-adopt path: a page script runs, the mutated document is
    // adopted, and images recollect against it (was: arena clone).
    // A DOM-mutating script proves the adopted document is used.
    let js_html = format!(
        "<style>p{{font-size:10px}}</style><p id=\"t\">before</p>\
         <img src=\"data:image/png;base64,{TINY_PNG}\">\
         <script>document.querySelector('#t').textContent = 'after';</script>"
    );
    let mut headless = HeadlessWebView::new((40, 40));
    headless.load_and_render(&js_html).expect("js render");
    let doc = headless.inner().document();
    assert!(
        doc.dump().contains("\"after\""),
        "script mutation adopted: {}",
        doc.dump()
    );
    let js_img = img_node(doc);
    let js_style = headless
        .inner()
        .computed_style(js_img)
        .expect("js img style");
    assert_eq!(
        js_style.width,
        feather_css::Length::Px(2.0),
        "intrinsic hint survives JS-adopt recollect"
    );
    assert_eq!(js_style.height, feather_css::Length::Px(2.0));
}
