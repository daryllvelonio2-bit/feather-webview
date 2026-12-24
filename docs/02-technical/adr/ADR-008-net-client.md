# ADR-008: HTTP client — ureq + rustls behind feather-net

- Status: Accepted (2026-12-24)
- Context: COMPONENTS.md §feather-net names "HTTP/1.1 via rustls" with a
  loader state machine, RFC 6265 cookies, and a memory cache. FUNCTIONAL-SPEC
  FR-C1/FR-C2/FR-C3 require TLS-verified HTTPS GET, redirects ≤20 with loop
  detection, and RFC 6265 cookies. SECURITY.md §4 requires invalid certs to
  block by default. AGENTS.md §2.6 requires an ADR note for every new
  dependency (size, license, maintenance, why-not-std).
- Decision: `feather-net` uses **ureq 3** (MIT/Apache-2.0, blocking I/O,
  `#![forbid(unsafe_code)]` upstream) with its default **rustls + aws-lc-rs +
  webpki-roots** TLS stack and gzip decompression. Redirects are followed
  manually (agent `max_redirects=0`) so the engine can enforce the ≤20 cap,
  detect loops, and surface the final URL; cookies are handled by a
  hand-written RFC 6265 subset jar in this crate (ureq's built-in jar stays
  off — the engine needs host/path/expiry visibility plus third-party
  blocking hooks), using the `url` crate (WHATWG URL, MIT/Apache-2.0) for
  parsing/resolution.
- Consequences: (+) pure-Rust blocking client fits the single-threaded
  WebView model, no async runtime; webpki-roots avoids native-cert-store
  platform variance (CI reproducible); manual redirect loop gives exact
  FR-C2 semantics + `RedirectLoop`/`TooManyRedirects` errors.
  (−) aws-lc-rs needs a C build toolchain (present in CI runners; ring was
  the alternative but rustls 0.23.48 deprecates the ring provider and ureq
  3.6 defaults to aws-lc-rs with PQC key exchange); webpki-roots is a static
  bundle refreshed on ureq bumps (no CRL/SCT — same posture documented
  upstream).
- Sizes/licenses: ureq 3.6 (MIT/Apache-2.0), rustls 0.23 + aws-lc-rs
  (Apache-2.0/ISC), webpki-roots (MPL-2.0/CDLA — allowed-with-review in
  deny.toml), url 2.5 (MIT/Apache-2.0). All pass `cargo deny` allow-list.
  Shell binary budget (<12 MB, PERFORMANCE §1) is CI-gated; if ureq pushes
  over, the fallback is `rustls-no-provider` + ring (recorded here, not
  pre-emptively taken).
- Alternatives rejected: hyper/reqwest (async runtime weight, oversized for
  a ≤3 MB-idle engine); hand-rolled HTTP over TcpStream (reinvents chunked/
  gzip/TLS — security review surface); native-tls (platform variance,
  OpenSSL dylib risk on Android).
- Rule: `feather-net` never disables certificate verification. There is no
  "insecure" knob; cert failures map to `Error::Cert` and block the load
  (FR-C1). Host override UX (CertError/respond_cert) is shell policy and
  stays out of this crate.
