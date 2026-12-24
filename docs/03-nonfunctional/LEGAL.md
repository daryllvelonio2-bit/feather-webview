# Legal & Licensing — Feather

## 1. Project License (recommended)
Dual **MIT OR Apache-2.0** (Rust ecosystem standard). Rationale: permissive,
patent grant (Apache), maximal embedder adoption. Add full license texts at repo
root (`LICENSE-MIT`, `LICENSE-APACHE`) before first public release. Copyright line:
`Copyright (c) Feather contributors`.

## 2. Dependencies Policy
Allowed: permissive (MIT/Apache/BSD/ISC/MPL-2.0 with review, Unicode-DFS). Forbidden:
GPL/LGPL (would contaminate distribution as library), proprietary SDKs, telemetry SDKs.
CI: `cargo deny` check licenses + advisories (`cargo audit`) on every PR.
Bundled test font (if any): OFL-1.1 with its license file in `tests/fonts/`.

## 3. Specifications & Trademarks
- Implementing WHATWG/W3C/ECMAScript specs is permitted; do not copy spec text beyond
  short necessary quotations with attribution; never copy reference-implementation code
  without license check.
- "Feather" is a project nickname; no affiliation with Chromium/Google/Mozilla/Apple.
  Do not use their trademarks in UI/marketing. UA string must not claim to be Chrome/Safari.
- **Engine/browser split (ADR-005):** `engine/` crates and `browser/` app are
  separately releasable artifacts under the same dual license. Engine crates
  may be published to crates.io individually; the browser binary's NOTICE file
  must list engine crate versions it embeds. No copyleft contamination either way.

## 4. Content & User Responsibilities
Feather renders user-chosen content; embedders/users responsible for content legality.
No content filtering claims. Takedown: N/A (no hosted service).

## 5. Export / Crypto
TLS via rustls (pure Rust) — note export considerations for distributors in their jurisdiction.

## 6. Contributor Terms
Contributions under dual license above; DCO (Developer Certificate of Origin) sign-off
(`git commit -s`) — see CONTRIBUTING.md. No CLA needed for permissive dual-license solo project (revisit if foundation formed).

## 7. Disclaimer
Software provided "AS IS" without warranty (per license texts). Security posture:
see SECURITY.md — single-process limitations disclosed there are part of the product truth.
