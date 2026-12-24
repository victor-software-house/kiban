//! Options and report types for `kiban check`.

use std::collections::BTreeMap;
use std::path::PathBuf;

use bon::Builder;
use kiban_core::cache::{CacheMode, CacheSource, RemoteCacheConfig};
use kiban_core::diagnostic::Diagnostic;
use kiban_core::plan::{AuditLevel, Severity};
use serde::Serialize;

use crate::checks::Selector;
use crate::files::FileScope;
use crate::suppressions::RatchetMode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StructureMode {
    Disabled,
    Enabled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DuplicateMode {
    Disabled,
    Enabled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CacheState {
    Clean,
    Dirty,
}

/// Options controlling one `kiban check` evaluation pass.
#[derive(Debug, Clone, Default, Builder)]
#[builder(derive(Debug))]
pub struct CheckOptions {
    /// Files to include (`All` or `Changed`).
    #[builder(default)]
    pub scope: FileScope,
    /// Whether to read and update the incremental BLAKE3 cache.
    #[builder(default)]
    pub cache_mode: CacheMode,
    /// Optional cache file path overriding the default.
    #[builder(into)]
    pub cache_file: Option<PathBuf>,
    /// Optional remote BLAKE3 cache consulted when the local cache is cold.
    pub remote_cache: Option<RemoteCacheConfig>,
    /// Optional rule/check selectors (for example `rust:structure`,
    /// `workflow/*`). When empty, every rule and native check enabled by the
    /// plan runs.
    #[builder(default)]
    pub selectors: Vec<Selector>,
    /// Check generated and minified files too.
    #[builder(default, with = || true)]
    pub include_generated: bool,
    /// CLI override for unused `ignore` entries.
    pub on_unused_ignore: Option<AuditLevel>,
    /// CLI override for missing `reason` fields.
    pub on_missing_reason: Option<AuditLevel>,
    /// CLI override for unused inline mutes.
    pub on_unused_disable: Option<AuditLevel>,
    /// Count-ratchet mode (`Check`, `SuppressAll`, or `Prune`).
    #[builder(default)]
    pub ratchet_mode: RatchetMode,
    /// Save rule timings in microseconds.
    #[builder(default, with = || true)]
    pub timings: bool,
    /// Optional Git ref used for zero-file PR baseline gating.
    #[builder(into)]
    pub baseline_from_ref: Option<String>,
}

/// Summary and findings produced by [`super::run_check`].
#[derive(Debug, Clone, Serialize)]
pub struct CheckReport {
    /// Total regular files checked or served from cache.
    pub files_scanned: usize,
    /// Files served from cache without parsing.
    pub cache_hits: usize,
    /// Where the evaluation cache came from (`cold`, `local`, or `remote`).
    pub cache_source: CacheSource,
    /// Elapsed wall time in microseconds.
    pub elapsed_micros: u64,
    /// Sorted findings across all scanned files.
    pub diagnostics: Vec<Diagnostic>,
    /// Optional per-rule timing totals in microseconds (populated with
    /// `--timings`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub rule_timings_micros: BTreeMap<String, u64>,
}

impl CheckReport {
    /// Returns true when at least one diagnostic has [`Severity::Error`].
    #[must_use]
    pub fn has_errors(&self) -> bool {
        self.diagnostics
            .iter()
            .any(|diag| diag.severity == Severity::Error)
    }
}
