# Engine tests

Test layers (TEST-STRATEGY §2):

| Layer | Where | Runs |
|---|---|---|
| Unit | `engine/<crate>/tests`, `#[cfg(test)]` | every PR |
| Integration (engine) | `engine/tests/`, `engine/feather-webview/tests/` | every PR |
| WPT conformance | `engine/tests/wpt/` | every PR (subset), nightly (full) |
| Screenshot corpus | `engine/tests/corpus/` | every PR |
| Fidelity (lossless) | `engine/tests/corpus/` + `benches/` | every PR (diff), nightly (RSS) |
| Fuzz | `engine/fuzz/` | scheduled nightly |

The engine is tested **standalone** (no browser shell) — TEST-STRATEGY §3, ADR-005.
