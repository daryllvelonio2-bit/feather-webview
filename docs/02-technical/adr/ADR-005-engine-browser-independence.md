# ADR-005: Engine completely independent from browser shell (feather-webview ≠ feather-browser)

- Status: Accepted (2026-12-24)
- Context: The webview engine must be reusable later — embedded in other apps,
  published to crates.io, tested headless — without dragging in browser-shell
  concerns (tabs, address bar, history UI, profiles). A literal browser is just
  *one* consumer of the engine. Coupling them would make the engine unusable
  elsewhere and force every embedder to pay for shell code, state, and deps.
- Decision:
  - `engine/` = the complete, standalone webview engine. Zero dependency on
    `browser/`. Contains all rendering, parsing, JS, and networking logic plus
    the public embed API (`feather-webview` crate).
  - `browser/` = the literal Feather browser application. Depends **only** on
    the engine's public API (`feather-webview` crate), never on engine internals.
  - Direction of dependency is **one-way**: browser → engine. Engine crates must
    never import, reference, or feature-gate on browser types.
  - CI enforces the boundary: engine builds and its full test suite passes with
    `browser/` removed; a boundary check fails the build if any `engine/**`
    source references `feather-browser`.
- Consequences:
  (+) Engine reusable/publishable alone; shell can be rewritten/replaced without
      touching engine code; headless/server embedders unaffected by UI deps.
  (+) Clean versioning: engine crates version independently of the browser app.
  ( ) Slight discipline cost: engine must expose everything the shell needs via
      its public API (events, hooks, state queries) instead of reaching inside.
  ( ) Traits/hooks needed for shell concerns (navigation prompts, download
      handling, permission asks) must be designed into the engine API — see
      ENGINE-BOUNDARY.md §4. This is intentional: it makes the API complete.
- Alternatives rejected:
  - Single crate with shell inside engine (fails reuse goal; embedders inherit
    tabs/address-bar code and deps).
  - Shell as a feature flag / module of the webview crate (same coupling problem;
    `browser/` could not be deleted or replaced cleanly).
  - Sharing internal crates between engine and shell (shell would depend on
    internals; engine could not be published standalone).
- Revisit trigger: if an engine-internals dependency becomes unavoidable for a
  shell feature, stop and design a public API extension (ADR-required) instead
  of breaking the boundary silently.
