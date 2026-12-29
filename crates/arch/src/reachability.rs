//! Dual-root dead-code reachability, 15-penalty confidence scoring, and dual
//! unused-parameter `EditPlan` fixes.

pub mod config;
pub mod fixes;
pub mod scoring;
mod symbol_graph;

#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs,
    path::Path,
};

use globset::{Glob, GlobSet, GlobSetBuilder};
use kiban_core::{
    diagnostic::{Diagnostic, Span},
    plan::EditPlan,
};
use kiban_index::{ArtifactOverlay, FileIndexEntry, SymbolRole};
use serde::{Deserialize, Serialize};

#[cfg(test)]
use self::symbol_graph::is_symbol_address_taken;
use self::symbol_graph::{SymbolGraph, is_entry_point_path};
pub use self::{
    config::{BaseScores, PenaltyTable, ReachabilityConfig},
    fixes::{DualParamFixes, build_unused_param_fixes},
    scoring::{ConfidenceStep, DeadSymbolClass, PenaltySignal, score_dead_symbol},
};
use crate::graph::{ModuleGraph, ModuleNode, ModuleRole};

/// Rule ID for completely unreachable items.
pub const RULE_UNUSED: &str = "arch/reachability/unused";
/// Rule ID for production items reached only from tests.
pub const RULE_TEST_ONLY: &str = "arch/reachability/used-only-by-tests";
/// Rule ID for whole modules with zero incoming edges from either root set.
pub const RULE_ORPHANED_MODULE: &str = "arch/reachability/orphaned-module";
/// Confidence lift added when a fresh verified index file shows zero refs.
pub const SCIP_ARTIFACT_CONFIDENCE_LIFT: i32 = 20;

/// Classification assigned by dual Breadth-First Search (BFS).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReachabilityClass {
    /// Missed by both `Everything` and `ProductionOnly` traversals.
    Unused,
    /// Reached from `Everything` (tests) but missed by `ProductionOnly`.
    UsedOnlyByTests,
    /// Entire source module has zero incoming paths from either root set.
    OrphanedModule,
}

/// One scored dead-code finding returned by [`analyze_reachability`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReachabilityFinding {
    /// Unreachable class (`unused`, `used_only_by_tests`, or
    /// `orphaned_module`).
    pub class: ReachabilityClass,
    /// Repository-relative file path.
    pub path: String,
    /// Symbol name (or file path for `OrphanedModule`).
    pub symbol: String,
    /// Source span of the finding.
    pub span: Span,
    /// Final confidence score in `[0, 100]` after subtracting penalties.
    pub confidence: i32,
    /// Step-by-step score breakdown shown in `--explain` and JSON output.
    pub explain: Vec<ConfidenceStep>,
}

/// Full summary returned by [`analyze_reachability`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ReachabilityReport {
    /// Findings whose confidence meets or exceeds `min_confidence`.
    pub findings: Vec<ReachabilityFinding>,
    /// Suppressed low-confidence candidates kept for `--explain` diagnostics.
    pub suppressed_low_confidence: usize,
    /// Optional dual unused-parameter `EditPlan` suggestions.
    pub param_fixes: Vec<DualParamFixes>,
    /// Diagnostics ready for CLI, LSP, and MCP surfaces.
    pub diagnostics: Vec<Diagnostic>,
}

/// Discovers five-source roots, runs dual BFS (`Roots::Everything` vs
/// `Roots::ProductionOnly`), applies five base scores minus 15 configurable
/// penalties, and filters by `config.min_confidence`.
#[must_use]
pub fn analyze_reachability(
    repo_root: &Path,
    entries: &[FileIndexEntry],
    graph: &ModuleGraph,
    config: &ReachabilityConfig,
) -> ReachabilityReport {
    analyze_reachability_with_overlay(repo_root, entries, graph, config, None)
}

/// Runs [`analyze_reachability`] with an optional verified [`ArtifactOverlay`].
///
/// Cross-file refs from fresh files keep symbols live.
/// Dead items in verified files get a boost tagged `evidence:scip_artifact`.
#[must_use]
pub fn analyze_reachability_with_overlay(
    repo_root: &Path,
    entries: &[FileIndexEntry],
    graph: &ModuleGraph,
    config: &ReachabilityConfig,
    overlay: Option<&ArtifactOverlay>,
) -> ReachabilityReport {
    if !config.enabled || entries.is_empty() {
        return ReachabilityReport::default();
    }
    let sources: BTreeMap<String, String> = entries
        .iter()
        .map(|entry| {
            let source = fs::read_to_string(repo_root.join(&entry.path)).unwrap_or_default();
            (entry.path.clone(), source)
        })
        .collect();
    analyze_reachability_from_sources(&sources, entries, graph, config, overlay)
}

pub(crate) fn analyze_reachability_from_sources(
    sources: &BTreeMap<String, String>,
    entries: &[FileIndexEntry],
    graph: &ModuleGraph,
    config: &ReachabilityConfig,
    overlay: Option<&ArtifactOverlay>,
) -> ReachabilityReport {
    if !config.enabled || entries.is_empty() {
        return ReachabilityReport::default();
    }

    let custom_roots = compile_root_globs(&config.roots);
    let sym_graph = SymbolGraph::build(sources, entries, graph, custom_roots.as_ref(), overlay);

    let reached_all = bfs(&sym_graph.adj, &sym_graph.roots_everything);
    let reached_prod = bfs(&sym_graph.adj, &sym_graph.roots_production);

    // Module-level reachability over the workspace module graph.
    let mod_reached = bfs_modules(graph, &sym_graph.root_module_paths);

    let mut findings = Vec::new();
    let mut suppressed = 0usize;
    let mut orphaned_paths = BTreeSet::new();

    // 1. Orphaned modules (whole source file with zero incoming paths).
    for node in &graph.nodes {
        if matches!(node.role, ModuleRole::External | ModuleRole::Test) {
            continue;
        }
        if mod_reached.contains(&node.id) {
            continue;
        }
        let signals = collect_module_penalties(node, graph);
        let (mut confidence, mut explain) =
            score_dead_symbol(DeadSymbolClass::OrphanedModule, &signals, config);
        apply_scip_confidence_lift(overlay, &node.path, &mut confidence, &mut explain);
        if confidence < config.min_confidence {
            suppressed += 1;
            continue;
        }
        orphaned_paths.insert(node.path.clone());
        let path = node.path.clone();
        findings.push(ReachabilityFinding {
            class: ReachabilityClass::OrphanedModule,
            symbol: path.clone(),
            path,
            span: crate::line_span(1),
            confidence,
            explain,
        });
    }

    // 2. Symbol-level reachability for non-orphaned production files.
    for (sym_id, node) in sym_graph.nodes.iter().enumerate() {
        if node.is_test_symbol || orphaned_paths.contains(node.path) {
            continue;
        }
        let in_all = reached_all.contains(&sym_id);
        let in_prod = reached_prod.contains(&sym_id);
        if in_all && in_prod {
            continue;
        }
        let class = if in_all {
            ReachabilityClass::UsedOnlyByTests
        } else {
            ReachabilityClass::Unused
        };
        let dead_class = match node.symbol.role {
            SymbolRole::Function if node.symbol.is_public => DeadSymbolClass::InternalDecl,
            SymbolRole::Function => DeadSymbolClass::PrivateFunction,
            SymbolRole::TypeDecl | SymbolRole::Constant => DeadSymbolClass::PrivateTypeOrConst,
            SymbolRole::Impl | SymbolRole::Module => continue,
        };
        let (mut confidence, mut explain) = score_dead_symbol(dead_class, &node.penalties, config);
        apply_scip_confidence_lift(overlay, node.path, &mut confidence, &mut explain);
        if confidence < config.min_confidence {
            suppressed += 1;
            continue;
        }
        findings.push(ReachabilityFinding {
            class,
            path: node.path.to_owned(),
            symbol: node.symbol.name.clone(),
            span: byte_span(
                node.symbol.line,
                node.symbol.byte_start,
                node.symbol.byte_end,
            ),
            confidence,
            explain,
        });
    }

    findings.sort_by(|a, b| {
        b.confidence
            .cmp(&a.confidence)
            .then_with(|| a.path.cmp(&b.path))
            .then_with(|| a.span.line.cmp(&b.span.line))
    });

    let diagnostics = findings
        .iter()
        .map(|f| finding_to_diagnostic(f, config))
        .collect();

    ReachabilityReport {
        findings,
        suppressed_low_confidence: suppressed,
        param_fixes: Vec::new(),
        diagnostics,
    }
}

fn apply_scip_confidence_lift(
    overlay: Option<&ArtifactOverlay>,
    path: &str,
    confidence: &mut i32,
    explain: &mut Vec<ConfidenceStep>,
) {
    if overlay.is_some_and(|ov| ov.is_confidence_verified(path)) && *confidence < 100 {
        let next = (*confidence + SCIP_ARTIFACT_CONFIDENCE_LIFT).min(100);
        let delta = next - *confidence;
        if delta > 0 {
            *confidence = next;
            explain.push(ConfidenceStep {
                label: "evidence:scip_artifact".to_owned(),
                delta,
            });
        }
    }
}

fn finding_to_diagnostic(f: &ReachabilityFinding, config: &ReachabilityConfig) -> Diagnostic {
    let (rule_id, label) = match f.class {
        ReachabilityClass::Unused => (RULE_UNUSED, "unreachable from all roots"),
        ReachabilityClass::UsedOnlyByTests => (
            RULE_TEST_ONLY,
            "reached only from test roots (no production callers)",
        ),
        ReachabilityClass::OrphanedModule => (
            RULE_ORPHANED_MODULE,
            "an orphaned module with zero incoming imports or references from any root",
        ),
    };
    let math = f
        .explain
        .iter()
        .map(|step| format!("{}({:+})", step.label, step.delta))
        .collect::<Vec<_>>()
        .join(" ");
    Diagnostic::builder()
        .rule_id(rule_id)
        .path(f.path.as_str())
        .span(f.span)
        .severity(config.severity)
        .message(format!(
            "`{}` is {label} (confidence {})",
            f.symbol, f.confidence
        ))
        .note(format!("confidence breakdown: {math}"))
        .build()
}

const fn byte_span(line: usize, byte_start: usize, byte_end: usize) -> Span {
    Span {
        line,
        column: 1,
        end_line: line,
        end_column: 1,
        byte_start,
        byte_end,
    }
}

fn bfs(adj: &[Vec<usize>], roots: &[usize]) -> BTreeSet<usize> {
    let mut visited = BTreeSet::new();
    let mut queue = VecDeque::new();
    for &r in roots {
        if visited.insert(r) {
            queue.push_back(r);
        }
    }
    while let Some(u) = queue.pop_front() {
        if let Some(neighbors) = adj.get(u) {
            for &v in neighbors {
                if visited.insert(v) {
                    queue.push_back(v);
                }
            }
        }
    }
    visited
}

fn bfs_modules(graph: &ModuleGraph, root_paths: &BTreeSet<String>) -> BTreeSet<usize> {
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); graph.nodes.len()];
    for edge in &graph.edges {
        if let Some(list) = adj.get_mut(edge.from) {
            list.push(edge.to);
        }
    }
    let mut roots = Vec::new();
    for node in &graph.nodes {
        if root_paths.contains(&node.path) || is_entry_point_path(&node.path) {
            roots.push(node.id);
        }
    }
    bfs(&adj, &roots)
}

fn collect_module_penalties(node: &ModuleNode, graph: &ModuleGraph) -> Vec<PenaltySignal> {
    let mut signals = Vec::new();
    if !node.parse_healthy || !graph.evidence.parse_errors.is_empty() {
        signals.push(PenaltySignal::ParseErrorPeer);
    }
    if !graph.evidence.unresolved_dynamic_imports.is_empty() {
        signals.push(PenaltySignal::DynamicImport);
    }
    signals
}

fn compile_root_globs(globs: &[String]) -> Option<GlobSet> {
    if globs.is_empty() {
        return None;
    }
    let mut builder = GlobSetBuilder::new();
    for raw in globs {
        if let Ok(glob) = Glob::new(raw) {
            builder.add(glob);
        }
    }
    builder.build().ok()
}

/// Convenience re-export type alias for dual-fix results.
pub type UnusedParamEditPair = (EditPlan, Option<EditPlan>);
