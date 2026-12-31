// Fuzz target: CSS stylesheet parser (W-0024, X4, FR-A2).
// Invariant: never panic, never OOM, on arbitrary input bytes (SECURITY §4).
// Crashes become regression corpus entries before the fix merges
// (TEST-STRATEGY §4).
//
// Exercises the real public parser: `feather_css::parse_stylesheet` over a
// lossy-UTF-8 string at a fixed viewport width, covering rule/declaration,
// selector and value parsing through the same entry point the engine uses.

#![no_main]

use feather_css::parse_stylesheet;
use libfuzzer_sys::fuzz_target;

/// Default parser input cap (SECURITY §4: ≤10 MB).
const MAX_INPUT_BYTES: usize = 10 * 1024 * 1024;
/// Representative mobile viewport width for viewport-relative CSS units.
const VIEWPORT_WIDTH: u32 = 360;

fuzz_target!(|data: &[u8]| {
    if data.len() > MAX_INPUT_BYTES {
        return;
    }
    let text = String::from_utf8_lossy(data);
    let _ = parse_stylesheet(&text, VIEWPORT_WIDTH);
});
