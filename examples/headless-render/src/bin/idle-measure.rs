//! `feather-idle-measure` — settled-idle RSS + idle-CPU measurement
//! (PERFORMANCE §3/§4, X3 leg).
//!
//! Loads a static page through the public API, settles 5 s, then
//! reports `/proc/self/status` VmRSS and utime+stime over a 5 s idle
//! window. Engine-attributable RSS (PERFORMANCE §3) = settled-after-
//! page minus settled-empty, sampled after the rendered frame is
//! dropped and the allocator is trimmed.

// Harness-only FFI (malloc_trim); engine crates keep forbid(unsafe_code).
#![allow(unsafe_code)]

use std::time::{Duration, Instant};

/// Return free heap pages to the OS (glibc `malloc_trim` via FFI in
/// the harness only — engine crates stay `forbid(unsafe_code)`).
/// Without this, settled RSS measures allocator retention, not
/// engine retention.
#[allow(unsafe_code)]
fn trim_allocator() {
    extern "C" {
        fn malloc_trim(pad: usize) -> i32;
    }
    // SAFETY: malloc_trim(0) is a documented no-op-safe call.
    unsafe {
        let _ = malloc_trim(0);
    }
}

fn vm_rss_kb() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            return rest
                .split_whitespace()
                .next()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
        }
    }
    0
}

fn cpu_ticks() -> u64 {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    let fields: Vec<&str> = stat.split_whitespace().collect();
    // utime=field14, stime=field15 (1-based) → idx 13,14.
    let utime: u64 = fields.get(13).and_then(|v| v.parse().ok()).unwrap_or(0);
    let stime: u64 = fields.get(14).and_then(|v| v.parse().ok()).unwrap_or(0);
    utime + stime
}

fn main() {
    let html = std::env::args().nth(1).unwrap_or_else(|| {
        "<!doctype html><title>Idle</title><h1>settled</h1><p>static page</p>".to_owned()
    });
    println!("idle-measure: startup VmRSS = {} KB", vm_rss_kb());
    let mut headless = feather_webview::HeadlessWebView::new((800, 600));
    // Empty-window baseline: engine constructed, no page.
    std::thread::sleep(Duration::from_secs(2));
    trim_allocator();
    let empty_kb = vm_rss_kb();
    let start = Instant::now();
    let (w, h, rgba) = headless.load_and_render(&html).expect("render");
    let wall = start.elapsed();
    println!(
        "idle-measure: rendered {}x{} ({} bytes) in {:?}",
        w,
        h,
        rgba.len(),
        wall
    );
    // Settle 2 s, drop the rendered frame (host-surface retention),
    // trim the allocator, then sample settled RSS + 5 s idle CPU.
    drop(rgba);
    std::thread::sleep(Duration::from_secs(2));
    trim_allocator();
    let settled_kb = vm_rss_kb();
    let c0 = cpu_ticks();
    std::thread::sleep(Duration::from_secs(5));
    let c1 = cpu_ticks();
    let idle_cpu_pct = ((c1.saturating_sub(c0)) as f64) * 100.0 / 500.0;
    let engine_kb = settled_kb.saturating_sub(empty_kb);
    println!(
        "IDLE_MEASURE settled_rss_kb={settled_kb} empty_rss_kb={empty_kb} engine_attributable_kb={engine_kb} idle_cpu_pct={idle_cpu_pct:.2} wall_ms={}",
        wall.as_millis()
    );
}
