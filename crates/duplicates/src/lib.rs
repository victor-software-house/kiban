#![cfg_attr(docsrs, feature(doc_cfg))]
//! Multi-language Tree-sitter clone checks for `kiban`.
//!
//! Each grammar defines a small [`LanguageProfile`].
//! [`extract_fragments`] hashes normalized subtrees and statement windows per
//! file for caching.
//! [`detect_duplicates`] groups matching digests across files and applies
//! warn, error, and baseline limits.

mod config;
mod extract;
mod index;
mod profile;

use std::collections::BTreeMap;

use kiban_core::diagnostic::Diagnostic;
use kiban_syntax::Tree;
use kiban_syntax::lang::Language;

pub use self::config::{
    DEFAULT_ERROR_LINES, DEFAULT_ERROR_OCCURRENCES, DEFAULT_ERROR_TOKENS, DEFAULT_WARN_LINES,
    DEFAULT_WARN_OCCURRENCES, DEFAULT_WARN_TOKENS, DUPLICATES_RULE, DuplicateConfig,
    DuplicateOptions, IdentifierMode, LiteralMode, TestScope,
};
pub use self::extract::extract_fragments;
pub use self::index::detect_duplicates;
pub use self::profile::{LanguageProfile, profile_for};

/// Detects intra-file clones in one in-memory buffer for `kiban lsp`.
#[must_use]
pub fn detect_in_buffer(
    rel_path: &str,
    lang: Language,
    tree: &Tree,
    source: &[u8],
    config: &DuplicateConfig,
) -> Vec<Diagnostic> {
    let fragments = extract_fragments(rel_path, lang, tree, source, config);
    if fragments.is_empty() {
        return Vec::new();
    }
    let files = [(rel_path, fragments.as_slice())];
    detect_duplicates(&files, config, &BTreeMap::new())
}
