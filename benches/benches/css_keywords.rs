#![cfg_attr(not(test), allow(clippy::unwrap_used, clippy::expect_used))]
//! Allocation-free CSS keyword matching bench (lane 13, X3 lossless):
//! worst-case cascade over many declarations whose keyword values would
//! previously have allocated a lowercased `String` per parse. Asserts
//! the computed style every iteration so a miss cannot masquerade as fast.
use criterion::{black_box, criterion_group, criterion_main, Criterion};
use feather_css::{compute_styles, parse_stylesheet, Display};
use feather_dom::Document;

const FIXTURE: &str = "div { display: flex; color: red; width: 10px; \
    font-weight: bold; text-align: center; visibility: hidden; \
    box-sizing: border-box; float: left; clear: both; position: relative; \
    flex-direction: column; flex-wrap: wrap; justify-content: space-between; \
    align-items: center; border-top-style: solid; }";

fn bench_css_keyword_cascade(c: &mut Criterion) {
    let mut doc = Document::new();
    let html = doc.append_element(0, "html", vec![]).expect("html");
    let body = doc.append_element(html, "body", vec![]).expect("body");
    let div = doc.append_element(body, "div", vec![]).expect("div");
    let mut many = String::from(FIXTURE);
    for _ in 0..255 {
        many.push_str(FIXTURE);
    }
    c.bench_function("css_keyword_cascade_256", |b| {
        b.iter(|| {
            let css = parse_stylesheet(black_box(&many), 1280);
            let styles = compute_styles(&doc, &css, 1280);
            let st = styles.get(&div).expect("div style");
            assert_eq!(st.display, Display::Flex);
            assert_eq!(st.text_align, "center");
            black_box(st);
        });
    });
}

criterion_group!(benches, bench_css_keyword_cascade);
criterion_main!(benches);
