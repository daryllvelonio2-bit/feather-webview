#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
//! Deterministic P0 screenshot-corpus pixel checks (A4/A5/A8, FR-A3/FR-A4/FR-A7).
//!
//! Fixtures live in `engine/tests/corpus/ordinary/`; headless rendering is
//! deterministic (bundled fallback font, no network, fixed viewport).

use feather_webview::HeadlessWebView;

fn pixel_at(rgba: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let idx = ((y as usize) * (width as usize) + (x as usize)) * 4;
    [rgba[idx], rgba[idx + 1], rgba[idx + 2], rgba[idx + 3]]
}

fn render(html: &str, w: u32, h: u32) -> (u32, Vec<u8>) {
    let mut headless = HeadlessWebView::new((w, h));
    let (rw, rh, rgba) = headless.load_and_render(html).expect("render corpus");
    assert_eq!((rw, rh), (w, h));
    assert_eq!(rgba.len(), (w as usize) * (h as usize) * 4);
    (rw, rgba)
}

#[test]
fn corpus_flex_row_column_and_grow() {
    let html = include_str!("../../tests/corpus/ordinary/flex.html");
    let (w, rgba) = render(html, 200, 120);
    assert_eq!(pixel_at(&rgba, w, 10, 10), [255, 0, 0, 255]);
    assert_eq!(pixel_at(&rgba, w, 100, 10), [0, 255, 0, 255]);
    assert_eq!(pixel_at(&rgba, w, 10, 50), [0, 0, 255, 255]);
    assert_eq!(pixel_at(&rgba, w, 10, 110), [255, 255, 0, 255]);
}

#[test]
fn corpus_floats_clear_and_border_box() {
    let html = include_str!("../../tests/corpus/ordinary/box-floats.html");
    let (w, rgba) = render(html, 150, 110);
    assert_eq!(pixel_at(&rgba, w, 10, 10), [0, 0, 255, 255]);
    assert_eq!(pixel_at(&rgba, w, 100, 45), [0, 255, 0, 255]);
    // Border-box .border starts after the cleared box at y=60; top/left border is red.
    assert_eq!(pixel_at(&rgba, w, 2, 62), [255, 0, 0, 255]);
    // Interior keeps the white background inside padding+border.
    assert_eq!(pixel_at(&rgba, w, 50, 75), [255, 255, 255, 255]);
}

#[test]
fn text_renders_real_glyph_coverage() {
    let mut headless = HeadlessWebView::new((64, 32));
    let (_w, _h, rgba) = headless
        .load_and_render("<p style='margin:0;font-size:24px;color:#000000'>A</p>")
        .expect("render");
    let dark = (0..(64 * 32)).filter(|&i| rgba[i * 4] < 128).count();
    assert!(dark > 10, "expected real glyph pixels, got {dark}");
}

#[test]
fn data_uri_png_img_decodes_and_paints_scaled() {
    let mut headless = HeadlessWebView::new((20, 20));
    let html = "<style>body{margin:0}</style><img width=\"20\" height=\"20\" src=\"data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAIAAAD91JpzAAAAEElEQVR4nGP4zwAE/xkgFAAb8gP91pbyKwAAAABJRU5ErkJggg==\">";
    let (w, _h, rgba) = headless.load_and_render(html).expect("render");
    let left = pixel_at(&rgba, w, 4, 10);
    let right = pixel_at(&rgba, w, 15, 10);
    assert_eq!(left, [255, 0, 0, 255]);
    assert_eq!(right, [0, 0, 255, 255]);
}

#[test]
fn corpus_border_shadow_and_opacity() {
    let html = include_str!("../../tests/corpus/ordinary/paint.html");
    let (w, rgba) = render(html, 120, 100);
    // .box border-box at (10,10)-(70,50): blue border, red background.
    assert_eq!(pixel_at(&rgba, w, 10, 10), [0, 0, 255, 255]);
    assert_eq!(pixel_at(&rgba, w, 30, 30), [255, 0, 0, 255]);
    // Outer shadow offset (6,6), no blur: visible past the border-box edge.
    assert_eq!(pixel_at(&rgba, w, 73, 30), [0, 128, 0, 255]);
    // Opacity 0.5 black over white -> mid gray.
    let faded = pixel_at(&rgba, w, 10, 65);
    assert!((125..=129).contains(&faded[0]), "faded pixel: {faded:?}");
    assert_eq!(&faded[1..], &[faded[1], faded[1], 255]);
}

#[test]
fn corpus_transform_translates_paint_bounds() {
    // A9: translate(40px,10px) moves the 20x20 red box off the origin.
    let html = include_str!("../../tests/corpus/ordinary/transform.html");
    let (w, rgba) = render(html, 120, 60);
    assert_eq!(pixel_at(&rgba, w, 50, 20), [255, 0, 0, 255]);
    assert_eq!(pixel_at(&rgba, w, 5, 5), [255, 255, 255, 255]);
}
