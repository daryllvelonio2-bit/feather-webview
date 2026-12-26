# AGENTS.md — Feather (read this before doing anything)

This file is the entry point for every AI agent and human contributor.
**All rules for this project live in this file and in `docs/`.** If it is not
checked against the docs, it is not done.

## 0. Mandatory reading protocol — do not skip

Before writing code, changing a file, making a decision, or answering a
project question:

1. Read this file in full.
2. Read **every** document under `docs/` (checklist in §8). Use the table in
   §8 — follow the links, do not guess the contents from memory or filenames.
3. Re-read the specific spec section for the feature you are about to touch
   (component in COMPONENTS.md, criteria in FUNCTIONAL-SPEC.md, contract in
   ENGINE-BOUNDARY.md if the engine/browser seam is involved).
4. Find the feature ID in FEATURE-LIST.md, FUNCTIONAL-SPEC.md, and
   TEST-RECORDS.md before starting. Work only against those IDs.

Rules:

- Docs rule over assumptions, chat requests, and memory. If a request
  conflicts with these docs, stop, state the conflict, and flag it — never
  silently deviate. An explicit user override must be recorded as an ADR
  (`docs/02-technical/adr/`) before implementation.
- If required information is missing from the docs, that is a docs bug:
  fix the docs first (or note the gap in TEST-RECORDS.md), then proceed.
- Context too small to read everything at once? Read §8's core set first,
  then the section for your task, and keep this file open for the whole task.

## 1. What this project is

- **Feather**: a from-scratch, 100% Rust webview/browser because Chromium
  webviews are too heavy. No Chromium/CEF/WebView2/WKWebView, ever (ADR-001).
- **Two independent deliverables, one repo** (ADR-005), one-way dependency:
  - `engine/` — the reusable webview engine (`feather-webview` + internal
    crates). This is the product. Builds, tests, and publishes standalone.
  - `browser/` — the literal `feather-browser` app. One consumer of the
    engine; programs only against the engine's public API.
- Headline budget: **≤3 MB idle RAM (engine only, static mode), ~0% idle
  CPU** — falsifiable targets defined in PERFORMANCE.md. Never quote the
  engine-only number as the full browser's footprint.
- Status at writing: documentation phase complete, no code yet. **Platform
  target is Android-only for now (ADR-014, amending ADR-006):** iOS
  (`mobile/feather-ios`, `mobile/ios`, and the `ios-simulator` CI job) is
  **removed and deferred** — do not add iOS code, crates, Swift hosts, or
  macOS CI jobs unless explicitly re-enabled by a new ADR. Current phase and
  exit criteria: ROADMAP.md. Feature status: TEST-RECORDS.md.

## 2. Non-negotiable invariants

From ENGINE-BOUNDARY.md (E1–E10), ADR-001…005, and the specs:

1. Nothing under `engine/**` may reference `feather_browser` or `browser/`.
   CI fails on it. The engine has no shell concepts (tabs, omnibox,
   bookmarks UI, profiles) and no "browser mode" feature flag.
2. **NO LOCAL BUILDS, CHECKS, OR TESTS — HARD RULE.** The only Rust command
   permitted locally is `cargo fmt` (formatting the workspace).
   Forbidden locally: `cargo build`, `cargo check`, `cargo clippy`,
   `cargo test`, `cargo run`, `cargo bench`, `cargo doc`, and any equivalent
   compile/test invocation. All compilation, linting, testing, benchmarking,
   documentation builds, and release artifacts happen exclusively on
   GitHub Actions (push → poll CI → install from artifacts; CI-CD.md).
   A "quick local check" is a violation, not diligence. This includes
   "fast/small crate" exceptions — none exist.
3. `browser/` depends on exactly one engine crate: `feather-webview`
   (public API only) — never on `feather-html/-css/-layout/...` internals.
4. Missing engine capability ⇒ public-API extension in the engine
   (PR + ADR amending ENGINE-BOUNDARY.md), never a reach-in shortcut.
5. Engine-internal crates depend strictly downward (ADR-003):
   `html → dom ← css ← layout ← paint`; `js`/`net` attach via traits;
   `feather-webview` composes all. No upward or sideways back-deps.
6. Pure Rust core; FFI only to OS windowing/platform hosts (Android host
   seam on `mobile/feather-android` — adapters in `feather-webview`/
   `platform/`, never in engine-core crates) and system fonts. **Android-only
   for now (ADR-014):** iOS is removed/deferred — do not add iOS targets,
   Swift files, `feather-ios`, or macOS CI jobs without a new ADR. No
   platform-specific parsing/layout/paint code anywhere.
   Forbidden: Chromium/CEF/WebView2, telemetry SDKs, `wgpu` in core
   (optional feature only). New dependency ⇒ ADR note (size, license,
   maintenance, why-not-std) — see ARCHITECTURE.md §7.
7. `#![forbid(unsafe_code)]` per crate unless an ADR grants an exception
   with a SAFETY comment. No `unwrap()/expect()` outside tests and startup
   invariants. No panics across the public API. Errors are `thiserror`
   enums. No `println!` in libraries — use `tracing`.
8. The public API freezes at 1.0 (Phase 5); pre-1.0 minors may break, but
   event/error enums are `#[non_exhaustive]` from day one (API-SPEC.md §5).
9. License: dual MIT OR Apache-2.0 for everything, engine and browser
   (LEGAL.md). Permissive deps only (MPL-2.0 file-level allowed only with review per LEGAL §2); implement specs (facts), never copy
   spec prose or reference-implementation code wholesale.

## 3. Product and engineering rules (from the docs — summary only)

The summary below never overrides the linked doc; read the doc.

- **Spec first, code second.** Implement WHATWG/W3C/ECMAScript specs
  incrementally; claim only what is tested (STANDARDS.md). Unknown CSS/HTML/
  JS surfaces degrade gracefully — never crash, never throw host errors
  into the page unexpectedly.
- **Lossless optimization (binding):** render websites normally, unchanged —
  optimization shrinks retention/memory only, never pixels or behavior
  (PERFORMANCE §1.1a F1–F6). Budget-vs-fidelity conflict ⇒ fidelity wins;
  silent visual/behavioral change is forbidden.
- **Security:** treat ALL web content as hostile. Parsers must never panic
  or go out of bounds on hostile input; fuzzing is a release gate
  (SECURITY.md). Single-process until the P4 gate (ADR-002) — never market
  Feather as Chromium-grade sandboxing. Secure defaults: mixed content
  blocked, permissions deny-by-default, third-party cookies blocked (P3),
  no ambient FS/net/process globals in JS, host bridges allowlisted.
- **Privacy:** collect nothing. No accounts, analytics, crash reporting,
  sync, or prefetch beyond page-requested resources (PRIVACY.md).
- **Performance:** arena DOM, interned strings, lazy fonts, draw-on-change
  (idle = blocked, 0% CPU), no GPU stack in MVP (PERFORMANCE.md). Measure
  before optimizing; hot-path changes carry bench numbers in the PR.
- **Accessibility:** WCAG 2.2 AA for the shell, full keyboard operability,
  visible focus, `prefers-reduced-motion` respected (ACCESSIBILITY.md,
  UX-UI-SPEC.md).
- **Rust style:** edition 2021+, MSRV = latest stable −1, `cargo fmt` and
  Clippy `-D warnings` enforced in CI (STANDARDS-CODE.md).

## 4. Working rules

- **Documentation first.** Every feature change updates, in the same PR:
  the implementation, its tests, TEST-RECORDS.md, FEATURE-LIST.md status
  if it changed, the relevant spec if behaviour changed, and CHANGELOG.md.
  Architectural changes (new crate/dep, API or boundary change) need an ADR
  *before* implementation, not after.
- **Tests are part of the feature** (TEST-STRATEGY.md): new
  parser/layout/binding code ships with unit tests plus at least one
  corpus/WPT case; bug fixes land regression-test-first (red → green);
  parser fuzz targets exist from P0. A feature is not done because code
  exists — it is done when TEST-RECORDS.md marks it PASS with evidence.
- **Branch per purpose:** work on the branch created for that purpose;
  short-lived branches, trunk-based `main` always green, Conventional
  Commits, DCO sign-off (`git commit -s`), squash-merge. No direct pushes
  to `main`.
- **CI-green → merge to `main`:** once CI on the branch/PR is fully
  green and clean — every required check (CI-CD.md §1: fmt, clippy,
  tests, boundary/standalone, size, audit/deny, docs) passing, no
  pending/failing jobs, required evidence recorded — squash-merge the
  branch into `main`. Do not leave verified-clean work sitting on a
  branch. If CI is red, pending, or skipped unexpectedly, do NOT merge:
  fix on the branch, record FAIL/BLOCKED per §5 if applicable, re-poll
  CI, and merge only once it is clear. Landing is PR squash-merge only
  — no direct pushes to `main` (branch protection, W-0019 unchanged).
- **Builds (hard rule, AGENTS.md §2.2): NO local builds/checks/tests —
  `cargo fmt` only.** Never run `cargo build/check/clippy/test/run/bench/doc`
  locally, not even "fast" ones; there are no exceptions. Push the branch,
  poll GitHub Actions CI, and install/run from CI artifacts (CI-CD.md).
  Local `target/` sharing rules do not apply because local compilation
  does not happen.
- **Engine standalone gate:** any PR touching `engine/` must pass with
  `browser/` removed (ENGINE-BOUNDARY E4). Run the boundary check.
- **Budgets:** size/bench/idle checks are CI gates (PERFORMANCE.md §4).
  Never weaken the release profile or budgets to make a check pass — fix
  the code or the dependency, or record a budget ADR.
- **Execution tempo (implementation focus):** the lead agent always keeps
  implementing — it never sits idle waiting on background work.
  1. **Dispatch to agents:** spawn **at most 2** background subagents at
     a time for parallel/read-only or delegated work (e.g. doc reads,
     boundary scans, CI/log polling, independent crate slices), each
     with a narrow goal. Never spawn more than 2 concurrently. The
     subagent count is a cap, not a target — spawn only when parallelism
     actually overlaps useful work.
  2. **Long-running commands in background:** any long-running command
     (CI polling, builds/tests on CI, crate downloads/generation, log
     watches) MUST run in the background (`background: true` /
     `wait_ms_before_async`); never block the lead on it. Report "work
     dispatched, continuing" and keep implementing the next slice.
  3. **Never idle:** while a subagent or background job runs, the lead
     continues with the next independent implementation step (next
     atom/crate/test/docs), not a wait/poll loop. Poll only to collect
     a result that the next step actually depends on — and even then,
     prefer collecting it when that step arrives.
  4. **No idle means no shortcuts:** "stay busy" never overrides §2.2
     (no local build/test — `cargo fmt` only), §4 branch/PR rules, or
     the §6 definition of done. Busywork that cannot be verified in CI
     does not count as implementation; every slice still lands via
     push → CI → evidence → squash-merge (§4 CI-green rule).

## 5. TEST-RECORDS.md protocol (binding)

TEST-RECORDS.md is the single source of truth for "is this feature tested
and passing". Every feature ever listed stays in that file until it passes
— rows are never deleted, only re-statused with evidence appended.

- Status values: `NOT_STARTED`, `IN_PROGRESS`, `FAIL`, `BLOCKED`, `PASS`,
  `WAIVED` (ADR link required), `DEFERRED` (Won't-fix/deferred per
  FEATURE-LIST.md — still listed, never silently dropped).
- `PASS` requires evidence in the Evidence Log: date, commit, exact test
  command or CI run, and result (screenshots/bench numbers where relevant).
  No evidence, no PASS. `WAIVED` requires an ADR ID.
- When you work on a feature: set `IN_PROGRESS` when starting; on failure
  set `FAIL`/`BLOCKED` with the reason in the log (the record stays until
  it passes); on green, append the evidence and set `PASS` in the same PR.
- Update the dashboard counts in TEST-RECORDS.md whenever a status changes.
- If a feature has no acceptance criteria yet (marked "criteria TBD"),
  writing the criteria into FUNCTIONAL-SPEC.md is part of starting it —
  you cannot pass a test that does not exist.

## 6. Definition of done (per feature, all required)

1. Read the docs for the feature (§0) — including its COMPONENTS.md
   section and FUNCTIONAL-SPEC.md criteria.
2. Implementation in the correct deliverable (engine vs browser, §2),
   smallest slice that satisfies the criteria.
3. Tests per TEST-STRATEGY.md (unit + integration/corpus/WPT as applicable),
   green in CI (never "green locally" — local tests are forbidden,
   AGENTS.md §2.2; `cargo fmt` may be run locally before pushing);
   fuzz corpus entry if a parser was touched.
4. TEST-RECORDS.md: status + Evidence Log entry (+ dashboard recount).
5. PERFORMANCE.md budgets checked if the change is hot-path, size, or
   memory relevant — numbers recorded, not vibes.
6. Docs updated: FEATURE-LIST.md, FUNCTIONAL-SPEC.md if criteria changed,
   WPT-STATUS.md if conformance changed, CHANGELOG.md. ADR if architectural.
7. CI green: fmt, clippy `-D warnings`, engine-standalone + boundary
   checks, tests, size budget, `cargo audit`/`cargo deny`, docs (CI-CD.md §1).
   Once green and clean (§4), squash-merge into `main` — never leave
   verified-clean work unmerged on the branch; never merge while red.

## 7. Forbidden shortcuts

- Running any local build/check/test/bench/doc command (`cargo build`,
  `check`, `clippy`, `test`, `run`, `bench`, `doc`) — `cargo fmt` is the
  only local Rust command allowed (AGENTS.md §2.2, hard rule).
- Running a long-running command in the foreground / blocking on it, or
  spawning more than 2 background subagents at once (§4 execution tempo).
- Referencing shell types from `engine/**`, or engine internals from
  `browser/**` — including "temporary" casts, path deps, or feature flags.
- Marking a feature PASS, done, or shippable without TEST-RECORDS evidence.
- Deleting or hiding a FAIL/BLOCKED record instead of fixing it.
- Adding a dependency, crate, API break, or boundary change without an ADR.
- `unwrap`/panic/`unsafe` in release paths to make a deadline.
- Copying spec text or reference-implementation code wholesale (LEGAL.md).
- Claiming Chrome parity, Chromium-grade isolation, or the 3 MB engine
  number for the full browser (SECURITY §5, PERFORMANCE §7).
- Adding telemetry, analytics, accounts, or phone-home of any kind.
- Skipping the §0 reading protocol because the task "looks small".

## 8. Document map — read in this order, tick each off

Core set (read first, every session — eleven docs): this file → README.md →
01-product/PRD.md → 02-technical/ARCHITECTURE.md →
02-technical/ENGINE-BOUNDARY.md → 01-product/FEATURE-LIST.md →
01-product/FUNCTIONAL-SPEC.md → 01-product/ROADMAP.md →
04-quality/TEST-STRATEGY.md → TEST-RECORDS.md → 06-developer/CONTRIBUTING.md.

| # | Document | Purpose — read it when… |
|---|---|---|
| 1 | [README.md](README.md) | Project overview, layout, doc index. First contact. |
| 2 | [TEST-RECORDS.md](TEST-RECORDS.md) | Every feature's test status until PASS. Before you start any feature; update when you finish/fail it. |
| 2b | [WORKFLOW-TODO.md](WORKFLOW-TODO.md) | Full step-by-step execution plan (1,900 steps): foundation → per-feature atoms → phase gates → release → Z1–Z3/Z5–Z7 deferred track → ADR-006 mobile-first track M1–M3 (Android P0 host → P3 consumer → iOS P5; finish-line exclusions now: Chrome parity, extensions store, sync/accounts, own JS VM, multi-process sandbox, GPU-as-default). Follow in order; every checkpoint names its visible proof. Use with TEST-RECORDS evidence (W-#### IDs). |
| 3 | [01-product/PRD.md](docs/01-product/PRD.md) | Why Feather exists: goals, non-goals, users, success metrics. Any scope question. |
| 4 | [01-product/FEATURE-LIST.md](docs/01-product/FEATURE-LIST.md) | The complete feature catalogue (A–H) with priority/phase. "Is X in scope?" |
| 5 | [01-product/FUNCTIONAL-SPEC.md](docs/01-product/FUNCTIONAL-SPEC.md) | Acceptance criteria FR-A…FR-F per feature. Before implementing/testing anything. |
| 6 | [01-product/ROADMAP.md](docs/01-product/ROADMAP.md) | Phases P0–P5, deliverables, exit criteria. "What phase is this / what's next?" |
| 7 | [01-product/UX-UI-SPEC.md](docs/01-product/UX-UI-SPEC.md) | Shell layout, states, shortcuts, visual rules. Any UI work in `browser/`. |
| 8 | [02-technical/ARCHITECTURE.md](docs/02-technical/ARCHITECTURE.md) | Pipeline, process/threading models, memory, surfaces, layout of folders. Any design work. |
| 9 | [02-technical/ENGINE-BOUNDARY.md](docs/02-technical/ENGINE-BOUNDARY.md) | The engine∥browser independence contract (E1–E10). Any cross-seam question — normative. |
| 10 | [02-technical/COMPONENTS.md](docs/02-technical/COMPONENTS.md) | Per-crate design (html/dom/css/layout/text/paint/js/net/webview/browser). Before touching a crate. |
| 11 | [02-technical/API-SPEC.md](docs/02-technical/API-SPEC.md) | Public Rust API, JS-side API, IPC, shell-policy hooks, CLI. Before API/embed work. |
| 12 | [02-technical/DATA-MODEL.md](docs/02-technical/DATA-MODEL.md) | DOM/style/layout/paint structures; persistent stores and ownership. Before data work. |
| 13 | [02-technical/STANDARDS.md](docs/02-technical/STANDARDS.md) | Web-standards baseline per area, conformance + compat policy. Before claiming spec support. |
| 14 | [02-technical/STANDARDS-CODE.md](docs/02-technical/STANDARDS-CODE.md) | Rust style, docs/git/testing/security coding rules, boundary rules. Every PR. |
| 15 | [03-nonfunctional/PERFORMANCE.md](docs/03-nonfunctional/PERFORMANCE.md) | RAM/CPU/size budgets, measurement protocol, engine-vs-shell accounting. Any perf/size claim or change. |
| 16 | [03-nonfunctional/SECURITY.md](docs/03-nonfunctional/SECURITY.md) | Threat model, mitigations, secure defaults, review gates. Any parser/JS/IPC/network change. |
| 17 | [03-nonfunctional/PRIVACY.md](docs/03-nonfunctional/PRIVACY.md) | Data inventory, network privacy, fingerprinting, private mode. Any data/network change. |
| 18 | [03-nonfunctional/ACCESSIBILITY.md](docs/03-nonfunctional/ACCESSIBILITY.md) | WCAG target, keyboard/visual/screen-reader/i18n rules. Any UI or content-tree change. |
| 19 | [03-nonfunctional/RISK-REGISTER.md](docs/03-nonfunctional/RISK-REGISTER.md) | Known risks R1–R14 + mitigations. When planning or estimating. |
| 20 | [03-nonfunctional/LEGAL.md](docs/03-nonfunctional/LEGAL.md) | Licensing, dependency policy, trademarks, contributor terms. Before adding deps/content/releases. |
| 21 | [04-quality/TEST-STRATEGY.md](docs/04-quality/TEST-STRATEGY.md) | Test layers, gates, corpus/fuzz/WPT rules. Before writing tests. |
| 22 | [04-quality/QA-PLAN.md](docs/04-quality/QA-PLAN.md) | Entry/exit criteria, defect process, compat matrix. Before phase/release gates. |
| 23 | [05-delivery/CI-CD.md](docs/05-delivery/CI-CD.md) | GitHub Actions pipeline stages, nightly, release pipeline. Before CI/release changes. |
| 24 | [05-delivery/RELEASE.md](docs/05-delivery/RELEASE.md) | Versioning (engine∥browser tracks), release process, channels. Before tagging. |
| 25 | [05-delivery/PACKAGING.md](docs/05-delivery/PACKAGING.md) | Artifacts, formats, install layout, verification. Before packaging work. |
| 26 | [06-developer/BUILD.md](docs/06-developer/BUILD.md) | Prerequisites, workspace map, build/test commands, flags, troubleshooting. Before building. |
| 27 | [06-developer/CONTRIBUTING.md](docs/06-developer/CONTRIBUTING.md) | Setup, boundary rule, PR template, testing requirements. Before opening a PR. |
| 28 | [06-developer/API-MANUAL.md](docs/06-developer/API-MANUAL.md) | Embedder-facing engine manual. When writing/using the engine API as a consumer. |
| 29 | [06-developer/USER-MANUAL.md](docs/06-developer/USER-MANUAL.md) | End-user manual for the browser app. When changing user-visible behaviour. |
| 30 | [06-developer/GLOSSARY.md](docs/06-developer/GLOSSARY.md) | Term definitions (engine, shell, surface, WPT…). When a term is unclear. |
| 31 | [CHANGELOG.md](CHANGELOG.md) | Record of changes. Update with every user-visible/engine-visible change. |
| 32 | [ADR-001](docs/02-technical/adr/ADR-001-pure-rust-softbuffer.md) | Pure Rust + softbuffer, no Chromium/wgpu in MVP. |
| 33 | [ADR-002](docs/02-technical/adr/ADR-002-single-process-sandbox.md) | Single-process first; capability sandbox; isolation at P4 gate. |
| 34 | [ADR-003](docs/02-technical/adr/ADR-003-workspace-crates.md) | Cargo workspace of small crates; downward-only deps. |
| 35 | [ADR-004](docs/02-technical/adr/ADR-004-js-engine.md) | JS via Boa behind a trait; custom VM deferred. |
| 36 | [ADR-005](docs/02-technical/adr/ADR-005-engine-browser-independence.md) | Engine completely independent from the browser shell. |
| 37 | [ADR-006](docs/02-technical/adr/ADR-006-mobile-first-platform-order.md) | Mobile-first platform order: Android → iOS → desktop; Z4 un-deferred as M1–M3. |
| 38 | [ADR-008](docs/02-technical/adr/ADR-008-net-client.md) | HTTP client: ureq + rustls behind feather-net (verify-always, manual redirects, RFC 6265 jar). |
| 39 | [ADR-013](docs/02-technical/adr/ADR-013-rich-media-protocols.md) | Proposed rich media/protocol deps (GIF, WebP, SVG, Brotli, H2, shaping). |
| 40 | [ADR-014](docs/02-technical/adr/ADR-014-defer-ios-android-only.md) | **Android-only for now:** iOS removed and deferred (do not add iOS code/CI without a new ADR). |

| 36b | [SECURITY.md](SECURITY.md) | Vulnerability reporting channel (root policy; interim GitHub advisory). |
| 36c | [WPT-STATUS.md](WPT-STATUS.md) | WPT pass-rate status (generated by H2 nightly, CI-CD §2; stub until P1). |
| 36d | [LICENSE-MIT](LICENSE-MIT) / [LICENSE-APACHE](LICENSE-APACHE) | Dual license texts (ship in every artifact, PACKAGING §2). |

New document added? Add its row to this table in the same PR — an unlisted
doc does not exist for §0 purposes.

## 9. Pre-flight checklist (before starting a task)

- [ ] Read this file + the core set; ticked off §8 rows for this task's area.
- [ ] Feature ID(s) located in FEATURE-LIST.md, FUNCTIONAL-SPEC.md,
      TEST-RECORDS.md; status set to IN_PROGRESS if starting implementation.
- [ ] Correct deliverable confirmed (`engine/` vs `browser/`) and boundary
      impact stated; ADR needed? Written first if yes.
- [ ] Acceptance criteria + test plan known (which layer/case proves PASS).
- [ ] Phase gate checked: does ROADMAP.md allow this work now?
- [ ] **No local build/check/test planned** — `cargo fmt` local only;
      everything else via GitHub Actions (AGENTS.md §2.2).

## 10. When in doubt

1. The linked doc wins. 2. The more specific doc wins (ENGINE-BOUNDARY over
ARCHITECTURE over PRD). 3. Still unclear ⇒ stop and ask the user/maintainer,
citing the conflicting sections — never guess a load-bearing rule (§2).
4. Decision made anyway ⇒ ADR + doc update in the same PR, and a
TEST-RECORDS.md log entry so the deviation is findable later.
