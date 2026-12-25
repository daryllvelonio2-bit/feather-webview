# ADR-012: API freeze at 1.0 — frozen surface, SemVer rules, effective conditions (PROPOSED P5 prep)

- Status: **PROPOSED** (2026-12-25, branch `feat/p5-release`) — not accepted
  until reviewed and merged. Freezing is **not** in effect while this ADR
  is PROPOSED; pre-1.0 rules (API-SPEC §6: minors may break) still apply.
  No Cargo version bump and no tag are made by this ADR/PR (see below).
- Context: API-SPEC §6 has always said "API frozen at 1.0 (P5)" without
  naming the frozen surface. The shipped `engine/feather-webview` public
  surface on `origin/main` e2930b7 has grown beyond the §1 sketch through
  the P1 (JS), P2 (net), and M1 (host seam) legs, and API-SPEC §7 still
  claims `HeadlessWebView` is `Send`, which the shipped code honestly
  downgraded to `!Send` (Boa `Context` is single-threaded; see lib.rs
  crate docs). A freeze must name the actual surface or it freezes fiction.
- Decision (proposed): when this ADR is Accepted and merged, API-SPEC
  **1.0.0** is frozen as follows (full table in API-SPEC §6, locked by
  `engine/feather-webview/tests/api_freeze.rs`):
  - **Types:** `WebView`, `HeadlessWebView`, `WebViewBuilder`, `LoadHandle`,
    `Window`, `JsValue` (= `serde_json::Value`), `Error`, `WebViewEvent`,
    `LogLevel`, `ErrorKind`, `Permission`.
  - **Non-exhaustive enums** (`Error`, `WebViewEvent`, `LogLevel`,
    `ErrorKind`, `Permission`): existing variants may not be removed or
    renamed; new variants may be added in a minor without breaking hosts
    (who must already match with a wildcard arm outside the crate).
  - **`WebViewBuilder` fields are frozen as-is** (`window`, `size`,
    `javascript_enabled`, `user_agent`, `data_dir`, `on_event`): the struct
    is deliberately **not** `#[non_exhaustive]` — in-tree consumers
    (browser shell, examples, JNI seam) construct it with `..new()` spread
    literals today, so adding `#[non_exhaustive]` now would be a breaking
    change disguised as freeze prep. Field removal/rename/type change is a
    major bump; setter-style additions are the post-1.0 growth path.
  - **Methods/events:** the full table in API-SPEC §6 (load/eval/nav,
    lifecycle + host-seam accessors from the M1 leg, IME/touch, events,
    `respond_permission`/`respond_cert`) freezes as shipped, including the
    documented stub semantics in the appendix below. `WebView` is `!Send`;
    `HeadlessWebView` is `!Send` (correcting API-SPEC §7 to match shipped
    code — restoring `Send` needs an ADR-007 `unsafe` exception, post-1.0).
  - **Features:** `{js, net, offscreen, wgpu-surface}` frozen as a set.
    `wgpu-surface` is currently an declared-but-empty evaluation stub
    (no code; Z7 deferred) — giving it behavior later is additive (minor).
    Changing the default feature set is a major bump.
  - **SemVer:** removing/renaming any frozen item, changing a signature,
    tightening a documented stub into different observable behavior, or
    changing defaults = major. Adding methods/variants/features = minor.
  - **JS-side + IPC (§3/§4):** `window.feather.invoke` / `onInvoke`, the
    `{id, method, params}` JSON protocol, 16 MB cap, and `-32601` for
    unknown methods freeze as written.
- Appendix — frozen-as-is known limitations (documented, not hidden;
  tightening any of these is a major change under the rules above):
  reload-only history (`can_go_back`/`can_go_forward` false, FR-C4);
  `set_zoom`/`stop`/`respond_permission`/`respond_cert` are no-op stubs;
  `invoke_handler` currently emits `WebViewEvent::Ipc` synchronously and
  returns `Null` (TEST-RECORDS E2 ledger row still `NOT_STARTED` on main —
  reconcile E2/E3 ledger status with the P1 code before the tag decision);
  no canvas/media/iOS surface exists (ADR-010/ADR-011 waives).
- Effective conditions (all required; none is done by the preparing PR):
  1. This ADR reviewed and merged as Accepted (docs-only merge is enough
     for the *freeze decision*; it does not by itself cut 1.0).
  2. CI green on the merging PR, including `api_freeze.rs`.
  3. Phase gates P0–P4 PASS per TEST-RECORDS §F (all `NOT_STARTED` at prep
     time) — the 1.0 *tag* decision is WORKFLOW W-1790, separate from freeze.
  4. Cargo bump + tags executed at release time per RELEASE §7 checklist
     (workspace `1.0.0`, intra-workspace `version = "0.1"` requirements —
     note `"0.1"` does not match `1.0.0` — plus the synthesized manifest
     version in CI's engine-standalone job).
- Consequences:
  (+) Embedders get a named, test-locked surface; growth stays possible
      via non-exhaustive variants and additive methods.
  (−) Stub semantics freeze too — fixing `invoke_handler` delivery or
      zoom/history properly becomes a deliberate major (or pre-tag fix
      landed *before* acceptance, while still pre-1.0).
  (!) Accepting this ADR before items in the appendix are fixed freezes
      them knowingly; reviewers should treat acceptance as that decision.
- Alternatives rejected:
  - Freeze only the §1 sketch: rejected — it omits shipped M1/P1 methods
    that consumers (mobile JNI seam, shell) already program against.
  - Add `#[non_exhaustive]` to `WebViewBuilder` as part of freeze prep:
    rejected for this PR — breaking change to existing consumers; revisit
    pre-tag only as an explicit, separately-reviewed breaking change.
  - Bump Cargo to 1.0.0 in this PR: rejected — implies release readiness
    while §F gates are NOT_STARTED; bump belongs to W-1790/W-1791.
