# Glossary — Feather

| Term | Meaning |
|---|---|
| Engine | The reusable webview (`engine/`): parser, DOM, CSS, layout, paint, JS, network, public API. A complete product by itself. |
| Shell / Browser | The literal Feather browser app (`browser/`): tabs, address bar, history UI. One consumer of the engine. |
| WebView | An engine instance rendering one document (per tab in the shell). |
| DOM | Document Object Model — the in-memory tree of elements/text. |
| Arena | `Vec`-backed storage for DOM/layout nodes; IDs are indices, no per-node heap boxes. |
| Cascade | CSS rule resolution: origin → specificity → source order. |
| Damage rect | The minimal screen region needing repaint (draw-on-change). |
| Surface | Trait abstracting the pixel target: `SoftbufferSurface`
  (desktop), mobile host surfaces (Android/iOS, ADR-006), offscreen buffer, future `WgpuSurface`. |
| JsEngine trait | Abstraction over the JS runtime (Boa impl today; swappable per ADR-004). |
| Capability model | Host access for page JS only via explicitly granted bridges; default-deny (ADR-002). |
| SOP | Same-Origin Policy: origin = scheme+host+port partitions DOM/storage/cookies. |
| WPT | Web Platform Tests — the cross-browser conformance suite (subset tracked in `engine/tests/wpt/`). |
| ADR | Architecture Decision Record (`docs/02-technical/adr/`). |
| Boundary (engine∥browser) | The one-way dependency contract: browser → engine public API only (ENGINE-BOUNDARY.md, ADR-005). |
| Headless | Engine rendering without a window (offscreen RGBA), for CI/servers/tests. |
| MSRV | Minimum Supported Rust Version (latest stable −1). |
| DCO | Developer Certificate of Origin — `git commit -s` sign-off. |
| IPC | Inter-Process-style Communication in one process: `window.feather.invoke` JS→host / `invoke_handler` host→JS (API-SPEC §4). |
| Corpus | Pinned set of test pages + golden screenshots (ordinary + heavy), regenerated only in reviewed PRs. |
| RSS | Resident Set Size — process memory actually resident; the budget metric (PERFORMANCE §1). |
| CSP | Content Security Policy (FR-F2): script/style/img/connect source restrictions. |
| SemVer | Semantic Versioning; 0.x may break, API freezes at 1.0 (RELEASE.md). |
| bfcache | Back/forward page cache — **not in v1.0** (FR-C4 is reload-only). |
| Omnibox | Address bar (D2): URL + search entry with suggestions. |
| CDP | Chrome DevTools Protocol — E6 implements a subset only; no Chrome-parity claim (Z1). |
| cargo-fuzz | Nightly fuzz harness for parsers (X4); crashers become regression corpus. |
| Golden PNG | Reference screenshot compared against render output (tolerance <0.5% pixels, FR-X1). |
| NodeId / TabId | Arena indices identifying DOM/layout nodes and shell tabs. |
| DomBridge | Trait adapting the JS engine to Feather's DOM (feather-js). |
| Profile / XDG data dir | Per-user data location (history/cookies/cache); XDG on Linux (PACKAGING §2, P3 ADR finalizes). |
| AT-SPI | Linux accessibility bus API used by the G2 screen-reader tree (P4). |
| Interned strings | Deduplicated string storage (small strings inline) for atoms/labels. |
