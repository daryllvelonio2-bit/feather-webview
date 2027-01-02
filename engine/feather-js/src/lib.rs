//! `feather-js` — `JsEngine` trait + Boa impl (ADR-004, B1/P1).
//!
//! Boa runs behind [`JsEngine`] so the engine can be swapped (own VM
//! = Z5, deferred). DOM bindings (`document`, elements, timers,
//! `window.feather` IPC) live here via a `DomBridge` over
//! `feather_dom::Document`; the bridge is also the seam a future VM
//! reuses. Page scripts must never crash the host: every script
//! error becomes [`Error::Script`], and execution is fuel-bounded
//! (B1 watchdog leg, SECURITY §4).

#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

mod esm;
pub use esm::{collect_module_specifiers, rewrite_dynamic_import, transpile_module_to_script};

use boa_engine::{
    js_string,
    native_function::NativeFunctionPointer,
    object::{builtins::JsPromise, FunctionObjectBuilder, ObjectInitializer},
    property::Attribute,
    Context, JsNativeError, JsResult, JsValue, NativeFunction,
};
use feather_dom::{Document, NodeData, NodeId};
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// One queued JS `fetch(url, init)` request (B5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchRequest {
    pub id: u64,
    pub url: String,
    pub method: String,
    pub content_type: Option<String>,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// Web Storage area (B7, WHATWG): a string→string map at one origin.
pub type StorageArea = BTreeMap<String, String>;

/// Per-origin Web Storage (B7): local areas persist per origin;
/// session areas live in memory for the webview's life. Quotas are
/// enforced in chars (UTF-16 code units are approximated by Rust
/// `char` counts — a documented simplification for this leg; see
/// the PR body). `localStorage`/`sessionStorage` objects handed to
/// scripts are thin views over this store.
/// Lane-52 maintained usage cache (private; factored out of the
/// field tuple to satisfy `clippy::type_complexity`): per-origin
/// char usage for each partition plus the local grand total.
#[derive(Debug, Clone, PartialEq, Default)]
struct UsageCache {
    local: BTreeMap<String, usize>,
    session: BTreeMap<String, usize>,
    local_total: usize,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct WebStorage {
    /// Persistent (in-memory mirror of `<data_dir>/storage/`) areas
    /// keyed by origin (`scheme://host[:port]`, or the verbatim
    /// string for non-hierarchical URLs such as `about:blank`).
    pub local: BTreeMap<String, StorageArea>,
    /// Session areas keyed by origin; never written to disk.
    pub session: BTreeMap<String, StorageArea>,
    /// Lane-52 usage cache: `usage_cache[local]` maps origin →
    /// char usage of that area, and `local_total` sums the local
    /// entries. Private so every mutation path (bridge ops, host
    /// seeding via [`WebStorage::from_maps`]) keeps it exact.
    /// `None`/stale-shaped caches are rebuilt from the maps by
    /// [`WebStorage::usage_of`] on first use, so a struct literal
    /// with `..Default::default()` still quotas correctly.
    usage_cache: Option<UsageCache>,
}

impl WebStorage {
    /// Build from raw origin maps (host seeding). Computes the
    /// lane-52 usage cache once per load instead of rescanning
    /// every area on every `setItem`.
    pub fn from_maps(
        local: BTreeMap<String, StorageArea>,
        session: BTreeMap<String, StorageArea>,
    ) -> Self {
        let mut storage = Self {
            local,
            session,
            usage_cache: None,
        };
        storage.rebuild_usage_cache();
        storage
    }

    /// Recompute the per-origin + local-total usage cache from the
    /// maps (O(total chars), once per seeding/snapshot adopt).
    fn rebuild_usage_cache(&mut self) {
        let local_usage: BTreeMap<String, usize> = self
            .local
            .iter()
            .map(|(origin, area)| (origin.clone(), Self::usage(area)))
            .collect();
        let session_usage: BTreeMap<String, usize> = self
            .session
            .iter()
            .map(|(origin, area)| (origin.clone(), Self::usage(area)))
            .collect();
        let local_total = local_usage.values().sum();
        self.usage_cache = Some(UsageCache {
            local: local_usage,
            session: session_usage,
            local_total,
        });
    }

    /// Ensure the cache exists (struct-literal construction path).
    fn ensure_usage_cache(&mut self) {
        if self.usage_cache.is_none() {
            self.rebuild_usage_cache();
        }
    }

    /// Cached usage of `origin`'s area in the selected partition
    /// (`0` when absent). Callers holding `&mut` (quota path in
    /// `storage_set`) get O(1) lookup; the rescan fallback only
    /// fires on a cache-less literal.
    fn area_usage(&mut self, local: bool, origin: &str) -> usize {
        self.ensure_usage_cache();
        let Some(cache) = self.usage_cache.as_ref() else {
            return 0;
        };
        let partition = if local { &cache.local } else { &cache.session };
        partition.get(origin).copied().unwrap_or(0)
    }

    /// Cached local-total usage (all local origins).
    fn local_total(&mut self) -> usize {
        self.ensure_usage_cache();
        self.usage_cache
            .as_ref()
            .map_or(0, |cache| cache.local_total)
    }

    /// Adjust cached usage after a bridge mutation. `delta` may be
    /// negative (overwrite shrink / remove / clear); saturating
    /// ops keep a hypothetically drifted cache from wrapping —
    /// the pin test asserts exact equality with a rescan.
    fn adjust_usage(&mut self, local: bool, origin: &str, delta: i128) {
        self.ensure_usage_cache();
        let Some(cache) = self.usage_cache.as_mut() else {
            return;
        };
        let partition = if local {
            &mut cache.local
        } else {
            &mut cache.session
        };
        let entry = partition.entry(origin.to_owned()).or_insert(0);
        *entry = (*entry as i128 + delta).max(0) as usize;
        if local {
            cache.local_total = (cache.local_total as i128 + delta).max(0) as usize;
        }
    }

    /// Drop `origin`'s cached usage (area cleared / removed wholesale).
    fn drop_usage(&mut self, local: bool, origin: &str) {
        self.ensure_usage_cache();
        let Some(cache) = self.usage_cache.as_mut() else {
            return;
        };
        let partition = if local {
            &mut cache.local
        } else {
            &mut cache.session
        };
        if let Some(old) = partition.remove(origin) {
            if local {
                cache.local_total = cache.local_total.saturating_sub(old);
            }
        }
    }

    /// Total UTF-16-ish usage (key + value chars) of one area.
    pub fn usage(area: &StorageArea) -> usize {
        area.iter()
            .map(|(k, v)| k.chars().count() + v.chars().count())
            .sum()
    }

    /// Cached total for one origin area (public host view; builds
    /// the cache on first use). Equals [`WebStorage::usage`] of
    /// the live area — pinned by `lane52_web_storage_usage_cache_lossless`.
    pub fn usage_of(&mut self, local: bool, origin: &str) -> usize {
        self.area_usage(local, origin)
    }

    /// Cached local-total (public host view). Equals the sum of
    /// [`WebStorage::usage`] over every local area.
    pub fn local_total_usage(&mut self) -> usize {
        self.local_total()
    }

    /// The local or session origin map selected by `local`.
    fn local_or_session(&self, local: bool) -> &std::collections::BTreeMap<String, StorageArea> {
        if local {
            &self.local
        } else {
            &self.session
        }
    }
}

/// Max chars per area (B7 quota leg). Exceeding it throws a
/// QuotaExceededError-style RangeError (Boa has no DOMException
/// kind; the message carries the spec name).
pub const MAX_STORAGE_CHARS: usize = 5_000_000;

/// Max total chars across all local areas (bounds disk writes).
pub const MAX_LOCAL_TOTAL_CHARS: usize = 25_000_000;

/// Origin for storage keying: `scheme://host[:port]` (userinfo
/// stripped), or the verbatim URL for non-hierarchical schemes.
/// Mirrors `permission_origin` in `feather-webview` (SOP: storage
/// is partitioned by origin, SECURITY §4 / FR-F1).
pub fn storage_origin(url: &str) -> String {
    let trimmed = url.trim();
    if let Some((scheme, rest)) = trimmed.split_once("://") {
        let host_port = rest.split('/').next().unwrap_or(rest);
        let host = host_port.rsplit('@').next().unwrap_or(host_port);
        return format!("{scheme}://{host}");
    }
    trimmed.to_owned()
}

thread_local! {
    /// Bridge for the engine evaluating on this thread. Native
    /// fn-pointers (the only safe state-capturing constructor in
    /// Boa 0.21) recover it here; installed for the eval duration
    /// by [`BoaEngine::eval_internal`]. Boa contexts are
    /// single-threaded, so no cross-thread sharing occurs.
    static ACTIVE_BRIDGE: std::cell::RefCell<Option<Arc<Mutex<DomBridge>>>> =
        const { std::cell::RefCell::new(None) };
}

/// Run `f` with the active bridge lock held, if installed.
fn with_bridge<R>(f: impl FnOnce(&DomBridge) -> R) -> Option<R> {
    ACTIVE_BRIDGE.with(|cell| {
        let guard = cell.borrow();
        guard.as_ref().map(|arc| {
            let bridge = arc.lock().unwrap_or_else(|e| e.into_inner());
            f(&bridge)
        })
    })
}

/// String argument as owned Rust string (escaped form).
fn arg_string(args: &[JsValue], index: usize) -> Option<String> {
    args.get(index)
        .and_then(JsValue::as_string)
        .map(|s| s.to_std_string_escaped())
}

/// WebIDL DOMString conversion (B7): `undefined`/`null` become
/// `"undefined"`/`"null"`; everything else goes through `String()`
/// (objects included — no native alloc). `ctx` is only consulted
/// for the `to_string` fallback; string/number/bool short-circuit.
fn arg_dom_string(args: &[JsValue], index: usize, ctx: &mut boa_engine::Context) -> String {
    let Some(value) = args.get(index) else {
        return "undefined".to_owned();
    };
    if value.is_undefined() {
        return "undefined".to_owned();
    }
    if value.is_null() {
        return "null".to_owned();
    }
    if let Some(s) = value.as_string() {
        return s.to_std_string_escaped();
    }
    if let Some(n) = value.as_number() {
        // JS Number→String: integers print without ".0".
        if n.is_finite() && n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_992.0 {
            return (n as i64).to_string();
        }
        return n.to_string();
    }
    if let Some(b) = value.as_boolean() {
        return if b { "true" } else { "false" }.to_owned();
    }
    value
        .to_string(ctx)
        .map(|s| s.to_std_string_escaped())
        .unwrap_or_default()
}

/// Number argument.
fn arg_number(args: &[JsValue], index: usize) -> Option<f64> {
    args.get(index).and_then(JsValue::as_number)
}

/// `__nodeId` hidden marker on element wrappers.
fn node_id_of(value: &JsValue, ctx: &mut boa_engine::Context) -> Option<NodeId> {
    let obj = value.as_object()?;
    let marker = obj.get(js_string!("__nodeId"), ctx).ok()?;
    marker.as_number().map(|n| n as NodeId)
}

/// Build a callable JS function value from a native fn-pointer.
fn native_fn(ctx: &mut boa_engine::Context, ptr: NativeFunctionPointer, name: &str) -> JsValue {
    JsValue::from(
        FunctionObjectBuilder::new(ctx.realm(), NativeFunction::from_fn_ptr(ptr))
            .name(js_string!(name))
            .length(1)
            .build(),
    )
}

/// Errors returned by JS execution.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Script raised an exception (page error, never a host crash).
    #[error("js error: {0}")]
    Script(String),
    /// JS support is not compiled in (`js` feature off).
    #[error("javascript disabled")]
    Disabled,
    /// Execution exceeded the fuel/step budget (B1 watchdog).
    #[error("script exceeded execution budget")]
    BudgetExceeded,
}

/// Strip top-level `import`/`export` statements from a module script
/// so it can run as a classic script (forgiving fallback for bundles
/// whose imports cannot be resolved by this engine). Handles:
/// `import x from '...'`, `import '...'`, `import{...}`, `import*...`,
/// `export const/function/class/default ...`, `export { ... }`,
/// `export * ...`, and rewrites `import.meta` to a minimal classic
/// object literal. Dynamic `import(...)` is left alone (valid classic
/// syntax). Recognizes statement starts after newlines, `;`, comments,
/// and top-level `}` so minified single-line bundles strip cleanly.
/// Strings/comments are skipped and multi-byte UTF-8 is copied
/// byte-exact (never `byte as char`).
fn strip_module_syntax(script: &str) -> String {
    let bytes = script.as_bytes();
    let mut out = String::with_capacity(script.len());
    let mut i = 0usize;
    let mut at_stmt_start = true;
    let mut brace_depth = 0usize;
    let mut prev_ident = false;
    while i < bytes.len() {
        let b = bytes[i];
        // Skip whitespace tracking statement-start state.
        if b == b'\n' {
            out.push('\n');
            i += 1;
            at_stmt_start = true;
            prev_ident = false;
            continue;
        }
        if b.is_ascii_whitespace() {
            out.push(b as char);
            i += 1;
            continue;
        }
        // Comments: preserve text without resetting at_stmt_start so
        // `/*banner*/import{...}` still strips cleanly.
        if b == b'/' && i + 1 < bytes.len() {
            if bytes[i + 1] == b'/' {
                let start = i;
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                out.push_str(&script[start..i]);
                prev_ident = false;
                continue;
            }
            if bytes[i + 1] == b'*' {
                let start = i;
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                i = (i + 2).min(bytes.len());
                out.push_str(&script[start..i]);
                prev_ident = false;
                continue;
            }
        }
        let rest = &script[i..];
        let rb = rest.as_bytes();
        // Rewrite `import.meta` (invalid in classic scripts) outside
        // property accesses (`x.import.meta` / `myimport.meta`).
        if !prev_ident && rb.starts_with(b"import.meta") {
            let after = rb.get(11).copied().unwrap_or(0);
            let is_ident_cont = after.is_ascii_alphanumeric() || after == b'_' || after == b'$';
            if !is_ident_cont {
                out.push_str(
                    "({url:String((globalThis.location&&globalThis.location.href)||\"\"),env:{}})",
                );
                i += 11;
                at_stmt_start = false;
                prev_ident = false;
                continue;
            }
        }
        if at_stmt_start {
            let is_unambiguous_import = rb.starts_with(b"import")
                && matches!(rb.get(6).copied(), Some(b'{' | b'*' | b'\'' | b'"'));
            let is_unambiguous_export =
                rb.starts_with(b"export") && matches!(rb.get(6).copied(), Some(b'{' | b'*'));
            let is_import = is_unambiguous_import
                || (brace_depth == 0
                    && rb.starts_with(b"import")
                    && matches!(rb.get(6).copied(), Some(b' ' | b'\t')));
            let is_export = is_unambiguous_export
                || (brace_depth == 0
                    && rb.starts_with(b"export")
                    && matches!(rb.get(6).copied(), Some(b' ' | b'\t' | b'\'' | b'"')));
            if is_import || is_export {
                // Consume the statement: to the terminating ';' or
                // newline at brace-depth 0 (import/export declarations
                // without ';' end at newline).
                let (consumed, keep_prefix) = consume_module_stmt(rest, is_export);
                if is_export {
                    // `export default <expr>` / `export const x` /
                    // `export function f` keep their payload.
                    out.push_str(keep_prefix);
                }
                i += consumed;
                at_stmt_start = keep_prefix.is_empty()
                    || keep_prefix.ends_with(';')
                    || keep_prefix.ends_with('\n');
                prev_ident = false;
                continue;
            }
        }
        // Copy string/template literals byte-exact.
        if b == b'"' || b == b'\'' || b == b'`' {
            let quote = b;
            let start = i;
            i += 1;
            while i < bytes.len() {
                let c = bytes[i];
                i += 1;
                if c == b'\\' && i < bytes.len() {
                    i += 1;
                    continue;
                }
                if c == quote {
                    break;
                }
            }
            out.push_str(&script[start..i]);
            at_stmt_start = false;
            prev_ident = false;
            continue;
        }
        // Track braces & statement terminators at top level.
        match b {
            b'{' => {
                brace_depth += 1;
                out.push('{');
                i += 1;
                at_stmt_start = false;
                prev_ident = false;
                continue;
            }
            b'}' => {
                brace_depth = brace_depth.saturating_sub(1);
                out.push('}');
                i += 1;
                at_stmt_start = brace_depth == 0;
                prev_ident = false;
                continue;
            }
            b';' => {
                out.push(';');
                i += 1;
                at_stmt_start = brace_depth == 0;
                prev_ident = false;
                continue;
            }
            _ => {}
        }
        // Multi-byte scalar: copy the whole char, advance by its width.
        let ch_len = rest.chars().next().map(|c| c.len_utf8()).unwrap_or(1);
        out.push_str(&script[i..i + ch_len]);
        i += ch_len;
        prev_ident = b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b == b'.';
        if !b.is_ascii_whitespace() {
            at_stmt_start = false;
        }
    }
    out
}

/// Consume one import/export statement from `rest` (statement start
/// at 0). Returns `(bytes_consumed, payload_to_keep)` where the
/// payload is empty for pure imports and the declaration/expression
/// for exports (`export const` → `const`, `export default` → the
/// expression text).
fn consume_module_stmt(rest: &str, is_export: bool) -> (usize, &str) {
    let bytes = rest.as_bytes();
    // Find statement end: ';' or newline at depth 0, skipping strings.
    let mut depth = 0i32;
    let mut i = 0usize;
    let mut in_str: u8 = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if in_str != 0 {
            if b == b'\\' {
                i += 1;
            } else if b == in_str {
                in_str = 0;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' | b'\'' | b'`' => in_str = b,
            b'{' | b'(' | b'[' => depth += 1,
            b'}' | b')' | b']' => {
                if depth == 0 && b == b'}' {
                    // Closing brace of `export { ... };` — statement
                    // continues to ';' or newline; keep scanning.
                } else {
                    depth -= 1;
                    if depth < 0 {
                        depth = 0;
                    }
                }
            }
            b';' if depth == 0 => {
                i += 1;
                break;
            }
            b'\n' if depth == 0 => break,
            _ => {}
        }
        i += 1;
    }
    if !is_export {
        return (i, "");
    }
    // Export payload: strip `export`, `export default`, `export *`.
    let stmt = &rest[..i];
    let after_kw = stmt.trim_start_matches(|c: char| c.is_whitespace());
    let after_export = &after_kw[6.min(after_kw.len())..];
    let payload = after_export.trim_start();
    if let Some(p) = payload.strip_prefix("default") {
        if p.is_empty() || p.starts_with(|c: char| c.is_whitespace() || c == '{' || c == '(') {
            return (i, p.trim_start());
        }
    }
    if payload.starts_with('*') {
        return (i, "");
    }
    if payload.starts_with('{') {
        // `export { a, b };` — no runtime payload.
        return (i, "");
    }
    (i, payload)
}

/// Remove top-level `import ...` declaration lines only (exports
/// preserved). Companion to [`strip_module_syntax`] for the module
/// parse path, where `export` is legal but unresolvable `import`
/// specifiers panic Boa's linker (no module loader registered).
fn strip_import_declarations(script: &str) -> String {
    let mut out = String::with_capacity(script.len());
    for line in script.lines() {
        let trimmed = line.trim_start();
        let low = trimmed.to_ascii_lowercase();
        let is_import = low.starts_with("import ")
            || low.starts_with("import\t")
            || low.starts_with("import\'")
            || low.starts_with("import\"")
            || low.starts_with("import{")
            || low.starts_with("import*");
        if is_import {
            out.push('\n');
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// The scripting engine behind which Boa (MVP) or a future VM sits.
pub trait JsEngine {
    /// Evaluate `script`, returning its completion value as JSON text.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Script`] on a script exception and
    /// [`Error::BudgetExceeded`] when the step budget is exhausted.
    fn eval(&mut self, script: &str) -> Result<String, Error>;

    /// Evaluate `script` as an ES module (`<script type="module">`
    /// entry chunks). Default: classic eval (implementations without
    /// module support degrade forgivingly).
    fn eval_module(&mut self, script: &str) -> Result<String, Error> {
        self.eval(script)
    }
}

/// Default per-eval wall budget: an infinite `while(1){}` must fail
/// fast as a page error, not hang the host thread (B1, SECURITY §4).
/// Sized generously enough for large real-world bundles on slower mobile
/// or emulator CPUs (e.g. YouTube `base.js`).
pub const DEFAULT_EVAL_BUDGET: std::time::Duration = std::time::Duration::from_secs(25);

/// Shared DOM bridge state: the document plus the timer/microtask
/// queues drained between tasks (B4). The document and timers live
/// behind mutexes so native callbacks (which receive only the
/// bridge lock via the thread-local) can mutate them safely
/// without capturing state.
#[derive(Default)]
pub struct DomBridge {
    document: Arc<Mutex<Document>>,
    /// Generation counter incremented on every `set_document` call so
    /// JS DOM wrapper caches invalidate automatically on document swaps.
    doc_gen: Mutex<u64>,
    /// Pending timers: (deadline, seq, source). FIFO per deadline.
    timers: Mutex<Vec<(Instant, u64, String)>>,
    seq: Mutex<u64>,
    /// Web Storage (B7): origin-partitioned local/session areas.
    /// Host (`feather-webview`) seeds/swaps this per load and
    /// persists local areas under `data_dir`; scripts mutate it via
    /// the `localStorage`/`sessionStorage` views.
    storage: Mutex<WebStorage>,
    /// Origin scripts currently run as (B7 partition key). Empty =
    /// no page origin yet (storage views still answer against "").
    page_origin: Mutex<String>,
    /// Pending JS→host IPC invokes (E2, API-SPEC §3/§4): (id, method,
    /// JSON args). `window.feather.invoke()` pushes here; the host
    /// (`feather-webview`) drains them after each eval turn, gates
    /// each method through the F2 sandbox policy, forwards granted
    /// ones as `WebViewEvent::Ipc`, and resolves the page promise
    /// via `queue_ipc_result`.
    ipc_queue: Mutex<VecDeque<(u64, String, String)>>,
    /// Host→JS pushes waiting for the page's `window.feather.onInvoke`
    /// registration (E2): (method, JSON text). Queued when no handler
    /// is installed yet; flushed on registration and on the next
    /// host turn.
    ipc_push_queue: Mutex<VecDeque<(String, String)>>,
    /// E3/H3 console capture (FR-E2, FR-B1 logging part): page
    /// `console.*` calls + script errors queued by the JS natives,
    /// drained by the host (`feather-webview` forwards them as
    /// `WebViewEvent::Console`). `(level, text)` where level is
    /// `log|info|warn|error`. In-memory only, capped so a hostile
    /// page looping `console.log` cannot grow host memory.
    console_messages: Mutex<VecDeque<(String, String)>>,
    /// Pending JS `fetch(url)` requests (B5): `(id, raw_url)`.
    /// Drained by `feather-webview` through `feather-net` (honoring
    /// HTTPS-only, mixed-content, cookies, cache, and custom schemes).
    fetch_queue: Mutex<VecDeque<FetchRequest>>,
    fetch_seq: Mutex<u64>,
    /// Host-seeded media state (closeout3): CSS viewport width for
    /// `matchMedia` native evaluation. 0 = unset (shim defaults 390).
    media_width: Mutex<u32>,
    media_dark: Mutex<bool>,
    /// Host-seeded border-box layout rects per node id: [x, y, width,
    /// height] in page CSS pixels. Filled from the host's layout pass
    /// before each script eval/turn so DOM measurement APIs
    /// (`getBoundingClientRect`, `clientWidth`, `offsetHeight`, ...)
    /// answer real geometry instead of zeros.
    layout_rects: Mutex<std::collections::HashMap<u64, [f32; 4]>>,
    /// Host-seeded computed-style snapshot: node id -> (property,
    /// value) pairs from the last cascade. `getComputedStyle`
    /// answers from this (display/visibility/opacity/color at
    /// minimum) instead of echoing inline style only.
    computed_styles: Mutex<std::collections::HashMap<u64, Vec<(String, String)>>>,
    /// Dynamically fetched `<link rel="stylesheet">` CSS bodies queued
    /// by JS for the host to merge into `stylesheet_snapshot`.
    dynamic_css: Mutex<VecDeque<String>>,
    dynamic_css_bytes: Mutex<usize>,
}

impl DomBridge {
    /// Create a bridge over a fresh empty document.
    pub fn new() -> Self {
        Self::default()
    }

    /// Seed media-eval state (host per-load: CSS width + scheme).
    pub fn set_media_state(&self, width: u32, dark: bool) {
        *self.media_width.lock().unwrap_or_else(|e| e.into_inner()) = width;
        *self.media_dark.lock().unwrap_or_else(|e| e.into_inner()) = dark;
    }

    /// Replace the computed-style snapshot (host per-load/adoption).
    pub fn set_computed_styles(&self, m: std::collections::HashMap<u64, Vec<(String, String)>>) {
        *self
            .computed_styles
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = m;
    }

    /// Replace the layout-rect snapshot (host before each eval/turn).
    pub fn set_layout_rects(&self, rects: std::collections::HashMap<u64, [f32; 4]>) {
        *self.layout_rects.lock().unwrap_or_else(|e| e.into_inner()) = rects;
    }

    /// Border-box layout rect for one node: `[x, y, width, height]`.
    pub fn layout_rect(&self, node: u64) -> Option<[f32; 4]> {
        self.layout_rects
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&node)
            .copied()
    }

    /// One computed property for a node from the snapshot.
    pub fn computed_property(&self, node: u64, property: &str) -> Option<String> {
        let guard = self
            .computed_styles
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.get(&node).and_then(|pairs| {
            pairs
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(property))
                .map(|(_, v)| v.clone())
        })
    }

    /// Allocate a monotonic id for a JS `fetch(url)` call (B5).
    pub fn next_fetch_id(&self) -> u64 {
        let mut seq = self.fetch_seq.lock().unwrap_or_else(|e| e.into_inner());
        *seq = seq.wrapping_add(1).max(1);
        *seq
    }

    /// Queue a JS `fetch(url, init)` request (bounded at [`MAX_QUEUED_IPC`]).
    pub fn push_fetch(&self, req: FetchRequest) {
        let mut q = self.fetch_queue.lock().unwrap_or_else(|e| e.into_inner());
        if q.len() >= MAX_QUEUED_IPC {
            q.pop_front();
        }
        q.push_back(req);
    }

    /// Drain all queued JS `fetch(url, init)` requests in FIFO order.
    pub fn drain_fetches(&self) -> Vec<FetchRequest> {
        let mut q = self.fetch_queue.lock().unwrap_or_else(|e| e.into_inner());
        q.drain(..).collect()
    }

    /// Drain up to `max` queued JS `fetch(url, init)` requests in FIFO
    /// order, leaving any excess requests queued for a subsequent turn.
    pub fn drain_fetches_up_to(&self, max: usize) -> Vec<FetchRequest> {
        let mut q = self.fetch_queue.lock().unwrap_or_else(|e| e.into_inner());
        let take = q.len().min(max);
        q.drain(..take).collect()
    }

    /// Queue a dynamically loaded stylesheet (capped at 32 sheets / 4 MB total).
    pub fn push_dynamic_css(&self, css: String) {
        const MAX_DYNAMIC_CSS_SHEETS: usize = 32;
        const MAX_DYNAMIC_CSS_BYTES: usize = 4 * 1024 * 1024;
        if css.is_empty() {
            return;
        }
        let mut q = self.dynamic_css.lock().unwrap_or_else(|e| e.into_inner());
        let mut total = self
            .dynamic_css_bytes
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if q.len() >= MAX_DYNAMIC_CSS_SHEETS
            || total.saturating_add(css.len()) > MAX_DYNAMIC_CSS_BYTES
        {
            return;
        }
        *total += css.len();
        q.push_back(css);
    }

    /// Drain queued dynamically loaded stylesheets in FIFO order.
    pub fn drain_dynamic_css(&self) -> Vec<String> {
        let mut q = self.dynamic_css.lock().unwrap_or_else(|e| e.into_inner());
        q.drain(..).collect()
    }

    /// Replace the bridged document (page load swaps it wholesale).
    pub fn set_document(&self, doc: Document) {
        if let Ok(mut guard) = self.document.lock() {
            *guard = doc;
        }
        let mut gen = self.doc_gen.lock().unwrap_or_else(|e| e.into_inner());
        *gen = gen.wrapping_add(1);
    }

    /// Monotonic document replacement generation for JS wrapper cache keys.
    pub fn document_generation(&self) -> u64 {
        *self.doc_gen.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Run `f` against the document.
    pub fn with_document<R>(&self, f: impl FnOnce(&mut Document) -> R) -> R {
        let mut guard = self.document.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut guard)
    }

    /// Clone the bridged document (host adopts script mutations).
    pub fn with_document_clone(&self) -> Document {
        self.with_document(|d| d.clone_without_listeners())
    }

    /// Snapshot the document's mutation version (style/layout
    /// invalidation, FR-B2: mutations reflect within a frame).
    pub fn document_version(&self) -> u64 {
        self.with_document(|d| d.version())
    }

    /// Arena slot count of the bridged document (host change-check:
    /// pairs with `document_version` so a wholesale document swap
    /// with a coincidentally equal version still re-bridges).
    pub fn document_node_count(&self) -> usize {
        self.with_document(|d| d.node_count())
    }

    /// Queue a timer (B4). Returns the timer id (1-based).
    pub fn set_timeout(&self, source: String, delay_ms: u64) -> u64 {
        let mut seq = self.seq.lock().unwrap_or_else(|e| e.into_inner());
        *seq = seq.wrapping_add(1).max(1);
        let id = *seq;
        let deadline = Instant::now() + std::time::Duration::from_millis(delay_ms);
        self.timers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((deadline, id, source));
        id
    }

    /// Highest timer id allocated so far. Timers queued during an
    /// event-loop turn get ids above the turn's watermark, so the turn
    /// runs only tasks that were already pending when it started (a
    /// self-rescheduling `setInterval` cannot re-enter the same turn).
    pub fn timer_watermark(&self) -> u64 {
        *self.seq.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Pop the next due timer source, if any (B4 task queue).
    pub fn next_due_timer(&self) -> Option<String> {
        self.next_due_timer_upto(u64::MAX)
    }

    /// Pop the next due timer whose id is at most `max_id` (B4 task queue).
    pub fn next_due_timer_upto(&self, max_id: u64) -> Option<String> {
        let now = Instant::now();
        let mut timers = self.timers.lock().unwrap_or_else(|e| e.into_inner());
        let pos = timers
            .iter()
            .position(|(deadline, id, _)| *deadline <= now && *id <= max_id)?;
        Some(timers.remove(pos).2)
    }

    /// Number of pending timers.
    pub fn pending_timers(&self) -> usize {
        self.timers.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    // ---- Web Storage (B7) ----

    /// Origin scripts currently run as (storage partition key).
    pub fn page_origin(&self) -> String {
        self.page_origin
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Set the page origin + seed the given local/session areas
    /// (host does this on every load before running scripts).
    pub fn set_page_origin_and_storage(&self, origin: String, storage: WebStorage) {
        let mut o = self.page_origin.lock().unwrap_or_else(|e| e.into_inner());
        *o = origin;
        let mut s = self.storage.lock().unwrap_or_else(|e| e.into_inner());
        *s = storage;
    }

    /// Clone the current storage (host persists local areas).
    pub fn storage_snapshot(&self) -> WebStorage {
        self.storage
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Replace storage wholesale (host load seeding / tests).
    pub fn set_storage(&self, storage: WebStorage) {
        let mut s = self.storage.lock().unwrap_or_else(|e| e.into_inner());
        *s = storage;
    }

    fn page_origin_locked(&self) -> std::sync::MutexGuard<'_, String> {
        self.page_origin.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn storage_get(&self, local: bool, key: &str) -> Option<String> {
        let origin_guard = self.page_origin_locked();
        let origin: &str = &origin_guard;
        let guard = self.storage.lock().unwrap_or_else(|e| e.into_inner());
        let areas = if local { &guard.local } else { &guard.session };
        areas.get(origin).and_then(|a| a.get(key).cloned())
    }

    fn storage_set(&self, local: bool, key: String, value: String) -> Result<(), &'static str> {
        let origin_guard = self.page_origin_locked();
        let origin: &str = &origin_guard;
        let mut guard = self.storage.lock().unwrap_or_else(|e| e.into_inner());
        // Lane-52: quota projections read the maintained usage
        // cache (O(1)) instead of rescanning every entry of the
        // area — and, for local, every origin — on every setItem
        // (was O(area) + O(all-local) per write, O(n²) per burst).
        // `replaced` still needs the old value's char count; one
        // map probe, no scan. Cache is rebuilt lazily for
        // cache-less struct literals, so decisions are identical.
        let area_usage = guard.area_usage(local, origin);
        let replaced = guard
            .local_or_session(local)
            .get(origin)
            .and_then(|a| a.get(&key))
            .map(|old| key.chars().count() + old.chars().count())
            .unwrap_or(0);
        let added = key.chars().count() + value.chars().count();
        if area_usage - replaced + added > MAX_STORAGE_CHARS {
            return Err("quota exceeded");
        }
        if local {
            let total = guard.local_total();
            if total - replaced + added > MAX_LOCAL_TOTAL_CHARS {
                return Err("quota exceeded");
            }
        }
        let areas = if local {
            &mut guard.local
        } else {
            &mut guard.session
        };
        // Entry API needs an owned key only on the vacant branch:
        // a hit reuses the stored String without cloning the origin.
        match areas.get_mut(origin) {
            Some(area) => {
                area.insert(key, value);
            }
            None => {
                let mut area = StorageArea::new();
                area.insert(key, value);
                areas.insert(origin.to_owned(), area);
            }
        }
        guard.adjust_usage(local, origin, added as i128 - replaced as i128);
        Ok(())
    }

    fn storage_remove(&self, local: bool, key: &str) {
        let origin_guard = self.page_origin_locked();
        let origin: &str = &origin_guard;
        let mut guard = self.storage.lock().unwrap_or_else(|e| e.into_inner());
        // Lane-52: capture the removed entry's chars before the
        // delete so the cache decrements exactly (no rescan).
        let removed_chars = guard
            .local_or_session(local)
            .get(origin)
            .and_then(|a| a.get(key))
            .map(|v| key.chars().count() + v.chars().count());
        let areas = if local {
            &mut guard.local
        } else {
            &mut guard.session
        };
        if let Some(area) = areas.get_mut(origin) {
            area.remove(key);
        }
        if let Some(chars) = removed_chars {
            guard.adjust_usage(local, origin, -(chars as i128));
        }
    }

    fn storage_clear(&self, local: bool) {
        let origin_guard = self.page_origin_locked();
        let origin: &str = &origin_guard;
        let mut guard = self.storage.lock().unwrap_or_else(|e| e.into_inner());
        let areas = if local {
            &mut guard.local
        } else {
            &mut guard.session
        };
        if let Some(area) = areas.get_mut(origin) {
            area.clear();
        }
        guard.drop_usage(local, origin);
    }

    fn storage_key(&self, local: bool, index: usize) -> Option<String> {
        let origin_guard = self.page_origin_locked();
        let origin: &str = &origin_guard;
        let guard = self.storage.lock().unwrap_or_else(|e| e.into_inner());
        let areas = if local { &guard.local } else { &guard.session };
        areas.get(origin).and_then(|a| a.keys().nth(index).cloned())
    }

    fn storage_len(&self, local: bool) -> usize {
        let origin_guard = self.page_origin_locked();
        let origin: &str = &origin_guard;
        let guard = self.storage.lock().unwrap_or_else(|e| e.into_inner());
        let areas = if local { &guard.local } else { &guard.session };
        areas.get(origin).map(|a| a.len()).unwrap_or(0)
    }

    // ---- IPC (E2, API-SPEC §3/§4) ----

    /// Queue one page→host invoke. Bounded: at most 1024 invokes are
    /// held (oldest dropped — the page promise never resolves, the
    /// same posture as a dropped console entry; the host thread is
    /// never blocked by a page flooding IPC).
    pub fn push_ipc(&self, id: u64, method: &str, args_json: &str) {
        let mut guard = self.ipc_queue.lock().unwrap_or_else(|e| e.into_inner());
        if guard.len() >= MAX_QUEUED_IPC {
            guard.pop_front();
        }
        guard.push_back((id, method.to_owned(), args_json.to_owned()));
    }

    /// Drain queued page→host invokes in emission order (exactly
    /// once). Returns `(id, method, JSON args text)` triples.
    pub fn drain_ipc(&self) -> Vec<(u64, String, String)> {
        let mut guard = self.ipc_queue.lock().unwrap_or_else(|e| e.into_inner());
        guard.drain(..).collect()
    }

    /// Number of queued (undrained) page→host invokes.
    pub fn pending_ipc(&self) -> usize {
        self.ipc_queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len()
    }

    /// Next IPC invoke id (E2): monotonic, sharing the bridge seq
    /// space with timer ids so ids never repeat within a bridge
    /// lifetime (page resolver names `__featherResolve{id}` /
    /// `__featherReject{id}` therefore never collide).
    pub fn next_ipc_id(&self) -> u64 {
        let mut seq = self.seq.lock().unwrap_or_else(|e| e.into_inner());
        *seq = seq.wrapping_add(1).max(1);
        *seq
    }

    /// Queue one host→JS push for delivery to the page's
    /// `window.feather.onInvoke` handler on the next host turn (or
    /// immediately on registration). Bounded at 1024 (oldest dropped).
    pub fn push_ipc_push(&self, method: &str, args_json: &str) {
        let mut guard = self
            .ipc_push_queue
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if guard.len() >= MAX_QUEUED_IPC {
            guard.pop_front();
        }
        guard.push_back((method.to_owned(), args_json.to_owned()));
    }

    /// Drain queued host→JS pushes in emission order (exactly once).
    pub fn drain_ipc_pushes(&self) -> Vec<(String, String)> {
        let mut guard = self
            .ipc_push_queue
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.drain(..).collect()
    }

    /// Queue an IPC result for delivery to the page: on the next
    /// host-driven eval turn the engine resolves/rejects the stored
    /// promise for `id` (see `BoaEngine::deliver_pending_ipc`). The
    /// result scripts are built from the JSON text and a boxed
    /// resolver name — never from page text — so they cannot be
    /// influenced by the method/args strings.
    pub fn queue_ipc_result(&self, id: u64, result_json: &str) {
        let resolver = format!("__featherResolve{id}");
        let script = format!(
            "if (globalThis.{resolver}) {{ globalThis.{resolver}({result_json}); \
             globalThis.{resolver} = undefined; }}"
        );
        let _ = self.set_timeout(script, 0);
    }

    /// Queue an IPC rejection (unknown/denied method or host error):
    /// the page promise rejects with the JSON-RPC-style error object
    /// `{code, message}` (API-SPEC §4: unknown method ⇒ -32601).
    pub fn queue_ipc_error(&self, id: u64, code: i64, message: &str) {
        let obj = serde_json::json!({ "code": code, "message": message }).to_string();
        let resolver = format!("__featherReject{id}");
        let script = format!(
            "if (globalThis.{resolver}) {{ globalThis.{resolver}({obj}); \
             globalThis.{resolver} = undefined; }}"
        );
        let _ = self.set_timeout(script, 0);
    }

    /// Queue one console message (E3/H3). `level` is one of
    /// `log|info|warn|error` (unknown levels normalize to `log`);
    /// text is capped at 16 Ki chars and the queue at 1024 entries
    /// (oldest dropped) so hostile pages cannot exhaust host memory.
    pub fn push_console(&self, level: &str, text: &str) {
        const MAX_QUEUE: usize = 1024;
        const MAX_TEXT: usize = 16 * 1024;
        let level = match level {
            "info" | "warn" | "error" => level.to_owned(),
            _ => "log".to_owned(),
        };
        let text: String = text.chars().take(MAX_TEXT).collect();
        let mut queue = self
            .console_messages
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if queue.len() >= MAX_QUEUE {
            queue.pop_front();
        }
        queue.push_back((level, text));
    }

    /// Drain queued console messages in emission order (E3/H3):
    /// the host forwards each as a console event after the eval
    /// that produced it. Drains exactly once (queue is emptied).
    pub fn drain_console(&self) -> Vec<(String, String)> {
        let mut guard = self
            .console_messages
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.drain(..).collect()
    }
}

/// Boa-backed [`JsEngine`] (B1). DOM surface (B2/B3/B4):
/// `document.querySelector(All)`, `document.createElement`,
/// `document.createTextNode`, element `id/className/textContent/
/// classList/style/appendChild/addEventListener`, `setTimeout`,
/// `setInterval` (one-shot leg), and Promise microtasks (Boa jobs).
pub struct BoaEngine {
    /// `None` when context construction failed (no Intl provider):
    /// the engine is inert and evals return `Error::Disabled`.
    context: Option<boa_engine::Context>,
    bridge: Arc<Mutex<DomBridge>>,
    eval_deadline: Option<Instant>,
}

impl BoaEngine {
    /// Create an engine with DOM bindings installed.
    ///
    /// Context construction goes through `Context::builder()`
    /// (not `Context::default()`, which panics when the `intl`
    /// feature has no bundled provider — see the standalone
    /// workspace). On failure the engine is inert: every eval
    /// returns [`Error::Disabled`] instead of panicking (FR-B1:
    /// page errors never crash the host).
    pub fn new() -> Self {
        let bridge = Arc::new(Mutex::new(DomBridge::new()));
        let context = boa_engine::Context::builder().build().ok();
        if let Some(context) = context {
            let mut context = context;
            // Cap JS call recursion below the OS thread stack guard (8 MB on
            // Android main/feather-engine threads) so deeply nested site
            // scripts throw instead of overflowing, while still allowing
            // real-world RxJS/Angular/React call chains (~12 frames/step).
            context.runtime_limits_mut().set_recursion_limit(384);
            context.runtime_limits_mut().set_stack_size_limit(1_048_576);
            install_dom(&mut context);
            Self {
                context: Some(context),
                bridge,
                eval_deadline: None,
            }
        } else {
            Self {
                context: None,
                bridge,
                eval_deadline: None,
            }
        }
    }

    /// Shared bridge handle (hosts inspect version / drain timers).
    pub fn bridge(&self) -> Arc<Mutex<DomBridge>> {
        Arc::clone(&self.bridge)
    }

    /// Host→JS IPC delivery (E2): drain queued pushes and invoke the
    /// page's `window.feather` `onInvoke` handler for each, in order
    /// (exactly once). Returns the number of pushes delivered.
    /// If no handler is registered yet the queue is left intact
    /// (pushes are never dropped before the page can receive them).
    /// Page `invoke()` promise results are delivered separately: they
    /// ride the timer queue (`DomBridge::queue_ipc_result`) and run
    /// on the next `run_event_loop_turn`.
    pub fn deliver_pending_ipc(&mut self) -> usize {
        // Probe first: draining without a registered handler would
        // silently drop pushes queued before `onInvoke` registration.
        let has_handler = matches!(
            self.eval("typeof globalThis.__featherOnInvoke === 'function'"),
            Ok(text) if text == "true"
        );
        if !has_handler {
            return 0;
        }
        let pushes = {
            let bridge = self.bridge.lock().unwrap_or_else(|e| e.into_inner());
            bridge.drain_ipc_pushes()
        };
        let mut delivered = 0usize;
        for (method, args_json) in pushes {
            let call = format!("globalThis.__featherOnInvoke({method:?}, {args_json});");
            if self.eval(&call).is_err() {
                // Page errors are logged, never propagated (FR-B1);
                // a throwing handler drops that push (timers posture).
                tracing::warn!(target: "feather_js", "ipc push handler failed");
            }
            delivered += 1;
        }
        delivered
    }

    /// Resolve a pending JS `fetch(url)` Promise with a Response object.
    pub fn resolve_fetch(
        &mut self,
        id: u64,
        status: u16,
        content_type: &str,
        url: &str,
        body: &str,
    ) {
        let ct_json = serde_json::to_string(content_type).unwrap_or_else(|_| "\"\"".to_owned());
        let url_json = serde_json::to_string(url).unwrap_or_else(|_| "\"\"".to_owned());
        let body_json = serde_json::to_string(body).unwrap_or_else(|_| "\"\"".to_owned());
        let script = format!(
            "if (typeof globalThis.__featherResolveFetch === 'function') globalThis.__featherResolveFetch({id}, {status}, {ct_json}, {url_json}, {body_json});"
        );
        if self.eval(&script).is_err() {
            tracing::warn!(target: "feather_js", "fetch resolve delivery failed");
        }
    }

    /// Reject a pending JS `fetch(url)` Promise with an Error message.
    pub fn reject_fetch(&mut self, id: u64, message: &str) {
        let msg_json =
            serde_json::to_string(message).unwrap_or_else(|_| "\"fetch failed\"".to_owned());
        let script = format!(
            "if (typeof globalThis.__featherRejectFetch === 'function') globalThis.__featherRejectFetch({id}, {msg_json});"
        );
        if self.eval(&script).is_err() {
            tracing::warn!(target: "feather_js", "fetch reject delivery failed");
        }
    }

    /// Run one event-loop turn: due timers + microtasks (B4).
    /// Returns the number of tasks executed.
    pub fn run_event_loop_turn(&mut self) -> usize {
        let mut ran = 0usize;
        // Only run timers that were already pending when the turn
        // started: an interval that reschedules itself while its
        // callback is slower than its delay would otherwise stay due
        // forever and execute all 1024 budget slots back-to-back.
        let watermark = self
            .bridge
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .timer_watermark();
        loop {
            let source = {
                let bridge = self.bridge.lock().unwrap_or_else(|e| e.into_inner());
                bridge.next_due_timer_upto(watermark)
            };
            let Some(source) = source else { break };
            ran += 1;
            if let Err(err) = self.eval(&source) {
                // Page errors are logged, never propagated (FR-B1).
                tracing::warn!(target: "feather_js", "timer task failed: {err}");
                self.bridge
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push_console("error", &format!("timer task failed: {err}"));
            }
            if ran >= 1024 {
                break; // frame budget guard (FR-B4 16 ms leg)
            }
        }
        ran
    }

    fn eval_internal(&mut self, script: &str) -> Result<String, Error> {
        // Boa 0.21: eval takes `Source`; the 2s deadline is checked
        // after eval (an infinite loop is bounded by the host-side
        // watchdog reaper in the event loop; in-context fuel lands
        // with the P1.1 hardening leg). Native fn-pointers recover
        // the bridge from the thread-local installed here.
        let Some(context) = self.context.as_mut() else {
            return Err(Error::Disabled);
        };
        self.eval_deadline = Some(Instant::now() + DEFAULT_EVAL_BUDGET);
        ACTIVE_BRIDGE.with(|cell| {
            *cell.borrow_mut() = Some(Arc::clone(&self.bridge));
        });
        let safe_ctor = esm::workaround_boa_ctor_lexical(script);
        let safe_script = esm::rewrite_dynamic_import(safe_ctor.as_ref());
        let result = context.eval(boa_engine::Source::from_bytes(safe_script.as_ref()));
        // Drain microtasks/jobs (Promise `.then`, queueMicrotask)
        // so effects are visible before the next eval (B4).
        if let Err(err) = context.run_jobs() {
            tracing::warn!(target: "feather_js", "microtask failed: {err}");
            self.bridge
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push_console("error", &format!("microtask failed: {err}"));
        }
        ACTIVE_BRIDGE.with(|cell| {
            *cell.borrow_mut() = None;
        });
        let timed_out = self
            .eval_deadline
            .map(|d| Instant::now() >= d)
            .unwrap_or(false);
        self.eval_deadline = None;
        match result {
            Ok(value) => {
                if timed_out {
                    Err(Error::BudgetExceeded)
                } else {
                    Ok(value_to_json(&value, context))
                }
            }
            Err(err) => {
                if timed_out {
                    Err(Error::BudgetExceeded)
                } else {
                    // Boa errors are page errors (FR-B1): surfaced as
                    // data, host keeps running.
                    Err(Error::Script(err.to_string()))
                }
            }
        }
    }
}

impl BoaEngine {
    /// Module evaluation (B6 follow-up): parse as a module so
    /// top-level `import`/`export` syntax is legal, link (no
    /// external specifier resolution — imports of unknown modules
    /// fail the link and fall back to classic eval of import-stripped
    /// source), evaluate, and pump jobs so async module bodies run.
    fn eval_module_impl(&mut self, script: &str) -> Result<String, Error> {
        let Some(context) = self.context.as_mut() else {
            return Err(Error::Disabled);
        };
        self.eval_deadline = Some(Instant::now() + DEFAULT_EVAL_BUDGET);
        ACTIVE_BRIDGE.with(|cell| {
            *cell.borrow_mut() = Some(Arc::clone(&self.bridge));
        });
        // Pre-strip `import` declarations: this engine has no module
        // loader, and Boa's linker panics on unresolvable specifiers
        // (release panic=abort => SIGABRT). Exports stay (legal module
        // syntax the parser accepts).
        let stripped_imports = strip_import_declarations(script);
        let effective: &str = &stripped_imports;
        let result = (|| -> Result<String, Error> {
            let module = boa_engine::module::Module::parse(
                boa_engine::Source::from_bytes(effective),
                None,
                context,
            )
            .map_err(|e| Error::Script(e.to_string()))?;
            module
                .link(context)
                .map_err(|e| Error::Script(e.to_string()))?;
            // `evaluate` returns a JsPromise (not a Result): the
            // module body's async completion lands via run_jobs.
            let _promise = module.evaluate(context);
            // Pump microtasks/jobs (module evaluate is promise-based).
            if let Err(err) = context.run_jobs() {
                tracing::warn!(target: "feather_js", "microtask failed: {err}");
                self.bridge
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push_console("error", &format!("microtask failed: {err}"));
            }
            Ok("null".to_string())
        })();
        ACTIVE_BRIDGE.with(|cell| {
            *cell.borrow_mut() = None;
        });
        let timed_out = self
            .eval_deadline
            .map(|d| Instant::now() >= d)
            .unwrap_or(false);
        self.eval_deadline = None;
        match result {
            Ok(v) => {
                if timed_out {
                    Err(Error::BudgetExceeded)
                } else {
                    Ok(v)
                }
            }
            Err(e) => {
                if timed_out {
                    Err(Error::BudgetExceeded)
                } else {
                    Err(e)
                }
            }
        }
    }
}

impl Default for BoaEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl JsEngine for BoaEngine {
    fn eval(&mut self, script: &str) -> Result<String, Error> {
        self.eval_internal(script)
    }

    fn eval_module(&mut self, script: &str) -> Result<String, Error> {
        // SAFETY (device-verified crash, github.com): Boa 0.21's
        // module machinery (parse/link/evaluate) PANICS with
        // 'no entry found for key' on production bundles even after
        // import pre-stripping — and release panic=abort turns any
        // panic into SIGABRT on the engine thread. catch_unwind is
        // inert under panic=abort. The only safe path is classic
        // evaluation of the import/export-stripped source, which
        // executes self-contained bundles (the overwhelmingly common
        // Vite/Rollup shape, where bundlers already rewired imports)
        // and degrades forgivingly otherwise. eval_module_impl is
        // retained for the future loader-backed leg but MUST NOT be
        // called until a real SimpleModuleLoader is registered.
        // Wrap in a function scope so sibling ES modules with
        // top-level `const`/`let` declarations do not collide in
        // Boa's shared classic global scope (device-verified GitHub:
        // "duplicate lexical declaration at line 1, col 1").
        // Leading/trailing newlines guard against trailing `//`
        // comments swallowing the closing brace.
        let stripped = strip_module_syntax(script);
        let scoped = format!("(function(){{\n{stripped}\n}})();");
        self.eval_internal(&scoped)
    }
}

impl BoaEngine {
    /// Retained for the future loader-backed module leg; MUST NOT be
    /// called on untrusted bundles today (Boa 0.21 module machinery
    /// panics on production bundles — see `eval_module`).
    #[allow(dead_code)]
    fn eval_module_legacy(&mut self, script: &str) -> Result<String, Error> {
        match self.eval_module_impl(script) {
            Ok(v) => Ok(v),
            Err(module_err) => {
                let stripped = strip_module_syntax(script);
                if stripped != script {
                    match self.eval_internal(&stripped) {
                        Ok(v) => Ok(v),
                        Err(_) => Err(module_err),
                    }
                } else {
                    Err(module_err)
                }
            }
        }
    }
}

fn value_to_json(value: &boa_engine::JsValue, ctx: &mut Context) -> String {
    // Completion values cross the trait as JSON text; primitives
    // serialize directly, objects/arrays via JSON.stringify.
    if let Some(s) = value.as_string() {
        return serde_json::to_string(&s.to_std_string_escaped())
            .unwrap_or_else(|_| "null".to_owned());
    }
    if let Some(b) = value.as_boolean() {
        return if b { "true" } else { "false" }.to_owned();
    }
    if let Some(n) = value.as_number() {
        // JS numbers are f64; integral values must serialize as
        // integers ("3", not "3.0") to match JSON/JS semantics.
        if n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_992.0 {
            return (n as i64).to_string();
        }
        return serde_json::Number::from_f64(n)
            .map(|num| num.to_string())
            .unwrap_or_else(|| "null".to_owned());
    }
    if value.is_null() || value.is_undefined() {
        return "null".to_owned();
    }
    // Objects/arrays serialize via JSON.stringify (E2 read-back of
    // `globalThis.__v`); functions/symbols degrade to null. Mirrors
    // `js_value_to_json_text` for bridge natives. NOTE: `value.to_string(ctx)`
    // is JS ToString (`[object Object]`), NOT JSON — never use it here.
    if value.is_object() {
        return js_value_to_json_text(value, ctx);
    }
    "null".to_owned()
}

/// Install `document` + timer globals on a fresh context.
///
/// Boa 0.21 (verified against docs.rs source): plain fn-pointers
/// via `NativeFunction::from_fn_ptr` are the only safe
/// state-accessible constructor (`from_closure` is `unsafe`,
/// forbidden by `#![forbid(unsafe_code)]`), so natives recover
/// the bridge from the thread-local installed per eval.
/// `__featherMediaMatches(query)` — evaluate a media query list
/// against bridge-seeded width/scheme with feather-css-equivalent
/// semantics (px/rem/em widths, MQ4 ranges, touch hover/pointer).
/// Returns false for unknown features (forgiving, never throws).
fn media_matches_native(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let query = arg_dom_string(args, 0, ctx);
    let (w, dark) = with_bridge(|b| {
        (
            *b.media_width.lock().unwrap_or_else(|e| e.into_inner()),
            *b.media_dark.lock().unwrap_or_else(|e| e.into_inner()),
        )
    })
    .unwrap_or((390, false));
    let width = if w == 0 { 390 } else { w };
    Ok(JsValue::from(eval_media_query(&query, width, dark)))
}

fn eval_media_query(query: &str, width: u32, dark: bool) -> bool {
    // Top-level comma split (paren-aware), MQ4 `not` per branch.
    let mut branches = Vec::new();
    let mut depth = 0i32;
    let mut start = 0usize;
    for (idx, ch) in query.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth = (depth - 1).max(0),
            ',' if depth == 0 => {
                branches.push(&query[start..idx]);
                start = idx + 1;
            }
            _ => {}
        }
    }
    branches.push(&query[start..]);
    branches.iter().any(|raw| {
        let mut branch = raw.trim();
        // Strip leading @media keyword when present.
        if branch.len() >= 6 && branch[..6].eq_ignore_ascii_case("@media") {
            branch = branch[6..].trim();
        }
        let mut negate = false;
        let lower = branch.to_ascii_lowercase();
        let trimmed = lower.trim_start();
        if let Some(rest) = trimmed.strip_prefix("not ") {
            negate = true;
            branch = rest.trim();
        } else if let Some(rest) = trimmed.strip_prefix("not(") {
            negate = true;
            branch = rest.trim_start_matches('(').trim();
        }
        let mut ok = true;
        let mut rest = branch;
        loop {
            let Some(open) = rest.find('(') else { break };
            let Some(close) = rest[open..].find(')') else {
                break;
            };
            let cond = rest[open + 1..open + close].trim();
            if let Some((feature, value)) = cond.split_once(':') {
                let f = feature.trim();
                let v = value.trim();
                if f.eq_ignore_ascii_case("prefers-color-scheme") {
                    ok = ok
                        && ((dark && v.eq_ignore_ascii_case("dark"))
                            || (!dark && v.eq_ignore_ascii_case("light")));
                } else if f.eq_ignore_ascii_case("hover") {
                    ok = ok && v.eq_ignore_ascii_case("none");
                } else if f.eq_ignore_ascii_case("pointer") {
                    ok = ok && v.eq_ignore_ascii_case("coarse");
                } else if f.eq_ignore_ascii_case("any-hover")
                    || f.eq_ignore_ascii_case("any-pointer")
                {
                    ok = ok
                        && (v.eq_ignore_ascii_case("hover")
                            || v.eq_ignore_ascii_case("fine")
                            || v.eq_ignore_ascii_case("coarse"));
                } else if f.eq_ignore_ascii_case("min-width") {
                    ok = ok && media_len_px(v).is_some_and(|px| (width as f32) >= px);
                } else if f.eq_ignore_ascii_case("max-width") {
                    ok = ok && media_len_px(v).is_some_and(|px| (width as f32) <= px);
                } else if f.eq_ignore_ascii_case("width") {
                    ok = ok && media_len_px(v).is_some_and(|px| ((width as f32) - px).abs() < 0.5);
                } else if f.eq_ignore_ascii_case("prefers-reduced-motion") {
                    ok = ok && v.eq_ignore_ascii_case("no-preference");
                } else {
                    ok = false;
                }
            } else {
                ok = ok && eval_range_condition(cond, width);
            }
            rest = &rest[open + close + 1..];
        }
        if negate {
            !ok
        } else {
            ok
        }
    })
}

fn media_len_px(v: &str) -> Option<f32> {
    let lower = v.trim().to_ascii_lowercase();
    for (suffix, scale) in [("rem", 16.0f32), ("em", 16.0), ("px", 1.0)] {
        if let Some(num) = lower.strip_suffix(suffix) {
            return num.trim().parse::<f32>().ok().map(|n| n * scale);
        }
    }
    lower.parse::<f32>().ok()
}

fn eval_range_condition(cond: &str, width: u32) -> bool {
    let c = cond.trim();
    let lower = c.to_ascii_lowercase();
    if lower == "any-hover" || lower == "any-pointer" {
        return true;
    }
    if lower == "hover" || lower == "pointer" {
        return false; // touch primary
    }
    if lower == "width" {
        return width > 0;
    }
    // Tokenize terms/ops.
    let w = width as f32;
    let bytes = c.as_bytes();
    let mut terms: Vec<String> = Vec::new();
    let mut ops: Vec<&str> = Vec::new();
    let mut i = 0usize;
    let mut start = 0usize;
    while i < bytes.len() {
        let (op, olen) = if c[i..].starts_with("<=") {
            ("<=", 2)
        } else if c[i..].starts_with(">=") {
            (">=", 2)
        } else if bytes[i] == b'<' {
            ("<", 1)
        } else if bytes[i] == b'>' {
            (">", 1)
        } else if bytes[i] == b'=' {
            ("=", 1)
        } else {
            i += 1;
            continue;
        };
        terms.push(c[start..i].trim().to_ascii_lowercase());
        ops.push(op);
        i += olen;
        start = i;
    }
    terms.push(c[start..].trim().to_ascii_lowercase());
    if ops.is_empty() || terms.len() != ops.len() + 1 {
        return false;
    }
    let term_val = |t: &str| -> Option<f32> {
        if t == "width" {
            Some(w)
        } else {
            media_len_px(t)
        }
    };
    let mut vals = Vec::new();
    for term in &terms {
        match term_val(term) {
            Some(v) => vals.push(v),
            None => return false,
        }
    }
    for (idx, op) in ops.iter().enumerate() {
        let (a, b) = (vals[idx], vals[idx + 1]);
        let holds = match *op {
            "<" => a < b,
            "<=" => a <= b,
            ">" => a > b,
            ">=" => a >= b,
            _ => (a - b).abs() < 0.5,
        };
        if !holds {
            return false;
        }
    }
    true
}

/// `__featherComputedStyle(el, propName)` — host snapshot lookup.
/// Returns "" when unknown (libs then fall back to inline/defaults).
fn computed_style_native(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = args.first().and_then(|v| node_id_of(v, ctx)) else {
        return Ok(JsValue::from(js_string!("")));
    };
    let prop = arg_string(args, 1).unwrap_or_default();
    let val = with_bridge(|b| b.computed_property(id as u64, &prop)).flatten();
    Ok(JsValue::from(js_string!(val.unwrap_or_default())))
}

fn install_dom(context: &mut boa_engine::Context) {
    let doc_title_get =
        FunctionObjectBuilder::new(context.realm(), NativeFunction::from_fn_ptr(doc_title_get))
            .name(js_string!("get title"))
            .build();
    let doc_title_set =
        FunctionObjectBuilder::new(context.realm(), NativeFunction::from_fn_ptr(doc_title_set))
            .name(js_string!("set title"))
            .build();
    let doc_head_get =
        FunctionObjectBuilder::new(context.realm(), NativeFunction::from_fn_ptr(doc_head_get))
            .name(js_string!("get head"))
            .build();
    let doc_body_get =
        FunctionObjectBuilder::new(context.realm(), NativeFunction::from_fn_ptr(doc_body_get))
            .name(js_string!("get body"))
            .build();
    let doc_root_get =
        FunctionObjectBuilder::new(context.realm(), NativeFunction::from_fn_ptr(doc_root_get))
            .name(js_string!("get documentElement"))
            .build();
    let document = ObjectInitializer::new(context)
        .function(
            NativeFunction::from_fn_ptr(doc_query_selector),
            js_string!("querySelector"),
            1,
        )
        .function(
            NativeFunction::from_fn_ptr(doc_query_selector_all),
            js_string!("querySelectorAll"),
            1,
        )
        .function(
            NativeFunction::from_fn_ptr(doc_get_element_by_id),
            js_string!("getElementById"),
            1,
        )
        .function(
            NativeFunction::from_fn_ptr(doc_get_elements_by_tag_name),
            js_string!("getElementsByTagName"),
            1,
        )
        .function(
            NativeFunction::from_fn_ptr(doc_get_elements_by_class_name),
            js_string!("getElementsByClassName"),
            1,
        )
        .function(
            NativeFunction::from_fn_ptr(doc_create_element),
            js_string!("createElement"),
            1,
        )
        .function(
            NativeFunction::from_fn_ptr(doc_create_text_node),
            js_string!("createTextNode"),
            1,
        )
        .function(
            NativeFunction::from_fn_ptr(doc_create_comment),
            js_string!("createComment"),
            1,
        )
        .function(
            NativeFunction::from_fn_ptr(doc_create_element_ns),
            js_string!("createElementNS"),
            2,
        )
        .function(
            NativeFunction::from_fn_ptr(doc_create_document_fragment),
            js_string!("createDocumentFragment"),
            0,
        )
        .accessor(
            js_string!("title"),
            Some(doc_title_get),
            Some(doc_title_set),
            Attribute::CONFIGURABLE,
        )
        .accessor(
            js_string!("head"),
            Some(doc_head_get),
            None,
            Attribute::CONFIGURABLE,
        )
        .accessor(
            js_string!("body"),
            Some(doc_body_get),
            None,
            Attribute::CONFIGURABLE,
        )
        .accessor(
            js_string!("documentElement"),
            Some(doc_root_get),
            None,
            Attribute::CONFIGURABLE,
        )
        .build();
    let raw_set_timeout = native_fn(context, global_set_timeout, "__featherRawSetTimeout");
    let raw_fetch = native_fn(context, global_raw_fetch, "__featherRawFetch");
    let set_timeout = native_fn(context, global_set_timeout, "setTimeout");
    let set_interval = native_fn(context, global_set_timeout, "setInterval");
    let _ = context.register_global_property(
        js_string!("__featherRawSetTimeout"),
        raw_set_timeout,
        Attribute::WRITABLE | Attribute::CONFIGURABLE,
    );
    let _ = context.register_global_property(
        js_string!("__featherRawFetch"),
        raw_fetch,
        Attribute::WRITABLE | Attribute::CONFIGURABLE,
    );
    let _ = context.register_global_property(
        js_string!("document"),
        JsValue::from(document),
        Attribute::WRITABLE | Attribute::CONFIGURABLE,
    );
    let _ = context.register_global_property(
        js_string!("setTimeout"),
        set_timeout,
        Attribute::WRITABLE | Attribute::CONFIGURABLE,
    );
    let _ = context.register_global_property(
        js_string!("setInterval"),
        set_interval,
        Attribute::WRITABLE | Attribute::CONFIGURABLE,
    );
    // B7 Web Storage views (WHATWG Storage): `localStorage` /
    // `sessionStorage` as plain objects whose methods recover the
    // bridge thread-local. Unknown `this` (destructured / foreign
    // receiver) reads as `local` — the methods are stateless
    // views; the partition key is the bridge page origin, so a
    // foreign receiver can never cross partitions.
    for (name, local) in [("localStorage", true), ("sessionStorage", false)] {
        let view = storage_view(context, local);
        let _ = context.register_global_property(
            js_string!(name),
            JsValue::from(view),
            Attribute::WRITABLE | Attribute::CONFIGURABLE,
        );
    }
    // E2 host IPC bridge (API-SPEC §3/§4): `window.feather.invoke`
    // queues one page→host invoke on the bridge and returns a
    // Promise the host resolves via `queue_ipc_result` (timer-queue
    // delivery); `window.feather.onInvoke` registers the page
    // handler for host→JS pushes (stored as
    // `globalThis.__featherOnInvoke`). The natives are thin: the
    // host owns gating (F2 sandbox policy), the 16 MB cap (API-SPEC
    // §4), and JSON-RPC error mapping (-32601 etc.).
    let feather_obj = ObjectInitializer::new(context)
        .function(
            NativeFunction::from_fn_ptr(feather_invoke),
            js_string!("invoke"),
            2,
        )
        .function(
            NativeFunction::from_fn_ptr(feather_on_invoke),
            js_string!("onInvoke"),
            1,
        )
        .build();
    let _ = context.register_global_property(
        js_string!("feather"),
        JsValue::from(feather_obj.clone()),
        Attribute::WRITABLE | Attribute::CONFIGURABLE,
    );
    // `window` global alias (browsers expose the global object as
    // `window`): page scripts call `window.feather.*` per API-SPEC
    // §3. `window` is the global object itself.
    let global = context.global_object().clone();
    let _ = context.register_global_property(
        js_string!("window"),
        JsValue::from(global.clone()),
        Attribute::WRITABLE | Attribute::CONFIGURABLE,
    );
    let _ = global.set(
        js_string!("feather"),
        JsValue::from(feather_obj),
        true,
        context,
    );
    // E3/H3 console capture: `console.log/info/warn/error/debug`
    // (+ `console.error` shares the error fn). Each method joins
    // its arguments with a space (`console.log("a", 1)` → `"a 1"`)
    // and queues one (level, text) on the bridge; the host drains
    // and forwards `WebViewEvent::Console` after the eval.
    let console_obj = ObjectInitializer::new(context)
        .function(
            NativeFunction::from_fn_ptr(console_log),
            js_string!("log"),
            1,
        )
        .function(
            NativeFunction::from_fn_ptr(console_info),
            js_string!("info"),
            1,
        )
        .function(
            NativeFunction::from_fn_ptr(console_warn),
            js_string!("warn"),
            1,
        )
        .function(
            NativeFunction::from_fn_ptr(console_error),
            js_string!("error"),
            1,
        )
        .function(
            NativeFunction::from_fn_ptr(console_log),
            js_string!("debug"),
            1,
        )
        .build();
    let _ = context.register_global_property(
        js_string!("console"),
        JsValue::from(console_obj),
        Attribute::WRITABLE | Attribute::CONFIGURABLE,
    );
    // Pure-JS baseline Web API shim: function-backed timers, real
    // closure-backed event listeners (window/document/elements),
    // lifecycle event dispatch, base64, rAF, matchMedia, and default
    // location/navigator/viewport globals so real-world scripts stop
    // crashing immediately with ReferenceError/TypeError.
    // Native media/computed bridges (closeout3): matchMedia
    // delegates to feather-css evaluation; getComputedStyle reads
    // the host-seeded snapshot. Registered before the shim so the
    // shim's typeof guards pick them up. feather-js deliberately
    // does not depend on feather-css (layering: js <- webview),
    // so width evaluation happens here over bridge state using a
    // local MQ subset identical to feather-css semantics for the
    // queries libraries actually probe (width ranges in px/rem,
    // hover/pointer touch, prefers-color-scheme).
    let _ = context.register_global_property(
        js_string!("__featherMediaMatches"),
        JsValue::from(
            FunctionObjectBuilder::new(
                context.realm(),
                NativeFunction::from_fn_ptr(media_matches_native),
            )
            .name(js_string!("__featherMediaMatches"))
            .length(1)
            .build(),
        ),
        Attribute::WRITABLE | Attribute::CONFIGURABLE,
    );
    let _ = context.register_global_property(
        js_string!("__featherComputedStyle"),
        JsValue::from(
            FunctionObjectBuilder::new(
                context.realm(),
                NativeFunction::from_fn_ptr(computed_style_native),
            )
            .name(js_string!("__featherComputedStyle"))
            .length(2)
            .build(),
        ),
        Attribute::WRITABLE | Attribute::CONFIGURABLE,
    );
    let _ = context.register_global_property(
        js_string!("__featherTranspileModule"),
        JsValue::from(
            FunctionObjectBuilder::new(
                context.realm(),
                NativeFunction::from_fn_ptr(transpile_module_native),
            )
            .name(js_string!("__featherTranspileModule"))
            .length(3)
            .build(),
        ),
        Attribute::WRITABLE | Attribute::CONFIGURABLE,
    );
    let _ = context.register_global_property(
        js_string!("__featherPushDynamicCss"),
        JsValue::from(
            FunctionObjectBuilder::new(
                context.realm(),
                NativeFunction::from_fn_ptr(push_dynamic_css_native),
            )
            .name(js_string!("__featherPushDynamicCss"))
            .length(1)
            .build(),
        ),
        Attribute::WRITABLE | Attribute::CONFIGURABLE,
    );
    let _ = context.register_global_property(
        js_string!("__featherEvalScript"),
        JsValue::from(
            FunctionObjectBuilder::new(
                context.realm(),
                NativeFunction::from_fn_ptr(eval_script_native),
            )
            .name(js_string!("__featherEvalScript"))
            .length(1)
            .build(),
        ),
        Attribute::WRITABLE | Attribute::CONFIGURABLE,
    );
    let _ = context.register_global_property(
        js_string!("__featherWrapNode"),
        JsValue::from(
            FunctionObjectBuilder::new(
                context.realm(),
                NativeFunction::from_fn_ptr(wrap_node_native),
            )
            .name(js_string!("__featherWrapNode"))
            .length(1)
            .build(),
        ),
        Attribute::WRITABLE | Attribute::CONFIGURABLE,
    );
    let _ = context.eval(boa_engine::Source::from_bytes(WEB_API_SHIM));
}

fn resolve_module_with_map(
    spec: &str,
    base_url: &str,
    map_val: Option<&serde_json::Value>,
) -> String {
    let s = spec.trim();
    if let Some(m) = map_val {
        if let Some(hit) = m
            .get("exact")
            .and_then(|v| v.as_object())
            .and_then(|o| o.get(s))
            .and_then(|v| v.as_str())
        {
            return hit.to_owned();
        }
        if let Some(arr) = m.get("prefixes").and_then(|v| v.as_array()) {
            for pair in arr {
                if let (Some(p), Some(t)) = (
                    pair.get(0).and_then(|v| v.as_str()),
                    pair.get(1).and_then(|v| v.as_str()),
                ) {
                    if let Some(rest) = s.strip_prefix(p) {
                        return format!("{t}{rest}");
                    }
                }
            }
        }
    }
    if s.starts_with("http://") || s.starts_with("https://") {
        return s.to_owned();
    }
    if (s.starts_with("./") || s.starts_with("../") || s.starts_with('/'))
        && (base_url.starts_with("http://") || base_url.starts_with("https://"))
    {
        if let Some(scheme_end) = base_url.find("://") {
            let after = &base_url[scheme_end + 3..];
            let origin_end = after
                .find('/')
                .map(|i| scheme_end + 3 + i)
                .unwrap_or(base_url.len());
            let origin = &base_url[..origin_end];
            if s.starts_with('/') {
                return format!("{origin}{s}");
            }
            let dir_end = base_url[origin_end..]
                .rfind('/')
                .map(|i| origin_end + i + 1)
                .unwrap_or(origin_end);
            let mut segs: Vec<&str> = base_url[origin_end..dir_end]
                .split('/')
                .filter(|x| !x.is_empty())
                .collect();
            for part in s.split('/') {
                if part == "." || part.is_empty() {
                    continue;
                } else if part == ".." {
                    segs.pop();
                } else {
                    segs.push(part);
                }
            }
            return format!("{origin}/{}", segs.join("/"));
        }
    }
    s.to_owned()
}

fn transpile_module_native(
    _this: &JsValue,
    args: &[JsValue],
    _ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let source = arg_string(args, 0).unwrap_or_default();
    let module_url = arg_string(args, 1).unwrap_or_default();
    let map_json = arg_string(args, 2).unwrap_or_default();
    let map_val = serde_json::from_str::<serde_json::Value>(&map_json).ok();
    let deps = esm::collect_module_specifiers(&source);
    let code = esm::transpile_module_to_script(&source, &module_url, |spec| {
        resolve_module_with_map(spec, &module_url, map_val.as_ref())
    });
    let resolved_deps: Vec<String> = deps
        .into_iter()
        .map(|spec| resolve_module_with_map(&spec, &module_url, map_val.as_ref()))
        .collect();
    let out = serde_json::json!({ "code": code, "deps": resolved_deps }).to_string();
    Ok(JsValue::from(js_string!(out)))
}

fn push_dynamic_css_native(
    _this: &JsValue,
    args: &[JsValue],
    _ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    if let Some(css) = arg_string(args, 0) {
        with_bridge(|b| b.push_dynamic_css(css));
    }
    Ok(JsValue::undefined())
}

/// Materialize the full DOM wrapper for a host node id. Click dispatch
/// uses this so event targets/ancestors expose the real Element API
/// (`ownerDocument`, `closest`, `hasAttribute`, ...) instead of the
/// minimal stand-in.
fn wrap_node_native(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let id = args
        .first()
        .and_then(|v| v.to_number(ctx).ok())
        .unwrap_or(-1.0);
    if !id.is_finite() || id < 0.0 || id > f64::from(u32::MAX) {
        return Ok(JsValue::null());
    }
    element_value(ctx, id as NodeId)
}

/// Evaluate dynamically fetched scripts/modules/timer strings through
/// the same pre-passes as `BoaEngine::eval_internal` (including the
/// `boa#5351` class-constructor lexical workaround and `import()`
/// rewrite) so raw JS `(0, eval)` never bypasses them and panics.
fn eval_script_native(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let source = arg_string(args, 0).unwrap_or_default();
    let safe_ctor = esm::workaround_boa_ctor_lexical(&source);
    let safe_script = esm::rewrite_dynamic_import(safe_ctor.as_ref());
    ctx.eval(boa_engine::Source::from_bytes(safe_script.as_ref()))
}

fn node_list_item(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let idx = args.first().and_then(|v| v.to_i32(ctx).ok()).unwrap_or(-1);
    if idx < 0 {
        return Ok(JsValue::null());
    }
    let Some(obj) = this.as_object() else {
        return Ok(JsValue::null());
    };
    let val = obj.get(idx as u32, ctx)?;
    if val.is_undefined() {
        Ok(JsValue::null())
    } else {
        Ok(val)
    }
}

fn wrap_node_list(values: Vec<JsValue>, ctx: &mut boa_engine::Context) -> JsResult<JsValue> {
    let arr = boa_engine::object::builtins::JsArray::from_iter(values, ctx);
    let val = JsValue::from(arr);
    if let Some(obj) = val.as_object() {
        let _ = obj.set(
            js_string!("item"),
            native_fn(ctx, node_list_item, "item"),
            false,
            ctx,
        );
    }
    Ok(val)
}

const WEB_API_SHIM: &str = r##"
(function(g) {
  // DIAG-ONLY (do not merge): wrap global Error ctor to record stacks of
  // constructed errors (captures React error-boundary throws silently
  // swallowed otherwise), capped to keep startup cheap.
  try {
    var __OrigError = g.Error;
    g.Error = function(m) {
      var e = new __OrigError(m);
      try {
        (g.__featherErrStacks = g.__featherErrStacks || []).push("MSG=" + String((e && e.message) || e).slice(0, 300) + " STACK=" + String((e && e.stack) || e).slice(0, 900));
        if (g.__featherErrStacks.length > 40) g.__featherErrStacks.splice(0, g.__featherErrStacks.length - 40);
      } catch (_) {}
      return e;
    };
    g.Error.prototype = __OrigError.prototype;
  } catch (_) {}
  // DIAG-ONLY (do not merge): surface unhandled rejections + window errors
  // to console so silent bootstrap failures become visible in dumps.
  try {
    g.addEventListener("unhandledrejection", function(e) {
      try { g.console.error("[feather-diag unhandledrejection] " + String((e && e.reason && (e.reason.stack || e.reason.message)) || (e && e.reason)).slice(0, 800)); } catch (_) {}
    });
    g.addEventListener("error", function(e) {
      try { g.console.error("[feather-diag window.onerror] " + String((e && e.error && (e.error.stack || e.error.message)) || (e && e.message)).slice(0, 800)); } catch (_) {}
    });
  } catch (_) {}
  // DIAG-ONLY (do not merge): wrap window.onerror setter so YT's own
  // handler (which sla() calls) logs its argument + its own throws.
  try {
    var __onerr = null;
    Object.defineProperty(g, "onerror", {
      configurable: true,
      get: function() { return __onerr; },
      set: function(v) {
        if (typeof v === "function") {
          __onerr = function(m, s, l, c, e) {
            try { (g.__featherErrors = g.__featherErrors || []).push("ONERROR-ARG: " + String((e && (e.stack || e.message)) || m).slice(0, 700)); } catch (_) {}
            try { return v.apply(this, arguments); }
            catch (e2) {
              try { (g.__featherErrors = g.__featherErrors || []).push("ONERROR-HANDLER-THREW: " + String((e2 && (e2.stack || e2.message)) || e2).slice(0, 700)); } catch (_) {}
            }
          };
        } else { __onerr = v; }
      }
    });
  } catch (_) {}
  // DIAG-ONLY (do not merge): trap `_.Bm` assignment on the YT bundle
  // namespace so we can wrap `Bm.prototype.transition` before any
  // load-time transition fires (app state machine trace).
  try {
    if (!g.default_c3_base) {
      var __trap = {};
      Object.defineProperty(__trap, "Bm", {
        configurable: true,
        set: function(v) {
          Object.defineProperty(this, "Bm", { value: v, writable: true, configurable: true, enumerable: true });
          try {
            if (v && v.prototype && typeof v.prototype.transition === "function") {
              var __orig = v.prototype.transition;
              v.prototype.transition = function(a, b) {
                try {
                  (g.__featherTransitions = g.__featherTransitions || []).push("from=" + this.state + " to=" + a);
                } catch (_) {}
                return __orig.call(this, a, b);
              };
            }
            if (v && v.prototype && typeof v.prototype.install === "function") {
              var __oinstall = v.prototype.install;
              v.prototype.install = function(p) {
                try {
                  if (p && typeof p === "object") {
                    Object.keys(p).forEach(function(k) {
                      var wrapFn = function(label, fn) {
                        return function() {
                          try { return fn.apply(this, arguments); }
                          catch (e) {
                            try { (g.__featherErrors = g.__featherErrors || []).push("PLUGIN " + label + ": " + String((e && (e.stack || e.message)) || e).slice(0, 700)); } catch (_) {}
                            throw e;
                          }
                        };
                      };
                      if (typeof p[k] === "function") p[k] = wrapFn(k, p[k]);
                      else if (p[k] && typeof p[k] === "object" && typeof p[k].callback === "function") p[k].callback = wrapFn(k + ".callback", p[k].callback);
                    });
                  }
                } catch (_) {}
                return __oinstall.call(this, p);
              };
            }
          } catch (_) {}
        }
      });
      g.default_c3_base = __trap;
    }
    try {
      var __trapX = g.default_c3_base;
      if (__trapX && !Object.getOwnPropertyDescriptor(__trapX, "Xpa")) {
        Object.defineProperty(__trapX, "Xpa", {
          configurable: true,
          set: function(p) {
            Object.defineProperty(this, "Xpa", { value: p, writable: true, configurable: true, enumerable: true });
            try {
              if (p && typeof p.then === "function") {
                var __ot = p.then.bind(p);
                p.then = function(onF, onR) {
                  var q = __ot(onF, onR);
                  try {
                    return q.then(undefined, function(e) {
                      try { (g.__featherErrors = g.__featherErrors || []).push("XPA-REJ: " + String((e && (e.stack || e.message)) || e).slice(0, 700)); } catch (_) {}
                      throw e;
                    });
                  } catch (_) { return q; }
                };
              }
            } catch (_) {}
          }
        });
      }
    } catch (_) {}
    try {
      var __trapD = g.default_c3_base;
      if (__trapD && !Object.getOwnPropertyDescriptor(__trapD, "dj")) {        Object.defineProperty(__trapD, "dj", {
          configurable: true,
          set: function(f) {
            Object.defineProperty(this, "dj", { value: f, writable: true, configurable: true, enumerable: true });
            try {
              if (typeof f === "function") {
                var __odj = f;
                g.default_c3_base.dj = function(a, b, c, d) {
                  var __fn = b;
                  var __wrapped = __fn;
                  try {
                    if (typeof __fn === "function") {
                      __wrapped = function() {
                        try {
                          (g.__featherDjLog = g.__featherDjLog || []).push("RUN pri=" + c + " fn=" + String(__fn).slice(0, 100).replace(/\s+/g, " "));
                          var __r = __fn.apply(this, arguments);
                          (g.__featherDjLog = g.__featherDjLog || []).push("OK pri=" + c);
                          return __r;
                        } catch (e) {
                          (g.__featherDjLog = g.__featherDjLog || []).push("THROW pri=" + c + " msg=" + String((e && e.message) || e).slice(0, 200) + " stack=" + String((e && (e.stack || e.message)) || e).slice(0, 350));
                          throw e;
                        }
                      };
                    }
                  } catch (_) {}
                  return __odj(a, __wrapped, c, d);
                };
              }
            } catch (_) {}
          }
        });
      }
    } catch (_) {}
    try {
      var __trapT = g.default_c3_base;
      if (__trapT && !Object.getOwnPropertyDescriptor(__trapT, "tla")) {
        Object.defineProperty(__trapT, "tla", {
          configurable: true,
          set: function(f) {
            Object.defineProperty(this, "tla", { value: f, writable: true, configurable: true, enumerable: true });
            try {
              if (typeof f === "function") {
                var __otla = f;
                g.default_c3_base.tla = function(a) {
                  var __args = Array.prototype.slice.call(arguments, 1);
                  var __hu = __otla.apply(this, [a].concat(__args));
                  return function() {
                    try { return __hu.apply(this, arguments); }
                    catch (e) {
                      try { (g.__featherErrors = g.__featherErrors || []).push("TLA-THROW cb=" + String(a && a.callback && String(a.callback).slice(0, 80)).replace(/\s+/g, " ") + " msg=" + String((e && e.message) || e).slice(0, 200) + " stack=" + String((e && (e.stack || e.message)) || e).slice(0, 600)); } catch (_) {}
                      throw e;
                    }
                  };
                };
              }
            } catch (_) {}
          }
        });
      }
    } catch (_) {}
    try {
      var __trapU = g.default_c3_base;
      if (__trapU && !Object.getOwnPropertyDescriptor(__trapU, "ula")) {
        Object.defineProperty(__trapU, "ula", {
          configurable: true,
          set: function(k) {
            Object.defineProperty(this, "ula", { value: k, writable: true, configurable: true, enumerable: true });
            try {
              if (typeof k === "function") {
                var __oula = k;
                g.default_c3_base.ula = function(a) {
                  var inst = new __oula(a);
                  try {
                    (g.__featherDjLog = g.__featherDjLog || []).push("ULA new n=" + a.length + " jlen=" + (inst.j ? inst.j.length : "?"));
                    for (var __i = 0; __i < (inst.j ? inst.j.length : 0); __i++) {
                      if (!inst.j[__i]) (g.__featherDjLog = g.__featherDjLog || []).push("ULA hole at construction i=" + __i);
                    }
                    var __ores = inst.ba.resolve.bind(inst.ba);
                    inst.ba.resolve = function() {
                      (g.__featherDjLog = g.__featherDjLog || []).push("ULA resolve ALL-OF");
                      return __ores();
                    };
                    var __ocancel = inst.cancel && inst.cancel.bind(inst);
                    if (__ocancel) inst.cancel = function() {
                      (g.__featherDjLog = g.__featherDjLog || []).push("ULA cancel");
                      return __ocancel();
                    };
                  } catch (_) {}
                  return inst;
                };
              }
            } catch (_) {}
          }
        });
      }
    } catch (_) {}
  } catch (_) {}
  // Guard Object.defineProperty / Reflect.defineProperty accessor -> data
  // transitions against Boa 0.21's GetPropertyByName inline-cache bug, where
  // redefining a getter (`{ value: v }` inside `get prop()`) leaves
  // `SlotAttributes::GET` cached on the new shape and crashes subsequent reads
  // with `TypeError: not a callable function` (triggered by Zod v4 on GitHub).
  if (!g.__featherDefinePropGuardInstalled && g.Object && typeof g.Object.defineProperty === "function") {
    g.__featherDefinePropGuardInstalled = true;
    var _origDefineProperty = g.Object.defineProperty;
    var _origDefineProperties = g.Object.defineProperties;
    var _origGetOwnPropDesc = g.Object.getOwnPropertyDescriptor;
    var _origReflectDefineProperty = g.Reflect && g.Reflect.defineProperty;
    var _origReflectGetOwnPropDesc = g.Reflect && g.Reflect.getOwnPropertyDescriptor;
    var _redefMap = new WeakMap();
    var _isObj = function(x) { return (typeof x === "object" && x !== null) || typeof x === "function"; };
    var _normKey = function(k) { return typeof k === "symbol" ? k : String(k); };
    var _keyLabel = function(k) { return typeof k === "symbol" ? k.toString() : String(k); };
    var _installCellAccessor = function(obj, key, cell) {
      cell.getFn = function() { return cell.value; };
      var setFn = cell.writable ? function(v) { if (cell.writable) cell.value = v; } : undefined;
      _origDefineProperty(obj, key, {
        get: cell.getFn,
        set: setFn,
        enumerable: cell.enumerable,
        configurable: cell.configurable
      });
    };

    g.Object.defineProperty = function(obj, key, desc) {
      if (!_isObj(obj) || !_isObj(desc)) {
        return _origDefineProperty(obj, key, desc);
      }
      var k = _normKey(key);
      var prev = _origGetOwnPropDesc(obj, key);
      var map = _redefMap.get(obj);
      var cell = map ? map.get(k) : undefined;
      if (cell && (!prev || prev.get !== cell.getFn)) {
        map.delete(k);
        cell = undefined;
      }
      var hasAcc = ("get" in desc) || ("set" in desc);
      var hasData = ("value" in desc) || ("writable" in desc);
      if (hasAcc && hasData) {
        return _origDefineProperty(obj, key, desc);
      }
      if (hasAcc) {
        if (cell) {
          if (!cell.configurable) {
            throw new TypeError("Cannot redefine property: " + _keyLabel(key));
          }
          var accDesc = {
            get: ("get" in desc) ? desc.get : undefined,
            set: ("set" in desc) ? desc.set : undefined
          };
          if ("enumerable" in desc) accDesc.enumerable = !!desc.enumerable;
          if ("configurable" in desc) accDesc.configurable = !!desc.configurable;
          var accRes = _origDefineProperty(obj, key, accDesc);
          map.delete(k);
          return accRes;
        }
        return _origDefineProperty(obj, key, desc);
      }
      var prevIsAcc = prev && (("get" in prev) || ("set" in prev));
      var isAccToData = hasData && (cell || prevIsAcc);
      if (isAccToData) {
        if (!cell && prev && !prev.configurable) {
          return _origDefineProperty(obj, key, desc);
        }
        if (cell && !cell.configurable) {
          var badCfg = ("configurable" in desc) && !!desc.configurable;
          var badEnum = ("enumerable" in desc) && (!!desc.enumerable !== cell.enumerable);
          var badWrt = !cell.writable && ("writable" in desc) && !!desc.writable;
          var badVal = !cell.writable && ("value" in desc) && !g.Object.is(desc.value, cell.value);
          if (badCfg || badEnum || badWrt || badVal) {
            throw new TypeError("Cannot redefine property: " + _keyLabel(key));
          }
          if ("value" in desc) cell.value = desc.value;
          if ("writable" in desc) cell.writable = !!desc.writable;
          return obj;
        }
        var nextVal = ("value" in desc) ? desc.value : (cell ? cell.value : undefined);
        var nextWritable = ("writable" in desc) ? !!desc.writable : (cell ? cell.writable : false);
        var nextEnum = ("enumerable" in desc) ? !!desc.enumerable : !!(prev && prev.enumerable);
        var nextConf = ("configurable" in desc) ? !!desc.configurable : !!(prev && prev.configurable);
        var nextCell = { value: nextVal, writable: nextWritable, enumerable: nextEnum, configurable: nextConf, getFn: null };
        if (!map) {
          map = new Map();
          _redefMap.set(obj, map);
        }
        map.set(k, nextCell);
        _installCellAccessor(obj, key, nextCell);
        return obj;
      }
      if (!hasData && !hasAcc && cell) {
        var genBadCfg = !cell.configurable && (("configurable" in desc) && !!desc.configurable);
        var genBadEnum = !cell.configurable && (("enumerable" in desc) && (!!desc.enumerable !== cell.enumerable));
        if (genBadCfg || genBadEnum) {
          throw new TypeError("Cannot redefine property: " + _keyLabel(key));
        }
        if (!cell.configurable) {
          return obj;
        }
        if ("enumerable" in desc) cell.enumerable = !!desc.enumerable;
        if ("configurable" in desc) cell.configurable = !!desc.configurable;
        _installCellAccessor(obj, key, cell);
        return obj;
      }
      return _origDefineProperty(obj, key, desc);
    };

    var _wrapGetOwnPropDesc = function(baseFn, obj, key) {
      var d = baseFn(obj, key);
      if (_isObj(obj)) {
        var map = _redefMap.get(obj);
        if (map) {
          var k = _normKey(key);
          var c = map.get(k);
          if (c) {
            if (!d || d.get !== c.getFn) {
              map.delete(k);
            } else {
              return { value: c.value, writable: c.writable, enumerable: c.enumerable, configurable: c.configurable };
            }
          }
        }
      }
      return d;
    };

    g.Object.getOwnPropertyDescriptor = function(obj, key) {
      return _wrapGetOwnPropDesc(_origGetOwnPropDesc, obj, key);
    };

    g.Object.defineProperties = function(obj, props) {
      if (!_isObj(obj) || props === null || props === undefined) {
        return _origDefineProperties(obj, props);
      }
      var pObj = g.Object(props);
      var keys = g.Reflect ? g.Reflect.ownKeys(pObj) : g.Object.keys(pObj);
      var list = [];
      for (var i = 0; i < keys.length; i++) {
        var key = keys[i];
        var d = _origGetOwnPropDesc(pObj, key);
        if (d && d.enumerable) list.push([key, pObj[key]]);
      }
      for (var j = 0; j < list.length; j++) {
        g.Object.defineProperty(obj, list[j][0], list[j][1]);
      }
      return obj;
    };

    if (g.Reflect && typeof _origReflectDefineProperty === "function") {
      g.Reflect.defineProperty = function(obj, key, desc) {
        if (!_isObj(obj) || !_isObj(desc)) {
          return _origReflectDefineProperty(obj, key, desc);
        }
        try {
          g.Object.defineProperty(obj, key, desc);
          return true;
        } catch (_) {
          return false;
        }
      };
    }
    if (g.Reflect && typeof _origReflectGetOwnPropDesc === "function") {
      g.Reflect.getOwnPropertyDescriptor = function(obj, key) {
        return _wrapGetOwnPropDesc(_origReflectGetOwnPropDesc, obj, key);
      };
    }
  }
  // ECMA-262 Annex B polyfills (boa_engine 0.21 ships without `annex-b`,
  // causing `TypeError: not a callable function` on `String.prototype.substr`,
  // `escape`/`unescape`, and `trimLeft`/`trimRight` across Meta, Google, and
  // GitHub bundles).
  if (typeof String.prototype.substr !== "function") {
    String.prototype.substr = function(start, length) {
      var s = String(this);
      var size = s.length;
      var i = Number(start);
      if (isNaN(i)) i = 0;
      else if (i !== Infinity && i !== -Infinity) i = i < 0 ? Math.ceil(i) : Math.floor(i);
      if (i < 0) i = Math.max(size + i, 0);
      var len = length === undefined ? size : Number(length);
      if (isNaN(len)) len = 0;
      else if (len !== Infinity && len !== -Infinity) len = len < 0 ? Math.ceil(len) : Math.floor(len);
      if (len <= 0 || i >= size) return "";
      var end = Math.min(size, i + len);
      return s.slice(i, end);
    };
  }
  if (typeof String.prototype.trimLeft !== "function" && typeof String.prototype.trimStart === "function") {
    String.prototype.trimLeft = String.prototype.trimStart;
  }
  if (typeof String.prototype.trimRight !== "function" && typeof String.prototype.trimEnd === "function") {
    String.prototype.trimRight = String.prototype.trimEnd;
  }
  if (typeof g.escape !== "function") {
    g.escape = function(str) {
      var s = String(str);
      var safe = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789@*_+-./";
      var out = "";
      for (var i = 0; i < s.length; i++) {
        var ch = s.charAt(i);
        if (safe.indexOf(ch) !== -1) {
          out += ch;
        } else {
          var code = s.charCodeAt(i);
          if (code < 256) {
            out += "%" + ("00" + code.toString(16).toUpperCase()).slice(-2);
          } else {
            out += "%u" + ("0000" + code.toString(16).toUpperCase()).slice(-4);
          }
        }
      }
      return out;
    };
  }
  if (typeof g.unescape !== "function") {
    g.unescape = function(str) {
      return String(str)
        .replace(/%u([0-9A-Fa-f]{4})/g, function(_, h) { return String.fromCharCode(parseInt(h, 16)); })
        .replace(/%([0-9A-Fa-f]{2})/g, function(_, h) { return String.fromCharCode(parseInt(h, 16)); });
    };
  }
  if (typeof RegExp.prototype.compile !== "function") {
    RegExp.prototype.compile = function() { return this; };
  }
  if (typeof Object.prototype.__defineGetter__ !== "function") {
    Object.defineProperty(Object.prototype, "__defineGetter__", {
      configurable: true,
      writable: true,
      value: function(prop, fn) {
        Object.defineProperty(this, prop, { get: fn, enumerable: true, configurable: true });
      }
    });
  }
  if (typeof Object.prototype.__defineSetter__ !== "function") {
    Object.defineProperty(Object.prototype, "__defineSetter__", {
      configurable: true,
      writable: true,
      value: function(prop, fn) {
        Object.defineProperty(this, prop, { set: fn, enumerable: true, configurable: true });
      }
    });
  }
  // Window aliases (device-verified Facebook crash: `ReferenceError: self is not defined`).
  if (typeof g.self === "undefined") g.self = g;
  if (typeof g.parent === "undefined") g.parent = g;
  if (typeof g.top === "undefined") g.top = g;
  if (typeof g.frames === "undefined") g.frames = g;
  // Performance API (device-verified GitHub: `ReferenceError: performance is not defined`).
  if (typeof g.performance === "undefined") {
    var _perfT0 = Date.now();
    g.performance = {
      timeOrigin: _perfT0,
      now: function() { return Date.now() - _perfT0; },
      mark: function() {},
      measure: function() {},
      clearMarks: function() {},
      clearMeasures: function() {},
      clearResourceTimings: function() {},
      getEntries: function() { return []; },
      getEntriesByName: function() { return []; },
      getEntriesByType: function() { return []; },
      timing: { navigationStart: _perfT0 }
    };
  }
  // XMLHttpRequest shim backed by fetch (device-verified Google:
  // `ReferenceError: XMLHttpRequest is not defined`).
  if (typeof g.XMLHttpRequest !== "function") {
    g.XMLHttpRequest = function() {
      this.readyState = 0;
      this.status = 0;
      this.statusText = "";
      this.responseText = "";
      this.response = "";
      this.responseType = "";
      this.onreadystatechange = null;
      this.onload = null;
      this.onerror = null;
      this.onabort = null;
      this._method = "GET";
      this._url = "";
      this._headers = {};
      this._listeners = {};
      this._aborted = false;
    };
    g.XMLHttpRequest.UNSENT = 0;
    g.XMLHttpRequest.OPENED = 1;
    g.XMLHttpRequest.HEADERS_RECEIVED = 2;
    g.XMLHttpRequest.LOADING = 3;
    g.XMLHttpRequest.DONE = 4;
    g.XMLHttpRequest.prototype.addEventListener = function(t, fn) {
      if (!this._listeners[t]) this._listeners[t] = [];
      if (typeof fn === "function") this._listeners[t].push(fn);
    };
    g.XMLHttpRequest.prototype.removeEventListener = function(t, fn) {
      if (this._listeners[t]) this._listeners[t] = this._listeners[t].filter(function(f) { return f !== fn; });
    };
    g.XMLHttpRequest.prototype._emit = function(t) {
      var ev = { type: t, target: this };
      var prop = this["on" + t];
      if (typeof prop === "function") { try { prop.call(this, ev); } catch (e) {} }
      var ls = this._listeners[t];
      if (ls) { for (var i = 0; i < ls.length; i++) { try { ls[i].call(this, ev); } catch (e) {} } }
    };
    g.XMLHttpRequest.prototype.open = function(method, url) {
      this._method = String(method || "GET");
      this._url = String(url || "");
      this.readyState = 1;
      this._emit("readystatechange");
    };
    g.XMLHttpRequest.prototype.setRequestHeader = function(k, v) {
      this._headers[String(k)] = String(v);
    };
    g.XMLHttpRequest.prototype.getResponseHeader = function() { return null; };
    g.XMLHttpRequest.prototype.getAllResponseHeaders = function() { return ""; };
    g.XMLHttpRequest.prototype.overrideMimeType = function() {};
    g.XMLHttpRequest.prototype.abort = function() {
      this._aborted = true;
      this.readyState = 4;
      this._emit("abort");
    };
    g.XMLHttpRequest.prototype.send = function(body) {
      var self = this;
      if (typeof g.fetch !== "function") {
        self.readyState = 4;
        self.status = 0;
        self._emit("readystatechange");
        self._emit("error");
        return;
      }
      g.fetch(self._url, { method: self._method, body: body, headers: self._headers }).then(function(res) {
        if (self._aborted) return;
        self.status = (res && res.status) || 200;
        self.readyState = 2;
        self._emit("readystatechange");
        return res && typeof res.text === "function" ? res.text() : "";
      }).then(function(text) {
        if (self._aborted) return;
        self.responseText = String(text || "");
        self.response = self.responseText;
        self.readyState = 4;
        self._emit("readystatechange");
        self._emit("load");
        self._emit("loadend");
      }).catch(function() {
        if (self._aborted) return;
        self.readyState = 4;
        self.status = 0;
        self._emit("readystatechange");
        self._emit("error");
        self._emit("loadend");
      });
    };
  }
  // Minimal History API stub.
  if (typeof g.history === "undefined") {
    g.history = {
      length: 1,
      state: null,
      scrollRestoration: "auto",
      pushState: function(s) { this.state = s; },
      replaceState: function(s) { this.state = s; },
      back: function() {},
      forward: function() {},
      go: function() {}
    };
  }
  // Media/form shorthand constructors (device-verified Facebook:
  // `ReferenceError: Image is not defined`).
  if (typeof g.Image !== "function") {
    g.Image = function(w, h) {
      this.width = w || 0;
      this.height = h || 0;
      this.naturalWidth = this.width;
      this.naturalHeight = this.height;
      this.src = "";
      this.alt = "";
      this.crossOrigin = null;
      this.complete = false;
      this.onload = null;
      this.onerror = null;
      this.addEventListener = function() {};
      this.removeEventListener = function() {};
    };
  }
  if (typeof g.Audio !== "function") {
    g.Audio = function(src) {
      this.src = src || "";
      this.paused = true;
      this.play = function() { return Promise.resolve(); };
      this.pause = function() {};
      this.addEventListener = function() {};
      this.removeEventListener = function() {};
    };
  }
  if (typeof g.Option !== "function") {
    g.Option = function(text, value, defaultSelected, selected) {
      this.text = text || "";
      this.value = value !== undefined ? String(value) : this.text;
      this.defaultSelected = !!defaultSelected;
      this.selected = !!selected;
    };
  }
  // Standard DOM/WebIDL constructor stubs (device-verified ChatGPT:
  // `ReferenceError: HTMLLinkElement is not defined`). Empty functions
  // with prototype objects satisfy instanceof/prototype-patch guards.
  var _domIfaces = [
    "EventTarget", "Node", "Element", "HTMLElement", "HTMLLinkElement",
    "HTMLScriptElement", "HTMLStyleElement", "HTMLMetaElement",
    "HTMLInputElement", "HTMLButtonElement", "HTMLAnchorElement",
    "HTMLImageElement", "HTMLDivElement", "HTMLSpanElement",
    "HTMLFormElement", "HTMLSelectElement", "HTMLOptionElement",
    "HTMLTextAreaElement", "HTMLTemplateElement", "HTMLCanvasElement",
    "HTMLIFrameElement", "HTMLHeadElement", "HTMLBodyElement",
    "HTMLParagraphElement", "HTMLLabelElement", "HTMLUListElement",
    "HTMLLIElement", "HTMLVideoElement", "HTMLAudioElement",
    "HTMLSourceElement", "HTMLTableElement", "HTMLTableRowElement",
    "HTMLTableCellElement", "HTMLHeadingElement", "HTMLBRElement",
    "HTMLHRElement", "HTMLDialogElement", "HTMLPictureElement",
    "HTMLObjectElement", "HTMLEmbedElement", "HTMLMediaElement", "HTMLAreaElement",
    "HTMLFrameElement", "HTMLFrameSetElement", "HTMLAppletElement",
    "HTMLDataListElement", "HTMLOutputElement", "HTMLProgressElement",
    "HTMLMeterElement", "HTMLDetailsElement", "HTMLUnknownElement",
    "SVGElement", "SVGSVGElement", "SVGPathElement", "SVGGElement",
    "SVGCircleElement", "SVGRectElement", "SVGLineElement",
    "SVGPolylineElement", "SVGPolygonElement", "SVGUseElement",
    "SVGDefsElement", "SVGClipPathElement", "SVGMaskElement",
    "SVGTextElement", "SVGTitleElement", "SVGForeignObjectElement",
    "Document", "HTMLDocument", "DocumentFragment", "CharacterData",
    "Text", "Comment", "DocumentType", "DOMException",
    "Event", "UIEvent", "MouseEvent", "PointerEvent", "KeyboardEvent",
    "InputEvent", "FocusEvent", "CustomEvent", "WheelEvent", "TouchEvent",
    "ErrorEvent", "MessageEvent", "ProgressEvent", "PopStateEvent",
    "HashChangeEvent", "StorageEvent",
    "MediaQueryList", "CSSStyleDeclaration", "NodeList", "HTMLCollection",
    "DOMTokenList", "DOMRect", "ShadowRoot", "Range", "Selection",
    "History", "Location", "Navigator"
  ];
  for (var _di = 0; _di < _domIfaces.length; _di++) {
    var _dn = _domIfaces[_di];
    // Event/CustomEvent get real constructors below; stubbing them here
    // (function(){}) would shadow the later shims and break
    // `new Event(...)` / `new CustomEvent(...)` on React pages.
    if (_dn === "Event" || _dn === "CustomEvent") continue;
    if (typeof g[_dn] !== "function") {
      if (_dn === "HTMLElement") {
        g.HTMLElement = function HTMLElement() {
          var el = g.__featherCurrentCE;
          if (el) {
            g.__featherCurrentCE = null;
            return el;
          }
          return g.document && typeof g.document.createElement === "function"
            ? g.document.createElement("div")
            : this;
        };
      } else {
        g[_dn] = function() {};
      }
    }
  }
  // Wire WebIDL inheritance so `x instanceof Element/Node/Event` holds
  // for our wrappers and synthetic events.
  var _protoLinks = [
    ["Node", "EventTarget"], ["Element", "Node"], ["HTMLElement", "Element"],
    ["HTMLAnchorElement", "HTMLElement"], ["HTMLAreaElement", "HTMLElement"],
    ["HTMLObjectElement", "HTMLElement"], ["HTMLEmbedElement", "HTMLElement"],
    ["HTMLMediaElement", "HTMLElement"], ["HTMLFrameElement", "HTMLElement"],
    ["HTMLFrameSetElement", "HTMLElement"], ["HTMLAppletElement", "HTMLElement"],
    ["HTMLDataListElement", "HTMLElement"], ["HTMLOutputElement", "HTMLElement"],
    ["HTMLProgressElement", "HTMLElement"], ["HTMLMeterElement", "HTMLElement"],
    ["HTMLDetailsElement", "HTMLElement"],
    ["SVGElement", "Element"], ["Document", "Node"], ["HTMLDocument", "Document"],
    ["DocumentFragment", "Node"], ["CharacterData", "Node"],
    ["Text", "CharacterData"], ["Comment", "CharacterData"],
    ["DocumentType", "Node"],
    ["UIEvent", "Event"], ["MouseEvent", "UIEvent"], ["PointerEvent", "MouseEvent"],
    ["WheelEvent", "MouseEvent"], ["TouchEvent", "UIEvent"],
    ["KeyboardEvent", "UIEvent"], ["InputEvent", "UIEvent"],
    ["FocusEvent", "UIEvent"], ["CustomEvent", "Event"],
    ["ErrorEvent", "Event"], ["MessageEvent", "Event"],
    ["ProgressEvent", "Event"], ["PopStateEvent", "Event"],
    ["HashChangeEvent", "Event"], ["StorageEvent", "Event"]
  ];
  for (var _pl = 0; _pl < _protoLinks.length; _pl++) {
    try {
      var _pc = g[_protoLinks[_pl][0]], _pp = g[_protoLinks[_pl][1]];
      if (_pc && _pp && _pc.prototype && _pp.prototype &&
          Object.getPrototypeOf(_pc.prototype) !== _pp.prototype) {
        Object.setPrototypeOf(_pc.prototype, _pp.prototype);
      }
    } catch (_) {}
  }
  // contentEditable IDL: React/ProseMirror publish the attribute through
  // the IDL setter; without it the host DOM never gets contenteditable.
  if (g.HTMLElement && g.HTMLElement.prototype) {
    try {
      Object.defineProperty(g.HTMLElement.prototype, "contentEditable", {
        get: function() {
          var v = this.getAttribute ? this.getAttribute("contenteditable") : null;
          if (v === null) return "inherit";
          if (v === "") return "true";
          return String(v);
        },
        set: function(v) {
          if (this.setAttribute) this.setAttribute("contenteditable", String(v));
        },
        configurable: true
      });
      Object.defineProperty(g.HTMLElement.prototype, "isContentEditable", {
        get: function() {
          var el = this;
          while (el) {
            var v = el.getAttribute ? el.getAttribute("contenteditable") : null;
            if (v !== null) {
              var lv = String(v).toLowerCase();
              if (lv === "" || lv === "true" || lv === "plaintext-only") return true;
              if (lv === "false") return false;
            }
            el = el.parentElement;
          }
          return false;
        },
        configurable: true
      });
    } catch (_) {}
  }
  // Node prototype accessors: Octane's helper locates `nextSibling`/`parentNode`
  // own properties on a DOM prototype, then reads the descriptor getter; our
  // wrappers carry those as own accessors, so mirror them on Node.prototype.
  if (g.Node && g.Node.prototype) {
    var _nodeProtoProps = ["nextSibling", "previousSibling", "parentNode", "parentElement"];
    var _mkNodeProtoGetter = function(name) {
      var getter = function() {
        try {
          var d = Object.getOwnPropertyDescriptor(this, name);
          if (d && typeof d.get === "function" && d.get !== getter) return d.get.call(this);
        } catch (_) {}
        return null;
      };
      return getter;
    };
    for (var _np = 0; _np < _nodeProtoProps.length; _np++) {
      try {
        var _npn = _nodeProtoProps[_np];
        if (!Object.prototype.hasOwnProperty.call(g.Node.prototype, _npn)) {
          Object.defineProperty(g.Node.prototype, _npn, {
            configurable: true,
            enumerable: false,
            get: _mkNodeProtoGetter(_npn)
          });
        }
      } catch (_) {}
    }
  }
  if (g.Node && g.Node.prototype) {
    var _nodeProtoMethods = ["compareDocumentPosition", "contains"];
    for (var _nm = 0; _nm < _nodeProtoMethods.length; _nm++) {
      try {
        (function(name) {
          if (Object.prototype.hasOwnProperty.call(g.Node.prototype, name)) return;
          var method = function(arg) {
            try {
              var d = Object.getOwnPropertyDescriptor(this, name);
              if (d && typeof d.value === "function" && d.value !== method) return d.value.call(this, arg);
            } catch (_) {}
            return name === "contains" ? false : 0;
          };
          Object.defineProperty(g.Node.prototype, name, {
            configurable: true,
            enumerable: false,
            writable: true,
            value: method
          });
        })(_nodeProtoMethods[_nm]);
      } catch (_) {}
    }
  }
  // Boa's Array.prototype.sort uses Rust slice::sort_by, which aborts the
  // process when a JS comparator is inconsistent (real engines implement an
  // implementation-defined order instead). Provide a JS merge sort for the
  // comparator form so page comparators can never panic the engine.
  if (typeof Array.prototype.sort === "function" && !Array.prototype.sort.__featherSafeSort) {
    var _featherOrigSort = Array.prototype.sort;
    var _featherSafeSort = function(comparefn) {
      if (typeof comparefn !== "function") return _featherOrigSort.call(this, comparefn);
      var len = this.length >>> 0;
      var arr = [];
      for (var i = 0; i < len; i++) arr.push(this[i]);
      var merge = function(a) {
        if (a.length <= 1) return a;
        var mid = a.length >> 1;
        var left = merge(a.slice(0, mid));
        var right = merge(a.slice(mid));
        var out = [], li = 0, ri = 0;
        while (li < left.length && ri < right.length) {
          var cmp = comparefn(left[li], right[ri]);
          if (cmp > 0) out.push(right[ri++]);
          else out.push(left[li++]);
        }
        while (li < left.length) out.push(left[li++]);
        while (ri < right.length) out.push(right[ri++]);
        return out;
      };
      var sorted = merge(arr);
      for (var k = 0; k < len; k++) this[k] = sorted[k];
      return this;
    };
    _featherSafeSort.__featherSafeSort = true;
    Array.prototype.sort = _featherSafeSort;
  }
  var _htmlProtoMap = {
    input: "HTMLInputElement", button: "HTMLButtonElement",
    a: "HTMLAnchorElement", img: "HTMLImageElement", div: "HTMLDivElement",
    span: "HTMLSpanElement", form: "HTMLFormElement", select: "HTMLSelectElement",
    option: "HTMLOptionElement", textarea: "HTMLTextAreaElement",
    link: "HTMLLinkElement", script: "HTMLScriptElement", style: "HTMLStyleElement",
    meta: "HTMLMetaElement", template: "HTMLTemplateElement",
    canvas: "HTMLCanvasElement", iframe: "HTMLIFrameElement",
    head: "HTMLHeadElement", body: "HTMLBodyElement",
    p: "HTMLParagraphElement", label: "HTMLLabelElement", ul: "HTMLUListElement",
    li: "HTMLLIElement", video: "HTMLVideoElement", audio: "HTMLAudioElement",
    source: "HTMLSourceElement", table: "HTMLTableElement",
    tr: "HTMLTableRowElement", td: "HTMLTableCellElement", th: "HTMLTableCellElement",
    h1: "HTMLHeadingElement", h2: "HTMLHeadingElement", h3: "HTMLHeadingElement",
    h4: "HTMLHeadingElement", h5: "HTMLHeadingElement", h6: "HTMLHeadingElement",
    br: "HTMLBRElement", hr: "HTMLHRElement", dialog: "HTMLDialogElement",
    picture: "HTMLPictureElement"
  };
  for (var _hk in _htmlProtoMap) {
    try {
      var _hc = g[_htmlProtoMap[_hk]], _hp = g.HTMLElement;
      if (_hc && _hp && _hc.prototype && _hp.prototype &&
          _hc !== _hp && Object.getPrototypeOf(_hc.prototype) !== _hp.prototype) {
        Object.setPrototypeOf(_hc.prototype, _hp.prototype);
      }
    } catch (_) {}
  }
  var _svgProtoMap = {
    svg: "SVGSVGElement", path: "SVGPathElement", g: "SVGGElement",
    circle: "SVGCircleElement", rect: "SVGRectElement", line: "SVGLineElement",
    polyline: "SVGPolylineElement", polygon: "SVGPolygonElement",
    use: "SVGUseElement", defs: "SVGDefsElement", clippath: "SVGClipPathElement",
    mask: "SVGMaskElement", text: "SVGTextElement", title: "SVGTitleElement",
    foreignobject: "SVGForeignObjectElement"
  };
  for (var _sk in _svgProtoMap) {
    try {
      var _sc = g[_svgProtoMap[_sk]], _sp = g.SVGElement;
      if (_sc && _sp && _sc.prototype && _sp.prototype &&
          _sc !== _sp && Object.getPrototypeOf(_sc.prototype) !== _sp.prototype) {
        Object.setPrototypeOf(_sc.prototype, _sp.prototype);
      }
    } catch (_) {}
  }
  if (g.Node) {
    var _nodeConsts = {
      ELEMENT_NODE: 1, ATTRIBUTE_NODE: 2, TEXT_NODE: 3, CDATA_SECTION_NODE: 4,
      PROCESSING_INSTRUCTION_NODE: 7, COMMENT_NODE: 8, DOCUMENT_NODE: 9,
      DOCUMENT_TYPE_NODE: 10, DOCUMENT_FRAGMENT_NODE: 11,
      DOCUMENT_POSITION_DISCONNECTED: 1, DOCUMENT_POSITION_PRECEDING: 2,
      DOCUMENT_POSITION_FOLLOWING: 4, DOCUMENT_POSITION_CONTAINS: 8,
      DOCUMENT_POSITION_CONTAINED_BY: 16, DOCUMENT_POSITION_IMPLEMENTATION_SPECIFIC: 32
    };
    for (var _nc in _nodeConsts) {
      if (g.Node[_nc] === undefined) g.Node[_nc] = _nodeConsts[_nc];
    }
  }
  var nextTimer = 1;
  var timers = {};
  function schedule(fn, delay, repeat, extra) {
    var id = nextTimer++;
    if (typeof fn === "function") {
      timers[id] = { fn: fn, args: extra, delay: delay || 0, repeat: !!repeat, cleared: false };
      g.__featherRawSetTimeout("globalThis.__featherFireTimer(" + id + ")", delay || 0);
    } else if (fn !== undefined && fn !== null) {
      var code = String(fn);
      timers[id] = { code: code, delay: delay || 0, repeat: !!repeat, cleared: false };
      g.__featherRawSetTimeout("globalThis.__featherFireTimer(" + id + ")", delay || 0);
    }
    return id;
  }
  g.__featherFireTimer = function(id) {
    var t = timers[id];
    if (!t || t.cleared) return;
    if (!t.repeat) delete timers[id];
    try {
      if (t.fn) { t.fn.apply(g, t.args || []); }
      else if (t.code) {
        if (typeof g.__featherEvalScript === "function") g.__featherEvalScript(String(t.code));
        else (0, eval)(t.code);
      }
    } catch (e) {
      var _src = String(t.fn || t.code || "").replace(/\s+/g, " ").slice(0, 140);
      var _stk = "";
      try { if (e && e.stack) _stk = " | stack=" + String(e.stack).replace(/\s+/g, " ").slice(0, 260); } catch (_) {}
      try { g.console && g.console.error("timer task failed: " + String(e) + " | fn=" + _src + _stk); } catch (_) {}
      throw e;
    } finally {
      if (t.repeat && !t.cleared) {
        g.__featherRawSetTimeout("globalThis.__featherFireTimer(" + id + ")", t.delay);
      }
    }
  };
  g.setTimeout = function(fn, delay) {
    var extra = Array.prototype.slice.call(arguments, 2);
    return schedule(fn, delay, false, extra);
  };
  g.setInterval = function(fn, delay) {
    var extra = Array.prototype.slice.call(arguments, 2);
    return schedule(fn, delay, true, extra);
  };
  g.clearTimeout = function(id) { if (timers[id]) { timers[id].cleared = true; delete timers[id]; } };
  g.clearInterval = g.clearTimeout;
  g.requestAnimationFrame = function(cb) { return g.setTimeout(function() { cb(Date.now()); }, 16); };
  g.cancelAnimationFrame = g.clearTimeout;
  if (typeof g.queueMicrotask !== "function") {
    g.queueMicrotask = function(fn) { Promise.resolve().then(fn); };
  }

  var listenerMap = {};
  function bucket(key) {
    if (!listenerMap[key]) listenerMap[key] = {};
    return listenerMap[key];
  }
  g.__featherAddListener = function(key, type, fn) {
    if (typeof fn !== "function") return;
    var b = bucket(key);
    if (!b[type]) b[type] = [];
    b[type].push(fn);
  };
  g.__featherRemoveListener = function(key, type, fn) {
    var b = listenerMap[key];
    if (!b || !b[type]) return;
    b[type] = b[type].filter(function(f) { return f !== fn; });
  };
  g.__featherDispatchEvent = function(key, evt) {
    if (!evt) return true;
    var type = typeof evt === "string" ? evt : String(evt.type || "");
    var ev = typeof evt === "string" ? { type: type, target: null, defaultPrevented: false, preventDefault: function() { this.defaultPrevented = true; }, stopPropagation: function() {} } : evt;
    if (typeof ev.preventDefault !== "function") ev.preventDefault = function() { this.defaultPrevented = true; };
    if (typeof ev.stopPropagation !== "function") ev.stopPropagation = function() {};
    var b = listenerMap[key];
    if (b && b[type]) {
      var list = b[type].slice();
      var thisArg = (ev && ev.currentTarget) ? ev.currentTarget : g;
      for (var i = 0; i < list.length; i++) {
        try { list[i].call(thisArg, ev); } catch (e) { if (g.console && g.console.error) g.console.error(String(e) + (e && e.stack ? " | " + e.stack : "")); }
      }
    }
    return !ev.defaultPrevented;
  };
  // Bubbling click dispatch for host taps (React root delegation):
  // Bubbling click dispatch for host taps (React root delegation).
  // Rust (tap_at) supplies the full ancestor chain of node ids
  // (target -> ... -> html) computed from the bridged document.
  // Dispatch is registry-only: it invokes the listener buckets for
  // each id target-up and NEVER resolves/builds element wrappers
  // mid-dispatch (native wrapper builds re-enter query machinery on
  // this stack and segfault Boa on large pages — device-verified
  // twice). target/currentTarget carry the already-cached wrapper
  // when one exists (the common case: the page wrapped the node to
  // register handlers), else null; `this` mirrors currentTarget.
  function __featherInvokeBucket(key, ev) {
    var b = listenerMap[key];
    if (!b || !b[ev.type]) return;
    var list = b[ev.type].slice();
    for (var i = 0; i < list.length; i++) {
      try { list[i].call(ev.currentTarget, ev); } catch (e) { if (g.console && g.console.error) g.console.error(String(e) + (e && e.stack ? " | " + e.stack : "")); }
      if (ev.__featherStopImmediate) break;
    }
  }
  function __featherCachedWrapper(id) {
    try {
      if (g.__featherNodeWrappers) return g.__featherNodeWrappers[String(id)] || null;
    } catch (_) {}
    return null;
  }
  // Minimal stand-in for a node the page never wrapped: carries the
  // __nodeId marker delegation code keys off.
  function __featherNodeStandIn(id) {
    return { __nodeId: id, nodeType: 1 };
  }
  // Click targets/ancestors must be real wrappers: site delegation
  // handlers read ownerDocument/closest/hasAttribute on event.target.
  function __featherEnsureWrapper(id) {
    var w = __featherCachedWrapper(id);
    if (w) return w;
    try {
      if (typeof g.__featherWrapNode === "function") {
        w = g.__featherWrapNode(id);
        if (w) return w;
      }
    } catch (_) {}
    return __featherNodeStandIn(id);
  }
  // HTMLFormElement.elements: controls made available via querySelectorAll
  // (comma selector) with array indexing, namedItem/item, named lookup and
  // iteration. Returns a live-ish snapshot per access.
  g.__featherFormElements = function(form) {
    var nodes = [];
    try {
      if (form && form.querySelectorAll) {
        var list = form.querySelectorAll("input, select, textarea, button, fieldset, object, output");
        for (var i = 0; i < list.length; i++) nodes.push(list[i]);
      }
    } catch (_) {}
    var coll = {};
    for (var j = 0; j < nodes.length; j++) coll[j] = nodes[j];
    coll.length = nodes.length;
    coll.item = function(i) { i = Number(i) || 0; return nodes[i] || null; };
    coll.namedItem = function(name) {
      name = String(name);
      for (var i = 0; i < nodes.length; i++) {
        var el = nodes[i];
        if (el && el.getAttribute && el.getAttribute("name") === name) return el;
      }
      for (var i = 0; i < nodes.length; i++) {
        var el = nodes[i];
        if (el && el.getAttribute && el.getAttribute("id") === name) return el;
      }
      return null;
    };
    for (var k = 0; k < nodes.length; k++) {
      var el = nodes[k];
      var nm = el && el.getAttribute && el.getAttribute("name");
      if (nm && !(nm in coll)) coll[nm] = el;
    }
    try {
      coll[Symbol.iterator] = function() {
        var idx = 0;
        return { next: function() {
          return idx < nodes.length
            ? { value: nodes[idx++], done: false }
            : { value: undefined, done: true };
        } };
      };
    } catch (_) {}
    return coll;
  };
  // chainIds: [targetId, parentId, ..., htmlId] (document excluded).
  // Returns false only when a handler called preventDefault().
  g.__featherDispatchClick = function(chainIds, x, y) {
    var pathIds = [];
    for (var i = 0; i < chainIds.length; i++) pathIds.push(chainIds[i]);
    // Browser-like tap sequence: Radix dismissable layers close on
    // pointerdown outside; click-only dispatch left the drawer stuck.
    var types = ["pointerdown", "mousedown", "pointerup", "mouseup", "click"];
    var clickPrevented = false;
    for (var ti = 0; ti < types.length; ti++) {
      var type = types[ti];
      var stopped = false;
      var ev = {
        type: type,
        bubbles: true,
        cancelable: true,
        isTrusted: true,
        button: 0,
        buttons: (type === "pointerdown" || type === "mousedown") ? 1 : 0,
        detail: 1,
        target: pathIds.length ? __featherEnsureWrapper(pathIds[0]) : null,
        srcElement: null,
        currentTarget: null,
        relatedTarget: null,
        view: null,
        defaultPrevented: false,
        clientX: x || 0,
        clientY: y || 0,
        pageX: x || 0,
        pageY: y || 0,
        screenX: x || 0,
        screenY: y || 0,
        pointerId: 1,
        pointerType: "touch",
        isPrimary: true,
        width: 1,
        height: 1,
        pressure: (type === "pointerdown") ? 0.5 : 0,
        preventDefault: function() { this.defaultPrevented = true; },
        stopPropagation: function() { stopped = true; },
        stopImmediatePropagation: function() { stopped = true; this.__featherStopImmediate = true; },
        composedPath: function() {
          var out = [];
          for (var j = 0; j < pathIds.length; j++) {
            out.push(__featherEnsureWrapper(pathIds[j]));
          }
          out.push(g.document);
          out.push(g);
          return out;
        }
      };
      ev.srcElement = ev.target;
      ev.view = g;
      try {
        var ctor = (type.indexOf("pointer") === 0 && g.PointerEvent) ? g.PointerEvent : g.MouseEvent;
        if (ctor && ctor.prototype) Object.setPrototypeOf(ev, ctor.prototype);
      } catch (_) {}
      for (var ei = 0; ei < pathIds.length; ei++) {
        if (stopped) break;
        ev.currentTarget = __featherEnsureWrapper(pathIds[ei]);
        __featherInvokeBucket("el:" + pathIds[ei], ev);
      }
      if (!stopped && g.document) {
        ev.currentTarget = g.document;
        __featherInvokeBucket("document", ev);
      }
      if (!stopped) {
        ev.currentTarget = g;
        __featherInvokeBucket("window", ev);
      }
      ev.currentTarget = null;
      if (type === "click") clickPrevented = ev.defaultPrevented;
    }
    return !clickPrevented;
  };
  g.__featherSetEditableText = function(id, value) {
    var el = __featherEnsureWrapper(id);
    if (!el) return false;
    try { el.textContent = value; } catch (_) { return false; }
    return true;
  };
  g.__featherDispatchFocus = function(chainIds, type) {
    var pathIds = [];
    for (var fi = 0; fi < chainIds.length; fi++) pathIds.push(chainIds[fi]);
    if (!pathIds.length) return true;
    var fstopped = false;
    var fev = {
      type: type,
      bubbles: type === "focusin",
      cancelable: false,
      isTrusted: true,
      target: __featherEnsureWrapper(pathIds[0]),
      srcElement: null,
      currentTarget: null,
      relatedTarget: null,
      defaultPrevented: false,
      preventDefault: function() { this.defaultPrevented = true; },
      stopPropagation: function() { fstopped = true; },
      stopImmediatePropagation: function() { fstopped = true; this.__featherStopImmediate = true; }
    };
    fev.srcElement = fev.target;
    if (type === "focus" || type === "focusin") g.__featherActiveElement = fev.target;
    if (type === "focus") {
      fev.currentTarget = fev.target;
      __featherInvokeBucket("el:" + pathIds[0], fev);
      return !fev.defaultPrevented;
    }
    for (var fj = 0; fj < pathIds.length; fj++) {
      if (fstopped) break;
      fev.currentTarget = __featherEnsureWrapper(pathIds[fj]);
      __featherInvokeBucket("el:" + pathIds[fj], fev);
    }
    if (!fstopped && g.document) {
      fev.currentTarget = g.document;
      __featherInvokeBucket("document", fev);
    }
    if (!fstopped) {
      fev.currentTarget = g;
      __featherInvokeBucket("window", fev);
    }
    return !fev.defaultPrevented;
  };
  g.__featherDispatchInput = function(chainIds, value) {
    var pathIds = [];
    var i;
    for (i = 0; i < chainIds.length; i++) pathIds.push(chainIds[i]);
    var stopped = false;
    var inputTarget = pathIds.length ? __featherEnsureWrapper(pathIds[0]) : null;
    if (inputTarget) {
      try {
        var inputTag = String(inputTarget.tagName || "").toUpperCase();
        if (inputTag === "TEXTAREA" || inputTag === "INPUT") {
          inputTarget.setAttribute("value", value);
          if (inputTag === "TEXTAREA") inputTarget.textContent = value;
        }
      } catch (_) {}
    }
    var ev = {
      type: "input",
      bubbles: true,
      cancelable: false,
      isTrusted: true,
      target: pathIds.length ? __featherEnsureWrapper(pathIds[0]) : null,
      srcElement: null,
      currentTarget: null,
      defaultPrevented: false,
      data: value,
      inputType: "insertText",
      isComposing: false,
      preventDefault: function() { this.defaultPrevented = true; },
      stopPropagation: function() { stopped = true; },
      stopImmediatePropagation: function() { stopped = true; this.__featherStopImmediate = true; },
      composedPath: function() {
        var out = [];
        for (var j = 0; j < pathIds.length; j++) {
          out.push(__featherEnsureWrapper(pathIds[j]));
        }
        out.push(g.document);
        out.push(g);
        return out;
      }
    };
    ev.srcElement = ev.target;
    try {
      if (g.InputEvent && g.InputEvent.prototype) Object.setPrototypeOf(ev, g.InputEvent.prototype);
    } catch (_) {}
    var inputTypes = ["beforeinput", "input", "change"];
    for (var it = 0; it < inputTypes.length; it++) {
      ev.type = inputTypes[it];
      stopped = false;
      ev.__featherStopImmediate = false;
      ev.defaultPrevented = false;
      for (i = 0; i < pathIds.length; i++) {
        if (stopped) break;
        ev.currentTarget = __featherEnsureWrapper(pathIds[i]);
        __featherInvokeBucket("el:" + pathIds[i], ev);
      }
      if (!stopped && g.document) {
        ev.currentTarget = g.document;
        __featherInvokeBucket("document", ev);
      }
      if (!stopped) {
        ev.currentTarget = g;
        __featherInvokeBucket("window", ev);
      }
      ev.currentTarget = null;
    }
    return !ev.defaultPrevented;
  };
  g.addEventListener = function(t, fn) { g.__featherAddListener("window", t, fn); };
  g.removeEventListener = function(t, fn) { g.__featherRemoveListener("window", t, fn); };
  g.dispatchEvent = function(evt) { return g.__featherDispatchEvent("window", evt); };
  if (g.document) {
    g.document.addEventListener = function(t, fn) { g.__featherAddListener("document", t, fn); };
    g.document.removeEventListener = function(t, fn) { g.__featherRemoveListener("document", t, fn); };
    g.document.dispatchEvent = function(evt) { return g.__featherDispatchEvent("document", evt); };
    if (!("oninput" in g.document)) g.document.oninput = null;
    g.document.readyState = "loading";
  }
  g.__featherDispatchLifecycle = function() {
    if (g.document) {
      g.document.readyState = "interactive";
      g.__featherDispatchEvent("document", "readystatechange");
    }
    g.__featherDispatchEvent("document", "DOMContentLoaded");
    g.__featherDispatchEvent("window", "DOMContentLoaded");
    if (g.document) {
      g.document.readyState = "complete";
      g.__featherDispatchEvent("document", "readystatechange");
    }
    g.__featherDispatchEvent("window", "load");
  };
  if (!g.__featherModules) {
    g.__featherModules = Object.create(null);
  }
  if (!g.__featherImportMap) {
    g.__featherImportMap = { exact: {}, prefixes: [] };
  }
  if (!g.__featherLoadedModules) {
    g.__featherLoadedModules = Object.create(null);
  }
  if (!g.__featherPendingImports) {
    g.__featherPendingImports = Object.create(null);
  }
  if (!g.__featherDynamicImportCount) {
    g.__featherDynamicImportCount = 0;
  }
  if (!g.__featherVisitingModules) {
    g.__featherVisitingModules = Object.create(null);
  }
  if (!g.__featherStartedResources) {
    g.__featherStartedResources = Object.create(null);
  }
  if (!g.__featherStartedUrls) {
    g.__featherStartedUrls = Object.create(null);
  }
  if (!g.__featherDynamicResourceCount) {
    g.__featherDynamicResourceCount = 0;
  }
  function __featherIsModLoaded(u) {
    return !!(
      (g.__featherLoadedModules && g.__featherLoadedModules[u]) ||
      (g.__featherModules && Object.prototype.hasOwnProperty.call(g.__featherModules, u))
    );
  }
  g.__featherSeedInitialResources = function() {
    if (!g.document || typeof g.document.getElementsByTagName !== "function") return;
    var scripts = g.document.getElementsByTagName("script");
    for (var i = 0; i < scripts.length; i++) {
      var s = scripts[i] && scripts[i].getAttribute ? scripts[i].getAttribute("src") : "";
      if (s) {
        var su = g.__featherResolveResourceUrl(s);
        if (su) g.__featherStartedUrls[su] = true;
      }
    }
    var links = g.document.getElementsByTagName("link");
    for (var j = 0; j < links.length; j++) {
      var el = links[j];
      var rel = String((el && el.getAttribute && el.getAttribute("rel")) || "").toLowerCase();
      if (rel.split(/\s+/).indexOf("stylesheet") >= 0) {
        var h = el.getAttribute ? el.getAttribute("href") : "";
        if (h) {
          var hu = g.__featherResolveResourceUrl(h);
          if (hu) g.__featherStartedUrls[hu] = true;
        }
      }
    }
  };
  g.__featherResolveResourceUrl = function(raw) {
    var s = String(raw || "").trim();
    if (!s) return "";
    if (/^https?:\/\//i.test(s)) return s;
    try {
      var base = (g.document && g.document.baseURI) || (g.location && g.location.href) || "about:blank";
      return new g.URL(s, base).href;
    } catch (_) {
      return s;
    }
  };
  g.__featherShortUrl = function(u) {
    var s = String(u || "");
    var q = s.indexOf("?");
    if (q >= 0) s = s.slice(0, q);
    var slash = s.lastIndexOf("/");
    if (slash >= 0 && slash + 1 < s.length) return s.slice(slash + 1);
    return s.length > 64 ? s.slice(s.length - 64) : s;
  };
  g.__featherScriptMode = function(typeAttr) {
    var t = String(typeAttr || "").split(";")[0].trim().toLowerCase();
    if (!t) return "classic";
    if (t === "module") return "module";
    if (
      t === "text/javascript" ||
      t === "application/javascript" ||
      t === "text/ecmascript" ||
      t === "application/ecmascript" ||
      t === "text/jscript" ||
      t === "text/x-javascript" ||
      t === "application/x-javascript"
    ) {
      return "classic";
    }
    return "";
  };
  g.__featherFireResourceEvent = function(el, nodeId, type) {
    var ev = {
      type: type,
      target: el || null,
      currentTarget: el || null,
      defaultPrevented: false,
      preventDefault: function() { this.defaultPrevented = true; },
      stopPropagation: function() {}
    };
    var handlerName = type === "load" ? "onload" : "onerror";
    if (el && typeof el[handlerName] === "function") {
      try {
        el[handlerName].call(el, ev);
      } catch (e) {
        if (g.console && g.console.error) {
          g.console.error("[resource " + type + "]", e && e.stack ? e.stack : String(e));
        }
      }
    }
    g.__featherDispatchEvent("el:" + nodeId, ev);
  };
  g.__featherLoadDynamicScript = function(el, nodeId, src, typeAttr) {
    var key = String(nodeId);
    if (g.__featherStartedResources[key]) return;
    var mode = g.__featherScriptMode(typeAttr);
    if (!mode) return;
    var url = g.__featherResolveResourceUrl(src);
    if (!url || !/^https?:\/\//i.test(url)) return;
    if (g.__featherStartedUrls[url] || (mode === "module" && __featherIsModLoaded(url))) {
      g.__featherStartedResources[key] = true;
      g.__featherFireResourceEvent(el, key, "load");
      return;
    }
    if (g.__featherDynamicResourceCount >= 256) return;
    g.__featherStartedResources[key] = true;
    g.__featherStartedUrls[url] = true;
    g.__featherDynamicResourceCount++;
    var _resP = g.fetch(url).then(function(resp) {
      if (!resp || !resp.ok) {
        throw new Error("HTTP " + (resp ? resp.status : 0) + " for " + g.__featherShortUrl(url));
      }
      return resp.text();
    }).then(function(code) {
      if (mode === "module") {
        var mapJson = "{}";
        try { mapJson = JSON.stringify(g.__featherImportMap || {}); } catch (_) {}
        var info = JSON.parse(g.__featherTranspileModule(code, url, mapJson));
        var deps = Array.isArray(info.deps) ? info.deps : [];
        var anc = {};
        anc[url] = true;
        var depPromises = [];
        for (var i = 0; i < deps.length; i++) {
          var d = deps[i];
          if (d && d !== url && !__featherIsModLoaded(d) && !anc[d]) {
            depPromises.push(g.__featherDynamicImport(d, url, anc));
          }
        }
        return Promise.all(depPromises).then(function() {
          var prev = g.document ? g.document.currentScript : null;
          try {
            if (g.document) g.document.currentScript = el || null;
            g.__featherLoadedModules[url] = true;
            if (typeof g.__featherEvalScript === "function") g.__featherEvalScript(info.code);
            else (0, eval)(info.code);
          } catch (e) {
            if (g.console && g.console.error) {
              g.console.error("[script] " + g.__featherShortUrl(url) + ": " + String(e) + (e && e.stack ? " | " + e.stack : ""));
            }
          } finally {
            delete g.__featherPendingImports[url];
            if (g.document) g.document.currentScript = prev;
          }
          g.__featherFireResourceEvent(el, key, "load");
          return g.__featherModules[url] || {};
        });
      }
      var prev = g.document ? g.document.currentScript : null;
      try {
        if (g.document) g.document.currentScript = el || null;
        if (typeof g.__featherEvalScript === "function") g.__featherEvalScript(code);
        else (0, eval)(code);
      } catch (e) {
        if (g.console && g.console.error) {
          g.console.error("[script] " + g.__featherShortUrl(url) + ": " + String(e) + (e && e.stack ? " | " + e.stack : ""));
        }
      } finally {
        if (g.document) g.document.currentScript = prev;
      }
      g.__featherFireResourceEvent(el, key, "load");
    }).catch(function(err) {
      if (mode === "module") delete g.__featherPendingImports[url];
      if (g.console && g.console.error) {
        g.console.error("[script load] " + g.__featherShortUrl(url) + ": " + String(err) + (err && err.stack ? " | " + err.stack : ""));
      }
      g.__featherFireResourceEvent(el, key, "error");
    });
    if (mode === "module") g.__featherPendingImports[url] = _resP;
  };
  g.__featherLoadDynamicLink = function(el, nodeId, href, relAttr) {
    var key = String(nodeId);
    if (g.__featherStartedResources[key]) return;
    var tokens = String(relAttr || "").toLowerCase().split(/\s+/);
    var isSheet = false;
    for (var i = 0; i < tokens.length; i++) {
      if (tokens[i] === "stylesheet") { isSheet = true; break; }
    }
    if (!isSheet) return;
    var url = g.__featherResolveResourceUrl(href);
    if (!url || !/^https?:\/\//i.test(url)) return;
    if (g.__featherStartedUrls[url]) {
      g.__featherStartedResources[key] = true;
      g.__featherFireResourceEvent(el, key, "load");
      return;
    }
    if (g.__featherDynamicResourceCount >= 128) return;
    g.__featherStartedResources[key] = true;
    g.__featherStartedUrls[url] = true;
    g.__featherDynamicResourceCount++;
    g.fetch(url).then(function(resp) {
      if (!resp || !resp.ok) {
        throw new Error("HTTP " + (resp ? resp.status : 0) + " for " + g.__featherShortUrl(url));
      }
      return resp.text();
    }).then(function(css) {
      if (css && typeof g.__featherPushDynamicCss === "function") {
        g.__featherPushDynamicCss(css);
      }
      g.__featherFireResourceEvent(el, key, "load");
    }).catch(function(err) {
      if (g.console && g.console.error) {
        g.console.error("[css load] " + g.__featherShortUrl(url) + ": " + String(err) + (err && err.stack ? " | " + err.stack : ""));
      }
      g.__featherFireResourceEvent(el, key, "error");
    });
  };
  g.__featherResolveModule = function(spec, baseUrl) {
    var s = String(spec || "").trim();
    if (!s) return "";
    var map = g.__featherImportMap || {};
    if (map.exact && Object.prototype.hasOwnProperty.call(map.exact, s)) return map.exact[s];
    if (Array.isArray(map.prefixes)) {
      for (var i = 0; i < map.prefixes.length; i++) {
        var pair = map.prefixes[i];
        if (s.indexOf(pair[0]) === 0) return pair[1] + s.slice(pair[0].length);
      }
    }
    if (/^https?:\/\//i.test(s)) return s;
    try {
      return new g.URL(s, baseUrl || (g.location && g.location.href) || "about:blank").href;
    } catch (_) {
      return s;
    }
  };
  g.__featherDynamicImportAt = function(baseUrl) {
    return function(spec) {
      return g.__featherDynamicImport(spec, baseUrl);
    };
  };
  g.__featherDynamicImport = function(spec, baseUrl, ancestors) {
    var url = g.__featherResolveModule(spec, baseUrl);
    if (!url || !/^https?:\/\//i.test(url)) {
      return Promise.reject(new TypeError("Cannot resolve module: " + spec));
    }
    if (__featherIsModLoaded(url)) {
      return Promise.resolve(g.__featherModules[url] || {});
    }
    if (ancestors && ancestors[url]) {
      return Promise.resolve(g.__featherModules[url] || {});
    }
    if (g.__featherPendingImports[url]) {
      return g.__featherPendingImports[url];
    }
    if (g.__featherDynamicImportCount >= 256) {
      return Promise.reject(new TypeError("Dynamic import budget exceeded: " + url));
    }
    g.__featherDynamicImportCount++;
    g.__featherVisitingModules[url] = true;
    var nextAnc = {};
    if (ancestors) {
      for (var ak in ancestors) {
        if (Object.prototype.hasOwnProperty.call(ancestors, ak)) nextAnc[ak] = true;
      }
    }
    nextAnc[url] = true;
    var p = g.fetch(url).then(function(resp) {
      if (!resp || !resp.ok) throw new TypeError("Failed to fetch module: " + url);
      return resp.text();
    }).then(function(src) {
      var mapJson = "{}";
      try { mapJson = JSON.stringify(g.__featherImportMap || {}); } catch (_) {}
      var info = JSON.parse(g.__featherTranspileModule(src, url, mapJson));
      var deps = Array.isArray(info.deps) ? info.deps : [];
      var depPromises = [];
      for (var i = 0; i < deps.length; i++) {
        var d = deps[i];
        if (d && d !== url && !__featherIsModLoaded(d) && !nextAnc[d]) {
          depPromises.push(g.__featherDynamicImport(d, url, nextAnc));
        }
      }
      return Promise.all(depPromises).then(function() {
        g.__featherLoadedModules[url] = true;
        delete g.__featherVisitingModules[url];
        if (typeof g.__featherEvalScript === "function") g.__featherEvalScript(info.code);
        else (0, eval)(info.code);
        return g.__featherModules[url] || {};
      });
    });
    g.__featherPendingImports[url] = p;
    p.then(function() {
      delete g.__featherPendingImports[url];
      delete g.__featherVisitingModules[url];
    }, function(err) {
      delete g.__featherPendingImports[url];
      delete g.__featherVisitingModules[url];
      try { if (g.console && g.console.warn) g.console.warn("[import fail] " + url + ": " + err + (err && err.stack ? " | " + err.stack : "")); } catch (_) {}
    });
    return p;
  };
  if (!g.__featherCEInstances) {
    g.__featherCEInstances = Object.create(null);
  }
  if (!g.__featherNodeWrappers) {
    g.__featherNodeWrappers = Object.create(null);
  }
  if (!g.customElements) {
    var __ceReg = Object.create(null);
    var __ceWait = Object.create(null);
    g.customElements = {
      define: function(name, ctor) {
        var key = String(name || "").toLowerCase();
        __ceReg[key] = ctor;
        try {
          if (g.document && typeof g.document.getElementsByTagName === "function") {
            var list = g.document.getElementsByTagName(key);
            for (var j = 0; j < list.length; j++) {
              if (typeof g.__featherUpgradeCE === "function") {
                g.__featherUpgradeCE(list[j], key);
              }
            }
          }
        } catch (err) {
          try { if (g.console && g.console.warn) g.console.warn("[ce define] " + key + ": " + err); } catch (_) {}
        }
        var w = __ceWait[key];
        if (w) { delete __ceWait[key]; for (var i = 0; i < w.length; i++) w[i](ctor); }
      },
      get: function(name) { return __ceReg[String(name || "").toLowerCase()]; },
      whenDefined: function(name) {
        var key = String(name || "").toLowerCase();
        if (__ceReg[key]) return Promise.resolve(__ceReg[key]);
        return new Promise(function(res) { (__ceWait[key] || (__ceWait[key] = [])).push(res); });
      },
      upgrade: function(root) {
        if (!root || typeof g.__featherUpgradeCE !== "function") return;
        try {
          if (root.tagName && String(root.tagName).indexOf("-") !== -1) {
            g.__featherUpgradeCE(root, root.tagName);
          }
          if (typeof root.getElementsByTagName === "function") {
            var all = root.getElementsByTagName("*");
            for (var i = 0; i < all.length; i++) {
              var node = all[i];
              if (node && node.tagName && String(node.tagName).indexOf("-") !== -1) {
                g.__featherUpgradeCE(node, node.tagName);
              }
            }
          }
        } catch (err) {
          try { if (g.console && g.console.warn) g.console.warn("[ce upgrade]: " + err); } catch (_) {}
        }
      },
      getName: function(ctor) {
        for (var k in __ceReg) { if (__ceReg[k] === ctor) return k; }
        return null;
      }
    };
  }
  if (!g.ReadableStream) {
    g.ReadableStream = function ReadableStream() {
      this.locked = false;
      this.getReader = function() {
        return {
          read: function() { return Promise.resolve({ done: true, value: undefined }); },
          cancel: function() { return Promise.resolve(); },
          releaseLock: function() {},
          closed: Promise.resolve()
        };
      };
      this.pipeThrough = function(t) { return (t && t.readable) ? t.readable : this; };
      this.pipeTo = function() { return Promise.resolve(); };
      this.tee = function() { return [this, this]; };
      this.cancel = function() { return Promise.resolve(); };
    };
  }
  if (!g.WritableStream) {
    g.WritableStream = function WritableStream() {
      this.locked = false;
      this.getWriter = function() {
        return {
          write: function() { return Promise.resolve(); },
          close: function() { return Promise.resolve(); },
          abort: function() { return Promise.resolve(); },
          releaseLock: function() {},
          closed: Promise.resolve(),
          ready: Promise.resolve()
        };
      };
      this.close = function() { return Promise.resolve(); };
      this.abort = function() { return Promise.resolve(); };
    };
  }
  if (!g.TransformStream) {
    g.TransformStream = function TransformStream() {
      this.readable = new g.ReadableStream();
      this.writable = new g.WritableStream();
    };
  }
  if (!g.TextEncoderStream) {
    g.TextEncoderStream = function TextEncoderStream() {
      this.encoding = "utf-8";
      this.readable = new g.ReadableStream();
      this.writable = new g.WritableStream();
    };
  }
  if (!g.TextDecoderStream) {
    g.TextDecoderStream = function TextDecoderStream() {
      this.encoding = "utf-8";
      this.readable = new g.ReadableStream();
      this.writable = new g.WritableStream();
    };
  }
  if (!g.DOMParser) {
    g.DOMParser = function DOMParser() {
      this.parseFromString = function() { return g.document; };
    };
  }
  if (!g.visualViewport) {
    g.visualViewport = {
      width: g.innerWidth || 393,
      height: g.innerHeight || 852,
      offsetLeft: 0,
      offsetTop: 0,
      pageLeft: 0,
      pageTop: 0,
      scale: 1,
      addEventListener: function() {},
      removeEventListener: function() {},
      dispatchEvent: function() { return true; }
    };
  }
  if (!g.screen) {
    g.screen = {
      width: g.innerWidth || 393,
      height: g.innerHeight || 852,
      availWidth: g.innerWidth || 393,
      availHeight: g.innerHeight || 852,
      colorDepth: 24,
      pixelDepth: 24,
      orientation: {
        type: "portrait-primary",
        angle: 0,
        lock: function() { return Promise.resolve(); },
        unlock: function() {},
        addEventListener: function() {},
        removeEventListener: function() {},
        dispatchEvent: function() { return true; }
      },
      addEventListener: function() {},
      removeEventListener: function() {},
      dispatchEvent: function() { return true; }
    };
  }
  if (!g.navigation) {
    g.navigation = {
      currentEntry: {
        url: String((g.location && g.location.href) || ""),
        key: "0",
        id: "0",
        index: 0,
        sameDocument: true,
        getState: function() { return undefined; }
      },
      entries: function() { return [g.navigation.currentEntry]; },
      canGoBack: false,
      canGoForward: false,
      addEventListener: function() {},
      removeEventListener: function() {},
      dispatchEvent: function() { return true; }
    };
  }
  if (g.document) {
    try {
      if (!g.document.fonts) {
        g.document.fonts = {
          ready: Promise.resolve(),
          status: "loaded",
          load: function() { return Promise.resolve([]); },
          check: function() { return true; },
          add: function() {},
          delete: function() { return false; },
          clear: function() {},
          forEach: function() {},
          addEventListener: function() {},
          removeEventListener: function() {}
        };
      }
      if (!g.document.styleSheets) g.document.styleSheets = [];
      if (!g.document.adoptedStyleSheets) g.document.adoptedStyleSheets = [];
      if (g.document.currentScript === undefined) g.document.currentScript = null;
      if (!g.document.createRange) {
        g.document.createRange = function() {
          return {
            setStart: function() {}, setEnd: function() {},
            setStartBefore: function() {}, setStartAfter: function() {},
            setEndBefore: function() {}, setEndAfter: function() {},
            selectNode: function() {}, selectNodeContents: function() {},
            collapse: function() {}, deleteContents: function() {},
            cloneRange: function() { return g.document.createRange(); },
            getBoundingClientRect: function() { return { top: 0, left: 0, right: 0, bottom: 0, width: 0, height: 0, x: 0, y: 0 }; },
            getClientRects: function() { return []; },
            createContextualFragment: function(html) {
              var d = g.document.createElement("div");
              try { d.innerHTML = html; } catch (_) {}
              return d;
            }
          };
        };
      }
      if (!g.__featherUpgradeCE) {
        g.__featherUpgradeCE = function(el, tag) {
          if (!el) return el;
          var name = String(tag || el.tagName || "").toLowerCase();
          if (el.__featherCEUpgraded) {
            if (el.isConnected && !el.__featherCEConnected && typeof el.connectedCallback === "function") {
              el.__featherCEConnected = true;
              try {
                el.connectedCallback();
              } catch (err) {
                try { if (g.console && g.console.warn) g.console.warn("[ce connectedCallback] " + name + ": " + err); } catch (_) {}
              }
            }
            return el;
          }
          var ctor = g.customElements && typeof g.customElements.get === "function"
            ? g.customElements.get(name)
            : null;
          if (typeof ctor !== "function") return el;
          el.__featherCEUpgraded = true;
          el.__featherCETag = name;
          if (!g.__featherCEInstances) g.__featherCEInstances = Object.create(null);
          if (el.__nodeId !== undefined) {
            g.__featherCEInstances[String(el.__nodeId)] = el;
          }
          if (ctor.prototype && typeof Object.setPrototypeOf === "function") {
            try { Object.setPrototypeOf(el, ctor.prototype); } catch (_) {}
          }
          var prevCE = g.__featherCurrentCE;
          g.__featherCurrentCE = el;
          try {
            var inst = new ctor();
            if (inst && typeof inst === "object") {
              if (inst !== el) {
                var keys = Object.getOwnPropertyNames(inst);
                for (var i = 0; i < keys.length; i++) {
                  var k = keys[i];
                  try { el[k] = inst[k]; } catch (_) {}
                }
              }
            }
          } catch (err) {
            try { if (g.console && g.console.warn) g.console.warn("[ce ctor] " + name + ": " + err); } catch (_) {}
          } finally {
            g.__featherCurrentCE = prevCE;
          }
          if (el.isConnected && !el.__featherCEConnected && typeof el.connectedCallback === "function") {
            el.__featherCEConnected = true;
            try {
              el.connectedCallback();
            } catch (err) {
              try { if (g.console && g.console.warn) g.console.warn("[ce connectedCallback] " + name + ": " + err); } catch (_) {}
            }
          }
          return el;
        };
      }
      if (!g.__featherNotifyCEConnected) {
        g.__featherNotifyCEConnected = function(el) {
          if (!el || !el.isConnected || typeof g.__featherUpgradeCE !== "function") return;
          try {
            if (el.tagName && String(el.tagName).indexOf("-") !== -1) {
              g.__featherUpgradeCE(el, el.tagName);
            }
            if (typeof el.getElementsByTagName === "function") {
              var list = el.getElementsByTagName("*");
              for (var i = 0; i < list.length; i++) {
                var node = list[i];
                if (node && node.tagName && String(node.tagName).indexOf("-") !== -1) {
                  g.__featherUpgradeCE(node, node.tagName);
                }
              }
            }
          } catch (err) {
            try { if (g.console && g.console.warn) g.console.warn("[ce connect]: " + err); } catch (_) {}
          }
        };
      }
      if (!g.document.location) {
        try {
          Object.defineProperty(g.document, "location", {
            get: function() { return g.location; },
            set: function(v) { if (g.location) g.location.href = String(v); },
            configurable: true
          });
        } catch (_) {}
      }
      if (!g.document.implementation) {
        g.document.implementation = {
          hasFeature: function() { return true; },
          createDocumentType: function(name, pubId, sysId) {
            return { nodeType: 10, nodeName: String(name || ""), name: String(name || ""), publicId: String(pubId || ""), systemId: String(sysId || "") };
          },
          createHTMLDocument: function(title) {
            var doc = Object.create(g.document);
            try {
              var html = g.document.createElement("html");
              var head = g.document.createElement("head");
              var body = g.document.createElement("body");
              if (title !== undefined) {
                var t = g.document.createElement("title");
                t.textContent = String(title);
                head.appendChild(t);
              }
              html.appendChild(head);
              html.appendChild(body);
              Object.defineProperty(doc, "documentElement", { value: html, configurable: true });
              Object.defineProperty(doc, "head", { value: head, configurable: true });
              Object.defineProperty(doc, "body", { value: body, configurable: true });
              Object.defineProperty(doc, "title", { value: title === undefined ? "" : String(title), writable: true, configurable: true });
            } catch (_) {}
            return doc;
          },
          createDocument: function() { return g.document.implementation.createHTMLDocument(""); }
        };
      }
      if (!g.document.createTreeWalker) {
        g.document.createTreeWalker = function(root) {
          return { root: root, currentNode: root, nextNode: function() { return null; }, previousNode: function() { return null; }, parentNode: function() { return null; }, firstChild: function() { return null; }, lastChild: function() { return null; } };
        };
      }
      if (!g.document.createNodeIterator) {
        g.document.createNodeIterator = function(root) {
          return { root: root, referenceNode: root, nextNode: function() { return null; }, previousNode: function() { return null; }, detach: function() {} };
        };
      }
      if (!g.document.importNode) {
        g.document.importNode = function(node, deep) {
          return node && typeof node.cloneNode === "function" ? node.cloneNode(!!deep) : node;
        };
      }
      if (!g.document.hasFocus) g.document.hasFocus = function() { return true; };
      if (!g.document.execCommand) g.document.execCommand = function() { return false; };
      if (!g.document.getSelection) {
        g.document.getSelection = function() {
          return {
            anchorNode: null, anchorOffset: 0, focusNode: null, focusOffset: 0,
            isCollapsed: true, rangeCount: 0, type: "None",
            toString: function() { return ""; },
            removeAllRanges: function() {},
            addRange: function() {},
            getRangeAt: function() { return null; },
            collapse: function() {},
            extend: function() {},
            selectAllChildren: function() {},
            containsNode: function() { return false; }
          };
        };
      }
      try { Object.defineProperty(g.document, "activeElement", { get: function() { return g.__featherActiveElement || g.document.body || null; }, configurable: true }); } catch (_) {}
      if (false) {
        try {
          Object.defineProperty(g.document, "activeElement", {
            get: function() { return g.__featherActiveElement || g.document.body || null; },
            configurable: true
          });
        } catch (_) {}
      }
      if (g.document.firstElementChild === undefined) {
        try {
          Object.defineProperty(g.document, "firstElementChild", {
            get: function() { return g.document.documentElement || null; },
            configurable: true
          });
        } catch (_) {}
      }
      if (g.document.baseURI === undefined) {
        try {
          Object.defineProperty(g.document, "baseURI", {
            get: function() { return String((g.location && g.location.href) || "about:blank"); },
            configurable: true
          });
        } catch (_) {}
      }
      if (g.document.domain === undefined) {
        try {
          Object.defineProperty(g.document, "domain", {
            get: function() { return String((g.location && g.location.hostname) || ""); },
            configurable: true
          });
        } catch (_) {}
      }
      if (g.document.referrer === undefined) {
        try {
          Object.defineProperty(g.document, "referrer", {
            get: function() { return ""; },
            configurable: true
          });
        } catch (_) {}
      }
      ["URL", "documentURI"].forEach(function(prop) {
        if (g.document[prop] === undefined) {
          try {
            Object.defineProperty(g.document, prop, {
              get: function() { return String((g.location && g.location.href) || "about:blank"); },
              configurable: true
            });
          } catch (_) {}
        }
      });
      ["characterSet", "charset", "inputEncoding"].forEach(function(prop) {
        if (g.document[prop] === undefined) {
          try { g.document[prop] = "UTF-8"; } catch (_) {}
        }
      });
      if (g.document.compatMode === undefined) {
        try { g.document.compatMode = "CSS1Compat"; } catch (_) {}
      }
      if (g.document.contentType === undefined) {
        try { g.document.contentType = "text/html"; } catch (_) {}
      }
      if (g.document.defaultView === undefined) {
        try {
          Object.defineProperty(g.document, "defaultView", {
            get: function() { return g; },
            configurable: true
          });
        } catch (_) {}
      }
      if (g.document.scrollingElement === undefined) {
        try {
          Object.defineProperty(g.document, "scrollingElement", {
            get: function() { return g.document.documentElement || g.document.body || null; },
            configurable: true
          });
        } catch (_) {}
      }
      if (g.document.nodeType === undefined) {
        try { g.document.nodeType = 9; } catch (_) {}
      }
      if (g.document.nodeName === undefined) {
        try { g.document.nodeName = "#document"; } catch (_) {}
      }
      if (g.document.timeline === undefined) {
        try {
          g.document.timeline = {
            get currentTime() { return g.performance && g.performance.now ? g.performance.now() : 0; }
          };
        } catch (_) {}
      }
      ["scripts", "images", "forms", "links"].forEach(function(prop) {
        if (g.document[prop] === undefined) {
          var tag = prop === "scripts" ? "script" : prop === "images" ? "img" : prop === "forms" ? "form" : "a";
          try {
            Object.defineProperty(g.document, prop, {
              get: function() { return g.document.getElementsByTagName(tag); },
              configurable: true
            });
          } catch (_) {}
        }
      });
    } catch (e) {}
  }
  if (g.Error && !g.Error.captureStackTrace) {
    g.Error.captureStackTrace = function() {};
  }
  if (!g.getSelection) {
    g.getSelection = function() {
      return g.document && g.document.getSelection ? g.document.getSelection() : { rangeCount: 0, toString: function() { return ""; }, removeAllRanges: function() {}, addRange: function() {} };
    };
  }
  if (!g.NodeFilter) {
    g.NodeFilter = {
      FILTER_ACCEPT: 1, FILTER_REJECT: 2, FILTER_SKIP: 3,
      SHOW_ALL: 0xFFFFFFFF, SHOW_ELEMENT: 1, SHOW_ATTRIBUTE: 2,
      SHOW_TEXT: 4, SHOW_COMMENT: 128, SHOW_DOCUMENT: 256,
      SHOW_DOCUMENT_FRAGMENT: 1024
    };
  }
  if (!g.scheduler) {
    g.scheduler = {
      postTask: function(cb) { return Promise.resolve().then(cb); },
      yield: function() { return Promise.resolve(); }
    };
  }
  if (typeof g.navigator === "object" && g.navigator !== null) {
    try {
      if (!g.navigator.sendBeacon) g.navigator.sendBeacon = function() { return true; };
      if (!g.navigator.clipboard) {
        g.navigator.clipboard = {
          writeText: function() { return Promise.resolve(); },
          readText: function() { return Promise.resolve(""); }
        };
      }
      if (!g.navigator.permissions) {
        g.navigator.permissions = {
          query: function() { return Promise.resolve({ state: "prompt", addEventListener: function() {}, removeEventListener: function() {} }); }
        };
      }
      if (!g.navigator.serviceWorker) {
        g.navigator.serviceWorker = {
          ready: new Promise(function() {}),
          controller: null,
          register: function() { return Promise.reject(new Error("ServiceWorker unavailable")); },
          getRegistration: function() { return Promise.resolve(undefined); },
          getRegistrations: function() { return Promise.resolve([]); },
          addEventListener: function() {},
          removeEventListener: function() {}
        };
      }
    } catch (e) {}
  }
  if (!g.scroll) g.scroll = function() {};
  if (!g.scrollTo) g.scrollTo = function() {};
  if (!g.scrollBy) g.scrollBy = function() {};
  if (!g.alert) g.alert = function() {};
  if (!g.confirm) g.confirm = function() { return false; };
  if (!g.prompt) g.prompt = function() { return null; };
  if (!g.postMessage) {
    g.postMessage = function(data, targetOrigin) {
      var origin = (g.location && g.location.origin) ? g.location.origin : "";
      if (typeof targetOrigin === "string" && targetOrigin !== "*" && targetOrigin !== "" && origin && targetOrigin !== origin) {
        return;
      }
      g.setTimeout(function() {
        var ev = {
          type: "message",
          data: data,
          origin: origin,
          source: g,
          target: g,
          currentTarget: g,
          ports: [],
          defaultPrevented: false,
          preventDefault: function() { this.defaultPrevented = true; },
          stopPropagation: function() {}
        };
        if (typeof g.onmessage === "function") {
          try { g.onmessage.call(g, ev); } catch (e) { if (g.console && g.console.error) g.console.error(String(e) + (e && e.stack ? " | " + e.stack : "")); }
        }
        if (typeof g.__featherDispatchEvent === "function") {
          g.__featherDispatchEvent("window", ev);
        }
      }, 0);
    };
  }
  if (!g.focus) g.focus = function() {};
  if (!g.blur) g.blur = function() {};
  if (!g.close) g.close = function() {};
  if (!g.open) g.open = function() { return null; };
  if (!g.print) g.print = function() {};
  if (!g.OfflineAudioContext) g.OfflineAudioContext = function OfflineAudioContext() {};
  if (g.outerWidth === undefined) g.outerWidth = g.innerWidth || 393;
  if (g.outerHeight === undefined) g.outerHeight = g.innerHeight || 852;
  if (g.screenX === undefined) g.screenX = 0;
  if (g.screenY === undefined) g.screenY = 0;
  if (g.screenLeft === undefined) g.screenLeft = 0;
  if (g.screenTop === undefined) g.screenTop = 0;
  if (g.scrollY === undefined) g.scrollY = 0;
  if (g.scrollX === undefined) g.scrollX = 0;
  if (g.pageYOffset === undefined) g.pageYOffset = 0;
  if (g.pageXOffset === undefined) g.pageXOffset = 0;
  if (g.console) {
    ["trace", "group", "groupEnd", "groupCollapsed", "time", "timeEnd", "dir", "table", "count"].forEach(function(m) {
      if (typeof g.console[m] !== "function") g.console[m] = function() {};
    });
    if (typeof g.console.assert !== "function") {
      g.console.assert = function(ok) {
        if (!ok && g.console.error) g.console.error.apply(g.console, ["Assertion failed"].concat(Array.prototype.slice.call(arguments, 1)));
      };
    }
  }
  if (typeof g.reportError !== "function") {
    g.reportError = function(err) {
      try {
        if (g.console && g.console.error) {
          var msg = (err && err.stack) ? (String(err) + " | " + String(err.stack)) : String(err);
          g.console.error("reportError: " + msg);
        }
      } catch (_) {}
    };
  }
  if (g.document) {
    try {
      if (!g.document.createComment) {
        g.document.createComment = function(data) {
          return {
            nodeType: 8, nodeName: "#comment", data: String(data || ""),
            textContent: String(data || ""), nodeValue: String(data || ""),
            parentNode: null, nextSibling: null, previousSibling: null,
            ownerDocument: g.document, remove: function() {}, cloneNode: function() { return g.document.createComment(data); }
          };
        };
      }
      if (!g.document.createEvent) {
        g.document.createEvent = function() {
          return {
            type: "", bubbles: false, cancelable: false, defaultPrevented: false,
            initEvent: function(t, b, c) { this.type = String(t || ""); this.bubbles = !!b; this.cancelable = !!c; },
            initCustomEvent: function(t, b, c, d) { this.type = String(t || ""); this.bubbles = !!b; this.cancelable = !!c; this.detail = d; },
            preventDefault: function() { this.defaultPrevented = true; },
            stopPropagation: function() {},
            stopImmediatePropagation: function() {}
          };
        };
      }
      if (!g.document.getElementsByName) {
        g.document.getElementsByName = function(name) {
          var want = String(name || "");
          var out = [];
          var all = g.document.getElementsByTagName ? g.document.getElementsByTagName("*") : [];
          for (var i = 0; i < all.length; i++) {
            if (all[i].getAttribute && all[i].getAttribute("name") === want) out.push(all[i]);
          }
          out.item = function(idx) { return (idx >= 0 && idx < out.length) ? out[idx] : null; };
          return out;
        };
      }
      if (!g.document.elementFromPoint) g.document.elementFromPoint = function() { return g.document.body || null; };
      if (!g.document.elementsFromPoint) g.document.elementsFromPoint = function() { return g.document.body ? [g.document.body] : []; };
      if (!g.document.adoptNode) g.document.adoptNode = function(n) { return n; };
      if (!g.document.open) g.document.open = function() { return g.document; };
      if (!g.document.close) g.document.close = function() {};
      if (!g.document.write) g.document.write = function() {};
      if (!g.document.writeln) g.document.writeln = function() {};
    } catch (_) {}
  }
  if (typeof g.Promise === "function" && !g.Promise.withResolvers) {
    g.Promise.withResolvers = function() {
      var resolve, reject;
      var promise = new g.Promise(function(res, rej) { resolve = res; reject = rej; });
      return { promise: promise, resolve: resolve, reject: reject };
    };
  }
  if (!g.EventTarget) {
    g.EventTarget = function EventTarget() {
      this.__feListeners = Object.create(null);
    };
    g.EventTarget.prototype.addEventListener = function(type, fn) {
      if (typeof fn !== "function") return;
      var m = this.__feListeners || (this.__feListeners = Object.create(null));
      (m[type] || (m[type] = [])).push(fn);
    };
    g.EventTarget.prototype.removeEventListener = function(type, fn) {
      var list = this.__feListeners && this.__feListeners[type];
      if (!list) return;
      var idx = list.indexOf(fn);
      if (idx >= 0) list.splice(idx, 1);
    };
    g.EventTarget.prototype.dispatchEvent = function(ev) {
      var type = ev && ev.type ? ev.type : String(ev);
      var list = this.__feListeners && this.__feListeners[type];
      if (!list) return true;
      for (var i = 0; i < list.length; i++) {
        try { list[i].call(this, ev); } catch (_) {}
      }
      return !(ev && ev.defaultPrevented);
    };
  }
  if (!g.Headers) {
    g.Headers = function Headers(init) {
      this._m = Object.create(null);
      if (init && typeof init === "object") {
        if (init._m) {
          for (var k in init._m) this._m[k.toLowerCase()] = String(init._m[k]);
        } else if (Array.isArray(init)) {
          for (var i = 0; i < init.length; i++) {
            if (init[i] && init[i].length >= 2) this._m[String(init[i][0]).toLowerCase()] = String(init[i][1]);
          }
        } else {
          for (var key in init) {
            if (Object.prototype.hasOwnProperty.call(init, key)) this._m[key.toLowerCase()] = String(init[key]);
          }
        }
      }
    };
    g.Headers.prototype.get = function(k) { var v = this._m[String(k).toLowerCase()]; return v === undefined ? null : v; };
    g.Headers.prototype.has = function(k) { return Object.prototype.hasOwnProperty.call(this._m, String(k).toLowerCase()); };
    g.Headers.prototype.set = function(k, v) { this._m[String(k).toLowerCase()] = String(v); };
    g.Headers.prototype.append = function(k, v) {
      var key = String(k).toLowerCase();
      this._m[key] = this._m[key] ? this._m[key] + ", " + String(v) : String(v);
    };
    g.Headers.prototype.delete = function(k) { delete this._m[String(k).toLowerCase()]; };
    g.Headers.prototype.forEach = function(cb, ctx) {
      for (var k in this._m) cb.call(ctx, this._m[k], k, this);
    };
    g.Headers.prototype.entries = function() {
      var out = []; for (var k in this._m) out.push([k, this._m[k]]); return out;
    };
  }
  if (!g.Blob) {
    g.Blob = function Blob(parts, opts) {
      var text = "";
      if (Array.isArray(parts)) {
        for (var i = 0; i < parts.length; i++) text += String(parts[i] == null ? "" : parts[i]);
      }
      this._text = text;
      this.size = text.length;
      this.type = (opts && opts.type) ? String(opts.type) : "";
    };
    g.Blob.prototype.text = function() { return Promise.resolve(this._text); };
    g.Blob.prototype.arrayBuffer = function() { return Promise.resolve(new Uint8Array(0).buffer); };
    g.Blob.prototype.slice = function(start, end, type) {
      return new g.Blob([this._text.slice(start, end)], { type: type || this.type });
    };
    g.Blob.prototype.stream = function() { return new g.ReadableStream(); };
  }
  if (!g.File) {
    g.File = function File(parts, name, opts) {
      g.Blob.call(this, parts, opts);
      this.name = String(name || "");
      this.lastModified = (opts && opts.lastModified) || Date.now();
    };
    g.File.prototype = Object.create(g.Blob.prototype);
    g.File.prototype.constructor = g.File;
  }
  if (!g.FileReader) {
    g.FileReader = function FileReader() {
      this.result = null;
      this.readyState = 0;
      this.onload = null;
      this.onerror = null;
    };
    g.FileReader.prototype.readAsText = function(blob) {
      this.result = blob && blob._text ? blob._text : "";
      this.readyState = 2;
      if (typeof this.onload === "function") this.onload({ target: this });
    };
    g.FileReader.prototype.readAsDataURL = function() {
      this.result = "data:,";
      this.readyState = 2;
      if (typeof this.onload === "function") this.onload({ target: this });
    };
    g.FileReader.prototype.readAsArrayBuffer = function() {
      this.result = new ArrayBuffer(0);
      this.readyState = 2;
      if (typeof this.onload === "function") this.onload({ target: this });
    };
    g.FileReader.prototype.abort = function() {};
  }
  if (!g.FormData) {
    g.FormData = function FormData() { this._entries = []; };
    g.FormData.prototype.append = function(k, v) { this._entries.push([String(k), v]); };
    g.FormData.prototype.set = function(k, v) {
      var ks = String(k);
      this._entries = this._entries.filter(function(p) { return p[0] !== ks; });
      this._entries.push([ks, v]);
    };
    g.FormData.prototype.get = function(k) {
      var ks = String(k);
      for (var i = 0; i < this._entries.length; i++) if (this._entries[i][0] === ks) return this._entries[i][1];
      return null;
    };
    g.FormData.prototype.getAll = function(k) {
      var ks = String(k), out = [];
      for (var i = 0; i < this._entries.length; i++) if (this._entries[i][0] === ks) out.push(this._entries[i][1]);
      return out;
    };
    g.FormData.prototype.has = function(k) { return this.get(k) !== null; };
    g.FormData.prototype.delete = function(k) {
      var ks = String(k);
      this._entries = this._entries.filter(function(p) { return p[0] !== ks; });
    };
    g.FormData.prototype.forEach = function(cb, ctx) {
      for (var i = 0; i < this._entries.length; i++) cb.call(ctx, this._entries[i][1], this._entries[i][0], this);
    };
    g.FormData.prototype.entries = function() { return this._entries.slice(); };
  }
  if (!g.Request) {
    g.Request = function Request(input, init) {
      var opts = init || {};
      var isReq = input && typeof input === "object" && typeof input.url === "string";
      this.url = isReq ? input.url : String(input || "");
      this.method = String(opts.method || (isReq && input.method) || "GET").toUpperCase();
      this.headers = new g.Headers(opts.headers || (isReq && input.headers) || undefined);
      this.body = opts.body !== undefined ? opts.body : (isReq ? input.body : null);
      this.credentials = opts.credentials || "same-origin";
      this.mode = opts.mode || "cors";
      this.signal = opts.signal || null;
    };
    g.Request.prototype.clone = function() { return new g.Request(this); };
    g.Request.prototype.text = function() { return Promise.resolve(this.body == null ? "" : String(this.body)); };
    g.Request.prototype.json = function() { return this.text().then(function(t) { return JSON.parse(t || "null"); }); };
  }
  if (!g.BroadcastChannel) {
    g.BroadcastChannel = function BroadcastChannel(name) {
      this.name = String(name || "");
      this.onmessage = null;
      this.postMessage = function() {};
      this.close = function() {};
      this.addEventListener = function() {};
      this.removeEventListener = function() {};
    };
  }
  if (!g.MessageChannel) {
    g.MessageChannel = function MessageChannel() {
      var mkPort = function(getPeer) {
        var listeners = [];
        var closed = false;
        var port = {
          onmessage: null,
          onmessageerror: null,
          _closed: false,
          postMessage: function(data) {
            if (closed) return;
            var peer = getPeer();
            if (!peer || peer._closed) return;
            g.setTimeout(function() {
              if (closed || peer._closed) return;
              var ev = {
                type: "message",
                data: data,
                target: peer,
                currentTarget: peer,
                ports: [],
                defaultPrevented: false,
                preventDefault: function() { this.defaultPrevented = true; },
                stopPropagation: function() {}
              };
              if (typeof peer.onmessage === "function") {
                try { peer.onmessage.call(peer, ev); } catch (e) { if (g.console && g.console.error) g.console.error(String(e) + (e && e.stack ? " | " + e.stack : "")); }
              }
              peer.__dispatch(ev);
            }, 0);
          },
          close: function() { closed = true; port._closed = true; },
          start: function() {},
          addEventListener: function(t, fn) { if (t === "message" && typeof fn === "function") listeners.push(fn); },
          removeEventListener: function(t, fn) { if (t === "message") listeners = listeners.filter(function(f) { return f !== fn; }); },
          __dispatch: function(ev) {
            var list = listeners.slice();
            for (var i = 0; i < list.length; i++) {
              try { list[i].call(port, ev); } catch (e) { if (g.console && g.console.error) g.console.error(String(e) + (e && e.stack ? " | " + e.stack : "")); }
            }
          }
        };
        return port;
      };
      var p1, p2;
      p1 = mkPort(function() { return p2; });
      p2 = mkPort(function() { return p1; });
      this.port1 = p1;
      this.port2 = p2;
    };
  }
  if (!g.Worker) {
    g.Worker = function Worker() {
      this.postMessage = function() {};
      this.terminate = function() {};
      this.addEventListener = function() {};
      this.removeEventListener = function() {};
      this.onmessage = null;
      this.onerror = null;
    };
  }
  if (!g.SharedWorker) {
    g.SharedWorker = function SharedWorker() {
      this.port = { postMessage: function() {}, start: function() {}, close: function() {}, onmessage: null, addEventListener: function() {}, removeEventListener: function() {} };
    };
  }
  if (!g.Notification) {
    g.Notification = function Notification() {};
    g.Notification.permission = "denied";
    g.Notification.requestPermission = function() { return Promise.resolve("denied"); };
  }
  if (!g.crypto) {
    var __uuidSeq = 1;
    g.crypto = {
      getRandomValues: function(arr) {
        if (arr && typeof arr.length === "number") {
          for (var i = 0; i < arr.length; i++) arr[i] = Math.floor(Math.random() * 256);
        }
        return arr;
      },
      randomUUID: function() {
        var n = (__uuidSeq++).toString(16);
        return "00000000-0000-4000-8000-" + ("000000000000" + n).slice(-12);
      },
      subtle: {
        digest: function() { return Promise.resolve(new ArrayBuffer(32)); }
      }
    };
  }
  if (!g.Response) {
    g.Response = function Response(body, init) {
      var opts = init || {};
      this.body = body === undefined ? null : body;
      this.status = opts.status !== undefined ? opts.status : 200;
      this.statusText = opts.statusText !== undefined ? String(opts.statusText) : "";
      this.ok = this.status >= 200 && this.status < 300;
      this.headers = new g.Headers(opts.headers);
      this.url = opts.url ? String(opts.url) : "";
      this.redirected = false;
      this.type = "basic";
      this.bodyUsed = false;
    };
    g.Response.prototype.text = function() {
      this.bodyUsed = true;
      if (this.body == null) return Promise.resolve("");
      if (this.body && typeof this.body.text === "function") return this.body.text();
      return Promise.resolve(String(this.body));
    };
    g.Response.prototype.json = function() {
      return this.text().then(function(t) { return JSON.parse(t || "null"); });
    };
    g.Response.prototype.blob = function() {
      return this.text().then(function(t) { return new g.Blob([t]); });
    };
    g.Response.prototype.arrayBuffer = function() { return Promise.resolve(new ArrayBuffer(0)); };
    g.Response.prototype.clone = function() {
      return new g.Response(this.body, { status: this.status, statusText: this.statusText, headers: this.headers, url: this.url });
    };
    g.Response.json = function(data, init) {
      var opts = init || {};
      var h = new g.Headers(opts.headers);
      if (!h.has("content-type")) h.set("content-type", "application/json");
      return new g.Response(JSON.stringify(data), { status: opts.status, statusText: opts.statusText, headers: h });
    };
    g.Response.error = function() { return new g.Response(null, { status: 0 }); };
    g.Response.redirect = function(url, status) { return new g.Response(null, { status: status || 302, headers: { location: String(url) } }); };
  }
  if (!g.PerformanceObserver) {
    g.PerformanceObserver = function PerformanceObserver() {
      this.observe = function() {};
      this.disconnect = function() {};
      this.takeRecords = function() { return []; };
    };
    g.PerformanceObserver.supportedEntryTypes = [];
  }
  if (!g.DOMRectReadOnly) {
    g.DOMRectReadOnly = function DOMRectReadOnly(x, y, w, h) {
      this.x = x || 0; this.y = y || 0; this.width = w || 0; this.height = h || 0;
      this.top = this.y; this.left = this.x;
      this.right = this.x + this.width; this.bottom = this.y + this.height;
    };
    g.DOMRectReadOnly.prototype.toJSON = function() {
      return { x: this.x, y: this.y, width: this.width, height: this.height, top: this.top, left: this.left, right: this.right, bottom: this.bottom };
    };
  }
  if (!g.DOMRect) g.DOMRect = g.DOMRectReadOnly;
  if (!g.CSS) {
    g.CSS = {
      supports: function() { return false; },
      escape: function(s) { return String(s).replace(/([^\w-])/g, "\\$1"); }
    };
  }
  if (!g.CSSStyleSheet) {
    g.CSSStyleSheet = function CSSStyleSheet() {
      this.cssRules = [];
      this.insertRule = function(r, i) { this.cssRules.splice(i || 0, 0, { cssText: r }); return i || 0; };
      this.deleteRule = function(i) { this.cssRules.splice(i, 1); };
      this.replace = function() { return Promise.resolve(this); };
      this.replaceSync = function() {};
    };
  }
  if (!g.WebSocket) {
    g.WebSocket = function WebSocket(url) {
      this.url = String(url || "");
      this.readyState = 3;
      this.send = function() {};
      this.close = function() {};
      this.addEventListener = function() {};
      this.removeEventListener = function() {};
    };
    g.WebSocket.CONNECTING = 0; g.WebSocket.OPEN = 1; g.WebSocket.CLOSING = 2; g.WebSocket.CLOSED = 3;
  }
  if (!g.EventSource) {
    g.EventSource = function EventSource(url) {
      this.url = String(url || "");
      this.readyState = 2;
      this.close = function() {};
      this.addEventListener = function() {};
      this.removeEventListener = function() {};
    };
  }
  if (!g.CompressionStream) {
    g.CompressionStream = function CompressionStream() { this.readable = new g.ReadableStream(); this.writable = new g.WritableStream(); };
  }
  if (!g.DecompressionStream) {
    g.DecompressionStream = function DecompressionStream() { this.readable = new g.ReadableStream(); this.writable = new g.WritableStream(); };
  }
  if (!g.Intl) {
    var _supportedLocales = function(locales) {
      if (locales === undefined || locales === null) return [];
      return Array.isArray(locales) ? locales.map(String) : [String(locales)];
    };
    g.Intl = {
      getCanonicalLocales: _supportedLocales,
      ListFormat: function() { this.format = function(items) { return Array.isArray(items) ? items.join(", ") : ""; }; },
      NumberFormat: function() { this.format = function(n) { return String(n); }; this.formatToParts = function(n) { return [{ type: "integer", value: String(n) }]; }; this.resolvedOptions = function() { return { locale: "en-US" }; }; },
      DateTimeFormat: function() { this.format = function(d) { return String(d || ""); }; this.formatToParts = function(d) { return [{ type: "literal", value: String(d || "") }]; }; this.resolvedOptions = function() { return { locale: "en-US", timeZone: "UTC" }; }; },
      RelativeTimeFormat: function() { this.format = function(v, u) { return v + " " + u; }; this.resolvedOptions = function() { return { locale: "en-US" }; }; },
      PluralRules: function() { this.select = function(n) { return n === 1 ? "one" : "other"; }; this.resolvedOptions = function() { return { locale: "en-US" }; }; },
      Collator: function() { this.compare = function(a, b) { return a < b ? -1 : a > b ? 1 : 0; }; this.resolvedOptions = function() { return { locale: "en-US" }; }; },
      Segmenter: function() { this.segment = function(s) { return Array.from(String(s || "")).map(function(ch, i) { return { segment: ch, index: i, input: String(s || "") }; }); }; this.resolvedOptions = function() { return { locale: "en-US" }; }; },
      DisplayNames: function() { this.of = function(code) { return String(code || ""); }; this.resolvedOptions = function() { return { locale: "en-US" }; }; }
    };
    ["ListFormat","NumberFormat","DateTimeFormat","RelativeTimeFormat","PluralRules","Collator","Segmenter","DisplayNames"].forEach(function(k) {
      g.Intl[k].supportedLocalesOf = _supportedLocales;
    });
  }
  ["MouseEvent","KeyboardEvent","PointerEvent","FocusEvent","InputEvent","TouchEvent","WheelEvent","PopStateEvent","HashChangeEvent","StorageEvent","SubmitEvent","ClipboardEvent","TransitionEvent","AnimationEvent"].forEach(function(n) {
    if (!g[n]) g[n] = function(type, opts) { this.type = String(type || ""); this.bubbles = !!(opts && opts.bubbles); this.cancelable = !!(opts && opts.cancelable); this.defaultPrevented = false; this.preventDefault = function() { this.defaultPrevented = true; }; this.stopPropagation = function() {}; };
  });
  ["HTMLDialogElement","HTMLLIElement","HTMLMediaElement","WebGLRenderingContext","AudioContext","webkitAudioContext","Screen"].forEach(function(n) {
    if (!g[n]) g[n] = function() {};
  });

  // Visibility/lifecycle/storage/scheduling stubs (ChatGPT/Facebook
  // hydration probes these eagerly; missing globals aborted bundles):
  // - document.readyState / visibilityState / hidden: page considers
  //   itself visible + complete (screen-off virtual displays report
  //   "hidden" in real Chrome, which defers hydration forever).
  // - navigator.onLine / hardwareConcurrency / deviceMemory / platform.
  // - local/sessionStorage: in-memory maps (bridge has no storage
  //   partition yet; hydration reads seeds without throwing).
  // - structuredClone / queueMicrotask / requestIdleCallback:
  //   scheduler primitives React 18+ probes for concurrent roots.
  if (g.document) {
    try {
      if (g.document.readyState === undefined) g.document.readyState = "complete";
      if (g.document.visibilityState === undefined) g.document.visibilityState = "visible";
      if (g.document.hidden === undefined) g.document.hidden = false;
    } catch (e) {}
  }
  if (typeof g.navigator === "object" && g.navigator !== null) {
    try {
      if (g.navigator.onLine === undefined) g.navigator.onLine = true;
      if (g.navigator.hardwareConcurrency === undefined) g.navigator.hardwareConcurrency = 4;
      if (g.navigator.deviceMemory === undefined) g.navigator.deviceMemory = 4;
      if (!g.navigator.platform) g.navigator.platform = "Linux armv8l";
    } catch (e) {}
  }
  if (typeof g.__featherStorage !== "object") {
    g.__featherStorage = { local: {}, session: {} };
    var mkStorage = function(store) {
      var api = {
        get length() { return Object.keys(store).length; },
        key: function(i) { var ks = Object.keys(store); return (i >= 0 && i < ks.length) ? ks[i] : null; },
        getItem: function(k) { var v = store[String(k)]; return v === undefined ? null : v; },
        setItem: function(k, v) { store[String(k)] = String(v); },
        removeItem: function(k) { delete store[String(k)]; },
        clear: function() { for (var k2 in store) delete store[k2]; }
      };
      return api;
    };
    try {
      if (!g.localStorage) g.localStorage = mkStorage(g.__featherStorage.local);
      if (!g.sessionStorage) g.sessionStorage = mkStorage(g.__featherStorage.session);
    } catch (e) {}
  }
  if (typeof g.structuredClone !== "function") {
    g.structuredClone = function(v) {
      if (v === null || typeof v !== "object") return v;
      return JSON.parse(JSON.stringify(v));
    };
  }
  if (typeof g.queueMicrotask !== "function") {
    g.queueMicrotask = function(fn) {
      if (typeof fn === "function") Promise.resolve().then(fn);
    };
  }
  if (typeof g.requestIdleCallback !== "function") {
    g.requestIdleCallback = function(fn) {
      return g.setTimeout(function() {
        if (typeof fn === "function") fn({ didTimeout: false, timeRemaining: function() { return 50; } });
      }, 0);
    };
    g.cancelIdleCallback = function(id) { g.clearTimeout(id); };
  }
  if (typeof g.matchMedia !== "function") {
    g.matchMedia = function(q) {
      var query = String(q || "");
      var m = false;
      try {
        if (typeof g.__featherMediaMatches === "function") {
          // Native MQ evaluator (feather-css): units, ranges,
          // hover/pointer touch semantics, color-scheme — beats the
          // old parseInt shim (48rem read as 48px).
          m = !!g.__featherMediaMatches(query);
        } else {
          var w = g.innerWidth || 390;
          var dark = false;
          var mm = query.toLowerCase();
          if (mm.indexOf("prefers-color-scheme") >= 0) {
            m = mm.indexOf("dark") >= 0 ? dark : !dark;
          } else if (mm.indexOf("min-width") >= 0) {
            var mw = parseInt(mm.replace(/[^0-9]/g, ""), 10) || 0;
            m = w >= mw;
          } else if (mm.indexOf("max-width") >= 0) {
            var xw = parseInt(mm.replace(/[^0-9]/g, ""), 10) || 0;
            m = w <= xw;
          } else {
            m = false;
          }
        }
      } catch (e) { m = false; }
      return {
        media: query,
        matches: m,
        onchange: null,
        addListener: function() {},
        removeListener: function() {},
        addEventListener: function() {},
        removeEventListener: function() {},
        dispatchEvent: function() { return true; }
      };
    };
  }
  // Intersection/Resize/Mutation observers: inert stubs (entries
  // never fire; observe/unobserve/disconnect are no-ops). React
  // hydration and lazy-mount code paths construct these eagerly and
  // threw ReferenceError without them, aborting the whole bundle.
  if (typeof g.IntersectionObserver !== "function") {
    g.IntersectionObserver = function(cb, opts) {
      this._cb = cb; this._opts = opts || {};
      this.root = null; this.rootMargin = "0px"; this.thresholds = [0];
    };
    g.IntersectionObserver.prototype.observe = function(target) {
      var self = this;
      if (typeof self._cb !== "function") return;
      g.setTimeout(function() {
        try {
          var entry = {
            target: target,
            isIntersecting: true,
            intersectionRatio: 1,
            boundingClientRect: { x: 0, y: 0, width: 0, height: 0, top: 0, left: 0, right: 0, bottom: 0 },
            intersectionRect: { x: 0, y: 0, width: 0, height: 0, top: 0, left: 0, right: 0, bottom: 0 },
            rootBounds: null,
            time: 0
          };
          self._cb.call(self, [entry], self);
        } catch (e) {}
      }, 0);
    };
    g.IntersectionObserver.prototype.unobserve = function() {};
    g.IntersectionObserver.prototype.disconnect = function() {};
    g.IntersectionObserver.prototype.takeRecords = function() { return []; };
  }
  if (typeof g.ResizeObserver !== "function") {
    g.ResizeObserver = function(cb) { this._cb = cb; };
    g.ResizeObserver.prototype.observe = function(target) {
      var self = this;
      if (typeof self._cb !== "function") return;
      g.setTimeout(function() {
        try {
          self._cb.call(self, [{
            target: target,
            contentRect: { x: 0, y: 0, width: 0, height: 0, top: 0, left: 0, right: 0, bottom: 0 },
            borderBoxSize: [{ blockSize: 0, inlineSize: 0 }],
            contentBoxSize: [{ blockSize: 0, inlineSize: 0 }]
          }], self);
        } catch (e) {}
      }, 0);
    };
    g.ResizeObserver.prototype.unobserve = function() {};
    g.ResizeObserver.prototype.disconnect = function() {};
  }
  if (typeof g.MutationObserver !== "function") {
    g.MutationObserver = function(cb) { this._cb = cb; };
    g.MutationObserver.prototype.observe = function(target) {
      var self = this;
      if (typeof self._cb !== "function") return;
      g.setTimeout(function() {
        try {
          self._cb.call(self, [{
            type: "childList",
            target: target,
            addedNodes: [],
            removedNodes: [],
            previousSibling: null,
            nextSibling: null,
            attributeName: null,
            oldValue: null
          }], self);
        } catch (e) {}
      }, 0);
    };
    g.MutationObserver.prototype.disconnect = function() {};
    g.MutationObserver.prototype.takeRecords = function() { return []; };
  }
  if (typeof g.getComputedStyle !== "function") {
    g.getComputedStyle = function(el) {
      var cs = { getPropertyValue: function() { return ""; } };
      var snap = function(n) {
        try {
          if (typeof g.__featherComputedStyle === "function") {
            var v = g.__featherComputedStyle(el, n);
            if (v) return v;
          }
        } catch (e) {}
        return "";
      };
      try {
        if (el && el.style) {
          cs.display = snap("display") || el.style.display || "";
          cs.visibility = snap("visibility") || el.style.visibility || "";
          cs.opacity = snap("opacity") || el.style.opacity || "";
          cs.color = snap("color");
          cs.backgroundColor = snap("background-color");
          cs.getPropertyValue = function(n) {
            var v = snap(n);
            if (v) return v;
            var iv = el.style.getPropertyValue ? el.style.getPropertyValue(n) : "";
            return iv || "";
          };
        }
      } catch (e) {}
      return cs;
    };
  }
  if (!g.location) {
    g.location = {
      href: "about:blank",
      origin: "null",
      protocol: "about:",
      host: "",
      hostname: "",
      pathname: "blank",
      search: "",
      hash: "",
      assign: function(u) { this.href = String(u); },
      replace: function(u) { this.href = String(u); },
      reload: function() {},
      toString: function() { return this.href; }
    };
  } else {
    if (!g.location.assign) g.location.assign = function(u) { this.href = String(u); };
    if (!g.location.replace) g.location.replace = function(u) { this.href = String(u); };
    if (!g.location.reload) g.location.reload = function() {};
  }
  if (!g.navigator) {
    g.navigator = {
      userAgent: "Mozilla/5.0 (Linux; Android 14; Mobile) Feather/0.2",
      language: "en-US",
      languages: ["en-US", "en"],
      onLine: true,
      platform: "Linux"
    };
  }
  if (g.innerWidth === undefined) g.innerWidth = 390;
  if (g.innerHeight === undefined) g.innerHeight = 844;
  if (g.devicePixelRatio === undefined) g.devicePixelRatio = 1;

  var B64 = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/=";
  if (typeof g.btoa !== "function") {
    g.btoa = function(input) {
      var str = String(input), out = "";
      for (var i = 0; i < str.length; i += 3) {
        var c1 = str.charCodeAt(i) & 0xff;
        var c2 = i + 1 < str.length ? str.charCodeAt(i + 1) & 0xff : NaN;
        var c3 = i + 2 < str.length ? str.charCodeAt(i + 2) & 0xff : NaN;
        out += B64.charAt(c1 >> 2);
        out += B64.charAt(((c1 & 3) << 4) | (isNaN(c2) ? 0 : c2 >> 4));
        out += isNaN(c2) ? "=" : B64.charAt(((c2 & 15) << 2) | (isNaN(c3) ? 0 : c3 >> 6));
        out += isNaN(c3) ? "=" : B64.charAt(c3 & 63);
      }
      return out;
    };
  }
  if (typeof g.atob !== "function") {
    g.atob = function(input) {
      var str = String(input).replace(/[\t\n\f\r ]+/g, "").replace(/=+$/, "");
      var out = "", buf = 0, bits = 0;
      for (var i = 0; i < str.length; i++) {
        var idx = B64.indexOf(str.charAt(i));
        if (idx < 0 || idx === 64) continue;
        buf = (buf << 6) | idx;
        bits += 6;
        if (bits >= 8) {
          bits -= 8;
          out += String.fromCharCode((buf >> bits) & 0xff);
        }
      }
      return out;
    };
  }
  if (typeof g.Event !== "function") {
    g.Event = function(type, opts) {
      this.type = String(type || "");
      this.bubbles = !!(opts && opts.bubbles);
      this.cancelable = !!(opts && opts.cancelable);
      this.defaultPrevented = false;
      this.target = null;
      this.preventDefault = function() { if (this.cancelable) this.defaultPrevented = true; };
      this.stopPropagation = function() {};
      this.stopImmediatePropagation = function() {};
    };
  }
  if (typeof g.CustomEvent !== "function") {
    g.CustomEvent = function(type, opts) {
      g.Event.call(this, type, opts);
      this.detail = opts ? opts.detail : null;
    };
  }
  if (typeof g.AbortSignal !== "function") {
    g.AbortSignal = function() {
      this.aborted = false;
      this.reason = undefined;
      this._ls = [];
    };
    g.AbortSignal.prototype.addEventListener = function(t, f) {
      if (t === "abort" && typeof f === "function") this._ls.push(f);
    };
    g.AbortSignal.prototype.removeEventListener = function(t, f) {
      this._ls = this._ls.filter(function(x) { return x !== f; });
    };
    g.AbortSignal.prototype.throwIfAborted = function() {
      if (this.aborted) throw this.reason || new Error("Aborted");
    };
    g.AbortSignal.abort = function(reason) {
      var s = new g.AbortSignal();
      s.aborted = true;
      s.reason = reason !== undefined ? reason : new Error("Aborted");
      return s;
    };
    g.AbortSignal.timeout = function(ms) {
      var c = new g.AbortController();
      g.setTimeout(function() { c.abort(new Error("TimeoutError")); }, ms || 0);
      return c.signal;
    };
    g.AbortSignal.any = function(signals) {
      var c = new g.AbortController();
      var list = Array.prototype.slice.call(signals || []);
      for (var i = 0; i < list.length; i++) {
        var sig = list[i];
        if (!sig) continue;
        if (sig.aborted) { c.abort(sig.reason); break; }
        if (typeof sig.addEventListener === "function") {
          (function(s) { s.addEventListener("abort", function() { c.abort(s.reason); }); })(sig);
        }
      }
      return c.signal;
    };
  }
  if (typeof g.AbortController !== "function") {
    g.AbortController = function() {
      var sig = { aborted: false, reason: undefined, _ls: [], addEventListener: function(t, f) { if (t === "abort" && typeof f === "function") this._ls.push(f); }, removeEventListener: function(t, f) { this._ls = this._ls.filter(function(x) { return x !== f; }); } };
      this.signal = sig;
      this.abort = function(r) { if (sig.aborted) return; sig.aborted = true; sig.reason = r; for (var i = 0; i < sig._ls.length; i++) { try { sig._ls[i]({ type: "abort" }); } catch (e) {} } };
    };
  }
  if (typeof g.URLSearchParams !== "function") {
    g.URLSearchParams = function(init) {
      this._p = [];
      this._sync = null;
      if (typeof init === "string") {
        var s = init.charAt(0) === "?" ? init.slice(1) : init;
        if (s) {
          var parts = s.split("&");
          for (var i = 0; i < parts.length; i++) {
            var eq = parts[i].indexOf("=");
            var k = eq >= 0 ? parts[i].slice(0, eq) : parts[i];
            var v = eq >= 0 ? parts[i].slice(eq + 1) : "";
            this._p.push([decodeURIComponent(k.replace(/\+/g, " ")), decodeURIComponent(v.replace(/\+/g, " "))]);
          }
        }
      } else if (Array.isArray(init)) {
        for (var j = 0; j < init.length; j++) {
          var pair = init[j];
          if (pair && pair.length >= 2) this._p.push([String(pair[0]), String(pair[1])]);
        }
      } else if (init && typeof init === "object") {
        if (typeof init.forEach === "function" && init !== this) {
          var self = this;
          init.forEach(function(v, k) { self._p.push([String(k), String(v)]); });
        } else {
          for (var key in init) { if (Object.prototype.hasOwnProperty.call(init, key)) this._p.push([key, String(init[key])]); }
        }
      }
    };
    g.URLSearchParams.prototype.get = function(k) { var ks = String(k); for (var i = 0; i < this._p.length; i++) if (this._p[i][0] === ks) return this._p[i][1]; return null; };
    g.URLSearchParams.prototype.getAll = function(k) { var ks = String(k), out = []; for (var i = 0; i < this._p.length; i++) if (this._p[i][0] === ks) out.push(this._p[i][1]); return out; };
    g.URLSearchParams.prototype.has = function(k, v) { var ks = String(k); for (var i = 0; i < this._p.length; i++) if (this._p[i][0] === ks && (v === undefined || this._p[i][1] === String(v))) return true; return false; };
    g.URLSearchParams.prototype.append = function(k, v) { this._p.push([String(k), String(v)]); if (this._sync) this._sync(); };
    g.URLSearchParams.prototype.set = function(k, v) {
      var ks = String(k), vs = String(v), replaced = false, out = [];
      for (var i = 0; i < this._p.length; i++) {
        if (this._p[i][0] === ks) {
          if (!replaced) { out.push([ks, vs]); replaced = true; }
        } else {
          out.push(this._p[i]);
        }
      }
      if (!replaced) out.push([ks, vs]);
      this._p = out;
      if (this._sync) this._sync();
    };
    g.URLSearchParams.prototype.delete = function(k, v) {
      var ks = String(k);
      this._p = this._p.filter(function(p) { return p[0] !== ks || (v !== undefined && p[1] !== String(v)); });
      if (this._sync) this._sync();
    };
    g.URLSearchParams.prototype.sort = function() {
      this._p.sort(function(a, b) { return a[0] < b[0] ? -1 : (a[0] > b[0] ? 1 : 0); });
      if (this._sync) this._sync();
    };
    g.URLSearchParams.prototype.forEach = function(cb, thisArg) {
      var copy = this._p.slice();
      for (var i = 0; i < copy.length; i++) cb.call(thisArg, copy[i][1], copy[i][0], this);
    };
    g.URLSearchParams.prototype.keys = function() { return this._p.map(function(p) { return p[0]; })[Symbol.iterator](); };
    g.URLSearchParams.prototype.values = function() { return this._p.map(function(p) { return p[1]; })[Symbol.iterator](); };
    g.URLSearchParams.prototype.entries = function() { return this._p.map(function(p) { return [p[0], p[1]]; })[Symbol.iterator](); };
    g.URLSearchParams.prototype[Symbol.iterator] = function() { return this.entries(); };
    Object.defineProperty(g.URLSearchParams.prototype, "size", {
      get: function() { return this._p.length; },
      configurable: true
    });
    g.URLSearchParams.prototype.toString = function() { return this._p.map(function(p) { return encodeURIComponent(p[0]) + "=" + encodeURIComponent(p[1]); }).join("&"); };
  }
  if (typeof g.URL !== "function") {
    g.URL = function(input, base) {
      if (arguments.length === 0) {
        throw new TypeError("URL constructor requires at least 1 argument");
      }
      if (typeof input === "symbol") {
        throw new TypeError("Cannot convert a Symbol value to a string");
      }
      var s = String(input).trim();
      var hasBase = base !== undefined;
      var baseStr = "";
      var baseParsed = null;
      var schemeRe = /^[A-Za-z][A-Za-z0-9+.-]*:/;
      if (hasBase) {
        if (typeof base === "symbol") {
          throw new TypeError("Cannot convert a Symbol value to a string");
        }
        baseStr = String(base).trim();
        baseParsed = new g.URL(baseStr);
      }
      if (s.indexOf("//") === 0) {
        if (!hasBase || baseStr.indexOf("://") < 0) {
          throw new TypeError("Invalid URL: " + s);
        }
        s = baseParsed.protocol + s;
      } else if (!schemeRe.test(s)) {
        if (!hasBase || baseStr.indexOf("://") < 0) {
          throw new TypeError("Invalid URL: " + s);
        }
        var bBaseOrigin = baseParsed.host ? (baseParsed.protocol + "//" + baseParsed.host) : (baseParsed.protocol + "//");
        var bNoHash = bBaseOrigin + baseParsed.pathname + baseParsed.search;
        var bNoQuery = bBaseOrigin + baseParsed.pathname;
        if (s === "") s = bNoHash;
        else if (s.charAt(0) === "#") s = bNoHash + s;
        else if (s.charAt(0) === "?") s = bNoQuery + s;
        else if (s.charAt(0) === "/") s = bBaseOrigin + s;
        else s = bNoQuery.slice(0, bNoQuery.lastIndexOf("/") + 1) + s;
      }
      var sm = /^([A-Za-z][A-Za-z0-9+.-]*):/.exec(s);
      if (!sm) {
        throw new TypeError("Invalid URL: " + s);
      }
      this.protocol = sm[1].toLowerCase() + ":";
      var afterColon = s.slice(sm[0].length);
      var hasAuthority = afterColon.indexOf("//") === 0;
      if (hasAuthority) {
        var r = afterColon.slice(2);
        var authEnd = r.length;
        for (var ai = 0; ai < r.length; ai++) {
          var ac = r.charAt(ai);
          if (ac === "/" || ac === "?" || ac === "#") {
            authEnd = ai;
            break;
          }
        }
        this.host = r.slice(0, authEnd);
        if (/[\s<>]/.test(this.host)) {
          throw new TypeError("Invalid URL host: " + this.host);
        }
        this.hostname = this.host.split(":")[0];
        this.port = this.host.indexOf(":") >= 0 ? this.host.split(":")[1] : "";
        if ((this.protocol === "http:" || this.protocol === "https:") && !this.hostname) {
          throw new TypeError("Invalid URL: " + s);
        }
        this.origin = this.host ? (this.protocol + "//" + this.host) : "null";
        var tail = r.slice(authEnd);
        if (!tail || tail.charAt(0) !== "/") tail = "/" + tail;
        var hi = tail.indexOf("#");
        this.hash = hi >= 0 ? tail.slice(hi) : "";
        var noHash = hi >= 0 ? tail.slice(0, hi) : tail;
        var qi = noHash.indexOf("?");
        this.search = qi >= 0 ? noHash.slice(qi) : "";
        var rawPath = qi >= 0 ? noHash.slice(0, qi) : noHash;
        var segs = rawPath.split("/");
        var normSegs = [];
        for (var npi = 0; npi < segs.length; npi++) {
          var seg = segs[npi];
          if (seg === "." || (seg === "" && npi === 0)) continue;
          if (seg === "..") {
            if (normSegs.length > 0 && normSegs[normSegs.length - 1] !== "") normSegs.pop();
          } else {
            normSegs.push(seg);
          }
        }
        if (rawPath.length > 1 && (rawPath.slice(-2) === "/." || rawPath.slice(-3) === "/..")) {
          normSegs.push("");
        }
        this.pathname = "/" + normSegs.join("/");
        this.href = this.protocol + "//" + this.host + this.pathname + this.search + this.hash;
      } else {
        this.host = "";
        this.hostname = "";
        this.port = "";
        this.origin = "null";
        var ohi = afterColon.indexOf("#");
        this.hash = ohi >= 0 ? afterColon.slice(ohi) : "";
        var onoHash = ohi >= 0 ? afterColon.slice(0, ohi) : afterColon;
        var oqi = onoHash.indexOf("?");
        this.search = oqi >= 0 ? onoHash.slice(oqi) : "";
        this.pathname = oqi >= 0 ? onoHash.slice(0, oqi) : onoHash;
        this.href = this.protocol + this.pathname + this.search + this.hash;
      }
      var urlSelf = this;
      this.searchParams = new g.URLSearchParams(this.search);
      this.searchParams._sync = function() {
        var q = urlSelf.searchParams.toString();
        urlSelf.search = q ? "?" + q : "";
        urlSelf.href = (hasAuthority ? (urlSelf.protocol + "//" + urlSelf.host) : urlSelf.protocol) + urlSelf.pathname + urlSelf.search + urlSelf.hash;
      };
      this.toString = function() { return this.href; };
    };
  }
  if (typeof g.URL === "function") {
    if (!g.URL.createObjectURL) g.URL.createObjectURL = function() { return "blob:feather/0"; };
    if (!g.URL.revokeObjectURL) g.URL.revokeObjectURL = function() {};
    if (typeof g.URL.parse !== "function") {
      g.URL.parse = function(input, base) {
        try {
          return base === undefined ? new g.URL(input) : new g.URL(input, base);
        } catch (_) {
          return null;
        }
      };
    }
    if (typeof g.URL.canParse !== "function") {
      g.URL.canParse = function(input, base) {
        return g.URL.parse(input, base) !== null;
      };
    }
  }
  if (typeof g.TextEncoder !== "function") {
    g.TextEncoder = function() {};
    g.TextEncoder.prototype.encode = function(str) {
      var s = String(str || ""), out = [];
      for (var i = 0; i < s.length; i++) {
        var c = s.charCodeAt(i);
        if (c < 0x80) out.push(c);
        else if (c < 0x800) { out.push(0xc0 | (c >> 6), 0x80 | (c & 0x3f)); }
        else { out.push(0xe0 | (c >> 12), 0x80 | ((c >> 6) & 0x3f), 0x80 | (c & 0x3f)); }
      }
      return new Uint8Array(out);
    };
  }
  if (typeof g.TextDecoder !== "function") {
    g.TextDecoder = function() {};
    g.TextDecoder.prototype.decode = function(bytes) {
      if (!bytes) return "";
      var out = "";
      for (var i = 0; i < bytes.length; i++) out += String.fromCharCode(bytes[i]);
      return out;
    };
  }
  if (!g.history) {
    g.history = {
      length: 1,
      state: null,
      pushState: function(state, _t, url) { this.state = state; this.length++; if (url && g.location) g.location.href = String(url); },
      replaceState: function(state, _t, url) { this.state = state; if (url && g.location) g.location.href = String(url); },
      back: function() {},
      forward: function() {},
      go: function() {}
    };
  }
  if (g.document && g.document.cookie === undefined) {
    var _ck = {};
    Object.defineProperty(g.document, "cookie", {
      get: function() { return Object.keys(_ck).map(function(k) { return k + "=" + _ck[k]; }).join("; "); },
      set: function(v) {
        var pair = String(v || "").split(";")[0];
        var eq = pair.indexOf("=");
        if (eq > 0) _ck[pair.slice(0, eq).trim()] = pair.slice(eq + 1).trim();
      },
      configurable: true
    });
  }
  var fetches = {};
  g.__featherResolveFetch = function(id, status, ct, url, body) {
    var f = fetches[id];
    if (!f) return;
    delete fetches[id];
    var resp = {
      ok: status >= 200 && status < 300,
      status: status,
      statusText: "",
      type: "basic",
      redirected: false,
      bodyUsed: false,
      url: url,
      headers: new g.Headers(ct ? { "content-type": ct } : undefined),
      clone: function() { return resp; },
      text: function() { return Promise.resolve(body); },
      json: function() { return Promise.resolve().then(function() { return JSON.parse(body); }); },
      arrayBuffer: function() { return Promise.resolve(new g.TextEncoder().encode(body).buffer); },
      blob: function() { return Promise.resolve(new g.Blob([body], { type: ct || "" })); }
    };
    f.resolve(resp);
  };
  g.__featherRejectFetch = function(id, msg) {
    var f = fetches[id];
    if (!f) return;
    delete fetches[id];
    f.reject(new Error(String(msg || "fetch failed")));
  };
  if (typeof g.fetch !== "function") {
    g.fetch = function(input, init) {
      var isReq = input && typeof input === "object" && typeof input.url === "string";
      var url = (typeof input === "string") ? input : (isReq ? String(input.url) : String(input));
      var opts = init && typeof init === "object" ? init : {};
      var method = String(opts.method || (isReq && input.method) || "GET").toUpperCase();
      var ct = "";
      var hdrList = [];
      function pushHdr(k, v) {
        var name = String(k || "").trim();
        var val = String(v === undefined || v === null ? "" : v);
        if (!name) return;
        var low = name.toLowerCase();
        if (low === "content-type") {
          ct = val;
        } else if (low !== "host" && low !== "content-length" && low !== "connection") {
          hdrList.push([name, val]);
        }
      }
      var rawHeaders = opts.headers || (isReq ? input.headers : null);
      if (rawHeaders && typeof rawHeaders === "object") {
        if (typeof rawHeaders.forEach === "function") {
          try { rawHeaders.forEach(function(v, k) { pushHdr(k, v); }); } catch (_) {}
        } else if (Array.isArray(rawHeaders)) {
          for (var hi = 0; hi < rawHeaders.length; hi++) {
            var pair = rawHeaders[hi];
            if (Array.isArray(pair) && pair.length >= 2) pushHdr(pair[0], pair[1]);
          }
        } else {
          for (var hk in rawHeaders) {
            if (Object.prototype.hasOwnProperty.call(rawHeaders, hk)) {
              pushHdr(hk, rawHeaders[hk]);
            }
          }
        }
      }
      var hdrJson = "[]";
      try { if (hdrList.length > 0) hdrJson = JSON.stringify(hdrList); } catch (_) {}
      var rawBody = opts.body !== undefined ? opts.body : (isReq ? input.body : undefined);
      var body = "";
      if (rawBody !== undefined && rawBody !== null) {
        // Binary bodies (YT gzips Innertube POSTs into Uint8Array):
        // String(Uint8Array) comma-joins byte numbers — corrupt.
        // Encode as a latin1 binary string (charCode == byte); the host
        // maps chars <= U+00FF back to raw bytes.
        try {
          if (typeof ArrayBuffer !== "undefined" && ArrayBuffer.isView && ArrayBuffer.isView(rawBody)) {
            var _bytes = new Uint8Array(rawBody.buffer, rawBody.byteOffset, rawBody.byteLength);
            var _chunks = [];
            for (var _bi = 0; _bi < _bytes.length; _bi += 8192) {
              _chunks.push(String.fromCharCode.apply(null, _bytes.subarray(_bi, Math.min(_bi + 8192, _bytes.length))));
            }
            body = _chunks.join("");
          } else if (typeof ArrayBuffer !== "undefined" && rawBody instanceof ArrayBuffer) {
            var _b2 = new Uint8Array(rawBody);
            var _c2 = [];
            for (var _bj = 0; _bj < _b2.length; _bj += 8192) {
              _c2.push(String.fromCharCode.apply(null, _b2.subarray(_bj, Math.min(_bj + 8192, _b2.length))));
            }
            body = _c2.join("");
          } else {
            body = String(rawBody);
          }
        } catch (_) {
          body = String(rawBody);
        }
      }
      return new Promise(function(resolve, reject) {
        var id = g.__featherRawFetch(url, method, ct, body, hdrJson);
        if (!id) { reject(new Error("fetch unavailable")); return; }
        fetches[id] = { resolve: resolve, reject: reject };
      });
    };
  }
})(globalThis);
"##;

/// Max queued page→host invokes before the oldest is dropped (E2).
/// Page promises for dropped invokes simply never resolve (host
/// thread never blocks on a flooding page); the same 1024 bound
/// guards the host→JS push queue.
pub const MAX_QUEUED_IPC: usize = 1024;

/// IPC wire cap in bytes (API-SPEC §4): args/results over 16 MB are
/// rejected (-32600) instead of forwarded. Enforced host-side in
/// `feather-webview`'s invoke drain; named here so the bridge and
/// host share one constant.
pub const MAX_IPC_BYTES: usize = 16 * 1024 * 1024;

/// Convert a JS value to JSON text for the IPC wire (API-SPEC §4):
/// primitives directly; objects/arrays via `JSON.stringify` (the
/// completion-value bridge `value_to_json` degrades objects to
/// `null`, which would silently corrupt IPC args). Falls back to
/// `"null"` on any stringify failure (cycles, BigInt, symbols).
fn js_value_to_json_text(value: &JsValue, ctx: &mut Context) -> String {
    if value.is_object() {
        let json_obj = ctx.global_object().get(js_string!("JSON"), ctx);
        if let Ok(json_obj) = json_obj {
            if let Some(json) = json_obj.as_object() {
                if let Ok(method) = json.get(js_string!("stringify"), ctx) {
                    if let Some(func) = method.as_object() {
                        if let Ok(out) = func.call(&json_obj, std::slice::from_ref(value), ctx) {
                            if let Some(text) = out.as_string().map(|s| s.to_std_string_escaped()) {
                                return text;
                            }
                        }
                    }
                }
            }
        }
        return "null".to_owned();
    }
    value_to_json(value, ctx)
}

/// `window.feather.invoke(method, args)` (E2, API-SPEC §3): queues
/// one page→host invoke on the bridge (JSON args via
/// `JSON.stringify`, `undefined` args → `null`) and returns a
/// Promise. The host drains invokes after the eval turn, gates
/// them (F2 policy), forwards granted ones as
/// `WebViewEvent::Ipc`, and resolves/rejects this promise via
/// `DomBridge::queue_ipc_result` / `queue_ipc_error` (delivered on
/// the next event-loop turn). A missing/invalid method queues an
/// empty-method invoke (the host rejects it with -32601; no panic,
/// no host crash — FR-B1).
fn feather_invoke(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let method = arg_string(args, 0).unwrap_or_default();
    let args_json = match args.get(1) {
        None => "null".to_owned(),
        Some(v) if v.is_undefined() => "null".to_owned(),
        Some(v) => js_value_to_json_text(v, ctx),
    };
    // Monotonic invoke ids share the bridge seq space with timer
    // ids (one counter, never repeats within a bridge lifetime), so
    // promise resolver names can never collide with timer ids.
    let id = with_bridge(|bridge| bridge.next_ipc_id()).unwrap_or(0);
    if id > 0 {
        let _ = with_bridge(|bridge| bridge.push_ipc(id, &method, &args_json));
    }
    if id == 0 {
        // No active bridge (native called outside eval): return a
        // rejected promise rather than panicking (FR-B1).
        let promise = JsPromise::reject(
            JsNativeError::typ().with_message("feather invoke without bridge"),
            ctx,
        )?;
        let _ = ctx.run_jobs();
        return Ok(promise.into());
    }
    // Create a pending promise; stash its resolve/reject functions
    // under the well-known per-id global names so the host's
    // result-delivery script (`queue_ipc_result`/`queue_ipc_error`)
    // can settle it on the next event-loop turn. JsPromise::new_pending
    // runs no executor, so the promise stays pending until the host
    // answers (or the invoke is dropped by the queue cap).
    let (promise, resolvers) = JsPromise::new_pending(ctx);
    let resolve_name = format!("__featherResolve{id}");
    let reject_name = format!("__featherReject{id}");
    let global = ctx.global_object();
    let _ = global.set(
        js_string!(resolve_name),
        JsValue::from(resolvers.resolve),
        true,
        ctx,
    );
    let _ = global.set(
        js_string!(reject_name),
        JsValue::from(resolvers.reject),
        true,
        ctx,
    );
    Ok(promise.into())
}

/// `window.feather.onInvoke(handler)` (E2, API-SPEC §3): registers
/// the page handler for host→JS pushes. Non-function args are
/// ignored (no panic); subsequent registration replaces the handler.
fn feather_on_invoke(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    if let Some(handler) = args.first() {
        if handler.is_callable() {
            let _ = ctx.global_object().set(
                js_string!("__featherOnInvoke"),
                handler.clone(),
                true,
                ctx,
            );
        }
    }
    Ok(JsValue::undefined())
}

/// Build one Storage view object. `local` selects the backing area
/// set; the object carries a hidden `__storageLocal` marker so
/// methods can tell a local view from a session view even when
/// detached (same pattern as element `__nodeId` markers).
fn storage_view(ctx: &mut boa_engine::Context, local: bool) -> boa_engine::JsObject {
    // `length` is a readonly accessor on the real Storage object
    // (not a callable). Install a real getter so `localStorage.length`
    // tracks the live area instead of a stale snapshot.
    let length_getter =
        FunctionObjectBuilder::new(ctx.realm(), NativeFunction::from_fn_ptr(storage_length))
            .name(js_string!("get length"))
            .build();
    ObjectInitializer::new(ctx)
        .property(
            js_string!("__storageLocal"),
            JsValue::from(local),
            Attribute::READONLY,
        )
        .accessor(
            js_string!("length"),
            Some(length_getter),
            None,
            Attribute::READONLY | Attribute::CONFIGURABLE,
        )
        .function(
            NativeFunction::from_fn_ptr(storage_get_item),
            js_string!("getItem"),
            1,
        )
        .function(
            NativeFunction::from_fn_ptr(storage_set_item),
            js_string!("setItem"),
            2,
        )
        .function(
            NativeFunction::from_fn_ptr(storage_remove_item),
            js_string!("removeItem"),
            1,
        )
        .function(
            NativeFunction::from_fn_ptr(storage_clear),
            js_string!("clear"),
            0,
        )
        .function(
            NativeFunction::from_fn_ptr(storage_key_fn),
            js_string!("key"),
            1,
        )
        .build()
}

/// Whether `this` is the local view (default: local).
fn storage_is_local(this: &JsValue, ctx: &mut boa_engine::Context) -> bool {
    this.as_object()
        .and_then(|o| o.get(js_string!("__storageLocal"), ctx).ok())
        .and_then(|v| v.as_boolean())
        .unwrap_or(true)
}

fn storage_get_item(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let local = storage_is_local(this, ctx);
    let key = arg_dom_string(args, 0, ctx);
    let value = with_bridge(|bridge| bridge.storage_get(local, &key)).flatten();
    Ok(match value {
        Some(v) => JsValue::from(js_string!(v)),
        None => JsValue::null(),
    })
}

fn storage_set_item(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let local = storage_is_local(this, ctx);
    let key = arg_dom_string(args, 0, ctx);
    let value = arg_dom_string(args, 1, ctx);
    let result = with_bridge(|bridge| bridge.storage_set(local, key, value));
    match result {
        Some(Ok(())) | None => Ok(JsValue::undefined()),
        Some(Err("quota exceeded")) => Err(JsNativeError::range()
            .with_message("QuotaExceededError: storage quota exceeded")
            .into()),
        Some(Err(_)) => Err(JsNativeError::range()
            .with_message("QuotaExceededError: storage quota exceeded")
            .into()),
    }
}

fn storage_remove_item(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let local = storage_is_local(this, ctx);
    let key = arg_dom_string(args, 0, ctx);
    let _ = with_bridge(|bridge| bridge.storage_remove(local, &key));
    Ok(JsValue::undefined())
}

fn storage_clear(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let local = storage_is_local(this, ctx);
    let _ = with_bridge(|bridge| bridge.storage_clear(local));
    Ok(JsValue::undefined())
}

fn storage_key_fn(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let local = storage_is_local(this, ctx);
    let index = arg_number(args, 0).map_or(0usize, |n| {
        if n.is_finite() && n > 0.0 {
            n as usize
        } else {
            0
        }
    });
    let key = with_bridge(|bridge| bridge.storage_key(local, index)).flatten();
    Ok(match key {
        Some(k) => JsValue::from(js_string!(k)),
        None => JsValue::null(),
    })
}

fn storage_length(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let local = storage_is_local(this, ctx);
    let len = with_bridge(|bridge| bridge.storage_len(local)).unwrap_or(0);
    Ok(JsValue::from(len))
}

/// Format JS args for one console call: each argument's `display()`
/// joined with a single space (pages' `console.log("a", 1)` prints
/// `a 1`). Symbols display safely (never a `to_string` error path).
/// String args print UNQUOTED: Boa's `Display` for `JsString`
/// renders with surrounding quotes (`"hello"`), which would leak
/// into host-visible text (`"hello" 42`, run 51799753249 variant);
/// unwrap strings first, mirroring `arg_dom_string`/`value_to_json`.
fn console_text(args: &[JsValue]) -> String {
    // Streamed join (lane 30): was one owned String per arg plus a
    // Vec plus a join allocation. Single buffer, same space joins,
    // same string-unquoting + Display fallback per arg.
    let mut out = String::new();
    for (i, value) in args.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        match value.as_string() {
            Some(s) => out.push_str(&s.to_std_string_escaped()),
            None => out.push_str(&value.display().to_string()),
        }
    }
    out
}

fn console_log(
    _this: &JsValue,
    args: &[JsValue],
    _ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let text = console_text(args);
    let _ = with_bridge(|bridge| bridge.push_console("log", &text));
    Ok(JsValue::undefined())
}

fn console_info(
    _this: &JsValue,
    args: &[JsValue],
    _ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let text = console_text(args);
    let _ = with_bridge(|bridge| bridge.push_console("info", &text));
    Ok(JsValue::undefined())
}

fn console_warn(
    _this: &JsValue,
    args: &[JsValue],
    _ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let text = console_text(args);
    let _ = with_bridge(|bridge| bridge.push_console("warn", &text));
    Ok(JsValue::undefined())
}

fn console_error(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let mut text = console_text(args);
    if !text.contains("\n    at ") {
        for arg in args {
            if let Some(obj) = arg.as_object() {
                if let Ok(stk) = obj.get(js_string!("stack"), ctx) {
                    if let Some(s) = stk.as_string() {
                        let s = s.to_std_string_escaped();
                        if !s.is_empty() {
                            text.push_str(" | ");
                            text.push_str(&s);
                            break;
                        }
                    }
                }
            }
        }
    }
    let _ = with_bridge(|bridge| bridge.push_console("error", &text));
    Ok(JsValue::undefined())
}

fn doc_query_selector(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(selector) = arg_string(args, 0) else {
        return Ok(JsValue::null());
    };
    match with_bridge(|bridge| bridge.with_document(|d| query_selector(d, &selector))) {
        Some(Some(id)) => element_value(ctx, id),
        _ => Ok(JsValue::null()),
    }
}

fn doc_query_selector_all(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let ids = arg_string(args, 0).and_then(|selector| {
        with_bridge(|bridge| bridge.with_document(|d| query_selector_all(d, &selector)))
    });
    let Some(ids) = ids else {
        return wrap_node_list(Vec::new(), ctx);
    };
    let mut values = Vec::with_capacity(ids.len());
    for id in ids {
        values.push(element_value(ctx, id)?);
    }
    wrap_node_list(values, ctx)
}

fn doc_get_element_by_id(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id_str) = arg_string(args, 0).filter(|s| !s.is_empty()) else {
        return Ok(JsValue::null());
    };
    let found = with_bridge(|bridge| {
        bridge.with_document(|d| {
            fn walk(d: &Document, id: NodeId, want: &str) -> Option<NodeId> {
                if d.get_attr(id, "id") == Some(want) {
                    return Some(id);
                }
                d.children_of(id).iter().find_map(|&c| walk(d, c, want))
            }
            walk(d, d.document_node(), &id_str)
        })
    });
    match found {
        Some(Some(id)) => element_value(ctx, id),
        _ => Ok(JsValue::null()),
    }
}

fn doc_get_elements_by_tag_name(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(tag) = arg_string(args, 0).filter(|s| !s.is_empty()) else {
        return wrap_node_list(Vec::new(), ctx);
    };
    let wildcard = tag == "*";
    let ids = with_bridge(|bridge| {
        bridge.with_document(|d| {
            let mut out = Vec::new();
            fn walk(d: &Document, id: NodeId, want: &str, wildcard: bool, out: &mut Vec<NodeId>) {
                let name = d.tag_name(id);
                if !name.is_empty() && (wildcard || name.eq_ignore_ascii_case(want)) {
                    out.push(id);
                }
                for &c in d.children_of(id) {
                    walk(d, c, want, wildcard, out);
                }
            }
            walk(d, d.document_node(), &tag, wildcard, &mut out);
            out
        })
    })
    .unwrap_or_default();
    let mut values = Vec::with_capacity(ids.len());
    for id in ids {
        values.push(element_value(ctx, id)?);
    }
    wrap_node_list(values, ctx)
}

fn doc_get_elements_by_class_name(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(cls) = arg_string(args, 0).filter(|s| !s.trim().is_empty()) else {
        return wrap_node_list(Vec::new(), ctx);
    };
    let want: Vec<&str> = cls.split_whitespace().collect();
    let ids = with_bridge(|bridge| {
        bridge.with_document(|d| {
            let mut out = Vec::new();
            fn walk(d: &Document, id: NodeId, want: &[&str], out: &mut Vec<NodeId>) {
                if !d.tag_name(id).is_empty() && want.iter().all(|tok| has_class(d, id, tok)) {
                    out.push(id);
                }
                for &c in d.children_of(id) {
                    walk(d, c, want, out);
                }
            }
            walk(d, d.document_node(), &want, &mut out);
            out
        })
    })
    .unwrap_or_default();
    let mut values = Vec::with_capacity(ids.len());
    for id in ids {
        values.push(element_value(ctx, id)?);
    }
    wrap_node_list(values, ctx)
}

fn doc_title_get(
    _this: &JsValue,
    _args: &[JsValue],
    _ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let title = with_bridge(|bridge| bridge.with_document(|d| d.title().unwrap_or_default()))
        .unwrap_or_default();
    Ok(JsValue::from(js_string!(title)))
}

fn doc_title_set(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let value = arg_dom_string(args, 0, ctx);
    let _ = with_bridge(|bridge| {
        bridge.with_document(|d| {
            if let Some(title_id) = d.find_first_by_tag("title") {
                d.set_text_content(title_id, &value);
            } else if let Some(head_id) = d.find_first_by_tag("head") {
                if let Ok(title_id) = d.append_element(head_id, "title", Vec::new()) {
                    d.set_text_content(title_id, &value);
                }
            } else if let Ok(title_id) = d.append_element(d.document_node(), "title", Vec::new()) {
                d.set_text_content(title_id, &value);
            }
        })
    });
    Ok(JsValue::undefined())
}

fn doc_first_tag_value(tag: &str, ctx: &mut boa_engine::Context) -> JsResult<JsValue> {
    let found = with_bridge(|bridge| bridge.with_document(|d| d.find_first_by_tag(tag)));
    match found {
        Some(Some(id)) => element_value(ctx, id),
        _ => Ok(JsValue::null()),
    }
}

fn doc_head_get(
    _this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    doc_first_tag_value("head", ctx)
}

fn doc_body_get(
    _this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    doc_first_tag_value("body", ctx)
}

fn doc_root_get(
    _this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    doc_first_tag_value("html", ctx)
}

fn doc_create_element(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(tag) = arg_string(args, 0)
        .map(|t| t.to_lowercase())
        .filter(|t| !t.is_empty())
    else {
        return Err(JsNativeError::typ()
            .with_message("createElement needs a tag")
            .into());
    };
    let tag_for_ce = tag.clone();
    let created = with_bridge(|bridge| {
        bridge.with_document(|d| {
            let res = d.append_element(d.document_node(), tag, Vec::new());
            if let Ok(id) = res {
                let _ = d.remove_child(id);
            }
            res
        })
    });
    match created {
        Some(Ok(id)) => {
            let el = element_value(ctx, id)?;
            // Per HTML spec, valid custom element names always contain `-`.
            if tag_for_ce.contains('-') {
                if let Ok(hook) = ctx
                    .global_object()
                    .get(js_string!("__featherUpgradeCE"), ctx)
                {
                    if let Some(func) = hook.as_callable() {
                        if let Ok(upgraded) = func.call(
                            &JsValue::undefined(),
                            &[el.clone(), JsValue::from(js_string!(tag_for_ce))],
                            ctx,
                        ) {
                            if upgraded.is_object() {
                                return Ok(upgraded);
                            }
                        }
                    }
                }
            }
            Ok(el)
        }
        _ => Ok(JsValue::null()),
    }
}

fn create_detached_char_node(
    ctx: &mut boa_engine::Context,
    args: &[JsValue],
    is_comment: bool,
) -> JsResult<JsValue> {
    let text = arg_string(args, 0).unwrap_or_default();
    let created = with_bridge(|bridge| {
        bridge.with_document(|d| {
            let data = if is_comment {
                NodeData::Comment(text)
            } else {
                NodeData::Text(text)
            };
            let res = d.append_child(d.document_node(), data);
            if let Ok(id) = res {
                let _ = d.remove_child(id);
            }
            res
        })
    });
    match created {
        Some(Ok(id)) => element_value(ctx, id),
        _ => Ok(JsValue::null()),
    }
}

fn doc_create_text_node(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    create_detached_char_node(ctx, args, false)
}

fn doc_create_comment(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    create_detached_char_node(ctx, args, true)
}

/// `document.createElementNS(ns, tag)` — namespace-agnostic: local
/// name maps to the same arena element (React/Closure SVG icons,
/// DOMPurify). Tag keeps its qualified form lowercased (svg roots
/// match the UA inline table via `svg`).
fn doc_create_element_ns(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let tag = arg_string(args, 1)
        .map(|t| t.to_lowercase())
        .filter(|t| !t.is_empty())
        .or_else(|| arg_string(args, 0).map(|t| t.to_lowercase()))
        .filter(|t| !t.is_empty())
        .ok_or_else(|| JsNativeError::typ().with_message("createElementNS needs a tag"))?;
    let tag = tag.rsplit(':').next().unwrap_or(tag.as_str()).to_string();
    let tag_for_ce = tag.clone();
    let created = with_bridge(|bridge| {
        bridge.with_document(|d| {
            let res = d.append_element(d.document_node(), tag, Vec::new());
            if let Ok(id) = res {
                let _ = d.remove_child(id);
            }
            res
        })
    });
    match created {
        Some(Ok(id)) => {
            let el = element_value(ctx, id)?;
            // Per HTML spec, valid custom element names always contain `-`.
            if tag_for_ce.contains('-') {
                if let Ok(hook) = ctx
                    .global_object()
                    .get(js_string!("__featherUpgradeCE"), ctx)
                {
                    if let Some(func) = hook.as_callable() {
                        if let Ok(upgraded) = func.call(
                            &JsValue::undefined(),
                            &[el.clone(), JsValue::from(js_string!(tag_for_ce))],
                            ctx,
                        ) {
                            if upgraded.is_object() {
                                return Ok(upgraded);
                            }
                        }
                    }
                }
            }
            Ok(el)
        }
        _ => Ok(JsValue::null()),
    }
}

/// `document.createDocumentFragment()` — a detached container node
/// (element wrapper with tag `#document-fragment`). Appending it to
/// the tree moves its children (appendChild handles fragments by
/// moving children in elem_append_child when the child tag matches
/// — see there; plain append also works as a transparent wrapper
/// until then).
fn doc_create_document_fragment(
    _this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let created = with_bridge(|bridge| {
        bridge.with_document(|d| {
            let res = d.append_element(d.document_node(), "#document-fragment", Vec::new());
            if let Ok(id) = res {
                let _ = d.remove_child(id);
            }
            res
        })
    });
    match created {
        Some(Ok(id)) => element_value(ctx, id),
        _ => Ok(JsValue::null()),
    }
}

fn global_raw_fetch(
    _this: &JsValue,
    args: &[JsValue],
    _ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(url) = arg_string(args, 0).filter(|s| !s.trim().is_empty()) else {
        return Ok(JsValue::from(0));
    };
    let method = arg_string(args, 1)
        .map(|s| s.trim().to_ascii_uppercase())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "GET".to_owned());
    let content_type = arg_string(args, 2)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    // Latin1 binary-string transport: chars <= U+00FF are raw bytes
    // (gzip bodies); anything above falls back to UTF-8 bytes.
    let body_str = arg_string(args, 3).unwrap_or_default();
    let body: Vec<u8> = if body_str.chars().all(|c| (c as u32) <= 0xFF) {
        body_str.chars().map(|c| c as u8).collect()
    } else {
        body_str.into_bytes()
    };
    let headers: Vec<(String, String)> = arg_string(args, 4)
        .and_then(|s| serde_json::from_str::<Vec<(String, String)>>(&s).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|(k, _)| !k.trim().is_empty())
        .take(32)
        .collect();
    let id = with_bridge(|bridge| {
        let id = bridge.next_fetch_id();
        bridge.push_fetch(FetchRequest {
            id,
            url,
            method,
            content_type,
            headers,
            body,
        });
        id
    });
    Ok(JsValue::from(id.unwrap_or(0) as f64))
}

fn global_set_timeout(
    _this: &JsValue,
    args: &[JsValue],
    _ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let source = arg_string(args, 0).unwrap_or_default();
    let delay = arg_number(args, 1).map_or(0, |n| n.max(0.0) as u64);
    let id = with_bridge(|bridge| bridge.set_timeout(source, delay));
    Ok(JsValue::from(id.unwrap_or(0)))
}

fn kebab_to_camel(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut upper_next = false;
    for ch in s.chars() {
        if ch == '-' {
            upper_next = true;
        } else if upper_next {
            for u in ch.to_uppercase() {
                out.push(u);
            }
            upper_next = false;
        } else {
            out.push(ch);
        }
    }
    out
}

macro_rules! install_reflected_str_attr {
    ($obj:expr, $ctx:expr, $js_name:literal, $attr:literal, $get_fn:ident, $set_fn:ident) => {{
        let g = FunctionObjectBuilder::new($ctx.realm(), NativeFunction::from_fn_ptr($get_fn))
            .name(js_string!(concat!("get ", $js_name)))
            .build();
        let s = FunctionObjectBuilder::new($ctx.realm(), NativeFunction::from_fn_ptr($set_fn))
            .name(js_string!(concat!("set ", $js_name)))
            .build();
        let desc = boa_engine::property::PropertyDescriptor::builder()
            .get(g)
            .set(s)
            .enumerable(true)
            .configurable(true)
            .build();
        let _ = $obj.define_property_or_throw(js_string!($js_name), desc, $ctx);
    }};
}

macro_rules! install_reflected_bool_attr {
    ($obj:expr, $ctx:expr, $attr:literal, $get_fn:ident, $set_fn:ident) => {{
        let g = FunctionObjectBuilder::new($ctx.realm(), NativeFunction::from_fn_ptr($get_fn))
            .name(js_string!(concat!("get ", $attr)))
            .build();
        let s = FunctionObjectBuilder::new($ctx.realm(), NativeFunction::from_fn_ptr($set_fn))
            .name(js_string!(concat!("set ", $attr)))
            .build();
        let desc = boa_engine::property::PropertyDescriptor::builder()
            .get(g)
            .set(s)
            .enumerable(true)
            .configurable(true)
            .build();
        let _ = $obj.define_property_or_throw(js_string!($attr), desc, $ctx);
    }};
}

macro_rules! define_reflected_str_attr {
    ($attr:literal, $get_fn:ident, $set_fn:ident) => {
        fn $get_fn(
            this: &JsValue,
            _args: &[JsValue],
            ctx: &mut boa_engine::Context,
        ) -> JsResult<JsValue> {
            let Some(id) = node_id_of(this, ctx) else {
                return Ok(JsValue::from(js_string!("")));
            };
            let v = with_bridge(|bridge| {
                bridge.with_document(|d| d.get_attr(id, $attr).unwrap_or("").to_owned())
            })
            .unwrap_or_default();
            Ok(JsValue::from(js_string!(v)))
        }
        fn $set_fn(
            this: &JsValue,
            args: &[JsValue],
            ctx: &mut boa_engine::Context,
        ) -> JsResult<JsValue> {
            let Some(id) = node_id_of(this, ctx) else {
                return Ok(JsValue::undefined());
            };
            let val = arg_dom_string(args, 0, ctx);
            let _ = with_bridge(|bridge| bridge.with_document(|d| d.set_attr(id, $attr, &val)));
            if matches!($attr, "src" | "href") {
                maybe_trigger_dynamic_resource(ctx, id, Some(this));
            }
            Ok(JsValue::undefined())
        }
    };
}

macro_rules! define_reflected_bool_attr {
    ($attr:literal, $get_fn:ident, $set_fn:ident) => {
        fn $get_fn(
            this: &JsValue,
            _args: &[JsValue],
            ctx: &mut boa_engine::Context,
        ) -> JsResult<JsValue> {
            let Some(id) = node_id_of(this, ctx) else {
                return Ok(JsValue::from(false));
            };
            let has =
                with_bridge(|bridge| bridge.with_document(|d| d.get_attr(id, $attr).is_some()))
                    .unwrap_or(false);
            Ok(JsValue::from(has))
        }
        fn $set_fn(
            this: &JsValue,
            args: &[JsValue],
            ctx: &mut boa_engine::Context,
        ) -> JsResult<JsValue> {
            let Some(id) = node_id_of(this, ctx) else {
                return Ok(JsValue::undefined());
            };
            let on = args.first().is_some_and(JsValue::to_boolean);
            let _ = with_bridge(|bridge| {
                bridge.with_document(|d| {
                    if on {
                        d.set_attr(id, $attr, "");
                    } else {
                        d.remove_attr(id, $attr);
                    }
                })
            });
            Ok(JsValue::undefined())
        }
    };
}

define_reflected_str_attr!("src", elem_src_get, elem_src_set);
define_reflected_str_attr!("href", elem_href_get, elem_href_set);
define_reflected_str_attr!("type", elem_type_get, elem_type_set);
define_reflected_str_attr!("rel", elem_rel_get, elem_rel_set);
define_reflected_str_attr!("name", elem_name_get, elem_name_set);
define_reflected_str_attr!("nonce", elem_nonce_get, elem_nonce_set);
define_reflected_str_attr!("crossorigin", elem_crossorigin_get, elem_crossorigin_set);
define_reflected_str_attr!("alt", elem_alt_get, elem_alt_set);
define_reflected_str_attr!("placeholder", elem_placeholder_get, elem_placeholder_set);
define_reflected_str_attr!("lang", elem_lang_get, elem_lang_set);
define_reflected_str_attr!("dir", elem_dir_get, elem_dir_set);
define_reflected_str_attr!("title", elem_title_get, elem_title_set);
define_reflected_str_attr!("content", elem_content_get, elem_content_set);
define_reflected_bool_attr!("hidden", elem_hidden_get, elem_hidden_set);
define_reflected_bool_attr!("disabled", elem_disabled_get, elem_disabled_set);
define_reflected_bool_attr!("checked", elem_checked_get, elem_checked_set);
define_reflected_bool_attr!("open", elem_open_get, elem_open_set);

/// URL components of an `<a>`/`<area>` element (WHATWG URL-to-element
/// reflection): parsed from the `href` attribute resolved against
/// `location.href`. YouTube's bootstrap dies without `a.pathname`
/// (`_.up(a).pathname.startsWith(...)` in its page-type detection).
/// shortcut: setters skip spec validation (invalid port/host), upgrade
/// only if a page depends on validation errors.
#[derive(Clone, Default)]
struct ParsedUrlParts {
    scheme: String,
    host: String,
    hostname: String,
    port: String,
    pathname: String,
    search: String,
    hash: String,
}

fn parse_url_parts(raw: &str, base: Option<&str>) -> Option<ParsedUrlParts> {
    let mut s = raw.trim();
    if s.is_empty() {
        s = base?;
    }
    // Scheme?
    let scheme_end = s.find(':');
    let has_scheme = scheme_end.is_some_and(|i| {
        i > 0
            && s[..i]
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
            && s[..i]
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic())
    });
    let mut scheme = String::new();
    let mut rest = s;
    if has_scheme {
        if let Some(i) = scheme_end {
            scheme = s[..i].to_ascii_lowercase();
            rest = &s[i + 1..];
        }
    } else if let Some(b) = base {
        let bp = parse_url_parts(b, None)?;
        if rest.starts_with("//") {
            scheme = bp.scheme.clone();
        } else if rest.starts_with('/') {
            return Some(ParsedUrlParts {
                pathname: split_path_query_hash(rest).0.to_owned(),
                search: split_path_query_hash(rest).1.to_owned(),
                hash: split_path_query_hash(rest).2.to_owned(),
                scheme: bp.scheme,
                host: bp.host,
                hostname: bp.hostname,
                port: bp.port,
            });
        } else if rest.starts_with('?') || rest.starts_with('#') || rest.is_empty() {
            return Some(ParsedUrlParts {
                scheme: bp.scheme,
                host: bp.host,
                hostname: bp.hostname,
                port: bp.port,
                pathname: bp.pathname,
                search: if rest.starts_with('?') {
                    split_path_query_hash(rest).1.to_owned()
                } else if rest.is_empty() {
                    // Empty href against base: inherits base path+query.
                    bp.search.clone()
                } else {
                    bp.search.clone()
                },
                hash: split_path_query_hash(rest).2.to_owned(),
            });
        } else {
            // Relative path: merge with base directory.
            let dir = match bp.pathname.rfind('/') {
                Some(idx) => &bp.pathname[..=idx],
                None => "/",
            };
            let merged = format!("{dir}{rest}");
            let (p, q, h) = split_path_query_hash(&merged);
            return Some(ParsedUrlParts {
                scheme: bp.scheme,
                host: bp.host,
                hostname: bp.hostname,
                port: bp.port,
                pathname: p.to_owned(),
                search: q.to_owned(),
                hash: h.to_owned(),
            });
        }
    } else if !has_scheme {
        return None;
    }
    let (host, hostname, port, tail) = if let Some(after) = rest.strip_prefix("//") {
        let end = after.find(['/', '?', '#']).unwrap_or(after.len());
        let authority = &after[..end];
        let hostname = match authority.rfind('@') {
            Some(at) => &authority[at + 1..],
            None => authority,
        };
        let (hostname, port) = match hostname.rfind(':') {
            Some(ci) if hostname[ci + 1..].chars().all(|c| c.is_ascii_digit()) => {
                (&hostname[..ci], &hostname[ci + 1..])
            }
            _ => (hostname, ""),
        };
        (
            authority.to_owned(),
            hostname.to_owned(),
            port.to_owned(),
            &after[end..],
        )
    } else {
        (String::new(), String::new(), String::new(), rest)
    };
    let (path, search, hash) = split_path_query_hash(tail);
    let pathname = if !host.is_empty() && path.is_empty() {
        "/".to_owned()
    } else {
        path.to_owned()
    };
    Some(ParsedUrlParts {
        scheme,
        host,
        hostname,
        port,
        pathname,
        search: search.to_owned(),
        hash: hash.to_owned(),
    })
}

fn split_path_query_hash(s: &str) -> (&str, String, String) {
    let (before_hash, hash) = match s.find('#') {
        Some(i) => (&s[..i], s[i..].to_owned()),
        None => (s, String::new()),
    };
    match before_hash.find('?') {
        Some(i) => (&before_hash[..i], before_hash[i..].to_owned(), hash),
        None => (before_hash, String::new(), hash),
    }
}

fn location_href(ctx: &mut boa_engine::Context) -> Option<String> {
    let loc = ctx.global_object().get(js_string!("location"), ctx).ok()?;
    let loc_obj = loc.as_object()?;
    let href = loc_obj.get(js_string!("href"), ctx).ok()?;
    href.as_string().map(|s| s.to_std_string_escaped())
}

fn url_parts_of(this: &JsValue, ctx: &mut boa_engine::Context) -> Option<ParsedUrlParts> {
    let id = node_id_of(this, ctx)?;
    let href = with_bridge(|bridge| {
        bridge.with_document(|d| d.get_attr(id, "href").unwrap_or("").to_owned())
    })
    .unwrap_or_default();
    let base = location_href(ctx);
    parse_url_parts(&href, base.as_deref())
}

fn set_url_part(this: &JsValue, ctx: &mut boa_engine::Context, part: &str, value: &str) {
    let Some(id) = node_id_of(this, ctx) else {
        return;
    };
    let Some(mut p) = url_parts_of(this, ctx) else {
        return;
    };
    match part {
        "protocol" => {
            p.scheme = value.trim_end_matches(':').to_ascii_lowercase();
        }
        "host" => {
            p.host = value.to_owned();
            p.hostname = value.split(':').next().unwrap_or("").to_owned();
            p.port = match value.rfind(':') {
                Some(i)
                    if value[i + 1..].chars().all(|c| c.is_ascii_digit())
                        && !value[i + 1..].is_empty() =>
                {
                    value[i + 1..].to_owned()
                }
                _ => String::new(),
            };
        }
        "hostname" => {
            p.hostname = value.to_owned();
            p.host = if p.port.is_empty() {
                value.to_owned()
            } else {
                format!("{value}:{}", p.port)
            };
        }
        "port" => {
            p.port = value.to_owned();
            p.host = if value.is_empty() {
                p.hostname.clone()
            } else {
                format!("{}:{value}", p.hostname)
            };
        }
        "pathname" => {
            p.pathname = if value.is_empty() {
                String::new()
            } else if !p.host.is_empty() && !value.starts_with('/') {
                format!("/{value}")
            } else {
                value.to_owned()
            };
        }
        "search" => {
            p.search = if value.is_empty() {
                String::new()
            } else if let Some(v) = value.strip_prefix('?') {
                format!("?{v}")
            } else {
                format!("?{value}")
            };
        }
        "hash" => {
            p.hash = if value.is_empty() {
                String::new()
            } else if let Some(v) = value.strip_prefix('#') {
                format!("#{v}")
            } else {
                format!("#{value}")
            };
        }
        _ => {}
    }
    let rebuilt = if p.host.is_empty() {
        format!("{}:{}{}{}", p.scheme, p.pathname, p.search, p.hash)
    } else {
        format!(
            "{}://{}{}{}{}",
            p.scheme, p.host, p.pathname, p.search, p.hash
        )
    };
    let _ = with_bridge(|bridge| bridge.with_document(|d| d.set_attr(id, "href", &rebuilt)));
}

macro_rules! define_url_component {
    ($prop:literal, $get_fn:ident, $set_fn:ident, $part:expr) => {
        fn $get_fn(
            this: &JsValue,
            _args: &[JsValue],
            ctx: &mut boa_engine::Context,
        ) -> JsResult<JsValue> {
            let v = url_parts_of(this, ctx).map(|p| match $part {
                "protocol" => format!("{}:", p.scheme),
                "host" => p.host,
                "hostname" => p.hostname,
                "port" => p.port,
                "pathname" => p.pathname,
                "search" => p.search,
                "hash" => p.hash,
                "origin" => {
                    if p.host.is_empty() {
                        "null".to_owned()
                    } else {
                        format!("{}://{}", p.scheme, p.host)
                    }
                }
                _ => String::new(),
            });
            Ok(JsValue::from(js_string!(v.unwrap_or_default())))
        }
        fn $set_fn(
            this: &JsValue,
            args: &[JsValue],
            ctx: &mut boa_engine::Context,
        ) -> JsResult<JsValue> {
            let val = arg_dom_string(args, 0, ctx);
            set_url_part(this, ctx, $part, &val);
            Ok(JsValue::undefined())
        }
    };
}

define_url_component!("protocol", elem_protocol_get, elem_protocol_set, "protocol");
define_url_component!("host", elem_host_get, elem_host_set, "host");
define_url_component!("hostname", elem_hostname_get, elem_hostname_set, "hostname");
define_url_component!("port", elem_port_get, elem_port_set, "port");
define_url_component!("pathname", elem_pathname_get, elem_pathname_set, "pathname");
define_url_component!("search", elem_search_get, elem_search_set, "search");
define_url_component!("hash", elem_hash_get, elem_hash_set, "hash");
define_url_component!("origin", elem_origin_get, elem_origin_set, "origin");

macro_rules! install_url_component {
    ($obj:expr, $ctx:expr, $prop:literal, $get_fn:ident, $set_fn:ident) => {{
        let g = FunctionObjectBuilder::new($ctx.realm(), NativeFunction::from_fn_ptr($get_fn))
            .name(js_string!(concat!("get ", $prop)))
            .build();
        let s = FunctionObjectBuilder::new($ctx.realm(), NativeFunction::from_fn_ptr($set_fn))
            .name(js_string!(concat!("set ", $prop)))
            .build();
        let desc = boa_engine::property::PropertyDescriptor::builder()
            .get(g)
            .set(s)
            .enumerable(true)
            .configurable(true)
            .build();
        let _ = $obj.define_property_or_throw(js_string!($prop), desc, $ctx);
    }};
}

fn elem_get_root_node(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(this.clone());
    };
    let connected = with_bridge(|bridge| {
        bridge.with_document(|d| {
            let root = d.document_node();
            let mut cur = Some(id);
            let mut steps = 0usize;
            while let Some(n) = cur {
                if n == root {
                    return true;
                }
                if steps > 1024 {
                    break;
                }
                steps += 1;
                cur = d.parent_of(n);
            }
            false
        })
    })
    .unwrap_or(false);
    if connected {
        ctx.global_object().get(js_string!("document"), ctx)
    } else {
        Ok(this.clone())
    }
}

fn elem_is_same_node(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let a = node_id_of(this, ctx);
    let b = args.first().and_then(|v| node_id_of(v, ctx));
    Ok(JsValue::from(a.is_some() && a == b))
}

fn elem_compare_doc_pos(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(a) = node_id_of(this, ctx) else {
        return Ok(JsValue::from(1_i32));
    };
    let Some(b) = args.first().and_then(|v| node_id_of(v, ctx)) else {
        return Ok(JsValue::from(1_i32));
    };
    if a == b {
        return Ok(JsValue::from(0_i32));
    }
    let pos = with_bridge(|bridge| {
        bridge.with_document(|d| {
            let is_anc = |anc: NodeId, mut cur: NodeId| {
                let mut steps = 0usize;
                while let Some(p) = d.parent_of(cur) {
                    if p == anc {
                        return true;
                    }
                    if steps > 1024 {
                        break;
                    }
                    steps += 1;
                    cur = p;
                }
                false
            };
            if is_anc(a, b) {
                20_i32 // FOLLOWING (4) | CONTAINED_BY (16)
            } else if is_anc(b, a) {
                10_i32 // PRECEDING (2) | CONTAINS (8)
            } else if a < b {
                4_i32
            } else {
                2_i32
            }
        })
    })
    .unwrap_or(1_i32);
    Ok(JsValue::from(pos))
}

fn classlist_length_get(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::from(0_i32));
    };
    let len = with_bridge(|bridge| {
        bridge.with_document(|d| {
            d.get_attr(id, "class")
                .map(|c| c.split_whitespace().count())
                .unwrap_or(0)
        })
    })
    .unwrap_or(0);
    Ok(JsValue::from(len as u32))
}

fn classlist_item(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::null());
    };
    let idx = args.first().and_then(|v| v.to_i32(ctx).ok()).unwrap_or(-1);
    if idx < 0 {
        return Ok(JsValue::null());
    }
    let tok = with_bridge(|bridge| {
        bridge.with_document(|d| {
            d.get_attr(id, "class")
                .and_then(|c| c.split_whitespace().nth(idx as usize).map(str::to_owned))
        })
    })
    .flatten();
    Ok(match tok {
        Some(t) => JsValue::from(js_string!(t)),
        None => JsValue::null(),
    })
}

fn classlist_replace(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::from(false));
    };
    let Some(old_tok) = arg_string(args, 0).filter(|s| !s.is_empty()) else {
        return Ok(JsValue::from(false));
    };
    let new_tok = arg_string(args, 1).unwrap_or_default();
    let replaced = with_bridge(|bridge| {
        bridge.with_document(|d| {
            let cur = d.get_attr(id, "class").unwrap_or("").to_owned();
            let mut found = false;
            let mut out: Vec<String> = Vec::new();
            for t in cur.split_whitespace() {
                if t == old_tok {
                    found = true;
                    if !new_tok.is_empty() && !out.iter().any(|x| x == &new_tok) {
                        out.push(new_tok.clone());
                    }
                } else if !out.iter().any(|x| x == t) {
                    out.push(t.to_owned());
                }
            }
            if found {
                d.set_attr(id, "class", &out.join(" "));
            }
            found
        })
    })
    .unwrap_or(false);
    Ok(JsValue::from(replaced))
}

fn classlist_for_each(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::undefined());
    };
    let Some(cb) = args.first().and_then(JsValue::as_object) else {
        return Ok(JsValue::undefined());
    };
    let this_arg = args.get(1).cloned().unwrap_or_else(JsValue::undefined);
    let toks = with_bridge(|bridge| {
        bridge.with_document(|d| {
            d.get_attr(id, "class")
                .map(|c| c.split_whitespace().map(str::to_owned).collect::<Vec<_>>())
                .unwrap_or_default()
        })
    })
    .unwrap_or_default();
    for (idx, tok) in toks.into_iter().enumerate() {
        let _ = cb.call(
            &this_arg,
            &[
                JsValue::from(js_string!(tok)),
                JsValue::from(idx as u32),
                this.clone(),
            ],
            ctx,
        );
    }
    Ok(JsValue::undefined())
}

/// Build or return the cached JS wrapper object for a DOM node:
/// preserves `===` identity and JS expando properties (e.g. React
/// fiber pointers) across queries while backing accessors live against
/// the arena `NodeId`.
fn element_value(ctx: &mut boa_engine::Context, id: NodeId) -> JsResult<JsValue> {
    let (doc_gen, node_meta) = with_bridge(|bridge| {
        let gen = bridge.document_generation();
        let meta = bridge.with_document(|d| match d.node(id).map(|n| &n.data) {
            Ok(NodeData::Element(el)) if el.tag == "#document-fragment" => (
                11_i32,
                "#document-fragment".to_owned(),
                String::new(),
                false,
            ),
            Ok(NodeData::Element(el)) => (1_i32, el.tag.to_uppercase(), el.tag.clone(), false),
            Ok(NodeData::Comment(_)) => (8_i32, "#comment".to_owned(), String::new(), true),
            Ok(NodeData::Text(_)) => (3_i32, "#text".to_owned(), String::new(), true),
            Ok(NodeData::Document) => (9_i32, "#document".to_owned(), String::new(), false),
            Ok(NodeData::Doctype(name)) => (10_i32, name.clone(), String::new(), false),
            Err(_) => (1_i32, String::new(), String::new(), false),
        });
        (gen, meta)
    })
    .unwrap_or((0, (1_i32, String::new(), String::new(), false)));
    let (node_type, node_name, tag, is_char_data) = node_meta;
    let is_element = node_type == 1;
    let namespace_uri = if is_element {
        let is_svg = with_bridge(|bridge| {
            bridge.with_document(|d| {
                let mut cur = Some(id);
                let mut depth = 0;
                while let Some(nid) = cur {
                    if depth > 128 {
                        break;
                    }
                    let t = d.tag_name(nid);
                    if t.eq_ignore_ascii_case("svg") {
                        return true;
                    }
                    if t.eq_ignore_ascii_case("foreignObject") {
                        return false;
                    }
                    cur = d.parent_of(nid);
                    depth += 1;
                }
                false
            })
        })
        .unwrap_or(false);
        if is_svg {
            JsValue::from(js_string!("http://www.w3.org/2000/svg"))
        } else {
            JsValue::from(js_string!("http://www.w3.org/1999/xhtml"))
        }
    } else {
        JsValue::null()
    };

    let global = ctx.global_object();
    let gen_matches = global
        .get(js_string!("__featherNodeWrappersGen"), ctx)
        .ok()
        .and_then(|v| v.as_number())
        .is_some_and(|n| (n as u64) == doc_gen);
    if !gen_matches {
        let _ = global.set(
            js_string!("__featherNodeWrappers"),
            JsValue::from(ObjectInitializer::new(ctx).build()),
            false,
            ctx,
        );
        let _ = global.set(
            js_string!("__featherCEInstances"),
            JsValue::from(ObjectInitializer::new(ctx).build()),
            false,
            ctx,
        );
        let _ = global.set(
            js_string!("__featherNodeWrappersGen"),
            JsValue::from(doc_gen as f64),
            false,
            ctx,
        );
    }

    let id_key = id.to_string();
    if let Ok(cache) = global.get(js_string!("__featherNodeWrappers"), ctx) {
        if let Some(cache_obj) = cache.as_object() {
            if let Ok(cached) = cache_obj.get(js_string!(id_key.as_str()), ctx) {
                if cached.is_object() {
                    return Ok(cached);
                }
            }
        }
    }

    if is_element && tag.contains('-') {
        if let Ok(cache) = global.get(js_string!("__featherCEInstances"), ctx) {
            if let Some(cache_obj) = cache.as_object() {
                if let Ok(cached) = cache_obj.get(js_string!(id_key.as_str()), ctx) {
                    if let Some(cached_obj) = cached.as_object() {
                        if let Ok(tag_val) = cached_obj.get(js_string!("__featherCETag"), ctx) {
                            if tag_val.as_string().is_some_and(|s| {
                                s.to_std_string_escaped().eq_ignore_ascii_case(&tag)
                            }) {
                                return Ok(cached);
                            }
                        }
                    }
                }
            }
        }
    }
    let id_getter =
        FunctionObjectBuilder::new(ctx.realm(), NativeFunction::from_fn_ptr(elem_id_get))
            .name(js_string!("get id"))
            .build();
    let id_setter =
        FunctionObjectBuilder::new(ctx.realm(), NativeFunction::from_fn_ptr(elem_id_set))
            .name(js_string!("set id"))
            .build();
    let class_name_getter = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_fn_ptr(elem_class_name_get),
    )
    .name(js_string!("get className"))
    .build();
    let class_name_setter = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_fn_ptr(elem_class_name_set),
    )
    .name(js_string!("set className"))
    .build();
    let elements_getter =
        FunctionObjectBuilder::new(ctx.realm(), NativeFunction::from_fn_ptr(elem_elements_get))
            .name(js_string!("get elements"))
            .build();
    // `textContent` is a live accessor (B2 setter leg, D5): the
    // getter reads the bridged document at access time and the
    // setter writes through `set_text_content` (version bump), so
    // `el.textContent = '…'` mutates the DOM the host adopts after
    // eval instead of shadowing a stale snapshot property.
    let text_getter =
        FunctionObjectBuilder::new(ctx.realm(), NativeFunction::from_fn_ptr(elem_text_get))
            .name(js_string!("get textContent"))
            .build();
    let text_setter =
        FunctionObjectBuilder::new(ctx.realm(), NativeFunction::from_fn_ptr(elem_text_set))
            .name(js_string!("set textContent"))
            .build();

    let classlist_len_getter = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_fn_ptr(classlist_length_get),
    )
    .name(js_string!("get length"))
    .build();
    let class_list = ObjectInitializer::new(ctx)
        // `this` inside classList methods is the classList object
        // itself, so it must carry the owner's `__nodeId` marker
        // (same key as element wrappers; `node_id_of` reads it).
        .property(
            js_string!("__nodeId"),
            JsValue::from(id),
            Attribute::READONLY,
        )
        .function(
            NativeFunction::from_fn_ptr(classlist_contains),
            js_string!("contains"),
            1,
        )
        .function(
            NativeFunction::from_fn_ptr(classlist_add),
            js_string!("add"),
            1,
        )
        .function(
            NativeFunction::from_fn_ptr(classlist_remove),
            js_string!("remove"),
            1,
        )
        .function(
            NativeFunction::from_fn_ptr(classlist_toggle),
            js_string!("toggle"),
            1,
        )
        .function(
            NativeFunction::from_fn_ptr(classlist_replace),
            js_string!("replace"),
            2,
        )
        .function(
            NativeFunction::from_fn_ptr(classlist_item),
            js_string!("item"),
            1,
        )
        .function(
            NativeFunction::from_fn_ptr(classlist_for_each),
            js_string!("forEach"),
            1,
        )
        .accessor(
            js_string!("length"),
            Some(classlist_len_getter),
            None,
            Attribute::CONFIGURABLE,
        )
        .build();

    let parent_getter =
        FunctionObjectBuilder::new(ctx.realm(), NativeFunction::from_fn_ptr(elem_parent_get))
            .name(js_string!("get parentNode"))
            .build();
    let children_getter =
        FunctionObjectBuilder::new(ctx.realm(), NativeFunction::from_fn_ptr(elem_children_get))
            .name(js_string!("get children"))
            .build();

    let inner_html_getter = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_fn_ptr(elem_inner_html_get),
    )
    .name(js_string!("get innerHTML"))
    .build();
    let inner_html_setter = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_fn_ptr(elem_inner_html_set),
    )
    .name(js_string!("set innerHTML"))
    .build();
    let outer_html_getter = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_fn_ptr(elem_outer_html_get),
    )
    .name(js_string!("get outerHTML"))
    .build();
    let value_getter =
        FunctionObjectBuilder::new(ctx.realm(), NativeFunction::from_fn_ptr(elem_value_get))
            .name(js_string!("get value"))
            .build();
    let default_value_getter = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_fn_ptr(elem_default_value_get),
    )
    .name(js_string!("get defaultValue"))
    .build();
    let default_value_setter = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_fn_ptr(elem_default_value_set),
    )
    .name(js_string!("set defaultValue"))
    .length(1)
    .build();
    let default_checked_getter = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_fn_ptr(elem_default_checked_get),
    )
    .name(js_string!("get defaultChecked"))
    .build();
    let default_checked_setter = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_fn_ptr(elem_default_checked_set),
    )
    .name(js_string!("set defaultChecked"))
    .length(1)
    .build();
    let value_setter =
        FunctionObjectBuilder::new(ctx.realm(), NativeFunction::from_fn_ptr(elem_value_set))
            .name(js_string!("set value"))
            .build();
    let child_nodes_getter = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_fn_ptr(elem_child_nodes_get),
    )
    .name(js_string!("get childNodes"))
    .build();
    let first_el_getter = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_fn_ptr(elem_first_element_child_get),
    )
    .name(js_string!("get firstElementChild"))
    .build();
    let child_el_count_getter = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_fn_ptr(elem_child_element_count_get),
    )
    .name(js_string!("get childElementCount"))
    .build();
    let sheet_getter =
        FunctionObjectBuilder::new(ctx.realm(), NativeFunction::from_fn_ptr(elem_sheet_get))
            .name(js_string!("get sheet"))
            .build();
    let last_el_getter = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_fn_ptr(elem_last_element_child_get),
    )
    .name(js_string!("get lastElementChild"))
    .build();
    let first_child_getter = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_fn_ptr(elem_first_child_get),
    )
    .name(js_string!("get firstChild"))
    .build();
    let is_connected_getter = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_fn_ptr(elem_is_connected_get),
    )
    .name(js_string!("get isConnected"))
    .build();
    let last_child_getter = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_fn_ptr(elem_last_child_get),
    )
    .name(js_string!("get lastChild"))
    .build();
    let next_el_sib_getter = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_fn_ptr(elem_next_element_sibling_get),
    )
    .name(js_string!("get nextElementSibling"))
    .build();
    let prev_el_sib_getter = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_fn_ptr(elem_prev_element_sibling_get),
    )
    .name(js_string!("get previousElementSibling"))
    .build();
    let owner_doc_getter = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_fn_ptr(elem_owner_document_get),
    )
    .name(js_string!("get ownerDocument"))
    .build();
    let parent_el_getter = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_fn_ptr(elem_parent_element_get),
    )
    .name(js_string!("get parentElement"))
    .build();
    let next_sib_getter = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_fn_ptr(elem_next_sibling_get),
    )
    .name(js_string!("get nextSibling"))
    .build();
    let prev_sib_getter = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_fn_ptr(elem_prev_sibling_get),
    )
    .name(js_string!("get previousSibling"))
    .build();
    let attrs_getter = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_fn_ptr(elem_attributes_get),
    )
    .name(js_string!("get attributes"))
    .build();
    let inner_text_getter =
        FunctionObjectBuilder::new(ctx.realm(), NativeFunction::from_fn_ptr(elem_text_get))
            .name(js_string!("get innerText"))
            .build();
    let inner_text_setter =
        FunctionObjectBuilder::new(ctx.realm(), NativeFunction::from_fn_ptr(elem_text_set))
            .name(js_string!("set innerText"))
            .build();
    let node_val_getter = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_fn_ptr(elem_node_value_get),
    )
    .name(js_string!("get nodeValue"))
    .build();
    let node_val_setter = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_fn_ptr(elem_node_value_set),
    )
    .name(js_string!("set nodeValue"))
    .build();

    let form_getter =
        FunctionObjectBuilder::new(ctx.realm(), NativeFunction::from_fn_ptr(elem_form_get))
            .name(js_string!("get form"))
            .build();
    let obj = ObjectInitializer::new(ctx)
        .property(
            js_string!("tagName"),
            js_string!(tag.to_uppercase()),
            Attribute::READONLY,
        )
        .property(
            js_string!("localName"),
            js_string!(tag.to_lowercase()),
            Attribute::READONLY,
        )
        .property(
            js_string!("namespaceURI"),
            namespace_uri,
            Attribute::READONLY,
        )
        .accessor(
            js_string!("form"),
            Some(form_getter),
            None,
            Attribute::CONFIGURABLE,
        )
        .property(
            js_string!("nodeName"),
            js_string!(node_name),
            Attribute::READONLY,
        )
        .property(
            js_string!("nodeType"),
            JsValue::from(node_type),
            Attribute::READONLY,
        )
        .accessor(
            js_string!("ownerDocument"),
            Some(owner_doc_getter),
            None,
            Attribute::CONFIGURABLE,
        )
        .accessor(
            js_string!("parentElement"),
            Some(parent_el_getter),
            None,
            Attribute::CONFIGURABLE,
        )
        .accessor(
            js_string!("nextSibling"),
            Some(next_sib_getter),
            None,
            Attribute::CONFIGURABLE,
        )
        .accessor(
            js_string!("previousSibling"),
            Some(prev_sib_getter),
            None,
            Attribute::CONFIGURABLE,
        )
        .accessor(
            js_string!("attributes"),
            Some(attrs_getter),
            None,
            Attribute::CONFIGURABLE,
        )
        .accessor(
            js_string!("id"),
            Some(id_getter),
            Some(id_setter),
            Attribute::CONFIGURABLE,
        )
        .accessor(
            js_string!("className"),
            Some(class_name_getter),
            Some(class_name_setter),
            Attribute::CONFIGURABLE,
        )
        .accessor(
            js_string!("textContent"),
            Some(text_getter),
            Some(text_setter),
            Attribute::CONFIGURABLE,
        )
        .accessor(
            js_string!("innerHTML"),
            Some(inner_html_getter),
            Some(inner_html_setter),
            Attribute::CONFIGURABLE,
        )
        .accessor(
            js_string!("outerHTML"),
            Some(outer_html_getter),
            None,
            Attribute::CONFIGURABLE,
        )
        .accessor(
            js_string!("parentNode"),
            Some(parent_getter),
            None,
            Attribute::CONFIGURABLE,
        )
        .accessor(
            js_string!("children"),
            Some(children_getter),
            None,
            Attribute::CONFIGURABLE,
        )
        .accessor(
            js_string!("elements"),
            Some(elements_getter),
            None,
            Attribute::CONFIGURABLE,
        )
        .accessor(
            js_string!("childNodes"),
            Some(child_nodes_getter),
            None,
            Attribute::CONFIGURABLE,
        )
        .accessor(
            js_string!("value"),
            Some(value_getter),
            Some(value_setter),
            Attribute::CONFIGURABLE,
        )
        .accessor(
            js_string!("defaultValue"),
            Some(default_value_getter),
            Some(default_value_setter),
            Attribute::CONFIGURABLE,
        )
        .accessor(
            js_string!("defaultChecked"),
            Some(default_checked_getter),
            Some(default_checked_setter),
            Attribute::CONFIGURABLE,
        )
        .accessor(
            js_string!("innerText"),
            Some(inner_text_getter),
            Some(inner_text_setter),
            Attribute::CONFIGURABLE,
        )
        .accessor(
            js_string!("nodeValue"),
            Some(node_val_getter),
            Some(node_val_setter),
            Attribute::CONFIGURABLE,
        )
        .accessor(
            js_string!("firstElementChild"),
            Some(first_el_getter),
            None,
            Attribute::CONFIGURABLE,
        )
        .accessor(
            js_string!("childElementCount"),
            Some(child_el_count_getter),
            None,
            Attribute::CONFIGURABLE,
        )
        .accessor(
            js_string!("sheet"),
            Some(sheet_getter),
            None,
            Attribute::CONFIGURABLE,
        )
        .accessor(
            js_string!("lastElementChild"),
            Some(last_el_getter),
            None,
            Attribute::CONFIGURABLE,
        )
        .accessor(
            js_string!("firstChild"),
            Some(first_child_getter),
            None,
            Attribute::CONFIGURABLE,
        )
        .accessor(
            js_string!("isConnected"),
            Some(is_connected_getter),
            None,
            Attribute::CONFIGURABLE,
        )
        .accessor(
            js_string!("lastChild"),
            Some(last_child_getter),
            None,
            Attribute::CONFIGURABLE,
        )
        .accessor(
            js_string!("nextElementSibling"),
            Some(next_el_sib_getter),
            None,
            Attribute::CONFIGURABLE,
        )
        .accessor(
            js_string!("previousElementSibling"),
            Some(prev_el_sib_getter),
            None,
            Attribute::CONFIGURABLE,
        )
        .property(
            js_string!("__nodeId"),
            JsValue::from(id),
            Attribute::READONLY,
        )
        .build();
    obj.set(
        js_string!("classList"),
        JsValue::from(class_list),
        false,
        ctx,
    )?;
    let style_css_get =
        FunctionObjectBuilder::new(ctx.realm(), NativeFunction::from_fn_ptr(style_css_text_get))
            .name(js_string!("get cssText"))
            .build();
    let style_css_set =
        FunctionObjectBuilder::new(ctx.realm(), NativeFunction::from_fn_ptr(style_css_text_set))
            .name(js_string!("set cssText"))
            .build();
    let style_obj = ObjectInitializer::new(ctx)
        .property(
            js_string!("__nodeId"),
            JsValue::from(id),
            Attribute::READONLY,
        )
        .accessor(
            js_string!("cssText"),
            Some(style_css_get),
            Some(style_css_set),
            Attribute::CONFIGURABLE,
        )
        .function(
            NativeFunction::from_fn_ptr(style_get_property),
            js_string!("getPropertyValue"),
            1,
        )
        .function(
            NativeFunction::from_fn_ptr(style_get_property_priority),
            js_string!("getPropertyPriority"),
            1,
        )
        .function(
            NativeFunction::from_fn_ptr(style_set_property),
            js_string!("setProperty"),
            3,
        )
        .function(
            NativeFunction::from_fn_ptr(style_remove_property),
            js_string!("removeProperty"),
            1,
        )
        .build();
    obj.set(js_string!("style"), JsValue::from(style_obj), false, ctx)?;
    // dataset: populate camelCase keys from data-* attributes so
    // React/Closure/GitHub hydration probing `el.dataset.foo` sees real values.
    let data_pairs = with_bridge(|bridge| {
        bridge.with_document(|d| match d.node(id).map(|n| &n.data) {
            Ok(NodeData::Element(el)) => el
                .attrs
                .iter()
                .filter_map(|(k, v)| {
                    k.strip_prefix("data-")
                        .map(|rest| (rest.to_owned(), v.clone()))
                })
                .collect::<Vec<_>>(),
            _ => Vec::new(),
        })
    })
    .unwrap_or_default();
    let mut ds_init = ObjectInitializer::new(ctx);
    ds_init.property(
        js_string!("__nodeId"),
        JsValue::from(id),
        Attribute::READONLY,
    );
    for (rest, val) in data_pairs {
        let camel = kebab_to_camel(&rest);
        ds_init.property(
            js_string!(camel),
            JsValue::from(js_string!(val)),
            Attribute::WRITABLE | Attribute::ENUMERABLE | Attribute::CONFIGURABLE,
        );
    }
    let dataset_obj = ds_init.build();
    obj.set(
        js_string!("dataset"),
        JsValue::from(dataset_obj),
        false,
        ctx,
    )?;
    install_reflected_str_attr!(obj, ctx, "nonce", "nonce", elem_nonce_get, elem_nonce_set);
    install_reflected_bool_attr!(obj, ctx, "hidden", elem_hidden_get, elem_hidden_set);
    // Custom elements inherit prototype getters/methods (e.g., `get name()`,
    // `open()`) from their registered class; skip element-specific reflected
    // attribute accessors on hyphenated tags so they don't shadow class members.
    if is_element && !tag.contains('-') {
        install_reflected_str_attr!(obj, ctx, "src", "src", elem_src_get, elem_src_set);
        install_reflected_str_attr!(obj, ctx, "href", "href", elem_href_get, elem_href_set);
        // WHATWG URL reflection for hyperlinks (YouTube bootstrap reads
        // `anchor.pathname` — device-proven blocker).
        if tag == "a" || tag == "area" {
            install_url_component!(obj, ctx, "protocol", elem_protocol_get, elem_protocol_set);
            install_url_component!(obj, ctx, "host", elem_host_get, elem_host_set);
            install_url_component!(obj, ctx, "hostname", elem_hostname_get, elem_hostname_set);
            install_url_component!(obj, ctx, "port", elem_port_get, elem_port_set);
            install_url_component!(obj, ctx, "pathname", elem_pathname_get, elem_pathname_set);
            install_url_component!(obj, ctx, "search", elem_search_get, elem_search_set);
            install_url_component!(obj, ctx, "hash", elem_hash_get, elem_hash_set);
            install_url_component!(obj, ctx, "origin", elem_origin_get, elem_origin_set);
        }
        install_reflected_str_attr!(obj, ctx, "type", "type", elem_type_get, elem_type_set);
        install_reflected_str_attr!(obj, ctx, "lang", "lang", elem_lang_get, elem_lang_set);
        install_reflected_str_attr!(obj, ctx, "dir", "dir", elem_dir_get, elem_dir_set);
        install_reflected_str_attr!(obj, ctx, "title", "title", elem_title_get, elem_title_set);
        install_reflected_str_attr!(obj, ctx, "rel", "rel", elem_rel_get, elem_rel_set);
        install_reflected_str_attr!(obj, ctx, "name", "name", elem_name_get, elem_name_set);
        install_reflected_str_attr!(
            obj,
            ctx,
            "crossOrigin",
            "crossorigin",
            elem_crossorigin_get,
            elem_crossorigin_set
        );
        install_reflected_str_attr!(obj, ctx, "alt", "alt", elem_alt_get, elem_alt_set);
        install_reflected_str_attr!(
            obj,
            ctx,
            "placeholder",
            "placeholder",
            elem_placeholder_get,
            elem_placeholder_set
        );
        install_reflected_bool_attr!(obj, ctx, "disabled", elem_disabled_get, elem_disabled_set);
        install_reflected_bool_attr!(obj, ctx, "checked", elem_checked_get, elem_checked_set);
        install_reflected_bool_attr!(obj, ctx, "open", elem_open_get, elem_open_set);
    }
    obj.set(
        js_string!("getRootNode"),
        native_fn(ctx, elem_get_root_node, "getRootNode"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("isSameNode"),
        native_fn(ctx, elem_is_same_node, "isSameNode"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("compareDocumentPosition"),
        native_fn(ctx, elem_compare_doc_pos, "compareDocumentPosition"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("setAttributeNS"),
        native_fn(ctx, elem_set_attribute_ns, "setAttributeNS"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("getAttributeNS"),
        native_fn(ctx, elem_get_attribute_ns, "getAttributeNS"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("hasAttributeNS"),
        native_fn(ctx, elem_has_attribute_ns, "hasAttributeNS"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("removeAttributeNS"),
        native_fn(ctx, elem_remove_attribute_ns, "removeAttributeNS"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("insertAdjacentElement"),
        native_fn(ctx, elem_insert_adjacent_element, "insertAdjacentElement"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("insertAdjacentText"),
        native_fn(ctx, elem_insert_adjacent_text, "insertAdjacentText"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("scroll"),
        native_fn(ctx, elem_noop, "scroll"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("scrollTo"),
        native_fn(ctx, elem_noop, "scrollTo"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("scrollBy"),
        native_fn(ctx, elem_noop, "scrollBy"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("setPointerCapture"),
        native_fn(ctx, elem_noop, "setPointerCapture"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("releasePointerCapture"),
        native_fn(ctx, elem_noop, "releasePointerCapture"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("hasPointerCapture"),
        native_fn(ctx, elem_return_false, "hasPointerCapture"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("checkVisibility"),
        native_fn(ctx, elem_return_true, "checkVisibility"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("getAnimations"),
        native_fn(ctx, elem_return_empty_array, "getAnimations"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("animate"),
        native_fn(ctx, elem_animate, "animate"),
        false,
        ctx,
    )?;
    // childNodes is now a lazy accessor (avoids recursive Eager DOM
    // wrapper explosion on large pages like GitHub/ChatGPT).
    obj.set(
        js_string!("getAttribute"),
        native_fn(ctx, elem_get_attribute, "getAttribute"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("setAttribute"),
        native_fn(ctx, elem_set_attribute, "setAttribute"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("removeAttribute"),
        native_fn(ctx, elem_remove_attribute, "removeAttribute"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("hasAttribute"),
        native_fn(ctx, elem_has_attribute, "hasAttribute"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("hasAttributes"),
        native_fn(ctx, elem_has_attributes, "hasAttributes"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("getAttributeNames"),
        native_fn(ctx, elem_get_attribute_names, "getAttributeNames"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("toggleAttribute"),
        native_fn(ctx, elem_toggle_attribute, "toggleAttribute"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("remove"),
        native_fn(ctx, elem_remove, "remove"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("before"),
        native_fn(ctx, elem_before, "before"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("after"),
        native_fn(ctx, elem_after, "after"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("replaceWith"),
        native_fn(ctx, elem_replace_with, "replaceWith"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("append"),
        native_fn(ctx, elem_append, "append"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("prepend"),
        native_fn(ctx, elem_prepend, "prepend"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("replaceChildren"),
        native_fn(ctx, elem_replace_children, "replaceChildren"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("appendChild"),
        native_fn(ctx, elem_append_child, "appendChild"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("insertBefore"),
        native_fn(ctx, elem_insert_before, "insertBefore"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("removeChild"),
        native_fn(ctx, elem_remove_child, "removeChild"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("replaceChild"),
        native_fn(ctx, elem_replace_child, "replaceChild"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("cloneNode"),
        native_fn(ctx, elem_clone_node, "cloneNode"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("insertAdjacentHTML"),
        native_fn(ctx, elem_insert_adjacent_html, "insertAdjacentHTML"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("getElementsByTagName"),
        native_fn(ctx, elem_get_elements_by_tag_name, "getElementsByTagName"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("getElementsByClassName"),
        native_fn(
            ctx,
            elem_get_elements_by_class_name,
            "getElementsByClassName",
        ),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("querySelector"),
        native_fn(ctx, elem_query_selector, "querySelector"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("querySelectorAll"),
        native_fn(ctx, elem_query_selector_all, "querySelectorAll"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("matches"),
        native_fn(ctx, elem_matches, "matches"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("closest"),
        native_fn(ctx, elem_closest, "closest"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("contains"),
        native_fn(ctx, elem_contains, "contains"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("attachShadow"),
        native_fn(ctx, elem_attach_shadow, "attachShadow"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("getBoundingClientRect"),
        native_fn(ctx, elem_get_bounding_client_rect, "getBoundingClientRect"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("getClientRects"),
        native_fn(ctx, elem_get_client_rects, "getClientRects"),
        false,
        ctx,
    )?;
    for prop in ["clientTop", "clientLeft", "scrollTop", "scrollLeft"] {
        obj.set(js_string!(prop), JsValue::from(0_i32), false, ctx)?;
    }
    macro_rules! layout_metric {
        ($prop:literal, $getter:ident, $idx:expr) => {
            let getter =
                FunctionObjectBuilder::new(ctx.realm(), NativeFunction::from_fn_ptr($getter))
                    .name(js_string!(concat!("get ", $prop)))
                    .build();
            let desc = boa_engine::property::PropertyDescriptor::builder()
                .get(getter)
                .enumerable(true)
                .configurable(true)
                .build();
            let _ = obj.define_property_or_throw(js_string!($prop), desc, ctx);
        };
    }
    layout_metric!("clientWidth", elem_client_width_get, 2);
    layout_metric!("clientHeight", elem_client_height_get, 3);
    layout_metric!("offsetWidth", elem_offset_width_get, 2);
    layout_metric!("offsetHeight", elem_offset_height_get, 3);
    layout_metric!("offsetLeft", elem_offset_left_get, 0);
    layout_metric!("offsetTop", elem_offset_top_get, 1);
    layout_metric!("scrollWidth", elem_scroll_width_get, 2);
    layout_metric!("scrollHeight", elem_scroll_height_get, 3);
    obj.set(js_string!("offsetParent"), JsValue::null(), false, ctx)?;
    obj.set(
        js_string!("focus"),
        native_fn(ctx, elem_noop, "focus"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("blur"),
        native_fn(ctx, elem_noop, "blur"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("click"),
        native_fn(ctx, elem_noop, "click"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("scrollIntoView"),
        native_fn(ctx, elem_noop, "scrollIntoView"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("setSelectionRange"),
        native_fn(ctx, elem_noop, "setSelectionRange"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("addEventListener"),
        native_fn(ctx, elem_add_event_listener, "addEventListener"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("removeEventListener"),
        native_fn(ctx, elem_remove_event_listener, "removeEventListener"),
        false,
        ctx,
    )?;
    obj.set(
        js_string!("dispatchEvent"),
        native_fn(ctx, elem_dispatch_event, "dispatchEvent"),
        false,
        ctx,
    )?;
    if is_char_data {
        let data_get = FunctionObjectBuilder::new(
            ctx.realm(),
            NativeFunction::from_fn_ptr(elem_node_value_get),
        )
        .name(js_string!("get data"))
        .build();
        let data_set = FunctionObjectBuilder::new(
            ctx.realm(),
            NativeFunction::from_fn_ptr(elem_node_value_set),
        )
        .name(js_string!("set data"))
        .build();
        let data_desc = boa_engine::property::PropertyDescriptor::builder()
            .get(data_get)
            .set(data_set)
            .enumerable(true)
            .configurable(true)
            .build();
        let _ = obj.define_property_or_throw(js_string!("data"), data_desc, ctx);
        let len_get = FunctionObjectBuilder::new(
            ctx.realm(),
            NativeFunction::from_fn_ptr(elem_char_data_length_get),
        )
        .name(js_string!("get length"))
        .build();
        let len_desc = boa_engine::property::PropertyDescriptor::builder()
            .get(len_get)
            .enumerable(true)
            .configurable(true)
            .build();
        let _ = obj.define_property_or_throw(js_string!("length"), len_desc, ctx);
    }
    if is_element && tag.eq_ignore_ascii_case("template") {
        obj.set(
            js_string!("content"),
            JsValue::from(obj.clone()),
            false,
            ctx,
        )?;
    } else if is_element && tag.eq_ignore_ascii_case("meta") {
        install_reflected_str_attr!(
            obj,
            ctx,
            "content",
            "content",
            elem_content_get,
            elem_content_set
        );
    }
    let proto_name = if node_type == 1 {
        let lower = tag.to_ascii_lowercase();
        let svg = matches!(
            lower.as_str(),
            "svg"
                | "path"
                | "g"
                | "defs"
                | "line"
                | "polyline"
                | "polygon"
                | "circle"
                | "ellipse"
                | "rect"
                | "use"
                | "symbol"
                | "mask"
                | "clippath"
                | "lineargradient"
                | "radialgradient"
                | "stop"
                | "text"
                | "tspan"
                | "title"
                | "desc"
                | "foreignobject"
                | "marker"
                | "pattern"
                | "filter"
                | "feturbulence"
                | "fedisplacementmap"
                | "fegaussianblur"
                | "fecolormatrix"
                | "feoffset"
                | "fecomposite"
                | "feblend"
                | "feflood"
                | "feimage"
                | "femerge"
                | "femergenode"
                | "fespecularlighting"
                | "fediffuselighting"
                | "fedistantlight"
                | "fepointlight"
                | "fespotlight"
                | "fecomponenttransfer"
                | "fefunca"
                | "fefuncb"
                | "fefuncg"
                | "fefuncr"
        );
        if svg {
            "SVGElement"
        } else {
            match lower.as_str() {
                "input" => "HTMLInputElement",
                "button" => "HTMLButtonElement",
                "a" => "HTMLAnchorElement",
                "img" => "HTMLImageElement",
                "div" => "HTMLDivElement",
                "span" => "HTMLSpanElement",
                "form" => "HTMLFormElement",
                "select" => "HTMLSelectElement",
                "option" => "HTMLOptionElement",
                "textarea" => "HTMLTextAreaElement",
                "link" => "HTMLLinkElement",
                "script" => "HTMLScriptElement",
                "style" => "HTMLStyleElement",
                "meta" => "HTMLMetaElement",
                "template" => "HTMLTemplateElement",
                "canvas" => "HTMLCanvasElement",
                "iframe" => "HTMLIFrameElement",
                "head" => "HTMLHeadElement",
                "body" => "HTMLBodyElement",
                "p" => "HTMLParagraphElement",
                "label" => "HTMLLabelElement",
                "ul" => "HTMLUListElement",
                "li" => "HTMLLIElement",
                "video" => "HTMLVideoElement",
                "audio" => "HTMLAudioElement",
                "source" => "HTMLSourceElement",
                "table" => "HTMLTableElement",
                "tr" => "HTMLTableRowElement",
                "td" | "th" => "HTMLTableCellElement",
                "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => "HTMLHeadingElement",
                "br" => "HTMLBRElement",
                "hr" => "HTMLHRElement",
                "dialog" => "HTMLDialogElement",
                "picture" => "HTMLPictureElement",
                _ => "HTMLElement",
            }
        }
    } else {
        match node_type {
            3 => "Text",
            8 => "Comment",
            9 => "Document",
            11 => "DocumentFragment",
            10 => "Node",
            _ => "Node",
        }
    };
    if let Ok(ctor) = ctx.global_object().get(js_string!(proto_name), ctx) {
        if let Some(ctor_obj) = ctor.as_object() {
            if let Ok(proto) = ctor_obj.get(js_string!("prototype"), ctx) {
                if let Some(proto_obj) = proto.as_object() {
                    let _ = obj.set_prototype(Some(proto_obj.clone()));
                }
            }
        }
    }
    let val = JsValue::from(obj.clone());
    if let Ok(cache) = ctx
        .global_object()
        .get(js_string!("__featherNodeWrappers"), ctx)
    {
        if let Some(cache_obj) = cache.as_object() {
            let _ = cache_obj.set(js_string!(id_key.as_str()), val.clone(), false, ctx);
        }
    }
    if is_element && tag.contains('-') {
        let _ = obj.set(
            js_string!("__featherCETag"),
            JsValue::from(js_string!(tag.to_ascii_lowercase())),
            false,
            ctx,
        );
        if let Ok(cache) = ctx
            .global_object()
            .get(js_string!("__featherCEInstances"), ctx)
        {
            if let Some(cache_obj) = cache.as_object() {
                let _ = cache_obj.set(js_string!(id_key.as_str()), val.clone(), false, ctx);
            }
        }
    }
    Ok(val)
}

fn elem_return_false(
    _this: &JsValue,
    _args: &[JsValue],
    _ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    Ok(JsValue::from(false))
}

fn elem_return_true(
    _this: &JsValue,
    _args: &[JsValue],
    _ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    Ok(JsValue::from(true))
}

fn elem_return_empty_array(
    _this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    Ok(JsValue::from(boa_engine::object::builtins::JsArray::new(
        ctx,
    )?))
}

fn elem_animate(
    _this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let finished = boa_engine::object::builtins::JsPromise::resolve(JsValue::undefined(), ctx)?;
    let anim = ObjectInitializer::new(ctx)
        .property(
            js_string!("finished"),
            JsValue::from(finished),
            Attribute::READONLY,
        )
        .function(native_fn_ptr(elem_noop), js_string!("cancel"), 0)
        .function(native_fn_ptr(elem_noop), js_string!("play"), 0)
        .function(native_fn_ptr(elem_noop), js_string!("pause"), 0)
        .function(native_fn_ptr(elem_noop), js_string!("finish"), 0)
        .function(native_fn_ptr(elem_noop), js_string!("addEventListener"), 2)
        .function(
            native_fn_ptr(elem_noop),
            js_string!("removeEventListener"),
            2,
        )
        .build();
    Ok(JsValue::from(anim))
}

fn native_fn_ptr(
    f: fn(&JsValue, &[JsValue], &mut boa_engine::Context) -> JsResult<JsValue>,
) -> NativeFunction {
    NativeFunction::from_fn_ptr(f)
}

fn elem_get_attribute_ns(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(name) = args.get(1) else {
        return Ok(JsValue::null());
    };
    elem_get_attribute(this, std::slice::from_ref(name), ctx)
}

fn elem_set_attribute_ns(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    if args.len() < 3 {
        return Ok(JsValue::undefined());
    }
    elem_set_attribute(this, &args[1..3], ctx)
}

fn elem_has_attribute_ns(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(name) = args.get(1) else {
        return Ok(JsValue::from(false));
    };
    elem_has_attribute(this, std::slice::from_ref(name), ctx)
}

fn elem_remove_attribute_ns(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(name) = args.get(1) else {
        return Ok(JsValue::undefined());
    };
    elem_remove_attribute(this, std::slice::from_ref(name), ctx)
}

fn elem_insert_adjacent_element(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(pos) = arg_string(args, 0).map(|s| s.to_ascii_lowercase()) else {
        return Ok(JsValue::null());
    };
    let Some(target) = args.get(1).cloned() else {
        return Ok(JsValue::null());
    };
    match pos.as_str() {
        "beforebegin" => elem_before(this, std::slice::from_ref(&target), ctx)?,
        "afterend" => elem_after(this, std::slice::from_ref(&target), ctx)?,
        "afterbegin" => elem_prepend(this, std::slice::from_ref(&target), ctx)?,
        "beforeend" => elem_append_child(this, std::slice::from_ref(&target), ctx)?,
        _ => return Ok(JsValue::null()),
    };
    Ok(target)
}

fn elem_insert_adjacent_text(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(pos) = arg_string(args, 0).map(|s| s.to_ascii_lowercase()) else {
        return Ok(JsValue::undefined());
    };
    let text = arg_dom_string(args, 1, ctx);
    let node_id = with_bridge(|bridge| {
        bridge.with_document(|d| d.append_child(d.document_node(), NodeData::Text(text)))
    })
    .and_then(Result::ok);
    let Some(tid) = node_id else {
        return Ok(JsValue::undefined());
    };
    let tval = element_value(ctx, tid)?;
    let _ = match pos.as_str() {
        "beforebegin" => elem_before(this, std::slice::from_ref(&tval), ctx),
        "afterend" => elem_after(this, std::slice::from_ref(&tval), ctx),
        "afterbegin" => elem_prepend(this, std::slice::from_ref(&tval), ctx),
        "beforeend" => elem_append_child(this, std::slice::from_ref(&tval), ctx),
        _ => return Ok(JsValue::undefined()),
    };
    Ok(JsValue::undefined())
}

fn elem_get_attribute(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::null());
    };
    let Some(name) = arg_string(args, 0) else {
        return Ok(JsValue::null());
    };
    let val =
        with_bridge(|bridge| bridge.with_document(|d| d.get_attr(id, &name).map(str::to_owned)))
            .flatten();
    Ok(match val {
        Some(v) => JsValue::from(js_string!(v)),
        None => JsValue::null(),
    })
}

fn sync_dataset_attr(
    this: &JsValue,
    name: &str,
    value: Option<&str>,
    ctx: &mut boa_engine::Context,
) {
    let Some(prefix) = name.get(..5) else {
        return;
    };
    if !prefix.eq_ignore_ascii_case("data-") {
        return;
    }
    let Some(rest) = name.get(5..) else {
        return;
    };
    let Some(this_obj) = this.as_object() else {
        return;
    };
    let Ok(ds_val) = this_obj.get(js_string!("dataset"), ctx) else {
        return;
    };
    let Some(ds_obj) = ds_val.as_object() else {
        return;
    };
    let camel = kebab_to_camel(&rest.to_ascii_lowercase());
    match value {
        Some(v) => {
            let _ = ds_obj.set(js_string!(camel), JsValue::from(js_string!(v)), false, ctx);
        }
        None => {
            let _ = ds_obj.delete_property_or_throw(js_string!(camel), ctx);
        }
    }
}

fn elem_set_attribute(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::undefined());
    };
    let Some(name) = arg_string(args, 0) else {
        return Ok(JsValue::undefined());
    };
    let value = arg_dom_string(args, 1, ctx);
    let _ = with_bridge(|bridge| bridge.with_document(|d| d.set_attr(id, &name, &value)));
    sync_dataset_attr(this, &name, Some(&value), ctx);
    if name.eq_ignore_ascii_case("src") || name.eq_ignore_ascii_case("href") {
        maybe_trigger_dynamic_resource(ctx, id, Some(this));
    }
    Ok(JsValue::undefined())
}

fn elem_remove_attribute(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::undefined());
    };
    let Some(name) = arg_string(args, 0) else {
        return Ok(JsValue::undefined());
    };
    let _ = with_bridge(|bridge| bridge.with_document(|d| d.remove_attr(id, &name)));
    sync_dataset_attr(this, &name, None, ctx);
    Ok(JsValue::undefined())
}

fn elem_has_attribute(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::from(false));
    };
    let Some(name) = arg_string(args, 0) else {
        return Ok(JsValue::from(false));
    };
    let has = with_bridge(|bridge| bridge.with_document(|d| d.get_attr(id, &name).is_some()))
        .unwrap_or(false);
    Ok(JsValue::from(has))
}

fn elem_has_attributes(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::from(false));
    };
    let has = with_bridge(|bridge| {
        bridge.with_document(|d| {
            matches!(d.node(id).map(|n| &n.data), Ok(NodeData::Element(el)) if !el.attrs.is_empty())
        })
    })
    .unwrap_or(false);
    Ok(JsValue::from(has))
}

fn elem_get_attribute_names(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::from(boa_engine::object::builtins::JsArray::new(
            ctx,
        )?));
    };
    let names = with_bridge(|bridge| {
        bridge.with_document(|d| match d.node(id).map(|n| &n.data) {
            Ok(NodeData::Element(el)) => {
                el.attrs.iter().map(|(k, _)| k.clone()).collect::<Vec<_>>()
            }
            _ => Vec::new(),
        })
    })
    .unwrap_or_default();
    let vals = names
        .into_iter()
        .map(|k| JsValue::from(js_string!(k)))
        .collect::<Vec<_>>();
    Ok(JsValue::from(
        boa_engine::object::builtins::JsArray::from_iter(vals, ctx),
    ))
}

fn elem_attributes_get(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return wrap_node_list(Vec::new(), ctx);
    };
    let attrs = with_bridge(|bridge| {
        bridge.with_document(|d| match d.node(id).map(|n| &n.data) {
            Ok(NodeData::Element(el)) => el.attrs.clone(),
            _ => Vec::new(),
        })
    })
    .unwrap_or_default();
    let mut vals = Vec::with_capacity(attrs.len());
    for (k, v) in attrs {
        let item = ObjectInitializer::new(ctx)
            .property(
                js_string!("name"),
                js_string!(k.clone()),
                Attribute::READONLY,
            )
            .property(
                js_string!("value"),
                js_string!(v.clone()),
                Attribute::READONLY,
            )
            .property(js_string!("nodeName"), js_string!(k), Attribute::READONLY)
            .property(js_string!("nodeValue"), js_string!(v), Attribute::READONLY)
            .property(
                js_string!("specified"),
                JsValue::from(true),
                Attribute::READONLY,
            )
            .build();
        vals.push(JsValue::from(item));
    }
    let list = wrap_node_list(vals, ctx)?;
    if let Some(obj) = list.as_object() {
        let _ = obj.set(
            js_string!("getNamedItem"),
            native_fn(ctx, attrs_get_named_item, "getNamedItem"),
            false,
            ctx,
        );
    }
    Ok(list)
}

fn attrs_get_named_item(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(want) = arg_string(args, 0) else {
        return Ok(JsValue::null());
    };
    let Some(obj) = this.as_object() else {
        return Ok(JsValue::null());
    };
    let len = obj.get(js_string!("length"), ctx)?.to_u32(ctx).unwrap_or(0);
    for i in 0..len {
        let entry = obj.get(i, ctx)?;
        if let Some(eobj) = entry.as_object() {
            let name = eobj
                .get(js_string!("name"), ctx)?
                .to_string(ctx)?
                .to_std_string_escaped();
            if name.eq_ignore_ascii_case(&want) {
                return Ok(entry);
            }
        }
    }
    Ok(JsValue::null())
}

fn elem_elements_get(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let global = ctx.global_object();
    if let Ok(hook) = global.get(js_string!("__featherFormElements"), ctx) {
        if let Some(func) = hook.as_callable() {
            return func.call(&JsValue::undefined(), std::slice::from_ref(this), ctx);
        }
    }
    Ok(JsValue::undefined())
}

fn elem_owner_document_get(
    _this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    ctx.global_object().get(js_string!("document"), ctx)
}

fn elem_parent_element_get(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::null());
    };
    let found = with_bridge(|bridge| {
        bridge.with_document(|d| {
            let pid = d.parent_of(id)?;
            (!d.tag_name(pid).is_empty()).then_some(pid)
        })
    });
    match found {
        Some(Some(pid)) => element_value(ctx, pid),
        _ => Ok(JsValue::null()),
    }
}

fn elem_form_get(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::null());
    };
    let found = with_bridge(|bridge| {
        bridge.with_document(|d| {
            let tag = d.tag_name(id).to_ascii_lowercase();
            if !matches!(
                tag.as_str(),
                "input" | "textarea" | "select" | "button" | "fieldset" | "output" | "object"
            ) {
                return None;
            }
            let mut cur = d.parent_of(id);
            let mut depth = 0;
            while let Some(pid) = cur {
                if depth > 128 {
                    break;
                }
                if d.tag_name(pid).eq_ignore_ascii_case("form") {
                    return Some(pid);
                }
                cur = d.parent_of(pid);
                depth += 1;
            }
            None
        })
    })
    .flatten();
    match found {
        Some(pid) => element_value(ctx, pid),
        None => Ok(JsValue::null()),
    }
}

fn elem_next_sibling_get(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::null());
    };
    let found = with_bridge(|bridge| {
        bridge.with_document(|d| {
            let pid = d.parent_of(id)?;
            let kids = d.children_of(pid);
            let pos = kids.iter().position(|&c| c == id)?;
            kids.get(pos + 1).copied()
        })
    });
    match found {
        Some(Some(cid)) => element_value(ctx, cid),
        _ => Ok(JsValue::null()),
    }
}

fn elem_prev_sibling_get(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::null());
    };
    let found = with_bridge(|bridge| {
        bridge.with_document(|d| {
            let pid = d.parent_of(id)?;
            let kids = d.children_of(pid);
            let pos = kids.iter().position(|&c| c == id)?;
            if pos == 0 {
                None
            } else {
                kids.get(pos - 1).copied()
            }
        })
    });
    match found {
        Some(Some(cid)) => element_value(ctx, cid),
        _ => Ok(JsValue::null()),
    }
}

fn elem_parent_get(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::null());
    };
    let parent = with_bridge(|bridge| bridge.with_document(|d| d.parent_of(id))).flatten();
    match parent {
        Some(pid) => element_value(ctx, pid),
        None => Ok(JsValue::null()),
    }
}

fn elem_child_nodes_get(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return wrap_node_list(Vec::new(), ctx);
    };
    let kids = with_bridge(|bridge| bridge.with_document(|d| d.children_of(id).to_vec()))
        .unwrap_or_default();
    let mut vals = Vec::with_capacity(kids.len());
    for cid in kids {
        vals.push(element_value(ctx, cid)?);
    }
    wrap_node_list(vals, ctx)
}

fn elem_value_get(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::from(js_string!("")));
    };
    let val = with_bridge(|bridge| {
        bridge.with_document(|d| {
            if let Some(v) = d.get_attr(id, "value") {
                return v.to_owned();
            }
            let tag = d.tag_name(id);
            if tag.eq_ignore_ascii_case("select") {
                let mut first_opt: Option<String> = None;
                let mut selected_opt: Option<String> = None;
                fn scan_opts(
                    d: &Document,
                    nid: NodeId,
                    first: &mut Option<String>,
                    selected: &mut Option<String>,
                ) {
                    if selected.is_some() {
                        return;
                    }
                    for &c in d.children_of(nid) {
                        if d.tag_name(c).eq_ignore_ascii_case("option") {
                            let v = d
                                .get_attr(c, "value")
                                .map(str::to_owned)
                                .unwrap_or_else(|| d.text_content(c).trim().to_owned());
                            if first.is_none() {
                                *first = Some(v.clone());
                            }
                            if d.get_attr(c, "selected").is_some() {
                                *selected = Some(v);
                                return;
                            }
                        } else {
                            scan_opts(d, c, first, selected);
                        }
                    }
                }
                scan_opts(d, id, &mut first_opt, &mut selected_opt);
                return selected_opt.or(first_opt).unwrap_or_default();
            }
            String::new()
        })
    })
    .unwrap_or_default();
    Ok(JsValue::from(js_string!(val)))
}

fn elem_value_set(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::undefined());
    };
    let value = arg_dom_string(args, 0, ctx);
    let _ = with_bridge(|bridge| {
        bridge.with_document(|d| {
            if d.tag_name(id).eq_ignore_ascii_case("textarea") {
                d.set_text_content(id, &value);
            } else {
                d.set_attr(id, "value", &value);
            }
        })
    });
    Ok(JsValue::undefined())
}

fn elem_default_value_get(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::from(js_string!("")));
    };
    let val = with_bridge(|bridge| {
        bridge.with_document(|d| {
            if d.tag_name(id).eq_ignore_ascii_case("textarea") {
                d.text_content(id)
            } else {
                d.get_attr(id, "value").unwrap_or("").to_owned()
            }
        })
    })
    .unwrap_or_default();
    Ok(JsValue::from(js_string!(val)))
}

fn elem_default_value_set(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::undefined());
    };
    let value = arg_dom_string(args, 0, ctx);
    let _ = with_bridge(|bridge| {
        bridge.with_document(|d| {
            if d.tag_name(id).eq_ignore_ascii_case("textarea") {
                d.clear_children(id);
                let _ = d.append_child(id, NodeData::Text(value));
            } else {
                d.set_attr(id, "value", &value);
            }
        })
    });
    Ok(JsValue::undefined())
}

fn elem_default_checked_get(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::from(false));
    };
    let checked =
        with_bridge(|bridge| bridge.with_document(|d| d.get_attr(id, "checked").is_some()))
            .unwrap_or(false);
    Ok(JsValue::from(checked))
}

fn elem_default_checked_set(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::undefined());
    };
    let on = args.first().is_some_and(JsValue::to_boolean);
    let _ = with_bridge(|bridge| {
        bridge.with_document(|d| {
            if on {
                d.set_attr(id, "checked", "");
            } else {
                d.remove_attr(id, "checked");
            }
        })
    });
    Ok(JsValue::undefined())
}

fn elem_child_element_count_get(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::from(0));
    };
    let count = with_bridge(|bridge| {
        bridge.with_document(|d| {
            d.children_of(id)
                .iter()
                .filter(|&&c| !d.tag_name(c).is_empty())
                .count()
        })
    })
    .unwrap_or(0);
    Ok(JsValue::from(count as i32))
}

fn elem_first_element_child_get(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::null());
    };
    let found = with_bridge(|bridge| {
        bridge.with_document(|d| {
            d.children_of(id)
                .iter()
                .copied()
                .find(|&c| !d.tag_name(c).is_empty())
        })
    });
    match found {
        Some(Some(cid)) => element_value(ctx, cid),
        _ => Ok(JsValue::null()),
    }
}

fn elem_last_element_child_get(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::null());
    };
    let found = with_bridge(|bridge| {
        bridge.with_document(|d| {
            d.children_of(id)
                .iter()
                .rev()
                .copied()
                .find(|&c| !d.tag_name(c).is_empty())
        })
    });
    match found {
        Some(Some(cid)) => element_value(ctx, cid),
        _ => Ok(JsValue::null()),
    }
}

fn elem_first_child_get(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::null());
    };
    let found = with_bridge(|bridge| bridge.with_document(|d| d.children_of(id).first().copied()));
    match found {
        Some(Some(cid)) => element_value(ctx, cid),
        _ => Ok(JsValue::null()),
    }
}

fn elem_last_child_get(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::null());
    };
    let found = with_bridge(|bridge| bridge.with_document(|d| d.children_of(id).last().copied()));
    match found {
        Some(Some(cid)) => element_value(ctx, cid),
        _ => Ok(JsValue::null()),
    }
}

fn elem_next_element_sibling_get(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::null());
    };
    let found = with_bridge(|bridge| {
        bridge.with_document(|d| {
            let pid = d.parent_of(id)?;
            let kids = d.children_of(pid);
            let pos = kids.iter().position(|&c| c == id)?;
            kids[pos + 1..]
                .iter()
                .copied()
                .find(|&c| !d.tag_name(c).is_empty())
        })
    });
    match found {
        Some(Some(cid)) => element_value(ctx, cid),
        _ => Ok(JsValue::null()),
    }
}

fn elem_prev_element_sibling_get(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::null());
    };
    let found = with_bridge(|bridge| {
        bridge.with_document(|d| {
            let pid = d.parent_of(id)?;
            let kids = d.children_of(pid);
            let pos = kids.iter().position(|&c| c == id)?;
            kids[..pos]
                .iter()
                .rev()
                .copied()
                .find(|&c| !d.tag_name(c).is_empty())
        })
    });
    match found {
        Some(Some(cid)) => element_value(ctx, cid),
        _ => Ok(JsValue::null()),
    }
}

fn elem_get_elements_by_tag_name(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(root) = node_id_of(this, ctx) else {
        return wrap_node_list(Vec::new(), ctx);
    };
    let Some(tag) = arg_string(args, 0).filter(|s| !s.is_empty()) else {
        return wrap_node_list(Vec::new(), ctx);
    };
    let wildcard = tag == "*";
    let ids = with_bridge(|bridge| {
        bridge.with_document(|d| {
            fn walk(d: &Document, id: NodeId, tag: &str, wildcard: bool, out: &mut Vec<NodeId>) {
                for &c in d.children_of(id) {
                    let t = d.tag_name(c);
                    if !t.is_empty() && (wildcard || t.eq_ignore_ascii_case(tag)) {
                        out.push(c);
                    }
                    walk(d, c, tag, wildcard, out);
                }
            }
            let mut out = Vec::new();
            walk(d, root, &tag, wildcard, &mut out);
            out
        })
    })
    .unwrap_or_default();
    let mut values = Vec::with_capacity(ids.len());
    for id in ids {
        values.push(element_value(ctx, id)?);
    }
    wrap_node_list(values, ctx)
}

fn elem_get_elements_by_class_name(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(root) = node_id_of(this, ctx) else {
        return wrap_node_list(Vec::new(), ctx);
    };
    let wanted: Vec<String> = arg_string(args, 0)
        .map(|s| s.split_whitespace().map(str::to_owned).collect())
        .unwrap_or_default();
    if wanted.is_empty() {
        return wrap_node_list(Vec::new(), ctx);
    }
    let ids = with_bridge(|bridge| {
        bridge.with_document(|d| {
            fn walk(d: &Document, id: NodeId, wanted: &[String], out: &mut Vec<NodeId>) {
                for &c in d.children_of(id) {
                    if let Some(cls) = d.get_attr(c, "class") {
                        if wanted
                            .iter()
                            .all(|w| cls.split_whitespace().any(|t| t == w.as_str()))
                        {
                            out.push(c);
                        }
                    }
                    walk(d, c, wanted, out);
                }
            }
            let mut out = Vec::new();
            walk(d, root, &wanted, &mut out);
            out
        })
    })
    .unwrap_or_default();
    let mut values = Vec::with_capacity(ids.len());
    for id in ids {
        values.push(element_value(ctx, id)?);
    }
    wrap_node_list(values, ctx)
}

fn elem_query_selector(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(root) = node_id_of(this, ctx) else {
        return Ok(JsValue::null());
    };
    let Some(selector) = arg_string(args, 0) else {
        return Ok(JsValue::null());
    };
    let found =
        with_bridge(|bridge| bridge.with_document(|d| query_selector_scoped(d, root, &selector)));
    match found {
        Some(Some(id)) => element_value(ctx, id),
        _ => Ok(JsValue::null()),
    }
}

fn elem_query_selector_all(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(root) = node_id_of(this, ctx) else {
        return wrap_node_list(Vec::new(), ctx);
    };
    let ids = arg_string(args, 0)
        .and_then(|selector| {
            with_bridge(|bridge| {
                bridge.with_document(|d| query_selector_all_scoped(d, root, &selector))
            })
        })
        .unwrap_or_default();
    let mut values = Vec::with_capacity(ids.len());
    for id in ids {
        values.push(element_value(ctx, id)?);
    }
    wrap_node_list(values, ctx)
}

fn is_descendant_of(d: &Document, node: NodeId, ancestor: NodeId) -> bool {
    let mut cur = d.parent_of(node);
    for _ in 0..256 {
        let Some(p) = cur else {
            return false;
        };
        if p == ancestor {
            return true;
        }
        cur = d.parent_of(p);
    }
    false
}

fn elem_matches(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::from(false));
    };
    let Some(selector) = arg_string(args, 0) else {
        return Ok(JsValue::from(false));
    };
    let hit = with_bridge(|bridge| {
        bridge.with_document(|d| query_selector_all(d, &selector).contains(&id))
    })
    .unwrap_or(false);
    Ok(JsValue::from(hit))
}

fn elem_closest(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::null());
    };
    let Some(selector) = arg_string(args, 0) else {
        return Ok(JsValue::null());
    };
    let found = with_bridge(|bridge| {
        bridge.with_document(|d| {
            let matching = query_selector_all(d, &selector);
            let mut cur = Some(id);
            for _ in 0..256 {
                let nid = cur?;
                if matching.contains(&nid) {
                    return Some(nid);
                }
                cur = d.parent_of(nid);
            }
            None
        })
    });
    match found {
        Some(Some(cid)) => element_value(ctx, cid),
        _ => Ok(JsValue::null()),
    }
}

fn elem_contains(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::from(false));
    };
    let Some(other) = args.first().and_then(|v| node_id_of(v, ctx)) else {
        return Ok(JsValue::from(false));
    };
    let hit = with_bridge(|bridge| {
        bridge.with_document(|d| other == id || is_descendant_of(d, other, id))
    })
    .unwrap_or(false);
    Ok(JsValue::from(hit))
}

fn elem_noop(
    _this: &JsValue,
    _args: &[JsValue],
    _ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    Ok(JsValue::undefined())
}

/// Resolved border-box rect for a JS element wrapper, or `[0; 4]`.
fn layout_rect_of(this: &JsValue, ctx: &mut boa_engine::Context) -> [f32; 4] {
    let Some(id) = node_id_of(this, ctx) else {
        return [0.0; 4];
    };
    with_bridge(|b| b.layout_rect(id as u64))
        .flatten()
        .unwrap_or([0.0; 4])
}

fn layout_metric(this: &JsValue, idx: usize, ctx: &mut boa_engine::Context) -> JsValue {
    let r = layout_rect_of(this, ctx);
    let v = r.get(idx).copied().unwrap_or(0.0);
    JsValue::from(f64::from(v))
}

macro_rules! elem_metric_getter {
    ($name:ident, $idx:expr) => {
        fn $name(
            this: &JsValue,
            _args: &[JsValue],
            ctx: &mut boa_engine::Context,
        ) -> JsResult<JsValue> {
            Ok(layout_metric(this, $idx, ctx))
        }
    };
}
elem_metric_getter!(elem_client_width_get, 2);
elem_metric_getter!(elem_client_height_get, 3);
elem_metric_getter!(elem_offset_width_get, 2);
elem_metric_getter!(elem_offset_height_get, 3);
elem_metric_getter!(elem_offset_left_get, 0);
elem_metric_getter!(elem_offset_top_get, 1);
elem_metric_getter!(elem_scroll_width_get, 2);
elem_metric_getter!(elem_scroll_height_get, 3);

fn make_dom_rect(
    ctx: &mut boa_engine::Context,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
) -> JsValue {
    let x = f64::from(x);
    let y = f64::from(y);
    let width = f64::from(width);
    let height = f64::from(height);
    let rect = ObjectInitializer::new(ctx)
        .property(js_string!("top"), y, Attribute::all())
        .property(js_string!("left"), x, Attribute::all())
        .property(js_string!("right"), x + width, Attribute::all())
        .property(js_string!("bottom"), y + height, Attribute::all())
        .property(js_string!("width"), width, Attribute::all())
        .property(js_string!("height"), height, Attribute::all())
        .property(js_string!("x"), x, Attribute::all())
        .property(js_string!("y"), y, Attribute::all())
        .build();
    JsValue::from(rect)
}

fn elem_get_client_rects(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let r = layout_rect_of(this, ctx);
    let arr = boa_engine::object::builtins::JsArray::new(ctx)?;
    if r[2] > 0.0 || r[3] > 0.0 {
        let rect = make_dom_rect(ctx, r[0], r[1], r[2], r[3]);
        arr.push(rect, ctx)?;
    }
    Ok(JsValue::from(arr))
}

fn elem_attach_shadow(
    this: &JsValue,
    _args: &[JsValue],
    _ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    Ok(this.clone())
}

fn elem_get_bounding_client_rect(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let r = layout_rect_of(this, ctx);
    Ok(make_dom_rect(ctx, r[0], r[1], r[2], r[3]))
}

fn elem_children_get(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return wrap_node_list(Vec::new(), ctx);
    };
    let kids = with_bridge(|bridge| {
        bridge.with_document(|d| {
            d.children_of(id)
                .iter()
                .copied()
                .filter(|&c| !d.tag_name(c).is_empty())
                .collect::<Vec<_>>()
        })
    })
    .unwrap_or_default();
    let mut vals = Vec::with_capacity(kids.len());
    for cid in kids {
        vals.push(element_value(ctx, cid)?);
    }
    wrap_node_list(vals, ctx)
}

fn style_css_text_get(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::from(js_string!("")));
    };
    let css = with_bridge(|bridge| {
        bridge.with_document(|d| d.get_attr(id, "style").unwrap_or("").to_owned())
    })
    .unwrap_or_default();
    Ok(JsValue::from(js_string!(css)))
}

fn style_css_text_set(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::undefined());
    };
    let value = arg_dom_string(args, 0, ctx);
    let _ = with_bridge(|bridge| bridge.with_document(|d| d.set_attr(id, "style", &value)));
    Ok(JsValue::undefined())
}

fn parse_inline_decls(css: &str) -> Vec<(String, String)> {
    css.split(';')
        .filter_map(|part| {
            let (k, v) = part.split_once(':')?;
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().to_owned();
            if key.is_empty() {
                None
            } else {
                Some((key, val))
            }
        })
        .collect()
}

fn style_get_property(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::from(js_string!("")));
    };
    let Some(prop) = arg_string(args, 0).map(|s| s.trim().to_ascii_lowercase()) else {
        return Ok(JsValue::from(js_string!("")));
    };
    let css = with_bridge(|bridge| {
        bridge.with_document(|d| d.get_attr(id, "style").unwrap_or("").to_owned())
    })
    .unwrap_or_default();
    let val = parse_inline_decls(&css)
        .into_iter()
        .rev()
        .find(|(k, _)| k == &prop)
        .map(|(_, v)| v)
        .unwrap_or_default();
    Ok(JsValue::from(js_string!(val)))
}

fn style_get_property_priority(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::from(js_string!("")));
    };
    let Some(prop) = arg_string(args, 0).map(|s| s.trim().to_ascii_lowercase()) else {
        return Ok(JsValue::from(js_string!("")));
    };
    let css = with_bridge(|bridge| {
        bridge.with_document(|d| d.get_attr(id, "style").unwrap_or("").to_owned())
    })
    .unwrap_or_default();
    let val = parse_inline_decls(&css)
        .into_iter()
        .rev()
        .find(|(k, _)| k == &prop)
        .map(|(_, v)| v)
        .unwrap_or_default();
    let prio = if val.trim_end().to_ascii_lowercase().ends_with("!important") {
        "important"
    } else {
        ""
    };
    Ok(JsValue::from(js_string!(prio)))
}

fn style_set_property(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::undefined());
    };
    let Some(prop) = arg_string(args, 0).map(|s| s.trim().to_ascii_lowercase()) else {
        return Ok(JsValue::undefined());
    };
    let value = arg_dom_string(args, 1, ctx);
    let priority = arg_string(args, 2).unwrap_or_default();
    let _ = with_bridge(|bridge| {
        bridge.with_document(|d| {
            let current = d.get_attr(id, "style").unwrap_or("");
            let mut decls = parse_inline_decls(current);
            decls.retain(|(k, _)| k != &prop);
            if !value.trim().is_empty() {
                let mut v = value.trim().to_owned();
                if priority.trim().eq_ignore_ascii_case("important") {
                    v.push_str(" !important");
                }
                decls.push((prop, v));
            }
            let joined: String = decls
                .into_iter()
                .map(|(k, v)| format!("{k}: {v}"))
                .collect::<Vec<_>>()
                .join("; ");
            d.set_attr(id, "style", &joined);
        })
    });
    Ok(JsValue::undefined())
}

fn style_remove_property(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::from(js_string!("")));
    };
    let Some(prop) = arg_string(args, 0).map(|s| s.trim().to_ascii_lowercase()) else {
        return Ok(JsValue::from(js_string!("")));
    };
    let removed = with_bridge(|bridge| {
        bridge.with_document(|d| {
            let current = d.get_attr(id, "style").unwrap_or("");
            let mut decls = parse_inline_decls(current);
            let old = decls
                .iter()
                .rev()
                .find(|(k, _)| k == &prop)
                .map(|(_, v)| v.clone())
                .unwrap_or_default();
            decls.retain(|(k, _)| k != &prop);
            let joined: String = decls
                .into_iter()
                .map(|(k, v)| format!("{k}: {v}"))
                .collect::<Vec<_>>()
                .join("; ");
            d.set_attr(id, "style", &joined);
            old
        })
    })
    .unwrap_or_default();
    Ok(JsValue::from(js_string!(removed)))
}

fn elem_id_get(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::from(js_string!("")));
    };
    let val = with_bridge(|bridge| {
        bridge.with_document(|d| d.get_attr(id, "id").unwrap_or("").to_owned())
    })
    .unwrap_or_default();
    Ok(JsValue::from(js_string!(val)))
}

fn elem_id_set(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::undefined());
    };
    let value = arg_dom_string(args, 0, ctx);
    let _ = with_bridge(|bridge| bridge.with_document(|d| d.set_attr(id, "id", &value)));
    Ok(JsValue::undefined())
}

fn elem_class_name_get(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::from(js_string!("")));
    };
    let val = with_bridge(|bridge| {
        bridge.with_document(|d| d.get_attr(id, "class").unwrap_or("").to_owned())
    })
    .unwrap_or_default();
    Ok(JsValue::from(js_string!(val)))
}

fn elem_class_name_set(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::undefined());
    };
    let value = arg_dom_string(args, 0, ctx);
    let _ = with_bridge(|bridge| bridge.with_document(|d| d.set_attr(id, "class", &value)));
    Ok(JsValue::undefined())
}

fn elem_node_value_get(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::null());
    };
    let val =
        with_bridge(|bridge| bridge.with_document(|d| d.node_data_text(id).map(str::to_owned)))
            .flatten();
    Ok(match val {
        Some(t) => JsValue::from(js_string!(t)),
        None => JsValue::null(),
    })
}

fn elem_node_value_set(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::undefined());
    };
    let text = args
        .first()
        .filter(|v| !v.is_null() && !v.is_undefined())
        .and_then(|v| v.to_string(ctx).ok())
        .map(|s| s.to_std_string_escaped())
        .unwrap_or_default();
    let _ = with_bridge(|bridge| {
        bridge.with_document(|d| {
            if d.node_data_text(id).is_some() {
                d.set_text_content(id, &text);
            }
        })
    });
    Ok(JsValue::undefined())
}

fn elem_char_data_length_get(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::from(0_i32));
    };
    let len = with_bridge(|bridge| {
        bridge.with_document(|d| {
            d.node_data_text(id)
                .map(|t| t.encode_utf16().count() as i32)
                .unwrap_or(0)
        })
    })
    .unwrap_or(0);
    Ok(JsValue::from(len))
}

/// `textContent` getter (B2/D5): live read from the bridged
/// document via the wrapper's `__nodeId` marker.
fn elem_text_get(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::from(js_string!("")));
    };
    let text = with_bridge(|bridge| {
        bridge.with_document(|d| {
            if let Some(t) = d.node_data_text(id) {
                t.to_owned()
            } else {
                d.text_content(id)
            }
        })
    })
    .unwrap_or_default();
    Ok(JsValue::from(js_string!(text)))
}

/// `textContent` setter (B2/D5): writes through to the bridged
/// document (`set_text_content` bumps version, clears children,
/// installs one text node) so host-side find/layout see the
/// mutation after eval adoption.
fn elem_text_set(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::undefined());
    };
    let value = arg_dom_string(args, 0, ctx);
    let _ = with_bridge(|bridge| {
        let css = bridge.with_document(|d| {
            d.set_text_content(id, &value);
            if d.tag_name(id).eq_ignore_ascii_case("style") && is_in_document_tree(d, id) {
                Some(value.clone())
            } else {
                None
            }
        });
        if let Some(css) = css {
            bridge.push_dynamic_css(css);
        }
    });
    Ok(JsValue::undefined())
}

fn classlist_contains(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let owner = node_id_of(this, ctx).unwrap_or(0);
    let token = arg_string(args, 0).unwrap_or_default();
    let found = with_bridge(|bridge| {
        bridge.with_document(|d| {
            d.get_attr(owner, "class")
                .map(|cls| cls.split_whitespace().any(|c| c == token))
                .unwrap_or(false)
        })
    });
    Ok(JsValue::from(found.unwrap_or(false)))
}

fn classlist_owner(this: &JsValue, ctx: &mut boa_engine::Context) -> NodeId {
    node_id_of(this, ctx).unwrap_or(0)
}

fn classlist_mutate(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
    op: &str,
) -> JsResult<JsValue> {
    let owner = classlist_owner(this, ctx);
    let token = arg_string(args, 0).unwrap_or_default();
    let _ = with_bridge(|bridge| {
        bridge.with_document(|d| {
            // Single-pass borrowed rewrite (B2 perf): scan the current
            // class attribute in place, emitting kept tokens into one
            // fresh String. No Vec<String> (one heap alloc per token),
            // no owned copy of the current value, no join allocation.
            // Token order, duplicate handling, and the final
            // single-space join match the previous collect+join path
            // byte-for-byte, including the empty-token edge cases
            // (add pushes "" as its own token; toggle of "" etc.).
            let current = d.get_attr(owner, "class").unwrap_or("");
            let present = current.split_whitespace().any(|c| c == token);
            let mut next = String::with_capacity(current.len() + token.len() + 1);
            let mut first = true;
            let push_token = |next: &mut String, first: &mut bool, tok: &str| {
                if !*first {
                    next.push(' ');
                }
                *first = false;
                next.push_str(tok);
            };
            for tok in current.split_whitespace() {
                let drop_tok = tok == token && matches!(op, "remove" | "toggle") && present;
                if !drop_tok {
                    push_token(&mut next, &mut first, tok);
                }
            }
            match op {
                "add" => {
                    if !present {
                        push_token(&mut next, &mut first, &token);
                    }
                }
                "toggle" => {
                    if !present {
                        push_token(&mut next, &mut first, &token);
                    }
                }
                _ => {}
            }
            d.set_attr(owner, "class", &next);
        })
    });
    Ok(JsValue::undefined())
}

fn classlist_add(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    classlist_mutate(this, args, ctx, "add")
}

fn classlist_remove(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    classlist_mutate(this, args, ctx, "remove")
}

fn classlist_toggle(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    classlist_mutate(this, args, ctx, "toggle")
}

/// Serialize a subtree to HTML (innerHTML/outerHTML getter backing).
fn serialize_html(doc: &feather_dom::Document, id: NodeId, out: &mut String) {
    use feather_dom::NodeData;
    let Ok(node) = doc.node(id) else { return };
    match &node.data {
        NodeData::Text(txt) => {
            for ch in txt.chars() {
                match ch {
                    '&' => out.push_str("&amp;"),
                    '<' => out.push_str("&lt;"),
                    '>' => out.push_str("&gt;"),
                    _ => out.push(ch),
                }
            }
        }
        NodeData::Comment(c) => {
            out.push_str("<!--");
            out.push_str(c);
            out.push_str("-->");
        }
        NodeData::Element(el) => {
            out.push('<');
            out.push_str(&el.tag);
            for (name, value) in &el.attrs {
                out.push(' ');
                out.push_str(name);
                out.push_str("=\"");
                out.push_str(&value.replace('"', "&quot;"));
                out.push('"');
            }
            out.push('>');
            let void = matches!(
                el.tag.to_ascii_lowercase().as_str(),
                "area"
                    | "base"
                    | "br"
                    | "col"
                    | "embed"
                    | "hr"
                    | "img"
                    | "input"
                    | "link"
                    | "meta"
                    | "param"
                    | "source"
                    | "track"
                    | "wbr"
            );
            if !void {
                for &child in &node.children {
                    serialize_html(doc, child, out);
                }
                out.push_str("</");
                out.push_str(&el.tag);
                out.push('>');
            }
        }
        NodeData::Document | NodeData::Doctype(_) => {
            for &child in &node.children {
                serialize_html(doc, child, out);
            }
        }
    }
}

fn elem_inner_html_get(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::from(js_string!("")));
    };
    let html = with_bridge(|bridge| {
        bridge.with_document(|d| {
            let mut out = String::new();
            for &child in d.children_of(id) {
                serialize_html(d, child, &mut out);
            }
            out
        })
    })
    .unwrap_or_default();
    Ok(JsValue::from(js_string!(html)))
}

fn elem_outer_html_get(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::from(js_string!("")));
    };
    let html = with_bridge(|bridge| {
        bridge.with_document(|d| {
            let mut out = String::new();
            serialize_html(d, id, &mut out);
            out
        })
    })
    .unwrap_or_default();
    Ok(JsValue::from(js_string!(html)))
}

/// Parse an HTML fragment into `parent` (used by innerHTML setter and
/// insertAdjacentHTML). Fragment parsing via the full parser into a
/// scratch doc, then transplanting body children (the parser implies
/// html/head/body; fragment content lands in body for element input,
/// or as bare nodes for text-only input — both handled by taking the
/// first non-html subtree children when present).
fn parse_fragment_into(doc: &mut feather_dom::Document, parent: NodeId, html: &str) -> bool {
    if html.trim().is_empty() {
        return true;
    }
    let mut scratch = feather_dom::Document::new();
    if feather_html::Parser::new()
        .parse(html, &mut scratch)
        .is_err()
    {
        return false;
    }
    // Collect transplant roots: body children if a body exists,
    // else document children (text/comments).
    let mut roots: Vec<NodeId> = Vec::new();
    let body = scratch.find_first_by_tag("body");
    match body {
        Some(b) => roots.extend(scratch.children_of(b).iter().copied()),
        None => roots.extend(scratch.children_of(scratch.document_node()).iter().copied()),
    }
    if roots.is_empty() {
        // Fallback: html element children minus head.
        if let Some(html_el) = scratch.find_first_by_tag("html") {
            for &c in scratch.children_of(html_el) {
                if !scratch.tag_name(c).eq_ignore_ascii_case("head") {
                    roots.push(c);
                }
            }
        }
    }
    // Transplant: clone each root subtree into the live document.
    // (clone_subtree_into needs same-doc ids; scratch ids differ, so
    // walk manually copying data.)
    fn copy_into(
        src: &feather_dom::Document,
        dst: &mut feather_dom::Document,
        src_id: NodeId,
        dst_parent: NodeId,
    ) -> Option<NodeId> {
        use feather_dom::NodeData;
        let node = src.node(src_id).ok()?.clone();
        let new_id = match &node.data {
            NodeData::Text(txt) => dst.append_text(dst_parent, txt).ok()?,
            NodeData::Element(el) => dst
                .append_element(dst_parent, el.tag.clone(), el.attrs.clone())
                .ok()?,
            NodeData::Comment(c) => dst
                .append_child(dst_parent, NodeData::Comment(c.clone()))
                .ok()?,
            NodeData::Document | NodeData::Doctype(_) => return None,
        };
        for &child in &node.children {
            let _ = copy_into(src, dst, child, new_id);
        }
        Some(new_id)
    }
    let mut any = false;
    for root in roots {
        if copy_into(&scratch, doc, root, parent).is_some() {
            any = true;
        }
    }
    any
}

fn elem_sheet_get(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::null());
    };
    let is_sheet = with_bridge(|bridge| {
        bridge.with_document(|d| {
            let rel = d.get_attr(id, "rel").unwrap_or("").to_ascii_lowercase();
            let href = d.get_attr(id, "href").unwrap_or("");
            rel.split_whitespace().any(|t| t == "stylesheet") && !href.trim().is_empty()
        })
    })
    .unwrap_or(false);
    if !is_sheet {
        return Ok(JsValue::null());
    }
    Ok(JsValue::from(ObjectInitializer::new(ctx).build()))
}

fn elem_inner_html_set(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::undefined());
    };
    let html = arg_dom_string(args, 0, ctx);
    let _ = with_bridge(|bridge| {
        bridge.with_document(|d| {
            d.clear_children(id);
            if !html.is_empty() {
                parse_fragment_into(d, id, &html);
            }
        })
    });
    Ok(JsValue::undefined())
}

fn elem_insert_adjacent_html(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::undefined());
    };
    let position = arg_string(args, 0).unwrap_or_default().to_ascii_lowercase();
    let html = arg_dom_string(args, 1, ctx);
    if html.trim().is_empty() {
        return Ok(JsValue::undefined());
    }
    let _ = with_bridge(|bridge| {
        bridge.with_document(|d| match position.as_str() {
            "afterbegin" => {
                // Prepend: parse into temp holder then move before
                // first child. Simplified: append then reorder is
                // complex here; parse directly then rotate children.
                let before_len = d.children_of(id).len();
                let _ = before_len;
                parse_fragment_into(d, id, &html);
                // Rotate: new nodes are at the end; move them first.
                let kids: Vec<NodeId> = d.children_of(id).to_vec();
                let added = kids.len().saturating_sub(before_len);
                if added > 0 && added < kids.len() {
                    let tail: Vec<NodeId> = kids[kids.len() - added..].to_vec();
                    let head: Vec<NodeId> = kids[..kids.len() - added].to_vec();
                    let mut reordered = tail;
                    reordered.extend(head);
                    d.set_children_order(id, reordered);
                }
            }
            "beforeend" | "" => {
                parse_fragment_into(d, id, &html);
            }
            "beforebegin" => {
                if let Some(parent) = d.parent_of(id) {
                    // Insert before id under parent.
                    let mut holder_ok = false;
                    // Parse into parent tail then move before id.
                    let before: Vec<NodeId> = d.children_of(parent).to_vec();
                    if parse_fragment_into(d, parent, &html) {
                        holder_ok = true;
                        let after: Vec<NodeId> = d.children_of(parent).to_vec();
                        let mut fresh: Vec<NodeId> = after
                            .iter()
                            .copied()
                            .filter(|c| !before.contains(c))
                            .collect();
                        let mut kept: Vec<NodeId> = before.clone();
                        if let Some(pos) = kept.iter().position(|c| *c == id) {
                            for (i, f) in fresh.drain(..).enumerate() {
                                kept.insert(pos + i, f);
                            }
                        } else {
                            kept.extend(fresh);
                        }
                        d.set_children_order(parent, kept);
                    }
                    let _ = holder_ok;
                }
            }
            "afterend" => {
                if let Some(parent) = d.parent_of(id) {
                    let before: Vec<NodeId> = d.children_of(parent).to_vec();
                    if parse_fragment_into(d, parent, &html) {
                        let after: Vec<NodeId> = d.children_of(parent).to_vec();
                        let mut fresh: Vec<NodeId> = after
                            .iter()
                            .copied()
                            .filter(|c| !before.contains(c))
                            .collect();
                        let mut kept: Vec<NodeId> = before.clone();
                        if let Some(pos) = kept.iter().position(|c| *c == id) {
                            for (i, f) in fresh.drain(..).enumerate() {
                                kept.insert(pos + 1 + i, f);
                            }
                        } else {
                            kept.extend(fresh);
                        }
                        d.set_children_order(parent, kept);
                    }
                }
            }
            _ => {}
        })
    });
    Ok(JsValue::undefined())
}

/// Whether `id` is connected under the real document tree (not a
/// detached staging child directly under `document_node()` created by
/// `createElement`).
fn is_in_document_tree(d: &feather_dom::Document, id: NodeId) -> bool {
    let root = d.document_node();
    let mut cur = d.parent_of(id);
    if cur == Some(root) {
        return false;
    }
    let mut hops = 0usize;
    while let Some(n) = cur {
        if n == root {
            return true;
        }
        hops += 1;
        if hops > 4096 {
            break;
        }
        cur = d.parent_of(n);
    }
    false
}

/// Kick off async fetch/eval for dynamically inserted or updated
/// `<script src="...">` and `<link rel="stylesheet" href="...">` nodes.
fn maybe_trigger_dynamic_resource(
    ctx: &mut boa_engine::Context,
    id: NodeId,
    el_val: Option<&JsValue>,
) {
    let info = with_bridge(|bridge| {
        bridge.with_document(|d| {
            let tag = d.tag_name(id);
            if tag.eq_ignore_ascii_case("script") {
                if !is_in_document_tree(d, id) {
                    return None;
                }
                let src = d.get_attr(id, "src").unwrap_or("").trim().to_owned();
                if src.is_empty() {
                    return None;
                }
                let ty = d.get_attr(id, "type").unwrap_or("").to_owned();
                Some(("__featherLoadDynamicScript", src, ty))
            } else if tag.eq_ignore_ascii_case("link") {
                if !is_in_document_tree(d, id) {
                    return None;
                }
                let href = d.get_attr(id, "href").unwrap_or("").trim().to_owned();
                if href.is_empty() {
                    return None;
                }
                let rel = d.get_attr(id, "rel").unwrap_or("").to_owned();
                if !rel
                    .split_ascii_whitespace()
                    .any(|t| t.eq_ignore_ascii_case("stylesheet"))
                {
                    return None;
                }
                Some(("__featherLoadDynamicLink", href, rel))
            } else if tag.eq_ignore_ascii_case("style") {
                if !is_in_document_tree(d, id) {
                    return None;
                }
                let css = d.text_content(id);
                if !css.trim().is_empty() {
                    bridge.push_dynamic_css(css);
                }
                None
            } else {
                None
            }
        })
    })
    .flatten();
    let Some((fn_name, url, meta)) = info else {
        return;
    };
    let Ok(func_val) = ctx.global_object().get(js_string!(fn_name), ctx) else {
        return;
    };
    let Some(func) = func_val.as_object() else {
        return;
    };
    let el_arg = el_val.cloned().unwrap_or_else(JsValue::null);
    let _ = func.call(
        &JsValue::undefined(),
        &[
            el_arg,
            JsValue::from(js_string!(id.to_string())),
            JsValue::from(js_string!(url)),
            JsValue::from(js_string!(meta)),
        ],
        ctx,
    );
}

fn maybe_notify_ce_connected(ctx: &mut boa_engine::Context, el_val: Option<&JsValue>) {
    let Some(val) = el_val else {
        return;
    };
    if !val.is_object() {
        return;
    }
    let Ok(func_val) = ctx
        .global_object()
        .get(js_string!("__featherNotifyCEConnected"), ctx)
    else {
        return;
    };
    let Some(func) = func_val.as_object() else {
        return;
    };
    let _ = func.call(&JsValue::undefined(), std::slice::from_ref(val), ctx);
}

fn insert_dom_child(
    ctx: &mut boa_engine::Context,
    parent: NodeId,
    child: NodeId,
    child_js: &JsValue,
    reference: Option<NodeId>,
) -> bool {
    let is_frag =
        with_bridge(|bridge| bridge.with_document(|d| d.tag_name(child) == "#document-fragment"))
            .unwrap_or(false);
    if is_frag {
        let moved = with_bridge(|bridge| {
            bridge.with_document(|d| {
                if d.node(parent).is_err() || d.node(child).is_err() {
                    return None;
                }
                if let Some(r) = reference {
                    if d.parent_of(r) != Some(parent) {
                        return None;
                    }
                }
                let kids = d.children_of(child).to_vec();
                for &k in &kids {
                    if !d.insert_before(parent, k, reference) {
                        return None;
                    }
                }
                Some(kids)
            })
        });
        let Some(Some(kids)) = moved else {
            return false;
        };
        for k in kids {
            if let Ok(k_val) = element_value(ctx, k) {
                maybe_trigger_dynamic_resource(ctx, k, Some(&k_val));
                maybe_notify_ce_connected(ctx, Some(&k_val));
            }
        }
        return true;
    }
    let ok =
        with_bridge(|bridge| bridge.with_document(|d| d.insert_before(parent, child, reference)));
    if ok.unwrap_or(false) {
        maybe_trigger_dynamic_resource(ctx, child, Some(child_js));
        maybe_notify_ce_connected(ctx, Some(child_js));
        true
    } else {
        false
    }
}

fn elem_insert_before(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let parent = node_id_of(this, ctx);
    let child = args.first().and_then(|v| node_id_of(v, ctx));
    let reference = if args.len() > 1 && !args[1].is_null() && !args[1].is_undefined() {
        node_id_of(&args[1], ctx)
    } else {
        None
    };
    let (Some(parent), Some(child)) = (parent, child) else {
        return Err(JsNativeError::typ()
            .with_message("insertBefore needs a node")
            .into());
    };
    if insert_dom_child(ctx, parent, child, &args[0], reference) {
        Ok(args[0].clone())
    } else {
        Err(JsNativeError::typ()
            .with_message("insertBefore failed (cycle/stale)")
            .into())
    }
}

fn elem_remove_child(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let child = args.first().and_then(|v| node_id_of(v, ctx));
    let Some(child) = child else {
        return Err(JsNativeError::typ()
            .with_message("removeChild needs a node")
            .into());
    };
    let ok = with_bridge(|bridge| bridge.with_document(|d| d.remove_child(child)));
    if ok.unwrap_or(false) {
        Ok(args[0].clone())
    } else {
        Err(JsNativeError::typ()
            .with_message("removeChild failed (stale)")
            .into())
    }
}

fn elem_replace_child(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let parent = node_id_of(this, ctx);
    let new_child = args.first().and_then(|v| node_id_of(v, ctx));
    let old_child = args.get(1).and_then(|v| node_id_of(v, ctx));
    let (Some(parent), Some(new_child), Some(old_child)) = (parent, new_child, old_child) else {
        return Err(JsNativeError::typ()
            .with_message("replaceChild needs nodes")
            .into());
    };
    let ok = with_bridge(|bridge| {
        bridge.with_document(|d| {
            if d.insert_before(parent, new_child, Some(old_child)) {
                d.remove_child(old_child)
            } else {
                false
            }
        })
    });
    if ok.unwrap_or(false) {
        maybe_trigger_dynamic_resource(ctx, new_child, args.first());
        Ok(args[1].clone())
    } else {
        Err(JsNativeError::typ()
            .with_message("replaceChild failed")
            .into())
    }
}

fn elem_is_connected_get(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::from(false));
    };
    let connected = with_bridge(|bridge| {
        bridge.with_document(|d| {
            let root = d.document_node();
            let mut cur = Some(id);
            let mut hops = 0usize;
            while let Some(n) = cur {
                if n == root {
                    return true;
                }
                hops += 1;
                if hops > 4096 {
                    break;
                }
                cur = d.parent_of(n);
            }
            false
        })
    })
    .unwrap_or(false);
    Ok(JsValue::from(connected))
}

fn elem_toggle_attribute(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::from(false));
    };
    let Some(name) = arg_string(args, 0) else {
        return Ok(JsValue::from(false));
    };
    let force = args
        .get(1)
        .filter(|v| !v.is_undefined())
        .map(JsValue::to_boolean);
    let result = with_bridge(|bridge| {
        bridge.with_document(|d| {
            let has = d.get_attr(id, &name).is_some();
            let want = force.unwrap_or(!has);
            if want {
                if !has {
                    d.set_attr(id, &name, "");
                }
                true
            } else {
                if has {
                    d.remove_attr(id, &name);
                }
                false
            }
        })
    })
    .unwrap_or(false);
    Ok(JsValue::from(result))
}

fn elem_remove(
    this: &JsValue,
    _args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    if let Some(id) = node_id_of(this, ctx) {
        let _ = with_bridge(|bridge| bridge.with_document(|d| d.remove_child(id)));
    }
    Ok(JsValue::undefined())
}

fn resolve_dom_arg_nodes(
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> Vec<feather_dom::NodeId> {
    let mut out = Vec::with_capacity(args.len());
    for v in args {
        if let Some(nid) = node_id_of(v, ctx) {
            let expanded = with_bridge(|bridge| {
                bridge.with_document(|d| {
                    if d.tag_name(nid) == "#document-fragment" {
                        Some(d.children_of(nid).to_vec())
                    } else {
                        None
                    }
                })
            })
            .flatten();
            if let Some(kids) = expanded {
                out.extend(kids);
            } else {
                out.push(nid);
            }
        } else if !v.is_undefined() && !v.is_null() {
            let text = v
                .to_string(ctx)
                .map(|s| s.to_std_string_escaped())
                .unwrap_or_default();
            if let Some(Ok(tid)) = with_bridge(|bridge| {
                bridge.with_document(|d| {
                    let root = d.document_node();
                    let created = d.append_text(root, &text);
                    if let Ok(id) = created {
                        d.remove_child(id);
                    }
                    created
                })
            }) {
                out.push(tid);
            }
        }
    }
    out
}

fn elem_before(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::undefined());
    };
    let nodes = resolve_dom_arg_nodes(args, ctx);
    let _ = with_bridge(|bridge| {
        bridge.with_document(|d| {
            let Some(parent) = d.parent_of(id) else {
                return;
            };
            for nid in nodes {
                if nid != id {
                    d.insert_before(parent, nid, Some(id));
                }
            }
        })
    });
    Ok(JsValue::undefined())
}

fn elem_after(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::undefined());
    };
    let nodes = resolve_dom_arg_nodes(args, ctx);
    let _ = with_bridge(|bridge| {
        bridge.with_document(|d| {
            let Some(parent) = d.parent_of(id) else {
                return;
            };
            let next = {
                let kids = d.children_of(parent);
                kids.iter()
                    .position(|&k| k == id)
                    .and_then(|i| kids.get(i + 1).copied())
            };
            for nid in nodes {
                if nid != id {
                    d.insert_before(parent, nid, next);
                }
            }
        })
    });
    Ok(JsValue::undefined())
}

fn elem_replace_with(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::undefined());
    };
    let nodes = resolve_dom_arg_nodes(args, ctx);
    let _ = with_bridge(|bridge| {
        bridge.with_document(|d| {
            let Some(parent) = d.parent_of(id) else {
                return;
            };
            for nid in nodes {
                if nid != id {
                    d.insert_before(parent, nid, Some(id));
                }
            }
            d.remove_child(id);
        })
    });
    Ok(JsValue::undefined())
}

fn elem_append(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(parent) = node_id_of(this, ctx) else {
        return Ok(JsValue::undefined());
    };
    let nodes = resolve_dom_arg_nodes(args, ctx);
    let _ = with_bridge(|bridge| {
        bridge.with_document(|d| {
            for &nid in &nodes {
                d.insert_before(parent, nid, None);
            }
        })
    });
    for v in args {
        if let Some(nid) = node_id_of(v, ctx) {
            maybe_trigger_dynamic_resource(ctx, nid, Some(v));
        }
    }
    Ok(JsValue::undefined())
}

fn elem_prepend(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(parent) = node_id_of(this, ctx) else {
        return Ok(JsValue::undefined());
    };
    let nodes = resolve_dom_arg_nodes(args, ctx);
    let _ = with_bridge(|bridge| {
        bridge.with_document(|d| {
            let first = d.children_of(parent).first().copied();
            for &nid in &nodes {
                d.insert_before(parent, nid, first);
            }
        })
    });
    for v in args {
        if let Some(nid) = node_id_of(v, ctx) {
            maybe_trigger_dynamic_resource(ctx, nid, Some(v));
        }
    }
    Ok(JsValue::undefined())
}

fn elem_replace_children(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(parent) = node_id_of(this, ctx) else {
        return Ok(JsValue::undefined());
    };
    let nodes = resolve_dom_arg_nodes(args, ctx);
    let _ = with_bridge(|bridge| {
        bridge.with_document(|d| {
            let old: Vec<_> = d.children_of(parent).to_vec();
            for oid in old {
                d.remove_child(oid);
            }
            for &nid in &nodes {
                d.insert_before(parent, nid, None);
            }
        })
    });
    for v in args {
        if let Some(nid) = node_id_of(v, ctx) {
            maybe_trigger_dynamic_resource(ctx, nid, Some(v));
        }
    }
    Ok(JsValue::undefined())
}

fn elem_clone_node(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(id) = node_id_of(this, ctx) else {
        return Ok(JsValue::null());
    };
    let deep = args
        .first()
        .map(|v| v.as_boolean().unwrap_or(false))
        .unwrap_or(false);
    let cloned = with_bridge(|bridge| {
        bridge.with_document(|d| {
            // Clone under document node as detached staging, then the
            // caller appends (appendChild detaches anyway).
            let staging = d.document_node();
            if deep {
                d.clone_subtree_into(id, staging)
            } else {
                use feather_dom::NodeData;
                let node = d.node(id).ok()?.clone();
                match &node.data {
                    NodeData::Element(el) => d
                        .append_element(staging, el.tag.clone(), el.attrs.clone())
                        .ok(),
                    NodeData::Text(txt) => d.append_text(staging, txt).ok(),
                    _ => None,
                }
            }
        })
    })
    .flatten();
    match cloned {
        Some(new_id) => element_value(ctx, new_id),
        None => Ok(JsValue::null()),
    }
}

fn elem_append_child(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let parent = node_id_of(this, ctx);
    let child = args.first().and_then(|v| node_id_of(v, ctx));
    let (Some(parent), Some(child)) = (parent, child) else {
        return Err(JsNativeError::typ()
            .with_message("appendChild needs a node")
            .into());
    };
    if insert_dom_child(ctx, parent, child, &args[0], None) {
        Ok(args[0].clone())
    } else {
        Err(JsNativeError::typ()
            .with_message("appendChild failed (cycle/stale)")
            .into())
    }
}

fn elem_add_event_listener(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(target) = node_id_of(this, ctx) else {
        return Ok(JsValue::undefined());
    };
    let kind = arg_string(args, 0).unwrap_or_default();
    let Some(cb) = args.get(1).cloned() else {
        return Ok(JsValue::undefined());
    };
    let key = format!("el:{target}");
    if let Ok(func_val) = ctx
        .global_object()
        .get(js_string!("__featherAddListener"), ctx)
    {
        if let Some(func) = func_val.as_object() {
            let _ = func.call(
                &JsValue::undefined(),
                &[
                    JsValue::from(js_string!(key)),
                    JsValue::from(js_string!(kind)),
                    cb,
                ],
                ctx,
            );
        }
    }
    Ok(JsValue::undefined())
}

fn elem_remove_event_listener(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(target) = node_id_of(this, ctx) else {
        return Ok(JsValue::undefined());
    };
    let kind = arg_string(args, 0).unwrap_or_default();
    let Some(cb) = args.get(1).cloned() else {
        return Ok(JsValue::undefined());
    };
    let key = format!("el:{target}");
    if let Ok(func_val) = ctx
        .global_object()
        .get(js_string!("__featherRemoveListener"), ctx)
    {
        if let Some(func) = func_val.as_object() {
            let _ = func.call(
                &JsValue::undefined(),
                &[
                    JsValue::from(js_string!(key)),
                    JsValue::from(js_string!(kind)),
                    cb,
                ],
                ctx,
            );
        }
    }
    Ok(JsValue::undefined())
}

fn elem_dispatch_event(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut boa_engine::Context,
) -> JsResult<JsValue> {
    let Some(target) = node_id_of(this, ctx) else {
        return Ok(JsValue::from(true));
    };
    let evt = args.first().cloned().unwrap_or_else(JsValue::undefined);
    let key = format!("el:{target}");
    if let Ok(func_val) = ctx
        .global_object()
        .get(js_string!("__featherDispatchEvent"), ctx)
    {
        if let Some(func) = func_val.as_object() {
            return func.call(
                &JsValue::undefined(),
                &[JsValue::from(js_string!(key)), evt],
                ctx,
            );
        }
    }
    Ok(JsValue::from(true))
}

// ---- event dispatch (B3) ----

/// Dispatch a synthetic event of `kind` at `target` through the
/// capture/target/bubble machinery (FR-B3). Returns whether the
/// default action was prevented (`preventDefault()`).
pub fn dispatch_dom_event(bridge: &Arc<Mutex<DomBridge>>, target: NodeId, kind: &str) -> bool {
    let bridge_guard = bridge.lock().unwrap_or_else(|e| e.into_inner());
    let mut event = feather_dom::Event::new(kind.to_owned(), true);
    let _ = bridge_guard.with_document(|d| d.dispatch_event(target, &mut event));
    event.default_prevented
}

/// Selector engine for DOM queries (B2): supports comma lists
/// (`a, b`), descendant combinators (`div p`), child combinators
/// (`ul > li`), compound tag/id/classes (`div.foo.bar#baz`), and
/// attribute selectors (`[href]`, `input[type="text"]`, `[data-target~="a"]`).
enum AttrOp {
    Exists,
    Exact,
    Word,       // ~=
    DashPrefix, // |=
    Prefix,     // ^=
    Suffix,     // $=
    Substring,  // *=
}

struct CompoundSelector<'a> {
    tag: &'a str,
    classes: Vec<&'a str>,
    id: Option<&'a str>,
    attrs: Vec<(&'a str, AttrOp, &'a str, bool)>,
}

enum Combinator {
    Descendant,
    Child,
}

fn parse_attr_rhs(raw: &str) -> (&str, bool) {
    let rhs = raw.trim();
    if rhs.starts_with('"') || rhs.starts_with('\'') {
        let quote = rhs.as_bytes()[0] as char;
        let rest = &rhs[1..];
        if let Some(end_q) = rest.find(quote) {
            let val = &rest[..end_q];
            let flag = rest[end_q + 1..].trim();
            return (val, flag.eq_ignore_ascii_case("i"));
        }
        return (rhs.trim_matches('"').trim_matches('\''), false);
    }
    let mut parts = rhs.split_whitespace();
    let val = parts.next().unwrap_or("");
    let ci = parts.next().is_some_and(|f| f.eq_ignore_ascii_case("i"));
    (val, ci)
}

fn parse_compound(raw: &str) -> Option<CompoundSelector<'_>> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let bytes = s.as_bytes();
    let mut i = 0usize;
    let mut tag = "";
    let mut classes = Vec::new();
    let mut id = None;
    let mut attrs = Vec::new();
    if i < bytes.len() && !matches!(bytes[i], b'.' | b'#' | b'[') {
        let start = i;
        while i < bytes.len() && !matches!(bytes[i], b'.' | b'#' | b'[') {
            i += 1;
        }
        let t = s[start..i].trim();
        if !t.is_empty() && t != "*" {
            tag = t;
        }
    }
    while i < bytes.len() {
        match bytes[i] {
            b'.' => {
                i += 1;
                let start = i;
                while i < bytes.len() && !matches!(bytes[i], b'.' | b'#' | b'[') {
                    i += 1;
                }
                if i > start {
                    classes.push(&s[start..i]);
                }
            }
            b'#' => {
                i += 1;
                let start = i;
                while i < bytes.len() && !matches!(bytes[i], b'.' | b'#' | b'[') {
                    i += 1;
                }
                if i > start {
                    id = Some(&s[start..i]);
                }
            }
            b'[' => {
                i += 1;
                let start = i;
                while i < bytes.len() && bytes[i] != b']' {
                    i += 1;
                }
                let inner = s[start..i].trim();
                if i < bytes.len() {
                    i += 1;
                }
                if let Some((lhs, rhs)) = inner.split_once('=') {
                    let (key, op) = match lhs.as_bytes().last().copied() {
                        Some(b'~') => (lhs[..lhs.len() - 1].trim(), AttrOp::Word),
                        Some(b'|') => (lhs[..lhs.len() - 1].trim(), AttrOp::DashPrefix),
                        Some(b'^') => (lhs[..lhs.len() - 1].trim(), AttrOp::Prefix),
                        Some(b'$') => (lhs[..lhs.len() - 1].trim(), AttrOp::Suffix),
                        Some(b'*') => (lhs[..lhs.len() - 1].trim(), AttrOp::Substring),
                        _ => (lhs.trim(), AttrOp::Exact),
                    };
                    let (val, ci) = parse_attr_rhs(rhs);
                    if !key.is_empty() {
                        attrs.push((key, op, val, ci));
                    }
                } else if !inner.is_empty() {
                    attrs.push((inner, AttrOp::Exists, "", false));
                }
            }
            _ => i += 1,
        }
    }
    Some(CompoundSelector {
        tag,
        classes,
        id,
        attrs,
    })
}

fn attr_matches(actual: &str, op: &AttrOp, want: &str, ci: bool) -> bool {
    match op {
        AttrOp::Exists => true,
        AttrOp::Exact => {
            if ci {
                actual.eq_ignore_ascii_case(want)
            } else {
                actual == want
            }
        }
        AttrOp::Word => {
            !want.is_empty()
                && actual.split_whitespace().any(|tok| {
                    if ci {
                        tok.eq_ignore_ascii_case(want)
                    } else {
                        tok == want
                    }
                })
        }
        AttrOp::DashPrefix => {
            let eq = if ci {
                actual.eq_ignore_ascii_case(want)
            } else {
                actual == want
            };
            eq || (actual.len() > want.len()
                && actual.as_bytes().get(want.len()) == Some(&b'-')
                && actual.get(..want.len()).is_some_and(|pfx| {
                    if ci {
                        pfx.eq_ignore_ascii_case(want)
                    } else {
                        pfx == want
                    }
                }))
        }
        AttrOp::Prefix => {
            !want.is_empty()
                && if ci {
                    actual
                        .to_ascii_lowercase()
                        .starts_with(&want.to_ascii_lowercase())
                } else {
                    actual.starts_with(want)
                }
        }
        AttrOp::Suffix => {
            !want.is_empty()
                && if ci {
                    actual
                        .to_ascii_lowercase()
                        .ends_with(&want.to_ascii_lowercase())
                } else {
                    actual.ends_with(want)
                }
        }
        AttrOp::Substring => {
            !want.is_empty()
                && if ci {
                    actual
                        .to_ascii_lowercase()
                        .contains(&want.to_ascii_lowercase())
                } else {
                    actual.contains(want)
                }
        }
    }
}

fn matches_compound(doc: &Document, id: NodeId, sel: &CompoundSelector<'_>) -> bool {
    let tag = doc.tag_name(id);
    if tag.is_empty() {
        return false;
    }
    if !sel.tag.is_empty() && !tag.eq_ignore_ascii_case(sel.tag) {
        return false;
    }
    if let Some(id_sel) = sel.id {
        if doc.get_attr(id, "id") != Some(id_sel) {
            return false;
        }
    }
    for cls in &sel.classes {
        if !has_class(doc, id, cls) {
            return false;
        }
    }
    for (k, op, want, ci) in &sel.attrs {
        let Some(actual) = doc.get_attr(id, k) else {
            return false;
        };
        if !attr_matches(actual, op, want, *ci) {
            return false;
        }
    }
    true
}

fn parse_chain(selector: &str) -> Vec<(Combinator, CompoundSelector<'_>)> {
    let mut parts = Vec::new();
    let mut next_comb = Combinator::Descendant;
    let mut i = 0usize;
    let bytes = selector.as_bytes();
    let mut in_bracket = false;
    let mut start = 0usize;
    while i <= bytes.len() {
        let end = i == bytes.len();
        let ch = if end { 0 } else { bytes[i] };
        if !end && ch == b'[' {
            in_bracket = true;
            i += 1;
            continue;
        }
        if !end && ch == b']' {
            in_bracket = false;
            i += 1;
            continue;
        }
        if !in_bracket && (end || ch == b'>' || ch.is_ascii_whitespace()) {
            let token = selector[start..i].trim();
            if !token.is_empty() {
                if let Some(comp) = parse_compound(token) {
                    parts.push((next_comb, comp));
                    next_comb = Combinator::Descendant;
                }
            }
            if !end && ch == b'>' {
                next_comb = Combinator::Child;
            }
            i += 1;
            start = i;
            continue;
        }
        i += 1;
    }
    parts
}

fn matches_chain(doc: &Document, id: NodeId, chain: &[(Combinator, CompoundSelector<'_>)]) -> bool {
    let Some((comb, last)) = chain.last() else {
        return false;
    };
    if !matches_compound(doc, id, last) {
        return false;
    }
    let rest = &chain[..chain.len() - 1];
    if rest.is_empty() {
        return true;
    }
    match comb {
        Combinator::Child => match doc.parent_of(id) {
            Some(pid) => matches_chain(doc, pid, rest),
            None => false,
        },
        Combinator::Descendant => {
            let mut cur = doc.parent_of(id);
            while let Some(pid) = cur {
                if matches_chain(doc, pid, rest) {
                    return true;
                }
                cur = doc.parent_of(pid);
            }
            false
        }
    }
}

fn has_class(doc: &Document, id: NodeId, token: &str) -> bool {
    doc.get_attr(id, "class")
        .map(|cls| cls.split_whitespace().any(|c| c == token))
        .unwrap_or(false)
}

fn query_selector(doc: &Document, selector: &str) -> Option<NodeId> {
    let chains: Vec<_> = selector
        .split(',')
        .map(parse_chain)
        .filter(|c| !c.is_empty())
        .collect();
    if chains.is_empty() {
        return None;
    }
    fn walk(
        doc: &Document,
        id: NodeId,
        chains: &[Vec<(Combinator, CompoundSelector<'_>)>],
    ) -> Option<NodeId> {
        if chains.iter().any(|c| matches_chain(doc, id, c)) {
            return Some(id);
        }
        doc.children_of(id)
            .iter()
            .find_map(|&child| walk(doc, child, chains))
    }
    walk(doc, doc.document_node(), &chains)
}

fn query_selector_all(doc: &Document, selector: &str) -> Vec<NodeId> {
    let chains: Vec<_> = selector
        .split(',')
        .map(parse_chain)
        .filter(|c| !c.is_empty())
        .collect();
    if chains.is_empty() {
        return Vec::new();
    }
    fn walk(
        doc: &Document,
        id: NodeId,
        chains: &[Vec<(Combinator, CompoundSelector<'_>)>],
        out: &mut Vec<NodeId>,
    ) {
        if chains.iter().any(|c| matches_chain(doc, id, c)) {
            out.push(id);
        }
        for &child in doc.children_of(id) {
            walk(doc, child, chains, out);
        }
    }
    let mut out = Vec::new();
    walk(doc, doc.document_node(), &chains, &mut out);
    out
}

fn query_selector_scoped(doc: &Document, root: NodeId, selector: &str) -> Option<NodeId> {
    let chains: Vec<_> = selector
        .split(',')
        .map(parse_chain)
        .filter(|c| !c.is_empty())
        .collect();
    if chains.is_empty() {
        return None;
    }
    fn walk(
        doc: &Document,
        parent: NodeId,
        chains: &[Vec<(Combinator, CompoundSelector<'_>)>],
    ) -> Option<NodeId> {
        for &child in doc.children_of(parent) {
            if chains.iter().any(|c| matches_chain(doc, child, c)) {
                return Some(child);
            }
            if let Some(found) = walk(doc, child, chains) {
                return Some(found);
            }
        }
        None
    }
    walk(doc, root, &chains)
}

fn query_selector_all_scoped(doc: &Document, root: NodeId, selector: &str) -> Vec<NodeId> {
    let chains: Vec<_> = selector
        .split(',')
        .map(parse_chain)
        .filter(|c| !c.is_empty())
        .collect();
    if chains.is_empty() {
        return Vec::new();
    }
    fn walk(
        doc: &Document,
        parent: NodeId,
        chains: &[Vec<(Combinator, CompoundSelector<'_>)>],
        out: &mut Vec<NodeId>,
    ) {
        for &child in doc.children_of(parent) {
            if chains.iter().any(|c| matches_chain(doc, child, c)) {
                out.push(child);
            }
            walk(doc, child, chains, out);
        }
    }
    let mut out = Vec::new();
    walk(doc, root, &chains, &mut out);
    out
}

#[cfg(test)]
mod tests {

    #[test]
    fn anchor_url_components_reflect_href() {
        // YouTube bootstrap reads `anchor.pathname` (device-proven);
        // missing accessors killed its page-type detection silently.
        let mut engine = BoaEngine::new();
        let doc = Document::new();
        engine
            .bridge()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_document(doc);
        assert_eq!(
            engine
                .eval(
                    "(function(){var a=document.createElement('a');a.href='https://m.youtube.com/watch?v=abc#t=1';return [a.protocol,a.host,a.hostname,a.port,a.pathname,a.search,a.hash,a.origin].join('|');})()"
                )
                .expect("anchor url parts"),
            "\"https:|m.youtube.com|m.youtube.com||/watch|?v=abc|#t=1|https://m.youtube.com\""
        );
        // Setter round-trip on an absolute href.
        assert_eq!(
            engine
                .eval(
                    "(function(){var a=document.createElement('a');a.href='https://m.youtube.com/feed/subscriptions';a.search='?x=1';a.hash='frag';a.pathname='/watch';return [a.href,a.pathname,a.search,a.hash].join('|');})()"
                )
                .expect("anchor setters"),
            "\"https://m.youtube.com/watch?x=1#frag|/watch|?x=1|#frag\""
        );
    }

    #[test]
    fn module_syntax_stripped_for_classic_fallback() {
        let src = "import React from 'react';\nimport './x.js';\nexport const answer = 42;\nexport default function f() { return 1; }\nconst y = 2;";
        let stripped = strip_module_syntax(src);
        assert!(
            !stripped.contains("import React"),
            "imports stripped: {stripped}"
        );
        assert!(!stripped.contains("./x.js"));
        assert!(
            stripped.contains("const answer = 42"),
            "export const keeps payload: {stripped}"
        );
        assert!(
            stripped.contains("function f()"),
            "export default keeps fn: {stripped}"
        );
        // Classic eval of the stripped text must succeed.
        let mut engine = BoaEngine::new();
        engine.eval(&stripped).expect("stripped evals classic");
        assert_eq!(engine.eval("answer").expect("answer"), "42");
    }

    #[test]
    fn module_stripper_preserves_utf8_byte_exact() {
        // Regression (device SIGABRT): bundles with multi-byte UTF-8
        // (Gemini lingui messages) desynced/stripped garbage when the
        // stripper copied bytes via `as char` (Latin-1 expansion).
        let src = "import{x}from\"./x.js\";const s=\"hélloᵃ→🚀\";globalThis.__u=s;";
        let stripped = strip_module_syntax(src);
        assert_eq!(
            stripped, "const s=\"hélloᵃ→🚀\";globalThis.__u=s;",
            "utf8 preserved byte-exact"
        );
        let mut engine = BoaEngine::new();
        engine
            .eval(&stripped)
            .expect("utf8 stripped bundle evals classic");
        assert_eq!(engine.eval("globalThis.__u").expect("u"), "\"hélloᵃ→🚀\"");
    }

    #[test]
    fn inner_html_mounts_markup() {
        let mut engine = BoaEngine::new();
        let mut doc = Document::new();
        let body = doc.append_element(0, "body", vec![]).expect("body");
        let host = doc
            .append_element(body, "div", vec![("id".to_owned(), "host".to_owned())])
            .expect("host");
        let _ = host;
        engine
            .bridge()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_document(doc);
        let src = "var d = document.querySelector('#host'); d.innerHTML = '<b>hi</b> there'; globalThis.__html = d.innerHTML; globalThis.__txt = d.textContent;";
        engine.eval(src).expect("innerhtml set");
        let html = engine.eval("globalThis.__html").expect("html");
        assert!(html.contains("<b>hi</b>"), "serialized: {html}");
        let txt = engine.eval("globalThis.__txt").expect("txt");
        assert_eq!(txt, "\"hi there\"");
        // Observers fire once asynchronously (timer turn).
        engine
            .eval("globalThis.__io = 0; new IntersectionObserver(function(){ globalThis.__io++; }).observe(document.querySelector('#host'));")
            .expect("io observe");
        engine.run_event_loop_turn();
        assert_eq!(engine.eval("globalThis.__io").expect("io"), "1");
    }

    #[test]
    fn module_stripper_handles_minified_inline_and_import_meta() {
        let src = "void 0;import{a}from\"./b.js\";/*c*/import*as m from\"./m.js\";export const x=1;export{x};const u=import.meta.url;const k=\"import{fake}from'x'\";globalThis.__mm=[x,typeof u,k].join('|');";
        let stripped = strip_module_syntax(src);
        assert!(
            !stripped.contains("import{a}"),
            "inline import not stripped: {stripped}"
        );
        assert!(
            !stripped.contains("import*as"),
            "comment-prefixed import* not stripped: {stripped}"
        );
        assert!(
            !stripped.contains("export const"),
            "inline export const not stripped: {stripped}"
        );
        assert!(
            !stripped.contains("export{x}"),
            "inline export list not stripped: {stripped}"
        );
        assert!(
            stripped.contains("import{fake}from'x'"),
            "string literal corrupted: {stripped}"
        );
        let mut engine = BoaEngine::new();
        engine
            .eval(&stripped)
            .expect("minified stripped bundle evals");
        assert_eq!(
            engine.eval("globalThis.__mm").expect("mm"),
            "\"1|string|import{fake}from'x'\""
        );
    }

    #[test]
    fn web_shim_exposes_self_performance_and_html_ctors() {
        let mut engine = BoaEngine::new();
        let res = engine
            .eval("self === globalThis && typeof performance.now() === 'number' && typeof HTMLLinkElement === 'function' && typeof HTMLElement === 'function' && typeof new Image(2, 3).width === 'number' && typeof Audio === 'function' && typeof Option === 'function' && typeof new XMLHttpRequest().open === 'function' && AbortSignal.abort().aborted === true")
            .expect("shim check");
        assert_eq!(res, "true");
    }

    #[test]
    fn eval_module_runs_self_contained_bundle() {
        let mut engine = BoaEngine::new();
        engine
            .eval_module("export const z = 7; globalThis.__modz = z;")
            .expect("module eval");
        assert_eq!(engine.eval("globalThis.__modz").expect("modz"), "7");
        // Sibling modules declaring the same top-level lexical binding
        // must not collide (GitHub duplicate lexical declaration).
        engine
            .eval_module("export const z = 9; globalThis.__modz2 = z;//eof")
            .expect("sibling module eval");
        assert_eq!(engine.eval("globalThis.__modz2").expect("modz2"), "9");
    }

    use super::*;

    #[test]
    fn disabled_error_is_stable() {
        assert_eq!(Error::Disabled.to_string(), "javascript disabled");
    }

    #[test]
    fn arithmetic_and_strings() {
        let mut engine = BoaEngine::new();
        assert_eq!(engine.eval("1 + 2").expect("eval"), "3");
        assert_eq!(engine.eval("'a' + 'b'").expect("eval"), "\"ab\"");
        assert_eq!(engine.eval("[1,2,3].length").expect("eval"), "3");
    }

    #[test]
    fn script_error_is_page_error_not_crash() {
        let mut engine = BoaEngine::new();
        let err = engine
            .eval("throw new Error('boom')")
            .expect_err("page error");
        assert!(matches!(err, Error::Script(_)));
        // Engine still usable after a page error (FR-B1).
        assert_eq!(engine.eval("40 + 2").expect("eval"), "42");
    }

    #[test]
    fn console_calls_queue_level_and_joined_text() {
        // E3/H3: console.log/info/warn/error/debug queue (level,
        // space-joined args) on the bridge; drain empties once.
        let mut engine = BoaEngine::new();
        engine
            .eval("console.log('a', 1); console.info('b'); console.warn('c'); console.error('d'); console.debug('e')")
            .expect("eval console");
        let bridge = engine.bridge();
        let guard = bridge.lock().unwrap_or_else(|e| e.into_inner());
        let drained = guard.drain_console();
        assert_eq!(
            drained,
            vec![
                ("log".to_owned(), "a 1".to_owned()),
                ("info".to_owned(), "b".to_owned()),
                ("warn".to_owned(), "c".to_owned()),
                ("error".to_owned(), "d".to_owned()),
                ("log".to_owned(), "e".to_owned()),
            ]
        );
        // Drain is exactly-once: second drain is empty.
        assert!(guard.drain_console().is_empty());
    }

    #[test]
    fn console_queue_is_capped_and_text_truncated() {
        // Hostile-page bound (SECURITY §4): a looping console.log
        // must not grow host memory unboundedly.
        let bridge = DomBridge::new();
        for i in 0..2000 {
            bridge.push_console("log", &format!("m{i}"));
        }
        let drained = bridge.drain_console();
        assert_eq!(drained.len(), 1024);
        assert_eq!(drained[0].1, "m976");
        assert_eq!(drained[1023].1, "m1999");
        let long = "x".repeat(20_000);
        bridge.push_console("bogus-level", &long);
        let drained = bridge.drain_console();
        assert_eq!(drained.len(), 1);
        assert_eq!(drained[0].0, "log", "unknown levels normalize to log");
        assert_eq!(drained[0].1.chars().count(), 16 * 1024);
    }

    #[test]
    fn dom_seed_and_query() {
        let mut engine = BoaEngine::new();
        let mut doc = Document::new();
        let body = doc.append_element(0, "body", vec![]).expect("body");
        let div = doc
            .append_element(body, "div", vec![("id".to_owned(), "main".to_owned())])
            .expect("div");
        doc.append_text(div, "Hello").expect("text");
        engine
            .bridge()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_document(doc);
        assert_eq!(
            engine
                .eval("document.querySelector('#main').textContent")
                .expect("eval"),
            "\"Hello\""
        );
        assert_eq!(
            engine
                .eval("document.querySelectorAll('div').length")
                .expect("eval"),
            "1"
        );
        assert_eq!(
            engine
                .eval("document.querySelector('.missing')")
                .expect("eval"),
            "null"
        );
    }

    #[test]
    fn textcontent_setter_writes_through_to_document() {
        // B2/D5: `el.textContent = '…'` must mutate the bridged
        // Document (getter re-reads live), not shadow a snapshot.
        let mut engine = BoaEngine::new();
        let mut doc = Document::new();
        let body = doc.append_element(0, "body", vec![]).expect("body");
        let div = doc
            .append_element(body, "div", vec![("id".to_owned(), "main".to_owned())])
            .expect("div");
        doc.append_text(div, "Hello").expect("text");
        engine
            .bridge()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_document(doc);
        engine
            .eval("document.querySelector('#main').textContent = 'tick'")
            .expect("eval");
        assert_eq!(
            engine
                .eval("document.querySelector('#main').textContent")
                .expect("eval"),
            "\"tick\""
        );
        let live = engine
            .bridge()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .with_document_clone();
        assert_eq!(live.text_content(div), "tick");
    }

    #[test]
    fn create_element_and_classlist() {
        let mut engine = BoaEngine::new();
        let mut doc = Document::new();
        let body = doc.append_element(0, "body", vec![]).expect("body");
        let _div = doc.append_element(body, "div", vec![]).expect("div");
        engine
            .bridge()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_document(doc);
        // createElement appends under the document node (placeholder
        // parent; real parenting is appendChild's job).
        assert_eq!(
            engine
                .eval("document.createElement('span').tagName")
                .expect("eval"),
            "\"SPAN\""
        );
        let v_before = engine
            .bridge()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .document_version();
        engine
            .eval("document.querySelector('div').classList.add('hi')")
            .expect("eval");
        let v_after = engine
            .bridge()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .document_version();
        assert!(v_after > v_before, "classList mutation bumps version");
    }

    #[test]
    fn classlist_single_pass_preserves_tokens() {
        // Lane 15 perf pin: the borrowed single-pass classList
        // rewrite must match the old collect+join byte-for-byte
        // (order, dedup-on-add, whitespace normalization to single
        // spaces, toggle/remove of duplicates via retain semantics).
        let mut engine = BoaEngine::new();
        let mut doc = Document::new();
        let body = doc.append_element(0, "body", vec![]).expect("body");
        let div = doc
            .append_element(
                body,
                "div",
                vec![("class".to_owned(), "a  b   a".to_owned())],
            )
            .expect("div");
        engine
            .bridge()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_document(doc);
        let class_of = |engine: &mut BoaEngine| {
            engine
                .bridge()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .with_document(|d| d.get_attr(div, "class").unwrap_or("").to_owned())
        };
        // add existing token: no dup; whitespace normalized.
        engine
            .eval("document.querySelector('div').classList.add('a')")
            .expect("eval add dup");
        assert_eq!(class_of(&mut engine), "a b a");
        // add new token: appended once at the end.
        engine
            .eval("document.querySelector('div').classList.add('c')")
            .expect("eval add new");
        assert_eq!(class_of(&mut engine), "a b a c");
        // contains reflects the rewrite.
        assert_eq!(
            engine
                .eval("document.querySelector('div').classList.contains('b')")
                .expect("eval contains"),
            "true"
        );
        // remove drops every occurrence (old retain semantics).
        engine
            .eval("document.querySelector('div').classList.remove('a')")
            .expect("eval remove");
        assert_eq!(class_of(&mut engine), "b c");
        // toggle off then on.
        engine
            .eval("document.querySelector('div').classList.toggle('b')")
            .expect("eval toggle off");
        assert_eq!(class_of(&mut engine), "c");
        engine
            .eval("document.querySelector('div').classList.toggle('b')")
            .expect("eval toggle on");
        assert_eq!(class_of(&mut engine), "c b");
    }

    #[test]
    fn parsed_selector_forms_match_legacy() {
        // Lane 15 perf pin: parse-once selector splits must keep the
        // legacy matches_selector truth table for every B2 form.
        let mut doc = Document::new();
        let body = doc.append_element(0, "body", vec![]).expect("body");
        let div = doc
            .append_element(
                body,
                "div",
                vec![
                    ("id".to_owned(), "main".to_owned()),
                    ("class".to_owned(), "x y".to_owned()),
                ],
            )
            .expect("div");
        for sel in [
            "div",
            "DIV",
            "#main",
            ".x",
            ".y",
            "div.x",
            "div#main",
            "div.x#main",
            " div ",
        ] {
            assert_eq!(
                query_selector(&doc, sel),
                Some(div),
                "selector {sel:?} should match div"
            );
            assert_eq!(query_selector_all(&doc, sel), vec![div]);
        }
        for sel in [
            "",
            "span",
            "#other",
            ".z",
            "div.z",
            "div#other",
            "span.x#main",
        ] {
            assert_eq!(query_selector(&doc, sel), None, "selector {sel:?} no match");
            assert!(query_selector_all(&doc, sel).is_empty());
        }
    }

    #[test]
    fn timers_run_on_event_loop_turn() {
        let mut engine = BoaEngine::new();
        engine
            .eval("setTimeout('globalThis.__t = 41', 0)")
            .expect("eval");
        assert_eq!(
            engine
                .bridge()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .pending_timers(),
            1
        );
        let ran = engine.run_event_loop_turn();
        assert_eq!(ran, 1);
        assert_eq!(engine.eval("globalThis.__t + 1").expect("eval"), "42");
    }

    #[test]
    fn promise_microtasks_run() {
        let mut engine = BoaEngine::new();
        engine
            .eval("globalThis.__p = 0; Promise.resolve().then(() => { globalThis.__p = 7; })")
            .expect("eval");
        assert_eq!(engine.eval("globalThis.__p").expect("eval"), "7");
    }

    #[test]
    fn json_basics() {
        let mut engine = BoaEngine::new();
        assert_eq!(
            engine.eval("JSON.stringify({a:1})").expect("eval"),
            "\"{\\\"a\\\":1}\""
        );
        // NOTE: Intl is off by default (ICU provider cost vs
        // PERFORMANCE §1 + Android link); see feather-js Cargo.toml.
    }

    #[test]
    fn storage_origin_partitions_and_strips_userinfo() {
        assert_eq!(
            storage_origin("https://user:pass@example.com:8443/path?q=1"),
            "https://example.com:8443"
        );
        assert_eq!(storage_origin("http://example.com/a"), "http://example.com");
        assert_eq!(storage_origin("about:blank"), "about:blank");
        assert_eq!(
            storage_origin("  https://Example.COM/x "),
            "https://Example.COM"
        );
    }

    #[test]
    fn storage_get_set_remove_key_clear_and_coercion() {
        let mut engine = BoaEngine::new();
        let bridge = engine.bridge();
        let mut storage = WebStorage::default();
        storage
            .local
            .entry("https://example.com".to_owned())
            .or_default()
            .insert("seed".to_owned(), "1".to_owned());
        bridge
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_page_origin_and_storage("https://example.com".to_owned(), storage);
        assert_eq!(
            engine.eval("localStorage.getItem('seed')").expect("eval"),
            "\"1\""
        );
        assert_eq!(
            engine
                .eval("localStorage.getItem('missing')")
                .expect("eval"),
            "null"
        );
        engine.eval("localStorage.setItem('a', 42)").expect("eval");
        assert_eq!(
            engine.eval("localStorage.getItem('a')").expect("eval"),
            "\"42\""
        );
        engine
            .eval("localStorage.setItem('b', true)")
            .expect("eval");
        assert_eq!(
            engine.eval("localStorage.getItem('b')").expect("eval"),
            "\"true\""
        );
        engine
            .eval("localStorage.setItem('c', null)")
            .expect("eval");
        assert_eq!(
            engine.eval("localStorage.getItem('c')").expect("eval"),
            "\"null\""
        );
        engine
            .eval("localStorage.setItem('u', undefined)")
            .expect("eval");
        assert_eq!(
            engine.eval("localStorage.getItem('u')").expect("eval"),
            "\"undefined\""
        );
        engine
            .eval("localStorage.setItem(7, 'seven')")
            .expect("eval");
        assert_eq!(
            engine.eval("localStorage.getItem('7')").expect("eval"),
            "\"seven\""
        );
        assert_eq!(engine.eval("localStorage.length").expect("eval"), "6");
        assert_eq!(engine.eval("localStorage.key(0)").expect("eval"), "\"7\"");
        assert_eq!(engine.eval("localStorage.key(99)").expect("eval"), "null");
        engine
            .eval("localStorage.removeItem('seed')")
            .expect("eval");
        assert_eq!(
            engine.eval("localStorage.getItem('seed')").expect("eval"),
            "null"
        );
        engine.eval("localStorage.clear()").expect("eval");
        assert_eq!(engine.eval("localStorage.length").expect("eval"), "0");
        // session is independent of local even at the same origin.
        engine
            .eval("sessionStorage.setItem('s', '1')")
            .expect("eval");
        assert_eq!(
            engine.eval("sessionStorage.getItem('s')").expect("eval"),
            "\"1\""
        );
        assert_eq!(
            engine.eval("localStorage.getItem('s')").expect("eval"),
            "null"
        );
    }

    #[test]
    fn storage_quota_throws_and_keeps_prior_value() {
        let mut engine = BoaEngine::new();
        let big = "x".repeat(MAX_STORAGE_CHARS + 1);
        let err = engine
            .eval(&format!("try {{ localStorage.setItem('big', '{big}'); 'no-throw' }} catch (e) {{ e.name + ': ' + e.message }}"))
            .expect("eval");
        assert!(
            err.contains("QuotaExceededError"),
            "quota error named: {err}"
        );
        assert_eq!(
            engine.eval("localStorage.getItem('big')").expect("eval"),
            "null"
        );
    }

    #[test]
    fn storage_origins_do_not_leak() {
        let mut engine = BoaEngine::new();
        let bridge = engine.bridge();
        bridge
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_page_origin_and_storage("https://a.example".to_owned(), WebStorage::default());
        engine
            .eval("localStorage.setItem('k', 'a-value')")
            .expect("eval");
        // Snapshot like the webview host does on load/eval (adopt
        // mutations into the host map, then seed the next page
        // from it). Reseeding with an empty map would wipe the
        // stored value — the host never does that.
        let saved = bridge
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .storage_snapshot();
        bridge
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_page_origin_and_storage("https://b.example".to_owned(), saved.clone());
        assert_eq!(
            engine.eval("localStorage.getItem('k')").expect("eval"),
            "null"
        );
        bridge
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_page_origin_and_storage("https://a.example".to_owned(), saved);
        assert_eq!(
            engine.eval("localStorage.getItem('k')").expect("eval"),
            "\"a-value\""
        );
    }

    #[test]
    fn lane30_bounded_queues_and_borrowed_origin_preserve_order() {
        // Lane 30 perf pin: VecDeque bounded queues keep FIFO +
        // drop-oldest semantics identical to the old Vec remove(0)
        // path, and borrowed-origin storage ops resolve to the
        // same partition (FR-X2 lossless).
        let bridge = DomBridge::new();
        for i in 0..(MAX_QUEUED_IPC + 5) {
            bridge.push_ipc(i as u64, &format!("m{i}"), "{}");
        }
        let drained = bridge.drain_ipc();
        assert_eq!(drained.len(), MAX_QUEUED_IPC);
        assert_eq!(drained[0].1, "m5");
        assert_eq!(
            drained[MAX_QUEUED_IPC - 1].1,
            format!("m{}", MAX_QUEUED_IPC + 4)
        );
        assert!(bridge.drain_ipc().is_empty());

        for i in 0..(MAX_QUEUED_IPC + 3) {
            bridge.push_ipc_push(&format!("p{i}"), "[]");
        }
        let pushes = bridge.drain_ipc_pushes();
        assert_eq!(pushes.len(), MAX_QUEUED_IPC);
        assert_eq!(pushes[0].0, "p3");

        // Borrowed-origin storage: same get/set/remove/key/len
        // results as the cloned-origin path, incl. vacant-origin
        // creation and quota-free overwrite.
        bridge.set_page_origin_and_storage(
            "https://lane30.example".to_owned(),
            WebStorage::default(),
        );
        assert_eq!(bridge.storage_get(true, "k"), None);
        bridge
            .storage_set(true, "k".to_owned(), "v1".to_owned())
            .expect("set");
        bridge
            .storage_set(true, "k".to_owned(), "v2".to_owned())
            .expect("overwrite");
        assert_eq!(bridge.storage_get(true, "k").as_deref(), Some("v2"));
        assert_eq!(bridge.storage_len(true), 1);
        assert_eq!(bridge.storage_key(true, 0).as_deref(), Some("k"));
        bridge.storage_remove(true, "k");
        assert_eq!(bridge.storage_len(true), 0);
        // Session partition is independent at the same origin.
        bridge
            .storage_set(false, "k".to_owned(), "s".to_owned())
            .expect("session set");
        assert_eq!(bridge.storage_get(false, "k").as_deref(), Some("s"));
        assert_eq!(bridge.storage_get(true, "k"), None);
    }

    #[test]
    fn lane30_console_text_streamed_join_matches_legacy() {
        // Streamed console join must byte-match the old
        // collect+join: strings unquoted, space separator, no
        // trailing space on a single arg.
        let mut engine = BoaEngine::new();
        engine
            .eval("console.log('a', 1, true, null); console.log('only')")
            .expect("eval console");
        let bridge = engine.bridge();
        let guard = bridge.lock().unwrap_or_else(|e| e.into_inner());
        let drained = guard.drain_console();
        assert_eq!(drained.len(), 2);
        assert_eq!(drained[0].1, "a 1 true null");
        assert_eq!(drained[1].1, "only");
    }

    /// Lane-52 pin: cached quota usage must equal a full rescan
    /// (`WebStorage::usage`) after every mutation shape — set,
    /// overwrite-shrink/grow, remove (hit + miss), clear, session
    /// independence, cache-less literal seeding, and `from_maps`
    /// seeding — and quota decisions must match the legacy
    /// rescan projections at the 5M/area boundary (FR-B7, FR-X2).
    #[test]
    fn lane52_web_storage_usage_cache_lossless() {
        fn rescan(storage: &WebStorage, local: bool, origin: &str) -> usize {
            storage
                .local_or_session(local)
                .get(origin)
                .map(WebStorage::usage)
                .unwrap_or(0)
        }
        fn assert_cache_exact(storage: &mut WebStorage, origins: &[&str]) {
            for origin in origins {
                for local in [true, false] {
                    assert_eq!(
                        storage.usage_of(local, origin),
                        rescan(storage, local, origin),
                        "usage cache drift local={local} origin={origin}"
                    );
                }
            }
            let expected_total: usize =
                storage.local.values().map(WebStorage::usage).sum::<usize>();
            assert_eq!(storage.local_total_usage(), expected_total);
        }

        let bridge = DomBridge::new();
        bridge.set_page_origin_and_storage(
            "https://lane52.example".to_owned(),
            WebStorage::default(),
        );
        let origins = ["https://lane52.example", "https://other.example"];

        // Burst of sets, then a shrink-overwrite and a grow-overwrite.
        for i in 0..40 {
            bridge
                .storage_set(true, format!("k{i}"), "x".repeat(i))
                .expect("set");
        }
        bridge
            .storage_set(true, "k39".to_owned(), "y".to_owned())
            .expect("shrink overwrite");
        bridge
            .storage_set(true, "k0".to_owned(), "z".repeat(500))
            .expect("grow overwrite");
        bridge
            .storage_set(false, "sk".to_owned(), "session-value".to_owned())
            .expect("session set");
        // Remove hit + miss (miss must not move the cache).
        bridge.storage_remove(true, "k10");
        bridge.storage_remove(true, "absent");
        {
            let mut guard = bridge.storage.lock().unwrap_or_else(|e| e.into_inner());
            assert_cache_exact(&mut guard, &origins);
        }

        // Clear drops the origin's cache entry; other partition intact.
        bridge.storage_clear(true);
        {
            let mut guard = bridge.storage.lock().unwrap_or_else(|e| e.into_inner());
            assert_cache_exact(&mut guard, &origins);
            assert_eq!(guard.usage_of(false, "https://lane52.example"), 2 + 13);
        }

        // Quota boundary via the cache: fill just under 5M, then a
        // set that crosses must throw and leave the prior value.
        // Usage counts key+value chars: fill = 4+1000, so big value
        // is MAX-1007 to land at exactly MAX (3-char key counted).
        bridge
            .storage_set(true, "fill".to_owned(), "f".repeat(1_000))
            .expect("fill set");
        bridge
            .storage_set(
                true,
                "big".to_owned(),
                "b".repeat(MAX_STORAGE_CHARS - 1_007),
            )
            .expect("boundary set fills area to exactly quota");
        assert_eq!(
            bridge.storage_set(true, "one".to_owned(), "1".to_owned()),
            Err("quota exceeded"),
            "one more char crosses the 5M area quota"
        );
        assert_eq!(
            bridge.storage_get(true, "big").map(|v| v.len()),
            Some(MAX_STORAGE_CHARS - 1_007),
            "rejected set left prior value intact"
        );
        // Shrink-overwrite frees room: the same key now fits.
        bridge
            .storage_set(true, "big".to_owned(), "s".to_owned())
            .expect("shrink frees quota");
        bridge
            .storage_set(true, "one".to_owned(), "1".to_owned())
            .expect("set fits after shrink");
        {
            let mut guard = bridge.storage.lock().unwrap_or_else(|e| e.into_inner());
            assert_cache_exact(&mut guard, &origins);
        }

        // Cache-less struct literal (legacy construction): first
        // quota read rebuilds, decisions identical to a rescan.
        let mut literal = WebStorage::default();
        literal
            .local
            .entry("https://lane52.example".to_owned())
            .or_default()
            .insert("seed".to_owned(), "12345".to_owned());
        assert_eq!(literal.usage_of(true, "https://lane52.example"), 4 + 5);
        assert_eq!(literal.local_total_usage(), 9);

        // from_maps seeding carries an exact cache from the start,
        // and a snapshot round-trip through the bridge preserves it.
        let mut seeded = WebStorage::from_maps(literal.local.clone(), literal.session.clone());
        assert_cache_exact(&mut seeded, &origins);
        bridge.set_page_origin_and_storage("https://lane52.example".to_owned(), seeded);
        bridge
            .storage_set(true, "seed".to_owned(), "1234567".to_owned())
            .expect("overwrite seeded");
        let mut snap = bridge.storage_snapshot();
        assert_cache_exact(&mut snap, &origins);
    }

    #[test]
    fn dom_apis_selectors_style_events_and_timers() {
        let mut engine = BoaEngine::new();
        let mut doc = Document::new();
        let root = doc.document_node();
        let html = doc.append_element(root, "html", vec![]).expect("html");
        let head = doc.append_element(html, "head", vec![]).expect("head");
        let title = doc.append_element(head, "title", vec![]).expect("title");
        doc.set_text_content(title, "Old");
        let body = doc.append_element(html, "body", vec![]).expect("body");
        let box_el = doc
            .append_element(
                body,
                "div",
                vec![
                    ("id".into(), "box".into()),
                    ("class".into(), "wrap card".into()),
                ],
            )
            .expect("div");
        let p = doc
            .append_element(box_el, "p", vec![("data-x".into(), "1".into())])
            .expect("p");
        doc.set_text_content(p, "Hello");
        engine.bridge().lock().unwrap().set_document(doc);

        assert_eq!(engine.eval("document.title").expect("title"), "\"Old\"");
        engine.eval("document.title = 'New'").expect("set title");
        assert_eq!(engine.eval("document.title").expect("title2"), "\"New\"");
        assert_eq!(
            engine
                .eval("document.getElementById('box').getAttribute('id')")
                .expect("byId"),
            "\"box\""
        );
        assert_eq!(
            engine
                .eval("document.getElementsByClassName('wrap card').length")
                .expect("byClass"),
            "1"
        );
        assert_eq!(
            engine
                .eval("document.querySelector('div > p[data-x=\"1\"]').textContent")
                .expect("qs"),
            "\"Hello\""
        );
        assert_eq!(
            engine
                .eval("document.querySelectorAll('head, p').length")
                .expect("qsa comma"),
            "2"
        );
        engine
            .eval("var b = document.getElementById('box'); b.setAttribute('data-k', 'v'); b.style.setProperty('color', 'red');")
            .expect("attrs/style");
        assert_eq!(
            engine
                .eval("document.getElementById('box').style.getPropertyValue('color')")
                .expect("style get"),
            "\"red\""
        );
        assert_eq!(
            engine
                .eval("document.getElementById('box').removeAttribute('data-k'); document.getElementById('box').hasAttribute('data-k')")
                .expect("removeAttr"),
            "false"
        );
        assert_eq!(
            engine.eval("atob(btoa('feather'))").expect("b64"),
            "\"feather\""
        );
        engine
            .eval("globalThis.clicked = 0; var el = document.getElementById('box'); el.addEventListener('click', function(){ globalThis.clicked += 1; }); el.dispatchEvent('click');")
            .expect("event");
        assert_eq!(engine.eval("globalThis.clicked").expect("clicked"), "1");
        engine
            .eval("globalThis.t = 0; setTimeout(function(){ globalThis.t = 7; }, 0);")
            .expect("timer");
        assert!(engine.run_event_loop_turn() >= 1);
        assert_eq!(engine.eval("globalThis.t").expect("t"), "7");
        // A timer queued during a turn belongs to the next turn: a
        // zero-delay interval or self-rescheduling timeout must run
        // once per turn, not burn the whole 1024-task budget.
        engine
            .eval(
                "globalThis.ticks = 0; globalThis.chain = 0; \
                 setInterval(function(){ globalThis.ticks += 1; }, 0); \
                 setTimeout(function again(){ globalThis.chain += 1; if (globalThis.chain < 3) setTimeout(again, 0); }, 0);",
            )
            .expect("self-rescheduling timers");
        assert_eq!(engine.run_event_loop_turn(), 2);
        assert_eq!(engine.eval("globalThis.ticks").expect("ticks"), "1");
        assert_eq!(engine.eval("globalThis.chain").expect("chain"), "1");
        assert_eq!(engine.run_event_loop_turn(), 2);
        assert_eq!(engine.eval("globalThis.ticks").expect("ticks"), "2");
        assert_eq!(engine.eval("globalThis.chain").expect("chain"), "2");
        engine
            .eval("globalThis.fval = null; fetch('https://example.com/a.json').then(function(r){ return r.json(); }).then(function(j){ globalThis.fval = j.x; });")
            .expect("fetch queue");
        let queued = engine.bridge().lock().unwrap().drain_fetches();
        assert_eq!(queued.len(), 1);
        assert_eq!(queued[0].method, "GET");
        engine.resolve_fetch(
            queued[0].id,
            200,
            "application/json",
            "https://example.com/a.json",
            "{\"x\":42}",
        );
        assert_eq!(engine.eval("globalThis.fval").expect("fval"), "42");
        engine
            .eval("fetch('https://example.com/api', { method: 'POST', headers: {'Content-Type': 'application/json'}, body: '{\"ok\":true}' });")
            .expect("post fetch queue");
        let post_q = engine.bridge().lock().unwrap().drain_fetches();
        assert_eq!(post_q.len(), 1);
        assert_eq!(post_q[0].method, "POST");
        assert_eq!(post_q[0].content_type.as_deref(), Some("application/json"));
        assert_eq!(post_q[0].body, b"{\"ok\":true}");
        assert_eq!(
            engine
                .eval("new URL('/p?a=1', 'https://example.com/dir/x').searchParams.get('a')")
                .expect("url"),
            "\"1\""
        );
        assert_eq!(
            engine
                .eval("document.cookie = 's=ok'; document.cookie")
                .expect("cookie"),
            "\"s=ok\""
        );
        assert_eq!(
            engine
                .eval("new TextDecoder().decode(new TextEncoder().encode('hi'))")
                .expect("te"),
            "\"hi\""
        );
    }

    #[test]
    fn classname_and_id_accessors_mutate_dom() {
        let mut engine = BoaEngine::new();
        let mut doc = Document::new();
        let root = doc.document_node();
        let html = doc
            .append_element(root, "html", vec![("class".into(), "no-js".into())])
            .expect("html");
        let body = doc.append_element(html, "body", vec![]).expect("body");
        engine.bridge().lock().unwrap().set_document(doc);
        let res = engine
            .eval(
                "document.documentElement.className = \
                 document.documentElement.className.replace(/(^|\\s)no-js(\\s|$)/, '$1js-enabled$2'); \
                 document.body.id = 'app'; \
                 document.documentElement.className + ':' + document.body.id",
            )
            .expect("eval");
        assert_eq!(res, "\"js-enabled:app\"");
        let doc_after = engine.bridge().lock().unwrap().with_document(|d| {
            (
                d.get_attr(html, "class").map(str::to_owned),
                d.get_attr(body, "id").map(str::to_owned),
            )
        });
        assert_eq!(
            doc_after,
            (Some("js-enabled".to_owned()), Some("app".to_owned()))
        );
    }

    #[test]
    fn web_apis_blob_request_headers_navigation_and_dom_methods() {
        let mut engine = BoaEngine::new();
        let mut doc = Document::new();
        let root = doc.document_node();
        let html = doc.append_element(root, "html", vec![]).expect("html");
        let body = doc.append_element(html, "body", vec![]).expect("body");
        let sel = doc
            .append_element(body, "select", vec![("id".into(), "lang".into())])
            .expect("select");
        let _opt = doc
            .append_element(
                sel,
                "option",
                vec![
                    ("value".into(), "en".into()),
                    ("selected".into(), "".into()),
                ],
            )
            .expect("option");
        engine.bridge().lock().unwrap().set_document(doc);
        let res = engine
            .eval(
                "var b = new Blob(['hi'], {type:'text/plain'}); \
                 var r = new Request('https://example.com', {method:'POST', headers:{'X-A':'1'}}); \
                 window.scroll(0,0); \
                 var s = document.getElementById('lang'); s.focus(); \
                 [b.size, r.method, r.headers.get('x-a'), s.value, s.getElementsByTagName('option').length, typeof window.navigation.currentEntry.getState, typeof crypto.randomUUID, new Response('ok',{status:201}).status, typeof Intl.ListFormat, typeof CSS.supports].join(':') ",
            )
            .expect("eval");
        assert_eq!(
            res,
            "\"2:POST:1:en:1:function:function:201:function:function\""
        );
    }

    #[test]
    fn boa_ctor_lexical_issue_5351_does_not_panic() {
        let mut engine = BoaEngine::new();
        let res = engine
            .eval(
                "class A { constructor() { const x = 1; this.x = x; } } \
                 var B = class { constructor(c) { const { getHasher } = c; this.fn = () => getHasher('ok'); } }; \
                 new A().x + ':' + new B({ getHasher: (x) => x }).fn()",
            )
            .expect("no panic");
        assert_eq!(res, "\"1:ok\"");
    }

    #[test]
    fn intl_supported_locales_document_location_and_implementation() {
        let mut engine = BoaEngine::new();
        engine
            .bridge()
            .lock()
            .unwrap()
            .set_document(Document::new());
        let res = engine
            .eval(
                "var d = document.implementation.createHTMLDocument('T'); \
                 var p = Promise.withResolvers(); p.resolve(7); \
                 var el = document.createElement('div'); \
                 [Intl.NumberFormat.supportedLocalesOf('en-US')[0], \
                  Intl.getCanonicalLocales(['en'])[0], \
                  typeof Intl.Segmenter.supportedLocalesOf, \
                  document.location === globalThis.location, \
                  d.title, \
                  typeof p.promise.then, \
                  el.clientHeight, \
                  window.scrollY].join(':')",
            )
            .expect("eval");
        assert_eq!(res, "\"en-US:en:function:true:T:function:0:0\"");
    }

    #[test]
    fn document_selection_nodefilter_scheduler_and_location_methods() {
        let mut engine = BoaEngine::new();
        engine
            .bridge()
            .lock()
            .unwrap()
            .set_document(Document::new());
        let res = engine
            .eval(
                "[typeof document.createNodeIterator, \
                  typeof document.importNode, \
                  document.hasFocus(), \
                  typeof window.getSelection().removeAllRanges, \
                  NodeFilter.SHOW_ELEMENT, \
                  typeof globalThis.scheduler.postTask, \
                  typeof location.assign, \
                  typeof location.replace, \
                  typeof location.reload, \
                  typeof document.baseURI, \
                  typeof document.domain].join(':')",
            )
            .expect("eval");
        assert_eq!(
            res,
            "\"function:function:true:function:1:function:function:function:function:string:string\""
        );
    }

    #[test]
    fn timer_errors_surface_in_console_log() {
        let mut engine = BoaEngine::new();
        engine
            .eval("setTimeout(function() { nope.missing(); }, 0);")
            .expect("schedule");
        std::thread::sleep(std::time::Duration::from_millis(5));
        let _ = engine.run_event_loop_turn();
        let logs = engine.bridge().lock().unwrap().drain_console();
        assert!(
            logs.iter()
                .any(|(lvl, msg)| lvl == "error" && msg.contains("timer task failed")),
            "expected timer error in console, got {logs:?}"
        );
    }

    #[test]
    fn childnode_parentnode_toggle_attribute_and_is_connected() {
        let mut engine = BoaEngine::new();
        let mut doc = Document::new();
        let root = doc.document_node();
        let html = doc.append_element(root, "html", vec![]).expect("html");
        let body = doc.append_element(html, "body", vec![]).expect("body");
        let a = doc
            .append_element(body, "div", vec![("id".into(), "a".into())])
            .expect("a");
        let _ = a;
        engine.bridge().lock().unwrap().set_document(doc);
        let res = engine
            .eval(
                "var a = document.getElementById('a'); \
                 var t1 = a.toggleAttribute('hidden'); \
                 var t2 = a.toggleAttribute('hidden', true); \
                 var t3 = a.toggleAttribute('hidden', false); \
                 var conn1 = a.isConnected; \
                 var b = document.createElement('span'); b.id = 'b'; \
                 a.before(b); \
                 var c = document.createElement('em'); c.id = 'c'; \
                 a.after(c); \
                 a.remove(); \
                 var conn2 = a.isConnected; \
                 var d = document.createElement('p'); \
                 d.append('hi', document.createElement('b')); \
                 document.body.append(d); \
                 [t1, t2, t3, conn1, conn2, document.body.children.length, b.isConnected, c.isConnected].join(':')",
            )
            .expect("eval");
        assert_eq!(res, "\"true:true:false:true:false:3:true:true\"");
    }

    #[test]
    fn form_elements_and_lang_reflection() {
        let mut engine = BoaEngine::new();
        let mut doc = Document::new();
        let root = doc.document_node();
        let html = doc
            .append_element(root, "html", vec![("lang".into(), "en-US".into())])
            .expect("html");
        let body = doc.append_element(html, "body", vec![]).expect("body");
        let form = doc
            .append_element(
                body,
                "form",
                vec![("data-mobile-composer".into(), "".into())],
            )
            .expect("form");
        doc.append_element(form, "textarea", vec![("name".into(), "prompt".into())])
            .expect("textarea");
        doc.append_element(form, "button", vec![("id".into(), "send".into())])
            .expect("button");
        let svg = doc.append_element(form, "svg", vec![]).expect("svg");
        doc.append_element(svg, "path", vec![]).expect("path");
        let fo = doc
            .append_element(svg, "foreignObject", vec![])
            .expect("foreignObject");
        doc.append_element(fo, "div", vec![]).expect("div");
        engine.bridge().lock().unwrap().set_document(doc);
        let res = engine
            .eval(
                "var f = document.querySelector('[data-mobile-composer]'); \
                 var e = f.elements; \
                 var s = document.querySelector('svg'); \
                 var p = document.querySelector('path'); \
                 var fo = document.querySelector('foreignObject div'); \
                 [document.documentElement.lang, e.length, e.namedItem('prompt').tagName, \
                  e.namedItem('send').tagName, e.item(0).tagName, e[0].tagName, e.prompt.tagName, \
                  e.namedItem('nope') === null, document.documentElement.namespaceURI, \
                  s.namespaceURI, p.namespaceURI, fo.namespaceURI, \
                  e.prompt.form === f, e.namedItem('send').form === f, \
                  document.createElement('div').form === null].join(':')",
            )
            .expect("eval");
        assert_eq!(
            res,
            "\"en-US:2:TEXTAREA:BUTTON:TEXTAREA:TEXTAREA:TEXTAREA:true:http://www.w3.org/1999/xhtml:http://www.w3.org/2000/svg:http://www.w3.org/2000/svg:http://www.w3.org/1999/xhtml:true:true:true\""
        );
    }

    #[test]
    fn nodelist_item_and_dynamic_import_resolve() {
        let mut engine = BoaEngine::new();
        let mut doc = Document::new();
        let root = doc.document_node();
        let html = doc.append_element(root, "html", vec![]).expect("html");
        let body = doc.append_element(html, "body", vec![]).expect("body");
        doc.append_element(body, "p", vec![("class".into(), "x".into())])
            .expect("p");
        engine.bridge().lock().unwrap().set_document(doc);
        let res = engine
            .eval(
                "var list = document.querySelectorAll('.x'); \
                 globalThis.__featherImportMap = { exact: { 'app:entry': 'https://ex.test/entry.js' }, prefixes: [] }; \
                 var tr = JSON.parse(globalThis.__featherTranspileModule('export const v = 7;', 'https://ex.test/entry.js', JSON.stringify(globalThis.__featherImportMap))); \
                 [list.length, list.item(0).tagName, list.item(99) === null, globalThis.__featherResolveModule('app:entry', ''), tr.deps.length].join(':')",
            )
            .expect("eval");
        assert_eq!(res, "\"1:P:true:https://ex.test/entry.js:0\"");
    }

    #[test]
    fn dom_core_node_properties_and_attributes() {
        let mut engine = BoaEngine::new();
        let mut doc = Document::new();
        let root = doc.document_node();
        let html = doc.append_element(root, "html", vec![]).expect("html");
        let body = doc.append_element(html, "body", vec![]).expect("body");
        let p = doc
            .append_element(
                body,
                "p",
                vec![("id".into(), "x".into()), ("data-k".into(), "v".into())],
            )
            .expect("p");
        let _t = doc.append_text(p, "hi").expect("text");
        let _s = doc.append_element(body, "span", vec![]).expect("span");
        engine.bridge().lock().unwrap().set_document(doc);
        let res = engine
            .eval(
                "var el = document.getElementById('x'); \
                 var names = el.getAttributeNames().join(','); \
                 var it = []; for (var a of el.attributes) it.push(a.name + '=' + a.value); \
                 [el.ownerDocument === document, el.nodeType, el.nodeName, el.firstChild.nodeType, el.firstChild.nodeName, el.parentElement.tagName, el.nextSibling.tagName, el.nextSibling.previousSibling.id, el.hasAttributes(), names, it.join('|'), el.attributes.getNamedItem('data-k').value, document.defaultView === globalThis, document.scrollingElement.tagName, document.nodeType, document.nodeName, typeof document.timeline.currentTime, document.scripts.length].join(';')",
            )
            .expect("eval");
        assert_eq!(
            res,
            "\"true;1;P;3;#text;BODY;SPAN;x;true;id,data-k;id=x|data-k=v;v;true;HTML;9;#document;number;0\""
        );
    }

    #[test]
    fn html_reflected_props_dataset_and_classlist_helpers() {
        let mut engine = BoaEngine::new();
        let mut doc = Document::new();
        let root = doc.document_node();
        let html = doc.append_element(root, "html", vec![]).expect("html");
        let body = doc.append_element(html, "body", vec![]).expect("body");
        let el = doc
            .append_element(
                body,
                "a",
                vec![
                    ("id".into(), "link".into()),
                    ("href".into(), "https://ex.test".into()),
                    ("class".into(), "one two".into()),
                    ("data-user-id".into(), "42".into()),
                ],
            )
            .expect("a");
        let _child = doc.append_element(el, "span", vec![]).expect("span");
        engine.bridge().lock().unwrap().set_document(doc);
        let res = engine
            .eval(
                "var a = document.getElementById('link'); \
                 var s = a.firstChild; \
                 a.hidden = true; var h1 = a.hidden; a.hidden = false; var h2 = a.hidden; \
                 a.src = 'https://img.test/x.png'; \
                 var rep = a.classList.replace('one', 'three'); \
                 var seen = []; a.classList.forEach(function(c){ seen.push(c); }); \
                 [a.localName, a.href, a.src, a.dataset.userId, h1, h2, a.getRootNode() === document, a.isSameNode(a), a.compareDocumentPosition(s), rep, a.classList.length, a.classList.item(0), seen.join(','), a.offsetParent === null].join('|')",
            )
            .expect("eval");
        assert_eq!(
            res,
            "\"a|https://ex.test|https://img.test/x.png|42|true|false|true|true|20|true|2|three|three,two|true\""
        );
    }

    #[test]
    fn missing_web_methods_comment_event_and_ns_attrs() {
        let mut engine = BoaEngine::new();
        let mut doc = Document::new();
        let root = doc.document_node();
        let html = doc.append_element(root, "html", vec![]).expect("html");
        let body = doc.append_element(html, "body", vec![]).expect("body");
        doc.append_element(body, "div", vec![("id".into(), "host".into())])
            .expect("div");
        engine.bridge().lock().unwrap().set_document(doc);
        let res = engine
            .eval(
                "var d = document.getElementById('host'); \
                 var c = document.createComment('x'); \
                 var ev = document.createEvent('Event'); ev.initEvent('custom', true, true); \
                 d.setAttributeNS('http://www.w3.org/1999/xlink', 'role', 'main'); \
                 var s = document.createElement('span'); \
                 d.insertAdjacentElement('beforeend', s); \
                 [c.nodeType, ev.type, d.getAttributeNS('', 'role'), d.hasAttributeNS('', 'role'), d.children.length, typeof d.animate, typeof d.checkVisibility, d.checkVisibility(), typeof window.postMessage, typeof window.alert, window.outerWidth > 0, document.getElementsByName('missing').length].join(':')",
            )
            .expect("eval");
        assert_eq!(
            res,
            "\"8:custom:main:true:1:function:function:true:function:function:true:0\""
        );
    }

    #[test]
    fn annex_b_substr_escape_unescape_and_trim_aliases() {
        let mut engine = BoaEngine::new();
        let res = engine
            .eval(
                "['exact'.substr(1), 'abcdef'.substr(-3, 2), 'abcdef'.substr(2, 0), 'abcdef'.substr(10), '  hi  '.trimLeft(), '  hi  '.trimRight(), unescape(escape('a b+é%')), typeof RegExp.prototype.compile].join('|')",
            )
            .expect("eval");
        assert_eq!(res, "\"xact|de|||hi  |  hi|a b+é%|function\"");
    }

    #[test]
    fn dynamic_script_insert_queues_fetch_and_fires_onload() {
        let mut engine = BoaEngine::new();
        let mut doc = Document::new();
        let root = doc.document_node();
        let html = doc.append_element(root, "html", Vec::new()).expect("html");
        let _head = doc.append_element(html, "head", Vec::new()).expect("head");
        engine.bridge().lock().unwrap().set_document(doc);
        engine
            .eval(
                "globalThis.log = []; \
                 var s = document.createElement('script'); \
                 s.src = 'https://example.com/chunk.js'; \
                 s.onload = function(ev) { globalThis.log.push('onload:' + (ev.target === this)); }; \
                 s.addEventListener('load', function(ev) { globalThis.log.push('listener:' + (this === s)); }); \
                 document.head.appendChild(s); \
                 document.head.appendChild(s);",
            )
            .expect("eval");
        let queued = engine.bridge().lock().unwrap().drain_fetches();
        assert_eq!(queued.len(), 1);
        assert_eq!(queued[0].url, "https://example.com/chunk.js");
        engine.resolve_fetch(
            queued[0].id,
            200,
            "application/javascript",
            "https://example.com/chunk.js",
            "globalThis.log.push('ran:' + (document.currentScript && document.currentScript.src));",
        );
        let log = engine.eval("globalThis.log.join('|')").expect("log");
        assert_eq!(
            log,
            "\"ran:https://example.com/chunk.js|onload:true|listener:true\""
        );
    }

    #[test]
    fn dynamic_script_skips_non_js_and_detached_and_loads_after_src_set() {
        let mut engine = BoaEngine::new();
        let mut doc = Document::new();
        let root = doc.document_node();
        let html = doc.append_element(root, "html", Vec::new()).expect("html");
        let _head = doc.append_element(html, "head", Vec::new()).expect("head");
        engine.bridge().lock().unwrap().set_document(doc);
        engine
            .eval(
                "var detached = document.createElement('script'); \
                 detached.src = 'https://example.com/detached.js'; \
                 var data = document.createElement('script'); \
                 data.type = 'application/json'; \
                 data.src = 'https://example.com/data.json'; \
                 document.head.appendChild(data); \
                 var late = document.createElement('script'); \
                 document.head.appendChild(late); \
                 late.src = 'https://example.com/late.js';",
            )
            .expect("eval");
        let queued = engine.bridge().lock().unwrap().drain_fetches();
        assert_eq!(queued.len(), 1);
        assert_eq!(queued[0].url, "https://example.com/late.js");
    }

    #[test]
    fn dynamic_link_stylesheet_fetches_css_and_fires_onload() {
        let mut engine = BoaEngine::new();
        let mut doc = Document::new();
        let root = doc.document_node();
        let html = doc.append_element(root, "html", Vec::new()).expect("html");
        let _head = doc.append_element(html, "head", Vec::new()).expect("head");
        engine.bridge().lock().unwrap().set_document(doc);
        engine
            .eval(
                "globalThis.cssLoaded = false; \
                 var l = document.createElement('link'); \
                 l.rel = 'stylesheet'; \
                 l.href = 'https://example.com/theme.css'; \
                 l.onload = function() { globalThis.cssLoaded = true; }; \
                 document.head.appendChild(l);",
            )
            .expect("eval");
        let queued = engine.bridge().lock().unwrap().drain_fetches();
        assert_eq!(queued.len(), 1);
        engine.resolve_fetch(
            queued[0].id,
            200,
            "text/css",
            "https://example.com/theme.css",
            ".hero { opacity: 1; }",
        );
        let css = engine.bridge().lock().unwrap().drain_dynamic_css();
        assert_eq!(css, vec![".hero { opacity: 1; }"]);
        assert_eq!(engine.eval("globalThis.cssLoaded").expect("loaded"), "true");
    }

    #[test]
    fn drain_fetches_up_to_preserves_remaining_fifo() {
        let bridge = DomBridge::new();
        for i in 1..=5u64 {
            let id = bridge.next_fetch_id();
            bridge.push_fetch(FetchRequest {
                id,
                url: format!("https://example.com/{i}"),
                method: "GET".to_owned(),
                content_type: None,
                headers: Vec::new(),
                body: Vec::new(),
            });
        }
        let first = bridge.drain_fetches_up_to(2);
        let second = bridge.drain_fetches_up_to(2);
        let third = bridge.drain_fetches_up_to(10);
        assert_eq!(
            first.iter().map(|r| r.url.as_str()).collect::<Vec<_>>(),
            vec!["https://example.com/1", "https://example.com/2"]
        );
        assert_eq!(
            second.iter().map(|r| r.url.as_str()).collect::<Vec<_>>(),
            vec!["https://example.com/3", "https://example.com/4"]
        );
        assert_eq!(
            third.iter().map(|r| r.url.as_str()).collect::<Vec<_>>(),
            vec!["https://example.com/5"]
        );
    }

    #[test]
    fn dynamic_script_ctor_lexical_does_not_panic() {
        let mut engine = BoaEngine::new();
        let mut doc = Document::new();
        let root = doc.document_node();
        let html = doc.append_element(root, "html", Vec::new()).expect("html");
        let _head = doc.append_element(html, "head", Vec::new()).expect("head");
        engine.bridge().lock().unwrap().set_document(doc);
        engine
            .eval(
                "var s = document.createElement('script'); \
                 s.src = 'https://example.com/ctor.js'; \
                 document.head.appendChild(s);",
            )
            .expect("eval");
        let queued = engine.bridge().lock().unwrap().drain_fetches();
        assert_eq!(queued.len(), 1);
        engine.resolve_fetch(
            queued[0].id,
            200,
            "application/javascript",
            "https://example.com/ctor.js",
            "class CtorBox { constructor() { const a = 10; let b = 32; this.v = a + b; } } globalThis.ctorVal = new CtorBox().v;",
        );
        assert_eq!(engine.eval("globalThis.ctorVal").expect("ctorVal"), "42");
    }

    #[test]
    fn message_channel_and_window_post_message_deliver_async() {
        let mut engine = BoaEngine::new();
        engine
            .eval(
                "globalThis.msgs = []; \
                 var ch = new MessageChannel(); \
                 ch.port1.onmessage = function(ev) { globalThis.msgs.push('p1:' + ev.data); }; \
                 ch.port1.addEventListener('message', function(ev) { globalThis.msgs.push('l1:' + ev.data); }); \
                 ch.port2.postMessage('tick'); \
                 window.addEventListener('message', function(ev) { globalThis.msgs.push('win:' + ev.data); }); \
                 window.postMessage('hi', '*'); \
                 var closedCh = new MessageChannel(); \
                 closedCh.port1.onmessage = function() { globalThis.msgs.push('bad'); }; \
                 closedCh.port1.close(); \
                 closedCh.port2.postMessage('drop');",
            )
            .expect("eval");
        assert_eq!(engine.eval("globalThis.msgs.length").expect("sync"), "0");
        assert!(engine.run_event_loop_turn() >= 2);
        assert_eq!(
            engine.eval("globalThis.msgs.join('|')").expect("async"),
            "\"p1:tick|l1:tick|win:hi\""
        );
    }

    #[test]
    fn dynamic_resource_url_dedup_skips_seeded_and_duplicate_urls() {
        let mut engine = BoaEngine::new();
        let mut doc = Document::new();
        let root = doc.document_node();
        let html = doc.append_element(root, "html", Vec::new()).expect("html");
        let head = doc.append_element(html, "head", Vec::new()).expect("head");
        let _existing = doc
            .append_element(
                head,
                "script",
                vec![(
                    "src".to_owned(),
                    "https://example.com/initial.js".to_owned(),
                )],
            )
            .expect("script");
        let _existing_css = doc
            .append_element(
                head,
                "link",
                vec![
                    ("rel".to_owned(), "stylesheet".to_owned()),
                    ("href".to_owned(), "https://example.com/base.css".to_owned()),
                ],
            )
            .expect("link");
        engine.bridge().lock().unwrap().set_document(doc);
        engine
            .eval(
                "globalThis.__featherSeedInitialResources(); \
                 globalThis.loads = 0; \
                 var s1 = document.createElement('script'); \
                 s1.src = 'https://example.com/initial.js'; \
                 s1.onload = function() { globalThis.loads++; }; \
                 document.head.appendChild(s1); \
                 var l1 = document.createElement('link'); \
                 l1.rel = 'stylesheet'; \
                 l1.href = 'https://example.com/base.css'; \
                 l1.onload = function() { globalThis.loads++; }; \
                 document.head.appendChild(l1); \
                 var s2 = document.createElement('script'); \
                 s2.src = 'https://example.com/lazy.js'; \
                 document.head.appendChild(s2); \
                 var s3 = document.createElement('script'); \
                 s3.src = 'https://example.com/lazy.js'; \
                 s3.onload = function() { globalThis.loads++; }; \
                 document.head.appendChild(s3);",
            )
            .expect("eval");
        let queued = engine.bridge().lock().unwrap().drain_fetches();
        assert_eq!(queued.len(), 1);
        assert_eq!(queued[0].url, "https://example.com/lazy.js");
        assert_eq!(engine.eval("globalThis.loads").expect("loads"), "3");
    }

    #[test]
    fn dynamic_style_element_queues_css_on_insert_and_text_update() {
        let mut engine = BoaEngine::new();
        let mut doc = Document::new();
        let root = doc.document_node();
        let html = doc.append_element(root, "html", Vec::new()).expect("html");
        let _head = doc.append_element(html, "head", Vec::new()).expect("head");
        engine.bridge().lock().unwrap().set_document(doc);
        engine
            .eval(
                "var s1 = document.createElement('style'); \
                 s1.textContent = '.a { color: red; }'; \
                 document.head.appendChild(s1); \
                 var s2 = document.createElement('style'); \
                 document.head.appendChild(s2); \
                 s2.textContent = '.b { color: blue; }';",
            )
            .expect("eval");
        let css = engine.bridge().lock().unwrap().drain_dynamic_css();
        assert_eq!(css, vec![".a { color: red; }", ".b { color: blue; }"]);
    }

    #[test]
    fn document_ready_state_transitions_and_template_content() {
        let mut engine = BoaEngine::new();
        let mut doc = Document::new();
        let root = doc.document_node();
        let html = doc.append_element(root, "html", Vec::new()).expect("html");
        let tpl = doc
            .append_element(html, "template", Vec::new())
            .expect("tpl");
        let _link = doc
            .append_element(
                tpl,
                "link",
                vec![("rel".to_owned(), "stylesheet".to_owned())],
            )
            .expect("link");
        engine.bridge().lock().unwrap().set_document(doc);
        let res = engine
            .eval(
                "var states = [document.readyState]; \
                 document.addEventListener('readystatechange', function() { states.push('rs:' + document.readyState); }); \
                 document.addEventListener('DOMContentLoaded', function() { states.push('dcl:' + document.readyState); }); \
                 window.addEventListener('load', function() { states.push('load:' + document.readyState); }); \
                 globalThis.__featherDispatchLifecycle(); \
                 var t = document.querySelector('template'); \
                 var hasLink = !!(t && t.content && t.content.querySelector('link[rel=\"stylesheet\"]')); \
                 states.join('|') + '#' + hasLink;",
            )
            .expect("eval");
        assert_eq!(
            res,
            "\"loading|rs:interactive|dcl:interactive|rs:complete|load:complete#true\""
        );
    }

    #[test]
    fn fetch_response_uses_full_headers_api() {
        let mut engine = BoaEngine::new();
        engine
            .eval(
                "globalThis.hdr = ''; \
                 fetch('https://example.com/data').then(function(r) { \
                   globalThis.hdr = [ \
                     r.headers.has('content-type'), \
                     r.headers.has('x-missing'), \
                     r.headers.get('Content-Type'), \
                     typeof r.headers.forEach, \
                     typeof r.clone, \
                     typeof r.arrayBuffer \
                   ].join('|'); \
                 });",
            )
            .expect("eval");
        let queued = engine.bridge().lock().unwrap().drain_fetches();
        assert_eq!(queued.len(), 1);
        engine.resolve_fetch(
            queued[0].id,
            200,
            "application/javascript",
            "https://example.com/data",
            "ok",
        );
        assert_eq!(
            engine.eval("globalThis.hdr").expect("hdr"),
            "\"true|false|application/javascript|function|function|function\""
        );
    }

    #[test]
    fn url_search_params_foreach_iterators_and_url_sync() {
        let mut engine = BoaEngine::new();
        let res = engine
            .eval(
                "var p = new URLSearchParams({ a: '1', b: '2' }); \
                 var u = new URL('https://example.com/p'); \
                 p.forEach(function(v, k) { u.searchParams.set(k, v); }); \
                 var pairs = []; for (var e of new URLSearchParams([['x','9'],['x','8']])) pairs.push(e.join('=')); \
                 [u.toString(), p.size, p.getAll('a').join(','), pairs.join(','), new URL('//cdn.test/a.js', 'https://ex.test/').href].join('|')",
            )
            .expect("eval");
        assert_eq!(
            res,
            "\"https://example.com/p?a=1&b=2|2|1|x=9,x=8|https://cdn.test/a.js\""
        );
    }

    #[test]
    fn recursion_limit_allows_200_frames_and_bounds_runaway() {
        let mut engine = BoaEngine::new();
        let ok = engine
            .eval("function d(n) { return n <= 0 ? 0 : 1 + d(n - 1); } d(200);")
            .expect("200-deep recursion should succeed");
        assert_eq!(ok, "200");
        assert!(engine
            .eval("function inf() { return inf(); } inf();")
            .is_err());
    }

    #[test]
    fn custom_elements_create_element_runs_constructor_and_prototype() {
        let mut engine = BoaEngine::new();
        let mut doc = Document::new();
        let root = doc.document_node();
        let html = doc.append_element(root, "html", vec![]).expect("html");
        doc.append_element(html, "body", vec![]).expect("body");
        engine
            .bridge()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_document(doc);
        let res = engine
            .eval(
                "class InnerEl extends HTMLElement { \
                   constructor() { super(); this.kind = 'inner'; } \
                 } \
                 class FrameEl extends HTMLElement { \
                   constructor() { \
                     super(); \
                     this.delegate = { ok: true }; \
                     this.child = document.createElement('x-inner'); \
                   } \
                   ping() { return 42; } \
                 } \
                 customElements.define('x-inner', InnerEl); \
                 customElements.define('x-frame', FrameEl); \
                 var el = document.createElement('x-frame'); \
                 [el instanceof FrameEl, el instanceof HTMLElement, !!(el.delegate && el.delegate.ok), !!(el.child && el.child.kind === 'inner'), typeof el.ping === 'function' ? el.ping() : -1, el.tagName, typeof globalThis.__featherUpgradeCE].join('|')",
            )
            .expect("eval");
        assert_eq!(res, "\"true|true|true|true|42|X-FRAME|function\"");
    }

    #[test]
    fn fetch_request_preserves_method_headers_body_and_url_normalizes_dots() {
        let mut engine = BoaEngine::new();
        let u = engine
            .eval(
                "[new URL('./chunk.js', 'https://ex.test/a/b/entry.js?x=1/2').href, \
                  new URL('../up.js', 'https://ex.test/a/b/entry.js').href, \
                  new URL('./x.js', 'https://ex.test').href].join('|')",
            )
            .expect("url");
        assert_eq!(
            u,
            "\"https://ex.test/a/b/chunk.js|https://ex.test/a/up.js|https://ex.test/x.js\""
        );
        engine
            .eval(
                "var req = new Request('https://ex.test/rpc', { method: 'POST', headers: { 'Content-Type': 'application/json', 'X-Same-Domain': '1' }, body: '{\"a\":1}' }); \
                 fetch(req);",
            )
            .expect("fetch");
        let reqs = engine
            .bridge()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain_fetches_up_to(4);
        assert_eq!(reqs.len(), 1);
        assert_eq!(reqs[0].method, "POST");
        assert_eq!(reqs[0].content_type.as_deref(), Some("application/json"));
        assert_eq!(reqs[0].body, br#"{"a":1}"#);
        assert!(reqs[0]
            .headers
            .iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("x-same-domain") && v == "1"));
    }

    #[test]
    fn dynamic_import_awaits_pending_shared_dependency() {
        let mut engine = BoaEngine::new();
        engine
            .eval(
                "globalThis.__res = []; \
                 var pA = globalThis.__featherDynamicImport('https://ex.test/a.js'); \
                 var pB = globalThis.__featherDynamicImport('https://ex.test/b.js'); \
                 Promise.all([pA, pB]).then(function(vs) { \
                   globalThis.__res = vs.map(function(v) { return v.val; }); \
                 });",
            )
            .expect("start imports");
        let reqs = engine
            .bridge()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain_fetches_up_to(8);
        assert_eq!(reqs.len(), 2);
        let id_a = reqs
            .iter()
            .find(|r| r.url.ends_with("/a.js"))
            .expect("a")
            .id;
        let id_b = reqs
            .iter()
            .find(|r| r.url.ends_with("/b.js"))
            .expect("b")
            .id;
        engine.resolve_fetch(
            id_a,
            200,
            "application/javascript",
            "https://ex.test/a.js",
            "import { fn } from './shared.js'; export const val = fn('A');",
        );
        engine.resolve_fetch(
            id_b,
            200,
            "application/javascript",
            "https://ex.test/b.js",
            "import { fn } from './shared.js'; export const val = fn('B');",
        );
        engine.run_event_loop_turn();
        let reqs2 = engine
            .bridge()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain_fetches_up_to(8);
        assert_eq!(reqs2.len(), 1, "shared.js must be fetched exactly once");
        engine.resolve_fetch(
            reqs2[0].id,
            200,
            "application/javascript",
            "https://ex.test/shared.js",
            "export const fn = x => 'ok:' + x;",
        );
        engine.run_event_loop_turn();
        engine.run_event_loop_turn();
        assert_eq!(
            engine.eval("globalThis.__res.join(',')").expect("res"),
            "\"ok:A,ok:B\""
        );
    }

    #[test]
    fn form_default_value_and_default_checked_work() {
        let mut engine = BoaEngine::new();
        let mut doc = Document::new();
        let root = doc.document_node();
        let html = doc.append_element(root, "html", vec![]).expect("html");
        doc.append_element(html, "body", vec![]).expect("body");
        engine
            .bridge()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_document(doc);
        let res = engine
            .eval(
                "var ta = document.createElement('textarea'); \
                 var empty = ta.defaultValue.replace(/x/g, ''); \
                 ta.defaultValue = 'hi'; \
                 var inp = document.createElement('input'); \
                 inp.defaultValue = 'abc'; \
                 inp.defaultChecked = true; \
                 var c1 = inp.defaultChecked; \
                 inp.defaultChecked = false; \
                 [empty, ta.defaultValue, inp.defaultValue, c1, inp.defaultChecked].join('|')",
            )
            .expect("eval");
        assert_eq!(res, "\"|hi|abc|true|false\"");
    }

    #[test]
    fn custom_elements_define_upgrades_existing_dom_and_calls_connected_callback() {
        let mut engine = BoaEngine::new();
        let mut doc = Document::new();
        let root = doc.document_node();
        let html = doc.append_element(root, "html", vec![]).expect("html");
        let body = doc.append_element(html, "body", vec![]).expect("body");
        let hero = doc
            .append_element(
                body,
                "x-hero",
                vec![("style".to_string(), "opacity:0".to_string())],
            )
            .expect("hero");
        doc.append_child(hero, feather_dom::NodeData::Text("Hello".to_string()))
            .expect("text");
        assert_eq!(doc.get_attr(hero, "style"), Some("opacity:0"));
        engine
            .bridge()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_document(doc);
        let res = engine
            .eval(
                "class HeroEl extends HTMLElement { \
                   constructor() { super(); this.booted = (this.booted || 0) + 1; } \
                   connectedCallback() { \
                     this.connected = (this.connected || 0) + 1; \
                     this.style.removeProperty('opacity'); \
                     this.setAttribute('data-hydrated', '1'); \
                   } \
                 } \
                 customElements.define('x-hero', HeroEl); \
                 var a = document.querySelector('x-hero'); \
                 var b = document.querySelector('x-hero'); \
                 var st = a.getAttribute('style') || ''; \
                 [a instanceof HeroEl, a === b, a.booted, a.connected, a.getAttribute('data-hydrated'), st.indexOf('opacity') === -1].join('|')",
            )
            .expect("eval");
        assert_eq!(res, "\"true|true|1|1|1|true\"");
    }

    #[test]
    fn custom_elements_append_child_triggers_connected_callback_once_on_connect() {
        let mut engine = BoaEngine::new();
        let mut doc = Document::new();
        let root = doc.document_node();
        let html = doc.append_element(root, "html", vec![]).expect("html");
        doc.append_element(html, "body", vec![]).expect("body");
        engine
            .bridge()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_document(doc);
        let res = engine
            .eval(
                "class CardEl extends HTMLElement { \
                   constructor() { super(); this.connected = 0; } \
                   connectedCallback() { this.connected += 1; } \
                 } \
                 customElements.define('x-card', CardEl); \
                 var c = document.createElement('x-card'); \
                 var before = c.connected; \
                 document.body.appendChild(c); \
                 var after = c.connected; \
                 document.body.appendChild(c); \
                 [c instanceof CardEl, before, after, c.connected].join('|')",
            )
            .expect("eval");
        assert_eq!(res, "\"true|0|1|1\"");
    }

    #[test]
    fn custom_elements_upgrade_upgrades_detached_subtree_without_connecting() {
        let mut engine = BoaEngine::new();
        let mut doc = Document::new();
        let root = doc.document_node();
        let html = doc.append_element(root, "html", vec![]).expect("html");
        doc.append_element(html, "body", vec![]).expect("body");
        engine
            .bridge()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_document(doc);
        let res = engine
            .eval(
                "class WidgetEl extends HTMLElement { \
                   constructor() { super(); this.booted = 1; this.connected = 0; } \
                   connectedCallback() { this.connected += 1; } \
                 } \
                 var wrap = document.createElement('div'); \
                 var w = document.createElement('x-widget'); \
                 wrap.appendChild(w); \
                 customElements.define('x-widget', WidgetEl); \
                 customElements.upgrade(wrap); \
                 var instBefore = w instanceof WidgetEl; \
                 var bootBefore = w.booted; \
                 var connBefore = w.connected; \
                 document.body.appendChild(wrap); \
                 [instBefore, bootBefore, connBefore, w.connected].join('|')",
            )
            .expect("eval");
        assert_eq!(res, "\"true|1|0|1\"");
    }

    #[test]
    fn query_selector_supports_attribute_operators() {
        let mut engine = BoaEngine::new();
        let mut doc = Document::new();
        let root = doc.document_node();
        let html = doc.append_element(root, "html", vec![]).expect("html");
        let body = doc.append_element(html, "body", vec![]).expect("body");
        doc.append_element(
            body,
            "div",
            vec![
                ("id".into(), "t1".into()),
                ("data-target".into(), "react-app.embeddedData".into()),
                ("lang".into(), "en".into()),
                ("href".into(), "https://github.com/home".into()),
                ("src".into(), "/assets/app.js".into()),
                ("class".into(), "mktg-hero-wrap".into()),
                ("data-kind".into(), "primary".into()),
            ],
        )
        .expect("t1");
        doc.append_element(
            body,
            "div",
            vec![
                ("id".into(), "t2".into()),
                (
                    "data-target".into(),
                    "foo react-app.embeddedData bar".into(),
                ),
                ("lang".into(), "en-US".into()),
            ],
        )
        .expect("t2");
        doc.append_element(
            body,
            "div",
            vec![
                ("id".into(), "t3".into()),
                ("data-target".into(), "react-app.embedded".into()),
                ("lang".into(), "english".into()),
            ],
        )
        .expect("t3");
        engine
            .bridge()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_document(doc);
        let res = engine
            .eval(
                "var words = Array.from(document.querySelectorAll('[data-target~=\"react-app.embeddedData\"]')).map(function(e){return e.id;}).join(','); \
                 var langs = Array.from(document.querySelectorAll('[lang|=\"en\"]')).map(function(e){return e.id;}).join(','); \
                 var pfx = document.querySelector('[href^=\"https://\"]').id; \
                 var sfx = document.querySelector('[src$=\".js\"]').id; \
                 var sub = document.querySelector('[class*=\"hero\"]').id; \
                 var ci = document.querySelector('[data-kind=\"PRIMARY\" i]').id; \
                 [words, langs, pfx, sfx, sub, ci].join('|')",
            )
            .expect("eval");
        assert_eq!(res, "\"t1,t2|t1,t2|t1|t1|t1|t1\"");
    }

    #[test]
    fn custom_element_prototype_getters_and_catalyst_target_query() {
        let mut engine = BoaEngine::new();
        let mut doc = Document::new();
        let root = doc.document_node();
        let html = doc.append_element(root, "html", vec![]).expect("html");
        let body = doc.append_element(html, "body", vec![]).expect("body");
        let app = doc
            .append_element(
                body,
                "react-app",
                vec![("app-name".into(), "landing-pages".into())],
            )
            .expect("react-app");
        let script = doc
            .append_element(
                app,
                "script",
                vec![
                    ("type".into(), "application/json".into()),
                    ("data-target".into(), "react-app.embeddedData".into()),
                ],
            )
            .expect("script");
        doc.append_child(script, feather_dom::NodeData::Text("{\"ok\":true}".into()))
            .expect("json");
        engine
            .bridge()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_document(doc);
        let res = engine
            .eval(
                "class Base extends HTMLElement { \
                   get name() { return this.getAttribute(this.nameAttribute); } \
                   connectedCallback() { \
                     var t = this.querySelector('[data-target~=\"react-app.embeddedData\"]'); \
                     this.setAttribute('data-found', this.name + ':' + (t ? t.textContent : 'none')); \
                   } \
                 } \
                 class App extends Base { \
                   nameAttribute = 'app-name'; \
                   open() { return 'opened'; } \
                 } \
                 customElements.define('react-app', App); \
                 var el = document.querySelector('react-app'); \
                 [el.name, el.getAttribute('data-found'), el.open()].join('|')",
            )
            .expect("eval");
        assert_eq!(
            res,
            "\"landing-pages|landing-pages:{\\\"ok\\\":true}|opened\""
        );
    }

    #[test]
    fn document_standard_metadata_properties_and_report_error() {
        let mut engine = BoaEngine::new();
        let mut doc = Document::new();
        let root = doc.document_node();
        let html = doc.append_element(root, "html", vec![]).expect("html");
        doc.append_element(html, "body", vec![]).expect("body");
        engine
            .bridge()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_document(doc);
        let res = engine
            .eval(
                "var refOk = typeof document.referrer === 'string' && document.referrer === '' && document.referrer.indexOf('#') === -1; \
                 var urlOk = typeof document.URL === 'string' && document.URL.length > 0 && document.documentURI === document.URL; \
                 var csOk = document.characterSet === 'UTF-8' && document.charset === 'UTF-8' && document.inputEncoding === 'UTF-8'; \
                 var metaOk = document.compatMode === 'CSS1Compat' && document.contentType === 'text/html'; \
                 reportError(new Error('boom')); \
                 [refOk, urlOk, csOk, metaOk].join('|')",
            )
            .expect("eval");
        assert_eq!(res, "\"true|true|true|true\"");
        let logs = engine
            .bridge()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain_console();
        assert!(
            logs.iter().any(|(lvl, msg)| lvl == "error"
                && msg.contains("reportError:")
                && msg.contains("boom")),
            "expected reportError in console logs, got {logs:?}"
        );
    }

    #[test]
    fn meta_element_reflects_content_attribute_without_breaking_template() {
        let mut engine = BoaEngine::new();
        let mut doc = Document::new();
        let root = doc.document_node();
        let html = doc.append_element(root, "html", vec![]).expect("html");
        let head = doc.append_element(html, "head", vec![]).expect("head");
        doc.append_element(
            head,
            "meta",
            vec![
                ("name".into(), "visitor-payload".into()),
                ("content".into(), "abc".into()),
            ],
        )
        .expect("meta1");
        doc.append_element(head, "meta", vec![("name".into(), "empty".into())])
            .expect("meta2");
        let tpl = doc.append_element(html, "template", vec![]).expect("tpl");
        doc.append_element(tpl, "link", vec![("rel".into(), "stylesheet".into())])
            .expect("link");
        engine
            .bridge()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_document(doc);
        let res = engine
            .eval(
                "var m1 = document.querySelector('meta[name=\"visitor-payload\"]'); \
                 var before = m1.content; \
                 m1.content = 'xyz'; \
                 var afterAttr = m1.getAttribute('content'); \
                 var m2 = document.querySelector('meta[name=\"empty\"]'); \
                 var emptyVal = m2.content; \
                 var t = document.querySelector('template'); \
                 var tplOk = !!(t && t.content && t.content.querySelector('link[rel=\"stylesheet\"]')); \
                 [before, m1.content, afterAttr, emptyVal, tplOk].join('|')",
            )
            .expect("eval");
        assert_eq!(res, "\"abc|xyz|xyz||true\"");
    }

    #[test]
    fn dom_wrapper_identity_and_react_expandos_preserved() {
        let mut engine = BoaEngine::new();
        let mut doc = Document::new();
        let root = doc.document_node();
        let html = doc.append_element(root, "html", vec![]).expect("html");
        let body = doc.append_element(html, "body", vec![]).expect("body");
        let el = doc
            .append_element(body, "div", vec![("id".into(), "x".into())])
            .expect("div");
        doc.append_text(el, "hello").expect("txt");
        engine
            .bridge()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_document(doc);
        let res = engine
            .eval(
                "var a = document.getElementById('x'); \
                 var b = document.querySelector('#x'); \
                 a.__reactFiber = 42; \
                 var wm = new WeakMap(); wm.set(a, 'ok'); \
                 var s = new Set([a]); \
                 a.setAttribute('data-foo-bar', 'baz'); \
                 var dsAfterSet = document.querySelector('#x').dataset.fooBar; \
                 a.removeAttribute('data-foo-bar'); \
                 var dsAfterRem = document.querySelector('#x').dataset.fooBar === undefined; \
                 [a === b, b.__reactFiber, wm.get(b), s.has(b), a.firstChild === a.lastChild, a.parentNode.firstElementChild === a, dsAfterSet, dsAfterRem].join('|')",
            )
            .expect("eval");
        assert_eq!(res, "\"true|42|ok|true|true|true|baz|true\"");

        // Replacing the document via set_document must invalidate cached wrappers cleanly.
        let mut doc2 = Document::new();
        let r2 = doc2.document_node();
        let h2 = doc2.append_element(r2, "html", vec![]).expect("html2");
        let b2 = doc2.append_element(h2, "body", vec![]).expect("body2");
        doc2.append_element(b2, "span", vec![("id".into(), "x".into())])
            .expect("span2");
        engine
            .bridge()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_document(doc2);
        let res2 = engine
            .eval(
                "var cur = document.getElementById('x'); \
                 [cur.tagName, cur !== a, cur.__reactFiber === undefined].join('|')",
            )
            .expect("eval2");
        assert_eq!(res2, "\"SPAN|true|true\"");
    }

    #[test]
    fn comment_text_and_document_fragment_dom_semantics() {
        let mut engine = BoaEngine::new();
        let mut doc = Document::new();
        let root = doc.document_node();
        let html = doc.append_element(root, "html", vec![]).expect("html");
        doc.append_element(html, "body", vec![]).expect("body");
        engine
            .bridge()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_document(doc);
        let res = engine
            .eval(
                "var host = document.createElement('div'); \
                 document.body.appendChild(host); \
                 var c = document.createComment('hi'); \
                 var t = document.createTextNode('alpha'); \
                 host.appendChild(c); \
                 host.insertBefore(t, c); \
                 c.data = 'updated'; \
                 t.nodeValue = 'beta'; \
                 var hostText = host.textContent; \
                 host.removeChild(c); \
                 var frag = document.createDocumentFragment(); \
                 var s1 = document.createElement('span'); s1.textContent = '1'; \
                 var s2 = document.createElement('b'); s2.textContent = '2'; \
                 frag.appendChild(s1); frag.appendChild(s2); \
                 host.insertBefore(frag, t); \
                 var order = Array.from(host.childNodes).map(function(n){ return n.nodeType + ':' + n.textContent; }).join(','); \
                 var emptyFrag = document.createDocumentFragment(); \
                 host.appendChild(emptyFrag); \
                 [c.nodeType, c.nodeName, c.data, c.nodeValue, c.textContent, t.nodeType, t.data, t.length, frag.nodeType, frag.nodeName, hostText, order, Node.ELEMENT_NODE, Node.TEXT_NODE, Node.COMMENT_NODE, Node.DOCUMENT_FRAGMENT_NODE, Node.DOCUMENT_POSITION_DISCONNECTED].join('|')",
            )
            .expect("eval");
        assert_eq!(
            res,
            "\"8|#comment|updated|updated|updated|3|beta|4|11|#document-fragment|beta|1:1,1:2,3:beta|1|3|8|11|1\""
        );
    }

    #[test]
    fn static_module_marks_loaded_for_dynamic_import_dedup() {
        let mut engine = BoaEngine::new();
        let src = "globalThis.__modRuns = (globalThis.__modRuns || 0) + 1; export const count = globalThis.__modRuns;";
        let transpiled =
            crate::transpile_module_to_script(src, "https://ex.test/react.js", |spec| {
                spec.to_owned()
            });
        engine.eval(&transpiled).expect("eval static module");
        let loaded = engine
            .eval(
                "globalThis.__featherLoadedModules['https://ex.test/react.js'] === true && globalThis.__modRuns === 1",
            )
            .expect("loaded flag");
        assert_eq!(loaded, "true");

        engine
            .eval(
                "globalThis.__dynCount = -1; \
                 globalThis.__featherDynamicImport('https://ex.test/react.js').then(function(m) { \
                   globalThis.__dynCount = m.count; \
                 });",
            )
            .expect("dynamic import");
        let _ = engine.run_event_loop_turn();
        let res = engine
            .eval("[globalThis.__dynCount, globalThis.__modRuns].join('|')")
            .expect("verify counts");
        assert_eq!(res, "\"1|1\"");
        let fetches = engine
            .bridge()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain_fetches_up_to(8);
        assert!(
            fetches.is_empty(),
            "dynamic import re-fetched already-loaded static module: {fetches:?}"
        );
    }

    #[test]
    fn self_redefining_lazy_getter_does_not_poison_inline_cache() {
        let mut engine = BoaEngine::new();
        let res = engine
            .eval(
                "function makeSchema(raw) { \
                   var t = {}; \
                   function build() { \
                     var n = { a: raw.a, b: raw.b }; \
                     Object.defineProperty(t, 'shape', { value: n }); \
                     return n; \
                   } \
                   Object.defineProperty(t, 'shape', { get: build, configurable: true }); \
                   return t; \
                 } \
                 var s1 = makeSchema({ a: 1, b: 2 }); \
                 var s2 = makeSchema({ a: 3, b: 4 }); \
                 function readKeys(e) { return Object.keys(e.shape).join(',') + ':' + Object.getOwnPropertySymbols(e.shape).length; } \
                 var r1a = readKeys(s1); \
                 var r1b = readKeys(s1); \
                 var r2a = readKeys(s2); \
                 var r2b = readKeys(s2); \
                 var d1 = Object.getOwnPropertyDescriptor(s1, 'shape'); \
                 var rd = Reflect.getOwnPropertyDescriptor(s1, 'shape'); \
                 var sym = Symbol('z'); \
                 var obj = {}; \
                 Object.defineProperty(obj, sym, { get: function() { return 10; }, configurable: true }); \
                 Reflect.defineProperty(obj, sym, { value: 20, writable: true, enumerable: true, configurable: true }); \
                 obj[sym] = 30; \
                 var afterSymWrite = obj[sym]; \
                 Object.defineProperty(obj, sym, { get: function() { return 40; } }); \
                 var afterBackToAcc = Object.getOwnPropertyDescriptor(obj, sym); \
                 var backToAccOk = afterBackToAcc.get() === 40 && afterBackToAcc.set === undefined; \
                 delete obj[sym]; \
                 var afterDeleteDesc = Object.getOwnPropertyDescriptor(obj, sym) === undefined; \
                 Object.defineProperty(obj, 'g', { get: function() { return 1; }, configurable: true }); \
                 Object.defineProperty(obj, 'g', { value: 2, configurable: false }); \
                 Object.defineProperty(obj, 'g', {}); \
                 Object.defineProperty(obj, 'g', { configurable: false }); \
                 var sealedVal = obj.g; \
                 Object.defineProperty(obj, 'r', { get: function() { return 5; }, configurable: true }); \
                 Object.defineProperty(obj, 'r', { value: 6, configurable: true }); \
                 delete obj.r; \
                 obj.r = 99; \
                 var recreated = Object.getOwnPropertyDescriptor(obj, 'r'); \
                 [r1a, r1b, r2a, r2b, d1.value.a, d1.writable, d1.enumerable, d1.configurable, d1.get === undefined, rd.value.b, rd.get === undefined, afterSymWrite, backToAccOk, afterDeleteDesc, sealedVal, recreated.value, recreated.writable].join('|')",
            )
            .expect("eval");
        assert_eq!(
            res,
            "\"a,b:0|a,b:0|a,b:0|a,b:0|1|false|false|true|true|2|true|30|true|true|2|99|true\""
        );
    }

    #[test]
    fn url_can_parse_parse_and_scheme_validation() {
        let mut engine = BoaEngine::new();
        let res = engine
            .eval(
                "var fUrl = new URL('file:///tmp/a?x=1'); \
                 fUrl.searchParams.set('y', '2'); \
                 var checks = [ \
                   URL.canParse('https://github.com/pricing'), \
                   URL.canParse('/pricing'), \
                   URL.canParse('/pricing', 'https://github.com'), \
                   URL.canParse('//cdn.test/a.png'), \
                   URL.canParse('//cdn.test/a.png', 'https://github.com'), \
                   URL.canParse('//cdn.test/a.png', 'about:blank'), \
                   URL.canParse('//cdn.test/a.png', 'https://'), \
                   URL.canParse(Symbol('x'), 'https://github.com'), \
                   URL.canParse('not a url'), \
                   URL.canParse('https://'), \
                   URL.parse('/pricing') === null, \
                   URL.parse('/pricing', 'https://github.com').href, \
                   URL.parse('mailto:hi@example.com').protocol, \
                   URL.parse('javascript:void(0)').protocol, \
                   typeof URL.createObjectURL === 'function', \
                   typeof URL.revokeObjectURL === 'function', \
                   new URL('?q=1', 'https://github.com/a/b?old=1#x').href, \
                   new URL('#sec', 'https://github.com/a/b?old=1#x').href, \
                   new URL(undefined, 'https://github.com/').href, \
                   fUrl.href \
                 ]; \
                 checks.join('|')",
            )
            .expect("eval");
        assert_eq!(
            res,
            "\"true|false|true|false|true|false|false|false|false|false|true|https://github.com/pricing|mailto:|javascript:|true|true|https://github.com/a/b?q=1|https://github.com/a/b?old=1#sec|https://github.com/undefined|file:///tmp/a?x=1&y=2\""
        );
    }
    #[test]
    fn dom_measurement_apis_read_host_layout_snapshot() {
        let mut engine = BoaEngine::new();
        let mut doc = Document::new();
        let root = doc.document_node();
        let box_el = doc
            .append_element(root, "div", vec![("id".into(), "box".into())])
            .expect("div");
        engine.bridge().lock().unwrap().set_document(doc);
        let mut rects = std::collections::HashMap::new();
        rects.insert(u64::from(box_el), [10.0_f32, 20.0, 300.0, 40.0]);
        engine.bridge().lock().unwrap().set_layout_rects(rects);
        let out = engine
            .eval(
                "(function(){var el=document.getElementById('box');var r=el.getBoundingClientRect();return [r.x,r.y,r.width,r.height,r.right,r.bottom,el.clientWidth,el.offsetHeight,el.scrollWidth,el.getClientRects().length].join(',');})()",
            )
            .expect("measure");
        assert_eq!(out, "\"10,20,300,40,310,60,300,40,300,1\"");
    }
}
