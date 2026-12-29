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
    plan::{EvidenceStatus, HealthConfig, HealthReport, PillarEvidence, compute_health_score},
};
use kiban_index::{ArtifactOverlay, FileIndexEntry};
use serde::{Deserialize, Serialize};

pub use self::{
    config::ArchConfig,
    containment::evaluate_containment,
    contracts::{
        BoundaryCheckResult, evaluate_contracts, simulate_extract_boundaries,
        validate_policy_examples,
    },
    cycles::{
        CycleReport, check_cargo_features, cycle_diagnostics, detect_module_cycles, kosaraju_scc,
    },
    drift::{
        CallSiteBag, CustomResourceRule, DriftConfig, DriftReport, FileCallSiteExtraction,
        FunctionFootprint, OutlierFinding, RULE_ERROR_CLEANUP, RULE_IMPL_SYMMETRY, ResourceCluster,
        analyze_intent_drift, check_error_cleanup, check_impl_symmetry, detect_call_site_outliers,
        extract_call_site_bags, extract_call_site_bags_for_config, extract_file_call_sites,
        extract_resource_footprints_from_sources, finalize_extracted_call_bags,
    },
    dsm::{DsmMatrix, DsmOptions, build_dsm, render_dsm_ascii, render_dsm_html},
    graph::{
        AutoImportRankResult, CanonicalExportIndex, CanonicalSymbolGroup, EvidenceSummary,
        ExportCandidate, ModuleEdge, ModuleGraph, ModuleNode, ModuleRole, RankedImportCandidate,
        SccReachability, StubEdgeCache, compute_import_specifier, rank_auto_imports,
    },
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
        SCIP_ARTIFACT_CONFIDENCE_LIFT, analyze_reachability, analyze_reachability_with_overlay,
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

/// Optional offline artifact overlay and staleness metadata for an audit run.
#[derive(Debug, Default)]
pub struct AuditArtifactContext<'a> {
    /// Verified `EvidenceSource::ScipArtifact` overlay merged from `index.scip`
    /// and lookup tables.
    pub overlay: Option<&'a ArtifactOverlay>,
    /// Configured artifacts whose documents failed freshness verification.
    pub stale_artifacts: &'a [String],
    /// Configured artifact paths or globs that matched no files on disk.
    pub missing_artifacts: &'a [String],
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
    run_architecture_audit_with_artifacts(
        repo_root,
        entries,
        markdown_paths,
        config,
        cache,
        diff_ctx,
        &AuditArtifactContext::default(),
        evidence_policy,
    )
}

/// Runs all enabled `kiban-arch` checks with optional offline artifact overlay
/// and staleness tracking.
///
/// # Errors
///
/// Fails with [`KibanError::Plan`] when a rule pattern or example fails.
#[expect(
    clippy::too_many_arguments,
    reason = "audit entry point takes explicit repo, config, cache, diff, artifact, and evidence contexts"
)]
pub fn run_architecture_audit_with_artifacts(
    repo_root: &Path,
    entries: &[FileIndexEntry],
    markdown_paths: &[String],
    config: &ArchConfig,
    cache: &mut StubEdgeCache,
    diff_ctx: &AuditDiffContext<'_>,
    artifact_ctx: &AuditArtifactContext<'_>,
    evidence_policy: EvidencePolicy,
) -> Result<ArchitectureReport, KibanError> {
    let mut graph = ModuleGraph::build(repo_root, entries, cache);
    run_architecture_audit_with_graph(
        repo_root,
        entries,
        markdown_paths,
        config,
        &mut graph,
        diff_ctx,
        artifact_ctx,
        evidence_policy,
    )
}

/// Runs all enabled `kiban-arch` checks against a pre-built [`ModuleGraph`].
///
/// # Errors
///
/// Fails with [`KibanError::Plan`] when a rule pattern or example fails.
#[expect(
    clippy::too_many_arguments,
    reason = "audit entry point takes explicit repo, config, graph, diff, artifact, and evidence contexts"
)]
pub fn run_architecture_audit_with_graph(
    repo_root: &Path,
    entries: &[FileIndexEntry],
    markdown_paths: &[String],
    config: &ArchConfig,
    graph: &mut ModuleGraph,
    diff_ctx: &AuditDiffContext<'_>,
    artifact_ctx: &AuditArtifactContext<'_>,
    evidence_policy: EvidencePolicy,
) -> Result<ArchitectureReport, KibanError> {
    graph
        .evidence
        .stale_artifacts
        .extend(artifact_ctx.stale_artifacts.iter().cloned());
    graph
        .evidence
        .missing_artifacts
        .extend(artifact_ctx.missing_artifacts.iter().cloned());
    let (mut diagnostics, degraded_checks) = evaluate_contracts(graph, config)?;
    graph.evidence.degraded_checks.extend(degraded_checks);

    let cycles = detect_module_cycles(graph, config);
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
        diagnostics.extend(diff_observed_boundaries(baseline, graph, &config.observed));
    }
    if let Some(diff_text) = diff_ctx.unified_diff {
        diagnostics.extend(scan_unified_diff_regressions(diff_text, &config.diff_guard));
    }

    let arch_base_count = diagnostics.len();
    let drift = analyze_intent_drift(repo_root, entries, &config.drift);
    diagnostics.extend(drift.diagnostics.iter().cloned());

    let reachability = analyze_reachability_with_overlay(
        repo_root,
        entries,
        graph,
        &config.reachability,
        artifact_ctx.overlay,
    );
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

    let health = compute_arch_health(
        entries,
        &graph.evidence,
        arch_base_count,
        drift.diagnostics.len(),
        reachability.diagnostics.len(),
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
        evidence: graph.evidence.clone(),
        evidence_failed,
    })
}

fn compute_arch_health(
    entries: &[FileIndexEntry],
    evidence: &EvidenceSummary,
    arch_findings: usize,
    drift_findings: usize,
    reachability_findings: usize,
    health_cfg: &HealthConfig,
) -> HealthReport {
    let analyzed_lines = estimate_workspace_lines(entries);
    let coverage_ratio = if evidence.parsed_files == 0 {
        1.0
    } else {
        let parsed = f64::from(u32::try_from(evidence.parsed_files).unwrap_or(u32::MAX));
        let bad = f64::from(u32::try_from(evidence.parse_errors.len()).unwrap_or(u32::MAX));
        ((parsed - bad).max(0.0) / parsed).clamp(0.0, 1.0)
    };
    compute_health_score(
        &[
            PillarEvidence {
                name: "arch".to_owned(),
                findings: arch_findings,
                analyzed_lines,
                coverage_ratio,
            },
            PillarEvidence {
                name: "drift".to_owned(),
                findings: drift_findings,
                analyzed_lines,
                coverage_ratio,
            },
            PillarEvidence {
                name: "reachability".to_owned(),
                findings: reachability_findings,
                analyzed_lines,
                coverage_ratio,
            },
        ],
        health_cfg,
    )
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
