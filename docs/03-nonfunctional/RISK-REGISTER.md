# Risk Register — Feather

| ID | Risk | Likelihood | Impact | Mitigation / Trigger |
|---|---|---|---|---|
| R1 | Web-compat long tail: real sites break (CSS/JS quirks) | High | High | WPT tracking, corpus of real pages, graceful degradation, honest capability docs; never claim Chrome parity |
| R2 | Scope explosion ("build Chrome in Rust") → burnout/abandon | High | High | Phase gates + exit criteria (Roadmap); non-goals list; ship P0 static viewer early |
| R3 | Security flaw in custom engine/parsers exploited | Medium | Critical | forbid(unsafe), fuzzing, capability sandbox, honest single-process disclosure (ADR-002), P4 isolation decision gate |
| R4 | Text shaping/i18n complexity (bidi, complex scripts) stalls P0 | Medium | Medium | MVP = LTR Latin only; shaping crate evaluation at P4; script coverage documented |
| R5 | Boa limitations block JS-heavy pages | Medium | Medium | Trait abstraction (ADR-004); exit-review trigger to evaluate alternatives; static-mode value unaffected |
| R6 | Performance goal missed (layout too slow / RAM bloat) | Medium | High | Budgets + CI size checks + bench harness from P0; measure-first rule; damage rects/incremental layout roadmap |
| R7 | Dependency rot (winit/fontdue/rustls breaking changes, abandonment) | Medium | Medium | Minimal dep set, pinned lockfile, own-thin-wrapper traits (Surface/fonts) to swap implementations |
| R8 | Upstream spec churn (WHATWG evolves) | Low | Low | Standards matrix reviewed quarterly; WPT runner catches drift |
| R9 | Legal: spec text/license contamination | Low | Medium | Implement specs (facts) not copy spec prose/code; permissive deps only; LICENSE doc (see Legal) |
| R10 | Bus factor = 1 (solo project) | High | Medium | Docs-first (this repo!), ADRs, contributing guide, small crates others can adopt |
| R11 | Font/rendering differences make screenshots flaky in CI | Medium | Low | Bundled test font in CI; tolerance thresholds; headless deterministic mode |
| R12 | "3 MB" claim becomes inaccurate as features land | Medium | Medium | Budgets table by mode/phase; update Performance doc with every phase; never quote static number for full browser |
| R13 | Engine↔browser coupling creep: shell reaches into engine internals (or vice versa), destroying reusability | Medium | High | ENGINE-BOUNDARY + ADR-005 as normative gate; CI boundary check + standalone-engine build; API extensions via ADR only (§6 enforcement) |
| R14 | Engine public API missing a hook the shell needs, tempting a boundary violation under deadline pressure | Medium | Medium | §4 hook table reviewed at each phase exit; missing capability → proper API extension PR, never a shortcut; examples/ proves API completeness |

Review cadence: at each phase exit + quarterly. Owner: maintainer.
