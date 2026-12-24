//! `feather-css` — CSS parser, cascade and values (COMPONENTS.md §feather-css).
//!
//! Governing specs: CSS2.1 + Cascade/Values/Box/Flexbox per
//! `docs/02-technical/STANDARDS.md`. Foundation stub (W-0011): the parser
//! and cascade land with feature A3 (P0).

#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

/// Errors returned by the CSS parser/cascade.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Stylesheet text could not be parsed.
    #[error("css parse error: {0}")]
    Parse(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_display_is_human_readable() {
        assert!(Error::Parse("bad".into()).to_string().contains("bad"));
    }
}
