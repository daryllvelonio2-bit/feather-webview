# ADR-006: Mobile-first platform order (Android → iOS → desktop)

- Status: Accepted (2026-12-24)
- Supersedes: the desktop-first platform assumption recorded as Z4 (deferred
  mobile ports) in TEST-RECORDS §Z and PRD NG3; PRD/ROADMAP/AGENTS/
  ARCHITECTURE are amended by this ADR. ADR-001 is amended only in its
  platform scope: `winit`/`softbuffer` remains the desktop/default surface
  path, and mobile surfaces plug into the same `Surface` abstraction; no
  other ADR-001 decision changes.
- Context: The owner directed a mobile-first strategy on 2026-12-24:
  Android first, then iOS; the mobile engine and its first consumer (a
  minimal mobile embed example, then the mobile browser shell) come before
  the desktop shell. Doing this silently would violate AGENTS.md §0/§2
  (docs rule over chat requests; an explicit override needs an ADR first),
  so this ADR records the override and schedules the work before any code.
- Decision:
  - Platform order is **Android → iOS → desktop** (Linux after mobile;
    Windows/macOS follow the Linux desktop port). The portable engine core
    (`engine/feather-{html,dom,css,layout,text,paint,js,net}`) is shared by
    every platform; platform work is confined to the host seam
    (`feather-webview` platform surface/input/data-dir adapters plus the
    shell-side consumer), preserving ADR-005 one-way dependency.
  - Z4 is un-deferred: its TEST-RECORDS row flips `DEFERRED → WAIVED`
    citing this ADR, and the scheduled work lands as active rows
    **M1 (Android engine host, P0)**, **M2 (Android consumer shell, P3)**,
    **M3 (iOS engine host + consumer, P5)** in FEATURE-LIST (new §I),
    TEST-RECORDS (§I), FUNCTIONAL-SPEC (FR-M), and WORKFLOW-TODO §M
    (W-1832..W-1900). Z1–Z3 and Z5–Z7 are unchanged.
  - Desktop stays in the v1.0 finish line **after** mobile: the P3 shell
    gate is split into an Android-consumer leg plus a desktop leg, and the
    P0/P1/P2 engine gates gain per-platform legs (Android required at P0;
    iOS required from P5). No phase gate weakens: fidelity (TEST-STRATEGY
    §1, PERFORMANCE §1.1a) and the ≤20 MB total heavy-page budget apply
    unchanged on every supported platform.
  - Mobile host requirements enter the platform contract now (touch,
    IME/keyboard, lifecycle pause/resume, density/viewport, thermal and
    battery behavior, Android app data dirs, iOS sandbox data dirs) so the
    P0 Android host is designed once instead of retrofitted.
- Consequences:
  (+) The reusable-engine promise is proven on the hardest target first;
      the same engine serves mobile and desktop consumers with no fork.
  (+) Z4's ADR-required path is satisfied explicitly; no silent scope creep.
  (−) P0 starts with Android host design (surface, input, lifecycle) before
      the desktop window path; desktop shell polish moves later.
  (!) iOS cannot be built or tested locally by rule (AGENTS.md §2.2); its
      P5 gate evidence comes from GitHub Actions macOS runners and
      emulator/simulator artifacts only.
- Alternatives rejected:
  - Desktop-first with mobile as a later port (rejected by the owner
    2026-12-24; also leaves mobile form-factor constraints untested until
    the engine API has hardened around desktop assumptions).
  - iOS first (rejected by the owner 2026-12-24; Android's open toolchain
    and CI-verifiable emulator path make it the cheaper first proof).
  - Mobile engine only, no consumer until desktop (rejected: "both" —
    engine host and consumer shell advance together per platform).
- Revisit trigger: if Android P0 evidence (CI run + device/emulator install
  proof) shows the ≤3 MB / ≤20 MB budgets cannot hold on mobile hardware,
  stop and re-open this ADR with measured numbers instead of widening the
  budget silently.
