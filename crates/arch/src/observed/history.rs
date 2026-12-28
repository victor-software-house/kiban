//! Git co-change checks, migration guards, and shallow-clone checks.

pub mod cochange;
pub mod migrations;
#[cfg(test)]
mod tests;

use std::path::Path;

use kiban_core::{
    diagnostic::Diagnostic,
    plan::{EvidenceStatus, HistoryConfig},
};
use kiban_index::FileIndexEntry;
use serde::{Deserialize, Serialize};

pub use self::{
    cochange::{
        CoChangeMap, CoChangeSource, FileCoChangeStat, PairCoChangeStat, cache_path_for,
        compute_config_hash, evaluate_cochange, load_or_mine_cochange_map,
    },
    migrations::evaluate_migrations,
};
use crate::AuditDiffContext;

/// Rule ID emitted when an edited file skips a high-confidence partner.
pub const CO_CHANGE_RULE_ID: &str = "arch/history/co-change";
/// Rule ID emitted when git history is shallow or too short.
pub const SHALLOW_HISTORY_RULE_ID: &str = "arch/history/shallow";
/// Rule ID emitted when a `from -> to` migration rule has leftover sites.
pub const MIGRATION_RULE_ID: &str = "arch/history/migration";
/// Rule ID emitted when diff checks find leftover calls to an old symbol.
pub const MIGRATION_HEURISTIC_RULE_ID: &str = "arch/history/migration-heuristic";

/// Combined result of co-change checks and migration guards.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryReport {
    /// Findings from co-change, shallow-clone, and migration checks.
    pub diagnostics: Vec<Diagnostic>,
    /// Coverage state after checking clone depth and commit count.
    pub evidence_status: EvidenceStatus,
    /// Source of the co-change map (mined, cached, or skipped).
    pub co_change_source: CoChangeSource,
    /// Non-merge commits seen inside the commit window.
    pub observed_commits: usize,
    /// True when git reports a shallow clone.
    pub is_shallow: bool,
}

/// Runs active git co-change and migration guards for `repo_root`.
#[must_use]
pub fn analyze_history(
    repo_root: &Path,
    entries: &[FileIndexEntry],
    config: &HistoryConfig,
    diff_ctx: &AuditDiffContext<'_>,
    repo_ignore_patterns: &[String],
) -> HistoryReport {
    let mut report = HistoryReport::default();

    if config.co_change.enabled
        && let Some(changed) = diff_ctx.changed_paths
    {
        let cochange = evaluate_cochange(repo_root, config, changed, repo_ignore_patterns);
        report.diagnostics.extend(cochange.diagnostics);
        report.evidence_status = cochange.evidence_status;
        report.co_change_source = cochange.source;
        report.observed_commits = cochange.observed_commits;
        report.is_shallow = cochange.is_shallow;
    }

    if config.migrations.enabled {
        let migration_diags = evaluate_migrations(
            repo_root,
            entries,
            &config.migrations,
            diff_ctx.unified_diff,
            diff_ctx.base_ref,
        );
        report.diagnostics.extend(migration_diags);
    }

    report
}
