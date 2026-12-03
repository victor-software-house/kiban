#![cfg_attr(docsrs, feature(doc_cfg))]
//! Core library for `kiban`.
//!
//! Runs repo rules, policies, and hooks in one pass.

pub mod ast_helpers;
pub mod cache;
pub mod cli;
pub mod diagnostic;
pub mod engine;
pub mod error;
pub mod files;
pub mod ignore;
pub mod lang;
pub mod loader;
pub mod luaurc;
pub mod plan;
pub mod rules;
pub mod sandbox;

/// Crate version built into the binary.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Returns the `--version` line.
#[must_use]
pub fn version_line() -> String {
    format!("kiban {VERSION}")
}

#[cfg(test)]
mod tests {
    use super::{VERSION, version_line};

    #[test]
    fn version_line_prefixes_name() {
        assert_eq!(
            version_line(),
            format!("kiban {VERSION}"),
            "version banner must include the crate name and version"
        );
    }
}
