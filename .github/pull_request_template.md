## What / Why

<!-- What changed and why. Link the feature ID(s) from FEATURE-LIST.md. -->

## How tested (CI)

<!--
- [ ] cargo fmt (only local Rust command allowed — AGENTS.md §2.2)
- [ ] CI green: fmt / clippy -D warnings / engine-standalone / boundary /
      tests / size / audit+deny / docs (CI run URL below)
- [ ] Tests added: unit + integration/corpus/WPT as applicable (or "none: <reason>")
- CI run: <paste run URL>
-->

## Perf/memory impact

<!-- Numbers (RSS/CPU/size/bench) or "none". Hot-path changes need before/after. -->

## Boundary impact

<!-- Engine API change? ADR link? Or "none". Engine must stay standalone (ADR-005). -->

## Docs updated

- [ ] FEATURE-LIST.md status / FUNCTIONAL-SPEC.md criteria (if changed)
- [ ] TEST-RECORDS.md: status + Evidence Log entry (+ dashboard recount)
- [ ] CHANGELOG.md [Unreleased]
- [ ] ADR (docs/02-technical/adr/) if architectural — or "none"

## Checklist

- [ ] DCO sign-off (`git commit -s`)
- [ ] Squash-merge only; no direct pushes to `main`; branch purpose matches
- [ ] Identity/evidence: date, commit, CI run URL recorded for any PASS claim
