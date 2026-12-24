# Build Guide — Feather (Developer)

## 1. Prerequisites
- Rust stable (MSRV = latest stable −1; see workspace `Cargo.toml`) — for
  `cargo fmt` only (AGENTS hard rule, AGENTS.md §2.2).
- Git. **NO local builds, checks, or tests — ever** (AGENTS.md §2.2 hard
  rule): the only permitted local Rust command is `cargo fmt`. All
  compilation, clippy, tests, benches, doc builds, and release artifacts
  run exclusively on GitHub Actions — push, poll CI, install from artifacts
  (CI-CD.md). **Mobile-first (ADR-006):** Android SDK/NDK + emulator and
  macOS/Xcode (iOS, P5) are needed on the *CI runners*, not your machine —
  you never compile locally. Linux P0 X11/Wayland dev libs likewise live
  on the CI runner only.

## 2. Workspace Map
```
feather-webview/
├── engine/          # reusable webview engine (independent deliverable)
│   ├── feather-html/ feather-dom/ feather-css/ feather-layout/
│   ├── feather-text/ feather-paint/ feather-js/ feather-net/
│   └── feather-webview/         # public API facade
├── browser/
│   └── feather-browser/         # literal browser app (uses engine API only)
├── examples/        # engine-API-only demos
└── benches/         # engine benchmarks
```
Dependency direction is one-way (browser → engine public API). See
ENGINE-BOUNDARY.md before touching structure.

## 3. Build & Test — never local (fmt only); everything in GitHub Actions

**Hard rule (AGENTS.md §2.2): NO local builds, checks, or tests — ever.**
Do not build, check, clippy, test, run, bench, or doc-build locally — not
even "fast/small" ones. The one allowed local command is formatting:

```bash
cargo fmt --all          # ✓ allowed locally (formatting only)
```

Everything else runs in CI (see CI-CD.md §1) — push the branch, then:

```bash
# Poll CI status for your branch/PR, then download artifacts:
gh run list --branch <your-branch>
gh run download <run-id>   # binaries/screenshots/bench results from CI
```

CI executes (mapping of what you would otherwise run locally — all banned
locally, all required in CI):

- `cargo build --workspace` / `cargo build -p feather-webview` (standalone gate)
- `cargo test -p feather-webview` / `cargo test --workspace` (engine + shell)
- `cargo clippy` (`-D warnings`), `cargo bench`, `cargo doc` (+ doc-tests)
- `cargo run -p feather-browser -- <url>` / `--example minimal-webview`
  (run the CI-built binaries from downloaded artifacts instead)

A local `cargo test`/`cargo build` result is never accepted as evidence —
TEST-RECORDS.md PASS entries cite CI run IDs/commands only.

## 4. Feature Flags (engine)
Common: `js` (Boa), `net` (rustls HTTP), `offscreen` (headless render),
`wgpu-surface` (P5, off by default). Static-only minimal build (CI-only —
never run locally, AGENTS.md §2.2):
```bash
cargo build -p feather-webview --no-default-features   # CI job only
```
(Shell binary always uses the full engine feature set.)

## 5. Release Profile
Workspace `[profile.release]`: `opt-level=3`, LTO fat, `codegen-units=1`,
`strip=true`, `panic="unwind"` per PERFORMANCE §2 decision (normative).
Never commit a weakened profile to pass size checks — fix the code/deps.

## 6. Troubleshooting
- **"It compiled/tested locally"**: stop — local builds/tests are forbidden
  (AGENTS.md §2.2). Push and read the CI logs; only CI results count.
- **Boundary CI failure**: you referenced shell types from `engine/` (or shell
  reached into engine internals). Fix via public API extension + ADR.
- **Screenshot diffs**: use the bundled test font + headless deterministic mode;
  regenerate goldens only in a reviewed PR stating why.
- **Size overrun**: `cargo bloat` (or `twiggy`) on the binary; the usual
  suspects are new deps — each needs an ADR note (ARCHITECTURE §7).
