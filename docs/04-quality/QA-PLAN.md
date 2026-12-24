# QA Plan — Feather

## 1. Scope
Engine (`engine/`) correctness + budgets; browser shell (`browser/`) usability;
release artifacts (binaries, crates.io crates). Manual QA complements — never
replaces — automated test strategy (TEST-STRATEGY.md).

## 2. Entry / Exit Criteria
| Gate | Entry | Exit |
|---|---|---|
| PR merge | CI green (fmt/clippy/test/size/boundary/audit) | review approved |
| Phase exit | feature complete + docs updated | roadmap exit criteria met; engine standalone gate green |
| Release | tagged commit, changelog complete | artifacts built in CI, smoke-tested, sizes within budget, WPT status published |

## 3. Defect Process
- Reproduce → regression test (red) → fix → green → corpus/WPT entry if relevant.
- Severity: S1 crash/security/data-loss (block release), S2 wrong render/feature
  broken (block phase exit), S3 cosmetic (schedule).

Gate mapping (normative): **S1 blocks release and merge**; **S2 blocks phase exit** (the §F gate cannot PASS with an open S2) and must be fixed or explicitly scheduled with owner + phase in the gate pack; **S3 is scheduled**, never blocking. Severity is recorded per FAIL/BLOCKED row in TEST-RECORDS Notes (`S1`/`S2`/`S3` tag) — no separate column, but the tag is mandatory on every FAIL/BLOCKED entry.
- Crash bugs from fuzzing: highest priority; corpus entry mandatory.

## 4. Compatibility Matrix (tested configurations)
| Axis | Values |
|---|---|
| OS | **Android first (M1/P0, ADR-006)**; Linux (X11+Wayland) window host alongside; iOS P5 (M3); Windows/macOS P3+ |
| Engine features | static-only (no JS/net), full (JS+net) |
| Display | Android density 1×/2×/3× from M1/P0; desktop 1×/2× from P3 |
| Fonts | system fonts; bundled test font in CI only |

## 5. Regression Baseline
Curated corpus page set + WPT subset pinned per release in the status file (`WPT-STATUS.md`, root); any drop >tolerance requires ADR waiver.

**Daily-driver definitions (ROADMAP):** *Android (P3 exit, M2):* all D1–D7
shell E2E green on emulator + G1 touch/keyboard pass + packaged APK
installed clean-room (CI emulator). *Desktop (later P3 leg):* same E2E +
packaged Linux binary clean-room. No other meaning of
'daily-driver-usable' is normative.

## 6. Reporting
Per-release QA summary in release notes: corpus/WPT pass rates, binary sizes,
idle RSS/CPU measurements (Performance doc protocol), known limitations.
