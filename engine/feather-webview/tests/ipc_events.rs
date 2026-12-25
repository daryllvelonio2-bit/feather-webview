#![cfg_attr(
    test,
    allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::type_complexity
    )
)]
//! E2 JS↔host IPC leg (API-SPEC §3/§4): page `window.feather.invoke`
//! drains to the host as gated `WebViewEvent::Ipc`, host answers via
//! `respond_ipc` resolve/reject the page Promise; host→JS pushes
//! reach a registered `onInvoke` handler. Unknown/denied methods
//! reject -32601/-32603 (never forwarded); >16 MB args reject
//! -32600. Engine-only seam; no shell coupling.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::type_complexity
)]

use std::sync::{Arc, Mutex};

use feather_webview::{SandboxPolicy, WebViewBuilder, WebViewEvent};

fn recorder() -> (
    Arc<Mutex<Vec<WebViewEvent>>>,
    Box<dyn Fn(WebViewEvent) + Send>,
) {
    let events: Arc<Mutex<Vec<WebViewEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&events);
    (
        events,
        Box::new(move |event| sink.lock().expect("lock").push(event)),
    )
}

fn ipc_events(events: &[WebViewEvent]) -> Vec<(String, serde_json::Value)> {
    events
        .iter()
        .filter_map(|event| match event {
            WebViewEvent::Ipc { method, args } => Some((method.clone(), args.clone())),
            _ => None,
        })
        .collect()
}

#[test]
fn e2_page_invoke_forwards_when_granted_and_registered() {
    let (events, sink) = recorder();
    let mut webview = WebViewBuilder {
        on_event: Some(sink),
        sandbox_policy: Some(SandboxPolicy::with_grants(&["host.ping"])),
        ..WebViewBuilder::new()
    }
    .build()
    .expect("build");
    webview.register_ipc_handler("host.ping");
    webview
        .eval("window.feather.invoke('host.ping', {n: 7})")
        .expect("eval");
    let events = events.lock().expect("lock");
    assert_eq!(
        ipc_events(&events),
        vec![("host.ping".to_owned(), serde_json::json!({"n": 7}))]
    );
}

#[test]
fn e2_page_invoke_denied_by_policy_not_forwarded() {
    let (events, sink) = recorder();
    let mut webview = WebViewBuilder {
        on_event: Some(sink),
        ..WebViewBuilder::new()
    }
    .build()
    .expect("build");
    webview
        .eval("window.feather.invoke('fs.read', [])")
        .expect("eval");
    let events = events.lock().expect("lock");
    assert!(
        ipc_events(&events).is_empty(),
        "denied invoke must not forward"
    );
}

#[test]
fn e2_unknown_method_rejects_without_forward() {
    let (events_inner, sink) = recorder();
    let mut webview = WebViewBuilder {
        on_event: Some(sink),
        sandbox_policy: Some(SandboxPolicy::with_grants(&["host.ping"])),
        ..WebViewBuilder::new()
    }
    .build()
    .expect("build");
    // host.ping is allowed by policy but NOT registered → -32601.
    webview
        .eval(
            "globalThis.__r = 'pending'; window.feather.invoke('host.nope', {})\
         .catch(e => { globalThis.__r = e.code; });",
        )
        .expect("eval");
    assert_eq!(ipc_events(&events_inner.lock().expect("lock")), vec![]);
    webview.run_event_loop_turn();
    assert_eq!(
        webview.eval("globalThis.__r").expect("read"),
        serde_json::Value::Number((-32601).into())
    );
}

#[test]
fn e2_respond_ipc_resolves_page_promise() {
    let (events, sink) = recorder();
    let mut webview = WebViewBuilder {
        on_event: Some(sink),
        sandbox_policy: Some(SandboxPolicy::with_grants(&["host.echo"])),
        ..WebViewBuilder::new()
    }
    .build()
    .expect("build");
    webview.register_ipc_handler("host.echo");
    webview
        .load_html(
            "<script>window.feather.invoke('host.echo', {x: 1})\
             .then(v => { globalThis.__v = v; });</script>",
            Some("https://example.org/e2"),
        )
        .expect("load");
    webview.respond_ipc_result("host.echo", serde_json::json!({"ok": true}));
    webview.run_event_loop_turn();
    assert_eq!(
        webview.eval("globalThis.__v").expect("read"),
        serde_json::json!({"ok": true})
    );
    let events = events.lock().expect("lock");
    assert_eq!(ipc_events(&events).len(), 1);
}

#[test]
fn e2_respond_ipc_error_rejects_with_code() {
    let mut webview = WebViewBuilder::new().build().expect("build");
    webview.set_sandbox_policy(SandboxPolicy::with_grants(&["host.echo"]));
    webview.register_ipc_handler("host.echo");
    webview
        .eval("window.feather.invoke('host.echo', []).catch(e => { globalThis.__err = e.code + ':' + e.message; });")
        .expect("eval");
    webview.respond_ipc_error("host.echo", -32603, "host exploded");
    webview.run_event_loop_turn();
    assert_eq!(
        webview.eval("globalThis.__err").expect("read"),
        serde_json::json!("-32603:host exploded")
    );
}

#[test]
fn e2_push_delivers_to_on_invoke_handler() {
    let mut webview = WebViewBuilder::new().build().expect("build");
    webview
        .eval("window.feather.onInvoke((m, a) => { globalThis.__push = m + ':' + a.n; });")
        .expect("eval");
    webview
        .invoke_handler("host.push", serde_json::json!({"n": 42}))
        .expect("push");
    assert_eq!(
        webview.eval("globalThis.__push").expect("read"),
        serde_json::json!("host.push:42")
    );
}

#[test]
fn e2_oversize_args_rejected_not_forwarded() {
    let (events, sink) = recorder();
    let mut webview = WebViewBuilder {
        on_event: Some(sink),
        sandbox_policy: Some(SandboxPolicy::with_grants(&["host.big"])),
        ..WebViewBuilder::new()
    }
    .build()
    .expect("build");
    webview.register_ipc_handler("host.big");
    let big = "x".repeat(17 * 1024 * 1024);
    // Host-side direct invoke (size gate lives in the drain).
    assert!(webview
        .invoke_from_page("host.big", serde_json::json!({ "d": big }))
        .is_err());
    assert!(ipc_events(&events.lock().expect("lock")).is_empty());
}
