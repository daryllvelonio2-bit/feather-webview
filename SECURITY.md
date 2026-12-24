# Feather — Security Policy

## Reporting a vulnerability (interim, pre-1.0)

- **Private channel:** open a **GitHub Private Vulnerability Advisory** on the
  repository (Security → Report a vulnerability). Do not file public issues
  for suspected vulnerabilities.
- A dedicated security contact address will be published here before the
  first public release (P0 tag); until then the GitHub advisory flow above
  is the reporting channel of record.
- Acknowledgement target: 7 days. Fix target: S1-class (crash/security/
  data-loss) issues block release (QA-PLAN §3 severity→gate mapping).

## Supported versions

- Latest minor only for 0.x (pre-1.0); at 1.0: latest minor + security
  backport to the previous minor (RELEASE.md §5). See
  [docs/05-delivery/RELEASE.md](docs/05-delivery/RELEASE.md).

## Scope notes

- Feather must NOT be marketed as Chromium-grade isolated (SECURITY §5):
  single-process + capability model until the P4 gate (ADR-002); the
  deferred finish-line track Z6 is tracked in TEST-RECORDS §Z.
- No telemetry ever (PRIVACY.md §6); reports must not include telemetry —
  there is none to include.
