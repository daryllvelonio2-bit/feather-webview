# ADR-003: Cargo workspace of small crates (feather-html, -dom, -css, ...)

- Status: Accepted (2026-12-24)
- Context: A browser engine is many separable subsystems (parser, CSS, layout,
  paint, JS, net). One giant crate becomes unreviewable; crates.io-published crates
  also let others reuse just the parser/CSS engine.
- Decision: Workspace with crates mirroring components (see Architecture §10).
  `engine/feather-webview` = public facade for the standalone engine;
  `browser/feather-browser` = the separate browser application binary.
  Engine/browser independence is normative in ENGINE-BOUNDARY.md (ADR-005).
- Consequences: (+) testable boundaries, parallel compile, crate-level MSRV/deps.
  (−) more Cargo plumbing; internal APIs must stay disciplined (pub(crate) by default).
- Alternative rejected: single binary crate (faster start, but forces big-bang refactor later).
- Rule: a crate may only depend "downward" (html→dom←css←layout←paint; js/net sideways via traits).
