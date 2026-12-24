#![cfg_attr(docsrs, feature(doc_cfg))]
//! Command-line tool and crate facade for `kiban`.
//!
//! [`cli::build_app`] and [`cli::execute`] run repo rules, policies, hooks,
//! LSP, and MCP in one pass. The crate also re-exports `core`, `luau`,
//! `syntax`, and `engine`.

pub mod cli;
mod commands;
pub mod lsp;

#[doc(no_inline)]
pub use kiban_core as core;
pub use kiban_core::{VERSION, version_line};
#[doc(no_inline)]
pub use kiban_engine as engine;
#[doc(no_inline)]
pub use kiban_luau as luau;
#[doc(no_inline)]
pub use kiban_syntax as syntax;

pub use self::commands::{McpConfig, SymbolicMcpServer, ToolMask};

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
