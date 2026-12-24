# Release & Versioning — Feather

## 1. Versioning Model (engine ∥ browser split, ADR-005)
Two independent version tracks:
- **Engine crates** (`engine/feather-*`): SemVer each; pre-1.0 minors may break.
  Published to crates.io individually. Freeze at 1.0 in Phase 5.
- **Browser app** (`browser/feather-browser`): own SemVer; each release pins a
  specific engine version range (`feather-webview = "0.4"` etc.).
- Either track releases without the other. Workspace root version is
  informational only — crate tags look like `engine-v0.4.0` / `browser-v0.4.0`
  (or a single `v0.4.0` only when both cut together).

## 2. Release Process
1. Bump versions + `CHANGELOG.md` (Keep-a-Changelog) per crate/app affected.
2. QA Plan release gate (sizes, WPT status, bench numbers, idle measurements).
3. Tag → CI release pipeline (CI-CD.md §3) builds artifacts from tagged source.
4. Publish: GitHub Release (binaries+checksums) and/or crates.io (engine).
5. Post-release: verify installs (clean machine/VM smoke), announce notes.

## 3. Channels
- **Stable**: tagged releases only.
- **Nightly/dev**: CI-built artifacts from `main`, clearly labeled unstable.
  (Android-style sideload note: install from CI artifacts; never self-built stale binaries.)

## 4. Deprecation Policy
Engine public API: mark deprecated one minor before removal (pre-1.0: best
effort, documented in changelog). Internal crates: free to change anytime.

## 5. Support Policy
Latest minor of each track receives security fixes; at 1.0 backport to the previous minor (pre-1.0: latest minor only — mirrors root SECURITY.md). No downgrade supported; profile schema migrations run forward-only on upgrade (DATA-MODEL §5 schema versions).
for S1 (SECURITY.md §7), coordinated disclosure up to 90 days.

## 6. Artifact Contents
- Browser: binary (+ optional `.desktop`/icon assets from `browser/assets/`), LICENSE files, CHANGELOG excerpt.
- Engine crates: source + docs + license; no bundled binaries.
- Every artifact records: git commit, engine version(s), build date (CI-injected).
