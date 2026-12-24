# System Architecture — Feather

## 1. Overview

Pure-Rust engine. Pipeline per page load:
`Network/File → HTML Parser → DOM → CSS Cascade → Layout → Paint List → Rasterizer → Platform surface (softbuffer desktop / mobile host surface)`
JS (P1+) mutates DOM on the same pipeline; invalidations re-run from the dirty subtree.
Platform order is **mobile-first: Android → iOS → desktop** (ADR-006); the
pipeline above is platform-neutral — only the surface/host seam differs.

```
                ┌──────────── Host app (shell or embedder) ────────────┐
                │  winit EventLoop ──► Feather WebView (library API)   │
                └───────────────┬──────────────────────────────────────┘
        fetch     ┌─────────────▼─────────────┐        eval/IPC
  ┌──────────┐    │  Navigation / Loader       │◄──────────────────────┐
  │ Network  ├───►│  (URL, redirects, cache)   │                       │
  │ (rustls) │    └─────────────┬──────────────┘                       │
  └──────────┘                  │ bytes                                 │
                    ┌───────────▼───────────┐   ┌──────────────────┐   │
                    │ HTML Tokenizer/Parser │──►│ DOM (arena)      │───┘
                    └───────────────────────┘   └────────┬─────────┘ JS engine
                    ┌───────────────┐  styles   ┌────────▼─────────┐ (Boa/trait)
                    │ CSS Parser +  │◄──────────│ Style resolution │
                    │ Cascade       │           └────────┬─────────┘
                    └───────────────┘                    │ styled tree
                    ┌───────────────┐           ┌────────▼─────────┐
                    │ FontFace/Text │◄──────────│ Layout (block/   │
                    │ (fontdue)     │  measure  │ inline/flex)     │
                    └───────────────┘           └────────┬─────────┘
                                          paint list     ▼
                    ┌──────────────────────────────────────────────┐
                    │ Rasterizer → softbuffer framebuffer (u32 RGBA)│
                    └──────────────────────────────────────────────┘
```

## 2. Process Model

- P0–P2 (MVP): single process. Trust boundary = Rust type safety + capability APIs.
  Page JS runs in-engine (Boa isolate) with no host syscalls except granted bridges.
- P4 decision point (ADR-002): optional out-of-process renderer is finish-line track **Z6 (DEFERRED)** — implementation enters only via ADR at/after the P4 gate (fork/exec same
  binary `--renderer` mode, IPC over pipe/shared memory). Format frozen behind
  `Renderer` trait so single-process stays default for footprint.

## 3. Threading Model

- Main (UI) thread: host events (winit on desktop; Android/iOS host
  events on mobile), layout, paint (deterministic, debuggable).
- Worker thread(s): network fetch + decode (images/fonts) → results posted back.
- JS: main thread in P1 (simplicity); Workers API later gets own threads.
- Rule: DOM only touched on main thread; workers send immutable messages.

## 4. Event Loop & Redraw Policy

`winit::EventLoop` blocking wait. Redraw ONLY on: resize, scroll, input, DOM/CSS
mutation, image/font arrival, animation frame (if running). Idle = blocked in
epoll/kqueue → 0% CPU. No polling timers. Animations use vsync-aligned requests.

## 5. Memory Model

- DOM/CSS/layout trees: arena `Vec` storage, `NodeId(u32)` handles, no Rc cycles.
- Strings: interned where hot (tag/attr/property names); page text owned once.
- Fonts: loaded lazily on demand, glyph atlas LRU (cap configurable, default ≤2 MB (combined image+glyph budget, PERFORMANCE §1.2) → tune to budget).
- Images: decoded on worker, downscaled to display size before upload.
- Backpressure: loader caps concurrent fetches (default 6).

## 6. Rendering Backend

Interface `Surface` (trait): `present(&[u32] pixels, w, h)`, `resize`.
Impls: `SoftbufferSurface` (desktop MVP, CPU), mobile host surfaces
(Android P0 / iOS P5 behind the same trait, ADR-006), `WgpuSurface`
(P5 optional). The rasterizer never knows which host it paints into.
Rasterizer writes directly into the surface buffer; damage rects tracked to
avoid full repaints (full repaint MVP is acceptable; damage tracking P3+).

## 7. Dependency Policy

Allowed small/auditable crates: winit, softbuffer, fontdue, rustls+webpki-roots,
rustls + webpki-roots only (no ureq/native-tls — pure-Rust policy, M-10), image decoders (image crate subset), parking_lot.
Every new dep needs ADR note: size, license, maintenance, why-not-std.
Forbidden: Chromium/CEF/WebView2 bindings, telemetry SDKs, wgpu in core (optional feature).

## 8. Platform Support

**Mobile-first (ADR-006): Android → iOS → desktop.** The engine core
(`feather-{html,dom,css,layout,text,paint,js,net}`) is platform-free and
shared; platform variance is confined to the `feather-webview` host seam
(surface present/resize, input events, lifecycle, data dir, font discovery
backend) and the shell consumer. All platform code behind `platform/`
module adapters; engine internals never know the host OS.

Platform matrix (normative — mirrored in QA-PLAN §4 and CI-CD §1):

| OS | P0–P2 | P3 | P5 | CI runner |
|---|---|---|---|---|
| Android (API level per M1 ADR at P0) | ✅ engine host (M1, P0) | ✅ consumer shell (M2) | ✅ | ubuntu-latest + emulator |
| iOS | — (host seam designed P0, built P5) | — | ✅ host+consumer (M3) | macos-latest + simulator |
| Linux x86_64 | ✅ window host | ✅ shell binary | ✅ | ubuntu-latest |
| Windows x86_64 | compile-only (matrix addition at P3) | ✅ shell binary | ✅ | windows-latest (P3+) |
| macOS x86_64/arm64 | — | evaluation → binary if runner green | ✅ | macos-latest (P3+) |

Budgets apply per platform: ≤3 MB engine idle / ≤20 MB total heavy-page
(PERFORMANCE §1/§1.1) are quoted per platform from measured CI/emulator
numbers — never silently widened (ADR-006 revisit trigger).
Min-OS/signing: decided in the P3 packaging ADR (PACKAGING §2); no
arch/min-OS claims before that ADR.

## 9. Observability (dev builds)

`RUST_LOG`-style tracing (tracing crate, feature-gated): load, parse, layout timings,
paint times, mem snapshot (`/proc/self/status` sampling in bench harness).

## 10. Directory Layout (target) — Engine ∥ Browser (ADR-005)

The engine is a **completely independent deliverable** from the literal
browser. Same repo, different folders, one-way dependency (browser → engine).
Full contract: [ENGINE-BOUNDARY.md](ENGINE-BOUNDARY.md).

```
feather-webview/
├── engine/                        # ★ standalone reusable webview engine
│   ├── feather-html/              tokenizer, tree builder
│   ├── feather-dom/               arena DOM, events
│   ├── feather-css/               parser, cascade, values
│   ├── feather-layout/            box tree, block/inline/flex
│   ├── feather-text/              fontdue wrapper, shaping cache
│   ├── feather-paint/             paint list, rasterizer, Surface trait
│   ├── feather-js/                engine trait + Boa impl, DOM bindings
│   ├── feather-net/               loader, HTTP/HTTPS, cache, cookies
│   ├── feather-webview/           PUBLIC embed API (facade; the only surface
│   │                              #   consumers program against)
│   ├── tests/                     corpus, WPT subset, fuzz seeds
│   └── fuzz/                      cargo-fuzz targets
├── browser/                       # ★ the literal Feather browser app
│   ├── feather-browser/           binary: tabs, address bar, history, settings
│   └── assets/                    icons, themes, new-tab page
├── examples/ (planned, H1/P0 — not yet created)                      # engine-API-only demos (standalone proof)
├── benches/                       # engine parse/layout/paint benchmarks
└── docs/
```
Dependency rules (enforced in CI, ENGINE-BOUNDARY §6): nothing under `engine/`
may reference `browser/`; `browser/` depends only on `feather-webview`;
engine-internal crates depend strictly downward (ADR-003).
