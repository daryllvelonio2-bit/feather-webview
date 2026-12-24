# CI/CD Specification — Feather

All CI runs on GitHub Actions. Builds happen online (per project workflow:
push → poll CI → install from artifacts), never as long local builds.
**Hard rule (AGENTS.md §2.2): no local builds, checks, or tests at all —
`cargo fmt` is the only permitted local Rust command.** Compilation,
clippy, tests, benches, and doc builds exist only in this pipeline.

## 1. Pipeline Stages (per PR to `main`)
1. **fmt** — `cargo fmt --check`
2. **clippy** — `-D warnings`, all targets + features of engine crates
3. **engine standalone build+test** — `browser/` removed; engine workspace green (ADR-005 gate)
4. **boundary check** — no `feather_browser`/`browser/` refs under `engine/**`; `cargo tree -p feather-webview` excludes shell
5. **tests** — unit + integration + WPT subset + screenshot corpus (engine); shell E2E (`browser/tests/`)
5b. **heavy-page + fidelity gate** — pinned heavy corpus settled RSS ≤20 MB **and** screenshot-tolerance/behavior diffs clean (PERFORMANCE §1.1/§1.1a legs F1–F6); fails PR on overrun or fidelity regression (not nightly-only)
6. **size check** — release binaries vs Performance budgets (fail on overrun)
7. **audit** — `cargo audit` + `cargo deny` (licenses/advisories/bans)
8. **docs** — `cargo doc` builds warning-free; doc-tests pass

## 2. Scheduled (nightly)
- Full WPT subset run → committed `WPT-STATUS.md` update (PR, not direct push)
- cargo-fuzz short runs (html/css/url parsers)
- Bench smoke subset + regression report
- Idle-CPU smoke (headless): 5 s no-wakeup assertion per PR; full 60 s protocol (PERFORMANCE §3) nightly

## 3. Release Pipeline (on tag `v*`)
- Build release artifacts in CI from tagged source — **Android first
  (APK/AAB via emulator-tested jobs, ADR-006)**; iOS at P5 (macos-latest
  + simulator); desktop binaries after (Linux, then Win/macOS P3+)
- `cargo publish` engine crates (each `engine/*` crate independently, per its SemVer)
- Attach binaries + checksums to GitHub Release; generate changelog segment
- Sign artifacts (P5: Sigstore/cosign or minisign)

## 4. Branching & Protection
- Trunk-based: `main` always green; short-lived feature branches; squash-merge.
- Required checks: all §1 stages. No direct pushes to `main`.
- Branch per purpose (match work to its branch; no duplicate-purpose branches).

## 5. Environments & Secrets
- crates.io publishing token in CI secrets (scoped, publish-only).
- No telemetry anywhere in CI either (no analytics actions with phone-home defaults).

## 6. Caching
- Cargo registry/target cache keyed by lockfile hash; per-workspace isolation
  (engine and browser jobs cache separately — never shared target dirs).
