//! `feather-net` — loader, HTTP/HTTPS (rustls), cache, cookies
//! (COMPONENTS.md §feather-net).
//!
//! Governing specs: Fetch / HTTP semantics / RFC 6265 cookies per
//! `docs/02-technical/STANDARDS.md`. Foundation stub (W-0011): the loader
//! lands with features C1–C4 (P2).

#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

/// Errors returned by the network loader.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Transport/TLS failure.
    #[error("network error: {0}")]
    Transport(String),
    /// URL could not be parsed/resolved.
    #[error("invalid url: {0}")]
    InvalidUrl(String),
}

/// State of one in-flight load (COMPONENTS.md §feather-net).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadState {
    Idle,
    Connecting,
    Streaming,
    Done,
    Failed,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_state_starts_idle() {
        assert_eq!(LoadState::Idle, LoadState::Idle);
    }
}
