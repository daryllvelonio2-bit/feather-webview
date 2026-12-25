#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
//! A12 print/PDF engine leg (FR-A12, FEATURE-LIST A12 Print + PDF export P3).
//!
//! `WebView::print_to_pdf` / `print_to_pdf_file` render the current page
//! through the same layout+paint pass as `render_offscreen` and emit a
//! deterministic PDF 1.4: vector fills/borders/text plus FlateDecode
//! image XObjects for decoded `<img>`s. Row stays IN_PROGRESS (no PASS
//! flip in this PR; TEST-RECORDS.md untouched).

use feather_webview::{HeadlessWebView, WebView};

fn colored_page() -> (u32, u32, Vec<u8>) {
    let mut headless = HeadlessWebView::new((100, 80));
    let html = "<title>Invoice</title><style>body{margin:0}h1{color:#ff0000;font-size:20px}</style><h1>Hello (World)</h1><p>Body text</p>";
    headless.load_and_render(html).expect("render")
}

#[test]
fn print_to_pdf_emits_valid_pdf1_4_with_title_and_text() {
    let mut webview = WebView::new().expect("build");
    webview
        .load_html(
            "<title>Invoice</title><style>body{margin:0}h1{color:#ff0000;font-size:20px}</style><h1>Hello (World)</h1><p>Body text</p>",
            None,
        )
        .expect("load");
    let pdf = webview.print_to_pdf().expect("pdf");
    assert!(pdf.starts_with(b"%PDF-1.4"), "header");
    let tail = &pdf[pdf.len().saturating_sub(64)..];
    assert!(
        String::from_utf8_lossy(tail).contains("%%EOF"),
        "eof marker"
    );
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.contains("/Type /Catalog"), "catalog");
    assert!(text.contains("/Count 1"), "one page");
    // h1 legacy encoding: red fill escaped parens, title metadata.
    assert!(text.contains("(Hello \\(World\\))"), "escaped text: {text}");
    assert!(text.contains("(Invoice)"), "title metadata");
    // MediaBox reflects builder size (1280x800 default).
    assert!(text.contains("[0 0 1280 800]"), "mediabox");
    // Deterministic: same page -> same bytes.
    let again = webview.print_to_pdf().expect("pdf again");
    assert_eq!(pdf, again);
}

#[test]
fn print_to_pdf_file_writes_bytes_and_closed_rejects() {
    let mut webview = WebView::new().expect("build");
    webview.load_html("<p>hi</p>", None).expect("load");
    let dir = std::env::temp_dir().join(format!(
        "feather-a12-print-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("time")
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).expect("mkdir");
    let path = dir.join("page.pdf");
    webview.print_to_pdf_file(&path).expect("write pdf");
    let on_disk = std::fs::read(&path).expect("read pdf");
    assert!(on_disk.starts_with(b"%PDF-1.4"));
    let _ = std::fs::remove_dir_all(&dir);
    webview.close();
    assert!(webview.print_to_pdf().is_err());
}

#[test]
fn print_to_pdf_empty_page_and_headless_agree_on_shape() {
    // Before any load: still a valid 1-page PDF (white page).
    let mut webview = WebView::new().expect("build");
    let pdf = webview.print_to_pdf().expect("empty pdf");
    assert!(pdf.starts_with(b"%PDF-1.4"));
    assert!(String::from_utf8_lossy(&pdf).contains("/Count 1"));
    // Headless render path unchanged by the print leg.
    let (w, h, rgba) = colored_page();
    assert_eq!((w, h), (100, 80));
    assert_eq!(rgba.len(), 100 * 80 * 4);
}
