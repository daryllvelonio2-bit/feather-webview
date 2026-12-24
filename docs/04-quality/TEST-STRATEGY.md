# Test Strategy — Feather

## 1. Principles
- Every feature ships with tests; bug fixes land regression-test-first (red→green).
- Parsers are adversarial-tested: fuzzing is a release gate, not an afterthought.
- Rendering correctness is checked by pixels, not vibes (screenshot corpus).
- **Fidelity is a correctness gate, not a tradeoff:** optimized rendering must
  look and behave normally — unchanged (PERFORMANCE §1.1a F1–F6). A page that
  renders differently for memory reasons is a FAIL, however low its RSS.
- The engine is tested **standalone** (no browser shell) — shell tests are a
  separate, thinner layer (ADR-005).

## 2. Test Layers

| Layer | What | Where | Runs |
|---|---|---|---|
| Unit | Per-crate logic (tokenizer states, cascade, selectors, layout math, URL parse) | `engine/<crate>/tests`, `#[cfg(test)]` | every PR |
| Integration (engine) | Full pipeline: HTML→DOM→layout→paint pixels; JS DOM bindings; loader vs local test server | `engine/tests/` | every PR |
| WPT conformance | Curated web-platform-tests subset; pass/fail/skip dashboard | `engine/tests/wpt/` | every PR (subset), nightly (full) |
| Screenshot corpus | Curated pages → PNG diff vs golden (<0.5% pixel tolerance), bundled test font | `engine/tests/corpus/` | every PR |
| Fidelity (lossless) | Heavy + ordinary corpus: F1 pixel diff at multiple viewports/zooms, F2 behavior/interaction checks, F3 image/media at full fidelity (PERFORMANCE §1.1a); RSS leg reported alongside | `engine/tests/corpus/` + `benches/` | every PR (diff), nightly (RSS) |
| Fuzz | cargo-fuzz: html/css/url/image parsers; invariant = no panic, no OOM | `engine/fuzz/` | scheduled nightly; crashers → regression corpus |
| Shell E2E | Tab open/close, navigation, history persist, find bar — via public API only | `browser/tests/` | every PR |
| Perf/size | Binary size budget, idle-CPU smoke (5 s no-wakeup), bench smoke subset | `benches/`, CI scripts | every PR (size), nightly (bench) |
| Security | SOP/CSP/permission unit tests; malformed-input corpus; `cargo audit` | engine tests + CI | every PR |

## 3. Engine Standalone Gate (ADR-005)
CI job: move `browser/` away → `cargo test` the engine workspace → must pass.
Plus boundary lint: no `feather_browser`/`browser/` references under `engine/**`.

## 4. Coverage & Quality Gates
- PR merge requires: fmt ✓, clippy `-D warnings` ✓, tests ✓, size budget ✓,
  boundary check ✓, audit ✓, **fidelity ✓ (F1 diff + F2/F3 behavior)**.
- WPT pass-rate regressions beyond tolerance block merge (waiver via ADR only).
- Fuzz crash → issue + regression corpus entry before fix merges.
- **Heavy pages:** the §1.1 gate (≤20 MB settled) AND §1.1a fidelity legs must
  both pass on the pinned heavy corpus; either failing blocks merge equally.

## 5. Test Data Rules
- Corpus pages: self-authored or permissively licensed; never scrape/commit
  copyrighted pages wholesale. Golden PNGs regenerated only via reviewed PRs
  with stated reason (font/engine changes).
- Bundled OFL test font lives in `engine/tests/fonts/` with its license.
- Deterministic headless mode (fixed time, fixed font, no network) for all
  pixel comparisons.

## 6. Benchmarks
`cargo bench` micro-benches: html parse, css cascade, layout, paint, text
measure. Results archived per release (`benches/results/<date>-<commit>/`).
>20% median regression = review flag in PR (see Performance doc §4).

## 7. Manual QA Checklist (per release)
Keyboard-only shell pass; screen-reader smoke (Orca/Linux) P4+; cert-error flow;
private-window data non-persistence; zoom extremes; resize/scroll smoothness.
