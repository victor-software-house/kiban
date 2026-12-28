//! Dual-root dead-code reachability, 15-penalty confidence scoring, and dual
//! unused-parameter `EditPlan` fixes.

pub mod config;
pub mod fixes;
pub mod scoring;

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
use kiban_index::{
    ArtifactOverlay, FileIndexEntry, IndexedSymbol, SymbolRole, extract_short_symbol_name,
};
use kiban_syntax::path::is_test_path;
use serde::{Deserialize, Serialize};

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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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

    let custom_roots = compile_root_globs(&config.roots);
    let sym_graph = SymbolGraph::build(repo_root, entries, graph, custom_roots.as_ref(), overlay);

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
        findings.push(ReachabilityFinding {
            class: ReachabilityClass::OrphanedModule,
            path: node.path.clone(),
            symbol: node.path.clone(),
            span: crate::line_span(1),
            confidence,
            explain,
        });
    }

    // 2. Symbol-level reachability for non-orphaned production files.
    for (sym_id, node) in sym_graph.nodes.iter().enumerate() {
        if node.is_test_file || orphaned_paths.contains(node.path) {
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
    let Some(ov) = overlay else {
        return;
    };
    if !ov.is_confidence_verified(path) || *confidence >= 100 {
        return;
    }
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
    Diagnostic {
        rule_id: rule_id.to_owned(),
        path: f.path.clone(),
        span: f.span,
        severity: config.severity,
        message: format!("`{}` is {label} (confidence {})", f.symbol, f.confidence),
        note: Some(format!("confidence breakdown: {math}")),
        fix: None,
        related: Vec::new(),
    }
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

struct SymbolNode<'a> {
    path: &'a str,
    symbol: &'a IndexedSymbol,
    is_test_file: bool,
    penalties: Vec<PenaltySignal>,
}

struct SymbolGraph<'a> {
    nodes: Vec<SymbolNode<'a>>,
    adj: Vec<Vec<usize>>,
    roots_everything: Vec<usize>,
    roots_production: Vec<usize>,
    root_module_paths: BTreeSet<String>,
}

impl<'a> SymbolGraph<'a> {
    fn build(
        repo_root: &Path,
        entries: &'a [FileIndexEntry],
        mod_graph: &ModuleGraph,
        custom_roots: Option<&GlobSet>,
        overlay: Option<&ArtifactOverlay>,
    ) -> Self {
        let mut nodes = Vec::new();
        let mut by_name: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        let mut by_path: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        let mut roots_everything = Vec::new();
        let mut roots_production = Vec::new();
        let mut root_module_paths = BTreeSet::new();

        let evidence_flags = WorkspaceEvidenceFlags {
            has_parse_errors: !mod_graph.evidence.parse_errors.is_empty(),
            has_dynamic_imports: !mod_graph.evidence.unresolved_dynamic_imports.is_empty(),
        };

        let mut file_sources: BTreeMap<String, String> = BTreeMap::new();
        for entry in entries {
            let is_test = is_test_path(&entry.path);
            let source = fs::read_to_string(repo_root.join(&entry.path)).unwrap_or_default();
            let is_entry_file = is_entry_point_path(&entry.path)
                || custom_roots.is_some_and(|g| g.is_match(&entry.path));
            if is_entry_file || is_test {
                root_module_paths.insert(entry.path.clone());
            }

            for sym in &entry.symbols {
                if matches!(sym.role, SymbolRole::Impl | SymbolRole::Module) {
                    continue;
                }
                let id = nodes.len();
                let penalties = detect_symbol_penalties(sym, &source, evidence_flags);
                let is_custom_root =
                    custom_roots.is_some_and(|g| g.is_match(&entry.path) || g.is_match(&sym.name));
                let is_prod_root = sym.name == "main"
                    || is_entry_file
                    || is_custom_root
                    || (sym.is_public && is_crate_export_path(&entry.path));
                let is_test_root = is_test || has_test_attr_above(&source, sym.line);

                if is_prod_root {
                    roots_production.push(id);
                    roots_everything.push(id);
                    root_module_paths.insert(entry.path.clone());
                } else if is_test_root {
                    roots_everything.push(id);
                }

                by_name.entry(sym.name.clone()).or_default().push(id);
                by_path.entry(entry.path.clone()).or_default().push(id);
                nodes.push(SymbolNode {
                    path: &entry.path,
                    symbol: sym,
                    is_test_file: is_test,
                    penalties,
                });
            }
            file_sources.insert(entry.path.clone(), source);
        }

        let mut adj = build_symbol_adj(entries, &file_sources, &nodes, &by_name, &by_path);
        if let Some(ov) = overlay {
            apply_overlay_reference_edges(ov, &nodes, &by_path, &mut adj);
        }

        Self {
            nodes,
            adj,
            roots_everything,
            roots_production,
            root_module_paths,
        }
    }
}

fn apply_overlay_reference_edges(
    overlay: &ArtifactOverlay,
    nodes: &[SymbolNode<'_>],
    by_path: &BTreeMap<String, Vec<usize>>,
    adj: &mut [Vec<usize>],
) {
    let unique_refs: BTreeSet<(&str, &str)> = overlay
        .reference_edges
        .iter()
        .map(|(ref_file, symbol_id)| (ref_file.as_str(), symbol_id.as_str()))
        .collect();
    let mut touched_callers = BTreeSet::new();

    for (ref_file, symbol_id) in unique_refs {
        let Some(callers) = by_path.get(ref_file) else {
            continue;
        };
        let short_name = extract_short_symbol_name(symbol_id);
        let defining_files = overlay.files_for_symbol(symbol_id);
        if short_name.is_empty() || defining_files.is_empty() {
            continue;
        }
        let mut targets = Vec::new();
        for def_file in defining_files {
            if def_file == ref_file {
                continue;
            }
            if let Some(def_nodes) = by_path.get(def_file) {
                for &target_id in def_nodes {
                    if nodes
                        .get(target_id)
                        .is_some_and(|node| node.symbol.name == short_name)
                    {
                        targets.push(target_id);
                    }
                }
            }
        }
        if targets.is_empty() {
            continue;
        }
        targets.sort_unstable();
        targets.dedup();
        for &caller_id in callers {
            if let Some(edges) = adj.get_mut(caller_id) {
                edges.extend(targets.iter().copied().filter(|&tid| tid != caller_id));
                touched_callers.insert(caller_id);
            }
        }
    }

    for caller_id in touched_callers {
        if let Some(edges) = adj.get_mut(caller_id) {
            edges.sort_unstable();
            edges.dedup();
        }
    }
}

fn build_symbol_adj(
    entries: &[FileIndexEntry],
    file_sources: &BTreeMap<String, String>,
    nodes: &[SymbolNode<'_>],
    by_name: &BTreeMap<String, Vec<usize>>,
    by_path: &BTreeMap<String, Vec<usize>>,
) -> Vec<Vec<usize>> {
    let mut adj = vec![Vec::new(); nodes.len()];
    for entry in entries {
        let source = file_sources.get(&entry.path).map_or("", String::as_str);
        let callers = by_path.get(&entry.path).cloned().unwrap_or_default();
        let caller_tokens: Vec<(usize, BTreeSet<&str>)> = callers
            .iter()
            .filter_map(|&caller_id| {
                let caller_node = nodes.get(caller_id)?;
                let body = source
                    .get(caller_node.symbol.byte_start..caller_node.symbol.byte_end)
                    .unwrap_or(source);
                let idents = body
                    .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .filter(|tok| !tok.is_empty())
                    .collect();
                Some((caller_id, idents))
            })
            .collect();
        for ref_name in &entry.references {
            let Some(targets) = by_name.get(ref_name) else {
                continue;
            };
            for (caller_id, idents) in &caller_tokens {
                if !idents.contains(ref_name.as_str()) {
                    continue;
                }
                for &target_id in targets {
                    if target_id != *caller_id
                        && let Some(edges) = adj.get_mut(*caller_id)
                    {
                        edges.push(target_id);
                    }
                }
            }
        }
    }
    adj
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

#[derive(Clone, Copy)]
struct WorkspaceEvidenceFlags {
    has_parse_errors: bool,
    has_dynamic_imports: bool,
}

fn detect_symbol_penalties(
    sym: &IndexedSymbol,
    source: &str,
    flags: WorkspaceEvidenceFlags,
) -> Vec<PenaltySignal> {
    let mut signals = Vec::new();
    let snippet = source.get(sym.byte_start..sym.byte_end).unwrap_or("");
    let header_window = lines_above(source, sym.line, 4);

    if sym.is_public {
        signals.push(PenaltySignal::PublicExport);
    }
    if sym
        .container
        .as_deref()
        .is_some_and(|c| c.contains(" for "))
        || header_window.contains("@override")
        || header_window.contains("implements ")
    {
        signals.push(PenaltySignal::TraitMethod);
    }
    if header_window.contains("#[no_mangle]")
        || header_window.contains(r#"extern "C""#)
        || header_window.contains("#[export_name")
        || header_window.contains("macro_rules!")
    {
        signals.push(PenaltySignal::MacroOrFfi);
    }
    if header_window.contains("#[cfg(") {
        signals.push(PenaltySignal::CfgFlag);
    }
    if header_window.contains("reflect") || header_window.contains("#[derive(Serialize") {
        signals.push(PenaltySignal::Reflection);
    }
    if sym.name.starts_with("pad") || sym.name.starts_with("_pad") {
        signals.push(PenaltySignal::PadField);
    }
    if snippet.contains("todo!(")
        || snippet.contains("unimplemented!(")
        || snippet.contains("panic!(")
    {
        signals.push(PenaltySignal::StubOrPanicBody);
    }
    if is_symbol_address_taken(source, &sym.name) {
        signals.push(PenaltySignal::AddressTaken);
    }
    if flags.has_dynamic_imports {
        signals.push(PenaltySignal::DynamicImport);
    }
    if flags.has_parse_errors {
        signals.push(PenaltySignal::ParseErrorPeer);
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

fn is_entry_point_path(path: &str) -> bool {
    path == "kiban.luau"
        || path == ".kiban/init.luau"
        || path.ends_with("/kiban.luau")
        || path.ends_with("/.kiban/init.luau")
        || path.ends_with("/main.rs")
        || path == "src/main.rs"
        || path.ends_with("/lib.rs")
        || path == "src/lib.rs"
        || path.ends_with("/build.rs")
        || path == "build.rs"
        || path.ends_with("/index.ts")
        || path.ends_with("/main.go")
}

fn is_crate_export_path(path: &str) -> bool {
    path.ends_with("/lib.rs") || path == "src/lib.rs" || path.ends_with("/index.ts")
}

fn has_test_attr_above(source: &str, line: usize) -> bool {
    let above = lines_above(source, line, 4);
    above.contains("#[test]") || above.contains("#[rstest]") || above.contains("#[cfg(test)]")
}

fn lines_above(source: &str, line: usize, count: usize) -> String {
    let end = line.saturating_sub(1);
    let start = end.saturating_sub(count);
    source
        .lines()
        .skip(start)
        .take(end.saturating_sub(start))
        .collect::<Vec<_>>()
        .join("\n")
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn is_symbol_address_taken(source: &str, name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    let bytes = source.as_bytes();
    source.match_indices(name).any(|(start, matched)| {
        let end = start + matched.len();
        let left_ok = start == 0
            || bytes
                .get(start.saturating_sub(1))
                .is_none_or(|&b| !is_ident_byte(b));
        let right_ok = bytes.get(end).is_none_or(|&b| !is_ident_byte(b));
        if !left_ok || !right_ok {
            return false;
        }
        let preceded_by_amp = source.get(..start).is_some_and(|prefix| {
            let trimmed = prefix.trim_end().as_bytes();
            trimmed.ends_with(b"&") && !trimmed.ends_with(b"&&")
        });
        let followed_by_fn_cast = source
            .get(end..)
            .is_some_and(|rest| rest.trim_start().starts_with("as fn("));
        preceded_by_amp || followed_by_fn_cast
    })
}

/// Convenience re-export type alias for dual-fix results.
pub type UnusedParamEditPair = (EditPlan, Option<EditPlan>);
