# End-User Manual — Feather Browser

For users of the `feather-browser` app (the shell). Engine-library users:
see API-MANUAL.md instead.

## 1. What Feather Is (honest summary)
A lightweight Rust browser for mostly-static/text-heavy web content. JS and
advanced web features grow phase-by-phase (see Roadmap for what's supported
today). Not yet a full Chromium replacement; limitations are listed in §8.

## 2. Getting Started
- Launch: `feather-browser [URL]` · new tab `Ctrl+T` · focus address bar `Ctrl+L`.
- Type a URL or search terms in the address bar, press Enter.

## 3. Browsing Basics
| Action | How |
|---|---|
| New/close tab | `Ctrl+T` / `Ctrl+W` (middle-click tab also closes) |
| Back / forward | `Alt+←` / `Alt+→` or toolbar buttons |
| Reload / stop | `Ctrl+R` / stop button during load |
| Find in page | `Ctrl+F`, `Esc` to close; next/prev with Enter/Shift+Enter |
| Zoom | `Ctrl++` / `Ctrl+-` / `Ctrl+0` (25%–500%) |
| Fullscreen | `F11` |

## 2. Install, verify, uninstall
1. Download the binary (or tarball on Linux) from the GitHub Release, plus its `.sha256` checksum file (RELEASE.md §6).
2. Verify: `sha256sum -c feather-browser-linux-x86_64.tar.gz.sha256` must report OK before running.
3. Extract and run: `./feather-browser [URL]`.
4. Uninstall: delete the binary/folder; your profile data lives in the XDG data dir (see §6) and is removed by deleting that folder.

## 4. Privacy (what feather does with your data)
It collects **nothing** — no accounts, no telemetry, no crash phone-home.
History/bookmarks/cookies/cache live only in your local profile folder
(Privacy doc §2). Use a private window when you don't want history saved.
Third-party cookies blocked by default; mixed content always blocked.

## 5. Security Warnings You'll See
- **Certificate errors**: page blocked by default. Only proceed if you trust
  the network/origin; exceptions are per-host and remembered locally.
- **Downloads**: always ask where to save; executable files warn before running.
- **Permissions** (camera/mic/location): denied unless you allow per prompt.

## 6. Settings (P3+)
Zoom defaults, JS on/off, user agent, theme (light/dark follows OS), cookie
policy, cache size. Stored locally in TOML; reset by deleting the profile file.

## 7. Keyboard-Only Browsing
Every shell action is keyboard-reachable; `Tab` moves through page links and
controls in DOM order; focus ring is always visible (ACCESSIBILITY.md).

## 8. Known Limitations (by design, today)
- Advanced JS-heavy apps, WebGL/canvas games, video playback: limited/absent
  until later road phases. Static/text sites are the sweet spot.
- Single-process engine until P4 isolation decision (SECURITY.md §5) — treat
  Feather as a light viewer for trusted-ish browsing, not a hardened sandbox.

## 9. Getting Help / Reporting Bugs
File issues with: OS, Feather version, URL + steps to reproduce, and (for
render bugs) a screenshot. Security issues: see SECURITY.md disclosure policy.

## 10. Troubleshooting
- **Blank page:** JS may be disabled (Settings) or the page needs network — check the address bar indicator; `noscript` content shows when JS is off.
- **Certificate blocked:** expected by default; proceed only if you trust the origin (per-host exception, stored locally).
- **Reset profile:** close Feather, delete the profile folder named in §6, relaunch — history/cookies reset.
- **Verify download:** re-run the §2 checksum step; a mismatch means re-download, never run the file.
