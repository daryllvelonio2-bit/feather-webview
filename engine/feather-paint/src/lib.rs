//! `feather-paint` — paint list + software rasterizer (A8, COMPONENTS §feather-paint).
//!
//! Rasterizer: CPU, RGBA u32 buffer, source-over alpha (integer math),
//! clipping clamped to the buffer. Paint ops cover solid fills, per-side
//! borders, outer box shadows with blur, and text runs. Text is rendered as
//! a deterministic block-glyph approximation (solid ink rects scaled by
//! measured advance) until real glyph rasterization lands with fontdue in
//! A6 — layout already measured real text widths via `feather-text`.

#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

pub mod decode;
pub mod pdf;

use std::collections::HashMap;
use std::sync::Arc;

pub use decode::{
    decode_gif, decode_image, decode_jpeg, decode_png, decode_svg, decode_webp, ImageData,
    MAX_DECODED_PIXELS,
};
use feather_css::Color;
use feather_layout::{BoxKind, LayoutBox, Rect};
pub use pdf::render_paint_list_pdf;

/// Errors returned by presenting/decoding.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The host surface rejected the frame (e.g. surface lost).
    #[error("surface error: {0}")]
    Present(String),
    /// Image bytes could not be decoded (malformed/unsupported/oversized).
    #[error("image decode error: {0}")]
    Decode(String),
}

/// One paint operation (DATA-MODEL §4).
#[derive(Debug, Clone, PartialEq)]
pub enum PaintOp {
    /// Solid fill of `rect` with `color`.
    FillRect {
        /// Rectangle to fill.
        rect: Rect,
        /// Fill color (alpha respected).
        color: Color,
    },
    /// Per-side border stroke around `rect` (widths/colors top,right,bottom,left).
    Border {
        /// Border-box rectangle.
        rect: Rect,
        /// Border widths top/right/bottom/left in px.
        widths: (f32, f32, f32, f32),
        /// Border colors top/right/bottom/left.
        colors: (Color, Color, Color, Color),
    },
    /// Anti-aliased rounded border stroke around `rect`.
    RoundedBorder {
        /// Border-box rectangle.
        rect: Rect,
        /// Border widths top/right/bottom/left in px.
        widths: (f32, f32, f32, f32),
        /// Border colors top/right/bottom/left.
        colors: (Color, Color, Color, Color),
        /// Corner radius in px (clamped to half the min side).
        radius: f32,
    },
    /// Outer box shadow (offset/blur/spread in px).
    BoxShadow {
        /// Origin border-box rectangle.
        rect: Rect,
        /// Horizontal offset.
        offset_x: f32,
        /// Vertical offset.
        offset_y: f32,
        /// Blur radius.
        blur_radius: f32,
        /// Spread radius.
        spread_radius: f32,
        /// Shadow color (alpha respected).
        color: Color,
    },
    /// Decoded image blitted into `rect` (P0 nearest-neighbor scale).
    Image {
        /// Destination rectangle.
        rect: Rect,
        /// Decoded source image.
        src: Arc<ImageData>,
        /// Cumulative ancestor opacity (0..=1).
        opacity: f32,
    },
    /// Text run at (x, y) top-left, with font size/bold/color.
    TextRun {
        /// Left edge.
        x: f32,
        /// Top edge.
        y: f32,
        /// Run text.
        text: String,
        /// Text color.
        color: Color,
        /// Font size in px.
        font_size: f32,
        /// Bold flag.
        bold: bool,
    },
    /// A9 affine-transformed op: rasterize `op` (in local/layout space)
    /// under `affine` about the untransformed coordinate origin, so
    /// scale/rotate/skew paint for real instead of bounds translation.
    /// `op` is never itself a `Transformed`; nested transforms compose
    /// into one affine in `build_paint_list_with_images`.
    Transformed {
        /// Local-to-device affine (includes any origin sandwich).
        affine: feather_css::Affine2,
        /// Wrapped local-space op.
        op: Box<PaintOp>,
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

fn with_opacity(mut color: Color, factor: f32) -> Color {
    let factor = factor.clamp(0.0, 1.0);
    color.a = ((color.a as f32) * factor).round().clamp(0.0, 255.0) as u8;
    color
}

/// Walk a layout tree producing paint ops: box shadows, background fills,
/// borders, then children; text runs are emitted at text boxes. Opacity
/// from ancestor boxes multiplies into child paints.
pub fn build_paint_list(root: &LayoutBox) -> PaintList {
    build_paint_list_with_images(root, &HashMap::new())
}

/// Paint list with replaced images keyed by DOM node id (`LayoutBox::node`).
pub fn build_paint_list_with_images(
    root: &LayoutBox,
    images: &HashMap<u32, Arc<ImageData>>,
) -> PaintList {
    let mut list = PaintList::default();
    /// Affine damage bounds for an op rect under `m` (4-corner hull).
    fn affine_bounds(rect: Rect, m: &feather_css::Affine2) -> Rect {
        let corners = [
            m.apply(rect.x, rect.y),
            m.apply(rect.x + rect.width, rect.y),
            m.apply(rect.x, rect.y + rect.height),
            m.apply(rect.x + rect.width, rect.y + rect.height),
        ];
        let x1 = corners.iter().map(|c| c.0).fold(f32::INFINITY, f32::min);
        let y1 = corners.iter().map(|c| c.1).fold(f32::INFINITY, f32::min);
        let x2 = corners
            .iter()
            .map(|c| c.0)
            .fold(f32::NEG_INFINITY, f32::max);
        let y2 = corners
            .iter()
            .map(|c| c.1)
            .fold(f32::NEG_INFINITY, f32::max);
        Rect {
            x: x1,
            y: y1,
            width: (x2 - x1).max(0.0),
            height: (y2 - y1).max(0.0),
        }
    }
    fn is_pure_translation(m: &feather_css::Affine2) -> bool {
        m.a == 1.0 && m.b == 0.0 && m.c == 0.0 && m.d == 1.0
    }
    fn intersect_rect(a: Rect, b: Rect) -> Option<Rect> {
        let x1 = a.x.max(b.x);
        let y1 = a.y.max(b.y);
        let x2 = (a.x + a.width).min(b.x + b.width);
        let y2 = (a.y + a.height).min(b.y + b.height);
        if x2 <= x1 || y2 <= y1 {
            None
        } else {
            Some(Rect {
                x: x1,
                y: y1,
                width: x2 - x1,
                height: y2 - y1,
            })
        }
    }
    struct Deferred<'a> {
        z: i32,
        b: &'a LayoutBox,
        opacity: f32,
        tx: f32,
        ty: f32,
        composed: feather_css::Affine2,
        clip: Option<Rect>,
    }
    #[allow(clippy::too_many_arguments)]
    fn walk<'a>(
        b: &'a LayoutBox,
        images: &HashMap<u32, Arc<ImageData>>,
        list: &mut PaintList,
        inherited_opacity: f32,
        inherited_tx: f32,
        inherited_ty: f32,
        inherited_affine: feather_css::Affine2,
        clip: Option<Rect>,
        is_root: bool,
        deferred: &mut Vec<Deferred<'a>>,
        boundary: bool,
    ) {
        let opacity = inherited_opacity * b.opacity.clamp(0.0, 1.0);
        // Fully transparent subtrees paint nothing (opacity:0 menus,
        // closed dropdowns): skip the entire subtree. Children still
        // multiply to 0 — correct per spec (opacity forms a group).
        // visibility:hidden + opacity:0 together also prune (closed
        // mobile menus whose text was lifted into an ancestor run —
        // CSS2.1 visible-descendant re-show is handled at layout).
        if opacity <= 0.0 {
            return;
        }
        if !b.visible && inherited_opacity <= 0.0 {
            return;
        }
        // A9: pure translations keep the historical bounds-translation
        // path byte-identical. Any scale/rotate/skew component (own or
        // inherited) switches this subtree to one composed affine
        // wrapping each op in local space (see `Transformed`).
        let own = b.transform;
        let composed = inherited_affine.mul(own);
        let subtree_affine = !is_pure_translation(&composed);
        let tx = if subtree_affine {
            0.0
        } else {
            inherited_tx + own.e
        };
        let ty = if subtree_affine {
            0.0
        } else {
            inherited_ty + own.f
        };
        let prect = Rect {
            x: b.rect.x + tx,
            y: b.rect.y + ty,
            width: b.rect.width,
            height: b.rect.height,
        };
        let lrect = b.rect;
        let orect = if subtree_affine { lrect } else { prect };
        let emit = |list: &mut PaintList, op: PaintOp, damage: Rect| {
            if subtree_affine {
                list.damage = union_rect(list.damage, affine_bounds(damage, &composed));
                list.ops.push(PaintOp::Transformed {
                    affine: composed,
                    op: Box::new(op),
                });
            } else {
                list.damage = union_rect(list.damage, damage);
                list.ops.push(op);
            }
        };
        if b.visible {
            if let Some(shadow) = b.box_shadow {
                let color = with_opacity(shadow.color, opacity);
                if color.a > 0 {
                    let blur = shadow.blur_radius.max(0.0);
                    let damage_rect = Rect {
                        x: orect.x + shadow.offset_x - shadow.spread_radius - blur,
                        y: orect.y + shadow.offset_y - shadow.spread_radius - blur,
                        width: (orect.width + shadow.spread_radius * 2.0 + blur * 2.0).max(0.0),
                        height: (orect.height + shadow.spread_radius * 2.0 + blur * 2.0).max(0.0),
                    };
                    emit(
                        list,
                        PaintOp::BoxShadow {
                            rect: orect,
                            offset_x: shadow.offset_x,
                            offset_y: shadow.offset_y,
                            blur_radius: blur,
                            spread_radius: shadow.spread_radius,
                            color,
                        },
                        damage_rect,
                    );
                }
            }
            if b.background.a > 0 {
                let color = with_opacity(b.background, opacity);
                if color.a > 0 {
                    let target = match (subtree_affine, clip) {
                        (false, Some(c)) => intersect_rect(orect, c),
                        _ => Some(orect),
                    };
                    if let Some(r) = target {
                        let rad = b.border_radius.min(r.width * 0.5).min(r.height * 0.5);
                        if rad >= 1.5 {
                            let bands = rad.ceil() as i32;
                            // Middle body.
                            let mid = Rect {
                                x: r.x,
                                y: r.y + rad,
                                width: r.width,
                                height: (r.height - rad * 2.0).max(0.0),
                            };
                            if mid.height > 0.0 {
                                emit(list, PaintOp::FillRect { rect: mid, color }, mid);
                            }
                            // Top/bottom rounded scanline strips.
                            for k in 0..bands {
                                let dy = rad - (k as f32 + 0.5);
                                let inset = (rad - (rad * rad - dy * dy).max(0.0).sqrt()).max(0.0);
                                let w = (r.width - inset * 2.0).max(0.0);
                                if w <= 0.0 {
                                    continue;
                                }
                                let top_strip = Rect {
                                    x: r.x + inset,
                                    y: r.y + k as f32,
                                    width: w,
                                    height: 1.0,
                                };
                                let bot_strip = Rect {
                                    x: r.x + inset,
                                    y: r.y + r.height - (k as f32 + 1.0),
                                    width: w,
                                    height: 1.0,
                                };
                                emit(
                                    list,
                                    PaintOp::FillRect {
                                        rect: top_strip,
                                        color,
                                    },
                                    top_strip,
                                );
                                emit(
                                    list,
                                    PaintOp::FillRect {
                                        rect: bot_strip,
                                        color,
                                    },
                                    bot_strip,
                                );
                            }
                        } else {
                            emit(list, PaintOp::FillRect { rect: r, color }, r);
                        }
                    }
                }
            }
            let any_border =
                b.border.0 > 0.0 || b.border.1 > 0.0 || b.border.2 > 0.0 || b.border.3 > 0.0;
            if any_border {
                let colors = (
                    with_opacity(b.border_color.0, opacity),
                    with_opacity(b.border_color.1, opacity),
                    with_opacity(b.border_color.2, opacity),
                    with_opacity(b.border_color.3, opacity),
                );
                let rad = b
                    .border_radius
                    .min(orect.width * 0.5)
                    .min(orect.height * 0.5);
                if rad >= 1.5 {
                    emit(
                        list,
                        PaintOp::RoundedBorder {
                            rect: orect,
                            widths: b.border,
                            colors,
                            radius: rad,
                        },
                        orect,
                    );
                } else {
                    emit(
                        list,
                        PaintOp::Border {
                            rect: orect,
                            widths: b.border,
                            colors,
                        },
                        orect,
                    );
                }
            }
            // Image content: `<img>`/`<picture>` replaced content and
            // CSS `background-image` share the engine's images map
            // (keyed by node). Emitted once, over the background fill
            // and under borders/content — the rasterizer stretches to
            // the border box (forgiving default; cover/contain
            // refinements land with the background-position leg).
            if let Some(src) = images.get(&b.node) {
                emit(
                    list,
                    PaintOp::Image {
                        rect: orect,
                        src: Arc::clone(src),
                        opacity,
                    },
                    orect,
                );
            }
            if b.kind == BoxKind::Text && !b.text.is_empty() {
                let visible_in_clip = match (subtree_affine, clip) {
                    (false, Some(c)) => intersect_rect(orect, c).is_some(),
                    _ => true,
                };
                if visible_in_clip {
                    let color = with_opacity(b.color, opacity);
                    if color.a > 0 {
                        let half_leading = ((orect.height - b.font_size) * 0.5).max(0.0);
                        let text_y = orect.y + half_leading;
                        emit(
                            list,
                            PaintOp::TextRun {
                                x: orect.x,
                                y: text_y,
                                text: b.text.clone(),
                                color,
                                font_size: b.font_size,
                                bold: b.bold,
                            },
                            orect,
                        );
                        if b.underline {
                            let ul = Rect {
                                x: orect.x,
                                y: text_y + b.font_size,
                                width: orect.width,
                                height: 1.0,
                            };
                            emit(list, PaintOp::FillRect { rect: ul, color }, ul);
                        }
                        if b.line_through {
                            let lt = Rect {
                                x: orect.x,
                                y: orect.y + b.font_size * 0.55,
                                width: orect.width,
                                height: 1.0,
                            };
                            emit(list, PaintOp::FillRect { rect: lt, color }, lt);
                        }
                    }
                }
            }
        }
        let next_clip = if b.overflow_hidden && !subtree_affine && !is_root {
            if b.rect.width <= 2.0 || b.rect.height <= 2.0 {
                return;
            }
            let empty = Rect {
                x: 0.0,
                y: 0.0,
                width: 0.0,
                height: 0.0,
            };
            match clip {
                Some(c) => Some(intersect_rect(c, orect).unwrap_or(empty)),
                None => Some(orect),
            }
        } else {
            clip
        };
        if let Some(c) = next_clip {
            if c.width <= 0.0 || c.height <= 0.0 {
                return;
            }
        }
        if b.kind != BoxKind::Text {
            for child in &b.children {
                let cz = child.z_index.unwrap_or(0);
                if cz != 0 {
                    deferred.push(Deferred {
                        z: cz,
                        b: child,
                        opacity,
                        tx,
                        ty,
                        composed,
                        clip: next_clip,
                    });
                } else {
                    walk(
                        child,
                        images,
                        list,
                        opacity,
                        tx,
                        ty,
                        composed,
                        next_clip,
                        false,
                        deferred,
                        false,
                    );
                }
            }
        }
        if boundary {
            deferred.sort_by_key(|d| d.z);
            for d in deferred.drain(..) {
                let mut inner = Vec::new();
                walk(
                    d.b,
                    images,
                    list,
                    d.opacity,
                    d.tx,
                    d.ty,
                    d.composed,
                    d.clip,
                    false,
                    &mut inner,
                    true,
                );
            }
        }
    }
    let mut deferred = Vec::new();
    walk(
        root,
        images,
        &mut list,
        1.0,
        0.0,
        0.0,
        feather_css::Affine2::IDENTITY,
        None,
        true,
        &mut deferred,
        true,
    );
    list
}

/// Shift every op (and the damage rect) by `(dx, dy)`: hosts call this
/// with `(0, -scroll_y)` so touch scroll moves the painted page.
///
/// Lane 51 (A8/X3, FR-X2 lossless): mutate the owned ops in place.
/// The previous rebuild allocated a fresh `Vec<PaintOp>`
/// (`Vec::with_capacity`) and moved/rebuilt every op on every
/// scroll/zoom re-render — `scaled` then `translated` runs twice per
/// `render_offscreen`/PDF print. In-place field updates are
/// byte-identical (same f32 arithmetic in the same order; the boxed
/// inner op of `Transformed` is untouched, only its outer affine is
/// precomposed). No public API change.
pub fn translated(mut list: PaintList, dx: f32, dy: f32) -> PaintList {
    if dx == 0.0 && dy == 0.0 {
        return list;
    }
    fn shift_in_place(rect: &mut Rect, dx: f32, dy: f32) {
        rect.x += dx;
        rect.y += dy;
    }
    for op in &mut list.ops {
        match op {
            PaintOp::FillRect { rect, .. } => shift_in_place(rect, dx, dy),
            PaintOp::Border { rect, .. } | PaintOp::RoundedBorder { rect, .. } => {
                shift_in_place(rect, dx, dy)
            }
            PaintOp::BoxShadow { rect, .. } => shift_in_place(rect, dx, dy),
            PaintOp::Image { rect, .. } => shift_in_place(rect, dx, dy),
            PaintOp::TextRun { x, y, .. } => {
                *x += dx;
                *y += dy;
            }
            // A9: scroll shifts device space — precompose into affine.
            PaintOp::Transformed { affine, .. } => {
                *affine = feather_css::Affine2::translate(dx, dy).mul(*affine);
            }
        }
    }
    shift_in_place(&mut list.damage, dx, dy);
    list
}

/// Scale every op (and the damage rect) about the origin by `scale`
/// (D6 zoom leg, FR-D5): rects/positions/font sizes/border widths/
/// shadow params grow linearly, so a zoomed page re-rasterizes bigger
/// instead of the host merely upscaling pixels. Zoom 1.0 and
/// non-finite/zero scales are the identity (no behavior change).
///
/// Lane 51 (A8/X3, FR-X2 lossless): mutate the owned ops in place
/// (see [`translated`]) — same f32 arithmetic, no fresh `Vec` and no
/// per-op rebuild; `TextRun.text`/`Image.src` allocations are not
/// touched at all (the old rebuild moved them, never cloned them).
pub fn scaled(mut list: PaintList, scale: f32) -> PaintList {
    if scale == 1.0 || !scale.is_finite() || scale <= 0.0 {
        return list;
    }
    fn scale_rect_in_place(rect: &mut Rect, s: f32) {
        rect.x *= s;
        rect.y *= s;
        rect.width *= s;
        rect.height *= s;
    }
    for op in &mut list.ops {
        match op {
            PaintOp::FillRect { rect, .. } => scale_rect_in_place(rect, scale),
            PaintOp::Border { rect, widths, .. } => {
                scale_rect_in_place(rect, scale);
                widths.0 *= scale;
                widths.1 *= scale;
                widths.2 *= scale;
                widths.3 *= scale;
            }
            PaintOp::RoundedBorder {
                rect,
                widths,
                radius,
                ..
            } => {
                scale_rect_in_place(rect, scale);
                widths.0 *= scale;
                widths.1 *= scale;
                widths.2 *= scale;
                widths.3 *= scale;
                *radius *= scale;
            }
            PaintOp::BoxShadow {
                rect,
                offset_x,
                offset_y,
                blur_radius,
                spread_radius,
                ..
            } => {
                scale_rect_in_place(rect, scale);
                *offset_x *= scale;
                *offset_y *= scale;
                *blur_radius *= scale;
                *spread_radius *= scale;
            }
            PaintOp::Image { rect, .. } => scale_rect_in_place(rect, scale),
            PaintOp::TextRun {
                x, y, font_size, ..
            } => {
                *x *= scale;
                *y *= scale;
                *font_size *= scale;
            }
            PaintOp::Transformed { affine, .. } => {
                *affine = feather_css::Affine2::scale(scale, scale).mul(*affine);
            }
        }
    }
    scale_rect_in_place(&mut list.damage, scale);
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
            PaintOp::Border {
                rect,
                widths,
                colors,
            } => {
                draw_border(&mut pixels, w, h, *rect, *widths, *colors);
            }
            PaintOp::RoundedBorder {
                rect,
                widths,
                colors,
                radius,
            } => {
                draw_rounded_border(&mut pixels, w, h, *rect, *widths, *colors, *radius);
            }
            PaintOp::BoxShadow {
                rect,
                offset_x,
                offset_y,
                blur_radius,
                spread_radius,
                color,
            } => {
                draw_box_shadow(
                    &mut pixels,
                    w,
                    h,
                    *rect,
                    *offset_x,
                    *offset_y,
                    *blur_radius,
                    *spread_radius,
                    *color,
                );
            }
            PaintOp::Image { rect, src, opacity } => {
                draw_image(&mut pixels, w, h, *rect, src, *opacity);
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
            PaintOp::Transformed { affine, op } => {
                draw_transformed(&mut pixels, w, h, *affine, op);
            }
        }
    }
    let mut out: Vec<u8> = vec![0; w.saturating_mul(h).saturating_mul(4)];
    for (dst, p) in out.chunks_exact_mut(4).zip(pixels.iter()) {
        dst.copy_from_slice(&p.to_be_bytes());
    }
    out
}

/// Local-space bounds an op can paint into (device hull clipped before
/// inverse sampling); `None` for zero-area text/image extents that
/// still need checking at pixel level.
fn op_local_bounds(op: &PaintOp) -> Rect {
    match op {
        PaintOp::FillRect { rect, .. }
        | PaintOp::Border { rect, .. }
        | PaintOp::RoundedBorder { rect, .. }
        | PaintOp::Image { rect, .. } => *rect,
        PaintOp::BoxShadow {
            rect,
            offset_x,
            offset_y,
            blur_radius,
            spread_radius,
            ..
        } => Rect {
            x: rect.x + offset_x - spread_radius - blur_radius,
            y: rect.y + offset_y - spread_radius - blur_radius,
            width: (rect.width + spread_radius * 2.0 + blur_radius * 2.0).max(0.0),
            height: (rect.height + spread_radius * 2.0 + blur_radius * 2.0).max(0.0),
        },
        PaintOp::TextRun {
            x,
            y,
            text,
            font_size,
            bold,
            ..
        } => {
            // Generous: every glyph advances; ink can sit left of `x`
            // (negative xmin), so pad by one em on the left.
            // Lane 41: advance-only sum — identical value/order to
            // summing `glyph(..).advance`, but no mask raster/cache
            // probe per char on this bounds-only path.
            let width = feather_text::advance_width(text, *font_size, *bold);
            Rect {
                x: x - font_size,
                y: *y,
                width: width + font_size,
                height: font_size.max(1.0),
            }
        }
        PaintOp::Transformed { .. } => Rect {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
        },
    }
}

/// A9 affine rasterization by inverse sampling: render the wrapped op
/// into a small local buffer at its natural size, then blit each device
/// pixel through the inverse affine (nearest local texel, source-over).
/// Singular/non-finite/oversized affines paint nothing (no panic).
#[allow(clippy::too_many_lines)]
fn draw_transformed(
    pixels: &mut [u32],
    buffer_w: usize,
    buffer_h: usize,
    affine: feather_css::Affine2,
    op: &PaintOp,
) {
    let Some(inv) = affine.inverted() else {
        return;
    };
    if matches!(op, PaintOp::Transformed { .. }) {
        return;
    }
    // Local buffer covers the op's local bounds at 1:1.
    let lb = op_local_bounds(op);
    if !lb.x.is_finite()
        || !lb.y.is_finite()
        || !lb.width.is_finite()
        || !lb.height.is_finite()
        || lb.width <= 0.0
        || lb.height <= 0.0
    {
        return;
    }
    const MAX_LOCAL_SIDE: i64 = 4096;
    let lw = lb.width.ceil() as i64;
    let lh = lb.height.ceil() as i64;
    if lw <= 0 || lh <= 0 || lw > MAX_LOCAL_SIDE || lh > MAX_LOCAL_SIDE {
        return;
    }
    let (lw_usize, lh_usize) = (lw as usize, lh as usize);
    let mut local_pixels: Vec<u32> = vec![0; lw_usize.saturating_mul(lh_usize)];
    let origin_x = lb.x;
    let origin_y = lb.y;
    // Render op shifted so local bounds start at (0,0). Borrow the
    // source op instead of cloning it whole: Copy payloads (rects,
    // colors, floats) move out by value and only the owned fields
    // that the shifted op actually needs (TextRun String, Image Arc)
    // are cloned — one shallow clone instead of a full deep clone
    // plus a discarded duplicate.
    let shifted_op = match op {
        PaintOp::FillRect { rect, color } => PaintOp::FillRect {
            rect: Rect {
                x: rect.x - origin_x,
                y: rect.y - origin_y,
                ..*rect
            },
            color: *color,
        },
        PaintOp::Border {
            rect,
            widths,
            colors,
        } => PaintOp::Border {
            rect: Rect {
                x: rect.x - origin_x,
                y: rect.y - origin_y,
                ..*rect
            },
            widths: *widths,
            colors: *colors,
        },
        PaintOp::RoundedBorder {
            rect,
            widths,
            colors,
            radius,
        } => PaintOp::RoundedBorder {
            rect: Rect {
                x: rect.x - origin_x,
                y: rect.y - origin_y,
                ..*rect
            },
            widths: *widths,
            colors: *colors,
            radius: *radius,
        },
        PaintOp::BoxShadow {
            rect,
            offset_x,
            offset_y,
            blur_radius,
            spread_radius,
            color,
        } => PaintOp::BoxShadow {
            rect: Rect {
                x: rect.x - origin_x,
                y: rect.y - origin_y,
                ..*rect
            },
            offset_x: *offset_x,
            offset_y: *offset_y,
            blur_radius: *blur_radius,
            spread_radius: *spread_radius,
            color: *color,
        },
        PaintOp::Image { rect, src, opacity } => PaintOp::Image {
            rect: Rect {
                x: rect.x - origin_x,
                y: rect.y - origin_y,
                ..*rect
            },
            src: Arc::clone(src),
            opacity: *opacity,
        },
        PaintOp::TextRun {
            x,
            y,
            text,
            color,
            font_size,
            bold,
        } => PaintOp::TextRun {
            x: x - origin_x,
            y: y - origin_y,
            text: text.clone(),
            color: *color,
            font_size: *font_size,
            bold: *bold,
        },
        PaintOp::Transformed { .. } => return,
    };
    let local_list = PaintList {
        ops: vec![shifted_op],
        damage: Rect {
            x: 0.0,
            y: 0.0,
            width: lb.width,
            height: lb.height,
        },
    };
    let w32 = u32::try_from(lw_usize).unwrap_or(u32::MAX);
    let h32 = u32::try_from(lh_usize).unwrap_or(u32::MAX);
    let rgba = rasterize_with_background(
        &local_list,
        w32,
        h32,
        Color {
            r: 0,
            g: 0,
            b: 0,
            a: 0,
        },
    );
    if rgba.len() != lw_usize.saturating_mul(lh_usize).saturating_mul(4) {
        return;
    }
    for (i, px) in local_pixels.iter_mut().enumerate() {
        let si = i * 4;
        let Some(chunk) = rgba.get(si..si + 4) else {
            return;
        };
        *px = pack_rgba(Color {
            r: chunk[0],
            g: chunk[1],
            b: chunk[2],
            a: chunk[3],
        });
    }
    // Device hull of the local bounds, clipped to the buffer.
    let corners = [
        affine.apply(lb.x, lb.y),
        affine.apply(lb.x + lb.width, lb.y),
        affine.apply(lb.x, lb.y + lb.height),
        affine.apply(lb.x + lb.width, lb.y + lb.height),
    ];
    if corners.iter().any(|c| !c.0.is_finite() || !c.1.is_finite()) {
        return;
    }
    let dx1 = corners.iter().map(|c| c.0).fold(f32::INFINITY, f32::min);
    let dy1 = corners.iter().map(|c| c.1).fold(f32::INFINITY, f32::min);
    let dx2 = corners
        .iter()
        .map(|c| c.0)
        .fold(f32::NEG_INFINITY, f32::max);
    let dy2 = corners
        .iter()
        .map(|c| c.1)
        .fold(f32::NEG_INFINITY, f32::max);
    let x0 = dx1.floor().max(0.0) as i64;
    let y0 = dy1.floor().max(0.0) as i64;
    let x1 = dx2.ceil().min(buffer_w as f32) as i64;
    let y1 = dy2.ceil().min(buffer_h as f32) as i64;
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    for y in y0..y1 {
        // Lane 42 (FR-A9/FR-X2 lossless): slice this device row's
        // visible segment once and walk it left-to-right in place
        // instead of per-pixel `get_mut(idx)`; inverse sampling,
        // the local-bounds reject, `a==0` skip, and blend order are
        // unchanged (row-major).
        let row_off = (y as usize)
            .saturating_mul(buffer_w)
            .saturating_add(x0 as usize);
        let row_len = (x1 - x0) as usize;
        let Some(row) = pixels.get_mut(row_off..row_off.saturating_add(row_len)) else {
            continue;
        };
        for (dst, x) in row.iter_mut().zip(x0..x1) {
            let (lx, ly) = inv.apply(x as f32 + 0.5, y as f32 + 0.5);
            let sx = (lx - origin_x).floor() as i64;
            let sy = (ly - origin_y).floor() as i64;
            if sx < 0 || sy < 0 || sx >= lw || sy >= lh {
                continue;
            }
            let sidx = (sy as usize)
                .saturating_mul(lw_usize)
                .saturating_add(sx as usize);
            let Some(&src_px) = local_pixels.get(sidx) else {
                continue;
            };
            let (r, g, b, a) = unpack_rgba(src_px);
            if a == 0 {
                continue;
            }
            *dst = blend_over(*dst, Color { r, g, b, a });
        }
    }
}

/// Blit a decoded image into `rect` with nearest-neighbor scaling and
/// source-over alpha (P0; opacity multiplies source alpha).
fn draw_image(
    pixels: &mut [u32],
    buffer_w: usize,
    buffer_h: usize,
    rect: Rect,
    src: &ImageData,
    opacity: f32,
) {
    if buffer_w == 0 || buffer_h == 0 || src.width == 0 || src.height == 0 {
        return;
    }
    if rect.width <= 0.0
        || rect.height <= 0.0
        || !rect.width.is_finite()
        || !rect.height.is_finite()
    {
        return;
    }
    let op = opacity.clamp(0.0, 1.0);
    let x0 = rect.x.floor().max(0.0) as i64;
    let y0 = rect.y.floor().max(0.0) as i64;
    let x1 = (rect.x + rect.width).ceil().min(buffer_w as f32) as i64;
    let y1 = (rect.y + rect.height).ceil().min(buffer_h as f32) as i64;
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    for y in y0..y1 {
        // Lane 42 (FR-A6/FR-X2 lossless): hoist the per-row source
        // offsets once, and iterate this row's visible segment in
        // place via `get_mut(row range)` instead of per-pixel
        // bounds checks + `get_mut(idx)`. Same nearest-neighbor
        // sampling, same opacity rounding, same blend order
        // (row-major, left-to-right); clipped by x0..x1/y0..y1 above.
        let v = ((y as f32 + 0.5 - rect.y) / rect.height).clamp(0.0, 0.999_999);
        let sy = ((v * src.height as f32) as usize).min(src.height as usize - 1);
        let row_off = (y as usize).saturating_mul(buffer_w) + x0 as usize;
        let row_len = (x1 - x0) as usize;
        let Some(row) = pixels.get_mut(row_off..row_off.saturating_add(row_len)) else {
            continue;
        };
        let src_row = (sy * src.width as usize) * 4;
        for (dst, x) in row.iter_mut().zip(x0..x1) {
            let u = ((x as f32 + 0.5 - rect.x) / rect.width).clamp(0.0, 0.999_999);
            let sx = ((u * src.width as f32) as usize).min(src.width as usize - 1);
            let si = src_row.saturating_add(sx * 4);
            let Some(px) = src.rgba.get(si..si.saturating_add(4)) else {
                continue;
            };
            let a = ((px[3] as f32) * op).round().clamp(0.0, 255.0) as u8;
            if a == 0 {
                continue;
            }
            let color = Color {
                r: px[0],
                g: px[1],
                b: px[2],
                a,
            };
            *dst = blend_over(*dst, color);
        }
    }
}

fn fill_rect(pixels: &mut [u32], buffer_w: usize, buffer_h: usize, rect: Rect, color: Color) {
    if buffer_w == 0 || buffer_h == 0 || color.a == 0 {
        return;
    }
    if rect.width <= 0.0 || rect.height <= 0.0 {
        return;
    }
    let x0 = rect.x.floor().max(0.0) as i64;
    let y0 = rect.y.floor().max(0.0) as i64;
    let x1 = (rect.x + rect.width).ceil().min(buffer_w as f32) as i64;
    let y1 = (rect.y + rect.height).ceil().min(buffer_h as f32) as i64;
    if x1 < 0 || y1 < 0 || x0 >= buffer_w as i64 || y0 >= buffer_h as i64 {
        return;
    }
    let x0 = x0.max(0);
    let y0 = y0.max(0);
    for y in y0..y1 {
        let row_start = (y as usize) * buffer_w + x0 as usize;
        let Some(row) = pixels.get_mut(row_start..row_start + (x1 - x0) as usize) else {
            continue;
        };
        if color.a == 255 {
            row.fill(pack_rgba(color));
        } else {
            for dst in row.iter_mut() {
                *dst = blend_over(*dst, color);
            }
        }
    }
}

fn sd_rounded_box(px: f32, py: f32, hw: f32, hh: f32, r: f32) -> f32 {
    let qx = px.abs() - hw + r;
    let qy = py.abs() - hh + r;
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    let inside = qx.max(qy).min(0.0);
    outside + inside - r
}

fn draw_rounded_border(
    pixels: &mut [u32],
    buffer_w: usize,
    buffer_h: usize,
    rect: Rect,
    widths: (f32, f32, f32, f32),
    colors: (Color, Color, Color, Color),
    radius: f32,
) {
    if buffer_w == 0 || buffer_h == 0 || rect.width <= 0.0 || rect.height <= 0.0 {
        return;
    }
    let hw = rect.width * 0.5;
    let hh = rect.height * 0.5;
    let r = radius.clamp(0.0, hw.min(hh));
    let (wt, wr, wb, wl) = widths;
    let max_w = wt.max(wr).max(wb).max(wl);
    if max_w <= 0.0 {
        return;
    }
    let cx = rect.x + hw;
    let cy = rect.y + hh;
    let inner_hw = (hw - (wl + wr) * 0.5).max(0.0);
    let inner_hh = (hh - (wt + wb) * 0.5).max(0.0);
    let inner_cx = rect.x + wl + (rect.width - wl - wr) * 0.5;
    let inner_cy = rect.y + wt + (rect.height - wt - wb) * 0.5;
    let inner_r = (r - max_w).max(0.0);
    let x0 = (rect.x.floor() - 1.0).max(0.0) as i64;
    let y0 = (rect.y.floor() - 1.0).max(0.0) as i64;
    let x1 = ((rect.x + rect.width).ceil() + 1.0).min(buffer_w as f32) as i64;
    let y1 = ((rect.y + rect.height).ceil() + 1.0).min(buffer_h as f32) as i64;
    for y in y0..y1 {
        let py = y as f32 + 0.5;
        let dy_out = py - cy;
        let dy_in = py - inner_cy;
        // Skip interior scanlines well away from top/bottom border bands.
        let in_vert_band = (dy_out.abs() >= hh - r - 1.5)
            || (dy_out < 0.0 && dy_out.abs() >= hh - wt - 1.5)
            || (dy_out >= 0.0 && dy_out.abs() >= hh - wb - 1.5);
        for x in x0..x1 {
            let px = x as f32 + 0.5;
            let dx_out = px - cx;
            if !in_vert_band && dx_out.abs() < hw - max_w - 1.5 {
                continue;
            }
            let d_out = sd_rounded_box(dx_out, dy_out, hw, hh, r);
            if d_out > 0.5 {
                continue;
            }
            let d_in = sd_rounded_box(px - inner_cx, dy_in, inner_hw, inner_hh, inner_r);
            if d_in < -0.5 {
                continue;
            }
            let cov = (0.5 - d_out).clamp(0.0, 1.0) * (d_in + 0.5).clamp(0.0, 1.0);
            if cov <= 0.0 {
                continue;
            }
            let color = if dy_out.abs() / hh.max(1.0) >= dx_out.abs() / hw.max(1.0) {
                if dy_out < 0.0 {
                    colors.0
                } else {
                    colors.2
                }
            } else if dx_out < 0.0 {
                colors.3
            } else {
                colors.1
            };
            if color.a == 0 {
                continue;
            }
            let blended = Color {
                r: color.r,
                g: color.g,
                b: color.b,
                a: (f32::from(color.a) * cov).round().clamp(0.0, 255.0) as u8,
            };
            if blended.a == 0 {
                continue;
            }
            let idx = (y as usize) * buffer_w + (x as usize);
            if let Some(dst) = pixels.get_mut(idx) {
                *dst = blend_over(*dst, blended);
            }
        }
    }
}

fn draw_border(
    pixels: &mut [u32],
    buffer_w: usize,
    buffer_h: usize,
    rect: Rect,
    widths: (f32, f32, f32, f32),
    colors: (Color, Color, Color, Color),
) {
    let (top, right, bottom, left) = widths;
    let (ct, cr, cb, cl) = colors;
    if top > 0.0 && ct.a > 0 {
        fill_rect(
            pixels,
            buffer_w,
            buffer_h,
            Rect {
                x: rect.x,
                y: rect.y,
                width: rect.width,
                height: top,
            },
            ct,
        );
    }
    if bottom > 0.0 && cb.a > 0 {
        fill_rect(
            pixels,
            buffer_w,
            buffer_h,
            Rect {
                x: rect.x,
                y: rect.y + rect.height - bottom,
                width: rect.width,
                height: bottom,
            },
            cb,
        );
    }
    let mid_y = rect.y + top;
    let mid_h = rect.height - top - bottom;
    if mid_h > 0.0 {
        if left > 0.0 && cl.a > 0 {
            fill_rect(
                pixels,
                buffer_w,
                buffer_h,
                Rect {
                    x: rect.x,
                    y: mid_y,
                    width: left,
                    height: mid_h,
                },
                cl,
            );
        }
        if right > 0.0 && cr.a > 0 {
            fill_rect(
                pixels,
                buffer_w,
                buffer_h,
                Rect {
                    x: rect.x + rect.width - right,
                    y: mid_y,
                    width: right,
                    height: mid_h,
                },
                cr,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_box_shadow(
    pixels: &mut [u32],
    buffer_w: usize,
    buffer_h: usize,
    rect: Rect,
    offset_x: f32,
    offset_y: f32,
    blur_radius: f32,
    spread_radius: f32,
    color: Color,
) {
    if buffer_w == 0 || buffer_h == 0 || color.a == 0 {
        return;
    }
    let sx0 = rect.x + offset_x - spread_radius;
    let sy0 = rect.y + offset_y - spread_radius;
    let sx1 = sx0 + rect.width + spread_radius * 2.0;
    let sy1 = sy0 + rect.height + spread_radius * 2.0;
    if sx1 <= sx0 || sy1 <= sy0 {
        return;
    }
    let blur = blur_radius.max(0.0);
    let pad = blur.ceil();
    let bx0 = (sx0 - pad).floor().max(0.0) as i64;
    let by0 = (sy0 - pad).floor().max(0.0) as i64;
    let bx1 = (sx1 + pad).ceil().min(buffer_w as f32) as i64;
    let by1 = (sy1 + pad).ceil().min(buffer_h as f32) as i64;
    if bx0 >= bx1 || by0 >= by1 {
        return;
    }
    for y in by0..by1 {
        // Lane 42 (FR-A8/FR-X2 lossless): slice this row's visible
        // segment once and walk it left-to-right in place instead
        // of per-pixel `get_mut(idx)`; coverage/alpha math, the
        // `coverage<=0`/`alpha==0` skips, and blend order are
        // unchanged (row-major). The range is clipped to the
        // buffer above, so rotation/shear hull padding is intact.
        let row_off = (y as usize).saturating_mul(buffer_w) + bx0 as usize;
        let row_len = (bx1 - bx0) as usize;
        let Some(row) = pixels.get_mut(row_off..row_off.saturating_add(row_len)) else {
            continue;
        };
        for (dst, x) in row.iter_mut().zip(bx0..bx1) {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let coverage = if blur <= 0.0 {
                if px >= sx0 && px <= sx1 && py >= sy0 && py <= sy1 {
                    1.0
                } else {
                    0.0
                }
            } else {
                let dx = if px < sx0 {
                    sx0 - px
                } else if px > sx1 {
                    px - sx1
                } else {
                    0.0
                };
                let dy = if py < sy0 {
                    sy0 - py
                } else if py > sy1 {
                    py - sy1
                } else {
                    0.0
                };
                let dist = (dx * dx + dy * dy).sqrt();
                ((blur - dist) / blur).clamp(0.0, 1.0)
            };
            if coverage <= 0.0 {
                continue;
            }
            let alpha = ((color.a as f32) * coverage).round().clamp(0.0, 255.0) as u8;
            if alpha == 0 {
                continue;
            }
            let src = Color { a: alpha, ..color };
            *dst = blend_over(*dst, src);
        }
    }
}

/// Rasterize real fontdue glyph alpha masks tinted with `color`
/// (A6-LTR). Baseline sits 0.8em below the line-box top; masks blit with
/// integer source-over alpha.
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
    if color.a == 0 || text.is_empty() || !font_size.is_finite() || font_size <= 0.0 {
        return;
    }
    let baseline = y + font_size * 0.8;
    let mut cursor = x;
    for ch in text.chars() {
        let g = feather_text::glyph(ch, font_size, bold);
        if g.width > 0 && g.height > 0 {
            let gx = cursor.round() as i64 + g.xmin as i64;
            let gy = baseline.round() as i64 - (g.ymin as i64 + g.height as i64);
            // Lane 41 (FR-A5/FR-X2 lossless): clip the glyph rect to
            // the buffer once, then slice each visible row-segment
            // and iterate it in place — replaces per-pixel bounds
            // checks + `get_mut` indexing. Same pixels, same blend
            // order: row-major, left-to-right, mask==0 and a==0
            // still skip, clipped pixels never painted.
            let row0 = gy.max(0);
            let row1 = gy.saturating_add(g.height as i64).min(buffer_h as i64);
            let col0 = gx.max(0);
            let col1 = gx.saturating_add(g.width as i64).min(buffer_w as i64);
            if row0 < row1 && col0 < col1 {
                for py in row0..row1 {
                    let mask_row = (py - gy) as usize;
                    let col_off = (col0 - gx) as usize;
                    let row_start = (py as usize) * buffer_w + col0 as usize;
                    let row_len = (col1 - col0) as usize;
                    let Some(row) = pixels.get_mut(row_start..row_start + row_len) else {
                        continue;
                    };
                    let masks = &g.alpha
                        [mask_row * g.width + col_off..mask_row * g.width + col_off + row_len];
                    for (dst, &mask) in row.iter_mut().zip(masks.iter()) {
                        if mask == 0 {
                            continue;
                        }
                        let a = ((color.a as u32 * mask as u32 + 127) / 255).min(255) as u8;
                        if a == 0 {
                            continue;
                        }
                        *dst = blend_over(*dst, Color { a, ..color });
                    }
                }
            }
        }
        cursor += g.advance;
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
    fn translated_shifts_ops_and_damage() {
        let list = PaintList {
            ops: vec![
                PaintOp::FillRect {
                    rect: Rect {
                        x: 1.0,
                        y: 2.0,
                        width: 3.0,
                        height: 4.0,
                    },
                    color: Color::rgb(255, 0, 0),
                },
                PaintOp::TextRun {
                    x: 5.0,
                    y: 6.0,
                    text: "Hi".into(),
                    color: Color::rgb(0, 0, 0),
                    font_size: 16.0,
                    bold: true,
                },
            ],
            damage: Rect {
                x: 0.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            },
        };
        let moved = translated(list, 0.0, -2.0);
        assert!(matches!(moved.ops[0], PaintOp::FillRect { rect, .. } if rect.y == 0.0));
        assert!(matches!(moved.ops[1], PaintOp::TextRun { y, .. } if y == 4.0));
        assert_eq!(moved.damage.y, -2.0);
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

    #[test]
    fn border_draws_each_side() {
        let list = PaintList {
            ops: vec![PaintOp::Border {
                rect: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 10.0,
                    height: 10.0,
                },
                widths: (2.0, 2.0, 2.0, 2.0),
                colors: (
                    Color::rgb(255, 0, 0),
                    Color::rgb(0, 255, 0),
                    Color::rgb(0, 0, 255),
                    Color::rgb(255, 255, 0),
                ),
            }],
            damage: Rect {
                x: 0.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            },
        };
        let rgba = rasterize_with_background(&list, 10, 10, Color::rgb(255, 255, 255));
        assert_eq!(&rgba[0..4], &[255, 0, 0, 255]);
        let bottom_left_idx = 9 * 10 * 4;
        assert_eq!(
            &rgba[bottom_left_idx..bottom_left_idx + 4],
            &[0, 0, 255, 255]
        );
    }

    #[test]
    fn a9_transformed_box_paints_at_translated_bounds() {
        // LayoutBox literal needs the full field set (A9 fields included).
        let mut child = LayoutBox {
            kind: BoxKind::Block,
            rect: Rect {
                x: 0.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            },
            children: Vec::new(),
            node: 7,
            text: String::new(),
            margin: (0.0, 0.0, 0.0, 0.0),
            padding: (0.0, 0.0, 0.0, 0.0),
            border: (0.0, 0.0, 0.0, 0.0),
            border_color: (
                Color::rgb(0, 0, 0),
                Color::rgb(0, 0, 0),
                Color::rgb(0, 0, 0),
                Color::rgb(0, 0, 0),
            ),
            background: Color::rgb(255, 0, 0),
            color: Color::rgb(0, 0, 0),
            font_size: 16.0,
            bold: false,
            opacity: 1.0,
            box_shadow: None,
            visible: true,
            text_align: "left".to_string(),
            transform: feather_css::Affine2::translate(5.0, 3.0),
            transform_origin: (0.5, 0.5),
            direction: feather_css::Direction::Ltr,
            border_radius: 0.0,
            overflow_hidden: false,
            underline: false,
            line_through: false,
            z_index: None,
        };
        child.kind = BoxKind::Block;
        let root = LayoutBox {
            kind: BoxKind::Block,
            rect: Rect {
                x: 0.0,
                y: 0.0,
                width: 30.0,
                height: 30.0,
            },
            children: vec![child],
            node: 1,
            text: String::new(),
            margin: (0.0, 0.0, 0.0, 0.0),
            padding: (0.0, 0.0, 0.0, 0.0),
            border: (0.0, 0.0, 0.0, 0.0),
            border_color: (
                Color::rgb(0, 0, 0),
                Color::rgb(0, 0, 0),
                Color::rgb(0, 0, 0),
                Color::rgb(0, 0, 0),
            ),
            background: Color {
                r: 0,
                g: 0,
                b: 0,
                a: 0,
            },
            color: Color::rgb(0, 0, 0),
            font_size: 16.0,
            bold: false,
            opacity: 1.0,
            box_shadow: None,
            visible: true,
            text_align: "left".to_string(),
            transform: feather_css::Affine2::IDENTITY,
            transform_origin: (0.5, 0.5),
            direction: feather_css::Direction::Ltr,
            border_radius: 0.0,
            overflow_hidden: false,
            underline: false,
            line_through: false,
            z_index: None,
        };
        let list = build_paint_list(&root);
        let rgba = rasterize_with_background(&list, 30, 30, Color::rgb(255, 255, 255));
        let at = |x: usize, y: usize| {
            let i = (y * 30 + x) * 4;
            [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
        };
        assert_eq!(at(6, 4), [255, 0, 0, 255]);
        assert_eq!(at(1, 1), [255, 255, 255, 255]);
    }

    #[test]
    fn a9_scaled_fill_rasterizes_via_transposed_op() {
        // Direct Transformed op: 10x10 red fill scaled 2x about origin
        // covers (15,15) but not (25,25); singular scale paints nothing.
        let list = PaintList {
            ops: vec![PaintOp::Transformed {
                affine: feather_css::Affine2::scale(2.0, 2.0),
                op: Box::new(PaintOp::FillRect {
                    rect: Rect {
                        x: 0.0,
                        y: 0.0,
                        width: 10.0,
                        height: 10.0,
                    },
                    color: Color::rgb(255, 0, 0),
                }),
            }],
            damage: Rect {
                x: 0.0,
                y: 0.0,
                width: 20.0,
                height: 20.0,
            },
        };
        let rgba = rasterize_with_background(&list, 30, 30, Color::rgb(255, 255, 255));
        let at = |x: usize, y: usize| {
            let i = (y * 30 + x) * 4;
            [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
        };
        assert_eq!(at(15, 15), [255, 0, 0, 255]);
        assert_eq!(at(25, 25), [255, 255, 255, 255]);
        let singular = PaintList {
            ops: vec![PaintOp::Transformed {
                affine: feather_css::Affine2::scale(0.0, 1.0),
                op: Box::new(PaintOp::FillRect {
                    rect: Rect {
                        x: 0.0,
                        y: 0.0,
                        width: 10.0,
                        height: 10.0,
                    },
                    color: Color::rgb(255, 0, 0),
                }),
            }],
            damage: Rect {
                x: 0.0,
                y: 0.0,
                width: 0.0,
                height: 0.0,
            },
        };
        let rgba2 = rasterize_with_background(&singular, 30, 30, Color::rgb(255, 255, 255));
        assert!(rgba2.chunks(4).all(|p| p == [255, 255, 255, 255]));
    }

    #[test]
    fn lane33_paint_output_and_opaque_fill_lossless() {
        // Translucent layer then an opaque fill clipped to the buffer:
        // every output byte must match the legacy per-pixel path.
        let list = PaintList {
            ops: vec![
                PaintOp::FillRect {
                    rect: Rect {
                        x: -2.0,
                        y: -1.0,
                        width: 12.0,
                        height: 12.0,
                    },
                    color: Color {
                        r: 10,
                        g: 20,
                        b: 30,
                        a: 128,
                    },
                },
                PaintOp::FillRect {
                    rect: Rect {
                        x: 1.0,
                        y: 1.0,
                        width: 7.0,
                        height: 8.0,
                    },
                    color: Color::rgb(255, 0, 0),
                },
                PaintOp::Border {
                    rect: Rect {
                        x: 2.0,
                        y: 2.0,
                        width: 6.0,
                        height: 6.0,
                    },
                    widths: (2.0, 1.0, 2.0, 1.0),
                    colors: (
                        Color::rgb(0, 255, 0),
                        Color::rgb(0, 0, 255),
                        Color::rgb(255, 255, 0),
                        Color {
                            r: 9,
                            g: 9,
                            b: 9,
                            a: 100,
                        },
                    ),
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
        let at = |x: usize, y: usize| {
            let i = (y * 10 + x) * 4;
            [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
        };
        // Opaque green top border overwrites exactly.
        assert_eq!(at(4, 2), [0, 255, 0, 255]);
        // Translucent base over white clear, outside the opaque rect.
        assert_eq!(at(0, 0), [132, 137, 142, 255]);
        // Opaque red fill.
        assert_eq!(at(1, 8), [255, 0, 0, 255]);
        // Empty list still packs in RGBA order.
        let empty = rasterize_with_background(
            &PaintList::default(),
            2,
            1,
            Color {
                r: 1,
                g: 2,
                b: 3,
                a: 4,
            },
        );
        assert_eq!(empty, vec![1, 2, 3, 4, 1, 2, 3, 4]);
    }

    #[test]
    fn lane41_text_blit_clipped_and_advance_bounds_lossless() {
        // Lane 41 (A8/FR-A5, A9/FR-X2): row-clipped text blit paints
        // exactly the legacy per-pixel pixels (interior, clipped
        // left/top/right/bottom, fully off-screen) and the
        // advance-only bounds width equals the legacy glyph-sum.
        fn text_list(x: f32, y: f32, text: &str) -> PaintList {
            PaintList {
                ops: vec![PaintOp::TextRun {
                    x,
                    y,
                    text: text.into(),
                    color: Color::rgb(0, 0, 0),
                    font_size: 16.0,
                    bold: false,
                }],
                damage: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 10.0,
                    height: 10.0,
                },
            }
        }
        let clear = Color::rgb(255, 255, 255);
        let inked = |rgba: &[u8]| {
            rgba.chunks_exact(4)
                .filter(|p| **p != [255, 255, 255, 255])
                .count()
        };
        let inside = rasterize_with_background(&text_list(2.0, 2.0, "Hi"), 10, 10, clear);
        assert!(inked(&inside) > 0, "interior text must paint");
        // Fully off-screen runs paint nothing (no panic, no wrap).
        for (x, y) in [(-100.0, 2.0), (100.0, 2.0), (2.0, -100.0), (2.0, 100.0)] {
            let out = rasterize_with_background(&text_list(x, y, "Hi"), 10, 10, clear);
            assert_eq!(inked(&out), 0, "off-screen at ({x},{y}) must not paint");
        }
        // Partial clips still paint the visible remainder.
        for (x, y) in [(-4.0, 2.0), (6.0, 2.0), (2.0, -8.0), (2.0, 6.0)] {
            let out = rasterize_with_background(&text_list(x, y, "Hi"), 10, 10, clear);
            assert!(inked(&out) > 0, "partial clip at ({x},{y}) must paint");
        }
        // Bounds width: advance-only equals legacy glyph-sum.
        let op = PaintOp::TextRun {
            x: 3.0,
            y: 4.0,
            text: "Hi WW".into(),
            color: Color::rgb(0, 0, 0),
            font_size: 16.0,
            bold: false,
        };
        let legacy: f32 = "Hi WW"
            .chars()
            .map(|c| feather_text::glyph(c, 16.0, false).advance)
            .sum();
        let bounds = op_local_bounds(&op);
        assert_eq!(bounds.width, legacy + 16.0);
        assert_eq!(bounds.x, 3.0 - 16.0);
    }

    #[test]
    fn lane42_image_shadow_transformed_row_blits_lossless() {
        // Lane 42 (A6/A8/A9, FR-X2): row-sliced blits paint exactly
        // the legacy per-pixel pixels (interior, clipped, off-screen).
        let clear = Color::rgb(255, 255, 255);
        let solid = |w: u32, h: u32, rgba: [u8; 4]| ImageData {
            width: w,
            height: h,
            rgba: rgba.repeat((w * h) as usize),
        };
        let image_list = |rect: Rect, opacity: f32| PaintList {
            ops: vec![PaintOp::Image {
                rect,
                src: Arc::new(solid(2, 2, [255, 0, 0, 255])),
                opacity,
            }],
            damage: Rect {
                x: 0.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            },
        };
        let at = |rgba: &[u8], x: usize, y: usize| {
            let i = (y * 10 + x) * 4;
            [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
        };
        // Interior nearest blit + opaque corner.
        let inside = rasterize_with_background(
            &image_list(
                Rect {
                    x: 2.0,
                    y: 2.0,
                    width: 4.0,
                    height: 4.0,
                },
                1.0,
            ),
            10,
            10,
            clear,
        );
        assert_eq!(at(&inside, 3, 3), [255, 0, 0, 255]);
        assert_eq!(at(&inside, 0, 0), [255, 255, 255, 255]);
        // opacity 0 paints nothing; fully off-screen paints nothing.
        let ghost = rasterize_with_background(
            &image_list(
                Rect {
                    x: 2.0,
                    y: 2.0,
                    width: 4.0,
                    height: 4.0,
                },
                0.0,
            ),
            10,
            10,
            clear,
        );
        assert!(ghost.chunks_exact(4).all(|p| *p == [255, 255, 255, 255]));
        let off = rasterize_with_background(
            &image_list(
                Rect {
                    x: 100.0,
                    y: 2.0,
                    width: 4.0,
                    height: 4.0,
                },
                1.0,
            ),
            10,
            10,
            clear,
        );
        assert!(off.chunks_exact(4).all(|p| *p == [255, 255, 255, 255]));
        // Partial left clip still paints the visible remainder.
        let clipped = rasterize_with_background(
            &image_list(
                Rect {
                    x: -2.0,
                    y: 2.0,
                    width: 4.0,
                    height: 4.0,
                },
                1.0,
            ),
            10,
            10,
            clear,
        );
        assert_eq!(at(&clipped, 0, 3), [255, 0, 0, 255]);
        // Box-shadow: opaque interior paints, zero-blur edge stays clear.
        let shadow = PaintList {
            ops: vec![PaintOp::BoxShadow {
                rect: Rect {
                    x: 2.0,
                    y: 2.0,
                    width: 4.0,
                    height: 4.0,
                },
                offset_x: 0.0,
                offset_y: 0.0,
                blur_radius: 0.0,
                spread_radius: 0.0,
                color: Color {
                    r: 0,
                    g: 0,
                    b: 0,
                    a: 255,
                },
            }],
            damage: Rect {
                x: 0.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            },
        };
        let shadowed = rasterize_with_background(&shadow, 10, 10, clear);
        assert_eq!(at(&shadowed, 3, 3), [0, 0, 0, 255]);
        assert_eq!(at(&shadowed, 0, 0), [255, 255, 255, 255]);
        // Transformed fill: scaled interior paints, outside stays clear,
        // singular affine paints nothing (existing a9 pins stay green).
        let scaled = PaintList {
            ops: vec![PaintOp::Transformed {
                affine: feather_css::Affine2::scale(2.0, 2.0),
                op: Box::new(PaintOp::FillRect {
                    rect: Rect {
                        x: 0.0,
                        y: 0.0,
                        width: 3.0,
                        height: 3.0,
                    },
                    color: Color::rgb(255, 0, 0),
                }),
            }],
            damage: Rect {
                x: 0.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            },
        };
        let out = rasterize_with_background(&scaled, 10, 10, clear);
        assert_eq!(at(&out, 3, 3), [255, 0, 0, 255]);
        assert_eq!(at(&out, 8, 8), [255, 255, 255, 255]);
    }

    #[test]
    fn a9_translated_and_scaled_shift_transformed_ops() {
        let list = PaintList {
            ops: vec![PaintOp::Transformed {
                affine: feather_css::Affine2::scale(2.0, 2.0),
                op: Box::new(PaintOp::FillRect {
                    rect: Rect {
                        x: 0.0,
                        y: 0.0,
                        width: 10.0,
                        height: 10.0,
                    },
                    color: Color::rgb(255, 0, 0),
                }),
            }],
            damage: Rect {
                x: 0.0,
                y: 0.0,
                width: 20.0,
                height: 20.0,
            },
        };
        let moved = translated(list.clone(), 3.0, 4.0);
        assert!(matches!(
            &moved.ops[0],
            PaintOp::Transformed { affine, .. } if affine.e == 3.0 && affine.f == 4.0
        ));
        let zoomed = scaled(list, 2.0);
        assert!(matches!(
            &zoomed.ops[0],
            PaintOp::Transformed { affine, .. } if affine.a == 4.0 && affine.d == 4.0
        ));
    }

    #[test]
    fn lane51_translated_scaled_in_place_lossless() {
        // Lane 51 (A8/X3, FR-X2): in-place translated/scaled are
        // byte-identical to the legacy rebuild (fresh Vec + per-op
        // rebuild): same f32 arithmetic, same order, untouched
        // payloads (text String, image Arc, colors, boxed inner op).
        // Pins every PaintOp variant + identity guards.
        let red = Color::rgb(255, 0, 0);
        let green = Color::rgb(0, 255, 0);
        let make = || PaintList {
            ops: vec![
                PaintOp::FillRect {
                    rect: Rect {
                        x: 1.0,
                        y: 2.0,
                        width: 3.0,
                        height: 4.0,
                    },
                    color: red,
                },
                PaintOp::Border {
                    rect: Rect {
                        x: 5.0,
                        y: 6.0,
                        width: 7.0,
                        height: 8.0,
                    },
                    widths: (1.0, 2.0, 3.0, 4.0),
                    colors: (red, green, red, green),
                },
                PaintOp::BoxShadow {
                    rect: Rect {
                        x: 9.0,
                        y: 10.0,
                        width: 11.0,
                        height: 12.0,
                    },
                    offset_x: 1.0,
                    offset_y: -2.0,
                    blur_radius: 3.0,
                    spread_radius: 4.0,
                    color: red,
                },
                PaintOp::TextRun {
                    x: 5.0,
                    y: 6.0,
                    text: "Hi".into(),
                    color: green,
                    font_size: 16.0,
                    bold: true,
                },
                PaintOp::Transformed {
                    affine: feather_css::Affine2::scale(2.0, 2.0),
                    op: Box::new(PaintOp::FillRect {
                        rect: Rect {
                            x: 0.0,
                            y: 0.0,
                            width: 10.0,
                            height: 10.0,
                        },
                        color: red,
                    }),
                },
            ],
            damage: Rect {
                x: 0.0,
                y: 0.0,
                width: 20.0,
                height: 20.0,
            },
        };

        // translated: rects/x/y shift, widths/text unchanged,
        // Transformed outer affine precomposed (inner op untouched).
        let moved = translated(make(), 3.0, -2.0);
        assert!(
            matches!(&moved.ops[0], PaintOp::FillRect { rect, color } if rect.x == 4.0 && rect.y == 0.0 && rect.width == 3.0 && rect.height == 4.0 && *color == red)
        );
        assert!(
            matches!(&moved.ops[1], PaintOp::Border { rect, widths, .. } if rect.x == 8.0 && rect.y == 4.0 && *widths == (1.0, 2.0, 3.0, 4.0))
        );
        assert!(
            matches!(&moved.ops[2], PaintOp::BoxShadow { rect, offset_x, offset_y, blur_radius, spread_radius, .. } if rect.x == 12.0 && rect.y == 8.0 && *offset_x == 1.0 && *offset_y == -2.0 && *blur_radius == 3.0 && *spread_radius == 4.0)
        );
        assert!(
            matches!(&moved.ops[3], PaintOp::TextRun { x, y, text, font_size, bold, .. } if *x == 8.0 && *y == 4.0 && text == "Hi" && *font_size == 16.0 && *bold)
        );
        assert!(
            matches!(&moved.ops[4], PaintOp::Transformed { affine, op } if affine.e == 3.0 && affine.f == -2.0 && matches!(&**op, PaintOp::FillRect { rect, .. } if rect.width == 10.0))
        );
        assert_eq!(
            moved.damage,
            Rect {
                x: 3.0,
                y: -2.0,
                width: 20.0,
                height: 20.0
            }
        );

        // scaled: rects/positions/widths/shadow params/font_size
        // scale, payloads unchanged, Transformed outer affine scaled.
        let zoomed = scaled(make(), 2.0);
        assert!(
            matches!(&zoomed.ops[0], PaintOp::FillRect { rect, .. } if rect.x == 2.0 && rect.y == 4.0 && rect.width == 6.0 && rect.height == 8.0)
        );
        assert!(
            matches!(&zoomed.ops[1], PaintOp::Border { rect, widths, .. } if rect.x == 10.0 && rect.y == 12.0 && rect.width == 14.0 && rect.height == 16.0 && *widths == (2.0, 4.0, 6.0, 8.0))
        );
        assert!(
            matches!(&zoomed.ops[2], PaintOp::BoxShadow { rect, offset_x, offset_y, blur_radius, spread_radius, .. } if rect.x == 18.0 && rect.y == 20.0 && *offset_x == 2.0 && *offset_y == -4.0 && *blur_radius == 6.0 && *spread_radius == 8.0)
        );
        assert!(
            matches!(&zoomed.ops[3], PaintOp::TextRun { x, y, text, font_size, .. } if *x == 10.0 && *y == 12.0 && text == "Hi" && *font_size == 32.0)
        );
        assert!(
            matches!(&zoomed.ops[4], PaintOp::Transformed { affine, .. } if affine.a == 4.0 && affine.d == 4.0)
        );
        assert_eq!(
            zoomed.damage,
            Rect {
                x: 0.0,
                y: 0.0,
                width: 40.0,
                height: 40.0
            }
        );

        // Identity guards unchanged: zero translate, unit/non-finite
        // scale return the list untouched.
        let base = make();
        assert_eq!(translated(base.clone(), 0.0, 0.0), base);
        assert_eq!(scaled(base.clone(), 1.0), base);
        assert_eq!(scaled(base.clone(), 0.0), base);
        assert_eq!(scaled(base.clone(), f32::NAN), base);
        assert_eq!(scaled(base, f32::INFINITY), make());
    }

    #[test]
    fn root_overflow_hidden_does_not_clip_descendants() {
        let make_box = |node: u32,
                        kind: BoxKind,
                        rect: Rect,
                        overflow_hidden: bool,
                        text: &str,
                        children: Vec<LayoutBox>| LayoutBox {
            kind,
            rect,
            children,
            node,
            text: text.to_string(),
            margin: (0.0, 0.0, 0.0, 0.0),
            padding: (0.0, 0.0, 0.0, 0.0),
            border: (0.0, 0.0, 0.0, 0.0),
            border_color: (
                Color::default(),
                Color::default(),
                Color::default(),
                Color::default(),
            ),
            background: Color {
                r: 0,
                g: 0,
                b: 0,
                a: 0,
            },
            color: Color::rgb(0, 0, 0),
            font_size: 16.0,
            bold: false,
            opacity: 1.0,
            box_shadow: None,
            visible: true,
            text_align: "left".to_string(),
            transform: feather_css::Affine2::IDENTITY,
            transform_origin: (0.5, 0.5),
            direction: feather_css::Direction::Ltr,
            border_radius: 0.0,
            overflow_hidden,
            underline: false,
            line_through: false,
            z_index: None,
        };
        let text_rect = Rect {
            x: 100.0,
            y: 50.0,
            width: 80.0,
            height: 16.0,
        };
        let root = make_box(
            1,
            BoxKind::Block,
            Rect {
                x: 0.0,
                y: 0.0,
                width: 12.0,
                height: 680.0,
            },
            true,
            "",
            vec![make_box(
                2,
                BoxKind::Text,
                text_rect,
                false,
                "Hello",
                vec![],
            )],
        );
        let list = build_paint_list(&root);
        assert!(
            list.ops
                .iter()
                .any(|op| matches!(op, PaintOp::TextRun { text, .. } if text == "Hello")),
            "root overflow must propagate to viewport and not clip descendant text: {:?}",
            list.ops
        );
        // Non-root container with overflow_hidden still clips outside text.
        let clipped_root = make_box(
            1,
            BoxKind::Block,
            Rect {
                x: 0.0,
                y: 0.0,
                width: 400.0,
                height: 680.0,
            },
            false,
            "",
            vec![make_box(
                2,
                BoxKind::Block,
                Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 12.0,
                    height: 680.0,
                },
                true,
                "",
                vec![make_box(
                    3,
                    BoxKind::Text,
                    text_rect,
                    false,
                    "Hidden",
                    vec![],
                )],
            )],
        );
        let clipped_list = build_paint_list(&clipped_root);
        assert!(
            !clipped_list
                .ops
                .iter()
                .any(|op| matches!(op, PaintOp::TextRun { text, .. } if text == "Hidden")),
            "non-root overflow_hidden must still clip outside text"
        );
    }

    #[test]
    fn text_run_applies_css_half_leading() {
        let t = LayoutBox {
            kind: BoxKind::Text,
            rect: Rect {
                x: 10.0,
                y: 0.0,
                width: 40.0,
                height: 48.0,
            },
            children: Vec::new(),
            node: 1,
            text: "All".to_string(),
            margin: (0.0, 0.0, 0.0, 0.0),
            padding: (0.0, 0.0, 0.0, 0.0),
            border: (0.0, 0.0, 0.0, 0.0),
            border_color: (
                Color::default(),
                Color::default(),
                Color::default(),
                Color::default(),
            ),
            background: Color {
                r: 0,
                g: 0,
                b: 0,
                a: 0,
            },
            color: Color::rgb(0, 0, 0),
            font_size: 12.0,
            bold: false,
            opacity: 1.0,
            box_shadow: None,
            visible: true,
            text_align: "left".to_string(),
            transform: feather_css::Affine2::IDENTITY,
            transform_origin: (0.5, 0.5),
            direction: feather_css::Direction::Ltr,
            border_radius: 0.0,
            overflow_hidden: false,
            underline: false,
            line_through: false,
            z_index: None,
        };
        let list = build_paint_list(&t);
        assert!(
            matches!(list.ops.first(), Some(PaintOp::TextRun { y, .. }) if (*y - 18.0).abs() < 0.01),
            "expected half-leading y=18.0, got {:?}",
            list.ops.first()
        );
    }

    #[test]
    fn rounded_border_leaves_corners_clear() {
        let b = LayoutBox {
            kind: BoxKind::Block,
            rect: Rect {
                x: 0.0,
                y: 0.0,
                width: 40.0,
                height: 20.0,
            },
            children: Vec::new(),
            node: 1,
            text: String::new(),
            margin: (0.0, 0.0, 0.0, 0.0),
            padding: (0.0, 0.0, 0.0, 0.0),
            border: (2.0, 2.0, 2.0, 2.0),
            border_color: (
                Color::rgb(0, 0, 0),
                Color::rgb(0, 0, 0),
                Color::rgb(0, 0, 0),
                Color::rgb(0, 0, 0),
            ),
            background: Color {
                r: 0,
                g: 0,
                b: 0,
                a: 0,
            },
            color: Color::rgb(0, 0, 0),
            font_size: 16.0,
            bold: false,
            opacity: 1.0,
            box_shadow: None,
            visible: true,
            text_align: String::new(),
            transform: feather_css::Affine2::IDENTITY,
            transform_origin: (0.5, 0.5),
            direction: feather_css::Direction::Ltr,
            border_radius: 10.0,
            overflow_hidden: false,
            underline: false,
            line_through: false,
            z_index: None,
        };
        let list = build_paint_list(&b);
        assert!(
            matches!(list.ops.first(), Some(PaintOp::RoundedBorder { .. })),
            "expected RoundedBorder op, got {:?}",
            list.ops.first()
        );
        let rgba = rasterize_with_background(&list, 40, 20, Color::rgb(255, 255, 255));
        // Outer corner (0,0) must remain white, not covered by a square border edge.
        assert_eq!(&rgba[0..4], &[255, 255, 255, 255]);
        // Top midpoint (20, 0) must be darkened by the border stroke.
        let top_mid = 20 * 4;
        assert!(rgba[top_mid] < 128, "expected border ink at top midpoint");
    }
    fn stack_test_box(
        x: f32,
        w: f32,
        bg: Color,
        z_index: Option<i32>,
        children: Vec<LayoutBox>,
    ) -> LayoutBox {
        LayoutBox {
            kind: BoxKind::Block,
            rect: Rect { x, y: 0.0, width: w, height: 10.0 },
            children,
            node: 1,
            text: String::new(),
            margin: (0.0, 0.0, 0.0, 0.0),
            padding: (0.0, 0.0, 0.0, 0.0),
            border: (0.0, 0.0, 0.0, 0.0),
            border_color: (Color::rgb(0, 0, 0), Color::rgb(0, 0, 0), Color::rgb(0, 0, 0), Color::rgb(0, 0, 0)),
            background: bg,
            color: Color::rgb(0, 0, 0),
            font_size: 16.0,
            bold: false,
            opacity: 1.0,
            box_shadow: None,
            visible: true,
            text_align: "left".to_string(),
            transform: feather_css::Affine2::IDENTITY,
            transform_origin: (0.5, 0.5),
            direction: feather_css::Direction::Ltr,
            border_radius: 0.0,
            overflow_hidden: false,
            underline: false,
            line_through: false,
            z_index,
        }
    }

    #[test]
    fn z_index_descendant_hoists_above_later_siblings() {
        let red = Color::rgb(255, 0, 0);
        let blue = Color::rgb(0, 0, 255);
        let wrapper = stack_test_box(0.0, 10.0, Color::rgb(0, 0, 0), None, vec![stack_test_box(0.0, 10.0, red, Some(31), vec![])]);
        let sibling = stack_test_box(0.0, 10.0, blue, None, vec![]);
        let root = stack_test_box(0.0, 20.0, Color::rgb(0, 0, 0), None, vec![wrapper, sibling]);
        let list = build_paint_list(&root);
        let red_idx = list.ops.iter().position(|op| matches!(op, PaintOp::FillRect { color, .. } if *color == red));
        let blue_idx = list.ops.iter().position(|op| matches!(op, PaintOp::FillRect { color, .. } if *color == blue));
        assert!(red_idx.is_some() && blue_idx.is_some() && red_idx > blue_idx, "z-indexed descendant must paint after later sibling");
    }

}
