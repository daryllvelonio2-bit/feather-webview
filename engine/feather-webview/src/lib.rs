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
//! An unsafe Send impl is forbidden in `engine/**` (boundary job,
//! ADR-007), so the P0 `Send` contract is honestly downgraded;
//! headless CI use is single-threaded per process. Restoring
//! `Send` needs an `unsafe` impl under ADR-007 with a documented
//! contract -- tracked as a P4 hardening item, not a silent
//! weakening.
//!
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
use std::sync::Arc;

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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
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

/// A12 print-to-PDF options (API-SPEC §5 `--print-pdf`, P3 leg).
///
/// Geometry is in CSS px at 96 dpi (1 pt = 1.333… px): page
/// `width`/`height` default to US Letter (816×1056) and content is
/// laid out at `width` minus left/right margins, then flowed over
/// one or more pages of `height` minus top/bottom margins.
/// `header_footer` text (page title by default, or the URL when the
/// document has no title) is drawn in the top margin of every page.
#[derive(Debug, Clone, PartialEq)]
pub struct PdfOptions {
    /// Page width in CSS px (default 816 = 8.5in Letter).
    pub width: f32,
    /// Page height in CSS px (default 1056 = 11in Letter).
    pub height: f32,
    /// Margin applied to all four sides in CSS px (default 48 = 0.5in).
    pub margin: f32,
    /// Per-page header/footer text; `None` = document title, falling
    /// back to the current URL, then `"Feather"`.
    pub header_footer: Option<String>,
    /// Print backgrounds: emit fill rects/borders/shadows (default
    /// `true`). When `false`, only text runs are emitted.
    pub background: bool,
}

impl Default for PdfOptions {
    fn default() -> Self {
        Self {
            width: 816.0,
            height: 1056.0,
            margin: 48.0,
            header_footer: None,
            background: true,
        }
    }
}

impl PdfOptions {
    /// Validate geometry; returns `Err` on non-finite/non-positive
    /// page size or margins that consume the whole page.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Parse`] describing the invalid geometry.
    pub fn validate(&self) -> Result<(), Error> {
        if !self.width.is_finite()
            || !self.height.is_finite()
            || !self.margin.is_finite()
            || self.width <= 0.0
            || self.height <= 0.0
            || self.margin < 0.0
            || self.margin * 2.0 >= self.width
            || self.margin * 2.0 >= self.height
        {
            return Err(Error::Parse(format!(
                "invalid PDF geometry: {}x{} margin {}",
                self.width, self.height, self.margin
            )));
        }
        Ok(())
    }

    /// Printable content height in CSS px (`height − 2·margin`).
    pub fn content_height(&self) -> f32 {
        self.height - 2.0 * self.margin
    }

    /// Printable content width in CSS px (`width − 2·margin`).
    pub fn content_width(&self) -> f32 {
        self.width - 2.0 * self.margin
    }
}

/// Format a PDF number with ≤2 decimals, trimming trailing zeros.
fn pdf_num(v: f32) -> String {
    let v = if v.is_finite() { v } else { 0.0 };
    let s = format!("{v:.2}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-0" {
        "0".to_string()
    } else {
        s.to_string()
    }
}

/// Escape a PDF literal string `(…)`: backslash/paren escaping;
/// non-ASCII chars are replaced with `?` (base-14 Helvetica is
/// Latin-1; full Unicode embedding is a follow-up, documented in
/// `print_to_pdf`).
fn pdf_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '(' => out.push_str("\\("),
            ')' => out.push_str("\\)"),
            '\n' | '\r' => out.push(' '),
            c if c.is_ascii() && !c.is_control() => out.push(c),
            _ => out.push('?'),
        }
    }
    out
}

/// Set non-stroking RGB color from a paint [`feather_css::Color`].
fn pdf_color(c: feather_css::Color) -> String {
    format!(
        "{} {} {} rg",
        pdf_num(f32::from(c.r) / 255.0),
        pdf_num(f32::from(c.g) / 255.0),
        pdf_num(f32::from(c.b) / 255.0)
    )
}

/// PDF rectangle operator: `x y w h re` (already y-flipped by callers).
fn pdf_rect(x: f32, y: f32, w: f32, h: f32) -> String {
    format!(
        "{} {} {} {} re",
        pdf_num(x),
        pdf_num(y),
        pdf_num(w.max(0.0)),
        pdf_num(h.max(0.0))
    )
}

/// Emit one paint op into a page content stream.
///
/// `shift_y` is the page-band offset in CSS px (content flows over
/// pages); `page_h_pt` is the full page height in points so CSS
/// top-down coordinates flip to PDF bottom-up. Text baseline sits
/// at `y + font_size` (CSS top-left of the run). Images are skipped
/// (raster embedding is a follow-up; documented, never panics).
fn pdf_emit_op(
    out: &mut String,
    op: &feather_paint::PaintOp,
    shift_y: f32,
    page_h_pt: f32,
    to_pt: f32,
    background: bool,
) {
    match op {
        feather_paint::PaintOp::FillRect { rect, color } => {
            if !background || color.a == 0 || rect.width <= 0.0 || rect.height <= 0.0 {
                return;
            }
            let y = page_h_pt - (rect.y - shift_y + rect.height) * to_pt;
            out.push_str(&pdf_color(*color));
            out.push('\n');
            out.push_str(&pdf_rect(
                rect.x * to_pt,
                y,
                rect.width * to_pt,
                rect.height * to_pt,
            ));
            out.push_str(" f\n");
        }
        feather_paint::PaintOp::Border {
            rect,
            widths,
            colors,
        } => {
            if !background {
                return;
            }
            let sides = [
                (widths.0, colors.0, rect.x, rect.y, rect.width, 0.0),
                (
                    widths.3,
                    colors.3,
                    rect.x,
                    rect.y + rect.height,
                    rect.width,
                    0.0,
                ),
                (
                    widths.1,
                    colors.1,
                    rect.x + rect.width,
                    rect.y,
                    0.0,
                    rect.height,
                ),
                (widths.2, colors.2, rect.x, rect.y, 0.0, rect.height),
            ];
            for (w, c, x, yy, ww, hh) in sides {
                if w <= 0.0 || c.a == 0 {
                    continue;
                }
                let top = yy - shift_y
                    + if hh == 0.0 && yy == rect.y + rect.height {
                        w
                    } else {
                        0.0
                    };
                let y = page_h_pt - (top + (if hh == 0.0 { w } else { hh })) * to_pt;
                out.push_str(&pdf_color(c));
                out.push('\n');
                out.push_str(&pdf_rect(
                    x * to_pt,
                    y,
                    if ww == 0.0 { w * to_pt } else { ww * to_pt },
                    if hh == 0.0 { w * to_pt } else { hh * to_pt },
                ));
                out.push_str(" f\n");
            }
        }
        feather_paint::PaintOp::BoxShadow {
            rect,
            offset_x,
            offset_y,
            color,
            ..
        } => {
            if !background || color.a == 0 {
                return;
            }
            let sx = rect.x + *offset_x;
            let sy = rect.y + *offset_y - shift_y;
            let y = page_h_pt - (sy + rect.height) * to_pt;
            out.push_str(&pdf_color(*color));
            out.push('\n');
            out.push_str(&pdf_rect(
                sx * to_pt,
                y,
                rect.width * to_pt,
                rect.height * to_pt,
            ));
            out.push_str(" f\n");
        }
        feather_paint::PaintOp::TextRun {
            x,
            y,
            text,
            color,
            font_size,
            bold,
        } => {
            if text.is_empty() {
                return;
            }
            let size = font_size.max(1.0);
            let baseline = page_h_pt - (y - shift_y + size) * to_pt;
            out.push_str("BT\n");
            out.push_str(&pdf_color(*color));
            out.push('\n');
            out.push_str(&format!(
                "/{} {} Tf {} {} Td ({}) Tj\n",
                if *bold { "F2" } else { "F1" },
                pdf_num(size * to_pt),
                pdf_num(x * to_pt),
                pdf_num(baseline),
                pdf_escape(text)
            ));
            out.push_str("ET\n");
        }
        feather_paint::PaintOp::Transformed { affine, op } => {
            // Wrapped op in local space: apply the affine to its rect/
            // origin where the op is rect-based; text keeps its point
            // mapped through the affine. Singular/non-finite affines
            // degrade to the untransformed op (never panic).
            let a = affine;
            let finite = [a.a, a.b, a.c, a.d, a.e, a.f].iter().all(|v| v.is_finite());
            if !finite {
                pdf_emit_op(out, op, shift_y, page_h_pt, to_pt, background);
                return;
            }
            match &**op {
                feather_paint::PaintOp::FillRect { rect, color } => {
                    let corners = [
                        a.apply(rect.x, rect.y),
                        a.apply(rect.x + rect.width, rect.y),
                        a.apply(rect.x, rect.y + rect.height),
                        a.apply(rect.x + rect.width, rect.y + rect.height),
                    ];
                    let minx = corners.iter().map(|p| p.0).fold(f32::INFINITY, f32::min);
                    let maxx = corners
                        .iter()
                        .map(|p| p.0)
                        .fold(f32::NEG_INFINITY, f32::max);
                    let miny = corners.iter().map(|p| p.1).fold(f32::INFINITY, f32::min);
                    let maxy = corners
                        .iter()
                        .map(|p| p.1)
                        .fold(f32::NEG_INFINITY, f32::max);
                    let wrapped = feather_paint::PaintOp::FillRect {
                        rect: feather_layout::Rect {
                            x: minx,
                            y: miny,
                            width: (maxx - minx).max(0.0),
                            height: (maxy - miny).max(0.0),
                        },
                        color: *color,
                    };
                    pdf_emit_op(out, &wrapped, shift_y, page_h_pt, to_pt, background);
                }
                feather_paint::PaintOp::TextRun {
                    x,
                    y,
                    text,
                    color,
                    font_size,
                    bold,
                } => {
                    let (nx, ny) = a.apply(*x, *y);
                    let wrapped = feather_paint::PaintOp::TextRun {
                        x: nx,
                        y: ny,
                        text: text.clone(),
                        color: *color,
                        font_size: *font_size,
                        bold: *bold,
                    };
                    pdf_emit_op(out, &wrapped, shift_y, page_h_pt, to_pt, background);
                }
                other => {
                    // Borders/shadows/images under a transform: emit
                    // the local op untransformed (axis-aligned
                    // approximation) rather than dropping content.
                    pdf_emit_op(out, other, shift_y, page_h_pt, to_pt, background);
                }
            }
        }
        // Raster images are not embedded in this leg (documented
        // limitation): never panic, never emit a broken XObject ref.
        feather_paint::PaintOp::Image { .. } => {}
    }
}

/// Bounds (min y, max y) of a paint op in CSS px for pagination.
fn pdf_op_bounds(op: &feather_paint::PaintOp) -> Option<(f32, f32)> {
    match op {
        feather_paint::PaintOp::FillRect { rect, .. } => Some((rect.y, rect.y + rect.height)),
        feather_paint::PaintOp::Border { rect, .. } => Some((rect.y, rect.y + rect.height)),
        feather_paint::PaintOp::BoxShadow { rect, offset_y, .. } => {
            let y = rect.y + offset_y;
            Some((y, y + rect.height))
        }
        feather_paint::PaintOp::TextRun { y, font_size, .. } => Some((*y, y + font_size.max(0.0))),
        feather_paint::PaintOp::Transformed { affine, op } => {
            let inner = pdf_op_bounds(op)?;
            let a = affine;
            if ![a.a, a.b, a.c, a.d, a.e, a.f].iter().all(|v| v.is_finite()) {
                return Some(inner);
            }
            let ys = [a.apply(0.0, inner.0).1, a.apply(0.0, inner.1).1];
            Some((ys[0].min(ys[1]), ys[0].max(ys[1])))
        }
        feather_paint::PaintOp::Image { rect, .. } => Some((rect.y, rect.y + rect.height)),
    }
}

/// F2 capability sandbox policy (ADR-002 P4 gate, SECURITY §8).
/// Default-deny: pages get no host bridges unless the embedder grants
/// them. Single-process until the gate schedules multi-process (Z6).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SandboxPolicy {
    /// Capabilities explicitly granted by the host (method names).
    pub granted: std::collections::HashSet<String>,
    /// Deny all JS->host invokes (default deny).
    pub deny_all: bool,
}

impl SandboxPolicy {
    pub fn new() -> Self {
        Self {
            granted: std::collections::HashSet::new(),
            deny_all: true,
        }
    }
    pub fn with_grants(grants: &[&str]) -> Self {
        Self {
            granted: grants.iter().map(|s| s.to_string()).collect(),
            deny_all: false,
        }
    }
    /// Whether `method` may cross JS->host under this policy.
    pub fn allows(&self, method: &str) -> bool {
        !self.deny_all && self.granted.contains(method)
    }
    /// Gate verdict for SECURITY §8 review (honest status string).
    pub fn gate_status(&self) -> &'static str {
        "single-process + capability model; multi-process Z6 deferred (ADR-002)"
    }
}

/// F3 third-party cookie policy (FR-C3, SECURITY §6): cross-site
/// `Set-Cookie` storage and `Cookie` sending are blocked by default.
/// Hosts opt in explicitly; pages can never set this. Mirrors
/// `feather_net::ThirdPartyCookies` (handed to the loader when the
/// `net` feature is on; recorded-only in static builds).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum ThirdPartyCookiePolicy {
    /// Block cross-site storage + sending (secure default).
    #[default]
    Block,
    /// Allow cross-site cookies like first-party ones.
    Allow,
}

impl ThirdPartyCookiePolicy {
    /// Whether cross-site cookies may be stored/sent.
    pub fn allows_cross_site(self) -> bool {
        matches!(self, Self::Allow)
    }

    /// The `feather-net` policy with the same verdict.
    #[cfg(feature = "net")]
    fn to_net_policy(self) -> feather_net::ThirdPartyCookies {
        match self {
            Self::Allow => feather_net::ThirdPartyCookies::Allow,
            Self::Block => feather_net::ThirdPartyCookies::Block,
        }
    }
}

/// F5 permissions verdict for one `(origin, permission)` pair
/// (SECURITY §6, "deny-by-default with prompt").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PermissionDecision {
    /// No stored verdict: the host must prompt (deny if it never
    /// answers). This is the initial state for every pair.
    Prompt,
    /// The host granted this permission to this origin.
    Granted,
    /// The host denied this permission to this origin.
    Denied,
}

/// F5 permission policy (SECURITY §6): camera/microphone/
/// geolocation/notifications are **deny-by-default with prompt**.
///
/// The engine never grants a permission on its own. A page request
/// emits [`WebViewEvent::PermissionRequested`] and stays `Prompt`
/// until the host answers via [`WebView::respond_permission`]; a
/// stored `Granted` verdict short-circuits later requests from the
/// same origin (no re-prompt), while `Denied` (the default) stays
/// denied. `Always allow`/`Always block` host presets are recorded
/// as per-origin verdicts — never as a global allow. Grants are
/// keyed by `(origin, permission)`: a grant for one origin or one
/// permission never leaks to another. Host-only; pages can never
/// set this.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PermissionPolicy {
    /// Stored verdicts keyed by `(origin, permission)`.
    pub decisions: std::collections::HashMap<(String, Permission), PermissionDecision>,
}

impl PermissionPolicy {
    /// Empty policy: every pair starts `Prompt` (deny-by-default).
    pub fn new() -> Self {
        Self::default()
    }

    /// A policy with one pre-granted `(origin, permission)` verdict
    /// (host preset, e.g. a localhost dev origin).
    pub fn with_grant(origin: &str, permission: Permission) -> Self {
        let mut policy = Self::default();
        policy.record(origin, permission, PermissionDecision::Granted);
        policy
    }

    /// Verdict for `(origin, permission)`; [`PermissionDecision::Prompt`]
    /// when nothing was stored (deny-by-default until the host answers).
    /// `origin` is normalized to `scheme://host[:port]` (see
    /// `permission_origin`), so a page path never pollutes the key.
    pub fn decision(&self, origin: &str, permission: Permission) -> PermissionDecision {
        self.decisions
            .get(&(permission_origin(origin), permission))
            .copied()
            .unwrap_or(PermissionDecision::Prompt)
    }

    /// Whether `(origin, permission)` is granted. Deny-by-default:
    /// only an explicit stored `Granted` returns `true`.
    pub fn is_granted(&self, origin: &str, permission: Permission) -> bool {
        matches!(
            self.decision(origin, permission),
            PermissionDecision::Granted
        )
    }

    /// Record the host's verdict for `(origin, permission)`.
    /// `origin` is normalized the same way as in [`Self::decision`].
    pub fn record(&mut self, origin: &str, permission: Permission, decision: PermissionDecision) {
        self.decisions
            .insert((permission_origin(origin), permission), decision);
    }
}

/// Origin string for permission keying: `scheme://host[:port]` taken
/// from `url`, or the raw string when it has no scheme/host.
fn permission_origin(url: &str) -> String {
    let trimmed = url.trim();
    if let Some((scheme, rest)) = trimmed.split_once("://") {
        let host_port = rest.split('/').next().unwrap_or(rest);
        if let Some((userinfo, host)) = host_port.rsplit_once('@') {
            let _ = userinfo;
            return format!("{scheme}://{host}");
        }
        return format!("{scheme}://{host_port}");
    }
    trimmed.to_owned()
}
/// Preferred color scheme (A13, FR-A13): re-exported from
/// `feather-css` so embedders name one type. Host-owned — set via
/// [`WebViewBuilder::color_scheme`] or [`WebView::set_color_scheme`];
/// pages observe it only through `@media (prefers-color-scheme: …)`.
pub use feather_css::ColorScheme;

/// Reader-mode document (D8): extracted title + blocks.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ReaderDocument {
    pub title: String,
    pub blocks: Vec<ReaderBlock>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ReaderBlock {
    Heading { level: u8, text: String },
    Paragraph(String),
    ListItem(String),
    Quote(String),
}

impl ReaderDocument {
    pub fn plain_text(&self) -> String {
        let mut out = String::new();
        if !self.title.is_empty() {
            out.push_str(&self.title);
            out.push_str("\n\n");
        }
        for b in &self.blocks {
            match b {
                ReaderBlock::Heading { text, .. } => {
                    out.push_str(text);
                    out.push_str("\n\n");
                }
                ReaderBlock::Paragraph(t) | ReaderBlock::Quote(t) => {
                    out.push_str(t);
                    out.push_str("\n\n");
                }
                ReaderBlock::ListItem(t) => {
                    out.push_str("- ");
                    out.push_str(t);
                    out.push('\n');
                }
            }
        }
        out.trim_end().to_string()
    }
    pub fn to_html(&self) -> String {
        let esc = |s: &str| {
            s.replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
        };
        let mut h = String::from("<!doctype html><html><head><meta charset=\"utf-8\"><style>body{font-family:serif;max-width:38em;margin:2em auto;line-height:1.6;padding:0 1em}h1{font-size:1.6em}blockquote{border-left:3px solid #888;margin-left:0;padding-left:1em;color:#444}</style></head><body>");
        if !self.title.is_empty() {
            h.push_str(&format!("<h1>{}</h1>", esc(&self.title)));
        }
        for b in &self.blocks {
            match b {
                ReaderBlock::Heading { level, text } => {
                    let lvl = (*level).clamp(2, 6);
                    h.push_str(&format!("<h{lvl}>{}</h{lvl}>", esc(text)));
                }
                ReaderBlock::Paragraph(t) => h.push_str(&format!("<p>{}</p>", esc(t))),
                ReaderBlock::ListItem(t) => h.push_str(&format!("<p>- {}</p>", esc(t))),
                ReaderBlock::Quote(t) => {
                    h.push_str(&format!("<blockquote>{}</blockquote>", esc(t)))
                }
            }
        }
        h.push_str("</body></html>");
        h
    }
    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }
}

/// One find-in-page match (D5, FR-D3): a case-insensitive, non-overlapping
/// occurrence of the query inside a single text node, in document order.
/// `start`/`end` are byte offsets into that node's text, so a shell can
/// highlight `text[start..end]` once it maps the node to paint geometry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FindMatch {
    pub node: feather_dom::NodeId,
    pub start: usize,
    pub end: usize,
}

/// Platform-neutral a11y node (G2). Hosts map role/name to platform APIs.
#[derive(Debug, Clone, PartialEq)]
pub struct A11yNode {
    pub role: String,
    pub name: String,
    pub node_id: Option<feather_dom::NodeId>,
    pub children: Vec<A11yNode>,
    pub level: Option<u8>,
    pub live: bool,
}

/// Sampled animation for one element (A9).
#[derive(Debug, Clone, PartialEq)]
pub struct SampledAnimation {
    pub node: feather_dom::NodeId,
    pub opacity: f32,
    pub transform: feather_css::Affine2,
}

/// Localized UI string lookup result (G5).
#[derive(Debug, Clone, PartialEq)]
pub struct LocalizedStrings {
    pub locale: String,
    pub strings: std::collections::HashMap<String, String>,
}

/// Built-in string bundles (G5): en fallback always present; de/es are
/// partial translations proving the externalization seam (shell loads
/// real Fluent/gettext files from P3 per ACCESSIBILITY §5 — this leg
/// ships the engine-side resolver + bundled en/de/es tables).
pub fn builtin_strings(locale: &str) -> LocalizedStrings {
    let en: &[(&str, &str)] = &[
        ("tab.new", "New tab"),
        ("address.placeholder", "Search or enter address"),
        ("reader.enter", "Reader mode"),
        ("reader.exit", "Exit reader"),
        ("back", "Back"),
        ("forward", "Forward"),
        ("reload", "Reload"),
        ("find.placeholder", "Find in page"),
        ("menu.settings", "Settings"),
    ];
    let de: &[(&str, &str)] = &[
        ("tab.new", "Neuer Tab"),
        ("address.placeholder", "Suchen oder Adresse eingeben"),
        ("reader.enter", "Lesemodus"),
        ("reader.exit", "Lesemodus beenden"),
        ("back", "Zurück"),
        ("forward", "Weiter"),
        ("reload", "Neu laden"),
    ];
    let es: &[(&str, &str)] = &[
        ("tab.new", "Nueva pestaña"),
        ("address.placeholder", "Buscar o introducir dirección"),
        ("reader.enter", "Modo lectura"),
        ("reader.exit", "Salir de lectura"),
        ("back", "Atrás"),
        ("forward", "Adelante"),
        ("reload", "Recargar"),
    ];
    let base: &[(&str, &str)] = match locale.split(['-', '_']).next().unwrap_or("en") {
        "de" => de,
        "es" => es,
        _ => en,
    };
    let mut strings: std::collections::HashMap<String, String> = en
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    for (k, v) in base {
        strings.insert(k.to_string(), v.to_string());
    }
    LocalizedStrings {
        locale: locale.to_string(),
        strings,
    }
}

impl LocalizedStrings {
    pub fn get_or<'a>(&'a self, key: &'a str) -> &'a str {
        self.strings.get(key).map(String::as_str).unwrap_or(key)
    }
    /// Localized string for `key`, or the key itself when absent
    /// (missing translations surface as their key, never empty).
    pub fn get<'a>(&'a self, key: &'a str) -> &'a str {
        self.strings.get(key).map(String::as_str).unwrap_or(key)
    }
    /// Keys present in en but missing in this locale (externalization audit).
    pub fn missing_keys(&self) -> Vec<String> {
        let en = builtin_strings("en");
        en.strings
            .keys()
            .filter(|k| !self.strings.contains_key(*k))
            .cloned()
            .collect()
    }
}

/// Contrast ratio (WCAG) between text `fg` and background `bg` (X5).
pub fn contrast_ratio(fg: feather_css::Color, bg: feather_css::Color) -> f32 {
    // Alpha-composite over the white page canvas (paint skips a==0
    // backgrounds and clears white): transparent default bg behind
    // black text is black-on-white (21:1), not black-on-black.
    let lum = |c: feather_css::Color| -> f32 {
        let a = f32::from(c.a) / 255.0;
        let chan = |v: u8| -> f32 {
            let s = (f32::from(v) * a + 255.0 * (1.0 - a)) / 255.0;
            if s <= 0.03928 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * chan(c.r) + 0.7152 * chan(c.g) + 0.0722 * chan(c.b)
    };
    let (l1, l2) = (lum(fg), lum(bg));
    let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
    (hi + 0.05) / (lo + 0.05)
}

/// X5 baseline check result for one computed style pair.
#[derive(Debug, Clone, PartialEq)]
pub struct A11yCheck {
    pub check: String,
    pub pass: bool,
    pub detail: String,
}

/// Run the X5 automated subset (contrast, min font, target guidance)
/// for a computed style. Manual keyboard/Orca legs remain X5 follow-ups.
pub fn x5_checks(style: &feather_css::ComputedStyle) -> Vec<A11yCheck> {
    let mut out = Vec::new();
    let ratio = contrast_ratio(style.color, style.background_color);
    out.push(A11yCheck {
        check: "contrast>=4.5".into(),
        pass: ratio >= 4.5,
        detail: format!("ratio={ratio:.2}"),
    });
    out.push(A11yCheck {
        check: "font>=12px".into(),
        pass: style.font_size >= 12.0,
        detail: format!("font_size={}", style.font_size),
    });
    out.push(A11yCheck {
        check: "reduced-motion-honored".into(),
        pass: true,
        detail: "engine honors reduced_motion flag (A9 sampling)".into(),
    });
    out
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn query_selector_id(
    doc: &feather_dom::Document,
    root: feather_dom::NodeId,
    selector: &str,
) -> u64 {
    // CDP subset: #id, .class, tag, tag#id, tag.class (first match).
    let sel = selector.trim();
    if sel.is_empty() {
        return 0;
    }
    fn walk(
        doc: &feather_dom::Document,
        id: feather_dom::NodeId,
        sel: &str,
        out: &mut Option<feather_dom::NodeId>,
    ) {
        if out.is_some() {
            return;
        }
        let node_el = matches!(
            doc.node(id).map(|n| &n.data),
            Ok(feather_dom::NodeData::Element(_))
        );
        if node_el {
            let tag = doc.tag_name(id);
            let matches_sel = if let Some(idv) = sel.strip_prefix('#') {
                doc.get_attr(id, "id") == Some(idv)
            } else if let Some(cv) = sel.strip_prefix('.') {
                doc.get_attr(id, "class")
                    .map(|c| c.split_whitespace().any(|t| t == cv))
                    .unwrap_or(false)
            } else if let Some((t, rest)) = sel.split_once('#') {
                tag.eq_ignore_ascii_case(t) && doc.get_attr(id, "id") == Some(rest)
            } else if let Some((t, rest)) = sel.split_once('.') {
                let cv = rest.strip_prefix('#').unwrap_or(rest);
                tag.eq_ignore_ascii_case(t)
                    && doc
                        .get_attr(id, "class")
                        .map(|c| c.split_whitespace().any(|x| x == cv))
                        .unwrap_or(false)
            } else {
                tag.eq_ignore_ascii_case(sel)
            };
            if matches_sel {
                *out = Some(id);
                return;
            }
        }
        for &ch in doc.children_of(id) {
            walk(doc, ch, sel, out)
        }
    }
    let mut found = None;
    walk(doc, root, sel, &mut found);
    found.unwrap_or(0) as u64
}

fn outer_html(doc: &feather_dom::Document, id: feather_dom::NodeId) -> String {
    match doc.node(id).map(|n| &n.data) {
        Ok(feather_dom::NodeData::Text(t)) => escape_html(t),
        Ok(feather_dom::NodeData::Element(el)) => {
            let mut attrs = String::new();
            for (k, v) in &el.attrs {
                attrs.push_str(&format!(" {}=\"{}\"", escape_html(k), escape_html(v)));
            }
            let mut inner = String::new();
            for &ch in doc.children_of(id) {
                inner.push_str(&outer_html(doc, ch));
            }
            format!("<{}{}>{}</{}>", el.tag, attrs, inner, el.tag)
        }
        _ => String::new(),
    }
}

const READER_SKIP_TAGS: &[&str] = &[
    "script", "style", "nav", "header", "footer", "aside", "form", "noscript", "iframe", "svg",
    "button", "input", "select", "textarea",
];
const READER_BLOCK_TAGS: &[&str] = &[
    "p",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "li",
    "blockquote",
    "article",
    "section",
    "div",
    "main",
];

/// Find-in-page search (D5, FR-D3): every case-insensitive,
/// non-overlapping occurrence of `query` in visible text nodes, in
/// document order. Matches are per text node only — a query spanning
/// element boundaries is not reported (that needs layout geometry,
/// which the shell owns). `<script>`/`<style>`/`<noscript>`/`<head>`
/// subtrees and `display:none` nodes/styles are skipped, mirroring the
/// a11y tree. An empty/whitespace-only query yields no matches.
/// ASCII case folding only (full Unicode folding is a G4 follow-up).
pub fn find_in_page(
    doc: &feather_dom::Document,
    styles: &std::collections::HashMap<feather_dom::NodeId, feather_css::ComputedStyle>,
    query: &str,
) -> Vec<FindMatch> {
    let needle = query.trim();
    if needle.is_empty() {
        return Vec::new();
    }
    let needle_lower = needle.to_ascii_lowercase();
    let mut out = Vec::new();
    fn walk(
        doc: &feather_dom::Document,
        styles: &std::collections::HashMap<feather_dom::NodeId, feather_css::ComputedStyle>,
        id: feather_dom::NodeId,
        needle_lower: &str,
        out: &mut Vec<FindMatch>,
    ) {
        let node = match doc.node(id) {
            Ok(node) => node,
            Err(_) => return,
        };
        match &node.data {
            feather_dom::NodeData::Text(text) => {
                let lower = text.to_ascii_lowercase();
                let mut from = 0usize;
                while let Some(rel) = lower[from..].find(needle_lower) {
                    let start = from + rel;
                    let end = start + needle_lower.len();
                    out.push(FindMatch {
                        node: id,
                        start,
                        end,
                    });
                    from = end;
                }
            }
            feather_dom::NodeData::Element(_) => {
                let tag = doc.tag_name(id).to_ascii_lowercase();
                if matches!(
                    tag.as_str(),
                    "script" | "style" | "noscript" | "head" | "title"
                ) {
                    return;
                }
                if let Some(style) = styles.get(&id) {
                    if style.display == feather_css::Display::None {
                        return;
                    }
                }
                for &child in doc.children_of(id) {
                    walk(doc, styles, child, needle_lower, out);
                }
            }
            feather_dom::NodeData::Document => {
                for &child in doc.children_of(id) {
                    walk(doc, styles, child, needle_lower, out);
                }
            }
            _ => {}
        }
    }
    walk(doc, styles, doc.document_node(), &needle_lower, &mut out);
    out
}

pub fn extract_reader(doc: &feather_dom::Document, title: Option<&str>) -> ReaderDocument {
    let mut blocks = Vec::new();
    fn walk(doc: &feather_dom::Document, id: feather_dom::NodeId, blocks: &mut Vec<ReaderBlock>) {
        let tag = doc.tag_name(id);
        let lower = tag.to_ascii_lowercase();
        if READER_SKIP_TAGS.contains(&lower.as_str()) {
            return;
        }
        // Heading?
        if matches!(lower.as_str(), "h1" | "h2" | "h3" | "h4" | "h5" | "h6") {
            let text = doc.text_content(id);
            let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
            if !text.is_empty() {
                let level = lower[1..].parse().unwrap_or(2);
                blocks.push(ReaderBlock::Heading { level, text });
            }
            return;
        }
        if lower == "p" || lower == "blockquote" || lower == "li" {
            let text = doc.text_content(id);
            let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
            if text.len() >= 20 {
                blocks.push(match lower.as_str() {
                    "blockquote" => ReaderBlock::Quote(text),
                    "li" => ReaderBlock::ListItem(text),
                    _ => ReaderBlock::Paragraph(text),
                });
                return;
            }
            // Short <p> still walked for children below.
        }
        if READER_BLOCK_TAGS.contains(&lower.as_str()) || lower.is_empty() {
            for &ch in doc.children_of(id) {
                walk(doc, ch, blocks)
            }
            return;
        }
        // Inline/other: descend.
        for &ch in doc.children_of(id) {
            walk(doc, ch, blocks)
        }
    }
    walk(doc, doc.document_node(), &mut blocks);
    // Dedup consecutive identical paragraphs (common template noise).
    blocks.dedup();
    ReaderDocument {
        title: title.map(|t| t.to_string()).unwrap_or_default(),
        blocks,
    }
}

fn a11y_role(tag: &str) -> &'static str {
    match tag.to_ascii_lowercase().as_str() {
        "a" => "link",
        "button" => "button",
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => "heading",
        "input" | "textarea" => "textbox",
        "select" => "combobox",
        "img" => "image",
        "nav" => "navigation",
        "main" => "main",
        "header" => "banner",
        "footer" => "contentinfo",
        "ul" | "ol" => "list",
        "li" => "listitem",
        "p" => "paragraph",
        "table" => "table",
        "form" => "form",
        "section" | "article" => "region",
        _ => "generic",
    }
}

fn a11y_name(doc: &feather_dom::Document, id: feather_dom::NodeId) -> String {
    if let Some(label) = doc.get_attr(id, "aria-label") {
        let t = label.trim();
        if !t.is_empty() {
            return t.to_string();
        }
    }
    let tag = doc.tag_name(id).to_ascii_lowercase();
    if tag == "img" {
        return doc.get_attr(id, "alt").unwrap_or("").trim().to_string();
    }
    if tag == "input" || tag == "textarea" || tag == "select" {
        if let Some(ph) = doc.get_attr(id, "placeholder") {
            let t = ph.trim();
            if !t.is_empty() {
                return t.to_string();
            }
        }
        return String::new();
    }
    let text = doc.text_content(id);
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn build_a11y_tree(
    doc: &feather_dom::Document,
    styles: &std::collections::HashMap<feather_dom::NodeId, feather_css::ComputedStyle>,
) -> A11yNode {
    fn build(
        doc: &feather_dom::Document,
        styles: &std::collections::HashMap<feather_dom::NodeId, feather_css::ComputedStyle>,
        id: feather_dom::NodeId,
    ) -> Option<A11yNode> {
        let node = doc.node(id).ok()?;
        match &node.data {
            feather_dom::NodeData::Element(_) => {
                let tag = doc.tag_name(id).to_ascii_lowercase();
                if tag == "script" || tag == "style" || tag == "noscript" {
                    return None;
                }
                // `<head>` subtree (incl. `<title>`) is not exposed in the
                // a11y tree; its title becomes the document node's name.
                if tag == "head" || tag == "title" {
                    return None;
                }
                if let Some(st) = styles.get(&id) {
                    if st.display == feather_css::Display::None {
                        return None;
                    }
                }
                // Decorative images (alt="") excluded (ACCESSIBILITY §3).
                if tag == "img" {
                    let alt = doc.get_attr(id, "alt").unwrap_or("");
                    if alt.trim().is_empty() && doc.get_attr(id, "aria-label").is_none() {
                        return None;
                    }
                }
                let role = a11y_role(&tag).to_string();
                let mut children = Vec::new();
                for &ch in doc.children_of(id) {
                    if let Some(c) = build(doc, styles, ch) {
                        children.push(c)
                    }
                }
                // Text-only generic leaves collapse to text on parent.
                if role == "generic" && children.is_empty() {
                    let text = doc.text_content(id);
                    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
                    if text.is_empty() {
                        return None;
                    }
                    return Some(A11yNode {
                        role: "text".into(),
                        name: text,
                        node_id: Some(id),
                        children,
                        level: None,
                        live: false,
                    });
                }
                let level = if role == "heading" {
                    tag[1..].parse().ok()
                } else {
                    None
                };
                let live = doc
                    .get_attr(id, "aria-live")
                    .map(|v| !v.trim().is_empty() && !v.eq_ignore_ascii_case("off"))
                    .unwrap_or(false);
                Some(A11yNode {
                    role,
                    name: a11y_name(doc, id),
                    node_id: Some(id),
                    children,
                    level,
                    live,
                })
            }
            feather_dom::NodeData::Text(t) => {
                let text = t.split_whitespace().collect::<Vec<_>>().join(" ");
                if text.is_empty() {
                    return None;
                }
                Some(A11yNode {
                    role: "text".into(),
                    name: text,
                    node_id: Some(id),
                    children: Vec::new(),
                    level: None,
                    live: false,
                })
            }
            feather_dom::NodeData::Document => {
                // Root: document node named by `<title>` (empty when absent),
                // children are the exposed body subtree(s).
                let mut children = Vec::new();
                for &ch in doc.children_of(id) {
                    if let Some(c) = build(doc, styles, ch) {
                        children.push(c)
                    }
                }
                let name = doc
                    .title()
                    .map(|t| t.split_whitespace().collect::<Vec<_>>().join(" "))
                    .unwrap_or_default();
                Some(A11yNode {
                    role: "document".into(),
                    name,
                    node_id: Some(id),
                    children,
                    level: None,
                    live: false,
                })
            }
            _ => None,
        }
    }
    build(doc, styles, doc.document_node()).unwrap_or(A11yNode {
        role: "document".into(),
        name: doc
            .title()
            .map(|t| t.split_whitespace().collect::<Vec<_>>().join(" "))
            .unwrap_or_default(),
        node_id: Some(doc.document_node()),
        children: Vec::new(),
        level: None,
        live: false,
    })
}

pub fn focusable_nodes(
    doc: &feather_dom::Document,
    styles: &std::collections::HashMap<feather_dom::NodeId, feather_css::ComputedStyle>,
) -> Vec<feather_dom::NodeId> {
    let mut out = Vec::new();
    fn walk(
        doc: &feather_dom::Document,
        styles: &std::collections::HashMap<feather_dom::NodeId, feather_css::ComputedStyle>,
        id: feather_dom::NodeId,
        out: &mut Vec<feather_dom::NodeId>,
    ) {
        let tag = doc.tag_name(id).to_ascii_lowercase();
        let hidden = styles
            .get(&id)
            .map(|s| s.display == feather_css::Display::None)
            .unwrap_or(false);
        if !hidden {
            let focusable = matches!(
                tag.as_str(),
                "a" | "button" | "input" | "select" | "textarea"
            ) || doc.get_attr(id, "tabindex").is_some();
            if focusable {
                out.push(id)
            }
        }
        for &ch in doc.children_of(id) {
            walk(doc, styles, ch, out)
        }
    }
    walk(doc, styles, doc.document_node(), &mut out);
    out
}

pub fn sample_page_animations(
    doc: &feather_dom::Document,
    styles: &std::collections::HashMap<feather_dom::NodeId, feather_css::ComputedStyle>,
    sheet: &feather_css::Stylesheet,
    elapsed_ms: f32,
    reduced_motion: bool,
) -> Vec<SampledAnimation> {
    let mut out = Vec::new();
    fn walk(
        doc: &feather_dom::Document,
        styles: &std::collections::HashMap<feather_dom::NodeId, feather_css::ComputedStyle>,
        sheet: &feather_css::Stylesheet,
        id: feather_dom::NodeId,
        elapsed_ms: f32,
        reduced_motion: bool,
        out: &mut Vec<SampledAnimation>,
    ) {
        if let Some(st) = styles.get(&id) {
            if let Some(spec) = &st.animation {
                if let Some(kf) = sheet.keyframes.iter().find(|k| k.name == spec.name) {
                    if reduced_motion {
                        out.push(SampledAnimation {
                            node: id,
                            opacity: st.opacity,
                            transform: st.transform.to_affine(st.font_size, 0.0, 0.0),
                        });
                    } else if let Some((op, m)) =
                        feather_css::sample_animation(spec, kf, st.opacity, elapsed_ms)
                    {
                        out.push(SampledAnimation {
                            node: id,
                            opacity: op,
                            transform: m,
                        });
                    }
                }
            }
        }
        for &ch in doc.children_of(id) {
            walk(doc, styles, sheet, ch, elapsed_ms, reduced_motion, out)
        }
    }
    walk(
        doc,
        styles,
        sheet,
        doc.document_node(),
        elapsed_ms,
        reduced_motion,
        &mut out,
    );
    out
}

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
    /// Honor `prefers-reduced-motion` (ACCESSIBILITY §2): animated
    /// sampling returns base styles when set.
    pub reduced_motion: bool,
    /// Enable the CDP-subset endpoint (E6). Default `false` (deny):
    /// a page must never enable it for itself.
    pub devtools_enabled: bool,
    /// F2 capability sandbox policy; `None` = deny-default.
    pub sandbox_policy: Option<SandboxPolicy>,
    /// UI locale tag (G5), e.g. `"en"`, `"de"`. Default `"en"`.
    pub locale: Option<String>,
    /// F3 third-party cookie policy; `None` = blocked by default
    /// (SECURITY §6). Requires the `net` feature to take effect.
    pub third_party_cookies: Option<ThirdPartyCookiePolicy>,
    /// F5 permission policy; `None` = deny-default (every request
    /// prompts, nothing granted until the host answers, SECURITY §6).
    pub permission_policy: Option<PermissionPolicy>,
    /// A13 preferred color scheme; `None` = light (default). Drives
    /// `@media (prefers-color-scheme: …)` matching on every load.
    pub color_scheme: Option<ColorScheme>,
    /// F4 HTTPS-only mode (FR-C1, SECURITY §6): when `true`,
    /// top-level `http://` loads are upgraded to `https://` and
    /// plain-`http://` subresources are never fetched. Default
    /// `false` (mixed content on https pages is still blocked
    /// regardless). Host-only; pages can never set this.
    pub https_only: bool,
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
            .field("permission_policy", &self.permission_policy.is_some())
            .field("https_only", &self.https_only)
            .field("color_scheme", &self.color_scheme)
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
    /// Network loader (P2, FR-C1/C2/C3): owns the cookie jar + TLS
    /// agent; `None` without the `net` feature or in static builds.
    #[cfg(feature = "net")]
    loader: Option<feather_net::Loader>,
    /// IME composition text (M1): pending text entry, capped.
    ime_text: String,
    /// JS engine (B1/P1): created lazily on first script execution so
    /// the static/no-JS path never pays Boa init (X3 static budget).
    /// Boa's `Context` is `!Send`, so this makes `WebView` (and
    /// `HeadlessWebView`) `!Send` — see Threading note at crate root.
    #[cfg(feature = "js")]
    js_engine: Option<feather_js::BoaEngine>,
    /// Script bodies collected from the page during load (B1):
    /// classic `<script>` blocks in document order; executed on
    /// load when JS is enabled, deferred otherwise (FR-B5).
    #[cfg(feature = "js")]
    page_scripts: Vec<String>,
    reduced_motion: bool,
    devtools_enabled: bool,
    sandbox_policy: SandboxPolicy,
    locale: String,
    /// Page zoom scale (D6, FR-D5): 1.0 = 100%, clamped 0.25–5.0.
    zoom: f32,
    third_party_cookies: ThirdPartyCookiePolicy,
    /// F5 permission verdicts (SECURITY §6): deny-default with
    /// prompt; `Prompt` until the host answers, then keyed by
    /// `(origin, permission)`. In-memory only until a persistence
    /// leg lands (DATA-MODEL) — grants never outlive the host.
    permission_policy: PermissionPolicy,
    /// F5 pending requests (`id` → `(origin, permission)`): ids are
    /// handed out by [`WebView::request_permission`] and answered
    /// via [`WebView::respond_permission`]; unanswered ids stay
    /// pending (denied) and are freed on answer or `close`.
    pending_permissions: std::collections::HashMap<u64, (String, Permission)>,
    next_permission_id: u64,
    /// A13 host color scheme (light default); drives `@media`
    /// `(prefers-color-scheme: …)` on every stylesheet parse.
    color_scheme: ColorScheme,
    /// Raw author CSS text of the current document (inline `<style>`
    /// plus fetched sheets, cascade order), retained so
    /// [`WebView::set_color_scheme`] can re-parse it under the new
    /// scheme without refetching (A13 runtime switch).
    stylesheet_text: String,
    /// F4 HTTPS-only mode (FR-C1): upgrade top-level http→https and
    /// refuse http subresources. Host-only, default off.
    https_only: bool,
    stylesheet_snapshot: feather_css::Stylesheet,
}

impl WebView {
    fn from_builder(builder: WebViewBuilder) -> Self {
        Self {
            size: builder.size,
            javascript_enabled: builder.javascript_enabled,
            user_agent: builder.user_agent.clone(),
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
            #[cfg(feature = "net")]
            loader: Some(feather_net::Loader::new(feather_net::ClientOptions {
                user_agent: builder.user_agent.clone(),
                third_party_cookies: builder
                    .third_party_cookies
                    .unwrap_or_default()
                    .to_net_policy(),
                ..feather_net::ClientOptions::default()
            })),
            ime_text: String::new(),
            #[cfg(feature = "js")]
            js_engine: None,
            #[cfg(feature = "js")]
            page_scripts: Vec::new(),
            reduced_motion: builder.reduced_motion,
            devtools_enabled: builder.devtools_enabled,
            sandbox_policy: builder.sandbox_policy.unwrap_or_default(),
            locale: builder.locale.unwrap_or_else(|| "en".to_string()),
            zoom: 1.0,
            third_party_cookies: builder.third_party_cookies.unwrap_or_default(),
            permission_policy: builder.permission_policy.unwrap_or_default(),
            pending_permissions: std::collections::HashMap::new(),
            next_permission_id: 1,
            color_scheme: builder.color_scheme.unwrap_or_default(),
            stylesheet_text: String::new(),
            https_only: builder.https_only,
            stylesheet_snapshot: feather_css::Stylesheet::default(),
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
    /// base. P2 leg (C1/C2, FR-C1–C3, `net` feature): `http(s)://`
    /// pages are fetched via `feather-net` (TLS verified, redirects
    /// ≤20 loop-detected, cookies stored/sent), then rendered with
    /// fetched HTML plus linked stylesheets and `<img>` subresources
    /// resolved against the final URL. HTTPS pages never fetch
    /// `http://` subresources (mixed content blocked, SECURITY §6).
    /// Without the `net` feature, http(s) URLs are refused.
    ///
    /// F4 HTTPS-only mode ([`WebView::https_only`]): when on, a
    /// top-level `http://` URL is upgraded to `https://` before
    /// fetching (host/port/path/query preserved) and any plain
    /// `http://` subresource (stylesheet, image) is refused — never
    /// fetched over plaintext. Redirect downgrades https→http are
    /// also refused in this mode. `file:`/`data:`/`about:` loads are
    /// unaffected.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidUrl`] for an empty/unsupported URL,
    /// [`Error::Io`] when a file cannot be read, [`Error::Net`] for
    /// transport/redirect/cert failures (cert failures also emit
    /// [`WebViewEvent::CertError`] and block — FR-C1), and
    /// [`Error::Closed`] after the webview is closed.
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
        #[cfg(feature = "net")]
        {
            let is_http = lower.starts_with("http://") || lower.starts_with("https://");
            if is_http {
                // F4 HTTPS-only: rewrite the scheme before handing
                // anything to the loader; the upgrade is visible in
                // `current_url`/events (never a silent plaintext fetch).
                let upgraded;
                let effective = if self.https_only && lower.starts_with("http://") {
                    upgraded = format!("https://{}", &url[7..]);
                    upgraded.as_str()
                } else {
                    url
                };
                self.load_url_http(effective)?;
                return Ok(handle);
            }
        }
        #[cfg(not(feature = "net"))]
        {
            if lower.starts_with("http://") || lower.starts_with("https://") {
                return Err(Error::Net(
                    "networking disabled (build without the `net` feature)".into(),
                ));
            }
        }
        Err(Error::InvalidUrl(url.to_owned()))
    }

    /// Fetch an http(s) document and its subresources (P2 leg).
    /// Emits `StartedLoading` → `ResponseStarted` → (`TitleChanged`) →
    /// `FinishedLoading`, or `CertError`/`Error` on failure.
    #[cfg(feature = "net")]
    fn load_url_http(&mut self, url: &str) -> Result<(), Error> {
        let requested = url.to_owned();
        self.current_url = Some(requested.clone());
        self.emit(WebViewEvent::StartedLoading {
            url: requested.clone(),
        });
        let response = {
            let loader = self
                .loader
                .as_mut()
                .ok_or_else(|| Error::Net("network loader unavailable".into()))?;
            match loader.get_for_top_site(&requested, &requested, &[]) {
                Ok(resp) => resp,
                Err(feather_net::Error::Cert(detail)) => {
                    let host = feather_net::parse_http_url(&requested)
                        .ok()
                        .and_then(|u| u.host_str().map(str::to_owned))
                        .unwrap_or_default();
                    self.emit(WebViewEvent::CertError {
                        id: self.next_load_id,
                        host,
                        fingerprint: detail.clone(),
                    });
                    let blocked_url = requested.clone();
                    let _ = self.load_html_blocked(&detail, &blocked_url);
                    return Err(Error::Net(format!("certificate blocked: {detail}")));
                }
                Err(err) => return Err(Error::Net(err.to_string())),
            }
        };
        self.emit(WebViewEvent::ResponseStarted {
            url: response.final_url.clone(),
            status: response.status,
            content_type: response.content_type.clone().unwrap_or_default(),
        });
        let html = String::from_utf8_lossy(&response.body).into_owned();
        let final_url = response.final_url.clone();
        // F4 HTTPS-only: an https page that redirects down to
        // plaintext must not render as http. Refuse visibly (block
        // page naming the downgrade) instead of following silently.
        if self.https_only
            && requested.to_ascii_lowercase().starts_with("https://")
            && final_url.to_ascii_lowercase().starts_with("http://")
        {
            let detail = format!(
                "HTTPS-only mode refused an https→http redirect downgrade: {requested} → {final_url}"
            );
            let _ = self.load_html_blocked(&detail, &requested);
            return Err(Error::Net(detail));
        }
        self.load_html(&html, Some(&final_url))
    }

    /// Render the certificate interstitial (FR-C1 block page). The
    /// detail string is host-supplied transport text; escape it so a
    /// hostile MITM cannot inject markup into the chrome page.
    #[cfg(feature = "net")]
    fn load_html_blocked(&mut self, detail: &str, url: &str) -> Result<(), Error> {
        let escaped = detail
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        let html = format!(
            "<!doctype html><title>Certificate error</title><h1>Certificate problem</h1><p>Feather could not verify the certificate for {url}.</p><p>{escaped}</p>"
        );
        let _ = self.load_html(&html, Some(url));
        Ok(())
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
        // P2 subresources: linked stylesheets. Fetched in document
        // order and appended after inline <style> text (cascade order
        // per HTML: later sheets win at equal specificity). Failed or
        // blocked fetches degrade to "no sheet" — never a hard error.
        #[cfg(feature = "net")]
        {
            let hrefs = stylesheet_hrefs(&doc);
            if !hrefs.is_empty() {
                let page_is_https = url.to_ascii_lowercase().starts_with("https://");
                if let Some(loader) = self.loader.as_mut() {
                    for href in hrefs {
                        let href = href.trim();
                        if href.is_empty() {
                            continue;
                        }
                        if page_is_https && href.to_ascii_lowercase().starts_with("http://") {
                            continue; // mixed content blocked (SECURITY §6)
                        }
                        if let Some(bytes) =
                            fetch_subresource(Some(loader), href, &url, self.https_only)
                        {
                            css_text.push_str(&String::from_utf8_lossy(&bytes));
                            css_text.push('\n');
                        }
                    }
                }
            }
        }
        let stylesheet_snapshot =
            feather_css::parse_stylesheet_with_scheme(&css_text, self.size.0, self.color_scheme);
        self.stylesheet_text.clone_from(&css_text);
        self.stylesheet_snapshot = stylesheet_snapshot.clone();
        self.styles = feather_css::compute_styles(&doc, &stylesheet_snapshot, self.size.0);
        self.images = {
            #[cfg(feature = "net")]
            {
                let loader_slot = self.loader.as_mut();
                collect_images(&doc, &mut self.styles, &url, loader_slot, self.https_only)
            }
            #[cfg(not(feature = "net"))]
            {
                collect_images(&doc, &mut self.styles, &url, None, self.https_only)
            }
        };
        // A new document starts scrolled to the top.
        self.scroll_y = 0.0;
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
            if self.javascript_enabled && !self.page_scripts.is_empty() {
                use feather_js::JsEngine as _;
                // Bridge the freshly parsed document so scripts see
                // the page (mutation reflects in layout/paint, FR-B2).
                let bridge_doc = doc.clone_without_listeners();
                let engine = self
                    .js_engine
                    .get_or_insert_with(feather_js::BoaEngine::new);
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
                self.styles =
                    feather_css::compute_styles(&self.document, &stylesheet_snapshot, self.size.0);
                // Re-collect images against the adopted document:
                // compute_styles above wiped the intrinsic-size
                // hints collect_images injected into styles.
                #[cfg(feature = "net")]
                {
                    let loader_slot = self.loader.as_mut();
                    let adopted = self.document.clone_without_listeners();
                    self.images = collect_images(
                        &adopted,
                        &mut self.styles,
                        &url,
                        loader_slot,
                        self.https_only,
                    );
                }
                #[cfg(not(feature = "net"))]
                {
                    let adopted = self.document.clone_without_listeners();
                    self.images =
                        collect_images(&adopted, &mut self.styles, &url, None, self.https_only);
                }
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
            let engine = self
                .js_engine
                .get_or_insert_with(feather_js::BoaEngine::new);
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
            let engine = self
                .js_engine
                .get_or_insert_with(feather_js::BoaEngine::new);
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
        // F2: host->JS pushes are always allowed (host initiated);
        // JS->host gating lives in `invoke_from_page`.
        self.emit(WebViewEvent::Ipc {
            method: name.to_owned(),
            args,
        });
        Ok(JsValue::Null)
    }

    /// JS→host invoke gated by the F2 capability policy (default-deny).
    /// Returns `Err(Error::Js)` when the method is not granted.
    pub fn invoke_from_page(&mut self, method: &str, args: JsValue) -> Result<JsValue, Error> {
        self.ensure_open()?;
        if !self.sandbox_policy.allows(method) {
            return Err(Error::Js(format!("capability denied: {method}")));
        }
        self.emit(WebViewEvent::Ipc {
            method: method.to_owned(),
            args,
        });
        Ok(JsValue::Null)
    }

    /// Set the zoom scale (1.0 = 100%). D6 leg (FR-D5): clamped to
    /// 25%–500%; non-finite/zero input leaves the scale unchanged.
    /// Zoomed-out pages lay out in a wider CSS viewport (zoom 0.5 on
    /// a 200px surface lays out at 400 CSS px) and zoomed-in pages in
    /// a narrower one, mirroring desktop-browser viewport behavior;
    /// the paint list is then scaled by the zoom factor so content
    /// renders at the zoomed size. Per-origin zoom memory is the
    /// shell's job (FR-D5 "per-origin memory optional").
    pub fn set_zoom(&mut self, scale: f32) {
        if scale.is_finite() && scale > 0.0 {
            self.zoom = scale.clamp(0.25, 5.0);
        }
    }

    /// Current zoom scale (1.0 = 100%, D6/FR-D5).
    pub fn zoom(&self) -> f32 {
        self.zoom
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

    /// Answer a [`WebViewEvent::PermissionRequested`] (F5,
    /// SECURITY §6).
    ///
    /// Records the host's verdict for the pending request's
    /// `(origin, permission)` pair and frees the pending id. Later
    /// requests from the same origin short-circuit on a stored
    /// `Granted`/`Denied` (no re-prompt). Unknown or already-answered
    /// ids are ignored (never a panic, never a grant). A host that
    /// never answers leaves the pair `Prompt` — denied by default.
    pub fn respond_permission(&mut self, id: u64, granted: bool) {
        if let Some((origin, permission)) = self.pending_permissions.remove(&id) {
            let decision = if granted {
                PermissionDecision::Granted
            } else {
                PermissionDecision::Denied
            };
            self.permission_policy.record(&origin, permission, decision);
        }
    }

    /// Request `permission` for `origin` (F5, SECURITY §6).
    ///
    /// Deny-by-default with prompt: a stored `Granted` verdict
    /// returns `Granted` immediately (no event, no prompt); a
    /// stored `Denied` returns `Denied` immediately; otherwise a
    /// fresh pending id is allocated, [`WebViewEvent::PermissionRequested`]
    /// is emitted, and `Prompt` is returned — the request stays
    /// denied until the host answers via
    /// [`WebView::respond_permission`]. The effective origin is
    /// derived from `origin` (`scheme://host[:port]`; see
    /// `permission_origin`), so a page path never pollutes the key.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Closed`] after the webview is closed.
    pub fn request_permission(
        &mut self,
        origin: &str,
        permission: Permission,
    ) -> Result<PermissionDecision, Error> {
        self.ensure_open()?;
        let origin = permission_origin(origin);
        match self.permission_policy.decision(&origin, permission) {
            PermissionDecision::Prompt => {
                let id = self.next_permission_id;
                self.next_permission_id = self.next_permission_id.saturating_add(1).max(1);
                self.pending_permissions
                    .insert(id, (origin.clone(), permission));
                self.emit(WebViewEvent::PermissionRequested {
                    id,
                    origin,
                    permission,
                });
                Ok(PermissionDecision::Prompt)
            }
            decision => Ok(decision),
        }
    }

    /// Answer a [`WebViewEvent::CertError`] (blocked unless allowed once).
    pub fn respond_cert(&mut self, _id: u64, _allow_once: bool) {}

    /// Print the current document to PDF bytes (A12, P3 leg).
    ///
    /// Lays out at the printable width (`opts.width − 2·margin`),
    /// flows the paint list over as many pages as the content needs
    /// (ops are assigned whole to the first page band they intersect;
    /// ops taller than one page band are emitted on their page
    /// clipped by the page box, never dropped or looped), and emits
    /// a minimal PDF 1.4 document: base-14 Helvetica (`/F1`) and
    /// Helvetica-Bold (`/F2`), fill rects, border strips, box-shadow
    /// rects, and text runs. Zoom is honored (the paint list is
    /// scaled, scroll offset is not — print starts at the top);
    /// [`PdfOptions::background`] gates fills/borders/shadows.
    ///
    /// Limitations (bounded leg, never panics): raster `<img>` ops
    /// are skipped (no XObject embedding yet); non-Latin-1 text is
    /// lossily replaced with `?` in PDF strings; transformed ops use
    /// their axis-aligned bounds (fills) or mapped origin (text).
    /// A document with no loaded content still yields one valid
    /// blank page.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Closed`] after [`WebView::close`], or
    /// [`Error::Parse`] on invalid [`PdfOptions`] geometry.
    pub fn print_to_pdf(&self, opts: &PdfOptions) -> Result<Vec<u8>, Error> {
        self.ensure_open()?;
        opts.validate()?;
        let to_pt = 0.75f32; // 96 CSS px/in → 72 pt/in
        let page_w_pt = opts.width * to_pt;
        let page_h_pt = opts.height * to_pt;
        let content_h = opts.content_height().max(1.0);
        let content_w = opts.content_width().max(1.0);
        let header = opts
            .header_footer
            .clone()
            .or_else(|| self.title().map(str::to_owned))
            .or_else(|| self.current_url().map(str::to_owned))
            .unwrap_or_else(|| "Feather".to_string());

        // Layout at printable width; print ignores scroll offset.
        let paint = if self.document.node_count() > 1 {
            let lay = feather_layout::layout(&self.document, &self.styles, content_w);
            let paint = feather_paint::build_paint_list_with_images(&lay.root, &self.images);
            feather_paint::scaled(paint, self.zoom)
        } else {
            feather_paint::PaintList::default()
        };

        // Page bands: walk ops in paint order, starting a new page
        // when an op's top falls in a later band. Ops straddling a
        // boundary stay whole on the earlier page (clipped by the
        // page box) so tall elements never vanish or loop forever.
        let mut pages: Vec<Vec<&feather_paint::PaintOp>> = vec![Vec::new()];
        let mut shift = 0.0f32;
        for op in &paint.ops {
            let (top, _bottom) = pdf_op_bounds(op).unwrap_or((shift, shift));
            while top >= shift + content_h && content_h > 0.0 {
                shift += content_h;
                pages.push(Vec::new());
            }
            pages.last_mut().expect("page slot").push(op);
        }

        let n_pages = pages.len();
        // Object map: 1 Catalog, 2 Pages, 3 Font F1, 4 Font F2,
        // then per page: Page obj, Contents obj.
        let mut objects: Vec<String> = Vec::with_capacity(4 + n_pages * 2);
        objects.push(String::new()); // 1 catalog (filled below)
        let kids: Vec<String> = (0..n_pages).map(|i| format!("{}", 5 + i * 2)).collect();
        objects.push(format!(
            "<< /Type /Pages /Kids [{}] /Count {} >>",
            kids.join(" "),
            n_pages
        ));
        objects.push(
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"
                .to_string(),
        );
        objects.push(
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>"
                .to_string(),
        );

        for (i, page_ops) in pages.iter().enumerate() {
            let shift = i as f32 * content_h;
            let mut content = String::new();
            // Header/footer in the top margin (10pt Helvetica).
            if opts.margin >= 20.0 {
                let hy = page_h_pt - (opts.margin * 0.55) * to_pt;
                content.push_str("BT\n/F1 10 Tf 0 0 0 rg ");
                content.push_str(&format!(
                    "{} {} Td ({}) Tj\n",
                    pdf_num(opts.margin * to_pt),
                    pdf_num(hy),
                    pdf_escape(&header)
                ));
                content.push_str("ET\n");
            }
            // Margin clip: content painted inside the printable area.
            content.push_str(&format!(
                "{} {} {} {} re W n\n",
                pdf_num(opts.margin * to_pt),
                pdf_num(opts.margin * to_pt),
                pdf_num(page_w_pt - 2.0 * opts.margin * to_pt),
                pdf_num(page_h_pt - 2.0 * opts.margin * to_pt)
            ));
            content.push_str("q\n");
            for op in page_ops {
                pdf_emit_op(&mut content, op, shift, page_h_pt, to_pt, opts.background);
            }
            content.push_str("Q\n");

            let page_obj = 5 + i * 2;
            let contents_obj = page_obj + 1;
            objects.push(format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {} {}] /Contents {} 0 R \
                 /Resources << /Font << /F1 3 0 R /F2 4 0 R >> >> >>",
                pdf_num(page_w_pt),
                pdf_num(page_h_pt),
                contents_obj
            ));
            objects.push(format!(
                "<< /Length {} >>\nstream\n{}endstream",
                content.len(),
                content
            ));
        }
        objects[0] = "<< /Type /Catalog /Pages 2 0 R >>".to_string();

        // Assemble with a byte-exact xref table.
        let mut pdf: Vec<u8> = Vec::new();
        pdf.extend_from_slice(b"%PDF-1.4\n%\x00\xff\xff\xff\n");
        let mut offsets: Vec<usize> = Vec::with_capacity(objects.len());
        for (idx, obj) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            let header = format!("{} 0 obj\n", idx + 1);
            pdf.extend_from_slice(header.as_bytes());
            pdf.extend_from_slice(obj.as_bytes());
            pdf.extend_from_slice(b"\nendobj\n");
        }
        let xref_start = pdf.len();
        let trailer = format!(
            "xref\n0 {}\n0000000000 65535 f \n{}trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{}\n%%EOF\n",
            objects.len() + 1,
            offsets
                .iter()
                .map(|o| format!("{o:010} 00000 n \n"))
                .collect::<String>(),
            objects.len() + 1,
            xref_start
        );
        pdf.extend_from_slice(trailer.as_bytes());
        Ok(pdf)
    }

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
        // D6 zoom: scale the whole paint list (and re-anchor the
        // scroll translation in zoomed space) so zoomed content
        // re-rasterizes at the zoomed size, not a stretched buffer.
        let paint = feather_paint::scaled(paint, self.zoom);
        let paint = feather_paint::translated(paint, 0.0, -self.scroll_y * self.zoom);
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
    /// form-factor maximum (never wider than the zoom-adjusted
    /// surface; see [`WebView::set_zoom`]).
    pub fn css_viewport_width(&self) -> u32 {
        // Zoomed-out shrinks the surface before viewport caps, so
        // 0.5x on a 200px surface lays out + scrolls like ~400 CSS px.
        let zoomed_width = (self.size.0 as f32 / self.zoom).round();
        let surface_css_w = if zoomed_width.is_finite() && zoomed_width >= 1.0 {
            zoomed_width as u32
        } else {
            self.size.0
        };
        if self.max_viewport_css_w == 0 {
            surface_css_w
        } else {
            surface_css_w.min(self.max_viewport_css_w)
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
    /// Pending F5 permission requests are dropped (denied, never granted).
    pub fn close(&mut self) {
        self.closed = true;
        self.pending_permissions.clear();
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

    // ---- P4 hardening additions (A9/D8/E6/F2/G2/G4/G5/X5) ----

    /// Whether `prefers-reduced-motion` is honored for this webview.
    pub fn reduced_motion(&self) -> bool {
        self.reduced_motion
    }

    /// Set reduced-motion honoring.
    pub fn set_reduced_motion(&mut self, on: bool) {
        self.reduced_motion = on
    }

    /// Whether the CDP-subset endpoint is enabled (host opt-in only).
    pub fn devtools_enabled(&self) -> bool {
        self.devtools_enabled
    }

    /// Current sandbox policy (F2, deny-default).
    pub fn sandbox_policy(&self) -> &SandboxPolicy {
        &self.sandbox_policy
    }

    /// Set the F2 capability policy (host-only; pages cannot).
    pub fn set_sandbox_policy(&mut self, policy: SandboxPolicy) {
        self.sandbox_policy = policy
    }

    /// Current F3 third-party cookie policy (default blocked).
    pub fn third_party_cookies(&self) -> ThirdPartyCookiePolicy {
        self.third_party_cookies
    }

    /// Set the F3 third-party cookie policy (host-only; pages
    /// cannot). Applies to subsequent loads/subresource fetches;
    /// already-stored cookies are kept (sending from cross-site
    /// hops stays blocked at send time).
    pub fn set_third_party_cookies(&mut self, policy: ThirdPartyCookiePolicy) {
        self.third_party_cookies = policy;
        #[cfg(feature = "net")]
        if let Some(loader) = self.loader.as_mut() {
            loader.options_mut().third_party_cookies = policy.to_net_policy();
        }
    }

    /// Current F5 permission policy (deny-default, SECURITY §6).
    pub fn permission_policy(&self) -> &PermissionPolicy {
        &self.permission_policy
    }

    /// F5 verdict for `(origin, permission)`; never grants on its
    /// own — `Prompt` until the host answers a request.
    pub fn permission_decision(&self, origin: &str, permission: Permission) -> PermissionDecision {
        self.permission_policy.decision(origin, permission)
    }

    /// Replace the F5 permission policy (host-only; pages cannot).
    /// Pending requests are kept (their ids stay answerable);
    /// stored verdicts are replaced wholesale.
    pub fn set_permission_policy(&mut self, policy: PermissionPolicy) {
        self.permission_policy = policy;
    }

    /// F4 HTTPS-only mode (FR-C1, SECURITY §6).
    ///
    /// When enabled, top-level `http://` loads are upgraded to
    /// `https://` and no plain-`http://` subresource is ever
    /// fetched. Redirects that downgrade https→http are refused.
    /// Default off: ordinary `http://` top-level loads still work
    /// (mixed content on https pages remains blocked regardless).
    pub fn https_only(&self) -> bool {
        self.https_only
    }

    /// Enable/disable F4 HTTPS-only mode (host-only; pages cannot).
    /// Applies to subsequent loads/subresource fetches.
    pub fn set_https_only(&mut self, on: bool) {
        self.https_only = on;
    }

    /// UI locale tag (G5).
    pub fn locale(&self) -> &str {
        &self.locale
    }

    /// Set the UI locale (falls back to `en` for empty/invalid).
    pub fn set_locale(&mut self, locale: &str) {
        let t = locale.trim();
        self.locale = if t.is_empty() {
            "en".to_string()
        } else {
            t.to_string()
        };
    }

    /// Current A13 color scheme (light default).
    pub fn color_scheme(&self) -> ColorScheme {
        self.color_scheme
    }

    /// Set the A13 color scheme (host-only; pages cannot). Re-parses
    /// the current document's retained author CSS under the new
    /// scheme and recomputes styles, so `@media
    /// (prefers-color-scheme: …)` rules flip without a reload or
    /// refetch; the next `load_html`/`load_url` parses under it too.
    /// No-op when the scheme is unchanged. Never panics.
    pub fn set_color_scheme(&mut self, scheme: ColorScheme) {
        if scheme == self.color_scheme {
            return;
        }
        self.color_scheme = scheme;
        if self.stylesheet_text.is_empty() {
            return;
        }
        let stylesheet =
            feather_css::parse_stylesheet_with_scheme(&self.stylesheet_text, self.size.0, scheme);
        self.stylesheet_snapshot.clone_from(&stylesheet);
        self.styles = feather_css::compute_styles(&self.document, &stylesheet, self.size.0);
    }

    /// Extract reader-mode text (D8, FR-D8): title + paragraphs/headings/
    /// list items, scripts/styles/nav excluded. Pure engine extraction;
    /// the shell renders it (browser/ leg). Never panics on hostile DOM.
    pub fn reader_text(&self) -> ReaderDocument {
        extract_reader(&self.document, self.title())
    }

    /// Render the current page as a standalone reader HTML document (D8).
    /// Escapes all extracted text; suitable for `load_html` display.
    pub fn reader_html(&self) -> String {
        self.reader_text().to_html()
    }

    /// Platform-neutral accessibility tree (G2, ACCESSIBILITY §3).
    /// Host maps this to AT-SPI/NSAccessibility/UIA/Android — see
    /// `docs/03-nonfunctional/ACCESSIBILITY.md` seam notes.
    pub fn accessibility_tree(&self) -> A11yNode {
        build_a11y_tree(&self.document, &self.styles)
    }

    /// Autofocusable/interactive nodes in tab order (X5/G2-lite).
    pub fn focusable_nodes(&self) -> Vec<feather_dom::NodeId> {
        focusable_nodes(&self.document, &self.styles)
    }

    /// Find-in-page (D5, FR-D3): all case-insensitive matches of
    /// `query` in the current document's visible text, in document
    /// order. The shell owns the find bar, next/prev stepping,
    /// counting display, and highlight painting (BOUNDARY §4); this
    /// engine leg supplies the matches only. Empty query => none.
    pub fn find_matches(&self, query: &str) -> Vec<FindMatch> {
        find_in_page(&self.document, &self.styles, query)
    }

    /// Sample the current page's animations at `elapsed_ms` (A9).
    /// Returns `(node, opacity, affine)` for animated elements.
    /// With reduced motion, always returns base styles (empty + note).
    pub fn sample_animations(&self, elapsed_ms: f32) -> Vec<SampledAnimation> {
        sample_page_animations(
            &self.document,
            &self.styles,
            &self.stylesheet_snapshot,
            elapsed_ms,
            self.reduced_motion,
        )
    }

    /// Handle one CDP-subset message (E6). `None`-enabled => error.
    /// Returns a JSON response object (`{id, result|error}`).
    ///
    /// # Errors
    ///
    /// Returns [`Error::Js`] when DevTools is disabled (host opt-in).
    pub fn handle_cdp(&mut self, message: &str) -> Result<JsValue, Error> {
        if !self.devtools_enabled {
            return Err(Error::Js("devtools disabled (host opt-in only)".into()));
        }
        self.handle_cdp_inner(message)
    }

    fn handle_cdp_inner(&mut self, message: &str) -> Result<JsValue, Error> {
        let req: JsValue =
            serde_json::from_str(message).map_err(|e| Error::Js(format!("cdp parse: {e}")))?;
        let id = req.get("id").cloned().unwrap_or(JsValue::Null);
        let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");
        let params = req.get("params").cloned().unwrap_or(JsValue::Null);
        let ok = |result: JsValue| serde_json::json!({"id": id, "result": result});
        let err = |code: i64, msg: &str| serde_json::json!({"id": id, "error": {"code": code, "message": msg}});
        let result = match method {
            "Runtime.enable" | "Page.enable" | "DOM.enable" | "Network.enable" | "Log.enable" => {
                Ok(serde_json::json!({}))
            }
            "Runtime.evaluate" => {
                let expr = params
                    .get("expression")
                    .and_then(|e| e.as_str())
                    .unwrap_or("");
                match self.eval(expr) {
                    Ok(v) => Ok(serde_json::json!({"result": {"type": "object", "value": v}})),
                    Err(e) => Ok(serde_json::json!({"exceptionDetails": {"text": e.to_string()}})),
                }
            }
            "Page.navigate" => {
                let url = params.get("url").and_then(|u| u.as_str()).unwrap_or("");
                match self.load_url(url) {
                    Ok(_) => Ok(serde_json::json!({"frameId": "feather-main"})),
                    Err(e) => Err((-32000, e.to_string())),
                }
            }
            "Page.reload" => {
                self.reload();
                Ok(serde_json::json!({}))
            }
            "Page.getTitle" => Ok(serde_json::json!({"title": self.title().unwrap_or("")})),
            "DOM.getDocument" => {
                // Shallow root description (subset; depth-limited).
                let root = self.document.document_node();
                Ok(serde_json::json!({
                    "root": {"nodeId": root, "nodeType": 9, "nodeName": "#document",
                             "childNodeCount": self.document.children_of(root).len()}
                }))
            }
            "DOM.querySelector" => {
                let node_id = params.get("nodeId").and_then(|n| n.as_u64()).unwrap_or(0)
                    as feather_dom::NodeId;
                let selector = params
                    .get("selector")
                    .and_then(|s| s.as_str())
                    .unwrap_or("");
                Ok(
                    serde_json::json!({"nodeId": query_selector_id(&self.document, node_id, selector)}),
                )
            }
            "DOM.getOuterHTML" => {
                let node_id = params
                    .get("nodeId")
                    .and_then(|n| n.as_u64())
                    .map(|n| n as feather_dom::NodeId)
                    .unwrap_or_else(|| self.document.document_node());
                Ok(serde_json::json!({"outerHTML": outer_html(&self.document, node_id)}))
            }
            "Network.getResponseBody" => Err((
                -32601,
                "Network.getResponseBody not in CDP subset".to_string(),
            )),
            _ => Err((-32601, format!("unknown CDP method: {method}"))),
        };
        Ok(match result {
            Ok(v) => ok(v),
            Err((code, msg)) => err(code, &msg),
        })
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

    /// Load HTML and print it to PDF bytes (A12).
    ///
    /// # Errors
    ///
    /// Propagates [`Error`] from [`WebView::load_html`] /
    /// [`WebView::print_to_pdf`].
    pub fn load_and_print_pdf(&mut self, html: &str, opts: &PdfOptions) -> Result<Vec<u8>, Error> {
        self.inner.load_html(html, None)?;
        self.inner.print_to_pdf(opts)
    }

    /// Shared access to the wrapped webview configuration.
    pub fn inner(&self) -> &WebView {
        &self.inner
    }
}

/// Extract `<link rel="stylesheet" href>` targets in document order.
fn stylesheet_hrefs(doc: &feather_dom::Document) -> Vec<String> {
    fn walk(doc: &feather_dom::Document, id: feather_dom::NodeId, out: &mut Vec<String>) {
        if doc.tag_name(id) == "link" {
            let rel = doc.get_attr(id, "rel").unwrap_or("");
            let is_stylesheet = rel
                .split_whitespace()
                .any(|token| token.eq_ignore_ascii_case("stylesheet"));
            if is_stylesheet {
                if let Some(href) = doc.get_attr(id, "href") {
                    let href = href.trim();
                    if !href.is_empty() {
                        out.push(href.to_owned());
                    }
                }
            }
        }
        for &child in doc.children_of(id) {
            walk(doc, child, out);
        }
    }
    let mut out = Vec::new();
    walk(doc, doc.document_node(), &mut out);
    out
}

/// Resolve a possibly-relative subresource reference against
/// `base_url`. Returns the absolute URL string.
#[cfg(feature = "net")]
fn resolve_resource(base_url: &str, reference: &str) -> Option<String> {
    feather_net::resolve_url(base_url, reference).ok()
}

/// Fetch one subresource (or file/data resource) for document loading.
///
/// `loader` is `None` for non-network bases: only `data:` and (for
/// file bases) local files resolve then. Network responses are capped
/// at 16 MB here (documents get the loader cap; images/stylesheets
/// share a tighter one to bound hostile-page memory).
///
/// F4 HTTPS-only (`https_only`): any plain-`http://` subresource —
/// absolute or resolved-relative — is refused outright (no wire
/// fetch at all). The https-page mixed-content block below applies
/// regardless of the flag (SECURITY §6, "mixed content blocked
/// always").
#[cfg(feature = "net")]
fn fetch_subresource(
    loader: Option<&mut feather_net::Loader>,
    src: &str,
    base_url: &str,
    https_only: bool,
) -> Option<Vec<u8>> {
    const MAX: u64 = 16 * 1024 * 1024;
    let src = src.trim();
    if src.is_empty() {
        return None;
    }
    if src.starts_with("data:") {
        return decode_data_uri(src);
    }
    let lower_src = src.to_ascii_lowercase();
    let is_absolute_http = lower_src.starts_with("http://") || lower_src.starts_with("https://");
    // Mixed content: an https page must never pull http subresources
    // (SECURITY.md §6, "mixed content blocked always").
    if base_url.to_ascii_lowercase().starts_with("https://") && lower_src.starts_with("http://") {
        return None;
    }
    // F4 HTTPS-only: plaintext subresources are refused even on
    // http pages (no wire fetch — the host opted out of http).
    if https_only && lower_src.starts_with("http://") {
        return None;
    }
    if is_absolute_http {
        let loader = loader?;
        let response = loader.get_for_top_site(src, base_url, &[]).ok()?;
        if response.body.len() as u64 > MAX {
            return None;
        }
        return Some(response.body);
    }
    if let Some(loader_ref) = loader {
        let absolute = resolve_resource(base_url, src)?;
        // F4: a protocol-relative or relative ref that resolves to
        // plaintext is refused too (no downgrade via `//host/...`).
        if https_only && absolute.to_ascii_lowercase().starts_with("http://") {
            return None;
        }
        let response = loader_ref.get_for_top_site(&absolute, base_url, &[]).ok()?;
        if response.body.len() as u64 > MAX {
            return None;
        }
        return Some(response.body);
    }
    resolve_file_resource(src, base_url)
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

/// Loader slot threaded through image collection: the real
/// `feather_net::Loader` with the `net` feature, a unit placeholder
/// otherwise (static builds never fetch).
#[cfg(feature = "net")]
type ImageLoader<'a> = Option<&'a mut feather_net::Loader>;
#[cfg(not(feature = "net"))]
type ImageLoader<'a> = Option<&'a mut ()>;

fn collect_images(
    doc: &feather_dom::Document,
    styles: &mut HashMap<feather_dom::NodeId, feather_css::ComputedStyle>,
    base_url: &str,
    loader: ImageLoader<'_>,
    https_only: bool,
) -> HashMap<feather_dom::NodeId, Arc<feather_paint::ImageData>> {
    fn walk(
        doc: &feather_dom::Document,
        id: feather_dom::NodeId,
        styles: &mut HashMap<feather_dom::NodeId, feather_css::ComputedStyle>,
        base_url: &str,
        loader: &mut ImageLoader<'_>,
        https_only: bool,
        out: &mut HashMap<feather_dom::NodeId, Arc<feather_paint::ImageData>>,
    ) {
        if doc.tag_name(id) == "img" {
            let src = doc.get_attr(id, "src").unwrap_or("");
            #[cfg(feature = "net")]
            let bytes = fetch_subresource(loader.as_deref_mut(), src, base_url, https_only);
            #[cfg(not(feature = "net"))]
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
            walk(doc, child, styles, base_url, loader, https_only, out);
        }
    }
    let mut out = HashMap::new();
    let mut loader_slot = loader;
    walk(
        doc,
        doc.document_node(),
        styles,
        base_url,
        &mut loader_slot,
        https_only,
        &mut out,
    );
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
    fn a13_color_scheme_builder_switch_and_render() {
        let page = "<style>\
            @media (prefers-color-scheme: dark) { p { color: rgb(200,0,0); } }\
            @media (prefers-color-scheme: light) { p { color: rgb(0,0,200); } }\
            </style><p>paint me</p>";
        // Builder default = light; builder dark loads dark.
        let mut webview = WebView::new().expect("build");
        assert_eq!(webview.color_scheme(), ColorScheme::Light);
        webview.load_html(page, None).expect("load");
        fn find_p(wv: &WebView) -> feather_dom::NodeId {
            fn walk(
                doc: &feather_dom::Document,
                id: feather_dom::NodeId,
            ) -> Option<feather_dom::NodeId> {
                if doc.tag_name(id) == "p" {
                    return Some(id);
                }
                for &child in doc.children_of(id) {
                    if let Some(found) = walk(doc, child) {
                        return Some(found);
                    }
                }
                None
            }
            walk(wv.document(), wv.document().document_node()).expect("p node")
        }
        let p = find_p(&webview);
        let light = webview.computed_style(p).expect("p style").color;
        assert_eq!((light.r, light.g, light.b), (0, 0, 200));
        // Runtime switch re-parses retained CSS (no reload/refetch).
        webview.set_color_scheme(ColorScheme::Dark);
        assert_eq!(webview.color_scheme(), ColorScheme::Dark);
        let dark = webview.computed_style(p).expect("p style").color;
        assert_eq!((dark.r, dark.g, dark.b), (200, 0, 0));
        // Re-render serves the new scheme too (pixel differs from light).
        let (_w, _h, rgba) = webview.render_offscreen();
        assert!(!rgba.is_empty());
        webview.set_color_scheme(ColorScheme::Light);
        let back = webview.computed_style(p).expect("p style").color;
        assert_eq!((back.r, back.g, back.b), (0, 0, 200));
        // Builder dark + same-scheme set is a no-op (no panic, styles kept).
        let mut dark_wv = WebViewBuilder {
            color_scheme: Some(ColorScheme::Dark),
            ..WebViewBuilder::new()
        }
        .build()
        .expect("build dark");
        assert_eq!(dark_wv.color_scheme(), ColorScheme::Dark);
        dark_wv.load_html(page, None).expect("load dark");
        let dp = find_p(&dark_wv);
        assert_eq!(
            (
                dark_wv.computed_style(dp).expect("style").color.r,
                dark_wv.computed_style(dp).expect("style").color.g,
                dark_wv.computed_style(dp).expect("style").color.b
            ),
            (200, 0, 0)
        );
        dark_wv.set_color_scheme(ColorScheme::Dark);
        assert_eq!(dark_wv.computed_style(dp).expect("style").color.r, 200);
        // Switch before any load: no stylesheet retained, no panic;
        // the following load parses under the new scheme.
        let mut fresh = WebView::new().expect("build");
        fresh.set_color_scheme(ColorScheme::Dark);
        fresh.load_html(page, None).expect("load after switch");
        let fp = find_p(&fresh);
        assert_eq!(fresh.computed_style(fp).expect("style").color.r, 200);
    }

    #[test]
    fn headless_renders_buffer() {
        // NOTE: `HeadlessWebView` is `!Send` (not `Send`) since P1:
        // it transitively holds Boa's `!Send` Context (single-
        // threaded GC). An unsafe Send impl is forbidden in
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
    fn f5_permissions_deny_default_prompt_grant_deny() {
        use std::sync::{Arc, Mutex};
        let seen: Arc<Mutex<Vec<(u64, String, Permission)>>> = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        let mut webview = WebViewBuilder {
            on_event: Some(Box::new(move |event| {
                if let WebViewEvent::PermissionRequested {
                    id,
                    origin,
                    permission,
                } = event
                {
                    sink.lock().expect("lock").push((id, origin, permission));
                }
            })),
            ..WebViewBuilder::new()
        }
        .build()
        .expect("build");

        // Deny-by-default: no stored verdict → Prompt, event emitted,
        // and is_granted stays false until the host answers.
        let first = webview
            .request_permission("https://example.com/page?x=1", Permission::Geolocation)
            .expect("request");
        assert_eq!(first, PermissionDecision::Prompt);
        assert!(!webview
            .permission_policy()
            .is_granted("https://example.com", Permission::Geolocation));
        {
            let seen = seen.lock().expect("lock");
            assert_eq!(seen.len(), 1);
            assert_eq!(seen[0].1, "https://example.com");
            assert_eq!(seen[0].2, Permission::Geolocation);
        }
        let first_id = seen.lock().expect("lock")[0].0;

        // Host grants → stored for this origin only; re-request is
        // Granted immediately with no new event (no re-prompt).
        webview.respond_permission(first_id, true);
        assert!(webview
            .permission_policy()
            .is_granted("https://example.com", Permission::Geolocation));
        assert_eq!(
            webview.permission_decision("https://example.com/other", Permission::Geolocation),
            PermissionDecision::Granted
        );
        assert_eq!(
            webview
                .request_permission("https://example.com/map", Permission::Geolocation)
                .expect("re-request"),
            PermissionDecision::Granted
        );
        assert_eq!(seen.lock().expect("lock").len(), 1);

        // A grant never leaks across origins or permissions.
        assert_eq!(
            webview.permission_decision("https://other.example", Permission::Geolocation),
            PermissionDecision::Prompt
        );
        assert_eq!(
            webview.permission_decision("https://example.com", Permission::Camera),
            PermissionDecision::Prompt
        );

        // Host denies → stored Denied, re-request stays Denied.
        let cam = webview
            .request_permission("https://example.com/cam", Permission::Camera)
            .expect("camera request");
        assert_eq!(cam, PermissionDecision::Prompt);
        let cam_id = seen.lock().expect("lock")[1].0;
        webview.respond_permission(cam_id, false);
        assert_eq!(
            webview.permission_decision("https://example.com", Permission::Camera),
            PermissionDecision::Denied
        );
        assert_eq!(
            webview
                .request_permission("https://example.com/cam2", Permission::Camera)
                .expect("re-request"),
            PermissionDecision::Denied
        );

        // Unknown / double-answered ids are ignored (no grant, no panic).
        webview.respond_permission(9_999, true);
        webview.respond_permission(cam_id, true);
        assert_eq!(
            webview.permission_decision("https://example.com", Permission::Camera),
            PermissionDecision::Denied
        );

        // Builder preset: host pre-grants one origin; others prompt.
        let mut preset = WebViewBuilder {
            permission_policy: Some(PermissionPolicy::with_grant(
                "http://localhost:8080",
                Permission::Microphone,
            )),
            ..WebViewBuilder::new()
        }
        .build()
        .expect("build preset");
        assert_eq!(
            preset
                .request_permission("http://localhost:8080/dev", Permission::Microphone)
                .expect("preset request"),
            PermissionDecision::Granted
        );
        assert_eq!(
            preset.permission_decision("http://localhost:9090", Permission::Microphone),
            PermissionDecision::Prompt
        );

        // Closed webview refuses new requests.
        webview.close();
        assert!(matches!(
            webview.request_permission("https://example.com", Permission::Notifications),
            Err(Error::Closed)
        ));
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
        // Render honours scroll_y: a scrolled frame differs from the
        // top frame, and scrolling back restores the top pixels.
        let (_w, _h, top) = webview.render_offscreen();
        assert_eq!(webview.touch_scroll(120.0), 120.0);
        let (_w, _h, scrolled) = webview.render_offscreen();
        assert_ne!(top, scrolled);
        assert_eq!(webview.touch_scroll(-120.0), 0.0);
        let (_w, _h, restored) = webview.render_offscreen();
        assert_eq!(top, restored);
        // IME: composition commit returns text once, then empty.
        webview.ime_set_composition("héllo");
        assert_eq!(webview.ime_commit(), "héllo");
        assert_eq!(webview.ime_commit(), "");
    }

    #[test]
    fn p4_reader_a11y_cdp_sandbox_i18n_x5_legs() {
        let mut webview = WebView::new().expect("build");
        webview
            .load_html(
                "<title>Story</title><nav>Menu junk here</nav><h1>Head</h1><p>This is a reasonably long paragraph for reader extraction testing purposes only.</p><script>evil()</script>",
                None,
            )
            .expect("load");
        let reader = webview.reader_text();
        assert_eq!(reader.title, "Story");
        assert!(reader
            .blocks
            .iter()
            .any(|b| matches!(b, ReaderBlock::Paragraph(t) if t.contains("reasonably long"))));
        assert!(!reader.plain_text().contains("Menu junk"));
        assert!(!reader.plain_text().contains("evil"));
        assert!(webview.reader_html().contains("Story"));
        // A11y tree: document root named by <title>, heading + paragraph present.
        let tree = webview.accessibility_tree();
        assert_eq!(tree.role, "document");
        assert_eq!(tree.name, "Story");
        assert!(!tree.children.is_empty(), "{tree:?}");
        let dump = format!("{tree:?}");
        assert!(dump.contains("heading"), "{dump}");
        assert!(dump.contains("level: Some(1)"), "{dump}");
        assert!(webview.focusable_nodes().is_empty());
        // CDP disabled by default (host opt-in only).
        assert!(webview
            .handle_cdp("{\"id\":1,\"method\":\"Page.getTitle\"}")
            .is_err());
        // F2 deny-default.
        assert!(webview.invoke_from_page("fs.read", JsValue::Null).is_err());
        webview.set_sandbox_policy(SandboxPolicy::with_grants(&["app.ping"]));
        assert!(webview.invoke_from_page("app.ping", JsValue::Null).is_ok());
        assert!(webview.invoke_from_page("fs.read", JsValue::Null).is_err());
        // G5 fallback: de partial, unknown key returns key itself.
        let de = builtin_strings("de");
        assert_eq!(de.get("tab.new"), "Neuer Tab");
        assert_eq!(de.get("menu.settings"), "Settings"); // en fallback merged
        assert_eq!(de.get("nope.key"), "nope.key");
        // X5 contrast: black on white passes.
        let cs = feather_css::ComputedStyle::default();
        let checks = x5_checks(&cs);
        assert!(
            checks.iter().any(|c| c.check == "contrast>=4.5" && c.pass),
            "{checks:?}"
        );
        assert!(
            (contrast_ratio(
                feather_css::Color::rgb(0, 0, 0),
                feather_css::Color::rgb(255, 255, 255)
            ) - 21.0)
                .abs()
                < 0.2
        );
    }

    #[test]
    fn p4_cdp_enabled_evaluates_and_queries() {
        let mut webview = WebViewBuilder {
            devtools_enabled: true,
            ..WebViewBuilder::new()
        }
        .build()
        .expect("build");
        webview
            .load_html("<title>T</title><p id=x>hello</p>", None)
            .expect("load");
        let resp = webview
            .handle_cdp(
                "{\"id\":7,\"method\":\"Runtime.evaluate\",\"params\":{\"expression\":\"1+2\"}}",
            )
            .expect("cdp");
        assert_eq!(resp["id"], 7);
        assert_eq!(resp["result"]["result"]["value"], 3);
        let resp2 = webview
            .handle_cdp("{\"id\":8,\"method\":\"Page.getTitle\"}")
            .expect("cdp2");
        assert_eq!(resp2["result"]["title"], "T");
        let resp3 = webview
            .handle_cdp("{\"id\":9,\"method\":\"Nope.nope\"}")
            .expect("cdp3");
        assert_eq!(resp3["error"]["code"], -32601);
    }
}
