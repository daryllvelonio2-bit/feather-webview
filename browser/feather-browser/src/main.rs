//! `feather-browser` — the literal Feather browser shell (browser/).
//!
//! One consumer of the engine: it depends **only** on the
//! `feather-webview` public API (ENGINE-BOUNDARY E3, ADR-005) and contains
//! zero parsing/layout/rendering/networking logic of its own. Tabs, address
//! bar, history, bookmarks, downloads and settings UI live here (P3+);
//! the Android consumer shell (M2) is the first of these.
//!
//! Foundation stub (W-0011): the binary parses the API-SPEC §5 CLI surface
//! and reports status; the windowed shell lands at P3/M2. G1 leg:
//! `--focus-order` dumps the engine tab order (public API only).
//! D4 leg: shell-owned history/bookmarks (`history.json`/
//! `bookmarks.json` under `--profile`, FR-D2); see `history` module.
//! D7 leg: `--profile=DIR` settings (`<dir>/settings.json`) seed the
//! engine options; CLI flags win over stored values.
//! G5 leg: `--locale=TAG` validates a BCP-47-ish tag, `--strings=PATH`
//! loads a JSON override file merged over `builtin_strings(locale)`,
//! `--dump-strings` prints the merged table (`key<TAB>value`, sorted)
//! and exits — the Fluent/gettext loader seam (ACCESSIBILITY §5).

#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

mod history;
mod settings;

use std::process::ExitCode;

const USAGE: &str = "\
Usage: feather-browser [OPTIONS] [URL]

Options:
  --headless               render without a window (foundation stub)
  --dump-dom               print the DOM of the loaded page (P0)
  --reader                 print reader-mode text and exit (D8)
  --find=QUERY             print find-in-page match offsets, count and current selection, and exit (D5)
  --find-next              with --find: advance selection one match (wraps) before printing (D5)
  --find-prev              with --find: move selection back one match (wraps) before printing (D5)
  --focus-order            print Tab-order node ids and exit (G1)
  --ipc                      grant+register the host.echo IPC handler (E2)
  --history                print shell history (newest first) and exit (D4)
  --bookmarks              print shell bookmarks and exit (D4)
  --bookmark               bookmark the loaded page (D4)
  --console                print page console messages and exit (E3/H3)
  --cdp                    enable the DevTools CDP-subset endpoint (E6, host opt-in)
  --screenshot=PATH        write a screenshot to PATH (P0)
  --print-pdf=PATH         print to PDF at PATH (P3)
  --width=N --height=N     viewport size in pixels
  --zoom=F                 page zoom factor 0.25-5.0, e.g. 1.5 (D6)
  --text-scale=F           text scaling factor 1.0-2.0, e.g. 1.5 (G3)
  --min-font-size=N        minimum font size in px, 0=off (G3)
  --permissions=LIST       comma list of permissions to grant to the origin, e.g. geolocation,camera (F5, deny-by-default)
  --https-only             HTTPS-only mode: upgrade http loads, block http subresources (F4)
  --no-cache                 clear the HTTP cache before loading (C3)
  --downloads                treat Content-Disposition attachments as downloads, list them and exit (C5)
  --no-js                  run with JavaScript disabled (static viewer)
  --reduced-motion         honor prefers-reduced-motion (X5)
  --locale=TAG             UI locale tag, e.g. de (G5)
  --strings=PATH           JSON {key:value} UI-string overrides merged over builtin_strings(locale) (G5)
  --dump-strings           print merged UI strings (key<TAB>value, sorted) and exit (G5)
  --color-scheme=SCHEME    light (default) or dark (A13)
  --contrast=PREF          no-preference (default), more, or custom (G3)
  --user-agent=UA          override the user agent
  --proxy=URI              http CONNECT proxy, e.g. http://127.0.0.1:8080 (C6)
  --profile=DIR            profile/data directory (persisted localStorage B7; settings.json D7)
  --save-settings          persist current CLI/settings to <profile>/settings.json (D7)
  --version                print version and exit
  --help                   print this help and exit

Exit codes: 0 ok, 1 load error, 2 usage error (API-SPEC §5).
";

/// Parsed command-line options (API-SPEC §5).
#[derive(Debug, Default, Clone, PartialEq)]
struct Options {
    url: Option<String>,
    headless: bool,
    dump_dom: bool,
    reader: bool,
    find: Option<String>,
    find_next: bool,
    find_prev: bool,
    focus_order: bool,
    /// E2 shell leg: `--ipc` grants `host.echo` and registers an
    /// echo IPC handler (public API only) before loading.
    ipc: bool,
    history: bool,
    bookmarks: bool,
    bookmark: bool,
    console: bool,
    cdp: bool,
    screenshot: Option<String>,
    print_pdf: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    zoom: Option<f32>,
    text_scale: Option<f32>,
    min_font_size: Option<f32>,
    permissions: Vec<feather_webview::Permission>,
    https_only: bool,
    no_cache: bool,
    downloads: bool,
    no_js: bool,
    reduced_motion: bool,
    locale: Option<String>,
    strings_path: Option<String>,
    dump_strings: bool,
    color_scheme: Option<feather_webview::ColorScheme>,
    contrast_preference: Option<feather_webview::ContrastPreference>,
    user_agent: Option<String>,
    proxy: Option<feather_webview::ProxyConfig>,
    profile: Option<String>,
    save_settings: bool,
    version: bool,
    help: bool,
}

/// Parse `args` (excluding program name); `Err(())` means usage error (exit 2).
fn parse_args(args: &[String]) -> Result<Options, ()> {
    let mut opts = Options::default();
    for arg in args {
        if arg == "--help" || arg == "-h" {
            opts.help = true;
        } else if arg == "--version" || arg == "-V" {
            opts.version = true;
        } else if arg == "--headless" {
            opts.headless = true;
        } else if arg == "--dump-dom" {
            opts.dump_dom = true;
        } else if arg == "--reader" {
            opts.reader = true;
        } else if let Some(v) = arg.strip_prefix("--find=") {
            opts.find = Some(v.to_owned());
        } else if arg == "--find-next" {
            opts.find_next = true;
        } else if arg == "--find-prev" {
            opts.find_prev = true;
        } else if arg == "--focus-order" {
            opts.focus_order = true;
        } else if arg == "--ipc" {
            opts.ipc = true;
        } else if arg == "--history" {
            opts.history = true;
        } else if arg == "--bookmarks" {
            opts.bookmarks = true;
        } else if arg == "--bookmark" {
            opts.bookmark = true;
        } else if arg == "--console" {
            opts.console = true;
        } else if arg == "--cdp" {
            opts.cdp = true;
        } else if let Some(v) = arg.strip_prefix("--permissions=") {
            // F5 shell leg: --permissions=geolocation,camera grants
            // those to the loaded origin only (deny-by-default
            // otherwise — SECURITY §6). Unknown names are a usage
            // error, never a silent grant.
            for name in v.split(',').filter(|s| !s.is_empty()) {
                let permission = match name.trim().to_ascii_lowercase().as_str() {
                    "notifications" => feather_webview::Permission::Notifications,
                    "geolocation" => feather_webview::Permission::Geolocation,
                    "camera" => feather_webview::Permission::Camera,
                    "microphone" => feather_webview::Permission::Microphone,
                    _ => return Err(()),
                };
                if !opts.permissions.contains(&permission) {
                    opts.permissions.push(permission);
                }
            }
        } else if arg == "--https-only" {
            opts.https_only = true;
        } else if arg == "--no-cache" {
            opts.no_cache = true;
        } else if arg == "--downloads" {
            opts.downloads = true;
        } else if arg == "--no-js" {
            opts.no_js = true;
        } else if arg == "--reduced-motion" {
            opts.reduced_motion = true;
        } else if let Some(v) = arg.strip_prefix("--locale=") {
            // G5 shell leg: a BCP-47-ish tag (letters/digits with
            // `-`/`_` separators, non-empty); garbage is a usage
            // error (exit 2), never silently coerced. Canonical
            // lowercase-primary resolution lives in the engine
            // (`canonical_locale`); the tag as typed is persisted.
            if !valid_locale_tag(v) {
                return Err(());
            }
            opts.locale = Some(v.to_owned());
        } else if let Some(v) = arg.strip_prefix("--strings=") {
            // G5 shell leg: JSON override file path (loaded at
            // startup; unreadable/malformed = usage error, exit 2).
            if v.is_empty() {
                return Err(());
            }
            opts.strings_path = Some(v.to_owned());
        } else if arg == "--dump-strings" {
            opts.dump_strings = true;
        } else if let Some(v) = arg.strip_prefix("--color-scheme=") {
            opts.color_scheme = Some(match v.to_ascii_lowercase().as_str() {
                "light" => feather_webview::ColorScheme::Light,
                "dark" => feather_webview::ColorScheme::Dark,
                _ => return Err(()),
            });
        } else if let Some(v) = arg.strip_prefix("--contrast=") {
            // G3 high-contrast shell leg: --contrast=more|no-preference|custom.
            opts.contrast_preference = Some(match v.to_ascii_lowercase().as_str() {
                "no-preference" => feather_webview::ContrastPreference::NoPreference,
                "more" => feather_webview::ContrastPreference::More,
                "custom" => feather_webview::ContrastPreference::Custom,
                _ => return Err(()),
            });
        } else if let Some(v) = arg.strip_prefix("--screenshot=") {
            opts.screenshot = Some(v.to_owned());
        } else if let Some(v) = arg.strip_prefix("--print-pdf=") {
            opts.print_pdf = Some(v.to_owned());
        } else if let Some(v) = arg.strip_prefix("--width=") {
            opts.width = Some(v.parse().map_err(|_| ())?);
        } else if let Some(v) = arg.strip_prefix("--height=") {
            opts.height = Some(v.parse().map_err(|_| ())?);
        } else if let Some(v) = arg.strip_prefix("--zoom=") {
            let scale: f32 = v.parse().map_err(|_| ())?;
            if !scale.is_finite() || scale <= 0.0 {
                return Err(());
            }
            opts.zoom = Some(scale);
        } else if let Some(v) = arg.strip_prefix("--text-scale=") {
            // G3 shell leg: text scaling 1.0-2.0 (ACCESSIBILITY §2).
            // Out-of-range finite values clamp in the engine
            // (set_text_scale), mirroring --zoom's parse-then-clamp;
            // non-finite/non-positive is a usage error.
            let scale: f32 = v.parse().map_err(|_| ())?;
            if !scale.is_finite() || scale <= 0.0 {
                return Err(());
            }
            opts.text_scale = Some(scale);
        } else if let Some(v) = arg.strip_prefix("--min-font-size=") {
            // G3 shell leg: minimum font floor in px, 0 = off.
            let px: f32 = v.parse().map_err(|_| ())?;
            if !px.is_finite() || px < 0.0 {
                return Err(());
            }
            opts.min_font_size = Some(px);
        } else if let Some(v) = arg.strip_prefix("--user-agent=") {
            opts.user_agent = Some(v.to_owned());
        } else if let Some(v) = arg.strip_prefix("--proxy=") {
            // C6: invalid proxy = usage error (exit 2), never echoed.
            opts.proxy = Some(feather_webview::ProxyConfig::new(v).map_err(|_| ())?);
        } else if let Some(v) = arg.strip_prefix("--profile=") {
            opts.profile = Some(v.to_owned());
        } else if arg == "--save-settings" {
            opts.save_settings = true;
        } else if arg.starts_with('-') {
            return Err(());
        } else if opts.url.is_none() {
            opts.url = Some(arg.clone());
        } else {
            return Err(());
        }
    }
    Ok(opts)
}

/// G5 locale-tag validation (shell leg): non-empty, ASCII
/// letters/digits with `-`/`_` separators (e.g. `de`, `de-AT`,
/// `zh_Hant`). Anything else is a usage error at parse time.
fn valid_locale_tag(tag: &str) -> bool {
    let tag = tag.trim();
    !tag.is_empty()
        && tag
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// G5 string-override loader: read a JSON `{key: value}` object from
/// `path`; `Err(())` (exit 2) on unreadable/malformed/non-string
/// values. Empty keys are dropped by the engine merge, never panic.
fn load_string_overrides(path: &str) -> Result<std::collections::HashMap<String, String>, ()> {
    let text = std::fs::read_to_string(path).map_err(|_| ())?;
    parse_string_overrides(&text)
}

fn parse_string_overrides(text: &str) -> Result<std::collections::HashMap<String, String>, ()> {
    let value: serde_json::Value = serde_json::from_str(text).map_err(|_| ())?;
    let obj = value.as_object().ok_or(())?;
    let mut out = std::collections::HashMap::new();
    for (key, val) in obj {
        let val = val.as_str().ok_or(())?;
        out.insert(key.clone(), val.to_owned());
    }
    Ok(out)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let opts = match parse_args(&args) {
        Ok(opts) => opts,
        Err(()) => {
            eprint!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    if opts.help {
        print!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    if opts.version {
        // CARGO_PKG_VERSION is injected by Cargo at build time (CI builds).
        println!("feather-browser {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }

    // G5 shell leg: resolve UI strings (builtin en/de/es merged
    // under --strings=PATH JSON overrides) and optionally dump +
    // exit before any webview construction — the externalization
    // seam a Fluent/gettext loader will plug into. Unreadable or
    // malformed override files are a usage error (exit 2).
    let eff_locale_for_dump = opts.locale.clone().unwrap_or_else(|| "en".to_string());
    let overrides = match &opts.strings_path {
        Some(path) => match load_string_overrides(path) {
            Ok(map) => map,
            Err(()) => {
                eprint!("{USAGE}");
                return ExitCode::from(2);
            }
        },
        None => std::collections::HashMap::new(),
    };
    let localized =
        feather_webview::builtin_strings(&eff_locale_for_dump).with_overrides(&overrides);
    if opts.dump_strings {
        let mut keys: Vec<&String> = localized.strings.keys().collect();
        keys.sort();
        for key in keys {
            println!("{}\t{}", key, localized.strings[key]);
        }
        return ExitCode::SUCCESS;
    }

    // D7 settings leg (shell): `<profile>/settings.json` seeds the
    // engine options; CLI flags win over stored values. No profile
    // ⇒ defaults only, nothing read or written.
    let profile_dir = opts.profile.as_ref().map(std::path::PathBuf::from);
    let stored = settings::Settings::load(profile_dir.as_deref());
    let eff_zoom = opts.zoom.or(Some(stored.zoom));
    let eff_text_scale = opts.text_scale.or(Some(stored.text_scale));
    let eff_min_font_size = opts.min_font_size.or(Some(stored.min_font_size));
    let eff_theme = opts
        .color_scheme
        .unwrap_or_else(|| feather_webview::ColorScheme::from_host_value(&stored.theme));
    let eff_javascript = !opts.no_js && stored.javascript_enabled;
    let eff_https_only = opts.https_only || stored.https_only;
    let eff_reduced_motion = opts.reduced_motion || stored.reduced_motion;
    let eff_locale = opts.locale.clone().unwrap_or_else(|| stored.locale.clone());
    let eff_user_agent = opts
        .user_agent
        .clone()
        .or_else(|| stored.user_agent.clone());

    // Foundation stub: exercise the public API only (E3). The windowed
    // shell (tabs/address bar/history) lands at P3; Android consumer M2.
    // E3/H3 shell leg: --console installs an event sink collecting
    // page console messages (printed after the load below); without
    // it the shell installs no sink (headless default).
    let console_log: std::sync::Arc<std::sync::Mutex<Vec<(String, String)>>> =
        std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let console_sink = std::sync::Arc::clone(&console_log);
    let builder = feather_webview::WebViewBuilder {
        javascript_enabled: eff_javascript,
        user_agent: eff_user_agent.clone(),
        // B7 shell leg: --profile wires the engine data_dir so
        // localStorage persists per origin (public API only, E3).
        data_dir: profile_dir.clone(),
        size: (opts.width.unwrap_or(1280), opts.height.unwrap_or(800)),
        reduced_motion: eff_reduced_motion,
        devtools_enabled: opts.cdp,
        https_only: eff_https_only,
        downloads_enabled: opts.downloads,
        proxy: opts.proxy.clone(),
        locale: Some(eff_locale.clone()),
        color_scheme: Some(eff_theme),
        contrast_preference: opts.contrast_preference,
        on_event: if opts.console {
            Some(Box::new(move |event| {
                if let feather_webview::WebViewEvent::Console { level, text } = event {
                    let name = match level {
                        feather_webview::LogLevel::Info => "info",
                        feather_webview::LogLevel::Warn => "warn",
                        feather_webview::LogLevel::Error => "error",
                        _ => "log",
                    };
                    console_sink
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push((name.to_owned(), text));
                }
            }))
        } else {
            None
        },
        ..feather_webview::WebViewBuilder::new()
    };
    let mut webview = match builder.build() {
        Ok(webview) => webview,
        Err(err) => {
            eprintln!("feather-browser: failed to create webview: {err}");
            return ExitCode::from(1);
        }
    };

    // E2 shell leg: `--ipc` grants the `host.echo` capability and
    // registers an echo handler through the public API only
    // (FR-E0 boundary). Page `window.feather.invoke('host.echo', …)`
    // then forwards as `WebViewEvent::Ipc` and, once the host
    // answers via `respond_ipc`, resolves the page Promise with the
    // echoed args. Registration is explicit — an unregistered
    // method rejects -32601 without forwarding (API-SPEC §4).
    if opts.ipc {
        webview.set_sandbox_policy(feather_webview::SandboxPolicy::with_grants(&["host.echo"]));
        webview.register_ipc_handler("host.echo");
    }

    // E2 shell echo wiring: record `host.echo` args from the event
    // sink (public API only) so pending invokes can be settled after
    // load. `WebViewEvent::Ipc` carries no invoke id by design
    // (frozen API); settlement is by method via `respond_ipc_result`.
    use std::sync::{Arc, Mutex};
    let ipc_echo: Arc<Mutex<Option<feather_webview::JsValue>>> = Arc::new(Mutex::new(None));
    if opts.ipc {
        let sink = Arc::clone(&ipc_echo);
        webview.set_on_event(Some(Box::new(move |event| {
            if let feather_webview::WebViewEvent::Ipc { method, args } = event {
                if method == "host.echo" {
                    if let Ok(mut guard) = sink.lock() {
                        *guard = Some(args);
                    }
                }
            }
        })));
    }

    // D6 zoom leg (shell): CLI --zoom (or stored zoom) maps to the
    // engine zoom scale; the engine clamps to 25-500%.
    if let Some(scale) = eff_zoom {
        webview.set_zoom(scale);
    }

    // C3 cache leg (shell): --no-cache clears the engine HTTP cache
    // before loading (manual reload semantics).
    if opts.no_cache {
        webview.clear_cache();
    }
    // G3 text-scaling leg (shell): --text-scale/--min-font-size (or
    // stored values) map to the engine text scale (100-200%) and
    // min-font floor. Applied before load so the first render is
    // already scaled; the engine clamps the scale to 1.0-2.0.
    if let Some(scale) = eff_text_scale {
        webview.set_text_scale(scale);
    }
    if let Some(px) = eff_min_font_size {
        webview.set_min_font_size(px);
    }

    // D7 save leg: `--save-settings` persists the effective values
    // (CLI winning over stored) to `<profile>/settings.json`.
    // Without `--profile` this is a usage error: there is nowhere
    // durable to write, and silently dropping the request would lie.
    if opts.save_settings {
        if profile_dir.is_none() {
            eprintln!("feather-browser: --save-settings requires --profile=DIR");
            return ExitCode::from(2);
        }
        let effective = settings::Settings {
            zoom: webview.zoom(),
            text_scale: webview.text_scale(),
            min_font_size: webview.min_font_size(),
            theme: eff_theme.as_str().to_owned(),
            javascript_enabled: eff_javascript,
            https_only: eff_https_only,
            reduced_motion: eff_reduced_motion,
            locale: eff_locale.clone(),
            user_agent: eff_user_agent.clone(),
        };
        effective.save(profile_dir.as_deref());
    }

    // F5 permissions leg (shell): grant the CLI-requested
    // permissions to the loaded origin only (the engine normalizes
    // the URL to scheme://host[:port] in `record`). Deny-by-default
    // otherwise.
    if !opts.permissions.is_empty() {
        if let Some(url) = webview.current_url().map(str::to_owned) {
            let mut policy = webview.permission_policy().clone();
            for &permission in &opts.permissions {
                policy.record(
                    &url,
                    permission,
                    feather_webview::PermissionDecision::Granted,
                );
            }
            webview.set_permission_policy(policy);
        }
    }

    let load_result = match &opts.url {
        Some(url) => webview.load_url(url).map(|_| ()),
        None => webview.load_html("<h1>Feather</h1><p>New tab (foundation stub).</p>", None),
    };
    if let Err(err) = load_result {
        eprintln!("feather-browser: load failed: {err}");
        return ExitCode::from(1);
    }

    // E2 echo settlement: resolve pending `host.echo` invokes with
    // their recorded args, then run one turn so page promises land.
    if opts.ipc {
        if let Some(args) = ipc_echo.lock().ok().and_then(|g| g.clone()) {
            webview.respond_ipc_result("host.echo", args);
        }
        webview.run_event_loop_turn();
    }

    // D4 leg (shell, FR-D2): history/bookmarks are shell-owned
    // stores persisted under --profile (ENGINE-BOUNDARY E3: only
    // public API — current_url/title — is read). Every successful
    // load records a visit; --bookmark bookmarks the loaded page.
    // --history/--bookmarks dump the stores and exit (before the
    // render) so the persisted state is inspectable headlessly.
    let profile_dir = opts.profile.as_ref().map(std::path::PathBuf::from);
    let mut history_store = history::HistoryStore::load(profile_dir.as_deref());
    let mut bookmark_store = history::BookmarkStore::load(profile_dir.as_deref());
    if let Some(visited_url) = webview.current_url().map(str::to_owned) {
        let visited_title = webview.title().unwrap_or("").to_owned();
        history_store.record(&visited_url, &visited_title);
        history_store.save(profile_dir.as_deref());
        if opts.bookmark {
            bookmark_store.add(&visited_url, &visited_title);
            bookmark_store.save(profile_dir.as_deref());
        }
    }
    if opts.history {
        for entry in history_store.entries() {
            if entry.title.is_empty() {
                println!("{}", entry.url);
            } else {
                println!("{}\t{}", entry.url, entry.title);
            }
        }
        return ExitCode::SUCCESS;
    }
    if opts.bookmarks {
        for bookmark in bookmark_store.bookmarks() {
            if bookmark.title.is_empty() {
                println!("{}", bookmark.url);
            } else {
                println!("{}\t{}", bookmark.url, bookmark.title);
            }
        }
        return ExitCode::SUCCESS;
    }

    // C5 downloads leg (shell): engine public API only — list the
    // detected downloads (name, size, executable drive-by WARNING)
    // and exit; the windowed save dialog / streaming / progress UI
    // lands with the P3 shell UI.
    if opts.downloads {
        for download in webview.downloads() {
            let size = download
                .size_bytes
                .map_or_else(|| "unknown".to_owned(), |n| n.to_string());
            if download.executable_warning {
                println!(
                    "download: {} ({} bytes) WARNING: executable file — opening may run code",
                    download.suggested_name, size
                );
            } else {
                println!("download: {} ({} bytes)", download.suggested_name, size);
            }
        }
        return ExitCode::SUCCESS;
    }

    // D8 reader leg (shell): extraction is engine public API only.
    if opts.reader {
        let reader = webview.reader_text();
        println!("{}", reader.plain_text());
        return ExitCode::SUCCESS;
    }
    // E6 CDP leg (shell): stdio JSON-lines loop when --cdp is set.
    if opts.cdp {
        use std::io::{BufRead, Write};
        let stdin = std::io::stdin();
        let mut stdout = std::io::stdout();
        for line in stdin.lock().lines() {
            let Ok(line) = line else { break };
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            match webview.handle_cdp(trimmed) {
                Ok(resp) => {
                    let _ = writeln!(stdout, "{resp}");
                    let _ = stdout.flush();
                }
                Err(err) => {
                    let _ = writeln!(
                        stdout,
                        "{{\"id\":null,\"error\":{{\"code\":-32000,\"message\":\"{err}\"}}}}"
                    );
                    let _ = stdout.flush();
                }
            }
        }
        return ExitCode::SUCCESS;
    }

    // D5 find leg (shell): engine cursor only (count + next/prev);
    // the windowed find bar and highlight painting land with the
    // P3 shell UI. --find-next/--find-prev step the selection
    // (wrapping) before printing; both together is a usage error
    // (exit 2) — silently picking one direction would lie.
    if let Some(query) = &opts.find {
        if opts.find_next && opts.find_prev {
            eprintln!("feather-browser: --find-next and --find-prev are mutually exclusive");
            return ExitCode::from(2);
        }
        let mut results = webview.find(query);
        if opts.find_next {
            results = webview.find_step(false);
        } else if opts.find_prev {
            results = webview.find_step(true);
        }
        for m in &results.matches {
            println!("{}:{}..{}", m.node, m.start, m.end);
        }
        match results.current {
            Some(index) => println!("find: {} of {}", index + 1, results.total()),
            None => println!("find: 0 of {}", results.total()),
        }
        return ExitCode::SUCCESS;
    }
    // G1 keyboard leg (shell): engine tab order only; the windowed
    // Tab handling + visible focus ring land with the P3 shell UI.
    if opts.focus_order {
        for id in webview.tab_order() {
            println!("{id}");
        }
        return ExitCode::SUCCESS;
    }

    // E3/H3 console leg (shell): print captured page console in
    // emission order as `level: text` (engine public API only);
    // the windowed console pane / dev overlay lands with P3 shell UI.
    if opts.console {
        let messages = console_log
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        for (level, text) in &messages {
            println!("{level}: {text}");
        }
        return ExitCode::SUCCESS;
    }

    // A12 print leg (shell): --print-pdf=PATH writes the engine PDF
    // (API-SPEC §5) and exits; generation is engine-only (E3).
    if let Some(path) = &opts.print_pdf {
        match webview.print_to_pdf_file(std::path::Path::new(path)) {
            Ok(()) => return ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("feather-browser: print-pdf failed: {err}");
                return ExitCode::from(1);
            }
        }
    }

    let (width, height, _rgba) = webview.render_offscreen();
    println!(
        "feather-browser: foundation stub loaded {} (headless={}, render {}x{}, js={}, zoom={}, text-scale={}, theme={}, https-only={}, history={})",
        opts.url.as_deref().unwrap_or("about:blank"),
        opts.headless,
        width,
        height,
        !opts.no_js,
        webview.zoom(),
        webview.text_scale(),
        eff_theme.as_str(),
        eff_https_only,
        history_store.len(),
    );
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_url_and_flags() {
        let opts = parse_args(&[
            "--headless".into(),
            "--width=800".into(),
            "https://example.org".into(),
        ])
        .expect("parse");
        assert_eq!(opts.url.as_deref(), Some("https://example.org"));
        assert!(opts.headless);
        assert_eq!(opts.width, Some(800));
    }

    #[test]
    fn rejects_unknown_flags_and_extra_urls() {
        assert!(parse_args(&["--nope".into()]).is_err());
        assert!(parse_args(&["a".into(), "b".into()]).is_err());
    }

    #[test]
    fn version_and_help_are_recognized() {
        assert!(parse_args(&["--version".into()]).expect("parse").version);
        assert!(parse_args(&["--help".into()]).expect("parse").help);
    }

    #[test]
    fn parses_p4_flags() {
        let opts = parse_args(&[
            "--reader".into(),
            "--cdp".into(),
            "--reduced-motion".into(),
            "--locale=de".into(),
            "https://example.org".into(),
        ])
        .expect("parse");
        assert!(opts.reader);
        assert!(opts.cdp);
        assert!(opts.reduced_motion);
        assert_eq!(opts.locale.as_deref(), Some("de"));
    }

    #[test]
    fn parses_d6_zoom_flag() {
        let opts = parse_args(&["--zoom=1.5".into(), "https://example.org".into()]).expect("parse");
        assert_eq!(opts.zoom, Some(1.5));
        assert!(parse_args(&["--zoom=abc".into()]).is_err());
        assert!(parse_args(&["--zoom=0".into()]).is_err());
        assert!(parse_args(&["--zoom=-1".into()]).is_err());
    }
    #[test]
    fn parses_g3_text_scaling_flags() {
        let opts = parse_args(&[
            "--text-scale=1.5".into(),
            "--min-font-size=14".into(),
            "https://example.org".into(),
        ])
        .expect("parse");
        assert_eq!(opts.text_scale, Some(1.5));
        assert_eq!(opts.min_font_size, Some(14.0));
        // 0 disables the floor (valid); negatives/garbage are usage errors.
        let opts =
            parse_args(&["--min-font-size=0".into(), "https://example.org".into()]).expect("parse");
        assert_eq!(opts.min_font_size, Some(0.0));
        assert!(parse_args(&["--text-scale=abc".into()]).is_err());
        assert!(parse_args(&["--text-scale=0".into()]).is_err());
        assert!(parse_args(&["--text-scale=-1".into()]).is_err());
        assert!(parse_args(&["--min-font-size=-1".into()]).is_err());
        assert!(parse_args(&["--min-font-size=abc".into()]).is_err());
    }

    #[test]
    fn parses_a13_color_scheme_flag() {
        let opts = parse_args(&["--color-scheme=dark".into(), "https://example.org".into()])
            .expect("parse");
        assert_eq!(opts.color_scheme, Some(feather_webview::ColorScheme::Dark));
        let opts = parse_args(&["--color-scheme=LIGHT".into(), "https://example.org".into()])
            .expect("parse");
        assert_eq!(opts.color_scheme, Some(feather_webview::ColorScheme::Light));
        assert!(
            parse_args(&["--color-scheme=sepia".into(), "https://example.org".into()]).is_err()
        );
    }

    #[test]
    fn parses_g3_contrast_flag() {
        let opts =
            parse_args(&["--contrast=more".into(), "https://example.org".into()]).expect("parse");
        assert_eq!(
            opts.contrast_preference,
            Some(feather_webview::ContrastPreference::More)
        );
        let opts = parse_args(&[
            "--contrast=NO-PREFERENCE".into(),
            "https://example.org".into(),
        ])
        .expect("parse");
        assert_eq!(
            opts.contrast_preference,
            Some(feather_webview::ContrastPreference::NoPreference)
        );
        let opts =
            parse_args(&["--contrast=custom".into(), "https://example.org".into()]).expect("parse");
        assert_eq!(
            opts.contrast_preference,
            Some(feather_webview::ContrastPreference::Custom)
        );
        assert!(parse_args(&["--contrast=sepia".into(), "https://example.org".into()]).is_err());
        // Default: no flag → no preference forced (engine default).
        let plain = parse_args(&["https://example.org".into()]).expect("parse");
        assert_eq!(plain.contrast_preference, None);
    }

    #[test]
    fn parses_f5_permissions_flag() {
        let opts = parse_args(&[
            "--permissions=geolocation,camera".into(),
            "https://example.org".into(),
        ])
        .expect("parse");
        assert_eq!(
            opts.permissions,
            vec![
                feather_webview::Permission::Geolocation,
                feather_webview::Permission::Camera,
            ]
        );
        // Deny-by-default: no flag → no grants.
        let plain = parse_args(&["https://example.org".into()]).expect("parse");
        assert!(plain.permissions.is_empty());
        // Unknown permission names are a usage error, never a grant.
        assert!(parse_args(&["--permissions=teleport".into()]).is_err());
    }

    #[test]
    fn parses_f4_https_only_flag() {
        let opts =
            parse_args(&["--https-only".into(), "https://example.org".into()]).expect("parse");
        assert!(opts.https_only);
        let plain = parse_args(&["https://example.org".into()]).expect("parse");
        assert!(!plain.https_only);
    }

    #[test]
    fn parses_c6_proxy_flag() {
        let opts = parse_args(&[
            "--proxy=http://127.0.0.1:8080".into(),
            "https://example.org".into(),
        ])
        .expect("parse");
        assert_eq!(
            opts.proxy.map(|p| p.redacted()),
            Some("http://127.0.0.1:8080".to_string())
        );
        // Invalid / unsupported proxies are usage errors (exit 2).
        assert!(parse_args(&["--proxy=socks5://127.0.0.1:1080".into()]).is_err());
        assert!(parse_args(&["--proxy=".into()]).is_err());
        let plain = parse_args(&["https://example.org".into()]).expect("parse");
        assert_eq!(plain.proxy, None);
    }

    #[test]
    fn parses_g1_focus_order_flag() {
        let opts =
            parse_args(&["--focus-order".into(), "https://example.org".into()]).expect("parse");
        assert!(opts.focus_order);
        let plain = parse_args(&["https://example.org".into()]).expect("parse");
        assert!(!plain.focus_order);
    }

    #[test]
    fn parses_e2_ipc_flag() {
        // E2 shell leg: `--ipc` grants+registers host.echo (deny
        // by default otherwise — unregistered methods reject).
        let opts = parse_args(&["--ipc".into(), "https://example.org".into()]).expect("parse");
        assert!(opts.ipc);
        let plain = parse_args(&["https://example.org".into()]).expect("parse");
        assert!(!plain.ipc);
    }

    #[test]
    fn parses_c3_no_cache_flag() {
        let opts = parse_args(&["--no-cache".into(), "https://example.org".into()]).expect("parse");
        assert!(opts.no_cache);
        let plain = parse_args(&["https://example.org".into()]).expect("parse");
        assert!(!plain.no_cache);
    }

    #[test]
    fn parses_b7_profile_flag() {
        // B7 shell leg: --profile=<dir> maps to the engine data_dir
        // (persisted localStorage); absent → in-memory storage.
        let opts = parse_args(&[
            "--profile=/tmp/feather-profile".into(),
            "https://example.org".into(),
        ])
        .expect("parse");
        assert_eq!(opts.profile.as_deref(), Some("/tmp/feather-profile"));
        let plain = parse_args(&["https://example.org".into()]).expect("parse");
        assert!(plain.profile.is_none());
    }

    #[test]
    fn parses_a12_print_pdf_flag() {
        let opts = parse_args(&["--print-pdf=out.pdf".into(), "https://example.org".into()])
            .expect("parse");
        assert_eq!(opts.print_pdf.as_deref(), Some("out.pdf"));
        let plain = parse_args(&["https://example.org".into()]).expect("parse");
        assert!(plain.print_pdf.is_none());
    }

    #[test]
    fn parses_d4_history_bookmark_flags() {
        // D4 shell leg: --history/--bookmarks dump the shell stores,
        // --bookmark bookmarks the loaded page. Absent → no dumps.
        let opts = parse_args(&[
            "--history".into(),
            "--bookmarks".into(),
            "--bookmark".into(),
            "https://example.org".into(),
        ])
        .expect("parse");
        assert!(opts.history);
        assert!(opts.bookmarks);
        assert!(opts.bookmark);
        let plain = parse_args(&["https://example.org".into()]).expect("parse");
        assert!(!plain.history);
        assert!(!plain.bookmarks);
        assert!(!plain.bookmark);
    }

    #[test]
    fn parses_d5_find_flags() {
        // D5 shell leg: --find=<query> plus optional --find-next/
        // --find-prev stepping; absent → no find dump.
        let opts = parse_args(&[
            "--find=needle".into(),
            "--find-next".into(),
            "https://example.org".into(),
        ])
        .expect("parse");
        assert_eq!(opts.find.as_deref(), Some("needle"));
        assert!(opts.find_next);
        assert!(!opts.find_prev);
        let opts =
            parse_args(&["--find-prev".into(), "https://example.org".into()]).expect("parse");
        assert!(opts.find_prev);
        assert!(!opts.find_next);
        let plain = parse_args(&["https://example.org".into()]).expect("parse");
        assert!(plain.find.is_none());
        assert!(!plain.find_next);
        assert!(!plain.find_prev);
    }

    #[test]
    fn parses_d7_save_settings_flag() {
        // D7 shell leg: --save-settings persists effective values to
        // <profile>/settings.json; absent by default.
        let opts = parse_args(&[
            "--profile=/tmp/feather-profile".into(),
            "--save-settings".into(),
            "https://example.org".into(),
        ])
        .expect("parse");
        assert!(opts.save_settings);
        let plain = parse_args(&["https://example.org".into()]).expect("parse");
        assert!(!plain.save_settings);
    }

    #[test]
    fn parses_e3_console_flag() {
        let opts = parse_args(&["--console".into(), "https://example.org".into()]).expect("parse");
        assert!(opts.console);
        let plain = parse_args(&["https://example.org".into()]).expect("parse");
        assert!(!plain.console);
    }

    #[test]
    fn parses_c5_downloads_flag() {
        // C5 shell leg: --downloads treats attachments as downloads;
        // absent by default (attachment bodies render as pages).
        let opts =
            parse_args(&["--downloads".into(), "https://example.org".into()]).expect("parse");
        assert!(opts.downloads);
        let plain = parse_args(&["https://example.org".into()]).expect("parse");
        assert!(!plain.downloads);
    }

    #[test]
    fn parses_g5_locale_and_strings_flags() {
        // G5 shell leg: valid BCP-47-ish tags pass as typed;
        // garbage/empty is a usage error; --strings/--dump-strings
        // default off.
        assert!(valid_locale_tag("de"));
        assert!(valid_locale_tag("de-AT"));
        assert!(valid_locale_tag("zh_Hant"));
        assert!(!valid_locale_tag(""));
        assert!(!valid_locale_tag("  "));
        assert!(!valid_locale_tag("de AT"));
        assert!(!valid_locale_tag("de!"));
        let opts = parse_args(&[
            "--locale=DE-AT".into(),
            "--strings=/tmp/over.json".into(),
            "--dump-strings".into(),
            "https://example.org".into(),
        ])
        .expect("parse");
        assert_eq!(opts.locale.as_deref(), Some("DE-AT"));
        assert_eq!(opts.strings_path.as_deref(), Some("/tmp/over.json"));
        assert!(opts.dump_strings);
        assert!(parse_args(&["--locale=".into()]).is_err());
        assert!(parse_args(&["--locale=de AT".into()]).is_err());
        assert!(parse_args(&["--strings=".into()]).is_err());
        // Override parser: string map only; malformed/non-string err.
        let map = parse_string_overrides(r#"{"back":"Retour","k":"v"}"#).expect("parse");
        assert_eq!(map.get("back").map(String::as_str), Some("Retour"));
        assert!(parse_string_overrides("not json").is_err());
        assert!(parse_string_overrides(r#"{"back":1}"#).is_err());
        assert!(parse_string_overrides(r#"["back"]"#).is_err());
        // Unreadable path is a usage error, never a panic/default.
        assert!(load_string_overrides("/nonexistent-feather-g5.json").is_err());
    }
}
