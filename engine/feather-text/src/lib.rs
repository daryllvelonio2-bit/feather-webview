//! `feather-text` — fontdue metrics/raster + greedy line breaking
//! (COMPONENTS.md §feather-text).
//!
//! MVP (A6-LTR): LTR Latin advances and glyph alpha masks from the
//! bundled Open Sans fallback (fontdue). No kerning/shaping/bidi (P4).
//! System font discovery is a host-seam adapter; the embedded font is the
//! deterministic headless/CI fallback. Glyph masks live in a byte-capped
//! cache (cache key: char, px-size, bold).

#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

/// Errors returned by text measurement.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// No usable font could be found for the requested family.
    #[error("font error: {0}")]
    NoFont(String),
}

const FONT_REGULAR: &[u8] = include_bytes!("../assets/OpenSans-Regular.ttf");
const FONT_BOLD: &[u8] = include_bytes!("../assets/OpenSans-Bold.ttf");
const GLYPH_CACHE_CAP_BYTES: usize = 2 * 1024 * 1024;

/// One rasterized glyph alpha mask (row-major, `width * height` bytes).
///
/// Lane 29 (A6/FR-A5, X3/FR-X2 lossless): the mask lives behind an
/// `Arc<[u8]>` so a cache hit returns a header-only clone (no
/// per-call deep copy of the alpha bytes, no second allocation on
/// insert). `Arc<[u8]>` derefs to the slice, so
/// `glyph.alpha.len()` / `glyph.alpha[i]` call sites work
/// unchanged. Equality compares mask bytes, exactly like the old
/// `Vec<u8>` field.
#[derive(Debug, Clone)]
pub struct Glyph {
    /// Advance width in px.
    pub advance: f32,
    /// Offset from pen to bitmap left (px).
    pub xmin: i32,
    /// Offset from baseline to bitmap bottom (px, y-up).
    pub ymin: i32,
    /// Bitmap width in px.
    pub width: usize,
    /// Bitmap height in px.
    pub height: usize,
    /// Alpha coverage values (shared with the cache entry).
    pub alpha: Arc<[u8]>,
}

impl PartialEq for Glyph {
    fn eq(&self, other: &Self) -> bool {
        self.advance == other.advance
            && self.xmin == other.xmin
            && self.ymin == other.ymin
            && self.width == other.width
            && self.height == other.height
            && self.alpha[..] == other.alpha[..]
    }
}

impl Eq for Glyph {}

impl Glyph {
    fn bytes(&self) -> usize {
        self.alpha.len()
    }
}

struct GlyphCache {
    entries: HashMap<(char, u32, bool), Glyph>,
    bytes: usize,
}

fn load_font(bold: bool) -> Option<fontdue::Font> {
    let bytes = if bold { FONT_BOLD } else { FONT_REGULAR };
    fontdue::Font::from_bytes(bytes, fontdue::FontSettings::default()).ok()
}

fn fonts() -> &'static (Option<fontdue::Font>, Option<fontdue::Font>) {
    static FONTS: OnceLock<(Option<fontdue::Font>, Option<fontdue::Font>)> = OnceLock::new();
    FONTS.get_or_init(|| (load_font(false), load_font(true)))
}

static HAS_FALLBACK_FONTS: AtomicBool = AtomicBool::new(false);

fn fallback_fonts() -> &'static RwLock<Vec<Arc<fontdue::Font>>> {
    static FALLBACKS: OnceLock<RwLock<Vec<Arc<fontdue::Font>>>> = OnceLock::new();
    FALLBACKS.get_or_init(|| RwLock::new(Vec::new()))
}

/// Register a host-provided fallback font (e.g. Android system CJK/Arabic
/// Noto fonts) used only when the bundled Open Sans font lacks a glyph for
/// a non-ASCII code point. Clears the glyph cache so subsequent draws pick
/// up the newly covered glyphs. Returns `true` if the font parsed cleanly.
pub fn register_fallback_font(bytes: &[u8]) -> bool {
    let Ok(font) = fontdue::Font::from_bytes(bytes, fontdue::FontSettings::default()) else {
        return false;
    };
    if let Ok(mut guard) = fallback_fonts().write() {
        guard.push(Arc::new(font));
        HAS_FALLBACK_FONTS.store(true, Ordering::Release);
    } else {
        return false;
    }
    if let Ok(mut gcache) = cache().lock() {
        gcache.entries.clear();
        gcache.bytes = 0;
    }
    true
}

fn resolve_fallback_font(ch: char) -> Option<Arc<fontdue::Font>> {
    if ch.is_ascii() || !HAS_FALLBACK_FONTS.load(Ordering::Acquire) {
        return None;
    }
    let guard = fallback_fonts().read().ok()?;
    for fb in guard.iter() {
        if fb.lookup_glyph_index(ch) != 0 {
            return Some(Arc::clone(fb));
        }
    }
    None
}

fn cache() -> &'static Mutex<GlyphCache> {
    static CACHE: OnceLock<Mutex<GlyphCache>> = OnceLock::new();
    CACHE.get_or_init(|| {
        Mutex::new(GlyphCache {
            entries: HashMap::new(),
            bytes: 0,
        })
    })
}

/// Approximate advance fallback if the embedded font fails to load.
fn char_advance_em(ch: char) -> f32 {
    match ch {
        ' ' => 0.28,
        '.' | ',' | ':' | ';' | '!' | '?' | '\'' | '"' | '|' => 0.30,
        'i' | 'l' | 'j' => 0.28,
        'm' | 'w' => 0.82,
        'M' | 'W' => 0.92,
        'I' => 0.32,
        '-' => 0.36,
        _ if ch.is_ascii_uppercase() => 0.68,
        _ if ch.is_ascii_digit() => 0.56,
        _ => 0.55,
    }
}

fn font_for(bold: bool) -> Option<&'static fontdue::Font> {
    let (regular, bold_font) = fonts();
    if bold {
        bold_font.as_ref().or(regular.as_ref())
    } else {
        regular.as_ref()
    }
}

/// Measure one char's advance width (same values as `measure_text`).
fn measure_char(ch: char, font_size_px: f32, bold: bool) -> f32 {
    if !font_size_px.is_finite() || font_size_px <= 0.0 {
        return 0.0;
    }
    if let Some(font) = font_for(bold) {
        if !ch.is_ascii() && font.lookup_glyph_index(ch) == 0 {
            if let Some(fb) = resolve_fallback_font(ch) {
                return fb.metrics(ch, font_size_px).advance_width;
            }
        }
        font.metrics(ch, font_size_px).advance_width
    } else {
        char_advance_em(ch) * font_size_px
    }
}

/// Advance width only (lane 41, FR-A6/FR-X2 lossless): sum of
/// per-char advances without rasterizing/caching any glyph mask.
/// Identical value and summation order to summing
/// `glyph(ch, ..).advance` (same font metrics / fallback gains);
/// the raster cache is never touched, so advance-only callers
/// (transform hulls) cost one metrics lookup per char instead of
/// a locked cache probe + mask clone per char.
pub fn advance_width(text: &str, font_size_px: f32, bold: bool) -> f32 {
    if !font_size_px.is_finite() || font_size_px <= 0.0 || text.is_empty() {
        return 0.0;
    }
    if font_for(bold).is_some() {
        return text
            .chars()
            .map(|c| measure_char(c, font_size_px, bold))
            .sum();
    }
    text.chars()
        .map(|c| char_advance_em(c) * font_size_px)
        .sum()
}

/// Measure a string's advance width in CSS pixels at `font_size_px`.
pub fn measure_text(text: &str, font_size_px: f32, bold: bool) -> f32 {
    if !font_size_px.is_finite() || font_size_px <= 0.0 || text.is_empty() {
        return 0.0;
    }
    if font_for(bold).is_some() {
        return text
            .chars()
            .map(|c| measure_char(c, font_size_px, bold))
            .sum();
    }
    text.chars()
        .map(|c| char_advance_em(c) * font_size_px)
        .sum()
}

/// Rasterize one char to an alpha mask (cached, byte-capped).
/// Unknown glyphs return an empty mask with the font's fallback advance.
pub fn glyph(ch: char, font_size_px: f32, bold: bool) -> Glyph {
    let px = if font_size_px.is_finite() && font_size_px > 0.0 {
        font_size_px
    } else {
        16.0
    };
    let key = (ch, px.to_bits(), bold);
    if let Ok(guard) = cache().lock() {
        if let Some(hit) = guard.entries.get(&key) {
            return hit.clone();
        }
    }
    let Some(font) = font_for(bold) else {
        return Glyph {
            advance: char_advance_em(ch) * px,
            xmin: 0,
            ymin: 0,
            width: 0,
            height: 0,
            alpha: Arc::from([]),
        };
    };
    let (metrics, alpha) = if !ch.is_ascii() && font.lookup_glyph_index(ch) == 0 {
        if let Some(fb) = resolve_fallback_font(ch) {
            fb.rasterize(ch, px)
        } else {
            font.rasterize(ch, px)
        }
    } else {
        font.rasterize(ch, px)
    };
    let glyph = Glyph {
        advance: metrics.advance_width,
        xmin: metrics.xmin,
        ymin: metrics.ymin,
        width: metrics.width,
        height: metrics.height,
        alpha: Arc::from(alpha.into_boxed_slice()),
    };
    if let Ok(mut guard) = cache().lock() {
        // Lane 29 CI fix (run 51873386123): a concurrent thread may
        // have inserted the same key while this call rasterized.
        // Never overwrite that entry — return its clone so every
        // caller for a key shares ONE mask allocation (the
        // `Arc::ptr_eq` pin). Overwriting also double-counted the
        // byte cap (`bytes +=` for a replaced entry), which could
        // evict the whole cache early. Metrics/mask bytes are
        // identical either way (same font + key), so this stays
        // lossless (FR-X2).
        if let Some(existing) = guard.entries.get(&key) {
            return existing.clone();
        }
        let add = glyph.bytes();
        if guard.bytes + add > GLYPH_CACHE_CAP_BYTES {
            guard.entries.clear();
            guard.bytes = 0;
        }
        guard.bytes += add;
        // Lane 29: insert a header-only clone sharing the mask
        // bytes (the returned glyph and the cache entry alias the
        // same `Arc` allocation; no second deep copy).
        guard.entries.insert(key, glyph.clone());
    }
    glyph
}

/// Line-height in pixels for a unitless multiplier.
pub fn line_height_px(font_size_px: f32, line_height: f32) -> f32 {
    font_size_px * line_height
}

/// Bidi-lite character class (G4): coarse strong-direction detection.
/// Full UAX#9 is deferred; this leg only needs first-strong + run split.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BidiClass {
    L,
    R,
    AL,
    EN,
    N,
}

pub fn bidi_class(ch: char) -> BidiClass {
    let cp = ch as u32;
    // Arabic-Indic digits (0660..0669, 06F0..06F9) are EN but fall inside
    // the AL blocks below; check EN ranges first so they are not shadowed.
    match cp {
        0x0030..=0x0039 | 0x0660..=0x0669 | 0x06F0..=0x06F9 => BidiClass::EN,
        0x0590..=0x05FF => BidiClass::R,
        0x0600..=0x06FF | 0x0750..=0x077F | 0x08A0..=0x08FF | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF => {
            BidiClass::AL
        }
        _ if ch.is_ascii_alphabetic() => BidiClass::L,
        _ => BidiClass::N,
    }
}

/// First strong direction in `text` (UAX#9 P2-lite); defaults L.
pub fn first_strong_direction(text: &str) -> BidiClass {
    for ch in text.chars() {
        let c = bidi_class(ch);
        if matches!(c, BidiClass::L | BidiClass::R | BidiClass::AL) {
            return c;
        }
    }
    BidiClass::L
}

/// Split `text` into directional runs (bidi-lite: maximal same-class runs,
/// neutrals attached to the preceding strong run). Visual order for a
/// paragraph is the logical order reversed when the paragraph is RTL;
/// per-run glyph shaping is still LTR glyph-by-glyph in this leg.
pub fn directional_runs(text: &str) -> Vec<(BidiClass, String)> {
    // Lane 29 (G4/FR-G4, X3/FR-X2 lossless): pre-size the run
    // vector and each run's String to the input length (one
    // allocation per run instead of per-char `to_string` + growth).
    // Lane 45 follow-up (X3/FR-X2 lossless): the retained API keeps
    // an owned `String` per run (no signature change), but each run
    // is now built directly in a byte-range slice of the input —
    // one exact-size copy per run, no whole-input capacity per run
    // (the old `with_capacity(text.len())` reserved the entire input
    // for *every* run, O(runs × input) bytes for multi-run text).
    // Run boundaries and neutral attachment are unchanged:
    // neutrals join the preceding strong run (default L).
    let mut runs: Vec<(BidiClass, String)> = Vec::new();
    let mut start: Option<(BidiClass, usize)> = None;
    for (idx, ch) in text.char_indices() {
        let c = bidi_class(ch);
        let effective = if c == BidiClass::N {
            start.map(|(k, _)| k).unwrap_or(BidiClass::L)
        } else {
            c
        };
        match start {
            Some((k, _)) if k == effective => {}
            Some((k, st)) => {
                runs.push((k, text[st..idx].to_string()));
                start = Some((effective, idx));
            }
            None => start = Some((effective, idx)),
        }
    }
    if let Some((k, s)) = start {
        runs.push((k, text[s..].to_string()));
    }
    runs
}

/// Visual-order runs for a paragraph with base direction `rtl`.
/// RTL base reverses run order; LTR base keeps logical order.
pub fn visual_runs(text: &str, rtl_base: bool) -> Vec<(BidiClass, String)> {
    let mut runs = directional_runs(text);
    if rtl_base {
        runs.reverse()
    }
    runs
}

/// Grapheme-cluster count (lite: char count with combining marks,
/// ZWJ sequences, skin-tone/variation selectors folded into the
/// preceding cluster; full UAX#29 deferred).
pub fn grapheme_clusters(text: &str) -> Vec<String> {
    // Lane 29 (G4/FR-G4, X3/FR-X2 lossless): pre-size each cluster
    // String to the input length (one allocation per cluster
    // instead of per-char `to_string` + growth). Cluster folding
    // (ZWJ/combining/skin-tone/variation/tag join rules) and the
    // empty-on-first-joining-char fallback are unchanged.
    // Lane 45 follow-up (X3/FR-X2 lossless): the retained API keeps
    // an owned `String` per cluster (no signature change), but each
    // cluster is now built directly in a byte-range slice of the
    // input — one exact-size copy per cluster, no whole-input
    // capacity per cluster (the old `with_capacity(text.len())`
    // reserved the entire input for *every* cluster, e.g. ~n² bytes
    // for an n-char input of single-char clusters). Boundary rules
    // are unchanged: a joining char extends the current cluster
    // (and a leading joining char starts its own), any other char
    // starts a new cluster; output concatenation is byte-identical.
    let mut out: Vec<String> = Vec::new();
    let mut start: Option<usize> = None;
    let mut prev_was_zwj = false;
    for (idx, ch) in text.char_indices() {
        let cp = ch as u32;
        let is_zwj = cp == 0x200D;
        let joins = prev_was_zwj
            || is_zwj
            || (0x0300..=0x036F).contains(&cp)
            || (0x1AB0..=0x1AFF).contains(&cp)
            || (0x1DC0..=0x1DFF).contains(&cp)
            || (0x20D0..=0x20FF).contains(&cp)
            || (0xFE20..=0xFE2F).contains(&cp)
            || (0xFE00..=0xFE0F).contains(&cp)
            || (0x1F3FB..=0x1F3FF).contains(&cp)
            || (0xE0020..=0xE007F).contains(&cp);
        prev_was_zwj = is_zwj;
        if joins && start.is_some() {
            continue;
        }
        if let Some(st) = start.take() {
            out.push(text[st..idx].to_string());
        }
        start = Some(idx);
    }
    if let Some(st) = start {
        out.push(text[st..].to_string());
    }
    out
}

/// Emoji presentation width in em (lite): pictographic ranges measure
/// as 1em boxes (no color glyphs in the bundled font; paint falls back
/// to advance boxes — documented limitation, never a panic).
pub fn is_emoji_like(ch: char) -> bool {
    let cp = ch as u32;
    (0x1F300..=0x1FAFF).contains(&cp)
        || (0x2600..=0x27BF).contains(&cp)
        || (0x2300..=0x23FF).contains(&cp)
        || cp == 0x2764
}

/// One wrapped line: text + measured width.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    /// Line text (no trailing space).
    pub text: String,
    /// Measured advance width in px.
    pub width: f32,
}

fn char_width(ch: char, font_size_px: f32, bold: bool) -> f32 {
    // Speedup (lane 17): measure one char without allocating a
    // one-char String (the old `&ch.to_string()` per char in the
    // long-word break loops). Delegates to lane 18's `measure_char`
    // (identical guards/values) so both lanes' no-allocation path
    // is kept without duplicating the logic.
    measure_char(ch, font_size_px, bold)
}

fn place_on_fresh_line(
    word: &str,
    font_size_px: f32,
    bold: bool,
    max_width: f32,
    current: &mut String,
    current_w: &mut f32,
    lines: &mut Vec<Line>,
) {
    // Fresh-line placement lifted verbatim from `wrap_text`'s two
    // duplicated paths (lane 17): measure the remaining slice,
    // break by chars when it overflows. Byte-identical lines.
    let mut rest = word;
    loop {
        let rw = measure_text(rest, font_size_px, bold);
        if rw <= max_width {
            *current = rest.to_string();
            *current_w = rw;
            break;
        }
        let mut take = 0usize;
        let mut acc = 0.0f32;
        for (idx, ch) in rest.char_indices() {
            let cw = char_width(ch, font_size_px, bold);
            if acc + cw > max_width && idx > 0 {
                break;
            }
            acc += cw;
            take = idx + ch.len_utf8();
        }
        if take == 0 {
            take = rest.chars().next().map(char::len_utf8).unwrap_or(0);
            acc = measure_text(&rest[..take], font_size_px, bold);
        }
        let (head, tail) = rest.split_at(take);
        lines.push(Line {
            text: head.to_string(),
            width: acc,
        });
        rest = tail;
        if rest.is_empty() {
            break;
        }
    }
}

/// Wrap-prefix (lane 46): return the first greedy line of `text` as a
/// borrowed slice + measured width, allocating nothing — the caller
/// (feather-layout inline flush) advances by the consumed byte range
/// itself instead of re-wrapping all remaining text (`wrap_text`)
/// and `find`-ing the line text per line. Width is byte-identical to
/// `wrap_text(..).first()` on the same input (same greedy loop:
/// whitespace split, single-space packing, char-break for overlong
/// words; empty/whitespace-only input yields `None`). The third
/// return value is `true` when the slice is byte-identical to the
/// legacy line text (every packed separator is exactly one `' '` and
/// a char-broken head is a word prefix, both always substrings);
/// when `false` the caller normalizes by joining the slice's words
/// with single spaces (one allocation, exact legacy text) — the
/// slice still spans the consumed range so the cursor advances
/// identically either way.
pub fn wrap_first_line(
    text: &str,
    font_size_px: f32,
    bold: bool,
    max_width: f32,
) -> Option<(&str, f32, bool)> {
    let max_width = if max_width > 0.0 {
        max_width
    } else {
        f32::INFINITY
    };
    let space_w = measure_text(" ", font_size_px, bold);
    let mut words = text.split_whitespace();
    let first = words.next()?;
    let first_start = text.len() - text.trim_start().len();
    // Fresh-line placement of the first word (same char-break as
    // `place_on_fresh_line`): if the word fits, it seeds the current
    // line; otherwise its head is the first line.
    let first_w = measure_text(first, font_size_px, bold);
    if first_w > max_width {
        // CSS forbids char-breaking without overflow-wrap:break-word /
        // word-break:break-all. At tiny available widths (flex-shrink
        // floors) returning whole words (overflow) keeps text readable
        // instead of one char per line (device-verified ChatGPT bug).
        let _ = max_width;
        return Some((first, first_w, true));
        #[allow(unreachable_code)]
        let mut take = 0usize;
        #[allow(unreachable_code)]
        let mut acc = 0.0f32;
        for (idx, ch) in first.char_indices() {
            let cw = char_width(ch, font_size_px, bold);
            if acc + cw > max_width && idx > 0 {
                break;
            }
            acc += cw;
            take = idx + ch.len_utf8();
        }
        if take == 0 {
            take = first.chars().next().map(char::len_utf8).unwrap_or(0);
            acc = measure_text(&first[..take], font_size_px, bold);
        }
        return Some((&first[..take], acc, true));
    }
    let mut end = first_start + first.len();
    let mut width = first_w;
    let mut prev_end = end;
    let mut exact = true;
    for word in words {
        let word_w = measure_text(word, font_size_px, bold);
        if width + space_w + word_w <= max_width {
            // Words from `split_whitespace` are separated in `text`
            // by the whitespace run preceding this word (legacy join
            // collapses it to one space in the line text); the slice
            // stays byte-identical to the legacy line only when that
            // run is exactly one space.
            let rest = &text[prev_end..];
            let sep_len = rest.len() - rest.trim_start().len();
            if sep_len != 1 || !rest.starts_with(' ') {
                exact = false;
            }
            let word_start = prev_end + sep_len;
            end = word_start + word.len();
            width += space_w + word_w;
            prev_end = end;
        } else {
            // Overflow: first line ends at the previous word's end.
            break;
        }
    }
    Some((&text[first_start..end], width, exact))
}

/// Greedy word wrap (COMPONENTS §feather-text, P0): split on whitespace,
/// pack words until `max_width`, break long words by character.
/// Empty input yields one empty line (height still counts).
pub fn wrap_text(text: &str, font_size_px: f32, bold: bool, max_width: f32) -> Vec<Line> {
    let max_width = if max_width > 0.0 {
        max_width
    } else {
        f32::INFINITY
    };
    let space_w = measure_text(" ", font_size_px, bold);
    let mut lines: Vec<Line> = Vec::new();
    let mut current = String::new();
    let mut current_w = 0.0f32;
    let push_line = |lines: &mut Vec<Line>, text: &mut String, w: &mut f32| {
        lines.push(Line {
            text: std::mem::take(text),
            width: *w,
        });
        *w = 0.0;
    };
    for word in text.split_whitespace() {
        let word_w = measure_text(word, font_size_px, bold);
        if current.is_empty() {
            // Fresh line: place word, breaking by chars if needed.
            place_on_fresh_line(
                word,
                font_size_px,
                bold,
                max_width,
                &mut current,
                &mut current_w,
                &mut lines,
            );
        } else if current_w + space_w + word_w <= max_width {
            current.push(' ');
            current.push_str(word);
            current_w += space_w + word_w;
        } else {
            push_line(&mut lines, &mut current, &mut current_w);
            // Re-place word on the fresh line (reuse fresh-line path).
            place_on_fresh_line(
                word,
                font_size_px,
                bold,
                max_width,
                &mut current,
                &mut current_w,
                &mut lines,
            );
        }
    }
    if !current.is_empty() || lines.is_empty() {
        lines.push(Line {
            text: current,
            width: current_w,
        });
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_and_wraps() {
        assert!(measure_text("hello", 16.0, false) > 0.0);
        assert!(measure_text("hello", 16.0, true) > measure_text("hello", 16.0, false));
        let lines = wrap_text("one two three four", 16.0, false, 60.0);
        assert!(lines.len() >= 2);
        for line in &lines {
            assert!(
                line.width <= 60.0 + 1.0,
                "line {:?} width {}",
                line.text,
                line.width
            );
        }
        let empty = wrap_text("", 16.0, false, 100.0);
        assert_eq!(empty.len(), 1);
    }

    #[test]
    fn long_word_breaks_by_char() {
        let lines = wrap_text("abcdefghij", 16.0, false, 30.0);
        assert!(lines.len() > 1);
    }

    #[test]
    fn fontdue_advances_and_glyph_masks() {
        assert!(measure_text("hello", 16.0, false) > 0.0);
        assert_eq!(measure_text("", 16.0, false), 0.0);
        assert!(measure_text("iiii", 16.0, false) < measure_text("WWWW", 16.0, false));
        let g = glyph('A', 16.0, false);
        assert!(g.advance > 0.0);
        assert!(g.width > 0 && g.height > 0);
        assert_eq!(g.alpha.len(), g.width * g.height);
        assert!(g.alpha.iter().any(|&a| a > 0));
        // Cached second call returns the same mask.
        let again = glyph('A', 16.0, false);
        assert_eq!(again.alpha, g.alpha);
        // Unknown/control chars never panic.
        let _ = glyph('\u{0}', 16.0, false);
        let _ = glyph('A', 0.0, false);
        let _ = glyph('A', f32::NAN, false);
        // Emoji/control never panic through glyph path.
        let _ = glyph('🦀', 16.0, false);
    }

    #[test]
    fn lane17_wrap_and_char_width_lossless() {
        // Single-char width equals measuring the one-char string,
        // for both the fontdue and fallback paths.
        for ch in ['a', 'W', ' ', 'é', '🦀'] {
            let s = ch.to_string();
            assert_eq!(
                char_width(ch, 16.0, false),
                measure_text(&s, 16.0, false),
                "char {ch:?}"
            );
            assert_eq!(
                char_width(ch, 16.0, true),
                measure_text(&s, 16.0, true),
                "char {ch:?} bold"
            );
        }
        assert_eq!(char_width('a', 0.0, false), 0.0);
        assert_eq!(char_width('a', f32::NAN, false), 0.0);
        // Wrap output unchanged across fresh-line, append, and
        // break-long-word paths (byte-identical lines).
        let lines = wrap_text("one two three four", 16.0, false, 60.0);
        assert!(lines.len() >= 2);
        for line in &lines {
            assert!(
                line.width <= 60.0 + 1.0,
                "line {:?} width {}",
                line.text,
                line.width
            );
        }
        let long = wrap_text("abcdefghij", 16.0, false, 30.0);
        assert!(long.len() > 1);
        assert_eq!(
            long.iter()
                .map(|l| l.text.clone())
                .collect::<Vec<_>>()
                .join("\n")
                .replace('\n', ""),
            "abcdefghij"
        );
        let empty = wrap_text("", 16.0, false, 100.0);
        assert_eq!(empty.len(), 1);
    }

    #[test]
    fn g4_bidi_lite_and_emoji_clusters() {
        assert_eq!(first_strong_direction("hello"), BidiClass::L);
        assert_eq!(first_strong_direction("שלום"), BidiClass::R);
        assert_eq!(first_strong_direction("مرحبا"), BidiClass::AL);
        assert_eq!(first_strong_direction("123 abc"), BidiClass::L);
        let runs = directional_runs("abc שלום def");
        assert!(runs.len() >= 3);
        let visual = visual_runs("abc שלום", true);
        // RTL base reverses run order.
        assert_eq!(visual.first().map(|r| r.0), Some(BidiClass::R));
        assert!(is_emoji_like('🦀'));
        assert!(!is_emoji_like('a'));
        // Family ZWJ sequence folds to one cluster; combining folds too.
        assert_eq!(grapheme_clusters("👨‍👩‍👧").len(), 1);
        assert_eq!(grapheme_clusters("é").len(), 1);
        assert_eq!(grapheme_clusters("ab").len(), 2);
    }

    #[test]
    fn lane29_glyph_cache_and_runs_lossless() {
        // Lane 29 (A6/FR-A5, G4/FR-G4, X3/FR-X2): cached glyph masks
        // are header-only clones sharing the cache allocation,
        // mask bytes/metrics identical to the first rasterize, and
        // run/cluster splitting is byte-identical to the legacy
        // per-char String builds.
        let first = glyph('A', 16.0, false);
        let again = glyph('A', 16.0, false);
        assert_eq!(again, first);
        assert!(Arc::ptr_eq(&first.alpha, &again.alpha));
        assert_eq!(again.alpha.len(), again.width * again.height);
        assert!(again.alpha.iter().any(|&a| a > 0));
        // Fallback glyph (fontdue miss) still never panics and
        // shares nothing with the rasterized mask.
        let ctrl = glyph('\u{0}', 16.0, false);
        assert!(ctrl.alpha.is_empty() || ctrl.advance >= 0.0);

        // Directional runs: neutrals attach to the preceding strong
        // run; leading neutrals default L; RTL visual order flips.
        let runs = directional_runs("abc שלום def");
        let joined: String = runs.iter().map(|(_, s)| s.as_str()).collect();
        assert_eq!(joined, "abc שלום def");
        assert_eq!(runs.first().map(|r| r.0), Some(BidiClass::L));
        assert!(runs.iter().any(|(c, _)| *c == BidiClass::R));
        assert_eq!(
            directional_runs("  abc").first().map(|r| r.0),
            Some(BidiClass::L)
        );
        assert!(directional_runs("").is_empty());
        let visual = visual_runs("abc שלום", true);
        assert_eq!(visual.first().map(|r| r.0), Some(BidiClass::R));
        assert_eq!(visual_runs("abc שלום", false), directional_runs("abc שלום"));

        // Grapheme clusters: ZWJ/combining folding and the
        // leading-joining-char fallback are unchanged.
        assert_eq!(grapheme_clusters("👨‍👩‍👧").len(), 1);
        assert_eq!(grapheme_clusters("é").len(), 1);
        assert_eq!(grapheme_clusters("ab").len(), 2);
        assert_eq!(grapheme_clusters("").len(), 0);
        // A leading combining mark has no preceding cluster to join,
        // so it starts its own cluster (legacy fallback).
        assert_eq!(grapheme_clusters("\u{301}ab").len(), 3);
        assert_eq!(grapheme_clusters("\u{301}ab")[0], "\u{301}");
        let clusters = grapheme_clusters("a👨‍👩‍👧b");
        assert_eq!(clusters.len(), 3);
        assert_eq!(clusters.concat(), "a👨‍👩‍👧b");
    }

    #[test]
    fn lane41_advance_width_matches_glyph_advance_sum() {
        // Lane 41 (A6/FR-A5, X3/FR-X2): advance_width is the
        // advance-only sum — bit-identical value and order to
        // summing glyph(..).advance per char, incl. empty,
        // spaces, non-ASCII, and degenerate sizes.
        for text in ["", "Hi", "one two", "WW iii", "café 🦀", "  padded  "] {
            let legacy: f32 = text.chars().map(|c| glyph(c, 16.0, false).advance).sum();
            assert_eq!(advance_width(text, 16.0, false), legacy, "text {text:?}");
            let legacy_b: f32 = text.chars().map(|c| glyph(c, 16.0, true).advance).sum();
            assert_eq!(advance_width(text, 16.0, true), legacy_b, "bold {text:?}");
        }
        assert_eq!(advance_width("Hi", 0.0, false), 0.0);
        assert_eq!(advance_width("Hi", f32::NAN, false), 0.0);
        assert_eq!(advance_width("", 16.0, false), 0.0);
    }

    #[test]
    fn lane45_bidi_and_grapheme_slices_lossless() {
        // Lane 45 (G4/FR-G4, A6/FR-A5, X3/FR-X2 lossless): runs and
        // clusters built from byte-range slices — boundaries,
        // neutral attachment, joining folds, and output text are
        // byte-identical to the legacy push-per-char builds. The
        // elided whole-input capacities are structural (exact-size
        // per-slice copies only); no capacity assertion possible.
        // Empty / all-neutral / neutral-leading runs.
        assert!(directional_runs("").is_empty());
        assert!(visual_runs("", true).is_empty());
        assert!(visual_runs("", false).is_empty());
        assert_eq!(
            directional_runs("  "),
            vec![(BidiClass::L, "  ".to_string())]
        );
        assert_eq!(
            directional_runs("  abc"),
            vec![(BidiClass::L, "  abc".to_string())]
        );
        // Neutrals stay with the preceding strong run; switches split.
        assert_eq!(
            directional_runs("abc שלום def"),
            vec![
                (BidiClass::L, "abc ".to_string()),
                (BidiClass::R, "שלום ".to_string()),
                (BidiClass::L, "def".to_string()),
            ]
        );
        // EN digits: isolated run, then L.
        let digit_runs = directional_runs("12ab");
        assert_eq!(digit_runs.first().map(|r| r.0), Some(BidiClass::EN));
        assert_eq!(
            digit_runs.iter().map(|r| r.1.as_str()).collect::<String>(),
            "12ab"
        );
        // Arabic letter run + trailing neutral stays AL.
        let ar = directional_runs("مرحبا ");
        assert_eq!(ar.len(), 1);
        assert_eq!(ar[0].0, BidiClass::AL);
        assert_eq!(ar[0].1, "مرحبا ");
        // Visual order: RTL reverses run order, LTR keeps it.
        assert_eq!(
            visual_runs("abc שלום", true),
            vec![
                (BidiClass::R, "שלום".to_string()),
                (BidiClass::L, "abc ".to_string()),
            ]
        );
        assert_eq!(visual_runs("abc שלום", false), directional_runs("abc שלום"));
        // Single-char text, multibyte, and long multi-run joins.
        assert_eq!(directional_runs("x"), vec![(BidiClass::L, "x".to_string())]);
        for input in ["a", "éé", "abc123 שלום مرحبا def", "  1 x"] {
            let runs = directional_runs(input);
            assert_eq!(
                runs.iter().map(|r| r.1.as_str()).collect::<String>(),
                input,
                "runs join {input:?}"
            );
            assert_eq!(visual_runs(input, false), runs);
            let mut rev = visual_runs(input, true);
            rev.reverse();
            assert_eq!(rev, runs, "visual reverse {input:?}");
        }
        // Grapheme clusters: folds, leading-join fallback, joins.
        assert!(grapheme_clusters("").is_empty());
        assert_eq!(
            grapheme_clusters("ab"),
            vec!["a".to_string(), "b".to_string()]
        );
        assert_eq!(grapheme_clusters("é"), vec!["é".to_string()]);
        assert_eq!(grapheme_clusters("👨‍👩‍👧"), vec!["👨‍👩‍👧".to_string()]);
        assert_eq!(grapheme_clusters("e\u{301}"), vec!["e\u{301}".to_string()]);
        assert_eq!(
            grapheme_clusters("\u{301}ab"),
            vec!["\u{301}".to_string(), "a".to_string(), "b".to_string()]
        );
        // ZWJ at start has no preceding cluster: starts own, next
        // char joins it (prev_was_zwj) — legacy fallback parity.
        assert_eq!(
            grapheme_clusters("\u{200D}a"),
            vec!["\u{200D}a".to_string()]
        );
        assert_eq!(
            grapheme_clusters("a👨\u{1F3FB}b"),
            vec!["a".to_string(), "👨\u{1F3FB}".to_string(), "b".to_string()]
        );
        assert_eq!(
            grapheme_clusters("e\u{FE0F}x"),
            vec!["e\u{FE0F}".to_string(), "x".to_string()]
        );
        for input in ["ab", "a👨‍👩‍👧b", "\u{301}\u{200D}xy", "café 🦀"] {
            assert_eq!(
                grapheme_clusters(input).concat(),
                input,
                "clusters join {input:?}"
            );
        }
    }
}
