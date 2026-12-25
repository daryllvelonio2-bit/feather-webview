#![cfg_attr(not(test), allow(clippy::unwrap_used, clippy::expect_used))]
//! HTML parse benchmark over a comment/doctype-heavy fixture
//! (speedup lane 16, FR-X3 toward A1 tokenizer hot path).
//!
//! Exercises the path this lane optimized: `Tokenizer::comment` bulk
//! `--` scan + allocation-free `starts_with`/`starts_with_ci`, plus
//! `<!doctype` matching. The fixture has many long comments (the old
//! code allocated a `Vec<char>` per `starts_with` probe, per char),
//! a doctype, and ordinary markup; it asserts the parse produced the
//! expected skeleton/text so a silent tokenizer regression cannot
//! masquerade as a fast parse.
//!
//! Run via the nightly `bench-smoke` job
//! (`cargo bench -p feather-benches --bench html_parse`); never
//! locally (AGENTS.md §2.2 — `cargo fmt` only).

use criterion::{black_box, criterion_group, criterion_main, Criterion};
use feather_dom::Document;
use feather_html::Parser;

fn fixture() -> String {
    let mut input = String::from("<!doctype html><html><head><title>Bench</title></head><body>");
    for i in 0..64 {
        input.push_str(&format!(
            "<!-- lane16 comment {i}: lorem ipsum dolor sit amet, consectetur -- with dashes --><p class=\"c{i}\">Text {i} &amp; more</p>"
        ));
    }
    input.push_str("</body></html>");
    input
}

fn bench_html_parse(c: &mut Criterion) {
    let input = fixture();
    // Warm parse + correctness anchor: skeleton, title, and a late
    // paragraph must survive the optimized comment scan.
    let mut doc = Document::new();
    let stats = Parser::new()
        .parse(black_box(&input), &mut doc)
        .expect("bench warm parse");
    assert!(stats.elements > 100, "fixture elements: {stats:?}");
    assert_eq!(doc.title().as_deref(), Some("Bench"));
    assert!(doc.dump().contains("\"Text 63 & more\""), "dump tail");

    c.bench_function("html_parse_comment_heavy", |b| {
        b.iter(|| {
            let mut doc = Document::new();
            let stats = Parser::new()
                .parse(black_box(&input), &mut doc)
                .expect("bench parse");
            black_box(stats);
            black_box(doc.title());
        });
    });
}

criterion_group!(benches, bench_html_parse);
criterion_main!(benches);
