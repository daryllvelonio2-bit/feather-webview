# TEST-RECORDS.md — Feather feature test ledger

Single source of truth for "is this feature tested and passing?".
Maintained per **AGENTS.md §5** — read AGENTS.md first; the rules there are
binding for this file. Strategy/gates behind these records:
[TEST-STRATEGY.md](docs/04-quality/TEST-STRATEGY.md) ·
[QA-PLAN.md](docs/04-quality/QA-PLAN.md) ·
[FUNCTIONAL-SPEC.md](docs/01-product/FUNCTIONAL-SPEC.md) ·
[FEATURE-LIST.md](docs/01-product/FEATURE-LIST.md).

**Golden rule: every feature is structurally recorded here and stays here
until it passes.** A row is never deleted. A feature leaves the ledger only
by reaching `PASS` (with evidence) or `WAIVED` (ADR link) — failing,
blocked, and deferred features remain visible rows until then.

## How to read / update this file

- **Status values:** `NOT_STARTED` · `IN_PROGRESS` · `FAIL` · `BLOCKED` ·
  `PASS` · `WAIVED` (ADR required) · `DEFERRED` (deferred/won't-fix per
  FEATURE-LIST.md — still tracked, never silently dropped).
- **Columns:** `ID` (feature + its FR criteria) · `Feature` · `Pri/Phase`
  (from FEATURE-LIST.md) · `Criteria` (FUNCTIONAL-SPEC.md IDs, or "TBD —
  write criteria before PASS is possible") · `Test type` (TEST-STRATEGY.md
  layer) · `Status` · `Evidence` (index into the Evidence Log, §E) ·
  `Notes`.
- **Starting work:** set `IN_PROGRESS`. **Failing/blocked:** set
  `FAIL`/`BLOCKED` and log why — the record stays until it passes.
  **Passing:** append an Evidence Log entry (§E), then set `PASS` and the
  evidence index, in the same PR/commit.
- `PASS` requires evidence: date, commit, exact command or CI run, and the
  observed result (plus screenshot/bench numbers where relevant).
  No evidence ⇒ no PASS. `WAIVED` requires an ADR ID in Notes.
- Update the Dashboard (§D) counts whenever any status changes — in the
  same commit as the status change.
- One row per feature ID from FEATURE-LIST.md (A1…H4, M1–M3), plus
  cross-cutting rows (X1…X7) for FR-E0/FR-F1…4, budgets, and gates that
  have no single feature ID. A new feature gets its row before/with its
  first PR.
- **Deferred tracks (Z1…Z7, §Z below):** every explicitly-deferred topic
  from the finish-line list has a permanent `DEFERRED` row. A Z-row flips
  only via ADR (then NEW A–H/M rows are created and the Z-row is WAIVED
  with the ADR ID) — never by silently starting implementation. Z4 flipped
  to `WAIVED` by ADR-006 (mobile-first) and is scheduled as M1–M3 (§I).

## Dashboard

Last updated: 2026-12-25 (lane 12 `feat/lane12-speedup` rebased by merge onto origin/main 2b292e0 (#61 paint-perf + #58 C3-perf merged; conflicts unioned in nightly.yml/CHANGELOG/benches/Cargo.toml — both benches kept) — D5 find-speedup renumbered E-033→E-034 after main C3-perf E-033; in-place ASCII-fold scan + cursor snapshot drop (`find`/`find_step` no longer clone matches), FR-D3/FR-X2 lossless; D5 stays IN_PROGRESS only — no PASS claimed, no status flip; dashboard vs 74 rows: NOT_STARTED 17 · IN_PROGRESS 29 · PASS 19 · WAIVED 1 · DEFERRED 8. CI pending at writing. Prior: (lane 12 `feat/lane12-speedup` off origin/main 9bf6caa (#59 G5 i18n merged) — D5 find-speedup E-033 on top of E-032; in-place ASCII-fold scan + cursor snapshot drop (`find`/`find_step` no longer clone matches), FR-D3/FR-X2 lossless; D5 stays IN_PROGRESS only — no PASS claimed, no status flip; dashboard vs 74 rows: NOT_STARTED 17 · IN_PROGRESS 29 · PASS 19 · WAIVED 1 · DEFERRED 8. CI pending at writing. Prior: (lane 7 `feat/p3-lane7-d5-findcursor` rebased onto origin/main 953d516 (#49 E2 IPC merged) — D5 find-cursor E-032 kept on top of E2 E-030; `run_event_loop_turn` union: D5 bridge+adopt + E2 IPC drain/deliver two-turn; D5 stays IN_PROGRESS only — no PASS claimed, no status flip; dashboard vs 74 rows: NOT_STARTED 17 · IN_PROGRESS 29 · PASS 19 · WAIVED 1 · DEFERRED 8. CI pending at writing. Prior: (pace D5 c7ad7d4 on 736bc7a)
Prior-on-main: Last updated: 2026-12-25 (PR #49 feat/p3-nextleg17-e2-ipc rebased onto origin/main 736bc7a (#56 G4 float/clear + #44 E3/H3 console merged; conflicts unioned in DomBridge/install_dom/run_event_loop_turn (E2 IPC + E3 console), dashboard, E2/E3 rows, and TEST-RECORDS E-030/E-029) — E2 IN_PROGRESS only, no PASS flipped; dashboard recomputed vs 74 rows on 736bc7a (NOT_STARTED 18 · IN_PROGRESS 28 before this leg, E2 NOT_STARTED there): NOT_STARTED 17 · IN_PROGRESS 29 · PASS 19 · WAIVED 1 · DEFERRED 8. CI pending at writing. Prior: 2026-12-25 (PR #49 feat/p3-nextleg17-e2-ipc rebased onto origin/main 67506db (#53 C3 revalidation + #54 G4 inset/border + #50 A9/#52 G4/#48 G3-contrast/#45 D4/#47 D7; clean auto-merge, no conflicts) — E-030 E2 IPC engine+shell leg kept on top of main C3-revalidation/B7/G3/D4/D7/high-contrast/G4-inset-border/A9 (builder union incl. contrast_preference + --proxy/--print-pdf/--focus-order/--text-scale/--contrast/--no-cache/--profile + --history/--bookmarks/--bookmark/--ipc flags; api_freeze union kept); E2 IN_PROGRESS only, no PASS flipped; dashboard recomputed vs 74 rows: NOT_STARTED 19 · IN_PROGRESS 27 · PASS 19 · WAIVED 1 · DEFERRED 8. CI pending at writing. Prior: PR #49 feat/p3-nextleg17-e2-ipc merged onto origin/main f9b2701 (#50 A9/#52 G4/#48 G3-contrast/#45 D4/#47 D7) — E-030 E2 IPC engine+shell leg kept on top of main C3/B7/G3/D4/D7/high-contrast/G4/A9 (builder union incl. contrast_preference + --proxy/--print-pdf/--focus-order/--text-scale/--contrast/--no-cache/--profile + --history/--bookmarks/--bookmark/--ipc flags); E2 IN_PROGRESS only, no PASS flipped; dashboard recomputed vs 74 rows: NOT_STARTED 19 · IN_PROGRESS 27 · PASS 19 · WAIVED 1 · DEFERRED 8. CI pending at writing. Prior: PR #48 feat/p3-nextleg16-highcontrast rebased onto origin/main a200c8b (#47 D7 settings merged) — G3 high-contrast `prefers-contrast` follow-up kept on top of D7 + C3 E-028; builder union 22 fields (21 on origin/main + `contrast_preference`); api_freeze pins updated twenty-one→twenty-two, G3 stays IN_PROGRESS only — no PASS claimed, no status flip; dashboard recomputed vs 74 rows: NOT_STARTED 20 · IN_PROGRESS 26 · PASS 19 · WAIVED 1 · DEFERRED 8 (unchanged — G3 already IN_PROGRESS via E-026; D7 row NOT_STARTED on origin/main a200c8b untouched by this leg). CI pending at writing. Prior: (feat/p3-nextleg17-e2-ipc off origin/main a200c8b (#47 D7 merged) — E-030 E2 IPC engine+shell leg, CI pending at writing; E2 NOT_STARTED→IN_PROGRESS only, no PASS flipped; dashboard recomputed vs 74 rows: NOT_STARTED 19 · IN_PROGRESS 27 · PASS 19 · WAIVED 1 · DEFERRED 8). Prior: Last updated: 2026-12-25 (feat/p3-nextleg9-b7-webapis merged onto origin/main 1f19d88 — E-027 B7 Web Storage engine+shell leg renumbered after E-026 G3, CI pending at writing; B7 NOT_STARTED→IN_PROGRESS only, no PASS flipped; dashboard recomputed vs 74 rows: NOT_STARTED 21 · IN_PROGRESS 25 · PASS 19 · WAIVED 1 · DEFERRED 8; E-022 F4, E-023 A13, E-024 F5, E-025 merged legs, E-026 G3 kept). Prior: feat/p3-nextleg11-g3-textscale off origin/main 13ca0a3 — E-026 G3 text-scaling engine+shell leg, CI pending at writing; G3 NOT_STARTED→IN_PROGRESS only, no PASS flipped; dashboard recomputed vs 74 rows: NOT_STARTED 22 · IN_PROGRESS 24 · PASS 19 · WAIVED 1 · DEFERRED 8. Prior: PR #33 F5 rebased onto origin/main d4a5f15 + A13 #35 merged — F5 kept, F5 IN_PROGRESS only, no PASS claimed; follow-up CI pending. Prior: PR #32 F4 rebased onto origin/main 2c4d105 — merged #29 records tick E-020/E-021, F4 evidence renumbered E-020→E-022; F4 IN_PROGRESS only, no PASS claimed; follow-up CI pending; A13 dark-mode leg rebased onto d4a5f15 keeping F4 E-022 + A13 E-023, A13 IN_PROGRESS only, no PASS claimed. Prior: docs/evidence-m1-tick rebased onto origin/main 824253e — E-020 M1 emulator install+launch smoke (PR #12 merged c036e9f; runs 51707037132/51709138450) plus merged legs recorded factually: PR #25 F3 cookies (1d0d51e), PR #26 D5 find (210aae2), PR #27 X3 RSS gate (ba3f2ff), PR #28 D6 zoom (824253e, PR CI 10/10; merged-main push 51755930419 still in_progress at audit — not cited green), PR #30 M2 Update button (1f37993; E-019), PR #31 CI parallel/cache (20dad94). NO row flipped to PASS: M1 stays IN_PROGRESS (FR-M1 1x/2x/3x corpus, IME tap, pause/resume, data-dir, emulator budgets unevidenced), X3 stays IN_PROGRESS (no quiet-machine protocol numbers), F3 stays IN_PROGRESS (per-site UI/prompts/private-jar/persistence/manual QA open), D5 NOT_STARTED→IN_PROGRESS only (engine leg; FR-D3 find bar/highlight/next-prev + shell E2E open), D6 NOT_STARTED→IN_PROGRESS only (engine zoom leg; FR-D5 fullscreen/new-window + shell E2E/manual + ≤16 ms frame budget open), A10/A11/M3 stay IN_PROGRESS (ADR-010/011/012 PROPOSED). Dashboard recomputed vs all 74 rows on 824253e + this tick: NOT_STARTED 26 · IN_PROGRESS 20 · PASS 19 · WAIVED 1 · DEFERRED 8. Prior: feat/p3-nextleg10-c3-cache rebased onto origin/main edf747e — C3 E-028 renumber (after E-026 G3, E-027 B7) + merged #36/#39/#41/#43 union (21 builder fields); C3 IN_PROGRESS only, no PASS; dashboard recomputed vs 74 rows: NOT_STARTED 20 · IN_PROGRESS 26 · PASS 19 · WAIVED 1 · DEFERRED 8 (C3 NOT_STARTED→IN_PROGRESS on top of origin/main 21/25).

Prior-D5-head: Last updated: 2026-12-25 (lane 7 `feat/p3-lane7-d5-findcursor` rebased onto origin/main 736bc7a (#56 G4 float/clear + #44 E3 console merged) — D5 find-cursor E-029 renumbered to E-032 after E3/H3 E-029, G4-float E-031; `find()`/`find_step()`/`find_current()`/`clear_find()` + `FindResults` kept on top of E3 console + all main code/flags/api_freeze; D5 stays IN_PROGRESS only — no PASS claimed, no status flip; dashboard recomputed vs 74 rows: NOT_STARTED 18 · IN_PROGRESS 28 · PASS 19 · WAIVED 1 · DEFERRED 8 (E3+H3 IN_PROGRESS via #44, D5 already IN_PROGRESS). CI pending at writing. Prior: PR #48 feat/p3-nextleg16-highcontrast rebased onto origin/main a200c8b (#47 D7 settings merged) — G3 high-contrast `prefers-contrast` follow-up kept on top of D7 + C3 E-028; builder union 22 fields (21 on origin/main + `contrast_preference`); api_freeze pins updated twenty-one→twenty-two, G3 stays IN_PROGRESS only — no PASS claimed, no status flip; dashboard recomputed vs 74 rows: NOT_STARTED 20 · IN_PROGRESS 26 · PASS 19 · WAIVED 1 · DEFERRED 8 (unchanged — G3 already IN_PROGRESS via E-026; D7 row NOT_STARTED on origin/main a200c8b untouched by this leg). CI pending at writing. Prior: feat/p3-nextleg9-b7-webapis merged onto origin/main 1f19d88 — E-027 B7 Web Storage engine+shell leg renumbered after E-026 G3, CI pending at writing; B7 NOT_STARTED→IN_PROGRESS only, no PASS flipped; dashboard recomputed vs 74 rows: NOT_STARTED 21 · IN_PROGRESS 25 · PASS 19 · WAIVED 1 · DEFERRED 8; E-022 F4, E-023 A13, E-024 F5, E-025 merged legs, E-026 G3 kept. Prior: feat/p3-nextleg11-g3-textscale off origin/main 13ca0a3 — E-026 G3 text-scaling engine+shell leg, CI pending at writing; G3 NOT_STARTED→IN_PROGRESS only, no PASS flipped; dashboard recomputed vs 74 rows: NOT_STARTED 22 · IN_PROGRESS 24 · PASS 19 · WAIVED 1 · DEFERRED 8. Prior: PR #33 F5 rebased onto origin/main d4a5f15 + A13 #35 merged — F5 kept, F5 IN_PROGRESS only, no PASS claimed; follow-up CI pending. Prior: PR #32 F4 rebased onto origin/main 2c4d105 — merged #29 records tick E-020/E-021, F4 evidence renumbered E-020→E-022; F4 IN_PROGRESS only, no PASS claimed; follow-up CI pending; A13 dark-mode leg rebased onto d4a5f15 keeping F4 E-022 + A13 E-023, A13 IN_PROGRESS only, no PASS claimed. Prior: docs/evidence-m1-tick rebased onto origin/main 824253e — E-020 M1 emulator install+launch smoke (PR #12 merged c036e9f; runs 51707037132/51709138450) plus merged legs recorded factually: PR #25 F3 cookies (1d0d51e), PR #26 D5 find (210aae2), PR #27 X3 RSS gate (ba3f2ff), PR #28 D6 zoom (824253e, PR CI 10/10; merged-main push 51755930419 still in_progress at audit — not cited green), PR #30 M2 Update button (1f37993; E-019), PR #31 CI parallel/cache (20dad94). NO row flipped to PASS: M1 stays IN_PROGRESS (FR-M1 1x/2x/3x corpus, IME tap, pause/resume, data-dir, emulator budgets unevidenced), X3 stays IN_PROGRESS (no quiet-machine protocol numbers), F3 stays IN_PROGRESS (per-site UI/prompts/private-jar/persistence/manual QA open), D5 NOT_STARTED→IN_PROGRESS only (engine leg; FR-D3 find bar/highlight/next-prev + shell E2E open), D6 NOT_STARTED→IN_PROGRESS only (engine zoom leg; FR-D5 fullscreen/new-window + shell E2E/manual + ≤16 ms frame budget open), A10/A11/M3 stay IN_PROGRESS (ADR-010/011/012 PROPOSED). Dashboard recomputed vs all 74 rows on 824253e + this tick: NOT_STARTED 26 · IN_PROGRESS 20 · PASS 19 · WAIVED 1 · DEFERRED 8. Prior: feat/p3-nextleg10-c3-cache rebased onto origin/main edf747e — C3 E-028 renumber (after E-026 G3, E-027 B7) + merged #36/#39/#41/#43 union (21 builder fields); C3 IN_PROGRESS only, no PASS; dashboard recomputed vs 74 rows: NOT_STARTED 20 · IN_PROGRESS 26 · PASS 19 · WAIVED 1 · DEFERRED 8 (C3 NOT_STARTED→IN_PROGRESS on top of origin/main 21/25).
Prior: (PR #44 feat/p3-nextleg12-e3-console rebased onto origin/main aaac7a1 (#45 D4 history/bookmarks + #48 G3 high-contrast merged) — E-029 E3/H3 console-capture leg kept on top of D4 + G3; E3 + H3 NOT_STARTED→IN_PROGRESS only, no PASS flipped; dashboard recomputed vs 74 rows on aaac7a1 (NOT_STARTED 20 · IN_PROGRESS 26 before this leg): NOT_STARTED 18 · IN_PROGRESS 28 · PASS 19 · WAIVED 1 · DEFERRED 8. CI pending at writing (prior run 51798692700 SUCCESS pre-rebase, not cited for rebased head). Prior: (PR #48 feat/p3-nextleg16-highcontrast rebased onto origin/main a200c8b (#47 D7 settings merged) — G3 high-contrast `prefers-contrast` follow-up kept on top of D7 + C3 E-028; builder union 22 fields (21 on origin/main + `contrast_preference`); api_freeze pins updated twenty-one→twenty-two, G3 stays IN_PROGRESS only — no PASS claimed, no status flip; dashboard recomputed vs 74 rows: NOT_STARTED 20 · IN_PROGRESS 26 · PASS 19 · WAIVED 1 · DEFERRED 8 (unchanged — G3 already IN_PROGRESS via E-026; D7 row NOT_STARTED on origin/main a200c8b untouched by this leg). CI pending at writing. Prior: feat/p3-nextleg9-b7-webapis merged onto origin/main 1f19d88 — E-027 B7 Web Storage engine+shell leg renumbered after E-026 G3, CI pending at writing; B7 NOT_STARTED→IN_PROGRESS only, no PASS flipped; dashboard recomputed vs 74 rows: NOT_STARTED 21 · IN_PROGRESS 25 · PASS 19 · WAIVED 1 · DEFERRED 8; E-022 F4, E-023 A13, E-024 F5, E-025 merged legs, E-026 G3 kept. Prior: feat/p3-nextleg11-g3-textscale off origin/main 13ca0a3 — E-026 G3 text-scaling engine+shell leg, CI pending at writing; G3 NOT_STARTED→IN_PROGRESS only, no PASS flipped; dashboard recomputed vs 74 rows: NOT_STARTED 22 · IN_PROGRESS 24 · PASS 19 · WAIVED 1 · DEFERRED 8. Prior: PR #33 F5 rebased onto origin/main d4a5f15 + A13 #35 merged — F5 kept, F5 IN_PROGRESS only, no PASS claimed; follow-up CI pending. Prior: PR #32 F4 rebased onto origin/main 2c4d105 — merged #29 records tick E-020/E-021, F4 evidence renumbered E-020→E-022; F4 IN_PROGRESS only, no PASS claimed; follow-up CI pending; A13 dark-mode leg rebased onto d4a5f15 keeping F4 E-022 + A13 E-023, A13 IN_PROGRESS only, no PASS claimed. Prior: docs/evidence-m1-tick rebased onto origin/main 824253e — E-020 M1 emulator install+launch smoke (PR #12 merged c036e9f; runs 51707037132/51709138450) plus merged legs recorded factually: PR #25 F3 cookies (1d0d51e), PR #26 D5 find (210aae2), PR #27 X3 RSS gate (ba3f2ff), PR #28 D6 zoom (824253e, PR CI 10/10; merged-main push 51755930419 still in_progress at audit — not cited green), PR #30 M2 Update button (1f37993; E-019), PR #31 CI parallel/cache (20dad94). NO row flipped to PASS: M1 stays IN_PROGRESS (FR-M1 1x/2x/3x corpus, IME tap, pause/resume, data-dir, emulator budgets unevidenced), X3 stays IN_PROGRESS (no quiet-machine protocol numbers), F3 stays IN_PROGRESS (per-site UI/prompts/private-jar/persistence/manual QA open), D5 NOT_STARTED→IN_PROGRESS only (engine leg; FR-D3 find bar/highlight/next-prev + shell E2E open), D6 NOT_STARTED→IN_PROGRESS only (engine zoom leg; FR-D5 fullscreen/new-window + shell E2E/manual + ≤16 ms frame budget open), A10/A11/M3 stay IN_PROGRESS (ADR-010/011/012 PROPOSED). Dashboard recomputed vs all 74 rows on 824253e + this tick: NOT_STARTED 26 · IN_PROGRESS 20 · PASS 19 · WAIVED 1 · DEFERRED 8. Prior: feat/p3-nextleg10-c3-cache rebased onto origin/main edf747e — C3 E-028 renumber (after E-026 G3, E-027 B7) + merged #36/#39/#41/#43 union (21 builder fields); C3 IN_PROGRESS only, no PASS; dashboard recomputed vs 74 rows: NOT_STARTED 20 · IN_PROGRESS 26 · PASS 19 · WAIVED 1 · DEFERRED 8 (C3 NOT_STARTED→IN_PROGRESS on top of origin/main 21/25). Prior: (feat/p3-nextleg12-e3-console rebased onto origin/main 524737a (#42 C3 cache) — E-029 E3/H3 console-capture leg renumbered E-026→E-029 after E-026 G3 + E-027 B7 + E-028 C3, CI pending at writing; E3 + H3 NOT_STARTED→IN_PROGRESS only, no PASS flipped; dashboard recomputed vs 74 rows: NOT_STARTED 18 · IN_PROGRESS 28 · PASS 19 · WAIVED 1 · DEFERRED 8; kept E-022 F4, E-023 A13, E-024 F5, E-025 merged legs, E-026 G3, E-027 B7, E-028 C3) Prior: feat/p3-nextleg11-g3-textscale off origin/main 13ca0a3 — E-026 G3 text-scaling engine+shell leg, CI pending at writing; G3 NOT_STARTED→IN_PROGRESS only, no PASS flipped; dashboard recomputed vs 74 rows: NOT_STARTED 22 · IN_PROGRESS 24 · PASS 19 · WAIVED 1 · DEFERRED 8. Prior: PR #33 F5 rebased onto origin/main d4a5f15 + A13 #35 merged — F5 kept, F5 IN_PROGRESS only, no PASS claimed; follow-up CI pending. Prior: PR #32 F4 rebased onto origin/main 2c4d105 — merged #29 records tick E-020/E-021, F4 evidence renumbered E-020→E-022; F4 IN_PROGRESS only, no PASS claimed; follow-up CI pending; A13 dark-mode leg rebased onto d4a5f15 keeping F4 E-022 + A13 E-023, A13 IN_PROGRESS only, no PASS claimed. Prior: docs/evidence-m1-tick rebased onto origin/main 824253e — E-020 M1 emulator install+launch smoke (PR #12 merged c036e9f; runs 51707037132/51709138450) plus merged legs recorded factually: PR #25 F3 cookies (1d0d51e), PR #26 D5 find (210aae2), PR #27 X3 RSS gate (ba3f2ff), PR #28 D6 zoom (824253e, PR CI 10/10; merged-main push 51755930419 still in_progress at audit — not cited green), PR #30 M2 Update button (1f37993; E-019), PR #31 CI parallel/cache (20dad94). NO row flipped to PASS: M1 stays IN_PROGRESS (FR-M1 1x/2x/3x corpus, IME tap, pause/resume, data-dir, emulator budgets unevidenced), X3 stays IN_PROGRESS (no quiet-machine protocol numbers), F3 stays IN_PROGRESS (per-site UI/prompts/private-jar/persistence/manual QA open), D5 NOT_STARTED→IN_PROGRESS only (engine leg; FR-D3 find bar/highlight/next-prev + shell E2E open), D6 NOT_STARTED→IN_PROGRESS only (engine zoom leg; FR-D5 fullscreen/new-window + shell E2E/manual + ≤16 ms frame budget open), A10/A11/M3 stay IN_PROGRESS (ADR-010/011/012 PROPOSED). Dashboard recomputed vs all 74 rows on 824253e + this tick: NOT_STARTED 26 · IN_PROGRESS 20 · PASS 19 · WAIVED 1 · DEFERRED 8. Prior: feat/p3-nextleg10-c3-cache rebased onto origin/main edf747e — C3 E-028 renumber (after E-026 G3, E-027 B7) + merged #36/#39/#41/#43 union (21 builder fields); C3 IN_PROGRESS only, no PASS; dashboard recomputed vs 74 rows: NOT_STARTED 20 · IN_PROGRESS 26 · PASS 19 · WAIVED 1 · DEFERRED 8 (C3 NOT_STARTED→IN_PROGRESS on top of origin/main 21/25).

| Status | Count |
|---|---|
| NOT_STARTED | 16 |
| IN_PROGRESS | 30 |
| FAIL | 0 |
| BLOCKED | 0 |
| PASS | 19 |
| WAIVED | 1 |
| DEFERRED | 8 |
| **Total tracked** | **74** |

Phase cut (rows by primary phase; cross-cutting X-rows counted separately):
P0: 13 · P1: 10 · P2: 9 · P3: 15 · P4: 8 · P5: 3 · cross-cutting (X): 7 ·
DEFERRED (no phase): 8 · WAIVED (no phase): 1. Total = 74 (58 active
feature rows + 7 X-rows + 8 deferred rows (D9, D10 + Z1–Z3, Z5–Z7) + 1
WAIVED row (Z4, ADR-006); feature rows total 60 = A1–H4 + M1–M3 in
FEATURE-LIST.md). Deferred D9 is P5+ in FEATURE-LIST; counting it moves one
row P5: 2 → 3, and D10 is phaseless — so the all-rows primary recount is
P0:13 · P1:10 · P2:9 · P3:15 · P4:8 · P5:4 · none:1.

## A. Rendering Engine (P0 unless noted)

| ID | Feature | Pri/Phase | Criteria | Test type | Status | Evidence | Notes |
|---|---|---|---|---|---|---|---|
| A1 | HTML tokenizer + tree construction (WHATWG) | M/P0 | FR-A1 | WPT `html/` subset + unit + fuzz (no-panic) | PASS | E-003, E-036 | feather-html WHATWG tokenizer + tree builder (insertion modes, void, rawtext/RCDATA, char refs) merged via PR #2; full CI green run 51578986070; lane-31 perf follow-up (E-036): allocation-free `decode_reference` (char return + one-pass digit fold + stack-buffer named probe), byte-identical — row stays PASS, no status change |
| A2 | DOM (elements, text, attributes, events) | M/P0 | FR-A2* | unit + integration | PASS | E-003 | feather-dom arena (Document/Element/Text/Comment/Doctype, attrs, textContent, capture/target/bubble events, dump) merged via PR #2; full CI green run 51578986070 |
| A3 | CSS parser, cascade, specificity, inheritance | M/P0 | FR-A2 | unit + WPT css subset + corpus | PASS | E-004 | feather-css parser/selectors/cascade/inheritance + UA sheet merged via PR #3; full CI green run 51582978781 |
| A4 | Layout: block, inline, flexbox (grid later) | M/P0 | FR-A3, FR-A4 | screenshot corpus + layout unit | PASS | E-006 | feather-layout block/inline + row/column flex, wrap, justify-content, align-items/self, grow/shrink/basis, text-align; corpus flex.html + layout tests; CI green 51593979088 (grid/table remain later) |
| A5 | Box model, normal flow, floats basics | M/P0 | FR-A3 | screenshot corpus | PASS | E-006 | box-sizing content/border-box, borders in box model, margin collapsing, floats left/right + clear + line shortening, relative offsets; corpus box-floats.html; CI green 51593979088 |
| A6 | Text shaping/bidi (complex scripts), line breaking | S/P0/P4 | FR-A5 (partial) | unit (simple LTR) → corpus (bidi) P4 | PASS | E-007 | P0-LTR leg PASS: fontdue metrics + cached glyph masks from bundled Open Sans fallback (Apache-2.0), real glyph rasterization, line breaking; bidi/complex shaping remains P4 (R4) |
| A7 | Images (PNG/JPEG/GIF/WebP/SVG), `<img>` sizing | S/P0 | FR-A6 | corpus + unit (decode) | PASS | E-008 | P0 leg PASS: png 0.17 + jpeg-decoder 0.3 RGBA8 decode (16M pixel cap), PaintOp::Image nearest blit with alpha/opacity, inline-block `<img>` layout, data-URI PNG/JPEG decode + intrinsic/attr/CSS sizing; GIF/WebP/SVG later per STANDARDS |
| A8 | Painting: backgrounds, borders, shadows, opacity | M/P0 | FR-A3, FR-A7 | screenshot corpus | PASS | E-006 | feather-paint paint list + rasterizer: fills, per-side borders, outer box-shadow with blur, opacity propagation, visibility; corpus paint.html; CI green 51593979088 |
| A9 | Transforms, animations/transitions | C/P4 | FR-A9 | corpus + unit (parse/sample) | IN_PROGRESS | E-015, E-025 | P4 leg: transform (translate/scale/rotate/skew/matrix %-of-box + origin) → paint affine (bounds translation; full affine raster later), transition/animation sampling w/ cubic-bezier, reduced-motion → base styles; @keyframes/font-size% anim transform caveat in FUNCTIONAL-SPEC. PR #34 (cafba13) MERGED — scale/rotate/skew affines now rasterize by inverse sampling (PR CI 51760559073 SUCCESS); device/pixel legs + full FR-A9 corpus open — IN_PROGRESS only, no PASS (E-025) |
| A10 | Canvas 2D / WebGL | C/P5 | TBD — write before PASS | unit + corpus | IN_PROGRESS | E-015 | P5 prep: research gate (W-0310) → ADR-010 PROPOSED waive for v1.0 (no criteria/code/corpus today); WAIVED only on ADR merge; unknown-element no-panic locked by api_freeze.rs |
| A11 | Video/audio (`<video>`, `<audio>`) | C/P5 | TBD — write before PASS | unit + corpus | IN_PROGRESS | E-015 | P5 prep: research gate (W-0338) → ADR-010 PROPOSED waive for v1.0 (no media decoder/control today); WAIVED only on ADR merge; unknown-element no-panic locked by api_freeze.rs |
| A12 | Print + PDF export | S/P3 | TBD — write before PASS | integration (PDF bytes) | IN_PROGRESS | E-035 | P3 PDF leg (PR #39 merged onto origin/main): deterministic single-page PDF from paint list in `feather-paint` (`render_paint_list_pdf`); lane-19 perf leg (PR #68) makes content-stream number/string emission allocation-free (`push_num`/`push_escaped_pdf_string`), byte-identical to legacy `num()` incl. `-0`→`0`. `--print-pdf` CLI (API-SPEC §4) + full criteria open — IN_PROGRESS only, no PASS (E-035) |
| A13 | Dark mode (`prefers-color-scheme`) | S/P3 | FR-A13 | corpus (both schemes) | IN_PROGRESS | E-023, E-025 | P3 engine leg: host `ColorScheme` (light default) + `@media (prefers-color-scheme:)` matching + runtime re-parse; system-scheme detection + both-schemes corpus goldens open — IN_PROGRESS only, no PASS (E-023; merged PR #35 d568bc9, PR CI 51761123706 SUCCESS — E-025) |

## B. JavaScript (P1 unless noted)

| ID | Feature | Pri/Phase | Criteria | Test type | Status | Evidence | Notes |
|---|---|---|---|---|---|---|---|
| B1 | JS engine execution (Boa behind trait) | M/P1 | FR-B1, FR-B5 (JS-disabled/noscript leg) | integration (script exec + JS-off fixture) + security (resource-exhaustion: fuel/step budget + watchdog fixtures, SECURITY §4) | NOT_STARTED | — | ADR-004; JS crash = page crash only (ROADMAP P1 exit); own-VM track Z5 |
| B2 | DOM APIs: querySelector, createElement, classList, style | M/P1 | FR-B2 | integration (DOM bindings) | NOT_STARTED | — | feather-js DomBridge subset first |
| B3 | Events: click/input/key/load, bubbling, preventDefault | M/P1 | FR-B3 | integration (dispatch) | NOT_STARTED | — | capture/target/bubble per COMPONENTS feather-dom |
| B4 | Timers (setTimeout/Interval), Promise/microtasks | S/P1 | FR-B4 | integration + perf (16 ms frame budget) | NOT_STARTED | — | event-loop task queue |
| B5 | fetch/XHR via networking layer | S/P2 | FR-C1 (via net) | integration vs local test server | NOT_STARTED | — | depends on C1/C2 |
| B6 | Modules (ESM), JSON, Intl basics | S/P1 | TBD — write before PASS | unit + integration | NOT_STARTED | — | JSON/Intl basics P1; ESM depth TBD |

| B7 | Web APIs roadmap: Storage, IndexedDB, Workers, WASM | C/P4/P5 | TBD — write before PASS (sub-leg FR-B7 Storage) | per-API unit/integration | IN_PROGRESS | E-027 | P3 storage leg (feat/p3-nextleg9-b7-webapis, PR #41 merged onto origin/main 1f19d88 incl. #43 G3 text scaling + #36 C6 proxy + #39 A12 PDF): `feather-js` `WebStorage` origin-partitioned local/session (`window.localStorage`/`sessionStorage`, WebIDL coercion, 5M-char/area + 25M total quotas throwing `QuotaExceededError`); `feather-webview` per-load seeding under page origin + `<data_dir>/storage/local.json` persistence (schema 1, corrupt→`.bak`) + host `local_storage()`/`session_storage()` views; shell `--profile=DIR` wires `data_dir`. IndexedDB/Workers/WASM, `storage` events, eviction UX, file-backed sessions open — IN_PROGRESS only, no PASS (E-027) |

## C. Networking (P2 unless noted)

| ID | Feature | Pri/Phase | Criteria | Test type | Status | Evidence | Notes |
|---|---|---|---|---|---|---|---|
| C1 | HTTP/1.1 client, redirects, cookies | M/P2 | FR-C2, FR-C3 | integration vs local test server | PASS | E-013 | `feather-net` `Loader` (ureq, manual redirects ≤20 + loop detect, RFC 6265 jar: Domain/Path/Max-Age/Expires/Secure/HttpOnly, host-only vs domain, expiry/deletion); local TcpListener fixtures (`engine/feather-net/tests/http_server.rs`, `feather-webview/tests/net_http.rs`); CI run 51657675553 green |
| C2 | HTTPS/TLS (rustls), cert errors UX | M/P2 | FR-C1 | integration (local TLS server, bad-cert fixture) | PASS | E-013 | ureq+rustls verify-always (webpki-roots, no insecure mode); cert failures map to `Error::Cert` → `CertError` event + block page in `feather-webview` (host override UX = shell P3); error-variant mapping unit-tested, live bad-cert TLS fixture remains a follow-up; CI run 51657675553 green |
| C3 | HTTP/2, caching (disk/memory), compression | S/P2/P4 | FR-C3 | integration + bench (cache) | IN_PROGRESS | E-028, E-033 | P2/P3 memory-cache leg (E-028): bounded RFC 9111 subset `HttpCache` in `feather-net` (explicit freshness only, storable 200/301/404/410, no-store/no-cache/private/Authorization/Vary:* never stored/served, Set-Cookie stripped, LRU 256 entries/16 MiB); conditional revalidation merged PR #53; speedup follow-up (E-033, lane 10): allocation-free single-pass hit path (in-place header/CC-token/vary matching, one-pass `get` compaction with incremental bytes, borrowed date parsing) + nightly cache-hit bench — behavior unchanged, bench numbers pending first nightly; HTTP/2 + disk cache remain open — IN_PROGRESS only, no PASS |
| C4 | `file://`, `data:`, `about:` URLs | M/P0/P2 | FR-C5 | integration + corpus | PASS | E-009 | P0 file leg PASS: `load_url` handles `about:blank`, `data:text/html` (plain+base64), `file://`/bare paths synchronously; relative `<img src>` resolves vs file base (64 MB cap); http(s) networking remains P2 (C1/C2) |
| C5 | Downloads manager | S/P3 | FR-D4 (+ SECURITY drive-by executable-warning leg) | shell E2E (`browser/tests/`, incl. executable-download warning fixture) | NOT_STARTED | — | shell feature; engine stream hooks only |
| C6 | Proxy support, custom UA | C/P3 | TBD — write before PASS | integration | NOT_STARTED | — | UA via builder option exists in API-SPEC |

## D. Browser Shell — `browser/` app only (P3 unless noted)

Implemented via engine public API only (ENGINE-BOUNDARY §4). Shell rows pass
on shell E2E/manual QA — never by reaching into engine internals.

| ID | Feature | Pri/Phase | Criteria | Test type | Status | Evidence | Notes |
|---|---|---|---|---|---|---|---|
| D1 | Window, back/forward/reload/stop | M/P2/P3 | FR-C4 (engine nav); `target=_blank`/popup gesture rule (SECURITY §6) | shell E2E (incl. popup-gesture fixture) | IN_PROGRESS | E-014, E-016, E-017 | P3 Android minimal leg (feat/p3-android-shell): Back button + system back via `go_back`/`can_go_back` JNI + per-tab shell URL stack (engine history reload-only FR-C4); forward/reload/stop stay later legs; emulator E2E pending. E-016/E-017 (Huawei virtual display, APK from merged-main CI 51701467840 @ aae3eb3): system Back verified (`23-after-sysback-wiki.png`); forward/reload/stop + popup-gesture fixture still open — row stays IN_PROGRESS, not PASS |
| D2 | Address bar (URL/search), suggestions | M/P3 | FR-F3 (dangerous-URL rule) | shell E2E + manual (dangerous-URL fixture) | IN_PROGRESS | E-014, E-016, E-017, E-018, E-019 | P3 Android minimal leg (feat/p3-android-shell): address bar → `load_url` JNI, host→`https://` and query→search normalization, `javascript:`/`vbscript:` blocked by default with notice (FR-F3, also screened at JNI seam); suggestions stay a later leg; emulator E2E pending. E-016/E-017 (Huawei virtual display, APK from merged-main CI 51701467840 @ aae3eb3): GO navigation verified (`05-after-go-example.png`) and `javascript:` blocked notice verified (`09-after-js-go.png`); IME-Go blocked by virtual-display keyboard routing (see E-018). E-018 (Huawei virtual display, APK from CI 51709138450 @ c036e9f): GO-button navigation re-verified (`04b`/`05`) — `04b` shows the `Exampleom/` typo page loaded via GO, `05` the corrected Example page after GO; IME-Go soft-key tap NOT verified (no soft keyboard rendered on virtual display; ENTER keyevent 66 is not a soft tap) — row stays IN_PROGRESS, not PASS (suggestions + IME-Go still open) |
| D3 | Tabs (open/close/reorder/pin/restore) | M/P3 | FR-D1 | shell E2E | IN_PROGRESS | E-014, E-016, E-017 | P3 Android minimal leg (feat/p3-android-shell): tab strip open/close/select, one engine handle per tab; reorder/pin/restore are later legs; emulator E2E pending. E-016/E-017 (Huawei virtual display, APK from merged-main CI 51701467840 @ aae3eb3): tabs open/close/select verified (`11`/`15` captures); reorder/pin/restore/duplicate still open — row stays IN_PROGRESS, not PASS |
| D4 | History, bookmarks/favorites | S/P3 | FR-D2 | shell E2E (persist across restart) | NOT_STARTED | — | shell-owned stores (DATA-MODEL §5) |
| D5 | Find-in-page | S/P3 | FR-D3 | shell E2E | IN_PROGRESS | E-021, E-032, E-034 | engine leg merged via PR #26 (210aae2, PR CI 51712999016 10/10): `WebView::find_matches`/`find_in_page` (case-insensitive, non-overlapping) + `find_in_page.rs` + desktop `--find=`; cursor leg (E-032, lane 7 rebased onto 736bc7a): `find()` selects first match returning `FindResults { matches, current }`, `find_step` wraps both ends, `find_current` revalidates vs live DOM (mutation clamps/clears), `clear_find` drops cursor, reset on load/`close` (G1-style); shell `--find-next`/`--find-prev` + `find: I of N`; speedup leg (E-034, lane 12 rebased onto 2b292e0; renumbered E-033→E-034 after main C3-perf E-033): in-place ASCII-fold scan (no per-node lowercase/tag allocations) + cursor stores only query+index (no match-snapshot clones), FR-X2 lossless; FR-D3 highlight-all painting + windowed find bar + shell E2E open — IN_PROGRESS only, no PASS (E-021, E-032, E-034) |
| D6 | Zoom, fullscreen, new window | S/P3 | FR-D5 | shell E2E + manual | IN_PROGRESS | E-021 | engine zoom leg merged via PR #28 (824253e, PR CI 10/10; main push 51755930419 in_progress at audit, not cited green): clamped `set_zoom` 25–500% + getter, CSS viewport widening, paint-list scaling, shell `--zoom`, `zoom.rs` tests; fullscreen/new-window, shell E2E + manual, ≤16 ms frame budget open — IN_PROGRESS only, no PASS (E-021) |
| D7 | Settings, profiles, themes | C/P3/P4 | TBD — write before PASS | shell E2E + manual | NOT_STARTED | — | themes P4 |
| D8 | Reader mode / text-only mode | C/P4 | FR-D8 | integration + manual | IN_PROGRESS | E-015 | P4 leg: engine `reader_text()`/`reader_html()` (nav/script/style excluded, text escaped) + shell `--reader`; manual visual QA pending; CI pending |
| D9 | Extensions (WebExtensions subset) | W/P5+ | TBD — write before PASS | — | DEFERRED | — | Won't-fix initially (FEATURE-LIST); revisit only via ADR; finish-line track Z2 |
| D10 | Password manager / sync | W/— | — | — | DEFERRED | — | Won't-fix (FEATURE-LIST); no sync ever without ADR + PRIVACY.md change; finish-line track Z3 |

## E. Embeddable Webview API — the Engine (library)

| ID | Feature | Pri/Phase | Criteria | Test type | Status | Evidence | Notes |
|---|---|---|---|---|---|---|---|
| E1 | `WebView::new()`, `load_url`, `load_html` | M/P0/P2 | FR-E1 | engine integration + examples compile | PASS | E-009, E-013 | P0 leg PASS: `load_html` (parse/styles/images/title/events) + `load_url` file/data/about legs; P2 leg (E-013): `load_url` fetches http(s) for real, final-URL events, linked CSS + `<img>` subresources, https→http mixed content blocked |
| E2 | `eval`, JS<->Rust IPC (`post_message`/invoke) | M/P1 | FR-E1 | integration (round-trip) + security (allowlist) | IN_PROGRESS | E-030 | P1 engine+shell leg (feat/p3-nextleg17-e2-ipc): `window.feather.invoke` drains gated `WebViewEvent::Ipc` (registered + F2-granted only, 16 MB cap); `respond_ipc` resolves/rejects the page Promise; `invoke_handler` pushes reach `onInvoke`. Unknown/denied ⇒ -32601 never forwarded — IN_PROGRESS only, no PASS claimed; shell echo/--ipc, manual QA open |
| E3 | Lifecycle events (nav, load, title, console) | M/P1 | FR-E2 | integration (event capture) | IN_PROGRESS | E-029 | P1 engine leg (feat/p3-nextleg12-e3-console): page `console.log/info/warn/error/debug` queues on the feather-js bridge (1024/16 KiB caps) and drains to the host as `WebViewEvent::Console` after load/eval/event-loop turn, in order, exactly once; nav/title events already fired; `--console` shell dump; console pane / overlay UI + manual QA open — IN_PROGRESS only, no PASS (E-029) |
| E4 | Headless/offscreen rendering to pixels | S/P2 | FR-E3 | unit/integration (RGBA buffer) | NOT_STARTED | — | `HeadlessWebView` is Send (API-SPEC §6) |
| E5 | Custom protocol handlers, resource interception | S/P2 | TBD — write before PASS | integration | NOT_STARTED | — | — |
| E6 | DevTools protocol (CDP subset) / inspector | C/P4 | FR-E6 | integration | IN_PROGRESS | E-015 | P4 leg: host-opt-in CDP subset (Runtime.evaluate, Page.*, DOM.* subset, -32601 unknown), default OFF; shell `--cdp` stdio loop; WS transport/inspector UI later; CI pending |

## F. Security & Privacy

| ID | Feature | Pri/Phase | Criteria | Test type | Status | Evidence | Notes |
|---|---|---|---|---|---|---|---|
| F1 | Origin model, same-origin policy, CSP | M/P1/P2 | FR-F1, FR-F2 | security unit/integration (incl. clickjacking framing fixtures: X-Frame-Options/CSP frame-ancestors) | NOT_STARTED | — | origins partition DOM/storage/cookies/cache (SECURITY §4) |
| F2 | Process/site isolation or capability sandbox | S/P4 | FR-F2 (ADR-009 gate) | security review + tests | IN_PROGRESS | E-015 | P4 gate DONE (ADR-009: stay single-process, Z6 deferred); deny-default `SandboxPolicy` + `invoke_from_page` gate + tests shipped; row stays IN_PROGRESS until CI green + pack close (review ≠ PASS) |
| F3 | Cookie controls, third-party cookie blocking | S/P3 | FR-C3 | integration + manual | IN_PROGRESS | E-018, E-021 | P3 engine leg: default-blocked third-party cookies (storage + sending denied cross-site, SECURITY §6) via `feather_net::ThirdPartyCookies` + `Loader::get_for_top_site`/jar top-site APIs, host policy on `WebView` (`ThirdPartyCookiePolicy`, builder + setter); PR #25 MERGED 1d0d51e (PR CI 51715686671 10/10; merged-main push 51722245142 success) — supersedes E-018 (F3) "CI pending"; per-site cookie UI, prompts, private-window session jar, disk persistence, public-suffix domains, manual QA open — IN_PROGRESS, no PASS (E-021) |
| F4 | HTTPS-only mode, mixed-content blocking | S/P2/P3 | FR-C1 (TLS leg), FR-F4 (host-FS denial leg) | integration (mixed-content + file-access fixtures) | IN_PROGRESS | E-022, E-025 | mixed content blocked always; HTTPS-only toggle P3 (engine leg E-022, ex-E-020 renumbered on rebase onto 2c4d105: builder `https_only` + `set_https_only`, top-level http→https upgrade, http subresource refusal, https→http downgrade-redirect refusal; shell `--https-only`); pages cannot read host FS except via explicit embed APIs/host grants (FR-F4); TLS-host upgrade success + manual QA remain follow-ups — row stays IN_PROGRESS, no PASS claimed (merged PR #32 d4a5f15, PR CI 51757789332 SUCCESS — E-025) |
| F5 | Permissions API (camera/mic/geo — deny by default) | S/P3 | FR-F5 | integration (deny default) + manual prompt | IN_PROGRESS | E-024, E-025 | P3 engine leg (PR #33 MERGED 1b6e9bd, PR CI 51771210928 SUCCESS — E-025; `feat/p3-nextleg4-f5-permissions`): `PermissionPolicy`/`PermissionDecision` deny-by-default keyed by `(origin, permission)`; `request_permission()` returns `Prompt` + emits `PermissionRequested` until host answers via `respond_permission()`; stored `Granted` short-circuits, `Denied` stays denied, unknown ids never grant; builder `permission_policy` + shell `--permissions=LIST` grants to loaded origin only; manual prompt UI + persistence remain follow-ups — IN_PROGRESS, no PASS claimed |
| F6 | No telemetry (P0 promise); OS-permissions-protected local storage — encryption at rest is a P4 sub-item, not a P0 crypto claim | M/P0 | audit before PASS (no-telemetry scan + file-permission check) | audit (dep/code scan) + unit | PASS | E-009 | P0 audit leg PASS: CI `audit` job (cargo audit + cargo deny) green; engine source scan shows no telemetry/analytics/network-when-idle paths (network crate is a stub; only explicit load_url/load_html I/O); data-dir unset = in-memory |

## G. Accessibility & i18n

| ID | Feature | Pri/Phase | Criteria | Test type | Status | Evidence | Notes |
|---|---|---|---|---|---|---|---|
| G1 | Keyboard navigation, focus ring, tab order | M/P3 | TBD — write before PASS (ACCESSIBILITY §1) | manual keyboard pass + automated focus checks | NOT_STARTED | — | WCAG 2.2 AA shell target |
| G2 | Screen-reader tree (a11y API) | S/P4 | FR-G2 (ACCESSIBILITY §3) | manual (Orca smoke) + unit | IN_PROGRESS | E-015 | P4 leg: platform-neutral `accessibility_tree()` (roles/names/levels/live, decorative excluded) + `focusable_nodes()`; AT-SPI/Android mapping + Orca/TalkBack smoke remain (no SR claim yet); CI pending |
| G3 | Zoom/text scaling, high contrast | S/P3 | FR-D5, FR-G3 | shell E2E + manual | IN_PROGRESS | E-026 | P3 engine+shell leg (feat/p3-nextleg11-g3-textscale): host `text_scale` 100–200% (clamped 1.0–2.0, ACCESSIBILITY §2) + `min_font_size` floor (default 12px, 0 = off) scale/floor every computed `font-size` on load and on runtime set (recompute from retained snapshot, no refetch; `em`/line-height follow via layout); distinct from page zoom (`zoom` 25–500%, FR-D5, untouched); shell `--text-scale=`/`--min-font-size=`. Follow-up leg (feat/p3-nextleg16-highcontrast, PR #48, rebased onto origin/main a200c8b incl. #47 D7): host `ContrastPreference` (`no-preference` default/`more`/`custom`, ACCESSIBILITY §2) in `feather-css` + `feather-webview` (`WebViewBuilder::contrast_preference`/`contrast_preference()`/`set_contrast_preference()`, host-only) drives `@media (prefers-contrast: more\|no-preference)` matching on every load; runtime switch re-parses retained author CSS without refetch, independent of A13 scheme and text scale/floor; shell `--contrast=`. Shell E2E + manual QA, `x5_checks` manual legs, FR-X1 both-schemes corpus open — IN_PROGRESS only, no PASS (E-026) |
| G4 | RTL layout, Unicode/emoji, IME input | S/P4 | FR-G4 | corpus + manual | IN_PROGRESS | E-015, E-029, E-031 | P4-lite leg: `direction` inheritance + start/end alignment flip, bidi-lite runs/visual order, grapheme-lite clusters; logical margin/padding props leg merged PR #52 (fd3e9ce); lane-6 follow-up (feat/lane6-nextleg2, E-029): logical `inset-*`/`inset-inline`/`inset-block` + physical `inset` shorthand and logical `border-inline-*`/`border-block-*` longhands+shorthands (`-width`/`-style`/`-color`) mapping by final cascaded direction; lane-8 follow-up (E-031): logical `float`/`clear` values `inline-start`/`inline-end` resolved by final cascaded direction in `mapped_declaration` (physical/`none`/`both` pass through, `block-*` invalid here and dropped); full UAX#9/#29, color emoji, IME-composition rendering, vertical writing modes remain — IN_PROGRESS only, no PASS |
| G5 | Localized UI strings (i18n framework) | C/P4 | FR-G5 | unit (string externalization) | IN_PROGRESS | E-015 | P4 leg: `builtin_strings(locale)` en/de/es + en fallback chain (unknown locale/key rules); Fluent/gettext file loader = shell follow-up; CI pending |

## H. Developer Experience

| ID | Feature | Pri/Phase | Criteria | Test type | Status | Evidence | Notes |
|---|---|---|---|---|---|---|---|
| H1 | Cargo workspace, examples/, bench/, fuzz targets | M/P0 | FR-E0 (partial) | CI gates (build/test/fuzz scheduled) | PASS | E-002 | foundation scaffolding W-0007–W-0036 merged via PR #1 (workspace, 9 engine crates + feather-webview facade + feather-browser, examples/headless/static, benches/, engine/fuzz/, corpus/wpt/fonts skeletons, CI/release/nightly workflows); full CI green run 51560534273 |
| H2 | WPT conformance runner + dashboard | S/P1 | TBD — runner exists + WPT-STATUS.md | CI (subset per PR, full nightly) | NOT_STARTED | — | pass-rate regressions block merge (waiver via ADR) |
| H3 | Console logs, error overlay (dev builds) | S/P1 | FR-B1 (logging part) | integration (console capture) | IN_PROGRESS | E-029 | P1 logging leg (feat/p3-nextleg12-e3-console): page `console.*` + page-script errors captured via `WebViewEvent::Console` (FR-B1: errors logged, page continues, load still finishes); shell `--console` prints `level: text`; dev-overlay UI + release-mode panic-text suppression audit remain shell follow-ups — IN_PROGRESS only, no PASS (E-029) |
| H4 | `cargo install`/release binaries via GitHub Actions | M/P2 | TBD — release pipeline green (CI-CD §3) | CI release job | NOT_STARTED | — | online builds: push → poll CI → install artifacts |

## X. Cross-cutting criteria & gates (no single feature ID)

| ID | Criterion | Source | Test type | Status | Evidence | Notes |
|---|---|---|---|---|---|---|
| X1 | Engine independence: builds/tests/publishes with `browser/` removed; no engine source references shell types | FR-E0 / ENGINE-BOUNDARY E1–E4 | CI standalone + boundary check | PASS | E-009 | `engine-standalone` + `boundary` CI jobs green on every engine PR incl. this one (run 51605033091) |
| X2 | No panics across API/FFI; no silent failures; user errors = message + details + retry | FR-E1 + Error Handling | unit/review + fuzz | PASS | E-009 | `#![forbid(unsafe_code)]` all crates; public API returns `Result`/`Error` (closed/invalid-url/io/parse cases tested); hostile-input no-panic corpora green in CI |
| X3 | Performance budgets: ≤3 MB engine idle RSS (static), 0% idle CPU, <100 ms cold start, binary-size caps, **heavy-page ≤20 MB settled (§1.1) with fidelity legs F1–F6 (§1.1a)**; traceability sub-criteria: **FR-X1** pixels within screenshot tolerance at all viewports/zooms (PERF §1.1a F1), **FR-X2** behavior/layout/script results unchanged by optimization (F2), **FR-X3** no UA-spoofing/content-stripping/default-blocking hacks (F4), **FR-X4** exact restore on tab activation with explicit user-visible degradation only (F5/F6) | PRD §5 / PERFORMANCE §1,§7 + §1.1/§1.1a; FUNCTIONAL-SPEC FR-X1–X4 | bench + idle-CPU smoke + size CI + heavy-page + fidelity gates (§4) | IN_PROGRESS | E-021 | size CI green; PR #27 MERGED ba3f2ff — `scripts/check-rss.sh` RSS gate (≤3072 KB warn PR / strict nightly, ≤20480 KB hard, fail-closed; PR CI 51713139214 10/10; merged-main push 51715038795 cancelled — NOT cited green); no quiet-machine idle/cold-start/heavy-page numbers in §E (PERFORMANCE §3/§4, FR-X1–X4 open) — IN_PROGRESS, no PASS (E-021) |
| X4 | Fuzz gate: html/css/url parsers never panic/OOM on hostile input; crashers become regression corpus | SECURITY §4 / TEST-STRATEGY §4 | cargo-fuzz (nightly) | PASS | E-009 | P0 leg PASS: hostile-input no-panic unit corpora (html/css/url/data-URI/image decode) green in CI; cargo-fuzz nightly workflow scheduled (`engine/fuzz/`) |
| X5 | Accessibility baseline: keyboard-only operability, visible focus, contrast ≥4.5:1, reduced-motion, pointer targets ≥24px, minimum font size (ACCESSIBILITY §1–2) | ACCESSIBILITY / UX-UI §7 | manual pass per release + automated checks (ACCESSIBILITY §5 list) | IN_PROGRESS | E-015 | P4 automated subset shipped (`contrast_ratio`, `x5_checks`, reduced-motion sampling, focusable order); keyboard-only manual pass + Orca smoke + 24px-target audit remain release-gate legs; CI pending |
| X6 | CI gates green: fmt, clippy `-D warnings`, standalone+boundary, tests, size, audit/deny, docs | CI-CD §1 | CI on every PR | PASS | E-009 | all 10 CI jobs green run 51605033091 (fmt, clippy, docs, audit, boundary, engine-standalone, tests, size, heavy-fidelity, android) |
| X7 | Supply-chain: Cargo.lock pinned, `cargo audit`+`cargo deny` (licenses/advisories) clean | SECURITY §4 / LEGAL §2 | CI every PR | PASS | E-009 | `audit` job (cargo audit + cargo deny) green on run 51605033091; Cargo.lock committed |

## Z. Deferred tracks — explicitly NOT in the v1.0 finish line (stay tracked)

Every item below is permanently recorded `DEFERRED` unless noted. It flips
only when an ADR schedules it (ADR creates new A–H/M feature rows; the Z-row
then becomes `WAIVED` citing that ADR — done for Z4 by ADR-006). D9/D10 above
are the feature-level instances; Z-rows are the finish-line-level guarantee —
same topics, doc-level scope.

| ID | Deferred topic | Scope / source | Status | Evidence | Notes (revisit trigger) |
|---|---|---|---|---|---|
| Z1 | Full Chrome parity | FEATURE-LIST §Deferred; AGENTS §7 (no parity claims) | DEFERRED | — | Never a goal; "parity" claims forbidden. Revisit: only via ADR redefining scope |
| Z2 | Extensions store / marketplace | FEATURE-LIST §Deferred (D9 = engine-side subset) | DEFERRED | — | Store/marketplace out; D9 subset itself needs its own ADR first |
| Z3 | Sync / accounts (incl. cloud profiles) | FEATURE-LIST §Deferred; D10; PRIVACY §1–2 (no accounts, no phone-home) | DEFERRED | — | Local-only forever unless ADR + PRIVACY.md change; no telemetry implication |
| Z4 | Mobile ports (Android/iOS) | FEATURE-LIST §I (M1–M3); ROADMAP Phases 0/3/5; PRD NG3 reversed | WAIVED | — | ADR-006 (mobile-first, 2026-12-24): scheduled as M1 Android host (P0), M2 Android consumer (P3), M3 iOS host+consumer (P5); desktop after mobile |
| Z5 | Own JS VM / engine (replace Boa) | ROADMAP Later/Research; ADR-004 (Boa behind trait; swap needs evaluation) | DEFERRED | — | Trigger: Boa blocks target pages at P1-exit review (ADR-004) |
| Z6 | Multi-process sandbox / site isolation | ROADMAP Later/Research; ADR-002; SECURITY §5 (single-process until P4 gate) | DEFERRED | — | P4 gate decides; capability model until then; no Chromium-grade claims |
| Z7 | GPU compositing (wgpu backend as default) | FEATURE-LIST §Deferred ("until software path is solid"); ADR-001/ARCHITECTURE §6 (`wgpu-surface` optional, P5) | DEFERRED | — | Optional backend only after software path is solid; never MVP-default |

## I. Mobile Platforms (mobile-first, ADR-006 — Android → iOS → desktop)

| ID | Feature | Pri/Phase | Criteria | Test type | Status | Evidence | Notes |
|---|---|---|---|---|---|---|---|
| M1 | Android engine host: surface, touch input, IME, lifecycle (pause/resume), density/viewport, app data dir | M/P0 | FR-M1 | CI emulator install + screenshot/integration (QA-PLAN §4) | IN_PROGRESS | E-018, E-020 | Host seam (viewport/density/touch/IME/pause-resume/data-dir builder) + E-018 touch-scroll on Huawei virtual display (IME-Go NOT verified); E-020 (PR #12 c036e9f): emulator install+launch smoke green (runs 51707037132/51709138450, HOST_PROCESS_ALIVE, feather-smoke.png) — install leg only; FR-M1 1x/2x/3x pixel-identical corpus, IME tap, pause/resume, data-dir persistence, emulator ≤3 MB/≤20 MB budgets unevidenced — IN_PROGRESS, no PASS |
| M2 | Android consumer shell: tabs/address bar/touch navigation/back gesture on public API only | M/P3 | FR-M2 | shell E2E on emulator + boundary check | IN_PROGRESS | E-014, E-016, E-017, E-018 | P3 minimal leg (feat/p3-android-shell): Kotlin `MainActivity` (plain `android.app.Activity`, no AppCompat) tabs/address bar/back/touch-scroll wired only through `feather-webview` public API via `mobile/feather-android` JNI (`nativeLoadUrl`/`nativeGoBack`/`nativeCanGoBack`/`nativeCurrentUrl`/`nativeTitle` added); CI APK-assemble leg green run 51644687934 (E-014), emulator E2E remains for PASS; desktop shell follows on same public API. E-016/E-017 (Huawei virtual display, APK from merged-main CI 51701467840 @ aae3eb3): tabs + address-bar GO + `javascript:`-blocked notice + system Back verified on-device; touch navigation (touch-scroll) NOT verified and FR-M2 completion (touch nav + back gesture) not fully met — row stays IN_PROGRESS, not PASS. E-018 (Huawei virtual display, APK from CI 51709138450 @ c036e9f): touch-scroll verified (`05`→`06`→`07`→`08`) and GO-button navigation re-verified (`04b`/`05`); back gesture (vs system Back/button), IME-Go tap, and emulator E2E legs remain open — FR-M2 not fully met, row stays IN_PROGRESS, not PASS |
| M3 | iOS engine host + consumer: surface, touch/IME/lifecycle, sandbox data dir | S/P5 | FR-M3 | CI macOS runner + simulator install proof | IN_PROGRESS | E-015 | P5 prep: no iOS code/CI job exists on e2930b7 (W-1879…W-1900 open) → ADR-011 PROPOSED waive for v1.0 per ADR-006 PASS-or-WAIVED rule; PASS/WAIVED only with macOS CI evidence or ADR merge |

## §E. Evidence Log

Append-only. One entry per test run that justifies a PASS (or records a
FAIL/BLOCKED investigation). Format:

```
### E-001 — 2026-12-24 — A1 — FAIL (initial run)
- Commit: <sha> · Runner: <local|CI run URL>
- Command: <exact command>
- Result: 3/5 corpus cases pass; tree-builder foster-parenting missing (CRASH-free).
- Follow-up: keep A1 NOT_STARTED→FAIL until E-00x PASS; issue #<n>.
```

No entries yet — the ledger opens with the full feature set at
`NOT_STARTED`/`DEFERRED` (2026-12-24). The first code PR (Phase 0) makes
the first entry.

### E-001 — 2026-12-24 — H1/X6 — IN_PROGRESS (foundation scaffolding)
- Commit: bf878aa (branch feat/foundation-scaffolding) · Runner: CI run 51558757141 https://github.com/daryllvelonio2-bit/feather-webview/actions/runs/51558757141
- Command: GitHub Actions CI (fmt, clippy, engine-standalone, boundary, tests, heavy-fidelity, size, audit, docs, android)
- Result: 9/10 jobs pass; audit job blocks merge (deny.toml schema under correction). H1 stays IN_PROGRESS until a fully green run is recorded.
- Follow-up: fix deny.toml, re-run, then flip H1 to PASS with the green run URL.

### E-002 — 2026-12-24 — H1/X6 — PASS (foundation scaffolding)
- Commit: fff84ed (branch feat/foundation-scaffolding) · Runner: CI run 51560534273 https://github.com/daryllvelonio2-bit/feather-webview/actions/runs/51560534273
- Command: GitHub Actions CI (fmt, clippy, engine-standalone, boundary, tests, heavy-fidelity, size, audit, docs, android) — all 10 jobs green
- Result: workspace builds/tests standalone (browser/ absent), boundary scan clean, shell smoke passes on public API only, size/audit/docs/android legs pass. H1 → PASS (squash-merge to main follows).
- Follow-up: P0 features next (A1 HTML parser, M1 Android host leg).

### E-003 — 2026-12-24 — A1/A2 — PASS (HTML parser + arena DOM)
- Commit: ff28b20 (branch feat/a1-html-parser-a2-dom) · Runner: CI run 51578986070 https://github.com/daryllvelonio2-bit/feather-webview/actions/runs/51578986070
- Command: GitHub Actions CI (fmt, clippy, engine-standalone, boundary, tests, heavy-fidelity, size, audit, docs, android) — all 10 jobs green
- Result: feather-dom arena + feather-html WHATWG parser pass unit/integration tests incl. hostile-input no-panic corpus; load_html wires title + TitleChanged; engine standalone green (browser/ absent). A1/A2 → PASS (squash-merge PR #2 to main follows).
- Follow-up: A3 CSS cascade next (P0 order), then A4/A8 layout-paint.

### E-004 — 2026-12-24 — A3 — PASS (CSS parser + cascade)
- Commit: cc66d44 (branch feat/a3-css-cascade) · Runner: CI run 51582978781 https://github.com/daryllvelonio2-bit/f

[tool argument clipped when replayed: middle omitted]

e (browser/ absent). A3 → PASS (squash-merge PR #3 to main follows).
- Follow-up: A4/A8 layout-paint next (P0 order), then M1 Android host leg.

### E-005 — 2026-12-24 — A4/A5/A8 — IN_PROGRESS (layout/text/paint partial; CI green)
- Commit: 83ed751 (branch feat/a4-layout-a8-paint) · CI run 51588190899 https://github.com/daryllvelonio2-bit/feather-webview/actions/runs/51588190899
- Result: all jobs green — fmt, clippy -D warnings, tests, boundary, engine-standalone, docs, audit, android, size, heavy-fidelity. feather-layout block/inline/row-flex + box model/margin collapsing; feather-text LTR metrics + line breaking; feather-paint paint list + software rasterizer landed.
- Partial: A4 grid/table, A5 floats, A8 borders/shadows/opacity and screenshot-corpus evidence remain follow-ups. Rows stay IN_PROGRESS (not PASS).
- Follow-up: complete remaining A4/A5/A8 atoms, then M1 Android host leg in the P0 gate.

### E-006 — 2026-12-24 — A4/A5/A8 — PASS (flex/float box model/paint complete)
- Commit: 0e0ace5 (branch feat/a4-flex-float-paint-complete) · CI run 51593979088 https://github.com/daryllvelonio2-bit/feather-webview/actions/runs/51593979088
- Result: all 10 CI jobs green — fmt, clippy -D warnings, engine-standalone, boundary, tests, heavy-fidelity, size, audit, docs, android.
- Coverage: layout unit tests (flex wrap/space-between, column + flex-grow, border-box sizing/borders, float text shortening + clear, relative offsets) + deterministic screenshot-corpus pixel checks (engine/tests/corpus/ordinary/{flex,box-floats,paint}.html via engine/feather-webview/tests/render_corpus.rs). Parser fix: autoclose_for no longer closes an ancestor div when no p is open (nested divs retain parent/child structure).
- Remaining later-phase tracks: Grid/Table (P3+), bidi/complex shaping (A6 P4), image paint (A7). Rows A4/A5/A8 → PASS (squash-merge PR #5 to main follows).
- Follow-up: A6 LTR/fontdue + A7 image decode, then M1 Android host leg in the P0 gate.

### E-007 — 2026-12-24 — A6 — PASS (P0-LTR fontdue metrics + glyph masks)
- Commit: 25fedf9 (branch feat/a6-text-fontdue-a7-images) · Runner: CI run 51596593177 https://github.com/daryllvelonio2-bit/feather-webview/actions/runs/51596593177
- Command: GitHub Actions CI (fmt, clippy -D warnings, engine-standalone, boundary, tests, heavy-fidelity, size, audit, docs, android) — all 10 jobs green
- Result: feather-text uses fontdue 0.9 with bundled Open Sans Regular/Bold fallback (Apache-2.0, assets/README.md); measure_text real advances, glyph() cached alpha masks (4 MB byte cap); feather-paint blits real glyph masks tinted/alpha; unit + corpus glyph test green. deny.toml allows Zlib (foldhash transitive).
- Partial: bidi/complex-script shaping remains P4 (R4); A6 P0-LTR leg is PASS.
- Follow-up: A7 images (PNG/JPEG decode + <img> sizing), then M1 Android host leg in the P0 gate.

### E-008 — 2026-12-24 — A7 — PASS (P0 PNG/JPEG decode + `<img>` paint)
- Commit: 983341e (branch feat/a7-images-decode) · Runner: CI run 51599008707 https://github.com/daryllvelonio2-bit/feather-webview/actions/runs/51599008707
- Command: GitHub Actions CI (fmt, clippy -D warnings, engine-standalone, boundary, tests, heavy-fidelity, size, audit, docs, android) — all 10 jobs green
- Result: feather-paint decodes PNG (png 0.17) and JPEG (jpeg-decoder 0.3) to RGBA8 with 16M decoded-pixel cap and error-not-panic; PaintOp::Image nearest-neighbor blit with alpha/opacity; inline-block (`<img>`) boxes participate in block layout; WebView decodes data:image/png|jpeg;base64, sizing from width/height attrs or intrinsic dimensions when CSS width/height are auto; decode unit + render corpus data-URI PNG tests green.
- Partial: GIF/WebP/SVG and network/file `<img>` loading remain follow-ups per STANDARDS; A7 P0 leg is PASS.
- Follow-up: remaining P0 rows (C4 file path, E1 load_html leg, F6 audit, X-rows, M1 Android host) then phase gate W-1749.

### E-009 — 2026-12-24 — C4/E1/F6/X1/X2/X4/X6/X7 — PASS (P0 load legs + audit rows)
- Commit: 2ab906e (branch feat/p0-c4-e1-xrows) · Runner: CI run 51605033091 https://github.com/daryllvelonio2-bit/feather-webview/actions/runs/51605033091
- Command: GitHub Actions CI (fmt, clippy -D warnings, engine-standalone, boundary, tests, heavy-fidelity, size, audit, docs, android) — all 10 jobs green
- Result: `load_url` handles `about:blank`, `data:text/html` (percent + base64), `file://`/bare paths synchronously with `Error::Io`/`InvalidUrl` on failure; relative `<img src>` resolves against the file base (64 MB cap, network subresources excluded = P2). C4 (file-path leg) + E1 (load_html leg) PASS. F6 audit leg PASS (cargo audit/deny green; engine scan: no telemetry, no idle network). X1/X6/X7 PASS on this green run; X2/X4 PASS via forbid-unsafe + Result-API + hostile-input corpora. X3 remains NOT_STARTED (no RSS/cold-start numbers yet).
- Follow-up: X3 measurement leg + M1 Android host leg, then P0 gate W-1749.

### E-010 — 2026-12-24 — M1/X3 — IN_PROGRESS (Android host seam + X3 smoke; CI green)
- Commit: afc645e (branch feat/p0-m1-x3) · Runner: CI run 51609470512 https://github.com/daryllvelonio2-bit/feather-webview/actions/runs/51609470512
- Command: GitHub Actions CI — all 10 jobs green (incl. android target build).
- Result: M1 host seam landed on the platform-free core: form-factor CSS viewport cap + density (clamped 1.0–4.0), touch scroll, IME composition/commit, pause/resume; `render_offscreen` lays out at CSS width. X3 smoke numbers recorded: headless-render release cold-start wall 22 ms, peak RSS 13552 KB during render (13.5 MB peak, NOT idle — the ≤3 MB claim is an idle-window measurement per PERFORMANCE §3/§4, nightly), feather-browser binary 1,405,696 bytes (<12 MB budget). RSS sanity cap 32 MB gated.
- Partial: M1 emulator install proof (W-1853) and X3 formal idle-RSS/cold-start/heavy-page numbers remain. Rows stay IN_PROGRESS.
- Follow-up: Android emulator CI leg (APK install + corpus goldens) for M1 PASS; nightly idle protocol for X3 PASS; then check whether remaining exact gaps justify P0-gate condition notes or keep P0 NOT_STARTED.

### E-011 — 2026-12-24 — X3 — IN_PROGRESS (idle measurement recorded; RSS budget NOT met)
- Commit: 62dc799 (branch feat/p0-x3-idle) · Runner: CI run 51615054273 https://github.com/daryllvelonio2-bit/feather-webview/actions/runs/51615054273
- Command: GitHub Actions CI — all 10 jobs green (incl. new X3 idle step in heavy-fidelity).
- Result: idle-measure harness (PERFORMANCE §3/§4): startup VmRSS 2400 KB; after load+render (800×600) + 5 s settle, settled VmRSS 12016 KB; idle CPU 0.00% over 5 s; cold-render wall 11 ms. Numbers committed in `benches/results/2026-12-24-x3-idle.md`.
- Honest read: idle-CPU and cold-start legs meet budget; settled RSS (12.0 MB absolute, ~9.6 MB over startup) exceeds the ≤3 MB over-empty-window claim — dominated by retained frame/fonts allocator state. X3 stays IN_PROGRESS; do not quote PASS.
- Follow-up: allocator/retention work (drop rendered frame + caches when settled, if that is the intent) or budget re-review via ADR; M1 emulator leg; then P0 gate.

### E-012 — 2026-12-24 — M1 — IN_PROGRESS (Android APK assembles in CI)
- Commit: 841b8ba (b

[tool argument clipped when replayed: middle omitted]

er-side APK artifact; emulator install + corpus goldens remain. M1 stays IN_PROGRESS (APK-build leg only).
- Follow-up: emulator job (install APK, launch, screenshot assert), then M1 PASS + P0 gate pack W-1749.

### E-014 — 2026-12-24 — M2/D1/D2/D3 — IN_PROGRESS (P3 Android consumer shell; APK assembles in CI)
- Commit: d59e4cb (feat/p3-android-shell) · Runner: CI https://github.com/daryllvelonio2-bit/feather-webview/actions/runs/51644687934
- Result: full CI green (fmt, clippy, audit, docs, engine-standalone, boundary, tests, heavy-fidelity, size, android). The `android` job built `libfeather_android.so` via cargo-ndk (arm64-v8a, with the new `nativeLoadUrl`/`nativeGoBack`/`nativeCanGoBack`/`nativeCurrentUrl`/`nativeTitle` exports) and assembled the debug APK (`:app:assembleDebug`) containing `MainActivity` + the native lib — proving the Kotlin consumer shell (tabs model, address bar `load_url`, back button `go_back`, plain `android.app.Activity`, no AppCompat) compiles and packages against the public API only.
- Partial: no emulator run — tab open/close/select, URL load, back navigation, and FR-F3 dangerous-URL blocking are not yet exercised on-device. M2/D1/D2/D3 stay IN_PROGRESS (APK-assemble leg only); no PASS claimed.
- Follow-up: CI emulator job (install APK, launch, drive tab/address/back, dangerous-URL fixture, screenshot assert), then M2 PASS and the D1/D2/D3 legs.

### E-013 — 2026-12-24 — C1/C2/E1(http leg) — PASS (P2 networking leg)
- Commit: 9f9076a (branch feat/p2-net, PR #17)

[tool argument clipped when replayed: middle omitted]

INT-RECORDS C1/C2 flipped IN_PROGRESS→PASS (count NOT_STARTED 44→42, PASS 17→19) and E1 gains the http(s) leg note in the same commit; docs/examples in the PR (ADR-008, COMPONENTS, FUNCTIONAL-SPEC, CHANGELOG).
- Follow-up (does not block PASS): live bad-cert TLS fixture for C2's integration row; disk-cache/jar persistence + third-party cookie policy = P3/F3 legs.

### E-015 — 2026-12-25 — A9/D8/E6/F2/G2/G4/G5/X5 — IN_PROGRESS (P4 hardening leg; CI pending)
- Commit: feat/p4-hardening @ e2930b7 + P4 commits (this PR) · Runner: CI run PENDING (watcher started at PR open; URL recorded in PR body on green)
- Command: GitHub Actions CI (fmt, clippy, engine-standalone, boundary, tests, heavy-fidelity, size, audit, docs, android) — **not yet observed green at commit time; no local build/test run (AGENTS.md §2.2, cargo fmt only locally)**
- Result (code landed, unverified until CI): A9 transform/transition/animation parse+sample (bounds-translation paint leg), D8 reader extraction + shell `--reader`, E6 host-opt-in CDP subset + shell `--cdp` stdio, F2 deny-default capability gate (ADR-009: stay single-process, Z6 deferred), G2 neutral a11y tree + focus order, G4 direction/bidi-lite/grapheme-lite, G5 en/de/es fallback resolver, X5 automated subset (contrast/x5_checks/reduced-motion). New tests: `engine/feather-webview/tests/p4_hardening.rs` (8 tests), corpus `transform.html`, unit tests in feather-css/layout/text/paint/webview. Criteria written in FUNCTIONAL-SPEC (FR-A9/D8/E6/F2/G2/G4/G5/X5); dashboard NOT_STARTED 38→30, IN_PROGRESS 6→14.
- NOT verified (honest): everything above until the CI run is green — clippy strictness, doc build, standalone engine, shell tests, and corpus pixel asserts are all CI-proven only. Platform a11y mapping (AT-SPI/Android), Orca smoke, keyboard-only manual pass, full affine rasterization, UAX#9/#29, Fluent file loading, and CDP WebSocket transport remain follow-ups. Rows stay IN_PROGRESS; no PASS claimed.
- Follow-up: on green CI, flip rows per evidence (PASS requires the green run URL in this entry); then manual legs (Orca, keyboard pass, reader visual QA) before P4 gate W-1777.

### E-015 — 2026-12-25 — A10/A11/M3 + API freeze — IN_PROGRESS (P5 prep; PROPOSED, not verified)

- Branch: `feat/p5-release` from `origin/main` e2930b7 (PRs #18/#19 not depended on) · Runner: CI pending at commit time (run URL to be appended on green; **NOT verified**)
- Command: GitHub Actions CI (fmt, clippy, engine-standalone, boundary, tests, heavy-fidelity, size, audit, docs, android); local `cargo fmt` only (AGENTS §2.2 — no local builds/tests).
- Result: prep-only. ADR-010 PROPOSED (waive A10 canvas/WebGL + A11 media for v1.0), ADR-011 PROPOSED (waive M3 iOS for v1.0), ADR-012 PROPOSED (API 1.0.0 freeze table + SemVer rules); API-SPEC §6 rewritten to the shipped surface (§7 `Send` corrected to `!Send`); RELEASE §7 1.0 checklist added (no bump/tag/publish/signing); `api_freeze.rs` locks the frozen surface + stub semantics + `<canvas>`/`<video>`/`<audio>` no-panic degradation. Rows A10/A11/M3 set `NOT_STARTED → IN_PROGRESS` only — **no PASS, no WAIVED** (waive flips require ADR acceptance + merge; dashboard NOT_STARTED 40→37, IN_PROGRESS 6→9, total 74).
- NOT verified: CI run for this branch, `api_freeze.rs` execution, canvas/media rendering (none exists — waive path), any iOS build/run (none exists), emulator/device proof for M1/M2, §F P0–P5 gates (all still `NOT_STARTED`), E2/E3 ledger reconciliation (rows still `NOT_STARTED` on main despite P1 code).
- Follow-up: review + merge ADR-010/011/012 as Accepted (then flip A10/A11/M3 → WAIVED in that merge/update commit), poll CI to green, then W-1784 P5 gate pack; Cargo 1.0 bump + tags only at W-1790.

### E-016 — 2026-12-25 — D1/D2/D3/M2 — IN_PROGRESS (Huawei virtual-display re-verification; APK CI 51701467840 @ aae3eb3)

- Commit: aae3eb3 (origin/main, merged PR #21) · Runner: CI run 51701467840 https://github.com/daryllvelonio2-bit/feather-webview/actions/runs/51701467840 (success, push event on aae3eb3) — APK artifact installed on Huawei nova 7i (192.168.43.1:5555) virtual display (`scrcpy --new-display --no-audio`, built-in screen OFF).
- Command: address-bar GO (`load_url`), tab open/close/select, system Back, and `javascript:` blocked-notice exercise on the virtual display; screenshots `05-after-go-example.png`, `09-after-js-go.png`, `23-after-sysback-wiki.png`, `11`/`15` tab captures.
- Result: GO navigation verified (`05-after-go-example.png`); `javascript:` blocked with visible notice verified (`09-after-js-go.png`, FR-F3 leg); system Back verified (`23-after-sysback-wiki.png`, FR-C4 leg); tabs open/close/select verified (`11`/`15` captures).
- NOT verified: IME-Go (address-bar GO via IME action) and touch-scroll were NOT exercised/verified in this pass — those legs stay open. Rows D1/D2/D3/M2 stay `IN_PROGRESS` (no PASS): D1 forward/reload/stop + popup-gesture fixture, D2 suggestions, D3 reorder/pin/restore/duplicate, and M2 touch navigation/back-gesture completion per FUNCTIONAL-SPEC FR-C4/FR-D1/FR-F3/FR-M2 are not fully met by this evidence.
- Follow-up: exercise IME-Go + touch-scroll on the virtual display; complete or explicitly scope the remaining D1/D2/D3/M2 legs before any PASS flip.

### E-017 — 2026-12-25 — PR #18 / PR #21 merges — IN_PROGRESS (merged-main CI legs; no row flip)

- PR #18 `fix(p3): Android shell nav - INTERNET perm, visible notices, system Back` merged e1ba874 — Runner: CI run 51699824705 https://github.com/daryllvelonio2-bit/feather-webview/actions/runs/51699824705 (success).
- PR #21 `feat(p5): release prep — WAIVE proposals A10/A11/M3, API freeze notes, 1.0 checklist (PROPOSED)` merged aae3eb3 — Runner: CI run 51699784200 https://github.com/daryllvelonio2-bit/feather-webview/actions/runs/51699784200 (success); merged-main push CI run 51701467840 (success) supplied the E-016 APK.
- Result: both PRs are on main with green CI at their head SHAs. E-015 is superseded only as to its "CI pending / NOT verified" line for the #21 branch now merged and green.
- NOT verified / no flip: A10/A11/M3 stay `IN_PROGRESS` (ADR-010/011/012 remain `PROPOSED` on aae3eb3 — WAIVED requires ADR acceptance/merge); M1 stays `IN_PROGRESS` (PR #12 MERGED c036e9f — emulator install + launch smoke leg on main; FR-M1 density/IME-tap/pause-resume/data-dir + emulator budgets not evidenced by E-016/E-018, so no PASS flip); X3 stays `IN_PROGRESS` (no new idle-RSS/cold-start/heavy-page numbers recorded; E-010/E-011 read stands). No dashboard count changes from this entry.

### E-018 — 2026-12-25 — M1/M2/D2 touch-scroll + GO-button — IN_PROGRESS (touch-scroll + GO VERIFIED on-device; IME-Go tap NOT verified)

- Commit: c036e9f (origin/main, merged PR #12) · Runner: CI run 51709138450 https://github.com/daryllvelonio2-bit/feather-webview/actions/runs/51709138450 (success, push event on `c036e9f` "ci(m1): emulator install + launch smoke (M1 proof leg) (#12)") — APK artifact (`feather-android-lib-c036e9fe4b80c8d87fd332a2586627aefea56a98`) installed on Huawei nova 7i (192.168.43.1:5555) virtual display (`scrcpy --new-display --no-audio`, built-in screen OFF; screenshots captured via `adb exec-out screencap -p` of the virtual display). Screenshots live in `feather-webview/.verify-feather4/` (uncommitted local artifact dir; cited here by name + SHA-256, not vendored into the repo).
- Command: launch `org.feather.host` on virtual display; address-bar GO button (`load_url`); touch swipe up ×2 then swipe down; address-bar re-tap for IME-Go leg.
- Result — touch-scroll VERIFIED: `05-wiki-top.png` (Example page top, "Example / From Wikipedia, the free encyclopedia") → `06-wiki-swipe-up1.png` (scrolled to "Arts / See also") → `07-wiki-swipe-up2.png` (page end, dmbox CSS tail) → `08-wiki-swipe-down.png` (scrolled back up toward "Arts / See also"); all four SHA-256 distinct (05 `6e5455724661be45651261dc49b03b46253fb029d15fcf8b28305c9e0b81e022`, 06 `0e5e331a4d5b37d577614d821720d8f3dd9353f7b5ec1000ae9fcdde41e35573`, 07 `94c52931143e56d846cb64e40d9e554c418293c763b677dc063c104523206414`, 08 `e661dedd05ef3a10f9964ec7107694b992badb68e3443796b39d8f4f572317a6`) with visibly different scroll offsets — real touch-scroll paint movement, not a static frame.
- Result — GO-button sanity VERIFIED: `04b-after-gobutton-wiki.png` (`a5628a9fba94993746c618f2e5d64c0c73e50559d44fc819e4cab74d5ec2de05`) shows the `Exampleom/` Wikipedia page loaded after tapping GO with a trailing-typo URL; `04c-typed-wiki2.png` (`432c036cdf24952fa6ac3bb2519ef4c81a59e710acbcfd16e54c04bfa8da3e9c`) shows the corrected URL typed with cursor in the address bar; `05-wiki-top.png` shows the corrected Example page after GO. The GO button (not the IME action) drives `load_url` navigation.
- NOT verified — IME-Go soft-key tap: no soft keyboard was rendered on the virtual display in this pass. `02a-tap-addr.png` (`132858b3c8102832e86ac63dad4e64c3257bf649b2cc0d777056d539ecbc02b2`, address bar tapped, `about:blank` focused, no keyboard) and `09-ime-retap-wait5.png` (`011e0ef554a57ab9ea1d2a2fa3bc6a176f4ba0d65048c291c041c3ead3d89102`, re-tap + 5 s wait, Example page top, no keyboard) show the IME window does not appear on the virtual display (IME window sits on display 0). The earlier `03-after-ime-enter.png` (`3afd5e4acdd841d632d29e84a4e3217cb848751d7e665d3051ecca0e42597eec`, example.com via ENTER keyevent 66) is explicitly NOT counted — a hardware ENTER keyevent is not a soft-key IME Go tap. IME-Go leg stays open (needs a harness where the IME renders on the exercised display, e.g. emulator with soft input, or a physical-display leg under the virtual-display rule's exception process — none claimed here).
- No flip: M1 (FR-M1: pixel-identical corpus at 1x/2x/3x, touch, IME tap, pause/resume, data dir, emulator ≤3 MB/≤20 MB budgets), M2 (FR-M2: touch navigation + back gesture completion), and D2 (suggestions + IME-Go) criteria are not fully met by this evidence. Rows M1/M2/D2 cite E-018 and all stay `IN_PROGRESS`; X3 and all other rows unchanged. Dashboard recomputed against all 74 rows on c5ce43a: NOT_STARTED 29 · IN_PROGRESS 17 · PASS 19 · WAIVED 1 · DEFERRED 8 (no status changed by this entry).
- Follow-up: IME-Go soft-tap leg on a display where the IME renders; M1 density/pause-resume/data-dir + emulator budget numbers; M2 back-gesture leg; D2 suggestions. Then re-evaluate M1/M2 PASS per FUNCTIONAL-SPEC.

### E-018 — 2026-12-25 — F3 — IN_PROGRESS (P3 third-party cookie blocking leg; CI pending at writing, superseded by E-021)

- Branch: `feat/p3-f3-cookies` off `origin/main` c5ce43a · Runner: CI run PENDING at commit time (watcher started at PR open; run URL recorded in PR body on completion) — **NOT verified, no success claimed**
- Command: GitHub Actions CI (fmt, clippy, engine-standalone, boundary, tests, heavy-fidelity, size, audit, docs, android); local `cargo fmt --all` only (AGENTS.md §2.2 — no local builds/tests/clippy).
- Result (code landed, unverified until CI): `feather_net::{ThirdPartyCookies (default Block), same_site, registrable_domain}`, `ClientOptions.third_party_cookies`, `Loader::get_for_top_site` + jar `*_for_top_site` gating (blocked cross-site hops send nothing and store/delete nothing), `Loader::options_mut`; `feather_webview::ThirdPartyCookiePolicy` (builder `third_party_cookies` + `third_party_cookies()`/`set_third_party_cookies()`, default Block). Bare `Loader::get`/`WebView::load_url` stay first-party (P2 behavior preserved). New tests: feather-net unit `f3_third_party_blocked_by_default_allow_opt_in`, `http_server.rs` (blocked/allowed/same-site wire tests), `net_http.rs` `f3_default_blocks_third_party_subresource_cookies_via_webview`. F3 flipped `NOT_STARTED → IN_PROGRESS` only (dashboard NOT_STARTED 29→28, IN_PROGRESS 17→18, total 74) — **no PASS flipped**.
- NOT verified (honest): CI run for this branch, clippy/docs/standalone/boundary jobs, all new tests' execution, per-site cookie UI/prompts (shell follow-up), private-window session-only jar, cookie disk persistence, public-suffix-aware registrable domains (`co.uk` approximation documented in code), and manual QA. No device/emulator verification attempted (code-only leg).
- Follow-up: on green CI, record the run URL in this entry; then shell per-site cookie settings UI + private-window jar leg before any PASS consideration.
- Fix round (2026-12-25, run 51714521782): `engine-standalone` failed `f3_default_blocks_third_party_subresource_cookies_via_webview` at `net_http.rs:360` (`sub cookie stored+sent: "top=1"`). Two root causes: (1) test bug — `find()` bound the first `/sub.css` hit (the stylesheet fetch that *sets* `sub=1`, which can only carry `top=1`) instead of the later top-level load; fixed to assert on both hits (fetch carries `top=1`, load carries `top=1; sub=1`). (2) real F3 gap — `fetch_subresource` used bare `Loader::get` (request URL = its own top-site), so WebView stylesheet/image subresources bypassed top-site gating even cross-site; now `get_for_top_site(url, base_url)` for both absolute and relative branches. F3 stays `IN_PROGRESS` — **no PASS flipped**; local checks limited to `cargo fmt --all` (AGENTS.md §2.2), new CI run pending watcher.

### E-019 — 2026-12-25 — M2 — IN_PROGRESS (Android Update button leg; CI pending at writing, owner on-device test pending)

- Branch: `feat/update-button` off `origin/main` 1d0d51e · CI: pushed branch, run pending at commit time — **NOT verified, no success claimed** (record the run URL here once green).
- Command: GitHub Actions CI (fmt, clippy including Android assemble, emulator smoke); local checks limited to diff review only (AGENTS.md §2.2 — no local builds/tests).
- Result (code landed, unverified until CI): `mobile/android/app/src/main/java/org/feather/host/MainActivity.kt` gains an always-visible `Update · v<versionName>` button under the address bar; `checkForUpdate()` queries `api.github.com/repos/daryllvelonio2-bit/feather-webview/releases/latest`, opens a newer `.apk` release asset in the system browser, toasts "up to date" when the latest tag is not newer, and otherwise falls back to the Actions page (CI `feather-android-lib-<sha>` APK artifact). Version bumped 0.2.0/code 3 → 0.2.1/code 4 in `mobile/android/app/build.gradle.kts`. M2 stays `IN_PROGRESS` — **no PASS flipped**, dashboard unchanged (NOT_STARTED 28 · IN_PROGRESS 18 · PASS 19 · WAIVED 1 · DEFERRED 8 · total 74).
- NOT verified (honest): CI run for this branch, Android assemble/emulator smoke, and the on-device Update-button tap/download/install — the owner tests that step manually per the handoff instructions. FR-M2 completion (touch navigation + back gesture + emulator E2E) remains open per E-016–E-018.
- Follow-up: on green CI, install the CI APK on-device, tap Update, confirm version shows 0.2.1 and the fallback Actions page opens (or the newer release APK downloads once a release publishes one); record that evidence here.

### E-020 — 2026-12-25 — M1 — IN_PROGRESS (emulator install + launch smoke leg merged; FR-M1 not fully met)

- PR #12 `ci(m1): emulator install + launch smoke (M1 proof leg)` MERGED c036e9fe4b80c8d87fd332a2586627aefea56a98 (2026-12-25T02:25:19Z) · PR run 51707037132 https://github.com/daryllvelonio2-bit/feather-webview/actions/runs/51707037132 (success, pull_request, head 496bf0a486607c1b4df68c2322072dfba568af93; all 10 jobs green incl. `android`) · merged-main push run 51709138450 https://github.com/daryllvelonio2-bit/feather-webview/actions/runs/51709138450 (success @ c036e9f).
- Command: CI `android` job — KVM enabled, `reactivecircus/android-emulator-runner@v2` API-35 x86_64 `pixel_6` (`-no-window -gpu swiftshader_indirect -noaudio -no-boot-anim`): `adb install -r` debug APK → `adb shell am start -W -n org.feather.host/.MainActivity` → `pidof org.feather.host` (`HOST_PROCESS_ALIVE`) → `screencap -p /sdcard/feather-smoke.png` + `adb pull` into `feather-android-lib-<sha>` artifact.
- Result — emulator install + launch smoke VERIFIED on CI emulator: APK installs fresh (-r), MainActivity launches and host process stays alive ≥6 s, smoke screenshot captured to artifact. This closes the "emulator install proof remains" gap noted in the M1 row (E-010/E-012/E-018) as an install/launch leg only.
- NOT verified / no flip: FR-M1 remaining legs — pixel-identical corpus at 1x/2x/3x density (FR-X1 tolerance), touch tap/scroll and IME text entry on emulator, pause/resume lifecycle, app-data-dir persistence, and emulator ≤3 MB engine-idle / ≤20 MB heavy-page budget numbers (PERFORMANCE §3/§4 adapted to Android) — are not evidenced by the smoke script or E-016/E-018. M1 stays `IN_PROGRESS` (cites E-018, E-020), not PASS. W-1852/W-1853/W-1854/W-1855 and the P0 gate pack stay unticked for the same reasons; WORKFLOW-TODO unchanged by this entry.
- F3/D5/X3 audit at original writing (82ea6d0, PRs then OPEN) is superseded by E-021 below — all three since MERGED green. Follow-up: M1 density/IME/pause-resume/data-dir + emulator budgets, then re-evaluate FR-M1 PASS.
- Dashboard at original writing on 82ea6d0: NOT_STARTED 29 · IN_PROGRESS 17 · PASS 19 · WAIVED 1 · DEFERRED 8 (no status changed). Corrected counts after rebase onto 824253e are in E-021 / Dashboard.

### E-021 — 2026-12-25 — F3/D5/D6/X3/M1 — IN_PROGRESS (rebase onto 824253e; merged legs recorded, no PASS flip)

- Rebase: `docs/evidence-m1-tick` head 8a65764 (merge onto 1d0d51e) rebased onto `origin/main` 824253e (PR #28 D6 zoom, PR #31 CI parallel/cache, PR #30 M2 Update). Single docs commit (E-020 M1, renumbered on rebase) replayed; TEST-RECORDS.md conflicts resolved keeping ALL entries (E-015 P4/P5, E-016/E-017, E-018 scroll/GO, E-018 F3, E-019 M2 Update, E-020 M1). Renumber note: this branch's M1 entry was E-019 pre-rebase; now E-020 because main took E-019 for M2 Update (PR #30).
- PR #25 F3 MERGED 1d0d51e — PR CI 51715686671 10/10 SUCCESS; merged-main push 51722245142 SUCCESS. F3 stays IN_PROGRESS (FR-C3 engine blocking shipped; per-site UI/prompts, private-window jar, persistence, public-suffix domains, manual QA open).
- PR #26 D5 MERGED 210aae2 — PR CI 51712999016 10/10. D5 NOT_STARTED→IN_PROGRESS (engine `find_matches`; FR-D3 highlight/count/next-prev find bar + shell E2E open).
- PR #27 X3 MERGED ba3f2ff — PR CI 51713139214 10/10; merged-main push 51715038795 CANCELLED (not cited green). X3 stays IN_PROGRESS (`check-rss.sh` gate shipped; no quiet-machine §3/§4 numbers; FR-X1–X4 open).
- PR #28 D6 MERGED 824253e — PR CI 10/10 SUCCESS; merged-main push 51755930419 IN_PROGRESS at audit (not cited green). D6 NOT_STARTED→IN_PROGRESS (engine zoom 25–500%; fullscreen/new-window, shell E2E + manual, ≤16 ms frame budget open; commit body itself says "D6 stays IN_PROGRESS (no PASS claim)").
- PR #30 M2 MERGED 1f37993 (PR CI 10/10; push 51736348403 SUCCESS) and PR #31 CI MERGED 20dad94 (PR CI 10/10; push 51740742702 SUCCESS) — recorded as fact; M2 stays IN_PROGRESS per E-019 (owner on-device Update tap pending; FR-M2 back-gesture/emulator E2E open).
- NOT verified / left IN_PROGRESS: M1 (FR-M1 corpus/IME/pause-resume/data-dir/budgets), X3 (quiet-machine numbers), F3 (UI/jar/persistence/QA), D5 (find bar/next-prev/highlight + E2E), D6 (full FR-D5 + E2E/manual/frame budget), A10/A11/M3 (ADR-010/011/012 PROPOSED). No row flipped to PASS — FUNCTIONAL-SPEC criteria not fully met by cited evidence for any candidate.
- Dashboard recomputed vs all 74 rows on 824253e + this tick: NOT_STARTED 26 · IN_PROGRESS 20 · PASS 19 · WAIVED 1 · DEFERRED 8 (only D5+D6 changed vs main).

### E-022 — 2026-12-25 — F4 — IN_PROGRESS (P3 HTTPS-only engine leg; CI pending, one

[tool argument clipped when replayed: middle omitted]

ix count assertion — the fixture now filters real HTTP paths and treats the extra entry as TLS proof); eager-TLS `RequestBuilder` unchanged. NOT verified until the follow-up run is green; F4 stays IN_PROGRESS, no PASS claimed.

- Branch: `feat/p3-nextleg3-f4-httpsonly` off `origin/main` 824253e · Runner: CI run 51756625733 (head 9e9a445) https://github.com/daryllvelonio2-bit/feather-webview/actions/runs/51756625733 — fmt/clippy/docs/boundary/heavy-fidelity/size/audit/android green; engine-standalone + tests FAILED on one test only (`net_http.rs` `f4_https_only_upgrades_top_level_http_and_blocks_http_subresources`), fixed test-side in the follow-up commit (fixture counts the engine's TLS ClientHello as a garbage-path request; assertion now filters real HTTP paths). NOT verified until follow-up run is green — **no success claimed**
- Command: GitHub Actions CI (fmt, clippy, engine-standalone, boundary, tests, heavy-fidelity, size, audit, docs, android); local `cargo fmt --all` only (AGENTS.md §2.2 — no local builds/tests/clippy).
- Result (code landed, unverified until CI): `WebViewBuilder::https_only` (default `false`) + `WebView::https_only()`/`set_https_only()` (host-only, runtime-toggleable); `load_url` upgrades top-level `http://` → `https://` before fetching when on (visible in `current_url`/events, host/port/path/query preserved); `fetch_subresource` refuses absolute and resolved-relative plain-`http://` subresources (stylesheets + images, no wire fetch) when on; `load_url_http` refuses https→http downgrade redirects with a visible block page + `Error::Net` when on. Default-off behavior unchanged (http top-level works; https-page mixed content still blocked always). Shell `--https-only` flag maps to the builder field (public API only, E3). New tests: `net_http.rs` `f4_https_only_upgrades_top_level_http_and_blocks_http_subresources`, `f4_https_only_blocks_http_stylesheet_and_image_on_http_page`, `f4_runtime_toggle_and_builder_default`; `api_freeze.rs` pins the new field (twelve fields, default off); shell `parses_f4_https_only_flag`. F4 flipped NOT_STARTED to IN_PROGRESS only (merged dashboard NOT_STARTED 25, IN_PROGRESS 21, total 74) — **no PASS flipped**.
- NOT verified (honest): CI run for this branch, clippy/docs/standalone/boundary jobs, all new tests' execution, a real TLS host satisfying the upgrade (fixture is HTTP-only loopback — the upgrade leg is proven by the refused plaintext fetch + visible https `current_url`, not by a successful TLS load), per-site exceptions/exemption UI, https→http redirect against a live TLS server, and manual QA. No device/emulator verification attempted (code-only leg).
- Follow-up: on green CI, record the run URL in this entry; then a TLS fixture (or local TLS server) proving upgrade-success + downgrade-redirect refusal on the wire, and shell per-site HTTPS-only exceptions before any PASS consideration.

### E-023 — 2026-12-25 — A13 — IN_PROGRESS (dark-mode engine leg; CI pending at writing)

- Branch: `feat/p3-nextleg5-a13-darkmode` off `origin/main` 2c4d105 · Runner: CI run PENDING at commit time (watcher started at PR open; run URL recorded in PR body on green) — **NOT verified, no success claimed**
- Command: GitHub Actions CI (fmt, clippy, engine-standalone, boundary, tests, heavy-fidelity, size, audit, docs, android); local `cargo fmt --all` only (AGENTS.md §2.2 — no local builds/tests/clippy).
- Result (code landed, unverified until CI): `feather_css::ColorScheme` (Light default/Dark) + `parse_stylesheet_with_scheme` — `@media (prefers-color-scheme: light|dark)` (conjoined with width conditions) matches the host scheme, unknown values match neither; `parse_stylesheet` preserved as light back-compat. `feather_webview::ColorScheme` re-export + builder `color_scheme` + `color_scheme()`/`set_color_scheme()` (host-only; runtime switch re-parses retained author CSS + recomputes styles, no refetch); shell `--color-scheme=light|dark`. New tests: feather-css `prefers_color_scheme_matches_active_scheme_only`, feather-webview `a13_color_scheme_builder_switch_and_render`, `api_freeze.rs` twelfth builder field + light-default lock, shell `parses_a13_color_scheme_flag`. A13 flipped `NOT_STARTED → IN_PROGRESS` only (merged dashboard NOT_STARTED 24, IN_PROGRESS 22, total 74) — **no PASS flipped**.
- NOT verified (honest): CI run for this branch, clippy/docs/standalone/boundary jobs, all new tests' execution, both-schemes corpus goldens (A13 Test type), system/OS scheme detection (host supplies the scheme), shell settings UI, and manual QA. No device/emulator verification attempted (code-only leg).
- Follow-up: on green CI, record the run URL in this entry; then both-schemes corpus goldens + host system-scheme detection leg before any PASS consideration.

### E-024 — 2026-12-25 — F5 — IN_PROGRESS (P3 permissions engine leg; CI pending)

- Branch: `feat/p3-nextleg4-f5-permissions` (PR #33) off `origin/main` 824253e, merged onto `origin/main` d4a5f15 (#32 F4 HTTPS-only) · Runner: CI run PENDING at commit time — **NOT verified, no success claimed**
- Command: GitHub Actions CI (fmt, clippy, engine-standalone, boundary, tests, heavy-fidelity, size, audit, docs, android); no local builds/tests/clippy (CI-only verification).
- Result (code landed, unverified until CI): `PermissionPolicy`/`PermissionDecision` (Prompt/Granted/Denied, deny-by-default with prompt, SECURITY §6) keyed by `(origin, permission)`; `WebViewBuilder::permission_policy` + `WebView::request_permission()`/`respond_permission()` (records host verdict) + `permission_decision()`/`set_permission_policy()`; unknown or double-answered ids never grant; grants never leak across origins/permissions. Shell `--permissions=LIST` grants listed permissions to loaded origin only. F5 flipped NOT_STARTED to IN_PROGRESS only (merged dashboard NOT_STARTED 23, IN_PROGRESS 23, total 74) — **no PASS flipped**.
- NOT verified (honest): CI run for this merged head, clippy/docs/standalone/boundary jobs, manual prompt UI, persistence across restarts, and manual QA. No device/emulator verification attempted (code-only leg).
- Follow-up: on green CI, record the run URL here; then shell prompt UI + persistence leg before any PASS consideration.

### E-025 — 2026-12-25 — F4/A9/A13/F5 — IN_PROGRESS (merged legs #32/#34/#35/#33 recorded; no PASS flip)

- Base: `origin/main` 1b6e9bd (fetched fresh; F5 tip). Worktree: `feather-webview-evidence4`, branch `docs/evidence-f4f5a13` (docs-only; no local builds/tests/clippy per AGENTS.md §2.2).
- Command: `gh pr view`/`gh pr checks` + `gh run view <id> --json status,conclusion,headSha,event` for each PR below — only runs `completed`/`success` are cited generically as merged-green; cancelled/superseded pushes are NOT cited.
- PR #32 F4 MERGED d4a5f15 (head 077e29d) — PR CI run 51757789332 https://github.com/daryllvelonio2-bit/feather-webview/actions/runs/51757789332 (completed/SUCCESS, pull_request). Engine leg recorded in E-022 stands; this entry ticks its merged status only. F4 stays IN_PROGRESS: FR-C1/FR-F4 not fully met — TLS-host upgrade success (fixture was HTTP-only loopback; upgrade proven by refused plaintext fetch + visible https `current_url`, not a successful TLS load), https→http redirect against a live TLS server, per-site exceptions UI, and manual QA remain open.
- PR #34 P4 affine MERGED cafba13 (head 061d636) — PR CI run 51760559073 https://github.com/daryllvelonio2-bit/feather-webview/actions/runs/51760559073 (completed/SUCCESS, pull_request). `PaintOp::Transformed` inverse-samples local ops under the composed affine; pure translations keep the byte-identical bounds path; singular affines paint nothing (FUNCTIONAL-SPEC FR-A9). A9 stays IN_PROGRESS: FR-A9 device/pixel legs (corpus at FR-X1 tolerance) and full affine coverage remain open — pixel tolerance not evidenced by the unit/CI legs alone.
- PR #35 A13 MERGED d568bc9 (head ddf15a6) — PR CI run 51761123706 https://github.com/daryllvelonio2-bit/feather-webview/actions/runs/51761123706 (completed/SUCCESS, pull_request). Engine leg recorded in E-023 stands; A13 row citation corrected E-022→E-023/E-025. A13 stays IN_PROGRESS: FR-A13 both-schemes corpus goldens (Test type) and system/OS scheme detection (host supplies the scheme) plus shell settings UI/manual QA remain open.
- PR #33 F5 MERGED 1b6e9bd (head 3f93cd6) — PR CI run 51771210928 https://github.com/daryllvelonio2-bit/feather-webview/actions/runs/51771210928 (completed/SUCCESS, pull_request). Engine leg recorded in E-024 stands; F5 row citation corrected E-023→E-024/E-025. F5 stays IN_PROGRESS: FR-F5 manual prompt UI and persistence across restarts remain open (deny-default engine + `--permissions=LIST` host grants shipped only).
- NOT verified / left IN_PROGRESS: F4 (TLS-upgrade success, live-TLS downgrade refusal, exceptions UI, manual QA), A13 (both-schemes goldens, OS detection, settings UI, manual QA), F5 (prompt UI, persistence, manual QA), A9 (device/pixel corpus legs, full FR-A9), plus A10/A11/M3 (ADR-010/011/012 PROPOSED), M1 (FR-M1 corpus/IME/pause-resume/data-dir/budgets), X3 (quiet-machine numbers). No row flipped to PASS — FUNCTIONAL-SPEC criteria not fully met by cited evidence for any candidate.
- Dashboard recomputed vs all 74 rows on 1b6e9bd + this tick: NOT_STARTED 23 · IN_PROGRESS 23 · PASS 19 · WAIVED 1 · DEFERRED 8 (no status changed by this entry; expected F4/A13/F5/A9 stays known only).

### E-026 — 2026-12-25 — G3 — IN_PROGRESS (P3 text-scaling engine+shell leg; CI pending at writing)

- Branch: `feat/p3-nextleg11-g3-textscale` merged onto `origin/main` edf747e (#36 C6 proxy 6e36d0b + #39 A12 PDF; C6/A12/G3 code all kept, api_freeze 17 fields) · Runner: CI run PENDING at commit time (watcher started at PR open; run URL recorded in PR body on green) — **NOT verified, no success claimed**
- Command: GitHub Actions CI (fmt, clippy, engine-standalone, boundary, tests, heavy-fidelity, size, audit, docs, android); local `cargo fmt --all` only (AGENTS.md §2.2 — no local builds/tests/clippy).
- Result (code landed, unverified until CI): `WebViewBuilder::text_scale` (default 1.0, clamped 1.0–2.0 = ACCESSIBILITY §2 100–200%) + `min_font_size` (default 12.0px, 0 = off) and runtime `WebView::set_text_scale()`/`set_min_font_size()` (clamp/reject mirrors `set_zoom`; non-finite/non-positive leaves value unchanged; floor `<=0`/non-finite → off). Every computed `font_size` is scaled then floored in place on every load (incl. the JS-mutated recompute) and on runtime sets (fresh cascade from the retained stylesheet snapshot + image re-collection, no reload/refetch); `em`/`rem` lengths and line-height follow because layout resolves them against the scaled size. Page zoom (FR-D5) is independent: text scale never moves `zoom` or the CSS viewport width, and vice versa (pinned by tests). A13 `set_color_scheme` recompute re-applies the scale. Shell `--text-scale=F` / `--min-font-size=N` (parse mirrors `--zoom`; applied before load; status line reports `text-scale=`). New tests: `g3_text_scaling.rs` (8 tests: defaults+12px floor on load, clamp/reject, builder-on-load, runtime recompute without reload, floor raise/disable, zoom independence incl. viewport width, scheme-switch survival, painted-area pixel growth of an auto-height box); `api_freeze.rs` seventeen-field builder (14 + C6 proxy + G3 text_scale/min_font_size) + G3/C6 defaults/setter locks; shell `parses_g3_text_scaling_flags`. FUNCTIONAL-SPEC gains FR-G3. G3 flipped `NOT_STARTED → IN_PROGRESS` only (dashboard NOT_STARTED 22, IN_PROGRESS 24, total 74) — **no PASS flipped**.
- NOT verified (honest): CI run for this branch, clippy/docs/standalone/boundary jobs, all new tests' execution, shell E2E, manual QA, high-contrast (`prefers-contrast`) theme leg of G3, per-origin text-scale memory (FR-D5 optional analog — host/shell follow-up), and interaction with reflow at 200% in the FR-X1 pixel corpus. No device/emulator verification attempted (code-only leg).
- Follow-up: on green CI, record the run URL in this entry; then high-contrast leg + shell E2E/manual before any PASS consideration.

### E-027 — 2026-12-25 — B7 — IN_PROGRESS (Web Storage engine+shell leg; CI pending at writing)

- Branch: `feat/p3-nextleg9-b7-webapis` (PR #41, head 0ad712e) merged onto `origin/main` 1f19d88 (includes #43 G3 text scaling, #36 C6 proxy 6e36d0b + #39 A12 PDF edf747e + G1/evidence) · Runner: CI run PENDING at commit time (watcher started at push; run URL recorded in PR body on completion) — **NOT verified, no success claimed**
- Command: GitHub Actions CI (fmt, clippy, engine-standalone, boundary, tests, heavy-fidelity, size, audit, docs, android); local `cargo fmt --all` only (AGENTS.md §2.2 — no local builds/tests/clippy).
- Result (code landed, unverified until CI): `feather-js` `WebStorage`/`StorageArea` origin-partitioned on `DomBridge` + `storage_origin()`; `window.localStorage`/`sessionStorage` (`getItem`/`setItem`/`removeItem`/`clear`/`key`/`length`, WebIDL DOMString coercion); quotas 5M chars/area + 25M total local throw `QuotaExceededError` leaving prior values intact. `feather-webview` seeds bridge per load under page origin, adopts mutations, persists local areas to `<data_dir>/storage/local.json` (schema 1, atomic tmp+rename; corrupt → `.bak` + fresh) on load/eval/close; session never on disk; host `local_storage(origin)`/`session_storage(origin)` views. Shell `--profile=DIR` wires engine `data_dir`. Merge kept C6 proxy + A12 PDF + B7 code; `api_freeze.rs` names all 17 `WebViewBuilder` fields (B7 adds no builder field; G3 text_scale/min_font_size kept) + B7 host-view lock + A12 print lock + G3 locks. B7 flipped NOT_STARTED→IN_PROGRESS only (dashboard NOT_STARTED 21, IN_PROGRESS 25, PASS 19, WAIVED 1, DEFERRED 8, total 74; G3 already IN_PROGRESS on origin/main) — **no PASS flipped**.
- NOT verified (honest): CI run for this merged head, clippy/docs/standalone/boundary jobs, all new tests' execution (`web_storage.rs`, feather-js storage units, shell `parses_b7_profile_flag`), IndexedDB/Workers/WASM sub-APIs, `storage` events, quota-eviction UX, file-backed sessions, UTF-16-exact quota accounting, manual QA. No device/emulator verification attempted (code-only leg).
- Follow-up: on green CI, record the run URL in this entry; then `storage` events + remaining B7 sub-APIs before any PASS consideration.

### E-029 — 2026-12-25 — G4 logical inset/border props follow-up — IN_PROGRESS (lane-6 leg; CI pending)

- Leg: `feat/lane6-nextleg2` on `origin/main` fd3e9ce (#52). Root approach:
  extend `feather-css::logical_physical`/`mapped_declaration` (the merged
  #52 margin/padding mapping) to `inset` (maps to plain physical
  `left`/`right`/`top`/`bottom` ComputedStyle fields) and to border
  logical longhands `border-{inline,block}-{start,end}-{width,style,color}`
  (logical side is infix, not suffix — fixed root cause) plus
  `border-inline`/`border-block`/`border-*-start` shorthands expanded
  then re-tagged logical so cascade position is preserved; physical
  `inset` box shorthand added. Resolved against the element's final
  cascaded `direction`, LTR default.
- Test: `cargo test -p feather-css g4_` — 3 passed (incl. new
  `g4_logical_inset_border_props_map_by_direction`: LTR/RTL inset,
  physical inset shorthand, border logical longhand/shorthand,
  later-physical-wins, bad-value no-panic); `cargo test --workspace`
  green locally; clippy clean on feather-css.
- Row chosen: G4 (IN_PROGRESS, FR-G4 explicitly deferred
  inset-inline/border logical props). Caveat: `border-inline-start:
  nope` follows the existing physical `expand_border_shorthand`
  defaulting (width medium, style none) — no panic, not a new
  validation.
- Status: G4 stays IN_PROGRESS — no PASS claim. Full UAX#9/#29,
  color emoji, IME-composition rendering, vertical writing modes,
  corpus/manual legs remain open. CI pending at writing.

### E-031 — 2026-12-25 — G4 logical float/clear values follow-up — IN_PROGRESS (lane-8 leg; CI pending)

- Leg: `feat/lane8-g4-float-clear` on `origin/main` 67506db (#54 G4 inset
  merged). Root approach: extend `feather-css::mapped_declaration`
  (the #52/#54 mapping) to logical *values* — `float`/`clear:
  inline-start|inline-end` resolve against the element's final
  cascaded `direction` (LTR default; inline-start = left LTR / right
  RTL) before `apply_declaration`, so existing physical
  `Float`/`Clear` computed fields and layout consume them unchanged
  and cascade position (later-physical-wins) is preserved. Physical
  values, `none`, and `both` pass through untouched; `block-start`/
  `block-end` are invalid for float/clear in the horizontal writing
  mode and are dropped (never panic), as are unknown values.
- Test: new `g4_logical_float_clear_values_map_by_direction` in
  `engine/feather-css/src/lib.rs` (LTR/RTL float+clear, inherited RTL,
  direction-after-float source order, physical/`none`/`both`
  pass-through, later-physical-wins, block-*/bad-value no-panic).
  Local check limited to `cargo fmt --all` (AGENTS.md §2.2) — test
  execution is CI-proven only. NOT verified until CI green.
- Row chosen: G4 (already IN_PROGRESS; dashboard unchanged at
  NOT_STARTED 20 · IN_PROGRESS 26 · PASS 19 · WAIVED 1 · DEFERRED 8,
  total 74). E-030 is held by open PR #49 (E2 IPC), so this leg is
  E-031. Open PRs #55 (D5), #51 (C5), #49 (E2), #44 (E3/H3) untouched.
- Status: G4 stays IN_PROGRESS — no PASS claim. Full UAX#9/#29,
  color emoji, IME-composition rendering, vertical writing modes,
  corpus/manual legs remain open. CI pending at writing.

### E-033 — 2026-12-25 — C3 cache-hit speedup — IN_PROGRESS (lane-10 leg; CI pending)

- Leg: `feat/lane10-nextleg` on `origin/main` af13794 (#51 C5 merged);
  rebased by merge onto `origin/main` 9bf6caa (#59 G5 merged) — only
  `CHANGELOG.md` conflicted (C3 entry unioned with G5 entry); all
  main G5/E5/E2/C5/E3/G4 code (flags/api_freeze) auto-merged intact.
  Prior CI run 51860776134 SUCCESS was for pre-rebase head 2296d33
  and is NOT cited for the rebased head.
  Root approach: make the `feather-net` HTTP-cache serving path
  allocation-free and single-pass with byte-identical observable
  behavior — `Response::header` compares names in place (was a
  lowercased `String` allocation per call); `Cache-Control` parsing
  borrows `&str` tokens via `cache_control_directives` /
  `cc_directive_value` / `cc_has` / `cache_control_has_token`
  (was one `String` per directive on every lookup/store check);
  `vary_matches` compares captured secondary values in place (was a
  rebuilt allocating vector per candidate entry); `HttpCache::get`
  finds the hit + kept stale-validator entry and compacts stale
  entries in one pass with incremental byte accounting (was
  position+retain+recompute+position — four scans and a full recount
  per lookup; `remove_url` likewise, `recompute_bytes` deleted);
  `parse_http_date` month matching is byte-wise case-insensitive and
  the asctime branch reads borrowed tokens (was lowercased `String`
  + `Vec` collect). Lossless optimization only (PERF §1.1a / FR-X2):
  no pixel or behavior change; no public API change.
- Test: new unit tests in `engine/feather-net/src/lib.rs` pinning
  scanner semantics (`cache_control_token_scanner_matches_whole_directives`,
  `cache_control_borrowed_directives_parse_like_before`,
  `cache_request_no_store_scanner_covers_request_forms`,
  `response_header_is_case_insensitive_without_allocation`,
  `month_number_matches_case_insensitive_prefixes`,
  `parse_http_date_formats_unchanged` (IMF/RFC850/asctime identical),
  `fresh_until_and_cacheable_cc_behavior_unchanged`,
  `vary_matches_in_place_preserves_captured_semantics`); existing
  `engine/feather-net/tests/http_cache.rs` fixture suite pins hit /
  eviction / revalidation behavior unchanged. New nightly Criterion
  bench `benches/benches/cache_hit.rs` (worst-case full 256-entry
  scan; asserts every iteration is a cache hit and the network hit
  counter does not move) wired into the nightly `bench-smoke` job.
  Local check limited to `cargo fmt --all` (AGENTS.md §2.2) — test
  execution and bench numbers are CI-proven only. NOT verified until
  CI/nightly green.
- Row chosen: C3 (already IN_PROGRESS via E-028; dashboard on
  9bf6caa: NOT_STARTED 17 · IN_PROGRESS 29 · PASS 19 · WAIVED 1 ·
  DEFERRED 8, total 74 — unchanged by this rebase; C3 was already
  IN_PROGRESS). E-030
  is held by open PR #49 (E2 IPC) and E-032 by open PR #55 (D5
  find-cursor), so this leg is E-033. Open PRs #49/#55/#57 untouched
  (this leg touches `feather-net` + `benches/` + nightly only).
- Status: C3 stays IN_PROGRESS — no PASS claim. HTTP/2 transport,
  disk cache, compression negotiation, a quiet-machine bench run,
  and manual QA remain open. CI pending at writing.

### E-028 — 2026-12-25 — C3 — IN_PROGRESS (memory HTTP cache leg; CI pending at writing)

- Branch: `feat/p3-nextleg10-c3-cache` off `origin/main` 13ca0a3 (fetched fresh; #38 tip, #37 G1 merged) · Runner: CI run PENDING at commit time (watcher started at PR open) — **NOT verified, no success claimed**
- Command: GitHub Actions CI (fmt, clippy, engine-standalone, boundary, tests, heavy-fidelity, size, audit, docs, android); local `cargo fmt --all` only (AGENTS.md §2.2 — no local builds/tests/clippy).
- Result (code landed, unverified until CI): bounded in-memory RFC 9111-subset `HttpCache` in `feather-net` (`Loader` initial-URL lookup/store of final responses only; explicit freshness `max-age`/`s-maxage`/future `Expires`/heuristic `Last-Modified`; storable 200/301/404/410; `no-store`/`no-cache`/`private`/`Authorization`/`Vary: *` never stored or served; `Vary` secondary keys; `Set-Cookie` stripped from stored copies; LRU 256 entries / 16 MiB defaults, `0` disables; stale refetched without revalidation; `Response::from_cache`). `feather-webview` builder `cache_max_entries`/`cache_max_bytes` + `cache_max_entries()`/`set_cache_max_entries()`/`clear_cache()` (host-only); shell `--no-cache` clears before load. New tests: `engine/feather-net/tests/http_cache.rs` (14 fixture tests), shell `parses_c3_no_cache_flag`, `api_freeze.rs` C3 builder-field lock. C3 flipped `NOT_STARTED → IN_PROGRESS` only (dashboard on origin/main d57ad88: NOT_STARTED 21, IN_PROGRESS 25 before this leg; C3 IN_PROGRESS under this leg → NOT_STARTED 20, IN_PROGRESS 26, PASS 19, WAIVED 1, DEFERRED 8, total 74) — **no PASS flipped**: HTTP/2, disk cache, revalidation/ETag conditionals, and cache bench numbers remain open per FR-C3.
- NOT verified (honest): CI run for this branch, clippy/docs/standalone/boundary jobs, all new tests' execution, HTTP/2 transport, disk persistence, `ETag` revalidation, and manual QA. No device/emulator verification attempted (code-only leg). In-flight PRs untouched: #36 C6 proxy (OPEN, head 7f2d233), #39 A12 PDF, #41 B7 storage.
- Rebase 2026-12-25 onto `origin/main` d57ad88 (#41 B7 Web Storage + #43 G3 text scaling + #36 C6 proxy + #39 A12 PDF merged; kept ALL: E-022 F4, E-023 A13, E-024 F5, E-025 merged legs, E-026 G3, E-027 B7 — C3 renumbered E-026→E-028 here): conflicts unioned in `WebViewBuilder` (C3 cache caps + G3 text_scale/min_font_size; Debug + `WebView` fields + `from_builder` already unioned), `api_freeze.rs` (21-field lock: 17 + C3 caps; C3+G3 asserts), shell (`--no-cache` clear + G3 `--text-scale`/`--min-font-size` application kept together; `parses_c3_no_cache_flag` + `parses_b7_profile_flag` both kept), and `CHANGELOG.md` (C3 E-028 + G3 + B7). B7 `--profile`/storage code auto-merged intact. C3 stays **IN_PROGRESS** — no PASS claimed; follow-up CI **NOT verified**.

### E-030 — 2026-12-25 — E2 — IN_PROGRESS (IPC engine+shell leg; CI pending at writing)

- Branch: `feat/p3-nextleg17-e2-ipc` off `origin/main` a200c8b (#47 D7 merged; #44 E3/H3, #45 D4, #48 G3-followup in flight and untouched) · Runner: CI run PENDING at commit time (background watcher started at PR open) — **NOT verified, no success claimed**
- Command: GitHub Actions CI (fmt, clippy, engine-standalone, boundary, tests, heavy-fidelity, size, audit, docs, android); local `cargo fmt --all` only (AGENTS.md §2.2 — no local builds/tests/clippy).
- Result (code landed, unverified until CI): `feather-js` grows `window.feather.invoke(method, args)` (JSON args via `JSON.stringify`, `undefined`→`null`, Promise settled by host answer; resolver stashed per-id) queueing `(id, method, args_json)` on the bridge (1024-cap, shared monotonic ids) and `window.feather.onInvoke(handler)` registration; host→JS pushes queue until a handler registers and flush in order (`BoaEngine::deliver_pending_ipc`). `feather-webview` drains invokes after load/`eval`/event-loop turn (exactly once), forwards `WebViewEvent::Ipc` **only** when the method is both registered (`register_ipc_handler`) and F2-granted (`SandboxPolicy`, default-deny), records pending ids, and rejects unknown/denied with -32601 / oversize (>16 MB) with -32600 without forwarding; `respond_ipc(id, Ok/Err)` queues resolve/reject delivery on the next turn (unknown ids no-op; oversize results reject -32600); `invoke_from_page` gains the same 16 MB refusal; `invoke_handler` now queues a real push (previously emit+`Null` stub) delivered to `onInvoke`. Shell `--ipc` grants `host.echo` + registers the handler (public API only). New tests: `engine/feather-webview/tests/ipc_events.rs` (7 tests: granted forward, policy-deny, unknown -32601, resolve, error reject, onInvoke push, oversize refusal), `api_freeze.rs` E2 registry lock, shell `parses_e2_ipc_flag`. E2 flipped `NOT_STARTED → IN_PROGRESS` only (dashboard on origin/main a200c8b: NOT_STARTED 20, IN_PROGRESS 26 before this leg; E2 IN_PROGRESS under this leg → NOT_STARTED 19, IN_PROGRESS 27, PASS 19, WAIVED 1, DEFERRED 8, total 74) — **no PASS flipped**: shell echo E2E/manual QA, handler-result-schema validation, and `postMessage`-shaped aliases remain open per FR-E1/API-SPEC §3.
- NOT verified (honest): CI run for this branch, clippy/docs/standalone/boundary jobs, all new tests' execution, Boa `JSON.stringify` fidelity for exotic args (cycles/BigInt/symbols degrade to `null`), shell E2E/manual QA. No device/emulator verification attempted (code-only leg). In-flight PRs untouched: #44 E3/H3 console, #45 D4 history, #48 G3 high-contrast.
- **CI failure fix 2026-12-25 (run 51802515707: clippy/engine-standalone/tests FAILED; fmt/boundary/heavy-fidelity/size/audit/docs/android SUCCESS; failed-log fetch unavailable — `zip: not a valid zip file`, causes from code audit):** (1) `value_to_json` object read-back used JS `ToString` (`[object Object]`) instead of `JSON.stringify` → object evals (`__v`/`__push`/`__err`) corrupted; now routes objects/arrays through `js_value_to_json_text`. (2) Tests hardcoded `respond_ipc(1)` but bridge ids share the timer seq (never guaranteed 1) → promises never settled; added id-independent `respond_ipc_result`/`pending_ipc_ids`/`pending_ipc_method` + `set_on_event`, tests settle by method. (3) `invoke_handler` dropped the frozen `WebViewEvent::Ipc` emit in JS builds → restored emit (all builds) + JS push. (4) Shell `--ipc` registered `host.echo` but never answered → now records args via event sink and settles pending invokes after load. (5) `ipc_events.rs` clippy allow moved to crate-root `#![allow(...)]` (integration crates ignore `#![cfg_attr(test,…)]`). E2 stays **IN_PROGRESS**, no PASS; follow-up CI NOT verified. Working tree also restored truncated `TEST-RECORDS.md` (524 lines, disk truncation) from HEAD before push.
- Rebase 2026-12-25 onto `origin/main` 736bc7a (#56 G4 float/clear + #44 E3/H3 console merged): conflicts unioned in `DomBridge` (E2 IPC queues + E3 console queue), `install_dom` (E2 `window.feather`/`window` + E3 `console` object), and `run_event_loop_turn` (E2 IPC drain/deliver two-turn + E3 console drain); `TEST-RECORDS.md` dashboard recomputed (18/28 on 736bc7a + E2 → 17/29), E2/E3 rows unioned, E-030 E2 and E-029 E3/H3 both kept. E2 stays **IN_PROGRESS** — no PASS claimed; follow-up CI **NOT verified**.

### E-032 — 2026-12-25 — D5 — IN_PROGRESS (find cursor engine+shell leg; CI pending at writing)

- Branch: `feat/p3-lane7-d5-findcursor` off `origin/main` f9b2701 (#50 A9 two-arg skew/grad angles on top of #52 G4 logical props; fetched fresh) · Runner: CI run PENDING at commit time (watcher started at PR open) — **NOT verified, no success claimed**
- Command: GitHub Actions CI (fmt, clippy, engine-standalone, boundary, tests, heavy-fidelity, size, audit, docs, android); local `cargo fmt --all` only (AGENTS.md §2.2 — no local builds/tests/clippy).
- Result (code landed, unverified until CI): engine find cursor (FR-D3 count/next-prev/stateful selection, previously the explicitly open leg) — `WebView::find(query)` runs the existing case-insensitive non-overlapping scan, selects index 0 when matches exist, and returns `FindResults { matches, current }` (`total()`/`current_match()` helpers); `find_step(backward)` advances/retreats with wraparound at both ends (no keyboard trap, mirroring G1 `move_focus`); `find_current()` revalidates against a fresh scan so a JS-DOM-mutation-stranded selection clamps to the last live match or clears when none remain (never a stale index); `clear_find()` drops the cursor; the cursor resets on every load and on `close` (mirroring the G1 focus reset). Closed webviews read as empty. Shell `--find=` now prints offsets plus `find: I of N` (0 of N when nothing is selected); `--find-next`/`--find-prev` step the selection before printing (both together = usage error exit 2, never silently picking a direction). New tests: `find_in_page.rs` +5 (first-selection + count, step + wrap both ends, clear-then-step-empty, load-resets-cursor, mutation-shrink clamps/clears), shell `parses_d5_find_flags`. D5 stays **IN_PROGRESS** — no PASS claimed, no status flip (dashboard vs 74 rows: NOT_STARTED 20 · IN_PROGRESS 26 · PASS 19 · WAIVED 1 · DEFERRED 8, unchanged — D5 already IN_PROGRESS via E-021). Highlight painting of all/selected matches, the windowed find bar UI, shell E2E and manual QA remain open per FR-D3.
- NOT verified (honest): CI run for this branch, clippy/docs/standalone/boundary jobs, all new tests' execution, highlight painting, windowed find bar, shell E2E, manual QA. No device/emulator verification attempted (code-only leg). Open PRs untouched: #54 G4 inset/border, #53 C3 revalidation, #51 C5 downloads, #49 E2 IPC, #44 E3 console.
- Follow-up: on green CI, record the run URL in this entry; then highlight-all painting + windowed find bar before any PASS consideration.
(Rebase 2026-12-25 onto origin/main 953d516 (#49 E2 IPC merged): E-032 D5 kept after E-030 E2; D5 stays IN_PROGRESS — no PASS claimed; follow-up CI NOT verified.)
### E-034 — 2026-12-25 — D5 — IN_PROGRESS (find scan speedup leg; CI pending at writing)

- Branch: `feat/lane12-speedup` off `origin/main` 9bf6caa (#59 G5 i18n merged), rebased by merge onto `origin/main` 2b292e0 (#61 paint-perf + #58 C3-perf merged; conflicts unioned in `.github/workflows/nightly.yml`/`CHANGELOG.md`/`benches/Cargo.toml` — both `find_matches` + `cache_hit` benches kept; E-033→E-034 renumber after main C3-perf E-033) · Runner: CI run PENDING at commit time — **NOT verified, no success claimed**
- Command: GitHub Actions CI (fmt, clippy, engine-standalone, boundary, tests, heavy-fidelity, size, audit, docs, android); local `cargo fmt --all` only (AGENTS.md §2.2 — no local builds/tests/clippy).
- Result (code landed, unverified until CI): lossless speedup of the D5 find scan (FR-X2) — `find_in_page` compares candidate windows in place via `eq_ignore_ascii_case` instead of allocating `text.to_ascii_lowercase()` per text node and `tag.to_ascii_lowercase()` per element per query; skip-tag checks are in-place folds. The find cursor drops its never-read `Vec<FindMatch>` snapshot (`find`/`find_step` cloned the full result vector on every call) and stores only `(trimmed query, selected index)`; `find_current`/`find_step` already re-scanned live, so revalidation/clamp/clear semantics are unchanged. New tests: `find_in_page.rs` +2 (multibyte byte-exact offsets incl. `café CAFÉ`, mixed-case `<SCRIPT>` skip). New nightly Criterion bench `benches/benches/find_matches.rs` (256 miss-heavy paragraphs + 3 trailing hits; asserts the hit count every iteration). FUNCTIONAL-SPEC FR-D3 gains the speedup-leg note. D5 stays **IN_PROGRESS** — no PASS claimed, no status flip (dashboard vs 74 rows: NOT_STARTED 17 · IN_PROGRESS 29 · PASS 19 · WAIVED 1 · DEFERRED 8, unchanged — D5 already IN_PROGRESS via E-021/E-032).
- NOT verified (honest): CI run for this branch, clippy/docs/standalone/boundary jobs, all new/existing tests' execution, bench numbers (nightly only — no before/after median claimed in this PR), highlight painting, windowed find bar, shell E2E, manual QA. No device/emulator verification attempted (code-only leg). Main #58 C3-perf (E-033) + #61 paint-perf kept intact on merge.
- Follow-up: on green CI, record the run URL in this entry; compare nightly `find_matches` medians before/after merge; then highlight-all painting + windowed find bar before any PASS consideration.

### E-035 — 2026-12-25 — A12 — IN_PROGRESS (lane-19 PDF num-emission perf; CI fix for run 51864994021 — CI pending at writing)

- Branch: `feat/perf-nextleg30-lane19` (PR #68, head 447352e) · Runner: CI run PENDING at commit time (watcher started at push) — **NOT verified, no success claimed**
- Command: GitHub Actions CI (fmt, clippy, engine-standalone, boundary, tests, heavy-fidelity, size, audit, docs, android); local `cargo fmt --all` only (AGENTS.md §2.2 — no local builds/tests/clippy).
- **CI failure fix 2026-12-25 (run 51864994021 at 447352e: clippy/engine-standalone/tests FAILED, root causes from job logs 160348592868/160348592860/160348592806):** (1) clippy `-D warnings` failed on `unused import: std::fmt::Write` at `engine/feather-paint/src/pdf.rs:51` — the inner import shadowed nothing needed (`write!` into `io::Cursor` resolves via the top-level `std::io::Write`); removed the inner import. (2) `pdf::tests::push_num_matches_legacy_formatting` panicked at `pdf.rs:686`: `push_num(-0)` emitted `-0` (left) vs expected `0` (right) — `-0.00` trimmed to `-0`, which slipped past the empty/`-` → `0` fallback; now `-0` also normalizes to `0`. Same single test failure caused both the tests and engine-standalone job failures. A12 stays **IN_PROGRESS**, no PASS flipped; follow-up CI **NOT verified**.
- NOT verified (honest): follow-up CI run for this fix, clippy/docs/standalone/boundary jobs, all tests' execution, `--print-pdf` CLI leg, and manual QA. No device/emulator verification attempted (code-only leg).
- Follow-up: on green CI, record the run URL in this entry; `--print-pdf` CLI + A12 criteria before any PASS consideration.

### E-036 — 2026-12-26 — X3 — IN_PROGRESS (lane-27 CSS cascade borrowed-declarations perf; CI pending at writing)

- Branch: `feat/perf-lane27-text-layout` off `origin/main` 2da85e7 (lane 25 #74) · Runner: CI run PENDING at commit time — **NOT verified, no success claimed**
- Command: GitHub Actions CI (fmt, clippy, engine-standalone, boundary, tests, heavy-fidelity, size, audit, docs, android); local `cargo fmt --all` only (AGENTS.md §2.2 — no local builds/tests/clippy).
- Result (code landed, unverified until CI): lossless speedup of `feather-css::compute_styles` (FR-X2) — cascade winners borrow `&Declaration` instead of cloning per selector match (inline decls held in a per-element Vec), `mapped_declaration` split into borrowed `mapped_property_value` (`Cow` property + `&str` value; owned copy kept for compat), inheritance copies scalar fields directly (no full parent `ComputedStyle` clone + format!-then-reparse per element), and the tag is borrowed for `ua_display`. Cascade/specificity/order, inheritance set, logical mapping, and computed values unchanged. New pin test `lane27_compute_styles_borrowed_cascade_lossless` (author-!important beats inline, rtl logical margin/float mapping, inherited font-size/visibility, inline-beats-author). X3 stays **IN_PROGRESS** — no PASS claimed, no status flip (dashboard vs 74 rows unchanged: NOT_STARTED 16 · IN_PROGRESS 30 · PASS 19 · WAIVED 1 · DEFERRED 8).
- NOT verified (honest): CI run for this branch, clippy/docs/standalone/boundary jobs, all new/existing tests' execution, bench/RSS numbers (no before/after median claimed), screenshot fidelity (FR-X1), and manual QA. No device/emulator verification attempted (code-only leg).
- Follow-up: on green CI, record the run URL in this entry; compare `compute_styles` medians before/after if a bench leg is added; X3 quiet-machine budgets (≤3 MB idle RSS, 0% idle CPU, &lt;100 ms cold start, heavy-page ≤20 MB) before any PASS consideration.
- Clippy fix 2026-12-26 (run 51871510596 FAILED, head 0f87d09): clippy `-D warnings` error `function mapped_declaration is never used` (lib.rs:3496) — the compat wrapper kept by lane 27 had no callers after `compute_styles` moved to `mapped_property_value`. Deleted the dead wrapper (no behavior change; it only re-materialized the borrowed pair). X3 stays **IN_PROGRESS** — follow-up CI **NOT verified**, no PASS claimed.
### E-037 — 2026-12-26 — A2/A6/G4/X3 — IN_PROGRESS (lane-29 DOM/text allocation leg; CI pending at writing)

- Branch: `lane29-perf-usability` off `origin/main` 2da85e7 (#74 lane-25 merged) · Runner: CI run PENDING at commit time (watcher started at push) — **NOT verified, no success claimed**
- Command: GitHub Actions CI (fmt, clippy, engine-standalone, boundary, tests, heavy-fidelity, size, audit, docs, android); local `cargo fmt --all` only (AGENTS.md §2.2 — no local builds/tests/clippy).
- Result (code landed, unverified until CI): lossless allocation cuts with byte-identical observable behavior (PERFORMANCE §1.1a / FR-X2) — (1) `feather-dom` `dump()` streams into one pre-sized `String` (was one `format!` per node/attribute plus `"  ".repeat(depth)` per node; depth indent, doctype/element/attr/text `{:?}`/comment shapes unchanged, pinned byte-exact by `lane29_dump_and_clone_without_listeners_lossless`); `clone_without_listeners()` pre-sizes arena+listeners to source length (was `Self::new()` + clear + push growth; payload clones, version, and empty-listener semantics unchanged, clone dispatch verified listener-free in the same test). (2) `feather-text` `Glyph.alpha` is now `Arc<[u8]>`: cache hit returns a header-only clone and insert aliases the returned glyph's allocation (`Arc::ptr_eq` pinned) instead of deep-copying the mask `Vec<u8>` on every call/insert; metrics, mask bytes, byte-cap eviction, and the `g.alpha[i]` paint call site are unchanged (`PartialEq` compares mask bytes). `directional_runs`/`grapheme_clusters` pre-size each run/cluster `String` to the input length (was per-char `to_string`; neutral-attachment, visual-order reversal, ZWJ/combining folding, and the leading-joining-char fallback unchanged, pinned by `lane29_glyph_cache_and_runs_lossless`). No public API shape change beyond the `alpha` field type (all in-repo call sites compile through slice deref/indexing). Rows A2/A6/G4 already PASS/IN_PROGRESS respectively on main (A2 PASS via E-003, A6 PASS via E-007, G4 IN_PROGRESS via E-015/E-029/E-031) and X3 IN_PROGRESS via E-021 — **no row flipped, no PASS claimed, dashboard unchanged** (NOT_STARTED 16 · IN_PROGRESS 30 · PASS 19 · WAIVED 1 · DEFERRED 8, total 74). Open lane 26/27/28 PRs (#75/#76/#77) untouched — this leg touches only `feather-dom` + `feather-text`, disjoint from their `feather-webview`/`feather-css`/`feather-net` files.
- NOT verified (honest): CI run for this branch, clippy/docs/standalone/boundary jobs, all new/existing tests' execution, bench/RSS numbers (no before/after median claimed), full UAX#9/#29, color-emoji rendering, IME-composition rendering, and manual QA. No device/emulator verification attempted (code-only leg).
- CI fix 2026-12-26 (run 51872216951, 9/10 jobs SUCCESS incl. tests; clippy FAILURE): `clippy::write_with_newline` at `feather-dom:522` (`write!(out, "{text:?}\n")`) — changed to `writeln!(out, "{text:?}")`, byte-identical output. **Follow-up CI run 51872861268 SUCCESS (all 10 jobs: fmt, clippy, engine-standalone, boundary, tests, heavy-fidelity, size, audit, docs, android) — https://github.com/daryllvelonio2-bit/feather-webview/actions/runs/51872861268** at head a319774. Rows stay IN_PROGRESS — no PASS claimed.
- CI fix 2026-12-26 (run 51873386123 at b15f3a0, tests FAILED; other jobs green at last check): `tests::lane29_glyph_cache_and_runs_lossless` panicked at `engine/feather-text/src/lib.rs:576`: `assertion failed: Arc::ptr_eq(&first.alpha, &again.alpha)` — the test binary runs tests in parallel over the one global glyph cache, so a concurrent `glyph('A',16.0,false)` call (e.g. `fontdue_advances_and_glyph_masks`) could miss, rasterize, and its insert unconditionally overwrote the entry, orphaning `first`'s allocation (and double-counting the byte cap on overwrite). Fix: the insert path now re-checks the cache under the lock and returns the existing entry's clone instead of overwriting — every caller for a key shares one mask allocation; metrics/mask bytes unchanged (same font+key, FR-X2). **Follow-up CI NOT verified.** Rows stay IN_PROGRESS — no PASS claimed.
- Follow-up: on green CI, record the run URL in this entry (done above); compare any nightly medians post-merge; then remaining G4/A6 legs before any PASS consideration for G4/X3.

### E-037 — 2026-12-26 — A1/X3 — PASS-row perf follow-up, X3 stays IN_PROGRESS (lane-31 allocation-free character-reference decoding; CI pending at writing)

- Branch: `perf/lane31-fresh` off `origin/main` bcfe6eb (#76 lane-27 css merged) · Runner: CI run PENDING at commit time — **NOT verified, no success claimed**
- Command: GitHub Actions CI (fmt, clippy, engine-standalone, boundary, tests, heavy-fidelity, size, audit, docs, android); local `cargo fmt --all` only (AGENTS.md §2.2 — no local builds/tests/clippy).
- Result (code landed, unverified until CI): lossless speedup of HTML character-reference decoding (FR-A1/FR-X2) — `feather-html::decode_reference` previously allocated a one-char `String` per reference (`ch.to_string()`) plus a digit `String` collected and re-parsed (`u32::from_str_radix`/`parse`) and a name `String` per named reference, on every `&…;` in text, attribute values (quoted + unquoted), and RCDATA. It now returns the decoded `char` directly (callers `out.push(text)`), folds numeric digits into a saturating `u64` in the same pass that scans them (overflow past `char::MAX` freezes the accumulator, so arbitrarily long hostile digit runs still map to U+FFFD exactly as the old `u32` parse-overflow path did — never wraps into a valid codepoint), and probes the named-reference table through a 7-byte stack buffer (7 = longest table name, `epsilon`; longer names cannot match and skip the copy). Observable bytes unchanged: consumed counts, NUL/surrogate/out-of-range → U+FFFD, missing-semicolon numeric decoding, unknown-name literal fallthrough. New pin tests: `lane31_reference_decoding_is_allocation_free_and_lossless` (named incl. 7-char `epsilon`, over-long names, decimal/hex/capital-hex, NUL/surrogate/out-of-range, 35-digit + 40-hex overflow → U+FFFD, missing-semicolon, quoted/unquoted attribute values, RCDATA title) + `lane31_direct_decode_reference_pins` (direct `consumed` contract). A1 stays **PASS** (no status change — perf follow-up only, E-003 stands); X3 stays **IN_PROGRESS** — no PASS claimed, no status flip, dashboard unchanged (NOT_STARTED 16 · IN_PROGRESS 30 · PASS 19 · WAIVED 1 · DEFERRED 8, total 74).
- NOT verified (honest): CI run for this branch, clippy/docs/standalone/boundary jobs, all new/existing tests' execution, bench numbers (no before/after median claimed — allocation removal is structural), WPT `html/` subset re-run, fuzz corpus. No device/emulator verification attempted (code-only leg). Open PRs untouched: #76 lane-27 CSS cascade (now merged bcfe6eb), #78 lane-29 dom/text.
- Follow-up: on green CI, record the run URL in this entry; then X3 quiet-machine idle/heavy-page numbers before any X3 PASS consideration.
- Fix 2026-12-26 (run 51874449121 FAILED, head b085b3f; engine-standalone + tests jobs, same single test): `lane31_direct_decode_reference_pins` panicked at lib.rs:1355 — left `(Some('😀'), 9)` vs right `(Some('😀'), 11)`. Root cause: test arithmetic, not decoder — `&epsilon;` is 9 chars and `&#x1F600;` is 9 chars (`&`,`#`,`x`,5 hex digits,`;`), so consumed for the numeric ref is 9 (not 11) and following refs start at 18/27 (not 20/29; trailing `&` is index 27 in the 28-char string). Corrected assertions to `(Some('\u{1F600}'), 9)`, starts 18 and 27. Decoder unchanged. Rebased onto `origin/main` bcfe6eb (#76 lane-27); CHANGELOG/TEST-RECORDS conflicts unioned (lane-27 E-036 kept, lane-31 renumbered E-036→E-037), FUNCTIONAL-SPEC E-036 ref updated to E-037. X3 stays **IN_PROGRESS** — follow-up CI **NOT verified**, no PASS claimed.

### E-029 — 2026-12-25 — E3/H3 — IN_PROGRESS (console-capture engine+shell leg; CI pending at writing)

- Branch: `feat/p3-nextleg12-e3-console` rebased onto `origin/main` 524737a (#42 C3 cache; keeps #36 C6, #39 A12, #41 B7, #43 G3, #42 C3) · Runner: CI run PENDING at commit time (watcher started at PR open; run URL recorded in PR body on completion) — **NOT verified, no success claimed**
- Command: GitHub Actions CI (fmt, clippy, engine-standalone, boundary, tests, heavy-fidelity, size, audit, docs, android); local `cargo fmt --all` only (AGENTS.md §2.2 — no local builds/tests/clippy).
- Result (code landed, unverified until CI): page `console.log/info/warn/error/debug` (args space-joined via Boa `display()`, `debug`→Log) queues on `feather_js::DomBridge` (1024-entry / 16 Ki chars per message caps, oldest dropped) via natives installed in `install_dom`; `WebView` drains after page-script load, host `eval`, and `run_event_loop_turn`, forwarding each as `WebViewEvent::Console` in emission order exactly once (FR-E2, API-SPEC §1). Page-script errors additionally queue a Console error (`page script failed: …`) while the load still finishes (FR-B1). JS-disabled pages emit nothing (FR-B5). Shell `--console` prints `level: text` lines (public API only). New tests: feather-js `console_calls_queue_level_and_joined_text`, `console_queue_is_capped_and_text_truncated`; `feather-webview/tests/console_events.rs` (load-order + Started/Finished ordering, eval drain-once, script-error-still-finishes, timer forwarding, no-JS silence); shell `parses_e3_console_flag`. E3 + H3 flipped NOT_STARTED→IN_PROGRESS only (dashboard on origin/main 524737a: NOT_STARTED 20, IN_PROGRESS 26 before this leg; E3+H3 IN_PROGRESS under this leg → NOT_STARTED 18, IN_PROGRESS 28, PASS 19, WAIVED 1, DEFERRED 8, total 74) — **no PASS flipped**.
- NOT verified (honest): CI run for this branch, clippy/docs/standalone/boundary jobs, all new tests' execution, object-format fidelity of `display()` for exotic values (symbols/objects print in Boa display form, not JSON), console pane / dev-overlay UI, host callback `panic` safety, and manual QA. No device/emulator verification attempted (code-only leg).
- Follow-up: on green CI, record the run URL in this entry; then shell console pane / dev-error overlay + release-mode panic-text audit before any PASS consideration.
- Rebase 2026-12-25 onto `origin/main` 524737a (#42 C3 cache merged; kept ALL: E-022 F4, E-023 A13, E-024 F5, E-025 merged legs, E-026 G3, E-027 B7, E-028 C3 — E3/H3 renumbered E-026→E-029 here): conflicts unioned in `DomBridge` (B7 storage fields/methods + E3 console queue), `install_dom` (B7 storage views + E3 console object), `WebView` load path (B7 adopt+persist + E3 drain), `CHANGELOG.md` (C3 E-028 + G3 + B7 + E3/H3 E-029), and dashboard here. E3/H3 stay **IN_PROGRESS** — no PASS claimed; follow-up CI **NOT verified**.
- Rebase 2026-12-25 onto `origin/main` aaac7a1 (#45 D4 history/bookmarks + #48 G3 high-contrast merged; pre-rebase CI run 51798692700 SUCCESS): conflicts unioned in shell `main.rs` (D4 --history/--bookmarks/--bookmark + E3 --console; builder D7-eff locale/theme + G3 contrast + E3 on_event sink), `TEST-RECORDS.md` dashboard header (aaac7a1 20/26 → E3/H3 IN_PROGRESS → 18/28). E3/H3 stay **IN_PROGRESS** — no PASS claimed; follow-up CI **NOT verified**.

§F rows mirror the WORKFLOW-TODO phase-gate packs (W-1749/W-1756/W-1763/
W-1770/W-1777/W-1784) and the ROADMAP exit criteria; where a pack lists a
leg (e.g. "F1 SOP leg", "E1 load_url") only that leg must be PASS at that
phase — the row flips fully PASS when its latest leg passes.

**Records audit 2026-12-25 (docs/records-tick) — dashboard correction only,
no PASS flipped (superseded in part by E-016/E-017 below; counts still stand):** recount of the 74 rows on origin/main
gives NOT_STARTED 40 · IN_PROGRESS 6 · PASS 19 · WAIVED 1 · DEFERRED 8;
the dashboard previously said NOT_STARTED 38 (total still 74 by arithmetic
error), so NOT_STARTED is corrected to 40. No §E entry on main justifies
flipping B1–B4/B6 (PR #15 merged Boa code + green CI run 51674539752, but
its squash commit ac68caf touched no TEST-RECORDS.md and no E-entry was
added — rows stay NOT_STARTED here until a follow-up records E-evidence
with commit + observed results per criteria), X3 (PR #14 merged the
honest idle-RSS harness + green run 51643740147, but no new RSS number is
recorded in §E or benches/results/ — X3 stays IN_PROGRESS per E-010/E-011),
M1/M2/D1–D3 (E-012/E-014 APK-assemble legs only; emulator proof still
pending), or the P4 rows on open PR #19 (E-015 exists only on
feat/p4-hardening, CI red at audit time — not on main). PR #18 (open,
nav fix) and PR #12 (open, emulator smoke) likewise add no main evidence.
Phase gates P0–P5 therefore stay NOT_STARTED (see §F below); WORKFLOW-TODO
packs W-1749..W-1784 stay unticked for the same reasons.

## §F. Phase gates (from ROADMAP.md — gate = all rows of the phase PASS)

| Phase | Gate (rows that must be PASS) | Status |
|---|---|---|
| P0 Static Viewer (v0.1) | A1–A5, A6 (LTR leg), A7, A8, C4 (file path), E1 (load_html), F6 (audit leg), H1, M1 (Android host leg, ADR-006); X1, X2, X3 (static budget + heavy-page §1.1 static leg), X4, X6, X7 | NOT_STARTED |
| P1 Scripting (v0.2) | B1–B4, B6, E2, E3, F1 (SOP leg), H2, H3; X3 (JS leg) | NOT_STARTED |
| P2 Networking & Navigation (v0.3) | B5, C1–C4, E1 (load_url), E4, E5, F1 (CSP leg), F4 (mixed-content leg), H4; X3 (net leg) | NOT_STARTED |
| P3 Browser Shell (v0.4) | A12, A13, C5, C6, D1–D7, F3, F4 (HTTPS-only toggle leg), F5, G1, G3, M2 (Android consumer leg, ADR-006); X5 (shell leg) | NOT_STARTED |
| P4 Hardening (v0.5–0.9) | A9, B7 (scheduled sub-APIs), D8, E6, F2 (gate review per SECURITY §8), G2, G4, G5; X3 (perf CI leg), X5 (full) | NOT_STARTED |
| P5 Ecosystem (v1.0) | A10/A11 *only if ADR-scheduled* (PASS or WAIVED with ADR — WAIVED is the expected path when unscheduled), M3 (iOS host+consumer leg, ADR-006 — PASS or WAIVED-with-ADR), API freeze, optional wgpu-backend evaluation; 1.0 release/signing | NOT_STARTED |
