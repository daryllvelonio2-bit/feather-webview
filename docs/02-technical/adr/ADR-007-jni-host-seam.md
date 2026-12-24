# ADR-007: JNI host seam is the sanctioned unsafe boundary (M1)

- Status: Accepted (2026-12-24)
- Context: STANDARDS-CODE requires `#![forbid(unsafe_code)]` per crate
  unless ADR-granted with SAFETY comments. The Android host must cross
  JNI (`extern "system"` entry points, raw handle pointers), which is
  impossible without `unsafe`.
- Decision: `mobile/feather-android` is the **only** crate granted
  `unsafe_code = "allow"`, and only inside that crate. Engine crates
  (`engine/**`) keep `#![forbid(unsafe_code)]` unchanged; the boundary
  scan enforces this (CI `boundary` job greps engine sources).
- Rules for the seam:
  - Every JNI entry point is wrapped in `catch_unwind`; a panic yields
    a sentinel return code, never an abort across the FFI boundary.
  - Handles are null-checked before dereference; destroy is
    double-call safe (host nulls handle; second call sees 0).
  - All JNI pointer dereferences carry a `// SAFETY:` comment stating
    the create/destroy pairing invariant.
  - No engine types cross the boundary except owned, `Send`-free data
    (strings in, RGBA bytes out).
- Consequences: the unsafe surface is one small, auditable crate; the
  engine remains fully safe Rust. The iOS host (M3) will need an
  equivalent ADR for its C-ABI seam — do not reuse this grant silently.
