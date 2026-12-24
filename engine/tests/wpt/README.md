# WPT subset

Curated web-platform-tests subset (H2, TEST-STRATEGY §2): the runner
reports pass/fail/skip per file; per-PR runs the subset, nightly runs the
full set and opens a `WPT-STATUS.md` update PR (never a direct push —
CI-CD §2). Pass-rate regressions beyond tolerance block merge; waiver
only via ADR.

Foundation state (W-0023): layout + runner skeleton contract recorded.
The runner itself lands with H2 (P1); subset seeding grows per feature.
