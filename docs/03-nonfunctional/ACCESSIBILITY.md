# Accessibility — Feather

Standard: WCAG 2.2 AA for shell; best-effort spec-compliant a11y tree for content.

## 1. Keyboard
- Full shell operable by keyboard (see UX shortcuts); visible focus ring always.
- Tab order through page links/controls follows DOM order; skip-link support.
- No keyboard traps; Esc closes dialogs/find; focus returns to invoker.

## 2. Visual
- Contrast ≥4.5:1 text, ≥3:1 large/UI components; never color-alone meaning.
- Text zoom 100–200% (layout scalable), page zoom 25–500%.
- `prefers-reduced-motion` respected for animations/scroll behaviors.
- Minimum font size setting (default 12px floor option) overriding tiny page text.

## 3. Screen Readers (P4)
Expose accessibility tree via platform APIs: Android Accessibility
(M1+/P4), AT-SPI (Linux), NSAccessibility (macOS/iOS), UIA (Windows).
Roles/names/states from DOM semantics (button/link/heading/textbox…).
Live regions (`aria-live`) announced. Images use alt text; decorative excluded.

**P4 leg (engine seam, shipped):** `WebView::accessibility_tree()` returns a
platform-neutral `A11yNode` tree (role/name/level/live) built from DOM
semantics — `aria-label` wins, then img `alt`, then input `placeholder`,
then text content; `display:none` subtrees and decorative (`alt=""`)
images are excluded; text leaves collapse to `role="text"`. Hosts map
this tree to AT-SPI/NSAccessibility/UIA/Android Accessibility (mapping
table TBD per platform host; Orca smoke on Linux is an X5 follow-up).
`focusable_nodes()` exposes tab order (link/button/input/select/textarea
+ `tabindex`) for G1/X5 keyboard legs. Platform event plumbing is NOT
yet wired — no Orca/TalkBack claim is made by this leg.

**G1 leg (engine seam):** sequential tab order follows HTML rules —
positive `tabindex` first, then document order; `display:none`
subtrees, `disabled` controls, `tabindex<0`, `input[type=hidden]`,
and `<a>` without `href` are skipped. `WebView::tab_order()` /
`move_focus(backward)` (Tab/Shift-Tab with wrap, no traps) /
`focused_node()` / `clear_focus()` (Esc) + `autofocus` on load
provide the keyboard cursor; the visible focus ring, shell key
handling, skip links, and the manual keyboard pass remain
follow-ups — G1 stays IN_PROGRESS, no PASS claimed.

## 4. Input
- Touch first on mobile (tap/scroll/pinch-zoom from M1/P0; ≥44px shell
  targets), mouse + keyboard on desktop, IME (hardware + soft keyboard)
  for text fields on every platform.
- Pointer targets ≥24px (WCAG 2.5.8 AA) in shell chrome.

## 5. i18n
UI strings externalized (Fluent or gettext-style files) from P3; layout RTL-aware
(`dir=rtl`, logical CSS properties margin-inline-start…); Unicode/emoji shaping via text stack.

**P4 legs:** G5 engine resolver `builtin_strings(locale)` merges bundled
en/de/es tables with en fallback (unknown locale → en; missing key →
key itself) — the externalization audit seam the Fluent/gettext loader
plugs into. **Shell leg (nextleg23):** `canonical_locale` normalizes
tags (`DE-AT`/`de_AT` → `de`, unknown/empty → `en`); feather-browser
validates `--locale=`, loads `--strings=PATH` JSON overrides merged
over the builtin table, and `--dump-strings` audits the merge before
any webview starts. G4: `direction` computed property (inherited) flips
`text-align: start/end` in layout; `feather-text` adds bidi-lite
(first-strong, directional runs, visual order for RTL base) and
grapheme-lite clusters (ZWJ/skin-tone/variation folded). Full UAX#9/UAX#29,
logical CSS properties, and color emoji remain follow-ups — RTL *layout*
in this leg means direction-aware alignment, not full bidi reordering.

## 6. Testing
Manual keyboard-only pass per release; automated checks: focus-visible presence in
shell screenshots, contrast tokens in theme tests; screen-reader smoke (Orca on Linux) at P4 exit.

## 7. Known Limitations (documented honestly)
Complex widgets (canvas-only apps) have no a11y content until P4+; JS-heavy SPAs
depend on page semantics like any browser.
