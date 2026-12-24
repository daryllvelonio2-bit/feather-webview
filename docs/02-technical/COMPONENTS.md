# Component Design — Feather

## feather-html (Parser)
- Tokenizer: WHATWG states (data, tag-open, attr-name/value, char-ref, comment,
  doctype, rawtext/RCDATA for script/style/title/textarea).
- Tree builder: insertion modes (initial → in-head → in-body …), foster parenting
  for tables (budget: basic tables P0, full foster P3).
- Output: DOM mutations via callbacks (no intermediate string copies).
- Error recovery: never panic; on deviation follow spec "anything else" clauses.
- Interfaces: `Parser::parse(&str/bytes, sink: &mut DomBuilder) -> Result<ParseStats>`.
- Tests: WPT `html/` subset, fuzz target (no-panic + round-trip invariants).

## feather-dom
- Arena: `Vec<Node>` + free list; `NodeId = u32` index; Generational? (no—single-threaded DOM, stale IDs = bug caught in debug asserts).
- Node kinds: Document, Element{tag, attrs}, Text(String), Comment, Doctype.
- Attrs: small-vec of (interned name, value); fast `get_attr`.
- Events: listener lists per node; dispatch with capture/target/bubble phases.
- Mutations bump `document.version` + invalidate style/layout scopes (record dirty nodes, not whole-tree).

## feather-css
- Parser: stylesheet → rules (selector list + declaration block); tolerant error recovery (drop bad decl, keep rule).
- Selectors: type, class, id, attr, descendant/child/sibling, pseudo-classes (first-child, nth-child, hover…), pseudo-elements (::before/::after P3).
- Cascade: origin (UA < author < inline < author !important …), specificity (a,b,c), source order.
- Values: lengths (px/em/rem/%/vw/vh), colors (named/hex/rgb/hsl), keywords; computed→used value pipeline.
- Shorthands expanded at parse: margin/padding/border/font/background.
- Custom properties `var()` (P3), `@media` (width/color-scheme) (P0/P3).

## feather-layout
- Box tree built from styled DOM: BlockBox, InlineBox/TextBox, FlexContainer (later: TableBox, positioned).
- Block layout: width solving (auto margins), height stacking, margin collapsing (basic rules P0).
- Inline: line breaking over words/boxes using text metrics; baseline alignment.
- Flex: main/cross sizing, grow/shrink/basis, wrap, justify/align (no grid until flex solid).
- Positioning: static/relative P0; absolute/fixed P3; sticky research.
- Output: `LayoutBox { rect, children }`, absolute coords in page space; scroll offsets applied at paint.
- Incremental: dirty-subtree relayout when available (P3); full relayout acceptable P0 with bench guard (<16 ms/page target for simple pages).

## feather-text
- Font discovery: system fontconfig (Linux) / CoreText / DirectWrite /
  Android FontConfig behind platform trait; embedded fallback font for
  headless/CI (one OFL font, e.g. DejaVu Sans subset shipped in tests only).
  Platform order Android → iOS → desktop (ADR-006); discovery stays a
  host-seam adapter, never engine-core code.
- Metrics/raster: `fontdue` (measure + rasterize glyphs to alpha masks), glyph cache keyed (font_id, px, glyph_id).
- Shaping: MVP = simple LTR Latin (advance widths, kerning off); P4 adds harfbuzz-equivalent (`rustybuzz` or own subset) + bidi.
- Line breaker: greedy word wrap; hyphenation off (P0).

## feather-paint
- Paint list: ordered ops (FillRect, Border, Text{glyph runs}, Image{rect,src}).
- Rasterizer: CPU, writes RGBA u32 into surface buffer; clipping stack; alpha compositing (source-over, integer math, SIMD-friendly loops).
- Text: blit glyph alpha masks with tint color; subpixel positioning rounded (no LCD subpixel P0).
- Damage: track dirty rects; present() copies damage+margin.

## feather-js
- Trait `JsEngine { eval, call, set_host_fn }`; impl A: Boa. No direct DOM types leak—bindings via `DomBridge` trait implemented by feather-dom.
- Bindings: window/document/element subset first (querySelector(All), getElementById, createElement, appendChild, textContent, classList, style, addEventListener, onclick…).
- Event loop integration: tasks queue (timers, promises/microtasks, fetch
  callbacks) pumped between host events (winit desktop; Android/iOS host
  loop on mobile, ADR-006 — pause/resume lifecycle honored, idle stays
  blocked); rAF aligned to redraw.
- Sandboxing: no FS/network globals; only granted host bridges; fuel/step limit optional (debug).
- Later: own VM behind same trait (ADR-004 decision gate at P1 exit).

## feather-net
- Loader state machine: idle → DNS/TLS → request → redirect chain → stream → done/error; cancellable. (P2 leg: synchronous `Loader::get` implementing the chain; cancellation lands with the async loader.)
- HTTP/1.1 via rustls; header parse (case-insensitive), chunked/gzip decode. (P2 leg: ureq 3 HTTP/1.1 + rustls/aws-lc-rs/webpki-roots, gzip — ADR-008.)
- Cache: memory LRU (byte-capped) MVP; disk cache P4 as files + index.json (DATA-MODEL §5). (P4 — not in the P2 leg.)
- Cookies: jar serde to profile dir; domain/path/expiry rules. (P2 leg: in-memory RFC 6265 subset jar with domain/path/expiry/Secure/HttpOnly; serde-to-profile-dir persistence is a later leg.)
- Subresources: CSS/images/scripts fetched through same loader with priority (CSS > img). (P2 leg: linked stylesheets then `<img>` fetched through the same loader against the final document URL; scripts follow the JS leg.)

## Ownership split (ENGINE-BOUNDARY / ADR-005) — read first

Everything in this doc above this line lives in **`engine/`** and is reusable
without the browser. The two crates below are the seam: `feather-webview` is
engine-side (public API); `feather-browser` is shell-side and may only use
that public API. Nothing engine-side may know the shell exists.

## feather-webview (engine public API — `engine/feather-webview`)
- `WebView` struct owns engine+surface; methods mirror Functional Spec FR-E.
- Embedder owns the window/chrome; engine renders into the provided surface
  (or its own offscreen/headless target). No browser UI concepts here.
- IPC (embed): `invoke(method, args_json)` ↔ JS `window.feather.invoke(...)` Promise-based; allowlist per host.
- Hooks/events for shell policy: navigation veto, title/load events, permission
  requests, cert errors, download/response notifications (see API-SPEC §2).

## feather-browser (shell — `browser/feather-browser`, separate deliverable)
- Depends ONLY on `feather-webview` public API (ENGINE-BOUNDARY E3).
- Tabs model (`Vec<Tab>` each owning a `WebView`), address bar, find bar UI,
  history (SQLite)/bookmarks/downloads stores (JSON/SQLite per DATA-MODEL §5), settings & profiles.
- Contains zero parsing/layout/rendering/networking logic of its own; needs go
  through public API extensions (ADR-gated), never engine internals.

## Cross-cutting
- Errors: `thiserror` enums per crate; no `unwrap` in release paths (deny lints).
- Logging: `tracing` spans around parse/layout/paint/load.
- IDs/versioning: `document.version: u64` incremented per mutation batch.
