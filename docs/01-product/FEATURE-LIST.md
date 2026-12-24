# Feature List — Feather (Full Browser + Webview)

Priority: **M**ust (MVP) / **S**hould / **C**ould / **W**on't (initially).
Phase: P0 static viewer → P1 JS → P2 network → P3 shell → P4 hardening.

## A. Rendering Engine

| # | Feature | Pri | Phase |
|---|---|---|---|
| A1 | HTML tokenizer + tree construction (WHATWG) | M | P0 |
| A2 | DOM (elements, text, attributes, events) | M | P0 |
| A3 | CSS parser, cascade, specificity, inheritance | M | P0 |
| A4 | Layout: block, inline, flexbox (grid later) | M | P0 |
| A5 | Box model, normal flow, floats basics | M | P0 |
| A6 | Text shaping/bidi (complex scripts), line breaking | S | P0/P4 |
| A7 | Images (PNG/JPEG/GIF/WebP/SVG), `<img>` sizing | S | P0 |
| A8 | Painting: backgrounds, borders, shadows, opacity | M | P0 |
| A9 | Transforms, animations/transitions | C | P4 |
| A10 | Canvas 2D / WebGL | C | P5 |
| A11 | Video/audio (`<video>`, `<audio>`) | C | P5 |
| A12 | Print + PDF export | S | P3 |
| A13 | Dark mode (`prefers-color-scheme`) | S | P3 |

## B. JavaScript

| # | Feature | Pri | Phase |
|---|---|---|---|
| B1 | JS engine execution (Boa behind trait; own VM = Z5, deferred) | M | P1 |
| B2 | DOM APIs: querySelector, createElement, classList, style | M | P1 |
| B3 | Events: click/input/key/load, bubbling, preventDefault | M | P1 |
| B4 | Timers (setTimeout/Interval), Promise/microtasks | S | P1 |
| B5 | fetch/XHR via networking layer | S | P2 |
| B6 | Modules (ESM), JSON, Intl basics | S | P1 |
| B7 | Web APIs roadmap: Storage, IndexedDB, Workers, WASM | C | P4/P5 |

## C. Networking

| # | Feature | Pri | Phase |
|---|---|---|---|
| C1 | HTTP/1.1 client, redirects, cookies | M | P2 |
| C2 | HTTPS/TLS (rustls), cert errors UX | M | P2 |
| C3 | HTTP/2, caching (disk/memory), compression | S | P2/P4 |
| C4 | `file://`, `data:`, `about:` URLs | M | P0/P2 |
| C5 | Downloads manager | S | P3 |
| C6 | Proxy support, custom UA | C | P3 |

## D. Browser Shell (the `feather-browser` app — `browser/`, separate deliverable)

Shell features are NOT engine features. The browser app implements these using
only the engine's public API (ENGINE-BOUNDARY §4). If a shell feature needs new
engine capability, it lands as an engine public-API extension first (ADR-gated).

| # | Feature | Pri | Phase |
|---|---|---|---|
| D1 | Window, back/forward/reload/stop | M | P2/P3 |
| D2 | Address bar (URL/search), suggestions | M | P3 |
| D3 | Tabs (open/close/reorder/pin/restore) | M | P3 |
| D4 | History, bookmarks/favorites | S | P3 |
| D5 | Find-in-page | S | P3 |
| D6 | Zoom, fullscreen, new window | S | P3 |
| D7 | Settings, profiles, themes | C | P3/P4 |
| D8 | Reader mode / text-only mode | C | P4 |
| D9 | Extensions (WebExtensions subset) | W | — (DEFERRED, Z2) |
| D10 | Password manager / sync | W | — |

## E. Embeddable Webview API — the Engine (library, `engine/feather-webview`)

This is the product. Fully independent of `browser/` (ADR-005): must build,
test, and publish standalone; every other shell/app is just a consumer.

| # | Feature | Pri | Phase |
|---|---|---|---|
| E1 | `WebView::new()`, `load_url`, `load_html` | M | P0/P2 |
| E2 | `eval`, JS<->Rust IPC (`post_message`/invoke) | M | P1 |
| E3 | Lifecycle events (nav, load, title, console) | M | P1 |
| E4 | Headless/offscreen rendering to pixels | S | P2 |
| E5 | Custom protocol handlers, resource interception | S | P2 |
| E6 | DevTools protocol (CDP subset) / inspector | C | P4 |

## F. Security & Privacy

| # | Feature | Pri | Phase |
|---|---|---|---|
| F1 | Origin model, same-origin policy, CSP | M | P1/P2 |
| F2 | Process/site isolation or capability sandbox (multi-process = Z6, deferred) | S | P4 |
| F3 | Cookie controls, third-party cookie blocking | S | P3 |
| F4 | HTTPS-only mode, mixed-content blocking | S | P2/P3 |
| F5 | Permissions API (camera/mic/geo — deny by default) | S | P3 |
| F6 | No telemetry; OS-permissions local storage (encryption at rest = P4 sub-item, needs design) | M | P0 |

## G. Accessibility & i18n

| # | Feature | Pri | Phase |
|---|---|---|---|
| G1 | Keyboard navigation, focus ring, tab order | M | P3 |
| G2 | Screen-reader tree (a11y API) | S | P4 |
| G3 | Zoom/text scaling, high contrast | S | P3 |
| G4 | RTL layout, Unicode/emoji, IME input | S | P4 |
| G5 | Localized UI strings (i18n framework) | C | P4 |

## H. Developer Experience

| # | Feature | Pri | Phase |
|---|---|---|---|
| H1 | Cargo workspace, examples/, bench/, fuzz targets | M | P0 |
| H2 | WPT conformance runner + dashboard | S | P1 |
| H3 | Console logs, error overlay (dev builds) | S | P1 |
| H4 | `cargo install`/release binaries via GitHub Actions | M | P2 |

## I. Mobile Platforms (mobile-first, ADR-006 — Android → iOS → desktop)

The engine core is platform-neutral; mobile work is the host seam
(`feather-webview` platform surface/input/lifecycle/data-dir adapters) plus
the first consumer shell. Desktop remains in the finish line after mobile.

| # | Feature | Pri | Phase |
|---|---|---|---|
| M1 | Android engine host: surface, touch input, IME, lifecycle (pause/resume), density/viewport, app data dir; CI emulator install proof | M | P0 |
| M2 | Android consumer shell: tabs/address bar/touch navigation on the public API only (first `browser/` consumer) | M | P3 |
| M3 | iOS engine host + consumer: surface, touch/IME/lifecycle, sandbox data dir; CI macOS-runner/simulator proof | S | P5 |

## Explicitly Deferred / Won't-Fix Initially (finish-line exclusions: TEST-RECORDS Z1–Z7)

Full Chrome parity (**Z1**), extensions marketplace/store (**Z2**; D9 subset
needs its own ADR first), account sync / cloud profiles (**Z3**; PRIVACY:
no accounts, no phone-home), own JS
VM replacing Boa (**Z5**; ADR-004 trigger), multi-process sandbox / site
isolation (**Z6**; ADR-002 — single-process + capability model until the
P4 gate), GPU compositing as default (**Z7**; `wgpu-surface` stays optional
until the software path is solid). Each item is a permanent `DEFERRED` row
in TEST-RECORDS §Z; none enters the v1.0 finish line without an ADR.
Mobile ports (**Z4**) are **no longer deferred**: ADR-006 (mobile-first)
schedules them as M1–M3 (§I above) and flips Z4 to `WAIVED` citing the ADR.
