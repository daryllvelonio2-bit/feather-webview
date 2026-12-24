//! `feather-js` — `JsEngine` trait + Boa impl, DOM bindings
//! (COMPONENTS.md §feather-js, ADR-004).
//!
//! JS runs behind the trait so the engine can be swapped (own VM = Z5,
//! deferred). Foundation stub (W-0011): the trait lands with feature B1 (P1).

#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

/// Errors returned by JS execution.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Script raised an exception (page error, never a host crash).
    #[error("js error: {0}")]
    Script(String),
    /// JS support is not compiled in (`js` feature off).
    #[error("javascript disabled")]
    Disabled,
}

/// The scripting engine behind which Boa (MVP) or a future VM sits.
pub trait JsEngine {
    /// Evaluate `script`, returning its completion value as JSON text.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Script`] on a script exception.
    fn eval(&mut self, script: &str) -> Result<String, Error>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_error_is_stable() {
        assert_eq!(Error::Disabled.to_string(), "javascript disabled");
    }
}
