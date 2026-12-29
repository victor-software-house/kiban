//! Options and report types for `kiban check`.

use std::{collections::BTreeMap, path::PathBuf};

use bok::Builder;
use kiban_core::{
    cache::{CacheMode, CacheSource, RemoteCacheConfig},
    diagnostic::Diagnostic,
    plan::{
        ArtifactsCliOverrides, AuditLevel, DisableConfig, GrammarsCliOverrides, IgnoreConfig,
        NestedIgnoreOverride, Plan, ResolvedTaskRow, Severity, TaskQueueOverride,
    },
};
use kiban_syntax::generated::GeneratedFilterConfig;
use serde::Serialize;
use serde_json::Value;

use crate::{
    artifacts::{ArtifactIngestionSummary, ArtifactLoadOutcome},
    checks::Selector,
    files::FileScope,
    suppressions::RatchetMode,
};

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
#[bok(on(_, default))]
pub struct CheckOptions {
    /// Files to include (`All` or `Changed`).
    pub scope: FileScope,
    /// Whether to read and update the incremental BLAKE3 cache.
    pub cache_mode: CacheMode,
    /// Optional cache file path overriding the default.
    pub cache_file: Option<PathBuf>,
    /// Optional remote BLAKE3 cache consulted when the local cache is cold.
    pub remote_cache: Option<RemoteCacheConfig>,
    /// Optional rule/check selectors (for example `rust:structure`,
    /// `mise/*`). When empty, every rule and native check enabled by the
    /// plan runs.
    pub selectors: Vec<Selector>,
    /// Check generated and minified files too.
    pub include_generated: bool,
    /// CLI override for unused `ignore` entries.
    pub on_unused_ignore: Option<AuditLevel>,
    /// CLI override for missing `reason` fields.
    pub on_missing_reason: Option<AuditLevel>,
    /// CLI override for unused inline mutes.
    pub on_unused_disable: Option<AuditLevel>,
    /// CLI overrides for nested ignore file walking.
    pub nested_ignore: NestedIgnoreOverride,
    /// CLI overrides for task-queue suppression validation.
    pub task_queue: TaskQueueOverride,
    /// Optional Phase-2 Luau resolver rows merged into the task queue index.
    pub extra_task_rows: Vec<ResolvedTaskRow>,
    /// CLI overrides for dynamic Tree-sitter grammar loading.
    pub grammars: GrammarsCliOverrides,
    /// Count-ratchet mode (`Check`, `SuppressAll`, or `Prune`).
    pub ratchet_mode: RatchetMode,
    /// Save rule timings in microseconds.
    pub timings: bool,
    /// Optional Git ref used for zero-file PR baseline gating.
    pub baseline_from_ref: Option<String>,
    /// Optional CLI overrides layered onto `plan.resolve_artifacts()`.
    pub artifacts_override: Option<ArtifactsCliOverrides>,
    /// Fail non-zero when configured offline artifacts are stale or missing.
    pub require_evidence: bool,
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
    /// Summary of loaded offline artifacts, when configured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifacts: Option<ArtifactIngestionSummary>,
    /// Loaded offline artifact overlay reused by `kiban arch` during
    /// `kiban check` without re-reading or re-hashing files from disk.
    #[serde(skip)]
    pub loaded_artifacts: Option<Box<ArtifactLoadOutcome>>,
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

pub(super) fn effective_ignore_config(plan: &Plan, options: &CheckOptions) -> IgnoreConfig {
    let mut cfg = plan.ignore.clone();
    if let Some(level) = options.on_unused_ignore {
        cfg.on_unused_ignore = level;
        cfg.nested_on_unused = None;
    }
    if let Some(level) = options.on_missing_reason {
        cfg.on_missing_reason = level;
        cfg.nested_on_missing_reason = None;
    }
    cfg.apply_nested_override(&options.nested_ignore);
    cfg
}

/// Resolves [`DisableConfig`] from `plan` and `configure "disable"` overrides.
#[must_use]
#[inline(never)]
pub fn effective_disable_from_plan(plan: &Plan) -> DisableConfig {
    let mut cfg = plan.disable_config.clone();
    if let Some(val) = plan.overrides.get("disable") {
        if let Some(prefix) = val.get("prefix").and_then(Value::as_str) {
            prefix.clone_into(&mut cfg.prefix);
        }
        if let Some(raw) = val.get("on_unused_disable").and_then(Value::as_str)
            && let Ok(parsed) = AuditLevel::parse(raw)
        {
            cfg.on_unused_disable = parsed;
        }
        if let Some(raw) = val.get("on_missing_reason").and_then(Value::as_str)
            && let Ok(parsed) = AuditLevel::parse(raw)
        {
            cfg.on_missing_reason = parsed;
        }
    }
    cfg
}

pub(super) fn effective_disable_config(plan: &Plan, options: &CheckOptions) -> DisableConfig {
    let mut cfg = effective_disable_from_plan(plan);
    if let Some(level) = options.on_unused_disable {
        cfg.on_unused_disable = level;
    }
    if let Some(level) = options.on_missing_reason {
        cfg.on_missing_reason = level;
    }
    cfg
}

/// Resolves [`GeneratedFilterConfig`] from `configure "generated"` overrides.
#[must_use]
#[inline(never)]
pub(crate) fn effective_generated_from_plan(plan: &Plan) -> GeneratedFilterConfig {
    let mut cfg = GeneratedFilterConfig::default();
    if let Some(val) = plan.overrides.get("generated") {
        if let Some(skip) = val.get("skip_generated").and_then(Value::as_bool) {
            cfg.skip_generated = skip;
        }
        if let Some(bytes) = val
            .get("header_scan_bytes")
            .and_then(Value::as_u64)
            .and_then(|n| usize::try_from(n).ok())
        {
            cfg.header_scan_bytes = bytes;
        }
        if let Some(arr) = val.get("markers").and_then(Value::as_array) {
            cfg.markers = arr
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect();
        }
        if let Some(arr) = val.get("patterns").and_then(Value::as_array) {
            cfg.patterns = arr
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect();
        }
        if let Some(mini) = val.get("minified") {
            if let Some(en) = mini.get("enabled").and_then(Value::as_bool) {
                cfg.minified.enabled = en;
            }
            if let Some(n) = mini
                .get("sample_bytes")
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok())
            {
                cfg.minified.sample_bytes = n;
            }
            if let Some(n) = mini
                .get("min_size")
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok())
            {
                cfg.minified.min_size = n;
            }
            if let Some(n) = mini
                .get("min_max_line_len")
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok())
            {
                cfg.minified.min_max_line_len = n;
            }
            if let Some(n) = mini
                .get("min_avg_line_len")
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok())
            {
                cfg.minified.min_avg_line_len = n;
            }
            if let Some(ratio) = mini.get("max_whitespace_ratio").and_then(Value::as_f64) {
                cfg.minified.max_whitespace_ratio = ratio;
            }
        }
    }
    cfg
}

pub(super) fn effective_generated_config(
    plan: &Plan,
    options: &CheckOptions,
) -> GeneratedFilterConfig {
    let mut cfg = effective_generated_from_plan(plan);
    if options.include_generated {
        cfg.skip_generated = false;
    }
    cfg
}
