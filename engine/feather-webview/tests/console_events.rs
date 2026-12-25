#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
//! E3 lifecycle/console capture + H3 console-log leg (FR-E2, FR-B1 logging).
//!
//! Engine seam only: page `console.log/info/warn/error/debug` (and
//! page-script errors) drain from the JS bridge to the host as
//! `WebViewEvent::Console` after load / host `eval` / event-loop
//! turn, in emission order (API-SPEC §1 main-thread delivery).
//! Navigation/title events already fired; this leg locks the
//! console half + ordered interleaving with load/title events.
//! No dev-overlay UI, no shell console pane — E3/H3 stay
//! IN_PROGRESS (no PASS claim; manual/overlay legs remain).

use std::sync::{Arc, Mutex};

use feather_webview::{LogLevel, WebViewBuilder, WebViewEvent};

type EventLog = Arc<Mutex<Vec<WebViewEvent>>>;
type EventSink = Box<dyn Fn(WebViewEvent) + Send>;

fn recorder() -> (EventLog, EventSink) {
    let events: Arc<Mutex<Vec<WebViewEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&events);
    (
        events,
        Box::new(move |event| sink.lock().expect("lock").push(event)),
    )
}

fn console_events(events: &[WebViewEvent]) -> Vec<(LogLevel, String)> {
    events
        .iter()
        .filter_map(|event| match event {
            WebViewEvent::Console { level, text } => Some((*level, text.clone())),
            _ => None,
        })
        .collect()
}

#[test]
fn e3_page_console_forwards_on_load_in_order() {
    let (events, sink) = recorder();
    let mut webview = WebViewBuilder {
        on_event: Some(sink),
        ..WebViewBuilder::new()
    }
    .build()
    .expect("build");
    webview
        .load_html(
            "<title>T</title>\
             <script>console.log('hello', 42); console.warn('careful'); \
             console.error('bad'); console.info('fyi'); console.debug('dbg')</script>\
             <p>x</p>",
            Some("https://example.org/console"),
        )
        .expect("load");
    let events = events.lock().expect("lock");
    assert_eq!(
        console_events(&events),
        vec![
            (LogLevel::Log, "hello 42".to_owned()),
            (LogLevel::Warn, "careful".to_owned()),
            (LogLevel::Error, "bad".to_owned()),
            (LogLevel::Info, "fyi".to_owned()),
            (LogLevel::Log, "dbg".to_owned()),
        ]
    );
    // FR-E2 ordering: console lands between StartedLoading and
    // FinishedLoading for the same load (host sees it on-load).
    let started = events
        .iter()
        .position(|e| matches!(e, WebViewEvent::StartedLoading { .. }))
        .expect("started");
    let finished = events
        .iter()
        .position(|e| matches!(e, WebViewEvent::FinishedLoading { .. }))
        .expect("finished");
    let first_console = events
        .iter()
        .position(|e| matches!(e, WebViewEvent::Console { .. }))
        .expect("console");
    assert!(started < first_console && first_console < finished);
}

#[test]
fn e3_host_eval_console_forwards_and_drains_once() {
    let (events, sink) = recorder();
    let mut webview = WebViewBuilder {
        on_event: Some(sink),
        ..WebViewBuilder::new()
    }
    .build()
    .expect("build");
    webview.load_html("<p>x</p>", None).expect("load");
    webview.eval("console.log('from eval', 7)").expect("eval");
    {
        let events = events.lock().expect("lock");
        assert_eq!(
            console_events(&events),
            vec![(LogLevel::Log, "from eval 7".to_owned())]
        );
    }
    // Second eval with no console output forwards nothing new
    // (drain is exactly-once; no duplicates).
    webview.eval("1 + 1").expect("eval2");
    let events = events.lock().expect("lock");
    assert_eq!(console_events(&events).len(), 1);
}

#[test]
fn e3_page_script_error_emits_console_error_but_load_succeeds() {
    // FR-B1 + E3/H3: a throwing page script is a page error — the
    // load still finishes (FinishedLoading fires) and the host gets
    // a Console error naming the failure (errors logged, page
    // continues).
    let (events, sink) = recorder();
    let mut webview = WebViewBuilder {
        on_event: Some(sink),
        ..WebViewBuilder::new()
    }
    .build()
    .expect("build");
    webview
        .load_html(
            "<script>throw new Error('boom')</script><p>still here</p>",
            Some("https://example.org/err"),
        )
        .expect("load succeeds despite page error");
    let events = events.lock().expect("lock");
    let errors: Vec<String> = console_events(&events)
        .into_iter()
        .filter(|(level, _)| *level == LogLevel::Error)
        .map(|(_, text)| text)
        .collect();
    assert_eq!(errors.len(), 1, "one console error for the page error");
    assert!(
        errors[0].contains("boom"),
        "host sees the page error text: {}",
        errors[0]
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, WebViewEvent::FinishedLoading { .. })),
        "load still finishes (FR-B1: page continues)"
    );
}

#[test]
fn e3_timer_console_forwards_after_event_loop_turn() {
    let (events, sink) = recorder();
    let mut webview = WebViewBuilder {
        on_event: Some(sink),
        ..WebViewBuilder::new()
    }
    .build()
    .expect("build");
    webview
        .load_html(
            "<script>setTimeout(\"console.log('tick')\", 0)</script><p>x</p>",
            None,
        )
        .expect("load");
    // Timer is due immediately; the turn runs it and forwards its
    // console output (B4 task + E3 forwarding).
    let ran = webview.run_event_loop_turn();
    assert!(ran >= 1, "timer task ran");
    let events = events.lock().expect("lock");
    assert!(
        console_events(&events)
            .iter()
            .any(|(level, text)| *level == LogLevel::Log && text == "tick"),
        "timer console forwarded: {:?}",
        console_events(&events)
    );
}

#[test]
fn e3_no_js_mode_emits_no_console() {
    // FR-B5: JS disabled → scripts never run → no console events
    // (and no crash). Host eval still errors as before.
    let (events, sink) = recorder();
    let mut webview = WebViewBuilder {
        javascript_enabled: false,
        on_event: Some(sink),
        ..WebViewBuilder::new()
    }
    .build()
    .expect("build");
    webview
        .load_html("<script>console.log('never')</script><p>x</p>", None)
        .expect("load");
    assert!(webview.eval("console.log('never2')").is_err());
    let events = events.lock().expect("lock");
    assert!(
        console_events(&events).is_empty(),
        "no console events with JS disabled"
    );
}
