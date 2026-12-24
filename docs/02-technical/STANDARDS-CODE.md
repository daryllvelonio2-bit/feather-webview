# Coding & Documentation Standards — Feather

## Rust Style
- Edition 2021+, MSRV = latest stable −1 (normative in workspace `Cargo.toml` `rust-version`, created at P0; BUILD §1).
- `cargo fmt` + Clippy `-D warnings` enforced in CI; `#![forbid(unsafe_code)]` per crate unless ADR-granted with SAFETY comment.
- No `unwrap()/expect()` outside tests & startup invariants; errors = `thiserror` enums.
- Arena/handles over Rc/RefCell in DOM/layout hot paths; document borrow exceptions briefly.
- Naming: types CamelCase, fns snake_case, constants SCREAMING; modules mirror crates.
- Perf: avoid allocs in layout/paint; prefer `SmallVec`, string interning, reuse buffers; measure before optimizing (bench required in PR description for hot-path changes).

## API & Errors
- Public API: doc comments with examples (doc-tests run in CI); `# Errors` sections.
- No panics across API/FFI; no `println!` in library (use `tracing`).

## Docs
- Every feature: impl + test + doc update (Feature List status, WPT status if relevant).
- ADRs in `docs/02-technical/adr/` for any decision affecting architecture/deps/security.
- Changelog entries per user-visible change (`CHANGELOG.md`, Keep-a-Changelog).

## Git
- Trunk-based: `main` always green; short-lived branches; Conventional Commits (`feat:`, `fix:`, `docs:`, `perf:`, `test:`).
- PRs: description = what/why/how-tested + memory/perf numbers if relevant; squash-merge.

## Testing Requirements
- New parser/layout/JS-binding code: unit tests + at least one corpus/WPT case.
- Bug fixes: regression test first (red→green).
- Fuzz targets for html/css/url parsers; run in CI scheduled (not per-PR full).

## Security Rules
- Never trust page input: all parsers bounds-checked; fuzz before release.
- No `unsafe` without ADR + review checklist (see Security doc).
- Dependencies pinned via Cargo.lock; `cargo audit` in CI.

## Engine/Browser Boundary Rules (ADR-005 — blocking)
- No file under `engine/**` may reference `feather_browser`/`browser/` (CI fails).
- `browser/` depends only on the `feather-webview` public API — never on
  `feather-html/-css/-layout/...` internals.
- Missing engine capability ⇒ public-API extension PR + ADR, never a shortcut.
- Every PR touching `engine/` re-runs the standalone-engine build (browser/ removed).
