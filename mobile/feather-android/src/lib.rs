//! `feather-android` — JNI host seam for the Feather engine (M1, ADR-006).
//!
//! The Android `Activity` owns the window, touch input, IME, and
//! lifecycle; this crate owns the engine instance behind a raw handle.
//! Every JNI entry point is panic-safe (catch_unwind) and null-checked:
//! a bad handle or bad string yields a sentinel return, never UB/abort.
//!
//! Surface model (P0 leg): the host renders offscreen RGBA via
//! [`WebView::render_offscreen`] into an Android `Bitmap` (alpha_8 →
//! ARGB copy host-side). A native-window surface replaces this when the
//! M1 atom list reaches the wgpu/ANativeWindow leg.

#![cfg_attr(not(target_os = "android"), allow(unused))]
use std::collections::VecDeque;
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex};

use feather_webview::{ColorScheme, WebView, WebViewBuilder, WebViewEvent};
use jni::objects::{JByteArray, JClass, JString};
use jni::sys::{jbyteArray, jfloat, jint, jlong, jstring};
use jni::JNIEnv;

const MAX_CONSOLE_ENTRIES: usize = 200;
const MAX_CONSOLE_CHARS: usize = 1200;

/// Wrap a [`WebView`] for JNI lifetime. Leaked intentionally: the Activity
/// calls `nativeDestroy` exactly once; double-destroy is a no-op via the
/// null-checked take in `native_destroy`.
struct HostState {
    webview: Option<WebView>,
    console_log: Arc<Mutex<VecDeque<String>>>,
}

fn push_host_log(log: &Arc<Mutex<VecDeque<String>>>, line: String) {
    let mut guard = log.lock().unwrap_or_else(|e| e.into_inner());
    if guard.len() >= MAX_CONSOLE_ENTRIES {
        guard.pop_front();
    }
    let clipped: String = line.chars().take(MAX_CONSOLE_CHARS).collect();
    guard.push_back(clipped);
}

fn guard<F: FnOnce(&mut HostState) -> i32>(state: *mut HostState, f: F) -> i32 {
    if state.is_null() {
        return -1;
    }
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: pointer originates from native_create's Box::into_raw;
        // the host pairs create/destroy 1:1 and nulls its handle after.
        let state = unsafe { &mut *state };
        f(state)
    }));
    result.unwrap_or(-2)
}

fn jstring_to_string(env: &mut JNIEnv<'_>, value: jstring) -> Option<String> {
    if value.is_null() {
        return None;
    }
    // SAFETY: `value` is a live JVM string reference per the JNI calling
    // convention; checked non-null above.
    let jstr = unsafe { JString::from_raw(value) };
    let java_str = env.get_string(&jstr).ok()?;
    Some(java_str.to_str().ok()?.to_owned())
}

#[cfg(target_os = "android")]
fn install_panic_log_hook() {
    use std::sync::Once;
    static ONCE: Once = Once::new();
    #[link(name = "log")]
    unsafe extern "C" {
        fn __android_log_write(
            prio: std::ffi::c_int,
            tag: *const std::ffi::c_char,
            text: *const std::ffi::c_char,
        ) -> std::ffi::c_int;
    }
    ONCE.call_once(|| {
        std::panic::set_hook(Box::new(|info| {
            let msg = format!("{info}");
            if let Ok(cmsg) = std::ffi::CString::new(msg.replace('\0', "")) {
                let tag = c"FeatherPanic";
                // SAFETY: valid C strings passed to Android logcat sink.
                unsafe {
                    __android_log_write(6, tag.as_ptr(), cmsg.as_ptr());
                }
            }
        }));
    });
}

#[cfg(not(target_os = "android"))]
fn install_panic_log_hook() {}

#[cfg(target_os = "android")]
fn install_system_fallback_fonts() {
    use std::sync::Once;
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // Parse large system fonts (notably 20MB NotoSansCJK-Regular.ttc on
        // AOSP emulators) on a background thread so nativeCreate never blocks
        // the Android UI thread or triggers an ANR on cold start.
        let _ = std::thread::Builder::new()
            .name("feather-fonts".to_string())
            .spawn(|| {
                // Load lightweight scripts first so they become available
                // almost immediately while the larger CJK font parses.
                for path in [
                    "/system/fonts/NotoNaskhArabic-Regular.ttf",
                    "/system/fonts/NotoSansDevanagari-Regular.otf",
                    "/system/fonts/NotoSansThai-Regular.ttf",
                    "/system/fonts/NotoSansHebrew-Regular.ttf",
                ] {
                    if let Ok(bytes) = std::fs::read(path) {
                        let _ = feather_webview::register_fallback_font(&bytes);
                    }
                }
                let _ = [
                    "/system/fonts/DroidSansChinese.ttf",
                    "/system/fonts/NotoSansCJK-Regular.ttc",
                ]
                .iter()
                .any(|path| {
                    std::fs::read(path)
                        .map(|bytes| feather_webview::register_fallback_font(&bytes))
                        .unwrap_or(false)
                });
            });
    });
}

#[cfg(not(target_os = "android"))]
fn install_system_fallback_fonts() {}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_feather_host_MainActivity_nativeCreate(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    width: jint,
    height: jint,
) -> jlong {
    install_panic_log_hook();
    install_system_fallback_fonts();
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
        let size = (
            u32::try_from(width).unwrap_or(360),
            u32::try_from(height).unwrap_or(640),
        );
        let console_log: Arc<Mutex<VecDeque<String>>> = Arc::new(Mutex::new(VecDeque::new()));
        let event_log = Arc::clone(&console_log);
        let mut builder = WebViewBuilder::new();
        builder.size = size;
        builder.on_event = Some(Box::new(move |event| match event {
            WebViewEvent::Console { level, text } => {
                push_host_log(&event_log, format!("[{level:?}] {text}"));
            }
            WebViewEvent::Error { kind, message } => {
                push_host_log(&event_log, format!("[ERR:{kind:?}] {message}"));
            }
            _ => {}
        }));
        match builder.build() {
            Ok(mut webview) => {
                // Mobile-first (ADR-006): phones lay out at CSS pixel
                // widths (~393 CSS px phone reference), NOT raw device
                // pixels. At 720 raw px, GitHub's `@media (width>=1012px)`
                // desktop blocks never apply yet mobile blocks keyed to
                // <=1011px also misfire against a 720px "viewport" that
                // represents a 393pt phone — capping CSS width to 393
                // makes MQ4 range media match the device the user holds.
                // Raster stays full-surface (host bitmap scale handles
                // density); only CSS layout/media width is capped.
                webview.set_viewport(393, 1.0);
                let state = HostState {
                    webview: Some(webview),
                    console_log,
                };
                Box::into_raw(Box::new(state)) as jlong
            }
            Err(_) => 0,
        }
    }));
    result.unwrap_or(0)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_feather_host_MainActivity_nativeLoadHtml(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle: jlong,
    html: jstring,
) -> jint {
    let Some(html) = jstring_to_string(&mut env, html) else {
        return -1;
    };
    guard(handle as *mut HostState, |state| {
        let Some(webview) = state.webview.as_mut() else {
            return -1;
        };
        match webview.load_html(&html, None) {
            Ok(()) => 0,
            Err(_) => -3,
        }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_feather_host_MainActivity_nativeLoadUrl(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle: jlong,
    url: jstring,
) -> jint {
    let Some(url) = jstring_to_string(&mut env, url) else {
        return -1;
    };
    // FR-F3 shell policy seam: the consumer shell blocks dangerous
    // schemes (javascript:/vbscript:) before they reach the engine;
    // defense in depth also screens here so no JNI caller can bypass
    // the address-bar rule.
    let trimmed = url.trim();
    if trimmed.is_empty()
        || trimmed
            .get(..11)
            .is_some_and(|p| p.eq_ignore_ascii_case("javascript:"))
        || trimmed
            .get(..9)
            .is_some_and(|p| p.eq_ignore_ascii_case("vbscript:"))
    {
        return -6;
    }
    guard(handle as *mut HostState, |state| {
        let Some(webview) = state.webview.as_mut() else {
            return -1;
        };
        state
            .console_log
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        // Map engine errors to distinct JNI codes so the Kotlin shell
        // can show a specific notice instead of a generic failure:
        // -6 blocked scheme (above), -7 network, -8 invalid URL,
        // -3 other (parse/io/closed/js).
        match webview.load_url(trimmed) {
            Ok(_) => 0,
            Err(feather_webview::Error::Net(_)) => -7,
            Err(feather_webview::Error::InvalidUrl(_)) => -8,
            Err(_) => -3,
        }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_feather_host_MainActivity_nativeGoBack(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle: jlong,
) -> jint {
    guard(handle as *mut HostState, |state| {
        let Some(webview) = state.webview.as_mut() else {
            return -1;
        };
        webview.go_back();
        0
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_feather_host_MainActivity_nativeCanGoBack(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle: jlong,
) -> jint {
    guard(handle as *mut HostState, |state| {
        let Some(webview) = state.webview.as_ref() else {
            return -1;
        };
        if webview.can_go_back() {
            1
        } else {
            0
        }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_feather_host_MainActivity_nativeCurrentUrl(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle: jlong,
) -> jstring {
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
        if handle == 0 {
            return std::ptr::null_mut();
        }
        // SAFETY: pointer originates from native_create's Box::into_raw;
        // the host pairs create/destroy 1:1 and nulls its handle after.
        let state = unsafe { &*(handle as *const HostState) };
        let Some(webview) = state.webview.as_ref() else {
            return std::ptr::null_mut();
        };
        let url = webview.current_url().unwrap_or("");
        match env.new_string(url) {
            Ok(s) => s.into_raw(),
            Err(_) => std::ptr::null_mut(),
        }
    }));
    result.unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_feather_host_MainActivity_nativeTitle(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle: jlong,
) -> jstring {
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
        if handle == 0 {
            return std::ptr::null_mut();
        }
        // SAFETY: pointer originates from native_create's Box::into_raw;
        // the host pairs create/destroy 1:1 and nulls its handle after.
        let state = unsafe { &*(handle as *const HostState) };
        let Some(webview) = state.webview.as_ref() else {
            return std::ptr::null_mut();
        };
        let title = webview.title().unwrap_or("");
        match env.new_string(title) {
            Ok(s) => s.into_raw(),
            Err(_) => std::ptr::null_mut(),
        }
    }));
    result.unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_feather_host_MainActivity_nativeLastError(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle: jlong,
) -> jstring {
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
        if handle == 0 {
            return std::ptr::null_mut();
        }
        // SAFETY: pointer originates from native_create's Box::into_raw;
        // the host pairs create/destroy 1:1 and nulls its handle after.
        let state = unsafe { &*(handle as *const HostState) };
        let Some(webview) = state.webview.as_ref() else {
            return std::ptr::null_mut();
        };
        let Some(err) = webview.last_error() else {
            return std::ptr::null_mut();
        };
        match env.new_string(err) {
            Ok(s) => s.into_raw(),
            Err(_) => std::ptr::null_mut(),
        }
    }));
    result.unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_feather_host_MainActivity_nativeRender(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle: jlong,
) -> jbyteArray {
    // P0 host seam: RGBA bytes are delivered by nativeRenderInto into a
    // host-provided buffer; this entry returns an empty array sentinel
    // for the legacy copy path. Kept for API stability with the Kotlin
    // host (M1 atom 1).
    let _ = handle;
    std::ptr::null_mut()
}

#[unsafe(no_mangle)]
/// Run one JS event-loop turn (timers/rAF/microtasks) and adopt
/// mutations. Called by the host after load and on a light periodic
/// cadence while a page is shown, so deferred hydration (React
/// commits scheduled via setTimeout/rAF) lands without a reload.
/// Returns tasks run (>=0) or a negative error code.
pub extern "system" fn Java_org_feather_host_MainActivity_nativePumpTurn(
    mut _env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle: jlong,
) -> jint {
    guard(handle as *mut HostState, |state| {
        let Some(webview) = state.webview.as_mut() else {
            return -1;
        };
        // No paused gate: screen-off/paused activities on virtual
        // displays (scrcpy --new-display with physical screen off)
        // still host-drive turns; pausing is host CPU policy, not an
        // engine correctness gate. run_event_loop_turn is bounded.
        webview.run_event_loop_turn() as jint
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_feather_host_MainActivity_nativeDebugDump(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle: jlong,
    needle: JString<'_>,
) -> jstring {
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
        if handle == 0 {
            return String::new();
        }
        let needle_str: String = env
            .get_string(&needle)
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        // SAFETY: pointer originates from native_create's Box::into_raw.
        let state = unsafe { &mut *(handle as *mut HostState) };
        let Some(webview) = state.webview.as_mut() else {
            return String::new();
        };
        if let Some(script) = needle_str.strip_prefix("eval:") {
            return match webview.eval(script) {
                Ok(v) => format!("{v:?}"),
                Err(e) => format!("EVALERR {e:?}"),
            };
        }
        if needle_str == "console" {
            let guard = state.console_log.lock().unwrap_or_else(|e| e.into_inner());
            let mut out = String::new();
            for line in guard.iter() {
                out.push_str(line);
                out.push('\n');
            }
            return out;
        }
        webview.debug_dump_matching(&needle_str)
    }));
    let text = result.unwrap_or_default();
    env.new_string(text)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_feather_host_MainActivity_nativeRenderInto(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle: jlong,
    out: JByteArray<'_>,
) -> jint {
    guard(handle as *mut HostState, |state| {
        let Some(webview) = state.webview.as_ref() else {
            return -1;
        };
        // Paused renders still paint the current document (screen-off
        // virtual-display verification + backgrounded hosts): the
        // engine paused flag is advisory CPU policy for the HOST,
        // never a blank-frame gate. See WebView::set_paused.
        let (_w, _h, rgba) = webview.render_offscreen();
        // Copy into the host buffer; truncation is reported, not UB.
        let cur = env.get_array_length(&out).unwrap_or(0);
        let len = cur.min(rgba.len() as i32);
        if len <= 0 {
            return -5;
        }
        // JNI byte arrays are signed in Rust (i8); transmute is avoided —
        // reinterpret the byte slice via chunk copy.
        let signed: Vec<i8> = rgba[..len as usize].iter().map(|b| *b as i8).collect();
        let _ = env.set_byte_array_region(&out, 0, &signed);
        0
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_feather_host_MainActivity_nativeFocusedInput(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle: jlong,
) -> jstring {
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
        if handle == 0 {
            return std::ptr::null_mut();
        }
        // SAFETY: pointer originates from native_create's Box::into_raw.
        let state = unsafe { &*(handle as *const HostState) };
        let Some(webview) = state.webview.as_ref() else {
            return std::ptr::null_mut();
        };
        let Some((label, value, is_pw)) = webview.focused_input_info() else {
            return std::ptr::null_mut();
        };
        let payload = format!("{}\n{}\n{}", if is_pw { "1" } else { "0" }, label, value);
        match env.new_string(payload) {
            Ok(s) => s.into_raw(),
            Err(_) => std::ptr::null_mut(),
        }
    }));
    result.unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_feather_host_MainActivity_nativeSetFocusedInput(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle: jlong,
    value: jstring,
) -> jint {
    let Some(value) = jstring_to_string(&mut env, value) else {
        return -1;
    };
    guard(handle as *mut HostState, |state| {
        let Some(webview) = state.webview.as_mut() else {
            return -1;
        };
        if webview.set_focused_input_value(&value) {
            0
        } else {
            -3
        }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_feather_host_MainActivity_nativeTapAt(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle: jlong,
    x: jfloat,
    y: jfloat,
) -> jstring {
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
        if handle == 0 {
            return std::ptr::null_mut();
        }
        // SAFETY: pointer originates from native_create's Box::into_raw.
        let state = unsafe { &mut *(handle as *mut HostState) };
        let Some(webview) = state.webview.as_mut() else {
            return std::ptr::null_mut();
        };
        let Some(url) = webview.tap_at(x, y) else {
            return std::ptr::null_mut();
        };
        match env.new_string(url) {
            Ok(s) => s.into_raw(),
            Err(_) => std::ptr::null_mut(),
        }
    }));
    result.unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_feather_host_MainActivity_nativeLinkAt(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle: jlong,
    x: jfloat,
    y: jfloat,
) -> jstring {
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
        if handle == 0 {
            return std::ptr::null_mut();
        }
        // SAFETY: pointer originates from native_create's Box::into_raw.
        // &mut: link_at may populate its retained-layout cache on a
        // cold tap (single-threaded JNI host, same discipline as guard).
        let state = unsafe { &mut *(handle as *mut HostState) };
        let Some(webview) = state.webview.as_mut() else {
            return std::ptr::null_mut();
        };
        match webview.link_at(x, y) {
            Some(url) => match env.new_string(url) {
                Ok(s) => s.into_raw(),
                Err(_) => std::ptr::null_mut(),
            },
            None => std::ptr::null_mut(),
        }
    }));
    result.unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_feather_host_MainActivity_nativeSetTextScale(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle: jlong,
    scale: jfloat,
) -> jint {
    guard(handle as *mut HostState, |state| {
        let Some(webview) = state.webview.as_mut() else {
            return -1;
        };
        webview.set_text_scale(scale);
        0
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_feather_host_MainActivity_nativeSetZoom(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle: jlong,
    scale: jfloat,
) -> jint {
    guard(handle as *mut HostState, |state| {
        let Some(webview) = state.webview.as_mut() else {
            return -1;
        };
        webview.set_zoom(scale);
        0
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_feather_host_MainActivity_nativePresentScale(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle: jlong,
) -> jfloat {
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
        if handle == 0 {
            return 1.0;
        }
        // SAFETY: pointer originates from native_create's Box::into_raw.
        let state = unsafe { &*(handle as *const HostState) };
        let Some(webview) = state.webview.as_ref() else {
            return 1.0;
        };
        webview.present_scale_pub()
    }));
    result.unwrap_or(1.0)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_feather_host_MainActivity_nativeGetZoom(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle: jlong,
) -> jfloat {
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
        if handle == 0 {
            return 1.0;
        }
        // SAFETY: pointer originates from native_create's Box::into_raw.
        let state = unsafe { &*(handle as *const HostState) };
        let Some(webview) = state.webview.as_ref() else {
            return 1.0;
        };
        webview.zoom()
    }));
    result.unwrap_or(1.0)
}

fn find_count_string(results: &feather_webview::FindResults) -> String {
    // Shell contract: "current,total" with 1-based current; "0,0"
    // when there are no matches (or no live selection).
    match results.current {
        Some(index) => format!("{},{}", index + 1, results.matches.len()),
        None => "0,0".to_owned(),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_feather_host_MainActivity_nativeFind(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle: jlong,
    query: jstring,
) -> jstring {
    let Some(query) = jstring_to_string(&mut env, query) else {
        return std::ptr::null_mut();
    };
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
        if handle == 0 {
            return std::ptr::null_mut();
        }
        // SAFETY: pointer originates from native_create's Box::into_raw.
        let state = unsafe { &mut *(handle as *mut HostState) };
        let Some(webview) = state.webview.as_mut() else {
            return std::ptr::null_mut();
        };
        let text = find_count_string(&webview.find(&query));
        match env.new_string(text) {
            Ok(s) => s.into_raw(),
            Err(_) => std::ptr::null_mut(),
        }
    }));
    result.unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_feather_host_MainActivity_nativeFindStep(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle: jlong,
    backward: jint,
) -> jstring {
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
        if handle == 0 {
            return std::ptr::null_mut();
        }
        // SAFETY: pointer originates from native_create's Box::into_raw.
        let state = unsafe { &mut *(handle as *mut HostState) };
        let Some(webview) = state.webview.as_mut() else {
            return std::ptr::null_mut();
        };
        let text = find_count_string(&webview.find_step(backward != 0));
        match env.new_string(text) {
            Ok(s) => s.into_raw(),
            Err(_) => std::ptr::null_mut(),
        }
    }));
    result.unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_feather_host_MainActivity_nativeClearFind(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle: jlong,
) -> jint {
    guard(handle as *mut HostState, |state| {
        let Some(webview) = state.webview.as_mut() else {
            return -1;
        };
        webview.clear_find();
        0
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_feather_host_MainActivity_nativeSetColorScheme(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle: jlong,
    value: jstring,
) -> jint {
    let Some(value) = jstring_to_string(&mut env, value) else {
        return -1;
    };
    guard(handle as *mut HostState, |state| {
        let Some(webview) = state.webview.as_mut() else {
            return -1;
        };
        let scheme = ColorScheme::from_host_value(&value);
        webview.set_color_scheme(scheme);
        0
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_feather_host_MainActivity_nativeReload(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle: jlong,
) -> jint {
    guard(handle as *mut HostState, |state| {
        let Some(webview) = state.webview.as_mut() else {
            return -1;
        };
        webview.reload();
        0
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_feather_host_MainActivity_nativeScrollOffset(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle: jlong,
) -> jfloat {
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
        if handle == 0 {
            return 0.0;
        }
        // SAFETY: pointer originates from native_create's Box::into_raw.
        let state = unsafe { &*(handle as *const HostState) };
        let Some(webview) = state.webview.as_ref() else {
            return 0.0;
        };
        webview.scroll_offset()
    }));
    result.unwrap_or(0.0)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_feather_host_MainActivity_nativeSetHttpsOnly(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle: jlong,
    on: jint,
) -> jint {
    guard(handle as *mut HostState, |state| {
        let Some(webview) = state.webview.as_mut() else {
            return -1;
        };
        webview.set_https_only(on != 0);
        0
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_feather_host_MainActivity_nativeGetHttpsOnly(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle: jlong,
) -> jint {
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
        if handle == 0 {
            return 0;
        }
        // SAFETY: pointer originates from native_create's Box::into_raw.
        let state = unsafe { &*(handle as *const HostState) };
        let Some(webview) = state.webview.as_ref() else {
            return 0;
        };
        i32::from(webview.https_only())
    }));
    result.unwrap_or(0)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_feather_host_MainActivity_nativeSetThirdPartyCookies(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle: jlong,
    allow: jint,
) -> jint {
    guard(handle as *mut HostState, |state| {
        let Some(webview) = state.webview.as_mut() else {
            return -1;
        };
        let policy = if allow != 0 {
            feather_webview::ThirdPartyCookiePolicy::Allow
        } else {
            feather_webview::ThirdPartyCookiePolicy::Block
        };
        webview.set_third_party_cookies(policy);
        0
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_feather_host_MainActivity_nativeFindScroll(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle: jlong,
) -> jint {
    guard(handle as *mut HostState, |state| {
        let Some(webview) = state.webview.as_mut() else {
            return -1;
        };
        if webview.find_scroll_to_current() {
            0
        } else {
            -1
        }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_feather_host_MainActivity_nativeSetDownloadsEnabled(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle: jlong,
    on: jint,
) -> jint {
    guard(handle as *mut HostState, |state| {
        let Some(webview) = state.webview.as_mut() else {
            return -1;
        };
        webview.set_downloads_enabled(on != 0);
        0
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_feather_host_MainActivity_nativeDownloads(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle: jlong,
) -> jstring {
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
        if handle == 0 {
            return std::ptr::null_mut();
        }
        // SAFETY: pointer originates from native_create's Box::into_raw.
        let state = unsafe { &*(handle as *const HostState) };
        let Some(webview) = state.webview.as_ref() else {
            return std::ptr::null_mut();
        };
        // Line format: suggested_name|status|size-or--1|warn(0/1)|url
        let mut out = String::new();
        for d in webview.downloads() {
            let size = d
                .size_bytes
                .map_or_else(|| "-1".to_owned(), |s| s.to_string());
            out.push_str(&format!(
                "{}|{}|{}|{}|{}\n",
                d.suggested_name,
                d.status,
                size,
                i32::from(d.executable_warning),
                d.url
            ));
        }
        match env.new_string(out) {
            Ok(s) => s.into_raw(),
            Err(_) => std::ptr::null_mut(),
        }
    }));
    result.unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_feather_host_MainActivity_nativeFindRects(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle: jlong,
) -> jstring {
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
        if handle == 0 {
            return std::ptr::null_mut();
        }
        // SAFETY: pointer originates from native_create's Box::into_raw.
        let state = unsafe { &mut *(handle as *mut HostState) };
        let Some(webview) = state.webview.as_mut() else {
            return std::ptr::null_mut();
        };
        // Line format: x,y,w,h,current(0/1); page coords, one per line.
        let mut out = String::new();
        for (x, y, w, h, cur) in webview.find_highlight_rects() {
            out.push_str(&format!("{x},{y},{w},{h},{}\n", i32::from(cur)));
        }
        match env.new_string(out) {
            Ok(s) => s.into_raw(),
            Err(_) => std::ptr::null_mut(),
        }
    }));
    result.unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_feather_host_MainActivity_nativeFetchBytes(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle: jlong,
    url: jstring,
) -> jbyteArray {
    let Some(url) = jstring_to_string(&mut env, url) else {
        return std::ptr::null_mut();
    };
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
        if handle == 0 {
            return std::ptr::null_mut();
        }
        // SAFETY: pointer originates from native_create's Box::into_raw;
        // &mut because download_bytes may touch loader state.
        let state = unsafe { &mut *(handle as *mut HostState) };
        let Some(webview) = state.webview.as_mut() else {
            return std::ptr::null_mut();
        };
        // Bytes ride the engine loader (cookies/TLS/https-only
        // exactly like page loads). Cap at 32 MiB; larger bodies
        // return null (host streams via DownloadManager instead).
        let bytes = match webview.download_bytes(&url) {
            Ok(b) if b.len() <= 32 * 1024 * 1024 => b,
            _ => return std::ptr::null_mut(),
        };
        let signed: Vec<i8> = bytes.iter().map(|b| *b as i8).collect();
        match env.new_byte_array(signed.len() as i32) {
            Ok(arr) => {
                let _ = env.set_byte_array_region(&arr, 0, &signed);
                arr.into_raw()
            }
            Err(_) => std::ptr::null_mut(),
        }
    }));
    result.unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_feather_host_MainActivity_nativeSetSize(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle: jlong,
    width: jint,
    height: jint,
) -> jint {
    guard(handle as *mut HostState, |state| {
        let Some(webview) = state.webview.as_mut() else {
            return -1;
        };
        let w = u32::try_from(width).unwrap_or(0);
        let h = u32::try_from(height).unwrap_or(0);
        webview.set_size(w, h);
        0
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_feather_host_MainActivity_nativeSetContrast(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle: jlong,
    value: jstring,
) -> jint {
    let Some(value) = jstring_to_string(&mut env, value) else {
        return -1;
    };
    guard(handle as *mut HostState, |state| {
        let Some(webview) = state.webview.as_mut() else {
            return -1;
        };
        let pref = feather_webview::ContrastPreference::from_host_value(&value);
        webview.set_contrast_preference(pref);
        0
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_feather_host_MainActivity_nativeSetPaused(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle: jlong,
    paused: jint,
) -> jint {
    guard(handle as *mut HostState, |state| {
        let Some(webview) = state.webview.as_mut() else {
            return -1;
        };
        webview.set_paused(paused != 0);
        0
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_feather_host_MainActivity_nativeTouchScroll(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle: jlong,
    dy: jint,
) -> jint {
    guard(handle as *mut HostState, |state| {
        let Some(webview) = state.webview.as_mut() else {
            return -1;
        };
        let scale = webview.present_scale_pub();
        let css_dy = if scale > 0.0 && scale.is_finite() {
            dy as f32 / scale
        } else {
            dy as f32
        };
        let new_offset = webview.touch_scroll(css_dy);
        new_offset as i32
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_feather_host_MainActivity_nativeImeCommit(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle: jlong,
    text: jstring,
) -> jint {
    let Some(text) = jstring_to_string(&mut env, text) else {
        return -1;
    };
    guard(handle as *mut HostState, |state| {
        let Some(webview) = state.webview.as_mut() else {
            return -1;
        };
        webview.ime_set_composition(&text);
        let _ = webview.ime_commit();
        0
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_feather_host_MainActivity_nativeDestroy(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    handle: jlong,
) -> jint {
    if handle == 0 {
        return 0; // double-destroy: no-op
    }
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: paired with nativeCreate's Box::into_raw; called once
        // (host nulls handle afterwards; second call sees 0 above).
        let state = unsafe { Box::from_raw(handle as *mut HostState) };
        drop(state);
        0
    }));
    result.unwrap_or(-2)
}
