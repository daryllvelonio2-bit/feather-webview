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
//! [`HeadlessWebView`] is `Send` for test/CI/server use.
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

use std::fmt;
use std::path::PathBuf;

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

    /// Start loading `url` (P2 networking; stub validates/records).
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidUrl`] for an empty URL and [`Error::Closed`]
    /// after the webview is closed.
    pub fn load_url(&mut self, url: &str) -> Result<LoadHandle, Error> {
        self.ensure_open()?;
        if url.trim().is_empty() {
            return Err(Error::InvalidUrl(url.to_owned()));
        }
        let handle = LoadHandle(self.next_load_id);
        self.next_load_id += 1;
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

    /// Evaluate JavaScript, returning its JSON value (P1+).
    ///
    /// # Errors
    ///
    /// Returns [`Error::Js`] when JavaScript is disabled or unavailable
    /// in this build, and [`Error::Closed`] when closed.
    pub fn eval(&mut self, script: &str) -> Result<JsValue, Error> {
        self.ensure_open()?;
        if !self.javascript_enabled {
            return Err(Error::Js("javascript disabled".into()));
        }
        Err(Error::Js(format!(
            "script engine not initialized yet (P1): {script}"
        )))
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
        let lay = feather_layout::layout(&self.document, &self.styles, width as f32);
        let paint = feather_paint::build_paint_list(&lay.root);
        let rgba = feather_paint::rasterize_with_background(
            &paint,
            width,
            height,
            feather_css::Color::rgb(255, 255, 255),
        );
        (width, height, rgba)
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
/// Unlike [`WebView`], `HeadlessWebView` is `Send`: it owns no host window.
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
    fn headless_is_send_and_renders_buffer() {
        fn assert_send<T: Send>() {}
        assert_send::<HeadlessWebView>();
        let mut headless = HeadlessWebView::new((4, 3));
        let (w, h, rgba) = headless.load_and_render("<p>x</p>").expect("render");
        assert_eq!((w, h), (4, 3));
        assert_eq!(rgba.len(), 4 * 3 * 4);
    }
}
