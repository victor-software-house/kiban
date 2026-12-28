#![cfg_attr(docsrs, feature(doc_cfg))]
//! Tree-sitter rule runner and file walker for `kiban`.
//!
//! [`engine::run_check`] lists files via [`files`] and skips files that match
//! no active rules. It parses each file once in parallel with
//! [`rules::CompiledRules`] and stores findings in the cache.

pub mod adapters;
pub mod artifacts;
pub mod baseline_ref;
pub mod checks;
pub mod engine;
pub mod files;
pub mod hooks;
pub mod ignore_eval;
pub mod rules;
pub mod structure;
pub mod suppressions;

pub use self::{
    engine::{buffer, duplicates, extract_file, fix, ide, imports},
    suppressions::task_queue,
};
