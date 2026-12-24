//! `feather-text` — fontdue wrapper + shaping cache (COMPONENTS.md §feather-text).
//!
//! Governing specs: CSS Fonts / OpenType per
//! `docs/02-technical/STANDARDS.md`. Foundation stub (W-0011): font
//! discovery + metrics land with features A5/A6 (P0).

#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

/// Errors returned by text measurement/rasterization.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// No usable font could be found for the requested family.
    #[error("font error: {0}")]
    NoFont(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_display_is_human_readable() {
        assert!(Error::NoFont("none".into()).to_string().contains("none"));
    }
}
