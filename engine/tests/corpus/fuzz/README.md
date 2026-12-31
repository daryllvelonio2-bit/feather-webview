# Fuzz crasher regression corpus (X4)

Crashers found by the nightly cargo-fuzz targets (`engine/fuzz/`) are kept
here as permanent regression inputs before the fix merges (TEST-STRATEGY §4,
AGENTS.md §6). Each entry is exercised by a unit test in the owning crate so
every PR CI run replays it (not only the nightly fuzz schedule).

Byte entries are stored as the lossy-UTF-8 text the fuzz targets feed to the
parsers; the original raw fuzzer bytes are recorded here.

| File | Target | Found | Original raw bytes | Cause |
|---|---|---|---|---|
| `css/crash-5953d6866e525bc5cb1533a5ad7a0c9d8749666b.txt` | `css` (`feather_css::parse_stylesheet`) | 2026-12-31, nightly fuzz run 52885240179 / job 163723611852 | `40 ff 40 0a 7b` (5 bytes) → lossy `@\u{FFFD}@\n{` | Unclosed at-rule block at EOF with empty body sliced `block_start..i.saturating_sub(1)` (7..6) → panic; fixed to run to EOF when `depth > 0`. Regression test: `fuzz_regression_unclosed_at_rule_block_at_eof` in `engine/feather-css/src/lib.rs`. |
