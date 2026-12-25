# ADR-011: P5 scope decision — waive iOS host + consumer (M3) for v1.0

- Status: **PROPOSED** (2026-12-25, branch `feat/p5-release`) — not accepted
  until reviewed and merged. Until then TEST-RECORDS row M3 stays
  `IN_PROGRESS` (set by this PR); this ADR does not itself flip it.
- Context: ADR-006 (mobile-first, Android → iOS → desktop) schedules
  **M3 iOS engine host + consumer at P5**, with the explicit gate rule
  (ROADMAP Phase 5, TEST-RECORDS §F P5, WORKFLOW W-1784/W-1900): M3 must be
  PASS **or WAIVED-with-ADR** — "v1.0 never ships claiming iOS support
  without M3 evidence." Evidence must come from GitHub Actions macOS
  runners/simulator only; no local-build evidence is accepted
  (AGENTS.md §2.2, FUNCTIONAL-SPEC FR-M3). Current tree state (verified on
  `origin/main` e2930b7): there is **no iOS code at all** — no `mobile/ios`
  tree, no Swift host, no Apple-target CI job in `ci.yml` or `release.yml`
  (`release.yml` only comments that iOS "joins at P5/M3"), and WORKFLOW
  M3 atoms W-1879…W-1900 are all open. A credible M3 needs a macOS CI job,
  an iOS `Surface` host (density/safe-area), touch/IME/lifecycle parity, a
  sandbox data-dir adapter, simulator corpus goldens, and consumer chrome —
  none of which exists or is started.
- Decision (proposed):
  - **M3 is WAIVED for v1.0**, citing this ADR once Accepted and merged
    (TEST-RECORDS row flips `IN_PROGRESS → WAIVED` with this ADR ID,
    dashboard recount in the same commit).
  - v1.0 claims **no iOS support**: no iOS artifact is built or published,
    no iOS entry in the support matrix, release notes list iOS as a known
    non-claim (RELEASE §7). The platform order in ADR-006 is unchanged —
    this waives the P5 *gate leg*, it does not reorder platforms.
  - This waive does **not** touch M1/M2: both remain `IN_PROGRESS` pending
    emulator/device proof and block any Android claim independently
    (see TEST-RECORDS E-014 follow-up; PRs #18/#19 are separate legs).
- Consequences:
  (+) 1.0 can ship an honest platform matrix (Android legs + desktop/Linux
      as far as their own evidence goes) instead of a stub iOS claim.
  (−) iOS consumers wait for a post-1.0 M3; the engine-core host-seam
      contract (surface/input/lifecycle/data-dir) stays proven on Android
      only until the macOS CI job exists.
  (!) Waiving M3 must not be misread as descoping ADR-006: M3 atoms
      W-1879…W-1900 remain the roadmap; this ADR only removes M3 from the
      v1.0 gate via the PASS-or-WAIVED rule ADR-006 itself set.
- Alternatives rejected:
  - Land a minimal iOS stub (compile-only CI job) for 1.0: rejected —
    W-1900 forbids PASS-by-omission; a compile-only stub with no simulator
    install/render/input evidence would be a fake green and a false claim.
  - Leave M3 `NOT_STARTED` and ship 1.0 anyway: rejected — violates the
    W-1784 gate pack ("any FAIL/BLOCKED row blocks the gate"; an
    unaddressed NOT_STARTED P5 row is exactly what WAIVED-with-ADR exists
    to resolve explicitly).
- Revisit trigger: a macOS CI job on `macos-latest` that builds the engine
  for the iOS simulator target green, followed by the ADR-006 host-seam
  atoms (W-1882…W-1893) with simulator goldens. At that point a new ADR
  schedules M3 post-1.0 (or for the next minor), and this ADR's waive is
  superseded for that release only.
