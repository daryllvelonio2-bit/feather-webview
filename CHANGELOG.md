# Changelog

All notable changes to Feather are documented here (Keep a Changelog format).
Engine (`engine/`) and browser (`browser/`) version independently — see
RELEASE.md.

## [Unreleased]
### Fixed
- **CI `audit` permissions + nightly `fuzz` harness restored (fix/ci-audit-and-nightly-fuzz, X4/X6/X7 — CI pending):**
  - `.github/workflows/ci.yml`: the `audit` job now grants
    `permissions: contents: read` + `checks: write`, so
    `rustsec/audit-check@v2` can publish its check run instead of failing
    with `Resource not accessible by integration` (job 163206295551 log:
    audit itself found 0 vulnerabilities, 2 informational unmaintained
    warnings for `paste` / `ttf-parser`). The following `cargo deny`
    step can now run.
  - `.github/workflows/nightly.yml`: the `fuzz` job installs a nightly
    toolchain (`rustup toolchain install nightly --profile minimal`) and
    runs the targets with `RUSTUP_TOOLCHAIN=nightly` (overrides the
    1.91.0 pin in `rust-toolchain.toml`); cargo-fuzz needs nightly. The
    cargo-fuzz install now uses `taiki-e/install-action@v2` with
    `tool: cargo-fuzz` — the old `@cargo-fuzz` tag silently installed
    nothing (`##[warning]no tool specified`, then `error: no such
    command: fuzz`). Fuzz runs pass `--fuzz-dir engine/fuzz`, since
    cargo-fuzz otherwise expects `<workspace>/fuzz/Cargo.toml`
    (`error: could not read the manifest file: .../fuzz/Cargo.toml`).
    The loop also passes the runner's `gnu` host triple via `--target`
    (job 163722264269 log: the prebuilt cargo-fuzz binary defaulted
    `--target` to `x86_64-unknown-linux-musl`, where ASan is incompatible
    with static libc and `core` was not installed).
  - `engine/fuzz/` restored (removed in 7d09e98 with the desktop shell):
    real cargo-fuzz targets replacing the P0 link-only skeletons —
    `html` (`feather_html::Parser::parse_bytes` into `feather_dom::Document`),
    `css` (`feather_css::parse_stylesheet` at 360px), `url`
    (`feather_net::parse_http_url` + `resolve_url`), each capped at the
    10 MB default parser input cap; invariant = no panic, no OOM
    (SECURITY §4, TEST-STRATEGY §2). Crate stays workspace-excluded and
    is built only by nightly `fuzz`.
  - **Fuzz-found CSS panics fixed (X4/F1 bug):** on its first real runs
    the `css` target crashed four times and all are fixed with regression
    corpus entries under `engine/tests/corpus/fuzz/css/` replayed every
    PR:
    1. bytes `40 ff 40 0a 7b` (lossy `@\u{FFFD}@\n{`): an at-rule block
       left open at EOF with an empty body sliced
       `&css[block_start..i.saturating_sub(1)]` (range 7..6) and panicked
       ("byte range starts at 7 but ends at 6"). Unclosed at-rule blocks
       now run to EOF (`block_end = if depth == 0 { i - 1 } else { i }`).
    2. bytes `40 29 ff cd b8 7b` (lossy `@)\u{FFFD}\u{0378}{`):
       `prelude[..6]` sliced mid-codepoint (byte 6 inside U+0378) and
       panicked ("end byte index 6 is not a char boundary"). Fixed-length
       ASCII prefix slices were replaced by byte-wise
       `strip_ascii_case_insensitive_prefix`/`_suffix` (also `calc(`),
       and `parse_color` rejects non-ASCII hex before slicing.
    3. bytes `40 27 a4 ad ad` + 11×`5c` (lossy `@'` + 3×U+FFFD + 11
       backslashes, unterminated string): `skip_css_string` advanced
       `i += 2` past EOF on the trailing backslash and returned len + 1,
       so `&css[start..i]` panicked (index 23 out of bounds for len 22).
       Escape advance is now clamped to `bytes.len()`.
    4. attribute-selector case flag preceded by U+0085 (2-byte whitespace,
       reduced from the 79-byte fuzzer input): `val.rfind(whitespace)`
       returned the char's byte offset and `val[sp + 1..]` sliced inside
       U+0085 (panic at lib.rs:3195, "start byte index 22 is not a char
       boundary"). Fixed with `char_indices().rev().find(...)` plus
       `len_utf8()`.
    Regression tests: `fuzz_regression_unclosed_at_rule_block_at_eof`,
    `fuzz_regression_non_ascii_at_rule_prelude`,
    `fuzz_regression_unterminated_string_trailing_backslash`, and
    `fuzz_regression_attribute_value_non_ascii_whitespace_flag` in
    `engine/feather-css/src/lib.rs`.
### Added
- **X3/C3-F3 borrowed top-host + pre-sized cookie join leg (lane 57, lane57-perf-usability, IN_PROGRESS — pending CI, E-055):**
  `feather-net` `CookieJar::set_from_headers` / `cookie_header_for`
  now lend the borrowed `host_str()` slice as the first-party
  top-site (no owned `String` copy per store/send; the
  `allow_third_party` callee never reads it), the send join is one
  pre-sized `String` (exact `name=value` + separator length), and
  `captured_secondary` builds an exact-size `Vec`. Stored fields,
  send decisions, longest-path-first header bytes, and vary
  entries are byte-identical (FR-C3, FR-X2 lossless; pin
  `cookie_lane57_borrowed_top_host_and_presized_join_lossless`).
  No public API change. Rows C3/F3/X3 stay IN_PROGRESS — no PASS
  claimed. CI-only verification (no local builds per AGENTS.md
  §2.2; `cargo fmt` only). Off `origin/main` 07f0a61 (#98 lane-49
  merged); disjoint from open #101 lane52 (storage) and #105 lane56
  (inline flush).
- **X3/A7/G3 borrowed recompute/image-recollect leg (lane 60, lane60-perf-usability, IN_PROGRESS — pending CI, E-059):**
  `feather-webview` `recompute_styles` (runtime `set_text_scale` /
  `set_min_font_size`) and the JS-adopt image recollect now borrow
  the retained `document`/`stylesheet_snapshot` in place instead of
  deep-cloning the stylesheet (`stylesheet_snapshot.clone()` copied
  every rule + keyframe) and the whole arena
  (`clone_without_listeners()` per node) just to hand read-only
  views to `compute_styles`/`collect_images` — two full copies per
  text-scale change for no mutation of either source. `styles` is a
  disjoint field, so both borrows are field splits. Computed styles,
  intrinsic `<img>` size hints, and decoded-image bytes are
  identical (FR-G3, FR-X2 lossless; pin test
  `lane60_recompute_styles_borrowed_lossless`). Rows A7 stays PASS
  (follow-up note), G3/X3 stay IN_PROGRESS — no PASS claimed.
  CI-only verification (no local builds per AGENTS.md §2.2;
  `cargo fmt` only). Off `origin/main` ce2eaf8 (#101 lane-52 merged).
  CI pending at writing — **NOT verified**.
- **X3/A4 inline-text streaming leg (lane 58, lane58-perf-usability, IN_PROGRESS — pending CI, E-055):**
  `feather-layout` inline runs stream each inline element's subtree
  text straight into the line buffer via `append_text_content`
  (lane 38) instead of allocating a throwaway
  `text_content(child_id)` `String` per inline element and copying
  it in — the separator-space condition probes the
  allocation-free `text_content_len` (newly `pub`, additive only).
  Pushed bytes, join spaces, and node tracking are byte-identical
  (FR-A3, FR-X2 lossless; pin test
  `lane58_inline_text_streams_lossless`: nested inline joins,
  empty inline elements, wrap across inline boundaries). Rows A4
  stays PASS (follow-up note), X3 stays IN_PROGRESS — no PASS
  merged). Prior head: none (fresh leg).
- **X3/C3-F3 borrowed loader-key + top-host leg (lane 59, lane59-perf-usability, IN_PROGRESS — pending CI, E-061; renumbered E-056→E-057→E-061 after main E-056 lane-56/E-057 lane-57/E-058 lane-58/E-059 lane-60/E-060 lane-60):**
  `feather-net` cache/redirect keys now compare a parsed `Url` to
  stored keys in place (`url_str_equals_without_fragment`: the
  first `#` in the serialized URL is the fragment delimiter, since
  raw `#` in path/query is percent-encoded) instead of cloning the
  whole `Url` and reserializing (`clone` + `set_fragment(None)` +
  `to_string()`) per cache get, validator peek, 304 peek, redirect
  hop, and revalidation removal; `strip_fragment` itself becomes a
  borrowed-prefix copy with no `Url` clone. The chain top-host and
  the jar's first-party `set_from_headers`/`cookie_header_for`
  wrappers borrow the host instead of building owned `String`
  copies that the allow path never reads. Cache hit/stale/304,
  redirect-loop, final-URL, and cookie store/send behavior are
  byte-identical (FR-C3, FR-F3, FR-X2 lossless; pin test
  `lane59_borrowed_fragment_key_and_top_host_lossless`). Rows
  C3/F3/X3 stay IN_PROGRESS — no PASS claimed. CI-only
  verification (no local builds per AGENTS.md §2.2; `cargo fmt`
  only). Off `origin/main` ce2eaf8 (#101 lane-52 merged).
- **X3/A3 stylesheet-snapshot move leg (lane 54, lane54-perf-usability, IN_PROGRESS — pending CI, E-053; renumbered E-051→E-053 after main E-051 lane-55/E-052 lane-53):**
  `feather-webview` `load_html` now moves the freshly parsed
  `Stylesheet` into the retained `stylesheet_snapshot` field
  instead of deep-cloning it (`stylesheet_snapshot.clone()`
  copied every rule + keyframe into a second local copy read only
  once more, on the JS-adopt recompute). Pre-script, JS-adopted,
  and eval cascades all borrow the retained field — the single
  source every later recompute (eval, event-loop turn, scheme/
  contrast switch, text-scale) already read. Retained `css_text`
  untouched; no public API change. Cascades are byte-identical
  (same parsed sheet, FR-A2, FR-X2 lossless; pin test
  `lane54_stylesheet_snapshot_move_lossless`). Rows A3 stays PASS
  (follow-up note), X3 stays IN_PROGRESS — no PASS claimed.
  CI-only verification (no local builds per AGENTS.md §2.2;
  `cargo fmt` only). Off `origin/main` 9506354 (#100 lane-51 merged); rebased onto
  `origin/main` 205bac0 (#103 lane-55 + #102 lane-53 merged) — fix
  commit c93e458 (clippy lifetimes + eval-adoption pin) kept on
  top. Prior head 18ffc7d CI run 51891599460 FAILED (clippy
  needless_lifetimes x2 + pin test) — **NOT verified**.
- **A4/A5/X3 inline-element text streaming leg (lane 56, lane56-perf-usability, IN_PROGRESS — pending CI, E-055; renumbered E-054→E-055 after main E-054 lane-49 #98):**
  `feather-layout`'s inline flush no longer builds a throwaway
  `text_content` String for every inline element on every layout
  just to copy it into the flush buffer: it streams the subtree's
  text straight into `inline_text` via the existing
  `Document::append_text_content` (lane 38 streaming form) and
  uses its appended-byte count for the separator rule — one
  space iff the buffer was non-empty and the appended text is
  non-empty (the speculative separator is popped when the
  element contributes no text, exactly restoring the legacy
  buffer). Document-order bytes, nested-inline flattening,
  greedy line packing, and float bounds are unchanged
  (FR-A3, FR-X2 lossless; pin test
  `lane56_inline_element_text_streaming_lossless`). No public
  API change (doc-comment on `append_text_content` only). Rows
  A4/A5 stay PASS (follow-up notes), X3 stays IN_PROGRESS — no
  PASS claimed. CI-only verification (no local builds per
  AGENTS.md §2.2; `cargo fmt` only).
- **X3/C3-F3 registrable-domain single-allocation fallback leg (lane 55, lane55-perf-usability, IN_PROGRESS — pending CI, E-051):**
  `feather-net` `registrable_domain`'s empty-label fallback (the
  shapes lane 17's borrowed `registrable_range` declines: `a..b`,
  leading/trailing dots) no longer lowercases the whole host into
  a throwaway copy and collects a label `Vec` per call: one
  borrowed byte scan keeps only the last two non-empty label
  ranges, and the single result is one pre-sized `String` with
  ASCII-lowercase pushed char-wise (length/non-ASCII preserving,
  exactly like `to_ascii_lowercase` on the joined slice).
  Empty/single-label/IP-literal results lowercase the borrowed
  trimmed slice directly; the lane-17 plain path is untouched.
  `same_site`'s allocating fallback (per-cookie/per-subresource
  F3 hot path) drops from whole-host copy + Vec + `format!` per
  side to one pre-sized allocation per side. Results are
  byte-identical incl. uppercase empty-label and non-ASCII
  shapes (FR-C3, FR-X2 lossless; pinned vs the lane-17 oracle
  in the same unit test). No public API change. Rows C3/F3/X3
  stay IN_PROGRESS — no PASS claimed. CI-only verification (no
  local builds per AGENTS.md §2.2; `cargo fmt` only).- **A8/X3 paint in-place translate/scale leg (lane 51, lane51-perf-usability, IN_PROGRESS — pending CI, E-050; renumbered E-048→E-050 after main E-049 lane-48):**
  `feather-paint` `translated`/`scaled` now mutate the owned
  `PaintList` ops in place (scroll shift / D6 zoom) instead of
  allocating a fresh `Vec<PaintOp>` and rebuilding every op on
  every re-render — `scaled` then `translated` ran twice per
  `render_offscreen` and per PDF print, each pass paying a
  `Vec::with_capacity` allocation plus a full move/rebuild of
  every op (incl. the boxed inner op of `Transformed`). In-place
  field updates are byte-identical: same f32 arithmetic in the
  same order, `TextRun.text`/`Image.src`/colors untouched, the
  `Transformed` inner op untouched (only its outer affine is
  precomposed, exactly as before) (FR-A7, FR-D5, FR-X2 lossless;
  pin test `lane51_translated_scaled_in_place_lossless`). No
  public API change. Rows A8 stays PASS (follow-up note), A9/X3
  stay IN_PROGRESS — no PASS claimed. CI-only verification (no
  local builds per AGENTS.md §2.2; `cargo fmt` only).
  Rebased 2026-12-26 onto `origin/main` 80fd4ee (#97 lane-48 feather-net borrowed Domain-probe merged; TEST-RECORDS dashboard/X3 conflicts unioned keeping lane-48 E-049 + lane-51 renumbered E-048→E-050; feather-paint code auto-merged, no code conflict — paint code unchanged in substance, feather-net = main #97 untouched). Prior head 259c73a CI run 51889788746 SUCCESS — NOT cited for this rebased head. Rows A8 stays PASS, A9/X3 stay IN_PROGRESS — no PASS claimed. CI **NOT verified**.
- **X3/A3 UA-once + element-position leg (lane 53, lane53-perf-usability, IN_PROGRESS — pending CI, E-052; renumbered E-050→E-052 after main E-050 lane-51/E-051 lane-55):**
  `feather-css` `compute_styles` no longer re-parses the constant
  `UA_STYLESHEET` on every cascade (load, zoom/text-scale
  recomputes, find-highlight re-style): `ua_stylesheet()` parses it
  once per process behind `OnceLock` and the cascade only reads
  the shared sheet (no `@media` in the constant, so the parse is
  identical at every viewport width; no `unsafe`, no public API
  change). Same leg: `:first-child`/`:last-child`/`:nth-child`
  now count element siblings in place via `element_position`
  instead of collecting a fresh `Vec<NodeId>` per pseudo check
  (cascade matches every element × rule). Computed styles and
  match decisions byte-identical incl. text-node siblings skipped,
  all `nth` forms, and non-element subjects (FR-A2, FR-X2
  lossless; pin test `lane53_ua_once_and_pseudo_position_lossless`).
  Rows A3/X3 stay IN_PROGRESS — no PASS claimed. CI-only
  verification (no local builds per AGENTS.md §2.2; `cargo fmt`
  only).
  Rebased 2026-12-26 onto `origin/main` d87caa6 (#100 lane-51 + #103 lane-55 merged; TEST-RECORDS dashboard/X3 conflicts unioned keeping lane-51 E-050 + lane-55 E-051, lane-53 renumbered E-050→E-052; feather-css code auto-merged, no code conflict — css code unchanged in substance, feather-paint/feather-net = main #100/#103 untouched). Prior head 22c5172 CI run 51891115510 SUCCESS — NOT cited for this rebased head. Rows A3/X3 stay IN_PROGRESS — no PASS claimed. CI **NOT verified**.
- **B7/X3 Web Storage usage-cache + borrowed-persist leg (lane 52, lane52-perf-usability, IN_PROGRESS — pending CI, E-055; renumbered E-050→E-054 after main E-050 lane-51/E-051 lane-55/E-052 lane-53/E-053 lane-54, then E-054→E-055 after main E-054 lane-49 #98 (07f0a61)):**
  `feather-js` `WebStorage` now maintains a private per-origin +
  local-total char-usage cache, adjusted by every bridge mutation
  (`storage_set`/`storage_remove`/`storage_clear`) and seeded via
  the new additive `WebStorage::from_maps` (cache-less struct
  literals rebuild lazily on first quota read). Quota projections
  in `storage_set` are O(1) instead of rescanning the whole area —
  and, for local writes, every origin — on every `setItem` (was
  O(area)+O(all-local) per write, O(n²) per burst); the overwritten
  entry's key+value chars are now subtracted symmetrically with
  the added key+value (legacy subtracted value-only). New additive
  host views `usage_of`/`local_total_usage`; `local`/`session`
  fields and `WebStorage::usage` retained. `feather-webview`
  `persist_local_storage` streams the live map straight to JSON
  text (`LocalStorageFile::to_text`, borrowed, BTreeMap order,
  per-string `serde_json` escaping) instead of cloning the whole
  map and building a second full `Value` tree (was 2× copies of
  all stored text per persist on every load/eval/close); on-disk
  bytes identical. Pins `lane52_web_storage_usage_cache_lossless`
  (cache == rescan after every mutation shape + exact 5M-boundary
  decisions) and `lane52_persist_text_byte_identical_and_map_survives_persist`
  (exact legacy bytes incl. escaping, live map intact, reload
  round-trip). FR-B7/FR-X2 lossless. Rows B7/X3 stay IN_PROGRESS
  — no PASS claimed. CI-only verification (no local builds per
  AGENTS.md §2.2; `cargo fmt` only). Re-rebased 2026-12-26 onto `origin/main` 07f0a61 (#98 lane-49 feather-css cascade borrowed-apply merged; TEST-RECORDS.md dashboard+X3 conflicts unioned keeping main lane-49 E-054, lane-52 renumbered E-054→E-055; feather-js/feather-webview storage code auto-merged, feather-css lane-49 code = main #98 untouched — no code conflict). Prior head e243169 CI run 51894302222 SUCCESS — NOT cited for this rebased head; follow-up CI **NOT verified**. Prior rebase onto 4981cd9 (#104 lane-54) unioned keeping lane-54 E-053, lane-52 renumbered E-050→E-054. Rows B7/X3 stay IN_PROGRESS — no PASS claimed.
- **X3/A3 cascade borrowed-apply leg (lane 50, lane50-perf-usability, IN_PROGRESS — pending CI, E-047):**
  `feather-css` `apply_declaration` now takes borrowed
  `property`/`value` `&str` slices (the logical→physical remapped
  property rides in a local `Cow` from `mapped_property_value`)
  instead of building an owned `Declaration` — property + value
  `String` copies — for every winning declaration in
  `compute_styles`. The remap was already borrowed (lane 27) but
  the owned copy re-allocated both strings on every winner,
  defeating it. Owned text is still retained exactly where the
  computed style must own it (`font-family`, `text-align`,
  `visibility`, `unicode-bidi`); all other arms read-only. No
  public API change (`Declaration` public struct untouched).
  Computed styles are byte-identical incl. logical border
  remaps and RTL flips (FR-A2, FR-X2 lossless; pin test
  `lane50_cascade_borrowed_apply_lossless`). Rows A3/X3 stay
  IN_PROGRESS — no PASS claimed. CI-only verification (no local
  builds per AGENTS.md §2.2; `cargo fmt` only).
- **X3 layout inline-flush wrap-prefix leg (lane 46, lane46-perf-usability, IN_PROGRESS — pending CI, E-048):**
  `feather-layout` inline flush no longer re-wraps all remaining
  text (`wrap_text` + `find` + clone) for every emitted line; it
  consumes only the first line via the new allocation-free
  `feather-text::wrap_first_line` borrowed slice (width + exact
  flag; multi-char separators reproduce the legacy single-space
  join). Greedy packing, widths, char-breaks, align offsets, and
  float bounds byte-identical (FR-X2 lossless; pin
  `lane46_inline_flush_wrap_first_line_lossless`). Additive public
  `wrap_first_line`; `wrap_text` untouched. Row X3 stays
  IN_PROGRESS — no PASS claimed. CI-only verification (no local
  builds per AGENTS.md §2.2; `cargo fmt` only).
  Re-rebased 2026-12-26 onto `origin/main` 51390d2 (#92 lane-43 feather-html byte-indexed tokenizer merged; prior rebase onto 0bc3923 (#99 lane-50); TEST-RECORDS dashboard/X3 conflicts unioned keeping lane-43 E-045 + lane-46 renumbered E-045→E-048; CHANGELOG/FUNCTIONAL-SPEC/`feather-layout`/`feather-text` auto-merged, no code conflict — layout/text wrap code unchanged in substance, HTML tokenizer kept). Row X3 stays IN_PROGRESS — no PASS claimed. CI **NOT verified**.
- **X3/C3-F3 cookie ingress probe leg (lane 48, lane48-perf-usability, IN_PROGRESS — pending CI, E-049):**
  `parse_set_cookie` no longer builds a throwaway probe
  `StoredCookie` cloning the `Domain` value (nor lowercases the
  request host into a copy the Domain path never used): a new
  bounded `domain_matches_str(host, domain, host_only)` over
  borrowed strings carries the exact §5.3 decision (lane-28
  ASCII-case-insensitive compares, dot-boundary byte suffix,
  IP-literal exact-only) and `domain_matches` delegates to it, so
  the proven send path is unchanged; the accepted domain's one
  lowercased copy moves straight into the store and the
  host-only path lowercases the borrowed host once at store
  time (FR-C3, FR-X2 lossless; pin test
  `cookie_lane48_borrowed_domain_probe_lossless`). No public API
  change. Rows C3/F3/X3 stay IN_PROGRESS — no PASS claimed.
  CI-only verification (no local builds per AGENTS.md §2.2;
  `cargo fmt` only).
  Rebased 2026-12-26 onto `origin/main` 51390d2 (#92 lane-43 feather-html merged; TEST-RECORDS dashboard/X3 conflicts unioned keeping lane-43 E-045 + lane48 E-049 (renumbered E-045→E-049); feather-net/feather-html code auto-merged, no code conflict). Rows C3/F3/X3 stay IN_PROGRESS — no PASS claimed; follow-up CI NOT verified. Re-rebased 2026-12-26 onto `origin/main` c7fc50e (#95 lane-46 feather-layout/text inline-flush wrap merged; CHANGELOG/TEST-RECORDS conflicts unioned keeping lane-46 E-048 + lane48 E-049 (renumbered E-048→E-049); feather-net code auto-merged, no code conflict). Rows C3/F3/X3 stay IN_PROGRESS — no PASS claimed; follow-up CI NOT verified.
- **X3 CSS cascade borrowed-apply leg (lane 49, lane49-perf-usability, IN_PROGRESS — pending CI, E-054; renumbered E-053→E-054 after main E-053 lane-54; duplicate of lane50 #99 merged on main, kept as rebase pin/union record):**
  `feather-css` `compute_styles` no longer builds an owned temp
  `Declaration` (`property.into_owned()` + `value.to_string()`) for
  every cascaded winner just to hand it to `apply_declaration`,
  which only ever reads the two strings: `apply_declaration` now
  takes borrowed `(property, value)` and the winner loop applies
  the lane-27 `mapped_property_value` pair in place. One fewer
  owned value copy per winner per element (plus the temp struct);
  cascaded, inherited, and logical-remapped results — backgrounds,
  borders, transforms/transitions/animations, box-shadow — are
  byte-identical (FR-A2/FR-A9, FR-X2 lossless; pin test
  `lane49_apply_declaration_borrowed_lossless`). No public API
  change (`apply_declaration` is crate-private). Rows A3 stays
  PASS as-is, A9/X3 stay IN_PROGRESS — no PASS claimed. CI-only
  verification (no local builds per AGENTS.md §2.2; `cargo fmt`
  only).
  Rebased 2026-12-26 onto `origin/main` c7fc50e (#95 lane-46 merged; prior rebase onto 0bc3923 (#99 lane-50) — duplicate borrowed-apply unioned, lane50 `&str` form + lane49 pin test kept). Row X3 stays IN_PROGRESS — no PASS claimed.
  Re-rebased 2026-12-26 onto `origin/main` 80fd4ee (#97 lane-48 feather-net borrowed Domain probe merged; prior rebase onto c7fc50e (#95 lane-46); CHANGELOG.md/TEST-RECORDS.md dashboard+X3/docs/01-product/FUNCTIONAL-SPEC.md conflicts unioned keeping lane-48 E-049 + lane49 renumbered E-049→E-050 after main E-049 lane-48; `engine/feather-css/src/lib.rs` auto-merged, no code conflict — lane49 pin test + doc tweak on top of lane50 borrowed-apply code). Row X3 stays IN_PROGRESS — no PASS claimed; follow-up CI NOT verified. Re-re-rebased 2026-12-26 onto `origin/main` 9506354 (#100 lane-51 feather-paint in-place translated/scaled merged; prior head 0432afb run 51890711957 SUCCESS — NOT cited for rebased head; TEST-RECORDS.md dashboard+X3/E-section conflicts unioned keeping main lane-51 E-050 + lane49 renumbered E-050→E-051 after main E-050 lane-51; `engine/feather-css/src/lib.rs` auto-merged, no code conflict — lane49 pin test on top of lane50 borrowed-apply code; feather-paint = main #100 untouched). Row X3 stays IN_PROGRESS — no PASS claimed; follow-up CI NOT verified.
  Re-re-re-rebased 2026-12-26 onto `origin/main` d87caa6 (#103 lane-55 feather-net registrable_domain single-allocation fallback merged; prior head c8f6d8f run 51891675272 SUCCESS — NOT cited for rebased head; TEST-RECORDS.md dashboard+X3/E-section conflicts unioned keeping main lane-55 E-051 + lane49 renumbered E-051→E-052 after main E-051 lane-55; `engine/feather-css/src/lib.rs` auto-merged, no code conflict — lane49 pin test on top of lane50 borrowed-apply code; feather-net = main #103 untouched). Row X3 stays IN_PROGRESS — no PASS claimed; follow-up CI NOT verified.
  Re-re-re-re-rebased 2026-12-26 onto `origin/main` 205bac0 (#102 lane-53 feather-css UA-sheet-once + element-position merged; prior head c605836 run 51892440512 SUCCESS — NOT cited for rebased head; TEST-RECORDS.md dashboard+X3/E-section conflicts unioned keeping main lane-53 E-052 + lane49 renumbered E-052→E-053 after main E-052 lane-53; `engine/feather-css/src/lib.rs` auto-merged, no code conflict — lane49 pin test on top of lane50 borrowed-apply + lane53 UA-once code; feather-css lane-53 code = main #102 kept). Row X3 stays IN_PROGRESS — no PASS claimed; follow-up CI NOT verified.
  Re-re-re-re-re-rebased 2026-12-26 onto `origin/main` 4981cd9 (#104 lane-54 feather-webview stylesheet-snapshot move merged; prior head 28262c9 run 51893155191 SUCCESS — NOT cited for rebased head; TEST-RECORDS.md dashboard+X3/A3/E-section conflicts unioned keeping main lane-54 E-053 + lane49 renumbered E-053→E-054 after main E-053 lane-54; `engine/feather-css/src/lib.rs` auto-merged, no code conflict — lane49 pin test on top of lane50 borrowed-apply + lane53 UA-once code; feather-webview lane-54 code = main #104 kept). Row X3 stays IN_PROGRESS — no PASS claimed; follow-up CI NOT verified.
- **X3 bidi/graphene slice leg (lane 45, lane45-perf-usability, IN_PROGRESS — pending CI, E-044):**
  `feather-text` `directional_runs` / `visual_runs` and
  `grapheme_clusters` no longer reserve `text.len()` capacity for
  *every* run/cluster (multi-run n-char text retained O(runs × n)
  bytes); each run/cluster is now one exact-size copy sliced
  directly from the input at its byte-range boundary. Run
  boundaries, neutral attachment, ZWJ/combining/skin-tone/
  variation/tag folds, the leading-joining-char fallback, and
  output concatenation are byte-identical to the legacy
  push-per-char builds (FR-G4/FR-A5, FR-X2 lossless; pin test
  `lane45_bidi_and_grapheme_slices_lossless`). Public signatures
  unchanged (`Vec<(BidiClass, String)>` / `Vec<String>` retained).
  Rows G4/X3 stay IN_PROGRESS — no PASS claimed. CI-only
  verification (no local builds per AGENTS.md §2.2; `cargo fmt`
  only).
- **X3/C3 cache Vary+revalidation-peek leg (lane 47, lane47-perf-usability, IN_PROGRESS — pending CI, E-046):**
  `feather-net` store gate probes `Vary: *` allocation-free
  (`vary_has_star`, trimmed-token equality — no owned name Vec);
  both store paths capture secondary keys from a single
  `vary_scan` (one owned String per vary name — the stored key
  itself, same lowercased bytes); revalidation arms
  `If-None-Match`/`If-Modified-Since` from borrowed validators
  (`peek_stale_validator`, ETag wins, Last-Modified fallback,
  blank validators excluded exactly as `has_validator`) instead
  of cloning the whole stale response up front — the full clone
  is taken lazily only on a `304` hit (body/headers consumed
  there). Gate decisions, vary keys, arming headers verified
  against the live server response, freshness/LRU/byte
  accounting, and non-`304` stale-removal are byte-identical
  (FR-C3, FR-X2 lossless; pin
  `lane47_vary_scan_and_validator_peek_lossless`). No public API
  change. Row C3 stays IN_PROGRESS — no PASS claimed. CI-only
  verification (no local builds per AGENTS.md §2.2; `cargo fmt`
  only).
- **X3/C3 cache store-path leg (lane 44, lane44-perf-usability, IN_PROGRESS — pending CI, E-043):**
  `feather-net` store path clones the retained body exactly once
  (was twice: `cacheable_copy` clone + `store` clone), and the 304
  revalidation path drops a full-response clone (was four body copies:
  peek + merged + storable + stored; now peek + retained = two).
  `cacheable_response` is a borrowed gate (same RFC 9111 §3 subset:
  storable statuses, no-store/no-cache/private, `Vary: *`, freshness
  signal, `Authorization`/`no-store` requests); `Set-Cookie` is
  stripped in place on the retained copy (`store_for_response` /
  `store_owned`) instead of on a pre-clone, so the caller-visible
  response keeps its `Set-Cookie` header. Byte-identical observable
  behavior (FR-C3, FR-X2 lossless; pin
  `lane44_cache_store_path_lossless`). No public API change. Row C3
  stays IN_PROGRESS — no PASS claimed. CI-only verification (no local
  builds per AGENTS.md §2.2; `cargo fmt` only).
- **A1/X3 byte-tokenizer leg (lane 43, lane43-perf-usability, IN_PROGRESS — pending CI, E-045):**
  `feather-html` `Tokenizer` no longer stages the whole document
  as a `Vec<char>` (4 bytes/char + a collect pass per parse): it
  borrows the caller's `&str` and walks it by byte offset
  (`peek`/`bump` decode one char, every advance is the peeked
  char's `len_utf8`, always on a char boundary).
  `decode_reference` now scans the borrowed input bytes and probes
  named references on the borrowed name slice (no 7-byte stack
  copy); `matches_raw_end` compares the raw end-tag name
  byte-wise. Tokens, DOM mutations, char-ref decoding (incl.
  overflow-to-U+FFFD), comment/doctype handling, and rawtext/
  RCDATA splits are byte-identical (FR-A1, FR-X2 lossless; pins
  `lane43_byte_tokenizer_lossless_multibyte` + updated
  `lane31_direct_decode_reference_pins`). No public API change
  (`Parser::parse`/`parse_bytes` signatures unchanged). Rows A1
  (PASS, unchanged) / X3 stay as-is — X3 IN_PROGRESS, no PASS
  claimed. Local `cargo test -p feather-html` green (24 passed);
  full CI pending at writing.
  Rebased 2026-12-26 onto `origin/main` ee97e70 (#91 lane-42 paint merged; kept E-044 lane-42 + E-043 lane-44 entries, lane-43 renumbered E-044→E-045; HTML auto-merged, no code conflict). Re-rebased 2026-12-26 onto `origin/main` d21be2c (#88 lane-39 CSS compound merged; kept Lane-39 E-044 text in FUNCTIONAL-SPEC FR-A2 + Lane-43 E-045 in FR-A1; feather-html CSS-free since #88, no code conflict). Re-rebased 2026-12-26 onto `origin/main` 1310fdd (#94 lane-45 feather-text slice-build merged; TEST-RECORDS dashboard/X3 unioned keeping lane-45 E-044 + lane-43 E-045; feather-html/feather-text code auto-merged, no code conflict). Row X3 stays IN_PROGRESS — no PASS claimed; follow-up CI NOT verified. Re-rebased 2026-12-26 onto `origin/main` 72d2bf9 (#96 lane-47 feather-net merged; TEST-RECORDS dashboard/X3 unioned keeping lane-47 E-046 + lane-43 E-045; feather-html/feather-net code auto-merged, no code conflict). Row X3 stays IN_PROGRESS — no PASS claimed; follow-up CI NOT verified. Re-rebased 2026-12-26 onto `origin/main` 0bc3923 (#99 lane-50 feather-css cascade borrowed `apply_declaration` merged; TEST-RECORDS dashboard/X3 + FUNCTIONAL-SPEC FR-A1/FR-A2 conflicts unioned keeping lane-50 E-047 + lane-43 E-045; CHANGELOG/feather-html auto-merged, no code conflict). Row X3 stays IN_PROGRESS — no PASS claimed; follow-up CI NOT verified.
- **X3 paint row-blit leg (lane 42, feat/perf-lane42, IN_PROGRESS — pending CI, E-044):**
  `feather-paint` `draw_image`, `draw_box_shadow`, and the
  `Transformed` device blit slice each visible row-segment once
  (`get_mut(row range)`, saturated offsets) and walk it in place
  instead of per-pixel bounds checks + `get_mut(idx)` — the lane-41
  text pattern applied to the remaining raster paths. Sampling,
  opacity/coverage rounding, `a==0`/`coverage<=0` skips, blend
  order, and off-screen/clipped behavior are byte-identical
  (FR-A6/FR-A8/FR-A9, FR-X2 lossless; pin
  `lane42_image_shadow_transformed_row_blits_lossless`). No public
  API change. Rows A6/A8 stay PASS as-is, A9/X3 stay IN_PROGRESS —
  no PASS claimed. CI-only verification (no local builds per
  AGENTS.md §2.2; `cargo fmt` only).
- **X3 paint/text text-run leg (lane 41, lane41-perf-usability, IN_PROGRESS — pending CI, E-041):**
  `feather-text::advance_width` sums per-char advances without
  rasterizing/caching masks (bit-identical value/order to summing
  `glyph(..).advance`); `feather-paint::op_local_bounds` uses it
  for TextRun hulls instead of a locked glyph probe per char.
  `draw_text_run` clips each glyph rect to the buffer once and
  slices visible row-segments in place instead of per-pixel
  bounds checks + `get_mut` indexing. Pixels, blend order,
  mask==0/a==0 skips, and off-screen behavior byte-identical
  (FR-A5/FR-A8, FR-X2 lossless; pins
  `lane41_advance_width_matches_glyph_advance_sum` +
  `lane41_text_blit_clipped_and_advance_bounds_lossless`). No
  public API change (additive `advance_width`). Rows A8/A5 stay
  as-is, X3 stays IN_PROGRESS — no PASS claimed. CI-only
  verification (no local builds per AGENTS.md §2.2; `cargo fmt`
  only).
- **X3 DOM text_content exact-size leg (lane 38, feat/perf-lane38-nextleg42, IN_PROGRESS — pending CI):**
  `feather-dom` `text_content()` now exact-sizes its result with a
  no-allocation counting walk (`text_content_len`, text payloads
  only, saturating) and collects into one allocation, instead of
  geometric growth from empty on every call (title, `<style>`/
  `<script>` collection, inline layout, reader/find walks). New
  additive `append_text_content(id, out) -> usize` streams a
  subtree's text straight into a caller buffer (used by
  `feather-webview` `<style>` collection — no intermediate String
  per style element). Bytes, document order, and comment/doctype
  exclusion are byte-identical (FR-A2, FR-X2 lossless; pin test
  `lane38_text_content_exact_and_streaming_lossless`). No public
  signature changed (`api_freeze.rs` untouched). Rows A2 (PASS,
  unchanged) / X3 stay as-is — X3 IN_PROGRESS, no PASS claimed.
  CI-only verification (no local builds per AGENTS.md §2.2;
  `cargo fmt` only).
- **X3 CSS stylesheet/@keyframes scanner borrowed-slice leg (lane 40, lane40-perf-usability, IN_PROGRESS — pending CI, E-042):**
  `parse_stylesheet_with_scheme_and_contrast` and `parse_keyframes_block`
  in `feather-css` no longer collect the whole sheet/block into a
  `Vec<char>` (one `char` per byte-ish of every stylesheet at parse
  time) and re-collect every prelude/selector/declaration slice into
  an owned `String`: they scan in place on byte offsets and borrow
  each slice (ASCII delimiters can never occur inside a multi-byte
  scalar, so every slice lands on a char boundary; Unicode-whitespace
  skipping decodes one `char` at a time only while it is whitespace).
  `@media`/`@keyframes` gating, nesting-aware block matching,
  unknown/semicolon at-rule skipping, stray-`}` recovery,
  unterminated-block tolerance, keyframe stop sorting, and
  multibyte selector/value content are byte-identical (FR-A2/FR-A9,
  FR-X2 lossless; pin test
  `lane40_stylesheet_scanner_borrowed_slices_lossless`). Rows A9/X3
  stay IN_PROGRESS — no PASS claimed. CI-only verification (no local
  builds per AGENTS.md §2.2; `cargo fmt` only).
- **X3 CSS compound-selector borrowed-byte leg (lane 39, lane39-perf-usability, IN_PROGRESS — pending CI, E-044):**
  `parse_compound` in `feather-css` no longer collects a `Vec<char>`
  (one 4-byte cell per char) plus a scratch `String` per
  identifier/attr/nth-arg: it scans raw bytes and borrows idents as
  `&str` slices of the input (syntax bytes are ASCII, so they can
  never occur inside a multi-byte scalar; non-ASCII ident bytes end
  or fail an ident exactly as before), and `parse_selector` keeps
  each compound as a borrowed `&str` range instead of copying it
  into an owned `String`. Only the `Compound` fields themselves
  (lowercased tag/names, stripped nth-arg) are owned copies now.
  Fields, specificity, invalid-selector `None` paths, and cascade
  matching are byte-identical (FR-A2, FR-X2 lossless; pin test
  `lane39_parse_compound_borrowed_bytes_lossless`). Rows A3/A9/X3
  stay IN_PROGRESS — no PASS claimed. CI-only verification (no local
  builds per AGENTS.md §2.2; `cargo fmt` only).
- **X3 CSS selector/value tokenizer borrowed-range leg (lane 35, perf/lane35-fresh, IN_PROGRESS — pending CI, E-039):**
  `parse_selector`, `parse_selector_list`, `split_top_level_commas`,
  and `tokenize_ws_paren` in `feather-css` now iterate
  `char_indices` and borrow each compound/part/token as a trimmed
  `&str` range of the input, instead of collecting a `Vec<char>`
  (selector) and pushing every char into a scratch `String` per call.
  Depth tracking, trim/empty rules (including the leading-comma `""`
  emission), combinator normalization, and downstream transform/
  origin/transition/animation consumers are byte-identical (FR-A2/
  FR-A9, FR-X2 lossless; pin test
  `lane35_selector_and_value_tokenizers_lossless`). Rows A3/A9/X3
  stay IN_PROGRESS — no PASS claimed. CI-only verification (no local
  builds per AGENTS.md §2.2; `cargo fmt` only).
- **Lane-30 feather-js bridge perf leg (feat/perf-lane30-js-bridge, IN_PROGRESS — pending CI, E-038):**
  capped bridge queues (`ipc_queue`/`ipc_push_queue`/`console_messages`)
  move from `Vec` + `remove(0)` to `VecDeque` + `pop_front` (FIFO,
  drop-oldest, exactly-once drains preserved); storage ops borrow the
  page origin instead of cloning it per op; `console_text` streams
  into one buffer. Behavior unchanged (FR-X2 lossless); B7/E2/E3/H3/X3
  stay IN_PROGRESS — no PASS claimed. CI-only verification (no local
  builds per AGENTS.md §2.2; `cargo fmt` only).
- **A12/X3 PDF streamed-assembly leg (lane 34, lane34-perf, IN_PROGRESS — pending CI, E-039; rebased onto origin/main 2057779 — E-038 renumbered E-039 after main E-038 lane-30; #79 lane-31 + #80 lane-30 + #81 lane-32 kept):**
  `feather-paint` `render_paint_list_pdf` now streams each PDF
  object straight into the output buffer between xref offsets
  instead of staging nine owned `Vec<u8>` copies plus per-object
  `format!` header strings (and a full second copy of the content
  stream). Header, object order, xref entries, `/Length`, image
  XObject, and trailer are byte-identical (FR-A12, FR-X2
  lossless; pin test `lane34_pdf_streamed_assembly_lossless`).
  A12/X3 stay IN_PROGRESS — no PASS claimed. CI-only verification
  (no local builds per AGENTS.md §2.2; `cargo fmt` only).
- **X3 DOM/text allocation leg (lane 29, lane29-perf-usability, IN_PROGRESS — pending CI, E-037):**
  `feather-dom` `dump()` streams every node directly into one
  pre-sized buffer (was one `format!` String per node/attribute
  plus a `"  ".repeat` indent allocation per node) and
  `clone_without_listeners()` pre-sizes both arenas (was geometric
  growth from `Self::new()` + clear/push). `feather-text` glyph
  masks now live in `Arc<[u8]>` so a cache hit / insert is a
  header-only clone sharing one allocation (was a deep `Vec<u8>`
  copy per call), and `directional_runs`/`grapheme_clusters`
  pre-size each run/cluster `String` (was per-char `to_string` +
  growth). Dump bytes, clone payloads/version/listener-empty
  semantics, glyph metrics/masks, run boundaries, and cluster
  folding are byte-identical (FR-A2/FR-A5/FR-G4, FR-X2 lossless).
  Rows A2/A6/G4/X3 stay IN_PROGRESS — no PASS claimed. CI-only
  verification (no local builds per AGENTS.md §2.2; `cargo fmt`
  only). CI fix (run 51873386123): the glyph-cache insert path now
  returns the existing entry instead of overwriting it when a
  concurrent call wins the race, so all callers for a key share one
  mask allocation (`Arc::ptr_eq` pin) with identical metrics/mask
  bytes; follow-up CI NOT verified.
- **X3 CSS cascade borrowed-declarations leg (lane 27, feat/perf-lane27-text-layout, IN_PROGRESS — pending CI):**
  `compute_styles` in `feather-css` no longer clones every matching
  declaration, the full parent `ComputedStyle`, or the element tag
  per element: cascade winners borrow `&Declaration` (inline decls
  held in a per-element Vec), logical mapping returns borrowed
  `Cow` property/value pairs, inheritance copies scalar fields
  directly instead of format!-then-reparse, and the tag is borrowed
  for `ua_display`. Cascade order/specificity, inheritance set,
  logical-property mapping, and computed values are byte-identical
  (FR-X1/FR-X2/FR-X3 lossless; pin test
  `lane27_compute_styles_borrowed_cascade_lossless`). X3 stays
  IN_PROGRESS — no PASS claimed.
- **Lane-31 allocation-free character-reference decoding (perf/lane31-fresh off origin/main bcfe6eb; IN_PROGRESS — pending CI, E-037; A1 stays PASS, X3 stays IN_PROGRESS — no PASS claim):**
  `feather-html` `decode_reference` no longer allocates per reference:
  it returns the decoded `char` directly (was a one-char `String`
  via `ch.to_string()`), folds decimal/hex digits into a saturating
  accumulator in the scanning pass (was a digit `String` collect +
  `u32` re-parse; overflow still maps to U+FFFD, never wraps), and
  probes named references through a 7-byte stack buffer instead of
  a name `String` (longer names cannot match the table). Text,
  quoted/unquoted attribute values, and RCDATA all share the path;
  consumed counts and every decoded byte are unchanged (FR-A1,
  FR-X2 lossless). New pin tests cover the 7-char longest name,
  over-long names, overflow digit runs, and direct `consumed`
  pins. CI-only verification (no local builds per AGENTS.md §2.2;
  `cargo fmt` only).
- Fix for run 51874449121 (`lane31_direct_decode_reference_pins` asserted
  consumed 11 / starts 20,29 for `&#x1F600;` (9 chars) — corrected to
  9 / 18,27; decoder was correct, test arithmetic was wrong).
- **D5 find-in-page speedup leg (feat/lane12-speedup, IN_PROGRESS — pending CI, E-034; rebased onto origin/main 2b292e0 — #58 C3-perf + #61 paint-perf kept):**
  `find_in_page` now compares candidate windows in place with ASCII
  case folding instead of allocating a lowercased copy of every
  visited text node (and tag) per query, and the find cursor no
  longer clones/retains a match snapshot — it stores only the
  trimmed query + selected index (`find_current`/`find_step`
  always re-scanned). Byte offsets, non-overlapping stride, skip
  rules, and cursor semantics are unchanged (FR-X2 lossless). New
  pin tests (multibyte byte-exact offsets, mixed-case `<SCRIPT>`
  skip) + nightly Criterion bench `find_matches`. D5 stays
  IN_PROGRESS — no PASS claimed.
- **C3 cache-hit speedup leg (feat/lane10-nextleg; C3 stays IN_PROGRESS — no PASS claimed):**
  the RFC 9111 in-memory cache serving path in `feather-net` is now
  allocation-free and single-pass, with byte-identical observable
  behavior: `Response::header` compares names in place instead of
  allocating a lowercased copy per call; `Cache-Control` parsing
  borrows `&str` tokens (was one `String` allocation per directive on
  every lookup/store check); `vary_matches` compares captured
  secondary values in place instead of rebuilding the captured vector
  per candidate entry; `HttpCache::get` finds the hit and the kept
  stale-validator entry and compacts stale entries in one pass with
  incremental byte accounting (was four scans plus a full byte
  recount per lookup; `remove_url` likewise); `parse_http_date` month
  matching and the asctime branch borrow instead of allocating. New
  Criterion bench `benches/benches/cache_hit.rs` (nightly
  `bench-smoke`, worst-case full 256-entry scan, cache-hit asserted so
  a miss cannot masquerade as fast) and unit tests pinning the scanner
  semantics. HTTP/2, disk cache and a quiet-machine bench remain open.
  CI-only verification (no local builds per AGENTS.md §2.2; `cargo fmt`
  only).
- **G5 localized UI strings shell leg (feat/p3-nextleg23-g5-i18n):**
  `canonical_locale()` + `BUILTIN_LOCALES` normalize locale tags
  (`DE-AT`/`de_AT`/padded → bundled `de`, unknown/empty → `en`) so
  case/region never silently falls back; `LocalizedStrings::
  with_overrides()` merges host-supplied `{key:value}` tables (blank
  keys skipped). Shell `feather-browser` validates `--locale=`,
  `--strings=PATH` loads a JSON override file merged over
  `builtin_strings(locale)`, `--dump-strings` prints the merged
  table (sorted `key<TAB>value`) and exits. Fluent/gettext files,
  plural/date-number formatting, and settings persistence of the
  override path remain follow-ups. G5 stays IN_PROGRESS — no PASS
  claimed. CI-only verification (cargo fmt only locally).
- **E2 JS↔host IPC engine + shell leg (feat/p3-nextleg17-e2-ipc, IN_PROGRESS — pending CI, E-030):**
  `window.feather.invoke(method, args)` queues a page→host invoke
  (JSON args, 16 MB cap) drained after load/`eval`/event-loop turn;
  forwarded as `WebViewEvent::Ipc` only when the method is both
  host-registered (`register_ipc_handler`) and F2-granted, else the
  page Promise rejects -32601 without forwarding (oversize rejects
  -32600). `respond_ipc(id, Ok/Err)` resolves/rejects the page
  Promise on the next turn. Host→JS `invoke_handler` pushes now
  reach a page `window.feather.onInvoke` handler (queued until
  registered) instead of the emit+`Null` stub. Shell `--ipc`
  grants + registers `host.echo` (public API only). E2 stays
  IN_PROGRESS — no PASS claimed.
- **E5 custom protocol handlers leg (feat/lane9-nextleg22-e5-protocol):**
  host-registered per-scheme handlers (`register_protocol_handler` /
  `unregister_protocol_handler` / `protocol_schemes`) dispatch
  top-level `load_url` and stylesheet/image subresource fetches for
  custom schemes (case-insensitive, optional trailing `:`);
  built-in schemes refused (`InvalidUrl`); declined/oversize
  (`>16 MiB`) responses fall through/degrade, never hard-error.
  FR-E5 written; integration tests in `protocol_handlers.rs` +
  `api_freeze.rs` lock. E5 stays IN_PROGRESS — no PASS claimed;
  CI-only verification (no local builds per AGENTS.md §2.2;
  `cargo fmt` only).
- **A9 P4 follow-up: two-arg `skew()` + `grad` angles (feat/p4-a9-skew-grad-nextleg19):**
  `feather-css` now parses `skew(ax [, ay])` (CSS Transforms 1; `ay`
  defaults to 0, i.e. `skewX`). The combined form resolves to ONE spec
  affine (`a=d=1, c=tan(ax), b=tan(ay)`) instead of composing
  `skewX * skewY`, which would also shear `d` — so `skew(30deg, 15deg)`
  and `skewX(30deg) skewY(15deg)` now paint differently, per spec.
  Transform interpolation lerps both skew angles. Angles also accept
  the CSS `grad` unit (400grad = 360deg) alongside `deg`/`rad`/`turn`,
  so `rotate`/`skew*` in grads parse instead of dropping the whole
  declaration. A9 stays IN_PROGRESS — no PASS claimed; full FR-A9
  corpus, device/pixel legs and 3D transforms remain open. CI-only
  verification (no local builds per AGENTS.md §2.2; `cargo fmt` only).
- **G4 logical box properties leg (feat/p4-g4-logical-nextleg20):**
  `margin`/`padding` `-inline-start`/`-inline-end`/`-block-start`/
  `-block-end` longhands + `margin-inline`/`margin-block`/
  `padding-inline`/`padding-block` shorthands in `feather-css`
  (FR-G4 follow-up): logical sides resolve against the element's final
  cascaded `direction` (LTR default; RTL flips inline sides, block
  sides stay top/bottom in the horizontal writing mode this engine
  lays out), keeping cascade position so later physical longhands
  still win their side; bad values dropped, never panic; layout
  consumes the existing physical fields unchanged. `inset-inline`/
  border logical props, vertical writing modes, full UAX#9/#29 and
  corpus/manual QA remain follow-ups. G4 stays IN_PROGRESS — no PASS
  claimed. CI-only verification (no local builds per AGENTS.md §2.2;
  `cargo fmt` only).
- **C5 downloads engine+shell leg (feat/c5-downloads-nextleg18):**
  engine detects `Content-Disposition: attachment` on http(s)
  loads when the host enables `downloads_enabled` (builder +
  `set_downloads_enabled`, default off = unchanged P2 rendering):
  emits `DownloadStarted {url, suggested_name}`, records a
  `Download` (sanitized basename-only name, status,
  `Content-Length` size, executable-extension drive-by warning)
  and never renders the body as a page. Shell `--downloads`
  lists detected downloads (with the executable WARNING) and
  exits. Save-dialog streaming, progress/pause/cancel,
  open-when-done and shell E2E remain follow-ups. C5 → IN_PROGRESS
  only — no PASS claimed. CI-only verification (no local
  builds/tests/clippy per AGENTS.md §2.2; `cargo fmt` only).
- **D7 Settings shell leg (feat/p3-nextleg15-d7-settings):**
  shell-owned `<profile>/settings.json` (schema 1, atomic tmp+rename;
  corrupt → `.bak` + defaults; no profile ⇒ defaults, nothing
  written) seeds zoom (FR-D5), text scale + min-font floor (G3),
  theme/`prefers-color-scheme` (A13), JavaScript on/off, HTTPS-only
  (F4), reduced motion (X5), locale (G5) and custom UA through the
  `feather-webview` public API only; CLI flags win over stored
  values and `--save-settings` persists the effective values
  (usage error without `--profile`). TOML format (DATA-MODEL §5),
  multi-profile/per-origin UI and shell E2E/manual QA remain
  follow-ups. D7 stays IN_PROGRESS — no PASS claimed. CI-only
  verification (no local builds per AGENTS.md §2.2; `cargo fmt` only).
- **G3 high-contrast (`prefers-contrast`) engine + shell follow-up leg (feat/p3-nextleg16-highcontrast; G3 stays IN_PROGRESS — no PASS claimed; rebased onto origin/main a200c8b (#47 D7)):**
  host `ContrastPreference` (`no-preference` default / `more` /
  `custom`, ACCESSIBILITY §2, Media Queries 5) in `feather-css` +
  `feather-webview` (`WebViewBuilder::contrast_preference` /
  `contrast_preference()` / `set_contrast_preference()`, host-only),
  driving `@media (prefers-contrast: more|no-preference)` matching
  on every load; runtime switch re-parses the retained author CSS
  without refetch, independent of the A13 color scheme and the G3
  text scale/floor (both preserved). `custom` (UA-adjusted) matches
  neither the `more` nor `no-preference` rules; unknown/`forced:`/
  `less:` values match nothing (no panic). Shell `--contrast=`.
  NOT verified until CI is green (code-only leg; `cargo fmt` only
  locally). Shell E2E, manual QA, `x5_checks` manual legs, and the
  FR-X1 both-schemes corpus remain follow-ups — G3 IN_PROGRESS only.
- **D5 find cursor engine + shell leg (feat/p3-lane7-d5-findcursor):**
  `WebView::find()` selects the first match and returns
  `FindResults { matches, current }` (total + selected index) over
  the existing case-insensitive scan; `find_step(backward)` moves
  the selection with wraparound; `find_current()` revalidates
  against the live document (JS DOM mutation clamps/clears a
  stranded selection); `clear_find()` drops the cursor; reset on
  load/`close` mirroring the G1 focus cursor. Shell `--find=`
  prints offsets + `find: I of N`; `--find-next`/`--find-prev` step
  before printing (both = usage error). D5 stays IN_PROGRESS only
  (E-029) — no PASS claimed; highlight painting, windowed find bar,
  and shell E2E remain follow-ups.
- **C3 in-memory HTTP cache engine + shell leg (feat/p3-nextleg10-c3-cache, IN_PROGRESS — pending CI, E-028 renumbered after E-026 G3 + E-027 B7 on origin/main d57ad88):**
  bounded RFC 9111-subset `HttpCache` in `feather-net` — only final GET
  responses with explicit freshness (`max-age`/`s-maxage`, future
  `Expires`, heuristic `Last-Modified`) and a storable status
  (200/301/404/410) are stored; `no-store`/`no-cache`/`private`
  responses/requests, `Authorization`, and `Vary: *` are never stored
  or served; `Vary` secondary headers partition entries; `Set-Cookie`
  is stripped from stored copies; LRU eviction by count (256) + bytes
  (16 MiB), `0` disables; stale entries refetch (no revalidation yet);
  hits mark `Response::from_cache`. `WebViewBuilder::cache_max_entries`/
  `cache_max_bytes` + `cache_max_entries()`/`set_cache_max_entries()`/
  `clear_cache()` (host-only); shell `--no-cache` clears before load.
  C3 → IN_PROGRESS only (E-028) — no PASS claimed; HTTP/2, disk cache,
  revalidation, and bench numbers remain follow-ups.
- **G3 text-scaling engine + shell leg (feat/p3-nextleg11-g3-textscale):**
  host `text_scale` (100–200%, clamped 1.0–2.0, ACCESSIBILITY §2) +
  `min_font_size` floor (default 12px, 0 = off) scale/floor every
  computed `font-size` on load and at runtime (recompute from the
  retained stylesheet snapshot, no refetch; `em`/line-height follow
  via layout). Independent of page zoom (FR-D5 25–500%): neither
  moves the other's state or the CSS viewport width. A13 scheme
  switches preserve the scale. Shell `--text-scale=` /
  `--min-font-size=`. G3 → IN_PROGRESS (E-026) — no PASS claimed;
  high-contrast leg, shell E2E and manual QA remain follow-ups.
- **B7 Web Storage engine + shell leg (feat/p3-nextleg9-b7-webapis):**
  `window.localStorage`/`window.sessionStorage` WHATWG Storage views
  over origin-partitioned areas in `feather-js` (`DomBridge`):
  `getItem`/`setItem`/`removeItem`/`clear`/`key`/`length` with WebIDL
  DOMString coercion; quotas 5M chars/area + 25M total local throw
  `QuotaExceededError` (RangeError kind, spec message) leaving prior
  values intact. `feather-webview` seeds the bridge per load under
  the page origin and persists local areas to
  `<data_dir>/storage/local.json` (`schema: 1`, atomic tmp+rename;
  corrupt → `.bak` + fresh) on load/eval/close; session areas stay
  in-memory. Host views `WebView::local_storage(origin)`/
  `session_storage(origin)`. Shell `--profile=DIR` now wires the
  engine `data_dir` (was parse-only). B7 stays IN_PROGRESS in
  records (E-027) — no PASS claimed; `storage` events, eviction UX,
  and file-backed sessions remain follow-ups. CI-only verification
  (no local builds per AGENTS.md §2.2; `cargo fmt` only).
- **E3/H3 console capture engine+shell leg
  (feat/p3-nextleg12-e3-console, IN_PROGRESS — pending CI):** page
  `console.log/info/warn/error/debug` queues on the feather-js
  bridge (1024-entry / 16 Ki chars caps) and drains to the host as
  `WebViewEvent::Console` after load/`eval`/event-loop turn, in
  order, exactly once (FR-E2); page-script errors queue a Console
  error while the load still finishes (FR-B1); JS-disabled pages
  emit nothing (FR-B5). Shell `--console` prints `level: text`.
  E3 + H3 → IN_PROGRESS (E-029; renumbered E-026→E-029 after E-026 G3 + E-027 B7 + E-028 C3 on origin/main 524737a) — no PASS claimed; console
  pane/dev-overlay UI remains a shell follow-up.
- **F5 Permissions engine + shell leg (feat/p3-nextleg4-f5-permissions):**
  `PermissionPolicy`/`PermissionDecision` (Prompt/Granted/Denied,
  deny-by-default with prompt, SECURITY §6) keyed by
  `(origin, permission)`; `WebViewBuilder::permission_policy` +
  `WebView::request_permission()`/`respond_permission()` (now records
  the host verdict instead of a no-op) + `permission_decision()`/
  `set_permission_policy()`; unknown or double-answered ids never
  grant; grants never leak across origins/permissions. Shell
  `--permissions=LIST` grants the listed permissions to the loaded
  origin only. F5 → IN_PROGRESS — no PASS claimed; manual prompt UI
  and persistence remain follow-ups.
- **A13 dark mode engine leg (feat/p3-nextleg5-a13-darkmode, IN_PROGRESS —
  pending CI):** `prefers-color-scheme` support — `feather_css::ColorScheme`
  + `parse_stylesheet_with_scheme` (`@media (prefers-color-scheme: light|dark)`
  matches the host scheme, conjoinable with width conditions, unknown
  values match neither; `parse_stylesheet` stays light back-compat);
  `WebViewBuilder::color_scheme` + `color_scheme()`/`set_color_scheme()`
  (host-only, runtime switch re-parses retained author CSS without
  refetch); shell `--color-scheme=light|dark`. A13 → IN_PROGRESS only
  (E-023) — no PASS claimed; both-schemes corpus goldens and system
  detection remain follow-ups.
- **F4 HTTPS-only engine leg (feat/p3-nextleg3-f4-httpsonly):**
  `WebViewBuilder::https_only` (default off) + `WebView::https_only()`/
  `set_https_only()`; when on, top-level `http://` loads upgrade to
  `https://`, plain-`http://` subresources (stylesheets/images) are
  refused without fetching, and https→http downgrade redirects are
  refused with a block page. Mixed content on https pages stays
  blocked regardless. Shell `--https-only` flag. F4 → IN_PROGRESS
  (E-022) — no PASS claimed; TLS-host upgrade success remains a
  follow-up.
- **P4 follow-up leg (feat/p4-followup-affine, A9):** scale/rotate/skew
  transforms now rasterize for real instead of bounds translation:
  `PaintOp::Transformed` wraps local-space ops under the composed
  affine, rasterized by inverse sampling (nearest texel); pure
  translations keep the historical byte-identical path; singular
  affines paint nothing. A9 stays IN_PROGRESS — no PASS claimed;
  NOT verified until CI is green (fmt only locally).
- **Android Update button (feat/update-button, M2 test leg):** visible
  `Update · v<versionName>` button under the address bar in
  `MainActivity`. Tapping it checks the latest GitHub release
  (`api.github.com/repos/daryllvelonio2-bit/feather-webview/releases/latest`)
  for a `.apk` asset newer than the installed version and opens it in
  the system browser for install; when no release APK exists (current
  state) it opens the GitHub Actions page where CI uploads the latest
  test APK (`feather-android-lib-<sha>`), and toasts "up to date" when
  the latest tag is not newer. App version bumped 0.2.0 (code 3) ->
  0.2.1 (code 4) so the owner can see the new build landed. M2 stays
  IN_PROGRESS — no PASS claimed; on-device tap of the button is the
  owner's test step.
### Added
- **P5 release prep (feat/p5-release, PROPOSED — pending CI + review):**
  ADR-010 (waive A10 Canvas 2D/WebGL + A11 video/audio for v1.0), ADR-011
  (waive M3 iOS host+consumer for v1.0), ADR-012 (API 1.0.0 freeze table +
  SemVer rules); API-SPEC §6 rewritten to the shipped surface with §7
  `Send` corrected to `!Send`; RELEASE §7 1.0 checklist (no version bump,
  tag, publish, or signing in this PR); `api_freeze.rs` locks the frozen
  surface, stub semantics, and `<canvas>`/`<video>`/`<audio>` no-panic
  degradation. TEST-RECORDS A10/A11/M3 → IN_PROGRESS (E-015) — no PASS or
  WAIVED flips until the ADRs merge; not verified until CI is green.
- **P4 hardening leg (feat/p4-hardening, A9/D8/E6/F2/G2/G4/G5+X5):**
  transforms/transitions/animations (A9: paint-time affine via bounds
  translation, `@keyframes` sampling, reduced-motion base styles);
  reader mode (D8: engine extraction + shell `--reader`); CDP subset
  (E6: host-opt-in, default off; shell `--cdp` stdio loop); F2 gate
  review ADR-009 (stay single-process, Z6 deferred) + deny-default
  `SandboxPolicy`/`invoke_from_page`; G2 neutral a11y tree + focus
  order; G4 `direction` + bidi-lite/grapheme-lite; G5 en/de/es string
  resolver with en fallback; X5 automated subset (WCAG contrast,
  font floor, reduced-motion). Rows IN_PROGRESS pending CI (E-015).
- **P2 networking leg (feat/p2-net):** `feather-net` implements HTTPS
  GET via ureq + rustls (ADR-008: verify-always, webpki-roots, gzip),
  manual redirect following (≤20, loop-detected, FR-C2), an RFC 6265
  cookie-jar subset (FR-C3), 32 MB body cap, and cert failures that
  block as `Error::Cert` (FR-C1). `WebView::load_url` now fetches
  http(s) HTML plus linked stylesheets and `<img>` subresources
  against the final URL; https→http mixed content is blocked and
  cert failures emit `CertError` with a block page. Integration tests
  run against local `TcpListener` fixtures (no external network).
  C1/C2 stay IN_PROGRESS pending CI evidence (E-013).
- **M1 Android host app (feat/mobile-android-host):** JNI seam crate
  (`mobile/feather-android`, ADR-007), Kotlin host `MainActivity`
  (window/touch/IME/lifecycle), Gradle assembly. CI builds the arm64
  cdylib via cargo-ndk and assembles a debug APK (`org.feather.host`,
  native lib inside) — emulator proof remains.
- **X3 RSS budget gate (feat/x3-rss-budget-leg, IN_PROGRESS):**
  `scripts/check-rss.sh` enforces PERFORMANCE §1 (≤3 MB engine over empty)
  + §1.1 (≤20 MB settled) against the `idle-measure` `IDLE_MEASURE` line;
  per-PR `heavy-fidelity` hard-gates settled (warn-only engine delta on
  shared runners), nightly `idle-cpu-60s` hard-gates both. Fail-closed on
  missing harness output. X3 stays IN_PROGRESS — formal claim still needs
  a quiet-machine §3 protocol run.
- **X3 idle measurement (feat/p0-x3-idle):** `idle-measure` harness +
  CI step per PERFORMANCE §3/§4. First numbers (run 51615054273):
  settled RSS 12.0 MB (budget NOT met — see benches/results/), idle
  CPU 0.00%, cold-render 11 ms. X3 stays IN_PROGRESS.
- **M1 Android host seam + X3 smoke (feat/p0-m1-x3):** `WebView` gains
  form-factor viewport cap + density scale, touch scroll, IME
  composition/commit, pause/resume lifecycle (mobile-first, ADR-006);
  CI size job records headless cold-start/peak-RSS numbers (22 ms /
  13.5 MB peak-during-render on run 51609470512; formal idle numbers
  remain nightly). M1/X3 stay IN_PROGRESS pending emulator + idle proof.
- **P0 load legs + audit rows (feat/p0-c4-e1-xrows):** `load_url` now
  handles `about:blank`, `data:text/html` (percent + base64), and
  `file://`/bare paths synchronously (C4 file-path leg, FR-C5); relative
  `<img src>` resolves against the file base. TEST-RECORDS: C4, E1,
  F6, X1, X2, X4, X6, X7 → PASS (E-009); X3 + M1 remain for the P0 gate.
- **A7 P0 image PASS (feat/a7-images-decode):** `feather-paint` decodes
  PNG (`png` 0.17) and JPEG (`jpeg-decoder` 0.3) to RGBA8 under a 16M
  pixel cap, adds `PaintOp::Image` with alpha/opacity nearest-neighbor
  blit; layout places inline-block (`<img>`) boxes; `WebView` decodes
  `data:image/png|jpeg;base64` sources and sizes images from attributes/
  intrinsic dimensions when CSS leaves width/height auto.
- **A6 P0-LTR text PASS (feat/a6-text-fontdue-a7-images):** `feather-text`
  uses `fontdue` 0.9 with bundled Open Sans Regular/Bold fallback
  (Apache-2.0) for real advances and cached glyph alpha masks (4 MB cap);
  `feather-paint` blits real glyph coverage tinted by text color;
  `deny.toml` allows Zlib for the transitive `foldhash` license.
- **A4/A5/A8 layout + paint complete (PASS, feat/a4-flex-float-paint-complete):**
  `feather-layout` now covers box-sizing content/border-box, border widths
  in the box model, inline `text-align`, floats (`float`/`clear` + line
  shortening), relative positioning offsets, and flexbox row/column with
  wrap, justify-content, align-items/align-self, grow/shrink/basis.
  `feather-css` adds the matching properties + shorthands (`border`, `flex`,
  `flex-flow`, `opacity`, `box-shadow`). `feather-paint` paints per-side
  borders, outer box shadows, opacity propagation and visibility. Deterministic
  screenshot-corpus pixel tests added for flex, box/floats and paint.
  `feather-html` fix: nested `<div>` no longer closes an open parent `<div>`
  when no `<p>` is open.
- **A4/A5 layout + A8 paint (IN_PROGRESS, feat/a4-layout-a8-paint):**
  `feather-text` LTR metrics + greedy wrap; `feather-layout` box tree
  (block stacking, width solving, basic margin collapsing, inline
  text, row flex); `feather-paint` paint list + CPU rasterizer
  (source-over, deterministic glyph approximations until fontdue).
  `render_offscreen` now lays out + paints + rasterizes for real.
- **A3 CSS parser + cascade (IN_PROGRESS, feat/a3-css-cascade):**
  `feather-css` — tolerant stylesheet parser (bad decl dropped, bad rule
  skipped), selectors (type/class/id/attr, descendant/child/`+`/`~`,
  `:first-child`/`:last-child`/`:nth-child`), specificity `(a,b,c)`,
  cascade origins (UA < author < inline < author `!important` < inline
  `!important`), inheritance, colors

[tool argument clipped when repr

[tool argument clipped when replayed: middle omitted]

mp, `margin`/`padding` shorthand expansion, `@media` width filtering,
  small UA stylesheet. `load_html` collects `<style>` text and stores
  computed styles (`computed_style(id)` accessor).
- **A1 HTML parser + A2 arena DOM (IN_PROGRESS, feat/a1-html-parser-a2-dom):****
  `feather-dom` — `Document` arena (`Vec<Node>`, `NodeId=u32`), `NodeData`
  (Document/Element/Text/Comment/Doctype), attrs, `textContent`, mutation
  versioning, capture/target/bubble event dispatch, test `dump()`.
  `feather-html` — WHATWG tokenizer (data/tag/attr states, char refs
  named/decimal/hex, comments, doctype, rawtext/RCDATA) + tree builder
  (initial→before-html→before-head→in-head→after-head→in-body modes,
  implicit html/head/body, void elements, never panics on hostile input).
  `feather-webview::load_html` now parses, stores the document, sets
  `title()` from the first `<title>`, and emits `TitleChanged`.
- **Foundation scaffolding (W-0007–W-0036, H1 IN_PROGRESS):** Cargo
  workspace (`engine/feather-{html,dom,css,layout,text,paint,js,net,webview}`
  + `browser/feather-browser` public-API-only + `examples/{minimal-webview,
  headless-render,static-viewer}` + `benches/feather-benches`), normative
  release profile, pinned toolchain (1.87.0, MSRV latest−1), `lib.rs`
  stubs with `#![forbid(unsafe_code)]`, corpus/WPT/fonts/fuzz/bench-result
  skeletons, PR template, `deny.toml`, and GitHub Actions workflows
  implementing CI-CD §1/§2/§3 (per-PR fmt/clippy/standalone/boundary/tests/
  heavy-fidelity/size/audit/docs/Android-target jobs; nightly WPT/fuzz/
  bench/idle; tag release Android-first + Linux + SHA-256 + draft Release +
  engine publish). `AGENTS.md` §4 gains the CI-green→squash-merge-to-`main`
  rule and the 2-subagent/background/no-idle execution-tempo rule.
  PASS for H1 awaits the W-0034/W-0035 CI evidence entry.
### Changed
- **Mobile-first platform order (ADR-006, 2026-12-24):** Z4 (mobile ports)
  un-deferred → WAIVED citing ADR-006; scheduled as **M1 Android engine
  host (P0) → M2 Android consumer shell (P3) → M3 iOS host+consumer (P5)**,
  desktop after mobile. PRD NG3 reversed, ROADMAP re-ordered, ARCHITECTURE
  §8 platform matrix flipped (Android first), FEATURE-LIST §I + FUNCTIONAL-
  SPEC FR-M1–M3 + TEST-RECORDS §I rows added (74 tracked rows; 65
  NOT_STARTED · 8 DEFERRED · 1 WAIVED), WORKFLOW-TODO now **1,900 steps**
  (W-1832..W-1900 mobile track appended; all existing W-numbers unchanged),
  §F P0/P3/P5 gate packs gain M-legs. Fidelity gate and ≤20 MB total
  heavy-page budget unchanged on every platform.

### Added
- `WORKFLOW-TODO.md` — full step-by-step execution workflow (1,900 numbered
  steps): foundation/scaffolding, every feature (A1–H4 + M1–M3 + X1–X7) decomposed
  into atoms with edge cases and atom tests, plus the Z1–Z3/Z5–Z7 deferred track
  (finish-line exclusions tracked as permanent DEFERRED rows; Z4 WAIVED per
  ADR-006, scheduled as the M1–M3 mobile-first track), phase gates P0–P5, and release.
  76 CI checkpoints, 73 install+verify checkpoints, and 75 gates (incl. the
  Z1–Z7 deferred-track close-out gate) — each
  checkpoint names its visible proof (run URL, artifact, screenshot diff,
  RSS/CPU/size number); no empty checkpoints.
- **Hard rule (AGENTS.md §2.2): no local builds, checks, or tests — `cargo fmt`
  only.** All compile/clippy/test/bench/doc work runs exclusively on GitHub
  Actions; BUILD.md and CI-CD.md updated to match (no "fast local" exceptions).
- **Lossless-optimization requirement (binding):** Feather renders websites
  normally, unchanged — optimization shrinks retention/memory only, never
  pixels or behavior (PERFORMANCE §1.1a F1–F6; PRD G1; STANDARDS lossless
  policy; FUNCTIONAL-SPEC FR-X1–X4; TEST-STRATEGY fidelity gate; AGENTS.md
  invariants). Fidelity wins over budget on any conflict.
- `AGENTS.md` — binding read-all-docs-before-starting rules for agents and
  contributors (invariants, TEST-RECORDS protocol, definition of done,
  document map).
- `TEST-RECORDS.md` — structured test ledger: every feature (A1–H4 + M1–M3 + X1–X7)
  recorded with criteria, test type, status, and evidence slot until PASS.
- Complete documentation set (40 markdown files, ~2,657 lines excl. WORKFLOW-TODO; v0.1 docs phase): PRD, feature list, roadmap,
  functional/UX specs, architecture, engine∥browser boundary spec, component
  design, API spec, data model, standards, ADRs 001–005, performance/security/
  privacy/accessibility/risk/legal, test strategy, QA plan, CI/CD, release,
  packaging, build/contributing/API/user manuals, glossary. ADRs 001–006
  (ADR-006: mobile-first platform order).
- Folder structure: `engine/` (standalone webview crates) ∥ `browser/`
  (feather-browser app) + `examples/` + `benches/` (planned, not yet created).

### Notes
- No code yet — Phase 0 (static viewer MVP) is next.
