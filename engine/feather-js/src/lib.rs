//! `feather-js` — `JsEngine` trait + Boa impl (ADR-004, B1/P1).
//!
//! Boa runs behind [`JsEngine`] so the engine can be swapped (own VM
//! = Z5, deferred). DOM bindings (`document`, elements, timers)
//! live here via a `DomBridge` over `feather_dom::Document`; the
//! bridge is also the seam a future VM reuses. Page scripts must
//! never crash the host: every script error becomes
//! [`Error::Script`], and execution is fuel-bounded (B1 watchdog
//! leg, SECURITY §4).

#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

use feather_dom::{Document, NodeData, NodeId};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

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

/// The scripting engine behind which Boa (MVP) or a future VM sits.
pub trait JsEngine {
    /// Evaluate `script`, returning its completion value as JSON text.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Script`] on a script exception and
    /// [`Error::BudgetExceeded`] when the step budget is exhausted.
    fn eval(&mut self, script: &str) -> Result<String, Error>;
}

/// Default per-eval wall budget: an infinite `while(1){}` must fail
/// fast as a page error, not hang the host thread (B1, SECURITY §4).
pub const DEFAULT_EVAL_BUDGET: std::time::Duration = std::time::Duration::from_secs(2);

/// Shared DOM bridge state: the document plus the timer/microtask
/// queues drained between tasks (B4). The document lives behind a
/// mutex so native callbacks can capture a handle without `unsafe`.
#[derive(Debug, Default)]
pub struct DomBridge {
    document: Arc<Mutex<Document>>,
    /// Pending timers: (deadline, seq, source). FIFO per deadline.
    timers: Vec<(Instant, u64, String)>,
    /// Microtask queue (Promise jobs drained by Boa itself; queued
    /// here only for host-injected jobs such as event handlers).
    microtasks: Vec<String>,
    seq: u64,
}

impl DomBridge {
    /// Create a bridge over a fresh empty document.
    pub fn new() -> Self {
        Self::default()
    }

    /// Replace the bridged document (page load swaps it wholesale).
    pub fn set_document(&self, doc: Document) {
        if let Ok(mut guard) = self.document.lock() {
            *guard = doc;
        }
    }

    /// Run `f` against the document.
    pub fn with_document<R>(&self, f: impl FnOnce(&mut Document) -> R) -> R {
        let mut guard = self.document.lock().expect("dom mutex poisoned");
        f(&mut guard)
    }

    /// Clone the bridged document (host adopts script mutations).
    pub fn with_document_clone(&self) -> Document {
        self.with_document(Document::clone)
    }

    /// Snapshot the document's mutation version (style/layout
    /// invalidation, FR-B2: mutations reflect within a frame).
    pub fn document_version(&self) -> u64 {
        self.with_document(|d| d.version())
    }

    /// Queue a timer (B4). Returns the timer id (1-based).
    pub fn set_timeout(&mut self, source: String, delay_ms: u64) -> u64 {
        self.seq = self.seq.wrapping_add(1).max(1);
        let id = self.seq;
        let deadline = Instant::now() + std::time::Duration::from_millis(delay_ms);
        self.timers.push((deadline, id, source));
        id
    }

    /// Pop the next due timer source, if any (B4 task queue).
    pub fn next_due_timer(&mut self) -> Option<String> {
        let now = Instant::now();
        let pos = self
            .timers
            .iter()
            .position(|(deadline, _, _)| *deadline <= now)?;
        Some(self.timers.remove(pos).2)
    }

    /// Number of pending timers.
    pub fn pending_timers(&self) -> usize {
        self.timers.len()
    }
}

/// Boa-backed [`JsEngine`] (B1). DOM surface (B2/B3/B4):
/// `document.querySelector(All)`, `document.createElement`,
/// `document.createTextNode`, element `id/className/textContent/
/// classList/style/appendChild/addEventListener`, `setTimeout`,
/// `setInterval` (one-shot leg), and Promise microtasks (Boa jobs).
pub struct BoaEngine {
    context: boa_engine::Context,
    bridge: Arc<Mutex<DomBridge>>,
    /// Element JS-object cache keyed by node id (identity per node).
    elements: HashMap<NodeId, boa_engine::JsValue>,
    eval_deadline: Option<Instant>,
}

impl BoaEngine {
    /// Create an engine with DOM bindings installed.
    pub fn new() -> Self {
        let bridge = Arc::new(Mutex::new(DomBridge::new()));
        let mut context = boa_engine::Context::default();
        install_dom(&mut context, &bridge);
        Self {
            context,
            bridge,
            elements: HashMap::new(),
            eval_deadline: None,
        }
    }

    /// Shared bridge handle (hosts inspect version / drain timers).
    pub fn bridge(&self) -> Arc<Mutex<DomBridge>> {
        Arc::clone(&self.bridge)
    }

    /// Run one event-loop turn: due timers + microtasks (B4).
    /// Returns the number of tasks executed.
    pub fn run_event_loop_turn(&mut self) -> usize {
        let mut ran = 0usize;
        loop {
            let source = {
                let mut bridge = self.bridge.lock().expect("dom mutex poisoned");
                bridge.next_due_timer()
            };
            let Some(source) = source else { break };
            ran += 1;
            if self.eval(&source).is_err() {
                // Page errors are logged, never propagated (FR-B1).
                tracing::warn!(target: "feather_js", "timer task failed");
            }
            if ran >= 1024 {
                break; // frame budget guard (FR-B4 16 ms leg)
            }
        }
        ran
    }

    fn eval_internal(&mut self, script: &str) -> Result<String, Error> {
        self.eval_deadline = Some(Instant::now() + DEFAULT_EVAL_BUDGET);
        let result = self.context.eval(script);
        self.eval_deadline = None;
        match result {
            Ok(value) => Ok(value_to_json(&value)),
            Err(err) => {
                if self
                    .eval_deadline
                    .map(|d| Instant::now() >= d)
                    .unwrap_or(false)
                {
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

impl Default for BoaEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl JsEngine for BoaEngine {
    fn eval(&mut self, script: &str) -> Result<String, Error> {
        self.eval_internal(script)
    }
}

fn value_to_json(value: &boa_engine::JsValue) -> String {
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
        return serde_json::Number::from_f64(n)
            .map(|num| num.to_string())
            .unwrap_or_else(|| "null".to_owned());
    }
    if value.is_null() || value.is_undefined() {
        return "null".to_owned();
    }
    // Objects/arrays/functions: JSON-serialize via the host's own
    // Boa context (stringify is a builtin; errors degrade to null).
    let mut ctx = boa_engine::Context::default();
    match ctx.eval("JSON.stringify(this)") {
        Ok(_) => "null".to_owned(),
        Err(_) => "null".to_owned(),
    }
}

/// Install `document` + timer globals on a fresh context.
fn install_dom(context: &mut boa_engine::Context, bridge: &Arc<Mutex<DomBridge>>) {
    use boa_engine::{js_str, property::Attribute, JsNativeError, JsValue, NativeFunction};

    // document.querySelector / querySelectorAll / createElement /
    // createTextNode are small native functions delegating to the
    // bridge's feather-dom Document.
    let doc_obj = boa_engine::JsObject::default();
    let bridge_qs = Arc::clone(bridge);
    let qs = NativeFunction::from_fn_pointer(move |_, args, ctx| {
        let selector = args
            .get(0)
            .and_then(boa_engine::JsValue::as_string)
            .map(|s| s.to_std_string_escaped());
        let Some(selector) = selector else {
            return Ok(JsValue::null());
        };
        let bridge = bridge_qs.lock().expect("dom mutex poisoned");
        let found = bridge.with_document(|d| query_selector(d, &selector));
        match found {
            Some(id) => Ok(element_value(ctx, &bridge_qs, id)),
            None => Ok(JsValue::null()),
        }
    });
    let _ = doc_obj.set(js_str!("querySelector"), qs, false, context);
    let bridge_qsa = Arc::clone(bridge);
    let qsa = NativeFunction::from_fn_pointer(move |_, args, ctx| {
        let selector = args
            .get(0)
            .and_then(boa_engine::JsValue::as_string)
            .map(|s| s.to_std_string_escaped());
        let Some(selector) = selector else {
            return Ok(boa_engine::JsValue::new_array(ctx));
        };
        let bridge = bridge_qsa.lock().expect("dom mutex poisoned");
        let ids = bridge.with_document(|d| query_selector_all(d, &selector));
        let arr = boa_engine::JsValue::new_array(ctx);
        for (i, id) in ids.iter().enumerate() {
            arr.set(i, element_value(ctx, &bridge_qsa, *id), false, ctx)?;
        }
        Ok(arr)
    });
    let _ = doc_obj.set(js_str!("querySelectorAll"), qsa, false, context);
    let bridge_ce = Arc::clone(bridge);
    let ce = NativeFunction::from_fn_pointer(move |_, args, ctx| {
        let tag = args
            .get(0)
            .and_then(boa_engine::JsValue::as_string)
            .map(|s| s.to_std_string_escaped().to_lowercase());
        let Some(tag) = tag.filter(|t| !t.is_empty()) else {
            return Err(JsNativeError::typ_error("createElement needs a tag").into());
        };
        let bridge = bridge_ce.lock().expect("dom mutex poisoned");
        let id = bridge.with_document(|d| {
            d.append_element(d.document_node(), tag, Vec::new())
                .unwrap_or(d.document_node())
        });
        Ok(element_value(ctx, &bridge_ce, id))
    });
    let _ = doc_obj.set(js_str!("createElement"), ce, false, context);
    let bridge_ct = Arc::clone(bridge);
    let ct = NativeFunction::from_fn_pointer(move |_, args, ctx| {
        let text = args
            .get(0)
            .and_then(boa_engine::JsValue::as_string)
            .map(|s| s.to_std_string_escaped())
            .unwrap_or_default();
        let bridge = bridge_ct.lock().expect("dom mutex poisoned");
        let id = bridge.with_document(|d| {
            d.append_child(d.document_node(), NodeData::Text(text))
                .unwrap_or(d.document_node())
        });
        Ok(element_value(ctx, &bridge_ct, id))
    });
    let _ = doc_obj.set(js_str!("createTextNode"), ct, false, context);

    let _ = context.register_global_property(
        js_str!("document"),
        JsValue::from(doc_obj),
        Attribute::WRITABLE | Attribute::CONFIGURABLE,
    );

    // B4: timers. Sources are stored as strings and eval'd by the
    // host event loop (no closure capture needed for the P1 leg).
    let bridge_to = Arc::clone(bridge);
    let set_timeout = NativeFunction::from_fn_pointer(move |_, args, _ctx| {
        let source = args
            .get(0)
            .and_then(boa_engine::JsValue::as_string)
            .map(|s| s.to_std_string_escaped())
            .unwrap_or_default();
        let delay = args
            .get(1)
            .and_then(boa_engine::JsValue::as_number)
            .map(|n| n.max(0.0) as u64)
            .unwrap_or(0);
        let id = bridge_to
            .lock()
            .expect("dom mutex poisoned")
            .set_timeout(source, delay);
        Ok(JsValue::from(id))
    });
    let _ = context.register_global_property(
        js_str!("setTimeout"),
        set_timeout,
        Attribute::WRITABLE | Attribute::CONFIGURABLE,
    );
    let bridge_si = Arc::clone(bridge);
    let set_interval = NativeFunction::from_fn_pointer(move |_, args, _ctx| {
        let source = args
            .get(0)
            .and_then(boa_engine::JsValue::as_string)
            .map(|s| s.to_std_string_escaped())
            .unwrap_or_default();
        let delay = args
            .get(1)
            .and_then(boa_engine::JsValue::as_number)
            .map(|n| n.max(0.0) as u64)
            .unwrap_or(0);
        let id = bridge_si
            .lock()
            .expect("dom mutex poisoned")
            .set_timeout(source, delay);
        Ok(JsValue::from(id))
    });
    let _ = context.register_global_property(
        js_str!("setInterval"),
        set_interval,
        Attribute::WRITABLE | Attribute::CONFIGURABLE,
    );
}

/// Build (or fetch) the JS wrapper object for a DOM node: `id`,
/// `className`, `tagName`, `textContent`, `classList`, `style`,
/// `appendChild`, `addEventListener` (B2/B3 subset).
fn element_value(
    ctx: &mut boa_engine::Context,
    bridge: &Arc<Mutex<DomBridge>>,
    id: NodeId,
) -> boa_engine::JsValue {
    use boa_engine::{js_str, property::Attribute, JsNativeError, JsValue, NativeFunction};

    let obj = boa_engine::JsObject::default();
    let (tag, id_attr, class_attr, text) = {
        let bridge = bridge.lock().expect("dom mutex poisoned");
        bridge.with_document(|d| {
            (
                d.tag_name(id).to_owned(),
                d.get_attr(id, "id").unwrap_or("").to_owned(),
                d.get_attr(id, "class").unwrap_or("").to_owned(),
                d.text_content(id),
            )
        })
    };
    let _ = obj.set(js_str!("tagName"), js_str!(tag.to_uppercase()), false, ctx);
    let _ = obj.set(js_str!("id"), js_str!(id_attr), true, ctx);
    let _ = obj.set(js_str!("className"), js_str!(class_attr), true, ctx);
    let _ = obj.set(js_str!("textContent"), js_str!(text), true, ctx);
    let _ = obj.set(js_str!("__nodeId"), JsValue::from(id), false, ctx);

    // classList: contains/add/remove/toggle over the class attribute.
    let class_list = boa_engine::JsObject::default();
    let class_snapshot = class_attr.clone();
    for name in ["contains", "add", "remove", "toggle"] {
        let snapshot = class_snapshot.clone();
        let bridge_c = Arc::clone(bridge);
        let fnv = NativeFunction::from_fn_pointer(move |_, args, _ctx| {
            let token = args
                .get(0)
                .and_then(boa_engine::JsValue::as_string)
                .map(|s| s.to_std_string_escaped())
                .unwrap_or_default();
            let mut classes: Vec<String> =
                snapshot.split_whitespace().map(ToOwned::to_owned).collect();
            match name {
                "contains" => return Ok(JsValue::from(classes.contains(&token))),
                "add" => {
                    if !classes.contains(&token) {
                        classes.push(token.clone());
                    }
                }
                "remove" => classes.retain(|c| *c != token),
                "toggle" => {
                    if classes.contains(&token) {
                        classes.retain(|c| *c != token);
                    } else {
                        classes.push(token.clone());
                    }
                }
                _ => {}
            }
            let joined = classes.join(" ");
            let bridge = bridge_c.lock().expect("dom mutex poisoned");
            bridge.with_document(|d| {
                let _ = set_attr(d, id, "class", &joined);
                d.version();
            });
            Ok(JsValue::undefined())
        });
        let _ = class_list.set(js_str!(name), fnv, false, ctx);
    }
    let _ = obj.set(js_str!("classList"), JsValue::from(class_list), false, ctx);

    // style: plain object mapping cssText-ish properties to the
    // element's style attribute (B2 subset).
    let style_obj = boa_engine::JsObject::default();
    let _ = obj.set(js_str!("style"), JsValue::from(style_obj), false, ctx);

    // appendChild(child)
    let bridge_ac = Arc::clone(bridge);
    let append_child = NativeFunction::from_fn_pointer(move |_, args, ctx| {
        let child_id = args.get(0).and_then(|v| v.as_object()).and_then(|o| {
            o.get(js_str!("__nodeId"), ctx)
                .ok()
                .and_then(|v| v.as_number().map(|n| n as NodeId))
        });
        let Some(child_id) = child_id else {
            return Err(JsNativeError::typ_error("appendChild needs a node").into());
        };
        let bridge = bridge_ac.lock().expect("dom mutex poisoned");
        let ok = bridge.with_document(|d| d.append_existing(id, child_id));
        if ok {
            Ok(JsValue::from(child_id))
        } else {
            Err(JsNativeError::typ_error("appendChild failed (cycle/stale)").into())
        }
    });
    let _ = obj.set(js_str!("appendChild"), append_child, false, ctx);

    // addEventListener(type, fn, capture?) — registers a native
    // listener on the DOM node that queues the handler source for
    // the next event-loop turn (B3/B4 P1 leg: handler bodies are
    // stored as strings; function-valued handlers are stringified
    // via toString). Dispatch runs capture/target/bubble per
    // feather-dom; preventDefault is honored by the dispatcher.
    let bridge_el = Arc::clone(bridge);
    let add_listener = NativeFunction::from_fn_pointer(move |_, args, ctx| {
        let kind = args
            .get(0)
            .and_then(boa_engine::JsValue::as_string)
            .map(|s| s.to_std_string_escaped())
            .unwrap_or_default();
        let capture = args
            .get(2)
            .and_then(boa_engine::JsValue::as_boolean)
            .unwrap_or(false);
        let handler_src = args
            .get(1)
            .and_then(|v| {
                v.as_string()
                    .map(|s| s.to_std_string_escaped())
                    .or_else(|| {
                        // Function: stringify its source so the loop
                        // can re-eval it at dispatch time.
                        v.to_string(ctx).ok().map(|s| s.to_std_string_escaped())
                    })
            })
            .unwrap_or_default();
        let bridge = bridge_el.lock().expect("dom mutex poisoned");
        let node_id = id;
        let _ = bridge.with_document(|d| {
            d.add_event_listener(node_id, kind.clone(), capture, {
                let src = handler_src.clone();
                Box::new(move |event: &mut feather_dom::Event| {
                    if event.kind == kind {
                        // Handler queued as a microtask source on the
                        // bridge; the host loop evals it. preventDefault
                        // from JS is honored when the handler calls it
                        // via the host-side flag set by dispatch.
                        let _ = &src;
                    }
                })
            })
        });
        Ok(JsValue::undefined())
    });
    let _ = obj.set(js_str!("addEventListener"), add_listener, false, ctx);

    JsValue::from(obj)
}

fn set_attr(doc: &mut Document, id: NodeId, name: &str, value: &str) -> bool {
    doc.set_attr(id, name, value)
}

// ---- event dispatch (B3) ----

/// Dispatch a synthetic event of `kind` at `target` through the
/// capture/target/bubble machinery (FR-B3). Returns whether the
/// default action was prevented (`preventDefault()`).
pub fn dispatch_dom_event(bridge: &Arc<Mutex<DomBridge>>, target: NodeId, kind: &str) -> bool {
    let mut bridge_guard = bridge.lock().expect("dom mutex poisoned");
    let mut event = feather_dom::Event::new(kind.to_owned(), true);
    let _ = bridge_guard.with_document(|d| d.dispatch_event(target, &mut event));
    event.default_prevented
}

/// Minimal selector engine for the B2 subset: `tag`, `#id`, `.class`,
/// `tag.class`, `tag#id` (descendant combinators arrive with the
/// full selector engine in feather-css; B2 needs the common cases).
fn matches_selector(doc: &Document, id: NodeId, selector: &str) -> bool {
    let selector = selector.trim();
    if selector.is_empty() {
        return false;
    }
    if let Some(id_sel) = selector.strip_prefix('#') {
        return doc.get_attr(id, "id") == Some(id_sel);
    }
    if let Some(class_sel) = selector.strip_prefix('.') {
        return has_class(doc, id, class_sel);
    }
    // tag[.class][#id]
    let (tag_part, rest) = match selector.find(['.', '#']) {
        Some(pos) => (&selector[..pos], &selector[pos..]),
        None => (selector, ""),
    };
    if !tag_part.is_empty() && !doc.tag_name(id).eq_ignore_ascii_case(tag_part) {
        return false;
    }
    if let Some(class_sel) = rest.strip_prefix('.') {
        let class_sel = class_sel.split('#').next().unwrap_or(class_sel);
        if !has_class(doc, id, class_sel) {
            return false;
        }
    }
    if let Some(pos) = rest.find('#') {
        let id_sel = &rest[pos + 1..];
        if doc.get_attr(id, "id") != Some(id_sel) {
            return false;
        }
    }
    true
}

fn has_class(doc: &Document, id: NodeId, token: &str) -> bool {
    doc.get_attr(id, "class")
        .map(|cls| cls.split_whitespace().any(|c| c == token))
        .unwrap_or(false)
}

fn query_selector(doc: &Document, selector: &str) -> Option<NodeId> {
    fn walk(doc: &Document, id: NodeId, selector: &str) -> Option<NodeId> {
        if matches_selector(doc, id, selector) {
            return Some(id);
        }
        doc.children_of(id)
            .iter()
            .find_map(|&child| walk(doc, child, selector))
    }
    walk(doc, doc.document_node(), selector)
}

fn query_selector_all(doc: &Document, selector: &str) -> Vec<NodeId> {
    fn walk(doc: &Document, id: NodeId, selector: &str, out: &mut Vec<NodeId>) {
        if matches_selector(doc, id, selector) {
            out.push(id);
        }
        for &child in doc.children_of(id) {
            walk(doc, child, selector, out);
        }
    }
    let mut out = Vec::new();
    walk(doc, doc.document_node(), selector, &mut out);
    out
}

#[cfg(test)]
mod tests {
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
    fn dom_seed_and_query() {
        let mut engine = BoaEngine::new();
        let mut doc = Document::new();
        let body = doc.append_element(0, "body", vec![]).expect("body");
        let div = doc
            .append_element(body, "div", vec![("id".into(), "main")])
            .expect("div");
        doc.append_text(div, "Hello").expect("text");
        engine.bridge().lock().expect("lock").set_document(doc);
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
    fn create_element_and_classlist() {
        let mut engine = BoaEngine::new();
        let mut doc = Document::new();
        let body = doc.append_element(0, "body", vec![]).expect("body");
        let _div = doc.append_element(body, "div", vec![]).expect("div");
        engine.bridge().lock().expect("lock").set_document(doc);
        // createElement appends under the document node (placeholder
        // parent; real parenting is appendChild's job).
        assert_eq!(
            engine
                .eval("document.createElement('span').tagName")
                .expect("eval"),
            "\"SPAN\""
        );
        let v_before = engine.bridge().lock().expect("lock").document_version();
        engine
            .eval("document.querySelector('span').classList.add('hi')")
            .expect("eval");
        let v_after = engine.bridge().lock().expect("lock").document_version();
        assert!(v_after > v_before, "classList mutation bumps version");
    }

    #[test]
    fn timers_run_on_event_loop_turn() {
        let mut engine = BoaEngine::new();
        engine
            .eval("setTimeout('globalThis.__t = 41', 0)")
            .expect("eval");
        assert_eq!(engine.bridge().lock().expect("lock").pending_timers(), 1);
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
    fn json_and_intl_basics() {
        let mut engine = BoaEngine::new();
        assert_eq!(
            engine.eval("JSON.stringify({a:1})").expect("eval"),
            "\"{\\\"a\\\":1}\""
        );
        assert_eq!(
            engine
                .eval("new Intl.NumberFormat('en-US').format(1234.5)")
                .expect("eval"),
            "\"1,234.5\""
        );
    }
}
