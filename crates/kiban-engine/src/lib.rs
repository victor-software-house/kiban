#![cfg_attr(docsrs, feature(doc_cfg))]
//! Parallel Tree-sitter rule evaluator and repository file walker for `kiban`.
//!
//! [`engine::run_check`] discovers repository files through [`files`], skips
//! files whose extension has no active rules, parses uncached files once in
//! parallel with [`rules::CompiledRules`], and updates the BLAKE3 cache.

pub mod engine;
pub mod files;
pub mod rules;
