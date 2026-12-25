# ADR-009: P4 gate review — stay single-process, harden capability sandbox

- Status: Accepted (P4 gate, 2026-12-25) — amends review posture of
  ADR-002, does not schedule multi-process.
- Context: ADR-002 said "P0–P3 single process; revisit before claiming
  safe for arbitrary internet browsing → P4 gate". SECURITY §8 requires a
  P4 full threat-model re-review before any "daily driver for arbitrary
  web" claim. TEST-RECORDS F2 asks for a gate review (SECURITY §8,
  test type "security review + tests").

## Review (evidence as of this leg)

| Question | Answer |
|---|---|
| Is multi-process site isolation scheduled? | No. Z6 stays DEFERRED. Per-renderer overhead alone often exceeds the whole ≤3 MB idle budget (PERFORMANCE §1); a solo project cannot carry Chromium-grade isolation cost honestly. Gate **decides against** scheduling it now. |
| What is the load-bearing wall until then? | Safe Rust: `#![forbid(unsafe_code)]` in every engine crate (CI boundary+unsafe scan), parser fuzz corpora (X4), caps on bytes/nodes/decode (SECURITY §4). A memory-safety bug = host compromise — documented, not marketed away (SECURITY §5). |
| JS→host surface | No ambient FS/net/process globals. Pages reach the host only via `WebView::invoke_from_page`, now gated by `SandboxPolicy` (deny-default; host grants method names explicitly). `invoke_handler` (host→JS) is host-initiated and always allowed. |
| DevTools (E6) exposure | CDP subset is host-opt-in (`devtools_enabled`, default off) and stdio-only in the shell leg; a page cannot enable it. |
| File access | `load_url` file legs are host-API only; web origins get no host-FS bridge (FR-F4). Mixed content blocked (SECURITY §6). |
| Residual risks (accepted, tracked) | Single-process crash domain (one tab's parser/JS fault can kill the host — mitigated by forbid-unsafe + caps + fuzz, not eliminated); no per-origin process memory accounting; capability grants are per-webview, not per-origin yet (origin partitioning of storage remains F1). |

## Decision

1. **Stay single-process** through the P4 finish line. Z6 remains
   DEFERRED; scheduling multi-process needs a future ADR with a
   measured RAM budget.
2. **Harden the capability model** in this leg: `SandboxPolicy`
   deny-default + `invoke_from_page` gate + tests
   (`p4_hardening.rs` f2 test) is the enforceable artifact of the gate.
3. **No "Chromium-grade sandbox" claims** (SECURITY §5, AGENTS §7).
   Marketing/UI copy must say single-process + capability sandbox.
4. F2 row disposition: gate review **complete** (this ADR), but the
   feature (isolation *or* capability sandbox) stays IN_PROGRESS until
   CI proves the tests green and the P4 pack closes — a review alone
   is not a PASS (TEST-RECORDS golden rule).

## Consequences

- (+) Enforceable default-deny JS→host boundary ships now; gate
  question answered with evidence instead of deferral-by-silence.
- (−) Honest residual risk remains: same-process failure domain.
  Revisit trigger unchanged from ADR-002, now sharpened: schedule
  multi-process only when a measured design fits the idle-RSS budget.
