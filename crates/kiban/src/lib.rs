#![cfg_attr(docsrs, feature(doc_cfg))]
//! Command-line binary and workspace facade for `kiban`.
//!
//! Runs repo rules, policies, and hooks in one pass.

pub mod cli;

pub use kiban_core::{self as core, VERSION, version_line};
pub use kiban_engine as engine;
pub use kiban_luau as luau;
pub use kiban_syntax as syntax;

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
