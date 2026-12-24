# Contributing Guide — Feather

## 1. Setup
Follow BUILD.md. **Read [AGENTS.md](../../AGENTS.md) first** — it is
binding: read-all-docs protocol, invariants, TEST-RECORDS rules, and the
definition of done. This guide summarizes; AGENTS.md + the specs govern.
Work on the branch whose purpose matches your change
(one purpose per branch; no duplicate-purpose branches). Trunk-based:
`main` always green, short-lived branches, squash-merge.

## 2. Before You Code
- Read the relevant spec docs (your crate's COMPONENTS section + FUNCTIONAL-SPEC).
- Architectural changes (new dep, new crate, API change, boundary change) ⇒
  ADR in `docs/02-technical/adr/` *first*, discussed before implementation.
- Performance-sensitive change ⇒ baseline bench numbers in the PR description.

## 3. The Boundary Rule (blocking, ADR-005)
- Nothing under `engine/**` may reference the browser shell.
- `browser/` code programs against the `feather-webview` public API only.
- Need an engine capability the shell lacks? Land it as a public-API
  extension (PR + ADR amending ENGINE-BOUNDARY) — never a shortcut reach-in.

## 4. Code Standards (summary — full text in STANDARDS-CODE.md)
- `cargo fmt` + Clippy `-D warnings`; `#![forbid(unsafe_code)]` unless ADR-granted.
- No `unwrap/expect` outside tests/startup invariants; `thiserror` enums.
- Arena/handles in hot paths; doc comments + examples on public API (doc-tests run).
- Conventional Commits; DCO sign-off (`git commit -s`).

## 5. Testing Requirements
- New parser/layout/binding code: unit tests + corpus/WPT case.
- Bug fix: regression test first (red→green). Fuzz targets for parsers.
- PR must pass: fmt, clippy, engine standalone gate, boundary check, size
  budget, audit (see CI-CD.md §1).
- **TEST-RECORDS.md is mandatory:** locate your feature ID before starting,
  set `IN_PROGRESS`, and only mark `PASS` with an Evidence Log entry
  (AGENTS.md §5). Features stay in the ledger until they pass.

## 6. PR Description Template
```
## What / Why
## How tested (tests added, benches before/after if hot path)
## Perf/memory impact (numbers if relevant; "none" is an answer)
## Boundary impact (engine API change? ADR link? or "none")
## Docs updated (Feature List / specs / changelog)
```

## 7. Licensing
Contributions under MIT OR Apache-2.0 (LEGAL.md). By contributing you agree to
license your contribution under those terms with DCO sign-off.
