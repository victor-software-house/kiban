#![cfg_attr(docsrs, feature(doc_cfg))]
//! Module rules, cycle breakers, matrix views, containment, and `#L` checks.

pub mod config;
pub mod containment;
pub mod contracts;
pub mod cycles;
pub mod dsm;
pub mod graph;
pub mod line_anchor;
pub mod observed;

use std::path::Path;

use kiban_core::diagnostic::{Diagnostic, Span};
use kiban_core::error::KibanError;
use kiban_index::FileIndexEntry;
use serde::{Deserialize, Serialize};

pub use self::config::ArchConfig;
pub use self::containment::evaluate_containment;
pub use self::contracts::{evaluate_contracts, validate_policy_examples};
pub use self::cycles::{
    CycleReport, check_cargo_features, cycle_diagnostics, detect_module_cycles, kosaraju_scc,
};
pub use self::dsm::{DsmMatrix, DsmOptions, build_dsm, render_dsm_ascii, render_dsm_html};
pub use self::graph::{
    EvidenceSummary, ModuleEdge, ModuleGraph, ModuleNode, ModuleRole, StubEdgeCache,
};
pub use self::line_anchor::check_line_anchors;
pub use self::observed::{diff_observed_boundaries, scan_unified_diff_regressions};

/// Output returned by [`run_architecture_audit`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArchitectureReport {
    /// All rule, cycle, containment, diff, and link findings.
    pub diagnostics: Vec<Diagnostic>,
    /// Found module cycles and cut edges.
    pub cycles: Vec<CycleReport>,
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

    let require_evidence =
        evidence_policy == EvidencePolicy::RequireStrict || config.require_evidence;
    let evidence_failed = require_evidence && graph.evidence.is_degraded();

    Ok(ArchitectureReport {
        diagnostics,
        cycles,
        evidence: graph.evidence,
        evidence_failed,
    })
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
