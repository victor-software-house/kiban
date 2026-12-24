#![cfg_attr(docsrs, feature(doc_cfg))]
//! Static Tree-sitter grammars, syntax queries, and `kiban-ignore` parsing.
//!
//! `kiban-syntax` isolates `tree-sitter` and the compiled-in C grammars behind
//! [`lang::Language`], [`rust_string::RustString`], [`rust_scope`], and
//! [`ignore::collect_suppressions`].
//!
//! ## Quick start
//!
//! ```
//! use kiban_syntax::Parser;
//! use kiban_syntax::lang::Language;
//!
//! let mut parser = Parser::new();
//! if let Some(grammar) = Language::Rust.try_grammar() {
//!     parser
//!         .set_language(&grammar)
//!         .map_err(|err| err.to_string())?;
//!     let tree = parser.parse("pub fn ok() {}", None);
//!     assert!(tree.is_some(), "valid Rust code must produce a tree");
//! }
//! # Ok::<(), String>(())
//! ```

pub mod generated;
pub mod ignore;
pub mod lang;
pub mod path;
pub mod rust_scope;
pub mod rust_string;

use kiban_core::diagnostic::Span;
#[doc(no_inline)]
pub use tree_sitter::{Node, Parser, Point, Tree};

/// Builds a 1-indexed [`Span`] from a Tree-sitter node.
#[must_use]
pub fn node_span(node: Node<'_>) -> Span {
    let start = node.start_position();
    let end = node.end_position();
    Span {
        line: start.row + 1,
        column: start.column + 1,
        end_line: end.row + 1,
        end_column: end.column + 1,
        byte_start: node.start_byte(),
        byte_end: node.end_byte(),
    }
}

/// Returns the inclusive 1-based line span of a Tree-sitter node.
#[must_use]
pub fn node_line_count(node: Node<'_>) -> usize {
    node.end_position()
        .row
        .saturating_sub(node.start_position().row)
        + 1
}
