#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
//! Shell E2E smoke tests (`browser/tests/`, TEST-STRATEGY §2).
//!
//! These drive the shell only through the `feather-webview` public API
//! (ENGINE-BOUNDARY E3). The full tab/address/history E2E suite lands
//! with the P3 shell / M2 Android consumer.

use feather_webview::WebViewBuilder;

// D4 (FR-D2) shell-binary leg: `--history`/`--bookmarks` dump the
// persisted shell stores and `--bookmark` bookmarks the loaded page.
// These drive the built `feather-browser` binary headlessly with a
// temp `--profile` dir — public API + CLI surface only (E3).
#[test]
fn shell_d4_history_and_bookmark_round_trip() {
    use std::process::Command;

    let profile = std::env::temp_dir().join(format!(
        "feather-shell-d4-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    let profile_arg = format!("--profile={}", profile.display());
    let bin = env!("CARGO_BIN_EXE_feather-browser");

    // Load with --bookmark: the visit + bookmark persist to profile.
    let out = Command::new(bin)
        .args([
            "--headless",
            "--bookmark",
            &profile_arg,
            "data:text/html,<title>D4</title><h1>D4</h1>",
        ])
        .output()
        .expect("run shell");
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(profile.join("history.json").is_file());
    assert!(profile.join("bookmarks.json").is_file());

    // Fresh process, --history dump shows the persisted visit.
    let out = Command::new(bin)
        .args(["--headless", "--history", &profile_arg, "about:blank"])
        .output()
        .expect("run shell --history");
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("data:text/html"), "history dump: {stdout}");

    // Fresh process, --bookmarks dump shows the persisted bookmark.
    let out = Command::new(bin)
        .args(["--headless", "--bookmarks", &profile_arg, "about:blank"])
        .output()
        .expect("run shell --bookmarks");
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("data:text/html"), "bookmark dump: {stdout}");

    let _ = std::fs::remove_dir_all(&profile);
}

#[test]
fn shell_smoke_uses_public_api_only() {
    let mut webview = WebViewBuilder::new().build().expect("build");
    webview.load_html("<h1>Shell</h1>", None).expect("load");
    let (w, h, rgba) = webview.render_offscreen();
    assert!(w > 0 && h > 0);
    assert_eq!(rgba.len(), (w as usize) * (h as usize) * 4);
    assert!(!webview.can_go_back());
}
