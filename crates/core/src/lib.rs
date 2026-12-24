#![cfg_attr(docsrs, feature(doc_cfg))]
//! Core domain types, errors, plans, diagnostics, and file cache for `kiban`.
//!
//! `kiban-core` carries plain data types and the [`pack::PackSource`] trait
//! without C or C++ runtime dependencies.
//!
//! - [`plan::Plan`] and [`plan::PlanFilter`] hold the Phase 1 execution plan.
//! - [`diagnostic::Diagnostic`] and [`diagnostic::write_diagnostics`] model and
//!   render findings for terminal, GitHub Actions, and JSON output.
//! - [`cache::EvalCache`] stores per-file diagnostics keyed by path, BLAKE3
//!   digest, crate version, and config digest.

mod assets;
pub mod cache;
pub mod diagnostic;
pub mod error;
pub mod fs_path;
pub mod luau_api;
pub mod pack;
pub mod plan;
pub mod private_io;
pub mod trust;
#[cfg(feature = "yaml")]
#[cfg_attr(docsrs, doc(cfg(feature = "yaml")))]
pub mod yaml;

/// Crate version built into the binary.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Returns the `--version` line.
#[must_use]
pub fn version_line() -> String {
    format!("kiban {VERSION}")
}
