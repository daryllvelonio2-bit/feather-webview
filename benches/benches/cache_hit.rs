#![cfg_attr(not(test), allow(clippy::unwrap_used, clippy::expect_used))]
//! C3 HTTP cache-hit benchmark (speedup lane 10, FR-C3 cache leg).
//!
//! Measures the serving path only: a warm entry in a full-size cache
//! (256 entries, the default caps) served repeatedly. Setup runs
//! once over a loopback fixture (same `TcpListener` shape as
//! `engine/feather-net/tests/http_cache.rs`, no external network);
//! each iteration is one cache-hit `Loader::get` — no network, no
//! revalidation. The head entry is found last (entries are stored
//! in insertion order, hit target inserted first), so the scan is
//! the worst case for the 256-entry cap, not a cherry-picked one.
//!
//! Run via the nightly `bench-smoke` job
//! (`cargo bench -p feather-benches --bench cache_hit`); never
//! locally (AGENTS.md §2.2 — `cargo fmt` only). The fixture asserts
//! the second fetch is actually served from cache, so a silent
//! cache miss cannot masquerade as a fast hit.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use criterion::{black_box, criterion_group, criterion_main, Criterion};
use feather_net::{ClientOptions, Loader};

/// Entries stored between the hit target and the tail, keeping the
/// cache at the default 256-entry cap (target + fillers).
const FILLER_COUNT: usize = 255;

fn serve_once_cacheable(listener: TcpListener, hits: Arc<AtomicUsize>) {
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
            let mut buf = vec![0u8; 8192];
            let Ok(n) = stream.read(&mut buf) else {
                continue;
            };
            let text = String::from_utf8_lossy(&buf[..n]).into_owned();
            let path = text.split_whitespace().nth(1).unwrap_or("").to_owned();
            hits.fetch_add(1, Ordering::SeqCst);
            let body: Vec<u8> = if path == "/target" {
                b"bench-target".to_vec()
            } else {
                b"x".to_vec()
            };
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nCache-Control: max-age=3600\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.write_all(&body);
            let _ = stream.flush();
        }
    });
}

fn bench_cache_hit(c: &mut Criterion) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind fixture");
    let port = listener.local_addr().expect("local addr").port();
    let hits = Arc::new(AtomicUsize::new(0));
    serve_once_cacheable(listener, Arc::clone(&hits));

    let mut loader = Loader::new(ClientOptions {
        timeout: Duration::from_secs(30),
        ..ClientOptions::default()
    });
    // Target first: the hit scan walks the whole store to reach it.
    let target = format!("http://127.0.0.1:{port}/target");
    let first = loader.get(&target).expect("bench populate target");
    assert!(!first.from_cache, "populate must come from the network");
    for i in 0..FILLER_COUNT {
        let url = format!("http://127.0.0.1:{port}/filler-{i}");
        loader.get(&url).expect("bench populate filler");
    }
    let warm = loader.get(&target).expect("bench warm hit");
    assert!(warm.from_cache, "warm load must be a cache hit");
    let hits_before = hits.load(Ordering::SeqCst);

    c.bench_function("http_cache_hit_full_store", |b| {
        b.iter(|| {
            let hit = loader.get(black_box(&target)).expect("bench cache hit");
            assert!(hit.from_cache, "bench hit regressed to a network fetch");
            black_box(&hit.body);
        });
    });
    assert_eq!(
        hits.load(Ordering::SeqCst),
        hits_before,
        "bench iterations must not touch the network"
    );
}

criterion_group!(benches, bench_cache_hit);
criterion_main!(benches);
