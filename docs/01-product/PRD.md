# Product Requirements Document (PRD) — Feather

| Field | Value |
|---|---|
| Product | Feather — lightweight Rust webview / browser engine |
| Status | Draft v0.1 — 2026-12-24 |
| Owner | Solo developer (side project) |
| Type | 100% Rust, no Chromium, no WebView2/WKWebView |

## 1. Problem

Embedded webviews (Chromium/WebView2/CEF/WKWebView) are heavy: hundreds of MB RAM,
background CPU wakeups, slow cold start, and a huge native dependency. Developers who
only need to render mostly-static content pay full-browser cost.

## 2. Vision

A from-scratch, pure-Rust webview that renders real HTML/CSS/JS with the smallest
possible footprint: **≤3 MB idle RAM, ~0% idle CPU, instant startup**.
Two independent deliverables in one repo (ADR-005): the reusable engine
(`engine/`, library `feather-webview` — the product) and the literal browser
app (`browser/`, `feather-browser` — one consumer of the engine). The engine
must remain fully usable, testable, and publishable with `browser/` deleted.

## 3. Goals / Non-Goals

Goals:
- G1: Render standard HTML/CSS correctly (WPT-tracked subset, growing over time).
  **Render normally, unchanged:** websites look and behave exactly as in a
  spec-conformant browser; optimization is invisible — it shrinks resource
  use only, never alters a page's appearance or behavior (PERFORMANCE §1.1a).
- G2: Execute JavaScript in a sandbox; DOM<->JS bindings per WHATWG DOM/HTML.
- G3: Embeddable Rust API: create window, load URL/HTML, eval JS, IPC, events.
  The engine (`engine/`) is fully independent of the browser shell (`browser/`):
  no shell code, concepts, or deps inside the engine; the shell consumes only
  the engine's public API (ENGINE-BOUNDARY.md, ADR-005).
- G4: Lowest practical memory: arena DOM, lazy fonts, draw-on-change, no GPU stack.
  Hard budget: a heavy website using 200–400 MB in Chromium opens in ≤20 MB
  settled in Feather — engine and (later) browser total (PERFORMANCE §1.1).
- G5: Security by design: capability-based APIs, same-origin enforcement.
  (Site isolation / multi-process is finish-line track **Z6**, DEFERRED —
  single-process + capability model until the P4 gate decides per ADR-002;
  TEST-RECORDS §Z.)

Non-Goals (initially):
- NG1: Full Chrome parity (extensions store, sync, profiles cloud) — permanently
  deferred (**Z1–Z3**, TEST-RECORDS §Z), never a v1.0 goal.
- NG2: GPU compositing in MVP (software `softbuffer` first; wgpu backend later).
- NG3: ~~Mobile after desktop~~ — **reversed by ADR-006 (2026-12-24,
  mobile-first): platform order is Android → iOS → desktop.** Desktop is
  deferred until after the mobile engine + consumer, not cancelled; the
  portable engine core is shared by all platforms, platform work stays in
  the host seam (`feather-webview` platform adapters + shell consumer).

## 4. Target Users

| Persona | Need |
|---|---|
| Indie/mobile app dev | Lightweight embeddable webview for UI/docs/help — **primary first audience (mobile-first, ADR-006)** |
| Desktop app dev | Lightweight embeddable webview for UI/docs/help (desktop port after mobile) |
| Low-end/embedded Linux user | Browser that runs in <50 MB on old hardware |
| Rust learner/hacker | Hackable, readable engine; learn how browsers work |
| Privacy-conscious user | No telemetry, local-first, auditable pure-Rust supply chain |

## 5. Success Metrics

| Metric | Target |
|---|---|
| Idle RSS (static page, no JS) | ≤ 3 MB above empty window baseline (**engine only**, browser shell quoted separately) |
| Heavy page (200–400 MB in Chromium) | **≤ 20 MB settled, total (engine + shell) — with normal, unchanged rendering (PERFORMANCE §1.1a)** |
| Idle CPU | 0% (no timers/polling when inactive) |
| Cold startup to first paint | < 100 ms static · < 300 ms +JS · < 500 ms full (PERFORMANCE §1) |
| Binary size (stripped, release) | Tiered: < 3 MB static · < 8 MB +JS · < 12 MB full (PERFORMANCE §1) |
| WPT pass rate | Tracked; MVP ≥ HTML parsing + CSS block/flex basics |
| Crash rate | 0 crashes on test corpus |

## 6. Constraints

- C1: Pure Rust core; FFI only to OS windowing/platform hosts (`winit` on
  desktop, the Android/iOS host seam on mobile) and system fonts. No
  platform-specific parsing/layout/paint code — platform variance lives in
  the `feather-webview` host adapters and the shell consumer only (ADR-006).
- C2: No telemetry/analytics ever.
- C3: Must respect WHATWG/W3C specs where feasible; deviations documented in ADRs.
- C4: Solo-maintainable: avoid giant dependencies; prefer small, auditable crates.

## 7. Product Principles

1. Boring correctness over cleverness. **Fidelity over footprint:** normal,
   unchanged rendering always wins over a memory budget (PERFORMANCE §1.1a).
2. Measure memory/CPU, don't guess.
3. Spec first, code second. 4. Degrade gracefully on unsupported features.
5. Ship small slices that render something real.

## 8. Scope by Phase (see Roadmap)

- Phase 0 (MVP): static HTML/CSS viewer — **Android host first** (M1:
  engine on a mobile surface), desktop `winit` window alongside; the
  engine core is platform-neutral from day one.
  Phase 1: JS + DOM events (Android leg required at the gate).
  Phase 2: networking (HTTP/HTTPS), navigation, history (Android leg
  required at the gate).
- Phase 3: browser shell (`browser/` — tabs, address bar, bookmarks, downloads, find), built only on the engine public API.
  **First consumer is the Android shell (M2); the desktop shell follows**
  (P3 gate splits into Android-consumer + desktop legs, ADR-006).
- Phase 4: hardening — sandbox decision (ADR-002 gate), privacy, accessibility, performance tuning. DevTools/inspector = E6/P4 (CDP subset).
- Phase 5: embed API polish, optional wgpu backend evaluation (Z7), WASM/Workers evaluation — no DevTools deliverable here (E6 is P4).
  **iOS engine host + consumer (M3) land at P5** (Android → iOS → desktop
  order, ADR-006); 1.0 gate requires M3 PASS or WAIVED-with-ADR.

## 9. Open Questions

- Q1: Custom JS engine vs Boa? **Resolved (ADR-004): Boa behind trait in MVP;
  own VM = Z5, DEFERRED** — revisit only if Boa blocks target pages at P1 exit.
- Q2: Multi-process sandbox in MVP or single-process + capability model first?
  **Resolved (ADR-002): single-process + capability model P0–P3; multi-process
  (Z6) is DEFERRED** — P4 gate decides; not an open MVP question.
- Q3: License: MIT/Apache-2.0 dual (recommended). **Resolved: dual MIT/Apache-2.0
  (LEGAL.md); license texts land before first public release** (Packaging §2).

## 10. Risks (see Risk Register)

Web-compat long tail; text shaping/i18n complexity; security of custom engine;
scope creep into "full Chrome".
