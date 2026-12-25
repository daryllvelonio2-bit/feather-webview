# ADR-010: P5 scope decision — waive Canvas 2D/WebGL (A10) and video/audio (A11) for v1.0

- Status: **PROPOSED** (2026-12-25, branch `feat/p5-release`) — not accepted
  until reviewed and merged. Until then TEST-RECORDS rows A10/A11 stay
  `IN_PROGRESS` (set by this PR); this ADR does not itself flip them.
- Context: FEATURE-LIST A10 (Canvas 2D / WebGL) and A11 (video/audio) are
  priority C, phase P5, with criteria "TBD — write before PASS"
  (TEST-RECORDS A10/A11). ROADMAP Phase 5 states the gate rule: A10/A11 are
  PASS only if ADR-scheduled, else WAIVED with ADR — "WAIVED expected when
  unscheduled; v1.0 never depends on unscheduled work." WORKFLOW atoms
  W-0310 (A10 atom 1) and W-0338 (A11 atom 1) both start with the same
  research gate: "Research gate first (ADR)". This ADR is that gate.
  Current tree state (verified on `origin/main` e2930b7): no canvas or media
  code path exists in `feather-paint`/`feather-layout`/`feather-js`
  (no canvas element handling, no `getContext` binding, no media decoder
  dependency; `feather-paint` decodes PNG/JPEG only); no FUNCTIONAL-SPEC
  criteria (no FR-A8/FR-A9), no corpus/WPT fixture, no a11y analysis for
  canvas-only content (ACCESSIBILITY §7 limitation noted at W-0319).
- Decision (proposed):
  - **A10 and A11 are WAIVED for v1.0**, citing this ADR once Accepted and
    merged (TEST-RECORDS rows then flip `IN_PROGRESS → WAIVED` with this
    ADR ID in Notes, dashboard recount in the same commit).
  - v1.0 makes **no** Canvas 2D, WebGL, `<video>`, or `<audio>` claim:
    no such symbols in the frozen public API (ADR-012), no support matrix
    entry, release notes list them as known limitations (RELEASE §7).
  - Unknown-element degradation stays the v1.0 behavior for `<canvas>`,
    `<video>`, `<audio>`: render as a generic inline container, never panic
    (STANDARDS Compatibility Policy), locked by
    `engine/feather-webview/tests/api_freeze.rs`.
  - WebGL stays an explicit non-goal until a GPU ADR schedules it
    (W-0316): software GL contradicts ADR-001 (no wgpu in MVP) and the
    PERFORMANCE §1 budgets; interaction with Z7 (GPU-as-default deferred)
    must be decided in that ADR, not here.
- Consequences:
  (+) v1.0 scope is honest and schedulable; no silent PASS, no fake
      implementation rushed in at freeze time without criteria/corpus.
  (−) Canvas/media-dependent pages degrade in v1.0 (documented limitation);
      sites feature-detecting canvas/media get the unsupported path.
  (!) JS has no canvas binding at all today, so page feature-detection sees
      `undefined` rather than a spec-shaped `getContext() → null`; recorded
      as a known limitation, not frozen API (see ADR-012 appendix).
- Alternatives rejected:
  - Schedule Canvas 2D software raster for 1.0 now: rejected for this PR —
    no criteria, corpus goldens, JS binding design (W-0313), or fidelity
    tolerances (W-0322) exist; landing it blind would violate freeze
    discipline (ADR-012) and AGENTS §5/§6 (criteria before PASS).
  - Silent deferral (leave rows NOT_STARTED): rejected — ROADMAP requires
    the explicit WAIVED-with-ADR path for unscheduled P5 rows.
- Revisit trigger: a post-1.0 ADR that (a) writes FUNCTIONAL-SPEC criteria
  for the scheduled slice, (b) names the decoder/raster approach with a
  dependency note (AGENTS §2.6), and (c) for media, states the
  PERFORMANCE §1.1 media policy concretely (poster-first, transient decoded
  frames, no autoplay retention — W-0338/W-0341/W-0347). Canvas 2D software
  raster is the expected first slice; WebGL needs its own GPU ADR.
