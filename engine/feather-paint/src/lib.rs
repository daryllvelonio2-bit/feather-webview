//! `feather-paint` — paint list + software rasterizer (A8, COMPONENTS §feather-paint).
//!
//! Rasterizer: CPU, RGBA u32 buffer, source-over alpha (integer math),
//! clipping stack clamped to the buffer. Text is rendered as a
//! deterministic block-glyph approximation (solid ink rects scaled by
//! measured advance) until real glyph rasterization lands with fontdue
//! in A6 — layout already measured real text widths via `feather-text`.

#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

use feather_css::Color;
use feather_layout::{BoxKind, LayoutBox, Rect};

/// Errors returned by presenting to a surface.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The host surface rejected the frame (e.g. surface lost).
    #[error("surface error: {0}")]
    Present(String),
}

/// One paint operation (DATA-MODEL §4).
#[derive(Debug, Clone, PartialEq)]
pub enum PaintOp {
    /// Solid fill of `rect` with `color`.
    FillRect { rect: Rect, color: Color },
    /// Text run at (x, y) baseline-ish top, with font size/bold/color.
    TextRun {
        x: f32,
        y: f32,
        text: String,
        color: Color,
        font_size: f32,
        bold: bool,
    },
}

/// Ordered paint operations + damage rect (union of op rects).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PaintList {
    /// Ops in paint order.
    pub ops: Vec<PaintOp>,
    /// Union damage rect (0,0,0,0 when empty).
    pub damage: Rect,
}

fn union_rect(a: Rect, b: Rect) -> Rect {
    if a.width <= 0.0 || a.height <= 0.0 {
        return b;
    }
    if b.width <= 0.0 || b.height <= 0.0 {
        return a;
    }
    let x1 = a.x.min(b.x);
    let y1 = a.y.min(b.y);
    let x2 = (a.x + a.width).max(b.x + b.width);
    let y2 = (a.y + a.height).max(b.y + b.height);
    Rect {
        x: x1,
        y: y1,
        width: (x2 - x1).max(0.0),
        height: (y2 - y1).max(0.0),
    }
}

/// Walk a layout tree producing paint ops: background fills first
/// (parent before children), then text runs.
pub fn build_paint_list(root: &LayoutBox) -> PaintList {
    let mut list = PaintList::default();
    fn walk(b: &LayoutBox, list: &mut PaintList) {
        if b.background.a > 0 {
            let rect = b.rect;
            list.damage = union_rect(list.damage, rect);
            list.ops.push(PaintOp::FillRect {
                rect,
                color: b.background,
            });
        }
        match b.kind {
            BoxKind::Text => {
                if !b.text.is_empty() {
                    list.ops.push(PaintOp::TextRun {
                        x: b.rect.x,
                        y: b.rect.y,
                        text: b.text.clone(),
                        color: b.color,
                        font_size: b.font_size,
                        bold: b.bold,
                    });
                    list.damage = union_rect(list.damage, b.rect);
                }
            }
            _ => {
                for child in &b.children {
                    walk(child, list);
                }
            }
        }
    }
    walk(root, &mut list);
    list
}

/// Pack a color into u32 RGBA (0xRRGGBBAA).
pub fn pack_rgba(c: Color) -> u32 {
    ((c.r as u32) << 24) | ((c.g as u32) << 16) | ((c.b as u32) << 8) | c.a as u32
}

fn unpack_rgba(p: u32) -> (u8, u8, u8, u8) {
    ((p >> 24) as u8, (p >> 16) as u8, (p >> 8) as u8, p as u8)
}

/// Source-over blend `src` over `dst` (integer math).
fn blend_over(dst: u32, src: Color) -> u32 {
    if src.a == 255 {
        return pack_rgba(src);
    }
    if src.a == 0 {
        return dst;
    }
    let (dr, dg, db, da) = unpack_rgba(dst);
    let sa = src.a as u32;
    let inv = 255 - sa;
    // dst alpha treated as opaque for P0 screenshot determinism when
    // the page background is present; general case keeps dst alpha math
    // simple and stable: out_a = sa + da*(255-sa)/255.
    let out_a = sa + (da as u32 * inv) / 255;
    let comp = |s: u32, d: u8| -> u8 {
        if out_a == 0 {
            0
        } else {
            (((s * sa) + (d as u32 * inv)) / out_a).min(255) as u8
        }
    };
    pack_rgba(Color {
        r: comp(src.r as u32, dr),
        g: comp(src.g as u32, dg),
        b: comp(src.b as u32, db),
        a: out_a as u8,
    })
}

/// Rasterize a paint list into an RGBA buffer of `width`×`height`
/// (row-major u8 RGBA bytes). Background starts transparent; callers
/// composite over their clear color by pre-filling if desired.
pub fn rasterize(list: &PaintList, width: u32, height: u32) -> Vec<u8> {
    rasterize_with_background(
        list,
        width,
        height,
        Color {
            r: 0,
            g: 0,
            b: 0,
            a: 0,
        },
    )
}

/// Rasterize over a clear color (pages normally paint white via CSS;
/// tests use explicit clears).
pub fn rasterize_with_background(
    list: &PaintList,
    width: u32,
    height: u32,
    clear: Color,
) -> Vec<u8> {
    let w = width as usize;
    let h = height as usize;
    let mut pixels: Vec<u32> = vec![pack_rgba(clear); w.saturating_mul(h)];
    for op in &list.ops {
        match op {
            PaintOp::FillRect { rect, color } => {
                fill_rect(&mut pixels, w, h, *rect, *color);
            }
            PaintOp::TextRun {
                x,
                y,
                text,
                color,
                font_size,
                bold,
            } => {
                draw_text_run(&mut pixels, w, h, *x, *y, text, *color, *font_size, *bold);
            }
        }
    }
    let mut out = Vec::with_capacity(w.saturating_mul(h).saturating_mul(4));
    for p in pixels {
        let (r, g, b, a) = unpack_rgba(p);
        out.extend_from_slice(&[r, g, b, a]);
    }
    out
}

fn fill_rect(pixels: &mut [u32], buffer_w: usize, buffer_h: usize, rect: Rect, color: Color) {
    if buffer_w == 0 || buffer_h == 0 || color.a == 0 {
        return;
    }
    let x0 = rect.x.floor().max(0.0) as i64;
    let y0 = rect.y.floor().max(0.0) as i64;
    let x1 = (rect.x + rect.width).ceil().min(buffer_w as f32) as i64;
    let y1 = (rect.y + rect.height).ceil().min(buffer_h as f32) as i64;
    for y in y0..y1 {
        for x in x0..x1 {
            let idx = (y as usize) * buffer_w + x as usize;
            if let Some(dst) = pixels.get_mut(idx) {
                *dst = blend_over(*dst, color);
            }
        }
    }
}

/// Deterministic glyph approximation: each char is an ink block of
/// advance×0.8 wide, ascender-height tall (0.75× font size), sitting on
/// the baseline (top + 0.25em above the line bottom). Real fontdue
/// masks replace this in A6 without changing paint-list shape.
#[allow(clippy::too_many_arguments)]
fn draw_text_run(
    pixels: &mut [u32],
    buffer_w: usize,
    buffer_h: usize,
    x: f32,
    y: f32,
    text: &str,
    color: Color,
    font_size: f32,
    bold: bool,
) {
    if color.a == 0 || text.is_empty() {
        return;
    }
    let factor = if bold { 1.04 } else { 1.0 };
    let ink_h = (font_size * 0.75).max(1.0);
    let top = y + font_size * 0.25;
    let mut cursor = x;
    for ch in text.chars() {
        let adv = feather_text_advance(ch) * font_size * factor;
        if ch != ' ' {
            let w = (adv * 0.8).max(1.0);
            fill_rect(
                pixels,
                buffer_w,
                buffer_h,
                Rect {
                    x: cursor + adv * 0.1,
                    y: top,
                    width: w,
                    height: ink_h,
                },
                color,
            );
        }
        cursor += adv;
    }
}

/// Mirror of feather-text advance table (kept local to avoid a
/// feather-paint → feather-text dependency cycle in P0 wiring).
fn feather_text_advance(ch: char) -> f32 {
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

/// Host-provided pixel surface the engine rasterizes into (ARCHITECTURE §6).
///
/// `present` receives tightly packed `u32` RGBA pixels, row-major.
/// Bedrock contract for desktop `softbuffer` and mobile host surfaces.
pub trait Surface {
    /// Present `width`×`height` u32 RGBA pixels.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Present`] if the host surface is unavailable.
    fn present(&mut self, pixels: &[u32], width: u32, height: u32) -> Result<(), Error>;
    /// Notify the surface that its size changed.
    fn resize(&mut self, width: u32, height: u32);
}

/// In-memory surface used by headless rendering/tests (no window).
#[derive(Debug, Default)]
pub struct MemorySurface {
    width: u32,
    height: u32,
    pixels: Vec<u32>,
}

impl MemorySurface {
    /// Create an empty memory surface.
    pub fn new() -> Self {
        Self::default()
    }

    /// Currently stored pixels (row-major u32 RGBA).
    pub fn pixels(&self) -> &[u32] {
        &self.pixels
    }

    /// Current surface size `(width, height)`.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }
}

impl Surface for MemorySurface {
    fn present(&mut self, pixels: &[u32], width: u32, height: u32) -> Result<(), Error> {
        self.width = width;
        self.height = height;
        self.pixels.clear();
        self.pixels.extend_from_slice(pixels);
        Ok(())
    }

    fn resize(&mut self, width: u32, height: u32) {
        self.width = width;
        self.height = height;
        self.pixels = vec![0; (width as usize).saturating_mul(height as usize)];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_surface_round_trips_present_and_resize() {
        let mut surface = MemorySurface::new();
        surface.resize(2, 2);
        surface.present(&[1, 2, 3, 4], 2, 2).expect("present");
        assert_eq!(surface.size(), (2, 2));
        assert_eq!(surface.pixels(), &[1, 2, 3, 4]);
    }

    #[test]
    fn rasterize_fill_and_text() {
        let list = PaintList {
            ops: vec![
                PaintOp::FillRect {
                    rect: Rect {
                        x: 0.0,
                        y: 0.0,
                        width: 10.0,
                        height: 10.0,
                    },
                    color: Color::rgb(255, 0, 0),
                },
                PaintOp::TextRun {
                    x: 2.0,
                    y: 2.0,
                    text: "Hi".into(),
                    color: Color::rgb(0, 0, 0),
                    font_size: 16.0,
                    bold: false,
                },
            ],
            damage: Rect {
                x: 0.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            },
        };
        let rgba = rasterize_with_background(&list, 10, 10, Color::rgb(255, 255, 255));
        assert_eq!(rgba.len(), 10 * 10 * 4);
        // Corner is red fill.
        assert_eq!(&rgba[0..4], &[255, 0, 0, 255]);
    }

    #[test]
    fn blend_alpha_over_white() {
        let got = blend_over(
            pack_rgba(Color::rgb(255, 255, 255)),
            Color {
                r: 0,
                g: 0,
                b: 0,
                a: 128,
            },
        );
        assert_eq!(
            got,
            pack_rgba(Color {
                r: 127,
                g: 127,
                b: 127,
                a: 255
            })
        );
    }
}
