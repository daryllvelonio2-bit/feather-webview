// Fuzz target: URL parsing + resolution (W-0024, X4, FR-C1).
// Invariant: never panic, never OOM, on arbitrary input bytes (SECURITY §4).
// Crashes become regression corpus entries before the fix merges
// (TEST-STRATEGY §4).
//
// Exercises the engine's public URL surface in `feather-net`:
// `parse_http_url` (absolute http/https validation) and `resolve_url`
// (WHATWG reference resolution against a fixed base, fragment stripped).

#![no_main]

use feather_net::{parse_http_url, resolve_url};
use libfuzzer_sys::fuzz_target;

/// Default parser input cap (SECURITY §4: ≤10 MB).
const MAX_INPUT_BYTES: usize = 10 * 1024 * 1024;
/// Fixed base for the relative-reference path.
const BASE: &str = "https://example.com/dir/page.html?q=1";

fuzz_target!(|data: &[u8]| {
    if data.len() > MAX_INPUT_BYTES {
        return;
    }
    let text = String::from_utf8_lossy(data);
    let _ = parse_http_url(&text);
    let _ = resolve_url(BASE, &text);
});
