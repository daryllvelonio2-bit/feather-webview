# Developer API Manual — Feather Engine

For embedders of the reusable engine (`engine/feather-webview`). The browser
app is a reference consumer; everything here works without it.

## 1. Quick Start
```rust
use feather_webview::{WebViewBuilder, WebViewEvent};

fn main() {
    let mut wv = WebViewBuilder::new()
        .on_event(|e| match e {
            WebViewEvent::TitleChanged(t) => println!("title: {t}"),
            WebViewEvent::Ipc { method, args } => { /* handle JS→host call */ }
            WebViewEvent::Error { message, .. } => eprintln!("error: {message}"),
            _ => {}
        })
        .build().expect("build webview");

    wv.load_url("https://example.com").unwrap();
    wv.eval("document.title").unwrap();   // P1+ (JS feature)
}
```

## 2. Core API (see API-SPEC.md §1 for the normative surface)
- `load_url` / `load_html` / `reload` / `stop` / `go_back` / `go_forward`
- `eval` (JS feature) · `invoke_handler` (host→JS) · `window.feather.invoke` (JS→host)
- `title()`, `can_go_back()`, `set_zoom()`, `render_offscreen()`
- Events: load lifecycle, title, console, navigation veto, IPC, permission,
  cert-error, download/response started (API-SPEC §2)

## 3. Configuration That Matters
| Builder option | Effect |
|---|---|
| `javascript_enabled=false` | static mode — the ≤3 MB footprint path (no Boa init) |
| `data_dir=None` | fully in-memory (no cache/cookies/storage on disk) |
| `user_agent` | honest Feather UA by default; override only if you must |
| `on_event` | all shell policy lives here (prompts, recording, vetoes) |

## 4. Headless / Server Use
`HeadlessWebView` + `render_offscreen()` → RGBA pixels, no window, `Send`.
Use for CI screenshots, thumbnail generation, conversion pipelines.

## 5. Embedding Checklist (security/privacy duties of the host)
- Treat `Ipc` args as untrusted (validate schema, size, origin).
- Don't log page content/IPC payloads with user data without consent (PRIVACY §6).
- Veto navigations you don't expect; never auto-allow cert errors.
- Disclosure: single-process until P4 — don't market as Chromium-grade sandbox (SECURITY §5).

## 6. Footprint Recipes
- Static docs viewer: `--no-default-features` + `javascript_enabled=false`.
- Full web content: default features (js+net). Budget numbers: PERFORMANCE.md §7.
