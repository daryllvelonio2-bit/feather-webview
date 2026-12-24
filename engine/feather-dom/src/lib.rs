//! `feather-dom` — arena DOM + events (COMPONENTS.md §feather-dom).
//!
//! Governing specs: WHATWG DOM, `docs/02-technical/DATA-MODEL.md` §1.
//! Foundation stub (W-0011): `Document`/`NodeId` land with feature A2 (P0).

#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

/// Arena node handle: index into `Document`'s node arena.
pub type NodeId = u32;

/// Errors returned by DOM operations.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The node id is no longer valid (stale-id bug; debug-asserted).
    #[error("invalid node id: {0}")]
    InvalidNode(NodeId),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_id_is_u32_index() {
        let id: NodeId = 0;
        assert_eq!(id, 0);
    }
}
