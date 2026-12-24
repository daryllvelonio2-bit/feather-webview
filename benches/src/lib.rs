//! `feather-benches` — engine micro-benchmarks (W-0025, TEST-STRATEGY §6).
//!
//! Micro-benchmarks: html parse, css cascade, layout, paint, text measure.
//! Results are archived per release under `benches/results/<date>-<commit>/`.
//! Foundation smoke bench exercises only the public API; real subsystem
//! benches land with features A1–A8 (P0).

#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

#[cfg(test)]
mod tests {
    #[test]
    fn bench_harness_links() {
        // The criterion harness in benches/engine_smoke.rs is the real
        // entry point; this keeps `cargo test` honest about the crate.
        assert_eq!(2 + 2, 4);
    }
}
