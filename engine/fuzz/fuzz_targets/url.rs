// Fuzz target: URL parsing (W-0024).
// Invariant: never panic, never OOM, on arbitrary input bytes.
// Crashes become regression corpus entries under engine/tests/.
//
// Foundation skeleton: WHATWG URL parsing lands with C4 (P0/P2) behind
// `feather-webview`; until then this target exercises the no-panic link.

#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    // Exercise lossy string handling the future URL parser will consume.
    let text = String::from_utf8_lossy(data);
    let _ = text.trim();
});
