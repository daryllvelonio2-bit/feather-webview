#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
//! G3 zoom/text-scaling leg tests (TEST-RECORDS G3, ACCESSIBILITY §2):
//! text scaling 100–200% distinct from page zoom (FR-D5 25–500%),
//! clamping, non-finite rejection, the 12px minimum-font floor,
//! runtime recompute without reload, and pixel-level painted-area
//! scaling in the offscreen raster. No shell E2E, no manual QA —
//! G3 stays IN_PROGRESS (no PASS claim).

use feather_webview::{ColorScheme, WebView, WebViewBuilder};

const PAGE: &str = "<style>\
    body{margin:0}\
    .big{font-size:20px}\
    .tiny{font-size:8px;color:#000000}\
    </style><p class=\"big\" id=\"big\">Big text</p><p class=\"tiny\" id=\"tiny\">Tiny</p>";

fn font_px(webview: &WebView, element_id: &str) -> f32 {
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

fn pixel(rgba: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * width + x) * 4) as usize;
    [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
}

#[test]
fn g3_defaults_100_percent_scale_and_12px_floor() {
    let webview = WebViewBuilder::new().build().expect("build");
    assert_eq!(webview.text_scale(), 1.0);
    assert_eq!(webview.min_font_size(), 12.0);
    assert_eq!(webview.zoom(), 1.0, "page zoom unaffected by G3 defaults");

    // Default floor raises 8px author text to 12px on load; 20px passes.
    let mut webview = WebViewBuilder::new().build().expect("build");
    webview.load_html(PAGE, None).expect("load");
    assert_eq!(font_px(&webview, "big"), 20.0);
    assert_eq!(font_px(&webview, "tiny"), 12.0);
}

#[test]
fn g3_text_scale_clamps_100_to_200_and_rejects_non_finite() {
    let mut webview = WebViewBuilder::new().build().expect("build");
    webview.set_text_scale(1.5);
    assert_eq!(webview.text_scale(), 1.5);

    webview.set_text_scale(0.5);
    assert_eq!(webview.text_scale(), 1.0, "below 100% clamps to 1.0");

    webview.set_text_scale(99.0);
    assert_eq!(webview.text_scale(), 2.0, "above 200% clamps to 2.0");

    webview.set_text_scale(f32::NAN);
    assert_eq!(webview.text_scale(), 2.0);
    webview.set_text_scale(f32::INFINITY);
    assert_eq!(webview.text_scale(), 2.0);
    webview.set_text_scale(0.0);
    assert_eq!(webview.text_scale(), 2.0);
    webview.set_text_scale(-1.0);
    assert_eq!(webview.text_scale(), 2.0);
}

#[test]
fn g3_builder_scale_and_floor_apply_on_load() {
    let mut webview = WebViewBuilder {
        text_scale: 2.0,
        min_font_size: 0.0,
        ..WebViewBuilder::new()
    }
    .build()
    .expect("build");
    assert_eq!(webview.text_scale(), 2.0);
    assert_eq!(webview.min_font_size(), 0.0);
    webview.load_html(PAGE, None).expect("load");
    assert_eq!(font_px(&webview, "big"), 40.0);
    assert_eq!(
        font_px(&webview, "tiny"),
        16.0,
        "floor off: 8px scales to 16px"
    );
}

#[test]
fn g3_runtime_scale_recomputes_without_reload() {
    let mut webview = WebViewBuilder {
        min_font_size: 0.0,
        ..WebViewBuilder::new()
    }
    .build()
    .expect("build");
    webview.load_html(PAGE, None).expect("load");
    assert_eq!(font_px(&webview, "big"), 20.0);

    webview.set_text_scale(1.5);
    assert_eq!(font_px(&webview, "big"), 30.0);
    assert_eq!(font_px(&webview, "tiny"), 12.0);

    // Re-applying the same value is a no-op (styles stay put).
    webview.set_text_scale(1.5);
    assert_eq!(font_px(&webview, "big"), 30.0);

    webview.set_text_scale(1.0);
    assert_eq!(font_px(&webview, "big"), 20.0, "back to author sizes");
}

#[test]
fn g3_min_font_floor_raises_tiny_text_and_zero_disables() {
    let mut webview = WebViewBuilder {
        min_font_size: 0.0,
        ..WebViewBuilder::new()
    }
    .build()
    .expect("build");
    webview.load_html(PAGE, None).expect("load");
    assert_eq!(
        font_px(&webview, "tiny"),
        8.0,
        "floor off passes author size"
    );

    webview.set_min_font_size(18.0);
    assert_eq!(webview.min_font_size(), 18.0);
    assert_eq!(font_px(&webview, "tiny"), 18.0);
    assert_eq!(font_px(&webview, "big"), 20.0, "above-floor text untouched");

    webview.set_min_font_size(0.0);
    assert_eq!(font_px(&webview, "tiny"), 8.0, "0 disables the floor");

    // Negative/non-finite sanitize to 0 (already 0 → unchanged).
    webview.set_min_font_size(-4.0);
    assert_eq!(webview.min_font_size(), 0.0);
    webview.set_min_font_size(f32::NAN);
    assert_eq!(webview.min_font_size(), 0.0);
}

#[test]
fn g3_text_scale_is_independent_of_page_zoom() {
    let mut webview = WebViewBuilder {
        size: (200, 100),
        min_font_size: 0.0,
        ..WebViewBuilder::new()
    }
    .build()
    .expect("build");
    webview.load_html(PAGE, None).expect("load");
    assert_eq!(webview.css_viewport_width(), 200);

    webview.set_text_scale(2.0);
    assert_eq!(webview.zoom(), 1.0, "text scale never moves page zoom");
    assert_eq!(
        webview.css_viewport_width(),
        200,
        "text scale never widens/narrows the CSS viewport (that is page zoom)"
    );

    webview.set_zoom(0.5);
    assert_eq!(
        webview.text_scale(),
        2.0,
        "page zoom never moves text scale"
    );
    assert_eq!(webview.css_viewport_width(), 400);
}

#[test]
fn g3_color_scheme_switch_keeps_text_scaling() {
    let mut webview = WebViewBuilder {
        min_font_size: 0.0,
        ..WebViewBuilder::new()
    }
    .build()
    .expect("build");
    webview.load_html(PAGE, None).expect("load");
    webview.set_text_scale(2.0);
    assert_eq!(font_px(&webview, "big"), 40.0);

    // A13 runtime switch recomputes styles from retained CSS; the
    // G3 scale must survive it (recompute would otherwise reset to
    // author sizes silently).
    webview.set_color_scheme(ColorScheme::Dark);
    assert_eq!(font_px(&webview, "big"), 40.0);
}

#[test]
fn g3_text_scale_grows_painted_text_area() {
    // Auto-height box (no explicit height): its height is the
    // content/line-box height, which scales with font-size
    // (line_height = font_size * 1.2). Fixed px width stays fixed —
    // text scaling scales text, not fixed box widths (only page
    // zoom / em-derived lengths grow those).
    const HTML: &str = "<style>body{margin:0}.box{width:40px;background:#ff0000;font-size:10px}</style><div class=box>X</div>";
    let mut webview = WebViewBuilder {
        size: (200, 100),
        min_font_size: 0.0,
        ..WebViewBuilder::new()
    }
    .build()
    .expect("build");
    webview.load_html(HTML, None).expect("load");

    // 100%: line height 12px → box is ~12px tall; (1,19) is the
    // white page below it, (1,5) is inside (glyph may ink x=1 —
    // probe the background-only corner column instead).
    let (_w, _h, rgba) = webview.render_offscreen();
    assert_eq!(pixel(&rgba, 200, 39, 5), [255, 0, 0, 255]);
    assert_eq!(pixel(&rgba, 200, 1, 19), [255, 255, 255, 255]);

    // 200% text scale: line height 24px → (1,19) is now inside the
    // red box (background; the glyph "X" sits at the top-left and
    // does not reach x=1,y=19 in the scaled line box).
    webview.set_text_scale(2.0);
    let (_w, _h, rgba2) = webview.render_offscreen();
    assert_ne!(rgba, rgba2, "text scaling changes the raster");
    assert_eq!(
        pixel(&rgba2, 200, 1, 19),
        [255, 0, 0, 255],
        "scaled line box extends the auto-height red box below 12px"
    );
    assert_eq!(
        pixel(&rgba2, 200, 1, 30),
        [255, 255, 255, 255],
        "and stops at the scaled 24px line height"
    );
}
