# ADR-014: Focus active work on Android (keep existing iOS code untouched)

- Status: Accepted (2026-12-26)
- Context: Explicit user direction: keep existing iOS files (`mobile/feather-ios`, `mobile/ios`, and the `ios-simulator` CI job) in the repository, but focus active development strictly on **Android** (`mobile/feather-android` + `mobile/android`), not iOS.
- Decision:
  - Keep `mobile/feather-ios/`, `mobile/ios/`, `Cargo.toml`, and `.github/workflows/ci.yml` intact — do **not** remove iOS.
  - Record clearly in `AGENTS.md`: **work on Android, not iOS** unless explicitly instructed otherwise.
- Consequences: (+) Existing iOS scaffolding is preserved without churn; contributors and agents focus effort on Android usability first. (−) iOS remains unchanged until explicitly prioritized later.
