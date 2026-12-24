# Benchmarks

Micro-benchmarks (TEST-STRATEGY §6): html parse, css cascade, layout,
paint, text measure. Results archived per release under
`results/<date>-<commit>/`. >20% median regression = review flag in PR.

Foundation state (W-0025): `feather-benches` crate + public-API smoke
bench (`benches/engine_smoke.rs`). Per-subsystem benches land with
features A1–A8 (P0). All bench runs happen in CI only (AGENTS §2.2).
