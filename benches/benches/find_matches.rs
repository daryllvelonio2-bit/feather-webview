#![cfg_attr(not(test), allow(clippy::unwrap_used, clippy::expect_used))]
//! D5 find-in-page scan benchmark (lane 12, FR-D3 / FR-X2).
//!
//! Worst case for the old path: many visible text nodes, none of
//! which the old code could skip without first lowercasing the
//! whole node. The in-place scan must stay allocation-free per
//! node; this bench asserts every iteration finds every match so a
//! miss cannot masquerade as a speedup.

use criterion::{black_box, criterion_group, criterion_main, Criterion};
use feather_webview::WebViewBuilder;

fn fixture() -> String {
    let mut html = String::from("<!doctype html><title>Find bench</title>");
    for i in 0..256 {
        html.push_str(&format!(
            "<p>paragraph {i} with some visible text and no needle here</p>"
        ));
    }
    html.push_str("<p>needle at the end NEEDLE needle</p>");
    html
}

fn bench_find_matches(c: &mut Criterion) {
    let mut webview = WebViewBuilder::new().build().expect("build");
    webview.load_html(&fixture(), None).expect("load");
    // Pin the fixture before timing: exactly the 3 trailing hits.
    assert_eq!(webview.find_matches("needle").len(), 3);
    c.bench_function("find_matches_full_page_miss_heavy", |b| {
        b.iter(|| {
            let matches = webview.find_matches(black_box("needle"));
            assert_eq!(matches.len(), 3);
            black_box(matches);
        });
    });
}

criterion_group!(benches, bench_find_matches);
criterion_main!(benches);
