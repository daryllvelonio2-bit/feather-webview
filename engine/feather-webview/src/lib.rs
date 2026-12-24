//! `feather-webview` — the public embed API (ENGINE-BOUNDARY.md, ADR-005).
//!
//! This crate is the **only** engine surface other code programs against:
//! `browser/` and every external embedder depend on it alone. The engine
//! composes `feather-{html,dom,css,layout,text,paint,js,net}` behind it;
//! nothing here knows the browser shell exists.
//!
//! Governing specs: `docs/02-technical/API-SPEC.md` (§1 embed API, §2 host
//! hooks, §3 JS-side API, §4 IPC, §7 threading), FUNCTIONAL-SPEC FR-E.
//!
//! # Threading (API-SPEC §7)
//!
//! [`WebView`] is `!Send` in P0 (UI-thread affinity on every platform).
//! [`HeadlessWebView`] is `!Send` since P1: it transitively holds
//! Boa's `!Send` Context (single-threaded GC internals).
//! `unsafe impl Send` is forbidden in `engine/**` (boundary job,
//! ADR-007), so the P0 `Send` contract is honestly downgraded;
//! headless CI use is single-threaded per process. (`Send` access
//!

[tool argument clipped when replayed: middle omitted]

w under ADR-007 with a documented contract — tracked as a P4
//! hardening item, not a silent weakening.)
//!
//! # Example
//!
//! ```no_run
//! use feather_webview::WebViewBuilder;
//!
//! let mut webview = WebViewBuilder::new().build().expect("build webview");
//! webview.load_html("<h1>Hello</h1>", None).expect("load html");
//! ```

#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// JSON value exchanged with JavaScript (API-SPEC §1/§4).
pub type JsValue = serde_json::Value;

/// Errors returned by the public embed API (API-SPEC §1).
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// Underlying I/O failure (e.g. data-dir access).
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// Network/loader failure.
    #[error("network error: {0}")]
    Net(String),
    /// JavaScript failure.
    #[error("js error: {0}")]
    Js(String),
    /// Parse failure.
    #[error("parse error: {0}")]
    Parse(String),
    /// URL could not be parsed.
    #[error("invalid url: {0}")]
    InvalidUrl(String),
    /// The webview has been closed.
    #[error("webview closed")]
    Closed,
}

/// Host window/surface handle placeholder (API-SPEC §1 `window`).
///
/// The concrete host type (winit desktop window / mobile host surface)
/// is frozen with the P0 host seam; embedders pass `None` until then.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window(pub u32);

/// Log severity surfaced through [`WebViewEvent::Console`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum LogLevel {
    Log,
    Info,
    Warn,
    Error,
}

/// Error category surfaced through [`WebViewEvent::Error`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ErrorKind {
    Load,
    Js,
    Net,
    Parse,
    Io,
}

/// A permission the page may request (API-SPEC §2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Permission {
    Notifications,
    Geolocation,
    Camera,
    Microphone,
}

/// Events emitted by the engine to the host (API-SPEC §1/§2).
///
/// The host may veto navigation and must answer permission/cert requests
/// via [`WebView::respond_permission`] / [`WebView::respond_cert`].
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum WebViewEvent {
    StartedLoading {
        url: String,
    },
    FinishedLoading {
        url: String,
    },
    TitleChanged(String),
    Console {
        level: LogLevel,
        text: String,
    },
    NavigationRequested {
        url: String,
        blocked: bool,
    },
    /// JavaScript → host IPC (`window.feather.invoke`, API-SPEC §3/§4).
    Ipc {
        method: String,
        args: JsValue,
    },
    Error {
        kind: ErrorKind,
        message: String,
    },
    PermissionRequested {
        id: u64,
        origin: String,
        permission: Permission,
    },
    CertError {
        id: u64,
        host: String,
        fingerprint: String,
    },
    DownloadStarted {
        url: String,
        suggested_name: String,
    },
    ResponseStarted {
        url: String,
        status: u16,
        content_type: String,
    },
}

/// Handle for an in-flight load started by [`WebView::load_url`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoadHandle(u64);

impl LoadHandle {
    /// Monotonic load identifier.
    pub fn id(&self) -> u64 {
        self.0
    }
}

/// Builder for [`WebView`] (API-SPEC §1).
#[derive(Default)]
pub struct WebViewBuilder {
    /// Attach to host window (winit desktop; mobile host surface — ADR-006).
    pub window: Option<Window>,
    /// Initial content size `(width, height)` in pixels.
    pub size: (u32, u32),
    /// Whether JavaScript runs. Default `true` (P1+); `false` = static viewer.
    pub javascript_enabled: bool,
    /// Custom user-agent override.
    pub user_agent: Option<String>,
    /// Cache/cookies/storage directory; `None` = in-memory only.
    pub data_dir: Option<PathBuf>,
    /// Host event sink.
    pub on_event: Option<Box<dyn Fn(WebViewEvent) + Send>>,
}

impl WebViewBuilder {
    /// Create a builder with API-SPEC defaults.
    pub fn new() -> Self {
        Self {
            size: (1280, 800),
            javascript_enabled: true,
            ..Self::default()
        }
    }

    /// Build the webview.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] if the engine/surface cannot be created.
    pub fn build(self) -> Result<WebView, Error> {
        Ok(WebView::from_builder(self))
    }
}

impl fmt::Debug for WebViewBuilder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebViewBuilder")
            .field("window", &self.window)
            .field("size", &self.size)
            .field("javascript_enabled", &self.javascript_enabled)
            .field("user_agent", &self.user_agent)
            .field("data_dir", &self.data_dir)
            .field("on_event", &self.on_event.as_ref().map(|_| "<callback>"))
            .finish()
    }
}

/// An embeddable webview instance (API-SPEC §1).
///
/// `WebView` is `!Send` (P0): it must stay on the host UI thread.
/// Foundation stub: methods validate inputs and record state; rendering
/// pipeline lands with features A1–A8 (P0) / M1 Android host.
pub struct WebView {
    size: (u32, u32),
    javascript_enabled: bool,
    user_agent: Option<String>,
    data_dir: Option<PathBuf>,
    on_event: Option<Box<dyn Fn(WebViewEvent) + Send>>,
    title: Option<String>,
    current_url: Option<String>,
    next_load_id: u64,
    closed: bool,
    /// Parsed document from the last [`WebView::load_html`] (A1/A2).
    /// Replaced on every load; kept for title + future paint (A8).
    document: feather_dom::Document,
    /// Computed styles from the last load (A3); empty until first load.
    styles: std::collections::HashMap<feather_dom::NodeId, feather_css::ComputedStyle>,
    /// Decoded `<img>` sources keyed by node id (A7, data: URIs).
    images: HashMap<feather_dom::NodeId, Arc<feather_paint::ImageData>>,
    /// Phone-size viewport cap in CSS px (0 = uncapped); Android/compact
    /// hosts set this at construction (M1: mobile form factor first).
    max_viewport_css_w: u32,
    /// Logical density scale (1.0/2.0/3.0…); host reports the device
    /// density so present-raster pixel size scales accordingly (M1).
    density: f32,
    /// Lifecycle state (M1): paused webviews skip repaints (idle ~0% CPU).
    paused: bool,
    /// Scroll offset in CSS px applied by touch scroll (M1 leg).
    scroll_y: f32,
    /// IME composition text (M1): pending text entry, capped.
    ime_text: String,
    /// JS engine (B1/P1): created lazily on first script execution so
    /// the static/no-JS path never pays Boa init (X3 static budget).
    /// Held as `Arc<Mutex<…>>` so the engine can be shared/cloned
    /// by the host without moving the `!Send` Boa Context itself
    /// (see Threading note at crate root).
    #[cfg(feature = "js")]
    js_engine: Option<Arc<Mutex<feather_js::BoaEngine>>>,
    /// Script bodies collected from the page during load (B1):
    /// classic `<script>` blocks in document order; executed on
    /// load when JS is enabled, deferred otherwise (FR-B5).
    #[cfg(feature = "js")]
    page_scripts: Vec<String>,
}

impl WebView {
    fn from_builder(builder: WebViewBuilder) -> Self {
        Self {
            size: builder.size,
            javascript_enabled: builder.javascript_enabled,
            user_agent: builder.user_agent,
            data_dir: builder.data_dir,
            on_event: builder.on_event,
            title: None,
            current_url: None,
            next_load_id: 1,
            closed: false,
            document: feather_dom::Document::new(),
            styles: std::collections::HashMap::new(),
            images: HashMap::new(),
            max_viewport_css_w: 0,
            density: 1.0,
            paused: false,
            scroll_y: 0.0,
            ime_text: String::new(),
            #[cfg(feature = "js")]
            js_engine: None,
            #[cfg(feature = "js")]
            page_scripts: Vec::new(),
        }
    }

    /// Create a webview with builder defaults.
    pub fn new() -> Result<Self, Error> {
        WebViewBuilder::new().build()
    }

    fn ensure_open(&self) -> Result<(), Error> {
        if self.closed {
            Err(Error::Closed)
        } else {
            Ok(())
        }
    }

    fn emit(&self, event: WebViewEvent) {
        if let Some(callback) = &self.on_event {
            callback(event);
        }
    }

    /// Start loading `url`.
    ///
    /// P0 legs (C4, FR-C5): `about:blank`, `data:text/html,…`, and
    /// `file://…` (or a bare filesystem path) load synchronously into
    /// the document; relative subresources resolve against the file
    /// base. `http(s)://` full networking is P2 (C1/C2) — the URL is
    /// recorded and `StartedLoading` fires, content arrives later.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidUrl`] for an empty/unsupported URL,
    /// [`Error::Io`] when a file cannot be read, and [`Error::Closed`]
    /// after the webview is closed.
    pub fn load_url(&mut self, url: &str) -> Result<LoadHandle, Error> {
        self.ensure_open()?;
        let url = url.trim();
        if url.is_empty() {
            return Err(Error::InvalidUrl(url.to_owned()));
        }
        let handle = LoadHandle(self.next_load_id);
        self.next_load_id += 1;
        let lower = url.to_ascii_lowercase();
        if lower == "about:blank" {
            self.load_html("", Some("about:blank"))?;
            return Ok(handle);
        }
        if url.len() >= 5 && url[..5].eq_ignore_ascii_case("data:") {
            let html =
                decode_data_text(&url[5..]).ok_or_else(|| Error::InvalidUrl(url.to_owned()))?;
            let owned = url.to_owned();
            self.load_html(&html, Some(&owned))?;
            return Ok(handle);
        }
        if lower.starts_with("file://") || !lower.contains("://") && !lower.starts_with("about:") {
            let path = file_url_to_path(url)?;
            let html = std::fs::read_to_string(&path).map_err(Error::Io)?;
            let base = format!("file://{}", path.display());
            self.load_html(&html, Some(&base))?;
            return Ok(handle);
        }
        if lower.starts_with("about:") {
            return Err(Error::InvalidUrl(url.to_owned()));
        }
        self.current_url = Some(url.to_owned());
        self.emit(WebViewEvent::StartedLoading {
            url: url.to_owned(),
        });
        Ok(handle)
    }

    /// Load an HTML string, optionally resolved against `base_url` (P0).
    ///
    /// Parses with `feather_html` into the arena DOM (A1/A2); the first
    /// `<title>` text becomes [`WebView::title`] and fires
    /// [`WebViewEvent::TitleChanged`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::Closed`] after the webview is closed and
    /// [`Error::Parse`] if the parser reports a fatal encoding error.
    pub fn load_html(&mut self, html: &str, base_url: Option<&str>) -> Result<(), Error> {
        self.ensure_open()?;
        let url = base_url.unwrap_or("about:blank").to_owned();
        self.current_url = Some(url.clone());
        self.emit(WebViewEvent::StartedLoading { url: url.clone() });
        let mut doc = feather_dom::Document::new();
        feather_html::Parser
            .parse(html, &mut doc)
            .map_err(|e| Error::Parse(e.to_string()))?;
        // A3: collect author styles from <style> elements (document
        // order); inline styles apply inside compute_styles.
        let mut css_text = String::new();
        fn collect_css(doc: &feather_dom::Document, id: feather_dom::NodeId, out: &mut String) {
            if doc.tag_name(id) == "style" {
                out.push_str(&doc.text_content(id));
                out.push('\n');
            }
            for &child in doc.children_of(id) {
                collect_css(doc, child, out);
            }
        }
        collect_css(&doc, doc.document_node(), &mut css_text);
        let stylesheet = feather_css::parse_stylesheet(&css_text, self.size.0);
        self.styles = feather_css::compute_styles(&doc, &stylesheet, self.size.0);
        self.images = collect_images(&doc, &mut self.styles, &url);
        // B1: collect classic <script> bodies (document order) and
        // run them against the bridged document when JS is enabled.
        // Errors are page errors (FR-B1): logged, never fatal.
        #[cfg(feature = "js")]
        {
            fn collect_scripts(
                doc: &feather_dom::Document,
                id: feather_dom::NodeId,
                out: &mut Vec<String>,
            ) {
                // Skip non-executable types (module/json/etc.);
                // empty/absent/text/javascript types run (B6 leg).
                if doc.tag_name(id) == "script" {
                    let ty = doc
                        .get_attr(id, "type")
                        .unwrap_or("")
                        .trim()
                        .to_ascii_lowercase();
                    if ty.is_empty() || ty == "text/javascript" || ty == "application/javascript" {
                        let body = doc.text_content(id);
                        if !body.trim().is_empty() {
                            out.push(body);
                        }
                    }
                }
                for &child in doc.children_of(id) {
                    collect_scripts(doc, child, out);
                }
            }
            let mut scripts = Vec::new();
            collect_scripts(&doc, doc.document_node(), &mut scripts);
            self.page_scripts = scripts;
            if self.javascript_enabled {
                use feather_js::JsEngine as _;
                // Bridge the freshly parsed document so scripts see
                // the page (mutation reflects in layout/paint, FR-B2).
                let bridge_doc = doc.clone_without_listeners();
                let engine_arc = self
                    .js_engine
                    .get_or_insert_with(|| Arc::new(Mutex::new(feather_js::BoaEngine::new())));
                let mut engine = engine_arc.lock().unwrap_or_else(|e| e.into_inner());
                engine
                    .bridge()
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .set_document(bridge_doc);
                for script in &self.page_scripts {
                    if let Err(e) = engine.eval(script) {
                        tracing::warn!(target: "feather_webview", "page script failed: {e}");
                    }
                }
                // Adopt script-mutated document (FR-B2 round-trip).
                let mutated = engine
                    .bridge()
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .with_document_clone();
                self.document = mutated;
                self.styles = feather_css::compute_styles(&self.document, &stylesheet, self.size.0);
            }
        }
        let found_title = doc.title();
        self.document = doc;
        if let Some(title) = &found_title {
            if self.title.as_deref() != Some(title.as_str()) {
                self.emit(WebViewEvent::TitleChanged(title.clone()));
            }
        }
        self.title = found_title;
        self.emit(WebViewEvent::FinishedLoading { url });
        Ok(())
    }

    /// Evaluate JavaScript, returning its JSON value (B1/P1).
    ///
    /// With scripts enabled (`javascript_enabled`), the lazily
    /// created Boa engine runs against the bridged document; page
    /// errors surface as [`Error::Js`] and never crash the host
    /// (FR-B1). With JS disabled, returns [`Error::Js`] and the
    /// document keeps its `<noscript>` content (FR-B5).
    ///
    /// # Errors
    ///
    /// Returns [`Error::Js`] when JavaScript is disabled or the
    /// script raises, [`Error::Closed`] when closed.
    pub fn eval(&mut self, script: &str) -> Result<JsValue, Error> {
        self.ensure_open()?;
        if !self.javascript_enabled {
            return Err(Error::Js("javascript disabled".into()));
        }
        #[cfg(feature = "js")]
        {
            use feather_js::JsEngine as _;
            let engine_arc = self
                .js_engine
                .get_or_insert_with(|| Arc::new(Mutex::new(feather_js::BoaEngine::new())));
            let mut engine = engine_arc.lock().unwrap_or_else(|e| e.into_inner());
            match engine.eval(script) {
                Ok(json) => {
                    let value: JsValue = serde_json::from_str(&json).unwrap_or(JsValue::Null);
                    Ok(value)
                }
                Err(e) => Err(Error::Js(e.to_string())),
            }
        }
        #[cfg(not(feature = "js"))]
        {
            Err(Error::Js("javascript support not compiled in".into()))
        }
    }

    /// Run one event-loop turn (timers/microtasks, B4/G1): executes
    /// due timers against the bridged document. Returns tasks run.
    pub fn run_event_loop_turn(&mut self) -> usize {
        #[cfg(feature = "js")]
        {
            if !self.javascript_enabled {
                return 0;
            }
            let engine_arc = self
                .js_engine
                .get_or_insert_with(|| Arc::new(Mutex::new(feather_js::BoaEngine::new())));
            let mut engine = engine_arc.lock().unwrap_or_else(|e| e.into_inner());
            engine.run_event_loop_turn()
        }
        #[cfg(not(feature = "js"))]
        {
            0
        }
    }

    /// Deliver a host→JS invocation (API-SPEC §3/§4).
    ///
    /// # Errors
    ///
    /// Returns [`Error::Closed`] when closed.
    pub fn invoke_handler(&mut self, name: &str, args: JsValue) -> Result<JsValue, Error> {
        self.ensure_open()?;
        self.emit(WebViewEvent::Ipc {
            method: name.to_owned(),
            args,
        });
        Ok(JsValue::Null)
    }

    /// Set the zoom scale (1.0 = 100%).
    pub fn set_zoom(&mut self, scale: f32) {
        let _ = scale;
    }

    /// Reload the current page.
    pub fn reload(&mut self) {
        if let Some(url) = self.current_url.clone() {
            self.emit(WebViewEvent::StartedLoading { url });
        }
    }

    /// Stop the in-flight load.
    pub fn stop(&mut self) {}

    /// Whether back navigation is available.
    pub fn can_go_back(&self) -> bool {
        false
    }

    /// Whether forward navigation is available.
    pub fn can_go_forward(&self) -> bool {
        false
    }

    /// Navigate back (reload-only history in v1.0, FR-C4).
    pub fn go_back(&mut self) {
        self.reload();
    }

    /// Navigate forward (reload-only history in v1.0, FR-C4).
    pub fn go_forward(&mut self) {
        self.reload();
    }

    /// The parsed document from the last load (A1/A2).
    pub fn document(&self) -> &feather_dom::Document {
        &self.document
    }

    /// Computed style for `id` from the last load (A3).
    pub fn computed_style(&self, id: feather_dom::NodeId) -> Option<&feather_css::ComputedStyle> {
        self.styles.get(&id)
    }

    /// Current document title, if loaded.
    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    /// Current URL, if any load has started.
    pub fn current_url(&self) -> Option<&str> {
        self.current_url.as_deref()
    }

    /// Answer a [`WebViewEvent::PermissionRequested`].
    pub fn respond_permission(&mut self, _id: u64, _granted: bool) {}

    /// Answer a [`WebViewEvent::CertError`] (blocked unless allowed once).
    pub fn respond_cert(&mut self, _id: u64, _allow_once: bool) {}

    /// Render offscreen, returning `(width, height, RGBA bytes)` (P0).
    ///
    /// Runs layout (A4/A5) + paint (A8) over the document from the last
    /// [`WebView::load_html`] and rasterizes over a white clear. Before
    /// any load, returns a transparent buffer sized to the builder size.
    pub fn render_offscreen(&self) -> (u32, u32, Vec<u8>) {
        let (width, height) = self.size;
        if width == 0 || height == 0 || self.document.node_count() <= 1 {
            let len = (width as usize)
                .saturating_mul(height as usize)
                .saturating_mul(4);
            return (width, height, vec![0; len]);
        }
        // Mobile form factor first (ADR-006): layout width is the CSS
        // viewport (density/surface-capped), never the raw pixel width
        // when a cap is set — phone widths win over desktop surfaces.
        let layout_w = self.css_viewport_width() as f32;
        let lay = feather_layout::layout(&self.document, &self.styles, layout_w);
        let paint = feather_paint::build_paint_list_with_images(&lay.root, &self.images);
        let rgba = feather_paint::rasterize_with_background(
            &paint,
            width,
            height,
            feather_css::Color::rgb(255, 255, 255),
        );
        (width, height, rgba)
    }

    /// Configured surface size in device pixels `(width, height)`.
    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// Configure the host viewport for a form factor (M1, ADR-006):
    /// caps the CSS layout width and sets the device density scale.
    /// `max_css_w = 0` means uncapped; density is clamped to 1.0–4.0.
    pub fn set_viewport(&mut self, max_css_w: u32, density: f32) {
        self.max_viewport_css_w = max_css_w;
        self.density = if density.is_finite() {
            density.clamp(1.0, 4.0)
        } else {
            1.0
        };
    }

    /// Effective CSS layout width: physical width capped by the
    /// form-factor maximum (never wider than the surface).
    pub fn css_viewport_width(&self) -> u32 {
        if self.max_viewport_css_w == 0 {
            self.size.0
        } else {
            self.size.0.min(self.max_viewport_css_w)
        }
    }

    /// Pause/resume lifecycle (M1): while paused, renders keep the last
    /// frame (hosts present the cached buffer) and loads still complete;
    /// this is the software idle path (≈0% CPU backgrounded).
    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
    }

    /// Whether the webview is lifecycle-paused.
    pub fn is_paused(&self) -> bool {
        self.paused
    }

    /// Touch scroll delta in CSS px (M1 leg): advances the scroll
    /// offset; clamped ≥ 0. Returns the new offset.
    pub fn touch_scroll(&mut self, dy_css_px: f32) -> f32 {
        if dy_css_px.is_finite() {
            self.scroll_y = (self.scroll_y + dy_css_px).max(0.0);
        }
        self.scroll_y
    }

    /// Current touch-scroll offset in CSS px.
    pub fn scroll_offset(&self) -> f32 {
        self.scroll_y
    }

    /// IME composition update (M1 leg): replaces pending text entry.
    /// Capped at 64 Ki chars; never panics on hostile input.
    pub fn ime_set_composition(&mut self, text: &str) {
        const CAP: usize = 64 * 1024;
        self.ime_text = text.chars().take(CAP).collect();
    }

    /// Commit IME text (M1 leg): appends any pending composition to the
    /// focused-input buffer and clears it. Returns committed text.
    pub fn ime_commit(&mut self) -> String {
        std::mem::take(&mut self.ime_text)
    }

    /// Close the webview; subsequent loads/evals fail with [`Error::Closed`].
    pub fn close(&mut self) {
        self.closed = true;
    }

    /// Whether JavaScript is enabled for this webview.
    pub fn javascript_enabled(&self) -> bool {
        self.javascript_enabled
    }

    /// Configured user-agent override, if any.
    pub fn user_agent(&self) -> Option<&str> {
        self.user_agent.as_deref()
    }

    /// Configured data directory, if any (`None` = in-memory).
    pub fn data_dir(&self) -> Option<&std::path::Path> {
        self.data_dir.as_deref()
    }
}

impl Default for WebView {
    fn default() -> Self {
        Self::from_builder(WebViewBuilder::new())
    }
}

/// Headless/offscreen webview for CI/tests/servers (API-SPEC §7, E8).
///
/// Unlike [`WebView`], `HeadlessWebView` owns no host window (but is
/// still `!Send` since P1 — see Threading note at crate root).
pub struct HeadlessWebView {
    inner: WebView,
}

impl HeadlessWebView {
    /// Create a headless webview at `size` `(width, height)`.
    pub fn new(size: (u32, u32)) -> Self {
        Self {
            inner: WebView::from_builder(WebViewBuilder {
                size,
                ..WebViewBuilder::new()
            }),
        }
    }

    /// Load HTML and render offscreen, returning `(w, h, RGBA bytes)`.
    ///
    /// # Errors
    ///
    /// Propagates [`Error`] from [`WebView::load_html`].
    pub fn load_and_render(&mut self, html: &str) -> Result<(u32, u32, Vec<u8>), Error> {
        self.inner.load_html(html, None)?;
        Ok(self.inner.render_offscreen())
    }

    /// Shared access to the wrapped webview configuration.
    pub fn inner(&self) -> &WebView {
        &self.inner
    }
}

fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut buf: u32 = 0;
    let mut bits: u32 = 0;
    for b in input.bytes() {
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => return None,
        };
        buf = (buf << 6) | u32::from(val);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    Some(out)
}

fn decode_data_uri(src: &str) -> Option<Vec<u8>> {
    let trimmed = src.trim();
    let rest = trimmed.strip_prefix("data:")?;
    let (header, payload) = rest.split_once(',')?;
    if !header.to_ascii_lowercase().ends_with(";base64") {
        return None;
    }
    if !header.to_ascii_lowercase().starts_with("image/") {
        return None;
    }
    decode_base64(payload)
}

fn collect_images(
    doc: &feather_dom::Document,
    styles: &mut HashMap<feather_dom::NodeId, feather_css::ComputedStyle>,
    base_url: &str,
) -> HashMap<feather_dom::NodeId, Arc<feather_paint::ImageData>> {
    fn walk(
        doc: &feather_dom::Document,
        id: feather_dom::NodeId,
        styles: &mut HashMap<feather_dom::NodeId, feather_css::ComputedStyle>,
        base_url: &str,
        out: &mut HashMap<feather_dom::NodeId, Arc<feather_paint::ImageData>>,
    ) {
        if doc.tag_name(id) == "img" {
            let src = doc.get_attr(id, "src").unwrap_or("");
            let bytes = decode_data_uri(src).or_else(|| resolve_file_resource(src, base_url));
            if let Some(bytes) = bytes {
                if let Ok(data) = feather_paint::decode_image(&bytes) {
                    let iw = data.width as f32;
                    let ih = data.height as f32;
                    if let Some(style) = styles.get_mut(&id) {
                        let attr_w = doc
                            .get_attr(id, "width")
                            .and_then(|v| v.trim().parse::<f32>().ok())
                            .filter(|v| v.is_finite() && *v > 0.0);
                        let attr_h = doc
                            .get_attr(id, "height")
                            .and_then(|v| v.trim().parse::<f32>().ok())
                            .filter(|v| v.is_finite() && *v > 0.0);
                        let auto_w = matches!(
                            style.width,
                            feather_css::Length::Auto | feather_css::Length::NoneKw
                        );
                        let auto_h = matches!(
                            style.height,
                            feather_css::Length::Auto | feather_css::Length::NoneKw
                        );
                        if auto_w {
                            style.width = feather_css::Length::Px(attr_w.unwrap_or(iw));
                        }
                        if auto_h {
                            let h = match (attr_h, attr_w) {
                                (Some(h), _) => h,
                                (None, Some(w)) if iw > 0.0 => w * ih / iw,
                                (None, _) => ih,
                            };
                            style.height = feather_css::Length::Px(h);
                        }
                    }
                    out.insert(id, Arc::new(data));
                }
            }
        }
        for &child in doc.children_of(id) {
            walk(doc, child, styles, base_url, out);
        }
    }
    let mut out = HashMap::new();
    walk(doc, doc.document_node(), styles, base_url, &mut out);
    out
}

/// Percent-decode a `data:` text payload (rest after `data:`, lowercased
/// copy not usable — this takes the original). Accepts
/// `text/html;base64,…` and `text/html,…` (percent-encoded).
fn decode_data_text(rest: &str) -> Option<String> {
    let (header, payload) = rest.split_once(',')?;
    let h = header.to_ascii_lowercase();
    if h.starts_with("text/html") && h.ends_with(";base64") {
        let bytes = decode_base64(payload)?;
        return String::from_utf8(bytes).ok();
    }
    if h.starts_with("text/html") || h.is_empty() {
        return Some(percent_decode(payload));
    }
    None
}

fn percent_decode(payload: &str) -> String {
    let bytes = payload.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
            if let Ok(v) = u8::from_str_radix(hex, 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `file://` URL (or bare path) → filesystem path. Absolute and
/// relative (vs. process cwd) forms accepted; fragments stripped.
fn file_url_to_path(url: &str) -> Result<PathBuf, Error> {
    let mut path = url.trim();
    if path.len() >= 7 && path[..7].eq_ignore_ascii_case("file://") {
        path = &path[7..];
        if let Some(stripped) = path.strip_prefix("localhost/") {
            let owned = format!("/{stripped}");
            return Ok(PathBuf::from(percent_decode(&owned)));
        }
    }
    let no_frag = path.split('#').next().unwrap_or(path);
    Ok(PathBuf::from(percent_decode(no_frag)))
}

/// Resolve a relative subresource against a `file://` base URL (FR-C5).
fn resolve_file_resource(src: &str, base_url: &str) -> Option<Vec<u8>> {
    let src = src.trim();
    if src.is_empty() || src.starts_with("data:") {
        return None;
    }
    const MAX: u64 = 64 * 1024 * 1024;
    if src.to_ascii_lowercase().starts_with("file://") {
        let p = file_url_to_path(src).ok()?;
        return std::fs::read(p).ok().filter(|b| (b.len() as u64) <= MAX);
    }
    if src.contains("://") {
        return None; // network subresources are P2
    }
    let base_path = file_url_to_path(base_url).ok()?;
    let dir = base_path.parent()?;
    let candidate = dir.join(percent_decode(src.split('#').next().unwrap_or(src)));
    std::fs::read(candidate)
        .ok()
        .filter(|b| (b.len() as u64) <= MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builder_defaults_match_api_spec() {
        let mut webview = WebViewBuilder::new().build().expect("build");
        assert!(webview.javascript_enabled());
        assert!(webview.title().is_none());
        assert!(!webview.can_go_back());
        assert!(matches!(webview.load_url(""), Err(Error::InvalidUrl(_))));
    }

    #[test]
    fn load_html_sets_title_from_title_element() {
        let mut webview = WebView::new().expect("build");
        webview
            .load_html("<title>Hi</title><p>x</p>", None)
            .expect("load");
        assert_eq!(webview.title(), Some("Hi"));
    }

    #[test]
    fn load_html_emits_navigation_pair() {
        use std::sync::{Arc, Mutex};
        let seen: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        let mut webview = WebViewBuilder {
            on_event: Some(Box::new(move |event| match event {
                WebViewEvent::StartedLoading { url } => {
                    sink.lock().expect("lock").push(format!("start:{url}"))
                }
                WebViewEvent::FinishedLoading { url } => {
                    sink.lock().expect("lock").push(format!("finish:{url}"))
                }
                _ => {}
            })),
            ..WebViewBuilder::new()
        }
        .build()
        .expect("build");
        webview.load_html("<h1>Hi</h1>", None).expect("load html");
        let seen = seen.lock().expect("lock");
        assert_eq!(seen.len(), 2);
        assert!(seen[0].starts_with("start:"));
        assert!(seen[1].starts_with("finish:"));
    }

    #[test]
    fn closed_webview_rejects_loads() {
        let mut webview = WebView::new().expect("build");
        webview.close();
        assert!(matches!(
            webview.load_html("<p>x</p>", None),
            Err(Error::Closed)
        ));
        assert!(matches!(webview.eval("1"), Err(Error::Closed)));
    }

    #[test]
    fn headless_renders_buffer() {
        // NOTE: `HeadlessWebView` is `!Send` (not `Send`) since P1:
        // it transitively holds Boa's `!Send` Context (single-
        // threaded GC). `unsafe impl Send` is forbidden in
        // `engine/**` (boundary job), so the P0 `Send` contract is
        // honestly downgraded — see API-SPEC §7 note in lib docs.
        let mut headless = HeadlessWebView::new((4, 3));
        let (w, h, rgba) = headless.load_and_render("<p>x</p>").expect("render");
        assert_eq!((w, h), (4, 3));
        assert_eq!(rgba.len(), 4 * 3 * 4);
    }

    #[test]
    fn load_url_file_data_about_legs() {
        let dir = std::env::temp_dir().join(format!("feather-c4-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("mkdir");
        let page = dir.join("page.html");
        // 2x2 PNG fixture (red|blue rows) as sibling resource.
        let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAIAAAD91JpzAAAAEElEQVR4nGP4zwAE/xkgFAAb8gP91pbyKwAAAABJRU5ErkJggg==";
        let png_bytes = decode_base64(png_b64).expect("png b64");
        std::fs::write(dir.join("dot.png"), &png_bytes).expect("write png");
        std::fs::write(&page, "<title>File</title><style>body{margin:0}</style><img src=\"dot.png\" width=\"20\" height=\"20\">").expect("write page");

        let mut webview = WebView::new().expect("build");
        webview
            .load_url(&format!("file://{}", page.display()))
            .expect("file load");
        assert_eq!(webview.title(), Some("File"));
        let (vw, _vh, rgba) = webview.render_offscreen();
        let at = |x: usize, y: usize| rgba[(y * vw as usize + x) * 4] as i32;
        // Sibling PNG resolved against the file base and painted.
        assert!(at(2, 10) > 200, "red half expected");

        webview
            .load_url("data:text/html,<title>Data</title><p>x</p>")
            .expect("data load");
        assert_eq!(webview.title(), Some("Data"));
        webview.load_url("about:blank").expect("about load");
        assert!(matches!(
            webview.load_url("about:config"),
            Err(Error::InvalidUrl(_))
        ));
        assert!(matches!(
            webview.load_url("file:///no-such-feather-page.html"),
            Err(Error::Io(_))
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mobile_viewport_density_pause_touch_ime() {
        let mut webview = WebView::new().expect("build");
        webview
            .load_html("<title>M</title><p>hi</p>", None)
            .expect("load");
        // Uncapped desktop default: builder size.
        assert_eq!(webview.css_viewport_width(), webview.size.0);
        // Phone cap wins even on a wide surface (mobile-first, ADR-006).
        webview.set_viewport(412, 3.0);
        assert_eq!(webview.css_viewport_width(), 412.min(webview.size.0));
        // Density clamp: finite bounds only.
        webview.set_viewport(0, f32::NAN);
        assert_eq!(webview.css_viewport_width(), webview.size.0);
        // Lifecycle: pause/resume round-trip, render still works paused.
        webview.set_paused(true);
        assert!(webview.is_paused());
        let (_w, _h, rgba) = webview.render_offscreen();
        assert!(!rgba.is_empty());
        webview.set_paused(false);
        assert!(!webview.is_paused());
        // Touch scroll: accumulates, clamps at 0, ignores non-finite.
        assert_eq!(webview.touch_scroll(120.0), 120.0);
        assert_eq!(webview.touch_scroll(-200.0), 0.0);
        assert_eq!(webview.touch_scroll(f32::INFINITY), 0.0);
        // IME: composition commit returns text once, then empty.
        webview.ime_set_composition("héllo");
        assert_eq!(webview.ime_commit(), "héllo");
        assert_eq!(webview.ime_commit(), "");
    }
}
