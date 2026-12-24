#![cfg_attr(not(test), allow(clippy::unwrap_used, clippy::expect_used))]
//! Engine smoke benchmark (W-0025): public-API load + offscreen render.
//!
//! Real per-subsystem benches (html parse / css cascade / layout / paint /
//! text measure) replace this smoke bench as features A1–A8 land.

use criterion::{black_box, criterion_group, criterion_main, Criterion};
use feather_webview::HeadlessWebView;

const FIXTURE: &str =
    "<!doctype html><title>Bench</title><h1>Feather</h1><p>10k-node-ish smoke page.</p>";

fn bench_load_and_render(c: &mut Criterion) {
    c.bench_function("load_html_and_render_offscreen", |b| {
        b.iter(|| {
            let mut headless = HeadlessWebView::new((800, 600));
            let rendered = headless
                .load_and_render(black_box(FIXTURE))
                .expect("bench render");
            black_box(rendered);
        });
    });
}

criterion_group!(benches, bench_load_and_render);
criterion_main!(benches);
