#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
//! D6 zoom leg tests (TEST-RECORDS D6, FR-D5/G3): zoom 25–500% clamping,
//! non-finite/zero rejection, CSS viewport widening when zoomed out, and
//! pixel-level painted-area scaling in the offscreen raster.

use feather_webview::{WebViewBuilder, WebViewEvent};

fn pixel(rgba: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * width + x) * 4) as usize;
    [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
}

#[test]
fn zoom_defaults_to_100_and_clamps_25_to_500() {
    let mut webview = WebViewBuilder::new().build().expect("build");
    assert_eq!(webview.zoom(), 1.0);

    webview.set_zoom(2.0);
    assert_eq!(webview.zoom(), 2.0);

    webview.set_zoom(0.10);
    assert_eq!(webview.zoom(), 0.25);

    webview.set_zoom(99.0);
    assert_eq!(webview.zoom(), 5.0);
}

#[test]
fn zoom_rejects_non_finite_and_zero_input() {
    let mut webview = WebViewBuilder::new().build().expect("build");
    webview.set_zoom(1.5);
    assert_eq!(webview.zoom(), 1.5);

    webview.set_zoom(f32::NAN);
    assert_eq!(webview.zoom(), 1.5);
    webview.set_zoom(f32::INFINITY);
    assert_eq!(webview.zoom(), 1.5);
    webview.set_zoom(0.0);
    assert_eq!(webview.zoom(), 1.5);
    webview.set_zoom(-2.0);
    assert_eq!(webview.zoom(), 1.5);
}

#[test]
fn zoomed_out_widens_css_viewport() {
    let mut webview = WebViewBuilder {
        size: (200, 100),
        ..WebViewBuilder::new()
    }
    .build()
    .expect("build");
    assert_eq!(webview.css_viewport_width(), 200);

    webview.set_zoom(0.5);
    assert_eq!(webview.css_viewport_width(), 400);

    webview.set_zoom(2.0);
    assert_eq!(webview.css_viewport_width(), 100);

    webview.set_zoom(1.0);
    assert_eq!(webview.css_viewport_width(), 200);
}

#[test]
fn zoom_scales_painted_area_in_offscreen_raster() {
    const HTML: &str = "<style>body{margin:0}.box{width:20px;height:20px;background:#ff0000}</style><div class=box></div>";
    let mut webview = WebViewBuilder {
        size: (200, 100),
        ..WebViewBuilder::new()
    }
    .build()
    .expect("build");
    webview.load_html(HTML, None).expect("load");

    // 100%: red box occupies ~20x20 at the origin.
    let (_w, _h, rgba) = webview.render_offscreen();
    assert_eq!(pixel(&rgba, 200, 19, 19), [255, 0, 0, 255]);
    assert_eq!(pixel(&rgba, 200, 21, 19), [255, 255, 255, 255]);

    // 200%: box paints ~40x40; (21,19) is now inside the box.
    webview.set_zoom(2.0);
    let (_w, _h, rgba2) = webview.render_offscreen();
    assert_eq!(pixel(&rgba2, 200, 21, 19), [255, 0, 0, 255]);
    assert_eq!(pixel(&rgba2, 200, 39, 39), [255, 0, 0, 255]);
    assert_eq!(pixel(&rgba2, 200, 41, 39), [255, 255, 255, 255]);

    // 50%: box paints ~10x10.
    webview.set_zoom(0.5);
    let (_w, _h, rgba05) = webview.render_offscreen();
    assert_eq!(pixel(&rgba05, 200, 9, 9), [255, 0, 0, 255]);
    assert_eq!(pixel(&rgba05, 200, 11, 9), [255, 255, 255, 255]);
}

#[test]
fn zoom_emits_no_events_and_closed_zoom_is_harmless() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut webview = WebViewBuilder {
        on_event: Some(Box::new(move |event| {
            let _ = tx.send(event);
        })),
        ..WebViewBuilder::new()
    }
    .build()
    .expect("build");
    webview.set_zoom(3.0);
    assert_eq!(webview.zoom(), 3.0);
    // Zoom is local state only: no load/navigation event storm.
    assert!(rx.try_recv().is_err());

    webview.close();
    webview.set_zoom(0.5);
    assert_eq!(webview.zoom(), 0.5);
    let _ = WebViewEvent::StartedLoading {
        url: "about:blank".into(),
    };
}
