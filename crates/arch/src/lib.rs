#![cfg_attr(docsrs, feature(doc_cfg))]
//! Module rules, cycle breakers, matrix views, containment, and `#L` checks.

mod assets;
pub mod config;
pub mod containment;
pub mod contracts;
pub mod cycles;
pub mod drift;
pub mod dsm;
pub mod graph;
pub mod line_anchor;
pub mod observed;
pub mod reachability;

use std::path::Path;

use kiban_core::{
    diagnostic::{Diagnostic, Span},
    error::KibanError,
    plan::{EvidenceStatus, HealthReport, PillarEvidence, compute_health_score},
};
use kiban_index::FileIndexEntry;
use serde::{Deserialize, Serialize};

pub use self::{
    config::ArchConfig,
    containment::evaluate_containment,
    contracts::{evaluate_contracts, validate_policy_examples},
    cycles::{
        CycleReport, check_cargo_features, cycle_diagnostics, detect_module_cycles, kosaraju_scc,
    },
    drift::{
        CallSiteBag, CustomResourceRule, DriftConfig, DriftReport, FunctionFootprint,
        OutlierFinding, ResourceCluster, analyze_intent_drift, detect_call_site_outliers,
        extract_call_site_bags,
    },
    dsm::{DsmMatrix, DsmOptions, build_dsm, render_dsm_ascii, render_dsm_html},
    graph::{EvidenceSummary, ModuleEdge, ModuleGraph, ModuleNode, ModuleRole, StubEdgeCache},
    history::{
        CO_CHANGE_RULE_ID, CoChangeMap, CoChangeSource, FileCoChangeStat, HistoryReport,
        MIGRATION_HEURISTIC_RULE_ID, MIGRATION_RULE_ID, PairCoChangeStat, SHALLOW_HISTORY_RULE_ID,
        analyze_history,
    },
    line_anchor::check_line_anchors,
    observed::{diff_observed_boundaries, history, scan_unified_diff_regressions},
    reachability::{
        BaseScores, ConfidenceStep, DeadSymbolClass, DualParamFixes, PenaltySignal, PenaltyTable,
        ReachabilityClass, ReachabilityConfig, ReachabilityFinding, ReachabilityReport,
        analyze_reachability,
    },
};

/// Output returned by [`run_architecture_audit`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArchitectureReport {
    /// All rule, cycle, containment, drift, reachability, diff, and link hits.
    pub diagnostics: Vec<Diagnostic>,
    /// Found module cycles and cut edges.
    pub cycles: Vec<CycleReport>,
    /// Call-site outlier and resource drift report.
    pub drift: DriftReport,
    /// Dual-root dead-code reachability report.
    pub reachability: ReachabilityReport,
    /// Git co-change and unfinished-migration history report.
    pub history: HistoryReport,
    /// Bayesian shrinkage health score across active pillars.
    pub health: HealthReport,
    /// File parse and dynamic import stats.
    pub evidence: EvidenceSummary,
    /// True when strict mode failed on missing data.
    pub evidence_failed: bool,
}

/// Optional diff input for `--changed` or `--baseline-from-ref`.
#[derive(Debug, Default)]
pub struct AuditDiffContext<'a> {
    /// Baseline graph for new-crossing diffs.
    pub baseline_graph: Option<&'a ModuleGraph>,
    /// Unified diff text for diff guard scans.
    pub unified_diff: Option<&'a str>,
    /// Repository-relative paths edited in this diff (enables co-change
    /// partner checks).
    pub changed_paths: Option<&'a [String]>,
    /// Resolved base Git ref so heuristic migration history skips already
    /// diffed commits.
    pub base_ref: Option<&'a str>,
}

/// Controls whether degraded evidence fails the architecture audit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvidencePolicy {
    /// Follow `config.require_evidence`.
    FromConfig,
    /// Fail non-zero whenever parse errors or dynamic imports degrade evidence.
    RequireStrict,
}

/// Runs all enabled `kiban-arch` checks on `entries`, `markdown_paths`,
/// and workspace `Cargo.toml` files.
///
/// # Errors
///
/// Fails with [`KibanError::Plan`] when a rule pattern or example fails.
pub fn run_architecture_audit(
    repo_root: &Path,
    entries: &[FileIndexEntry],
    markdown_paths: &[String],
    config: &ArchConfig,
    cache: &mut StubEdgeCache,
    diff_ctx: &AuditDiffContext<'_>,
    evidence_policy: EvidencePolicy,
) -> Result<ArchitectureReport, KibanError> {
    let mut graph = ModuleGraph::build(repo_root, entries, cache);
    let (mut diagnostics, degraded_checks) = evaluate_contracts(&graph, config)?;
    graph.evidence.degraded_checks.extend(degraded_checks);

    let cycles = detect_module_cycles(&graph, config);
    diagnostics.extend(cycle_diagnostics(&cycles, config.cycle_severity));
    diagnostics.extend(check_cargo_features(repo_root, &config.cargo_features));
    diagnostics.extend(evaluate_containment(
        repo_root,
        entries,
        &config.containment,
    ));
    diagnostics.extend(check_line_anchors(
        repo_root,
        markdown_paths,
        &config.line_anchor,
    ));

    if let Some(baseline) = diff_ctx.baseline_graph {
        diagnostics.extend(diff_observed_boundaries(baseline, &graph, &config.observed));
    }
    if let Some(diff_text) = diff_ctx.unified_diff {
        diagnostics.extend(scan_unified_diff_regressions(diff_text, &config.diff_guard));
    }

    let arch_base_count = diagnostics.len();
    let drift = analyze_intent_drift(repo_root, entries, &config.drift);
    diagnostics.extend(drift.diagnostics.iter().cloned());

    let reachability = analyze_reachability(repo_root, entries, &graph, &config.reachability);
    diagnostics.extend(reachability.diagnostics.iter().cloned());

    let history = analyze_history(
        repo_root,
        entries,
        &config.history,
        diff_ctx,
        &config.repo_ignore_patterns,
    );
    diagnostics.extend(history.diagnostics.iter().cloned());
    if history.evidence_status == EvidenceStatus::DegradedHistory {
        if graph.evidence.status == EvidenceStatus::Complete {
            graph.evidence.status = EvidenceStatus::DegradedHistory;
        }
        graph
            .evidence
            .degraded_checks
            .push("history/co-change".to_owned());
    }

    let analyzed_lines = estimate_workspace_lines(entries);
    let coverage_ratio = if graph.evidence.parsed_files == 0 {
        1.0
    } else {
        let parsed = f64::from(u32::try_from(graph.evidence.parsed_files).unwrap_or(u32::MAX));
        let bad = f64::from(u32::try_from(graph.evidence.parse_errors.len()).unwrap_or(u32::MAX));
        ((parsed - bad).max(0.0) / parsed).clamp(0.0, 1.0)
    };
    let health = compute_health_score(
        &[
            PillarEvidence {
                name: "arch".to_owned(),
                findings: arch_base_count,
                analyzed_lines,
                coverage_ratio,
            },
            PillarEvidence {
                name: "drift".to_owned(),
                findings: drift.diagnostics.len(),
                analyzed_lines,
                coverage_ratio,
            },
            PillarEvidence {
                name: "reachability".to_owned(),
                findings: reachability.diagnostics.len(),
                analyzed_lines,
                coverage_ratio,
            },
        ],
        &config.health,
    );

    let require_evidence =
        evidence_policy == EvidencePolicy::RequireStrict || config.require_evidence;
    let evidence_failed = require_evidence && graph.evidence.is_degraded();

    Ok(ArchitectureReport {
        diagnostics,
        cycles,
        drift,
        reachability,
        history,
        health,
        evidence: graph.evidence,
        evidence_failed,
    })
}

fn estimate_workspace_lines(entries: &[FileIndexEntry]) -> usize {
    entries
        .iter()
        .map(|entry| {
            entry
                .symbols
                .iter()
                .map(|s| s.line)
                .max()
                .unwrap_or(1)
                .max(1)
        })
        .sum()
}

pub(crate) const fn line_span(line: usize) -> Span {
    let clamped = if line == 0 { 1 } else { line };
    Span {
        line: clamped,
        column: 1,
        end_line: clamped,
        end_column: 1,
        byte_start: 0,
        byte_end: 0,
    }
}
