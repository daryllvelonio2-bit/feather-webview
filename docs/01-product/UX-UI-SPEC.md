# UX/UI Specification — Feather

## 1. Principles
Minimal chrome, content-first; fast feedback (<100 ms visual response);
keyboard-first; nothing obscures the page by default; predictable, boring UI.

## 2. Layout (Browser Shell)
```
┌─────────────────────────────────────────────┐
│ [Tabs ......................] [+ ] [≡]      │
│ [←] [→] [⟳] [🔒/⚠] [ Address bar...... ] [★] │
├─────────────────────────────────────────────┤
│                                             │
│              Web content                    │
│                                             │
├─────────────────────────────────────────────┤
│ Status: URL on hover / loading progress     │
└─────────────────────────────────────────────┘
```
- Tab bar: closable tabs, middle-click close, `Ctrl+T/W`, restore-closed-tab.
- Address bar: URL/entry, security indicator, Enter=go, `Ctrl+L` focus.
- Webview area: focusable; `Ctrl+F` find bar overlays top of content (dismiss Esc).

## 3. Webview (Embed Mode)
Host owns chrome; Feather exposes title/nav-state events only. No default UI.

## 4. Visual Design
- System fonts; respects OS light/dark (`prefers-color-scheme`).
- Ink-neutral palette, 1 accent color; 4px spacing grid; radius ≤6px.
- Focus ring: 2px accent outline, always visible (a11y).

## 5. Interaction States
Loading (progress bar + stop), error page (friendly, retry, details collapsed),
cert warning (block by default), empty states (new tab: search + recent links),
permission prompts (allow-once/deny, never pre-checked allow).

## 6. Keyboard Shortcuts (shell)
Ctrl+T new tab · Ctrl+W close · Ctrl+L address · Ctrl+F find · Ctrl+R reload ·
Ctrl++/-/0 zoom · Ctrl+Tab next tab · Alt+Left/Right history · F11 fullscreen.

## 7. Accessibility Requirements
WCAG 2.2 AA for shell UI; full keyboard operability; visible focus; contrast ≥4.5:1;
reduced-motion respected; text scaling to 200% without loss of function.

## 8. Responsive / Platforms
**Mobile-first (ADR-006): Android layout first** — bottom address bar +
back/forward/menu, touch targets ≥44px, tabs in an overflow sheet,
IME-safe input that never covers the address field. Desktop compact
chrome (Linux ≥800px window; below that: back + address + menu) follows
after the mobile shell.

## 9. Content Rendering Defaults
Serif/sans system stacks; font-size ≥12px default 16px; line-height 1.5;
respect page CSS but enforce minimum font size setting.
