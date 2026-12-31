// Fuzz target: HTML tokenizer + tree builder (W-0024, X4, FR-A1).
// Invariant: never panic, never OOM, on arbitrary input bytes (SECURITY §4).
// Crashes become regression corpus entries before the fix merges
// (TEST-STRATEGY §4).
//
// Exercises the real public parser: `feather_html::parse_bytes` decodes
// arbitrary bytes lossily to UTF-8 and runs the WHATWG recovery path into
// a fresh `feather_dom::Document`, so every tokenizer/tree-builder state is
// reachable from fuzz input.

#![no_main]

use feather_dom::Document;
use feather_html::Parser;
use libfuzzer_sys::fuzz_target;

/// Default parser input cap (SECURITY §4: ≤10 MB), so the fuzzer's own
/// corpus growth cannot turn a single case into an OOM.
const MAX_INPUT_BYTES: usize = 10 * 1024 * 1024;

fuzz_target!(|data: &[u8]| {
    if data.len() > MAX_INPUT_BYTES {
        return;
    }
    let mut doc = Document::new();
    let _ = Parser::new().parse_bytes(data, &mut doc);
});
