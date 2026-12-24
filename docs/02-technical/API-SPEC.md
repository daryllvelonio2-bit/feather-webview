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

## 6. Versioning & Stability
API frozen at 1.0 (P5). Pre-1.0: minor bumps may break. `#[non_exhaustive]` on
event/error enums from day one to allow growth.

## 7. Threading Guarantees
`WebView` is `!Send` in P0 (UI-thread affinity, same as the host window
on every platform — winit desktop, Android/iOS host on mobile).
Offscreen renderer (`HeadlessWebView`) is `Send` for test/CI use.
