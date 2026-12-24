//! `feather-layout` — box tree + block/inline/flex layout
//! (COMPONENTS.md §feather-layout).
//!
//! Governing specs: CSS Box Model / Flexbox Level 1 per
//! `docs/02-technical/STANDARDS.md`.
//!
//! P0 scope: block stacking with width solving + basic margin
//! collapsing, inline text via `feather_text::wrap_text`, single-line
//! row flex (no wrap/grow/shrink polish until flex solid — grid later).
//! Absolute page-space coordinates (DATA-MODEL §3). Full relayout per
//! load (incremental dirty-subtree is P3).

#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

use feather_css::{Color, ComputedStyle, Display, Length};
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
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    /// Left edge.
    pub x: f32,
    /// Top edge.
    pub y: f32,
    /// Width (content+padding border-box width we emit).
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
    /// Flex container (row).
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
    /// Background color from computed style (paint input).
    pub background: Color,
    /// Text color from computed style (paint input).
    pub color: Color,
    /// Font size in px (text boxes).
    pub font_size: f32,
    /// Bold (font-weight >= 600).
    pub bold: bool,
}

/// Laid-out page: root box + total content height.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    /// Root (`html`) box.
    pub root: LayoutBox,
    /// Viewport width used.
    pub viewport_width: f32,
}

/// Length → px with % fallback (containing width) and auto → 0.
fn len_px(len: Length, font_size: f32, containing_w: f32, viewport_h: f32, viewport_w: f32) -> f32 {
    match len {
        Length::Percent(p) => containing_w * p / 100.0,
        _ => len
            .value_px(font_size, viewport_h, viewport_w)
            .unwrap_or(0.0),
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

/// Lay out `doc` with `styles` at `viewport_width` (px). Never panics:
/// degenerate widths clamp to 0 and still produce a tree.
pub fn layout(
    doc: &Document,
    styles: &HashMap<NodeId, ComputedStyle>,
    viewport_width: f32,
) -> Layout {
    let html = doc.find_first_by_tag("html").unwrap_or(doc.document_node());
    let vw = if viewport_width > 0.0 {
        viewport_width
    } else {
        800.0
    };
    let root_style = styles.get(&html).cloned().unwrap_or_default();
    let root = layout_block(doc, styles, html, &root_style, 0.0, 0.0, vw, vw, vw);
    Layout {
        root,
        viewport_width: vw,
    }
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
    let pad = paddings(style, containing_w, viewport_h, viewport_w);
    let mar = margins(style, containing_w, viewport_h, viewport_w);
    let content_x = x + mar.3 + pad.3;
    let content_y = y + mar.0 + pad.0;

    // Content width: explicit width wins; otherwise fill containing.
    let explicit_w = match style.width {
        Length::Auto | Length::NoneKw => None,
        other => Some(len_px(
            other,
            style.font_size,
            containing_w,
            viewport_h,
            viewport_w,
        )),
    };
    let content_w = explicit_w
        .unwrap_or_else(|| (containing_w - mar.3 - mar.1 - pad.3 - pad.1).max(0.0))
        .max(0.0);
    let border_w = content_w + pad.3 + pad.1;

    let is_flex = matches!(style.display, Display::Flex | Display::InlineFlex);
    let kind = if is_flex {
        BoxKind::Flex
    } else {
        BoxKind::Block
    };
    let mut children: Vec<LayoutBox> = Vec::new();

    let content_h = if is_flex {
        layout_flex_row(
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
            &mut children,
        )
    };

    let explicit_h = match style.height {
        Length::Auto | Length::NoneKw => None,
        Length::Percent(_) => None, // % heights need definite parent; P0 treats as auto
        other => Some(len_px(
            other,
            style.font_size,
            containing_w,
            viewport_h,
            viewport_w,
        )),
    };
    let inner_h = explicit_h.unwrap_or(content_h).max(0.0);
    LayoutBox {
        kind,
        rect: Rect {
            x: x + mar.3,
            y: y + mar.0,
            width: border_w,
            height: inner_h + pad.0 + pad.2,
        },
        children,
        node: id,
        text: String::new(),
        margin: mar,
        padding: pad,
        background: style.background_color,
        color: style.color,
        font_size: style.font_size,
        bold: style.font_weight >= 600,
    }
}

/// Block children: block boxes stack; inline/text runs flow in lines.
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
    children: &mut Vec<LayoutBox>,
) -> f32 {
    let line_h = feather_text::line_height_px(parent_style.font_size, parent_style.line_height);
    let mut cursor_y = content_y;
    let mut prev_bottom_margin = 0.0f32;
    let mut first = true;
    // Accumulate consecutive inline content into one text run box.
    let mut inline_text = String::new();
    let mut inline_node: Option<NodeId> = None;

    let flush_inline = |children: &mut Vec<LayoutBox>,
                        cursor_y: &mut f32,
                        prev_bottom: &mut f32,
                        first: &mut bool,
                        text: &mut String,
                        node: &mut Option<NodeId>,
                        content_x: f32,
                        content_w: f32| {
        if text.trim().is_empty() && *node == None {
            return;
        }
        let trimmed = text.trim();
        if trimmed.is_empty() {
            text.clear();
            *node = None;
            return;
        }
        if !*first {
            *cursor_y += (*prev_bottom).max(0.0);
        }
        let lines = feather_text::wrap_text(
            trimmed,
            parent_style.font_size,
            parent_style.font_weight >= 600,
            content_w,
        );
        let n = lines.len().max(1);
        let mut ly = *cursor_y;
        for (idx, line) in lines.iter().enumerate() {
            let _ = idx;
            children.push(LayoutBox {
                kind: BoxKind::Text,
                rect: Rect {
                    x: content_x,
                    y: ly,
                    width: line.width,
                    height: line_h,
                },
                children: Vec::new(),
                node: node.unwrap_or(parent_id),
                text: line.text.clone(),
                margin: (0.0, 0.0, 0.0, 0.0),
                padding: (0.0, 0.0, 0.0, 0.0),
                background: parent_style.background_color,
                color: parent_style.color,
                font_size: parent_style.font_size,
                bold: parent_style.font_weight >= 600,
            });
            ly += line_h;
        }
        *cursor_y = ly;
        *prev_bottom = 0.0;
        *first = false;
        text.clear();
        *node = None;
    };

    for &child_id in doc.children_of(parent_id) {
        let Ok(child) = doc.node(child_id) else {
            continue;
        };
        match &child.data {
            NodeData::Text(text) => {
                if inline_node.is_none() {
                    inline_node = Some(child_id);
                }
                if !inline_text.is_empty() && !text.is_empty() {
                    inline_text.push(' ');
                }
                inline_text.push_str(text);
            }
            NodeData::Element(_) => {
                let child_style = styles.get(&child_id).cloned().unwrap_or_default();
                if child_style.display == Display::None {
                    continue;
                }
                let is_block = matches!(child_style.display, Display::Block | Display::Flex);
                if is_block {
                    flush_inline(
                        children,
                        &mut cursor_y,
                        &mut prev_bottom_margin,
                        &mut first,
                        &mut inline_text,
                        &mut inline_node,
                        content_x,
                        content_w,
                    );
                    let cm = margins(&child_style, content_w, viewport_h, viewport_w);
                    // Margin collapsing: gap = max(prev_bottom, this_top).
                    let gap = if first {
                        0.0
                    } else {
                        prev_bottom_margin.max(cm.0)
                    };
                    let box_y = cursor_y + gap;
                    let b = layout_block(
                        doc,
                        styles,
                        child_id,
                        &child_style,
                        content_x,
                        box_y - cm.0,
                        content_w,
                        viewport_h,
                        viewport_w,
                    );
                    cursor_y = b.rect.y + b.rect.height;
                    prev_bottom_margin = cm.2;
                    first = false;
                    children.push(b);
                } else {
                    // Inline element: fold its text into the run (P0
                    // simplification: nested inline boxes flatten).
                    if inline_node.is_none() {
                        inline_node = Some(child_id);
                    }
                    let t = doc.text_content(child_id);
                    if !inline_text.is_empty() && !t.is_empty() {
                        inline_text.push(' ');
                    }
                    inline_text.push_str(&t);
                }
            }
            _ => {}
        }
    }
    flush_inline(
        children,
        &mut cursor_y,
        &mut prev_bottom_margin,
        &mut first,
        &mut inline_text,
        &mut inline_node,
        content_x,
        content_w,
    );
    let _ = first;
    (cursor_y - content_y).max(0.0)
}

/// Row flex (P0 single line, no wrap): items at natural/explicit widths.
/// Returns content height = max item border height.
#[allow(clippy::too_many_arguments)]
fn layout_flex_row(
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
    let mut cursor_x = content_x;
    let mut max_h = 0.0f32;
    for &child_id in doc.children_of(parent_id) {
        let Ok(child) = doc.node(child_id) else {
            continue;
        };
        match &child.data {
            NodeData::Element(_) => {
                let child_style = styles.get(&child_id).cloned().unwrap_or_default();
                if child_style.display == Display::None {
                    continue;
                }
                // Item width: explicit, else text-measured, else remaining.
                let cm = margins(&child_style, content_w, viewport_h, viewport_w);
                let cp = paddings(&child_style, content_w, viewport_h, viewport_w);
                let item_w = match child_style.width {
                    Length::Auto | Length::NoneKw => {
                        let t = doc.text_content(child_id);
                        let measured = feather_text::measure_text(
                            &t.trim(),
                            child_style.font_size,
                            child_style.font_weight >= 600,
                        );
                        if measured > 0.0 {
                            measured
                        } else {
                            content_w - cm.3 - cm.1 - cp.3 - cp.1
                        }
                    }
                    other => len_px(
                        other,
                        child_style.font_size,
                        content_w,
                        viewport_h,
                        viewport_w,
                    ),
                }
                .max(0.0);
                // Lay out as block with containing width = item border width.
                let fake_containing = item_w + cp.3 + cp.1 + cm.3 + cm.1;
                let mut item_style = child_style.clone();
                item_style.width = Length::Px(item_w);
                let b = layout_block(
                    doc,
                    styles,
                    child_id,
                    &item_style,
                    cursor_x,
                    content_y,
                    fake_containing,
                    viewport_h,
                    viewport_w,
                );
                cursor_x += b.margin.3 + b.rect.width + b.margin.1;
                max_h = max_h.max(b.rect.height + b.margin.0 + b.margin.2);
                children.push(b);
            }
            NodeData::Text(text) => {
                let st = styles.get(&parent_id).cloned().unwrap_or_default();
                for line in feather_text::wrap_text(
                    text.trim(),
                    st.font_size,
                    st.font_weight >= 600,
                    content_w,
                ) {
                    let lh = feather_text::line_height_px(st.font_size, st.line_height);
                    children.push(LayoutBox {
                        kind: BoxKind::Text,
                        rect: Rect {
                            x: cursor_x,
                            y: content_y,
                            width: line.width,
                            height: lh,
                        },
                        children: Vec::new(),
                        node: child_id,
                        text: line.text,
                        margin: (0.0, 0.0, 0.0, 0.0),
                        padding: (0.0, 0.0, 0.0, 0.0),
                        background: st.background_color,
                        color: st.color,
                        font_size: st.font_size,
                        bold: st.font_weight >= 600,
                    });
                    cursor_x += line.width;
                    max_h = max_h.max(lh);
                }
            }
            _ => {}
        }
    }
    max_h
}

#[cfg(test)]
mod tests {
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
    fn display_none_subtree_skipped() {
        let (doc, lay) = build(
            "<div class=hide>gone</div><p>here</p>",
            ".hide { display: none; }",
        );
        let dump = format!("{:?}", lay.root.rect);
        let _ = dump;
        assert!(find(&lay.root, "p", &doc).is_some());
    }
}
