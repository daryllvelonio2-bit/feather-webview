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
| `css/crash-6f2db633845d9caa4b1c9ab86ed5b265294655c9.txt` | `css` (`feather_css::parse_stylesheet`) | 2026-12-31, nightly fuzz run 52892721470 / job 163748396333 | `40 29 ff cd b8 7b` (6 bytes) → lossy `@)\u{FFFD}\u{0378}{` | `prelude[..6]` prefix test sliced mid-codepoint (byte 6 inside U+0378) → panic; replaced fixed-length slices with byte-wise `strip_ascii_case_insensitive_prefix`/`_suffix` (also used for `calc(`, fixing the same class) and reject non-ASCII hex colors before slicing. Regression test: `fuzz_regression_non_ascii_at_rule_prelude` in `engine/feather-css/src/lib.rs`. |
| `css/crash-9c880404c3288bbac3f60cbcbbb95505d340360f.txt` | `css` (`feather_css::parse_stylesheet`) | 2026-12-31, nightly fuzz run 52893578946 / job 163751251067 | `40 27 a4 ad ad` + `5c`×11 → lossy `@'\u{FFFD}\u{FFFD}\u{FFFD}` + 11 backslashes | `skip_css_string` did `i += 2` on a trailing backslash without clamping, returning len + 1 → `&css[start..i]` out-of-bounds panic (index 23 of 22). Clamped escape advance to `bytes.len()`. Regression test: `fuzz_regression_unterminated_string_trailing_backslash` in `engine/feather-css/src/lib.rs`. |
| `css/crash-6958621a3860e3f829efc0d6c164d74268e16c14.txt` | `css` (`feather_css::parse_selector_list`) | 2026-12-31, nightly fuzz run 52894763139 / job 163755151936 | reduced from the 79-byte fuzzer input `5b 7e 09 09 c2 85 … 7b` to minimal `[x=y\u{0085}i]{color:red}` | Attribute-selector case flag preceded by U+0085 (2-byte whitespace): `val.rfind(whitespace)` returned byte offset 1, then `val[sp + 1..]` sliced inside U+0085 (panic at lib.rs:3195, "start byte index 22 is not a char boundary"). Fixed by finding the whitespace with `char_indices().rev()` and adding `len_utf8()`. Regression test: `fuzz_regression_attribute_value_non_ascii_whitespace_flag` in `engine/feather-css/src/lib.rs`. |
