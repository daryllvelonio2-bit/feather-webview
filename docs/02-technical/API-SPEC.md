# API Specification — Feather

## 1. Rust Embed API (`feather-webview` crate)

```rust
pub struct WebViewBuilder {
    pub window: Option<Window>,          // attach to host window (winit desktop; mobile host surface on Android/iOS — ADR-006)
    pub size: (u32, u32),
    pub javascript_enabled: bool,        // default true (P1+), false = static viewer
    pub user_agent: Option<String>,
    pub data_dir: Option<PathBuf>,       // cache/cookies/storage; None = in-memory
    pub on_event: Option<Box<dyn Fn(WebViewEvent) + Send>>,
}
impl WebViewBuilder {
    pub fn new() -> Self;
    pub fn build(self) -> Result<WebView, Error>;
}

pub struct WebView { /* engine + surface */ }
impl WebView {
    pub fn load_url(&mut self, url: &str) -> Result<LoadHandle, Error>;
    pub fn load_html(&mut self, html: &str, base_url: Option<&str>) -> Result<(), Error>;
    pub fn eval(&mut self, script: &str) -> Result<JsValue, Error>;   // P1+
    pub fn invoke_handler(&mut self, name: &str, args: JsValue) -> Result<JsValue, Error>; // host→JS
    pub fn set_zoom(&mut self, scale: f32);
    pub fn reload(&mut self); pub fn stop(&mut self);
    pub fn can_go_back(&self) -> bool; pub fn go_back(&mut self); pub fn go_forward(&mut self);
    pub fn title(&self) -> Option<&str>;
    pub fn render_offscreen(&self) -> (u32, u32, Vec<u8>); // RGBA, headless/tests
}

pub enum WebViewEvent {
    StartedLoading { url: String },
    FinishedLoading { url: String },
    TitleChanged(String),
    Console { level: LogLevel, text: String },
    NavigationRequested { url: String, blocked: bool }, // host may veto
    Ipc { method: String, args: JsValue },               // JS→host
    Error { kind: ErrorKind, message: String },
}

pub enum Error { Io(std::io::Error), Net(String), Js(String), Parse(String), InvalidUrl(String), Closed }
pub type JsValue = serde_json::Value; // convenience alias in API surface
```

`WebView::new()` is shorthand for `WebViewBuilder::new().build()` with defaults (FEATURE-LIST E1 names this entry point).

Rules: no panics across API; all methods `Result` where failure possible;
events delivered on main thread; `eval` runs synchronously (bounded by fuel in debug).

## 2. Shell-Policy Hooks (engine events the browser shell implements)

The engine never implements browser chrome; it emits events/hooks and the
host (shell or embedder) decides policy (ENGINE-BOUNDARY §4). Normative set:

```rust
pub enum WebViewEvent {
    // ... §1 events ...
    PermissionRequested { id: u64, origin: String, permission: Permission },
    CertError { id: u64, host: String, fingerprint: String },   // blocked unless host allows
    DownloadStarted { url: String, suggested_name: String },
    ResponseStarted { url: String, status: u16, content_type: String },
}
impl WebView {
    pub fn respond_permission(&mut self, id: u64, granted: bool);
    pub fn respond_cert(&mut self, id: u64, allow_once: bool);
}
```
Shell features (tabs, history recording, downloads UI, permission prompts,
find bar) are built **only** on §1 + §2 — no engine internals (ADR-005). `id` values on `PermissionRequested`/`CertError` are answered via `respond_permission(id)`/`respond_cert(id)` below.

## 3. JS-Side API (in-page)

```js
window.feather.invoke(method, args) -> Promise<any>   // → WebViewEvent::Ipc
window.feather.onInvoke((method, args) => result)    // host→JS handler registration
// DOM/standard APIs per Functional Spec FR-B (querySelector, addEventListener, fetch…)
```

## 4. IPC Protocol
JSON messages `{id, method, params}` / `{id, result|error}`. Size cap 16 MB.
Only methods the host explicitly registered via `invoke_handler` are callable. The host registers JS→host handlers with `invoke_handler(name, handler)`; `onInvoke` (§3) is the JS-side registration for host→JS pushes. `post_message` (FEATURE-LIST E2) is the legacy name for `invoke_handler` host→JS delivery — normative name is `invoke_handler`; docs use it consistently from P1.
Unknown method → rejected promise with error code -32601 (JSON-RPC style).

## 5. CLI (shell binary `feather-browser`, `browser/`)
```
feather-browser [OPTIONS] [URL]
  --headless --dump-dom | --screenshot=PATH | --print-pdf=PATH
  --width/--height  --no-js  --user-agent=UA  --profile=DIR
  --version --help
```
Exit codes: 0 ok, 1 load error, 2 usage error.

## 6. Versioning & Stability — API 1.0 freeze (P5 prep, ADR-012 PROPOSED)

**Status (2026-12-25): PROPOSED freeze.** ADR-012 proposes freezing API
**1.0.0** as tabled below. While ADR-012 is PROPOSED the freeze is **not**
in effect and no Cargo version is bumped: pre-1.0 rules still apply
(minors may break). The freeze takes effect only when ADR-012 is Accepted
and merged (plus the release-time conditions in ADR-012 / RELEASE §7).
Machine lock: `engine/feather-webview/tests/api_freeze.rs`.

`#[non_exhaustive]` on event/error enums from day one to allow growth
(`Error`, `WebViewEvent`, `LogLevel`, `ErrorKind`, `Permission`): existing
variants may not be removed/renamed; new variants may be added in a minor.
`WebViewBuilder` is deliberately **not** `#[non_exhaustive]` and its six
fields freeze as-is (adding the attribute would break existing
`..WebViewBuilder::new()` consumers — ADR-012).

### 6.1 Frozen surface (matches shipped `feather-webview` on `main` e2930b7)

| Item | Frozen form |
|---|---|
| Types | `WebView`, `HeadlessWebView`, `WebViewBuilder`, `LoadHandle` (`id()`), `Window(u32)`, `JsValue` = `serde_json::Value` |
| Builder fields | `window`, `size`, `javascript_enabled` (default `true`), `user_agent`, `data_dir` (`None` = in-memory), `on_event`; `new()` / `build()` |
| WebView methods | `new`, `load_url`, `load_html`, `eval`, `run_event_loop_turn`, `invoke_handler`, `set_zoom`, `reload`, `stop`, `can_go_back`, `can_go_forward`, `go_back`, `go_forward`, `document`, `computed_style`, `title`, `current_url`, `respond_permission`, `respond_cert`, `render_offscreen`, `size`, `set_viewport`, `css_viewport_width`, `set_paused`, `is_paused`, `touch_scroll`, `scroll_offset`, `ime_set_composition`, `ime_commit`, `close`, `javascript_enabled`, `user_agent`, `data_dir` |
| HeadlessWebView | `new(size)`, `load_and_render`, `inner` |
| Events | `StartedLoading`, `FinishedLoading`, `TitleChanged`, `Console`, `NavigationRequested`, `Ipc`, `Error`, `PermissionRequested`, `CertError`, `DownloadStarted`, `ResponseStarted` |
| Features | `js`, `net`, `offscreen`, `wgpu-surface` (declared evaluation stub, no code — Z7); defaults `js`+`net` |
| JS/IPC | §3 `window.feather.invoke`/`onInvoke`; §4 `{id, method, params}` JSON, 16 MB cap, unknown method ⇒ `-32601` |

Unknown HTML elements (`<canvas>`, `<video>`, `<audio>` included) render as
generic inline containers and never panic (STANDARDS Compatibility Policy;
ADR-010 waives A10/A11 for v1.0 — no canvas/media API exists to freeze).

### 6.2 Frozen-as-is limitations (documented stubs — tightening = major)

Reload-only history (FR-C4: `can_go_back`/`can_go_forward` false);
`set_zoom`/`stop`/`respond_permission`/`respond_cert` are no-ops;
`invoke_handler` emits `WebViewEvent::Ipc` synchronously and returns
`Null`. TEST-RECORDS rows E2/E3 are still `NOT_STARTED` on `main` despite
the P1 code — reconcile before the tag decision (RELEASE §7).

### 6.3 Change rules after freeze

Removing/renaming any §6.1 item, changing a signature, changing defaults,
or tightening a §6.2 stub into different observable behavior = **major**.
Adding methods, enum variants, or features = **minor**. See ADR-012.

## 7. Threading Guarantees

`WebView` is `!Send` (UI-thread affinity, same as the host window on every
platform — winit desktop, Android/iOS host on mobile).
`HeadlessWebView` is **`!Send` since P1** (corrected from the earlier
`Send` claim): it transitively holds Boa's single-threaded `Context`;
an `unsafe` Send impl is forbidden in `engine/**` (boundary job, ADR-007),
so headless CI use is single-threaded per process. Restoring `Send`
requires an ADR-007 exception — post-1.0, tracked in ADR-012.
