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

## 7. 1.0 Release Checklist (P5 prep — `feat/p5-release`, 2026-12-25)

> **Prep status:** this section prepares the 1.0 cut; it does **not** cut
> it. No version bump, tag, publish, or signing happens here. Items are
> grouped as *prep done (this PR)* vs *release-time remaining* so nothing
> is mistaken for verified. Gate rule (WORKFLOW W-1790): never tag a red
> gate — TEST-RECORDS §F P0–P5 are all `NOT_STARTED` at prep time.

### 7.1 Done in P5 prep (docs/test only, pending CI + review)

- [ ] ADR-010 (PROPOSED): waive A10 Canvas 2D/WebGL + A11 video/audio for
  v1.0 (research-gated, no criteria/code today; rows → `IN_PROGRESS` here,
  flip to `WAIVED` only when the ADR merges — no silent PASS).
- [ ] ADR-011 (PROPOSED): waive M3 iOS host+consumer for v1.0 per the
  ADR-006 PASS-or-WAIVED rule (no iOS code/CI job exists; row →
  `IN_PROGRESS` here, flip only on ADR merge).
- [ ] ADR-012 (PROPOSED) + API-SPEC §6: API 1.0.0 freeze tabled from the
  shipped surface, §7 `Send` claim corrected to `!Send`, stub semantics
  documented as frozen-as-is. Freeze effective only on ADR acceptance.
- [ ] `api_freeze.rs`: frozen-surface compile/behavior lock (builder
  spread construction, error/event variant names, stub semantics,
  unknown-element no-panic incl. `<canvas>`/`<video>`/`<audio>`).
- [ ] This checklist + TEST-RECORDS E-015 (`IN_PROGRESS`, no flips).

### 7.2 Release-time remaining (W-1790…W-1800 — do not check here)

- [ ] §F gates P0–P4 PASS with evidence (and P5 pack W-1784 assembled);
  E2/E3 ledger status reconciled with shipped P1 code (ADR-012 appendix).
- [ ] Version bump executed: workspace `version = "1.0.0"` **and** every
  intra-workspace `version = "0.1"` requirement updated (`"0.1"` does not
  satisfy `1.0.0`) — engine crates, browser, examples, benches, JNI seam,
  fuzz — plus the synthesized `0.1.0` manifest in CI engine-standalone.
- [ ] QA release gate (W-1793): sizes vs PERFORMANCE §1, WPT-STATUS
  published, bench/idle numbers archived, heavy-page + fidelity legs green.
- [ ] Tag decision W-1790/W-1791: `engine-v1.0.0` / `browser-v1.0.0` or
  combined `v1.0.0`; tag only from a green gate run.
- [ ] Release CI from tag green (W-1794): Android-first artifacts, Linux
  binary, per-artifact `.sha256`, draft GitHub Release; checksums
  re-verified after download.
- [ ] Signing (W-1796): P5 decision still open (CI-CD §3: Sigstore/cosign
  or minisign; PACKAGING §1 AAB/IPA signing ADRs) — publish signatures
  alongside checksums from a tagged run, never unsigned-as-signed.
- [ ] Publish (W-1795): crates.io in dependency order (dom → html → css →
  layout → text → paint → js → net → webview) or publish dry-run if the
  freeze has not taken effect; clean-room install verification (W-1799)
  before announcement (W-1797).
- [ ] 1.0 known limitations in release notes: no Canvas 2D/WebGL (A10),
  no video/audio (A11), no iOS (M3) — per ADR-010/011; reload-only
  history and stub methods per API-SPEC §6.2; no Chrome-parity or
  Chromium-grade isolation claims (SECURITY §5).
