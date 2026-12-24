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
use std::sync::{Mutex, OnceLock};

/// Errors returned by text measurement.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// No usable font could be found for the requested family.
    #[error("font error: {0}")]
    NoFont(String),
}

const FONT_REGULAR: &[u8] = include_bytes!("../assets/OpenSans-Regular.ttf");
const FONT_BOLD: &[u8] = include_bytes!("../assets/OpenSans-Bold.ttf");
const GLYPH_CACHE_CAP_BYTES: usize = 4 * 1024 * 1024;

/// One rasterized glyph alpha mask (row-major, `width * height` bytes).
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
    /// Alpha coverage values.
    pub alpha: Vec<u8>,
}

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

/// Measure a string's advance width in CSS pixels at `font_size_px`.
pub fn measure_text(text: &str, font_size_px: f32, bold: bool) -> f32 {
    if !font_size_px.is_finite() || font_size_px <= 0.0 || text.is_empty() {
        return 0.0;
    }
    if let Some(font) = font_for(bold) {
        return text
            .chars()
            .map(|c| font.metrics(c, font_size_px).advance_width)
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
            alpha: Vec::new(),
        };
    };
    let (metrics, alpha) = font.rasterize(ch, px);
    let glyph = Glyph {
        advance: metrics.advance_width,
        xmin: metrics.xmin,
        ymin: metrics.ymin,
        width: metrics.width,
        height: metrics.height,
        alpha,
    };
    if let Ok(mut guard) = cache().lock() {
        let add = glyph.bytes();
        if guard.bytes + add > GLYPH_CACHE_CAP_BYTES {
            guard.entries.clear();
            guard.bytes = 0;
        }
        guard.bytes += add;
        guard.entries.insert(key, glyph.clone());
    }
    glyph
}

/// Line-height in pixels for a unitless multiplier.
pub fn line_height_px(font_size_px: f32, line_height: f32) -> f32 {
    font_size_px * line_height
}

/// One wrapped line: text + measured width.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    /// Line text (no trailing space).
    pub text: String,
    /// Measured advance width in px.
    pub width: f32,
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
            let mut rest = word;
            loop {
                let rw = measure_text(rest, font_size_px, bold);
                if rw <= max_width {
                    current = rest.to_string();
                    current_w = rw;
                    break;
                }
                // Take the longest fitting prefix (at least one char).
                let mut take = 0usize;
                let mut acc = 0.0f32;
                for (idx, ch) in rest.char_indices() {
                    let cw = measure_text(&ch.to_string(), font_size_px, bold);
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
        } else if current_w + space_w + word_w <= max_width {
            current.push(' ');
            current.push_str(word);
            current_w += space_w + word_w;
        } else {
            push_line(&mut lines, &mut current, &mut current_w);
            // Re-place word on the fresh line (reuse fresh-line path).
            let rw = word_w;
            if rw <= max_width {
                current = word.to_string();
                current_w = rw;
            } else {
                let mut rest = word;
                loop {
                    let w2 = measure_text(rest, font_size_px, bold);
                    if w2 <= max_width {
                        current = rest.to_string();
                        current_w = w2;
                        break;
                    }
                    let mut take = 0usize;
                    let mut acc = 0.0f32;
                    for (idx, ch) in rest.char_indices() {
                        let cw = measure_text(&ch.to_string(), font_size_px, bold);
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
    }
}
