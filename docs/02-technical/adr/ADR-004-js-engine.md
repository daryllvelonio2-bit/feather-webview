# ADR-004: JavaScript via Boa behind a trait; custom VM deferred

- Status: Accepted (2026-12-24)
- Context: Writing a performant, spec-complete JS engine from scratch is a
  multi-year effort by itself (parser, GC, JIT never). The project's differentiating
  goal is the lightweight Rust *shell/engine*, not re-inventing V8.
- Decision: `feather-js` defines trait `JsEngine`; MVP impl wraps Boa (pure Rust,
  no FFI, small footprint). DOM bindings live in `feather-js` via `DomBridge` trait
  so the engine can be swapped (own interpreter, QuickJS FFI, or future crate).
- Consequences: (+) P1 achievable in weeks; safe Rust JS execution; testable.
  (−) Boa perf/spec gaps affect pages (documented); JS adds ~5–15 MB (budget revised in P1 — static mode stays ≤3 MB with JS disabled/never initialized).
- Revisit trigger: if Boa blocks >X% of target pages at P1 exit review, evaluate
  QuickJS-ng (C FFI, contradicts pure-Rust goal → needs new ADR) or scoped own-interpreter for DOM subset.
- Honesty rule: marketing/docs must say "JS via Boa" until/unless replaced.
