# Functional Specification — Feather

Acceptance criteria per feature. "Given/When/Then" abbreviated as Criteria.
IDs: FR-A (render) FR-B (JS) FR-C (network) FR-D (shell) FR-E (embed) FR-F (security) FR-X (cross-cutting fidelity).

## Rendering (P0)
- FR-A1 HTML parse: malformed HTML recovers per WHATWG algorithm; no panic on fuzz corpus. (Lane-31 perf leg: `decode_reference` is allocation-free — decoded `char` returned directly, numeric digits folded in one pass with saturation past `char::MAX` (overflow → U+FFFD, never wraps), named references probed via a 7-byte stack buffer; byte-identical output, FR-X2 lossless; A1 stays PASS, X3 stays IN_PROGRESS — E-037. Lane-43 perf leg: the tokenizer walks the borrowed input `&str` by byte offset instead of staging a whole-document `Vec<char>` (4 bytes/char + collect pass); `peek`/`bump` decode one char, all advances are `len_utf8`, `decode_reference` scans borrowed bytes and probes named refs on the borrowed name slice; byte-identical output incl. multibyte text/tags/attrs/comments/rawtext splits, FR-X2 lossless; A1 stays PASS, X3 stays IN_PROGRESS — E-045.)
- FR-A2 CSS cascade: specificity, `!important`, inline style, inheritance correct on test suite. (Lane-54 perf leg: `load_html` moves the parsed stylesheet into the retained snapshot instead of deep-cloning it for a second local copy — pre-script, JS-adopted, and eval cascades all borrow the retained field; identical sheet, identical parse inputs (retained `css_text` untouched), FR-X2 lossless; A3 stays PASS, X3 stays IN_PROGRESS — E-053; renumbered E-051→E-053 after main E-051 lane-55/E-052 lane-53.) (Lane-35 perf leg: `parse_selector`/`parse_selector_list`/`split_top_level_commas`/`tokenize_ws_paren` borrow trimmed `&str` ranges instead of per-char scratch-`String` pushes (selector no longer collects `Vec<char>`); byte-identical outputs incl. leading-comma `""` emission and paren-internal whitespace, FR-X2 lossless — E-039. Lane-40 perf leg: the stylesheet scanner (`parse_stylesheet_with_scheme_and_contrast`) and `@keyframes` block scanner no longer collect the whole sheet/block into a `Vec<char>` or re-collect every prelude/selector/declaration slice into an owned `String` — they scan in place on byte offsets (ASCII delimiters never occur inside a multibyte scalar, so slices stay on char boundaries) and borrow each slice; `@media`/`@keyframes` gating, stray-`}` recovery, unterminated-block tolerance, and keyframe stop sorting are byte-identical, FR-X2 lossless — E-042. Lane-39 perf leg: `parse_compound` scans raw bytes instead of collecting a `Vec<char>` per compound (idents/attr bodies/pseudo args borrowed as `&str` slices; `parse_selector` pieces carry borrowed `&str` too) — byte-identical `Compound` fields/specificity/invalid-`None` paths and cascade matching, FR-X2 lossless — E-044. Lane-50 perf leg: `apply_declaration` takes borrowed `property`/`value` `&str` slices (remapped property in a local `Cow`) instead of an owned `Declaration` copy per cascade winner — `compute_styles` allocates nothing per winner beyond the remap itself; computed styles byte-identical incl. logical border remaps, RTL flips, and the owned-String fields (font-family/text-align/visibility/unicode-bidi), FR-X2 lossless — E-047.. Lane-53 perf leg: `compute_styles` borrows the UA sheet from a process-wide `OnceLock` parse instead of re-parsing the constant `UA_STYLESHEET` (no `@media`, identical at every viewport) on every cascade, and `:first-child`/`:last-child`/`:nth-child` count element siblings in place instead of collecting a `Vec<NodeId>` per pseudo check; computed styles and match decisions byte-identical incl. text-node siblings and non-element subjects, FR-X2 lossless — E-052.)
- FR-A3 Layout block/inline: nested div/p/span render with correct margins/padding/widths (screenshot diff < 0.5% pixels, per FR-X1). (Lane-56 perf leg: the inline flush streams each inline element's subtree text via `Document::append_text_content` straight into the flush buffer instead of building a throwaway `text_content` String per inline element per layout and copying it in; document-order bytes and the one-space separator rule (iff both sides non-empty, restored when the appended text is empty) are byte-identical incl. nested inline elements, FR-X2 lossless — E-055; A4/A5 stay PASS, X3 stays IN_PROGRESS.)
  (Lane-58 perf leg: layout inline runs stream each inline element's subtree text straight into the line buffer via `append_text_content` (lane 38) instead of allocating a throwaway `text_content(child_id)` per inline element and copying it in; the separator-space condition probes the allocation-free `text_content_len` (newly `pub`); pushed bytes/joins/node tracking byte-identical incl. nested inline flattening, empty inline elements, and wrap across inline boundaries, FR-X2 lossless; A4 stays PASS, X3 stays IN_PROGRESS — E-058.)
- FR-A4 Flexbox: row/column, wrap, justify/align correct on suite.
- FR-A5 Text: renders system font, wraps at container width, honors `font-size/weight/color`, text-align.
- FR-A6 Images: PNG/JPEG decode, intrinsic + CSS sizing, broken-image placeholder. **Fidelity (PERF §1.1a F3):** display-scaled retention renders pixel-identical to full-res decode+scale at the rendered size; resize/zoom/retina re-decodes correctly.
- FR-A7 Repaint: only on invalidation (resize/scroll/DOM/CSS change); idle = 0 redraws. (Lane-51 perf leg: `feather-paint` `translated`/`scaled` mutate the owned paint ops in place — no fresh `Vec<PaintOp>`/per-op rebuild per scroll/zoom re-render; same f32 arithmetic, `Transformed` inner op untouched, FR-X2 lossless; A8 stays PASS, A9/X3 stay IN_PROGRESS — E-050; renumbered E-048→E-050 after main E-049 lane-48, rebased onto origin/main 80fd4ee (#97 lane-48 merged).)

## JavaScript (P1)
- FR-B1 Execute `<script>` + inline handlers; errors logged, page continues.
- FR-B2 DOM mutation APIs reflect in layout/paint within a frame.
- FR-B3 Events bubble; `preventDefault` stops navigation/default action.
- FR-B4 Timers/promises run on event loop without blocking input >16 ms/frame budget.
- FR-B5 JS disabled setting: scripts don't run; noscript content shown.
- FR-B7 Web Storage (engine leg): `window.localStorage`/`window.sessionStorage`
  are origin-partitioned WHATWG Storage views (`getItem`/`setItem`/
  `removeItem`/`clear`/`key`/`length`, WebIDL DOMString coercion:
  `undefined`→`"undefined"`, `null`→`"null"`, numbers/booleans via
  `String()`). **Speedup follow-up (lane 30, FR-X2 lossless):** storage
  ops borrow the page origin instead of cloning it per op, bridge
  capped queues use `VecDeque` drop-oldest, and console text streams
  into one buffer — observable behavior unchanged. **Lane-52 perf
  follow-up (FR-X2 lossless):** `WebStorage` maintains a private
  per-origin + local-total usage cache adjusted by every bridge
  mutation (host seeding via `WebStorage::from_maps`), so quota
  projections are O(1) instead of rescanning the area — and every
  local origin — on every `setItem`; the overwritten entry's
  key+value chars are subtracted symmetrically with the added
  key+value. `<data_dir>/storage/local.json` persistence streams the
  live map to text borrowed (no cloned map + second `Value` tree),
  byte-identical output — E-055 (renumbered E-050→E-054 after main E-050 lane-51/E-051 lane-55/E-052 lane-53/E-053 lane-54, then E-054→E-055 after main E-054 lane-49 #98; re-rebased onto origin/main 07f0a61 #98); B7/X3 stay IN_PROGRESS. Local areas persist per origin under
  `<data_dir>/storage/local.json` (`schema: 1`, atomic tmp+rename;
  corrupt file → `.bak` + fresh start) when the host sets `data_dir`;
  session areas stay in memory for the webview's life. Quota:
  5M chars/area, 25M chars total local — overflow throws
  `QuotaExceededError` and leaves the prior value intact. Host views:
  `WebView::local_storage(origin)`/`session_storage(origin)`. The
  `storage` event, quota eviction UX, and file-backed sessions
  remain follow-ups — B7 stays IN_PROGRESS, no PASS claim.

## Networking (P2)
- FR-C1 GET https URL with TLS verify; invalid cert → block page with override flow. (P2 leg on `feat/p2-net`: ureq+rustls verify-always in `feather-net`, cert failures block as `Error::Cert` → `CertError` event + interstitial in `feather-webview`; host override UX remains shell policy.)
- FR-C2 Redirects (301/302/303/307/308) followed ≤20; loop detected → error. (P2 leg: manual redirect loop in `feather-net` with `TooManyRedirects`/`RedirectLoop` errors.)
- FR-C3 Cookies set/read per RFC 6265; third-party policy configurable. (P2 leg: RFC 6265 subset jar — Domain/Path/Max-Age/Expires/Secure/HttpOnly, host-only vs domain cookies, expiry/deletion; third-party blocking policy is the P3/F3 leg.) (Lane-48 perf leg: the §5.3 `Domain` ingress probe compares borrowed strings via `domain_matches_str` — no throwaway probe-cookie clone and no dead lowercased request-host copy; the accepted domain's single lowercased copy moves into the store and the host-only path lowercases the borrowed host once at store time. Accept/reject decisions and stored name/value/domain/path/flags are byte-identical, FR-X2 lossless — E-049; C3/F3/X3 stay IN_PROGRESS. Rebased onto `origin/main` c7fc50e (#95 lane-46 merged; lane-48 renumbered E-048→E-049 after main E-048 lane-46).) (Lane-55 perf leg: the `registrable_domain` empty-label fallback builds its single result directly from borrowed label slices — one pre-sized `String`, ASCII-lowercase pushed byte-wise — instead of lowercasing the whole host into a throwaway copy and collecting a label `Vec` per call; the lane-17 plain path was already borrowed. Trim/brackets/IP/single-label/last-two-labels results are byte-identical incl. uppercase in empty-label shapes, FR-X2 lossless — E-051; C3/F3/X3 stay IN_PROGRESS.) (Lane-57 perf leg: `set_from_headers`/`cookie_header_for` lend the borrowed host slice as the first-party top-site (no owned copy per store/send; the `allow_third_party` callee never reads it), the cookie send join is one pre-sized `String`, and `captured_secondary` builds one exact-size `Vec` — stored fields, send decisions, longest-path-first header bytes, and vary entries are byte-identical, FR-X2 lossless — E-055; C3/F3/X3 stay IN_PROGRESS.)
- FR-C4 Back/forward restores page state: **reload-only for v1.0** (no bfcache — deferred; bfcache = back/forward page-cache retention, not in v1.0 scope).
- FR-C5 `file://` relative resources resolve; `data:` URLs render.
- FR-C3 (cache leg, C3): in-memory HTTP cache (RFC 9111 subset) in
  `feather-net` — only final GET responses with explicit freshness
  (`Cache-Control: max-age`/`s-maxage`, future `Expires`, or the RFC
  9111 heuristic `Last-Modified` lifetime) and a storable status
  (200/301/404/410) are stored; `no-store`/`no-cache`/`private`
  responses and requests, `Authorization` requests, and `Vary: *`
  are never stored or served; `Vary` secondary request headers
  partition entries; `Set-Cookie` is stripped from stored copies;
  eviction is LRU by entry count + total bytes (defaults 256 /
  16 MiB, `0` disables); stale entries are refetched (no revalidation
  — `ETag`/conditional requests are a later leg). Hits skip the
  network and mark `Response::from_cache`; `WebView`
  builder/setter `cache_max_entries` + `clear_cache()` are host-only
  (shell `--no-cache` clears before load). HTTP/2 (ureq is HTTP/1.1)
  and disk cache remain later C3 legs — cache hits are not PASS
  evidence for the full C3 row. **Speedup follow-up (lane 10,
  `feat/lane10-nextleg`):** the cache serving path is allocation-free
  and single-pass — `Response::header` compares header names in place
  (no lowercased copy), `Cache-Control` parsing borrows `&str` tokens
  instead of allocating one `String` per directive, `vary_matches`
  compares captured secondary values in place, `HttpCache::get` finds
  hit/kept-validator and compacts stale entries in one pass with
  incremental byte accounting (was four scans + a full byte recount),
  and `parse_http_date`'s month/asctime handling borrows instead of
  allocating. Observable cache behavior is unchanged (pinned by
  `http_cache.rs` + new unit tests); a nightly Criterion bench
  (`benches/benches/cache_hit.rs`, worst-case full 256-entry scan)
  measures the hit path. Lossless optimization only (PERF §1.1a /
  FR-X2): no pixel/behavior change; C3 stays IN_PROGRESS, no PASS.
  **Lane-44 store-path follow-up:** `cacheable_response` borrows (same
  RFC 9111 §3 subset gate) and `Set-Cookie` is stripped in place on
  the single retained copy (`store_for_response` / `store_owned`) —
  the network store path clones the body once for retention (was
  twice: gate-clone + store-clone) and 304 revalidation retains two
  copies (was four); the caller-visible response keeps `Set-Cookie`.
  Pinned by `lane44_cache_store_path_lossless`; C3 stays IN_PROGRESS,
  no PASS (E-043). **Lane-47 store/peek follow-up:** the `Vary: *`
  gate borrows (`vary_has_star`, no owned name Vec), both store paths
  capture secondary keys from one `vary_scan`, and revalidation arms
  conditionals from borrowed validators (`peek_stale_validator`) —
  the full stale clone is taken only on a `304` hit (was: every
  revalidation attempt). Same gate decisions, vary keys, arming
  headers, and freshness/LRU accounting (FR-C3, FR-X2 lossless;
  pin `lane47_vary_scan_and_validator_peek_lossless`); C3 stays
  IN_PROGRESS, no PASS (E-046). **Lane-59 loader-key follow-up:**
  cache/redirect keys compare a parsed `Url` to stored keys in
  place (`url_str_equals_without_fragment`, first `#` = fragment
  delimiter in serialized URLs) instead of cloning the `Url` and
  reserializing per cache get/validator peek/304 peek/redirect
  hop/removal, and the chain top-host plus the jar's first-party
  `set_from_headers`/`cookie_header_for` wrappers borrow the host
  instead of building owned copies never read on the allow path
  (FR-C3/FR-F3, FR-X2 lossless; pin
  `lane59_borrowed_fragment_key_and_top_host_lossless`); C3/F3
  stay IN_PROGRESS, no PASS (E-061; renumbered E-056→E-057→E-061 after main E-056 lane-56/E-057 lane-57/E-058 lane-58/E-059 lane-60/E-060 lane-60).

## Shell (P3) — `browser/` app only; implemented via engine public API (FR-E/§1.1)
> Shell acceptance criteria apply to the `feather-browser` app, never to engine
> crates. The shell must achieve these without engine-internals access.
- FR-D1 Tabs: open/close/reorder/duplicate/restore; crash of one tab ≠ app crash (P4 isolation) or clear error (pre-P4).
- FR-D2 History/bookmarks persist across restarts (**SQLite** for history via rusqlite, JSON tree for bookmarks, atomic writes per DATA-MODEL §5).
- FR-D3 Find-in-page: highlight all, count, next/prev, case-insensitive.
  Engine leg (D5 cursor): `WebView::find(query)` selects the first
  match and returns `FindResults { matches, current }` (total +
  selected index) over the same case-insensitive scan as
  `find_matches()`; `find_step(backward)` moves the selection with
  wraparound; `find_current()` revalidates against the live document
  (JS DOM mutation clamps or clears a stranded selection, never a
  stale index); `clear_find()` drops the cursor. The cursor resets
  on every load and on `close`, mirroring the G1 focus cursor.
  Shell `--find=` prints offsets + `find: I of N`; `--find-next`/
  `--find-prev` step before printing (both together = usage error).
  Highlight painting of all/selected matches, the windowed find bar,
  and shell E2E remain follow-ups — D5 stays IN_PROGRESS, no PASS
  claim. **Speedup leg (lane 12, FR-X2 lossless):** `find_in_page`
  compares candidate windows in place with ASCII case folding
  (`eq_ignore_ascii_case`) instead of allocating a lowercased copy
  of every visited text node and tag per query, and the find cursor
  no longer clones/retains a match snapshot (it stores only the
  trimmed query + selected index; `find_current`/`find_step` always
  re-scanned). Byte offsets, non-overlapping stride, skip rules,
  and cursor semantics are unchanged.
- FR-D4 Downloads (C5 leg): engine detects `Content-Disposition:
  attachment` on http(s) loads (host opt-in `downloads_enabled`,
  default off = P2 render-everything behavior), emits
  `DownloadStarted {url, suggested_name}`, records a `Download`
  (sanitized basename, status, `Content-Length` size,
  executable-extension drive-by warning per SECURITY) and never
  renders the body. Shell `--downloads` lists detected downloads
  with the executable WARNING and exits. Save-dialog streaming,
  progress/pause/cancel, open-when-done and shell E2E remain
  follow-ups — C5 stays IN_PROGRESS, no PASS claim.
- FR-D5 Zoom 25–500%, per-origin memory optional.
- FR-D7 Settings/profiles/themes (D7 leg): shell-owned settings
  (`<profile>/settings.json`, schema 1, atomic tmp+rename; corrupt →
  `.bak` + defaults; no profile ⇒ defaults, nothing written) seed the
  engine options through the public API only: zoom (FR-D5), text
  scale + min-font floor (G3), theme/`prefers-color-scheme` (A13),
  JavaScript on/off, HTTPS-only (F4), reduced motion (X5), locale
  (G5), custom UA. CLI flags win over stored values;
  `--save-settings` persists the effective values (usage error
  without `--profile`). The TOML format named in DATA-MODEL §5,
  multiple-named-profiles UI, per-origin overrides, settings UI and
  shell E2E/manual QA remain follow-ups — D7 stays IN_PROGRESS, no
  PASS claim.
- FR-G3 Text scaling (G3 leg): host `text_scale` (builder +
  `set_text_scale`, clamped 100–200% per ACCESSIBILITY §2) scales
  every computed `font-size` on load and at runtime (recompute from
  retained CSS, no refetch; `em`/line-height follow), with a
  `min_font_size` floor (default 12px, 0 = off). Independent of
  page zoom (FR-D5): text scale never moves the CSS viewport width
  or the paint-list scale. Shell `--text-scale=`/`--min-font-size=`.
  (Lane-60 perf leg: the runtime recompute borrows the retained
  document/stylesheet in place — no per-change deep clone of the
  arena or snapshot for the read-only cascade/image walks;
  computed styles + intrinsic image hints byte-identical,
  FR-X2 lossless — E-059; G3/X3 stay IN_PROGRESS.)
  High-contrast (`prefers-contrast`) follow-up leg: host
  `ContrastPreference` (builder `contrast_preference` /
  `set_contrast_preference`, default `no-preference`) drives
  `@media (prefers-contrast: more|no-preference)` matching on
  every load; runtime switch re-parses retained author CSS without
  refetch, independent of the A13 color scheme and the text
  scale/floor. Shell `--contrast=`. Shell E2E and manual QA remain
  follow-ups — G3 stays IN_PROGRESS, no PASS claim.
- FR-A13 Dark mode (`prefers-color-scheme`): host scheme (light default,
  builder `color_scheme` / `set_color_scheme`) drives `@media
  (prefers-color-scheme: light|dark)` matching on every load; runtime
  switch re-parses the retained author CSS without refetch. Unknown
  scheme values match neither. Corpus both schemes = PASS evidence.
- FR-D8 Reader mode (P4): `WebView::reader_text()`/`reader_html()` extract
  title + heading/paragraph/list/quote blocks, excluding script/style/
  nav/header/footer/form chrome; shell `--reader` prints plain text.
  HTML output escapes all extracted text (no markup injection).

## Hardening (P4)
- FR-A9 Transforms: `transform` (translate/scale/rotate/skew/matrix,
  percent-of-box translates, `transform-origin`) resolves to a paint-time
  affine; layout geometry unchanged. `transition`/`animation` parse and
  sample (`sample_animations`, timing functions incl. cubic-bezier);
  `prefers-reduced-motion` returns base styles. Pure translations paint
  as bounds translation; any scale/rotate/skew component rasterizes by
  inverse sampling under the composed affine (nearest texel; singular
  affines paint nothing). Full 3D transforms remain out of scope.
  `skew(ax [, ay])` is one spec matrix (`d` stays 1; not `skewX` *
  `skewY` composition), and angles accept `deg`/`rad`/`turn`/`grad`.
- FR-E6 DevTools (CDP subset): host-opt-in only (`devtools_enabled`,
  default off); `Runtime.evaluate`, `Page.navigate/reload/getTitle`,
  `DOM.getDocument/querySelector/getOuterHTML`, `*.enable` no-ops;
  unknown methods → -32601. Shell `--cdp` serves stdio JSON-lines.
- FR-F2 Sandbox gate (ADR-009): single-process + capability model stays;
  multi-process remains Z6 DEFERRED. `SandboxPolicy` is deny-default;
  JS→host invokes require explicit host grants (`invoke_from_page`).
- FR-G2 A11y tree: `WebView::accessibility_tree()` yields role/name/
  level/live from DOM semantics (aria-label > alt > placeholder > text);
  decorative images + display:none excluded. Platform API mapping
  (AT-SPI/NSAcc/UIA/Android) is host work — no screen-reader claim yet.
- FR-G4 RTL lite: `direction` inherits; `text-align: start/end` flips
  under rtl. Bidi-lite (first-strong, runs, visual order) + grapheme-lite
  clusters in `feather-text`. **Lane-45 slice follow-up (FR-X2 lossless):**
  `directional_runs`/`visual_runs` and `grapheme_clusters` build each
  owned run/cluster `String` as one exact-size slice copy of its input
  byte range instead of reserving `text.len()` capacity for every
  run/cluster (O(runs × n) retained for multi-run text); boundaries,
  neutral attachment, joining folds, and the leading-joining-char
  fallback are unchanged, and the public `Vec<(BidiClass, String)>` /
  `Vec<String>` signatures are retained (E-044; G4 stays IN_PROGRESS,
  no PASS). **Logical box props leg (P4 follow-up,
  `feat/p4-g4-logical-nextleg20`):** `margin`/`padding`
  `-inline-start`/`-inline-end`/`-block-start`/`-block-end` longhands +
  `margin-inline`/`margin-block`/`padding-inline`/`padding-block`
  shorthands resolve against the element's final cascaded `direction`
  (LTR default; RTL flips inline sides; block sides are top/bottom in
  the horizontal writing mode) and feed the existing physical
  `ComputedStyle`/layout fields, keeping cascade position. **Logical
  inset/border leg (lane-6 follow-up on fd3e9ce):**
  `inset-inline-start`/`-end`/`-block-start`/`-block-end` +
  `inset-inline`/`inset-block` shorthands and the physical `inset`
  shorthand, plus `border-inline-*`/`border-block-*` longhands
  (`-width`/`-style`/`-color`) and `border-inline`/`border-block`
  shorthands, resolve against the element's final cascaded
  `direction` the same way (inline-start = left LTR / right RTL).
  **Logical float/clear leg (lane-8 follow-up on 67506db):**
  `float`/`clear` values `inline-start`/`inline-end` resolve against
  the element's final cascaded `direction` the same way (physical
  values and `none`/`both` pass through; `block-*` values are invalid
  here and dropped, never panic). Full UAX#9/#29 and vertical
  writing modes later. G4 stays
  IN_PROGRESS, no PASS claim.
- FR-G5 i18n: `builtin_strings(locale)` — en fallback merged under
  de/es; unknown locale → en; unknown key → key. Fluent loader plugs in
  at the shell (ACCESSIBILITY §5).
  **Shell leg (nextleg23):** `canonical_locale(tag)` in the engine
  trims, maps `_`→`-`, lowercases the primary subtag and resolves to
  a bundled locale (`en`/`de`/`es`, `BUILTIN_LOCALES`) otherwise `en`,
  so `DE-AT`/`de_AT`/`  de  ` all resolve `de`; the shell validates
  `--locale=` tags (ASCII BCP-47-ish, garbage → usage error exit 2),
  `--strings=PATH` loads a bounded JSON `{key:value}` file merged via
  `LocalizedStrings::with_overrides` (blank keys skipped), and
  `--dump-strings` prints the merged table sorted and exits. Fluent/
  gettext file formats, PluralRules/locale-aware date-number
  formatting, and persisting the override path in settings remain
  follow-ups. G5 stays IN_PROGRESS, no PASS claimed.
- FR-X5 baseline (automated subset): `contrast_ratio` (WCAG ≥4.5:1
  check), font-size floor check, reduced-motion honoring; keyboard-only
  + Orca manual legs remain release-gate follow-ups.
- FR-G1 Keyboard (engine leg): sequential tab order (positive
  `tabindex` ascending, then document order; hidden subtrees,
  `disabled`, `tabindex<0`, `input[type=hidden]`, `a` without `href`
  excluded); `WebView::tab_order()`/`move_focus()`/`focused_node()`/
  `clear_focus()` cursor with wrap-around and `autofocus` on load.
  Visible focus ring, shell Tab handling, skip links, and the manual
  keyboard pass remain follow-ups — corpus/manual evidence is the
  PASS gate, not this leg alone.

## Embed API (P0–P2) — the Engine deliverable (`engine/feather-webview`)
- FR-E0 Engine independence: engine builds/tests/publishes with `browser/`
  removed; no engine source references shell types (CI boundary check, ADR-005).
- FR-E1 `load_html`/`load_url`/`eval` return Results; panics across FFI boundary forbidden.
- FR-E1 (IPC leg, E2): `window.feather.invoke(method, args)` queues one
  page→host invoke (JSON args, 16 MB cap) drained after load/eval/turn;
  forwarded as `WebViewEvent::Ipc` only when the method is both
  registered by the host (`register_ipc_handler`) and granted by the F2
  `SandboxPolicy`, else the page Promise rejects -32601 without
  forwarding. Host answers via `respond_ipc(id, Ok/Err)` resolve/reject
  (next turn; oversize results reject -32600). Host→JS
  `invoke_handler` pushes reach a page `window.feather.onInvoke`
  handler (queued until registered). F2 deny-by-default and the
  prior stub (emit + `Null` return) are preserved where specified.
- FR-E2 Navigation/title/console events delivered to host callbacks.
  **E3/H3 console leg (P1, `feat/p3-nextleg12-e3-console`):** page
  `console.log/info/warn/error/debug` (args space-joined, `debug`
  maps to Log) queue on the feather-js bridge (1024-entry / 16 KiB
  per-message caps, oldest dropped) and drain to the host as
  `WebViewEvent::Console{level, text}` after page load, host
  `eval`, and event-loop turns — in emission order, exactly once
  (API-SPEC §1). Page-script errors additionally queue a Console
  error (`page script failed: …`) while the load still finishes
  (FR-B1: errors logged, page continues). JS-disabled pages emit
  nothing (FR-B5). Shell `--console` prints `level: text` lines.
  Console pane/dev-overlay UI remains a shell follow-up.
- FR-E3 Headless render returns RGBA buffer of viewport.
- FR-E5 Custom protocol handlers + resource interception (E5 leg):
  host registers one handler per scheme via
  `register_protocol_handler(scheme, handler)` (`Box`/`Arc<dyn Fn(&str)
  -> Option<Vec<u8>>>`, host-only — pages can never register).
  Scheme matching is ASCII case-insensitive with an optional
  trailing `:`; re-registration replaces; `unregister_protocol_handler`
  removes; `protocol_schemes()` lists registered schemes sorted.
  Built-in schemes (`http`/`https`/`file`/`data`/`about`) and
  malformed schemes are refused (`Error::InvalidUrl`) and can never
  be shadowed. Dispatch happens before built-in handling for
  top-level `load_url` navigations (bytes decoded as HTML, base =
  request URL) and for stylesheet/image subresource fetches
  (resolved absolute URL). A handler returning `None` (or bytes over
  `MAX_PROTOCOL_RESPONSE_BYTES` = 16 MiB) declines: top-level loads
  fall through to built-in handling (`InvalidUrl` for unknown
  schemes), subresource fetches degrade to "not loaded" — never a
  hard error. No async/network/CORS interception surface in this
  leg; E5 stays IN_PROGRESS — no PASS claim (integration tests in
  `protocol_handlers.rs`; CI proves execution).

## Security (cross-cutting)
- FR-F1 Cross-origin access blocked (DOM/storage/network per SOP).
- FR-F2 CSP headers enforced (script/style/img/connect sources reported/blocked, per SECURITY §4).
- FR-F3 Dangerous URLs (`javascript:` in address bar) confirmation/blocked by default.
- FR-F4 Pages cannot read host filesystem except via explicit embed APIs/host grants. **F4 HTTPS-only leg (P3, `feat/p3-nextleg3-f4-httpsonly`):** host flag `WebViewBuilder::https_only` + `WebView::set_https_only()` (default off, host-only); when on, top-level `http://` loads upgrade to `https://`, plain-`http://` subresources are refused (no fetch), and https→http downgrade redirects are refused with a block page. Mixed content on https pages stays blocked regardless of the flag. Shell `--https-only`.
- FR-F5 Permissions (camera/mic/geo/notifications) deny-by-default with prompt (**F5 leg, `feat/p3-nextleg4-f5-permissions`:** host `PermissionPolicy` keyed by `(origin, permission)`; `WebView::request_permission()` returns `Prompt` and emits `PermissionRequested` until the host answers via `respond_permission(id, granted)`; stored `Granted` short-circuits re-prompts, `Denied` stays denied; unknown ids never grant. Shell `--permissions=LIST` grants to the loaded origin only.)

## Cross-cutting — Lossless Optimization / Normal Rendering (PERF §1.1a)
- FR-X1 **Pixels:** every corpus page (ordinary + heavy) renders within
  screenshot tolerance (<0.5% pixels differ) at all tested viewports/zooms.
- FR-X2 **Behavior:** DOM/layout/scripting/animation match spec behavior;
  optimization never alters layout, paint, or script results (F2). (Lane-42 perf leg: `feather-paint` image/box-shadow/transformed blits slice visible row-segments once instead of per-pixel `get_mut(idx)`; sampling/rounding/skips/blend order byte-identical, FR-X2 lossless (E-044); A9/X3 stay IN_PROGRESS, no PASS.) (Lane-46 perf leg: layout inline flush consumes `feather-text::wrap_first_line` borrowed slices per line instead of re-wrapping all remaining text + `find` + clone per line; greedy packing/widths/char-breaks/align/float bounds byte-identical, FR-X2 lossless (E-048); X3 stays IN_PROGRESS, no PASS.) (Lane-49 perf leg: `feather-css` cascade apply borrows `(property, value)` directly — no per-winner owned temp `Declaration`/`value.to_string()` in `compute_styles`; cascaded/inherited/logical-mapped results byte-identical, FR-X2 lossless (E-054; renumbered E-053→E-054 after main E-053 lane-54); A3 stays PASS, X3 stays IN_PROGRESS, no PASS.) (Lane-56 perf leg: layout inline flush streams inline-element subtree text via `Document::append_text_content` into the flush buffer (no throwaway `text_content` String per inline element per layout); separator/geometry byte-identical, FR-X2 lossless (E-055); A4/A5 stay PASS, X3 stays IN_PROGRESS, no PASS.) (Lane-60 perf leg: `feather-webview` runtime style recompute + JS-adopt image recollect borrow the retained document/snapshot in place — no deep arena/stylesheet clone per text-scale/min-font change or script adoption; computed styles, intrinsic `<img>` hints, and decoded bytes byte-identical, FR-X2 lossless (E-059); A7 stays PASS, G3/X3 stay IN_PROGRESS, no PASS.)
  optimization never alters layout, paint, or script results (F2). (Lane-42 perf leg: `feather-paint` image/box-shadow/transformed blits slice visible row-segments once instead of per-pixel `get_mut(idx)`; sampling/rounding/skips/blend order byte-identical, FR-X2 lossless (E-044); A9/X3 stay IN_PROGRESS, no PASS.) (Lane-46 perf leg: layout inline flush consumes `feather-text::wrap_first_line` borrowed slices per line instead of re-wrapping all remaining text + `find` + clone per line; greedy packing/widths/char-breaks/align/float bounds byte-identical, FR-X2 lossless (E-048); X3 stays IN_PROGRESS, no PASS.) (Lane-49 perf leg: `feather-css` cascade apply borrows `(property, value)` directly — no per-winner owned temp `Declaration`/`value.to_string()` in `compute_styles`; cascaded/inherited/logical-mapped results byte-identical, FR-X2 lossless (E-054; renumbered E-053→E-054 after main E-053 lane-54); A3 stays PASS, X3 stays IN_PROGRESS, no PASS.) (Lane-56 perf leg: layout inline flush streams inline-element subtree text via `Document::append_text_content` into the flush buffer (no throwaway `text_content` String per inline element per layout); separator/geometry byte-identical, FR-X2 lossless (E-055); A4/A5 stay PASS, X3 stays IN_PROGRESS, no PASS.)
- FR-X3 **No identity/content hacks:** no UA spoofing, content stripping, or
  default resource blocking used as a memory shortcut (F4).
- FR-X4 **Exact restore:** inactive-tab shedding restores DOM/scroll/JS state
  exactly on activation (F5); any degradation is explicit and user-visible (F6).

## Mobile Platforms (P0/P3/P5) — ADR-006 mobile-first (Android → iOS → desktop)
- FR-M1 Android engine host: corpus renders pixel-identical (FR-X1 tolerance) on the Android surface at 1x/2x/3x density; touch tap/scroll, IME text entry, pause/resume lifecycle, and app-private data dir all work; engine-only ≤3 MB idle / ≤20 MB total heavy-page budgets hold on the CI emulator (PERFORMANCE §1, measured per §3/§4 protocol adapted to Android).
- FR-M2 Android consumer shell: tabs/address bar/touch navigation/back gesture work using only the `feather-webview` public API (FR-E0 boundary check green with desktop shell removed).
- FR-M3 iOS engine host + consumer: same criteria as FR-M1/FR-M2 on iOS simulator/device via CI macOS runners; sandbox data dir honored; no local-build evidence accepted (AGENTS.md §2.2).

## Error Handling
All user-facing errors: human message + details expander + retry where sensible.
No silent failures; no raw panic text in release builds.
