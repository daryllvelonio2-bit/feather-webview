//! `feather-layout` — box tree + block/inline/flex layout
//! (COMPONENTS.md §feather-layout).
//!
//! Governing specs: CSS Box Model / Flexbox Level 1 per
//! `docs/02-technical/STANDARDS.md`. Foundation stub (W-0011): box-tree
//! construction lands with feature A4 (P0).

#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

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
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_zero_size_is_valid() {
        let r = Rect {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
        };
        assert_eq!(r.width, 0.0);
    }
}
