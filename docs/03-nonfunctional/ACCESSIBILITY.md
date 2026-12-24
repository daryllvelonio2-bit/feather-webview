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

## 4. Input
- Touch first on mobile (tap/scroll/pinch-zoom from M1/P0; ≥44px shell
  targets), mouse + keyboard on desktop, IME (hardware + soft keyboard)
  for text fields on every platform.
- Pointer targets ≥24px (WCAG 2.5.8 AA) in shell chrome.

## 5. i18n
UI strings externalized (Fluent or gettext-style files) from P3; layout RTL-aware
(`dir=rtl`, logical CSS properties margin-inline-start…); Unicode/emoji shaping via text stack.

## 6. Testing
Manual keyboard-only pass per release; automated checks: focus-visible presence in
shell screenshots, contrast tokens in theme tests; screen-reader smoke (Orca on Linux) at P4 exit.

## 7. Known Limitations (documented honestly)
Complex widgets (canvas-only apps) have no a11y content until P4+; JS-heavy SPAs
depend on page semantics like any browser.
