# Roadmap — Feather

Milestones are demo-able slices. Dates are relative (solo side-project pace);
exit criteria gate the next phase.

**Platform order (ADR-006, mobile-first): Android → iOS → desktop.** The
portable engine core is shared by every platform; platform work is the
`feather-webview` host seam (surface/input/lifecycle/data-dir) plus the
consumer shell. Desktop is deferred until after mobile, not cancelled.

## Phase 0 — Static Viewer (MVP) · v0.1 — Android host first
Deliver: parse HTML → DOM; CSS cascade; block/inline layout; text via
`fontdue`; paint backgrounds/borders/text. Window/surface host: **Android
mobile host first (M1)** — the P0 corpus renders on a mobile surface via
CI emulator; desktop `winit`+`softbuffer` window alongside (same `Surface`
trait, ADR-001 amended in scope by ADR-006).
Exit: screenshot tests pass on corpus **on Android (M1 leg) and desktop**; idle RAM measured & documented (target ≤3 MB over empty window, **engine only** — never quote as full-browser footprint, PERF §7; ~0% idle CPU); **heavy-page corpus ≤20 MB settled AND fidelity-clean — normal, unchanged rendering (PERF §1.1 + §1.1a F1/F3)**; `cargo test` green in CI. Gate pack = §F P0 row = WORKFLOW W-1749 (incl. A6-LTR, A7, F6-audit, X2/X4/X6/X7 legs) **+ M1 Android leg (WORKFLOW W-1832…) **.

## Phase 1 — Scripting · v0.2
Deliver: JS engine behind trait (Boa), DOM bindings, events, timers, console — **Android host leg required** (touch/keyboard events on the M1 surface).
Exit: interactive test pages (counter, form validation) work; JS crash = page crash only, not host crash; **heavy-page corpus (JS on) ≤20 MB settled with identical behavior/rendering (PERF §1.1a F2)**.

## Phase 2 — Networking & Navigation · v0.3
Deliver: HTTP/HTTPS (rustls), redirects, cookies, cache; back/forward; `load_url` — **Android host leg required** (TLS/redirect/cookie fixtures green on emulator).
Exit: browse real static sites (e.g., example.com, MDN static pages) end-to-end + TLS/redirect/cookie fixture legs; **heavy-page corpus over HTTP ≤20 MB settled AND fidelity-clean (PERF §1.1 P2+ leg + §1.1a F1–F3); ~0% idle CPU**. Gate pack = §F P2 row = WORKFLOW W-1763.

## Phase 3 — Browser Shell · v0.4 (`browser/`) — Android consumer first (M2)
Deliver: `feather-browser` app — tabs, address bar, history, bookmarks, downloads,
find-in-page, zoom, settings, print/PDF (A12), dark mode (A13) — built **only** on the engine public API
(ENGINE-BOUNDARY). **First shipped consumer is the Android shell (M2:
touch navigation, on-screen address chrome); the desktop shell follows on
the same public API.** Engine-exit gate repeats here: engine test suite green with
`browser/` removed.
Exit: daily-driver-usable for static/text-heavy browsing (defined in QA-PLAN as: all D1–D7 shell E2E green + G1 keyboard pass + packaged **Android APK** installed clean-room via CI emulator, then desktop binary clean-room); **heavy-page corpus ≤20 MB total (engine + shell) with normal, unchanged rendering — websites look and behave exactly as normal**. Gate pack = §F P3 row = WORKFLOW W-1770 (+ M2 leg).

## Phase 4 — Hardening · v0.5–0.9
Deliver: sandbox/process isolation evaluation (P4 gate per ADR-002; capability
model + single-process until the gate decides — multi-process itself is Z6,
deferred), DevTools subset (E6, P4 per FEATURE-LIST), a11y tree,
performance pass (profiles, memory budgets enforced in CI).
CSP (F1) lands P1/P2 and permissions (F5) at P3 per FEATURE-LIST/SECURITY —
P4 exit re-reviews them, it does not first deliver them.
Exit: security review checklist done (SECURITY §8 P4 re-review, incl. F2 gate review); WPT dashboard published; perf budgets in CI (X3 perf-CI leg). Gate pack = §F P4 row = WORKFLOW W-1777. B7 sub-APIs gating P4 are the scheduled ones named in the W-1777 pack.

## Phase 5 — Ecosystem · v1.0 — iOS lands here (M3)
Deliver: stable embed API, examples/docs, optional wgpu backend (Z7: optional
only, never default), WASM/Workers evaluation (B7 P4/P5 sub-APIs only if
ADR-scheduled). DevTools subset is E6/P4 (see Phase 4), not a P5 deliverable.
**iOS engine host + consumer (M3) ship at P5** (ADR-006: Android → iOS →
desktop; evidence from CI macOS runners/simulator only). Exit: 1.0 API freeze; release process + signed artifacts. Gate pack = §F P5 row = WORKFLOW W-1784 (+ M3 leg: PASS or WAIVED-with-ADR). A10/A11 are PASS only if ADR-scheduled, else WAIVED with ADR (WAIVED expected when unscheduled) — v1.0 never depends on unscheduled work.

## Later / Research — deferred tracks (TEST-RECORDS Z1–Z3, Z5–Z7, all `DEFERRED`)
Own JS VM (**Z5**), multi-process isolation (**Z6**: single-process +
capability model until the P4 gate decides per ADR-002), extensions subset/marketplace
(**Z2**), GPU compositing as default (**Z7**, until the
software path is solid), account sync/cloud profiles (**Z3**), and Full Chrome
parity (**Z1**) are explicitly **not** in the v1.0 finish line. Each is a
permanent `DEFERRED` row in TEST-RECORDS §Z with a workflow block
(WORKFLOW-TODO W-1801…W-1831); entry requires an ADR — implementation never
starts silently.
Mobile ports (**Z4**) left this list by **ADR-006 (mobile-first)**:
Z4 is `WAIVED` citing ADR-006 and the work is scheduled as M1 (Android
engine host, P0) → M2 (Android consumer, P3) → M3 (iOS host + consumer,
P5) with desktop after mobile.

## Versioning
SemVer. 0.x = breaking changes allowed. See Release & Versioning spec.
Feature work lands only with tests + docs update + ADR if architectural.
