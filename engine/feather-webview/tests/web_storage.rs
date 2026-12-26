#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
//! B7 Web Storage engine leg (WHATWG `localStorage`/`sessionStorage`):
//! page scripts read/write origin-partitioned areas through the
//! JS bridge; the host seeds per load and persists `local` areas
//! under `data_dir/storage/local.json` (DATA-MODEL §5). Row stays
//! IN_PROGRESS — no PASS claimed; quota eviction / `storage` events /
//! file-backed session remain follow-ups.

use feather_webview::{WebView, WebViewBuilder};

fn load(wv: &mut WebView, html: &str, base: &str) {
    wv.load_html(html, Some(base)).expect("load_html");
}

#[test]
fn page_script_local_storage_round_trip_and_survives_reload_same_origin() {
    let mut wv = WebView::new().expect("build");
    load(
        &mut wv,
        "<script>localStorage.setItem('k','v1'); sessionStorage.setItem('s','sv');</script><p>x</p>",
        "https://example.com/page",
    );
    assert_eq!(
        wv.eval("localStorage.getItem('k')").expect("eval"),
        serde_json::json!("v1")
    );
    assert_eq!(
        wv.eval("sessionStorage.getItem('s')").expect("eval"),
        serde_json::json!("sv")
    );
    // Reload same-origin page: local persists, session persists too
    // (session = in-memory for the webview's life in this leg).
    load(&mut wv, "<p>again</p>", "https://example.com/other");
    assert_eq!(
        wv.eval("localStorage.getItem('k')").expect("eval"),
        serde_json::json!("v1")
    );
    assert_eq!(
        wv.eval("sessionStorage.getItem('s')").expect("eval"),
        serde_json::json!("sv")
    );
}

#[test]
fn storage_is_origin_partitioned() {
    let mut wv = WebView::new().expect("build");
    load(
        &mut wv,
        "<script>localStorage.setItem('k','a');</script>",
        "https://a.example/",
    );
    load(
        &mut wv,
        "<script>localStorage.setItem('k','b');</script>",
        "https://b.example/",
    );
    assert_eq!(
        wv.eval("localStorage.getItem('k')").expect("eval"),
        serde_json::json!("b")
    );
    load(&mut wv, "<p>back</p>", "https://a.example/other");
    assert_eq!(
        wv.eval("localStorage.getItem('k')").expect("eval"),
        serde_json::json!("a")
    );
    // Host view agrees with the page view.
    assert_eq!(
        wv.local_storage("https://a.example/x")
            .and_then(|a| a.get("k"))
            .map(String::as_str),
        Some("a")
    );
    assert_eq!(
        wv.local_storage("https://b.example/x")
            .and_then(|a| a.get("k"))
            .map(String::as_str),
        Some("b")
    );
}

#[test]
fn storage_coercion_and_missing_keys() {
    let mut wv = WebView::new().expect("build");
    load(&mut wv, "<p>x</p>", "https://example.com/");
    wv.eval("localStorage.setItem('n', 42)").expect("eval");
    assert_eq!(
        wv.eval("localStorage.getItem('n')").expect("eval"),
        serde_json::json!("42")
    );
    assert_eq!(
        wv.eval("localStorage.getItem('nope')").expect("eval"),
        serde_json::Value::Null
    );
    assert_eq!(
        wv.eval("localStorage.length").expect("eval"),
        serde_json::json!(1)
    );
    assert_eq!(
        wv.eval("localStorage.key(0)").expect("eval"),
        serde_json::json!("n")
    );
    assert_eq!(
        wv.eval("localStorage.key(9)").expect("eval"),
        serde_json::Value::Null
    );
    wv.eval("localStorage.removeItem('n')").expect("eval");
    assert_eq!(
        wv.eval("localStorage.getItem('n')").expect("eval"),
        serde_json::Value::Null
    );
}

#[test]
fn local_storage_persists_across_webview_instances_with_data_dir() {
    let dir = std::env::temp_dir().join(format!(
        "feather-b7-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    {
        let mut wv = WebViewBuilder {
            data_dir: Some(dir.clone()),
            ..WebViewBuilder::new()
        }
        .build()
        .expect("build1");
        load(
            &mut wv,
            "<script>localStorage.setItem('persist','yes'); sessionStorage.setItem('temp','no');</script>",
            "https://example.com/",
        );
        wv.close();
    }
    // On-disk shape: schema:1, local only, session never written.
    let path = dir.join("storage").join("local.json");
    let text = std::fs::read_to_string(&path).expect("local.json exists");
    let doc: serde_json::Value = serde_json::from_str(&text).expect("valid json");
    assert_eq!(doc["schema"], serde_json::json!(1));
    assert_eq!(
        doc["origins"]["https://example.com"]["persist"],
        serde_json::json!("yes")
    );
    assert!(doc["origins"]["https://example.com"].get("temp").is_none());

    let mut wv2 = WebViewBuilder {
        data_dir: Some(dir.clone()),
        ..WebViewBuilder::new()
    }
    .build()
    .expect("build2");
    load(&mut wv2, "<p>x</p>", "https://example.com/");
    assert_eq!(
        wv2.eval("localStorage.getItem('persist')").expect("eval"),
        serde_json::json!("yes")
    );
    assert_eq!(
        wv2.eval("sessionStorage.getItem('temp')").expect("eval"),
        serde_json::Value::Null
    );
    wv2.close();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn corrupt_local_storage_file_backed_up_and_starts_fresh() {
    let dir = std::env::temp_dir().join(format!(
        "feather-b7-corrupt-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
            + 1
    ));
    let storage_dir = dir.join("storage");
    std::fs::create_dir_all(&storage_dir).expect("mkdir");
    std::fs::write(storage_dir.join("local.json"), "{not json").expect("write corrupt");
    let mut wv = WebViewBuilder {
        data_dir: Some(dir.clone()),
        ..WebViewBuilder::new()
    }
    .build()
    .expect("build");
    load(&mut wv, "<p>x</p>", "https://example.com/");
    assert_eq!(
        wv.eval("localStorage.getItem('anything')").expect("eval"),
        serde_json::Value::Null
    );
    assert!(
        storage_dir.join("local.json.bak").exists(),
        "corrupt file renamed to .bak"
    );
    wv.close();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn quota_exceeded_throws_in_page_and_keeps_prior_value() {
    let mut wv = WebView::new().expect("build");
    load(&mut wv, "<p>x</p>", "https://example.com/");
    wv.eval("localStorage.setItem('keep','me')").expect("eval");
    // 5_000_001 chars exceeds MAX_STORAGE_CHARS (5_000_000).
    let big = "x".repeat(5_000_001);
    let script = format!(
        "try {{ localStorage.setItem('big','{big}'); 'no-throw' }} catch (e) {{ 'threw' }}"
    );
    assert_eq!(wv.eval(&script).expect("eval"), serde_json::json!("threw"));
    assert_eq!(
        wv.eval("localStorage.getItem('keep')").expect("eval"),
        serde_json::json!("me")
    );
    assert_eq!(
        wv.eval("localStorage.getItem('big')").expect("eval"),
        serde_json::Value::Null
    );
}

#[test]
fn javascript_disabled_storage_inert() {
    let mut wv = WebViewBuilder {
        javascript_enabled: false,
        ..WebViewBuilder::new()
    }
    .build()
    .expect("build");
    load(
        &mut wv,
        "<script>localStorage.setItem('k','v');</script><p>x</p>",
        "https://example.com/",
    );
    assert!(wv.eval("localStorage.getItem('k')").is_err());
    assert!(wv.local_storage("https://example.com/").is_none());
}

#[test]
fn lane52_persist_text_byte_identical_and_map_survives_persist() {
    // Lane-52 pin: the borrowed-stream persist must produce the
    // exact legacy on-disk bytes (`{"schema":1,"origins":{...}}`,
    // BTreeMap order, serde escaping incl. quotes/backslash/
    // control chars), and persisting must not consume or mutate
    // the live local map (subsequent page reads still succeed).
    let dir = std::env::temp_dir().join(format!(
        "feather-b7-lane52-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let mut wv = WebViewBuilder {
        data_dir: Some(dir.clone()),
        ..WebViewBuilder::new()
    }
    .build()
    .expect("build");
    load(&mut wv, "<p>x</p>", "https://example.com/");
    wv.eval("localStorage.setItem('b-key','second')")
        .expect("eval");
    wv.eval("localStorage.setItem('a-key','first')")
        .expect("eval");
    wv.eval(r#"localStorage.setItem('esc','qu"ote\\back')"#)
        .expect("eval");
    // Eval persists (adopt + persist after every eval turn).
    let path = dir.join("storage").join("local.json");
    let text = std::fs::read_to_string(&path).expect("local.json exists");
    // Legacy shape: schema first, origins BTreeMap-sorted, entries
    // sorted, values serde-escaped — byte-identical expectation.
    assert_eq!(
        text,
        "{\"schema\":1,\"origins\":{\"https://example.com\":{\
         \"a-key\":\"first\",\"b-key\":\"second\",\"esc\":\"qu\\\"ote\\\\back\"}}}"
    );
    // Live map intact after persist (not taken): page still reads.
    assert_eq!(
        wv.eval("localStorage.getItem('a-key')").expect("eval"),
        serde_json::json!("first")
    );
    assert_eq!(
        wv.eval("localStorage.length").expect("eval"),
        serde_json::json!(3)
    );
    // Reload-from-disk round trip through a fresh instance.
    wv.close();
    let mut wv2 = WebViewBuilder {
        data_dir: Some(dir.clone()),
        ..WebViewBuilder::new()
    }
    .build()
    .expect("build2");
    load(&mut wv2, "<p>x</p>", "https://example.com/");
    assert_eq!(
        wv2.eval("localStorage.getItem('esc')").expect("eval"),
        serde_json::json!("qu\"ote\\back")
    );
    wv2.close();
    let _ = std::fs::remove_dir_all(&dir);
}
