#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
//! A12 print-to-PDF engine leg (FR-A12 TBD, TEST-RECORDS: PDF bytes).
//!
//! Validates the minimal PDF 1.4 writer: header/EOF/xref structure,
//! text + fill streams, pagination, geometry validation, background
//! gating, closed-webview errors, and hostile-input no-panic.

use feather_webview::{Error, HeadlessWebView, PdfOptions, WebView};

fn as_str(pdf: &[u8]) -> String {
    String::from_utf8_lossy(pdf).into_owned()
}

fn count_pages(pdf: &str) -> usize {
    pdf.matches("/Type /Page ").count() + pdf.matches("/Type /Page\n").count()
}

#[test]
fn pdf_header_eof_and_xref_structure() {
    let mut webview = WebView::new().expect("build");
    webview
        .load_html("<title>Report</title><p>Hello PDF</p>", Some("about:blank"))
        .expect("load");
    let pdf = webview.print_to_pdf(&PdfOptions::default()).expect("print");
    assert!(pdf.starts_with(b"%PDF-1.4"), "PDF header");
    let text = as_str(&pdf);
    assert!(text.ends_with("%%EOF\n"), "EOF marker");
    assert!(text.contains("startxref"), "xref pointer");
    assert!(text.contains("/Root 1 0 R"), "catalog root");
    assert!(text.contains("/BaseFont /Helvetica"), "F1 font");
    assert!(text.contains("/BaseFont /Helvetica-Bold"), "F2 font");
    assert!(text.contains("(Hello PDF)"), "page text in stream");
    assert!(text.contains(" re f"), "fill rect emitted");
    assert!(text.contains("(Report)"), "title header/footer text");
    // Xref offsets must point at real object headers.
    let xref_pos = text.rfind("\nxref\n").expect("xref table") + 1;
    for offset in text[xref_pos..].lines().filter_map(|l| {
        let mut parts = l.split_whitespace();
        let n: Option<usize> = parts.next().and_then(|s| s.parse().ok());
        let kind = parts.nth(1).unwrap_or("");
        if kind == "n" {
            n
        } else {
            None
        }
    }) {
        assert_eq!(
            &text[offset..offset + 3.min(text.len() - offset)],
            "1 0",
            "object at xref {offset}"
        );
    }
}

#[test]
fn pdf_blank_document_is_one_valid_page() {
    let webview = WebView::new().expect("build");
    let pdf = webview.print_to_pdf(&PdfOptions::default()).expect("print");
    let text = as_str(&pdf);
    assert!(text.starts_with("%PDF-1.4"));
    assert_eq!(count_pages(&text), 1, "exactly one page: {text}");
    assert!(text.contains("/Count 1"));
}

#[test]
fn pdf_paginates_long_content() {
    let mut webview = WebView::new().expect("build");
    let mut html = String::from("<title>Long</title>");
    for i in 0..80 {
        html.push_str(&format!("<p style=\"height:60px\">line {i}</p>"));
    }
    webview.load_html(&html, Some("about:blank")).expect("load");
    // Small page: ~476pt tall content band → multiple pages.
    let opts = PdfOptions {
        width: 612.0,
        height: 792.0,
        margin: 72.0,
        header_footer: None,
        background: true,
    };
    let pdf = webview.print_to_pdf(&opts).expect("print");
    let text = as_str(&pdf);
    let pages = count_pages(&text);
    assert!(pages >= 2, "long content paginates, got {pages} pages");
    assert!(
        text.contains(&format!("/Count {pages}")),
        "count matches pages"
    );
    assert!(text.contains("(line 0)"), "first line present");
    assert!(text.contains("(line 79)"), "last line present");
}

#[test]
fn pdf_geometry_validation_rejects_bad_options() {
    let webview = WebView::new().expect("build");
    for opts in [
        PdfOptions {
            width: 0.0,
            ..Default::default()
        },
        PdfOptions {
            width: f32::NAN,
            ..Default::default()
        },
        PdfOptions {
            height: -10.0,
            ..Default::default()
        },
        PdfOptions {
            margin: -1.0,
            ..Default::default()
        },
        PdfOptions {
            width: 100.0,
            margin: 50.0,
            ..Default::default()
        },
        PdfOptions {
            height: 100.0,
            margin: 60.0,
            ..Default::default()
        },
    ] {
        assert!(
            matches!(webview.print_to_pdf(&opts), Err(Error::Parse(_))),
            "bad geometry rejected: {opts:?}"
        );
    }
    // Zero margin is legal (full-bleed).
    let opts = PdfOptions {
        margin: 0.0,
        ..Default::default()
    };
    opts.validate().expect("zero margin valid");
    assert_eq!(opts.content_width(), opts.width);
}

#[test]
fn pdf_background_flag_gates_fills_but_keeps_text() {
    let html = "<p style=\"background-color:#ff0000\">colored</p>";
    let mut with_bg = WebView::new().expect("build");
    with_bg.load_html(html, Some("about:blank")).expect("load");
    let mut without_bg = WebView::new().expect("build");
    without_bg
        .load_html(html, Some("about:blank"))
        .expect("load");

    let pdf_bg = with_bg
        .print_to_pdf(&PdfOptions::default())
        .expect("print bg");
    let pdf_flat = without_bg
        .print_to_pdf(&PdfOptions {
            background: false,
            ..Default::default()
        })
        .expect("print flat");
    let text_bg = as_str(&pdf_bg);
    let text_flat = as_str(&pdf_flat);
    assert!(
        text_bg.contains("(colored)") && text_flat.contains("(colored)"),
        "text in both"
    );
    assert!(text_bg.len() > text_flat.len(), "background adds fill ops");
}

#[test]
fn pdf_header_footer_override_and_title_fallback() {
    let mut webview = WebView::new().expect("build");
    webview
        .load_html(
            "<title>DocTitle</title><p>body</p>",
            Some("https://example.org/page"),
        )
        .expect("load");
    let custom = webview
        .print_to_pdf(&PdfOptions {
            header_footer: Some("Custom Head".into()),
            ..Default::default()
        })
        .expect("print custom");
    assert!(as_str(&custom).contains("(Custom Head)"));
    let titled = webview
        .print_to_pdf(&PdfOptions::default())
        .expect("print titled");
    assert!(as_str(&titled).contains("(DocTitle)"));
}

#[test]
fn pdf_closed_webview_and_headless_helper() {
    let mut webview = WebView::new().expect("build");
    webview.load_html("<p>x</p>", None).expect("load");
    webview.close();
    assert!(matches!(
        webview.print_to_pdf(&PdfOptions::default()),
        Err(Error::Closed)
    ));

    let mut headless = HeadlessWebView::new((320, 200));
    let pdf = headless
        .load_and_print_pdf("<p>headless print</p>", &PdfOptions::default())
        .expect("headless print");
    assert!(as_str(&pdf).contains("(headless print)"));
}

#[test]
fn pdf_hostile_inputs_never_panic() {
    let cases = [
        "",
        "<p>(unbalanced parens) \\ backslash</p>",
        "<p>café — ünïcödë emoji 😀</p>",
        "<div style=\"transform:rotate(45deg)\">rotated</div>",
        "<img src=\"data:image/png;base64,iVBORw0KGgo=\">",
        "<p style=\"height:99999px\">tall</p>",
    ];
    for html in cases {
        let mut webview = WebView::new().expect("build");
        webview.load_html(html, Some("about:blank")).expect("load");
        let pdf = webview.print_to_pdf(&PdfOptions::default()).expect("print");
        assert!(pdf.starts_with(b"%PDF-1.4"), "valid pdf for hostile input");
        assert!(as_str(&pdf).ends_with("%%EOF\n"));
    }
    // Escaped parens/backslash must not break the literal string.
    let mut webview = WebView::new().expect("build");
    webview
        .load_html("<p>(unbalanced) \\ x</p>", Some("about:blank"))
        .expect("load");
    let pdf = webview.print_to_pdf(&PdfOptions::default()).expect("print");
    let text = as_str(&pdf);
    assert!(text.contains("\\("), "open paren escaped: {text}");
    assert!(
        text.contains("\\\\)") || text.contains("\\)"),
        "close paren escaped"
    );
}
