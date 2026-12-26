# ADR-013: Rich media, compression, and HTTP/2 dependencies (PROPOSED)

- Status: Partially Accepted (2026-12-26) — `gif = "0.13"` and `image-webp = "0.2"` accepted for `feather-paint`; `resvg`, `brotli`, `h2`, and `rustybuzz` remain deferred pending budget review.
- Context: Real-world websites (GitHub, Wikipedia, MDN, Substack, NYTimes, YouTube) rely on **WebP/GIF/SVG** images, **Brotli/Zstd** HTTP content encoding, **HTTP/2** multiplexing, and **system font shaping / emoji**. Currently `feather-paint` decodes only PNG and JPEG, `feather-net` uses HTTP/1.1 + gzip only via `ureq` 3, and `feather-text` bundles Open Sans Regular/Bold via `fontdue`. Per `AGENTS.md §2.6` and `LEGAL.md §2`, every new dependency requires an ADR covering size, license, maintenance, and why-not-std before landing.
- Candidate crates (all permissive under `deny.toml`):
  1. **GIF (`gif` 0.13):** MIT/Apache-2.0, ~80 KB stripped, pure Rust, zero unsafe required. Unblocks animated/static GIF icons and badges.
  2. **WebP (`image-webp` 0.2):** MIT/Apache-2.0, ~120 KB stripped, pure Rust (maintained by `image-rs`). Unblocks the dominant image format across modern websites.
  3. **SVG (`resvg` 0.45 / `usvg` / `tiny-skia`):** MPL-2.0 (allowed-with-review per `deny.toml`), ~1.2–1.8 MB stripped. Unblocks inline `<svg>` and `<img>` vector icons used throughout GitHub/MDN/Wikipedia. Must be gated behind an optional `svg` feature so static-minimal builds stay `< 3 MB`.
  4. **Brotli (`brotli` 7 / `ureq` `brotli` feature):** BSD-3-Clause/MIT, ~500 KB stripped (large static dictionary). Evaluate binary budget impact on `size` CI job before enabling by default.
  5. **HTTP/2 (`h2`):** Requires async runtime (`tokio`/`futures`) which conflicts with ADR-008's pure-blocking `ureq` design and significantly increases binary size and idle RSS. Deferred until a dedicated networking ADR evaluates an async or `ureq` HTTP/2 path.
  6. **Complex text shaping / BiDi (`rustybuzz` + `unicode-bidi`):** MIT/Apache-2.0, ~400–600 KB stripped; enables Arabic/Hebrew/Indic shaping and kerning.
- Decision (when accepted): Gate heavier decoders (`svg`, `brotli`) behind optional Cargo features enabled only in the consumer mobile builds when `size` CI remains under the 12 MB budget (PERFORMANCE §1). Reject bundling `tokio`+`h2` without a separate ADR.
- Consequences: (+) Unlocks the vast majority of modern site imagery and icons in pure Rust. (−) Static binary grows if enabled unconditionally; feature flags preserve the `< 3 MB` static-engine tier.
