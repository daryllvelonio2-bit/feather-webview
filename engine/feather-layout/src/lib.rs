//! `feather-layout` — box tree + block/inline/flex layout
//! (COMPONENTS.md §feather-layout).
//!
//! Governing specs: CSS Box Model / Flexbox Level 1 per
//! `docs/02-technical/STANDARDS.md`.
//!
//! P0 scope: block stacking with width solving and basic margin
//! collapsing, inline text flow with float shortening + `text-align`,
//! border-box sizing, relative positioning offsets, floats basic
//! placement (`float`/`clear`), and flexbox row/column with wrap,
//! justify-content, align-items/align-self and flex grow/shrink/basis.
//! Grid/table remain later (P3+). Absolute page-space coordinates
//! (DATA-MODEL §3). Full relayout per load (incremental dirty-subtree is P3).

#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

use feather_css::{
    AlignItems, AlignSelf, BoxShadow, BoxSizing, Color, ComputedStyle, Display, FlexDirection,
    FlexWrap, Float, JustifyContent, Length, Position,
};
use feather_dom::{Document, NodeData, NodeId};
use std::collections::HashMap;

/// Errors returned by layout.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Layout inputs were degenerate (e.g. zero-size available space).
    #[error("layout error: {0}")]
    Degenerate(String),
}

/// An axis-aligned rectangle in page space (CSS pixels).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Rect {
    /// Left edge.
    pub x: f32,
    /// Top edge.
    pub y: f32,
    /// Width (border-box width we emit).
    pub width: f32,
    /// Height.
    pub height: f32,
}

/// Box kind (DATA-MODEL §3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoxKind {
    /// Block container.
    Block,
    /// Inline container/flow.
    Inline,
    /// Flex container (row or column).
    Flex,
    /// Text run.
    Text,
}

/// One laid-out box. `rect` is the border box in page space.
#[derive(Debug, Clone, PartialEq)]
pub struct LayoutBox {
    /// Box kind.
    pub kind: BoxKind,
    /// Border-box rect (page space).
    pub rect: Rect,
    /// Child boxes in paint order.
    pub children: Vec<LayoutBox>,
    /// Source DOM node.
    pub node: NodeId,
    /// Text content for `Text` boxes.
    pub text: String,
    /// Resolved margins (top, right, bottom, left) in px.
    pub margin: (f32, f32, f32, f32),
    /// Resolved paddings (top, right, bottom, left) in px.
    pub padding: (f32, f32, f32, f32),
    /// Resolved border widths (top, right, bottom, left) in px.
    pub border: (f32, f32, f32, f32),
    /// Resolved border colors (top, right, bottom, left).
    pub border_color: (Color, Color, Color, Color),
    /// Background color from computed style (paint input).
    pub background: Color,
    /// Text color from computed style (paint input).
    pub color: Color,
    /// Font size in px (text boxes).
    pub font_size: f32,
    /// Bold (font-weight >= 600).
    pub bold: bool,
    /// Resolved opacity factor (0.0–1.0).
    pub opacity: f32,
    /// Resolved outer box shadow, if any.
    pub box_shadow: Option<BoxShadow>,
    /// Whether the box is painted (`visibility: hidden` boxes are not).
    pub visible: bool,
    /// Inherited text-align value for inline runs.
    pub text_align: String,
    /// Resolved `transform` affine (A9); identity = none. Applied at
    /// paint time (translation bounds or full affine raster), not layout.
    pub transform: feather_css::Affine2,
    /// `transform-origin` fractions (A9).
    pub transform_origin: (f32, f32),
    /// Resolved `direction` (G4).
    pub direction: feather_css::Direction,
    /// `border-radius` in px (uniform approximation).
    pub border_radius: f32,
    /// Whether `overflow` clips descendants.
    pub overflow_hidden: bool,
    /// Visual `text-decoration: underline`.
    pub underline: bool,
    /// Visual `text-decoration: line-through`.
    pub line_through: bool,
    /// `z-index` stacking order (`None` = auto / 0).
    pub z_index: Option<i32>,
}

/// Laid-out page: root box + total content height.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    /// Root (`html`) box.
    pub root: LayoutBox,
    /// Viewport width used.
    pub viewport_width: f32,
    /// Page height (root border-box bottom, px) for
    /// bottom-anchored out-of-flow placement and scroll clamps.
    pub page_height: f32,
}

/// Length → px with containing-width percent fallback and auto → 0.
fn len_px(len: Length, font_size: f32, containing_w: f32, vh: f32, vw: f32) -> f32 {
    match len {
        Length::Percent(p) => containing_w * p / 100.0,
        _ => len.value_px(font_size, vh, vw).unwrap_or(0.0),
    }
}

fn opt_len_px(len: Length, font_size: f32, containing_w: f32, vh: f32, vw: f32) -> Option<f32> {
    match len {
        Length::Auto
        | Length::NoneKw
        | Length::FitContent
        | Length::MinContent
        | Length::MaxContent => None,
        other => Some(len_px(other, font_size, containing_w, vh, vw)),
    }
}

fn margins(
    s: &ComputedStyle,
    containing_w: f32,
    viewport_h: f32,
    viewport_w: f32,
) -> (f32, f32, f32, f32) {
    (
        len_px(
            s.margin_top,
            s.font_size,
            containing_w,
            viewport_h,
            viewport_w,
        ),
        len_px(
            s.margin_right,
            s.font_size,
            containing_w,
            viewport_h,
            viewport_w,
        ),
        len_px(
            s.margin_bottom,
            s.font_size,
            containing_w,
            viewport_h,
            viewport_w,
        ),
        len_px(
            s.margin_left,
            s.font_size,
            containing_w,
            viewport_h,
            viewport_w,
        ),
    )
}

fn paddings(
    s: &ComputedStyle,
    containing_w: f32,
    viewport_h: f32,
    viewport_w: f32,
) -> (f32, f32, f32, f32) {
    (
        len_px(
            s.padding_top,
            s.font_size,
            containing_w,
            viewport_h,
            viewport_w,
        ),
        len_px(
            s.padding_right,
            s.font_size,
            containing_w,
            viewport_h,
            viewport_w,
        ),
        len_px(
            s.padding_bottom,
            s.font_size,
            containing_w,
            viewport_h,
            viewport_w,
        ),
        len_px(
            s.padding_left,
            s.font_size,
            containing_w,
            viewport_h,
            viewport_w,
        ),
    )
}

fn border_widths(
    s: &ComputedStyle,
    containing_w: f32,
    viewport_h: f32,
    viewport_w: f32,
) -> (f32, f32, f32, f32) {
    let width_at = |idx: usize| {
        if s.border_style[idx] == feather_css::BorderStyle::None {
            0.0
        } else {
            len_px(
                s.border_width[idx],
                s.font_size,
                containing_w,
                viewport_h,
                viewport_w,
            )
            .max(0.0)
        }
    };
    (width_at(0), width_at(1), width_at(2), width_at(3))
}

fn border_colors(s: &ComputedStyle) -> (Color, Color, Color, Color) {
    (
        s.border_color[0].unwrap_or(s.color),
        s.border_color[1].unwrap_or(s.color),
        s.border_color[2].unwrap_or(s.color),
        s.border_color[3].unwrap_or(s.color),
    )
}

fn explicit_content_width(
    style: &ComputedStyle,
    containing_w: f32,
    viewport_h: f32,
    viewport_w: f32,
) -> Option<f32> {
    let raw = opt_len_px(
        style.width,
        style.font_size,
        containing_w,
        viewport_h,
        viewport_w,
    )?;
    if style.box_sizing == BoxSizing::BorderBox {
        let pad = paddings(style, containing_w, viewport_h, viewport_w);
        let border = border_widths(style, containing_w, viewport_h, viewport_w);
        Some((raw - pad.3 - pad.1 - border.3 - border.1).max(0.0))
    } else {
        Some(raw.max(0.0))
    }
}

fn explicit_content_height(
    style: &ComputedStyle,
    containing_w: f32,
    viewport_h: f32,
    viewport_w: f32,
) -> Option<f32> {
    match style.height {
        Length::Auto
        | Length::NoneKw
        | Length::Percent(_)
        | Length::FitContent
        | Length::MinContent
        | Length::MaxContent => None,
        other => {
            let raw = len_px(other, style.font_size, containing_w, viewport_h, viewport_w);
            if style.box_sizing == BoxSizing::BorderBox {
                let pad = paddings(style, containing_w, viewport_h, viewport_w);
                let border = border_widths(style, containing_w, viewport_h, viewport_w);
                Some((raw - pad.0 - pad.2 - border.0 - border.2).max(0.0))
            } else {
                Some(raw.max(0.0))
            }
        }
    }
}

/// Resolve a definite flex-basis or main-size content length.
fn resolved_flex_basis(
    style: &ComputedStyle,
    container_w: f32,
    container_h: Option<f32>,
    viewport_h: f32,
    viewport_w: f32,
    vertical: bool,
) -> Option<f32> {
    let len = match style.flex_basis {
        Length::Auto | Length::NoneKw => {
            if vertical {
                style.height
            } else {
                style.width
            }
        }
        other => other,
    };
    if matches!(
        len,
        Length::Auto
            | Length::NoneKw
            | Length::FitContent
            | Length::MinContent
            | Length::MaxContent
    ) {
        return None;
    }
    // CSS Flexbox §9.2: in a column flex container with indefinite
    // height, a percentage flex-basis/height (including `flex: 1`'s
    // `flex-basis: 0%`) computes to `auto` (content height), NOT 0px.
    // Without this, Google's `#n0tgWb { flex: 1 }` collapsed to 0px
    // and slammed `<footer>` right on top of the logo and search bar.
    if vertical && container_h.is_none() && matches!(len, Length::Percent(_)) {
        return None;
    }
    let base = if vertical {
        container_h.unwrap_or(container_w)
    } else {
        container_w
    };
    let raw = match len {
        Length::Percent(p) => base * p / 100.0,
        other => len_px(other, style.font_size, base, viewport_h, viewport_w),
    };
    if style.box_sizing == BoxSizing::BorderBox {
        let pad = paddings(style, base, viewport_h, viewport_w);
        let border = border_widths(style, base, viewport_h, viewport_w);
        if vertical {
            Some((raw - pad.0 - pad.2 - border.0 - border.2).max(0.0))
        } else {
            Some((raw - pad.3 - pad.1 - border.3 - border.1).max(0.0))
        }
    } else {
        Some(raw.max(0.0))
    }
}

thread_local! {
    static INTRINSIC_WIDTH_CACHE: std::cell::RefCell<Option<HashMap<NodeId, f32>>> =
        const { std::cell::RefCell::new(None) };
    static MIN_CONTENT_CACHE: std::cell::RefCell<Option<HashMap<NodeId, f32>>> =
        const { std::cell::RefCell::new(None) };
}

struct IntrinsicCacheGuard {
    active: bool,
}

impl IntrinsicCacheGuard {
    fn enter() -> Self {
        let active = INTRINSIC_WIDTH_CACHE.with(|cell| {
            let mut opt = cell.borrow_mut();
            if opt.is_none() {
                *opt = Some(HashMap::new());
                true
            } else {
                false
            }
        });
        if active {
            MIN_CONTENT_CACHE.with(|cell| {
                *cell.borrow_mut() = Some(HashMap::new());
            });
        }
        Self { active }
    }
}

impl Drop for IntrinsicCacheGuard {
    fn drop(&mut self) {
        if self.active {
            INTRINSIC_WIDTH_CACHE.with(|cell| {
                *cell.borrow_mut() = None;
            });
            MIN_CONTENT_CACHE.with(|cell| {
                *cell.borrow_mut() = None;
            });
        }
    }
}

/// Maximum-content width estimate for shrink-to-fit items/floats.
fn intrinsic_content_width(
    doc: &Document,
    styles: &HashMap<NodeId, ComputedStyle>,
    id: NodeId,
    style: &ComputedStyle,
) -> f32 {
    intrinsic_content_width_inner(doc, styles, id, style, 0)
}

fn intrinsic_content_width_inner(
    doc: &Document,
    styles: &HashMap<NodeId, ComputedStyle>,
    id: NodeId,
    style: &ComputedStyle,
    depth: usize,
) -> f32 {
    if depth > 24 {
        return 0.0;
    }
    if let Some(cached) =
        INTRINSIC_WIDTH_CACHE.with(|cell| cell.borrow().as_ref().and_then(|m| m.get(&id).copied()))
    {
        return cached;
    }
    let mut max_w = 0.0f32;
    let mut text_run = String::new();
    let flush_text = |text: &mut String, max_w: &mut f32| {
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            let w = feather_text::measure_text(trimmed, style.font_size, style.font_weight >= 600);
            // Text runs are inline-level: they add alongside other
            // inline siblings in row contexts, and take max only
            // against stacked block siblings via the caller's max.
            *max_w += w;
        }
        text.clear();
    };
    let flat_children = {
        let mut v = Vec::new();
        flattened_children(doc, styles, id, &mut v, 0);
        v
    };
    for &child in &flat_children {
        let Ok(node) = doc.node(child) else {
            continue;
        };
        match &node.data {
            NodeData::Text(t) => {
                if !text_run.is_empty() && !t.is_empty() {
                    text_run.push(' ');
                }
                text_run.push_str(t);
            }
            NodeData::Element(_) => {
                flush_text(&mut text_run, &mut max_w);
                let default_style = ComputedStyle::default();
                let cstyle = styles.get(&child).unwrap_or(&default_style);
                if cstyle.display == Display::None {
                    continue;
                }
                let cw = if matches!(
                    cstyle.width,
                    Length::Percent(_)
                        | Length::FitContent
                        | Length::MinContent
                        | Length::MaxContent
                ) {
                    // Percentage/sizing-keyword widths have no fixed
                    // intrinsic here: measure content instead of
                    // resolving against a bogus 1e6 base.
                    intrinsic_content_width_inner(doc, styles, child, cstyle, depth + 1)
                } else if let Some(w) = explicit_content_width(cstyle, 1e6, 800.0, 800.0) {
                    w
                } else {
                    intrinsic_content_width_inner(doc, styles, child, cstyle, depth + 1)
                };
                // Use 0.0 as containing-width base so percent paddings/
                // borders/margins never inflate intrinsic width to 1e6 px.
                let pad = paddings(cstyle, 0.0, 800.0, 800.0);
                let border = border_widths(cstyle, 0.0, 800.0, 800.0);
                let mar = margins(cstyle, 0.0, 800.0, 800.0);
                let outer = cw + pad.3 + pad.1 + border.3 + border.1 + mar.3 + mar.1;
                // Inline-level siblings sit side-by-side (their widths
                // ADD); block-level children stack (max wins). Flex/
                // grid containers measure by their own rules below.
                let child_inline = matches!(
                    cstyle.display,
                    Display::Inline
                        | Display::InlineBlock
                        | Display::InlineFlex
                        | Display::InlineGrid
                ) || text_run.is_empty()
                    && !matches!(
                        cstyle.display,
                        Display::Block
                            | Display::Flex
                            | Display::Grid
                            | Display::Table
                            | Display::TableRow
                            | Display::TableCell
                    );
                let parent_is_row_flex = matches!(
                    style.display,
                    Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid
                ) && matches!(
                    style.flex_direction,
                    FlexDirection::Row | FlexDirection::RowReverse
                );
                if child_inline || parent_is_row_flex {
                    max_w += outer;
                } else {
                    max_w = max_w.max(outer);
                }
            }
            _ => {}
        }
    }
    flush_text(&mut text_run, &mut max_w);
    INTRINSIC_WIDTH_CACHE.with(|cell| {
        if let Some(m) = cell.borrow_mut().as_mut() {
            m.insert(id, max_w);
        }
    });
    max_w
}

/// Lay out `doc` with `styles` at `viewport_width` (px). Never panics:
/// degenerate widths clamp to 0 and still produce a tree.
pub fn layout(
    doc: &Document,
    styles: &HashMap<NodeId, ComputedStyle>,
    viewport_width: f32,
) -> Layout {
    layout_with_viewport_height(doc, styles, viewport_width, viewport_width)
}

/// Layout with an explicit viewport height (CSS px): `vh` units and
/// fixed/absolute containing blocks resolve against the real surface
/// height instead of the width-as-height fallback (which made
/// `100vh` heroes/full-height SPA shells clip at 393px on phones).
/// Non-positive heights fall back to the width (legacy behavior).
pub fn layout_with_viewport_height(
    doc: &Document,
    styles: &HashMap<NodeId, ComputedStyle>,
    viewport_width: f32,
    viewport_height: f32,
) -> Layout {
    let _intrinsic_cache = IntrinsicCacheGuard::enter();
    let html = doc.find_first_by_tag("html").unwrap_or(doc.document_node());
    let vw = if viewport_width > 0.0 {
        viewport_width
    } else {
        800.0
    };
    let vh = if viewport_height > 0.0 && viewport_height.is_finite() {
        viewport_height
    } else {
        vw
    };
    let default_style = ComputedStyle::default();
    let root_style = styles.get(&html).unwrap_or(&default_style);
    let mut root = layout_block(doc, styles, html, root_style, 0.0, 0.0, vw, vh, vw);
    let page_height = (root.rect.y + root.rect.height).max(0.0);
    apply_relative_offsets(&mut root, styles, doc, vh, vw);
    apply_transforms(&mut root, styles, 16.0);
    Layout {
        root,
        viewport_width: vw,
        page_height,
    }
}

/// A9: resolve each box's `transform` (with origin) to an affine stored
/// on the box. Layout geometry is unchanged (transforms are paint-time);
/// paint composes the affine (translation fast path, else inverse
/// sampling). Percent translates
/// resolve against the box's own border-box size.
fn apply_transforms(b: &mut LayoutBox, styles: &HashMap<NodeId, ComputedStyle>, _font_size: f32) {
    if doc_is_element(b) {
        if let Some(style) = styles.get(&b.node) {
            if !style.transform.is_none() {
                let bw = b.rect.width;
                let bh = b.rect.height;
                let m = style.transform.to_affine(style.font_size, bw, bh);
                // Origin sandwich: T(origin) * m * T(-origin).
                let ox = b.rect.x + style.transform_origin.0 * bw;
                let oy = b.rect.y + style.transform_origin.1 * bh;
                let full = feather_css::Affine2::translate(ox, oy)
                    .mul(m)
                    .mul(feather_css::Affine2::translate(-ox, -oy));
                b.transform = full;
                b.transform_origin = style.transform_origin;
            }
        }
    }
    for child in &mut b.children {
        apply_transforms(child, styles, _font_size);
    }
}

fn doc_is_element(b: &LayoutBox) -> bool {
    // Text boxes carry identity transforms; only container boxes resolve.
    b.kind != BoxKind::Text
}

fn translate_box(b: &mut LayoutBox, dx: f32, dy: f32) {
    b.rect.x += dx;
    b.rect.y += dy;
    for child in &mut b.children {
        translate_box(child, dx, dy);
    }
}

fn apply_relative_offsets(
    b: &mut LayoutBox,
    styles: &HashMap<NodeId, ComputedStyle>,
    doc: &Document,
    viewport_h: f32,
    viewport_w: f32,
) {
    if matches!(doc.node(b.node).map(|n| &n.data), Ok(NodeData::Element(_))) {
        if let Some(style) = styles.get(&b.node) {
            if matches!(style.position, Position::Relative) {
                let dx = match (
                    opt_len_px(
                        style.left,
                        style.font_size,
                        viewport_w,
                        viewport_h,
                        viewport_w,
                    ),
                    opt_len_px(
                        style.right,
                        style.font_size,
                        viewport_w,
                        viewport_h,
                        viewport_w,
                    ),
                ) {
                    (Some(v), _) => v,
                    (None, Some(v)) => -v,
                    _ => 0.0,
                };
                let dy = match (
                    opt_len_px(
                        style.top,
                        style.font_size,
                        viewport_w,
                        viewport_h,
                        viewport_w,
                    ),
                    opt_len_px(
                        style.bottom,
                        style.font_size,
                        viewport_w,
                        viewport_h,
                        viewport_w,
                    ),
                ) {
                    (Some(v), _) => v,
                    (None, Some(v)) => -v,
                    _ => 0.0,
                };
                if dx != 0.0 || dy != 0.0 {
                    translate_box(b, dx, dy);
                }
            }
        }
    }
    for child in &mut b.children {
        apply_relative_offsets(child, styles, doc, viewport_h, viewport_w);
    }
}

/// CSS2.1 §9.3/§10.3 out-of-flow positioning (absolute/fixed):
/// children with `position: absolute|fixed` are removed from flow
/// (no height contribution) and placed against their containing
/// block — the padding box of the nearest positioned ancestor for
/// `absolute`, the viewport rect (0,0,viewport_w,viewport_h) for
/// `fixed` (page-space approximation: fixed boxes anchor to the
/// viewport top in page coords; scroll-sticky behavior is a paint
/// concern, and `position: sticky` stays in-flow here).
/// `left`/`right`/`top`/`bottom` resolve against the containing
/// block; `auto` offsets fall back to the static-ish position
/// (parent content origin). Shrink-to-fit width uses the intrinsic
/// measure when no explicit width is set.
#[allow(clippy::too_many_arguments)]
fn layout_out_of_flow(
    doc: &Document,
    styles: &HashMap<NodeId, ComputedStyle>,
    id: NodeId,
    style: &ComputedStyle,
    cb_x: f32,
    cb_y: f32,
    cb_w: f32,
    cb_h: f32,
    static_x: f32,
    static_y: f32,
    viewport_h: f32,
    viewport_w: f32,
) -> LayoutBox {
    let cm = margins(style, cb_w, viewport_h, viewport_w);
    let cp = paddings(style, cb_w, viewport_h, viewport_w);
    let cb = border_widths(style, cb_w, viewport_h, viewport_w);
    let mut eff_style = style.clone();
    if matches!(
        style.width,
        feather_css::Length::Auto | feather_css::Length::NoneKw
    ) {
        let intrinsic = intrinsic_content_width(doc, styles, id, style).max(0.0);
        // CSS 2.1 §10.3.7 shrink-to-fit must be bounded by the
        // containing block when no offsets constrain it (fixed/absolute
        // boxes). The intrinsic probe otherwise sizes an auto-width
        // fixed ancestor to its full text width and every in-flow
        // percentage descendant (for example width:100% with auto
        // margins) inherits that off-viewport width.
        let bounded = intrinsic.min((cb_w - (cm.3 + cm.1 + cp.3 + cp.1 + cb.3 + cb.1)).max(0.0));
        eff_style.width = feather_css::Length::Px(bounded);
    }
    let probe = layout_block(
        doc,
        styles,
        id,
        &eff_style,
        0.0,
        0.0,
        cb_w.max(1.0),
        viewport_h,
        viewport_w,
    );
    let bw = probe.rect.width;
    let bh = probe.rect.height;
    let left_v = opt_len_px(style.left, style.font_size, cb_w, viewport_h, viewport_w);
    let right_v = opt_len_px(style.right, style.font_size, cb_w, viewport_h, viewport_w);
    let top_v = opt_len_px(style.top, style.font_size, cb_h, viewport_h, viewport_w);
    let bottom_v = opt_len_px(style.bottom, style.font_size, cb_h, viewport_h, viewport_w);
    // CSS 2.1 §10.6.4/§10.3.7: a fixed/absolute box with auto height
    // (or width) and both edges pinned stretches between the offsets.
    if matches!(
        style.height,
        feather_css::Length::Auto | feather_css::Length::NoneKw
    ) && top_v.is_some()
        && bottom_v.is_some()
    {
        let raw = (cb_h - top_v.unwrap_or(0.0) - bottom_v.unwrap_or(0.0) - cm.0 - cm.2).max(0.0);
        let content = if style.box_sizing == feather_css::BoxSizing::BorderBox {
            (raw - cp.0 - cp.2 - cb.0 - cb.2).max(0.0)
        } else {
            raw
        };
        eff_style.box_sizing = feather_css::BoxSizing::ContentBox;
        eff_style.height = feather_css::Length::Px(content);
    }
    let eff = &eff_style;
    let bx = match (left_v, right_v) {
        (Some(l), _) => cb_x + l + cm.3,
        (None, Some(r)) => cb_x + cb_w - r - cm.1 - bw,
        (None, None) => static_x,
    };
    let by = match (top_v, bottom_v) {
        (Some(tv), _) => cb_y + tv + cm.0,
        (None, Some(bv)) => cb_y + cb_h - bv - cm.2 - bh,
        (None, None) => static_y,
    };
    layout_block(
        doc,
        styles,
        id,
        eff,
        bx,
        by,
        cb_w.max(1.0),
        viewport_h,
        viewport_w,
    )
}

/// Effective `visibility` for a layout box: CSS2.1 visibility is
/// inherited but overridable — a descendant with `visibility:
/// visible` inside a `hidden` ancestor IS painted. The cascade
/// already propagates the inherited value, so this is just the
/// canonical check (case-insensitive; apply_declaration stores
/// lowercase, but be defensive).
/// True when text under `style` must contribute nothing at this
/// element: closed-menu idiom (`opacity:0` AND
/// `visibility:hidden`). Opacity is NOT inherited, so a descendant
/// with `visibility:visible; opacity:1` inside still carries
/// visible opacity 1 — the group-kill must consult ANCESTORS
/// (`ancestor_text_hidden`), not just the local style.
fn subtree_text_hidden(style: &ComputedStyle) -> bool {
    !visibility_visible(style) && style.opacity <= 0.0
}

/// True when text from node `id` must not paint because it is
/// lifted out of a hidden context by layout (block direct-text
/// runs, grid bare-text items, flex anonymous items): any
/// ancestor group kill — `opacity: 0`, or `text-indent <= -500px`
/// (the off-screen-text idiom) — or effectively-hidden
/// `visibility`. Per CSS2.1, `visibility` is inherited but
/// overridable: the nearest styled ancestor decides, so a
/// `visibility: visible` descendant inside a `hidden` ancestor
/// still paints (unlike opacity groups, which kill regardless).
/// The cascade stores the inherited computed value per element,
/// so walking bottom-up the first node WITH a style entry
/// decides visibility; opacity/indent keep walking to the root.
fn ancestor_text_hidden(
    doc: &Document,
    styles: &HashMap<NodeId, ComputedStyle>,
    id: NodeId,
) -> bool {
    let mut cur: Option<NodeId> = Some(id);
    let mut visibility_hidden = false;
    let mut visibility_decided = false;
    let mut depth = 0usize;
    while let Some(nid) = cur {
        if let Some(s) = styles.get(&nid) {
            if s.opacity <= 0.0
                || s.clip_hidden
                || matches!(s.text_indent, Length::Px(v) if v <= -500.0)
            {
                return true;
            }
            if !visibility_decided {
                visibility_hidden = !visibility_visible(s);
                visibility_decided = true;
            }
        }
        cur = doc.parent_of(nid);
        depth += 1;
        if depth > 128 {
            break;
        }
    }
    visibility_hidden
}

fn visibility_visible(style: &ComputedStyle) -> bool {
    !style.visibility.eq_ignore_ascii_case("hidden")
}

#[allow(clippy::too_many_arguments)]
fn layout_block(
    doc: &Document,
    styles: &HashMap<NodeId, ComputedStyle>,
    id: NodeId,
    style: &ComputedStyle,
    x: f32,
    y: f32,
    containing_w: f32,
    viewport_h: f32,
    viewport_w: f32,
) -> LayoutBox {
    layout_block_ctx(
        doc,
        styles,
        id,
        style,
        x,
        y,
        containing_w,
        viewport_h,
        viewport_w,
        &[],
        (0.0, 0.0),
    )
}

#[allow(clippy::too_many_arguments)]
fn layout_block_ctx(
    doc: &Document,
    styles: &HashMap<NodeId, ComputedStyle>,
    id: NodeId,
    style: &ComputedStyle,
    x: f32,
    y: f32,
    containing_w: f32,
    viewport_h: f32,
    viewport_w: f32,
    inherited_floats: &[FloatRect],
    abs_cb: (f32, f32),
) -> LayoutBox {
    let pad = paddings(style, containing_w, viewport_h, viewport_w);
    let mar = margins(style, containing_w, viewport_h, viewport_w);
    let border = border_widths(style, containing_w, viewport_h, viewport_w);
    let border_color = border_colors(style);
    let pad_border_h = pad.3 + pad.1 + border.3 + border.1;
    let pad_border_v = pad.0 + pad.2 + border.0 + border.2;

    let explicit_w = explicit_content_width(style, containing_w, viewport_h, viewport_w);
    let shrink_to_fit = matches!(
        style.width,
        Length::FitContent | Length::MinContent | Length::MaxContent
    ) || (matches!(
        style.display,
        Display::InlineBlock | Display::InlineFlex | Display::InlineGrid
    ) && explicit_w.is_none());
    let mut content_w = explicit_w
        .unwrap_or_else(|| {
            if matches!(style.width, Length::MinContent) {
                min_content_width(doc, styles, id, style)
            } else if shrink_to_fit {
                intrinsic_content_width(doc, styles, id, style)
            } else {
                (containing_w - mar.3 - mar.1 - pad_border_h).max(0.0)
            }
        })
        .max(0.0);
    if shrink_to_fit {
        // Shrink-to-fit never exceeds the containing block.
        content_w = content_w.min((containing_w - mar.3 - mar.1 - pad_border_h).max(0.0));
    }
    if matches!(style.max_width, Length::FitContent | Length::MaxContent) {
        let cap = intrinsic_content_width(doc, styles, id, style);
        content_w = content_w.min(cap.max(0.0));
    } else if matches!(style.max_width, Length::MinContent) {
        let cap = min_content_width(doc, styles, id, style);
        content_w = content_w.min(cap.max(0.0));
    } else if !matches!(style.max_width, Length::NoneKw | Length::Auto) {
        let raw_max_w = len_px(
            style.max_width,
            style.font_size,
            containing_w,
            viewport_h,
            viewport_w,
        );
        if raw_max_w.is_finite() && raw_max_w >= 0.0 {
            let max_w = if style.box_sizing == BoxSizing::BorderBox {
                (raw_max_w - pad_border_h).max(0.0)
            } else {
                raw_max_w
            };
            content_w = content_w.min(max_w);
        }
    }
    if matches!(style.min_width, Length::MinContent) {
        let floor = min_content_width(doc, styles, id, style);
        content_w = content_w.max(floor.max(0.0));
    } else if matches!(style.min_width, Length::FitContent | Length::MaxContent) {
        let floor = intrinsic_content_width(doc, styles, id, style);
        content_w = content_w.max(floor.max(0.0));
    } else if !matches!(style.min_width, Length::NoneKw | Length::Auto) {
        let raw_min_w = len_px(
            style.min_width,
            style.font_size,
            containing_w,
            viewport_h,
            viewport_w,
        );
        if raw_min_w.is_finite() && raw_min_w >= 0.0 {
            let min_w = if style.box_sizing == BoxSizing::BorderBox {
                (raw_min_w - pad_border_h).max(0.0)
            } else {
                raw_min_w
            };
            content_w = content_w.max(min_w);
        }
    }
    let explicit_h =
        explicit_content_height(style, containing_w, viewport_h, viewport_w).or_else(|| {
            let ar = style.aspect_ratio?;
            if ar > 0.0 && content_w > 0.0 {
                Some((content_w / ar).max(0.0))
            } else {
                None
            }
        });
    // CSS2.1 §10.3.3: distribute remaining horizontal free space to
    // `auto` left/right margins on in-flow non-positioned block boxes
    // (centers `margin: 0 auto` logos and page containers).
    let mut mar = mar;
    if style.display == Display::Block
        && !matches!(style.position, Position::Absolute | Position::Fixed)
        && style.float == Float::None
    {
        let free = (containing_w - (content_w + pad_border_h)).max(0.0);
        match (style.margin_left, style.margin_right) {
            (Length::Auto, Length::Auto) => {
                mar.3 = free * 0.5;
                mar.1 = free * 0.5;
            }
            (Length::Auto, _) => {
                mar.3 = (free - mar.1).max(0.0);
            }
            (_, Length::Auto) => {
                mar.1 = (free - mar.3).max(0.0);
            }
            _ => {}
        }
    }

    let content_x = x + mar.3 + border.3 + pad.3;
    let content_y = y + mar.0 + border.0 + pad.0;

    // Containing block for absolutely-positioned descendants:
    // this box's padding-box origin when positioned, else inherited.
    let child_abs_cb = if matches!(
        style.position,
        feather_css::Position::Relative
            | feather_css::Position::Absolute
            | feather_css::Position::Fixed
            | feather_css::Position::Sticky
    ) {
        (x + mar.3 + border.3, y + mar.0 + border.0)
    } else {
        abs_cb
    };

    let is_flex = matches!(style.display, Display::Flex | Display::InlineFlex);
    let is_grid = matches!(style.display, Display::Grid | Display::InlineGrid);
    let is_table_row = style.display == Display::TableRow;
    let kind = if is_flex || is_grid || is_table_row {
        BoxKind::Flex
    } else {
        BoxKind::Block
    };
    let mut children: Vec<LayoutBox> = Vec::new();
    let is_select = doc.tag_name(id).eq_ignore_ascii_case("select");
    let is_svg = doc.tag_name(id).eq_ignore_ascii_case("svg");

    let content_h = if is_svg {
        // Inline SVGs are rasterized as a single replaced ImageData
        // via resvg; never descend into <path>/<title>/<text> children.
        0.0
    } else if is_select {
        // Render only the selected option (or first option) plus a
        // dropdown glyph instead of stacking every <option> on screen
        // (fixes Wikipedia's language picker overflow).
        let mut first_opt: Option<String> = None;
        let mut selected_opt: Option<String> = None;
        for &cid in doc.children_of(id) {
            if doc.tag_name(cid).eq_ignore_ascii_case("option") {
                let txt = doc.text_content(cid).trim().to_string();
                if first_opt.is_none() && !txt.is_empty() {
                    first_opt = Some(txt.clone());
                }
                if doc.get_attr(cid, "selected").is_some() && !txt.is_empty() {
                    selected_opt = Some(txt);
                    break;
                }
            } else if doc.tag_name(cid).eq_ignore_ascii_case("optgroup") {
                for &gc in doc.children_of(cid) {
                    if doc.tag_name(gc).eq_ignore_ascii_case("option") {
                        let txt = doc.text_content(gc).trim().to_string();
                        if first_opt.is_none() && !txt.is_empty() {
                            first_opt = Some(txt.clone());
                        }
                        if doc.get_attr(gc, "selected").is_some() && !txt.is_empty() {
                            selected_opt = Some(txt);
                            break;
                        }
                    }
                }
            }
        }
        let label = selected_opt.or(first_opt).unwrap_or_default();
        let display_text = if label.is_empty() {
            "▾".to_string()
        } else {
            format!("{label} ▾")
        };
        let lh = feather_text::line_height_px(style.font_size, style.line_height);
        let tw = feather_text::measure_text(&display_text, style.font_size, false);
        children.push(LayoutBox {
            kind: BoxKind::Text,
            rect: Rect {
                x: content_x,
                y: content_y,
                width: tw.min(content_w.max(tw)),
                height: lh,
            },
            children: Vec::new(),
            node: id,
            text: display_text,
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
            color: style.color,
            font_size: style.font_size,
            bold: false,
            opacity: style.opacity.clamp(0.0, 1.0),
            box_shadow: None,
            visible: visibility_visible(style),
            text_align: style.text_align.clone(),
            transform: feather_css::Affine2::IDENTITY,
            transform_origin: (0.5, 0.5),
            direction: style.direction,
            border_radius: 0.0,
            overflow_hidden: false,
            underline: false,
            line_through: false,
            z_index: None,
        });
        lh
    } else if is_flex {
        layout_flex(
            doc,
            styles,
            id,
            style,
            content_x,
            content_y,
            content_w,
            explicit_h,
            viewport_h,
            viewport_w,
            &mut children,
        )
    } else if is_grid {
        layout_grid(
            doc,
            styles,
            id,
            style,
            content_x,
            content_y,
            content_w,
            viewport_h,
            viewport_w,
            &mut children,
        )
    } else if is_table_row {
        layout_table_row(
            doc,
            styles,
            id,
            style,
            content_x,
            content_y,
            content_w,
            viewport_h,
            viewport_w,
            &mut children,
        )
    } else {
        layout_block_children(
            doc,
            styles,
            id,
            style,
            content_x,
            content_y,
            content_w,
            viewport_h,
            viewport_w,
            inherited_floats,
            child_abs_cb,
            &mut children,
        )
    };

    let mut inner_h = explicit_h.unwrap_or(content_h).max(0.0);
    if doc.tag_name(id).eq_ignore_ascii_case("input") && children.is_empty() {
        let ty = doc.get_attr(id, "type").unwrap_or("text");
        if !ty.eq_ignore_ascii_case("hidden") {
            let raw_val = doc.get_attr(id, "value").unwrap_or("");
            let display_text = if !raw_val.is_empty() {
                if ty.eq_ignore_ascii_case("password") {
                    "•".repeat(raw_val.chars().count().min(32))
                } else {
                    raw_val.to_owned()
                }
            } else {
                doc.get_attr(id, "placeholder").unwrap_or("").to_owned()
            };
            if !display_text.is_empty() {
                let text_color = if raw_val.is_empty() {
                    Color::rgb(110, 119, 129)
                } else {
                    style.color
                };
                let lh = (style.font_size * style.line_height).max(style.font_size);
                children.push(LayoutBox {
                    kind: BoxKind::Text,
                    rect: Rect {
                        x: content_x,
                        y: content_y,
                        width: content_w,
                        height: lh,
                    },
                    children: Vec::new(),
                    node: id,
                    text: display_text,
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
                    color: text_color,
                    font_size: style.font_size,
                    bold: false,
                    opacity: 1.0,
                    box_shadow: None,
                    visible: visibility_visible(style),
                    text_align: style.text_align.clone(),
                    transform: feather_css::Affine2::IDENTITY,
                    transform_origin: (0.5, 0.5),
                    direction: style.direction,
                    border_radius: 0.0,
                    overflow_hidden: false,
                    underline: false,
                    line_through: false,
                    z_index: None,
                });
                inner_h = inner_h.max(lh);
            }
        }
    }
    if !matches!(
        style.max_height,
        Length::NoneKw
            | Length::Auto
            | Length::FitContent
            | Length::MinContent
            | Length::MaxContent
    ) {
        let raw_max_h = len_px(
            style.max_height,
            style.font_size,
            viewport_h,
            viewport_h,
            viewport_w,
        );
        if raw_max_h.is_finite() && raw_max_h >= 0.0 {
            let max_h = if style.box_sizing == BoxSizing::BorderBox {
                (raw_max_h - pad_border_v).max(0.0)
            } else {
                raw_max_h
            };
            inner_h = inner_h.min(max_h);
        }
    }
    if !matches!(
        style.min_height,
        Length::NoneKw
            | Length::Auto
            | Length::FitContent
            | Length::MinContent
            | Length::MaxContent
    ) {
        let raw_min_h = len_px(
            style.min_height,
            style.font_size,
            viewport_h,
            viewport_h,
            viewport_w,
        );
        if raw_min_h.is_finite() && raw_min_h >= 0.0 {
            let min_h = if style.box_sizing == BoxSizing::BorderBox {
                (raw_min_h - pad_border_v).max(0.0)
            } else {
                raw_min_h
            };
            inner_h = inner_h.max(min_h);
        }
    }
    LayoutBox {
        kind,
        rect: Rect {
            x: x + mar.3,
            y: y + mar.0,
            width: content_w + pad.3 + pad.1 + border.3 + border.1,
            height: inner_h + pad.0 + pad.2 + border.0 + border.2,
        },
        children,
        node: id,
        text: String::new(),
        margin: mar,
        padding: pad,
        border,
        border_color,
        background: style.background_color,
        color: style.color,
        font_size: style.font_size,
        bold: style.font_weight >= 600,
        opacity: style.opacity,
        box_shadow: style.box_shadow,
        visible: visibility_visible(style),
        text_align: style.text_align.clone(),
        transform: feather_css::Affine2::IDENTITY,
        transform_origin: style.transform_origin,
        direction: style.direction,
        border_radius: style.border_radius,
        overflow_hidden: style.overflow_hidden,
        underline: style.underline,
        line_through: style.line_through,
        z_index: style.z_index,
    }
}

#[derive(Debug, Clone, Copy)]
struct FloatRect {
    side: Float,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

/// Horizontal free span at line vertical band after considering floats.
fn line_bounds(floats: &[FloatRect], base_x: f32, base_w: f32, y: f32, line_h: f32) -> (f32, f32) {
    let mut left = base_x;
    let mut right = base_x + base_w;
    for f in floats {
        let overlaps = f.y < y + line_h && f.y + f.height > y;
        if !overlaps {
            continue;
        }
        match f.side {
            Float::Left => left = left.max(f.x + f.width),
            Float::Right => right = right.min(f.x),
            Float::None => {}
        }
    }
    if right < left {
        (left, 0.0)
    } else {
        (left, right - left)
    }
}

fn advance_past_overlapping_floats(
    floats: &[FloatRect],
    y: f32,
    height: f32,
    line_h: f32,
) -> Option<f32> {
    let mut next: Option<f32> = None;
    for f in floats {
        let overlaps = f.y < y + height && f.y + f.height > y;
        if overlaps {
            next = Some(match next {
                Some(n) => n.min(f.y + f.height),
                None => f.y + f.height,
            });
        }
    }
    next.filter(|&n| n > y + 0.001)
        .or(Some(y + line_h.max(1.0)))
}

fn align_offset(align: &str, available: f32, line_w: f32) -> f32 {
    let avail = available.max(0.0);
    match align {
        // Overflowing centered lines are centered in the spec sense:
        // both edges spill symmetrically (a browser positions a lone
        // "more" link at the right edge of a centered over-wide line,
        // while the clamped alternative pins the line to the left and
        // crops its right edge asymmetrically).
        "center" => (avail - line_w) / 2.0,
        "right" | "end" => (avail - line_w).max(0.0),
        _ => 0.0,
    }
}

/// Flattened child list for block flow: `display:contents` children
/// are spliced in (recursively) instead of generating a box — their
/// own dispatch (block/inline/flex/float...) then runs exactly as if
/// they were direct children. Text nodes keep their ids.
fn flattened_children(
    doc: &Document,
    styles: &HashMap<NodeId, ComputedStyle>,
    parent_id: NodeId,
    out: &mut Vec<NodeId>,
    depth: usize,
) {
    if depth > 32 {
        return;
    }
    for &child in doc.children_of(parent_id) {
        let Ok(node) = doc.node(child) else { continue };
        if matches!(node.data, NodeData::Element(_)) {
            let cs = styles.get(&child);
            if cs.is_some_and(|s| s.display == Display::Contents) {
                flattened_children(doc, styles, child, out, depth + 1);
                continue;
            }
        }
        out.push(child);
    }
}

/// Block children: block boxes stack, inline/text runs flow in lines
/// (shortened around floats), floats placed left/right with `clear`.
/// Returns content height. Basic margin collapsing: adjacent vertical
/// margins collapse to max (no parent/child collapse in P0).
#[allow(clippy::too_many_arguments)]
fn layout_block_children(
    doc: &Document,
    styles: &HashMap<NodeId, ComputedStyle>,
    parent_id: NodeId,
    parent_style: &ComputedStyle,
    content_x: f32,
    content_y: f32,
    content_w: f32,
    viewport_h: f32,
    viewport_w: f32,
    inherited_floats: &[FloatRect],
    abs_cb: (f32, f32),
    children: &mut Vec<LayoutBox>,
) -> f32 {
    let line_h = feather_text::line_height_px(parent_style.font_size, parent_style.line_height);
    let mut cursor_y = content_y;
    let mut prev_bottom_margin = 0.0f32;
    let mut first = true;
    let mut inline_text = String::new();
    let mut inline_node: Option<NodeId> = None;
    let mut floats: Vec<FloatRect> = inherited_floats.to_vec();
    let mut inline_block_row: Vec<(LayoutBox, f32)> = Vec::new();
    let mut inline_block_x = content_x;
    let mut inline_block_row_y = content_y;

    let flush_inline_block_row = |children: &mut Vec<LayoutBox>,
                                  row: &mut Vec<(LayoutBox, f32)>,
                                  row_x: &mut f32,
                                  row_y: &mut f32,
                                  cursor_y: &mut f32,
                                  prev_bottom: &mut f32,
                                  first: &mut bool| {
        if row.is_empty() {
            return;
        }
        let max_h = row
            .iter()
            .map(|(b, _)| b.rect.height)
            .fold(0.0f32, f32::max);
        let row_right = row
            .iter()
            .map(|(b, _)| b.rect.x + b.rect.width)
            .fold(content_x, f32::max);
        let row_w = (row_right - content_x).max(0.0);
        let align_dx = match parent_style.text_align.as_str() {
            "center" => (content_w - row_w) * 0.5,
            "right" => (content_w - row_w).max(0.0),
            "end" if !matches!(parent_style.direction, feather_css::Direction::Rtl) => {
                (content_w - row_w).max(0.0)
            }
            _ => 0.0,
        };
        let mut max_bottom = *cursor_y;
        let mut max_mb = 0.0f32;
        for (mut b, mb) in row.drain(..) {
            let dy = (max_h - b.rect.height) * 0.5;
            if align_dx.abs() > 0.01 || dy.abs() > 0.01 {
                translate_box(&mut b, align_dx, dy);
            }
            max_bottom = max_bottom.max(b.rect.y + b.rect.height);
            max_mb = max_mb.max(mb);
            children.push(b);
        }
        *cursor_y = max_bottom;
        *prev_bottom = max_mb;
        *first = false;
        *row_x = content_x;
        *row_y = *cursor_y;
    };

    let flush_inline = |children: &mut Vec<LayoutBox>,
                        cursor_y: &mut f32,
                        prev_bottom: &mut f32,
                        first: &mut bool,
                        text: &mut String,
                        node: &mut Option<NodeId>,
                        floats: &[FloatRect],
                        content_x: f32,
                        content_w: f32| {
        if text.trim().is_empty() {
            text.clear();
            *node = None;
            return;
        }
        // No run-level veto: inline_node records only the first
        // contributor (provenance for emitted boxes); deciding on
        // it alone would drop visible/re-shown siblings in mixed
        // runs. Hidden text is filtered per-contributor at append
        // time (collector gates + direct-text/flex/grid gates).
        if !*first {
            *cursor_y += (*prev_bottom).max(0.0);
        }
        let trimmed = text.trim();
        let mut remaining = trimmed;
        let mut ly = *cursor_y;
        let mut wrote_line = false;
        let mut guard = 0usize;
        while !remaining.is_empty() && guard < 100_000 {
            guard += 1;
            let lx;
            let avail;
            loop {
                let (b_x, b_w) = line_bounds(floats, content_x, content_w, ly, line_h);
                if b_w > 0.5 || floats.is_empty() {
                    lx = b_x;
                    avail = b_w.max(1.0);
                    break;
                }
                let Some(next_y) = advance_past_overlapping_floats(floats, ly, line_h, line_h)
                else {
                    lx = content_x;
                    avail = content_w.max(1.0);
                    break;
                };
                ly = next_y;
            }
            // Lane 46: wrap only the first line as a borrowed
            // slice of the remaining text (no `Vec<Line>` re-wrap of
            // all remaining text, no `find`+clone per line). The
            // legacy loop trimmed the remainder and consumed
            // `line.text.len()` bytes; the normalized fallback
            // reproduces the legacy single-space join exactly.
            let nowrap = matches!(
                parent_style.white_space.as_str(),
                "nowrap" | "pre" | "pre-wrap"
            );
            let whole_w = feather_text::measure_text(
                remaining,
                parent_style.font_size,
                parent_style.font_weight >= 600,
            );
            let wrapped = if nowrap {
                Some((remaining, whole_w, true))
            } else {
                feather_text::wrap_first_line(
                    remaining,
                    parent_style.font_size,
                    parent_style.font_weight >= 600,
                    avail,
                )
            };
            let Some((line_text, line_w, exact)) = wrapped else {
                break;
            };
            if line_text.is_empty() {
                break;
            }
            let consumed = line_text.len();
            let rest = &remaining[consumed..];
            let align = if parent_style.text_align == "justify" {
                "left"
            } else if parent_style.text_align == "start" {
                if parent_style.direction == feather_css::Direction::Rtl {
                    "right"
                } else {
                    "left"
                }
            } else if parent_style.text_align == "end" {
                if parent_style.direction == feather_css::Direction::Rtl {
                    "left"
                } else {
                    "right"
                }
            } else {
                parent_style.text_align.as_str()
            };
            let line_owned: String;
            let line_str: &str = if exact {
                line_text
            } else {
                // Multi-char/non-space separator run: reproduce the
                // legacy `wrap_text` join (words joined by one space).
                let mut s = String::with_capacity(line_text.len());
                for (i, w) in line_text.split_whitespace().enumerate() {
                    if i > 0 {
                        s.push(' ');
                    }
                    s.push_str(w);
                }
                line_owned = s;
                &line_owned
            };
            let offset = align_offset(align, avail, line_w);
            children.push(LayoutBox {
                kind: BoxKind::Text,
                rect: Rect {
                    x: lx + offset,
                    y: ly,
                    width: line_w,
                    height: line_h,
                },
                children: Vec::new(),
                node: node.unwrap_or(parent_id),
                text: line_str.to_string(),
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
                color: parent_style.color,
                font_size: parent_style.font_size,
                bold: parent_style.font_weight >= 600,
                // Group opacity: inline text multiplies the
                // contributing node's opacity by the parent's
                // (the block that owns the run), so opacity:0
                // ancestors (closed dropdowns) paint nothing even
                // when an inline descendant is lifted into this run.
                opacity: node
                    .and_then(|n| styles.get(&n))
                    .map(|s| s.opacity.clamp(0.0, 1.0) * parent_style.opacity.clamp(0.0, 1.0))
                    .unwrap_or_else(|| parent_style.opacity.clamp(0.0, 1.0)),
                box_shadow: None,
                visible: !line_str.is_empty()
                    && node
                        .and_then(|n| styles.get(&n))
                        .map(visibility_visible)
                        .unwrap_or_else(|| visibility_visible(parent_style))
                    && visibility_visible(parent_style),
                text_align: parent_style.text_align.clone(),
                transform: feather_css::Affine2::IDENTITY,
                transform_origin: (0.5, 0.5),
                direction: parent_style.direction,
                border_radius: 0.0,
                overflow_hidden: false,
                underline: parent_style.underline,
                line_through: parent_style.line_through,
                z_index: None,
            });
            ly += line_h;
            wrote_line = true;
            remaining = rest.trim_start();
        }
        if wrote_line {
            *cursor_y = ly;
            *prev_bottom = 0.0;
            *first = false;
        }
        text.clear();
        *node = None;
    };

    let flat_children = {
        let mut v = Vec::new();
        flattened_children(doc, styles, parent_id, &mut v, 0);
        v
    };
    for &child_id in &flat_children {
        let Ok(child) = doc.node(child_id) else {
            continue;
        };
        match &child.data {
            NodeData::Text(text) => {
                if matches!(parent_style.text_indent, Length::Px(v) if v <= -500.0) {
                    continue;
                }
                // Hidden-context lift: bare text inside an
                // effectively-hidden ancestor (visibility:hidden
                // without re-show, opacity:0 group, or off-screen
                // text-indent) must not enter the parent's run.
                if ancestor_text_hidden(doc, styles, child_id) {
                    continue;
                }
                if inline_node.is_none() {
                    inline_node = Some(child_id);
                }
                let t = text.trim();
                if !t.is_empty() {
                    flush_inline_block_row(
                        children,
                        &mut inline_block_row,
                        &mut inline_block_x,
                        &mut inline_block_row_y,
                        &mut cursor_y,
                        &mut prev_bottom_margin,
                        &mut first,
                    );
                    let starts_punct = t.starts_with([
                        ',', '.', ':', ';', '!', '?', ')', ']', '}', '%', '\u{2019}', '\u{201D}',
                    ]);
                    let ends_opener = inline_text
                        .ends_with([' ', '(', '[', '{', '\u{2018}', '\u{201C}', '-', '/']);
                    if !inline_text.is_empty() && !starts_punct && !ends_opener {
                        inline_text.push(' ');
                    }
                    inline_text.push_str(t);
                }
            }
            NodeData::Element(_) => {
                let default_style = ComputedStyle::default();
                let child_ref = styles.get(&child_id).unwrap_or(&default_style);
                if child_ref.display == Display::None {
                    continue;
                }
                let cm = margins(child_ref, content_w, viewport_h, viewport_w);
                // Out-of-flow (absolute/fixed): removed from flow —
                // no cursor advance, no height contribution. Placed
                // against the containing block (fixed: viewport;
                // absolute: nearest positioned ancestor via abs_cb,
                // falling back to this parent's content origin).
                if matches!(
                    child_ref.position,
                    feather_css::Position::Absolute | feather_css::Position::Fixed
                ) {
                    let (cb_x, cb_y, cb_w, cb_h) =
                        if matches!(child_ref.position, feather_css::Position::Fixed) {
                            (0.0, 0.0, viewport_w.max(1.0), viewport_h.max(1.0))
                        } else {
                            (abs_cb.0, abs_cb.1, content_w.max(1.0), viewport_h.max(0.0))
                        };
                    let b = layout_out_of_flow(
                        doc, styles, child_id, child_ref, cb_x, cb_y,
                        // For absolute with a positioned ancestor the CB
                        // width is the ancestor padding width; content_w
                        // is the forgiving approximation (ancestor width
                        // not threaded) — width resolution inside uses
                        // explicit/intrinsic sizes for the common cases.
                        cb_w, cb_h, content_x, cursor_y, viewport_h, viewport_w,
                    );
                    children.push(b);
                    continue;
                }
                if child_ref.float != Float::None {
                    let same_line_right_float = if !inline_block_row.is_empty() {
                        Some((inline_block_row_y, inline_block_x))
                    } else {
                        None
                    };
                    flush_inline_block_row(
                        children,
                        &mut inline_block_row,
                        &mut inline_block_x,
                        &mut inline_block_row_y,
                        &mut cursor_y,
                        &mut prev_bottom_margin,
                        &mut first,
                    );
                    flush_inline(
                        children,
                        &mut cursor_y,
                        &mut prev_bottom_margin,
                        &mut first,
                        &mut inline_text,
                        &mut inline_node,
                        &floats,
                        content_x,
                        content_w,
                    );
                    // Borrow the computed style when the float already
                    // has a definite width; clone only to force the
                    // intrinsic auto width on an owned copy.
                    let owned_float_style;
                    let float_style = if matches!(
                        child_ref.width,
                        Length::Auto
                            | Length::NoneKw
                            | Length::FitContent
                            | Length::MinContent
                            | Length::MaxContent
                    ) {
                        let intrinsic = intrinsic_content_width(doc, styles, child_id, child_ref);
                        let pad = paddings(child_ref, content_w, viewport_h, viewport_w);
                        let border = border_widths(child_ref, content_w, viewport_h, viewport_w);
                        let pad_border_h = pad.3 + pad.1 + border.3 + border.1;
                        let mut s = child_ref.clone();
                        s.width = if s.box_sizing == BoxSizing::BorderBox {
                            Length::Px(intrinsic.max(0.0) + pad_border_h)
                        } else {
                            Length::Px(intrinsic.max(0.0))
                        };
                        owned_float_style = s;
                        &owned_float_style
                    } else {
                        child_ref
                    };
                    let probe = layout_block(
                        doc,
                        styles,
                        child_id,
                        float_style,
                        content_x,
                        cursor_y,
                        content_w,
                        viewport_h,
                        viewport_w,
                    );
                    let outer_w = probe.rect.width + cm.3 + cm.1;
                    let outer_h = probe.rect.height + cm.0 + cm.2;
                    let mut top = match same_line_right_float {
                        Some((ry, rx))
                            if child_ref.float == Float::Right
                                && (content_x + content_w) - rx >= outer_w - 0.5 =>
                        {
                            ry
                        }
                        _ => cursor_y,
                    };
                    let mut place_x = content_x;
                    for _ in 0..64 {
                        let mut left = content_x;
                        let mut right = content_x + content_w;
                        for f in &floats {
                            let overlaps = f.y < top + outer_h && f.y + f.height > top;
                            if !overlaps {
                                continue;
                            }
                            match f.side {
                                Float::Left => left = left.max(f.x + f.width),
                                Float::Right => right = right.min(f.x),
                                Float::None => {}
                            }
                        }
                        if right - left >= outer_w - 0.001 || floats.is_empty() {
                            place_x = if child_ref.float == Float::Left {
                                left
                            } else {
                                right - outer_w
                            };
                            break;
                        }
                        let Some(next) =
                            advance_past_overlapping_floats(&floats, top, outer_h, outer_h)
                        else {
                            place_x = if child_ref.float == Float::Left {
                                left
                            } else {
                                right - outer_w
                            };
                            break;
                        };
                        if next <= top + 0.001 {
                            place_x = if child_ref.float == Float::Left {
                                left
                            } else {
                                right - outer_w
                            };
                            break;
                        }
                        top = next;
                    }
                    let placed = layout_block(
                        doc,
                        styles,
                        child_id,
                        float_style,
                        place_x,
                        top,
                        content_w,
                        viewport_h,
                        viewport_w,
                    );
                    floats.push(FloatRect {
                        side: child_ref.float,
                        x: place_x,
                        y: top,
                        width: outer_w,
                        height: outer_h,
                    });
                    children.push(placed);
                    continue;
                }
                fn has_media_or_table_descendant(
                    doc: &Document,
                    styles: &HashMap<NodeId, ComputedStyle>,
                    id: NodeId,
                    depth: usize,
                ) -> bool {
                    if depth > 12 {
                        return false;
                    }
                    for &cid in doc.children_of(id) {
                        let Ok(cn) = doc.node(cid) else {
                            continue;
                        };
                        if matches!(cn.data, NodeData::Element(_)) {
                            let ds = styles
                                .get(&cid)
                                .map(|s| s.display)
                                .unwrap_or(Display::Inline);
                            if ds == Display::None
                                || doc.get_attr(cid, "hidden").is_some()
                                || doc.get_attr(cid, "popover").is_some()
                            {
                                continue;
                            }
                            let tag = doc.tag_name(cid);
                            if tag.eq_ignore_ascii_case("img")
                                || tag.eq_ignore_ascii_case("table")
                                || tag.eq_ignore_ascii_case("tr")
                                || tag.eq_ignore_ascii_case("td")
                                || tag.eq_ignore_ascii_case("th")
                                || has_media_or_table_descendant(doc, styles, cid, depth + 1)
                            {
                                return true;
                            }
                        }
                    }
                    false
                }
                let is_block = matches!(
                    child_ref.display,
                    Display::Block
                        | Display::Flex
                        | Display::InlineFlex
                        | Display::InlineBlock
                        | Display::Grid
                        | Display::InlineGrid
                        | Display::Table
                        | Display::TableRow
                        | Display::TableCell
                ) || has_media_or_table_descendant(doc, styles, child_id, 0);
                if is_block {
                    flush_inline(
                        children,
                        &mut cursor_y,
                        &mut prev_bottom_margin,
                        &mut first,
                        &mut inline_text,
                        &mut inline_node,
                        &floats,
                        content_x,
                        content_w,
                    );
                    let is_inline_block = matches!(
                        child_ref.display,
                        Display::InlineBlock | Display::InlineFlex | Display::InlineGrid
                    ) && !matches!(
                        child_ref.clear,
                        feather_css::Clear::Left
                            | feather_css::Clear::Right
                            | feather_css::Clear::Both
                    );
                    if is_inline_block {
                        let gap = if inline_block_row.is_empty() {
                            if first {
                                0.0
                            } else {
                                prev_bottom_margin.max(cm.0)
                            }
                        } else {
                            0.0
                        };
                        if inline_block_row.is_empty() {
                            inline_block_row_y = cursor_y + gap;
                            inline_block_x = content_x;
                        }
                        let mut b = layout_block_ctx(
                            doc,
                            styles,
                            child_id,
                            child_ref,
                            inline_block_x,
                            inline_block_row_y - cm.0,
                            content_w,
                            viewport_h,
                            viewport_w,
                            &floats,
                            abs_cb,
                        );
                        if !inline_block_row.is_empty()
                            && inline_block_x + cm.3 + b.rect.width > content_x + content_w + 0.5
                        {
                            flush_inline_block_row(
                                children,
                                &mut inline_block_row,
                                &mut inline_block_x,
                                &mut inline_block_row_y,
                                &mut cursor_y,
                                &mut prev_bottom_margin,
                                &mut first,
                            );
                            let wrap_y = cursor_y + prev_bottom_margin.max(cm.0);
                            inline_block_row_y = wrap_y;
                            let dx = content_x + cm.3 - b.rect.x;
                            let dy = wrap_y - b.rect.y;
                            translate_box(&mut b, dx, dy);
                        }
                        inline_block_x = (b.rect.x + b.rect.width + cm.1).max(content_x);
                        inline_block_row.push((b, cm.2));
                        continue;
                    }
                    flush_inline_block_row(
                        children,
                        &mut inline_block_row,
                        &mut inline_block_x,
                        &mut inline_block_row_y,
                        &mut cursor_y,
                        &mut prev_bottom_margin,
                        &mut first,
                    );
                    if matches!(
                        child_ref.clear,
                        feather_css::Clear::Left | feather_css::Clear::Both
                    ) {
                        for f in &floats {
                            if matches!(f.side, Float::Left | Float::None) {
                                cursor_y = cursor_y.max(f.y + f.height);
                            }
                        }
                    }
                    if matches!(
                        child_ref.clear,
                        feather_css::Clear::Right | feather_css::Clear::Both
                    ) {
                        for f in &floats {
                            if matches!(f.side, Float::Right | Float::None) {
                                cursor_y = cursor_y.max(f.y + f.height);
                            }
                        }
                    }
                    let gap = if first {
                        0.0
                    } else {
                        prev_bottom_margin.max(cm.0)
                    };
                    let box_y = cursor_y + gap;
                    let b = layout_block_ctx(
                        doc,
                        styles,
                        child_id,
                        child_ref,
                        content_x,
                        box_y - cm.0,
                        content_w,
                        viewport_h,
                        viewport_w,
                        &floats,
                        abs_cb,
                    );
                    cursor_y = b.rect.y + b.rect.height;
                    prev_bottom_margin = cm.2;
                    first = false;
                    children.push(b);
                } else {
                    if inline_node.is_none() {
                        inline_node = Some(child_id);
                    }
                    // Lane 56 (main, A4/FR-A3, A5, X3/FR-X2 lossless)
                    // + lane 58 (this branch, same goal, probe form):
                    // stream the inline subtree's text straight into
                    // the flush buffer via `append_text_content`
                    // instead of allocating a throwaway
                    // `text_content(child_id)` String per inline
                    // element, and probe the separator condition
                    // with the allocation-free `text_content_len`
                    // (now public) so pushed bytes, join spaces, and
                    // node tracking are byte-identical. Composed:
                    // main's appended-byte return also guards the
                    // speculative separator (pop iff zero landed),
                    // so both separator rules hold even if the probe
                    // and the append ever disagree.
                    fn append_visible_text(
                        doc: &Document,
                        styles: &HashMap<NodeId, ComputedStyle>,
                        id: NodeId,
                        out: &mut String,
                    ) -> usize {
                        append_visible_text_inner(doc, styles, id, out, false)
                    }
                    fn append_visible_text_inner(
                        doc: &Document,
                        styles: &HashMap<NodeId, ComputedStyle>,
                        id: NodeId,
                        out: &mut String,
                        in_hidden_group: bool,
                    ) -> usize {
                        let Ok(node) = doc.node(id) else {
                            return 0;
                        };
                        if let NodeData::Text(t) = &node.data {
                            // Group kills (opacity:0 / off-screen
                            // indent) suppress descendant text even
                            // under a visibility re-show: text is
                            // never appended in the first place, so
                            // no invisible box is emitted downstream.
                            if in_hidden_group || ancestor_text_hidden(doc, styles, id) {
                                return 0;
                            }
                            let trimmed = t.trim();
                            if trimmed.is_empty() {
                                return 0;
                            }
                            let starts_punct = trimmed.starts_with([
                                ',', '.', ':', ';', '!', '?', ')', ']', '}', '%', '\u{2019}',
                                '\u{201D}',
                            ]);
                            let ends_opener = out
                                .ends_with([' ', '(', '[', '{', '\u{2018}', '\u{201C}', '-', '/']);
                            if !out.is_empty() && !starts_punct && !ends_opener {
                                out.push(' ');
                            }
                            let before = out.len();
                            out.push_str(trimmed);
                            return out.len() - before;
                        }
                        let group = in_hidden_group
                            || styles.get(&id).is_some_and(|s| {
                                s.opacity <= 0.0
                                    || s.clip_hidden
                                    || matches!(s.text_indent, Length::Px(v) if v <= -500.0)
                            });
                        if let NodeData::Element(el) = &node.data {
                            if el.tag.eq_ignore_ascii_case("script")
                                || el.tag.eq_ignore_ascii_case("style")
                                || el.tag.eq_ignore_ascii_case("template")
                                || el.tag.eq_ignore_ascii_case("head")
                                || el.tag.eq_ignore_ascii_case("title")
                                || el.tag.eq_ignore_ascii_case("svg")
                                || el.tag.eq_ignore_ascii_case("defs")
                                || el.tag.eq_ignore_ascii_case("symbol")
                                || el.tag.eq_ignore_ascii_case("select")
                                || el.tag.eq_ignore_ascii_case("option")
                                || el.tag.eq_ignore_ascii_case("optgroup")
                                || el.tag.eq_ignore_ascii_case("datalist")
                            {
                                return 0;
                            }
                            // display:none prunes entirely. Closed
                            // menus (opacity:0 + visibility:hidden)
                            // contribute no text either — but a
                            // visibility:visible descendant re-shows
                            // (CSS2.1), so descend element-by-element
                            // skipping direct text while hidden.
                            if styles.get(&id).is_some_and(|s| s.display == Display::None) {
                                return 0;
                            }
                            // Opacity groups: opacity:0 on self or
                            // any ancestor kills the whole subtree
                            // (no descendant override resurrects it).
                            if styles.get(&id).is_some_and(subtree_text_hidden) {
                                let mut added = 0usize;
                                for &c in doc.children_of(id) {
                                    if matches!(
                                        doc.node(c).map(|n| &n.data),
                                        Ok(NodeData::Element(_))
                                    ) {
                                        added +=
                                            append_visible_text_inner(doc, styles, c, out, group);
                                    }
                                }
                                return added;
                            }
                        }
                        let mut added = 0usize;
                        for &c in doc.children_of(id) {
                            added += append_visible_text_inner(doc, styles, c, out, group);
                        }
                        added
                    }
                    let _ = append_visible_text(doc, styles, child_id, &mut inline_text);
                }
            }
            _ => {}
        }
    }
    flush_inline_block_row(
        children,
        &mut inline_block_row,
        &mut inline_block_x,
        &mut inline_block_row_y,
        &mut cursor_y,
        &mut prev_bottom_margin,
        &mut first,
    );
    flush_inline(
        children,
        &mut cursor_y,
        &mut prev_bottom_margin,
        &mut first,
        &mut inline_text,
        &mut inline_node,
        &floats,
        content_x,
        content_w,
    );
    // Enclose self-originating floats when establishing a BFC
    // (`overflow: hidden`) or when the block has no in-flow height
    // (classic clearfix containers such as Wikipedia's
    // `.central-featured` and `.other-projects` whose children are all
    // floated).
    let own_floats = &floats[inherited_floats.len()..];
    if !own_floats.is_empty() && (parent_style.overflow_hidden || cursor_y <= content_y + 0.5) {
        let float_bottom = own_floats
            .iter()
            .map(|f| f.y + f.height)
            .fold(cursor_y, f32::max);
        cursor_y = cursor_y.max(float_bottom);
    }
    (cursor_y - content_y).max(0.0)
}

/// One flex item during layout. `style` borrows the computed style
/// from the styles map (or the hoisted default in `layout_flex`) —
/// only `compose_item_style` clones, where layout needs to mutate
/// width/height/box-sizing on an owned copy.
#[derive(Debug, Clone)]
struct FlexItem<'a> {
    id: NodeId,
    style: &'a ComputedStyle,
    margin: (f32, f32, f32, f32),
    pad: (f32, f32, f32, f32),
    border: (f32, f32, f32, f32),
    content_main: f32,
    outer_extra_main: f32,
    grow: f32,
    shrink: f32,
    explicit_h: Option<f32>,
    cross_content_w: f32,
    auto_width: bool,
    /// Shrink floor (content-box): explicit min-width, else
    /// min-content (0 when min-width:0). See apply_flex_factors.
    min_floor: f32,
    /// Anonymous text item payload (bare text child of a flex
    /// container): the text node id/value drives Text-box emission
    /// in the final row/column pass instead of layout_block.
    text: Option<String>,
    /// Reusable probe box from vertical auto-height measurement so
    /// layout_flex_column avoids re-laying-out deeply nested subtrees.
    probe_box: Option<(LayoutBox, f32, f32, f32, f32)>,
}

fn effective_align(container: &ComputedStyle, item: &ComputedStyle) -> AlignItems {
    match item.align_self {
        AlignSelf::Auto => container.align_items,
        AlignSelf::Stretch => AlignItems::Stretch,
        AlignSelf::FlexStart => AlignItems::FlexStart,
        AlignSelf::FlexEnd => AlignItems::FlexEnd,
        AlignSelf::Center => AlignItems::Center,
    }
}

/// Anonymous flex text item box: single Text run at (x,y) sized to
/// the item`s resolved main size (row: width=content_main, height=
/// line height; column: width=cross, height by wrap at full width).
fn flex_text_box(
    item: &FlexItem<'_>,
    text: &str,
    x: f32,
    y: f32,
    cross_h: f32,
    vertical: bool,
) -> LayoutBox {
    let st = item.style;
    let line_h = feather_text::line_height_px(st.font_size, st.line_height);
    let (w, h) = if vertical {
        (item.cross_content_w.max(0.0), cross_h.max(0.0))
    } else {
        (item.content_main.max(0.0), line_h)
    };
    LayoutBox {
        kind: BoxKind::Text,
        rect: Rect {
            x,
            y,
            width: w,
            height: h,
        },
        children: Vec::new(),
        node: item.id,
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
        color: st.color,
        font_size: st.font_size,
        bold: st.font_weight >= 600,
        opacity: st.opacity.clamp(0.0, 1.0),
        box_shadow: None,
        visible: visibility_visible(st),
        text_align: st.text_align.clone(),
        transform: feather_css::Affine2::IDENTITY,
        transform_origin: (0.5, 0.5),
        direction: st.direction,
        border_radius: 0.0,
        overflow_hidden: false,
        underline: st.underline,
        line_through: st.line_through,
        z_index: None,
    }
}

fn compose_item_style(
    item: &FlexItem<'_>,
    content_w: f32,
    content_h: Option<f32>,
) -> ComputedStyle {
    let mut s = item.style.clone();
    let pad_border_h = item.pad.3 + item.pad.1 + item.border.3 + item.border.1;
    let pad_border_v = item.pad.0 + item.pad.2 + item.border.0 + item.border.2;
    let w = content_w.max(0.0);
    s.width = if s.box_sizing == BoxSizing::BorderBox {
        Length::Px(w + pad_border_h)
    } else {
        Length::Px(w)
    };
    s.height = match content_h.or(item.explicit_h) {
        Some(h) => {
            let h = h.max(0.0);
            if s.box_sizing == BoxSizing::BorderBox {
                Length::Px(h + pad_border_v)
            } else {
                Length::Px(h)
            }
        }
        None => Length::Auto,
    };
    s
}

fn justify_spacing(justify: JustifyContent, free: f32, count: usize) -> (f32, f32) {
    // Centered overflowing rows center symmetrically (negative
    // offset spills both edges); distribution modes clamp to zero.
    if justify == JustifyContent::Center {
        return (free / 2.0, 0.0);
    }
    let free = free.max(0.0);
    match justify {
        JustifyContent::FlexStart => (0.0, 0.0),
        JustifyContent::FlexEnd => (free, 0.0),
        JustifyContent::Center => (free / 2.0, 0.0),
        JustifyContent::SpaceBetween => {
            if count > 1 {
                (0.0, free / (count as f32 - 1.0))
            } else {
                (0.0, 0.0)
            }
        }
        JustifyContent::SpaceAround => {
            if count > 0 {
                let gap = free / count as f32;
                (gap / 2.0, gap)
            } else {
                (0.0, 0.0)
            }
        }
        JustifyContent::SpaceEvenly => {
            let gap = free / (count as f32 + 1.0);
            (gap, gap)
        }
    }
}

/// Longest-word (min-content) width for text under `id`, using each
/// descendant element's own font where available. Used as the flex
/// shrink floor (min-width:auto semantics) so headers never compress
/// below their longest word.
#[allow(clippy::too_many_arguments)]
fn min_content_width(
    doc: &Document,
    styles: &HashMap<NodeId, ComputedStyle>,
    id: NodeId,
    style: &ComputedStyle,
) -> f32 {
    if let Some(cached) =
        MIN_CONTENT_CACHE.with(|cell| cell.borrow().as_ref().and_then(|m| m.get(&id).copied()))
    {
        return cached;
    }
    let mut best = 0.0f32;
    fn walk(
        doc: &Document,
        styles: &HashMap<NodeId, ComputedStyle>,
        id: NodeId,
        style: &ComputedStyle,
        best: &mut f32,
        depth: usize,
    ) {
        if depth > 24 {
            return;
        }
        let flat_children = {
            let mut v = Vec::new();
            flattened_children(doc, styles, id, &mut v, 0);
            v
        };
        for &child in &flat_children {
            let Ok(node) = doc.node(child) else { continue };
            match &node.data {
                NodeData::Text(txt) => {
                    let fs = style.font_size;
                    let bold = style.font_weight >= 600;
                    for word in txt.split_whitespace() {
                        let w = feather_text::measure_text(word, fs, bold);
                        if w > *best {
                            *best = w;
                        }
                    }
                }
                NodeData::Element(_) => {
                    let default_style = ComputedStyle::default();
                    let cs = styles.get(&child).unwrap_or(&default_style);
                    if cs.display == Display::None {
                        continue;
                    }
                    walk(doc, styles, child, cs, best, depth + 1);
                }
                _ => {}
            }
        }
    }
    walk(doc, styles, id, style, &mut best, 0);
    MIN_CONTENT_CACHE.with(|cell| {
        if let Some(m) = cell.borrow_mut().as_mut() {
            m.insert(id, best);
        }
    });
    best
}

fn apply_flex_factors(items: &mut [FlexItem<'_>], indices: &[usize], free: f32) {
    if free > 0.0 {
        let total_grow: f32 = indices.iter().map(|&i| items[i].grow).sum();
        if total_grow > 0.0 {
            for &i in indices {
                items[i].content_main += free * items[i].grow / total_grow;
            }
        }
    } else if free < 0.0 {
        let total_shrink: f32 = indices
            .iter()
            .map(|&i| items[i].shrink * items[i].content_main.max(1.0))
            .sum();
        if total_shrink > 0.0 {
            for &i in indices {
                let scaled = items[i].shrink * items[i].content_main.max(1.0);
                let cut = (-free) * scaled / total_shrink;
                // Floor: explicit min-width wins; min-width:0 allows
                // full shrink; otherwise automatic minimum =
                // min-content (longest word), never below 0.
                let floor = items[i].min_floor;
                items[i].content_main = (items[i].content_main - cut).max(floor);
            }
        }
    }
}

fn outer_main_of(item: &FlexItem<'_>) -> f32 {
    item.content_main + item.outer_extra_main
}

/// Flexbox layout: row/column, wrap, justify-content, align-items/self,
/// grow/shrink/basis. Returns content height.
#[allow(clippy::too_many_arguments)]
fn layout_grid(
    doc: &Document,
    styles: &HashMap<NodeId, ComputedStyle>,
    parent_id: NodeId,
    parent_style: &ComputedStyle,
    content_x: f32,
    content_y: f32,
    content_w: f32,
    viewport_h: f32,
    viewport_w: f32,
    children: &mut Vec<LayoutBox>,
) -> f32 {
    let flat_children = {
        let mut v = Vec::new();
        flattened_children(doc, styles, parent_id, &mut v, 0);
        v
    };
    let base_len = children.len();
    let mut items: Vec<NodeId> = Vec::new();
    let mut deferred: Vec<(usize, NodeId)> = Vec::new();
    for &cid in &flat_children {
        let Ok(node) = doc.node(cid) else { continue };
        match &node.data {
            NodeData::Text(raw) => {
                if !raw.trim().is_empty() {
                    items.push(cid);
                }
            }
            NodeData::Element(_) => {
                if let Some(s) = styles.get(&cid) {
                    if s.display == Display::None {
                        continue;
                    }
                    if matches!(
                        s.position,
                        feather_css::Position::Absolute | feather_css::Position::Fixed
                    ) {
                        deferred.push((items.len(), cid));
                        continue;
                    }
                }
                items.push(cid);
            }
            _ => {}
        }
    }
    if items.is_empty() && deferred.is_empty() {
        return 0.0;
    }
    let cols = parent_style.grid_columns.max(1);
    #[derive(Clone, Copy)]
    struct GridPlacement {
        cid: NodeId,
        col: usize,
        span: usize,
        row: usize,
    }
    let mut placements: Vec<GridPlacement> = Vec::with_capacity(items.len());
    let mut cursor_col = 0usize;
    let mut cursor_row = 0usize;
    for &cid in &items {
        let st = styles.get(&cid);
        let mut span = st
            .and_then(|s| s.grid_column_span)
            .map(|n| n.max(1) as usize)
            .unwrap_or(1);
        let mut start_line = st.and_then(|s| s.grid_column_start);
        let area_name = st.and_then(|s| {
            s.grid_column_start_name
                .as_deref()
                .or(s.grid_column_end_name.as_deref())
        });
        if let Some(area) = area_name.and_then(|name| {
            parent_style
                .grid_template_areas
                .iter()
                .find(|a| a.name.eq_ignore_ascii_case(name))
        }) {
            let s_idx = area.col_start.min(cols - 1);
            let e_idx = area.col_end.max(s_idx + 1).min(cols);
            span = e_idx - s_idx;
            start_line = Some(s_idx as i32 + 1);
        } else if let (Some(s), Some(e)) = (
            st.and_then(|s| s.grid_column_start),
            st.and_then(|s| s.grid_column_end),
        ) {
            let s_idx = if s > 0 {
                (s - 1) as usize
            } else {
                (cols as i32 + 1 + s).max(0) as usize
            };
            let e_idx = if e > 0 {
                (e - 1) as usize
            } else {
                (cols as i32 + 1 + e).max(0) as usize
            };
            span = e_idx.saturating_sub(s_idx).max(1);
            start_line = Some(s_idx as i32 + 1);
        }
        span = span.min(cols).max(1);
        let explicit = start_line.map(|s| {
            let idx = if s > 0 {
                (s - 1) as usize
            } else {
                (cols as i32 + 1 + s).max(0) as usize
            };
            idx.min(cols - 1)
        });
        let col;
        let row;
        if let Some(s) = explicit {
            if s + span > cols {
                span = cols - s;
            }
            if s < cursor_col {
                cursor_row += 1;
            }
            col = s;
            row = cursor_row;
            cursor_col = col + span;
            if cursor_col >= cols {
                cursor_col = 0;
                cursor_row += 1;
            }
        } else {
            if cursor_col + span > cols {
                cursor_row += 1;
                cursor_col = 0;
            }
            col = cursor_col;
            row = cursor_row;
            cursor_col += span;
            if cursor_col >= cols {
                cursor_col = 0;
                cursor_row += 1;
            }
        }
        placements.push(GridPlacement {
            cid,
            col,
            span,
            row,
        });
    }
    let col_gap = len_px(
        parent_style.column_gap,
        parent_style.font_size,
        content_w,
        viewport_h,
        viewport_w,
    )
    .max(0.0);
    let row_gap = len_px(
        parent_style.row_gap,
        parent_style.font_size,
        viewport_h,
        viewport_h,
        viewport_w,
    )
    .max(0.0);
    let total_gap = col_gap * cols.saturating_sub(1) as f32;
    let avail_w = (content_w - total_gap).max(0.0);
    let tracks = &parent_style.grid_template_columns;
    let non_uniform = tracks.len() >= cols
        && tracks[..cols]
            .iter()
            .any(|t| !matches!(t, feather_css::GridTrack::Fr(f) if *f == 1.0));
    let col_widths: Vec<f32> = if non_uniform {
        let mut widths = vec![0.0f32; cols];
        let mut fixed_sum = 0.0f32;
        let mut fr_sum = 0.0f32;
        for (j, tr) in tracks[..cols].iter().enumerate() {
            match *tr {
                feather_css::GridTrack::Fixed(len) => {
                    let w = len_px(
                        len,
                        parent_style.font_size,
                        content_w,
                        viewport_h,
                        viewport_w,
                    )
                    .max(0.0);
                    widths[j] = w;
                    fixed_sum += w;
                }
                feather_css::GridTrack::Auto => {
                    let mut max_intr = 0.0f32;
                    for pl in &placements {
                        if pl.span != 1 || pl.col != j {
                            continue;
                        }
                        let cid = pl.cid;
                        let default_style = ComputedStyle::default();
                        let cstyle = styles.get(&cid).unwrap_or(&default_style);
                        let cw = if let Some(ew) =
                            explicit_content_width(cstyle, content_w, viewport_h, viewport_w)
                        {
                            ew
                        } else {
                            intrinsic_content_width(doc, styles, cid, cstyle)
                        };
                        let cp = paddings(cstyle, content_w, viewport_h, viewport_w);
                        let cb = border_widths(cstyle, content_w, viewport_h, viewport_w);
                        let cm = margins(cstyle, content_w, viewport_h, viewport_w);
                        max_intr = max_intr.max(cw + cp.3 + cp.1 + cb.3 + cb.1 + cm.3 + cm.1);
                    }
                    let w = max_intr.clamp(0.0, content_w);
                    widths[j] = w;
                    fixed_sum += w;
                }
                feather_css::GridTrack::Fr(f) => {
                    fr_sum += f.max(0.0);
                }
            }
        }
        let free = (avail_w - fixed_sum).max(0.0);
        if fr_sum > 0.0 {
            for (j, tr) in tracks[..cols].iter().enumerate() {
                if let feather_css::GridTrack::Fr(f) = *tr {
                    widths[j] = (free * (f.max(0.0) / fr_sum)).max(1.0);
                }
            }
        }
        let total_w: f32 = widths.iter().sum();
        if total_w > avail_w && avail_w > 0.0 {
            let scale = avail_w / total_w;
            for w in &mut widths {
                *w *= scale;
            }
        }
        widths
    } else {
        vec![(avail_w / cols as f32).max(1.0); cols]
    };
    let mut col_x = Vec::with_capacity(cols);
    let mut cx = content_x;
    for &cw in &col_widths {
        col_x.push(cx);
        cx += cw + col_gap;
    }
    let mut y = content_y;
    let line_h = feather_text::line_height_px(parent_style.font_size, parent_style.line_height);
    let justify_items = parent_style.justify_items;
    let align_items = parent_style.align_items;
    fn shift_subtree(b: &mut LayoutBox, dx: f32, dy: f32) {
        if dx == 0.0 && dy == 0.0 {
            return;
        }
        b.rect.x += dx;
        b.rect.y += dy;
        for ch in &mut b.children {
            shift_subtree(ch, dx, dy);
        }
    }
    let num_rows = items.len().div_ceil(cols);
    let explicit_row_h = if num_rows == 1 {
        let eh = match parent_style.height {
            Length::Auto | Length::NoneKw | Length::Percent(_) => 0.0,
            other => len_px(
                other,
                parent_style.font_size,
                viewport_h,
                viewport_h,
                viewport_w,
            ),
        };
        let min_h = match parent_style.min_height {
            Length::Auto | Length::NoneKw | Length::Percent(_) => 0.0,
            other => len_px(
                other,
                parent_style.font_size,
                viewport_h,
                viewport_h,
                viewport_w,
            ),
        };
        let pad = paddings(parent_style, content_w, viewport_h, viewport_w);
        let bd = border_widths(parent_style, content_w, viewport_h, viewport_w);
        let raw = eh.max(min_h);
        if parent_style.box_sizing == feather_css::BoxSizing::BorderBox {
            (raw - pad.0 - pad.2 - bd.0 - bd.2).max(0.0)
        } else {
            raw.max(0.0)
        }
    } else {
        0.0
    };
    let mut rows: Vec<Vec<GridPlacement>> = Vec::new();
    for pl in &placements {
        if rows.len() <= pl.row {
            rows.resize_with(pl.row + 1, Vec::new);
        }
        rows[pl.row].push(*pl);
    }
    for row_items in &rows {
        let mut row_h = 0.0f32;
        let row_start = children.len();
        for pl in row_items {
            let idx = pl.col;
            let cid = pl.cid;
            let x = col_x[idx];
            let col_w = (col_x[idx + pl.span - 1] + col_widths[idx + pl.span - 1] - x).max(1.0);
            if let Ok(node) = doc.node(cid) {
                if let NodeData::Text(raw) = &node.data {
                    // Hidden-context lift: bare grid text under an
                    // effectively-hidden ancestor must not emit a
                    // visible Text box (parent style alone decides
                    // nothing here).
                    if ancestor_text_hidden(doc, styles, cid) {
                        continue;
                    }
                    let trimmed = raw.trim();
                    let w = feather_text::measure_text(
                        trimmed,
                        parent_style.font_size,
                        parent_style.font_weight >= 600,
                    )
                    .min(col_w);
                    let b = LayoutBox {
                        kind: BoxKind::Text,
                        rect: Rect {
                            x,
                            y,
                            width: w,
                            height: line_h,
                        },
                        children: Vec::new(),
                        node: cid,
                        text: trimmed.to_string(),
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
                        color: parent_style.color,
                        font_size: parent_style.font_size,
                        bold: parent_style.font_weight >= 600,
                        opacity: parent_style.opacity.clamp(0.0, 1.0),
                        box_shadow: None,
                        visible: visibility_visible(parent_style),
                        text_align: parent_style.text_align.clone(),
                        transform: feather_css::Affine2::IDENTITY,
                        transform_origin: (0.5, 0.5),
                        direction: parent_style.direction,
                        border_radius: 0.0,
                        overflow_hidden: false,
                        underline: parent_style.underline,
                        line_through: parent_style.line_through,
                        z_index: None,
                    };
                    row_h = row_h.max(b.rect.height);
                    children.push(b);
                    continue;
                }
            }
            let cs = styles.get(&cid).cloned().unwrap_or_default();
            let mut item_style = cs;
            if justify_items == feather_css::AlignItems::Stretch
                && matches!(item_style.width, Length::Auto | Length::NoneKw)
            {
                item_style.width = Length::Px(col_w);
            }
            let mut b = layout_block(
                doc,
                styles,
                cid,
                &item_style,
                x,
                y,
                col_w,
                viewport_h,
                viewport_w,
            );
            let h_free = col_w - b.rect.width;
            if h_free > 0.0 {
                let dx = match justify_items {
                    feather_css::AlignItems::Center => h_free * 0.5,
                    feather_css::AlignItems::FlexEnd => h_free,
                    _ => 0.0,
                };
                shift_subtree(&mut b, dx, 0.0);
            }
            row_h = row_h.max(b.rect.height);
            children.push(b);
        }
        if matches!(
            align_items,
            feather_css::AlignItems::Center | feather_css::AlignItems::FlexEnd
        ) {
            let align_row_h = row_h.max(explicit_row_h);
            for b in &mut children[row_start..] {
                let v_free = align_row_h - b.rect.height;
                if v_free > 0.0 {
                    let dy = match align_items {
                        feather_css::AlignItems::Center => v_free * 0.5,
                        feather_css::AlignItems::FlexEnd => v_free,
                        _ => 0.0,
                    };
                    shift_subtree(b, 0.0, dy);
                }
            }
        }
        y += row_h + row_gap;
    }
    let laid_h = if items.is_empty() {
        0.0
    } else {
        (y - content_y - row_gap).max(0.0)
    };
    for (inserted, (dom_idx, cid)) in deferred.into_iter().enumerate() {
        let default_style = ComputedStyle::default();
        let child_ref = styles.get(&cid).unwrap_or(&default_style);
        let (cb_x, cb_y, cb_w, cb_h) = if matches!(child_ref.position, feather_css::Position::Fixed)
        {
            (0.0, 0.0, viewport_w.max(1.0), viewport_h.max(1.0))
        } else {
            (content_x, content_y, content_w.max(1.0), laid_h.max(0.0))
        };
        let b = layout_out_of_flow(
            doc, styles, cid, child_ref, cb_x, cb_y, cb_w, cb_h, content_x, content_y, viewport_h,
            viewport_w,
        );
        let at = (base_len + dom_idx + inserted).min(children.len());
        children.insert(at, b);
    }
    laid_h
}

#[allow(clippy::too_many_arguments)]
fn layout_table_row(
    doc: &Document,
    styles: &HashMap<NodeId, ComputedStyle>,
    parent_id: NodeId,
    _parent_style: &ComputedStyle,
    content_x: f32,
    content_y: f32,
    content_w: f32,
    viewport_h: f32,
    viewport_w: f32,
    children: &mut Vec<LayoutBox>,
) -> f32 {
    let flat_children = {
        let mut v = Vec::new();
        flattened_children(doc, styles, parent_id, &mut v, 0);
        v
    };
    let cells: Vec<NodeId> = flat_children
        .iter()
        .copied()
        .filter(|&cid| {
            matches!(doc.node(cid).map(|n| &n.data), Ok(NodeData::Element(_)))
                && styles
                    .get(&cid)
                    .map(|s| {
                        s.display != Display::None
                            && !matches!(
                                s.position,
                                feather_css::Position::Absolute | feather_css::Position::Fixed
                            )
                    })
                    .unwrap_or(true)
        })
        .collect();
    if cells.is_empty() {
        return 0.0;
    }
    let default_style = ComputedStyle::default();
    let weights: Vec<f32> = cells
        .iter()
        .map(|&cid| {
            let cs = styles.get(&cid).unwrap_or(&default_style);
            let iw = intrinsic_content_width(doc, styles, cid, cs);
            iw.clamp(36.0, content_w * 0.85)
        })
        .collect();
    let total_w: f32 = weights.iter().sum::<f32>().max(1.0);
    let mut row_h = 0.0f32;
    let mut x = content_x;
    for (idx, &cid) in cells.iter().enumerate() {
        let cell_w = ((content_w * weights[idx]) / total_w).max(1.0);
        let mut cell_style = styles.get(&cid).cloned().unwrap_or_default();
        cell_style.width = Length::Px(cell_w);
        let b = layout_block(
            doc,
            styles,
            cid,
            &cell_style,
            x,
            content_y,
            cell_w,
            viewport_h,
            viewport_w,
        );
        x += cell_w;
        row_h = row_h.max(b.rect.height);
        children.push(b);
    }
    row_h
}

#[allow(clippy::too_many_arguments)]
fn layout_flex(
    doc: &Document,
    styles: &HashMap<NodeId, ComputedStyle>,
    parent_id: NodeId,
    parent_style: &ComputedStyle,
    content_x: f32,
    content_y: f32,
    content_w: f32,
    definite_h: Option<f32>,
    viewport_h: f32,
    viewport_w: f32,
    children: &mut Vec<LayoutBox>,
) -> f32 {
    let direction = parent_style.flex_direction;
    let vertical = matches!(
        direction,
        FlexDirection::Column | FlexDirection::ColumnReverse
    );
    let reverse = matches!(
        direction,
        FlexDirection::RowReverse | FlexDirection::ColumnReverse
    );
    let wrap = parent_style.flex_wrap == FlexWrap::Wrap;

    let base_len = children.len();
    let mut items: Vec<FlexItem<'_>> = Vec::new();
    let mut deferred: Vec<(usize, NodeId)> = Vec::new();
    let default_style = ComputedStyle::default();
    let flat_children = {
        let mut v = Vec::new();
        flattened_children(doc, styles, parent_id, &mut v, 0);
        v
    };
    for &child_id in &flat_children {
        let Ok(child) = doc.node(child_id) else {
            continue;
        };
        if let NodeData::Text(raw) = &child.data {
            // Anonymous flex items for bare text (closeout5): every
            // non-whitespace run becomes a flex item with parent
            // style. Whitespace-only text contributes nothing.
            // (Spliced display:contents text lands here too.)
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            // Hidden-context lift: anonymous flex text under an
            // effectively-hidden ancestor must not become an item
            // (flex_text_box only consults the parent style).
            if ancestor_text_hidden(doc, styles, child_id) {
                continue;
            }
            let item_style: &ComputedStyle = parent_style;
            let main_w = feather_text::measure_text(
                trimmed,
                item_style.font_size,
                item_style.font_weight >= 600,
            );
            let line_h = feather_text::line_height_px(item_style.font_size, item_style.line_height);
            let longest = trimmed
                .split_whitespace()
                .map(|w| {
                    feather_text::measure_text(
                        w,
                        item_style.font_size,
                        item_style.font_weight >= 600,
                    )
                })
                .fold(0.0f32, f32::max);
            items.push(FlexItem {
                id: child_id,
                style: item_style,
                margin: (0.0, 0.0, 0.0, 0.0),
                pad: (0.0, 0.0, 0.0, 0.0),
                border: (0.0, 0.0, 0.0, 0.0),
                content_main: if vertical { line_h } else { main_w },
                outer_extra_main: 0.0,
                grow: 0.0,
                shrink: 1.0,
                explicit_h: None,
                cross_content_w: if vertical { content_w } else { main_w },
                auto_width: true,
                min_floor: if vertical { 0.0 } else { longest },
                text: Some(trimmed.to_string()),
                probe_box: None,
            });
            continue;
        }
        if !matches!(child.data, NodeData::Element(_)) {
            continue;
        }
        let child_ref = styles.get(&child_id).unwrap_or(&default_style);
        if child_ref.display == Display::None {
            continue;
        }
        // Out-of-flow flex children (absolute/fixed) are not flex
        // items: defer to the end of layout_flex (placed below).
        if matches!(
            child_ref.position,
            feather_css::Position::Absolute | feather_css::Position::Fixed
        ) {
            deferred.push((items.len(), child_id));
            continue;
        }
        let cm = margins(child_ref, content_w, viewport_h, viewport_w);
        let cp = paddings(child_ref, content_w, viewport_h, viewport_w);
        let cb = border_widths(child_ref, content_w, viewport_h, viewport_w);
        let auto_width = matches!(child_ref.width, Length::Auto | Length::NoneKw);
        let align = effective_align(parent_style, child_ref);
        let cross_content_w =
            if let Some(w) = explicit_content_width(child_ref, content_w, viewport_h, viewport_w) {
                w
            } else if !vertical && align == AlignItems::Stretch {
                // Row cross axis (height) is resolved after line sizing.
                intrinsic_content_width(doc, styles, child_id, child_ref)
            } else if align == AlignItems::Stretch {
                (content_w - cm.3 - cm.1 - cp.3 - cp.1 - cb.3 - cb.1).max(0.0)
            } else {
                // fit-content: max-content clamped to the available
                // cross size (else an over-wide item centers its
                // overflow offscreen instead of wrapping inside).
                let avail_cross = (content_w - cm.3 - cm.1 - cp.3 - cp.1 - cb.3 - cb.1).max(0.0);
                intrinsic_content_width(doc, styles, child_id, child_ref).min(avail_cross)
            };
        let explicit_h = explicit_content_height(child_ref, content_w, viewport_h, viewport_w);
        let mut probe_box: Option<(LayoutBox, f32, f32, f32, f32)> = None;
        let content_main = if vertical {
            if let Some(b) = resolved_flex_basis(
                child_ref, content_w, definite_h, viewport_h, viewport_w, true,
            ) {
                b
            } else if let Some(h) = explicit_h {
                h
            } else {
                // Shrink floor: explicit min-width (px/rem/em/%/vw/vh via
                // len_px with container base) wins; min-width:0 -> 0;
                // otherwise automatic minimum = min-content.
                let min_floor = {
                    let mw = child_ref.min_width;
                    if matches!(mw, Length::Px(0.0)) {
                        0.0
                    } else if let Some(v) =
                        opt_len_px(mw, child_ref.font_size, content_w, viewport_h, viewport_w)
                    {
                        v.max(0.0)
                    } else if matches!(mw, Length::Auto | Length::NoneKw) {
                        min_content_width(doc, styles, child_id, child_ref)
                    } else {
                        0.0
                    }
                };
                let probe_item = FlexItem {
                    id: child_id,
                    style: child_ref,
                    margin: cm,
                    pad: cp,
                    border: cb,
                    content_main: 0.0,
                    outer_extra_main: 0.0,
                    grow: child_ref.flex_grow,
                    shrink: child_ref.flex_shrink,
                    explicit_h: None,
                    cross_content_w,
                    auto_width,
                    min_floor,
                    text: None,
                    probe_box: None,
                };
                let probe_style = compose_item_style(&probe_item, cross_content_w, None);
                let probe = layout_block(
                    doc,
                    styles,
                    child_id,
                    &probe_style,
                    content_x,
                    content_y,
                    content_w,
                    viewport_h,
                    viewport_w,
                );
                let measured_h = (probe.rect.height - cp.0 - cp.2 - cb.0 - cb.2).max(0.0);
                probe_box = Some((probe, content_x, content_y, cross_content_w, measured_h));
                measured_h
            }
        } else if let Some(b) = resolved_flex_basis(
            child_ref, content_w, definite_h, viewport_h, viewport_w, false,
        ) {
            b
        } else {
            intrinsic_content_width(doc, styles, child_id, child_ref).max(0.0)
        };
        let outer_extra_main = if vertical {
            cm.0 + cm.2 + cp.0 + cp.2 + cb.0 + cb.2
        } else {
            cm.3 + cm.1 + cp.3 + cp.1 + cb.3 + cb.1
        };
        // Shrink floor: explicit min-width (px/rem/em/%/vw/vh via
        // len_px with container base) wins; min-width:0 -> 0;
        // otherwise automatic minimum = min-content.
        let min_floor = {
            let mw = child_ref.min_width;
            if matches!(mw, Length::Px(0.0)) {
                0.0
            } else if let Some(v) =
                opt_len_px(mw, child_ref.font_size, content_w, viewport_h, viewport_w)
            {
                v.max(0.0)
            } else if matches!(mw, Length::Auto | Length::NoneKw) {
                min_content_width(doc, styles, child_id, child_ref)
            } else {
                0.0
            }
        };
        items.push(FlexItem {
            id: child_id,
            style: child_ref,
            margin: cm,
            pad: cp,
            border: cb,
            content_main,
            outer_extra_main,
            grow: child_ref.flex_grow,
            shrink: child_ref.flex_shrink,
            explicit_h,
            cross_content_w,
            auto_width,
            min_floor,
            text: None,
            probe_box,
        });
    }
    if reverse {
        items.reverse();
    }
    let justify = if reverse {
        match parent_style.justify_content {
            JustifyContent::FlexStart => JustifyContent::FlexEnd,
            JustifyContent::FlexEnd => JustifyContent::FlexStart,
            other => other,
        }
    } else {
        parent_style.justify_content
    };

    let laid_h = if vertical {
        layout_flex_column(
            doc,
            styles,
            parent_style,
            items,
            content_x,
            content_y,
            content_w,
            definite_h,
            wrap,
            justify,
            viewport_h,
            viewport_w,
            children,
        )
    } else {
        layout_flex_row(
            doc,
            styles,
            parent_style,
            items,
            content_x,
            content_y,
            content_w,
            definite_h,
            wrap,
            justify,
            viewport_h,
            viewport_w,
            children,
        )
    };
    // Deferred out-of-flow children: placed against the viewport
    // (fixed) or this container's content origin (absolute static
    // approximation; containing-block threading through flex is the
    // follow-up leg). Inserted back at original DOM order so first-
    // child backdrops paint behind later in-flow siblings.
    for (inserted, (dom_idx, child_id)) in deferred.into_iter().enumerate() {
        let default_style = ComputedStyle::default();
        let child_ref = styles.get(&child_id).unwrap_or(&default_style);
        let (cb_x, cb_y, cb_w, cb_h) = if matches!(child_ref.position, feather_css::Position::Fixed)
        {
            (0.0, 0.0, viewport_w.max(1.0), viewport_h.max(1.0))
        } else {
            (content_x, content_y, content_w.max(1.0), laid_h.max(0.0))
        };
        let b = layout_out_of_flow(
            doc, styles, child_id, child_ref, cb_x, cb_y, cb_w, cb_h, content_x, content_y,
            viewport_h, viewport_w,
        );
        let at = (base_len + dom_idx + inserted).min(children.len());
        children.insert(at, b);
    }
    laid_h
}

#[allow(clippy::too_many_arguments)]
fn layout_flex_row(
    doc: &Document,
    styles: &HashMap<NodeId, ComputedStyle>,
    parent_style: &ComputedStyle,
    mut items: Vec<FlexItem<'_>>,
    content_x: f32,
    content_y: f32,
    content_w: f32,
    definite_h: Option<f32>,
    wrap: bool,
    justify: JustifyContent,
    viewport_h: f32,
    viewport_w: f32,
    children: &mut Vec<LayoutBox>,
) -> f32 {
    let mut lines: Vec<Vec<usize>> = Vec::new();
    let mut current: Vec<usize> = Vec::new();
    let mut used = 0.0f32;
    for (idx, item) in items.iter().enumerate() {
        let outer = outer_main_of(item);
        if wrap && !current.is_empty() && used + outer > content_w + 0.001 {
            lines.push(std::mem::take(&mut current));
            used = 0.0;
        }
        used += outer;
        current.push(idx);
    }
    if !current.is_empty() {
        lines.push(current);
    }
    if lines.is_empty() {
        return 0.0;
    }

    let mut line_y = content_y;
    let mut total_h = 0.0f32;
    let single_line = lines.len() == 1;
    let col_gap = len_px(
        parent_style.column_gap,
        parent_style.font_size,
        content_w,
        viewport_h,
        viewport_w,
    )
    .max(0.0);
    for line in &lines {
        let total_gap = col_gap * line.len().saturating_sub(1) as f32;
        let sum_outer: f32 =
            line.iter().map(|&i| outer_main_of(&items[i])).sum::<f32>() + total_gap;
        let free = content_w - sum_outer;
        apply_flex_factors(&mut items, line, free);
        let allocated: f32 =
            line.iter().map(|&i| outer_main_of(&items[i])).sum::<f32>() + total_gap;
        let leftover = content_w - allocated;
        let (initial, gap) = justify_spacing(justify, leftover, line.len());

        let mut probe_heights: Vec<f32> = Vec::with_capacity(line.len());
        let mut probe_boxes: Vec<Option<LayoutBox>> = Vec::with_capacity(line.len());
        for &i in line {
            let item = &items[i];
            if item.text.is_some() {
                probe_heights.push(feather_text::line_height_px(
                    item.style.font_size,
                    item.style.line_height,
                ));
                probe_boxes.push(None);
                continue;
            }
            let probe_style = compose_item_style(item, item.content_main, None);
            let probe = layout_block(
                doc,
                styles,
                item.id,
                &probe_style,
                content_x,
                line_y,
                content_w,
                viewport_h,
                viewport_w,
            );
            probe_heights.push(probe.rect.height + item.margin.0 + item.margin.2);
            probe_boxes.push(Some(probe));
        }
        let max_h = probe_heights.iter().copied().fold(0.0f32, f32::max);
        let line_cross = if single_line {
            definite_h.unwrap_or(max_h)
        } else {
            max_h
        };
        let mut cursor_x = content_x + initial;
        for (pos, &i) in line.iter().enumerate() {
            let item = &items[i];
            let align = effective_align(parent_style, item.style);
            let explicit_h = item.explicit_h;
            let stretch = align == AlignItems::Stretch && explicit_h.is_none();
            let content_h = if stretch {
                Some(
                    (line_cross
                        - item.margin.0
                        - item.margin.2
                        - item.pad.0
                        - item.pad.2
                        - item.border.0
                        - item.border.2)
                        .max(0.0),
                )
            } else {
                None
            };
            let final_style = compose_item_style(item, item.content_main, content_h);
            let outer_h = probe_heights.get(pos).copied().unwrap_or(0.0);
            let cross_offset = match align {
                AlignItems::FlexStart | AlignItems::Stretch => 0.0,
                AlignItems::Center => (line_cross - outer_h) / 2.0,
                AlignItems::FlexEnd => (line_cross - outer_h).max(0.0),
            };
            let can_reuse = !stretch || (line_cross - outer_h).abs() <= 0.5;
            let b = if let Some(txt) = &item.text {
                flex_text_box(item, txt, cursor_x, line_y + cross_offset, 0.0, false)
            } else if can_reuse {
                if let Some(mut pb) = probe_boxes[pos].take() {
                    translate_box(&mut pb, cursor_x - content_x, cross_offset);
                    pb
                } else {
                    layout_block(
                        doc,
                        styles,
                        item.id,
                        &final_style,
                        cursor_x,
                        line_y + cross_offset,
                        content_w,
                        viewport_h,
                        viewport_w,
                    )
                }
            } else {
                layout_block(
                    doc,
                    styles,
                    item.id,
                    &final_style,
                    cursor_x,
                    line_y + cross_offset,
                    content_w,
                    viewport_h,
                    viewport_w,
                )
            };
            cursor_x += outer_main_of(item) + gap + col_gap;
            children.push(b);
        }
        line_y += line_cross;
        total_h += line_cross;
    }
    total_h
}

#[allow(clippy::too_many_arguments)]
fn layout_flex_column(
    doc: &Document,
    styles: &HashMap<NodeId, ComputedStyle>,
    parent_style: &ComputedStyle,
    mut items: Vec<FlexItem<'_>>,
    content_x: f32,
    content_y: f32,
    content_w: f32,
    definite_h: Option<f32>,
    wrap: bool,
    justify: JustifyContent,
    viewport_h: f32,
    viewport_w: f32,
    children: &mut Vec<LayoutBox>,
) -> f32 {
    let mut lines: Vec<Vec<usize>> = Vec::new();
    let mut current: Vec<usize> = Vec::new();
    let mut used = 0.0f32;
    for (idx, item) in items.iter().enumerate() {
        let outer = outer_main_of(item);
        if wrap && definite_h.is_some() && !current.is_empty() {
            if let Some(limit) = definite_h {
                if used + outer > limit + 0.001 {
                    lines.push(std::mem::take(&mut current));
                    used = 0.0;
                }
            }
        }
        used += outer;
        current.push(idx);
    }
    if !current.is_empty() {
        lines.push(current);
    }
    if lines.is_empty() {
        return 0.0;
    }

    let single_line = lines.len() == 1;
    let container_main = definite_h.unwrap_or_else(|| items.iter().map(outer_main_of).sum());
    if single_line {
        // For auto height, free space is zero; distribution is a no-op.
        let free = container_main - items.iter().map(outer_main_of).sum::<f32>();
        apply_flex_factors(&mut items, &lines[0], free);
    } else {
        for line in &lines {
            let sum_outer: f32 = line.iter().map(|&i| outer_main_of(&items[i])).sum();
            let free = definite_h.unwrap_or(sum_outer) - sum_outer;
            apply_flex_factors(&mut items, line, free);
        }
    }

    let mut line_x = content_x;
    let mut total_h = 0.0f32;
    let row_gap = len_px(
        parent_style.row_gap,
        parent_style.font_size,
        definite_h.unwrap_or(viewport_h),
        viewport_h,
        viewport_w,
    )
    .max(0.0);
    for line in &lines {
        let total_gap = row_gap * line.len().saturating_sub(1) as f32;
        let line_main: f32 =
            line.iter().map(|&i| outer_main_of(&items[i])).sum::<f32>() + total_gap;
        let free_main = definite_h.unwrap_or(line_main) - line_main;
        let (initial_y, gap_y) = justify_spacing(justify, free_main, line.len());

        let mut outer_widths: Vec<f32> = Vec::with_capacity(line.len());
        for &i in line {
            let item = &items[i];
            let mut outer_w = item.cross_content_w
                + item.pad.3
                + item.pad.1
                + item.border.3
                + item.border.1
                + item.margin.3
                + item.margin.1;
            if item.auto_width && effective_align(parent_style, item.style) == AlignItems::Stretch {
                outer_w = outer_w.max(content_w);
            }
            outer_widths.push(outer_w);
        }
        let line_cross = if single_line {
            content_w
        } else {
            outer_widths.iter().copied().fold(0.0f32, f32::max)
        };

        let mut cursor_y = content_y + initial_y;
        for (pos, &i) in line.iter().enumerate() {
            let item = &items[i];
            let align = effective_align(parent_style, item.style);
            let mut cross_w = item.cross_content_w;
            if item.auto_width && align == AlignItems::Stretch {
                cross_w = (line_cross
                    - item.margin.3
                    - item.margin.1
                    - item.pad.3
                    - item.pad.1
                    - item.border.3
                    - item.border.1)
                    .max(0.0);
            }
            let final_style = compose_item_style(item, cross_w, Some(item.content_main));
            let outer_w = outer_widths.get(pos).copied().unwrap_or(0.0);
            let cross_offset = match align {
                AlignItems::FlexStart | AlignItems::Stretch => 0.0,
                AlignItems::Center => (line_cross - outer_w) / 2.0,
                AlignItems::FlexEnd => (line_cross - outer_w).max(0.0),
            };
            let item_id = item.id;
            let item_content_main = item.content_main;
            let outer_main = outer_main_of(item);
            let text_box = item.text.as_ref().map(|txt| {
                let mut text_item = item.clone();
                text_item.cross_content_w = cross_w;
                text_item.content_main = item_content_main;
                flex_text_box(
                    &text_item,
                    txt,
                    line_x + cross_offset,
                    cursor_y,
                    item_content_main,
                    true,
                )
            });
            let b = if let Some(tb) = text_box {
                tb
            } else if let Some((mut pb, px, py, pcw, pmh)) =
                items[i].probe_box.take().filter(|(_, _, _, pcw, pmh)| {
                    (cross_w - *pcw).abs() <= 0.5 && (item_content_main - *pmh).abs() <= 0.5
                })
            {
                let _ = (pcw, pmh);
                translate_box(&mut pb, line_x + cross_offset - px, cursor_y - py);
                pb
            } else {
                layout_block(
                    doc,
                    styles,
                    item_id,
                    &final_style,
                    line_x + cross_offset,
                    cursor_y,
                    content_w,
                    viewport_h,
                    viewport_w,
                )
            };
            cursor_y += outer_main + gap_y + row_gap;
            children.push(b);
        }
        line_x += line_cross;
        total_h += if single_line {
            definite_h.unwrap_or(line_main)
        } else {
            line_main
        };
    }
    total_h
}

#[cfg(test)]
mod tests {

    #[test]
    fn absolute_child_out_of_flow() {
        // A `position:absolute` child with explicit offsets is
        // removed from flow: parent height ignores it and it lands
        // at the containing-block offset.
        let mut doc = feather_dom::Document::new();
        let root = doc.document_node();
        let parent = doc.append_element(root, "div", vec![]).expect("parent");
        let abs = doc
            .append_element(
                parent,
                "div",
                vec![(
                    "style".into(),
                    "position:absolute;left:30px;top:40px;width:50px;height:60px".into(),
                )],
            )
            .expect("abs");
        let sibling = doc
            .append_element(parent, "div", vec![("style".into(), "height:10px".into())])
            .expect("sibling");
        let _ = abs;
        let _ = sibling;
        let sheet = feather_css::parse_stylesheet("", 800);
        let styles = feather_css::compute_styles(&doc, &sheet, 800);
        let lay = layout(&doc, &styles, 800.0);
        fn find(b: &LayoutBox, node: feather_dom::NodeId) -> Option<&LayoutBox> {
            if b.node == node {
                return Some(b);
            }
            for c in &b.children {
                if let Some(x) = find(c, node) {
                    return Some(x);
                }
            }
            None
        }
        let abs_box = find(&lay.root, abs).expect("abs box laid out");
        assert_eq!(abs_box.rect.x, 30.0);
        assert_eq!(abs_box.rect.y, 40.0);
        assert_eq!(abs_box.rect.width, 50.0);
        assert_eq!(abs_box.rect.height, 60.0);
        let sib_box = find(&lay.root, sibling).expect("sibling box");
        assert_eq!(sib_box.rect.y, 0.0);
        let parent_box = find(&lay.root, parent).expect("parent box");
        // Parent height = sibling only (10px), absolute adds nothing.
        assert_eq!(parent_box.rect.height, 10.0);
    }

    use super::*;
    use feather_css::parse_stylesheet;

    fn build(html: &str, css: &str) -> (Document, Layout) {
        let mut doc = Document::new();
        feather_html::Parser::new()
            .parse(html, &mut doc)
            .expect("parse");
        let sheet = parse_stylesheet(css, 800);
        let styles = feather_css::compute_styles(&doc, &sheet, 800);
        let lay = layout(&doc, &styles, 800.0);
        (doc, lay)
    }

    fn find<'a>(b: &'a LayoutBox, tag: &str, doc: &Document) -> Option<&'a LayoutBox> {
        if doc.tag_name(b.node).eq_ignore_ascii_case(tag) {
            return Some(b);
        }
        b.children.iter().find_map(|c| find(c, tag, doc))
    }

    #[test]
    fn column_flex_indefinite_height_treats_flex1_basis_percent_as_auto() {
        // Google regression: #gb-main { flex-direction: column } with
        // indefinite height and #n0tgWb { flex: 1 } (flex-basis: 0%).
        // Footer must sit BELOW the main content, never at y=0 over it.
        let html = "<div class=col><div class=main><p>Hero</p><p>Search</p></div><footer class=foot>Footer</footer></div>";
        let css = ".col { display: flex; flex-direction: column; } .main { flex: 1; } p { margin: 0; font-size: 20px; line-height: 1.5; } .foot { margin: 0; }";
        let (doc, lay) = build(html, css);
        let main_b = find_by_class(&lay.root, "main", &doc).expect("main box");
        let foot_b = find_by_class(&lay.root, "foot", &doc).expect("foot box");
        assert!(
            main_b.rect.height >= 40.0,
            "flex:1 main collapsed to {}: {main_b:?}",
            main_b.rect.height
        );
        assert!(
            foot_b.rect.y >= main_b.rect.y + main_b.rect.height - 0.5,
            "footer overlaps main: main={:?} foot={:?}",
            main_b.rect,
            foot_b.rect
        );
    }

    fn find_by_class<'a>(b: &'a LayoutBox, cls: &str, doc: &Document) -> Option<&'a LayoutBox> {
        if doc
            .get_attr(b.node, "class")
            .is_some_and(|c| c.split_whitespace().any(|t| t == cls))
        {
            return Some(b);
        }
        b.children.iter().find_map(|c| find_by_class(c, cls, doc))
    }

    #[test]
    fn select_renders_only_selected_option() {
        let html = "<select><option>Afrikaans</option><option selected>English</option><option>Shqip</option></select>";
        let (_doc, lay) = build(html, "select { display: inline-block; }");
        fn collect(b: &LayoutBox, out: &mut Vec<String>) {
            if b.kind == BoxKind::Text {
                out.push(b.text.clone());
            }
            for c in &b.children {
                collect(c, out);
            }
        }
        let mut texts = Vec::new();
        collect(&lay.root, &mut texts);
        assert!(
            texts.iter().any(|t| t.contains("English")),
            "selected option missing: {texts:?}"
        );
        assert!(
            !texts
                .iter()
                .any(|t| t.contains("Afrikaans") || t.contains("Shqip")),
            "unselected options leaked: {texts:?}"
        );
    }

    #[test]
    fn grid_emits_bare_text_and_defers_positioned_child() {
        let html = "<div class=g>ChatGPT<span class=badge>New</span></div>";
        let css =
            ".g { display: inline-grid; } .badge { position: absolute; left: 5px; top: 6px; }";
        let (_doc, lay) = build(html, css);
        fn collect(b: &LayoutBox, out: &mut Vec<String>) {
            if b.kind == BoxKind::Text {
                out.push(b.text.clone());
            }
            for c in &b.children {
                collect(c, out);
            }
        }
        let mut texts = Vec::new();
        collect(&lay.root, &mut texts);
        assert!(
            texts.iter().any(|t| t.contains("ChatGPT")),
            "bare grid text missing: {texts:?}"
        );
        assert!(
            texts.iter().any(|t| t.contains("New")),
            "positioned grid child missing: {texts:?}"
        );
    }

    #[test]
    fn closed_menu_inline_text_does_not_leak() {
        // GitHub mobile header shape: inline ancestors (nav/li/a)
        // wrapping a closed dropdown (opacity:0;visibility:hidden).
        // The closed subtree's text must not appear in any painted
        // (visible, opacity>0) Text box under the header.
        let html = "<header><nav><ul><li><div class=wrap><button>Products</button><div class=dd><span>SecretWord</span></div></div></li></ul></nav></header><p>VisiblePara</p>";
        let css = ".dd { opacity: 0; visibility: hidden; position: fixed; } p { margin: 0; }";
        let (_doc, lay) = build(html, css);
        fn texts(b: &LayoutBox, out: &mut Vec<String>) {
            if b.kind == BoxKind::Text {
                out.push(format!("{}|vis={}|op={}", b.text, b.visible, b.opacity));
            }
            for c in &b.children {
                texts(c, out);
            }
        }
        let mut all = Vec::new();
        texts(&lay.root, &mut all);
        // No VISIBLE text box may contain the secret word...
        for line in &all {
            if line.contains("SecretWord") {
                assert!(
                    line.contains("vis=false") || line.contains("op=0"),
                    "leaked visible text: {line}"
                );
            }
        }
        // ...and the visible paragraph still paints.
        assert!(all
            .iter()
            .any(|l| l.contains("VisiblePara") && l.contains("vis=true")));
    }

    #[test]
    fn closed_menu_visible_descendant_still_hidden_by_group() {
        // Closeout7 regression (device-verified GitHub): a
        // visibility:visible;opacity:1 descendant inside an
        // opacity:0 ancestor must NOT paint (opacity groups kill
        // the subtree; visibility override cannot resurrect it).
        // Layout lifts this text into an ancestor inline run, so
        // per-node collector/gate filtering must suppress it.
        let html = "<header><div class=dd><span class=inner>SecretWord</span></div></header><p>VisiblePara</p>";
        let css = ".dd { opacity: 0; visibility: hidden; } .inner { visibility: visible; opacity: 1; } p { margin: 0; }";
        let (_doc, lay) = build(html, css);
        fn texts(b: &LayoutBox, out: &mut Vec<String>) {
            if b.kind == BoxKind::Text {
                out.push(format!("{}|vis={}|op={}", b.text, b.visible, b.opacity));
            }
            for c in &b.children {
                texts(c, out);
            }
        }
        let mut all = Vec::new();
        texts(&lay.root, &mut all);
        // Strict: no text box may carry the secret at all.
        assert!(
            !all.iter().any(|l| l.contains("SecretWord")),
            "secret text box exists (lift leak): {all:?}"
        );
        assert!(all
            .iter()
            .any(|l| l.contains("VisiblePara") && l.contains("vis=true")));
    }

    #[test]
    fn hidden_header_direct_text_does_not_lift() {
        // GitHub device residual (926ca69): header button labels
        // ("Navigation Menu", "Sign in") inside a visually-hidden
        // (visibility:hidden, no re-show) wrapper emitted as
        // visible in-flow text via the block direct-text arm.
        // ancestor_text_hidden must suppress the lifted run,
        // while plain visible header text still paints. Strict:
        // no Text box may carry the secrets at all (a vis=false
        // box would pass a paint-only assert pre-fix).
        let html = "<header><div class=vh><button>Navigation Menu</button><a>Sign in</a></div><span>HomeLabel</span></header><div class=vh>BlockSecret<span class=reshow>ReshowWord</span></div><p>VisiblePara</p>";
        let css = ".vh { visibility: hidden; } .reshow { visibility: visible; } p { margin: 0; }";
        let (_doc, lay) = build(html, css);
        fn texts(b: &LayoutBox, out: &mut Vec<String>) {
            if b.kind == BoxKind::Text {
                out.push(format!("{}|vis={}|op={}", b.text, b.visible, b.opacity));
            }
            for c in &b.children {
                texts(c, out);
            }
        }
        let mut all = Vec::new();
        texts(&lay.root, &mut all);
        // BlockSecret (bare direct text) is suppressed strictly at
        // the gate above: no box at all. The header labels ride the
        // inline-block ELEMENT path (button/a), which emits
        // vis=false boxes under the hidden wrapper; paint prunes
        // !visible + opacity:0 subtrees, so they never paint. The
        // contract here is no-VISIBLE-box for the element path.
        assert!(
            !all.iter().any(|l| l.contains("BlockSecret")),
            "hidden bare text box exists: {all:?}"
        );
        for secret in ["Navigation Menu", "Sign in"] {
            assert!(
                !all.iter()
                    .any(|l| l.contains(secret) && l.contains("vis=true")),
                "hidden header text painted visible: {secret} in {all:?}"
            );
        }
        assert!(all
            .iter()
            .any(|l| l.contains("HomeLabel") && l.contains("vis=true")));
        assert!(all
            .iter()
            .any(|l| l.contains("VisiblePara") && l.contains("vis=true")));
        // CSS2.1 re-show: bare direct text under .vh is dropped.
        // The descendant text is collected (collector descends for
        // re-show); assert presence of the string only — flush
        // marks lifted boxes by first-contributor visibility, so
        // vis= here is provenance, not the property under test
        // (strict absence of BlockSecret above is).
        assert!(all.iter().any(|l| l.contains("ReshowWord")));
    }

    #[test]
    fn sr_only_clipped_label_does_not_lift() {
        // Device residual (ad840365): Primer sr-only labels
        // ("Navigation Menu", "Sign in") inside inline-block
        // header controls paint in-flow. The idiom combines
        // position:absolute + 1px size + overflow:hidden +
        // clip/clip-path; only the clip term distinguishes it
        // from a legit 1px icon box, so clip/clip-path fully-
        // clipping values are a group kill (no re-show).
        let html = "<header><button class=t><span class=sr>Navigation Menu</span></button><a class=t><span class=cpl>SrClipSecret</span>Sign in</a><span class=icon>IconText</span><span>HomeLabel</span></header>";
        let css = ".t { display: inline-block; } .sr { position: absolute; width: 1px; height: 1px; overflow: hidden; clip: rect(0, 0, 0, 0); margin: -1px; } .cpl { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); } .icon { display: inline-block; width: 1px; height: 1px; }";
        let (_doc, lay) = build(html, css);
        fn texts(b: &LayoutBox, out: &mut Vec<String>) {
            if b.kind == BoxKind::Text {
                out.push(format!("{}|vis={}|op={}", b.text, b.visible, b.opacity));
            }
            for c in &b.children {
                texts(c, out);
            }
        }
        let mut all = Vec::new();
        texts(&lay.root, &mut all);
        // Strict: sr-only text produces NO Text box at all on
        // either clip spelling (both collector and block/flex
        // paths consult the group kill before append).
        assert!(
            !all.iter().any(|l| l.contains("Navigation Menu")),
            "sr-only rect-clipped text box exists: {all:?}"
        );
        assert!(
            !all.iter().any(|l| l.contains("SrClipSecret")),
            "sr-only inset-clipped text box exists: {all:?}"
        );
        // Negative control: a 1px inline-block WITHOUT clip is a
        // legit icon box — its text still paints; sibling visible
        // header text is kept.
        assert!(all
            .iter()
            .any(|l| l.contains("IconText") && l.contains("vis=true")));
        assert!(all
            .iter()
            .any(|l| l.contains("HomeLabel") && l.contains("vis=true")));
        assert!(all
            .iter()
            .any(|l| l.contains("Sign in") && l.contains("vis=true")));
    }

    #[test]
    fn flex_anonymous_text_under_hidden_ancestor_suppressed() {
        // Flex anonymous items consulted only the parent style:
        // bare text under a visibility:hidden ancestor emitted a
        // visible box. The item-creation gate must drop it, while
        // a visibility:visible re-show descendant still paints
        // (CSS2.1 override) and sibling visible text is kept.
        let html = "<div class=hid><div class=row>FlexSecret</div></div><div class=hid><div class=reshow><div class=row>ReshowBare</div></div></div><div class=row><span class=reshow>ReshowWord</span>FlexVisible</div>";
        let css =
            ".hid { visibility: hidden; } .row { display: flex; } .reshow { visibility: visible; }";
        let (_doc, lay) = build(html, css);
        fn texts(b: &LayoutBox, out: &mut Vec<String>) {
            if b.kind == BoxKind::Text {
                out.push(format!("{}|vis={}|op={}", b.text, b.visible, b.opacity));
            }
            for c in &b.children {
                texts(c, out);
            }
        }
        let mut all = Vec::new();
        texts(&lay.root, &mut all);
        assert!(
            !all.iter().any(|l| l.contains("FlexSecret")),
            "flex hidden-ancestor text box exists: {all:?}"
        );
        assert!(all
            .iter()
            .any(|l| l.contains("FlexVisible") && l.contains("vis=true")));
        assert!(all
            .iter()
            .any(|l| l.contains("ReshowWord") && l.contains("vis=true")));
        // True bare-text re-show: anonymous flex text whose
        // nearest styled ancestor chain re-shows must paint.
        assert!(all
            .iter()
            .any(|l| l.contains("ReshowBare") && l.contains("vis=true")));
    }

    #[test]
    fn grid_bare_text_under_hidden_ancestor_suppressed() {
        // Grid bare-text emitter used parent_style only; text
        // under a visibility:hidden ancestor emitted visible.
        // The emitter gate must drop it; visible grid text in a
        // sibling grid still emits.
        let html =
            "<div class=hid><div class=g>GridSecret</div></div><div class=g>GridVisible</div>";
        let css = ".hid { visibility: hidden; } .g { display: grid; }";
        let (_doc, lay) = build(html, css);
        fn texts(b: &LayoutBox, out: &mut Vec<String>) {
            if b.kind == BoxKind::Text {
                out.push(format!("{}|vis={}|op={}", b.text, b.visible, b.opacity));
            }
            for c in &b.children {
                texts(c, out);
            }
        }
        let mut all = Vec::new();
        texts(&lay.root, &mut all);
        assert!(
            !all.iter().any(|l| l.contains("GridSecret")),
            "grid hidden-ancestor text box exists: {all:?}"
        );
        assert!(all
            .iter()
            .any(|l| l.contains("GridVisible") && l.contains("vis=true")));
    }

    #[test]
    fn block_stacking_and_margins() {
        let (doc, lay) = build(
            "<div id=a>one</div><div id=b>two</div>",
            "div { margin: 10px; }",
        );
        let a = find(&lay.root, "div", &doc).expect("a");
        assert!(a.rect.height > 0.0);
        assert_eq!(a.margin, (10.0, 10.0, 10.0, 10.0));
    }

    #[test]
    fn text_wraps_inside_container() {
        let (doc, lay) = build(
            "<p>hello world this is a wrap test</p>",
            "p { width: 80px; }",
        );
        let p = find(&lay.root, "p", &doc).expect("p");
        assert!(p.children.iter().any(|c| c.kind == BoxKind::Text));
        assert!(p.rect.width <= 200.0);
    }

    #[test]
    fn flex_column_center_overflows_symmetrically() {
        let (doc, lay) = build(
            "<div class=col><p>ChatGPT is AI. By using it, you agree to our Terms and Privacy</p></div>",
            ".col { display: flex; flex-direction: column; align-items: center; width: 200px; } p { margin: 0; white-space: nowrap; }",
        );
        let col = find(&lay.root, "div", &doc).expect("col");
        assert!(!col.children.is_empty());
        let child_center = col
            .children
            .iter()
            .map(|c| c.rect.x + c.rect.width / 2.0)
            .fold(0.0f32, f32::max);
        let box_center = col.rect.x + col.rect.width / 2.0;
        // The oversized child/line spills both edges (centered), not
        // pinned left at x == container.x.
        assert!(
            (child_center - box_center).abs() < 2.0 || child_center >= box_center,
            "child {child_center} box {box_center}"
        );
        let p = find(&lay.root, "p", &doc).expect("p");
        assert!(
            p.rect.x < col.rect.x || (p.rect.x + p.rect.width / 2.0 - box_center).abs() < 2.0,
            "p rect {:?} col {:?}",
            p.rect,
            col.rect
        );
    }

    #[test]
    fn fixed_auto_width_clamps_intrinsic_to_containing_block() {
        // position:fixed with auto width/right must shrink-to-fit
        // within the viewport, not size to intrinsic text width; a
        // width:100% paragraph inside should wrap/center in the test viewport.
        let (doc, lay) = build(
            "<div class=fixed><p>ChatGPT is AI. By using it, you agree to our Terms and Privacy Policy</p></div>",
            ".fixed { position: fixed; bottom: 0; } p { width: 100%; margin: 0 auto; text-align: center; }",
        );
        let fixed = find(&lay.root, "div", &doc).expect("fixed");
        assert!(
            fixed.rect.width <= 800.0 + 0.5,
            "fixed width {}",
            fixed.rect.width
        );
        let p = find(&lay.root, "p", &doc).expect("p");
        assert!(p.rect.width <= 800.0 + 0.5, "p width {}", p.rect.width);
    }

    #[test]
    fn flex_row_center_overflow_spills_symmetrically() {
        let (doc, lay) = build(
            "<div class=row><p>ChatGPT is AI. By using it, you agree to our Terms and Privacy</p></div>",
            ".row { display: flex; justify-content: center; width: 200px; } p { margin: 0; white-space: nowrap; }",
        );
        let row = find(&lay.root, "div", &doc).expect("row");
        let p = find(&lay.root, "p", &doc).expect("p");
        let row_center = row.rect.x + row.rect.width / 2.0;
        let p_center = p.rect.x + p.rect.width / 2.0;
        assert!(
            (p_center - row_center).abs() < 2.0,
            "p {p_center} row {row_center}"
        );
    }

    #[test]
    fn flex_row_places_side_by_side() {
        let (doc, lay) = build(
            "<div class=row><span>a</span><span>b</span></div>",
            ".row { display: flex; } span { width: 40px; }",
        );
        let row = find(&lay.root, "div", &doc).expect("row");
        assert_eq!(row.kind, BoxKind::Flex);
        assert!(row.children.len() >= 2);
        assert!(row.children[0].rect.x < row.children[1].rect.x);
    }

    #[test]
    fn borrowed_style_lookup_preserves_geometry() {
        // Style-less elements (no matching rules) must lay out exactly as
        // with a defaulted cloned style; styled floats/flex items too.
        let (doc, lay) = build(
            "<div class=plain>one</div><div class=wide>two</div><span>three</span>",
            ".wide { width: 120px; }",
        );
        let plain = find(&lay.root, "div", &doc).expect("plain");
        assert!(plain.rect.height > 0.0);
        assert!(plain.rect.x >= 0.0);
        let span = find(&lay.root, "span", &doc).expect("span");
        assert!(span.rect.width > 0.0);

        let (doc2, lay2) = build(
            "<div class=fl>flt</div><p>after float text here</p>",
            ".fl { float: left; width: 60px; }",
        );
        let fl = find(&lay2.root, "div", &doc2).expect("float");
        assert_eq!(fl.rect.width, 60.0);
        assert!(fl.rect.x < 800.0);
    }

    #[test]
    fn display_none_subtree_skipped() {
        let (doc, lay) = build(
            "<div class=hide>gone</div><p>here</p>",
            ".hide { display: none; }",
        );
        let dump = format!("{:?}", lay.root.rect);
        let _ = dump;
        assert!(find(&lay.root, "p", &doc).is_some());
    }

    #[test]
    fn flex_wrap_and_justify_space_between() {
        let (doc, lay) = build(
            "<div class=row><span>a</span><span>b</span><span>c</span></div>",
            ".row { display: flex; flex-wrap: wrap; width: 100px; justify-content: space-between; } span { width: 40px; height: 10px; }",
        );
        let row = find(&lay.root, "div", &doc).expect("row");
        assert_eq!(row.children.len(), 3);
        assert!(row.children[0].rect.y < row.children[2].rect.y);
    }

    #[test]
    fn flex_column_and_grow() {
        let (doc, lay) = build(
            "<div class=col><div class=a>a</div><div class=b>b</div></div>",
            ".col { display: flex; flex-direction: column; width: 100px; height: 200px; } .a { flex: 1; } .b { height: 20px; }",
        );
        let col = find(&lay.root, "div", &doc).expect("col");
        assert_eq!(col.children.len(), 2);
        assert!(col.children[0].rect.height > 100.0);
        assert!(col.children[1].rect.y > col.children[0].rect.y);
    }

    #[test]
    fn lane32_borrowed_flex_styles_preserve_geometry() {
        // Lane 32 perf pin: flex items borrow their computed style
        // (clone only in compose_item_style); sized floats borrow
        // too. Geometry must match the pre-change cloning layout:
        // row side-by-side, column grow splits leftover height,
        // explicit widths survive the borrowed float path.
        let (doc, lay) = build(
            "<div class=row><span>a</span><span>b</span></div>",
            ".row { display: flex; } span { width: 40px; height: 10px; }",
        );
        let row = find(&lay.root, "div", &doc).expect("row");
        assert_eq!(row.kind, BoxKind::Flex);
        assert_eq!(row.children.len(), 2);
        assert!(row.children[0].rect.x < row.children[1].rect.x);
        assert_eq!(row.children[0].rect.width, 40.0);
        assert_eq!(row.children[1].rect.width, 40.0);

        let (doc2, lay2) = build(
            "<div class=col><div class=a>a</div><div class=b>b</div></div>",
            ".col { display: flex; flex-direction: column; width: 100px; height: 200px; } .a { flex: 1; } .b { height: 20px; }",
        );
        let col = find(&lay2.root, "div", &doc2).expect("col");
        assert_eq!(col.children.len(), 2);
        assert!(col.children[0].rect.height > 100.0);
        assert!(col.children[1].rect.y > col.children[0].rect.y);

        // Column probe path (no explicit height on the grow item):
        // content_main comes from a probe layout_block on the
        // composed style, still borrowed at FlexItem construction.
        let (doc3, lay3) = build(
            "<div class=col><div class=a>aaaa</div><div class=b>b</div></div>",
            ".col { display: flex; flex-direction: column; width: 100px; } .a { flex-basis: auto; }",
        );
        let col3 = find(&lay3.root, "div", &doc3).expect("col");
        assert_eq!(col3.children.len(), 2);
        assert!(col3.children[0].rect.height > 0.0);
        assert!(col3.children[1].rect.y > col3.children[0].rect.y);

        // Explicit-width float takes the borrowed-style path and
        // keeps its exact width; auto-width float takes the clone path.
        let (doc4, lay4) = build(
            "<div class=fl>flt</div><p>after float text here</p>",
            ".fl { float: left; width: 60px; }",
        );
        let fl = find(&lay4.root, "div", &doc4).expect("float");
        assert_eq!(fl.rect.width, 60.0);
        let (doc5, lay5) = build(
            "<div class=fl>flt</div><p>after float text here</p>",
            ".fl { float: left; }",
        );
        let fl5 = find(&lay5.root, "div", &doc5).expect("float");
        assert!(fl5.rect.width > 0.0 && fl5.rect.width < 800.0);
    }

    #[test]
    fn lane46_inline_flush_wrap_first_line_lossless() {
        // Lane 46 perf pin: the inline flush now consumes
        // `wrap_first_line` slices line-by-line instead of
        // re-wrapping all remaining text per line. Geometry and
        // line texts must match the legacy re-wrap loop exactly:
        // greedy packing across lines, whole-word overflow for long words,
        // justified/centered offsets, and float-shortened lines.
        let para = "one two three four five six seven eight nine ten eleven twelve";
        let (doc, lay) = build(&format!("<p>{para}</p>"), "p { width: 90px; margin: 0; }");
        let p = find(&lay.root, "p", &doc).expect("p");
        assert!(p.children.len() >= 3, "lines: {}", p.children.len());
        for (i, line_box) in p.children.iter().enumerate() {
            assert_eq!(line_box.kind, BoxKind::Text);
            assert!(!line_box.text.is_empty(), "line {i} empty");
            assert!(line_box.rect.width > 0.0, "line {i} width");
            if i > 0 {
                assert!(
                    line_box.rect.y > p.children[i - 1].rect.y,
                    "line {i} stacks"
                );
            }
        }
        // Joined line texts reconstruct the paragraph words in order
        // (single-space joins, no word lost/duplicated/reordered).
        let joined = p
            .children
            .iter()
            .map(|b| b.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(joined, para);

        // Long single word wider than the box: words overflow whole
        // (CSS forbids char-breaking without break-word — pin the
        // closeout4 behavior: one overflowing line, no char splits).
        let long = "abcdefghij".repeat(4);
        let (doc2, lay2) = build(&format!("<p>{long}</p>"), "p { width: 60px; margin: 0; }");
        let p2 = find(&lay2.root, "p", &doc2).expect("p2");
        assert_eq!(p2.children.len(), 1);
        assert_eq!(p2.children[0].text, long);

        // Centered overflow spills both edges symmetrically.
        let (doco, layo) = build(
            "<p>hi there friend</p>",
            "p { width: 50px; margin: 0; text-align: center; white-space: nowrap; }",
        );
        let po = find(&layo.root, "p", &doco).expect("overflow p");
        let line = po.children.first().expect("line");
        let line_center = line.rect.x + line.rect.width / 2.0;
        let box_center = po.rect.x + po.rect.width / 2.0;
        assert!(
            (line_center - box_center).abs() < 1.0,
            "center {line_center} box {box_center}"
        );
        assert!(line.rect.x < po.rect.x, "left edge spills");

        // Centered text still offsets within the line box.
        let (doc3, lay3) = build(
            "<p>hi there friend</p>",
            "p { width: 200px; margin: 0; text-align: center; }",
        );
        let p3 = find(&lay3.root, "p", &doc3).expect("p3");
        assert!(!p3.children.is_empty());
        assert!(p3.children[0].rect.x > p3.rect.x, "center offset");

        // Float-shortened first lines keep their narrowed x/width.
        let (doc4, lay4) = build(
            "<div class=float></div><p>wrap around the float here</p>",
            ".float { float: left; width: 100px; height: 200px; } p { margin: 0; }",
        );
        let p4 = find(&lay4.root, "p", &doc4).expect("p4");
        let first_line = p4.children.first().expect("first line");
        assert!(first_line.rect.x > 8.0, "float-shifted x");
        let joined4 = p4
            .children
            .iter()
            .map(|b| b.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(joined4, "wrap around the float here");
    }

    #[test]
    fn lane58_inline_text_streams_lossless() {
        // Lane 58 perf pin (A4/FR-A3, X3/FR-X2): layout's inline
        // runs stream each inline element's subtree text straight
        // into the line buffer (`append_text_content`) instead of
        // allocating a per-node `text_content` String. Line texts
        // and geometry must match the legacy build exactly:
        // inline-element joins (one separator space, nested
        // elements flattened in document order), empty inline
        // elements (no separator space, no line), and wrapping
        // across inline boundaries.
        fn joined_texts(b: &LayoutBox) -> Vec<String> {
            let mut out: Vec<String> = Vec::new();
            if b.kind == BoxKind::Text {
                out.push(b.text.clone());
            } else {
                for c in &b.children {
                    out.extend(joined_texts(c));
                }
            }
            out
        }

        // Inline joins: text, <b>, nested <i><span>, trailing text —
        // each non-empty contribution preceded by exactly one space.
        let (doc, lay) = build(
            "<p>alpha <b>bravo</b> <i><span>charlie</span></i> delta</p>",
            "p { width: 400px; margin: 0; }",
        );
        let p = find(&lay.root, "p", &doc).expect("p");
        let joined = joined_texts(p).join(" ");
        assert_eq!(joined, "alpha bravo charlie delta");
        // Oracle: the same paragraph flattened via text_content.
        let p_node = doc.find_first_by_tag("p").expect("p node");
        let oracle_text = doc.text_content(p_node);
        let oracle: Vec<&str> = oracle_text.split_whitespace().collect();
        assert_eq!(oracle.join(" "), joined);

        // Empty inline elements contribute no text and no separator:
        // a paragraph of only an empty <span> lays out no text lines.
        let (_doc2, lay2) = build(
            "<p><span></span><b></b></p><p>kept</p>",
            "p { width: 200px; margin: 0; }",
        );
        let all = joined_texts(&lay2.root);
        assert_eq!(all, vec!["kept".to_string()]);

        // Wrapping across inline boundaries keeps every word once,
        // in order (same multi-line shape as the lane-46 pin).
        let (doc3, lay3) = build(
            "<p>one <b>two three</b> four <i>five six</i> seven eight nine</p>",
            "p { width: 110px; margin: 0; }",
        );
        let p3 = find(&lay3.root, "p", &doc3).expect("p3");
        assert!(p3.children.len() >= 2, "lines: {}", p3.children.len());
        let joined3 = joined_texts(p3).join(" ");
        assert_eq!(joined3, "one two three four five six seven eight nine");
        for line_box in &p3.children {
            assert_eq!(line_box.kind, BoxKind::Text);
            assert!(!line_box.text.is_empty());
            assert!(line_box.rect.width > 0.0);
        }
    }

    #[test]
    fn lane56_inline_element_text_streaming_lossless() {
        // Lane 56 perf pin (A4/FR-A3, A5, X3/FR-X2): the inline
        // flush streams each inline element's subtree text via
        // `append_text_content` instead of building a throwaway
        // `text_content` String per element. Line texts and
        // geometry must match the legacy build-then-copy loop:
        // nested inline elements contribute in document order with
        // exactly one separator space between non-empty pieces,
        // and empty inline elements add nothing (no stray gap).
        fn joined_texts(b: &LayoutBox) -> Vec<String> {
            b.children
                .iter()
                .filter(|c| c.kind == BoxKind::Text)
                .map(|c| c.text.clone())
                .collect()
        }

        // Direct text + two inline elements: pieces join in order.
        let (doc, lay) = build(
            "<p>alpha <span>beta</span> gamma <em>delta</em></p>",
            "p { width: 400px; margin: 0; }",
        );
        let p = find(&lay.root, "p", &doc).expect("p");
        assert_eq!(joined_texts(p).join(" "), "alpha beta gamma delta");
        assert!(p.children[0].rect.width > 0.0);

        // Nested inline elements flatten in document order.
        let (doc2, lay2) = build(
            "<p>one <span>two <b>three</b> four</span> five</p>",
            "p { width: 400px; margin: 0; }",
        );
        let p2 = find(&lay2.root, "p", &doc2).expect("p2");
        assert_eq!(joined_texts(p2).join(" "), "one two three four five");

        // Empty inline element between pieces: no extra separator,
        // no empty line box.
        let (doc3, lay3) = build(
            "<p>left<span></span>right</p>",
            "p { width: 400px; margin: 0; }",
        );
        let p3 = find(&lay3.root, "p", &doc3).expect("p3");
        let texts3 = joined_texts(p3);
        assert!(texts3.iter().all(|t| !t.is_empty()));
        assert_eq!(texts3.join(" "), "left right");
    }

    #[test]
    fn border_box_sizing_and_borders() {
        let (doc, lay) = build(
            "<div class=box>x</div>",
            ".box { box-sizing: border-box; width: 100px; height: 50px; padding: 10px; border: 5px solid red; }",
        );
        let b = find(&lay.root, "div", &doc).expect("box");
        assert!((b.rect.width - 100.0).abs() < 0.01);
        assert!((b.rect.height - 50.0).abs() < 0.01);
        assert_eq!(b.border, (5.0, 5.0, 5.0, 5.0));
    }

    #[test]
    fn border_box_min_max_dimensions_include_padding_and_border() {
        let (doc, lay) = build(
            "<a class=pill>Sign in</a>",
            ".pill { box-sizing: border-box; display: inline-block; font-size: 14px; line-height: 1.2; min-width: 85px; min-height: 40px; padding: 10px 24px; border: 1px solid #000; }",
        );
        let pill = find(&lay.root, "a", &doc).expect("pill");
        assert!(
            (pill.rect.height - 40.0).abs() < 0.5,
            "expected border-box height 40, got {}",
            pill.rect.height
        );
        assert!(
            pill.rect.width >= 85.0,
            "expected border-box width >= 85, got {}",
            pill.rect.width
        );
    }

    #[test]
    fn float_left_shortens_text_and_clear_moves_below() {
        let (doc, lay) = build(
            "<div class=float></div><p>wrap around the float</p><div class=clear>after</div>",
            ".float { float: left; width: 100px; height: 200px; } p { margin: 0; } .clear { clear: both; }",
        );
        let p = find(&lay.root, "p", &doc).expect("p");
        let text = p.children.first().expect("text line");
        assert!(text.rect.x > 8.0);
        let clear = find(&lay.root, "div", &doc).expect("float");
        assert!(clear.rect.height >= 100.0);
    }

    #[test]
    fn relative_position_offsets_without_moving_flow() {
        let (doc, lay) = build(
            "<div class=a>a</div><div class=b>b</div>",
            ".a { position: relative; left: 20px; top: 5px; height: 10px; } .b { height: 10px; }",
        );
        let a = find(&lay.root, "div", &doc).expect("a");
        assert!(a.rect.x >= 20.0);
    }

    #[test]
    fn a9_transform_resolves_to_affine_paint_translation_only() {
        let (doc, lay) = build(
            "<div class=t>x</div><p>y</p>",
            ".t { transform: translate(30px, 5px); width: 40px; height: 20px; }",
        );
        let t = find(&lay.root, "div", &doc).expect("t");
        // Layout flow unchanged; affine carries the translation.
        assert!((t.transform.e - 30.0).abs() < 0.01, "tx {}", t.transform.e);
        assert!((t.transform.f - 5.0).abs() < 0.01, "ty {}", t.transform.f);
        assert!((t.transform.a - 1.0).abs() < 0.01);
    }

    #[test]
    fn g4_rtl_text_align_start_resolves_right() {
        // G4-lite: direction rtl flips text-align:start to right alignment.
        let (doc, lay) = build(
            "<div class=r><p>hi</p></div>",
            ".r { direction: rtl; text-align: start; width: 200px; } p { margin: 0; }",
        );
        let p = find(&lay.root, "p", &doc).expect("p");
        assert_eq!(p.direction, feather_css::Direction::Rtl);
        let text = p.children.first().expect("text");
        // Right-aligned: text starts well right of the container's content x.
        assert!(
            text.rect.x > 50.0,
            "rtl start should right-align, x={}",
            text.rect.x
        );
    }

    #[test]
    fn inline_block_siblings_flow_horizontally_and_center() {
        let (doc, lay) = build(
            "<div class=wrap><span class=a></span><span class=b></span></div>",
            ".wrap { width: 200px; text-align: center; } body { margin: 0; } .a { display: inline-block; width: 40px; height: 20px; } .b { display: inline-block; width: 60px; height: 40px; }",
        );
        let wrap = find(&lay.root, "div", &doc).expect("wrap");
        let a = &wrap.children[0];
        let b = &wrap.children[1];
        assert!(
            (b.rect.x - (a.rect.x + a.rect.width)).abs() < 0.5,
            "siblings should sit side-by-side: a={:?} b={:?}",
            a.rect,
            b.rect
        );
        assert!(
            (a.rect.x - 50.0).abs() < 0.5,
            "row of 100px in 200px should center at x=50, got {}",
            a.rect.x
        );
    }

    #[test]
    fn absolute_backdrop_keeps_dom_paint_order_in_grid_and_flex() {
        let (doc, lay) = build(
            "<header class=g><span class=bg></span><div class=fg>hi</div></header>",
            ".g { display: grid; position: relative; } .bg { position: absolute; top: 0; left: 0; width: 100px; height: 40px; } .fg { width: 50px; }",
        );
        let hdr = find(&lay.root, "header", &doc).expect("header");
        assert_eq!(hdr.children.len(), 2);
        assert_eq!(doc.tag_name(hdr.children[0].node), "span");
        assert_eq!(doc.tag_name(hdr.children[1].node), "div");
    }

    #[test]
    fn intrinsic_width_sees_through_display_contents() {
        let (doc, lay) = build(
            "<div class=wrap><div class=c><span class=inner>Open app</span></div></div>",
            ".wrap { display: inline-flex; } .c { display: contents; } .inner { font-size: 14px; }",
        );
        let wrap = find(&lay.root, "div", &doc).expect("wrap");
        assert!(
            wrap.rect.width > 30.0,
            "display:contents should contribute intrinsic width, got {}",
            wrap.rect.width
        );
    }

    #[test]
    fn floated_border_box_button_honors_min_height() {
        let (doc, lay) = build(
            "<button class=b><i class=ic>Search</i></button>",
            ".b { float: right; box-sizing: border-box; min-height: 44px; padding: 8px 16px; border: 1px solid #000; } .ic { display: inline-block; width: 22px; height: 22px; text-indent: -9999px; }",
        );
        let btn = find(&lay.root, "button", &doc).expect("button");
        assert!(
            (btn.rect.height - 44.0).abs() < 0.5,
            "floated border-box button should be 44px tall, got {}",
            btn.rect.height
        );
    }

    #[test]
    fn flex_item_border_box_honors_min_height() {
        let (doc, lay) = build(
            "<div class=row><button class=b><i class=ic></i></button></div>",
            ".row { display: flex; } .b { box-sizing: border-box; min-height: 44px; padding: 8px 16px; border: 1px solid #000; } .ic { display: inline-block; width: 22px; height: 22px; }",
        );
        let btn = find(&lay.root, "button", &doc).expect("button");
        assert!(
            (btn.rect.height - 44.0).abs() < 0.5,
            "flex item border-box button should be 44px tall, got {}",
            btn.rect.height
        );
    }

    #[test]
    fn right_float_sits_beside_inline_block_with_negative_margin() {
        let (doc, lay) = build(
            "<fieldset class=fs><div class=si></div><button class=b></button></fieldset>",
            ".fs { margin: 0 66px 0 0; padding: 0; border: 0; } \
             .si { display: inline-block; width: 100%; height: 44px; margin-right: -66px; } \
             .b { float: right; box-sizing: border-box; width: 56px; height: 44px; padding: 0; border: 0; }",
        );
        let si = find(&lay.root, "div", &doc).expect("search-input");
        let btn = find(&lay.root, "button", &doc).expect("button");
        assert!(
            (btn.rect.y - si.rect.y).abs() < 0.5,
            "right float should share row y with inline-block sibling: si={:?} btn={:?}",
            si.rect,
            btn.rect
        );
    }

    #[test]
    fn block_margin_auto_centers_horizontally() {
        let (doc, lay) = build(
            "<div class=box>hi</div>",
            "body { margin: 0; } .box { width: 160px; margin: 0 auto; }",
        );
        let bx = find(&lay.root, "div", &doc).expect("div");
        // Default layout() viewport width in build() helper; verify centered.
        let expected_x = (lay.viewport_width - 160.0) * 0.5;
        assert!(
            (bx.rect.x - expected_x).abs() < 0.5,
            "margin: 0 auto should center at x={expected_x}, got {}",
            bx.rect.x
        );
    }

    #[test]
    fn grid_auto_1fr_auto_gives_header_buttons_full_width() {
        let (doc, lay) = build(
            "<header class=h><button class=menu></button><div class=mid></div><div class=acts><span class=a>Open app</span><span class=b>Log in</span></div></header>",
            "body { margin: 0; } .h { display: grid; grid-template-columns: auto 1fr auto; width: 393px; } .menu { width: 44px; height: 44px; } .acts { display: flex; } .a { width: 80px; } .b { width: 65px; }",
        );
        let hdr = find(&lay.root, "header", &doc).expect("header");
        let acts = &hdr.children[2];
        assert!(
            acts.rect.width >= 140.0,
            "auto right grid column should not be crushed to 131px, got {}",
            acts.rect.width
        );
    }

    #[test]
    fn deep_nested_flex_grid_intrinsic_width_is_bounded_and_ignores_percent_padding() {
        let mut html = String::new();
        for _ in 0..30 {
            html.push_str("<div class=g><div class=f>");
        }
        html.push_str("<span class=leaf>ok</span>");
        for _ in 0..30 {
            html.push_str("</div></div>");
        }
        let (_, lay) = build(
            &html,
            ".g { display: grid; grid-template-columns: auto 1fr; padding-left: 10%; } .f { display: flex; margin-left: 5%; }",
        );
        assert!(
            lay.root.rect.width < 10_000.0,
            "percent padding/margin must not inflate intrinsic width to 1e6, got {}",
            lay.root.rect.width
        );
    }

    #[test]
    fn grid_column_span_all_columns_stretches_single_item() {
        let (doc, lay) = build(
            "<form class=f><div class=w><textarea></textarea></div></form>",
            "body { margin: 0; } .f { display: grid; grid-template-columns: auto 1fr auto; width: 393px; padding: 8px; } .w { grid-column: 1 / -1; display: flex; } textarea { width: 100%; height: 22px; }",
        );
        let w = find(&lay.root, "div", &doc).expect("wrapper");
        assert!(
            w.rect.width > 300.0,
            "grid-column: 1 / -1 wrapper should span all columns, got {}",
            w.rect.width
        );
    }

    #[test]
    fn grid_place_items_centers_and_clamps_overflowing_tracks() {
        let (_, lay) = build(
            "<div class=btn><div class=ico></div></div><div class=row><div class=c1></div><div class=c2></div></div>",
            ".btn { display: grid; place-items: center; width: 44px; height: 44px; } .ico { width: 24px; height: 24px; } \
             .row { display: grid; grid-template-columns: 300px 300px; width: 300px; } .c1, .c2 { height: 10px; }",
        );
        let btn = &lay.root.children[0].children[0];
        let ico = &btn.children[0];
        assert!(
            (ico.rect.x - btn.rect.x - 10.0).abs() < 0.5
                && (ico.rect.y - btn.rect.y - 10.0).abs() < 0.5,
            "expected centered 24x24 inside 44x44, got ico={:?} btn={:?}",
            ico.rect,
            btn.rect
        );
        let row = &lay.root.children[0].children[1];
        let c2 = &row.children[1];
        assert!(
            c2.rect.x + c2.rect.width <= row.rect.x + row.rect.width + 0.5,
            "expected overflowing grid columns clamped inside row, got c2={:?} row={:?}",
            c2.rect,
            row.rect
        );
    }
}
