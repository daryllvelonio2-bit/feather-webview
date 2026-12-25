# feather-net

Loader, HTTP/HTTPS (ureq + rustls), cache and cookies.

Part of **Feather** — a lightweightpure-Rust webview/browser engine
(<=3 MB idle, <=20 MB heavy pages, ~0% idle CPU, zero Chromium).

- License: MIT OR Apache-2.0 (see repository root LICENSE files).
- Full specs: https://github.com/daryllvelonio2-bit/feather-webview

P2 leg (feat/p2-net): synchronous HTTPS GET via ureq + rustls
(ADR-008), manual redirects (≤20, loop-detected), RFC 6265 cookie jar,
cert errors block (`Error::Cert`, FR-C1 — no insecure mode). Cache and
jar persistence remain later legs.
