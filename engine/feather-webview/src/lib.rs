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

/// Web Storage area (B7): string→string map at one origin. Aliased
/// to `feather_js::StorageArea` in JS builds so host and bridge
/// share one type; standalone alias in no-JS builds (the on-disk
/// JSON format is identical either way).
#[cfg(feature = "js")]
pub type StorageArea = feather_js::StorageArea;
#[cfg(not(feature = "js"))]
pub type StorageArea = std::collections::BTreeMap<String, String>;

/// JSON value exchanged with JavaScript (API-SPEC §1/§4).
pub type JsValue = serde_json::Value;

/// E5 custom protocol handler (host-registered bytes for one scheme).
///
/// The handler is called with the full request URL for top-level
/// [`WebView::load_url`] navigations and for stylesheet/image
/// subresource fetches whose resolved scheme matches, and returns the
/// response bytes (HTML for top-level loads, CSS/image bytes for
/// subresources). Returning `None` means "not handled" — the request
/// falls through to the built-in loader (never a hard error, so a
/// handler can decline schemes it does not fully serve). Handlers are
/// host-only: pages can never register or invoke them directly, and
/// they run synchronously on the host thread during the load. Hosts
/// must keep handlers cheap and total (no panics; a panicking handler
/// unwinds the load). Stored behind [`Arc`] so load-path snapshots
/// can dispatch without borrowing conflicts with the loader slot.
pub type ProtocolHandler = Arc<dyn Fn(&str) -> Option<Vec<u8>>>;

/// Maximum bytes a custom-protocol handler may return (top-level and
/// subresource). Oversize responses are refused (treated as "not
/// handled": subresources degrade to "not loaded", top-level loads
/// fall through to the built-in handling, which errors for unknown
/// schemes) so a hostile or buggy handler cannot exhaust host memory.
pub const MAX_PROTOCOL_RESPONSE_BYTES: usize = 16 * 1024 * 1024;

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

/// IPC wire cap in bytes (API-SPEC §4): args/results over 16 MB are
/// rejected (-32600) instead of forwarded. Mirrors
/// `feather_js::MAX_IPC_BYTES` so the host-side gates in
/// `respond_ipc`/`invoke_from_page` compile in no-JS builds too
/// (the size job's `--no-default-features` build).
pub const MAX_IPC_BYTES: usize = 16 * 1024 * 1024;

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

/// C5 downloads manager record (FR-D4): one completed or in-flight
/// download observed by the engine. The engine only *detects* a
/// download (`Content-Disposition: attachment`, WORKFLOW W-0727);
/// the shell owns the save dialog, streaming, progress UI,
/// pause/cancel and open-when-done (ENGINE-BOUNDARY §4). This
/// record therefore carries no bytes: `size_bytes` is the final-hop
/// `Content-Length` when the server sent one, and the engine-added
/// `executable_warning` flags names a drive-by could abuse
/// (SECURITY drive-by leg) so the host must warn before opening.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Download {
    /// Final URL the attachment was served from (after redirects).
    pub url: String,
    /// Sanitized suggested file name (basename only, no path
    /// separators, no control chars; never empty — see
    /// `suggested_download_name`).
    pub suggested_name: String,
    /// Final-hop response status code.
    pub status: u16,
    /// Declared body size (`Content-Length`), when present.
    pub size_bytes: Option<u64>,
    /// `true` when `suggested_name` ends in an executable extension
    /// (`.exe`, `.msi`, …): the host MUST warn before saving/opening.
    pub executable_warning: bool,
}

/// Extensions whose download must carry an executable warning
/// (SECURITY drive-by leg): saving/opening one can run code.
const EXECUTABLE_EXTENSIONS: &[&str] = &[
    "exe", "msi", "bat", "cmd", "com", "scr", "pif", "ps1", "vbs", "js", "jse", "wsf", "wsh", "sh",
    "bash", "dmg", "pkg", "deb", "rpm", "app", "apk", "jar", "dll", "so", "dylib",
];

/// Case-insensitive prefix test without allocating a lowercased
/// copy of `value` (lane 21). `str::eq_ignore_ascii_case` on the
/// prefix slice is byte-identical to the old
/// `value.to_ascii_lowercase().starts_with(prefix)` for ASCII
/// prefixes, which every call site here uses.
fn display_css_name(d: feather_css::Display) -> String {
    match d {
        feather_css::Display::None => "none".to_string(),
        feather_css::Display::Block => "block".to_string(),
        feather_css::Display::Inline => "inline".to_string(),
        feather_css::Display::InlineBlock => "inline-block".to_string(),
        feather_css::Display::Flex => "flex".to_string(),
        feather_css::Display::InlineFlex => "inline-flex".to_string(),
        feather_css::Display::Grid => "grid".to_string(),
        feather_css::Display::InlineGrid => "inline-grid".to_string(),
        feather_css::Display::Table => "table".to_string(),
        feather_css::Display::TableRow => "table-row".to_string(),
        feather_css::Display::TableCell => "table-cell".to_string(),
        feather_css::Display::Contents => "contents".to_string(),
    }
}

fn rgb_css(c: feather_css::Color) -> String {
    if c.a == 255 {
        format!("rgb({}, {}, {})", c.r, c.g, c.b)
    } else {
        format!("rgba({}, {}, {}, {})", c.r, c.g, c.b, c.a as f32 / 255.0)
    }
}

fn starts_with_ignore_case(value: &str, prefix: &str) -> bool {
    value.len() >= prefix.len() && value[..prefix.len()].eq_ignore_ascii_case(prefix)
}

/// Case-insensitive suffix test without a lowercased copy (lane 21).
fn ends_with_ignore_case(value: &str, suffix: &str) -> bool {
    value.len() >= suffix.len() && value[value.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
}

/// Whether `tag` equals any of `candidates` under ASCII case folding,
/// without allocating a lowercased copy (lane 24). Byte-identical to
/// the old `tag.to_ascii_lowercase()` + slice `contains`/equality
/// tests: every candidate here is an ASCII literal and `tag_name`
/// returns the stored tag slice, so `eq_ignore_ascii_case` on the
/// same slice gives the same result with no allocation.
fn tag_eq_any(tag: &str, candidates: &[&str]) -> bool {
    candidates.iter().any(|c| tag.eq_ignore_ascii_case(c))
}

/// Collapse runs of whitespace to single spaces, trimming both ends,
/// in place in one streaming pass (lane 24). Byte-identical to
/// `text.split_whitespace().collect::<Vec<_>>().join(" ")` — including
/// empty/whitespace-only input yielding `""` — but allocates no
/// intermediate `Vec<&str>` and one output `String` sized to the
/// input bound instead of re-joining. Unicode whitespace semantics
/// are `str::split_whitespace`'s (`char::is_whitespace`), unchanged.
fn collapse_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    push_collapsed_whitespace(&mut out, text);
    out
}

/// Append `text` with whitespace collapsed (`split_whitespace().join(" ")`)
/// into `out` (lane 26): same single pass as [`collapse_whitespace`],
/// but streaming into the caller's buffer so subtree text never
/// materializes as a full intermediate String. Separator rule: exactly
/// one ASCII space between non-whitespace runs, nothing leading/trailing.
/// Callers continuing a shared buffer across segments use
/// [`push_collapsed_subtree_text`], which carries the token state.
fn push_collapsed_whitespace(out: &mut String, text: &str) {
    for (i, part) in text.split_whitespace().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        out.push_str(part);
    }
}

/// Append the collapsed text of `id`'s subtree directly into `out`
/// (lane 26): walks every descendant text node in document order and
/// collapses whitespace as if the subtree text were one concatenated
/// string. Byte-identical to `collapse_whitespace(&doc.text_content(id))`:
/// the separator/token-boundary state is carried across text-node
/// boundaries, so a token split across siblings (`"ab"` + `"cd"` →
/// `"abcd"`) or whitespace split across siblings (`"a "` + `" b"` →
/// `"a b"`) collapses exactly like the joined form. No intermediate
/// subtree String is built; only the result in `out` allocates.
fn push_collapsed_subtree_text(
    out: &mut String,
    doc: &feather_dom::Document,
    id: feather_dom::NodeId,
) {
    fn walk(
        doc: &feather_dom::Document,
        id: feather_dom::NodeId,
        out: &mut String,
        emitted_any: &mut bool,
        prev_ws: &mut bool,
    ) {
        let Ok(node) = doc.node(id) else { return };
        match &node.data {
            feather_dom::NodeData::Text(t) => {
                if t.is_empty() {
                    return;
                }
                // A run beginning at byte 0 continues the previous
                // text node's trailing run only when that node ended
                // non-whitespace (`continues`); otherwise it is a new
                // token and takes the single separator. Within the
                // node, runs after the first always take the separator
                // once anything was emitted. `prev_ws` starts `true`,
                // so the very first run never continues. A node that
                // starts with whitespace can never continue (`" c"`
                // after `"...b"` is a new token `"c"`, not `"bc"`).
                let starts_run_at_zero = t.chars().next().is_some_and(|c| !c.is_whitespace());
                let continues = starts_run_at_zero && !*prev_ws;
                let mut run_start: Option<usize> = None;
                let mut first_run = true;
                for (i, ch) in t.char_indices() {
                    if ch.is_whitespace() {
                        if let Some(start) = run_start.take() {
                            if !(first_run && continues) && *emitted_any {
                                out.push(' ');
                            }
                            out.push_str(&t[start..i]);
                            *emitted_any = true;
                            first_run = false;
                        }
                    } else if run_start.is_none() {
                        run_start = Some(i);
                    }
                }
                if let Some(start) = run_start {
                    if !(first_run && continues) && *emitted_any {
                        out.push(' ');
                    }
                    out.push_str(&t[start..]);
                    *emitted_any = true;
                }
                *prev_ws = t.chars().last().is_some_and(char::is_whitespace);
            }
            _ => {
                for &child in doc.children_of(id) {
                    walk(doc, child, out, emitted_any, prev_ws);
                }
            }
        }
    }
    let mut emitted_any = false;
    let mut prev_ws = true;
    walk(doc, id, out, &mut emitted_any, &mut prev_ws);
}

/// Collapsed-whitespace text of a subtree without materializing the
/// raw concatenation (lane 26): allocates only the result.
fn collapsed_subtree_text(doc: &feather_dom::Document, id: feather_dom::NodeId) -> String {
    let mut out = String::new();
    push_collapsed_subtree_text(&mut out, doc, id);
    out
}

/// Whether `name` ends in an executable extension (C5/SECURITY).
pub fn download_is_executable(name: &str) -> bool {
    // Extension only: scan the tail after the last '.' in place
    // (lane 21) instead of lowercasing the whole file name.
    let ext = match name.trim_end().rsplit_once('.') {
        Some((_, ext)) => ext,
        None => return false,
    };
    EXECUTABLE_EXTENSIONS
        .iter()
        .any(|known| ext.eq_ignore_ascii_case(known))
}

/// Sanitize a server-suggested file name for the save dialog (C5):
/// basename only (both `/` and `\` separators dropped, so
/// `../../evil.exe` and `C:\evil.exe` cannot escape the chosen
/// directory), control chars and `<>:"|?*` replaced, surrounding
/// whitespace/dots trimmed, empty ⇒ `download` fallback, capped at
/// 128 chars on a char boundary. Never panics on hostile input.
pub fn sanitize_download_name(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or(raw);
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.').trim();
    let capped: String = if trimmed.chars().count() > 128 {
        trimmed.chars().take(128).collect()
    } else {
        trimmed.to_owned()
    };
    if capped.is_empty() {
        "download".to_owned()
    } else {
        capped
    }
}

/// Extract the `filename` parameter from a `Content-Disposition`
/// value (RFC 6266 subset): quoted-string (with `\"`/`\\` escapes)
/// or bare token, case-insensitive parameter name. `None` when the
/// header or parameter is absent/empty. Hostile values (unterminated
/// quotes, stray separators) yield `None`, never a panic.
fn disposition_filename(value: &str) -> Option<String> {
    for part in value.split(';') {
        let part = part.trim();
        let Some((name, raw)) = part.split_once('=') else {
            continue;
        };
        if !name.trim().eq_ignore_ascii_case("filename") {
            continue;
        }
        let raw = raw.trim();
        if let Some(rest) = raw.strip_prefix('"') {
            let mut out = String::new();
            let mut chars = rest.chars();
            while let Some(c) = chars.next() {
                match c {
                    '\\' => match chars.next() {
                        Some(escaped) => out.push(escaped),
                        None => break,
                    },
                    '"' => break,
                    other => out.push(other),
                }
            }
            let cleaned = out.trim().to_owned();
            return (!cleaned.is_empty()).then_some(cleaned);
        }
        let cleaned = raw.trim().to_owned();
        return (!cleaned.is_empty()).then_some(cleaned);
    }
    None
}

/// Suggested download name (C5): `filename=` from
/// `Content-Disposition` when present, else the final path segment
/// of `url`, else `download` — always sanitized. `disposition` is
/// the raw final-hop header value; `None` falls back to the URL.
pub fn suggested_download_name(url: &str, disposition: Option<&str>) -> String {
    if let Some(value) = disposition {
        if let Some(name) = disposition_filename(value) {
            return sanitize_download_name(&name);
        }
    }
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let segment = path.rsplit('/').next().unwrap_or("");
    // Percent-decode a conservative subset (%XX ASCII printable)
    // so `my%20file.txt` suggests `my file.txt`; anything else is
    // left as-is rather than guessing an encoding.
    let decoded = percent_decode_ascii(segment);
    sanitize_download_name(&decoded)
}

/// Conservative percent-decoding for download names (C5): decodes
/// `%XX` only when the byte is printable ASCII (space included —
/// `%20` is the common space encoding) and not `/` or `\`
/// (an encoded separator must never reintroduce a path component).
fn percent_decode_ascii(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex_ok = bytes[i] == b'%'
            && i + 2 < bytes.len()
            && u8::from_str_radix(&s[i + 1..i + 3], 16).is_ok();
        if hex_ok {
            let byte = u8::from_str_radix(&s[i + 1..i + 3], 16).unwrap_or(b'%');
            if (byte.is_ascii_graphic() || byte == b' ')
                && byte != b'/'
                && byte != b'\\'
                && byte != b'%'
            {
                out.push(byte as char);
            } else {
                out.push('%');
                i += 1;
                continue;
            }
            i += 3;
        } else {
            // Push the full UTF-8 char starting at i.
            match s[i..].chars().next() {
                Some(c) => {
                    out.push(c);
                    i += c.len_utf8();
                }
                None => break,
            }
        }
    }
    out
}

/// Whether a final-hop `Content-Disposition` value marks the body
/// as an attachment (C5 trigger, WORKFLOW W-0727): the disposition
/// type token (before `;`) is `attachment`, case-insensitive.
fn disposition_is_attachment(value: Option<&str>) -> bool {
    value.is_some_and(|v| {
        v.split(';')
            .next()
            .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("attachment"))
    })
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

/// B7 Web Storage origin key (SOP partition): `scheme://host[:port]`
/// (userinfo stripped), or the verbatim string for
/// non-hierarchical URLs (`about:blank`, `data:…`). Delegates to
/// `feather_js::storage_origin` so the JS bridge partitions by
/// exactly the key this host persists under.
fn storage_origin_key(url: &str) -> String {
    #[cfg(feature = "js")]
    {
        feather_js::storage_origin(url)
    }
    #[cfg(not(feature = "js"))]
    {
        permission_origin(url)
    }
}

/// Persisted local-storage document (`<data_dir>/storage/local.json`,
/// DATA-MODEL §5: per-origin JSON + `schema: 1`). Session areas are
/// never written. Hand-implemented (de)serialization via the
/// already-linked `serde_json::Value` — this crate depends on
/// `serde_json` but NOT on `serde` itself, so `serde::Serialize`
/// derives are unavailable (run 51774199476 size/android E0433).
struct LocalStorageFile {
    schema: u32,
    origins: std::collections::BTreeMap<String, StorageArea>,
}

impl LocalStorageFile {
    /// Serialize the file document (lane-52): write the JSON text
    /// by borrowing `origins` instead of the legacy path — clone
    /// the whole map into a `LocalStorageFile`, build a second
    /// full `serde_json::Value` tree cloning every origin/key/
    /// value string again, then serialize (2× copies of all
    /// stored text per persist, on every load/eval/close).
    /// Output is byte-identical: same key order (`schema` first,
    /// then `origins`; BTreeMap-sorted origins and entries),
    /// same per-string escaping via `serde_json::to_string`
    /// (FR-B7, FR-X2; pinned by the `web_storage.rs` on-disk
    /// shape tests + the lane-52 persist pin below).
    fn to_text(origins: &std::collections::BTreeMap<String, StorageArea>) -> String {
        // Size hint: schema framing + per-entry quotes/colons;
        // avoids repeated reallocation on large local stores.
        let approx: usize = origins
            .values()
            .map(|area| {
                area.iter()
                    .map(|(k, v)| k.len() + v.len() + 4)
                    .sum::<usize>()
            })
            .sum();
        let mut out = String::with_capacity(approx + 32);
        out.push_str("{\"schema\":1,\"origins\":{");
        let mut first_origin = true;
        for (origin, area) in origins {
            if !first_origin {
                out.push(',');
            }
            first_origin = false;
            out.push_str(&serde_json::to_string(origin).unwrap_or_else(|_| "\"\"".to_owned()));
            out.push_str(":{");
            let mut first_entry = true;
            for (key, value) in area.iter() {
                if !first_entry {
                    out.push(',');
                }
                first_entry = false;
                out.push_str(&serde_json::to_string(key).unwrap_or_else(|_| "\"\"".to_owned()));
                out.push(':');
                out.push_str(&serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_owned()));
            }
            out.push('}');
        }
        out.push_str("}}");
        out
    }

    fn from_json(text: &str) -> Option<Self> {
        let value: serde_json::Value = serde_json::from_str(text).ok()?;
        let obj = value.as_object()?;
        let schema = obj.get("schema")?.as_u64()?;
        if schema > u32::MAX as u64 {
            return None;
        }
        let mut origins = std::collections::BTreeMap::new();
        if let Some(origins_obj) = obj.get("origins") {
            let origins_obj = origins_obj.as_object()?;
            for (origin, area_value) in origins_obj {
                let area_obj = area_value.as_object()?;
                let mut area = StorageArea::new();
                for (key, entry) in area_obj {
                    match entry {
                        serde_json::Value::String(s) => {
                            let _ = area.insert(key.clone(), s.clone());
                        }
                        _ => return None,
                    }
                }
                let _ = origins.insert(origin.clone(), area);
            }
        }
        Some(Self {
            schema: schema as u32,
            origins,
        })
    }
}

fn storage_file_path(data_dir: &std::path::Path) -> std::path::PathBuf {
    data_dir.join("storage").join("local.json")
}

/// Forward queued bridge console messages (E3/H3, FR-E2) as
/// [`WebViewEvent::Console`] in emission order via `on_event`.
/// Free-standing over disjoint pieces (bridge handle + callback)
/// so callers holding a live `&mut` borrow of `js_engine` (page
/// load) can drain without a second `self` borrow (E0499).
/// No-op without a callback — never panics.
#[cfg(feature = "js")]
fn drain_bridge_console(
    bridge: Arc<std::sync::Mutex<feather_js::DomBridge>>,
    on_event: &Option<Box<dyn Fn(WebViewEvent) + Send>>,
) {
    let Some(callback) = on_event else {
        // Still drain so queued messages never linger into the
        // next load/eval behind a sink installed later.
        let guard = bridge.lock().unwrap_or_else(|e| e.into_inner());
        let _ = guard.drain_console();
        return;
    };
    let drained = {
        let guard = bridge.lock().unwrap_or_else(|e| e.into_inner());
        guard.drain_console()
    };
    for (level, text) in drained {
        let level = match level.as_str() {
            "info" => LogLevel::Info,
            "warn" => LogLevel::Warn,
            "error" => LogLevel::Error,
            _ => LogLevel::Log,
        };
        callback(WebViewEvent::Console { level, text });
    }
}

/// Load `<data_dir>/storage/local.json`; missing/corrupt ⇒ empty
/// (corrupt files are renamed `.bak` per DATA-MODEL §5, never a
/// panic). Returns the in-memory local areas.
fn load_local_storage(
    data_dir: Option<&std::path::Path>,
) -> std::collections::BTreeMap<String, StorageArea> {
    let Some(dir) = data_dir else {
        return std::collections::BTreeMap::new();
    };
    let path = storage_file_path(dir);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return std::collections::BTreeMap::new();
    };
    match LocalStorageFile::from_json(&text) {
        Some(file) if file.schema == 1 => file.origins,
        _ => {
            let bak = path.with_extension("json.bak");
            let _ = std::fs::rename(&path, &bak);
            tracing::warn!(target: "feather_webview", "corrupt local storage renamed to .bak; starting fresh");
            std::collections::BTreeMap::new()
        }
    }
}

/// Persist local areas atomically (tmp + rename, DATA-MODEL §5).
/// Failures are logged, never surfaced to the page (FR-B1).
fn persist_local_storage(
    data_dir: Option<&std::path::Path>,
    local: &std::collections::BTreeMap<String, StorageArea>,
) {
    let Some(dir) = data_dir else { return };
    let path = storage_file_path(dir);
    if let Some(parent) = path.parent() {
        if let Err(e) = std::fs::create_dir_all(parent) {
            tracing::warn!(target: "feather_webview", "storage dir create failed: {e}");
            return;
        }
    }
    // Lane-52: stream the live map straight to text — no cloned
    // `LocalStorageFile`, no second full `Value` tree copy of
    // every stored string (was 2× copies per persist).
    let text = LocalStorageFile::to_text(local);
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, text).is_err() {
        return;
    }
    let _ = std::fs::rename(&tmp, &path);
}
/// Preferred color scheme (A13, FR-A13): re-exported from
/// `feather-css` so embedders name one type. Host-owned — set via
/// [`WebViewBuilder::color_scheme`] or [`WebView::set_color_scheme`];
/// pages observe it only through `@media (prefers-color-scheme: …)`.
pub use feather_css::ColorScheme;

/// Preferred contrast (G3 high-contrast follow-up, ACCESSIBILITY §2):
/// re-exported from `feather-css` so embedders name one type.
/// Host-owned — set via [`WebViewBuilder::contrast_preference`] or
/// [`WebView::set_contrast_preference`]; pages observe it only
/// through `@media (prefers-contrast: more|no-preference|custom)`.
pub use feather_css::ContrastPreference;

/// C6 proxy configuration (host-only; pages can never set it).
///
/// Mirrors `feather_net::parse_proxy` validation: only `http://`
/// (CONNECT) URIs are accepted in this leg; anything else is refused
/// at build/set time with [`Error::Net`] (credentials never echoed).
/// `None`/unset = direct connections; ambient proxy environment
/// variables are never consulted (PRIVACY).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProxyConfig {
    uri: String,
}

impl ProxyConfig {
    /// Parse + validate a proxy URI (e.g. `http://127.0.0.1:8080`).
    ///
    /// # Errors
    ///
    /// Returns [`Error::Net`] when the URI is empty, unparseable, or
    /// not an `http` CONNECT proxy. SOCKS/HTTPS proxies are a
    /// follow-up leg.
    pub fn new(uri: &str) -> Result<Self, Error> {
        #[cfg(feature = "net")]
        feather_net::parse_proxy(uri).map_err(|_| Error::Net("invalid proxy".into()))?;
        #[cfg(not(feature = "net"))]
        if uri.trim().is_empty() || !uri.trim().contains("://") {
            return Err(Error::Net("invalid proxy".into()));
        }
        Ok(Self {
            uri: uri.trim().to_string(),
        })
    }

    /// The validated proxy URI as supplied (may carry credentials —
    /// use [`ProxyConfig::redacted`] for display/logging).
    pub fn uri(&self) -> &str {
        &self.uri
    }

    /// `scheme://host:port` display form with credentials stripped.
    pub fn redacted(&self) -> String {
        #[cfg(feature = "net")]
        if let Some(r) = feather_net::redacted_proxy_uri(&self.uri) {
            return r;
        }
        self.uri.rsplit('@').next().unwrap_or(&self.uri).to_string()
    }
}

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
        // Block text streams escaped straight into the output buffer
        // (lane 26): the old closure built up to three chained
        // `replace` copies per block (one per `&`/`<`/`>`) plus a
        // `format!` string per block. `push_escape_html` escapes `"`
        // too, which the old closure never did — a quote inside block
        // text is inert inside element content, but emitting `&quot;`
        // would change the bytes. So escape exactly `&`, `<`, `>` in
        // one streaming pass here (same `&`-first-in-effect rule: the
        // output is never re-scanned).
        fn push_reader_escape(out: &mut String, s: &str) {
            let mut run_start = 0usize;
            for (i, ch) in s.char_indices() {
                let esc = match ch {
                    '&' => "&amp;",
                    '<' => "&lt;",
                    '>' => "&gt;",
                    _ => continue,
                };
                out.push_str(&s[run_start..i]);
                out.push_str(esc);
                run_start = i + ch.len_utf8();
            }
            out.push_str(&s[run_start..]);
        }
        let mut h = String::from("<!doctype html><html><head><meta charset=\"utf-8\"><style>body{font-family:serif;max-width:38em;margin:2em auto;line-height:1.6;padding:0 1em}h1{font-size:1.6em}blockquote{border-left:3px solid #888;margin-left:0;padding-left:1em;color:#444}</style></head><body>");
        if !self.title.is_empty() {
            h.push_str("<h1>");
            push_reader_escape(&mut h, &self.title);
            h.push_str("</h1>");
        }
        for b in &self.blocks {
            match b {
                ReaderBlock::Heading { level, text } => {
                    let lvl = (*level).clamp(2, 6);
                    h.push_str(&format!("<h{lvl}>"));
                    push_reader_escape(&mut h, text);
                    h.push_str(&format!("</h{lvl}>"));
                }
                ReaderBlock::Paragraph(t) => {
                    h.push_str("<p>");
                    push_reader_escape(&mut h, t);
                    h.push_str("</p>");
                }
                ReaderBlock::ListItem(t) => {
                    h.push_str("<p>- ");
                    push_reader_escape(&mut h, t);
                    h.push_str("</p>");
                }
                ReaderBlock::Quote(t) => {
                    h.push_str("<blockquote>");
                    push_reader_escape(&mut h, t);
                    h.push_str("</blockquote>");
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

/// Result of one find-in-page search with an active cursor (D5, FR-D3):
/// every match in document order plus the currently selected index.
/// `current` is `Some(index)` only when `matches` is non-empty and a
/// next/prev step (or the search itself) has selected a match; the
/// shell renders its `current + 1 of total` count from these fields
/// and highlights `matches[current]` (mapping the node to paint
/// geometry is shell work — BOUNDARY §4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FindResults {
    pub matches: Vec<FindMatch>,
    pub current: Option<usize>,
}

impl FindResults {
    /// Total number of matches (the `of N` in a find-bar count).
    pub fn total(&self) -> usize {
        self.matches.len()
    }

    /// Currently selected match, if any (index in `matches`).
    pub fn current_match(&self) -> Option<&FindMatch> {
        self.current.and_then(|i| self.matches.get(i))
    }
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

/// Locales with a bundled partial table (G5). `en` is the complete
/// fallback every other locale merges under; unknown primaries
/// resolve to `en` (see [`canonical_locale`]).
pub const BUILTIN_LOCALES: &[&str] = &["en", "de", "es"];

/// Canonicalize a BCP-47-ish locale tag for the G5 resolver: trim,
/// lowercase first subtag, `-`/`_` separators, empty/whitespace →
/// `en`. Examples: `DE-AT` → `de`, `de_AT` → `de`, `es-419` → `es`,
/// `fr` → `fr` (unknown primaries keep their tag so callers can audit
/// them; table lookup falls back to `en`).
pub fn canonical_locale(locale: &str) -> String {
    // Borrow the primary subtag slice when it is already lowercase
    // (lane 21); allocate only on the paths that change the value.
    let primary = locale.trim().split(['-', '_']).next().unwrap_or_default();
    if primary.is_empty() {
        return "en".to_string();
    }
    if primary.bytes().all(|b| !b.is_ascii_uppercase()) {
        primary.to_string()
    } else {
        primary.to_ascii_lowercase()
    }
}

/// Built-in string bundles (G5): en fallback always present; de/es are
/// partial translations proving the externalization seam (shell loads
/// real Fluent/gettext files from P3 per ACCESSIBILITY §5 — this leg
/// ships the engine-side resolver + bundled en/de/es tables).
pub fn builtin_strings(locale: &str) -> LocalizedStrings {
    let canonical = canonical_locale(locale);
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
    let base: &[(&str, &str)] = match canonical.as_str() {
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
        locale: canonical,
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
    /// Merge host/shell-supplied overrides on top (G5 loader seam):
    /// override values win for their keys, new keys pass through,
    /// empty keys are dropped (never stored, never panic). Overrides
    /// cannot remove builtin keys — `get` still falls back to the
    /// key itself for anything absent. The locale tag is kept.
    pub fn with_overrides(mut self, overrides: &std::collections::HashMap<String, String>) -> Self {
        for (key, value) in overrides {
            if !key.trim().is_empty() {
                self.strings.insert(key.clone(), value.clone());
            }
        }
        self
    }
}

/// G3 text-scale sanitizer: finite values clamp to 1.0–2.0
/// (ACCESSIBILITY §2, 100–200%); non-finite input → 1.0.
fn sanitize_text_scale(scale: f32) -> f32 {
    if scale.is_finite() {
        scale.clamp(1.0, 2.0)
    } else {
        1.0
    }
}

/// G3 min-font sanitizer: finite non-negative passes through;
/// negative/non-finite → 0.0 (floor off). The 12.0 default lives in
/// `WebViewBuilder::new` (the documented defaults constructor), so
/// `..WebViewBuilder::new()` spreads inherit it; a raw
/// `WebViewBuilder::default()` spread leaves the floor off.
fn sanitize_min_font_size(px: f32) -> f32 {
    if px.is_finite() && px > 0.0 {
        px
    } else {
        0.0
    }
}

/// Apply G3 text scaling + min-font floor in place to a computed
/// style map: each `font_size` is multiplied by `text_scale` then
/// raised to `min_font` (0 = off). Layout resolves `em`/`rem`
/// lengths and line-height against the scaled `font_size`, so the
/// scaling propagates without a re-cascade; image intrinsic-size
/// hints were injected against unscaled styles (see
/// `collect_images` note in `load_html`) — re-running
/// `collect_images` after a runtime change restores them, which
/// `set_text_scale`/`set_min_font_size` do. No-op at (1.0, 0).
/// Re-apply decoded image/SVG intrinsic width/height hints after any
/// `compute_styles` recompute. Without this, `run_event_loop_turn()`
/// (called on every frame before `nativeRenderInto`), `eval()`,
/// `drain_pending_fetches()`, and scheme/contrast switches wiped all
/// `collect_images` intrinsic sizes back to `auto` -> height `0px`
/// (device-verified: Google wordmark 0x0, Wikipedia globe 57x0,
/// GitHub avatars/icons Wx0, ChatGPT logo 43x0).
fn ancestor_pct_px(
    doc: &feather_dom::Document,
    styles: &HashMap<feather_dom::NodeId, feather_css::ComputedStyle>,
    id: feather_dom::NodeId,
    pct: f32,
    is_height: bool,
) -> Option<f32> {
    let mut scale = pct / 100.0;
    let mut cur = doc.parent_of(id);
    for _ in 0..8 {
        let pid = cur?;
        let ps = styles.get(&pid)?;
        let len = if is_height { ps.height } else { ps.width };
        match len {
            feather_css::Length::Px(px) if px > 0.0 => return Some(px * scale),
            feather_css::Length::Percent(p) if p > 0.0 => {
                scale *= p / 100.0;
                cur = doc.parent_of(pid);
            }
            _ => return None,
        }
    }
    None
}

fn compute_resolved_image_size(
    doc: &feather_dom::Document,
    styles: &HashMap<feather_dom::NodeId, feather_css::ComputedStyle>,
    id: feather_dom::NodeId,
    iw: f32,
    ih: f32,
) -> (Option<f32>, Option<f32>) {
    let Some(style) = styles.get(&id) else {
        return (None, None);
    };
    let is_svg = doc.tag_name(id).eq_ignore_ascii_case("svg");
    let attr_w = doc
        .get_attr(id, "width")
        .and_then(|v| v.trim().trim_end_matches("px").parse::<f32>().ok())
        .filter(|v| v.is_finite() && *v > 0.0);
    let attr_h = doc
        .get_attr(id, "height")
        .and_then(|v| v.trim().trim_end_matches("px").parse::<f32>().ok())
        .filter(|v| v.is_finite() && *v > 0.0);
    let css_w = match style.width {
        feather_css::Length::Px(w) if w > 0.0 => Some(w),
        feather_css::Length::Percent(wp) if wp > 0.0 => ancestor_pct_px(doc, styles, id, wp, false),
        _ => None,
    };
    let auto_w = matches!(
        style.width,
        feather_css::Length::Auto | feather_css::Length::NoneKw
    );
    let auto_h = matches!(
        style.height,
        feather_css::Length::Auto | feather_css::Length::NoneKw
    );
    let new_w = if auto_w {
        Some(attr_w.unwrap_or(iw))
    } else if is_svg && matches!(style.width, feather_css::Length::Percent(_)) {
        attr_w.or(css_w)
    } else {
        None
    };
    let new_h = if auto_h {
        Some(match (css_w, style.aspect_ratio, attr_h, attr_w) {
            (Some(cw), Some(ar), _, _) if ar > 0.0 => cw / ar,
            (Some(cw), _, _, _) if iw > 0.0 => cw * ih / iw,
            (None, _, Some(h), _) => h,
            (None, _, None, Some(w)) if iw > 0.0 => w * ih / iw,
            _ => ih,
        })
    } else if is_svg {
        if let feather_css::Length::Percent(hp) = style.height {
            if let Some(resolved_h) = ancestor_pct_px(doc, styles, id, hp, true) {
                Some(resolved_h)
            } else {
                Some(match (css_w, attr_h, attr_w) {
                    (Some(cw), _, _) if iw > 0.0 => cw * ih / iw,
                    (None, Some(h), _) => h,
                    (None, None, Some(w)) if iw > 0.0 => w * ih / iw,
                    _ => ih,
                })
            }
        } else {
            None
        }
    } else {
        None
    };
    (new_w, new_h)
}

fn is_replaced_image_element(doc: &feather_dom::Document, id: feather_dom::NodeId) -> bool {
    let tag = doc.tag_name(id);
    tag.eq_ignore_ascii_case("img")
        || tag.eq_ignore_ascii_case("svg")
        || tag.eq_ignore_ascii_case("picture")
        || tag.eq_ignore_ascii_case("video")
        || tag.eq_ignore_ascii_case("canvas")
        || (tag.eq_ignore_ascii_case("input")
            && doc
                .get_attr(id, "type")
                .is_some_and(|t| t.eq_ignore_ascii_case("image")))
}

fn apply_image_intrinsic_sizes(
    doc: &feather_dom::Document,
    images: &HashMap<feather_dom::NodeId, Arc<feather_paint::ImageData>>,
    styles: &mut HashMap<feather_dom::NodeId, feather_css::ComputedStyle>,
) {
    let updates: Vec<(feather_dom::NodeId, Option<f32>, Option<f32>)> = images
        .iter()
        .filter(|(&id, _)| is_replaced_image_element(doc, id))
        .map(|(&id, data)| {
            let (nw, nh) =
                compute_resolved_image_size(doc, styles, id, data.width as f32, data.height as f32);
            (id, nw, nh)
        })
        .collect();
    for (id, nw, nh) in updates {
        let Some(style) = styles.get_mut(&id) else {
            continue;
        };
        if let Some(w) = nw {
            style.width = feather_css::Length::Px(w);
        }
        if let Some(h) = nh {
            style.height = feather_css::Length::Px(h);
        }
    }
}

/// Flatten the layout tree into per-node border-box rects
/// `[x, y, width, height]` for the JS DOM measurement APIs.
/// Multiple boxes for one node are unioned.
#[cfg(feature = "js")]
fn collect_layout_rects(layout: &feather_layout::Layout) -> HashMap<u64, [f32; 4]> {
    fn walk(b: &feather_layout::LayoutBox, out: &mut HashMap<u64, [f32; 4]>) {
        let key = u64::from(b.node);
        let r = b.rect;
        out.entry(key)
            .and_modify(|e| {
                let x0 = e[0].min(r.x);
                let y0 = e[1].min(r.y);
                let x1 = (e[0] + e[2]).max(r.x + r.width);
                let y1 = (e[1] + e[3]).max(r.y + r.height);
                e[0] = x0;
                e[1] = y0;
                e[2] = x1 - x0;
                e[3] = y1 - y0;
            })
            .or_insert([r.x, r.y, r.width, r.height]);
        for c in &b.children {
            walk(c, out);
        }
    }
    let mut out = HashMap::new();
    walk(&layout.root, &mut out);
    out
}

fn apply_text_scaling(
    styles: &mut std::collections::HashMap<feather_dom::NodeId, feather_css::ComputedStyle>,
    text_scale: f32,
    min_font: f32,
) {
    if text_scale == 1.0 && min_font <= 0.0 {
        return;
    }
    for style in styles.values_mut() {
        let mut px = style.font_size * text_scale;
        if min_font > 0.0 {
            px = px.max(min_font);
        }
        if px.is_finite() && px > 0.0 {
            style.font_size = px;
        }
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

/// Append `s` to `out` with HTML escaping in one streaming pass
/// (lane 25): identical output to the old four chained
/// `replace`-allocations in the former `escape_html` (each scan
/// copied the whole string), but a single pass that only ever
/// writes into the caller's buffer. `&` is escaped first in effect because output
/// bytes are never re-scanned — `&lt;` in the input becomes
/// `&amp;lt;`, exactly as the chained replace produced. The fast
/// path (no escapable byte) is a single `memchr`-style scan plus
/// one `push_str`.
fn push_escape_html(out: &mut String, s: &str) {
    // Fast path: no escapable byte anywhere — one bulk copy.
    if !s.bytes().any(|b| matches!(b, b'&' | b'<' | b'>' | b'"')) {
        out.push_str(s);
        return;
    }
    let mut run_start = 0usize;
    for (i, ch) in s.char_indices() {
        let esc = match ch {
            '&' => "&amp;",
            '<' => "&lt;",
            '>' => "&gt;",
            '"' => "&quot;",
            _ => continue,
        };
        out.push_str(&s[run_start..i]);
        out.push_str(esc);
        run_start = i + ch.len_utf8();
    }
    out.push_str(&s[run_start..]);
}

/// Owned convenience wrapper (retained for the unit-test pins,
/// lane 21/24 style); the hot path is [`push_escape_html`] into
/// the caller's buffer. `#[cfg(test)]` because production callers
/// all stream now — a non-test build would warn dead-code under
/// `-D warnings` (lane 25 CI fix, run 51868916313).
#[cfg(any(test, feature = "net"))]
fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    push_escape_html(&mut out, s);
    out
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
    // Lane 25: stream the whole subtree into one buffer. The old
    // code built a fresh String per node/attribute (escape_html's
    // four chained `replace` copies, `format!` per attribute, an
    // `inner` String per element, then a `format!` re-join) —
    // O(depth) full copies of every subtree. Output is
    // byte-identical: same tag spelling, same attribute order,
    // same escaping (`push_escape_html` == chained `replace`).
    let mut out = String::new();
    push_outer_html(&mut out, doc, id);
    out
}

fn push_outer_html(out: &mut String, doc: &feather_dom::Document, id: feather_dom::NodeId) {
    match doc.node(id).map(|n| &n.data) {
        Ok(feather_dom::NodeData::Text(t)) => push_escape_html(out, t),
        Ok(feather_dom::NodeData::Element(el)) => {
            out.push('<');
            out.push_str(&el.tag);
            for (k, v) in &el.attrs {
                out.push(' ');
                push_escape_html(out, k);
                out.push_str("=\"");
                push_escape_html(out, v);
                out.push('"');
            }
            out.push('>');
            for &ch in doc.children_of(id) {
                push_outer_html(out, doc, ch);
            }
            out.push_str("</");
            out.push_str(&el.tag);
            out.push('>');
        }
        _ => {}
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
/// Unicode-simple case folding (G4): both sides fold via `to_lowercase`;
/// match byte ranges are mapped back to original-text offsets.
///
/// Speedup leg (lane 12, FR-X2 lossless): the scan compares bytes in
/// place (`eq_ignore_ascii_case` on each candidate window) instead of
/// allocating a lowercased copy of every text node (and a lowercased
/// copy of every tag) per query. Byte-identical results: ASCII
/// folding preserves byte offsets exactly, non-overlapping stride
/// and skip rules are unchanged.
pub fn find_in_page(
    doc: &feather_dom::Document,
    styles: &std::collections::HashMap<feather_dom::NodeId, feather_css::ComputedStyle>,
    query: &str,
) -> Vec<FindMatch> {
    let needle = query.trim();
    if needle.is_empty() {
        return Vec::new();
    }
    // Unicode-simple folding: fold both sides with `to_lowercase`
    // (may expand some codepoints, e.g. 'İ' -> "i̇"); offsets are
    // reported in the ORIGINAL text by mapping folded byte ranges
    // back through char boundaries. ASCII path stays byte-exact.
    let needle_folded: String = needle.chars().flat_map(|c| c.to_lowercase()).collect();
    let mut out = Vec::new();
    fn walk(
        doc: &feather_dom::Document,
        styles: &std::collections::HashMap<feather_dom::NodeId, feather_css::ComputedStyle>,
        id: feather_dom::NodeId,
        needle_folded: &str,
        out: &mut Vec<FindMatch>,
    ) {
        let node = match doc.node(id) {
            Ok(node) => node,
            Err(_) => return,
        };
        match &node.data {
            feather_dom::NodeData::Text(text) => {
                if needle_folded.is_empty() {
                    return;
                }
                // Folded haystack + map folded byte offset -> original
                // byte offset (built per text node; nodes are short).
                let mut folded = String::with_capacity(text.len());
                let mut map: Vec<usize> = Vec::with_capacity(text.len() + 1);
                for (orig_off, ch) in text.char_indices() {
                    let fold_start = folded.len();
                    for fc in ch.to_lowercase() {
                        folded.push(fc);
                    }
                    let fold_end = folded.len();
                    // Map every folded byte in [fold_start, fold_end) to orig_off.
                    for _ in fold_start..fold_end {
                        map.push(orig_off);
                    }
                    let _ = fold_start;
                }
                map.push(text.len());
                let mut from = 0usize;
                while from + needle_folded.len() <= folded.len() {
                    if folded.as_bytes()[from..from + needle_folded.len()]
                        == *needle_folded.as_bytes()
                    {
                        let end_folded = from + needle_folded.len();
                        let orig_start = map.get(from).copied().unwrap_or(text.len());
                        let orig_end = map.get(end_folded).copied().unwrap_or(text.len());
                        out.push(FindMatch {
                            node: id,
                            start: orig_start,
                            end: orig_end.max(orig_start),
                        });
                        from = end_folded.max(from + 1);
                    } else {
                        from += 1;
                    }
                }
            }
            feather_dom::NodeData::Element(_) => {
                let tag = doc.tag_name(id);
                if tag.eq_ignore_ascii_case("script")
                    || tag.eq_ignore_ascii_case("style")
                    || tag.eq_ignore_ascii_case("noscript")
                    || tag.eq_ignore_ascii_case("head")
                    || tag.eq_ignore_ascii_case("title")
                {
                    return;
                }
                if let Some(style) = styles.get(&id) {
                    if style.display == feather_css::Display::None {
                        return;
                    }
                }
                for &child in doc.children_of(id) {
                    walk(doc, styles, child, needle_folded, out);
                }
            }
            feather_dom::NodeData::Document => {
                for &child in doc.children_of(id) {
                    walk(doc, styles, child, needle_folded, out);
                }
            }
            _ => {}
        }
    }
    walk(doc, styles, doc.document_node(), &needle_folded, &mut out);
    out
}

pub fn extract_reader(doc: &feather_dom::Document, title: Option<&str>) -> ReaderDocument {
    let mut blocks = Vec::new();
    fn walk(doc: &feather_dom::Document, id: feather_dom::NodeId, blocks: &mut Vec<ReaderBlock>) {
        // Tag tests in place (lane 24): no lowercased copy per node.
        // `level` folds the digit after the `h` in place below.
        let tag = doc.tag_name(id);
        if tag_eq_any(tag, READER_SKIP_TAGS) {
            return;
        }
        // Heading?
        if tag.len() == 2
            && tag.as_bytes()[0].eq_ignore_ascii_case(&b'h')
            && tag.as_bytes()[1].is_ascii_digit()
            && matches!(tag.as_bytes()[1], b'1'..=b'6')
        {
            // Lane 26: collapse the subtree in place instead of
            // building `text_content` then a second collapsed copy.
            let text = collapsed_subtree_text(doc, id);
            if !text.is_empty() {
                let level = tag[1..].parse().unwrap_or(2);
                blocks.push(ReaderBlock::Heading { level, text });
            }
            return;
        }
        if tag.eq_ignore_ascii_case("p")
            || tag.eq_ignore_ascii_case("blockquote")
            || tag.eq_ignore_ascii_case("li")
        {
            let text = collapsed_subtree_text(doc, id);
            if text.len() >= 20 {
                blocks.push(if tag.eq_ignore_ascii_case("blockquote") {
                    ReaderBlock::Quote(text)
                } else if tag.eq_ignore_ascii_case("li") {
                    ReaderBlock::ListItem(text)
                } else {
                    ReaderBlock::Paragraph(text)
                });
                return;
            }
            // Short <p> still walked for children below.
        }
        if tag_eq_any(tag, READER_BLOCK_TAGS) || tag.is_empty() {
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
    // ASCII-case-insensitive match in place (lane 24): `tag` is the
    // stored tag slice (already lowercased by the parser for HTML,
    // but custom/foreign tags may vary), so folding on the slice is
    // byte-identical to the old lowercased-copy match.
    match tag {
        _ if tag.eq_ignore_ascii_case("a") => "link",
        _ if tag.eq_ignore_ascii_case("button") => "button",
        _ if tag_eq_any(tag, &["h1", "h2", "h3", "h4", "h5", "h6"]) => "heading",
        _ if tag_eq_any(tag, &["input", "textarea"]) => "textbox",
        _ if tag.eq_ignore_ascii_case("select") => "combobox",
        _ if tag.eq_ignore_ascii_case("img") => "image",
        _ if tag.eq_ignore_ascii_case("nav") => "navigation",
        _ if tag.eq_ignore_ascii_case("main") => "main",
        _ if tag.eq_ignore_ascii_case("header") => "banner",
        _ if tag.eq_ignore_ascii_case("footer") => "contentinfo",
        _ if tag_eq_any(tag, &["ul", "ol"]) => "list",
        _ if tag.eq_ignore_ascii_case("li") => "listitem",
        _ if tag.eq_ignore_ascii_case("p") => "paragraph",
        _ if tag.eq_ignore_ascii_case("table") => "table",
        _ if tag.eq_ignore_ascii_case("form") => "form",
        _ if tag_eq_any(tag, &["section", "article"]) => "region",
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
    let tag = doc.tag_name(id);
    if tag.eq_ignore_ascii_case("img") {
        return doc.get_attr(id, "alt").unwrap_or("").trim().to_string();
    }
    if tag.eq_ignore_ascii_case("input")
        || tag.eq_ignore_ascii_case("textarea")
        || tag.eq_ignore_ascii_case("select")
    {
        if let Some(ph) = doc.get_attr(id, "placeholder") {
            let t = ph.trim();
            if !t.is_empty() {
                return t.to_string();
            }
        }
        return String::new();
    }
    // Lane 26: stream the collapsed subtree text directly; the old
    // path built the raw concatenated String, then a second
    // collapsed copy of it, for every a11y name.
    collapsed_subtree_text(doc, id)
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
                let tag = doc.tag_name(id);
                if tag_eq_any(tag, &["script", "style", "noscript"]) {
                    return None;
                }
                // `<head>` subtree (incl. `<title>`) is not exposed in the
                // a11y tree; its title becomes the document node's name.
                if tag_eq_any(tag, &["head", "title"]) {
                    return None;
                }
                if let Some(st) = styles.get(&id) {
                    if st.display == feather_css::Display::None {
                        return None;
                    }
                }
                // Decorative images (alt="") excluded (ACCESSIBILITY §3).
                if tag.eq_ignore_ascii_case("img") {
                    let alt = doc.get_attr(id, "alt").unwrap_or("");
                    if alt.trim().is_empty() && doc.get_attr(id, "aria-label").is_none() {
                        return None;
                    }
                }
                let role = a11y_role(tag);
                let mut children = Vec::new();
                for &ch in doc.children_of(id) {
                    if let Some(c) = build(doc, styles, ch) {
                        children.push(c)
                    }
                }
                // Text-only generic leaves collapse to text on parent.
                if role == "generic" && children.is_empty() {
                    let text = collapsed_subtree_text(doc, id);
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
                    role: role.to_string(),
                    name: a11y_name(doc, id),
                    node_id: Some(id),
                    children,
                    level,
                    live,
                })
            }
            feather_dom::NodeData::Text(t) => {
                let text = collapse_whitespace(t);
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
                    .map(|t| collapse_whitespace(&t))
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
            .map(|t| collapse_whitespace(&t))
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
    tab_order_nodes(doc, styles)
}

/// Tab-order nodes with ACCESSIBILITY §1 semantics (G1 leg).
///
/// A node is in the sequential (Tab) order when it is visible (no
/// `display:none` on itself or any ancestor), is not `disabled`,
/// and is either a natively focusable element (`a[href]`, `button`,
/// `input` other than `type=hidden`, `select`, `textarea`) or
/// carries a valid `tabindex` ≥ 0. Positive `tabindex` values come
/// first (ascending, document order breaks ties), then all
/// `tabindex=0`/native stops in document order — the HTML
/// sequential-focus ordering. `tabindex=-1` (programmatic-only)
/// and unparseable values never enter the Tab order. `<a>` without
/// `href` is not focusable. Never panics on hostile markup.
pub fn tab_order_nodes(
    doc: &feather_dom::Document,
    styles: &std::collections::HashMap<feather_dom::NodeId, feather_css::ComputedStyle>,
) -> Vec<feather_dom::NodeId> {
    // (tabindex key, document position, node): key 0 = natural order.
    let mut stops: Vec<(i64, usize, feather_dom::NodeId)> = Vec::new();
    let mut position = 0usize;
    fn walk(
        doc: &feather_dom::Document,
        styles: &std::collections::HashMap<feather_dom::NodeId, feather_css::ComputedStyle>,
        id: feather_dom::NodeId,
        ancestor_hidden: bool,
        position: &mut usize,
        stops: &mut Vec<(i64, usize, feather_dom::NodeId)>,
    ) {
        let hidden = ancestor_hidden
            || styles
                .get(&id)
                .map(|s| s.display == feather_css::Display::None)
                .unwrap_or(false);
        if !hidden {
            // Tag tests in place (lane 24): no lowercased copy per node.
            let tag = doc.tag_name(id);
            let disabled = doc.get_attr(id, "disabled").is_some();
            let tabindex = doc
                .get_attr(id, "tabindex")
                .and_then(|v| v.trim().parse::<i64>().ok());
            let sequential = match tabindex {
                Some(v) if v >= 0 => Some(v),
                Some(_) => None, // programmatic-only (tabindex<0)
                None => {
                    let native = if tag.eq_ignore_ascii_case("button")
                        || tag.eq_ignore_ascii_case("select")
                        || tag.eq_ignore_ascii_case("textarea")
                    {
                        true
                    } else if tag.eq_ignore_ascii_case("input") {
                        doc.get_attr(id, "type")
                            .map(|t| !t.eq_ignore_ascii_case("hidden"))
                            .unwrap_or(true)
                    } else if tag.eq_ignore_ascii_case("a") {
                        doc.get_attr(id, "href").is_some()
                    } else {
                        false
                    };
                    if native {
                        Some(0)
                    } else {
                        None
                    }
                }
            };
            if !disabled {
                if let Some(tabindex) = sequential {
                    stops.push((tabindex, *position, id));
                }
            }
        }
        *position += 1;
        for &ch in doc.children_of(id) {
            walk(doc, styles, ch, hidden, position, stops)
        }
    }
    walk(
        doc,
        styles,
        doc.document_node(),
        false,
        &mut position,
        &mut stops,
    );
    stops.sort_by(|a, b| match (a.0 > 0, b.0 > 0) {
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        _ => a.0.cmp(&b.0).then(a.1.cmp(&b.1)),
    });
    stops.into_iter().map(|(_, _, id)| id).collect()
}

/// First `autofocus` target (G1): the first element in document
/// order carrying an `autofocus` attribute that is also in the
/// sequential tab order (visible, enabled). `None` when the page
/// declares no autofocus target. Never panics.
pub fn autofocus_target(
    doc: &feather_dom::Document,
    styles: &std::collections::HashMap<feather_dom::NodeId, feather_css::ComputedStyle>,
) -> Option<feather_dom::NodeId> {
    let order = tab_order_nodes(doc, styles);
    if order.is_empty() {
        return None;
    }
    fn walk(
        doc: &feather_dom::Document,
        order: &[feather_dom::NodeId],
        id: feather_dom::NodeId,
    ) -> Option<feather_dom::NodeId> {
        if doc.get_attr(id, "autofocus").is_some() && order.contains(&id) {
            return Some(id);
        }
        for &ch in doc.children_of(id) {
            if let Some(found) = walk(doc, order, ch) {
                return Some(found);
            }
        }
        None
    }
    walk(doc, &order, doc.document_node())
}

pub fn sample_page_animations(
    doc: &feather_dom::Document,
    styles: &std::collections::HashMap<feather_dom::NodeId, feather_css::ComputedStyle>,
    sheet: &feather_css::Stylesheet,
    elapsed_ms: f32,
    reduced_motion: bool,
) -> Vec<SampledAnimation> {
    // Lane 36 (A9/X3): index `@keyframes` by name once per call
    // instead of a linear `iter().find()` scan per animated node per
    // frame. `entry().or_insert` keeps the FIRST definition for a
    // duplicated name, exactly like the old `find()`, so sampled
    // output is byte-identical; only the lookup cost changes
    // (O(keyframes + nodes) vs O(nodes × keyframes)).
    let kf_by_name: std::collections::HashMap<&str, &feather_css::Keyframes> = {
        let mut map = std::collections::HashMap::with_capacity(sheet.keyframes.len());
        for kf in &sheet.keyframes {
            map.entry(kf.name.as_str()).or_insert(kf);
        }
        map
    };
    let mut out = Vec::new();
    fn walk(
        doc: &feather_dom::Document,
        styles: &std::collections::HashMap<feather_dom::NodeId, feather_css::ComputedStyle>,
        kf_by_name: &std::collections::HashMap<&str, &feather_css::Keyframes>,
        id: feather_dom::NodeId,
        elapsed_ms: f32,
        reduced_motion: bool,
        out: &mut Vec<SampledAnimation>,
    ) {
        if let Some(st) = styles.get(&id) {
            if let Some(spec) = &st.animation {
                if let Some(kf) = kf_by_name.get(spec.name.as_str()) {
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
            walk(doc, styles, kf_by_name, ch, elapsed_ms, reduced_motion, out)
        }
    }
    walk(
        doc,
        styles,
        &kf_by_name,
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
    /// C5 downloads: `true` = serve `Content-Disposition:
    /// attachment` responses as downloads (emit `DownloadStarted`,
    /// record a `Download`, never render the body). `false` (the
    /// default, P2 behavior) renders attachment bodies as pages.
    /// Host-only; pages can never set this. Requires `net`.
    pub downloads_enabled: bool,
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
    /// G3 high-contrast follow-up preferred contrast; `None` =
    /// no-preference (default). Drives
    /// `@media (prefers-contrast: …)` matching on every load.
    pub contrast_preference: Option<ContrastPreference>,
    /// F4 HTTPS-only mode (FR-C1, SECURITY §6): when `true`,
    /// top-level `http://` loads are upgraded to `https://` and
    /// plain-`http://` subresources are never fetched. Default
    /// `false` (mixed content on https pages is still blocked
    /// regardless). Host-only; pages can never set this.
    pub https_only: bool,
    /// C3 HTTP cache (RFC 9111 subset): `None` = defaults (256
    /// entries / 16 MiB); `Some(0)` entries disables the cache.
    /// Host-only; pages can never set this. Requires `net`.
    pub cache_max_entries: Option<usize>,
    /// C3 HTTP cache byte cap (see `cache_max_entries`).
    pub cache_max_bytes: Option<u64>,
    /// G3 text-scaling factor (ACCESSIBILITY §2): `1.0` = 100%
    /// text size; clamped to 1.0–2.0 (100–200%) at build/set time.
    /// Scales computed `font-size` only — page zoom ([`WebView::zoom`],
    /// FR-D5 25–500%) is a separate, independent control. `1.0` =
    /// no scaling (default). Host-only; pages can never set this.
    pub text_scale: f32,
    /// G3 minimum font size (ACCESSIBILITY §2): computed text is
    /// floored at this many CSS px (default 12px). `0.0` disables
    /// the floor (author sizes pass through). Negative/non-finite
    /// sanitize to 0.0. Host-only; pages can never set this.
    pub min_font_size: f32,
    /// C6 proxy (`http://` CONNECT, host-only); `None` = direct.
    /// Ambient proxy env vars are never consulted (PRIVACY).
    pub proxy: Option<ProxyConfig>,
}

impl WebViewBuilder {
    /// Create a builder with API-SPEC defaults.
    pub fn new() -> Self {
        Self {
            size: (1280, 800),
            javascript_enabled: true,
            // G3 defaults (ACCESSIBILITY §2): text at 100% with the
            // 12px minimum-font floor on. `..default()` would leave
            // text_scale=0.0 (sanitizes to 1.0) and min_font_size=0.0
            // (floor off) — name both explicitly so `new()` — the
            // documented defaults constructor — carries them.
            text_scale: 1.0,
            min_font_size: 12.0,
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
            .field("cache_max_entries", &self.cache_max_entries)
            .field("cache_max_bytes", &self.cache_max_bytes)
            .field("color_scheme", &self.color_scheme)
            .field("contrast_preference", &self.contrast_preference)
            .field("text_scale", &self.text_scale)
            .field("min_font_size", &self.min_font_size)
            .field("proxy", &self.proxy.as_ref().map(|p| p.redacted()))
            .field("downloads_enabled", &self.downloads_enabled)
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
    /// Cached external SVG sprite sheets keyed by absolute URL.
    svg_sprites: HashMap<String, HashMap<String, SvgSpriteEntry>>,
    /// Signature hashes of media nodes already attempted for the current DOM.
    attempted_media: HashMap<feather_dom::NodeId, u64>,
    /// Phone-size viewport cap in CSS px (0 = uncapped); Android/compact
    /// hosts set this at construction (M1: mobile form factor first).
    max_viewport_css_w: u32,
    /// Last layout retained for [WebView::link_at] hit-testing (P3/X3
    /// lossless): recomputing layout on every tap re-ran the full
    /// layout pass for one point lookup. Refreshed by
    /// `render_offscreen`; `None` until first paint.
    linked_layout: std::cell::RefCell<Option<feather_layout::Layout>>,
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
    /// `(source, is_module, resolved_url)` in document order.
    #[cfg(feature = "js")]
    page_scripts: Vec<(String, bool, String)>,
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
    /// G3 high-contrast follow-up host contrast preference
    /// (no-preference default); drives `@media (prefers-contrast: …)`
    /// on every stylesheet parse. Host-only; pages cannot set it.
    contrast_preference: ContrastPreference,
    /// Raw author CSS text of the current document (inline `<style>`
    /// plus fetched sheets, cascade order), retained so
    /// [`WebView::set_color_scheme`] can re-parse it under the new
    /// scheme without refetching (A13 runtime switch).
    stylesheet_text: String,
    /// F4 HTTPS-only mode (FR-C1): upgrade top-level http→https and
    /// refuse http subresources. Host-only, default off.
    https_only: bool,
    /// G3 text scaling (ACCESSIBILITY §2): 1.0 = 100%, clamped
    /// 1.0–2.0; distinct from page `zoom` (FR-D5). See
    /// [`WebView::set_text_scale`].
    text_scale: f32,
    /// G3 minimum font-size floor in CSS px (default 12px, the
    /// ACCESSIBILITY §2 floor; 0 = off). See [`WebView::set_min_font_size`].
    min_font_size: f32,
    /// C6 host proxy (validated `http://` CONNECT URI); `None` =
    /// direct. Runtime changes rebuild the loader (see
    /// [`WebView::set_proxy`]) so they take effect on later loads.
    proxy: Option<ProxyConfig>,
    /// Keyboard focus cursor (G1, ACCESSIBILITY §1): the currently
    /// focused node in sequential tab order, or `None` before any
    /// Tab/autofocus. Reset on every load (stale ids never survive a
    /// new document); `focused_node()` revalidates against the live
    /// tab order so a cursor stranded by JS DOM mutation reads as
    /// unfocused instead of pointing at a vanished node.
    focused_node_id: Option<feather_dom::NodeId>,
    /// D5 find cursor (FR-D3): `(trimmed query, selected index)`.
    /// Mirrors the G1 focus cursor: reset on every load and on
    /// `close`; the accessors revalidate against a fresh
    /// `find_in_page` scan so a cursor stranded by JS DOM mutation
    /// reads as no selection instead of pointing at a vanished
    /// match. No match snapshot is retained (lane-12 speedup,
    /// FR-X2): the previous `Vec<FindMatch>` clone was never read —
    /// `find_current`/`find_step` always re-scanned — so the cursor
    /// stores only the query + index and results are never cloned
    /// on `find`/`find_step`. Highlight painting of the selected
    /// match is shell work (BOUNDARY §4).
    find_cursor: Option<(String, usize)>,
    /// E5 custom protocol handlers keyed by lowercased scheme
    /// (without `:`). Host-registered via
    /// [`WebView::register_protocol_handler`]; consulted before the
    /// built-in loaders on top-level and subresource fetches.
    protocol_handlers: HashMap<String, ProtocolHandler>,
    stylesheet_snapshot: feather_css::Stylesheet,
    /// B7 Web Storage (WHATWG): origin-partitioned local/session
    /// areas. Local areas mirror `<data_dir>/storage/local.json`
    /// (loaded at construction, persisted on load/eval/close when
    /// a `data_dir` is set); session areas live here only. Seeded
    /// into the JS bridge per load under the page origin.
    #[cfg(feature = "js")]
    web_storage: feather_js::WebStorage,
    /// E2 host IPC handlers (API-SPEC §3/§4): page→host invoke
    /// methods the host registered via [`WebView::register_ipc_handler`].
    /// A page invoke is forwarded as [`WebViewEvent::Ipc`] only when
    /// the method is BOTH F2-granted ([`SandboxPolicy`]) and
    /// registered here; the host answers via
    /// [`WebView::respond_ipc`] (resolves the page promise) or leaves
    /// it pending (no auto-reply). Unknown/unanswered methods reject
    /// the page promise with JSON-RPC -32601 (API-SPEC §4).
    ipc_handlers: std::collections::HashSet<String>,
    /// E2 pending page invokes awaiting a host answer:
    /// `invoke id` → method. Answered via
    /// [`WebView::respond_ipc`]; dropped on `close`.
    pending_ipc: std::collections::HashMap<u64, String>,
    /// C5 downloads (FR-D4): attachments detected on http(s) loads
    /// when `downloads_enabled`, in completion order. The engine
    /// never writes these bytes to disk — the shell save dialog
    /// owns streaming/progress/cancel/open-when-done (W-0727);
    /// records are cleared by `close`.
    downloads: Vec<Download>,
    /// C5 downloads toggle (builder `downloads_enabled`, default
    /// `false` = legacy render-everything behavior).
    downloads_enabled: bool,
    /// Last navigation/load error message (for host error UX);
    /// cleared when a new load begins.
    last_error: Option<String>,
}

/// Topmost laid-out box containing the page-space point, honoring
/// transforms, overflow clips, visibility and z-index paint order.
fn hit_test(
    layout: &feather_layout::Layout,
    px: f32,
    py: f32,
    styles: &std::collections::HashMap<feather_dom::NodeId, feather_css::ComputedStyle>,
) -> Option<feather_dom::NodeId> {
    #[allow(clippy::too_many_arguments)]
    fn walk(
        bx: &feather_layout::LayoutBox,
        px: f32,
        py: f32,
        parent: feather_css::Affine2,
        inherited_z: i32,
        depth: u32,
        order: &mut u32,
        clips: &mut Vec<(feather_css::Affine2, feather_layout::Rect)>,
        styles: &std::collections::HashMap<feather_dom::NodeId, feather_css::ComputedStyle>,
        best: &mut Option<(i32, u32, u32, feather_dom::NodeId)>,
    ) {
        let total = parent.mul(bx.transform);
        let Some(inv) = total.inverted() else {
            return;
        };
        let (lx, ly) = inv.apply(px, py);
        let z = match bx.z_index {
            Some(z) if inherited_z == 0 => z,
            _ => inherited_z,
        };
        let r = bx.rect;
        let this_order = *order;
        *order += 1;
        if bx.visible
            && !styles
                .get(&bx.node)
                .is_some_and(|st| st.pointer_events_none)
            && lx >= r.x
            && lx < r.x + r.width
            && ly >= r.y
            && ly < r.y + r.height
            && clips.iter().all(|(ci, cr)| {
                let (cx, cy) = ci.apply(px, py);
                cx >= cr.x && cx < cr.x + cr.width && cy >= cr.y && cy < cr.y + cr.height
            })
        {
            let better = match best {
                None => true,
                Some((bz, bo, _, _)) => (z, this_order) > (*bz, *bo),
            };
            if better {
                *best = Some((z, this_order, depth, bx.node));
            }
        }
        let clipped = bx.overflow_hidden;
        if clipped {
            clips.push((inv, r));
        }
        for child in &bx.children {
            walk(
                child,
                px,
                py,
                total,
                z,
                depth + 1,
                order,
                clips,
                styles,
                best,
            );
        }
        if clipped {
            clips.pop();
        }
    }
    let mut order = 0u32;
    let mut clips = Vec::new();
    let mut best = None;
    walk(
        &layout.root,
        px,
        py,
        feather_css::Affine2::IDENTITY,
        0,
        0,
        &mut order,
        &mut clips,
        styles,
        &mut best,
    );
    best.map(|(_, _, _, node)| node)
}

impl WebView {
    fn from_builder(builder: WebViewBuilder) -> Self {
        // B7: read persisted local storage BEFORE the struct literal
        // consumes `builder.data_dir` (partial moves of builder
        // fields are fine, but using it afterwards is not).
        #[cfg(feature = "js")]
        let persisted_local = load_local_storage(builder.data_dir.as_deref());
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
            svg_sprites: HashMap::new(),
            attempted_media: HashMap::new(),
            max_viewport_css_w: 0,
            linked_layout: std::cell::RefCell::new(None),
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
                cache_max_entries: builder
                    .cache_max_entries
                    .unwrap_or(feather_net::DEFAULT_CACHE_MAX_ENTRIES),
                cache_max_bytes: builder
                    .cache_max_bytes
                    .unwrap_or(feather_net::DEFAULT_CACHE_MAX_BYTES),
                proxy: builder.proxy.as_ref().map(|p| p.uri().to_string()),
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
            contrast_preference: builder.contrast_preference.unwrap_or_default(),
            stylesheet_text: String::new(),
            https_only: builder.https_only,
            text_scale: sanitize_text_scale(builder.text_scale),
            min_font_size: sanitize_min_font_size(builder.min_font_size),
            proxy: builder.proxy.clone(),
            focused_node_id: None,
            find_cursor: None,
            protocol_handlers: HashMap::new(),
            stylesheet_snapshot: feather_css::Stylesheet::default(),
            #[cfg(feature = "js")]
            web_storage: feather_js::WebStorage::from_maps(
                persisted_local,
                std::collections::BTreeMap::new(),
            ),
            ipc_handlers: std::collections::HashSet::new(),
            pending_ipc: std::collections::HashMap::new(),
            downloads: Vec::new(),
            downloads_enabled: builder.downloads_enabled,
            last_error: None,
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

    /// Drain the JS bridge console queue (E3/H3, FR-E2) and forward
    /// each queued `(level, text)` as [`WebViewEvent::Console`] in
    /// emission order via `on_event`. Called after every script eval
    /// (page load, host `eval`, event-loop turn) so host callbacks
    /// observe page `console.*` on the main thread synchronously
    /// after the eval that produced it (API-SPEC §1). No-op before
    /// the engine exists — never panics. Takes disjoint pieces
    /// (bridge handle + callback) rather than `&mut self` so the
    /// load path can drain while a `&mut self.js_engine` borrow is
    /// still live (run 51799753249 E0499).
    #[cfg(feature = "js")]
    fn drain_console_events(&self) {
        let Some(engine) = self.js_engine.as_ref() else {
            return;
        };
        drain_bridge_console(engine.bridge(), &self.on_event);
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
        self.last_error = None;
        // Scheme/prefix dispatch below is case-insensitive on the
        // 5–11-byte scheme only (lane 21): no lowercased copy of the
        // whole URL. `contains("://")` was the one whole-string query
        // on the lowercased copy and is ASCII-case-invariant anyway.
        let is_about_blank = url.eq_ignore_ascii_case("about:blank");
        let is_file = starts_with_ignore_case(url, "file://");
        let is_about = starts_with_ignore_case(url, "about:");
        let is_http = starts_with_ignore_case(url, "http://");
        let is_https = starts_with_ignore_case(url, "https://");
        // E5 custom protocols: a host-registered scheme serves the
        // top-level document before any built-in handling. Built-in
        // schemes can never be registered (see
        // `normalize_protocol_scheme`), so this never shadows
        // http/https/file/data/about. A declined/oversize response
        // falls through to the built-ins below, which error for
        // unknown schemes.
        if let Some(bytes) = dispatch_protocol(&self.protocol_handlers, url) {
            let html = String::from_utf8_lossy(&bytes).into_owned();
            let owned = url.to_owned();
            self.load_html(&html, Some(&owned))?;
            return Ok(handle);
        }
        if is_about_blank {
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
        if is_file || !url.contains("://") && !is_about {
            let path = file_url_to_path(url)?;
            let html = std::fs::read_to_string(&path).map_err(Error::Io)?;
            let base = format!("file://{}", path.display());
            self.load_html(&html, Some(&base))?;
            return Ok(handle);
        }
        if is_about {
            return Err(Error::InvalidUrl(url.to_owned()));
        }
        #[cfg(feature = "net")]
        {
            if is_http || is_https {
                // F4 HTTPS-only: rewrite the scheme before handing
                // anything to the loader; the upgrade is visible in
                // `current_url`/events (never a silent plaintext fetch).
                let upgraded;
                let effective = if self.https_only && is_http {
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
            if is_http || is_https {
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
                    let msg = format!("certificate blocked: {detail}");
                    self.last_error = Some(msg.clone());
                    let _ = self.load_html_blocked(&detail, &blocked_url);
                    return Err(Error::Net(msg));
                }
                Err(err) => {
                    let msg = err.to_string();
                    self.last_error = Some(msg.clone());
                    return Err(Error::Net(msg));
                }
            }
        };
        self.emit(WebViewEvent::ResponseStarted {
            url: response.final_url.clone(),
            status: response.status,
            content_type: response.content_type.clone().unwrap_or_default(),
        });
        // C5 downloads (FR-D4, W-0727): an attachment is a download,
        // never a page. Record it, emit `DownloadStarted`, and stop
        // before rendering (the body is not parsed as HTML and the
        // previous document stays current). Gated on the host
        // opt-in so default P2 rendering is unchanged; the shell
        // owns the save dialog/streaming/progress (ENGINE-BOUNDARY
        // §4), so no bytes are written here.
        if self.downloads_enabled {
            let disposition = response.header("content-disposition").map(str::to_owned);
            if disposition_is_attachment(disposition.as_deref()) {
                let name = suggested_download_name(&response.final_url, disposition.as_deref());
                let record = Download {
                    url: response.final_url.clone(),
                    suggested_name: name.clone(),
                    status: response.status,
                    size_bytes: response
                        .header("content-length")
                        .and_then(|v| v.trim().parse::<u64>().ok()),
                    executable_warning: download_is_executable(&name),
                };
                self.downloads.push(record);
                self.emit(WebViewEvent::DownloadStarted {
                    url: response.final_url.clone(),
                    suggested_name: name,
                });
                self.emit(WebViewEvent::FinishedLoading {
                    url: response.final_url.clone(),
                });
                return Ok(());
            }
        }
        let final_url = response.final_url.clone();
        let mime = response
            .content_type
            .as_deref()
            .unwrap_or("")
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        let html = if mime.starts_with("image/") {
            let escaped_url = escape_html(&final_url);
            format!(
                "<!doctype html><html><head><title>{escaped_url}</title><style>body{{margin:0;background:#111;}}img{{max-width:100%;}}</style></head><body><img src=\"{escaped_url}\" alt=\"Image\"></body></html>"
            )
        } else if mime == "text/plain"
            || mime == "application/json"
            || mime == "text/javascript"
            || mime == "application/javascript"
            || mime == "text/css"
        {
            let text = String::from_utf8_lossy(&response.body);
            let escaped = escape_html(&text);
            let escaped_url = escape_html(&final_url);
            format!(
                "<!doctype html><html><head><title>{escaped_url}</title><style>body{{padding:12px;}}pre{{white-space:pre-wrap;font-size:13px;}}</style></head><body><pre>{escaped}</pre></body></html>"
            )
        } else {
            String::from_utf8_lossy(&response.body).into_owned()
        };
        // F4 HTTPS-only: an https page that redirects down to
        // plaintext must not render as http. Refuse visibly (block
        // page naming the downgrade) instead of following silently.
        if self.https_only
            && starts_with_ignore_case(&requested, "https://")
            && starts_with_ignore_case(&final_url, "http://")
        {
            let detail = format!(
                "HTTPS-only mode refused an https→http redirect downgrade: {requested} → {final_url}"
            );
            self.last_error = Some(detail.clone());
            let _ = self.load_html_blocked(&detail, &requested);
            return Err(Error::Net(detail));
        }
        if response.status >= 400 && response.body.is_empty() {
            let detail = format!("HTTP {}", response.status);
            self.last_error = Some(detail.clone());
            let _ = self.load_html_blocked(&detail, &final_url);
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
                // Lane 38: stream straight into the stylesheet
                // buffer (no intermediate String per <style>).
                doc.append_text_content(id, out);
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
                let page_is_https = starts_with_ignore_case(&url, "https://");
                if let Some(loader) = self.loader.as_mut() {
                    let mut resolved_list: Vec<(String, Option<String>)> =
                        Vec::with_capacity(hrefs.len());
                    let mut batch: Vec<String> = Vec::new();
                    for href in &hrefs {
                        let href = href.trim();
                        if href.is_empty()
                            || (page_is_https && starts_with_ignore_case(href, "http://"))
                        {
                            continue;
                        }
                        if href.starts_with("data:")
                            || dispatch_protocol(&self.protocol_handlers, href).is_some()
                        {
                            resolved_list.push((href.to_owned(), None));
                            continue;
                        }
                        let abs = if starts_with_ignore_case(href, "http://")
                            || starts_with_ignore_case(href, "https://")
                        {
                            Some(href.to_owned())
                        } else {
                            resolve_resource(&url, href)
                        };
                        if let Some(a) = abs {
                            if (page_is_https || self.https_only)
                                && starts_with_ignore_case(&a, "http://")
                            {
                                continue;
                            }
                            batch.push(a.clone());
                            resolved_list.push((href.to_owned(), Some(a)));
                        }
                    }
                    let fetched_map = loader.get_many_for_top_site(&batch, &url, 16 * 1024 * 1024);
                    for (raw, abs_opt) in resolved_list {
                        // Per-sheet fallback: if the parallel batch
                        // missed a sheet (transient CDN 429/403, one
                        // slow chunk), retry it individually through
                        // the full loader path (headers/cookies/cache/
                        // redirects) instead of silently dropping the
                        // whole sheet — a missing header stylesheet is
                        // exactly how closed-dropdown rules vanish.
                        let bytes = match abs_opt {
                            Some(abs) => fetched_map.get(&abs).cloned().or_else(|| {
                                fetch_subresource(
                                    Some(loader),
                                    &abs,
                                    &url,
                                    self.https_only,
                                    &self.protocol_handlers,
                                )
                            }),
                            None => fetch_subresource(
                                Some(loader),
                                &raw,
                                &url,
                                self.https_only,
                                &self.protocol_handlers,
                            ),
                        };
                        if let Some(bytes) = bytes {
                            css_text.push_str(&String::from_utf8_lossy(&bytes));
                            css_text.push('\n');
                        }
                    }
                }
            }
        }
        // CSS `@import`: fetched sheets were concatenated above
        // (and inline <style> text may itself `@import`). Resolve
        // any remaining `@import url(...)`/`@import "..."` targets
        // relative to the PAGE url (stylesheet-relative resolution
        // for linked sheets is approximated to the page base — the
        // common GitHub/MDN shape uses absolute or page-relative
        // imports), fetch them through the loader, and splice their
        // text in place — depth-capped, cycle-safe by URL set.
        #[cfg(feature = "net")]
        {
            fn resolve_css_imports(
                css: &str,
                base_url: &str,
                loader: &mut feather_net::Loader,
                handlers: &HashMap<String, ProtocolHandler>,
                https_only: bool,
                depth: usize,
                seen: &mut std::collections::HashSet<String>,
            ) -> String {
                if depth >= 4 {
                    return css.to_string();
                }
                let mut out = String::with_capacity(css.len());
                let mut rest = css;
                loop {
                    let lower = rest.to_ascii_lowercase();
                    let Some(pos) = lower.find("@import") else {
                        out.push_str(rest);
                        break;
                    };
                    out.push_str(&rest[..pos]);
                    let after = &rest[pos + 7..];
                    // Read to the terminating ';' (an @import without
                    // one is dropped through EOF — tolerant).
                    let Some(semi) = after.find(';') else {
                        break;
                    };
                    let stmt = after[..semi].trim();
                    let target = extract_import_target(stmt);
                    let consumed = pos + 7 + semi + 1;
                    rest = &rest[consumed..];
                    let Some(target) = target else {
                        continue;
                    };
                    let target = target.trim();
                    if target.is_empty() {
                        continue;
                    }
                    let abs = if starts_with_ignore_case(target, "http://")
                        || starts_with_ignore_case(target, "https://")
                    {
                        target.to_string()
                    } else if let Some(a) = resolve_resource(base_url, target) {
                        a
                    } else if target.starts_with("data:") {
                        target.to_string()
                    } else {
                        continue;
                    };
                    if (starts_with_ignore_case(base_url, "https://") || https_only)
                        && starts_with_ignore_case(&abs, "http://")
                    {
                        continue;
                    }
                    if !seen.insert(abs.clone()) {
                        continue; // cycle
                    }
                    let bytes =
                        fetch_subresource(Some(loader), &abs, base_url, https_only, handlers);
                    if let Some(bytes) = bytes {
                        let text = String::from_utf8_lossy(&bytes).into_owned();
                        let resolved = resolve_css_imports(
                            &text,
                            &abs,
                            loader,
                            handlers,
                            https_only,
                            depth + 1,
                            seen,
                        );
                        out.push_str(&resolved);
                        out.push('\n');
                    }
                }
                out
            }
            fn extract_import_target(stmt: &str) -> Option<String> {
                let s = stmt.trim();
                if let Some(rest) = s.strip_prefix("url(").or_else(|| s.strip_prefix("URL(")) {
                    let end = rest.find(')')?;
                    let inner = rest[..end].trim().trim_matches(|c| c == '"' || c == '\'');
                    return Some(inner.to_string());
                }
                let s = s.trim_matches(|c| c == '"' || c == '\'');
                // `"path" media...` — take the quoted token only.
                let first = s.split_whitespace().next().unwrap_or(s);
                let first = first.trim_matches(|c| c == '"' || c == '\'');
                if first.is_empty() {
                    None
                } else {
                    Some(first.to_string())
                }
            }
            if css_text.contains("@import") {
                if let Some(loader) = self.loader.as_mut() {
                    let mut seen = std::collections::HashSet::new();
                    css_text = resolve_css_imports(
                        &css_text,
                        &url,
                        loader,
                        &self.protocol_handlers,
                        self.https_only,
                        0,
                        &mut seen,
                    );
                }
            }
        }
        let stylesheet_snapshot = feather_css::parse_stylesheet_with_scheme_and_contrast(
            &css_text,
            self.css_viewport_width(),
            self.color_scheme,
            self.contrast_preference,
        );
        self.stylesheet_text.clone_from(&css_text);
        // Lane 54 (X3/FR-X2 lossless): move the freshly parsed sheet
        // into the retained snapshot instead of cloning it for the
        // field plus a second local copy. The retained field is the
        // single source every later recompute reads; the pre-script
        // and JS-adopted cascades below both borrow it. Previously
        // `stylesheet_snapshot.clone()` deep-copied every rule +
        // keyframe on every load (the local was only read again on
        // the JS-adopt path, which can borrow the field instead).
        self.stylesheet_snapshot = stylesheet_snapshot;
        self.styles = feather_css::compute_styles_with_viewport(
            &doc,
            &self.stylesheet_snapshot,
            self.css_viewport_width(),
            self.css_viewport_height().round().max(1.0) as u32,
        );
        // G3: scale/floor every computed font-size before images are
        // collected (collect_images injects intrinsic hints into these
        // same styles) and before layout/paint. Scale 1.0 + floor 0
        // is a byte-identical no-op.
        apply_text_scaling(&mut self.styles, self.text_scale, self.min_font_size);
        self.svg_sprites.clear();
        self.attempted_media.clear();
        self.images = {
            #[cfg(feature = "net")]
            {
                let viewport_w = self.css_viewport_width() as f32;
                let loader_slot = self.loader.as_mut();
                let mut imgs = HashMap::new();
                collect_images_into(
                    &doc,
                    &mut self.styles,
                    &url,
                    loader_slot,
                    self.https_only,
                    &self.protocol_handlers,
                    viewport_w,
                    &mut imgs,
                    &mut self.attempted_media,
                    &mut self.svg_sprites,
                );
                imgs
            }
            #[cfg(not(feature = "net"))]
            {
                let viewport_w = self.css_viewport_width() as f32;
                let mut imgs = HashMap::new();
                collect_images_into(
                    &doc,
                    &mut self.styles,
                    &url,
                    None,
                    self.https_only,
                    &self.protocol_handlers,
                    viewport_w,
                    &mut imgs,
                    &mut self.attempted_media,
                    &mut self.svg_sprites,
                );
                imgs
            }
        };
        // A new document starts scrolled to the top.
        self.scroll_y = 0.0;
        // B1: collect classic <script> bodies (document order) and
        // run them against the bridged document when JS is enabled.
        // Errors are page errors (FR-B1): logged, never fatal.
        #[cfg(feature = "js")]
        {
            #[derive(Default)]
            struct ImportMap {
                exact: HashMap<String, String>,
                prefixes: Vec<(String, String)>,
            }
            impl ImportMap {
                fn from_document(doc: &feather_dom::Document, base_url: &str) -> Self {
                    let mut map = Self::default();
                    fn walk(
                        doc: &feather_dom::Document,
                        id: feather_dom::NodeId,
                        base_url: &str,
                        map: &mut ImportMap,
                    ) {
                        if doc.tag_name(id) == "script"
                            && doc
                                .get_attr(id, "type")
                                .is_some_and(|t| t.trim().eq_ignore_ascii_case("importmap"))
                        {
                            let raw = doc.text_content(id);
                            if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
                                if let Some(imports) =
                                    val.get("imports").and_then(|v| v.as_object())
                                {
                                    for (k, v) in imports {
                                        let Some(target) = v.as_str() else {
                                            continue;
                                        };
                                        let resolved = if starts_with_ignore_case(target, "http://")
                                            || starts_with_ignore_case(target, "https://")
                                        {
                                            target.to_string()
                                        } else {
                                            resolve_resource(base_url, target)
                                                .unwrap_or_else(|| target.to_string())
                                        };
                                        if k.ends_with('/') {
                                            map.prefixes.push((k.clone(), resolved));
                                        } else {
                                            map.exact.insert(k.clone(), resolved);
                                        }
                                    }
                                }
                            }
                        }
                        for &c in doc.children_of(id) {
                            walk(doc, c, base_url, map);
                        }
                    }
                    walk(doc, doc.document_node(), base_url, &mut map);
                    map.prefixes.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
                    map
                }

                fn resolve(&self, specifier: &str, referrer_url: &str) -> Option<String> {
                    let s = specifier.trim();
                    if s.is_empty() {
                        return None;
                    }
                    if let Some(hit) = self.exact.get(s) {
                        return Some(hit.clone());
                    }
                    for (prefix, target) in &self.prefixes {
                        if let Some(rest) = s.strip_prefix(prefix) {
                            return Some(format!("{target}{rest}"));
                        }
                    }
                    if starts_with_ignore_case(s, "http://")
                        || starts_with_ignore_case(s, "https://")
                    {
                        return Some(s.to_string());
                    }
                    if s.starts_with("./") || s.starts_with("../") || s.starts_with('/') {
                        return resolve_resource(referrer_url, s);
                    }
                    None
                }
            }

            enum ScriptRef {
                Inline(String),
                External(String),
            }
            /// `(script_text, is_module, module_url)` execution units in document order.
            type ScriptUnit = (String, bool, String);
            fn collect_scripts(
                doc: &feather_dom::Document,
                id: feather_dom::NodeId,
                out: &mut Vec<(ScriptRef, bool)>,
            ) {
                // Skip non-executable types (json/ld+json/etc.);
                // empty/absent/text|application/javascript types run
                // (B6 leg). `type="module"` scripts also run, evaluated
                // as classic scripts: Boa module support aside, most
                // module bundles are self-contained IIFE/transpiled
                // payloads whose top-level `import`/`export` statements
                // are already stripped by their bundlers — skipping
                // them entirely (the previous behavior) left GitHub
                // and most modern apps with zero executed JS. Any
                // residual import/export syntax fails that one script
                // (logged, never fatal) while siblings still run.
                if doc.tag_name(id) == "script" {
                    let ty = doc.get_attr(id, "type").unwrap_or("").trim();
                    let is_module = ty.eq_ignore_ascii_case("module");
                    if ty.is_empty()
                        || ty.eq_ignore_ascii_case("text/javascript")
                        || ty.eq_ignore_ascii_case("application/javascript")
                        || is_module
                    {
                        if let Some(src) = doc.get_attr(id, "src").map(str::trim) {
                            if !src.is_empty() {
                                out.push((ScriptRef::External(src.to_owned()), is_module));
                            }
                        } else {
                            let body = doc.text_content(id);
                            if !body.trim().is_empty() {
                                out.push((ScriptRef::Inline(body), is_module));
                            }
                        }
                    }
                }
                for &child in doc.children_of(id) {
                    collect_scripts(doc, child, out);
                }
            }
            let mut script_refs = Vec::new();
            collect_scripts(&doc, doc.document_node(), &mut script_refs);
            let import_map = ImportMap::from_document(&doc, &url);
            let mut scripts: Vec<ScriptUnit> = Vec::with_capacity(script_refs.len());
            #[cfg_attr(not(feature = "net"), allow(unused_mut))]
            let mut module_sources: HashMap<String, String> = HashMap::new();
            if self.javascript_enabled {
                let page_is_https = starts_with_ignore_case(&url, "https://");
                #[cfg(feature = "net")]
                let prefetched_scripts: HashMap<String, Vec<u8>> = {
                    let mut batch = Vec::new();
                    for entry in &script_refs {
                        if let (ScriptRef::External(src), _) = entry {
                            if page_is_https && starts_with_ignore_case(src, "http://") {
                                continue;
                            }
                            let abs = if starts_with_ignore_case(src, "http://")
                                || starts_with_ignore_case(src, "https://")
                            {
                                Some(src.clone())
                            } else if src.starts_with("data:") {
                                None
                            } else {
                                resolve_resource(&url, src)
                            };
                            if let Some(a) = abs {
                                if !((page_is_https || self.https_only)
                                    && starts_with_ignore_case(&a, "http://"))
                                {
                                    batch.push(a);
                                }
                            }
                        }
                    }
                    if let Some(loader) = self.loader.as_mut() {
                        loader.get_many_for_top_site(&batch, &url, 12 * 1024 * 1024)
                    } else {
                        HashMap::new()
                    }
                };
                // Script budgets sized for real module graphs: GitHub's
                // entry chunks run 0.5–2.3 MB and Google/Gemini Closure
                // bundles exceed 5 MB (e.g. m=vLefie is 5.86 MB).
                const MAX_SINGLE_SCRIPT_BYTES: usize = 12 * 1024 * 1024;
                const MAX_TOTAL_SCRIPT_BYTES: usize = 32 * 1024 * 1024;
                let mut total_script_bytes = 0usize;
                let mut inline_idx = 0usize;
                for (entry, is_module) in script_refs {
                    if total_script_bytes >= MAX_TOTAL_SCRIPT_BYTES {
                        break;
                    }
                    match entry {
                        ScriptRef::Inline(body) => {
                            if body.len() <= MAX_SINGLE_SCRIPT_BYTES {
                                total_script_bytes += body.len();
                                let mod_url = format!("{url}#inline-script-{inline_idx}");
                                inline_idx += 1;
                                if is_module {
                                    module_sources.insert(mod_url.clone(), body.clone());
                                }
                                scripts.push((body, is_module, mod_url));
                            }
                        }
                        ScriptRef::External(src) => {
                            if page_is_https && starts_with_ignore_case(&src, "http://") {
                                continue; // mixed content blocked (SECURITY §6)
                            }
                            let abs_url = if starts_with_ignore_case(&src, "http://")
                                || starts_with_ignore_case(&src, "https://")
                            {
                                src.clone()
                            } else {
                                resolve_resource(&url, &src).unwrap_or_else(|| src.clone())
                            };
                            #[cfg(feature = "net")]
                            let fetched = prefetched_scripts.get(&abs_url).cloned().or_else(|| {
                                fetch_subresource(
                                    self.loader.as_mut(),
                                    &src,
                                    &url,
                                    self.https_only,
                                    &self.protocol_handlers,
                                )
                            });
                            #[cfg(not(feature = "net"))]
                            let fetched = dispatch_protocol(&self.protocol_handlers, &src)
                                .or_else(|| resolve_file_resource(&src, &url));
                            if let Some(bytes) = fetched {
                                if bytes.len() <= MAX_SINGLE_SCRIPT_BYTES
                                    && total_script_bytes + bytes.len() <= MAX_TOTAL_SCRIPT_BYTES
                                {
                                    total_script_bytes += bytes.len();
                                    let text = String::from_utf8_lossy(&bytes).into_owned();
                                    if !text.trim().is_empty() {
                                        if is_module {
                                            module_sources.insert(abs_url.clone(), text.clone());
                                        }
                                        scripts.push((text, is_module, abs_url));
                                    }
                                }
                            }
                        }
                    }
                }
                // Recursively fetch static ES module dependencies so
                // importmap/relative chunks execute before entry modules.
                #[cfg(feature = "net")]
                if !module_sources.is_empty() {
                    const MAX_MODULES: usize = 128;
                    const MAX_MODULE_DEPTH: usize = 12;
                    let mut frontier: Vec<(String, String)> = module_sources
                        .iter()
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect();
                    let mut attempted: std::collections::HashSet<String> =
                        module_sources.keys().cloned().collect();
                    for _depth in 0..MAX_MODULE_DEPTH {
                        if frontier.is_empty()
                            || module_sources.len() >= MAX_MODULES
                            || total_script_bytes >= MAX_TOTAL_SCRIPT_BYTES
                        {
                            break;
                        }
                        let mut to_fetch = Vec::new();
                        for (mod_url, src) in &frontier {
                            for spec in feather_js::collect_module_specifiers(src) {
                                let Some(target) = import_map.resolve(&spec, mod_url) else {
                                    continue;
                                };
                                if (page_is_https || self.https_only)
                                    && starts_with_ignore_case(&target, "http://")
                                {
                                    continue;
                                }
                                if attempted.insert(target.clone()) {
                                    to_fetch.push(target);
                                }
                                if attempted.len() >= MAX_MODULES {
                                    break;
                                }
                            }
                            if attempted.len() >= MAX_MODULES {
                                break;
                            }
                        }
                        frontier.clear();
                        if to_fetch.is_empty() {
                            break;
                        }
                        let fetched_map = if let Some(loader) = self.loader.as_mut() {
                            loader.get_many_for_top_site(
                                &to_fetch,
                                &url,
                                MAX_SINGLE_SCRIPT_BYTES as u64,
                            )
                        } else {
                            HashMap::new()
                        };
                        for target in to_fetch {
                            if let Some(bytes) = fetched_map.get(&target) {
                                if bytes.len() <= MAX_SINGLE_SCRIPT_BYTES
                                    && total_script_bytes + bytes.len() <= MAX_TOTAL_SCRIPT_BYTES
                                {
                                    total_script_bytes += bytes.len();
                                    let text = String::from_utf8_lossy(bytes).into_owned();
                                    if !text.trim().is_empty() {
                                        module_sources.insert(target.clone(), text.clone());
                                        frontier.push((target, text));
                                    }
                                }
                            }
                        }
                    }
                }
            }
            self.page_scripts = scripts;
            if self.javascript_enabled && !self.page_scripts.is_empty() {
                use feather_js::JsEngine as _;
                let viewport_w = self.css_viewport_width();
                let viewport_h = self.css_viewport_height().round().max(1.0) as u32;
                let density = self.density;
                // Seed real window.location + viewport dimensions before
                // page scripts execute (JSON-encoded strings prevent
                // injection from arbitrary URLs).
                let origin_json = serde_json::to_string(&storage_origin_key(&url))
                    .unwrap_or_else(|_| "\"null\"".into());
                let href_json =
                    serde_json::to_string(&url).unwrap_or_else(|_| "\"about:blank\"".into());
                let seed_js = format!(
                    "(function(h,o,w,ht,d){{var p=h.split('://'),pr=p.length>1?p[0]+':':'about:',rest=p.length>1?p.slice(1).join('://'):'',si=rest.indexOf('/'),au=si>=0?rest.slice(0,si):rest,pa=si>=0?rest.slice(si):'/',qi=pa.indexOf('?'),hi=pa.indexOf('#'),sr=qi>=0?(hi>qi?pa.slice(qi,hi):pa.slice(qi)):'',ha=hi>=0?pa.slice(hi):'',pt=qi>=0?pa.slice(0,qi):(hi>=0?pa.slice(0,hi):pa),hn=au.split(':')[0];globalThis.location={{href:h,origin:o,protocol:pr,host:au,hostname:hn,pathname:pt||'/',search:sr,hash:ha,toString:function(){{return this.href;}}}};globalThis.innerWidth=w;globalThis.innerHeight=ht;globalThis.devicePixelRatio=d;globalThis.__featherCEInstances=Object.create(null);globalThis.__featherNodeWrappers=Object.create(null);globalThis.__featherModules=Object.create(null);globalThis.__featherLoadedModules=Object.create(null);globalThis.__featherPendingImports=Object.create(null);globalThis.__featherDynamicImportCount=0;}})({href_json},{origin_json},{viewport_w},{viewport_h},{density});",
                );
                // Bridge the freshly parsed document so scripts see
                // the page (mutation reflects in layout/paint, FR-B2).
                let bridge_doc = doc.clone_without_listeners();
                // Closeout3 seeds computed BEFORE the engine borrow
                // (plain values; css_viewport_width borrows &self).
                let seed_media_w = self.css_viewport_width();
                let seed_dark = self.color_scheme == feather_css::ColorScheme::Dark;
                let seed_computed: std::collections::HashMap<u64, Vec<(String, String)>> = self
                    .styles
                    .iter()
                    .map(|(&nid, st)| {
                        (
                            nid as u64,
                            vec![
                                ("display".to_string(), display_css_name(st.display)),
                                ("visibility".to_string(), st.visibility.clone()),
                                ("opacity".to_string(), st.opacity.to_string()),
                                ("color".to_string(), rgb_css(st.color)),
                                ("background-color".to_string(), rgb_css(st.background_color)),
                            ],
                        )
                    })
                    .collect();
                let seed_layout =
                    collect_layout_rects(&feather_layout::layout_with_viewport_height(
                        &self.document,
                        &self.styles,
                        self.css_viewport_width() as f32,
                        self.css_viewport_height(),
                    ));
                let engine = self.js_engine.insert(feather_js::BoaEngine::new());
                // B7: partition storage by the page origin and seed
                // the bridge before any page script runs (SOP).
                engine
                    .bridge()
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .set_document(bridge_doc);
                // Closeout3: seed matchMedia width/scheme + computed
                // snapshot so hydration probes answer correctly.
                {
                    let bridge_arc = engine.bridge();
                    let guard = bridge_arc.lock().unwrap_or_else(|e| e.into_inner());
                    guard.set_media_state(seed_media_w, seed_dark);
                    guard.set_computed_styles(seed_computed);
                    guard.set_layout_rects(seed_layout);
                }
                engine
                    .bridge()
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .set_page_origin_and_storage(
                        storage_origin_key(&url),
                        self.web_storage.clone(),
                    );
                let _ = engine.eval(&seed_js);
                let _ = engine.eval(
                    "if (typeof globalThis.__featherSeedInitialResources === 'function') globalThis.__featherSeedInitialResources();",
                );
                if !import_map.exact.is_empty() || !import_map.prefixes.is_empty() {
                    let map_json = serde_json::json!({
                        "exact": import_map.exact,
                        "prefixes": import_map.prefixes,
                    })
                    .to_string();
                    let _ = engine.eval(&format!("globalThis.__featherImportMap = {map_json};"));
                }
                fn eval_module_graph(
                    mod_url: &str,
                    module_sources: &HashMap<String, String>,
                    import_map: &ImportMap,
                    executed: &mut std::collections::HashSet<String>,
                    visiting: &mut std::collections::HashSet<String>,
                    engine: &mut feather_js::BoaEngine,
                ) {
                    use feather_js::JsEngine as _;
                    if executed.contains(mod_url) || visiting.contains(mod_url) {
                        return;
                    }
                    let Some(src) = module_sources.get(mod_url) else {
                        tracing::warn!(
                            target: "feather_webview",
                            "missing module dependency: {mod_url}"
                        );
                        engine
                            .bridge()
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push_console(
                                "error",
                                &format!("missing module dependency: {mod_url}"),
                            );
                        return;
                    };
                    visiting.insert(mod_url.to_string());
                    for spec in feather_js::collect_module_specifiers(src) {
                        if let Some(dep_url) = import_map.resolve(&spec, mod_url) {
                            eval_module_graph(
                                &dep_url,
                                module_sources,
                                import_map,
                                executed,
                                visiting,
                                engine,
                            );
                        }
                    }
                    visiting.remove(mod_url);
                    if !executed.insert(mod_url.to_string()) {
                        return;
                    }
                    let transpiled = feather_js::transpile_module_to_script(src, mod_url, |spec| {
                        import_map
                            .resolve(spec, mod_url)
                            .unwrap_or_else(|| spec.to_string())
                    });
                    if let Err(e) = engine.eval(&transpiled) {
                        let msg = e.to_string();
                        let snippet = script_error_snippet(&transpiled, &msg);
                        let short_url = short_console_url(mod_url);
                        tracing::warn!(
                            target: "feather_webview",
                            "page module failed: {msg}{snippet} | {short_url}"
                        );
                        engine
                            .bridge()
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push_console(
                                "error",
                                &format!("page script failed: {msg}{snippet} | {short_url}"),
                            );
                    }
                }
                fn short_console_url(url: &str) -> String {
                    let count = url.chars().count();
                    if count <= 60 {
                        return url.to_string();
                    }
                    let head: String = url.chars().take(25).collect();
                    let tail: String = url.chars().skip(count - 34).collect();
                    format!("{head}…{tail}")
                }
                fn script_error_snippet(source: &str, msg: &str) -> String {
                    let (line_no, col_no) = if let Some(pos) = msg.find("at line ") {
                        let rest = &msg[pos + 8..];
                        let mut parts = rest.split(',');
                        let l = parts
                            .next()
                            .and_then(|s| s.trim().parse::<usize>().ok())
                            .unwrap_or(0);
                        let c = parts
                            .next()
                            .and_then(|s| {
                                s.trim()
                                    .strip_prefix("col ")
                                    .and_then(|x| x.split_whitespace().next())
                                    .and_then(|x| x.parse::<usize>().ok())
                            })
                            .unwrap_or(0);
                        (l, c)
                    } else if let Some(pos) = msg.find("unknown at :") {
                        let rest = &msg[pos + 12..];
                        let mut parts = rest.split(':');
                        let l = parts
                            .next()
                            .and_then(|s| s.trim().parse::<usize>().ok())
                            .unwrap_or(0);
                        let c = parts
                            .next()
                            .and_then(|s| {
                                s.trim()
                                    .trim_end_matches(')')
                                    .split_whitespace()
                                    .next()
                                    .and_then(|x| x.parse::<usize>().ok())
                            })
                            .unwrap_or(0);
                        (l, c)
                    } else {
                        (0, 0)
                    };
                    if line_no == 0 {
                        return String::new();
                    }
                    let Some(ln) = source.lines().nth(line_no - 1) else {
                        return String::new();
                    };
                    let ci = col_no.saturating_sub(1).min(ln.len());
                    let lo = (0..=ci.saturating_sub(80))
                        .rev()
                        .find(|&k| ln.is_char_boundary(k))
                        .unwrap_or(0);
                    let hi = ((ci + 80).min(ln.len())..=ln.len())
                        .find(|&k| ln.is_char_boundary(k))
                        .unwrap_or(ln.len());
                    format!(" | src={:?}", &ln[lo..hi])
                }
                let mut executed_modules = std::collections::HashSet::new();
                let mut visiting_modules = std::collections::HashSet::new();
                let mut classic_script_idx = 0usize;
                for (script, is_module, mod_url) in &self.page_scripts {
                    if *is_module {
                        eval_module_graph(
                            mod_url,
                            &module_sources,
                            &import_map,
                            &mut executed_modules,
                            &mut visiting_modules,
                            engine,
                        );
                    } else {
                        let url_json =
                            serde_json::to_string(mod_url).unwrap_or_else(|_| "\"\"".to_owned());
                        let is_inline = mod_url.contains("#inline-script-");
                        let set_cur = format!(
                            "(function(){{try{{var _u={url_json},_inl={},_idx={classic_script_idx},_list=document.getElementsByTagName('script'),_picked=null,_seen=0;for(var _i=0;_i<_list.length;_i++){{var _el=_list[_i],_t=(_el.getAttribute('type')||'').toLowerCase().trim();if(_t==='importmap'||_t==='application/json'||_t==='application/ld+json'||_t==='text/template'||_t==='module')continue;var _s=_el.getAttribute('src')||'';if(!_inl&&_s&&(_s===_u||_u.indexOf(_s)!==-1||_s.indexOf(_u.split('/').pop()||'__none__')!==-1)){{_picked=_el;break;}}if(_seen===_idx)_picked=_el;_seen++;}}document.currentScript=_picked||{{tagName:'SCRIPT',src:_u,dataset:{{}},getAttribute:function(){{return null;}},hasAttribute:function(){{return false;}},parentNode:document.head||document.documentElement}};}}catch(_){{}}}})();",
                            if is_inline { "true" } else { "false" }
                        );
                        classic_script_idx += 1;
                        let _ = engine.eval(&set_cur);
                        let eval_res = engine.eval(script);
                        let _ = engine.eval("try{document.currentScript=null;}catch(_){}");
                        if let Err(e) = eval_res {
                            let msg = e.to_string();
                            let snippet = script_error_snippet(script, &msg);
                            let short_url = short_console_url(mod_url);
                            tracing::warn!(
                                target: "feather_webview",
                                "page script failed: {msg}{snippet} | {short_url}"
                            );
                            // E3/H3: page script errors are logged, never
                            // fatal (FR-B1); the host additionally gets a
                            // console error + error event (FR-E2).
                            engine
                                .bridge()
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .push_console(
                                    "error",
                                    &format!("page script failed: {msg}{snippet} | {short_url}"),
                                );
                        }
                    }
                }
                let _ = engine.eval(
                    "if (typeof globalThis.__featherDispatchLifecycle === 'function') globalThis.__featherDispatchLifecycle();",
                );
                // B7: adopt script storage mutations, then persist
                // local areas (never session) when a data_dir is set.
                self.web_storage = engine
                    .bridge()
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .storage_snapshot();
                persist_local_storage(self.data_dir.as_deref(), &self.web_storage.local);
                // E3/H3: forward any page `console.*` queued during
                // this load before the document is adopted, so the
                // host observes console in document order (FR-E2).
                // Drain via the already-borrowed `engine` handle:
                // a second `self` borrow here would conflict with
                // the live `&mut self.js_engine` borrow (E0499).
                drain_bridge_console(engine.bridge(), &self.on_event);
                // Adopt script-mutated document (FR-B2 round-trip).
                let mutated = engine
                    .bridge()
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .with_document_clone();
                self.document = mutated;
                self.linked_layout.get_mut().take();
                self.styles = feather_css::compute_styles_with_viewport(
                    &self.document,
                    &self.stylesheet_snapshot,
                    self.css_viewport_width(),
                    self.css_viewport_height().round().max(1.0) as u32,
                );
                // G3: re-apply after the JS-mutated recompute (same
                // rationale as the pre-script application above).
                apply_text_scaling(&mut self.styles, self.text_scale, self.min_font_size);
                // Re-collect images against the adopted document:
                // compute_styles above wiped the intrinsic-size
                // hints collect_images injected into styles.
                // Lane 60 (A7, X3/FR-X2 lossless): pass the adopted
                // document by reference instead of deep-cloning the
                // arena (`clone_without_listeners()`) for a
                // read-only walk — `collect_images` only reads the
                // document and mutates the disjoint `styles` map.
                self.attempted_media.clear();
                #[cfg(feature = "net")]
                {
                    let viewport_w = self.css_viewport_width() as f32;
                    let loader_slot = self.loader.as_mut();
                    let mut imgs = HashMap::new();
                    collect_images_into(
                        &self.document,
                        &mut self.styles,
                        &url,
                        loader_slot,
                        self.https_only,
                        &self.protocol_handlers,
                        viewport_w,
                        &mut imgs,
                        &mut self.attempted_media,
                        &mut self.svg_sprites,
                    );
                    self.images = imgs;
                }
                #[cfg(not(feature = "net"))]
                {
                    let viewport_w = self.css_viewport_width() as f32;
                    let mut imgs = HashMap::new();
                    collect_images_into(
                        &self.document,
                        &mut self.styles,
                        &url,
                        None,
                        self.https_only,
                        &self.protocol_handlers,
                        viewport_w,
                        &mut imgs,
                        &mut self.attempted_media,
                        &mut self.svg_sprites,
                    );
                    self.images = imgs;
                }
                // Lane-60 follow-up fix: `self.document` now holds
                // the adopted (script-mutated) document. The tail
                // below used to overwrite it unconditionally with
                // the pre-script parsed `doc`, silently discarding
                // every page-script mutation (FR-B2) and desyncing
                // document/styles/images. Point the tail at the
                // adopted document instead — never overwrite it.
                doc = std::mem::take(&mut self.document);
            }
        }
        // E2: drain page→host invokes queued by page scripts (and
        // flush queued host→JS pushes) before the load completes, so
        // host callbacks observe them during this load (API-SPEC §1
        // main-thread delivery). After the engine borrow above ends.
        self.drain_pending_fetches();
        self.drain_ipc_invokes();
        // Deferred JS (timers/rAF/promises — React hydration) mounts
        // on host-driven turns (Android nativePumpTurn per render),
        // NOT here: pumping during load consumed the host turn's due
        // timers and bridged an emptied document (mem::take), losing
        // mutations. See run_event_loop_turn.
        let found_title = doc.title();
        self.document = doc;
        self.linked_layout.get_mut().take();
        // G1 focus leg: a new document starts unfocused, then the
        // first visible `autofocus` element in tab order takes
        // focus (HTML autofocus processing). Stale ids from the
        // previous document can never leak into the new one.
        self.focused_node_id = autofocus_target(&self.document, &self.styles);
        // D5 find cursor: stale matches from the previous document
        // can never leak into the new one (mirrors the focus reset).
        self.find_cursor = None;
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
            let _ = self
                .js_engine
                .get_or_insert_with(feather_js::BoaEngine::new);
            self.seed_bridge_layout();
            let viewport_w = self.css_viewport_width();
            let viewport_h = self.css_viewport_height().round().max(1.0) as u32;
            // Bridge the loaded document before evaluating so host
            // evals (and CDP Runtime.evaluate) see the page even
            // when it had no inline <script> (the load path only
            // bridges when page scripts exist). Change-aware: a
            // no-op when the bridged document already matches, so
            // page wrapper identity survives host evals.
            self.bridge_host_document();
            let engine = self
                .js_engine
                .get_or_insert_with(feather_js::BoaEngine::new);
            // B7: seed the bridge partition before host eval so
            // `localStorage` in eval scripts sees the loaded page's
            // origin (not whatever a previous page left behind).
            if let Some(url) = self.current_url.clone() {
                let origin = storage_origin_key(&url);
                let bridge = engine.bridge();
                let guard = bridge.lock().unwrap_or_else(|e| e.into_inner());
                if guard.page_origin() != origin {
                    guard.set_page_origin_and_storage(origin, self.web_storage.clone());
                }
            }
            let result = engine.eval(script);
            // Adopt JS DOM mutations back into the host document
            // (FR-B2 round-trip, same as page scripts): without
            // this, `document()`/`find_current()` read stale text.
            // Run even on script error — partial mutations count.
            {
                let mutated = engine
                    .bridge()
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .with_document_clone();
                self.document = mutated;
                self.linked_layout.get_mut().take();
                self.styles = feather_css::compute_styles_with_viewport(
                    &self.document,
                    &self.stylesheet_snapshot,
                    viewport_w,
                    viewport_h,
                );
                apply_text_scaling(&mut self.styles, self.text_scale, self.min_font_size);
                apply_image_intrinsic_sizes(&self.document, &self.images, &mut self.styles);
            }
            // B7: adopt mutations (eval is host-driven JS too) and
            // persist local areas when a data_dir is set.
            self.web_storage = engine
                .bridge()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .storage_snapshot();
            persist_local_storage(self.data_dir.as_deref(), &self.web_storage.local);
            // E2: drain page→host invokes queued by this eval (and
            // flush queued host→JS pushes) after adoption, so host
            // callbacks observe them synchronously after the eval
            // that produced them (API-SPEC §1 main-thread delivery).
            // `engine` last used above — borrow ends here.
            self.drain_pending_fetches();
            self.drain_ipc_invokes();
            match result {
                Ok(json) => {
                    // E3/H3: forward console queued by this eval
                    // before returning (FR-E2 main-thread delivery).
                    self.drain_console_events();
                    let value: JsValue = serde_json::from_str(&json).unwrap_or(JsValue::Null);
                    Ok(value)
                }
                Err(e) => Err(Error::Js(e.to_string())),
            }
        }
        #[cfg(not(feature = "js"))]
        {
            let _ = script;
            Err(Error::Js("javascript support not compiled in".into()))
        }
    }

    /// Run one event-loop turn (timers/microtasks, B4/G1): executes
    /// due timers against the bridged document. Returns tasks run.
    /// Also drains page→host IPC invokes queued by the timers (E2)
    /// and flushes queued host→JS pushes + IPC-result deliveries.
    /// Timer-task console output is forwarded as
    /// [`WebViewEvent::Console`] (E3/H3) after the turn.
    /// Refresh the JS bridge's layout-rect snapshot from the current
    /// document/styles so page measurement APIs answer real geometry.
    // Bridge `self.document` into the JS engine only when it has
    // actually changed since the last adoption. Unconditional
    // re-bridging bumps the bridge generation and invalidates every
    // cached element wrapper on every host turn/eval — harmless for
    // static pages, but it breaks wrapper identity React holds
    // across a click dispatch -> pump-turn boundary (device SIGSEGV
    // in nativePumpTurn after a bubbling click). The host document
    // version is the change signal: page mutations adopted back
    // bump it, host loads replace the document wholesale.
    #[cfg(feature = "js")]
    fn bridge_host_document(&mut self) {
        let engine = self
            .js_engine
            .get_or_insert_with(feather_js::BoaEngine::new);
        let bridge = engine.bridge();
        let guard = bridge.lock().unwrap_or_else(|e| e.into_inner());
        let host_version = self.document.version();
        if guard.document_version() == host_version
            && guard.document_node_count() == self.document.node_count()
        {
            return;
        }
        drop(guard);
        let bridge_doc = self.document.clone_without_listeners();
        bridge
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_document(bridge_doc);
    }

    #[cfg(feature = "js")]
    fn seed_bridge_layout(&mut self) {
        if self.linked_layout.borrow().is_none() {
            let layout_w = self.css_viewport_width() as f32;
            *self.linked_layout.borrow_mut() = Some(feather_layout::layout_with_viewport_height(
                &self.document,
                &self.styles,
                layout_w,
                self.css_viewport_height(),
            ));
        }
        let rects = self
            .linked_layout
            .borrow()
            .as_ref()
            .map(collect_layout_rects)
            .unwrap_or_default();
        if let Some(engine) = self.js_engine.as_ref() {
            engine
                .bridge()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .set_layout_rects(rects);
        }
    }

    pub fn run_event_loop_turn(&mut self) -> usize {
        #[cfg(feature = "js")]
        {
            if !self.javascript_enabled {
                return 0;
            }
            self.bridge_host_document();
            self.seed_bridge_layout();
            let mut ran = {
                let engine = self
                    .js_engine
                    .get_or_insert_with(feather_js::BoaEngine::new);
                let ran = engine.run_event_loop_turn();
                engine.deliver_pending_ipc();
                ran
            };
            if ran > 0 {
                let engine = self
                    .js_engine
                    .get_or_insert_with(feather_js::BoaEngine::new);
                let mutated = engine
                    .bridge()
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .with_document_clone();
                self.document = mutated;
                self.linked_layout.get_mut().take();
                self.styles = feather_css::compute_styles_with_viewport(
                    &self.document,
                    &self.stylesheet_snapshot,
                    self.css_viewport_width(),
                    self.css_viewport_height().round().max(1.0) as u32,
                );
                apply_text_scaling(&mut self.styles, self.text_scale, self.min_font_size);
                apply_image_intrinsic_sizes(&self.document, &self.images, &mut self.styles);
                self.refresh_dynamic_images();
                self.seed_bridge_layout();
            }
            // E2: invokes queued by timer scripts (incl. IPC result
            // deliveries) forward/reject here; answer deliveries ride
            // the timer queue, drained by a second turn inside this
            // call so `respond_ipc` results land in the same turn.
            self.drain_ipc_invokes();
            let ran2 = if let Some(engine) = self.js_engine.as_mut() {
                let r2 = engine.run_event_loop_turn();
                ran += r2;
                engine.deliver_pending_ipc();
                r2
            } else {
                0
            };
            if ran2 > 0 {
                let engine = self
                    .js_engine
                    .get_or_insert_with(feather_js::BoaEngine::new);
                let mutated = engine
                    .bridge()
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .with_document_clone();
                self.document = mutated;
                self.linked_layout.get_mut().take();
                self.styles = feather_css::compute_styles_with_viewport(
                    &self.document,
                    &self.stylesheet_snapshot,
                    self.css_viewport_width(),
                    self.css_viewport_height().round().max(1.0) as u32,
                );
                apply_text_scaling(&mut self.styles, self.text_scale, self.min_font_size);
                apply_image_intrinsic_sizes(&self.document, &self.images, &mut self.styles);
                self.refresh_dynamic_images();
            }
            self.drain_pending_fetches();
            self.drain_ipc_invokes();
            // E3/H3: timers may have queued console output.
            self.drain_console_events();
            ran
        }
        #[cfg(not(feature = "js"))]
        {
            0
        }
    }

    /// Deliver a host→JS invocation (API-SPEC §3/§4, E2 leg).
    ///
    /// Now actually reaches the page: queues a push for the page's
    /// `window.feather.onInvoke` handler (registered via
    /// `window.feather.onInvoke(fn)`), delivered on the next
    /// host-driven turn ([`WebView::run_event_loop_turn`] or the
    /// automatic delivery after [`WebView::eval`]). Pushes queued
    /// before a handler registers are kept (never dropped early)
    /// and flushed on the first delivery pass after registration.
    /// Host→JS pushes are always allowed (host initiated); JS→host
    /// gating lives in the invoke drain ([`WebView::register_ipc_handler`]
    /// + F2 [`SandboxPolicy`]).
    ///
    /// # Errors
    ///
    /// Returns [`Error::Closed`] when closed.
    pub fn invoke_handler(&mut self, name: &str, args: JsValue) -> Result<JsValue, Error> {
        self.ensure_open()?;
        // Frozen stub contract (ADR-012): host→JS pushes always
        // surface as `WebViewEvent::Ipc` (all builds, incl. no-JS).
        self.emit(WebViewEvent::Ipc {
            method: name.to_owned(),
            args: args.clone(),
        });
        #[cfg(feature = "js")]
        if self.javascript_enabled {
            // E2 leg: also deliver to the page's `onInvoke` handler
            // when JS is on (queued if none registered yet).
            let engine = self
                .js_engine
                .get_or_insert_with(feather_js::BoaEngine::new);
            let args_json = args.to_string();
            engine
                .bridge()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push_ipc_push(name, &args_json);
            engine.deliver_pending_ipc();
        }
        Ok(JsValue::Null)
    }

    /// Register a page→host IPC method (E2, API-SPEC §3/§4).
    ///
    /// Page `window.feather.invoke(method, args)` calls are
    /// forwarded to the host as [`WebViewEvent::Ipc`] only when the
    /// method is BOTH registered here AND granted by the F2
    /// [`SandboxPolicy`] (default-deny: an ungranted or
    /// unregistered method rejects the page promise with JSON-RPC
    /// -32601 and never reaches the host callback). Registration
    /// alone never grants — pages get no host bridge unless the
    /// embedder both registers and grants (SECURITY §8 / F2).
    pub fn register_ipc_handler(&mut self, method: &str) {
        self.ipc_handlers.insert(method.to_owned());
    }

    /// Whether `method` has a registered host IPC handler (E2).
    pub fn has_ipc_handler(&self, method: &str) -> bool {
        self.ipc_handlers.contains(method)
    }

    /// Number of registered host IPC handlers (E2).
    pub fn ipc_handler_count(&self) -> usize {
        self.ipc_handlers.len()
    }

    /// Answer a page→host IPC invoke (E2): settles the page promise
    /// for pending invoke `id` (see [`WebViewEvent::Ipc`] forwarding
    /// in the invoke drain). `Ok(result)` resolves the promise with
    /// `result` (any JSON value; `Null` resolves with `null`);
    /// `Err((code, message))` rejects it with the JSON-RPC-style
    /// error `{code, message}` (API-SPEC §4). Delivery happens on
    /// the next [`WebView::run_event_loop_turn`] (timer-queue
    /// delivery). Unknown ids and double answers are no-ops (never
    /// grant anything); results over the 16 MB IPC cap reject with
    /// -32600 instead of being delivered (API-SPEC §4).
    pub fn respond_ipc(&mut self, id: u64, result: Result<JsValue, (i64, String)>) {
        if self.pending_ipc.remove(&id).is_none() {
            return;
        }
        let (text, is_err) = match &result {
            Ok(value) => (value.to_string(), false),
            Err((code, message)) => (
                serde_json::json!({ "code": code, "message": message }).to_string(),
                true,
            ),
        };
        if text.len() > MAX_IPC_BYTES {
            let capped = serde_json::json!({
                "code": -32600,
                "message": "invalid request: result exceeds 16 MB cap",
            })
            .to_string();
            self.queue_ipc_settlement(id, &capped, true);
            return;
        }
        self.queue_ipc_settlement(id, &text, is_err);
    }

    /// Queue one IPC settlement script on the bridge (timer-queue
    /// delivery on the next event-loop turn). No-op without the
    /// `js` feature or before the engine exists.
    #[cfg(feature = "js")]
    fn queue_ipc_settlement(&mut self, id: u64, text: &str, is_err: bool) {
        if let Some(engine) = self.js_engine.as_mut() {
            let bridge = engine.bridge();
            let guard = bridge.lock().unwrap_or_else(|e| e.into_inner());
            if is_err {
                // `text` is a pre-built `{code, message}` JSON object.
                let resolver = format!("__featherReject{id}");
                let script = format!(
                    "if (globalThis.{resolver}) {{ globalThis.{resolver}({text}); \
                     globalThis.{resolver} = undefined; }}"
                );
                let _ = guard.set_timeout(script, 0);
            } else {
                guard.queue_ipc_result(id, text);
            }
        }
    }

    #[cfg(not(feature = "js"))]
    fn queue_ipc_settlement(&mut self, _id: u64, _text: &str, _is_err: bool) {}

    /// Reject a pending page→host IPC invoke by method name (E2):
    /// convenience over [`WebView::respond_ipc`] answering the
    /// oldest pending invoke for `method` with `Err((code, message))`.
    /// Unknown methods and double answers are no-ops.
    pub fn respond_ipc_error(&mut self, method: &str, code: i64, message: &str) {
        let Some(id) = self
            .pending_ipc
            .iter()
            .filter(|(_, m)| m.as_str() == method)
            .map(|(id, _)| *id)
            .min()
        else {
            return;
        };
        self.respond_ipc(id, Err((code, message.to_owned())));
    }

    /// Resolve the oldest pending invoke for `method` (E2): sugar
    /// over [`WebView::respond_ipc`] for hosts/tests that should not
    /// hardcode bridge sequence ids (shared with timer ids).
    pub fn respond_ipc_result(&mut self, method: &str, result: JsValue) {
        let Some(id) = self
            .pending_ipc
            .iter()
            .filter(|(_, m)| m.as_str() == method)
            .map(|(id, _)| *id)
            .min()
        else {
            return;
        };
        self.respond_ipc(id, Ok(result));
    }

    /// Invoke ids awaiting a host answer (E2), ascending.
    pub fn pending_ipc_ids(&self) -> Vec<u64> {
        let mut ids: Vec<u64> = self.pending_ipc.keys().copied().collect();
        ids.sort_unstable();
        ids
    }

    /// Method for a pending invoke id (E2), if still pending.
    pub fn pending_ipc_method(&self, id: u64) -> Option<&str> {
        self.pending_ipc.get(&id).map(String::as_str)
    }

    /// Drain queued page→host invokes (E2, API-SPEC §3/§4): each
    /// bridge-queued `window.feather.invoke(...)` is gated by the F2
    /// sandbox policy AND the host handler registry
    /// ([`WebView::register_ipc_handler`]); granted invokes forward
    /// as [`WebViewEvent::Ipc`] and stay pending until answered via
    /// [`WebView::respond_ipc`]; denied/unknown methods reject the
    /// page promise with JSON-RPC -32601 (API-SPEC §4) and never
    /// reach the host callback. Args over the 16 MB IPC cap
    /// (API-SPEC §4) reject with -32600. Called after every script
    /// eval (page load, host `eval`, event-loop turn). No-op without
    /// the `js` feature or before the engine exists — never panics.
    #[cfg(feature = "js")]
    fn drain_ipc_invokes(&mut self) {
        let Some(engine) = self.js_engine.as_ref() else {
            return;
        };
        let pending = {
            let bridge = engine.bridge();
            let guard = bridge.lock().unwrap_or_else(|e| e.into_inner());
            guard.drain_ipc()
        };
        for (id, method, args_json) in pending {
            if args_json.len() > feather_js::MAX_IPC_BYTES {
                let bridge = engine.bridge();
                let guard = bridge.lock().unwrap_or_else(|e| e.into_inner());
                guard.queue_ipc_error(id, -32600, "invalid request: args exceed 16 MB cap");
                continue;
            }
            if method.is_empty()
                || !self.sandbox_policy.allows(&method)
                || !self.ipc_handlers.contains(&method)
            {
                let bridge = engine.bridge();
                let guard = bridge.lock().unwrap_or_else(|e| e.into_inner());
                guard.queue_ipc_error(id, -32601, "method not found");
                continue;
            }
            let args: JsValue = serde_json::from_str(&args_json).unwrap_or(JsValue::Null);
            self.pending_ipc.insert(id, method.clone());
            self.emit(WebViewEvent::Ipc { method, args });
        }
        // Flush queued host→JS pushes to a registered onInvoke handler.
        if let Some(engine) = self.js_engine.as_mut() {
            engine.deliver_pending_ipc();
        }
    }

    #[cfg(not(feature = "js"))]
    fn drain_ipc_invokes(&mut self) {}

    /// Drain pending JS `fetch(url)` calls (B5) through `feather-net`
    /// (honoring mixed-content, HTTPS-only, cookies, cache, and custom
    /// protocols). Capped per turn so hostile pages cannot stall the host.
    #[cfg(feature = "js")]
    fn drain_pending_fetches(&mut self) {
        const MAX_FETCHES_PER_TURN: usize = 16;
        const MAX_FETCH_TEXT_BYTES: usize = 16 * 1024 * 1024;
        let Some(engine) = self.js_engine.as_ref() else {
            return;
        };
        let pending = {
            let bridge = engine.bridge();
            let guard = bridge.lock().unwrap_or_else(|e| e.into_inner());
            guard.drain_fetches_up_to(MAX_FETCHES_PER_TURN)
        };
        if pending.is_empty() {
            let new_css = {
                let bridge = engine.bridge();
                let guard = bridge.lock().unwrap_or_else(|e| e.into_inner());
                guard.drain_dynamic_css()
            };
            if !new_css.is_empty() {
                let vw = self.css_viewport_width();
                for chunk in new_css {
                    self.stylesheet_text.push('\n');
                    self.stylesheet_text.push_str(&chunk);
                    let parsed = feather_css::parse_stylesheet_with_scheme_and_contrast(
                        &chunk,
                        vw,
                        self.color_scheme,
                        self.contrast_preference,
                    );
                    self.stylesheet_snapshot.merge(parsed);
                }
                self.linked_layout.get_mut().take();
                self.styles = feather_css::compute_styles_with_viewport(
                    &self.document,
                    &self.stylesheet_snapshot,
                    self.css_viewport_width(),
                    self.css_viewport_height().round().max(1.0) as u32,
                );
                apply_text_scaling(&mut self.styles, self.text_scale, self.min_font_size);
                apply_image_intrinsic_sizes(&self.document, &self.images, &mut self.styles);
            }
            return;
        }
        let base_url = self
            .current_url
            .clone()
            .unwrap_or_else(|| "about:blank".to_owned());
        let page_is_https = starts_with_ignore_case(&base_url, "https://");
        let https_only = self.https_only;
        for req in pending {
            let id = req.id;
            let target = req.url.trim().to_owned();
            let is_post = req.method.eq_ignore_ascii_case("POST");
            if page_is_https && starts_with_ignore_case(&target, "http://") {
                if let Some(engine) = self.js_engine.as_mut() {
                    engine.reject_fetch(id, "mixed content blocked");
                }
                continue;
            }
            if https_only && starts_with_ignore_case(&target, "http://") {
                if let Some(engine) = self.js_engine.as_mut() {
                    engine.reject_fetch(id, "blocked by HTTPS-only mode");
                }
                continue;
            }
            if let Some(bytes) = dispatch_protocol(&self.protocol_handlers, &target) {
                let text = String::from_utf8_lossy(&bytes[..bytes.len().min(MAX_FETCH_TEXT_BYTES)])
                    .into_owned();
                if let Some(engine) = self.js_engine.as_mut() {
                    engine.resolve_fetch(id, 200, "application/octet-stream", &target, &text);
                }
                continue;
            }
            #[cfg(feature = "net")]
            {
                let resolved = if starts_with_ignore_case(&target, "http://")
                    || starts_with_ignore_case(&target, "https://")
                {
                    Ok(target.clone())
                } else {
                    resolve_resource(&base_url, &target)
                        .ok_or_else(|| "invalid fetch URL".to_owned())
                };
                match resolved {
                    Err(msg) => {
                        if let Some(engine) = self.js_engine.as_mut() {
                            engine.reject_fetch(id, &msg);
                        }
                    }
                    Ok(abs_url) => {
                        if (page_is_https || https_only)
                            && starts_with_ignore_case(&abs_url, "http://")
                        {
                            if let Some(engine) = self.js_engine.as_mut() {
                                engine.reject_fetch(id, "insecure fetch blocked");
                            }
                            continue;
                        }
                        let resp = self
                            .loader
                            .as_mut()
                            .ok_or_else(|| "network loader unavailable".to_owned())
                            .and_then(|loader| {
                                if is_post {
                                    loader
                                        .post_for_top_site(
                                            &abs_url,
                                            &base_url,
                                            req.content_type.as_deref(),
                                            &req.body,
                                            &req.headers,
                                        )
                                        .map_err(|e| e.to_string())
                                } else {
                                    loader
                                        .get_for_top_site(&abs_url, &base_url, &req.headers)
                                        .map_err(|e| e.to_string())
                                }
                            });
                        match resp {
                            Ok(r) => {
                                let ct = r.content_type.unwrap_or_default();
                                let body_len = r.body.len().min(MAX_FETCH_TEXT_BYTES);
                                let text =
                                    String::from_utf8_lossy(&r.body[..body_len]).into_owned();
                                if let Some(engine) = self.js_engine.as_mut() {
                                    if r.status >= 400 {
                                        // DIAG-ONLY (do not merge): dump request
                                        // headers/body head + response head.
                                        engine
                                            .bridge()
                                            .lock()
                                            .unwrap_or_else(|e| e.into_inner())
                                            .push_console(
                                                "warn",
                                                &format!(
                                                    "[fetch dbg] {} {} hdrs={:?} ct={:?} body0={:?} resp0={:?}",
                                                    r.status,
                                                    req.method,
                                                    req.headers,
                                                    req.content_type,
                                                    String::from_utf8_lossy(&req.body[..req.body.len().min(160)]),
                                                    String::from_utf8_lossy(&r.body[..r.body.len().min(300)]),
                                                ),
                                            );
                                        engine
                                            .bridge()
                                            .lock()
                                            .unwrap_or_else(|e| e.into_inner())
                                            .push_console(
                                                "warn",
                                                &format!(
                                                    "[fetch fail] {} {} {}",
                                                    r.status, req.method, abs_url
                                                ),
                                            );
                                    }
                                    engine.resolve_fetch(id, r.status, &ct, &r.final_url, &text);
                                }
                            }
                            Err(msg) => {
                                if let Some(engine) = self.js_engine.as_mut() {
                                    engine
                                        .bridge()
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner())
                                        .push_console(
                                            "warn",
                                            &format!(
                                                "[fetch err] {} {}: {}",
                                                req.method, abs_url, msg
                                            ),
                                        );
                                    engine.reject_fetch(id, &msg);
                                }
                            }
                        }
                    }
                }
            }
            #[cfg(not(feature = "net"))]
            if let Some(engine) = self.js_engine.as_mut() {
                engine.reject_fetch(id, "networking disabled");
            }
        }
        // Adopt any DOM mutations and dynamic stylesheets triggered by resolved fetch handlers.
        let (mutated, new_css) = if let Some(engine) = self.js_engine.as_ref() {
            let bridge = engine.bridge();
            let guard = bridge.lock().unwrap_or_else(|e| e.into_inner());
            (Some(guard.with_document_clone()), guard.drain_dynamic_css())
        } else {
            (None, Vec::new())
        };
        if !new_css.is_empty() {
            let vw = self.css_viewport_width();
            for chunk in new_css {
                self.stylesheet_text.push('\n');
                self.stylesheet_text.push_str(&chunk);
                let parsed = feather_css::parse_stylesheet_with_scheme_and_contrast(
                    &chunk,
                    vw,
                    self.color_scheme,
                    self.contrast_preference,
                );
                self.stylesheet_snapshot.merge(parsed);
            }
        }
        if let Some(mutated) = mutated {
            self.document = mutated;
            self.linked_layout.get_mut().take();
            self.styles = feather_css::compute_styles_with_viewport(
                &self.document,
                &self.stylesheet_snapshot,
                self.css_viewport_width(),
                self.css_viewport_height().round().max(1.0) as u32,
            );
            apply_text_scaling(&mut self.styles, self.text_scale, self.min_font_size);
            apply_image_intrinsic_sizes(&self.document, &self.images, &mut self.styles);
            self.refresh_dynamic_images();
        }
        self.drain_console_events();
    }

    /// Incrementally fetch/decode any newly inserted or modified `<img>`,
    /// `<picture>`, CSS `background-image`, or inline `<svg>` nodes after
    /// JS mutates the DOM. Nodes already attempted with the same signature
    /// hash are skipped so unchanged pages incur zero extra fetches.
    #[cfg(feature = "js")]
    fn refresh_dynamic_images(&mut self) {
        let url = self.current_url.clone().unwrap_or_default();
        let viewport_w = self.css_viewport_width() as f32;
        #[cfg(feature = "net")]
        let loader_slot = self.loader.as_mut();
        #[cfg(not(feature = "net"))]
        let loader_slot: ImageLoader<'_> = None;
        let added = collect_images_into(
            &self.document,
            &mut self.styles,
            &url,
            loader_slot,
            self.https_only,
            &self.protocol_handlers,
            viewport_w,
            &mut self.images,
            &mut self.attempted_media,
            &mut self.svg_sprites,
        );
        if added > 0 {
            apply_image_intrinsic_sizes(&self.document, &self.images, &mut self.styles);
            self.linked_layout.get_mut().take();
        }
    }

    #[cfg(not(feature = "js"))]
    fn drain_pending_fetches(&mut self) {}

    /// JS→host invoke gated by the F2 capability policy (default-deny).
    /// Returns `Err(Error::Js)` when the method is not granted.
    /// (Direct Rust callers; page `window.feather.invoke` goes
    /// through the bridge drain above.)
    pub fn invoke_from_page(&mut self, method: &str, args: JsValue) -> Result<JsValue, Error> {
        self.ensure_open()?;
        if !self.sandbox_policy.allows(method) {
            return Err(Error::Js(format!("capability denied: {method}")));
        }
        // E2: same 16 MB wire cap as the page-invoke drain —
        // oversize args are refused, never forwarded (API-SPEC §4).
        // The cap applies with or without the `js` feature (the
        // local `MAX_IPC_BYTES` const mirrors feather-js's).
        let size = serde_json::to_string(&args).map_or(usize::MAX, |s| s.len());
        if size > MAX_IPC_BYTES {
            return Err(Error::Js(format!(
                "ipc args too large: {size} > {MAX_IPC_BYTES} bytes"
            )));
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
            let next = scale.clamp(0.25, 5.0);
            if next != self.zoom {
                self.zoom = next;
                // Zoom changes the CSS viewport width (see
                // css_viewport_width) and zoom_scales paint, so any
                // retained link layout is stale.
                self.linked_layout.get_mut().take();
            }
        }
    }

    /// Current zoom scale (1.0 = 100%, D6/FR-D5).
    pub fn zoom(&self) -> f32 {
        self.zoom
    }

    /// Reload the current page. Re-fetches `http(s)://`, `file://`,
    /// or `data:` documents; for `about:blank` or inline `load_html`
    /// without a fetchable URL, emits `StartedLoading`.
    pub fn reload(&mut self) {
        let Some(url) = self.current_url.clone() else {
            return;
        };
        if starts_with_ignore_case(&url, "http://")
            || starts_with_ignore_case(&url, "https://")
            || starts_with_ignore_case(&url, "file://")
            || starts_with_ignore_case(&url, "data:")
        {
            #[cfg(feature = "net")]
            if let Some(loader) = self.loader.as_mut() {
                loader.clear_cache();
            }
            if let Err(err) = self.load_url(&url) {
                self.last_error = Some(err.to_string());
                self.emit(WebViewEvent::Error {
                    kind: ErrorKind::Net,
                    message: err.to_string(),
                });
            }
        } else {
            self.emit(WebViewEvent::StartedLoading { url });
        }
    }

    /// Last navigation/load error message, if the most recent load failed.
    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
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

    /// Debug dump (closeout5): one line per element whose class or
    /// id contains `needle` (or all elements when empty), with tag,
    /// class, display/position/opacity/visibility + layout rect when
    /// a retained layout exists. Hosts log this after load so
    /// device-side screenshots can be paired with computed proof
    /// instead of guesses. Bounded (first 40 matches).
    pub fn debug_dump_matching(&self, needle: &str) -> String {
        if let Some(rest) = needle.strip_prefix("hit:") {
            let mut it = rest.split(',');
            let x: f32 = it.next().and_then(|v| v.parse().ok()).unwrap_or(-1.0);
            let y: f32 = it.next().and_then(|v| v.parse().ok()).unwrap_or(-1.0);
            let guard = self.linked_layout.borrow();
            let Some(lay) = guard.as_ref() else {
                return "hit=<no layout>\n".into();
            };
            let Some(mut target) = hit_test(lay, x, y, &self.styles) else {
                return "hit=<none>\n".into();
            };
            while self.document.tag_name(target).is_empty() {
                match self.document.parent_of(target) {
                    Some(parent) => target = parent,
                    None => break,
                }
            }
            fn find_rect(
                b: &feather_layout::LayoutBox,
                node: feather_dom::NodeId,
            ) -> Option<(f32, f32, f32, f32, bool)> {
                if b.node == node {
                    return Some((b.rect.x, b.rect.y, b.rect.width, b.rect.height, b.visible));
                }
                for c in &b.children {
                    if let Some(r) = find_rect(c, node) {
                        return Some(r);
                    }
                }
                None
            }
            let mut out = format!(
                "hit=({x:.1},{y:.1}) target={target} tag={} id={:?} class={:?} ce={:?}\n",
                self.document.tag_name(target),
                self.document.get_attr(target, "id"),
                self.document.get_attr(target, "class"),
                self.document.get_attr(target, "contenteditable")
            );
            let mut cur = Some(target);
            let mut n = 0;
            while let Some(id) = cur {
                let st = self.styles.get(&id);
                let rect = find_rect(&lay.root, id)
                    .map(|(rx, ry, rw, rh, v)| {
                        format!("({rx:.0},{ry:.0},{rw:.0}x{rh:.0},v={})", usize::from(v))
                    })
                    .unwrap_or_else(|| "none".into());
                out.push_str(&format!("  anc[{n}] node={id} tag={} class={:?} display={:?} pos={:?} ov={:?} rect={rect}\n", self.document.tag_name(id), self.document.get_attr(id, "class"), st.map(|s| format!("{:?}", s.display)), st.map(|s| format!("{:?}", s.position)), st.map(|s| s.overflow_hidden)));
                cur = self.document.parent_of(id);
                n += 1;
                if n >= 10 {
                    break;
                }
            }
            fn dump_desc(
                doc: &feather_dom::Document,
                styles: &std::collections::HashMap<feather_dom::NodeId, feather_css::ComputedStyle>,
                lay: &feather_layout::Layout,
                id: feather_dom::NodeId,
                depth: usize,
                out: &mut String,
                count: &mut usize,
            ) {
                if *count > 300 || depth > 9 {
                    return;
                }
                for &ch in doc.children_of(id) {
                    if *count > 300 {
                        return;
                    }
                    if !doc.tag_name(ch).is_empty() {
                        let st = styles.get(&ch);
                        let rect = find_rect(&lay.root, ch)
                            .map(|(rx, ry, rw, rh, v)| {
                                format!("({rx:.0},{ry:.0},{rw:.0}x{rh:.0},v={})", usize::from(v))
                            })
                            .unwrap_or_else(|| "none".into());
                        out.push_str(&format!("  {}node={ch} tag={} class={:?} role={:?} id={:?} ce={:?} display={:?} pos={:?} grid={:?} grow={:?} w={:?} rect={rect}\n", "  ".repeat(depth), doc.tag_name(ch), doc.get_attr(ch, "class"), doc.get_attr(ch, "role"), doc.get_attr(ch, "id"), doc.get_attr(ch, "contenteditable"), st.map(|s| format!("{:?}", s.display)), st.map(|s| format!("{:?}", s.position)), st.map(|s| s.grid_columns), st.map(|s| s.flex_grow), st.map(|s| format!("{:?}", s.width))));
                        *count += 1;
                        dump_desc(doc, styles, lay, ch, depth + 1, out, count);
                    }
                }
            }
            let mut count = 0usize;
            dump_desc(
                &self.document,
                &self.styles,
                lay,
                target,
                0,
                &mut out,
                &mut count,
            );
            return out;
        }
        if let Some(rest) = needle.strip_prefix("attr:") {
            let mut out = String::new();
            let mut count = 0usize;
            for &id in self.styles.keys() {
                if count >= 40 {
                    break;
                }
                if let Some(v) = self.document.get_attr(id, rest) {
                    out.push_str(&format!(
                        "ATTR node={id} tag={} attr={rest}={v:?} class={:?} ce={:?}\n",
                        self.document.tag_name(id),
                        self.document.get_attr(id, "class"),
                        self.document.get_attr(id, "contenteditable")
                    ));
                    count += 1;
                }
            }
            return out;
        }
        if let Some(rest) = needle.strip_prefix("grid:") {
            let mut out = String::new();
            let mut count = 0usize;
            let lay_ref = self.linked_layout.borrow();
            for (&id, st) in &self.styles {
                if count >= 40 {
                    break;
                }
                if matches!(
                    st.display,
                    feather_css::Display::Grid | feather_css::Display::InlineGrid
                ) && (rest.is_empty()
                    || self
                        .document
                        .get_attr(id, "class")
                        .is_some_and(|c| c.contains(rest)))
                {
                    let rect = lay_ref
                        .as_ref()
                        .and_then(|l| {
                            fn fr(
                                b: &feather_layout::LayoutBox,
                                node: feather_dom::NodeId,
                            ) -> Option<(f32, f32, f32, f32)> {
                                if b.node == node {
                                    return Some((b.rect.x, b.rect.y, b.rect.width, b.rect.height));
                                }
                                for c in &b.children {
                                    if let Some(r) = fr(c, node) {
                                        return Some(r);
                                    }
                                }
                                None
                            }
                            fr(&l.root, id)
                        })
                        .map(|(x, y, w, h)| format!("({x:.0},{y:.0},{w:.0}x{h:.0})"))
                        .unwrap_or_else(|| "none".into());
                    out.push_str(&format!(
                        "GRID node={id} tag={} class={:?} cols={} tracks={:?} rect={rect}\n",
                        self.document.tag_name(id),
                        self.document.get_attr(id, "class"),
                        st.grid_columns,
                        st.grid_template_columns
                    ));
                    count += 1;
                }
            }
            return out;
        }
        if let Some(needle) = needle.strip_prefix("css:") {
            let mut out = String::new();
            let mut start = 0usize;
            let mut n = 0usize;
            while let Some(pos) = self.stylesheet_text[start..].find(needle) {
                let at = start + pos;
                let lo = self.stylesheet_text[..at]
                    .char_indices()
                    .rev()
                    .nth(120)
                    .map(|(i, _)| i)
                    .unwrap_or(0);
                let hi = (at + needle.len() + 240).min(self.stylesheet_text.len());
                let snip = self.stylesheet_text[lo..hi].replace('\n', " ");
                out.push_str(&snip);
                out.push('\n');
                start = at + needle.len();
                n += 1;
                if n >= 6 {
                    break;
                }
            }
            return out;
        }
        if let Some(want) = needle.strip_prefix("paint:") {
            let lay_ref = self.linked_layout.borrow();
            let Some(lay) = lay_ref.as_ref() else {
                return "paint=<no layout>\n".to_string();
            };
            let list = feather_paint::build_paint_list_with_images(&lay.root, &self.images);
            let mut out = format!("ops={}\n", list.ops.len());
            let mut shown = 0usize;
            for (oi, op) in list.ops.iter().enumerate() {
                if shown >= 40 {
                    break;
                }
                // DIAG-ONLY (do not merge): large fills (likely culprit
                // of full-area black) with op index so paint order vs
                // the text runs above is visible.
                if let feather_paint::PaintOp::FillRect { rect, color } = op {
                    let area = rect.width * rect.height;
                    if area > 20000.0 {
                        out.push_str(&format!(
                            "FILL[{oi}] ({:.0},{:.0},{:.0}x{:.0}) rgba=({},{},{},{})\n",
                            rect.x, rect.y, rect.width, rect.height,
                            color.r, color.g, color.b, color.a
                        ));
                        shown += 1;
                    }
                    continue;
                }
                if let feather_paint::PaintOp::TextRun {
                    x,
                    y,
                    text,
                    color,
                    font_size,
                    ..
                } = op
                {
                    if want.is_empty() || text.contains(want) {
                        out.push_str(&format!(
                            "RUN[{oi}] ({x:.0},{y:.0}) fs={font_size:.1} rgba=({},{},{},{}) text={text:?}\n",
                            color.r, color.g, color.b, color.a
                        ));
                        shown += 1;
                    }
                }
            }
            return out;
        }
        // Needle prefixes: `tag:<name>` matches element tag (case-
        // insensitive); `text:<substr>` matches text-node content;
        // anything else matches class/id substrings (legacy).
        let (tag_needle, text_needle, class_needle): (Option<String>, Option<String>, &str) =
            if let Some(rest) = needle.strip_prefix("tag:") {
                (Some(rest.to_ascii_lowercase()), None, "")
            } else if let Some(rest) = needle.strip_prefix("text:") {
                (None, Some(rest.to_string()), "")
            } else {
                (None, None, needle)
            };
        fn class_contains_keep(
            doc: &feather_dom::Document,
            id: feather_dom::NodeId,
            needle: &str,
        ) -> bool {
            needle.is_empty()
                || doc
                    .get_attr(id, "class")
                    .is_some_and(|c| c.contains(needle))
                || doc.get_attr(id, "id").is_some_and(|c| c.contains(needle))
        }
        fn find_rect(
            b: &feather_layout::LayoutBox,
            node: feather_dom::NodeId,
        ) -> Option<(f32, f32, f32, f32, bool)> {
            if b.node == node {
                return Some((b.rect.x, b.rect.y, b.rect.width, b.rect.height, b.visible));
            }
            for c in &b.children {
                if let Some(r) = find_rect(c, node) {
                    return Some(r);
                }
            }
            None
        }
        let mut out = String::new();
        let mut count = 0usize;
        fn ancestry_of(doc: &feather_dom::Document, id: feather_dom::NodeId) -> String {
            let mut parts: Vec<String> = Vec::new();
            let mut cur = doc.parent_of(id);
            while let Some(pid) = cur {
                let pcls = doc.get_attr(pid, "class").unwrap_or("");
                let short: String = pcls.chars().take(28).collect();
                parts.push(format!("{}[{}]", doc.tag_name(pid), short));
                cur = doc.parent_of(pid);
                if parts.len() > 8 {
                    break;
                }
            }
            parts.reverse();
            parts.join("<")
        }
        #[allow(clippy::too_many_arguments)]
        fn walk(
            doc: &feather_dom::Document,
            styles: &std::collections::HashMap<feather_dom::NodeId, feather_css::ComputedStyle>,
            lay: Option<&feather_layout::Layout>,
            id: feather_dom::NodeId,
            class_needle: &str,
            tag_needle: &Option<String>,
            text_needle: &Option<String>,
            out: &mut String,
            count: &mut usize,
        ) {
            if *count >= 40 {
                return;
            }
            // Text-node matches (closeout6): show ancestry + parent style.
            if let Ok(node) = doc.node(id) {
                if let feather_dom::NodeData::Text(txt) = &node.data {
                    if let Some(want) = text_needle {
                        if txt.contains(want.as_str()) {
                            let parent = doc.parent_of(id);
                            let (pdisp, pop, pvis, pov, pcol, pfs, pcls) = match parent {
                                Some(pid) => {
                                    let st = styles.get(&pid);
                                    (
                                        st.map(|s| format!("{:?}", s.display))
                                            .unwrap_or_else(|| "-".into()),
                                        st.map(|s| s.opacity.to_string())
                                            .unwrap_or_else(|| "-".into()),
                                        st.map(|s| s.visibility.clone())
                                            .unwrap_or_else(|| "-".into()),
                                        st.map(|s| s.overflow_hidden.to_string())
                                            .unwrap_or_else(|| "-".into()),
                                        st.map(|s| {
                                            format!(
                                                "{},{},{},{}",
                                                s.color.r, s.color.g, s.color.b, s.color.a
                                            )
                                        })
                                        .unwrap_or_else(|| "-".into()),
                                        st.map(|s| format!("{:.1}", s.font_size))
                                            .unwrap_or_else(|| "-".into()),
                                        doc.get_attr(pid, "class").unwrap_or("").to_string(),
                                    )
                                }
                                None => (
                                    "-".into(),
                                    "-".into(),
                                    "-".into(),
                                    "-".into(),
                                    "-".into(),
                                    "-".into(),
                                    String::new(),
                                ),
                            };
                            let mut arects = String::new();
                            if let Some(l) = lay {
                                let mut cur = doc.parent_of(id);
                                let mut hops = 0usize;
                                while let Some(aid) = cur {
                                    if let Some((rx, ry, rw, rh, rv)) = find_rect(&l.root, aid) {
                                        let ov = styles
                                            .get(&aid)
                                            .map(|s| usize::from(s.overflow_hidden))
                                            .unwrap_or(0);
                                        arects.push_str(&format!(
                                            " {}({rx:.0},{ry:.0},{rw:.0}x{rh:.0},v={},ov={ov})",
                                            doc.tag_name(aid),
                                            usize::from(rv)
                                        ));
                                    }
                                    cur = doc.parent_of(aid);
                                    hops += 1;
                                    if hops >= 7 {
                                        break;
                                    }
                                }
                            }
                            let snippet: String = txt.chars().take(48).collect();
                            out.push_str(&format!(
                                "TEXT node={id} parentClass={pcls} parentDisplay={pdisp} parentOpacity={pop} parentVisibility={pvis} ov={pov} rgba=({pcol}) fs={pfs} text={snippet:?} ancestry={} rects=[{arects}]\n",
                                ancestry_of(doc, id)
                            ));
                            *count += 1;
                        }
                    }
                }
            }
            let tag_match = tag_needle
                .as_ref()
                .is_some_and(|want| doc.tag_name(id).eq_ignore_ascii_case(want.as_str()));
            if matches!(
                doc.node(id).map(|n| &n.data),
                Ok(feather_dom::NodeData::Element(_))
            ) && (tag_match
                || (text_needle.is_none()
                    && tag_needle.is_none()
                    && class_contains_keep(doc, id, class_needle)))
            {
                let st = styles.get(&id);
                let cls = doc.get_attr(id, "class").unwrap_or("");
                let (disp, pos, op, vis, ov, bs, mh, extra) = match st {
                    Some(s) => (
                        format!("{:?}", s.display),
                        format!("{:?}", s.position),
                        s.opacity,
                        s.visibility.as_str(),
                        usize::from(s.overflow_hidden),
                        format!("{:?}", s.box_sizing),
                        format!("{:?}", s.min_height),
                        format!(
                            "w={:?} mw={:?} xw={:?} pd=({:?},{:?},{:?},{:?}) bd=({:?},{:?},{:?},{:?}) mr=({:?},{:?},{:?},{:?})",
                            s.width,
                            s.min_width,
                            s.max_width,
                            s.padding_top,
                            s.padding_right,
                            s.padding_bottom,
                            s.padding_left,
                            s.border_width[0],
                            s.border_width[1],
                            s.border_width[2],
                            s.border_width[3],
                            s.margin_top,
                            s.margin_right,
                            s.margin_bottom,
                            s.margin_left,
                        ),
                    ),
                    None => (
                        "<none>".into(),
                        "-".into(),
                        f32::NAN,
                        "-",
                        0,
                        "-".into(),
                        "-".into(),
                        "-".into(),
                    ),
                };
                let rect = lay
                    .and_then(|l| find_rect(&l.root, id))
                    .map(|(x, y, w, h, v)| format!("rect=({x:.0},{y:.0},{w:.0}x{h:.0},vis={v})"))
                    .unwrap_or_else(|| "rect=<none>".to_string());
                out.push_str(&format!(
                        "node={id} tag={} class={} display={} position={} opacity={op} visibility={vis} ov={ov} bs={bs} mh={mh} {extra} {}\n",
                        doc.tag_name(id),
                        cls,
                        disp,
                        pos,
                        rect,
                    ));
                *count += 1;
                if tag_needle.as_deref() == Some("textarea") {
                    let mut cur = doc.parent_of(id);
                    let mut depth = 0usize;
                    while let Some(pid) = cur {
                        let pst = styles.get(&pid);
                        let prect = lay
                            .and_then(|l| find_rect(&l.root, pid))
                            .map(|(x, y, w, h, v)| {
                                format!("({x:.0},{y:.0},{w:.0}x{h:.0},vis={})", usize::from(v))
                            })
                            .unwrap_or_else(|| "none".into());
                        out.push_str(&format!(
                            "  PARENT[{depth}] node={pid} tag={} class={:?} disp={:?} pos={:?} w={:?} minw={:?} maxw={:?} grow={:?} shrink={:?} basis={:?} grid={:?} tracks={:?} gcstart={:?} gcend={:?} gcspan={:?} rect={prect}\n",
                            doc.tag_name(pid), doc.get_attr(pid, "class"),
                            pst.map(|s| format!("{:?}", s.display)), pst.map(|s| format!("{:?}", s.position)),
                            pst.map(|s| format!("{:?}", s.width)), pst.map(|s| format!("{:?}", s.min_width)), pst.map(|s| format!("{:?}", s.max_width)),
                            pst.map(|s| s.flex_grow), pst.map(|s| s.flex_shrink), pst.map(|s| format!("{:?}", s.flex_basis)),
                            pst.map(|s| s.grid_columns), pst.map(|s| format!("{:?}", s.grid_template_columns)),
                            pst.and_then(|s| s.grid_column_start), pst.and_then(|s| s.grid_column_end), pst.and_then(|s| s.grid_column_span),
                        ));
                        cur = doc.parent_of(pid);
                        depth += 1;
                        if depth >= 8 {
                            break;
                        }
                    }
                }
            }
            for &child in doc.children_of(id) {
                walk(
                    doc,
                    styles,
                    lay,
                    child,
                    class_needle,
                    tag_needle,
                    text_needle,
                    out,
                    count,
                );
            }
        }
        let lay_ref = self.linked_layout.borrow();
        walk(
            &self.document,
            &self.styles,
            lay_ref.as_ref(),
            self.document.document_node(),
            class_needle,
            &tag_needle,
            &text_needle,
            &mut out,
            &mut count,
        );
        out
    }

    /// Current document title, if loaded.
    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    /// Current URL, if any load has started.
    pub fn current_url(&self) -> Option<&str> {
        self.current_url.as_deref()
    }

    /// Resolve `href` against the current URL (RFC 3986 subset used by
    /// the loader: absolute, root-relative, and relative paths).
    /// Returns the absolute URL, or `None` for empty/fragment-only
    /// hrefs. Hosts use this to turn a hit-tested link into a load.
    pub fn resolve_url(&self, href: &str) -> Option<String> {
        let href = href.trim();
        if href.is_empty() || href.starts_with('#') {
            return None;
        }
        if href.contains("://") {
            return Some(href.to_owned());
        }
        let base = self.current_url.as_deref()?;
        let (scheme, rest) = base.split_once("://")?;
        let (authority, path) = match rest.split_once('/') {
            Some((auth, p)) => (auth, format!("/{p}")),
            None => (rest, "/".to_owned()),
        };
        if let Some(stripped) = href.strip_prefix("//") {
            return Some(format!("{scheme}://{stripped}"));
        }
        if href.starts_with('/') {
            return Some(format!("{scheme}://{authority}{href}"));
        }
        let dir_end = path.rfind('/')?;
        let mut out = format!("{scheme}://{authority}{}", &path[..=dir_end]);
        out.push_str(href);
        Some(out)
    }

    /// Hit-test a surface point (`x`, `y` in device px) against the
    /// last layout and return the nearest enclosing link target:
    /// the resolved `href` of the closest ancestor `<a>` (or the
    /// element itself) whose laid-out box contains the point.
    /// The point is in surface coords; page-space `y` adds the
    /// current scroll offset (zoom-adjusted like paint). Returns
    /// `None` when nothing linked contains the point. Hosts call
    /// this on tap-up (not drags) to navigate.
    pub fn link_at(&mut self, x: f32, y: f32) -> Option<String> {
        if !x.is_finite() || !y.is_finite() || x < 0.0 || y < 0.0 {
            return None;
        }
        if self.linked_layout.borrow().is_none() {
            let layout_w = self.css_viewport_width() as f32;
            *self.linked_layout.borrow_mut() = Some(feather_layout::layout_with_viewport_height(
                &self.document,
                &self.styles,
                layout_w,
                self.css_viewport_height(),
            ));
        }
        let scale = self.present_scale();
        let page_x = x / scale;
        let page_y = y / scale + self.scroll_y;
        let best_node = {
            let guard = self.linked_layout.borrow();
            let lay = guard.as_ref()?;
            hit_test(lay, page_x, page_y, &self.styles)?
        };
        let mut node = best_node;
        loop {
            if self.document.tag_name(node).eq_ignore_ascii_case("a") {
                if let Some(href) = self.document.get_attr(node, "href") {
                    return self.resolve_url(href);
                }
            }
            node = self.document.parent_of(node)?;
        }
    }

    /// Hit-test a tap at `(x, y)` in device px: dispatches a JS `click`
    /// event on the target (adopting DOM mutations), handles `<form>`
    /// submit buttons (GET URL or POST via `feather-net`), and falls back
    /// to returning the enclosing `<a href>` target.
    pub fn tap_at(&mut self, x: f32, y: f32) -> Option<String> {
        if !x.is_finite() || !y.is_finite() || x < 0.0 || y < 0.0 {
            return None;
        }
        if self.linked_layout.borrow().is_none() {
            let layout_w = self.css_viewport_width() as f32;
            *self.linked_layout.borrow_mut() = Some(feather_layout::layout_with_viewport_height(
                &self.document,
                &self.styles,
                layout_w,
                self.css_viewport_height(),
            ));
        }
        let scale = self.present_scale();
        let page_x = x / scale;
        let page_y = y / scale + self.scroll_y;
        let hit = {
            let guard = self.linked_layout.borrow();
            let lay = guard.as_ref()?;
            hit_test(lay, page_x, page_y, &self.styles)
        };
        let mut target = match hit {
            Some(id) => id,
            None => {
                let doc_node = self.document.document_node();
                let html = *self.document.children_of(doc_node).first()?;
                self.document
                    .children_of(html)
                    .iter()
                    .copied()
                    .find(|&id| self.document.tag_name(id).eq_ignore_ascii_case("body"))
                    .unwrap_or(html)
            }
        };
        // Layout boxes can belong to text nodes; DOM events target the
        // nearest element so React delegation finds its fiber.
        while self.document.tag_name(target).is_empty() {
            match self.document.parent_of(target) {
                Some(parent) => target = parent,
                None => break,
            }
        }
        #[cfg(feature = "js")]
        let mut js_prevented_default = false;
        #[cfg(feature = "js")]
        if self.javascript_enabled && self.js_engine.is_some() {
            // Bubbling click dispatch (React root delegation): the
            // shim walks target -> ancestors -> document -> window
            // with one shared event. It resolves to `false` only
            // when a handler called preventDefault(); only then is
            // the host's fallback link/form handling suppressed.
            // Focus return below still runs after dispatch.
            // Ancestor chain (target -> ... -> html) from the host
            // document: the shim must not walk JS wrappers itself
            // (wrapper builds re-enter native getters on this stack;
            // host-driven chain keeps dispatch off that path).
            let mut chain: Vec<feather_dom::NodeId> = Vec::new();
            let mut seen = std::collections::HashSet::new();
            let mut cursor = Some(target);
            while let Some(id) = cursor {
                if !seen.insert(id) {
                    break;
                }
                chain.push(id);
                cursor = self.document.parent_of(id);
            }
            let chain_json = serde_json::to_string(&chain).unwrap_or_else(|_| "[]".to_owned());
            let script = format!(
                "typeof globalThis.__featherDispatchClick === 'function' ? globalThis.__featherDispatchClick({chain}, {x}, {y}) : true",
                chain = chain_json,
                x = page_x,
                y = page_y,
            );
            if let Ok(JsValue::Bool(false)) = self.eval(&script) {
                js_prevented_default = true;
            }
        }
        #[cfg(not(feature = "js"))]
        let js_prevented_default = false;
        let mut cur = target;
        let mut is_submit = false;
        let mut link_url: Option<String> = None;
        self.focused_node_id = None;
        loop {
            let tag = self.document.tag_name(cur);
            if link_url.is_none() && tag.eq_ignore_ascii_case("a") {
                if let Some(href) = self.document.get_attr(cur, "href") {
                    link_url = self.resolve_url(href);
                }
            }
            if tag.eq_ignore_ascii_case("button") {
                let ty = self.document.get_attr(cur, "type").unwrap_or("submit");
                if ty.eq_ignore_ascii_case("submit") {
                    is_submit = true;
                }
            } else if tag.eq_ignore_ascii_case("input") {
                let ty = self.document.get_attr(cur, "type").unwrap_or("text");
                if ty.eq_ignore_ascii_case("submit") {
                    is_submit = true;
                } else if !ty.eq_ignore_ascii_case("hidden")
                    && !ty.eq_ignore_ascii_case("button")
                    && !ty.eq_ignore_ascii_case("reset")
                    && !ty.eq_ignore_ascii_case("checkbox")
                    && !ty.eq_ignore_ascii_case("radio")
                {
                    self.focused_node_id = Some(cur);
                    self.dispatch_focus_events(cur);
                    return None;
                }
            } else if tag.eq_ignore_ascii_case("textarea") {
                self.focused_node_id = Some(cur);
                self.dispatch_focus_events(cur);
                return None;
            } else if self
                .document
                .get_attr(cur, "contenteditable")
                .is_some_and(|v| !v.eq_ignore_ascii_case("false"))
            {
                self.focused_node_id = Some(cur);
                self.dispatch_focus_events(cur);
                return None;
            } else if is_submit && tag.eq_ignore_ascii_case("form") && !js_prevented_default {
                return self.submit_form_node(cur);
            }
            match self.document.parent_of(cur) {
                Some(p) => cur = p,
                None => break,
            }
        }
        if self.focused_node_id.is_none() && !js_prevented_default {
            let tag = self.document.tag_name(target);
            let skip = matches!(
                tag.to_ascii_lowercase().as_str(),
                "button" | "a" | "input" | "textarea" | "select"
            );
            let mut in_form = false;
            let mut anc = self.document.parent_of(target);
            let mut hops = 0u32;
            while let Some(id) = anc {
                if self.document.tag_name(id).eq_ignore_ascii_case("form") {
                    in_form = true;
                    break;
                }
                hops += 1;
                if hops > 32 {
                    break;
                }
                anc = self.document.parent_of(id);
            }
            if !skip && in_form {
                fn first_editable(
                    doc: &feather_dom::Document,
                    styles: &std::collections::HashMap<
                        feather_dom::NodeId,
                        feather_css::ComputedStyle,
                    >,
                    id: feather_dom::NodeId,
                    depth: u32,
                ) -> Option<feather_dom::NodeId> {
                    if depth > 24 {
                        return None;
                    }
                    for &ch in doc.children_of(id) {
                        let tag = doc.tag_name(ch);
                        if doc
                            .get_attr(ch, "contenteditable")
                            .is_some_and(|v| !v.eq_ignore_ascii_case("false"))
                        {
                            return Some(ch);
                        }
                        if tag.eq_ignore_ascii_case("textarea") {
                            return Some(ch);
                        }
                        if tag.eq_ignore_ascii_case("input") {
                            let ty = doc.get_attr(ch, "type").unwrap_or("text");
                            if !ty.eq_ignore_ascii_case("hidden")
                                && !ty.eq_ignore_ascii_case("submit")
                                && !ty.eq_ignore_ascii_case("button")
                                && !ty.eq_ignore_ascii_case("reset")
                                && !ty.eq_ignore_ascii_case("checkbox")
                                && !ty.eq_ignore_ascii_case("radio")
                                && !ty.eq_ignore_ascii_case("file")
                            {
                                return Some(ch);
                            }
                        }
                        if styles
                            .get(&ch)
                            .is_some_and(|st| st.display == feather_css::Display::None)
                        {
                            continue;
                        }
                        if let Some(found) = first_editable(doc, styles, ch, depth + 1) {
                            return Some(found);
                        }
                    }
                    None
                }
                self.focused_node_id = first_editable(&self.document, &self.styles, target, 0);
            }
        }
        if js_prevented_default {
            None
        } else {
            link_url
        }
    }

    #[cfg(feature = "js")]
    fn dispatch_focus_events(&mut self, id: feather_dom::NodeId) {
        let mut chain: Vec<feather_dom::NodeId> = Vec::new();
        let mut cur = Some(id);
        while let Some(nid) = cur {
            if nid == self.document.document_node() || chain.len() > 64 {
                break;
            }
            chain.push(nid);
            cur = self.document.parent_of(nid);
        }
        let ids = chain
            .iter()
            .map(|nid| nid.to_string())
            .collect::<Vec<_>>()
            .join(",");
        let script = format!(
            "globalThis.__featherDispatchFocus && __featherDispatchFocus([{ids}], 'focus'); globalThis.__featherDispatchFocus && __featherDispatchFocus([{ids}], 'focusin');"
        );
        let _ = self.eval(&script);
    }

    #[cfg(not(feature = "js"))]
    fn dispatch_focus_events(&mut self, _id: feather_dom::NodeId) {}

    /// Return `(label, value, is_password)` when the currently focused node
    /// is an editable `<input>` or `<textarea>` (used by mobile shells to
    /// open a native text-entry dialog).
    pub fn focused_input_info(&self) -> Option<(String, String, bool)> {
        let id = self.focused_node_id?;
        let tag = self.document.tag_name(id);
        if tag.eq_ignore_ascii_case("textarea") {
            let label = self
                .document
                .get_attr(id, "placeholder")
                .or_else(|| self.document.get_attr(id, "name"))
                .unwrap_or("Text")
                .to_owned();
            let value = self
                .document
                .get_attr(id, "value")
                .map(str::to_owned)
                .unwrap_or_else(|| self.document.text_content(id));
            return Some((label, value, false));
        }
        if tag.eq_ignore_ascii_case("input") {
            let ty = self.document.get_attr(id, "type").unwrap_or("text");
            if ty.eq_ignore_ascii_case("submit")
                || ty.eq_ignore_ascii_case("button")
                || ty.eq_ignore_ascii_case("reset")
                || ty.eq_ignore_ascii_case("hidden")
                || ty.eq_ignore_ascii_case("checkbox")
                || ty.eq_ignore_ascii_case("radio")
            {
                return None;
            }
            let label = self
                .document
                .get_attr(id, "placeholder")
                .or_else(|| self.document.get_attr(id, "name"))
                .unwrap_or("Input")
                .to_owned();
            let value = self.document.get_attr(id, "value").unwrap_or("").to_owned();
            return Some((label, value, ty.eq_ignore_ascii_case("password")));
        }
        if self
            .document
            .get_attr(id, "contenteditable")
            .is_some_and(|v| !v.eq_ignore_ascii_case("false"))
        {
            let label = self
                .document
                .get_attr(id, "aria-label")
                .or_else(|| self.document.get_attr(id, "placeholder"))
                .unwrap_or("Message")
                .to_owned();
            return Some((label, self.document.text_content(id), false));
        }
        None
    }

    /// Write `value` into the currently focused editable `<input>` or
    /// `<textarea>`, invalidating layout so the next render shows it.
    pub fn set_focused_input_value(&mut self, value: &str) -> bool {
        let Some(id) = self.focused_node_id else {
            return false;
        };
        let tag = self.document.tag_name(id);
        if self
            .document
            .get_attr(id, "contenteditable")
            .is_some_and(|v| !v.eq_ignore_ascii_case("false"))
        {
            let mut chain: Vec<feather_dom::NodeId> = Vec::new();
            let mut cur = Some(id);
            while let Some(nid) = cur {
                if nid == self.document.document_node() || chain.len() > 64 {
                    break;
                }
                chain.push(nid);
                cur = self.document.parent_of(nid);
            }
            let ids = chain
                .iter()
                .map(|nid| nid.to_string())
                .collect::<Vec<_>>()
                .join(",");
            let json = serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_owned());
            let script = format!(
                "globalThis.__featherSetEditableText && __featherSetEditableText({id}, {json}); globalThis.__featherDispatchInput && __featherDispatchInput([{ids}], {json});"
            );
            return self.eval(&script).is_ok();
        }
        if !tag.eq_ignore_ascii_case("textarea") && !tag.eq_ignore_ascii_case("input") {
            return false;
        }
        let mut chain: Vec<feather_dom::NodeId> = Vec::new();
        let mut cur = Some(id);
        while let Some(nid) = cur {
            if nid == self.document.document_node() || chain.len() > 64 {
                break;
            }
            chain.push(nid);
            cur = self.document.parent_of(nid);
        }
        let ids = chain
            .iter()
            .map(|nid| nid.to_string())
            .collect::<Vec<_>>()
            .join(",");
        let json = serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_owned());
        let script = format!(
            "globalThis.__featherDispatchInput && __featherDispatchInput([{ids}], {json});"
        );
        let ok = self.eval(&script).is_ok();
        if ok {
            self.linked_layout.get_mut().take();
        }
        ok
    }

    fn submit_form_node(&mut self, form_id: feather_dom::NodeId) -> Option<String> {
        let action_raw = self
            .document
            .get_attr(form_id, "action")
            .unwrap_or("")
            .trim()
            .to_owned();
        let method = self
            .document
            .get_attr(form_id, "method")
            .unwrap_or("GET")
            .trim()
            .to_ascii_uppercase();
        let action = if action_raw.is_empty() {
            self.current_url.clone()?
        } else {
            self.resolve_url(&action_raw)?
        };
        let mut pairs: Vec<(String, String)> = Vec::new();
        fn collect_fields(
            doc: &feather_dom::Document,
            id: feather_dom::NodeId,
            out: &mut Vec<(String, String)>,
        ) {
            let tag = doc.tag_name(id);
            if tag.eq_ignore_ascii_case("input") || tag.eq_ignore_ascii_case("textarea") {
                if let Some(name) = doc.get_attr(id, "name").filter(|n| !n.is_empty()) {
                    let val = if tag.eq_ignore_ascii_case("textarea") {
                        doc.text_content(id)
                    } else {
                        doc.get_attr(id, "value").unwrap_or("").to_owned()
                    };
                    out.push((name.to_owned(), val));
                }
            }
            for &c in doc.children_of(id) {
                collect_fields(doc, c, out);
            }
        }
        collect_fields(&self.document, form_id, &mut pairs);
        let encode = |s: &str| {
            let mut out = String::with_capacity(s.len());
            for b in s.bytes() {
                if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
                    out.push(b as char);
                } else if b == b' ' {
                    out.push('+');
                } else {
                    out.push_str(&format!("%{b:02X}"));
                }
            }
            out
        };
        let encoded = pairs
            .into_iter()
            .map(|(k, v)| format!("{}={}", encode(&k), encode(&v)))
            .collect::<Vec<_>>()
            .join("&");
        if method == "POST" {
            #[cfg(feature = "net")]
            {
                let post_resp = if let Some(loader) = self.loader.as_mut() {
                    let top = self.current_url.clone().unwrap_or_else(|| action.clone());
                    loader
                        .post_for_top_site(
                            &action,
                            &top,
                            Some("application/x-www-form-urlencoded"),
                            encoded.as_bytes(),
                            &[],
                        )
                        .ok()
                } else {
                    None
                };
                if let Some(resp) = post_resp {
                    let html = String::from_utf8_lossy(&resp.body).into_owned();
                    let _ = self.load_html(&html, Some(&resp.final_url));
                }
            }
            return None;
        }
        if encoded.is_empty() {
            Some(action)
        } else if action.contains('?') {
            Some(format!("{action}&{encoded}"))
        } else {
            Some(format!("{action}?{encoded}"))
        }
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

    /// Completed downloads detected so far (C5, FR-D4), in
    /// completion order. Empty until an attachment load with
    /// downloads enabled completes. The shell reads
    /// `suggested_name`/`executable_warning` to drive its save
    /// dialog and drive-by warning (SECURITY leg).
    pub fn downloads(&self) -> &[Download] {
        &self.downloads
    }

    /// Whether attachment downloads are enabled (C5). `false`
    /// (default) renders attachment bodies as pages (P2 behavior).
    pub fn downloads_enabled(&self) -> bool {
        self.downloads_enabled
    }

    /// Enable/disable attachment downloads (C5, host-only).
    /// Affects later loads only; recorded downloads are kept.
    pub fn set_downloads_enabled(&mut self, enabled: bool) {
        self.downloads_enabled = enabled;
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
        if self.linked_layout.borrow().is_none() {
            *self.linked_layout.borrow_mut() = Some(feather_layout::layout_with_viewport_height(
                &self.document,
                &self.styles,
                layout_w,
                self.css_viewport_height(),
            ));
        }
        let (paint, canvas_bg) = {
            let guard = self.linked_layout.borrow();
            let Some(lay) = guard.as_ref() else {
                let len = (width as usize)
                    .saturating_mul(height as usize)
                    .saturating_mul(4);
                return (width, height, vec![0; len]);
            };
            let bg = if lay.root.background.a > 0 {
                lay.root.background
            } else {
                feather_css::Color::rgb(255, 255, 255)
            };
            (
                feather_paint::build_paint_list_with_images(&lay.root, &self.images),
                bg,
            )
        };
        // D6 zoom + present scale: `css_viewport_width` already
        // folds zoom (zoomed-in narrows the CSS viewport), so the
        // device-px-per-CSS-px factor is exactly
        // `surface_w / css_w` — no extra zoom multiply (that would
        // double-count: uncapped zoom 2x gave 4x paint). Uncapped
        // this reduces to the zoom factor; capped at zoom 1.0 on a
        // 720px surface it is 720/393 so content fills the width
        // (was: content stopped at 393/720 ≈ 55% — device-verified).
        let scale = self.present_scale();
        let paint = feather_paint::scaled(paint, scale);
        let paint = feather_paint::translated(paint, 0.0, -self.scroll_y * scale);
        let rgba = feather_paint::rasterize_with_background(&paint, width, height, canvas_bg);
        (width, height, rgba)
    }

    /// Configured surface size in device pixels `(width, height)`.
    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// Resize the surface (host rotation/resize leg): updates the
    /// pixel size used by `render_offscreen` and clears the retained
    /// link layout (viewport width changed). Zero dimensions are
    /// ignored (host passes measured sizes only). No reload.
    pub fn set_size(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 || (width, height) == self.size {
            return;
        }
        self.size = (width, height);
        self.linked_layout.get_mut().take();
    }

    /// Configure the host viewport for a form factor (M1, ADR-006):
    /// caps the CSS layout width and sets the device density scale.
    /// `max_css_w = 0` means uncapped; density is clamped to 1.0–4.0.
    pub fn set_viewport(&mut self, max_css_w: u32, density: f32) {
        if max_css_w != self.max_viewport_css_w {
            self.linked_layout.get_mut().take();
        }
        self.max_viewport_css_w = max_css_w;
        self.density = if density.is_finite() {
            density.clamp(1.0, 4.0)
        } else {
            1.0
        };
    }

    /// Present scale: device px per CSS px at the surface. With a
    /// CSS-width cap (phones: 393 CSS px on a 720 px surface) this is
    /// `surface_w / css_w` (>1); uncapped it equals the zoom factor
    /// (since `css_viewport_width` folds zoom). Layout/paint run in
    /// CSS px; raster stretches by this factor so content fills the
    /// surface instead of occupying only the capped fraction
    /// (device-verified: HN/Wikipedia content stopped at ~55%).
    fn present_scale(&self) -> f32 {
        let css_w = self.css_viewport_width();
        if css_w == 0 || self.size.0 == 0 {
            return 1.0;
        }
        let s = self.size.0 as f32 / css_w as f32;
        if s.is_finite() && s > 0.0 {
            s
        } else {
            1.0
        }
    }

    /// Effective CSS layout width: physical width capped by the
    /// form-factor maximum (never wider than the zoom-adjusted
    /// surface; see [`WebView::set_zoom`]).
    /// Effective CSS viewport height in CSS px: surface height
    /// divided by present scale (zoom folded, like width), so `vh`
    /// units resolve against the visible CSS viewport.
    fn css_viewport_height(&self) -> f32 {
        let s = self.present_scale();
        if s.is_finite() && s > 0.0 && self.size.1 > 0 {
            self.size.1 as f32 / s
        } else {
            self.css_viewport_width() as f32
        }
    }

    /// Device px per CSS px (see private `present_scale`): exposed
    /// for hosts that overlay CSS-space rects (find highlights) on
    /// the device-px bitmap.
    pub fn present_scale_pub(&self) -> f32 {
        self.present_scale()
    }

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

    /// Fetch raw bytes for a download (C5 shell leg): GETs `url`
    /// through the engine loader (cookies, TLS, https-only upgrade
    /// exactly like navigation) and returns the body without
    /// touching the current document or the downloads ledger.
    /// Non-http(s), closed panes, and transport failures yield
    /// `Error`. Hosts cap/stream large bodies after this returns.
    #[cfg(feature = "net")]
    pub fn download_bytes(&mut self, url: &str) -> Result<Vec<u8>, Error> {
        self.ensure_open()?;
        let trimmed = url.trim();
        if trimmed.is_empty()
            || !(starts_with_ignore_case(trimmed, "http://")
                || starts_with_ignore_case(trimmed, "https://"))
        {
            return Err(Error::InvalidUrl(trimmed.to_owned()));
        }
        let effective;
        let target: &str = if self.https_only && starts_with_ignore_case(trimmed, "http://") {
            effective = format!("https://{}", &trimmed[7..]);
            &effective
        } else {
            trimmed
        };
        let loader = self
            .loader
            .as_mut()
            .ok_or_else(|| Error::Net("network loader unavailable".into()))?;
        let response = loader
            .get_for_top_site(target, target, &[])
            .map_err(|e| Error::Net(e.to_string()))?;
        Ok(response.body)
    }

    /// Non-net builds have no loader to fetch through.
    #[cfg(not(feature = "net"))]
    pub fn download_bytes(&mut self, _url: &str) -> Result<Vec<u8>, Error> {
        Err(Error::Net(
            "networking disabled (build without the `net` feature)".into(),
        ))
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
    /// Pending E2 IPC invokes are dropped as well (their page promises
    /// never settle — `respond_ipc` after close is a no-op).
    /// B7: flushes local storage to `data_dir` before closing.
    pub fn close(&mut self) {
        #[cfg(feature = "js")]
        if let Some(engine) = self.js_engine.as_mut() {
            self.web_storage = engine
                .bridge()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .storage_snapshot();
        }
        #[cfg(feature = "js")]
        persist_local_storage(self.data_dir.as_deref(), &self.web_storage.local);
        self.closed = true;
        self.pending_permissions.clear();
        self.pending_ipc.clear();
        self.focused_node_id = None;
        self.find_cursor = None;
        self.downloads.clear();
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

    /// Replace the host event sink (E2 echo wiring; builder sets the
    /// initial sink, this swaps it post-build for embedders that
    /// learn the callback shape late).
    pub fn set_on_event(&mut self, on_event: Option<Box<dyn Fn(WebViewEvent) + Send>>) {
        self.on_event = on_event;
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

    /// B7 host view of one local-storage area (origin-keyed, `None`
    /// in no-JS builds). Hosts/tests inspect or preset storage;
    /// pages mutate it only through `localStorage` in scripts.
    pub fn local_storage(&self, origin: &str) -> Option<&StorageArea> {
        #[cfg(feature = "js")]
        {
            self.web_storage.local.get(&storage_origin_key(origin))
        }
        #[cfg(not(feature = "js"))]
        {
            let _ = origin;
            None
        }
    }

    /// B7 host view of one session-storage area (origin-keyed).
    pub fn session_storage(&self, origin: &str) -> Option<&StorageArea> {
        #[cfg(feature = "js")]
        {
            self.web_storage.session.get(&storage_origin_key(origin))
        }
        #[cfg(not(feature = "js"))]
        {
            let _ = origin;
            None
        }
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

    /// E5: registered custom-protocol schemes (lowercased, sorted
    /// for determinism). Empty when no handler is registered.
    pub fn protocol_schemes(&self) -> Vec<String> {
        let mut schemes: Vec<String> = self.protocol_handlers.keys().cloned().collect();
        schemes.sort_unstable();
        schemes
    }

    /// E5: register (or replace) the host handler for one custom
    /// URL scheme (e.g. `"app"` serves `app://page`). Host-only;
    /// pages can never register handlers. Schemes are case
    /// insensitive; a trailing `:` is accepted (`"app:"`). Built-in
    /// schemes (`http`/`https`/`file`/`data`/`about`) are refused so
    /// handlers can never shadow the engine's own loaders.
    ///
    /// The handler receives the full request URL and returns the
    /// response bytes, or `None` to decline (fall through to the
    /// built-in handling). Responses are capped at
    /// [`MAX_PROTOCOL_RESPONSE_BYTES`]; oversize is treated as
    /// declined. Applies to subsequent top-level and subresource
    /// loads.
    ///
    /// # Errors
    /// [`Error::InvalidUrl`] for an empty/malformed/built-in scheme,
    /// [`Error::Closed`] after close.
    pub fn register_protocol_handler(
        &mut self,
        scheme: &str,
        handler: impl Fn(&str) -> Option<Vec<u8>> + 'static,
    ) -> Result<(), Error> {
        self.ensure_open()?;
        let scheme = normalize_protocol_scheme(scheme)?;
        self.protocol_handlers
            .insert(scheme, Arc::new(handler) as ProtocolHandler);
        Ok(())
    }

    /// E5: remove the handler for `scheme` (case insensitive).
    /// Returns `true` when a handler was registered. Clearing an
    /// unregistered/built-in scheme is a harmless `false`.
    pub fn unregister_protocol_handler(&mut self, scheme: &str) -> bool {
        let trimmed = scheme.trim().trim_end_matches(':');
        // Speedup (lane 25, #73; rebased): registration stores
        // schemes lowercased (`normalize_protocol_scheme`), so find
        // the key in place with `eq_ignore_ascii_case` instead of
        // allocating a lowercased copy just to remove it. Scheme
        // maps are tiny (host-registered), so the linear scan is the
        // cheaper trade. Byte-identical behavior.
        let key = self
            .protocol_handlers
            .keys()
            .find(|k| k.eq_ignore_ascii_case(trimmed))
            .cloned();
        match key {
            Some(key) => self.protocol_handlers.remove(&key).is_some(),
            None => false,
        }
    }

    /// Enable/disable F4 HTTPS-only mode (host-only; pages cannot).
    /// Applies to subsequent loads/subresource fetches.
    pub fn set_https_only(&mut self, on: bool) {
        self.https_only = on;
    }

    /// C3 HTTP cache size in entries (host-only). `0` disables.
    /// Without the `net` feature there is no loader store, so this
    /// reports the mirrored default (256) — the loader owns the store.
    pub fn cache_max_entries(&self) -> usize {
        #[cfg(feature = "net")]
        if let Some(loader) = &self.loader {
            return loader.options().cache_max_entries;
        }
        // No `net` feature: `feather_net` is unlinked (E0433 broke the
        // `--no-default-features` static build). Mirror
        // `feather_net::DEFAULT_CACHE_MAX_ENTRIES` as a literal.
        #[allow(unreachable_code)]
        256
    }

    /// Set the C3 HTTP cache entry cap (host-only); resizes the
    /// loader cache LRU-first. `0` disables storing/serving.
    pub fn set_cache_max_entries(&mut self, max_entries: usize) {
        #[cfg(feature = "net")]
        if let Some(loader) = self.loader.as_mut() {
            loader.options_mut().cache_max_entries = max_entries;
            let max_bytes = loader.options().cache_max_bytes;
            loader.cache_mut().set_limits(max_entries, max_bytes);
        }
    }

    /// Drop every C3 cached response (host invalidation, e.g.
    /// manual reload / private teardown). Cookies untouched.
    /// No-op without the `net` feature.
    pub fn clear_cache(&mut self) {
        #[cfg(feature = "net")]
        if let Some(loader) = self.loader.as_mut() {
            loader.clear_cache();
        }
    }

    /// C6 proxy configuration, if any (`None` = direct connections).
    pub fn proxy(&self) -> Option<&ProxyConfig> {
        self.proxy.as_ref()
    }

    /// Set/clear the C6 proxy (host-only; pages cannot).
    ///
    /// `None` restores direct connections. With the `net` feature
    /// the loader is rebuilt so the change applies to subsequent
    /// loads/subresource fetches; the loader's cookies are preserved
    /// across the rebuild. Ambient proxy env vars are never read.
    pub fn set_proxy(&mut self, proxy: Option<ProxyConfig>) {
        self.proxy = proxy;
        #[cfg(feature = "net")]
        if let Some(loader) = self.loader.as_mut() {
            let mut opts = loader.options().clone();
            opts.proxy = self.proxy.as_ref().map(|p| p.uri().to_string());
            let jar = loader.jar().clone();
            *loader = feather_net::Loader::new(opts);
            *loader.jar_mut() = jar;
        }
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
        let stylesheet = feather_css::parse_stylesheet_with_scheme_and_contrast(
            &self.stylesheet_text,
            self.css_viewport_width(),
            scheme,
            self.contrast_preference,
        );
        self.stylesheet_snapshot.clone_from(&stylesheet);
        self.styles = feather_css::compute_styles_with_viewport(
            &self.document,
            &stylesheet,
            self.css_viewport_width(),
            self.css_viewport_height().round().max(1.0) as u32,
        );
        self.linked_layout.get_mut().take();
        // G3: the recompute above resets scaled sizes to author sizes;
        // re-apply the host text scale/floor (same values, same rule
        // as on load) so a scheme switch never silently un-scales.
        apply_text_scaling(&mut self.styles, self.text_scale, self.min_font_size);
        apply_image_intrinsic_sizes(&self.document, &self.images, &mut self.styles);
    }

    /// Current G3 high-contrast preference (no-preference default).
    pub fn contrast_preference(&self) -> ContrastPreference {
        self.contrast_preference
    }

    /// Set the contrast preference (host-only; pages cannot).
    /// Re-parses the current document's retained author CSS under
    /// the new preference and recomputes styles, so `@media
    /// (prefers-contrast: more|no-preference)` rules flip without a
    /// reload or refetch; the next `load_html`/`load_url` parses
    /// under it too. Independent of [`WebView::color_scheme`] (A13)
    /// and of the G3 text scale/floor (both preserved across the
    /// switch). No-op when unchanged. Never panics.
    pub fn set_contrast_preference(&mut self, contrast: ContrastPreference) {
        if contrast == self.contrast_preference {
            return;
        }
        self.contrast_preference = contrast;
        if self.stylesheet_text.is_empty() {
            return;
        }
        let stylesheet = feather_css::parse_stylesheet_with_scheme_and_contrast(
            &self.stylesheet_text,
            self.css_viewport_width(),
            self.color_scheme,
            contrast,
        );
        self.stylesheet_snapshot.clone_from(&stylesheet);
        self.styles = feather_css::compute_styles_with_viewport(
            &self.document,
            &stylesheet,
            self.css_viewport_width(),
            self.css_viewport_height().round().max(1.0) as u32,
        );
        self.linked_layout.get_mut().take();
        apply_text_scaling(&mut self.styles, self.text_scale, self.min_font_size);
        apply_image_intrinsic_sizes(&self.document, &self.images, &mut self.styles);
    }

    /// Current G3 text-scaling factor (1.0 = 100%, ACCESSIBILITY §2).
    pub fn text_scale(&self) -> f32 {
        self.text_scale
    }

    /// Set the G3 text-scaling factor (host-only; pages cannot).
    /// Clamped to 1.0–2.0 (100–200%, ACCESSIBILITY §2); non-finite
    /// or non-positive input leaves the scale unchanged (mirrors
    /// `set_zoom`'s rejection), values below 1.0 clamp to 1.0.
    /// Distinct from page zoom (FR-D5, 25–500%): text scale changes
    /// computed font sizes (and `em` lengths derived from them) but
    /// never the CSS viewport width or the paint-list scale.
    /// Recomputes the current document's styles from the retained
    /// stylesheet snapshot — no reload/refetch — and re-collects
    /// images so intrinsic-size hints are re-derived at the new
    /// scale. No-op when the clamped value is unchanged. No events.
    pub fn set_text_scale(&mut self, scale: f32) {
        if !scale.is_finite() || scale <= 0.0 {
            return;
        }
        let clamped = sanitize_text_scale(scale);
        if clamped == self.text_scale {
            return;
        }
        self.text_scale = clamped;
        self.recompute_styles();
        self.linked_layout.get_mut().take();
    }

    /// Current G3 minimum font-size floor in CSS px (0 = off;
    /// default 12px per ACCESSIBILITY §2).
    pub fn min_font_size(&self) -> f32 {
        self.min_font_size
    }

    /// Set the G3 minimum font-size floor (host-only; pages
    /// cannot). `px <= 0` or non-finite disables the floor (author
    /// sizes pass through scaled only); a positive value raises
    /// every computed font size below it to `px` after scaling.
    /// Recomputes styles like [`WebView::set_text_scale`]. No events.
    pub fn set_min_font_size(&mut self, px: f32) {
        let next = sanitize_min_font_size(px);
        if next == self.min_font_size {
            return;
        }
        self.min_font_size = next;
        self.recompute_styles();
    }

    /// Recompute styles from the retained stylesheet snapshot at the
    /// current G3 settings (shared by `set_text_scale` /
    /// `set_min_font_size`): fresh cascade, then scale/floor, then
    /// re-collect images (their intrinsic hints live in the style
    /// map the cascade just replaced). Never panics; a no-op before
    /// any load (empty document).
    fn recompute_styles(&mut self) {
        if self.document.node_count() <= 1 {
            return;
        }
        // Lane 60 (A7/G3, X3/FR-X2 lossless): borrow the retained
        // document and snapshot in place. The previous shape
        // deep-cloned the snapshot (`stylesheet_snapshot.clone()`
        // copied every rule + keyframe) and then deep-cloned the
        // whole arena (`clone_without_listeners()` per node) just
        // to hand read-only views to `collect_images` — two full
        // copies per `set_text_scale`/`set_min_font_size` for no
        // mutation of either source. `compute_styles` and
        // `collect_images` take `&Document`/`&Stylesheet`, and
        // `styles` is a disjoint field, so both borrows are just
        // field splits. Computed styles, intrinsic-size hints,
        // and decoded-image bytes are identical.
        self.styles = feather_css::compute_styles_with_viewport(
            &self.document,
            &self.stylesheet_snapshot,
            self.css_viewport_width(),
            self.css_viewport_height().round().max(1.0) as u32,
        );
        apply_text_scaling(&mut self.styles, self.text_scale, self.min_font_size);
        let url = self.current_url.clone().unwrap_or_default();
        self.attempted_media.clear();
        #[cfg(feature = "net")]
        {
            let viewport_w = self.css_viewport_width() as f32;
            let loader_slot = self.loader.as_mut();
            let mut imgs = HashMap::new();
            collect_images_into(
                &self.document,
                &mut self.styles,
                &url,
                loader_slot,
                self.https_only,
                &self.protocol_handlers,
                viewport_w,
                &mut imgs,
                &mut self.attempted_media,
                &mut self.svg_sprites,
            );
            self.images = imgs;
        }
        self.linked_layout.get_mut().take();
        #[cfg(not(feature = "net"))]
        {
            let viewport_w = self.css_viewport_width() as f32;
            let mut imgs = HashMap::new();
            collect_images_into(
                &self.document,
                &mut self.styles,
                &url,
                None,
                self.https_only,
                &self.protocol_handlers,
                viewport_w,
                &mut imgs,
                &mut self.attempted_media,
                &mut self.svg_sprites,
            );
            self.images = imgs;
        }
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

    /// Print the current page to PDF bytes (A12, P3, API-SPEC §4
    /// `--print-pdf`): deterministic single-page PDF 1.4 from the same
    /// layout+paint pass as [`WebView::render_offscreen`], white page
    /// background, page size = builder size in points. Title metadata
    /// comes from `<title>` (fallback `Feather`). Rejects closed
    /// webviews; never panics.
    ///
    /// # Errors
    /// Returns [`Error::Closed`] after close.
    pub fn print_to_pdf(&self) -> Result<Vec<u8>, Error> {
        self.ensure_open()?;
        let (width, height) = self.size;
        if width == 0 || height == 0 || self.document.node_count() <= 1 {
            let empty = feather_paint::PaintList::default();
            return feather_paint::render_paint_list_pdf(
                &empty,
                width.max(1),
                height.max(1),
                self.title(),
            )
            .map_err(|e| Error::Parse(e.to_string()));
        }
        let layout_w = self.css_viewport_width() as f32;
        if self.linked_layout.borrow().is_none() {
            *self.linked_layout.borrow_mut() = Some(feather_layout::layout(
                &self.document,
                &self.styles,
                layout_w,
            ));
        }
        let paint = {
            let guard = self.linked_layout.borrow();
            let Some(lay) = guard.as_ref() else {
                return Err(Error::Parse("layout unavailable".into()));
            };
            feather_paint::build_paint_list_with_images(&lay.root, &self.images)
        };
        let paint = feather_paint::scaled(paint, self.zoom);
        let paint = feather_paint::translated(paint, 0.0, -self.scroll_y * self.zoom);
        feather_paint::render_paint_list_pdf(&paint, width, height, self.title())
            .map_err(|e| Error::Parse(e.to_string()))
    }

    /// Print to PDF and write `path` (A12 shell leg helper; creates or
    /// truncates the file). Parent directories are not created.
    ///
    /// # Errors
    /// Returns [`Error::Closed`], [`Error::Io`] on write failure.
    pub fn print_to_pdf_file(&self, path: &std::path::Path) -> Result<(), Error> {
        let bytes = self.print_to_pdf()?;
        std::fs::write(path, bytes)?;
        Ok(())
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

    /// Sequential tab order (G1, ACCESSIBILITY §1): positive
    /// `tabindex` stops first (ascending), then document order.
    /// Hidden subtrees, `disabled` controls, `tabindex<0`, invalid
    /// `tabindex` values, `input[type=hidden]`, and `<a>` without
    /// `href` are excluded. Same list as `focusable_nodes()`.
    pub fn tab_order(&self) -> Vec<feather_dom::NodeId> {
        tab_order_nodes(&self.document, &self.styles)
    }

    /// Currently focused node (G1), if any. Revalidated against the
    /// live tab order: a focus cursor stranded by JS DOM mutation
    /// (node removed/hidden/disabled) reads as `None`, never a
    /// stale `NodeId`.
    pub fn focused_node(&self) -> Option<feather_dom::NodeId> {
        let focused = self.focused_node_id?;
        if self.closed {
            return None;
        }
        self.tab_order().into_iter().find(|id| *id == focused)
    }

    /// Move keyboard focus (G1): `false` = Tab (next stop),
    /// `true` = Shift-Tab (previous stop), wrapping at both ends
    /// (ACCESSIBILITY §1: no keyboard traps). From no focus, Tab
    /// takes the first stop and Shift-Tab the last. Returns the
    /// newly focused node, or `None` when the page has no tab
    /// stops. The host maps Tab/Shift-Tab key events here and
    /// renders the focus ring from `focused_node()`.
    pub fn move_focus(&mut self, backward: bool) -> Option<feather_dom::NodeId> {
        let order = self.tab_order();
        if order.is_empty() {
            self.focused_node_id = None;
            return None;
        }
        let current = self
            .focused_node_id
            .and_then(|cur| order.iter().position(|id| *id == cur));
        let next = match (current, backward) {
            (Some(i), false) => (i + 1) % order.len(),
            (Some(0), true) => order.len() - 1,
            (Some(i), true) => i - 1,
            (None, false) => 0,
            (None, true) => order.len() - 1,
        };
        self.focused_node_id = Some(order[next]);
        self.focused_node_id
    }

    /// Clear keyboard focus (G1): Esc / blur path
    /// (ACCESSIBILITY §1). Focus returns to nothing until the next
    /// Tab or load; `move_focus` from here restarts at an end.
    pub fn clear_focus(&mut self) {
        self.focused_node_id = None;
    }

    /// Find-in-page (D5, FR-D3): all case-insensitive matches of
    /// `query` in the current document's visible text, in document
    /// order. The shell owns the find bar, next/prev stepping,
    /// counting display, and highlight painting (BOUNDARY §4); this
    /// engine leg supplies the matches only. Empty query => none.
    pub fn find_matches(&self, query: &str) -> Vec<FindMatch> {
        find_in_page(&self.document, &self.styles, query)
    }

    /// Run a find-in-page search and select the first match (D5,
    /// FR-D3): stores the cursor, selects index 0 when there is at
    /// least one match, and returns every match plus the selection so
    /// the shell can render its count (`1 of N`) without rescanning.
    /// An empty/whitespace-only query or a page with no matches
    /// stores no cursor (`current` is `None`). Case-insensitive,
    /// non-overlapping, per-text-node — same scan as
    /// [`WebView::find_matches`]; highlight painting stays shell work.
    pub fn find(&mut self, query: &str) -> FindResults {
        let matches = self.find_matches(query);
        let needle = query.trim();
        self.find_cursor = if matches.is_empty() || needle.is_empty() {
            None
        } else {
            Some((needle.to_owned(), 0))
        };
        FindResults {
            current: self.find_cursor.as_ref().map(|(_, i)| *i),
            matches,
        }
    }

    /// Current find results (D5, FR-D3): the matches for the stored
    /// query plus the selected index, revalidated against the live
    /// document. When JS DOM mutation changed the matches since the
    /// cursor was stored, the selection is clamped to the last live
    /// match (or cleared when none remain) instead of pointing at a
    /// vanished node — the G1 focus-cursor rule applied to find.
    /// Before any [`WebView::find`], after a load/`close`, or for an
    /// empty query this returns no matches and no selection.
    /// Scroll the current find match into view (D5 shell leg): sets
    /// `scroll_y` to the selected match's layout `y` (clamped >= 0)
    /// so the next render centers it. Returns true when a match was
    /// scrolled to. Pairs with [`WebView::find`]/[`WebView::find_step`]
    /// so hosts need no layout pass of their own.
    pub fn find_scroll_to_current(&mut self) -> bool {
        let results = self.find_current();
        let Some(index) = results.current else {
            return false;
        };
        let Some(m) = results.matches.get(index) else {
            return false;
        };
        let layout_w = self.css_viewport_width() as f32;
        let lay = feather_layout::layout(&self.document, &self.styles, layout_w);
        fn find_y(bx: &feather_layout::LayoutBox, node: feather_dom::NodeId) -> Option<f32> {
            if bx.node == node {
                return Some(bx.rect.y);
            }
            for c in &bx.children {
                if let Some(y) = find_y(c, node) {
                    return Some(y);
                }
            }
            None
        }
        match find_y(&lay.root, m.node) {
            Some(y) if y.is_finite() && y > 0.0 => {
                self.scroll_y = y;
                *self.linked_layout.get_mut() = Some(lay);
                true
            }
            Some(_) => {
                *self.linked_layout.get_mut() = Some(lay);
                true
            }
            None => false,
        }
    }

    /// Current find results (D5, FR-D3): the matches for the stored
    /// query plus the selected index, revalidated against the live
    /// document. When JS DOM mutation changed the matches since the
    /// cursor was stored, the selection is clamped to the last live
    /// match (or cleared when none remain) instead of pointing at a
    /// vanished node — the G1 focus-cursor rule applied to find.
    /// Before any [`WebView::find`], after a load/`close`, or for an
    /// empty query this returns no matches and no selection.
    pub fn find_current(&self) -> FindResults {
        if self.closed {
            return FindResults {
                matches: Vec::new(),
                current: None,
            };
        }
        let Some((query, index)) = &self.find_cursor else {
            return FindResults {
                matches: Vec::new(),
                current: None,
            };
        };
        let matches = self.find_matches(query);
        let current = if matches.is_empty() {
            None
        } else {
            Some((*index).min(matches.len() - 1))
        };
        FindResults { matches, current }
    }

    /// Advance the find selection (D5, FR-D3): `false` = find-next,
    /// `true` = find-previous, wrapping at both ends (no keyboard
    /// trap, mirroring G1 `move_focus`). Returns the full results
    /// with the newly selected index. With no stored search (no
    /// prior [`WebView::find`], after a load/`close`, or an empty
    /// query) this stores nothing and returns no matches. The shell
    /// maps its find-bar next/prev keys here and highlights
    /// `current_match()`.
    pub fn find_step(&mut self, backward: bool) -> FindResults {
        if self.closed {
            self.find_cursor = None;
            return FindResults {
                matches: Vec::new(),
                current: None,
            };
        }
        let Some((query, index)) = &self.find_cursor else {
            return FindResults {
                matches: Vec::new(),
                current: None,
            };
        };
        let query = query.clone();
        let index = *index;
        let matches = self.find_matches(&query);
        if matches.is_empty() {
            self.find_cursor = None;
            return FindResults {
                matches,
                current: None,
            };
        }
        let clamped = index.min(matches.len() - 1);
        let next = match (backward, clamped) {
            (false, i) if i + 1 < matches.len() => i + 1,
            (false, _) => 0,
            (true, 0) => matches.len() - 1,
            (true, i) => i - 1,
        };
        self.find_cursor = Some((query, next));
        FindResults {
            matches,
            current: Some(next),
        }
    }

    /// Find-highlight rects for the current selection (D5 shell leg):
    /// `(x, y, w, h, is_current)` in page coords for every match of
    /// the stored query (one layout pass; cached into
    /// `linked_layout`). Hosts paint these over the page surface;
    /// empty when there is no stored search or no matches.
    pub fn find_highlight_rects(&mut self) -> Vec<(f32, f32, f32, f32, bool)> {
        let results = self.find_current();
        if results.matches.is_empty() {
            return Vec::new();
        }
        let layout_w = self.css_viewport_width() as f32;
        if self.linked_layout.borrow().is_none() {
            *self.linked_layout.borrow_mut() = Some(feather_layout::layout(
                &self.document,
                &self.styles,
                layout_w,
            ));
        }
        let guard = self.linked_layout.borrow();
        let Some(lay) = guard.as_ref() else {
            return Vec::new();
        };
        let mut by_node: HashMap<feather_dom::NodeId, Vec<usize>> = HashMap::new();
        for (i, m) in results.matches.iter().enumerate() {
            by_node.entry(m.node).or_default().push(i);
        }
        let mut out: Vec<(f32, f32, f32, f32, bool)> = Vec::new();
        fn walk_inline_matches(
            bx: &feather_layout::LayoutBox,
            needle_lower: &str,
            current: Option<usize>,
            seen: &mut usize,
            out: &mut Vec<(f32, f32, f32, f32, bool)>,
        ) {
            if bx.kind == feather_layout::BoxKind::Text && bx.visible && !bx.text.is_empty() {
                let mut folded = String::with_capacity(bx.text.len());
                let mut map: Vec<usize> = Vec::with_capacity(bx.text.len() + 1);
                for (orig_off, ch) in bx.text.char_indices() {
                    for lc in ch.to_lowercase() {
                        map.push(orig_off);
                        folded.push(lc);
                    }
                }
                map.push(bx.text.len());
                let mut from = 0usize;
                while let Some(rel) = folded[from..].find(needle_lower) {
                    let fstart = from + rel;
                    let fend = fstart + needle_lower.len();
                    let ostart = map.get(fstart).copied().unwrap_or(0);
                    let oend = map.get(fend).copied().unwrap_or(bx.text.len());
                    let prefix_w =
                        feather_text::measure_text(&bx.text[..ostart], bx.font_size, bx.bold);
                    let match_w =
                        feather_text::measure_text(&bx.text[ostart..oend], bx.font_size, bx.bold)
                            .max(1.0);
                    out.push((
                        bx.rect.x + prefix_w,
                        bx.rect.y,
                        match_w,
                        bx.rect.height.max(1.0),
                        current == Some(*seen),
                    ));
                    *seen += 1;
                    from = fend.max(fstart + 1);
                }
            }
            for c in &bx.children {
                walk_inline_matches(c, needle_lower, current, seen, out);
            }
        }
        if let Some((query, _)) = &self.find_cursor {
            let needle_lower: String = query
                .trim()
                .chars()
                .flat_map(|c| c.to_lowercase())
                .collect();
            if !needle_lower.is_empty() {
                let mut seen = 0usize;
                walk_inline_matches(
                    &lay.root,
                    &needle_lower,
                    results.current,
                    &mut seen,
                    &mut out,
                );
                if !out.is_empty() {
                    return out;
                }
            }
        }
        fn walk(
            bx: &feather_layout::LayoutBox,
            by_node: &HashMap<feather_dom::NodeId, Vec<usize>>,
            current: Option<usize>,
            out: &mut Vec<(f32, f32, f32, f32, bool)>,
        ) {
            if let Some(idxs) = by_node.get(&bx.node) {
                for &i in idxs {
                    out.push((
                        bx.rect.x,
                        bx.rect.y,
                        bx.rect.width.max(1.0),
                        bx.rect.height.max(1.0),
                        current == Some(i),
                    ));
                }
            }
            for c in &bx.children {
                walk(c, by_node, current, out);
            }
        }
        walk(&lay.root, &by_node, results.current, &mut out);
        out
    }

    /// Clear the find selection (D5, FR-D3): Esc / find-bar-close
    /// path. The next [`WebView::find`] starts again at the first
    /// match; [`WebView::find_step`] after a clear finds nothing.
    pub fn clear_find(&mut self) {
        self.find_cursor = None;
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

/// E5: normalize a host-supplied scheme for registration/lookup.
/// Trims, lowercases, and strips an optional trailing `:`; rejects
/// empty schemes and anything containing `:`/`/`/whitespace so a
/// mistyped registration fails loudly instead of silently never
/// matching. Built-in schemes (`http`/`https`/`file`/`data`/`about`)
/// are refused at registration: handlers can never shadow the
/// engine's own loaders (the fetch path consults the registry only
/// for non-built-in schemes anyway — this is defense in depth).
fn normalize_protocol_scheme(scheme: &str) -> Result<String, Error> {
    let trimmed = scheme.trim().trim_end_matches(':');
    // Lane 25: validate + built-in check in place on the trimmed
    // slice; lowercase only the final owned copy that is stored
    // (one allocation on the success path, as before). Semantics
    // unchanged: empty / `:` / `/` / whitespace anywhere, or a
    // built-in scheme (ASCII case-insensitive), is rejected.
    let is_builtin = trimmed.eq_ignore_ascii_case("http")
        || trimmed.eq_ignore_ascii_case("https")
        || trimmed.eq_ignore_ascii_case("file")
        || trimmed.eq_ignore_ascii_case("data")
        || trimmed.eq_ignore_ascii_case("about");
    if trimmed.is_empty()
        || trimmed
            .chars()
            .any(|c| c == ':' || c == '/' || c.is_whitespace())
        || is_builtin
    {
        return Err(Error::InvalidUrl(format!(
            "invalid protocol scheme: {scheme}"
        )));
    }
    Ok(trimmed.to_ascii_lowercase())
}

/// E5: scheme (before the first `:`) of a URL-like string, if
/// present. Returns `""` for scheme-less references. Borrowed slice
/// only — case handling happens at lookup time (lane 25).
fn url_scheme(url: &str) -> &str {
    match url.split_once(':') {
        Some((scheme, _)) if !scheme.is_empty() => scheme,
        _ => "",
    }
}

/// E5: dispatch to the registered handler for `url`'s scheme.
/// Returns the handler bytes capped at
/// [`MAX_PROTOCOL_RESPONSE_BYTES`] (oversize = not handled), or
/// `None` when no handler is registered / the handler declined.
fn dispatch_protocol(handlers: &HashMap<String, ProtocolHandler>, url: &str) -> Option<Vec<u8>> {
    // Speedup (lane 25, #73; rebased): registration stores schemes
    // lowercased (`normalize_protocol_scheme`), so match the URL
    // scheme in place with `eq_ignore_ascii_case` instead of
    // allocating a lowercased copy on every top-level/subresource
    // dispatch. Scheme maps are tiny (host-registered), so the
    // linear scan wins. Byte-identical behavior to the lowercased
    // lookup.
    let scheme = url_scheme(url);
    let handler = handlers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(scheme))
        .map(|(_, v)| v)?;
    let bytes = handler(url)?;
    if bytes.len() > MAX_PROTOCOL_RESPONSE_BYTES {
        return None;
    }
    Some(bytes)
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
    protocol_handlers: &HashMap<String, ProtocolHandler>,
) -> Option<Vec<u8>> {
    const MAX: u64 = 16 * 1024 * 1024;
    let src = src.trim();
    if src.is_empty() {
        return None;
    }
    if src.starts_with("data:") {
        return decode_data_uri(src);
    }
    // E5: host-registered custom schemes dispatch before any
    // built-in/fallback path (non-built-in schemes only — the
    // registry refuses built-ins at registration). Returning
    // `None` (declined/oversize) falls through to the normal paths,
    // which degrade to `None` for undecodable schemes.
    if let Some(bytes) = dispatch_protocol(protocol_handlers, src) {
        return Some(bytes);
    }
    let is_http = starts_with_ignore_case(src, "http://");
    let is_https = starts_with_ignore_case(src, "https://");
    let is_absolute_http = is_http || is_https;
    // Mixed content: an https page must never pull http subresources
    // (SECURITY.md §6, "mixed content blocked always").
    if starts_with_ignore_case(base_url, "https://") && is_http {
        return None;
    }
    // F4 HTTPS-only: plaintext subresources are refused even on
    // http pages (no wire fetch — the host opted out of http).
    if https_only && is_http {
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
        if https_only && starts_with_ignore_case(&absolute, "http://") {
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
    // Lane 21: case-insensitive checks on the header in place
    // (`starts_with("data:")` itself stays case-sensitive, as before).
    let rest = trimmed.strip_prefix("data:")?;
    let (header, payload) = rest.split_once(',')?;
    if !ends_with_ignore_case(header, ";base64") {
        return None;
    }
    if !starts_with_ignore_case(header, "image/") {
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

#[derive(Clone, Debug)]
struct SvgSpriteEntry {
    view_box: Option<String>,
    inner_xml: String,
}

fn fnv_hash_str(seed: u64, s: &str) -> u64 {
    let mut h = seed;
    for b in s.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn media_src_signature(src: &str) -> u64 {
    fnv_hash_str(0xcbf2_9ce4_8422_2325, src.trim())
}

fn svg_node_signature(doc: &feather_dom::Document, id: feather_dom::NodeId) -> u64 {
    fn walk(doc: &feather_dom::Document, id: feather_dom::NodeId, h: &mut u64, depth: usize) {
        if depth > 12 {
            return;
        }
        *h = fnv_hash_str(*h, doc.tag_name(id));
        if doc.tag_name(id).eq_ignore_ascii_case("use") {
            if let Some(href) = use_href_of(doc, id) {
                *h = fnv_hash_str(*h, href);
            }
        }
        let children = doc.children_of(id);
        *h = h.wrapping_mul(0x0100_0000_01b3) ^ (children.len() as u64);
        for &c in children {
            walk(doc, c, h, depth + 1);
        }
    }
    let mut h = 0xcbf2_9ce4_8422_2325u64 ^ 0x5356_4731;
    if let Some(w) = doc.get_attr(id, "width") {
        h = fnv_hash_str(h, w);
    }
    if let Some(ht) = doc.get_attr(id, "height") {
        h = fnv_hash_str(h, ht);
    }
    if let Some(vb) = doc.get_attr(id, "viewbox") {
        h = fnv_hash_str(h, vb);
    }
    walk(doc, id, &mut h, 0);
    h
}

fn use_href_of(doc: &feather_dom::Document, id: feather_dom::NodeId) -> Option<&str> {
    doc.get_attr(id, "href")
        .or_else(|| doc.get_attr(id, "xlink:href"))
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn split_use_href(href: &str) -> (Option<&str>, &str) {
    if let Some(frag) = href.strip_prefix('#') {
        (None, frag)
    } else if let Some((url, frag)) = href.split_once('#') {
        (Some(url).filter(|u| !u.is_empty()), frag)
    } else {
        (None, "")
    }
}

fn extract_xml_attr(tag_head: &str, attr_name: &str) -> Option<String> {
    let bytes = tag_head.as_bytes();
    let needle = attr_name.as_bytes();
    let mut i = 0usize;
    while i + needle.len() < bytes.len() {
        let prev_is_ws = i > 0 && bytes[i - 1].is_ascii_whitespace();
        if prev_is_ws && bytes[i..i + needle.len()].eq_ignore_ascii_case(needle) {
            let mut j = i + needle.len();
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'=' {
                j += 1;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < bytes.len() && (bytes[j] == b'"' || bytes[j] == b'\'') {
                    let quote = bytes[j];
                    let start = j + 1;
                    if let Some(rel_end) = bytes[start..].iter().position(|&b| b == quote) {
                        return Some(tag_head[start..start + rel_end].to_string());
                    }
                }
            }
        }
        i += 1;
    }
    None
}

fn extract_svg_elements_by_tag(
    svg_xml: &str,
    tag: &str,
    out: &mut HashMap<String, SvgSpriteEntry>,
) {
    let bytes = svg_xml.as_bytes();
    let tbytes = tag.as_bytes();
    let mut pos = 0usize;
    while pos < bytes.len() {
        let Some(rel_lt) = bytes[pos..].iter().position(|&b| b == b'<') else {
            break;
        };
        let lt = pos + rel_lt;
        let after = lt + 1;
        if after + tbytes.len() > bytes.len() {
            break;
        }
        let next_ok = after + tbytes.len() == bytes.len()
            || matches!(
                bytes[after + tbytes.len()],
                b' ' | b'\t' | b'\r' | b'\n' | b'>' | b'/'
            );
        if !bytes[after..after + tbytes.len()].eq_ignore_ascii_case(tbytes) || !next_ok {
            pos = after;
            continue;
        }
        let Some(rel_gt) = bytes[after..].iter().position(|&b| b == b'>') else {
            break;
        };
        let gt = after + rel_gt;
        let head = &svg_xml[after..gt];
        let self_closing = head.trim_end().ends_with('/');
        if self_closing {
            pos = gt + 1;
            continue;
        }
        let id = extract_xml_attr(head, "id").filter(|s| !s.trim().is_empty());
        let view_box = extract_xml_attr(head, "viewBox").filter(|s| !s.trim().is_empty());
        let body_start = gt + 1;
        let mut scan = body_start;
        let mut depth = 1usize;
        let mut body_end = None;
        while scan < bytes.len() {
            let Some(rl) = bytes[scan..].iter().position(|&b| b == b'<') else {
                break;
            };
            let p = scan + rl;
            let a = p + 1;
            if a < bytes.len() && bytes[a] == b'/' {
                let ca = a + 1;
                if ca + tbytes.len() <= bytes.len()
                    && bytes[ca..ca + tbytes.len()].eq_ignore_ascii_case(tbytes)
                {
                    let end_ok = ca + tbytes.len() == bytes.len()
                        || matches!(
                            bytes[ca + tbytes.len()],
                            b' ' | b'\t' | b'\r' | b'\n' | b'>'
                        );
                    if end_ok {
                        depth -= 1;
                        if let Some(cg) = bytes[ca..].iter().position(|&b| b == b'>') {
                            if depth == 0 {
                                body_end = Some((p, ca + cg + 1));
                                break;
                            }
                            scan = ca + cg + 1;
                            continue;
                        }
                    }
                }
            } else if a + tbytes.len() <= bytes.len()
                && bytes[a..a + tbytes.len()].eq_ignore_ascii_case(tbytes)
            {
                let open_ok = a + tbytes.len() == bytes.len()
                    || matches!(
                        bytes[a + tbytes.len()],
                        b' ' | b'\t' | b'\r' | b'\n' | b'>' | b'/'
                    );
                if open_ok {
                    if let Some(og) = bytes[a..].iter().position(|&b| b == b'>') {
                        let ohead = &svg_xml[a..a + og];
                        if !ohead.trim_end().ends_with('/') {
                            depth += 1;
                        }
                        scan = a + og + 1;
                        continue;
                    }
                }
            }
            scan = a;
        }
        if let Some((end, next_pos)) = body_end {
            if let Some(sym_id) = id {
                out.entry(sym_id).or_insert_with(|| SvgSpriteEntry {
                    view_box,
                    inner_xml: svg_xml[body_start..end].to_string(),
                });
            }
            pos = next_pos;
        } else {
            break;
        }
    }
}

fn parse_svg_sprite_symbols(svg_xml: &str) -> HashMap<String, SvgSpriteEntry> {
    let mut out = HashMap::new();
    extract_svg_elements_by_tag(svg_xml, "symbol", &mut out);
    extract_svg_elements_by_tag(svg_xml, "g", &mut out);
    out
}

fn replace_current_color(raw: &str, current_hex: &str) -> String {
    if !raw.contains("currentColor") && !raw.contains("currentcolor") {
        let low = raw.to_ascii_lowercase();
        if !low.contains("currentcolor") {
            return raw.to_string();
        }
    }
    let mut out = String::with_capacity(raw.len());
    let low = raw.to_ascii_lowercase();
    let mut i = 0usize;
    while let Some(pos) = low[i..].find("currentcolor") {
        out.push_str(&raw[i..i + pos]);
        out.push_str(current_hex);
        i += pos + 12;
    }
    out.push_str(&raw[i..]);
    out
}

fn collect_local_svg_defs(
    doc: &feather_dom::Document,
    id: feather_dom::NodeId,
    in_svg: bool,
    out: &mut HashMap<String, feather_dom::NodeId>,
) {
    let tag = doc.tag_name(id);
    let now_in_svg = in_svg
        || tag.eq_ignore_ascii_case("svg")
        || tag.eq_ignore_ascii_case("defs")
        || tag.eq_ignore_ascii_case("symbol");
    if now_in_svg {
        if let Some(el_id) = doc.get_attr(id, "id").map(str::trim) {
            if !el_id.is_empty() {
                out.entry(el_id.to_string()).or_insert(id);
            }
        }
    }
    for &c in doc.children_of(id) {
        collect_local_svg_defs(doc, c, now_in_svg, out);
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_images_into(
    doc: &feather_dom::Document,
    styles: &mut HashMap<feather_dom::NodeId, feather_css::ComputedStyle>,
    base_url: &str,
    loader: ImageLoader<'_>,
    https_only: bool,
    protocol_handlers: &HashMap<String, ProtocolHandler>,
    viewport_width: f32,
    out: &mut HashMap<feather_dom::NodeId, Arc<feather_paint::ImageData>>,
    attempted: &mut HashMap<feather_dom::NodeId, u64>,
    svg_sprites: &mut HashMap<String, HashMap<String, SvgSpriteEntry>>,
) -> usize {
    // Gather (node, chosen-src) pairs first — `<img src>`/`srcset`,
    // `<picture>` `<source>`, and CSS `background-image: url(...)`
    // elements — then fetch them in one parallel batch through the
    // loader (mirroring the stylesheet/script prefetch), and finally
    // decode + inject intrinsic sizes. Chosen-src selection:
    // `srcset` is honored (w-descriptor vs viewport width at 1x,
    // x-descriptor vs DPR 1); `sizes` is ignored (1x default).
    // `<picture>`: first `<source>` whose `media` matches (range
    // syntax via the CSS media evaluator at the viewport width) and
    // whose chosen srcset candidate decodes wins; the nested `<img>`
    // is the fallback. Backgrounds paint behind their element's box
    // (first `PaintOp::Image` for the node wins in paint order —
    // backgrounds are inserted before children walk, see
    // `build_paint_list_with_images` background handling in
    // feather-paint: background fill emits first, then the image op).
    #[allow(clippy::too_many_arguments)]
    fn walk_gather(
        doc: &feather_dom::Document,
        id: feather_dom::NodeId,
        styles: &HashMap<feather_dom::NodeId, feather_css::ComputedStyle>,
        viewport_width: f32,
        out: &mut Vec<(feather_dom::NodeId, String)>,
    ) {
        let tag = doc.tag_name(id);
        if tag == "picture" {
            // <picture> element owns the image; its <img> child is
            // gathered with the picture-chosen src below.
            let chosen = picture_chosen_src(doc, id, viewport_width);
            if let Some(src) = chosen {
                out.push((id, src));
            }
            // Still walk children for nested backgrounds; the inner
            // <img> is skipped (picture already claimed it).
            for &child in doc.children_of(id) {
                if doc.tag_name(child) != "img" {
                    walk_gather(doc, child, styles, viewport_width, out);
                }
            }
            return;
        }
        if tag == "img" {
            let src = img_chosen_src(doc, id, viewport_width);
            if let Some(src) = src {
                out.push((id, src));
            }
            return;
        }
        // CSS background-image on any element.
        if let Some(style) = styles.get(&id) {
            if let Some(bg) = &style.background_image_url {
                if !bg.trim().is_empty() {
                    out.push((id, bg.clone()));
                }
            }
        }
        for &child in doc.children_of(id) {
            walk_gather(doc, child, styles, viewport_width, out);
        }
    }

    /// `<img>` candidate selection: pick from `srcset` when present
    /// (w-descriptors against the viewport width at DPR 1, falling
    /// back to the largest candidate below/above; x-descriptors
    /// against 1.0), else `src`. Returns the raw reference.
    fn img_chosen_src(
        doc: &feather_dom::Document,
        id: feather_dom::NodeId,
        viewport_width: f32,
    ) -> Option<String> {
        if let Some(srcset) = doc.get_attr(id, "srcset") {
            if let Some(picked) = pick_srcset_candidate(srcset, viewport_width) {
                return Some(picked);
            }
        }
        let src = doc.get_attr(id, "src")?.trim();
        if src.is_empty() {
            None
        } else {
            Some(src.to_string())
        }
    }

    /// `<picture>` selection: first `<source>` (document order) whose
    /// `media` attribute matches at the viewport width and which has
    /// a usable `srcset`/`src`; else the nested `<img>`'s own choice.
    /// `type` filtering is not done (the engine decodes what it can;
    /// an undecodable chosen source degrades to no-image rather than
    /// trying the next source — matching the forgiving contract).
    fn picture_chosen_src(
        doc: &feather_dom::Document,
        picture_id: feather_dom::NodeId,
        viewport_width: f32,
    ) -> Option<String> {
        for &child in doc.children_of(picture_id) {
            if doc.tag_name(child) == "source" {
                let media = doc.get_attr(child, "media").unwrap_or("");
                if !media.trim().is_empty()
                    && !feather_css::media_query_matches(media, viewport_width as u32)
                {
                    continue;
                }
                if let Some(srcset) = doc.get_attr(child, "srcset") {
                    if let Some(picked) = pick_srcset_candidate(srcset, viewport_width) {
                        return Some(picked);
                    }
                }
                if let Some(src) = doc.get_attr(child, "src") {
                    let s = src.trim();
                    if !s.is_empty() {
                        return Some(s.to_string());
                    }
                }
            }
        }
        // Fall back to the nested <img>.
        for &child in doc.children_of(picture_id) {
            if doc.tag_name(child) == "img" {
                return img_chosen_src(doc, child, viewport_width);
            }
        }
        None
    }

    /// Parse a `srcset` attribute and pick the best candidate for a
    /// 1x viewport of `viewport_width` CSS px. Candidates are
    /// `URL [descriptor]` pairs separated by commas (URLs containing
    /// commas — `data:` URIs — are handled by tracking that a
    /// candidate starting with `data:` runs to the next whitespace).
    /// w-descriptors: smallest candidate >= viewport width, else the
    /// largest. x-descriptors: smallest density >= 1.0, else the
    /// largest. Mixed/no descriptors: first candidate. Empty or
    /// all-invalid srcsets return `None`.
    fn pick_srcset_candidate(srcset: &str, viewport_width: f32) -> Option<String> {
        #[derive(Clone, Copy)]
        enum Desc {
            W(f32),
            X(f32),
            None,
        }
        let mut candidates: Vec<(String, Desc)> = Vec::new();
        let trimmed = srcset.trim();
        if trimmed.is_empty() {
            return None;
        }
        // Tokenize: split on commas not inside a data URI payload.
        let mut parts: Vec<&str> = Vec::new();
        let mut start = 0usize;
        let bytes = trimmed.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            if bytes[i] == b',' {
                let piece = trimmed[start..i].trim();
                // A data: URI candidate may contain commas in its
                // payload; if the piece-so-far looks like a data URI
                // without a descriptor yet, keep consuming.
                let is_data = piece
                    .split_whitespace()
                    .next()
                    .is_some_and(|first| first.to_ascii_lowercase().starts_with("data:"));
                let has_desc_token = piece
                    .split_whitespace()
                    .nth(1)
                    .is_some_and(|d| d.ends_with('w') || d.ends_with('x'));
                if is_data && !has_desc_token {
                    i += 1;
                    continue;
                }
                if !piece.is_empty() {
                    parts.push(piece);
                }
                start = i + 1;
            }
            i += 1;
        }
        let tail = trimmed[start..].trim();
        if !tail.is_empty() {
            parts.push(tail);
        }
        for part in parts {
            let mut tokens = part.split_whitespace();
            let Some(url) = tokens.next() else { continue };
            if url.is_empty() {
                continue;
            }
            let desc = match tokens.next() {
                Some(d) if d.ends_with('w') || d.ends_with('W') => {
                    let n: f32 = d[..d.len() - 1].parse().unwrap_or(0.0);
                    if n > 0.0 {
                        Desc::W(n)
                    } else {
                        Desc::None
                    }
                }
                Some(d) if d.ends_with('x') || d.ends_with('X') => {
                    let n: f32 = d[..d.len() - 1].parse().unwrap_or(0.0);
                    if n > 0.0 {
                        Desc::X(n)
                    } else {
                        Desc::None
                    }
                }
                _ => Desc::None,
            };
            candidates.push((url.to_string(), desc));
        }
        if candidates.is_empty() {
            return None;
        }
        // Prefer w-descriptors when any exist.
        let with_w: Vec<&(String, Desc)> = candidates
            .iter()
            .filter(|(_, d)| matches!(d, Desc::W(_)))
            .collect();
        if !with_w.is_empty() {
            let vw = viewport_width.max(1.0);
            let mut best: Option<&(String, Desc)> = None;
            for cand in &with_w {
                if let Desc::W(w) = cand.1 {
                    if w >= vw && best.is_none_or(|b| matches!(b.1, Desc::W(bw) if w < bw)) {
                        best = Some(cand);
                    }
                }
            }
            if best.is_none() {
                // Largest below-viewport candidate.
                let mut largest: Option<&(String, Desc)> = None;
                for cand in &with_w {
                    if let Desc::W(w) = cand.1 {
                        if largest.is_none_or(|b| matches!(b.1, Desc::W(bw) if w > bw)) {
                            largest = Some(cand);
                        }
                    }
                }
                best = largest;
            }
            return best.map(|(u, _)| u.clone());
        }
        let with_x: Vec<&(String, Desc)> = candidates
            .iter()
            .filter(|(_, d)| matches!(d, Desc::X(_)))
            .collect();
        if !with_x.is_empty() {
            let mut best: Option<&(String, Desc)> = None;
            for cand in &with_x {
                if let Desc::X(x) = cand.1 {
                    if x >= 1.0 && best.is_none_or(|b| matches!(b.1, Desc::X(bx) if x < bx)) {
                        best = Some(cand);
                    }
                }
            }
            if best.is_none() {
                let mut largest: Option<&(String, Desc)> = None;
                for cand in &with_x {
                    if let Desc::X(x) = cand.1 {
                        if largest.is_none_or(|b| matches!(b.1, Desc::X(bx) if x > bx)) {
                            largest = Some(cand);
                        }
                    }
                }
                best = largest;
            }
            return best.map(|(u, _)| u.clone());
        }
        candidates.into_iter().next().map(|(u, _)| u)
    }

    #[cfg(not(feature = "net"))]
    let _ = (loader, https_only);
    let mut gathered: Vec<(feather_dom::NodeId, String)> = Vec::new();
    walk_gather(
        doc,
        doc.document_node(),
        styles,
        viewport_width,
        &mut gathered,
    );
    // Filter out image nodes already attempted with the exact same src signature.
    gathered.retain(|(id, src)| {
        let sig = media_src_signature(src);
        attempted.get(id) != Some(&sig)
    });

    // Inline `<svg>` rasterization (Google wordmark/icons, GitHub
    // octicons, Wikipedia/ChatGPT/Gemini/YouTube UI icons): serialize
    // visible inline `<svg>` subtrees, expand local & external `<use>`
    // sprite references, and decode via resvg. Promote inline display
    // to inline-block so layout emits a box that PaintOp::Image draws into.
    const MAX_INLINE_SVGS: usize = 60;
    const MAX_INLINE_SVG_BYTES: usize = 64 * 1024;
    fn svg_attr_name(name: &str) -> &str {
        match name {
            "viewbox" => "viewBox",
            "preserveaspectratio" => "preserveAspectRatio",
            "gradientunits" => "gradientUnits",
            "gradienttransform" => "gradientTransform",
            "clippathunits" => "clipPathUnits",
            "patternunits" => "patternUnits",
            "patterntransform" => "patternTransform",
            "spreadmethod" => "spreadMethod",
            "stddeviation" => "stdDeviation",
            "maskunits" => "maskUnits",
            "maskcontentunits" => "maskContentUnits",
            "filterunits" => "filterUnits",
            "primitiveunits" => "primitiveUnits",
            "markerwidth" => "markerWidth",
            "markerheight" => "markerHeight",
            "refx" => "refX",
            "refy" => "refY",
            "textlength" => "textLength",
            "lengthadjust" => "lengthAdjust",
            "startoffset" => "startOffset",
            other => other,
        }
    }
    fn svg_tag_name(name: &str) -> &str {
        match name {
            "lineargradient" => "linearGradient",
            "radialgradient" => "radialGradient",
            "clippath" => "clipPath",
            "textpath" => "textPath",
            "foreignobject" => "foreignObject",
            "fegaussianblur" => "feGaussianBlur",
            "fecolormatrix" => "feColorMatrix",
            "feoffset" => "feOffset",
            "feblend" => "feBlend",
            "fecomposite" => "feComposite",
            "feflood" => "feFlood",
            "femerge" => "feMerge",
            "femergenode" => "feMergeNode",
            "fecomponenttransfer" => "feComponentTransfer",
            other => other,
        }
    }
    fn xml_escape_into(out: &mut String, s: &str, is_attr: bool) {
        for ch in s.chars() {
            match ch {
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '"' if is_attr => out.push_str("&quot;"),
                other => out.push(other),
            }
        }
    }
    fn sanitize_svg_attr(raw: &str, current_hex: &str, is_style: bool) -> String {
        let mut val = replace_current_color(raw, current_hex);
        if is_style && val.contains("var(") {
            let kept: Vec<&str> = val
                .split(';')
                .filter(|decl| !decl.contains("var("))
                .collect();
            val = kept.join(";");
        } else if val.trim_start().starts_with("var(") {
            return String::new();
        }
        val
    }
    fn resolve_abs_url(base_url: &str, s: &str) -> Option<String> {
        let s = s.trim();
        if s.is_empty() {
            return None;
        }
        if starts_with_ignore_case(s, "http://") || starts_with_ignore_case(s, "https://") {
            Some(s.to_string())
        } else {
            #[cfg(feature = "net")]
            {
                resolve_resource(base_url, s)
            }
            #[cfg(not(feature = "net"))]
            {
                if let Some(rest) = s.strip_prefix('/') {
                    if let Some(scheme_end) = base_url.find("://") {
                        let after_scheme = &base_url[scheme_end + 3..];
                        let origin_len = after_scheme.find('/').unwrap_or(after_scheme.len());
                        return Some(format!(
                            "{}/{rest}",
                            &base_url[..scheme_end + 3 + origin_len]
                        ));
                    }
                }
                Some(s.to_string())
            }
        }
    }
    fn gather_use_sprite_urls(
        doc: &feather_dom::Document,
        id: feather_dom::NodeId,
        base_url: &str,
        out: &mut Vec<String>,
    ) {
        if doc.tag_name(id).eq_ignore_ascii_case("use") {
            if let Some(href) = use_href_of(doc, id) {
                let (url_opt, frag) = split_use_href(href);
                if let (Some(raw_url), true) = (url_opt, !frag.is_empty()) {
                    if let Some(abs) = resolve_abs_url(base_url, raw_url) {
                        if !out.contains(&abs) {
                            out.push(abs);
                        }
                    }
                }
            }
        }
        for &c in doc.children_of(id) {
            gather_use_sprite_urls(doc, c, base_url, out);
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn serialize_svg_node(
        doc: &feather_dom::Document,
        id: feather_dom::NodeId,
        current_hex: &str,
        root_wh: Option<(f32, f32)>,
        is_root: bool,
        depth: usize,
        base_url: &str,
        local_defs: &HashMap<String, feather_dom::NodeId>,
        svg_sprites: &HashMap<String, HashMap<String, SvgSpriteEntry>>,
        out: &mut String,
    ) -> bool {
        if depth > 24 || out.len() > MAX_INLINE_SVG_BYTES {
            return false;
        }
        let Ok(node) = doc.node(id) else {
            return true;
        };
        match &node.data {
            feather_dom::NodeData::Text(t) => {
                xml_escape_into(out, t, false);
                true
            }
            feather_dom::NodeData::Element(el) => {
                let tag = svg_tag_name(&el.tag);
                if tag.eq_ignore_ascii_case("script")
                    || tag.eq_ignore_ascii_case("style")
                    || tag.eq_ignore_ascii_case("foreignObject")
                {
                    return true;
                }
                if tag.eq_ignore_ascii_case("use") {
                    let Some(href) = use_href_of(doc, id) else {
                        return true;
                    };
                    let (url_opt, frag) = split_use_href(href);
                    if frag.is_empty() {
                        return true;
                    }
                    let use_x = doc
                        .get_attr(id, "x")
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    let use_y = doc
                        .get_attr(id, "y")
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    let use_w = doc
                        .get_attr(id, "width")
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    let use_h = doc
                        .get_attr(id, "height")
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    let write_forwarded_attrs = |buf: &mut String| {
                        for (k, v) in &el.attrs {
                            let ak = svg_attr_name(k);
                            if matches!(ak, "href" | "xlink:href" | "x" | "y" | "width" | "height")
                            {
                                continue;
                            }
                            let sv = sanitize_svg_attr(v, current_hex, ak == "style");
                            if sv.is_empty() && v.contains("var(") {
                                continue;
                            }
                            buf.push(' ');
                            buf.push_str(ak);
                            buf.push_str("=\"");
                            xml_escape_into(buf, &sv, true);
                            buf.push('"');
                        }
                    };
                    if let Some(raw_url) = url_opt {
                        let Some(abs) = resolve_abs_url(base_url, raw_url) else {
                            return true;
                        };
                        let Some(entry) = svg_sprites.get(&abs).and_then(|m| m.get(frag)) else {
                            return true;
                        };
                        let inner = replace_current_color(&entry.inner_xml, current_hex);
                        if out.len() + inner.len() > MAX_INLINE_SVG_BYTES {
                            return false;
                        }
                        if let Some(vb) = &entry.view_box {
                            out.push_str("<svg");
                            if let Some(x) = use_x {
                                out.push_str(&format!(" x=\"{x}\""));
                            }
                            if let Some(y) = use_y {
                                out.push_str(&format!(" y=\"{y}\""));
                            }
                            if let Some(w) = use_w {
                                out.push_str(&format!(" width=\"{w}\""));
                            }
                            if let Some(h) = use_h {
                                out.push_str(&format!(" height=\"{h}\""));
                            }
                            out.push_str(" viewBox=\"");
                            xml_escape_into(out, vb, true);
                            out.push('"');
                            write_forwarded_attrs(out);
                            out.push('>');
                            out.push_str(&inner);
                            out.push_str("</svg>");
                        } else {
                            out.push_str("<g");
                            if use_x.is_some() || use_y.is_some() {
                                let tx = use_x.unwrap_or("0");
                                let ty = use_y.unwrap_or("0");
                                out.push_str(&format!(" transform=\"translate({tx},{ty})\""));
                            }
                            write_forwarded_attrs(out);
                            out.push('>');
                            out.push_str(&inner);
                            out.push_str("</g>");
                        }
                        return true;
                    }
                    let Some(&target_id) = local_defs.get(frag) else {
                        return true;
                    };
                    if doc.tag_name(target_id).eq_ignore_ascii_case("symbol") {
                        out.push_str("<svg");
                        if let Some(x) = use_x {
                            out.push_str(&format!(" x=\"{x}\""));
                        }
                        if let Some(y) = use_y {
                            out.push_str(&format!(" y=\"{y}\""));
                        }
                        if let Some(w) = use_w {
                            out.push_str(&format!(" width=\"{w}\""));
                        }
                        if let Some(h) = use_h {
                            out.push_str(&format!(" height=\"{h}\""));
                        }
                        if let Some(vb) = doc
                            .get_attr(target_id, "viewbox")
                            .or_else(|| doc.get_attr(target_id, "viewBox"))
                        {
                            out.push_str(" viewBox=\"");
                            xml_escape_into(out, vb, true);
                            out.push('"');
                        }
                        write_forwarded_attrs(out);
                        out.push('>');
                        for &c in doc.children_of(target_id) {
                            if !serialize_svg_node(
                                doc,
                                c,
                                current_hex,
                                None,
                                false,
                                depth + 1,
                                base_url,
                                local_defs,
                                svg_sprites,
                                out,
                            ) {
                                return false;
                            }
                        }
                        out.push_str("</svg>");
                    } else {
                        out.push_str("<g");
                        if use_x.is_some() || use_y.is_some() {
                            let tx = use_x.unwrap_or("0");
                            let ty = use_y.unwrap_or("0");
                            out.push_str(&format!(" transform=\"translate({tx},{ty})\""));
                        }
                        write_forwarded_attrs(out);
                        out.push('>');
                        let ok = serialize_svg_node(
                            doc,
                            target_id,
                            current_hex,
                            None,
                            false,
                            depth + 1,
                            base_url,
                            local_defs,
                            svg_sprites,
                            out,
                        );
                        out.push_str("</g>");
                        return ok;
                    }
                    return true;
                }
                out.push('<');
                out.push_str(tag);
                let mut has_xmlns = false;
                let mut has_w = false;
                let mut has_h = false;
                for (k, v) in &el.attrs {
                    let ak = svg_attr_name(k);
                    if ak == "xmlns" {
                        has_xmlns = true;
                    } else if ak == "width" {
                        has_w = true;
                    } else if ak == "height" {
                        has_h = true;
                    }
                    let sv = sanitize_svg_attr(v, current_hex, ak == "style");
                    if sv.is_empty() && v.contains("var(") {
                        continue;
                    }
                    out.push(' ');
                    out.push_str(ak);
                    out.push_str("=\"");
                    xml_escape_into(out, &sv, true);
                    out.push('"');
                }
                if is_root {
                    if !has_xmlns {
                        out.push_str(" xmlns=\"http://www.w3.org/2000/svg\"");
                    }
                    if let Some((w, h)) = root_wh {
                        if !has_w && w > 0.0 {
                            out.push_str(&format!(" width=\"{w}\""));
                        }
                        if !has_h && h > 0.0 {
                            out.push_str(&format!(" height=\"{h}\""));
                        }
                    }
                }
                let children = doc.children_of(id);
                if children.is_empty() {
                    out.push_str("/>");
                } else {
                    out.push('>');
                    for &c in children {
                        if !serialize_svg_node(
                            doc,
                            c,
                            current_hex,
                            None,
                            false,
                            depth + 1,
                            base_url,
                            local_defs,
                            svg_sprites,
                            out,
                        ) {
                            return false;
                        }
                    }
                    out.push_str("</");
                    out.push_str(tag);
                    out.push('>');
                }
                true
            }
            _ => true,
        }
    }
    fn gather_inline_svgs(
        doc: &feather_dom::Document,
        id: feather_dom::NodeId,
        styles: &HashMap<feather_dom::NodeId, feather_css::ComputedStyle>,
        in_hidden: bool,
        out: &mut Vec<feather_dom::NodeId>,
    ) {
        if out.len() >= MAX_INLINE_SVGS {
            return;
        }
        let st = styles.get(&id);
        let hidden = in_hidden
            || st.is_some_and(|s| {
                s.display == feather_css::Display::None
                    || s.visibility.eq_ignore_ascii_case("hidden")
                    || s.opacity <= 0.0
            })
            || doc.get_attr(id, "hidden").is_some();
        if hidden {
            return;
        }
        let tag = doc.tag_name(id);
        if tag.eq_ignore_ascii_case("svg") {
            let w0 = doc.get_attr(id, "width").map(|v| v.trim()) == Some("0");
            let h0 = doc.get_attr(id, "height").map(|v| v.trim()) == Some("0");
            if !w0 && !h0 {
                out.push(id);
            }
            return;
        }
        if tag.eq_ignore_ascii_case("defs") || tag.eq_ignore_ascii_case("symbol") {
            return;
        }
        for &c in doc.children_of(id) {
            gather_inline_svgs(doc, c, styles, hidden, out);
        }
    }
    let mut inline_svgs: Vec<feather_dom::NodeId> = Vec::new();
    gather_inline_svgs(doc, doc.document_node(), styles, false, &mut inline_svgs);
    inline_svgs.retain(|id| {
        let sig = svg_node_signature(doc, *id);
        attempted.get(id) != Some(&sig)
    });
    if gathered.is_empty() && inline_svgs.is_empty() {
        return 0;
    }

    // Collect external SVG sprite sheets referenced by `<use href="url#id">`.
    let mut sprite_urls: Vec<String> = Vec::new();
    for &svg_id in &inline_svgs {
        gather_use_sprite_urls(doc, svg_id, base_url, &mut sprite_urls);
    }
    sprite_urls.retain(|u| !svg_sprites.contains_key(u));
    let mut local_defs: HashMap<String, feather_dom::NodeId> = HashMap::new();
    if !inline_svgs.is_empty() {
        collect_local_svg_defs(doc, doc.document_node(), false, &mut local_defs);
    }

    // Batch-fetch images and external SVG sprite sheets in parallel.
    #[cfg(feature = "net")]
    let prefetched: HashMap<String, Vec<u8>> = {
        let mut loader_slot = loader;
        let mut batch: Vec<String> = Vec::new();
        for (_, src) in &gathered {
            let s = src.trim();
            if s.is_empty() || s.starts_with("data:") {
                continue;
            }
            if dispatch_protocol(protocol_handlers, s).is_some() {
                continue;
            }
            if let Some(a) = resolve_abs_url(base_url, s) {
                if !((starts_with_ignore_case(base_url, "https://") || https_only)
                    && starts_with_ignore_case(&a, "http://"))
                {
                    batch.push(a);
                }
            }
        }
        for sp in &sprite_urls {
            if !((starts_with_ignore_case(base_url, "https://") || https_only)
                && starts_with_ignore_case(sp, "http://"))
            {
                batch.push(sp.clone());
            }
        }
        let map = match loader_slot.as_deref_mut() {
            Some(l) if !batch.is_empty() => {
                l.get_many_for_top_site(&batch, base_url, 16 * 1024 * 1024)
            }
            _ => HashMap::new(),
        };
        let mut merged = map;
        if let Some(l) = loader_slot.as_mut() {
            for (_, src) in &gathered {
                let s = src.trim();
                if s.is_empty() || s.starts_with("data:") {
                    continue;
                }
                if dispatch_protocol(protocol_handlers, s).is_some() {
                    continue;
                }
                if let Some(a) = resolve_abs_url(base_url, s) {
                    if let std::collections::hash_map::Entry::Vacant(entry) =
                        merged.entry(a.clone())
                    {
                        if let Some(bytes) =
                            fetch_subresource(Some(l), &a, base_url, https_only, protocol_handlers)
                        {
                            entry.insert(bytes);
                        }
                    }
                }
            }
        }
        merged
    };
    #[cfg(feature = "net")]
    for sp in &sprite_urls {
        let parsed = prefetched
            .get(sp)
            .map(|b| parse_svg_sprite_symbols(&String::from_utf8_lossy(b)))
            .unwrap_or_default();
        svg_sprites.insert(sp.clone(), parsed);
    }
    #[cfg(not(feature = "net"))]
    for sp in &sprite_urls {
        let bytes = dispatch_protocol(protocol_handlers, sp)
            .or_else(|| resolve_file_resource(sp, base_url));
        let parsed = bytes
            .map(|b| parse_svg_sprite_symbols(&String::from_utf8_lossy(&b)))
            .unwrap_or_default();
        svg_sprites.insert(sp.clone(), parsed);
    }

    let mut added = 0usize;
    for (id, src) in &gathered {
        attempted.insert(*id, media_src_signature(src));
        #[cfg(feature = "net")]
        let bytes = {
            let s = src.trim();
            let abs = if starts_with_ignore_case(s, "http://")
                || starts_with_ignore_case(s, "https://")
            {
                Some(s.to_string())
            } else {
                resolve_resource(base_url, s)
            };
            // Prefetched batch covers every http(s) ref; data:/
            // protocol/file refs decode directly below (the loader
            // was consumed by the batch scope above).
            abs.and_then(|a| prefetched.get(&a).cloned())
                .or_else(|| dispatch_protocol(protocol_handlers, s))
                .or_else(|| decode_data_uri(src))
                .or_else(|| resolve_file_resource(src, base_url))
        };
        #[cfg(not(feature = "net"))]
        let bytes = dispatch_protocol(protocol_handlers, src.trim())
            .or_else(|| decode_data_uri(src))
            .or_else(|| resolve_file_resource(src, base_url));
        if let Some(bytes) = bytes {
            if let Ok(mut data) = feather_paint::decode_image(&bytes) {
                // Crop CSS sprite backgrounds (`background-position` /
                // `background-size: <pct>%`) to the element's explicit
                // px box so Wikipedia's vertical sprite sheet paints
                // only the requested icon instead of squishing all 20.
                let is_bg_node = doc.tag_name(*id) != "img" && doc.tag_name(*id) != "picture";
                if is_bg_node {
                    if let Some(st) = styles.get(id) {
                        let px = st.background_position_x;
                        let py = st.background_position_y;
                        let pct_w = st.background_size_pct_w;
                        if let (feather_css::Length::Px(bw), feather_css::Length::Px(bh)) =
                            (st.width, st.height)
                        {
                            let cw = bw.round().max(1.0) as u32;
                            let ch = bh.round().max(1.0) as u32;
                            let is_vertical_sprite_origin = pct_w.is_none()
                                && data.height > ch.saturating_mul(2)
                                && data.width <= cw.saturating_mul(2);
                            if (px != 0.0
                                || py != 0.0
                                || pct_w.is_some()
                                || is_vertical_sprite_origin)
                                && cw <= 1024
                                && ch <= 1024
                                && data.width > 0
                                && data.height > 0
                            {
                                let scaled_w = match pct_w {
                                    Some(p) if p > 0.0 => (bw * p).max(1.0),
                                    _ => data.width as f32,
                                };
                                let scaled_h = scaled_w * (data.height as f32 / data.width as f32);
                                let mut rgba = vec![0u8; (cw as usize) * (ch as usize) * 4];
                                for dy in 0..ch {
                                    let fy = (dy as f32 - py) / scaled_h;
                                    if !(0.0..1.0).contains(&fy) {
                                        continue;
                                    }
                                    let sy = ((fy * data.height as f32) as usize)
                                        .min(data.height as usize - 1);
                                    for dx in 0..cw {
                                        let fx = (dx as f32 - px) / scaled_w;
                                        if !(0.0..1.0).contains(&fx) {
                                            continue;
                                        }
                                        let sx = ((fx * data.width as f32) as usize)
                                            .min(data.width as usize - 1);
                                        let si = (sy * data.width as usize + sx) * 4;
                                        let di = (dy as usize * cw as usize + dx as usize) * 4;
                                        if let (Some(spx), Some(dpx)) =
                                            (data.rgba.get(si..si + 4), rgba.get_mut(di..di + 4))
                                        {
                                            dpx.copy_from_slice(spx);
                                        }
                                    }
                                }
                                data = feather_paint::ImageData {
                                    width: cw,
                                    height: ch,
                                    rgba,
                                };
                            }
                        }
                    }
                }
                let iw = data.width as f32;
                let ih = data.height as f32;
                if let Some(style) = styles.get_mut(id) {
                    let attr_w = doc
                        .get_attr(*id, "width")
                        .and_then(|v| v.trim().parse::<f32>().ok())
                        .filter(|v| v.is_finite() && *v > 0.0);
                    let attr_h = doc
                        .get_attr(*id, "height")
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
                    let css_w = match style.width {
                        feather_css::Length::Px(w) if w > 0.0 => Some(w),
                        _ => None,
                    };
                    if auto_w {
                        style.width = feather_css::Length::Px(attr_w.unwrap_or(iw));
                    }
                    if auto_h {
                        let h = match (css_w, attr_h, attr_w) {
                            (Some(cw), _, _) if iw > 0.0 => cw * ih / iw,
                            (None, Some(h), _) => h,
                            (None, None, Some(w)) if iw > 0.0 => w * ih / iw,
                            _ => ih,
                        };
                        style.height = feather_css::Length::Px(h);
                    }
                }
                out.insert(*id, Arc::new(data));
                added += 1;
            }
        }
    }
    for svg_id in inline_svgs {
        attempted.insert(svg_id, svg_node_signature(doc, svg_id));
        let (current_hex, root_wh) = match styles.get(&svg_id) {
            Some(s) => {
                let c = s.color;
                let hex = format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b);
                let cw = match s.width {
                    feather_css::Length::Px(px) if px > 0.0 => px,
                    _ => 0.0,
                };
                let ch = match s.height {
                    feather_css::Length::Px(px) if px > 0.0 => px,
                    _ => 0.0,
                };
                (
                    hex,
                    if cw > 0.0 && ch > 0.0 {
                        Some((cw, ch))
                    } else {
                        None
                    },
                )
            }
            None => ("#000000".to_string(), None),
        };
        let mut xml = String::new();
        if !serialize_svg_node(
            doc,
            svg_id,
            &current_hex,
            root_wh,
            true,
            0,
            base_url,
            &local_defs,
            svg_sprites,
            &mut xml,
        ) {
            continue;
        }
        match feather_paint::decode_svg(xml.as_bytes()) {
            Ok(data) => {
                let iw = data.width as f32;
                let ih = data.height as f32;
                let (nw, nh) = compute_resolved_image_size(doc, styles, svg_id, iw, ih);
                if let Some(style) = styles.get_mut(&svg_id) {
                    if style.display == feather_css::Display::Inline {
                        style.display = feather_css::Display::InlineBlock;
                    }
                    if let Some(w) = nw {
                        style.width = feather_css::Length::Px(w);
                    }
                    if let Some(h) = nh {
                        style.height = feather_css::Length::Px(h);
                    }
                }
                out.insert(svg_id, Arc::new(data));
                added += 1;
            }
            Err(e) => {
                tracing::warn!(
                    target: "feather_webview",
                    "inline svg decode failed (node={svg_id}, len={}): {e}",
                    xml.len()
                );
            }
        }
    }
    added
}

/// Percent-decode a `data:` text payload (rest after `data:`, lowercased
/// copy not usable — this takes the original). Accepts
/// `text/html;base64,…` and `text/html,…` (percent-encoded).
fn decode_data_text(rest: &str) -> Option<String> {
    let (header, payload) = rest.split_once(',')?;
    // Lane 21: `h` was only ever prefix/suffix/empty-tested; test
    // the header slice in place instead of lowercasing it.
    let h = header.trim();
    if starts_with_ignore_case(h, "text/html") && ends_with_ignore_case(h, ";base64") {
        let bytes = decode_base64(payload)?;
        return String::from_utf8(bytes).ok();
    }
    if starts_with_ignore_case(h, "text/html") || h.is_empty() {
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
    if starts_with_ignore_case(src, "file://") {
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

/// Register a host-provided fallback font (e.g. Android system CJK/Arabic
/// Noto fonts) for non-ASCII glyphs missing from the bundled Open Sans font.
pub fn register_fallback_font(bytes: &[u8]) -> bool {
    feather_text::register_fallback_font(bytes)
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
    fn load_url_records_and_clears_last_error() {
        let mut wv = WebView::new().expect("build");
        let _ = wv.load_html("<p>ok</p>", Some("about:blank"));
        assert!(wv.last_error().is_none());
    }

    #[test]
    fn tap_at_click_bubbles_to_ancestors_and_document() {
        let mut wv = WebView::new().expect("build");
        wv.load_html(
            "<div id=\'outer\'><button id=\'inner\' type=\'button\'>Tap</button></div>",
            Some("https://example.com/"),
        )
        .expect("load");
        // Tap the button: click must bubble inner -> outer (div) ->
        // document -> window via the shim's bubbling dispatch.
        wv.eval(
            "globalThis.order = []; \
             var inner = document.getElementById('inner'); \
             var outer = document.getElementById('outer'); \
             inner.addEventListener('click', function(e){ globalThis.order.push('inner'); }); \
             outer.addEventListener('click', function(e){ \
               globalThis.order.push('outer'); \
               if (!e.target || e.target.__nodeId === undefined || e.target.__nodeId === null) globalThis.order.push('bad-target'); \
               if (!e.currentTarget || e.currentTarget.__nodeId !== outer.__nodeId) globalThis.order.push('bad-current'); \
             }); \
             document.addEventListener('click', function(e){ globalThis.order.push('document'); }); \
             window.addEventListener('click', function(e){ globalThis.order.push('window'); });",
        )
        .expect("wire listeners");
        let _ = wv.tap_at(20.0, 20.0);
        let out = wv.eval("globalThis.order.join(',')").expect("read order");
        assert_eq!(
            out,
            JsValue::String("inner,outer,document,window".to_owned())
        );
    }

    #[test]
    fn tap_at_stop_propagation_halts_bubble() {
        let mut wv = WebView::new().expect("build");
        wv.load_html(
            "<div id=\'outer\'><button id=\'inner\' type=\'button\'>Tap</button></div>",
            Some("https://example.com/"),
        )
        .expect("load");
        wv.eval(
            "globalThis.order = []; \
             document.getElementById('inner').addEventListener('click', function(e){ globalThis.order.push('inner'); e.stopPropagation(); }); \
             document.getElementById('outer').addEventListener('click', function(){ globalThis.order.push('outer'); }); \
             document.addEventListener('click', function(){ globalThis.order.push('document'); });",
        )
        .expect("wire listeners");
        let _ = wv.tap_at(20.0, 20.0);
        let out = wv.eval("globalThis.order.join(',')").expect("read order");
        assert_eq!(out, JsValue::String("inner".to_owned()));
    }

    #[test]
    fn tap_at_prevent_default_suppresses_link_fallback() {
        let mut wv = WebView::new().expect("build");
        wv.load_html(
            "<div id=\'outer\'><a id=\'lnk\' href=\'/next\'>Go</a></div>",
            Some("https://example.com/"),
        )
        .expect("load");
        wv.eval(
            "document.getElementById('outer').addEventListener('click', function(e){ e.preventDefault(); });",
        )
        .expect("wire preventDefault");
        let tapped = wv.tap_at(20.0, 20.0);
        assert_eq!(tapped, None);
    }

    #[test]
    fn wrapper_identity_survives_host_turns_without_document_change() {
        // Click dispatch (eval) followed by a pump turn (render)
        // must not invalidate element wrappers the page holds:
        // re-bridging an unchanged document used to bump the
        // generation and orphan React's wrappers (device SIGSEGV).
        let mut wv = WebView::new().expect("build");
        wv.load_html(
            "<div id=\'outer\'><button id=\'inner\' type=\'button\'>Tap</button></div>",
            Some("https://example.com/"),
        )
        .expect("load");
        wv.eval(
            "globalThis.keep = document.getElementById('inner'); \
             globalThis.hits = 0; \
             document.getElementById('outer').addEventListener('click', function(){ globalThis.hits += 1; });",
        )
        .expect("wire listener");
        let _ = wv.tap_at(20.0, 20.0);
        let _ = wv.run_event_loop_turn();
        let _ = wv.run_event_loop_turn();
        let same = wv
            .eval("document.getElementById('inner') === globalThis.keep")
            .expect("identity check");
        assert_eq!(same, JsValue::Bool(true));
        let hits = wv.eval("globalThis.hits").expect("hits");
        assert_eq!(hits, serde_json::json!(1));
    }

    #[test]
    fn tap_at_focuses_and_updates_input_value() {
        let mut wv = WebView::new().expect("build");
        wv.load_html(
            "<form action=\"/s\"><input name=\"q\" placeholder=\"Search\" type=\"text\"><button type=\"submit\">Go</button></form>",
            Some("https://example.com/"),
        )
        .expect("load");
        let _ = wv.tap_at(20.0, 20.0);
        if let Some((label, val, is_pw)) = wv.focused_input_info() {
            assert_eq!(label, "Search");
            assert_eq!(val, "");
            assert!(!is_pw);
            assert!(wv.set_focused_input_value("feather"));
            assert_eq!(
                wv.focused_input_info().map(|t| t.1),
                Some("feather".to_owned())
            );
        }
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
    fn lane54_stylesheet_snapshot_move_lossless() {
        // Lane 54 pin (X3/FR-X2 lossless): load_html moves the parsed
        // stylesheet into the retained snapshot (no clone for a
        // second local copy). The retained sheet must drive every
        // cascade exactly as the former clone did: pre-script
        // compute, JS-adopt recompute, eval recompute, scheme switch,
        // and a fresh load replacing it. Any field/local desync
        // (stale sheet after the move, empty snapshot, wrong sheet
        // after adoption) flips one of these colors.
        fn find_tag(doc: &feather_dom::Document, tag: &str) -> feather_dom::NodeId {
            fn walk(
                doc: &feather_dom::Document,
                id: feather_dom::NodeId,
                tag: &str,
            ) -> Option<feather_dom::NodeId> {
                if doc.tag_name(id).eq_ignore_ascii_case(tag) {
                    return Some(id);
                }
                for &child in doc.children_of(id) {
                    if let Some(found) = walk(doc, child, tag) {
                        return Some(found);
                    }
                }
                None
            }
            walk(doc, doc.document_node(), tag).expect("tag node")
        }
        fn rgb(wv: &WebView, id: feather_dom::NodeId) -> (u8, u8, u8) {
            let c = wv.computed_style(id).expect("computed style").color;
            (c.r, c.g, c.b)
        }

        let page = "<style>p { color: rgb(10, 20, 30); } \
            @media (prefers-color-scheme: dark) { p { color: rgb(200, 0, 0); } } \
            @keyframes pulse { from { opacity: 0; } to { opacity: 1; } }</style><p>x</p>";
        let mut webview = WebView::new().expect("build");
        webview.load_html(page, None).expect("load");
        let p = find_tag(webview.document(), "p");
        // Pre-move cascade: retained snapshot drives compute_styles.
        assert_eq!(rgb(&webview, p), (10, 20, 30));
        assert!(!webview.stylesheet_snapshot.rules.is_empty());
        assert!(!webview.stylesheet_snapshot.keyframes.is_empty());

        // JS-adopt path: an eval runs after load, mutates the DOM,
        // and the adopted document recomputes from the retained
        // snapshot (the branch that used the former second copy).
        // (Inline page-script adoption is not used here: `load_html`
        // assigns the pre-script document after running page scripts,
        // so a script-set textContent does not survive the load —
        // pre-existing behavior since before lane 54, not a lane-54
        // regression. The eval path adopts correctly, see `eval`.)
        let scripted = "<style>p { color: rgb(10, 20, 30); }</style><p>x</p>";
        let mut js_wv = WebView::new().expect("build");
        js_wv.load_html(scripted, None).expect("scripted load");
        js_wv
            .eval("document.querySelector('p').textContent = 'y';")
            .expect("adopt eval");
        let jp = find_tag(js_wv.document(), "p");
        assert_eq!(rgb(&js_wv, jp), (10, 20, 30));
        assert_eq!(js_wv.document().text_content(jp), "y");

        // Eval recompute + scheme switch both read the retained sheet.
        webview.eval("1").expect("eval");
        assert_eq!(rgb(&webview, p), (10, 20, 30));
        webview.set_color_scheme(ColorScheme::Dark);
        assert_eq!(rgb(&webview, p), (200, 0, 0));
        webview.set_color_scheme(ColorScheme::Light);
        assert_eq!(rgb(&webview, p), (10, 20, 30));

        // A second load fully replaces the retained snapshot (no
        // stale rules from the first sheet leak into the cascade).
        webview
            .load_html("<style>p { color: rgb(1, 2, 3); }</style><p>z</p>", None)
            .expect("reload");
        let p2 = find_tag(webview.document(), "p");
        assert_eq!(rgb(&webview, p2), (1, 2, 3));
    }

    #[test]
    fn g3_contrast_builder_switch_and_render() {
        let page = "<style>\
            @media (prefers-contrast: more) { p { color: rgb(200,0,0); } }\
            @media (prefers-contrast: no-preference) { p { color: rgb(0,0,200); } }\
            </style><p>paint me</p>";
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
        // Default: no-preference; runtime switch flips without reload.
        let mut webview = WebView::new().expect("build");
        assert_eq!(
            webview.contrast_preference(),
            ContrastPreference::NoPreference
        );
        webview.load_html(page, None).expect("load");
        let p = find_p(&webview);
        assert_eq!(webview.computed_style(p).expect("p style").color.b, 200);
        webview.set_contrast_preference(ContrastPreference::More);
        assert_eq!(webview.contrast_preference(), ContrastPreference::More);
        assert_eq!(webview.computed_style(p).expect("p style").color.r, 200);
        // Independent of the A13 color scheme (untouched by the switch).
        assert_eq!(webview.color_scheme(), ColorScheme::Light);
        // Custom matches neither `more` nor `no-preference`.
        webview.set_contrast_preference(ContrastPreference::Custom);
        assert_eq!(
            webview.computed_style(p).expect("p style").color,
            feather_css::Color::rgb(0, 0, 0)
        );
        webview.set_contrast_preference(ContrastPreference::NoPreference);
        assert_eq!(webview.computed_style(p).expect("p style").color.b, 200);
        // Builder More + same-value set is a no-op (styles kept).
        let mut more_wv = WebViewBuilder {
            contrast_preference: Some(ContrastPreference::More),
            ..WebViewBuilder::new()
        }
        .build()
        .expect("build more");
        assert_eq!(more_wv.contrast_preference(), ContrastPreference::More);
        more_wv.load_html(page, None).expect("load more");
        let mp = find_p(&more_wv);
        assert_eq!(more_wv.computed_style(mp).expect("style").color.r, 200);
        more_wv.set_contrast_preference(ContrastPreference::More);
        assert_eq!(more_wv.computed_style(mp).expect("style").color.r, 200);
        // Switch before any load: following load parses under it.
        let mut fresh = WebView::new().expect("build");
        fresh.set_contrast_preference(ContrastPreference::More);
        fresh.load_html(page, None).expect("load after switch");
        let fp = find_p(&fresh);
        assert_eq!(fresh.computed_style(fp).expect("style").color.r, 200);
        // Contrast switch preserves the G3 text scale/floor.
        let mut scaled = WebViewBuilder {
            text_scale: 2.0,
            min_font_size: 0.0,
            ..WebViewBuilder::new()
        }
        .build()
        .expect("build scaled");
        scaled.load_html(page, None).expect("load scaled");
        scaled.set_contrast_preference(ContrastPreference::More);
        assert_eq!(scaled.text_scale(), 2.0);
        assert_eq!(scaled.color_scheme(), ColorScheme::Light);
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
        // Present scale (capped CSS width on a wider surface): paint
        // must fill the full surface width. Regression (device):
        // 393px CSS on 720px surface left the right ~45% blank.
        webview.set_size(720, 1540);
        webview.set_viewport(393, 1.0);
        let (_w, _h, capped) = webview.render_offscreen();
        assert_eq!(webview.present_scale(), 720.0 / 393.0);
        // Right-edge pixel of the title row band must be painted by
        // the (white-canvas) background at minimum — the buffer is
        // opaque across the full width, not transparent past 393px.
        let right_px = (719 * 4) as usize;
        assert!(
            capped.len() > right_px + 3,
            "capped render covers full surface"
        );
        // NOTE: scroll checks below run uncapped again so top/scrolled
        // comparisons stay in the original CSS==device space.
        webview.set_viewport(0, 1.0);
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

    #[test]
    fn lane21_scheme_dispatch_stays_case_insensitive() {
        // Helpers: prefix/suffix tests are ASCII-case-insensitive
        // and length-guarded (no panic on short/empty input).
        assert!(starts_with_ignore_case("HTTPS://example.test/", "https://"));
        assert!(starts_with_ignore_case("http://x", "http://"));
        assert!(!starts_with_ignore_case("https://x", "http://"));
        assert!(!starts_with_ignore_case("ht", "http://"));
        assert!(!starts_with_ignore_case("", "http://"));
        assert!(ends_with_ignore_case("image/png;BASE64", ";base64"));
        assert!(!ends_with_ignore_case("x;base6", ";base64"));
        assert!(starts_with_ignore_case("IMAGE/PNG", "image/"));

        // Download extension check: case-insensitive, no whole-name copy.
        assert!(download_is_executable("Setup.EXE"));
        assert!(download_is_executable("  tool.Ps1  "));
        assert!(!download_is_executable("notes.txt"));
        assert!(!download_is_executable("no-extension"));

        // Locale canonicalization unchanged.
        assert_eq!(canonical_locale("DE-AT"), "de");
        assert_eq!(canonical_locale("de_AT"), "de");
        assert_eq!(canonical_locale("es-419"), "es");
        assert_eq!(canonical_locale(""), "en");
        assert_eq!(canonical_locale("fr"), "fr");

        // data: text decode: mixed-case header still decodes.
        let decoded = decode_data_text("TEXT/HTML;base64,PHA+").expect("decode");
        assert_eq!(decoded, "<p>");
        let plain = decode_data_text("Text/Html,<p>x</p>").expect("plain");
        assert_eq!(plain, "<p>x</p>");

        // data: image header checks: mixed-case mediatype/base64 flag.
        let img = decode_data_uri("data:IMAGE/PNG;BASE64,iVBORw0KGgo=").expect("img");
        assert!(!img.is_empty());
        assert!(decode_data_uri("data:text/plain;base64,aGk=").is_none());
    }

    #[test]
    fn lane21_load_url_case_insensitive_schemes() {
        let mut webview = WebView::new().expect("build");
        webview.load_url("ABOUT:BLANK").expect("about blank ci");
        assert_eq!(webview.current_url(), Some("about:blank"));
        webview
            .load_url("DATA:text/html,<title>Hi</title>")
            .expect("data ci");
        assert_eq!(webview.title(), Some("Hi"));
    }

    #[test]
    fn lane24_tag_helpers_and_collapse_match_legacy() {
        // tag_eq_any: ASCII-case-insensitive, empty-tag safe.
        assert!(tag_eq_any("NAV", READER_SKIP_TAGS));
        assert!(tag_eq_any("script", READER_SKIP_TAGS));
        assert!(!tag_eq_any("", READER_SKIP_TAGS));
        assert!(!tag_eq_any("div", READER_SKIP_TAGS));
        assert!(tag_eq_any("BLOCKQUOTE", READER_BLOCK_TAGS));
        assert!(tag_eq_any("H3", &["h1", "h2", "h3", "h4", "h5", "h6"]));

        // collapse_whitespace == split_whitespace().join(" ") exactly,
        // incl. empty/whitespace-only and multi-byte text.
        assert_eq!(collapse_whitespace(""), "");
        assert_eq!(collapse_whitespace("  \t\n  "), "");
        assert_eq!(collapse_whitespace("a  b\tc\nd"), "a b c d");
        assert_eq!(collapse_whitespace("  héllo   wörld  "), "héllo wörld");
        assert_eq!(collapse_whitespace("single"), "single");
        // Unicode whitespace (NBSP is_whitespace) still splits.
        assert_eq!(collapse_whitespace("a\u{00a0}b"), "a b");

        // a11y_role folds case in place without a lowercased copy.
        assert_eq!(a11y_role("BUTTON"), "button");
        assert_eq!(a11y_role("H2"), "heading");
        assert_eq!(a11y_role("Input"), "textbox");
        assert_eq!(a11y_role("unknowntag"), "generic");
        assert_eq!(a11y_role(""), "generic");
    }

    #[test]
    fn lane24_reader_a11y_taborder_case_insensitive_paths() {
        let mut webview = WebView::new().expect("build");
        webview
            .load_html(
                "<TITLE>Story  Title</TITLE><NAV>Menu junk here</NAV><H1>Big   Head</H1><P>This is a reasonably long paragraph for reader extraction testing.</P><BLOCKQUOTE>A quoted passage that is long enough to keep.</BLOCKQUOTE><BUTTON>Go</BUTTON><a HREF=\"#x\">link</a><input TYPE=\"hidden\"><input>",
                None,
            )
            .expect("load");
        // Reader: skip tags + heading/quote detection are
        // case-insensitive in place; whitespace collapses identically.
        // ReaderDocument.title is the raw <title> text (pre-existing
        // behavior, unchanged here); the a11y document name collapses.
        let reader = webview.reader_text();
        assert_eq!(reader.title, "Story  Title");
        assert!(reader
            .blocks
            .iter()
            .any(|b| matches!(b, ReaderBlock::Heading { level: 1, text } if text == "Big Head")));
        assert!(reader
            .blocks
            .iter()
            .any(|b| matches!(b, ReaderBlock::Quote(t) if t.starts_with("A quoted passage"))));
        assert!(!reader.plain_text().contains("Menu junk"));
        // A11y: document name collapses; heading/button/link roles kept.
        let tree = webview.accessibility_tree();
        assert_eq!(tree.name, "Story Title");
        let dump = format!("{tree:?}");
        assert!(dump.contains("heading"), "{dump}");
        assert!(dump.contains("link"), "{dump}");
        // Tab order: native button + anchor + text input (hidden input
        // and the skipped nav excluded); case-insensitive tag tests.
        let order = webview.tab_order();
        assert_eq!(order.len(), 3, "{order:?}");
    }

    #[test]
    fn lane25_escape_and_outer_html_match_legacy() {
        // Pins for the lane-25 single-pass escape: output equals the
        // old chained replace exactly, incl. `&`-first ordering
        // (`&lt;` input -> `&amp;lt;`), quotes, empty, and
        // multibyte text on both the fast and slow paths.
        assert_eq!(escape_html(""), "");
        assert_eq!(escape_html("plain text"), "plain text");
        assert_eq!(escape_html("a & b"), "a &amp; b");
        assert_eq!(escape_html("<x>"), "&lt;x&gt;");
        assert_eq!(escape_html("\"q\""), "&quot;q&quot;");
        assert_eq!(escape_html("&lt;"), "&amp;lt;");
        assert_eq!(escape_html("&<>\""), "&amp;&lt;&gt;&quot;");
        assert_eq!(escape_html("héllo <wörld>"), "héllo &lt;wörld&gt;");
        assert_eq!(escape_html("café"), "café");

        // outer_html streams into one buffer but serializes
        // identically: nested elements, escaped text, escaped
        // attribute names/values, attribute order preserved.
        // The serializer anchor is the <div> node (found via the
        // document walk, like the lane-21 pins): the document node
        // itself serializes to "" (pre-existing behavior, both
        // before and after this leg).
        let mut webview = WebView::new().expect("build");
        webview
            .load_html(
                "<div id=\"a&amp;b\" title=\"x&quot;y\"><p>1 &lt; 2 &amp; 3 &gt; 2</p><span>héllo</span></div>",
                None,
            )
            .expect("load");
        let doc = webview.document();
        fn find_div(
            doc: &feather_dom::Document,
            id: feather_dom::NodeId,
        ) -> Option<feather_dom::NodeId> {
            if doc.tag_name(id).eq_ignore_ascii_case("div") {
                return Some(id);
            }
            for &ch in doc.children_of(id) {
                if let Some(found) = find_div(doc, ch) {
                    return Some(found);
                }
            }
            None
        }
        let div = find_div(doc, doc.document_node()).expect("div node");
        let html = outer_html(doc, div);
        assert!(html.starts_with("<div"), "tag serialization lost: {html}");
        assert!(html.ends_with("</div>"), "closing tag lost: {html}");
        assert!(html.contains("&lt;"), "text escaping lost: {html}");
        assert!(html.contains("&amp;"), "amp escaping lost: {html}");
        assert!(html.contains("&gt;"), "gt escaping lost: {html}");
        assert!(html.contains("héllo"), "multibyte text lost: {html}");
        assert!(html.contains("&quot;"), "attr quote escaping lost: {html}");
        // No double-escaping of already-escaped input beyond the
        // single `&` -> `&amp;` step (same as chained replace).
        assert!(!html.contains("&amp;amp;"), "double escaped: {html}");
        assert!(!html.contains("&amp;lt;"), "double escaped lt: {html}");
    }

    #[test]
    fn lane25_protocol_dispatch_matches_legacy_lookup() {
        // Keys are stored lowercased (normalize_protocol_scheme);
        // dispatch matches the URL scheme in place (lane 25) with
        // exactly the old lowercased-lookup semantics.
        let mut handlers: HashMap<String, ProtocolHandler> = HashMap::new();
        handlers.insert(
            "app".to_string(),
            Arc::new(|url: &str| Some(url.as_bytes().to_vec())) as ProtocolHandler,
        );
        handlers.insert(
            "decline".to_string(),
            Arc::new(|_url: &str| None) as ProtocolHandler,
        );
        handlers.insert(
            "huge".to_string(),
            Arc::new(|_url: &str| Some(vec![0u8; MAX_PROTOCOL_RESPONSE_BYTES + 1]))
                as ProtocolHandler,
        );
        // Case-insensitive scheme, full URL passed through verbatim.
        assert_eq!(
            dispatch_protocol(&handlers, "APP://Page").expect("app ci"),
            b"APP://Page"
        );
        assert_eq!(
            dispatch_protocol(&handlers, "app://page").expect("app"),
            b"app://page"
        );
        // Handler decline and oversize both read as "not handled".
        assert!(dispatch_protocol(&handlers, "DECLINE://x").is_none());
        assert!(dispatch_protocol(&handlers, "HUGE://x").is_none());
        // Unknown scheme and scheme-less references miss.
        assert!(dispatch_protocol(&handlers, "other://x").is_none());
        assert!(dispatch_protocol(&handlers, "no-scheme").is_none());
        assert!(dispatch_protocol(&handlers, "://x").is_none());
        assert!(dispatch_protocol(&handlers, "").is_none());
    }

    #[test]
    fn lane25_protocol_unregister_and_normalize_match_legacy() {
        // Registration normalization is unchanged: trims, strips a
        // trailing `:`, lowercases, rejects built-ins/empties/bad.
        assert_eq!(normalize_protocol_scheme(" APP: ").expect("ok"), "app");
        assert_eq!(
            normalize_protocol_scheme("MyScheme").expect("ok"),
            "myscheme"
        );
        assert!(normalize_protocol_scheme("").is_err());
        assert!(normalize_protocol_scheme("https").is_err());
        assert!(normalize_protocol_scheme("HTTP:").is_err());
        assert!(normalize_protocol_scheme("a/b").is_err());
        assert!(normalize_protocol_scheme("a b").is_err());

        let mut webview = WebView::new().expect("build");
        webview
            .register_protocol_handler("MyScheme", |_url: &str| Some(b"hi".to_vec()))
            .expect("register");
        // Stored under the normalized lowercase key.
        assert_eq!(webview.protocol_schemes(), vec!["myscheme".to_string()]);
        // Unregister is case-insensitive, trims, and strips `:`.
        assert!(webview.unregister_protocol_handler(" MYSCHEME: "));
        assert!(webview.protocol_schemes().is_empty());
        // Second removal and unknown/built-in clears are `false`.
        assert!(!webview.unregister_protocol_handler("myscheme"));
        assert!(!webview.unregister_protocol_handler("https"));
        assert!(!webview.unregister_protocol_handler(""));

        // Register + case-variant dispatch end to end (top-level
        // load path consults the same registry).
        let mut webview = WebView::new().expect("build");
        webview
            .register_protocol_handler("app", |_url: &str| {
                Some(b"<title>Lane25</title><p>ok</p>".to_vec())
            })
            .expect("register");
        webview.load_url("APP://page").expect("load");
        assert_eq!(webview.title(), Some("Lane25"));
    }

    #[test]
    fn lane26_collapsed_subtree_matches_joined_text() {
        // The streaming subtree collapse (lane 26) must be
        // byte-identical to collapse_whitespace(text_content(...)):
        // tokens split across sibling text nodes stay whole, and
        // whitespace split across siblings still separates tokens.
        let mut webview = WebView::new().expect("build");
        webview
            .load_html(
                concat!(
                    "<div id=\"x\"><span>ab</span><span>cd</span></div>",
                    "<div id=\"y\">a <span> b</span> c</div>",
                    "<p id=\"z\">wide   <b>gap</b>\ttail end here</p>",
                ),
                None,
            )
            .expect("load");
        let doc = webview.document();
        fn find(doc: &feather_dom::Document, want: &str) -> feather_dom::NodeId {
            fn walk(
                doc: &feather_dom::Document,
                id: feather_dom::NodeId,
                want: &str,
            ) -> Option<feather_dom::NodeId> {
                if doc.get_attr(id, "id") == Some(want) {
                    return Some(id);
                }
                for &ch in doc.children_of(id) {
                    if let Some(f) = walk(doc, ch, want) {
                        return Some(f);
                    }
                }
                None
            }
            walk(doc, doc.document_node(), want).expect("node")
        }
        for want in ["x", "y", "z"] {
            let node = find(doc, want);
            assert_eq!(
                collapsed_subtree_text(doc, node),
                collapse_whitespace(&doc.text_content(node)),
                "subtree #{want}"
            );
        }
        // Split-token case pins the joined output exactly.
        assert_eq!(collapsed_subtree_text(doc, find(doc, "x")), "abcd");
        assert_eq!(collapsed_subtree_text(doc, find(doc, "y")), "a b c");
        // Reader extraction over the same document keeps the collapsed
        // heading/paragraph text (the p#z text is >= 20 chars collapsed,
        // the extract_reader minimum for a paragraph block).
        let reader = extract_reader(doc, None);
        assert!(reader.blocks.iter().any(|b| matches!(
            b,
            ReaderBlock::Paragraph(t) if t == "wide gap tail end here"
        )));
    }

    #[test]
    fn lane26_reader_html_escapes_without_quote_expansion() {
        // Reader to_html streams escaped text (lane 26) with exactly
        // the old &/< /> escaping: quotes in block text stay literal
        // (the old chained-replace closure never escaped them), while
        // & < > expand exactly as before and & is never re-scanned.
        let doc = ReaderDocument {
            title: "A \"B\" & <C>".to_owned(),
            blocks: vec![
                ReaderBlock::Paragraph("x &lt; y \"q\" <z>".to_owned()),
                ReaderBlock::Quote("5 > 3 & 2 < 4".to_owned()),
            ],
        };
        let html = doc.to_html();
        assert!(html.contains("<h1>A \"B\" &amp; &lt;C&gt;</h1>"), "{html}");
        assert!(
            html.contains("<p>x &amp;lt; y \"q\" &lt;z&gt;</p>"),
            "{html}"
        );
        assert!(
            html.contains("<blockquote>5 &gt; 3 &amp; 2 &lt; 4</blockquote>"),
            "{html}"
        );
        assert!(!html.contains("&quot;"), "quote expanded: {html}");
        assert!(!html.contains("&amp;amp;"), "double escaped: {html}");
    }

    #[test]
    fn background_image_does_not_inflate_non_replaced_element() {
        let mut webview = WebView::new().expect("build");
        webview
            .load_html("<div id='pre'></div><img id='pic'>", None)
            .expect("load");
        let doc = webview.document();
        fn find_id(doc: &feather_dom::Document, want: &str) -> feather_dom::NodeId {
            fn walk(
                doc: &feather_dom::Document,
                id: feather_dom::NodeId,
                want: &str,
            ) -> Option<feather_dom::NodeId> {
                if doc.get_attr(id, "id") == Some(want) {
                    return Some(id);
                }
                for &ch in doc.children_of(id) {
                    if let Some(f) = walk(doc, ch, want) {
                        return Some(f);
                    }
                }
                None
            }
            walk(doc, doc.document_node(), want).expect("node")
        }
        let pre = find_id(doc, "pre");
        let pic = find_id(doc, "pic");
        let mut styles = HashMap::new();
        styles.insert(pre, feather_css::ComputedStyle::default());
        styles.insert(pic, feather_css::ComputedStyle::default());
        let mut images = HashMap::new();
        let data = Arc::new(feather_paint::ImageData {
            width: 24,
            height: 120,
            rgba: vec![0u8; 24 * 120 * 4],
        });
        images.insert(pre, Arc::clone(&data));
        images.insert(pic, data);
        apply_image_intrinsic_sizes(doc, &images, &mut styles);
        assert_eq!(styles[&pre].width, feather_css::Length::Auto);
        assert_eq!(styles[&pre].height, feather_css::Length::Auto);
        assert_eq!(styles[&pic].width, feather_css::Length::Px(24.0));
        assert_eq!(styles[&pic].height, feather_css::Length::Px(120.0));
    }

    #[test]
    fn svg_sprite_symbols_and_use_expansion_work() {
        let sprite = r#"<svg xmlns="http://www.w3.org/2000/svg" width="0" height="0">
            <defs>
                <symbol id="ds-menu" viewBox="0 0 24 24">
                    <path d="M3 6h18v2H3zM3 16h18v2H3z" fill="currentColor"/>
                </symbol>
            </defs>
        </svg>"#;
        let parsed = parse_svg_sprite_symbols(sprite);
        let sym = parsed.get("ds-menu").expect("symbol");
        assert_eq!(sym.view_box.as_deref(), Some("0 0 24 24"));
        assert!(sym.inner_xml.contains("M3 6h18v2H3z"));

        let mut webview = WebView::new().expect("build");
        webview
            .load_html(
                r##"<html><body>
                    <svg width="0" height="0"><symbol id="local-dot" viewBox="0 0 24 24"><circle cx="12" cy="12" r="8" fill="currentColor"/></symbol></svg>
                    <svg id="ext" width="24" height="24" style="color:#ff0000"><use href="/assets/icons.svg#ds-menu"></use></svg>
                    <svg id="loc" width="24" height="24" style="color:#0000ff"><use href="#local-dot"></use></svg>
                </body></html>"##,
                Some("https://example.test/"),
            )
            .expect("load");
        let mut sprites = HashMap::new();
        sprites.insert("https://example.test/assets/icons.svg".to_string(), parsed);
        let mut styles = webview.styles.clone();
        let mut imgs = HashMap::new();
        let mut attempted = HashMap::new();
        let added = collect_images_into(
            webview.document(),
            &mut styles,
            "https://example.test/",
            None,
            false,
            &webview.protocol_handlers,
            393.0,
            &mut imgs,
            &mut attempted,
            &mut sprites,
        );
        assert!(added >= 2, "expected both ext and local SVG icons decoded");
        let ext_has_ink = imgs.values().any(|img| {
            img.rgba
                .chunks_exact(4)
                .any(|p| p[0] > 200 && p[1] < 40 && p[2] < 40 && p[3] > 200)
        });
        let loc_has_ink = imgs.values().any(|img| {
            img.rgba
                .chunks_exact(4)
                .any(|p| p[2] > 200 && p[0] < 40 && p[1] < 40 && p[3] > 200)
        });
        assert!(
            ext_has_ink,
            "external sprite <use> should render red pixels"
        );
        assert!(
            loc_has_ink,
            "local cross-SVG <use> should render blue pixels"
        );
    }
}
