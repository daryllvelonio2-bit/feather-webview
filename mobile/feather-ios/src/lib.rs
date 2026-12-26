//! `feather-ios` — C-ABI host seam for the Feather engine (P5/M3, ADR-006).
//!
//! Mirrors the Android JNI seam (`feather-android`) for Apple targets:
//! the Swift host owns the window, gestures, and lifecycle; this crate
//! owns one engine instance behind an opaque handle. Every entry point
//! is panic-safe (`catch_unwind`) and null-checked — a bad handle,
//! null string, or engine panic yields a sentinel return, never UB.
//!
//! Surface model (M3 early leg): the host renders offscreen RGBA via
//! `feather_render_into` into a caller buffer, exactly like
//! `nativeRenderInto` on Android. Ownership: strings returned via
//! `char*` are owned by the engine and freed with `feather_free_string`;
//! handles are freed with `feather_destroy` exactly once.

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::panic::AssertUnwindSafe;

use feather_webview::{WebView, WebViewBuilder};

/// Opaque engine handle (mirrors JNI `HostState` on Android).
struct HostState {
    webview: Option<WebView>,
}

fn guard<F: FnOnce(&mut HostState) -> i32>(state: *mut HostState, f: F) -> i32 {
    if state.is_null() {
        return -1;
    }
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: pointer originates from feather_create's Box::into_raw;
        // the host pairs create/destroy 1:1.
        let state = unsafe { &mut *state };
        f(state)
    }));
    result.unwrap_or(-2)
}

fn cstr_to_string(value: *const c_char) -> Option<String> {
    if value.is_null() {
        return None;
    }
    // SAFETY: host passes a NUL-terminated C string valid for the call.
    let s = unsafe { CStr::from_ptr(value) };
    Some(s.to_string_lossy().into_owned())
}

fn string_to_cptr(text: String) -> *mut c_char {
    CString::new(text).map_or(std::ptr::null_mut(), |c| c.into_raw())
}

/// Create a webview at (`width`, `height`) device pixels.
/// Returns an opaque handle, or null on failure/panic.
#[unsafe(no_mangle)]
pub extern "C" fn feather_create(width: u32, height: u32) -> *mut c_void {
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
        let mut builder = WebViewBuilder::new();
        builder.size = (width.max(1), height.max(1));
        match builder.build() {
            Ok(mut webview) => {
                // No CSS-width cap: host renders at real surface width
                // (same rule as feather-android after #114).
                webview.set_viewport(0, 1.0);
                let state = HostState {
                    webview: Some(webview),
                };
                Box::into_raw(Box::new(state)) as *mut c_void
            }
            Err(_) => std::ptr::null_mut(),
        }
    }));
    result.unwrap_or(std::ptr::null_mut())
}

/// Destroy a handle exactly once. Null is a no-op (double-destroy safe
/// only when the host nulls its handle, like Android).
#[unsafe(no_mangle)]
pub extern "C" fn feather_destroy(handle: *mut c_void) -> c_int {
    if handle.is_null() {
        return 0;
    }
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: paired with feather_create's Box::into_raw.
        let state = unsafe { Box::from_raw(handle as *mut HostState) };
        drop(state);
        0
    }));
    result.unwrap_or(-2)
}

/// Free a `char*` returned by any `feather_*` getter. Null is a no-op.
#[unsafe(no_mangle)]
pub extern "C" fn feather_free_string(ptr: *mut c_char) {
    if ptr.is_null() {
        return;
    }
    let _ = std::panic::catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: ptr came from CString::into_raw in this crate.
        unsafe {
            let _ = CString::from_raw(ptr);
        }
    }));
}

/// Load an http(s)/file/about URL. Returns 0 ok, -6 blocked scheme,
/// -7 network, -8 invalid URL, -3 other, -1 bad handle/null, -2 panic.
#[unsafe(no_mangle)]
pub extern "C" fn feather_load_url(handle: *mut c_void, url: *const c_char) -> c_int {
    let Some(url) = cstr_to_string(url) else {
        return -1;
    };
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
        match webview.load_url(trimmed) {
            Ok(_) => 0,
            Err(feather_webview::Error::Net(_)) => -7,
            Err(feather_webview::Error::InvalidUrl(_)) => -8,
            Err(_) => -3,
        }
    })
}

/// Load inline HTML. Returns 0 ok, -3 load error, -1 bad handle/null.
#[unsafe(no_mangle)]
pub extern "C" fn feather_load_html(handle: *mut c_void, html: *const c_char) -> c_int {
    let Some(html) = cstr_to_string(html) else {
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

/// Render RGBA into the caller buffer (`out_len` bytes; truncation is
/// reported as -5, never UB). Returns 0 ok.
#[unsafe(no_mangle)]
pub extern "C" fn feather_render_into(handle: *mut c_void, out: *mut u8, out_len: usize) -> c_int {
    guard(handle as *mut HostState, |state| {
        let Some(webview) = state.webview.as_ref() else {
            return -1;
        };
        if webview.is_paused() {
            return -4;
        }
        if out.is_null() || out_len == 0 {
            return -5;
        }
        let (_w, _h, rgba) = webview.render_offscreen();
        let n = out_len.min(rgba.len());
        if n == 0 {
            return -5;
        }
        // SAFETY: host buffer is `out_len` bytes writable for the call.
        unsafe {
            std::ptr::copy_nonoverlapping(rgba.as_ptr(), out, n);
        }
        0
    })
}

/// Current URL (owned `char*`, free with `feather_free_string`).
#[unsafe(no_mangle)]
pub extern "C" fn feather_current_url(handle: *mut c_void) -> *mut c_char {
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
        if handle.is_null() {
            return std::ptr::null_mut();
        }
        // SAFETY: pointer originates from feather_create.
        let state = unsafe { &*(handle as *const HostState) };
        let Some(webview) = state.webview.as_ref() else {
            return std::ptr::null_mut();
        };
        string_to_cptr(webview.current_url().unwrap_or("").to_owned())
    }));
    result.unwrap_or(std::ptr::null_mut())
}

/// Current title (owned `char*`, free with `feather_free_string`).
#[unsafe(no_mangle)]
pub extern "C" fn feather_title(handle: *mut c_void) -> *mut c_char {
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
        if handle.is_null() {
            return std::ptr::null_mut();
        }
        // SAFETY: pointer originates from feather_create.
        let state = unsafe { &*(handle as *const HostState) };
        let Some(webview) = state.webview.as_ref() else {
            return std::ptr::null_mut();
        };
        string_to_cptr(webview.title().unwrap_or("").to_owned())
    }));
    result.unwrap_or(std::ptr::null_mut())
}

/// Last load/navigation error message (owned `char*`, free with `feather_free_string`).
#[unsafe(no_mangle)]
pub extern "C" fn feather_last_error(handle: *mut c_void) -> *mut c_char {
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
        if handle.is_null() {
            return std::ptr::null_mut();
        }
        // SAFETY: pointer originates from feather_create.
        let state = unsafe { &*(handle as *const HostState) };
        let Some(webview) = state.webview.as_ref() else {
            return std::ptr::null_mut();
        };
        let Some(err) = webview.last_error() else {
            return std::ptr::null_mut();
        };
        string_to_cptr(err.to_owned())
    }));
    result.unwrap_or(std::ptr::null_mut())
}

/// Touch-scroll by `dy` CSS px; returns the new offset (i32-cast), or
/// -1/-2 on bad handle/panic (mirrors JNI nativeTouchScroll).
#[unsafe(no_mangle)]
pub extern "C" fn feather_touch_scroll(handle: *mut c_void, dy: f32) -> c_int {
    guard(handle as *mut HostState, |state| {
        let Some(webview) = state.webview.as_mut() else {
            return -1;
        };
        webview.touch_scroll(dy) as c_int
    })
}

/// Resize the surface (rotation/resize). Zero dims ignored.
#[unsafe(no_mangle)]
pub extern "C" fn feather_set_size(handle: *mut c_void, width: u32, height: u32) -> c_int {
    guard(handle as *mut HostState, |state| {
        let Some(webview) = state.webview.as_mut() else {
            return -1;
        };
        webview.set_size(width, height);
        0
    })
}

/// Set G3 contrast preference from host value ("more"/"custom"/"no-preference").
#[unsafe(no_mangle)]
pub extern "C" fn feather_set_contrast(handle: *mut c_void, value: *const c_char) -> c_int {
    let Some(value) = cstr_to_string(value) else {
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

/// Set zoom scale (hosts clamp display-side; engine clamps 0.25-5.0).
#[unsafe(no_mangle)]
pub extern "C" fn feather_set_zoom(handle: *mut c_void, scale: f32) -> c_int {
    guard(handle as *mut HostState, |state| {
        let Some(webview) = state.webview.as_mut() else {
            return -1;
        };
        webview.set_zoom(scale);
        0
    })
}

/// Hit-test a surface point for a link target (owned `char*`).
#[unsafe(no_mangle)]
pub extern "C" fn feather_link_at(handle: *mut c_void, x: f32, y: f32) -> *mut c_char {
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
        if handle.is_null() {
            return std::ptr::null_mut();
        }
        // SAFETY: &mut — link_at may populate its retained-layout cache.
        let state = unsafe { &mut *(handle as *mut HostState) };
        let Some(webview) = state.webview.as_mut() else {
            return std::ptr::null_mut();
        };
        match webview.link_at(x, y) {
            Some(url) => string_to_cptr(url),
            None => std::ptr::null_mut(),
        }
    }));
    result.unwrap_or(std::ptr::null_mut())
}

/// Run find-in-page. Returns owned `"current,total"` (1-based current,
/// `"0,0"` empty) — same contract as Android `nativeFind`.
#[unsafe(no_mangle)]
pub extern "C" fn feather_find(handle: *mut c_void, query: *const c_char) -> *mut c_char {
    let Some(query) = cstr_to_string(query) else {
        return std::ptr::null_mut();
    };
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
        if handle.is_null() {
            return std::ptr::null_mut();
        }
        // SAFETY: pointer originates from feather_create.
        let state = unsafe { &mut *(handle as *mut HostState) };
        let Some(webview) = state.webview.as_mut() else {
            return std::ptr::null_mut();
        };
        let results = webview.find(&query);
        let text = match results.current {
            Some(index) => format!("{},{}", index + 1, results.matches.len()),
            None => "0,0".to_owned(),
        };
        string_to_cptr(text)
    }));
    result.unwrap_or(std::ptr::null_mut())
}

/// Current zoom scale (1.0 on bad handle/panic).
#[unsafe(no_mangle)]
pub extern "C" fn feather_get_zoom(handle: *mut c_void) -> f32 {
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
        if handle.is_null() {
            return 1.0;
        }
        // SAFETY: pointer originates from feather_create.
        let state = unsafe { &*(handle as *const HostState) };
        let Some(webview) = state.webview.as_ref() else {
            return 1.0;
        };
        webview.zoom()
    }));
    result.unwrap_or(1.0)
}

/// Step find selection. `backward != 0` = previous. Same `"current,total"` contract.
#[unsafe(no_mangle)]
pub extern "C" fn feather_find_step(handle: *mut c_void, backward: c_int) -> *mut c_char {
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
        if handle.is_null() {
            return std::ptr::null_mut();
        }
        // SAFETY: pointer originates from feather_create.
        let state = unsafe { &mut *(handle as *mut HostState) };
        let Some(webview) = state.webview.as_mut() else {
            return std::ptr::null_mut();
        };
        let results = webview.find_step(backward != 0);
        let text = match results.current {
            Some(index) => format!("{},{}", index + 1, results.matches.len()),
            None => "0,0".to_owned(),
        };
        string_to_cptr(text)
    }));
    result.unwrap_or(std::ptr::null_mut())
}

/// Clear the find selection (navigate/close).
#[unsafe(no_mangle)]
pub extern "C" fn feather_clear_find(handle: *mut c_void) -> c_int {
    guard(handle as *mut HostState, |state| {
        let Some(webview) = state.webview.as_mut() else {
            return -1;
        };
        webview.clear_find();
        0
    })
}

/// Scroll the current find match into view. 0 = scrolled, -1 = none/bad handle.
#[unsafe(no_mangle)]
pub extern "C" fn feather_find_scroll(handle: *mut c_void) -> c_int {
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

/// Find-highlight rects, one `x,y,w,h,current` per line (page coords).
#[unsafe(no_mangle)]
pub extern "C" fn feather_find_rects(handle: *mut c_void) -> *mut c_char {
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
        if handle.is_null() {
            return std::ptr::null_mut();
        }
        // SAFETY: pointer originates from feather_create.
        let state = unsafe { &mut *(handle as *mut HostState) };
        let Some(webview) = state.webview.as_mut() else {
            return std::ptr::null_mut();
        };
        let mut out = String::new();
        for (x, y, w, h, cur) in webview.find_highlight_rects() {
            out.push_str(&format!("{x},{y},{w},{h},{}\n", i32::from(cur)));
        }
        string_to_cptr(out)
    }));
    result.unwrap_or(std::ptr::null_mut())
}

/// Set G3 text-scaling factor (engine clamps 1.0-2.0).
#[unsafe(no_mangle)]
pub extern "C" fn feather_set_text_scale(handle: *mut c_void, scale: f32) -> c_int {
    guard(handle as *mut HostState, |state| {
        let Some(webview) = state.webview.as_mut() else {
            return -1;
        };
        webview.set_text_scale(scale);
        0
    })
}

/// Set A13 color scheme from host value ("dark"/"light", case-insensitive).
#[unsafe(no_mangle)]
pub extern "C" fn feather_set_color_scheme(handle: *mut c_void, value: *const c_char) -> c_int {
    let Some(value) = cstr_to_string(value) else {
        return -1;
    };
    guard(handle as *mut HostState, |state| {
        let Some(webview) = state.webview.as_mut() else {
            return -1;
        };
        let scheme = feather_webview::ColorScheme::from_host_value(&value);
        webview.set_color_scheme(scheme);
        0
    })
}

/// Reload the current page (re-loads current URL; same as Android shell path).
#[unsafe(no_mangle)]
pub extern "C" fn feather_reload(handle: *mut c_void) -> c_int {
    guard(handle as *mut HostState, |state| {
        let Some(webview) = state.webview.as_mut() else {
            return -1;
        };
        webview.reload();
        0
    })
}

/// Current scroll offset in CSS px (0.0 on bad handle/panic).
#[unsafe(no_mangle)]
pub extern "C" fn feather_scroll_offset(handle: *mut c_void) -> f32 {
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
        if handle.is_null() {
            return 0.0;
        }
        // SAFETY: pointer originates from feather_create.
        let state = unsafe { &*(handle as *const HostState) };
        let Some(webview) = state.webview.as_ref() else {
            return 0.0;
        };
        webview.scroll_offset()
    }));
    result.unwrap_or(0.0)
}

/// Set F4 HTTPS-only mode.
#[unsafe(no_mangle)]
pub extern "C" fn feather_set_https_only(handle: *mut c_void, on: c_int) -> c_int {
    guard(handle as *mut HostState, |state| {
        let Some(webview) = state.webview.as_mut() else {
            return -1;
        };
        webview.set_https_only(on != 0);
        0
    })
}

/// HTTPS-only state: 1 on, 0 off/bad handle.
#[unsafe(no_mangle)]
pub extern "C" fn feather_get_https_only(handle: *mut c_void) -> c_int {
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
        if handle.is_null() {
            return 0;
        }
        // SAFETY: pointer originates from feather_create.
        let state = unsafe { &*(handle as *const HostState) };
        let Some(webview) = state.webview.as_ref() else {
            return 0;
        };
        i32::from(webview.https_only())
    }));
    result.unwrap_or(0)
}

/// Set third-party cookie policy: 1 = allow, 0 = block (secure default).
#[unsafe(no_mangle)]
pub extern "C" fn feather_set_third_party_cookies(handle: *mut c_void, allow: c_int) -> c_int {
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

/// Enable/disable C5 attachment recording for later loads.
#[unsafe(no_mangle)]
pub extern "C" fn feather_set_downloads_enabled(handle: *mut c_void, on: c_int) -> c_int {
    guard(handle as *mut HostState, |state| {
        let Some(webview) = state.webview.as_mut() else {
            return -1;
        };
        webview.set_downloads_enabled(on != 0);
        0
    })
}

/// Downloads ledger, one `name|status|size-or--1|warn(0/1)|url` per line.
#[unsafe(no_mangle)]
pub extern "C" fn feather_downloads(handle: *mut c_void) -> *mut c_char {
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
        if handle.is_null() {
            return std::ptr::null_mut();
        }
        // SAFETY: pointer originates from feather_create.
        let state = unsafe { &*(handle as *const HostState) };
        let Some(webview) = state.webview.as_ref() else {
            return std::ptr::null_mut();
        };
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
        string_to_cptr(out)
    }));
    result.unwrap_or(std::ptr::null_mut())
}

/// Commit IME composition text into the focused page input buffer
/// (mirrors Android `nativeImeCommit`: set composition then commit).
#[unsafe(no_mangle)]
pub extern "C" fn feather_ime_commit(handle: *mut c_void, text: *const c_char) -> c_int {
    let Some(text) = cstr_to_string(text) else {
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

/// Fetch download bytes through the engine loader (cookies/TLS/https-only
/// honored). Writes up to `out_cap` bytes into `out`; returns byte count,
/// or -1 on bad handle/URL/transport. Larger bodies truncate — hosts
/// stream via URLSession when `feather_downloads` reports the URL.
#[unsafe(no_mangle)]
pub extern "C" fn feather_fetch_bytes(
    handle: *mut c_void,
    url: *const c_char,
    out: *mut u8,
    out_cap: usize,
) -> c_int {
    let Some(url) = cstr_to_string(url) else {
        return -1;
    };
    if out.is_null() || out_cap == 0 {
        return -1;
    }
    guard(handle as *mut HostState, |state| {
        let Some(webview) = state.webview.as_mut() else {
            return -1;
        };
        match webview.download_bytes(&url) {
            Ok(bytes) => {
                let n = out_cap.min(bytes.len());
                // SAFETY: host buffer is `out_cap` bytes writable for the call.
                unsafe {
                    std::ptr::copy_nonoverlapping(bytes.as_ptr(), out, n);
                }
                n as c_int
            }
            Err(_) => -1,
        }
    })
}

/// Pause/resume lifecycle (scenePhase-driven idle power).
#[unsafe(no_mangle)]
pub extern "C" fn feather_set_paused(handle: *mut c_void, paused: c_int) -> c_int {
    guard(handle as *mut HostState, |state| {
        let Some(webview) = state.webview.as_mut() else {
            return -1;
        };
        webview.set_paused(paused != 0);
        0
    })
}

/// Whether the webview is paused: 1 paused, 0 running/bad handle.
#[unsafe(no_mangle)]
pub extern "C" fn feather_is_paused(handle: *mut c_void) -> c_int {
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
        if handle.is_null() {
            return 0;
        }
        // SAFETY: pointer originates from feather_create.
        let state = unsafe { &*(handle as *const HostState) };
        let Some(webview) = state.webview.as_ref() else {
            return 0;
        };
        i32::from(webview.is_paused())
    }));
    result.unwrap_or(0)
}
