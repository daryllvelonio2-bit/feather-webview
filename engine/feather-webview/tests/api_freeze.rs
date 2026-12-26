#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
//! API 1.0 freeze lock (API-SPEC §6, ADR-012 PROPOSED).
//!
//! This test compiles against the frozen public surface: if any frozen
//! item is removed, renamed, or re-signed pre-tag, CI fails here first.
//! It also pins the frozen-as-is stub semantics (API-SPEC §6.2) and the
//! unknown-element no-panic degradation for `<canvas>`/`<video>`/
//! `<audio>` (ADR-010: A10/A11 waived for v1.0, no such API exists).

use std::sync::{Arc, Mutex};

use feather_webview::{
    ColorScheme, ContrastPreference, Error, ErrorKind, HeadlessWebView, JsValue, LoadHandle,
    LogLevel, Permission, PermissionDecision, PermissionPolicy, ProxyConfig, SandboxPolicy,
    ThirdPartyCookiePolicy, WebView, WebViewBuilder, WebViewEvent, Window,
};

#[test]
fn freeze_builder_full_construction_and_fields() {
    // Frozen: all twenty-two fields settable directly (clippy
    // needless_update forbids a `..new()` spread when every field is
    // named), and `new()` defaults (size 1280x800,
    // javascript_enabled true) below.
    // P4 fields (reduced_motion/devtools_enabled/sandbox_policy/locale),
    // the F3 field (third_party_cookies), the F4 field (https_only),
    // the F5 field (permission_policy), the A13 field
    // (color_scheme), the G3 high-contrast field
    // (contrast_preference), the C6 field (proxy), the C3 cache caps
    // (cache_max_entries/cache_max_bytes), and G3 text_scale +
    // min_font_size (ACCESSIBILITY §2) pinned here so adding a field
    // breaks this freeze lock first. G1 adds no builder field
    // (focus order is derived from the document, cursor starts
    // unfocused). B7 adds no builder field (host storage views).
    // C5 adds `downloads_enabled` (host opt-in, default off).

    let mut webview = WebViewBuilder {
        window: Some(Window(7)),
        size: (320, 200),
        javascript_enabled: false,
        user_agent: Some("FeatherFreeze/1.0".into()),
        data_dir: None,
        on_event: None,
        reduced_motion: true,
        devtools_enabled: false,
        sandbox_policy: Some(SandboxPolicy::new()),
        locale: Some("de".into()),
        third_party_cookies: Some(ThirdPartyCookiePolicy::Allow),
        permission_policy: Some(PermissionPolicy::with_grant(
            "https://example.com",
            Permission::Geolocation,
        )),
        color_scheme: Some(ColorScheme::Dark),
        contrast_preference: Some(ContrastPreference::More),
        https_only: true,
        cache_max_entries: Some(0),
        cache_max_bytes: Some(0),
        text_scale: 1.5,
        min_font_size: 14.0,
        downloads_enabled: true,
        proxy: Some(ProxyConfig::new("http://user:secret@127.0.0.1:8080").expect("valid proxy")),
    }
    .build()
    .expect("build frozen builder");
    assert_eq!(webview.size(), (320, 200));
    assert!(!webview.javascript_enabled());
    assert_eq!(webview.user_agent(), Some("FeatherFreeze/1.0"));
    assert_eq!(webview.data_dir(), None);
    assert!(webview.reduced_motion());
    assert!(!webview.devtools_enabled());
    assert!(!webview.sandbox_policy().allows("anything"));
    assert_eq!(webview.locale(), "de");
    assert_eq!(webview.third_party_cookies(), ThirdPartyCookiePolicy::Allow);
    assert!(webview
        .permission_policy()
        .is_granted("https://example.com", Permission::Geolocation));
    assert_eq!(webview.color_scheme(), ColorScheme::Dark);
    assert_eq!(
        webview.contrast_preference(),
        ContrastPreference::More,
        "G3 high-contrast builder preference round-trips"
    );
    assert!(webview.https_only(), "F4 builder flag round-trips");
    assert_eq!(webview.cache_max_entries(), 0, "C3 builder cap round-trips");
    assert_eq!(webview.text_scale(), 1.5, "G3 builder scale round-trips");
    assert_eq!(
        webview.min_font_size(),
        14.0,
        "G3 builder floor round-trips"
    );
    assert!(webview.downloads_enabled(), "C5 builder flag round-trips");
    // C6 freeze lock: builder proxy round-trips; redacted form drops creds.
    assert_eq!(
        webview.proxy().map(|p| p.redacted()).as_deref(),
        Some("http://127.0.0.1:8080")
    );
    assert!(webview.proxy().is_some_and(|p| p.uri().contains("secret")));
    assert!(matches!(webview.eval("1"), Err(Error::Js(_))));
    let defaults = WebViewBuilder::new().build().expect("build defaults");
    assert_eq!(defaults.size(), (1280, 800));
    assert!(defaults.javascript_enabled());
    assert_eq!(
        defaults.third_party_cookies(),
        ThirdPartyCookiePolicy::Block
    );
    // F5 deny-by-default: a fresh webview prompts, never grants.
    assert_eq!(
        defaults.permission_decision("https://example.com", Permission::Camera),
        PermissionDecision::Prompt
    );
    // A13 freeze lock: light default; setter flips the scheme.
    assert_eq!(defaults.color_scheme(), ColorScheme::Light);
    // G3 high-contrast freeze lock: no-preference default; the
    // setter flips it back and forth (independent of A13 scheme).
    assert_eq!(
        defaults.contrast_preference(),
        ContrastPreference::NoPreference
    );
    assert!(!defaults.https_only(), "F4 HTTPS-only defaults off");
    // G3 freeze lock: 100% text scale + 12px min-font floor default
    // (ACCESSIBILITY §2); page zoom stays at its own 100% default.
    assert_eq!(defaults.text_scale(), 1.0);
    assert_eq!(defaults.min_font_size(), 12.0);
    assert_eq!(defaults.zoom(), 1.0);
    assert_eq!(defaults.proxy(), None, "C6 proxy defaults to direct");
    // C5 freeze lock: downloads off by default (P2 render-everything
    // behavior); no downloads recorded until an attachment loads
    // with the host opt-in.
    assert!(!defaults.downloads_enabled(), "C5 defaults off");
    assert!(defaults.downloads().is_empty());
    // C6 validation: non-http/socks or empty URIs refused, never echoed.
    assert!(ProxyConfig::new("ftp://127.0.0.1:21").is_err());
    assert!(ProxyConfig::new("socks5://127.0.0.1:1080").is_ok());
    assert!(ProxyConfig::new("").is_err());
    // C3 freeze lock: default caps (256 entries); setter + clear
    // round-trip without panicking (loader-backed under `net`).
    assert_eq!(defaults.cache_max_entries(), 256);
    let mut defaults = defaults;
    defaults.set_cache_max_entries(0);
    assert_eq!(defaults.cache_max_entries(), 0);
    defaults.set_cache_max_entries(256);
    defaults.clear_cache();
    // E2 freeze lock: IPC handler registry defaults empty (page
    // invokes reject -32601 until `register_ipc_handler`); a fresh
    // webview has nothing pending and oversize direct invokes are
    // refused by the 16 MB cap (exercised in tests/ipc_events.rs).
    assert_eq!(defaults.ipc_handler_count(), 0);
    defaults.register_ipc_handler("host.ping");
    assert_eq!(defaults.ipc_handler_count(), 1);
    defaults.register_ipc_handler("host.ping");
    assert_eq!(
        defaults.ipc_handler_count(),
        1,
        "registration is idempotent"
    );
}

#[test]
fn freeze_method_signatures_and_stub_semantics() {
    let mut webview = WebView::new().expect("build");
    webview
        .load_html("<title>Freeze</title><p>x</p>", Some("about:blank"))
        .expect("load_html");
    assert_eq!(webview.title(), Some("Freeze"));
    assert_eq!(webview.current_url(), Some("about:blank"));
    assert!(webview.document().node_count() > 1);
    let _ = webview.computed_style(webview.document().document_node());
    // Frozen-as-is stubs (API-SPEC §6.2): reload-only history, no-op zoom,
    // stop, and cert responder. `respond_permission` was a no-op stub;
    // the F5 leg tightens it to record host verdicts (see below).
    assert!(!webview.can_go_back());
    assert!(!webview.can_go_forward());
    webview.set_zoom(1.5);
    // G3 freeze lock: text scale/floor setters are real (not stubs):
    // round-trip + clamp, independent of page zoom.
    webview.set_text_scale(1.5);
    assert_eq!(webview.text_scale(), 1.5);
    assert_eq!(webview.zoom(), 1.5, "page zoom untouched by text scale");
    webview.set_min_font_size(16.0);
    assert_eq!(webview.min_font_size(), 16.0);
    webview.set_color_scheme(ColorScheme::Dark);
    assert_eq!(webview.color_scheme(), ColorScheme::Dark);
    webview.set_color_scheme(ColorScheme::Light);
    // G3 high-contrast freeze lock: setter round-trips; the A13
    // scheme is untouched (independent host preferences).
    webview.set_contrast_preference(ContrastPreference::More);
    assert_eq!(webview.contrast_preference(), ContrastPreference::More);
    assert_eq!(webview.color_scheme(), ColorScheme::Light);
    webview.set_contrast_preference(ContrastPreference::NoPreference);
    assert_eq!(
        webview.contrast_preference(),
        ContrastPreference::NoPreference
    );
    webview.stop();
    webview.respond_permission(1, false);
    webview.respond_cert(1, false);
    // F5: an unanswered request stays Prompt (denied by default);
    // answering via the real pending id records the verdict.
    assert_eq!(
        webview
            .request_permission("https://example.com", Permission::Notifications)
            .expect("f5 request"),
        PermissionDecision::Prompt
    );
    assert_eq!(
        webview.permission_decision("https://example.com", Permission::Notifications),
        PermissionDecision::Prompt
    );
    webview.respond_permission(1, false);
    assert_eq!(
        webview.permission_decision("https://example.com", Permission::Notifications),
        PermissionDecision::Denied
    );
    webview.go_back();
    webview.go_forward();
    webview.reload();
    // G1 freeze lock: no autofocus → unfocused; Tab starts at the
    // first stop, Shift-Tab wraps. (Detailed G1 coverage in
    // g1_keyboard.rs.)
    assert_eq!(webview.focused_node(), None);
    webview
        .load_html(
            "<button id=\"g1a\">A</button><a href=\"/b\" id=\"g1b\">B</a>",
            None,
        )
        .expect("g1 load");
    assert_eq!(webview.focused_node(), None);
    assert_eq!(webview.tab_order().len(), 2);
    let first = webview.move_focus(false).expect("g1 tab");
    assert_eq!(webview.document().get_attr(first, "id"), Some("g1a"));
    assert_eq!(webview.focused_node(), Some(first));
    webview.clear_focus();
    assert_eq!(webview.focused_node(), None);
    assert!(webview.move_focus(true).is_some());
    // B7 freeze lock: storage views exist, start empty, and the
    // host views read the same partition the page sees. (Detailed
    // B7 coverage in web_storage.rs.)
    assert!(webview.local_storage("about:blank").is_none());
    webview
        .eval("localStorage.setItem('freeze', '1')")
        .expect("b7 eval");
    assert_eq!(
        webview
            .local_storage("about:blank")
            .and_then(|a| a.get("freeze"))
            .map(String::as_str),
        Some("1")
    );
    assert!(webview.session_storage("about:blank").is_none());
    // E5 freeze lock: no handlers by default; register/unregister
    // round-trips; built-ins can never be shadowed. (Detailed
    // coverage in protocol_handlers.rs.)
    assert!(webview.protocol_schemes().is_empty());
    webview
        .register_protocol_handler("app", |_| Some(b"<p>app</p>".to_vec()))
        .expect("e5 register");
    assert_eq!(webview.protocol_schemes(), vec!["app".to_string()]);
    assert!(webview.unregister_protocol_handler("app"));
    assert!(webview.protocol_schemes().is_empty());
    webview.set_paused(true);
    assert!(webview.is_paused());
    webview.set_paused(false);
    webview.set_viewport(412, 3.0);
    assert_eq!(webview.css_viewport_width(), 412.min(webview.size().0));
    assert!(webview.touch_scroll(10.0) > 0.0);
    let _ = webview.scroll_offset();
    webview.ime_set_composition("hi");
    assert_eq!(webview.ime_commit(), "hi");
    let (w, h, rgba) = webview.render_offscreen();
    assert_eq!((w, h), webview.size());
    assert_eq!(rgba.len(), w as usize * h as usize * 4);
    // A12 print leg: PDF 1.4 bytes from the same page (header exercised
    // in tests/print_pdf.rs; pinned here so renaming breaks freeze first).
    let pdf = webview.print_to_pdf().expect("a12 print");
    assert!(pdf.starts_with(b"%PDF-1.4"));
    let _ = webview.run_event_loop_turn();
    let value: JsValue = serde_json::json!({"ok": true});
    assert!(webview.invoke_handler("freeze.ping", value).is_ok());
    webview.close();
    assert!(matches!(
        webview.load_html("<p>x</p>", None),
        Err(Error::Closed)
    ));
}

#[test]
fn freeze_load_url_handle_and_headless() {
    let mut webview = WebView::new().expect("build");
    let handle: LoadHandle = webview.load_url("about:blank").expect("load_url");
    assert!(handle.id() >= 1);
    let mut headless = HeadlessWebView::new((16, 16));
    let (w, h, rgba) = headless
        .load_and_render("<p>freeze</p>")
        .expect("headless render");
    assert_eq!((w, h), (16, 16));
    assert_eq!(rgba.len(), 16 * 16 * 4);
    let inner = headless.inner();
    assert_eq!(inner.size(), (16, 16));
    assert!(inner.title().is_none() || inner.current_url().is_some());
}

#[test]
fn freeze_event_and_error_variant_names() {
    // Frozen variant names: pattern-matching here fails to compile if any
    // is removed/renamed. `#[non_exhaustive]` enums need the wildcard arm.
    let seen: Arc<Mutex<Vec<&'static str>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    let mut webview = WebViewBuilder {
        on_event: Some(Box::new(move |event| {
            let name = match event {
                WebViewEvent::StartedLoading { .. } => "started",
                WebViewEvent::FinishedLoading { .. } => "finished",
                WebViewEvent::TitleChanged(_) => "title",
                WebViewEvent::Console { .. } => "console",
                WebViewEvent::NavigationRequested { .. } => "nav",
                WebViewEvent::Ipc { .. } => "ipc",
                WebViewEvent::Error { .. } => "error",
                WebViewEvent::PermissionRequested { .. } => "permission",
                WebViewEvent::CertError { .. } => "cert",
                WebViewEvent::DownloadStarted { .. } => "download",
                WebViewEvent::ResponseStarted { .. } => "response",
                _ => "other",
            };
            sink.lock().expect("lock").push(name);
        })),
        ..WebViewBuilder::new()
    }
    .build()
    .expect("build");
    webview
        .load_html("<title>T</title><p>x</p>", Some("about:blank"))
        .expect("load");
    let seen = seen.lock().expect("lock");
    assert!(seen.contains(&"started"));
    assert!(seen.contains(&"finished"));
    assert!(seen.contains(&"title"));
    // Frozen enum vocabularies (existence + Debug surface).
    let _ = format!("{:?}", LogLevel::Log);
    let _ = format!("{:?}", LogLevel::Info);
    let _ = format!("{:?}", LogLevel::Warn);
    let _ = format!("{:?}", LogLevel::Error);
    let _ = format!("{:?}", ErrorKind::Load);
    let _ = format!("{:?}", ErrorKind::Js);
    let _ = format!("{:?}", ErrorKind::Net);
    let _ = format!("{:?}", ErrorKind::Parse);
    let _ = format!("{:?}", ErrorKind::Io);
    let _ = format!("{:?}", Permission::Notifications);
    let _ = format!("{:?}", Permission::Geolocation);
    let _ = format!("{:?}", Permission::Camera);
    let _ = format!("{:?}", Permission::Microphone);
    let _ = format!("{}", Error::Closed);
    let _ = format!("{}", Error::InvalidUrl("about:config".into()));
    let _ = format!("{}", Error::Net("offline".into()));
    let _ = format!("{}", Error::Js("boom".into()));
    let _ = format!("{}", Error::Parse("bad".into()));
}

#[test]
fn freeze_canvas_video_audio_unknown_elements_no_panic() {
    // ADR-010: no Canvas/WebGL/media API in v1.0. Unknown elements degrade
    // to generic inline containers (STANDARDS Compatibility Policy):
    // load + render must succeed and never panic.
    let html = "<p>before</p><canvas width=\"16\" height=\"16\">fallback</canvas>\
                <video src=\"movie.mp4\" controls poster=\"p.png\"></video>\
                <audio src=\"song.ogg\"></audio><p>after</p>";
    let mut headless = HeadlessWebView::new((64, 48));
    let (w, h, rgba) = headless.load_and_render(html).expect("render unknowns");
    assert_eq!((w, h), (64, 48));
    assert_eq!(rgba.len(), 64 * 48 * 4);
}
