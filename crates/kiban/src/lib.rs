#![cfg_attr(docsrs, feature(doc_cfg))]
//! Command-line binary and workspace facade for `kiban`.
//!
//! Runs repository rules, policies, and hooks in one parallel pass via
//! [`cli::run`], and re-exports the workspace crates (`core`, `luau`,
//! `syntax`, and `engine`).

pub mod cli;

#[doc(no_inline)]
pub use kiban_core as core;
pub use kiban_core::{VERSION, version_line};
#[doc(no_inline)]
pub use kiban_engine as engine;
#[doc(no_inline)]
pub use kiban_luau as luau;
#[doc(no_inline)]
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
