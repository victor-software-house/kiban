#![cfg_attr(docsrs, feature(doc_cfg))]
//! Pure Phase 1 Luau planner, `.luaurc` resolver, and `.kiban/` loader.
//!
//! [`sandbox::evaluate_plan`] runs `kiban.luau` or `.kiban/` inside a
//! sandboxed Luau runtime with a 10 ms CPU cap and stripped I/O globals,
//! producing an immutable [`kiban_core::plan::Plan`].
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
