# Security — Threat Model & Specification (Feather)

## 1. Assets
Host integrity/confidentiality (files, keys, other tabs' data), user credentials
(cookies/storage), network privacy, host availability (no DoS-by-page).

## 2. Adversaries
- Malicious/compromised web page (primary — treat ALL web content as hostile).
- Malicious subresource (script/image/font) — same handling as page.
- Network MITM (TLS mitigates; cert errors must block by default).
- Malicious local file opened by user (`file://` still untrusted origins).

## 3. Trust Boundaries
Page bytes → parsers (html/css/url/image/font) → DOM/layout/paint → JS engine →
host bridges. Every arrow is a boundary: parsers must never panic/OOB on hostile input.

## 4. Threats & Mitigations

| Threat | Mitigation (spec) | Phase |
|---|---|---|
| Parser memory bug (host crash / code exec) | Safe Rust default `forbid(unsafe)`, bounds-checked parsing, fuzzing (cargo-fuzz) in CI schedule, size caps (document ≤10 MB default, node count caps) | P0 |
| JS escape to host | No ambient FS/net/process globals in JS realm; bridges allowlisted by host; capability objects unforgeable | P1 |
| Cross-origin data theft (XSS→other origin storage) | SOP: origins (scheme+host+port) partition DOM/storage/cookies/cache keys | P1/P2 |
| CSP bypass | Enforce CSP (script/style/img/connect sources), report-only logging in dev | P2 |
| Drive-by download / file write | Downloads always via save dialog; no auto-exec; executable exts warn | P3 |
| Cert/MITM | rustls verify; invalid cert → interstitial block, click-through logged + per-host exception store only | P2 |
| Clickjacking / UI redress | Shell owns chrome outside page control; no page control of chrome UI | P3 |
| Resource exhaustion (zip-bomb-like pages, infinite JS loop) | Byte/node/timer caps; JS fuel/step budget in debug, watchdog timeout setting; loader concurrency caps | P1/P2 |
| IPC abuse (embed mode) | Schema-validated JSON args, allowlist methods, size caps, origin check on sender | P1 |
| Supply-chain attack | Cargo.lock pinned, `cargo audit` CI, minimal deps preference, release binaries built in CI from tagged source | all |

## 5. Process Isolation (honest status)
Single-process until P4 (ADR-002); multi-process/site isolation is finish-line track **Z6, DEFERRED** (TEST-RECORDS §Z) — the P4 gate decides whether an ADR schedules it. Until then Feather must NOT be marketed as
sandbox-equivalent to Chromium. Capability model reduces JS-level escapes;
Rust memory safety is the load-bearing wall — hence fuzzing + forbid(unsafe).

## 6. Defaults (secure by default)
JS: on (P1+) but sandboxed; third-party cookies: blocked (P3); mixed content: blocked always;
permissions (camera/mic/geo/notifications): deny-by-default with prompt; file access from web origins: denied;
`target=_blank`/popups: require gesture.

## 7. Incident / Disclosure
SECURITY.md: private report email placeholder, 90-day coordinated disclosure target,
no telemetry exfil paths to abuse. Support window (normative, mirrors RELEASE §5): latest minor receives fixes; at 1.0 security fixes also backport to the previous minor. Pre-1.0: latest minor only.

## 8. Security Review Gates
P1 exit: JS sandbox review. P2 exit: network/TLS review. P4 exit: full threat-model
re-review before any "daily driver for arbitrary web" claim.
