# Packaging Specification — Feather

## 1. Artifacts
| Artifact | Source folder | Format (P0→later) |
|---|---|---|
| Engine crates | `engine/feather-*/` | crates.io tarballs (`cargo publish`) |
| Android app (M2) | `browser/feather-browser` (Android target) | APK (CI/emulator) → AAB (P5 signing ADR) |
| iOS app (M3) | `browser/feather-browser` (iOS target) | simulator build (CI) → signed IPA (store ADR) |
| Browser binary (Linux) | `browser/feather-browser` | raw binary → tarball → AppImage/deb (desktop leg, after mobile) |
| Browser binary (Win/mac) | `browser/feather-browser` | zip/dmg (P3+) |

## 2. Engine Packaging Rules (ADR-005 / E10)
- Each engine crate stands alone: own `Cargo.toml`, license, description,
  keywords/categories, README pointer. `cargo package` must succeed from a
  copied-out `engine/` tree with `browser/` absent (CI-verified).
- No path dependencies outside `engine/`; workspace-inherited versions resolved
  before publish.
- Feature flags documented per crate; `default` features = the minimal
  footprint build (static viewer must be achievable: `--no-default-features`).

## 3. Browser Packaging Rules
- Binary name: `feather-browser`. Depends on published-version engine crates
  only (no path deps on engine internals at release time).
- Assets (`browser/assets/`): icons (png/svg), `.desktop` entry, theme files;
  included in packages, never required at runtime (graceful absence).
- No bundled Chromium/WebView anything; no telemetry SDKs (LEGAL.md).

## 4. Install Paths
- Android: app-private files/cache dirs (`/data/data/<pkg>/…`) via the
  host data-dir adapter (M1); iOS: app sandbox container (M3).
- Desktop Linux: `~/.local/bin/feather-browser` (user) or `/usr/local/bin` (admin);
  data under `$XDG_DATA_HOME/feather-browser/` (or `~/.config` per XDG spec —
  decide in P3 ADR, document here).
- Engine data dir (cache/cookies): embedder-configured; default
  `$XDG_CACHE_HOME/feather/` when `data_dir` unset and persistence enabled.

## 5. Verification
Clean-room install smoke per release: fresh VM/container → install artifact →
load corpus page → screenshot sanity + idle RSS/CPU spot-check.
