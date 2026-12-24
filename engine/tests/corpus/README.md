# Screenshot / fidelity corpus

Curated ordinary pages → PNG goldens in `ordinary/`, compared in CI with
<0.5% pixel tolerance (FR-X1), deterministic headless mode (fixed time,
fixed font, no network). Bundled OFL test font lives in `../fonts/` with
its license.

Golden regeneration policy: only via reviewed PRs stating the reason
(font/engine change). Corpus pages are self-authored or permissively
licensed — never scraped wholesale (TEST-STRATEGY §5).

Foundation state (W-0022/W-0033): directory + this policy recorded.
First pages/goldens land with features A3–A8 (P0).
