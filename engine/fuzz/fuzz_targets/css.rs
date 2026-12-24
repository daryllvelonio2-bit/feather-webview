// Fuzz target: css parser (W-0024).
// Invariant: never panic, never OOM, on arbitrary input bytes.
// Crashes become regression corpus entries under engine/tests/.
//
// Foundation skeleton: the real parser lands with A3 (P0).

#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _ = feather_css::Error::Parse(format!("input {} bytes", data.len()));
});
