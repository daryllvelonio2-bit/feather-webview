# Privacy — Feather

## 1. Principle
Feather collects **nothing**. No accounts, no analytics, no crash reporting
(phone-home), no fingerprinting APIs beyond what pages legitimately get.
All data stays in the user's profile directory.

## 2. Data Inventory (what exists, where)

| Data | Stored? | Location | User control |
|---|---|---|---|
| History/bookmarks | Yes (local) | profile dir | clear history action; private window (no write) |
| Cookies/storage | Yes (local) | profile dir, origin-partitioned | per-site clear; block third-party toggle |
| Cache | Yes (local) | profile/cache | size cap + clear |
| Downloads | Files user saved | chosen folder | user-owned |
| Telemetry/crash reports | **Never** | — | — |
| Sync/cloud | **Never** (no accounts) | — | — |

## 3. Network Privacy
- Default UA: honest Feather UA string (no Chrome impersonation by default).
- No prefetch/preconnect speculation beyond page-requested resources (P2+; document if added).
- DNS: system resolver only; optional DNS-over-HTTPS toggle (P4) off by default with explanation.
- Referer: strict-origin-when-cross-origin default.

## 4. Fingerprinting Surface (documented, minimized where cheap)
Fonts exposed = system fonts only (no webfont enumeration oracle beyond CSS spec);
canvas readback allowed per spec (note: accept); `navigator` hardwareConcurrency etc. from real machine (spec). No random-noise anti-fingerprinting claims.

## 5. Private/Incognito Mode (P3+ spec)
No history/cookie/cache persistence for session; in-memory only; downloads still prompt.
Clearly labeled; closing window destroys session data.

## 6. Embedder Guidance (library users)
Hosts embedding Feather inherit these properties but must not log page content/IPC
args containing user data without consent. Documented in API docs.

## 7. Compliance Checklist
GDPR/CCPA: no personal-data processing beyond local device → minimal obligations;
still provide data-deletion instructions in End-User Manual. Children's data: N/A (no service).
