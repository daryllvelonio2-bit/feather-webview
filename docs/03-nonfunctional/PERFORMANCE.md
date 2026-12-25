# Performance & Memory Budget — Feather

The headline promises: **≤3 MB idle RAM (static mode), ~0% idle CPU** — and
**any ordinary heavy website (200–400 MB in a Chromium-class browser) opens in
≤20 MB settled in Feather** (§1.1). This doc defines measurement so the claims
are falsifiable, not marketing.

**Lossless rule (binding):** optimization is invisible to the page and the
user. Feather renders websites **normally, unchanged** — same layout, same
paint, same interactions; only the resource cost shrinks (§1.1a). The ≤20 MB
budget is never met by altering what a site looks like or how it behaves; a
fidelity regression is a failed budget, not a tradeoff.

## 1. Budgets (hard targets, CI-enforced where automated)

| Metric | Static viewer (P0) | With JS+net (P2/P3) | Browser shell (P3) |
|---|---|---|---|
| Idle RSS (empty window, no page) | ≤ 2 MB over `true` baseline shell | ≤ 5 MB | ≤ 15 MB |
| Idle RSS (1 static page loaded, settled) | ≤ 3 MB over empty window **(engine alone)** | ≤ 10 MB/page **(engine)** | ≤ 30 MB total incl. shell overhead (quoted separately) |
| Idle CPU (60 s, page loaded) | 0.0% (blocked on epoll) | 0.0% | 0.0% |
| Cold start → first paint | < 100 ms | < 300 ms | < 500 ms |
| Layout+paint, simple page (10k nodes) | < 16 ms | < 16 ms | < 16 ms |
| Stripped binary | < 3 MB | < 8 MB | < 12 MB |
| Per-tab additional (settled) | — | ≤ 8 MB | ≤ 15 MB |
| **Heavy page** (200–400 MB in Chromium; JS+net, settled) | — | **≤ 20 MB (engine)** | **≤ 20 MB total (browser)** |

JS engine (Boa) init alone is ~1–3 MB heap; "3 MB" claims must specify JS-off/static mode. Never quote the static number for the full browser.

## 1.1 Heavy-Page Budget (≤20 MB) — the optimization contract

**Requirement:** a normal website that uses **200–400 MB in a Chromium-class
browser** must open in Feather with **≤20 MB settled RSS** (engine alone and,
later, the full browser total — shell included). This is a 10–20× reduction
and a hard budget, gated per phase (see §4 + TEST-RECORDS X3):

| Phase | Heavy-page corpus | Budget |
|---|---|---|
| P0 (static) | Corpus pages incl. image-heavy & JS-heavy fixtures (JS off) | ≤ 20 MB settled |
| P1 (JS) | Same corpus, JS on | ≤ 20 MB settled |
| P2+ (net) | Same corpus over HTTP (real sites + fixtures) | ≤ 20 MB settled |

**Fidelity is part of this budget (see §1.1a):** every heavy-page gate legs
(P0/P1/P2) passes only when the same corpus also passes its fidelity leg —
screenshot diff within tolerance **and** behavioral checks (layout, interactions,
scripting) correct. RAM ≤20 MB with a changed-looking site = FAIL.

How it is achieved (normative design commitments — not aspirations):

- **Image discipline:** decode off the UI thread; **retain a display-scaled
  copy sized to the exact rendered rect** (the full-resolution image stays
  available to re-decode at the new size on resize/zoom/retina change, per
  spec — the on-screen result is identical to decoding full-res and scaling).
  No full-res copy is retained beyond that (retention ≠ rendering: the page
  always renders at full fidelity). If a future optimization ever changes
  pixels, it must pass the fidelity leg as an ADR-reviewed exception first.
- **JS heap discipline:** Boa with explicit heap caps; GC pressure via limits,
  not unbounded growth; dead tabs' heaps freed on close.
- **DOM/layout arenas:** arena DOM + transient layout (rebuilt, not retained);
  no per-node heap boxing; interned strings.
- **Cache caps (binding):** memory HTTP cache default ≤ 2 MB (byte-capped LRU; normative number is §1.2 — this §1.1 reference mirrors it);
  glyph atlas byte-capped LRU; image cache byte-capped. Caps sum well under
  the 20 MB ceiling — enforced in CI via §4.
- **Media policy:** video/audio (P5) never preload full streams; poster frames
  only until user plays; no hidden autoplay retention.
- **Tab discipline:** inactive tabs' DOM/JS/images are dropped or swapped to
  disk (P4+); only the active tab pays full memory.
- **No speculative retention:** no prefetch/preconnect beyond page requests;
  no speculative DOM/layout retained for background tabs.

**Honest boundary:** the ≤20 MB budget covers ordinary heavy sites (the
200–400 MB Chromium class). Deliberately pathological pages (multi-GB canvas
grids, unbounded JS allocation loops) are handled by **caps that shed load**
(JS fuel/step limits, node/byte caps — SECURITY §4): the page gets a clear
error or a best-effort render *with a console/user-visible notice* — never a
silently altered page. The budget is never "met" by crashing or by quietly
changing pixels; it is met by controlled degradation, documented per §6
(the only acceptable degradation is an explicit, visible one).

## 1.1a Lossless Optimization — Normal Rendering Requirement (binding)

Feather renders every website **normally and unchanged**, exactly as a spec-
conformant browser would — same layout, text, images, colors, interactions —
only using far less memory/CPU. Optimization may change *how much we retain*,
never *what the page looks like or does*.

| # | Rule | Verification |
|---|---|---|
| F1 | **Pixels:** rendered output matches the reference (spec-conformant) render within the screenshot-corpus tolerance (≤0.5% pixels differ, STANDARDS.md) at every viewport/zoom. | Screenshot corpus diff (goldens) every PR |
| F2 | **Behavior:** DOM/layout/scripting/animation results match spec behavior on the corpus + WPT subset; heavy pages run their JS fully (subject only to §1.1 caps). | WPT subset + interaction checks (TEST-STRATEGY) |
| F3 | **Images/media:** display-scaled retention must be indistinguishable from full-res decode+scale at the rendered size; resize/zoom/retina re-decodes correctly. Media plays normally when asked; no poster-only substitution beyond the spec's own loading behavior. | Corpus pages at multiple viewports/zooms |
| F4 | **No page-visible identity hacks:** no stripping/modifying page content, no UA spoofing to make sites "lighter", no blocking of trackers/ads by default — any such feature is opt-in user settings, never an optimization shortcut. | Code review + PRIVACY.md §3 |
| F5 | **Tabs:** inactive-tab shedding (drop/swap, P4+) restores the tab **exactly** (DOM, scroll, JS state) on activation; a restored tab that renders or behaves differently is a fidelity FAIL. | Shell E2E round-trip check (P4 gate) |
| F6 | **Graceful, never silent:** if caps must degrade a pathological page, the user sees a clear notice (error page/console entry) — silent visual/behavioral change is forbidden. | Manual QA + error-path tests |

Conflict between budget and fidelity ⇒ **fidelity wins**: fix the memory,
or record an ADR; never ship a budget "saving" that changes the page.

## 1.2 Per-component memory ceilings (sum ≪ 20 MB)

| Component | Ceiling (settled, heavy page) |
|---|---|
| Engine core (window, parser, DOM, CSS, layout, paint) | ≤ 8 MB |
| JS heap (Boa) | ≤ 8 MB |
| Image cache + glyph atlas | ≤ 2 MB |
| HTTP memory cache | ≤ 2 MB (sums to ≪ 20 MB with headroom for shell) |
| Browser shell overhead (P3+) | counted inside the ≤20 MB total; quoted separately in §7 accounting |

## 2. How (design commitments that make budgets achievable)

- No GPU stack, no compositor threads, no background timers/polling.
- Arena DOM (no per-node heap boxes), interned strings, SmallVec attrs.
- Lazy fonts: load only faces actually used; glyph atlas LRU with byte cap.
- Draw-on-change: event loop blocks; repaint only on invalidation; damage rects (P3+).
- Images decoded on worker, retained **display-scaled to the exact rendered
  rect** (re-decodable from source on resize/zoom); rendering is pixel-
  identical to full-res decode (§1.1a F3).
- HTTP cache byte-capped: memory default **≤ 2 MB** hard cap (§1.2 normative; disk cache P4 does not count toward settled RSS).
- Single-threaded main engine → no lock contention, cache-friendly.
- Release profile: `opt-level=3` (or `s` if size wins — measure), LTO fat, `codegen-units=1`, `panic="unwind"` **decided** (abort considered and rejected: unwinding preserves backtraces/diagnosability and the no-panic-across-API guarantee; size cost measured at P1 bench, revisit only via ADR), `strip=true`.

## 3. Measurement Protocol (run/quote exactly this)

```bash
# idle RSS after loading a page and letting it settle 5 s:
hyperfine --warmup 3 './target/release/feather-browser --load engine/tests/corpus/article.html'
# or:
while true; do grep VmRSS /proc/$PID/status; sleep 1; done   # Linux
# CPU: top -b -p $PID | tail, or /proc/$PID/stat utime+stime delta over 60 s
```
Report: machine, page corpus, mode (JS on/off), RSS at: startup, post-parse, settled-idle. Store results in `bench/results/` with date+commit.
**Heavy-page protocol (§1.1):** load the pinned heavy-page corpus (pages
measuring 200–400 MB settled in a Chromium reference) with JS on (post-P1);
record settled RSS after 10 s idle; budget ≤20 MB. Corpus + Chromium reference
numbers pinned in `engine/tests/corpus/heavy/` (README per page) and updated
only via reviewed PRs.

## 4. CI Enforcement
- Size check: release binary > budget → CI fail (script in `scripts/check-size.sh (planned, lands with the size-CI job at P0)`).
- Bench regression: `cargo bench` smoke subset; >20% median regression flagged (manual review, not auto-fail initially).
- Idle-CPU smoke: headless harness asserts no wakeups for 5 s after settle (Linux).
- **RSS budget check (`scripts/check-rss.sh`, X3 leg):** parses the `IDLE_MEASURE` line from `idle-measure` (`engine_attributable_kb` = settled − empty VmRSS after frame-drop + `malloc_trim`) and fails closed on missing/malformed output. Hard gates: settled RSS ≤20 MB (§1.1, every PR) and engine-attributable ≤3 MB (§1, nightly quiet protocol; per-PR shared runners warn-only via `RSS_ENGINE_WARN_ONLY=1` — observed delta ~8 MB on ubuntu-latest). Budgets overridable via `RSS_ENGINE_BUDGET_KB`/`RSS_SETTLED_BUDGET_KB`; never weakened to make a run pass (AGENTS §4) — override only with a recorded ADR/reason.
- **Heavy-page gate (§1.1):** settled RSS of the pinned heavy corpus ≤20 MB;
- Cold-start + layout/paint legs (§1 table): cold-start <100/<300/<500 ms by mode and layout+paint <16 ms measured in the bench smoke job (fail on regression >20% median) — no longer manual-only.
  regression >10% vs last release fails CI until explained/fixed (waiver via ADR).
- **Fidelity gate (§1.1a):** the same heavy corpus must pass F1 (screenshot
  diff ≤ tolerance) and F2/F3 behavior checks at every phase leg; a
  memory-pass/fidelity-fail result fails CI exactly like a budget overrun.

## 5. Profiling Workflow
`perf` / `tracing` spans (parse/css/layout/paint ms) → fix top hotspot → bench → document numbers in PR. No speculative optimization.

## 6. Known Costs (honest list)
host windowing ~1–2 MB RSS unavoidable (winit desktop; Android/iOS host
surface on mobile — quoted per platform, ADR-006); fontdue atlas grows
with glyphs used;
image decode spikes transiently (worker); Boa heap: ~1–3 MB init (§1.2), steady-state cap 8 MB (§1.2); 5–15 MB is the pre-cap observation on JS-heavy pages — excess sheds via fuel/step limits.
The ≤3 MB target = static viewer, JS disabled or uninitialized, small page, lazy fonts.
The ≤20 MB heavy-page budget (§1.1) assumes ordinary heavy sites; pathological
pages degrade by controlled caps (SECURITY §4) with an explicit user-visible
notice (§1.1a F6) — never silently altered, never unbounded growth.

## 7. Engine-vs-Shell Accounting (ADR-005)

The ≤3 MB claim is an **engine** claim (the `engine/` workspace measured alone,
e.g. via `examples/ (planned, H1/P0 — not yet created)minimal-webview`). The browser shell (`browser/`) adds its
own separately-quoted cost (process + UI + history/bookmarks stores). Budgets
above are split accordingly: never quote the engine-only static number as the
full browser's footprint. Size/bench CI runs against the engine alone;
shell binary size is tracked as its own line item.
**The ≤20 MB heavy-page budget (§1.1) is a *total* claim** — engine + shell —
and is quoted exactly that way (never engine-only). Both numbers are always
reported side by side: `engine: X MB · total: Y MB (≤20 MB budget)`.
