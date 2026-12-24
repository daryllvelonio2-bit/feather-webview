# ADR-001: Pure Rust, softbuffer rendering, no Chromium/wgpu in MVP

- Status: Accepted (2026-12-24)
- Context: Goal is ≤3 MB idle RAM, ~0% idle CPU, solo-maintainable side project.
  Chromium/CEF/WebView2 are 100+ MB and out of scope. wgpu pulls ~20 MB+ GPU stack.
- Decision: 100% Rust core. Windowing via `winit`, raster target via `softbuffer`
  (CPU framebuffer). Text via `fontdue`. JS via Boa behind a trait (ADR-004).
  **Scope amendment (ADR-006, 2026-12-24):** platform order is mobile-first
  (Android → iOS → desktop); mobile host surfaces plug into the same
  `Surface` trait — this ADR's pure-Rust/softbuffer decision is unchanged
  for desktop and extended, not replaced, on mobile.
- Consequences: (+) tiny footprint, auditable supply chain, true embed-anywhere.
  (−) slower complex-page paint than GPU browsers; no WebGL/Canvas GPU paths initially.
  ( ) `Surface` trait allows adding `WgpuSurface` later without engine changes.
- Alternatives rejected: CEF (size), wkwebview bindings (not Rust-native, platform-locked),
  raw X11/Wayland (winit already solves it), wgpu-first (violates footprint goal).
