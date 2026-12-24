//! `feather-html` — WHATWG HTML tokenizer + tree builder (COMPONENTS.md §feather-html).
//!
//! Governing specs: WHATWG HTML §13.2 (tokenization/tree construction),
//! `docs/02-technical/STANDARDS.md`. Error recovery never panics.
//! Foundation stub (W-0011): the `Parser` API lands with feature A1 (P0).

#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

/// Errors returned by the HTML parser (never panics on hostile input).
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Input bytes could not be decoded with the negotiated encoding.
    #[error("encoding error: {0}")]
    Encoding(String),
}

/// Statistics gathered while parsing one document.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ParseStats {
    /// Total input bytes consumed.
    pub bytes: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_stats_default_is_empty() {
        assert_eq!(ParseStats::default().bytes, 0);
    }
}
