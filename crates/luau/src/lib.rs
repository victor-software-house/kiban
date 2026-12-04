#![cfg_attr(docsrs, feature(doc_cfg))]
//! Phase 1 Luau planner, `.luaurc` loader, `.kiban/` reader, and Phase 2
//! workers.
//!
//! [`sandbox::evaluate_plan`] runs `kiban.luau` or `.kiban/` in a pure Luau
//! sandbox with a 10 ms CPU cap. [`worker::run_luau_checks`] runs custom check
//! callbacks across worker threads after verifying zero plan drift.
//!
//! ## Quick start
//!
//! ```no_run
//! use std::path::Path;
//!
//! use kiban_core::error::KibanError;
//! use kiban_core::pack::BuiltinPackSource;
//! use kiban_luau::sandbox::evaluate_plan;
//!
//! let plan = evaluate_plan(Path::new("."), &BuiltinPackSource)?;
//! let _ = plan.sources.len();
//! # Ok::<(), KibanError>(())
//! ```

pub mod loader;
pub mod luaurc;
pub mod sandbox;
pub mod worker;
