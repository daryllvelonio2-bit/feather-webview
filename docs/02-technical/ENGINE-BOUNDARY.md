# Engine / Browser Boundary — Feather

Normative specification of the independence contract between the reusable
webview engine (`engine/`) and the Feather browser shell (`browser/`).
Implements ADR-005. Any change to this contract requires a new ADR.

## 1. The Two Deliverables (same repo, different folders)

| Deliverable | Folder | What it is | Depends on |
|---|---|---|---|
| **Feather Engine** (webview) | `engine/` | Complete embeddable webview: parser, DOM, CSS, layout, paint, JS, network, public Rust API | Nothing in this repo except its own crates |
| **Feather Browser** (app) | `browser/` | The literal browser: tabs, address bar, history, bookmarks, downloads, settings UI | Engine's public API only (`feather-webview` crate) |

Both live in one repository/workspace for convenience, but they are
independently buildable, testable, versionable, and releasable. The browser is
**one consumer** of the engine — the reference consumer, not the owner.

```
  browser/feather-browser          (app: shell UI, tabs, profile, history)
        │  depends ONLY on public API
        ▼
  engine/feather-webview           (public embed API: WebView, events, hooks)
        │  re-exports / composes
        ▼
  engine/feather-{html,dom,css,layout,text,paint,js,net}   (engine internals)
```

There is **no arrow back**: nothing under `engine/` may depend on, reference,
or feature-gate on anything under `browser/`.

## 2. Folder / Crate Layout

```
feather-webview/
├── engine/                       # ★ standalone, reusable, publishable
│   ├── feather-html/             # tokenizer + tree builder (WHATWG)
│   ├── feather-dom/              # arena DOM, events
│   ├── feather-css/              # parser, cascade, values
│   ├── feather-layout/           # box tree, block/inline/flex
│   ├── feather-text/             # fontdue wrapper, shaping cache
│   ├── feather-paint/            # paint ops, software rasterizer, Surface trait
│   ├── feather-js/               # JsEngine trait + Boa impl, DOM bindings
│   ├── feather-net/              # loader, HTTP/HTTPS, cache, cookies
│   ├── feather-webview/          # PUBLIC embed API (the only engine surface
│   │                             #   other code may program against)
│   ├── tests/                    # engine tests: corpus, WPT subset, fuzz seeds
│   └── fuzz/                     # cargo-fuzz targets
├── browser/                      # ★ the literal browser app
│   ├── feather-browser/          # binary crate: tabs/address/history/settings
│   └── assets/                   # icons, themes, new-tab page
├── examples/ (planned, H1/P0 — not yet created)                     # small programs using ONLY the engine API
│   └── minimal-webview.rs        # proves engine works without the browser
├── benches/                      # engine micro-benchmarks (parse/layout/paint)
└── docs/
```

Rules:
- `engine/feather-webview` is the facade: it re-exports exactly the public API.
  Internal crates are `pub(crate)`-disciplined; consumers must not depend on
  `feather-html`, `feather-css`, etc. directly (except crates.io consumers who
  explicitly opt into an internal crate — documented as unstable).
- `browser/feather-browser` is a binary; it contains **no** parsing/layout/
  rendering/networking logic of its own. If a feature needs engine behavior,
  it goes through the public API — or the API is extended by ADR.
- `examples/` may only use the public API (they are compile-checked proof that
  the engine stands alone).

## 3. Independence Requirements (all normative)

E1. **No reverse dependency.** No file under `engine/**` imports or names
    `feather_browser` / `browser/` types. Enforced by CI boundary check (§6).
E2. **No shell concepts in the engine.** Tab UI, address bars, history
    *presentation*, bookmarks UI, settings screens, and profile management UX
    do not exist in engine code. The engine knows pages, navigation, and
    storage primitives — not browser chrome.
E3. **Public-API-only consumption.** `browser/` depends on exactly one engine
    crate: `feather-webview` (path dep in-workspace; version dep for releases).
E4. **Engine builds standalone.** `cargo build/test -p feather-webview`
    (and every engine crate) passes with `browser/` deleted. CI verifies this.
E5. **No engine feature flags for shell behavior.** Engine features are
    engine concerns only (`js`, `net`, `offscreen`, `wgpu-surface`...).
    "Browser mode" is not an engine feature.
E6. **Shell state stays in the shell.** History, bookmarks, downloads list,
    settings, UI themes, and session/tab layout are owned by `browser/`
    code and its own storage (Data Model §5 persistence splits engine-owned rows (cookies/cache/storage) from shell-owned rows (history/bookmarks)).
    The engine persists only what an embedder asks it to (cache, cookies,
    storage) via explicit config (`data_dir`).
E7. **Windowing is embedder-owned.** The engine never creates the browser's
    chrome window. It renders into a host-provided surface/window (or its own
    minimal demo window in `examples/`). The browser passes its content area
    surface to the engine (§4).
E8. **Headless/offscreen first-class.** `render_offscreen` and
    `HeadlessWebView` exist in the engine with no window at all — required for
    CI, servers, tests, and non-UI embedders.
E9. **Independent versioning & release.** Engine crates follow SemVer on their
    own track; the browser app versions separately and pins an engine version.
    Either can be released without the other (see Release spec §engine-browser split).
E10. **Publishability.** Every `engine/*` crate has a standalone `Cargo.toml`
    (name, version, license, description, readme) buildable from a copied-out
    `engine/` directory. No crate may reference `../../browser` paths.

## 4. How the Shell Gets What It Needs (API surface, not internals)

The engine exposes hooks/events; the shell implements policy. Examples:

| Shell need | Engine provides (public API) | Shell decides |
|---|---|---|
| Tabs | `WebView` per tab-content; `TitleChanged`, load events | tab strip UI, pin/restore |
| Address bar | current URL, `can_go_back/forward`, `load_url` | omnibox UI, search suggestions |
| History | `NavigationRequested`/load-finished events with URL+title | whether/how to record, history UI |
| Downloads | response stream/content-type hooks (engine) | save dialog, downloads list UI |
| Permissions | permission-request event from engine | prompt UI, remember/deny |
| Cert errors | cert-error event (blocked by default) | interstitial page + exception store |
| Find-in-page | text search over DOM (engine query API) | find bar UI, highlight rendering via engine paint hooks |
| Settings | builder options (JS on/off, UA, zoom...) | settings screens, persistence |

If a shell need has no engine hook, the correct move is an **API extension
(PR + ADR amending this doc)**, never a shell-side reach into engine internals
or an engine-side hack importing shell types.

## 5. What Belongs Where (quick test)

Ask: *"Would a minimal embedded help-viewer / docs-viewer / kiosk also need
this?"* → **engine**. ("Rendered pixels", "parsed DOM", "ran this script".)
Ask: *"Is this only meaningful inside a tabbed browsing app?"* → **browser**.
("Tab strip", "bookmark star", "omnibox dropdown", "profile switcher".)
Borderline rendering-adjacent UI (find highlight, selection rendering) is an
**engine capability with shell policy**: engine computes/stores it behind the
public API; shell asks for it and styles the chrome around it.

## 6. Enforcement

- **CI boundary check:** grep/AST scan — any match of `feather_browser` or
  `browser/` path references inside `engine/**` fails CI.
- **CI standalone build:** job builds + tests engine workspace with `browser/`
  temporarily moved away; must pass.
- **Review rule:** any PR touching both `engine/` internals and `browser/`
  must state the public-API contract change explicitly; boundary violations
  are blocking, not warnings.
- **Dependency check:** `cargo tree -p feather-webview` must never list
  `feather-browser`.

## 7. Modularization & Optimization Requirements (engine-internal)

Within `engine/`, crates depend strictly downward (ADR-003):
`html → dom ← css ← layout ← paint`; `js` and `net` attach sideways via traits;
`feather-webview` composes all. Optimization is per-crate and measured:
- Each engine crate: no `unwrap` in release paths, arena/small-vec hot paths,
  allocation-free layout/paint loops (bench-guarded, see Performance doc).
- Crate-level budgets live in the Performance doc; size/bench CI runs against
  `engine/` alone (the ≤3 MB claim is an *engine* claim — the browser shell
  adds its own, separately-quoted cost).
- Feature flags are additive and minimal (`default = ["js", "net"]` etc.) so
  embedders can strip the engine down (e.g. static-only viewer ≈ no Boa, no
  rustls) — this is how the minimum footprint is actually achieved.

## 8. Reuse Outcomes This Enables

- `cargo add feather-webview` in any Rust app (help viewer, chat client, IDE).
- Headless rendering service / screenshot pipeline using the engine alone.
- A second shell (kiosk UI, different toolkit) without touching engine code.
- Publishing individual crates (e.g. a standalone HTML parser) to crates.io.
