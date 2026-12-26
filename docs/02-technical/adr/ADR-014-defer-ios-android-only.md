# ADR-014: Android-only for now — remove and defer iOS target

- Status: Accepted (2026-12-26)
- Context: Explicit user direction to focus strictly on Android (`mobile/feather-android` + `mobile/android`) and remove iOS (`mobile/feather-ios`, `mobile/ios`, and the macOS `ios-simulator` CI job) for now. The macOS runner queue also stalled PR merges while adding no current user value.
- Decision:
  - Remove `mobile/feather-ios/` and `mobile/ios/` from the repository and workspace (`Cargo.toml`).
  - Remove the `ios-simulator` job from `.github/workflows/ci.yml` and remove iOS references from `.github/workflows/release.yml`.
  - Keep `engine/` platform-neutral so iOS can be re-introduced later without engine changes.
  - Record this policy directly in `AGENTS.md`: **do not add iOS code, crates, Swift files, or macOS CI jobs unless a new ADR explicitly re-enables iOS.**
- Consequences: (+) Faster, deterministic 8-job Linux/Android CI; smaller maintenance surface while reaching real-world web usability on Android. (−) No iOS build or simulator proof until re-enabled via a future ADR.
