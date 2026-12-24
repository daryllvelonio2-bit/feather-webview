# Web Standards & Compatibility — Feather

Target: implement WHATWG/W3C specs incrementally; claim only what's tested.

| Area | Spec baseline | MVP depth | Later |
|---|---|---|---|
| HTML parsing | WHATWG HTML §13.2 | tokenizer+tree, errors recovered | full table foster, foreign content (SVG/MathML) |
| DOM | WHATWG DOM | core node ops, selectors, events | MutationObserver, Range, shadow DOM |
| CSS | CSS2.1 + Cascade/Values/Box/Flexbox | selectors L3, cascade, box model, flex | Grid, transforms, animations, container queries |
| JS | ECMAScript (via Boa) + HTML scripting hooks | DOM bindings, timers, promises | modules, Workers, WASM |
| Fetch/HTTP | Fetch, HTTP semantics, Cookies RFC6265/6265bis | GET, redirects, cookies, cache basics | HTTP/2, SW/manifest |
| URL | WHATWG URL | parse/resolve/serialize | — |
| Encoding | WHATWG Encoding | UTF-8 + sniff meta charset | legacy encodings |
| Images | formats | PNG/JPEG/GIF | WebP, AVIF, SVG |
| Fonts | CSS Fonts, OpenType | system fonts, weight/size/style match | variable fonts, webfonts (@font-face) |
| A11y | WCAG 2.2, ARIA | keyboard/focus | full a11y tree (AT-SPI/NSAccessibility/UIA) |
| Security | CSP, Mixed Content, Permissions | SOP + CSP enforce | site isolation |

## Conformance Testing
- WPT (web-platform-tests) subset in `engine/tests/wpt/`, runner reports pass/fail/skip per file; dashboard = counts in CI logs + committed `WPT-STATUS.md`.
- Screenshot corpus: curated pages → PNG diff (<0.5% pixels differ tolerance) in CI.
- No feature is "done" until its WPT/suite entries pass or are explicitly waived in an ADR.

## Lossless Optimization Policy (binding — PERFORMANCE §1.1a)
Feather renders websites **normally, unchanged**: same layout, paint, and
behavior as a spec-conformant browser; optimization shrinks memory/CPU only.
- **Allowed (retention-only):** display-scaled image retention re-decodable
  from source at the exact rendered size (pixel-identical at that size),
  transient layout, cache/tab retention caps that restore state exactly.
- **Forbidden (page-changing):** altering content/layout/paint/scripts to save
  memory, spoofing identity, default blocking/mutation of page resources.
- Any pixel-affecting optimization must pass F1–F6 (§1.1a) and is ADR-gated;
  budget-vs-fidelity conflict ⇒ fidelity wins.

## Compatibility Policy
Unknown CSS properties/values: ignore (never crash). Unknown HTML elements: render as inline-container (spec "generic" path). Unsupported JS APIs: `undefined` + console warning (dev), never throw host errors into page unexpectedly.

## Interop Goals (by phase)
P0: static docs/news/Wikipedia-text render recognizably. P1: interactive widgets (tabs, forms).
P2: real sites load. P3: daily-driver static browsing. P4: security/a11y baselines.
