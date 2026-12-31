# Fuzz targets

`cargo-fuzz` targets (W-0024, H1, X4; CI-CD §2, TEST-STRATEGY §2):
`html`, `css`, `url`. Invariant: **no panic, no OOM** on arbitrary input
(SECURITY §4). Inputs are capped at the default 10 MB parser limit so the
fuzzer cannot turn corpus growth into an OOM.

| Target | Crate | Entry point exercised |
|---|---|---|
| `html` | `feather-html` + `feather-dom` | `Parser::parse_bytes` (lossy UTF-8 → tokenizer + tree builder) |
| `css` | `feather-css` | `parse_stylesheet` at a fixed 360px viewport |
| `url` | `feather-net` | `parse_http_url` and `resolve_url` against a fixed base |

Runs are scheduled (nightly short runs, 60 s per target), never per-PR full
runs. Crashers become regression corpus entries under
`engine/tests/corpus/fuzz/` (with provenance) and an owning-crate unit test
before the fix merges (TEST-STRATEGY §4); crash artifacts stay local
(`engine/fuzz/artifacts/` is gitignored). The crate is excluded from the
workspace (`Cargo.toml` `exclude = ["engine/fuzz"]`) and is built only by
the nightly `fuzz` job with a nightly toolchain (cargo-fuzz needs nightly +
sanitizer runtime).

Run (CI only — AGENTS.md §2.2 forbids local cargo runs beyond `cargo fmt`):
`RUSTUP_TOOLCHAIN=nightly cargo fuzz run --fuzz-dir engine/fuzz --target "$(rustc -vV | sed -n 's/^host: //p')" html` /
`css` / `url` from the repository root (`--fuzz-dir` is required because
cargo-fuzz otherwise looks for `<workspace>/fuzz/Cargo.toml`), or dispatch
the Nightly workflow.
