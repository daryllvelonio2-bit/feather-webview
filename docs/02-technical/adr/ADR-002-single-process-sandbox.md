# ADR-002: Single-process first; sandbox via capabilities, isolation later

- Status: Accepted (2026-12-24)
- Context: Multi-process isolation (like Chromium) is the strongest web security
  model but multiplies RAM (per-renderer overhead alone often > our whole 3 MB
  budget) and engineering cost for a solo project.
- Decision: P0–P3 single process. Page JS runs in-engine with NO host syscalls;
  host access only via explicitly granted bridges (capability model, default-deny).
  Renderer logic isolated behind `Renderer`/loader traits so an out-of-process
  backend (`--renderer` mode, IPC pipes) can be added at P4 without redesign.
- Consequences: (+) footprint goal achievable; simpler debugging/development.
  (−) a memory-safety bug in engine = host compromise (same-process risk, documented
  honestly); no crash isolation between tabs until P4.
- Mitigations: forbid(unsafe) default, fuzz heavily, no JS→host calls except allowlist,
  treat ALL page bytes as hostile input.
- Revisit trigger: before claiming "safe for arbitrary internet browsing" → P4 gate.
