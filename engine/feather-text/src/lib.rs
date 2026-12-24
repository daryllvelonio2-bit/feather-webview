//! `feather-text` — font metrics + greedy line breaking
//! (COMPONENTS.md §feather-text).
//!
//! MVP (A5/A6-LTR): LTR Latin advance widths from a built-in embedded
//! fallback table (no system font discovery yet — that is a host-seam
//! adapter). No kerning/shaping/bidi (P4). Weight affects width
//! slightly (bold = 1.04×) so bold text measures wider, as in real fonts.

#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

/// Errors returned by text measurement.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// No usable font could be found for the requested family.
    #[error("font error: {0}")]
    NoFont(String),
}

/// Advance width of one char at 1px font size (em units).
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

/// Measure a string's advance width in CSS pixels at `font_size_px`.
/// `bold` widens advances by 4% (real-font approximation, P0-LTR).
pub fn measure_text(text: &str, font_size_px: f32, bold: bool) -> f32 {
    let factor = if bold { 1.04 } else { 1.0 };
    text.chars()
        .map(|c| char_advance_em(c) * font_size_px * factor)
        .sum()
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
    let mut push_line = |lines: &mut Vec<Line>, text: &mut String, w: &mut f32| {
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
}
