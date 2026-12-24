// Fuzz target: html parser (W-0024).
// Invariant: never panic, never OOM, on arbitrary input bytes.
// Crashes become regression corpus entries under engine/tests/.
//
// Foundation skeleton: the real `Parser::parse` lands with A1 (P0); this
// target is kept compiling and exercising the crate's public surface so
// the nightly fuzz job (CI-CD §2) can run from day one.

#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    // Cheap liveness probe until A1: ensure the crate links and the
    // error type is constructible from arbitrary bytes.
    let _ = feather_html::Error::Encoding(format!("input {} bytes", data.len()));
    let _ = feather_html::ParseStats {
        bytes: data.len(),
    };
});
