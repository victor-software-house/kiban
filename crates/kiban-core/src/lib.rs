#![cfg_attr(docsrs, feature(doc_cfg))]
//! Core domain types, errors, plans, diagnostics, and file cache for `kiban`.

pub mod cache;
pub mod diagnostic;
pub mod error;
pub mod pack;
pub mod plan;

/// Crate version built into the binary.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Returns the `--version` line.
#[must_use]
pub fn version_line() -> String {
    format!("kiban {VERSION}")
}
