# Fuzz targets

`cargo-fuzz` targets (W-0024, CI-CD §2, TEST-STRATEGY §2): html, css, url
parsers. Invariant: **no panic, no OOM** on arbitrary input (SECURITY).
Runs are scheduled (nightly short runs), never per-PR full runs.
Crashers become regression corpus entries under `engine/tests/` before
the fix merges (TEST-STRATEGY §4).

Run (CI only — AGENTS §2.2 forbids local cargo runs beyond `cargo fmt`):
`cargo fuzz run html` / `css` / `url` on the nightly job.
